//! What a scenario run produced.

use std::fmt;

use plc_vm::Value;
use serde::Serialize;

#[derive(Debug, PartialEq, Serialize)]
pub struct ScenarioResult {
    pub file: String,
    pub name: String,
    pub passed: bool,
    pub simulated_ms: f64,
    /// The failed checks of the step that stopped the scenario.
    pub failures: Vec<Failure>,
    /// A run-time error of the program.
    pub error: Option<String>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Failure {
    /// Counts from 1.
    pub step: usize,
    pub line: usize,
    pub target: String,
    pub expected: Reading,
    pub actual: Reading,
}

/// A value of the program. In JSON a plain boolean or number; NaN and infinity are `null`.
#[derive(Copy, Clone, Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Reading {
    Bool(bool),
    Int(i32),
    Real(f64),
}

impl From<Value> for Reading {
    fn from(value: Value) -> Reading {
        match value {
            Value::Bool(v) => Reading::Bool(v),
            Value::Int(v) => Reading::Int(v),
            Value::Real(v) => Reading::Real(v),
        }
    }
}

impl fmt::Display for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Reading::Bool(v) => write!(f, "{v}"),
            Reading::Int(v) => write!(f, "{v}"),
            Reading::Real(v) => write!(f, "{v:?}"),
        }
    }
}
