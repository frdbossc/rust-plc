#![no_main]

use std::sync::OnceLock;

use libfuzzer_sys::fuzz_target;
use plc_lang::{compile, Limits, SourceFile};
use plc_testing::scenario;
use plc_vm::Artifact;

fn seed_artifact() -> &'static Artifact {
    static ARTIFACT: OnceLock<Artifact> = OnceLock::new();
    ARTIFACT.get_or_init(|| {
        let src = b"PROGRAM Main\nVAR\n    x : INT := 0;\n    flag : BOOL := FALSE;\n    r : REAL := 0.0;\nEND_VAR\n    %QX0.0 := %IX0.0 OR flag;\nEND_PROGRAM\n";
        let files = [SourceFile {
            path: "src/main.st".to_string(),
            text: src.to_vec(),
        }];
        compile(&files, &Limits::default())
            .artifact
            .expect("seed program must compile")
    })
}

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let _ = scenario::parse("tests/fuzz.toml", text, seed_artifact());
});
