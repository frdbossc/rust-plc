//! Chapters 11 and 12.

use plc_lang::v2::{compile, Limits};

use crate::run::*;
use crate::support::{main_with, short, source};

// R-11.1.2, R-11.2.2
#[test]
fn the_place_of_an_error() {
    // Both examples of the rule, each in its own file.
    let main = "PROGRAM Main\nVAR\n    mixers : ARRAY[1..3] OF Mixer;\n    a : ARRAY[1..10] OF INT;\n    i : INT := 10;\nEND_VAR\n\n\n\n\n\nmixers[1](n := 1); mixers[2](n := 0);\n    i := i + 1;\n    a[i] := 1;\nEND_PROGRAM\n";
    let mixer = format!(
        "FUNCTION_BLOCK Mixer\nVAR_INPUT n : INT; END_VAR\nVAR x : INT; END_VAR\n{}x := 1;\nx := 100\n    / n;\nEND_FUNCTION_BLOCK\n",
        "\n".repeat(25)
    );
    let files = [source("src/main.st", main), source("src/mixer.st", &mixer)];
    let mut plc = Plc::of(&files);
    assert_eq!(
        plc.fault(),
        "F0002: division by zero, at src/mixer.st:31 in Mixer (Main.mixers[2])"
    );
    assert_eq!(plc.show("Main.mixers[2].x"), "1");
    let main = main.replace("n := 0", "n := 2");
    let mut plc = Plc::of(&[source("src/main.st", &main), source("src/mixer.st", &mixer)]);
    assert_eq!(
        plc.fault(),
        "F0001: index 11 is outside 1..10, at src/main.st:14 in Main"
    );
}

#[test]
fn the_line_of_an_error_in_a_long_statement() {
    let parts = "FUNCTION F : INT VAR_INPUT a, b : INT; END_VAR F := a / b; END_FUNCTION
FUNCTION_BLOCK In VAR_INPUT n : INT; END_VAR n2 := F(1, n); END_FUNCTION_BLOCK VAR_GLOBAL n2 : INT; g : In; END_VAR
FUNCTION_BLOCK Out VAR_INPUT n : INT; END_VAR VAR a : ARRAY[0..1] OF In; END_VAR a[1](n := n); END_FUNCTION_BLOCK";
    let mut plc = Plc::with(
        parts,
        "a : ARRAY[1..2] OF INT; i : INT := 3; x : INT;",
        "x := 5 +\n  a[1] * 3\n  - a[2 *\n i];",
    );
    assert!(plc
        .fault()
        .starts_with("F0001: index 6 is outside 1..2, at src/a.st:10 in Main"));
    let mut plc = Plc::with(parts, "o : Out;", "o(n := 0);");
    // The error is in a FUNCTION, which has no instance.
    assert_eq!(plc.fault(), "F0002: division by zero, at src/a.st:1 in F");
}

// R-11.2.3
#[test]
fn a_step_of_zero() {
    let mut plc = Plc::main("i, step : INT;", "FOR i := 1 TO 3 BY step DO END_FOR;");
    assert_eq!(
        plc.fault(),
        "F0003: the step of a FOR is 0, at src/a.st:5 in Main"
    );
}

#[test]
fn after_an_error_the_next_scan_starts_at_the_first_statement() {
    let mut plc = Plc::main(
        "n, m, z : INT;",
        "n := n + 1; IF n < 3 THEN z := 1 / z; END_IF; m := m + 1;",
    );
    assert!(plc.fault().starts_with("F0002"));
    assert!(plc.fault().starts_with("F0002"));
    plc.scan();
    assert_eq!(plc.show_all(&["Main.n", "Main.m"]), "3 1");
}

/// Code and line of all errors of `compile`.
fn refused(text: &str, limits: Limits) -> Vec<(&'static str, u32)> {
    let output = compile(&[source("src/a.st", text)], &limits);
    assert_eq!(output.artifact, None);
    short(&output.diagnostics)
}

// R-12.1.3
#[test]
fn values_at_the_same_time() {
    let parts =
        "FUNCTION F : INT VAR_INPUT a, b, c, d, e, i, g, h : INT; END_VAR F := a; END_FUNCTION";
    // Each level holds seven values below the next one.
    let nested = |levels: usize, last: &str| {
        let mut text = last.to_string();
        for _ in 0..levels {
            text = format!("F(n / n, n / n, n / n, n / n, n / n, n / n, n / n, {text})");
        }
        format!(
            "{parts}\n{}",
            main_with(
                "n : INT := 1;",
                &format!("n := {text};\nn := 1 +\n F(1, 2, 3, 4, 5, 6, 7, 8);")
            )
        )
    };
    let mut plc = Plc::new(&nested(9, "n"));
    plc.scan();
    // 63 values and then one more is fine, two is not.
    assert_eq!(
        refused(&nested(9, "n / n"), Limits::default()),
        [("E0602", 6)]
    );
}

// R-12.1.5
#[test]
fn too_many_instructions() {
    // Two instructions for each statement, one for the end.
    let text = |statements| main_with("a, b : INT;", &"a := b;".repeat(statements));
    let output = compile(&[source("src/a.st", &text(100_000))], &Limits::default());
    assert_eq!(output.artifact.map(|a| a.program.code.len()), Some(200_001));
    let long = "a := b + b + b + b + b + b + b + b + b + b;".repeat(20_000);
    let many = main_with("a, b : INT;", &long);
    let files: Vec<_> = (0..3)
        .map(|i| {
            let block = many.replace("PROGRAM Main", &format!("FUNCTION_BLOCK B{i}"));
            source(
                &format!("src/{i}.st"),
                &block.replace("END_PROGRAM", "END_FUNCTION_BLOCK"),
            )
        })
        .chain([source("src/a.st", "PROGRAM Main END_PROGRAM")])
        .collect();
    // 20,000 times 20 instructions in each of three blocks.
    let output = compile(&files, &Limits::default());
    assert_eq!(short(&output.diagnostics), [("E0601", 1)]);
    assert!(compile(&files[1..], &Limits::default()).artifact.is_some());
}

#[test]
fn the_memory_of_a_program() {
    let limits = Limits {
        memory: 64 * 1024,
        ..Limits::default()
    };
    for (size, fits) in [(65_536 - 8, true), (65_536, true), (65_537, false)] {
        let text = main_with(&format!("a : ARRAY[1..{size}] OF BYTE;"), ";");
        let output = compile(&[source("src/a.st", &text)], &limits);
        assert_eq!(output.artifact.is_some(), fits, "{size}");
    }
    // Constants and temporary variables count too.
    for text in [
        "PROGRAM Main VAR a : ARRAY[1..40000] OF BYTE; END_VAR VAR_TEMP b : ARRAY[1..40000] OF BYTE; END_VAR END_PROGRAM",
        "PROGRAM Main VAR a : ARRAY[1..40000] OF BYTE; END_VAR VAR CONSTANT b : ARRAY[1..40000] OF BYTE := [1]; END_VAR a[1] := b[1]; END_PROGRAM",
        "VAR_GLOBAL a : ARRAY[1..100000] OF LREAL; END_VAR PROGRAM Main END_PROGRAM",
    ] {
        assert_eq!(refused(text, limits), [("E0603", 1)], "{text}");
        assert!(compile(&[source("src/a.st", text)], &Limits::default()).artifact.is_some());
    }
}

#[test]
fn the_steps_of_a_scan() {
    let text = main_with("a, b, c : INT;", "a := b + c;");
    for (steps, fits) in [(5, true), (4, false)] {
        let limits = Limits {
            steps_per_scan: steps,
            ..Limits::default()
        };
        let artifact = compile(&[source("src/a.st", &text)], &limits)
            .artifact
            .expect("a program");
        let mut machine = plc_vm::v2::Machine::new(artifact.program);
        let result = machine.scan(0, &mut plc_vm::v2::IoBytes::default());
        // Four for the statement, one for the end.
        assert_eq!(result.is_ok(), fits, "{steps}");
    }
}
