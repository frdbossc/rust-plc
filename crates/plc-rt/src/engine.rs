//! Deterministic cyclic scan engine combining RT thread setup, absolute
//! monotonic timing, Distributed Clocks (DC) phase-lock steering, IO forcing,
//! software + hardware `/dev/watchdog` supervision, 1 kHz fault trace recording,
//! jitter histograms, and safe shutdown.

use core::sync::atomic::{AtomicBool, Ordering};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use plc_core::{
    Fieldbus, ForceTable, PlcError, PlcProgram, ProcessImage, ScanContext, SoftwareWatchdog,
};

use crate::clock::{monotonic_now_ns, sleep_until_ns};
use crate::hw_watchdog::HardwareWatchdog;
use crate::jitter::{JitterSnapshot, JitterStats};
use crate::linux::{apply_rt_settings, RtApplyReport, RtConfig};
use crate::trace::{TraceCapture, TraceRecorder, TraceSample};
use crate::triple_buffer::{Reader as TripleBufferReader, Writer as TripleBufferWriter};

/// Policy when a scan cycle finishes past its next scheduled deadline.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OverrunPolicy {
    /// Reset the next deadline to `now + period` (prevents burst catch-up storms).
    SkipMissedCycles,
    /// Keep advancing `next_deadline += period` to preserve long-term phase.
    CatchUp,
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Nominal scan cycle duration (e.g., 1 ms = `1_000_000` ns).
    pub period: Duration,
    /// Software scan watchdog timeout (should be several cycle periods).
    pub watchdog_timeout: Duration,
    /// Optional Linux hardware watchdog device (e.g., `/dev/watchdog`) and timeout in seconds.
    pub hw_watchdog_device: Option<(PathBuf, u32)>,
    /// Optional stop after N cycles (useful for automated benchmarks).
    pub max_cycles: Option<u64>,
    /// Publish a telemetry snapshot every `telemetry_divider` cycles.
    pub telemetry_divider: u64,
    /// Linux RT scheduling/affinity/memory policy.
    pub rt: RtConfig,
    /// Behavior on cycle overrun.
    pub overrun_policy: OverrunPolicy,
    /// Consecutive transient fieldbus read/write errors tolerated before tripping
    /// to safe state (default: 3). `PlcError::CommunicationLost` always trips immediately.
    pub max_consecutive_bus_errors: u32,
    /// Optional limit on consecutive scan-cycle overruns before tripping to safe state.
    /// Set to `Some(5)` on real `PREEMPT_RT` production machines; `None` for non-RT dev runs.
    pub max_consecutive_overruns: Option<u32>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            period: Duration::from_micros(1_000),
            watchdog_timeout: Duration::from_millis(20),
            hw_watchdog_device: None,
            max_cycles: None,
            telemetry_divider: 50,
            rt: RtConfig::default(),
            overrun_policy: OverrunPolicy::SkipMissedCycles,
            max_consecutive_bus_errors: 3,
            max_consecutive_overruns: None,
        }
    }
}

/// Optional commissioning channels attached to the cyclic RT loop.
pub struct CommissioningChannels<const DI: usize, const DO: usize, const AI: usize, const AO: usize>
{
    pub force_reader: TripleBufferReader<ForceTable<DI, DO, AI, AO>>,
    pub trace_writer: TripleBufferWriter<TraceCapture>,
    pub trace_rearm_flag: Arc<AtomicBool>,
}

/// Summary returned when the cyclic engine exits.
#[derive(Clone, Debug)]
pub struct EngineReport {
    pub rt_report: RtApplyReport,
    pub hw_watchdog_armed: bool,
    pub jitter: JitterSnapshot,
    pub total_bus_errors: u64,
    pub exit_error: Option<PlcError>,
}

/// Fixed-period cyclic PLC runtime loop.
pub struct CyclicEngine {
    cfg: EngineConfig,
}

impl CyclicEngine {
    pub fn new(cfg: EngineConfig) -> Self {
        Self { cfg }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run_with_commissioning<
        const DI: usize,
        const DO: usize,
        const AI: usize,
        const AO: usize,
        const AXES: usize,
        F,
        P,
        T,
        S,
        Tr,
    >(
        &self,
        fieldbus: &mut F,
        program: &mut P,
        stop_flag: Arc<AtomicBool>,
        mut telemetry_writer: TripleBufferWriter<T>,
        mut commissioning: Option<CommissioningChannels<DI, DO, AI, AO>>,
        mut build_telemetry: S,
        mut extract_trace_sample: Tr,
    ) -> EngineReport
    where
        F: Fieldbus<DI, DO, AI, AO, AXES>,
        P: PlcProgram<DI, DO, AI, AO, AXES>,
        T: Copy,
        S: FnMut(u64, &ProcessImage<DI, DO, AI, AO, AXES>, &P, &JitterSnapshot, usize) -> T,
        Tr: FnMut(u64, &ProcessImage<DI, DO, AI, AO, AXES>, &P, i64, u64) -> TraceSample,
    {
        let mut rt_report = apply_rt_settings(&self.cfg.rt);

        let mut hw_wdt = match &self.cfg.hw_watchdog_device {
            Some((path, timeout_s)) => match HardwareWatchdog::open_device(path, *timeout_s) {
                Ok(w) => w,
                Err(warn) => {
                    rt_report
                        .warnings
                        .push(format!("hardware watchdog disabled ({warn})"));
                    HardwareWatchdog::disabled()
                }
            },
            None => HardwareWatchdog::disabled(),
        };
        let hw_watchdog_armed = hw_wdt.is_active();

        let period_ns = self.cfg.period.as_nanos().max(1) as u64;
        let max_dc_steer_ns = (period_ns / 10).max(1_000) as i64;
        let dt_secs = period_ns as f64 / 1_000_000_000.0;
        let watchdog_ns = self.cfg.watchdog_timeout.as_nanos().max(period_ns as u128) as u64;
        let divider = self.cfg.telemetry_divider.max(1);
        let hw_wdt_divider =
            ((Duration::from_millis(250).as_nanos() / period_ns as u128).max(1)) as u64;

        let mut image = ProcessImage::<DI, DO, AI, AO, AXES>::new();
        let mut stats = JitterStats::new();
        let mut watchdog = SoftwareWatchdog::new(watchdog_ns);
        let mut trace_recorder = TraceRecorder::new();

        if let Err(err) = fieldbus.init() {
            fieldbus.safe_stop();
            hw_wdt.disarm_and_close();
            return EngineReport {
                rt_report,
                hw_watchdog_armed,
                jitter: stats.snapshot(),
                total_bus_errors: 1,
                exit_error: Some(err),
            };
        }

        program.init();

        let mut cycle: u64 = 0;
        let mut prev_overrun = false;
        let mut consecutive_overruns: u32 = 0;
        let mut consecutive_bus_errors: u32 = 0;
        let mut total_bus_errors: u64 = 0;
        let max_bus_errors = self.cfg.max_consecutive_bus_errors.max(1);
        let mut exit_error: Option<PlcError> = None;
        let mut next_deadline_ns = monotonic_now_ns().saturating_add(period_ns);
        let mut active_forces = 0usize;

        while !stop_flag.load(Ordering::Relaxed) {
            if let Some(limit) = self.cfg.max_cycles {
                if cycle >= limit {
                    break;
                }
            }

            sleep_until_ns(next_deadline_ns);
            let scan_start_ns = monotonic_now_ns();
            let wakeup_jitter_ns = scan_start_ns as i128 - next_deadline_ns as i128;
            let wakeup_jitter_i64 =
                wakeup_jitter_ns.clamp(i64::MIN as i128, i64::MAX as i128) as i64;

            if !watchdog.check(scan_start_ns) {
                program.on_fault(&mut image);
                image.clear_outputs();
                let _ = fieldbus.write_outputs(&image);
                exit_error = Some(PlcError::WatchdogTimeout);
                break;
            }

            let mut scan_bus_error = false;
            if let Err(err) = fieldbus.read_inputs(&mut image) {
                scan_bus_error = true;
                total_bus_errors = total_bus_errors.saturating_add(1);
                consecutive_bus_errors = consecutive_bus_errors.saturating_add(1);
                if err == PlcError::CommunicationLost || consecutive_bus_errors >= max_bus_errors {
                    program.on_fault(&mut image);
                    image.clear_outputs();
                    let _ = fieldbus.write_outputs(&image);
                    exit_error = Some(err);
                    break;
                }
            }

            // Apply forced inputs (if any commissioning forces are active).
            if let Some(ref mut comm) = commissioning {
                if comm.trace_rearm_flag.swap(false, Ordering::AcqRel) {
                    trace_recorder.rearm();
                }
                let forces = comm.force_reader.read();
                active_forces = forces.active_count();
                if active_forces > 0 {
                    forces.apply_inputs(&mut image);
                }
            }

            let ctx = ScanContext {
                cycle,
                period_ns,
                monotonic_ns: scan_start_ns,
                dt_secs,
                overrun: prev_overrun,
            };
            program.step(&ctx, &mut image);

            // Apply forced outputs before transmitting to fieldbus.
            if let Some(ref mut comm) = commissioning {
                if active_forces > 0 {
                    comm.force_reader.read().apply_outputs(&mut image);
                }
            }

            if let Err(err) = fieldbus.write_outputs(&image) {
                scan_bus_error = true;
                total_bus_errors = total_bus_errors.saturating_add(1);
                consecutive_bus_errors = consecutive_bus_errors.saturating_add(1);
                if err == PlcError::CommunicationLost || consecutive_bus_errors >= max_bus_errors {
                    program.on_fault(&mut image);
                    image.clear_outputs();
                    let _ = fieldbus.write_outputs(&image);
                    exit_error = Some(err);
                    break;
                }
            }

            if !scan_bus_error {
                consecutive_bus_errors = 0;
            }

            let scan_end_ns = monotonic_now_ns();
            let exec_ns = scan_end_ns.saturating_sub(scan_start_ns);
            watchdog.kick(scan_end_ns);

            if cycle.is_multiple_of(hw_wdt_divider) {
                hw_wdt.keepalive();
            }

            let planned_next = next_deadline_ns.saturating_add(period_ns);
            let overrun = scan_end_ns > planned_next;
            stats.record(wakeup_jitter_i64, exec_ns, overrun);

            if overrun {
                consecutive_overruns = consecutive_overruns.saturating_add(1);
                if let Some(limit) = self.cfg.max_consecutive_overruns {
                    if limit > 0 && consecutive_overruns >= limit {
                        program.on_fault(&mut image);
                        image.clear_outputs();
                        let _ = fieldbus.write_outputs(&image);
                        exit_error = Some(PlcError::ScanOverrunLimit {
                            consecutive: consecutive_overruns,
                        });
                        break;
                    }
                }
            } else {
                consecutive_overruns = 0;
            }

            if let Some(ref mut comm) = commissioning {
                let sample =
                    extract_trace_sample(cycle, &image, program, wakeup_jitter_i64, exec_ns);
                let newly_frozen = trace_recorder.record(sample);
                if newly_frozen || cycle.is_multiple_of(divider) {
                    comm.trace_writer.publish(trace_recorder.snapshot());
                }
            }

            if cycle.is_multiple_of(divider) {
                let snap = stats.snapshot();
                let frame = build_telemetry(cycle, &image, program, &snap, active_forces);
                telemetry_writer.publish(frame);
            }

            // Apply bounded Distributed Clocks (DC) phase correction when synchronized.
            let dc_adj = fieldbus
                .clock_sync_offset()
                .adjust_ns
                .clamp(-max_dc_steer_ns, max_dc_steer_ns);
            let steered_next = if dc_adj >= 0 {
                planned_next.saturating_add(dc_adj as u64)
            } else {
                planned_next.saturating_sub(dc_adj.unsigned_abs())
            };

            next_deadline_ns = match (overrun, self.cfg.overrun_policy) {
                (true, OverrunPolicy::SkipMissedCycles) => scan_end_ns.saturating_add(period_ns),
                _ => steered_next,
            };
            prev_overrun = overrun;
            cycle = cycle.saturating_add(1);
        }

        // Always leave physical outputs and drives in a safe de-energized state on exit
        // (clear_outputs deliberately overrides any commissioning output forces on shutdown).
        image.clear_outputs();
        let _ = fieldbus.write_outputs(&image);
        fieldbus.safe_stop();

        if exit_error != Some(PlcError::WatchdogTimeout) {
            hw_wdt.disarm_and_close();
        }

        let final_snap = stats.snapshot();
        if let Some(ref mut comm) = commissioning {
            comm.trace_writer.publish(trace_recorder.snapshot());
        }
        let final_frame = build_telemetry(cycle, &image, program, &final_snap, active_forces);
        telemetry_writer.publish(final_frame);

        EngineReport {
            rt_report,
            hw_watchdog_armed,
            jitter: final_snap,
            total_bus_errors,
            exit_error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::triple_buffer::triple_buffer;

    struct FaultInjectBus {
        cycle: u64,
        fail_on_cycles: Vec<(u64, PlcError)>,
        safe_stopped: bool,
        last_dq0: u8,
    }

    impl Fieldbus<1, 1, 1, 1, 1> for FaultInjectBus {
        fn init(&mut self) -> Result<(), PlcError> {
            Ok(())
        }
        fn read_inputs(
            &mut self,
            _image: &mut ProcessImage<1, 1, 1, 1, 1>,
        ) -> Result<(), PlcError> {
            let cur = self.cycle;
            self.cycle += 1;
            if let Some((_, err)) = self.fail_on_cycles.iter().find(|(c, _)| *c == cur) {
                return Err(*err);
            }
            Ok(())
        }
        fn write_outputs(&mut self, image: &ProcessImage<1, 1, 1, 1, 1>) -> Result<(), PlcError> {
            self.last_dq0 = u8::from(image.dq.get(0, 0));
            Ok(())
        }
        fn is_operational(&self) -> bool {
            !self.safe_stopped
        }
        fn name(&self) -> &str {
            "FaultInjectBus"
        }
        fn safe_stop(&mut self) {
            self.safe_stopped = true;
        }
    }

    struct DummyProgram {
        faulted: bool,
        sleep_per_step_us: u64,
    }

    impl PlcProgram<1, 1, 1, 1, 1> for DummyProgram {
        fn step(&mut self, _ctx: &ScanContext, image: &mut ProcessImage<1, 1, 1, 1, 1>) {
            image.dq.set(0, 0, true);
            if self.sleep_per_step_us > 0 {
                std::thread::sleep(Duration::from_micros(self.sleep_per_step_us));
            }
        }
        fn on_fault(&mut self, image: &mut ProcessImage<1, 1, 1, 1, 1>) {
            self.faulted = true;
            image.clear_outputs();
        }
    }

    #[test]
    fn tolerates_transient_bus_glitch_but_trips_on_consecutive_errors() {
        // 1 transient glitch on cycle 1 -> tolerated when threshold is 3.
        let cfg = EngineConfig {
            period: Duration::from_micros(200),
            max_cycles: Some(6),
            rt: RtConfig {
                cpu_core: None,
                fifo_priority: None,
                lock_memory: false,
                prefault_stack_bytes: 0,
            },
            max_consecutive_bus_errors: 3,
            ..EngineConfig::default()
        };
        let mut bus = FaultInjectBus {
            cycle: 0,
            fail_on_cycles: vec![(1, PlcError::FieldbusFault)],
            safe_stopped: false,
            last_dq0: 0,
        };
        let mut prog = DummyProgram {
            faulted: false,
            sleep_per_step_us: 0,
        };
        let (tx, _rx) = triple_buffer(0u64);
        let rep = CyclicEngine::new(cfg.clone()).run_with_commissioning(
            &mut bus,
            &mut prog,
            Arc::new(AtomicBool::new(false)),
            tx,
            None,
            |c, _, _, _, _| c,
            |_, _, _, _, _| TraceSample::default(),
        );
        assert_eq!(rep.exit_error, None);
        assert_eq!(rep.total_bus_errors, 1);
        assert!(!prog.faulted);
        assert_eq!(bus.last_dq0, 0, "shutdown must de-energize outputs");

        // 3 consecutive errors (cycles 1, 2, 3) -> must trip to safe state.
        let mut bus2 = FaultInjectBus {
            cycle: 0,
            fail_on_cycles: vec![
                (1, PlcError::FieldbusFault),
                (2, PlcError::FieldbusFault),
                (3, PlcError::FieldbusFault),
            ],
            safe_stopped: false,
            last_dq0: 0,
        };
        let mut prog2 = DummyProgram {
            faulted: false,
            sleep_per_step_us: 0,
        };
        let (tx2, _rx2) = triple_buffer(0u64);
        let rep2 = CyclicEngine::new(cfg).run_with_commissioning(
            &mut bus2,
            &mut prog2,
            Arc::new(AtomicBool::new(false)),
            tx2,
            None,
            |c, _, _, _, _| c,
            |_, _, _, _, _| TraceSample::default(),
        );
        assert_eq!(rep2.exit_error, Some(PlcError::FieldbusFault));
        assert!(prog2.faulted);
        assert!(bus2.safe_stopped);
        assert_eq!(bus2.last_dq0, 0);
    }

    #[test]
    fn communication_lost_and_overrun_limit_trip_to_safe_state() {
        let cfg = EngineConfig {
            period: Duration::from_micros(200),
            max_cycles: Some(10),
            rt: RtConfig {
                cpu_core: None,
                fifo_priority: None,
                lock_memory: false,
                prefault_stack_bytes: 0,
            },
            max_consecutive_bus_errors: 5,
            max_consecutive_overruns: Some(2),
            ..EngineConfig::default()
        };

        // Immediate CommunicationLost trip (ignores threshold of 5).
        let mut bus = FaultInjectBus {
            cycle: 0,
            fail_on_cycles: vec![(1, PlcError::CommunicationLost)],
            safe_stopped: false,
            last_dq0: 0,
        };
        let mut prog = DummyProgram {
            faulted: false,
            sleep_per_step_us: 0,
        };
        let (tx, _rx) = triple_buffer(0u64);
        let rep = CyclicEngine::new(cfg.clone()).run_with_commissioning(
            &mut bus,
            &mut prog,
            Arc::new(AtomicBool::new(false)),
            tx,
            None,
            |c, _, _, _, _| c,
            |_, _, _, _, _| TraceSample::default(),
        );
        assert_eq!(rep.exit_error, Some(PlcError::CommunicationLost));
        assert!(prog.faulted);
        assert!(bus.safe_stopped);

        // Consecutive overrun trip: step sleeps 500 us inside a 200 us period.
        let mut bus_ovr = FaultInjectBus {
            cycle: 0,
            fail_on_cycles: vec![],
            safe_stopped: false,
            last_dq0: 0,
        };
        let mut prog_ovr = DummyProgram {
            faulted: false,
            sleep_per_step_us: 500,
        };
        let (tx2, _rx2) = triple_buffer(0u64);
        let rep_ovr = CyclicEngine::new(cfg).run_with_commissioning(
            &mut bus_ovr,
            &mut prog_ovr,
            Arc::new(AtomicBool::new(false)),
            tx2,
            None,
            |c, _, _, _, _| c,
            |_, _, _, _, _| TraceSample::default(),
        );
        assert_eq!(
            rep_ovr.exit_error,
            Some(PlcError::ScanOverrunLimit { consecutive: 2 })
        );
        assert!(prog_ovr.faulted);
        assert!(bus_ovr.safe_stopped);
        assert_eq!(bus_ovr.last_dq0, 0);
    }
}
