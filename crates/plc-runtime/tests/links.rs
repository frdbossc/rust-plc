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
use std::thread;
use std::time::{Duration, Instant};

use builder::Builder;
use common::{Project, SOURCE};
use names::{Names, NONE};
use plc_runtime::mcp;
use plc_vm::memory::{DATA_START, OUTPUT_BYTES};
use plc_vm::{
    Artifact, Cmp, Elementary, IntType, Kind, LineEntry, Lines, MemType, Op, TaskInfo, TypeDef,
};
use serde_json::{json, Value as Json};

/// `Main.List[1]` points to `Main.Pumps[2]`, `Main.List[2]` to nothing, `Main.Ref` to
/// `Main.Pumps[1].Speed`, and `Main.NullRef` to nothing.
fn program() -> Artifact {
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    let to_int = n.add(TypeDef::Reference { to: int });
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let pump = n.structure("Pump", Kind::Block, &[("Speed", int, NONE)]);
    let pumps = n.array(&[(1, 2)], pump);
    let list = n.array(&[(1, 2)], device);
    let first = n.var("Pumps", pumps, NONE);
    let links = n.var("List", list, NONE);
    let r = n.var("Ref", to_int, NONE);
    let _null_r = n.var("NullRef", to_int, NONE);
    n.number(pump, &[device]);
    n.number(int, &[]);
    let size = n.end - DATA_START;
    let symbols = n.build();
    let mut b = Builder::new();
    b.var(&vec![0; size as usize]);
    b.block_info(2, &[device.0 as u16, pump.0 as u16]);
    b.block_info(2, &[int.0 as u16]);
    b.op(Op::Addr { at: first + 2 });
    b.op(Op::AsBlock { block: 0 }).op(Op::ToRef);
    b.op(Op::Store {
        ty: MemType::I64,
        at: links,
    });
    b.op(Op::Addr { at: first });
    b.op(Op::AsBlock { block: 1 }).op(Op::ToRef);
    b.op(Op::Store {
        ty: MemType::I64,
        at: r,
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

fn mcp_tool(
    service: &plc_runtime::service::Service,
    name: &str,
    arguments: Json,
) -> (String, bool) {
    let call = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": name, "arguments": arguments },
    });
    let answer = mcp::handle(service, call.to_string().as_bytes(), || false).unwrap();
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_string();
    (text, result["isError"].as_bool().unwrap())
}

// R-19.3.1, R-19.3.2
#[test]
fn http_and_mcp_show_a_path_and_refuse_a_write() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let service = plc.runtime.service();
    plc.call("PUT", "/api/program", &program().encode()).ok();
    plc.wait_for("/api/variables?prefix=Main.List", |page| {
        page["variables"][0]["value"] == "Main.Pumps[2]"
    });
    let shown_list = json!([
        { "name": "Main.List[1]", "type": "Device", "value": "Main.Pumps[2]", "retain": false },
        { "name": "Main.List[2]", "type": "Device", "value": null, "retain": false },
    ]);
    assert_eq!(
        plc.get("/api/variables?prefix=Main.List")["variables"],
        shown_list
    );
    assert_eq!(plc.variable("Main.Ref"), json!("Main.Pumps[1].Speed"));
    assert_eq!(plc.variable("Main.NullRef"), Json::Null);

    // MCP `plc_variables` shows paths and `null` for both interfaces and references.
    let (text, is_error) = mcp_tool(service, "plc_variables", json!({ "prefix": "Main.List" }));
    assert!(!is_error, "{text}");
    let listed: Json = serde_json::from_str(&text).unwrap();
    assert_eq!(listed["variables"], shown_list);

    let (text, is_error) = mcp_tool(service, "plc_variables", json!({ "prefix": "Main.Ref" }));
    assert!(!is_error, "{text}");
    let listed: Json = serde_json::from_str(&text).unwrap();
    assert_eq!(
        listed["variables"],
        json!([
            { "name": "Main.Ref", "type": "REF_TO INT", "value": "Main.Pumps[1].Speed", "retain": false }
        ])
    );

    let (text, is_error) = mcp_tool(
        service,
        "plc_variables",
        json!({ "prefix": "Main.NullRef" }),
    );
    assert!(!is_error, "{text}");
    let listed: Json = serde_json::from_str(&text).unwrap();
    assert_eq!(
        listed["variables"],
        json!([
            { "name": "Main.NullRef", "type": "REF_TO INT", "value": null, "retain": false }
        ])
    );

    // Neither HTTP nor MCP can write an interface or a reference.
    for (path, url_path, ty) in [
        ("Main.List[1]", "/api/variables/Main.List%5B1%5D", "Device"),
        ("Main.Ref", "/api/variables/Main.Ref", "REF_TO INT"),
    ] {
        let text =
            format!("{path} is {ty} and takes nothing from outside: only the program can write it");
        for value in [json!("Main.Pumps[1]"), Json::Null, json!(0), json!("")] {
            let answer = plc.put(url_path, json!({ "value": value }));
            assert!(answer.refused(409).contains(&text), "{path} {value}");

            let (told, is_error) = mcp_tool(
                service,
                "plc_write_variable",
                json!({ "name": path, "value": value }),
            );
            assert!(is_error, "{path} {value}: {told}");
            assert!(told.contains(&text), "{path} {value}: {told}");
        }
    }
    assert_eq!(
        plc.get("/api/variables?prefix=Main.List")["variables"],
        shown_list
    );
    assert_eq!(plc.variable("Main.Ref"), json!("Main.Pumps[1].Speed"));
    assert_eq!(plc.state(), "RUN");
}

/// Two-task program (`fast` every 1 scan, `slow` every `slow_every` scans) with references and
/// interfaces. `fast` drives `%QX0.0 := TRUE` and counts scans. `slow` assigns `Main.Link` to
/// `Main.Pumps[2]` and (when `has_belt`) `Main.Ref` to `Main.Belt.Speed`, keeps a deref'd
/// reference in slot 0 and a copy of `Main.Link` in its frame across a multi-scan loop, and at
/// the end writes `77` through the deref'd reference and sets `Main.Done := 1`.
fn slow_links_program(extra: u32, has_belt: bool, loop_iters: i32, slow_every: u32) -> Artifact {
    let mut n = Names::new();
    let dint = n.elementary(Elementary::Dint);
    let to_dint = n.add(TypeDef::Reference { to: dint });
    let device = n.add(TypeDef::Interface {
        name: "Device".to_string(),
    });
    let pump = n.structure("Pump", Kind::Block, &[("Speed", dint, NONE)]);
    let pumps = n.array(&[(1, 2)], pump);
    for i in 0..extra {
        n.var(&format!("Extra{i}"), dint, NONE);
    }
    let fast_count = n.var("FastCount", dint, NONE);
    let pumps_at = n.var("Pumps", pumps, NONE);
    let belt_at = has_belt.then(|| n.var("Belt", pump, NONE));
    let link_at = n.var("Link", device, NONE);
    let ref_at = n.var("Ref", to_dint, NONE);
    let progress_at = n.var("Progress", dint, NONE);
    let done_at = n.var("Done", dint, NONE);
    let i_at = n.var("LoopIdx", dint, NONE);
    n.number(dint, &[]);
    n.number(pump, &[device]);
    let size = n.end - DATA_START;
    let symbols = n.build();

    let mut b = Builder::new();
    b.var(&vec![0; size as usize]);
    b.block_info(4, &[dint.0 as u16]);
    b.block_info(4, &[device.0 as u16, pump.0 as u16]);

    // Function 0: Fast task — turns %QX0.0 ON and increments Main.FastCount.
    b.op(Op::PushB { value: true })
        .op(Op::Store {
            ty: MemType::Bool,
            at: 96,
        })
        .op(Op::Load {
            ty: MemType::I32,
            at: fast_count,
        })
        .op(Op::PushI { value: 1 })
        .op(Op::Add { ty: IntType::I32 })
        .op(Op::Store {
            ty: MemType::I32,
            at: fast_count,
        })
        .op(Op::Ret);
    let fast_fn = b.function("Fast", 0);

    // Function 1: Slow task — runs only if Done == 0.
    let end = b.label();
    b.op(Op::Load {
        ty: MemType::I32,
        at: done_at,
    })
    .op(Op::IToB)
    .op(Op::JumpT { to: end });

    // Main.Link := Main.Pumps[2]
    b.op(Op::Addr { at: pumps_at + 4 })
        .op(Op::AsBlock { block: 1 })
        .op(Op::ToRef)
        .op(Op::Store {
            ty: MemType::I64,
            at: link_at,
        });
    // Store a copy of Main.Link in the slow task's frame.
    b.op(Op::Load {
        ty: MemType::I64,
        at: link_at,
    })
    .op(Op::StoreFrame {
        ty: MemType::I64,
        offset: 8,
    });

    if let Some(belt) = belt_at {
        // Main.Ref := REF(Main.Belt.Speed)
        b.op(Op::Addr { at: belt })
            .op(Op::AsBlock { block: 0 })
            .op(Op::ToRef)
            .op(Op::Store {
                ty: MemType::I64,
                at: ref_at,
            });
        // Hold deref'd reference in ref slot 0 across the whole loop.
        b.op(Op::Load {
            ty: MemType::I64,
            at: ref_at,
        })
        .op(Op::Deref { kind: 0, len: 4 })
        .op(Op::RefSet { slot: 0 });
        b.reference(4);
    }

    // Loop `loop_iters` times with a statement mark so the slow task yields between scans.
    b.op(Op::PushI { value: 0 }).op(Op::Store {
        ty: MemType::I32,
        at: i_at,
    });
    let loop_head = b.here();
    b.mark();
    b.op(Op::Load {
        ty: MemType::I32,
        at: i_at,
    })
    .op(Op::PushI { value: loop_iters })
    .op(Op::CmpI {
        cmp: Cmp::Lt,
        unsigned: false,
    });
    let loop_done = b.label();
    b.op(Op::JumpF { to: loop_done });
    b.op(Op::Load {
        ty: MemType::I32,
        at: i_at,
    })
    .op(Op::PushI { value: 1 })
    .op(Op::Add { ty: IntType::I32 })
    .op(Op::Store {
        ty: MemType::I32,
        at: i_at,
    });
    b.op(Op::Load {
        ty: MemType::I32,
        at: progress_at,
    })
    .op(Op::PushI { value: 1 })
    .op(Op::Add { ty: IntType::I32 })
    .op(Op::Store {
        ty: MemType::I32,
        at: progress_at,
    });
    b.op(Op::Jump { to: loop_head });
    b.place(loop_done);

    if belt_at.is_some() {
        // Write 77 through the deref'd reference held across the loop.
        b.op(Op::PushI { value: 77 })
            .op(Op::RefGet { slot: 0 })
            .op(Op::StoreAt { ty: MemType::I32 });
    }
    // Also verify the interface copy in the frame is still valid by dereferencing and reading it.
    b.op(Op::LoadFrame {
        ty: MemType::I64,
        offset: 8,
    })
    .op(Op::Deref {
        kind: device.0 as u16,
        len: 4,
    })
    .op(Op::LoadAt { ty: MemType::I32 })
    .op(Op::Drop);

    b.op(Op::PushI { value: 1 }).op(Op::Store {
        ty: MemType::I32,
        at: done_at,
    });
    b.place(end);
    b.op(Op::Ret);
    let slow_fn = b.function("Slow", 0);

    let tasks = vec![
        TaskInfo {
            name: "fast".to_string(),
            every: 1,
            programs: Box::new([fast_fn]),
            written: [0xFF; OUTPUT_BYTES],
            frames: 64,
            refs: 0,
        },
        TaskInfo {
            name: "slow".to_string(),
            every: slow_every,
            programs: Box::new([slow_fn]),
            written: [0; OUTPUT_BYTES],
            frames: 256,
            refs: u32::from(has_belt),
        },
    ];
    let program = b.build_tasks(5_000, 100_000, 200, tasks);
    let artifact = Artifact {
        program: Arc::new(program),
        symbols: Arc::new(symbols),
        lines: Arc::new(Lines {
            files: vec!["src/slow.st".to_string()],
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

// R-16.7.1, R-19.4.1
#[test]
fn slow_task_with_links_waits_for_online_change_and_stop_drops_it_at_once() {
    let project = Project::new(SOURCE);
    let plc = project.start();

    // 1. Online change arrives while slow task is mid-run holding references/interfaces:
    //    waits for slow task to finish, translates Main.Link, clears Main.Ref, loses no values.
    let v1 = slow_links_program(0, true, 600, 100);
    let v2 = slow_links_program(5, false, 600, 100);
    plc.call("PUT", "/api/program", &v1.encode()).ok();
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());
    assert_eq!(plc.variable("Main.Done"), 0);

    let v2_bytes = v2.encode();
    let mut saw_waiting = false;
    let report = thread::scope(|scope| {
        let upload = scope.spawn(|| plc.call("PUT", "/api/program", &v2_bytes));
        let start = Instant::now();
        while !upload.is_finished() {
            let s = plc.get("/api/status");
            if let Some(ch) = s["change"].as_object() {
                assert_eq!(ch["waits_for"], json!(["slow"]));
                saw_waiting = true;
            }
            assert!(start.elapsed() < common::DEADLINE);
            thread::sleep(Duration::from_millis(10));
        }
        let answer = upload.join().unwrap();
        answer.ok();
        answer.json()
    });
    assert!(saw_waiting, "expected online change to wait for slow task");
    assert_eq!(report["cleared"], json!(["Main.Ref"]));
    assert_eq!(plc.variable("Main.Done"), 1);
    assert_eq!(plc.variable("Main.Progress"), 600);
    assert_eq!(plc.variable("Main.Link"), json!("Main.Pumps[2]"));
    assert_eq!(plc.variable("Main.Ref"), Json::Null);

    // 2. STOP arrives while slow task is open and an online change is waiting:
    //    drops the open run at once, outputs go off, and the waiting change proceeds immediately.
    let v_long = slow_links_program(0, true, 200_000, 400);
    plc.command("stop").ok();
    plc.call("PUT", "/api/program", &v_long.encode()).ok();
    plc.put("/api/variables/Main.Done", json!({ "value": 0 }))
        .ok();
    plc.put("/api/variables/Main.Progress", json!({ "value": 0 }))
        .ok();
    plc.command("start").ok();
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());
    plc.wait_for("/api/io", |io| io["dq"][0] == 1);
    assert_eq!(plc.variable("Main.Done"), 0);

    let v2_bytes = v2.encode();
    let report = thread::scope(|scope| {
        let upload = scope.spawn(|| plc.call("PUT", "/api/program", &v2_bytes));
        plc.wait_for("/api/status", |s| {
            s["change"]["waits_for"] == json!(["slow"])
        });
        plc.command("stop").ok();
        let answer = upload.join().unwrap();
        answer.ok();
        answer.json()
    });
    assert_eq!(report["cleared"], json!(["Main.Ref"]));
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "STOP");
    assert_eq!(status["change"], Json::Null);
    assert_eq!(status["program"]["crc"], v2.program.id);
    assert_eq!(plc.get("/api/io")["dq"][0], 0);
    assert_eq!(plc.variable("Main.Done"), 0);
    assert_eq!(plc.variable("Main.Link"), json!("Main.Pumps[2]"));
    assert_eq!(plc.variable("Main.Ref"), Json::Null);
    assert!(plc.runtime.shutdown());
}
