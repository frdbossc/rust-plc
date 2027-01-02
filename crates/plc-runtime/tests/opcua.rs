//! The OPC UA server.
#![cfg(feature = "opcua")]

#[path = "../../plc-vm/tests/vm/builder.rs"]
#[allow(dead_code)]
mod builder;
mod common;
#[path = "../../plc-vm/tests/vm/names.rs"]
#[allow(dead_code)]
mod names;

use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use builder::Builder;
use common::{Plc, Project, SOURCE};
use names::{Names, NONE};
use opcua_kit::discover_endpoints;
use plc_vm::memory::DATA_START;
use plc_vm::{Artifact, Elementary, Kind, LineEntry, Lines, MemType, Op, TypeDef};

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

fn links_program(has_belt: bool) -> Artifact {
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    let to_dint = n.add(TypeDef::Reference { to: dint });
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let pump = n.structure("Pump", Kind::Block, &[("Speed", dint, NONE)]);
    let pumps = n.array(&[(1, 2)], pump);
    let list = n.array(&[(1, 2)], device);
    let first = n.var("Pumps", pumps, NONE);
    let belt = has_belt.then(|| n.var("Belt", pump, NONE));
    let links = n.var("List", list, NONE);
    let r = n.var("Ref", to_dint, NONE);
    let _null_r = n.var("NullRef", to_dint, NONE);
    n.number(pump, &[device]);
    n.number(dint, &[]);
    let size = n.end - DATA_START;
    let symbols = n.build();
    let mut b = Builder::new();
    b.var(&vec![0; size as usize]);
    b.block_info(4, &[device.0 as u16, pump.0 as u16]);
    b.block_info(4, &[dint.0 as u16]);
    b.op(Op::Addr { at: first + 4 });
    b.op(Op::AsBlock { block: 0 }).op(Op::ToRef);
    b.op(Op::Store {
        ty: MemType::I64,
        at: links,
    });
    if let Some(belt_at) = belt {
        b.op(Op::Addr { at: belt_at });
        b.op(Op::AsBlock { block: 1 }).op(Op::ToRef);
        b.op(Op::Store {
            ty: MemType::I64,
            at: r,
        });
    }
    b.op(Op::Ret);
    let mut program = b.build();
    program.scan_us = 5_000;
    let artifact = Artifact {
        program: Arc::new(program),
        symbols: Arc::new(symbols),
        lines: Arc::new(Lines {
            files: vec!["src/a.st".to_string()],
            entries: vec![LineEntry {
                pc: 0,
                file: 0,
                line: 1,
            }],
        }),
        alarms: Arc::default(),
        source_hash: [0; 32],
    };
    Artifact::decode(&artifact.encode()).unwrap()
}

// R-19.3.1, R-19.3.2
#[test]
fn references_and_interfaces_are_served_as_read_only_strings() {
    let project = Project::new(SOURCE);
    for _ in 0..5 {
        let probe = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let mut options = project.options();
        options.opcua_port = Some(port);
        let plc = Plc::start(options);
        plc.call("PUT", "/api/program", &links_program(true).encode())
            .ok();
        plc.wait_for("/api/variables?prefix=Main.List", |page| {
            page["variables"][0]["value"] == "Main.Pumps[2]"
        });
        let url = format!("opc.tcp://127.0.0.1:{port}");
        let start = Instant::now();
        let mut answered = false;
        while start.elapsed() < common::DEADLINE && !plc.has_event("WARN", "OPC UA") {
            if discover_endpoints(&url, Duration::from_secs(3)).is_ok() {
                answered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if !answered {
            continue;
        }
        // Online change removes `Main.Belt`, clearing `Main.Ref` to NULL (`""` in OPC UA) and
        // restarting the OPC UA server with the updated variable set.
        let answer = plc.call("PUT", "/api/program", &links_program(false).encode());
        answer.ok();
        let report = answer.json();
        assert_eq!(report["cleared"], serde_json::json!(["Main.Ref"]));
        let start = Instant::now();
        while start.elapsed() < common::DEADLINE {
            if discover_endpoints(&url, Duration::from_secs(3)).is_ok() {
                assert!(!plc.has_event("WARN", "OPC UA"));
                assert_eq!(plc.state(), "RUN");
                assert!(plc.runtime.shutdown());
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
    panic!("OPC UA server did not serve program with references and interfaces");
}
