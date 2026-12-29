//! Program parts, and which names can be used.

use plc_lang::analyze;
use plc_lang::tree::Class;

use crate::support::*;

#[test]
fn a_program_with_everything_has_no_errors() {
    accepted(include_str!("../programs/all_statements.st"));
    // It cuts a text on purpose.
    let constants = include_str!("../programs/constants.st");
    assert_eq!(errors(constants), [("W0103", 37)]);
}

const KEYWORDS: &[&str] = &[
    "PROGRAM",
    "END_PROGRAM",
    "FUNCTION",
    "END_FUNCTION",
    "FUNCTION_BLOCK",
    "END_FUNCTION_BLOCK",
    "TYPE",
    "END_TYPE",
    "STRUCT",
    "END_STRUCT",
    "VAR",
    "VAR_INPUT",
    "VAR_OUTPUT",
    "VAR_IN_OUT",
    "VAR_TEMP",
    "VAR_GLOBAL",
    "VAR_EXTERNAL",
    "END_VAR",
    "CONSTANT",
    "RETAIN",
    "AT",
    "ARRAY",
    "OF",
    "IF",
    "THEN",
    "ELSIF",
    "ELSE",
    "END_IF",
    "CASE",
    "END_CASE",
    "FOR",
    "TO",
    "BY",
    "DO",
    "END_FOR",
    "WHILE",
    "END_WHILE",
    "REPEAT",
    "UNTIL",
    "END_REPEAT",
    "EXIT",
    "CONTINUE",
    "RETURN",
    "AND",
    "OR",
    "XOR",
    "NOT",
    "MOD",
    "TRUE",
    "FALSE",
    "BOOL",
    "BYTE",
    "WORD",
    "DWORD",
    "LWORD",
    "SINT",
    "USINT",
    "INT",
    "UINT",
    "DINT",
    "UDINT",
    "LINT",
    "ULINT",
    "REAL",
    "LREAL",
    "TIME",
    "STRING",
];

// R-1.3.5
#[test]
fn keywords_are_no_names() {
    for word in KEYWORDS {
        for word in [word.to_string(), word.to_lowercase()] {
            let text = main_with(&format!("{word} : INT;"), ";");
            assert_eq!(errors(&text), [("E0303", 3)], "{word}");
            let text = format!("PROGRAM {word}\nEND_PROGRAM");
            assert_eq!(errors(&text), [("E0303", 1)], "{word}");
        }
    }
    for word in ["STEP", "ACTION", "TASK", "ON", "T", "D", "Integer"] {
        accepted(&main_with(
            &format!("{word} : INT;"),
            &format!("{word} := 1;"),
        ));
    }
}

const STANDARD: &[&str] = &[
    "ABS",
    "SQRT",
    "LN",
    "LOG",
    "EXP",
    "SIN",
    "COS",
    "TAN",
    "ASIN",
    "ACOS",
    "ATAN",
    "ATAN2",
    "EXPT",
    "TRUNC",
    "MIN",
    "MAX",
    "LIMIT",
    "SEL",
    "MUX",
    "MOVE",
    "SHL",
    "SHR",
    "ROL",
    "ROR",
    "LEN",
    "LEFT",
    "RIGHT",
    "MID",
    "CONCAT",
    "INSERT",
    "DELETE",
    "REPLACE",
    "FIND",
    "NORM_X",
    "SCALE_X",
    "TON",
    "TOF",
    "TP",
    "R_TRIG",
    "F_TRIG",
    "SR",
    "RS",
    "CTU",
    "CTD",
    "CTUD",
    "INT_TO_REAL",
    "BOOL_TO_STRING",
    "STRING_TO_TIME_",
    "TIME_TO_DINT",
];

// R-1.3.6
#[test]
fn names_of_the_standard_library() {
    for name in STANDARD.iter().filter(|name| !name.ends_with('_')) {
        for name in [name.to_string(), name.to_lowercase()] {
            for text in [
                format!("PROGRAM {name} END_PROGRAM"),
                format!("FUNCTION {name} END_FUNCTION PROGRAM P END_PROGRAM"),
                format!("FUNCTION_BLOCK {name} END_FUNCTION_BLOCK PROGRAM P END_PROGRAM"),
                format!("TYPE {name} : INT; END_TYPE PROGRAM P END_PROGRAM"),
            ] {
                assert_eq!(errors(&text), [("E0303", 1)], "{text}");
            }
            // As a variable, a parameter or a member it is fine.
            accepted(&format!(
                "VAR_GLOBAL {name} : INT; END_VAR PROGRAM P {name} := {name} + 1; END_PROGRAM"
            ));
            accepted(&format!(
                "TYPE S : STRUCT {name} : INT; END_STRUCT; END_TYPE
                FUNCTION F : INT VAR_INPUT {name} : INT; END_VAR F := {name}; END_FUNCTION
                PROGRAM P VAR {name} : INT; x : S; END_VAR
                {name} := x.{name} + F({name} := 1); END_PROGRAM"
            ));
        }
    }
    // The function can still be called.
    accepted_in(
        "Left : BOOL; s : STRING;",
        &["s := LEFT(s, 2);", "Left := LEFT(s, 1) = s;"],
    );
    accepted(
        "VAR_GLOBAL Left : BOOL; Ton : INT; END_VAR
        PROGRAM P VAR s : STRING; t : TON; END_VAR
        s := LEFT(s, 2); Left := LEFT(s, 1) = s; t(IN := Left); Ton := Ton + 1; END_PROGRAM",
    );
    // This conversion doesn't exist, so the name is free.
    accepted("FUNCTION REAL_TO_WORD END_FUNCTION PROGRAM P REAL_TO_WORD(); END_PROGRAM");
}

#[test]
fn the_conversion_of_an_enumeration_is_no_name() {
    let text =
        "TYPE Mode : (A, B); END_TYPE\nFUNCTION Mode_TO_INT END_FUNCTION\nPROGRAM P END_PROGRAM";
    assert_eq!(errors(text), [("E0303", 2)]);
}

// R-2.1.3
#[test]
fn what_can_stand_in_a_file() {
    accepted(
        "TYPE A : INT; END_TYPE TYPE B : INT; END_TYPE
        VAR_GLOBAL x : A; END_VAR VAR_GLOBAL y : B; END_VAR
        FUNCTION F END_FUNCTION FUNCTION G END_FUNCTION
        FUNCTION_BLOCK H END_FUNCTION_BLOCK PROGRAM P END_PROGRAM",
    );
    let program = "PROGRAM P END_PROGRAM\n";
    assert_eq!(errors(&format!("{program}x := 1;")), [("E0201", 2)]);
    assert_eq!(
        errors("FUNCTION F END_FUNCTION\n;;\nPROGRAM P END_PROGRAM"),
        [("E0201", 2)]
    );
    for section in [
        "VAR",
        "VAR_INPUT",
        "VAR_OUTPUT",
        "VAR_IN_OUT",
        "VAR_TEMP",
        "VAR_EXTERNAL",
    ] {
        let text = format!("{program}{section} x : INT; END_VAR");
        assert_eq!(errors(&text), [("E0309", 2)], "{section}");
    }
    let files = [
        source("src/a.st", ""),
        source("src/b.st", "// nothing\n(* at all *)"),
        source("src/c.st", program),
    ];
    assert_eq!(analyze(&files).diagnostics, []);
}

// R-2.2.1
#[test]
fn names_of_the_project_are_unique() {
    let parts = [
        "TYPE X : INT; END_TYPE",
        "TYPE x : (A, B); END_TYPE",
        "VAR_GLOBAL X : INT; END_VAR",
        "FUNCTION x END_FUNCTION",
        "FUNCTION_BLOCK X END_FUNCTION_BLOCK",
    ];
    for first in parts {
        for second in parts {
            let program = "PROGRAM P END_PROGRAM";
            assert_eq!(
                errors(&format!("{first}\n{second}\n{program}")),
                [("E0302", 2)]
            );
            let files = [
                source("src/b.st", &format!("\n{second}")),
                source("src/a.st", first),
                source("src/c.st", program),
            ];
            let found = analyze(&files).diagnostics;
            assert_eq!(short(&found), [("E0302", 2)], "{first} {second}");
            assert_eq!(found[0].file, "src/b.st");
            assert!(
                found[0].message.contains("src/a.st:1"),
                "{}",
                found[0].message
            );
        }
    }
    let text = "FUNCTION P END_FUNCTION\nPROGRAM P END_PROGRAM";
    assert_eq!(errors(text), [("E0302", 2)]);
}

// R-2.2.2
#[test]
fn all_files_see_each_other() {
    let files = [
        source(
            "src/a.st",
            "PROGRAM P VAR b : Block; x : Speed; END_VAR b(); x := F() + g; END_PROGRAM",
        ),
        source("src/deep/b.st", "FUNCTION_BLOCK Block END_FUNCTION_BLOCK"),
        source(
            "src/c.st",
            "TYPE Speed : INT; END_TYPE FUNCTION F : INT END_FUNCTION",
        ),
        source("src/z.st", "VAR_GLOBAL g : INT; END_VAR"),
    ];
    assert_eq!(analyze(&files).diagnostics, []);
}

// R-2.3.1
#[test]
fn exactly_one_program() {
    accepted("PROGRAM AnyName END_PROGRAM");
    assert_eq!(errors("FUNCTION F END_FUNCTION"), [("E0307", 1)]);
    assert_eq!(errors(""), [("E0307", 1)]);
    let two = "PROGRAM A END_PROGRAM\nPROGRAM B END_PROGRAM\nPROGRAM C END_PROGRAM";
    assert_eq!(errors(two), [("E0307", 2), ("E0307", 3)]);
    // A part that can't be read may have been the PROGRAM.
    assert_eq!(errors("PROGRAMM A\nEND_PROGRAM"), [("E0201", 1)]);
    assert_eq!(analyze(&[]).diagnostics.len(), 1);
}

// R-2.3.3
#[test]
fn a_program_can_not_be_called() {
    let text = "FUNCTION F\nMain();\nEND_FUNCTION\nPROGRAM Main\nMain();\nEND_PROGRAM";
    assert_eq!(errors(text), [("E0501", 2), ("E0501", 5)]);
}

// R-2.4.3
#[test]
fn a_function_without_a_result() {
    let with = |statement: &str| {
        format!(
            "FUNCTION F\nEND_FUNCTION\nPROGRAM P\nVAR x : INT; END_VAR\n{statement}\nEND_PROGRAM"
        )
    };
    accepted(&with("F();"));
    for statement in [
        "x := F();",
        "x := 1 + F();",
        "IF F() THEN END_IF;",
        "x := MAX(F(), 1);",
    ] {
        assert_eq!(errors(&with(statement)), [("E0401", 5)], "{statement}");
    }
    // It has no variable with its name.
    assert_eq!(
        errors("FUNCTION F\nF := 1;\nEND_FUNCTION PROGRAM P END_PROGRAM"),
        [("E0401", 2)]
    );
}

// R-2.4.4
#[test]
fn types_of_a_result() {
    let types = "TYPE S : STRUCT a : INT; END_STRUCT; M : (A, B); R : ARRAY[1..2] OF INT; END_TYPE
        FUNCTION_BLOCK B END_FUNCTION_BLOCK PROGRAM P END_PROGRAM\n";
    for ty in [
        "INT",
        "TIME",
        "STRING[5]",
        "S",
        "M",
        "R",
        "ARRAY[1..2] OF S",
    ] {
        accepted(&format!("{types}FUNCTION F : {ty} END_FUNCTION"));
    }
    for ty in ["TON", "B", "ARRAY[1..2] OF TON"] {
        let text = format!("{types}FUNCTION F : {ty} END_FUNCTION");
        assert_eq!(errors(&text), [("E0305", 3)], "{ty}");
    }
}

// R-2.4.7
#[test]
fn no_pou_calls_itself() {
    let program = "PROGRAM P END_PROGRAM";
    let itself = format!("FUNCTION F : INT\nF := F();\nEND_FUNCTION {program}");
    assert_eq!(errors(&itself), [("E0312", 2)]);
    let circle = format!(
        "FUNCTION A\nB();\nEND_FUNCTION FUNCTION B\nC();\nEND_FUNCTION FUNCTION C\nA();\nEND_FUNCTION {program}"
    );
    assert_eq!(errors(&circle), [("E0312", 2), ("E0312", 4), ("E0312", 6)]);
    // Through an instance that comes from outside.
    let block = format!(
        "FUNCTION_BLOCK A VAR_IN_OUT other : A; END_VAR\nother(other := other);\nEND_FUNCTION_BLOCK {program}"
    );
    assert_eq!(errors(&block), [("E0312", 2)]);
    let two = format!(
        "FUNCTION_BLOCK A VAR_IN_OUT b : B; END_VAR\nb(a := x);\nEND_FUNCTION_BLOCK
        VAR_GLOBAL x : A; END_VAR
        FUNCTION_BLOCK B VAR_IN_OUT a : A; END_VAR\na(b := y);\nEND_FUNCTION_BLOCK
        VAR_GLOBAL y : B; END_VAR {program}"
    );
    assert_eq!(errors(&two), [("E0312", 2), ("E0312", 6)]);
    // Twice the same function is no circle.
    accepted(
        "FUNCTION A END_FUNCTION FUNCTION B A(); A(); END_FUNCTION PROGRAM P A(); B(); END_PROGRAM",
    );
}

// R-2.5.1
#[test]
fn the_types_of_the_example() {
    let text = "TYPE
    Speed : REAL := 1.5;
    Mode  : (Off, Hand, Auto := 10, Test);
    Drive : STRUCT
        Run   : BOOL;
        Actual : Speed;
    END_STRUCT;
    Row : ARRAY[1..3] OF INT := [10, 20, 30];
END_TYPE
PROGRAM P END_PROGRAM";
    accepted(text);
    accepted(&text.replace("END_STRUCT;", "END_STRUCT"));
    assert_eq!(errors(&text.replace("1.5;", "1.5")), [("E0201", 2)]);
    assert_eq!(errors(&text.replace("Test);", "Test)")), [("E0201", 3)]);
}

// R-2.5.2
#[test]
fn a_type_does_not_contain_itself() {
    let program = "PROGRAM P END_PROGRAM";
    for (types, line) in [
        ("TYPE\nA : A;\nEND_TYPE", 2),
        ("TYPE\nA : ARRAY[1..2] OF A;\nEND_TYPE", 2),
        ("TYPE\nA : STRUCT\nx : A;\nEND_STRUCT END_TYPE", 3),
        (
            "TYPE\nA : STRUCT x : B; END_STRUCT\nB : ARRAY[1..2] OF A;\nEND_TYPE",
            3,
        ),
        (
            "FUNCTION_BLOCK A VAR\nx : A;\nEND_VAR END_FUNCTION_BLOCK",
            2,
        ),
        (
            "FUNCTION_BLOCK A VAR\nx : ARRAY[1..2] OF A;\nEND_VAR END_FUNCTION_BLOCK",
            2,
        ),
    ] {
        assert_eq!(
            errors(&format!("{types} {program}")),
            [("E0308", line)],
            "{types}"
        );
    }
    let two = format!(
        "FUNCTION_BLOCK A VAR\nx : B;\nEND_VAR END_FUNCTION_BLOCK
        FUNCTION_BLOCK B VAR\nx : A;\nEND_VAR END_FUNCTION_BLOCK {program}"
    );
    assert_eq!(errors(&two), [("E0308", 2), ("E0308", 5)]);
    // A variable of someone else is not inside.
    accepted(&format!(
        "FUNCTION_BLOCK A VAR_IN_OUT x : A; END_VAR END_FUNCTION_BLOCK {program}"
    ));
}

#[test]
fn the_result_has_the_name_of_the_function() {
    let text = "FUNCTION F : INT F := F + 1; END_FUNCTION PROGRAM P END_PROGRAM";
    let analysis = analyze(&[source("src/a.st", text)]);
    assert_eq!(analysis.diagnostics, []);
    let result = &analysis.checked.pous[0].variables[0];
    assert_eq!((result.name.as_str(), result.class), ("F", Class::Result));
}

// R-12.1.4
#[test]
fn a_long_row_of_calls() {
    let row = |functions: usize| {
        let mut text = "FUNCTION F1 END_FUNCTION\n".to_string();
        for i in 2..=functions {
            text += &format!("FUNCTION F{i} F{}(); END_FUNCTION\n", i - 1);
        }
        text + &format!("PROGRAM P F{functions}(); END_PROGRAM")
    };
    accepted(&row(31));
    assert_eq!(errors(&row(32)), [("E0604", 33)]);
    // Once, however long the row is.
    assert_eq!(errors(&row(500)), [("E0604", 33)]);
}

#[test]
fn a_function_comes_before_those_that_call_it() {
    let text =
        "PROGRAM P A(); B(); END_PROGRAM FUNCTION A B(); END_FUNCTION FUNCTION B END_FUNCTION";
    let checked = analyze(&[source("src/a.st", text)]).checked;
    let names = checked
        .order
        .iter()
        .map(|id| checked.pous[id.0 as usize].name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["B", "A", "P"]);
}

// R-13.1.2
#[test]
fn one_mistake_gives_one_error() {
    let uses = "TYPE A : ARRAY[1..N] OF INT; S : STRUCT a : A; t : STRING[N]; END_STRUCT; E : (X := N, Y); M : A := [1]; END_TYPE
        VAR_GLOBAL CONSTANT C : A := [N(1)]; D : STRING[N] := 'a'; F : E := E#X; G : INT := N + 1; END_VAR
        FUNCTION Fun : A VAR_INPUT a : A; b : INT := N; END_VAR Fun := a; Fun[N] := G; END_FUNCTION
        FUNCTION_BLOCK B VAR_INPUT a : A; END_VAR VAR_OUTPUT s : S; END_VAR s.a := a; END_FUNCTION_BLOCK
        PROGRAM P VAR a : A; s : S; e : E := E#Y; b : B; i : INT; END_VAR
            a := Fun(a, N); b(a := C); s := b.s; e := F; i := a[N] + G * N; s.t := D; e := E#X;
            CASE i OF N: ; G: ; END_CASE; CASE e OF F: ; E#Y: ; END_CASE;
            FOR i := N TO G BY N DO ; END_FOR; WHILE i < N DO i := LEN(D); END_WHILE; i := i / N;
        END_PROGRAM ";
    accepted(&format!("{uses}VAR_GLOBAL CONSTANT N : INT := 2; END_VAR"));
    for (n, code) in [
        ("N : INT := 40000;", "E0404"),
        ("N : INT := INT#32767 + INT#1;", "E0404"),
        ("N : INT := Nix;", "E0301"),
        ("N : Nix := 2;", "E0305"),
        ("N : INT := 'a';", "E0401"),
        ("N : INT := 1 / 0;", "E0410"),
        ("N : INT;", "E0403"),
    ] {
        let text = format!("{uses}VAR_GLOBAL CONSTANT {n} END_VAR");
        let found = check(&text);
        let codes: Vec<_> = found.iter().map(|d| d.code).collect();
        assert_eq!(codes, [code], "{n} {found:?}");
    }
}

/// The errors and the warnings are counted on their own, so many warnings can't hide an error.
#[test]
fn an_error_behind_many_warnings() {
    let names: String = (0..12_000).map(|i| format!("v{i} : INT; ")).collect();
    let text =
        format!("VAR_GLOBAL {names} END_VAR PROGRAM P VAR {names} END_VAR\nx := 1;\nEND_PROGRAM");
    let found = check(&text);
    let warnings = found.iter().filter(|d| d.code == "W0101").count();
    assert_eq!((warnings, found.len()), (100, 101));
    assert_eq!((found[100].code, found[100].line), ("E0301", 2));
}

// R-13.1.1
#[test]
fn an_error_has_a_code_a_place_and_a_text() {
    let text =
        "PROGRAM Main\nVAR\n    speed : REAL;\nEND_VAR\n    speed := sped + 1.0;\nEND_PROGRAM";
    let files = [source("src/line/main.st", text)];
    let analysis = analyze(&files);
    let [found] = analysis.diagnostics.as_slice() else {
        panic!("one error: {:?}", analysis.diagnostics);
    };
    assert_eq!(
        found.to_string(),
        "src/line/main.st:5:14: [E0301] 'sped' is not declared"
    );
    assert_eq!(found.help.as_deref(), Some("did you mean speed?"));
    assert_eq!(
        &text[found.span.start as usize..found.span.end as usize],
        "sped"
    );
    // A warning is no error.
    let text = "PROGRAM P VAR t : TON; END_VAR END_PROGRAM";
    let found = check(text);
    assert_eq!(found[0].severity(), plc_lang::Severity::Warning);
}
