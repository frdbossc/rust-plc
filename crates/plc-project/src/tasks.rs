//! `[[tasks]]` in `machine.toml`: which PROGRAM runs how often (chapter 16.1 of
//! `docs/language.md`).

use std::collections::HashSet;
use std::fmt;

use serde::de::{Deserializer, Visitor};
use serde::{Deserialize, Serialize};
use toml::Spanned;

use crate::parse::Checks;
use crate::{MachineConfig, Problem, MACHINE_FILE};

const MAX_TASKS: usize = 16;
const MAX_PROGRAMS: usize = 64;
const MAX_NAME: usize = 128;
/// One hour.
const MAX_EVERY_MS: f64 = 3_600_000.0;

/// A task of the project. The order of the file counts for tasks with the same `every_scans`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    pub name: String,
    /// It starts a run in each so many scans of `scan_period_us`.
    pub every_scans: u32,
    /// In the order in which they run. At least one.
    pub programs: Vec<TaskProgram>,
    /// Of its name in `machine.toml`.
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskProgram {
    pub name: String,
    pub line: usize,
}

/// One table `[[tasks]]` as it is in the file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskFile {
    name: Spanned<String>,
    every_ms: Spanned<Millis>,
    programs: Spanned<Vec<Spanned<String>>>,
}

/// A number with or without decimals.
struct Millis(f64);

impl<'de> Deserialize<'de> for Millis {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Number;
        impl Visitor<'_> for Number {
            type Value = Millis;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a number of milliseconds")
            }
            fn visit_i64<E>(self, value: i64) -> Result<Millis, E> {
                Ok(Millis(value as f64))
            }
            fn visit_f64<E>(self, value: f64) -> Result<Millis, E> {
                Ok(Millis(value))
            }
        }
        deserializer.deserialize_any(Number)
    }
}

/// `R-1.3.1` and `R-1.3.3`.
fn is_name(text: &str) -> bool {
    let is_part = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.len() <= MAX_NAME
        && text.chars().all(is_part)
        && text.contains(|c: char| c.is_ascii_alphanumeric())
        && !text.starts_with(|c: char| c.is_ascii_digit())
}

pub const NAME: &str =
    "a name has letters, digits and _, doesn't start with a digit, and has at most \
                    128 characters";

/// How many scans fit in this time. The error is what is wrong with it.
fn scans(ms: f64, scan_us: u64) -> Result<u32, String> {
    let scan_ms = scan_us as f64 / 1_000.0;
    if !(scan_ms..=MAX_EVERY_MS).contains(&ms) {
        return Err(format!(
            "every_ms is {ms}, it must be {scan_ms} (the scan time) to {MAX_EVERY_MS}"
        ));
    }
    let us = (ms * 1_000.0).round();
    // 2.3 can't be stored exactly, but it is the number next to 2300 / 1000.
    let is_whole = us / 1_000.0 == ms;
    let us = us as u64;
    if is_whole && us.is_multiple_of(scan_us) {
        return Ok((us / scan_us) as u32); // at most 14,400,000
    }
    let below = (ms / scan_ms).floor() * scan_us as f64 / 1_000.0;
    let mut near = format!("{below}");
    if below + scan_ms <= MAX_EVERY_MS {
        near = format!(
            "{below} or {}",
            (below * 1_000.0 + scan_us as f64) / 1_000.0
        );
    }
    Err(format!(
        "every_ms is {ms}, it must be a multiple of the scan time of {scan_ms} ms, such as {near}"
    ))
}

/// Everything that the file alone can tell. `scan_us` is `None` when it is wrong itself.
pub fn check(files: Vec<TaskFile>, scan_us: Option<u64>, checks: &mut Checks) -> Vec<Task> {
    let mut names = HashSet::new();
    let mut programs = HashSet::new();
    let mut tasks = Vec::new();
    for file in files {
        let name = file.name.get_ref();
        if !is_name(name) {
            checks.add(&file.name, format!("task name {name:?}: {NAME}"));
        } else if !names.insert(name.to_ascii_lowercase()) {
            let message = format!("task name {name:?} is used twice (case is ignored)");
            checks.add(&file.name, message);
        }
        if tasks.len() == MAX_TASKS {
            let message = format!("task {name:?} is one too many, there are at most {MAX_TASKS}");
            checks.add(&file.name, message);
        }

        let every_scans = scan_us.map_or(Ok(1), |us| scans(file.every_ms.get_ref().0, us));
        let every_scans = every_scans.unwrap_or_else(|message| {
            checks.add(&file.every_ms, format!("task {name:?}: {message}"));
            1
        });

        if file.programs.get_ref().is_empty() {
            let message = format!("task {name:?} has no program");
            checks.add(&file.programs, message);
        }
        let mut runs = Vec::new();
        for program in file.programs.into_inner() {
            let text = program.get_ref();
            if !is_name(text) {
                checks.add(&program, format!("program name {text:?}: {NAME}"));
            } else if !programs.insert(text.to_ascii_lowercase()) {
                let message = format!("program {text} stands in the tasks twice (case is ignored)");
                checks.add(&program, message);
            } else if programs.len() == MAX_PROGRAMS + 1 {
                let message =
                    format!("program {text} is one too many, there are at most {MAX_PROGRAMS}");
                checks.add(&program, message);
            }
            runs.push(TaskProgram {
                line: checks.line(&program),
                name: program.into_inner(),
            });
        }
        tasks.push(Task {
            line: checks.line(&file.name),
            name: file.name.into_inner(),
            every_scans,
            programs: runs,
        });
    }
    tasks
}

impl MachineConfig {
    /// Compares the tasks with the PROGRAMs in the sources: each one stands in exactly one task.
    /// Without tasks there is nothing to compare; more than one PROGRAM is an error of the
    /// compiler then.
    pub fn check_programs(&self, programs: &[&str]) -> Vec<Problem> {
        let Some(first) = self.tasks.first() else {
            return Vec::new();
        };
        let problem = |line: usize, message: String| Problem {
            file: MACHINE_FILE.to_string(),
            line: Some(line),
            message,
        };
        let is_known = |name: &str| programs.iter().any(|p| p.eq_ignore_ascii_case(name));
        let given = || self.tasks.iter().flat_map(|task| &task.programs);
        let unknown = given().filter(|program| !is_known(&program.name));
        let unknown = unknown.map(|program| {
            let text = format!("there is no PROGRAM {} in src", program.name);
            problem(program.line, text)
        });
        let is_given = |name: &str| given().any(|p| p.name.eq_ignore_ascii_case(name));
        let missing = programs.iter().filter(|name| !is_given(name));
        let missing = missing.map(|name| {
            let text = format!("PROGRAM {name} stands in no task, so it would never run");
            problem(first.line, text)
        });
        unknown.chain(missing).collect()
    }
}
