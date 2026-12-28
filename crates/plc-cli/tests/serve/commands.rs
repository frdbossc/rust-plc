//! Section 3: the commands give what `plcctl` gives.

use std::fs;
use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::common::{plcctl, Folder, Request, Stub, FAILING};
use crate::{Reply, Service, DEADLINE, NO_PLC};

/// A PLC in RUN that takes each program. It needs `pause` for each answer until it has one.
pub fn plc_that_needs(pause: Duration) -> Stub {
    let (crc, cycle) = (AtomicU32::new(1), AtomicU32::new(0));
    Stub::start(move |request: &Request| {
        if crc.load(Ordering::Relaxed) == 1 {
            thread::sleep(pause);
        }
        let body = match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/status") => json!({
                "name": "Demo", "state": "RUN", "fault": null, "outputs_off": false,
                "cycle": cycle.fetch_add(100, Ordering::Relaxed), "period_us": 1000,
                "program": {"crc": crc.load(Ordering::Relaxed)}
            }),
            ("PUT", "/api/program") => {
                let sent = u32::from_le_bytes(*request.body.last_chunk::<4>().unwrap());
                crc.store(sent, Ordering::Relaxed);
                json!({"kept": 0})
            }
            _ => json!({"kept": 0}),
        };
        (200, body.to_string())
    })
}

/// Sends the request, and leaves it to the caller when to read the answer.
fn begin(service: &Service, path: &str) -> TcpStream {
    let mut stream = service.connect();
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).unwrap();
    stream
}

/// Waits until the PLC has answered this.
fn wait_for(stub: &Stub, request: &str) {
    let start = Instant::now();
    while !stub.seen().iter().any(|seen| seen.starts_with(request)) {
        assert!(start.elapsed() < DEADLINE, "{:?}", stub.seen());
        thread::sleep(Duration::from_millis(5));
    }
}

// S-3.1
#[test]
fn check_build_and_test_give_what_plcctl_gives() {
    let good = Folder::tested();
    let failing = Folder::project();
    failing.write("tests/wrong.toml", FAILING);
    let broken = Folder::project();
    broken.write("src/main.st", "PROGRAM Main\n    Nope := 1;\nEND_PROGRAM\n");
    for (folder, results) in [
        (&good, [true, true, true]),
        (&failing, [true, true, false]),
        (&broken, [false, false, false]),
    ] {
        let service = Service::start(folder.path(), NO_PLC);
        for (command, ok) in ["check", "test", "build"]
            .into_iter()
            .zip([results[0], results[2], results[1]])
        {
            assert!(!folder.path().join("build").exists());
            let reply = service.send("POST", &format!("/api/project/{command}"), "{}");
            assert_eq!(reply.status, 200);
            assert_eq!(reply.json()["ok"], ok, "{command}: {}", reply.body);
            let run = plcctl(&[command, folder.arg(), "--json"]);
            assert_eq!(reply.json(), run.json());
        }
        assert_eq!(
            folder.path().join("build/program.plcb").exists(),
            results[1]
        );
    }
}

// S-3.1
#[test]
fn a_wrong_request_runs_nothing() {
    let folder = Folder::tested();
    let stub = plc_that_needs(Duration::ZERO);
    let service = Service::start(folder.path(), &stub.url);
    for (command, body) in [
        ("build", r#"{"dir": "/"}"#),
        ("deploy", r#"{"skip_test": true}"#),
        ("deploy", r#"{"skip_tests": "yes"}"#),
        ("deploy", "skip_tests"),
        ("deploy", "[true, true, null]"),
        ("deploy", r#"{"crc": -1}"#),
        ("check", "[]"),
        ("rename", r#"["src/main.st", "src/a.st", "x"]"#),
        ("plan", r#"{"crc": 1}"#),
        ("deploy", r#"{"url": "http://127.0.0.1:1"}"#),
        ("plan", r#"{"skip_tests": true}"#),
    ] {
        let reply = service.send("POST", &format!("/api/project/{command}"), body);
        assert_eq!(reply.status, 400, "{command} {body}: {}", reply.body);
    }
    assert_eq!(service.get("/api/project/deploy").status, 405);
    assert_eq!(stub.seen(), [""; 0]);
    assert!(!folder.path().join("build").exists());
}

// S-3.4
#[test]
fn a_deploy_sends_only_the_program_that_the_plan_showed() {
    let folder = Folder::tested();
    let stub = plc_that_needs(Duration::ZERO);
    let service = Service::start(folder.path(), &stub.url);
    let plan = service.send("POST", "/api/project/plan", "").json();
    let planned = plan["crc"].as_u64().unwrap().to_string();
    let args = [
        "deploy",
        folder.arg(),
        "--crc",
        &planned,
        "--url",
        &stub.url,
        "--json",
    ];
    // Changed by git, an editor or an agent.
    folder.write("src/new.st", "FUNCTION_BLOCK New\nEND_FUNCTION_BLOCK\n");
    let body = format!(r#"{{"crc": {planned}}}"#);
    let deploy = service.send("POST", "/api/project/deploy", &body);
    assert_eq!((deploy.status, &deploy.json()["ok"]), (200, &json!(false)));
    let error = deploy.error();
    assert!(
        error.contains("the files have changed since the plan"),
        "{error}"
    );
    assert_ne!(deploy.json()["crc"], plan["crc"]);
    assert_eq!(plcctl(&args).json(), deploy.json());
    assert!(!stub.seen().iter().any(|r| r.starts_with("PUT")));
    assert!(!folder.path().join("build").exists());

    fs::remove_file(folder.path().join("src/new.st")).unwrap();
    let deploy = service.send("POST", "/api/project/deploy", &body).json();
    assert_eq!(
        (&deploy["ok"], &deploy["crc"]),
        (&json!(true), &plan["crc"])
    );
    assert_eq!(plcctl(&args).code, 0);
    assert_eq!(plcctl(&[&args[..], &["--plan"]].concat()).code, 2);
}

// S-3.3
#[test]
fn the_log_says_what_a_deploy_left_out() {
    let folder = Folder::tested();
    let stub = plc_that_needs(Duration::ZERO);
    let service = Service::start(folder.path(), &stub.url);
    let body = r#"{"skip_tests": true, "other_machine": true}"#;
    let deploy = service.send("POST", "/api/project/deploy", body).json();
    assert_eq!(deploy["ok"], true, "{deploy}");
    service.logs("deploy: without tests\n");
    service.logs("deploy: also to a PLC with another name or scan period\n");
    service.logs("deploy: ok\n");
}

// S-3.2, S-1.3. The deploy takes longer than a client may keep the service waiting.
#[test]
fn one_command_runs_at_a_time_and_as_long_as_it_needs() {
    let folder = Folder::tested();
    let stub = plc_that_needs(Duration::from_millis(3500));
    let service = Service::start(folder.path(), &stub.url);
    let start = Instant::now();
    let deploy = begin(&service, "/api/project/deploy");
    wait_for(&stub, "GET /api/status");

    for command in ["check", "build", "test", "plan", "deploy"] {
        let asked = Instant::now();
        let reply = service.send("POST", &format!("/api/project/{command}"), "");
        assert_eq!(reply.status, 409, "{command}: {}", reply.body);
        assert!(reply.error().contains("another command"), "{}", reply.body);
        assert!(asked.elapsed() < Duration::from_secs(2));
    }
    // The files are free.
    let hash = service.hash("src/main.st");
    let reply = service.put("src/main.st", "x", Some(&hash));
    assert_eq!(reply.status, 200);

    let reply = Reply::read(deploy);
    assert!(start.elapsed() > Duration::from_secs(10));
    assert_eq!((reply.status, &reply.json()["ok"]), (200, &json!(true)));
    // Now another one can run.
    let check = service.send("POST", "/api/project/check", "");
    assert_eq!((check.status, &check.json()["ok"]), (200, &json!(false)));
}

// S-3.3
#[test]
fn a_deploy_goes_on_without_its_client() {
    let folder = Folder::tested();
    let stub = plc_that_needs(Duration::from_millis(300));
    let service = Service::start(folder.path(), &stub.url);
    let deploy = begin(&service, "/api/project/deploy");
    wait_for(&stub, "GET /api/status");
    drop(deploy);
    assert!(!stub.seen().iter().any(|r| r.starts_with("PUT")));
    // It still counts as the one that runs.
    wait_for(&stub, "POST /api/program/plan");
    let reply = service.send("POST", "/api/project/check", "");
    assert_eq!(reply.status, 409, "{}", reply.body);
    service.logs("deploy: ok");
    let written = fs::read(folder.path().join("build/program.plcb")).unwrap();
    assert!(written == stub.program());

    // An error is in the log too.
    folder.write("src/main.st", "");
    let reply = service.send("POST", "/api/project/deploy", "");
    assert_eq!((reply.status, &reply.json()["ok"]), (200, &json!(false)));
    service.logs("deploy: error: the project in");
}
