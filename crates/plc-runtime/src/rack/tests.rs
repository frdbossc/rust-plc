use super::*;

fn slot(slot: u32, module: &str) -> RackSlot {
    RackSlot {
        slot,
        module: module.to_string(),
        part_number: String::new(),
        role: String::new(),
        address_range: String::new(),
        description: String::new(),
        vendor_id: None,
        product_code: None,
        revision: None,
    }
}

/// The CPU in slot 0, then the modules.
fn slots(modules: &[&str]) -> Vec<RackSlot> {
    std::iter::once("IPC-CPU")
        .chain(modules.iter().copied())
        .zip(0..)
        .map(|(module, n)| {
            let mut slot = slot(n, module);
            if module == "Modbus" {
                slot.address_range = "10.0.0.5:502".to_string();
            }
            slot
        })
        .collect()
}

fn ethercat(modules: &[&str]) -> Result<EtherCatConfig, String> {
    Rack::new(&slots(modules))?.ethercat(EtherCatSettings {
        interface: "eth0".to_string(),
        dc_sync0: true,
        period: Duration::from_micros(500),
        tx_rx_cpu_core: Some(3),
        max_wkc_errors: 4,
    })
}

fn error(modules: &[&str]) -> String {
    ethercat(modules).unwrap_err()
}

#[test]
fn addresses_follow_the_slots() {
    let config = ethercat(&[
        "EK1100", "EL1008", "el1809", "EL2008", "EL3004", "EL3062", "EL4004", "EL5101", "EL5001",
        "CiA402-X", "EL2809",
    ])
    .unwrap();

    let io: Vec<_> = config
        .io_slaves
        .iter()
        .map(|s| (s.position, s.di_offset, s.di_len, s.dq_offset, s.dq_len))
        .collect();
    assert_eq!(
        io,
        [
            (1, 0, 1, 0, 0),
            (2, 1, 2, 0, 0),
            (3, 3, 0, 0, 1),
            (10, 3, 0, 1, 2)
        ]
    );
    let analog: Vec<_> = config
        .analog_slaves
        .iter()
        .map(|s| {
            (
                s.position,
                s.ai_offset,
                s.ai_channels,
                s.aq_offset,
                s.aq_channels,
            )
        })
        .collect();
    assert_eq!(analog, [(4, 0, 4, 0, 0), (5, 4, 2, 0, 0), (6, 6, 0, 0, 4)]);
    let encoders: Vec<_> = config
        .encoder_slaves
        .iter()
        .map(|s| (s.position, s.encoder_index, s.format))
        .collect();
    assert_eq!(
        encoders,
        [
            (7, 0, EncoderFormat::BeckhoffEl5101),
            (8, 1, EncoderFormat::BeckhoffEl5001)
        ]
    );
    assert_eq!(config.drives.len(), 1);
    assert_eq!(config.drives[0].position, 9);
    assert!(config.drives[0].use_dc_sync0);
    // One scan time for everything.
    assert_eq!(config.cycle_period_ns, 500_000);
    assert_eq!(config.drives[0].sync0_period_ns, 500_000);
    assert_eq!(config.tx_rx_cpu_core, Some(3));
    assert!(config
        .validate::<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES>()
        .is_ok());
}

#[test]
fn the_order_in_the_file_does_not_matter() {
    let mut slots = slots(&["EK1100", "EL1008", "EL1809"]);
    slots.reverse();
    let rack = Rack::new(&slots).unwrap();
    assert_eq!((rack.io[0].position, rack.io[0].di_offset), (1, 0));
    assert_eq!((rack.io[1].position, rack.io[1].di_offset), (2, 1));
}

#[test]
fn every_problem_of_the_project_check_is_an_error() {
    let text = error(&["EK1100", "EL9999", "EL1904"]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].starts_with("machine.toml: slot 2: module \"EL9999\" is not known"));
    assert!(lines[1].starts_with("machine.toml: slot 3: module \"EL1904\" is a safety"));
}

#[test]
fn the_modbus_address_comes_from_the_rack_or_the_command_line() {
    let mut device = slot(1, "Modbus TCP remote I/O");
    device.address_range = "10.0.0.5:502".to_string();
    let rack = || Rack::new(&[slot(0, "CPU"), device.clone()]).unwrap();
    let config = rack().modbus(None, 3).unwrap();
    assert_eq!(config.remote_addr.to_string(), "10.0.0.5:502");
    let config = rack().modbus(Some("127.0.0.1:1502".into()), 3).unwrap();
    assert_eq!(config.remote_addr.to_string(), "127.0.0.1:1502");

    let empty = || Rack::new(&[]).unwrap();
    assert!(empty()
        .modbus(None, 3)
        .unwrap_err()
        .contains("--modbus-addr"));
    let text = empty().modbus(Some("plc:502".into()), 3).unwrap_err();
    assert!(text.contains("expected IP:PORT"));
}

#[test]
fn modules_of_another_bus_are_errors() {
    let text = error(&["EK1100", "Modbus"]);
    assert!(text.contains("slot 2 is a Modbus device"), "{text}");
    let rack = Rack::new(&slots(&["EK1100"])).unwrap();
    let text = rack.modbus(Some("127.0.0.1:502".into()), 3).unwrap_err();
    assert!(
        text.contains("slot 1: EK1100 is an EtherCAT module"),
        "{text}"
    );
}

#[test]
fn ethercat_needs_an_interface() {
    let text = Rack::new(&[])
        .unwrap()
        .ethercat(EtherCatSettings {
            interface: String::new(),
            dc_sync0: false,
            period: Duration::from_millis(1),
            tx_rx_cpu_core: None,
            max_wkc_errors: 3,
        })
        .unwrap_err();
    assert!(text.contains("--interface"));
}
