//! Chapter 16: programs and tasks (R-16.1 to R-16.6).

use plc_lang::{analyze_tasks, compile_tasks, listing_tasks, Limits, TaskSpec};
use plc_vm::{Artifact, IoBytes, Machine, Place, Value, VmError, VmFault};

use crate::run::{text_of, MS};
use crate::support::source;

fn task(name: &str, every_scans: u32, programs: &[&str]) -> TaskSpec {
    TaskSpec {
        name: name.to_string(),
        every_scans,
        programs: programs.iter().map(|p| (*p).to_string()).collect(),
    }
}

fn diag_codes(text: &str, tasks: &[TaskSpec]) -> Vec<(&'static str, u32)> {
    let files = [source("src/a.st", text)];
    let analysis = analyze_tasks(&files, tasks);
    analysis
        .diagnostics
        .into_iter()
        .map(|d| (d.code, d.line))
        .collect()
}

struct MultiPlc {
    artifact: Artifact,
    machine: Machine,
    io: IoBytes,
    scan_ns: u64,
}

impl MultiPlc {
    fn new(text: &str, limits: Limits, tasks: &[TaskSpec]) -> Self {
        let files = [source("src/a.st", text)];
        let output = compile_tasks(&files, &limits, tasks);
        let errors: Vec<_> = output
            .diagnostics
            .iter()
            .filter(|d| !matches!(d.code, "W0102" | "W0103" | "W0106" | "W0107"))
            .collect();
        let Some(artifact) = output.artifact.filter(|_| errors.is_empty()) else {
            let text_out = listing_tasks(&files, &limits, tasks).unwrap_or_default();
            panic!("{text}\n{errors:#?}\n{text_out}");
        };
        let decoded = Artifact::decode(&artifact.encode()).expect("decode v5 artifact");
        assert_eq!(decoded.program.tasks, artifact.program.tasks);
        assert_eq!(decoded.program.marks, artifact.program.marks);
        assert_eq!(decoded.program.scan_us, artifact.program.scan_us);
        assert_eq!(
            decoded.program.steps_per_slice,
            artifact.program.steps_per_slice
        );
        let scan_ns = u64::from(decoded.program.scan_us) * 1_000;
        Self {
            machine: Machine::new(decoded.program.clone()),
            artifact: decoded,
            io: IoBytes::default(),
            scan_ns,
        }
    }

    fn scan(&mut self) -> &mut Self {
        if let Err(fault) = self.machine.scan(self.scan_ns, &mut self.io) {
            panic!("{}\n{}", self.fault_message(fault), self.artifact.program);
        }
        self
    }

    fn scan_dt(&mut self, dt_ns: u64) -> &mut Self {
        if let Err(fault) = self.machine.scan(dt_ns, &mut self.io) {
            panic!("{}\n{}", self.fault_message(fault), self.artifact.program);
        }
        self
    }

    fn try_scan(&mut self) -> Result<(), VmFault> {
        self.machine.scan(self.scan_ns, &mut self.io)
    }

    fn fault_message(&self, fault: VmFault) -> String {
        fault.message(
            &self.artifact.program,
            &self.artifact.symbols,
            &self.artifact.lines,
        )
    }

    fn get(&self, path: &str) -> Value {
        let leaf = self
            .artifact
            .symbols
            .find(path)
            .unwrap_or_else(|| panic!("no {path}"));
        self.artifact
            .symbols
            .read(&leaf, self.machine.data())
            .unwrap_or_else(|| panic!("{path} has no value"))
    }

    fn show(&self, path: &str) -> String {
        text_of(&self.get(path))
    }

    fn show_all(&self, paths: &[&str]) -> String {
        paths
            .iter()
            .map(|p| self.show(p))
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn set(&mut self, path: &str, value: Value) {
        let leaf = self
            .artifact
            .symbols
            .find(path)
            .unwrap_or_else(|| panic!("no {path}"));
        let ty = self.artifact.symbols.get(leaf.ty).unwrap();
        let bytes = value.to_bytes(ty).unwrap();
        let Place::Byte(at) = leaf.place else {
            panic!("{path} is a bit");
        };
        assert!(self.machine.write(at, &bytes));
    }
}

// R-16.1.1, R-16.1.2
#[test]
fn multiple_programs_require_tasks_and_have_their_own_variables() {
    let two = "VAR_GLOBAL g : INT := 10; END_VAR
        PROGRAM Main VAR Count : INT := 1; END_VAR Count := Count + g; END_PROGRAM
        PROGRAM Vision VAR Count : INT := 100; END_VAR Count := Count + g; END_PROGRAM";
    // Without tasks, more than one PROGRAM is E0307.
    assert_eq!(diag_codes(two, &[]), [("E0307", 3)]);

    // With tasks, both compile and keep independent variables while sharing globals.
    let tasks = [task("fast", 1, &["Main"]), task("slow", 2, &["Vision"])];
    let mut plc = MultiPlc::new(two, Limits::default(), &tasks);
    plc.scan();
    assert_eq!(
        plc.show_all(&["Main.Count", "Vision.Count", "g"]),
        "11 110 10"
    );
    plc.scan();
    assert_eq!(plc.show_all(&["Main.Count", "Vision.Count"]), "21 110");
    plc.scan();
    assert_eq!(plc.show_all(&["Main.Count", "Vision.Count"]), "31 120");

    // One PROGRAM may also stand in a task.
    let one = "PROGRAM Main VAR x : INT; END_VAR x := x + 1; END_PROGRAM";
    let mut plc = MultiPlc::new(one, Limits::default(), &[task("main_t", 1, &["Main"])]);
    plc.scan();
    assert_eq!(plc.show("Main.x"), "1");

    // 64 PROGRAMs are allowed; 65 are refused with E0307.
    let mut many = String::new();
    let mut names = Vec::new();
    for i in 1..=64 {
        let name = format!("P{i}");
        many += &format!("PROGRAM {name} VAR x : INT; END_VAR x := {i}; END_PROGRAM\n");
        names.push(name);
    }
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut plc = MultiPlc::new(&many, Limits::default(), &[task("all", 1, &name_refs)]);
    plc.scan();
    assert_eq!(plc.show_all(&["P1.x", "P64.x"]), "1 64");

    many += "PROGRAM P65 END_PROGRAM\n";
    names.push("P65".to_string());
    let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let codes = diag_codes(&many, &[task("all", 1, &name_refs)]);
    assert!(codes.iter().any(|(c, _)| *c == "E0307"), "{codes:?}");
}

// R-16.1.5
#[test]
fn reading_another_programs_variables_is_read_only_and_local_hides_it() {
    let ok = "FUNCTION Peek : INT
            Peek := Vision.PartCount;
        END_FUNCTION
        PROGRAM Vision
            VAR PartCount : INT := 42; PartOk : BOOL := TRUE; t : TON; END_VAR
            t(IN := TRUE, PT := T#1s);
        END_PROGRAM
        PROGRAM Main
            VAR Seen : INT; Ok : BOOL; Elapsed : TIME; END_VAR
            IF Vision.PartOk THEN
                Seen := Vision.PartCount + Peek();
                Elapsed := Vision.t.ET;
                Ok := TRUE;
            END_IF;
            Main.Seen := Main.Seen + 1;
        END_PROGRAM";
    let tasks = [task("t", 1, &["Vision", "Main"])];
    let mut plc = MultiPlc::new(ok, Limits::default(), &tasks);
    plc.scan().scan();
    assert_eq!(
        plc.show_all(&["Main.Seen", "Main.Ok", "Main.Elapsed"]),
        "85 TRUE 1000000ns"
    );

    // Local variable with the name of a PROGRAM hides it (R-3.1.8).
    let shadowed = "TYPE Box : STRUCT PartCount : INT := 7; END_STRUCT; END_TYPE
        PROGRAM Vision VAR PartCount : INT := 99; END_VAR END_PROGRAM
        PROGRAM Main
            VAR Vision : Box; x : INT; END_VAR
            x := Vision.PartCount;
        END_PROGRAM";
    let mut plc = MultiPlc::new(shadowed, Limits::default(), &tasks);
    plc.scan();
    assert_eq!(plc.show("Main.x"), "7");

    // Writing another PROGRAM's variable is E0402.
    let bad_write = "PROGRAM Vision VAR x : INT; END_VAR END_PROGRAM
        PROGRAM Main Vision.x := 1; END_PROGRAM";
    assert_eq!(diag_codes(bad_write, &tasks), [("E0402", 2)]);

    // Calling another PROGRAM's instance is E0412.
    let bad_call = "PROGRAM Vision VAR t : TON; END_VAR t(IN := FALSE); END_PROGRAM
        PROGRAM Main Vision.t(IN := TRUE); END_PROGRAM";
    assert_eq!(diag_codes(bad_call, &tasks), [("E0412", 2)]);

    // Passing another PROGRAM's variable as VAR_IN_OUT is E0509.
    let bad_in_out = "FUNCTION Inc VAR_IN_OUT a : INT; END_VAR a := a + 1; END_FUNCTION
        PROGRAM Vision VAR x : INT; END_VAR END_PROGRAM
        PROGRAM Main Inc(Vision.x); END_PROGRAM";
    assert_eq!(diag_codes(bad_in_out, &tasks), [("E0509", 3)]);
}

// R-16.2.1, R-16.2.2, R-16.2.3
#[test]
fn task_order_multi_program_runs_and_fast_task_step_budget() {
    // Shorter every_ms goes first; same every_ms keeps machine.toml order;
    // programs inside one task run in machine.toml order.
    let text = "VAR_GLOBAL log : ARRAY[1..12] OF INT; n : INT; END_VAR
        FUNCTION Record VAR_INPUT id : INT; END_VAR
            IF n < 12 THEN n := n + 1; log[n] := id; END_IF;
        END_FUNCTION
        PROGRAM P1 Record(1); END_PROGRAM
        PROGRAM P2 Record(2); END_PROGRAM
        PROGRAM P3 Record(3); END_PROGRAM
        PROGRAM P4 Record(4); END_PROGRAM";
    // Listed in machine.toml as: slow(every=2: P4), fast_a(every=1: P1, P2), fast_b(every=1: P3).
    // Execution order per R-16.2.2: fast_a (P1, P2), fast_b (P3), slow (P4).
    let tasks = [
        task("slow", 2, &["P4"]),
        task("fast_a", 1, &["P1", "P2"]),
        task("fast_b", 1, &["P3"]),
    ];
    let mut plc = MultiPlc::new(text, Limits::default(), &tasks);
    plc.scan(); // scan 0: 1, 2, 3, 4
    plc.scan(); // scan 1: 1, 2, 3
    plc.scan(); // scan 2: 1, 2, 3, 4
    assert_eq!(
        plc.show_all(&[
            "n", "log[1]", "log[2]", "log[3]", "log[4]", "log[5]", "log[6]", "log[7]", "log[8]",
            "log[9]", "log[10]", "log[11]",
        ]),
        "11 1 2 3 4 1 2 3 1 2 3 4"
    );

    // Late scan: tasks still count scans, while timers use real program time (R-16.2.1).
    let timer_prog = "PROGRAM Slow
            VAR t : TON; Runs : INT; END_VAR
            Runs := Runs + 1;
            t(IN := TRUE, PT := T#1h);
        END_PROGRAM";
    let mut plc = MultiPlc::new(timer_prog, Limits::default(), &[task("slow", 2, &["Slow"])]);
    plc.scan_dt(MS as u64); // scan 0 (now=0): starts, Runs=1, ET=0
    plc.scan_dt(5 * MS as u64); // scan 1 (now=5ms): slow doesn't start
    plc.scan_dt(MS as u64); // scan 2 (now=6ms): slow starts, Runs=2, ET=6ms
    assert_eq!(plc.show_all(&["Slow.Runs", "Slow.t.ET"]), "2 6000000ns");

    // All every == 1 tasks share steps_per_scan (R-16.2.3 -> F0004).
    let heavy =
        "PROGRAM A VAR i, s : INT; END_VAR FOR i := 1 TO 250 DO s := s + 1; END_FOR; END_PROGRAM
        PROGRAM B VAR i, s : INT; END_VAR FOR i := 1 TO 250 DO s := s + 1; END_FOR; END_PROGRAM";
    let limits = Limits {
        steps_per_scan: 4_000,
        ..Limits::default()
    };
    let tasks = [task("a", 1, &["A"]), task("b", 1, &["B"])];
    let mut plc = MultiPlc::new(heavy, limits, &tasks);
    let fault = plc.try_scan().expect_err("shared fast budget exceeded");
    assert_eq!(fault.error, VmError::TooManySteps);
    assert_eq!(fault.task, 1);
}

// R-16.2.4, R-16.2.5, R-16.2.7
#[test]
fn six_scan_table_slices_left_out_and_overrun_separation() {
    // Matches the 6-scan table in R-16.2: fast every 1 ms, slow every 4 ms, slow needs ~2.5 slices.
    let text = "PROGRAM Fast
            VAR Runs : INT; END_VAR
            Runs := Runs + 1;
        END_PROGRAM
        PROGRAM Slow
            VAR i, Acc, Ends : INT; END_VAR
            FOR i := 1 TO 30 DO
                Acc := Acc + 1;
            END_FOR;
            Ends := Ends + 1;
        END_PROGRAM";
    let limits = Limits {
        scan_us: 1_000,
        steps_per_scan: 1_000_000,
        // Each FOR pass is ~12 steps, so 30 passes is ~360 steps -> ~2.5 slices at slice=150.
        steps_per_slice: 150,
        ..Limits::default()
    };
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 4, &["Slow"])];
    let mut plc = MultiPlc::new(text, limits, &tasks);

    // Scan 1 (tick 0): fast runs, slow starts and pauses (slice used up)
    plc.scan();
    assert_eq!(plc.show_all(&["Fast.Runs", "Slow.Ends"]), "1 0");
    assert!(plc.machine.is_open());
    assert!(plc.machine.slice_is_used_up());

    // Scan 2 (tick 1): fast runs, slow goes on and pauses again
    plc.scan();
    assert_eq!(plc.show_all(&["Fast.Runs", "Slow.Ends"]), "2 0");
    assert!(plc.machine.is_open());
    assert!(plc.machine.slice_is_used_up());

    // Scan 3 (tick 2): fast runs, slow finishes
    plc.scan();
    assert_eq!(plc.show_all(&["Fast.Runs", "Slow.Ends"]), "3 1");
    assert!(!plc.machine.is_open());
    assert!(!plc.machine.slice_is_used_up());

    // Scan 4 (tick 3): only fast runs
    plc.scan();
    assert_eq!(plc.show_all(&["Fast.Runs", "Slow.Ends"]), "4 1");
    assert!(!plc.machine.is_open());

    // Scan 5 (tick 4): fast runs, slow starts second run
    plc.scan();
    assert_eq!(plc.show_all(&["Fast.Runs", "Slow.Ends"]), "5 1");
    assert!(plc.machine.is_open());

    // Scan 6 (tick 5): fast runs, slow goes on
    plc.scan();
    assert_eq!(plc.show_all(&["Fast.Runs", "Slow.Ends"]), "6 1");
    assert!(plc.machine.is_open());
    assert_eq!(plc.machine.tasks()[1].starts, 2);
    assert_eq!(plc.machine.tasks()[1].ends, 1);
    assert_eq!(plc.machine.tasks()[1].left_out, 0);

    // Per R-16.2.5: if slow takes > every scans, starts are left out and counted,
    // and during hold(true) no start counts as left out even while the slow run stays open across
    // due ticks.
    let limits_small = Limits {
        scan_us: 1_000,
        steps_per_scan: 1_000_000,
        steps_per_slice: 20,
        ..Limits::default()
    };
    let mut plc2 = MultiPlc::new(
        text,
        limits_small,
        &[task("fast", 1, &["Fast"]), task("slow", 2, &["Slow"])],
    );
    // Scans 0..=4: slow starts at tick 0, misses ticks 2 and 4 while still open.
    for _ in 0..5 {
        plc2.scan();
    }
    assert!(plc2.machine.is_open(), "slow run must still be open");
    let before = plc2.machine.tasks()[1].left_out;
    assert!(before >= 2, "expected left_out >= 2, got {before}");
    plc2.machine.hold(true);
    // Cross ticks 6 and 8 while slow is still open: left_out must NOT increase.
    plc2.scan(); // tick 5
    plc2.scan(); // tick 6 (due while open & held)
    assert!(
        plc2.machine.is_open(),
        "slow run must stay open past tick 6"
    );
    plc2.scan(); // tick 7
    plc2.scan(); // tick 8 (due while open & held)
    assert_eq!(
        plc2.machine.tasks()[1].left_out,
        before,
        "hold(true) must not increment left_out"
    );
}

// R-16.2.6
#[test]
fn slow_task_running_too_long_stops_with_f0008() {
    let endless = "PROGRAM Fast VAR c : INT; END_VAR c := c + 1; END_PROGRAM
        PROGRAM Slow VAR x : INT; END_VAR WHILE TRUE DO x := x + 1; END_WHILE; END_PROGRAM";
    // scan_us = 1000 (1ms), every = 2 (2ms) -> 10*2ms = 20ms, floored at 100ms = 100 scans!
    let limits = Limits {
        scan_us: 1_000,
        steps_per_scan: 1_000_000,
        steps_per_slice: 50,
        ..Limits::default()
    };
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 2, &["Slow"])];
    let mut plc = MultiPlc::new(endless, limits, &tasks);
    for _ in 0..99 {
        plc.scan();
    }
    let fault = plc.try_scan().expect_err("expected F0008 at 100 ms floor");
    assert_eq!(fault.error, VmError::TaskTooLong);
    assert_eq!(fault.task, 1);
    let msg = plc.fault_message(fault);
    assert!(msg.starts_with("F0008:"), "{msg}");
    assert!(msg.contains("slow"), "{msg}");
    assert!(!plc.machine.is_open());

    // scan_us = 10_000 (10ms), every = 2 (20ms) -> 10 * 20ms = 200ms = 20 scans (> 100ms).
    let limits2 = Limits {
        scan_us: 10_000,
        steps_per_scan: 1_000_000,
        steps_per_slice: 50,
        ..Limits::default()
    };
    let mut plc2 = MultiPlc::new(endless, limits2, &tasks);
    for _ in 0..19 {
        plc2.scan();
    }
    let fault = plc2.try_scan().expect_err("expected F0008 at 10 * every");
    assert_eq!(fault.error, VmError::TaskTooLong);
    assert_eq!(fault.task, 1);
}

// R-16.3.1, R-16.3.2
#[test]
fn statement_atomicity_count_plus_one_and_10000_byte_struct() {
    // 1. `Count := Count + 1` in both fast and slow tasks loses NOTHING, even at slice = 1!
    let counter = "VAR_GLOBAL Count : DINT; END_VAR
        PROGRAM Fast
            VAR FastAdds : DINT; END_VAR
            Count := Count + 1;
            FastAdds := FastAdds + 1;
        END_PROGRAM
        PROGRAM Slow
            VAR i : INT; SlowAdds : DINT; END_VAR
            FOR i := 1 TO 15 DO
                Count := Count + 1;
                SlowAdds := SlowAdds + 1;
            END_FOR;
        END_PROGRAM";
    for slice in [1, 3, 17, 1_000] {
        let limits = Limits {
            scan_us: 1_000,
            steps_per_slice: slice,
            ..Limits::default()
        };
        let tasks = [task("fast", 1, &["Fast"]), task("slow", 4, &["Slow"])];
        let mut plc = MultiPlc::new(counter, limits, &tasks);
        for _ in 0..60 {
            plc.scan();
        }
        // Finish any open slow run so SlowAdds catches up with Count.
        plc.machine.hold(true);
        while plc.machine.is_open() {
            plc.scan();
        }
        let Value::Int(count) = plc.get("Count") else {
            unreachable!()
        };
        let Value::Int(fast) = plc.get("Fast.FastAdds") else {
            unreachable!()
        };
        let Value::Int(slow) = plc.get("Slow.SlowAdds") else {
            unreachable!()
        };
        assert_eq!(count, fast + slow, "lost count at slice={slice}");
        assert!(slow > 0);
    }

    // 2. A 10,000-byte structure (2500 DINTs) written in one assignment is NEVER seen half!
    let big_struct = "TYPE Big : STRUCT
            Tag : DINT;
            Data : ARRAY[1..2499] OF DINT;
        END_STRUCT; END_TYPE
        VAR_GLOBAL Shared : Big; END_VAR
        PROGRAM Fast
            VAR Gen : DINT; Work : Big; END_VAR
            Gen := Gen + 1;
            Work.Tag := Gen;
            Work.Data[1] := Gen;
            Work.Data[1250] := Gen;
            Work.Data[2499] := Gen;
            Shared := Work;
        END_PROGRAM
        PROGRAM Slow
            VAR Local : Big; Torn : BOOL; Checks : DINT; END_VAR
            Local := Shared;
            IF Local.Tag <> Local.Data[1] OR Local.Tag <> Local.Data[1250] OR Local.Tag <> Local.Data[2499] THEN
                Torn := TRUE;
            END_IF;
            Checks := Checks + 1;
        END_PROGRAM";
    let limits = Limits {
        scan_us: 1_000,
        steps_per_slice: 1,
        ..Limits::default()
    };
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 3, &["Slow"])];
    let mut plc = MultiPlc::new(big_struct, limits, &tasks);
    for _ in 0..40 {
        plc.scan();
    }
    assert_eq!(plc.show("Slow.Torn"), "FALSE");
    let Value::Int(checks) = plc.get("Slow.Checks") else {
        unreachable!()
    };
    assert!(checks >= 5, "expected multiple checks, got {checks}");
}

// R-16.3.3, R-16.3.4, R-16.3.6, R-16.4.4
#[test]
fn static_cross_task_diagnostics_e0314_w0106_w0107() {
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 20, &["Slow"])];

    // Per R-16.3.3 (W0106): variable written by two tasks (directly and via a shared FUNCTION).
    let w0106_direct = "VAR_GLOBAL g : INT; END_VAR
        PROGRAM Fast g := 1; END_PROGRAM
        PROGRAM Slow g := 2; END_PROGRAM";
    assert_eq!(diag_codes(w0106_direct, &tasks), [("W0106", 3)]);

    let w0106_via_fn = "VAR_GLOBAL g : INT; END_VAR
        FUNCTION Touch g := g + 1; END_FUNCTION
        PROGRAM Fast Touch(); END_PROGRAM
        PROGRAM Slow Touch(); END_PROGRAM";
    assert_eq!(diag_codes(w0106_via_fn, &tasks), [("W0106", 2)]);

    // Per R-16.3.4 (E0314): global instance used by two tasks.
    let e0314_inst = "VAR_GLOBAL t : TON; END_VAR
        PROGRAM Fast t(IN := TRUE, PT := T#1s); END_PROGRAM
        PROGRAM Slow t(IN := FALSE, PT := T#1s); END_PROGRAM";
    assert_eq!(diag_codes(e0314_inst, &tasks), [("E0314", 3)]);

    // Passing global instance as VAR_IN_OUT in second task is also E0314.
    let e0314_inst_io =
        "FUNCTION Drive VAR_IN_OUT timer : TON; END_VAR timer(IN := TRUE, PT := T#1s); END_FUNCTION
        VAR_GLOBAL t : TON; END_VAR
        PROGRAM Fast t(IN := FALSE, PT := T#1s); END_PROGRAM
        PROGRAM Slow Drive(t); END_PROGRAM";
    assert_eq!(diag_codes(e0314_inst_io, &tasks), [("E0314", 4)]);

    // Per R-16.4.4 (E0314): same output bit written by two tasks.
    let e0314_out = "PROGRAM Fast %QX0.0 := TRUE; END_PROGRAM
        PROGRAM Slow %QX0.0 := FALSE; END_PROGRAM";
    assert_eq!(diag_codes(e0314_out, &tasks), [("E0314", 2)]);

    // Different bits of the same output byte are allowed!
    let distinct_bits = "PROGRAM Fast %QX0.0 := TRUE; END_PROGRAM
        PROGRAM Slow %QX0.1 := TRUE; END_PROGRAM";
    assert_eq!(diag_codes(distinct_bits, &tasks), []);

    // Per R-16.3.6 (W0107): exact example from docs/language.md!
    let w0107_loop =
        "TYPE Stroke : STRUCT Force : ARRAY[1..10] OF REAL; Count : INT; END_STRUCT; END_TYPE
        VAR_GLOBAL LastStroke : Stroke; END_VAR
        PROGRAM Fast VAR Now : Stroke; END_VAR LastStroke := Now; END_PROGRAM
        PROGRAM Slow
            VAR i : INT; Sum : REAL; END_VAR
            FOR i := 1 TO 10 DO Sum := Sum + LastStroke.Force[i]; END_FOR;
        END_PROGRAM";
    assert_eq!(diag_codes(w0107_loop, &tasks), [("W0107", 6)]);

    // Copying the whole structure first clears W0107!
    let w0107_copy =
        "TYPE Stroke : STRUCT Force : ARRAY[1..10] OF REAL; Count : INT; END_STRUCT; END_TYPE
        VAR_GLOBAL LastStroke : Stroke; END_VAR
        PROGRAM Fast VAR Now : Stroke; END_VAR LastStroke := Now; END_PROGRAM
        PROGRAM Slow
            VAR Mine : Stroke; i : INT; Sum : REAL; END_VAR
            Mine := LastStroke;
            FOR i := 1 TO 10 DO Sum := Sum + Mine.Force[i]; END_FOR;
        END_PROGRAM";
    assert_eq!(diag_codes(w0107_copy, &tasks), []);

    // Single statement reading two parts -> no W0107; two sequential statements -> W0107.
    let w0107_one_stmt = "TYPE Pair : STRUCT a, b : INT; END_STRUCT; END_TYPE
        VAR_GLOBAL P : Pair; END_VAR
        PROGRAM Fast VAR w : Pair; END_VAR P := w; END_PROGRAM
        PROGRAM Slow VAR s : INT; END_VAR s := P.a + P.b; END_PROGRAM";
    assert_eq!(diag_codes(w0107_one_stmt, &tasks), []);

    let w0107_two_stmts = "TYPE Pair : STRUCT a, b : INT; END_STRUCT; END_TYPE
        VAR_GLOBAL P : Pair; END_VAR
        PROGRAM Fast VAR w : Pair; END_VAR P := w; END_PROGRAM
        PROGRAM Slow VAR x, y : INT; END_VAR x := P.a; y := P.b; END_PROGRAM";
    assert_eq!(diag_codes(w0107_two_stmts, &tasks), [("W0107", 4)]);

    // IF branches take max (1 each -> no W0107).
    let w0107_if_max = "TYPE Pair : STRUCT a, b : INT; END_STRUCT; END_TYPE
        VAR_GLOBAL P : Pair; END_VAR
        PROGRAM Fast VAR w : Pair; END_VAR P := w; END_PROGRAM
        PROGRAM Slow VAR flag : BOOL; x : INT; END_VAR IF flag THEN x := P.a; ELSE x := P.b; END_IF; END_PROGRAM";
    assert_eq!(diag_codes(w0107_if_max, &tasks), []);

    // Slow writer and fast reader -> no W0107.
    let w0107_reverse = "TYPE Pair : STRUCT a, b : INT; END_STRUCT; END_TYPE
        VAR_GLOBAL P : Pair; END_VAR
        PROGRAM Fast VAR x, y : INT; END_VAR x := P.a; y := P.b; END_PROGRAM
        PROGRAM Slow VAR w : Pair; END_VAR P := w; END_PROGRAM";
    assert_eq!(diag_codes(w0107_reverse, &tasks), []);

    // Bit-string written as a whole by Fast and read bit-by-bit across statements by Slow -> W0107.
    let w0107_bits = "VAR_GLOBAL Status : WORD; END_VAR
        PROGRAM Fast Status := 16#00FF; END_PROGRAM
        PROGRAM Slow VAR a, b : BOOL; END_VAR a := Status.0; b := Status.1; END_PROGRAM";
    assert_eq!(diag_codes(w0107_bits, &tasks), [("W0107", 3)]);

    // Calling a global instance in Fast while Slow writes an input of it -> W0106.
    let w0106_inst_input = "VAR_GLOBAL t : TON; END_VAR
        PROGRAM Fast t(IN := TRUE, PT := T#1s); END_PROGRAM
        PROGRAM Slow t.IN := FALSE; END_PROGRAM";
    assert_eq!(diag_codes(w0106_inst_input, &tasks), [("W0106", 3)]);

    // Distinct constant array elements of global instances in different tasks -> no E0314
    // (only W0106 because R-16.3.3 counts a global array as a whole).
    let distinct_array_inst = "VAR_GLOBAL Timers : ARRAY[1..2] OF TON; END_VAR
        PROGRAM Fast Timers[1](IN := TRUE, PT := T#1s); END_PROGRAM
        PROGRAM Slow Timers[2](IN := TRUE, PT := T#1s); END_PROGRAM";
    assert_eq!(diag_codes(distinct_array_inst, &tasks), [("W0106", 3)]);
}

// R-16.3.5, R-16.5.2, R-16.5.3
#[test]
fn external_writes_alarms_and_copies_between_statements_of_paused_task() {
    let text = "VAR_GLOBAL Cmd : INT := 1; END_VAR
        PROGRAM Fast END_PROGRAM
        PROGRAM Slow
            VAR
                A, B : INT;
                Fault : ALARM := (Text := 'Slow alarm');
            END_VAR
            A := Cmd;
            Fault(Signal := TRUE, Ack := FALSE);
            B := Cmd;
        END_PROGRAM";
    let limits = Limits {
        scan_us: 1_000,
        steps_per_slice: 1,
        ..Limits::default()
    };
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 5, &["Slow"])];
    let mut plc = MultiPlc::new(text, limits, &tasks);

    // Scan 0: executes `A := Cmd;` (1) and pauses before `Fault(...)`
    plc.scan();
    assert!(plc.machine.is_open());
    assert_eq!(plc.show_all(&["Slow.A", "Slow.B"]), "1 0"); // R-16.5.3: mid-run state visible

    // Scan 1: executes `Fault(Signal := TRUE)` and pauses before `B := Cmd;`
    plc.scan();
    assert!(plc.machine.is_open());
    assert_eq!(plc.show("Slow.Fault.Active"), "TRUE"); // R-16.5.2: alarm visible while paused

    // External write between scans (R-16.3.5)
    plc.set("Cmd", Value::Int(99));
    plc.scan();
    assert!(!plc.machine.is_open());
    assert_eq!(plc.show_all(&["Slow.A", "Slow.B"]), "1 99");
}

// R-16.4.1, R-16.4.2, R-16.4.3, R-16.5.1
#[test]
fn inputs_outputs_and_time_are_captured_at_start_and_outputs_commit_at_end() {
    let text = "PROGRAM Fast
            VAR n : USINT; END_VAR
            n := n + 1;
            %QB1 := USINT_TO_BYTE(n);
        END_PROGRAM
        PROGRAM Slow
            VAR
                In1, In2 : BYTE;
                OtherOut1, OtherOut2 : BYTE;
                T1, T2 : TIME;
                Watch : TON;
            END_VAR
            In1 := %IB0;
            OtherOut1 := %QB1;
            T1 := TIME();
            %QX0.0 := TRUE;
            Watch(IN := TRUE, PT := T#1s);
            In2 := %IB0;
            OtherOut2 := %QB1;
            T2 := TIME();
            %QX0.1 := TRUE;
        END_PROGRAM";
    let limits = Limits {
        scan_us: 1_000,
        steps_per_slice: 1,
        ..Limits::default()
    };
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 20, &["Slow"])];
    let mut plc = MultiPlc::new(text, limits, &tasks);

    // Scan 0 (now=0): %IB0 = 11, Fast writes %QB1 = 1 before Slow starts.
    plc.io.inputs[0] = 11;
    plc.scan();
    assert!(plc.machine.is_open());
    assert_eq!(
        plc.io.outputs[0], 0,
        "R-16.4.2: slow outputs stay off until run ends"
    );
    assert_eq!(plc.io.outputs[1], 1);

    // Change %IB0 on later scans while Slow is paused; Fast advances %QB1 and now_ns advances!
    let mut scans = 1;
    while plc.machine.is_open() {
        plc.io.inputs[0] = 200;
        assert_eq!(
            plc.io.outputs[0], 0,
            "slow outputs still off on scan {scans}"
        );
        plc.scan();
        scans += 1;
        assert!(scans < 30);
    }
    // Now Slow has finished: BOTH %QX0.0 and %QX0.1 appear together!
    assert_eq!(plc.io.outputs[0], 0b11);
    assert_eq!(plc.show_all(&["Slow.In1", "Slow.In2"]), "11 11");
    assert_eq!(plc.show_all(&["Slow.OtherOut1", "Slow.OtherOut2"]), "1 1");
    assert_eq!(plc.show_all(&["Slow.T1", "Slow.T2"]), "0ns 0ns");
}

// R-16.6.1, R-16.6.2
#[test]
fn fault_stops_all_tasks_and_drop_runs_discards_outputs_and_restarts() {
    let text = "VAR_GLOBAL Divisor : INT := 1; END_VAR
        PROGRAM Fast
            VAR r : INT; END_VAR
            r := 10 / Divisor;
        END_PROGRAM
        PROGRAM Slow
            VAR Step : INT; END_VAR
            Step := 1;
            %QX0.0 := TRUE;
            Step := 2;
            %QX0.1 := TRUE;
        END_PROGRAM";
    let limits = Limits {
        scan_us: 1_000,
        steps_per_slice: 1,
        ..Limits::default()
    };
    let tasks = [task("fast", 1, &["Fast"]), task("slow", 10, &["Slow"])];
    let mut plc = MultiPlc::new(text, limits, &tasks);

    // Start Slow and pause after writing %QX0.0 inside its private image.
    plc.scan();
    plc.scan();
    assert!(plc.machine.is_open());
    assert_eq!(plc.io.outputs[0], 0);

    // Per R-16.6.2: drop_runs discards Slow's uncommitted outputs and restarts from first statement.
    plc.machine.drop_runs();
    assert!(!plc.machine.is_open());
    assert_eq!(plc.io.outputs[0], 0);
    plc.scan();
    assert_eq!(plc.show("Slow.Step"), "1");
    assert!(plc.machine.is_open());

    // Per R-16.6.1: fault in Fast stops all tasks and drops Slow's open run.
    plc.set("Divisor", Value::Int(0));
    let fault = plc.try_scan().expect_err("expected division by zero");
    assert_eq!(fault.error, VmError::DivisionByZero);
    assert_eq!(fault.task, 0);
    assert!(!plc.machine.is_open());
    assert_eq!(plc.io.outputs[0], 0);
    let msg = plc.fault_message(fault);
    assert!(msg.contains("fast"), "{msg}");
}
