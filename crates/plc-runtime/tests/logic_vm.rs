//! General-purpose Hybrid Logic VM verification across completely different
//! industrial machines written purely in IEC 61131-3 Structured Text (ST/SCL):
//!
//! 1. Conveyor Sorter with photoeye debounce (`TON`), `EL5101` encoder trigger,
//!    edge counter (`R_TRIG`), and safety E-Stop interlock.
//! 2. Thermal Skid with native anti-windup `PID` loop and same-scan E-Stop cutoff.
//! 3. Bumpless live hot-reload swapping ST logic while preserving live VM memory.

use plc_core::{PlcProgram, ProcessImage, ScanContext};
use plc_rt::triple_buffer;
use plc_runtime::st_compiler::compile_st;
use plc_runtime::vm_runner::VmPlcProgram;

fn make_ctx(cycle: u64, period_ns: u64) -> ScanContext {
    ScanContext {
        cycle,
        period_ns,
        monotonic_ns: cycle * period_ns,
        dt_secs: period_ns as f64 / 1_000_000_000.0,
        overrun: false,
    }
}

#[test]
fn conveyor_sorter_machine_runs_from_pure_st_with_ton_rtrig_and_encoder() {
    let sorter_st = r#"
        // Machine A: Conveyor Sorter (no Rust recompilation!)
        VAR
            PartDetected : BOOL;
            CountEdge    : BOOL;
            SortedParts  : INT;
        END_VAR

        IF NOT %IX0.0 THEN
            // Safety Relay E-Stop tripped -> de-energize conveyor & diverter
            %QX0.0 := FALSE;
            %QX0.1 := FALSE;
        ELSE
            // Run conveyor motor
            %QX0.0 := TRUE;

            // Debounce photoeye (%IX0.1) for 5 ms using native Rust TON[0]
            PartDetected := TON(0, %IX0.1, 5);
            CountEdge := R_TRIG(0, PartDetected);
            IF CountEdge THEN
                SortedParts := SortedParts + 1;
            END_IF;

            // Fire pneumatic diverter (%QX0.1) when EL5101 encoder passes 10,000 cts
            IF PartDetected AND (%ENC0 >= 10000) THEN
                %QX0.1 := TRUE;
            ELSE
                %QX0.1 := FALSE;
            END_IF;
        END_IF;
    "#;

    let compiled = compile_st(sorter_st, 1).expect("sorter ST must compile cleanly");
    let parts_slot = compiled.symbols["SortedParts"].index as usize;
    let mut vm = VmPlcProgram::new(compiled.program, None);
    let mut io = ProcessImage::<8, 8, 8, 8, 2>::new();

    // E-Stop OK, photoeye sees part, encoder at 5000 cts (before diverter window)
    io.di.set(0, 0, true);
    io.di.set(0, 1, true);
    io.encoders_in[0].position = 5_000;

    for c in 0..4 {
        vm.step(&make_ctx(c, 1_000_000), &mut io);
        assert!(io.dq.get(0, 0), "conveyor must run");
        assert!(
            !io.dq.get(0, 1),
            "diverter must stay off before 5ms debounce"
        );
        assert_eq!(vm.state.ints[parts_slot], 0);
    }

    // Cycle 4 (5 ms elapsed): TON[0] fires -> R_TRIG increments SortedParts to 1
    vm.step(&make_ctx(4, 1_000_000), &mut io);
    assert_eq!(vm.state.ints[parts_slot], 1);
    assert!(!io.dq.get(0, 1), "encoder still at 5000 < 10000");

    // Encoder crosses 10,000 cts -> diverter fires!
    io.encoders_in[0].position = 10_500;
    vm.step(&make_ctx(5, 1_000_000), &mut io);
    assert!(io.dq.get(0, 1), "diverter must fire at encoder >= 10000");
    assert_eq!(vm.state.ints[parts_slot], 1, "R_TRIG must only count once");

    // E-Stop trips -> both outputs cut on the EXACT same scan cycle
    io.di.set(0, 0, false);
    vm.step(&make_ctx(6, 1_000_000), &mut io);
    assert!(!io.dq.get(0, 0));
    assert!(!io.dq.get(0, 1));
    assert_eq!(vm.last_error, None);
}

#[test]
fn thermal_skid_runs_native_pid_and_hot_reloads_bumplessly() {
    let skid_v1 = r#"
        // Machine B: Thermal Heating Skid using native anti-windup PID[0]
        VAR
            HeaterCV : REAL;
            Cycles   : INT;
        END_VAR

        Cycles := Cycles + 1;
        IF %IX0.0 THEN
            HeaterCV := PID(0, 100.0, %IW0, 2.0, 0.5, 0.0);
            %QW0 := HeaterCV * 10.0;
            %QX0.0 := TRUE;
        ELSE
            %QW0 := 0;
            %QX0.0 := FALSE;
        END_IF;
    "#;

    let v1 = compile_st(skid_v1, 1).expect("skid v1 must compile");
    let cycles_slot = v1.symbols["Cycles"].index as usize;
    let (mut tx, rx) = triple_buffer(v1.program);
    let mut vm = VmPlcProgram::new(v1.program, Some(rx));
    let mut io = ProcessImage::<8, 8, 8, 8, 2>::new();
    io.di.set(0, 0, true);
    io.ai[0] = 50; // PV = 50.0 vs SP = 100.0 -> strong positive PID output

    for c in 0..10 {
        vm.step(&make_ctx(c, 1_000_000), &mut io);
    }
    assert_eq!(vm.state.ints[cycles_slot], 10);
    assert!(
        io.aq[0] > 500,
        "native PID must drive analog output strongly"
    );
    assert!(io.dq.get(0, 0));

    // Bumplessly hot-reload v2 logic (adds output %QX0.3 = TRUE while preserving Cycles!)
    let skid_v2 = r#"
        VAR
            HeaterCV : REAL;
            Cycles   : INT;
        END_VAR

        Cycles := Cycles + 1;
        %QX0.3 := TRUE;
        IF %IX0.0 THEN
            HeaterCV := PID(0, 100.0, %IW0, 2.0, 0.5, 0.0);
            %QW0 := HeaterCV * 10.0;
            %QX0.0 := TRUE;
        ELSE
            %QW0 := 0;
            %QX0.0 := FALSE;
        END_IF;
    "#;
    let v2 = compile_st(skid_v2, 2).expect("skid v2 must compile");
    tx.publish(v2.program);

    vm.step(&make_ctx(10, 1_000_000), &mut io);
    assert_eq!(vm.active_program().revision, 2);
    assert_eq!(
        vm.state.ints[cycles_slot], 11,
        "bumpless hot-reload must preserve live VM memory"
    );
    assert!(io.dq.get(0, 3), "new v2 logic must execute on next scan");
    assert_eq!(vm.last_error, None);
}
