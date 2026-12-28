//! A scan that never returns. The PLC process then has to end, so it runs in a child process: this
//! test program starts itself again with only `the_child`.

mod common;
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::{send, Project};
use device::Device;
use plc_runtime::hang::EXIT_HANG;
use plc_runtime::Runtime;
use serde_json::Value as Json;

const FOLDER: &str = "PLC_TEST_HANG_FOLDER";

/// Runs the project in the folder, and hangs in a scan as soon as the file `hang` is there.
#[test]
#[ignore = "started by the other tests"]
fn the_child() {
    let folder = PathBuf::from(env::var_os(FOLDER).expect("not to be run by hand"));
    let mut options = common::options(folder.clone());
    options.bus.kind = None;
    options.bus.max_bus_errors = 100; // a busy PC is not the subject here
    options.min_watchdog_timeout = Duration::from_millis(500);
    let runtime = Runtime::start_with(options, |bus| {
        Box::new(common::HangingBus::new(bus, folder.join("hang")))
    })
    .unwrap();
    let address = runtime.http_address().unwrap().to_string();
    std::fs::write(folder.join("address.tmp"), address).unwrap();
    std::fs::rename(folder.join("address.tmp"), folder.join("address")).unwrap();
    loop {
        thread::park(); // only the hang ends this process
    }
}

struct Plc {
    project: Project,
    child: Child,
    address: SocketAddr,
}

impl Plc {
    /// With its outputs on.
    fn start(device: &Device) -> Self {
        let project = Project::on_modbus("%QX0.0 := TRUE; %QW64 := 7;", device.address);
        let child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "the_child", "--ignored", "--nocapture"])
            .env(FOLDER, project.path())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let start = Instant::now();
        let address = loop {
            if let Ok(text) = std::fs::read_to_string(project.path().join("address")) {
                break text.parse().unwrap();
            }
            assert!(start.elapsed() < common::DEADLINE);
            thread::sleep(Duration::from_millis(5));
        };
        device.wait(|o| (o.coils, o.register) == (1, 7));
        Self {
            project,
            child,
            address,
        }
    }

    fn hang(&self) {
        self.project.write("hang", b"");
    }

    fn status(&self) -> Json {
        let host = format!("Host: {}", self.address);
        send(self.address, "GET", "/api/status", &[&host], b"").json()
    }

    /// The exit code, and what was on stderr.
    fn end(mut self) -> (Option<i32>, String) {
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            if start.elapsed() > common::DEADLINE {
                self.child.kill().unwrap();
                panic!("still running");
            }
            thread::sleep(Duration::from_millis(5));
        }
        let output = self.child.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        (output.status.code(), stderr)
    }
}

#[test]
fn a_hang_turns_the_outputs_off_and_ends_the_process() {
    let device = Device::start();
    let plc = Plc::start(&device);
    plc.hang();
    let start = Instant::now();
    device.wait(|o| o.are_off());
    let (code, stderr) = plc.end();
    let time = start.elapsed();
    assert_eq!(code, Some(EXIT_HANG), "{stderr}");
    assert!(device.outputs().are_off());
    assert!(stderr.contains("FAULT 8: The scan hangs"), "{stderr}");
    assert!(
        stderr.contains("The outputs are off. The process ends"),
        "{stderr}"
    );
    // The watchdog time is 0.5 s, and a hang is 1 s more. The rest is for a busy PC.
    assert!(time < Duration::from_secs(8), "{time:?}");
}

#[test]
fn without_the_device_the_state_is_fault_until_the_process_ends() {
    let device = Device::start();
    let plc = Plc::start(&device);
    plc.hang();
    // Longer than the hang takes to be noticed: nobody can turn these outputs off.
    device.disconnect();
    let start = Instant::now();
    let status = loop {
        let status = plc.status();
        if status["state"] == "FAULT" {
            break status;
        }
        assert!(start.elapsed() < common::DEADLINE, "{status}");
        thread::sleep(Duration::from_millis(5));
    };
    assert_eq!(status["fault"]["code"], 8);
    assert_eq!(status["outputs_off"], false);
    assert_eq!(status["recovery"], Json::Null);
    let host = format!("Host: {}", plc.address);
    let body = br#"{"command":"reset"}"#;
    let refused = send(plc.address, "POST", "/api/command", &[&host], body).refused(409);
    assert!(refused.contains("must be restarted"), "{refused}");
    let (code, stderr) = plc.end();
    assert_eq!(code, Some(EXIT_HANG), "{stderr}");
    assert!(
        stderr.contains("not confirmed that its outputs are off"),
        "{stderr}"
    );
    assert!(start.elapsed() < Duration::from_secs(20));
}

#[test]
fn an_online_change_does_not_hide_a_hang() {
    let device = Device::start();
    let plc = Plc::start(&device);
    let host = format!("Host: {}", plc.address);
    let change = |number: u16| {
        let program = common::compile(&format!("%QX0.0 := TRUE; %QW64 := {number};"));
        send(
            plc.address,
            "PUT",
            "/api/program",
            &[&host],
            &program.encode(),
        )
    };
    for number in 10..30 {
        change(number).ok();
    }
    device.wait(|o| (o.coils, o.register) == (1, 29));
    plc.hang();
    let start = Instant::now();
    // The scan can't take this one, and nobody says that it did.
    while change(50).status == 200 {
        assert!(start.elapsed() < common::DEADLINE);
    }
    device.wait(|o| o.are_off());
    let (code, stderr) = plc.end();
    assert_eq!(code, Some(EXIT_HANG), "{stderr}");
    assert!(stderr.contains("FAULT 8: The scan hangs"), "{stderr}");
}
