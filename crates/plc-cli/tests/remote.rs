//! The commands that talk to a PLC, against a stub.

mod common;

use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};

use common::{plcctl, Folder, Request, Run, Stub, FAILING};
use serde_json::json;

fn status(name: &str, period_us: u64, crc: u32) -> (u16, String) {
    let body = json!({
        "name": name, "state": "FAULT", "fault": {"code": 3, "message": "too slow"},
        "cycle": 12, "period_us": period_us, "program": {"crc": crc}
    });
    (200, body.to_string())
}

/// The checksum of a program file: its last four bytes.
fn crc_of(file: &[u8]) -> u32 {
    u32::from_le_bytes(*file.last_chunk::<4>().unwrap())
}

/// A PLC that runs the program it was sent last.
fn plc() -> impl Fn(&Request) -> (u16, String) + Send + 'static {
    let crc = AtomicU32::new(1);
    move |request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/status") => return status("Demo", 1000, crc.load(Ordering::Relaxed)),
            ("PUT", "/api/program") => crc.store(crc_of(&request.body), Ordering::Relaxed),
            _ => {}
        }
        answer(request)
    }
}

fn answer(request: &Request) -> (u16, String) {
    let body = match (request.method.as_str(), request.path.as_str()) {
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
    let stub = Stub::start(plc());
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
    let stub = Stub::start(plc());
    let run = call(&stub, &["trace", "--csv"]);
    assert_eq!(run.stdout, "cycle,di0\n8,1\n");
    let json = call(&stub, &["trace", "--csv", "--json"]).json();
    assert_eq!(json["data"]["csv"], "cycle,di0\n8,1\n");
    assert_eq!(call(&stub, &["trace", "--rearm"]).code, 0);
    assert_eq!(
        stub.seen()[2..],
        ["GET /api/status", "POST /api/trace/rearm"]
    );
}

#[test]
fn actions_send_the_request_of_the_api() {
    let stub = Stub::start(plc());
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
        assert_eq!(stub.seen()[2 * index..], ["GET /api/status", request]);
    }
    assert_eq!(call(&stub, &["stop", "--json"]).json(), json!({"ok": true}));
}

#[test]
fn set_asks_for_the_type_first() {
    let stub = Stub::start(plc());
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
        assert_eq!(
            stub.seen()[before..],
            ["GET /api/status", "GET /api/variables", body]
        );
    }
    let json = call(&stub, &["set", "Count", "7", "--json"]).json();
    assert_eq!(
        json["data"],
        json!({"name": "Count", "type": "INT", "value": 7})
    );
}

#[test]
fn set_refuses_a_wrong_value_without_sending_it() {
    let stub = Stub::start(plc());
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
    assert!(stub.seen().iter().all(|r| r.starts_with("GET ")));
}

#[test]
fn a_wrong_force_value_is_wrong_usage() {
    let stub = Stub::start(plc());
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
    let stub = Stub::start(plc());
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stdout.contains("1 passed, 0 failed"));
    assert!(run.stdout.contains("deployed "));
    let built = fs::read(project.path().join("build/program.plcb")).unwrap();
    assert_eq!(stub.program(), built);
    let seen = stub.seen();
    assert_eq!(seen.len(), 3, "{seen:?}");
    assert_eq!(
        (&*seen[0], &*seen[2]),
        ("GET /api/status", "GET /api/status")
    );
    assert!(seen[1].starts_with("PUT /api/program "));

    let json = call(&stub, &["deploy", project.arg(), "--json"]).json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["skipped_tests"], false);
    assert_eq!(json["url"], stub.url.as_str());
    assert_eq!(json["scenarios"][0]["passed"], true);
}

#[test]
fn deploy_stops_when_check_or_tests_fail() {
    let project = Folder::project();
    let stub = Stub::start(plc());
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
    let stub = Stub::start(plc());
    let run = call(&stub, &["deploy", project.arg(), "--skip-tests", "--json"]);
    assert_eq!(run.code, 0);
    assert!(run.stderr.contains("warning: the tests were skipped"));
    assert_eq!(run.json()["skipped_tests"], true);
    assert_eq!(stub.seen().len(), 3);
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

/// Every command that changes something.
const CHANGES: [&[&str]; 8] = [
    &["start"],
    &["stop"],
    &["reset"],
    &["set", "Count", "1"],
    &["force", "IX0.0", "1"],
    &["unforce", "IX0.0"],
    &["unforce", "--all"],
    &["trace", "--rearm"],
];

#[test]
fn a_server_that_is_not_a_plc_gets_no_change() {
    let project = Folder::tested();
    for answer in [
        "{}",
        "[]",
        "<html>hello</html>",
        r#"{"name": "Demo", "state": "RUN"}"#,
        r#"{"name": "Demo", "state": "up", "program": {"crc": 1}}"#,
        r#"{"name": 1, "state": "RUN", "program": {"crc": 1}}"#,
    ] {
        let stub = Stub::start(move |_: &Request| (200, answer.to_string()));
        let deploy = ["deploy", project.arg()];
        for args in CHANGES.into_iter().chain([&deploy[..]]) {
            let run = call(&stub, args);
            assert_eq!(run.code, 1, "{args:?} {answer}");
            assert!(run.stderr.contains("this is not a PLC"), "{}", run.stderr);
        }
        assert!(stub.seen().iter().all(|r| r == "GET /api/status"));
    }
}

#[test]
fn a_change_the_plc_refuses_is_reported() {
    let good = plc();
    let stub = Stub::start(move |request: &Request| match request.method.as_str() {
        "GET" => good(request),
        _ => (409, json!({"error": "not in this state"}).to_string()),
    });
    for args in CHANGES {
        let run = call(&stub, args);
        assert_eq!(run.code, 1, "{args:?}");
        assert!(run.stderr.contains("answered 409"), "{}", run.stderr);
    }
}

#[test]
fn deploy_fails_when_the_plc_does_not_run_the_program() {
    let project = Folder::tested();
    let stub = Stub::start(|request: &Request| match request.method.as_str() {
        "GET" => status("Demo", 1000, 1),
        _ => (200, "{}".to_string()),
    });
    let run = call(&stub, &["deploy", project.arg(), "--json"]);
    assert_eq!(run.code, 1);
    let error = run.json()["error"].as_str().unwrap().to_string();
    assert!(error.contains("does not run the new program"), "{error}");
    assert!(stub.seen().len() > 3, "the status is read again");
}

#[test]
fn deploy_refuses_another_machine() {
    let project = Folder::tested();
    for (name, period_us, shown) in [
        ("Press", 1000, ["\"Press\"", "\"Demo\""]),
        ("Demo", 2000, ["2000", "1000"]),
    ] {
        let crc = AtomicU32::new(1);
        let stub = Stub::start(move |request: &Request| match request.method.as_str() {
            "GET" => status(name, period_us, crc.load(Ordering::Relaxed)),
            _ => {
                crc.store(crc_of(&request.body), Ordering::Relaxed);
                (200, "{}".to_string())
            }
        });
        let run = call(&stub, &["deploy", project.arg()]);
        assert_eq!(run.code, 1, "{name} {period_us}");
        for part in shown.into_iter().chain(["--other-machine"]) {
            assert!(run.stderr.contains(part), "{part}: {}", run.stderr);
        }
        assert_eq!(stub.seen(), ["GET /api/status"]);

        let run = call(&stub, &["deploy", project.arg(), "--other-machine"]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert!(run.stdout.contains("deployed "));
    }
}
