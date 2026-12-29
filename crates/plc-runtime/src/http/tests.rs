//! A panic in a request. The routes of the API are tested in `tests/api.rs`.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Instant;

use super::*;
use crate::bus::{BusKind, BusOptions};
use crate::state::State as PlcState;
use crate::{Options, Runtime};

fn get(server: &HttpServer, path: &str) -> String {
    let mut stream = TcpStream::connect(server.address()).unwrap();
    let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    // A connection that breaks off gives what was sent so far.
    let _ = stream.read_to_string(&mut answer);
    answer
}

struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_panic_in_a_request_leaves_scan_and_server_running() {
    let name = format!("plc-http-panic-{}", std::process::id());
    let folder = Folder(std::env::temp_dir().join(name));
    let source = "PROGRAM Main %QX0.0 := TRUE; END_PROGRAM";
    std::fs::create_dir_all(folder.0.join("build")).unwrap();
    std::fs::create_dir_all(folder.0.join("src")).unwrap();
    std::fs::write(folder.0.join("machine.toml"), "[plc]\nname = \"P\"\n").unwrap();
    std::fs::write(folder.0.join("src/main.st"), source).unwrap();
    let artifact = crate::service::testing::compile(source);
    std::fs::write(folder.0.join("build/program.plcb"), artifact.encode()).unwrap();
    let runtime = Runtime::start(Options {
        project: folder.0.clone(),
        start: PlcState::Run,
        period: None,
        bus: BusOptions {
            kind: Some(BusKind::Sim),
            interface: None,
            modbus_addr: None,
            max_bus_errors: 3,
            tx_rx_cpu_core: None,
        },
        rt: plc_rt::RtConfig {
            cpu_core: None,
            fifo_priority: None,
            lock_memory: false,
            prefault_stack_bytes: 0,
        },
        require_rt: false,
        hw_watchdog: None,
        min_watchdog_timeout: Duration::from_secs(30),
        max_overruns: None,
        http: None,
        #[cfg(feature = "opcua")]
        opcua_port: None,
        retain_path: None,
    })
    .unwrap();

    let service = Arc::clone(runtime.service());
    let router = Router::new()
        .route(
            "/work",
            axum::routing::get(|State(s): Shared| {
                change(s, |s| {
                    // Also with a lock held that every other request needs.
                    let _program = s.lock_program_for_test();
                    panic!("this panic is part of the test")
                })
            }),
        )
        .route("/handler", axum::routing::get(|| async { broken() }))
        .route(
            "/status",
            axum::routing::get(|State(s): Shared| read(s, Service::status)),
        )
        .with_state(Arc::clone(&service));
    let server = HttpServer::serve("127.0.0.1:0", protect(router, "127.0.0.1")).unwrap();

    // On a busy PC the bus may still be starting, and then `start` is refused.
    let start = Instant::now();
    while service.frame().state != PlcState::Run {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "it doesn't start"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let before = service.frame().cycle;
    let answer = get(&server, "/work");
    assert!(answer.starts_with("HTTP/1.1 500"), "{answer}");
    assert!(answer.contains(r#"{"error":"internal error"#), "{answer}");
    get(&server, "/handler");

    // The scan takes a command, and the same server answers.
    service.command("stop").unwrap();
    service.command("start").unwrap();
    assert!(service.frame().cycle > before);
    let answer = get(&server, "/status");
    assert!(answer.contains(r#""state":"RUN""#), "{answer}");
    drop(server);
    assert!(runtime.shutdown());
}

fn broken() -> &'static str {
    panic!("this panic is part of the test")
}
