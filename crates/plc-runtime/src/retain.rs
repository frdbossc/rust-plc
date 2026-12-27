//! The file with the retained variables.
//!
//! Little-endian: magic `PLCR`, format version (2), number of values (4), the values, CRC-32 of
//! everything before it (4). One value: type (1), name length (1), name, value (8, a REAL as its
//! bits).

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use plc_vm::{Artifact, Value, VarImage, VmState};

const MAGIC: [u8; 4] = *b"PLCR";
const VERSION: u16 = 1;

/// CRC-32 as in Ethernet and zlib.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn encode(artifact: &Artifact, vars: &VarImage) -> Vec<u8> {
    let mut values = Vec::new();
    let mut count: u32 = 0;
    for symbol in artifact.symbols.iter().filter(|s| s.retain) {
        let Some(value) = vars.read(symbol.ty, symbol.index) else {
            continue;
        };
        let (ty, bits) = match value {
            Value::Bool(v) => (0, u64::from(v)),
            Value::Int(v) => (1, i64::from(v) as u64),
            Value::Real(v) => (2, v.to_bits()),
        };
        // `plc_vm::MAX_SYMBOL_NAME` keeps names below 256 bytes.
        values.extend_from_slice(&[ty, symbol.name.len() as u8]);
        values.extend_from_slice(symbol.name.as_bytes());
        values.extend_from_slice(&bits.to_le_bytes());
        count += 1;
    }
    let mut out = Vec::from(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&values);
    out.extend_from_slice(&crc32(&out).to_le_bytes());
    out
}

fn take<const N: usize>(bytes: &mut &[u8]) -> Option<[u8; N]> {
    let (head, rest) = bytes.split_first_chunk()?;
    *bytes = rest;
    Some(*head)
}

/// `None` when the file is damaged or not ours.
fn decode(bytes: &[u8]) -> Option<Vec<(String, Value)>> {
    let (mut body, crc) = bytes.split_last_chunk()?;
    if crc32(body) != u32::from_le_bytes(*crc)
        || take(&mut body)? != MAGIC
        || u16::from_le_bytes(take(&mut body)?) != VERSION
    {
        return None;
    }
    let count = u32::from_le_bytes(take(&mut body)?);
    let mut values = Vec::new();
    for _ in 0..count {
        let [ty, name_len] = take(&mut body)?;
        let (name, rest) = body.split_at_checked(usize::from(name_len))?;
        body = rest;
        let bits = u64::from_le_bytes(take(&mut body)?);
        let value = match ty {
            0 => Value::Bool(bits != 0),
            1 => Value::Int(bits as i32),
            2 => Value::Real(f64::from_bits(bits)),
            _ => return None,
        };
        values.push((String::from_utf8(name.to_vec()).ok()?, value));
    }
    body.is_empty().then_some(values)
}

/// Writes through a temporary file, so there is always one complete file.
pub(crate) fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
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
    /// What the last save wrote.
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

    /// Puts the saved values into `vm`, for retained variables with the same name and type.
    /// Returns how many. A missing file is not an error; the error text is for the user.
    pub fn restore(&self, artifact: &Artifact, vm: &mut VmState) -> Result<usize, String> {
        let shown = self.path.display();
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(format!("cannot read {shown}: {e}")),
        };
        let values = decode(&bytes).ok_or_else(|| format!("{shown} is damaged"))?;
        let mut restored = 0;
        for (name, value) in values {
            let symbol = artifact.find(&name).filter(|s| s.retain);
            if symbol.is_some_and(|s| vm.write(s.ty, s.index, value).is_ok()) {
                restored += 1;
            }
        }
        Ok(restored)
    }

    /// Saves the retained variables when they changed. Returns an error text only for the first
    /// failure in a row.
    pub fn save(&mut self, artifact: &Artifact, vars: &VarImage) -> Result<(), String> {
        if !artifact.symbols.iter().any(|s| s.retain) {
            return Ok(());
        }
        let bytes = encode(artifact, vars);
        if bytes == self.written {
            return Ok(());
        }
        let result = replace(&self.path, &bytes);
        let was_failing = std::mem::replace(&mut self.failing, result.is_err());
        match result {
            Ok(()) => self.written = bytes,
            Err(e) if !was_failing => {
                return Err(format!("cannot write {}: {e}", self.path.display()));
            }
            Err(_) => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
