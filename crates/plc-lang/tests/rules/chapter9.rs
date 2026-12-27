//! The standard library: names, parameters and types.

use plc_lang::v2::stdlib::FUNCTIONS;

use crate::support::*;

const VARIABLES: &str = "i : INT; d : DINT; ud : UDINT; u : UINT; ul : ULINT; l : LINT; r : REAL; lr : LREAL; t : TIME; w : WORD; bt : BYTE; b : BOOL; s : STRING[5]; s2 : STRING[9]; a : ARRAY[1..2] OF INT;";

// R-9.5.8
#[test]
fn the_common_type_of_arguments() {
    for (expression, ty) in [
        ("MAX(i, d)", "DINT"),
        ("MAX(i, u)", "DINT"),
        ("MAX(i, r)", "REAL"),
        ("MAX(d, r)", "LREAL"),
        ("MAX(i, u, r)", "REAL"),
        ("MAX(d, ud, lr)", "LREAL"),
        ("MAX(lr, ud, d)", "LREAL"),
        ("MAX(ud, d, i)", "LINT"),
        ("MAX(i, 5)", "INT"),
        ("MAX(5, i)", "INT"),
        ("MAX(i, 0.5)", "REAL"),
        ("MAX(5, i, 0.5)", "REAL"),
        ("MAX(d, 0.5)", "LREAL"),
        ("MAX(5, 6)", "DINT"),
        ("MAX(5, 6.0)", "LREAL"),
        ("MAX(5, 3000000000)", "LINT"),
        ("MAX(5, 18446744073709551615)", "ULINT"),
        ("LIMIT(0, i, 27648)", "INT"),
        ("MIN(t, T#5s)", "TIME"),
        ("SEL(b, i, d)", "DINT"),
        ("SEL(b, s, s2)", "STRING[9]"),
        ("SEL(b, w, bt)", "WORD"),
        ("SEL(b, b, TRUE)", "BOOL"),
        ("MUX(i, w, 16#F, bt)", "WORD"),
        ("ATAN2(i, r)", "REAL"),
        ("ATAN2(1, 2)", "LREAL"),
        ("NORM_X(0, i, 27648)", "REAL"),
        ("SCALE_X(0.0, r, 80.0)", "REAL"),
        ("SCALE_X(0, lr, 80)", "LREAL"),
        ("EXPT(i, 2)", "REAL"),
    ] {
        assert_eq!(type_of(VARIABLES, expression), ty, "{expression}");
    }
    refused_in(
        VARIABLES,
        "E0401",
        &[
            "MAX(l, ul);",
            "MAX(l, r);",
            "MAX(l, 0.5);",
            "MAX(i, w);",
            "MAX(i, b);",
            "MAX(t, 5);",
            "MAX(t, i);",
            "SEL(b, i, s);",
            "SEL(b, i, b);",
            "SEL(b, a, a);",
            "MUX(0, s, i);",
            "NORM_X(0, l, 5);",
            "ATAN2(ul, 1);",
            "MAX(-5, 18446744073709551615);",
            "SEL(1, i, i);",
            "MUX(r, i);",
            "SEL(b, TRUE, 1);",
        ],
    );
    refused_in(
        VARIABLES,
        "E0404",
        &["i := MAX(i, 40000);", "LIMIT(0, i, 32768);"],
    );
}

// R-9.5.9
#[test]
fn how_many_inputs() {
    let list = |n: usize, value: &str| vec![value; n].join(", ");
    for (function, value) in [("MIN", "i"), ("MAX", "i"), ("CONCAT", "s")] {
        accepted_in(VARIABLES, &[&format!("{function}({});", list(16, value))]);
        refused_in(
            VARIABLES,
            "E0507",
            &[&format!("{function}({});", list(17, value))],
        );
        refused_in(
            VARIABLES,
            "E0506",
            &[&format!("{function}({value});"), &format!("{function}();")],
        );
    }
    accepted_in(
        VARIABLES,
        &[&format!("MUX(i, {});", list(16, "i")), "MUX(i, i);"],
    );
    refused_in(
        VARIABLES,
        "E0507",
        &[&format!("MUX(i, {});", list(17, "i"))],
    );
    accepted_in(
        VARIABLES,
        &[
            "MAX(IN1 := i, IN2 := i, IN3 := i);",
            "MUX(K := i, IN0 := i, IN1 := d);",
            "CONCAT(IN3 := s, IN2 := s, in1 := s);",
        ],
    );
    refused_in(
        VARIABLES,
        "E0506",
        &["MAX(IN1 := i, IN3 := i);", "MUX(IN0 := i);"],
    );
    refused_in(
        VARIABLES,
        "E0505",
        &[
            "MAX(IN0 := i, IN1 := i);",
            "MAX(IN1 := i, IN17 := i);",
            "MUX(K := i, IN16 := i);",
        ],
    );
}

/// Every function with a value for each parameter, and its result.
const CALLS: &[(&str, &str)] = &[
    ("ABS(i)", "INT"),
    ("SQRT(r)", "REAL"),
    ("LN(lr)", "LREAL"),
    ("LOG(r)", "REAL"),
    ("EXP(i)", "REAL"),
    ("SIN(r)", "REAL"),
    ("COS(r)", "REAL"),
    ("TAN(d)", "LREAL"),
    ("ASIN(r)", "REAL"),
    ("ACOS(r)", "REAL"),
    ("ATAN(r)", "REAL"),
    ("ATAN2(Y := r, X := r)", "REAL"),
    ("EXPT(IN1 := r, IN2 := r)", "REAL"),
    ("TRUNC(lr)", "DINT"),
    ("MIN(i, i)", "INT"),
    ("MAX(i, i)", "INT"),
    ("LIMIT(MN := i, IN := i, MX := i)", "INT"),
    ("SEL(G := b, IN0 := i, IN1 := i)", "INT"),
    ("MUX(K := i, IN0 := i)", "INT"),
    ("MOVE(t)", "TIME"),
    ("SHL(IN := w, N := i)", "WORD"),
    ("SHR(w, 1)", "WORD"),
    ("ROL(bt, d)", "BYTE"),
    ("ROR(w, u)", "WORD"),
    ("LEN(s)", "INT"),
    ("LEFT(IN := s, L := i)", "STRING[254]"),
    ("RIGHT(s, 1)", "STRING[254]"),
    ("MID(IN := s, L := 1, P := 1)", "STRING[254]"),
    ("CONCAT(s, 'x')", "STRING[254]"),
    ("INSERT(IN1 := s, IN2 := s, P := 1)", "STRING[254]"),
    ("DELETE(IN := s, L := 1, P := 1)", "STRING[254]"),
    ("REPLACE(IN1 := s, IN2 := s, L := 1, P := 1)", "STRING[254]"),
    ("FIND(IN1 := s, IN2 := s)", "INT"),
    ("NORM_X(MIN := i, VALUE := i, MAX := i)", "REAL"),
    ("SCALE_X(MIN := r, VALUE := r, MAX := r)", "REAL"),
    ("TIME()", "TIME"),
];

#[test]
fn every_standard_function() {
    for (call, ty) in CALLS {
        assert_eq!(type_of(VARIABLES, call), *ty, "{call}");
    }
    for function in FUNCTIONS {
        let has_call = CALLS
            .iter()
            .any(|(call, _)| call.split('(').next() == Some(function.name));
        assert!(has_call, "{} has no test", function.name);
    }
}

#[test]
fn wrong_arguments() {
    refused_in(
        VARIABLES,
        "E0401",
        &[
            "ABS(w);",
            "ABS(b);",
            "ABS(t);",
            "ABS(s);",
            "SQRT(l);",
            "SQRT(w);",
            "TRUNC(i);",
            "SHL(i, 1);",
            "SHL(w, r);",
            "SHL(w, l);",
            "LEN(i);",
            "LEN(5);",
            "LEFT(s, 1.0);",
            "CONCAT(s, i);",
            "FIND(s, 5);",
            "MOVE(a);",
        ],
    );
    refused_in(
        VARIABLES,
        "E0506",
        &[
            "ABS();",
            "LIMIT(i, i);",
            "LEFT(s);",
            "LIMIT(MN := i, MX := i);",
            "SHL(IN := w);",
        ],
    );
    refused_in(
        VARIABLES,
        "E0507",
        &[
            "ABS(i, i);",
            "TIME(i);",
            "LEFT(s, 1, 2);",
            "ABS(IN := i, IN := i);",
        ],
    );
    refused_in(
        VARIABLES,
        "E0505",
        &["ABS(X := i);", "LEFT(IN := s, N := 1);", "ABS(IN => i);"],
    );
    let found = check(&main_with(VARIABLES, "i := ROUND(r);"));
    assert_eq!(short(&found), [("E0501", 5)]);
    assert!(found[0].help.as_ref().unwrap().contains("REAL_TO_DINT"));
}

#[test]
fn standard_blocks_have_their_parameters() {
    let variables = "t : TON; p : TP; o : TOF; r : R_TRIG; f : F_TRIG; sr : SR; rs : RS; u : CTU; d : CTD; ud : CTUD; b : BOOL; i : INT; e : TIME;";
    accepted_in(
        variables,
        &[
            "t(IN := b, PT := T#5s, Q => b, ET => e);",
            "p(IN := b, PT := e); o(IN := b);",
            "r(CLK := b, Q => b); f(CLK := b);",
            "sr(S1 := b, R := b, Q1 => b); rs(S := b, R1 := b, Q1 => b);",
            "u(CU := b, R := b, PV := 5, Q => b, CV => i); d(CD := b, LD := b, PV := i);",
            "ud(CU := b, CD := b, R := b, LD := b, PV := i, QU => b, QD => b, CV => i);",
        ],
    );
}
