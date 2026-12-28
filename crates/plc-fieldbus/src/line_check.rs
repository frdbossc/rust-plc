//! Compares the EtherCAT line with the rack of the project before any output can go on.
//!
//! A terminal in the wrong place, or one that is set to other process data, would otherwise give
//! wrong values without an error.

use crate::config::{EncoderFormat, EtherCatConfig};
use crate::pdo::{CIA402_RX_PDO_LEN, CIA402_TX_PDO_LEN};

/// A device as the project has it, also one without process data such as a coupler.
#[derive(Clone, Debug)]
pub struct Terminal {
    pub slot: u32,
    pub name: String,
}

impl Terminal {
    /// Slot 0 is the CPU, so slot 1 is the first device on the line.
    fn position(&self) -> usize {
        self.slot.saturating_sub(1) as usize
    }
}

/// A device as it is on the line. The sizes are in bytes.
#[derive(Clone, Debug)]
pub struct FoundDevice {
    pub name: String,
    pub inputs: usize,
    pub outputs: usize,
}

/// Input and output bytes that the driver uses for the device at `position`.
fn expected_bytes(config: &EtherCatConfig, position: usize) -> (usize, usize) {
    let is_here = |p: u16| usize::from(p) == position;
    let digital = config.io_slaves.iter().filter(|io| is_here(io.position));
    let analog = config.analog_slaves.iter().filter(|a| is_here(a.position));
    let encoders = config.encoder_slaves.iter();
    let encoders = encoders.filter(|e| is_here(e.position));
    let drives = config.drives.iter().filter(|d| is_here(d.position));
    let sizes = digital
        .map(|io| (io.di_len, io.dq_len))
        .chain(analog.map(|a| {
            (
                a.ai_channels * a.ai_format.stride_bytes(),
                a.aq_channels * a.aq_format.stride_bytes(),
            )
        }))
        .chain(encoders.map(|e| match e.format {
            EncoderFormat::BeckhoffEl5101 => (10, 6),
            EncoderFormat::BeckhoffEl5001 => (6, 0),
        }))
        .chain(drives.map(|_| (CIA402_TX_PDO_LEN, CIA402_RX_PDO_LEN)));
    sizes.fold((0, 0), |sum, size| (sum.0 + size.0, sum.1 + size.1))
}

/// Checks that there is a device for each terminal. The error has one line per problem.
pub fn check_positions(terminals: &[Terminal], devices: usize) -> Result<(), String> {
    let missing = terminals.iter().filter(|t| t.position() >= devices);
    result(missing.map(|t| {
        format!(
            "slot {} ({}): there is no device here. The line has {devices}",
            t.slot, t.name
        )
    }))
}

/// Checks that each device has the process data that the driver expects. The error has one line
/// per problem.
pub fn check_process_data(
    config: &EtherCatConfig,
    terminals: &[Terminal],
    found: &[FoundDevice],
) -> Result<(), String> {
    check_positions(terminals, found.len())?;
    result(terminals.iter().filter_map(|t| {
        let device = found.get(t.position())?;
        let (inputs, outputs) = expected_bytes(config, t.position());
        (inputs != device.inputs || outputs != device.outputs).then(|| {
            format!(
                "slot {} ({}): expected {inputs} input and {outputs} output bytes, found {} and \
                 {} in a device that calls itself {:?}",
                t.slot, t.name, device.inputs, device.outputs, device.name
            )
        })
    }))
}

fn result(problems: impl Iterator<Item = String>) -> Result<(), String> {
    let problems: Vec<String> = problems.collect();
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{
        AnalogChannelFormat, AnalogSlaveMapping, DriveSlaveMapping, EncoderSlaveMapping,
        IoSlaveMapping,
    };

    fn analog(position: u16, ai_channels: usize, aq_channels: usize) -> AnalogSlaveMapping {
        AnalogSlaveMapping {
            position,
            ai_offset: 0,
            ai_channels,
            ai_format: AnalogChannelFormat::StatusAndI16,
            aq_offset: 0,
            aq_channels,
            aq_format: AnalogChannelFormat::CompactI16,
        }
    }

    fn digital(position: u16, di_len: usize, dq_len: usize) -> IoSlaveMapping {
        IoSlaveMapping {
            position,
            vendor_id: None,
            product_code: None,
            di_offset: 0,
            di_len,
            dq_offset: 0,
            dq_len,
        }
    }

    fn encoder(position: u16, format: EncoderFormat) -> EncoderSlaveMapping {
        EncoderSlaveMapping {
            position,
            encoder_index: 0,
            format,
        }
    }

    /// Slot, name, input bytes, output bytes: one of each kind.
    const LINE: [(u32, &str, usize, usize); 8] = [
        (1, "EK1100", 0, 0),
        (2, "EL1809", 2, 0),
        (3, "EL2008", 0, 1),
        (4, "EL3104", 16, 0),
        (5, "EL4002", 0, 4),
        (6, "EL5101", 10, 6),
        (7, "EL5001", 6, 0),
        (8, "CiA402", CIA402_TX_PDO_LEN, CIA402_RX_PDO_LEN),
    ];

    fn line() -> (EtherCatConfig, Vec<Terminal>, Vec<FoundDevice>) {
        let config = EtherCatConfig {
            interface: "eth0".to_string(),
            tx_rx_cpu_core: None,
            cycle_period_ns: 1_000_000,
            max_wkc_errors: 3,
            io_slaves: vec![digital(1, 2, 0), digital(2, 0, 1)],
            analog_slaves: vec![analog(3, 4, 0), analog(4, 0, 2)],
            encoder_slaves: vec![
                encoder(5, EncoderFormat::BeckhoffEl5101),
                encoder(6, EncoderFormat::BeckhoffEl5001),
            ],
            drives: vec![DriveSlaveMapping {
                position: 7,
                axis_index: 0,
                use_dc_sync0: false,
                sync0_period_ns: 1_000_000,
                configure_standard_pdos: true,
                vendor_id: None,
                product_code: None,
            }],
        };
        let terminals = LINE.map(|(slot, name, ..)| Terminal {
            slot,
            name: name.to_string(),
        });
        let found = LINE.map(|(_, name, inputs, outputs)| FoundDevice {
            name: name.to_string(),
            inputs,
            outputs,
        });
        (config, terminals.into(), found.into())
    }

    #[test]
    fn a_line_that_matches_is_accepted() {
        let (config, terminals, mut found) = line();
        assert_eq!(check_process_data(&config, &terminals, &found), Ok(()));
        // What comes after the rack is not used.
        found.push(FoundDevice {
            name: "EL2008".to_string(),
            inputs: 0,
            outputs: 1,
        });
        assert_eq!(check_process_data(&config, &terminals, &found), Ok(()));
    }

    #[test]
    fn each_kind_of_device_is_compared_in_both_directions() {
        for (index, (slot, name, inputs, outputs)) in LINE.into_iter().enumerate() {
            for (more_in, more_out) in [(1, 0), (0, 1)] {
                let (config, terminals, mut found) = line();
                found[index].inputs += more_in;
                found[index].outputs += more_out;
                let error = check_process_data(&config, &terminals, &found).unwrap_err();
                let expected = format!(
                    "slot {slot} ({name}): expected {inputs} input and {outputs} output bytes, \
                     found {} and {} in",
                    inputs + more_in,
                    outputs + more_out
                );
                assert!(error.starts_with(&expected), "{error}");
                assert_eq!(error.lines().count(), 1, "{error}");
            }
        }
    }

    #[test]
    fn an_encoder_with_16_bit_process_data_is_refused() {
        let (config, terminals, mut found) = line();
        (found[5].inputs, found[5].outputs) = (5, 3);
        let error = check_process_data(&config, &terminals, &found).unwrap_err();
        assert!(error.contains("slot 6 (EL5101)"), "{error}");
        assert!(error.contains("found 5 and 3"), "{error}");
    }

    #[test]
    fn a_missing_device_is_named_also_a_coupler() {
        let (config, terminals, mut found) = line();
        found.truncate(6);
        let error = check_process_data(&config, &terminals, &found).unwrap_err();
        let lines: Vec<&str> = error.lines().collect();
        assert_eq!(lines.len(), 2, "{error}");
        assert_eq!(
            lines[0],
            "slot 7 (EL5001): there is no device here. The line has 6"
        );
        let error = check_positions(&terminals[..1], 0).unwrap_err();
        assert!(error.starts_with("slot 1 (EK1100)"), "{error}");
    }
}
