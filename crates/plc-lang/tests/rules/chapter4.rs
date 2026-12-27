//! Types.

use plc_lang::v2::literal::Value;
use plc_lang::v2::types::{Start, Type};

use crate::support::*;

const PROGRAM: &str = "PROGRAM P END_PROGRAM";

fn declared(ty: &str) -> String {
    format!("PROGRAM P VAR\nx : {ty};\nEND_VAR END_PROGRAM")
}

// R-4.1.1
#[test]
fn ranges_of_the_elementary_types() {
    let size = |ty: &str| {
        let ty = plc_lang::v2::literal::elementary(ty).unwrap();
        ty.size() * 8
    };
    for (ty, bits, low, high) in [
        ("BYTE", 8, "0", "16#FF"),
        ("WORD", 16, "0", "16#FFFF"),
        ("DWORD", 32, "0", "16#FFFF_FFFF"),
        ("LWORD", 64, "0", "16#FFFF_FFFF_FFFF_FFFF"),
        ("SINT", 8, "-128", "127"),
        ("USINT", 8, "0", "255"),
        ("INT", 16, "-32768", "32767"),
        ("UINT", 16, "0", "65535"),
        ("DINT", 32, "-2147483648", "2147483647"),
        ("UDINT", 32, "0", "4294967295"),
        ("LINT", 64, "-9223372036854775808", "9223372036854775807"),
        ("ULINT", 64, "0", "18446744073709551615"),
    ] {
        assert_eq!(size(ty), bits, "{ty}");
        let variables = format!("x : {ty};");
        let (below, above) = (format!("x := {low} - 1;"), format!("x := {high} + 1;"));
        accepted_in(
            &variables,
            &[&format!("x := {low};"), &format!("x := {high};")],
        );
        refused_in(&variables, "E0404", &[&below, &above]);
    }
    accepted_in("b : BOOL;", &["b := TRUE; b := FALSE;"]);
    assert_eq!(
        (size("BOOL"), size("REAL"), size("LREAL"), size("TIME")),
        (8, 32, 64, 64)
    );
    let reals = "r : REAL; l : LREAL; t : TIME;";
    accepted_in(
        reals,
        &[
            "r := 3.4028234E38;",
            "l := 1.7976931348623157E308;",
            "t := T#-106751d;",
        ],
    );
    refused_in(reals, "E0404", &["r := 3.5E38;"]);
}

// R-4.2.1
#[test]
fn the_length_of_a_string() {
    for (ty, name) in [
        ("STRING", "STRING[80]"),
        ("STRING[1]", "STRING[1]"),
        ("STRING[254]", "STRING[254]"),
        ("STRING[2 * 4]", "STRING[8]"),
    ] {
        assert_eq!(type_of(&format!("x : {ty};"), "x"), name);
    }
    for ty in [
        "STRING[0]",
        "STRING[255]",
        "STRING[-1]",
        "STRING[99999999999]",
    ] {
        assert_eq!(errors(&declared(ty)), [("E0405", 2)], "{ty}");
    }
    assert_eq!(errors(&declared("STRING(20)")), [("E0201", 2)]);
    assert_eq!(errors(&declared("STRING['a']")), [("E0401", 2)]);
}

// R-4.2.3
#[test]
fn a_string_has_no_index() {
    refused_in(
        "s : STRING; b : BYTE;",
        "E0411",
        &["b := s[1];", "s[1] := 5;", "s := s[1];"],
    );
    let found = check(&main_with("s : STRING; b : BYTE;", "b := s[1];"));
    assert!(found[0].help.as_ref().unwrap().contains("MID"));
}

fn values(list: &str) -> Vec<(String, i16)> {
    let text = format!("TYPE Mode : ({list}); END_TYPE {PROGRAM}");
    let checked = plc_lang::v2::analyze(&[source("src/a.st", &text)]);
    assert_eq!(checked.diagnostics, [], "{list}");
    let text = main_with("x : Mode;", ";") + &text.replace(PROGRAM, "");
    let checked = plc_lang::v2::analyze(&[source("src/a.st", &text)]).checked;
    let Type::Enumeration(enumeration) = checked.types.get(checked.pous[0].variables[0].ty) else {
        panic!("an enumeration");
    };
    enumeration.values.clone()
}

// R-4.3.1
#[test]
fn numbers_of_an_enumeration() {
    for (list, numbers) in [
        ("A, B := 5, C", vec![("A", 0), ("B", 5), ("C", 6)]),
        ("A", vec![("A", 0)]),
        (
            "A := -3, B, C := 10 - 1",
            vec![("A", -3), ("B", -2), ("C", 9)],
        ),
        ("A := 5, B := 1, C", vec![("A", 5), ("B", 1), ("C", 2)]),
        ("A := 32767, B := -32768", vec![("A", 32767), ("B", -32768)]),
    ] {
        let numbers: Vec<_> = numbers
            .into_iter()
            .map(|(n, v)| (n.to_string(), v))
            .collect();
        assert_eq!(values(list), numbers, "{list}");
    }
}

// R-4.3.2
#[test]
fn an_enumeration_has_each_name_and_number_once() {
    for (list, code) in [
        ("A := 32768", "E0404"),
        ("A := -32769", "E0404"),
        ("A := 32767, B", "E0404"),
        ("A, B, a", "E0302"),
        ("A := 1, B := 1", "E0302"),
        ("A := 1, B := 0, C", "E0302"),
        ("A := 1.5", "E0401"),
        ("A := TRUE", "E0401"),
    ] {
        let text = format!("TYPE\nMode : ({list});\nEND_TYPE {PROGRAM}");
        assert_eq!(errors(&text), [(code, 2)], "{list}");
    }
}

const MODES: &str = "TYPE Mode : (Off, Auto); Other : (Off, On); END_TYPE\n";

/// A PROGRAM behind the enumerations. The statement is on line 6.
fn with_modes(variables: &str, statement: &str) -> String {
    MODES.to_string() + &main_with(variables, statement)
}

// R-4.3.3
#[test]
fn how_a_value_is_written() {
    accepted(&with_modes(
        "m : Mode;",
        "m := Mode#Auto; m := Mode.Auto; m := mode#AUTO;",
    ));
    for (statement, code) in [
        ("m := Auto;", "E0301"),
        ("m := Mode#Nix;", "E0301"),
        ("m := Mode.Nix;", "E0301"),
        ("m := Nix#Auto;", "E0301"),
        ("m := Mode #Auto;", "E0108"),
        ("m := Mode;", "E0401"),
    ] {
        let found = check(&with_modes("m : Mode;", statement));
        assert_eq!((found[0].code, found[0].line), (code, 6), "{statement}");
    }
    let found = check(&with_modes("m : Mode;", "m := Auto;"));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].help.as_deref(), Some("write Mode#Auto"));
    // A variable called `Mode` goes first.
    let variable = "Mode : Point; x : INT;";
    let text = format!(
        "TYPE Point : STRUCT Auto : INT; END_STRUCT END_TYPE {}",
        with_modes(variable, "x := Mode.Auto;")
    );
    accepted(&text);
}

// R-4.3.4
#[test]
fn the_start_value_of_an_enumeration() {
    let start = |list: &str| {
        let text =
            format!("TYPE Mode : {list}; END_TYPE PROGRAM P VAR x : Mode; END_VAR END_PROGRAM");
        let checked = plc_lang::v2::analyze(&[source("src/a.st", &text)]).checked;
        match checked.types.get(checked.pous[0].variables[0].ty) {
            Type::Enumeration(enumeration) => enumeration.start,
            _ => panic!("an enumeration"),
        }
    };
    assert_eq!(start("(A := 3, B)"), 3);
    assert_eq!(start("(A := 3, B) := b"), 4);
    let types = "TYPE Mode : (A := 3, B); Again : Mode := Mode#B; END_TYPE";
    assert_eq!(start_of(types, "x : Again"), Start::Value(Value::Int(4)));
    let wrong = format!("TYPE\nMode : (A, B) := C;\nEND_TYPE {PROGRAM}");
    assert_eq!(errors(&wrong), [("E0301", 2)]);
}

// R-4.3.5
#[test]
fn what_an_enumeration_can_do() {
    let variables = "m, n : Mode; o : Other; i : INT; b : BOOL;";
    accepted(&with_modes(
        variables,
        "m := n; b := m = n; b := m <> Mode#Off;",
    ));
    for statement in [
        "b := m < n;",
        "b := m >= Mode#Off;",
        "b := m = o;",
        "m := o;",
        "b := m = 1;",
        "m := 1;",
        "m := i;",
        "i := m;",
        "i := m + 1;",
        "m := Other#Off;",
        "b := m = i;",
        "b := NOT m;",
        "b := m AND n;",
        "m := -m;",
    ] {
        let found = check(&with_modes(variables, statement));
        assert_eq!(short(&found), [("E0401", 6)], "{statement}");
    }
}

// R-4.3.6
#[test]
fn the_number_of_an_enumeration() {
    let variables = "m : Mode; i : INT; d : DINT;";
    accepted(&with_modes(
        variables,
        "i := Mode_TO_INT(m); d := MODE_to_int(Mode#Auto) + d;",
    ));
    for (statement, code) in [
        ("m := INT_TO_Mode(i);", "E0501"),
        ("d := Mode_TO_DINT(m);", "E0501"),
        ("i := Mode_TO_INT(i);", "E0401"),
        ("i := Other_TO_INT(m);", "E0401"),
        ("i := Mode_TO_INT();", "E0506"),
    ] {
        let found = check(&with_modes(variables, statement));
        assert_eq!(short(&found), [(code, 6)], "{statement}");
    }
}

// R-4.4.1
#[test]
fn members_of_a_structure() {
    let structure =
        |members: &str| format!("TYPE S : STRUCT\n{members}\nEND_STRUCT END_TYPE {PROGRAM}");
    accepted(&structure("a, b : INT := 3; c : STRING; d : ARRAY[1..2] OF T; e : T := (x := 2); END_STRUCT T : STRUCT x : INT;"));
    assert_eq!(errors(&structure("a : TON;")), [("E0305", 2)]);
    assert_eq!(
        errors(&structure("a : ARRAY[1..2] OF CTU;")),
        [("E0305", 2)]
    );
    assert_eq!(errors(&structure("")), [("E0201", 1)]);
    assert_eq!(
        errors(&declared("STRUCT a : INT; END_STRUCT")),
        [("E0204", 2)]
    );
}

// R-4.4.2
#[test]
fn a_member_is_a_variable() {
    let types = "TYPE Drive : STRUCT Run, If1, Main : BOOL; Speed : INT; END_STRUCT END_TYPE\n";
    let text = |statement: &str| types.to_string() + &main_with("d : Drive; x : INT;", statement);
    accepted(&text(
        "d.Run := d.Main; d.speed := d.Speed + 1; x := d.SPEED;",
    ));
    for statement in [
        "d.Nix := 1;",
        "x := d.Nix;",
        "x := x.Speed;",
        "x := d.Speed.Run;",
    ] {
        assert_eq!(errors(&text(statement)), [("E0412", 6)], "{statement}");
    }
    let found = check(&text("d.Sped := 1;"));
    assert_eq!(found[0].help.as_deref(), Some("did you mean Speed?"));
}

// R-4.5.1
#[test]
fn bounds_of_an_array() {
    for (ty, name) in [
        ("ARRAY[1..3] OF INT", "ARRAY[1..3] OF INT"),
        ("ARRAY[-5..-5] OF INT", "ARRAY[-5..-5] OF INT"),
        ("ARRAY[2 - 3..INT#4] OF BOOL", "ARRAY[-1..4] OF BOOL"),
        (
            "ARRAY[2147483647..2147483647] OF INT",
            "ARRAY[2147483647..2147483647] OF INT",
        ),
    ] {
        let checked = plc_lang::v2::analyze(&[source("src/a.st", &declared(ty))]);
        assert_eq!(checked.diagnostics, [], "{ty}");
        let checked = checked.checked;
        assert_eq!(checked.types.name(checked.pous[0].variables[0].ty), name);
    }
    for ty in [
        "ARRAY[3..1] OF INT",
        "ARRAY[1..2147483648] OF INT",
        "ARRAY[-2147483649..1] OF INT",
    ] {
        assert_eq!(errors(&declared(ty)), [("E0405", 2)], "{ty}");
    }
    assert_eq!(errors(&declared("ARRAY[1..2.5] OF INT")), [("E0401", 2)]);
    assert_eq!(errors(&declared("ARRAY[10] OF INT")), [("E0201", 2)]);
}

// R-4.5.2
#[test]
fn dimensions() {
    let variables =
        "a : ARRAY[1..2, 0..9] OF INT; n : ARRAY[1..2] OF ARRAY[0..9] OF INT; i, x : INT;";
    accepted_in(
        variables,
        &[
            "a[i, 3] := x;",
            "x := n[i][3];",
            "n[1] := n[2];",
            "a[1, 0] := a[2, 9];",
        ],
    );
    refused_in(
        variables,
        "E0411",
        &[
            "x := a[i][3];",
            "x := n[i, 3];",
            "x := a[1];",
            "x := a[1, 2, 3];",
            "x := i[1];",
            "x := n[1][2][3];",
        ],
    );
    accepted(&declared(
        "ARRAY[1..2, 1..2, 1..2, 1..2, 1..2, 1..2] OF INT",
    ));
    assert_eq!(
        errors(&declared(
            "ARRAY[1..2, 1..2, 1..2, 1..2, 1..2, 1..2, 1..2] OF INT"
        )),
        [("E0405", 2)]
    );
}

// R-4.5.3
#[test]
fn an_index() {
    let variables = "a : ARRAY[1..10] OF INT; m : ARRAY[0..1, -2..2] OF INT; x : INT; u : UINT; l : LINT; q : ULINT; r : REAL; b : BOOL; w : WORD;";
    accepted_in(
        variables,
        &[
            "x := a[1];",
            "x := a[10];",
            "x := a[x + 20];",
            "x := a[u];",
            "x := a[l];",
            "x := a[a[x]];",
            "x := m[1, -2];",
        ],
    );
    refused_in(
        variables,
        "E0404",
        &[
            "x := a[0];",
            "x := a[11];",
            "x := a[5 * 3];",
            "a[-1] := 1;",
            "x := m[2, 0];",
            "x := m[0, 3];",
            "x := a[UINT#11];",
        ],
    );
    refused_in(
        variables,
        "E0401",
        &[
            "x := a[q];",
            "x := a[r];",
            "x := a[b];",
            "x := a[w];",
            "x := a[1.0];",
            "x := a['a'];",
        ],
    );
}

// R-4.6.1
#[test]
fn another_name_is_the_same_type() {
    accepted(
        "TYPE Speed : REAL; Fast : Speed; END_TYPE
        FUNCTION Double VAR_IN_OUT x : REAL; END_VAR x := x * 2.0; END_FUNCTION
        PROGRAM P VAR a : Speed; b : REAL; c : ARRAY[1..2] OF Fast; d : ARRAY[1..2] OF REAL; END_VAR
        a := b; b := a; c := d; Double(a); Double(c[1]); END_PROGRAM",
    );
}

// R-4.6.2
#[test]
fn when_types_are_the_same() {
    let text = |a: &str, b: &str| {
        format!(
            "TYPE S : STRUCT x : INT; END_STRUCT T : STRUCT x : INT; END_STRUCT M : (A, B); N : (A, B); END_TYPE
            FUNCTION_BLOCK C END_FUNCTION_BLOCK FUNCTION_BLOCK D END_FUNCTION_BLOCK
            FUNCTION F VAR_IN_OUT p : {a}; END_VAR END_FUNCTION
            VAR_GLOBAL v : {b}; END_VAR PROGRAM P\nF(v);\nEND_PROGRAM"
        )
    };
    let types = [
        "ARRAY[1..2] OF INT",
        "ARRAY[0..1] OF INT",
        "ARRAY[1..3] OF INT",
        "ARRAY[1..2] OF UINT",
        "ARRAY[1..2, 1..1] OF INT",
        "ARRAY[1..2] OF STRING[5]",
        "ARRAY[1..2] OF STRING[6]",
        "STRING[5]",
        "STRING[6]",
        "S",
        "T",
        "M",
        "N",
        "C",
        "D",
        "TON",
        "TOF",
        "INT",
        "DINT",
        "WORD",
    ];
    for (i, a) in types.iter().enumerate() {
        for (j, b) in types.iter().enumerate() {
            let expected = if i == j { vec![] } else { vec![("E0509", 5)] };
            assert_eq!(errors(&text(a, b)), expected, "{a} and {b}");
        }
    }
}

// R-4.6.3
#[test]
fn where_an_instance_can_be() {
    let block = "FUNCTION_BLOCK B END_FUNCTION_BLOCK";
    for ty in ["TON", "B", "ARRAY[1..2] OF B"] {
        let place = |text: &str| format!("{block} {} ", text.replace("TYPE_", ty));
        for good in [
            "PROGRAM P VAR\nx : TYPE_; END_VAR END_PROGRAM",
            "FUNCTION_BLOCK C VAR\nx : TYPE_; END_VAR END_FUNCTION_BLOCK PROGRAM P END_PROGRAM",
            "VAR_GLOBAL\nx : TYPE_; END_VAR PROGRAM P VAR_EXTERNAL x : TYPE_; END_VAR END_PROGRAM",
        ] {
            assert_eq!(errors(&place(good)), [("W0102", 2)], "{good}");
        }
        accepted(&place(
            "FUNCTION F VAR_IN_OUT x : TYPE_; END_VAR END_FUNCTION PROGRAM P END_PROGRAM",
        ));
        for bad in [
            "PROGRAM P VAR_TEMP\nx : TYPE_; END_VAR END_PROGRAM",
            "PROGRAM P VAR CONSTANT\nx : TYPE_; END_VAR END_PROGRAM",
            "FUNCTION F VAR\nx : TYPE_; END_VAR END_FUNCTION PROGRAM P END_PROGRAM",
            "FUNCTION F VAR_INPUT\nx : TYPE_; END_VAR END_FUNCTION PROGRAM P END_PROGRAM",
            "FUNCTION_BLOCK F VAR_INPUT\nx : TYPE_; END_VAR END_FUNCTION_BLOCK PROGRAM P END_PROGRAM",
            "FUNCTION_BLOCK F VAR_OUTPUT\nx : TYPE_; END_VAR END_FUNCTION_BLOCK PROGRAM P END_PROGRAM",
            "TYPE S : STRUCT\nx : TYPE_; END_STRUCT END_TYPE PROGRAM P END_PROGRAM",
            "FUNCTION F :\nTYPE_ END_FUNCTION PROGRAM P END_PROGRAM",
        ] {
            assert_eq!(errors(&place(bad)), [("E0305", 2)], "{bad} {ty}");
        }
    }
    refused_in(
        "a, b : TON; x : ARRAY[1..2] OF TON; y : ARRAY[1..2] OF TON;",
        "E0401",
        &["a := b;", "x := y;", "x[1] := a;", "a := x[1];"],
    );
}

#[test]
fn unknown_types() {
    for (ty, help) in [
        ("Nix", None),
        ("INTT", Some("did you mean INT?")),
        ("BIT", Some("use BOOL")),
        ("S5TIME", Some("use TIME")),
    ] {
        let found = check(&declared(ty));
        assert_eq!(short(&found), [("E0305", 2)], "{ty}");
        assert_eq!(found[0].help.as_deref(), help, "{ty}");
    }
    let other = format!("VAR_GLOBAL g : INT; END_VAR FUNCTION F VAR\nx : g; y : P; z : F; END_VAR END_FUNCTION {PROGRAM}");
    assert_eq!(errors(&other), [("E0305", 2), ("E0305", 2), ("E0305", 2)]);
}

#[test]
fn a_variable_that_is_too_large() {
    accepted(&declared("ARRAY[1..16777216] OF BYTE"));
    for ty in [
        "ARRAY[1..16777217] OF BYTE",
        "ARRAY[1..8388609] OF INT",
        "ARRAY[-2147483648..2147483647, -2147483648..2147483647, -2147483648..2147483647] OF LREAL",
    ] {
        assert_eq!(errors(&declared(ty)), [("E0603", 2)], "{ty}");
    }
}
