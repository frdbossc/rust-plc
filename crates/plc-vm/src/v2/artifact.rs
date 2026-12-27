//! Everything that a `.plcb` file holds.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use sha2::{Digest, Sha256};

use super::{Lines, Program, Symbols};

/// What the compiler makes and the runtime needs. Copies are cheap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub program: Arc<Program>,
    pub symbols: Arc<Symbols>,
    pub lines: Arc<Lines>,
    /// See [`source_hash`].
    pub source_hash: [u8; 32],
}

/// SHA-256 of all source files, given as path and text: for each file, by order of path, the
/// length of the path as 8 bytes, the path, the length of the text as 8 bytes and the text.
/// The order in `files` doesn't matter.
pub fn source_hash(files: &[(String, Vec<u8>)]) -> [u8; 32] {
    let mut files: Vec<_> = files.iter().collect();
    files.sort();
    let mut hash = Sha256::new();
    for (path, text) in files {
        for part in [path.as_bytes(), text] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
    hash.finalize().into()
}
