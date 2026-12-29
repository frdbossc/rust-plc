//! `check` and `build`.

#[path = "hardware.rs"]
mod hardware;

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process;

use plc_lang::{codes, compile, Limits, SourceFile};
use plc_project::{Problem, Project, SourceError};
use plc_vm::Artifact;

use crate::diagnostic::{Diagnostic, PROJECT_FILE};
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
}

/// Loads and compiles. `Err` is the finished outcome of the command.
pub fn check(dir: &Path) -> Result<Checked, Outcome> {
    match load(dir) {
        Ok(checked) => Ok(checked),
        Err(problems) => Err(report(Outcome::ok(), &problems)
            .fail(format!("the project in {} has errors", dir.display()))),
    }
}

fn load(dir: &Path) -> Result<Checked, Vec<Diagnostic>> {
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
    };
    let output = compile(&files, &limits);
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
    let hw = hardware::check(&project, &files, &artifact);
    if !hw.errors.is_empty() {
        return Err(hw.errors);
    }
    warnings.extend(hw.warnings);
    Ok(Checked {
        project,
        artifact,
        bytes,
        warnings,
    })
}

/// Adds the problems to the outcome, for people and for `--json`.
pub fn report(mut outcome: Outcome, problems: &[Diagnostic]) -> Outcome {
    for problem in problems {
        outcome.note(&problem.to_string());
    }
    outcome.field("problems", problems)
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
    report(Outcome::ok(), &checked.warnings).text(line)
}

pub fn build_command(dir: &Path) -> Outcome {
    let checked = match check(dir) {
        Ok(checked) => checked,
        Err(outcome) => return outcome,
    };
    let outcome = report(Outcome::ok(), &checked.warnings);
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

/// Writes a temporary file next to `path`, then renames it, so that `path` is never half
/// written.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(folder)?;
    let temporary = folder.join(format!(".program.{}.tmp", process::id()));
    let result = fs::File::create(&temporary)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
