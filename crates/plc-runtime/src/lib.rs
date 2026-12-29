#![forbid(unsafe_code)]
//! Runs the compiled program of a project in a real-time scan, and shows it to people and tools.
//!
//! ```text
//! scan thread:  bus -> forces -> ProgramHost -> forces -> bus
//!                                `- ScanProgram: plc-vm, and the exchange of programs
//!                 |  lock-free buffers: frames, trace, requests, forces, programs, values
//! service:      Service, the only way in; Desk for all that is about the program
//! front ends:   http, mcp, opcua
//! ```
//!
//! [`Runtime::start`] puts these together for one project folder.

// A panic in a web request must not take the scan down, and a panic in the scan must still turn
// the outputs off. Both need unwinding.
#[cfg(panic = "abort")]
compile_error!("plc-runtime needs panic = \"unwind\"");

pub mod alarms;
pub mod args;
pub mod bus;
pub mod desk;
pub mod events;
pub mod exclusive;
pub mod fault;
pub mod hang;
pub mod host;
pub mod http;
mod io;
mod json;
pub mod log;
pub mod mcp;
#[cfg(feature = "opcua")]
pub mod opcua;
pub mod program;
mod program_file;
pub mod rack;
pub mod retain;
mod runtime;
mod scan;
pub mod service;
pub mod state;
pub mod systemd;

use std::sync::{Mutex, MutexGuard, PoisonError};

use plc_core::{ForceTable, ProcessImage};
use plc_rt::TraceCapture;
use plc_vm::memory;

pub use runtime::{Options, Runtime};

/// Bytes of digital inputs in the process image.
pub const DI_BYTES: usize = memory::DIGITAL_INPUTS.count as usize;
/// Bytes of digital outputs.
pub const DQ_BYTES: usize = memory::DIGITAL_OUTPUTS.count as usize;
pub const AI_CHANNELS: usize = memory::ANALOG_INPUTS.count as usize;
pub const AQ_CHANNELS: usize = memory::ANALOG_OUTPUTS.count as usize;
pub const ENCODERS: usize = memory::ENCODERS.count as usize;
/// Drives in the process image.
pub const AXES: usize = 2;

pub type Image = ProcessImage<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES>;
pub type Forces = ForceTable<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS>;
pub type Trace = TraceCapture<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS>;

/// Locks, also after another thread panicked while it held the lock.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
