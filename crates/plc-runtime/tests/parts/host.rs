//! The program host scan by scan, without threads. The bench fails when a turn allocates or
//! frees something.

use allocation_counter::measure;
use plc_core::{AxisCommand, PlcError, PlcProgram, SafeOutputs};
use plc_runtime::desk::Desk;
use plc_runtime::fault::{Cause, Fault};
use plc_runtime::host::{Answer, Command, REQUEST_QUEUE};
use plc_runtime::program::{Outcome, Write};
use plc_runtime::state::State;
use plc_vm::VmError;

use crate::bench::{change_program, counting, dividing, machine, Bench};

/// So that the check in the bench means something.
#[test]
fn the_counter_sees_an_allocation_and_a_free() {
    let work = measure(|| drop(std::hint::black_box(vec![1u8; 100])));
    assert_eq!(work.count_total, 1);
    let old = std::hint::black_box(vec![1u8; 100]);
    let work = measure(|| drop(old));
    assert_eq!((work.count_total, work.count_current), (0, -1));
}

#[test]
fn every_command_in_every_state() {
    use Command::{Reset, Start, Stop};
    use Outcome::{Accepted, Refused};
    // From, command, outcome, then.
    let table = [
        (State::Stop, Start, Accepted, State::Run),
        (State::Stop, Stop, Refused, State::Stop),
        (State::Stop, Reset, Refused, State::Stop),
        (State::Run, Start, Refused, State::Run),
        (State::Run, Stop, Accepted, State::Stop),
        (State::Run, Reset, Refused, State::Run),
        (State::Fault, Start, Refused, State::Fault),
        (State::Fault, Stop, Accepted, State::Fault),
        // The bus has stopped, so it must start first.
        (State::Fault, Reset, Accepted, State::Starting),
    ];
    for (from, command, outcome, then) in table {
        let start = if from == State::Stop {
            State::Stop
        } else {
            State::Run
        };
        let (_desk, bench) = Bench::new(&counting(3, 0), start);
        if from == State::Fault {
            let error = PlcError::FieldbusFault;
            bench.lock().host.on_engine_fault(error);
        }
        assert_eq!(bench.turn().state, from);
        assert_eq!(bench.command(command), outcome, "{command:?} in {from}");
        let frame = bench.turn();
        assert_eq!(frame.state, then, "{command:?} in {from}");
        assert_eq!(frame.fault.is_some(), then == State::Fault);
        let output = if then == State::Run { 3 } else { 0 };
        assert_eq!(frame.image.dq.byte(1), output);
        assert_eq!(bench.lock().host.outputs_enabled(), then == State::Run);
    }
}

#[test]
fn a_program_error_trips_in_the_same_scan_and_the_first_fault_stays() {
    let (_desk, bench) = Bench::new(&dividing(0), State::Stop);
    assert_eq!(bench.command(Command::Start), Outcome::Accepted);
    let frame = bench.turn();
    assert_eq!(frame.state, State::Fault);
    // `%QB0 := 1` came before the error.
    assert_eq!(frame.image.dq.byte(0), 0);
    let fault = frame.fault.unwrap();
    let Cause::Program { fault: error, .. } = fault.cause else {
        panic!("{fault:?}")
    };
    assert_eq!((error.error, error.pc), (VmError::DivisionByZero, 4));
    assert_eq!((fault.cycle, fault.cause.code()), (1, 1));

    let lost = PlcError::CommunicationLost;
    bench.lock().host.on_engine_fault(lost);
    assert_eq!(bench.turn().fault, Some(fault));
    assert_eq!(bench.command(Command::Reset), Outcome::Accepted);
    bench.lock().host.bus_started();
    assert_eq!(bench.turn().state, State::Stop);
    bench.lock().host.on_engine_fault(lost);
    let cause = Cause::Engine(lost);
    assert_eq!(bench.turn().fault, Some(Fault { cause, cycle: 5 }));
}

#[test]
fn too_many_steps_are_a_fault() {
    let program = change_program(&counting(1, 0), |program| program.steps_per_scan = 5);
    let (_desk, bench) = Bench::new(&program, State::Run);
    let fault = bench.turn().fault.unwrap();
    let text = "Program error: F0004: the program took too many steps in one scan";
    assert_eq!(fault.cause.to_string(), text);
}

fn write(generation: u32, at: u32, byte: u8) -> Command {
    let mut bytes = [0; 255];
    bytes[0] = byte;
    Command::Write(Write {
        generation,
        at,
        len: 2,
        bytes,
    })
}

#[test]
fn many_requests_are_spread_over_turns_in_order() {
    let (_desk, bench) = Bench::new(&counting(1, 0), State::Run);
    for id in 1..=REQUEST_QUEUE as u32 {
        bench.push(id, write(1, 200, id as u8));
    }
    let first = bench.turn().answer.id;
    assert!(first > 0 && first < REQUEST_QUEUE as u32);
    let last = (0..REQUEST_QUEUE).map(|_| bench.turn()).last().unwrap();
    let expected = Answer {
        id: REQUEST_QUEUE as u32,
        outcome: Outcome::Accepted,
        alarms: 0,
    };
    assert_eq!(last.answer, expected);
}

#[test]
fn a_write_needs_the_active_program_and_a_place_in_its_variables() {
    let (_desk, bench) = Bench::new(&counting(1, 0), State::Stop);
    assert_eq!(bench.command(write(1, 200, 5)), Outcome::Accepted);
    assert_eq!(bench.command(write(0, 200, 5)), Outcome::Outdated);
    assert_eq!(bench.command(write(2, 200, 5)), Outcome::Outdated);
    for at in [0, 96, 191, 5_000, u32::MAX] {
        assert_eq!(bench.command(write(1, at, 5)), Outcome::Refused, "{at}");
    }
}

#[test]
fn a_stop_waits_behind_nothing_and_wins() {
    let (_desk, bench) = Bench::new(&counting(1, 0), State::Stop);
    for id in 1..=REQUEST_QUEUE as u32 {
        bench.push(id, Command::Start);
    }
    bench.push(7, Command::Stop);
    let frame = bench.turn();
    let accepted = Answer {
        id: 7,
        outcome: Outcome::Accepted,
        alarms: 0,
    };
    assert_eq!(frame.stop_answer, accepted);
    assert_eq!(frame.state, State::Stop);
    assert_eq!(frame.image.dq.byte(1), 0);
}

#[test]
fn each_change_of_an_encoder_error_is_counted() {
    let (_desk, bench) = Bench::new(&counting(1, 0), State::Stop);
    for (error, changes) in [(false, 0), (true, 1), (true, 1), (false, 2), (true, 3)] {
        bench.lock().image.encoders_in[2].error = error;
        assert_eq!(bench.turn().encoder_error_changes, [0, 0, changes, 0]);
    }
}

/// How many copies there are in so many turns of 1 ms, when somebody asks for one all the time.
fn copies(desk: &Desk, bench: &Bench, turns: usize) -> usize {
    let mut last = bench.lock().turn().program.data_turn;
    let mut count = 0;
    for _ in 0..turns {
        desk.ask_for_a_copy();
        let copied = bench.turn().program.data_turn;
        count += usize::from(copied != last);
        last = copied;
    }
    count
}

#[test]
fn readers_share_a_copy_and_do_not_hold_up_the_scans() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    bench.lock().clock_step_ns = 1_000_000;
    let count = copies(&desk, &bench, 1_000);
    // It is fewer when the PC was busy during a copy, and never more.
    assert!((10..=100).contains(&count), "{count}");

    // A scan after one that was too late makes none, until somebody has waited for long.
    bench.lock().is_late = true;
    let count = copies(&desk, &bench, 5_000);
    assert!((5..=11).contains(&count), "{count}");
    bench.lock().is_late = false;

    // A wish stays until it can be done.
    desk.ask_for_a_copy();
    let asked = bench.lock().turn().program.turn;
    let start = bench.lock().cycle;
    while bench.turn().program.data_turn < asked {
        assert!(bench.lock().cycle - start < 300);
    }

    // The stop makes its own, right after another one.
    let before = bench.lock().turn().program.data_turn;
    assert_eq!(bench.command(Command::Stop), Outcome::Accepted);
    let frame = bench.turn();
    assert!(frame.program.data_turn > before);
    assert_eq!(frame.program.data_turn + 1, frame.program.turn);
}

#[test]
fn without_a_bus_each_turn_can_make_a_copy() {
    let program = counting(1, 0);
    let (desk, bench) = Bench::starting(&program, machine(&program), State::Run);
    bench.lock().clock_step_ns = 1_000_000;
    assert_eq!(copies(&desk, &bench, 100), 100);
}

#[test]
fn overrun_elapsed_time_advances_timers_only_while_running() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    // `Bench::new` ran 1 scan (t = 0); reading via `desk.variable` runs 1 more 1 ms scan.
    assert_eq!(desk.variable(&bench, "Main.t.ET").unwrap().value, "T#1ms");

    // Next scan in RUN took 25 ms (an overrun relative to the 1 ms period).
    bench.lock().elapsed_ns = 25_000_000;
    bench.turn();
    bench.lock().elapsed_ns = 0;
    assert_eq!(desk.variable(&bench, "Main.t.ET").unwrap().value, "T#27ms");

    // Stop the PLC, then let a long elapsed_ns happen while stopped before starting again.
    // Per R-9.1.3 program time stands still in STOP, so resuming only adds period_ns (1 ms).
    assert_eq!(bench.command(Command::Stop), Outcome::Accepted);
    bench.lock().elapsed_ns = 500_000_000;
    bench.turn();
    assert_eq!(bench.command(Command::Start), Outcome::Accepted);
    bench.lock().elapsed_ns = 0;
    assert_eq!(desk.variable(&bench, "Main.t.ET").unwrap().value, "T#29ms");
}

#[test]
fn program_errors_latch_fault_do_not_rerun_apply_safe_outputs_and_stop_axes() {
    // Configure safe values: %QX0.1 = true, %QW64 = 1200; all other outputs default to off.
    let mut safe = SafeOutputs::new();
    safe.dq.set(0, 1, true);
    safe.aq[0] = 1_200;

    let (desk, bench) = Bench::with_safe_outputs(&dividing(0), State::Stop, safe);
    // Simulate an active axis command and energized outputs before the fault.
    {
        let mut t = bench.lock();
        t.image.dq.set(0, 0, true);
        t.image.aq[1] = 500;
        t.image.axes_out[0] = AxisCommand {
            control_word: 0x000F,
            mode_of_op: 8,
            target_position: 10_000,
            target_velocity: 500,
            target_torque: 100,
        };
    }

    assert_eq!(bench.command(Command::Start), Outcome::Accepted);
    let frame = bench.turn();
    assert_eq!(frame.state, State::Fault);
    // Safe values applied: %QX0.1 is on (bit 1 = 0x02), %QX0.0 is off, %QW64 = 1200, %QW66 = 0.
    assert_eq!(frame.image.dq.byte(0), 0b0000_0010);
    assert_eq!(frame.image.aq[0], 1_200);
    assert_eq!(frame.image.aq[1], 0);
    // Axes are stopped.
    assert_eq!(frame.image.axes_out, [AxisCommand::default(); 2]);

    // Subsequent scans stay latched in FAULT and never re-run the program.
    for _ in 0..5 {
        let next = bench.turn();
        assert_eq!(next.state, State::Fault);
        assert_eq!(next.fault, frame.fault);
        assert_eq!(next.image.dq.byte(0), 0b0000_0010);
        assert_eq!(next.image.aq[0], 1_200);
        assert_eq!(next.image.axes_out, [AxisCommand::default(); 2]);
    }
    // A stop turns them off too, at once, and the fault stays. Also a second one.
    for _ in 0..2 {
        assert_eq!(bench.command(Command::Stop), Outcome::Accepted);
        let off = bench.lock().image;
        assert_eq!((off.dq.byte(0), off.aq[0]), (0, 0));
        let frame_after = bench.turn();
        assert_eq!(frame_after.state, State::Fault);
        assert_eq!(frame_after.fault, frame.fault);
        assert_eq!(frame_after.image.dq.byte(0), 0);
    }
    assert_eq!(bench.command(Command::Reset), Outcome::Accepted);
    // The next fault turns them on again.
    assert_eq!(bench.command(Command::Start), Outcome::Accepted);
    assert_eq!(bench.turn().image.dq.byte(0), 0b0000_0010);
    // Resetting clears FAULT into STOP, where all outputs are off (not the fault safe state).
    assert_eq!(bench.command(Command::Reset), Outcome::Accepted);
    let stopped = bench.turn();
    assert_eq!(stopped.state, State::Stop);
    assert_eq!(stopped.image.dq.byte(0), 0);
    assert_eq!(stopped.image.aq[0], 0);
    let _ = desk;
}

fn program_of(source: &str) -> plc_vm::Artifact {
    let file = plc_lang::SourceFile {
        path: "src/main.st".to_string(),
        text: format!("PROGRAM Main {source} END_PROGRAM").into_bytes(),
    };
    let output = plc_lang::compile(&[file], &plc_lang::Limits::default());
    output
        .artifact
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics))
}

#[test]
fn after_a_lost_bus_a_variable_shows_that_its_output_is_off() {
    let mut safe = SafeOutputs::new();
    safe.dq.set(0, 1, true);
    let source = "VAR Lamp AT %QX0.1 : BOOL; d, x : INT; END_VAR Lamp := TRUE; x := 1 / d;";
    let (desk, bench) = Bench::with_safe_outputs(&program_of(source), State::Run, safe);
    assert_eq!(bench.turn().state, State::Fault);
    assert_eq!(desk.variable(&bench, "Main.Lamp").unwrap().value, true);
    {
        let mut turning = bench.lock();
        turning.host.on_engine_fault(PlcError::CommunicationLost);
        turning.image.clear_outputs();
        turning.end_run();
    }
    // As while no bus runs: the engine only looks at the requests.
    for _ in 0..3 {
        assert_eq!(bench.turn().image.dq.byte(0), 0);
        assert_eq!(desk.variable(&bench, "Main.Lamp").unwrap().value, false);
    }
}
