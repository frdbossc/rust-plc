//! Problems in a project, as `check` reports them.

use std::fmt;

use plc_project::Problem;
use serde::Serialize;

/// A problem in `machine.toml`, `tags.toml` or with `main.st` itself.
pub const PROJECT_FILE: &str = "E0001";
/// A problem in a scenario file.
pub const SCENARIO_FILE: &str = "E0002";
/// Two tags have the same address.
pub const SHARED_ADDRESS: &str = "W0001";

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
    pub code: &'static str,
    pub message: String,
}

impl Diagnostic {
    pub fn error(code: &'static str, problem: Problem) -> Diagnostic {
        Diagnostic {
            severity: Severity::Error,
            file: problem.file,
            line: problem.line,
            code,
            message: problem.message,
        }
    }
}

impl fmt::Display for Diagnostic {
    /// `file:line: [CODE] text`
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.file)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
        }
        write!(f, ": [{}] ", self.code)?;
        if self.severity == Severity::Warning {
            f.write_str("warning: ")?;
        }
        f.write_str(&self.message)
    }
}
