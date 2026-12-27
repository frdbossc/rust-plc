use std::sync::atomic::{AtomicU32, Ordering};

use plc_vm::VarType;

use super::*;

/// An empty folder that is removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("plc-retain-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("retain.bin")
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn artifact(source: &str) -> Artifact {
    plc_lang::compile(source).unwrap()
}

const SOURCE: &str = "VAR RETAIN Count : INT; Level : REAL; On : BOOL; END_VAR
                      VAR Other : INT; END_VAR";

fn state(artifact: &Artifact, values: &[(&str, Value)]) -> VmState {
    let mut vm = VmState::new();
    for (name, value) in values {
        let symbol = artifact.find(name).unwrap();
        vm.write(symbol.ty, symbol.index, *value).unwrap();
    }
    vm
}

fn saved(folder: &Folder) -> Artifact {
    let artifact = artifact(SOURCE);
    let vm = state(
        &artifact,
        &[
            ("Count", Value::Int(-42)),
            ("Level", Value::Real(0.1)),
            ("On", Value::Bool(true)),
            ("Other", Value::Int(7)),
        ],
    );
    let mut file = RetainFile::new(folder.file());
    file.save(&artifact, &vm.vars()).unwrap();
    artifact
}

fn read(artifact: &Artifact, vm: &VmState, name: &str) -> Value {
    let symbol = artifact.find(name).unwrap();
    vm.read(symbol.ty, symbol.index).unwrap()
}

#[test]
fn values_come_back_by_name_and_type() {
    let folder = Folder::new();
    saved(&folder);
    // Another order, another case, one other type, one no longer retained, one new.
    let changed = artifact(
        "VAR RETAIN New : INT; COUNT : INT; Level : INT; END_VAR
         VAR On : BOOL; END_VAR",
    );
    let mut vm = VmState::new();
    let restored = RetainFile::new(folder.file())
        .restore(&changed, &mut vm)
        .unwrap();
    assert_eq!(restored, 1);
    assert_eq!(read(&changed, &vm, "Count"), Value::Int(-42));
    assert_eq!(read(&changed, &vm, "Level"), Value::Int(0));
    assert_eq!(read(&changed, &vm, "On"), Value::Bool(false));
    assert_eq!(read(&changed, &vm, "New"), Value::Int(0));
}

#[test]
fn only_retained_variables_are_saved() {
    let folder = Folder::new();
    let artifact = saved(&folder);
    let mut vm = VmState::new();
    let file = RetainFile::new(folder.file());
    assert_eq!(file.restore(&artifact, &mut vm), Ok(3));
    assert_eq!(read(&artifact, &vm, "Level"), Value::Real(0.1));
    assert_eq!(read(&artifact, &vm, "On"), Value::Bool(true));
    assert_eq!(read(&artifact, &vm, "Other"), Value::Int(0));
}

#[test]
fn any_damage_is_found_and_nothing_is_restored() {
    let folder = Folder::new();
    let artifact = saved(&folder);
    let good = fs::read(folder.file()).unwrap();
    let check = |bytes: &[u8]| {
        fs::write(folder.file(), bytes).unwrap();
        let mut vm = VmState::new();
        let result = RetainFile::new(folder.file()).restore(&artifact, &mut vm);
        assert!(result.unwrap_err().ends_with("is damaged"));
        assert_eq!(vm.vars(), VarImage::new());
    };
    for i in 0..good.len() {
        let mut bad = good.clone();
        bad[i] ^= 0x10;
        check(&bad);
        check(&good[..i]);
    }
    // A right checksum does not make up for a wrong content.
    let body = good.len() - 4;
    for (i, value) in [(4, 9), (6, 200), (10, 3), (11, 255)] {
        let mut bad = good[..body].to_vec();
        bad[i] = value;
        bad.extend_from_slice(&crc32(&bad).to_le_bytes());
        check(&bad);
    }
}

#[test]
fn a_missing_file_is_normal() {
    let folder = Folder::new();
    let file = RetainFile::new(folder.file());
    let restored = file.restore(&artifact(SOURCE), &mut VmState::new());
    assert_eq!(restored, Ok(0));
}

#[test]
fn nothing_is_written_without_a_change_or_without_retained_variables() {
    let folder = Folder::new();
    let artifact_with = artifact(SOURCE);
    let mut file = RetainFile::new(folder.file());
    let vm = VmState::new();
    file.save(&artifact_with, &vm.vars()).unwrap();
    fs::remove_file(folder.file()).unwrap();
    file.save(&artifact_with, &vm.vars()).unwrap();
    assert!(!folder.file().exists());

    let changed = state(&artifact_with, &[("Count", Value::Int(1))]);
    file.save(&artifact_with, &changed.vars()).unwrap();
    assert!(folder.file().exists());

    let other = folder.0.join("other.bin");
    let without = artifact("VAR A : INT; END_VAR");
    RetainFile::new(other.clone())
        .save(&without, &vm.vars())
        .unwrap();
    assert!(!other.exists());
}

#[test]
fn a_failing_disk_is_reported_once() {
    let folder = Folder::new();
    let missing = folder.0.join("missing");
    let mut file = RetainFile::new(missing.join("retain.bin"));
    let artifact = artifact(SOURCE);
    let vars = VmState::new().vars();
    assert!(file.save(&artifact, &vars).is_err());
    assert!(file.save(&artifact, &vars).is_ok());
    fs::create_dir(&missing).unwrap();
    assert!(file.save(&artifact, &vars).is_ok());
    assert!(missing.join("retain.bin").exists());
}

#[test]
fn crc32_is_the_standard_one() {
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
}

#[test]
fn a_nan_survives() {
    let artifact = artifact("VAR RETAIN Level : REAL; END_VAR");
    let vm = state(&artifact, &[("Level", Value::Real(f64::NAN))]);
    let values = decode(&encode(&artifact, &vm.vars())).unwrap();
    assert!(matches!(values[0].1, Value::Real(v) if v.is_nan()));
    assert_eq!(artifact.symbols[0].ty, VarType::Real);
}
