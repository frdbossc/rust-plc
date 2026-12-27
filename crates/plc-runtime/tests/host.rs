//! The program host scan by scan, without threads. No scan may allocate.

mod common;

use allocation_counter::measure;
use common::{compile, endless};
use plc_core::{Fieldbus, PlcError, PlcProgram, ScanContext};
use plc_rt::{spsc_channel, triple_buffer, JitterSnapshot, SpscProducer, TripleBufferWriter};
use plc_runtime::fault::{Cause, Fault};
use plc_runtime::host::{Answer, Command, Frame, ProgramHost, Request, Requests, REQUEST_QUEUE};
use plc_runtime::state::{Machine, State};
use plc_runtime::Image;
use plc_vm::{Artifact, Value, VarType, VmProgram, VmState};

struct Bench {
    host: ProgramHost,
    requests: SpscProducer<Request, REQUEST_QUEUE>,
    stops: SpscProducer<Request, REQUEST_QUEUE>,
    programs: TripleBufferWriter<VmProgram>,
    image: Image,
    cycle: u64,
    last_id: u32,
}

impl Bench {
    fn new(artifact: &Artifact, start: State) -> Self {
        let (requests, change_reader) = spsc_channel();
        let (stops, stop_reader) = spsc_channel();
        let lines = Requests {
            changes: change_reader,
            stops: stop_reader,
        };
        let (programs, program_reader) = triple_buffer(artifact.program);
        let machine = Machine::new(start, false);
        let mut host = ProgramHost::new(program_reader, lines, VmState::new(), machine);
        host.bus_started();
        Self {
            host,
            requests,
            stops,
            programs,
            image: Image::new(),
            cycle: 0,
            last_id: 0,
        }
    }

    /// One scan of 1 ms. Fails when it allocates.
    fn scan(&mut self) -> Frame {
        let ctx = ScanContext {
            cycle: self.cycle,
            period_ns: 1_000_000,
            ..ScanContext::default()
        };
        let mut frame = None;
        let allocations = measure(|| {
            self.host.step(&ctx, &mut self.image);
            frame = Some(
                self.host
                    .frame(self.cycle, &self.image, &JitterSnapshot::default()),
            );
        });
        assert_eq!(allocations.count_total, 0, "scan {}", self.cycle);
        self.cycle += 1;
        frame.unwrap()
    }

    /// Gives a command and runs one scan. Returns whether it was accepted.
    fn command(&mut self, command: Command) -> bool {
        self.last_id += 1;
        let id = self.last_id;
        let is_stop = command == Command::Stop;
        let line = if is_stop {
            &mut self.stops
        } else {
            &mut self.requests
        };
        line.try_push(Request { id, command }).unwrap();
        let frame = self.scan();
        let answer = if is_stop {
            frame.stop_answer
        } else {
            frame.answer
        };
        assert_eq!(answer.id, id);
        answer.accepted
    }
}

#[test]
fn the_counter_counts() {
    let control = measure(|| drop(std::hint::black_box(vec![1u8; 100])));
    assert_eq!(control.count_total, 1);
}

#[test]
fn every_command_in_every_state() {
    use Command::{Reset, Start, Stop};
    // From, command, accepted, then.
    let table = [
        (State::Stop, Start, true, State::Run),
        (State::Stop, Stop, false, State::Stop),
        (State::Stop, Reset, false, State::Stop),
        (State::Run, Start, false, State::Run),
        (State::Run, Stop, true, State::Stop),
        (State::Run, Reset, false, State::Run),
        (State::Fault, Start, false, State::Fault),
        (State::Fault, Stop, false, State::Fault),
        // The bus has stopped, so it must start first.
        (State::Fault, Reset, true, State::Starting),
    ];
    for (from, command, accepted, then) in table {
        let artifact = compile("%QX0.0 := TRUE;");
        let start = if from == State::Stop {
            State::Stop
        } else {
            State::Run
        };
        let mut bench = Bench::new(&artifact, start);
        if from == State::Fault {
            bench.host.on_engine_fault(PlcError::FieldbusFault);
        }
        assert_eq!(bench.scan().state, from);
        assert_eq!(bench.command(command), accepted, "{command:?} in {from}");
        let frame = bench.scan();
        assert_eq!(frame.state, then, "{command:?} in {from}");
        assert_eq!(frame.fault.is_some(), then == State::Fault);
        assert_eq!(bench.host.outputs_enabled(), then == State::Run);
        assert_eq!(bench.host.fault_code() != 0, then == State::Fault);
    }
}

#[test]
fn an_online_change_keeps_a_running_timer_and_the_outputs() {
    let source = |delay: &str| format!("%QX0.0 := TON(0, %IX0.0, {delay}); %QX0.1 := TRUE;");
    let mut bench = Bench::new(&compile(&source("10")), State::Run);
    bench.image.di.set(0, 0, true);
    // The first scan sees the edge, so these are 6 ms.
    for _ in 0..7 {
        assert_eq!(bench.scan().image.dq.byte(0), 0b10);
    }
    // 6 of the 8 ms have passed.
    let changed = compile(&source("8"));
    bench.programs.publish(changed.program);
    let frame = bench.scan();
    assert_eq!(frame.program_crc, changed.program.crc32);
    assert_eq!(frame.image.dq.byte(0), 0b10);
    assert_eq!(bench.scan().image.dq.byte(0), 0b11);
}

#[test]
fn a_program_error_trips_in_the_same_scan_and_the_first_fault_stays() {
    let mut bench = Bench::new(&compile("%QX0.0 := TRUE;"), State::Run);
    bench.scan();
    bench.scan();
    bench.programs.publish(endless().program);
    let frame = bench.scan();
    assert_eq!(frame.state, State::Fault);
    let fault = frame.fault.unwrap();
    assert!(matches!(fault.cause, Cause::Program(_)));
    assert_eq!(fault.cycle, 2);
    assert!(!bench.host.outputs_enabled());

    bench.host.on_engine_fault(PlcError::CommunicationLost);
    assert_eq!(bench.scan().fault, Some(fault));
    assert!(bench.command(Command::Reset));
    bench.host.bus_started();
    assert_eq!(bench.host.state(), State::Stop);

    bench.host.on_engine_fault(PlcError::CommunicationLost);
    let cause = Cause::Engine(PlcError::CommunicationLost);
    assert_eq!(bench.scan().fault, Some(Fault { cause, cycle: 4 }));
}

#[test]
fn writes_work_in_every_state_and_only_with_the_right_type() {
    let artifact = compile("VAR A : INT; END_VAR");
    let mut bench = Bench::new(&artifact, State::Stop);
    let write = |index, value| Command::Write {
        ty: VarType::Int,
        index,
        value,
    };
    assert!(bench.command(write(0, Value::Int(5))));
    assert_eq!(bench.scan().vars.ints[0], 5);
    assert!(!bench.command(write(0, Value::Bool(true))));
    assert!(!bench.command(write(255, Value::Int(1))));
    assert_eq!(bench.scan().vars.ints[0], 5);
}

#[test]
fn many_requests_are_spread_over_scans_in_order() {
    let artifact = compile("VAR A : INT; END_VAR");
    let mut bench = Bench::new(&artifact, State::Run);
    for id in 1..=REQUEST_QUEUE as u32 {
        let command = Command::Write {
            ty: VarType::Int,
            index: 0,
            value: Value::Int(id as i32),
        };
        bench.requests.try_push(Request { id, command }).unwrap();
    }
    let frame = bench.scan();
    assert!(frame.answer.id < REQUEST_QUEUE as u32);
    assert_eq!(frame.vars.ints[0], frame.answer.id as i32);
    let last = (0..REQUEST_QUEUE).map(|_| bench.scan()).last().unwrap();
    let expected = Answer {
        id: REQUEST_QUEUE as u32,
        accepted: true,
    };
    assert_eq!(last.answer, expected);
}

#[test]
fn a_stop_waits_behind_nothing_and_wins() {
    let mut bench = Bench::new(&compile("%QX0.0 := TRUE;"), State::Stop);
    for id in 1..=REQUEST_QUEUE as u32 {
        let command = Command::Start;
        bench.requests.try_push(Request { id, command }).unwrap();
    }
    let command = Command::Stop;
    bench.stops.try_push(Request { id: 7, command }).unwrap();
    let frame = bench.scan();
    let accepted = Answer {
        id: 7,
        accepted: true,
    };
    assert_eq!(frame.stop_answer, accepted);
    assert_eq!(frame.state, State::Stop);
    assert_eq!(frame.image.dq.byte(0), 0);
}

#[test]
fn each_change_of_an_encoder_error_is_counted() {
    let mut bench = Bench::new(&compile("%QX0.0 := TRUE;"), State::Stop);
    for (error, changes) in [(false, 0), (true, 1), (true, 1), (false, 2), (true, 3)] {
        bench.image.encoders_in[2].error = error;
        assert_eq!(bench.scan().encoder_error_changes, [0, 0, changes, 0]);
    }
}

#[test]
fn a_run_of_the_whole_engine_allocates_nothing() {
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    use std::time::Duration;

    use plc_rt::{CyclicEngine, EngineConfig, HardwareWatchdog, Pulse};
    use plc_runtime::bus::BusKind;
    use plc_runtime::service::{ScanSide, Service, Setup};
    use plc_sim::SimulatedFieldbus;

    let project = common::Project::new(common::SOURCE);
    let loaded = plc_project::Project::load(project.path()).unwrap();
    let period = Duration::from_micros(200);
    let mut bus = SimulatedFieldbus::new(period);
    let (
        service,
        ScanSide {
            mut host,
            mut channels,
        },
    ) = Service::new(Setup {
        config: loaded.config,
        tags: loaded.tags,
        artifact: compile(common::SOURCE),
        period,
        start: State::Run,
        bus: BusKind::Sim,
        sim: Some(bus.inputs()),
        bus_status: None,
        retain_path: project.path().join("retain.bin"),
    });
    bus.inputs().set_digital(0, 0, true);
    bus.init().unwrap();
    let config = EngineConfig {
        period,
        watchdog_timeout: common::DEADLINE,
        max_cycles: Some(300), // more than the trace holds
        ..EngineConfig::default()
    };
    let pulse = Arc::new(Pulse::new(common::DEADLINE));
    let mut engine = CyclicEngine::new(config, pulse);
    let make_frame =
        |cycle, image: &Image, host: &ProgramHost, jitter: &_| host.frame(cycle, image, jitter);
    let allocations = measure(|| {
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
    assert_eq!(allocations.count_total, 0);
    assert_eq!(service.frame().cycle, 300);
}
