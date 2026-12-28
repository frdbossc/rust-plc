#![no_main]

use libfuzzer_sys::fuzz_target;
use plc_vm::artifact::FORMAT_VERSION;
use plc_vm::{crc32, Artifact, IoBytes, Machine, Symbols};

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }

    // 1. Raw bytes (magic, version, truncation, and CRC rejection).
    let _ = Artifact::decode(data);
    let _ = Symbols::decode(data);

    // 2. Valid PLCB header + CRC-32 so libFuzzer reaches structural decoding,
    //    bytecode verification, symbol/line/alarm checks, and VM execution.
    let mut framed = Vec::with_capacity(6 + data.len() + 4);
    framed.extend_from_slice(b"PLCB");
    framed.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
    framed.extend_from_slice(data);
    let crc = crc32(&framed);
    framed.extend_from_slice(&crc.to_le_bytes());

    if let Ok(artifact) = Artifact::decode(&framed) {
        let mut machine = Machine::new(artifact.program);
        let mut io = IoBytes::default();
        let _ = machine.scan(1_000_000, &mut io);
    }
});
