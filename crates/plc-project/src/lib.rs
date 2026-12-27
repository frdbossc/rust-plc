//! Reads a PLC project folder: `machine.toml`, `tags.toml` and `main.st`.
//! This is the only code that parses project files.

#![forbid(unsafe_code)]

mod address;
mod error;
mod parse;
pub mod rack;
pub mod v2;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use address::{Address, AddressError};
pub use error::{Problem, ProjectError};

const MACHINE_FILE: &str = "machine.toml";
const TAGS_FILE: &str = "tags.toml";
const SOURCE_FILE: &str = "main.st";

/// A loaded and checked project folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub root: PathBuf,
    pub config: MachineConfig,
    pub tags: Vec<Tag>,
}

/// The contents of `machine.toml`.
///
/// The serde shape of this type is not the file layout: in the file the slots
/// are `[[rack.slots]]`. Use [`Project::load`] to read a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MachineConfig {
    pub plc: PlcConfig,
    #[serde(default)]
    pub limits: Limits,
    pub slots: Vec<RackSlot>,
}

/// What the program may use (section 12.2 of `docs/language.md`). The compiler of before phase 3
/// doesn't look at it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Variables, constants and temporary variables, in KiB.
    pub memory_kib: u32,
    pub steps_per_scan: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_kib: 1_024,
            steps_per_scan: 1_000_000,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlcConfig {
    pub name: String,
    pub model: String,
    pub scan_period_us: u64,
    /// `sim`, `ethercat` or `modbus`.
    pub fieldbus: String,
    pub interface: String,
    pub dc_sync0: bool,
    pub after_bus_fault: AfterBusFault,
}

/// What the PLC does when the fieldbus is lost or doesn't start.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AfterBusFault {
    /// It waits for a person.
    #[default]
    Stay,
    /// It starts the bus again by itself, and goes on as it was.
    Restart,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RackSlot {
    pub slot: u32,
    pub module: String,
    pub part_number: String,
    pub role: String,
    pub address_range: String,
    pub description: String,
}

/// One entry of `tags.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tag {
    pub name: String,
    /// As written in the file. Empty, or text that parses as an [`Address`].
    pub address: String,
    /// `BOOL`, `INT` or `REAL`.
    #[serde(rename = "type")]
    pub data_type: String,
    pub safety: bool,
    pub comment: String,
}

impl Project {
    /// Loads `machine.toml` and `tags.toml`, checks them and the rack, and checks that `main.st`
    /// exists.
    /// Without `tags.toml` the tag list is empty.
    pub fn load(dir: &Path) -> Result<Project, ProjectError> {
        let config = parse::machine(&read(dir, MACHINE_FILE)?)?;
        let tags = match fs::read_to_string(dir.join(TAGS_FILE)) {
            Ok(text) => parse::tags(&text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(io_error(TAGS_FILE, &e)),
        };
        if !dir.join(SOURCE_FILE).is_file() {
            return Err(ProjectError::file(SOURCE_FILE, "file not found"));
        }
        Ok(Project {
            root: dir.to_path_buf(),
            config,
            tags,
        })
    }

    /// The text of `main.st`, read from disk on each call.
    pub fn source(&self) -> Result<String, ProjectError> {
        read(&self.root, SOURCE_FILE)
    }

    /// Where the compiled program belongs: `build/program.plcb`.
    pub fn artifact_path(&self) -> PathBuf {
        self.root.join("build").join("program.plcb")
    }
}

fn read(dir: &Path, file: &str) -> Result<String, ProjectError> {
    fs::read_to_string(dir.join(file)).map_err(|e| io_error(file, &e))
}

fn io_error(file: &str, e: &io::Error) -> ProjectError {
    if e.kind() == io::ErrorKind::NotFound {
        ProjectError::file(file, "file not found")
    } else {
        ProjectError::file(file, &format!("cannot read: {e}"))
    }
}
