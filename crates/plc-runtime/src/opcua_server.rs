//! Pure-Rust OPC UA Server (`opc.tcp://`) running strictly on non-RT threads.
//!
//! Reads live snapshots from `SupervisoryPlane` (wait-free `TripleBuffer`) at
//! 20 Hz (50 ms) and publishes symbolic PLC tags (`PLC.*`, `Safety.*`, `IO.*`,
//! `Axis0.*`, `Axis1.*`, `Heater.*`, `Retain.*`, `RT.*`) to connected OPC UA
//! HMIs and SCADA clients (Ignition, WinCC Unified, Weintek cMT, UAExpert)
//! without adding any jitter to the 1 ms RT scan loop.

use core::sync::atomic::{AtomicBool, Ordering};
use std::num::NonZeroU16;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use opcua_kit::server::Server;

use crate::supervisory::SupervisoryPlane;

pub const OPCUA_NAMESPACE_URI: &str = "urn:rust-plc:packaging-cell";

pub struct OpcUaHandle {
    pub endpoint_url: String,
    server_thread: JoinHandle<()>,
    publisher_thread: JoinHandle<()>,
}

impl OpcUaHandle {
    pub fn join(self) {
        let _ = self.publisher_thread.join();
        let _ = self.server_thread.join();
    }
}

/// Spawns the non-RT OPC UA TCP server and 20 Hz tag publisher thread.
pub fn spawn_opcua_server(
    port: u16,
    plane: Arc<SupervisoryPlane>,
    stop_flag: Arc<AtomicBool>,
) -> Result<OpcUaHandle, String> {
    let nz_port = NonZeroU16::new(port).ok_or_else(|| "OPC UA port must be > 0".to_string())?;
    let (host, runner) = Server::loopback(nz_port, OPCUA_NAMESPACE_URI)
        .map_err(|e| format!("failed to start OPC UA server on port {port}: {e}"))?;

    // Register symbolic PLC address space variables
    let v_cycle = host
        .add_variable("PLC.Cycle", 0u64)
        .map_err(|e| e.to_string())?;
    let v_state = host
        .add_variable("PLC.MachineState", String::from("IDLE"))
        .map_err(|e| e.to_string())?;
    let v_fault = host
        .add_variable("PLC.FaultCode", 0u16)
        .map_err(|e| e.to_string())?;
    let v_prog_rev = host
        .add_variable("PLC.ProgramRev", 1u32)
        .map_err(|e| e.to_string())?;
    let v_prog_crc = host
        .add_variable("PLC.ProgramCrc", 0u32)
        .map_err(|e| e.to_string())?;
    let v_estop = host
        .add_variable("Safety.EStopHealthy", true)
        .map_err(|e| e.to_string())?;
    let v_pwr24 = host
        .add_variable("Safety.PowerGood24V", true)
        .map_err(|e| e.to_string())?;
    let v_forces = host
        .add_variable("PLC.ActiveForces", 0u32)
        .map_err(|e| e.to_string())?;
    let v_di0 = host
        .add_variable("IO.DI0", 0u8)
        .map_err(|e| e.to_string())?;
    let v_dq0 = host
        .add_variable("IO.DQ0", 0u8)
        .map_err(|e| e.to_string())?;

    let v_ax0_pos = host
        .add_variable("Axis0.Position", 0i32)
        .map_err(|e| e.to_string())?;
    let v_ax0_tgt = host
        .add_variable("Axis0.Target", 0i32)
        .map_err(|e| e.to_string())?;
    let v_ax0_vel = host
        .add_variable("Axis0.Velocity", 0i32)
        .map_err(|e| e.to_string())?;
    let v_ax0_err = host
        .add_variable("Axis0.FollowingError", 0i32)
        .map_err(|e| e.to_string())?;

    let v_ax1_pos = host
        .add_variable("Axis1.Position", 0i32)
        .map_err(|e| e.to_string())?;
    let v_ax1_tgt = host
        .add_variable("Axis1.Target", 0i32)
        .map_err(|e| e.to_string())?;
    let v_ax1_vel = host
        .add_variable("Axis1.Velocity", 0i32)
        .map_err(|e| e.to_string())?;

    let v_h_pv = host
        .add_variable("Heater.TempPV_C", 22.0f64)
        .map_err(|e| e.to_string())?;
    let v_h_sp = host
        .add_variable("Heater.Setpoint_C", 85.0f64)
        .map_err(|e| e.to_string())?;
    let v_h_cv = host
        .add_variable("Heater.PowerCV_Pct", 0.0f64)
        .map_err(|e| e.to_string())?;

    let v_parts = host
        .add_variable("Retain.TotalParts", 0u64)
        .map_err(|e| e.to_string())?;
    let v_rt_cyc = host
        .add_variable("Retain.TotalRuntimeCycles", 0u64)
        .map_err(|e| e.to_string())?;

    let v_exec_us = host
        .add_variable("RT.AvgExecUs", 0.0f64)
        .map_err(|e| e.to_string())?;
    let v_p99_us = host
        .add_variable("RT.P99JitterUs", 0u64)
        .map_err(|e| e.to_string())?;
    let v_overruns = host
        .add_variable("RT.Overruns", 0u64)
        .map_err(|e| e.to_string())?;

    let pub_stop = Arc::clone(&stop_flag);
    let publisher_thread = thread::Builder::new()
        .name("plc-opcua-pub".into())
        .spawn(move || {
            while !pub_stop.load(Ordering::Acquire) {
                let t = plane.latest_telemetry();
                let _ = v_cycle.set(t.cycle);
                let _ = v_state.set(t.machine_state.as_str().to_string());
                let _ = v_fault.set(t.fault_code);
                let _ = v_prog_rev.set(t.program_rev);
                let _ = v_prog_crc.set(t.program_crc);
                let _ = v_estop.set(t.estop_ok);
                let _ = v_pwr24.set(t.power_good);
                let _ = v_forces.set(t.active_forces as u32);
                let _ = v_di0.set(t.di0);
                let _ = v_dq0.set(t.dq0);
                let _ = v_ax0_pos.set(t.ax0_pos);
                let _ = v_ax0_tgt.set(t.ax0_target);
                let _ = v_ax0_vel.set(t.ax0_vel);
                let _ = v_ax0_err.set(t.ax0_following_err);
                let _ = v_ax1_pos.set(t.ax1_pos);
                let _ = v_ax1_tgt.set(t.ax1_target);
                let _ = v_ax1_vel.set(t.ax1_vel);
                let _ = v_h_pv.set(t.heater_pv_c);
                let _ = v_h_sp.set(t.heater_sp_c);
                let _ = v_h_cv.set(t.heater_cv_pct);
                let _ = v_parts.set(t.total_parts);
                let _ = v_rt_cyc.set(t.total_runtime_cycles);
                let _ = v_exec_us.set(t.jitter.avg_exec_ns as f64 / 1000.0);
                let _ = v_p99_us.set(t.jitter.p99_abs_jitter_us);
                let _ = v_overruns.set(t.jitter.overruns);

                thread::sleep(Duration::from_millis(50));
            }
        })
        .map_err(|e| format!("failed to spawn OPC UA publisher thread: {e}"))?;

    let srv_stop = Arc::clone(&stop_flag);
    let server_thread = thread::Builder::new()
        .name("plc-opcua-srv".into())
        .spawn(move || {
            let _ = runner.run_until(|| srv_stop.load(Ordering::Acquire));
        })
        .map_err(|e| format!("failed to spawn OPC UA server thread: {e}"))?;

    Ok(OpcUaHandle {
        endpoint_url: format!("opc.tcp://127.0.0.1:{port}"),
        server_thread,
        publisher_thread,
    })
}
