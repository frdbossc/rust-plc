//! Simulated I/O and servo drives, for a PLC without hardware.
//!
//! Inputs keep the value they are set to. Nothing connects outputs to inputs; only the two
//! drives react to their commands.

#![forbid(unsafe_code)]

pub mod drive;
pub mod fieldbus;

pub use drive::{SimDriveConfig, SimulatedDrive};
pub use fieldbus::{InputImage, SimInputs, SimulatedFieldbus};
