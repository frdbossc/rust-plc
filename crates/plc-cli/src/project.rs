//! `check` and `build`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process;

use plc_project::{Address, Problem, Project, Tag};
use plc_vm::Artifact;

use crate::diagnostic::{Diagnostic, Severity, PROJECT_FILE, SHARED_ADDRESS};
use crate::output::Outcome;

/// A project that loaded and compiled.
pub struct Checked {
    pub project: Project,
    pub artifact: Artifact,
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
    let source = project.source().map_err(|e| project_problems(e.problems))?;
    let artifact = plc_lang::compile(&source).map_err(|errors| {
        errors
            .into_iter()
            .map(|e| Diagnostic {
                severity: Severity::Error,
                file: "main.st".to_string(),
                line: Some(e.line as usize),
                code: e.code,
                message: e.message,
            })
            .collect::<Vec<_>>()
    })?;
    let warnings = shared_addresses(&project.tags);
    Ok(Checked {
        project,
        artifact,
        warnings,
    })
}

/// One warning for each tag whose address an earlier tag already has.
fn shared_addresses(tags: &[Tag]) -> Vec<Diagnostic> {
    let mut first: BTreeMap<Address, &str> = BTreeMap::new();
    let mut warnings = Vec::new();
    for tag in tags {
        let Ok(address) = tag.address.parse::<Address>() else {
            continue; // no address: `Project::load` refused every other bad text
        };
        if let Some(other) = first.get(&address) {
            warnings.push(Diagnostic {
                severity: Severity::Warning,
                file: "tags.toml".to_string(),
                line: None,
                code: SHARED_ADDRESS,
                message: format!("tags \"{other}\" and \"{}\" both use {address}", tag.name),
            });
        } else {
            first.insert(address, &tag.name);
        }
    }
    warnings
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
        checked.artifact.program.len,
        checked.artifact.symbols.len(),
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
    let bytes = checked.artifact.encode();
    if let Err(e) = write_atomically(&path, &bytes) {
        return outcome.fail(format!("cannot write {}: {e}", path.display()));
    }
    let line = format!("wrote {} ({} bytes)", path.display(), bytes.len());
    outcome
        .field("artifact", path.display().to_string())
        .field("bytes", bytes.len())
        .field("crc", checked.artifact.program.crc32)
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
