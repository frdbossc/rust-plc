//! Chapter 6.

use crate::run::*;

/// Counts its calls in `calls` and gives back what it gets.
const POUS: &str = "VAR_GLOBAL calls : INT; g : INT := 1; i : INT := 1; END_VAR
FUNCTION Up : INT g := g + 1; Up := g; END_FUNCTION
FUNCTION Yes : BOOL calls := calls + 1; Yes := TRUE; END_FUNCTION
FUNCTION Set2 : INT i := 2; Set2 := 7; END_FUNCTION
FUNCTION Digit : INT VAR_INPUT d : INT; END_VAR g := g * 10 + d; Digit := d; END_FUNCTION
FUNCTION Three : INT VAR_INPUT a, b, c : INT; END_VAR Three := a * 100 + b * 10 + c; END_FUNCTION";

// R-6.3.3
#[test]
fn the_target_has_no_influence() {
    let variables = "a, b : INT := 200; d : DINT;";
    gives_after(
        "",
        variables,
        "d := a * b;",
        &[("d", "-25536"), ("INT_TO_DINT(a) * b", "40000")],
    );
}

// R-6.4.2
#[test]
fn integers_wrap_around() {
    gives(
        "i : INT := 32767; u : USINT; si : SINT := -128; d : DINT := -2147483648; ul : ULINT; l : LINT := 9223372036854775807;",
        &[
            ("i + 1", "-32768"),
            ("u - 1", "255"),
            ("si - 1", "127"),
            ("d - 1", "2147483647"),
            ("ul - 1", "18446744073709551615"),
            ("l * 2", "-2"),
            ("i * i", "1"),
        ],
    );
}

// R-6.4.3, R-6.4.4
#[test]
fn dividing_integers() {
    let variables = "a : INT := -7; b : INT := 7; two : INT := 2; three : INT := 3; ul : ULINT := 18446744073709551615;";
    gives(
        variables,
        &[
            ("a / two", "-3"),
            ("b / two", "3"),
            ("a MOD three", "-1"),
            ("b MOD -3", "1"),
            ("b MOD three", "1"),
            ("ul / 2", "9223372036854775807"),
            ("ul MOD 10", "5"),
            ("(a / three) * three + (a MOD three)", "-7"),
            ("-7 / 2", "-3"),
            ("-7 MOD 3", "-1"),
            ("7 MOD -3", "1"),
        ],
    );
}

// R-6.4.5
#[test]
fn the_lowest_value_by_minus_one() {
    gives(
        "i : INT := -32768; l : LINT := -9223372036854775808; m : INT := -1;",
        &[
            ("i / m", "-32768"),
            ("i MOD m", "0"),
            ("l / m", "-9223372036854775808"),
            ("l MOD m", "0"),
            ("i / -1", "-32768"),
        ],
    );
}

// R-6.4.6
#[test]
fn dividing_an_integer_by_zero() {
    for (ty, op) in [
        ("INT", "/"),
        ("INT", "MOD"),
        ("ULINT", "/"),
        ("LINT", "MOD"),
    ] {
        let variables = format!("a : {ty} := 1; z : {ty}; x : {ty} := 5;");
        let mut plc = Plc::main(&variables, &format!("x := 6;\nx := a {op} z;\nx := 7;"));
        let message = "F0002: division by zero, at src/a.st:6 in Main";
        assert_eq!(plc.fault(), message, "{ty} {op}");
        assert_eq!(plc.show("Main.x"), "6");
    }
}

// R-6.4.10
#[test]
fn only_constants_as_divisor_index_or_step() {
    let variables = "x : INT := 5; a : ARRAY[-32768..-32767] OF INT; b : ARRAY[0..3] OF INT; t : TIME; i : INT;";
    // 32767 + 1 is -32768 in the running program, and -32768 - 32767 is 1.
    let zero = "(INT#32767 + INT#1 + INT#-32768)";
    for (code, statement) in [
        ("E0410", format!("x := x / {zero};")),
        ("E0410", format!("x := x MOD {zero};")),
        ("E0410", format!("t := t / {zero};")),
        ("E0408", format!("FOR i := 1 TO 2 BY {zero} DO END_FOR;")),
        ("E0404", "x := b[INT#32767 + INT#1];".to_string()),
        ("E0404", "x := a[INT#32767];".to_string()),
    ] {
        let text = crate::support::main_with(variables, &statement);
        assert_eq!(crate::support::errors(&text), [(code, 5)], "{statement}");
    }
    let mut plc = Plc::main(
        variables,
        "a[INT#32767 + INT#1] := 7; x := 6 / (INT#32767 + INT#1 + INT#-32767); i := x;",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.a[-32768]", "Main.i"]), "7 6");
}

// R-6.4.7
#[test]
fn reals_never_stop() {
    gives(
        "a : REAL := 1.0; z : REAL; b : LREAL := 0.1; big : REAL := 3.0E38; c : REAL := 0.1;",
        &[
            ("a / z", "inf"),
            ("-a / z", "-inf"),
            ("a / 0.0", "inf"),
            ("z / z", "NaN"),
            ("b + 0.2", "0.30000000000000004"),
            ("c + 0.2", "0.3"),
            ("big * 10.0", "inf"),
            ("a / 3.0", "0.33333334"),
        ],
    );
}

// R-6.4.8
#[test]
fn a_sign_in_front() {
    gives(
        "i : INT := 5; low : INT := -32768; r : REAL := 2.5; z : REAL; t : TIME := T#1ms; u : UINT := 3;",
        &[
            ("-i", "-5"),
            ("-low", "-32768"),
            ("-r", "-2.5"),
            ("-z", "-0.0"),
            ("-t", "-1000000ns"),
            ("+u", "3"),
            ("+t", "1000000ns"),
        ],
    );
}

// R-6.4.9
#[test]
fn powers() {
    gives(
        "i : INT := 3; d : DINT := 2; r : REAL := 4.0;",
        &[
            ("i ** 2", "9.0"),
            ("d ** 0.5", "1.4142135623730951"),
            ("r ** 0.5", "2.0"),
            ("i ** r", "81.0"),
            ("i ** -1", "0.33333334"),
        ],
    );
}

// R-6.5.1, R-6.5.2, R-6.5.4
#[test]
fn times_with_times_and_integers() {
    gives(
        "t : TIME := T#1s; u : TIME := T#250ms; i : INT := 3; l : LINT := 2; max : TIME := T#9223372036854775807ns;",
        &[
            ("t + u", "1250000000ns"),
            ("u - t", "-750000000ns"),
            ("max + T#1ns", "-9223372036854775808ns"),
            ("t * i", "3000000000ns"),
            ("i * t", "3000000000ns"),
            ("t * l", "2000000000ns"),
            ("t / i", "333333333ns"),
            ("-t / i", "-333333333ns"),
            ("max * 2", "-2ns"),
            ("T#1s * 2", "2000000000ns"),
            ("T#1s / 4", "250000000ns"),
        ],
    );
    let mut plc = Plc::main("t : TIME := T#1s; z : INT;", "t := t / z;");
    assert_eq!(
        plc.fault(),
        "F0002: division by zero, at src/a.st:5 in Main"
    );
}

// R-6.5.3
#[test]
fn times_with_reals() {
    gives(
        "t : TIME := T#1s; r : REAL := 0.5; z : REAL; b : LREAL := 0.5;",
        &[
            ("T#1s * 0.5", "500000000ns"),
            ("T#1s / z", "9223372036854775807ns"),
            ("-t / z", "-9223372036854775808ns"),
            ("t * r", "500000000ns"),
            ("r * t", "500000000ns"),
            ("T#5ns * b", "2ns"),
            ("b * T#7ns", "4ns"),
            ("t / r", "2000000000ns"),
            ("(t - t) / z", "0ns"),
        ],
    );
}

// R-6.6.1
#[test]
fn comparing_numbers() {
    gives(
        "si : SINT := -1; us : USINT := 255; ul : ULINT := 9223372036854775808; b : BYTE := 16#FF; w : WORD := 16#0F0F; lw : LWORD := 16#FFFF_FFFF_FFFF_FFFF; r : REAL := 0.1; lr : LREAL := 0.1;",
        &[
            ("si < us", "TRUE"),
            ("si > us", "FALSE"),
            ("us <= 255", "TRUE"),
            ("ul > 5", "TRUE"),
            ("b < w", "TRUE"),
            ("lw > 1", "TRUE"),
            ("b = 16#FF", "TRUE"),
            // The REAL is another number than the LREAL.
            ("r = lr", "FALSE"),
            ("si <> -1", "FALSE"),
            ("si >= -1", "TRUE"),
        ],
    );
}

// R-6.6.2
#[test]
fn comparing_with_nan() {
    for ty in ["REAL", "LREAL"] {
        gives_after(
            "",
            &format!("z, nan : {ty}; one : {ty} := 1.0;"),
            "nan := z / z;",
            &[
                ("nan = nan", "FALSE"),
                ("nan <> nan", "TRUE"),
                ("nan <> one", "TRUE"),
                ("nan < one", "FALSE"),
                ("nan <= one", "FALSE"),
                ("nan > one", "FALSE"),
                ("one >= nan", "FALSE"),
                ("-z = z", "TRUE"),
                ("-z < z", "FALSE"),
            ],
        );
    }
}

// R-6.6.5
#[test]
fn comparing_strings() {
    gives(
        "s : STRING[5] := 'ab'; t : STRING[80] := 'ab';",
        &[
            ("s = t", "TRUE"),
            ("'ab' < 'abc'", "TRUE"),
            ("'B' < 'a'", "TRUE"),
            ("'b' > 'abc'", "TRUE"),
            ("s <> 'aB'", "TRUE"),
            ("'' < s", "TRUE"),
            ("t >= 'ab'", "TRUE"),
            ("'é' > 'z'", "TRUE"),
        ],
    );
}

// R-6.7.1, R-6.7.2
#[test]
fn the_right_side_only_when_it_counts() {
    let mut plc = Plc::main(
        "a : ARRAY[1..10] OF INT; i : INT := 11; x, y : INT;",
        "IF i <= 10 AND a[i] > 0 THEN x := 1; END_IF; IF i > 10 OR a[i] > 0 THEN y := 1; END_IF;",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.x", "Main.y"]), "0 1");
    for (expression, calls, value) in [
        ("no AND Yes()", 0, "FALSE"),
        ("yes AND Yes()", 1, "TRUE"),
        ("yes OR Yes()", 0, "TRUE"),
        ("no OR Yes()", 1, "TRUE"),
        ("no XOR Yes()", 1, "TRUE"),
        ("yes XOR Yes()", 1, "FALSE"),
        ("no AND Yes() AND Yes() OR Yes()", 1, "TRUE"),
        ("yes AND (no OR Yes()) AND Yes()", 2, "TRUE"),
        ("no & Yes()", 0, "FALSE"),
    ] {
        let variables = "yes : BOOL := TRUE; no, result : BOOL;";
        // The function has another name than the variable here.
        let pous = POUS.replace("Yes", "Ask");
        let expression = expression.replace("Yes", "Ask");
        let mut plc = Plc::with(&pous, variables, &format!("result := {expression};"));
        plc.scan();
        let found = plc.show_all(&["Main.result", "calls"]);
        assert_eq!(found, format!("{value} {calls}"), "{expression}");
    }
}

// R-6.7.3
#[test]
fn operators_on_bits() {
    gives(
        "b : BYTE := 16#3C; w : WORD := 16#FF00; lw : LWORD;",
        &[
            ("16#F0 AND b", "48"),
            ("NOT BYTE#16#0F", "240"),
            ("w OR b", "65340"),
            ("w XOR 16#FFFF", "255"),
            ("NOT w", "255"),
            ("NOT lw", "18446744073709551615"),
        ],
    );
    let bits = POUS
        .replace("Yes : BOOL", "Yes : BYTE")
        .replace("Yes := TRUE", "Yes := 1");
    let mut plc = Plc::with(&bits, "b : BYTE;", "b := b AND Yes(); b := 16#FF OR Yes();");
    plc.scan();
    assert_eq!(plc.show("calls"), "2");
}

// R-6.8.1, R-6.8.2
#[test]
fn single_bits() {
    gives(
        "w : WORD := 16#0008; lw : LWORD := 16#8000_0000_0000_0000; b : BYTE := 1;",
        &[
            ("w.3", "TRUE"),
            ("w.2", "FALSE"),
            ("w.%X3", "TRUE"),
            ("lw.63", "TRUE"),
            ("b.0 AND NOT b.7", "TRUE"),
        ],
    );
    let mut plc = Plc::main(
        "w : WORD := 16#F0F0; d : DWORD; lw : LWORD; a : ARRAY[1..2] OF BYTE := [1, 1]; i : INT := 2;",
        "w.0 := TRUE; w.4 := FALSE; d.31 := TRUE; lw.63 := TRUE; a[i].7 := a[i].0;",
    );
    plc.scan();
    let all = ["Main.w", "Main.d", "Main.lw", "Main.a[1]", "Main.a[2]"];
    assert_eq!(
        plc.show_all(&all),
        "61665 2147483648 9223372036854775808 1 129"
    );
}

// R-6.9.1
#[test]
fn operands_from_left_to_right() {
    for (expression, value) in [
        ("g + Up()", "3"),
        ("Up() + g", "4"),
        ("g * 100 + Up() * 10 + g", "122"),
        ("MAX(g, Up())", "2"),
        ("MIN(g, Up())", "1"),
    ] {
        gives_after(POUS, "", "", &[(expression, value)]);
    }
    // Strings and structures are read at the same moment as numbers.
    let parts = "TYPE Pair : STRUCT a, b : INT; END_STRUCT; END_TYPE
        VAR_GLOBAL s : STRING := 'old'; st : Pair := (a := 1); a : ARRAY[0..1] OF Pair; END_VAR
        FUNCTION G : STRING s := 'new'; st.a := 2; G := 'old'; END_FUNCTION
        FUNCTION F : INT VAR_INPUT x : Pair; y : STRING; z : STRING; END_VAR F := x.a; END_FUNCTION
        FUNCTION Zero : INT s := 'new'; st.a := 2; END_FUNCTION";
    for (expression, value) in [
        ("s = G()", "TRUE"),
        ("CONCAT(s, G())", "'oldold'"),
        ("CONCAT(s, G(), s)", "'oldoldnew'"),
        ("F(st, G(), s)", "1"),
        ("F(y := G(), x := st, z := s)", "2"),
        ("SEL(FALSE, s, G())", "'old'"),
        ("FIND(s, G())", "1"),
        ("LEFT(s, LEN(G()))", "'old'"),
    ] {
        gives_after(parts, "", "", &[(expression, value)]);
    }
    let mut plc = Plc::with(parts, "", "a[Zero()] := st;");
    plc.scan();
    assert_eq!(plc.show_all(&["a[0].a", "st.a"]), "1 2");
}

// R-6.9.2
#[test]
fn arguments_in_the_order_of_the_text() {
    for (statement, order) in [
        ("x := Three(Digit(1), Digit(2), Digit(3));", "1123 123"),
        (
            "x := Three(c := Digit(3), a := Digit(1), b := Digit(2));",
            "1312 123",
        ),
        (
            "x := LIMIT(MX := Digit(9), IN := Digit(5), MN := Digit(1));",
            "1951 5",
        ),
        (
            "x := SEL(IN1 := Digit(1), IN0 := Digit(2), G := Digit(3) = 3);",
            "1123 1",
        ),
    ] {
        let mut plc = Plc::with(POUS, "x : INT;", statement);
        plc.scan();
        assert_eq!(plc.show_all(&["g", "Main.x"]), order, "{statement}");
    }
}

// R-6.9.3
#[test]
fn the_right_side_goes_first() {
    let mut plc = Plc::with(POUS, "a : ARRAY[1..3] OF INT;", "a[i] := Set2();");
    plc.scan();
    assert_eq!(plc.show_all(&["Main.a[1]", "Main.a[2]"]), "0 7");
    let parts = "VAR_GLOBAL s : STRING := 'old'; END_VAR
        FUNCTION One : INT s := 'new'; One := 1; END_FUNCTION";
    let mut plc = Plc::with(
        parts,
        "a, b : ARRAY[0..1] OF STRING;",
        "a[One()] := CONCAT(s, '!'); b[One()] := s;",
    );
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.a[1]", "Main.b[1]", "s"]),
        "'old!' 'new' 'new'"
    );
}

// R-6.9.4
#[test]
fn an_index_is_checked_at_once() {
    let mut plc = Plc::with(
        POUS,
        "a : ARRAY[1..3, 1..3] OF INT; n : INT := 4;",
        "a[1, 1] := a[n, Up()];",
    );
    let message = "F0001: index 4 is outside 1..3, at src/a.st:11 in Main";
    assert_eq!(plc.fault(), message);
    assert_eq!(plc.show("g"), "1");
}
