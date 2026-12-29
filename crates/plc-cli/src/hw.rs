//! `plcctl hw`: hardware discovery and `hardware.toml` generation.

use std::path::Path;

use plc_fieldbus::scan::{render_hardware_toml, scan_interface, ScannedDevice};
use serde::Serialize;

use crate::args::HwCommand;
use crate::output::Outcome;
use crate::project::write_atomically;

#[derive(Serialize)]
struct DeviceSummary {
    slot: u32,
    position: u16,
    name: String,
    vendor_id: u32,
    product_code: u32,
    revision: u32,
    input_bytes: usize,
    output_bytes: usize,
}

impl From<&ScannedDevice> for DeviceSummary {
    fn from(device: &ScannedDevice) -> Self {
        Self {
            slot: u32::from(device.position) + 1,
            position: device.position,
            name: device.name.clone(),
            vendor_id: device.vendor_id,
            product_code: device.product_code,
            revision: device.revision,
            input_bytes: device.input_bytes,
            output_bytes: device.output_bytes,
        }
    }
}

pub fn run(command: HwCommand) -> Outcome {
    match command {
        HwCommand::Scan { interface, output } => scan_command(&interface, output.as_deref()),
    }
}

fn scan_command(interface: &str, output: Option<&Path>) -> Outcome {
    let devices = match scan_interface(interface) {
        Ok(devices) => devices,
        Err(message) => {
            return Outcome::ok().field("interface", interface).fail(message);
        }
    };
    finish_scan(interface, output, &devices)
}

fn finish_scan(interface: &str, output: Option<&Path>, devices: &[ScannedDevice]) -> Outcome {
    let toml = render_hardware_toml(interface, devices);
    let summaries: Vec<DeviceSummary> = devices.iter().map(DeviceSummary::from).collect();
    let outcome = Outcome::ok()
        .field("interface", interface)
        .field("devices", &summaries)
        .field("toml", &toml);

    match output {
        Some(path) => {
            let target = if path.parent().is_some_and(|p| p.as_os_str().is_empty()) {
                Path::new(".").join(path)
            } else {
                path.to_path_buf()
            };
            if let Err(e) = write_atomically(&target, toml.as_bytes()) {
                return outcome.fail(format!("cannot write {}: {e}", path.display()));
            }
            let noun = if devices.len() == 1 {
                "device"
            } else {
                "devices"
            };
            outcome
                .field("output", path.display().to_string())
                .text(format!(
                    "wrote {} ({} {noun})",
                    path.display(),
                    devices.len()
                ))
        }
        None => outcome.text(&toml),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::process::ExitCode;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;

    fn sample_devices() -> Vec<ScannedDevice> {
        vec![
            ScannedDevice {
                position: 0,
                name: "EK1100".to_string(),
                vendor_id: 0x0000_0002,
                product_code: 0x044c_2c52,
                revision: 0x0012_0000,
                input_bytes: 0,
                output_bytes: 0,
            },
            ScannedDevice {
                position: 1,
                name: "EL1008".to_string(),
                vendor_id: 0x0000_0002,
                product_code: 0x03f0_3052,
                revision: 0x0012_0000,
                input_bytes: 1,
                output_bytes: 0,
            },
        ]
    }

    #[test]
    fn finish_scan_writes_valid_toml_file_atomically() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("plc-hw-scan-{}-{stamp}", std::process::id()));
        let file = dir.join("hardware.toml");

        let outcome = finish_scan("eth0", Some(&file), &sample_devices());
        assert_eq!(outcome.emit(true), ExitCode::SUCCESS);

        let written = fs::read_to_string(&file).unwrap();
        let parsed: toml::Value = toml::from_str(&written).unwrap();
        assert_eq!(parsed["format_version"].as_integer(), Some(1));
        let slots = parsed["rack"]["slots"].as_array().unwrap();
        assert_eq!(slots.len(), 3);
        assert_eq!(slots[0]["slot"].as_integer(), Some(0));
        assert_eq!(slots[1]["module"].as_str(), Some("EK1100"));
        assert_eq!(slots[2]["address_range"].as_str(), Some("%IX0.0 .. %IX0.7"));

        let _ = fs::remove_dir_all(&dir);
    }
}
