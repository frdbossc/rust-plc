//! Chapter 9.8.

use crate::run::*;

const S: &str = "s : STRING := 'ABCDE'; e : STRING; one : STRING[1] := 'x'; big : STRING[254]; n : INT := -1; many : DINT := 100000;";

// R-9.8.1
#[test]
fn the_table_of_the_string_functions() {
    gives(
        S,
        &[
            ("LEN(s)", "5"),
            ("LEFT(s, 2)", "'AB'"),
            ("RIGHT(s, 2)", "'DE'"),
            ("MID(s, 2, 3)", "'CD'"),
            ("CONCAT(s, 'X', 'Y')", "'ABCDEXY'"),
            ("INSERT(s, 'X', 2)", "'ABXCDE'"),
            ("DELETE(s, 2, 3)", "'ABE'"),
            ("REPLACE(s, 'X', 2, 3)", "'ABXE'"),
            ("FIND(s, 'CD')", "3"),
            ("FIND(s, 'CX')", "0"),
            ("CONCAT('a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p')", "'abcdefghijklmnop'"),
        ],
    );
    // The target is also a source.
    for (statement, result) in [
        ("s := CONCAT('x', s, s);", "'xABCDEABCDE'"),
        ("s := CONCAT(s, 'y', s);", "'ABCDEyABCDE'"),
        ("s := INSERT(s, s, 1);", "'AABCDEBCDE'"),
        (
            "s := REPLACE(IN2 := s, IN1 := s, P := 2, L := 3);",
            "'AABCDEE'",
        ),
        ("s := RIGHT(s, 3);", "'CDE'"),
    ] {
        gives_after("", S, statement, &[("s", result)]);
    }
}

// R-9.8.2
#[test]
fn lengths_outside_the_string() {
    gives(
        S,
        &[
            ("LEFT(s, n)", "''"),
            ("RIGHT(s, n)", "''"),
            ("MID(s, n, 2)", "''"),
            ("DELETE(s, n, 2)", "'ABCDE'"),
            ("REPLACE(s, 'X', n, 3)", "'ABXCDE'"),
            ("LEFT(s, many)", "'ABCDE'"),
            ("RIGHT(s, many)", "'ABCDE'"),
            ("MID(s, many, 4)", "'DE'"),
            ("DELETE(s, many, 3)", "'AB'"),
            ("REPLACE(s, 'X', many, 3)", "'ABX'"),
        ],
    );
}

// R-9.8.3
#[test]
fn positions_outside_the_string() {
    gives(
        S,
        &[
            ("MID(s, 2, n)", "'AB'"),
            ("DELETE(s, 2, 0)", "'CDE'"),
            ("REPLACE(s, 'X', 2, n)", "'XCDE'"),
            ("MID(s, 2, 6)", "''"),
            ("DELETE(s, 2, 6)", "'ABCDE'"),
            ("REPLACE(s, 'X', 2, many)", "'ABCDEX'"),
            ("MID(e, 1, 1)", "''"),
        ],
    );
}

// R-9.8.4, R-9.8.5
#[test]
fn inserting_at_the_ends_and_finding_nothing() {
    gives(
        S,
        &[
            ("INSERT(s, 'X', 0)", "'XABCDE'"),
            ("INSERT(s, 'X', n)", "'XABCDE'"),
            ("INSERT(s, 'X', 5)", "'ABCDEX'"),
            ("INSERT(s, 'X', many)", "'ABCDEX'"),
            ("FIND(s, '')", "0"),
            ("FIND('', '')", "0"),
        ],
    );
}

// R-9.8.6
#[test]
fn the_longest_result() {
    let fill = "WHILE LEN(big) < 250 DO big := CONCAT(big, '0123456789'); END_WHILE; big := LEFT(big, 250);";
    gives_after(
        "",
        S,
        fill,
        &[
            ("LEN(CONCAT(big, s))", "254"),
            ("RIGHT(CONCAT(big, s), 2)", "'CD'"),
            ("RIGHT(CONCAT(big, s, big), 2)", "'CD'"),
            ("RIGHT(INSERT(big, s, 0), 1)", "'8'"),
            ("LEN(CONCAT(big, big))", "254"),
        ],
    );
    let mut plc = Plc::main(
        "s : STRING[4]; t : STRING := 'abc';",
        "s := CONCAT(t, t); t := CONCAT(s, '!');",
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.s", "Main.t"]), "'abca' 'abca!'");
}
