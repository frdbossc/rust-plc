//! Crash-safe retentive memory persistence (`RETAIN` variables) using
//! CRC32 verification, `fsync`, and atomic temp-file rename.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MAGIC: [u8; 4] = *b"RPLC";
const VERSION: u32 = 1;
const PAYLOAD_LEN: usize = 32; // u64 + u64 + f64 + u64
const TOTAL_LEN: usize = 4 + 4 + PAYLOAD_LEN + 4;

#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RetainData {
    pub total_parts_produced: u64,
    pub total_runtime_cycles: u64,
    pub heater_setpoint_c: f64,
    pub last_saved_unix_s: u64,
}

impl Default for RetainData {
    fn default() -> Self {
        Self {
            total_parts_produced: 0,
            total_runtime_cycles: 0,
            heater_setpoint_c: 85.0,
            last_saved_unix_s: 0,
        }
    }
}

/// Standard IEEE 802.3 CRC32 (matches zlib / Ethernet FCS).
pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

pub fn encode(data: &RetainData) -> [u8; TOTAL_LEN] {
    let mut buf = [0u8; TOTAL_LEN];
    buf[0..4].copy_from_slice(&MAGIC);
    buf[4..8].copy_from_slice(&VERSION.to_le_bytes());
    buf[8..16].copy_from_slice(&data.total_parts_produced.to_le_bytes());
    buf[16..24].copy_from_slice(&data.total_runtime_cycles.to_le_bytes());
    buf[24..32].copy_from_slice(&data.heater_setpoint_c.to_le_bytes());
    buf[32..40].copy_from_slice(&data.last_saved_unix_s.to_le_bytes());
    let checksum = crc32(&buf[0..40]);
    buf[40..44].copy_from_slice(&checksum.to_le_bytes());
    buf
}

pub fn decode(buf: &[u8]) -> Option<RetainData> {
    if buf.len() != TOTAL_LEN {
        return None;
    }
    if buf[0..4] != MAGIC {
        return None;
    }
    let version = u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]);
    if version != VERSION {
        return None;
    }
    let expected = u32::from_le_bytes([buf[40], buf[41], buf[42], buf[43]]);
    if crc32(&buf[0..40]) != expected {
        return None;
    }

    let setpoint = f64::from_le_bytes([
        buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
    ]);
    if !setpoint.is_finite() {
        return None;
    }

    Some(RetainData {
        total_parts_produced: u64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]),
        total_runtime_cycles: u64::from_le_bytes([
            buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
        ]),
        heater_setpoint_c: setpoint,
        last_saved_unix_s: u64::from_le_bytes([
            buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
        ]),
    })
}

/// Loads and CRC-verifies retentive state. Returns `None` if missing or corrupt.
pub fn load_verified(path: &Path) -> Option<RetainData> {
    let bytes = fs::read(path).ok()?;
    decode(&bytes)
}

/// Atomically persists retentive state (write temp -> fsync -> rename -> fsync dir).
pub fn save_atomic(path: &Path, data: &RetainData) -> io::Result<()> {
    let encoded = encode(data);
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let tmp_path = temp_sibling(path);
    {
        let mut f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp_path)?;
        f.write_all(&encoded)?;
        f.sync_all()?;
    }

    fs::rename(&tmp_path, path)?;

    if let Some(parent) = path.parent() {
        let dir_path = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        if let Ok(dir) = File::open(dir_path) {
            let _ = dir.sync_all();
        }
    }

    Ok(())
}

fn temp_sibling(path: &Path) -> PathBuf {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    PathBuf::from(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encode_decode_and_corruption_detection() {
        let original = RetainData {
            total_parts_produced: 42_123,
            total_runtime_cycles: 9_876_543,
            heater_setpoint_c: 112.5,
            last_saved_unix_s: 1_760_000_000,
        };
        let mut raw = encode(&original);
        assert_eq!(decode(&raw), Some(original));

        // Flip one bit -> CRC must reject.
        raw[10] ^= 0x01;
        assert_eq!(decode(&raw), None);
    }
}
