//! Integration tests for JUnit XML output, statement coverage, and failure traces.

mod common;

use std::fs;
use std::path::Path;

use common::{plcctl, Folder, FAILING};

#[test]
fn passing_run_writes_junit_xml_and_coverage_without_trace() {
    let project = Folder::tested();
    let out = project.path().join("reports").join("junit.xml");
    let out_arg = out.to_str().unwrap();

    let run = plcctl(&["test", project.arg(), "--junit", out_arg, "--json"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{}", run.stdout);
    let json = run.json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["junit"], out_arg);
    assert!(
        json["scenarios"][0].get("trace").is_none(),
        "passing scenario should omit trace: {}",
        json["scenarios"][0]
    );

    let cov = &json["coverage"];
    let covered = cov["covered_lines"].as_u64().unwrap();
    let total = cov["total_lines"].as_u64().unwrap();
    let percent = cov["percent"].as_f64().unwrap();
    assert!(covered > 0, "{cov}");
    assert!(total >= covered, "{cov}");
    assert!(percent > 0.0, "{cov}");
    assert_eq!(cov["files"][0]["file"], "src/main.st");

    let xml = fs::read_to_string(&out).unwrap();
    assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
    assert!(xml.contains("<testsuites tests=\"1\" failures=\"0\" errors=\"0\""));
    assert!(xml.contains("<testsuite name=\"Demo\" tests=\"1\" failures=\"0\" errors=\"0\""));
    assert!(xml.contains(&format!(
        "<property name=\"coverage.lines_covered\" value=\"{covered}\"/>"
    )));
    assert!(xml.contains(&format!(
        "<property name=\"coverage.lines_total\" value=\"{total}\"/>"
    )));
    assert!(xml.contains("<property name=\"coverage.percent\" value=\""));
    assert!(xml.contains(
        "<testcase classname=\"tests/follow.toml\" name=\"follows the input\" time=\"0.001\"/>"
    ));
    assert!(!xml.contains("<failure"));
    assert!(!xml.contains("<system-out>"));
}

#[test]
fn failing_run_writes_junit_xml_with_trace_for_failure_fault_and_load_error() {
    let project = Folder::project();
    let source = "PROGRAM Main
VAR
    Divisor : INT;
    Result : INT;
END_VAR
    IF %IX0.0 THEN
        Divisor := 0;
        Result := 10 / Divisor;
    END_IF;
    %QX0.0 := %IX0.1;
END_PROGRAM
";
    project.write("src/main.st", source);
    project.write("tests/a_fail.toml", FAILING);
    project.write(
        "tests/b_fault.toml",
        "name = \"div by zero\"\n[[step]]\nset = { \"%IX0.0\" = true }\nexpect = { \"%QX0.0\" = false }\n",
    );
    project.write(
        "tests/c_bad.toml",
        "name = \"invalid\"\n[[step]]\nrun_ms = -1\nexpect = { \"%QX0.0\" = false }\n",
    );

    let out = project.path().join("fail.xml");
    let out_arg = out.to_str().unwrap();
    let run = plcctl(&["test", project.arg(), "--junit", out_arg, "--json"]);
    assert_eq!(run.code, 1);

    let json = run.json();
    assert_eq!(json["ok"], false);
    assert_eq!(json["junit"], out_arg);
    assert!(json["coverage"]["percent"].as_f64().unwrap() > 0.0);

    let failed = &json["scenarios"][0];
    assert_eq!(failed["passed"], false);
    let fail_trace = failed["trace"].as_array().unwrap();
    assert_eq!(fail_trace.len(), 5);
    assert_eq!(fail_trace[0]["scan"], 1);
    assert_eq!(fail_trace[4]["scan"], 5);
    assert_eq!(fail_trace[4]["time_ms"], 5.0);
    assert_eq!(fail_trace[4]["di"].as_array().unwrap().len(), 8);
    assert_eq!(fail_trace[4]["dq"].as_array().unwrap().len(), 8);
    assert_eq!(fail_trace[4]["ai"].as_array().unwrap().len(), 8);
    assert_eq!(fail_trace[4]["aq"].as_array().unwrap().len(), 8);

    let faulted = &json["scenarios"][1];
    assert_eq!(faulted["passed"], false);
    assert!(faulted["error"].as_str().unwrap().contains("F0002"));
    let fault_trace = faulted["trace"].as_array().unwrap();
    assert_eq!(fault_trace.len(), 1);
    assert_eq!(fault_trace[0]["di"][0], 1);

    let xml = fs::read_to_string(&out).unwrap();
    assert!(xml.contains("<testsuites tests=\"3\" failures=\"1\" errors=\"2\""));
    assert!(xml.contains(
        "<failure message=\"tests/a_fail.toml:4: step 1: %QX0.0 is false, expected true\">"
    ));
    assert!(xml.contains("<error message=\"the program stopped at 1 ms: F0002:"));
    assert!(xml.contains(
        "<testcase classname=\"tests/c_bad.toml\" name=\"tests/c_bad.toml\" time=\"0.000\">"
    ));
    assert!(xml.contains("<error message=\"not run\">"));
    assert!(xml.contains("<system-out>"));
    assert!(xml.contains("scan=5 time_ms=5.000"));
    assert!(xml.contains("DI=[01,00,00,00,00,00,00,00]"));
}

#[test]
fn partial_branch_coverage_becomes_full_when_both_branches_run() {
    let project = Folder::project();
    let source = "PROGRAM Main
VAR
    Out : INT;
END_VAR
    IF %IX0.0 THEN
        Out := 1;
    ELSE
        Out := 2;
    END_IF;
    %QW64 := INT_TO_WORD(Out);
END_PROGRAM
";
    project.write("src/main.st", source);
    project.write(
        "tests/a_true.toml",
        "name = \"true branch\"\n[[step]]\nset = { \"%IX0.0\" = true }\nexpect = { \"%QW64\" = 1 }\n",
    );

    let run = plcctl(&["test", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let cov = &run.json()["coverage"];
    let covered = cov["covered_lines"].as_u64().unwrap();
    let total = cov["total_lines"].as_u64().unwrap();
    assert!(covered < total, "expected partial coverage: {cov}");
    assert!(cov["percent"].as_f64().unwrap() < 100.0, "{cov}");
    let uncovered: Vec<u64> = cov["files"][0]["uncovered"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    assert_eq!(uncovered, vec![8], "{cov}");

    project.write(
        "tests/b_false.toml",
        "name = \"false branch\"\n[[step]]\nset = { \"%IX0.0\" = false }\nexpect = { \"%QW64\" = 2 }\n",
    );
    let run = plcctl(&["test", project.arg(), "--json"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let cov = &run.json()["coverage"];
    assert_eq!(cov["covered_lines"], cov["total_lines"], "{cov}");
    assert_eq!(cov["percent"], 100.0, "{cov}");
    assert_eq!(cov["files"][0]["uncovered"], serde_json::json!([]));
}

#[test]
fn failure_trace_keeps_at_most_32_last_scans() {
    let project = Folder::project();
    project.write(
        "tests/long_fail.toml",
        "name = \"fifty scans\"\n[[step]]\nrun_ms = 50\nexpect = { \"%QX0.0\" = true }\n",
    );
    let run = plcctl(&["test", project.arg(), "--json"]);
    assert_eq!(run.code, 1);
    let trace = run.json()["scenarios"][0]["trace"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(trace.len(), 32);
    assert_eq!(trace[0]["scan"], 19);
    assert_eq!(trace[31]["scan"], 50);
}

#[test]
fn junit_write_error_fails_cleanly() {
    let project = Folder::tested();
    project.write("not_a_dir", "file");
    let bad_path = project.path().join("not_a_dir").join("report.xml");
    let run = plcctl(&[
        "test",
        project.arg(),
        "--junit",
        bad_path.to_str().unwrap(),
        "--json",
    ]);
    assert_eq!(run.code, 1);
    let json = run.json();
    assert_eq!(json["ok"], false);
    assert!(json["error"].as_str().unwrap().contains("cannot write"));
}

#[test]
fn examples_produce_valid_junit_xml_and_coverage() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let scratch = Folder::empty();
    let mut tested = 0;
    for entry in fs::read_dir(examples).unwrap() {
        let dir = entry.unwrap().path();
        if !dir.join("machine.toml").is_file() {
            continue;
        }
        let name = dir.file_name().unwrap().to_str().unwrap();
        let report = scratch.path().join(format!("{name}.xml"));
        let report_arg = report.to_str().unwrap();
        let run = plcctl(&[
            "test",
            dir.to_str().unwrap(),
            "--junit",
            report_arg,
            "--json",
        ]);
        assert_eq!(
            run.code,
            0,
            "{}\n{}{}",
            dir.display(),
            run.stdout,
            run.stderr
        );
        let json = run.json();
        assert_eq!(json["ok"], true, "{}", dir.display());
        assert!(
            json["coverage"]["percent"].as_f64().unwrap() > 0.0,
            "{}",
            dir.display()
        );

        let xml = fs::read_to_string(&report).unwrap();
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"));
        assert!(xml.contains("failures=\"0\" errors=\"0\""));
        assert!(xml.contains("coverage.percent"));
        tested += 1;
    }
    assert!(tested >= 2);
}
