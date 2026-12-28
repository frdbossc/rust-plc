//! `test` and `deploy`.

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use plc_project::Project;
use plc_testing::report::ScenarioResult;
use plc_testing::{runner, scenario};

use crate::client::{Plc, Status};
use crate::diagnostic::{Diagnostic, SCENARIO_FILE};
use crate::output::Outcome;
use crate::project::{check, report, write_atomically, Checked};
use crate::remote::show;

/// Time for the PLC to report the program it was sent.
const RUNS_WITHIN: Duration = Duration::from_secs(5);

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

pub fn deploy_command(dir: &Path, skip_tests: bool, other_machine: bool, url: &str) -> Outcome {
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
    let bytes = &checked.bytes;
    let crc = checked.artifact.program.id;
    let path = checked.project.artifact_path();
    if let Err(e) = write_atomically(&path, bytes) {
        return outcome.fail(format!("cannot write {}: {e}", path.display()));
    }
    outcome = outcome.field("skipped_tests", skip_tests).field("crc", crc);
    let plc = Plc::new(url);
    // First what will happen, so that it is on the screen also when the change goes wrong.
    let plan = match ready(&plc, &checked, other_machine).and_then(|()| plc.plan_program(bytes)) {
        Ok(plan) => plan,
        Err(e) => return outcome.fail(e),
    };
    outcome = outcome.text(show::change("this change keeps", &plan));
    let sent = plc
        .put_program(bytes)
        .and_then(|change| wait_for_program(&plc, crc).map(|()| change));
    let change = match sent {
        Ok(change) => change,
        Err(e) => return outcome.fail(e),
    };
    let done = match change == plan {
        true => "the PLC has done exactly this".to_string(),
        // Somebody else changed the program in between.
        false => show::change("the PLC has kept", &change),
    };
    let line = format!("deployed {} to {}", path.display(), plc.url());
    outcome
        .field("url", plc.url())
        .text(done)
        .field("change", change)
        .text(line)
}

/// `deploy --plan`: what the change would do. The PLC works it out, because it knows its own
/// variables.
pub fn plan_command(dir: &Path, other_machine: bool, url: &str) -> Outcome {
    let checked = match check(dir) {
        Ok(checked) => checked,
        Err(outcome) => return outcome,
    };
    let outcome = report(Outcome::ok(), &checked.warnings);
    let plc = Plc::new(url);
    let plan = ready(&plc, &checked, other_machine).and_then(|()| plc.plan_program(&checked.bytes));
    match plan {
        Ok(plan) => outcome
            .text(show::change("this change would keep", &plan))
            .field("url", plc.url())
            .field("change", plan),
        Err(e) => outcome.fail(e),
    }
}

fn ready(plc: &Plc, checked: &Checked, other_machine: bool) -> Result<(), String> {
    let status = plc.status()?;
    match other_machine {
        true => Ok(()),
        false => same_machine(plc, &status, &checked.project),
    }
}

/// A program belongs to one machine: the PLC has to have the name and the scan period of the
/// project.
fn same_machine(plc: &Plc, status: &Status, project: &Project) -> Result<(), String> {
    let ours = &project.config.plc;
    if status.name == ours.name && status.period_us == Some(ours.scan_period_us) {
        return Ok(());
    }
    let period = status
        .period_us
        .map_or_else(|| "unknown".to_string(), |us| format!("{us} us"));
    Err(format!(
        "the PLC at {} is \"{}\" with a scan period of {period}, the project is \"{}\" with \
         {} us. Nothing was sent; --other-machine deploys anyway",
        plc.url(),
        status.name,
        ours.name,
        ours.scan_period_us
    ))
}

/// Reads the status until the PLC runs the program with this checksum.
fn wait_for_program(plc: &Plc, crc: u32) -> Result<(), String> {
    let deadline = Instant::now() + RUNS_WITHIN;
    let mut seen = "no status was read".to_string();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(format!(
                "the PLC at {} does not run the new program {} s after it was sent: {seen}",
                plc.url(),
                RUNS_WITHIN.as_secs()
            ));
        }
        match plc.status_within(left) {
            Ok(status) if status.crc == u64::from(crc) => return Ok(()),
            Ok(status) => seen = format!("it reports crc {}, not {crc}", status.crc),
            Err(e) => seen = e,
        }
        thread::sleep(Duration::from_millis(100));
    }
}
