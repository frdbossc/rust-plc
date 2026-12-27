//! Structured fault diagnosis and real-time health analyzer for humans & AI agents.

use crate::app::{MachineState, TelemetryFrame};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Severity {
    Healthy,
    Warning,
    Fault,
}

impl Severity {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::Warning => "warning",
            Self::Fault => "fault",
        }
    }
}

#[derive(Clone, Debug)]
pub struct DiagnosticReport {
    pub severity: Severity,
    pub fault_code: u16,
    pub title: &'static str,
    pub summary: String,
    pub probable_causes: Vec<&'static str>,
    pub recommended_actions: Vec<&'static str>,
    pub safe_to_reset: bool,
    pub rt_health_notes: Vec<String>,
}

/// Analyzes a `TelemetryFrame` to produce actionable maintenance & RT diagnostics.
pub fn analyze_telemetry(frame: &TelemetryFrame, period_us: u64) -> DiagnosticReport {
    let mut rt_notes = Vec::new();
    let mut warn = false;

    if frame.active_forces > 0 {
        warn = true;
        rt_notes.push(format!(
            "COMMISSIONING WARNING: {} IO force override(s) active — clear all forces before unattended operation",
            frame.active_forces
        ));
    }
    if !frame.power_good {
        warn = true;
        rt_notes.push(
            "24 V UPS Power-Good (%IX0.7) LOW — emergency retentive state flush triggered"
                .to_string(),
        );
    }
    if frame.jitter.overruns > 0 {
        warn = true;
        rt_notes.push(format!(
            "Detected {} scan cycle overrun(s); verify isolcpus/nohz_full and BIOS SMI settings",
            frame.jitter.overruns
        ));
    }
    if frame.jitter.p99_abs_jitter_us > (period_us / 4).max(100) {
        warn = true;
        rt_notes.push(format!(
            "Elevated p99 wakeup jitter ({} us vs {} us period); check PREEMPT_RT kernel & SCHED_FIFO capabilities",
            frame.jitter.p99_abs_jitter_us, period_us
        ));
    }
    if rt_notes.is_empty() {
        rt_notes.push(format!(
            "Deterministic scan healthy (avg jitter {:.1} us, p99 <= {} us, 0 overruns, 0 forces)",
            frame.jitter.avg_abs_jitter_ns as f64 / 1000.0,
            frame.jitter.p99_abs_jitter_us
        ));
    }

    if !frame.estop_ok || frame.fault_code == 0xE500 {
        return DiagnosticReport {
            severity: Severity::Fault,
            fault_code: 0xE500,
            title: "Emergency Stop Circuit Tripped",
            summary: "Safety input %IX0.0 is LOW. All servo drives commanded to Quick Stop and heater SSR cut to 0%.".to_string(),
            probable_causes: vec![
                "Operator pressed a mushroom E-stop button on the cell",
                "Safety guard door interlock opened",
                "24 VDC safety relay loop open or wire break on %IX0.0",
            ],
            recommended_actions: vec![
                "Inspect machine cell and confirm all personnel are clear",
                "Release latched E-stop actuator and reset hardware safety relay",
                "Verify %IX0.0 returns HIGH, then issue PLC 'reset' command",
            ],
            safe_to_reset: frame.estop_ok,
            rt_health_notes: rt_notes,
        };
    }

    if frame.machine_state == MachineState::Fault || frame.fault_code != 0 {
        let (title, causes, actions) = decode_cia402_fault(frame.fault_code);
        return DiagnosticReport {
            severity: Severity::Fault,
            fault_code: frame.fault_code,
            title,
            summary: format!(
                "Machine halted in FAULT (code 0x{:04X}: {}). Actuators de-energized; 1 kHz fault trace captured.",
                frame.fault_code, title
            ),
            probable_causes: causes,
            recommended_actions: actions,
            safe_to_reset: frame.estop_ok,
            rt_health_notes: rt_notes,
        };
    }

    DiagnosticReport {
        severity: if warn {
            Severity::Warning
        } else {
            Severity::Healthy
        },
        fault_code: 0,
        title: if frame.active_forces > 0 {
            "Operational (IO FORCES ACTIVE)"
        } else if warn {
            "Operational (RT Timing Warning)"
        } else {
            "Operational"
        },
        summary: format!(
            "State={} | Parts={} | Heater={:.1}/{:.1} C | FollowErr={} cts",
            frame.machine_state.as_str(),
            frame.total_parts,
            frame.heater_pv_c,
            frame.heater_sp_c,
            frame.ax0_following_err
        ),
        probable_causes: Vec::new(),
        recommended_actions: Vec::new(),
        safe_to_reset: true,
        rt_health_notes: rt_notes,
    }
}

fn decode_cia402_fault(code: u16) -> (&'static str, Vec<&'static str>, Vec<&'static str>) {
    match code {
        0x2310 => (
            "CiA 402 Continuous Overcurrent (0x2310)",
            vec![
                "Mechanical jam on conveyor or sealing press",
                "Acceleration ramp too aggressive for payload inertia",
                "Motor phase short-circuit or damaged motor cable insulation",
            ],
            vec![
                "Inspect 1 kHz fault trace for velocity drop prior to trip",
                "Check conveyor pockets and press guide rails for obstruction",
                "Issue PLC 'reset' to send CiA 402 bit-7 fault reset edge",
            ],
        ),
        0x3210 => (
            "CiA 402 DC Bus Overvoltage (0x3210)",
            vec![
                "Regenerative braking energy exceeded DC link capacitance",
                "Missing or open external braking resistor",
            ],
            vec![
                "Verify braking resistor wiring and resistance value",
                "Reduce S-curve max_decel in MotionLimits, then reset drive fault",
            ],
        ),
        0x3220 => (
            "CiA 402 DC Bus Undervoltage (0x3220)",
            vec![
                "Main AC supply sag or contactor drop-out",
                "Upstream breaker tripped",
            ],
            vec![
                "Check mains supply to servo amplifier",
                "Restore drive bus voltage and issue PLC 'reset'",
            ],
        ),
        0x7300 => (
            "CiA 402 Motor Encoder Feedback Fault (0x7300)",
            vec![
                "Loose or damaged encoder connector on servo axis",
                "EMI noise coupled onto encoder feedback cable",
            ],
            vec![
                "Inspect encoder plug and shield grounding at both ends",
                "Re-home axis after clearing fault",
            ],
        ),
        0x8611 => (
            "CiA 402 Following Error Exceeded (0x8611)",
            vec![
                "Axis mechanically blocked or torque limit saturated",
                "Un-interpolated position jump or Distributed Clocks (DC SYNC0) phase slip",
            ],
            vec![
                "Inspect 1 kHz scope trace (Target vs Actual Position) around trigger cycle",
                "Verify S-curve velocity/acceleration limits and EtherCAT WKC health",
            ],
        ),
        _ => (
            "Unclassified Drive or Process Fault",
            vec!["Vendor-specific CiA 402 drive error or external trip"],
            vec![
                "Check drive error register 0x603F and 1 kHz fault trace",
                "Ensure E-stop is healthy, then issue 'reset'",
            ],
        ),
    }
}
