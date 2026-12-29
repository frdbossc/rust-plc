//! Problems in a project, as `check` reports them.

use std::fmt;

use plc_project::Problem;
use serde::Serialize;

/// A problem in `machine.toml` or `tags.toml`, or with reading the files in `src`.
pub const PROJECT_FILE: &str = "E0001";
/// A problem in a scenario file.
pub const SCENARIO_FILE: &str = "E0002";
/// Two tags have the same address.
pub const SHARED_ADDRESS: &str = "W0001";
/// A tag without an address names no variable, or one of another type.
pub const WRONG_TAG: &str = "W0002";
/// A hardware I/O or encoder slot in `machine.toml` is not used.
pub const UNUSED_HARDWARE: &str = "W0003";
/// More than one POU writes the same output.
pub const SHARED_OUTPUT: &str = "W0004";

#[derive(Copy, Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Debug, Serialize)]
pub struct Diagnostic {
    pub severity: Severity,
    pub file: String,
    pub line: Option<usize>,
    /// Counts characters from 1. Only for the program.
    pub column: Option<u32>,
    pub code: &'static str,
    pub message: String,
    /// What to do about it.
    pub help: Option<String>,
}

impl From<plc_lang::Diagnostic> for Diagnostic {
    fn from(found: plc_lang::Diagnostic) -> Diagnostic {
        Diagnostic {
            severity: match found.severity() {
                plc_lang::Severity::Error => Severity::Error,
                plc_lang::Severity::Warning => Severity::Warning,
            },
            file: found.file,
            line: Some(found.line as usize),
            column: Some(found.column),
            code: found.code,
            message: found.message,
            help: found.help,
        }
    }
}

impl Diagnostic {
    pub fn error(code: &'static str, problem: Problem) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            file: problem.file,
            line: problem.line,
            column: None,
            code,
            message: problem.message,
            help: None,
        }
    }
}

impl fmt::Display for Diagnostic {
    /// `file:line:column: [CODE] text`, and the help on a line of its own.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.file)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        if let Some(column) = self.column {
            write!(f, ":{column}")?;
        }
        write!(f, ": [{}] ", self.code)?;
        if self.severity == Severity::Warning {
            f.write_str("warning: ")?;
        }
        f.write_str(&self.message)?;
        if let Some(help) = &self.help {
            write!(f, "\n    help: {help}")?;
        }
        Ok(())
    }
}
