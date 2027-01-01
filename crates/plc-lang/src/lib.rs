#![forbid(unsafe_code)]
//! Compiles Structured Text for `plc-vm`. The language is in `docs/language.md`, and the design
//! of the compiler in `docs/design/language.md`.

pub mod ast;
mod check;
mod complete;
pub mod consts;
pub mod diag;
mod emit;
pub mod explain;
pub mod format;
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
use tree::PouId;

pub use check::check;
pub use diag::{codes, Diagnostic, Severity};
pub use explain::{explain, CodeKind, Explanation};
pub use format::format;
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

/// One task from `machine.toml` (chapter 16.1 of `docs/language.md`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskSpec {
    pub name: String,
    /// Starts a run every `every_scans` scans (`1..=14_400_000`).
    pub every_scans: u32,
    /// PROGRAM names in execution order.
    pub programs: Vec<String>,
}

/// The limits that a project can set (chapter 12.2 of `docs/language.md`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Limits {
    /// In bytes, without the inputs and outputs.
    pub memory: u32,
    pub steps_per_scan: u32,
    /// Shared per scan by tasks with `every_scans > 1` (R-16.2.4).
    pub steps_per_slice: u32,
    /// Scan period in microseconds (250..=1_000_000).
    pub scan_us: u32,
    /// Bytes for the variables of the calls in a task that has a call that can come back
    /// (R-17.6.2).
    pub call_memory: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory: 1024 * 1024,
            steps_per_scan: 1_000_000,
            steps_per_slice: plc_vm::memory::DEFAULT_STEPS_PER_SLICE,
            scan_us: plc_vm::memory::DEFAULT_SCAN_US,
            call_memory: 64 * 1024,
        }
    }
}

/// Most errors in one [`Output`] (R-7.1.3).
pub const MAX_ERRORS: usize = 100;
/// Most levels inside each other in the source (R-12.1.1).
pub const MAX_NESTING: usize = 64;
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

/// Reads and checks all files of a project without tasks.
pub fn analyze(files: &[SourceFile]) -> Analysis {
    analyze_tasks(files, &[])
}

/// Reads and checks all files of a project with the configured tasks.
pub fn analyze_tasks(files: &[SourceFile], tasks: &[TaskSpec]) -> Analysis {
    let sources = Sources::new(files);
    let parsed = sources.parse();
    let (checked, found) = check::check_with_tasks(&sources, &parsed, tasks);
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

/// Makes a program of the source files without tasks.
pub fn compile(files: &[SourceFile], limits: &Limits) -> Output {
    compile_tasks(files, limits, &[])
}

/// Makes a program of the source files with the configured tasks.
pub fn compile_tasks(files: &[SourceFile], limits: &Limits, tasks: &[TaskSpec]) -> Output {
    let (made, mut diagnostics, notes) = make(files, limits, tasks);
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
        comes_back: notes.comes_back,
        output_writes: notes.output_writes,
    }
}

/// The instructions as text, also of a program that the verifier refuses (E0901). To look for
/// mistakes in the compiler.
pub fn listing(files: &[SourceFile], limits: &Limits) -> Option<String> {
    listing_tasks(files, limits, &[])
}

/// Like [`listing`], with configured tasks.
pub fn listing_tasks(files: &[SourceFile], limits: &Limits, tasks: &[TaskSpec]) -> Option<String> {
    let (made, ..) = make(files, limits, tasks);
    made.map(|artifact| artifact.program.to_string())
}

/// What people and tools want to know about a program without errors.
#[derive(Default)]
struct Notes {
    comes_back: Vec<String>,
    output_writes: Vec<OutputWrite>,
}

impl Notes {
    fn new(checked: &Checked, sources: &Sources) -> Self {
        let place = |pou: PouId, span: Span| {
            let file = checked.pous[pou.0 as usize].file;
            let (line, column) = sources.position(file, span.start);
            (sources.place(file, span.start).0.to_string(), line, column)
        };
        let comes_back = checked.comes_back.iter().map(|&(pou, span)| {
            let (file, line, _) = place(pou, span);
            let name = checked.full_name(pou);
            format!("{file}:{line}: this call in {name} can come back to {name}")
        });
        let writes = check::tasks::output_writes(checked).into_iter();
        let output_writes = writes.map(|(pou, span, bytes)| {
            let (file, line, column) = place(pou, span);
            OutputWrite {
                pou: checked.full_name(pou),
                file,
                line,
                column,
                bytes,
            }
        });
        Self {
            comes_back: comes_back.collect(),
            output_writes: output_writes.collect(),
        }
    }
}

/// Everything except the checks of the result.
fn make(
    files: &[SourceFile],
    limits: &Limits,
    tasks: &[TaskSpec],
) -> (Option<Artifact>, Vec<Diagnostic>, Notes) {
    let Analysis {
        checked,
        mut diagnostics,
    } = analyze_tasks(files, tasks);
    if diagnostics.iter().any(|d| d.severity() == Severity::Error) {
        return (None, diagnostics, Notes::default());
    }
    let sources = Sources::new(files);
    let notes = Notes::new(&checked, &sources);
    let texts: Vec<_> = files
        .iter()
        .map(|file| (file.path.clone(), file.text.clone()))
        .collect();
    match emit::emit(checked, &sources, limits, tasks, source_hash(&texts)) {
        Ok(artifact) => (Some(artifact), diagnostics, notes),
        Err(problems) => {
            diagnostics.extend(sources.diagnostics(problems));
            diagnostics.sort_by(|a, b| (&a.file, a.span.start).cmp(&(&b.file, b.span.start)));
            (None, diagnostics, Notes::default())
        }
    }
}

/// A statement that writes outputs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputWrite {
    /// Such as `Motor` or `Motor.Start`.
    pub pou: String,
    pub file: String,
    pub line: u32,
    pub column: u32,
    /// The bits, by byte of `%Q`.
    pub bytes: Vec<(u8, u8)>,
}

/// What the compiler gives back.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    /// For people: each call that can come back to its own POU (R-17.6.2).
    pub comes_back: Vec<String>,
    /// Where the program writes outputs. Empty when there is an error.
    pub output_writes: Vec<OutputWrite>,
    /// `None` when there is an error. A warning doesn't matter.
    pub artifact: Option<Artifact>,
    /// By file name and place.
    pub diagnostics: Vec<Diagnostic>,
}
