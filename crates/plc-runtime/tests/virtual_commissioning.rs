//! Fast-time Digital-Twin Virtual Commissioning & Safety Invariant CI Suite.
//!
//! Verifies:
//! 1. Jerk-limited PLCopen S-curve CSP motion (`following_error < 1500` counts on every scan)
//! 2. Mechanical collision interlocks (`Press` vs `Conveyor`)
//! 3. Zero-cycle E-stop energy cutoff & restart lockout
//! 4. CiA 402 drive fault recovery (`0x2310` & `0x8611`)
//! 5. Commissioning IO Force Table & 1 kHz Black-Box Fault Oscilloscope capture

use core::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use plc_core::{control_word, ForceTable};
use plc_rt::{
    spsc_channel, triple_buffer, CommissioningChannels, CyclicEngine, EngineConfig, OverrunPolicy,
    RtConfig, TraceCapture,
};
use plc_runtime::app::{MachineState, OperatorCmd, PackagingCellProgram, TelemetryFrame};
use plc_runtime::retentive::RetainData;
use plc_sim::{SimControls, SimulatedFieldbus};
use plc_testing::DigitalTwinHarness;

#[test]
fn scurve_production_cycle_tracks_csp_tightly_and_respects_interlocks() {
    let (mut cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
    let controls = SimControls::new();
    let bus = SimulatedFieldbus::new(0.001, controls);
    let prog = PackagingCellProgram::new(cmd_rx, RetainData::default());
    let mut twin = DigitalTwinHarness::new(bus, prog, 1_000);

    // Checked on EVERY 1 ms scan cycle across 8,000 cycles:
    twin.add_invariant("scurve_csp_tracking_and_press_interlock", |_ctx, io, _p| {
        let press_down = io.axes_out[1].target_position > 100;
        let conveyor_moving_fast = io.axes_in[0].actual_velocity.abs() > 2_500;
        if press_down && conveyor_moving_fast {
            return Err(format!(
                "Press commanded to {} while conveyor velocity = {}",
                io.axes_out[1].target_position, io.axes_in[0].actual_velocity
            ));
        }

        // Verify neither drive ever faults with 0x8611 Following Error and CSP tracking stays tight
        for ax in 0..2 {
            if io.axes_in[ax].error_code != 0 {
                return Err(format!(
                    "Axis {ax} tripped fault 0x{:04X}",
                    io.axes_in[ax].error_code
                ));
            }
            if (io.axes_in[ax].status_word & 0x006F) == 0x0027 {
                let ferr = (io.axes_out[ax].target_position - io.axes_in[ax].actual_position).abs();
                if ferr > 1_500 {
                    return Err(format!(
                        "Axis {ax} CSP following error {ferr} exceeded tight 1500-count S-curve budget"
                    ));
                }
            }
        }
        Ok(())
    });

    cmd_tx.try_push(OperatorCmd::Start).unwrap();
    twin.run_for_ms(10_000)
        .expect("virtual commissioning clean");

    let tel = twin
        .program
        .build_telemetry(twin.cycle(), &twin.image, &Default::default(), 0);
    assert_eq!(tel.machine_state, MachineState::AutoRunning);
    assert!(
        tel.total_parts >= 4,
        "expected >= 4 packaged parts in 10s with S-curve motion, got {}",
        tel.total_parts
    );
    assert!(
        tel.heater_pv_c > 55.0,
        "expected PID thermal zone to heat up from 22 C, got {:.1} C",
        tel.heater_pv_c
    );
}

#[test]
fn estop_cuts_all_energy_on_same_scan_cycle_and_blocks_restart() {
    let (mut cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
    let controls = SimControls::new();
    let bus = SimulatedFieldbus::new(0.001, controls.clone());
    let prog = PackagingCellProgram::new(cmd_rx, RetainData::default());
    let mut twin = DigitalTwinHarness::new(bus, prog, 1_000);

    twin.add_invariant("estop_zero_energy_cutoff", |_ctx, io, _p| {
        if !io.di.get(0, 0) {
            if io.aq[0] != 0 {
                return Err(format!(
                    "Heater analog output %QW0 = {} during E-stop",
                    io.aq[0]
                ));
            }
            if io.dq.get(0, 0) || io.dq.get(0, 2) {
                return Err("Run lamp or clamp solenoid active during E-stop".into());
            }
            if !io.dq.get(0, 1) {
                return Err("Fault beacon %QX0.1 must illuminate on E-stop".into());
            }
            for (ax, axis_cmd) in io.axes_out.iter().enumerate() {
                let cw = axis_cmd.control_word;
                if cw != control_word::QUICK_STOP && cw != control_word::DISABLE_VOLTAGE {
                    return Err(format!(
                        "Axis {ax} issued unsafe controlword 0x{cw:04X} during E-stop"
                    ));
                }
            }
        }
        Ok(())
    });

    cmd_tx.try_push(OperatorCmd::Start).unwrap();
    twin.run_for_ms(1_500).unwrap();

    controls.set_estop_healthy(false);
    twin.run_for_ms(250).unwrap();

    cmd_tx.try_push(OperatorCmd::Reset).unwrap();
    cmd_tx.try_push(OperatorCmd::Start).unwrap();
    twin.run_for_ms(50).unwrap();

    let fault_tel = twin
        .program
        .build_telemetry(twin.cycle(), &twin.image, &Default::default(), 0);
    assert_eq!(fault_tel.machine_state, MachineState::Fault);
    assert_eq!(fault_tel.fault_code, 0xE500);

    controls.set_estop_healthy(true);
    twin.step_cycles(2).unwrap();
    cmd_tx.try_push(OperatorCmd::Reset).unwrap();
    twin.step_cycles(5).unwrap();

    let idle_tel = twin
        .program
        .build_telemetry(twin.cycle(), &twin.image, &Default::default(), 0);
    assert_eq!(idle_tel.machine_state, MachineState::Idle);
    assert_eq!(idle_tel.fault_code, 0);
}

#[test]
fn cia402_drive_fault_halts_machine_and_recovers_on_single_reset() {
    let (mut cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
    let controls = SimControls::new();
    let bus = SimulatedFieldbus::new(0.001, controls.clone());
    let prog = PackagingCellProgram::new(cmd_rx, RetainData::default());
    let mut twin = DigitalTwinHarness::new(bus, prog, 1_000);

    cmd_tx.try_push(OperatorCmd::Start).unwrap();
    twin.run_for_ms(1_200).unwrap();

    controls.inject_drive0_fault(0x2310);
    twin.step_cycles(5).unwrap();

    let faulted = twin
        .program
        .build_telemetry(twin.cycle(), &twin.image, &Default::default(), 0);
    assert_eq!(faulted.machine_state, MachineState::Fault);
    assert_eq!(faulted.fault_code, 0x2310);
    assert_eq!(faulted.heater_cv_pct, 0.0);

    cmd_tx.try_push(OperatorCmd::Reset).unwrap();
    twin.run_until(100, |io, prog| {
        prog.build_telemetry(0, io, &Default::default(), 0)
            .machine_state
            == MachineState::Idle
    })
    .expect("single reset must clear drive fault and return machine to IDLE");
}

#[test]
fn cyclic_engine_applies_io_forces_and_freezes_1khz_fault_trace() {
    let (mut cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
    let (tel_tx, mut tel_rx) = triple_buffer(TelemetryFrame::default());
    let (mut force_tx, force_rx) = triple_buffer(ForceTable::<8, 8, 8, 8>::new());
    let (trace_tx, mut trace_rx) = triple_buffer(TraceCapture::default());
    let rearm = Arc::new(AtomicBool::new(false));
    let stop_flag = Arc::new(AtomicBool::new(false));

    // Force spare output %QX0.3 HIGH and force E-stop %IX0.0 LOW to trigger fault capture!
    let mut ft = ForceTable::<8, 8, 8, 8>::new();
    ft.force_dq(0, 3, true);
    ft.force_di(0, 0, false);
    force_tx.publish(ft);
    let _ = cmd_tx.try_push(OperatorCmd::Start);

    let controls = SimControls::new();
    let mut bus = SimulatedFieldbus::new(0.0002, controls);
    let mut prog = PackagingCellProgram::new(cmd_rx, RetainData::default());

    let engine = CyclicEngine::new(EngineConfig {
        period: Duration::from_micros(200),
        watchdog_timeout: Duration::from_millis(50),
        hw_watchdog_device: None,
        max_cycles: Some(120),
        telemetry_divider: 10,
        rt: RtConfig {
            cpu_core: None,
            fifo_priority: None,
            lock_memory: false,
            prefault_stack_bytes: 0,
        },
        overrun_policy: OverrunPolicy::SkipMissedCycles,
        ..EngineConfig::default()
    });

    let report = engine.run_with_commissioning(
        &mut bus,
        &mut prog,
        stop_flag,
        tel_tx,
        Some(CommissioningChannels {
            force_reader: force_rx,
            trace_writer: trace_tx,
            trace_rearm_flag: rearm,
        }),
        |cyc, io, p, jit, forces| p.build_telemetry(cyc, io, jit, forces),
        |cyc, io, p, jit_ns, exec_ns| p.extract_trace_sample(cyc, io, jit_ns, exec_ns),
    );
    assert!(report.exit_error.is_none());

    let tel = tel_rx.read();
    assert_eq!(tel.active_forces, 2);

    let cap = trace_rx.read();
    assert!(
        cap.frozen,
        "expected 1 kHz scope to freeze after forced E-stop fault"
    );
    assert_eq!(cap.trigger_fault_code, 0xE500);
    assert!(
        (cap.samples[0].dq0 & (1 << 3)) != 0,
        "forced %QX0.3 must appear in trace"
    );
}
