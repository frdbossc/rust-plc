//! Integration tests for `plcctl hw scan` and `hardware.toml` generation.

mod common;

use common::plcctl;
use plc_fieldbus::scan::{render_hardware_toml, ScannedDevice};
use plc_project::{rack, RackSlot};

#[test]
fn hw_scan_help_succeeds() {
    let run = plcctl(&["hw", "scan", "--help"]);
    assert_eq!((run.code, run.stderr.as_str()), (0, ""));
    assert!(run.stdout.contains("--interface"), "{}", run.stdout);
    assert!(run.stdout.contains("--output"), "{}", run.stdout);
}

#[test]
fn hw_scan_requires_interface_flag() {
    let run = plcctl(&["hw", "scan"]);
    assert_eq!((run.code, run.stdout.as_str()), (2, ""));
    assert!(run.stderr.contains("--interface"), "{}", run.stderr);

    let run = plcctl(&["hw", "scan", "--json"]);
    assert_eq!(run.code, 2);
    let json = run.json();
    assert_eq!(json["ok"], false);
    assert!(json["error"].as_str().unwrap().contains("--interface"));
}

#[test]
fn hw_scan_returns_structured_error_when_bus_cannot_be_scanned() {
    let run = plcctl(&["hw", "scan", "--interface", "eth0", "--json"]);
    assert_eq!(run.code, 1);
    let json = run.json();
    assert_eq!(json["ok"], false);
    assert_eq!(json["interface"], "eth0");
    let err = json["error"].as_str().unwrap();
    assert!(!err.is_empty(), "{json}");
    #[cfg(not(all(feature = "ethercat", target_os = "linux")))]
    assert!(
        err.contains("requires Linux and a build with --features ethercat"),
        "{err}"
    );

    let run = plcctl(&["hw", "scan", "--interface", "eth0"]);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""));
    assert!(run.stderr.starts_with("error: "), "{}", run.stderr);
}

#[test]
fn rendered_hardware_toml_parses_cleanly_and_matches_rack_rules() {
    let devices = vec![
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
        ScannedDevice {
            position: 2,
            name: "EL1809".to_string(),
            vendor_id: 0x0000_0002,
            product_code: 0x0711_3052,
            revision: 0x0012_0000,
            input_bytes: 2,
            output_bytes: 0,
        },
        ScannedDevice {
            position: 3,
            name: "EL2008".to_string(),
            vendor_id: 0x0000_0002,
            product_code: 0x07d8_3052,
            revision: 0x0012_0000,
            input_bytes: 0,
            output_bytes: 1,
        },
        ScannedDevice {
            position: 4,
            name: "EL3004".to_string(),
            vendor_id: 0x0000_0002,
            product_code: 0x0bbc_3052,
            revision: 0x0012_0000,
            input_bytes: 16,
            output_bytes: 0,
        },
        ScannedDevice {
            position: 5,
            name: "EL4004".to_string(),
            vendor_id: 0x0000_0002,
            product_code: 0x0fa4_3052,
            revision: 0x0012_0000,
            input_bytes: 0,
            output_bytes: 8,
        },
        ScannedDevice {
            position: 6,
            name: "EL5101".to_string(),
            vendor_id: 0x0000_0002,
            product_code: 0x13ed_3052,
            revision: 0x0012_0000,
            input_bytes: 10,
            output_bytes: 6,
        },
        ScannedDevice {
            position: 7,
            name: "CiA402-Servo".to_string(),
            vendor_id: 0x0000_0002,
            product_code: 0x2000_0001,
            revision: 0x0001_0000,
            input_bytes: 15,
            output_bytes: 13,
        },
    ];

    let text = render_hardware_toml("enp2s0", &devices);
    let parsed: toml::Value = toml::from_str(&text).expect("rendered TOML must be valid");
    assert_eq!(parsed["format_version"].as_integer(), Some(1));

    let slots = parsed["rack"]["slots"].as_array().unwrap();
    assert_eq!(slots.len(), devices.len() + 1);

    let expected: &[(i64, &str, &str, Option<&str>)] = &[
        (0, "IPC-CPU", "CPU / EtherCAT Master", None),
        (1, "EK1100", "Bus Coupler", None),
        (2, "EL1008", "Digital Input", Some("%IX0.0 .. %IX0.7")),
        (3, "EL1809", "Digital Input", Some("%IX1.0 .. %IX2.7")),
        (4, "EL2008", "Digital Output", Some("%QX0.0 .. %QX0.7")),
        (5, "EL3004", "Analog Input", Some("%IW64 .. %IW70")),
        (6, "EL4004", "Analog Output", Some("%QW64 .. %QW70")),
        (7, "EL5101", "Encoder / Counter", Some("%ID80")),
        (8, "CiA402-Servo", "Drive", None),
    ];

    let mut rack_slots = Vec::new();
    for (idx, &(slot, module, role, range)) in expected.iter().enumerate() {
        let entry = &slots[idx];
        assert_eq!(entry["slot"].as_integer(), Some(slot));
        assert_eq!(entry["module"].as_str(), Some(module));
        assert_eq!(entry["role"].as_str(), Some(role));
        assert_eq!(entry.get("address_range").and_then(|v| v.as_str()), range);
        let vendor_id = entry
            .get("vendor_id")
            .and_then(|v| v.as_integer())
            .map(|v| v as u32);
        let product_code = entry
            .get("product_code")
            .and_then(|v| v.as_integer())
            .map(|v| v as u32);
        let revision = entry
            .get("revision")
            .and_then(|v| v.as_integer())
            .map(|v| v as u32);
        if slot > 0 {
            assert_eq!(vendor_id, Some(0x0000_0002));
            assert!(product_code.is_some());
            assert!(revision.is_some());
        }
        rack_slots.push(RackSlot {
            slot: slot as u32,
            module: module.to_string(),
            part_number: String::new(),
            role: role.to_string(),
            address_range: range.unwrap_or("").to_string(),
            description: String::new(),
            vendor_id,
            product_code,
            revision,
        });
    }

    // Verify the computed start addresses pass `plc-project::rack::check` without overlaps.
    let checked = rack::check(&rack_slots, Some("ethercat")).expect("rack check must pass");
    assert_eq!(checked.len(), devices.len());

    // Also verify the rendered `[[rack.slots]]` (including hex identity fields) parses via
    // `plc_project::parse_machine` when combined with a `[plc]` table.
    let combined = text.replacen(
        "format_version = 1\n",
        "format_version = 1\n\n[plc]\nname = \"Scanned\"\nfieldbus = \"ethercat\"\ninterface = \"enp2s0\"\n",
        1,
    );
    let parsed_machine = plc_project::parse_machine(&combined).expect("machine.toml must parse");
    assert_eq!(parsed_machine.slots.len(), devices.len() + 1);
    assert_eq!(parsed_machine.slots[1].vendor_id, Some(0x0000_0002));
    assert_eq!(parsed_machine.slots[1].product_code, Some(0x044c_2c52));
    assert_eq!(parsed_machine.slots[1].revision, Some(0x0012_0000));
}
