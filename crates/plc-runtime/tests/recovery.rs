//! The bus fails and starts again in the same process. Tests look at the outputs of the device.

mod common;
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{compile, has_event, Plc, Project};
use device::Device;
use serde_json::{json, Value as Json};

const SOURCE: &str = "
VAR RETAIN
    Kept : INT;
END_VAR
VAR
    A : INT;
END_VAR
%QX0.0 := TRUE;
%QW64 := 1234;
";
const ON: (u8, u16) = (1, 1234);

fn start(device: &Device, line: &str) -> (Project, Plc) {
    let (project, plc) = start_now(device, line);
    plc.wait_for("/api/status", |s| s["state"] != "STARTING");
    (project, plc)
}

fn start_now(device: &Device, line: &str) -> (Project, Plc) {
    let project = Project::on_modbus_and(SOURCE, device.address, line);
    let mut options = project.options();
    options.bus.kind = None; // as in the project
    options.bus.max_bus_errors = 10; // a busy PC may be late a few times
    let plc = Plc::start_now(options);
    (project, plc)
}

fn wait_until_on(device: &Device) {
    device.wait(|o| (o.coils, o.register) == ON);
}

#[track_caller]
fn wait_for_state(plc: &Plc, state: &str) -> Json {
    plc.wait_for("/api/status", |s| s["state"] == state)
}

/// Breaks the connection and waits for the fault.
fn lose(device: &Device, plc: &Plc) -> Json {
    device.disconnect();
    wait_for_state(plc, "FAULT")
}

#[test]
fn a_reset_starts_the_bus_again_and_everything_is_kept() {
    let device = Device::start();
    let (project, plc) = start(&device, "");
    wait_until_on(&device);
    plc.put("/api/variables/Main.A", json!({ "value": 5 })).ok();
    plc.put("/api/variables/Main.Kept", json!({ "value": 6 }))
        .ok();
    plc.put("/api/forces/QX0.1", json!({ "value": true })).ok();
    let changed = compile(&SOURCE.replace("1234", "77"));
    plc.call("PUT", "/api/program", &changed.encode()).ok();
    device.wait(|o| (o.coils, o.register) == (3, 77));
    let cycle = lose(&device, &plc)["cycle"].as_u64();

    // Without the device a reset fails with the reason, and it can be tried again.
    for _ in 0..2 {
        plc.command("reset").ok();
        let status = wait_for_state(&plc, "FAULT");
        assert_eq!(status["fault"]["code"], 2, "{status}");
        let text = status["fault"]["message"].as_str().unwrap();
        assert!(text.contains(&device.address.to_string()), "{text}");
        assert_eq!(status["recovery"], Json::Null);
    }
    assert_eq!(device.outputs().coils, 3, "nobody could turn them off");

    device.connect();
    plc.wait_for("/api/status", |s| s["outputs_off"] == true);
    assert!(device.outputs().are_off());
    plc.command("start").refused(409);
    plc.command("reset").ok();
    let status = wait_for_state(&plc, "STOP");
    assert_eq!(status["fault"], Json::Null);
    let writes = device.outputs().writes;
    device.wait(|o| o.writes > writes + 5); // the exchange runs
    assert!(device.outputs().are_off());

    plc.command("start").ok();
    device.wait(|o| (o.coils, o.register) == (3, 77));
    assert_eq!(plc.variable("Main.A"), 5);
    assert_eq!(plc.variable("Main.Kept"), 6);
    let status = plc.get("/api/status");
    assert!(status["cycle"].as_u64() > cycle);
    assert_eq!(status["program"]["crc"], changed.program.id);
    assert_eq!(status["active_forces"], 1);
    assert!(status["lost_frames"].as_u64() >= Some(10), "{status}");
    // A fault that is over doesn't count at the end.
    assert!(plc.runtime.shutdown());
    assert!(device.outputs().are_off());
    assert!(project.path().join("retain.bin").exists());
}

#[test]
fn with_restart_the_plc_comes_back_by_itself() {
    let device = Device::start();
    let (_project, plc) = start(&device, "after_bus_fault = \"restart\"");
    wait_until_on(&device);
    let status = lose(&device, &plc);
    assert_eq!(status["recovery"]["then"], "RUN", "{status}");
    // The pauses get longer while the device is away.
    let longest = |least: f64| {
        plc.wait_for("/api/status", |s| {
            s["recovery"]["in_s"]
                .as_f64()
                .is_some_and(|left| left > least)
        })
    };
    longest(0.5);
    longest(1.5);
    let status = longest(3.0);
    assert_eq!(status["fault"]["code"], 2);
    assert_eq!(device.outputs().coils, ON.0);

    device.connect();
    // The outputs were off before the program turned them on again.
    device.wait(|o| o.are_off());
    wait_until_on(&device);
    let status = wait_for_state(&plc, "RUN");
    assert_eq!(status["recovery"], Json::Null);
    assert!(plc.runtime.shutdown());
}

#[test]
fn a_stop_during_the_pause_means_stop_and_a_reset_means_now() {
    let device = Device::start();
    let (_project, plc) = start(&device, "after_bus_fault = \"restart\"");
    wait_until_on(&device);
    lose(&device, &plc);
    plc.wait_for("/api/status", |s| {
        s["recovery"]["in_s"]
            .as_f64()
            .is_some_and(|left| left > 7.0)
    });
    device.connect();
    plc.wait_for("/api/status", |s| s["outputs_off"] == true);
    let begin = Instant::now();
    plc.command("stop").ok();
    assert_eq!(plc.get("/api/status")["recovery"]["then"], "STOP");
    plc.command("reset").ok();
    wait_for_state(&plc, "STOP");
    assert!(begin.elapsed() < Duration::from_secs(5), "no longer pause");
    assert!(device.outputs().are_off());

    // It was in STOP before the next fault, so it comes back in STOP.
    lose(&device, &plc);
    device.connect();
    wait_for_state(&plc, "STOP");
    plc.command("start").ok();
    wait_until_on(&device);
}

#[test]
fn a_device_that_comes_later_is_enough_with_restart() {
    let device = Device::start();
    device.set(0xFF, 9);
    device.disconnect();
    let (_project, plc) = start(&device, "after_bus_fault = \"restart\"");
    let status = wait_for_state(&plc, "FAULT");
    assert_eq!(status["recovery"]["then"], "RUN");
    device.connect();
    device.wait(|o| o.are_off());
    wait_until_on(&device);
}

#[test]
fn while_the_bus_starts_the_api_answers_and_a_stop_counts() {
    let device = Device::start();
    let project = Project::on_modbus(SOURCE, device.address);
    let mut options = project.options();
    options.bus.kind = None;
    let may_start = Arc::new(AtomicBool::new(false));
    let gate = Arc::clone(&may_start);
    let runtime =
        plc_runtime::Runtime::start_with(options, |bus| Box::new(common::GatedBus::new(bus, gate)))
            .unwrap();
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    let status = plc.get("/api/status");
    assert_eq!(status["state"], "STARTING", "{status}");
    assert_eq!(status["recovery"], json!({ "then": "RUN", "in_s": null }));
    plc.command("start").refused(409);
    plc.command("reset").refused(409);
    plc.put("/api/variables/Main.A", json!({ "value": 3 })).ok();
    plc.command("stop").ok();
    may_start.store(true, Ordering::Release);
    let status = wait_for_state(&plc, "STOP");
    assert_eq!(status["fault"], Json::Null);
    assert_eq!(plc.variable("Main.A"), 3);
    plc.wait_for("/api/events", |e| {
        has_event(e, "INFO", "The PLC is in STOP")
    });
    assert_eq!(device.outputs().writes_on, 0);
}

#[test]
fn a_scan_that_took_too_long_can_be_reset_but_never_restarts_by_itself() {
    let device = Device::start();
    let project = Project::on_modbus_and(SOURCE, device.address, "after_bus_fault = \"restart\"");
    let mut options = project.options();
    options.bus.kind = None;
    options.bus.max_bus_errors = 100;
    options.min_watchdog_timeout = Duration::from_millis(500);
    let runtime = plc_runtime::Runtime::start_with(options, |bus| {
        Box::new(common::SlowBus::new(bus, 50, Duration::from_millis(700)))
    })
    .unwrap();
    let address = runtime.http_address().unwrap();
    let plc = Plc { runtime, address };
    let status = wait_for_state(&plc, "FAULT");
    assert_eq!(status["fault"]["code"], 5, "{status}");
    let text = status["fault"]["message"].as_str().unwrap();
    let time = text.strip_prefix("Watchdog: a scan took ").unwrap();
    let ms: f64 = time.split(' ').next().unwrap().parse().unwrap();
    assert!(ms >= 700.0, "{text}");
    assert_eq!(status["recovery"], Json::Null);
    device.wait(|o| o.are_off());
    assert!(plc.has_event("FAULT", "a scan took"));
    plc.wait_for("/api/status", |s| s["outputs_off"] == true);
    plc.command("reset").ok();
    wait_for_state(&plc, "STOP");
    plc.command("start").ok();
    wait_until_on(&device);
}

/// The number of the scan goes on after a fault of the bus, so the newest alarm is still first.
// A-2.3, A-2.5
#[test]
fn alarms_stay_and_keep_their_order_after_a_bus_fault() {
    let device = Device::start();
    let source = "
VAR First, Second : ALARM := (Text := 'x'); On : BOOL; END_VAR
%QX0.0 := TRUE;
%QW64 := 1234;
First(Signal := TRUE);
Second(Signal := On);
";
    let project = Project::on_modbus_and(source, device.address, "");
    let mut options = project.options();
    options.bus.kind = None;
    options.bus.max_bus_errors = 10;
    let plc = Plc::start_now(options);
    wait_until_on(&device);
    let first = plc.get("/api/alarms")["alarms"][0].clone();
    lose(&device, &plc);
    assert_eq!(plc.get("/api/alarms")["alarms"], json!([first]));
    device.connect();
    plc.wait_for("/api/status", |s| s["outputs_off"] == true);
    plc.command("reset").ok();
    wait_for_state(&plc, "STOP");
    plc.command("start").ok();
    plc.put("/api/variables/Main.On", json!({ "value": true }))
        .ok();
    let page = plc.wait_for("/api/alarms", |page| page["total"] == 2);
    assert_eq!(page["alarms"][0]["name"], "Main.Second");
    assert_eq!(page["alarms"][1], first);
}
