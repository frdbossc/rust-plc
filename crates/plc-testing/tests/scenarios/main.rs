//! Loading and running scenario files, with paths, byte addresses and values of all types.

use std::fs;

use plc_lang::{compile, Limits, SourceFile};
use plc_testing::report::{Reading, ScenarioResult};
use plc_testing::runner::{run, scans};
use plc_testing::scenario::{files, load, parse, Scenario};
use plc_vm::{Artifact, Plain};

const SOURCE: &str = "TYPE Step : (Off, Auto); END_TYPE
PROGRAM Main
VAR
    Count : INT;
    Level : REAL;
    Done : BOOL;
    Edge : R_TRIG;
    Delay : TON;
    Mode : Step;
    Name : STRING[5];
    Big : ULINT;
    List : ARRAY[1..2] OF INT;
    Raw AT %IW64 : INT;
    Position AT %ID80 : DINT;
    Result AT %QW64 : INT;
END_VAR
    Edge(CLK := %IX0.1);
    IF Edge.Q THEN Count := Count + 1; END_IF;
    Level := Raw / 3.0;
    Delay(IN := %IX0.0, PT := T#50ms);
    Done := Delay.Q;
    %QX0.0 := Done;
    Result := DINT_TO_INT(Raw * 2 + Position);
    Mode := Step#Auto;
    Name := 'abc';
END_PROGRAM
";

fn compiled(source: &str) -> Artifact {
    let file = SourceFile {
        path: "src/main.st".to_string(),
        text: source.into(),
    };
    let output = compile(&[file], &Limits::default());
    let artifact = output
        .artifact
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics));
    Artifact::decode(&artifact.encode()).unwrap()
}

fn program() -> Artifact {
    compiled(SOURCE)
}

fn scenario(text: &str) -> Scenario {
    parse("tests/a.toml", text, &program()).unwrap()
}

fn result(text: &str, period_us: u64) -> ScenarioResult {
    run(&scenario(text), &program(), period_us)
}

/// Every problem of a file as `line: message`.
fn problems(text: &str) -> Vec<String> {
    parse("tests/a.toml", text, &program())
        .unwrap_err()
        .into_iter()
        .map(|p| {
            assert_eq!(p.file, "tests/a.toml");
            format!("{}: {}", p.line.unwrap(), p.message)
        })
        .collect()
}

#[track_caller]
fn refused(body: &str, line: usize, part: &str) {
    // The second step checks something, as every file has to.
    let text =
        format!("name = \"x\"\n[[step]]\n{body}\n[[step]]\nexpect = {{ \"%QX0.0\" = false }}\n");
    let found = problems(&text);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].starts_with(&format!("{line}: ")) && found[0].contains(part),
        "{found:?}"
    );
}

#[test]
fn every_rule_names_its_line() {
    refused("set = { \"Nope\" = 1 }", 3, "there is no variable \"Nope\"");
    refused(
        "expect = { \"Nope\" = 1 }",
        3,
        "there is no variable \"Nope\"",
    );
    refused("expect = { \"IW64\" = 1 }", 3, "an address starts with %");
    refused("set = { \"%IX9.0\" = true }", 3, "invalid address");
    refused("expect = { \"%MW64\" = 1 }", 3, "invalid address");
    refused("set = { \"%QX0.0\" = true }", 3, "is an output");
    refused("set = { \"%QW64\" = 1 }", 3, "is an output");
    refused(
        "set = { \"Main.Count\" = 1 }",
        3,
        "Main.Count is a variable",
    );
    refused("set = { \"%IX0.0\" = 1 }", 3, "takes true or false");
    refused("set = { \"%IW64\" = 1.5 }", 3, "takes a whole number from ");
    refused(
        "set = { \"%IW64\" = 3000000000 }",
        3,
        "takes a whole number from ",
    );
    refused(
        "expect = { \"Main.Count\" = true }",
        3,
        "takes a whole number from ",
    );
    refused(
        "expect = { \"Main.Done\" = \"yes\" }",
        3,
        "takes true or false",
    );
    refused(
        "expect = { \"Main.Level\" = nan }",
        3,
        "takes a finite number",
    );
    let text = "but there is Main.Count";
    refused("expect = { \"count\" = 1 }", 3, text);
    refused("set = { \"%IW1\" = 1 }", 3, "channel 1 is %IW66 now");
    let text = "Main.List is ARRAY[1..2] OF INT. Only its parts";
    refused("expect = { \"Main.List\" = 1 }", 3, text);
    let text = "Main.Mode takes one of Off, Auto";
    refused("expect = { \"Main.Mode\" = 1 }", 3, text);
    let text = "Main.Delay.PT takes a time such as";
    refused("expect = { \"Main.Delay.PT\" = 50 }", 3, text);
    refused(
        "expect = { \"Main.Count\" = [1] }",
        3,
        "takes a whole number",
    );
    refused("run_ms = -1", 3, "run_ms is -1");
    refused("run_ms = 3600001", 3, "run_ms is 3600001");
    refused("run_ms = 1\ntolerance = -0.5", 4, "tolerance");
    refused("run_ms = 1.5", 3, "");
    refused("", 2, "no restart, set, run_ms or expect");
    refused("tolerance = 1", 2, "no restart, set, run_ms or expect");
    refused("restart = \"warm\"", 3, "warm");
    refused("run = 1", 3, "unknown field \"run\"");
    refused(
        "set = { \"%IX0.0\" = true, \"%ix0.0\" = true }",
        3,
        "%IX0.0 is set twice",
    );
    refused(
        "expect = { \"main.count\" = 1, \"Main.Count\" = 1 }",
        3,
        "is expected twice",
    );
}

#[test]
fn file_level_rules() {
    assert_eq!(problems("name = \"x\""), ["1: the file has no steps"]);
    assert!(problems("[[step]]\nrun_ms = 1")[0].contains("name"));
    assert!(problems("name = \"x\"\nsteps = 1")[0].starts_with("2: unknown field"));
    assert!(problems("name = \"x\"\n[[step]\n")[0].starts_with("2: "));
}

#[test]
fn a_scenario_has_to_check_something() {
    let text = "name = \"x\"\n[[step]]\nset = { \"%IX0.0\" = true }\nrun_ms = 5\n";
    assert_eq!(
        problems(text),
        ["1: no step has an expect, so the file checks nothing"]
    );
    refused("expect = {}", 3, "expect is empty");
    refused("run_ms = 1\nset = {}", 4, "set is empty");
    refused("[step.expect]", 3, "expect is empty");
}

#[test]
fn every_toml_file_under_tests_is_found() {
    let dir = std::env::temp_dir().join(format!("plc-testing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("tests/sub/deeper")).unwrap();
    for file in [
        "a.toml",
        "B.TOML",
        "sub/c.Toml",
        "sub/deeper/e.toml",
        "sub-x.toml",
        "notes.md",
    ] {
        fs::write(dir.join("tests").join(file), "").unwrap();
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("nowhere", dir.join("tests/d.toml")).unwrap();
        std::os::unix::fs::symlink(".", dir.join("tests/sub/loop")).unwrap();
        std::os::unix::fs::symlink("nowhere", dir.join("tests/z-folder")).unwrap();
    }
    fs::create_dir(dir.join("tests/empty.toml")).unwrap();
    let found = files(&dir).unwrap();
    let broken: Vec<_> = ["tests/d.toml", "tests/empty.toml"]
        .iter()
        .map(|file| load(&dir, file, &program()).unwrap_err())
        .collect();
    fs::remove_dir_all(&dir).unwrap();

    let mut expected = vec![
        "tests/B.TOML",
        "tests/a.toml",
        "tests/empty.toml",
        "tests/sub/c.Toml",
        "tests/sub/deeper/e.toml",
        "tests/sub-x.toml",
    ];
    if cfg!(unix) {
        expected.insert(2, "tests/d.toml");
        expected.push("tests/z-folder");
    }
    assert_eq!(found, expected);
    for problems in broken {
        assert!(
            problems[0].message.starts_with("cannot read"),
            "{problems:?}"
        );
    }
}

#[test]
fn all_semantic_problems_are_reported() {
    let text = "name = \"x\"\n[[step]]\nrun_ms = -1\n\n[[step]]\nexpect = { \"A\" = 1,\n}\n";
    assert_eq!(problems(text).len(), 2, "{:?}", problems(text));
}

#[test]
fn run_ms_boundaries_are_accepted() {
    scenario(
        "name = \"x\"\n[[step]]\nrun_ms = 0\n[[step]]\nrun_ms = 3600000\n\
         expect = { \"Main.Done\" = false }\n",
    );
}

#[test]
fn scans_round_up_and_are_at_least_one() {
    assert_eq!(scans(0, 1000), 1);
    assert_eq!(scans(1, 1000), 1);
    assert_eq!(scans(10, 3000), 4);
    assert_eq!(scans(9, 3000), 3);
    assert_eq!(scans(1, 250), 4);
    assert_eq!(scans(1, 1_000_000), 1);
    assert_eq!(scans(3_600_000, 250), 14_400_000);
}

#[test]
fn simulated_time_counts_whole_scans() {
    let text =
        "name = \"x\"\n[[step]]\nrun_ms = 10\n[[step]]\nexpect = { \"Main.Done\" = false }\n";
    assert_eq!(result(text, 3000).simulated_ms, 15.0);
    assert_eq!(result(text, 250).simulated_ms, 10.25);
}

#[test]
fn a_timer_runs_on_over_several_steps() {
    let text = r#"
name = "timer"
[[step]]
set = { "%IX0.0" = true }
run_ms = 30
expect = { "%QX0.0" = false }
[[step]]
run_ms = 20
expect = { "%QX0.0" = false }
[[step]]
run_ms = 1
expect = { "%QX0.0" = true, "Main.Done" = true, "%IX0.0" = true }
[[step]]
set = { "%IX0.0" = false }
expect = { "%QX0.0" = false }
"#;
    let result = result(text, 1000);
    assert!(result.passed, "{:?}", result.failures);
    assert_eq!(result.simulated_ms, 52.0);
}

#[test]
fn inputs_keep_their_value_and_each_run_starts_fresh() {
    let text = r#"
name = "count"
[[step]]
set = { "%IX0.1" = true, "%IW64" = 10, "%ID80" = 5 }
expect = { "Main.Count" = 1, "%QW64" = 25, "%IW64" = 10, "%ID80" = 5 }
[[step]]
run_ms = 100
expect = { "main.count" = 1, "%qw64" = 25 }
"#;
    let scenario = scenario(text);
    for _ in 0..2 {
        let result = run(&scenario, &program(), 1000);
        assert!(result.passed, "{:?}", result.failures);
    }
}

#[test]
fn a_restart_turns_the_outputs_off_and_keeps_what_the_plc_keeps() {
    let artifact = compiled(
        "PROGRAM Main
VAR Lamp AT %QX0.0 : BOOL; WasOn : BOOL; Count : INT; Now : TIME; END_VAR
VAR RETAIN Saved : INT; END_VAR
    WasOn := Lamp;
    Lamp := TRUE;
    Count := Count + 1;
    Saved := Saved + 1;
    Now := TIME();
END_PROGRAM",
    );
    let check = |restart: &str, count: u32, now: &str| {
        let text = format!(
            r#"name = "x"
[[step]]
run_ms = 5
expect = {{ "Main.WasOn" = true, "Main.Count" = 5, "Main.Now" = "T#4ms" }}
[[step]]
restart = "{restart}"
expect = {{ "Main.WasOn" = false, "Main.Count" = {count}, "Main.Saved" = 6, "Main.Now" = "{now}" }}
"#
        );
        let scenario = parse("tests/a.toml", &text, &artifact).unwrap();
        let result = run(&scenario, &artifact, 1000);
        assert!(result.passed, "{:?}", result.failures);
    };
    check("stop", 6, "T#5ms");
    check("power", 1, "T#4ms");
}

#[test]
fn lines_are_right_with_every_line_end_and_quick_in_a_long_file() {
    let step = "[[step]]\r\nexpect = { \"Main.Count\" = 0 }\n\n";
    let steps = 30_000;
    let mut text = format!("name = \"x\"\n{}", step.repeat(steps));
    let scenario = scenario(&text);
    let last = &scenario.steps[steps - 1].expect[0];
    assert_eq!(last.line, 3 * steps);
    text.push_str("[[step]]\nexpect = { \"Nope\" = 0 }");
    let line = 3 * steps + 3;
    assert!(problems(&text)[0].starts_with(&format!("{line}: ")));
}

#[test]
fn reals_compare_with_the_tolerance() {
    let check = |expected: &str, tolerance: &str| {
        let text = format!(
            "name = \"x\"\n[[step]]\nset = {{ \"%IW64\" = 10 }}\n\
             expect = {{ \"Main.Level\" = {expected} }}\n{tolerance}"
        );
        result(&text, 1000).passed
    };
    assert!(check("3.333", ""));
    assert!(!check("3.33", ""));
    assert!(check("3.33", "tolerance = 0.01"));
    assert!(check("3", "tolerance = 1"));
    assert!(!check("3.333", "tolerance = 0"));
}

#[test]
fn all_failed_checks_of_one_step_then_stop() {
    let text = r#"name = "x"
[[step]]
run_ms = 5
[[step]]
set = { "%IW64" = 3 }
expect = { "Main.Count" = 7, "Main.Level" = 1.0, "%QX0.0" = true }
[[step]]
expect = { "Main.Count" = 9 }
"#;
    let result = result(text, 1000);
    assert!(!result.passed);
    assert_eq!(result.simulated_ms, 6.0);
    assert_eq!(result.error, None);
    let found: Vec<_> = result
        .failures
        .iter()
        .map(|f| {
            (
                f.step,
                f.line,
                f.target.as_str(),
                f.expected.clone(),
                f.actual.clone(),
            )
        })
        .collect();
    assert_eq!(
        found,
        [
            (
                2,
                6,
                "Main.Count",
                Reading(Plain::Integer(7)),
                Reading(Plain::Integer(0))
            ),
            (
                2,
                6,
                "%QX0.0",
                Reading(Plain::Bool(true)),
                Reading(Plain::Bool(false))
            ),
        ]
    );
}

#[test]
fn a_run_time_error_fails_with_the_time_and_the_place() {
    let artifact =
        compiled(&SOURCE.replace("    Mode := ", "    Count := 1 / Count;\n    Mode := "));
    let text = "name = \"x\"\n[[step]]\nrun_ms = 100\nexpect = { \"%QX0.0\" = false }\n";
    let scenario = parse("tests/a.toml", text, &artifact).unwrap();
    let result = run(&scenario, &artifact, 2000);
    assert!(!result.passed);
    assert_eq!(result.simulated_ms, 2.0);
    let error = "the program stopped at 2 ms: F0002: division by zero, at src/main.st:24 in Main";
    assert_eq!(result.error.as_deref(), Some(error));
}

#[test]
fn values_of_every_type() {
    let text = r#"
name = "types"
[[step]]
set = { "%IW64" = -32768, "%ID84" = -2147483648, "%IW66" = -1 }
expect = { "Main.Mode" = "auto", "Main.Name" = "abc", "Main.Delay.PT" = "T#50ms", "Main.Big" = 0, "Main.List[2]" = 0, "%IW66" = -1, "%ID84" = -2147483648 }
[[step]]
expect = { "Main.Mode" = "Off", "Main.Name" = "abd", "Main.Delay.PT" = "T#1s", "Main.Big" = "1" }
"#;
    let result = result(text, 1000);
    let found: Vec<_> = result
        .failures
        .iter()
        .map(|f| {
            format!(
                "{}: {} is {}",
                f.target,
                f.expected.clone(),
                f.actual.clone()
            )
        })
        .collect();
    let expected = [
        r#"Main.Mode: "Off" is "Auto""#,
        r#"Main.Name: "abd" is "abc""#,
        r#"Main.Delay.PT: "T#1s" is "T#50ms""#,
        r#"Main.Big: "1" is "0""#,
    ];
    assert_eq!(found, expected);
}
