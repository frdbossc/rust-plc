//! # Packaging & Sealing Cell — Engineer-Readable Logic Specification
//!
//! This file is the **single source of truth** for machine parameters,
//! Sequential Function Chart (SFC) steps, and safety interlock descriptions.
//! Controls and maintenance engineers can review this sheet without needing
//! to read low-level RT thread or EtherCAT driver code; AI agents keep this
//! spec synchronized with the compiled PLC scan logic.

use plc_core::SfcStepDef;

// ============================================================================
// 1. PROCESS & MOTION SETPOINTS
// ============================================================================

/// Conveyor index distance per packaged part (encoder counts).
pub const CONVEYOR_PITCH_COUNTS: f64 = 40_000.0;

/// Sealing press vertical stroke depth (encoder counts; 0 = retracted home).
pub const PRESS_STROKE_COUNTS: f64 = 20_000.0;

/// Heat-sealing contact dwell duration (milliseconds).
pub const SEAL_DWELL_MS: u32 = 200;

/// Maximum position error allowed to declare an axis "In Position" (counts).
pub const IN_POSITION_WINDOW_COUNTS: i32 = 250;

/// Maximum velocity allowed to declare an axis at "Standstill" (counts/s).
pub const STANDSTILL_WINDOW_CTS_PER_S: i32 = 1_000;

// ============================================================================
// 2. SEQUENTIAL FUNCTION CHART (SFC) STEP DEFINITIONS
// ============================================================================

pub const STEP_IDLE: u8 = 0;
pub const STEP_HOMING: u8 = 1;
pub const STEP_INDEX_CONVEYOR: u8 = 2;
pub const STEP_PRESS_DOWN: u8 = 3;
pub const STEP_PRESS_DWELL: u8 = 4;
pub const STEP_PRESS_UP: u8 = 5;
pub const STEP_PAUSED: u8 = 6;
pub const STEP_FAULT: u8 = 7;

/// Complete Sequential Function Chart displayed in the "Glasses-On" Web HMI.
pub const CELL_SFC_STEPS: &[SfcStepDef] = &[
    SfcStepDef {
        id: STEP_IDLE,
        name: "IDLE",
        group: "standby",
        action: "Drives disabled (SWITCH_ON_DISABLED); heater PID active if E-Stop OK",
        next_step: "HOMING",
    },
    SfcStepDef {
        id: STEP_HOMING,
        name: "HOMING",
        group: "startup",
        action: "MC_Power(ON) + MC_Home(Axis0 -> 0, Axis1 -> 0) via S-curve",
        next_step: "INDEX_CONVEYOR",
    },
    SfcStepDef {
        id: STEP_INDEX_CONVEYOR,
        name: "INDEX_CONVEYOR",
        group: "auto",
        action: "MC_MoveAbsolute(Axis0, +40,000 cts) | Run Lamp ON",
        next_step: "PRESS_DOWN",
    },
    SfcStepDef {
        id: STEP_PRESS_DOWN,
        name: "PRESS_DOWN",
        group: "auto",
        action: "MC_MoveAbsolute(Axis1, 20,000 cts) | Clamp Solenoid (%QX0.2) ON",
        next_step: "PRESS_DWELL",
    },
    SfcStepDef {
        id: STEP_PRESS_DWELL,
        name: "PRESS_DWELL",
        group: "auto",
        action: "Hold sealing bar at 20,000 cts for TON(200 ms) | Clamp ON",
        next_step: "PRESS_UP",
    },
    SfcStepDef {
        id: STEP_PRESS_UP,
        name: "PRESS_UP",
        group: "auto",
        action: "MC_MoveAbsolute(Axis1, 0 cts) | Increment Retentive Part Counter",
        next_step: "INDEX_CONVEYOR",
    },
    SfcStepDef {
        id: STEP_PAUSED,
        name: "PAUSED",
        group: "hold",
        action: "MC_Stop(Axis0, Axis1) controlled ramp; hold state for resume",
        next_step: "AUTO_RUNNING / IDLE",
    },
    SfcStepDef {
        id: STEP_FAULT,
        name: "FAULT",
        group: "fault",
        action: "Quick Stop drives, SSR Heater -> 0%, Clamp OFF, Fault Red (%QX0.1) ON",
        next_step: "IDLE (after Reset)",
    },
];

// ============================================================================
// 3. SAFETY INTERLOCK RULES (ENFORCED EVERY 1 ms SCAN & PROVEN IN CI)
// ============================================================================

#[derive(Copy, Clone, Debug)]
pub struct SafetyRuleDoc {
    pub id: &'static str,
    pub rule: &'static str,
    pub reaction: &'static str,
}

pub const SAFETY_RULES: &[SafetyRuleDoc] = &[
    SafetyRuleDoc {
        id: "SR-01",
        rule: "E-Stop Circuit (%IX0.0) == FALSE",
        reaction: "Same-scan (0 ms lag) Heater SSR -> 0%, Clamp OFF, Drives -> QUICK_STOP, State -> FAULT (0xE500)",
    },
    SafetyRuleDoc {
        id: "SR-02",
        rule: "Press vs. Conveyor Mechanical Interlock",
        reaction: "Press Axis 1 never descends unless Axis 0 is In Position (<250 cts) AND Standstill (<1000 cts/s)",
    },
    SafetyRuleDoc {
        id: "SR-03",
        rule: "CiA 402 Drive Fault (0x2310 / 0x8611 / etc.)",
        reaction: "Immediate FAULT halt + 1 kHz Black-Box Oscilloscope post-trigger freeze; requires explicit RESET edge",
    },
];
