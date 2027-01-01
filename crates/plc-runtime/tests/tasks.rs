//! End-to-end tests of tasks in the runtime: online change wait & timeout (R-16.7.1, R-16.7.3),
//! Modbus output atomicity & fault/STOP/bus-loss/watchdog safety, F0008, status, `/metrics`,
//! `WARN Tasks`, `INFO Program`, and trace `tasks_run`.

mod common;
#[path = "../../plc-fieldbus/tests/device/mod.rs"]
mod device;

use std::thread;
use std::time::{Duration, Instant};

use common::{compile_with, machine_limits, Plc, Project, OFF};
use device::Device;
use plc_lang::{Limits, TaskSpec};
use plc_runtime::state::State;
use serde_json::{json, Value as Json};

fn task(name: &str, every_scans: u32, programs: &[&str]) -> TaskSpec {
    TaskSpec {
        name: name.to_string(),
        every_scans,
        programs: programs.iter().map(|p| (*p).to_string()).collect(),
    }
}

fn slice_limits(steps_per_slice: u32) -> Limits {
    Limits {
        steps_per_slice,
        ..machine_limits()
    }
}

// R-16.7.1
#[test]
fn online_change_waits_for_slow_task_logs_event_times_out_at_8s_and_stop_takes_it_at_once() {
    let project = Project::new("VAR Init : INT; END_VAR Init := Init + 1;");
    let plc = project.start();

    // 1. Short wait (~300 ms): online change waits while fast keeps running, logs INFO Program,
    //    reports status.change, and succeeds without losing values.
    let slow_short = "
PROGRAM Fast
VAR Count : DINT; END_VAR
    Count := Count + 1;
END_PROGRAM

PROGRAM Quality
VAR Done, i, Acc : DINT; END_VAR
    FOR i := 1 TO 6000 DO
        Acc := Acc + 1;
    END_FOR;
    Done := Done + 1;
END_PROGRAM
";
    let replacement_v1 = "
PROGRAM Fast
VAR Count : DINT; Tag : INT := 7; END_VAR
    Count := Count + 1;
END_PROGRAM

PROGRAM Quality
VAR Done : DINT; END_VAR
    Done := Done + 1;
END_PROGRAM
";
    let tasks_short = [
        task("fast", 1, &["Fast"]),
        task("quality", 100, &["Quality"]),
    ];
    let prog_short = compile_with(slow_short, &slice_limits(1_000), &tasks_short);
    let prog_v1 = compile_with(replacement_v1, &slice_limits(1_000), &tasks_short);
    plc.call("PUT", "/api/program", &prog_short.encode()).ok();

    // Wait until `quality` is open.
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());
    let fast_before = plc.variable("Fast.Count").as_i64().unwrap();

    let v1_bytes = prog_v1.encode();
    let mut saw_waiting = false;
    thread::scope(|scope| {
        let upload = scope.spawn(|| plc.call("PUT", "/api/program", &v1_bytes));
        let start = Instant::now();
        while !upload.is_finished() {
            let s = plc.get("/api/status");
            if let Some(ch) = s["change"].as_object() {
                assert_eq!(ch["waits_for"], json!(["quality"]));
                assert!(ch["since_ms"].is_u64());
                saw_waiting = true;
            }
            assert!(start.elapsed() < common::DEADLINE);
            thread::sleep(Duration::from_millis(10));
        }
        upload.join().unwrap().ok();
    });
    assert!(saw_waiting, "expected /api/status to show waiting change");
    let status = plc.get("/api/status");
    assert_eq!(status["change"], Json::Null);
    assert_eq!(status["program"]["crc"], prog_v1.program.id);
    assert!(plc.variable("Fast.Count").as_i64().unwrap() > fast_before + 10);
    assert!(plc.variable("Quality.Done").as_i64().unwrap() >= 1);
    let expected_event = format!(
        "Online change to program 0x{:08X} waits for a run of quality",
        prog_v1.program.id
    );
    assert!(
        plc.has_event("INFO", &expected_event),
        "{}",
        plc.get("/api/events")
    );

    // 2. Very long slow task (~15 s, every = 2 s so F0008 limit = 20 s): PUT /api/program times
    //    out after 8 s with 503 naming `quality` and mentioning STOP; STOP then lets it through!
    let slow_long = "
PROGRAM Fast
VAR Count : DINT; END_VAR
    Count := Count + 1;
END_PROGRAM

PROGRAM Quality
VAR Done, i, Acc : DINT; END_VAR
    FOR i := 1 TO 250000 DO
        Acc := Acc + 1;
    END_FOR;
    Done := Done + 1;
END_PROGRAM
";
    let tasks_long = [
        task("fast", 1, &["Fast"]),
        task("quality", 400, &["Quality"]),
    ];
    let prog_long = compile_with(slow_long, &slice_limits(1_000), &tasks_long);
    let prog_v2 = compile_with(
        &replacement_v1.replace("Tag : INT := 7;", "Tag : INT := 99;"),
        &slice_limits(1_000),
        &tasks_long,
    );
    // Load `prog_long` while stopped, then start so `quality` starts fresh at tick 0.
    plc.command("stop").ok();
    plc.call("PUT", "/api/program", &prog_long.encode()).ok();
    plc.command("start").ok();
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());

    let started = Instant::now();
    let refused = plc
        .call("PUT", "/api/program", &prog_v2.encode())
        .refused(503);
    let waited = started.elapsed();
    assert!(
        waited >= Duration::from_secs(7) && waited < Duration::from_secs(14),
        "waited {waited:?}"
    );
    assert!(
        refused.contains("quality") && refused.contains("STOP"),
        "{refused}"
    );
    // Change is still waiting; STOP takes it at once!
    let waiting_status = plc.get("/api/status");
    assert_eq!(waiting_status["change"]["waits_for"], json!(["quality"]));
    plc.command("stop").ok();
    let after_stop = plc.get("/api/status");
    assert_eq!(after_stop["state"], "STOP");
    assert_eq!(after_stop["change"], Json::Null);
    assert_eq!(after_stop["program"]["crc"], prog_v2.program.id);
    assert_eq!(plc.variable("Fast.Tag"), 99);
    assert!(plc.runtime.shutdown());
}

/// A slow task is in the middle of a method when the change comes. The new program has the same
/// members in another block. Paths, alarms and values don't show that.
// R-17.7.1, R-17.7.2, R-17.7.3
#[test]
fn online_change_of_a_base_block_while_a_slow_task_runs_its_method() {
    let project = Project::new("VAR Boot : INT; END_VAR");
    let plc = project.start();
    let program = |blocks: &str| {
        let text = format!(
            "{blocks}
PROGRAM Fast
VAR Count : DINT; END_VAR
    Count := Count + 1;
END_PROGRAM
PROGRAM Slow
VAR d : ARRAY[1..2] OF Device; END_VAR
    d[2].Work(2000);
END_PROGRAM"
        );
        let tasks = [task("fast", 1, &["Fast"]), task("slow", 8, &["Slow"])];
        compile_with(&text, &slice_limits(5_000), &tasks).encode()
    };
    let old = program(
        "FUNCTION_BLOCK Base VAR Sum, Runs : DINT; END_VAR
METHOD Work VAR_INPUT n : DINT; END_VAR VAR i : DINT; END_VAR FOR i := 1 TO n DO Step(); END_FOR; Runs := Runs + 1; END_METHOD
METHOD Step END_METHOD END_FUNCTION_BLOCK
FUNCTION_BLOCK Device EXTENDS Base VAR t : TON; Bad : ALARM := (Text := 'old'); END_VAR
METHOD OVERRIDE Step Sum := Sum + 1; t(IN := TRUE, PT := T#1h); Bad(Signal := TRUE); END_METHOD END_FUNCTION_BLOCK",
    );
    let new = program(
        "FUNCTION_BLOCK Root VAR Bad : ALARM := (Text := 'new'); More : DINT := 5; t : TON; END_VAR
METHOD Step t(IN := TRUE, PT := T#1h); Bad(Signal := TRUE); END_METHOD END_FUNCTION_BLOCK
FUNCTION_BLOCK Device EXTENDS Root VAR Runs, Sum : DINT; END_VAR
METHOD Work VAR_INPUT n : DINT; END_VAR VAR i : DINT; END_VAR FOR i := 1 TO n DO Step(); Sum := Sum + 1; END_FOR; Runs := Runs + 1; END_METHOD
END_FUNCTION_BLOCK",
    );
    let number = |name: &str| plc.variable(&format!("Slow.d[2].{name}")).as_i64().unwrap();
    plc.call("PUT", "/api/program", &old).ok();
    for next in [&new, &old, &new] {
        plc.wait_for("/api/status", |s| {
            s["tasks"][1]["ends"].as_u64() >= Some(2) && s["tasks"][1]["open_ms"].is_u64()
        });
        let before = (number("Sum"), number("Runs"));
        plc.call("PUT", "/api/program", next).ok();
        plc.wait_for("/api/variables/Slow.d[2].Runs", |v| {
            v["value"].as_i64() > Some(before.1)
        });
        // One page is from one moment. Each run adds 2,000, and the change has cut none off: that
        // would leave a piece of a run in the sum.
        let page = plc.get("/api/variables?prefix=Slow.d[2]");
        let value = |name: &str| {
            let all = page["variables"].as_array().unwrap();
            let path = format!("Slow.d[2].{name}");
            let found = all.iter().find(|v| v["name"] == path.as_str());
            found.unwrap_or_else(|| panic!("{path} in {page}"))["value"]
                .as_i64()
                .unwrap()
        };
        let (sum, runs) = (value("Sum"), value("Runs"));
        assert!(sum >= before.0 && runs > before.1, "{before:?} {page}");
        assert!(
            (2_000 * runs..=2_000 * (runs + 1)).contains(&sum),
            "{sum} {runs}"
        );
        // That of the other instance has never run.
        assert_ne!(
            plc.variable("Slow.d[2].t.ET"),
            plc.variable("Slow.d[1].t.ET")
        );
        assert_eq!(plc.variable("Slow.d[1].Runs"), 0);
        let alarms = plc.get("/api/alarms");
        let names: Vec<_> = alarms["alarms"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["name"].clone())
            .collect();
        assert_eq!(names, ["Slow.d[2].Bad"]);
    }
    assert_eq!(number("More"), 5);
    // A tool can write an inherited member, by its path.
    plc.put("/api/variables/Slow.d[1].More", json!({ "value": 77 }))
        .ok();
    assert_eq!(plc.variable("Slow.d[1].More"), 77);
    assert!(plc.runtime.shutdown());
}

// R-16.7.3
#[test]
fn online_change_adds_moves_removes_tasks_and_refuses_wrong_scan_us() {
    let single = "
PROGRAM Main
VAR Counter : DINT; END_VAR
    Counter := Counter + 1;
END_PROGRAM
";
    let project = Project::new(single);
    let plc = project.start();
    plc.wait_for("/api/status", |s| s["cycle"].as_u64() > Some(5));
    let before = plc.variable("Main.Counter").as_i64().unwrap();
    assert!(before >= 5);

    // 1. Add a second task (`slow` running `Aux`) while keeping `Main` in `fast`.
    let two_tasks = "
PROGRAM Main
VAR Counter : DINT; END_VAR
    Counter := Counter + 1;
END_PROGRAM
PROGRAM Aux
VAR Total : DINT; END_VAR
    Total := Total + 10;
END_PROGRAM
";
    let prog_a = compile_with(
        two_tasks,
        &machine_limits(),
        &[task("fast", 1, &["Main"]), task("slow", 2, &["Aux"])],
    );
    plc.call("PUT", "/api/program", &prog_a.encode()).ok();
    let after_add = plc.variable("Main.Counter").as_i64().unwrap();
    assert!(after_add >= before, "{after_add} < {before}");
    plc.wait_for("/api/variables/Aux.Total", |v| {
        v["value"].as_i64() >= Some(20)
    });
    let aux_before = plc.variable("Aux.Total").as_i64().unwrap();

    // 2. Move `Main` to `slow` and `Aux` to `fast`: both keep their values by path.
    let prog_b = compile_with(
        two_tasks,
        &machine_limits(),
        &[task("fast", 1, &["Aux"]), task("slow", 2, &["Main"])],
    );
    plc.call("PUT", "/api/program", &prog_b.encode()).ok();
    assert!(plc.variable("Main.Counter").as_i64().unwrap() >= after_add);
    assert!(plc.variable("Aux.Total").as_i64().unwrap() >= aux_before);

    // 3. Remove `slow` and return to single-task `Main`: `Main.Counter` stays.
    let before_remove = plc.variable("Main.Counter").as_i64().unwrap();
    let prog_c = compile_with(single, &machine_limits(), &[]);
    plc.call("PUT", "/api/program", &prog_c.encode()).ok();
    assert!(plc.variable("Main.Counter").as_i64().unwrap() >= before_remove);
    assert_eq!(plc.get("/api/status")["tasks"].as_array().unwrap().len(), 1);

    // 4. Wrong `scan_us` is refused with 409 for BOTH single-task and multi-task programs,
    //    on both PUT /api/program and POST /api/program/plan.
    let wrong_limits = Limits {
        scan_us: 1_000,
        steps_per_slice: 100_000,
        ..Limits::default()
    };
    let wrong_single = compile_with(single, &wrong_limits, &[]).encode();
    let wrong_multi = compile_with(
        two_tasks,
        &wrong_limits,
        &[task("fast", 1, &["Main"]), task("slow", 2, &["Aux"])],
    )
    .encode();
    for bytes in [&wrong_single, &wrong_multi] {
        for (method, path) in [("PUT", "/api/program"), ("POST", "/api/program/plan")] {
            let msg = plc.call(method, path, bytes).refused(409);
            assert!(msg.contains("1000 us") && msg.contains("5000 us"), "{msg}");
        }
    }
    assert!(plc.runtime.shutdown());

    // 5. `--period-us` differing from the built `.plcb`'s `scan_us` is refused at startup.
    let mut bad_opts = project.options();
    bad_opts.period = Some(Duration::from_micros(2_000));
    let err = match plc_runtime::Runtime::start(bad_opts) {
        Ok(_) => panic!("mismatched --period-us must be refused"),
        Err(err) => err,
    };
    assert!(err.contains("5000 us") && err.contains("2000 us"), "{err}");
}

#[test]
fn modbus_slow_task_outputs_commit_together_and_turn_off_on_stop_fault_bus_loss_and_watchdog() {
    let device = Device::start();
    let project = Project::on_modbus("VAR Boot : INT; END_VAR", device.address);
    let mut options = project.options();
    options.bus.kind = None;
    options.bus.max_bus_errors = 10;
    options.start = State::Stop;
    let plc = Plc::start(options);

    // `slow` turns on `%QX0.0`, does a long loop spanning ~15 scans, then sets `%QX0.1 := TRUE`
    // and `%QW64 := 42`. Because outputs commit together at the end of a run, Modbus Write
    // Multiple Coils must transition directly from 0 to 3 and NEVER see `(1, 0)`!
    let multi = "
PROGRAM Fast
VAR
    Count : DINT;
    Div : INT := 1;
    X : INT;
END_VAR
    Count := Count + 1;
    X := 10 / Div;
END_PROGRAM

PROGRAM Slow
VAR
    Runs, i, Acc : DINT;
END_VAR
    %QX0.0 := TRUE;
    FOR i := 1 TO 1500 DO
        Acc := Acc + 1;
    END_FOR;
    %QX0.1 := TRUE;
    %QW64 := 42;
    Runs := Runs + 1;
END_PROGRAM
";
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 30, &["Slow"])];
    let prog = compile_with(multi, &slice_limits(1_000), &tasks);
    plc.call("PUT", "/api/program", &prog.encode()).ok();
    assert!(device.outputs().are_off());

    // 1. After START, outputs stay OFF while `slow`'s first run is open, then coils 3 (%QX0.0
    //    and %QX0.1) and register 42 go out together when its first run ends.
    plc.command("start").ok();
    device.wait(|o| (o.coils, o.register) == (3, 42));
    let log = device.outputs().log;
    assert!(
        !log.iter().any(|entry| entry.contains("-> (1,")),
        "slow task output %QX0.0 leaked before %QX0.1 at run end: {log:?}"
    );
    assert!(
        log.iter().any(|entry| entry.contains("(0, 0) -> (3, 0)")),
        "expected coils to commit together from 0 to 3: {log:?}"
    );

    // 2. STOP while a slow run is open turns outputs off.
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());
    plc.command("stop").ok();
    device.wait(|o| o.are_off());
    assert_eq!(plc.get("/api/status")["tasks"][1]["open_ms"], Json::Null);

    // 3. Program error while a slow run is open turns outputs off.
    plc.command("start").ok();
    device.wait(|o| (o.coils, o.register) == (3, 42));
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());
    plc.put("/api/variables/Fast.Div", json!({ "value": 0 }))
        .ok();
    plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    device.wait(|o| o.are_off());

    // Recover and verify lost bus while a slow run is open turns outputs off.
    plc.put("/api/variables/Fast.Div", json!({ "value": 1 }))
        .ok();
    plc.command("reset").ok();
    plc.command("start").ok();
    device.wait(|o| (o.coils, o.register) == (3, 42));
    plc.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());
    device.disconnect();
    plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    device.connect();
    plc.wait_for("/api/status", |s| s["outputs_off"] == true);
    assert!(device.outputs().are_off());
    assert!(!plc.runtime.shutdown());

    // 4. Watchdog while a slow run is open turns outputs off.
    let device2 = Device::start();
    let project2 = Project::on_modbus("VAR Boot : INT; END_VAR", device2.address);
    let pause = project2.path().join("pause");
    let pause_file = pause.clone();
    let mut opts2 = project2.options();
    opts2.bus.kind = None;
    opts2.bus.max_bus_errors = 10;
    opts2.min_watchdog_timeout = Duration::from_millis(200);
    opts2.start = State::Stop;
    let runtime = plc_runtime::Runtime::start_with(opts2, |bus| {
        Box::new(common::PausingBus::new(
            bus,
            pause_file,
            Duration::from_millis(500),
        ))
    })
    .unwrap();
    let address = runtime.http_address().unwrap();
    let plc2 = Plc { runtime, address };
    plc2.wait_for("/api/status", |s| s["state"] == "STOP");
    plc2.call("PUT", "/api/program", &prog.encode()).ok();
    plc2.command("start").ok();
    device2.wait(|o| (o.coils, o.register) == (3, 42));
    plc2.wait_for("/api/status", |s| !s["tasks"][1]["open_ms"].is_null());
    project2.write("pause", b"");
    let fault = plc2.wait_for("/api/status", |s| s["state"] == "FAULT");
    assert_eq!(fault["fault"]["code"], 5, "{fault}");
    device2.wait(|o| o.are_off());
    assert!(!plc2.runtime.shutdown());
}

#[test]
fn endless_loop_in_slow_task_gives_f0008_and_fast_task_is_never_late() {
    let project = Project::new("VAR Boot : INT; END_VAR");
    let plc = project.start();
    plc.command("stop").ok();

    let endless_slow = "
PROGRAM Fast
VAR Count : DINT; END_VAR
    Count := Count + 1;
    %QX0.1 := TRUE;
END_PROGRAM

PROGRAM Slow
VAR n : DINT; END_VAR
    %QX0.0 := TRUE;
    WHILE TRUE DO
        n := n + 1;
    END_WHILE;
END_PROGRAM
";
    // fast = 5 ms, slow = 20 ms -> F0008 after max(10 * 20 ms, 100 ms) = 200 ms = 40 scans.
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 4, &["Slow"])];
    let prog = compile_with(endless_slow, &slice_limits(2_000), &tasks);
    plc.call("PUT", "/api/program", &prog.encode()).ok();
    plc.command("start").ok();

    let status = plc.wait_for("/api/status", |s| s["state"] == "FAULT");
    assert_eq!(status["fault"]["code"], 1);
    let msg = status["fault"]["message"].as_str().unwrap();
    assert!(msg.contains("F0008") && msg.contains("slow"), "{msg}");
    assert_eq!(plc.get("/api/io")["dq"], json!(OFF));

    let tasks_json = status["tasks"].as_array().unwrap();
    assert_eq!(tasks_json[0]["name"], "fast");
    assert_eq!(tasks_json[0]["left_out"], 0);
    assert!(
        tasks_json[0]["ends"].as_u64().unwrap() >= 35,
        "fast should run every scan before F0008: {tasks_json:?}"
    );
    assert_eq!(tasks_json[1]["name"], "slow");
    assert_eq!(tasks_json[1]["starts"], 1);
    assert_eq!(tasks_json[1]["ends"], 0);
    assert!(tasks_json[1]["left_out"].as_u64().unwrap() >= 1);
    assert!(plc.runtime.shutdown());
}

#[test]
fn status_metrics_warn_tasks_event_and_trace_tasks_run_csv() {
    let project = Project::new("VAR Boot : INT; END_VAR");
    let plc = project.start();
    plc.command("stop").ok();

    // `slow` starts every 2 scans (10 ms) and takes ~3-4 scans (15-20 ms) -> leaves out starts
    // without hitting F0008 (which is 100 ms = 20 scans).
    let source = "
PROGRAM Fast
VAR Count : DINT; END_VAR
    Count := Count + 1;
END_PROGRAM

PROGRAM Slow
VAR Runs, i, Acc : DINT; END_VAR
    FOR i := 1 TO 300 DO
        Acc := Acc + 1;
    END_FOR;
    Runs := Runs + 1;
END_PROGRAM
";
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 2, &["Slow"])];
    let prog = compile_with(source, &slice_limits(1_000), &tasks);
    plc.call("PUT", "/api/program", &prog.encode()).ok();
    plc.command("start").ok();

    // Wait until `slow` has completed a couple runs and left out at least 1 start.
    let status = plc.wait_for("/api/status", |s| {
        s["tasks"][1]["ends"].as_u64() >= Some(2) && s["tasks"][1]["left_out"].as_u64() >= Some(1)
    });
    assert_eq!(status["change"], Json::Null);
    assert!(
        status["full_slice_us"].is_u64(),
        "expected non-null full_slice_us: {status}"
    );
    let t0 = &status["tasks"][0];
    let t1 = &status["tasks"][1];
    assert_eq!(t0["name"], "fast");
    assert_eq!(t0["every_ms"], 5);
    assert_eq!(t0["left_out"], 0);
    assert_eq!(t1["name"], "slow");
    assert_eq!(t1["every_ms"], 10);
    assert!(t1["longest_ms"].as_u64().unwrap() >= 15);
    assert!(t1["longest_steps"].as_u64().unwrap() >= 2_000);

    // Check /metrics format and values.
    let metrics = plc.call("GET", "/metrics", b"");
    metrics.ok();
    assert!(
        metrics.text.contains("# HELP plc_task_left_out_total ")
            && metrics
                .text
                .contains("# TYPE plc_task_left_out_total counter\n")
            && metrics
                .text
                .contains("plc_task_left_out_total{task=\"fast\"} 0\n")
            && metrics
                .text
                .contains("plc_task_left_out_total{task=\"slow\"} "),
        "{}",
        metrics.text
    );
    assert!(
        metrics.text.contains("# HELP plc_task_longest_seconds ")
            && metrics
                .text
                .contains("# TYPE plc_task_longest_seconds gauge\n")
            && metrics
                .text
                .contains("plc_task_longest_seconds{task=\"fast\"} ")
            && metrics
                .text
                .contains("plc_task_longest_seconds{task=\"slow\"} "),
        "{}",
        metrics.text
    );

    // Check WARN Tasks event.
    assert!(
        plc.has_event(
            "WARN",
            "slow: "
        ) && plc.has_event(
            "WARN",
            "starts left out since the last such message, because its run had not ended. Its longest run took"
        ) && plc.has_event("WARN", "and it starts every 10 ms"),
        "{}",
        plc.get("/api/events")
    );

    // Check /api/trace and /api/trace.csv include `tasks_run`.
    let trace = plc.wait_for("/api/trace", |t| {
        t["samples"].as_array().is_some_and(|s| s.len() >= 10)
    });
    let samples = trace["samples"].as_array().unwrap();
    assert!(
        samples.iter().any(|s| s["tasks_run"] == 3),
        "expected scans with both fast and slow running (bitmask 3): {samples:?}"
    );
    let csv = plc.call("GET", "/api/trace.csv", b"");
    csv.ok();
    let mut lines = csv.text.lines();
    assert!(lines.next().unwrap().ends_with(",tasks_run"));
    assert!(
        lines.any(|line| line.ends_with(",3")),
        "expected CSV row ending in ,3:\n{}",
        csv.text
    );
    assert!(plc.runtime.shutdown());
}
