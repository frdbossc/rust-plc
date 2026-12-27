//! The VM of phase 3, see `docs/design/language.md`. It stands next to the old one until the
//! switch, and only tests use it.
//!
//! What the compiler and the VM share:
//!
//! - [`op`]: the instructions, with their codes, stack effect, control flow and steps
//! - [`memory`]: the areas of the memory, the limits, and which addresses exist
//! - [`Program`], [`Symbols`] and [`Lines`]: what the compiler makes, together an [`Artifact`]
//! - [`Block`]: the standard blocks and the layout of their instances
//! - [`verify`]: refuses every program that could do something outside its own memory
//! - [`Machine`]: the memory of a running program, and [`Machine::scan`]

pub mod artifact;
pub mod blocks;
pub mod check;
pub mod fault;
mod int;
pub mod lines;
mod listing;
pub mod machine;
pub mod memory;
pub mod num;
pub mod op;
pub mod paths;
pub mod plan;
pub mod program;
mod retained;
mod run;
pub mod symbols;
pub mod text;
pub mod time;
pub mod value;
pub mod verify;

pub use artifact::{crc32, source_hash, Artifact, ArtifactError};
pub use blocks::{Block, BlockMember};
pub use check::SymbolError;
pub use fault::{VmError, VmFault};
pub use lines::{LineEntry, Lines};
pub use machine::Machine;
pub use op::{Cmp, IntType, Math1, Math2, Math3, MemType, Op};
pub use paths::Leaf;
pub use plan::{plan, ChangeReport, CopyPlan, CopyRange, Filter, PlanTooLarge, Retyped};
pub use program::{CaseRange, CaseTable, Function, IndexTable, IoBytes, Program};
pub use retained::Retained;
pub use symbols::{Elementary, Flags, Kind, Place, Symbol, Symbols, TypeDef, TypeId};
pub use value::{Plain, Value};
pub use verify::{verify, VerifyError};
