//! Rules of `docs/language.md` that need a whole PLC: states, forces, inputs, and the time.

mod common;
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::time::Duration;

use common::{compile, Plc, Project, OFF};
use device::Device;
use serde_json::json;

fn stop_and_start(plc: &Plc) {
    plc.command("stop").ok();
    plc.command("start").ok();
}

fn change(plc: &Plc, source: &str) {
    let program = compile(source).encode();
    plc.call("PUT", "/api/program", &program).ok();
}

// R-3.3.8
#[test]
fn start_values_are_set_once() {
    let project = Project::new(
        "VAR a : INT := 7; List : ARRAY[1..2] OF INT := [5, 6]; Scans : LINT := 100;
             Seen : INT; Divisor : INT := 1; END_VAR
         IF Scans = 100 THEN Seen := a; END_IF;
         Scans := Scans + 1; a := 1 / Divisor;",
    );
    let plc = project.start();
    // The first scan had the start value.
    assert_eq!(plc.variable("Main.Seen"), 7);
    for (name, value) in [("Main.List[2]", 60), ("Main.Seen", 70)] {
        plc.put(&format!("/api/variables/{name}"), json!({ "value": value }))
            .ok();
    }
    let keeps = || {
        assert_eq!(plc.variable("Main.List[2]"), 60);
        assert_eq!(plc.variable("Main.Seen"), 70);
        assert_eq!(plc.variable("Main.a"), 1);
    };
    stop_and_start(&plc);
    keeps();
    plc.put("/api/variables/Main.Divisor", json!({ "value": 0 }))
        .ok();
    plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    plc.command("reset").ok();
    plc.put("/api/variables/Main.Divisor", json!({ "value": 1 }))
        .ok();
    plc.command("start").ok();
    keeps();
    assert!(plc.runtime.shutdown());
    // Another process.
    let plc = project.start();
    assert_eq!(plc.variable("Main.List[2]"), 6);
    assert_eq!(plc.variable("Main.Seen"), 7);
}

// R-9.1.2
#[test]
fn the_scan_time_is_the_one_of_the_project() {
    for period_us in [2_000, 12_500] {
        let source = "VAR t : TON; Scans : LINT; Now : TIME; END_VAR
             Scans := Scans + 1; t(IN := TRUE, PT := T#1h); Now := TIME();";
        let project = Project::new(source);
        let machine = common::MACHINE.replace("5000", &period_us.to_string());
        project.write("machine.toml", machine.as_bytes());
        let limits = plc_lang::Limits {
            scan_us: period_us as u32,
            steps_per_slice: (100 * period_us).clamp(1_000, 100_000_000) as u32,
            ..plc_lang::Limits::default()
        };
        project.build_with(source, &limits, &[]);
        let started = std::time::Instant::now();
        let plc = project.start();
        plc.wait_for("/api/status", |s| s["cycle"].as_u64() > Some(20));
        let page = plc.get("/api/variables");
        let wall = started.elapsed();
        let value = |name: &str| {
            let list = page["variables"].as_array().unwrap();
            let found = list.iter().find(|v| v["name"] == name).unwrap();
            found["value"].as_str().unwrap().to_string()
        };
        let scans: u64 = value("Main.Scans").parse().unwrap();
        assert!(scans > 20);
        // The first scan is at time 0; later scans advance by real elapsed time.
        let nominal = Duration::from_micros((scans - 1) * period_us);
        let et = seconds(&value("Main.t.ET"));
        let now = seconds(&value("Main.Now"));
        assert_eq!(et, now);
        assert!(
            now >= nominal.saturating_sub(Duration::from_micros(period_us)),
            "now={now:?} nominal={nominal:?}"
        );
        assert!(now <= wall, "now={now:?} wall={wall:?}");
    }
}

/// Of a text such as `T#1s262ms500us`.
fn seconds(text: &str) -> Duration {
    let mut time = Duration::ZERO;
    let mut number = String::new();
    let mut unit = String::new();
    let mut add = |number: &mut String, unit: &mut String| {
        if !number.is_empty() {
            let one = match unit.as_str() {
                "m" => Duration::from_secs(60),
                "s" => Duration::from_secs(1),
                "ms" => Duration::from_millis(1),
                "us" => Duration::from_micros(1),
                "ns" => Duration::from_nanos(1),
                other => panic!("{other}"),
            };
            time += one * number.parse::<u32>().unwrap();
        }
        number.clear();
        unit.clear();
    };
    for c in text.strip_prefix("T#").unwrap().chars() {
        if c.is_ascii_digit() {
            if !unit.is_empty() {
                add(&mut number, &mut unit);
            }
            number.push(c);
        } else {
            unit.push(c);
        }
    }
    add(&mut number, &mut unit);
    time
}

// R-10.3.1
#[test]
fn inputs_stand_still_during_a_scan_and_can_be_forced() {
    // One scan takes long, and compares the input all the time.
    let source =
        "VAR Raw AT %IW64 : INT; First, Last : INT; i, Changes, Differences : DINT; END_VAR
         First := Raw;
         FOR i := 1 TO 60000 DO
             IF Raw <> First THEN Differences := Differences + 1; END_IF;
         END_FOR;
         IF First <> Last THEN Changes := Changes + 1; Last := First; END_IF;";
    let project = Project::new(source);
    project.set_period_us(source, 10_000);
    let mut options = project.options();
    options.period = Some(Duration::from_millis(10));
    let plc = Plc::start(options);
    let service = plc.runtime.service();
    for value in 1..200 {
        let inputs = json!({ "%IW64": value });
        service.set_inputs(inputs.as_object().unwrap()).unwrap();
        std::thread::sleep(Duration::from_micros(value * 37 % 3_000));
    }
    assert_eq!(plc.variable("Main.Differences"), 0);
    assert!(plc.variable("Main.Changes").as_i64() > Some(50));

    plc.put("/api/forces/IW64", json!({ "value": -5 })).ok();
    assert_eq!(plc.variable("Main.First"), -5);
    plc.set_inputs(json!({ "%IW64": 9 }));
    assert_eq!(plc.variable("Main.First"), -5);
    plc.call("DELETE", "/api/forces/IW64", b"").ok();
    assert_eq!(plc.variable("Main.First"), 9);
}

// R-10.3.2
#[test]
fn an_output_reads_back_what_the_program_wrote_last() {
    let project = Project::new(
        "VAR Before, After : BOOL; WordBefore : WORD; Write : BOOL := TRUE; END_VAR
         Before := %QX0.0; WordBefore := %QW64;
         IF Write THEN %QX0.0 := TRUE; %QW64 := 7; END_IF;
         After := %QX0.0;",
    );
    let plc = project.start();
    // In a scan that doesn't write, and also when something else is at the terminal.
    plc.put("/api/variables/Main.Write", json!({ "value": false }))
        .ok();
    let check = || {
        assert_eq!(plc.variable("Main.Before"), true);
        assert_eq!(plc.variable("Main.After"), true);
        assert_eq!(plc.variable("Main.WordBefore"), 7);
    };
    check();
    plc.put("/api/forces/QX0.0", json!({ "value": false })).ok();
    plc.put("/api/forces/QW64", json!({ "value": 99 })).ok();
    let io = plc.get("/api/io");
    assert_eq!((&io["dq"][0], &io["aq"][0]), (&json!(0), &json!(99)));
    check();
}

// R-10.3.3
#[test]
fn outputs_are_off_at_the_start_and_again_when_the_plc_leaves_run() {
    let project = Project::new(
        "VAR Level AT %QW64 : INT; Off, OffWord : INT; Divisor : INT := 1; END_VAR
         IF NOT %QX0.0 THEN Off := Off + 1; END_IF;
         IF Level = 0 THEN OffWord := OffWord + 1; END_IF;
         %QX0.0 := TRUE; Level := 7 / Divisor;",
    );
    let plc = project.start();
    let count = |expected: i32| {
        for name in ["Main.Off", "Main.OffWord"] {
            assert_eq!(plc.variable(name), expected, "{name}");
        }
        let io = plc.get("/api/io");
        assert_eq!((&io["dq"][0], &io["aq"][0]), (&json!(1), &json!(7)));
    };
    count(1);
    plc.command("stop").ok();
    let io = plc.get("/api/io");
    assert_eq!((&io["dq"], &io["aq"]), (&json!(OFF), &json!(OFF)));
    plc.command("start").ok();
    count(2);
    // Another way out of RUN. The scan with the error doesn't see them off, the one after it does.
    plc.put("/api/variables/Main.Divisor", json!({ "value": 0 }))
        .ok();
    plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    let io = plc.get("/api/io");
    assert_eq!((&io["dq"], &io["aq"]), (&json!(OFF), &json!(OFF)));
    plc.put("/api/variables/Main.Divisor", json!({ "value": 1 }))
        .ok();
    plc.command("reset").ok();
    plc.command("start").ok();
    count(3);
}

// R-10.4.4
#[test]
fn an_address_without_a_terminal_reads_0_and_writing_it_does_nothing() {
    // The device has 8 inputs, 8 outputs, and a register of each kind.
    let device = Device::start();
    let project = Project::on_modbus(
        "VAR Bit, Byte_, Word_, Double, Here : BOOL; END_VAR
         Here := %IX0.7 AND %IW64 = 100;
         Bit := %IX7.7; Byte_ := %IB5 <> 0; Word_ := %IW78 <> 0; Double := %ID92 <> 0;
         %QX0.0 := TRUE; %QW64 := 3;
         %QX7.7 := TRUE; %QB5 := 16#FF; %QW78 := 1000;",
        device.address,
    );
    let mut options = project.options();
    options.bus.kind = None;
    options.bus.max_bus_errors = 10; // a busy PC may be late a few times
    let plc = Plc::start(options);
    device.wait(|o| (o.coils, o.register) == (1, 3));
    assert_eq!(plc.variable("Main.Here"), true);
    for name in ["Bit", "Byte_", "Word_", "Double"] {
        assert_eq!(plc.variable(&format!("Main.{name}")), false, "{name}");
    }
    let outputs = device.outputs();
    assert_eq!((outputs.coils, outputs.register), (1, 3));
    assert_eq!(plc.state(), "RUN");
}

const STOPS: &str = "
VAR
    Before, After, Scans, Index : INT;
    List : ARRAY[1..3] OF INT;
END_VAR
    Scans := Scans + 1;
    %QX0.0 := TRUE;
    Before := Before + 1;
    List[Index + 1] := 5;
    After := After + 1;
";

// R-11.1.1
#[test]
fn an_error_stops_the_program_at_its_place() {
    let project = Project::new(STOPS);
    let plc = project.start();
    plc.command("stop").ok();
    let before = plc.variable("Main.Before").as_i64().unwrap();
    assert_eq!(plc.variable("Main.After"), before);
    plc.put("/api/variables/Main.Index", json!({ "value": 3 }))
        .ok();
    // The answer comes with the first scan in RUN, and that one stopped.
    plc.command("start").ok();
    let status = plc.wait_for("/api/status", |s| s["state"] != "STOP");
    assert_eq!(status["state"], "FAULT");
    let text = status["fault"]["message"].as_str().unwrap();
    let error = "F0001: index 4 is outside 1..3, at src/main.st:10 in Main";
    assert!(text.contains(error), "{text}");
    assert_eq!(plc.variable("Main.Before"), before + 1);
    assert_eq!(plc.variable("Main.After"), before);
    // No scan was in RUN with the output on.
    let trace = plc.wait_for("/api/trace", |t| t["frozen"] == true);
    let samples = trace["samples"].as_array().unwrap();
    let first = samples.iter().position(|s| s["fault_code"] == 1).unwrap();
    assert_eq!(samples[first]["dq"], json!(OFF));
    assert_eq!(samples[first - 1]["dq"], json!(OFF), "still in STOP");
}

// R-11.1.3
#[test]
fn after_a_reset_the_program_begins_at_its_first_statement() {
    let project = Project::new(STOPS);
    let plc = project.start();
    plc.put("/api/variables/Main.Index", json!({ "value": -1 }))
        .ok();
    plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    let number = |name: &str| plc.variable(&format!("Main.{name}")).as_i64().unwrap();
    let (scans, before, after) = (number("Scans"), number("Before"), number("After"));
    assert_eq!((before, after), (scans, scans - 1));
    // The cause is still there: each start gives one more scan up to the same place.
    for more in 1..4 {
        plc.command("reset").ok();
        assert_eq!(number("Scans"), scans + more - 1, "nothing runs in STOP");
        plc.command("start").ok();
        plc.wait_for("/api/status", |s| s["state"] == "FAULT");
        assert_eq!(number("Scans"), scans + more);
        assert_eq!(number("Before"), before + more);
        assert_eq!(number("After"), after);
    }
    plc.put("/api/variables/Main.Index", json!({ "value": 0 }))
        .ok();
    plc.command("reset").ok();
    plc.command("start").ok();
    assert_eq!(plc.state(), "RUN");
    assert!(number("After") > after);
}

// R-14.2.6
#[test]
fn outputs_keep_their_value_only_when_the_new_program_can_write_them() {
    let old = "%QX0.0 := TRUE; %QX0.1 := TRUE; %QX0.2 := TRUE; %QX0.3 := TRUE; %QX0.4 := TRUE;
               %QB1 := 16#FF; %QW64 := 11; %QW66 := 12; %QW68 := 13;";
    let project = Project::new(old);
    let plc = project.start();
    let outputs = || {
        let io = plc.get("/api/io");
        (io["dq"][0].clone(), io["dq"][1].clone(), io["aq"].clone())
    };
    let words = |a, b, c| json!([a, b, c, 0, 0, 0, 0, 0]);
    assert_eq!(outputs(), (json!(31), json!(255), words(11, 12, 13)));
    // Nothing of this runs, except the last line.
    let new = "
FUNCTION SetIt
VAR_IN_OUT Number : WORD; END_VAR
    Number := 0;
END_FUNCTION
PROGRAM Main
VAR Never : BOOL; Second AT %QW66 : WORD; END_VAR
    IF Never THEN
        %QX0.1 := FALSE;
        SetIt(Number := Second);
        %QX1.7 := FALSE;
        %QW64 := 0;
    END_IF;
    %QX0.4 := FALSE;
END_PROGRAM";
    change(&plc, new);
    assert_eq!(outputs(), (json!(0b10), json!(128), words(11, 12, 0)));
}
