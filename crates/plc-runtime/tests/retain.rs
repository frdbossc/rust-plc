//! Retained variables across a restart.

mod common;

use common::{Project, SOURCE};
use serde_json::json;

// R-3.5.1
#[test]
fn retained_variables_survive_a_restart_and_others_do_not() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    plc.put("/api/variables/Main.Count", json!({ "value": 1234 }))
        .ok();
    plc.put("/api/variables/Main.Enable", json!({ "value": true }))
        .ok();
    plc.runtime.shutdown();

    // Another program with the same variable.
    let source = SOURCE.replace("Count + 1", "Count + 100");
    project.build(&source);
    let plc = project.start();
    assert_eq!(plc.variable("Main.Count"), 1234);
    assert_eq!(plc.variable("Main.Enable"), false);
    assert!(plc.has_event("INFO", "Retained variables: 1 values kept, 0 new, 0 lost"));
    plc.set_inputs(json!({ "%IX0.1": true }));
    assert_eq!(plc.variable("Main.Count"), 1334);
}

#[test]
fn the_stop_command_saves_too() {
    let project = Project::new(SOURCE);
    let file = project.path().join("other.bin");
    let mut options = project.options();
    options.retain_path = Some(file.clone());
    let plc = common::Plc::start(options);
    plc.put("/api/variables/Main.Count", json!({ "value": 5 }))
        .ok();
    assert!(!file.exists());
    plc.command("stop").ok();
    assert!(file.exists());
    assert!(!project.path().join("retain.bin").exists());
}

#[test]
fn a_damaged_file_gives_start_values_and_a_warning() {
    let project = Project::new(SOURCE);
    project.write("retain.bin", b"not a retain file");
    let plc = project.start();
    assert_eq!(plc.state(), "RUN");
    assert_eq!(plc.variable("Main.Count"), 0);
    assert!(plc.has_event("WARN", "retain.bin is damaged"));
    plc.runtime.shutdown();

    let plc = project.start();
    assert!(
        !plc.has_event("WARN", "damaged"),
        "the exit wrote a good one"
    );
}

#[test]
fn a_changed_value_is_saved_while_running() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    plc.put("/api/variables/Main.Count", json!({ "value": 5 }))
        .ok();
    let file = project.path().join("retain.bin");
    let start = std::time::Instant::now();
    while !file.exists() {
        assert!(start.elapsed() < common::DEADLINE);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[test]
fn what_a_new_program_does_not_have_is_a_warning() {
    let project = Project::new(SOURCE);
    project.start().runtime.shutdown();
    project.build(&SOURCE.replace("Count : INT", "Count : DINT"));
    let plc = project.start();
    let text = "0 values kept, 0 new, 0 lost, 1 with another type (Main.Count)";
    assert!(plc.has_event("WARN", text));
}

#[test]
fn a_file_of_phase_1_gives_start_values_and_a_clear_warning() {
    let project = Project::new(SOURCE);
    project.write(
        "retain.bin",
        b"PLCR\x01\x00\x01\x00\x00\x00\x01\x05Count1234567812345678",
    );
    let plc = project.start();
    assert_eq!(plc.state(), "RUN");
    assert!(plc.has_event("WARN", "before the paths of variables"));
    assert!(plc.has_event("WARN", "have their start value"));
}

#[test]
fn numbers_come_back_bit_for_bit_also_those_that_are_none() {
    let project = Project::new(
        "VAR Zero : REAL; END_VAR
         VAR RETAIN a : REAL; b : LREAL := 0.1; c : LREAL; Runs : INT; END_VAR
         IF Runs = 0 THEN a := Zero / Zero; c := b / 3.0; Runs := 1; END_IF;",
    );
    let plc = project.start();
    let first = plc.variable("Main.c");
    assert!(plc.variable("Main.a").is_null());
    assert!(plc.runtime.shutdown());
    let plc = project.start();
    assert!(plc.variable("Main.a").is_null(), "still not a number");
    assert_eq!(
        (plc.variable("Main.c"), plc.variable("Main.Runs")),
        (first, 1.into())
    );
}
