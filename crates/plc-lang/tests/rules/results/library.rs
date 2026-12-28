//! Chapters 9.5 to 9.7 and 9.9.

use crate::run::*;

/// `nan`, `inf` and `minus` (-0.0) have their values after this.
const REALS: &str = "z, nan, inf, minus : LREAL; one : LREAL := 1.0; f, fnan : REAL;";
const SET_REALS: &str = "nan := z / z; inf := 1.0 / z; minus := -z; fnan := f / f;";

// R-9.5.1
#[test]
fn smallest_and_largest() {
    gives_after(
        "",
        &format!("{REALS} i : INT := 3; u : ULINT := 18446744073709551615; t : TIME := T#1s;"),
        SET_REALS,
        &[
            ("MIN(i, 5, -2)", "-2"),
            ("MAX(i, 5, -2)", "5"),
            ("MAX(u, 1)", "18446744073709551615"),
            ("MIN(1, u)", "1"),
            ("MIN(t, T#1ms)", "1000000ns"),
            ("MIN(nan, one)", "1.0"),
            ("MIN(one, nan)", "1.0"),
            ("MAX(nan, one)", "1.0"),
            ("MAX(nan, nan)", "NaN"),
            ("MIN(fnan, 2.5)", "2.5"),
            ("MIN(z, minus)", "0.0"),
            ("MIN(minus, z)", "-0.0"),
            ("MAX(minus, z)", "-0.0"),
            ("MAX(z, minus)", "0.0"),
            (
                "MAX(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16)",
                "16",
            ),
        ],
    );
}

// R-9.5.2
#[test]
fn a_limit() {
    gives_after(
        "",
        &format!("{REALS} i : INT := 7; t : TIME := T#5s; u : ULINT := 18446744073709551615;"),
        SET_REALS,
        &[
            ("LIMIT(0, i, 5)", "5"),
            ("LIMIT(10, i, 20)", "10"),
            ("LIMIT(0, i, 10)", "7"),
            ("LIMIT(10, i, 5)", "5"),
            ("LIMIT(T#1s, t, T#2s)", "2000000000ns"),
            ("LIMIT(0, u, 100)", "100"),
            ("LIMIT(1.0, nan, 2.0)", "1.0"),
            ("LIMIT(0.0, inf, 2.0)", "2.0"),
        ],
    );
}

// R-9.5.3, R-9.5.4, R-9.5.6
#[test]
fn choosing_a_value() {
    let parts = "TYPE Mode : (Off, Auto); END_TYPE";
    gives_after(
        parts,
        "yes : BOOL := TRUE; no : BOOL; k : INT := 1; m : Mode := Mode#Auto; r : REAL := 1.5; s : STRING[5] := 'abc'; low : INT := -7; high : INT := 9; b : BYTE := 5;",
        "",
        &[
            ("SEL(no, 1, 2)", "1"),
            ("SEL(yes, 1, 2)", "2"),
            ("SEL(yes, r, 2.5)", "2.5"),
            ("SEL(yes, no, yes)", "TRUE"),
            ("SEL(no, m, Mode#Off)", "#1"),
            ("SEL(yes, T#1s, T#2ns)", "2ns"),
            ("SEL(yes, s, 'x')", "'x'"),
            ("SEL(no, s, 'x')", "'abc'"),
            ("MUX(k, 10, 20, 30)", "20"),
            ("MUX(low, 10, 20, 30)", "10"),
            ("MUX(high, 10, 20, 30)", "30"),
            ("MUX(k, 'a', s, 'c')", "'abc'"),
            ("MUX(low, 'a', s)", "'a'"),
            ("MUX(high, 'a', s, 'c')", "'c'"),
            ("MUX(high, s)", "'abc'"),
            ("MOVE(k)", "1"),
            ("MOVE(s)", "'abc'"),
            ("MOVE(b)", "5"),
        ],
    );
}

// R-9.5.5
#[test]
fn all_arguments_are_evaluated() {
    let variables = "a : ARRAY[1..10] OF INT; i : INT := 11; x : INT;";
    let mut plc = Plc::main(variables, "x := SEL(i <= 10, 0, a[i]);");
    assert_eq!(
        plc.fault(),
        "F0001: index 11 is outside 1..10, at src/a.st:5 in Main"
    );
    let parts =
        "VAR_GLOBAL n : INT; END_VAR FUNCTION F : STRING n := n + 1; F := 'f'; END_FUNCTION";
    gives_after(
        parts,
        "s : STRING;",
        "s := MUX(1, F(), 'x', F());",
        &[("s", "'x'"), ("n", "2")],
    );
}

// R-9.5.7
#[test]
fn the_length_of_a_chosen_string() {
    let variables = "yes : BOOL := TRUE; a : STRING[3] := 'abc'; b : STRING[6] := '123456';";
    gives(
        variables,
        &[("SEL(yes, a, b)", "'123456'"), ("LEN(SEL(yes, a, b))", "6")],
    );
    assert_eq!(
        crate::support::type_of(variables, "SEL(yes, a, b)"),
        "STRING[6]"
    );
}

// R-9.6.1
#[test]
fn functions_of_reals() {
    gives_after(
        "",
        &format!("{REALS} i : INT := 4; r : REAL := 0.5;"),
        SET_REALS,
        &[
            ("SQRT(i)", "2.0"),
            ("SQRT(-one)", "NaN"),
            ("LN(z)", "-inf"),
            ("LN(-one)", "NaN"),
            ("LN(one)", "0.0"),
            ("LOG(1000.0)", "3.0"),
            ("LOG(z)", "-inf"),
            ("LOG(-one)", "NaN"),
            ("EXP(0)", "1.0"),
            ("SIN(z)", "0.0"),
            ("COS(z)", "1.0"),
            ("TAN(z)", "0.0"),
            ("ASIN(2.0)", "NaN"),
            ("ASIN(1.0)", "1.5707963267948966"),
            ("ACOS(-2.0)", "NaN"),
            ("ACOS(one)", "0.0"),
            ("ACOS(-1.0)", "3.141592653589793"),
            ("ATAN(inf)", "1.5707963267948966"),
            ("ATAN2(1.0, 0.0)", "1.5707963267948966"),
            ("ATAN2(0.0, -1.0)", "3.141592653589793"),
            ("ATAN2(-1.0, -1.0)", "-2.356194490192345"),
            ("SIN(r)", "0.47942555"),
        ],
    );
}

// R-9.6.2
#[test]
fn the_same_bits_on_every_pc() {
    // The exact results, and how far a result may be from them.
    let exact = [
        ("LREAL_TO_STRING(SQRT(2.0))", std::f64::consts::SQRT_2, 0),
        ("LREAL_TO_STRING(LN(2.0))", std::f64::consts::LN_2, 2),
        ("LREAL_TO_STRING(LOG(2.0))", std::f64::consts::LOG10_2, 2),
        ("LREAL_TO_STRING(EXP(1.0))", std::f64::consts::E, 2),
        ("LREAL_TO_STRING(ATAN(1.0))", std::f64::consts::FRAC_PI_4, 2),
        ("LREAL_TO_STRING(ACOS(0.0))", std::f64::consts::FRAC_PI_2, 2),
        ("LREAL_TO_STRING(ASIN(0.5))", std::f64::consts::FRAC_PI_6, 2),
        ("LREAL_TO_STRING(SIN(1.0))", 0.841_470_984_807_896_5, 2),
        ("LREAL_TO_STRING(COS(1.0))", 0.540_302_305_868_139_7, 2),
        ("LREAL_TO_STRING(TAN(1.0))", 1.557_407_724_654_902_2, 2),
        (
            "LREAL_TO_STRING(ATAN2(1.0, 2.0))",
            0.463_647_609_000_806_1,
            2,
        ),
        (
            "LREAL_TO_STRING(EXPT(2.0, 0.5))",
            std::f64::consts::SQRT_2,
            2,
        ),
    ];
    let expressions = exact.map(|(expression, ..)| expression);
    let found = shown("", "", "", &expressions);
    for ((expression, exact, units), text) in exact.into_iter().zip(found) {
        let value: f64 = text.trim_matches('\'').parse().unwrap();
        let distance = value.to_bits().abs_diff(exact.to_bits());
        assert!(distance <= units, "{expression}: {value:?} and {exact:?}");
    }
    // The bits of the software functions, also on a PC that has its own instructions.
    gives(
        "",
        &[
            ("SIN(1.0E10)", &format!("{:?}", libm::sin(1.0e10))),
            ("EXP(0.1)", &format!("{:?}", libm::exp(0.1))),
        ],
    );
}

// R-9.6.3
#[test]
fn powers() {
    gives_after(
        "",
        REALS,
        SET_REALS,
        &[
            ("EXPT(2.0, 10)", "1024.0"),
            ("(-2.0) ** 3.0", "-8.0"),
            ("EXPT(-2.0, one * 3.0)", "-8.0"),
            ("(-2.0 * one) ** 0.5", "NaN"),
            ("nan ** z", "1.0"),
            ("inf ** z", "1.0"),
            ("(-2.0 * one) ** inf", "NaN"),
            ("(-one) ** inf", "NaN"),
            ("(-one) ** -inf", "NaN"),
            ("2.0 ** inf", "inf"),
        ],
    );
}

// R-9.6.4
#[test]
fn absolute_values() {
    gives(
        "i : INT := -5; low : INT := -32768; u : UDINT := 7; r : REAL := -2.5; z : LREAL;",
        &[
            ("ABS(i)", "5"),
            ("ABS(low)", "-32768"),
            ("ABS(INT#-32768)", "-32768"),
            ("ABS(u)", "7"),
            ("ABS(r)", "2.5"),
            ("ABS(-z)", "0.0"),
        ],
    );
}

// R-9.6.5
#[test]
fn dropping_the_fraction() {
    gives_after(
        "",
        &format!("{REALS} r : REAL := 2.7;"),
        SET_REALS,
        &[
            ("TRUNC(2.7)", "2"),
            ("TRUNC(-2.7)", "-2"),
            ("TRUNC(r)", "2"),
            ("TRUNC(-r)", "-2"),
            ("TRUNC(1.0E10)", "2147483647"),
            ("TRUNC(-inf)", "-2147483648"),
            ("TRUNC(nan)", "0"),
        ],
    );
}

// R-9.7.1, R-9.7.2, R-9.7.3
#[test]
fn shifting() {
    gives(
        "b : BYTE := 16#81; w : WORD := 16#8001; lw : LWORD := 16#8000_0000_0000_0001;",
        &[
            ("SHL(b, 1)", "2"),
            ("SHR(b, 1)", "64"),
            ("ROL(b, 1)", "3"),
            ("ROR(b, 1)", "192"),
            ("SHL(b, 8)", "0"),
            ("SHR(b, 8)", "0"),
            ("SHL(b, 1000)", "0"),
            ("ROL(b, 9)", "3"),
            ("ROL(b, 8)", "129"),
            ("SHL(b, -1)", "129"),
            ("SHR(b, -1)", "129"),
            ("ROL(b, -1)", "129"),
            ("ROR(b, -1)", "129"),
            ("SHR(w, 15)", "1"),
            ("ROR(w, 1)", "49152"),
            ("SHR(lw, 63)", "1"),
            ("ROL(lw, 1)", "3"),
        ],
    );
}

// R-9.9.1, R-9.9.2, R-9.9.3
#[test]
fn scaling() {
    gives(
        "raw : INT := 13824; r : REAL := 0.25; d : DINT := 5; same : REAL := 3.0;",
        &[
            ("SCALE_X(MIN := 0.0, VALUE := NORM_X(MIN := 0, VALUE := raw, MAX := 27648), MAX := 80.0)", "40.0"),
            ("NORM_X(0, 200, 100)", "2.0"),
            ("NORM_X(0, raw, 27648)", "0.5"),
            ("NORM_X(10, d, 20)", "-0.5"),
            ("NORM_X(same, 5.0, same)", "0.0"),
            ("SCALE_X(10, r, 20)", "12.5"),
            ("SCALE_X(0.0, 1.5, 80.0)", "120.0"),
            ("SCALE_X(100, r, 0)", "75.0"),
        ],
    );
}
