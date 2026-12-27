use std::path::PathBuf;

use plc_project::PlcConfig;
use plc_sim::SimulatedFieldbus;
use serde_json::json;

use super::*;

/// The scan never runs, as when it hangs.
fn without_scan() -> (Service, ScanSide) {
    let period = Duration::from_millis(1);
    Service::new(Setup {
        config: MachineConfig {
            plc: PlcConfig {
                name: "Test".to_string(),
                model: String::new(),
                scan_period_us: 1_000,
                fieldbus: "sim".to_string(),
                interface: String::new(),
                dc_sync0: false,
            },
            slots: Vec::new(),
        },
        tags: Vec::new(),
        artifact: plc_lang::compile("VAR A : INT; END_VAR A := 1;").unwrap(),
        period,
        start: State::Run,
        bus: BusKind::Sim,
        sim: Some(SimulatedFieldbus::new(period).inputs()),
        retain_path: PathBuf::new(),
    })
}

#[test]
fn no_change_succeeds_when_the_scan_does_not_answer() {
    let (service, _scan) = without_scan();
    let inputs = json!({ "%IX0.0": true });
    let program = plc_lang::compile("VAR A : INT; END_VAR A := 2;").unwrap();
    let changes: [&(dyn Fn() -> Result<()> + Sync); 8] = [
        &|| service.command("stop"),
        &|| service.write_variable("A", &json!(1)),
        &|| service.change_program(&program.encode()),
        &|| service.force("QX0.0", &json!(true)),
        &|| service.unforce(Some("QX0.0")),
        &|| service.unforce(None),
        &|| service.set_inputs(inputs.as_object().unwrap()),
        &|| service.rearm_trace(),
    ];
    thread::scope(|scope| {
        for (i, change) in changes.into_iter().enumerate() {
            scope.spawn(move || {
                let result = change();
                assert!(
                    matches!(result, Err(ServiceError::NoAnswer(_))),
                    "{i}: {result:?}"
                );
            });
        }
    });
    assert_eq!(service.status().state, "RUN");
}
