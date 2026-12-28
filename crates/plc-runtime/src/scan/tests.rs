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
    assert_eq!(service.io().unwrap().dq, [0; 8]);
    assert!(service.trace().frozen);
    // The values are those of the last scan, and retained ones would be saved.
    assert_eq!(service.variable("Main.Scans").unwrap().value, 4);
    let refused = service.command("reset").unwrap_err();
    assert!(matches!(refused, ServiceError::Conflict(_)));
    assert!(refused.text().contains("must be restarted"));
}

/// With everything as the service makes it. The tests in `tests/parts` do the same with a bus that
/// fails and with programs that come and go.
#[test]
fn a_run_of_the_whole_engine_allocates_and_frees_nothing() {
    let period = Duration::from_micros(200);
    let mut bus = plc_sim::SimulatedFieldbus::new(period);
    let mut setup = setup(compile(
        "VAR RETAIN Count : INT; END_VAR VAR Delay : TON; Text : STRING; END_VAR
         Count := Count + 1; Delay(IN := %IX0.0, PT := T#1ms); %QX0.0 := Delay.Q;
         Text := CONCAT(INT_TO_STRING(Count), 'x');",
    ));
    setup.period = period;
    setup.sim = Some(bus.inputs());
    let (service, side) = Service::new(setup);
    let ScanSide {
        mut host,
        mut channels,
    } = side;
    bus.inputs().set_digital(0, 0, true);
    bus.init().unwrap();
    let config = EngineConfig {
        period,
        watchdog_timeout: Duration::from_secs(30),
        max_cycles: Some(300), // more than the trace holds
        ..EngineConfig::default()
    };
    let pulse = Arc::new(Pulse::new(Duration::MAX));
    let mut engine: Engine = CyclicEngine::new(config, pulse);
    let work = allocation_counter::measure(|| {
        let stop = AtomicBool::new(false);
        engine.idle(&mut host, &mut channels, make_frame);
        host.bus_started();
        let report = engine.run(
            &mut bus,
            &mut host,
            &stop,
            HardwareWatchdog::disabled,
            &mut channels,
            make_frame,
        );
        assert_eq!(report.exit_error, None);
    });
    assert_eq!((work.count_total, work.count_current), (0, 0));
    assert_eq!(service.frame().cycle, 300);
    assert_eq!(service.io().unwrap().dq[0], 0, "off at the end");
}
