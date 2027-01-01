//! Errors that stop a program while it runs (chapter 11 of `docs/language.md`).

use alloc::format;
use alloc::string::{String, ToString};
use core::fmt;

use super::{Lines, Op, Program, Symbols};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VmError {
    /// `INDEX`. [`VmFault::value`] is the index; the bounds are in the `IndexTable`.
    IndexOutOfBounds,
    /// `DIV` or `MOD`.
    DivisionByZero,
    /// `LOOP_TEST` with a step of 0.
    LoopStepIsZero,
    /// The step budget is used up.
    TooManySteps,
    /// Something that the verifier has made impossible.
    Internal,
    /// `CALL_V` on a `NULL` reference or interface (R-18.2.4, R-19.1.6).
    NullRef,
    /// `CALL_V` ran out of open calls, frame memory, or reference places (R-17.6.2).
    TooDeep,
    /// A run of a task stayed open too long (R-16.2.6).
    TaskTooLong,
}

impl VmError {
    pub const ALL: [Self; 8] = [
        Self::IndexOutOfBounds,
        Self::DivisionByZero,
        Self::LoopStepIsZero,
        Self::TooManySteps,
        Self::Internal,
        Self::NullRef,
        Self::TooDeep,
        Self::TaskTooLong,
    ];

    /// The code that a user sees.
    pub const fn code(self) -> &'static str {
        match self {
            Self::IndexOutOfBounds => "F0001",
            Self::DivisionByZero => "F0002",
            Self::LoopStepIsZero => "F0003",
            Self::TooManySteps => "F0004",
            Self::Internal => "F0005",
            Self::NullRef => "F0006",
            Self::TooDeep => "F0007",
            Self::TaskTooLong => "F0008",
        }
    }
}

impl fmt::Display for VmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::IndexOutOfBounds => "an index is outside the array",
            Self::DivisionByZero => "division by zero",
            Self::LoopStepIsZero => "the step of a FOR is 0",
            Self::TooManySteps => "the program took too many steps in one scan",
            Self::Internal => "internal error in the PLC",
            Self::NullRef => "a reference or interface is NULL",
            Self::TooDeep => "too many calls are open",
            Self::TaskTooLong => "a run of a task took too long",
        })
    }
}

impl core::error::Error for VmError {}

/// Which error, and where. All that the scan passes on; the text is made outside it.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VmFault {
    pub error: VmError,
    /// The instruction that failed.
    pub pc: u32,
    /// Address of the current instance. 0 in a FUNCTION or a PROGRAM.
    pub this: u32,
    /// The index for `IndexOutOfBounds`, open scans for `TaskTooLong`, otherwise 0.
    pub value: i64,
    /// 0-based index into [`Program::tasks`].
    pub task: u8,
}

impl VmFault {
    /// The message of R-11.1.2, such as
    /// `F0002: division by zero, at src/mixer.st:31 in Mixer (Main.mixers[2])`.
    /// The other parts are those of the program that stopped.
    pub fn message(&self, program: &Program, symbols: &Symbols, lines: &Lines) -> String {
        let task_name = program
            .tasks
            .get(usize::from(self.task))
            .map(|t| t.name.as_str());
        let error = match self.error {
            VmError::IndexOutOfBounds => match program.code.get(self.pc as usize) {
                Some(Op::Index { table }) => {
                    program.indexes.get(usize::from(*table)).map(|table| {
                        let high = i64::from(table.low) + i64::from(table.count) - 1;
                        format!("index {} is outside {}..{high}", self.value, table.low)
                    })
                }
                _ => None,
            },
            VmError::TaskTooLong => task_name.map(|name| {
                let us = self.value.max(0) as u64 * u64::from(program.scan_us);
                let duration = format_ms(us);
                format!("task '{name}' did not finish within {duration}")
            }),
            _ => None,
        };
        let error = error.unwrap_or_else(|| self.error.to_string());
        let mut text = format!("{}: {error}", self.error.code());
        match lines.find(self.pc) {
            Some((file, line)) => text += &format!(", at {file}:{line}"),
            None => text += &format!(", at instruction {}", self.pc),
        }
        if let Some(function) = program.function_at(self.pc) {
            text += &format!(" in {}", function.name);
            if function.this_size > 0 {
                let owner = function.name.split('.').next().unwrap_or_default();
                let is_block = |name: &str| program.is_a(name, owner);
                if let Some(path) = symbols.instance(self.this, &is_block) {
                    text += &format!(" ({path})");
                }
            }
        }
        if self.error != VmError::TaskTooLong && program.tasks.len() > 1 {
            if let Some(name) = task_name {
                text += &format!(", in task {name}");
            }
        }
        text
    }
}

fn format_ms(us: u64) -> String {
    let whole = us / 1_000;
    let frac = us % 1_000;
    if frac == 0 {
        format!("{whole} ms")
    } else {
        let mut decimals = format!("{frac:03}");
        while decimals.ends_with('0') {
            decimals.pop();
        }
        format!("{whole}.{decimals} ms")
    }
}
