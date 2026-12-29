//! Execution context and trait implemented by PLC user control programs.

use crate::types::{PlcError, ProcessImage};

/// Per-cycle timing metadata supplied to the PLC program.
#[derive(Copy, Clone, Debug, Default)]
pub struct ScanContext {
    /// Monotonically increasing scan cycle counter.
    pub cycle: u64,
    /// Configured nominal cycle period in nanoseconds.
    pub period_ns: u64,
    /// From the planned start of the previous scan to that of this one: `period_ns`, or a multiple
    /// of it when scans were lost. `0` when the caller does not measure real elapsed time (see
    /// [`elapsed_or_period_ns`](Self::elapsed_or_period_ns)).
    pub elapsed_ns: u64,
    /// Monotonic clock timestamp at start of scan in nanoseconds.
    pub monotonic_ns: u64,
    /// Timestep in seconds (`elapsed_ns / 1e9`, or nominal `period_ns / 1e9`).
    pub dt_secs: f64,
    /// `true` if the previous cycle exceeded its deadline.
    pub overrun: bool,
}

impl ScanContext {
    /// The scan time with lost scans when it is known, otherwise the nominal `period_ns`.
    pub const fn elapsed_or_period_ns(&self) -> u64 {
        if self.elapsed_ns > 0 {
            self.elapsed_ns
        } else {
            self.period_ns
        }
    }
}

/// Deterministic cyclic control program interface.
pub trait PlcProgram<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
>
{
    /// Called once before the first cyclic scan.
    fn init(&mut self) {}

    /// Executed strictly once per scan cycle after `read_inputs` and before `write_outputs`.
    fn step(&mut self, ctx: &ScanContext, io: &mut ProcessImage<DI, DO, AI, AO, AXES>);

    /// Asked after each `step`. When false, [`apply_safe_outputs`](Self::apply_safe_outputs)
    /// overrides the outputs (including forced ones) in this scan.
    fn outputs_enabled(&self) -> bool {
        true
    }

    /// Applies the safe output state when `outputs_enabled()` is false. Defaults to clearing all
    /// outputs and stopping all axes.
    fn apply_safe_outputs(&self, io: &mut ProcessImage<DI, DO, AI, AO, AXES>) {
        io.clear_outputs();
    }

    /// Asked after each `step`. 0 means no fault. The trace triggers when it leaves 0.
    fn fault_code(&self) -> u16 {
        0
    }

    /// Asked after each `step`. Bit `i` is set if task `i` ran in this scan.
    fn tasks_run(&self) -> u16 {
        0
    }

    /// Called once when the engine ends by itself. The engine has turned the outputs off.
    fn on_engine_fault(&mut self, _error: PlcError) {}

    /// Called once at the end of a run, whatever ended it, after `on_engine_fault` and before
    /// others see the last scan. The outputs in `io` are off.
    fn on_engine_end(&mut self, _io: &ProcessImage<DI, DO, AI, AO, AXES>) {}
}
