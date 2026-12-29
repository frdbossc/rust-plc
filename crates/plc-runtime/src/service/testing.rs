//! For the unit tests of all modules.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use plc_core::{PlcProgram, ScanContext};
use plc_project::{AfterBusFault, Limits, MachineConfig, PlcConfig};
use plc_rt::JitterSnapshot;
use plc_sim::SimulatedFieldbus;
use plc_vm::Artifact;

use super::{ChangeView, Result, ScanSide, Service, Setup};
use crate::bus::BusKind;
use crate::state::State;
use crate::Image;

const PERIOD: Duration = Duration::from_millis(1);

/// A whole program, or only variables and statements of a PROGRAM `Main`.
pub fn compile(source: &str) -> Artifact {
    let text = match source.contains("PROGRAM") {
        true => source.to_string(),
        false => format!("PROGRAM Main\n{source}\nEND_PROGRAM"),
    };
    let file = plc_lang::SourceFile {
        path: "src/main.st".to_string(),
        text: text.into_bytes(),
    };
    let output = plc_lang::compile(&[file], &plc_lang::Limits::default());
    let artifact = output.artifact;
    let artifact = artifact.unwrap_or_else(|| panic!("{:?}", output.diagnostics));
    Artifact::decode(&artifact.encode()).unwrap()
}

pub fn setup(artifact: Artifact) -> Setup {
    Setup {
        config: MachineConfig {
            format_version: plc_project::FORMAT_VERSION,
            plc: PlcConfig {
                name: "Test".to_string(),
                model: String::new(),
                scan_period_us: 1_000,
                fieldbus: "sim".to_string(),
                interface: String::new(),
                dc_sync0: false,
                after_bus_fault: AfterBusFault::Stay,
            },
            limits: Limits::default(),
            tasks: Vec::new(),
            slots: Vec::new(),
            safe_outputs: Vec::new(),
        },
        tags: Vec::new(),
        artifact,
        period: PERIOD,
        start: State::Run,
        bus: BusKind::Sim,
        sim: Some(SimulatedFieldbus::new(PERIOD).inputs()),
        bus_status: None,
        retain_path: PathBuf::new(),
    }
}

/// The scan never runs, as when it hangs.
pub fn without_scan() -> (Service, ScanSide) {
    Service::new(setup(compile("VAR A : INT; END_VAR A := 1;")))
}

/// An online change, as HTTP and MCP do it.
pub fn change(service: &Service, artifact: &Artifact) -> Result<ChangeView> {
    let upload = service.begin_upload()?;
    service.change_program(&upload, &artifact.encode())
}

/// Calls `work` while another thread scans, without a bus and without an engine.
pub fn scanning(setup: Setup, work: impl FnOnce(&Service)) {
    let (service, mut scan) = Service::new(setup);
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            let mut image = Image::new();
            scan.host.bus_started();
            for cycle in 1.. {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                let ctx = ScanContext {
                    monotonic_ns: plc_rt::monotonic_now_ns(),
                    ..ScanContext::default()
                };
                scan.host.step(&ctx, &mut image);
                let frame = scan.host.frame(cycle, &image, &JitterSnapshot::default());
                scan.channels.frames.publish(frame);
                thread::sleep(PERIOD);
            }
        });
        // Also when `work` panics, or the scope would wait for ever.
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Ordering::Release);
            }
        }
        let _stop = Stop(&stop);
        work(&service);
    });
}
