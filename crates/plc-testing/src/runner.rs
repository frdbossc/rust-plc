//! Runs a scenario on a compiled program in simulated time.

use plc_core::ProcessImage;
use plc_project::Address;
use plc_vm::{Artifact, Value, VmFault, VmState, AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES};

use crate::report::{Failure, Reading, ScenarioResult};
use crate::scenario::{Scenario, Step, Target};

type Image = ProcessImage<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, 0>;

/// Scans that one step takes: `run_ms` in whole scan periods, at least one.
pub fn scans(run_ms: u32, period_us: u64) -> u64 {
    (u64::from(run_ms) * 1000).div_ceil(period_us.max(1)).max(1)
}

/// Runs the scenario from fresh state and stops after the first step with a failed check.
pub fn run(scenario: &Scenario, artifact: &Artifact, period_us: u64) -> ScenarioResult {
    let mut machine = Machine {
        artifact,
        state: VmState::new(),
        io: Image::new(),
        period_us: period_us.max(1),
        scans_done: 0,
    };
    let mut failures = Vec::new();
    let mut error = None;
    for (index, step) in scenario.steps.iter().enumerate() {
        if let Err(fault) = machine.run_step(step) {
            error = Some(format!(
                "the program stopped at {} ms: {fault}",
                machine.simulated_ms()
            ));
            break;
        }
        failures = machine.check(index + 1, step);
        if !failures.is_empty() {
            break;
        }
    }
    ScenarioResult {
        file: scenario.file.clone(),
        name: scenario.name.clone(),
        passed: failures.is_empty() && error.is_none(),
        simulated_ms: machine.simulated_ms(),
        failures,
        error,
    }
}

struct Machine<'a> {
    artifact: &'a Artifact,
    state: VmState,
    io: Image,
    period_us: u64,
    scans_done: u64,
}

impl Machine<'_> {
    fn simulated_ms(&self) -> f64 {
        self.scans_done as f64 * self.period_us as f64 / 1000.0
    }

    fn run_step(&mut self, step: &Step) -> Result<(), VmFault> {
        for &(address, value) in &step.set {
            self.set(address, value);
        }
        let period_ns = self.period_us * 1000;
        for _ in 0..scans(step.run_ms, self.period_us) {
            self.scans_done += 1;
            self.state
                .execute(&self.artifact.program, period_ns, &mut self.io)?;
        }
        Ok(())
    }

    /// The parser only lets inputs through, with the type of their address.
    fn set(&mut self, address: Address, value: Value) {
        match (address, value) {
            (Address::Di { byte, bit }, Value::Bool(v)) => {
                self.io.di.set(usize::from(byte), bit, v);
            }
            (Address::Ai(ch), Value::Int(v)) => {
                if let Some(slot) = self.io.ai.get_mut(usize::from(ch)) {
                    *slot = v;
                }
            }
            (Address::Enc(ch), Value::Int(v)) => {
                if let Some(slot) = self.io.encoders_in.get_mut(usize::from(ch)) {
                    slot.position = v;
                }
            }
            _ => {}
        }
    }

    fn read(&self, target: Target) -> Option<Value> {
        let channel = |values: &[i32], ch: u8| values.get(usize::from(ch)).copied().map(Value::Int);
        match target {
            Target::Variable { ty, index } => self.state.read(ty, index),
            Target::Address(Address::Di { byte, bit }) => {
                Some(Value::Bool(self.io.di.get(usize::from(byte), bit)))
            }
            Target::Address(Address::Dq { byte, bit }) => {
                Some(Value::Bool(self.io.dq.get(usize::from(byte), bit)))
            }
            Target::Address(Address::Ai(ch)) => channel(&self.io.ai, ch),
            Target::Address(Address::Aq(ch)) => channel(&self.io.aq, ch),
            Target::Address(Address::Enc(ch)) => self
                .io
                .encoders_in
                .get(usize::from(ch))
                .map(|e| Value::Int(e.position)),
        }
    }

    fn check(&self, number: usize, step: &Step) -> Vec<Failure> {
        let mut failures = Vec::new();
        for expect in &step.expect {
            // `None` can't happen: the address and the symbol were checked against the program.
            let Some(actual) = self.read(expect.target) else {
                continue;
            };
            let matches = match (expect.value, actual) {
                (Value::Real(e), Value::Real(a)) => a == e || (a - e).abs() <= step.tolerance,
                (e, a) => e == a,
            };
            if !matches {
                failures.push(Failure {
                    step: number,
                    line: expect.line,
                    target: expect.name.clone(),
                    expected: Reading::from(expect.value),
                    actual: Reading::from(actual),
                });
            }
        }
        failures
    }
}
