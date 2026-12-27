//! From an instruction to its place in the source.

use alloc::string::String;
use alloc::vec::Vec;

/// From instruction `pc` on, up to the next entry, the code belongs to this line.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct LineEntry {
    pub pc: u32,
    /// Position in [`Lines::files`].
    pub file: u16,
    /// Counts from 1.
    pub line: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lines {
    /// Paths relative to the project, with `/`.
    pub files: Vec<String>,
    /// Sorted by `pc`, each `pc` once. The first one has `pc` 0.
    pub entries: Vec<LineEntry>,
}

impl Lines {
    /// File and line of an instruction.
    pub fn find(&self, pc: u32) -> Option<(&str, u32)> {
        let after = self.entries.partition_point(|entry| entry.pc <= pc);
        let entry = self.entries.get(after.checked_sub(1)?)?;
        let file = self.files.get(usize::from(entry.file))?;
        Some((file, entry.line))
    }
}
