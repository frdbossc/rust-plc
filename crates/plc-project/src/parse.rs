//! Text of a project file to checked types.
//!
//! The private `...File` types have the layout of the files. They keep the byte
//! position of values that are checked here, so that errors can name a line.

use std::collections::{BTreeMap, HashSet};
use std::ops::RangeInclusive;

use serde::de::DeserializeOwned;
use serde::Deserialize;
use toml::Spanned;

use crate::{
    rack, tasks, Address, AfterBusFault, Limits, MachineConfig, PlcConfig, Problem, ProjectError,
    RackSlot, SafeOutput, SafeValue, Tag, FORMAT_VERSION, MACHINE_FILE, TAGS_FILE,
};

pub const DEFAULT_SCAN_PERIOD_US: u64 = 1000;
const DEFAULT_FIELDBUS: &str = "sim";
const FIELDBUSES: [&str; 3] = ["sim", "ethercat", "modbus"];
/// Of a tag. An enumeration is a STRING here: its value is a name.
const TAG_TYPES: [&str; 17] = [
    "BOOL", "BYTE", "WORD", "DWORD", "LWORD", "SINT", "USINT", "INT", "UINT", "DINT", "UDINT",
    "LINT", "ULINT", "REAL", "LREAL", "TIME", "STRING",
];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MachineFile {
    format_version: Option<Spanned<u32>>,
    plc: PlcFile,
    #[serde(default)]
    limits: LimitsFile,
    #[serde(default)]
    tasks: Vec<tasks::TaskFile>,
    #[serde(default)]
    rack: RackFile,
    #[serde(default)]
    safe_outputs: BTreeMap<Spanned<String>, Spanned<toml::Value>>,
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
    after_bus_fault: Option<Spanned<String>>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitsFile {
    memory_kib: Option<Spanned<u32>>,
    steps_per_scan: Option<Spanned<u32>>,
    steps_per_slice: Option<Spanned<u32>>,
    call_memory_kib: Option<Spanned<u32>>,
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
    vendor_id: Option<u32>,
    product_code: Option<u32>,
    revision: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TagsFile {
    format_version: Option<Spanned<u32>>,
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
pub struct Checks<'a> {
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

    pub fn add<T>(&mut self, at: &Spanned<T>, message: String) {
        self.add_at(at.span().start, message);
    }

    pub fn line<T>(&self, at: &Spanned<T>) -> usize {
        line_of(self.text, at.span().start)
    }

    fn add_at(&mut self, position: usize, message: String) {
        self.problems.push(Problem {
            file: self.file.to_string(),
            line: Some(line_of(self.text, position)),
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
    let format_version = check_format_version(&mut checks, file.format_version);
    let plc = file.plc;

    if plc.name.get_ref().trim().is_empty() {
        checks.add(&plc.name, "PLC name is empty".to_string());
    }
    let mut scan_us = Some(DEFAULT_SCAN_PERIOD_US);
    if let Some(period) = &plc.scan_period_us {
        let us = *period.get_ref();
        scan_us = (250..=1_000_000).contains(&us).then_some(us);
        if scan_us.is_none() {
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

    let after_bus_fault = match &plc.after_bus_fault {
        None => AfterBusFault::default(),
        Some(text) => match text.get_ref().as_str() {
            "stay" => AfterBusFault::Stay,
            "restart" => AfterBusFault::Restart,
            other => {
                let message =
                    format!("after_bus_fault is {other:?}, expected \"stay\" or \"restart\"");
                checks.add(text, message);
                AfterBusFault::default()
            }
        },
    };

    let mut limit =
        |name: &str, given: Option<Spanned<u32>>, default, range: RangeInclusive<u32>| {
            let Some(given) = given else {
                return default;
            };
            let value = *given.get_ref();
            if !range.contains(&value) {
                let (low, high) = range.into_inner();
                checks.add(
                    &given,
                    format!("{name} is {value}, it must be {low} to {high}"),
                );
            }
            value
        };
    let default = Limits::of_scan_time(scan_us.unwrap_or(DEFAULT_SCAN_PERIOD_US));
    let limits = Limits {
        memory_kib: limit(
            "memory_kib",
            file.limits.memory_kib,
            default.memory_kib,
            64..=16_384,
        ),
        steps_per_scan: limit(
            "steps_per_scan",
            file.limits.steps_per_scan,
            default.steps_per_scan,
            1_000..=100_000_000,
        ),
        steps_per_slice: limit(
            "steps_per_slice",
            file.limits.steps_per_slice,
            default.steps_per_slice,
            1_000..=100_000_000,
        ),
        call_memory_kib: limit(
            "call_memory_kib",
            file.limits.call_memory_kib,
            default.call_memory_kib,
            16..=1_024,
        ),
    };
    let tasks = tasks::check(file.tasks, scan_us, &mut checks);

    // Where each slot is in the file: its number, and its module if it has one.
    let mut places = Vec::new();
    let mut slots = Vec::new();
    for slot in file.rack.slots {
        let number = slot.slot.span().start;
        let module = slot.module.as_ref().map_or(number, |m| m.span().start);
        places.push((number, module));
        slots.push(RackSlot {
            slot: slot.slot.into_inner(),
            module: slot.module.map(Spanned::into_inner).unwrap_or_default(),
            part_number: slot.part_number,
            role: slot.role,
            address_range: slot.address_range,
            description: slot.description,
            vendor_id: slot.vendor_id,
            product_code: slot.product_code,
            revision: slot.revision,
        });
    }
    let fieldbus = plc.fieldbus.as_ref().map(|f| f.get_ref().as_str());
    for problem in rack::check(&slots, fieldbus).err().into_iter().flatten() {
        let (number, module) = places[problem.index];
        let position = if problem.number { number } else { module };
        checks.add_at(position, problem.message);
    }

    let mut seen_safe = HashSet::new();
    let mut safe_outputs = Vec::new();
    for (raw_key, raw_val) in file.safe_outputs {
        let key_text = raw_key.get_ref();
        let address = match key_text.parse::<Address>() {
            Ok(address) => address,
            Err(e) => {
                checks.add(&raw_key, format!("safe_outputs: {e}"));
                continue;
            }
        };
        if address.is_input() {
            checks.add(
                &raw_key,
                format!("safe_outputs: {address} is an input, expected %QX or %QW"),
            );
            continue;
        }
        if !seen_safe.insert(address) {
            checks.add(
                &raw_key,
                format!("safe_outputs: {address} is configured more than once"),
            );
            continue;
        }
        let value = match (address, raw_val.get_ref()) {
            (Address::Dq { .. }, toml::Value::Boolean(b)) => SafeValue::Bool(*b),
            (Address::Dq { .. }, _) => {
                checks.add(
                    &raw_val,
                    format!("safe_outputs: {address} needs a boolean (true or false)"),
                );
                continue;
            }
            (Address::Aq(_), toml::Value::Integer(n)) => match i16::try_from(*n) {
                Ok(v) => SafeValue::Int(v),
                Err(_) => {
                    checks.add(
                        &raw_val,
                        format!(
                            "safe_outputs: {address} value {n} is outside {}..={}",
                            i16::MIN,
                            i16::MAX
                        ),
                    );
                    continue;
                }
            },
            (Address::Aq(_), _) => {
                checks.add(
                    &raw_val,
                    format!("safe_outputs: {address} needs an integer (-32768 to 32767)"),
                );
                continue;
            }
            _ => unreachable!("inputs were already rejected"),
        };
        safe_outputs.push(SafeOutput { address, value });
    }
    safe_outputs.sort_by_key(|entry| entry.address);

    let config = MachineConfig {
        format_version,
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
            after_bus_fault,
        },
        limits,
        tasks,
        slots,
        safe_outputs,
    };
    checks.finish(config)
}

pub(crate) fn tags(text: &str) -> Result<Vec<Tag>, ProjectError> {
    let file: TagsFile = from_toml(TAGS_FILE, text)?;
    let mut checks = Checks::new(TAGS_FILE, text);
    check_format_version(&mut checks, file.format_version);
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
        let known = TAG_TYPES.contains(&data_type);
        if !known {
            let message = format!(
                "tag {name:?}: unknown type {data_type:?}, expected one of {}",
                TAG_TYPES.join(", ")
            );
            checks.add(&tag.data_type, message);
        }

        if let Some(address) = tag.address.as_ref().filter(|a| !a.get_ref().is_empty()) {
            match address.get_ref().parse::<Address>() {
                Err(e) => checks.add(address, format!("tag {name:?}: {e}")),
                Ok(parsed) => {
                    let holds = match parsed.size() {
                        1 => "BOOL",
                        2 => "INT",
                        _ => "DINT",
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

fn check_format_version(checks: &mut Checks<'_>, given: Option<Spanned<u32>>) -> u32 {
    match given {
        None => FORMAT_VERSION,
        Some(v) if *v.get_ref() == FORMAT_VERSION => FORMAT_VERSION,
        Some(v) => {
            let found = *v.get_ref();
            checks.add(
                &v,
                format!(
                    "format_version is {found}, this tool supports format version {FORMAT_VERSION}"
                ),
            );
            found
        }
    }
}

#[cfg(test)]
mod tests;
