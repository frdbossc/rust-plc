//! Which program runs, the online change, and what happens when the program fails.

mod common;

use std::fs;

use common::{compile, Plc, Project, ENDLESS, OFF, SOURCE};
use plc_vm::Artifact;
use serde_json::{json, Value as Json};

fn put_program(plc: &Plc, artifact: &Artifact) -> common::Answer {
    plc.call("PUT", "/api/program", &artifact.encode())
}

fn count_a_part(plc: &Plc) {
    plc.set_inputs(json!({ "%IX0.1": true }));
    plc.set_inputs(json!({ "%IX0.1": false }));
}

#[test]
fn another_source_gives_another_behaviour() {
    let output = |source: &str| {
        let project = Project::new(source);
        let plc = project.start();
        plc.set_inputs(json!({ "%IX0.0": true }));
        plc.get("/api/io")["dq"][0].clone()
    };
    assert_eq!(output("%QX0.0 := %IX0.0;"), 1);
    assert_eq!(output("%QX0.0 := NOT %IX0.0;"), 0);
}

#[test]
fn a_program_that_is_missing_old_or_damaged_does_not_start() {
    let project = Project::new(SOURCE);
    let plcb = project.path().join("build/program.plcb");
    let error = || {
        let error = plc_runtime::Runtime::start(project.options())
            .err()
            .unwrap();
        assert!(error.contains("plcctl build"), "{error}");
        error
    };
    let whole = "is not made from the files in src";
    project.write("src/main.st", format!("{SOURCE} ").as_bytes());
    assert!(error().contains(whole));
    project.write("src/main.st", SOURCE.as_bytes());
    // So does a build for other limits.
    let machine = fs::read_to_string(project.path().join("machine.toml")).unwrap();
    for (limit, expected) in [
        (
            "steps_per_scan = 5000",
            "is made for 1000000 steps in a scan, and machine.toml has 5000",
        ),
        (
            "memory_kib = 64",
            "needs 98 KiB of memory, and memory_kib of machine.toml is 64",
        ),
    ] {
        if limit.starts_with("memory") {
            project.build("VAR a : ARRAY[1..100000] OF BYTE; END_VAR a[1] := 1;");
        }
        project.write(
            "machine.toml",
            format!("{machine}\n[limits]\n{limit}\n").as_bytes(),
        );
        assert!(error().contains(expected), "{}", error());
    }
    project.write("machine.toml", machine.as_bytes());
    project.build(SOURCE);
    // Another file is another program too.
    project.write("src/more.st", b"");
    assert!(error().contains(whole));
    fs::remove_file(project.path().join("src/more.st")).unwrap();

    let mut bytes = fs::read(&plcb).unwrap();
    bytes[50] ^= 1;
    fs::write(&plcb, bytes).unwrap();
    assert!(error().contains("damaged"));
    // As phase 1 wrote it.
    fs::write(&plcb, b"PLCB\x01\x00 and so on").unwrap();
    assert!(error().contains("the file has format 1"));
    fs::remove_file(&plcb).unwrap();
    assert!(error().contains("does not exist"));
}

// R-14.2.8
#[test]
fn an_online_change_keeps_what_is_the_same_and_tells_about_the_rest() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    count_a_part(&plc);
    count_a_part(&plc);
    assert_eq!(plc.variable("Main.Count"), 2);

    let changed = SOURCE
        .replace("Count + 1", "Count + 10")
        .replace("Half : REAL;", "Before, After : DINT; Half : LREAL;")
        .replace("Enable : BOOL;", "");
    let changed = compile(&changed);
    let expected = json!({
        "crc": changed.program.id,
        "kept": 3,
        "new": ["Main.Before", "Main.After"],
        "lost": ["Main.Enable"],
        "retyped": [{ "name": "Main.Half", "old": "REAL", "new": "LREAL" }],
        "cleared": [],
        "left_out": 0,
    });
    // The plan tells the same as the change, and changes nothing.
    let before = plc.get("/api/status")["program"].clone();
    let plan = plc.call("POST", "/api/program/plan", &changed.encode());
    plan.ok();
    assert_eq!(plan.json(), expected);
    assert_eq!(plc.get("/api/status")["program"], before);

    let answer = put_program(&plc, &changed);
    answer.ok();
    assert_eq!(answer.json(), expected);
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "RUN");
    assert_eq!(status["program"]["crc"], changed.program.id);
    assert_eq!(plc.variable("Main.Count"), 2);
    count_a_part(&plc);
    assert_eq!(plc.variable("Main.Count"), 12);
    let text = "3 values kept, 2 new (Main.Before, Main.After), 1 lost (Main.Enable), 1 with \
                another type (Main.Half)";
    assert!(plc.has_event("INFO", text));
    // The same program again changes nothing.
    put_program(&plc, &changed).ok();
    assert_eq!(plc.variable("Main.Count"), 12);
}

#[test]
fn a_file_that_is_no_program_is_refused() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let before = plc.get("/api/status")["program"].clone();
    let mut damaged = compile(SOURCE).encode();
    damaged[40] ^= 1;
    for (method, path) in [("PUT", "/api/program"), ("POST", "/api/program/plan")] {
        plc.call(method, path, &damaged).refused(422);
        plc.call(method, path, b"").refused(422);
        let text = plc.call(method, path, b"PLCB\x01\x00").refused(422);
        assert!(text.contains("format 1"), "{text}");
    }
    assert_eq!(plc.get("/api/status")["program"], before);
}

/// A timer runs, a counter counts each scan, and an output is on. New variables come in front of
/// them.
#[test]
fn many_changes_of_a_running_plc() {
    let source = |extra: usize| {
        let more: String = (0..extra).map(|n| format!("x{n} : LINT; ")).collect();
        format!(
            "VAR {more} Scans : LINT; t : TON; Wrong : BOOL; END_VAR
             Scans := Scans + 1; t(IN := TRUE, PT := T#1h); %QX0.0 := TRUE;
             IF t.ET <> TIME() THEN Wrong := TRUE; END_IF;"
        )
    };
    let programs: Vec<_> = (0..8).map(|n| compile(&source(n * 5 % 8))).collect();
    let project = Project::new(&source(0));
    let plc = project.start();
    let scans = || -> i64 {
        let value: Json = plc.variable("Main.Scans");
        value.as_str().unwrap().parse().unwrap()
    };
    let mut last = 0;
    for round in 0..200 {
        put_program(&plc, &programs[round % 8]).ok();
        let now = scans();
        assert!(now > last, "{now} after {last}");
        last = now;
        assert_eq!(plc.variable("Main.Wrong"), false, "round {round}");
        assert_eq!(plc.get("/api/io")["dq"][0], 1);
    }
    assert_eq!(plc.state(), "RUN");
    assert!(plc.runtime.shutdown());
}

#[test]
fn a_program_error_is_a_fault_with_outputs_off() {
    let project = Project::new(ENDLESS);
    let mut options = project.options();
    options.start = plc_runtime::state::State::Stop;
    let plc = Plc::start(options);
    plc.put("/api/forces/QX1.0", json!({ "value": true })).ok();
    plc.command("start").ok();

    // It fails in the scan that starts it, so nobody ever sees RUN or an output.
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "FAULT");
    assert_eq!(status["fault"]["code"], 1);
    let message = status["fault"]["message"].as_str().unwrap();
    let place = "F0004: the program took too many steps in one scan, at src/main.st:2 in Main";
    assert!(message.contains(place), "{message}");
    assert_eq!(plc.get("/api/io")["dq"], json!(OFF));
    assert!(plc.has_event("FAULT", "too many steps"));

    let trace = plc.wait_for("/api/trace", |t| t["frozen"] == true);
    let samples = trace["samples"].as_array().unwrap();
    let trigger = samples
        .iter()
        .find(|s| s["cycle"] == trace["trigger_cycle"])
        .unwrap();
    assert_eq!(trigger["fault_code"], 1);
    for sample in samples {
        assert_eq!(sample["dq"], json!(OFF));
    }

    plc.command("start").refused(409);
    plc.command("stop").ok();

    // A repaired program is accepted in FAULT, and stays in FAULT.
    let good = compile("%QX0.0 := TRUE;");
    put_program(&plc, &good).ok();
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "FAULT");
    assert_eq!(status["fault"]["code"], 1);
    assert_eq!(status["program"]["crc"], good.program.id);
    // The text is still about the program that failed.
    assert_eq!(status["fault"]["message"], message);

    plc.command("reset").ok();
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "STOP");
    assert_eq!(status["fault"], json!(null));
    plc.command("start").ok();
    assert_eq!(plc.state(), "RUN");
    assert_eq!(plc.get("/api/io")["dq"], json!([1, 1, 0, 0, 0, 0, 0, 0]));

    plc.call("POST", "/api/trace/rearm", b"").ok();
    let trace = plc.get("/api/trace");
    assert_eq!(trace["frozen"], false);
    assert_eq!(trace["trigger_cycle"], json!(null));
    assert!(plc.runtime.shutdown(), "a program error is no failed end");
}

#[test]
fn the_same_error_is_a_fault_event_each_time() {
    let project = Project::new("VAR z, n : INT; END_VAR n := 1 / z;");
    let plc = project.start();
    let faults = || {
        let events = plc.get("/api/events");
        let events = events.as_array().unwrap().iter();
        let is_it = |text: &str| text.contains("FAULT 1: Program error: F0002");
        events
            .filter(|e| is_it(e["message"].as_str().unwrap()))
            .count()
    };
    for count in 1..5 {
        plc.wait_for("/api/status", |s| s["state"] == "FAULT");
        assert_eq!(faults(), count);
        plc.command("reset").ok();
        plc.command("start").ok();
    }
}

/// The scan stands still for longer than a client waits.
#[test]
fn a_change_that_happens_after_the_answer_is_an_event_too() {
    let project = Project::new("VAR a : INT; END_VAR");
    let pause = project.path().join("pause");
    let file = pause.clone();
    let runtime = plc_runtime::Runtime::start_with(project.options(), |bus| {
        Box::new(common::PausingBus::new(
            bus,
            file,
            std::time::Duration::from_millis(2_500),
        ))
    })
    .unwrap();
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    plc.wait_for("/api/status", |s| s["state"] == "RUN");
    let new = compile("VAR b : INT; END_VAR");
    project.write("pause", b"");
    let start = std::time::Instant::now();
    while pause.exists() {
        assert!(start.elapsed() < common::DEADLINE);
    }
    put_program(&plc, &new).refused(503);
    let text = format!(
        "Online change to program 0x{:08X}: 0 values kept, 1 new (Main.b), 1 lost",
        new.program.id
    );
    assert!(!plc.has_event("INFO", &text));
    plc.wait_for("/api/events", |e| common::has_event(e, "INFO", &text));
    let events = plc.get("/api/events");
    let events = events.as_array().unwrap().iter();
    let count = events.filter(|e| e["message"].as_str().unwrap().contains("Online change"));
    assert_eq!(count.count(), 1);
}

#[test]
fn a_tag_without_its_variable_is_a_warning_also_after_a_change() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let text = "no variable with the name and type of these tags: ";
    assert!(plc.has_event("WARN", &format!("{text}Unused (REAL)")));
    let new = compile(&SOURCE.replace("Count : INT;", "Count : DINT;"));
    put_program(&plc, &new).ok();
    let expected = format!("{text}main.count (INT), Unused (REAL)");
    assert!(
        plc.has_event("WARN", &expected),
        "{}",
        plc.get("/api/events")
    );
}

#[test]
fn program_fault_latches_and_applies_configured_safe_outputs() {
    // Test division by zero, array out-of-bounds, and endless loop with [safe_outputs].
    let cases = [
        (
            "VAR Scans : INT; d : INT := 0; x : INT; END_VAR
             Scans := Scans + 1; %QX0.0 := TRUE; %QW66 := 777; x := 10 / d;",
            "F0002",
        ),
        (
            "VAR Scans : INT; a : ARRAY[1..3] OF INT; i : INT := 4; END_VAR
             Scans := Scans + 1; %QX0.0 := TRUE; %QW66 := 777; a[i] := 1;",
            "F0001",
        ),
        (
            "VAR Scans : INT; END_VAR
             Scans := Scans + 1; %QX0.0 := TRUE; %QW66 := 777; WHILE TRUE DO ; END_WHILE;",
            "F0004",
        ),
    ];
    for (source, expected_code) in cases {
        let project = Project::new(source);
        let machine = format!(
            "{}\n[safe_outputs]\n\"%QX0.1\" = true\n\"%QW64\" = 1234\n",
            common::MACHINE
        );
        project.write("machine.toml", machine.as_bytes());
        let plc = project.start();
        let status = plc.wait_for("/api/status", |s| s["state"] == "FAULT");
        assert_eq!(status["fault"]["code"], 1);
        assert!(
            status["fault"]["message"]
                .as_str()
                .unwrap()
                .contains(expected_code),
            "{status}"
        );

        // Wait several cycles and prove the program does NOT run again after latching FAULT.
        let fault_cycle = status["cycle"].as_u64().unwrap();
        plc.wait_for("/api/status", |s| {
            s["cycle"].as_u64() > Some(fault_cycle + 5)
        });
        assert_eq!(plc.state(), "FAULT");
        assert_eq!(plc.variable("Main.Scans"), 1, "{expected_code}");

        // Safe outputs are applied (%QX0.1 = bit 1 = 2, %QW64 = 1234), unconfigured go off (0).
        let io = plc.get("/api/io");
        assert_eq!(io["dq"][0], 2, "{expected_code}: {io}");
        assert_eq!(io["aq"][0], 1234, "{expected_code}: {io}");
        assert_eq!(io["aq"][1], 0, "{expected_code}: {io}");

        // The status says which ones are on, and why. Nobody waits for a confirmation.
        assert_eq!(status["safe_outputs"], json!(["%QX0.1", "%QW64"]));
        assert_eq!(status["outputs_off"], false);
        let text = status["fault"]["message"].as_str().unwrap();
        assert!(
            text.ends_with("On by safe_outputs: %QX0.1, %QW64"),
            "{text}"
        );

        // A force can't change them. A stop turns them off, and the fault stays.
        let force =
            |address: &str| plc.put(&format!("/api/forces/{address}"), json!({ "value": true }));
        let refused = force("QX0.0").refused(409);
        assert!(
            refused.contains("A stop turns all outputs off"),
            "{refused}"
        );
        force("IX0.0").ok();
        plc.command("stop").ok();
        let io = plc.get("/api/io");
        assert_eq!((&io["dq"][0], &io["aq"][0]), (&json!(0), &json!(0)), "{io}");
        let status = plc.get("/api/status");
        assert_eq!(status["state"], "FAULT");
        assert_eq!(status["fault"]["code"], 1);
        assert_eq!(status["safe_outputs"], json!([]));
        assert_eq!(status["outputs_off"], true);
        assert!(plc.runtime.shutdown());
    }
}
