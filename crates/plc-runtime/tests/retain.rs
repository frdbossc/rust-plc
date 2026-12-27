//! Retained variables across a restart.

mod common;

use common::{Project, SOURCE};
use serde_json::json;

#[test]
fn retained_variables_survive_a_restart_and_others_do_not() {
    let project = Project::new(SOURCE);
    let plc = project.start();
    plc.put("/api/variables/Count", json!({ "value": 1234 }))
        .ok();
    plc.put("/api/variables/Enable", json!({ "value": true }))
        .ok();
    plc.runtime.shutdown();

    // Another program with the same variable.
    let source = SOURCE.replace("Count + 1", "Count + 100");
    let other = common::compile(&source);
    project.write("main.st", source.as_bytes());
    project.write("build/program.plcb", &other.encode());
    let plc = project.start();
    assert_eq!(plc.variable("Count"), 1234);
    assert_eq!(plc.variable("Enable"), false);
    assert!(plc.has_event("INFO", "1 retained variables restored"));
    plc.set_inputs(json!({ "%IX0.1": true }));
    assert_eq!(plc.variable("Count"), 1334);
}

#[test]
fn the_stop_command_saves_too() {
    let project = Project::new(SOURCE);
    let file = project.path().join("other.bin");
    let mut options = project.options();
    options.retain_path = Some(file.clone());
    let plc = common::Plc::start(options);
    plc.put("/api/variables/Count", json!({ "value": 5 })).ok();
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
    assert_eq!(plc.variable("Count"), 0);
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
    plc.put("/api/variables/Count", json!({ "value": 5 })).ok();
    let file = project.path().join("retain.bin");
    let start = std::time::Instant::now();
    while !file.exists() {
        assert!(start.elapsed() < common::DEADLINE);
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}
