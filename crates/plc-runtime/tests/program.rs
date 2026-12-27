//! Which program runs, the online change, and what happens when the program fails.

mod common;

use std::fs;

use common::{compile, endless, Plc, Project, OFF, SOURCE};
use serde_json::json;

fn put_program(plc: &Plc, artifact: &plc_vm::Artifact) -> common::Answer {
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
    project.write("main.st", format!("{SOURCE} ").as_bytes());
    assert!(error().contains("is not made from this main.st"));
    project.write("main.st", SOURCE.as_bytes());

    let mut bytes = fs::read(&plcb).unwrap();
    bytes[50] ^= 1;
    fs::write(&plcb, bytes).unwrap();
    assert!(error().contains("damaged"));
    fs::remove_file(&plcb).unwrap();
    assert!(error().contains("does not exist"));
}

#[test]
fn an_online_change_keeps_variables_and_timers() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    count_a_part(&plc);
    count_a_part(&plc);
    assert_eq!(plc.variable("Count"), 2);

    let changed = compile(&SOURCE.replace("Count + 1", "Count + 10"));
    put_program(&plc, &changed).ok();
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "RUN");
    assert_eq!(status["program"]["crc"], changed.program.crc32);
    assert_eq!(plc.variable("Count"), 2);
    count_a_part(&plc);
    assert_eq!(plc.variable("Count"), 12);
    assert!(plc.has_event("INFO", "Online change"));
    // The same program again changes nothing.
    put_program(&plc, &changed).ok();
    assert_eq!(plc.variable("Count"), 12);
}

#[test]
fn an_online_change_with_other_variables_is_refused() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    let before = plc.get("/api/status")["program"].clone();
    let other = compile(&SOURCE.replace("Enable : BOOL;", "Enable : BOOL; Extra : INT;"));
    let text = put_program(&plc, &other).refused(409);
    assert!(text.contains("Extra is new"), "{text}");

    let mut damaged = compile(SOURCE).encode();
    damaged[40] ^= 1;
    plc.call("PUT", "/api/program", &damaged).refused(422);
    plc.call("PUT", "/api/program", b"").refused(422);
    assert_eq!(plc.get("/api/status")["program"], before);
}

#[test]
fn a_program_error_is_a_fault_with_outputs_off() {
    let project = Project::with_artifact("// by hand", &endless());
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
    assert!(message.contains("too many steps"), "{message}");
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
    plc.command("stop").refused(409);

    // A repaired program is accepted in FAULT, and stays in FAULT.
    let good = compile("%QX0.0 := TRUE;");
    put_program(&plc, &good).ok();
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "FAULT");
    assert_eq!(status["fault"]["code"], 1);
    assert_eq!(status["program"]["crc"], good.program.crc32);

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
