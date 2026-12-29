//! The scan loop: absolute timing, forces, watchdogs, trace, jitter and a safe end.

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use plc_core::{Fieldbus, ForceTable, PlcError, PlcProgram, ProcessImage, ScanContext};

use crate::clock::{monotonic_now_ns, sleep_until_ns};
use crate::error_limit::ErrorLimit;
use crate::hw_watchdog::HardwareWatchdog;
use crate::jitter::{JitterSnapshot, JitterStats};
use crate::pulse::Pulse;
use crate::trace::{TraceCapture, TraceRecorder, TraceSample};
use crate::triple_buffer::{Reader as TripleBufferReader, Writer as TripleBufferWriter};

/// The longest time a bus may need to stop. A bus that takes longer hangs, and the hardware
/// watchdog then resets the PC.
const BUS_STOP_LIMIT: Duration = Duration::from_secs(60);

/// Policy when a scan cycle finishes past its next scheduled deadline.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum OverrunPolicy {
    /// Go on at the next planned start that is still to come. The scans in between are lost, and
    /// the time of the next one counts them.
    SkipMissedCycles,
    /// Keep advancing `next_deadline += period` to preserve long-term phase.
    CatchUp,
}

#[derive(Clone, Debug)]
pub struct EngineConfig {
    /// Nominal scan cycle duration.
    pub period: Duration,
    /// Longest time of one scan, and between the end of one and the start of the next.
    pub watchdog_timeout: Duration,
    /// A scan that takes longer than this never returns. For the thread that watches the pulse.
    pub hang_timeout: Duration,
    /// Optional stop after N cycles.
    pub max_cycles: Option<u64>,
    /// The trace is copied out every this many cycles.
    pub trace_divider: u64,
    /// Behavior on cycle overrun.
    pub overrun_policy: OverrunPolicy,
    /// This many scans in a row with a bus error end the scan. `PlcError::CommunicationLost` does so at once.
    pub max_consecutive_bus_errors: u32,
    /// This many overruns in a row end the scan. `None` means no limit.
    pub max_consecutive_overruns: Option<u32>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            period: Duration::from_micros(1_000),
            watchdog_timeout: Duration::from_millis(20),
            hang_timeout: Duration::from_secs(1),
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

/// Counts the scans with a bus error and says when there are too many.
struct BusErrors {
    limit: ErrorLimit,
    in_this_scan: bool,
    total: u64,
}

impl BusErrors {
    /// Passes on the error when the scan must end.
    fn check(&mut self, result: Result<(), PlcError>) -> Result<bool, PlcError> {
        let Err(error) = result else {
            return Ok(true);
        };
        // A read and a write that fail in the same scan count as one.
        let is_first = !std::mem::replace(&mut self.in_this_scan, true);
        let too_many = is_first && self.limit.add();
        self.total = self.total.saturating_add(u64::from(is_first));
        if error == PlcError::CommunicationLost || too_many {
            return Err(error);
        }
        Ok(false)
    }

    fn end_of_scan(&mut self) {
        if !std::mem::take(&mut self.in_this_scan) {
            self.limit.clear();
        }
    }
}

/// What the bus gave and what the program wrote, without forces, and what the scans so far were
/// like. All of it outlives a run, so it can go on after the bus was started again.
pub struct CyclicEngine<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
> {
    cfg: EngineConfig,
    pulse: Arc<Pulse>,
    image: ProcessImage<DI, DO, AI, AO, AXES>,
    stats: JitterStats,
    trace: TraceRecorder<DI, DO, AI, AO>,
    /// The number of the next scan.
    cycle: u64,
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize, const AXES: usize>
    CyclicEngine<DI, DO, AI, AO, AXES>
{
    /// `pulse` beats once per scan and once per `idle`.
    pub fn new(cfg: EngineConfig, pulse: Arc<Pulse>) -> Self {
        Self {
            cfg,
            pulse,
            image: ProcessImage::new(),
            stats: JitterStats::new(),
            trace: TraceRecorder::new(),
            cycle: 0,
        }
    }

    /// What the bus gave last and what the program wrote last, without forces.
    pub fn image(&self) -> &ProcessImage<DI, DO, AI, AO, AXES> {
        &self.image
    }

    /// Scans with a bus that has started, until `stop` is set or the engine must end by itself.
    /// In both cases the outputs are off and the bus is stopped when this returns. A bus that
    /// can't reach its device may still be busy with that in the background.
    ///
    /// The program runs from the first scan on that has read the inputs. Until then the outputs
    /// are off.
    ///
    /// `open_watchdog` is called just before the first scan.
    ///
    /// `make_frame` builds what other threads see of a scan. It runs in the scan, so it must not
    /// allocate or block.
    pub fn run<F, P, T, M, W>(
        &mut self,
        fieldbus: &mut F,
        program: &mut P,
        stop: &AtomicBool,
        open_watchdog: W,
        channels: &mut ScanChannels<T, DI, DO, AI, AO>,
        mut make_frame: M,
    ) -> EngineReport
    where
        F: Fieldbus<DI, DO, AI, AO, AXES> + ?Sized,
        P: PlcProgram<DI, DO, AI, AO, AXES>,
        T: Copy,
        M: FnMut(u64, &ProcessImage<DI, DO, AI, AO, AXES>, &P, &JitterSnapshot) -> T,
        W: FnOnce() -> HardwareWatchdog,
    {
        program.init();
        let mut hw_watchdog = open_watchdog();
        self.pulse.allow(self.cfg.hang_timeout);
        let mut bus_errors = BusErrors {
            limit: ErrorLimit::new(self.cfg.max_consecutive_bus_errors),
            in_this_scan: false,
            total: 0,
        };
        let exit_error = self
            .scan(
                fieldbus,
                program,
                stop,
                &mut hw_watchdog,
                &mut bus_errors,
                channels,
                &mut make_frame,
            )
            .err();

        // What follows makes everything safe.
        self.pulse.allow(BUS_STOP_LIMIT + self.cfg.hang_timeout);
        self.image.clear_outputs();
        let _ = fieldbus.write_outputs(&self.image);
        hw_watchdog.keep_alive_during(BUS_STOP_LIMIT, || fieldbus.safe_stop());
        hw_watchdog.disarm_and_close();
        self.pulse.allow(self.cfg.hang_timeout);

        if let Some(error) = exit_error {
            program.on_engine_fault(error);
            let code = program.fault_code();
            self.trace
                .record(TraceSample::of_scan(self.cycle, &self.image, code, 0, 0, 0));
            self.trace.freeze();
            channels.trace.publish(self.trace.snapshot());
        }
        program.on_engine_end(&self.image);
        let jitter = self.stats.snapshot();
        channels
            .frames
            .publish(make_frame(self.cycle, &self.image, program, &jitter));

        EngineReport {
            jitter,
            total_bus_errors: bus_errors.total,
            exit_error,
        }
    }

    /// Takes requests and forces while no bus runs. The program must not be in a state in which
    /// it wants outputs on: all of them stay off.
    pub fn idle<P, T, M>(
        &mut self,
        program: &mut P,
        channels: &mut ScanChannels<T, DI, DO, AI, AO>,
        mut make_frame: M,
    ) where
        P: PlcProgram<DI, DO, AI, AO, AXES>,
        T: Copy,
        M: FnMut(u64, &ProcessImage<DI, DO, AI, AO, AXES>, &P, &JitterSnapshot) -> T,
    {
        self.pulse.beat();
        self.image.clear_outputs();
        let mut forced = self.image;
        channels.forces.read().apply_inputs(&mut forced);
        let ctx = self.context(monotonic_now_ns(), self.period_ns(), false);
        program.step(&ctx, &mut forced);
        forced.clear_outputs();
        if channels.trace_rearm.swap(false, Ordering::AcqRel) {
            self.trace.rearm();
            channels.trace.publish(self.trace.snapshot());
        }
        let jitter = self.stats.snapshot();
        channels
            .frames
            .publish(make_frame(self.cycle, &forced, program, &jitter));
    }

    fn period_ns(&self) -> u64 {
        u64::try_from(self.cfg.period.as_nanos().max(1)).unwrap_or(u64::MAX)
    }

    fn context(&self, now_ns: u64, elapsed_ns: u64, overrun: bool) -> ScanContext {
        let period_ns = self.period_ns();
        ScanContext {
            cycle: self.cycle,
            period_ns,
            elapsed_ns,
            monotonic_ns: now_ns,
            dt_secs: elapsed_ns as f64 / 1_000_000_000.0,
            overrun,
        }
    }

    /// An error ends the scan.
    #[allow(clippy::too_many_arguments)] // the parts of `run`
    fn scan<F, P, T, M>(
        &mut self,
        fieldbus: &mut F,
        program: &mut P,
        stop: &AtomicBool,
        hw_watchdog: &mut HardwareWatchdog,
        bus_errors: &mut BusErrors,
        channels: &mut ScanChannels<T, DI, DO, AI, AO>,
        make_frame: &mut M,
    ) -> Result<(), PlcError>
    where
        F: Fieldbus<DI, DO, AI, AO, AXES> + ?Sized,
        P: PlcProgram<DI, DO, AI, AO, AXES>,
        T: Copy,
        M: FnMut(u64, &ProcessImage<DI, DO, AI, AO, AXES>, &P, &JitterSnapshot) -> T,
    {
        let period_ns = self.period_ns();
        let max_dc_steer_ns = (period_ns / 10).max(1_000) as i64;
        let watchdog_ns = self
            .cfg
            .watchdog_timeout
            .as_nanos()
            .max(u128::from(period_ns)) as u64;
        let trace_divider = self.cfg.trace_divider.max(1);
        let hw_watchdog_divider = (250_000_000 / period_ns).max(1);

        let mut inputs_are_known = false;
        let mut prev_overrun = false;
        let mut consecutive_overruns: u32 = 0;
        let mut last_end_ns = None;
        // From the planned start of the last scan to that of this one, in scan times. Always whole
        // ones, so that a timer takes as many scans as in a scenario.
        let mut scan_times = 1;
        let mut is_first = true;
        let mut next_deadline_ns = monotonic_now_ns().saturating_add(period_ns);

        while !stop.load(Ordering::Relaxed) {
            let cycle = self.cycle;
            if self.cfg.max_cycles.is_some_and(|limit| cycle >= limit) {
                break;
            }

            sleep_until_ns(next_deadline_ns);
            self.pulse.beat();
            let scan_start_ns = monotonic_now_ns();
            // The PC can have held up this scan for so long that others should have started since.
            let skips = self.cfg.overrun_policy == OverrunPolicy::SkipMissedCycles;
            let whole_periods = |ns: u64| if skips { ns / period_ns } else { 0 };
            let missed = whole_periods(scan_start_ns.saturating_sub(next_deadline_ns));
            let planned_start_ns = next_deadline_ns.saturating_add(missed * period_ns);
            // Nothing ran before the first scan, so nothing was lost.
            let lost = if is_first { 0 } else { missed };
            is_first = false;
            let elapsed_ns = (scan_times + lost).saturating_mul(period_ns);
            let wakeup_jitter_ns =
                i64::try_from(i128::from(scan_start_ns) - i128::from(next_deadline_ns))
                    .unwrap_or(i64::MAX);
            let pause_ns = last_end_ns.map_or(0, |end| scan_start_ns.saturating_sub(end));
            if pause_ns > watchdog_ns {
                return Err(PlcError::ScanLate { us: us(pause_ns) });
            }

            inputs_are_known |= bus_errors.check(fieldbus.read_inputs(&mut self.image))?;

            // Forces go on a copy, so nothing of them is left when they are removed.
            let forces = channels.forces.read();
            let mut forced = self.image;
            forces.apply_inputs(&mut forced);

            if inputs_are_known {
                program.step(
                    &self.context(scan_start_ns, elapsed_ns, prev_overrun),
                    &mut forced,
                );
            }

            if inputs_are_known && program.outputs_enabled() {
                self.image.copy_outputs_from(&forced);
                forces.apply_outputs(&mut forced);
            } else {
                program.apply_safe_outputs(&mut self.image);
                program.apply_safe_outputs(&mut forced);
            }

            bus_errors.check(fieldbus.write_outputs(&forced))?;
            bus_errors.end_of_scan();

            let scan_end_ns = monotonic_now_ns();
            let exec_ns = scan_end_ns.saturating_sub(scan_start_ns);
            last_end_ns = Some(scan_end_ns);
            if cycle.is_multiple_of(hw_watchdog_divider) {
                hw_watchdog.keepalive();
            }

            let planned_next = next_deadline_ns.saturating_add(period_ns);
            let overrun = scan_end_ns > planned_next;
            self.stats.record(wakeup_jitter_ns, exec_ns, overrun);
            if exec_ns > watchdog_ns {
                return Err(PlcError::ScanTooLong { us: us(exec_ns) });
            }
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
                self.trace.rearm();
            }
            let tasks_run = if inputs_are_known {
                program.tasks_run()
            } else {
                0
            };
            let froze = self.trace.record(TraceSample::of_scan(
                cycle,
                &forced,
                program.fault_code(),
                wakeup_jitter_ns,
                exec_ns,
                tasks_run,
            ));
            let due = !self.trace.is_frozen() && cycle.is_multiple_of(trace_divider);
            if rearmed || froze || due {
                channels.trace.publish(self.trace.snapshot());
            }
            channels
                .frames
                .publish(make_frame(cycle, &forced, program, &self.stats.snapshot()));

            // Apply bounded Distributed Clocks (DC) phase correction when synchronized.
            let dc_adjust_ns = fieldbus
                .clock_sync_offset()
                .adjust_ns
                .clamp(-max_dc_steer_ns, max_dc_steer_ns);
            (next_deadline_ns, scan_times) = if overrun && skips {
                // The next planned start that is still to come.
                let times = whole_periods(scan_end_ns.saturating_sub(planned_start_ns)) + 1;
                (planned_start_ns.saturating_add(times * period_ns), times)
            } else {
                (planned_next.saturating_add_signed(dc_adjust_ns), 1)
            };
            prev_overrun = overrun;
            self.cycle = cycle.saturating_add(1);
        }
        Ok(())
    }
}

fn us(ns: u64) -> u32 {
    u32::try_from(ns / 1_000).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests;
