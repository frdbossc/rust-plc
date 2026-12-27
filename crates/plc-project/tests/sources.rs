//! Reading the program from `src`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use plc_project::{Project, SourceError, SourceFile};

/// A temporary project folder that is removed on drop.
struct Folder(PathBuf);

impl Folder {
    fn new(files: &[(&str, &[u8])]) -> Folder {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("plc-sources-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let folder = Folder(dir);
        for (name, content) in files {
            folder.write(name, content);
        }
        folder
    }

    fn write(&self, name: &str, content: &[u8]) {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn sources(&self) -> Result<Vec<SourceFile>, SourceError> {
        self.write("machine.toml", b"[plc]\nname = \"P\"\n");
        Project::load(self.path()).unwrap().sources()
    }

    fn names(&self) -> Vec<String> {
        let files = self.sources().unwrap();
        files.into_iter().map(|(name, _)| name).collect()
    }

    /// The error must be E0001.
    fn error(&self) -> String {
        match self.sources().unwrap_err() {
            SourceError::Project(error) => error.to_string(),
            other => panic!("{other}"),
        }
    }

    /// The error must be E0605.
    fn too_much(&self) -> String {
        match self.sources().unwrap_err() {
            SourceError::TooMuch(problem) => problem.to_string(),
            other => panic!("{other}"),
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn all_st_files_under_src_in_the_order_of_their_paths() {
    let folder = Folder::new(&[
        ("src/z.st", b"1"),
        ("src/a/b/deep.ST", b"\xFF not UTF-8"),
        ("src/a.st", b""),
        ("src/a-b.St", b"2"),
        ("src/.hidden.st", b"3"),
        // None of these belongs to the program.
        ("src/notes.txt", b"x"),
        ("src/st", b"x"),
        ("src/old.st.bak", b"x"),
        ("other.st", b"x"),
        ("main.st", b"x"),
        ("tests/t.st", b"x"),
    ]);
    let files = folder.sources().unwrap();
    let expected: [(&str, &[u8]); 5] = [
        ("src/.hidden.st", b"3"),
        ("src/a-b.St", b"2"),
        ("src/a.st", b""),
        ("src/a/b/deep.ST", b"\xFF not UTF-8"),
        ("src/z.st", b"1"),
    ];
    let expected = expected.map(|(name, text)| (name.to_string(), text.to_vec()));
    assert_eq!(files, expected);
}

#[test]
fn a_project_without_a_program() {
    let none = "src: there is no .st file in this folder";
    assert_eq!(Folder::new(&[]).error(), none);
    assert_eq!(Folder::new(&[("src/a.txt", b"")]).error(), none);
    let old = Folder::new(&[("main.st", b"x := 1;")]);
    let text = "main.st: the program belongs in the folder src now: move this file to src/main.st";
    assert_eq!(old.error(), text);
    assert_eq!(
        Folder::new(&[("src", b"")]).error(),
        "src: this must be a folder"
    );
}

#[test]
fn the_limits_on_text() {
    const MIB: usize = 1024 * 1024;
    let folder = Folder::new(&[("src/a.st", &vec![b' '; MIB])]);
    assert_eq!(folder.names(), ["src/a.st"]);
    folder.write("src/a.st", &vec![b' '; MIB + 1]);
    let text = "src/a.st: this file has more than 1048576 bytes. Split it";
    assert_eq!(folder.too_much(), text);

    let folder = Folder::new(&[]);
    for n in 0..16 {
        folder.write(&format!("src/{n}.st"), &vec![b' '; MIB]);
    }
    assert_eq!(folder.names().len(), 16);
    folder.write("src/one_more.st", b" ");
    let text = "src: all source files together have more than 16777216 bytes";
    assert_eq!(folder.too_much(), text);

    let folder = Folder::new(&[]);
    for n in 0..1_000 {
        folder.write(&format!("src/{n}.st"), b"");
    }
    assert_eq!(folder.names().len(), 1_000);
    folder.write("src/one_more.st", b"");
    assert_eq!(folder.too_much(), "src: more than 1000 source files");
}

#[cfg(unix)]
#[test]
fn links_are_followed_but_never_in_a_circle() {
    use std::os::unix::fs::symlink;
    let folder = Folder::new(&[("src/a/x.st", b""), ("shared/y.st", b"")]);
    let root = folder.path();
    symlink(root.join("shared"), root.join("src/shared")).unwrap();
    symlink(root.join("src"), root.join("src/a/back")).unwrap();
    symlink(root.join("shared/y.st"), root.join("src/link.st")).unwrap();
    let expected = ["src/a/x.st", "src/link.st", "src/shared/y.st"];
    assert_eq!(folder.names(), expected);

    symlink(root.join("nowhere"), root.join("src/gone")).unwrap();
    assert!(folder.error().starts_with("src/gone: cannot read: "));
}

/// 14 folders with links to each other are many millions of paths.
#[cfg(unix)]
#[test]
fn many_links_do_not_take_forever() {
    use std::os::unix::fs::symlink;
    let folder = Folder::new(&[("src/a.st", b"")]);
    let dir = |n: usize| folder.path().join(format!("src/d{n}"));
    (0..14).for_each(|n| fs::create_dir(dir(n)).unwrap());
    for from in 0..14 {
        for to in 0..14 {
            symlink(dir(to), dir(from).join(format!("l{to}"))).unwrap();
        }
    }
    assert_eq!(folder.too_much(), "src: more than 2000 folders");
}

#[cfg(unix)]
#[test]
fn a_pipe_and_a_name_that_is_not_utf8_are_errors() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::UnixListener;
    let folder = Folder::new(&[("src/a.st", b"")]);
    let _socket = UnixListener::bind(folder.path().join("src/s.st")).unwrap();
    assert_eq!(
        folder.error(),
        "src/s.st: this is not a file that can be read"
    );

    let folder = Folder::new(&[("src/a.st", b"")]);
    let name = OsStr::from_bytes(b"\xFF.txt");
    fs::write(folder.path().join("src").join(name), b"").unwrap();
    assert_eq!(folder.names(), ["src/a.st"], "not a source file");
    let name = OsStr::from_bytes(b"\xFF.st");
    fs::write(folder.path().join("src").join(name), b"").unwrap();
    assert_eq!(folder.error(), "src/\u{FFFD}.st: this name is not UTF-8");
}
