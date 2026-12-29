//! Compares the EtherCAT line with the rack of the project before any output can go on.
//!
//! A terminal in the wrong place, or one that is set to other process data, would otherwise give
//! wrong values without an error.

use crate::config::{EncoderFormat, EtherCatConfig};
use crate::pdo::{CIA402_RX_PDO_LEN, CIA402_TX_PDO_LEN};

/// SII identity of an EtherCAT device.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Identity {
    pub vendor_id: u32,
    pub product_code: u32,
    pub revision: u32,
}

/// A device as the project has it, also one without process data such as a coupler.
#[derive(Clone, Debug)]
pub struct Terminal {
    pub slot: u32,
    pub name: String,
    pub vendor_id: Option<u32>,
    pub product_code: Option<u32>,
    pub revision: Option<u32>,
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
    pub identity: Identity,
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

/// Checks that each device matches every configured vendor ID, product code, and revision.
/// Reports every mismatching field per slot and all mismatched slots (one line per slot).
pub fn check_identities(terminals: &[Terminal], found: &[FoundDevice]) -> Result<(), String> {
    check_positions(terminals, found.len())?;
    result(terminals.iter().filter_map(|t| {
        let device = found.get(t.position())?;
        let id = device.identity;
        let mut diffs = Vec::new();
        if let Some(expected) = t.vendor_id {
            if id.vendor_id != expected {
                diffs.push(format!(
                    "vendor 0x{:08X} != expected 0x{:08X}",
                    id.vendor_id, expected
                ));
            }
        }
        if let Some(expected) = t.product_code {
            if id.product_code != expected {
                diffs.push(format!(
                    "product 0x{:08X} != expected 0x{:08X}",
                    id.product_code, expected
                ));
            }
        }
        if let Some(expected) = t.revision {
            if id.revision != expected {
                diffs.push(format!(
                    "revision 0x{:08X} != expected 0x{:08X}",
                    id.revision, expected
                ));
            }
        }
        (!diffs.is_empty()).then(|| {
            format!(
                "slot {} ({}): {} (found {:?})",
                t.slot,
                t.name,
                diffs.join(", "),
                device.name
            )
        })
    }))
}

/// Expected LRW working counter for the discovered devices.
///
/// Under EtherCAT LRW (`ethercrab` `tx_rx`), each subdevice with input process data adds 1
/// (read) and each subdevice with output process data adds 2 (write). A coupler without process
/// data contributes 0.
pub fn expected_wkc(found: &[FoundDevice]) -> u16 {
    found.iter().fold(0u16, |sum, device| {
        let contribution = u16::from(device.inputs > 0) + if device.outputs > 0 { 2 } else { 0 };
        sum.saturating_add(contribution)
    })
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
            vendor_id: None,
            product_code: None,
            revision: None,
        });
        let found = LINE.map(|(_, name, inputs, outputs)| FoundDevice {
            name: name.to_string(),
            identity: Identity::default(),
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
            identity: Identity::default(),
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

    #[test]
    fn matching_and_unspecified_identities_are_accepted() {
        let terminals = vec![
            Terminal {
                slot: 1,
                name: "EK1100".to_string(),
                vendor_id: None,
                product_code: None,
                revision: None,
            },
            Terminal {
                slot: 2,
                name: "EL1008".to_string(),
                vendor_id: Some(0x0000_0002),
                product_code: Some(0x03F0_3052),
                revision: Some(0x0012_0000),
            },
            Terminal {
                slot: 3,
                name: "EL2008".to_string(),
                vendor_id: Some(0x0000_0002),
                product_code: None,
                revision: None,
            },
        ];
        let found = vec![
            FoundDevice {
                name: "EK1100".to_string(),
                identity: Identity {
                    vendor_id: 0x0000_0002,
                    product_code: 0x044C_2C52,
                    revision: 0x0012_0000,
                },
                inputs: 0,
                outputs: 0,
            },
            FoundDevice {
                name: "EL1008".to_string(),
                identity: Identity {
                    vendor_id: 0x0000_0002,
                    product_code: 0x03F0_3052,
                    revision: 0x0012_0000,
                },
                inputs: 1,
                outputs: 0,
            },
            FoundDevice {
                name: "EL2008".to_string(),
                identity: Identity {
                    vendor_id: 0x0000_0002,
                    product_code: 0x07D8_3052,
                    revision: 0x0011_0000,
                },
                inputs: 0,
                outputs: 1,
            },
        ];
        assert_eq!(check_identities(&terminals, &found), Ok(()));
    }

    #[test]
    fn mismatched_vendor_product_and_revision_report_exact_diffs() {
        let expected_el1008 = Terminal {
            slot: 2,
            name: "EL1008".to_string(),
            vendor_id: Some(0x0000_0002),
            product_code: Some(0x03F0_3052),
            revision: Some(0x0012_0000),
        };
        let coupler = FoundDevice {
            name: "EK1100".to_string(),
            identity: Identity::default(),
            inputs: 0,
            outputs: 0,
        };
        let base_found = FoundDevice {
            name: "EL1008".to_string(),
            identity: Identity {
                vendor_id: 0x0000_0002,
                product_code: 0x03F0_3052,
                revision: 0x0012_0000,
            },
            inputs: 1,
            outputs: 0,
        };

        // Individual mismatches
        let mut wrong_vendor = base_found.clone();
        wrong_vendor.identity.vendor_id = 0x0000_0099;
        assert_eq!(
            check_identities(
                std::slice::from_ref(&expected_el1008),
                &[coupler.clone(), wrong_vendor]
            )
            .unwrap_err(),
            "slot 2 (EL1008): vendor 0x00000099 != expected 0x00000002 (found \"EL1008\")"
        );

        let mut wrong_product = base_found.clone();
        wrong_product.identity.product_code = 0x07D8_3052;
        assert_eq!(
            check_identities(
                std::slice::from_ref(&expected_el1008),
                &[coupler.clone(), wrong_product]
            )
            .unwrap_err(),
            "slot 2 (EL1008): product 0x07D83052 != expected 0x03F03052 (found \"EL1008\")"
        );

        let mut wrong_revision = base_found;
        wrong_revision.identity.revision = 0x0011_0000;
        assert_eq!(
            check_identities(
                std::slice::from_ref(&expected_el1008),
                &[coupler.clone(), wrong_revision]
            )
            .unwrap_err(),
            "slot 2 (EL1008): revision 0x00110000 != expected 0x00120000 (found \"EL1008\")"
        );

        // Combined mismatch on one slot
        let wrong_all = FoundDevice {
            name: "EL2008".to_string(),
            identity: Identity {
                vendor_id: 0x0000_0099,
                product_code: 0x07D8_3052,
                revision: 0x0011_0000,
            },
            inputs: 0,
            outputs: 1,
        };
        assert_eq!(
            check_identities(&[expected_el1008], &[coupler, wrong_all]).unwrap_err(),
            "slot 2 (EL1008): vendor 0x00000099 != expected 0x00000002, \
             product 0x07D83052 != expected 0x03F03052, \
             revision 0x00110000 != expected 0x00120000 (found \"EL2008\")"
        );
    }

    #[test]
    fn swapped_terminals_and_missing_slots_are_all_reported() {
        let terminals = vec![
            Terminal {
                slot: 1,
                name: "EL1008".to_string(),
                vendor_id: Some(0x0000_0002),
                product_code: Some(0x03F0_3052),
                revision: Some(0x0012_0000),
            },
            Terminal {
                slot: 2,
                name: "EL2008".to_string(),
                vendor_id: Some(0x0000_0002),
                product_code: Some(0x07D8_3052),
                revision: Some(0x0012_0000),
            },
        ];
        let swapped = vec![
            FoundDevice {
                name: "EL2008".to_string(),
                identity: Identity {
                    vendor_id: 0x0000_0002,
                    product_code: 0x07D8_3052,
                    revision: 0x0012_0000,
                },
                inputs: 0,
                outputs: 1,
            },
            FoundDevice {
                name: "EL1008".to_string(),
                identity: Identity {
                    vendor_id: 0x0000_0002,
                    product_code: 0x03F0_3052,
                    revision: 0x0012_0000,
                },
                inputs: 1,
                outputs: 0,
            },
        ];
        let error = check_identities(&terminals, &swapped).unwrap_err();
        let lines: Vec<&str> = error.lines().collect();
        assert_eq!(lines.len(), 2, "{error}");
        assert_eq!(
            lines[0],
            "slot 1 (EL1008): product 0x07D83052 != expected 0x03F03052 (found \"EL2008\")"
        );
        assert_eq!(
            lines[1],
            "slot 2 (EL2008): product 0x03F03052 != expected 0x07D83052 (found \"EL1008\")"
        );

        let missing_err = check_identities(&terminals, &swapped[..1]).unwrap_err();
        assert_eq!(
            missing_err,
            "slot 2 (EL2008): there is no device here. The line has 1"
        );
    }

    #[test]
    fn expected_wkc_counts_inputs_outputs_and_bidirectional_devices() {
        let dev = |inputs, outputs| FoundDevice {
            name: String::new(),
            identity: Identity::default(),
            inputs,
            outputs,
        };
        assert_eq!(expected_wkc(&[]), 0);
        assert_eq!(expected_wkc(&[dev(0, 0)]), 0); // coupler
        assert_eq!(expected_wkc(&[dev(1, 0)]), 1); // input-only
        assert_eq!(expected_wkc(&[dev(0, 1)]), 2); // output-only
        assert_eq!(expected_wkc(&[dev(10, 6)]), 3); // bidirectional (encoder/drive)

        // Full rack from LINE: EK1100(0) + EL1809(1) + EL2008(2) + EL3104(1)
        // + EL4002(2) + EL5101(3) + EL5001(1) + CiA402(3) = 13.
        let (_, _, found) = line();
        assert_eq!(expected_wkc(&found), 13);
    }
}
