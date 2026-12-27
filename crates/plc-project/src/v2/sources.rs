//! The program of a project: all `.st` files under `src` (section 2.1 of `docs/language.md`).

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use crate::{Problem, ProjectError};

/// The path relative to the project, with `/`, and the text. That may be no UTF-8: the compiler
/// reports it with the line.
pub type SourceFile = (String, Vec<u8>);

const FOLDER: &str = "src";
/// Where the program was before phase 3.
const OLD_FILE: &str = "main.st";
/// R-12.1.6
const MAX_FILE_BYTES: u64 = 1024 * 1024;
/// R-12.1.7
const MAX_FILES: usize = 1_000;
const MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Links can make a few folders look like very many.
const MAX_FOLDERS: usize = 2_000;

#[derive(Clone, Debug, PartialEq)]
pub enum SourceError {
    /// E0001: no program, or something that can't be read.
    Project(ProjectError),
    /// E0605: more text than R-12.1.6 and R-12.1.7 allow. Nothing of it has been read.
    TooMuch(Problem),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SourceError::Project(error) => error.fmt(f),
            SourceError::TooMuch(problem) => problem.fmt(f),
        }
    }
}

impl std::error::Error for SourceError {}

fn unreadable(file: &str, message: &str) -> SourceError {
    SourceError::Project(ProjectError::file(file, message))
}

fn too_much(file: &str, message: String) -> SourceError {
    SourceError::TooMuch(Problem {
        file: file.to_string(),
        line: None,
        message,
    })
}

fn is_source(name: &OsStr) -> bool {
    let extension = Path::new(name).extension();
    extension.is_some_and(|e| e.eq_ignore_ascii_case("st"))
}

/// Reads the source files of the project in `root`, in the order of their paths. There is at
/// least one. What isn't a source file is ignored, but a folder or link that can't be followed is
/// an error: a part of the program could be behind it.
pub fn sources(root: &Path) -> Result<Vec<SourceFile>, SourceError> {
    let mut walk = Walk::default();
    match fs::metadata(root.join(FOLDER)) {
        Ok(folder) if folder.is_dir() => walk.folder(&root.join(FOLDER), FOLDER)?,
        Ok(_) => return Err(unreadable(FOLDER, "this must be a folder")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(unreadable(FOLDER, &format!("cannot read: {e}"))),
    }
    let mut files = walk.files;
    if files.is_empty() {
        return Err(if root.join(OLD_FILE).is_file() {
            unreadable(
                OLD_FILE,
                "the program belongs in the folder src now: move this file to src/main.st",
            )
        } else {
            unreadable(FOLDER, "there is no .st file in this folder")
        });
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut left = MAX_BYTES;
    let mut sources = Vec::with_capacity(files.len());
    for (name, path) in files {
        let failed = |e: io::Error| unreadable(&name, &format!("cannot read: {e}"));
        let limit = left.min(MAX_FILE_BYTES);
        let mut text = Vec::new();
        // The file may have grown since the walk, so the limit counts here too.
        let file = File::open(&path).map_err(failed)?;
        file.take(limit + 1)
            .read_to_end(&mut text)
            .map_err(failed)?;
        if text.len() as u64 > limit {
            return Err(Walk::too_large(&name, limit < MAX_FILE_BYTES));
        }
        left -= text.len() as u64;
        sources.push((name, text));
    }
    Ok(sources)
}

#[derive(Default)]
struct Walk {
    files: Vec<(String, PathBuf)>,
    bytes: u64,
    folders: usize,
    /// The folders that lead here, so that a link back to one of them isn't followed again.
    above: Vec<PathBuf>,
}

impl Walk {
    fn too_large(name: &str, together: bool) -> SourceError {
        if together {
            let message = format!("all source files together have more than {MAX_BYTES} bytes");
            return too_much(FOLDER, message);
        }
        let message = format!("this file has more than {MAX_FILE_BYTES} bytes. Split it");
        too_much(name, message)
    }

    /// `name` is the path of `dir` relative to the project.
    fn folder(&mut self, dir: &Path, name: &str) -> Result<(), SourceError> {
        let failed = |e: io::Error| unreadable(name, &format!("cannot read: {e}"));
        let real = fs::canonicalize(dir).map_err(failed)?;
        if self.above.contains(&real) {
            return Ok(());
        }
        self.folders += 1;
        if self.folders > MAX_FOLDERS {
            return Err(too_much(FOLDER, format!("more than {MAX_FOLDERS} folders")));
        }
        self.above.push(real);
        for entry in fs::read_dir(dir).map_err(failed)? {
            let entry = entry.map_err(failed)?;
            let file_name = entry.file_name();
            let child = format!("{name}/{}", file_name.to_string_lossy());
            // Follows links.
            let found = fs::metadata(entry.path())
                .map_err(|e| unreadable(&child, &format!("cannot read: {e}")))?;
            let is_part = found.is_dir() || is_source(&file_name);
            if is_part && file_name.to_str().is_none() {
                return Err(unreadable(&child, "this name is not UTF-8"));
            }
            if found.is_dir() {
                self.folder(&entry.path(), &child)?;
            } else if is_part {
                self.file(child, entry.path(), &found)?;
            }
        }
        self.above.pop();
        Ok(())
    }

    fn file(
        &mut self,
        name: String,
        path: PathBuf,
        found: &fs::Metadata,
    ) -> Result<(), SourceError> {
        // Reading a pipe or a device would never end.
        if !found.is_file() {
            return Err(unreadable(&name, "this is not a file that can be read"));
        }
        if self.files.len() == MAX_FILES {
            let message = format!("more than {MAX_FILES} source files");
            return Err(too_much(FOLDER, message));
        }
        self.bytes += found.len();
        if found.len() > MAX_FILE_BYTES || self.bytes > MAX_BYTES {
            return Err(Self::too_large(&name, found.len() <= MAX_FILE_BYTES));
        }
        self.files.push((name, path));
        Ok(())
    }
}
