//! The commands that talk to a PLC, against a stub.

mod common;

use std::fs;

use common::{plcctl, Folder, Request, Run, Stub, FAILING};
use serde_json::json;

fn plc(request: &Request) -> (u16, String) {
    let body = match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/status") => json!({
            "name": "Demo", "state": "FAULT", "fault": {"code": 3, "message": "too slow"},
            "cycle": 12, "period_us": 1000
        }),
        ("GET", "/api/variables") => json!([
            {"name": "Enable", "type": "BOOL", "value": true, "retain": false},
            {"name": "Count", "type": "INT", "value": 4, "retain": true},
            {"name": "Level", "type": "REAL", "value": 1.5, "retain": false}
        ]),
        ("GET", "/api/io") => json!({
            "di": [5, 0, 0, 0, 0, 0, 0, 0], "dq": [0, 0, 0, 0, 0, 0, 0, 0],
            "ai": [7, 0, 0, 0, 0, 0, 0, 0], "aq": [0, 0, 0, 0, 0, 0, 0, 0],
            "encoders": [9, 0, 0, 0]
        }),
        ("GET", "/api/events") => json!([
            {"seq": 1, "cycle": 2, "severity": "INFO", "source": "CPU", "message": "up\u{1b}[2J"}
        ]),
        ("GET", "/api/trace") => json!({
            "frozen": true, "trigger_cycle": 8,
            "samples": [{"cycle": 8, "di": [1], "dq": [2], "fault_code": 3, "exec_us": 4}]
        }),
        ("GET", "/api/trace.csv") => return (200, "cycle,di0\n8,1\n".to_string()),
        _ => json!({}),
    };
    (200, body.to_string())
}

fn refusing(request: &Request) -> (u16, String) {
    match request.path.as_str() {
        "/api/io" => (500, "not JSON".to_string()),
        "/api/events" => (200, "not JSON".to_string()),
        _ => (409, json!({"error": "not in this state"}).to_string()),
    }
}

fn call(stub: &Stub, args: &[&str]) -> Run {
    let mut all = args.to_vec();
    all.extend(["--url", &stub.url]);
    plcctl(&all)
}

#[test]
fn reading_commands_show_the_answer() {
    let stub = Stub::start(plc);
    let cases: [(&str, &str); 5] = [
        ("status", "fault     3: too slow"),
        ("vars", "Count                    INT   4  retain"),
        ("io", "inputs on    %IX0.0 %IX0.2"),
        ("events", "CPU: up [2J"),
        ("trace", "1 samples, frozen true, trigger cycle 8"),
    ];
    for (command, part) in cases {
        let run = call(&stub, &[command]);
        assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{command}");
        assert!(run.stdout.contains(part), "{command}: {}", run.stdout);
        let json = call(&stub, &[command, "--json"]).json();
        assert_eq!(json["ok"], true);
        assert!(!json["data"].is_null());
    }
    assert_eq!(stub.seen()[0], "GET /api/status");
}

#[test]
fn trace_as_csv_and_rearm() {
    let stub = Stub::start(plc);
    let run = call(&stub, &["trace", "--csv"]);
    assert_eq!(run.stdout, "cycle,di0\n8,1\n");
    let json = call(&stub, &["trace", "--csv", "--json"]).json();
    assert_eq!(json["data"]["csv"], "cycle,di0\n8,1\n");
    assert_eq!(call(&stub, &["trace", "--rearm"]).code, 0);
    assert_eq!(stub.seen()[2], "POST /api/trace/rearm");
}

#[test]
fn actions_send_the_request_of_the_api() {
    let stub = Stub::start(plc);
    let cases: [(&[&str], &str); 9] = [
        (&["start"], r#"POST /api/command {"command":"start"}"#),
        (&["stop"], r#"POST /api/command {"command":"stop"}"#),
        (&["reset"], r#"POST /api/command {"command":"reset"}"#),
        (
            &["force", "IX0.0", "1"],
            r#"PUT /api/forces/IX0.0 {"value":true}"#,
        ),
        (
            &["force", "%qx1.2", "false"],
            r#"PUT /api/forces/QX1.2 {"value":false}"#,
        ),
        (
            &["force", "QW1", "-100"],
            r#"PUT /api/forces/QW1 {"value":-100}"#,
        ),
        (&["unforce", "%IX0.0"], "DELETE /api/forces/IX0.0"),
        (&["unforce", "ENC0"], "DELETE /api/forces/ENC0"),
        (&["unforce", "--all"], "DELETE /api/forces"),
    ];
    for (index, (args, request)) in cases.into_iter().enumerate() {
        let run = call(&stub, args);
        assert_eq!(run.code, 0, "{args:?}: {}", run.stderr);
        assert_eq!(stub.seen()[index], request);
    }
    assert_eq!(call(&stub, &["stop", "--json"]).json(), json!({"ok": true}));
}

#[test]
fn set_asks_for_the_type_first() {
    let stub = Stub::start(plc);
    for (name, value, body) in [
        (
            "enable",
            "0",
            r#"PUT /api/variables/Enable {"value":false}"#,
        ),
        ("Count", "-5", r#"PUT /api/variables/Count {"value":-5}"#),
        (
            "Level",
            "-2.5",
            r#"PUT /api/variables/Level {"value":-2.5}"#,
        ),
        ("Level", "3", r#"PUT /api/variables/Level {"value":3.0}"#),
    ] {
        let before = stub.seen().len();
        let run = call(&stub, &["set", name, value]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert_eq!(stub.seen()[before..], ["GET /api/variables", body]);
    }
    let json = call(&stub, &["set", "Count", "7", "--json"]).json();
    assert_eq!(
        json["data"],
        json!({"name": "Count", "type": "INT", "value": 7})
    );
}

#[test]
fn set_refuses_a_wrong_value_without_sending_it() {
    let stub = Stub::start(plc);
    for (name, value, part) in [
        ("Enable", "yes", "Enable is BOOL"),
        ("Count", "1.5", "Count is INT"),
        ("Count", "3000000000", "Count is INT"),
        ("Level", "nan", "Level is REAL"),
        ("Level", "inf", "Level is REAL"),
        ("Nope", "1", "no variable \"Nope\""),
    ] {
        let run = call(&stub, &["set", name, value]);
        assert_eq!(run.code, 1, "{name} {value}");
        assert!(run.stderr.contains(part), "{}", run.stderr);
    }
    assert!(stub.seen().iter().all(|r| r == "GET /api/variables"));
}

#[test]
fn a_wrong_force_value_is_wrong_usage() {
    let stub = Stub::start(plc);
    for args in [["force", "IX0.0", "2"], ["force", "QW0", "true"]] {
        let run = call(&stub, &args);
        assert_eq!(run.code, 2, "{args:?}");
        assert!(run.stderr.contains("takes"), "{}", run.stderr);
    }
    assert!(stub.seen().is_empty());
}

#[test]
fn the_error_text_of_the_server_is_shown() {
    let stub = Stub::start(refusing);
    let commands: [&[&str]; 9] = [
        &["status"],
        &["vars"],
        &["set", "a", "1"],
        &["start"],
        &["force", "IX0.0", "1"],
        &["unforce", "--all"],
        &["trace"],
        &["trace", "--csv"],
        &["trace", "--rearm"],
    ];
    for args in commands {
        let run = call(&stub, args);
        assert_eq!((run.code, run.stdout.as_str()), (1, ""), "{args:?}");
        assert!(
            run.stderr.contains("answered 409: not in this state"),
            "{}",
            run.stderr
        );
    }
    let run = call(&stub, &["io"]);
    assert!(
        run.stderr.contains("answered 500: not JSON"),
        "{}",
        run.stderr
    );
    let run = call(&stub, &["events", "--json"]);
    assert_eq!(run.code, 1);
    assert!(run.json()["error"].as_str().unwrap().contains("JSON"));
}

#[test]
fn an_unreachable_plc_names_the_url() {
    // Port 1 has no listener.
    let url = "http://127.0.0.1:1";
    let commands: [&[&str]; 4] = [&["status"], &["set", "a", "1"], &["stop"], &["events"]];
    for args in commands {
        let mut all = args.to_vec();
        all.extend(["--url", url, "--json"]);
        let run = plcctl(&all);
        assert_eq!(run.code, 1);
        let error = run.json()["error"].as_str().unwrap().to_string();
        assert!(error.starts_with(&format!("cannot reach the PLC at {url}: ")));
    }
}

#[test]
fn deploy_sends_the_built_file() {
    let project = Folder::tested();
    let stub = Stub::start(plc);
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("1 passed, 0 failed"));
    assert!(run.stdout.contains("deployed "));
    let built = fs::read(project.path().join("build/program.plcb")).unwrap();
    assert_eq!(stub.last_body(), built);
    assert_eq!(stub.seen().len(), 1);
    assert!(stub.seen()[0].starts_with("PUT /api/program "));

    let json = call(&stub, &["deploy", project.arg(), "--json"]).json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["skipped_tests"], false);
    assert_eq!(json["url"], stub.url.as_str());
    assert_eq!(json["scenarios"][0]["passed"], true);
}

#[test]
fn deploy_stops_when_check_or_tests_fail() {
    let project = Folder::project();
    let stub = Stub::start(plc);
    // No tests.
    assert_eq!(call(&stub, &["deploy", project.arg()]).code, 1);
    project.write("tests/a.toml", FAILING);
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 1);
    assert!(run.stdout.contains("expected true"));
    project.write("main.st", "oops");
    assert_eq!(call(&stub, &["deploy", project.arg()]).code, 1);
    assert_eq!(
        call(&stub, &["deploy", project.arg(), "--skip-tests"]).code,
        1
    );
    assert!(stub.seen().is_empty());
    assert!(!project.path().join("build").exists());
}

#[test]
fn deploy_can_skip_the_tests_and_says_so() {
    let project = Folder::project();
    let stub = Stub::start(plc);
    let run = call(&stub, &["deploy", project.arg(), "--skip-tests", "--json"]);
    assert_eq!(run.code, 0);
    assert!(run.stderr.contains("warning: the tests were skipped"));
    assert_eq!(run.json()["skipped_tests"], true);
    assert_eq!(stub.seen().len(), 1);
}

#[test]
fn deploy_reports_a_refusal() {
    let project = Folder::tested();
    let stub = Stub::start(refusing);
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 1);
    assert!(run.stderr.contains("answered 409: not in this state"));
    assert!(!run.stdout.contains("deployed"));
}
