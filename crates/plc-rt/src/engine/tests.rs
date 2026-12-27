use std::path::PathBuf;

use super::*;
use crate::triple_buffer::triple_buffer;

type Image = ProcessImage<2, 2, 1, 1, 1>;
type Forces = ForceTable<2, 2, 1, 1>;
type Capture = TraceCapture<2, 2, 1, 1>;

const STOPPED: u16 = 99;

/// Records what reaches the outputs, and fails in the given cycles.
#[derive(Default)]
struct TestBus {
    cycle: u64,
    init_error: Option<PlcError>,
    write_error: Option<PlcError>,
    /// The file that plays the hardware watchdog, and its content at the end of `init`.
    watchdog: Option<PathBuf>,
    watchdog_at_init: Vec<u8>,
    stop_takes: Duration,
    fail_on_cycles: Vec<(u64, PlcError)>,
    written: Vec<Image>,
    stopped: bool,
}

impl Fieldbus<2, 2, 1, 1, 1> for TestBus {
    fn init(&mut self) -> Result<(), PlcError> {
        if let Some(path) = &self.watchdog {
            self.watchdog_at_init = std::fs::read(path).unwrap();
        }
        self.init_error.map_or(Ok(()), Err)
    }
    fn read_inputs(&mut self, _image: &mut Image) -> Result<(), PlcError> {
        let now = self.cycle;
        self.cycle += 1;
        match self.fail_on_cycles.iter().find(|(c, _)| *c == now) {
            Some((_, error)) => Err(*error),
            None => Ok(()),
        }
    }
    fn write_outputs(&mut self, image: &Image) -> Result<(), PlcError> {
        self.written.push(*image);
        self.write_error.map_or(Ok(()), Err)
    }
    fn is_operational(&self) -> bool {
        !self.stopped
    }
    fn name(&self) -> &str {
        "test"
    }
    fn safe_stop(&mut self) {
        std::thread::sleep(self.stop_takes);
        self.stopped = true;
    }
}

/// Copies %IX0.0 to %QX0.0 and calls `each_scan`.
struct TestProgram<F> {
    enabled: bool,
    error: Option<PlcError>,
    each_scan: F,
}

impl<F: FnMut(u64)> TestProgram<F> {
    fn new(each_scan: F) -> Self {
        Self {
            enabled: true,
            error: None,
            each_scan,
        }
    }
}

impl<F: FnMut(u64)> PlcProgram<2, 2, 1, 1, 1> for TestProgram<F> {
    fn step(&mut self, ctx: &ScanContext, image: &mut Image) {
        let input = image.di.get(0, 0);
        image.dq.set(0, 0, input);
        (self.each_scan)(ctx.cycle);
    }
    fn outputs_enabled(&self) -> bool {
        self.enabled
    }
    fn fault_code(&self) -> u16 {
        self.error.map_or(0, |_| STOPPED)
    }
    fn on_engine_fault(&mut self, error: PlcError) {
        self.error = Some(error);
    }
}

struct Run {
    report: EngineReport,
    trace: Capture,
    last_frame: Image,
}

fn run<F: FnMut(u64)>(
    cfg: EngineConfig,
    bus: &mut TestBus,
    program: &mut TestProgram<F>,
    forces: TripleBufferReader<Forces>,
) -> Run {
    let (frames, mut frames_rx) = triple_buffer(Image::new());
    let (trace, mut trace_rx) = triple_buffer(Capture::default());
    let watchdog = bus.watchdog.clone();
    let report = CyclicEngine::new(cfg).run(
        bus,
        program,
        &AtomicBool::new(false),
        || {
            watchdog.map_or(HardwareWatchdog::disabled(), |path| {
                HardwareWatchdog::open_device(&path, 1).unwrap()
            })
        },
        ScanChannels {
            frames,
            forces,
            trace,
            trace_rearm: Arc::new(AtomicBool::new(false)),
        },
        |_, image, _, _| *image,
    );
    Run {
        report,
        trace: *trace_rx.read(),
        last_frame: *frames_rx.read(),
    }
}

fn config(max_cycles: u64) -> EngineConfig {
    EngineConfig {
        period: Duration::from_micros(200),
        watchdog_timeout: Duration::from_secs(10),
        max_cycles: Some(max_cycles),
        ..EngineConfig::default()
    }
}

fn no_forces() -> TripleBufferReader<Forces> {
    triple_buffer(Forces::new()).1
}

fn forced() -> Forces {
    let mut forces = Forces::new();
    forces.force_di(0, 0, true);
    forces.force_dq(1, 3, true);
    forces.force_aq(0, 700);
    forces
}

#[test]
fn forces_reach_program_and_bus_and_leave_nothing_behind() {
    let (mut forces, reader) = triple_buffer(forced());
    let mut bus = TestBus::default();
    // From cycle 3 on there are no forces.
    let mut program = TestProgram::new(|cycle| {
        if cycle == 2 {
            forces.publish(Forces::new());
        }
    });
    run(config(6), &mut bus, &mut program, reader);

    for image in &bus.written[..3] {
        assert_eq!(image.dq.as_bytes(), &[1, 8]);
        assert_eq!(image.aq, [700]);
    }
    for image in &bus.written[3..] {
        assert_eq!(image.dq.as_bytes(), &[0, 0]);
        assert_eq!(image.aq, [0]);
        assert_eq!(image.di.as_bytes(), &[0, 0]);
    }
}

#[test]
fn outputs_are_off_while_not_enabled_also_when_forced() {
    let mut bus = TestBus::default();
    let mut program = TestProgram::new(|_| {});
    program.enabled = false;
    let result = run(config(5), &mut bus, &mut program, triple_buffer(forced()).1);

    assert!(bus.written.len() >= 5);
    for image in &bus.written {
        assert_eq!(image.dq.as_bytes(), &[0, 0]);
        assert_eq!(image.aq, [0]);
    }
    // Forced inputs stay visible.
    assert_eq!(result.trace.len, 1);
    assert_eq!(result.trace.samples[0].di, [1, 0]);
}

#[test]
fn a_single_bus_error_is_tolerated() {
    let mut bus = TestBus {
        fail_on_cycles: vec![(1, PlcError::FieldbusFault)],
        ..TestBus::default()
    };
    let mut program = TestProgram::new(|_| {});
    let result = run(config(6), &mut bus, &mut program, no_forces());
    assert_eq!(result.report.exit_error, None);
    assert_eq!(result.report.total_bus_errors, 1);
    assert_eq!(program.error, None);
    assert!(bus.stopped);
}

/// The engine ended by itself: outputs off, bus stopped, program told, trace triggered.
fn assert_safe_end<F>(result: &Run, bus: &TestBus, program: &TestProgram<F>, error: PlcError) {
    assert_eq!(result.report.exit_error, Some(error));
    assert_eq!(program.error, Some(error));
    assert!(bus.stopped);
    let last = bus.written.last().unwrap();
    assert_eq!(last.dq.as_bytes(), &[0, 0]);
    assert_eq!(result.last_frame.dq.as_bytes(), &[0, 0]);

    let trace = &result.trace;
    assert!(trace.frozen);
    let sample = trace.samples[trace.len - 1];
    assert_eq!(trace.trigger_cycle, Some(sample.cycle));
    assert_eq!(sample.fault_code, STOPPED);
    assert_eq!(sample.dq, [0, 0]);
}

#[test]
fn bus_errors_in_a_row_end_the_scan() {
    let mut bus = TestBus {
        fail_on_cycles: (1..=3).map(|c| (c, PlcError::FieldbusFault)).collect(),
        ..TestBus::default()
    };
    let mut program = TestProgram::new(|_| {});
    let result = run(
        config(50),
        &mut bus,
        &mut program,
        triple_buffer(forced()).1,
    );
    assert_safe_end(&result, &bus, &program, PlcError::FieldbusFault);
    assert_eq!(result.trace.trigger_cycle, Some(3));
}

#[test]
fn a_lost_connection_ends_the_scan_at_once() {
    let mut bus = TestBus {
        fail_on_cycles: vec![(1, PlcError::CommunicationLost)],
        ..TestBus::default()
    };
    let mut program = TestProgram::new(|_| {});
    let result = run(
        config(50),
        &mut bus,
        &mut program,
        triple_buffer(forced()).1,
    );
    assert_safe_end(&result, &bus, &program, PlcError::CommunicationLost);
}

#[test]
fn a_bus_that_does_not_start_is_a_safe_end_too() {
    let mut bus = TestBus {
        init_error: Some(PlcError::FieldbusNotInitialized),
        ..TestBus::default()
    };
    let mut program = TestProgram::new(|_| {});
    let result = run(config(50), &mut bus, &mut program, no_forces());
    assert_safe_end(&result, &bus, &program, PlcError::FieldbusNotInitialized);
}

#[test]
fn overruns_in_a_row_end_the_scan() {
    let cfg = EngineConfig {
        max_consecutive_overruns: Some(2),
        ..config(1_000)
    };
    let mut bus = TestBus::default();
    let mut program = TestProgram::new(|_| std::thread::sleep(Duration::from_micros(500)));
    let result = run(cfg, &mut bus, &mut program, triple_buffer(forced()).1);
    let error = PlcError::ScanOverrunLimit { consecutive: 2 };
    assert_safe_end(&result, &bus, &program, error);
}

#[test]
fn the_program_waits_for_the_first_inputs() {
    let mut bus = TestBus {
        fail_on_cycles: (0..2).map(|c| (c, PlcError::FieldbusFault)).collect(),
        ..TestBus::default()
    };
    let mut scans = Vec::new();
    let mut program = TestProgram::new(|cycle| scans.push(cycle));
    let result = run(config(5), &mut bus, &mut program, triple_buffer(forced()).1);
    assert_eq!(result.report.exit_error, None);
    assert_eq!(scans, [2, 3, 4]);
    // Forced outputs stay off too.
    for image in &bus.written[..2] {
        assert_eq!(image.dq.as_bytes(), &[0, 0]);
        assert_eq!(image.aq, [0]);
    }
    assert_eq!(bus.written[2].dq.as_bytes(), &[1, 8]);
}

#[test]
fn a_scan_with_two_bus_errors_counts_once() {
    let mut bus = TestBus {
        fail_on_cycles: (1..10).map(|c| (c, PlcError::FieldbusFault)).collect(),
        ..TestBus::default()
    };
    bus.write_error = Some(PlcError::FieldbusFault);
    let mut program = TestProgram::new(|_| {});
    // Cycle 0 has only the write error, 1 and 2 have both.
    let result = run(config(50), &mut bus, &mut program, no_forces());
    assert_eq!(result.report.exit_error, Some(PlcError::FieldbusFault));
    assert_eq!(result.report.total_bus_errors, 3);
    assert_eq!(result.trace.trigger_cycle, Some(2));
}

/// Removes the file at the end.
struct WatchdogFile(PathBuf);

impl WatchdogFile {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("plc-rt-{name}-{}", std::process::id()));
        std::fs::write(&path, b"").unwrap();
        Self(path)
    }

    /// Everything that was written to the watchdog.
    fn content(&self) -> Vec<u8> {
        std::fs::read(&self.0).unwrap()
    }
}

impl Drop for WatchdogFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_hardware_watchdog_runs_from_the_first_scan_to_the_end_of_a_slow_stop() {
    let file = WatchdogFile::new("slow-stop");
    let mut bus = TestBus {
        watchdog: Some(file.0.clone()),
        stop_takes: Duration::from_secs(2), // the watchdog allows 1 s
        ..TestBus::default()
    };
    let mut program = TestProgram::new(|_| {});
    run(config(1), &mut bus, &mut program, no_forces());
    assert_eq!(bus.watchdog_at_init, b"");
    let content = file.content();
    let (last, before) = content.split_last().unwrap();
    assert_eq!(*last, b'V');
    assert!(before.iter().all(|&b| b == 0));
    // One in the scan, one before the stop, and a few during the stop.
    assert!(before.len() >= 4, "{}", before.len());
}

#[cfg(target_os = "linux")]
#[test]
fn a_stop_that_hangs_is_not_kept_alive() {
    let file = WatchdogFile::new("hang");
    let mut watchdog = HardwareWatchdog::open_device(&file.0, 1).unwrap();
    let limit = Duration::from_millis(10);
    let mut at_limit = 0;
    watchdog.keep_alive_during(limit, || {
        std::thread::sleep(Duration::from_millis(600));
        at_limit = file.content().len();
        std::thread::sleep(Duration::from_millis(600));
    });
    assert_eq!(file.content().len(), at_limit);
}

#[cfg(target_os = "linux")]
#[test]
fn a_watchdog_trip_leaves_the_hardware_watchdog_armed() {
    let file = WatchdogFile::new("trip");
    let cfg = EngineConfig {
        period: Duration::from_millis(1),
        watchdog_timeout: Duration::from_millis(1),
        overrun_policy: OverrunPolicy::SkipMissedCycles,
        ..config(1_000_000)
    };
    let mut bus = TestBus {
        watchdog: Some(file.0.clone()),
        ..TestBus::default()
    };
    // A scan starts one period after the end of one that took too long, or a little later.
    let mut program = TestProgram::new(|_| std::thread::sleep(Duration::from_millis(3)));
    let result = run(cfg, &mut bus, &mut program, no_forces());
    assert_eq!(result.report.exit_error, Some(PlcError::WatchdogTimeout));
    assert!(!file.content().contains(&b'V'));
}

#[test]
fn a_bus_that_does_not_start_leaves_the_hardware_watchdog_closed() {
    let mut bus = TestBus {
        init_error: Some(PlcError::FieldbusNotInitialized),
        ..TestBus::default()
    };
    let mut program = TestProgram::new(|_| {});
    CyclicEngine::new(config(1)).run(
        &mut bus,
        &mut program,
        &AtomicBool::new(false),
        || panic!("no scan ran"),
        ScanChannels {
            frames: triple_buffer(0).0,
            forces: no_forces(),
            trace: triple_buffer(Capture::default()).0,
            trace_rearm: Arc::new(AtomicBool::new(false)),
        },
        |_, _, _, _| 0,
    );
}
