//! Turns the rack of `machine.toml` into the configuration of a fieldbus.
//!
//! Slot 0 is the CPU. Slot `n` is the `n`th device on the EtherCAT line. Inputs and outputs get
//! their addresses in slot order. A module that isn't known here is an error: ignoring it would
//! shift the addresses behind it, or leave I/O dead.

use std::net::SocketAddr;
use std::time::Duration;

use plc_fieldbus::{
    AnalogChannelFormat, AnalogSlaveMapping, DriveSlaveMapping, EncoderFormat, EncoderSlaveMapping,
    EtherCatConfig, IoSlaveMapping, ModbusTcpConfig,
};
use plc_project::RackSlot;
use plc_vm::{AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES, ENCODERS};

use crate::AXES;

const KNOWN: &str = "EK1xxx couplers; EL1002, EL1004, EL1008, EL1012, EL1014, EL1018, EL1809, \
     EL1819; EL2002, EL2004, EL2008, EL2022, EL2024, EL2809; EL3002, EL3004, EL3008, EL3052, \
     EL3054, EL3058, EL3062, EL3064, EL3068, EL3102, EL3104, EL3202, EL3204; EL4002, EL4004, \
     EL4008, EL4032, EL4034, EL4038, EL4102, EL4104; EL5001, EL5101; CiA402 drives; Modbus \
     devices";

/// How much of the process image something takes. Digital in bytes, the rest in channels.
#[derive(Copy, Clone, Default)]
struct Size {
    di: usize,
    dq: usize,
    ai: usize,
    aq: usize,
}

enum Module {
    Coupler,
    Io(Size),
    Encoder(EncoderFormat),
    Drive,
    /// Its address is in `address_range`.
    Modbus,
}

fn module(name: &str) -> Option<Module> {
    let upper = name.trim().to_ascii_uppercase();
    if upper.starts_with("CIA402") {
        return Some(Module::Drive);
    }
    if upper.contains("MODBUS") {
        return Some(Module::Modbus);
    }
    // A variant such as EL1008-0010 has the same process data.
    let base = match upper.split_once('-') {
        Some((base, variant)) if variant.bytes().all(|b| b.is_ascii_digit()) => base,
        Some(_) => return None,
        None => &upper,
    };
    if let Some(number) = base.strip_prefix("EK1") {
        let known = number.len() == 3 && number.bytes().all(|b| b.is_ascii_digit());
        return known.then_some(Module::Coupler);
    }
    let none = Size::default();
    let size = match base {
        "EL1002" | "EL1004" | "EL1008" | "EL1012" | "EL1014" | "EL1018" => Size { di: 1, ..none },
        "EL1809" | "EL1819" => Size { di: 2, ..none },
        "EL2002" | "EL2004" | "EL2008" | "EL2022" | "EL2024" => Size { dq: 1, ..none },
        "EL2809" => Size { dq: 2, ..none },
        "EL3002" | "EL3052" | "EL3062" | "EL3102" | "EL3202" => Size { ai: 2, ..none },
        "EL3004" | "EL3054" | "EL3064" | "EL3104" | "EL3204" => Size { ai: 4, ..none },
        "EL3008" | "EL3058" | "EL3068" => Size { ai: 8, ..none },
        "EL4002" | "EL4032" | "EL4102" => Size { aq: 2, ..none },
        "EL4004" | "EL4034" | "EL4104" => Size { aq: 4, ..none },
        "EL4008" | "EL4038" => Size { aq: 8, ..none },
        "EL5001" => return Some(Module::Encoder(EncoderFormat::BeckhoffEl5001)),
        "EL5101" => return Some(Module::Encoder(EncoderFormat::BeckhoffEl5101)),
        _ => return None,
    };
    Some(Module::Io(size))
}

/// What the EtherCAT configuration needs besides the rack.
pub struct EtherCatSettings {
    pub interface: String,
    pub dc_sync0: bool,
    pub period: Duration,
    pub tx_rx_cpu_core: Option<usize>,
    pub max_wkc_errors: u32,
}

/// A checked rack.
#[derive(Debug, Default)]
pub struct Rack {
    io: Vec<IoSlaveMapping>,
    analog: Vec<AnalogSlaveMapping>,
    encoders: Vec<EncoderSlaveMapping>,
    /// Positions on the EtherCAT line.
    drives: Vec<u16>,
    /// The first EtherCAT device, for messages.
    ethercat: Option<String>,
    /// Slot and address.
    modbus: Option<(u32, String)>,
}

impl Rack {
    /// The error has one line per problem.
    pub fn new(slots: &[RackSlot]) -> Result<Rack, String> {
        let mut slots: Vec<&RackSlot> = slots.iter().collect();
        slots.sort_by_key(|slot| slot.slot);

        let mut rack = Rack::default();
        let mut used = Size::default();
        let mut problems = Vec::new();
        for slot in slots {
            if let Err(problem) = rack.add(slot, &mut used) {
                problems.push(format!("machine.toml: slot {}: {problem}", slot.slot));
            }
        }
        if problems.is_empty() {
            Ok(rack)
        } else {
            Err(problems.join("\n"))
        }
    }

    fn add(&mut self, slot: &RackSlot, used: &mut Size) -> Result<(), String> {
        let name = slot.module.trim();
        let is_cpu = name.to_ascii_uppercase().contains("CPU");
        let Some(position) = slot.slot.checked_sub(1) else {
            return if is_cpu {
                Ok(())
            } else {
                Err(format!(
                    "module {name:?} is not a CPU, but slot 0 is its place"
                ))
            };
        };
        if is_cpu {
            return Err("the CPU belongs in slot 0".to_string());
        }
        let position = u16::try_from(position).map_err(|_| "the slot number is too high")?;
        let module = module(name)
            .ok_or_else(|| format!("module {name:?} is not known. Known are: {KNOWN}"))?;
        if !matches!(module, Module::Modbus) {
            self.ethercat
                .get_or_insert_with(|| format!("slot {}: {name}", slot.slot));
        }

        match module {
            Module::Coupler => {}
            Module::Modbus => {
                if let Some((other, _)) = self.modbus {
                    return Err(format!(
                        "slot {other} is a Modbus device already, and only one is supported"
                    ));
                }
                self.modbus = Some((slot.slot, slot.address_range.trim().to_string()));
            }
            Module::Drive => {
                check(self.drives.len(), 1, AXES, name, "drives")?;
                self.drives.push(position);
            }
            Module::Encoder(format) => {
                check(self.encoders.len(), 1, ENCODERS, name, "encoders")?;
                self.encoders.push(EncoderSlaveMapping {
                    position,
                    encoder_index: self.encoders.len(),
                    format,
                });
            }
            Module::Io(size) => {
                check(used.di, size.di, DI_BYTES, name, "digital input bytes")?;
                check(used.dq, size.dq, DQ_BYTES, name, "digital output bytes")?;
                check(used.ai, size.ai, AI_CHANNELS, name, "analog inputs")?;
                check(used.aq, size.aq, AQ_CHANNELS, name, "analog outputs")?;
                self.add_io(position, size, used);
            }
        }
        Ok(())
    }

    fn add_io(&mut self, position: u16, size: Size, used: &mut Size) {
        if size.di + size.dq > 0 {
            self.io.push(IoSlaveMapping {
                position,
                vendor_id: None,
                product_code: None,
                di_offset: used.di,
                di_len: size.di,
                dq_offset: used.dq,
                dq_len: size.dq,
            });
        } else {
            self.analog.push(AnalogSlaveMapping {
                position,
                ai_offset: used.ai,
                ai_channels: size.ai,
                ai_format: AnalogChannelFormat::StatusAndI16,
                aq_offset: used.aq,
                aq_channels: size.aq,
                aq_format: AnalogChannelFormat::CompactI16,
            });
        }
        used.di += size.di;
        used.dq += size.dq;
        used.ai += size.ai;
        used.aq += size.aq;
    }

    pub fn ethercat(self, settings: EtherCatSettings) -> Result<EtherCatConfig, String> {
        if let Some((slot, _)) = self.modbus {
            return Err(format!(
                "machine.toml: slot {slot} is a Modbus device, but the fieldbus is ethercat"
            ));
        }
        if settings.interface.is_empty() {
            return Err(
                "no network interface for EtherCAT. Set interface in machine.toml or --interface"
                    .to_string(),
            );
        }
        let period_ns = settings.period.as_nanos() as u64;
        let drives = self
            .drives
            .iter()
            .enumerate()
            .map(|(axis_index, &position)| DriveSlaveMapping {
                position,
                axis_index,
                use_dc_sync0: settings.dc_sync0,
                sync0_period_ns: period_ns,
                configure_standard_pdos: true,
                vendor_id: None,
                product_code: None,
            })
            .collect();
        Ok(EtherCatConfig {
            interface: settings.interface,
            tx_rx_cpu_core: settings.tx_rx_cpu_core,
            cycle_period_ns: period_ns,
            max_wkc_errors: settings.max_wkc_errors,
            io_slaves: self.io,
            analog_slaves: self.analog,
            encoder_slaves: self.encoders,
            drives,
        })
    }

    /// One device with 8 inputs, 8 outputs, 1 input register and 1 holding register.
    /// `address` replaces the one in the rack.
    pub fn modbus(
        self,
        address: Option<String>,
        max_comm_errors: u32,
    ) -> Result<ModbusTcpConfig, String> {
        if let Some(device) = self.ethercat {
            return Err(format!(
                "machine.toml: {device} is an EtherCAT module, but the fieldbus is modbus"
            ));
        }
        let address = address
            .or(self.modbus.map(|(_, address)| address))
            .ok_or("no Modbus device. Add a slot for it in machine.toml, or use --modbus-addr")?;
        let remote_addr: SocketAddr = address
            .parse()
            .map_err(|_| format!("{address:?} is not a Modbus address, expected IP:PORT"))?;
        Ok(ModbusTcpConfig {
            remote_addr,
            unit_id: 1,
            socket_timeout: Duration::from_millis(50),
            poll_interval: Duration::from_millis(5),
            di_start_addr: 0,
            di_bit_count: 8,
            dq_start_addr: 0,
            dq_bit_count: 8,
            ai_start_addr: 0,
            ai_reg_count: 1,
            aq_start_addr: 0,
            aq_reg_count: 1,
            max_comm_errors,
        })
    }
}

/// Does `more` fit behind `used`?
fn check(used: usize, more: usize, limit: usize, name: &str, what: &str) -> Result<(), String> {
    if used + more <= limit {
        return Ok(());
    }
    Err(format!(
        "{name} does not fit. The PLC has {limit} {what}, and {used} are in use"
    ))
}

#[cfg(test)]
mod tests;
