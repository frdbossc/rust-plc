//! The program `plc-runtime` itself: exit codes, stdin and stdout, signals.

mod common;
#[cfg(unix)]
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::io::{BufRead, BufReader, Read, Write};
#[cfg(unix)]
use std::net::SocketAddr;
use std::net::TcpListener;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{Project, SOURCE};
#[cfg(unix)]
use device::Device;
use serde_json::{json, Value as Json};

fn runtime(args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_plc-runtime"));
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

fn on(project: &Project, more: &[&str]) -> Command {
    let mut command = runtime(&["--project"]);
    command
        .arg(project.path())
        .args(["--no-rt", "--http", "off"])
        .args(more);
    command
}

/// Waits for the end, and kills the process when that takes too long.
fn finish(mut child: Child) -> Output {
    let start = Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed() > common::DEADLINE {
            child.kill().unwrap();
            panic!("still running: {:?}", child.wait_with_output());
        }
        thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[track_caller]
fn exits_with(command: &mut Command, code: i32, message: &str) {
    let output = finish(command.spawn().unwrap());
    let stderr = text(&output.stderr);
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    assert!(stderr.contains(message), "{stderr}");
    assert_eq!(text(&output.stdout), "");
}

#[test]
fn what_cannot_start_exits_with_2_and_says_why() {
    exits_with(&mut runtime(&[]), 2, "--project <DIR>");
    let missing = std::env::temp_dir().join("plc-runtime-no-such-project");
    let missing = missing.to_str().unwrap();
    exits_with(&mut runtime(&["--project", missing]), 2, "machine.toml");

    let project = Project::new(SOURCE);
    exits_with(&mut on(&project, &["--fieldbus", "canopen"]), 2, "canopen");
    project.write("src/main.st", b"// changed");
    let build = format!("plcctl build {}", project.path().display());
    exits_with(&mut on(&project, &[]), 2, &build);
}

#[test]
fn a_test_run_ends_by_itself() {
    let project = Project::new(SOURCE);
    exits_with(
        &mut on(&project, &["--duration-s", "1"]),
        0,
        "starts in RUN",
    );
}

#[test]
fn a_test_run_that_fails_ends_at_once_with_1() {
    let project = Project::new(SOURCE);
    project.write(
        "machine.toml",
        b"[plc]\nname = \"P\"\nscan_period_us = 5000\n",
    );
    let nobody = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .to_string();
    let mut command = on(
        &project,
        &[
            "--fieldbus",
            "modbus",
            "--modbus-addr",
            &nobody,
            "--duration-s",
            "3600",
        ],
    );
    exits_with(&mut command, 1, "The fieldbus did not start");
}

#[test]
fn mcp_on_stdio_writes_only_json_and_ends_with_stdin() {
    let project = Project::new(SOURCE);
    let mut child = on(&project, &["--mcp-stdio"])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut ask = |message: Json| {
        writeln!(stdin, "{message}").unwrap();
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        serde_json::from_str::<Json>(&line).unwrap()
    };
    let version = json!({ "protocolVersion": "2025-06-18" });
    let answer =
        ask(json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": version }));
    assert_eq!(answer["result"]["protocolVersion"], "2025-06-18");
    // A command writes an event, and that must not go to stdout.
    let call = |id: u32, command: &str| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": { "name": "plc_command", "arguments": { "command": command } } })
    };
    let status = json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/call",
                         "params": { "name": "plc_status", "arguments": {} } });
    let is_starting = |answer: Json| answer.to_string().contains("STARTING");
    while is_starting(ask(status.clone())) {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(ask(call(2, "stop"))["result"]["isError"], false);
    assert_eq!(ask(call(3, "stop"))["result"]["isError"], true);

    drop(stdin);
    let mut rest = String::new();
    stdout.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "");
    let output = finish(child);
    assert_eq!(output.status.code(), Some(0));
    assert!(text(&output.stderr).contains("stop: accepted"));
}

#[test]
fn a_test_run_that_ends_in_fault_exits_with_1() {
    let project = Project::new(common::ENDLESS);
    let mut command = on(&project, &["--duration-s", "1"]);
    exits_with(&mut command, 1, "Program error");
}

#[test]
fn a_duration_that_is_no_time_is_wrong_usage() {
    let project = Project::new(SOURCE);
    for wrong in ["18446744073709551615", "-1", "1.5"] {
        let output = finish(on(&project, &["--duration-s", wrong]).spawn().unwrap());
        assert_eq!(output.status.code(), Some(2), "{wrong}");
        assert!(!text(&output.stderr).contains("starts in"));
    }
}

#[cfg(unix)]
fn signal(child: &Child, name: &str) {
    let kill = Command::new("sh")
        .args(["-c", &format!("kill -{name} {}", child.id())])
        .status()
        .unwrap();
    assert!(kill.success());
}

/// Starts the program and waits for its first message. From then on signals are caught.
#[cfg(unix)]
fn started(command: &mut Command) -> (Child, BufReader<std::process::ChildStderr>) {
    let mut child = command.spawn().unwrap();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    assert!(line.contains("starts in RUN"), "{line}");
    (child, stderr)
}

/// A busy PC may be late a few times.
#[cfg(unix)]
const PATIENT: [&str; 2] = ["--max-bus-errors", "20"];

#[cfg(unix)]
const ON: &str = "VAR RETAIN A : INT; END_VAR A := 1; %QX0.0 := TRUE; %QW64 := 7;";

#[cfg(unix)]
#[test]
fn each_stop_signal_is_a_normal_end_that_saves() {
    for name in ["TERM", "INT", "HUP", "QUIT"] {
        let device = Device::start();
        let project = Project::on_modbus(ON, device.address);
        let (child, _stderr) = started(&mut on(&project, &PATIENT));
        device.wait(|o| (o.coils, o.register) == (1, 7));
        signal(&child, name);
        let status = finish(child).status;
        assert_eq!(status.code(), Some(0), "SIG{name}: {status}");
        assert!(device.outputs().are_off(), "SIG{name}");
        assert!(project.path().join("retain.bin").exists());
    }
}

#[cfg(unix)]
#[test]
fn an_end_without_the_device_is_bounded_and_exits_with_1() {
    let device = Device::start();
    let project = Project::on_modbus(ON, device.address);
    let (child, mut stderr) = started(&mut on(&project, &PATIENT));
    device.wait(|o| (o.coils, o.register) == (1, 7));
    device.disconnect();
    signal(&child, "TERM");
    assert_eq!(finish(child).status.code(), Some(1));
    let mut rest = String::new();
    stderr.read_to_string(&mut rest).unwrap();
    assert!(rest.contains("may still be on"), "{rest}");
}

#[cfg(unix)]
#[test]
fn only_one_plc_uses_a_project_or_a_device() {
    let device = Device::start();
    let project = Project::on_modbus(ON, device.address);
    let (mut first, _stderr) = started(&mut on(&project, &PATIENT));
    device.wait(|o| (o.coils, o.register) == (1, 7));

    let same_folder = format!("another plc-runtime runs {}", project.path().display());
    exits_with(&mut on(&project, &["--fieldbus", "sim"]), 2, &same_folder);
    let other = Project::on_modbus("%QX0.0 := FALSE;", device.address);
    let same_device = format!(
        "another plc-runtime uses the Modbus device {}",
        device.address
    );
    exits_with(&mut on(&other, &[]), 2, &same_device);
    let changes = device.outputs().log;
    assert!(changes.len() <= 2, "{changes:?}"); // only what the first one did

    // Nothing has to be cleaned up after a crash.
    first.kill().unwrap();
    first.wait().unwrap();
    exits_with(
        &mut on(&project, &["--duration-s", "1", "--max-bus-errors", "20"]),
        0,
        "starts in RUN",
    );
    // A start that failed holds nothing back either.
    other.write("src/main.st", b"// changed");
    exits_with(&mut on(&other, &[]), 2, "plcctl build");
    exits_with(
        &mut on(&project, &["--duration-s", "1", "--max-bus-errors", "20"]),
        0,
        "starts in RUN",
    );
    assert!(device.outputs().are_off());
}

#[cfg(target_os = "linux")]
#[test]
fn the_hardware_watchdog_is_kept_alive_and_turned_off() {
    let project = Project::new(SOURCE);
    project.write("watchdog", b""); // a file plays the device
    let path = project.path().join("watchdog");
    let mut command = on(&project, &["--duration-s", "1", "--watchdog"]);
    exits_with(command.arg(&path), 0, "starts in RUN");
    let content = std::fs::read(&path).unwrap();
    let (last, before) = content.split_last().unwrap();
    assert_eq!(*last, b'V');
    assert!(!before.is_empty() && before.iter().all(|&b| b == 0));
}

/// A free port. Another process can take it before it is used.
#[cfg(unix)]
fn free_port() -> SocketAddr {
    #[cfg(target_os = "linux")]
    let bind = "127.0.0.2:0";
    #[cfg(not(target_os = "linux"))]
    let bind = "127.0.0.1:0";
    let probe = TcpListener::bind(bind).unwrap();
    probe.local_addr().unwrap()
}

#[cfg(unix)]
fn answers(address: SocketAddr) -> bool {
    let request =
        format!("GET /api/status HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    let start = Instant::now();
    while start.elapsed() < common::DEADLINE {
        if let Ok(mut stream) = std::net::TcpStream::connect(address) {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(200)));
            let _ = stream.set_write_timeout(Some(Duration::from_millis(200)));
            if stream.write_all(request.as_bytes()).is_ok() {
                let mut reply = Vec::new();
                let _ = stream.read_to_end(&mut reply);
                if reply.starts_with(b"HTTP/1.1 200") {
                    return true;
                }
            }
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

#[cfg(unix)]
#[test]
fn a_stderr_that_nobody_reads_holds_up_nothing() {
    let device = Device::start();
    let project = Project::on_modbus(ON, device.address);
    project.set_period_us(ON, 500);
    let address = free_port();
    let mut command = runtime(&[
        "--no-rt",
        "--max-bus-errors",
        "20",
        "--period-us",
        "500",
        "--http",
        &address.to_string(),
        "--project",
    ]);
    let child = command.arg(project.path()).spawn().unwrap();
    assert!(answers(address));
    // Each entry writes a line. A pipe holds 64 KiB.
    let host = format!("Host: {address}");
    let entry = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                        "params": { "name": "plc_unforce", "arguments": {} } });
    let batch = Json::Array(vec![entry; 50]).to_string();
    for _ in 0..60 {
        let answer = common::send(address, "POST", "/mcp", &[&host], batch.as_bytes());
        assert_eq!(answer.status, 200);
    }
    device.wait(|o| (o.coils, o.register) == (1, 7));
    // Also when the scan itself has something to say.
    device.disconnect();
    let start = Instant::now();
    loop {
        let status = common::send(address, "GET", "/api/status", &[&host], b"").json();
        if status["state"] == "FAULT" {
            break;
        }
        assert!(start.elapsed() < common::DEADLINE);
        thread::sleep(Duration::from_millis(5));
    }
    device.connect();
    device.wait(|o| o.are_off());
    signal(&child, "TERM");
    let output = finish(child); // reads stderr only after the end
    assert_eq!(output.status.code(), Some(1));
}
