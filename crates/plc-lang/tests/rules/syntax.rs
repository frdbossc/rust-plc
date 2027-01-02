//! What the parser alone decides, from all chapters, and how it goes on after an error.

use plc_lang::ast::{Part, PouKind, SectionKind, Stmt};
use plc_lang::{parse, FileId, SourceFile, MAX_FILES, MAX_FILE_BYTES, MAX_SOURCE_BYTES};

use crate::support::*;
use crate::tree::{show_start, tree};

// Chapter 1

// R-1.1.1
#[test]
fn a_file_that_is_not_utf_8_is_refused() {
    let file = SourceFile {
        path: "src/a.st".to_string(),
        text: b"PROGRAM P\n// caf\xe9\nEND_PROGRAM".to_vec(),
    };
    let errors = read(&[file]);
    assert_eq!(short(&errors), [("E0107", 2)]);
    assert_eq!(errors[0].column, 7);
}

// R-1.3.3
#[test]
fn a_name_has_at_most_128_characters() {
    let program = |name: &str| format!("PROGRAM {name}\nVAR {name}2 : INT; END_VAR\nEND_PROGRAM");
    assert_eq!(syntax_errors(&program(&"a".repeat(127))), []);
    let errors = syntax_errors(&program(&"a".repeat(128)));
    assert_eq!(errors, [("E0306", 2)]);
    let errors = syntax_errors(&program(&"a".repeat(129)));
    assert_eq!(errors, [("E0306", 1), ("E0306", 2)]);
}

const NOT_SUPPORTED: &[&str] = &[
    "NON_RETAIN",
    "PERSISTENT",
    "VAR_ACCESS",
    "VAR_CONFIG",
    "VAR_INST",
    "VAR_STAT",
    "CONFIGURATION",
    "END_CONFIGURATION",
    "RESOURCE",
    "END_RESOURCE",
    "NAMESPACE",
    "END_NAMESPACE",
    "CLASS",
    "END_CLASS",
    "UNION",
    "END_UNION",
    "POINTER",
    "REFERENCE",
    "REF_TO",
    "CHAR",
    "WCHAR",
    "WSTRING",
    "LTIME",
    "DATE",
    "LDATE",
    "TIME_OF_DAY",
    "TOD",
    "LTOD",
    "DATE_AND_TIME",
    "DT",
    "LDT",
    "AND_THEN",
    "OR_ELSE",
    "GOTO",
];

// R-1.3.7
#[test]
fn reserved_words_that_are_not_supported() {
    for word in NOT_SUPPORTED {
        let as_type = format!("PROGRAM P\nVAR\nx : {word};\nEND_VAR\nEND_PROGRAM");
        assert_eq!(syntax_errors(&as_type), [("E0204", 3)], "{word}");
        // As a name, with one error for the name and none for its uses.
        let as_name =
            format!("PROGRAM P\nVAR\n{word} : INT;\nEND_VAR\n{word} := {word} + 1;\nEND_PROGRAM");
        assert_eq!(syntax_errors(&as_name), [("E0303", 3)], "{word}");
    }
    statements_refused(
        "E0204",
        &[
            "GOTO there;",
            "METHOD Go : BOOL x := 1; END_METHOD",
            "x := a AND_THEN b;",
            "x := (a OR_ELSE b);",
            "IF a AND_THEN b THEN x := 1; END_IF;",
        ],
    );
    // Chapter 19 REF_TO is parsed, and refused with E0204 by the checker until Step 4.
    assert_eq!(
        errors("PROGRAM P\nVAR\nr : REF_TO INT;\nEND_VAR\nEND_PROGRAM"),
        [("E0204", 3)]
    );
    let message = &syntax("PROGRAM P\nVAR\nx : LTIME;\nEND_VAR\nEND_PROGRAM")[0].message;
    assert!(message.contains("use TIME"), "{message}");
}

// Chapter 2

#[test]
fn parts_of_a_file() {
    let text = "
        TYPE A : INT; B : (x, y); END_TYPE
        VAR_GLOBAL g : INT; END_VAR
        VAR_GLOBAL CONSTANT c : INT := 1; END_VAR
        FUNCTION F : INT END_FUNCTION
        FUNCTION G END_FUNCTION
        FUNCTION_BLOCK H VAR RETAIN r : INT; END_VAR END_FUNCTION_BLOCK
        PROGRAM P ; END_PROGRAM";
    let parsed = parse(FileId(0), &text.replace("P ;", "P\n;"));
    let parts: Vec<_> = parsed
        .parts
        .iter()
        .map(|part| match part {
            Part::Pou(pou) => format!("{} {}", pou.kind.text(), pou.name.text),
            Part::Interface(iface) => format!("INTERFACE {}", iface.name.text),
            Part::Types(types) => format!("{} types", types.len()),
            Part::Section(section) => format!(
                "{} {} {}",
                section.kind.text(),
                section.constant.is_some(),
                section.declarations.len()
            ),
        })
        .collect();
    let expected = [
        "2 types",
        "VAR_GLOBAL false 1",
        "VAR_GLOBAL true 1",
        "FUNCTION F",
        "FUNCTION G",
        "FUNCTION_BLOCK H",
        "PROGRAM P",
    ];
    assert_eq!(parts, expected);
    // The `;` on the line of a header is an error, on the next line it is a statement.
    assert_eq!(syntax_errors(text), [("E0201", 8)]);
    assert_eq!(syntax_errors(""), []);
    assert_eq!(syntax_errors("// nothing\n(* here *)"), []);
}

#[test]
fn statements_outside_a_pou_give_one_error() {
    let text = "x := 1;\ny := 2;\nIF x THEN\ny := 3;\nEND_IF;\nPROGRAM P\nEND_PROGRAM\nz := 1;";
    let errors = syntax(text);
    assert_eq!(short(&errors), [("E0201", 1), ("E0201", 8)]);
    assert!(errors[0].help.as_ref().unwrap().contains("PROGRAM Main"));
}

// R-2.5.3
#[test]
fn subranges_are_refused() {
    for text in [
        "TYPE\nPercent : INT(0..100);\nEND_TYPE",
        "TYPE\nPercent : UINT (0..100) := 5;\nEND_TYPE",
        "PROGRAM P VAR\nx : INT(0..100);\nEND_VAR END_PROGRAM",
        "PROGRAM P VAR\nx : INT(-(5)..100) := 3;\ny : INT; END_VAR END_PROGRAM",
    ] {
        assert_eq!(syntax_errors(text), [("E0204", 2)], "{text}");
    }
}

// Chapter 3

// R-3.1.3
#[test]
fn sections_stand_above_the_statements() {
    let text = "FUNCTION_BLOCK B
VAR a : INT; END_VAR
VAR_OUTPUT q : INT; END_VAR
VAR_INPUT i : INT; END_VAR
VAR b : INT; END_VAR
VAR END_VAR
a := 1;
END_FUNCTION_BLOCK";
    assert_eq!(syntax_errors(text), []);
    let late = text.replace(
        "VAR END_VAR\na := 1;",
        "a := 1;\nVAR c : INT; END_VAR\nc := 1;",
    );
    assert_eq!(syntax_errors(&late), [("E0201", 7)]);
    // Its names still count.
    let parsed = parse(FileId(0), &late);
    let Part::Pou(pou) = &parsed.parts[0] else {
        panic!("a block");
    };
    let kinds: Vec<_> = pou.sections.iter().map(|s| s.kind).collect();
    use SectionKind::*;
    assert_eq!(kinds, [Var, Output, Input, Var, Var]);
    assert_eq!(pou.kind, PouKind::FunctionBlock);
}

#[test]
fn start_values_as_written() {
    for (text, tree) in [
        ("[1, 2]", "[1, 2]"),
        ("[1, 3(0), n(x)]", "[1, 3(0), n(x)]"),
        (
            "(A := 1, B := TRUE)",
            "(A := 1, B := Typed(Bool, Bool(true)))",
        ),
        ("[(A := 1), 2((A := 2))]", "[(A := 1), 2((A := 2))]"),
        ("[[1, 2], [3]]", "[[1, 2], [3]]"),
        ("(1 + 2) * 3", "((1 + 2) * 3)"),
        ("(A := (B := [1]))", "(A := (B := [1]))"),
    ] {
        let source = format!("VAR_GLOBAL\nx : T := {text};\nEND_VAR");
        let parsed = parse(FileId(0), &source);
        assert_eq!(parsed.problems, [], "{text}");
        let Part::Section(section) = &parsed.parts[0] else {
            panic!("a section");
        };
        let start = section.declarations[0].start.as_ref().unwrap();
        assert_eq!(show_start(&start.value), tree);
        assert_eq!(&source[start.span.range()], text);
    }
    for text in ["[1, 2(3, 4)]", "[]", "[1", "(A := 1", "(A := 1, 2)", "[1,]"] {
        let source = format!("VAR_GLOBAL\nx : T := {text};\ny : INT;\nEND_VAR");
        assert_eq!(syntax_errors(&source), [("E0201", 2)], "{text}");
    }
    statements_refused(
        "E0201",
        &[
            "x := [1, 2];",
            "x := (A := 1);",
            "x := (A := 1, B := 2);",
            "f([1]);",
        ],
    );
}

// Chapter 4

// R-4.1.3
#[test]
fn types_that_are_not_supported() {
    for ty in [
        "LTIME",
        "CHAR",
        "WCHAR",
        "WSTRING",
        "WSTRING[10]",
        "DATE",
        "LDATE",
        "TIME_OF_DAY",
        "TOD",
        "LTOD",
        "DATE_AND_TIME",
        "DT",
        "LDT",
    ] {
        let text = format!("PROGRAM P\nVAR\na, b : {ty};\nc : INT;\nEND_VAR\nEND_PROGRAM");
        assert_eq!(syntax_errors(&text), [("E0204", 3)], "{ty}");
    }
}

// R-4.3.7
#[test]
fn an_enumeration_is_declared_with_a_name() {
    for text in [
        "PROGRAM P VAR\nx : (A, B);\nEND_VAR END_PROGRAM",
        "PROGRAM P VAR\nx : (A, B := 3) := A;\ny : INT; END_VAR END_PROGRAM",
        "TYPE\nMode : (A, B) DINT;\nEND_TYPE",
        "TYPE\nMode : (A, B) INT := A;\nEND_TYPE",
        "TYPE\nMode : DINT (A, B);\nEND_TYPE",
        "TYPE S : STRUCT\nx : (A, B);\nEND_STRUCT; END_TYPE",
    ] {
        assert_eq!(syntax_errors(text), [("E0204", 2)], "{text}");
    }
    assert_eq!(syntax_errors("TYPE Mode : (A, B := 3) := A; END_TYPE"), []);
}

// R-4.5.5
#[test]
fn arrays_with_open_bounds_are_refused() {
    for ty in ["ARRAY[*] OF INT", "ARRAY[1..2, *] OF INT"] {
        let text = format!("FUNCTION F VAR_IN_OUT\na : {ty};\nEND_VAR END_FUNCTION");
        assert_eq!(syntax_errors(&text), [("E0204", 2)], "{ty}");
    }
}

#[test]
fn a_structure_in_a_variable_section_gives_one_error() {
    let text =
        "PROGRAM P VAR\nx : STRUCT\na : INT;\nb : INT;\nEND_STRUCT;\ny : INT; END_VAR END_PROGRAM";
    assert_eq!(syntax_errors(text), [("E0204", 2)]);
}

#[test]
fn a_length_in_round_brackets() {
    let text = "PROGRAM P VAR\nx : STRING(20);\nEND_VAR END_PROGRAM";
    let errors = syntax(text);
    assert_eq!(short(&errors), [("E0201", 2)]);
    assert!(errors[0].message.contains("STRING[80]"));
}

// Chapter 6

// R-6.1.1
#[test]
fn what_binds_first() {
    for (text, expected) in [
        ("10 - 4 - 3", "((10 - 4) - 3)"),
        ("a OR b XOR c", "(a OR (b XOR c))"),
        ("a XOR b AND c", "(a XOR (b AND c))"),
        ("a AND b = c", "(a AND (b = c))"),
        ("a = b < c", "(a = (b < c))"),
        ("a <> b >= c", "(a <> (b >= c))"),
        ("a < b + c", "(a < (b + c))"),
        ("a > b - c", "(a > (b - c))"),
        ("a + b * c", "(a + (b * c))"),
        ("a - b / c", "(a - (b / c))"),
        ("a + b MOD c", "(a + (b MOD c))"),
        ("a * b ** c", "(a * (b ** c))"),
        ("a * -b", "(a * -(b))"),
        ("-a * b", "(-(a) * b)"),
        ("- - a", "-(-(a))"),
        ("NOT a AND b", "(NOT(a) AND b)"),
        ("(a + b) * c", "((a + b) * c)"),
        ("a * b / c MOD d", "(((a * b) / c) MOD d)"),
        ("a < b <= c > d >= e", "((((a < b) <= c) > d) >= e)"),
        ("a = b <> c = d", "(((a = b) <> c) = d)"),
        ("a AND b & c", "((a AND b) AND c)"),
        ("a OR b OR c", "((a OR b) OR c)"),
        (
            "a + b < c = d AND e XOR f OR g",
            "((((((a + b) < c) = d) AND e) XOR f) OR g)",
        ),
        ("F(a, b + 1) * 2", "(F[a; (b + 1)] * 2)"),
        ("t.Q OR s[i + 1, 2].x.3", "(t.Q OR s[(i + 1),2].x.3)"),
    ] {
        assert_eq!(tree(text), expected, "{text}");
    }
}

// R-6.1.2
#[test]
fn not_binds_before_a_comparison() {
    assert_eq!(tree("NOT a = b"), "(NOT(a) = b)");
    assert_eq!(tree("NOT (a = b)"), "NOT((a = b))");
}

// R-6.1.3
#[test]
fn a_power_needs_brackets() {
    statements_refused(
        "E0205",
        &[
            "x := -a ** b;",
            "x := +a ** b;",
            "x := NOT a ** b;",
            "x := -2.0 ** 2.0;",
            "x := a ** b ** c;",
            "x := 1 * -a ** b;",
        ],
    );
    for (text, expected) in [
        ("a ** -b", "(a ** -(b))"),
        ("(-a) ** b", "(-(a) ** b)"),
        ("-(a ** b)", "-((a ** b))"),
        ("a - b ** c", "(a - (b ** c))"),
        ("(a ** b) ** c", "((a ** b) ** c)"),
        ("a ** (b ** c)", "(a ** (b ** c))"),
    ] {
        assert_eq!(tree(text), expected);
    }
}

// R-6.1.4
#[test]
fn an_ampersand_is_and() {
    assert_eq!(tree("a & b"), tree("a AND b"));
}

// R-6.8.4
#[test]
fn only_single_bits_can_be_reached() {
    statements_refused(
        "E0204",
        &[
            "x := w.%B0;",
            "x := w.%W1;",
            "w.%B0 := 1;",
            "x := w.%X;",
            "x := w.%D0;",
        ],
    );
    assert_eq!(tree("w.%X3"), "w.3");
}

// Chapter 7

// R-7.1.1
#[test]
fn where_a_semicolon_is_needed() {
    for statement in ["x := 1", "f(1)", "t(a := 1)", "EXIT", "CONTINUE", "RETURN"] {
        let text = format!("PROGRAM P\n{statement}\ny := 2;\nEND_PROGRAM");
        assert_eq!(syntax_errors(&text), [("E0201", 2)], "{statement}");
        assert_eq!(
            syntax_errors(&text.replace("\ny", ";\ny")),
            [],
            "{statement}"
        );
    }
    statements_read(&[
        "IF a THEN x := 1; END_IF y := 2;",
        "IF a THEN x := 1; END_IF; y := 2;",
        "CASE a OF 1: x := 1; END_CASE y := 2;",
        "FOR i := 1 TO 2 DO x := 1; END_FOR y := 2;",
        "WHILE a DO x := 1; END_WHILE y := 2;",
        "REPEAT x := 1; UNTIL a END_REPEAT y := 2;",
        ";;;",
        "IF a THEN END_IF",
    ]);
}

// R-7.2.5
#[test]
fn other_ways_to_assign_are_refused() {
    statements_refused(
        "E0201",
        &[
            "a := b := 5;",
            "a += 1;",
            "a -= 1;",
            "a *= 2;",
            "a S= b;",
            "a R= b;",
            "a = 5;",
            "a : = 5;",
        ],
    );
    let message = |statement| syntax(&in_program(statement))[0].message.clone();
    assert!(message("a.b[1] += 1;").contains("a.b[1] := a.b[1] + "));
    assert!(message("a = 5;").contains("a := "));
    assert!(message("IF a := 5 THEN END_IF;").contains("="));
}

#[test]
fn all_statements_can_be_read() {
    statements_read(&[
        "IF a THEN x := 1; ELSIF b THEN x := 2; ELSIF c THEN ELSE x := 3; END_IF;",
        "CASE n OF 1: x := 1; 2, 5..7: x := 2; ; -3: ELSE x := 0; END_CASE;",
        "CASE m OF Mode#A: x := 1; Mode.B, C: t(IN := a); y := 1; D..E: END_CASE;",
        "CASE n OF 1: IF a THEN x := 1; END_IF; CASE k OF 1: ; END_CASE; 2: x := 1; END_CASE;",
        "CASE n OF (1 + 2) * 3: x := 1; END_CASE;",
        "FOR i := 1 TO 10 BY -2 DO x := i; END_FOR;",
        "REPEAT x := 1; UNTIL x > 5; END_REPEAT;",
        "t[i].x(IN := a, Q => b, R => c[2]);",
        "%QX0.0 := TRUE; %QW64 := %IW64;",
        "x := TIME();",
        "TIME();",
    ]);
}

// Chapter 8

// R-8.3.3
#[test]
fn a_part_of_a_result() {
    statements_refused(
        "E0201",
        &["x := F(a).Member;", "x := F(a)[1];", "x := 1 + F().y;"],
    );
}

#[test]
fn arguments_as_written() {
    assert_eq!(tree("F()"), "F[]");
    assert_eq!(tree("F(1, G(2))"), "F[1; G[2]]");
    assert_eq!(tree("F(A := 1, B => x)"), "F[A := 1; B => x]");
    statements_refused(
        "E0201",
        &["F(1,);", "F(,1);", "F(1 2);", "F(1;", "t(Q => );"],
    );
}

// Chapter 12

// R-12.1.1
#[test]
fn levels_inside_each_other() {
    let wrap = |open: &str, close: &str, inner: &str, n: usize| {
        format!("{}{inner}{}", open.repeat(n), close.repeat(n))
    };
    // An `x := ...;` in a PROGRAM is on no level.
    for (open, close) in [
        ("(", ")"),
        ("-", ""),
        ("NOT ", ""),
        ("F(", ")"),
        ("a[", "]"),
    ] {
        let statement = |n| format!("x := {};", wrap(open, close, "1", n));
        statements_read(&[&statement(64)]);
        statements_refused("E0203", &[&statement(65), &statement(20_000)]);
    }
    for (open, close) in [
        ("IF a THEN ", "END_IF; "),
        ("CASE a OF 1: ", "END_CASE; "),
        ("FOR i := 1 TO 2 DO ", "END_FOR; "),
        ("WHILE a DO ", "END_WHILE; "),
        ("REPEAT ", "UNTIL a END_REPEAT; "),
    ] {
        let statement = |n| wrap(open, close, "x := 1;", n);
        statements_read(&[&statement(64)]);
        statements_refused("E0203", &[&statement(65), &statement(20_000)]);
    }
    // All kinds count together.
    let mixed = |n| format!("IF a THEN x := {}; END_IF;", wrap("(", ")", "F(-a[1])", n));
    statements_read(&[&mixed(60)]);
    statements_refused("E0203", &[&mixed(61)]);
}

// R-12.1.6
#[test]
fn the_size_of_a_file() {
    let at_limit = "PROGRAM P END_PROGRAM".to_string();
    let at_limit = format!("{at_limit}{}", " ".repeat(MAX_FILE_BYTES - at_limit.len()));
    assert_eq!(syntax_errors(&at_limit), []);
    assert_eq!(syntax_errors(&format!("{at_limit} ")), [("E0605", 1)]);
    assert_eq!(MAX_FILE_BYTES, 1024 * 1024);
}

// R-12.1.7
#[test]
fn the_number_and_size_of_all_files() {
    let files = |count: usize, bytes: usize| -> Vec<_> {
        (0..count)
            .map(|i| source(&format!("src/{i:05}.st"), &" ".repeat(bytes)))
            .collect()
    };
    assert_eq!(read(&files(1000, 1)), []);
    let errors = read(&files(1001, 1));
    assert_eq!(short(&errors), [("E0605", 1)]);
    assert_eq!(errors[0].file, "src/01000.st");
    assert_eq!(read(&files(16, MAX_FILE_BYTES)), []);
    let mut too_much = files(16, MAX_FILE_BYTES);
    too_much.push(source("src/last.st", " "));
    let errors = read(&too_much);
    assert_eq!(errors[0].file, "src/last.st");
    assert_eq!((MAX_FILES, MAX_SOURCE_BYTES), (1000, 16 * 1024 * 1024));
}

// Going on after an error

/// A program of about 200 lines without errors.
fn long_program() -> Vec<String> {
    let mut lines = vec!["PROGRAM Main".to_string(), "VAR".to_string()];
    for i in 0..40 {
        lines.push(format!("    v{i} : INT := {i};"));
    }
    lines.push("    t : TON;".to_string());
    lines.push("END_VAR".to_string());
    for i in 0..14 {
        for line in [
            format!("IF v{i} > 3 THEN"),
            format!("    v{i} := v{i} + 1;"),
            "    FOR v39 := 1 TO 10 DO".to_string(),
            format!("        v{i} := v{i} - 1;"),
            "    END_FOR;".to_string(),
            "    t(IN := v1 = 1, PT := T#5s);".to_string(),
            format!("ELSIF v{i} = 2 THEN"),
            format!("    CASE v{i} OF"),
            "        1, 2: v1 := 1;".to_string(),
            "        3: v2 := 2;".to_string(),
            "    END_CASE;".to_string(),
            "END_IF;".to_string(),
        ] {
            lines.push(line);
        }
    }
    lines.push("END_PROGRAM".to_string());
    lines
}

#[test]
fn one_missing_semicolon_gives_one_error_on_its_line() {
    let lines = long_program();
    assert!(lines.len() > 200);
    assert_eq!(syntax_errors(&lines.join("\n")), []);
    for (i, line) in lines.iter().enumerate() {
        // Behind these it may be left out.
        let optional = ["END_IF;", "END_FOR;", "END_CASE;"].contains(&line.trim());
        if !line.ends_with(';') || optional {
            continue;
        }
        let mut damaged = lines.clone();
        damaged[i].pop();
        let errors = syntax(&damaged.join("\n"));
        assert_eq!(short(&errors), [("E0201", i as u32 + 1)], "{line}");
        assert_eq!(errors[0].column as usize, line.chars().count(), "{line}");
    }
}

#[test]
fn one_missing_word_gives_one_error() {
    let lines = long_program();
    for (i, line) in lines.iter().enumerate() {
        for word in [
            "THEN",
            " DO",
            " OF",
            "END_FOR;",
            "END_CASE;",
            "END_IF;",
            "TO ",
            "END_VAR",
            "END_PROGRAM",
            ":=",
            "1:",
            "IF",
            "FOR",
            "CASE",
            ")",
        ] {
            if !line.contains(word) || (word.len() == 2 && line.contains("END_")) {
                continue;
            }
            let mut damaged = lines.clone();
            damaged[i] = line.replacen(word, "", 1);
            let errors = syntax(&damaged.join("\n"));
            // Without the start of a statement, its other words are lost too.
            let most = if ["IF", "FOR", "CASE"].contains(&word) {
                4
            } else {
                2
            };
            assert!(
                (1..=most).contains(&errors.len()),
                "without {word} in line {}: {line}\n{errors:#?}",
                i + 1
            );
        }
    }
}

/// The error of a missing END is at the statement that isn't closed, going by the indentation.
#[test]
fn a_missing_end_is_reported_where_it_is_missing() {
    let text = "PROGRAM P
IF a THEN
    IF b THEN
        x := 1;
    IF c THEN
        x := 2;
    END_IF;
END_IF;
IF d THEN
    x := 3;
END_IF;
END_PROGRAM";
    assert_eq!(syntax_errors(text), [("E0202", 3)]);
    let text = "PROGRAM P\nFOR i := 1 TO 2 DO\nIF a THEN\nx := 1;\nEND_FOR;\ny := 1;\nEND_PROGRAM";
    assert_eq!(syntax_errors(text), [("E0202", 3)]);
    let text = "PROGRAM P\nIF a THEN\n  x := 1;\nELSE IF b THEN\n  x := 2;\nEND_IF;\nEND_PROGRAM";
    let errors = syntax(text);
    assert_eq!(short(&errors), [("E0202", 2)]);
    assert!(errors[0].help.as_ref().unwrap().contains("ELSIF"));
}

#[test]
fn a_part_without_its_end() {
    for (text, line) in [
        ("PROGRAM P\nx := 1;\nFUNCTION F\nEND_FUNCTION", 1),
        ("PROGRAM P\nx := 1;", 1),
        ("PROGRAM P\nVAR\na : INT;\nx := 1;\nEND_PROGRAM", 2),
        (
            "PROGRAM P\nVAR\na : INT;\nIF a THEN x := 1; END_IF;\nEND_PROGRAM",
            2,
        ),
        (
            "PROGRAM P\nVAR\na : INT;\nVAR_TEMP\nb : INT;\nEND_VAR\nEND_PROGRAM",
            2,
        ),
        ("TYPE\nA : INT;\nPROGRAM P\nEND_PROGRAM", 1),
        (
            "TYPE\nA : STRUCT\nx : INT;\nEND_TYPE\nPROGRAM P\nEND_PROGRAM",
            2,
        ),
    ] {
        assert_eq!(syntax_errors(text), [("E0202", line)], "{text}");
    }
}

#[test]
fn an_end_without_its_start() {
    for word in [
        "END_IF",
        "END_FOR",
        "END_WHILE",
        "END_CASE",
        "END_VAR",
        "ELSE",
        "END_REPEAT",
    ] {
        let text = format!("PROGRAM P\nx := 1;\n{word};\ny := 2;\nEND_PROGRAM");
        assert_eq!(syntax_errors(&text), [("E0201", 3)], "{word}");
    }
    assert_eq!(syntax_errors("END_PROGRAM"), [("E0201", 1)]);
    assert_eq!(syntax_errors("PROGRAM P\nEND_FUNCTION"), [("E0201", 2)]);
}

#[test]
fn each_wrong_statement_gives_one_error() {
    statements_refused(
        "E0201",
        &[
            "x := ;",
            "x := 1 2;",
            "x := (1 + 2;",
            "x := 1 +;",
            "x := * 2;",
            "x;",
            "5;",
            "x := a[1;",
            "x := a[];",
            "IF THEN x := 1; END_IF;",
            "IF a = THEN x := 1; END_IF;",
            "IF a := 1 THEN x := 1; END_IF;",
            "WHILE a = 1 x := 1; END_WHILE;",
            "FOR i = 1 TO 2 DO x := 1; END_FOR;",
            "FOR i := 1 DO x := 1; END_FOR;",
            "FOR 1 TO 2 DO x := 1; END_FOR;",
            "CASE a OF x := 1; END_CASE;",
            "CASE a OF 1 x := 1; END_CASE;",
            "CASE a OF 1: x := 1; 2 x := 2; 3: x := 3; END_CASE;",
            "REPEAT x := 1; END_REPEAT;",
            "THEN x := 1;",
            "x := INT(5);",
            "f(1) := 5;",
            "x := y THEN;",
        ],
    );
}

#[test]
fn a_wrong_literal_gives_no_second_error() {
    for (statement, code) in [
        ("x := 12ab;", "E0102"),
        ("x := a + 'b;", "E0105"),
        ("x := a ? b;", "E0101"),
        ("x := %IX9.9 AND b;", "E0103"),
        ("CASE a OF 1x: y := 1; 2: y := 2; END_CASE;", "E0102"),
        ("x := T#5;", "E0106"),
        ("x := (* open", "E0202"),
    ] {
        let errors = syntax_errors(&in_program(statement));
        assert_eq!(errors[0], (code, 2), "{statement}");
        // An open string also takes the `;`.
        assert!(
            errors.len() == 1 || code == "E0105",
            "{statement}: {errors:?}"
        );
    }
}

#[test]
fn the_old_dialect_is_explained() {
    let text = "VAR\n    a : BOOL;\nEND_VAR\n\nIF a THEN\n    a := FALSE;\nEND_IF;\n";
    let errors = syntax(text);
    assert_eq!(short(&errors), [("E0201", 5)]);
    assert!(errors[0].help.as_ref().unwrap().contains("PROGRAM Main"));
}

/// A chain is a list: a tree of this depth would overflow the stack.
#[test]
fn very_long_expressions_are_read() {
    let long = |piece: &str, n: usize| format!("x := a{};", piece.repeat(n));
    for piece in [" + a", ".b", " OR a", " * a", "[1].b", " = a"] {
        statements_read(&[&long(piece, 50_000)]);
    }
    let text = format!(
        "IF a THEN {} END_IF;",
        "ELSIF b THEN x := 1; ".repeat(20_000)
    );
    statements_read(&[&text]);
    let parsed = parse(FileId(0), &in_program(&"x := 1; ".repeat(50_000)));
    let Part::Pou(pou) = &parsed.parts[0] else {
        panic!("a PROGRAM");
    };
    assert_eq!(pou.body.len(), 50_000);
    assert!(matches!(pou.body[0].value, Stmt::Assign { .. }));
}

/// The same with names and types: one mistake in a program of 200 lines gives one or two errors.
#[test]
fn one_wrong_name_or_type_gives_one_error() {
    let lines = long_program();
    let whole = lines.join("\n");
    assert_eq!(errors(&whole), []);
    let change = |from: &str, to: &str| {
        let at = whole.find(from).unwrap_or_else(|| panic!("no {from}"));
        let line = whole[..at].matches('\n').count() as u32 + 1;
        (line, errors(&whole.replacen(from, to, 1)))
    };
    for (from, to, code) in [
        ("v5 := v5 + 1", "v5 := x5 + 1", "E0301"),
        ("v5 := v5 + 1", "x5 := v5 + 1", "E0301"),
        ("v5 := v5 + 1", "v5 := v5 + 'a'", "E0401"),
        ("v5 := v5 + 1", "v5 := v5 + 1.5", "E0401"),
        ("v7 > 3 THEN", "v7 THEN", "E0401"),
        ("t(IN := v1 = 1", "t(INN := v1 = 1", "E0505"),
        ("t(IN := v1 = 1", "tt(IN := v1 = 1", "E0501"),
        ("CASE v3 OF", "CASE v3 > 1 OF", "E0401"),
        ("3: v2 := 2;", "2: v2 := 2;", "E0409"),
    ] {
        let (line, found) = change(from, to);
        assert_eq!(found, [(code, line)], "{from} to {to}");
    }
    // A wrong declaration is not repeated at every use.
    for (from, to, code) in [
        ("v3 : INT := 3;", "v3 : INTT := 3;", "E0305"),
        ("t : TON;", "t : TONN;", "E0305"),
        ("v3 : INT := 3;", "v3 : LTIME;", "E0204"),
        ("v3 : INT := 3;", "v3 : ARRAY[5..1] OF INT;", "E0405"),
    ] {
        let (line, found) = change(from, to);
        assert_eq!(found, [(code, line)], "{from} to {to}");
    }
    // A name that is written differently in its declaration: once for the whole POU.
    let (_, found) = change("v3 : INT := 3;", "v33 : INT := 3;");
    assert!((1..=2).contains(&found.len()), "{found:?}");
}
