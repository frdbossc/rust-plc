//! Scenario files (`tests/*.toml`): reading them and checking them against the program.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;

use plc_project::{Address, Problem};
use plc_vm::{Artifact, Value, VarType};
use serde::Deserialize;
use toml::Spanned;

/// Longest run of one step, in milliseconds.
pub const MAX_RUN_MS: u32 = 3_600_000;
/// Tolerance of a REAL comparison when a step doesn't give one.
pub const DEFAULT_TOLERANCE: f64 = 0.001;

/// A scenario whose names, addresses and values all fit the program.
#[derive(Debug, PartialEq)]
pub struct Scenario {
    /// Such as `tests/count.toml`.
    pub file: String,
    pub name: String,
    pub steps: Vec<Step>,
}

#[derive(Debug, PartialEq)]
pub struct Step {
    /// Inputs to set before the step runs.
    pub set: Vec<(Address, Value)>,
    pub run_ms: u32,
    pub expect: Vec<Expect>,
    pub tolerance: f64,
}

#[derive(Debug, PartialEq)]
pub struct Expect {
    pub line: usize,
    /// The key as written in the file.
    pub name: String,
    pub target: Target,
    pub value: Value,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Target {
    Address(Address),
    Variable { ty: VarType, index: u8 },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileToml {
    name: String,
    #[serde(default)]
    step: Vec<Spanned<StepToml>>,
}

type Entries = BTreeMap<Spanned<String>, Spanned<toml::Value>>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StepToml {
    set: Option<Entries>,
    run_ms: Option<Spanned<i64>>,
    expect: Option<Entries>,
    tolerance: Option<Spanned<toml::Value>>,
}

/// The scenario files of a project, in name order: `tests/*.toml`.
/// A project without a `tests` folder has none.
pub fn files(project: &Path) -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(project.join("tests")) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    for entry in entries {
        let path = entry?.path();
        if path.is_file() && path.extension().is_some_and(|e| e == "toml") {
            if let Some(name) = path.file_name() {
                names.push(name.to_string_lossy().into_owned());
            }
        }
    }
    names.sort();
    Ok(names.into_iter().map(|n| format!("tests/{n}")).collect())
}

/// Reads one scenario file. `file` is relative to the project folder.
pub fn load(project: &Path, file: &str, artifact: &Artifact) -> Result<Scenario, Vec<Problem>> {
    let text = fs::read_to_string(project.join(file))
        .map_err(|e| vec![problem(file, 1, format!("cannot read: {e}"))])?;
    parse(file, &text, artifact)
}

/// Checks the text of one scenario file. Returns every problem found; a file that isn't
/// valid TOML, or has unknown keys, gives only the first one.
pub fn parse(file: &str, text: &str, artifact: &Artifact) -> Result<Scenario, Vec<Problem>> {
    let parsed: FileToml = toml::from_str(text).map_err(|e| {
        let line = e.span().map_or(1, |span| line_of(text, span.start));
        let message = e.message().replace('`', "\"");
        let message = message.lines().collect::<Vec<_>>().join("; ");
        vec![problem(file, line, message)]
    })?;
    let mut reader = Reader {
        file,
        text,
        artifact,
        problems: Vec::new(),
    };
    if parsed.step.is_empty() {
        reader
            .problems
            .push(problem(file, 1, "the file has no steps".to_string()));
    }
    let steps = parsed.step.into_iter().map(|s| reader.step(s)).collect();
    if reader.problems.is_empty() {
        Ok(Scenario {
            file: file.to_string(),
            name: parsed.name,
            steps,
        })
    } else {
        Err(reader.problems)
    }
}

fn problem(file: &str, line: usize, message: String) -> Problem {
    Problem {
        file: file.to_string(),
        line: Some(line),
        message,
    }
}

/// The line that holds a byte position, from 1.
fn line_of(text: &str, position: usize) -> usize {
    let before = &text.as_bytes()[..position.min(text.len())];
    1 + before.iter().filter(|&&b| b == b'\n').count()
}

/// The entries of a `set` or `expect` table in the order of the file.
fn in_file_order(entries: Option<Entries>) -> Vec<(Spanned<String>, Spanned<toml::Value>)> {
    let mut entries: Vec<_> = entries.unwrap_or_default().into_iter().collect();
    entries.sort_by_key(|(key, _)| key.span().start);
    entries
}

struct Reader<'a> {
    file: &'a str,
    text: &'a str,
    artifact: &'a Artifact,
    problems: Vec<Problem>,
}

impl Reader<'_> {
    fn add(&mut self, position: usize, message: String) {
        let line = line_of(self.text, position);
        self.problems.push(problem(self.file, line, message));
    }

    fn step(&mut self, step: Spanned<StepToml>) -> Step {
        let at = step.span().start;
        let step = step.into_inner();
        if step.set.is_none() && step.run_ms.is_none() && step.expect.is_none() {
            self.add(at, "the step has no set, run_ms or expect".to_string());
        }
        Step {
            run_ms: self.run_ms(step.run_ms),
            tolerance: self.tolerance(step.tolerance),
            set: self.set(step.set),
            expect: self.expect(step.expect),
        }
    }

    fn run_ms(&mut self, run_ms: Option<Spanned<i64>>) -> u32 {
        let Some(run_ms) = run_ms else { return 0 };
        let value = *run_ms.get_ref();
        match u32::try_from(value) {
            Ok(ms) if ms <= MAX_RUN_MS => ms,
            _ => {
                let message = format!("run_ms is {value}, it must be 0 to {MAX_RUN_MS}");
                self.add(run_ms.span().start, message);
                0
            }
        }
    }

    fn tolerance(&mut self, tolerance: Option<Spanned<toml::Value>>) -> f64 {
        let Some(tolerance) = tolerance else {
            return DEFAULT_TOLERANCE;
        };
        match number(tolerance.get_ref()) {
            Some(t) if t.is_finite() && t >= 0.0 => t,
            _ => {
                let message = "tolerance must be a number of 0 or more".to_string();
                self.add(tolerance.span().start, message);
                DEFAULT_TOLERANCE
            }
        }
    }

    fn set(&mut self, entries: Option<Entries>) -> Vec<(Address, Value)> {
        let mut set = Vec::new();
        let mut seen = HashSet::new();
        for (key, value) in in_file_order(entries) {
            let at = key.span().start;
            let name = key.get_ref();
            if !name.starts_with('%') {
                let message = if self.artifact.find(name).is_some() {
                    format!("set takes inputs only, {name} is a variable")
                } else {
                    unknown_variable(name)
                };
                self.add(at, message);
                continue;
            }
            let address = match name.parse::<Address>() {
                Ok(address) => address,
                Err(e) => {
                    self.add(at, e.to_string());
                    continue;
                }
            };
            if matches!(address, Address::Dq { .. } | Address::Aq(_)) {
                self.add(at, format!("set takes inputs only, {name} is an output"));
                continue;
            }
            if !seen.insert(address) {
                self.add(at, format!("{address} is set twice"));
                continue;
            }
            if let Some(value) = self.value(name, address_type(address), &value) {
                set.push((address, value));
            }
        }
        set
    }

    fn expect(&mut self, entries: Option<Entries>) -> Vec<Expect> {
        let mut expect = Vec::new();
        let mut seen: Vec<Target> = Vec::new();
        for (key, value) in in_file_order(entries) {
            let at = key.span().start;
            let name = key.get_ref();
            let (target, ty) = if name.starts_with('%') {
                match name.parse::<Address>() {
                    Ok(address) => (Target::Address(address), address_type(address)),
                    Err(e) => {
                        self.add(at, e.to_string());
                        continue;
                    }
                }
            } else {
                let Some(symbol) = self.artifact.find(name) else {
                    self.add(at, unknown_variable(name));
                    continue;
                };
                let (ty, index) = (symbol.ty, symbol.index);
                (Target::Variable { ty, index }, ty)
            };
            if seen.contains(&target) {
                self.add(at, format!("{name} is expected twice"));
                continue;
            }
            seen.push(target);
            if let Some(value) = self.value(name, ty, &value) {
                expect.push(Expect {
                    line: line_of(self.text, at),
                    name: name.clone(),
                    target,
                    value,
                });
            }
        }
        expect
    }

    /// A value of the type that the target has. A REAL also takes a whole number.
    fn value(&mut self, name: &str, ty: VarType, value: &Spanned<toml::Value>) -> Option<Value> {
        let result = match (ty, value.get_ref()) {
            (VarType::Bool, toml::Value::Boolean(v)) => Some(Value::Bool(*v)),
            (VarType::Int, toml::Value::Integer(v)) => i32::try_from(*v).ok().map(Value::Int),
            (VarType::Real, v) => number(v).filter(|v| v.is_finite()).map(Value::Real),
            _ => None,
        };
        if result.is_none() {
            let wanted = match ty {
                VarType::Bool => "true or false",
                VarType::Int => "a whole number of 32 bits",
                VarType::Real => "a finite number",
            };
            self.add(value.span().start, format!("{name} takes {wanted}"));
        }
        result
    }
}

fn unknown_variable(name: &str) -> String {
    format!("there is no variable \"{name}\"; an address starts with %")
}

fn address_type(address: Address) -> VarType {
    match address {
        Address::Di { .. } | Address::Dq { .. } => VarType::Bool,
        Address::Ai(_) | Address::Aq(_) | Address::Enc(_) => VarType::Int,
    }
}

fn number(value: &toml::Value) -> Option<f64> {
    match value {
        toml::Value::Integer(v) => Some(*v as f64),
        toml::Value::Float(v) => Some(*v),
        _ => None,
    }
}
