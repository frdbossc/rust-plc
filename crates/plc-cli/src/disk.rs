//! Writes a file as a whole or not at all, also when the power fails.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process;

const START: &str = ".program.";
const END: &str = ".tmp";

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
    pub fn place(self, target: &Path) -> io::Result<()> {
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
    Draft::new(path, bytes)?.place(path)
}
