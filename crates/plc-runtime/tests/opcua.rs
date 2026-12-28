//! The OPC UA server.
#![cfg(feature = "opcua")]

mod common;

use std::net::TcpListener;
use std::time::{Duration, Instant};

use common::{Plc, Project, SOURCE};
use opcua_kit::discover_endpoints;

#[test]
fn it_answers_on_its_port() {
    let project = Project::new(SOURCE);
    // Another process can take the port in between; then the next one is tried.
    for _ in 0..5 {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let mut options = project.options();
        options.opcua_port = Some(port);
        let plc = Plc::start(options);
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let start = Instant::now();
        while start.elapsed() < common::DEADLINE && !plc.has_event("WARN", "OPC UA") {
            if let Ok(endpoints) = discover_endpoints(&url, Duration::from_secs(3)) {
                assert!(endpoints[0].endpoint_url.contains(&port.to_string()));
                assert!(plc.runtime.shutdown());
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    panic!("no answer from the OPC UA server");
}

#[test]
fn a_port_in_use_is_a_warning_and_the_plc_runs() {
    let project = Project::new(SOURCE);
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut options = project.options();
    options.opcua_port = Some(taken.local_addr().unwrap().port());
    let plc = Plc::start(options);
    plc.wait_for("/api/events", |e| {
        common::has_event(e, "WARN", "cannot serve OPC UA on")
    });
    assert_eq!(plc.state(), "RUN");
}

#[test]
fn a_port_that_is_free_again_is_used() {
    let project = Project::new(SOURCE);
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let mut options = project.options();
    options.opcua_port = Some(port);
    let plc = Plc::start(options);
    plc.wait_for("/api/events", |e| {
        common::has_event(e, "WARN", "It is tried again every 10 s")
    });
    drop(taken);
    plc.wait_for("/api/events", |e| {
        common::has_event(e, "INFO", "OPC UA is there again on")
    });
    let url = format!("opc.tcp://127.0.0.1:{port}");
    assert!(discover_endpoints(&url, Duration::from_secs(3)).is_ok());
}
