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
    fail_on_cycles: Vec<(u64, PlcError)>,
    written: Vec<Image>,
    stopped: bool,
}

impl Fieldbus<2, 2, 1, 1, 1> for TestBus {
    fn init(&mut self) -> Result<(), PlcError> {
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
        Ok(())
    }
    fn is_operational(&self) -> bool {
        !self.stopped
    }
    fn name(&self) -> &str {
        "test"
    }
    fn safe_stop(&mut self) {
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
    let report = CyclicEngine::new(cfg).run(
        bus,
        program,
        &AtomicBool::new(false),
        HardwareWatchdog::disabled(),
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
