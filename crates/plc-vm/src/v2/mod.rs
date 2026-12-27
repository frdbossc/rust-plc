//! The VM of phase 3, see `docs/design/language.md`. It stands next to the old one until the
//! switch, and only tests use it.
//!
//! What the compiler and the VM share:
//!
//! - [`op`]: the instructions, with their codes, stack effect, control flow and steps
//! - [`memory`]: the areas of the memory, the limits, and which addresses exist
//! - [`Program`], [`Symbols`] and [`Lines`]: what the compiler makes, together an [`Artifact`]
//! - [`Block`]: the standard blocks and the layout of their instances
//! - [`Machine`]: the memory of a running program

pub mod artifact;
pub mod blocks;
pub mod fault;
pub mod lines;
pub mod machine;
pub mod memory;
pub mod num;
pub mod op;
pub mod plan;
pub mod program;
pub mod symbols;
pub mod text;

pub use artifact::{source_hash, Artifact};
pub use blocks::{Block, BlockMember};
pub use fault::{VmError, VmFault};
pub use lines::{LineEntry, Lines};
pub use machine::Machine;
pub use op::{Cmp, IntType, Math1, Math2, Math3, MemType, Op};
pub use plan::{CopyPlan, CopyRange};
pub use program::{CaseRange, CaseTable, Function, IndexTable, IoBytes, Program};
pub use symbols::{Elementary, Flags, Kind, Place, Symbol, Symbols, TypeDef, TypeId};
