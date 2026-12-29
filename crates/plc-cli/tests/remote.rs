//! The commands that talk to a PLC, against a stub.

mod common;

use std::fs;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use common::{plcctl, Folder, Request, Run, Stub, FAILING};
use serde_json::{json, Value};

/// Of a PLC in RUN. A second goes by between two looks at it.
fn status(name: &str, period_us: u64, crc: u32) -> (u16, String) {
    static CYCLE: AtomicU32 = AtomicU32::new(0);
    let cycle = CYCLE.fetch_add(1000, Ordering::Relaxed);
    let body = json!({
        "name": name, "state": "RUN", "fault": null, "outputs_off": false,
        "cycle": cycle, "period_us": period_us, "program": {"crc": crc}
    });
    (200, body.to_string())
}

/// The same in another state.
fn status_in(state: &str, crc: u32) -> (u16, String) {
    let fault = match state {
        "FAULT" => json!({"code": 1, "message": "F0002: division by zero"}),
        _ => Value::Null,
    };
    let body = json!({
        "name": "Demo", "state": state, "fault": fault, "outputs_off": state != "RUN",
        "cycle": 12, "period_us": 1000, "program": {"crc": crc}
    });
    (200, body.to_string())
}

/// A PLC with a new state after the first change. It also gets the program then.
fn plc_that_goes(
    from: &'static str,
    to: &'static str,
) -> impl Fn(&Request) -> (u16, String) + Send {
    let crc = AtomicU32::new(0);
    move |request| {
        let is_plan = request.path == "/api/program/plan";
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/status") => {
                let crc = crc.load(Ordering::Relaxed);
                let state = if crc == 0 { from } else { to };
                return match state {
                    "RUN" => status("Demo", 1000, crc),
                    _ => status_in(state, crc),
                };
            }
            ("PUT", "/api/program") => crc.store(crc_of(&request.body), Ordering::Relaxed),
            ("PUT" | "POST", _) if !is_plan => crc.store(1, Ordering::Relaxed),
            _ => {}
        }
        answer(request)
    }
}

/// The checksum of a program file: its last four bytes.
fn crc_of(file: &[u8]) -> u32 {
    u32::from_le_bytes(*file.last_chunk::<4>().unwrap())
}

/// A PLC that runs the program it was sent last.
fn plc() -> impl Fn(&Request) -> (u16, String) + Send + 'static {
    let crc = AtomicU32::new(1);
    let written = Mutex::new(Value::Null);
    move |request| {
        let is_alarm = request.path.ends_with(".Active");
        let is_variable = request.path.starts_with("/api/variables/") && !is_alarm;
        match (request.method.as_str(), request.path.as_str()) {
            ("PUT", _) if is_variable => {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                *written.lock().unwrap() = body["value"].clone();
            }
            ("GET", path) if is_variable => {
                let written = written.lock().unwrap();
                let (status, answer) = variable(path);
                return (status, answer.replace("null", &written.to_string()));
            }
            ("GET", "/api/status") => return status("Demo", 1000, crc.load(Ordering::Relaxed)),
            ("PUT", "/api/program") => crc.store(crc_of(&request.body), Ordering::Relaxed),
            _ => {}
        }
        answer(request)
    }
}

fn answer(request: &Request) -> (u16, String) {
    let body = match (request.method.as_str(), request.path.as_str()) {
        ("GET", "/api/variables?limit=10000&prefix=") => json!({ "total": 5, "variables": [
            {"name": "Main.Enable", "type": "BOOL", "value": true, "retain": false},
            {"name": "Main.Count", "type": "INT", "value": 4, "retain": true},
        ] }),
        ("GET", "/api/variables?limit=10000&prefix=Main.a%5B1%5D") => {
            json!({ "total": 0, "variables": [] })
        }
        ("GET", "/api/variables/Main.w.Active") => json!({ "value": true }),
        ("GET", path) if path.starts_with("/api/variables/") => return variable(path),
        ("PUT", "/api/program") | ("POST", "/api/program/plan") => json!({
            "crc": crc_of(&request.body), "kept": 7, "new": ["Main.x"], "lost": ["Main.y"],
            "retyped": [{"name": "Main.z", "old": "INT", "new": "DINT"}], "left_out": 2
        }),
        ("GET", "/api/io") => json!({
            "di": [5, 0, 0, 0, 0, 0, 0, 0], "dq": [0, 0, 0, 0, 0, 0, 0, 0],
            "ai": [7, 0, 0, 0, 0, 0, 0, 0], "aq": [0, 0, 0, 0, 0, 0, 0, 0],
            "encoders": [9, 0, 0, 0]
        }),
        ("GET", "/api/events") => json!([
            {"seq": 1, "cycle": 2, "severity": "INFO", "source": "CPU", "message": "up\u{1b}[2J"}
        ]),
        ("GET", "/api/alarms?limit=10000") => json!({ "total": 3, "alarms": [
            alarm("Main.v[2].t", true, true, 1_798_478_000_000u64),
            alarm("Main.w", false, true, 1_798_470_000_000u64),
        ] }),
        ("GET", "/api/alarms?all=true&limit=10000") => json!({ "total": 1, "alarms": [
            { "name": "Main.n", "active": false, "waiting": false, "class": "Info", "text": "n",
              "came_ms": null, "came_cycle": null, "gone_ms": null }
        ] }),
        ("GET", "/api/alarms/history?limit=1000") => json!([
            {"seq": 9, "name": null, "change": "missing", "class": null, "text": "7 changes",
             "cycle": 5, "unix_ms": 1_798_478_000_000u64},
            {"seq": 8, "name": "Main.w", "change": "came", "class": "Error", "text": "wrong",
             "cycle": 4, "unix_ms": 1_798_477_999_000u64},
        ]),
        ("POST", "/api/alarms/Main.v%5B2%5D.t/ack") => json!({ "count": 1, "acknowledged": [
            { "name": "Main.v[2].t", "class": "Error", "text": "wrong", "active": true }
        ] }),
        ("POST", "/api/alarms/Main.w/ack") => json!({ "count": 0, "acknowledged": [] }),
        ("POST", "/api/alarms/ack") => json!({ "count": 3, "acknowledged": [
            { "name": "Main.v[2].t", "class": "Error", "text": "wrong", "active": false }
        ] }),
        ("GET", "/api/forces") => json!([{"address": "IX0.0", "value": true}]),
        ("GET", "/api/trace") => json!({
            "frozen": true, "trigger_cycle": 8,
            "samples": [{"cycle": 8, "di": [1], "dq": [2], "fault_code": 3, "exec_us": 4}]
        }),
        ("GET", "/api/trace.csv") => return (200, "cycle,di0\n8,1\n".to_string()),
        _ => json!({}),
    };
    (200, body.to_string())
}

fn alarm(name: &str, active: bool, waiting: bool, came_ms: u64) -> Value {
    json!({ "name": name, "active": active, "waiting": waiting, "class": "Error",
            "text": "wrong\u{1b}[2J", "came_ms": came_ms, "came_cycle": 5, "gone_ms": null })
}

fn variable(path: &str) -> (u16, String) {
    let types = [
        ("Main.Enable", "BOOL"),
        ("Main.Count", "INT"),
        ("Main.Level", "REAL"),
        ("Main.Big", "ULINT"),
        ("Main.Flags", "WORD"),
        ("Main.Pause", "TIME"),
        ("Main.Name", "STRING[3]"),
        ("Main.Step", "Step"),
        ("Main.List[1,2]", "INT"),
    ];
    let name = path.rsplit('/').next().unwrap();
    let name = name
        .replace("%5B", "[")
        .replace("%2C", ",")
        .replace("%5D", "]");
    let is_it = |(known, _): &&(&str, &str)| known.eq_ignore_ascii_case(&name);
    match types.iter().find(is_it) {
        Some((name, ty)) => (
            200,
            json!({"name": name, "type": ty, "value": null}).to_string(),
        ),
        None => (
            404,
            json!({"error": format!("no variable {name}")}).to_string(),
        ),
    }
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
        ("status", "state     RUN"),
        ("vars", "Main.Count   INT   4  retain"),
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
fn a_part_of_the_variables() {
    let stub = Stub::start(plc());
    let run = call(&stub, &["vars"]);
    assert!(run.stdout.contains("... 2 of 5."), "{}", run.stdout);
    let run = call(&stub, &["vars", "Main.a[1]"]);
    assert_eq!((run.code, run.stdout.as_str()), (0, "no variables\n"));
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
    let cases: [(&[&str], &str); 6] = [
        (
            &["force", "IX0.0", "1"],
            r#"PUT /api/forces/IX0.0 {"value":true}"#,
        ),
        (
            &["force", "%qx1.2", "false"],
            r#"PUT /api/forces/QX1.2 {"value":false}"#,
        ),
        (
            &["force", "QW66", "-100"],
            r#"PUT /api/forces/QW66 {"value":-100}"#,
        ),
        (&["unforce", "%IX0.0"], "DELETE /api/forces/IX0.0"),
        (&["unforce", "ID80"], "DELETE /api/forces/ID80"),
        (&["unforce", "--all"], "DELETE /api/forces"),
    ];
    for (index, (args, request)) in cases.into_iter().enumerate() {
        let run = call(&stub, args);
        assert_eq!((run.code, run.stderr.as_str()), (0, ""), "{args:?}");
        let mut expected = vec!["GET /api/status", request];
        match args[0] {
            "force" => expected.push("GET /api/status"),
            _ => expected.insert(1, "GET /api/forces"),
        }
        assert_eq!(stub.seen()[3 * index..], expected);
    }
}

#[test]
fn a_command_waits_for_what_becomes_of_it() {
    for (command, from, to, code, text) in [
        ("start", "STOP", "RUN", 0, "ok: start, the PLC is in RUN\n"),
        (
            "start",
            "STOP",
            "FAULT",
            1,
            "went to FAULT: F0002: division",
        ),
        (
            "start",
            "STOP",
            "STOP",
            1,
            "after the start the PLC is in STOP",
        ),
        (
            "reset",
            "FAULT",
            "STOP",
            0,
            "ok: reset, the PLC is in STOP\n",
        ),
        ("reset", "FAULT", "RUN", 0, "ok: reset, the PLC is in RUN\n"),
        (
            "reset",
            "FAULT",
            "FAULT",
            1,
            "after the reset the PLC went to FAULT",
        ),
        ("stop", "RUN", "STOP", 0, "ok: stop, the PLC is in STOP\n"),
        (
            "stop",
            "FAULT",
            "FAULT",
            0,
            "ok: stop, the PLC is in FAULT\n",
        ),
    ] {
        let stub = Stub::start(plc_that_goes(from, to));
        let run = call(&stub, &[command]);
        let shown = run.stdout + &run.stderr;
        assert_eq!(run.code, code, "{command} {to}: {shown}");
        assert!(shown.contains(text), "{command} {to}: {shown}");
        let body = format!(r#"POST /api/command {{"command":"{command}"}}"#);
        assert_eq!(stub.seen()[..2], ["GET /api/status", body.as_str()]);

        let stub = Stub::start(plc_that_goes(from, to));
        let json = call(&stub, &[command, "--json"]).json();
        assert_eq!(json["ok"], code == 0);
        assert_eq!(json["state"], to);
        assert_eq!(json["fault"].is_null(), to != "FAULT");
    }
}

#[test]
fn a_reset_waits_until_the_bus_has_started() {
    let looks = AtomicU32::new(0);
    let stub = Stub::start(move |request: &Request| match request.method.as_str() {
        "GET" => match looks.fetch_add(1, Ordering::Relaxed) {
            0 => status_in("FAULT", 1),
            1..=3 => status_in("STARTING", 1),
            _ => status_in("FAULT", 1),
        },
        _ => answer(request),
    });
    let run = call(&stub, &["reset"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(run.stderr.contains("went to FAULT"), "{}", run.stderr);
}

#[test]
fn a_program_that_does_not_run_or_stops_later_is_no_success() {
    // RUN, but the cycle counter stands still.
    let stub = Stub::start(|request: &Request| match request.method.as_str() {
        "GET" => status_in("RUN", 1),
        _ => answer(request),
    });
    let run = call(&stub, &["start"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(run.stderr.contains("no scan has ended"), "{}", run.stderr);

    // The program stops in its tenth scan.
    let looks = AtomicU32::new(0);
    let stub = Stub::start(move |request: &Request| {
        let look = match request.method.as_str() {
            "GET" => looks.fetch_add(1, Ordering::Relaxed),
            _ => return answer(request),
        };
        let (status, answer) = match look {
            0 => status_in("STOP", 1),
            1..=9 => status_in("RUN", 1),
            _ => status_in("FAULT", 1),
        };
        (
            status,
            answer.replace("\"cycle\":12", &format!("\"cycle\":{look}")),
        )
    });
    let run = call(&stub, &["start"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    assert!(run.stderr.contains("went to FAULT"), "{}", run.stderr);
}

#[test]
fn a_stop_without_a_confirmation_is_no_success() {
    let good = plc_that_goes("RUN", "STOP");
    let stub = Stub::start(move |request: &Request| {
        let (status, answer) = good(request);
        let answer = answer.replace("\"outputs_off\":true", "\"outputs_off\":false");
        (status, answer)
    });
    let run = call(&stub, &["stop"]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let text = "the PLC is in STOP, but the device has not confirmed that its outputs are off";
    assert!(run.stderr.contains(text), "{}", run.stderr);
}

#[test]
fn a_force_without_effect_is_a_warning() {
    let stub = Stub::start(|request: &Request| match request.path.as_str() {
        "/api/status" => status_in("STOP", 1),
        _ => answer(request),
    });
    let run = call(&stub, &["force", "QX0.0", "1"]);
    assert_eq!(run.code, 0);
    let text = "warning: the PLC is in STOP, so %QX0.0 stays off until it is in RUN\n";
    assert_eq!(run.stderr, text);
    // An input counts in every state.
    assert_eq!(call(&stub, &["force", "IX0.0", "1"]).stderr, "");
    let json = call(&stub, &["force", "IX0.0", "1", "--json"]).json();
    assert_eq!(json, json!({"ok": true, "state": "STOP"}));

    let run = call(&stub, &["unforce", "IX0.0"]);
    assert_eq!(run.stdout, "force on %IX0.0 removed\n");
    let run = call(&stub, &["unforce", "QX0.0"]);
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (0, "%QX0.0 was not forced\n")
    );
    let run = call(&stub, &["unforce", "--all"]);
    assert_eq!(run.stdout, "all forces removed: 1\n");
}

#[test]
fn set_asks_for_the_type_first() {
    let stub = Stub::start(plc());
    for (name, value, sent) in [
        ("main.enable", "0", "false"),
        ("Main.Count", "-5", "-5"),
        ("Main.Level", "-2.5", "-2.5"),
        ("Main.Level", "3", "3.0"),
        ("Main.Flags", "65535", "65535"),
        (
            "Main.Big",
            "18446744073709551615",
            r#""18446744073709551615""#,
        ),
        ("Main.Pause", "t#90s", r#""T#1m30s""#),
        ("Main.Name", "12é", r#""12é""#),
        // The PLC knows the names.
        ("Main.Step", "Busy", r#""Busy""#),
        ("Main.List[1,2]", "7", "7"),
    ] {
        let before = stub.seen().len();
        let run = call(&stub, &["set", name, value]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        let path = name
            .replace('[', "%5B")
            .replace(',', "%2C")
            .replace(']', "%5D");
        assert_eq!(
            stub.seen()[before..],
            [
                "GET /api/status".to_string(),
                format!("GET /api/variables/{path}"),
                format!(r#"PUT /api/variables/{path} {{"value":{sent}}}"#),
                format!("GET /api/variables/{path}"),
            ]
        );
        assert_eq!(run.stderr, "", "{name}");
    }
    let run = call(&stub, &["set", "Main.Pause", "T#90s"]);
    assert_eq!(run.stdout, "Main.Pause = T#1m30s\n");
    let json = call(&stub, &["set", "main.count", "7", "--json"]).json();
    assert_eq!(
        json["data"],
        json!({"name": "Main.Count", "type": "INT", "value": 7, "sent": 7})
    );
}

#[test]
fn set_shows_the_value_that_the_plc_has_afterwards() {
    // The program counts on, and the PLC gives the names of an enumeration as declared.
    let stub = Stub::start(|request: &Request| {
        let (status, answer) = plc()(request);
        let now = if request.path.ends_with("Step") {
            "\"Busy\""
        } else {
            "8"
        };
        (status, answer.replace("null}", &format!("{now}}}")))
    });
    let run = call(&stub, &["set", "Main.Count", "7"]);
    assert_eq!((run.code, run.stdout.as_str()), (0, "Main.Count = 8\n"));
    let text = "warning: the PLC took 7, but the program has written Main.Count since\n";
    assert_eq!(run.stderr, text);
    let json = call(&stub, &["set", "Main.Count", "7", "--json"]).json();
    assert_eq!(json["data"]["value"], 8);
    assert_eq!(json["data"]["sent"], 7);
    let run = call(&stub, &["set", "Main.Step", "busy"]);
    assert_eq!(
        (run.stdout.as_str(), run.stderr.as_str()),
        ("Main.Step = Busy\n", "")
    );
}

#[test]
fn set_refuses_a_wrong_value_without_sending_it() {
    let stub = Stub::start(plc());
    for (name, value, part) in [
        ("Main.Enable", "yes", "Main.Enable is BOOL"),
        ("Main.Count", "1.5", "Main.Count is INT"),
        ("Main.Count", "40000", "Main.Count is INT"),
        ("Main.Level", "nan", "Main.Level is REAL"),
        ("Main.Level", "inf", "Main.Level is REAL"),
        ("Main.Pause", "5", "Main.Pause is TIME"),
        ("Main.Name", "1234", "Main.Name is STRING[3]"),
        ("Main.Nope", "1", "no variable Main.Nope"),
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
    for args in [["force", "IX0.0", "2"], ["force", "QW64", "true"]] {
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
    let report = "7 values
  new      Main.x
  lost     Main.y
  changed  Main.z: INT is now DINT, starts again
  and 2 more
";
    for part in [
        "1 passed, 0 failed\n",
        &format!("this change keeps {report}"),
        "\nthe PLC has done exactly this\nthe PLC is in RUN\ndeployed ",
    ] {
        assert!(run.stdout.contains(part), "{part}: {}", run.stdout);
    }
    let built = fs::read(project.path().join("build/program.plcb")).unwrap();
    assert_eq!(stub.program(), built);
    let seen = stub.seen();
    let starts = [
        "GET /api/status",
        "POST /api/program/plan ",
        "PUT /api/program ",
        "GET /api/status",
        "GET /api/status",
        "GET /api/status",
    ];
    assert_eq!(seen.len(), starts.len());
    for (seen, start) in seen.iter().zip(starts) {
        assert!(seen.starts_with(start), "{seen}");
    }

    let json = call(&stub, &["deploy", project.arg(), "--json"]).json();
    assert_eq!(json["ok"], true);
    assert_eq!(json["skipped_tests"], false);
    assert_eq!(json["url"], stub.url.as_str());
    assert_eq!(json["change"]["retyped"][0]["name"], "Main.z");
    assert_eq!(json["scenarios"][0]["passed"], true);
    assert_eq!(json["state"], "RUN");
    assert_eq!(json["fault"], Value::Null);
}

#[test]
fn deploy_fails_when_the_new_program_stops() {
    let project = Folder::tested();
    let stub = Stub::start(plc_that_goes("RUN", "FAULT"));
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    for part in [
        "went to FAULT: F0002: division by zero",
        "A value that the PLC kept may be the reason (7 kept)",
        "`plcctl set NAME VALUE`",
    ] {
        assert!(run.stderr.contains(part), "{part}: {}", run.stderr);
    }
    assert!(!run.stdout.contains("deployed "), "{}", run.stdout);
    // The PLC has it, so the file has it too.
    let built = fs::read(project.path().join("build/program.plcb")).unwrap();
    assert_eq!(stub.program(), built);

    let stub = Stub::start(plc_that_goes("RUN", "FAULT"));
    let json = call(&stub, &["deploy", project.arg(), "--json"]).json();
    assert_eq!(json["ok"], false);
    assert_eq!(json["state"], "FAULT");
    assert_eq!(json["fault"]["code"], 1);
    assert_eq!(json["change"]["kept"], 7);
}

/// Otherwise each of two deploys at the same time says that it worked.
#[test]
fn deploy_fails_when_another_program_came_in_between() {
    let project = Folder::tested();
    let (sent, looks) = (AtomicU32::new(1), AtomicU32::new(0));
    let stub = Stub::start(move |request: &Request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("PUT", "/api/program") => sent.store(crc_of(&request.body), Ordering::Relaxed),
            ("GET", "/api/status") => {
                let crc = sent.load(Ordering::Relaxed);
                // The first two looks after the change find the new program.
                let is_later = crc != 1 && looks.fetch_add(1, Ordering::Relaxed) > 1;
                return status("Demo", 1000, if is_later { 7 } else { crc });
            }
            _ => {}
        }
        answer(request)
    });
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 1, "{}", run.stdout);
    let text = "another program came in between: the PLC has 7, not ";
    assert!(run.stderr.contains(text), "{}", run.stderr);
}

#[test]
fn deploy_says_when_the_program_does_not_run_yet() {
    let project = Folder::tested();
    for (state, text) in [
        (
            "STOP",
            "in STOP, the new program runs after `plcctl start`\n",
        ),
        ("STARTING", "in STARTING, no program runs yet\n"),
        ("FAULT", "in FAULT, as before: F0002: division by zero\n"),
    ] {
        let stub = Stub::start(plc_that_goes(state, state));
        let run = call(&stub, &["deploy", project.arg()]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert!(run.stdout.contains(text), "{}", run.stdout);
    }
}

#[test]
fn deploy_waits_after_a_503() {
    let project = Folder::tested();
    let busy = |request: &Request| match (request.method.as_str(), request.path.as_str()) {
        ("PUT", "/api/program") => {
            let text = "the scan did not answer in time. The change may still happen later";
            Some((503, json!({ "error": text }).to_string()))
        }
        _ => None,
    };
    let good = plc();
    let stub = Stub::start(move |request: &Request| {
        let done = good(request);
        busy(request).unwrap_or(done)
    });
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    assert!(run.stderr.contains("warning: ") && run.stderr.contains("answered 503"));
    let text = "the PLC has the new program, but did not say what it kept\nthe PLC is in RUN\n";
    assert!(run.stdout.contains(text), "{}", run.stdout);
    assert!(project.path().join("build/program.plcb").exists());

    // It never comes.
    let project = Folder::tested();
    let stub = Stub::start(move |request: &Request| match request.path.as_str() {
        "/api/status" => status("Demo", 1000, 1),
        _ => busy(request).unwrap_or_else(|| answer(request)),
    });
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 1);
    for part in [
        "answered 503",
        "does not have the new program",
        "deploy again",
    ] {
        assert!(run.stderr.contains(part), "{part}: {}", run.stderr);
    }
    assert!(!project.path().join("build").exists());
}

#[test]
fn a_refused_program_is_not_written() {
    let project = Folder::tested();
    project.write("build/program.plcb", "the one that runs");
    let refuses = |path: &'static str| {
        let good = plc();
        move |request: &Request| match request.path == path && request.method != "GET" {
            true => (409, json!({"error": "too much has changed"}).to_string()),
            false => good(request),
        }
    };
    for path in ["/api/program/plan", "/api/program"] {
        let stub = Stub::start(refuses(path));
        let run = call(&stub, &["deploy", project.arg()]);
        assert_eq!(run.code, 1, "{path}");
        assert!(
            run.stderr.contains("too much has changed"),
            "{}",
            run.stderr
        );
        let file = fs::read(project.path().join("build/program.plcb")).unwrap();
        assert_eq!(file, b"the one that runs", "{path}");
    }
}

#[test]
fn deploy_says_when_the_file_can_not_be_written() {
    let project = Folder::tested();
    project.write("build", "a file, so it can't be a folder");
    let stub = Stub::start(plc());
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 1);
    let text = "a restart loads the one before";
    assert!(run.stderr.contains(text), "{}", run.stderr);
    assert!(run.stdout.contains("the PLC is in RUN"), "{}", run.stdout);
}

#[test]
fn deploy_shows_it_when_the_change_was_another_one_than_the_plan() {
    let project = Folder::tested();
    let good = plc();
    let stub = Stub::start(move |request: &Request| {
        let (status, answer) = good(request);
        match request.method.as_str() {
            "PUT" => (status, answer.replace("\"kept\":7", "\"kept\":1")),
            _ => (status, answer),
        }
    });
    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    for part in ["this change keeps 7 values\n", "the PLC has kept 1 value\n"] {
        assert!(run.stdout.contains(part), "{part}: {}", run.stdout);
    }
}

#[test]
fn a_plan_changes_nothing() {
    let project = Folder::project();
    let stub = Stub::start(plc());
    let run = call(&stub, &["deploy", project.arg(), "--plan"]);
    assert_eq!(run.code, 0, "{}", run.stderr);
    let text = "this change would keep 7 values\n  new      Main.x\n";
    assert!(run.stdout.starts_with(text), "{}", run.stdout);
    let seen = stub.seen();
    assert_eq!(seen.len(), 2);
    assert!(seen[1].starts_with("POST /api/program/plan "));
    assert!(!project.path().join("build").exists());
    let json = call(&stub, &["deploy", project.arg(), "--plan", "--json"]).json();
    assert_eq!(json["change"]["kept"], 7);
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
    project.write("src/main.st", "oops");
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
    assert_eq!(stub.seen().len(), 6);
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
const CHANGES: [&[&str]; 10] = [
    &["start"],
    &["stop"],
    &["reset"],
    &["set", "Main.Count", "1"],
    &["force", "IX0.0", "1"],
    &["unforce", "IX0.0"],
    &["unforce", "--all"],
    &["trace", "--rearm"],
    &["ack", "Main.w"],
    &["ack", "--all"],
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
        _ => answer(request),
    });
    let run = call(&stub, &["deploy", project.arg(), "--json"]);
    assert_eq!(run.code, 1);
    let error = run.json()["error"].as_str().unwrap().to_string();
    assert!(error.contains("does not have the new program"), "{error}");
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
                answer(request)
            }
        });
        let run = call(&stub, &["deploy", project.arg()]);
        assert_eq!(run.code, 1, "{name} {period_us}");
        for part in shown.into_iter().chain(["--other-machine"]) {
            assert!(run.stderr.contains(part), "{part}: {}", run.stderr);
        }
        assert_eq!(stub.seen(), ["GET /api/status"]);
        let run = call(&stub, &["deploy", project.arg(), "--plan"]);
        assert_eq!(run.code, 1, "{name} {period_us}");
        assert_eq!(stub.seen(), ["GET /api/status"; 2]);
        let plan = ["deploy", project.arg(), "--plan", "--other-machine"];
        assert_eq!(call(&stub, &plan).code, 0);

        let run = call(&stub, &["deploy", project.arg(), "--other-machine"]);
        assert_eq!(run.code, 0, "{}", run.stderr);
        assert!(run.stdout.contains("deployed "));
    }
}

/// Elsewhere `TZ` doesn't set the time zone of a program.
#[cfg(unix)]
#[test]
fn alarms_are_a_table_for_people() {
    let stub = Stub::start(plc());
    let in_india = |args: &[&str]| {
        let args = [args, &["--url", &stub.url]].concat();
        common::plcctl_with(&args, &[("TZ", "IST-5:30")])
    };
    let run = in_india(&["alarms"]);
    let expected = "\
came (UTC+05:30)     state           class    alarm
2026-12-28 22:43:20  active, waiting Error    Main.v[2].t: wrong [2J
2026-12-28 20:30:00  gone, waiting   Error    Main.w: wrong [2J
... 2 of 3
";
    assert_eq!((run.code, run.stdout.as_str()), (0, expected));
    let run = in_india(&["alarms", "--all"]);
    assert!(run
        .stdout
        .ends_with("\n-                    -               Info     Main.n: n\n"));
    let run = in_india(&["alarms", "--history"]);
    let expected = "\
time (UTC+05:30)     change       class    alarm
2026-12-28 22:43:20  missing      -        7 changes
2026-12-28 22:43:19  came         Error    Main.w: wrong
";
    assert_eq!((run.code, run.stdout.as_str()), (0, expected));
    let json = call(&stub, &["alarms", "--json"]).json();
    assert_eq!(
        (&json["data"]["total"], &json["state"]),
        (&json!(3), &json!("RUN"))
    );

    let stub = Stub::start(plc_that_goes("FAULT", "FAULT"));
    let run = call(&stub, &["alarms"]);
    let first = "the PLC is in FAULT: no alarm comes or goes\ncame (";
    assert!(run.stdout.starts_with(first), "{}", run.stdout);
    assert_eq!(call(&stub, &["alarms", "--all", "--history"]).code, 2);
}

#[test]
fn ack_says_what_it_has_acknowledged() {
    let stub = Stub::start(plc());
    let still = "acknowledged Main.v[2].t (still active): wrong\n";
    for (args, expected) in [
        (&["ack", "Main.v[2].t"][..], still),
        (
            &["ack", "Main.w"],
            "Main.w was not waiting for anybody, and is still active\n",
        ),
        (
            &["ack", "--all"],
            "acknowledged Main.v[2].t: wrong\nacknowledged 2 more\n",
        ),
    ] {
        let before = stub.seen().len();
        let run = call(&stub, args);
        assert_eq!(
            (run.code, run.stdout.as_str()),
            (0, expected),
            "{}",
            run.stderr
        );
        assert_eq!(stub.seen()[before], "GET /api/status");
    }
    let json = call(&stub, &["ack", "--all", "--json"]).json();
    assert_eq!(json["data"]["count"], 3);
    for args in [&["ack"][..], &["ack", "Main.w", "--all"]] {
        assert_eq!(call(&stub, args).code, 2, "{args:?}");
    }
}

#[test]
fn status_shows_tasks_full_slice_and_waiting_change() {
    let stub = Stub::start(|request: &Request| {
        match request.path.as_str() {
        "/api/status" => (
            200,
            json!({
                "name": "Demo",
                "state": "RUN",
                "fault": null,
                "outputs_off": false,
                "cycle": 48210,
                "period_us": 1000,
                "fieldbus": "sim",
                "active_forces": 0,
                "alarms": {"active": 0, "waiting": 0},
                "program": {"crc": 1, "ops": 42},
                "timing": {"avg_exec_us": 10, "max_exec_us": 310, "max_jitter_us": 5, "overruns": 0},
                "uptime_s": 48,
                "full_slice_us": 310,
                "change": {"waits_for": ["quality"], "since_ms": 12},
                "tasks": [
                    {
                        "name": "press",
                        "every_ms": 1,
                        "starts": 48210,
                        "ends": 48210,
                        "left_out": 0,
                        "open_ms": null,
                        "longest_ms": 1,
                        "longest_steps": 5120
                    },
                    {
                        "name": "quality",
                        "every_ms": 20,
                        "starts": 2411,
                        "ends": 2410,
                        "left_out": 3,
                        "open_ms": 7,
                        "longest_ms": 43,
                        "longest_steps": 4100231
                    }
                ]
            })
            .to_string(),
        ),
        "/api/trace" => (
            200,
            json!({
                "frozen": true,
                "trigger_cycle": 8,
                "samples": [
                    {"cycle": 8, "di": [1], "dq": [2], "fault_code": 0, "exec_us": 4, "tasks_run": 3}
                ]
            })
            .to_string(),
        ),
        _ => answer(request),
    }
    });
    let run = call(&stub, &["status"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    for part in [
        "slice     310 us max full slice",
        "change    waiting for quality (12 ms)",
        "tasks",
        "press",
        "quality",
        "3 left out",
        "open 7 ms",
    ] {
        assert!(run.stdout.contains(part), "{part}:\n{}", run.stdout);
    }

    let trace = call(&stub, &["trace"]);
    assert_eq!((trace.code, trace.stderr.as_str()), (0, ""));
    assert!(trace.stdout.contains("tasks 0x3"), "{}", trace.stdout);
}

#[test]
fn deploy_waits_while_change_is_pending_past_five_seconds() {
    use std::time::{Duration, Instant};

    let project = Folder::tested();
    let target_crc = AtomicU32::new(0);
    let started: Mutex<Option<Instant>> = Mutex::new(None);
    let cycle = AtomicU32::new(0);

    let stub = Stub::start(move |request: &Request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("PUT", "/api/program") => {
                target_crc.store(crc_of(&request.body), Ordering::Relaxed);
                *started.lock().unwrap() = Some(Instant::now());
                return (
                    503,
                    json!({"error": "online change waits for task quality"}).to_string(),
                );
            }
            ("GET", "/api/status") => {
                let c = cycle.fetch_add(100, Ordering::Relaxed);
                let pending = started.lock().unwrap();
                let (crc, change) = match *pending {
                    Some(t) if t.elapsed() < Duration::from_millis(5300) => (
                        1u32,
                        json!({"waits_for": ["quality"], "since_ms": t.elapsed().as_millis() as u64}),
                    ),
                    Some(_) => (target_crc.load(Ordering::Relaxed), Value::Null),
                    None => (1u32, Value::Null),
                };
                return (
                    200,
                    json!({
                        "name": "Demo",
                        "state": "RUN",
                        "fault": null,
                        "outputs_off": false,
                        "cycle": c,
                        "period_us": 1000,
                        "program": {"crc": crc},
                        "change": change,
                    })
                    .to_string(),
                );
            }
            _ => {}
        }
        answer(request)
    });

    let run = call(&stub, &["deploy", project.arg()]);
    assert_eq!(
        run.code, 0,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    assert!(run.stdout.contains("deployed "), "{}", run.stdout);
}

#[test]
fn deploy_waits_for_all_tasks_to_end_and_warns_on_long_full_slice() {
    let project = Folder::tested();
    let crc = AtomicU32::new(1);
    let polls_after_put = AtomicU32::new(0);
    let cycle = AtomicU32::new(0);

    let stub = Stub::start(move |request: &Request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("PUT", "/api/program") => {
                crc.store(crc_of(&request.body), Ordering::Relaxed);
                polls_after_put.store(0, Ordering::Relaxed);
            }
            ("GET", "/api/status") => {
                let current_crc = crc.load(Ordering::Relaxed);
                let c = cycle.fetch_add(100, Ordering::Relaxed);
                let slow_ends = if current_crc == 1 {
                    1
                } else {
                    let n = polls_after_put.fetch_add(1, Ordering::Relaxed);
                    // Wait across several polls after PUT before the slow task ends its first run.
                    u64::from(n >= 5)
                };
                return (
                    200,
                    json!({
                        "name": "Demo",
                        "state": "RUN",
                        "fault": null,
                        "outputs_off": false,
                        "cycle": c,
                        "period_us": 1000,
                        "program": {"crc": current_crc},
                        "full_slice_us": 620,
                        "tasks": [
                            {"name": "press", "every_ms": 1, "starts": 100, "ends": 100, "left_out": 0, "open_ms": null, "longest_ms": 1, "longest_steps": 100},
                            {"name": "quality", "every_ms": 20, "starts": 1, "ends": slow_ends, "left_out": 0, "open_ms": null, "longest_ms": 2, "longest_steps": 50000}
                        ]
                    })
                    .to_string(),
                );
            }
            _ => {}
        }
        answer(request)
    });

    let run = call(&stub, &["deploy", project.arg(), "--json"]);
    assert_eq!(
        run.code, 0,
        "stdout: {}\nstderr: {}",
        run.stdout, run.stderr
    );
    let doc = run.json();
    assert_eq!(doc["ok"], true, "{doc}");
    assert!(
        doc["warnings"]
            .as_array()
            .is_some_and(|w| w.iter().any(|m| {
                m.as_str().is_some_and(|s| {
                    s.contains("full slice took 620 us") && s.contains("steps_per_slice")
                })
            })),
        "expected full_slice_us warning in JSON document, got: {doc}"
    );
    assert!(
        run.stderr.contains("full slice took 620 us")
            && run.stderr.contains("limits.steps_per_slice"),
        "expected full_slice_us warning, got stderr: {}",
        run.stderr
    );
    // Must have polled until slow_ends became 1 (n >= 5).
    assert!(stub.seen().len() >= 9, "{:?}", stub.seen());

    // Now test that if the slow task faults before ending its first run, deploy fails!
    let project2 = Folder::tested();
    let crc2 = AtomicU32::new(1);
    let polls2 = AtomicU32::new(0);
    let cycle2 = AtomicU32::new(0);
    let stub2 = Stub::start(move |request: &Request| {
        match (request.method.as_str(), request.path.as_str()) {
            ("PUT", "/api/program") => {
                crc2.store(crc_of(&request.body), Ordering::Relaxed);
                polls2.store(0, Ordering::Relaxed);
            }
            ("GET", "/api/status") => {
                let current_crc = crc2.load(Ordering::Relaxed);
                let c = cycle2.fetch_add(100, Ordering::Relaxed);
                if current_crc != 1 {
                    let n = polls2.fetch_add(1, Ordering::Relaxed);
                    if n >= 4 {
                        return status_in("FAULT", current_crc);
                    }
                }
                return (
                    200,
                    json!({
                        "name": "Demo",
                        "state": "RUN",
                        "fault": null,
                        "outputs_off": false,
                        "cycle": c,
                        "period_us": 1000,
                        "program": {"crc": current_crc},
                        "tasks": [
                            {"name": "press", "every_ms": 1, "starts": 100, "ends": 100, "left_out": 0, "open_ms": null, "longest_ms": 1, "longest_steps": 100},
                            {"name": "quality", "every_ms": 20, "starts": 1, "ends": 0, "left_out": 0, "open_ms": 2, "longest_ms": 2, "longest_steps": 50000}
                        ]
                    })
                    .to_string(),
                );
            }
            _ => {}
        }
        answer(request)
    });

    let run2 = call(&stub2, &["deploy", project2.arg()]);
    assert_eq!(
        run2.code, 1,
        "stdout: {}\nstderr: {}",
        run2.stdout, run2.stderr
    );
    assert!(run2.stderr.contains("went to FAULT"), "{}", run2.stderr);
}
