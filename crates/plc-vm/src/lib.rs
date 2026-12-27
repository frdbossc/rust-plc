#![no_std]
#![forbid(unsafe_code)]
//! Runs compiled PLC programs inside the scan.
//!
//! - [`VmProgram`] holds the bytecode. Its size is fixed and it is `Copy`.
//! - [`VmProgram::verify`] checks a program before use. A program that passes can only stop
//!   on its step budget.
//! - [`VmState::execute`] runs one scan. It doesn't allocate, lock or panic.
//! - [`Artifact`] is the content of a `.plcb` file: program, symbols and source hash.
//!
//! # Arithmetic
//!
//! | Case | Result |
//! |---|---|
//! | INT result outside the 32-bit range | the nearest limit, also for `-2147483648 / -1` and `-(-2147483648)` |
//! | INT division | drops the fraction |
//! | INT or REAL division by zero | 0 |
//! | REAL to INT | rounds to the nearest whole number, halves to the even one |
//! | REAL to INT outside the 32-bit range | the nearest limit |
//! | REAL to INT of NaN | 0 |
//! | REAL compare with NaN | false, except `<>`, which is true |

extern crate alloc;

mod artifact;
mod error;
mod op;
mod program;
mod state;
pub mod v2;

pub use artifact::{source_hash, Artifact, ArtifactError, Symbol, FORMAT_VERSION, MAX_SYMBOL_NAME};
pub use error::{VmError, VmFault};
pub use op::{Op, Value, VarType};
pub use program::{VmProgram, DEFAULT_STEPS_PER_SCAN, MAX_STEPS_PER_SCAN};
pub use state::{VarImage, VmState};

/// Most instructions in one program.
pub const MAX_VM_OPS: usize = 512;
/// Most values on the stack at one time.
pub const MAX_VM_STACK: usize = 64;

pub const MAX_VM_BOOLS: usize = 64;
pub const MAX_VM_INTS: usize = 64;
pub const MAX_VM_REALS: usize = 32;

pub const MAX_VM_TONS: usize = 16;
pub const MAX_VM_TOFS: usize = 8;
pub const MAX_VM_RTRIGS: usize = 16;
pub const MAX_VM_FTRIGS: usize = 8;
pub const MAX_VM_PIDS: usize = 4;

/// Bytes of digital inputs in the process image.
pub const DI_BYTES: usize = 8;
/// Bytes of digital outputs in the process image.
pub const DQ_BYTES: usize = 8;
/// Analog input channels in the process image.
pub const AI_CHANNELS: usize = 8;
/// Analog output channels in the process image.
pub const AQ_CHANNELS: usize = 8;
/// Encoder channels in the process image.
pub const ENCODERS: usize = 4;
