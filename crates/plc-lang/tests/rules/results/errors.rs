//! Chapters 11 and 12.

use plc_lang::{compile, Limits, SourceFile};
use plc_vm::Artifact;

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

/// The deepest program that the parser accepts goes through the compiler and the VM.
#[test]
fn as_deep_as_it_gets() {
    let parts = "FUNCTION F : INT VAR_INPUT a, b : INT; END_VAR F := a + b; END_FUNCTION
        FUNCTION G : STRING VAR_INPUT s : STRING; END_VAR G := s; END_FUNCTION";
    let around = |front: &str, middle: &str, back: &str| {
        format!("{}{middle}{}", front.repeat(60), back.repeat(60))
    };
    let statements = [
        around("IF n >= 0 THEN ", "n := n + 1;", " END_IF"),
        around("CASE n OF 0..9: ", "n := n + 1;", " END_CASE"),
        around("REPEAT ", "n := n + 1;", " UNTIL TRUE END_REPEAT"),
        format!("n := {};", around("(1 + ", "n", ")")),
        format!("n := {} - 60;", around("F(1, ", "n + 1", ")")),
        format!("b := {};", around("NOT ", "b", "")),
        format!("s := {};", around("CONCAT('a', ", "s", ")")),
        format!("s := {};", around("G(", "s", ")")),
        // `G` and `IN0` wait on the stack, two for each level.
        format!("s := {}s{};", "SEL(b, 'x', ".repeat(31), ")".repeat(31)),
        format!("n := {}n{};", "SEL(b, 1, ".repeat(31), ")".repeat(31)),
        format!("n := {};", around("a[", "0", "]")),
    ];
    for statement in statements {
        let variables = "n : INT; b : BOOL; s : STRING; a : ARRAY[0..1] OF INT;";
        Plc::with(parts, variables, &statement).scan();
    }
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
                &format!("n := {text};\nn := 1 +\n F(1, 2, 3, 4, 5, 6, 7, 8);\nn := {text};")
            )
        )
    };
    let mut plc = Plc::new(&nested(9, "n"));
    plc.scan();
    // 63 values and then one more is fine, two is not.
    assert_eq!(
        refused(&nested(9, "n / n"), Limits::default()),
        [("E0602", 6), ("E0602", 9)]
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
    // 20,000 times 20 instructions in each of three blocks, of which only the ones that are
    // called count.
    for (calls, errors) in [
        ("x(); y();", vec![]),
        ("x(); y(); z();", vec![("E0601", 1)]),
    ] {
        let main = format!("PROGRAM Main VAR x : B0; y : B1; z : B2; END_VAR {calls} END_PROGRAM");
        let mut files = vec![source("src/a.st", &main)];
        for i in 0..3 {
            let block = many.replace("PROGRAM Main", &format!("FUNCTION_BLOCK B{i}"));
            let block = block.replace("END_PROGRAM", "END_FUNCTION_BLOCK");
            files.push(source(&format!("src/{i}.st"), &block));
        }
        let output = compile(&files, &Limits::default());
        let mut found = short(&output.diagnostics);
        found.retain(|(code, _)| *code != "W0102");
        assert_eq!(found, errors);
        assert_eq!(output.artifact.is_some(), errors.is_empty());
    }
}

// R-12.2.1
#[test]
fn constants_that_just_do_not_fit() {
    // `b` needs 56 bytes at a place that divides by 8, so 64 bytes with `a`.
    let text = "VAR_GLOBAL CONSTANT a : ARRAY[0..0] OF BYTE := [1]; b : ARRAY[0..6] OF LINT := [7(1)]; END_VAR
        PROGRAM P %QB0 := a[BYTE_TO_INT(%IB0)]; %QX1.0 := b[BYTE_TO_INT(%IB1)] = 1; %QB2 := 1; END_PROGRAM";
    for memory in 0..100 {
        let limits = Limits {
            memory,
            ..Limits::default()
        };
        let output = compile(&[source("src/a.st", text)], &limits);
        let codes: Vec<_> = output.diagnostics.iter().map(|d| d.code).collect();
        let expected: &[&str] = if memory < 64 { &["E0603"] } else { &[] };
        assert_eq!(codes, expected, "{memory}");
    }
}

// R-12.1.9
#[test]
fn too_many_names() {
    let files = |types: usize, names: usize, call: &str| {
        let mut files = Vec::new();
        for i in 0..types {
            let names: Vec<_> = (0..names).map(|n| format!("m{n}")).collect();
            let text = format!(
                "TYPE T{i} : STRUCT {} : BOOL; END_STRUCT; END_TYPE",
                names.join(", ")
            );
            files.push(source(&format!("src/t{i}.st"), &text));
        }
        let all: String = (0..types).map(|i| format!("v{i} : T{i};\n")).collect();
        let main = format!(
            "FUNCTION F VAR {all} END_VAR END_FUNCTION
            FUNCTION_BLOCK B VAR {all} END_VAR END_FUNCTION_BLOCK
            PROGRAM Main VAR {} END_VAR {call} END_PROGRAM",
            if call.is_empty() { "b : B;" } else { "" }
        );
        files.push(source("src/a.st", &main));
        files
    };
    let found = |files: &[SourceFile]| {
        let output = compile(files, &Limits::default());
        let mut codes: Vec<_> = output.diagnostics.iter().map(|d| d.code).collect();
        codes.retain(|code| *code != "W0102");
        if let Some(artifact) = output.artifact {
            assert_eq!(Artifact::decode(&artifact.encode()).map(drop), Ok(()));
        }
        codes
    };
    // 50 types with their members, `B` with 50 variables, `Main` with its type and `b`: 249,954
    // names, and then 50 more.
    assert_eq!(found(&files(50, 4_997, "")), [""; 0]);
    assert_eq!(found(&files(50, 4_998, "")), ["E0601"]);
    // The variables of `F` have no path, so they don't count.
    assert_eq!(found(&files(50, 4_998, "F();")), [""; 0]);
}

/// Files with 10,000 of `count` lines each, between a head and an end.
fn in_files(count: usize, head: &str, line: &dyn Fn(usize) -> String, end: &str) -> Vec<String> {
    let starts = (0..count).step_by(10_000);
    let files = starts.map(|start| {
        let lines = (start..count.min(start + 10_000)).map(line);
        let head = head.replace("{n}", &start.to_string());
        format!("{head}{}{end}", lines.collect::<String>())
    });
    files.collect()
}

/// The same with a FUNCTION for each file, and a PROGRAM that calls them.
fn in_functions(count: usize, variables: &str, line: &dyn Fn(usize) -> String) -> Vec<String> {
    let head = format!("FUNCTION Part{{n}} VAR {variables} END_VAR\n");
    let mut files = in_files(count, &head, line, "END_FUNCTION");
    let calls = (0..count).step_by(10_000).map(|n| format!("Part{n}();"));
    files.push(format!(
        "PROGRAM Main {} END_PROGRAM",
        calls.collect::<String>()
    ));
    files
}

// R-12.1.10
#[test]
fn too_many_of_one_kind() {
    let pous = |count: usize| {
        // With the PROGRAM.
        let function = |i: usize| format!("FUNCTION F{i} END_FUNCTION\n");
        let mut files = in_files(count - 1, "", &function, "");
        let calls: String = (0..count - 1).map(|i| format!("F{i}();\n")).collect();
        files.push(format!("PROGRAM Main\n{calls}END_PROGRAM"));
        files
    };
    let cases =
        |count: usize| in_functions(count, "i : INT;", &|_| "CASE i OF 1: ; END_CASE\n".into());
    let in_outs = |count: usize| {
        // One FUNCTION with all of them, and for too many two with half of them each.
        let function = |name: &str, count: usize| {
            let names: Vec<_> = (0..count).map(|i| format!("a{i}")).collect();
            let given = vec!["x"; count].join(", ");
            let names = names.join(", ");
            let text = format!("FUNCTION {name} VAR_IN_OUT {names} : BOOL; END_VAR END_FUNCTION");
            (text, format!("{name}({given});\n"))
        };
        let half = if count == 65_536 { 0 } else { count / 2 };
        let (first, call_first) = function("F", count - half);
        let (second, call_second) = match half {
            0 => (String::new(), String::new()),
            _ => function("G", half),
        };
        let main = main_with("x : BOOL;", &(call_first + &call_second));
        vec![first, second, main]
    };
    let indexes = |count: usize| {
        // Two kinds in each array, because there are at most 65,536 types.
        let is_single = |i: usize| 2 * i + 1 == count;
        let array = |i: usize| match is_single(i) {
            true => format!("a{i} : ARRAY[{i}..{i}] OF BOOL;\n"),
            false => format!("a{i} : ARRAY[{i}..{i}, -{0}..-{0}] OF BOOL;\n", i + 1),
        };
        let one = |i: usize| match is_single(i) {
            true => format!("a{i}[n] := TRUE;\n"),
            false => format!("a{i}[n, n] := TRUE;\n"),
        };
        let mut files = in_files(count.div_ceil(2), "VAR_GLOBAL\n", &array, "END_VAR");
        files.extend(in_functions(count.div_ceil(2), "n : DINT;", &one));
        files
    };
    let kinds: [&(dyn Fn(usize) -> Vec<String> + Sync); 4] = [&pous, &cases, &in_outs, &indexes];
    std::thread::scope(|scope| {
        for (kind, texts) in kinds.into_iter().enumerate() {
            scope.spawn(move || {
                for (count, expected) in [(65_536, &[][..]), (65_537, &["E0601"])] {
                    let texts = texts(count);
                    let files = texts.iter().enumerate();
                    let files: Vec<_> = files
                        .map(|(i, text)| source(&format!("src/{i}.st"), text))
                        .collect();
                    let output = compile(&files, &Limits::default());
                    let codes: Vec<_> = output.diagnostics.iter().map(|d| d.code).collect();
                    assert_eq!(codes, expected, "kind {kind}, {count}");
                }
            });
        }
    });
}

// R-12.1.12
#[test]
fn too_many_rows_of_instances() {
    let text = |elements: u32, ty: &str| {
        format!(
            "FUNCTION_BLOCK A VAR n : BYTE; END_VAR METHOD M n := 1; END_METHOD END_FUNCTION_BLOCK
            FUNCTION_BLOCK B EXTENDS A METHOD OVERRIDE M n := 2; END_METHOD END_FUNCTION_BLOCK
            FUNCTION_BLOCK Pair VAR x, y : A; END_VAR END_FUNCTION_BLOCK
            FUNCTION F VAR_IN_OUT a : A; END_VAR a.M(); END_FUNCTION
            PROGRAM Main VAR b : B; list : ARRAY[1..{elements}] OF {ty}; END_VAR
            F(b); END_PROGRAM"
        )
    };
    let codes = |text: &str| {
        let output = compile(&[source("src/a.st", text)], &Limits::default());
        if let Some(artifact) = output.artifact {
            assert_eq!(Artifact::decode(&artifact.encode()).map(drop), Ok(()));
        }
        let codes = output.diagnostics.iter().map(|d| d.code);
        codes.filter(|code| *code != "W0102").collect::<Vec<_>>()
    };
    // Two for each element, and one for `b`.
    assert_eq!(codes(&text(131_071, "Pair")), [""; 0]);
    assert_eq!(codes(&text(131_072, "Pair")), ["E0601"]);
    assert_eq!(codes(&text(600_000, "A")), [""; 0]);
}

// R-12.1.8
#[test]
fn what_is_not_called_is_not_in_the_program() {
    let text = "FUNCTION_BLOCK Large VAR a : ARRAY[1..2000000] OF LREAL; i : INT; END_VAR a[i] := 1.0; END_FUNCTION_BLOCK
        FUNCTION F VAR a : ARRAY[1..2000000] OF BYTE; END_VAR Large2(); END_FUNCTION
        FUNCTION Large2 VAR a : ARRAY[1..2000000] OF BYTE; END_VAR END_FUNCTION
        FUNCTION G END_FUNCTION
        PROGRAM Main G(); END_PROGRAM";
    let mut plc = Plc::new(text);
    plc.scan();
    let names = plc
        .artifact
        .program
        .functions
        .iter()
        .map(|f| f.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["G", "Main"]);
    let text = text.replace("1..2000000] OF LREAL", "1..8000000] OF LREAL");
    assert_eq!(refused(&text, Limits::default()), [("E0603", 1)]);
}

/// What only the emitter finds stands between the warnings of the checker.
#[test]
fn errors_and_warnings_are_in_the_order_of_the_text() {
    let sum = format!("n := {}n{};", "SEL(b, 1, ".repeat(40), ")".repeat(40));
    let text = format!(
        "FUNCTION_BLOCK A VAR t : TON; END_VAR END_FUNCTION_BLOCK\nPROGRAM Main\nVAR b : BOOL; n : INT; a : A; END_VAR\n{sum}\na();\nEND_PROGRAM\nVAR_GLOBAL u : TON; END_VAR"
    );
    let found = refused(&text, Limits::default());
    assert_eq!(found, [("W0102", 1), ("E0602", 4), ("W0102", 7)]);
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

/// Temporary variables only need memory while their call is open. So those of two FUNCTIONs that
/// are called one after the other share it.
// R-12.2.1
#[test]
fn the_memory_of_calls() {
    let function = |name: &str, calls: &str| {
        format!("FUNCTION {name} VAR a : ARRAY[1..40000] OF BYTE; END_VAR a[1] := 1; {calls} END_FUNCTION\n")
    };
    let limits = Limits {
        memory: 64 * 1024,
        ..Limits::default()
    };
    let bytes = |text: &str| {
        let output = compile(&[source("src/a.st", text)], &limits);
        let artifact = output.artifact?;
        assert_eq!(Artifact::decode(&artifact.encode()).map(drop), Ok(()));
        Some(artifact.program.memory_len - artifact.program.frames)
    };
    let beside = function("F", "") + &function("G", "") + "PROGRAM Main F(); G(); F(); END_PROGRAM";
    assert_eq!(bytes(&beside), Some(40_000));
    let inside = function("F", "G();") + &function("G", "") + "PROGRAM Main F(); END_PROGRAM";
    assert_eq!(bytes(&inside), None);
    assert_eq!(refused(&inside, limits), [("E0603", 3)]);
    // The parameters of `H`, 2 and 4 bytes, stand behind the variable of the PROGRAM.
    let small = "FUNCTION H : DINT VAR_INPUT n : INT; END_VAR VAR t : LINT; END_VAR H := n; END_FUNCTION
        PROGRAM Main VAR x : DINT; END_VAR VAR_TEMP b : BOOL; END_VAR x := H(1) + H(2); END_PROGRAM";
    assert_eq!(bytes(small), Some(8 + 16));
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
        let mut machine = plc_vm::Machine::new(artifact.program);
        let result = machine.scan(0, &mut plc_vm::IoBytes::default());
        // Four for the statement, one for the end.
        assert_eq!(result.is_ok(), fits, "{steps}");
    }
}
