//! `plcctl fmt`: deterministic Structured Text formatting (`--check` and in-place).

use std::path::Path;

use plc_lang::{codes, format as format_st};
use plc_project::{Problem, Project, SourceError};

use crate::diagnostic::{Diagnostic, PROJECT_FILE};
use crate::disk::write_atomically;
use crate::output::Outcome;
use crate::project::report;

pub fn fmt_command(dir: &Path, check: bool) -> Outcome {
    let project_problems = |problems: Vec<Problem>| -> Vec<Diagnostic> {
        problems
            .into_iter()
            .map(|p| Diagnostic::error(PROJECT_FILE, p))
            .collect()
    };

    let project = match Project::load(dir) {
        Ok(project) => project,
        Err(e) => {
            let problems = project_problems(e.problems);
            return report(Outcome::ok(), &problems)
                .fail(format!("the project in {} has errors", dir.display()));
        }
    };

    let sources = match project.sources() {
        Ok(sources) => sources,
        Err(SourceError::Project(e)) => {
            let problems = project_problems(e.problems);
            return report(Outcome::ok(), &problems)
                .fail(format!("the project in {} has errors", dir.display()));
        }
        Err(SourceError::TooMuch(problem)) => {
            let problems = vec![Diagnostic::error(codes::SOURCE_TOO_LARGE, problem)];
            return report(Outcome::ok(), &problems)
                .fail(format!("the project in {} has errors", dir.display()));
        }
    };

    let mut problems = Vec::new();
    let mut formatted_files = Vec::new();

    for (rel_path, bytes) in &sources {
        let text = match std::str::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                problems.push(Diagnostic::error(
                    codes::NOT_UTF8,
                    Problem {
                        file: rel_path.clone(),
                        line: Some(1),
                        message: "file is not valid UTF-8".to_string(),
                    },
                ));
                continue;
            }
        };
        match format_st(rel_path, text) {
            Ok(formatted) => formatted_files.push((rel_path.clone(), text, formatted)),
            Err(diags) => problems.extend(diags.into_iter().map(Diagnostic::from)),
        }
    }

    if !problems.is_empty() {
        return report(Outcome::ok(), &problems)
            .field("check", check)
            .field("checked", sources.len())
            .field("changed", Vec::<String>::new())
            .fail(format!("cannot format {}", dir.display()));
    }

    let checked = formatted_files.len();
    let mut changed = Vec::new();
    let mut outcome = Outcome::ok();

    for (rel_path, original, formatted) in formatted_files {
        if formatted == original {
            continue;
        }
        changed.push(rel_path.clone());
        if check {
            outcome = outcome.text(&rel_path);
        } else {
            let abs_path = project.root.join(&rel_path);
            if let Err(e) = write_atomically(&abs_path, formatted.as_bytes()) {
                return outcome
                    .field("check", check)
                    .field("checked", checked)
                    .field("changed", &changed)
                    .fail(format!("cannot write {}: {e}", abs_path.display()));
            }
            outcome = outcome.text(format!("formatted {rel_path}"));
        }
    }

    outcome = outcome
        .field("check", check)
        .field("checked", checked)
        .field("changed", &changed);

    if check {
        if changed.is_empty() {
            outcome.text(format!("ok: {checked} files formatted"))
        } else {
            outcome.fail(format!(
                "{} of {checked} files need formatting",
                changed.len()
            ))
        }
    } else if changed.is_empty() {
        outcome.text(format!("ok: {checked} files already formatted"))
    } else {
        outcome.text(format!("formatted {} of {checked} files", changed.len()))
    }
}
