#![no_std]
//! Zero-allocation, `no_std` core primitives for a Linux RT soft-PLC.
//!
//! Includes fixed-size process images, fieldbus/program traits, IEC 61131-3
//! function blocks (`R_TRIG`, `F_TRIG`, `TON`, `TOF`, `TP`, `SR`, `RS`, `PID`),
//! jerk-limited S-curve trajectory generation & PLCopen `MC_*` motion blocks,
//! an IO commissioning `ForceTable`, a CiA 402 servo drive state machine,
//! and a software scan watchdog.

pub mod cia402;
pub mod fb;
pub mod fieldbus;
pub mod force;
pub mod motion;
pub mod program;
pub mod sfc;
pub mod types;
pub mod vm;
pub mod watchdog;

pub use cia402::{control_word, decode_status_word, AxisController, DriveState};
pub use fb::{FTrig, Hysteresis, Pid, PidConfig, RTrig, Rs, Sr, Tof, Ton, Tp};
pub use fieldbus::{ClockSyncOffset, Fieldbus};
pub use force::ForceTable;
pub use motion::{
    sqrt_f64, AxisMotionKernel, McHome, McMoveAbsolute, McMoveVelocity, McPower, McStop,
    MotionLimits, SCurvePlanner,
};
pub use program::{PlcProgram, ScanContext};
pub use sfc::{LogicMonitorSnapshot, SfcStepDef, TransitionCond, MAX_TRANSITION_CONDS};
pub use types::{
    scale_eng_to_raw, scale_raw_to_eng, AxisCommand, AxisFeedback, DigitalIo, DriveMode,
    EncoderCommand, EncoderInput, PlcError, ProcessImage,
};
pub use vm::{Op, Value, VmError, VmProgram, VmState};
pub use watchdog::SoftwareWatchdog;
