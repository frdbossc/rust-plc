//! Chapter 9.10: the alarms.

use std::sync::Arc;

use plc_lang::{compile, Limits};
use plc_vm::{AlarmClass, Alarms, Artifact, Filter, Kind, TypeDef, Value};

use crate::run::*;
use crate::support::*;

/// Path, class and text of all alarms.
fn alarms(artifact: &Artifact) -> Vec<(String, AlarmClass, String)> {
    let all = artifact.alarms.list(&artifact.symbols);
    let all = all.into_iter();
    all.map(|a| (a.path, a.class, a.text.to_string())).collect()
}

fn alarm(path: &str, class: AlarmClass, text: &str) -> (String, AlarmClass, String) {
    (path.to_string(), class, text.to_string())
}

/// The block of the example, with its two alarms.
const VALVE: &str = "FUNCTION_BLOCK Valve
VAR_INPUT
    Open, IsOpen, Reset : BOOL;
END_VAR
VAR
    Timeout : ALARM := (Text := 'The valve did not open in time');
    Slow : ALARM := (Text := 'The valve is slow', Class := AlarmClass#Warning);
END_VAR
    Timeout(Signal := Open AND NOT IsOpen, Delay := T#2s, Ack := Reset);
    Slow(Signal := Open AND NOT IsOpen, Delay := T#1s);
END_FUNCTION_BLOCK\n";

// R-9.10.1
#[test]
fn an_alarm_is_an_instance() {
    let mut plc = Plc::main(
        "a : ALARM := (Text := 'x', Signal := TRUE, Delay := T#10ms); on : BOOL; q, w : BOOL;",
        "IF on THEN a(Active => q, Waiting => w); END_IF;",
    );
    let all = ["Main.a.Active", "Main.a.Waiting", "Main.q", "Main.w"];
    // Nothing changes without a call.
    assert_eq!(
        plc.step("Main.on", yes(false), &all),
        "FALSE FALSE FALSE FALSE"
    );
    assert_eq!(
        plc.step("Main.on", yes(true), &all),
        "FALSE FALSE FALSE FALSE"
    );
    assert_eq!(plc.step("Main.on", yes(true), &all), "TRUE TRUE TRUE TRUE");
    // Its inputs can be read and set from outside, and its outputs only be read.
    let mut plc = Plc::main(
        "a : ALARM := (Text := 'x'); d : TIME;",
        "a.Signal := TRUE; a.Delay := T#5ms; a(); d := a.Delay;",
    );
    plc.scan().scan();
    assert_eq!(plc.show_all(&["Main.a.Active", "Main.d"]), "TRUE 5000000ns");
    refused_in(
        "a : ALARM := (Text := 'x');",
        "E0402",
        &["a.Active := TRUE;"],
    );
    let found = check(&main_with("a : ALARM := (Text := 'x');", ""));
    assert_eq!(short(&found), [("W0102", 3)]);
    assert_eq!(
        found[0].message,
        "the alarm 'a' is never called, so it can never come"
    );
}

// R-9.10.2
#[test]
fn each_instance_is_an_alarm() {
    let text = format!(
        "{VALVE}VAR_GLOBAL Power : ALARM := (Text := 'No power', Class := AlarmClass#Info); END_VAR
        FUNCTION_BLOCK Line VAR In, Out : Valve; END_VAR In(); Out(); END_FUNCTION_BLOCK
        PROGRAM Main VAR Valves : ARRAY[1..2] OF Valve; L : Line; i : INT := 2; END_VAR
        Power(); L(); Valves[1](); Valves[i](Open := TRUE); END_PROGRAM"
    );
    let mut plc = Plc::new(&text);
    let (late, slow) = ("The valve did not open in time", "The valve is slow");
    let mut expected = vec![alarm("Power", AlarmClass::Info, "No power")];
    for valve in [
        "Main.Valves[1]",
        "Main.Valves[2]",
        "Main.L.In",
        "Main.L.Out",
    ] {
        expected.push(alarm(&format!("{valve}.Timeout"), AlarmClass::Error, late));
        expected.push(alarm(&format!("{valve}.Slow"), AlarmClass::Warning, slow));
    }
    assert_eq!(alarms(&plc.artifact), expected);
    // Only the second valve is late: after 2 s, and slow after 1 s.
    let seen = |plc: &Plc| {
        let all = expected.iter();
        let on = all.filter(|(path, ..)| plc.show(&format!("{path}.Active")) == "TRUE");
        on.map(|(path, ..)| path.clone()).collect::<Vec<_>>()
    };
    for scan in 0..=200 {
        plc.scan();
        let expected = match scan {
            0..100 => &[][..],
            100..200 => &["Main.Valves[2].Slow"],
            _ => &["Main.Valves[2].Timeout", "Main.Valves[2].Slow"],
        };
        assert_eq!(seen(&plc), expected, "scan {scan}");
    }
    assert_eq!(plc.show("Main.Valves[2].Timeout.Waiting"), "TRUE");
    // A warning needs no acknowledgement.
    assert_eq!(plc.show("Main.Valves[2].Slow.Waiting"), "FALSE");
}

/// The error of one declaration in the PROGRAM, on line 3.
fn declared(declaration: &str) -> Vec<(&'static str, u32)> {
    errors(&main_with(declaration, "a();"))
}

// R-9.10.3
#[test]
fn the_properties() {
    let parts = "TYPE Fault : ALARM; END_TYPE
        VAR_GLOBAL CONSTANT Note : STRING := 'It is $'on$''; Usual : AlarmClass := AlarmClass#Info; N : INT := 3; END_VAR";
    // The class, and whether it waits after it came.
    for (properties, class, waits) in [
        ("", AlarmClass::Error, true),
        (", Class := AlarmClass#Error", AlarmClass::Error, true),
        (", Class := AlarmClass.Warning", AlarmClass::Warning, false),
        (", class := ALARMCLASS#INFO", AlarmClass::Info, false),
        (", Class := Usual", AlarmClass::Info, false),
        (", NeedsAck := FALSE", AlarmClass::Error, false),
        (
            ", NeedsAck := N > 2, Class := AlarmClass#Info",
            AlarmClass::Info,
            true,
        ),
        (
            ", Delay := T#0s, NeedsAck := NOT TRUE",
            AlarmClass::Error,
            false,
        ),
    ] {
        for ty in ["ALARM", "Fault"] {
            let variable = format!("a : {ty} := (Text := Note{properties});");
            let mut plc = Plc::with(parts, &variable, "a(Signal := TRUE);");
            plc.scan();
            assert_eq!(
                alarms(&plc.artifact),
                [alarm("Main.a", class, "It is 'on'")]
            );
            let expected = format!("TRUE {}", waits.to_string().to_uppercase());
            assert_eq!(plc.show_all(&["Main.a.Active", "Main.a.Waiting"]), expected);
        }
    }
    let long = |n: usize| format!("a : ALARM := (Text := '{}');", "é".repeat(n));
    let plc = Plc::main(&long(254), "a();");
    assert_eq!(alarms(&plc.artifact)[0].2, "é".repeat(254));
    assert_eq!(declared(&long(255)), [("E0105", 3)]);

    for declaration in [
        "a : ALARM;",
        "a : ALARM := (Class := AlarmClass#Info);",
        "a : ALARM := (Delay := T#1s);",
        "a : ALARM := (Text := '');",
        "a : ALARM := (Text := '   ');",
        "a : ALARM := (Text := '$A0 $AD');",
        "a : ALARM := (Text := 'one$Ntwo');",
        "a : ALARM := (Text := 'a$00');",
        "a : ALARM := (Text := '$1B[2J');",
        "a : ALARM := (Text := 'a$7F');",
        "a : ALARM := (Text := 'a$85b');",
    ] {
        assert_eq!(declared(declaration), [("E0313", 3)], "{declaration}");
    }
    for (code, properties) in [
        ("E0401", "Text := 5"),
        ("E0401", "Text := 'x', Class := 1"),
        ("E0301", "Text := 'x', Class := Error"),
        ("E0301", "Text := 'x', Class := AlarmClass#Fault"),
        ("E0401", "Text := 'x', NeedsAck := 1"),
        ("E0403", "Text := t"),
        ("E0406", "Text := 'x', text := 'y'"),
        ("E0406", "Text := ['x']"),
        ("E0412", "Text := 'x', Priority := 3"),
        ("E0412", "Text := 'x', Active := TRUE"),
    ] {
        let found = declared(&format!("a : ALARM := ({properties}); t : STRING;"));
        assert_eq!(found, [(code, 3)], "{properties}");
    }
    // The help is that of an alarm, not of a timer.
    let found = check(&main_with("a : ALARM := 'x';", "a();"));
    assert_eq!(short(&found), [("E0406", 3)]);
    assert!(
        found[0].message.contains("(Text := 'No water')"),
        "{}",
        found[0].message
    );
    let found = check(&main_with("a : ALARM := (Text := 'one$Ntwo');", "a();"));
    assert!(
        found[0].message.ends_with("this has $0A"),
        "{}",
        found[0].message
    );
    // One declaration can have several names.
    let plc = Plc::main("a, b : ALARM := (Text := 'x');", "a(); b();");
    let both = ["Main.a", "Main.b"].map(|path| alarm(path, AlarmClass::Error, "x"));
    assert_eq!(alarms(&plc.artifact), both);
    // Two mistakes.
    assert_eq!(declared("a : ALARM := (NeedsAck := 1);").len(), 2);
}

// R-9.10.4
#[test]
fn properties_are_no_variables() {
    let variables = "a : ALARM := (Text := 'x'); s : STRING; b : BOOL; c : AlarmClass;";
    refused_in(
        variables,
        "E0313",
        &[
            "a(Text := 'y');",
            "a(Signal := TRUE, Class := AlarmClass#Info);",
            "a(NeedsAck => b);",
            "s := a.Text;",
            "a.Text := 'y';",
            "c := a.class;",
            "IF a.NeedsAck THEN ; END_IF;",
        ],
    );
    for (line, text) in [
        (
            1,
            "TYPE T : ALARM := (Text := 'x'); END_TYPE PROGRAM P END_PROGRAM",
        ),
        (
            1,
            "TYPE T : ALARM := (NeedsAck := TRUE); END_TYPE PROGRAM P END_PROGRAM",
        ),
        // Also when no property is in it: the text of the variable would take its place.
        (
            2,
            "TYPE A : ALARM;\nT : A := (Delay := T#5s); END_TYPE
            PROGRAM P VAR a : T := (Text := 'x'); END_VAR a(); END_PROGRAM",
        ),
    ] {
        let found = check(text);
        assert_eq!(short(&found), [("E0313", line)], "{text}");
        let help = found[0].help.as_deref().unwrap_or_default();
        assert!(help.contains("Fault : ALARM := (Text := "), "{help}");
    }
    let plc = Plc::main("a : ALARM := (Text := 'x');", "a();");
    let symbols = &plc.artifact.symbols;
    let paths: Vec<_> = symbols.leaves("").map(|(path, _)| path).collect();
    let all = ["Signal", "Delay", "Ack", "Active", "Waiting"];
    assert_eq!(paths, all.map(|name| format!("Main.a.{name}")));
    // Not even a hidden one: the text is nowhere in the memory.
    let plc = Plc::main("a : ALARM := (Text := 'Nobody finds me');", "a();");
    let image = &plc.artifact.program.image;
    assert!(!image.windows(6).any(|bytes| bytes == b"Nobody"));
}

// R-9.10.4, R-14.2.4
#[test]
fn an_online_change_keeps_the_state_and_takes_the_new_properties() {
    let with = |properties: &str, more: &str| {
        Plc::main(
            &format!("{more} on, ack : BOOL; a : ALARM := ({properties});"),
            "a(Signal := on, Delay := T#50ms, Ack := ack);",
        )
    };
    // The delay goes on: it comes in the sixth scan, whenever the change is.
    for change_at in 0..6 {
        let mut plc = with("Text := 'old'", "");
        plc.set("Main.on", yes(true));
        for scan in 0..6 {
            if scan == change_at {
                let new = with("Text := 'new', Class := AlarmClass#Warning", "x : LINT;");
                plc = plc.change_to(new, Filter::All);
                let expected = [alarm("Main.a", AlarmClass::Warning, "new")];
                assert_eq!(alarms(&plc.artifact), expected);
            }
            plc.scan();
            assert_eq!(
                plc.get("Main.a.Active"),
                yes(scan == 5),
                "{change_at} {scan}"
            );
        }
        // A warning doesn't wait.
        assert_eq!(plc.get("Main.a.Waiting"), yes(false));
    }
    // What is waiting stays so, also when it wouldn't wait any more.
    let mut plc = with("Text := 'x'", "");
    plc.set("Main.on", yes(true));
    for _ in 0..6 {
        plc.scan();
    }
    let mut plc = plc.change_to(
        with("Text := 'x', NeedsAck := FALSE", "x : LINT;"),
        Filter::All,
    );
    let all = ["Main.a.Active", "Main.a.Waiting"];
    assert_eq!(plc.scan().show_all(&all), "TRUE TRUE");
    assert_eq!(plc.step("Main.ack", yes(true), &all), "TRUE FALSE");
}

// R-9.10.5
#[test]
fn where_an_alarm_can_be_declared() {
    let start = ":= (Text := 'x')";
    for text in [
        format!("VAR_GLOBAL a : ALARM {start}; END_VAR PROGRAM P a(); END_PROGRAM"),
        format!("VAR_GLOBAL RETAIN a : ALARM {start}; END_VAR PROGRAM P VAR_EXTERNAL a : ALARM; END_VAR a(); END_PROGRAM"),
        format!("PROGRAM P VAR a, b : ALARM {start}; END_VAR a(); b(); END_PROGRAM"),
        format!("FUNCTION_BLOCK B VAR a : ALARM {start}; END_VAR a(); END_FUNCTION_BLOCK
            FUNCTION F VAR_IN_OUT b : B; END_VAR b(); END_FUNCTION
            PROGRAM P VAR b : B; END_VAR F(b := b); END_PROGRAM"),
    ] {
        accepted(&text);
    }
    let program = "PROGRAM P END_PROGRAM";
    for text in [
        "PROGRAM P VAR a : ARRAY[1..2] OF ALARM; END_VAR a[1](); END_PROGRAM".to_string(),
        format!("TYPE A : ALARM; B : ARRAY[1..2] OF A; END_TYPE {program}"),
        format!("TYPE S : STRUCT a : ALARM; END_STRUCT; END_TYPE {program}"),
        format!("FUNCTION_BLOCK B VAR_IN_OUT a : ALARM; END_VAR a(); END_FUNCTION_BLOCK {program}"),
        format!("FUNCTION_BLOCK B VAR_IN_OUT a : ALARM {start}; END_VAR a(); END_FUNCTION_BLOCK {program}"),
        format!("FUNCTION_BLOCK B VAR_INPUT a : ALARM {start}; END_VAR a(); END_FUNCTION_BLOCK {program}"),
        format!("FUNCTION_BLOCK B VAR_OUTPUT a : ALARM {start}; END_VAR a(); END_FUNCTION_BLOCK {program}"),
        format!("FUNCTION F VAR a : ALARM {start}; END_VAR a(); END_FUNCTION {program}"),
        format!("PROGRAM P VAR_TEMP a : ALARM {start}; END_VAR a(); END_PROGRAM"),
        format!("PROGRAM P VAR CONSTANT a : ALARM {start}; END_VAR a(); END_PROGRAM"),
    ] {
        let found = errors(&text);
        let codes: Vec<_> = found.into_iter().map(|(code, _)| code).collect();
        assert_eq!(codes, ["E0305"], "{text}");
    }
    let found = check("PROGRAM P VAR a : ARRAY[1..2] OF ALARM; END_VAR END_PROGRAM");
    assert!(found[0]
        .help
        .as_ref()
        .is_some_and(|help| help.contains("FUNCTION_BLOCK")));
}

// R-9.10.6
#[test]
fn the_table_of_scans() {
    let mut plc = Plc::main(
        "a : ALARM := (Text := 'x'); b : ALARM := (Text := 'x', NeedsAck := FALSE); on, ack : BOOL;",
        "a(Signal := on, Ack := ack, Delay := T#20ms); b(Signal := on, Ack := ack, Delay := T#20ms);",
    );
    let scans = [
        (true, false, "FALSE FALSE"),
        (true, false, "FALSE FALSE"),
        (true, false, "TRUE TRUE"),
        (false, false, "FALSE TRUE"),
        (false, true, "FALSE FALSE"),
        (true, true, "FALSE FALSE"),
        (true, true, "FALSE FALSE"),
        (true, true, "TRUE TRUE"),
        (true, false, "TRUE TRUE"),
        (true, true, "TRUE FALSE"),
    ];
    for (scan, (on, ack, expected)) in scans.into_iter().enumerate() {
        plc.set("Main.ack", yes(ack));
        let found = plc.step("Main.on", yes(on), &["Main.a.Active", "Main.a.Waiting"]);
        assert_eq!(found, expected, "scan {}", scan + 1);
        // Without NeedsAck only `Waiting` is different.
        assert_eq!(plc.show("Main.b.Active"), plc.show("Main.a.Active"));
        assert_eq!(plc.show("Main.b.Waiting"), "FALSE");
    }
}

// R-9.10.6
#[test]
fn two_calls_in_one_scan() {
    let mut plc = Plc::main(
        "a : ALARM := (Text := 'x'); on : BOOL := TRUE;",
        "IF on THEN a(Signal := TRUE); a(Signal := FALSE); END_IF;",
    );
    // It came and went in the same scan, so only `Waiting` tells it afterwards.
    let all = ["Main.a.Active", "Main.a.Waiting"];
    assert_eq!(plc.scan().show_all(&all), "FALSE TRUE");
}

/// The delay counts as in a TON, also when it changes.
// R-9.10.6
#[test]
fn the_delay_is_that_of_a_ton() {
    let mut plc = Plc::main(
        "a : ALARM := (Text := 'x'); t : TON; on : BOOL; d : TIME;",
        "a(Signal := on, Delay := d); t(IN := on, PT := d);",
    );
    for scan in 0..200i64 {
        let delay = [30, 0, 15, -5, 50][scan as usize / 7 % 5];
        plc.set("Main.d", Value::Time(delay * MS));
        let on = yes(scan % 11 > 2);
        let found = plc.step("Main.on", on, &["Main.a.Active", "Main.t.Q"]);
        assert!(
            ["TRUE TRUE", "FALSE FALSE"].contains(&&*found),
            "scan {scan}: {found}"
        );
    }
}

// R-9.10.7, R-1.3.6
#[test]
fn the_class_is_an_enumeration() {
    let mut plc = Plc::main(
        "c : AlarmClass; d : AlarmClass := AlarmClass#Info; i, k : INT;",
        "i := AlarmClass_TO_INT(d) * 10 + AlarmClass_TO_INT(AlarmClass.Warning);
        CASE d OF AlarmClass#Error: k := 1; AlarmClass#Info: k := 2; END_CASE; c := d;",
    );
    assert_eq!(plc.show("Main.c"), "#0");
    assert_eq!(
        plc.scan().show_all(&["Main.i", "Main.k", "Main.c"]),
        "21 2 #2"
    );
    let program = "PROGRAM P END_PROGRAM";
    for text in [
        "TYPE AlarmClass : (A, B); END_TYPE",
        "TYPE Alarm : INT; END_TYPE",
        "FUNCTION_BLOCK ALARM END_FUNCTION_BLOCK",
        "FUNCTION AlarmClass_TO_INT END_FUNCTION",
        "VAR_GLOBAL AlarmClass : INT; END_VAR",
    ] {
        assert_eq!(
            errors(&format!("{text} {program}")),
            [("E0303", 1)],
            "{text}"
        );
    }
    // As a variable, `Alarm` is a name like every other.
    accepted("TYPE Kind : (None, Hot); END_TYPE VAR_GLOBAL Alarm : Kind; END_VAR PROGRAM P VAR a : ALARM := (Text := 'x'); alarmclass : INT; END_VAR
        Alarm := Kind#Hot; a(Signal := Alarm = Kind#Hot); alarmclass := 1; END_PROGRAM");
}

/// The condition of chapter 9.10 for a number that wavers.
#[test]
fn hysteresis_in_the_condition() {
    let mut plc = Plc::main(
        "Hot : ALARM := (Text := 'Too hot'); Temp : REAL;",
        "Hot(Signal := Temp > 80.0 OR Hot.Active AND Temp > 78.0);",
    );
    for (temp, on) in [
        (79.0, false),
        (81.0, true),
        (79.0, true),
        (78.0, false),
        (79.0, false),
    ] {
        plc.step("Main.Temp", Value::Real(temp), &[]);
        assert_eq!(plc.get("Main.Hot.Active"), yes(on), "{temp}");
    }
}

/// The file with the retained variables has the symbols, but no texts.
// R-9.10.4, R-3.5.3
#[test]
fn a_retained_alarm_is_still_there_after_a_new_start() {
    let text = |text: &str| {
        format!("PROGRAM Main VAR RETAIN a : ALARM := (Text := '{text}'); END_VAR VAR b : ALARM := (Text := 'b'); on : BOOL; END_VAR
            a(Signal := on); b(Signal := on); END_PROGRAM")
    };
    let mut plc = Plc::new(&text("old"));
    plc.step("Main.on", yes(true), &[]);
    let symbols = plc_vm::Symbols::decode(&plc.artifact.symbols.encode()).unwrap();
    assert_eq!(symbols, *plc.artifact.symbols);
    let mut plc = plc.change_to(Plc::new(&text("new")), Filter::Retained);
    let all = [
        "Main.a.Active",
        "Main.a.Waiting",
        "Main.b.Active",
        "Main.b.Waiting",
    ];
    assert_eq!(plc.show_all(&all), "TRUE TRUE FALSE FALSE");
    assert_eq!(plc.scan().show_all(&all), "FALSE TRUE FALSE FALSE");
}

// R-12.1.11
#[test]
fn too_many_alarms() {
    let text = |count: usize| {
        format!("FUNCTION_BLOCK B VAR a, d : ALARM := (Text := 'x'); END_VAR a(); d(); END_FUNCTION_BLOCK
            FUNCTION_BLOCK Unused VAR c : ARRAY[1..9999] OF B; END_VAR c[1](); END_FUNCTION_BLOCK
            PROGRAM Main VAR x : ARRAY[1..{count}] OF B; END_VAR x[1](); END_PROGRAM")
    };
    let found = |count| {
        let output = compile(&[source("src/a.st", &text(count))], &Limits::default());
        let texts = output.diagnostics.into_iter().map(|d| (d.code, d.message));
        (texts.collect::<Vec<_>>(), output.artifact)
    };
    let (errors, artifact) = found(2_500);
    assert_eq!(errors, []);
    assert_eq!(alarms(&artifact.unwrap()).len(), 5_000);
    let (errors, _) = found(2_501);
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].0, "E0601");
    assert!(
        errors[0].1.starts_with("the program has 5002 alarms"),
        "{}",
        errors[0].1
    );
}

/// A program without alarms has an empty list.
#[test]
fn no_alarms() {
    let plc = Plc::main("t : TON;", "t();");
    assert_eq!(*plc.artifact.alarms, Alarms::default());
}

#[test]
fn the_help_for_a_value_names_the_right_enumeration() {
    let own = "TYPE State : (Off, Error); Other : (Info, Error); END_TYPE ";
    let help = |types: &str, variables: &str, statement: &str| {
        let text = format!("{types}PROGRAM P VAR {variables} END_VAR {statement} END_PROGRAM");
        let found = check(&text);
        assert_eq!(found[0].code, "E0301", "{text}: {found:?}");
        found[0].help.clone().unwrap_or_default()
    };
    // What the place needs, whatever stands first in the project.
    for (variables, statement, expected) in [
        ("s : State;", "s := Error;", "State"),
        ("s : Other;", "s := Error;", "Other"),
        ("s : AlarmClass;", "s := Error;", "AlarmClass"),
        ("s : Other := Error;", "", "Other"),
        ("s : Other;", "IF s = Error THEN END_IF;", "Other"),
        ("s : Other;", "CASE s OF Error: ; END_CASE;", "Other"),
        (
            "a : ALARM := (Text := 'x', Class := Error);",
            "a();",
            "AlarmClass",
        ),
        // Nobody knows: first those of the project.
        ("s : BOOL;", "s := Error;", "State"),
        ("s : BOOL;", "s := Warning;", "AlarmClass"),
    ] {
        let value = if statement.contains("Warning") {
            "Warning"
        } else {
            "Error"
        };
        let expected = format!("write {expected}#{value}");
        assert_eq!(help(own, variables, statement), expected, "{statement}");
    }
}

// R-9.10.6
#[test]
fn a_longer_delay_takes_the_alarm_away_until_it_is_over() {
    let mut plc = Plc::main(
        "a : ALARM := (Text := 'x'); long : BOOL;",
        "a(Signal := TRUE, Delay := SEL(long, T#10ms, T#30ms));",
    );
    let all = ["Main.a.Active", "Main.a.Waiting"];
    plc.scan();
    assert_eq!(plc.scan().show_all(&all), "TRUE TRUE");
    assert_eq!(plc.step("Main.long", yes(true), &all), "FALSE TRUE");
    assert_eq!(plc.scan().show_all(&all), "TRUE TRUE");
}

#[test]
fn a_file_that_hides_an_alarm_is_refused() {
    let plc = Plc::main("a : ALARM := (Text := 'x'); t : TON;", "a(); t();");
    let good = &plc.artifact;
    assert!(Artifact::decode(&good.encode()).is_ok());
    // Another name or kind for the type of a standard block, with or without the texts.
    let changed = |block: &str, new: &str, new_kind: Kind, keeps_texts: bool| {
        let mut changed = good.clone();
        let types = &mut Arc::make_mut(&mut changed.symbols).types;
        let is_it = |ty: &&mut TypeDef| ty.declared_name() == Some(block);
        let Some(TypeDef::Structure { name, kind, .. }) = types.iter_mut().find(is_it) else {
            panic!("no {block}");
        };
        (*name, *kind) = (new.to_string(), new_kind);
        if !keeps_texts {
            changed.alarms = Arc::default();
        }
        // The file with the retained variables may have such names, from before the block.
        let end = changed.program.data_end;
        assert_eq!(changed.symbols.check(end), Ok(()));
        Artifact::decode(&changed.encode()).is_ok()
    };
    for keeps_texts in [true, false] {
        assert!(!changed("ALARM", "alarm", Kind::Block, keeps_texts));
        assert!(!changed("ALARM", "ALARM", Kind::Structure, keeps_texts));
        assert!(!changed("ALARM", "Valve", Kind::Block, keeps_texts));
    }
    assert!(!changed("ALARM", "ALARM", Kind::Block, false));
    assert!(!changed("TON", "ton", Kind::Block, true));
    assert!(!changed("TON", "TON", Kind::Structure, true));
    assert!(changed("TON", "Mine", Kind::Block, true));
}
