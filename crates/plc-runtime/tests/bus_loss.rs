//! The scan ends by itself when the fieldbus is lost. The PLC must stay reachable.

mod common;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;

use common::{Plc, Project, OFF};
use plc_runtime::bus::BusKind;
use serde_json::json;

/// A Modbus device with all inputs on. It breaks the connection when `unplug` is dropped.
struct Device {
    address: SocketAddr,
    /// The coils as they were written last.
    coils: Arc<AtomicU8>,
    unplug: Sender<()>,
}

impl Device {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let coils = Arc::new(AtomicU8::new(0));
        let (unplug, unplugged) = mpsc::channel();
        let written = Arc::clone(&coils);
        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let _ = answer_requests(stream, &unplugged, &written);
            // The listener closes here too, so a new connection fails.
        });
        Self {
            address,
            coils,
            unplug,
        }
    }
}

fn answer_requests(
    mut stream: TcpStream,
    unplugged: &Receiver<()>,
    coils: &AtomicU8,
) -> std::io::Result<()> {
    while unplugged.try_recv() != Err(mpsc::TryRecvError::Disconnected) {
        let mut header = [0; 7];
        stream.read_exact(&mut header)?;
        let mut request = vec![0; usize::from(u16::from_be_bytes([header[4], header[5]])) - 1];
        stream.read_exact(&mut request)?;
        let answer = match request[0] {
            0x02 => vec![0x02, 1, 0xFF],
            0x04 => vec![0x04, 2, 0, 100],
            0x0F => {
                coils.store(request[6], Ordering::Release);
                request[..5].to_vec()
            }
            0x10 => request[..5].to_vec(),
            other => vec![other | 0x80, 1],
        };
        header[4..6].copy_from_slice(&(answer.len() as u16 + 1).to_be_bytes());
        stream.write_all(&header)?;
        stream.write_all(&answer)?;
    }
    Ok(())
}

fn modbus_project(address: SocketAddr) -> Project {
    let project = Project::new("VAR RETAIN Seen : INT; END_VAR %QX0.0 := %IX0.7; Seen := %IW0;");
    let machine = format!(
        "[plc]\nname = \"P\"\nscan_period_us = 5000\nfieldbus = \"modbus\"\n\
         [[rack.slots]]\nslot = 0\nmodule = \"CPU\"\n\
         [[rack.slots]]\nslot = 1\nmodule = \"Modbus TCP\"\naddress_range = \"{address}\"\n"
    );
    project.write("machine.toml", machine.as_bytes());
    project
}

#[test]
fn a_lost_bus_is_a_fault_and_the_api_stays_up() {
    let device = Device::start();
    let project = modbus_project(device.address);
    let mut options = project.options();
    options.bus.kind = None; // as in the project
    let plc = Plc::start(options);
    plc.put("/api/forces/QX0.1", json!({ "value": true })).ok();
    plc.wait_for("/api/io", |io| io["dq"][0] == 3 && io["ai"][0] == 100);
    let start = std::time::Instant::now();
    while device.coils.load(Ordering::Acquire) != 3 {
        assert!(start.elapsed() < common::DEADLINE);
        thread::yield_now();
    }
    assert_eq!(plc.get("/api/status")["fieldbus"], "modbus");
    plc.put("/api/sim/inputs", json!({ "%IX0.0": true }))
        .refused(409);

    drop(device.unplug);
    let status = plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    assert_eq!(status["fault"]["code"], 4);
    let io = plc.get("/api/io");
    assert_eq!(io["dq"], json!(OFF));

    // No scan is left, so nothing can change, and the answer says what to do.
    let restart = |answer: common::Answer| {
        let text = answer.refused(409);
        assert!(text.contains("must be restarted"), "{text}");
    };
    plc.wait_for("/api/events", |e| {
        common::has_event(e, "FAULT", "Restart plc-runtime")
    });
    restart(plc.command("reset"));
    restart(plc.command("start"));
    restart(plc.put("/api/variables/Seen", json!({ "value": 1 })));
    restart(plc.put("/api/forces/QX0.2", json!({ "value": true })));
    restart(plc.call("POST", "/api/trace/rearm", b""));
    let program = common::compile("VAR RETAIN Seen : INT; END_VAR %QX0.0 := FALSE;");
    restart(plc.call("PUT", "/api/program", &program.encode()));
    plc.call("DELETE", "/api/forces", b"").ok();

    // What was there can still be read.
    assert_eq!(plc.variable("Seen"), 100);
    assert!(plc.has_event("FAULT", "connection to the fieldbus is lost"));
    let trace = plc.get("/api/trace");
    assert_eq!(trace["frozen"], true);
    let last = trace["samples"].as_array().unwrap().last().unwrap();
    assert_eq!(last["cycle"], trace["trigger_cycle"]);
    assert_eq!(last["fault_code"], 4);
    assert_eq!(last["dq"], json!(OFF));

    assert!(!plc.runtime.shutdown(), "the end was not a normal one");
    assert!(project.path().join("retain.bin").exists());
}

#[test]
fn a_bus_that_does_not_start_is_a_fault_too() {
    // Nobody listens on this port any more.
    let address = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let project = modbus_project(address);
    let mut options = project.options();
    options.bus.kind = Some(BusKind::Modbus);
    let plc = Plc::start(options);
    let status = plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    assert_eq!(status["fault"]["code"], 2);
    assert!(!plc.runtime.shutdown());
}
