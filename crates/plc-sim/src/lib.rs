//! Simulated IO rack and CiA 402 servo drives for hardware-free testing.
//!
//! Lets you exercise full cyclic PLC logic, motion state machines, PID loops,
//! E-stop behavior, and drive fault injection on any Linux workstation before
//! connecting physical EtherCAT IO and servo drives.

pub mod drive;
pub mod fieldbus;

pub use drive::{SimDriveConfig, SimulatedDrive};
pub use fieldbus::{SimControls, SimulatedFieldbus};
