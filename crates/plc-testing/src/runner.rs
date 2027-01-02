//! Runs a scenario on a compiled program in simulated time.

use std::collections::VecDeque;
use std::sync::Arc;

use plc_project::Address;
use plc_vm::memory::{
    DATA_START, INPUTS_START, INPUT_BYTES, IO_BYTES, OUTPUTS_START, OUTPUT_BYTES,
};
use plc_vm::{plan, Artifact, Filter, IoBytes, Kind, Machine, Place, TypeDef, Value, VmFault};

use super::report::{Failure, Reading, ScenarioResult, TaskLeftOut, TraceEntry};
use super::scenario::{address_type, Expect, Restart, Scenario, Step, Target};

const TRACE_LIMIT: usize = 32;

/// Scans that one step takes: `run_ms` in whole scan periods, at least one.
pub fn scans(run_ms: u32, period_us: u64) -> u64 {
    (u64::from(run_ms) * 1000).div_ceil(period_us.max(1)).max(1)
}

/// Runs the scenario from fresh state and stops after the first step with a failed check.
pub fn run(scenario: &Scenario, artifact: &Artifact, period_us: u64) -> ScenarioResult {
    let mut executed_pcs = vec![false; artifact.program.code.len()];
    run_with_coverage(scenario, artifact, period_us, &mut executed_pcs)
}

/// Runs the scenario from fresh state, recording executed instruction addresses into
/// `executed_pcs` and capturing the last scans when the scenario fails.
pub fn run_with_coverage(
    scenario: &Scenario,
    artifact: &Artifact,
    period_us: u64,
    executed_pcs: &mut [bool],
) -> ScenarioResult {
    let mut plc = Plc {
        artifact,
        machine: Machine::new(Arc::clone(&artifact.program)),
        io: IoBytes::default(),
        period_us: period_us.max(1),
        scans_done: 0,
        executed_pcs,
        trace: VecDeque::with_capacity(TRACE_LIMIT),
        left_out_before_power: vec![0; artifact.program.tasks.len()],
    };
    let mut failures = Vec::new();
    let mut error = None;
    for (index, step) in scenario.steps.iter().enumerate() {
        let before_ends = match plc.run_step(step) {
            Ok(before_ends) => before_ends,
            Err(fault) => {
                let fault = fault.message(&artifact.program, &artifact.symbols, &artifact.lines);
                error = Some(format!(
                    "the program stopped at {} ms: {fault}",
                    plc.simulated_ms()
                ));
                break;
            }
        };
        failures = plc.check(index + 1, step, &before_ends);
        if !failures.is_empty() {
            break;
        }
    }
    let passed = failures.is_empty() && error.is_none();
    let simulated_ms = plc.simulated_ms();
    let left_out: Vec<TaskLeftOut> = artifact
        .program
        .tasks
        .iter()
        .zip(plc.machine.tasks())
        .enumerate()
        .filter_map(|(i, (info, state))| {
            let count = plc.left_out_before_power.get(i).copied().unwrap_or(0) + state.left_out;
            (count > 0).then(|| TaskLeftOut {
                task: info.name.clone(),
                count,
            })
        })
        .collect();
    let trace = if passed {
        Vec::new()
    } else {
        plc.trace.into_iter().collect()
    };
    ScenarioResult {
        file: scenario.file.clone(),
        name: scenario.name.clone(),
        passed,
        simulated_ms,
        failures,
        error,
        trace,
        left_out,
    }
}

struct Plc<'a> {
    artifact: &'a Artifact,
    machine: Machine,
    io: IoBytes,
    period_us: u64,
    scans_done: u64,
    executed_pcs: &'a mut [bool],
    trace: VecDeque<TraceEntry>,
    left_out_before_power: Vec<u64>,
}

impl Plc<'_> {
    fn simulated_ms(&self) -> f64 {
        self.scans_done as f64 * self.period_us as f64 / 1000.0
    }

    /// The outputs are off when the PLC isn't in RUN, and the program time stands still.
    fn restart(&mut self, restart: Restart) {
        self.io.outputs.fill(0);
        if restart == Restart::Stop {
            self.machine.drop_runs();
            return;
        }
        for (acc, state) in self
            .left_out_before_power
            .iter_mut()
            .zip(self.machine.tasks())
        {
            *acc = acc.saturating_add(state.left_out);
        }
        let old = std::mem::replace(
            &mut self.machine,
            Machine::new(Arc::clone(&self.artifact.program)),
        );
        let symbols = &self.artifact.symbols;
        // The plan for a start has no limit, so it is never too large.
        if let Ok((mut plan, _)) = plan(symbols, symbols, Filter::Retained) {
            self.machine.restore(old.data(), old.now_ns(), &mut plan);
        }
    }

    fn run_step(&mut self, step: &Step) -> Result<Vec<u64>, VmFault> {
        if let Some(restart) = step.restart {
            self.restart(restart);
        }
        let before_ends: Vec<u64> = self.machine.tasks().iter().map(|t| t.ends).collect();
        for (address, value) in &step.set {
            self.set(*address, value);
        }
        for _ in 0..scans(step.run_ms, self.period_us) {
            self.scans_done += 1;
            let result = self.machine.scan_with_coverage(
                self.period_us * 1000,
                &mut self.io,
                self.executed_pcs,
            );
            if self.trace.len() == TRACE_LIMIT {
                self.trace.pop_front();
            }
            self.trace.push_back(TraceEntry::from_io(
                self.scans_done,
                self.simulated_ms(),
                &self.io,
            ));
            result?;
        }
        Ok(before_ends)
    }

    /// The parser only lets inputs through, with the type of their address.
    fn set(&mut self, address: Address, value: &Value) {
        let place = &mut self.io.inputs[usize::from(address.byte())..];
        match (address.bit(), value) {
            (Some(bit), Value::Bool(on)) => {
                place[0] = place[0] & !(1 << bit) | u8::from(*on) << bit;
            }
            _ => {
                let bytes = value.to_bytes(&address_type(address)).unwrap_or_default();
                place[..bytes.len()].copy_from_slice(&bytes);
            }
        }
    }

    /// `None` can't happen: the parser has checked the target against the program.
    fn read(&self, target: Target) -> Option<Value> {
        let address = match target {
            Target::Variable(leaf) => {
                let at = match leaf.place {
                    Place::Byte(at) | Place::Bit(at, _) => at,
                };
                if at < DATA_START {
                    let mut io_buf = [0u8; IO_BYTES];
                    io_buf[INPUTS_START as usize..INPUTS_START as usize + INPUT_BYTES]
                        .copy_from_slice(&self.io.inputs);
                    io_buf[OUTPUTS_START as usize..OUTPUTS_START as usize + OUTPUT_BYTES]
                        .copy_from_slice(&self.io.outputs);
                    return self.artifact.symbols.read(&leaf, &io_buf);
                }
                return self.artifact.symbols.read(&leaf, self.machine.data());
            }
            Target::Address(address) => address,
        };
        let bytes = match address.is_input() {
            true => &self.io.inputs[..],
            false => &self.io.outputs[..],
        };
        let place = bytes.get(usize::from(address.byte())..)?;
        match address.bit() {
            Some(bit) => Some(Value::Bool(place.first()? >> bit & 1 == 1)),
            None => Value::read(&address_type(address), place),
        }
    }

    fn check(&self, number: usize, step: &Step, before_ends: &[u64]) -> Vec<Failure> {
        let after_ends: Vec<u64> = self.machine.tasks().iter().map(|t| t.ends).collect();
        let failure = |expect: &Expect| {
            let actual = self.read(expect.target)?;
            let near = |e: f64, a: f64| e == a || (a - e).abs() <= step.tolerance;
            let matches = match (&expect.value, &actual) {
                (Value::Real(e), Value::Real(a)) => near((*e).into(), (*a).into()),
                (Value::Lreal(e), Value::Lreal(a)) => near(*e, *a),
                (e, a) => e == a,
            };
            (!matches).then(|| Failure {
                step: number,
                line: expect.line,
                target: expect.name.clone(),
                expected: Reading(expect.value.to_plain(&expect.ty)),
                actual: Reading(actual.to_plain(&expect.ty)),
                note: self.unfinished_task_note(expect, before_ends, &after_ends),
            })
        };
        step.expect.iter().filter_map(failure).collect()
    }

    fn unfinished_task_note(
        &self,
        expect: &Expect,
        before_ends: &[u64],
        after_ends: &[u64],
    ) -> Option<String> {
        match expect.target {
            Target::Address(address) => {
                if address.is_input() {
                    return None;
                }
                let task_idx = self.unfinished_output_task(
                    usize::from(address.byte()),
                    usize::from(address.size()),
                    address.bit(),
                    before_ends,
                    after_ends,
                )?;
                let task = &self.artifact.program.tasks[task_idx];
                Some(format!(
                    "task {:?} has not ended a run in this step",
                    task.name
                ))
            }
            Target::Variable(leaf) => {
                let output_range = match leaf.place {
                    Place::Bit(at, bit) if (OUTPUTS_START..DATA_START).contains(&at) => {
                        Some(((at - OUTPUTS_START) as usize, 1usize, Some(bit)))
                    }
                    Place::Byte(at) if (OUTPUTS_START..DATA_START).contains(&at) => {
                        let len = self.artifact.symbols.size(leaf.ty).max(1) as usize;
                        Some(((at - OUTPUTS_START) as usize, len, None))
                    }
                    _ => None,
                };
                if let Some((byte, len, bit)) = output_range {
                    if let Some(task_idx) =
                        self.unfinished_output_task(byte, len, bit, before_ends, after_ends)
                    {
                        let task = &self.artifact.program.tasks[task_idx];
                        if let Some((prog_name, prog_task)) =
                            self.program_root_and_task(&expect.name)
                        {
                            if prog_task == task_idx {
                                return Some(format!(
                                    "PROGRAM {prog_name} (task {:?}) has not ended a run in this step",
                                    task.name
                                ));
                            }
                        }
                        return Some(format!(
                            "task {:?} has not ended a run in this step",
                            task.name
                        ));
                    }
                }
                let (prog_name, task_idx) = self.program_root_and_task(&expect.name)?;
                if after_ends.get(task_idx) == before_ends.get(task_idx) {
                    let task = &self.artifact.program.tasks[task_idx];
                    return Some(format!(
                        "PROGRAM {prog_name} (task {:?}) has not ended a run in this step",
                        task.name
                    ));
                }
                None
            }
        }
    }

    fn program_root_and_task(&self, name: &str) -> Option<(&str, usize)> {
        let first = name.split(['.', '[']).next().unwrap_or("");
        let root = self.artifact.symbols.roots.iter().find(|r| {
            r.name.eq_ignore_ascii_case(first)
                && matches!(
                    self.artifact.symbols.get(r.ty),
                    Some(TypeDef::Structure {
                        kind: Kind::Program,
                        ..
                    })
                )
        })?;
        let task_idx = self.artifact.program.tasks.iter().position(|task| {
            task.programs.iter().any(|&fn_idx| {
                self.artifact
                    .program
                    .functions
                    .get(usize::from(fn_idx))
                    .is_some_and(|f| f.name.eq_ignore_ascii_case(&root.name))
            })
        })?;
        Some((&root.name, task_idx))
    }

    fn unfinished_output_task(
        &self,
        byte: usize,
        len: usize,
        bit: Option<u8>,
        before_ends: &[u64],
        after_ends: &[u64],
    ) -> Option<usize> {
        self.artifact
            .program
            .tasks
            .iter()
            .enumerate()
            .find_map(|(idx, task)| {
                (task_writes_output(&task.written, byte, len, bit)
                    && after_ends.get(idx) == before_ends.get(idx))
                .then_some(idx)
            })
    }
}

fn task_writes_output(
    written: &[u8; OUTPUT_BYTES],
    byte: usize,
    len: usize,
    bit: Option<u8>,
) -> bool {
    match bit {
        Some(bit) => written
            .get(byte)
            .is_some_and(|&mask| (mask >> bit) & 1 != 0),
        None => {
            (byte..byte.saturating_add(len)).any(|b| written.get(b).is_some_and(|&mask| mask != 0))
        }
    }
}
