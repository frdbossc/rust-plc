//! Chapter 7.

use plc_vm::Value;

use crate::run::*;

/// Adds its argument to the text `trace`, and gives TRUE as long as the text is short enough.
const TRACE: &str = "VAR_GLOBAL trace : STRING; END_VAR
FUNCTION Say : BOOL VAR_INPUT t : STRING; r : BOOL := TRUE; END_VAR trace := CONCAT(trace, t); Say := r; END_FUNCTION";

/// What `trace` holds after these statements.
fn trace(variables: &str, statements: &str) -> String {
    let mut plc = Plc::with(TRACE, variables, statements);
    plc.scan();
    plc.show("trace")
}

// R-7.1.2
#[test]
fn empty_statements() {
    let statements = "; ;; x := 1; ; IF x = 1 THEN END_IF IF x = 1 THEN ; ELSE END_IF
        FOR i := 1 TO 3 DO END_FOR WHILE x = 2 DO END_WHILE REPEAT UNTIL TRUE END_REPEAT
        CASE x OF 1: ELSE END_CASE x := x + 1;";
    let mut plc = Plc::main("x, i : INT;", statements);
    plc.scan();
    assert_eq!(plc.show_all(&["Main.x", "Main.i"]), "2 4");
}

// R-7.2.2
#[test]
fn whole_structures_are_copied() {
    let parts =
        "TYPE S : STRUCT a : INT; b : ARRAY[1..2] OF REAL; t : STRING[5]; END_STRUCT; END_TYPE";
    let mut plc = Plc::with(
        parts,
        "x : S := (a := 1, b := [1.5, 2.5], t := 'abc'); y : S; m, n : ARRAY[0..1] OF S; i : INT := 1;",
        "y := x; x.a := 2; m[i] := x; n := m; m[1].a := 3; y.b := n[1].b;",
    );
    plc.scan();
    let all = [
        "Main.y.a",
        "Main.y.b[2]",
        "Main.y.t",
        "Main.n[1].a",
        "Main.n[0].a",
        "Main.m[1].a",
    ];
    assert_eq!(plc.show_all(&all), "1 2.5 'abc' 2 0 3");
}

// R-7.3.1
#[test]
fn only_one_part_of_an_if_runs() {
    let statements =
        "IF Say('a', n = 1) THEN Say(t := '1'); ELSIF Say('b', n = 2) THEN Say(t := '2');
        ELSIF Say('c', n = 3) THEN Say(t := '3'); ELSE Say(t := '4'); END_IF";
    for (n, expected) in [(1, "'a1'"), (2, "'ab2'"), (3, "'abc3'"), (4, "'abc4'")] {
        assert_eq!(trace(&format!("n : INT := {n};"), statements), expected);
    }
}

// R-7.4.1, R-7.4.2, R-7.4.3
#[test]
fn a_case_runs_the_part_with_the_value() {
    let parts = "VAR_GLOBAL calls : INT; END_VAR VAR_GLOBAL CONSTANT TEN : INT := 10; END_VAR
        FUNCTION Get : INT VAR_INPUT n : INT; END_VAR calls := calls + 1; Get := n; END_FUNCTION";
    let mut plc = Plc::with(
        parts,
        "n, x : INT;",
        "x := -1; CASE Get(n) OF 1: x := 1; 2, 5..7: x := 2; TEN + 1: x := 3; -5..-3: x := 4; ELSE x := 0; END_CASE;",
    );
    for (n, x) in [
        (1, 1),
        (2, 2),
        (3, 0),
        (4, 0),
        (5, 2),
        (6, 2),
        (7, 2),
        (8, 0),
        (11, 3),
        (-5, 4),
        (-3, 4),
        (-2, 0),
    ] {
        assert_eq!(
            plc.step("Main.n", Value::Int(n), &["Main.x"]),
            x.to_string(),
            "{n}"
        );
    }
    assert_eq!(plc.show("calls"), "12");
    // Without ELSE nothing happens. The ends of a type with 64 bits.
    let mut plc = Plc::main(
        "n : ULINT; x : INT;",
        "x := -1; CASE n OF 0: x := 0; 9223372036854775807..9223372036854775808: x := 1; 18446744073709551615: x := 2; END_CASE;",
    );
    for (n, x) in [
        (0, 0),
        (1, -1),
        (i64::MAX as u64, 1),
        (1 << 63, 1),
        ((1 << 63) + 1, -1),
        (u64::MAX, 2),
    ] {
        assert_eq!(
            plc.step("Main.n", Value::Uint(n), &["Main.x"]),
            x.to_string(),
            "{n}"
        );
    }
    let mut plc = Plc::with(
        "TYPE Mode : (Off, Hand, Auto := 10); END_TYPE",
        "m : Mode := Mode#Auto; b : BYTE := 16#F0; x, y : INT;",
        "CASE m OF Mode#Off: x := 1; Mode.Auto: x := 2; END_CASE; CASE b OF 16#F0: y := 3; END_CASE;",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.x", "Main.y"]), "2 3");
}

// R-7.4.3
#[test]
fn labels_are_constant_expressions() {
    let parts = "TYPE Mode : (Off, Hand, Auto) := Hand; END_TYPE
        VAR_GLOBAL CONSTANT K : INT := 10; Bits : WORD := 16#00F0; Most : Mode; Usual : Mode := Mode#Auto; END_VAR
        FUNCTION F : INT VAR_INPUT a : INT; END_VAR END_FUNCTION";
    let variables = "i, x, y, z : INT; w : WORD; m : Mode;";
    let cases = "CASE i OF
            K MOD 4: x := 1;
            K * 2 + 1, -K..-(K - 2): x := 2;
            (K + 5) .. K + 6: x := 3;
            INT#7: x := 4;
        ELSE x := 0; END_CASE;
        CASE w OF
            Bits AND 16#003C: y := 1;
            Bits OR 16#000F, Bits XOR WORD#16#FFFF: y := 2;
            NOT Bits & 16#000F: y := 3;
        ELSE y := 0; END_CASE;
        CASE m OF Most: z := 1; Usual: z := 2; Mode#Off: z := 3; END_CASE;";
    let mut plc = Plc::with(parts, variables, cases);
    for (i, x) in [
        (2, 1),
        (21, 2),
        (-10, 2),
        (-8, 2),
        (-7, 0),
        (15, 3),
        (16, 3),
        (17, 0),
        (7, 4),
        (0, 0),
    ] {
        assert_eq!(
            plc.step("Main.i", Value::Int(i), &["Main.x"]),
            x.to_string(),
            "{i}"
        );
    }
    // The last label is 16#000F, because `NOT` binds first.
    for (w, y) in [(0x30, 1), (0xFF, 2), (0xFF0F, 2), (0x0F, 3), (0xF0, 0)] {
        assert_eq!(
            plc.step("Main.w", Value::Uint(w), &["Main.y"]),
            y.to_string(),
            "{w}"
        );
    }
    for (m, z) in [(0, 3), (1, 1), (2, 2)] {
        assert_eq!(
            plc.step("Main.m", Value::Enumeration(m), &["Main.z"]),
            z.to_string()
        );
    }
    let refused = |code: &str, label: &str| {
        let case = format!("CASE i OF {label}: x := 1; END_CASE;");
        let text = format!("{parts}\n{}", crate::support::main_with(variables, &case));
        let found = crate::support::errors(&text);
        assert_eq!(found, [(code, 8)], "{label}");
    };
    refused("E0401", "1.5");
    refused("E0401", "Bits");
    refused("E0401", "Mode#Off");
    refused("E0401", "K > 5");
    refused("E0404", "40000");
    refused("E0404", "1..40000");
    refused("E0404", "INT#32767 + INT#1");
    refused("E0403", "x");
    refused("E0403", "K + x");
    refused("E0403", "F(1)");
    refused("E0403", "K, F(a := 1)");
    refused("E0410", "K / 0");
}

// R-7.5.3
#[test]
fn the_parts_of_a_for_are_evaluated_once() {
    let mut plc = Plc::main(
        "i : INT := 5; n : INT;",
        "FOR i := 1 TO i DO n := n + 1; END_FOR;",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.n", "Main.i"]), "5 6");
    let mut plc = Plc::main(
        "i, n : INT; last : INT := 6; step : INT := 2;",
        "FOR i := 0 TO last BY step DO n := n + 1; last := 100; step := 1; END_FOR;",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.n", "Main.i"]), "4 8");
    let parts = "VAR_GLOBAL order : DINT; END_VAR
        FUNCTION Get : INT VAR_INPUT n, digit : INT; END_VAR order := order * 10 + digit; Get := n; END_FUNCTION";
    let statement = "FOR i := Get(0, 1) TO Get(4, 2) BY Get(2, 3) DO n := n + 1; END_FOR;";
    let mut plc = Plc::with(parts, "i, n : INT;", statement);
    plc.scan();
    assert_eq!(plc.show_all(&["order", "Main.n"]), "123 3");
}

// R-7.5.4, R-7.5.5
#[test]
fn the_passes_of_a_for() {
    for (ty, head, passes, after) in [
        ("INT", "FOR i := 1 TO 3", "'1,2,3,'", "4"),
        ("INT", "FOR i := 1 TO 10 BY 4", "'1,5,9,'", "13"),
        ("INT", "FOR i := 3 TO 1", "''", "3"),
        ("UINT", "FOR i := 2 TO 0 BY -1", "'2,1,0,'", "0"),
        ("INT", "FOR i := 5 TO 5", "'5,'", "6"),
        ("INT", "FOR i := 1 TO 3 BY -1", "''", "1"),
        ("SINT", "FOR i := 125 TO 127", "'125,126,127,'", "127"),
        ("SINT", "FOR i := 100 TO 127 BY 20", "'100,120,'", "120"),
        (
            "SINT",
            "FOR i := -127 TO -128 BY -1",
            "'-127,-128,'",
            "-128",
        ),
        (
            "ULINT",
            "FOR i := 18446744073709551614 TO 18446744073709551615",
            "'18446744073709551614,18446744073709551615,'",
            "18446744073709551615",
        ),
        ("INT", "FOR i := 0 TO 5 BY 9223372036854775807", "'0,'", "0"),
        ("INT", "FOR i := low TO high BY step", "'2,5,8,'", "11"),
    ] {
        let variables =
            format!("i : {ty}; s : STRING; low : INT := 2; high : INT := 8; step : INT := 3;");
        let variables = if ty == "INT" {
            variables
        } else {
            format!("i : {ty}; s : STRING;")
        };
        let body = format!("{head} DO s := CONCAT(s, {ty}_TO_STRING(i), ','); END_FOR;");
        let mut plc = Plc::main(&variables, &body);
        plc.scan();
        let found = plc.show_all(&["Main.s", "Main.i"]);
        assert_eq!(found, format!("{passes} {after}"), "{head}");
    }
    let mut plc = Plc::main(
        "u : USINT; n : INT;",
        "FOR u := 0 TO 255 DO n := n + 1; END_FOR;",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.n", "Main.u"]), "256 255");
}

// R-7.5.6
#[test]
fn a_calculated_step_of_zero() {
    for limit in ["3", "-3"] {
        let statements = format!("n := 1;\nFOR i := 0 TO {limit} BY step DO n := 2; END_FOR;");
        let mut plc = Plc::main("i : INT := 9; n, step : INT;", &statements);
        let message = "F0003: the step of a FOR is 0, at src/a.st:6 in Main";
        assert_eq!(plc.fault(), message);
        assert_eq!(plc.show_all(&["Main.n", "Main.i"]), "1 0");
    }
}

// R-7.6.1
#[test]
fn a_while_tests_first() {
    let statements = "WHILE i < 3 DO i := i + 1; END_WHILE; WHILE FALSE DO i := 100; END_WHILE;";
    let mut plc = Plc::main("i : INT;", statements);
    plc.scan();
    assert_eq!(plc.show("Main.i"), "3");
}

// R-7.6.2
#[test]
fn a_repeat_tests_last() {
    let statements =
        "REPEAT i := i + 1; UNTIL i >= 3 END_REPEAT; REPEAT i := i + 10; UNTIL TRUE; END_REPEAT;";
    let mut plc = Plc::main("i : INT;", statements);
    plc.scan();
    assert_eq!(plc.show("Main.i"), "13");
}

// R-7.6.3, R-11.2.4
#[test]
fn a_loop_without_an_end() {
    for statement in [
        "WHILE TRUE DO x := x + 1; END_WHILE;",
        "REPEAT x := x + 1; UNTIL FALSE END_REPEAT;",
        "FOR i := 0 TO 1000000 DO x := x + 1; END_FOR;",
        "WHILE TRUE DO END_WHILE;",
    ] {
        let mut plc = Plc::main("i, x : DINT;", statement);
        let message = "F0004: the program took too many steps in one scan, at src/a.st:5 in Main";
        assert_eq!(plc.fault(), message, "{statement}");
        // The next scan has all its steps again.
        assert_eq!(plc.fault(), message, "{statement}");
    }
}

// R-7.7.1
#[test]
fn exit_leaves_the_innermost_loop() {
    let statements = "FOR i := 1 TO 9 DO
            FOR j := 1 TO 9 DO IF j = 3 THEN EXIT; END_IF; n := n + 1; END_FOR;
            IF i = 4 THEN EXIT; END_IF;
        END_FOR;
        WHILE TRUE DO n := n + 100; EXIT; END_WHILE;
        REPEAT n := n + 1000; EXIT; UNTIL FALSE END_REPEAT;";
    let mut plc = Plc::main("i, j, n : INT;", statements);
    plc.scan();
    assert_eq!(plc.show_all(&["Main.i", "Main.j", "Main.n"]), "4 3 1108");
}

// R-7.7.2
#[test]
fn continue_goes_on_with_the_next_pass() {
    let statements = "FOR i := 1 TO 5 DO IF i MOD 2 = 0 THEN CONTINUE; END_IF; a := a + i; END_FOR;
        WHILE w < 5 DO w := w + 1; IF w = 3 THEN CONTINUE; END_IF; b := b + w; END_WHILE;
        REPEAT r := r + 1; IF r >= 3 THEN CONTINUE; END_IF; c := c + r; UNTIL r >= 5 END_REPEAT;";
    let mut plc = Plc::main("i, w, r, a, b, c : INT;", statements);
    plc.scan();
    let all = ["Main.i", "Main.a", "Main.w", "Main.b", "Main.r", "Main.c"];
    assert_eq!(plc.show_all(&all), "6 9 5 12 5 3");
}

// R-7.7.4
#[test]
fn return_ends_the_pou() {
    let parts = "FUNCTION Sign : INT VAR_INPUT n : INT; END_VAR
            IF n < 0 THEN Sign := -1; RETURN; END_IF; Sign := 1; IF n > 0 THEN RETURN; END_IF; Sign := 0;
        END_FUNCTION
        FUNCTION_BLOCK B VAR_OUTPUT n : INT; END_VAR n := n + 1; RETURN; n := 100; END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "a, b, c, d, n : INT; i : B;",
        "a := Sign(-5); b := Sign(5); c := Sign(0); i(); n := n + 1;
        FOR d := 1 TO 3 DO IF n = 1 AND d = 2 THEN RETURN; END_IF; END_FOR; n := 10;",
    );
    plc.scan();
    let all = ["Main.a", "Main.b", "Main.c", "Main.i.n", "Main.n", "Main.d"];
    assert_eq!(plc.show_all(&all), "-1 1 0 1 1 2");
    plc.scan();
    assert_eq!(plc.show("Main.n"), "10");
}
