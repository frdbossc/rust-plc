//! `check` and `build`.

#[path = "hardware.rs"]
mod hardware;

use std::path::Path;

use plc_lang::ast::{Part, PouKind};
use plc_lang::{codes, compile, compile_tasks, parse, FileId, Limits, SourceFile, TaskSpec};
use plc_project::{Problem, Project, SourceError};
use plc_vm::Artifact;

use crate::diagnostic::{Diagnostic, PROJECT_FILE};
use crate::disk::write_atomically;
use crate::output::Outcome;
use crate::tags;

/// A project that loaded and compiled.
pub struct Checked {
    pub project: Project,
    /// As it comes out of `bytes`. So what is tested is what is written and sent.
    pub artifact: Artifact,
    /// The `.plcb` file.
    pub bytes: Vec<u8>,
    pub warnings: Vec<Diagnostic>,
    /// Each call that can come back to its own POU (R-17.6.2).
    pub comes_back: Vec<String>,
}

/// Loads and compiles. `Err` is the finished outcome of the command.
pub fn check(dir: &Path) -> Result<Checked, Outcome> {
    match load(dir) {
        Ok(checked) => Ok(checked),
        Err(problems) => Err(report(Outcome::ok(), &problems)
            .fail(format!("the project in {} has errors", dir.display()))),
    }
}

/// As [`check`], for who needs no outcome.
pub fn load(dir: &Path) -> Result<Checked, Vec<Diagnostic>> {
    let project_problems = |problems: Vec<Problem>| -> Vec<Diagnostic> {
        problems
            .into_iter()
            .map(|p| Diagnostic::error(PROJECT_FILE, p))
            .collect()
    };
    let project = Project::load(dir).map_err(|e| project_problems(e.problems))?;
    let sources = project.sources().map_err(|e| match e {
        SourceError::Project(e) => project_problems(e.problems),
        SourceError::TooMuch(problem) => vec![Diagnostic::error(codes::SOURCE_TOO_LARGE, problem)],
    })?;
    let files: Vec<_> = sources
        .into_iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    let limits = Limits {
        memory: project.config.limits.memory_kib * 1024,
        steps_per_scan: project.config.limits.steps_per_scan,
        steps_per_slice: project.config.limits.steps_per_slice,
        scan_us: project.config.plc.scan_period_us as u32,
        call_memory: project.config.limits.call_memory_kib * 1024,
    };
    let output = if project.config.tasks.is_empty() {
        compile(&files, &limits)
    } else {
        if let Some(programs) = parsed_program_names(&files) {
            let names: Vec<&str> = programs.iter().map(String::as_str).collect();
            let mismatches = project.config.check_programs(&names);
            if !mismatches.is_empty() {
                return Err(project_problems(mismatches));
            }
        }
        let tasks: Vec<TaskSpec> = project
            .config
            .tasks
            .iter()
            .map(|task| TaskSpec {
                name: task.name.clone(),
                every_scans: task.every_scans,
                programs: task.programs.iter().map(|p| p.name.clone()).collect(),
            })
            .collect();
        compile_tasks(&files, &limits, &tasks)
    };
    let found: Vec<Diagnostic> = output.diagnostics.into_iter().map(From::from).collect();
    let Some(artifact) = output.artifact else {
        return Err(found);
    };
    let bytes = artifact.encode();
    let artifact = Artifact::decode(&bytes).map_err(|e| {
        let problem = Problem {
            file: "src".to_string(),
            line: None,
            message: format!("the compiler made a program that can't run: {e}"),
        };
        vec![Diagnostic::error(codes::INTERNAL, problem)]
    })?;
    let mut warnings = found;
    warnings.extend(tags::check(&project, &artifact.symbols));
    let hw = hardware::check(&project, &files, &artifact, &output.output_writes);
    if !hw.errors.is_empty() {
        return Err(hw.errors);
    }
    warnings.extend(hw.warnings);
    Ok(Checked {
        project,
        artifact,
        bytes,
        warnings,
        comes_back: output.comes_back,
    })
}

/// Returns every `PROGRAM` name declared in `files` when all files are valid UTF-8 and parse
/// without errors, so `MachineConfig::check_programs` can report `E0001` with `machine.toml`
/// line numbers instead of hiding ST syntax errors.
fn parsed_program_names(files: &[SourceFile]) -> Option<Vec<String>> {
    let mut programs = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let text = std::str::from_utf8(&file.text).ok()?;
        let parsed = parse(FileId(index as u16), text);
        if !parsed.problems.is_empty() {
            return None;
        }
        for part in parsed.parts {
            if let Part::Pou(pou) = part {
                if pou.kind == PouKind::Program {
                    programs.push(pou.name.text.into_string());
                }
            }
        }
    }
    Some(programs)
}

/// Adds the problems to the outcome, for people and for `--json`.
pub fn report(mut outcome: Outcome, problems: &[Diagnostic]) -> Outcome {
    for problem in problems {
        outcome.note(&problem.to_string());
    }
    outcome.field("problems", problems)
}

/// The warnings of a right program, and which calls can come back. That is no mistake, but people
/// want to know it: such a program can stop with F0007.
fn with_warnings(checked: &Checked) -> Outcome {
    let mut outcome = report(Outcome::ok(), &checked.warnings);
    if checked.comes_back.is_empty() {
        return outcome;
    }
    for call in &checked.comes_back {
        outcome.note(&format!("note: {call}"));
    }
    outcome.note(&format!(
        "note: at most 128 calls can be open in a task, with {} KiB for their variables \
         (call_memory_kib)",
        checked.project.config.limits.call_memory_kib
    ));
    outcome.field("comes_back", &checked.comes_back)
}

pub fn check_command(dir: &Path) -> Outcome {
    let checked = match check(dir) {
        Ok(checked) => checked,
        Err(outcome) => return outcome,
    };
    let line = format!(
        "ok: {}: {} instructions, {} variables, {} warnings",
        checked.project.config.plc.name,
        checked.artifact.program.code.len(),
        checked.artifact.symbols.count(""),
        checked.warnings.len(),
    );
    with_warnings(&checked).text(line)
}

pub fn build_command(dir: &Path) -> Outcome {
    let checked = match check(dir) {
        Ok(checked) => checked,
        Err(outcome) => return outcome,
    };
    let outcome = with_warnings(&checked);
    let path = checked.project.artifact_path();
    let bytes = &checked.bytes;
    if let Err(e) = write_atomically(&path, bytes) {
        return outcome.fail(format!("cannot write {}: {e}", path.display()));
    }
    let line = format!("wrote {} ({} bytes)", path.display(), bytes.len());
    outcome
        .field("artifact", path.display().to_string())
        .field("bytes", bytes.len())
        .field("crc", checked.artifact.program.id)
        .text(line)
}
