use std::fmt;

use serde::{Deserialize, Serialize};

/// One thing that is wrong in one project file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Problem {
    pub file: String,
    /// Starts at 1.
    pub line: Option<usize>,
    pub message: String,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.line {
            Some(line) => write!(f, "{}:{line}: {}", self.file, self.message),
            None => write!(f, "{}: {}", self.file, self.message),
        }
    }
}

/// Why a project did not load. Holds at least one problem.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectError {
    pub problems: Vec<Problem>,
}

impl ProjectError {
    /// A problem with a whole file, without a line.
    pub(crate) fn file(file: &str, message: &str) -> ProjectError {
        ProjectError {
            problems: vec![Problem {
                file: file.to_string(),
                line: None,
                message: message.to_string(),
            }],
        }
    }
}

impl fmt::Display for ProjectError {
    /// One line per problem.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, problem) in self.problems.iter().enumerate() {
            if i > 0 {
                f.write_str("\n")?;
            }
            problem.fmt(f)?;
        }
        Ok(())
    }
}

impl std::error::Error for ProjectError {}
