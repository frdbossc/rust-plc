//! Chapters 9.1 to 9.4.

use plc_vm::Value;

use crate::run::*;

const SCAN: i64 = 10 * MS;

fn yes(value: bool) -> Value {
    Value::Bool(value)
}

// R-9.1.1, R-9.1.4, R-9.1.5
#[test]
fn the_program_time() {
    let mut plc = Plc::main(
        "a, b : TIME; n : INT; t : TON; m : DINT;",
        "a := TIME(); FOR m := 1 TO 1000 DO END_FOR; b := TIME(); n := n + 1;
        IF n = 1 OR n = 5 THEN t(IN := TRUE, PT := T#1s); t(); END_IF;",
    );
    for scan in 0..4 {
        plc.scan();
        let time = scan * SCAN;
        assert_eq!(
            plc.show_all(&["Main.a", "Main.b", "Main.t.ET"]),
            format!("{time}ns {time}ns 0ns")
        );
    }
    plc.scan();
    assert_eq!(plc.show("Main.t.ET"), "40000000ns");
}

/// The number of the scan in which `Q` changes to `value`, with these inputs.
fn scan_of(block: &str, pt: i64, value: bool, input: &dyn Fn(i64) -> bool) -> Option<i64> {
    let mut plc = Plc::main(
        &format!("t : {block}; i : BOOL;"),
        &format!("t(IN := i, PT := T#{pt}ms);"),
    );
    (-1..10).find(|scan| {
        plc.set("Main.i", yes(input(*scan))).scan();
        *scan >= 1 && plc.get("Main.t.Q") == yes(value)
    })
}

// R-9.2.1
#[test]
fn the_scan_in_which_a_timer_switches() {
    for (pt, on, off, pulse) in [(0, 1, 1, 0), (10, 2, 2, 2), (15, 3, 3, 3), (20, 3, 3, 3)] {
        assert_eq!(
            scan_of("TON", pt, true, &|scan| scan >= 1),
            Some(on),
            "TON {pt}"
        );
        assert_eq!(
            scan_of("TOF", pt, false, &|scan| scan < 1),
            Some(off),
            "TOF {pt}"
        );
        let first = scan_of("TP", pt, true, &|scan| scan >= 1);
        assert_eq!(first, (pulse > 0).then_some(1), "TP {pt}");
        if pulse > 0 {
            let mut plc = Plc::main("t : TP;", &format!("t(IN := TRUE, PT := T#{pt}ms);"));
            let ends = (1..10).find(|_| plc.scan().get("Main.t.Q") == yes(false));
            assert_eq!(ends, Some(pulse), "TP {pt}");
        }
    }
}

/// Runs a timer with 20 ms and compares `Q` and `ET` in milliseconds.
fn table(block: &str, pt: &str, scans: &[(bool, bool, i64)]) {
    let mut plc = Plc::main(
        &format!("t : {block}; i : BOOL;"),
        &format!("t(IN := i, PT := T#{pt});"),
    );
    for (scan, (input, q, et)) in scans.iter().enumerate() {
        let found = plc.step("Main.i", yes(*input), &["Main.t.Q", "Main.t.ET"]);
        let expected = format!("{} {}ns", if *q { "TRUE" } else { "FALSE" }, et * MS);
        assert_eq!(found, expected, "{block} in scan {}", scan + 1);
    }
}

const T: bool = true;
const F: bool = false;

// R-9.2.2, R-9.2.5
#[test]
fn an_on_delay() {
    table(
        "TON",
        "20ms",
        &[
            (T, F, 0),
            (T, F, 10),
            (T, T, 20),
            (T, T, 20),
            (F, F, 0),
            (T, F, 0),
        ],
    );
    table(
        "TON",
        "15ms",
        &[(T, F, 0), (T, F, 10), (T, T, 15), (T, T, 15)],
    );
}

// R-9.2.3
#[test]
fn an_off_delay() {
    table(
        "TOF",
        "20ms",
        &[
            (T, T, 0),
            (F, T, 0),
            (F, T, 10),
            (F, F, 20),
            (F, F, 20),
            (T, T, 0),
        ],
    );
    table(
        "TOF",
        "20ms",
        &[
            (F, F, 0),
            (F, F, 0),
            (T, T, 0),
            (F, T, 0),
            (T, T, 0),
            (F, T, 0),
            (F, T, 10),
        ],
    );
}

// R-9.2.4
#[test]
fn a_pulse() {
    table(
        "TP",
        "20ms",
        &[(T, T, 0), (F, T, 10), (F, F, 0), (T, T, 0), (T, T, 10)],
    );
    // Longer than the pulse, an edge during it, and one in the call in which it ends.
    table(
        "TP",
        "20ms",
        &[(T, T, 0), (T, T, 10), (T, F, 20), (T, F, 20), (F, F, 0)],
    );
    table(
        "TP",
        "20ms",
        &[(T, T, 0), (F, T, 10), (T, T, 0), (F, T, 10), (F, F, 0)],
    );
    table(
        "TP",
        "30ms",
        &[(T, T, 0), (F, T, 10), (T, T, 20), (T, F, 30), (F, F, 0)],
    );
}

// R-9.2.6, R-9.2.7
#[test]
fn another_preset_time() {
    let mut plc = Plc::main("t : TON; p : TIME := T#50ms;", "t(IN := TRUE, PT := p);");
    plc.scan().scan().scan();
    let all = ["Main.t.Q", "Main.t.ET"];
    let time = |ms: i64| Value::Time(ms * MS);
    assert_eq!(plc.show_all(&all), "FALSE 20000000ns");
    assert_eq!(plc.step("Main.p", time(25), &all), "TRUE 25000000ns");
    assert_eq!(plc.step("Main.p", time(100), &all), "FALSE 35000000ns");
    assert_eq!(plc.step("Main.p", time(-5), &all), "TRUE 0ns");
    let mut plc = Plc::main(
        "t : TOF; p : TIME := T#10ms; i : BOOL := TRUE;",
        "t(IN := i, PT := p);",
    );
    plc.scan();
    plc.set("Main.i", yes(false)).scan().scan();
    assert_eq!(plc.show_all(&all), "FALSE 10000000ns");
    assert_eq!(plc.step("Main.p", time(100), &all), "FALSE 10000000ns");
}

/// Runs a timer with another `PT` in each scan. Gives `Q` and `ET` in milliseconds.
fn with_times(block: &str, scans: &[(bool, i64, bool, i64)]) {
    let mut plc = Plc::main(
        &format!("t : {block}; i : BOOL; p : TIME;"),
        "t(IN := i, PT := p);",
    );
    for (scan, (input, pt, q, et)) in scans.iter().enumerate() {
        plc.set("Main.i", yes(*input));
        let found = plc.step("Main.p", Value::Time(pt * MS), &["Main.t.Q", "Main.t.ET"]);
        let q = if *q { "TRUE" } else { "FALSE" };
        assert_eq!(
            found,
            format!("{q} {}ns", et * MS),
            "{block}, scan {}",
            scan + 1
        );
    }
}

// R-9.2.6
#[test]
fn another_preset_time_for_every_timer() {
    // Longer after it has come on, then shorter.
    with_times(
        "TON",
        &[
            (T, 10, F, 0),
            (T, 10, T, 10),
            (T, 30, F, 20),
            (T, 30, T, 30),
            (T, 5, T, 5),
            (T, 25, F, 15),
        ],
    );
    // Shorter and longer while it runs. After the end nothing changes.
    with_times(
        "TOF",
        &[
            (T, 50, T, 0),
            (F, 50, T, 0),
            (F, 50, T, 10),
            (F, 90, T, 20),
            (F, 25, F, 25),
            (F, 90, F, 25),
            (F, 5, F, 25),
            (T, 5, T, 0),
        ],
    );
    with_times(
        "TP",
        &[
            (T, 50, T, 0),
            (T, 50, T, 10),
            (T, 90, T, 20),
            (T, 25, F, 25),
            (T, 90, F, 25),
            (T, 5, F, 25),
            (F, 90, F, 0),
            (T, 90, T, 0),
        ],
    );
}

// R-9.2.7
#[test]
fn a_negative_preset_time() {
    with_times(
        "TON",
        &[
            (F, -10, F, 0),
            (T, -10, T, 0),
            (T, -10, T, 0),
            (F, -10, F, 0),
        ],
    );
    with_times(
        "TOF",
        &[
            (T, -10, T, 0),
            (T, -10, T, 0),
            (F, -10, F, 0),
            (F, 50, F, 0),
        ],
    );
    with_times(
        "TP",
        &[
            (T, -10, F, 0),
            (T, -10, F, 0),
            (F, -10, F, 0),
            (T, 50, T, 0),
            (T, -10, F, 0),
        ],
    );
}

/// Runs a block with one input in each scan and gives its output.
fn edges(block: &str, inputs: &[bool]) -> Vec<bool> {
    let mut plc = Plc::main(&format!("e : {block}; i : BOOL;"), "e(CLK := i);");
    let output = |input: &bool| plc.set("Main.i", yes(*input)).scan().get("Main.e.Q") == yes(true);
    inputs.iter().map(output).collect()
}

// R-9.3.1, R-9.3.2
#[test]
fn edge_blocks() {
    assert_eq!(edges("R_TRIG", &[T, T, F, F, T]), [T, F, F, F, T]);
    assert_eq!(edges("R_TRIG", &[F, T, F, T, T]), [F, T, F, T, F]);
    assert_eq!(edges("F_TRIG", &[F, T, T, F, F]), [F, F, F, T, F]);
    assert_eq!(edges("F_TRIG", &[T, F, T, F, F]), [F, T, F, T, F]);
}

// R-9.3.3, R-9.3.4
#[test]
fn latches() {
    let mut plc = Plc::main(
        "a, b : BOOL; x : SR; y : RS;",
        "x(S1 := a, R := b); y(S := a, R1 := b);",
    );
    for (set, reset, sr, rs) in [
        (F, F, F, F),
        (T, F, T, T),
        (F, F, T, T),
        (F, T, F, F),
        (T, T, T, F),
        (F, F, T, F),
    ] {
        plc.set("Main.a", yes(set)).set("Main.b", yes(reset)).scan();
        assert_eq!(
            (plc.get("Main.x.Q1"), plc.get("Main.y.Q1")),
            (yes(sr), yes(rs)),
            "{set} {reset}"
        );
    }
}

/// Calls a counter once for each text: the names of the inputs that are TRUE. Gives all outputs.
fn count(block: &str, start: &str, pv: i16, outputs: &[&str], calls: &[(&str, &str)]) {
    let inputs = match block {
        "CTU" => "CU := i.0, R := i.2",
        "CTD" => "CD := i.1, LD := i.3",
        _ => "CU := i.0, CD := i.1, R := i.2, LD := i.3",
    };
    // `load` brings a CTUD or CTD to its start.
    let mut plc = Plc::main(
        &format!("c : {block}; i : BYTE; pv : INT := {start};"),
        &format!("c({inputs}, PV := pv);"),
    );
    if start != "0" {
        plc.set("Main.i", Value::Uint(8))
            .scan()
            .set("Main.i", Value::Uint(0))
            .scan();
    }
    plc.set("Main.pv", Value::Int(pv.into()));
    let paths: Vec<_> = outputs
        .iter()
        .map(|name| format!("Main.c.{name}"))
        .collect();
    let paths: Vec<_> = paths.iter().map(String::as_str).collect();
    for (call, (on, expected)) in calls.iter().enumerate() {
        let bits = ["CU", "CD", "R", "LD"].iter().enumerate();
        let bits = bits
            .map(|(i, name)| u64::from(on.split(' ').any(|on| on == *name)) << i)
            .sum();
        let found = plc.step("Main.i", Value::Uint(bits), &paths);
        assert_eq!(found, *expected, "{block}, call {}", call + 1);
    }
}

// R-9.4.1, R-9.4.2
#[test]
fn counting_up() {
    let calls = [
        ("CU", "FALSE 1"),
        ("CU", "FALSE 1"),
        ("", "FALSE 1"),
        ("CU", "TRUE 2"),
        ("CU R", "FALSE 0"),
        // This edge was seen during the reset.
        ("", "FALSE 0"),
        ("CU R", "FALSE 0"),
        ("CU", "FALSE 0"),
        ("", "FALSE 0"),
        ("CU", "FALSE 1"),
    ];
    count("CTU", "0", 2, &["Q", "CV"], &calls);
    count("CTU", "0", 0, &["Q", "CV"], &[("", "TRUE 0")]);
    let mut plc = Plc::main(
        "c : CTU; n : DINT;",
        "FOR n := 1 TO 40000 DO c(CU := TRUE, PV := 32767); c(CU := FALSE); END_FOR;",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.c.Q", "Main.c.CV"]), "TRUE 32767");
}

// R-9.4.3
#[test]
fn counting_down() {
    let calls = [
        ("LD", "FALSE 2"),
        ("CD", "FALSE 1"),
        ("CD", "FALSE 1"),
        ("", "FALSE 1"),
        ("CD", "TRUE 0"),
        ("", "TRUE 0"),
        ("CD", "TRUE -1"),
        ("CD LD", "FALSE 2"),
        ("CD", "FALSE 2"),
    ];
    count("CTD", "0", 2, &["Q", "CV"], &calls);
    count(
        "CTD",
        "-32767",
        0,
        &["Q", "CV"],
        &[
            ("CD", "TRUE -32768"),
            ("", "TRUE -32768"),
            ("CD", "TRUE -32768"),
        ],
    );
}

// R-9.4.4
#[test]
fn counting_both_ways() {
    let calls = [
        ("CU", "FALSE FALSE 1"),
        ("CD", "FALSE TRUE 0"),
        ("", "FALSE TRUE 0"),
        ("CU CD", "FALSE TRUE 0"),
        ("LD", "TRUE FALSE 2"),
        ("LD R", "FALSE TRUE 0"),
        ("LD CU", "TRUE FALSE 2"),
        ("CU", "TRUE FALSE 2"),
        ("", "TRUE FALSE 2"),
        ("CU", "TRUE FALSE 3"),
    ];
    count("CTUD", "0", 2, &["QU", "QD", "CV"], &calls);
    count(
        "CTUD",
        "32766",
        5,
        &["CV"],
        &[("CU", "32767"), ("", "32767"), ("CU", "32767")],
    );
    count(
        "CTUD",
        "-32767",
        5,
        &["CV"],
        &[("CD", "-32768"), ("", "-32768"), ("CD", "-32768")],
    );
}
