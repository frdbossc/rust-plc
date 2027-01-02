//! What the PLC does with the alarms: the rules of `docs/design/alarms.md` with their numbers.
//! The programs are compiled.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use plc_lang::{Limits, SourceFile};
use plc_runtime::alarms::{
    Acknowledged, AlarmView, Book, Follow, HistoryView, List, Which, HISTORY,
};
use plc_runtime::desk::{Desk, Scan};
use plc_runtime::host::Command;
use plc_runtime::program::{Change, Loaded, Outcome, ScanProgram, Write, MAX_VALUE};
use plc_runtime::service::ServiceError;
use plc_runtime::state::State;
use plc_vm::{Artifact, Machine};
use serde_json::json;

use crate::bench::{machine, Bench};

pub fn compile(text: &str) -> Artifact {
    let file = SourceFile {
        path: "src/main.st".to_string(),
        text: text.into(),
    };
    let output = plc_lang::compile(&[file], &Limits::default());
    let artifact = output.artifact;
    let artifact = artifact.unwrap_or_else(|| panic!("{text}\n{:?}", output.diagnostics));
    Artifact::decode(&artifact.encode()).unwrap()
}

fn unix_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    since.as_millis() as u64
}

/// `Main.a` needs an acknowledgement and `Main.w` doesn't. `Pulse` is TRUE for one scan.
const TWO: &str = "PROGRAM Main
VAR
    A, W, Pulse, Ack : BOOL;
    a_ : ALARM := (Text := 'it is wrong');
    w_ : ALARM := (Text := 'it may be wrong', Class := AlarmClass#Warning);
END_VAR
    a_(Signal := A OR Pulse, Ack := Ack);
    w_(Signal := W);
    Pulse := FALSE;
END_PROGRAM";

/// `name AW` for each alarm of the list: active, waiting, or `-`.
fn list(desk: &Desk, bench: &Bench) -> Vec<String> {
    let page = desk.alarms(bench, Which::Present, 0, 9_999).unwrap();
    assert_eq!(page.total, page.alarms.len());
    let bit = |on: bool, name| if on { name } else { '-' };
    let show = |a: AlarmView| format!("{} {}{}", a.name, bit(a.active, 'A'), bit(a.waiting, 'W'));
    page.alarms.into_iter().map(show).collect()
}

fn view(desk: &Desk, bench: &Bench, name: &str) -> AlarmView {
    let page = desk.alarms(bench, Which::All, 0, 9_999).unwrap();
    page.alarms.into_iter().find(|a| a.name == name).unwrap()
}

fn history(desk: &Desk, limit: usize) -> Vec<HistoryView> {
    let entries = desk.alarm_history(limit);
    entries.iter().map(HistoryView::from).collect()
}

/// The changes since the last call, in their order.
fn news(desk: &Desk, last: &mut u64) -> Vec<String> {
    let mut new = history(desk, HISTORY);
    new.retain(|entry| entry.seq > *last);
    new.reverse();
    *last = new.last().map_or(*last, |entry| entry.seq);
    new.into_iter()
        .map(|e| format!("{} {}", e.change, e.name.unwrap_or(e.text)))
        .collect()
}

fn set(desk: &Desk, bench: &Bench, path: &str, on: bool) {
    desk.write(bench, path, &json!(on)).unwrap();
}

/// Writes a BOOL without a turn, so what comes next is in the same turn.
fn queue(desk: &Desk, bench: &Bench, path: &str, on: bool) {
    let leaf = desk.artifact(bench).symbols.find(path).unwrap();
    let plc_vm::Place::Byte(at) = leaf.place else {
        panic!("{path}")
    };
    let mut write = Write {
        generation: bench.now().generation,
        at,
        len: 1,
        bytes: [0; MAX_VALUE],
    };
    write.bytes[0] = on.into();
    bench.push(0, Command::Write(write));
}

fn names(result: (usize, Vec<Acknowledged>)) -> Vec<String> {
    let (count, list) = result;
    assert_eq!(count, list.len());
    list.into_iter()
        .map(|a| {
            format!(
                "{}{}",
                a.alarm.path,
                if a.is_active { " still active" } else { "" }
            )
        })
        .collect()
}

// A-2.1
#[test]
fn every_change_is_seen_also_one_of_a_single_scan() {
    let (desk, bench) = Bench::new(&compile(TWO), State::Run);
    let last = &mut 0;
    // The write is taken at the start of the scan in which the program sees it.
    set(&desk, &bench, "Main.Pulse", true);
    let cycle = bench.lock().cycle - 1;
    bench.turn();
    assert_eq!(news(&desk, last), ["came Main.a_", "gone Main.a_"]);
    let entries = history(&desk, 2);
    assert_eq!((entries[1].cycle, entries[0].cycle), (cycle, cycle + 1));

    // By the program.
    set(&desk, &bench, "Main.Ack", true);
    assert_eq!(news(&desk, last), ["acknowledged Main.a_"]);
    set(&desk, &bench, "Main.Ack", false);
    // By a request, and by somebody who writes the variable.
    for by_request in [true, false] {
        set(&desk, &bench, "Main.A", true);
        assert_eq!(news(&desk, last), ["came Main.a_"]);
        match by_request {
            true => drop(desk.acknowledge(&bench, None).unwrap()),
            false => set(&desk, &bench, "Main.a_.Waiting", false),
        }
        assert_eq!(news(&desk, last), ["acknowledged Main.a_"]);
        set(&desk, &bench, "Main.A", false);
        assert_eq!(news(&desk, last), ["gone Main.a_"]);
    }
    // Both in one scan: a call acknowledges first.
    set(&desk, &bench, "Main.A", true);
    bench.lock().turns_before_write = false;
    news(&desk, last);
    let stopping = "PROGRAM Main VAR A, W, Pulse, Ack : BOOL;
        a_ : ALARM := (Text := 'x'); w_ : ALARM := (Text := 'y'); END_VAR
        a_(Signal := FALSE, Ack := TRUE); END_PROGRAM";
    desk.change(&bench, &compile(stopping)).unwrap();
    assert_eq!(news(&desk, last), ["acknowledged Main.a_", "gone Main.a_"]);
}

/// It is waiting before and after the scan, so nobody sees the acknowledgement.
// A-2.1, A-3.1
#[test]
fn an_acknowledgement_in_the_scan_in_which_it_comes_again_is_not_told() {
    let (desk, bench) = Bench::new(&compile(TWO), State::Run);
    let last = &mut 0;
    set(&desk, &bench, "Main.A", true);
    set(&desk, &bench, "Main.A", false);
    assert_eq!(news(&desk, last), ["came Main.a_", "gone Main.a_"]);
    queue(&desk, &bench, "Main.Ack", true);
    set(&desk, &bench, "Main.A", true);
    assert_eq!(news(&desk, last), ["came Main.a_"]);
    assert_eq!(list(&desk, &bench), ["Main.a_ AW"]);
}

/// A scan that comes late counts with its real time, also for `Delay`.
#[test]
fn the_delay_of_an_alarm_is_real_time() {
    let source = "PROGRAM Main VAR On : BOOL; a : ALARM := (Text := 'x'); END_VAR
        a(Signal := On, Delay := T#100ms); END_PROGRAM";
    let (desk, bench) = Bench::new(&compile(source), State::Run);
    let last = &mut 0;
    set(&desk, &bench, "Main.On", true);
    bench.lock().elapsed_ns = 60_000_000;
    bench.turn();
    assert_eq!(news(&desk, last), [""; 0], "60 ms");
    // The time stands still in STOP.
    bench.command(Command::Stop);
    bench.turn();
    bench.command(Command::Start);
    assert_eq!(news(&desk, last), [""; 0]);
    bench.turn();
    assert_eq!(news(&desk, last), ["came Main.a"]);
}

/// `Active` is the same before and after the scan, but only an alarm that comes begins to wait.
// A-2.1
#[test]
fn an_alarm_that_two_calls_hide_is_seen_when_it_waits() {
    let source = "PROGRAM Main VAR S1, S2 : BOOL;
        e : ALARM := (Text := 'e'); i : ALARM := (Text := 'i', Class := AlarmClass#Info); END_VAR
        e(Signal := S1); e(Signal := S2); i(Signal := S1); i(Signal := S2);
        S1 := S2; END_PROGRAM";
    let (desk, bench) = Bench::new(&compile(source), State::Run);
    let last = &mut 0;
    set(&desk, &bench, "Main.S1", true);
    let cycle = bench.lock().cycle - 1;
    assert_eq!(news(&desk, last), ["came Main.e", "gone Main.e"]);
    let seen = view(&desk, &bench, "Main.e");
    assert!(seen.waiting && !seen.active && seen.gone_ms == seen.came_ms);
    assert_eq!(seen.came_cycle, Some(cycle));
    assert_eq!(view(&desk, &bench, "Main.i").came_ms, None);

    // Active, then gone and back in one scan.
    set(&desk, &bench, "Main.S2", true);
    desk.acknowledge(&bench, None).unwrap();
    news(&desk, last);
    set(&desk, &bench, "Main.S1", false);
    assert_eq!(news(&desk, last), ["gone Main.e", "came Main.e"]);
    let seen = view(&desk, &bench, "Main.e");
    assert!(seen.waiting && seen.active && seen.gone_ms.is_none());
}

/// The program stops with an error after the call.
// A-2.1
#[test]
fn an_alarm_of_the_scan_that_fails_is_seen() {
    let source = "PROGRAM Main VAR z : INT; a : ALARM := (Text := 'x'); END_VAR
        a(Signal := TRUE); z := 1 / z; END_PROGRAM";
    let (desk, bench) = Bench::new(&compile(source), State::Run);
    assert_eq!(bench.lock().turn().state, State::Fault);
    assert_eq!(news(&desk, &mut 0), ["came Main.a"]);
    assert_eq!(list(&desk, &bench), ["Main.a AW"]);
}

// A-2.2
#[test]
fn the_list_has_what_is_active_or_waiting() {
    let (desk, bench) = Bench::new(&compile(TWO), State::Run);
    let counts = || {
        let frame = bench.turn().program;
        (frame.alarms_active, frame.alarms_waiting)
    };
    assert_eq!(list(&desk, &bench), [""; 0]);
    set(&desk, &bench, "Main.A", true);
    assert_eq!(list(&desk, &bench), ["Main.a_ AW"]);
    assert_eq!(counts(), (1, 1));
    set(&desk, &bench, "Main.W", true);
    // The newest first.
    assert_eq!(list(&desk, &bench), ["Main.w_ A-", "Main.a_ AW"]);
    assert_eq!(counts(), (2, 1));
    set(&desk, &bench, "Main.A", false);
    set(&desk, &bench, "Main.W", false);
    assert_eq!(list(&desk, &bench), ["Main.a_ -W"]);
    assert_eq!(counts(), (0, 1));
    assert_eq!(
        names(desk.acknowledge(&bench, Some("main.A_")).unwrap()),
        ["Main.a_"]
    );
    assert_eq!(list(&desk, &bench), [""; 0]);
    assert_eq!(counts(), (0, 0));

    let all = desk.alarms(&bench, Which::All, 1, 5).unwrap();
    assert_eq!((all.total, all.alarms.len()), (2, 1));
    let AlarmView {
        name, class, text, ..
    } = &all.alarms[0];
    assert_eq!(
        (&name[..], *class, &text[..]),
        ("Main.w_", "Warning", "it may be wrong")
    );
}

// A-2.3
#[test]
fn times_stay_with_an_alarm_through_an_online_change() {
    let start = unix_ms();
    let first = compile(TWO);
    let (desk, bench) = Bench::new(&first, State::Run);
    let before = view(&desk, &bench, "Main.a_");
    assert_eq!(
        (before.came_ms, before.came_cycle, before.gone_ms),
        (None, None, None)
    );
    set(&desk, &bench, "Main.A", true);
    let cycle = bench.lock().cycle - 1;
    set(&desk, &bench, "Main.W", true);
    set(&desk, &bench, "Main.W", false);
    let (a, w) = (
        view(&desk, &bench, "Main.a_"),
        view(&desk, &bench, "Main.w_"),
    );
    let is_now = |ms: Option<u64>| ms.is_some_and(|ms| (start..=unix_ms()).contains(&ms));
    assert!(is_now(a.came_ms) && a.gone_ms.is_none());
    assert_eq!(a.came_cycle, Some(cycle));
    assert!(is_now(w.came_ms) && is_now(w.gone_ms));

    // New texts and another class, more alarms in front of them, and the way back.
    let second = TWO
        .replace("it is wrong", "it is very wrong")
        .replace("AlarmClass#Warning", "AlarmClass#Info")
        .replace(
            "    a_ : ALARM",
            "    n : ALARM := (Text := 'n'); X : LINT; a_ : ALARM",
        );
    let mut last = 0;
    news(&desk, &mut last);
    for (program, text, class) in [
        (compile(&second), "it is very wrong", "Info"),
        (first, "it is wrong", "Warning"),
    ] {
        std::thread::sleep(std::time::Duration::from_millis(3));
        desk.change(&bench, &program).unwrap();
        let (new_a, new_w) = (
            view(&desk, &bench, "Main.a_"),
            view(&desk, &bench, "Main.w_"),
        );
        assert_eq!(
            new_a,
            AlarmView {
                text: text.to_string(),
                ..a.clone()
            }
        );
        assert_eq!(new_w, AlarmView { class, ..w.clone() });
        assert_eq!(news(&desk, &mut last), [""; 0], "nothing happened to them");
    }
}

/// The path is the same, but the block around it is another one, so its variables start again.
// A-2.3, A-2.6
#[test]
fn an_alarm_in_another_block_is_another_alarm() {
    let source = |block: &str| {
        format!(
            "FUNCTION_BLOCK {block} VAR_INPUT S : BOOL; END_VAR
             VAR t : ALARM := (Text := 'x'); END_VAR t(Signal := S); END_FUNCTION_BLOCK
             PROGRAM Main VAR v : {block}; S : BOOL; END_VAR v(S := S); END_PROGRAM"
        )
    };
    let (desk, bench) = Bench::new(&compile(&source("One")), State::Run);
    set(&desk, &bench, "Main.S", true);
    let last = &mut 0;
    news(&desk, last);
    let old = view(&desk, &bench, "Main.v.t");
    desk.change(&bench, &compile(&source("Two"))).unwrap();
    // `Main.S` is still TRUE, so it comes in the first scan.
    assert_eq!(news(&desk, last), ["removed Main.v.t", "came Main.v.t"]);
    assert!(view(&desk, &bench, "Main.v.t").came_cycle > old.came_cycle);
}

// A-2.4
#[test]
fn acknowledging_works_in_every_state_and_twice_is_no_error() {
    let program = compile(TWO);
    let ready = |state: State| {
        let (desk, bench) = Bench::new(&program, State::Run);
        set(&desk, &bench, "Main.A", true);
        match state {
            State::Run => {}
            State::Stop => assert_eq!(bench.command(Command::Stop), Outcome::Accepted),
            State::Fault | State::Starting => {
                let error = plc_core::PlcError::FieldbusFault;
                plc_core::PlcProgram::on_engine_fault(&mut bench.lock().host, error);
                if state == State::Starting {
                    assert_eq!(bench.command(Command::Reset), Outcome::Accepted);
                }
            }
        }
        assert_eq!(bench.turn().state, state);
        (desk, bench)
    };
    for state in [State::Run, State::Stop, State::Fault, State::Starting] {
        for name in [Some("Main.a_"), None] {
            let (desk, bench) = ready(state);
            let cycle = bench.lock().cycle;
            let done = desk.acknowledge(&bench, name).unwrap();
            assert_eq!(names(done), ["Main.a_ still active"], "{state}");
            assert_eq!(bench.lock().cycle, cycle + 1, "in one scan");
            assert_eq!(list(&desk, &bench), ["Main.a_ A-"]);
            // Somebody else presses too, and nothing is waiting any more.
            let last = &mut 0;
            news(&desk, last);
            assert_eq!(names(desk.acknowledge(&bench, name).unwrap()), [""; 0]);
            assert_eq!(
                names(desk.acknowledge(&bench, Some("Main.w_")).unwrap()),
                [""; 0]
            );
            assert_eq!(news(&desk, last), [""; 0]);
        }
    }
    let (desk, bench) = ready(State::Run);
    for (name, part) in [
        ("Main.x", "no alarm"),
        ("Main.A", "no alarm"),
        ("a_", "Main.a_"),
    ] {
        let Err(ServiceError::NotFound(text)) = desk.acknowledge(&bench, Some(name)) else {
            panic!("{name}")
        };
        assert!(text.contains(part), "{text}");
    }
}

/// It comes again in the same scan. The person has seen it before, so this is a new one.
// A-2.4
#[test]
fn an_alarm_that_comes_again_waits_again() {
    let source = "PROGRAM Main VAR n : DINT; a : ALARM := (Text := 'x'); END_VAR
        a(Signal := n MOD 2 = 0); n := n + 1; END_PROGRAM";
    let (desk, bench) = Bench::new(&compile(source), State::Run);
    let last = &mut 0;
    for _ in 0..6 {
        bench.turn();
        news(&desk, last);
        let is_coming = bench.lock().cycle % 2 == 0;
        assert_eq!(names(desk.acknowledge(&bench, None).unwrap()).len(), 1);
        let expected = match is_coming {
            true => vec!["acknowledged Main.a", "came Main.a"],
            false => vec!["acknowledged Main.a", "gone Main.a"],
        };
        assert_eq!(news(&desk, last), expected);
        let waiting = bench.lock().turn().program.alarms_waiting;
        assert_eq!(waiting, 1, "from this scan or the one before");
    }
}

/// The number of the alarm is one of the program before.
// A-2.4
#[test]
fn an_acknowledgement_that_meets_an_exchange_finds_the_same_alarm() {
    let more = TWO.replace(
        "    a_ : ALARM",
        "    n : ALARM := (Text := 'n'); a_ : ALARM",
    );
    let (desk, bench) = Bench::new(&compile(TWO), State::Run);
    set(&desk, &bench, "Main.A", true);
    bench.lock().has_ended = true;
    assert!(desk.change(&bench, &compile(&more)).is_err());
    let mut turning = bench.lock();
    (turning.has_ended, turning.turns_before_write) = (false, true);
    drop(turning);
    let done = desk.acknowledge(&bench, Some("Main.a_")).unwrap();
    assert_eq!(names(done), ["Main.a_ still active"]);
    assert_eq!(list(&desk, &bench), ["Main.a_ A-"]);
}

// A-2.5
#[test]
fn without_the_program_no_alarm_comes_or_goes() {
    let (desk, bench) = Bench::new(&compile(TWO), State::Run);
    set(&desk, &bench, "Main.A", true);
    bench.command(Command::Stop);
    let (before, last) = (view(&desk, &bench, "Main.a_"), &mut 0);
    news(&desk, last);
    set(&desk, &bench, "Main.A", false);
    set(&desk, &bench, "Main.W", true);
    for _ in 0..5 {
        bench.turn();
    }
    assert_eq!(view(&desk, &bench, "Main.a_"), before);
    assert_eq!(news(&desk, last), [""; 0]);
    bench.command(Command::Start);
    assert_eq!(news(&desk, last), ["gone Main.a_", "came Main.w_"]);
}

/// Also in STOP.
// A-2.1, A-2.5
#[test]
fn somebody_who_writes_the_bits_changes_the_alarm() {
    let (desk, bench) = Bench::new(&compile(TWO), State::Run);
    set(&desk, &bench, "Main.A", true);
    bench.command(Command::Stop);
    let last = &mut 0;
    news(&desk, last);
    set(&desk, &bench, "Main.a_.Active", false);
    assert_eq!(news(&desk, last), ["gone Main.a_"]);
    set(&desk, &bench, "Main.a_.Waiting", false);
    assert_eq!(news(&desk, last), ["acknowledged Main.a_"]);
    let frame = bench.lock().program_frame();
    assert_eq!((frame.alarms_active, frame.alarms_waiting), (0, 0));
    // Both in one turn: the write was first, so there is nothing left to acknowledge.
    set(&desk, &bench, "Main.a_.Waiting", true);
    news(&desk, last);
    queue(&desk, &bench, "Main.a_.Waiting", false);
    assert_eq!(names(desk.acknowledge(&bench, None).unwrap()), [""; 0]);
    assert_eq!(news(&desk, last), ["acknowledged Main.a_"]);

    set(&desk, &bench, "Main.w_.Active", true);
    assert_eq!(list(&desk, &bench), ["Main.w_ A-"]);
    assert_eq!(news(&desk, last), ["came Main.w_"]);
}

// A-2.6
#[test]
fn a_removed_alarm_leaves_the_list_and_the_history_tells_it() {
    let program = |alarms: &[&str]| {
        let one = |name: &&str| format!("{name} : ALARM := (Text := 'text of {name}');");
        let call = |name: &&str| format!("{name}(Signal := On);");
        let (vars, calls): (String, String) = (
            alarms.iter().map(one).collect(),
            alarms.iter().map(call).collect(),
        );
        compile(&format!(
            "PROGRAM Main VAR On : BOOL; {vars} END_VAR {calls} END_PROGRAM"
        ))
    };
    let (desk, bench) = Bench::new(&program(&["a", "b", "c"]), State::Run);
    let last = &mut 0;
    // Not on the list, so there is nothing to tell.
    desk.change(&bench, &program(&["b", "c", "d"])).unwrap();
    assert_eq!(news(&desk, last), [""; 0]);
    set(&desk, &bench, "Main.On", true);
    news(&desk, last);
    desk.change(&bench, &program(&["c", "a"])).unwrap();
    assert_eq!(
        news(&desk, last),
        ["removed Main.b", "removed Main.d", "came Main.a"]
    );
    assert_eq!(history(&desk, 3)[2].text, "text of b");
    assert_eq!(list(&desk, &bench), ["Main.a AW", "Main.c AW"]);

    let frame = bench.turn().program;
    assert_eq!((frame.alarms_active, frame.alarms_waiting), (2, 2));
}

// A-2.7
#[test]
fn only_retained_alarms_are_there_after_a_new_start() {
    let source = "PROGRAM Main VAR On : BOOL := TRUE; b : ALARM := (Text := 'b'); END_VAR
        VAR RETAIN a, g : ALARM := (Text := 'a'); n : INT; END_VAR
        a(Signal := On); b(Signal := On); g(Signal := n = 0); n := n + 1; END_PROGRAM";
    let program = compile(source);
    let (desk, bench) = Bench::new(&program, State::Run);
    bench.turn();
    assert_eq!(list(&desk, &bench), ["Main.b AW", "Main.a AW", "Main.g -W"]);
    let old = desk.values(&bench).unwrap();

    // As `RetainFile::restore` does it.
    let start = unix_ms();
    let symbols = &program.symbols;
    let (mut plan, _) = plc_vm::plan(symbols, symbols, plc_vm::Filter::Retained).unwrap();
    let mut machine = Machine::new(Arc::clone(&program.program));
    machine.restore(&old.data, old.now_ns, &mut plan);
    let (desk, bench) = Bench::starting(&program, machine, State::Stop);
    assert_eq!(list(&desk, &bench), ["Main.a AW", "Main.g -W"]);
    let (a, g) = (view(&desk, &bench, "Main.a"), view(&desk, &bench, "Main.g"));
    assert!(a.came_ms >= Some(start) && a.gone_ms.is_none());
    assert!(g.came_ms >= Some(start) && g.gone_ms == g.came_ms);
    assert_eq!(a.came_cycle, Some(0));
    assert_eq!(news(&desk, &mut 0), [""; 0], "it did not come now");
    let frame = bench.turn().program;
    assert_eq!((frame.alarms_active, frame.alarms_waiting), (1, 2));
}

/// The queue is full because nobody takes anything out of it.
// A-3.3
#[test]
fn the_list_is_right_when_changes_are_missing() {
    let source = "FUNCTION_BLOCK B VAR t : ALARM := (Text := 'x'); END_VAR
        VAR_INPUT S : BOOL; END_VAR t(Signal := S); END_FUNCTION_BLOCK
        PROGRAM Main VAR b : ARRAY[1..5000] OF B; i : INT; n : DINT; END_VAR
        FOR i := 1 TO 5000 DO b[i](S := n MOD 2 = 0); END_FOR; n := n + 1; END_PROGRAM";
    let program = compile(source);
    let (desk, bench) = Bench::starting(&program, machine(&program), State::Run);
    bench.lock().host.bus_started();
    for _ in 0..9 {
        bench.turn();
    }
    let frame = bench.lock().turn().program;
    assert_eq!((frame.alarms_active, frame.alarms_waiting), (0, 5_000));
    let page = desk.alarms(&bench, Which::Present, 0, 10_000).unwrap();
    assert_eq!(page.total, 5_000);
    assert!(page
        .alarms
        .iter()
        .all(|a| a.active && a.waiting && a.gone_ms.is_none()));
    let last = history(&desk, 1);
    assert_eq!((last[0].seq, last[0].change), (16_384, "gone"));
    // Told as soon as there is room, also when nothing comes after it. There were 11 scans.
    assert_eq!(bench.command(Command::Stop), Outcome::Accepted);
    let entries = history(&desk, 2);
    assert_eq!((entries[0].change, &entries[1]), ("missing", &last[0]));
    let text = format!("{} changes came too fast", 11 * 5_000 - 16_384);
    assert!(entries[0].text.starts_with(&text), "{entries:?}");
    assert_eq!(entries[0].name, None);
}

/// xorshift64
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
}

/// What an alarm is, worked out from the rules and not from the memory of the program.
#[derive(Clone, Default, Debug)]
struct Model {
    exists: bool,
    needs_ack: bool,
    signal: bool,
    ack: bool,
    last_ack: bool,
    active: bool,
    waiting: bool,
    came: Option<u64>,
}

const MODELS: usize = 12;

impl Model {
    fn call(&mut self, name: &str, cycle: u64, events: &mut Vec<String>) {
        let was = (self.active, self.waiting);
        if self.ack && !self.last_ack {
            self.waiting = false;
        }
        self.last_ack = self.ack;
        self.active = self.signal;
        let comes = self.active && !was.0;
        if comes {
            self.waiting |= self.needs_ack;
            self.came = Some(cycle);
        }
        // Only the end of a scan can be seen.
        if was.1 && !self.waiting {
            events.push(format!("acknowledged {name}"));
        }
        if was.0 && !self.active {
            events.push(format!("gone {name}"));
        }
        if comes {
            events.push(format!("came {name}"));
        }
    }
}

/// A program with these alarms in this order. Those with an even number need no acknowledgement
/// when `flip` is set.
fn program_of(order: &[usize], flip: bool) -> Artifact {
    let mut text = String::from("PROGRAM Main VAR ");
    let mut calls = String::new();
    for n in 0..MODELS {
        text += &format!("S{n}, K{n} : BOOL; ");
    }
    for n in order {
        let class = if needs_ack(*n, flip) { "Error" } else { "Info" };
        text += &format!("m{n} : ALARM := (Text := 't{n}', Class := AlarmClass#{class}); ");
        calls += &format!("m{n}(Signal := S{n}, Ack := K{n}); ");
    }
    compile(&format!("{text} END_VAR {calls} END_PROGRAM"))
}

fn needs_ack(n: usize, flip: bool) -> bool {
    n % 2 == 1 || !flip
}

/// Signals, acknowledgements from the program and from outside, stops, and online changes that
/// add, remove and move alarms. The model knows only the rules.
// A-2.1, A-2.2, A-2.3, A-2.4, A-2.5, A-2.6, A-3.1
#[test]
fn a_second_model_sees_the_same() {
    let mut random = Random(0x1234_5678_9ABC_DEF1);
    let mut counts = std::collections::BTreeMap::new();
    // Acknowledged and come again in the same scan. The history has only `came`.
    let mut hidden = 0;
    for _ in 0..12 {
        let mut order: Vec<usize> = (0..MODELS / 2).collect();
        let mut models = vec![Model::default(); MODELS];
        for n in &order {
            (models[*n].exists, models[*n].needs_ack) = (true, true);
        }
        let program = program_of(&order, false);
        let (desk, bench) = Bench::starting(&program, machine(&program), State::Run);
        bench.lock().host.bus_started();
        let last = &mut 0;
        for _ in 0..400 {
            let mut events = Vec::new();
            let cycle = bench.lock().cycle;
            let runs = bench.lock().host.state() == State::Run;
            // One of these, always in one turn.
            let mut has_run = runs;
            let n = random.below(MODELS);
            match random.below(11) {
                0..=4 => {
                    let on = random.chance(50);
                    set(&desk, &bench, &format!("Main.S{n}"), on);
                    models[n].signal = on;
                }
                5 => {
                    let on = random.chance(50);
                    set(&desk, &bench, &format!("Main.K{n}"), on);
                    models[n].ack = on;
                }
                6 => {
                    let name = format!("Main.m{n}");
                    let one = random.chance(70);
                    let result = desk.acknowledge(&bench, one.then_some(&name[..]));
                    if one && !models[n].exists {
                        assert!(matches!(result, Err(ServiceError::NotFound(_))));
                        continue;
                    }
                    let mut expected = Vec::new();
                    for at in order.iter().filter(|at| !one || **at == n) {
                        if std::mem::take(&mut models[*at].waiting) {
                            events.push(format!("acknowledged Main.m{at}"));
                            let still = if models[*at].active {
                                " still active"
                            } else {
                                ""
                            };
                            expected.push(format!("Main.m{at}{still}"));
                        }
                    }
                    assert_eq!(names(result.unwrap()), expected);
                }
                7 => {
                    let command = if runs { Command::Stop } else { Command::Start };
                    assert_eq!(bench.command(command), Outcome::Accepted);
                    has_run = !runs;
                }
                8 => {
                    let mut new: Vec<usize> = (0..MODELS).filter(|_| random.chance(60)).collect();
                    for at in 1..new.len() {
                        new.swap(at, random.below(at + 1));
                    }
                    let flip = random.chance(50);
                    desk.change(&bench, &program_of(&new, flip)).unwrap();
                    for at in &order {
                        if !new.contains(at) {
                            if models[*at].active || models[*at].waiting {
                                events.push(format!("removed Main.m{at}"));
                            }
                            let (signal, ack) = (models[*at].signal, models[*at].ack);
                            models[*at] = Model {
                                signal,
                                ack,
                                ..Model::default()
                            };
                        }
                    }
                    for at in &new {
                        models[*at].exists = true;
                        models[*at].needs_ack = needs_ack(*at, flip);
                    }
                    order = new;
                }
                // One that waits comes again and is acknowledged, in the same scan.
                9 => {
                    let is_ready = |m: &Model| m.waiting && !m.active && !m.last_ack;
                    match order.iter().find(|at| is_ready(&models[**at])) {
                        Some(at) => {
                            queue(&desk, &bench, &format!("Main.K{at}"), true);
                            set(&desk, &bench, &format!("Main.S{at}"), true);
                            (models[*at].ack, models[*at].signal) = (true, true);
                        }
                        None => drop(bench.turn()),
                    }
                }
                _ => drop(bench.turn()),
            }
            assert_eq!(bench.lock().cycle, cycle + 1);
            if has_run {
                for at in &order {
                    let before = models[*at].clone();
                    let model = &mut models[*at];
                    model.call(&format!("Main.m{at}"), cycle, &mut events);
                    let is_acknowledged = before.waiting && model.ack && !before.last_ack;
                    hidden += usize::from(is_acknowledged && model.waiting);
                }
            }
            for event in &events {
                let what = event.split(' ').next().unwrap().to_string();
                *counts.entry(what).or_insert(0) += 1;
            }
            assert_eq!(news(&desk, last), events);

            // The list needs a copy, and that takes a turn of its own.
            let cycle = bench.lock().cycle;
            let found = list(&desk, &bench);
            assert_eq!(bench.lock().cycle, cycle + 1);
            let mut events = Vec::new();
            if bench.lock().host.state() == State::Run {
                for at in &order {
                    models[*at].call(&format!("Main.m{at}"), cycle, &mut events);
                }
            }
            assert_eq!(events, [""; 0], "a second call changes nothing");
            let mut present: Vec<_> = order
                .iter()
                .filter(|at| models[**at].active || models[**at].waiting)
                .collect();
            present.sort_by_key(|at| std::cmp::Reverse(models[**at].came));
            let bit = |on: bool, name| if on { name } else { '-' };
            let expected: Vec<_> = present
                .iter()
                .map(|at| {
                    let model = &models[**at];
                    let bits = (bit(model.active, 'A'), bit(model.waiting, 'W'));
                    format!("Main.m{at} {}{}", bits.0, bits.1)
                })
                .collect();
            assert_eq!(found, expected);
            let frame = bench.lock().program_frame();
            let count =
                |is: fn(&Model) -> bool| order.iter().filter(|at| is(&models[**at])).count() as u16;
            assert_eq!(frame.alarms_active, count(|m| m.active));
            assert_eq!(frame.alarms_waiting, count(|m| m.waiting));
        }
    }
    let least = counts.values().min().unwrap();
    assert!(counts.len() == 4 && *least > 50, "{counts:?}");
    assert!(hidden > 10, "only {hidden}");
}

/// The person who sent it got an error, but the scan takes it later.
// A-2.3, A-2.6
#[test]
fn a_change_that_the_scan_takes_late_is_like_every_other() {
    let less = TWO
        .replace(
            "    w_ : ALARM := (Text := 'it may be wrong', Class := AlarmClass#Warning);",
            "",
        )
        .replace("    w_(Signal := W);", "")
        .replace("it is wrong", "new text");
    let (desk, bench) = Bench::new(&compile(TWO), State::Run);
    set(&desk, &bench, "Main.A", true);
    set(&desk, &bench, "Main.W", true);
    let (a, last) = (view(&desk, &bench, "Main.a_"), &mut 0);
    news(&desk, last);
    bench.lock().has_ended = true;
    assert!(desk.change(&bench, &compile(&less)).is_err());
    assert_eq!(news(&desk, last), [""; 0], "the scan has not taken it");
    bench.lock().has_ended = false;
    let expected = AlarmView {
        text: "new text".to_string(),
        ..a
    };
    assert_eq!(view(&desk, &bench, "Main.a_"), expected);
    assert_eq!(list(&desk, &bench), ["Main.a_ AW"]);
    assert_eq!(news(&desk, last), ["removed Main.w_"]);
}

/// Straight on the lines, because the desk never sends a change that the scan refuses.
// A-2.3, A-2.6
#[test]
fn a_change_that_is_refused_does_nothing_to_the_alarms() {
    let alarms_of = |artifact: &Artifact| -> List {
        let alarms = artifact.alarms.list(&artifact.symbols);
        alarms.into_iter().map(Arc::new).collect()
    };
    let program = |name: &str| {
        compile(&format!(
            "PROGRAM Main VAR n : INT; {name} : ALARM := (Text := '{name}'); END_VAR
             n := n + 1; {name}(Signal := n > 1); END_PROGRAM"
        ))
    };
    let (old, new) = (program("Old"), program("New"));
    let (old_alarms, new_alarms) = (alarms_of(&old), alarms_of(&new));
    let (loaded, _reader) = Loaded::new(machine(&old), &old_alarms, 1);
    let (mut scan, mut lines, reports) = ScanProgram::new(loaded);
    let book = Book::new(reports, 1, Arc::clone(&old_alarms));
    let mut image = plc_runtime::Image::default();
    let mut turn = |scan: &mut ScanProgram, cycle| {
        scan.begin(cycle, 0);
        scan.run(cycle, 1_000_000, &mut image).unwrap();
        let frame = scan.frame();
        (frame.generation, frame.alarms_active, frame.alarms_waiting)
    };
    let mut readers = Vec::new();
    let mut send = |from, generation| {
        let (plan, _) = plc_vm::plan(&old.symbols, &new.symbols, plc_vm::Filter::All).unwrap();
        let (program, reader) = Loaded::new(machine(&new), &new_alarms, generation);
        readers.push(reader);
        let alarms = Follow::new(&old_alarms, &new_alarms, &plan);
        book.add_program(generation, Arc::clone(&new_alarms));
        let change = Change {
            program,
            plan,
            alarms,
            from,
        };
        assert!(lines.changes.try_push(Box::new(change)).is_ok());
    };
    let told = || -> Vec<_> {
        book.update(1);
        let entries = book.history(9);
        let show = |e: &HistoryView| format!("{} {}", e.change, e.name.as_ref().unwrap());
        entries
            .iter()
            .rev()
            .map(|e| show(&HistoryView::from(e)))
            .collect()
    };
    assert_eq!(turn(&mut scan, 0), (1, 0, 0));
    assert_eq!(turn(&mut scan, 1), (1, 1, 1));
    send(7, 2);
    assert_eq!(turn(&mut scan, 2), (1, 1, 1));
    assert_eq!(told(), ["came Main.Old"]);
    book.remove_program(2);
    // The one after it has the right names.
    send(1, 3);
    assert_eq!(turn(&mut scan, 3), (3, 1, 1));
    assert_eq!(
        told(),
        ["came Main.Old", "removed Main.Old", "came Main.New"]
    );
}
