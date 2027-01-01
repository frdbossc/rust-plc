//! Files, and places in them.

use std::ops::Range;

use super::{
    codes, diag::severity, parse, Diagnostic, Parsed, Severity, SourceFile, MAX_ERRORS, MAX_FILES,
    MAX_FILE_BYTES, MAX_SOURCE_BYTES,
};

/// Number of a file, in the order of the paths.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

/// The files of a project, by order of their paths, with what is needed to say where something
/// is.
pub struct Sources<'a> {
    files: Vec<(&'a SourceFile, LineIndex)>,
}

impl<'a> Sources<'a> {
    pub fn new(files: &'a [SourceFile]) -> Self {
        let mut files: Vec<_> = files
            .iter()
            .map(|file| (file, LineIndex::new(&file.text)))
            .collect();
        files.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        Self { files }
    }

    /// Reads every file. A file that is too large or isn't UTF-8 has an error and no parts.
    pub fn parse(&self) -> Vec<Parsed> {
        let mut left = MAX_SOURCE_BYTES;
        let files = self.files.iter().enumerate();
        files
            .map(|(number, (file, _))| {
                let id = FileId(number.min(usize::from(u16::MAX)) as u16);
                let unreadable = |code, start: usize, message: String| {
                    let start = start as u32;
                    Parsed {
                        file: id,
                        tokens: Vec::new(),
                        parts: Vec::new(),
                        problems: vec![Problem {
                            code,
                            file: id,
                            span: Span { start, end: start },
                            message,
                            help: None,
                        }],
                    }
                };
                let len = file.text.len();
                let too_large = |message| unreadable(codes::SOURCE_TOO_LARGE, 0, message);
                if number >= MAX_FILES {
                    return too_large(format!("more than {MAX_FILES} source files"));
                }
                if len > MAX_FILE_BYTES {
                    return too_large(format!(
                        "this file has {len} bytes; {MAX_FILE_BYTES} is the limit. Split it"
                    ));
                }
                let Some(rest) = left.checked_sub(len) else {
                    return too_large(format!(
                        "all source files together have more than {MAX_SOURCE_BYTES} bytes"
                    ));
                };
                left = rest;
                match std::str::from_utf8(&file.text) {
                    Ok(text) => parse(id, text),
                    Err(e) => unreadable(
                        codes::NOT_UTF8,
                        e.valid_up_to(),
                        "this file is not UTF-8; save it with the encoding UTF-8".to_string(),
                    ),
                }
            })
            .collect()
    }

    /// The path of each file, by its number.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|(file, _)| file.path.as_str())
    }

    /// Path and line of a byte.
    pub fn place(&self, file: FileId, offset: u32) -> (&str, u32) {
        match self.files.get(usize::from(file.0)) {
            Some((file, lines)) => (&file.path, lines.line(offset)),
            None => ("src", 1),
        }
    }

    /// Line and column of a byte.
    pub fn position(&self, file: FileId, offset: u32) -> (u32, u32) {
        match self.files.get(usize::from(file.0)) {
            Some((file, lines)) => lines.position(&file.text, offset),
            None => (1, 1),
        }
    }

    /// A piece of a file. Empty when it isn't UTF-8.
    pub fn text(&self, file: FileId, span: Span) -> &str {
        let bytes = self.files.get(usize::from(file.0));
        let bytes = bytes.and_then(|(file, _)| file.text.get(span.range()));
        std::str::from_utf8(bytes.unwrap_or_default()).unwrap_or_default()
    }

    /// The problems by file and place, at most [`MAX_ERRORS`] errors and as many warnings.
    pub fn diagnostics(&self, mut problems: Vec<Problem>) -> Vec<Diagnostic> {
        problems.sort_by(|a, b| (a.file, a.span, a.code).cmp(&(b.file, b.span, b.code)));
        problems.dedup_by(|a, b| (a.file, a.span, a.code) == (b.file, b.span, b.code));
        let (mut errors, mut warnings) = (0, 0);
        let mut diagnostics = Vec::new();
        for problem in problems {
            let count = match severity(problem.code) {
                Severity::Error => &mut errors,
                Severity::Warning => &mut warnings,
            };
            *count += 1;
            if *count > MAX_ERRORS {
                continue;
            }
            // Without any file there is still something to report.
            let (file, line, column) = match self.files.get(usize::from(problem.file.0)) {
                Some((file, lines)) => {
                    let (line, column) = lines.position(&file.text, problem.span.start);
                    (file.path.clone(), line, column)
                }
                None => ("src".to_string(), 1, 1),
            };
            diagnostics.push(Diagnostic {
                code: problem.code,
                file,
                line,
                column,
                span: problem.span.start..problem.span.end,
                message: problem.message,
                help: problem.help,
            });
        }
        diagnostics
    }
}
