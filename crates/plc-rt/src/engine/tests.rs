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
    write_error: Option<PlcError>,
    /// The file that plays the hardware watchdog.
    watchdog: Option<PathBuf>,
    stop_takes: Duration,
    fail_on_cycles: Vec<(u64, PlcError)>,
    written: Vec<Image>,
    stopped: bool,
}

impl Fieldbus<2, 2, 1, 1, 1> for TestBus {
    fn init(&mut self) -> Result<(), PlcError> {
        unreachable!("starting the bus is not the job of the engine")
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
    /// What it knew at each `on_engine_end`: the error, and the first byte of the outputs.
    ends: Vec<(Option<PlcError>, u8)>,
    each_scan: F,
}

impl<F: FnMut(u64)> TestProgram<F> {
    fn new(each_scan: F) -> Self {
        Self {
            enabled: true,
            error: None,
            ends: Vec::new(),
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
    fn on_engine_end(&mut self, image: &Image) {
        self.ends.push((self.error, image.dq.byte(0)));
    }
}

struct Run {
    report: EngineReport,
    trace: Capture,
    last_frame: Image,
}

fn engine(cfg: EngineConfig) -> CyclicEngine<2, 2, 1, 1, 1> {
    CyclicEngine::new(cfg, Arc::new(Pulse::new(Duration::MAX)))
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
    let mut channels = ScanChannels {
        frames,
        forces,
        trace,
        trace_rearm: Arc::new(AtomicBool::new(false)),
    };
    let report = engine(cfg).run(
        bus,
        program,
        &AtomicBool::new(false),
        || {
            watchdog.map_or(HardwareWatchdog::disabled(), |path| {
                HardwareWatchdog::open_device(&path, 1).unwrap()
            })
        },
        &mut channels,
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
fn the_program_is_told_about_every_end_once_with_its_outputs_off() {
    for error in [None, Some(PlcError::CommunicationLost)] {
        let mut bus = TestBus {
            fail_on_cycles: error.map(|error| (3, error)).into_iter().collect(),
            ..TestBus::default()
        };
        let mut program = TestProgram::new(|_| {});
        let result = run(config(6), &mut bus, &mut program, triple_buffer(forced()).1);
        assert_eq!(result.report.exit_error, error);
        assert_eq!(program.ends, [(error, 0)]);
    }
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

#[test]
fn a_scan_that_takes_too_long_ends_with_the_measured_time() {
    let file = WatchdogFile::new("long");
    let cfg = EngineConfig {
        watchdog_timeout: Duration::from_millis(50),
        ..config(1_000)
    };
    let mut bus = TestBus {
        watchdog: cfg!(target_os = "linux").then(|| file.0.clone()),
        ..TestBus::default()
    };
    let mut program = TestProgram::new(|cycle| {
        if cycle == 3 {
            std::thread::sleep(Duration::from_millis(60));
        }
    });
    let result = run(cfg, &mut bus, &mut program, triple_buffer(forced()).1);
    let error = result.report.exit_error.unwrap();
    // A busy PC may hold up any scan, so only the time is certain.
    let (PlcError::ScanTooLong { us } | PlcError::ScanLate { us }) = error else {
        panic!("{error:?}");
    };
    assert!(us > 50_000, "{us}");
    assert_safe_end(&result, &bus, &program, error);
    // The thread is alive and the outputs are off, so the PC needs no reset.
    if cfg!(target_os = "linux") {
        assert_eq!(file.content().last(), Some(&b'V'));
    }
}

#[test]
fn a_second_run_goes_on_where_the_first_ended() {
    let (frames, mut frames_rx) = triple_buffer((0, Image::new()));
    let (mut forces, forces_rx) = triple_buffer(Forces::new());
    let (trace, mut trace_rx) = triple_buffer(Capture::default());
    let rearm = Arc::new(AtomicBool::new(false));
    let mut channels = ScanChannels {
        frames,
        forces: forces_rx,
        trace,
        trace_rearm: Arc::clone(&rearm),
    };
    let mut engine = engine(config(20));
    let stop = AtomicBool::new(false);
    let make_frame = |cycle, image: &Image, _: &_, _: &_| (cycle, *image);
    let mut lost = TestBus {
        fail_on_cycles: vec![(5, PlcError::CommunicationLost)],
        ..TestBus::default()
    };
    let mut program = TestProgram::new(|_| {});
    let report = engine.run(
        &mut lost,
        &mut program,
        &stop,
        HardwareWatchdog::disabled,
        &mut channels,
        make_frame,
    );
    assert_eq!(report.exit_error, Some(PlcError::CommunicationLost));

    // Between two runs: forces and requests work, and outputs stay off.
    forces.publish(forced());
    engine.idle(&mut program, &mut channels, make_frame);
    let (cycle, image) = *frames_rx.read();
    assert_eq!(cycle, 5);
    assert_eq!(image.di.as_bytes(), &[1, 0]);
    assert_eq!(image.dq.as_bytes(), &[0, 0]);
    assert!(trace_rx.read().frozen);
    rearm.store(true, Ordering::Release);
    engine.idle(&mut program, &mut channels, make_frame);
    assert_eq!(trace_rx.read().len, 0);
    assert!(!trace_rx.read().frozen);

    program.error = None;
    let mut good = TestBus::default();
    let report = engine.run(
        &mut good,
        &mut program,
        &stop,
        HardwareWatchdog::disabled,
        &mut channels,
        make_frame,
    );
    assert_eq!(report.exit_error, None);
    assert_eq!(good.written.len(), 15 + 1); // cycles 5 to 19, and zeros at the end
    assert_eq!(good.written[0].dq.as_bytes(), &[1, 8]);
}

#[test]
fn elapsed_time_reflects_real_overrun_duration() {
    struct Recorder {
        samples: Vec<(u64, f64)>,
    }
    impl PlcProgram<2, 2, 1, 1, 1> for Recorder {
        fn step(&mut self, ctx: &ScanContext, _image: &mut Image) {
            self.samples.push((ctx.elapsed_ns, ctx.dt_secs));
            if ctx.cycle == 1 {
                std::thread::sleep(Duration::from_millis(30));
            }
        }
    }

    let (frames, _) = triple_buffer(Image::new());
    let (trace, _) = triple_buffer(Capture::default());
    let mut channels = ScanChannels {
        frames,
        forces: no_forces(),
        trace,
        trace_rearm: Arc::new(AtomicBool::new(false)),
    };
    let mut bus = TestBus::default();
    let mut program = Recorder {
        samples: Vec::new(),
    };
    let cfg = EngineConfig {
        period: Duration::from_millis(1),
        watchdog_timeout: Duration::from_secs(10),
        max_cycles: Some(4),
        max_consecutive_overruns: None,
        ..EngineConfig::default()
    };
    let report = engine(cfg).run(
        &mut bus,
        &mut program,
        &AtomicBool::new(false),
        HardwareWatchdog::disabled,
        &mut channels,
        |_, image, _, _| *image,
    );
    assert_eq!(report.exit_error, None);
    assert_eq!(program.samples.len(), 4);
    assert_eq!(program.samples[0].0, 1_000_000);
    // Scan 1 slept 30 ms, so scan 2 sees real elapsed time >= 25 ms.
    let (overrun_ns, overrun_secs) = program.samples[2];
    assert!(overrun_ns >= 25_000_000, "got {overrun_ns} ns");
    assert!(overrun_secs >= 0.025, "got {overrun_secs} s");
}
