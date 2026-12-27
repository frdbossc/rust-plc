#![forbid(unsafe_code)]
//! Compiles Structured Text to bytecode for `plc-vm`.
//!
//! What it supports:
//!
//! - `VAR ... END_VAR` and `VAR RETAIN ... END_VAR` at the top, with `BOOL`, `INT` (also `DINT`,
//!   32 bits) and `REAL` (also `LREAL`, 64 bits). Names ignore case.
//! - Addresses `%IX0.0` to `%IX7.7`, `%QX0.0` to `%QX7.7`, `%IW0` to `%IW7`, `%QW0` to `%QW7`
//!   and `%ENC0` to `%ENC3`. Outputs can also be read.
//! - Assignments and `IF ... THEN ... ELSIF ... ELSE ... END_IF;`
//! - `OR`, `XOR`, `AND`, `= <> < <= > >=`, `+ -`, `* /`, `NOT` and unary minus, from low to high
//!   priority.
//! - `TON(id, in, pt_ms)`, `TOF(id, in, pt_ms)`, `R_TRIG(id, clk)`, `F_TRIG(id, clk)` and
//!   `PID(id, setpoint, value, kp, ki, kd)`, with an output from 0 to 100. The ID is a constant.
//!   Each call needs its own ID within its kind of block.
//! - Comments that start with `//`. CR, LF and CR LF end a line. Control characters other than
//!   the tab, line separators, and invisible or direction-changing characters are refused,
//!   also in comments. Between words only spaces and tabs are blank.
//!
//! INT becomes REAL where an expression needs it. REAL becomes INT only when it is assigned to an
//! INT or `%QW`; it is rounded as `plc-vm` describes. BOOL never becomes a number.
//!
//! The compiler works in one pass and stops at the first error.

mod lexer;
mod parser;
pub mod v2;

use std::fmt;

use plc_vm::Artifact;

/// The stable codes in [`Diagnostic::code`].
pub mod codes {
    pub const UNEXPECTED_CHARACTER: &str = "E0101";
    /// A number that is malformed or too large.
    pub const BAD_NUMBER: &str = "E0102";
    /// An address that is malformed.
    pub const BAD_ADDRESS: &str = "E0103";
    /// An address outside the process image.
    pub const NO_SUCH_ADDRESS: &str = "E0104";

    pub const SYNTAX: &str = "E0201";
    /// `IF` or `VAR` without its end.
    pub const NOT_CLOSED: &str = "E0202";
    pub const NESTED_TOO_DEEP: &str = "E0203";

    pub const UNDECLARED: &str = "E0301";
    pub const DUPLICATE_NAME: &str = "E0302";
    pub const RESERVED_NAME: &str = "E0303";
    pub const TOO_MANY_VARIABLES: &str = "E0304";
    pub const UNKNOWN_TYPE: &str = "E0305";
    pub const NAME_TOO_LONG: &str = "E0306";

    pub const TYPE_MISMATCH: &str = "E0401";
    /// An assignment to something that can't be written, such as an input.
    pub const NOT_WRITABLE: &str = "E0402";

    pub const UNKNOWN_BLOCK: &str = "E0501";
    pub const DUPLICATE_BLOCK_ID: &str = "E0502";
    /// A block ID that is not a constant or is above the limit.
    pub const BAD_BLOCK_ID: &str = "E0503";
    /// A block parameter that is not a constant or is out of range.
    pub const BAD_PARAMETER: &str = "E0504";

    pub const PROGRAM_TOO_LARGE: &str = "E0601";
    /// An expression that needs too much stack.
    pub const EXPRESSION_TOO_COMPLEX: &str = "E0602";

    /// A bug in the compiler: it made bytecode that `plc-vm` refuses.
    pub const INTERNAL: &str = "E0901";
}

/// One error in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// Stable, one of [`codes`].
    pub code: &'static str,
    /// Counts from 1.
    pub line: u32,
    pub message: String,
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {} [{}]", self.line, self.message, self.code)
    }
}

impl std::error::Error for Diagnostic {}

/// Compiles the text of `main.st`. The program in the result has passed `VmProgram::verify`.
pub fn compile(source: &str) -> Result<Artifact, Vec<Diagnostic>> {
    lexer::tokenize(source)
        .and_then(|tokens| parser::parse(tokens, source))
        .map_err(|error| vec![error])
}

/// Makes the `Err` side of a compile step.
fn fail<T>(code: &'static str, line: u32, message: impl Into<String>) -> Result<T, Diagnostic> {
    Err(Diagnostic {
        code,
        line,
        message: message.into(),
    })
}
