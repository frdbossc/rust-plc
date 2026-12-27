//! Loading project folders from disk.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use plc_project::Project;

/// A temporary project folder that is removed on drop.
struct Folder(PathBuf);

impl Folder {
    fn new(files: &[(&str, &[u8])]) -> Folder {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("plc-project-{}-{n}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (name, content) in files {
            fs::write(dir.join(name), content).unwrap();
        }
        Folder(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn error(&self) -> String {
        Project::load(&self.0).unwrap_err().to_string()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const MACHINE: &[u8] = b"[plc]\nname = \"P\"\n";
const SOURCE: &[u8] = b"PROGRAM Main\nEND_PROGRAM\n";
const TAGS: &[u8] = b"[[tags]]\nname = \"A\"\ntype = \"BOOL\"\n";

#[test]
fn loads_a_full_folder() {
    let folder = Folder::new(&[
        ("machine.toml", MACHINE),
        ("main.st", SOURCE),
        ("tags.toml", TAGS),
    ]);
    let project = Project::load(folder.path()).unwrap();
    assert_eq!(project.root, folder.path());
    assert_eq!(project.config.plc.name, "P");
    assert_eq!(project.tags.len(), 1);
    assert_eq!(project.source().unwrap().as_bytes(), SOURCE);
    assert_eq!(
        project.artifact_path(),
        folder.path().join("build").join("program.plcb")
    );
}

#[test]
fn tags_file_is_optional() {
    let folder = Folder::new(&[("machine.toml", MACHINE), ("main.st", SOURCE)]);
    assert!(Project::load(folder.path()).unwrap().tags.is_empty());
}

#[test]
fn machine_and_source_are_required() {
    let folder = Folder::new(&[("main.st", SOURCE)]);
    assert_eq!(folder.error(), "machine.toml: file not found");
    let folder = Folder::new(&[("machine.toml", MACHINE)]);
    assert_eq!(folder.error(), "main.st: file not found");
}

#[test]
fn source_reports_a_removed_file() {
    let folder = Folder::new(&[("machine.toml", MACHINE), ("main.st", SOURCE)]);
    let project = Project::load(folder.path()).unwrap();
    fs::remove_file(folder.path().join("main.st")).unwrap();
    assert_eq!(
        project.source().unwrap_err().to_string(),
        "main.st: file not found"
    );
}

#[test]
fn unreadable_files_are_errors() {
    let not_utf8: &[u8] = &[0xff, 0xfe, 0x00];
    let folder = Folder::new(&[("machine.toml", not_utf8), ("main.st", SOURCE)]);
    assert!(folder.error().starts_with("machine.toml: cannot read: "));
    let folder = Folder::new(&[
        ("machine.toml", MACHINE),
        ("main.st", SOURCE),
        ("tags.toml", not_utf8),
    ]);
    assert!(folder.error().starts_with("tags.toml: cannot read: "));
}

#[test]
fn errors_in_files_reach_the_caller() {
    let folder = Folder::new(&[
        ("machine.toml", MACHINE),
        ("main.st", SOURCE),
        ("tags.toml", b"[[tags]]\nname = \"\"\ntype = \"BOOL\"\n"),
    ]);
    assert_eq!(folder.error(), "tags.toml:2: tag name is empty");
}
