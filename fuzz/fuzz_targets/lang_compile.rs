#![no_main]

use libfuzzer_sys::fuzz_target;
use plc_lang::{compile, parse, FileId, Limits, SourceFile};

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }

    if let Ok(text) = std::str::from_utf8(data) {
        let _ = parse(FileId(0), text);
    }

    let files = [SourceFile {
        path: "src/main.st".to_string(),
        text: data.to_vec(),
    }];
    let limits = Limits {
        memory: 64 * 1024,
        steps_per_scan: 10_000,
        ..Limits::default()
    };
    let _ = compile(&files, &limits);
});