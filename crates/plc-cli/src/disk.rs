//! Writes a file as a whole or not at all, also when the power fails.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;
use std::thread;
use std::time::{Duration, Instant};

const START: &str = ".program.";
const END: &str = ".tmp";
const PATIENCE: Duration = Duration::from_secs(1);
pub const IN_USE: &str = "another program has it open, or this user may not change it";

/// Windows refuses to open or replace a file that another program doesn't share. It has the same
/// answer for a file that this user may not change.
pub fn is_in_use(error: &io::Error) -> bool {
    const ACCESS_DENIED: i32 = 5;
    const SHARING_VIOLATION: i32 = 32;
    cfg!(windows)
        && matches!(
            error.raw_os_error(),
            Some(ACCESS_DENIED | SHARING_VIOLATION)
        )
}

/// Tries again for a second while the file is in use. Often it is a virus scanner, for a moment.
pub fn patiently<T, E>(
    is_in_use: impl Fn(&E) -> bool,
    mut attempt: impl FnMut() -> Result<T, E>,
) -> Result<T, E> {
    let start = Instant::now();
    loop {
        match attempt() {
            Err(e) if is_in_use(&e) && start.elapsed() < PATIENCE => {
                thread::sleep(Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

/// Whether a [`Draft`] has a name like this. When nobody writes, it is left by a process that was
/// killed.
pub fn is_draft(name: &str) -> bool {
    let number = name.strip_prefix(START).and_then(|n| n.strip_suffix(END));
    number.is_some_and(|n| n.parse::<u32>().is_ok())
}

/// The new contents of a file. They are on the disk already, under another name in its folder.
/// One at a time in each folder.
pub struct Draft(PathBuf);

impl Draft {
    pub fn new(target: &Path, bytes: &[u8]) -> io::Result<Draft> {
        let folder = target.parent().unwrap_or(Path::new("."));
        let path = folder.join(format!("{START}{}{END}", process::id()));
        // Left by a process that had this number before. `create_new` doesn't follow a link.
        let _ = fs::remove_file(&path);
        let mut file = File::options().write(true).create_new(true).open(&path)?;
        let draft = Draft(path);
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(draft)
    }

    /// Takes the place of `target`, and keeps its permissions.
    pub fn place(&self, target: &Path) -> io::Result<()> {
        #[cfg(unix)]
        if let Ok(old) = fs::metadata(target) {
            fs::set_permissions(&self.0, old.permissions())?;
        }
        fs::rename(&self.0, target)
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        // Not there any more when it has taken its place.
        let _ = fs::remove_file(&self.0);
    }
}

/// Makes the folder too.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::create_dir_all(path.parent().unwrap_or(Path::new(".")))?;
    let draft = Draft::new(path, bytes)?;
    patiently(is_in_use, || draft.place(path)).map_err(|e| match is_in_use(&e) {
        true => io::Error::new(e.kind(), format!("{IN_USE}: {e}")),
        false => e,
    })
}
