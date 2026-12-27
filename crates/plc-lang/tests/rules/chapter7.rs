//! Statements.

use crate::support::*;

// R-7.1.3
#[test]
fn all_errors_come_in_the_order_of_the_text() {
    let mut text = "PROGRAM Main\nVAR x : INT; END_VAR\n".to_string();
    for i in 0..150 {
        text += if i % 2 == 0 {
            "x := 'a';\n"
        } else {
            "x := ;\n"
        };
    }
    text += "END_PROGRAM";
    let found = errors(&text);
    assert_eq!(found.len(), 100);
    for (i, found) in found.iter().enumerate() {
        let code = if i % 2 == 0 { "E0401" } else { "E0201" };
        assert_eq!(*found, (code, i as u32 + 3));
    }
    let files = [
        source("src/b.st", "PROGRAM P\nx := 1;\nEND_PROGRAM"),
        source("src/a.st", "FUNCTION F\ny := 1;\nz := 1;\nEND_FUNCTION"),
    ];
    let found = plc_lang::v2::analyze(&files).diagnostics;
    let places: Vec<_> = found.iter().map(|d| (d.file.as_str(), d.line)).collect();
    assert_eq!(places, [("src/a.st", 2), ("src/a.st", 3), ("src/b.st", 2)]);
}

// R-7.2.1
#[test]
fn a_value_converts_to_its_variable() {
    let variables = "i : INT; d : DINT; r : REAL; b : BOOL; s : STRING; w : WORD;";
    accepted_in(
        variables,
        &[
            "d := i;",
            "r := i;",
            "i := 5;",
            "s := 'a';",
            "%QX0.0 := b;",
            "%QW64 := w;",
            "w.1 := b;",
        ],
    );
    refused_in(
        variables,
        "E0401",
        &[
            "i := d;",
            "b := i;",
            "s := i;",
            "%QX0.0 := 1;",
            "%QW64 := i;",
            "i := 'a';",
        ],
    );
    let found = check(&main_with(variables, "i := d;"));
    assert_eq!(found[0].message, "DINT doesn't convert to INT by itself");
    assert_eq!(found[0].help.as_deref(), Some("use DINT_TO_INT"));
}

// R-7.2.2
#[test]
fn whole_structures_and_arrays() {
    let types = "TYPE S : STRUCT m : INT; END_STRUCT T : STRUCT m : INT; END_STRUCT END_TYPE ";
    let text = |statement: &str| {
        types.to_string()
            + &main_with("a, b : S; c : T; x, y : ARRAY[1..2] OF INT; z : ARRAY[0..1] OF INT; v : ARRAY[1..2] OF S;", statement)
    };
    accepted(&text("a := b; x := y; v[1] := a; v := v;"));
    for statement in [
        "a := c;",
        "x := z;",
        "a := x;",
        "x := 1;",
        "a := 1;",
        "v[1] := c;",
    ] {
        assert_eq!(errors(&text(statement)), [("E0401", 5)], "{statement}");
    }
}

// R-7.2.3
#[test]
fn instances_can_not_be_assigned() {
    refused_in(
        "a, b : TON; c : ARRAY[1..2] OF TON; x : INT;",
        "E0401",
        &["a := b;", "a := 1;", "c := c;", "c[1] := a;", "x := a;"],
    );
}

// R-7.2.4
#[test]
fn what_can_not_be_written() {
    let text = "TYPE S : STRUCT m : INT; END_STRUCT END_TYPE
VAR_GLOBAL CONSTANT k : INT := 1; END_VAR
FUNCTION_BLOCK B VAR_INPUT i : INT; s : S; a : ARRAY[1..2] OF INT; w : WORD; END_VAR
VAR_OUTPUT q : INT; o : S; END_VAR VAR v : INT; END_VAR VAR CONSTANT c : INT := 1; END_VAR
STATEMENT
END_FUNCTION_BLOCK
PROGRAM P VAR f : B; t : TON; x : INT; l AT %IW64 : INT; END_VAR
PROGRAM_STATEMENT
f(); t(); END_PROGRAM";
    let inside = |statement: &str| {
        text.replace("PROGRAM_STATEMENT", "")
            .replace("STATEMENT", statement)
    };
    let outside = |statement: &str| {
        text.replace("PROGRAM_STATEMENT", statement)
            .replace("STATEMENT", "")
    };
    accepted(&inside("q := i; o := s; o.m := 1; v := a[1];"));
    accepted(&outside(
        "f.i := 1; f.s.m := 2; f.a[1] := 3; f.w.3 := TRUE; t.PT := T#1s; x := f.q;",
    ));
    for statement in [
        "i := 1;",
        "s.m := 1;",
        "s := o;",
        "a[1] := 1;",
        "w.3 := TRUE;",
        "c := 1;",
        "k := 1;",
    ] {
        assert_eq!(errors(&inside(statement)), [("E0402", 5)], "{statement}");
    }
    for statement in [
        "f.q := 1;",
        "f.o.m := 1;",
        "t.Q := TRUE;",
        "t.ET := T#1s;",
        "k := 1;",
        "%IX0.0 := TRUE;",
        "%IW64 := 1;",
        "l := 1;",
    ] {
        assert_eq!(errors(&outside(statement)), [("E0402", 8)], "{statement}");
    }
    for statement in ["f.v := 1;", "f.c := 1;", "x := f.v;", "x := f.c;"] {
        assert_eq!(errors(&outside(statement)), [("E0412", 8)], "{statement}");
    }
}

// R-7.3.1, R-7.6.3
#[test]
fn conditions_are_boolean() {
    let variables = "i : INT; b : BOOL; w : WORD;";
    accepted_in(
        variables,
        &[
            "IF b THEN ELSIF i > 1 THEN END_IF;",
            "WHILE NOT b DO END_WHILE;",
            "REPEAT UNTIL w.1 END_REPEAT;",
        ],
    );
    refused_in(
        variables,
        "E0401",
        &[
            "IF i THEN END_IF;",
            "IF 1 THEN END_IF;",
            "IF b THEN ELSIF w THEN END_IF;",
            "WHILE i DO END_WHILE;",
            "REPEAT UNTIL i END_REPEAT;",
        ],
    );
}

// R-7.4.1
#[test]
fn the_selector_of_a_case() {
    let variables = "i : INT; b : BOOL; w : WORD; r : REAL; s : STRING; t : TIME; u : ULINT;";
    accepted_in(
        variables,
        &[
            "CASE i OF -1: ; 32767: ; END_CASE;",
            "CASE w OF 16#FF: ; END_CASE;",
            "CASE i + 1 OF 1: ; END_CASE;",
            "CASE u OF 18446744073709551615: ; END_CASE;",
        ],
    );
    refused_in(
        variables,
        "E0401",
        &[
            "CASE b OF END_CASE;",
            "CASE r OF END_CASE;",
            "CASE s OF END_CASE;",
            "CASE t OF END_CASE;",
        ],
    );
    // One error, also with labels.
    refused_in(
        variables,
        "E0401",
        &["CASE b OF 1: i := 1; 2: i := 2; END_CASE;"],
    );
}

// R-7.4.4
#[test]
fn a_value_is_in_one_label() {
    refused_in(
        "i : INT; w : WORD;",
        "E0409",
        &[
            "CASE i OF 1: ; 1: ; END_CASE;",
            "CASE i OF 1, 2, 1: ; END_CASE;",
            "CASE i OF 1..5: ; 3: ; END_CASE;",
            "CASE i OF 3: ; 1..5: ; END_CASE;",
            "CASE i OF 1..5: ; 5..9: ; END_CASE;",
            "CASE i OF 5..1: ; END_CASE;",
            "CASE w OF 16#0F: ; 15: ; END_CASE;",
        ],
    );
    accepted_in(
        "i : INT;",
        &["CASE i OF 1..5: ; 6, 0, -3..-1: ; 7..7: ; END_CASE;"],
    );
    let text = main_with(
        "i : INT;",
        "CASE i OF\n1..9: ;\n20: ;\n5: ;\n20: ;\nEND_CASE;",
    );
    let found = check(&text);
    assert_eq!(short(&found), [("E0409", 8), ("E0409", 9)]);
    assert!(found[0].message.contains("line 6"), "{}", found[0].message);
}

// R-7.4.5
#[test]
fn labels_of_an_enumeration() {
    let text = |labels: &str| {
        format!(
            "TYPE Mode : (Off, Auto, Test); Other : (Off, On); END_TYPE\n{}",
            main_with("m : Mode;", &format!("CASE m OF {labels} END_CASE;"))
        )
    };
    accepted(&text("Mode#Off, Mode.Auto: ; Mode#Test: ;"));
    for (labels, code) in [
        ("Auto: ;", "E0301"),
        ("Mode#Off..Mode#Test: ;", "E0401"),
        ("0: ;", "E0401"),
        ("Other#Off: ;", "E0401"),
        ("Mode#Off: ; Mode.Off: ;", "E0409"),
    ] {
        assert_eq!(errors(&text(labels)), [(code, 6)], "{labels}");
    }
}

// R-7.5.1
#[test]
fn the_variable_of_a_for() {
    let text = "TYPE S : STRUCT m : INT; END_STRUCT END_TYPE VAR_GLOBAL g : INT; END_VAR
FUNCTION F : INT VAR_INPUT i : INT; END_VAR VAR_OUTPUT q : INT; END_VAR VAR_IN_OUT io : INT; END_VAR
VAR a, b : INT; u : ULINT; r : REAL; w : WORD; s : S; x : ARRAY[1..2] OF INT; END_VAR VAR_TEMP t : SINT; END_VAR
VAR CONSTANT k : INT := 1; END_VAR
FOR NAME := 1 TO 3 DO END_FOR;
END_FUNCTION PROGRAM P VAR l AT %QW64 : INT; END_VAR
FOR LOCATED := 1 TO 3 DO END_FOR;
END_PROGRAM";
    let with = |name: &str, located: &str| {
        text.replace("NAME", name)
            .replace("FOR LOCATED := 1 TO 3 DO END_FOR;", located)
    };
    for name in ["a", "u", "t"] {
        accepted(&with(name, ""));
    }
    for name in [
        "i", "q", "io", "g", "k", "F", "r", "w", "s.m", "x[1]", "w.1",
    ] {
        assert_eq!(errors(&with(name, "")), [("E0413", 5)], "{name}");
    }
    assert_eq!(
        errors(&with("a", "FOR l := 1 TO 3 DO END_FOR;")),
        [("E0413", 7)]
    );
}

// R-7.5.2
#[test]
fn types_of_the_limits() {
    let variables = "i : INT; s : SINT; d : DINT; u : UINT; ul : ULINT; l : LINT; r : REAL;";
    accepted_in(
        variables,
        &[
            "FOR i := s TO s BY l DO END_FOR;",
            "FOR u := 10 TO 0 BY -1 DO END_FOR;",
            "FOR i := 0 TO 5 BY d DO END_FOR;",
            "FOR ul := 0 TO ul DO END_FOR;",
        ],
    );
    refused_in(
        variables,
        "E0401",
        &[
            "FOR i := d TO 5 DO END_FOR;",
            "FOR i := 0 TO d DO END_FOR;",
            "FOR i := 0 TO u DO END_FOR;",
            "FOR i := 0 TO 5 BY ul DO END_FOR;",
            "FOR i := 0 TO 5 BY r DO END_FOR;",
        ],
    );
    refused_in(
        variables,
        "E0404",
        &[
            "FOR u := -1 TO 5 DO END_FOR;",
            "FOR s := 0 TO 128 DO END_FOR;",
        ],
    );
}

// R-7.5.6
#[test]
fn a_step_of_zero() {
    refused_in(
        "i : INT;",
        "E0408",
        &[
            "FOR i := 0 TO 5 BY 0 DO END_FOR;",
            "FOR i := 0 TO 5 BY 3 - 3 DO END_FOR;",
            "FOR i := 0 TO 5 BY LINT#0 DO END_FOR;",
        ],
    );
    accepted_in("i, k : INT;", &["FOR i := 0 TO 5 BY k DO END_FOR;"]);
}

// R-7.5.7
#[test]
fn a_loop_only_reads_its_variable() {
    let text = |body: &str| {
        format!(
            "FUNCTION F : INT VAR_IN_OUT io : INT; END_VAR VAR_OUTPUT q : INT; END_VAR END_FUNCTION {}",
            main_with("i, k, x : INT;", &format!("FOR i := 1 TO 3 DO {body} END_FOR;"))
        )
    };
    accepted(&text(
        "k := i; F(io := k, q => x); FOR k := 1 TO i DO x := k + i; END_FOR;",
    ));
    for body in [
        "i := 5;",
        "IF k > 1 THEN i := i + 1; END_IF;",
        "F(io := i);",
        "F(io := k, q => i);",
        "FOR i := 1 TO 2 DO END_FOR;",
        "FOR k := 1 TO 2 DO i := 1; END_FOR;",
        "x := F(i);",
    ] {
        assert_eq!(errors(&text(body)), [("E0407", 5)], "{body}");
    }
    // Behind the loop it is a normal variable.
    accepted_in(
        "i : INT;",
        &["FOR i := 1 TO 3 DO END_FOR; i := 5; FOR i := 1 TO 3 DO END_FOR;"],
    );
}

// R-7.7.3
#[test]
fn exit_and_continue_need_a_loop() {
    refused_in(
        "b : BOOL; i : INT;",
        "E0206",
        &[
            "EXIT;",
            "CONTINUE;",
            "IF b THEN EXIT; END_IF;",
            "FOR i := 1 TO 2 DO END_FOR; EXIT;",
        ],
    );
    accepted_in(
        "b : BOOL; i : INT;",
        &[
            "FOR i := 1 TO 2 DO IF b THEN EXIT; END_IF; CONTINUE; END_FOR;",
            "WHILE b DO EXIT; END_WHILE;",
            "REPEAT CONTINUE; UNTIL b END_REPEAT;",
            "RETURN;",
        ],
    );
}
