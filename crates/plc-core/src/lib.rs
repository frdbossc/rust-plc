#![no_std]
//! Zero-allocation, `no_std` core primitives for a Linux RT soft-PLC.
//!
//! Includes fixed-size process images, fieldbus/program traits, IEC 61131-3
//! function blocks (`TON`, `TOF`, `TP`, `SR`, `RS`),
//! jerk-limited S-curve trajectory generation & PLCopen `MC_*` motion blocks,
//! an IO commissioning `ForceTable`, and a CiA 402 servo drive state machine.

pub mod cia402;
pub mod fb;
pub mod fieldbus;
pub mod force;
pub mod motion;
pub mod program;
pub mod types;

pub use cia402::{control_word, decode_status_word, AxisController, DriveState};
pub use fb::{Rs, Sr, Tof, Ton, Tp};
pub use fieldbus::{ClockSyncOffset, Fieldbus};
pub use force::ForceTable;
pub use motion::{
    sqrt_f64, AxisMotionKernel, McHome, McMoveAbsolute, McMoveVelocity, McPower, McStop,
    MotionLimits, SCurvePlanner,
};
pub use program::{PlcProgram, ScanContext};
pub use types::{
    scale_eng_to_raw, scale_raw_to_eng, AxisCommand, AxisFeedback, ChannelStatus, DigitalIo,
    DriveMode, EncoderCommand, EncoderInput, IoQuality, PlcError, ProcessImage, SafeOutputs,
};
