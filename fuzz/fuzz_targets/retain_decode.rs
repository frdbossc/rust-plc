#![no_main]

use libfuzzer_sys::fuzz_target;
use plc_runtime::retain;
use plc_vm::crc32;

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }

    // 1. Raw bytes (tests magic, version, short slices, and CRC rejection).
    let _ = retain::check_bytes(data);

    // 2. Framed with valid PLCR v3 header + CRC-32 so libFuzzer reaches payload parsing.
    let mut framed = Vec::with_capacity(6 + data.len() + 4);
    framed.extend_from_slice(b"PLCR");
    framed.extend_from_slice(&3u16.to_le_bytes());
    framed.extend_from_slice(data);
    let crc = crc32(&framed);
    framed.extend_from_slice(&crc.to_le_bytes());
    let _ = retain::check_bytes(&framed);
});
