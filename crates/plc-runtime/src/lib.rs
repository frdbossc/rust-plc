#![forbid(unsafe_code)]
//! Runs the compiled program of a project in a real-time scan, and shows it to people and tools.
//!
//! ```text
//! scan thread:  bus -> forces -> ProgramHost (plc-vm) -> forces -> bus
//!                 |  lock-free buffers: frames, trace, requests, forces, program
//! service:      Service, the only way in
//! front ends:   http, mcp, opcua
//! ```
//!
//! [`Runtime::start`] puts these together for one project folder.

// A panic in a web request must not take the scan down, and a panic in the scan must still turn
// the outputs off. Both need unwinding.
#[cfg(panic = "abort")]
compile_error!("plc-runtime needs panic = \"unwind\"");

pub mod args;
pub mod bus;
pub mod events;
pub mod exclusive;
pub mod fault;
pub mod hang;
pub mod host;
pub mod http;
pub mod log;
pub mod mcp;
#[cfg(feature = "opcua")]
pub mod opcua;
mod program_file;
pub mod rack;
pub mod retain;
mod runtime;
mod scan;
pub mod service;
pub mod state;
pub mod v2;
mod value;

use std::sync::{Mutex, MutexGuard, PoisonError};

use plc_core::{ForceTable, ProcessImage};
use plc_rt::TraceCapture;
use plc_vm::{AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES};

pub use runtime::{Options, Runtime};

/// Drives in the process image.
pub const AXES: usize = 2;

pub type Image = ProcessImage<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES>;
pub type Forces = ForceTable<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS>;
pub type Trace = TraceCapture<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS>;

/// Locks, also after another thread panicked while it held the lock.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
