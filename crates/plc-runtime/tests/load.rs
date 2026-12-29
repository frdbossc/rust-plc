//! Many clients, slow clients and long batches. None of them may hold up a stop.

mod common;
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use common::{compile_with, Plc, Project};
use device::Device;
use serde_json::{json, Value as Json};

/// Each force waits for 2 or more scans.
fn forces(count: usize) -> Json {
    let force = |id| {
        json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
            "name": "plc_force", "arguments": { "address": "QX1.0", "value": id % 2 == 0 } } })
    };
    Json::Array((0..count).map(force).collect())
}

/// Sends a batch and doesn't wait for the answer.
fn send_batch(plc: &Plc, batch: &Json) -> TcpStream {
    let body = batch.to_string();
    let mut stream = TcpStream::connect(plc.address).unwrap();
    let head = format!(
        "POST /mcp HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\n\r\n",
        plc.address,
        body.len()
    );
    stream.write_all(head.as_bytes()).unwrap();
    stream.write_all(body.as_bytes()).unwrap();
    stream
}

fn force_events(plc: &Plc) -> usize {
    let events = plc.get("/api/events");
    let is_force = |e: &&Json| e["message"].as_str().unwrap().contains("QX1.0");
    events.as_array().unwrap().iter().filter(is_force).count()
}

fn with_period(project: &Project, period: Duration) -> Plc {
    let source = std::fs::read_to_string(project.path().join("src/main.st")).unwrap();
    project.set_period_us(&source, period.as_micros() as u64);
    let mut options = project.options();
    options.period = Some(period);
    Plc::start(options)
}

#[test]
fn a_stop_signal_turns_the_outputs_off_within_a_few_scans_while_batches_run() {
    let device = Device::start();
    let project = Project::on_modbus("%QX0.0 := TRUE; %QW64 := 7;", device.address);
    project.set_period_us("%QX0.0 := TRUE; %QW64 := 7;", 20_000);
    let mut options = project.options();
    options.bus.kind = None;
    options.bus.max_bus_errors = 20; // a busy PC is not the subject here
    options.period = Some(Duration::from_millis(20));
    let plc = Plc::start(options);
    device.wait(|o| (o.coils, o.register) == (1, 7));
    let batches: Vec<TcpStream> = (0..8).map(|_| send_batch(&plc, &forces(50))).collect();
    plc.wait_for("/api/forces", |f| f.as_array().unwrap().len() == 1);

    let service = Arc::clone(plc.runtime.service());
    let before = service.frame().cycle;
    let start = Instant::now();
    assert!(plc.runtime.shutdown());
    let scans = service.frame().cycle - before;
    // Closing the servers first takes 1 s, or 50 scans.
    assert!(scans < 20, "{scans} scans");
    let off_since = device.outputs().off_since.unwrap();
    let time = off_since.saturating_duration_since(start);
    assert!(time < Duration::from_millis(800), "{time:?}");
    drop(batches);
}

#[test]
fn stop_gets_through_while_many_batches_and_changes_wait() {
    let source = "VAR A : INT; END_VAR %QX0.0 := TRUE;";
    let project = Project::new(source);
    // A batch of 50 needs 10 s or more, and there are more of them than the server has threads.
    let plc = with_period(&project, Duration::from_millis(100));
    let batches: Vec<TcpStream> = (0..20).map(|_| send_batch(&plc, &forces(50))).collect();
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        for _ in 0..20 {
            // Each of these holds the line of ordinary changes for a scan.
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    let answer = plc.put("/api/variables/Main.A", json!({ "value": 1 }));
                    // 409 when the program was exchanged at the same time.
                    assert!([200, 409, 503].contains(&answer.status), "{}", answer.text);
                }
            });
        }
        for _ in 0..4 {
            // An online change waits for the scan too.
            scope.spawn(|| {
                let limits = plc_lang::Limits {
                    scan_us: 100_000,
                    ..plc_lang::Limits::default()
                };
                let old = compile_with(source, &limits, &[]).encode();
                let new = compile_with(&source.replace("QX0.0", "QX0.1"), &limits, &[]).encode();
                while !done.load(Ordering::Relaxed) {
                    for program in [&new, &old] {
                        let status = plc.call("PUT", "/api/program", program).status;
                        assert!([200, 503].contains(&status), "{status}");
                    }
                }
            });
        }
        thread::sleep(Duration::from_millis(500)); // so that the lines are full
        let start = Instant::now();
        let first = plc.command("stop").status;
        let time = start.elapsed();
        let service = plc.runtime.service();
        let restarted = service.command("start");
        let start = Instant::now();
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "plc_command", "arguments": { "command": "stop" } } });
        let second = plc.post("/mcp", call);
        let mcp_time = start.elapsed();
        done.store(true, Ordering::Relaxed);

        assert_eq!(first, 200);
        assert!(time < Duration::from_secs(2), "{time:?}");
        restarted.unwrap();
        assert_eq!(second.json()["result"]["isError"], false, "{}", second.text);
        assert!(mcp_time < Duration::from_secs(2), "{mcp_time:?}");
    });
    drop(batches);
    assert!(plc.runtime.shutdown());
}

#[test]
fn a_batch_stops_when_its_client_has_gone() {
    let project = Project::new("%QX0.0 := TRUE;");
    let plc = with_period(&project, Duration::from_millis(50));
    let batch = send_batch(&plc, &forces(50));
    plc.wait_for("/api/forces", |f| f.as_array().unwrap().len() == 1);
    drop(batch);
    let stopped_at = force_events(&plc);
    for _ in 0..10 {
        // Takes as long as an entry of the batch.
        plc.put("/api/forces/QX2.0", json!({ "value": true })).ok();
    }
    let later = force_events(&plc);
    assert!(later <= stopped_at + 3, "{stopped_at}, then {later}");
    assert!(plc.runtime.shutdown());
}

#[test]
fn a_batch_that_is_too_long_is_refused_as_a_whole() {
    let project = Project::new("%QX0.0 := TRUE;");
    let plc = project.start();
    let answer = plc.post("/mcp", forces(51)).json();
    assert_eq!(answer["error"]["code"], -32600, "{answer}");
    let text = answer["error"]["message"].as_str().unwrap();
    assert!(text.contains("50"), "{text}");
    assert_eq!(plc.get("/api/forces"), json!([]));
    let answer = plc.post("/mcp", forces(50)).json();
    assert_eq!(answer.as_array().unwrap().len(), 50);
}

#[test]
fn a_request_works_while_many_clients_never_finish_theirs() {
    let project = Project::new("%QX0.0 := TRUE;");
    let plc = project.start();
    let mut clients = Vec::new();
    for i in 0..300 {
        let mut stream = TcpStream::connect(plc.address).unwrap();
        // The server may have closed it already to make room.
        let _ = match i % 3 {
            0 => Ok(()),
            1 => stream.write_all(b"POST /api/command HTTP/1.1\r\nHost: 127.0.0.1\r\nX: "),
            _ => stream.write_all(
                b"POST /api/command HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 20\r\n\r\n{",
            ),
        };
        clients.push(stream);
    }
    let open = |stream: &TcpStream| {
        stream.set_nonblocking(true).unwrap();
        stream
            .peek(&mut [0])
            .is_err_and(|e| e.kind() == std::io::ErrorKind::WouldBlock)
    };
    let start = Instant::now();
    plc.command("stop").ok();
    let time = start.elapsed();
    assert!(time < Duration::from_secs(2), "{time:?}");
    assert_eq!(plc.state(), "STOP");
    let still_open = clients.iter().filter(|stream| open(stream)).count();
    assert!(still_open <= 64, "{still_open} connections");
    drop(clients);
    assert!(plc.runtime.shutdown());
}

#[test]
fn slow_and_idle_clients_are_closed() {
    let project = Project::new("%QX0.0 := TRUE;");
    let plc = project.start();
    let head = "POST /api/command HTTP/1.1\r\nHost: 127.0.0.1\r\n";
    let whole = "GET /api/status HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
    let slow_body = format!("{head}Content-Length: 20\r\n\r\n{{");
    let clients = [
        ("", ""),
        (head, ""),
        (&slow_body, "HTTP/1.1 408"),
        (whole, "HTTP/1.1 200"),
    ];
    thread::scope(|scope| {
        for (sent, expected) in clients {
            let plc = &plc;
            scope.spawn(move || {
                let mut stream = TcpStream::connect(plc.address).unwrap();
                stream.set_read_timeout(Some(common::DEADLINE)).unwrap();
                stream.write_all(sent.as_bytes()).unwrap();
                let mut answer = String::new();
                // Ends when the server closes the connection.
                stream.read_to_string(&mut answer).unwrap();
                assert!(answer.starts_with(expected), "{sent}: {answer}");
                assert_eq!(answer.is_empty(), expected.is_empty(), "{sent}: {answer}");
            });
        }
    });
}
