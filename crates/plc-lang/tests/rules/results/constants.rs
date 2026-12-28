//! Constants and types that need each other (chapters 3.2 and 4.3), and the names and orders in
//! which they can stand (chapters 2.1 and 3.1).

use crate::run::*;
use crate::support::*;

/// All orders of the numbers below `n`.
fn orders(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut all = Vec::new();
    for shorter in orders(n - 1) {
        for at in 0..n {
            let mut order = shorter.clone();
            order.insert(at, n - 1);
            all.push(order);
        }
    }
    all
}

/// The parts one after the other, in this order.
fn joined(parts: &[&str], order: &[usize]) -> String {
    let parts: Vec<_> = order.iter().map(|i| parts[*i]).collect();
    parts.join("\n")
}

// R-3.2.1
#[test]
fn a_constant_has_the_start_value_of_its_type() {
    let types = "TYPE State : (Running, Stop, Fault) := Stop; Again : State; Thrice : Again; Late : State := State#Fault; END_TYPE
        TYPE Speed : REAL := 1.5; Name : STRING[5] := 'abc'; Row : ARRAY[1..2] OF INT := [3, 4]; END_TYPE";
    let constants = "VAR_GLOBAL CONSTANT a : State; b : Again; c : Thrice; d : Late; e : Speed; f : Name; g : Row; h : State := State#Running; k : State := a; END_VAR";
    for parts in [[types, constants], [constants, types]] {
        let parts = parts.join("\n");
        gives_after(
            &parts,
            "s : State := State#Stop; i : INT := 2;",
            "",
            &[
                ("a", "#1"),
                ("b", "#1"),
                ("c", "#1"),
                ("d", "#2"),
                ("e", "1.5"),
                ("f", "'abc'"),
                ("g[i]", "4"),
                ("h", "#0"),
                ("k", "#1"),
                ("s = a", "TRUE"),
                ("s <> d", "TRUE"),
                ("State_TO_INT(c)", "1"),
            ],
        );
        let mut plc = Plc::with(
            &parts,
            "s, t : State; x, y : INT; u : State := c;",
            "s := b; IF s = a THEN %QX0.0 := TRUE; END_IF;
            CASE s OF h: x := 1; k: x := 2; ELSE x := 3; END_CASE; t := d;",
        );
        plc.scan();
        let all = ["Main.s", "Main.t", "Main.u", "Main.x"];
        assert_eq!(plc.show_all(&all), "#1 #2 #1 2");
        assert_eq!(plc.io.outputs[0], 1);
    }
}

// R-3.2.2
#[test]
fn every_place_for_a_constant_expression() {
    let parts = [
        "VAR_GLOBAL CONSTANT N : INT := 3; W : WORD := 16#0008; Text : STRING := 'ab'; END_VAR",
        "VAR_GLOBAL CONSTANT M : INT := N * 2 - 1; Bit : BOOL := W.3 AND NOT W.0; END_VAR",
        "TYPE A : ARRAY[N..M, N..N + 1] OF INT := [(M - N + 1) * 2(N)]; END_TYPE",
        "TYPE E : (X := N, Y := N + 1, Z); S : STRUCT t, u : STRING[N]; v : ARRAY[1..N] OF STRING[M]; END_STRUCT; END_TYPE",
    ];
    // `n(v)` takes a number or a name, so not this one.
    let parts = [
        parts[0],
        parts[1],
        &parts[2].replace("(M - N + 1) * 2(N)", "6(N)"),
        parts[3],
    ];
    for order in orders(4) {
        let mut plc = Plc::with(
            &joined(&parts, &order),
            "a : A; e : E := E#Z; s : S; b : BOOL := Bit; c : INT := -N; i : INT := 5; d : INT; t : STRING := Text; z : TIME := T#1s * N;",
            "s.t := 'abcdef'; s.v[3] := 'abcdef'; a[i, 4] := 9;
            CASE i OF N, M - 1: d := 1; M: d := 2; END_CASE;",
        );
        plc.scan();
        let all = [
            "Main.a[3,3]",
            "Main.a[5,4]",
            "Main.e",
            "Main.s.t",
            "Main.s.v[3]",
            "Main.b",
        ];
        assert_eq!(plc.show_all(&all), "3 9 #5 'abc' 'abcde' TRUE", "{order:?}");
        let all = ["Main.c", "Main.d", "Main.t", "Main.z"];
        assert_eq!(plc.show_all(&all), "-3 2 'ab' 3000000000ns");
    }
}

// R-3.2.4
#[test]
fn constants_and_types_in_any_order() {
    // The same constant several times, in types of every kind of variable.
    let parts = [
        "VAR_GLOBAL CONSTANT N : Count := 3; END_VAR",
        "VAR_GLOBAL CONSTANT Row : A := [N(7)]; Name : STRING[N] := 'abcdef'; END_VAR",
        "TYPE Count : INT := 1; END_TYPE",
        "TYPE A : ARRAY[1..N] OF Count; B : ARRAY[1..N, 1..N] OF Count; END_TYPE",
        "FUNCTION F : INT VAR_INPUT x : ARRAY[1..N] OF Count; END_VAR VAR y : ARRAY[1..N] OF INT; END_VAR VAR_TEMP z : STRING[N]; END_VAR
            y[2] := x[2]; z := 'xyzw'; F := y[2] * 10 + LEN(z); END_FUNCTION",
    ];
    for order in orders(5) {
        let mut plc = Plc::with(
            &joined(&parts, &order),
            "a : A; b : B; x, y : INT; s : STRING; i : INT := 2;",
            "a := Row; b[i, i] := a[i]; x := F(a); y := N; s := Name;",
        );
        plc.scan();
        let all = ["Main.b[2,2]", "Main.b[1,1]", "Main.x", "Main.y", "Main.s"];
        assert_eq!(plc.show_all(&all), "7 1 73 3 'abc'", "{order:?}");
    }
}

// R-3.2.4
#[test]
fn a_circle_is_found_in_any_order() {
    for parts in [
        &["a : INT := b;", "b : INT := c;", "c : INT := a;"][..],
        &["a : STRING[a] := 'x';"],
        &["a : ARRAY[1..a] OF INT := [1];"],
        &["a : STRING[b] := 'x';", "b : STRING[a] := 'x';"],
        &[
            "a : ARRAY[0..b] OF INT := [1];",
            "b : INT := c;",
            "c : ARRAY[0..a] OF INT := [1];",
        ],
    ] {
        for order in orders(parts.len()) {
            let constants = joined(parts, &order);
            for text in [
                format!("VAR_GLOBAL CONSTANT\n{constants}\nEND_VAR PROGRAM P END_PROGRAM"),
                format!("PROGRAM P VAR CONSTANT\n{constants}\nEND_VAR END_PROGRAM"),
            ] {
                let codes: Vec<_> = errors(&text).into_iter().map(|(code, _)| code).collect();
                assert_eq!(codes, ["E0308"], "{text}");
            }
        }
    }
    for parts in [
        [
            "TYPE A : ARRAY[1..C] OF INT; END_TYPE",
            "VAR_GLOBAL CONSTANT C : A := [1]; END_VAR",
        ],
        [
            "TYPE E : (A := C); END_TYPE",
            "VAR_GLOBAL CONSTANT C : E := E#A; END_VAR",
        ],
        [
            "TYPE D : INT := C; END_TYPE",
            "VAR_GLOBAL CONSTANT C : D; END_VAR",
        ],
        [
            "TYPE A : STRUCT b : B; END_STRUCT; END_TYPE",
            "TYPE B : ARRAY[1..2] OF A; END_TYPE",
        ],
    ] {
        for order in orders(2) {
            // Every kind of variable with it stays silent.
            let text = format!(
                "{}\nPROGRAM P VAR_TEMP x : INT; END_VAR x := 1; END_PROGRAM",
                joined(&parts, &order)
            );
            let codes: Vec<_> = errors(&text).into_iter().map(|(code, _)| code).collect();
            assert_eq!(codes, ["E0308"], "{text}");
        }
    }
    // This is none: a constant with its own value doesn't need that of its type.
    accepted(
        "TYPE D : INT := C; END_TYPE VAR_GLOBAL CONSTANT C : D := 5; END_VAR PROGRAM P END_PROGRAM",
    );
}

/// A mistake in a constant is found where it is, whoever needs it first, and only once.
#[test]
fn a_wrong_constant_has_its_error_in_any_order() {
    for (constants, code) in [
        (
            &["C : STRING[N] := 'x';", "N : INT := INT#32767 + INT#1;"][..],
            "E0404",
        ),
        (&["C : STRING[Nope] := 'x';", "N : INT := 1;"], "E0301"),
        (
            &["C : ARRAY[1..N] OF INT := [1];", "N : INT := g;"],
            "E0403",
        ),
        (&["C : STRING[N] := 'x';", "N : INT;"], "E0403"),
        (&["C : STRING[N] := 'x';", "N : INT := 'a';"], "E0401"),
        (&["C : STRING[N] := 'x';", "N : INT := 300;"], "E0405"),
        (
            &["C : ARRAY[1..N] OF INT := [1];", "N : INT := 0;"],
            "E0405",
        ),
        (&["C : INT := N / 0;", "N : INT := 1;"], "E0410"),
        (&["C : Nope := 1;", "N : INT := C;"], "E0305"),
    ] {
        for order in orders(2) {
            let constants = joined(constants, &order);
            let use_them = "VAR_TEMP t : ARRAY[1..N] OF INT; s : STRING[N]; END_VAR VAR y : INT; END_VAR y := N; t[1] := y; IF C = C THEN y := 2; END_IF;";
            let global = format!(
                "VAR_GLOBAL CONSTANT\n{constants}\nEND_VAR VAR_GLOBAL g : INT; END_VAR PROGRAM P {} END_PROGRAM",
                if code == "E0405" { "" } else { use_them }
            );
            let codes: Vec<_> = errors(&global).into_iter().map(|(code, _)| code).collect();
            // `C` can't be compared when it is an array, and then there is a second mistake.
            let first = codes.iter().filter(|found| **found == code).count();
            assert_eq!(first, 1, "{global}\n{codes:?}");
        }
    }
}

// R-12.1.2
#[test]
fn a_long_row_of_types_and_constants() {
    // Each constant needs a type and each type a constant, so a pair is two levels.
    let row = |pairs: usize| {
        let mut parts = vec!["VAR_GLOBAL CONSTANT c0 : INT := 1; END_VAR".to_string()];
        for i in 1..=pairs {
            parts.push(format!("TYPE T{i} : (V{i} := c{}); END_TYPE", i - 1));
            parts.push(format!(
                "VAR_GLOBAL CONSTANT c{i} : INT := 1 + n{i}; END_VAR"
            ));
            parts.push(format!(
                "VAR_GLOBAL CONSTANT n{i} : INT := c{}; END_VAR",
                i - 1
            ));
        }
        parts
    };
    for reverse in [false, true] {
        for (pairs, is_right) in [(15, true), (16, false), (200, false)] {
            let mut parts = row(pairs);
            if reverse {
                parts.reverse();
            }
            let text = format!("{}\n{}", parts.join("\n"), "PROGRAM P END_PROGRAM");
            let found = errors(&text);
            assert_eq!(found.is_empty(), is_right, "{pairs}: {found:?}");
            assert!(found.iter().all(|(code, _)| *code == "E0203"), "{found:?}");
        }
    }
    // Lengths of strings that need each other never end well, but they end.
    for count in [10, 40, 5_000] {
        let constants: String = (0..count)
            .map(|i| format!("c{i} : STRING[c{}] := 'x';\n", i + 1))
            .collect();
        let text = format!(
            "VAR_GLOBAL CONSTANT\n{constants}c{count} : INT := 5;\nEND_VAR PROGRAM P END_PROGRAM"
        );
        let found = errors(&text);
        assert!(!found.is_empty(), "{count}");
        assert!(
            found
                .iter()
                .all(|(code, _)| ["E0203", "E0401"].contains(code)),
            "{found:?}"
        );
    }
}

// R-12.1.1, R-12.1.2
#[test]
fn the_deepest_row_of_constants() {
    // Each constant needs the next one from inside as many brackets as there can be. This runs
    // on a thread with the usual 2 MiB.
    let deep = |inner: &str| format!("{}{inner}{}", "(".repeat(60), ")".repeat(60));
    let codes = |text: &str| -> Vec<_> { errors(text).into_iter().map(|(code, _)| code).collect() };
    for (form, count) in [
        ("c{i} : INT := {next};", 32),
        ("c{i} : INT := 0 + {next};", 32),
        // Two constants in each step.
        ("c{i} : INT := (((a{i}))); a{i} : INT := {next};", 16),
    ] {
        for (count, expected) in [(count, &[][..]), (count + 1, &["E0203"])] {
            let mut text = "VAR_GLOBAL CONSTANT ".to_string();
            for i in 1..count {
                let next = deep(&format!("c{}", i + 1));
                text += &form.replace("{next}", &next).replace("{i}", &i.to_string());
            }
            text += &format!("c{count} : INT := 1; END_VAR PROGRAM P END_PROGRAM");
            assert_eq!(codes(&text), expected, "{form} {count}");
        }
    }
    // Through the types, bounds and values of arrays and structures.
    for count in [10, 200] {
        let mut text = String::new();
        for i in 1..count {
            let next = deep(&format!("c{}", i + 1));
            text += &format!(
                "TYPE T{i} : (V{i} := {next}); U{i} : STRUCT m : ARRAY[0..{next}] OF T{i}; END_STRUCT; END_TYPE
                VAR_GLOBAL CONSTANT k{i} : U{i} := (m := [c{0}(T{i}#V{i})]); c{i} : INT := {next}; END_VAR ",
                i + 1
            );
        }
        text += &format!("VAR_GLOBAL CONSTANT c{count} : INT := 1; END_VAR PROGRAM P END_PROGRAM");
        let found = codes(&text);
        assert!(found.iter().all(|code| *code == "E0203"), "{found:?}");
        assert_eq!(found.is_empty(), count == 10);
    }
}

// R-2.1.2
#[test]
fn all_orders_of_all_kinds_of_parts() {
    let parts = [
        "PROGRAM Main VAR p : ARRAY[Low..High] OF Pump; x, y : INT; END_VAR p[High](speed := Twice(Start), mode := Mode#Fast); x := p[High].now; y := total; END_PROGRAM",
        "FUNCTION_BLOCK Pump VAR_INPUT speed : Speed; mode : Mode; END_VAR VAR_OUTPUT now : Speed; END_VAR IF mode = Fastest THEN now := Twice(speed); END_IF; total := total + 1; END_FUNCTION_BLOCK",
        "FUNCTION Twice : INT VAR_INPUT n : INT; END_VAR Twice := 2 * n; END_FUNCTION",
        "TYPE Speed : INT := Start; Mode : (Slow, Fast := High) := Fast; END_TYPE",
        "VAR_GLOBAL CONSTANT Start : INT := Low * 5; Low : INT := High - 1; High : INT := 2; Fastest : Mode; END_VAR VAR_GLOBAL total : INT; END_VAR",
    ];
    let all = orders(parts.len());
    assert_eq!(all.len(), 120);
    for (n, order) in all.iter().enumerate() {
        // In one, two or three files, also with the last part first.
        let texts: Vec<Vec<&str>> = (0..1 + n % 3)
            .map(|file| {
                order
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| at % (1 + n % 3) == file)
                    .map(|(_, i)| parts[*i])
                    .collect()
            })
            .collect();
        let names = ["src/z.st", "src/sub/a.st", "src/b.st"];
        let files: Vec<_> = texts
            .iter()
            .zip(names)
            .map(|(text, name)| source(name, &text.join("\n")))
            .collect();
        let mut plc = Plc::of(&files);
        plc.scan();
        assert_eq!(plc.show_all(&["Main.x", "Main.y"]), "20 1", "{order:?}");
    }
}

// R-2.1.3
#[test]
fn a_semicolon_behind_a_part() {
    let parts = [
        "TYPE A : INT; END_TYPE",
        "VAR_GLOBAL x : A := 1; END_VAR",
        "FUNCTION F VAR_INPUT a : INT; END_VAR END_FUNCTION",
        "FUNCTION_BLOCK B VAR a : INT; END_VAR END_FUNCTION_BLOCK",
        "PROGRAM P VAR a : INT; END_VAR END_PROGRAM",
    ];
    accepted(&parts.map(|part| format!("{part};")).join("\n"));
    accepted(&parts.join("\n").replace("END_VAR", "END_VAR;"));
    for (i, part) in parts.iter().enumerate() {
        let mut twice = parts.map(str::to_string);
        twice[i] = format!("{part};;");
        assert_eq!(
            errors(&twice.join("\n")),
            [("E0201", i as u32 + 1)],
            "{part}"
        );
    }
    assert_eq!(errors(&format!(";{}", parts.join("\n"))), [("E0201", 1)]);
    // Behind the sections the statements start.
    accepted("PROGRAM P VAR a : INT; END_VAR;; a := 1; END_PROGRAM");
    let text = "PROGRAM P VAR a : INT; END_VAR;; VAR b : INT; END_VAR END_PROGRAM";
    assert_eq!(errors(text).len(), 1);
}

// R-2.5.1
#[test]
fn the_values_of_the_example() {
    let types = "TYPE END_TYPE TYPE END_TYPE; TYPE
        Speed : REAL := 1.5;
        Mode  : (Off, Hand, Auto := 10, Test);
        Drive : STRUCT
            Run   : BOOL;
            Actual : Speed;
        END_STRUCT
        Row : ARRAY[1..3] OF INT := [10, 20, 30];
    END_TYPE";
    let variables = "s : Speed; d : Drive; r : Row; o : Mode; i : INT := 2;";
    gives_after(
        types,
        variables,
        "",
        &[
            ("s", "1.5"),
            ("d.Run", "FALSE"),
            ("d.Actual", "1.5"),
            ("r[i]", "20"),
            ("o", "#0"),
            ("Mode_TO_INT(Mode#Hand)", "1"),
            ("Mode_TO_INT(Mode#Auto)", "10"),
            ("Mode_TO_INT(Mode#Test)", "11"),
        ],
    );
}

// R-3.1.8
#[test]
fn a_local_variable_with_the_name_of_a_type_or_pou() {
    let parts = "TYPE Speed : INT := 4; END_TYPE TYPE Mode : (A, B); END_TYPE
        FUNCTION Up : INT VAR_INPUT a : INT; END_VAR Up := a + 1; END_FUNCTION
        FUNCTION_BLOCK Pump VAR_OUTPUT n : INT; END_VAR n := n + 1; END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "Speed : Speed; Up : INT := 7; Mode : Mode; other : Speed := 9; Pump : Pump; more : Pump; x, y : INT;",
        "x := Speed + other; Speed := x; Up := Up(Up) + Up; Mode := Mode#B; Pump(); Pump(); more(); y := Pump.n * 10 + more.n;",
    );
    plc.scan();
    let all = ["Main.x", "Main.Speed", "Main.Up", "Main.Mode", "Main.y"];
    assert_eq!(plc.show_all(&all), "13 13 15 #1 21");
}

// R-3.7.4
#[test]
fn the_same_address_with_several_names() {
    let mut plc = Plc::with(
        "VAR_GLOBAL all AT %QD0 : DWORD; END_VAR",
        "w AT %QW0 : WORD; i AT %QW0 : INT; low AT %QB0 : BYTE; high AT %QB1 : USINT; b AT %QX0.3 : BOOL; c AT %QX0.3 : BOOL; odd AT %QW1 : WORD;
        in1 AT %IW2 : INT; in2 AT %IB3 : BYTE; in3 AT %IX3.7 : BOOL; x : DWORD; y : BOOL; z : INT;",
        "w := 16#1234; x := all; y := b; c := TRUE; high := 255; z := i; odd := 16#0102; b := FALSE;",
    );
    plc.io.inputs[2..4].copy_from_slice(&[0x01, 0x80]);
    plc.scan();
    // Bit 3 of 16#34 is off; with it, and 255 on top, it is 16#FF3C.
    let all = ["Main.x", "Main.y", "Main.z"];
    assert_eq!(
        plc.show_all(&all),
        format!("{} FALSE {}", 0x1234, 0xFF3C_u16 as i16)
    );
    assert_eq!(plc.io.outputs[..4], [0x34, 0x02, 0x01, 0]);
    let all = ["all", "Main.low", "Main.high", "Main.b", "Main.c"];
    assert_eq!(
        plc.show_all(&all),
        format!("{} 52 2 FALSE FALSE", 0x01_0234)
    );
    let all = ["Main.in1", "Main.in2", "Main.in3"];
    assert_eq!(
        plc.show_all(&all),
        format!("{} 128 TRUE", 0x8001_u16 as i16)
    );
}

// R-4.3.3
#[test]
fn an_enumeration_with_the_name_of_a_time() {
    let parts = "TYPE T : (Auto, Hand); Time_ : (Auto, Hand); END_TYPE";
    let mut plc = Plc::with(
        parts,
        "a : T; b : TIME; c : Time_;",
        "a := T.Hand; b := T#5s; c := Time_#Hand;",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.a", "Main.b", "Main.c"]),
        "#1 5000000000ns #1"
    );
    let text = format!("{parts}\nPROGRAM P VAR a : T; END_VAR\na := T#Hand;\nEND_PROGRAM");
    let found = check(&text);
    assert_eq!(short(&found), [("E0106", 3)]);
    assert!(
        found[0].message.ends_with("write T.Hand"),
        "{}",
        found[0].message
    );
}
