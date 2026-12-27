//! What changes in a project with the language of phase 3: the program is all `.st` files under
//! `src`, and addresses count bytes. Stands next to the old until the switch.

mod address;
mod sources;

pub use address::{Address, AddressError};
pub use sources::{sources, SourceError, SourceFile};
