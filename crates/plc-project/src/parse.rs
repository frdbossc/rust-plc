//! Text of a project file to checked types.
//!
//! The private `...File` types have the layout of the files. They keep the byte
//! position of values that are checked here, so that errors can name a line.

use std::collections::HashSet;

use serde::de::DeserializeOwned;
use serde::Deserialize;
use toml::Spanned;

use crate::{
    Address, MachineConfig, PlcConfig, Problem, ProjectError, RackSlot, Tag, MACHINE_FILE,
    TAGS_FILE,
};

const DEFAULT_SCAN_PERIOD_US: u64 = 1000;
const DEFAULT_FIELDBUS: &str = "sim";
const FIELDBUSES: [&str; 3] = ["sim", "ethercat", "modbus"];
const SAFETY_PREFIXES: [&str; 3] = ["EL19", "EL29", "EL69"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineFile {
    plc: PlcFile,
    #[serde(default)]
    rack: RackFile,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlcFile {
    name: Spanned<String>,
    #[serde(default)]
    model: String,
    scan_period_us: Option<Spanned<u64>>,
    fieldbus: Option<Spanned<String>>,
    #[serde(default)]
    interface: String,
    #[serde(default)]
    dc_sync0: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RackFile {
    #[serde(default)]
    slots: Vec<SlotFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SlotFile {
    slot: Spanned<u32>,
    module: Option<Spanned<String>>,
    #[serde(default)]
    part_number: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    address_range: String,
    #[serde(default)]
    description: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TagsFile {
    #[serde(default)]
    tags: Vec<TagFile>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TagFile {
    name: Spanned<String>,
    address: Option<Spanned<String>>,
    #[serde(rename = "type")]
    data_type: Spanned<String>,
    #[serde(default)]
    safety: bool,
    #[serde(default)]
    comment: String,
}

/// Collects the problems of one file.
struct Checks<'a> {
    file: &'a str,
    text: &'a str,
    problems: Vec<Problem>,
}

impl<'a> Checks<'a> {
    fn new(file: &'a str, text: &'a str) -> Self {
        Checks {
            file,
            text,
            problems: Vec::new(),
        }
    }

    fn add<T>(&mut self, at: &Spanned<T>, message: String) {
        self.problems.push(Problem {
            file: self.file.to_string(),
            line: Some(line_of(self.text, at.span().start)),
            message,
        });
    }

    fn finish<T>(self, value: T) -> Result<T, ProjectError> {
        if self.problems.is_empty() {
            Ok(value)
        } else {
            Err(ProjectError {
                problems: self.problems,
            })
        }
    }
}

/// The line that holds a byte position. Works for both line ending styles.
fn line_of(text: &str, position: usize) -> usize {
    let before = &text.as_bytes()[..position.min(text.len())];
    1 + before.iter().filter(|&&b| b == b'\n').count()
}

fn from_toml<T: DeserializeOwned>(file: &str, text: &str) -> Result<T, ProjectError> {
    toml::from_str(text).map_err(|e| ProjectError {
        problems: vec![Problem {
            file: file.to_string(),
            line: e.span().map(|span| line_of(text, span.start)),
            message: plain_message(e.message()),
        }],
    })
}

/// Turns a toml or serde message into one line with double quotes.
fn plain_message(message: &str) -> String {
    // Drop the list of expected keys.
    let unknown = message
        .strip_prefix("unknown field `")
        .and_then(|rest| rest.rfind("`, expected ").map(|end| &rest[..end]));
    let message = match unknown {
        Some(field) => format!("unknown field \"{field}\""),
        None => message.replace('`', "\""),
    };
    message.lines().collect::<Vec<_>>().join("; ")
}

pub(crate) fn machine(text: &str) -> Result<MachineConfig, ProjectError> {
    let file: MachineFile = from_toml(MACHINE_FILE, text)?;
    let mut checks = Checks::new(MACHINE_FILE, text);
    let plc = file.plc;

    if plc.name.get_ref().trim().is_empty() {
        checks.add(&plc.name, "PLC name is empty".to_string());
    }
    if let Some(period) = &plc.scan_period_us {
        let us = *period.get_ref();
        if !(250..=1_000_000).contains(&us) {
            let message = format!("scan_period_us is {us}, it must be 250 to 1000000");
            checks.add(period, message);
        }
    }
    if let Some(fieldbus) = &plc.fieldbus {
        let name = fieldbus.get_ref();
        if !FIELDBUSES.contains(&name.as_str()) {
            let message = format!("unknown fieldbus {name:?}, expected sim, ethercat or modbus");
            checks.add(fieldbus, message);
        }
    }

    let mut numbers = HashSet::new();
    let mut slots = Vec::new();
    for slot in file.rack.slots {
        let number = *slot.slot.get_ref();
        if !numbers.insert(number) {
            checks.add(&slot.slot, format!("slot {number} is used twice"));
        }
        if let Some(module) = &slot.module {
            let name = module.get_ref();
            let upper = name.to_ascii_uppercase();
            // One slot may name several terminals, such as "EL1008 / EL1904".
            let mut words = upper.split(|c: char| !c.is_ascii_alphanumeric());
            if words.any(|w| SAFETY_PREFIXES.iter().any(|p| w.starts_with(p))) {
                let message = format!(
                    "slot {number}: module {name:?} is a safety terminal. Safety terminals are \
                     not supported and must not be read as ordinary I/O"
                );
                checks.add(module, message);
            }
        }
        slots.push(RackSlot {
            slot: number,
            module: slot.module.map(Spanned::into_inner).unwrap_or_default(),
            part_number: slot.part_number,
            role: slot.role,
            address_range: slot.address_range,
            description: slot.description,
        });
    }

    let config = MachineConfig {
        plc: PlcConfig {
            name: plc.name.into_inner(),
            model: plc.model,
            scan_period_us: plc
                .scan_period_us
                .map_or(DEFAULT_SCAN_PERIOD_US, Spanned::into_inner),
            fieldbus: plc
                .fieldbus
                .map_or_else(|| DEFAULT_FIELDBUS.to_string(), Spanned::into_inner),
            interface: plc.interface,
            dc_sync0: plc.dc_sync0,
        },
        slots,
    };
    checks.finish(config)
}

pub(crate) fn tags(text: &str) -> Result<Vec<Tag>, ProjectError> {
    let file: TagsFile = from_toml(TAGS_FILE, text)?;
    let mut checks = Checks::new(TAGS_FILE, text);
    let mut names = HashSet::new();
    let mut tags = Vec::new();

    for tag in file.tags {
        let name = tag.name.get_ref();
        if name.trim().is_empty() {
            checks.add(&tag.name, "tag name is empty".to_string());
        } else if !names.insert(name.to_lowercase()) {
            let message = format!("tag name {name:?} is used twice (case is ignored)");
            checks.add(&tag.name, message);
        }

        let data_type = tag.data_type.get_ref().as_str();
        let known = matches!(data_type, "BOOL" | "INT" | "REAL");
        if !known {
            let message =
                format!("tag {name:?}: unknown type {data_type:?}, expected BOOL, INT or REAL");
            checks.add(&tag.data_type, message);
        }

        if let Some(address) = tag.address.as_ref().filter(|a| !a.get_ref().is_empty()) {
            match address.get_ref().parse::<Address>() {
                Err(e) => checks.add(address, format!("tag {name:?}: {e}")),
                Ok(parsed) => {
                    let holds = match parsed {
                        Address::Di { .. } | Address::Dq { .. } => "BOOL",
                        Address::Ai(_) | Address::Aq(_) | Address::Enc(_) => "INT",
                    };
                    if known && data_type != holds {
                        let message = format!(
                            "tag {name:?}: address {parsed} is {holds}, but the type is {data_type}"
                        );
                        checks.add(address, message);
                    }
                }
            }
        }

        tags.push(Tag {
            name: tag.name.into_inner(),
            address: tag.address.map(Spanned::into_inner).unwrap_or_default(),
            data_type: tag.data_type.into_inner(),
            safety: tag.safety,
            comment: tag.comment,
        });
    }
    checks.finish(tags)
}

#[cfg(test)]
mod tests;
