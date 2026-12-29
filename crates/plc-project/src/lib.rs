//! Reads a PLC project folder: `machine.toml`, `tags.toml` and the `.st` files under `src`.
//! This is the only code that parses project files.

#![forbid(unsafe_code)]

mod address;
mod error;
mod parse;
pub mod rack;
mod sources;
mod tasks;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use address::{Address, AddressError};
pub use error::{Problem, ProjectError};
pub use sources::{SourceError, SourceFile};
pub use tasks::{Task, TaskProgram};

/// Parses and validates `machine.toml` text in memory.
pub fn parse_machine(text: &str) -> Result<MachineConfig, ProjectError> {
    parse::machine(text)
}

/// Parses and validates `tags.toml` text in memory.
pub fn parse_tags(text: &str) -> Result<Vec<Tag>, ProjectError> {
    parse::tags(text)
}

const MACHINE_FILE: &str = "machine.toml";
const TAGS_FILE: &str = "tags.toml";

/// Current format version supported for `machine.toml` and `tags.toml`.
pub const FORMAT_VERSION: u32 = 1;

fn default_format_version() -> u32 {
    FORMAT_VERSION
}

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
    #[serde(default = "default_format_version")]
    pub format_version: u32,
    pub plc: PlcConfig,
    #[serde(default)]
    pub limits: Limits,
    /// Empty: the one PROGRAM runs in every scan.
    #[serde(default)]
    pub tasks: Vec<Task>,
    pub slots: Vec<RackSlot>,
    #[serde(default)]
    pub safe_outputs: Vec<SafeOutput>,
}

/// Safe value applied to an output when the PLC enters `FAULT`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SafeValue {
    Bool(bool),
    Int(i16),
}

/// One entry of `[safe_outputs]` in `machine.toml`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafeOutput {
    pub address: Address,
    pub value: SafeValue,
}

/// What the program may use (section 12.2 of `docs/language.md`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    /// Variables, constants and temporary variables, in KiB.
    pub memory_kib: u32,
    pub steps_per_scan: u32,
    /// Of all tasks that don't run in every scan, together in one scan.
    pub steps_per_slice: u32,
    /// For calls that can come back to themselves, in each task.
    pub call_memory_kib: u32,
}

impl Limits {
    /// Of a project that says nothing about them.
    fn of_scan_time(us: u64) -> Self {
        Self {
            memory_kib: 1_024,
            steps_per_scan: 1_000_000,
            // About a fifth of the scan. The scan time is at most a second.
            steps_per_slice: (100 * us).clamp(1_000, 100_000_000) as u32,
            call_memory_kib: 64,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::of_scan_time(parse::DEFAULT_SCAN_PERIOD_US)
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vendor_id: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product_code: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u32>,
}

/// One entry of `tags.toml`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tag {
    pub name: String,
    /// As written in the file. Empty, or text that parses as an [`Address`].
    pub address: String,
    /// The type of the address, or of the variable with this name: a type of the language, or the
    /// name of an enumeration.
    #[serde(rename = "type")]
    pub data_type: String,
    pub safety: bool,
    pub comment: String,
}

impl Project {
    /// Loads `machine.toml` and `tags.toml`, and checks them and the rack. The program is read
    /// later, with [`Project::sources`]. Without `tags.toml` the tag list is empty.
    pub fn load(dir: &Path) -> Result<Project, ProjectError> {
        let machine = read(dir, MACHINE_FILE).map_err(|e| io_error(MACHINE_FILE, &e))?;
        let config = parse::machine(&machine)?;
        // Until the PLC has tasks. A slow one would run in every scan, and nobody would notice.
        if let Some(task) = config.tasks.first() {
            let text = "tasks don't work yet. Without [[tasks]] the PROGRAM runs in every scan";
            return Err(ProjectError {
                problems: vec![Problem {
                    file: MACHINE_FILE.to_string(),
                    line: Some(task.line),
                    message: text.to_string(),
                }],
            });
        }
        let tags = match read(dir, TAGS_FILE) {
            Ok(text) => parse::tags(&text)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(io_error(TAGS_FILE, &e)),
        };
        Ok(Project {
            root: dir.to_path_buf(),
            config,
            tags,
        })
    }

    /// The program: all `.st` files under `src` in the order of their paths, read from disk on
    /// each call. At least one.
    pub fn sources(&self) -> Result<Vec<SourceFile>, SourceError> {
        sources::sources(&self.root)
    }

    /// Where the compiled program belongs: `build/program.plcb`.
    pub fn artifact_path(&self) -> PathBuf {
        self.root.join("build").join("program.plcb")
    }
}

fn read(dir: &Path, file: &str) -> io::Result<String> {
    let path = dir.join(file);
    // Reading a pipe or a device would never end.
    if !fs::metadata(&path)?.is_file() {
        return Err(io::Error::other("this is not a file that can be read"));
    }
    fs::read_to_string(path)
}

fn io_error(file: &str, e: &io::Error) -> ProjectError {
    if e.kind() == io::ErrorKind::NotFound {
        ProjectError::file(file, "file not found")
    } else {
        ProjectError::file(file, &format!("cannot read: {e}"))
    }
}
