//! The scan ends by itself when the fieldbus is lost. The PLC must stay reachable, and the outputs
//! at the device must go off as soon as that is possible. The PLC never says that they are off
//! before the device has confirmed it.

mod common;
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::net::TcpListener;
use std::time::Duration;

use common::{has_event, Plc, Project, OFF};
use device::Device;
use serde_json::{json, Value as Json};

/// The coils and the register that the program sets.
const ON: (u8, u16) = (1, 1234);

fn start(device: &Device) -> (Project, Plc) {
    let project = Project::on_modbus(
        "VAR RETAIN Seen : WORD; END_VAR %QX0.0 := %IX0.7; %QW64 := 1234; Seen := %IW64;",
        device.address,
    );
    let mut options = project.options();
    options.bus.kind = None; // as in the project
    options.bus.max_bus_errors = 10; // a busy PC may be late a few times
    let plc = Plc::start(options);
    (project, plc)
}

fn wait_until_on(device: &Device) {
    device.wait(|o| (o.coils, o.register) == ON);
}

/// The fault text, and what the status says about the outputs.
fn fault(status: &Json) -> (String, bool) {
    let text = status["fault"]["message"].as_str().unwrap().to_string();
    (text, status["outputs_off"].as_bool().unwrap())
}

#[test]
fn a_lost_bus_is_a_fault_and_the_api_stays_up() {
    let device = Device::start();
    let (project, plc) = start(&device);
    plc.put("/api/forces/QX0.1", json!({ "value": true })).ok();
    plc.wait_for("/api/io", |io| io["dq"][0] == 3 && io["ai"][0] == 100);
    device.wait(|o| o.coils == 3);
    assert_eq!(plc.get("/api/status")["fieldbus"], "modbus");
    plc.put("/api/sim/inputs", json!({ "%IX0.0": true }))
        .refused(409);

    device.disconnect();
    let status = plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    assert_eq!(status["fault"]["code"], 4);
    let io = plc.get("/api/io");
    assert_eq!(io["dq"], json!(OFF));

    plc.wait_for("/api/events", |e| {
        has_event(e, "FAULT", "A reset starts the fieldbus again")
    });
    assert_eq!(status["recovery"], Json::Null);
    plc.command("start").refused(409);
    // The outputs are off already, and somebody who presses stop hears no objection.
    plc.command("stop").ok();
    assert_eq!(plc.get("/api/status")["fault"]["code"], 4);

    // What was there can still be read.
    assert_eq!(plc.variable("Main.Seen"), 100);
    assert!(plc.has_event("FAULT", "connection to the fieldbus is lost"));
    let trace = plc.get("/api/trace");
    assert_eq!(trace["frozen"], true);
    let last = trace["samples"].as_array().unwrap().last().unwrap();
    assert_eq!(last["cycle"], trace["trigger_cycle"]);
    assert_eq!(last["fault_code"], 4);
    assert_eq!(last["dq"], json!(OFF));

    // Everything but the outputs can be changed, as in STOP.
    plc.put("/api/variables/Main.Seen", json!({ "value": 1 }))
        .ok();
    assert_eq!(plc.variable("Main.Seen"), 1);
    plc.put("/api/forces/QX0.2", json!({ "value": true }))
        .refused(409);
    let program = common::compile("VAR RETAIN Seen : WORD; END_VAR %QX0.0 := FALSE;");
    plc.call("PUT", "/api/program", &program.encode()).ok();
    plc.call("POST", "/api/trace/rearm", b"").ok();
    plc.wait_for("/api/trace", |t| t["frozen"] == false);
    assert_eq!(plc.get("/api/io")["dq"], json!(OFF));
    plc.call("DELETE", "/api/forces", b"").ok();

    device.connect();
    device.wait(|o| o.are_off());
    assert!(!plc.runtime.shutdown(), "the end was not a normal one");
    assert!(project.path().join("retain.bin").exists());
}

#[test]
fn the_outputs_go_off_when_a_lost_device_comes_back() {
    let device = Device::start();
    let (_project, plc) = start(&device);
    wait_until_on(&device);
    device.disconnect();
    plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    // The device still has its outputs on, and nobody may say anything else.
    let events = plc.wait_for("/api/events", |e| has_event(e, "FAULT", "No scan runs"));
    let not_confirmed = "not confirmed that its outputs are off";
    let (text, off) = fault(&plc.get("/api/status"));
    assert!(!off);
    assert!(text.contains(not_confirmed), "{text}");
    assert!(has_event(&events, "FAULT", not_confirmed));
    assert!(!has_event(&events, "INFO", "confirmed"));
    let outputs = device.outputs();
    assert_eq!((outputs.coils, outputs.register), ON);

    device.connect();
    device.wait(|o| o.are_off());
    let status = plc.wait_for("/api/status", |s| s["outputs_off"] == true);
    let (text, _) = fault(&status);
    assert!(!text.contains("not confirmed"), "{text}");
    plc.wait_for("/api/events", |e| {
        has_event(e, "INFO", "confirmed that its outputs are off")
    });
    assert!(!plc.runtime.shutdown());
}

#[test]
fn a_device_that_answers_too_late_still_gets_its_outputs_off() {
    let device = Device::start();
    let (_project, plc) = start(&device);
    wait_until_on(&device);
    device.answer_after(Duration::from_millis(120)); // a scan's exchange waits 50 ms
    plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    device.wait(|o| o.are_off());
    plc.wait_for("/api/status", |s| s["outputs_off"] == true);
    assert!(device.outputs().are_off());
    assert!(!plc.runtime.shutdown());
}

#[test]
fn outputs_that_another_plc_left_on_go_off_when_the_bus_does_not_start() {
    let device = Device::start();
    device.set(0xFF, 9);
    device.disconnect();
    let (_project, plc) = start(&device);
    let status = plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    let (text, off) = fault(&status);
    assert!(text.contains(&device.address.to_string()), "{text}");
    assert!(!off);
    device.connect();
    device.wait(|o| o.are_off());
    assert!(!plc.runtime.shutdown());
}

#[test]
fn a_bus_that_does_not_start_is_a_fault_too() {
    // Nobody listens on this port any more.
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let project = Project::on_modbus("%QX0.0 := TRUE;", address);
    let mut options = project.options();
    options.bus.kind = None;
    let plc = Plc::start(options);
    let status = plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    assert_eq!(status["fault"]["code"], 2);
    assert!(!plc.runtime.shutdown());
}
