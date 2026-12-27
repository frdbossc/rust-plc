use super::*;

fn slot(slot: u32, module: &str) -> RackSlot {
    RackSlot {
        slot,
        module: module.to_string(),
        part_number: String::new(),
        role: String::new(),
        address_range: String::new(),
        description: String::new(),
    }
}

/// The CPU in slot 0, then the modules.
fn slots(modules: &[&str]) -> Vec<RackSlot> {
    std::iter::once("IPC-CPU")
        .chain(modules.iter().copied())
        .zip(0..)
        .map(|(module, n)| slot(n, module))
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
        "EK1100",
        "EL1008",
        "el1809",
        "EL2008",
        "EL3004",
        "EL3062",
        "EL4004-0010",
        "EL5101",
        "EL5001",
        "CiA402-X",
        "EL2809",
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
fn unknown_modules_are_errors_and_all_are_named() {
    let text = error(&["EK1100", "EL9999", "EL1008 / EL2008", "", "EL1008-X"]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    assert!(lines[0].starts_with("machine.toml: slot 2: module \"EL9999\" is not known"));
    assert!(lines[1].contains("slot 3"));
    assert!(lines[2].contains("slot 4: module \"\""));
    assert!(lines[3].contains("slot 5"));
}

#[test]
fn every_module_of_the_message_is_known() {
    let names = KNOWN.split([' ', ',', ';']).filter(|w| w.starts_with("EL"));
    let mut count = 0;
    for name in names {
        assert!(module(name).is_some(), "{name}");
        count += 1;
    }
    assert_eq!(count, 37);
}

#[test]
fn the_cpu_is_in_slot_0_only() {
    assert!(error(&["CPU"]).contains("slot 1: the CPU belongs in slot 0"));
    let text = Rack::new(&[slot(0, "EL1008")]).unwrap_err();
    assert!(text.contains("slot 0: module \"EL1008\" is not a CPU"));
}

#[test]
fn more_channels_than_the_image_are_errors() {
    let cases: [(&[&str], &str); 6] = [
        (
            &["EL1809"; 5],
            "slot 5: EL1809 does not fit. The PLC has 8 digital input bytes",
        ),
        (&["EL2809"; 5], "8 digital output bytes"),
        (
            &["EL3004"; 3],
            "slot 3: EL3004 does not fit. The PLC has 8 analog inputs, and 8",
        ),
        (&["EL4004"; 3], "8 analog outputs"),
        (&["EL5101"; 5], "4 encoders"),
        (&["CiA402"; 3], "2 drives"),
    ];
    for (modules, expected) in cases {
        let text = error(modules);
        assert!(text.contains(expected), "{text}");
    }
    assert!(ethercat(&["EL1809"; 4]).is_ok());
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
    assert!(error(&["Modbus", "Modbus"]).contains("only one is supported"));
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
