//! Retained variables across a restart.

mod common;

use common::{Plc, Project, SOURCE};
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
    assert!(plc.has_event("INFO", "Retained variables: 1 value kept, 0 new, 0 lost"));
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
    assert!(plc.has_event("WARN", "is from an older version of the PLC"));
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

fn seconds(plc: &Plc, name: &str) -> f64 {
    let text = plc.variable(name);
    let text = text
        .as_str()
        .unwrap()
        .strip_prefix("T#")
        .unwrap()
        .to_string();
    let (s, ms) = text.split_once('s').unwrap_or(("0", &text));
    let ms = ms.strip_suffix("ms").unwrap_or("0");
    s.parse::<f64>().unwrap_or(0.0) + ms.parse::<f64>().unwrap_or(0.0) / 1000.0
}

/// Runs for some seconds, stops, and starts again. `time` is a variable that follows the program
/// time, and no other retained variable changes.
fn goes_on(source: &str, time: &str) {
    let project = Project::new(source);
    let plc = project.start();
    // Longer than the time between two saves. On a busy PC the program time is slower.
    let start = std::time::Instant::now();
    while seconds(&plc, time) < 5.5 || start.elapsed().as_secs() < 6 {
        assert!(start.elapsed() < 2 * common::DEADLINE);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let before = seconds(&plc, time);
    assert!(plc.runtime.shutdown());
    std::thread::sleep(std::time::Duration::from_millis(1_500));

    // The time without power doesn't count.
    let plc = project.start();
    let after = seconds(&plc, time);
    assert!(after >= before && after < before + 1.0, "{before}, {after}");
    // The command saves the time too.
    plc.command("stop").ok();
    let last = seconds(&plc, time);
    let file = std::fs::read(project.path().join("retain.bin")).unwrap();
    assert!(plc.runtime.shutdown());
    let same = std::fs::read(project.path().join("retain.bin")).unwrap();
    assert_eq!(file, same, "nothing runs after the stop");
    let after = seconds(&project.start(), time);
    assert!(after >= last && after < last + 1.0, "{last}, {after}");
}

// R-3.5.4
#[test]
fn the_program_time_and_a_running_timer_go_on_after_a_restart() {
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let source = "VAR RETAIN Begun : BOOL; Start : TIME; END_VAR VAR Own : TIME; END_VAR
                 IF NOT Begun THEN Begun := TRUE; Start := TIME(); END_IF;
                 Own := TIME() - Start;";
            goes_on(source, "Main.Own");
        });
        let source = "VAR RETAIN t : TON; END_VAR t(IN := TRUE, PT := T#1h);";
        goes_on(source, "Main.t.ET");
    });
}

/// The files in the project folder that start with the name of the retain file.
fn retain_files(project: &Project) -> Vec<String> {
    let files = std::fs::read_dir(project.path()).unwrap();
    let mut names: Vec<_> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("retain.bin"))
        .collect();
    names.sort();
    names
}

#[test]
fn a_file_that_can_not_be_used_is_still_there_afterwards() {
    let project = Project::new(SOURCE);
    project.write("retain.bin", b"PLCR\x09\x00 of a newer PLC");
    let plc = project.start();
    assert!(plc.runtime.shutdown());
    let names = retain_files(&project);
    assert_eq!(names.len(), 2, "{names:?}");
    let kept = std::fs::read(project.path().join(&names[1])).unwrap();
    assert_eq!(kept, b"PLCR\x09\x00 of a newer PLC");
}

#[test]
fn a_change_saves_first_and_names_what_is_no_longer_retained() {
    let project = Project::new("VAR RETAIN Hours : UDINT; Other : INT; END_VAR");
    let plc = project.start();
    plc.put("/api/variables/Main.Hours", json!({ "value": 4711 }))
        .ok();
    let new = common::compile("VAR RETAIN Other : INT; END_VAR");
    plc.call("PUT", "/api/program", &new.encode()).ok();
    let text = "No longer retained, or of another type: 1 variable (Main.Hours)";
    assert!(plc.has_event("WARN", text), "{}", plc.get("/api/events"));
    let names = retain_files(&project);
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(plc.has_event("WARN", &names[1]));
    assert!(plc.runtime.shutdown());
    // The old program finds its value in the file that was kept.
    std::fs::rename(
        project.path().join(&names[1]),
        project.path().join("retain.bin"),
    )
    .unwrap();
    assert_eq!(project.start().variable("Main.Hours"), 4711);
}

#[test]
fn a_file_that_can_not_be_written_is_told_and_the_end_is_not_a_normal_one() {
    let project = Project::new(SOURCE);
    let folder = project.path().join("later");
    let mut options = project.options();
    options.retain_path = Some(folder.join("retain.bin"));
    let plc = Plc::start(options.clone());
    let failures = |plc: &Plc| {
        let events = plc.get("/api/events");
        let events = events.as_array().unwrap().iter();
        let is_it = |text: &str| text.contains("not saved: cannot write");
        events
            .filter(|e| is_it(e["message"].as_str().unwrap()))
            .count()
    };
    plc.command("stop").ok();
    assert_eq!(failures(&plc), 1);
    plc.command("start").ok();
    plc.command("stop").ok();
    assert_eq!(failures(&plc), 2, "each stop tells it");
    let service = std::sync::Arc::clone(plc.runtime.service());
    assert!(!plc.runtime.shutdown());
    let last = service
        .events()
        .into_iter()
        .rev()
        .find(|e| e.source == "Retain");
    assert!(last.unwrap().message.contains("not saved"));

    std::fs::create_dir(&folder).unwrap();
    let plc = Plc::start(options);
    plc.command("stop").ok();
    assert_eq!(failures(&plc), 0);
    assert!(plc.runtime.shutdown());
}

#[test]
fn only_what_is_gone_has_its_name_in_the_warning() {
    let source = |global: &str, inside: &str| {
        format!(
            "VAR_GLOBAL RETAIN {global} END_VAR PROGRAM Main VAR RETAIN {inside} END_VAR \
             VAR n : INT; END_VAR END_PROGRAM"
        )
    };
    let all = "x : INT; y : INT; List : ARRAY[1..3] OF TON;";
    let project = Project::new(&source("g : INT; h : INT;", all));
    let plc = project.start();
    for (global, inside, gone) in [
        ("h : INT;", all, "1 variable (g)"),
        (
            "h : INT;",
            "y : INT; List : ARRAY[1..3] OF TON;",
            "1 variable (Main.x)",
        ),
        ("h : DINT;", "", "3 variables (Main.y, Main.List, h)"),
    ] {
        let new = common::compile(&source(global, inside));
        plc.call("PUT", "/api/program", &new.encode()).ok();
        let text = format!("of another type: {gone}");
        assert!(
            plc.has_event("WARN", &text),
            "{gone}: {}",
            plc.get("/api/events")
        );
    }
}
