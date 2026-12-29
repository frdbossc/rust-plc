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
const TAGS: &[u8] = b"[[tags]]\nname = \"A\"\ntype = \"BOOL\"\n";

#[test]
fn loads_a_full_folder() {
    let folder = Folder::new(&[("machine.toml", MACHINE), ("tags.toml", TAGS)]);
    let project = Project::load(folder.path()).unwrap();
    assert_eq!(project.root, folder.path());
    assert_eq!(project.config.plc.name, "P");
    assert_eq!(project.tags.len(), 1);
    assert_eq!(
        project.artifact_path(),
        folder.path().join("build").join("program.plcb")
    );
}

#[test]
fn tags_file_is_optional() {
    let folder = Folder::new(&[("machine.toml", MACHINE)]);
    assert!(Project::load(folder.path()).unwrap().tags.is_empty());
}

#[test]
fn only_machine_toml_is_required() {
    let folder = Folder::new(&[]);
    assert_eq!(folder.error(), "machine.toml: file not found");
    let folder = Folder::new(&[("machine.toml", MACHINE)]);
    assert!(
        Project::load(folder.path()).is_ok(),
        "the program comes later"
    );
}

#[test]
fn unreadable_files_are_errors() {
    let not_utf8: &[u8] = &[0xff, 0xfe, 0x00];
    let folder = Folder::new(&[("machine.toml", not_utf8)]);
    assert!(folder.error().starts_with("machine.toml: cannot read: "));
    let folder = Folder::new(&[("machine.toml", MACHINE), ("tags.toml", not_utf8)]);
    assert!(folder.error().starts_with("tags.toml: cannot read: "));
}

/// Reading a pipe would never end. A folder is no file either, and every system has those.
#[test]
fn only_a_file_is_read() {
    for name in ["machine.toml", "tags.toml"] {
        let folder = Folder::new(&[("machine.toml", MACHINE)]);
        let path = folder.path().join(name);
        let _ = fs::remove_file(&path);
        fs::create_dir(&path).unwrap();
        let expected = format!("{name}: cannot read: this is not a file that can be read");
        assert_eq!(folder.error(), expected);
        #[cfg(unix)]
        {
            fs::remove_dir(&path).unwrap();
            let made = std::process::Command::new("mkfifo").arg(&path).status();
            assert!(made.unwrap().success());
            assert_eq!(folder.error(), expected);
        }
    }
}

#[test]
fn errors_in_files_reach_the_caller() {
    let folder = Folder::new(&[
        ("machine.toml", MACHINE),
        ("tags.toml", b"[[tags]]\nname = \"\"\ntype = \"BOOL\"\n"),
    ]);
    assert_eq!(folder.error(), "tags.toml:2: tag name is empty");
}

#[test]
fn loads_a_project_with_tasks() {
    let machine =
        b"[plc]\nname = \"P\"\n[[tasks]]\nname = \"t\"\nevery_ms = 100\nprograms = [\"Main\"]\n";
    let folder = Folder::new(&[("machine.toml", machine)]);
    let project = Project::load(folder.path()).unwrap();
    assert_eq!(project.config.tasks.len(), 1);
    assert_eq!(project.config.tasks[0].name, "t");
    assert_eq!(project.config.tasks[0].every_scans, 100);
    assert_eq!(project.config.tasks[0].programs.len(), 1);
    assert_eq!(project.config.tasks[0].programs[0].name, "Main");
}
