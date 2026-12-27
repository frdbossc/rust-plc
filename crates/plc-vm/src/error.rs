use core::fmt;

/// Why a program was refused by `verify`, or why it stopped.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VmError {
    ProgramTooLarge,
    InvalidJumpTarget(u16),
    /// A variable or block number that doesn't exist.
    InvalidIndex,
    /// An I/O address outside the process image.
    InvalidAddress,
    /// PID limits or gains that can't be used.
    InvalidParameter,
    /// A step budget of 0 or above `MAX_STEPS_PER_SCAN`.
    InvalidStepBudget,
    StackOverflow,
    StackUnderflow,
    /// Two paths reach the same instruction with a different stack.
    StackMismatch,
    TypeMismatch,
    StepBudgetExceeded,
}

impl fmt::Display for VmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::ProgramTooLarge => "the program is too large",
            Self::InvalidJumpTarget(target) => {
                return write!(f, "jump to {target}, outside the program");
            }
            Self::InvalidIndex => "variable or block number doesn't exist",
            Self::InvalidAddress => "I/O address doesn't exist",
            Self::InvalidParameter => "PID gains or limits can't be used",
            Self::InvalidStepBudget => "step budget is out of range",
            Self::StackOverflow => "stack overflow",
            Self::StackUnderflow => "stack underflow",
            Self::StackMismatch => "two paths meet with a different stack",
            Self::TypeMismatch => "value has the wrong type",
            Self::StepBudgetExceeded => "the program took too many steps in one scan",
        };
        f.write_str(text)
    }
}

impl core::error::Error for VmError {}

/// Which error, and at which instruction.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct VmFault {
    pub error: VmError,
    pub pc: u16,
}

impl fmt::Display for VmFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (instruction {})", self.error, self.pc)
    }
}

impl core::error::Error for VmFault {}
