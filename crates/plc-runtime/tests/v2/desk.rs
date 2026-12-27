//! Variables, online changes and fault texts, turn by turn.

use plc_core::{PlcError, PlcProgram};
use plc_runtime::fault::Cause;
use plc_runtime::service::ServiceError;
use plc_runtime::state::State;
use plc_runtime::v2::desk::Result;
use plc_runtime::v2::host::Command;
use plc_runtime::v2::program::{Change, Loaded, Outcome, ProgramLines};
use plc_runtime::v2::{Desk, ProgramFrame, Scan, ScanProgram, VariableView, Write};
use plc_vm::v2::{Artifact, Block, CopyPlan, Elementary, Kind, Op, Place};
use serde_json::{json, Value as Json};

use crate::bench::{artifact, counting, dividing, machine, Bench, PERIOD_NS};
use crate::vm::names::{Names, NONE, RETAIN};

fn value(desk: &Desk, bench: &Bench, path: &str) -> Json {
    desk.variable(bench, path).unwrap().value
}

/// The numbers of a program of `counting`: the count, and `ET` and the program time in scans.
fn numbers(desk: &Desk, bench: &Bench) -> (i64, i64, i64) {
    let values = desk.values(bench).unwrap();
    let number = |path: &str| {
        let leaf = values.artifact.symbols.find(path).unwrap();
        let Place::Byte(at) = leaf.place else {
            unreachable!()
        };
        i64::from_le_bytes(values.data[at as usize..][..8].try_into().unwrap())
    };
    let period = PERIOD_NS as i64;
    let elapsed = number("Main.t.ET") / period;
    (number("Main.Count"), elapsed, values.now_ns / period)
}

/// One variable of each kind.
fn kinds() -> Artifact {
    let mut n = Names::new();
    let bool = n.elementary(Elementary::Bool);
    let int = n.elementary(Elementary::Int);
    let ulint = n.elementary(Elementary::Ulint);
    let real = n.elementary(Elementary::Real);
    let time = n.elementary(Elementary::Time);
    let text = n.text(5);
    let mode = n.enumeration("Mode", &[("Off", 0), ("Auto", 10)]);
    let motor = n.structure(
        "Motor",
        Kind::Block,
        &[("Run", bool, NONE), ("Speed", int, RETAIN)],
    );
    let motors = n.array(&[(1, 2)], motor);
    n.global("Big", ulint, NONE);
    n.var("Level", real, NONE);
    n.var("Pause", time, NONE);
    n.var("Name", text, NONE);
    n.var("Mode", mode, NONE);
    n.var("Motors", motors, NONE);
    n.at("Start", bool, Place::Bit(0, 3));
    n.at("Raw", int, Place::Byte(66));
    artifact(n, "src/kinds.st", |b, _| {
        b.op(Op::Ret);
    })
}

#[test]
fn every_kind_of_variable_is_read_and_written_by_its_path() {
    let (desk, bench) = Bench::new(&kinds(), State::Stop);
    let page = desk.variables(&bench, "", 0, 100).unwrap();
    let view = |name: &str, ty: &str, value: Json, retain| VariableView {
        name: name.to_string(),
        ty: ty.to_string(),
        value,
        retain,
    };
    let expected = [
        view("Big", "ULINT", json!("0"), false),
        view("Main.Level", "REAL", json!(0.0), false),
        view("Main.Pause", "TIME", json!("T#0s"), false),
        view("Main.Name", "STRING[5]", json!(""), false),
        view("Main.Mode", "Mode", json!("Off"), false),
        view("Main.Motors[1].Run", "BOOL", json!(false), false),
        view("Main.Motors[1].Speed", "INT", json!(0), true),
        view("Main.Motors[2].Run", "BOOL", json!(false), false),
        view("Main.Motors[2].Speed", "INT", json!(0), true),
        view("Main.Start", "BOOL", json!(false), false),
        view("Main.Raw", "INT", json!(0), false),
    ];
    assert_eq!((page.total, &page.variables[..]), (11, &expected[..]));
    let text = serde_json::to_string(&page.variables[6]).unwrap();
    let json = r#"{"name":"Main.Motors[1].Speed","type":"INT","value":0,"retain":true}"#;
    assert_eq!(text, json);

    for (path, value_, shown) in [
        ("Big", json!("18446744073709551615"), None),
        ("big", json!(7), Some(json!("7"))),
        ("Main.Level", json!(0.1), None),
        ("Main.Pause", json!("T#90s"), Some(json!("T#1m30s"))),
        ("Main.Name", json!("é1234"), None),
        ("Main.Name", json!("ab"), None),
        ("Main.Mode", json!("auto"), Some(json!("Auto"))),
        ("Main.Motors[2].Speed", json!(-5), None),
        ("main.motors[2].run", json!(true), None),
    ] {
        desk.write(&bench, path, &value_).unwrap();
        assert_eq!(
            value(&desk, &bench, path),
            shown.unwrap_or(value_),
            "{path}"
        );
    }
    // Nothing next to it has changed.
    assert_eq!(value(&desk, &bench, "Main.Motors[1].Speed"), 0);
    let name = desk.variable(&bench, "main.motors[2].run").unwrap().name;
    assert_eq!(name, "Main.Motors[2].Run");
}

#[test]
fn a_part_of_the_list() {
    let (desk, bench) = Bench::new(&kinds(), State::Run);
    let names = |prefix, offset, limit| {
        let page = desk.variables(&bench, prefix, offset, limit).unwrap();
        let names: Vec<_> = page.variables.into_iter().map(|v| v.name).collect();
        (page.total, names)
    };
    let speed = |n| format!("Main.Motors[{n}].Speed");
    let run = |n| format!("Main.Motors[{n}].Run");
    assert_eq!(names("Main.Motors", 1, 2), (4, vec![speed(1), run(2)]));
    assert_eq!(names("main.motors[2]", 0, 9), (2, vec![run(2), speed(2)]));
    assert_eq!(
        names("Main.Level", 0, 9),
        (1, vec!["Main.Level".to_string()])
    );
    assert_eq!(names("", 99, 9), (11, vec![]));
    assert_eq!(names("", 0, 0), (11, vec![]));
}

#[test]
fn wrong_requests_say_what_is_wrong() {
    let (desk, bench) = Bench::new(&kinds(), State::Run);
    let not_found = |text: &str| ServiceError::NotFound(text.to_string());
    let invalid = |text: &str| ServiceError::Invalid(text.to_string());
    let none = not_found("there is no variable \"Main.Nope\"");
    assert_eq!(desk.variable(&bench, "Main.Nope").unwrap_err(), none);
    let error = desk.variables(&bench, "Main.Nope", 0, 9).unwrap_err();
    assert_eq!(error, none);

    let short = not_found("there is no variable \"level\", but there is Main.Level");
    assert_eq!(desk.variable(&bench, "level").unwrap_err(), short);

    let write = |path: &str, value: Json| desk.write(&bench, path, &value).unwrap_err();
    assert_eq!(write("Main.Nope", json!(1)), none);
    let whole = invalid("Main.Motors[1] is Motor. Only its parts have a value");
    assert_eq!(write("Main.Motors[1]", json!(1)), whole);
    assert_eq!(desk.variable(&bench, "Main.Motors[1]").unwrap_err(), whole);
    let text = "Main.Motors[1].Speed is INT and takes a whole number from -32768 to 32767, not \
                40000";
    assert_eq!(write("Main.Motors[1].Speed", json!(40_000)), invalid(text));
    let text = "Main.Mode is Mode and takes one of Off, Auto, not \"Test\"";
    assert_eq!(write("Main.Mode", json!("Test")), invalid(text));
    for value in [json!([1]), json!({}), json!(null)] {
        assert!(matches!(
            write("Main.Level", value),
            ServiceError::Invalid(_)
        ));
    }
    for path in ["Main.Start", "Main.Raw"] {
        let value = if path == "Main.Raw" {
            json!(1)
        } else {
            json!(true)
        };
        let text = format!("{path} has an address. Use a force or a simulated input");
        assert_eq!(write(path, value), ServiceError::Conflict(text));
    }
}

/// The machine itself gets inputs only in a scan, so its own would be old.
#[test]
fn a_variable_with_an_address_is_right_in_every_state() {
    let (desk, bench) = Bench::new(&counting(4, 0), State::Stop);
    let check = |input: i32, output: i32| {
        bench.lock().image.ai[0] = input;
        assert_eq!(value(&desk, &bench, "Main.Input"), input);
        assert_eq!(value(&desk, &bench, "Main.Number"), output);
    };
    check(5, 0);
    assert_eq!(bench.command(Command::Start), Outcome::Accepted);
    check(6, 4);
    assert_eq!(bench.command(Command::Stop), Outcome::Accepted);
    check(7, 0);
    let error = PlcError::CommunicationLost;
    bench.lock().host.on_engine_fault(error);
    check(8, 0);
}

// R-14.2.7
#[test]
fn a_change_loses_no_scan_and_repeats_none() {
    let extra = |round: usize| round % 5 * 3;
    let programs: Vec<_> = (0..5).map(|n| counting(n as u8, extra(n) as u32)).collect();
    let (desk, bench) = Bench::new(&programs[0], State::Run);
    for round in 0..200 {
        let new = &programs[round % 5];
        let before = bench.lock().cycle;
        let (active, report) = desk.change(&bench, &new.encode()).unwrap();
        assert_eq!(active.program.id, new.program.id);
        // Count, Kept, 4 values of the timer, and the other variables that both have.
        let both = extra(round).min(extra(round.saturating_sub(1)));
        assert_eq!(report.kept, 6 + both);
        let frame = bench.lock().turn();
        assert_eq!(
            frame.image.dq.byte(1),
            (round % 5) as u8,
            "the new one runs"
        );
        let cycle = bench.lock().cycle;
        assert!(cycle - before < 5);
        let (count, elapsed, now) = numbers(&desk, &bench);
        // The bench has done one scan more for the copy. The timer began with the first scan.
        assert_eq!(count, cycle as i64 + 1);
        assert_eq!((elapsed, now), (count - 1, count - 1));
    }
}

// R-14.2.9, R-9.1.3
#[test]
fn a_change_is_allowed_in_every_state_and_does_not_change_it() {
    let (old, new) = (counting(1, 0), counting(2, 4));
    let scans = 5;
    let make = || {
        let (desk, bench) = Bench::new(&old, State::Run);
        for _ in 1..scans {
            bench.turn();
        }
        desk.write(&bench, "Main.Kept", &json!(77)).unwrap();
        (desk, bench)
    };
    for state in [State::Stop, State::Fault, State::Starting] {
        let (desk, bench) = make();
        match state {
            State::Stop => assert_eq!(bench.command(Command::Stop), Outcome::Accepted),
            _ => bench.lock().host.on_engine_fault(PlcError::FieldbusFault),
        }
        if state == State::Starting {
            assert_eq!(bench.command(Command::Reset), Outcome::Accepted);
        }
        let before = numbers(&desk, &bench);
        let fault = bench.turn().fault;
        desk.change(&bench, &new.encode()).unwrap();
        for _ in 0..3 {
            let frame = bench.turn();
            assert_eq!((frame.state, frame.fault), (state, fault));
            assert_eq!(frame.image.dq.byte(1), 0);
        }
        // Nothing ran, and the program time stood still.
        assert_eq!(numbers(&desk, &bench), before, "{state}");
        assert_eq!(value(&desk, &bench, "Main.Kept"), 77);

        // It goes on where the old one stopped.
        match state {
            State::Stop => {}
            State::Fault => {
                assert_eq!(bench.command(Command::Reset), Outcome::Accepted);
                bench.lock().host.bus_started();
            }
            _ => bench.lock().host.bus_started(),
        }
        if bench.turn().state == State::Stop {
            assert_eq!(bench.command(Command::Start), Outcome::Accepted);
        }
        let frame = bench.turn();
        assert_eq!((frame.state, frame.image.dq.byte(1)), (State::Run, 2));
        let (count, elapsed, now) = numbers(&desk, &bench);
        assert!(count > before.0);
        assert_eq!((elapsed, now), (count - 1, count - 1), "{state}");
    }
}

#[test]
fn a_repaired_program_in_fault_leaves_the_text_of_the_fault_as_it_is() {
    let (desk, bench) = Bench::new(&dividing(10), State::Run);
    let frame = bench.turn();
    let Some(Cause::ProgramStopped { fault, generation }) = frame.fault.map(|f| f.cause) else {
        panic!("{:?}", frame.fault)
    };
    let expected = "F0002: division by zero, at src/divide.st:15 in Main";
    let text = || desk.fault_text(&fault, generation);
    // Nobody has asked for the text before the change.
    desk.change(&bench, &counting(1, 0).encode()).unwrap();
    assert_eq!(bench.turn().state, State::Fault);
    assert_eq!(text(), expected);
    // After that it stays, whatever comes.
    for number in 2..6 {
        desk.change(&bench, &counting(number, 0).encode()).unwrap();
        assert_eq!(text(), expected);
    }
    // Two programs later nobody knows the place any more.
    let (desk, bench) = Bench::new(&dividing(10), State::Run);
    for number in 1..3 {
        desk.change(&bench, &counting(number, 0).encode()).unwrap();
    }
    assert_eq!(
        desk.fault_text(&fault, generation),
        "F0002: division by zero"
    );
}

#[test]
fn a_file_that_is_no_program_and_a_change_that_is_too_large() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    let refused = |plcb: &[u8]| desk.change(&bench, plcb).unwrap_err();
    let mut damaged = counting(2, 0).encode();
    damaged[40] ^= 1;
    for plcb in [&b""[..], b"PLCB", &damaged] {
        assert!(matches!(refused(plcb), ServiceError::BadProgram(_)));
    }
    let mut old = damaged.clone();
    old[4] = 1;
    let ServiceError::BadProgram(text) = refused(&old) else {
        panic!()
    };
    assert!(text.contains("format 1") && text.contains("build the project again"));

    let many = |swapped: bool| {
        let mut n = Names::new();
        let int = n.elementary(Elementary::Int);
        let mut members = vec![("a", int, NONE), ("b", int, NONE)];
        if swapped {
            members.swap(0, 1);
        }
        let s = n.structure("S", Kind::Structure, &members);
        let array = n.array(&[(1, 10_000)], s);
        n.var("x", array, NONE);
        artifact(n, "src/a.st", |b, _| {
            b.op(Op::Ret);
        })
    };
    desk.change(&bench, &many(false).encode()).unwrap();
    let ServiceError::Conflict(text) = refused(&many(true).encode()) else {
        panic!()
    };
    assert!(text.contains("stop the PLC and start it again"), "{text}");
    // Nothing is left of these.
    desk.change(&bench, &counting(3, 0).encode()).unwrap();
}

#[test]
fn a_change_that_the_scan_takes_late_blocks_the_next_one_until_then() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    bench.lock().has_ended = true; // so that nobody turns
    assert!(desk.change(&bench, &counting(2, 5).encode()).is_err());
    bench.lock().has_ended = false;
    let ServiceError::Conflict(text) = desk.change(&bench, &counting(3, 0).encode()).unwrap_err()
    else {
        panic!()
    };
    assert!(text.contains("has not taken the last change yet"), "{text}");
    // Everything goes on with the old one, and then with the new one.
    assert_eq!(desk.artifact(&bench).program.id, counting(1, 0).program.id);
    let frame = bench.turn();
    assert_eq!(frame.image.dq.byte(1), 2);
    let (count, _, now) = numbers(&desk, &bench);
    assert_eq!(count, now + 1);
    assert_eq!(desk.artifact(&bench).program.id, counting(2, 5).program.id);
    desk.change(&bench, &counting(3, 0).encode()).unwrap();
}

/// The place of a variable is another one after a change. A write between the two must not land
/// on something else.
#[test]
fn a_write_for_the_old_program_is_looked_up_again() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    // The change waits in the line when the write is made.
    bench.lock().has_ended = true;
    assert!(desk.change(&bench, &counting(2, 5).encode()).is_err());
    bench.lock().has_ended = false;
    desk.write(&bench, "Main.Kept", &json!(5)).unwrap();
    assert_eq!(value(&desk, &bench, "Main.Kept"), 5);
    for index in 0..5 {
        let path = format!("Main.Extra{index}");
        assert_eq!(value(&desk, &bench, &path), "0");
    }
    let (count, _, now) = numbers(&desk, &bench);
    assert_eq!(count, now + 1);
}

#[test]
fn when_the_scan_has_ended_the_last_values_are_still_there() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    for _ in 0..10 {
        bench.turn();
    }
    // Nobody has asked for a copy. The end of a run makes one.
    bench.lock().end_run();
    bench.lock().has_ended = true;
    assert_eq!(numbers(&desk, &bench), (11, 10, 10));
    assert_eq!(value(&desk, &bench, "Main.Count"), "11");

    // And so does the turn in which the PLC leaves RUN, by a stop or by a program error.
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    for _ in 0..10 {
        bench.turn();
    }
    assert_eq!(bench.command(Command::Stop), Outcome::Accepted);
    bench.lock().has_ended = true;
    assert_eq!(numbers(&desk, &bench), (11, 10, 10));
}

/// The end of a run makes a copy, and so answers everybody who waits for one.
#[test]
fn a_question_at_the_end_of_a_run_is_answered() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    bench.lock().ends_in_next_wait = true;
    assert_eq!(numbers(&desk, &bench), (1, 0, 0));
}

/// The scan of the exchange makes a copy without being asked.
#[test]
fn a_new_program_can_be_read_when_the_scan_ends_right_after_the_change() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    desk.change(&bench, &counting(2, 3).encode()).unwrap();
    bench.lock().has_ended = true;
    let (count, elapsed, now) = numbers(&desk, &bench);
    assert_eq!(count, bench.lock().cycle as i64);
    assert_eq!((elapsed, now), (count - 1, count - 1));
}

/// The scan thread breaks off right after the exchange, before it made a copy. The new program
/// then only has its start values, and saving these would destroy the retained ones.
#[test]
fn start_values_are_never_taken_for_the_values_of_a_changed_program() {
    let (old, new) = (counting(1, 0), counting(2, 0));
    let (desk, mut scan) = Desk::new(old.clone(), machine(&old));
    scan.begin();

    struct Broken(std::sync::Mutex<(ScanProgram, bool)>);
    impl Scan for Broken {
        fn now(&self) -> ProgramFrame {
            self.0.lock().unwrap().0.frame()
        }
        fn wait(&self, _: &dyn Fn(&ProgramFrame) -> bool) -> Result<ProgramFrame> {
            let mut guard = self.0.lock().unwrap();
            guard.0.begin(); // takes the change, and that is the last thing it does
            guard.1 = true;
            Err(ServiceError::Conflict(
                "the scan thread stopped".to_string(),
            ))
        }
        fn write(&self, _: Write) -> Result<Outcome> {
            unreachable!()
        }
        fn has_ended(&self) -> bool {
            self.0.lock().unwrap().1
        }
    }
    let broken = Broken(std::sync::Mutex::new((scan, false)));
    assert!(desk.change(&broken, &new.encode()).is_err());
    let ServiceError::Conflict(text) = desk.values(&broken).err().unwrap() else {
        panic!()
    };
    assert!(text.contains("the values are gone"), "{text}");
}

#[test]
fn a_write_that_comes_just_after_the_exchange_is_looked_up_again() {
    let (desk, bench) = Bench::new(&counting(1, 0), State::Run);
    bench.lock().has_ended = true;
    assert!(desk.change(&bench, &counting(2, 5).encode()).is_err());
    let mut turning = bench.lock();
    (turning.has_ended, turning.turns_before_write) = (false, true);
    drop(turning);
    desk.write(&bench, "Main.Kept", &json!(5)).unwrap();
    assert_eq!(value(&desk, &bench, "Main.Kept"), 5);
    assert_eq!(value(&desk, &bench, "Main.Extra0"), "0");
}

/// Straight on the lines, because the desk never sends more than one.
#[test]
fn a_box_that_finds_no_room_is_kept_and_one_for_another_program_is_refused() {
    let artifact = counting(1, 0);
    let (first, _reader) = Loaded::new(machine(&artifact), 1);
    let (mut scan, mut lines) = ScanProgram::new(first);
    let mut readers = Vec::new();
    let mut send = |lines: &mut ProgramLines, from, generation| {
        let (program, reader) = Loaded::new(machine(&artifact), generation);
        readers.push(reader);
        let change = Box::new(Change {
            program,
            plan: CopyPlan::default(),
            from,
        });
        lines.changes.try_push(change).is_ok()
    };
    let turn = |scan: &mut ScanProgram| {
        let work = allocation_counter::measure(|| scan.begin());
        assert_eq!((work.count_total, work.count_current), (0, 0));
        scan.frame().generation
    };
    assert!(send(&mut lines, 9, 2));
    assert_eq!(turn(&mut scan), 1, "made for program 9");
    let back = lines.returned.try_pop().unwrap();
    assert!(!back.accepted && back.change.from == 9);

    // Four come back and nobody takes them. The fifth stays in the scan, and the sixth waits.
    for generation in 2..=5 {
        assert!(send(&mut lines, generation - 1, generation));
        assert_eq!(turn(&mut scan), generation);
    }
    assert!(send(&mut lines, 5, 6));
    assert_eq!(turn(&mut scan), 6);
    assert!(send(&mut lines, 6, 7));
    for _ in 0..3 {
        assert_eq!(turn(&mut scan), 6);
    }
    assert!(lines.returned.try_pop().unwrap().accepted);
    assert_eq!(turn(&mut scan), 7);
    let mut returned = 0;
    while lines.returned.try_pop().is_some() {
        turn(&mut scan);
        returned += 1;
    }
    assert_eq!(returned, 5);
}

/// `Block` is only here for its layout.
#[test]
fn a_program_with_many_blocks_is_shown_with_all_of_them() {
    let mut n = Names::new();
    let ton = n.standard(Block::Ton);
    let all = n.array(&[(1, 5_000)], ton);
    n.var("t", all, NONE);
    let artifact = artifact(n, "src/a.st", |b, _| {
        b.op(Op::Ret);
    });
    let (desk, bench) = Bench::new(&artifact, State::Run);
    let page = desk.variables(&bench, "", 19_998, 1_000).unwrap();
    assert_eq!((page.total, page.variables.len()), (20_000, 2));
    assert_eq!(page.variables[1].name, "Main.t[5000].ET");
}
