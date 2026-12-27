//! Built-in Model Context Protocol (MCP) JSON-RPC 2.0 server (`--mcp-stdio` and `POST /mcp`).
//!
//! Exposes 8 industrial automation tools for AI agents:
//! - `plc_get_telemetry`
//! - `plc_list_tags`
//! - `plc_diagnose`
//! - `plc_get_fault_trace` (1 kHz black-box oscilloscope waveforms)
//! - `plc_send_command` (safety-guarded)
//! - `plc_set_force` / `plc_clear_forces` (commissioning IO force table)
//! - `plc_run_virtual_commissioning` (fast-time S-curve & safety invariant proofs)

use core::sync::atomic::{AtomicBool, Ordering};
use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::time::Instant;

use plc_core::control_word;
use plc_rt::spsc_channel;
use plc_sim::{SimControls, SimulatedFieldbus};
use plc_testing::DigitalTwinHarness;

use crate::app::{MachineState, OperatorCmd, PackagingCellProgram};
use crate::json::{escape_json, parse_json, JsonValue};
use crate::retentive::RetainData;
use crate::supervisory::SupervisoryPlane;

/// Handles a single JSON-RPC 2.0 MCP message. Returns `None` for notifications.
pub fn handle_mcp_request(plane: &SupervisoryPlane, raw_line: &str) -> Option<String> {
    let req = match parse_json(raw_line) {
        Ok(v) => v,
        Err(err) => {
            return Some(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{{\"code\":-32700,\"message\":\"Parse error: {}\"}}}}",
                escape_json(&err)
            ));
        }
    };

    let id_opt = req.get("id").cloned();
    let method = match req.get("method").and_then(|v| v.as_str()) {
        Some(m) => m,
        None => {
            let id_json = id_to_json(id_opt.as_ref());
            return Some(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{id_json},\"error\":{{\"code\":-32600,\"message\":\"Missing method\"}}}}"
            ));
        }
    };

    if id_opt.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let id_json = id_to_json(id_opt.as_ref());

    match method {
        "initialize" => Some(format!(
            concat!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{},\"result\":{{",
                "\"protocolVersion\":\"2024-11-05\",",
                "\"capabilities\":{{\"tools\":{{\"listChanged\":false}}}},",
                "\"serverInfo\":{{\"name\":\"rust-plc\",\"version\":\"0.2.0\"}}",
                "}}}}"
            ),
            id_json
        )),
        "ping" => Some(format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id_json},\"result\":{{}}}}"
        )),
        "tools/list" => Some(format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id_json},\"result\":{{\"tools\":{}}}}}",
            tools_schema_json()
        )),
        "tools/call" => {
            let params = req.get("params");
            let tool_name = params
                .and_then(|p| p.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = params.and_then(|p| p.get("arguments"));

            let (is_err, payload_text) = dispatch_tool(plane, tool_name, args);
            Some(format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":{id_json},\"result\":{{\"content\":[{{\"type\":\"text\",\"text\":\"{}\"}}],\"isError\":{is_err}}}}}",
                escape_json(&payload_text)
            ))
        }
        other => Some(format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":{id_json},\"error\":{{\"code\":-32601,\"message\":\"Method not found: {}\"}}}}",
            escape_json(other)
        )),
    }
}

fn dispatch_tool(
    plane: &SupervisoryPlane,
    tool_name: &str,
    args: Option<&JsonValue>,
) -> (bool, String) {
    match tool_name {
        "plc_get_telemetry" => (false, plane.telemetry_json()),
        "plc_list_tags" => (false, plane.tags_json()),
        "plc_get_logic_state" => (false, plane.logic_json()),
        "plc_diagnose" => (false, plane.diagnostics_json()),
        "plc_get_fault_trace" => {
            let max_pts = args
                .and_then(|a| a.get("max_samples"))
                .and_then(|v| v.as_u64())
                .unwrap_or(128) as usize;
            (false, plane.trace_json(max_pts.clamp(8, 256)))
        }
        "plc_send_command" => {
            let cmd = args
                .and_then(|a| a.get("command"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let val = args.and_then(|a| a.get("value")).and_then(|v| v.as_f64());
            match plane.execute_command(cmd, val) {
                Ok(msg) => (
                    false,
                    format!("{{\"ok\":true,\"message\":\"{}\"}}", escape_json(&msg)),
                ),
                Err(err) => (
                    true,
                    format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err)),
                ),
            }
        }
        "plc_set_force" => {
            let target = args
                .and_then(|a| a.get("target"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let index = args
                .and_then(|a| a.get("index"))
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as usize;
            let bit = args
                .and_then(|a| a.get("bit"))
                .and_then(|v| v.as_u64())
                .map(|b| b as u8);
            let forced = match args.and_then(|a| a.get("forced")) {
                Some(JsonValue::Bool(b)) => *b,
                _ => true,
            };
            let value = args
                .and_then(|a| a.get("value"))
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0)
                .round() as i32;

            match plane.set_force(target, index, bit, forced, value) {
                Ok(msg) => (
                    false,
                    format!("{{\"ok\":true,\"message\":\"{}\"}}", escape_json(&msg)),
                ),
                Err(err) => (
                    true,
                    format!("{{\"ok\":false,\"error\":\"{}\"}}", escape_json(&err)),
                ),
            }
        }
        "plc_clear_forces" => {
            let msg = plane.clear_all_forces();
            (
                false,
                format!("{{\"ok\":true,\"message\":\"{}\"}}", escape_json(&msg)),
            )
        }
        "plc_run_virtual_commissioning" => {
            let scenario = args
                .and_then(|a| a.get("scenario"))
                .and_then(|v| v.as_str())
                .unwrap_or("all");
            match run_virtual_commissioning_scenario(scenario) {
                Ok(report) => (false, report),
                Err(err) => (
                    true,
                    format!("{{\"passed\":false,\"error\":\"{}\"}}", escape_json(&err)),
                ),
            }
        }
        other => (true, format!("Unknown MCP tool '{other}'")),
    }
}

/// Runs deterministic fast-time digital-twin verification scenarios on demand.
pub fn run_virtual_commissioning_scenario(scenario: &str) -> Result<String, String> {
    let started = Instant::now();
    let mut total_cycles = 0u64;
    let mut checks_run = Vec::new();

    let run_prod = scenario == "all" || scenario == "production_cycle";
    let run_estop = scenario == "all" || scenario == "estop_safety";
    let run_fault = scenario == "all" || scenario == "drive_fault_recovery";

    if !run_prod && !run_estop && !run_fault {
        return Err(format!(
            "unknown scenario '{scenario}' (valid: 'all', 'production_cycle', 'estop_safety', 'drive_fault_recovery')"
        ));
    }

    if run_prod {
        let (mut cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
        let controls = SimControls::new();
        let bus = SimulatedFieldbus::new(0.001, controls);
        let prog = PackagingCellProgram::new(cmd_rx, RetainData::default());
        let mut harness = DigitalTwinHarness::new(bus, prog, 1_000);

        harness.add_invariant(
            "scurve_csp_following_error_and_interlock",
            |_ctx, io, _p| {
                let press_cmd_down = io.axes_out[1].target_position > 100;
                let conveyor_moving = io.axes_in[0].actual_velocity.abs() > 2_500;
                if press_cmd_down && conveyor_moving {
                    return Err(format!(
                        "Press moving down ({}) while conveyor moving at {} counts/s",
                        io.axes_out[1].target_position, io.axes_in[0].actual_velocity
                    ));
                }
                if io.axes_in[0].error_code == 0x8611 || io.axes_in[1].error_code == 0x8611 {
                    return Err(
                        "CiA 402 0x8611 Following Error tripped during S-curve trajectory".into(),
                    );
                }
                Ok(())
            },
        );

        let _ = cmd_tx.try_push(OperatorCmd::Start);
        harness.run_for_ms(6_000)?;
        let snap = harness.program.retain_snapshot(0);
        if snap.total_parts_produced < 2 {
            return Err(format!(
                "Expected >= 2 parts in 6s virtual S-curve run, got {}",
                snap.total_parts_produced
            ));
        }
        total_cycles += harness.cycle();
        checks_run.push(format!(
            "production_cycle: PASS ({} parts via 1 kHz S-curve CSP, 0 following-error trips)",
            snap.total_parts_produced
        ));
    }

    if run_estop {
        let (mut cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
        let controls = SimControls::new();
        let bus = SimulatedFieldbus::new(0.001, controls.clone());
        let prog = PackagingCellProgram::new(cmd_rx, RetainData::default());
        let mut harness = DigitalTwinHarness::new(bus, prog, 1_000);

        harness.add_invariant("estop_zero_energy_single_scan", |_ctx, io, _p| {
            let estop_ok = io.di.get(0, 0);
            if !estop_ok {
                if io.aq[0] != 0 {
                    return Err("Heater SSR (%QW0) non-zero during E-stop".into());
                }
                if io.dq.get(0, 0) || io.dq.get(0, 2) {
                    return Err("Run lamp or clamp solenoid energized during E-stop".into());
                }
                for (ax, axis_cmd) in io.axes_out.iter().enumerate() {
                    let cw = axis_cmd.control_word;
                    if cw != control_word::QUICK_STOP && cw != control_word::DISABLE_VOLTAGE {
                        return Err(format!(
                            "Axis {ax} controlword 0x{cw:04X} did not command QUICK_STOP/DISABLE_VOLTAGE on E-stop"
                        ));
                    }
                }
            }
            Ok(())
        });

        let _ = cmd_tx.try_push(OperatorCmd::Start);
        harness.run_for_ms(1_500)?;
        controls.set_estop_healthy(false);
        harness.run_for_ms(200)?;
        controls.set_estop_healthy(true);
        let _ = cmd_tx.try_push(OperatorCmd::Reset);
        harness.run_for_ms(50)?;
        let tel = harness.program.build_telemetry(
            harness.cycle(),
            &harness.image,
            &Default::default(),
            0,
        );
        if tel.machine_state != MachineState::Idle {
            return Err(format!(
                "Expected IDLE after E-stop recovery, got {:?}",
                tel.machine_state
            ));
        }
        total_cycles += harness.cycle();
        checks_run.push("estop_safety: PASS (0-cycle cutoff & recovery verified)".to_string());
    }

    if run_fault {
        let (mut cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
        let controls = SimControls::new();
        let bus = SimulatedFieldbus::new(0.001, controls.clone());
        let prog = PackagingCellProgram::new(cmd_rx, RetainData::default());
        let mut harness = DigitalTwinHarness::new(bus, prog, 1_000);

        let _ = cmd_tx.try_push(OperatorCmd::Start);
        harness.run_for_ms(1_000)?;
        controls.inject_drive0_fault(0x2310);
        harness.run_for_ms(20)?;
        let _ = cmd_tx.try_push(OperatorCmd::Reset);
        harness.run_for_ms(50)?;
        let tel = harness.program.build_telemetry(
            harness.cycle(),
            &harness.image,
            &Default::default(),
            0,
        );
        if tel.machine_state != MachineState::Idle || tel.fault_code != 0 {
            return Err(format!(
                "Drive fault reset did not return to IDLE (state={:?}, fault=0x{:04X})",
                tel.machine_state, tel.fault_code
            ));
        }
        total_cycles += harness.cycle();
        checks_run
            .push("drive_fault_recovery: PASS (CiA 402 0x2310 edge reset verified)".to_string());
    }

    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    let details: Vec<String> = checks_run
        .iter()
        .map(|s| format!("\"{}\"", escape_json(s)))
        .collect();

    Ok(format!(
        "{{\"passed\":true,\"scenario\":\"{}\",\"virtual_cycles_executed\":{},\"wall_time_ms\":{:.2},\"speedup_factor\":{:.0},\"results\":[{}]}}",
        escape_json(scenario),
        total_cycles,
        wall_ms,
        (total_cycles as f64) / wall_ms.max(0.01),
        details.join(",")
    ))
}

/// Runs the stdio JSON-RPC 2.0 loop for `--mcp-stdio`.
pub fn run_stdio_loop(plane: Arc<SupervisoryPlane>, stop_flag: Arc<AtomicBool>) {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut line = String::new();

    while !stop_flag.load(Ordering::Acquire) {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some(resp) = handle_mcp_request(&plane, trimmed) {
                    let mut out = stdout.lock();
                    let _ = writeln!(out, "{resp}");
                    let _ = out.flush();
                }
            }
        }
    }

    stop_flag.store(true, Ordering::Release);
}

fn id_to_json(id: Option<&JsonValue>) -> String {
    match id {
        Some(v) => v.to_json_string(),
        None => "null".to_string(),
    }
}

fn tools_schema_json() -> &'static str {
    concat!(
        "[",
        "{\"name\":\"plc_get_telemetry\",",
        "\"description\":\"Read live deterministic PLC process image (%I/%Q, S-curve CiA 402 servo targets/positions/following-error, PID heater loop, active IO forces, and RT wakeup jitter histogram).\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}},",

        "{\"name\":\"plc_list_tags\",",
        "\"description\":\"List all symbolic PLC IO tags, engineering units, safety-critical flags, and validated EtherCAT bus topology.\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}},",

        "{\"name\":\"plc_get_logic_state\",",
        "\"description\":\"Read live Glasses-On Sequential Function Chart (SFC) state: active step, step timer, plain-English waiting/blocking explanation, live boolean transition interlocks, and safety rules.\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}},",

        "{\"name\":\"plc_diagnose\",",
        "\"description\":\"Run automated root-cause fault analysis (E-stop, CiA 402 servo error codes including 0x8611 following error, IO forces, and Linux PREEMPT_RT timing health).\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}},",

        "{\"name\":\"plc_get_fault_trace\",",
        "\"description\":\"Fetch the 1 kHz black-box digital oscilloscope waveform (pre- and post-fault cycle-accurate samples for servo targets, actual positions, velocities, IO bytes, and jitter).\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{\"max_samples\":{\"type\":\"number\",\"description\":\"Max waveform points to return (8..256, default 128).\"}}}},",

        "{\"name\":\"plc_send_command\",",
        "\"description\":\"Send a safety-guarded operator command ('start', 'stop', 'reset', 'rearm_trace', 'clear_forces', 'set_heater_setpoint', 'sim_trip_estop', 'sim_clear_estop', 'sim_inject_drive_fault').\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{",
        "\"command\":{\"type\":\"string\",\"enum\":[\"start\",\"stop\",\"reset\",\"rearm_trace\",\"clear_forces\",\"set_heater_setpoint\",\"sim_trip_estop\",\"sim_clear_estop\",\"sim_inject_drive_fault\"]},",
        "\"value\":{\"type\":\"number\"}",
        "},\"required\":[\"command\"]}},",

        "{\"name\":\"plc_set_force\",",
        "\"description\":\"Set or clear a commissioning IO force override on 'di' (%IX), 'dq' (%QX), 'ai' (%IW), or 'aq' (%QW).\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{",
        "\"target\":{\"type\":\"string\",\"enum\":[\"di\",\"dq\",\"ai\",\"aq\"]},",
        "\"index\":{\"type\":\"number\",\"description\":\"Byte index (0..7) for di/dq or channel (0..7) for ai/aq.\"},",
        "\"bit\":{\"type\":\"number\",\"description\":\"Bit index (0..7) required for di/dq.\"},",
        "\"forced\":{\"type\":\"boolean\"},",
        "\"value\":{\"type\":\"number\",\"description\":\"0/1 for digital or raw count (0..27648) for analog.\"}",
        "},\"required\":[\"target\",\"index\",\"forced\"]}},",

        "{\"name\":\"plc_clear_forces\",",
        "\"description\":\"Clear all active commissioning IO force overrides.\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{},\"additionalProperties\":false}},",

        "{\"name\":\"plc_run_virtual_commissioning\",",
        "\"description\":\"Execute fast-time deterministic digital-twin S-curve & safety invariant verification scenarios ('all', 'production_cycle', 'estop_safety', 'drive_fault_recovery').\",",
        "\"inputSchema\":{\"type\":\"object\",\"properties\":{",
        "\"scenario\":{\"type\":\"string\",\"enum\":[\"all\",\"production_cycle\",\"estop_safety\",\"drive_fault_recovery\"]}",
        "}}}",
        "]"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::TelemetryFrame;
    use crate::supervisory::CellForceTable;
    use plc_rt::{spsc_channel, triple_buffer, TraceCapture};

    #[test]
    fn mcp_lifecycle_forces_trace_and_virtual_commissioning() {
        let (cmd_tx, _cmd_rx) = spsc_channel::<OperatorCmd, 64>();
        let (_tel_tx, tel_rx) = triple_buffer(TelemetryFrame::default());
        let (force_tx, _force_rx) = triple_buffer(CellForceTable::new());
        let (_trace_tx, trace_rx) = triple_buffer(TraceCapture::default());
        let rearm = Arc::new(AtomicBool::new(false));
        let plane = SupervisoryPlane::new(
            1_000,
            tel_rx,
            cmd_tx,
            force_tx,
            trace_rx,
            rearm,
            Some(SimControls::new()),
        );

        let init_resp = handle_mcp_request(
            &plane,
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        )
        .expect("init response");
        assert!(init_resp.contains("\"protocolVersion\":\"2024-11-05\""));

        let force_resp = handle_mcp_request(
            &plane,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"plc_set_force","arguments":{"target":"dq","index":0,"bit":3,"forced":true,"value":1}}}"#,
        )
        .expect("force response");
        assert!(force_resp.contains("1 active override"));

        let call_resp = handle_mcp_request(
            &plane,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"plc_run_virtual_commissioning","arguments":{"scenario":"all"}}}"#,
        )
        .expect("tools/call response");
        assert!(call_resp.contains("\\\"passed\\\":true"));
        assert!(call_resp.contains("\"isError\":false"));
    }
}
