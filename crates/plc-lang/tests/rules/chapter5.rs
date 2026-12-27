//! Conversions.

use crate::support::*;

const TYPES: [&str; 16] = [
    "BOOL", "BYTE", "WORD", "DWORD", "LWORD", "SINT", "USINT", "INT", "UINT", "DINT", "UDINT",
    "LINT", "ULINT", "REAL", "LREAL", "TIME",
];

/// The table of the rule.
const BY_ITSELF: &[(&str, &str)] = &[
    ("SINT", "INT DINT LINT REAL LREAL"),
    ("USINT", "INT UINT DINT UDINT LINT ULINT REAL LREAL"),
    ("INT", "DINT LINT REAL LREAL"),
    ("UINT", "DINT UDINT LINT ULINT REAL LREAL"),
    ("DINT", "LINT LREAL"),
    ("UDINT", "LINT ULINT LREAL"),
    ("REAL", "LREAL"),
    ("BYTE", "WORD DWORD LWORD"),
    ("WORD", "DWORD LWORD"),
    ("DWORD", "LWORD"),
];

fn by_itself(from: &str, to: &str) -> bool {
    let row = BY_ITSELF.iter().find(|(name, _)| *name == from);
    from == to || row.is_some_and(|(_, targets)| targets.split(' ').any(|t| t == to))
}

// R-5.1.1, R-5.1.2
#[test]
fn what_converts_by_itself() {
    for from in TYPES {
        for to in TYPES {
            let found = check(&main_with(&format!("x : {from}; y : {to};"), "y := x;"));
            if by_itself(from, to) {
                assert_eq!(found, [], "{from} to {to}");
                continue;
            }
            assert_eq!(short(&found), [("E0401", 5)], "{from} to {to}");
            // The message names the conversion, when there is one.
            let name = format!("{from}_TO_{to}");
            if exists(from, to) {
                assert_eq!(found[0].help, Some(format!("use {name}")));
            }
        }
    }
}

// R-5.1.3
#[test]
fn strings_convert_to_every_length() {
    accepted_in(
        "a : STRING[3]; b : STRING[200]; i : INT;",
        &["a := b;", "b := a;", "a := 'abcde';", "a := CONCAT(b, b);"],
    );
    refused_in(
        "a : STRING[3]; b : BOOL; i : INT; t : TIME;",
        "E0401",
        &[
            "a := i;",
            "i := a;",
            "a := b;",
            "a := 5;",
            "a := t;",
            "b := a;",
            "i := '5';",
        ],
    );
}

/// The table of the rule.
fn exists(from: &str, to: &str) -> bool {
    let group = |name: &str| match name {
        "BOOL" => 0,
        "SINT" | "USINT" | "INT" | "UINT" | "DINT" | "UDINT" | "LINT" | "ULINT" => 1,
        "BYTE" | "WORD" | "DWORD" | "LWORD" => 2,
        "REAL" | "LREAL" => 3,
        "TIME" => 4,
        _ => 5,
    };
    const YES: [[bool; 6]; 6] = [
        [false, true, true, false, false, true],
        [true, true, true, true, true, true],
        [true, true, true, false, false, false],
        [false, true, false, true, true, true],
        [false, true, false, true, false, false],
        [true, true, false, true, false, false],
    ];
    from != to && YES[group(from)][group(to)]
}

// R-5.2.1
#[test]
fn which_conversions_exist() {
    let all = || TYPES.into_iter().chain(["STRING"]);
    for from in all() {
        for to in all() {
            let variables = format!("x : {from}; y : {to};");
            let statement = format!("y := {from}_TO_{to}(x);");
            let found = check(&main_with(&variables, &statement));
            if exists(from, to) {
                assert_eq!(found, [], "{statement}");
                let result = type_of(&variables, &format!("{from}_TO_{to}(x)"));
                let expected = if to == "STRING" { "STRING[24]" } else { to };
                assert_eq!(result, expected, "{statement}");
            } else {
                assert_eq!(short(&found), [("E0501", 5)], "{statement}");
            }
        }
    }
    refused_in(
        "x : INT;",
        "E0501",
        &[
            "x := INT_TO_NIX(x);",
            "x := NIX_TO_INT(x);",
            "x := _TO_(x);",
        ],
    );
}

// R-5.2.2
#[test]
fn the_argument_converts_first() {
    accepted_in(
        "i : INT; r : REAL; d : DINT; s : STRING[3]; w : WORD;",
        &[
            "r := DINT_TO_REAL(i);",
            "i := LREAL_TO_INT(r);",
            "i := LREAL_TO_INT(i);",
            "i := STRING_TO_INT(s);",
            "i := DINT_TO_INT(70000);",
            "i := WORD_TO_INT(16#FFFF);",
            "r := LREAL_TO_REAL(0.1);",
            "i := WORD_TO_INT(IN := w);",
        ],
    );
    refused_in(
        "d : DINT; i : INT; w : WORD;",
        "E0401",
        &[
            "i := INT_TO_UINT(d);",
            "i := WORD_TO_INT(i);",
            "i := INT_TO_DINT(1.5);",
        ],
    );
    refused_in(
        "i : INT;",
        "E0404",
        &["i := INT_TO_DINT(40000);", "i := WORD_TO_INT(-1);"],
    );
}
