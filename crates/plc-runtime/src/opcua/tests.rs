use std::path::PathBuf;

use plc_project::{AfterBusFault, Limits, MachineConfig, PlcConfig, Tag};

use super::*;
use crate::bus::BusKind;
use crate::service::Setup;
use crate::state::State;

#[test]
fn variables_tags_and_io_are_there_by_name() {
    let tag = |name: &str, address: &str| Tag {
        name: name.to_string(),
        address: address.to_string(),
        data_type: "INT".to_string(),
        safety: false,
        comment: String::new(),
    };
    let (service, _scan) = Service::new(Setup {
        config: MachineConfig {
            plc: PlcConfig {
                name: "Test".to_string(),
                model: String::new(),
                scan_period_us: 1_000,
                fieldbus: "sim".to_string(),
                interface: String::new(),
                dc_sync0: false,
                after_bus_fault: AfterBusFault::Stay,
            },
            limits: Limits::default(),
            slots: Vec::new(),
        },
        tags: vec![tag("Level", ""), tag("Tank.Raw", "%IW2"), tag("Unused", "")],
        artifact: plc_lang::compile("VAR Level : REAL; Count : INT; On : BOOL; END_VAR").unwrap(),
        period: Duration::from_millis(1),
        start: State::Stop,
        bus: BusKind::Sim,
        sim: None,
        bus_status: None,
        retain_path: PathBuf::new(),
    });

    let port = NonZeroU16::new(4840).unwrap();
    let (server, _runner) = Server::loopback(port, NAMESPACE).unwrap();
    let values = values(&service);
    for (name, value) in &values {
        let node = Node::add(&server, name, value.clone()).unwrap();
        node.set(value.clone());
    }

    let get = |name: &str| values.iter().find(|(n, _)| n == name).map(|(_, v)| v);
    assert_eq!(
        get("PLC.State"),
        Some(&Scalar::Text("STARTING".to_string()))
    );
    assert_eq!(get("Var.Level"), Some(&Scalar::Plc(Value::Real(0.0))));
    assert_eq!(get("Var.Count"), Some(&Scalar::Plc(Value::Int(0))));
    assert_eq!(get("Var.On"), Some(&Scalar::Plc(Value::Bool(false))));
    // A tag and a variable may have the same name.
    assert_eq!(get("Tag.Level"), Some(&Scalar::Plc(Value::Real(0.0))));
    assert_eq!(get("Tag.Tank.Raw"), Some(&Scalar::Plc(Value::Int(0))));
    assert_eq!(get("Tag.Unused"), None);
    for name in ["IO.DI7", "IO.DQ0", "IO.AI7", "IO.AQ0", "IO.ENC3"] {
        assert_eq!(get(name), Some(&Scalar::Plc(Value::Int(0))), "{name}");
    }
}
