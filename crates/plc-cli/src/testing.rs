//! `test` and `deploy`.

use std::path::Path;

use plc_project::Project;
use plc_testing::report::{Coverage, ScenarioResult};
use plc_testing::{junit, runner, scenario};
use serde_json::Value;

use crate::args::DeployOptions;
use crate::client::{Plc, Status};
use crate::diagnostic::{Diagnostic, SCENARIO_FILE};
use crate::disk::write_atomically;
use crate::output::Outcome;
use crate::project::{check, report, Checked};
use crate::remote::show;
use crate::watch;

pub fn test_command(dir: &Path, junit: Option<&Path>) -> Outcome {
    match check(dir) {
        Ok(checked) => run_tests(dir, &checked, junit).0,
        Err(outcome) => outcome,
    }
}

/// Runs every scenario file in path order. The flag is true when all passed.
fn run_tests(dir: &Path, checked: &Checked, junit_path: Option<&Path>) -> (Outcome, bool) {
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
    let mut load_errors = Vec::new();
    let mut lines = Vec::new();
    let mut failed = 0;
    let mut executed_pcs = vec![false; checked.artifact.program.code.len()];
    let period_us = checked.project.config.plc.scan_period_us;
    for file in &files {
        match scenario::load(dir, file, &checked.artifact) {
            Ok(loaded) => {
                let result = runner::run_with_coverage(
                    &loaded,
                    &checked.artifact,
                    period_us,
                    &mut executed_pcs,
                );
                failed += usize::from(!result.passed);
                describe(&result, &mut lines);
                results.push(result);
            }
            Err(found) => {
                failed += 1;
                lines.push(format!("FAIL  {file}: not run"));
                let mut messages = Vec::new();
                for problem in found {
                    let problem = Diagnostic::error(SCENARIO_FILE, problem);
                    let text = problem.to_string();
                    lines.push(format!("      {text}"));
                    messages.push(text);
                    problems.push(problem);
                }
                load_errors.push((file.clone(), messages));
            }
        }
    }

    let coverage = Coverage::from_executed(&checked.artifact.lines, &executed_pcs);

    // Not `report` for the whole list: the problems of scenario files are already in `lines`.
    let mut outcome = outcome;
    for warning in &checked.warnings {
        outcome.note(&warning.to_string());
    }
    let all: Vec<&Diagnostic> = checked.warnings.iter().chain(&problems).collect();
    outcome = outcome
        .field("problems", all)
        .field("scenarios", &results)
        .field("coverage", &coverage);

    let mut junit_error = None;
    if let Some(path) = junit_path {
        let xml = junit::render(
            &checked.project.config.plc.name,
            &results,
            &load_errors,
            Some(&coverage),
        );
        let target = if path.parent().is_none_or(|p| p.as_os_str().is_empty()) {
            Path::new(".").join(path)
        } else {
            path.to_path_buf()
        };
        match write_atomically(&target, xml.as_bytes()) {
            Ok(()) => {
                outcome = outcome.field("junit", path.display().to_string());
            }
            Err(e) => {
                junit_error = Some(format!("cannot write {}: {e}", path.display()));
            }
        }
    }

    for line in lines {
        outcome = outcome.text(line);
    }
    if files.is_empty() {
        let message = format!(
            "no tests: there is no .toml file under {}/tests",
            dir.display()
        );
        let message = match junit_error {
            Some(err) => format!("{message}; {err}"),
            None => message,
        };
        return (outcome.fail(message), false);
    }
    outcome = outcome.text(format!("{} passed, {failed} failed", files.len() - failed));
    if failed > 0 {
        let message = format!("{failed} of {} scenario files failed", files.len());
        let message = match junit_error {
            Some(err) => format!("{message}; {err}"),
            None => message,
        };
        return (outcome.fail(message), false);
    }
    if let Some(err) = junit_error {
        return (outcome.fail(err), false);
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
        if let Some(note) = &failure.note {
            lines.push(format!("      note: {note}"));
        }
    }
    if let Some(error) = &result.error {
        lines.push(format!("      {error}"));
    }
    for left in &result.left_out {
        lines.push(format!(
            "      note: task {:?} left out {} start(s)",
            left.task, left.count
        ));
    }
}

pub fn deploy_command(dir: &Path, options: &DeployOptions, url: &str) -> Outcome {
    let checked = match check(dir) {
        Ok(checked) => checked,
        Err(outcome) => return outcome,
    };
    let crc = checked.artifact.program.id;
    if let Some(planned) = options.crc.filter(|planned| *planned != crc) {
        let text = format!(
            "the files have changed since the plan: they make program {crc}, not {planned}. \
             Nothing was sent"
        );
        return report(Outcome::ok(), &checked.warnings)
            .field("crc", crc)
            .fail(text);
    }
    let mut outcome = if options.skip_tests {
        let mut outcome = report(Outcome::ok(), &checked.warnings);
        outcome.note("warning: the tests were skipped, this program is not tested");
        outcome
    } else {
        let (outcome, passed) = run_tests(dir, &checked, None);
        if !passed {
            return outcome;
        }
        outcome
    };

    // The bytes that were tested are the bytes that are sent and written.
    let bytes = &checked.bytes;
    let plc = Plc::new(url);
    outcome = outcome
        .field("skipped_tests", options.skip_tests)
        .field("crc", crc)
        .field("url", plc.url());
    // First what will happen, so that it is on the screen also when the change goes wrong.
    let before = match ready(&plc, &checked, options.other_machine) {
        Ok(status) => status,
        Err(e) => return outcome.fail(e),
    };
    let plan = match plc.plan_program(bytes) {
        Ok(plan) => plan,
        Err(e) => return outcome.fail(e),
    };
    outcome = outcome.text(show::change("this change keeps", &plan));

    let change = match plc.put_program(bytes) {
        Ok(change) => Some(change),
        Err(failure) if failure.is_open => {
            outcome.note(&format!("warning: {}", failure.text));
            None
        }
        Err(failure) => return outcome.fail(failure.text),
    };
    if let Err(e) = watch::for_program(&plc, crc) {
        return outcome.fail(match change {
            Some(_) => e,
            None => format!("{e}. When it still comes later, deploy again to write it to disk too"),
        });
    }
    let done = match &change {
        None => "the PLC has the new program, but did not say what it kept".to_string(),
        Some(change) if *change == plan => "the PLC has done exactly this".to_string(),
        // Somebody else changed the program in between.
        Some(change) => show::change("the PLC has kept", change),
    };
    outcome = outcome.text(done);
    let kept = change.as_ref().unwrap_or(&plan)["kept"].clone();
    if let Some(change) = change {
        outcome = outcome.field("change", change);
    }

    // Only now, because `plc-runtime` loads this file when it starts: a program that the PLC
    // refused must not run then.
    let path = checked.project.artifact_path();
    let written = write_atomically(&path, bytes);
    let mut problems = Vec::new();
    let mut deploy_warnings = Vec::new();
    match watch::some_scans_for_deploy(&plc, crc) {
        Err(e) => problems.push(e),
        Ok(after_deploy) => {
            let after = after_deploy.status;
            outcome = outcome
                .text(state_after(&before, &after))
                .field("state", &after.state)
                .field("fault", &after.fault);
            if after.crc != u64::from(crc) {
                problems.push(format!(
                    "another program came in between: the PLC has {}, not {crc}",
                    after.crc
                ));
            } else if after.is_in("FAULT") && !before.is_in("FAULT") {
                problems.push(why_it_stopped(&after, &kept));
            } else if after.is_in("RUN") {
                if !after_deploy.unseen_tasks.is_empty() {
                    let msg = format!(
                        "warning: task(s) did not end a run within 30 s: {}",
                        after_deploy.unseen_tasks.join(", ")
                    );
                    outcome.note(&msg);
                    deploy_warnings.push(msg);
                }
                let period_us = after
                    .period_us
                    .unwrap_or(checked.project.config.plc.scan_period_us);
                if let Some(us) = after.full_slice_us {
                    if us > period_us / 2 {
                        let msg = format!(
                            "warning: a scan with a full slice took {us} us, more than half of \
                             the {period_us} us scan period; lower limits.steps_per_slice in \
                             machine.toml"
                        );
                        outcome.note(&msg);
                        deploy_warnings.push(msg);
                    }
                }
            }
        }
    }
    if !deploy_warnings.is_empty() {
        outcome = outcome.field("warnings", &deploy_warnings);
    }
    if let Err(e) = written {
        let path = path.display();
        problems.push(format!(
            "the PLC has the new program, but {path} can't be written, so a restart loads the \
             one before: {e}"
        ));
    }
    match problems.is_empty() {
        true => outcome.text(format!("deployed {} to {}", path.display(), plc.url())),
        false => outcome.fail(problems.join(". ")),
    }
}

/// The state after a change, and what the program needs to run.
fn state_after(before: &Status, after: &Status) -> String {
    match after.state.as_str() {
        "FAULT" if before.is_in("FAULT") => format!(
            "the PLC is in FAULT, as before: {}\n\
             the new program runs after `plcctl reset` and `plcctl start`",
            after.fault_text()
        ),
        "STOP" => "the PLC is in STOP, the new program runs after `plcctl start`".to_string(),
        "STARTING" => "the PLC is in STARTING, no program runs yet".to_string(),
        state => format!("the PLC is in {state}"),
    }
}

/// The program that was sent is in the PLC, and the PLC isn't in RUN any more.
fn why_it_stopped(after: &Status, kept: &Value) -> String {
    let fault = after.fault_text();
    let mut text = format!("the PLC has the new program and went to FAULT: {fault}");
    // Only a program error can come from a value.
    if after.fault["code"] == 1 && *kept != 0 {
        text += &format!(
            ". A value that the PLC kept may be the reason ({kept} kept): the tests start \
             without them. `plcctl vars` shows them. Correct it with `plcctl set NAME VALUE`, \
             then `plcctl reset` and `plcctl start`. Or start plc-runtime again: then only \
             RETAIN variables keep their value"
        );
    }
    text
}

/// `deploy --plan`: what the change would do. The PLC works it out, because it knows its own
/// variables.
pub fn plan_command(dir: &Path, other_machine: bool, url: &str) -> Outcome {
    let checked = match check(dir) {
        Ok(checked) => checked,
        Err(outcome) => return outcome,
    };
    let outcome = report(Outcome::ok(), &checked.warnings);
    let crc = checked.artifact.program.id;
    let plc = Plc::new(url);
    let plan = ready(&plc, &checked, other_machine).and_then(|_| plc.plan_program(&checked.bytes));
    match plan {
        Ok(plan) => outcome
            .text(show::change("this change would keep", &plan))
            .text(format!("this is program {crc}"))
            .field("crc", crc)
            .field("url", plc.url())
            .field("change", plan),
        Err(e) => outcome.fail(e),
    }
}

/// The status before the change, of the right machine.
fn ready(plc: &Plc, checked: &Checked, other_machine: bool) -> Result<Status, String> {
    let status = plc.status()?;
    match is_other_machine(plc, &status, &checked.project) {
        Some(why) if !other_machine => Err(format!(
            "{why}. Nothing was sent; --other-machine deploys anyway"
        )),
        _ => Ok(status),
    }
}

/// A program belongs to one machine: the PLC has to have the name and the scan period of the
/// project. The text says what differs.
pub fn is_other_machine(plc: &Plc, status: &Status, project: &Project) -> Option<String> {
    let ours = &project.config.plc;
    if status.name == ours.name && status.period_us == Some(ours.scan_period_us) {
        return None;
    }
    let period = status
        .period_us
        .map_or_else(|| "unknown".to_string(), |us| format!("{us} us"));
    Some(format!(
        "the PLC at {} is \"{}\" with a scan period of {period}, the project is \"{}\" with \
         {} us",
        plc.url(),
        status.name,
        ours.name,
        ours.scan_period_us
    ))
}

#[cfg(test)]
mod tests {
    use plc_testing::report::{Failure, Reading, ScenarioResult, TaskLeftOut};
    use plc_vm::Plain;

    use super::describe;

    #[test]
    fn describe_includes_failure_notes_and_left_out_starts() {
        let result = ScenarioResult {
            file: "tests/slow.toml".to_string(),
            name: "slow task".to_string(),
            passed: false,
            simulated_ms: 5.0,
            failures: vec![Failure {
                step: 2,
                line: 8,
                target: "Quality.Done".to_string(),
                expected: Reading(Plain::Bool(true)),
                actual: Reading(Plain::Bool(false)),
                note: Some(
                    "PROGRAM Quality (task \"quality\") has not ended a run in this step"
                        .to_string(),
                ),
            }],
            error: None,
            trace: vec![],
            left_out: vec![TaskLeftOut {
                task: "quality".to_string(),
                count: 3,
            }],
        };
        let mut lines = Vec::new();
        describe(&result, &mut lines);
        assert_eq!(
            lines,
            vec![
                "FAIL  tests/slow.toml: slow task (5 ms)",
                "      tests/slow.toml:8: step 2: Quality.Done is false, expected true",
                "      note: PROGRAM Quality (task \"quality\") has not ended a run in this step",
                "      note: task \"quality\" left out 3 start(s)",
            ]
        );
    }
}
