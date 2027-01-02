//! Compiled online-change tests for interfaces (Step 3.2).
//! Every program here is compiled from Structured Text with `plc_lang::compile_tasks`.

mod common;

use std::thread;
use std::time::{Duration, Instant};

use common::{compile, compile_with, Project};
use plc_lang::{Limits, TaskSpec};
use serde_json::{json, Value as Json};

#[test]
fn block_gains_interface_survives_and_cast_succeeds() {
    let v1 = "
        INTERFACE Device
            METHOD Id : INT END_METHOD
        END_INTERFACE
        INTERFACE Heater
            METHOD Heat : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
            METHOD Id : INT Id := 1; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p : Pump;
            d : Device;
            h : Heater;
            InitDone : BOOL;
            Heated : INT;
        END_VAR
            IF NOT InitDone THEN
                d := p;
                InitDone := TRUE;
            END_IF;
            h ?= d;
            IF h <> NULL THEN
                Heated := h.Heat();
            END_IF;
        END_PROGRAM
    ";
    let v2 = "
        INTERFACE Device
            METHOD Id : INT END_METHOD
        END_INTERFACE
        INTERFACE Heater
            METHOD Heat : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device, Heater
            METHOD Id : INT Id := 1; END_METHOD
            METHOD Heat : INT Heat := 77; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p : Pump;
            d : Device;
            h : Heater;
            InitDone : BOOL;
            Heated : INT;
        END_VAR
            IF NOT InitDone THEN
                d := p;
                InitDone := TRUE;
            END_IF;
            h ?= d;
            IF h <> NULL THEN
                Heated := h.Heat();
            END_IF;
        END_PROGRAM
    ";

    let project = Project::new(v1);
    let plc = project.start();
    plc.wait_for("/api/variables?prefix=Main.InitDone", |p| {
        p["variables"][0]["value"] == true
    });
    assert_eq!(plc.variable("Main.d"), json!("Main.p"));
    assert_eq!(plc.variable("Main.h"), Json::Null);
    assert_eq!(plc.variable("Main.Heated"), 0);

    let answer = plc.call("PUT", "/api/program", &compile(v2).encode());
    answer.ok();
    let report = answer.json();
    assert_eq!(report["cleared"], json!([]));

    plc.wait_for("/api/variables?prefix=Main.Heated", |p| {
        p["variables"][0]["value"] == 77
    });
    assert_eq!(plc.variable("Main.d"), json!("Main.p"));
    assert_eq!(plc.variable("Main.h"), json!("Main.p"));
    assert_eq!(plc.state(), "RUN");
    assert!(plc.runtime.shutdown());
}

#[test]
fn block_loses_interface_becomes_null() {
    let v1 = "
        INTERFACE Device
            METHOD Tick : INT END_METHOD
        END_INTERFACE
        INTERFACE Heater
            METHOD Heat : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device, Heater
        VAR n : INT; END_VAR
            METHOD Tick : INT n := n + 1; Tick := n; END_METHOD
            METHOD Heat : INT Heat := 50; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p : Pump;
            d : Device;
            h : Heater;
            InitDone : BOOL;
            Count : INT;
        END_VAR
            IF NOT InitDone THEN
                d := p;
                h := p;
                InitDone := TRUE;
            END_IF;
            Count := d.Tick();
        END_PROGRAM
    ";
    let v2 = "
        INTERFACE Device
            METHOD Tick : INT END_METHOD
        END_INTERFACE
        INTERFACE Heater
            METHOD Heat : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR n : INT; END_VAR
            METHOD Tick : INT n := n + 1; Tick := n; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p : Pump;
            d : Device;
            h : Heater;
            InitDone : BOOL;
            Count : INT;
        END_VAR
            IF NOT InitDone THEN
                d := p;
                InitDone := TRUE;
            END_IF;
            Count := d.Tick();
        END_PROGRAM
    ";

    let project = Project::new(v1);
    let plc = project.start();
    plc.wait_for("/api/variables?prefix=Main.InitDone", |p| {
        p["variables"][0]["value"] == true
    });
    assert_eq!(plc.variable("Main.d"), json!("Main.p"));
    assert_eq!(plc.variable("Main.h"), json!("Main.p"));

    let answer = plc.call("PUT", "/api/program", &compile(v2).encode());
    answer.ok();
    let report = answer.json();
    assert_eq!(report["cleared"], json!(["Main.h"]));

    assert_eq!(plc.variable("Main.h"), Json::Null);
    assert_eq!(plc.variable("Main.d"), json!("Main.p"));
    let before = plc.variable("Main.Count").as_i64().unwrap();
    plc.wait_for("/api/variables?prefix=Main.Count", |p| {
        p["variables"][0]["value"].as_i64().unwrap() > before
    });
    assert_eq!(plc.state(), "RUN");
    assert!(plc.runtime.shutdown());
}

#[test]
fn interface_renamed_becomes_null_cleanly() {
    let v1 = "
        INTERFACE Device
            METHOD Id : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR Keep : INT := 12; END_VAR
            METHOD Id : INT Id := Keep; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p : Pump;
            d : Device;
            InitDone : BOOL;
        END_VAR
            IF NOT InitDone THEN
                d := p;
                InitDone := TRUE;
            END_IF;
        END_PROGRAM
    ";
    let v2 = "
        INTERFACE Actuator
            METHOD Id : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Actuator
        VAR Keep : INT := 12; END_VAR
            METHOD Id : INT Id := Keep; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p : Pump;
            d : Actuator;
            InitDone : BOOL;
        END_VAR
            IF NOT InitDone THEN
                d := p;
                InitDone := TRUE;
            END_IF;
        END_PROGRAM
    ";

    let project = Project::new(v1);
    let plc = project.start();
    plc.wait_for("/api/variables?prefix=Main.InitDone", |p| {
        p["variables"][0]["value"] == true
    });
    assert_eq!(plc.variable("Main.d"), json!("Main.p"));
    plc.put("/api/variables/Main.p.Keep", json!({ "value": 99 }))
        .ok();

    let answer = plc.call("PUT", "/api/program", &compile(v2).encode());
    answer.ok();

    assert_eq!(plc.variable("Main.d"), Json::Null);
    assert_eq!(plc.variable("Main.p.Keep"), 99);
    assert_eq!(plc.state(), "RUN");
    assert!(plc.runtime.shutdown());
}

#[test]
fn target_instance_moves_in_memory_and_interface_repoints() {
    let v1 = "
        INTERFACE Device
            METHOD Tick : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR n : INT; END_VAR
            METHOD Tick : INT
                n := n + 1;
                Tick := n;
            END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p : Pump;
            d : Device;
            InitDone : BOOL;
            Step : BOOL;
            Last : INT;
        END_VAR
            IF NOT InitDone THEN
                d := p;
                InitDone := TRUE;
            END_IF;
            IF Step THEN
                Last := d.Tick();
                Step := FALSE;
            END_IF;
        END_PROGRAM
    ";
    let v2 = "
        INTERFACE Device
            METHOD Tick : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR n : INT; END_VAR
            METHOD Tick : INT
                n := n + 1;
                Tick := n;
            END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            Pad : ARRAY[1..64] OF DINT;
            p : Pump;
            d : Device;
            InitDone : BOOL;
            Step : BOOL;
            Last : INT;
        END_VAR
            IF NOT InitDone THEN
                d := p;
                InitDone := TRUE;
            END_IF;
            IF Step THEN
                Last := d.Tick();
                Step := FALSE;
            END_IF;
        END_PROGRAM
    ";

    let project = Project::new(v1);
    let plc = project.start();
    plc.wait_for("/api/variables?prefix=Main.InitDone", |p| {
        p["variables"][0]["value"] == true
    });
    plc.put("/api/variables/Main.Step", json!({ "value": true }))
        .ok();
    plc.wait_for("/api/variables?prefix=Main.Last", |p| {
        p["variables"][0]["value"] == 1
    });
    assert_eq!(plc.variable("Main.p.n"), 1);
    assert_eq!(plc.variable("Main.d"), json!("Main.p"));

    let answer = plc.call("PUT", "/api/program", &compile(v2).encode());
    answer.ok();
    assert_eq!(answer.json()["cleared"], json!([]));
    assert_eq!(plc.variable("Main.d"), json!("Main.p"));
    assert_eq!(plc.variable("Main.p.n"), 1);

    plc.put("/api/variables/Main.Step", json!({ "value": true }))
        .ok();
    plc.wait_for("/api/variables?prefix=Main.Last", |p| {
        p["variables"][0]["value"] == 2
    });
    assert_eq!(plc.variable("Main.p.n"), 2);
    assert_eq!(plc.state(), "RUN");
    assert!(plc.runtime.shutdown());
}

#[test]
fn target_instance_removed_becomes_null_and_calling_faults_f0006() {
    let v1 = "
        INTERFACE Device
            METHOD Tick : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR n : INT; END_VAR
            METHOD Tick : INT n := n + 1; Tick := n; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p1, p2 : Pump;
            d : Device;
            InitDone : BOOL;
            CallNow : BOOL;
        END_VAR
            IF NOT InitDone THEN
                d := p2;
                InitDone := TRUE;
            END_IF;
            IF CallNow THEN
                d.Tick();
            END_IF;
        END_PROGRAM
    ";
    let v2 = "
        INTERFACE Device
            METHOD Tick : INT END_METHOD
        END_INTERFACE
        FUNCTION_BLOCK Pump IMPLEMENTS Device
        VAR n : INT; END_VAR
            METHOD Tick : INT n := n + 1; Tick := n; END_METHOD
        END_FUNCTION_BLOCK
        PROGRAM Main
        VAR
            p1 : Pump;
            d : Device;
            InitDone : BOOL;
            CallNow : BOOL;
        END_VAR
            IF NOT InitDone THEN
                d := p1;
                InitDone := TRUE;
            END_IF;
            IF CallNow THEN
                d.Tick();
            END_IF;
        END_PROGRAM
    ";

    let project = Project::new(v1);
    let plc = project.start();
    plc.wait_for("/api/variables?prefix=Main.InitDone", |p| {
        p["variables"][0]["value"] == true
    });
    assert_eq!(plc.variable("Main.d"), json!("Main.p2"));

    let answer = plc.call("PUT", "/api/program", &compile(v2).encode());
    answer.ok();
    assert_eq!(answer.json()["cleared"], json!(["Main.d"]));
    assert_eq!(plc.variable("Main.d"), Json::Null);
    assert_eq!(plc.state(), "RUN");

    plc.put("/api/variables/Main.CallNow", json!({ "value": true }))
        .ok();
    let status = plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    let fault_text = status["fault"].to_string();
    assert!(
        fault_text.contains("F0006"),
        "expected F0006 fault, got {status}"
    );
    assert!(plc.runtime.shutdown());
}

#[test]
fn slow_task_paused_with_interface_in_frame_survives_online_change() {
    let tasks = [
        TaskSpec {
            name: "fast".to_string(),
            every_scans: 1,
            programs: vec!["Fast".to_string()],
        },
        TaskSpec {
            name: "slow".to_string(),
            every_scans: 50,
            programs: vec!["Slow".to_string()],
        },
    ];
    let limits = Limits {
        scan_us: 5_000,
        steps_per_slice: 200,
        ..Limits::default()
    };

    let make_src = |pad: &str, has_p1: bool| {
        let p1_decl = if has_p1 {
            "P1 : Pump;\nDev : Device := P1;"
        } else {
            "Dev : Device;"
        };
        format!(
            "
            INTERFACE Device
                METHOD Tick : DINT END_METHOD
            END_INTERFACE
            FUNCTION_BLOCK Pump IMPLEMENTS Device
            VAR n : DINT; END_VAR
                METHOD Tick : DINT
                    n := n + 1;
                    Tick := n;
                END_METHOD
            END_FUNCTION_BLOCK
            FUNCTION RunSlow : DINT
            VAR_INPUT
                d : Device;
                iters : DINT;
            END_VAR
            VAR
                i : DINT;
            END_VAR
                i := 0;
                WHILE i < iters DO
                    i := i + 1;
                END_WHILE;
                IF d <> NULL THEN
                    RunSlow := d.Tick();
                ELSE
                    RunSlow := -1;
                END_IF;
            END_FUNCTION
            VAR_GLOBAL
                {pad}
                {p1_decl}
                FastCount : DINT;
                SlowResult : DINT;
                Done : BOOL;
            END_VAR
            PROGRAM Fast
                %QX0.0 := TRUE;
                FastCount := FastCount + 1;
            END_PROGRAM
            PROGRAM Slow
                IF NOT Done THEN
                    SlowResult := RunSlow(Dev, 600);
                    Done := TRUE;
                END_IF;
            END_PROGRAM
            "
        )
    };

    let v1_src = make_src("", true);
    let v2_src = make_src("Pad : ARRAY[1..32] OF DINT;", true);
    let v3_src = make_src("Pad : ARRAY[1..32] OF DINT;", false);

    let project = Project::new("PROGRAM Main END_PROGRAM");
    let plc = project.start();
    plc.call(
        "PUT",
        "/api/program",
        &compile_with(&v1_src, &limits, &tasks).encode(),
    )
    .ok();

    // Wait until the slow task is paused mid-run (holding `d : Device` in `RunSlow`'s call frame).
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());
    assert_eq!(plc.variable("Done"), false);

    // Part 1: Online change moves `P1` in memory while `slow` is paused with `d` in its frame.
    let v2_bytes = compile_with(&v2_src, &limits, &tasks).encode();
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
    assert_eq!(report["cleared"], json!([]));
    assert_eq!(plc.variable("Done"), true);
    assert_eq!(plc.variable("SlowResult"), 1);
    assert_eq!(plc.variable("Dev"), json!("P1"));
    assert_eq!(plc.variable("P1.n"), 1);

    // Trigger another run of `slow` on v2 to verify the re-pointed `Dev` works after the change.
    plc.put("/api/variables/Done", json!({ "value": false }))
        .ok();
    plc.wait_for("/api/variables?prefix=SlowResult", |p| {
        p["variables"][0]["value"] == 2
    });
    assert_eq!(plc.variable("P1.n"), 2);

    // Part 2: Online change removes `P1` while `slow` is paused again -> `Dev` becomes NULL.
    plc.put("/api/variables/Done", json!({ "value": false }))
        .ok();
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());

    let v3_bytes = compile_with(&v3_src, &limits, &tasks).encode();
    let report = thread::scope(|scope| {
        let upload = scope.spawn(|| plc.call("PUT", "/api/program", &v3_bytes));
        let answer = upload.join().unwrap();
        answer.ok();
        answer.json()
    });
    assert_eq!(report["cleared"], json!(["Dev"]));
    assert_eq!(plc.variable("Dev"), Json::Null);

    // Trigger `slow` once more on v3: `Dev` is NULL so `RunSlow` takes the NULL branch cleanly.
    plc.put("/api/variables/Done", json!({ "value": false }))
        .ok();
    plc.wait_for("/api/variables?prefix=SlowResult", |p| {
        p["variables"][0]["value"] == -1
    });
    assert_eq!(plc.state(), "RUN");
    assert!(plc.runtime.shutdown());
}
