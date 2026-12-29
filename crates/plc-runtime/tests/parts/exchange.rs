//! Programs that are exchanged while the real engine scans, with a bus that fails.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use allocation_counter::measure;
use plc_core::{Fieldbus, PlcError};
use plc_rt::{
    spsc_channel, triple_buffer, CyclicEngine, EngineConfig, HardwareWatchdog, JitterSnapshot,
    Pulse, ScanChannels, SpscProducer, TripleBufferReader,
};
use plc_runtime::desk::{Desk, Result, Scan};
use plc_runtime::host::{Answer, Command, Frame, ProgramHost, Request, Requests, REQUEST_QUEUE};
use plc_runtime::program::{Acknowledge, Outcome, ProgramFrame, Write};
use plc_runtime::service::ServiceError;
use plc_runtime::state::{Machine as States, State};
use plc_runtime::{Forces, Image, Trace};
use plc_vm::{Artifact, Value};
use serde_json::json;

use crate::bench::{counting, machine};

const PERIOD: Duration = Duration::from_micros(250);
/// A test only waits this long when it fails.
const DEADLINE: Duration = Duration::from_secs(30);

/// What a test does to the bus, and what the bus saw.
#[derive(Default)]
struct Wire {
    /// The next exchange fails, and every start after that.
    is_cut: AtomicBool,
    /// Set while the bus may not start yet.
    is_held: AtomicBool,
    starts: AtomicU64,
    /// Exchanges in which `%QB1` was not 0.
    writes_on: AtomicU64,
    /// Set when outputs were on before a scan of this run, which must never happen.
    was_on_too_early: AtomicBool,
}

struct TestBus {
    wire: Arc<Wire>,
    is_first: bool,
}

impl Fieldbus<8, 8, 8, 8, 2> for TestBus {
    fn init(&mut self) -> std::result::Result<(), PlcError> {
        while self.wire.is_held.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(1));
        }
        if self.wire.is_cut.load(Ordering::Acquire) {
            return Err(PlcError::FieldbusNotInitialized);
        }
        self.wire.starts.fetch_add(1, Ordering::AcqRel);
        self.is_first = true;
        Ok(())
    }
    fn read_inputs(&mut self, _image: &mut Image) -> std::result::Result<(), PlcError> {
        if self.wire.is_cut.load(Ordering::Acquire) {
            return Err(PlcError::CommunicationLost);
        }
        self.is_first = false;
        Ok(())
    }
    fn write_outputs(&mut self, image: &Image) -> std::result::Result<(), PlcError> {
        if image.dq.byte(1) != 0 {
            self.wire.writes_on.fetch_add(1, Ordering::AcqRel);
            if self.is_first {
                self.wire.was_on_too_early.store(true, Ordering::Release);
            }
        }
        Ok(())
    }
    fn safe_stop(&mut self) {}
    fn is_operational(&self) -> bool {
        true
    }
    fn name(&self) -> &str {
        "test"
    }
}

/// A desk with a scan thread, as the service and `scan.rs` have it, with a bus that tests control.
struct Plc {
    desk: Desk,
    wire: Arc<Wire>,
    frames: Mutex<TripleBufferReader<Frame>>,
    requests: Mutex<(SpscProducer<Request, REQUEST_QUEUE>, u32)>,
    stop: Arc<AtomicBool>,
    scan: Mutex<Option<JoinHandle<()>>>,
}

fn make_frame(cycle: u64, image: &Image, host: &ProgramHost, jitter: &JitterSnapshot) -> Frame {
    host.frame(cycle, image, jitter)
}

impl Plc {
    fn start(artifact: &Artifact, wire: Wire) -> Plc {
        let (desk, scan) = Desk::new(artifact.clone(), machine(artifact));
        let (requests, changes) = spsc_channel();
        let (_, stops) = spsc_channel();
        let lines = Requests { changes, stops };
        let mut host = ProgramHost::new(scan, lines, States::new(State::Run, false));
        let first = host.frame(0, &Image::new(), &JitterSnapshot::default());
        let (frame_writer, frames) = triple_buffer(first);
        let (trace, _) = triple_buffer(Trace::default());
        let mut channels = ScanChannels {
            frames: frame_writer,
            forces: triple_buffer(Forces::new()).1,
            trace,
            trace_rearm: Arc::new(AtomicBool::new(false)),
        };
        let config = EngineConfig {
            period: PERIOD,
            watchdog_timeout: DEADLINE,
            hang_timeout: DEADLINE,
            ..EngineConfig::default()
        };
        let mut engine = CyclicEngine::new(config, Arc::new(Pulse::new(DEADLINE)));
        let wire = Arc::new(wire);
        let mut bus = TestBus {
            wire: Arc::clone(&wire),
            is_first: true,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let is_stopping = Arc::clone(&stop);
        let scan = thread::spawn(move || {
            while !is_stopping.load(Ordering::Acquire) {
                let started = thread::scope(|scope| {
                    let starter = scope.spawn(|| bus.init());
                    while !starter.is_finished() {
                        engine.idle(&mut host, &mut channels, make_frame);
                        thread::sleep(Duration::from_micros(200));
                    }
                    starter.join().unwrap()
                });
                match started {
                    Err(error) => host.bus_did_not_start(error),
                    Ok(()) => {
                        host.bus_started();
                        // From the first scan to the end of the run nothing is allocated or
                        // freed, however many programs come and go.
                        let work = measure(|| {
                            engine.run(
                                &mut bus,
                                &mut host,
                                &is_stopping,
                                HardwareWatchdog::disabled,
                                &mut channels,
                                make_frame,
                            );
                        });
                        assert_eq!((work.count_total, work.count_current), (0, 0));
                    }
                }
                while host.state() != State::Starting && !is_stopping.load(Ordering::Acquire) {
                    let work = measure(|| engine.idle(&mut host, &mut channels, make_frame));
                    assert_eq!((work.count_total, work.count_current), (0, 0));
                    thread::sleep(Duration::from_micros(200));
                }
            }
        });
        Plc {
            desk,
            wire,
            frames: Mutex::new(frames),
            requests: Mutex::new((requests, 0)),
            stop,
            scan: Mutex::new(Some(scan)),
        }
    }

    fn frame(&self) -> Frame {
        *self.frames.lock().unwrap().read()
    }

    fn wait_frame(&self, done: impl Fn(&Frame) -> bool) -> Result<Frame> {
        let start = Instant::now();
        loop {
            let has_ended = self.has_ended();
            let frame = self.frame();
            if done(&frame) {
                return Ok(frame);
            }
            if has_ended {
                return Err(ServiceError::Conflict("stopping".to_string()));
            }
            assert!(start.elapsed() < DEADLINE, "still {:?}", frame.state);
            thread::sleep(Duration::from_micros(100));
        }
    }

    fn wait_for(&self, state: State) -> Frame {
        self.wait_frame(|frame| frame.state == state).unwrap()
    }

    fn request(&self, command: Command) -> Result<Answer> {
        let mut guard = self.requests.lock().unwrap();
        let (line, last_id) = &mut *guard;
        *last_id += 1;
        let id = *last_id;
        line.try_push(Request { id, command }).unwrap();
        let frame = self.wait_frame(|frame| frame.answer.id == id)?;
        Ok(frame.answer)
    }

    fn command(&self, command: Command) {
        let answer = self.request(command).unwrap();
        assert_eq!(answer.outcome, Outcome::Accepted);
    }

    fn change(&self, artifact: &Artifact) {
        self.desk.change(self, artifact).unwrap();
    }

    fn cut(&self) {
        self.wire.is_cut.store(true, Ordering::Release);
        self.wait_for(State::Fault);
    }

    /// The bus works again, and the PLC goes back to RUN.
    fn repair(&self) {
        self.wire.is_cut.store(false, Ordering::Release);
        self.command(Command::Reset);
        self.wait_for(State::Stop);
        self.command(Command::Start);
    }

    /// One moment: how many scans the program has counted, `ET` of its timer and the program
    /// time. All three must tell the same.
    #[track_caller]
    fn count(&self) -> (i64, u64) {
        let values = self.desk.values(self).unwrap();
        let symbols = &values.artifact.symbols;
        let number = |path: &str| {
            let leaf = symbols.find(path).unwrap();
            match symbols.read(&leaf, &values.data).unwrap() {
                Value::Int(value) | Value::Time(value) => value,
                other => panic!("{other:?}"),
            }
        };
        let (count, elapsed) = (number("Main.Count"), number("Main.t.ET"));
        // The first scan adds no time, and the timer started in it. Across every online change
        // and bus fault the timer's ET stays equal to the real program time.
        assert_eq!(elapsed, values.now_ns, "count {count}");
        assert_eq!(count <= 1, values.now_ns == 0, "count {count}");
        (count, values.cycle)
    }

    /// Ends the scan thread. Fails when it panicked, so also when it allocated.
    fn end(&self) {
        self.stop.store(true, Ordering::Release);
        self.scan.lock().unwrap().take().unwrap().join().unwrap();
        assert!(!self.wire.was_on_too_early.load(Ordering::Acquire));
    }
}

impl Scan for Plc {
    fn now(&self) -> ProgramFrame {
        self.frame().program
    }
    fn wait(&self, done: &dyn Fn(&ProgramFrame) -> bool) -> Result<ProgramFrame> {
        self.wait_frame(|frame| done(&frame.program))
            .map(|frame| frame.program)
    }
    fn write(&self, write: Write) -> Result<Outcome> {
        self.request(Command::Write(write))
            .map(|answer| answer.outcome)
    }
    fn acknowledge(&self, what: Acknowledge) -> Result<(Outcome, usize)> {
        self.request(Command::Acknowledge(what))
            .map(|answer| (answer.outcome, answer.alarms.into()))
    }
    fn has_ended(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }
}

/// The same variables, each time at other places.
fn programs() -> Vec<Artifact> {
    (1..=6).map(|n| counting(n, u32::from(n * 5 % 7))).collect()
}

/// 1,000 exchanges while every CPU is busy, others read and write, and a timer runs.
#[test]
fn a_thousand_changes_under_load_lose_and_repeat_no_scan() {
    let programs = programs();
    let plc = Plc::start(&programs[0], Wire::default());
    plc.wait_for(State::Run);
    let (count, cycle) = plc.count();
    // In RUN each scan runs the program once, so these two always go up together.
    let offset = count - cycle as i64;
    let done = AtomicBool::new(false);
    let reads = AtomicU64::new(0);
    thread::scope(|scope| {
        for _ in 0..thread::available_parallelism().map_or(4, usize::from) {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        scope.spawn(|| {
            let mut last = 0;
            while !done.load(Ordering::Relaxed) {
                let (count, cycle) = plc.count();
                assert_eq!(count - cycle as i64, offset);
                // The same one twice is possible: somebody else asked for this copy, and it can be
                // read just before its frame is out. Older than the last one never.
                assert!(count >= last, "{count} after {last}");
                last = count;
                reads.fetch_add(1, Ordering::Relaxed);
            }
        });
        scope.spawn(|| {
            for number in (0i32..=i16::MAX.into()).cycle() {
                if done.load(Ordering::Relaxed) {
                    break;
                }
                plc.desk.write(&plc, "Main.Kept", &json!(number)).unwrap();
                let found = plc.desk.variable(&plc, "Main.Kept").unwrap();
                assert_eq!(found.value, number, "a write got lost or went elsewhere");
            }
        });
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for round in 1..=1_000 {
                let program = &programs[round % programs.len()];
                plc.change(program);
                let active = plc.desk.artifact(&plc);
                assert_eq!(active.program.id, program.program.id);
            }
        }));
        done.store(true, Ordering::Relaxed);
        result.unwrap();
    });
    assert!(reads.load(Ordering::Relaxed) > 100);
    let first = count;
    let (count, cycle) = plc.count();
    assert!(
        count >= first + 1_000,
        "each change takes a scan of its own"
    );
    assert_eq!(count - cycle as i64, offset);
    assert_eq!(plc.frame().state, State::Run);
    plc.end();
    // No scan was without outputs: the first ones of the run may be, before the bus gave inputs.
    let writes_on = plc.wire.writes_on.load(Ordering::Relaxed) as i64;
    assert_eq!(writes_on, plc.count().0);
}

/// Before, during and after a bus fault, and while the bus starts. The program must go on as if
/// nothing happened, with the time standing still while it doesn't run.
#[test]
fn a_program_is_exchanged_around_a_bus_fault() {
    let programs = programs();
    let wire = Wire {
        is_held: AtomicBool::new(true),
        ..Wire::default()
    };
    let plc = Plc::start(&programs[0], wire);
    // The bus has never started.
    plc.change(&programs[1]);
    assert_eq!(plc.frame().state, State::Starting);
    assert_eq!(plc.count().0, 0);
    plc.desk.write(&plc, "Main.Kept", &json!(5)).unwrap();
    plc.wire.is_held.store(false, Ordering::Release);
    plc.wait_for(State::Run);

    let mut last = 0;
    for round in 0..20 {
        let next = |step: usize| &programs[(round + step) % programs.len()];
        plc.change(next(0)); // before
        plc.cut();
        let (stopped, _) = plc.count();
        assert!(stopped > last);
        plc.change(next(1)); // during
        assert_eq!(plc.frame().state, State::Fault);
        assert_eq!(plc.count().0, stopped);

        // The bus doesn't start, and the program changes during the attempt.
        plc.wire.is_held.store(true, Ordering::Release);
        plc.command(Command::Reset);
        assert_eq!(plc.frame().state, State::Starting);
        plc.change(next(2));
        plc.wire.is_held.store(false, Ordering::Release);
        plc.wait_for(State::Fault);
        assert_eq!(plc.count().0, stopped);

        plc.repair();
        plc.change(next(3)); // after
        assert_eq!(plc.frame().state, State::Run);
        last = plc.count().0;
        assert!(last > stopped);
        let kept = plc.desk.variable(&plc, "Main.Kept").unwrap();
        assert_eq!(kept.value, 5);
    }
    assert_eq!(plc.wire.starts.load(Ordering::Relaxed), 21);
    plc.end();
}

/// The bus fails at any moment while one change follows the other.
#[test]
fn faults_and_changes_at_the_same_time() {
    let programs = programs();
    let plc = Plc::start(&programs[0], Wire::default());
    plc.wait_for(State::Run);
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let changes = scope.spawn(|| {
            for (count, program) in programs.iter().cycle().enumerate() {
                if done.load(Ordering::Relaxed) {
                    return count;
                }
                plc.change(program);
                plc.count();
            }
            unreachable!()
        });
        for round in 0..60 {
            thread::sleep(PERIOD * (round % 7));
            plc.cut();
            thread::sleep(PERIOD * (round % 5));
            plc.repair();
        }
        done.store(true, Ordering::Relaxed);
        assert!(changes.join().unwrap() > 60);
    });
    plc.count();
    plc.end();
}

#[test]
fn a_change_that_waits_when_the_process_stops() {
    let programs = programs();
    for round in 0..50 {
        let plc = Plc::start(&programs[0], Wire::default());
        plc.wait_for(State::Run);
        thread::scope(|scope| {
            scope.spawn(|| {
                // Accepted or refused, but it never waits forever.
                for program in &programs[1..] {
                    let _ = plc.desk.change(&plc, program);
                }
            });
            thread::sleep(PERIOD * (round % 10));
            plc.end();
        });
        // The last values, of whichever program was the last one.
        assert!(plc.count().0 > 0);
    }
}
