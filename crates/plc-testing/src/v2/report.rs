//! What a scenario run produced.

use std::fmt;

use plc_vm::v2::Plain;
use serde::{Serialize, Serializer};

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

/// A value of the program, in JSON as in the API.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading(pub Plain);

impl Serialize for Reading {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Plain::Bool(v) => serializer.serialize_bool(*v),
            // Only numbers of up to 32 bits come as `Integer`.
            Plain::Integer(v) => serializer.serialize_i64(*v as i64),
            Plain::Real(v) => serializer.serialize_f64(*v),
            Plain::Text(v) => serializer.serialize_str(v),
            Plain::Nothing => serializer.serialize_none(),
        }
    }
}

impl fmt::Display for Reading {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Plain::Bool(v) => write!(f, "{v}"),
            Plain::Integer(v) => write!(f, "{v}"),
            Plain::Real(v) => write!(f, "{v:?}"),
            Plain::Text(v) => write!(f, "{v:?}"),
            Plain::Nothing => f.write_str("no number"),
        }
    }
}
