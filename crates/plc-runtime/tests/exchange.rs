//! Online changes of a whole PLC while its fieldbus starts, fails and comes back. Tests look at the
//! outputs of the device. A counter and a timer in the program must never lose or repeat a scan.

mod common;
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use common::{compile, has_event, Plc, Project};
use device::Device;
use plc_vm::Artifact;
use serde_json::{json, Value as Json};

/// Writes `number` to the register of the device. `Late` turns on for ever when the counter and
/// the timer don't agree. The other variables of each program stand in front of these.
fn source(number: u16) -> String {
    let extra: String = (0..number % 5).map(|n| format!("x{n} : LINT; ")).collect();
    format!(
        "VAR {extra} END_VAR VAR RETAIN Scans : LINT; END_VAR VAR t : TON; Late : BOOL; END_VAR
         Scans := Scans + 1; t(IN := TRUE, PT := T#1h);
         IF t.ET <> (Scans - 1) * T#5ms THEN Late := TRUE; END_IF;
         %QX0.0 := TRUE; %QW64 := {number};"
    )
}

fn program(number: u16) -> Artifact {
    compile(&source(number))
}

fn start(device: &Device, line: &str) -> (Project, Plc) {
    let project = Project::on_modbus_and(&source(1), device.address, line);
    let mut options = project.options();
    options.bus.kind = None; // as in the project
    options.bus.max_bus_errors = 10; // a busy PC may be late a few times
    let plc = Plc::start(options);
    wait_until_on(device, 1);
    (project, plc)
}

fn wait_until_on(device: &Device, number: u16) {
    device.wait(|o| (o.coils, o.register) == (1, number));
}

#[track_caller]
fn change(plc: &Plc, number: u16) {
    let artifact = program(number);
    plc.call("PUT", "/api/program", &artifact.encode()).ok();
    let status = plc.get("/api/status");
    assert_eq!(status["program"]["crc"], artifact.program.id);
}

/// How many scans the program has counted.
#[track_caller]
fn scans(plc: &Plc) -> i64 {
    assert_eq!(plc.variable("Main.Late"), false);
    let scans = plc.variable("Main.Scans");
    scans.as_str().unwrap().parse().unwrap()
}

#[track_caller]
fn wait_for_state(plc: &Plc, state: &str) -> Json {
    plc.wait_for("/api/status", |s| s["state"] == state)
}

#[test]
fn before_during_and_after_a_bus_fault() {
    let device = Device::start();
    let (_project, plc) = start(&device, "");
    for round in 0..3 {
        let first = 10 * (round + 1);
        change(&plc, first); // before
        wait_until_on(&device, first);
        device.disconnect();
        let status = wait_for_state(&plc, "FAULT");
        assert_eq!(status["outputs_off"], false);
        let stopped = scans(&plc);

        // During the fault. The device still has the outputs of the old program, and a change says
        // nothing about them.
        change(&plc, first + 1);
        let status = plc.get("/api/status");
        assert_eq!(
            (&status["state"], &status["outputs_off"]),
            (&json!("FAULT"), &json!(false))
        );
        let text = status["fault"]["message"].as_str().unwrap();
        assert!(
            text.contains("not confirmed that its outputs are off"),
            "{text}"
        );
        assert_eq!(device.outputs().register, first);
        assert_eq!(scans(&plc), stopped);

        device.connect();
        plc.wait_for("/api/status", |s| s["outputs_off"] == true);
        assert!(device.outputs().are_off());
        change(&plc, first + 2);
        assert!(device.outputs().are_off());
        plc.command("reset").ok();
        wait_for_state(&plc, "STOP");
        change(&plc, first + 3); // after, and in STOP
        assert!(device.outputs().are_off());
        assert_eq!(scans(&plc), stopped, "round {round}");
        plc.command("start").ok();
        wait_until_on(&device, first + 3);
        assert!(scans(&plc) > stopped);
    }
    assert!(plc.runtime.shutdown());
    assert!(device.outputs().are_off());
}

#[test]
fn while_the_bus_starts() {
    let device = Device::start();
    let project = Project::on_modbus(&source(1), device.address);
    let mut options = project.options();
    options.bus.kind = None;
    let may_start = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&may_start);
    let runtime =
        plc_runtime::Runtime::start_with(options, |bus| Box::new(common::GatedBus::new(bus, gate)))
            .unwrap();
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    for number in 2..8 {
        change(&plc, number);
        assert_eq!(plc.state(), "STARTING");
        assert_eq!(scans(&plc), 0);
    }
    may_start.store(true, Ordering::Release);
    wait_until_on(&device, 7);
    // No other program has run.
    let log = device.outputs().log;
    let of_others = |line: &String| (1..7).any(|n| line.contains(&format!(", {n})")));
    assert!(!log.is_empty() && !log.iter().any(of_others), "{log:?}");
    change(&plc, 9);
    wait_until_on(&device, 9);
    assert!(scans(&plc) > 0);
    assert!(plc.runtime.shutdown());
}

/// The connection breaks at any moment, the PLC recovers by itself, and changes go on all the
/// time.
#[test]
fn changes_without_end_while_the_plc_recovers() {
    let device = Device::start();
    let (project, plc) = start(&device, "after_bus_fault = \"restart\"");
    let done = AtomicBool::new(false);
    let last = thread::scope(|scope| {
        let changes = scope.spawn(|| {
            let programs: Vec<_> = (0..10).map(|n| program(100 + n)).collect();
            let mut seen = 0;
            for (count, artifact) in programs.iter().cycle().enumerate() {
                plc.call("PUT", "/api/program", &artifact.encode()).ok();
                let now = scans(&plc);
                assert!(now >= seen, "{now} after {seen}");
                seen = now;
                // A busy PC may need longer than the four recoveries take.
                if done.load(Ordering::Relaxed) && count > 100 {
                    return 100 + (count % 10) as u16;
                }
            }
            unreachable!()
        });
        for round in 0..4 {
            thread::sleep(Duration::from_millis(40 + 7 * round));
            device.disconnect();
            wait_for_state(&plc, "FAULT");
            device.connect();
            // The outputs go off before the program turns them on again.
            device.wait(|o| o.are_off());
            wait_for_state(&plc, "RUN");
            device.wait(|o| o.coils == 1);
        }
        done.store(true, Ordering::Relaxed);
        changes.join().unwrap()
    });
    wait_until_on(&device, last);
    let before = scans(&plc);
    assert!(plc.runtime.shutdown());
    assert!(device.outputs().are_off());

    // The counter is a retained one, and the timer starts again.
    project.build("VAR RETAIN Scans : LINT; END_VAR %QW64 := 5;");
    let mut options = project.options();
    options.bus.kind = None;
    let plc = Plc::start(options);
    let kept: i64 = plc
        .variable("Main.Scans")
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(kept >= before, "{kept}, and it was {before}");
}

#[test]
fn a_program_that_stops_with_an_error_is_repaired_online() {
    let device = Device::start();
    let (_project, plc) = start(&device, "");
    let bad = source(3).replace(
        "Scans := Scans + 1;",
        "Scans := Scans + 1 / (Scans - Scans);",
    );
    let bad = compile(&bad);
    plc.call("PUT", "/api/program", &bad.encode()).ok();
    let status = wait_for_state(&plc, "FAULT");
    let text = status["fault"]["message"].as_str().unwrap();
    assert!(
        text.contains("F0002") && text.contains("src/main.st:"),
        "{text}"
    );
    device.wait(|o| o.are_off());
    let status = plc.wait_for("/api/status", |s| s["outputs_off"] == true);
    let text = status["fault"]["message"].as_str().unwrap();

    change(&plc, 4);
    let status = plc.get("/api/status");
    assert_eq!(
        (&status["state"], &status["fault"]["message"]),
        (&json!("FAULT"), &json!(text))
    );
    assert!(device.outputs().are_off());
    plc.command("reset").ok();
    plc.command("start").ok();
    wait_until_on(&device, 4);
    let events = plc.get("/api/events");
    assert!(has_event(&events, "FAULT", "F0002"));
}
