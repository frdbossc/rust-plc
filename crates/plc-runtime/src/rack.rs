//! Turns the rack of `machine.toml`, checked by `plc_project::rack`, into the configuration of a
//! fieldbus. Inputs and outputs get their addresses in slot order.

use std::net::SocketAddr;
use std::time::Duration;

use plc_fieldbus::{
    AnalogChannelFormat, AnalogSlaveMapping, DriveSlaveMapping, EncoderFormat, EncoderSlaveMapping,
    EtherCatConfig, IoSlaveMapping, ModbusTcpConfig,
};
use plc_project::rack::{self, Encoder, Module, Size};
use plc_project::RackSlot;

use crate::{AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES, ENCODERS};

use crate::AXES;

// The process image that the project is checked against is the one of the program.
const _: () = assert!(
    rack::DI_BYTES == DI_BYTES
        && rack::DQ_BYTES == DQ_BYTES
        && rack::AI_CHANNELS == AI_CHANNELS
        && rack::AQ_CHANNELS == AQ_CHANNELS
        && rack::ENCODERS == ENCODERS
        && rack::DRIVES == AXES
);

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
    modbus: Option<(u32, SocketAddr)>,
}

impl Rack {
    /// The error has one line per problem.
    pub fn new(slots: &[RackSlot]) -> Result<Rack, String> {
        let devices = rack::check(slots, None).map_err(|problems| {
            let lines: Vec<String> = problems
                .iter()
                .map(|p| format!("machine.toml: {}", p.message))
                .collect();
            lines.join("\n")
        })?;

        let mut rack = Rack::default();
        let mut used = Size::default();
        for device in devices {
            // Slots count up without gaps, and slot 1 is the first device on the line.
            let position =
                u16::try_from(device.slot - 1).map_err(|_| "the slot number is too high")?;
            if !matches!(device.module, Module::Modbus(_)) {
                rack.ethercat
                    .get_or_insert_with(|| format!("slot {}: {}", device.slot, device.name));
            }
            match device.module {
                Module::Coupler => {}
                Module::Modbus(address) => rack.modbus = Some((device.slot, address)),
                Module::Drive => rack.drives.push(position),
                Module::Encoder(encoder) => rack.encoders.push(EncoderSlaveMapping {
                    position,
                    encoder_index: rack.encoders.len(),
                    format: match encoder {
                        Encoder::El5001 => EncoderFormat::BeckhoffEl5001,
                        Encoder::El5101 => EncoderFormat::BeckhoffEl5101,
                    },
                }),
                Module::Io(size) => rack.add_io(position, size, &mut used),
            }
        }
        Ok(rack)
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
        let remote_addr = match address {
            Some(text) => text
                .parse()
                .map_err(|_| format!("{text:?} is not a Modbus address, expected IP:PORT"))?,
            None => self.modbus.map(|(_, address)| address).ok_or(
                "no Modbus device. Add a slot for it in machine.toml, or use --modbus-addr",
            )?,
        };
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

#[cfg(test)]
mod tests;
