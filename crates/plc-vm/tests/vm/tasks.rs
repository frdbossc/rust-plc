//! Multi-task scheduling, marks, slices, I/O snapshots, hold, drop_runs, and F0008
//! (chapter 16 of `docs/language.md`).

use std::sync::Arc;

use allocation_counter::measure;
use plc_vm::memory::{DEFAULT_SCAN_US, INPUTS_START, OUTPUTS_START, OUTPUT_BYTES};
use plc_vm::{
    verify, IntType, IoBytes, LineEntry, Lines, Machine, MemType, Op, Program, TaskInfo, TaskState,
    VmError,
};

use crate::builder::{call, load, store, Builder, FRAMES, WINDOW};
use crate::names::Names;

const DINT: MemType = MemType::I32;
const LINT: MemType = MemType::I64;
const BYTE: MemType = MemType::U8;

fn push(value: i32) -> Op {
    Op::PushI { value }
}

fn task_info(name: &str, every: u32, programs: &[u16], written_bytes: &[(usize, u8)]) -> TaskInfo {
    let mut written = [0u8; OUTPUT_BYTES];
    for &(byte, mask) in written_bytes {
        written[byte] |= mask;
    }
    TaskInfo {
        name: name.to_string(),
        every,
        programs: programs.into(),
        written,
        frames: FRAMES,
        refs: 4,
    }
}

fn start(program: Program) -> Machine {
    if let Err(e) = verify(&program) {
        panic!("{e}\n{program}");
    }
    Machine::new(Arc::new(program))
}

fn dint(machine: &Machine, at: u32) -> i32 {
    i32::from_le_bytes(machine.data()[at as usize..][..4].try_into().unwrap())
}

fn lint(machine: &Machine, at: u32) -> i64 {
    i64::from_le_bytes(machine.data()[at as usize..][..8].try_into().unwrap())
}

/// Emits one marked statement: `var := var + delta;` (4 instructions, 4 steps).
fn add_stmt(b: &mut Builder, var: u32, delta: i32) {
    b.mark()
        .op(load(DINT, var))
        .op(push(delta))
        .op(Op::Add { ty: IntType::I32 })
        .op(store(DINT, var));
}

/// The 6-scan table of R-16.2: `fast` every 1 ms, `slow` every 4 ms needing ~2.5 slices.
// R-16.2.1, R-16.2.2, R-16.2.3, R-16.2.4
#[test]
fn the_six_scan_table() {
    let mut b = Builder::new();
    let fast_count = b.var(&0i32.to_le_bytes());
    let slow_count = b.var(&0i32.to_le_bytes());

    // Fast: 1 statement + RET (5 steps)
    add_stmt(&mut b, fast_count, 1);
    b.op(Op::Ret);
    let fast_fn = b.function("Fast", 0);

    // Slow: 5 marked statements (4 steps each = 20 steps) + RET (1 step) = 21 steps.
    // With slice = 8 steps:
    //   Scan 1: runs stmt 1 (4), stmt 2 (4) -> budget 0 -> hits mark of stmt 3 -> pauses! (2 stmts)
    //   Scan 2: runs stmt 3 (4), stmt 4 (4) -> budget 0 -> hits mark of stmt 5 -> pauses! (4 stmts)
    //   Scan 3: runs stmt 5 (4), RET (1) -> finishes! (5 stmts, 3 steps left in slice)
    for _ in 0..5 {
        add_stmt(&mut b, slow_count, 1);
    }
    b.op(Op::Ret);
    let slow_fn = b.function("Slow", 0);

    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        8,
        vec![
            task_info("fast", 1, &[fast_fn], &[]),
            task_info("slow", 4, &[slow_fn], &[]),
        ],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();

    let expected = [
        // (fast_count, slow_count, is_open, slice_used_up, tasks_run, slow_starts, slow_ends, slow_open_scans)
        (1, 2, true, true, 0b11, 1, 0, 1), // Scan 1: fast, slow starts
        (2, 4, true, true, 0b11, 1, 0, 2), // Scan 2: fast, slow goes on
        (3, 5, false, false, 0b11, 1, 1, 0), // Scan 3: fast, slow ends
        (4, 5, false, false, 0b01, 1, 1, 0), // Scan 4: fast only
        (5, 7, true, true, 0b11, 2, 1, 1), // Scan 5: fast, slow starts again
        (6, 9, true, true, 0b11, 2, 1, 2), // Scan 6: fast, slow goes on
    ];
    for (i, &(fc, sc, open, slice_up, ran, starts, ends, open_scans)) in expected.iter().enumerate()
    {
        machine.scan(1_000_000, &mut io).unwrap();
        assert_eq!(dint(&machine, fast_count), fc, "scan {}", i + 1);
        assert_eq!(dint(&machine, slow_count), sc, "scan {}", i + 1);
        assert_eq!(machine.is_open(), open, "scan {}", i + 1);
        assert_eq!(machine.slice_is_used_up(), slice_up, "scan {}", i + 1);
        assert_eq!(machine.tasks_run(), ran, "scan {}", i + 1);
        let slow = machine.tasks()[1];
        assert_eq!(
            (slow.starts, slow.ends, slow.open_scans, slow.left_out),
            (starts, ends, open_scans, 0),
            "scan {}",
            i + 1
        );
    }
    assert_eq!(machine.tasks()[0].longest_scans, 1);
    assert_eq!(machine.tasks()[1].longest_scans, 3);
    assert_eq!(machine.tasks()[1].longest_steps, 21);
}

/// Priority order is shortest `every` first, then `machine.toml` order, regardless of task list
/// order, while `machine.tasks()` preserves `machine.toml` order.
// R-16.2.2
#[test]
fn tasks_run_in_priority_order() {
    let mut b = Builder::new();
    let log = b.var(&0i32.to_le_bytes());
    let mut emit_log = |name: &str, digit: i32| {
        b.mark()
            .op(load(DINT, log))
            .op(push(10))
            .op(Op::Mul { ty: IntType::I32 })
            .op(push(digit))
            .op(Op::Add { ty: IntType::I32 })
            .op(store(DINT, log))
            .op(Op::Ret);
        b.function(name, 0)
    };
    let p_slow = emit_log("P_Slow", 4);
    let p_med_b = emit_log("P_MedB", 3);
    let p_fast = emit_log("P_Fast", 1);
    let p_med_a = emit_log("P_MedA", 2);

    // Declared out of `every` order: slow(4), med_b(2), fast(1), med_a(2).
    // Priority order must be: fast(1) -> digit 1, med_b(2) -> digit 3 (earlier in list!),
    // med_a(2) -> digit 2, slow(4) -> digit 4.
    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        10_000,
        vec![
            task_info("slow", 4, &[p_slow], &[]),
            task_info("med_b", 2, &[p_med_b], &[]),
            task_info("fast", 1, &[p_fast], &[]),
            task_info("med_a", 2, &[p_med_a], &[]),
        ],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();
    machine.scan(1_000_000, &mut io).unwrap();
    assert_eq!(dint(&machine, log), 1324);
    // All 4 tasks ran in scan 1 -> mask 0b1111, and `tasks()` is in declared order.
    assert_eq!(machine.tasks_run(), 0b1111);
    for state in machine.tasks() {
        assert_eq!((state.starts, state.ends), (1, 1));
    }

    // Scan 2: only fast (index 2) runs.
    machine.scan(1_000_000, &mut io).unwrap();
    assert_eq!(machine.tasks_run(), 1 << 2);
    assert_eq!(machine.tasks()[2].starts, 2);
    assert_eq!(machine.tasks()[0].starts, 1);
}

/// Multiple `every == 1` tasks share `steps_per_scan` (R-16.2.3).
#[test]
fn fast_tasks_share_steps_per_scan() {
    let build = |budget: u32| {
        let mut b = Builder::new();
        let x = b.var(&0i32.to_le_bytes());
        add_stmt(&mut b, x, 1);
        b.op(Op::Ret); // 5 steps
        let p1 = b.function("P1", 0);
        add_stmt(&mut b, x, 10);
        b.op(Op::Ret); // 5 steps
        let p2 = b.function("P2", 0);
        let program = b.build_tasks(
            DEFAULT_SCAN_US,
            budget,
            1_000,
            vec![
                task_info("fast1", 1, &[p1], &[]),
                task_info("fast2", 1, &[p2], &[]),
            ],
        );
        (program, x)
    };

    // Total needed = 10 steps. With 10 -> OK; with 9 -> F0004 in task 1 (P2).
    for (budget, ok) in [(10, true), (9, false)] {
        let (program, x) = build(budget);
        let mut machine = start(program);
        let res = machine.scan(1_000_000, &mut IoBytes::default());
        if ok {
            assert_eq!(res, Ok(()));
            assert_eq!(dint(&machine, x), 11);
        } else {
            let fault = res.unwrap_err();
            assert_eq!(fault.error, VmError::TooManySteps);
            assert_eq!(fault.task, 1);
        }
    }
}

/// A task with two PROGRAMs runs both in order within one run, including pausing between them
/// when the slice runs out at the boundary, and resets hidden references for the second PROGRAM.
// R-16.2.1
#[test]
fn a_task_runs_multiple_programs_in_order_and_pauses_between_them() {
    let mut b = Builder::new();
    let log = b.var(&0i32.to_le_bytes());
    let time_diff = b.var(&(-1i64).to_le_bytes());
    let t1 = b.var(&0i64.to_le_bytes());
    let high_addr = b.var(&[0x55; 16]) + 15;
    let found_zero = b.var(&[9; 8]);

    // P1: sets hidden ref 0 (len 1) to `high_addr`, records `Now` in `t1`, sets log = 1, RET.
    let s1 = b.reference(1);
    b.mark()
        .op(Op::Addr { at: high_addr })
        .op(Op::RefSet { slot: s1 });
    b.mark().op(Op::Now).op(store(LINT, t1));
    add_stmt(&mut b, log, 1);
    b.op(Op::Ret);
    let p1 = b.function("P1", 0);

    // P2: reads hidden ref 0 (len 8) BEFORE setting it (must be 0 = inputs[0..8]!),
    // checks Now - t1 (must be 0 even across scans!), adds 10 to log, RET.
    let s2 = b.reference(8);
    b.mark()
        .op(Op::RefGet { slot: s2 })
        .op(Op::LoadAt { ty: LINT })
        .op(store(LINT, found_zero));
    b.mark()
        .op(Op::Now)
        .op(load(LINT, t1))
        .op(Op::Sub { ty: IntType::I64 })
        .op(store(LINT, time_diff));
    add_stmt(&mut b, log, 10);
    b.op(Op::Ret);
    let p2 = b.function("P2", 0);

    // P1 has 2 + 2 + 4 + 1 = 9 steps. Slice = 9 so P1 finishes with slice_budget == 0!
    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        9,
        vec![task_info("slow", 4, &[p1, p2], &[])],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();
    io.inputs[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);

    // Scan 1: P1 completes, slice_budget == 0 -> pauses cleanly before P2!
    machine.scan(1_000_000, &mut io).unwrap();
    assert_eq!(dint(&machine, log), 1);
    assert!(machine.is_open());
    assert!(machine.slice_is_used_up());
    assert_eq!(machine.tasks()[0].ends, 0);

    // Scan 2: inputs change, time advances, P2 runs with snapshotted inputs and frozen now_ns!
    io.inputs[..8].fill(0xEE);
    machine.scan(5_000_000, &mut io).unwrap();
    assert_eq!(dint(&machine, log), 11);
    assert!(!machine.is_open());
    assert_eq!(machine.tasks()[0].ends, 1);
    assert_eq!(lint(&machine, time_diff), 0);
    assert_eq!(
        &machine.data()[found_zero as usize..][..8],
        &[1, 2, 3, 4, 5, 6, 7, 8]
    );
}

/// Starts that arrive while a run is still open are counted in `left_out`, and the next run
/// starts at the next multiple of `every` after it finishes (R-16.2.5).
#[test]
fn late_starts_are_counted_as_left_out() {
    let mut b = Builder::new();
    let count = b.var(&0i32.to_le_bytes());
    // 6 marked statements (4 steps each) + RET. Slice = 4 -> 1 statement per scan -> 6 scans.
    for _ in 0..6 {
        add_stmt(&mut b, count, 1);
    }
    b.op(Op::Ret);
    let slow = b.function("Slow", 0);

    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        4,
        vec![task_info("slow", 2, &[slow], &[])],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();

    // every = 2 -> due on ticks 0, 2, 4, 6, 8.
    // Run 1 starts on tick 0, runs on ticks 0,1,2,3,4,5 (finishes on tick 5 = scan 6).
    // Ticks 2 and 4 are left out -> left_out == 2.
    // Tick 6 (scan 7): starts Run 2!
    for scan in 1..=6 {
        machine.scan(1_000_000, &mut io).unwrap();
        let st = machine.tasks()[0];
        if scan < 6 {
            assert!(machine.is_open(), "scan {scan}");
            assert_eq!(st.ends, 0);
        } else {
            assert!(!machine.is_open());
            assert_eq!(st.ends, 1);
            assert_eq!(st.left_out, 2);
            assert_eq!(st.longest_scans, 6);
        }
    }
    // Scan 7 (tick 6): Run 2 starts!
    machine.scan(1_000_000, &mut io).unwrap();
    assert_eq!(machine.tasks()[0].starts, 2);
    assert_eq!(machine.tasks()[0].left_out, 2);
}

/// R-16.7.1 & R-16.2.5: `hold(true)` stops slow tasks from slowest to fastest, keeps `every = 1`
/// running, and does not increment `left_out` during hold. `take_over` preserves `tick`.
#[test]
fn hold_stops_slowest_first_without_left_out_and_take_over_keeps_tick() {
    let mut b = Builder::new();
    let fast_n = b.var(&0i32.to_le_bytes());
    let med_n = b.var(&0i32.to_le_bytes());
    let slow_n = b.var(&0i32.to_le_bytes());

    add_stmt(&mut b, fast_n, 1);
    b.op(Op::Ret);
    let p_fast = b.function("Fast", 0);

    add_stmt(&mut b, med_n, 1);
    b.op(Op::Ret);
    let p_med = b.function("Med", 0);

    // Slow: 6 statements (24 steps) + RET = 25 steps.
    // With slice = 12:
    //   tick 0: med runs (5 steps, 7 left), slow runs 2 stmts (8 steps, 0 left -> pauses at stmt 3)
    //   tick 1: slow runs 3 stmts (12 steps, 0 left -> pauses at stmt 6)
    //   tick 2: med is due AND slow is STILL OPEN -> med runs (5 steps, 7 left), slow runs stmt 6 + RET (5 steps) -> slow ends!
    //   tick 3: nothing slow open -> is_open() == false!
    //   tick 4: med is due, slow is NOT open, holding == true -> med does NOT start, left_out == 0!
    for _ in 0..6 {
        add_stmt(&mut b, slow_n, 1);
    }
    b.op(Op::Ret);
    let p_slow = b.function("Slow", 0);

    let program = Arc::new(b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        12,
        vec![
            task_info("fast", 1, &[p_fast], &[]),
            task_info("med", 2, &[p_med], &[]),
            task_info("slow", 4, &[p_slow], &[]),
        ],
    ));
    verify(&program).unwrap();
    let mut machine = Machine::new(program.clone());
    let mut io = IoBytes::default();

    // Scan 1 (tick 0): all 3 start; slow pauses open.
    machine.scan(1_000_000, &mut io).unwrap();
    assert!(machine.is_open());
    assert_eq!(machine.tasks()[1].starts, 1);
    assert_eq!(machine.tasks()[2].starts, 1);

    // Begin holding for online change!
    machine.hold(true);

    // Scan 2 (tick 1): fast runs, slow continues (still open).
    machine.scan(1_000_000, &mut io).unwrap();
    assert!(machine.is_open());
    assert_eq!(dint(&machine, fast_n), 2);

    // Scan 3 (tick 2): med is due; slower task `slow` IS still open -> med starts & finishes!
    // Then `slow` finishes in the same scan -> now no task is open!
    machine.scan(1_000_000, &mut io).unwrap();
    assert_eq!(machine.tasks()[1].starts, 2);
    assert_eq!(machine.tasks()[2].ends, 1);
    assert!(!machine.is_open());

    // Scan 4 (tick 3): fast runs; no slow task open.
    machine.scan(1_000_000, &mut io).unwrap();
    assert!(!machine.is_open());

    // Scan 5 (tick 4): BOTH med and slow are due, but holding == true and no slower task is open!
    // Neither med nor slow starts, and NEITHER increments `left_out`!
    machine.scan(1_000_000, &mut io).unwrap();
    assert_eq!(machine.tasks()[0].starts, 5);
    assert_eq!(machine.tasks()[1].starts, 2);
    assert_eq!(machine.tasks()[1].left_out, 0);
    assert_eq!(machine.tasks()[2].starts, 1);
    assert_eq!(machine.tasks()[2].left_out, 0);
    assert!(!machine.is_open());

    // Online change (`take_over`) at tick 5!
    // After take_over, new machine has tick = 5 (NOT 0!).
    // So scan 6 (tick 5): only fast runs (5 % 2 != 0, 5 % 4 != 0).
    // Scan 7 (tick 6): fast and med run (6 % 2 == 0, 6 % 4 != 0)!
    // Scan 9 (tick 8): slow runs (8 % 4 == 0)!
    let mut new_machine = Machine::new(program);
    new_machine.take_over(&machine, &mut plc_vm::CopyPlan::default());
    new_machine.scan(1_000_000, &mut io).unwrap(); // tick 5
    assert_eq!(new_machine.tasks()[0].starts, 1);
    assert_eq!(new_machine.tasks()[1].starts, 0);
    assert_eq!(new_machine.tasks()[2].starts, 0);

    new_machine.scan(1_000_000, &mut io).unwrap(); // tick 6
    assert_eq!(new_machine.tasks()[1].starts, 1);
    assert_eq!(new_machine.tasks()[2].starts, 0);

    new_machine.scan(1_000_000, &mut io).unwrap(); // tick 7
    new_machine.scan(1_000_000, &mut io).unwrap(); // tick 8
    assert_eq!(new_machine.tasks()[2].starts, 1);
}

/// R-16.6.2: `drop_runs()` drops open runs without committing outputs, resets tick to 0, and
/// clears `open_scans` and `slice_is_used_up`.
#[test]
fn drop_runs_discards_open_work_and_resets_tick() {
    let mut b = Builder::new();
    let count = b.var(&0i32.to_le_bytes());
    // Write 0xAA to %QB0 on stmt 1, then 3 more statements so it stays open after scan 1.
    b.mark().op(push(0xAA)).op(store(BYTE, OUTPUTS_START));
    for _ in 0..3 {
        add_stmt(&mut b, count, 1);
    }
    b.op(Op::Ret);
    let slow = b.function("Slow", 0);

    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        5,
        vec![task_info("slow", 5, &[slow], &[(0, 0xFF)])],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();

    machine.scan(1_000_000, &mut io).unwrap();
    assert!(machine.is_open());
    assert!(machine.slice_is_used_up());
    assert_eq!(machine.tasks()[0].open_scans, 1);
    // Output must NOT be committed yet!
    assert_eq!(io.outputs[0], 0);

    machine.drop_runs();
    assert!(!machine.is_open());
    assert!(!machine.slice_is_used_up());
    assert_eq!(machine.tasks()[0].open_scans, 0);
    assert_eq!(io.outputs[0], 0);

    // Next scan is tick 0 again -> slow starts immediately (not waiting for tick 5)!
    machine.scan(1_000_000, &mut io).unwrap();
    assert_eq!(machine.tasks()[0].starts, 2);
}

/// R-16.2.6 (F0008): respects both the 100 ms floor and `10 * every`, reports the exact task and
/// open duration in ms.
#[test]
fn endless_slow_task_stops_with_f0008_respecting_floor_and_ten_times_every() {
    let test_case = |scan_us: u32, every: u32, expected_scans: u32, expected_ms: &str| {
        let mut b = Builder::new();
        let x = b.var(&0i32.to_le_bytes());
        add_stmt(&mut b, x, 1);
        b.op(Op::Ret);
        let fast = b.function("Fast", 0);

        // Endless loop in slow task, with a mark on each pass so it pauses cleanly every slice!
        let loop_top = b.here();
        add_stmt(&mut b, x, 0);
        b.op(Op::Jump { to: loop_top });
        let slow = b.function("Slow", 0);

        let program = b.build_tasks(
            scan_us,
            10_000,
            10,
            vec![
                task_info("fast", 1, &[fast], &[]),
                task_info("slow", every, &[slow], &[]),
            ],
        );
        let lines = Lines {
            files: vec!["src/slow.st".to_string()],
            entries: vec![LineEntry {
                pc: 0,
                file: 0,
                line: 10,
            }],
        };
        let symbols = Names::new().build();
        let mut machine = start(program.clone());
        let mut io = IoBytes::default();

        for scan in 1..expected_scans {
            machine
                .scan(u64::from(scan_us) * 1_000, &mut io)
                .unwrap_or_else(|e| panic!("unexpected fault on scan {scan}: {e:?}"));
            // Fast task kept running every scan without ever faulting!
            assert_eq!(dint(&machine, x), scan as i32);
        }
        let fault = machine
            .scan(u64::from(scan_us) * 1_000, &mut io)
            .unwrap_err();
        assert_eq!(fault.error, VmError::TaskTooLong);
        assert_eq!(fault.task, 1);
        assert_eq!(fault.value, i64::from(expected_scans));
        assert!(!machine.is_open());
        let msg = fault.message(&program, &symbols, &lines);
        assert!(
            msg.starts_with(&format!(
                "F0008: task 'slow' did not finish within {expected_ms}, at src/slow.st:10 in Slow"
            )),
            "got: {msg}"
        );
    };

    // 10 * 4 = 40 < 100 -> floor of 100 ms (100 scans at 1 ms) applies!
    test_case(1_000, 4, 100, "100 ms");
    // 10 * 2 = 20 < 400 -> floor of 100 ms (400 scans at 250 us) applies!
    test_case(250, 2, 400, "100 ms");
    // 10 * 20 = 200 > 100 -> 10 * every (200 scans at 1 ms = 200 ms) applies!
    test_case(1_000, 20, 200, "200 ms");
}

/// R-16.3.1: `Count := Count + 1` in both tasks loses nothing, and a 10,000-byte structure copy
/// is never seen half-copied by the fast task, even with `steps_per_slice = 1`!
#[test]
fn statements_and_large_copies_are_never_split_even_with_slice_1() {
    let mut b = Builder::new();
    let count = b.var(&0i32.to_le_bytes());
    let src = b.var(&[0x5Au8; 10_000]);
    let dst = b.var(&[0x00u8; 10_000]);
    let saw_half = b.var(&0i32.to_le_bytes());

    // Fast: Count := Count + 1; check dst[0] == dst[9999] (if they differ, saw_half := 1).
    add_stmt(&mut b, count, 1);
    let ok_label = b.label();
    b.mark()
        .op(load(BYTE, dst))
        .op(load(BYTE, dst + 9_999))
        .op(Op::CmpI {
            cmp: plc_vm::Cmp::Eq,
            unsigned: false,
        })
        .op(Op::JumpT { to: ok_label });
    b.op(push(1)).op(store(DINT, saw_half));
    b.place(ok_label).op(Op::Ret);
    let fast = b.function("Fast", 0);

    // Slow: 5 increments of Count, then 10,000-byte Copy(src -> dst), then 5 more increments!
    for _ in 0..5 {
        add_stmt(&mut b, count, 1);
    }
    b.mark()
        .op(Op::Addr { at: src })
        .op(Op::Addr { at: dst })
        .op(Op::Copy { len: 10_000 });
    for _ in 0..5 {
        add_stmt(&mut b, count, 1);
    }
    b.op(Op::Ret);
    let slow = b.function("Slow", 0);

    // Slice = 1 step! Copy costs 157 steps — MUST NOT livelock, MUST finish whole Copy atomically!
    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        1,
        vec![
            task_info("fast", 1, &[fast], &[]),
            task_info("slow", 50, &[slow], &[]),
        ],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();
    let mut marks = [0u64; 2];
    let mut total_slow_marks = 0u64;

    let mut scans = 0;
    loop {
        scans += 1;
        machine
            .scan_with_marks(1_000_000, &mut io, &mut marks)
            .unwrap();
        total_slow_marks += marks[1];
        assert_eq!(
            dint(&machine, saw_half),
            0,
            "saw half-copied struct on scan {scans}"
        );
        if machine.tasks()[1].ends == 1 {
            break;
        }
        assert!(scans < 30, "livelocked with slice = 1!");
    }
    // 11 marked statements in slow -> 11 total marks, 1 per scan with slice = 1 -> 11 scans!
    assert_eq!(total_slow_marks, 11);
    // Count must equal scans (from fast) + 10 (from slow), zero lost updates!
    assert_eq!(dint(&machine, count), scans + 10);
    // Entire 10,000-byte dst must equal 0x5A.
    assert!(machine.data()[dst as usize..][..10_000]
        .iter()
        .all(|&byte| byte == 0x5A));
}

/// R-16.4.1, R-16.4.2, R-16.4.3, R-16.5.1:
/// - Inputs are snapshotted at run start.
/// - Slow outputs commit atomically only when the run ends.
/// - Reading another task's output sees its value at run start.
/// - `NOW` stays frozen at run start for the entire run.
#[test]
fn io_snapshots_atomic_outputs_and_frozen_time() {
    let mut b = Builder::new();
    let slow_in_start = b.var(&0u8.to_le_bytes());
    let slow_in_end = b.var(&0u8.to_le_bytes());
    let slow_saw_fast_q_start = b.var(&0u8.to_le_bytes());
    let slow_saw_fast_q_end = b.var(&0u8.to_le_bytes());
    let slow_t1 = b.var(&0i64.to_le_bytes());
    let slow_t2 = b.var(&0i64.to_le_bytes());
    let fast_t = b.var(&0i64.to_le_bytes());

    // Fast: %QB1 := %QB1 + 1; fast_t := NOW;
    b.mark()
        .op(load(BYTE, OUTPUTS_START + 1))
        .op(push(1))
        .op(Op::Add { ty: IntType::U8 })
        .op(store(BYTE, OUTPUTS_START + 1));
    b.mark().op(Op::Now).op(store(LINT, fast_t)).op(Op::Ret);
    let fast = b.function("Fast", 0);

    // Slow:
    //   stmt 1: %QB0 := 0x77;
    //   stmt 2: slow_in_start := %IB0;
    //   stmt 3: slow_saw_fast_q_start := %QB1;
    //   stmt 4: slow_t1 := NOW;
    //   stmt 5: slow_in_end := %IB0;
    //   stmt 6: slow_saw_fast_q_end := %QB1;
    //   stmt 7: slow_t2 := NOW;
    b.mark().op(push(0x77)).op(store(BYTE, OUTPUTS_START));
    b.mark()
        .op(load(BYTE, INPUTS_START))
        .op(store(BYTE, slow_in_start));
    b.mark()
        .op(load(BYTE, OUTPUTS_START + 1))
        .op(store(BYTE, slow_saw_fast_q_start));
    b.mark().op(Op::Now).op(store(LINT, slow_t1));
    b.mark()
        .op(load(BYTE, INPUTS_START))
        .op(store(BYTE, slow_in_end));
    b.mark()
        .op(load(BYTE, OUTPUTS_START + 1))
        .op(store(BYTE, slow_saw_fast_q_end));
    b.mark().op(Op::Now).op(store(LINT, slow_t2)).op(Op::Ret);
    let slow = b.function("Slow", 0);

    // Slice = 4 steps -> slow takes several scans.
    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        4,
        vec![
            task_info("fast", 1, &[fast], &[(1, 0xFF)]),
            task_info("slow", 20, &[slow], &[(0, 0xFF)]),
        ],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();
    io.inputs[0] = 0x11;

    // Scan 1 (now_ns = 0): fast runs first -> sets %QB1 = 1!
    // Then slow starts: snapshots %IB0 = 0x11, %QB1 = 1, now_ns = 0.
    // Slow executes stmt 1 (%QB0 := 0x77) and pauses -> %QB0 must still be 0 in io.outputs!
    machine.scan(1_000_000, &mut io).unwrap();
    assert_eq!(io.outputs[0], 0);
    assert_eq!(io.outputs[1], 1);
    assert!(machine.is_open());

    // Change input and advance time on subsequent scans until slow finishes.
    let mut scans = 1;
    while machine.is_open() {
        scans += 1;
        io.inputs[0] = 0x99;
        machine.scan(1_000_000, &mut io).unwrap();
        if machine.is_open() {
            assert_eq!(io.outputs[0], 0, "slow output leaked early on scan {scans}");
        }
    }
    assert!(scans >= 3);
    // Slow finished: %QB0 is now committed, %QB1 reflects all fast scans.
    assert_eq!(io.outputs[0], 0x77);
    assert_eq!(io.outputs[1], scans as u8);
    // Inputs, other task's output, and NOW were all frozen at scan 1!
    assert_eq!(machine.data()[slow_in_start as usize], 0x11);
    assert_eq!(machine.data()[slow_in_end as usize], 0x11);
    assert_eq!(machine.data()[slow_saw_fast_q_start as usize], 1);
    assert_eq!(machine.data()[slow_saw_fast_q_end as usize], 1);
    assert_eq!(lint(&machine, slow_t1), 0);
    assert_eq!(lint(&machine, slow_t2), 0);
    // Meanwhile fast task saw advancing time.
    assert_eq!(lint(&machine, fast_t), (scans as i64 - 1) * 1_000_000);
}

/// Crafted `.plcb` with NO marks in a slow task's loop cleanly faults with F0004 (never hangs),
/// drops runs, and does not commit outputs.
#[test]
fn missing_marks_in_slow_task_fault_with_f0004() {
    let mut b = Builder::new();
    // Write 0xFF to %QB0, then loop forever WITHOUT any marks!
    b.op(push(0xFF)).op(store(BYTE, OUTPUTS_START));
    let loop_top = b.here();
    b.op(Op::Jump { to: loop_top });
    let slow = b.function("Slow", 0);

    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        50, // Phase 2 cap
        5,  // Phase 1 slice
        vec![task_info("slow", 2, &[slow], &[(0, 0xFF)])],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();
    let fault = machine.scan(1_000_000, &mut io).unwrap_err();
    assert_eq!(fault.error, VmError::TooManySteps);
    assert_eq!(fault.task, 0);
    assert!(!machine.is_open());
    // Output must NOT be committed on slow task fault!
    assert_eq!(io.outputs[0], 0);
}

/// Crafted `.plcb` with marks placed in the middle of an expression and inside a nested function
/// call with values on the stack and references active: still 100% safe and computes the exact
/// result!
#[test]
fn wrong_marks_mid_expression_and_nested_call_are_safe() {
    let mut b = Builder::new();
    let result = b.var(&0i32.to_le_bytes());

    // Helper function: takes 1 VAR_IN_OUT (4 bytes), adds 100 to it, returns.
    // Mark EVERY instruction!
    let slot = b.reference(4);
    b.mark().op(Op::RefGet { slot });
    b.mark().op(Op::LoadAt { ty: DINT });
    b.mark().op(push(100));
    b.mark().op(Op::Add { ty: IntType::I32 });
    b.mark().op(Op::RefGet { slot });
    b.mark().op(Op::StoreAt { ty: DINT });
    b.mark().op(Op::Ret);
    let helper = b.function_with("Helper", 0, WINDOW, 1);

    // Slow PROGRAM: pushes 10, pushes 20 (mid-expression!), calls Helper(result),
    // adds 10 + 20, adds result, stores into result. Mark EVERY instruction!
    b.mark().op(push(10));
    b.mark().op(push(20));
    b.mark().op(Op::Addr { at: result });
    b.mark().op(Op::RefArg { slot: 0 });
    b.mark().op(call(helper));
    b.mark().op(Op::Add { ty: IntType::I32 });
    b.mark().op(load(DINT, result));
    b.mark().op(Op::Add { ty: IntType::I32 });
    b.mark().op(store(DINT, result));
    b.mark().op(Op::Ret);
    let slow = b.function("Slow", 0);

    // Slice = 1 -> pauses between EVERY single instruction, even with stack_depth = 2 and inside Helper!
    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        1,
        vec![task_info("slow", 50, &[slow], &[])],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();
    let mut covered = vec![false; machine.program().code.len()];

    while {
        machine
            .scan_with_coverage(1_000_000, &mut io, &mut covered)
            .unwrap();
        machine.is_open()
    } {}
    assert_eq!(dint(&machine, result), 130);
    assert!(covered.iter().all(|&hit| hit));
}

/// Zero heap allocation in multi-task `scan`, `scan_with_coverage`, `scan_with_marks`, and
/// `drop_runs`.
#[test]
fn multi_task_scan_does_not_allocate() {
    let mut b = Builder::new();
    let a = b.var(&0i32.to_le_bytes());
    let c = b.var(&0i32.to_le_bytes());

    add_stmt(&mut b, a, 1);
    b.op(Op::Ret);
    let p_fast = b.function("Fast", 0);

    for _ in 0..5 {
        add_stmt(&mut b, c, 1);
    }
    b.op(Op::Ret);
    let p_slow = b.function("Slow", 0);

    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        8,
        vec![
            task_info("fast", 1, &[p_fast], &[(0, 0x0F)]),
            task_info("slow", 4, &[p_slow], &[(0, 0xF0)]),
        ],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();
    let mut covered = vec![false; machine.program().code.len()];
    let mut marks = [0u64; 2];

    for _ in 0..6 {
        let w1 = measure(|| machine.scan(1_000_000, &mut io).unwrap());
        assert_eq!(w1.count_total, 0);
        let w2 = measure(|| {
            machine
                .scan_with_coverage(1_000_000, &mut io, &mut covered)
                .unwrap()
        });
        assert_eq!(w2.count_total, 0);
        let w3 = measure(|| {
            machine
                .scan_with_marks(1_000_000, &mut io, &mut marks)
                .unwrap()
        });
        assert_eq!(w3.count_total, 0);
    }
    let w4 = measure(|| machine.drop_runs());
    assert_eq!(w4.count_total, 0);
    assert_eq!(machine.tasks()[0].ends, 18);
    assert_ne!(machine.tasks()[1], TaskState::default());
}

/// Finding #1 regression: a crafted `.plcb` v5 file cannot use an uninitialized hidden reference
/// (`len > program.frames`, starting at address 0) to reach another task's frame memory.
#[test]
fn uninitialized_large_hidden_ref_cannot_reach_other_task_frame() {
    let mut b = Builder::new();
    let slot = b.reference(384);
    b.op(push(0x1337))
        .op(Op::RefGet { slot })
        .op(Op::Offset { offset: 320 })
        .op(Op::StoreAt { ty: DINT })
        .op(Op::Ret);
    let p0 = b.function_with("Prog0", 0, 64, 0);

    b.op(Op::Ret);
    let p1 = b.function_with("Prog1", 0, 64, 0);

    let mut program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        1_000,
        vec![
            task_info("fast", 1, &[p0], &[]),
            task_info("slow", 2, &[p1], &[]),
        ],
    );
    // Ensure frames=256, memory_len=384, task0=[256..320), task1=[320..384), refs[0]=384.
    program.frames = 256;
    program.memory_len = 384;
    program.tasks[0].frames = 64;
    program.tasks[1].frames = 64;

    let err = verify(&program).expect_err("uninitialized hidden ref > frames must be refused");
    assert_eq!(err.reason, plc_vm::verify::Reason::OutsideMemory);

    // Same pattern where REF_SET happens on only one branch of an IF must also be refused.
    let mut b2 = Builder::new();
    let slot = b2.reference(256);
    let skip = b2.label();
    b2.op(Op::PushB { value: false })
        .op(Op::JumpF { to: skip })
        .op(Op::AddrFrame { offset: 0 })
        .op(Op::RefSet { slot })
        .place(skip)
        .op(Op::RefGet { slot })
        .op(Op::LoadAt { ty: DINT })
        .op(Op::Drop)
        .op(Op::Ret);
    let f = b2.function_with("CondRef", 0, 256, 0);
    let p2 = b2.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        1_000,
        vec![task_info("fast", 1, &[f], &[])],
    );
    let err =
        verify(&p2).expect_err("conditionally initialized hidden ref > frames must be refused");
    assert_eq!(err.reason, plc_vm::verify::Reason::OutsideMemory);

    // When REF_SET definitely precedes REF_GET with a valid frame address, it is accepted.
    let mut b3 = Builder::new();
    let slot = b3.reference(256);
    b3.op(Op::AddrFrame { offset: 0 })
        .op(Op::RefSet { slot })
        .op(Op::RefGet { slot })
        .op(Op::LoadAt { ty: DINT })
        .op(Op::Drop)
        .op(Op::Ret);
    let f3 = b3.function_with("InitRef", 0, 256, 0);
    let p3 = b3.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        1_000,
        vec![task_info("fast", 1, &[f3], &[])],
    );
    verify(&p3).expect("definitely initialized hidden ref > frames must pass");
}

/// Finding #2 regression: a faulted fast task (single-task or multi-task) does not commit
/// partial outputs to `io.outputs`, and single-task scans mask outputs by `program.written`.
#[test]
fn faulted_fast_task_does_not_commit_partial_outputs() {
    // 1. Multi-task fast task writes %QB0 then divides by zero -> io.outputs[0] stays untouched.
    let mut b = Builder::new();
    b.mark()
        .op(push(0xAA))
        .op(store(BYTE, OUTPUTS_START))
        .op(push(1))
        .op(push(0))
        .op(Op::Div { ty: IntType::I32 })
        .op(Op::Drop)
        .op(Op::Ret);
    let fast = b.function("Fast", 0);
    b.op(Op::Ret);
    let slow = b.function("Slow", 0);

    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        1_000,
        vec![
            task_info("fast", 1, &[fast], &[(0, 0xFF)]),
            task_info("slow", 2, &[slow], &[]),
        ],
    );
    let mut machine = start(program);
    let mut io = IoBytes::default();
    io.outputs[0] = 0x12;
    let fault = machine.scan(1_000_000, &mut io).unwrap_err();
    assert_eq!(fault.error, VmError::DivisionByZero);
    assert_eq!(
        io.outputs[0], 0x12,
        "faulted fast task must not overwrite outputs"
    );

    // 2. Single-task crafted program with written = 0 cannot mutate io.outputs even on normal end.
    let mut b2 = Builder::new();
    b2.op(push(0xFF)).op(store(BYTE, OUTPUTS_START)).op(Op::Ret);
    let mut single = b2.build();
    single.written = [0; 80];
    single.tasks[0].written = [0; 80];
    let mut machine2 = start(single);
    let mut io2 = IoBytes::default();
    machine2.scan(1_000_000, &mut io2).unwrap();
    assert_eq!(io2.outputs[0], 0, "unwritten bits must stay 0");
}

/// Finding #6 regression: verifying a crafted program with many instructions and many large
/// hidden references (`len > program.frames`) stays strictly bounded in memory.
#[test]
fn many_large_hidden_refs_and_ops_verify_in_bounded_memory() {
    // 1. 200_000 ops + 50_000 unused large hidden refs (would have allocated ~10 GB before fix).
    let mut b = Builder::new();
    for _ in 0..50_000 {
        b.reference(256);
    }
    for _ in 0..100_000 {
        b.op(Op::PushB { value: false }).op(Op::Drop);
    }
    b.op(Op::Ret);
    let f = b.function_with("ManyRefs", 0, 256, 0);
    let mut p = b.build_tasks(
        DEFAULT_SCAN_US,
        1_000_000,
        100_000,
        vec![task_info("fast", 1, &[f], &[])],
    );
    p.tasks[0].refs = 50_000;
    let mem = measure(|| verify(&p).unwrap());
    assert!(
        mem.bytes_max < 16 * 1024 * 1024,
        "verify allocated {} bytes",
        mem.bytes_max
    );

    // 2. Dense RefSet + RefGet + branches across 2_000 large hidden refs stays bounded too.
    let mut b2 = Builder::new();
    for _ in 0..2_000 {
        let slot = b2.reference(256);
        let skip = b2.label();
        b2.op(Op::AddrFrame { offset: 0 })
            .op(Op::RefSet { slot })
            .op(Op::PushB { value: false })
            .op(Op::JumpF { to: skip })
            .place(skip)
            .op(Op::RefGet { slot })
            .op(Op::LoadAt { ty: DINT })
            .op(Op::Drop);
    }
    b2.op(Op::Ret);
    let f2 = b2.function_with("DenseRefs", 0, 256, 0);
    let mut p2 = b2.build_tasks(
        DEFAULT_SCAN_US,
        1_000_000,
        100_000,
        vec![task_info("fast", 1, &[f2], &[])],
    );
    p2.tasks[0].refs = 2_000;
    let mem2 = measure(|| {
        let _ = verify(&p2);
    });
    assert!(
        mem2.bytes_max < 16 * 1024 * 1024,
        "dense verify allocated {} bytes",
        mem2.bytes_max
    );
}

#[test]
fn reset_task_stats_drop_runs_and_take_over() {
    let mut b = Builder::new();
    let fast_n = b.var(&0i32.to_le_bytes());
    let slow_n = b.var(&0i32.to_le_bytes());
    b.mark()
        .op(load(DINT, fast_n))
        .op(push(1))
        .op(Op::Add { ty: IntType::I32 })
        .op(store(DINT, fast_n))
        .op(Op::Ret);
    let fast = b.function("Fast", 0);

    // Slow takes multiple slices.
    for _ in 0..4 {
        b.mark()
            .op(load(DINT, slow_n))
            .op(push(1))
            .op(Op::Add { ty: IntType::I32 })
            .op(store(DINT, slow_n));
    }
    b.op(Op::Ret);
    let slow = b.function("Slow", 0);

    let program = b.build_tasks(
        DEFAULT_SCAN_US,
        10_000,
        5,
        vec![
            task_info("fast", 1, &[fast], &[]),
            task_info("slow", 4, &[slow], &[]),
        ],
    );
    let mut machine = start(program.clone());
    let mut io = IoBytes::default();
    machine.scan(1_000_000, &mut io).unwrap();
    assert!(machine.is_open());
    assert!(machine.slice_is_used_up());
    assert_eq!(machine.tasks_run(), 0b11);
    assert_eq!(machine.tasks()[0].starts, 1);
    assert_eq!(machine.tasks()[1].open_scans, 1);

    // drop_runs clears open runs, tick, slice_used_up, tasks_run, while keeping historical stats.
    let alloc = measure(|| machine.drop_runs());
    assert_eq!(alloc.count_total, 0);
    assert!(!machine.is_open());
    assert!(!machine.slice_is_used_up());
    assert_eq!(machine.tasks_run(), 0);
    assert_eq!(machine.tasks()[0].starts, 1);
    assert_eq!(machine.tasks()[1].open_scans, 0);

    // reset_task_stats zeroes all task stats with zero allocations.
    let alloc = measure(|| machine.reset_task_stats());
    assert_eq!(alloc.count_total, 0);
    assert_eq!(machine.tasks()[0], plc_vm::TaskState::default());
    assert_eq!(machine.tasks()[1], plc_vm::TaskState::default());
    assert!(!machine.slice_is_used_up());
    assert_eq!(machine.tasks_run(), 0);

    // Run until slow ends (tick advances), hold(true), then take_over into a fresh machine:
    // new machine gets fresh default stats, carries tick, and starts with holding = false.
    machine.scan(1_000_000, &mut io).unwrap();
    machine.hold(true);
    while machine.is_open() {
        machine.scan(1_000_000, &mut io).unwrap();
    }
    let mut next = start(program);
    let alloc = measure(|| next.take_over(&machine, &mut plc_vm::CopyPlan::default()));
    assert_eq!(alloc.count_total, 0);
    assert_eq!(next.tasks()[0], plc_vm::TaskState::default());
    assert_eq!(next.tasks()[1], plc_vm::TaskState::default());
    // Next scan should NOT start slow immediately (tick is not a multiple of 4 yet unless we hit 4),
    // and once tick reaches 4, holding is false so slow starts cleanly.
    for _ in 0..4 {
        next.scan(1_000_000, &mut io).unwrap();
    }
    assert!(
        next.tasks()[1].starts >= 1,
        "holding must be cleared on take_over"
    );
}
