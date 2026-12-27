//! Variables, and the online change.

use plc_vm::{Artifact, Value};
use serde_json::Value as Json;

use crate::events::Severity;
use crate::host::Command;
use crate::lock;
use crate::value::{from_json, to_json};

use super::{Result, Service, ServiceError, VariableView};

impl Service {
    /// In declaration order.
    pub fn variables(&self) -> Vec<VariableView> {
        let program = lock(&self.program);
        let vars = self.frame().vars;
        program
            .artifact
            .symbols
            .iter()
            .map(|symbol| VariableView {
                name: symbol.name.clone(),
                ty: symbol.ty.to_string(),
                value: vars
                    .read(symbol.ty, symbol.index)
                    .map_or(Json::Null, to_json),
                retain: symbol.retain,
            })
            .collect()
    }

    pub fn variable_values(&self) -> Vec<(String, Value)> {
        let program = lock(&self.program);
        let vars = self.frame().vars;
        let symbols = program.artifact.symbols.iter();
        symbols
            .filter_map(|s| Some((s.name.clone(), vars.read(s.ty, s.index)?)))
            .collect()
    }

    pub fn write_variable(&self, name: &str, value: &Json) -> Result<()> {
        let symbol = lock(&self.program)
            .artifact
            .find(name)
            .cloned()
            .ok_or_else(|| ServiceError::NotFound(format!("there is no variable {name:?}")))?;
        let value = from_json(symbol.ty, value).ok_or_else(|| {
            ServiceError::Invalid(format!("{} is {}, not {value}", symbol.name, symbol.ty))
        })?;
        // Type and index are right, so the scan never refuses this.
        self.request(Command::Write {
            ty: symbol.ty,
            index: symbol.index,
            value,
        })
        .map(drop)
    }

    /// Online change to the program in `plcb`, the content of a `.plcb` file. Variables, timers
    /// and outputs stay as they are.
    pub fn change_program(&self, plcb: &[u8]) -> Result<()> {
        let new = Artifact::decode(plcb).map_err(|e| ServiceError::BadProgram(e.to_string()))?;
        let one_at_a_time = lock(&self.changing_program);
        let mut program = lock(&self.program);
        self.check_scan()?;
        if !program.artifact.same_layout(&new) {
            return Err(ServiceError::Conflict(format!(
                "the variables are not the same: {}. Restart plc-runtime with the new program",
                difference(&program.artifact, &new)
            )));
        }
        let crc = new.program.crc32;
        program.writer.publish(new.program);
        program.artifact = new;
        // The names and places of the variables are the same in both, so others can go on.
        drop(program);
        self.wait(|frame| frame.program_crc == crc)?;
        drop(one_at_a_time);
        let text = format!(
            "Online change to program 0x{crc:08X}. A restart loads the one in the project folder"
        );
        self.log(Severity::Info, "Program", text);
        Ok(())
    }
}

#[cfg(test)]
impl Service {
    /// Holds the lock that everything needs, also the log.
    pub(crate) fn lock_frames_for_test(&self) -> impl Drop + '_ {
        lock(&self.frames)
    }

    /// Holds the lock that most reads need.
    pub(crate) fn lock_program_for_test(&self) -> impl Drop + '_ {
        lock(&self.program)
    }
}

/// The first difference in the variables, for a person.
fn difference(old: &Artifact, new: &Artifact) -> String {
    for symbol in &old.symbols {
        let name = &symbol.name;
        let Some(other) = new.find(name) else {
            return format!("{name} is gone");
        };
        if other.ty != symbol.ty {
            return format!("{name} was {} and is now {}", symbol.ty, other.ty);
        }
        if other.retain != symbol.retain {
            return format!("RETAIN of {name} changed");
        }
    }
    match new.symbols.iter().find(|s| old.find(&s.name).is_none()) {
        Some(symbol) => format!("{} is new", symbol.name),
        None => "their order changed".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_first_difference() {
        let compile = |source: &str| plc_lang::compile(source).unwrap();
        let old = compile("VAR A : INT; B : INT; END_VAR");
        for (source, expected) in [
            ("VAR A : INT; END_VAR", "B is gone"),
            ("VAR A : INT; B : INT; C : BOOL; END_VAR", "C is new"),
            (
                "VAR A : REAL; B : INT; END_VAR",
                "A was INT and is now REAL",
            ),
            ("VAR B : INT; A : INT; END_VAR", "their order changed"),
            (
                "VAR RETAIN A : INT; END_VAR VAR B : INT; END_VAR",
                "RETAIN of A changed",
            ),
        ] {
            let new = compile(source);
            assert!(!old.same_layout(&new));
            assert_eq!(difference(&old, &new), expected);
        }
    }
}
