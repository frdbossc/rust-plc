//! Execution context and trait implemented by PLC user control programs.

use crate::types::{PlcError, ProcessImage};

/// Per-cycle timing metadata supplied to the PLC program.
#[derive(Copy, Clone, Debug, Default)]
pub struct ScanContext {
    /// Monotonically increasing scan cycle counter.
    pub cycle: u64,
    /// Configured nominal cycle period in nanoseconds.
    pub period_ns: u64,
    /// Monotonic clock timestamp at start of scan in nanoseconds.
    pub monotonic_ns: u64,
    /// Nominal timestep in seconds (`period_ns / 1e9`).
    pub dt_secs: f64,
    /// `true` if the previous cycle exceeded its deadline.
    pub overrun: bool,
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

    /// Asked after each `step`. When false, all outputs are off in this scan, also forced ones.
    fn outputs_enabled(&self) -> bool {
        true
    }

    /// Asked after each `step`. 0 means no fault. The trace triggers when it leaves 0.
    fn fault_code(&self) -> u16 {
        0
    }

    /// Called once when the engine ends by itself. The engine has turned the outputs off.
    fn on_engine_fault(&mut self, _error: PlcError) {}

    /// Called once at the end of a run, whatever ended it, after `on_engine_fault` and before
    /// others see the last scan. The outputs in `io` are off.
    fn on_engine_end(&mut self, _io: &ProcessImage<DI, DO, AI, AO, AXES>) {}
}
