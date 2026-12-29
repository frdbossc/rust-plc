//! Multi-task scan scheduling, online change wait (R-16.7.1, R-16.7.2), task stats,
//! `StatusBindings` across multiple PROGRAMs, and `CyclicEngine` trace `tasks_run`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use allocation_counter::measure;
use plc_core::{Fieldbus, PlcError, PlcProgram};
use plc_lang::{Limits, SourceFile, TaskSpec};
use plc_rt::{
    spsc_channel, triple_buffer, CyclicEngine, EngineConfig, HardwareWatchdog, JitterSnapshot,
    Pulse, ScanChannels,
};
use plc_runtime::desk::Desk;
use plc_runtime::host::{Command, ProgramHost, Requests};
use plc_runtime::program::Outcome;
use plc_runtime::state::{Machine as States, State};
use plc_runtime::{Forces, Image, Trace};
use plc_vm::{Artifact, Value};
use serde_json::json;

use crate::bench::{machine, Bench};

fn compile_tasks(source: &str, limits: &Limits, tasks: &[TaskSpec]) -> Artifact {
    let file = SourceFile {
        path: "src/main.st".to_string(),
        text: source.as_bytes().to_vec(),
    };
    let output = plc_lang::compile_tasks(&[file], limits, tasks);
    let artifact = output
        .artifact
        .unwrap_or_else(|| panic!("{source}\n{:#?}", output.diagnostics));
    Artifact::decode(&artifact.encode()).unwrap()
}

fn task(name: &str, every_scans: u32, programs: &[&str]) -> TaskSpec {
    TaskSpec {
        name: name.to_string(),
        every_scans,
        programs: programs.iter().map(|p| (*p).to_string()).collect(),
    }
}

fn read_i64(desk: &Desk, bench: &Bench, path: &str) -> i64 {
    let values = desk.values(bench).unwrap();
    let leaf = values.artifact.symbols.find(path).unwrap();
    match values.artifact.symbols.read(&leaf, &values.data).unwrap() {
        Value::Int(v) => v,
        other => panic!("{path}: {other:?}"),
    }
}

// R-16.7.1
#[test]
fn waiting_online_change_stops_slowest_first_keeps_fast_running_and_stop_takes_it_at_once() {
    let source = |marker: u8| {
        format!(
            "
PROGRAM Fast
VAR Count : DINT; END_VAR
    Count := Count + 1;
    %QB1 := {marker};
END_PROGRAM

PROGRAM Med
VAR Count : DINT; END_VAR
    Count := Count + 1;
END_PROGRAM

PROGRAM Slow
VAR Count, i, Acc : DINT; END_VAR
    FOR i := 1 TO 600 DO
        Acc := Acc + 1;
    END_FOR;
    Count := Count + 1;
END_PROGRAM
"
        )
    };
    let limits = Limits {
        scan_us: 1_000,
        steps_per_slice: 1_000,
        ..Limits::default()
    };
    let tasks = [
        task("fast", 1, &["Fast"]),
        task("med", 2, &["Med"]),
        task("slow", 4, &["Slow"]),
    ];
    let old = compile_tasks(&source(1), &limits, &tasks);
    let new = compile_tasks(&source(2), &limits, &tasks);

    // 1. Online change while `slow` is mid-run: waits until `slow` finishes, `fast` runs every
    //    scan, `med` continues starting while `slow` is open and stops once `slow` ends, and no
    //    variable value is lost.
    let (desk, bench) = Bench::starting(&old, machine(&old), State::Run);
    bench.lock().host.bus_started();
    // Scan 1 (tick 0): fast runs, med runs (finishes in 1 slice), slow starts and stays open.
    let f1 = bench.turn();
    assert_eq!(f1.program.task_count, 3);
    assert_eq!(f1.program.tasks[0].ends, 1);
    assert_eq!(f1.program.tasks[1].ends, 1);
    assert!(
        f1.program.tasks[2].open_scans == 1,
        "{:?}",
        f1.program.tasks
    );
    assert!(f1.program.full_slice_us.is_some());
    assert!(!f1.program.change_waiting);

    // Queue online change while `slow` is open. `Bench::wait` only runs 20 turns, which is plenty.
    let desk_ref = &desk;
    let bench_ref = &bench;
    let mut waited_frames = Vec::new();
    // Push change from a helper thread or via non-blocking Desk::change? Instead, run Desk::change
    // on a scoped thread while driving `bench.turn()`? Wait: `Bench` holds a Mutex during `wait`!
    // Use `ScanProgram` directly via `Desk::change` with `Bench`: first check how many turns `slow`
    // takes, or queue change by calling `Desk::change` with a custom Scan wrapper that records
    // every frame!
    struct RecordingScan<'a> {
        bench: &'a Bench,
        frames: std::sync::Mutex<Vec<plc_runtime::host::Frame>>,
    }
    impl plc_runtime::desk::Scan for RecordingScan<'_> {
        fn now(&self) -> plc_runtime::program::ProgramFrame {
            self.bench.lock().program_frame()
        }
        fn wait(
            &self,
            done: &dyn Fn(&plc_runtime::program::ProgramFrame) -> bool,
        ) -> plc_runtime::desk::Result<plc_runtime::program::ProgramFrame> {
            for _ in 0..50 {
                let frame = self.bench.lock().turn();
                self.frames.lock().unwrap().push(frame);
                if done(&frame.program) {
                    return Ok(frame.program);
                }
            }
            Err(plc_runtime::service::ServiceError::NoAnswer(
                "timeout".to_string(),
            ))
        }
        fn write(&self, w: plc_runtime::program::Write) -> plc_runtime::desk::Result<Outcome> {
            plc_runtime::desk::Scan::write(self.bench, w)
        }
        fn acknowledge(
            &self,
            what: plc_runtime::program::Acknowledge,
        ) -> plc_runtime::desk::Result<(Outcome, usize)> {
            plc_runtime::desk::Scan::acknowledge(self.bench, what)
        }
        fn has_ended(&self) -> bool {
            false
        }
    }
    let rec = RecordingScan {
        bench: bench_ref,
        frames: std::sync::Mutex::new(Vec::new()),
    };
    desk_ref.change(&rec, &new).unwrap();
    waited_frames.extend(rec.frames.into_inner().unwrap());

    // At least one frame had `change_waiting == true` while `slow` was finishing!
    let waiting: Vec<_> = waited_frames
        .iter()
        .filter(|f| f.program.change_waiting)
        .collect();
    assert!(!waiting.is_empty(), "change should have waited for slow");
    assert_eq!(waiting[0].program.change_target_id, new.program.id);
    assert_eq!(waiting[0].program.change_wait_scans, 1);
    if waiting.len() >= 2 {
        assert_eq!(waiting[1].program.change_wait_scans, 2);
    }
    // `artifact_for` resolves the exact artifact matching each generation without mixing them.
    assert_eq!(desk_ref.artifact_for(1).unwrap().program.id, old.program.id);
    assert_eq!(desk_ref.artifact_for(2).unwrap().program.id, new.program.id);
    // While waiting, `fast` ran in EVERY SINGLE SCAN without missing a beat.
    for pair in waiting.windows(2) {
        assert_eq!(
            pair[1].program.tasks[0].ends,
            pair[0].program.tasks[0].ends + 1,
            "fast must run every scan while waiting"
        );
    }
    // `med` also ran again while `slow` was still open (at tick 2, 4, ...).
    let last_waiting = waiting.last().unwrap();
    assert!(
        last_waiting.program.tasks[1].ends >= 2,
        "med should keep starting while slower task `slow` is open: {:?}",
        last_waiting.program.tasks[1]
    );
    // Skipped starts of `slow` during the wait must NOT be counted as `left_out`.
    assert_eq!(last_waiting.program.tasks[2].left_out, 0);

    // The final frame switched to `new` (generation 2), cleared `change_waiting`, reset stats.
    let swapped = waited_frames.last().unwrap();
    assert_eq!(swapped.program.generation, 2);
    assert!(!swapped.program.change_waiting);
    assert_eq!(swapped.image.dq.byte(1), 2);
    // Values were preserved across the exchange: Slow finished 1 run before swap, Fast ran every
    // single scan from scan 1 through the swap scan (zero lost scans!).
    let total_scans = bench.lock().cycle as i64;
    let fast_count = read_i64(&desk, &bench, "Fast.Count");
    let slow_count = read_i64(&desk, &bench, "Slow.Count");
    assert_eq!(fast_count, total_scans + 1); // +1 for desk.values copy scan
    assert!(slow_count >= 1, "slow completed its run before swap");

    // 2. STOP while an online change is waiting drops the open run and applies it AT ONCE!
    let (desk2, bench2) = Bench::starting(&old, machine(&old), State::Run);
    bench2.lock().host.bus_started();
    let f = bench2.turn();
    assert!(f.program.tasks[2].open_scans == 1);

    // Send online change by having a custom Scan that returns after 1 waiting turn.
    struct OneTurn<'a>(&'a Bench);
    impl plc_runtime::desk::Scan for OneTurn<'_> {
        fn now(&self) -> plc_runtime::program::ProgramFrame {
            self.0.lock().program_frame()
        }
        fn wait(
            &self,
            _: &dyn Fn(&plc_runtime::program::ProgramFrame) -> bool,
        ) -> plc_runtime::desk::Result<plc_runtime::program::ProgramFrame> {
            let f = self.0.turn();
            assert!(f.program.change_waiting, "should be waiting on slow");
            Err(plc_runtime::service::ServiceError::NoAnswer(
                "paused".to_string(),
            ))
        }
        fn write(&self, _: plc_runtime::program::Write) -> plc_runtime::desk::Result<Outcome> {
            unreachable!()
        }
        fn acknowledge(
            &self,
            _: plc_runtime::program::Acknowledge,
        ) -> plc_runtime::desk::Result<(Outcome, usize)> {
            unreachable!()
        }
        fn has_ended(&self) -> bool {
            false
        }
    }
    assert!(desk2.change(&OneTurn(&bench2), &new).is_err());
    assert!(bench2.lock().program_frame().change_waiting);
    assert!(bench2.lock().program_frame().tasks[2].open_scans >= 2);

    // STOP takes the waiting change in the VERY SAME TURN!
    assert_eq!(bench2.command(Command::Stop), Outcome::Accepted);
    let after_stop = bench2.lock().program_frame();
    assert_eq!(
        after_stop.generation, 2,
        "STOP must apply waiting change at once"
    );
    assert!(!after_stop.change_waiting);
    assert_eq!(after_stop.tasks[2].open_scans, 0);
    assert_eq!(desk2.artifact(&bench2).program.id, new.program.id);
}

// R-16.7.2
#[test]
fn after_online_change_tasks_start_on_next_multiple_and_skipped_starts_are_not_made_up() {
    let source = "
PROGRAM Fast
VAR Count : DINT; END_VAR
    Count := Count + 1;
END_PROGRAM

PROGRAM Slow
VAR Count, i, Acc : DINT; END_VAR
    FOR i := 1 TO 600 DO
        Acc := Acc + 1;
    END_FOR;
    Count := Count + 1;
END_PROGRAM
";
    let new_source = "
PROGRAM Fast
VAR Count : DINT; END_VAR
    Count := Count + 1;
END_PROGRAM

PROGRAM Slow
VAR Count : DINT; END_VAR
    Count := Count + 1;
END_PROGRAM
";
    let limits = Limits {
        scan_us: 1_000,
        steps_per_slice: 1_000,
        ..Limits::default()
    };
    // `slow` starts at tick 0, 5, 10, 15, ...
    // With 600 iterations and slice 1000, `slow` takes ~8-9 scans (crosses tick 5!).
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 5, &["Slow"])];
    let old = compile_tasks(source, &limits, &tasks);
    let new = compile_tasks(new_source, &limits, &tasks);

    let (desk, bench) = Bench::starting(&old, machine(&old), State::Run);
    bench.lock().host.bus_started();
    // Tick 0: slow starts and stays open.
    let f0 = bench.turn();
    assert_eq!(f0.program.tasks[1].open_scans, 1);

    // Queue online change while slow is open; drive turns until swap happens.
    struct Driver<'a> {
        bench: &'a Bench,
        swapped_tick: std::sync::Mutex<Option<u64>>,
    }
    impl plc_runtime::desk::Scan for Driver<'_> {
        fn now(&self) -> plc_runtime::program::ProgramFrame {
            self.bench.lock().program_frame()
        }
        fn wait(
            &self,
            done: &dyn Fn(&plc_runtime::program::ProgramFrame) -> bool,
        ) -> plc_runtime::desk::Result<plc_runtime::program::ProgramFrame> {
            for _ in 0..50 {
                let tick = self.bench.lock().cycle;
                let f = self.bench.turn();
                if f.program.change_waiting {
                    assert_eq!(
                        f.program.tasks[1].left_out, 0,
                        "skipped starts while waiting must not count as left_out"
                    );
                }
                if done(&f.program) {
                    *self.swapped_tick.lock().unwrap() = Some(tick);
                    return Ok(f.program);
                }
            }
            Err(plc_runtime::service::ServiceError::NoAnswer(
                "timeout".to_string(),
            ))
        }
        fn write(&self, _: plc_runtime::program::Write) -> plc_runtime::desk::Result<Outcome> {
            unreachable!()
        }
        fn acknowledge(
            &self,
            _: plc_runtime::program::Acknowledge,
        ) -> plc_runtime::desk::Result<(Outcome, usize)> {
            unreachable!()
        }
        fn has_ended(&self) -> bool {
            false
        }
    }
    let driver = Driver {
        bench: &bench,
        swapped_tick: std::sync::Mutex::new(None),
    };
    desk.change(&driver, &new).unwrap();
    let swap_tick = driver.swapped_tick.lock().unwrap().unwrap();
    // Verify slow ran past tick 5 so tick 5 was skipped while waiting.
    assert!(
        swap_tick > 5 && swap_tick < 10,
        "expected swap between tick 6 and 9, got tick {swap_tick}"
    );

    // On the swap scan (`swap_tick`), `swap_tick % 5 != 0`, so `slow` must NOT have started
    // (skipped tick 5 is NOT made up for!).
    assert_eq!(bench.lock().program_frame().tasks[1].starts, 0);

    // Step through ticks until tick 10: `slow` must start ONLY at tick 10!
    loop {
        let tick = bench.lock().cycle;
        let f = bench.turn();
        if tick < 10 {
            assert_eq!(
                f.program.tasks[1].starts, 0,
                "slow must not start before tick 10 (at tick {tick})"
            );
        } else {
            assert_eq!(
                f.program.tasks[1].starts, 1,
                "slow must start at next multiple tick 10"
            );
            assert_eq!(f.program.tasks[1].left_out, 0);
            break;
        }
    }
}

#[test]
fn status_bindings_resolve_across_all_program_roots_and_stats_reset_on_start() {
    // BOTH PROGRAMs declare local IO_AI_ERROR; First also declares IO_ENC_ERROR.
    // Second triggers a division by zero when `Div` becomes 0.
    let source = "
PROGRAM First
VAR
    IO_AI_ERROR : ARRAY[0..7] OF BOOL;
    IO_ENC_ERROR : ARRAY[0..3] OF BOOL;
    SawAi, SawEnc : BOOL;
END_VAR
    SawAi := IO_AI_ERROR[2];
    SawEnc := IO_ENC_ERROR[1];
END_PROGRAM

PROGRAM Second
VAR
    IO_AI_ERROR : ARRAY[0..7] OF BOOL;
    SawAi : BOOL;
    Div : INT := 1;
    X : INT;
END_VAR
    SawAi := IO_AI_ERROR[2];
    X := 10 / Div;
END_PROGRAM
";
    let tasks = [task("fast", 1, &["First"]), task("slow", 2, &["Second"])];
    let artifact = compile_tasks(source, &Limits::default(), &tasks);
    let (desk, bench) = Bench::new(&artifact, State::Run);

    // Set terminal error flags in image and verify BOTH First AND Second receive them (Finding #8).
    {
        let mut t = bench.lock();
        t.image.ai_status[2].error = true;
        t.image.encoders_in[1].error = true;
    }
    let f1 = bench.turn();
    let epoch_before = f1.program.stats_epoch;
    assert_eq!(desk.variable(&bench, "First.SawAi").unwrap().value, true);
    assert_eq!(desk.variable(&bench, "First.SawEnc").unwrap().value, true);
    assert_eq!(desk.variable(&bench, "Second.SawAi").unwrap().value, true);

    // Trigger fault in `Second` and verify task stats are preserved in FAULT, fault scan keeps
    // `tasks_run` for the tasks that ran (Finding #6), and subsequent FAULT scans report 0.
    desk.write(&bench, "Second.Div", &json!(0)).unwrap();
    let fault_frame = loop {
        let f = bench.turn();
        if f.state == State::Fault {
            break f;
        }
    };
    assert!(fault_frame.program.tasks[0].starts >= 2);
    assert!(fault_frame.program.tasks[1].starts >= 1);
    assert_eq!(fault_frame.program.tasks[1].open_scans, 0);
    assert_eq!(bench.lock().host.tasks_run(), 0b11);

    // Still preserved on another FAULT scan (where tasks_run is now 0) and after Reset (in STOP).
    let still_fault = bench.turn();
    assert_eq!(bench.lock().host.tasks_run(), 0);
    assert_eq!(
        still_fault.program.tasks[0].starts,
        fault_frame.program.tasks[0].starts
    );
    desk.write(&bench, "Second.Div", &json!(1)).unwrap();
    assert_eq!(bench.command(Command::Reset), Outcome::Accepted);
    assert_eq!(bench.lock().host.state(), State::Stop);

    // START resets task stats to 0 and increments `stats_epoch` (Finding #7).
    assert_eq!(bench.command(Command::Start), Outcome::Accepted);
    let first_run = bench.lock().program_frame();
    assert_ne!(first_run.stats_epoch, epoch_before);
    assert_eq!(first_run.tasks[0].starts, 1);
    assert_eq!(first_run.tasks[0].ends, 1);
    assert_eq!(first_run.tasks[1].starts, 1);
    assert_eq!(first_run.tasks[1].ends, 1);
}

#[test]
fn cyclic_engine_records_tasks_run_bitmask_with_zero_allocations() {
    let source = "
PROGRAM Fast
VAR a : INT; END_VAR
    a := a + 1;
END_PROGRAM

PROGRAM Slow
VAR b : INT; END_VAR
    b := b + 1;
END_PROGRAM
";
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 3, &["Slow"])];
    let artifact = compile_tasks(source, &Limits::default(), &tasks);
    let (_desk, scan) = Desk::new(artifact.clone(), machine(&artifact));
    let (_req_tx, changes) = spsc_channel();
    let (_stop_tx, stops) = spsc_channel();
    let mut host = ProgramHost::new(
        scan,
        Requests { changes, stops },
        States::new(State::Run, false),
    );
    host.bus_started();

    struct NoopBus;
    impl Fieldbus<8, 8, 8, 8, 2> for NoopBus {
        fn init(&mut self) -> Result<(), PlcError> {
            Ok(())
        }
        fn read_inputs(&mut self, _image: &mut Image) -> Result<(), PlcError> {
            Ok(())
        }
        fn write_outputs(&mut self, _image: &Image) -> Result<(), PlcError> {
            Ok(())
        }
        fn safe_stop(&mut self) {}
        fn is_operational(&self) -> bool {
            true
        }
        fn name(&self) -> &str {
            "noop"
        }
    }

    let first = host.frame(0, &Image::new(), &JitterSnapshot::default());
    let (frames, _frames_rx) = triple_buffer(first);
    let (trace, mut trace_rx) = triple_buffer(Trace::default());
    let mut channels = ScanChannels {
        frames,
        forces: triple_buffer(Forces::new()).1,
        trace,
        trace_rearm: Arc::new(AtomicBool::new(false)),
    };
    let cfg = EngineConfig {
        period: Duration::from_micros(500),
        watchdog_timeout: Duration::from_secs(10),
        hang_timeout: Duration::from_secs(10),
        max_cycles: Some(9),
        trace_divider: 1,
        ..EngineConfig::default()
    };
    let mut engine = CyclicEngine::new(cfg, Arc::new(Pulse::new(Duration::from_secs(10))));
    let stop = Arc::new(AtomicBool::new(false));
    let mut bus = NoopBus;

    let work = measure(|| {
        engine.run(
            &mut bus,
            &mut host,
            &stop,
            HardwareWatchdog::disabled,
            &mut channels,
            |cycle, image, host, jitter| host.frame(cycle, image, jitter),
        );
    });
    assert_eq!((work.count_total, work.count_current), (0, 0));

    let capture = *trace_rx.read();
    assert_eq!(capture.len, 9);
    // Tick 0, 3, 6 -> both fast (bit 0) and slow (bit 1) run -> 0b11 (3).
    // Other ticks -> only fast runs -> 0b01 (1).
    let masks: Vec<u16> = capture.samples[..capture.len]
        .iter()
        .map(|s| s.tasks_run)
        .collect();
    assert_eq!(masks, [3, 1, 1, 3, 1, 1, 3, 1, 1]);
    let _ = (thread::current().id(), Ordering::Relaxed);
}
