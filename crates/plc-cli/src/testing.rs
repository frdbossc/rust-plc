//! `test` and `deploy`.

use std::path::Path;

use plc_testing::report::ScenarioResult;
use plc_testing::{runner, scenario};

use crate::client::Plc;
use crate::diagnostic::{Diagnostic, SCENARIO_FILE};
use crate::output::Outcome;
use crate::project::{check, report, write_atomically, Checked};

pub fn test_command(dir: &Path) -> Outcome {
    match check(dir) {
        Ok(checked) => run_tests(dir, &checked).0,
        Err(outcome) => outcome,
    }
}

/// Runs every scenario file in path order. The flag is true when all passed.
fn run_tests(dir: &Path, checked: &Checked) -> (Outcome, bool) {
    let outcome = Outcome::ok();
    let files = match scenario::files(dir) {
        Ok(files) => files,
        Err(e) => {
            let message = format!("cannot read {}: {e}", dir.join("tests").display());
            return (report(outcome, &checked.warnings).fail(message), false);
        }
    };

    let mut problems = Vec::new();
    let mut results = Vec::new();
    let mut lines = Vec::new();
    let mut failed = 0;
    let period_us = checked.project.config.plc.scan_period_us;
    for file in &files {
        match scenario::load(dir, file, &checked.artifact) {
            Ok(loaded) => {
                let result = runner::run(&loaded, &checked.artifact, period_us);
                failed += usize::from(!result.passed);
                describe(&result, &mut lines);
                results.push(result);
            }
            Err(found) => {
                failed += 1;
                lines.push(format!("FAIL  {file}: not run"));
                for problem in found {
                    let problem = Diagnostic::error(SCENARIO_FILE, problem);
                    lines.push(format!("      {problem}"));
                    problems.push(problem);
                }
            }
        }
    }

    // Not `report` for the whole list: the problems of scenario files are already in `lines`.
    let mut outcome = outcome;
    for warning in &checked.warnings {
        outcome.note(&warning.to_string());
    }
    let all: Vec<&Diagnostic> = checked.warnings.iter().chain(&problems).collect();
    outcome = outcome.field("problems", all).field("scenarios", &results);
    for line in lines {
        outcome = outcome.text(line);
    }
    if files.is_empty() {
        let message = format!(
            "no tests: there is no .toml file under {}/tests",
            dir.display()
        );
        return (outcome.fail(message), false);
    }
    outcome = outcome.text(format!("{} passed, {failed} failed", files.len() - failed));
    if failed > 0 {
        let message = format!("{failed} of {} scenario files failed", files.len());
        return (outcome.fail(message), false);
    }
    (outcome, true)
}

fn describe(result: &ScenarioResult, lines: &mut Vec<String>) {
    let status = if result.passed { "PASS" } else { "FAIL" };
    lines.push(format!(
        "{status}  {}: {} ({} ms)",
        result.file, result.name, result.simulated_ms
    ));
    for failure in &result.failures {
        lines.push(format!(
            "      {}:{}: step {}: {} is {}, expected {}",
            result.file,
            failure.line,
            failure.step,
            failure.target,
            failure.actual,
            failure.expected
        ));
    }
    if let Some(error) = &result.error {
        lines.push(format!("      {error}"));
    }
}

pub fn deploy_command(dir: &Path, skip_tests: bool, url: &str) -> Outcome {
    let checked = match check(dir) {
        Ok(checked) => checked,
        Err(outcome) => return outcome,
    };
    let mut outcome = if skip_tests {
        let mut outcome = report(Outcome::ok(), &checked.warnings);
        outcome.note("warning: the tests were skipped, this program is not tested");
        outcome
    } else {
        let (outcome, passed) = run_tests(dir, &checked);
        if !passed {
            return outcome;
        }
        outcome
    };

    // The bytes that were tested are the bytes that are written and sent.
    let bytes = checked.artifact.encode();
    let path = checked.project.artifact_path();
    if let Err(e) = write_atomically(&path, &bytes) {
        return outcome.fail(format!("cannot write {}: {e}", path.display()));
    }
    outcome = outcome
        .field("skipped_tests", skip_tests)
        .field("crc", checked.artifact.program.crc32);
    let plc = Plc::new(url);
    if let Err(e) = plc.put_program(&bytes) {
        return outcome.fail(e);
    }
    let line = format!("deployed {} to {}", path.display(), plc.url());
    outcome.field("url", plc.url()).text(line)
}
