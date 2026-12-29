//! EtherCAT bus discovery and `hardware.toml` generation (`plcctl hw scan`).
//!
//! Discovery only moves the bus to `PRE-OP` (with PDI layout mapped) so input and output
//! byte counts can be inspected without ever entering `SAFE-OP` or `OP`, then steps all
//! devices back to `INIT`.

use std::fmt::Write as _;

/// One EtherCAT subdevice discovered on the physical ring.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScannedDevice {
    /// 0-based position on the EtherCAT ring (`slot = position + 1`).
    pub position: u16,
    /// Terminal or drive model name reported by the device EEPROM.
    pub name: String,
    /// EtherCAT vendor ID (e.g. `0x0000_0002` for Beckhoff).
    pub vendor_id: u32,
    /// EtherCAT product code.
    pub product_code: u32,
    /// EtherCAT revision number.
    pub revision: u32,
    /// Process data input length in bytes.
    pub input_bytes: usize,
    /// Process data output length in bytes.
    pub output_bytes: usize,
}

const KNOWN_COUPLERS: [&str; 7] = [
    "EK1100",
    "EK1101",
    "EK1101-0080",
    "EK1110",
    "EK1122",
    "EK1521",
    "EK1541",
];

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum DeviceKind {
    Coupler,
    DigitalInput,
    DigitalOutput,
    AnalogInput,
    AnalogOutput,
    Encoder,
    Drive,
}

#[derive(Default)]
struct AddressAllocator {
    di_bytes: usize,
    dq_bytes: usize,
    ai_channels: usize,
    aq_channels: usize,
    encoders: usize,
}

impl AddressAllocator {
    fn assign(&mut self, device: &ScannedDevice) -> (&'static str, Option<String>) {
        match classify(device) {
            DeviceKind::Coupler => ("Bus Coupler", None),
            DeviceKind::Drive => ("Drive", None),
            DeviceKind::Encoder => {
                let byte = 80 + 4 * self.encoders;
                self.encoders += 1;
                ("Encoder / Counter", Some(format!("%ID{byte}")))
            }
            DeviceKind::AnalogInput => {
                // Standard Beckhoff EL3xxx TxPDO is 4 bytes/channel (`StatusAndI16`).
                // Fall back to 2 bytes/channel if a compact 1-channel module reports 2 bytes.
                let channels = if device.input_bytes >= 4 {
                    device.input_bytes / 4
                } else if device.input_bytes >= 2 {
                    device.input_bytes / 2
                } else {
                    0
                };
                if channels == 0 {
                    return ("Analog Input", None);
                }
                let first = 64 + 2 * self.ai_channels;
                let last = 64 + 2 * (self.ai_channels + channels - 1);
                self.ai_channels += channels;
                let range = if channels == 1 {
                    format!("%IW{first}")
                } else {
                    format!("%IW{first} .. %IW{last}")
                };
                ("Analog Input", Some(range))
            }
            DeviceKind::AnalogOutput => {
                // Standard Beckhoff EL4xxx RxPDO is 2 bytes/channel (`CompactI16`).
                let channels = device.output_bytes / 2;
                if channels == 0 {
                    return ("Analog Output", None);
                }
                let first = 64 + 2 * self.aq_channels;
                let last = 64 + 2 * (self.aq_channels + channels - 1);
                self.aq_channels += channels;
                let range = if channels == 1 {
                    format!("%QW{first}")
                } else {
                    format!("%QW{first} .. %QW{last}")
                };
                ("Analog Output", Some(range))
            }
            DeviceKind::DigitalInput => {
                let bytes = device.input_bytes.max(1);
                let start = self.di_bytes;
                let end = start + bytes - 1;
                self.di_bytes += bytes;
                ("Digital Input", Some(format!("%IX{start}.0 .. %IX{end}.7")))
            }
            DeviceKind::DigitalOutput => {
                let bytes = device.output_bytes.max(1);
                let start = self.dq_bytes;
                let end = start + bytes - 1;
                self.dq_bytes += bytes;
                (
                    "Digital Output",
                    Some(format!("%QX{start}.0 .. %QX{end}.7")),
                )
            }
        }
    }
}

fn is_el_series(base: &str, digit: u8) -> bool {
    let bytes = base.as_bytes();
    bytes.len() >= 4
        && bytes[0] == b'E'
        && bytes[1] == b'L'
        && bytes[2] == digit
        && bytes[3].is_ascii_digit()
}

fn classify(device: &ScannedDevice) -> DeviceKind {
    let upper = device.name.trim().to_ascii_uppercase();
    let base = upper.split('-').next().unwrap_or(&upper);

    if KNOWN_COUPLERS.contains(&upper.as_str()) || KNOWN_COUPLERS.contains(&base) {
        return DeviceKind::Coupler;
    }
    if upper.starts_with("CIA402") {
        return DeviceKind::Drive;
    }
    if device.input_bytes == 0 && device.output_bytes == 0 {
        return DeviceKind::Coupler;
    }
    if matches!(base, "EL5001" | "EL5101") {
        return DeviceKind::Encoder;
    }
    if is_el_series(base, b'3') {
        return DeviceKind::AnalogInput;
    }
    if is_el_series(base, b'4') {
        return DeviceKind::AnalogOutput;
    }
    if is_el_series(base, b'1') || (device.input_bytes > 0 && device.output_bytes == 0) {
        return DeviceKind::DigitalInput;
    }
    if is_el_series(base, b'2') || (device.output_bytes > 0 && device.input_bytes == 0) {
        return DeviceKind::DigitalOutput;
    }
    DeviceKind::Drive
}

fn sanitize_comment(text: &str) -> String {
    text.chars()
        .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
        .collect()
}

fn escape_toml_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 || c == '\x7f' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// Renders a commented `hardware.toml` document with `[[rack.slots]]` entries and computed
/// IEC 61131-3 start addresses matching `plc-project::rack` and `plc-vm::memory` (`R-10.4.2`).
pub fn render_hardware_toml(interface: &str, devices: &[ScannedDevice]) -> String {
    let mut out = String::new();
    let iface_comment = sanitize_comment(interface.trim());
    let _ = writeln!(
        out,
        "# Generated by `plcctl hw scan --interface {iface_comment}`"
    );
    let _ = writeln!(
        out,
        "# Start addresses follow the IEC 61131-3 process image layout (R-10.4.2)."
    );
    out.push('\n');
    let _ = writeln!(out, "format_version = 1");
    out.push('\n');
    let _ = writeln!(out, "[[rack.slots]]");
    let _ = writeln!(out, "slot = 0");
    let _ = writeln!(out, "module = \"IPC-CPU\"");
    let _ = writeln!(out, "role = \"CPU / EtherCAT Master\"");

    let mut ordered: Vec<&ScannedDevice> = devices.iter().collect();
    ordered.sort_by_key(|d| d.position);

    let mut allocator = AddressAllocator::default();
    for device in ordered {
        let slot = u32::from(device.position) + 1;
        let (role, address_range) = allocator.assign(device);
        let module = escape_toml_string(device.name.trim());

        out.push('\n');
        let _ = writeln!(out, "[[rack.slots]]");
        let _ = writeln!(out, "slot = {slot}");
        let _ = writeln!(out, "module = \"{module}\"");
        let _ = writeln!(out, "vendor_id = 0x{:08x}", device.vendor_id);
        let _ = writeln!(out, "product_code = 0x{:08x}", device.product_code);
        let _ = writeln!(out, "revision = 0x{:08x}", device.revision);
        let _ = writeln!(out, "role = \"{role}\"");
        if let Some(range) = address_range {
            let _ = writeln!(out, "address_range = \"{range}\"");
        }
    }

    out
}

/// Scans an EtherCAT network interface up to `PRE-OP` (with PDI sizes mapped), reads every
/// subdevice's identity and I/O byte lengths, and returns all devices back to `INIT`.
///
/// Outputs are never enabled during a scan.
#[cfg(all(feature = "ethercat", target_os = "linux"))]
pub fn scan_interface(interface: &str) -> Result<Vec<ScannedDevice>, String> {
    use std::time::Duration;

    use ethercrab::std::{ethercat_now, tx_rx_task};
    use ethercrab::{MainDevice, MainDeviceConfig, PduStorage, Timeouts};
    use futures_lite::future::{block_on, or};

    const MAX_SUBDEVICES: usize = 32;
    const MAX_PDU_DATA: usize = PduStorage::element_size(1100);
    const MAX_FRAMES: usize = 32;
    const MAX_PDI_LEN: usize = 256;

    if interface.trim().is_empty() {
        return Err("network interface name must not be empty".to_string());
    }

    let storage = Box::new(PduStorage::<MAX_FRAMES, MAX_PDU_DATA>::new());
    let (tx, rx, pdu_loop) = storage
        .try_split()
        .map_err(|()| "EtherCAT PDU storage is already in use".to_string())?;
    let timeouts = Timeouts {
        wait_loop_delay: Duration::from_millis(2),
        state_transition: Duration::from_secs(5),
        mailbox_response: Duration::from_millis(1000),
        pdu: Duration::from_millis(200),
        ..Timeouts::default()
    };
    let main_device = MainDevice::new(pdu_loop, timeouts, MainDeviceConfig::default());
    let tx_rx =
        tx_rx_task(interface, tx, rx).map_err(|e| format!("EtherCAT on {interface}: {e}"))?;

    let scan = async {
        let group = main_device
            .init_single_group::<MAX_SUBDEVICES, MAX_PDI_LEN>(ethercat_now)
            .await
            .map_err(|e| format!("EtherCAT on {interface}: {e}"))?;
        let group = group
            .into_pre_op_pdi(&main_device)
            .await
            .map_err(|e| format!("EtherCAT on {interface}: {e}"))?;
        let devices = group
            .iter(&main_device)
            .enumerate()
            .map(|(index, sd)| {
                let id = sd.identity();
                ScannedDevice {
                    position: index as u16,
                    name: sd.name().to_string(),
                    vendor_id: id.vendor_id,
                    product_code: id.product_id,
                    revision: id.revision,
                    input_bytes: sd.inputs_raw().len(),
                    output_bytes: sd.outputs_raw().len(),
                }
            })
            .collect();
        let _ = group.into_init(&main_device).await;
        Ok(devices)
    };

    let pump = async move {
        match tx_rx.await {
            Ok(_) => Err(format!(
                "EtherCAT on {interface}: frame loop ended unexpectedly"
            )),
            Err(e) => Err(format!("EtherCAT on {interface}: {e}")),
        }
    };

    block_on(or(scan, pump))
}

/// Scans an EtherCAT network interface.
///
/// Requires Linux and a build compiled with `--features ethercat`.
#[cfg(not(all(feature = "ethercat", target_os = "linux")))]
pub fn scan_interface(_interface: &str) -> Result<Vec<ScannedDevice>, String> {
    Err("EtherCAT bus scanning requires Linux and a build with --features ethercat".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(
        position: u16,
        name: &str,
        product_code: u32,
        input_bytes: usize,
        output_bytes: usize,
    ) -> ScannedDevice {
        ScannedDevice {
            position,
            name: name.to_string(),
            vendor_id: 0x0000_0002,
            product_code,
            revision: 0x0012_0000,
            input_bytes,
            output_bytes,
        }
    }

    #[test]
    fn renders_full_rack_with_expected_roles_and_iec_addresses() {
        let devices = vec![
            dev(0, "EK1100", 0x044c_2c52, 0, 0),
            dev(1, "EL1008", 0x03f0_3052, 1, 0),
            dev(2, "EL1809", 0x0711_3052, 2, 0),
            dev(3, "EL2008", 0x07d8_3052, 0, 1),
            dev(4, "EL3004", 0x0bbc_3052, 16, 0),
            dev(5, "EL4004", 0x0fa4_3052, 0, 8),
            dev(6, "EL5101", 0x13ed_3052, 10, 6),
            dev(7, "EL5001", 0x1389_3052, 6, 0),
            dev(8, "CiA402-Axis1", 0x0001_0001, 15, 13),
        ];

        let rendered = render_hardware_toml("enp2s0", &devices);
        assert!(rendered.starts_with("# Generated by `plcctl hw scan --interface enp2s0`\n"));
        assert!(rendered.contains("format_version = 1\n"));

        // Slot 0 CPU
        assert!(rendered.contains(
            "[[rack.slots]]\nslot = 0\nmodule = \"IPC-CPU\"\nrole = \"CPU / EtherCAT Master\"\n"
        ));

        // Slot 1 Coupler: no address_range
        let slot1 = rendered
            .split("[[rack.slots]]")
            .find(|s| s.contains("slot = 1\n"))
            .unwrap();
        assert!(slot1.contains("module = \"EK1100\""));
        assert!(slot1.contains("vendor_id = 0x00000002"));
        assert!(slot1.contains("product_code = 0x044c2c52"));
        assert!(slot1.contains("revision = 0x00120000"));
        assert!(slot1.contains("role = \"Bus Coupler\""));
        assert!(!slot1.contains("address_range"));

        // Slot 2 EL1008 -> %IX0.0 .. %IX0.7
        assert!(rendered.contains(
            "slot = 2\nmodule = \"EL1008\"\nvendor_id = 0x00000002\nproduct_code = 0x03f03052\nrevision = 0x00120000\nrole = \"Digital Input\"\naddress_range = \"%IX0.0 .. %IX0.7\"\n"
        ));

        // Slot 3 EL1809 (2 bytes) -> %IX1.0 .. %IX2.7
        assert!(rendered.contains(
            "slot = 3\nmodule = \"EL1809\"\nvendor_id = 0x00000002\nproduct_code = 0x07113052\nrevision = 0x00120000\nrole = \"Digital Input\"\naddress_range = \"%IX1.0 .. %IX2.7\"\n"
        ));

        // Slot 4 EL2008 -> %QX0.0 .. %QX0.7
        assert!(rendered.contains(
            "slot = 4\nmodule = \"EL2008\"\nvendor_id = 0x00000002\nproduct_code = 0x07d83052\nrevision = 0x00120000\nrole = \"Digital Output\"\naddress_range = \"%QX0.0 .. %QX0.7\"\n"
        ));

        // Slot 5 EL3004 (16 bytes = 4 ch) -> %IW64 .. %IW70
        assert!(rendered.contains(
            "slot = 5\nmodule = \"EL3004\"\nvendor_id = 0x00000002\nproduct_code = 0x0bbc3052\nrevision = 0x00120000\nrole = \"Analog Input\"\naddress_range = \"%IW64 .. %IW70\"\n"
        ));

        // Slot 6 EL4004 (8 bytes = 4 ch) -> %QW64 .. %QW70
        assert!(rendered.contains(
            "slot = 6\nmodule = \"EL4004\"\nvendor_id = 0x00000002\nproduct_code = 0x0fa43052\nrevision = 0x00120000\nrole = \"Analog Output\"\naddress_range = \"%QW64 .. %QW70\"\n"
        ));

        // Slot 7 EL5101 -> %ID80
        assert!(rendered.contains(
            "slot = 7\nmodule = \"EL5101\"\nvendor_id = 0x00000002\nproduct_code = 0x13ed3052\nrevision = 0x00120000\nrole = \"Encoder / Counter\"\naddress_range = \"%ID80\"\n"
        ));

        // Slot 8 EL5001 -> %ID84
        assert!(rendered.contains(
            "slot = 8\nmodule = \"EL5001\"\nvendor_id = 0x00000002\nproduct_code = 0x13893052\nrevision = 0x00120000\nrole = \"Encoder / Counter\"\naddress_range = \"%ID84\"\n"
        ));

        // Slot 9 CiA402 drive -> Drive, no address_range
        let slot9 = rendered
            .split("[[rack.slots]]")
            .find(|s| s.contains("slot = 9\n"))
            .unwrap();
        assert!(slot9.contains("role = \"Drive\""));
        assert!(!slot9.contains("address_range"));
    }

    #[test]
    fn multiple_analog_and_encoder_modules_advance_addresses_without_overlap() {
        let devices = vec![
            dev(0, "EL3001", 1, 4, 0),  // 1 ch -> %IW64
            dev(1, "EL3002", 2, 8, 0),  // 2 ch -> %IW66 .. %IW68
            dev(2, "EL4001", 3, 0, 2),  // 1 ch -> %QW64
            dev(3, "EL4002", 4, 0, 4),  // 2 ch -> %QW66 .. %QW68
            dev(4, "EL5101", 5, 10, 6), // %ID80
            dev(5, "EL5101", 6, 10, 6), // %ID84
            dev(6, "EL5101", 7, 10, 6), // %ID88
            dev(7, "EL5101", 8, 10, 6), // %ID92
        ];

        let rendered = render_hardware_toml("eth0", &devices);
        assert!(rendered.contains("address_range = \"%IW64\"\n"));
        assert!(rendered.contains("address_range = \"%IW66 .. %IW68\"\n"));
        assert!(rendered.contains("address_range = \"%QW64\"\n"));
        assert!(rendered.contains("address_range = \"%QW66 .. %QW68\"\n"));
        assert!(rendered.contains("address_range = \"%ID80\"\n"));
        assert!(rendered.contains("address_range = \"%ID84\"\n"));
        assert!(rendered.contains("address_range = \"%ID88\"\n"));
        assert!(rendered.contains("address_range = \"%ID92\"\n"));
    }

    #[test]
    fn escapes_special_characters_in_device_names() {
        let devices = vec![dev(0, "Custom\"Term\\1", 0x1234, 1, 0)];
        let rendered = render_hardware_toml("eth0\nignored", &devices);
        assert!(rendered.starts_with("# Generated by `plcctl hw scan --interface eth0 ignored`\n"));
        assert!(rendered.contains("module = \"Custom\\\"Term\\\\1\"\n"));
    }

    #[cfg(not(all(feature = "ethercat", target_os = "linux")))]
    #[test]
    fn scan_interface_reports_clear_error_without_linux_ethercat() {
        let err = scan_interface("eth0").unwrap_err();
        assert_eq!(
            err,
            "EtherCAT bus scanning requires Linux and a build with --features ethercat"
        );
    }
}
