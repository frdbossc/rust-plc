use std::time::{Duration, Instant};

use plc_core::{Fieldbus, PlcError};
use plc_project::{AfterBusFault, Limits, MachineConfig, PlcConfig};

use super::*;
use crate::bus::BusKind;
use crate::service::{ServiceError, Setup};
use crate::state::State;
use crate::Image;

/// Panics in its 5th scan.
struct PanicBus {
    scans: u32,
    stopped: Arc<AtomicBool>,
}

impl Fieldbus<8, 8, 8, 8, 2> for PanicBus {
    fn init(&mut self) -> Result<(), PlcError> {
        Ok(())
    }
    fn read_inputs(&mut self, _image: &mut Image) -> Result<(), PlcError> {
        self.scans += 1;
        assert!(self.scans < 5, "this panic is part of the test");
        Ok(())
    }
    fn write_outputs(&mut self, _image: &Image) -> Result<(), PlcError> {
        Ok(())
    }
    fn safe_stop(&mut self) {
        self.stopped
            .store(true, std::sync::atomic::Ordering::Release);
    }
    fn is_operational(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        "panic"
    }
}

#[test]
fn a_panic_in_the_scan_stops_the_bus_and_leaves_the_service_up() {
    let period = Duration::from_millis(1);
    let (service, side) = Service::new(Setup {
        config: MachineConfig {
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
            slots: Vec::new(),
        },
        tags: Vec::new(),
        artifact: plc_lang::compile("%QX0.0 := TRUE;").unwrap(),
        period,
        start: State::Run,
        bus: BusKind::Sim,
        sim: None,
        bus_status: None,
        retain_path: PathBuf::new(),
    });
    let service = Arc::new(service);
    let stopped = Arc::new(AtomicBool::new(false));
    let bus = Box::new(PanicBus {
        scans: 0,
        stopped: Arc::clone(&stopped),
    });
    let config = ScanConfig {
        engine: EngineConfig {
            period,
            watchdog_timeout: Duration::from_secs(10),
            ..EngineConfig::default()
        },
        rt: RtConfig {
            cpu_core: None,
            fifo_priority: None,
            lock_memory: false,
            prefault_stack_bytes: 0,
        },
        hw_watchdog: None,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let start = Instant::now();
    let pulse = Arc::new(Pulse::new(Duration::MAX));
    spawn(config, bus, side, Arc::clone(&service), stop, pulse)
        .unwrap()
        .join()
        .unwrap();
    assert!(start.elapsed() < Duration::from_secs(30));

    assert!(stopped.load(std::sync::atomic::Ordering::Acquire));
    let status = service.status();
    assert_eq!(status.state, "FAULT");
    assert_eq!(status.fault.unwrap().code, 7);
    assert_eq!(service.io().dq, [0; 8]);
    assert!(service.trace().frozen);
    let refused = service.command("reset").unwrap_err();
    assert!(matches!(refused, ServiceError::Conflict(_)));
    assert!(refused.text().contains("must be restarted"));
}
