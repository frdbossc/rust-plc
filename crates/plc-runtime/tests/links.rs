//! References and interfaces on a running PLC: HTTP and MCP show a path, and nobody can write one.
//! The program is made by hand, because the compiler doesn't know them yet.

#[path = "../../plc-vm/tests/vm/builder.rs"]
#[allow(dead_code)]
mod builder;
mod common;
#[path = "../../plc-vm/tests/vm/names.rs"]
#[allow(dead_code)]
mod names;

use std::sync::Arc;

use builder::Builder;
use common::{Project, SOURCE};
use names::{Names, NONE};
use plc_runtime::mcp;
use plc_vm::memory::DATA_START;
use plc_vm::{Artifact, Elementary, Kind, LineEntry, Lines, MemType, Op, TypeDef};
use serde_json::{json, Value as Json};

/// `Main.List[1]` points to `Main.Pumps[2]`, and `Main.List[2]` to nothing.
fn program() -> Artifact {
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let pump = n.structure("Pump", Kind::Block, &[("Speed", int, NONE)]);
    let pumps = n.array(&[(1, 2)], pump);
    let list = n.array(&[(1, 2)], device);
    let first = n.var("Pumps", pumps, NONE);
    let links = n.var("List", list, NONE);
    n.number(pump, &[device]);
    let size = n.end - DATA_START;
    let symbols = n.build();
    let mut b = Builder::new();
    b.var(&vec![0; size as usize]);
    b.block_info(2, &[device.0 as u16, pump.0 as u16]);
    b.op(Op::Addr { at: first + 2 });
    b.op(Op::AsBlock { block: 0 }).op(Op::ToRef);
    b.op(Op::Store {
        ty: MemType::I64,
        at: links,
    });
    b.op(Op::Ret);
    let mut program = b.build();
    // That of the project.
    program.scan_us = 5_000;
    Artifact {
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
    }
}

// R-19.3.1, R-19.3.2
#[test]
fn http_and_mcp_show_a_path_and_refuse_a_write() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    plc.call("PUT", "/api/program", &program().encode()).ok();
    plc.wait_for("/api/variables?prefix=Main.List", |page| {
        page["variables"][0]["value"] == "Main.Pumps[2]"
    });
    let page = plc.get("/api/variables?prefix=Main.List");
    let shown = json!([
        { "name": "Main.List[1]", "type": "Device", "value": "Main.Pumps[2]", "retain": false },
        { "name": "Main.List[2]", "type": "Device", "value": null, "retain": false },
    ]);
    assert_eq!(page["variables"], shown);

    let text =
        "Main.List[1] is Device and takes nothing from outside: only the program can write it";
    for value in [json!("Main.Pumps[1]"), Json::Null, json!(0), json!("")] {
        let body = json!({ "value": value });
        let answer = plc.put("/api/variables/Main.List%5B1%5D", body);
        assert!(answer.refused(409).contains(text), "{value}");

        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
            "name": "plc_write_variable",
            "arguments": { "name": "Main.List[1]", "value": value },
        } });
        let service = plc.runtime.service();
        let answer = mcp::handle(service, call.to_string().as_bytes(), || false).unwrap();
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        let told = answer["result"]["content"][0]["text"].as_str().unwrap();
        assert!(told.contains(text), "{told}");
    }
    assert_eq!(
        plc.get("/api/variables?prefix=Main.List")["variables"],
        shown
    );
    assert_eq!(plc.state(), "RUN");
}
