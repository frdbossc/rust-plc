//! The proof that an error was reported.
//!
//! After an error the compiler goes on, with something in the place of what is wrong: a bad
//! expression, an unknown type. Everything that meets it stays silent, so that one mistake
//! gives one error. That is only right when the error is really there. Otherwise a statement
//! disappears without a word, and the PLC runs a program that isn't the one in the source.
//!
//! So everything of that kind holds a [`Reported`], and only [`Reports::error`] makes one.

use std::ops::Deref;

use super::diag::{severity, Severity};
use super::source::Problem;
use super::types::TypeId;

/// There is an error, and the user sees it. Nobody else can make one.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Reported(());

/// Something, or the proof that there is an error in its place.
pub type Outcome<T> = Result<T, Reported>;

/// All problems of a part of the work. They can be read and added, never taken away.
#[derive(Clone, Debug, Default)]
pub struct Reports(Vec<Problem>);

impl Reports {
    /// `problem` must be an error, not a warning.
    pub fn error(&mut self, problem: Problem) -> Reported {
        debug_assert_eq!(severity(problem.code), Severity::Error);
        self.0.push(problem);
        Reported(())
    }

    /// Something that doesn't keep the program from running, so it proves nothing.
    pub fn warning(&mut self, problem: Problem) {
        debug_assert_eq!(severity(problem.code), Severity::Warning);
        self.0.push(problem);
    }

    /// Adds what to do to the last problem.
    pub fn help(&mut self, help: impl Into<String>) {
        if let Some(problem) = self.0.last_mut() {
            problem.help = Some(help.into());
        }
    }

    pub fn into_vec(self) -> Vec<Problem> {
        self.0
    }
}

impl Deref for Reports {
    type Target = [Problem];

    fn deref(&self) -> &[Problem] {
        &self.0
    }
}

impl TypeId {
    /// The type, unless it is the one of [`TypeId::unknown`], which needed a proof itself.
    pub fn known(self) -> Outcome<TypeId> {
        if self.is_unknown() {
            Err(Reported(()))
        } else {
            Ok(self)
        }
    }
}
