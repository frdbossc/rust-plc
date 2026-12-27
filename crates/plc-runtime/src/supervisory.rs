//! Thread-safe supervisory gateway bridging non-RT interfaces (Web HMI, REST,
//! Prometheus, CLI, and MCP AI agents) to the wait-free RT scan loop.
//!
//! Includes live commissioning IO Force Table management and 1 kHz Black-Box
//! Oscilloscope waveform export (JSON & CSV).

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use plc_core::ForceTable;
use plc_rt::{JitterSnapshot, SpscProducer, TraceCapture, TripleBufferReader, TripleBufferWriter};
use plc_sim::SimControls;

use crate::app::{MachineState, OperatorCmd, TelemetryFrame};
use crate::diagnostics::{analyze_telemetry, DiagnosticReport};
use crate::events::{EventBuffer, EventSeverity};
use crate::json::escape_json;
use crate::program_spec::{parse_program_toml, CompiledProgram, DEFAULT_PROGRAM_TOML};
use crate::project_store::{load_machine_config, read_project_file, save_project_file};
use crate::sequence_spec::{CELL_SFC_STEPS, SAFETY_RULES};
use crate::tags::{reference_ethercat_config, CELL_TAGS};

pub type CellForceTable = ForceTable<8, 8, 8, 8>;

struct ActiveProgramSlot {
    compiled: CompiledProgram,
    source_toml: String,
    tx: Option<TripleBufferWriter<CompiledProgram>>,
}

pub struct SupervisoryPlane {
    period_us: u64,
    tel_rx: Mutex<TripleBufferReader<TelemetryFrame>>,
    cmd_tx: Mutex<SpscProducer<OperatorCmd, 64>>,
    forces: Mutex<(CellForceTable, TripleBufferWriter<CellForceTable>)>,
    trace_rx: Mutex<TripleBufferReader<TraceCapture>>,
    trace_rearm: Arc<AtomicBool>,
    events: Mutex<EventBuffer>,
    last_observed_state: Mutex<(MachineState, u16, bool)>,
    sim_controls: Option<SimControls>,
    program_slot: Mutex<ActiveProgramSlot>,
}

impl SupervisoryPlane {
    pub fn new(
        period_us: u64,
        tel_rx: TripleBufferReader<TelemetryFrame>,
        cmd_tx: SpscProducer<OperatorCmd, 64>,
        force_tx: TripleBufferWriter<CellForceTable>,
        trace_rx: TripleBufferReader<TraceCapture>,
        trace_rearm: Arc<AtomicBool>,
        sim_controls: Option<SimControls>,
    ) -> Self {
        Self::with_hot_reload(
            period_us,
            tel_rx,
            cmd_tx,
            force_tx,
            trace_rx,
            trace_rearm,
            sim_controls,
            CompiledProgram::default(),
            DEFAULT_PROGRAM_TOML.to_string(),
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn with_hot_reload(
        period_us: u64,
        tel_rx: TripleBufferReader<TelemetryFrame>,
        cmd_tx: SpscProducer<OperatorCmd, 64>,
        force_tx: TripleBufferWriter<CellForceTable>,
        trace_rx: TripleBufferReader<TraceCapture>,
        trace_rearm: Arc<AtomicBool>,
        sim_controls: Option<SimControls>,
        initial_program: CompiledProgram,
        initial_source_toml: String,
        program_tx: Option<TripleBufferWriter<CompiledProgram>>,
    ) -> Self {
        Self {
            period_us,
            tel_rx: Mutex::new(tel_rx),
            cmd_tx: Mutex::new(cmd_tx),
            forces: Mutex::new((CellForceTable::new(), force_tx)),
            trace_rx: Mutex::new(trace_rx),
            trace_rearm,
            events: Mutex::new(EventBuffer::new()),
            last_observed_state: Mutex::new((MachineState::Idle, 0, true)),
            sim_controls,
            program_slot: Mutex::new(ActiveProgramSlot {
                compiled: initial_program,
                source_toml: initial_source_toml,
                tx: program_tx,
            }),
        }
    }

    /// Compiles, validates, persists, and bumplessly hot-reloads `program.toml`
    /// onto the live 1 kHz RT scan thread via a wait-free `TripleBuffer`.
    pub fn hot_reload_program(&self, new_toml: Option<&str>) -> Result<String, String> {
        let source = match new_toml {
            Some(s) if !s.trim().is_empty() => s.to_string(),
            _ => read_project_file("program.toml")?,
        };

        let mut slot = self.program_slot.lock().unwrap_or_else(|e| e.into_inner());
        let next_rev = slot.compiled.revision.saturating_add(1);
        let compiled = parse_program_toml(&source, next_rev)?;

        // Persist atomically to project/program.toml before activating in RT memory.
        let _ = save_project_file("program.toml", &source);

        if let Some(ref mut tx) = slot.tx {
            tx.publish(compiled);
        }
        slot.compiled = compiled;
        slot.source_toml = source;
        drop(slot);

        let cyc = self.latest_telemetry().cycle;
        let msg = format!(
            "Hot-reloaded program rev #{} (CRC 0x{:08X}, pitch={} cts, stroke={} cts, dwell={} ms) bumplessly",
            compiled.revision,
            compiled.crc32,
            compiled.conveyor_pitch_counts,
            compiled.press_stroke_counts,
            compiled.press_dwell_ms
        );
        self.record_event(cyc, EventSeverity::Info, "HotReload", &msg);

        Ok(format!(
            "{{\"ok\":true,\"revision\":{},\"crc32\":\"0x{:08X}\",\"pitch_counts\":{},\"stroke_counts\":{},\"dwell_ms\":{},\"message\":\"{}\"}}",
            compiled.revision,
            compiled.crc32,
            compiled.conveyor_pitch_counts,
            compiled.press_stroke_counts,
            compiled.press_dwell_ms,
            escape_json(&msg)
        ))
    }

    /// TIA-style "Upload from PLC": returns the complete active running project
    /// (program source, hardware config, tags, watch table, revision, CRC32, and
    /// live retentive data) straight from the running controller.
    pub fn upload_bundle_json(&self) -> String {
        let tel = self.latest_telemetry();
        let machine_cfg = load_machine_config();
        let slot = self.program_slot.lock().unwrap_or_else(|e| e.into_inner());
        let active_program_toml = slot.source_toml.clone();
        let rev = slot.compiled.revision;
        let crc = slot.compiled.crc32;
        drop(slot);

        let machine_toml = read_project_file("machine.toml").unwrap_or_default();
        let tags_toml = read_project_file("tags.toml").unwrap_or_default();
        let watch_toml = read_project_file("watch_table.toml").unwrap_or_default();

        format!(
            concat!(
                "{{",
                "\"ok\":true,",
                "\"plc_name\":\"{}\",",
                "\"period_us\":{},",
                "\"program_rev\":{},",
                "\"program_crc\":\"0x{:08X}\",",
                "\"machine_state\":\"{}\",",
                "\"retain\":{{\"total_parts\":{},\"total_runtime_cycles\":{},\"heater_setpoint_c\":{:.2}}},",
                "\"files\":{{",
                "\"program.toml\":\"{}\",",
                "\"machine.toml\":\"{}\",",
                "\"tags.toml\":\"{}\",",
                "\"watch_table.toml\":\"{}\"",
                "}}",
                "}}"
            ),
            escape_json(&machine_cfg.plc.name),
            self.period_us,
            rev,
            crc,
            tel.machine_state.as_str(),
            tel.total_parts,
            tel.total_runtime_cycles,
            tel.heater_sp_c,
            escape_json(&active_program_toml),
            escape_json(&machine_toml),
            escape_json(&tags_toml),
            escape_json(&watch_toml),
        )
    }

    pub fn record_event(&self, cycle: u64, severity: EventSeverity, source: &str, msg: &str) {
        let mut buf = self.events.lock().unwrap_or_else(|e| e.into_inner());
        buf.push(cycle, severity, source, msg);
    }

    pub fn events_json(&self) -> String {
        let _ = self.latest_telemetry();
        let buf = self.events.lock().unwrap_or_else(|e| e.into_inner());
        buf.to_json()
    }

    pub fn project_json(&self) -> String {
        format!(
            concat!(
                "{{",
                "\"name\":\"Packaging_Cell_1\",",
                "\"cpu\":\"Linux PREEMPT_RT Soft-PLC (x86_64)\",",
                "\"period_us\":{},",
                "\"rack\":[",
                "{{\"slot\":0,\"module\":\"IPC-CPU\",\"part\":\"Linux-RT-x64\",\"role\":\"CPU / Master\",\"addr\":\"127.0.0.1\",\"desc\":\"Deterministic cyclic scan engine & supervisory server\"}},",
                "{{\"slot\":1,\"module\":\"EK1100\",\"part\":\"EtherCAT Coupler\",\"role\":\"Coupler\",\"addr\":\"Slave 0\",\"desc\":\"100BASE-TX EtherCAT bus coupler & E-bus power\"}},",
                "{{\"slot\":2,\"module\":\"EL1008\",\"part\":\"8x DI 24VDC\",\"role\":\"Digital Input\",\"addr\":\"%IX0.0..0.7\",\"desc\":\"E-Stop, Pushbuttons, Home/Limit, Part Eye, 24V Power-Good\"}},",
                "{{\"slot\":3,\"module\":\"EL2008\",\"part\":\"8x DO 24VDC\",\"role\":\"Digital Output\",\"addr\":\"%QX0.0..0.7\",\"desc\":\"Run Green, Fault Red, Pneumatic Clamp Solenoid, Spare\"}},",
                "{{\"slot\":4,\"module\":\"EL3004/4004\",\"part\":\"Analog I/O\",\"role\":\"Analog Process\",\"addr\":\"%IW0 / %QW0\",\"desc\":\"Sealing Bar RTD Temp (0..200 C) & Heater SSR (0..100%)\"}},",
                "{{\"slot\":5,\"module\":\"CiA402-Axis0\",\"part\":\"Servo Drive CSP\",\"role\":\"Axis 0\",\"addr\":\"Slave 3\",\"desc\":\"Indexing Conveyor (40,000 cts/pitch, S-curve max 200k cts/s)\"}},",
                "{{\"slot\":6,\"module\":\"CiA402-Axis1\",\"part\":\"Servo Drive CSP\",\"role\":\"Axis 1\",\"addr\":\"Slave 4\",\"desc\":\"Sealing Press (20,000 cts stroke, S-curve max 160k cts/s)\"}}",
                "],",
                "\"blocks\":[",
                "{{\"id\":\"ob1\",\"code\":\"OB1\",\"name\":\"Main_Cyclic\",\"lang\":\"RT Cyclic (1 ms)\",\"desc\":\"Reads fieldbus inputs, runs FB1 & FB2, writes fieldbus outputs\"}},",
                "{{\"id\":\"fb1\",\"code\":\"FB1\",\"name\":\"Packaging_Sequence\",\"lang\":\"SFC / ST\",\"desc\":\"2-axis indexing conveyor + press dwell sequence with SR-01..SR-03 interlocks\"}},",
                "{{\"id\":\"fb2\",\"code\":\"FB2\",\"name\":\"Heater_PID\",\"lang\":\"PID_Compact\",\"desc\":\"Proportional-Integral-Derivative sealing bar thermal controller\"}},",
                "{{\"id\":\"db1\",\"code\":\"DB1\",\"name\":\"Retain_Counters\",\"lang\":\"Retentive DB\",\"desc\":\"CRC32-protected lifetime part counter & heater setpoint\"}}",
                "]",
                "}}"
            ),
            self.period_us
        )
    }

    pub fn period_us(&self) -> u64 {
        self.period_us
    }

    pub fn latest_telemetry(&self) -> TelemetryFrame {
        let frame = {
            let mut guard = self.tel_rx.lock().unwrap_or_else(|e| e.into_inner());
            *guard.read()
        };
        // Record notable state / fault / E-stop transitions into CPU Diagnostics Buffer.
        if let Ok(mut prev) = self.last_observed_state.try_lock() {
            let (prev_state, prev_fault, prev_estop) = *prev;
            if frame.estop_ok != prev_estop {
                if !frame.estop_ok {
                    self.record_event(
                        frame.cycle,
                        EventSeverity::Fault,
                        "Safety",
                        "Emergency Stop (%IX0.0) TRIPPED — Heater SSR -> 0%, Drives -> Quick Stop",
                    );
                } else {
                    self.record_event(
                        frame.cycle,
                        EventSeverity::Info,
                        "Safety",
                        "Emergency Stop (%IX0.0) circuit restored HIGH",
                    );
                }
            }
            if frame.fault_code != prev_fault && frame.fault_code != 0 && frame.fault_code != 0xE500
            {
                self.record_event(
                    frame.cycle,
                    EventSeverity::Fault,
                    "Drive",
                    &format!(
                        "CiA 402 fault 0x{:04X} latched; 1 kHz scope trigger armed",
                        frame.fault_code
                    ),
                );
            }
            if frame.machine_state != prev_state {
                let sev = if frame.machine_state == MachineState::Fault {
                    EventSeverity::Fault
                } else {
                    EventSeverity::Info
                };
                self.record_event(
                    frame.cycle,
                    sev,
                    "OB1/FB1",
                    &format!(
                        "Operating state transition: {} -> {}",
                        prev_state.as_str(),
                        frame.machine_state.as_str()
                    ),
                );
            }
            *prev = (frame.machine_state, frame.fault_code, frame.estop_ok);
        }
        frame
    }

    pub fn latest_trace(&self) -> TraceCapture {
        let mut guard = self.trace_rx.lock().unwrap_or_else(|e| e.into_inner());
        *guard.read()
    }

    pub fn rearm_trace(&self) {
        self.trace_rearm.store(true, Ordering::Release);
    }

    pub fn diagnostics(&self) -> DiagnosticReport {
        let frame = self.latest_telemetry();
        analyze_telemetry(&frame, self.period_us)
    }

    /// Configures or removes a commissioning IO force override.
    pub fn set_force(
        &self,
        target: &str,
        index: usize,
        bit: Option<u8>,
        forced: bool,
        value: i32,
    ) -> Result<String, String> {
        let mut guard = self.forces.lock().unwrap_or_else(|e| e.into_inner());
        let (table, writer) = &mut *guard;

        match target {
            "di" | "%IX" => {
                let b = bit.ok_or("missing 'bit' (0..7) for digital input force")?;
                if index >= 8 || b >= 8 {
                    return Err("DI address out of range (byte 0..7, bit 0..7)".into());
                }
                if forced {
                    table.force_di(index, b, value != 0);
                } else {
                    table.unforce_di(index, b);
                }
            }
            "dq" | "%QX" => {
                let b = bit.ok_or("missing 'bit' (0..7) for digital output force")?;
                if index >= 8 || b >= 8 {
                    return Err("DQ address out of range (byte 0..7, bit 0..7)".into());
                }
                if forced {
                    table.force_dq(index, b, value != 0);
                } else {
                    table.unforce_dq(index, b);
                }
            }
            "ai" | "%IW" => {
                if index >= 8 {
                    return Err("AI channel out of range (0..7)".into());
                }
                if forced {
                    table.force_ai(index, value);
                } else {
                    table.unforce_ai(index);
                }
            }
            "aq" | "%QW" => {
                if index >= 8 {
                    return Err("AQ channel out of range (0..7)".into());
                }
                if forced {
                    table.force_aq(index, value);
                } else {
                    table.unforce_aq(index);
                }
            }
            other => {
                return Err(format!(
                    "unknown force target '{other}' (expected 'di', 'dq', 'ai', or 'aq')"
                ));
            }
        }

        let count = table.active_count();
        writer.publish(*table);
        drop(guard);
        let cyc = self.latest_telemetry().cycle;
        self.record_event(
            cyc,
            EventSeverity::Warning,
            "ForceTable",
            &format!(
                "IO Force updated: target={target} idx={index} bit={bit:?} forced={forced} val={value} ({count} active)"
            ),
        );
        Ok(format!(
            "Updated IO force table ({count} active override(s))"
        ))
    }

    pub fn clear_all_forces(&self) -> String {
        let mut guard = self.forces.lock().unwrap_or_else(|e| e.into_inner());
        let (table, writer) = &mut *guard;
        table.clear_all();
        writer.publish(*table);
        drop(guard);
        let cyc = self.latest_telemetry().cycle;
        self.record_event(
            cyc,
            EventSeverity::Info,
            "ForceTable",
            "All IO forces cleared (0 active overrides)",
        );
        "Cleared all IO forces (0 active overrides)".to_string()
    }

    pub fn forces_json(&self) -> String {
        let guard = self.forces.lock().unwrap_or_else(|e| e.into_inner());
        let (t, _) = &*guard;
        let di_m: Vec<&str> = (0..8)
            .map(|b| if t.di_mask.get(0, b) { "true" } else { "false" })
            .collect();
        let di_v: Vec<&str> = (0..8)
            .map(|b| {
                if t.di_values.get(0, b) {
                    "true"
                } else {
                    "false"
                }
            })
            .collect();
        let dq_m: Vec<&str> = (0..8)
            .map(|b| if t.dq_mask.get(0, b) { "true" } else { "false" })
            .collect();
        let dq_v: Vec<&str> = (0..8)
            .map(|b| {
                if t.dq_values.get(0, b) {
                    "true"
                } else {
                    "false"
                }
            })
            .collect();

        format!(
            "{{\"active_count\":{},\"di0_forced\":[{}],\"di0_values\":[{}],\"dq0_forced\":[{}],\"dq0_values\":[{}],\"ai0_forced\":{},\"ai0_value\":{},\"aq0_forced\":{},\"aq0_value\":{}}}",
            t.active_count(),
            di_m.join(","),
            di_v.join(","),
            dq_m.join(","),
            dq_v.join(","),
            t.ai_mask[0],
            t.ai_values[0],
            t.aq_mask[0],
            t.aq_values[0],
        )
    }

    /// Executes an operator or simulation command with safety guardrails.
    pub fn execute_command(&self, cmd: &str, value: Option<f64>) -> Result<String, String> {
        let snap = self.latest_telemetry();

        match cmd {
            "start" => {
                if !snap.estop_ok {
                    return Err(
                        "Safety guardrail rejected 'start': E-stop circuit (%IX0.0) is tripped"
                            .into(),
                    );
                }
                if snap.machine_state == MachineState::Fault {
                    return Err(format!(
                        "Safety guardrail rejected 'start': machine is in FAULT (0x{:04X}); diagnose and reset first",
                        snap.fault_code
                    ));
                }
                self.push_cmd(OperatorCmd::Start)?;
                Ok("Queued START command to RT scan loop".into())
            }
            "stop" => {
                self.push_cmd(OperatorCmd::Stop)?;
                Ok("Queued STOP command to RT scan loop".into())
            }
            "reset" => {
                if !snap.estop_ok {
                    return Err(
                        "Safety guardrail rejected 'reset': restore physical E-stop (%IX0.0) before resetting"
                            .into(),
                    );
                }
                self.push_cmd(OperatorCmd::Reset)?;
                Ok("Queued fault RESET command to RT scan loop".into())
            }
            "rearm_trace" => {
                self.rearm_trace();
                Ok("Re-armed 1 kHz black-box oscilloscope trigger".into())
            }
            "clear_forces" => Ok(self.clear_all_forces()),
            "setpoint" | "set_heater_setpoint" => {
                let sp = value.ok_or("missing numeric 'value' for heater setpoint")?;
                if !sp.is_finite() || !(0.0..=180.0).contains(&sp) {
                    return Err(format!(
                        "Safety guardrail rejected setpoint {sp}: must be within 0.0..=180.0 C"
                    ));
                }
                self.push_cmd(OperatorCmd::SetHeaterSetpoint(sp))?;
                Ok(format!("Queued heater setpoint update to {sp:.1} C"))
            }
            "estop" | "sim_trip_estop" => {
                let sim = self
                    .sim_controls
                    .as_ref()
                    .ok_or("simulation controls unavailable on physical fieldbus")?;
                sim.set_estop_healthy(false);
                Ok("Simulated E-stop tripped (%IX0.0 -> 0)".into())
            }
            "clear" | "clear_estop" | "sim_clear_estop" => {
                let sim = self
                    .sim_controls
                    .as_ref()
                    .ok_or("simulation controls unavailable on physical fieldbus")?;
                sim.set_estop_healthy(true);
                let _ = self.push_cmd(OperatorCmd::Reset);
                Ok("Simulated E-stop restored (%IX0.0 -> 1) and queued RESET".into())
            }
            "fault" | "sim_inject_drive_fault" => {
                let sim = self
                    .sim_controls
                    .as_ref()
                    .ok_or("simulation controls unavailable on physical fieldbus")?;
                let code = value
                    .map(|v| v.round() as u16)
                    .filter(|&c| c != 0)
                    .unwrap_or(0x2310);
                sim.inject_drive0_fault(code);
                Ok(format!(
                    "Injected simulated CiA 402 fault 0x{code:04X} on Axis 0"
                ))
            }
            other => Err(format!("unknown command '{other}'")),
        }
    }

    fn push_cmd(&self, cmd: OperatorCmd) -> Result<(), String> {
        let mut guard = self.cmd_tx.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .try_push(cmd)
            .map_err(|_| "RT command ring buffer full".to_string())
    }

    pub fn telemetry_json(&self) -> String {
        let f = self.latest_telemetry();
        let bounds = JitterSnapshot::bucket_bounds();
        let mut hist_entries = String::new();
        for (i, &count) in f.jitter.buckets.iter().enumerate() {
            if count > 0 {
                if !hist_entries.is_empty() {
                    hist_entries.push(',');
                }
                let bound = if bounds[i] == u64::MAX {
                    "gt_100000".to_string()
                } else {
                    bounds[i].to_string()
                };
                hist_entries.push_str(&format!("{{\"le_us\":\"{bound}\",\"count\":{count}}}"));
            }
        }

        let di_bits: Vec<&str> = (0..8)
            .map(|b| {
                if (f.di0 & (1 << b)) != 0 {
                    "true"
                } else {
                    "false"
                }
            })
            .collect();
        let dq_bits: Vec<&str> = (0..8)
            .map(|b| {
                if (f.dq0 & (1 << b)) != 0 {
                    "true"
                } else {
                    "false"
                }
            })
            .collect();

        format!(
            concat!(
                "{{",
                "\"cycle\":{},",
                "\"period_us\":{},",
                "\"machine_state\":\"{}\",",
                "\"fault_code\":{},",
                "\"fault_hex\":\"0x{:04X}\",",
                "\"estop_ok\":{},",
                "\"power_good\":{},",
                "\"active_forces\":{},",
                "\"io\":{{\"di0_byte\":{},\"dq0_byte\":{},\"di0_bits\":[{}],\"dq0_bits\":[{}]}},",
                "\"axes\":[",
                "{{\"axis\":0,\"name\":\"Conveyor\",\"state\":\"{}\",\"target\":{},\"position\":{},\"velocity\":{},\"following_error\":{}}},",
                "{{\"axis\":1,\"name\":\"SealingPress\",\"state\":\"{}\",\"target\":{},\"position\":{},\"velocity\":{},\"following_error\":{}}}",
                "],",
                "\"heater\":{{\"pv_c\":{:.2},\"sp_c\":{:.2},\"cv_pct\":{:.2}}},",
                "\"counters\":{{\"total_parts\":{},\"total_runtime_cycles\":{}}},",
                "\"program\":{{\"rev\":{},\"crc32\":\"0x{:08X}\"}},",
                "\"jitter\":{{",
                "\"cycles\":{},\"overruns\":{},",
                "\"avg_abs_us\":{:.2},\"p50_us\":{},\"p95_us\":{},\"p99_us\":{},\"p999_us\":{},",
                "\"max_abs_us\":{:.2},\"avg_exec_us\":{:.2},\"max_exec_us\":{:.2},",
                "\"histogram\":[{}]",
                "}}",
                "}}"
            ),
            f.cycle,
            self.period_us,
            f.machine_state.as_str(),
            f.fault_code,
            f.fault_code,
            f.estop_ok,
            f.power_good,
            f.active_forces,
            f.di0,
            f.dq0,
            di_bits.join(","),
            dq_bits.join(","),
            f.ax0_state.as_str(),
            f.ax0_target,
            f.ax0_pos,
            f.ax0_vel,
            f.ax0_following_err,
            f.ax1_state.as_str(),
            f.ax1_target,
            f.ax1_pos,
            f.ax1_vel,
            f.ax1_target - f.ax1_pos,
            f.heater_pv_c,
            f.heater_sp_c,
            f.heater_cv_pct,
            f.total_parts,
            f.total_runtime_cycles,
            f.program_rev,
            f.program_crc,
            f.jitter.cycles,
            f.jitter.overruns,
            f.jitter.avg_abs_jitter_ns as f64 / 1000.0,
            f.jitter.p50_abs_jitter_us,
            f.jitter.p95_abs_jitter_us,
            f.jitter.p99_abs_jitter_us,
            f.jitter.p999_abs_jitter_us,
            f.jitter.max_abs_jitter_ns as f64 / 1000.0,
            f.jitter.avg_exec_ns as f64 / 1000.0,
            f.jitter.max_exec_ns as f64 / 1000.0,
            hist_entries
        )
    }

    pub fn trace_json(&self, max_samples: usize) -> String {
        let cap = self.latest_trace();
        let count = cap.len;
        let step = if max_samples > 0 && count > max_samples {
            count / max_samples
        } else {
            1
        };

        let mut rows = String::with_capacity(count * 96);
        let mut idx = 0usize;
        while idx < count {
            let s = &cap.samples[idx];
            if !rows.is_empty() {
                rows.push(',');
            }
            rows.push_str(&format!(
                "{{\"c\":{},\"di\":{},\"dq\":{},\"flt\":{},\"a0t\":{},\"a0p\":{},\"a0v\":{},\"a1t\":{},\"a1p\":{},\"pv\":{:.1},\"cv\":{:.1},\"jit\":{}}}",
                s.cycle,
                s.di0,
                s.dq0,
                s.fault_code,
                s.ax0_target,
                s.ax0_pos,
                s.ax0_vel,
                s.ax1_target,
                s.ax1_pos,
                s.heater_pv_x10 as f64 / 10.0,
                s.heater_cv_x10 as f64 / 10.0,
                s.wakeup_jitter_us,
            ));
            idx += step.max(1);
        }

        let trig_cyc = cap
            .trigger_cycle
            .map(|c| c.to_string())
            .unwrap_or_else(|| "null".to_string());

        format!(
            "{{\"frozen\":{},\"trigger_cycle\":{},\"trigger_fault_hex\":\"0x{:04X}\",\"captured_samples\":{},\"samples\":[{}]}}",
            cap.frozen, trig_cyc, cap.trigger_fault_code, count, rows
        )
    }

    pub fn trace_csv(&self) -> String {
        let cap = self.latest_trace();
        let mut out = String::with_capacity(cap.len * 80 + 128);
        out.push_str("cycle,di0_byte,dq0_byte,fault_hex,ax0_target,ax0_pos,ax0_vel,ax1_target,ax1_pos,heater_pv_c,heater_cv_pct,wakeup_jitter_us,exec_us\n");
        for s in cap.samples.iter().take(cap.len) {
            out.push_str(&format!(
                "{},{},{},0x{:04X},{},{},{},{},{},{:.1},{:.1},{},{}\n",
                s.cycle,
                s.di0,
                s.dq0,
                s.fault_code,
                s.ax0_target,
                s.ax0_pos,
                s.ax0_vel,
                s.ax1_target,
                s.ax1_pos,
                s.heater_pv_x10 as f64 / 10.0,
                s.heater_cv_x10 as f64 / 10.0,
                s.wakeup_jitter_us,
                s.exec_us,
            ));
        }
        out
    }

    pub fn tags_json(&self) -> String {
        let ecat = reference_ethercat_config(self.period_us * 1_000);
        let topology_valid = ecat.validate::<8, 8, 2>().is_ok();

        let mut tags_arr = String::new();
        for (i, t) in CELL_TAGS.iter().enumerate() {
            if i > 0 {
                tags_arr.push(',');
            }
            tags_arr.push_str(&format!(
                "{{\"name\":\"{}\",\"address\":\"{}\",\"type\":\"{}\",\"direction\":\"{}\",\"unit\":\"{}\",\"safety_critical\":{},\"description\":\"{}\"}}",
                escape_json(t.name),
                escape_json(t.address),
                escape_json(t.data_type),
                t.direction.as_str(),
                escape_json(t.unit),
                t.safety_critical,
                escape_json(t.description),
            ));
        }

        format!(
            "{{\"machine\":\"PackagingCell_2Axis\",\"ethercat_topology\":{{\"interface\":\"{}\",\"cycle_period_ns\":{},\"dc_sync0\":{},\"io_slaves\":{},\"cia402_drives\":{},\"validated\":{}}},\"tags\":[{}]}}",
            escape_json(&ecat.interface),
            ecat.cycle_period_ns,
            ecat.uses_dc_sync0(),
            ecat.io_slaves.len(),
            ecat.drives.len(),
            topology_valid,
            tags_arr
        )
    }

    pub fn logic_json(&self) -> String {
        let f = self.latest_telemetry();
        let l = f.logic;

        let mut steps_arr = String::new();
        for (i, s) in CELL_SFC_STEPS.iter().enumerate() {
            if i > 0 {
                steps_arr.push(',');
            }
            steps_arr.push_str(&format!(
                "{{\"id\":{},\"name\":\"{}\",\"group\":\"{}\",\"action\":\"{}\",\"next_step\":\"{}\"}}",
                s.id,
                escape_json(s.name),
                escape_json(s.group),
                escape_json(s.action),
                escape_json(s.next_step),
            ));
        }

        let mut rules_arr = String::new();
        for (i, r) in SAFETY_RULES.iter().enumerate() {
            if i > 0 {
                rules_arr.push(',');
            }
            rules_arr.push_str(&format!(
                "{{\"id\":\"{}\",\"rule\":\"{}\",\"reaction\":\"{}\"}}",
                escape_json(r.id),
                escape_json(r.rule),
                escape_json(r.reaction),
            ));
        }

        let mut conds_arr = String::new();
        for (i, c) in l.conds.iter().take(l.cond_count).enumerate() {
            if i > 0 {
                conds_arr.push(',');
            }
            conds_arr.push_str(&format!(
                "{{\"label\":\"{}\",\"tag\":\"{}\",\"satisfied\":{},\"current_val\":{},\"target_val\":{},\"unit\":\"{}\"}}",
                escape_json(c.label),
                escape_json(c.tag),
                c.satisfied,
                c.current_val,
                c.target_val,
                escape_json(c.unit),
            ));
        }

        format!(
            concat!(
                "{{",
                "\"active_step_id\":{},",
                "\"active_step_name\":\"{}\",",
                "\"active_action\":\"{}\",",
                "\"waiting_on\":\"{}\",",
                "\"step_elapsed_ms\":{},",
                "\"timer_elapsed_ms\":{},",
                "\"timer_preset_ms\":{},",
                "\"conditions\":[{}],",
                "\"steps\":[{}],",
                "\"safety_rules\":[{}]",
                "}}"
            ),
            l.active_step_id,
            escape_json(l.active_step_name),
            escape_json(l.active_action),
            escape_json(l.waiting_on),
            l.step_elapsed_ms,
            l.timer_elapsed_ms,
            l.timer_preset_ms,
            conds_arr,
            steps_arr,
            rules_arr
        )
    }

    pub fn diagnostics_json(&self) -> String {
        let d = self.diagnostics();
        let causes: Vec<String> = d
            .probable_causes
            .iter()
            .map(|c| format!("\"{}\"", escape_json(c)))
            .collect();
        let actions: Vec<String> = d
            .recommended_actions
            .iter()
            .map(|a| format!("\"{}\"", escape_json(a)))
            .collect();
        let notes: Vec<String> = d
            .rt_health_notes
            .iter()
            .map(|n| format!("\"{}\"", escape_json(n)))
            .collect();

        format!(
            "{{\"severity\":\"{}\",\"fault_code\":{},\"fault_hex\":\"0x{:04X}\",\"title\":\"{}\",\"summary\":\"{}\",\"safe_to_reset\":{},\"probable_causes\":[{}],\"recommended_actions\":[{}],\"rt_health_notes\":[{}]}}",
            d.severity.as_str(),
            d.fault_code,
            d.fault_code,
            escape_json(d.title),
            escape_json(&d.summary),
            d.safe_to_reset,
            causes.join(","),
            actions.join(","),
            notes.join(",")
        )
    }

    pub fn prometheus_metrics(&self) -> String {
        let f = self.latest_telemetry();
        let state_num = match f.machine_state {
            MachineState::Idle => 0,
            MachineState::Homing => 1,
            MachineState::AutoRunning => 2,
            MachineState::Paused => 3,
            MachineState::Fault => 4,
        };

        format!(
            concat!(
                "# HELP plc_scan_cycles_total Total deterministic RT scan cycles executed.\n",
                "# TYPE plc_scan_cycles_total counter\n",
                "plc_scan_cycles_total {}\n",
                "# HELP plc_scan_overruns_total Total RT scan deadline overruns.\n",
                "# TYPE plc_scan_overruns_total counter\n",
                "plc_scan_overruns_total {}\n",
                "# HELP plc_wakeup_jitter_avg_us Mean absolute wakeup jitter in microseconds.\n",
                "# TYPE plc_wakeup_jitter_avg_us gauge\n",
                "plc_wakeup_jitter_avg_us {:.3}\n",
                "# HELP plc_wakeup_jitter_p99_us 99th percentile wakeup jitter upper bound in microseconds.\n",
                "# TYPE plc_wakeup_jitter_p99_us gauge\n",
                "plc_wakeup_jitter_p99_us {}\n",
                "# HELP plc_wakeup_jitter_max_us Worst-case wakeup jitter in microseconds.\n",
                "# TYPE plc_wakeup_jitter_max_us gauge\n",
                "plc_wakeup_jitter_max_us {:.3}\n",
                "# HELP plc_exec_time_avg_us Mean scan execution duration in microseconds.\n",
                "# TYPE plc_exec_time_avg_us gauge\n",
                "plc_exec_time_avg_us {:.3}\n",
                "# HELP plc_machine_state Current machine state (0=Idle,1=Homing,2=AutoRunning,3=Paused,4=Fault).\n",
                "# TYPE plc_machine_state gauge\n",
                "plc_machine_state {}\n",
                "# HELP plc_estop_ok Emergency stop loop health (1=OK, 0=Tripped).\n",
                "# TYPE plc_estop_ok gauge\n",
                "plc_estop_ok {}\n",
                "# HELP plc_forces_active Active commissioning IO force overrides.\n",
                "# TYPE plc_forces_active gauge\n",
                "plc_forces_active {}\n",
                "# HELP plc_fault_code Active fault code (0=Healthy).\n",
                "# TYPE plc_fault_code gauge\n",
                "plc_fault_code {}\n",
                "# HELP plc_axis_position_counts Servo actual position in encoder counts.\n",
                "# TYPE plc_axis_position_counts gauge\n",
                "plc_axis_position_counts{{axis=\"0\",name=\"conveyor\"}} {}\n",
                "plc_axis_position_counts{{axis=\"1\",name=\"sealing_press\"}} {}\n",
                "# HELP plc_axis_following_error_counts Servo CSP following error in counts.\n",
                "# TYPE plc_axis_following_error_counts gauge\n",
                "plc_axis_following_error_counts{{axis=\"0\",name=\"conveyor\"}} {}\n",
                "# HELP plc_heater_pv_celsius Sealing bar process temperature in degrees Celsius.\n",
                "# TYPE plc_heater_pv_celsius gauge\n",
                "plc_heater_pv_celsius {:.3}\n",
                "# HELP plc_heater_sp_celsius Sealing bar temperature setpoint in degrees Celsius.\n",
                "# TYPE plc_heater_sp_celsius gauge\n",
                "plc_heater_sp_celsius {:.3}\n",
                "# HELP plc_heater_cv_percent Sealing bar SSR output percentage.\n",
                "# TYPE plc_heater_cv_percent gauge\n",
                "plc_heater_cv_percent {:.3}\n",
                "# HELP plc_parts_produced_total Lifetime parts produced (retentive).\n",
                "# TYPE plc_parts_produced_total counter\n",
                "plc_parts_produced_total {}\n"
            ),
            f.jitter.cycles,
            f.jitter.overruns,
            f.jitter.avg_abs_jitter_ns as f64 / 1000.0,
            f.jitter.p99_abs_jitter_us,
            f.jitter.max_abs_jitter_ns as f64 / 1000.0,
            f.jitter.avg_exec_ns as f64 / 1000.0,
            state_num,
            if f.estop_ok { 1 } else { 0 },
            f.active_forces,
            f.fault_code,
            f.ax0_pos,
            f.ax1_pos,
            f.ax0_following_err,
            f.heater_pv_c,
            f.heater_sp_c,
            f.heater_cv_pct,
            f.total_parts,
        )
    }
}
