//! Chapter 5.

use crate::run::*;
use crate::support::type_of;

// R-5.1.3
#[test]
fn a_string_is_cut_off() {
    let mut plc = Plc::main(
        "s : STRING[3]; long : STRING[10] := '1234567890'; t : STRING[10]; empty : STRING[1] := 'x';",
        "s := 'abcde'; t := s; empty := '';",
    );
    plc.scan();
    let all = ["Main.s", "Main.t", "Main.empty"];
    assert_eq!(plc.show_all(&all), "'abc' 'abc' ''");
    let variables = "s : STRING[3] := 'abc'; long : STRING[10] := '1234567890';";
    gives_after(
        "",
        variables,
        "s := long;",
        &[("s", "'123'"), ("LEN(s)", "3")],
    );
}

// R-5.2.3
#[test]
fn the_longest_text_of_a_number() {
    let table = [
        (
            "LINT_TO_STRING(-9223372036854775808)",
            "'-9223372036854775808'",
        ),
        (
            "ULINT_TO_STRING(18446744073709551615)",
            "'18446744073709551615'",
        ),
        (
            "LREAL_TO_STRING(-2.2250738585072014E-308)",
            "'-2.2250738585072014E-308'",
        ),
        (
            "LREAL_TO_STRING(-1234567890123456.7)",
            "'-1234567890123456.8'",
        ),
    ];
    gives("", &table);
    for (expression, text) in table {
        assert_eq!(type_of("", expression), "STRING[24]");
        assert!(text.len() - 2 <= 24, "{text}");
    }
    gives(
        "s : STRING[254] := '  7'; t : STRING[1] := '8';",
        &[("STRING_TO_INT(s)", "7"), ("STRING_TO_LINT(t)", "8")],
    );
}

// R-5.3.1
#[test]
fn integers_keep_their_low_bits() {
    gives(
        "",
        &[
            ("DINT_TO_INT(70000)", "4464"),
            ("UINT_TO_INT(40000)", "-25536"),
            ("INT_TO_UINT(-1)", "65535"),
            ("INT_TO_DWORD(-1)", "4294967295"),
            ("BYTE_TO_SINT(16#80)", "-128"),
            ("BYTE_TO_INT(16#80)", "128"),
            ("SINT_TO_ULINT(-1)", "18446744073709551615"),
            ("ULINT_TO_LINT(18446744073709551615)", "-1"),
            ("LWORD_TO_DINT(16#FFFF_FFFF_8000_0000)", "-2147483648"),
            ("LINT_TO_BYTE(-2)", "254"),
        ],
    );
}

// R-5.3.2
#[test]
fn integers_become_the_nearest_real() {
    gives(
        "",
        &[
            ("DINT_TO_REAL(16777217)", "16777216.0"),
            ("DINT_TO_REAL(16777219)", "16777220.0"),
            ("LINT_TO_LREAL(9007199254740993)", "9007199254740992.0"),
            (
                "ULINT_TO_LREAL(18446744073709551615)",
                "1.8446744073709552e19",
            ),
            ("ULINT_TO_REAL(18446744073709551615)", "1.8446744e19"),
            ("INT_TO_REAL(-3)", "-3.0"),
        ],
    );
}

// R-5.3.3
#[test]
fn an_lreal_becomes_the_nearest_real() {
    gives_after(
        "",
        "zero, nan : LREAL;",
        "nan := zero / zero;",
        &[
            ("LREAL_TO_REAL(0.1)", "0.1"),
            ("LREAL_TO_REAL(16777217.0)", "16777216.0"),
            ("LREAL_TO_REAL(1.0E39)", "inf"),
            ("LREAL_TO_REAL(-1.0E39)", "-inf"),
            ("LREAL_TO_REAL(nan)", "NaN"),
        ],
    );
}

// R-5.3.4, R-5.3.5
#[test]
fn reals_become_the_nearest_integer() {
    gives_after(
        "",
        "zero, nan : LREAL; inf : REAL;",
        "nan := zero / zero; inf := 1.0 / LREAL_TO_REAL(zero);",
        &[
            ("REAL_TO_INT(2.5)", "2"),
            ("REAL_TO_INT(3.5)", "4"),
            ("REAL_TO_INT(-2.5)", "-2"),
            ("LREAL_TO_DINT(2.5000001)", "3"),
            ("REAL_TO_INT(1.0E10)", "32767"),
            ("REAL_TO_USINT(-3.0)", "0"),
            ("REAL_TO_SINT(-1000.0)", "-128"),
            ("REAL_TO_DINT(inf)", "2147483647"),
            ("REAL_TO_LINT(-inf)", "-9223372036854775808"),
            ("REAL_TO_ULINT(inf)", "18446744073709551615"),
            ("LREAL_TO_INT(nan)", "0"),
        ],
    );
}

// R-5.3.6
#[test]
fn booleans_and_numbers() {
    gives(
        "",
        &[
            ("BOOL_TO_INT(TRUE)", "1"),
            ("BOOL_TO_INT(FALSE)", "0"),
            ("BOOL_TO_LWORD(TRUE)", "1"),
            ("INT_TO_BOOL(2)", "TRUE"),
            ("INT_TO_BOOL(0)", "FALSE"),
            ("BYTE_TO_BOOL(16#80)", "TRUE"),
            ("LINT_TO_BOOL(4294967296)", "TRUE"),
        ],
    );
}

// R-5.3.7, R-5.3.8
#[test]
fn a_time_counts_milliseconds_as_an_integer() {
    gives(
        "",
        &[
            ("TIME_TO_DINT(T#1.9ms)", "1"),
            ("TIME_TO_DINT(T#-1.9ms)", "-1"),
            ("TIME_TO_INT(T#70s)", "4464"),
            ("TIME_TO_USINT(T#-1ms)", "255"),
            ("INT_TO_TIME(1500)", "1500000000ns"),
            ("INT_TO_TIME(1500) = T#1.5s", "TRUE"),
            ("SINT_TO_TIME(-1)", "-1000000ns"),
            // 2^63 milliseconds are 0 when only 64 bits stay: 1000000 is even.
            ("LINT_TO_TIME(-9223372036854775808)", "0ns"),
            ("LINT_TO_TIME(9223372036855)", "-9223372036854551616ns"),
            ("ULINT_TO_TIME(18446744073709551615)", "-1000000ns"),
        ],
    );
}

// R-5.3.9, R-5.3.10
#[test]
fn a_time_counts_milliseconds_as_a_real() {
    gives_after(
        "",
        "zero, nan : REAL;",
        "nan := zero / zero;",
        &[
            ("TIME_TO_LREAL(T#1500us)", "1.5"),
            ("TIME_TO_LREAL(T#-1ns)", "-1e-6"),
            ("TIME_TO_REAL(T#1500us)", "1.5"),
            ("TIME_TO_REAL(T#16777217ms)", "16777216.0"),
            ("REAL_TO_TIME(0.5)", "500000ns"),
            ("REAL_TO_TIME(0.5) = T#500us", "TRUE"),
            ("LREAL_TO_TIME(0.0000025)", "2ns"),
            ("LREAL_TO_TIME(0.0000035)", "4ns"),
            ("LREAL_TO_TIME(1.0E300)", "9223372036854775807ns"),
            ("REAL_TO_TIME(nan)", "0ns"),
        ],
    );
}

// R-5.3.11
#[test]
fn booleans_and_integers_as_text() {
    gives(
        "",
        &[
            ("BOOL_TO_STRING(TRUE)", "'TRUE'"),
            ("BOOL_TO_STRING(FALSE)", "'FALSE'"),
            ("INT_TO_STRING(-5)", "'-5'"),
            ("INT_TO_STRING(0)", "'0'"),
            ("USINT_TO_STRING(200)", "'200'"),
        ],
    );
}

// R-5.3.12
#[test]
fn reals_as_text() {
    gives_after(
        "",
        "zero, minus, inf, nan : LREAL;",
        "minus := -zero; inf := 1.0 / zero; nan := zero / zero;",
        &[
            ("REAL_TO_STRING(0.1)", "'0.1'"),
            ("LREAL_TO_STRING(0.1)", "'0.1'"),
            ("REAL_TO_STRING(100.0)", "'100.0'"),
            ("LREAL_TO_STRING(minus)", "'-0.0'"),
            ("LREAL_TO_STRING(1.0E16)", "'1.0E16'"),
            ("LREAL_TO_STRING(1.0E15)", "'1000000000000000.0'"),
            ("REAL_TO_STRING(0.00005)", "'5.0E-5'"),
            ("LREAL_TO_STRING(inf)", "'INF'"),
            ("LREAL_TO_STRING(-inf)", "'-INF'"),
            ("LREAL_TO_STRING(nan)", "'NAN'"),
            ("REAL_TO_STRING(REAL#1.0E-4)", "'0.0001'"),
        ],
    );
}

// R-5.3.13
#[test]
fn numbers_from_text() {
    gives(
        "",
        &[
            ("STRING_TO_INT(' -12 ')", "-12"),
            ("STRING_TO_INT('+7')", "7"),
            ("STRING_TO_INT('12x')", "0"),
            ("STRING_TO_INT('')", "0"),
            ("STRING_TO_INT('40000')", "0"),
            ("STRING_TO_DINT('40000')", "40000"),
            ("STRING_TO_INT('1.0')", "0"),
            ("STRING_TO_REAL(' 1.5 ')", "1.5"),
            ("STRING_TO_LREAL('-2.5e-3')", "-0.0025"),
            ("STRING_TO_REAL('3')", "3.0"),
            ("STRING_TO_REAL('3.')", "0.0"),
            ("STRING_TO_REAL('1.0E39')", "0.0"),
            ("STRING_TO_REAL('INF')", "0.0"),
            ("STRING_TO_LREAL('NAN')", "0.0"),
        ],
    );
}

// R-5.3.14
#[test]
fn a_boolean_from_text() {
    gives(
        "",
        &[
            ("STRING_TO_BOOL('TRUE')", "TRUE"),
            ("STRING_TO_BOOL(' true ')", "TRUE"),
            ("STRING_TO_BOOL('1')", "TRUE"),
            ("STRING_TO_BOOL('FALSE')", "FALSE"),
            ("STRING_TO_BOOL('2')", "FALSE"),
            ("STRING_TO_BOOL('')", "FALSE"),
        ],
    );
}
