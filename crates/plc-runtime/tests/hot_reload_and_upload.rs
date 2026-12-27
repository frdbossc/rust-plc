//! End-to-end verification of bumpless Online Change (Hot-Reload) and
//! TIA-style "Upload from PLC" while the RT scan loop is running live.

use core::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use plc_rt::{spsc_channel, triple_buffer, CyclicEngine, EngineConfig, RtConfig, TraceCapture};
use plc_runtime::app::{MachineState, OperatorCmd, PackagingCellProgram, TelemetryFrame};
use plc_runtime::json::parse_json;
use plc_runtime::program_spec::{CompiledProgram, DEFAULT_PROGRAM_TOML};
use plc_runtime::project_store::save_project_file;
use plc_runtime::retentive::RetainData;
use plc_runtime::supervisory::{CellForceTable, SupervisoryPlane};
use plc_sim::{SimControls, SimulatedFieldbus};

#[test]
fn bumpless_hot_reload_and_upload_from_running_plc() {
    let initial_program = CompiledProgram::default();
    let (prog_tx, prog_rx) = triple_buffer(initial_program);
    let (cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
    let (tel_tx, tel_rx) = triple_buffer(TelemetryFrame::default());
    let (force_tx, _force_rx) = triple_buffer(CellForceTable::new());
    let (_trace_tx, trace_rx) = triple_buffer(TraceCapture::default());
    let trace_rearm = Arc::new(AtomicBool::new(false));

    let sim_controls = SimControls::new();
    let mut fieldbus = SimulatedFieldbus::new(0.001, sim_controls.clone());
    let retain = RetainData {
        total_parts_produced: 42,
        total_runtime_cycles: 1000,
        heater_setpoint_c: 85.0,
        last_saved_unix_s: 0,
    };
    let mut program =
        PackagingCellProgram::with_hot_reload(cmd_rx, retain, initial_program, Some(prog_rx));

    let plane = Arc::new(SupervisoryPlane::with_hot_reload(
        1000,
        tel_rx,
        cmd_tx,
        force_tx,
        trace_rx,
        trace_rearm,
        Some(sim_controls),
        initial_program,
        DEFAULT_PROGRAM_TOML.to_string(),
        Some(prog_tx),
    ));

    let stop = Arc::new(AtomicBool::new(false));
    let rt_stop = Arc::clone(&stop);

    let rt_handle = thread::spawn(move || {
        let cfg = EngineConfig {
            period: Duration::from_millis(1),
            watchdog_timeout: Duration::from_millis(200),
            max_cycles: None,
            telemetry_divider: 5,
            rt: RtConfig {
                cpu_core: None,
                fifo_priority: None,
                lock_memory: false,
                prefault_stack_bytes: 0,
            },
            ..EngineConfig::default()
        };
        CyclicEngine::new(cfg).run_with_commissioning(
            &mut fieldbus,
            &mut program,
            rt_stop,
            tel_tx,
            None,
            |cycle, io, prog, jit, forces| prog.build_telemetry(cycle, io, jit, forces),
            |cycle, io, prog, jit_ns, exec_ns| {
                prog.extract_trace_sample(cycle, io, jit_ns, exec_ns)
            },
        );
        program.active_program()
    });

    // Start the machine into live running mode.
    plane.execute_command("start", None).expect("send start");
    thread::sleep(Duration::from_millis(40));
    let before = plane.latest_telemetry();
    assert_eq!(before.program_rev, 1);
    assert!(before.total_parts >= 42);

    // Hot-reload a new program.toml live while the PLC is running!
    let updated_toml = r#"# Updated via Online Change
[program]
name = "Packaging_Cell"
version = "1.1.0"

[motion.conveyor]
pitch_counts = 55000
max_velocity = 200000.0
max_accel = 850000.0
max_jerk = 18000000.0

[motion.press]
stroke_counts = 15000
dwell_ms = 120
max_velocity = 160000.0
max_accel = 950000.0
max_jerk = 20000000.0

[heater_pid]
kp = 6.0
ki = 0.55
kd = 0.0
default_setpoint_c = 90.0
"#;
    let hr_resp = plane
        .hot_reload_program(Some(updated_toml))
        .expect("hot reload must succeed");
    let hr_json = parse_json(&hr_resp).expect("valid json");
    assert_eq!(hr_json.get("revision").and_then(|v| v.as_u64()), Some(2));

    // Wait briefly for the 1 kHz RT thread to activate rev #2 bumplessly.
    let mut activated = false;
    for _ in 0..40 {
        let t = plane.latest_telemetry();
        if t.program_rev == 2 {
            activated = true;
            assert_ne!(t.machine_state, MachineState::Fault);
            assert!(t.total_parts >= 42, "retentive parts must be preserved");
            break;
        }
        thread::sleep(Duration::from_millis(5));
    }
    assert!(activated, "RT scan thread must activate rev #2 bumplessly");

    // Invalid hot-reload must be rejected without disturbing active rev #2.
    assert!(plane
        .hot_reload_program(Some("[motion.press]\ndwell_ms = 0\n"))
        .is_err());
    assert_eq!(plane.latest_telemetry().program_rev, 2);

    // Upload from PLC must return the active running program.toml + metadata + retain snapshot.
    let upload_raw = plane.upload_bundle_json();
    let upload = parse_json(&upload_raw).expect("valid upload bundle json");
    assert_eq!(upload.get("program_rev").and_then(|v| v.as_u64()), Some(2));
    let uploaded_prog = upload
        .get("files")
        .and_then(|f| f.get("program.toml"))
        .and_then(|s| s.as_str())
        .unwrap_or("");
    assert!(
        uploaded_prog.contains("pitch_counts = 55000"),
        "uploaded program.toml must match live running controller"
    );
    assert!(
        upload
            .get("retain")
            .and_then(|r| r.get("total_parts"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
            >= 42
    );

    stop.store(true, Ordering::Release);
    let final_prog = rt_handle.join().expect("rt thread joined cleanly");
    assert_eq!(final_prog.revision, 2);
    assert_eq!(final_prog.conveyor_pitch_counts, 55_000);
    assert_eq!(final_prog.press_stroke_counts, 15_000);
    assert_eq!(final_prog.press_dwell_ms, 120);

    // Restore clean default project/program.toml on disk.
    let _ = save_project_file("program.toml", DEFAULT_PROGRAM_TOML);
}
