//! Many faults and recoveries in one process leave nothing behind. This file has one test, because
//! it counts what the whole process uses.
#![cfg(target_os = "linux")]

mod common;
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use common::{Plc, Project};
use device::Device;

const ROUNDS: usize = 30;
/// A connection may be just open or just closed at the moment of counting. Something that stays
/// behind after each recovery gives `ROUNDS` more, far above this.
const MARGIN: usize = ROUNDS / 5;

#[derive(Copy, Clone, Debug)]
struct Usage {
    threads: usize,
    files: usize,
    memory_kib: usize,
}

fn usage() -> Usage {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let value = |name: &str| -> usize {
        let line = status.lines().find(|line| line.starts_with(name)).unwrap();
        line.split_whitespace().nth(1).unwrap().parse().unwrap()
    };
    Usage {
        threads: value("Threads:"),
        files: fs::read_dir("/proc/self/fd").unwrap().count(),
        memory_kib: value("VmRSS:"),
    }
}

/// The threads of the test device and of the HTTP server end a little later.
fn settled(most: Usage) -> Usage {
    let start = Instant::now();
    loop {
        let now = usage();
        let is_settled = now.threads <= most.threads + MARGIN && now.files <= most.files + MARGIN;
        if is_settled || start.elapsed() > common::DEADLINE {
            return now;
        }
        thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn faults_and_recoveries_leave_no_threads_files_or_memory() {
    let device = Device::start();
    let project = Project::on_modbus("%QX0.0 := TRUE; %QW64 := 7;", device.address);
    let mut options = project.options();
    options.bus.kind = None;
    options.bus.max_bus_errors = 20; // a busy PC may be late a few times
    let plc = Plc::start(options);
    let round = || {
        let status = plc.get("/api/status");
        if status["state"] == "STOP" {
            plc.command("start").ok();
        }
        device.wait(|o| (o.coils, o.register) == (1, 7));
        device.disconnect();
        plc.wait_for("/api/status", |s| s["state"] == "FAULT");
        device.connect();
        plc.wait_for("/api/status", |s| s["outputs_off"] == true);
        plc.command("reset").ok();
        plc.wait_for("/api/status", |s| s["state"] == "STOP");
    };
    for _ in 0..3 {
        round();
    }
    let before = usage();
    for _ in 0..ROUNDS {
        round();
    }
    let after = settled(before);
    let is_settled =
        after.threads <= before.threads + MARGIN && after.files <= before.files + MARGIN;
    assert!(is_settled, "{before:?}, {after:?}");
    let more = after.memory_kib.saturating_sub(before.memory_kib);
    assert!(more < 4096, "{before:?}, {after:?}");
}
