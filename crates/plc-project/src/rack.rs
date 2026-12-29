//! The rack of `machine.toml`: which modules are known and what they take of the process image.
//!
//! Slot 0 is the CPU. Slot `n` is the `n`th device on the EtherCAT line, so the slot numbers have
//! no gaps. A module that isn't known is an error: ignoring it would shift the addresses behind
//! it, or leave I/O dead.

use std::collections::HashSet;
use std::net::SocketAddr;

use crate::RackSlot;

/// The size of the process image. Digital in bytes, the rest in channels.
pub const DI_BYTES: usize = 8;
pub const DQ_BYTES: usize = 8;
pub const AI_CHANNELS: usize = 8;
pub const AQ_CHANNELS: usize = 8;
pub const ENCODERS: usize = 4;
pub const DRIVES: usize = 2;

/// What a terminal takes of the process image: digital in bytes, analog in channels.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub di: usize,
    pub dq: usize,
    pub ai: usize,
    pub aq: usize,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Encoder {
    El5001,
    El5101,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Module {
    /// A coupler without I/O of its own.
    Coupler,
    Io(Size),
    Encoder(Encoder),
    Drive,
    /// A Modbus TCP device at the address in `address_range`.
    Modbus(SocketAddr),
}

/// A module of a checked rack. The CPU is not in the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// From 1.
    pub slot: u32,
    pub name: String,
    pub module: Module,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RackProblem {
    /// Which of the slots that were given.
    pub index: usize,
    /// The slot number is wrong, not the module.
    pub number: bool,
    /// Starts with the slot.
    pub message: String,
}

/// Only these: a coupler with I/O of its own, such as an EK1814, would leave that I/O dead.
const COUPLERS: [&str; 7] = [
    "EK1100",
    "EK1101",
    "EK1101-0080",
    "EK1110",
    "EK1122",
    "EK1521",
    "EK1541",
];

const fn io(di: usize, dq: usize, ai: usize, aq: usize) -> Module {
    Module::Io(Size { di, dq, ai, aq })
}

const TERMINALS: &[(&[&str], Module)] = &[
    (
        &["EL1002", "EL1004", "EL1008", "EL1012", "EL1014", "EL1018"],
        io(1, 0, 0, 0),
    ),
    (&["EL1809", "EL1819"], io(2, 0, 0, 0)),
    (
        &["EL2002", "EL2004", "EL2008", "EL2022", "EL2024"],
        io(0, 1, 0, 0),
    ),
    (&["EL2809"], io(0, 2, 0, 0)),
    (
        &["EL3002", "EL3052", "EL3062", "EL3102", "EL3202"],
        io(0, 0, 2, 0),
    ),
    (
        &["EL3004", "EL3054", "EL3064", "EL3104", "EL3204"],
        io(0, 0, 4, 0),
    ),
    (&["EL3008", "EL3058", "EL3068"], io(0, 0, 8, 0)),
    (&["EL4002", "EL4032", "EL4102"], io(0, 0, 0, 2)),
    (&["EL4004", "EL4034", "EL4104"], io(0, 0, 0, 4)),
    (&["EL4008", "EL4038"], io(0, 0, 0, 8)),
    (&["EL5001"], Module::Encoder(Encoder::El5001)),
    (&["EL5101"], Module::Encoder(Encoder::El5101)),
];

const SAFETY_PREFIXES: [&str; 4] = ["EK19", "EL19", "EL29", "EL69"];

fn is_safety(name: &str) -> bool {
    // One slot may name several terminals, such as "EL1008 / EL1904".
    let upper = name.to_ascii_uppercase();
    let mut words = upper.split(|c: char| !c.is_ascii_alphanumeric());
    words.any(|w| SAFETY_PREFIXES.iter().any(|p| w.starts_with(p)))
}

fn terminal(name: &str) -> Option<Module> {
    TERMINALS
        .iter()
        .find(|(names, _)| names.contains(&name))
        .map(|&(_, module)| module)
}

/// `None` when the module isn't known. `address` only matters for a Modbus device.
fn module(name: &str, address: &str) -> Option<Result<Module, String>> {
    let upper = name.trim().to_ascii_uppercase();
    if upper.starts_with("CIA402") {
        return Some(Ok(Module::Drive));
    }
    if upper.contains("MODBUS") {
        let address = address.trim();
        return Some(address.parse().map(Module::Modbus).map_err(|_| {
            format!("address_range {address:?} is not a Modbus address, expected IP:PORT")
        }));
    }
    if COUPLERS.contains(&upper.as_str()) {
        return Some(Ok(Module::Coupler));
    }
    let found = match upper.split_once('-') {
        // A variant such as EL1008-0010 of a digital terminal has the same process data. Of
        // other types it may differ.
        Some((base, variant)) => {
            let number = !variant.is_empty() && variant.bytes().all(|b| b.is_ascii_digit());
            terminal(base).filter(|module| {
                number && matches!(module, Module::Io(size) if size.ai == 0 && size.aq == 0)
            })
        }
        None => terminal(&upper),
    };
    found.map(Ok)
}

fn known() -> String {
    let terminals: Vec<&str> = TERMINALS
        .iter()
        .flat_map(|(n, _)| n.iter().copied())
        .collect();
    format!(
        "the couplers {}; the terminals {}; CiA402 drives; Modbus devices",
        COUPLERS.join(", "),
        terminals.join(", ")
    )
}

/// Does `more` fit behind `used`?
fn fits(used: usize, more: usize, limit: usize, name: &str, what: &str) -> Result<(), String> {
    if used + more <= limit {
        return Ok(());
    }
    Err(format!(
        "{name} does not fit. The PLC has {limit} {what}, and {used} are in use"
    ))
}

/// What the modules so far take.
#[derive(Default)]
struct Used {
    io: Size,
    encoders: usize,
    drives: usize,
    modbus: Option<u32>,
}

impl Used {
    fn add(&mut self, slot: u32, name: &str, module: Module) -> Result<(), String> {
        match module {
            Module::Coupler => {}
            Module::Io(size) => {
                let used = &mut self.io;
                fits(used.di, size.di, DI_BYTES, name, "digital input bytes")?;
                fits(used.dq, size.dq, DQ_BYTES, name, "digital output bytes")?;
                fits(used.ai, size.ai, AI_CHANNELS, name, "analog inputs")?;
                fits(used.aq, size.aq, AQ_CHANNELS, name, "analog outputs")?;
                used.di += size.di;
                used.dq += size.dq;
                used.ai += size.ai;
                used.aq += size.aq;
            }
            Module::Encoder(_) => {
                fits(self.encoders, 1, ENCODERS, name, "encoders")?;
                self.encoders += 1;
            }
            Module::Drive => {
                fits(self.drives, 1, DRIVES, name, "drives")?;
                self.drives += 1;
            }
            Module::Modbus(_) => {
                if let Some(other) = self.modbus {
                    return Err(format!(
                        "slot {other} is a Modbus device already, and only one is supported"
                    ));
                }
                self.modbus = Some(slot);
            }
        }
        Ok(())
    }
}

/// A bit span in `%I` or `%Q`, inclusive at both ends.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct BitSpan {
    is_input: bool,
    start: u16,
    end: u16,
}

impl BitSpan {
    fn overlaps(self, other: Self) -> bool {
        self.is_input == other.is_input && self.start <= other.end && other.start <= self.end
    }
}

fn parse_endpoint(text: &str) -> Option<BitSpan> {
    let trimmed = text.trim();
    if let Ok(addr) = trimmed.parse::<crate::Address>() {
        let start = u16::from(addr.byte()) * 8 + u16::from(addr.bit().unwrap_or(0));
        let end = match addr.bit() {
            Some(_) => start,
            None => u16::from(addr.byte()) * 8 + u16::from(addr.size()) * 8 - 1,
        };
        return Some(BitSpan {
            is_input: addr.is_input(),
            start,
            end,
        });
    }
    // Also accept byte-wide digital endpoints such as `%IB0` or `%QB0`.
    let upper = trimmed.strip_prefix('%')?.to_ascii_uppercase();
    let (is_input, rest) = match (upper.strip_prefix("IB"), upper.strip_prefix("QB")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return None,
    };
    let is_plain = !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
        && (rest.len() == 1 || !rest.starts_with('0'));
    if !is_plain {
        return None;
    }
    let byte: u8 = rest.parse().ok()?;
    if byte > 7 {
        return None;
    }
    let start = u16::from(byte) * 8;
    Some(BitSpan {
        is_input,
        start,
        end: start + 7,
    })
}

/// Parses IEC address range syntax (`%IX0.0`, `%IX0.0 .. %IX0.7`, `%IW64 .. %IW70`, `%ID80`,
/// or comma-separated lists of those). Returns `None` for empty or descriptive non-address text.
fn parse_address_ranges(text: &str) -> Option<Vec<BitSpan>> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut spans = Vec::new();
    for segment in trimmed.split(',') {
        let segment = segment.trim();
        if segment.is_empty() {
            return None;
        }
        let span = if let Some((left, right)) = segment.split_once("..") {
            let right = right.trim().trim_start_matches('=');
            let a = parse_endpoint(left)?;
            let b = parse_endpoint(right)?;
            if a.is_input != b.is_input {
                return None;
            }
            BitSpan {
                is_input: a.is_input,
                start: a.start.min(b.start),
                end: a.end.max(b.end),
            }
        } else if let Some((left, right)) = segment.split_once('-') {
            let a = parse_endpoint(left)?;
            let b = parse_endpoint(right)?;
            if a.is_input != b.is_input {
                return None;
            }
            BitSpan {
                is_input: a.is_input,
                start: a.start.min(b.start),
                end: a.end.max(b.end),
            }
        } else {
            parse_endpoint(segment)?
        };
        spans.push(span);
    }
    (!spans.is_empty()).then_some(spans)
}

/// Checks a rack and gives its modules in slot order. With a `fieldbus`, `ethercat` or `modbus`,
/// the modules of the other bus are problems too. All problems are reported.
pub fn check(slots: &[RackSlot], fieldbus: Option<&str>) -> Result<Vec<Device>, Vec<RackProblem>> {
    let mut order: Vec<usize> = (0..slots.len()).collect();
    order.sort_by_key(|&i| slots[i].slot);

    let mut problems = Vec::new();
    let mut devices = Vec::new();
    let mut used = Used::default();
    let mut numbers = HashSet::new();
    let mut next = Some(0);
    let mut declared_ranges: Vec<(u32, Vec<BitSpan>)> = Vec::new();
    for index in order {
        let slot = &slots[index];
        let number = slot.slot;
        let mut problem = |number, message| {
            problems.push(RackProblem {
                index,
                number,
                message,
            })
        };
        if !numbers.insert(number) {
            problem(true, format!("slot {number} is used twice"));
        } else if let Some(missing) = next {
            next = number.checked_add(1);
            if number != missing {
                problem(
                    true,
                    format!(
                        "slot {number}: slot {missing} is missing, slot numbers count up from 0 \
                         without gaps"
                    ),
                );
                next = None; // report one gap only
            }
        }

        let name = slot.module.trim();
        if is_safety(name) {
            problem(
                false,
                format!(
                    "slot {number}: module {name:?} is a safety terminal. Safety terminals are \
                     not supported and must not be read as ordinary I/O"
                ),
            );
            continue;
        }
        let is_cpu = name.to_ascii_uppercase().contains("CPU");
        if number == 0 {
            if !is_cpu {
                problem(
                    false,
                    format!("slot 0: module {name:?} is not a CPU, but slot 0 is its place"),
                );
            }
            continue;
        }
        if is_cpu {
            problem(false, format!("slot {number}: the CPU belongs in slot 0"));
            continue;
        }
        let module = match module(name, &slot.address_range) {
            Some(Ok(module)) => module,
            Some(Err(message)) => {
                problem(false, format!("slot {number}: {message}"));
                continue;
            }
            None => {
                let known = known();
                problem(
                    false,
                    format!("slot {number}: module {name:?} is not known. Known are {known}"),
                );
                continue;
            }
        };
        match (fieldbus, module) {
            (Some("ethercat"), Module::Modbus(_)) => problem(
                false,
                format!("slot {number} is a Modbus device, but the fieldbus is ethercat"),
            ),
            (Some("modbus"), Module::Modbus(_)) => {}
            (Some("modbus"), _) => problem(
                false,
                format!("slot {number}: {name} is an EtherCAT module, but the fieldbus is modbus"),
            ),
            _ => {}
        }
        if let Err(message) = used.add(number, name, module) {
            problem(false, format!("slot {number}: {message}"));
        }
        if !matches!(module, Module::Modbus(_)) {
            if let Some(spans) = parse_address_ranges(&slot.address_range) {
                if let Some((other_slot, _)) = declared_ranges
                    .iter()
                    .find(|(_, prev)| spans.iter().any(|a| prev.iter().any(|b| a.overlaps(*b))))
                {
                    problem(
                        false,
                        format!(
                            "slot {number}: address_range {:?} overlaps with slot {other_slot}",
                            slot.address_range.trim()
                        ),
                    );
                }
                declared_ranges.push((number, spans));
            }
        }
        devices.push(Device {
            slot: number,
            name: name.to_string(),
            module,
        });
    }
    if problems.is_empty() {
        Ok(devices)
    } else {
        Err(problems)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(slot: u32, module: &str, address_range: &str) -> RackSlot {
        RackSlot {
            slot,
            module: module.to_string(),
            part_number: String::new(),
            role: String::new(),
            address_range: address_range.to_string(),
            description: String::new(),
            vendor_id: None,
            product_code: None,
            revision: None,
        }
    }

    #[test]
    fn non_overlapping_address_ranges_pass() {
        let slots = vec![
            slot(0, "IPC-CPU", ""),
            slot(1, "EK1100", ""),
            slot(2, "EL1008", "%IX0.0 .. %IX0.7"),
            slot(3, "EL1008", "%IX1.0 .. %IX1.7"),
            slot(4, "EL2008", "%QX0.0 .. %QX0.7"),
            slot(5, "EL3004", "%IW64 .. %IW70"),
            slot(6, "EL3004", "%IW72 .. %IW78"),
            slot(7, "EL4004", "%QW64 .. %QW70"),
            slot(8, "EL5101", "%ID80"),
            slot(9, "EL5101", "%ID84"),
        ];
        assert!(check(&slots, Some("ethercat")).is_ok());
    }

    #[test]
    fn overlapping_digital_ranges_are_rejected() {
        let slots = vec![
            slot(0, "IPC-CPU", ""),
            slot(1, "EL1008", "%IX0.0 .. %IX0.7"),
            slot(2, "EL1008", "%IX0.4 .. %IX1.3"),
        ];
        let problems = check(&slots, Some("ethercat")).unwrap_err();
        assert_eq!(problems.len(), 1);
        assert_eq!(
            problems[0].message,
            "slot 2: address_range \"%IX0.4 .. %IX1.3\" overlaps with slot 1"
        );
    }

    #[test]
    fn overlapping_analog_and_encoder_ranges_are_rejected() {
        let analog = vec![
            slot(0, "IPC-CPU", ""),
            slot(1, "EL3004", "%IW64 .. %IW70"),
            slot(2, "EL3002", "%IW70 .. %IW72"),
        ];
        let problems = check(&analog, Some("ethercat")).unwrap_err();
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].message.contains("overlaps with slot 1"),
            "{}",
            problems[0].message
        );

        let encoders = vec![
            slot(0, "IPC-CPU", ""),
            slot(1, "EL5101", "%ID80"),
            slot(2, "EL5101", "%ID80"),
        ];
        let problems = check(&encoders, Some("ethercat")).unwrap_err();
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].message.contains("overlaps with slot 1"),
            "{}",
            problems[0].message
        );
    }

    #[test]
    fn descriptive_non_address_text_is_ignored() {
        let slots = vec![
            slot(0, "IPC-CPU", ""),
            slot(1, "EL1008", "field inputs"),
            slot(2, "EL1008", "field inputs"),
        ];
        assert!(check(&slots, Some("sim")).is_ok());
    }
}
