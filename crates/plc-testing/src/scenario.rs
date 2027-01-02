//! Scenario files (`.toml` under `tests/`): reading them and checking them against the program.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use plc_project::{Address, Problem};
use plc_vm::{Artifact, Elementary, Leaf, Plain, TypeDef, Value};
use serde::Deserialize;
use toml::Spanned;

/// Longest run of one step, in milliseconds.
pub const MAX_RUN_MS: u32 = 3_600_000;
/// Tolerance of a REAL or LREAL comparison when a step doesn't give one.
pub const DEFAULT_TOLERANCE: f64 = 0.001;

/// A scenario whose names, addresses and values all fit the program.
#[derive(Debug, PartialEq)]
pub struct Scenario {
    /// Such as `tests/count.toml`.
    pub file: String,
    pub name: String,
    pub steps: Vec<Step>,
}

/// What happened to the PLC before a step. The outputs were off in between.
#[derive(Copy, Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Restart {
    /// STOP and then RUN again: the variables keep their values.
    Stop,
    /// The process stopped and started: only retained variables keep their values.
    Power,
}

#[derive(Debug, PartialEq)]
pub struct Step {
    pub restart: Option<Restart>,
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
    pub ty: TypeDef,
    pub value: Value,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Target {
    Address(Address),
    Variable(Leaf),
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
    restart: Option<Restart>,
    set: Option<Spanned<Entries>>,
    run_ms: Option<Spanned<i64>>,
    expect: Option<Spanned<Entries>>,
    tolerance: Option<Spanned<toml::Value>>,
}

/// The scenario files of a project in path order: everything under `tests` with the extension
/// `.toml`, in any case. A project without a `tests` folder has none. What can't be read is in
/// the list too, so that [`load`] reports it.
pub fn files(project: &Path) -> io::Result<Vec<String>> {
    let mut found = Vec::new();
    match walk(
        &project.join("tests"),
        Path::new("tests"),
        &mut Vec::new(),
        &mut found,
    ) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    found.sort();
    Ok(found
        .iter()
        .map(|path| {
            let parts: Vec<_> = path.iter().map(|p| p.to_string_lossy()).collect();
            parts.join("/")
        })
        .collect())
}

/// Adds the files of `dir`, which is called `name`. `above` holds the folders that lead here,
/// so that a link back to one of them isn't followed again.
fn walk(
    dir: &Path,
    name: &Path,
    above: &mut Vec<PathBuf>,
    found: &mut Vec<PathBuf>,
) -> io::Result<()> {
    let real = fs::canonicalize(dir)?;
    if above.contains(&real) {
        return Ok(());
    }
    let entries = fs::read_dir(dir)?.collect::<io::Result<Vec<_>>>()?;
    above.push(real);
    for entry in entries {
        let path = entry.path();
        let child = name.join(entry.file_name());
        let is_toml = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("toml"));
        // A broken link may have been a folder of tests, so it counts whatever its name.
        let listed = match fs::metadata(&path) {
            Ok(entry) if entry.is_dir() => walk(&path, &child, above, found).is_err() || is_toml,
            Ok(_) => is_toml,
            Err(_) => true,
        };
        if listed {
            found.push(child);
        }
    }
    above.pop();
    Ok(())
}

/// Reads one scenario file. `file` is relative to the project folder.
pub fn load(project: &Path, file: &str, artifact: &Artifact) -> Result<Scenario, Vec<Problem>> {
    let path = project.join(file);
    let unreadable = |e: io::Error| vec![problem(file, 1, format!("cannot read: {e}"))];
    // Reading a pipe or a device would never end.
    if !fs::metadata(&path).map_err(unreadable)?.is_file() {
        return Err(unreadable(io::Error::other("not a file that can be read")));
    }
    let text = fs::read_to_string(&path).map_err(unreadable)?;
    parse(file, &text, artifact)
}

/// Checks the text of one scenario file. Returns every problem found; a file that isn't
/// valid TOML, or has unknown keys, gives only the first one.
pub fn parse(file: &str, text: &str, artifact: &Artifact) -> Result<Scenario, Vec<Problem>> {
    let parsed: FileToml = toml::from_str(text).map_err(|e| {
        let line = e
            .span()
            .map_or(1, |span| line_of(&line_starts(text), span.start));
        let message = e.message().replace('`', "\"");
        let message = message.lines().collect::<Vec<_>>().join("; ");
        vec![problem(file, line, message)]
    })?;
    let mut reader = Reader {
        file,
        lines: line_starts(text),
        artifact,
        problems: Vec::new(),
    };
    if parsed.step.is_empty() {
        reader
            .problems
            .push(problem(file, 1, "the file has no steps".to_string()));
    } else if parsed.step.iter().all(|s| s.get_ref().expect.is_none()) {
        let message = "no step has an expect, so the file checks nothing".to_string();
        reader.problems.push(problem(file, 1, message));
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

/// The byte positions where the lines after the first one start.
fn line_starts(text: &str) -> Vec<usize> {
    let ends = text.bytes().enumerate().filter(|(_, b)| *b == b'\n');
    ends.map(|(position, _)| position + 1).collect()
}

/// The line that holds a byte position, from 1.
fn line_of(starts: &[usize], position: usize) -> usize {
    1 + starts.partition_point(|start| *start <= position)
}

/// The entries of a `set` or `expect` table in the order of the file.
fn in_file_order(entries: Option<Entries>) -> Vec<(Spanned<String>, Spanned<toml::Value>)> {
    let mut entries: Vec<_> = entries.unwrap_or_default().into_iter().collect();
    entries.sort_by_key(|(key, _)| key.span().start);
    entries
}

struct Reader<'a> {
    file: &'a str,
    /// Of [`line_starts`].
    lines: Vec<usize>,
    artifact: &'a Artifact,
    problems: Vec<Problem>,
}

impl Reader<'_> {
    fn add(&mut self, position: usize, message: String) {
        let line = line_of(&self.lines, position);
        self.problems.push(problem(self.file, line, message));
    }

    fn step(&mut self, step: Spanned<StepToml>) -> Step {
        let at = step.span().start;
        let step = step.into_inner();
        let is_empty = step.set.is_none() && step.run_ms.is_none() && step.expect.is_none();
        if is_empty && step.restart.is_none() {
            let message = "the step has no restart, set, run_ms or expect";
            self.add(at, message.to_string());
        }
        Step {
            restart: step.restart,
            run_ms: self.run_ms(step.run_ms),
            tolerance: self.tolerance(step.tolerance),
            set: {
                let entries = self.not_empty("set", step.set);
                self.set(entries)
            },
            expect: {
                let entries = self.not_empty("expect", step.expect);
                self.expect(entries)
            },
        }
    }

    fn not_empty(&mut self, key: &str, table: Option<Spanned<Entries>>) -> Option<Entries> {
        let table = table?;
        if table.get_ref().is_empty() {
            self.add(table.span().start, format!("{key} is empty"));
        }
        Some(table.into_inner())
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
                let message = if self.artifact.symbols.find(name).is_some() {
                    format!("set takes inputs only, {name} is a variable")
                } else {
                    self.unknown_variable(name)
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
            if !address.is_input() {
                self.add(at, format!("set takes inputs only, {name} is an output"));
                continue;
            }
            if !seen.insert(address) {
                self.add(at, format!("{address} is set twice"));
                continue;
            }
            if let Some(value) = self.value(name, &address_type(address), &value) {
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
                let symbols = &self.artifact.symbols;
                let found = symbols.find(name);
                let Some((leaf, ty)) = found.and_then(|leaf| Some((leaf, symbols.get(leaf.ty)?)))
                else {
                    self.add(at, self.unknown_variable(name));
                    continue;
                };
                if matches!(ty, TypeDef::Structure { .. } | TypeDef::Array { .. }) {
                    let ty = symbols.type_name(leaf.ty);
                    self.add(at, format!("{name} is {ty}. Only its parts have a value"));
                    continue;
                }
                (Target::Variable(leaf), ty.clone())
            };
            if seen.contains(&target) {
                self.add(at, format!("{name} is expected twice"));
                continue;
            }
            seen.push(target);
            if let Some(value) = self.value(name, &ty, &value) {
                expect.push(Expect {
                    line: line_of(&self.lines, at),
                    name: name.clone(),
                    target,
                    ty,
                    value,
                });
            }
        }
        expect
    }

    /// A value of the type that the target has, in the same forms as in the API.
    fn value(&mut self, name: &str, ty: &TypeDef, value: &Spanned<toml::Value>) -> Option<Value> {
        let plain = match value.get_ref() {
            toml::Value::Boolean(v) => Some(Plain::Bool(*v)),
            toml::Value::Integer(v) => Some(Plain::Integer((*v).into())),
            toml::Value::Float(v) => Some(Plain::Real(*v)),
            toml::Value::String(v) => Some(Plain::Text(v.clone())),
            _ => None,
        };
        // What it points to, as a path, or "" for NULL (R-19.3.2).
        if let (true, Some(Plain::Text(path))) = (ty.is_link(), &plain) {
            if path.is_empty() {
                return Some(Value::Path(None));
            }
            let declared = self.artifact.symbols.declared(path);
            if declared.is_none() {
                let message = self.unknown_variable(path);
                self.add(value.span().start, message);
            }
            return declared.map(|path| Value::Path(Some(path)));
        }
        let result = plain.and_then(|plain| Value::from_plain(ty, &plain));
        if result.is_none() {
            let message = match ty.is_link() {
                true => format!("{name} takes the path of a variable, or \"\" for NULL"),
                false => format!("{name} takes {}", ty.wanted()),
            };
            self.add(value.span().start, message);
        }
        result
    }

    fn unknown_variable(&self, name: &str) -> String {
        match self.artifact.symbols.meant(name) {
            Some(meant) => format!("there is no variable \"{name}\", but there is {meant}"),
            None => format!("there is no variable \"{name}\"; an address starts with %"),
        }
    }
}

/// `%IW64` is a number with a sign here, although it is a WORD in a program.
pub fn address_type(address: Address) -> TypeDef {
    TypeDef::Elementary(match address.size() {
        1 => Elementary::Bool,
        2 => Elementary::Int,
        _ => Elementary::Dint,
    })
}

fn number(value: &toml::Value) -> Option<f64> {
    match value {
        toml::Value::Integer(v) => Some(*v as f64),
        toml::Value::Float(v) => Some(*v),
        _ => None,
    }
}
