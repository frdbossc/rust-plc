//! Multi-task scenario runner tests: I/O isolation, STOP dropping open runs, unfinished-task
//! failure notes, left-out start reporting, and multi-PROGRAM variable lookup.

use plc_lang::{compile_tasks, Limits, SourceFile, TaskSpec};
use plc_testing::runner::run;
use plc_testing::scenario::parse;
use plc_vm::Artifact;

fn compile_multi(source: &str, tasks: &[TaskSpec], limits: Limits) -> Artifact {
    let file = SourceFile {
        path: "src/main.st".to_string(),
        text: source.as_bytes().to_vec(),
    };
    let output = compile_tasks(&[file], &limits, tasks);
    let artifact = output
        .artifact
        .unwrap_or_else(|| panic!("{:?}", output.diagnostics));
    Artifact::decode(&artifact.encode()).unwrap()
}

fn task(name: &str, every_scans: u32, programs: &[&str]) -> TaskSpec {
    TaskSpec {
        name: name.to_string(),
        every_scans,
        programs: programs.iter().map(|s| (*s).to_string()).collect(),
    }
}

#[test]
fn slow_task_output_variables_read_from_io_bytes_not_stale_machine_data() {
    let source = "
PROGRAM Fast
VAR
    FastOut AT %QX0.0 : BOOL;
    Ticks : INT;
END_VAR
    Ticks := Ticks + 1;
    FastOut := %IX0.0;
END_PROGRAM

PROGRAM Slow
VAR
    SlowOut AT %QX0.1 : BOOL;
    I : INT;
    Sum : DINT;
    Done : BOOL;
END_VAR
    SlowOut := TRUE;
    FOR I := 1 TO 40 DO
        Sum := Sum + I;
    END_FOR;
    Done := TRUE;
END_PROGRAM
";
    let limits = Limits {
        steps_per_slice: 40,
        ..Limits::default()
    };
    let artifact = compile_multi(
        source,
        &[task("fast", 1, &["Fast"]), task("slow", 10, &["Slow"])],
        limits,
    );

    // In scan 1, Fast finishes and sets %QX0.0, while Slow sets SlowOut := TRUE in its local I/O
    // image before pausing inside its FOR loop. Machine::data() still holds Slow's local I/O
    // image, so SlowOut MUST be read from IoBytes (false until Slow's run ends).
    let text = r#"
name = "slow outputs wait for end of run"
[[step]]
set = { "%IX0.0" = true }
run_ms = 1
expect = { "Fast.FastOut" = true, "%QX0.0" = true, "Slow.SlowOut" = false, "%QX0.1" = false, "Slow.Done" = false }
[[step]]
run_ms = 20
expect = { "Slow.Done" = true, "Slow.SlowOut" = true, "%QX0.1" = true }
"#;
    let scenario = parse("tests/slow_io.toml", text, &artifact).unwrap();
    let result = run(&scenario, &artifact, 1000);
    assert!(result.passed, "{:?} {:?}", result.failures, result.error);
}

#[test]
fn restart_stop_drops_open_slow_task_run() {
    let source = "
PROGRAM Fast
VAR
    Ticks : INT;
END_VAR
    Ticks := Ticks + 1;
END_PROGRAM

PROGRAM Slow
VAR
    Starts : INT;
    Ends : INT;
    I : INT;
    Acc : DINT;
END_VAR
    Starts := Starts + 1;
    FOR I := 1 TO 30 DO
        Acc := Acc + I;
    END_FOR;
    Ends := Ends + 1;
END_PROGRAM
";
    let limits = Limits {
        steps_per_slice: 40,
        ..Limits::default()
    };
    let artifact = compile_multi(
        source,
        &[task("fast", 1, &["Fast"]), task("slow", 20, &["Slow"])],
        limits,
    );

    // Step 1 (1 scan): Slow starts (Starts = 1) and pauses mid-loop (Ends = 0).
    // Step 2 (restart = "stop", 1 scan): drop_runs() drops the open run and resets tick = 0, so
    // Slow starts fresh from statement 1 in scan 1 after restart (Starts = 2, Ends = 0).
    // Without drop_runs(), Slow would have continued its paused run without incrementing Starts.
    let text = r#"
name = "stop drops open run"
[[step]]
run_ms = 1
expect = { "Slow.Starts" = 1, "Slow.Ends" = 0 }
[[step]]
restart = "stop"
run_ms = 1
expect = { "Slow.Starts" = 2, "Slow.Ends" = 0 }
[[step]]
run_ms = 15
expect = { "Slow.Starts" = 2, "Slow.Ends" = 1 }
"#;
    let scenario = parse("tests/stop_drops.toml", text, &artifact).unwrap();
    let result = run(&scenario, &artifact, 1000);
    assert!(result.passed, "{:?} {:?}", result.failures, result.error);
}

#[test]
fn failed_expect_notes_unfinished_task_for_program_vars_and_outputs() {
    let source = "
VAR_GLOBAL
    GlobalLamp AT %QX0.2 : BOOL;
END_VAR

PROGRAM Press
VAR
    Count : INT;
    FastLamp AT %QX0.0 : BOOL;
END_VAR
    Count := Count + 1;
    FastLamp := FALSE;
END_PROGRAM

PROGRAM Quality
VAR
    Samples : INT;
    SlowLamp AT %QX0.1 : BOOL;
END_VAR
    Samples := Samples + 1;
    SlowLamp := TRUE;
    GlobalLamp := TRUE;
END_PROGRAM
";
    let artifact = compile_multi(
        source,
        &[
            task("press", 1, &["Press"]),
            task("quality", 10, &["Quality"]),
        ],
        Limits::default(),
    );

    // Step 1 runs scan 1 (both Press and Quality run and end).
    // Step 2 runs scan 2 only: Press ends a run, Quality does NOT start or end a run.
    let text = r#"
name = "unfinished task note"
[[step]]
run_ms = 1
expect = { "Press.Count" = 1, "Quality.Samples" = 1 }
[[step]]
run_ms = 1
expect = { "Quality.Samples" = 2, "Quality.SlowLamp" = false, "%QX0.1" = false, "GlobalLamp" = false, "Press.Count" = 99, "%QX0.0" = true }
"#;
    let scenario = parse("tests/notes.toml", text, &artifact).unwrap();
    let result = run(&scenario, &artifact, 1000);
    assert!(!result.passed);
    assert_eq!(result.failures.len(), 6, "{:?}", result.failures);

    let note_of = |target: &str| {
        result
            .failures
            .iter()
            .find(|f| f.target == target)
            .unwrap_or_else(|| panic!("missing failure for {target}"))
            .note
            .as_deref()
    };

    assert_eq!(
        note_of("Quality.Samples"),
        Some("PROGRAM Quality (task \"quality\") has not ended a run in this step")
    );
    assert_eq!(
        note_of("Quality.SlowLamp"),
        Some("PROGRAM Quality (task \"quality\") has not ended a run in this step")
    );
    assert_eq!(
        note_of("%QX0.1"),
        Some("task \"quality\" has not ended a run in this step")
    );
    assert_eq!(
        note_of("GlobalLamp"),
        Some("task \"quality\" has not ended a run in this step")
    );
    // Press DID end a run in step 2, so its variable and output get no unfinished-task note.
    assert_eq!(note_of("Press.Count"), None);
    assert_eq!(note_of("%QX0.0"), None);
}

#[test]
fn small_slice_reports_left_out_starts_in_result() {
    let source = "
PROGRAM Fast
VAR
    Ticks : INT;
END_VAR
    Ticks := Ticks + 1;
END_PROGRAM

PROGRAM Quality
VAR
    I : INT;
    Acc : DINT;
    Done : INT;
END_VAR
    FOR I := 1 TO 60 DO
        Acc := Acc + I;
    END_FOR;
    Done := Done + 1;
END_PROGRAM
";
    let limits = Limits {
        steps_per_slice: 40,
        ..Limits::default()
    };
    let artifact = compile_multi(
        source,
        &[task("fast", 1, &["Fast"]), task("quality", 2, &["Quality"])],
        limits,
    );

    // Quality starts every 2 scans, but its loop takes more than 2 scans with a 40-step slice,
    // so subsequent starts are left out while the run is still open.
    let text = r#"
name = "left out starts"
[[step]]
run_ms = 12
expect = { "Fast.Ticks" = 12 }
"#;
    let scenario = parse("tests/left_out.toml", text, &artifact).unwrap();
    let result = run(&scenario, &artifact, 1000);
    assert!(result.passed, "{:?} {:?}", result.failures, result.error);
    assert_eq!(result.left_out.len(), 1, "{:?}", result.left_out);
    assert_eq!(result.left_out[0].task, "quality");
    assert!(
        result.left_out[0].count >= 2,
        "expected left_out >= 2, got {:?}",
        result.left_out
    );
}

#[test]
fn multi_program_variable_lookup_and_suggestions() {
    let source = "
VAR_GLOBAL
    Shared : INT;
END_VAR

PROGRAM Alpha
VAR
    AVal : INT;
END_VAR
    AVal := 10;
    Shared := 7;
END_PROGRAM

PROGRAM Beta
VAR
    BVal : INT;
END_VAR
    BVal := 20;
END_PROGRAM
";
    let artifact = compile_multi(
        source,
        &[task("t1", 1, &["Alpha"]), task("t2", 1, &["Beta"])],
        Limits::default(),
    );

    let text = r#"
name = "multi program vars"
[[step]]
run_ms = 1
expect = { "Alpha.AVal" = 10, "Beta.BVal" = 20, "Shared" = 7 }
"#;
    let scenario = parse("tests/multi.toml", text, &artifact).unwrap();
    let result = run(&scenario, &artifact, 1000);
    assert!(result.passed, "{:?}", result.failures);

    // Missing prefix suggests the right PROGRAM for both Alpha and Beta.
    let bad_a = "name = \"x\"\n[[step]]\nexpect = { \"AVal\" = 1 }\n";
    let errs_a = parse("tests/a.toml", bad_a, &artifact).unwrap_err();
    assert!(
        errs_a[0].message.contains("Alpha.AVal"),
        "{:?}",
        errs_a[0].message
    );

    let bad_b = "name = \"x\"\n[[step]]\nexpect = { \"BVal\" = 1 }\n";
    let errs_b = parse("tests/b.toml", bad_b, &artifact).unwrap_err();
    assert!(
        errs_b[0].message.contains("Beta.BVal"),
        "{:?}",
        errs_b[0].message
    );
}
