//! Loading and running scenario files.

use std::fs;

use plc_lang::compile;
use plc_testing::report::{Reading, ScenarioResult};
use plc_testing::runner::{run, scans};
use plc_testing::scenario::{files, load, parse, Scenario};
use plc_vm::{Artifact, Op, VmProgram};

const SOURCE: &str = "
VAR
    Count : INT;
    Level : REAL;
    Done : BOOL;
    Seen : BOOL;
END_VAR
Seen := R_TRIG(0, %IX0.1);
IF Seen THEN Count := Count + 1; END_IF;
Level := %IW0 / 3.0;
Done := TON(0, %IX0.0, 50);
%QX0.0 := Done;
%QW0 := %IW0 * 2 + %ENC0;
";

fn program() -> Artifact {
    compile(SOURCE).unwrap()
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
    refused("expect = { \"IW0\" = 1 }", 3, "an address starts with %");
    refused("set = { \"%IX9.0\" = true }", 3, "invalid address");
    refused("expect = { \"%MW0\" = 1 }", 3, "invalid address");
    refused("set = { \"%QX0.0\" = true }", 3, "is an output");
    refused("set = { \"%QW0\" = 1 }", 3, "is an output");
    refused("set = { \"Count\" = 1 }", 3, "Count is a variable");
    refused("set = { \"%IX0.0\" = 1 }", 3, "takes true or false");
    refused("set = { \"%IW0\" = 1.5 }", 3, "takes a whole number");
    refused("set = { \"%IW0\" = 3000000000 }", 3, "takes a whole number");
    refused("expect = { \"Count\" = true }", 3, "takes a whole number");
    refused("expect = { \"Done\" = \"yes\" }", 3, "takes true or false");
    refused("expect = { \"Level\" = nan }", 3, "takes a finite number");
    refused("run_ms = -1", 3, "run_ms is -1");
    refused("run_ms = 3600001", 3, "run_ms is 3600001");
    refused("run_ms = 1\ntolerance = -0.5", 4, "tolerance");
    refused("run_ms = 1.5", 3, "");
    refused("", 2, "no set, run_ms or expect");
    refused("tolerance = 1", 2, "no set, run_ms or expect");
    refused("run = 1", 3, "unknown field \"run\"");
    refused(
        "set = { \"%IX0.0\" = true, \"%ix0.0\" = true }",
        3,
        "%IX0.0 is set twice",
    );
    refused(
        "expect = { \"count\" = 1, \"Count\" = 1 }",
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
         expect = { \"Done\" = false }\n",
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
    let text = "name = \"x\"\n[[step]]\nrun_ms = 10\n[[step]]\nexpect = { \"Done\" = false }\n";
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
expect = { "%QX0.0" = true, "Done" = true, "%IX0.0" = true }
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
set = { "%IX0.1" = true, "%IW0" = 10, "%ENC0" = 5 }
expect = { "Count" = 1, "%QW0" = 25, "%IW0" = 10, "%ENC0" = 5 }
[[step]]
run_ms = 100
expect = { "count" = 1, "%qw0" = 25 }
"#;
    let scenario = scenario(text);
    for _ in 0..2 {
        let result = run(&scenario, &program(), 1000);
        assert!(result.passed, "{:?}", result.failures);
    }
}

#[test]
fn reals_compare_with_the_tolerance() {
    let check = |expected: &str, tolerance: &str| {
        let text = format!(
            "name = \"x\"\n[[step]]\nset = {{ \"%IW0\" = 10 }}\n\
             expect = {{ \"Level\" = {expected} }}\n{tolerance}"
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
set = { "%IW0" = 3 }
expect = { "Count" = 7, "Level" = 1.0, "%QX0.0" = true }
[[step]]
expect = { "Count" = 9 }
"#;
    let result = result(text, 1000);
    assert!(!result.passed);
    assert_eq!(result.simulated_ms, 6.0);
    assert_eq!(result.error, None);
    let found: Vec<_> = result
        .failures
        .iter()
        .map(|f| (f.step, f.line, f.target.as_str(), f.expected, f.actual))
        .collect();
    assert_eq!(
        found,
        [
            (2, 6, "Count", Reading::Int(7), Reading::Int(0)),
            (2, 6, "%QX0.0", Reading::Bool(true), Reading::Bool(false)),
        ]
    );
}

/// The language has no loops, so only a hand-made program can exceed its step budget.
#[test]
fn a_run_time_error_fails_with_the_simulated_time() {
    let mut vm = VmProgram::empty();
    vm.push(Op::Jump(0)).unwrap();
    let artifact = Artifact::new(vm, Vec::new(), [0; 32]);
    let text = "name = \"x\"\n[[step]]\nrun_ms = 100\nexpect = { \"%QX0.0\" = false }\n";
    let scenario = parse("tests/a.toml", text, &artifact).unwrap();
    let result = run(&scenario, &artifact, 2000);
    assert!(!result.passed);
    assert_eq!(result.simulated_ms, 2.0);
    let error = result.error.unwrap();
    assert!(error.contains("at 2 ms"), "{error}");
    assert!(error.contains("too many steps"), "{error}");
}
