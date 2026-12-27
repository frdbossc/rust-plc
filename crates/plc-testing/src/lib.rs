//! Deterministic fast-time Virtual Commissioning & Digital-Twin test harness.
//!
//! Runs `PlcProgram` + `Fieldbus` scan cycles faster than real-time (e.g. 60,000
//! 1 ms cycles in a few milliseconds) while checking machine safety invariants
//! on **every single scan cycle** in CI/CD.

pub mod report;
pub mod runner;
pub mod scenario;

use plc_core::{Fieldbus, PlcError, PlcProgram, ProcessImage, ScanContext};

/// Per-cycle safety/correctness invariant function.
/// Panics or returns `Err(reason)` if the PLC ever outputs an unsafe combination.
pub type InvariantFn<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
    P,
> = Box<dyn Fn(&ScanContext, &ProcessImage<DI, DO, AI, AO, AXES>, &P) -> Result<(), String>>;

/// Fast-time deterministic PLC test runner for CI/CD and agent-driven verification.
pub struct DigitalTwinHarness<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
    F: Fieldbus<DI, DO, AI, AO, AXES>,
    P: PlcProgram<DI, DO, AI, AO, AXES>,
> {
    pub fieldbus: F,
    pub program: P,
    pub image: ProcessImage<DI, DO, AI, AO, AXES>,
    period_ns: u64,
    cycle: u64,
    virtual_time_ns: u64,
    initialized: bool,
    invariants: Vec<(String, InvariantFn<DI, DO, AI, AO, AXES, P>)>,
}

impl<
        const DI: usize,
        const DO: usize,
        const AI: usize,
        const AO: usize,
        const AXES: usize,
        F: Fieldbus<DI, DO, AI, AO, AXES>,
        P: PlcProgram<DI, DO, AI, AO, AXES>,
    > DigitalTwinHarness<DI, DO, AI, AO, AXES, F, P>
{
    pub fn new(fieldbus: F, program: P, period_us: u64) -> Self {
        Self {
            fieldbus,
            program,
            image: ProcessImage::new(),
            period_ns: period_us.max(1) * 1_000,
            cycle: 0,
            virtual_time_ns: 0,
            initialized: false,
            invariants: Vec::new(),
        }
    }

    /// Registers a safety or operational invariant checked after **every** scan cycle.
    pub fn add_invariant<C>(&mut self, name: impl Into<String>, check: C)
    where
        C: Fn(&ScanContext, &ProcessImage<DI, DO, AI, AO, AXES>, &P) -> Result<(), String>
            + 'static,
    {
        self.invariants.push((name.into(), Box::new(check)));
    }

    pub fn init(&mut self) -> Result<(), PlcError> {
        if !self.initialized {
            self.fieldbus.init()?;
            self.program.init();
            self.initialized = true;
        }
        Ok(())
    }

    pub fn cycle(&self) -> u64 {
        self.cycle
    }

    pub fn virtual_time_ms(&self) -> f64 {
        self.virtual_time_ns as f64 / 1_000_000.0
    }

    /// Executes exactly one deterministic scan cycle and checks all registered invariants.
    pub fn step_once(&mut self) -> Result<(), String> {
        self.init()
            .map_err(|e| format!("fieldbus init failed: {e:?}"))?;

        self.fieldbus
            .read_inputs(&mut self.image)
            .map_err(|e| format!("read_inputs failed at cycle {}: {e:?}", self.cycle))?;

        let ctx = ScanContext {
            cycle: self.cycle,
            period_ns: self.period_ns,
            monotonic_ns: self.virtual_time_ns,
            dt_secs: self.period_ns as f64 / 1_000_000_000.0,
            overrun: false,
        };

        self.program.step(&ctx, &mut self.image);

        self.fieldbus
            .write_outputs(&self.image)
            .map_err(|e| format!("write_outputs failed at cycle {}: {e:?}", self.cycle))?;

        for (name, check) in &self.invariants {
            if let Err(reason) = check(&ctx, &self.image, &self.program) {
                return Err(format!(
                    "Invariant '{name}' violated at cycle {} (t={:.2} ms): {reason}",
                    self.cycle,
                    self.virtual_time_ms()
                ));
            }
        }

        self.cycle += 1;
        self.virtual_time_ns += self.period_ns;
        Ok(())
    }

    /// Steps `n` scan cycles in fast virtual time.
    pub fn step_cycles(&mut self, n: u64) -> Result<(), String> {
        for _ in 0..n {
            self.step_once()?;
        }
        Ok(())
    }

    /// Advances virtual time by `duration_ms` milliseconds.
    pub fn run_for_ms(&mut self, duration_ms: u64) -> Result<(), String> {
        let total_ns = duration_ms * 1_000_000;
        let steps = total_ns.div_ceil(self.period_ns);
        self.step_cycles(steps)
    }

    /// Steps up to `timeout_ms` until `predicate` returns `true`.
    pub fn run_until<Pred>(&mut self, timeout_ms: u64, mut predicate: Pred) -> Result<u64, String>
    where
        Pred: FnMut(&ProcessImage<DI, DO, AI, AO, AXES>, &P) -> bool,
    {
        let max_steps = ((timeout_ms * 1_000_000) / self.period_ns).max(1);
        let start_cycle = self.cycle;
        for _ in 0..max_steps {
            self.step_once()?;
            if predicate(&self.image, &self.program) {
                return Ok(self.cycle - start_cycle);
            }
        }
        Err(format!(
            "Condition not met within {timeout_ms} ms ({max_steps} cycles)"
        ))
    }
}
