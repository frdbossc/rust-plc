//! The runtime parts for the VM of phase 3 (sections 5, 9 and 10 of `docs/design/language.md`).
//! They stand next to the old ones until the switch, and only tests use them.
//!
//! ```text
//! scan thread:  ProgramHost -- Requests, state
//!                 `- ScanProgram -- plc_vm Machine, one copy of the data for readers
//!                      |  Box<Change> in, the same Box with the old program out
//! service:      Desk -- symbols, values, online changes, fault texts
//!                 `- RetainFile
//! ```

pub mod desk;
pub mod host;
pub mod io;
pub mod json;
pub mod program;
pub mod retain;

pub use desk::{Desk, Page, Scan, VariableView};
pub use host::ProgramHost;
pub use program::{Change, ProgramFrame, ScanProgram, Snapshot, Write};
