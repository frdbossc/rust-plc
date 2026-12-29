//! The files that the service may read and write: section 2 of docs/design/serve.md.
//!
//! Two checks, one after the other. [`parts`] looks only at the text of a path, so it gives the
//! same answer on every system. Then each part must be in its folder under exactly that name, and
//! be no link. So nothing that a system does with names can lead to another file.

use std::fs::{self, File, FileType};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::disk::{is_draft, is_in_use, patiently, Draft, IN_USE};

/// As for the compiler, R-12.1.6.
pub const MAX_FILE: usize = 1024 * 1024;
const MAX_PATH: usize = 500;
/// The systems allow 255.
const MAX_NAME: usize = 200;
const LINK: &str = "links are not followed";

pub struct Files {
    root: PathBuf,
    /// Held while a file is changed.
    changing: Mutex<()>,
}

#[derive(Debug)]
pub enum Refused {
    /// The path is none of a file that may be used.
    Path(String),
    Missing(String),
    /// The file isn't the one that the client has seen. With the hash that it has now, or `None`
    /// when it is gone.
    Changed(String, Option<String>),
    /// There is something in the way.
    Exists(String),
    /// Another program has the file open, perhaps only for a moment.
    InUse(String),
    TooLong(String),
    NotText(String),
    /// The system said no.
    Failed(String),
}

impl Refused {
    pub fn text(&self) -> &str {
        match self {
            Refused::Path(text)
            | Refused::Missing(text)
            | Refused::Changed(text, _)
            | Refused::Exists(text)
            | Refused::InUse(text)
            | Refused::TooLong(text)
            | Refused::NotText(text)
            | Refused::Failed(text) => text,
        }
    }
}

type Result<T> = std::result::Result<T, Refused>;

/// What is in the project.
#[derive(Default, Serialize)]
pub struct List {
    files: Vec<Listed>,
    /// A part of the project too, but this service doesn't open it.
    closed: Vec<Closed>,
}

#[derive(Serialize)]
struct Listed {
    path: String,
    hash: String,
    size: usize,
}

#[derive(Serialize)]
struct Closed {
    path: String,
    reason: String,
}

#[derive(Serialize)]
pub struct Contents {
    path: String,
    text: String,
    hash: String,
}

#[derive(Serialize)]
pub struct Written {
    path: String,
    hash: String,
}

/// The folders and the file. This is S-2.1, as far as the text can tell.
fn parts(path: &str) -> Result<(Vec<&str>, &str)> {
    let refused = |why: &str| Refused::Path(format!("the path {path:?} can't be used: {why}"));
    if path.len() > MAX_PATH {
        return Err(refused("it is too long"));
    }
    let mut parts: Vec<&str> = path.split('/').collect();
    for part in &parts {
        check_name(part).map_err(refused)?;
    }
    let is_ours = match parts[..] {
        ["machine.toml" | "tags.toml"] => true,
        ["src", .., file] => has_extension(file, "st"),
        ["tests", .., file] => has_extension(file, "toml"),
        _ => false,
    };
    if !is_ours {
        return Err(refused(
            "only machine.toml, tags.toml, .st files under src/ and .toml files under tests/ can",
        ));
    }
    let file = parts.pop().unwrap_or_default();
    Ok((parts, file))
}

/// Whether every system takes this name as it is.
fn check_name(name: &str) -> std::result::Result<(), &'static str> {
    if name.is_empty() {
        return Err("a name in it is empty");
    }
    if name.starts_with('.') {
        return Err("a name in it starts with a dot");
    }
    if name.ends_with('.') || name.trim() != name {
        return Err("a name in it has a space at an end, or a dot at the end");
    }
    if name.len() > MAX_NAME {
        return Err("a name in it is too long");
    }
    // A `%` is allowed everywhere, but here it means that something was encoded twice.
    if name.contains(|c: char| c.is_control() || "\\:*?\"<>|%".contains(c)) {
        return Err("a name in it has a character that isn't allowed");
    }
    // Windows looks only at what comes before the first dot.
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_uppercase();
    let port = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"));
    let is_port = port.is_some_and(|number| {
        let mut chars = number.chars();
        chars.next().is_some_and(|c| "0123456789¹²³".contains(c)) && chars.next().is_none()
    });
    let is_device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    );
    if is_port || is_device {
        return Err("a name in it is one of a device on Windows");
    }
    Ok(())
}

fn has_extension(name: &str, extension: &str) -> bool {
    let found = Path::new(name).extension();
    found.is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

/// What is in `folder` under exactly this name. Some systems also open a file when the case is
/// another one, or by a short name. Such a name isn't found here.
fn look(folder: &Path, name: &str) -> io::Result<Option<FileType>> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        if entry.file_name() == name {
            return entry.file_type().map(Some);
        }
    }
    Ok(None)
}

fn failed(what: &'static str, path: &str) -> impl Fn(io::Error) -> Refused {
    let path = path.to_string();
    move |e| match is_in_use(&e) {
        true => Refused::InUse(format!("cannot {what} {path}: {IN_USE} ({e})")),
        false => Refused::Failed(format!("cannot {what} {path}: {e}")),
    }
}

/// Each attempt has to look again whether the file has changed: who has it open may save it.
fn retry<T>(attempt: impl FnMut() -> Result<T>) -> Result<T> {
    patiently(|refused| matches!(refused, Refused::InUse(_)), attempt)
}

pub fn hash_of(bytes: &[u8]) -> String {
    let hash = Sha256::digest(bytes);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads a file that was found. `path` is its name for people.
fn read(file: &Path, path: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(file)
        .and_then(|file| file.take(MAX_FILE as u64 + 1).read_to_end(&mut bytes))
        .map_err(failed("read", path))?;
    if bytes.len() > MAX_FILE {
        return Err(too_long(path));
    }
    Ok(bytes)
}

fn missing(path: &str) -> Refused {
    Refused::Missing(format!("there is no {path}"))
}

fn too_long(path: &str) -> Refused {
    Refused::TooLong(format!("{path} has more than {MAX_FILE} bytes"))
}

fn text_of(bytes: Vec<u8>, path: &str) -> Result<String> {
    // Never repaired: writing it back would then change what nobody touched.
    String::from_utf8(bytes).map_err(|_| Refused::NotText(format!("{path} is not UTF-8 text")))
}

/// S-2.2: the file must still be the one that the client has seen, and may be changed.
fn expect(file: &Path, path: &str, seen: &str) -> Result<()> {
    let now = hash_of(&read(file, path)?);
    if now != seen {
        let text = format!("{path} has changed since it was read");
        return Err(Refused::Changed(text, Some(now)));
    }
    // Replacing it would work on Linux, and removing it on every system.
    let found = fs::metadata(file).map_err(failed("read", path))?;
    if found.permissions().readonly() {
        return Err(Refused::Exists(format!("{path} is read-only")));
    }
    Ok(())
}

/// Removes what a service that was killed left in this folder, and in those below it. Taking it
/// from one that is just writing makes that request fail, and harms no file.
fn remove_drafts(folder: &Path, and_below: bool) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() && and_below {
            remove_drafts(&entry.path(), true);
        } else if kind.is_file() && entry.file_name().to_str().is_some_and(is_draft) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Takes the name for a new file. Only one can, also when others don't know this service.
fn claim(file: &Path, path: &str) -> Result<()> {
    match File::options().write(true).create_new(true).open(file) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(in_the_way(path)),
        Err(e) => Err(failed("make", path)(e)),
    }
}

fn in_the_way(path: &str) -> Refused {
    Refused::Exists(format!("{path}, or almost the same name, is there already"))
}

impl Files {
    pub fn new(root: &Path) -> Files {
        remove_drafts(root, false);
        for name in ["src", "tests"] {
            if matches!(look(root, name), Ok(Some(found)) if found.is_dir()) {
                remove_drafts(&root.join(name), true);
            }
        }
        Files {
            root: root.to_path_buf(),
            changing: Mutex::new(()),
        }
    }

    /// The folder of a file, or `None` when it isn't there. With `make` it is made.
    fn folder(&self, folders: &[&str], make: bool) -> Result<Option<PathBuf>> {
        let mut path = self.root.clone();
        let mut name = String::new();
        for folder in folders {
            name += folder;
            let found = look(&path, folder).map_err(failed("look for", &name))?;
            path.push(folder);
            match found {
                Some(found) if found.is_dir() => {}
                Some(found) if found.is_symlink() => {
                    return Err(Refused::Path(format!("{name} is a link, and {LINK}")));
                }
                Some(_) => return Err(Refused::Path(format!("{name} is not a folder"))),
                None if !make => return Ok(None),
                None => fs::create_dir(&path).map_err(|e| match e.kind() {
                    io::ErrorKind::AlreadyExists => in_the_way(&name),
                    _ => failed("make", &name)(e),
                })?,
            }
            name.push('/');
        }
        Ok(Some(path))
    }

    /// The file, or `None` when it isn't there.
    fn find(&self, path: &str) -> Result<Option<PathBuf>> {
        let (folders, file) = parts(path)?;
        let Some(folder) = self.folder(&folders, false)? else {
            return Ok(None);
        };
        match look(&folder, file).map_err(failed("look for", path))? {
            None => Ok(None),
            // Reading a pipe or a device would never end.
            Some(found) if found.is_file() => Ok(Some(folder.join(file))),
            Some(found) if found.is_symlink() => {
                Err(Refused::Path(format!("{path} is a link, and {LINK}")))
            }
            Some(_) => Err(Refused::Path(format!("{path} is not a file"))),
        }
    }

    fn existing(&self, path: &str) -> Result<PathBuf> {
        self.find(path)?.ok_or_else(|| missing(path))
    }

    /// Where a file comes that `find` didn't find.
    fn new_place(&self, path: &str) -> Result<PathBuf> {
        let (folders, file) = parts(path)?;
        let folder = self.folder(&folders, true)?;
        Ok(folder.ok_or_else(|| missing(path))?.join(file))
    }

    pub fn read(&self, path: &str) -> Result<Contents> {
        let bytes = retry(|| read(&self.existing(path)?, path))?;
        Ok(Contents {
            path: path.to_string(),
            hash: hash_of(&bytes),
            text: text_of(bytes, path)?,
        })
    }

    /// `seen` is the hash of the file that this replaces, or `None` for a new one.
    pub fn write(&self, path: &str, text: &str, seen: Option<&str>) -> Result<Written> {
        if text.len() > MAX_FILE {
            return Err(too_long(path));
        }
        let cannot = failed("write", path);
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        match (self.find(path)?, seen) {
            (Some(file), Some(seen)) => {
                let draft = Draft::new(&file, text.as_bytes()).map_err(&cannot)?;
                retry(|| {
                    // As late as possible: others write in this folder too.
                    expect(&file, path, seen)?;
                    draft.place(&file).map_err(&cannot)
                })?;
            }
            (Some(file), None) => {
                let text = format!("{path} is there already");
                return Err(match read(&file, path) {
                    Ok(bytes) => Refused::Changed(text, Some(hash_of(&bytes))),
                    Err(_) => Refused::Exists(text),
                });
            }
            (None, Some(_)) => {
                let text = format!("{path} has been removed since it was read");
                return Err(Refused::Changed(text, None));
            }
            (None, None) => {
                let file = self.new_place(path)?;
                let draft = Draft::new(&file, text.as_bytes()).map_err(&cannot)?;
                claim(&file, path)?;
                if let Err(e) = draft.place(&file) {
                    let _ = fs::remove_file(&file);
                    return Err(cannot(e));
                }
            }
        }
        Ok(Written {
            path: path.to_string(),
            hash: hash_of(text.as_bytes()),
        })
    }

    pub fn remove(&self, path: &str, seen: &str) -> Result<()> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let file = self.existing(path)?;
        retry(|| {
            expect(&file, path, seen)?;
            fs::remove_file(&file).map_err(failed("remove", path))
        })
    }

    pub fn rename(&self, from: &str, to: &str, seen: &str) -> Result<Written> {
        let _changing = self.changing.lock().unwrap_or_else(PoisonError::into_inner);
        let old = self.existing(from)?;
        if self.find(to)?.is_some() {
            return Err(in_the_way(to));
        }
        expect(&old, from, seen)?;
        let new = self.new_place(to)?;
        // Where the system ignores case, the name can be taken by the file itself.
        let is_same =
            || matches!((old.canonicalize(), new.canonicalize()), (Ok(a), Ok(b)) if a == b);
        let claimed = match claim(&new, to) {
            Err(Refused::Exists(_)) if is_same() => false,
            claimed => claimed.map(|()| true)?,
        };
        let renamed = retry(|| {
            expect(&old, from, seen)?;
            fs::rename(&old, &new).map_err(failed("rename", from))
        });
        if let Err(refused) = renamed {
            if claimed {
                let _ = fs::remove_file(&new);
            }
            return Err(refused);
        }
        Ok(Written {
            path: to.to_string(),
            hash: seen.to_string(),
        })
    }

    /// Everything that `check` and `test` read, in the order of the paths.
    pub fn list(&self) -> Result<List> {
        let mut list = List::default();
        for name in ["machine.toml", "tags.toml", "src", "tests"] {
            let extension = match name {
                "src" => Some("st"),
                "tests" => Some("toml"),
                _ => None,
            };
            let file = self.root.join(name);
            match look(&self.root, name).map_err(failed("read", "the project folder"))? {
                // Only where the system ignores case, and then the compiler reads it.
                None if file.exists() => list.close(name, "its name is in another case"),
                None => {}
                Some(found) if found.is_symlink() => list.close(name, LINK),
                Some(found) => match extension {
                    Some(extension) if found.is_dir() => list.folder(&file, name, extension),
                    None if found.is_file() => list.file(&file, name),
                    Some(_) => list.close(name, "this is not a folder"),
                    None => list.close(name, "this is not a file"),
                },
            }
        }
        list.files.sort_by(|a, b| a.path.cmp(&b.path));
        list.closed.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(list)
    }
}

impl List {
    fn close(&mut self, path: &str, reason: &str) {
        self.closed.push(Closed {
            path: path.to_string(),
            reason: reason.to_string(),
        });
    }

    fn file(&mut self, file: &Path, path: &str) {
        let contents = read(file, path).and_then(|bytes| {
            let hash = hash_of(&bytes);
            Ok((text_of(bytes, path)?.len(), hash))
        });
        match contents {
            Ok((size, hash)) => self.files.push(Listed {
                path: path.to_string(),
                hash,
                size,
            }),
            Err(refused) => self.close(path, refused.text()),
        }
    }

    /// Adds what is in `folder`, which is called `name`.
    fn folder(&mut self, folder: &Path, name: &str, extension: &str) {
        let entries = fs::read_dir(folder).and_then(Iterator::collect::<io::Result<Vec<_>>>);
        let entries = match entries {
            Ok(entries) => entries,
            Err(e) => return self.close(name, &format!("cannot read: {e}")),
        };
        for entry in entries {
            let file_name = entry.file_name();
            let path = format!("{name}/{}", file_name.to_string_lossy());
            let file = entry.path();
            // Follows links, as the compiler does. It stops when that leads nowhere, because a
            // part of the program could have been there.
            let is_part = match fs::metadata(&file) {
                Ok(found) => found.is_dir() || has_extension(&path, extension),
                Err(_) => true,
            };
            if !is_part {
                continue;
            }
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(e) => {
                    self.close(&path, &format!("cannot read: {e}"));
                    continue;
                }
            };
            let named = match file_name.to_str() {
                Some(file_name) if path.len() <= MAX_PATH => check_name(file_name),
                Some(_) => Err("the path is too long"),
                None => Err("the name is not UTF-8"),
            };
            if let Err(reason) = named {
                self.close(&path, reason);
            } else if kind.is_symlink() {
                self.close(&path, LINK);
            } else if kind.is_dir() {
                self.folder(&file, &path, extension);
            } else if kind.is_file() {
                self.file(&file, &path);
            } else {
                self.close(&path, "this is not a file that can be read");
            }
        }
    }
}

#[cfg(test)]
mod tests;
