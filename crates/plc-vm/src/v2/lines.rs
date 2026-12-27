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
    /// Whether [`Lines::find`] gives something for each of the `code_len` instructions, and only
    /// what can stand in a message.
    pub(super) fn check(&self, code_len: usize) -> bool {
        let is_text = |name: &String| !name.is_empty() && !name.contains(char::is_control);
        self.files.iter().all(is_text)
            && self.entries.first().is_some_and(|first| first.pc == 0)
            && self.entries.is_sorted_by(|a, b| a.pc < b.pc)
            && self.entries.iter().all(|entry| {
                (entry.pc as usize) < code_len
                    && usize::from(entry.file) < self.files.len()
                    && entry.line > 0
            })
    }

    /// File and line of an instruction.
    pub fn find(&self, pc: u32) -> Option<(&str, u32)> {
        let after = self.entries.partition_point(|entry| entry.pc <= pc);
        let entry = self.entries.get(after.checked_sub(1)?)?;
        let file = self.files.get(usize::from(entry.file))?;
        Some((file, entry.line))
    }
}
