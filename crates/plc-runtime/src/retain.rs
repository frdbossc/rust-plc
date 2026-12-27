//! The file with the retained variables, version 2.
//!
//! Little-endian: `PLCR`, the version (2 bytes), `data_end` of the program that wrote it (4), its
//! program time (8), the length of its symbols (4) and the symbols as in a `.plcb` file, the bytes
//! of [`Symbols::retained`] one after the other, and a CRC-32 of everything before it (4).

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use plc_vm::v2::memory::MAX_MEMORY_LEN;
use plc_vm::v2::{crc32, plan, Artifact, ChangeReport, Filter, Machine, Symbols};

use crate::desk::Values;

const MAGIC: [u8; 4] = *b"PLCR";
const VERSION: u16 = 2;

/// What a file holds, checked.
struct Saved {
    symbols: Symbols,
    now_ns: i64,
    /// The memory of the program that wrote it, with 0 where nothing was retained.
    data: Vec<u8>,
}

fn encode(values: &Values) -> Vec<u8> {
    let symbols = values.artifact.symbols.encode();
    let mut out = Vec::from(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(values.data.len() as u32).to_le_bytes());
    out.extend_from_slice(&values.now_ns.to_le_bytes());
    out.extend_from_slice(&(symbols.len() as u32).to_le_bytes());
    out.extend_from_slice(&symbols);
    for piece in values.artifact.symbols.retained() {
        let bytes = values.data.get(piece.at as usize..);
        let bytes = bytes.and_then(|rest| rest.get(..piece.len as usize));
        out.extend_from_slice(bytes.unwrap_or_default());
    }
    out.extend_from_slice(&crc32(&out).to_le_bytes());
    out
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (head, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(*head)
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
        Some(VERSION) => {}
        Some(1) => {
            return Err(
                "is from a version of the PLC before the paths of variables, and can't \
                        be used any more"
                    .to_string(),
            );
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
    let mut body = body.get(MAGIC.len() + 2..)?;
    let data_end = u32::from_le_bytes(take(&mut body)?);
    let now_ns = i64::from_le_bytes(take(&mut body)?);
    let len = u32::from_le_bytes(take(&mut body)?) as usize;
    let (symbols, mut bytes) = body.split_at_checked(len)?;
    let symbols = Symbols::decode(symbols)?;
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
        symbols,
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
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut file = File::create(&tmp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&tmp, path)?;
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    // Makes the rename itself safe. Not every system can open a folder.
    if let Ok(dir) = File::open(parent) {
        let _ = dir.sync_all();
    }
    Ok(())
}

pub struct RetainFile {
    path: PathBuf,
    /// What the last save wrote, see [`without_clocks`].
    written: Vec<u8>,
    failing: bool,
}

impl RetainFile {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            written: Vec::new(),
            failing: false,
        }
    }

    /// Puts the saved values into `machine`, which runs the program of `artifact` and has not
    /// started yet. The rules are those of an online change (R-3.5.3). `None` when there is no
    /// file. The error text is for the user, and `machine` has its start values then.
    pub fn restore(
        &self,
        artifact: &Artifact,
        machine: &mut Machine,
    ) -> Result<Option<ChangeReport>, String> {
        let shown = self.path.display();
        let file = match fs::read(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot read {shown}: {e}")),
        };
        let saved = decode(&file).map_err(|e| format!("{shown} {e}"))?;
        let (plan, report) = plan(&saved.symbols, &artifact.symbols, Filter::Retained)
            .map_err(|e| format!("{shown}: {e}"))?;
        machine.restore(&saved.data, saved.now_ns, &plan);
        Ok(Some(report))
    }

    /// Saves the retained variables when they changed. Returns an error text only for the first
    /// failure in a row.
    pub fn save(&mut self, values: &Values) -> Result<(), String> {
        if values.artifact.symbols.retained().is_empty() {
            return Ok(());
        }
        let key = without_clocks(values);
        if key == self.written {
            return Ok(());
        }
        match replace(&self.path, &encode(values)) {
            Ok(()) => {
                self.written = key;
                self.failing = false;
                Ok(())
            }
            Err(e) => self.fail(format!("cannot write {}: {e}", self.path.display())),
        }
    }

    /// Notes that saving isn't possible. Gives the text back only for the first failure in a row.
    pub fn fail(&mut self, text: String) -> Result<(), String> {
        match std::mem::replace(&mut self.failing, true) {
            false => Err(text),
            true => Ok(()),
        }
    }
}
