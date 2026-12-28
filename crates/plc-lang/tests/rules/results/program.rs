//! Chapters 1 and 2.

use crate::run::*;
use crate::support::source;

// R-1.3.2
#[test]
fn upper_and_lower_case_are_the_same() {
    let mut plc = Plc::new(
        "program Main var Count : dint := int#5; T1 : ton; end_var
        COUNT := count + 16#fF; t1(in := True, pt := t#1S); %qb0 := %ib0; end_program",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.Count", "main.COUNT", "MAIN.t1.PT"]),
        "260 260 1000000000ns"
    );
}

// R-2.1.2
#[test]
fn the_order_of_files_and_parts() {
    let program = "PROGRAM Main VAR p : Pump; x : INT; END_VAR p(speed := Twice(Start)); x := p.now; END_PROGRAM";
    let block = "FUNCTION_BLOCK Pump VAR_INPUT speed : Speed; END_VAR VAR_OUTPUT now : Speed; END_VAR now := Twice(speed) + offset; END_FUNCTION_BLOCK";
    let function = "FUNCTION Twice : INT VAR_INPUT n : INT; END_VAR Twice := 2 * n; END_FUNCTION TYPE Speed : INT; END_TYPE";
    let globals = "VAR_GLOBAL CONSTANT Start : INT := Half * 2; Half : INT := 5; END_VAR VAR_GLOBAL offset : INT := 1; END_VAR";
    for order in [[0, 1, 2, 3], [3, 2, 1, 0], [1, 3, 0, 2]] {
        let texts = [program, block, function, globals];
        let names = ["src/a.st", "src/b/c.st", "src/d.st", "src/e.st"];
        let files: Vec<_> = order
            .iter()
            .zip(names)
            .map(|(i, name)| source(name, texts[*i]))
            .collect();
        let mut reversed = files.clone();
        reversed.reverse();
        for files in [files, reversed] {
            let mut plc = Plc::of(&files);
            plc.scan();
            assert_eq!(plc.show("Main.x"), "41", "{order:?}");
        }
        // All in one file.
        let mut plc = Plc::new(&order.map(|i| texts[i]).join("\n"));
        plc.scan();
        assert_eq!(plc.show("Main.x"), "41", "{order:?}");
    }
}

// R-2.3.2
#[test]
fn the_program_runs_once_for_each_scan() {
    let mut plc = Plc::main(
        "n, m : INT;",
        "n := n + 1; IF n = 2 THEN RETURN; END_IF; m := m + 1;",
    );
    plc.scan().scan().scan();
    assert_eq!(plc.show_all(&["Main.n", "Main.m"]), "3 2");
}

// R-2.4.1, R-2.4.6
#[test]
fn a_block_keeps_its_values() {
    let parts = "VAR_GLOBAL all : INT; END_VAR
        FUNCTION_BLOCK Counter VAR n : INT; END_VAR VAR_OUTPUT q : INT; END_VAR n := n + 1; q := n; all := all + 1; END_FUNCTION_BLOCK
        FUNCTION Clear : INT Clear := all; all := 100; END_FUNCTION";
    let mut plc = Plc::with(
        parts,
        "a, b : Counter; x : INT;",
        "a(); a(); b(); x := Clear();",
    );
    plc.scan().scan();
    let all = ["Main.a.q", "Main.b.q", "all", "Main.x"];
    assert_eq!(plc.show_all(&all), "4 2 100 103");
}

// R-2.4.2, R-2.4.5, R-3.4.1
#[test]
fn a_function_starts_fresh() {
    let parts = "TYPE Mode : (Off, On); S : STRUCT a : INT := 3; b : BOOL; END_STRUCT; END_TYPE
        TYPE Start5 : INT := 5; END_TYPE
        FUNCTION F : INT VAR_INPUT x : INT; END_VAR VAR_OUTPUT o : INT := 2; END_VAR VAR v : INT := 1; s : S; END_VAR VAR_TEMP t : INT := 7; m : ARRAY[1..3] OF INT; END_VAR
            F := F + x + o + v + t + s.a + m[2]; o := 50; v := 50; t := 50; s.a := 50; m[2] := 50; F := F + 0; END_FUNCTION
        FUNCTION G : Start5 G := G + 1; END_FUNCTION
        FUNCTION H : S H.b := NOT H.b; END_FUNCTION
        FUNCTION_BLOCK B VAR_OUTPUT q : INT; END_VAR VAR_TEMP t : INT := 4; z : INT; END_VAR q := q + t + z; t := 100; z := 100; END_FUNCTION_BLOCK
        PROGRAM Main
        VAR a, b, c, d : INT; h : S; i : B; n : INT; END_VAR
        VAR_TEMP u : INT := 1; w : S; END_VAR
            a := F(1); b := F(1); c := G(); d := G(); h := H(); h := H(); i(); i();
            n := n + u + w.a; u := 100; w.a := 100;
        END_PROGRAM";
    let mut plc = Plc::new(parts);
    plc.scan();
    let functions = [
        "Main.a", "Main.b", "Main.c", "Main.d", "Main.h.a", "Main.h.b",
    ];
    assert_eq!(plc.show_all(&functions), "14 14 6 6 3 TRUE");
    assert_eq!(plc.show_all(&["Main.i.q", "Main.n"]), "8 4");
    plc.scan();
    assert_eq!(plc.show_all(&functions), "14 14 6 6 3 TRUE");
    assert_eq!(plc.show_all(&["Main.i.q", "Main.n"]), "16 8");
}

// R-2.4.8
#[test]
fn a_pou_without_statements() {
    let parts =
        "FUNCTION F END_FUNCTION FUNCTION G : INT END_FUNCTION FUNCTION_BLOCK B END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "b : B; m : ARRAY[1..3] OF B; x : INT := 5;",
        "F(); x := G(); b(); m[2]();",
    );
    plc.scan();
    assert_eq!(plc.show("Main.x"), "0");
    Plc::new("PROGRAM Main END_PROGRAM").scan();
}
