//! The file with the retained variables, version 4.
//!
//! Little-endian: `PLCR`, the version (2 bytes), the name of the project with its length in front
//! (2), `data_end` of the program that wrote it (4), its program time (8), the length of its
//! symbols (4) and the symbols as in a `.plcb` file, the bytes of [`Symbols::retained`] one after
//! the other, and a CRC-32 of everything before it (4).
//!
//! A value in the file is only overwritten by a newer one of the same variable. When that isn't
//! so, because the file can't be used or the program doesn't have the variable any more, the file
//! is kept under another name first.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use plc_vm::memory::MAX_MEMORY_LEN;
use plc_vm::{crc32, plan, Artifact, ChangeReport, Filter, Kind, Machine, Symbols, TypeDef};

use crate::desk::Values;
use crate::events::Severity;

const MAGIC: [u8; 4] = *b"PLCR";
const VERSION: u16 = 4;
/// The last version without references. It has no list of the types with a number.
const WITHOUT_LINKS: u16 = 3;
/// The program time changes in every scan. That alone is a reason to write only this often, and
/// at the end.
const TIME_INTERVAL: Duration = Duration::from_secs(60);
/// Files that are kept under another name.
const KEPT_FILES: usize = 5;
/// Names of variables in one event.
const NAMES_IN_LOG: usize = 5;

/// What a file holds, checked.
struct Saved {
    project: String,
    symbols: Arc<Symbols>,
    now_ns: i64,
    /// The memory of the program that wrote it, with 0 where nothing was retained.
    data: Vec<u8>,
}

/// The file and its CRC.
fn encode(project: &str, values: &Values) -> (Vec<u8>, u32) {
    let symbols = values.artifact.symbols.encode();
    let mut out = Vec::from(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    let project = &project.as_bytes()[..project.len().min(u16::MAX.into())];
    out.extend_from_slice(&(project.len() as u16).to_le_bytes());
    out.extend_from_slice(project);
    out.extend_from_slice(&(values.data.len() as u32).to_le_bytes());
    out.extend_from_slice(&values.now_ns.to_le_bytes());
    out.extend_from_slice(&(symbols.len() as u32).to_le_bytes());
    out.extend_from_slice(&symbols);
    for piece in values.artifact.symbols.retained() {
        let bytes = values.data.get(piece.at as usize..);
        let bytes = bytes.and_then(|rest| rest.get(..piece.len as usize));
        out.extend_from_slice(bytes.unwrap_or_default());
    }
    let crc = crc32(&out);
    out.extend_from_slice(&crc.to_le_bytes());
    (out, crc)
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (head, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(*head)
}

/// Checks whether `file` is a well-formed, CRC-verified retain snapshot (`PLCR` v3 or v4).
pub fn check_bytes(file: &[u8]) -> Result<(), String> {
    decode(file).map(|_| ())
}

/// The error is the end of a sentence that starts with the name of the file.
fn decode(file: &[u8]) -> Result<Saved, String> {
    let damaged = || "is damaged".to_string();
    let mut head = file;
    if take(&mut head) != Some(MAGIC) {
        return Err(damaged());
    }
    // Before the CRC, so that an older file gets the right message.
    match take(&mut head).map(u16::from_le_bytes) {
        Some(VERSION | WITHOUT_LINKS) => {}
        Some(1 | 2) => {
            let text = "is from an older version of the PLC, and can't be used any more";
            return Err(text.to_string());
        }
        Some(other) => return Err(format!("has version {other}, which this PLC doesn't know")),
        None => return Err(damaged()),
    }
    read(file).ok_or_else(damaged)
}

fn read(file: &[u8]) -> Option<Saved> {
    let (body, crc) = file.split_last_chunk()?;
    if crc32(body) != u32::from_le_bytes(*crc) {
        return None;
    }
    let mut body = body.get(MAGIC.len()..)?;
    let version = u16::from_le_bytes(take(&mut body)?);
    let len = u16::from_le_bytes(take(&mut body)?);
    let (project, mut body) = body.split_at_checked(len.into())?;
    let project = String::from_utf8_lossy(project).into_owned();
    let data_end = u32::from_le_bytes(take(&mut body)?);
    let now_ns = i64::from_le_bytes(take(&mut body)?);
    let len = u32::from_le_bytes(take(&mut body)?) as usize;
    let (symbols, mut bytes) = body.split_at_checked(len)?;
    let symbols = match version {
        WITHOUT_LINKS => Symbols::decode(&[symbols, &0u32.to_le_bytes()].concat())?,
        _ => Symbols::decode(symbols)?,
    };
    if data_end > MAX_MEMORY_LEN || now_ns < 0 || symbols.check(data_end).is_err() {
        return None;
    }
    let mut data = vec![0; data_end as usize];
    for piece in symbols.retained() {
        let (value, rest) = bytes.split_at_checked(piece.len as usize)?;
        bytes = rest;
        let place = data.get_mut(piece.at as usize..)?;
        place.get_mut(..value.len())?.copy_from_slice(value);
    }
    bytes.is_empty().then_some(Saved {
        project,
        symbols: Arc::new(symbols),
        now_ns,
        data,
    })
}

/// What decides whether there is something new to save: everything except the times that change
/// in every scan.
fn without_clocks(values: &Values) -> Vec<u8> {
    let mut key = values.artifact.symbols.encode();
    let pieces = values.artifact.symbols.retained().into_iter();
    for piece in pieces.filter(|piece| !piece.clock) {
        let bytes = values.data.get(piece.at as usize..);
        let bytes = bytes.and_then(|rest| rest.get(..piece.len as usize));
        key.extend_from_slice(bytes.unwrap_or_default());
    }
    key
}

/// Writes through a temporary file, so there is always one complete file.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = with_end(path, ".tmp");
    let written = File::create(&tmp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    if let Err(e) = written.and_then(|()| fs::rename(&tmp, path)) {
        // A part of a file helps nobody, and the disk may be full.
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // Makes the rename itself safe. Not every system can open a folder.
    if let Ok(dir) = File::open(folder_of(path)) {
        let _ = dir.sync_all();
    }
    Ok(())
}

fn with_end(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(end);
    PathBuf::from(name)
}

fn folder_of(path: &Path) -> &Path {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    }
}

/// Files with the names that [`keep`] gives, from old to new.
fn kept_files(path: &Path) -> Vec<(u64, PathBuf)> {
    let start = with_end(path, ".kept-");
    let Some(start) = start.file_name().and_then(|name| name.to_str()) else {
        return Vec::new();
    };
    let files = fs::read_dir(folder_of(path))
        .into_iter()
        .flatten()
        .flatten();
    let number = |name: &str| name.strip_prefix(start)?.parse().ok();
    let mut kept: Vec<(u64, PathBuf)> = files
        .filter_map(|file| Some((number(file.file_name().to_str()?)?, file.path())))
        .collect();
    kept.sort();
    kept
}

/// Gives the file a second name, so that it stays when the first one is overwritten. The number
/// in it is the time in seconds since 1970. `None` when there is no file. The second part are the
/// older files that had to go.
fn keep(path: &Path) -> io::Result<Option<(PathBuf, Vec<PathBuf>)>> {
    let facts = |path: &Path| {
        let facts = fs::metadata(path)?;
        Ok::<_, io::Error>((facts.len(), facts.modified()?))
    };
    let file = match facts(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        facts => facts?,
    };
    let mut kept = kept_files(path);
    // Such as after a start that ended before anything was saved.
    if let Some((_, newest)) = kept.last() {
        if facts(newest).is_ok_and(|facts| facts == file) {
            return Ok(Some((newest.clone(), Vec::new())));
        }
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let after = kept
        .last()
        .map_or(0, |(number, _)| number.saturating_add(1));
    let number = now.map_or(0, |time| time.as_secs()).max(after);
    let name = with_end(path, &format!(".kept-{number}"));
    fs::hard_link(path, &name)
        // Not every file system has links, and not every file may be read.
        .or_else(|_| fs::copy(path, &name).map(drop))
        .or_else(|_| fs::rename(path, &name))?;
    kept.push((number, name.clone()));
    let old = kept.into_iter().rev().skip(KEPT_FILES);
    let gone = old
        .map(|(_, old)| old)
        .filter(|old| fs::remove_file(old).is_ok())
        .collect();
    Ok(Some((name, gone)))
}

/// `3 variables (Main.a, Main.b, Main.c)`, with the first names only.
fn named<'a>(count: usize, what: &str, names: impl Iterator<Item = &'a String>) -> String {
    let mut shown: Vec<_> = names.take(NAMES_IN_LOG).map(String::as_str).collect();
    if count > shown.len() {
        shown.push("...");
    }
    match count {
        0 => format!("0 {what}"),
        _ => format!("{count} {what} ({})", shown.join(", ")),
    }
}

/// When a program has no retained variable any more, a report only has the name of the PROGRAM.
/// This gives what was retained in it: `Main.pump`, and not each of its members.
fn with_names(symbols: &Symbols, path: String) -> Vec<String> {
    let ty = symbols.find(&path).and_then(|leaf| symbols.get(leaf.ty));
    let is_program = matches!(
        ty,
        Some(TypeDef::Structure {
            kind: Kind::Program,
            ..
        })
    );
    if !is_program {
        return vec![path];
    }
    let inside = symbols.leaves(&path).filter(|(_, leaf)| leaf.flags.retain);
    let short = |path: String| {
        let end = path.match_indices(['.', '[']).nth(1);
        end.map_or(path.as_str(), |(at, _)| &path[..at]).to_string()
    };
    let mut names: Vec<_> = inside.map(|(path, _)| short(path)).collect();
    names.dedup();
    names
}

/// When something is saved.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Occasion {
    /// Now and then, while the PLC runs.
    Often,
    /// The PLC stops, or gets another program. Nobody may come back later.
    Last,
}

/// What a start or a save has to tell, for the events. `is_failed`: the values are only in the
/// PLC.
#[derive(Debug, Default, PartialEq)]
pub struct Told {
    pub is_failed: bool,
    pub events: Vec<(Severity, String)>,
}

impl Told {
    fn warn(&mut self, text: String) {
        self.events.push((Severity::Warn, text));
    }
}

/// Values that were written.
struct Written {
    /// See [`without_clocks`].
    key: Vec<u8>,
    /// Of the whole file, so with all times.
    crc: u32,
    at: Instant,
}

pub struct RetainFile {
    path: PathBuf,
    project: String,
    /// The variables whose values are in the file. `None` when there is no file.
    in_file: Option<Arc<Symbols>>,
    /// The file has something that would be lost, and has only one name.
    must_keep: bool,
    /// The program that was looked at last.
    seen: Option<Arc<Symbols>>,
    written: Option<Written>,
    is_failing: bool,
}

impl RetainFile {
    pub fn new(path: PathBuf, project: String) -> Self {
        Self {
            path,
            project,
            in_file: None,
            must_keep: false,
            seen: None,
            written: None,
            is_failing: false,
        }
    }

    /// Puts the saved values into `machine`, which runs the program of `artifact` and has not
    /// started yet. The rules are those of an online change (R-3.5.3). The report is `None` when
    /// there is no file, or none that can be used. `machine` has its start values then.
    pub fn restore(
        &mut self,
        artifact: &Artifact,
        machine: &mut Machine,
    ) -> (Option<ChangeReport>, Told) {
        let mut told = Told::default();
        let shown = self.path.display().to_string();
        let saved = match fs::read(&self.path) {
            Ok(file) => decode(&file).map_err(|e| format!("{shown} {e}")),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (None, told),
            Err(e) => Err(format!("cannot read {shown}: {e}")),
        };
        let result = saved.and_then(|saved| {
            let (mut plan, mut report) = plan(&saved.symbols, &artifact.symbols, Filter::Retained)
                .map_err(|e| format!("{shown}: {e}"))?;
            machine.restore(&saved.data, saved.now_ns, &mut plan);
            report.cleared = plan.links.cleared_paths();
            Ok((saved, report))
        });
        self.seen = Some(Arc::clone(&artifact.symbols));
        let report = match result {
            Err(e) => {
                self.must_keep = true;
                let kept = self.keep_now();
                told.warn(format!(
                    "{e}. Retained variables have their start value. {kept}"
                ));
                None
            }
            Ok((saved, report)) => {
                self.in_file = Some(saved.symbols);
                let is_other = saved.project != self.project;
                let is_complete = report.lost.is_empty()
                    && report.retyped.is_empty()
                    && report.cleared.is_empty();
                self.must_keep = is_other || !is_complete;
                let mut text = format!("Retained variables: {}", summary(&report));
                if self.must_keep {
                    text = format!("{text}. {}", self.keep_now());
                }
                if is_other {
                    text = format!(
                        "{shown} is from the project {:?}, and this is {:?}. {text}",
                        saved.project, self.project
                    );
                }
                let is_good = is_complete && !is_other;
                let severity = if is_good {
                    Severity::Info
                } else {
                    Severity::Warn
                };
                told.events.push((severity, text));
                Some(report)
            }
        };
        (report, told)
    }

    /// A sentence about what became of it. When it fails, the next save tries it again.
    fn keep_now(&mut self) -> String {
        match keep(&self.path) {
            Ok(kept) => {
                self.must_keep = false;
                match kept {
                    Some((name, gone)) => {
                        let mut text = format!("The file is kept as {}", name.display());
                        for old in gone {
                            text += &format!(", and {} is deleted", old.display());
                        }
                        text
                    }
                    None => "There is no file to keep".to_string(),
                }
            }
            Err(e) => format!(
                "The file can't be kept under another name ({e}). Nothing is saved before that works"
            ),
        }
    }

    /// To be called with the program that runs. Keeps the file when this one has fewer retained
    /// variables, and tells it.
    pub fn look_at_program(&mut self, symbols: &Arc<Symbols>) -> Told {
        let mut told = Told::default();
        if self.seen.as_ref().is_some_and(|seen| seen == symbols) {
            return told;
        }
        self.seen = Some(Arc::clone(symbols));
        let Some(in_file) = self.in_file.as_ref().filter(|old| *old != symbols) else {
            return told;
        };
        // Without a limit on the ranges this doesn't fail.
        let Ok((_, report)) = plan(in_file, symbols, Filter::Retained) else {
            return told;
        };
        let retyped = report.retyped.into_iter().map(|variable| variable.path);
        let gone = report.lost.into_iter().chain(retyped);
        let gone: Vec<_> = gone.flat_map(|path| with_names(in_file, path)).collect();
        if !gone.is_empty() {
            self.must_keep = true;
            let kept = self.keep_now();
            let what = if gone.len() == 1 {
                "variable"
            } else {
                "variables"
            };
            told.warn(format!(
                "No longer retained, or of another type: {}. The last saved values are in the \
                 file. {kept}",
                named(gone.len(), what, gone.iter())
            ));
        }
        told
    }

    /// Saves the retained variables when there is something new. See [`TIME_INTERVAL`] for what
    /// that is. A failure is told when it is the first one in a row, or on the last occasion.
    pub fn save(&mut self, values: &Values, occasion: Occasion, now: Instant) -> Told {
        let symbols = &values.artifact.symbols;
        let mut told = self.look_at_program(symbols);
        if symbols.retained().is_empty() {
            return told;
        }
        let key = without_clocks(values);
        let (file, crc) = encode(&self.project, values);
        if let Some(written) = &self.written {
            let is_time = occasion == Occasion::Last
                || now.saturating_duration_since(written.at) >= TIME_INTERVAL;
            if written.key == key && (written.crc == crc || !is_time) {
                return told;
            }
        }
        let result = match self.must_keep {
            true => match self.keep_now() {
                text if self.must_keep => Err(text),
                _ => Ok(()),
            },
            false => Ok(()),
        };
        let shown = self.path.display();
        let result = result.and_then(|()| {
            replace(&self.path, &file).map_err(|e| format!("cannot write {shown}: {e}"))
        });
        match result {
            Ok(()) => {
                if self.is_failing {
                    let text = format!("The retained variables are saved again in {shown}");
                    told.events.push((Severity::Info, text));
                }
                self.is_failing = false;
                self.in_file = Some(Arc::clone(symbols));
                self.written = Some(Written { key, crc, at: now });
            }
            Err(e) => self.fail(&e, occasion, &mut told),
        }
        told
    }

    /// The values could not be read or written.
    pub fn fail(&mut self, error: &str, occasion: Occasion, told: &mut Told) {
        told.is_failed = true;
        let is_new = !std::mem::replace(&mut self.is_failing, true);
        if is_new || occasion == Occasion::Last {
            told.warn(format!("The retained variables are not saved: {error}"));
        }
    }
}

/// For the log: `12 values kept, 1 new (Main.Speed), 0 lost, 0 with another type`.
pub fn summary(report: &ChangeReport) -> String {
    let retyped = report.retyped.iter().map(|variable| &variable.path);
    let values = if report.kept == 1 { "value" } else { "values" };
    // Hardly any program has them.
    let cleared = match report.cleared.len() {
        0 => String::new(),
        count => format!(", {}", named(count, "NULL now", report.cleared.iter())),
    };
    format!(
        "{} {values} kept, {}, {}, {}{cleared}",
        report.kept,
        named(report.new.len(), "new", report.new.iter()),
        named(report.lost.len(), "lost", report.lost.iter()),
        named(report.retyped.len(), "with another type", retyped),
    )
}
