//! One PLC per project folder and per bus. Two of them would switch the same outputs in turn.
//!
//! These are `flock` locks: the system removes them when the process ends, however it ends. The
//! files stay behind, and that doesn't matter.

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// Held until it is dropped.
#[derive(Debug)]
pub struct Exclusive {
    _files: Vec<File>,
}

impl Exclusive {
    pub fn project(root: &Path) -> Result<Self, String> {
        let held = format!("another plc-runtime runs {}", root.display());
        // The folder itself, so nothing has to be written there. Every path to it is the same
        // folder.
        let folder = File::open(root).and_then(|folder| match folder.try_lock() {
            Ok(()) => Ok(Some(folder)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(e),
        });
        match folder {
            Ok(Some(folder)) => Ok(Self {
                _files: vec![folder],
            }),
            Ok(None) => Err(held),
            // Not every file system can lock a folder.
            Err(_) => {
                let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
                Self::in_folders(&common_folders(), &format!("{}", root.display()), &held)
            }
        }
    }

    /// `kind` and `address` are for the user, such as "Modbus device" and "10.0.0.5:502". The same
    /// bus must always have the same address here.
    pub fn bus(kind: &str, address: &str) -> Result<Self, String> {
        let held = format!("another plc-runtime uses the {kind} {address}");
        Self::in_folders(&common_folders(), &format!("{kind} {address}"), &held)
    }

    /// Locks a file in each folder that can be used. All of them, because another user may not be
    /// able to use the first one.
    fn in_folders(folders: &[PathBuf], what: &str, held: &str) -> Result<Self, String> {
        let hash = plc_vm::v2::source_hash(&[(what.to_string(), Vec::new())]);
        let hash: String = hash[..8].iter().map(|b| format!("{b:02x}")).collect();
        let readable: String = what
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(40)
            .collect();
        let name = format!("plc-runtime-{readable}-{hash}.lock");

        let mut files = Vec::new();
        for folder in folders {
            let path = folder.join(&name);
            let cannot = |e| format!("cannot lock {}: {e}", path.display());
            let Some(file) = open(&path).map_err(cannot)? else {
                continue;
            };
            match file.try_lock() {
                Ok(()) => files.push(file),
                Err(TryLockError::WouldBlock) => {
                    return Err(format!("{held} (lock file {})", path.display()));
                }
                Err(TryLockError::Error(e)) => return Err(cannot(e)),
            }
        }
        if files.is_empty() {
            return Err(format!("cannot make a lock file in any of {folders:?}"));
        }
        Ok(Self { _files: files })
    }
}

/// The same for every user and process on this PC, so not `TMPDIR`.
fn common_folders() -> Vec<PathBuf> {
    if cfg!(unix) {
        vec!["/run/lock".into(), "/tmp".into()]
    } else {
        vec![std::env::temp_dir()]
    }
}

/// `None` when the folder doesn't exist, or when this user can't make files in it. A file that is
/// there but can't be opened is an error: another PLC may hold it.
fn open(path: &Path) -> io::Result<Option<File>> {
    for _ in 0..3 {
        // Reading is enough for a lock, and works on a file of another user.
        match File::open(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            result => return result.map(Some),
        }
        match OpenOptions::new().write(true).create_new(true).open(path) {
            Ok(file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    file.set_permissions(PermissionsExt::from_mode(0o644))?;
                }
                return Ok(Some(file));
            }
            // Another one was faster.
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(_) => return Ok(None),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("plc-exclusive-{name}-{}", std::process::id());
            let path = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_folder_that_cannot_be_used_is_left_out() {
        let good = Folder::new("fallback");
        let missing = good.0.join("missing");
        let folders = [missing.clone(), good.0.clone()];
        let first = Exclusive::in_folders(&folders, "bus 1", "taken").unwrap();
        let error = Exclusive::in_folders(&folders, "bus 1", "taken").unwrap_err();
        assert!(error.starts_with("taken (lock file "), "{error}");
        let _other = Exclusive::in_folders(&folders, "bus 2", "taken").unwrap();
        // One that can use only the second folder still finds the lock.
        assert!(Exclusive::in_folders(&folders[1..], "bus 1", "taken").is_err());
        drop(first);
        assert!(Exclusive::in_folders(&folders, "bus 1", "taken").is_ok());
        assert!(Exclusive::in_folders(&[missing], "bus 1", "taken").is_err());
    }

    #[test]
    fn a_project_can_be_locked_once_by_any_path() {
        let folder = Folder::new("project");
        let lock = Exclusive::project(&folder.0).unwrap();
        let error = Exclusive::project(&folder.0.join(".")).unwrap_err();
        assert!(error.contains("another plc-runtime runs"), "{error}");
        drop(lock);
        assert!(Exclusive::project(&folder.0).is_ok());
    }
}
