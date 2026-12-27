//! Wrong programs: the code and the line of the error.

use plc_lang::{codes, compile, Diagnostic};
use plc_vm::MAX_VM_OPS;

fn error(source: &str) -> Diagnostic {
    let start: String = source.chars().take(200).collect();
    let mut errors = match compile(source) {
        Ok(_) => panic!("compiled without an error:\n{start}"),
        Err(errors) => errors,
    };
    assert_eq!(errors.len(), 1, "{start}");
    errors.remove(0)
}

#[track_caller]
fn check(code: &str, line: u32, source: &str) {
    let e = error(source);
    let start: String = source.chars().take(200).collect();
    assert_eq!((e.code, e.line), (code, line), "{e}\n{start}");
}

#[test]
fn reading_the_text() {
    check(codes::UNEXPECTED_CHARACTER, 2, "%QW0 := 1;\n%QW0 := 1 ? 2;");
    check(codes::UNEXPECTED_CHARACTER, 1, "%QW0 := é;");
    check(codes::BAD_NUMBER, 2, "\n%QW0 := 1.2.3;");
    check(codes::BAD_NUMBER, 2, "\n%QW0 := 2147483649;");
    check(codes::BAD_NUMBER, 2, "\n%QW0 := 99999999999999999999;");
    let huge = "9".repeat(400);
    check(codes::BAD_NUMBER, 2, &format!("\n%QW0 := {huge}.0;"));
}

#[test]
fn cr_lf_and_crlf_each_end_one_line() {
    for end in ["\n", "\r", "\r\n"] {
        let source = format!("// a{end}{end}%QW0 := ?;");
        check(codes::UNEXPECTED_CHARACTER, 3, &source);
    }
}

#[test]
fn characters_that_can_hide_code_are_refused() {
    for c in [
        '\u{0}',
        '\u{b}',
        '\u{c}',
        '\u{1b}',
        '\u{85}',
        '\u{ad}',
        '\u{61c}',
        '\u{180e}',
        '\u{200b}',
        '\u{200d}',
        '\u{200e}',
        '\u{2028}',
        '\u{2029}',
        '\u{202e}',
        '\u{2060}',
        '\u{2066}',
        '\u{2069}',
        '\u{feff}',
        '\u{e0041}',
    ] {
        let name = format!("U+{:04X}", u32::from(c));
        for source in [format!("\n%QW0 := 1;{c}"), format!("\n// a{c}%QW0 := 1;")] {
            let e = error(&source);
            assert_eq!((e.code, e.line), (codes::UNEXPECTED_CHARACTER, 2), "{name}");
            assert!(e.message.contains(&name), "{e}");
        }
    }
    // Text in a comment that is what it looks like stays allowed.
    compile("\t// 20 °C – é µ ✓\n%QW0 := 1;\t// ⚠\u{fe0f}").unwrap();
}

#[test]
fn the_lowest_int_needs_its_minus() {
    check(codes::BAD_NUMBER, 2, "\n%QW0 := 2147483648;");
    check(codes::BAD_NUMBER, 2, "\n%QW0 := 1 - 2147483648;");
    check(codes::BAD_NUMBER, 2, "\n%QW0 := -(2147483648);");
}

#[test]
fn malformed_addresses() {
    for address in [
        "%", "%IX0", "%IX0.", "%IX.0", "%IX0.0.0", "%IX0.0a", "%QXa.0", "%IW", "%IW0.0", "%QWx",
        "%ENC", "%MW0", "%IB0",
    ] {
        check(codes::BAD_ADDRESS, 2, &format!("\n%QW0 := {address};"));
    }
}

#[test]
fn addresses_outside_the_process_image() {
    for address in [
        "%IX8.0",
        "%IX0.8",
        "%QX20.0",
        "%QX7.8",
        "%IW8",
        "%IW9",
        "%QW8",
        "%ENC4",
        "%ENC7",
        "%IW256",
        "%IX99999999999.0",
    ] {
        check(codes::NO_SUCH_ADDRESS, 2, &format!("\n%QW0 := {address};"));
        check(codes::NO_SUCH_ADDRESS, 2, &format!("\n{address} := 1;"));
    }
    assert!(error("%QX20.0 := TRUE;").message.contains("%QX7.7"));
}

#[test]
fn syntax() {
    // Something is missing: the line where it should have been.
    check(codes::SYNTAX, 1, "%QW0 := 1\n%QW1 := 2;");
    check(codes::SYNTAX, 1, "%QW0 := 1\n\n\n");
    check(codes::SYNTAX, 2, "\n%QW0 := (1 + 2;\n%QW1 := 2;");
    check(codes::SYNTAX, 2, "\nIF TRUE\n%QW1 := 2; END_IF;");
    check(codes::SYNTAX, 2, "\n%QW0 = 1;\n");
    check(codes::SYNTAX, 1, "VAR a\nINT; END_VAR");
    // Something is wrong: its own line.
    check(codes::SYNTAX, 2, "%QW0 :=\n* 2;");
    check(codes::SYNTAX, 2, "%QW0 := 1;\n5 := 2;\n");
    check(codes::SYNTAX, 2, "VAR\n5 : INT; END_VAR");
    check(codes::SYNTAX, 2, "%QW0 := 1;\nEND_IF;");
    check(codes::SYNTAX, 2, "%QW0 := 1;\nELSE\n");
    check(codes::SYNTAX, 2, "%QW0 := 1;\nVAR a : INT; END_VAR");
    check(codes::SYNTAX, 2, "%QW0 := 1 +\nTHEN;");
    check(
        codes::SYNTAX,
        3,
        "IF TRUE THEN\nELSE\nELSIF TRUE THEN\nEND_IF;",
    );
}

#[test]
fn blocks_that_are_not_closed() {
    check(codes::NOT_CLOSED, 2, "\nIF TRUE THEN\n%QW0 := 1;\n\n");
    check(
        codes::NOT_CLOSED,
        2,
        "\nIF TRUE THEN\nIF TRUE THEN\nEND_IF;\n",
    );
    check(codes::NOT_CLOSED, 2, "\nVAR a : INT;\nb : INT;\n");
}

#[test]
fn deep_nesting_is_an_error_and_not_a_stack_overflow() {
    const DEEP: usize = 100_000;
    let repeated = |part: &str| part.repeat(DEEP);
    for source in [
        format!("\n%QW0 := {}1{};", repeated("("), repeated(")")),
        format!("\n%QX0.0 := {}TRUE;", repeated("NOT ")),
        format!("\n%QW0 := {}1;", repeated("- ")),
        format!("\n%QW0 := {}1;", repeated("-(")),
        format!("\n{}", repeated("IF TRUE THEN ")),
        format!("\nIF TRUE THEN ELSE {}", repeated("IF TRUE THEN ELSE ")),
        format!("\n%QX0.0 := {}", repeated("NOT (")),
    ] {
        check(codes::NESTED_TOO_DEEP, 2, &source);
    }
}

#[test]
fn nesting_up_to_the_limit_compiles() {
    let parens = |n: usize| format!("%QW0 := {}1{};", "(".repeat(n), ")".repeat(n));
    compile(&parens(64)).unwrap();
    check(codes::NESTED_TOO_DEEP, 1, &parens(65));
    let ifs = |n: usize| format!("{}{}", "IF TRUE THEN ".repeat(n), "END_IF;".repeat(n));
    compile(&ifs(64)).unwrap();
    check(codes::NESTED_TOO_DEEP, 1, &ifs(65));
}

#[test]
fn long_flat_programs_do_not_overflow_the_stack() {
    let sum = "1+".repeat(100_000);
    check(codes::PROGRAM_TOO_LARGE, 2, &format!("\n%QW0 := {sum}1;\n"));
    let branches = "ELSIF TRUE THEN ".repeat(100_000);
    check(
        codes::PROGRAM_TOO_LARGE,
        2,
        &format!("\nIF TRUE THEN {branches}END_IF;"),
    );
}

#[test]
fn names() {
    check(
        codes::UNDECLARED,
        3,
        "VAR a : INT; END_VAR\na := 1;\nb := 2;\na := 3;",
    );
    check(codes::UNDECLARED, 3, "%QW0 := 1;\n%QW0 :=\nb;\n");
    check(
        codes::DUPLICATE_NAME,
        3,
        "VAR\na : INT;\na : BOOL;\nEND_VAR",
    );
    check(
        codes::DUPLICATE_NAME,
        3,
        "VAR Ab : INT;\nEND_VAR VAR RETAIN\naB : INT; END_VAR",
    );
    for name in [
        "if", "THEN", "End_If", "var", "true", "bool", "INT", "ton", "TOF", "R_trig", "f_trig",
        "Pid", "while", "mod",
    ] {
        check(
            codes::RESERVED_NAME,
            2,
            &format!("VAR\n{name} : INT;\nEND_VAR"),
        );
    }
    // Directly after VAR it would be the mark for retained variables.
    check(
        codes::RESERVED_NAME,
        2,
        "VAR a : INT;\nretain : INT; END_VAR",
    );
    check(codes::UNKNOWN_TYPE, 2, "VAR\na : TIME;\nEND_VAR");
    check(codes::UNKNOWN_TYPE, 2, "VAR\na : ;\nEND_VAR");

    let long = |n: usize| format!("VAR\n{} : INT;\nEND_VAR", "a".repeat(n));
    compile(&long(128)).unwrap();
    check(codes::NAME_TOO_LONG, 2, &long(129));
}

#[test]
fn too_many_variables() {
    for (ty, limit) in [("BOOL", 64), ("INT", 64), ("REAL", 32)] {
        // Also far more than a u8 can count.
        for count in [limit + 1, 300] {
            let variables: String = (0..count).map(|i| format!("v{i} : {ty};\n")).collect();
            let e = error(&format!("VAR\n{variables}END_VAR"));
            assert_eq!(e.code, codes::TOO_MANY_VARIABLES);
            assert_eq!(e.line, limit + 2);
            assert!(e.message.contains(&format!("limit is {limit}")), "{e}");
        }
    }
}

#[test]
fn bool_is_not_a_number() {
    for expression in [
        "%IX0.0 + 1",
        "1 + %IX0.0",
        "TRUE * 2.0",
        "2.0 / TRUE",
        "1 - TRUE",
        "-TRUE",
        "- %IX0.0",
        "TRUE",
        "TRUE = TRUE",
        "TRUE < 1",
        "1 = TRUE",
        "PID(0, TRUE, 1, 1, 0, 0)",
        "PID(0, 1, TRUE, 1, 0, 0)",
    ] {
        check(
            codes::TYPE_MISMATCH,
            2,
            &format!("\n%QW0 := {expression};\n"),
        );
    }
}

#[test]
fn a_number_is_not_a_bool() {
    for expression in [
        "1",
        "1.0",
        "NOT 1",
        "TRUE AND 1",
        "1 AND TRUE",
        "1.0 OR TRUE",
        "TRUE XOR 0",
        "TON(0, 1, 5)",
        "TOF(0, 1, 5)",
        "R_TRIG(0, 1)",
        "F_TRIG(0, 1)",
    ] {
        check(
            codes::TYPE_MISMATCH,
            2,
            &format!("\n%QX0.0 := {expression};\n"),
        );
    }
    check(codes::TYPE_MISMATCH, 2, "\nIF 1 THEN\nEND_IF;");
    check(
        codes::TYPE_MISMATCH,
        3,
        "\nIF TRUE THEN\nELSIF 1 THEN\nEND_IF;",
    );
    check(
        codes::TYPE_MISMATCH,
        3,
        "VAR a : BOOL; b : REAL; END_VAR\nb := 1;\na := b;\nb := 2;",
    );
    check(
        codes::TYPE_MISMATCH,
        2,
        "VAR b : REAL; END_VAR\nb := TRUE;\nb := 2;",
    );
}

#[test]
fn a_type_error_is_on_the_line_of_the_operand() {
    check(codes::TYPE_MISMATCH, 3, "%QW0 := 1\n+\nTRUE\n;");
    check(codes::TYPE_MISMATCH, 1, "%QW0 := TRUE\n+\n1\n;");
    check(codes::TYPE_MISMATCH, 2, "%QX0.0 := NOT\n5\n;");
    check(codes::TYPE_MISMATCH, 2, "%QX0.0 :=\n5\n+ 3;");
}

#[test]
fn inputs_can_not_be_written() {
    for address in ["%IX0.0", "%IW0", "%ENC0"] {
        check(
            codes::NOT_WRITABLE,
            2,
            &format!("\n{address} := 1;\n%QW0 := 1;"),
        );
    }
}

#[test]
fn two_calls_with_one_id() {
    for (one, two) in [
        ("%QX0.0 := TON(3, %IX0.0, 5)", "%QX0.1 := TON(3, %IX0.1, 5)"),
        ("%QX0.0 := TOF(3, %IX0.0, 5)", "%QX0.1 := tof(3, %IX0.1, 5)"),
        ("%QX0.0 := R_TRIG(3, %IX0.0)", "%QX0.1 := R_TRIG(3, %IX0.1)"),
        ("%QX0.0 := F_TRIG(3, %IX0.0)", "%QX0.1 := F_TRIG(3, %IX0.1)"),
        (
            "%QW0 := PID(3, 1, 2, 1, 0, 0)",
            "%QW1 := PID(3, 1, 2, 1, 0, 0)",
        ),
    ] {
        let source = format!("\n{one};\n\n{two};\n");
        check(codes::DUPLICATE_BLOCK_ID, 4, &source);
        assert!(error(&source).message.contains("line 2"));
        // Also in branches that never run together.
        check(
            codes::DUPLICATE_BLOCK_ID,
            4,
            &format!("IF TRUE THEN\n{one};\nELSE\n{two};\nEND_IF;"),
        );
    }
    check(
        codes::DUPLICATE_BLOCK_ID,
        2,
        "%QX0.0 := TON(0,\nTON(0, TRUE, 5), 5);",
    );
}

#[test]
fn block_arguments() {
    for call in [
        "TON(16, TRUE, 5)",
        "TOF(8, TRUE, 5)",
        "R_TRIG(16, TRUE)",
        "F_TRIG(8, TRUE)",
        "TON(-1, TRUE, 5)",
        "TON(1.0, TRUE, 5)",
        "TON(256, TRUE, 5)",
        "TON(TRUE, TRUE, 5)",
        "TON()",
    ] {
        check(codes::BAD_BLOCK_ID, 2, &format!("\n%QX0.0 := {call};"));
    }
    check(codes::BAD_BLOCK_ID, 2, "\n%QW0 := PID(4, 1, 1, 1, 0, 0);");
    for call in [
        "TON(0, TRUE, 5.0)",
        "TON(0, TRUE, -5)",
        "TOF(0, TRUE, %IW0)",
    ] {
        check(codes::BAD_PARAMETER, 2, &format!("\n%QX0.0 := {call};"));
    }
    // 1e39 fits a REAL but not a gain.
    let large = format!("1{}.0", "0".repeat(39));
    for gain in ["%IW0", "TRUE", &large] {
        check(
            codes::BAD_PARAMETER,
            2,
            &format!("\n%QW0 := PID(0, 1, 1, {gain}, 0, 0);"),
        );
    }
    check(codes::UNKNOWN_BLOCK, 2, "\n%QW0 := ABC(1);");
    check(codes::UNKNOWN_BLOCK, 2, "\n%QW0 := TRUE(1);");
    check(codes::SYNTAX, 2, "\n%QX0.0 := TON(0, TRUE);");
    check(codes::SYNTAX, 2, "\n%QX0.0 := R_TRIG(0, TRUE, 5);");
}

#[test]
fn a_program_that_is_too_large() {
    let line = "%QX0.0 := TRUE;\n";
    let e = error(&line.repeat(300));
    assert_eq!(e.code, codes::PROGRAM_TOO_LARGE);
    assert_eq!(e.line as usize, MAX_VM_OPS / 2 + 1);
    // Only the last instruction doesn't fit.
    let e = error(&line.repeat(MAX_VM_OPS / 2));
    assert_eq!(e.code, codes::PROGRAM_TOO_LARGE);
    assert_eq!(e.line as usize, MAX_VM_OPS / 2);
}

#[test]
fn an_expression_that_needs_too_much_stack() {
    // Each level keeps two values that wait for the part in parentheses.
    let level = "1+1*(";
    let source = format!("\n%QW0 := {}1{};\n", level.repeat(33), ")".repeat(33));
    check(codes::EXPRESSION_TOO_COMPLEX, 2, &source);
    let source = format!("%QW0 := {}1{};", level.repeat(31), ")".repeat(31));
    compile(&source).unwrap();
}

#[test]
fn an_error_reads_well() {
    assert_eq!(
        error("VAR a : INT; END_VAR\nb := 1;").to_string(),
        "line 2: 'b' is not declared in VAR ... END_VAR [E0301]"
    );
    assert_eq!(
        error("%QW0 := 1\n%QW1 := 2;").to_string(),
        "line 1: expected ';' before '%QW1' [E0201]"
    );
}
