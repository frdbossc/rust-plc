//! The program `plc-runtime` itself: exit codes, stdin and stdout, signals.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{Project, SOURCE};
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
    project.write("main.st", b"// changed");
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
    project.write("machine.toml", b"[plc]\nname = \"P\"\n");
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

#[cfg(unix)]
#[test]
fn sigterm_is_a_normal_end_that_saves() {
    let project = Project::new(SOURCE);
    let mut child = on(&project, &[]).spawn().unwrap();
    // Signals are caught before the first message.
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    stderr.read_line(&mut line).unwrap();
    assert!(line.contains("starts in RUN"), "{line}");
    let kill = Command::new("sh")
        .args(["-c", &format!("kill -TERM {}", child.id())])
        .status()
        .unwrap();
    assert!(kill.success());
    let status = finish(child).status;
    assert_eq!(status.code(), Some(0));
    assert!(project.path().join("retain.bin").exists());
}
