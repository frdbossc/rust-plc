//! Errors that stop a program while it runs (chapter 11 of `docs/language.md`).

use core::fmt;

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
}

impl VmError {
    pub const ALL: [Self; 5] = [
        Self::IndexOutOfBounds,
        Self::DivisionByZero,
        Self::LoopStepIsZero,
        Self::TooManySteps,
        Self::Internal,
    ];

    /// The code that a user sees.
    pub const fn code(self) -> &'static str {
        match self {
            Self::IndexOutOfBounds => "F0001",
            Self::DivisionByZero => "F0002",
            Self::LoopStepIsZero => "F0003",
            Self::TooManySteps => "F0004",
            Self::Internal => "F0005",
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
    /// Address of the current instance. 0 in a FUNCTION or the PROGRAM.
    pub this: u32,
    /// The index for `IndexOutOfBounds`, otherwise 0.
    pub value: i64,
}
