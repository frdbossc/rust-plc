//! Variables.

use plc_lang::literal::Value;
use plc_lang::types::Start;

use crate::support::*;

const PROGRAM: &str = "PROGRAM P END_PROGRAM";

/// The start of a POU of each kind, with its end.
const POUS: [(&str, &str, &str); 3] = [
    ("PROGRAM", "PROGRAM This_One", "END_PROGRAM"),
    (
        "FUNCTION_BLOCK",
        "FUNCTION_BLOCK This_One",
        "END_FUNCTION_BLOCK PROGRAM P END_PROGRAM",
    ),
    (
        "FUNCTION",
        "FUNCTION This_One",
        "END_FUNCTION PROGRAM P END_PROGRAM",
    ),
];

fn in_pou(pou: usize, section: &str) -> String {
    let (_, start, end) = POUS[pou];
    format!("VAR_GLOBAL g : INT; END_VAR VAR_GLOBAL CONSTANT k : INT := 1; END_VAR\n{start}\n{section}\n{end}")
}

// R-3.1.1
#[test]
fn which_section_stands_where() {
    for (section, allowed) in [
        ("VAR", [true, true, true]),
        ("VAR_TEMP", [true, true, true]),
        ("VAR_INPUT", [false, true, true]),
        ("VAR_OUTPUT", [false, true, true]),
        ("VAR_IN_OUT", [false, true, true]),
        ("VAR_EXTERNAL", [true, true, true]),
        ("VAR_GLOBAL", [false, false, false]),
    ] {
        for (pou, allowed) in allowed.into_iter().enumerate() {
            let text = in_pou(pou, &format!("{section} g : INT; END_VAR"));
            // `g` hides the global variable, except as VAR_EXTERNAL.
            let found: Vec<_> = errors(&text)
                .into_iter()
                .filter(|e| e.0 != "W0101")
                .collect();
            let expected = if allowed { vec![] } else { vec![("E0309", 3)] };
            assert_eq!(found, expected, "{section} in {}", POUS[pou].0);
        }
        let outside = format!("{PROGRAM}\n{section} x : INT; END_VAR");
        let expected = if section == "VAR_GLOBAL" {
            vec![]
        } else {
            vec![("E0309", 2)]
        };
        assert_eq!(errors(&outside), expected, "{section} outside");
    }
}

// R-3.1.2
#[test]
fn constant_and_retain() {
    let program = 0;
    let function = 2;
    for (section, pou, ok) in [
        ("VAR CONSTANT x : INT := 1; END_VAR", 0, true),
        ("VAR CONSTANT x : INT := 1; END_VAR", 1, true),
        ("VAR CONSTANT x : INT := 1; END_VAR", 2, true),
        ("VAR_EXTERNAL CONSTANT k : INT; END_VAR", 0, true),
        ("VAR RETAIN x : INT; END_VAR", 0, true),
        ("VAR RETAIN x : INT; END_VAR", 1, true),
        ("VAR RETAIN x : INT; END_VAR", function, false),
        ("VAR_TEMP RETAIN x : INT; END_VAR", 1, false),
        ("VAR_INPUT RETAIN x : INT; END_VAR", 1, false),
        ("VAR_OUTPUT RETAIN x : INT; END_VAR", 1, false),
        ("VAR_IN_OUT RETAIN x : INT; END_VAR", 1, false),
        ("VAR_EXTERNAL RETAIN g : INT; END_VAR", program, false),
        ("VAR_TEMP CONSTANT x : INT := 1; END_VAR", 1, false),
        ("VAR_INPUT CONSTANT x : INT := 1; END_VAR", 1, false),
        ("VAR CONSTANT RETAIN x : INT := 1; END_VAR", 0, false),
        ("VAR RETAIN CONSTANT x : INT := 1; END_VAR", 0, false),
    ] {
        let expected = if ok { vec![] } else { vec![("E0309", 3)] };
        assert_eq!(errors(&in_pou(pou, section)), expected, "{section}");
    }
    for (section, ok) in [
        ("VAR_GLOBAL CONSTANT x : INT := 1; END_VAR", true),
        ("VAR_GLOBAL RETAIN x : INT; END_VAR", true),
        ("VAR_GLOBAL CONSTANT RETAIN x : INT := 1; END_VAR", false),
    ] {
        let expected = if ok { vec![] } else { vec![("E0309", 2)] };
        assert_eq!(
            errors(&format!("{PROGRAM}\n{section}")),
            expected,
            "{section}"
        );
    }
}

// R-3.1.4
#[test]
fn several_names_in_one_declaration() {
    let text = format!("VAR_GLOBAL a, b : INT := 5; END_VAR {PROGRAM}");
    let checked = plc_lang::analyze(&[source("src/a.st", &text)]).checked;
    let found: Vec<_> = checked
        .globals
        .iter()
        .map(|v| (v.name.as_str(), checked.types.name(v.ty), v.start.clone()))
        .collect();
    let five = Start::Value(Value::Int(5));
    assert_eq!(
        found,
        [("a", "INT".into(), five.clone()), ("b", "INT".into(), five)]
    );
    // A mistake in the type or value is one error.
    let wrong = format!("VAR_GLOBAL\na, b, c : INT := 5.5;\nd, e : Nix;\nEND_VAR {PROGRAM}");
    assert_eq!(errors(&wrong), [("E0401", 2), ("E0305", 3)]);
}

// R-3.1.5
#[test]
fn a_name_occurs_once_in_a_pou() {
    for text in [
        "FUNCTION_BLOCK B VAR x : INT;\nX : INT; END_VAR END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B VAR x : INT; END_VAR VAR_INPUT\nx : REAL; END_VAR END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B VAR_TEMP x,\nx : INT; END_VAR END_FUNCTION_BLOCK",
        "FUNCTION_BLOCK B VAR\nb : INT; END_VAR END_FUNCTION_BLOCK",
        "FUNCTION F : INT VAR\nF : INT; END_VAR END_FUNCTION",
        "FUNCTION F VAR\nf : INT; END_VAR END_FUNCTION",
        "VAR_GLOBAL g : INT; END_VAR FUNCTION F VAR_EXTERNAL g : INT; END_VAR VAR\ng : INT; END_VAR END_FUNCTION",
        "TYPE S : STRUCT a : INT;\nA : INT; END_STRUCT END_TYPE",
    ] {
        assert_eq!(errors(&format!("{text} {PROGRAM}")), [("E0302", 2)], "{text}");
    }
    assert_eq!(
        errors("PROGRAM Main VAR\nmain : INT; END_VAR END_PROGRAM"),
        [("E0302", 2)]
    );
}

// R-3.1.6
#[test]
fn global_variables_and_var_external() {
    let globals = "VAR_GLOBAL g : INT; END_VAR VAR_GLOBAL CONSTANT k : INT := 1; END_VAR TYPE T : INT; END_TYPE\n";
    let with = |section: &str| format!("{globals}PROGRAM P\n{section}\ng := k; END_PROGRAM");
    accepted(&with(""));
    accepted(&with(
        "VAR_EXTERNAL g : INT; END_VAR VAR_EXTERNAL CONSTANT k : INT; END_VAR",
    ));
    accepted(&with("VAR_EXTERNAL G : T; END_VAR"));
    for section in [
        "VAR_EXTERNAL nothing : INT; END_VAR",
        "VAR_EXTERNAL g : DINT; END_VAR",
        "VAR_EXTERNAL k : INT; END_VAR",
        "VAR_EXTERNAL CONSTANT g : INT; END_VAR",
        "VAR_EXTERNAL T : INT; END_VAR",
    ] {
        assert_eq!(errors(&with(section)), [("E0310", 3)], "{section}");
    }
    // One error, also when it is used.
    let text = "PROGRAM P VAR_EXTERNAL\nx : INT; END_VAR x := x + 1; END_PROGRAM";
    assert_eq!(errors(text), [("E0310", 2)]);
}

// R-3.1.7
#[test]
fn a_local_name_hides_a_global_variable() {
    for section in ["VAR", "VAR_INPUT", "VAR_OUTPUT", "VAR_IN_OUT", "VAR_TEMP"] {
        let text = format!("VAR_GLOBAL x : BOOL; END_VAR FUNCTION F {section}\nX : INT; END_VAR\nX := X; END_FUNCTION {PROGRAM}");
        let mut expected = vec![("W0101", 2)];
        if section == "VAR_INPUT" {
            expected.push(("E0402", 3));
        }
        assert_eq!(errors(&text), expected, "{section}");
    }
    let text = "VAR_GLOBAL x : BOOL; END_VAR PROGRAM P VAR CONSTANT\nx : INT := 1; END_VAR VAR y : INT; END_VAR y := x; END_PROGRAM";
    assert_eq!(errors(text), [("W0101", 2)]);
}

// R-3.1.8
#[test]
fn a_local_name_may_be_that_of_a_type_or_pou() {
    accepted(
        "TYPE Speed : INT; END_TYPE
        TYPE Mode : (A, B); END_TYPE
        FUNCTION Up : INT VAR_INPUT a : INT; END_VAR Up := a + 1; END_FUNCTION
        PROGRAM P
        VAR Speed : Speed; Up : INT; Mode : Mode; other : Speed; END_VAR
        Speed := other;
        Up := Up(Up);
        Mode := Mode#B;
        END_PROGRAM",
    );
}

// R-3.2.1
#[test]
fn constants_never_change() {
    let types = "TYPE Speed : REAL := 1.5; Plain : REAL; Mode : (A, B) := B; S : STRUCT m : INT; END_STRUCT; END_TYPE\n";
    let with = |declaration: &str, statement: &str| {
        format!("{types}PROGRAM P VAR CONSTANT\n{declaration}\nEND_VAR VAR x : INT; END_VAR\n{statement}\nEND_PROGRAM")
    };
    for (declaration, statement) in [
        ("c : INT := 1;", "c := 2;"),
        ("c : ARRAY[1..2] OF INT := [1, 2];", "c[1] := 2;"),
        ("c : ARRAY[1..2] OF INT := [1, 2];", "c[x] := 2;"),
        ("c : S := (m := 1);", "c.m := 2;"),
        ("c : WORD := 1;", "c.3 := TRUE;"),
    ] {
        accepted(&with(declaration, ";"));
        assert_eq!(
            errors(&with(declaration, statement)),
            [("E0402", 5)],
            "{statement}"
        );
    }
    for declaration in [
        "c : INT;",
        "c : Plain;",
        "c : S;",
        "c : ARRAY[1..2] OF INT;",
    ] {
        assert_eq!(
            errors(&with(declaration, "")),
            [("E0403", 3)],
            "{declaration}"
        );
    }
    accepted(&with("c : Speed; d : Mode;", ""));
}

// R-3.2.2
#[test]
fn what_a_constant_expression_can_be() {
    let types = "TYPE Mode : (Off, Auto := 3); END_TYPE
        FUNCTION F : INT END_FUNCTION
        VAR_GLOBAL CONSTANT k : INT := 2; text : STRING := 'ab'; m : Mode := Mode#Auto; row : ARRAY[1..2] OF INT := [1, 2]; END_VAR
        VAR_GLOBAL g : INT; END_VAR\n";
    let with =
        |declaration: &str| format!("{types}PROGRAM P VAR\n{declaration}\nEND_VAR END_PROGRAM");
    for declaration in [
        "x : INT := (k + 1) * -k ;",
        "x : BOOL := NOT (k > 1) OR TRUE;",
        "x : Mode := m;",
        "x : STRING := text;",
        "x : ARRAY[k..k * 2] OF STRING[k + 3];",
        "x : TIME := T#5s * k;",
        "x : BOOL := m = Mode#Off;",
    ] {
        accepted(&with(declaration));
    }
    for declaration in [
        "x : INT := g;",
        "x : INT := F();",
        "x : INT := ABS(1);",
        "x : INT := DINT_TO_INT(1);",
        "x : INT := row[1];",
        "x : WORD := %IW64;",
        "x : ARRAY[1..g] OF INT;",
        "x : STRING[g];",
        "x : INT := k + g;",
    ] {
        assert_eq!(errors(&with(declaration)), [("E0403", 6)], "{declaration}");
    }
    let labels =
        |label: &str| format!("{types}PROGRAM P CASE g OF\n{label}: ;\nEND_CASE; END_PROGRAM");
    accepted(&labels("k + 1"));
    assert_eq!(errors(&labels("g")), [("E0403", 6)]);
    let number = format!("{types}TYPE\nE : (A := g);\nEND_TYPE {PROGRAM}");
    assert_eq!(errors(&number), [("E0403", 6)]);
}

// R-3.2.3
#[test]
fn a_constant_does_not_wrap_around() {
    let with =
        |declaration: &str| format!("PROGRAM P VAR CONSTANT\n{declaration}\nEND_VAR END_PROGRAM");
    for declaration in [
        "c : INT := INT#32767 + INT#1;",
        "c : INT := -INT#-32768;",
        "c : USINT := USINT#0 - 1;",
        "c : LREAL := LREAL#1.0 / LREAL#0.0;",
        "c : REAL := REAL#3.0E38 * 10.0;",
        "c : LREAL := LREAL#-1.0 ** 0.5;",
        "c : TIME := T#106751d * 2;",
        "c : DINT := INT#200 * INT#200;",
    ] {
        assert_eq!(errors(&with(declaration)), [("E0404", 2)], "{declaration}");
    }
    assert_eq!(errors(&with("c : INT := INT#1 / 0;")), [("E0410", 2)]);
    // In a statement the same calculation wraps around, so it is no error.
    accepted_in(
        "x : INT;",
        &["x := INT#32767 + INT#1;", "x := -INT#-32768;"],
    );
}

// R-3.2.4
#[test]
fn constants_in_any_order() {
    let with = |a: &str, b: &str, c: &str| {
        format!("VAR_GLOBAL CONSTANT\na : INT := {a};\nb : INT := {b};\nc : INT := {c};\nEND_VAR {PROGRAM}")
    };
    accepted(&with("b + 1", "c * 2", "3"));
    assert_eq!(errors(&with("b", "c", "a")), [("E0308", 4)]);
    assert_eq!(errors(&with("a", "1", "1")), [("E0308", 2)]);
    let local = "PROGRAM P VAR x : ARRAY[1..n] OF INT; END_VAR VAR CONSTANT n : INT := m; m : INT := 4; END_VAR x[4] := 1; END_PROGRAM";
    accepted(local);
}

// R-3.2.5
#[test]
fn an_instance_is_no_constant() {
    for ty in ["TON", "ARRAY[1..2] OF TON"] {
        let text = format!("PROGRAM P VAR CONSTANT\nc : {ty};\nEND_VAR END_PROGRAM");
        assert_eq!(errors(&text), [("E0305", 2)], "{ty}");
    }
    accepted("PROGRAM P VAR CONSTANT c : STRING := 'x'; a : ARRAY[1..2] OF INT := [1, 2]; END_VAR END_PROGRAM");
}

// R-3.3.2
#[test]
fn start_values_convert_like_an_assignment() {
    let with = |declaration: &str| format!("PROGRAM P VAR\n{declaration}\nEND_VAR END_PROGRAM");
    for declaration in [
        "r : REAL := 5;",
        "d : DINT := INT#5;",
        "s : STRING[2] := 'ab';",
        "w : WORD := 5;",
    ] {
        accepted(&with(declaration));
    }
    for declaration in [
        "i : INT := 5.0;",
        "i : INT := DINT#5;",
        "b : BOOL := 1;",
        "t : TIME := 5;",
        "w : WORD := INT#5;",
    ] {
        assert_eq!(errors(&with(declaration)), [("E0401", 2)], "{declaration}");
    }
    assert_eq!(errors(&with("i : INT := 40000;")), [("E0404", 2)]);
}

const TYPES: &str = "TYPE Drive : STRUCT Run : BOOL := TRUE; Actual : Speed; Row : ARRAY[1..2] OF INT; END_STRUCT; Speed : REAL := 1.5; END_TYPE";

fn int(value: i128) -> Start {
    Start::Value(Value::Int(value))
}

// R-3.3.3, R-3.3.4
#[test]
fn start_values_of_arrays() {
    let list = |items: &[(u32, Start)]| Start::List(items.to_vec().into());
    let real = |value| Start::Value(Value::Real(value));
    for (declaration, start) in [
        (
            "x : ARRAY[1..5] OF INT := [1, 3(0), 2]",
            list(&[(1, int(1)), (3, int(0)), (1, int(2))]),
        ),
        ("x : ARRAY[1..3] OF INT := [7]", list(&[(1, int(7))])),
        (
            "x : ARRAY[1..3] OF Speed := [2.0]",
            list(&[(1, real(2.0)), (2, real(1.5))]),
        ),
        ("x : ARRAY[1..3] OF Speed", list(&[(3, real(1.5))])),
        ("x : Speed", real(1.5)),
        ("x : INT", Start::Default),
        (
            "x : ARRAY[0..1, 1..2] OF INT := [1, 2, 3, 4]",
            list(&[(1, int(1)), (1, int(2)), (1, int(3)), (1, int(4))]),
        ),
        (
            "x : ARRAY[1..1000000] OF INT := [1000000(3)]",
            list(&[(1_000_000, int(3))]),
        ),
    ] {
        assert_eq!(start_of(TYPES, declaration), start, "{declaration}");
    }
}

// R-3.3.5, R-3.3.6
#[test]
fn start_values_of_structures_and_instances() {
    let members = |items: &[(u32, Start)]| Start::Members(items.to_vec().into());
    assert_eq!(
        start_of(TYPES, "x : Drive := (Actual := 2.0, run := FALSE)"),
        members(&[
            (1, Start::Value(Value::Real(2.0))),
            (0, Start::Value(Value::Bool(false)))
        ])
    );
    assert_eq!(start_of(TYPES, "x : Drive"), Start::Default);
    let inner = Start::List([(1, int(4))].into());
    assert_eq!(
        start_of(TYPES, "x : Drive := (Row := [4])"),
        members(&[(2, inner)])
    );
    let text = format!("VAR_GLOBAL\nt : TON := (PT := T#5s);\nEND_VAR {PROGRAM}");
    assert_eq!(errors(&text), [("W0102", 2)]);
}

#[test]
fn start_values_that_do_not_fit() {
    let block = "FUNCTION_BLOCK B VAR_INPUT i : INT; END_VAR VAR_OUTPUT q : INT; END_VAR VAR v : INT; END_VAR END_FUNCTION_BLOCK";
    for (declaration, code) in [
        ("x : ARRAY[1..2] OF INT := [1, 2, 3];", "E0406"),
        ("x : ARRAY[1..2] OF INT := [3(1)];", "E0406"),
        ("x : ARRAY[1..2] OF INT := [2000000000(1)];", "E0406"),
        ("x : ARRAY[1..2] OF INT := [0(1)];", "E0404"),
        ("x : ARRAY[1..2] OF INT := 5;", "E0406"),
        ("x : ARRAY[1..2] OF INT := [1.5];", "E0401"),
        ("x : INT := [1];", "E0406"),
        ("x : INT := (A := 1);", "E0406"),
        ("x : Drive := 5;", "E0406"),
        ("x : Drive := (Nix := 1);", "E0412"),
        ("x : Drive := (Run := TRUE, RUN := TRUE);", "E0406"),
        ("x : Drive := (Run := 1);", "E0401"),
        ("x : TON := (ET := T#1s);", "E0412"),
        ("x : TON := (Q := TRUE);", "E0412"),
        ("x : TON := T#1s;", "E0406"),
        ("x : B := (q := 1);", "E0412"),
        ("x : B := (v := 1);", "E0412"),
    ] {
        let text = format!("{TYPES} {block} PROGRAM P VAR\n{declaration}\nEND_VAR END_PROGRAM");
        assert_eq!(errors(&text), [(code, 2)], "{declaration}");
    }
}

// R-3.3.7
#[test]
fn lists_and_names_nest_and_stand_only_in_declarations() {
    let list = Start::List(
        [
            (
                1,
                Start::Members([(0, Start::Value(Value::Bool(true)))].into()),
            ),
            (
                1,
                Start::Members([(1, Start::Value(Value::Real(3.0)))].into()),
            ),
        ]
        .into(),
    );
    let declaration = "x : ARRAY[1..2] OF Drive := [(Run := TRUE), (Actual := 3.0)]";
    assert_eq!(start_of(TYPES, declaration), list);
    refused_in(
        "a : ARRAY[1..2] OF INT;",
        "E0201",
        &["a := [1, 2];", "a := (Run := TRUE);"],
    );
}

// R-3.3.9
#[test]
fn variables_of_someone_else_have_no_start_value() {
    let globals = "VAR_GLOBAL g : INT; END_VAR";
    for text in [
        "FUNCTION F VAR_IN_OUT\nx : INT := 1; END_VAR END_FUNCTION PROGRAM P END_PROGRAM",
        "PROGRAM P VAR_EXTERNAL\ng : INT := 1; END_VAR END_PROGRAM",
        "PROGRAM P VAR\nx AT %QX0.0 : BOOL := TRUE; END_VAR END_PROGRAM",
        "PROGRAM P END_PROGRAM VAR_GLOBAL\nx AT %IX0.0 : BOOL := TRUE; END_VAR",
    ] {
        assert_eq!(
            errors(&format!("{globals} {text}")),
            [("E0309", 2)],
            "{text}"
        );
    }
}

// R-3.3.10
#[test]
fn a_start_value_that_is_cut_gives_a_warning() {
    let block = "FUNCTION_BLOCK B VAR_INPUT s : STRING[2]; END_VAR END_FUNCTION_BLOCK";
    let long = "abcde";
    for (declaration, room) in [
        ("VAR_GLOBAL\nx : STRING[3] := 'abcde'; END_VAR", 3),
        ("VAR_GLOBAL CONSTANT\nx : STRING[3] := 'abcde'; END_VAR", 3),
        ("VAR_GLOBAL\nx, y : STRING[3] := 'abcde'; END_VAR", 3),
        ("VAR_GLOBAL\nx : STRING[4] := Long; END_VAR", 4),
        (
            "VAR_GLOBAL\nx : ARRAY[1..3] OF STRING[4] := ['a', 2('abcde')]; END_VAR",
            4,
        ),
        ("TYPE\nT : STRING[4] := 'abcde'; END_TYPE", 4),
        (
            "TYPE\nT : STRUCT s : STRING[4] := 'abcde'; END_STRUCT; END_TYPE",
            4,
        ),
        (
            "FUNCTION_BLOCK C VAR\nb : B := (s := 'abcde'); END_VAR b(); END_FUNCTION_BLOCK",
            2,
        ),
        (
            "FUNCTION F VAR_INPUT\ns : STRING[1] := 'abcde'; END_VAR END_FUNCTION",
            1,
        ),
    ] {
        let globals = format!("VAR_GLOBAL CONSTANT Long : STRING[9] := '{long}'; END_VAR");
        let found = check(&format!("{globals} {block} {declaration} {PROGRAM}"));
        assert_eq!(short(&found), [("W0103", 2)], "{declaration}");
        let text = format!("has 5 characters and STRING[{room}] holds {room}");
        assert!(found[0].message.contains(&text), "{}", found[0].message);
        assert_eq!(found[0].help.as_deref(), Some("declare STRING[5]"));
    }
    for fits in ["x : STRING[5] := 'abcde'", "x : STRING[3] := Short"] {
        let globals = "VAR_GLOBAL CONSTANT Short : STRING := 'abc'; END_VAR";
        accepted(&format!("{globals} VAR_GLOBAL {fits}; END_VAR {PROGRAM}"));
    }
}

// R-3.4.2
#[test]
fn an_instance_is_not_temporary() {
    for text in [
        "PROGRAM P VAR_TEMP\nt : TON; END_VAR END_PROGRAM",
        "FUNCTION F VAR\nt : TON; END_VAR END_FUNCTION PROGRAM P END_PROGRAM",
        "FUNCTION F VAR_TEMP\nt : ARRAY[1..2] OF TON; END_VAR END_FUNCTION PROGRAM P END_PROGRAM",
    ] {
        assert_eq!(errors(text), [("E0305", 2)], "{text}");
    }
}

// R-3.7.2
#[test]
fn where_at_can_stand() {
    accepted("VAR_GLOBAL a AT %IX0.0 : BOOL; END_VAR PROGRAM P VAR b AT %QW64 : INT; END_VAR END_PROGRAM");
    for text in [
        "PROGRAM P VAR_TEMP\nx AT %IX0.0 : BOOL; END_VAR END_PROGRAM",
        "PROGRAM P VAR RETAIN\nx AT %QX0.0 : BOOL; END_VAR END_PROGRAM",
        "PROGRAM P VAR CONSTANT\nx AT %QX0.0 : BOOL; END_VAR END_PROGRAM",
        "PROGRAM P VAR\na, b AT %IX0.0 : BOOL; END_VAR END_PROGRAM",
        "FUNCTION_BLOCK B VAR\nx AT %IX0.0 : BOOL; END_VAR END_FUNCTION_BLOCK PROGRAM P END_PROGRAM",
        "FUNCTION F VAR_INPUT\nx AT %IX0.0 : BOOL; END_VAR END_FUNCTION PROGRAM P END_PROGRAM",
        "TYPE S : STRUCT\nx AT %IX0.0 : BOOL; END_STRUCT END_TYPE PROGRAM P END_PROGRAM",
    ] {
        let found: Vec<_> = errors(text).into_iter().filter(|e| e.0 != "E0403").collect();
        assert_eq!(found, [("E0311", 2)], "{text}");
    }
}

// R-3.7.3
#[test]
fn types_for_an_address() {
    let all = [
        "BOOL",
        "BYTE",
        "SINT",
        "USINT",
        "WORD",
        "INT",
        "UINT",
        "DWORD",
        "DINT",
        "UDINT",
        "REAL",
        "LWORD",
        "LINT",
        "ULINT",
        "LREAL",
        "TIME",
        "STRING",
        "ARRAY[0..1] OF BYTE",
        "TON",
    ];
    for (address, types) in [
        ("%QX0.0", &all[..1]),
        ("%Q0.0", &all[..1]),
        ("%QB0", &all[1..4]),
        ("%QW0", &all[4..7]),
        ("%QD0", &all[7..11]),
    ] {
        for ty in all {
            let text = format!("PROGRAM P VAR\nx AT {address} : {ty}; END_VAR END_PROGRAM");
            let expected = if types.contains(&ty) {
                vec![]
            } else {
                vec![("E0311", 2)]
            };
            assert_eq!(errors(&text), expected, "{address} {ty}");
        }
    }
    accepted("TYPE Raw : INT; END_TYPE PROGRAM P VAR x AT %IW64 : Raw; END_VAR END_PROGRAM");
}

// R-3.7.4
#[test]
fn addresses_may_overlap() {
    accepted(
        "PROGRAM P VAR a AT %QW0 : WORD; b AT %QX0.3 : BOOL; c AT %QX0.3 : BOOL; d AT %QB1 : BYTE; END_VAR
        a := 1; b := c; END_PROGRAM",
    );
}

// R-12.1.2
#[test]
fn types_and_constants_in_a_row() {
    // The order in the file doesn't matter.
    let row = |count: usize, reverse: bool, line: &dyn Fn(usize) -> String| {
        let mut lines: Vec<String> = (1..=count).map(line).collect();
        if reverse {
            lines.reverse();
        }
        lines.join("\n")
    };
    let structures = |i: usize| match i {
        1 => "T1 : STRUCT m : INT; END_STRUCT".to_string(),
        _ => format!("T{i} : STRUCT m : T{}; END_STRUCT", i - 1),
    };
    let names = |i: usize| match i {
        1 => "T1 : INT;".to_string(),
        _ => format!("T{i} : T{};", i - 1),
    };
    let constants = |i: usize| match i {
        1 => "c1 : INT := 1;".to_string(),
        _ => format!("c{i} : INT := c{};", i - 1),
    };
    for reverse in [false, true] {
        let types = |n| format!("TYPE\n{}\nEND_TYPE {PROGRAM}", row(n, reverse, &structures));
        accepted(&types(32));
        assert_eq!(short(&check(&types(33)))[0].0, "E0203");
        assert!(check(&types(33)).len() == 1, "{reverse}");
        let constants = |n| {
            format!(
                "VAR_GLOBAL CONSTANT\n{}\nEND_VAR {PROGRAM}",
                row(n, reverse, &constants)
            )
        };
        accepted(&constants(32));
        let found = check(&constants(33));
        assert_eq!(found.len(), 1, "{reverse}: {found:#?}");
        assert_eq!(found[0].code, "E0203");
        let names = |n| format!("TYPE\n{}\nEND_TYPE {PROGRAM}", row(n, reverse, &names));
        accepted(&names(32));
        assert_eq!(short(&check(&names(33))).len(), 1);
        assert_eq!(short(&check(&names(33)))[0].0, "E0203");
        // A very long row doesn't overflow the stack.
        assert!(check(&types(5_000)).iter().all(|d| d.code == "E0203"));
        assert!(check(&constants(5_000)).iter().all(|d| d.code == "E0203"));
    }
    let arrays = |n: usize| {
        format!(
            "VAR_GLOBAL x : {}INT; END_VAR {PROGRAM}",
            "ARRAY[0..0] OF ".repeat(n)
        )
    };
    accepted(&arrays(32));
    assert_eq!(errors(&arrays(33)), [("E0203", 1)]);
    let blocks = |n: usize| {
        let block = |i: usize| match i {
            1 => "FUNCTION_BLOCK B1 VAR x : INT; END_VAR END_FUNCTION_BLOCK".to_string(),
            _ => format!(
                "FUNCTION_BLOCK B{i} VAR x : B{}; END_VAR x(); END_FUNCTION_BLOCK",
                i - 1
            ),
        };
        format!(
            "{}\n{PROGRAM}",
            (1..=n).map(block).collect::<Vec<_>>().join("\n")
        )
    };
    accepted(&blocks(32));
    let found = errors(&blocks(33));
    assert!(found.contains(&("E0203", 33)), "{found:?}");
}
