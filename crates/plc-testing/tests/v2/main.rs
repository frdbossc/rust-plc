//! Loading and running scenario files, with paths, byte addresses and values of all types.

mod vm;

use std::sync::Arc;

use plc_testing::v2::report::{Reading, ScenarioResult};
use plc_testing::v2::runner::{run, scans};
use plc_testing::v2::scenario::{parse, Scenario};
use plc_vm::v2::memory::DATA_START;
use plc_vm::v2::{
    Artifact, Block, Elementary, IntType, LineEntry, Lines, Math2, MemType, Op, Place, Plain,
};

use vm::builder::{load, store, Builder};
use vm::names::{Names, NONE};

/// ```text
/// Edge(CLK := %IX0.1);  IF Edge.Q THEN Count := Count + 1; END_IF;
/// Level := INT_TO_REAL(%IW64) / 3.0;
/// Delay(IN := %IX0.0, PT := T#50ms);  Done := Delay.Q;  %QX0.0 := Done;
/// Result := %IW64 * 2 + %ID80;        (AT %QW64)
/// Mode := Auto;  Name := 'abc';
/// ```
/// With `stops`, a division by zero follows.
fn program_that(stops: bool) -> Artifact {
    let mut n = Names::new();
    let int = n.elementary(Elementary::Int);
    let ulint = n.elementary(Elementary::Ulint);
    let real = n.elementary(Elementary::Real);
    let bool = n.elementary(Elementary::Bool);
    let text = n.text(5);
    let mode = n.enumeration("Mode", &[("Off", 0), ("Auto", 1)]);
    let edge = n.standard(Block::RTrig);
    let ton = n.standard(Block::Ton);
    let count = n.var("Count", int, NONE);
    let level = n.var("Level", real, NONE);
    let done = n.var("Done", bool, NONE);
    let edge = n.var("Edge", edge, NONE);
    let delay = n.var("Delay", ton, NONE);
    let mode = n.var("Mode", mode, NONE);
    let name = n.var("Name", text, NONE);
    n.var("Big", ulint, NONE);
    let list = n.array(&[(1, 2)], int);
    n.var("List", list, NONE);
    n.at("Result", int, Place::Byte(96 + 64));

    let mut b = Builder::new();
    b.var(&vec![0; (n.end - DATA_START) as usize]);
    let (bit, word) = (MemType::Bool, MemType::I16);
    let ty = IntType::I16;
    b.op(load(MemType::U8, 0))
        .op(Op::BitGet { bit: 1 })
        .op(store(bit, edge));
    b.op(Op::Addr { at: edge }).op(Op::RunBlock {
        block: Block::RTrig,
    });
    let end = b.label();
    b.op(load(bit, edge + 1)).op(Op::JumpF { to: end });
    b.op(load(word, count))
        .op(Op::PushI { value: 1 })
        .op(Op::Add { ty });
    b.op(store(word, count)).place(end);
    b.op(load(word, 64)).op(Op::IToF { unsigned: false });
    b.op(Op::PushF {
        bits: 3f32.to_bits(),
    });
    b.op(Op::Math2F { math: Math2::Div })
        .op(store(MemType::F32, level));
    b.op(load(MemType::U8, 0))
        .op(Op::BitGet { bit: 0 })
        .op(store(bit, delay));
    b.op(Op::PushI { value: 50_000_000 })
        .op(store(MemType::I64, delay + 8));
    b.op(Op::Addr { at: delay })
        .op(Op::RunBlock { block: Block::Ton });
    b.op(load(bit, delay + 1)).op(store(bit, done));
    b.op(load(bit, done))
        .op(load(MemType::U8, 96))
        .op(Op::BitSet { bit: 0 });
    b.op(store(MemType::U8, 96));
    b.op(load(word, 64))
        .op(Op::PushI { value: 2 })
        .op(Op::Mul { ty });
    b.op(load(MemType::I32, 80))
        .op(Op::Add { ty })
        .op(store(word, 96 + 64));
    b.op(Op::PushI { value: 1 }).op(store(word, mode));
    let constant = b.text(3, "abc");
    b.op(Op::Addr { at: constant }).op(Op::Addr { at: name });
    b.op(Op::StrCopy { dst: 5, src: 3 });
    if stops {
        b.op(Op::PushI { value: 1 }).op(Op::PushI { value: 0 });
        b.op(Op::Div { ty }).op(Op::Drop);
    }
    b.op(Op::Ret);
    let artifact = Artifact {
        program: Arc::new(b.build()),
        symbols: Arc::new(n.build()),
        lines: Arc::new(Lines {
            files: vec!["src/main.st".to_string()],
            entries: vec![LineEntry {
                pc: 0,
                file: 0,
                line: 7,
            }],
        }),
        source_hash: [0; 32],
    };
    Artifact::decode(&artifact.encode()).unwrap()
}

fn program() -> Artifact {
    program_that(false)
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
    refused("", 2, "no set, run_ms or expect");
    refused("tolerance = 1", 2, "no set, run_ms or expect");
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
    let artifact = program_that(true);
    let text = "name = \"x\"\n[[step]]\nrun_ms = 100\nexpect = { \"%QX0.0\" = false }\n";
    let scenario = parse("tests/a.toml", text, &artifact).unwrap();
    let result = run(&scenario, &artifact, 2000);
    assert!(!result.passed);
    assert_eq!(result.simulated_ms, 2.0);
    let error = "the program stopped at 2 ms: F0002: division by zero, at src/main.st:7 in Main";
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
