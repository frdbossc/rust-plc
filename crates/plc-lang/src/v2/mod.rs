//! The compiler of phase 3, see `docs/design/language.md`. It stands next to the old one until
//! the switch, and only tests use it.
//!
//! The result of step J1 is `compile(files: &[SourceFile], limits: &Limits) -> Output`.

pub mod ast;
mod check;
pub mod consts;
pub mod diag;
pub mod lexer;
pub mod literal;
pub mod names;
pub mod parser;
pub mod source;
pub mod stdlib;
pub mod tree;
pub mod types;

use plc_vm::v2::Artifact;

pub use check::check;
pub use diag::{codes, Diagnostic, Severity};
pub use parser::{parse, Parsed};
pub use source::{FileId, LineIndex, Problem, Sources, Span};
pub use tree::Checked;

/// One `.st` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceFile {
    /// Relative to the project folder, with `/`, such as `src/pumps/main.st`.
    pub path: String,
    /// As in the file. The compiler reports text that isn't UTF-8.
    pub text: Vec<u8>,
}

/// The limits that a project can set (chapter 12.2 of `docs/language.md`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// In bytes, without the inputs and outputs.
    pub memory: u32,
    pub steps_per_scan: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory: 1024 * 1024,
            steps_per_scan: 1_000_000,
        }
    }
}

/// Most errors in one [`Output`] (R-7.1.3).
pub const MAX_ERRORS: usize = 100;
/// Most levels inside each other in the source (R-12.1.1).
pub const MAX_NESTING: usize = 64;
/// Most constants that need each other (R-12.1.2). For types see `plc_vm`.
pub const MAX_CONSTANT_DEPTH: usize = 32;
/// Most bytes of one file (R-12.1.6).
pub const MAX_FILE_BYTES: usize = 1024 * 1024;
/// Most files, and most bytes of all files together (R-12.1.7).
pub const MAX_FILES: usize = 1_000;
pub const MAX_SOURCE_BYTES: usize = 16 * 1024 * 1024;

/// What is known about a project before it becomes instructions.
pub struct Analysis {
    /// Complete only when no diagnostic is an error.
    pub checked: Checked,
    /// By file name and place.
    pub diagnostics: Vec<Diagnostic>,
}

/// Reads and checks all files of a project.
pub fn analyze(files: &[SourceFile]) -> Analysis {
    let sources = Sources::new(files);
    let parsed = sources.parse();
    let (checked, found) = check(&sources, &parsed);
    let mut problems: Vec<Problem> = parsed.into_iter().flat_map(|file| file.problems).collect();
    problems.extend(found);
    Analysis {
        checked,
        diagnostics: sources.diagnostics(problems),
    }
}

/// What the compiler gives back.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// `None` when there is an error. A warning doesn't matter.
    pub artifact: Option<Artifact>,
    /// By file name and place.
    pub diagnostics: Vec<Diagnostic>,
}
