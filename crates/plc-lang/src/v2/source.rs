//! Files, and places in them.

use std::ops::Range;

/// Number of a file, in the order of the paths.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FileId(pub u16);

/// Bytes of a file, from `start` up to but not including `end`.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Span {
    pub start: u32,
    pub end: u32,
}

impl Span {
    /// From the start of this one to the end of `last`.
    pub fn to(self, last: Span) -> Span {
        Span {
            start: self.start,
            end: last.end.max(self.start),
        }
    }

    /// The empty place just behind it: where something is missing.
    pub fn after(self) -> Span {
        Span {
            start: self.end,
            end: self.end,
        }
    }

    pub fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// Finds line and column of a byte. CR, LF and CR LF each end one line.
#[derive(Clone, Debug)]
pub struct LineIndex {
    /// The first byte of each line.
    starts: Vec<u32>,
}

impl LineIndex {
    pub fn new(text: &[u8]) -> Self {
        let mut starts = vec![0];
        for (i, byte) in text.iter().enumerate() {
            let ends_line = match byte {
                b'\n' => true,
                b'\r' => text.get(i + 1) != Some(&b'\n'),
                _ => false,
            };
            if ends_line {
                starts.push(i as u32 + 1);
            }
        }
        Self { starts }
    }

    /// Counts from 1.
    pub fn line(&self, offset: u32) -> u32 {
        self.starts.partition_point(|start| *start <= offset) as u32
    }

    /// Line and column, both from 1. The column counts characters; a byte order mark doesn't
    /// count.
    pub fn position(&self, text: &[u8], offset: u32) -> (u32, u32) {
        let line = self.line(offset);
        let start = self.starts[line as usize - 1] as usize;
        let end = (offset as usize).min(text.len()).max(start);
        let before = &text[start..end];
        let before = before.strip_prefix("\u{feff}".as_bytes()).unwrap_or(before);
        // Every byte of UTF-8 that doesn't start with the bits 10 starts a character.
        let characters = before.iter().filter(|b| **b & 0xC0 != 0x80).count();
        (line, characters as u32 + 1)
    }
}

/// Something wrong in a file, before the line and column are looked up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// One of [`codes`](super::codes).
    pub code: &'static str,
    pub file: FileId,
    pub span: Span,
    pub message: String,
    pub help: Option<String>,
}
