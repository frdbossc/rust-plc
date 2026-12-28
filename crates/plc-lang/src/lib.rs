#![forbid(unsafe_code)]
//! Compiles Structured Text for `plc-vm`. The language is in `docs/language.md`, and the design
//! of the compiler in `docs/design/language.md`.

pub mod ast;
mod check;
mod complete;
pub mod consts;
pub mod diag;
mod emit;
mod layout;
pub mod lexer;
pub mod literal;
pub mod names;
pub mod parser;
pub mod reported;
pub mod source;
pub mod stdlib;
pub mod tree;
pub mod types;

use diag::severity;
use plc_vm::{source_hash, verify, Artifact};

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
    let is_error = |problem: &Problem| severity(problem.code) == Severity::Error;
    let mut in_files = parsed.iter().flat_map(|file| &file.problems);
    let has_error = in_files.any(is_error) || found.iter().any(is_error);
    let lost = match has_error {
        true => None,
        false => complete::missing(&parsed, &checked),
    };
    let mut problems: Vec<Problem> = parsed.into_iter().flat_map(|file| file.problems).collect();
    problems.extend(found);
    problems.extend(lost.map(|(file, span, why)| Problem {
        file,
        span,
        ..emit::internal(None, &why)
    }));
    Analysis {
        checked,
        diagnostics: sources.diagnostics(problems),
    }
}

/// Makes a program of the source files.
pub fn compile(files: &[SourceFile], limits: &Limits) -> Output {
    let (made, mut diagnostics) = make(files, limits);
    let artifact = made.and_then(|artifact| {
        // A program that doesn't pass is a mistake in the compiler, never in the source.
        let refused = verify(&artifact.program).map_err(|e| {
            let place = e.pc.and_then(|pc| artifact.lines.find(pc));
            let place = place.map_or(String::new(), |(file, line)| format!(" ({file}:{line})"));
            format!("{}{place}", e.reason)
        });
        match refused.and_then(|_| emit::check_symbols(&artifact)) {
            Ok(()) => Some(artifact),
            Err(why) => {
                let sources = Sources::new(files);
                diagnostics.extend(sources.diagnostics(vec![emit::internal(None, &why)]));
                None
            }
        }
    });
    Output {
        artifact,
        diagnostics,
    }
}

/// The instructions as text, also of a program that the verifier refuses (E0901). To look for
/// mistakes in the compiler.
pub fn listing(files: &[SourceFile], limits: &Limits) -> Option<String> {
    let (made, _) = make(files, limits);
    made.map(|artifact| artifact.program.to_string())
}

/// Everything except the checks of the result.
fn make(files: &[SourceFile], limits: &Limits) -> (Option<Artifact>, Vec<Diagnostic>) {
    let Analysis {
        checked,
        mut diagnostics,
    } = analyze(files);
    if diagnostics.iter().any(|d| d.severity() == Severity::Error) {
        return (None, diagnostics);
    }
    let sources = Sources::new(files);
    let texts: Vec<_> = files
        .iter()
        .map(|file| (file.path.clone(), file.text.clone()))
        .collect();
    match emit::emit(checked, &sources, limits, source_hash(&texts)) {
        Ok(artifact) => (Some(artifact), diagnostics),
        Err(problems) => {
            diagnostics.extend(sources.diagnostics(problems));
            diagnostics.sort_by(|a, b| (&a.file, a.span.start).cmp(&(&b.file, b.span.start)));
            (None, diagnostics)
        }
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
