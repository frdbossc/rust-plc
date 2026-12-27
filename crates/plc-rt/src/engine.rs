//! The scan loop: absolute timing, forces, watchdogs, trace, jitter and a safe end.

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use plc_core::{
    Fieldbus, ForceTable, PlcError, PlcProgram, ProcessImage, ScanContext, SoftwareWatchdog,
};

use crate::clock::{monotonic_now_ns, sleep_until_ns};
use crate::hw_watchdog::HardwareWatchdog;
use crate::jitter::{JitterSnapshot, JitterStats};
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
    /// Nominal scan cycle duration.
    pub period: Duration,
    /// Longest time between the end of one scan and the start of the next.
    pub watchdog_timeout: Duration,
    /// Optional stop after N cycles.
    pub max_cycles: Option<u64>,
    /// The trace is copied out every this many cycles.
    pub trace_divider: u64,
    /// Behavior on cycle overrun.
    pub overrun_policy: OverrunPolicy,
    /// This many bus errors in a row end the scan. `PlcError::CommunicationLost` does so at once.
    pub max_consecutive_bus_errors: u32,
    /// This many overruns in a row end the scan. `None` means no limit.
    pub max_consecutive_overruns: Option<u32>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            period: Duration::from_micros(1_000),
            watchdog_timeout: Duration::from_millis(20),
            max_cycles: None,
            trace_divider: 50,
            overrun_policy: OverrunPolicy::SkipMissedCycles,
            max_consecutive_bus_errors: 3,
            max_consecutive_overruns: None,
        }
    }
}

/// The scan's side of the lock-free buffers to the other threads.
pub struct ScanChannels<T, const DI: usize, const DO: usize, const AI: usize, const AO: usize> {
    /// Gets one frame per scan, and a last one at the end.
    pub frames: TripleBufferWriter<T>,
    pub forces: TripleBufferReader<ForceTable<DI, DO, AI, AO>>,
    pub trace: TripleBufferWriter<TraceCapture<DI, DO, AI, AO>>,
    /// Set by another thread to start a new trace.
    pub trace_rearm: Arc<AtomicBool>,
}

/// Summary returned when the cyclic engine exits.
#[derive(Clone, Debug)]
pub struct EngineReport {
    pub jitter: JitterSnapshot,
    pub total_bus_errors: u64,
    /// Why the engine ended by itself. `None` after a normal stop.
    pub exit_error: Option<PlcError>,
}

/// Fixed-period cyclic PLC runtime loop.
pub struct CyclicEngine {
    cfg: EngineConfig,
}

/// Counts bus errors and says when there are too many.
struct BusErrors {
    limit: u32,
    consecutive: u32,
    total: u64,
}

impl BusErrors {
    /// Passes on the error when the scan must end.
    fn check(&mut self, result: Result<(), PlcError>) -> Result<bool, PlcError> {
        let Err(error) = result else {
            return Ok(true);
        };
        self.total = self.total.saturating_add(1);
        self.consecutive = self.consecutive.saturating_add(1);
        if error == PlcError::CommunicationLost || self.consecutive >= self.limit {
            return Err(error);
        }
        Ok(false)
    }
}

impl CyclicEngine {
    pub fn new(cfg: EngineConfig) -> Self {
        Self { cfg }
    }

    /// Runs until `stop` is set or the engine must end by itself. In both cases the outputs are
    /// off and the bus is stopped when this returns.
    ///
    /// `make_frame` builds what other threads see of a scan. It runs in the scan, so it must not
    /// allocate or block.
    pub fn run<
        const DI: usize,
        const DO: usize,
        const AI: usize,
        const AO: usize,
        const AXES: usize,
        F,
        P,
        T,
        M,
    >(
        &self,
        fieldbus: &mut F,
        program: &mut P,
        stop: &AtomicBool,
        mut hw_watchdog: HardwareWatchdog,
        mut channels: ScanChannels<T, DI, DO, AI, AO>,
        mut make_frame: M,
    ) -> EngineReport
    where
        F: Fieldbus<DI, DO, AI, AO, AXES> + ?Sized,
        P: PlcProgram<DI, DO, AI, AO, AXES>,
        T: Copy,
        M: FnMut(u64, &ProcessImage<DI, DO, AI, AO, AXES>, &P, &JitterSnapshot) -> T,
    {
        let period_ns = u64::try_from(self.cfg.period.as_nanos().max(1)).unwrap_or(u64::MAX);
        let max_dc_steer_ns = (period_ns / 10).max(1_000) as i64;
        let dt_secs = period_ns as f64 / 1_000_000_000.0;
        let watchdog_ns = self
            .cfg
            .watchdog_timeout
            .as_nanos()
            .max(u128::from(period_ns)) as u64;
        let trace_divider = self.cfg.trace_divider.max(1);
        let hw_watchdog_divider = (250_000_000 / period_ns).max(1);

        // What the bus gave and what the program wrote, without forces. Forces go on a copy, so
        // nothing of them is left when they are removed.
        let mut image = ProcessImage::<DI, DO, AI, AO, AXES>::new();
        let mut stats = JitterStats::new();
        let mut trace = TraceRecorder::new();
        let mut bus_errors = BusErrors {
            limit: self.cfg.max_consecutive_bus_errors.max(1),
            consecutive: 0,
            total: 0,
        };
        let mut cycle: u64 = 0;

        // An error in here ends the scan; what follows makes everything safe.
        let mut scan = || -> Result<(), PlcError> {
            fieldbus.init()?;
            program.init();

            let mut watchdog = SoftwareWatchdog::new(watchdog_ns);
            let mut prev_overrun = false;
            let mut consecutive_overruns: u32 = 0;
            let mut next_deadline_ns = monotonic_now_ns().saturating_add(period_ns);

            while !stop.load(Ordering::Relaxed) {
                if self.cfg.max_cycles.is_some_and(|limit| cycle >= limit) {
                    break;
                }

                sleep_until_ns(next_deadline_ns);
                let scan_start_ns = monotonic_now_ns();
                let wakeup_jitter_ns =
                    i64::try_from(i128::from(scan_start_ns) - i128::from(next_deadline_ns))
                        .unwrap_or(i64::MAX);

                if !watchdog.check(scan_start_ns) {
                    return Err(PlcError::WatchdogTimeout);
                }

                let read_ok = bus_errors.check(fieldbus.read_inputs(&mut image))?;

                let forces = channels.forces.read();
                let mut forced = image;
                forces.apply_inputs(&mut forced);

                let ctx = ScanContext {
                    cycle,
                    period_ns,
                    monotonic_ns: scan_start_ns,
                    dt_secs,
                    overrun: prev_overrun,
                };
                program.step(&ctx, &mut forced);

                if program.outputs_enabled() {
                    image.copy_outputs_from(&forced);
                    forces.apply_outputs(&mut forced);
                } else {
                    image.clear_outputs();
                    forced.clear_outputs();
                }

                let write_ok = bus_errors.check(fieldbus.write_outputs(&forced))?;
                if read_ok && write_ok {
                    bus_errors.consecutive = 0;
                }

                let scan_end_ns = monotonic_now_ns();
                let exec_ns = scan_end_ns.saturating_sub(scan_start_ns);
                watchdog.kick(scan_end_ns);
                if cycle.is_multiple_of(hw_watchdog_divider) {
                    hw_watchdog.keepalive();
                }

                let planned_next = next_deadline_ns.saturating_add(period_ns);
                let overrun = scan_end_ns > planned_next;
                stats.record(wakeup_jitter_ns, exec_ns, overrun);
                if overrun {
                    consecutive_overruns = consecutive_overruns.saturating_add(1);
                    if self
                        .cfg
                        .max_consecutive_overruns
                        .is_some_and(|limit| consecutive_overruns >= limit.max(1))
                    {
                        return Err(PlcError::ScanOverrunLimit {
                            consecutive: consecutive_overruns,
                        });
                    }
                } else {
                    consecutive_overruns = 0;
                }

                let rearmed = channels.trace_rearm.swap(false, Ordering::AcqRel);
                if rearmed {
                    trace.rearm();
                }
                let froze = trace.record(TraceSample::of_scan(
                    cycle,
                    &forced,
                    program.fault_code(),
                    wakeup_jitter_ns,
                    exec_ns,
                ));
                let due = !trace.is_frozen() && cycle.is_multiple_of(trace_divider);
                if rearmed || froze || due {
                    channels.trace.publish(trace.snapshot());
                }
                channels
                    .frames
                    .publish(make_frame(cycle, &forced, program, &stats.snapshot()));

                // Apply bounded Distributed Clocks (DC) phase correction when synchronized.
                let dc_adjust_ns = fieldbus
                    .clock_sync_offset()
                    .adjust_ns
                    .clamp(-max_dc_steer_ns, max_dc_steer_ns);
                next_deadline_ns = match (overrun, self.cfg.overrun_policy) {
                    (true, OverrunPolicy::SkipMissedCycles) => {
                        scan_end_ns.saturating_add(period_ns)
                    }
                    _ => planned_next.saturating_add_signed(dc_adjust_ns),
                };
                prev_overrun = overrun;
                cycle = cycle.saturating_add(1);
            }
            Ok(())
        };
        let exit_error = scan().err();

        image.clear_outputs();
        let _ = fieldbus.write_outputs(&image);
        fieldbus.safe_stop();
        // After a watchdog trip the hardware watchdog stays armed, and resets the PC if set up.
        if exit_error != Some(PlcError::WatchdogTimeout) {
            hw_watchdog.disarm_and_close();
        }

        if let Some(error) = exit_error {
            program.on_engine_fault(error);
            let code = program.fault_code();
            trace.record(TraceSample::of_scan(cycle, &image, code, 0, 0));
            trace.freeze(); // no more scans follow
            channels.trace.publish(trace.snapshot());
        }
        let jitter = stats.snapshot();
        channels
            .frames
            .publish(make_frame(cycle, &image, program, &jitter));

        EngineReport {
            jitter,
            total_bus_errors: bus_errors.total,
            exit_error,
        }
    }
}

#[cfg(test)]
mod tests;
