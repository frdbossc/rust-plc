use std::time::{Duration, Instant};

use plc_core::{Fieldbus, PlcError};

use super::*;
use crate::service::testing::{compile, setup};
use crate::service::ServiceError;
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
    let source = "VAR Scans : INT; END_VAR Scans := Scans + 1; %QX0.0 := TRUE;";
    let (service, side) = Service::new(setup(compile(source)));
    let service = Arc::new(service);
    let stopped = Arc::new(AtomicBool::new(false));
    let bus = Box::new(PanicBus {
        scans: 0,
        stopped: Arc::clone(&stopped),
    });
    let config = ScanConfig {
        engine: EngineConfig {
            period: Duration::from_millis(1),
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
    // The values are those of the last scan, and retained ones would be saved.
    assert_eq!(service.variable("Main.Scans").unwrap().value, 4);
    let refused = service.command("reset").unwrap_err();
    assert!(matches!(refused, ServiceError::Conflict(_)));
    assert!(refused.text().contains("must be restarted"));
}
