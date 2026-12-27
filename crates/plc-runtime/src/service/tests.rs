use std::path::PathBuf;

use plc_core::{PlcProgram, ScanContext};
use plc_project::{AfterBusFault, Limits, PlcConfig};
use plc_sim::SimulatedFieldbus;
use serde_json::json;

use super::*;

/// For tests of other modules.
pub(crate) fn service() -> Service {
    without_scan().0
}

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
                after_bus_fault: AfterBusFault::Stay,
            },
            limits: Limits::default(),
            slots: Vec::new(),
        },
        tags: Vec::new(),
        artifact: plc_lang::compile("VAR A : INT; END_VAR A := 1;").unwrap(),
        period,
        start: State::Run,
        bus: BusKind::Sim,
        sim: Some(SimulatedFieldbus::new(period).inputs()),
        bus_status: None,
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
    assert_eq!(service.status().state, "STARTING");
}

#[test]
fn a_stop_ends_the_wait_of_a_change() {
    let (service, _scan) = without_scan();
    thread::scope(|scope| {
        let change = scope.spawn(|| service.force("QX0.0", &json!(true)));
        service.begin_stop();
        let stopping = ServiceError::Conflict("plc-runtime is stopping".to_string());
        assert_eq!(change.join().unwrap(), Err(stopping.clone()));
        assert_eq!(service.command("start"), Err(stopping));
    });
    assert!(!service.waits_for_a_person());
}

#[test]
fn encoder_errors_are_events_also_short_ones() {
    let (service, mut scan) = without_scan();
    let mut image = Image::new();
    let mut scans = |errors: &[bool]| {
        for &error in errors {
            image.encoders_in[1].error = error;
            scan.host.step(&ScanContext::default(), &mut image);
            let frame = scan.host.frame(0, &image, &JitterSnapshot::default());
            scan.channels.frames.publish(frame);
        }
    };
    let messages = || {
        lock(&service.frames).encoders.next = Instant::now(); // no wait in a test
        service.frame();
        let events = service.events().into_iter();
        let events = events.filter(|e| e.source == "Encoder");
        events.map(|e| (e.severity, e.message)).collect::<Vec<_>>()
    };
    scans(&[false, false]);
    assert_eq!(messages(), []);
    let mut expected = Vec::new();
    for (errors, severity, text) in [
        (&[true][..], Severity::Warn, "%ENC1 reports an error"),
        (
            &[true, false],
            Severity::Info,
            "%ENC1 no longer reports an error",
        ),
        (
            &[true, false],
            Severity::Warn,
            "%ENC1 reported an error for a short time",
        ),
        (
            &[true, false, true],
            Severity::Warn,
            "%ENC1 reports an error",
        ),
        (&[false, true], Severity::Warn, "%ENC1 reports an error"),
    ] {
        scans(errors);
        expected.push((severity, text.to_string()));
        assert_eq!(messages(), expected);
        assert_eq!(messages(), expected, "only once");
    }
}

#[test]
fn an_online_change_that_waits_holds_up_nobody_else() {
    let (service, _scan) = without_scan();
    let program = plc_lang::compile("VAR A : INT; END_VAR A := 2;").unwrap();
    thread::scope(|scope| {
        let change = scope.spawn(|| service.change_program(&program.encode()));
        let mut longest = Duration::ZERO;
        while !change.is_finished() {
            let start = Instant::now();
            service.status(); // needs the program, as saving after a stop does
            longest = longest.max(start.elapsed());
        }
        assert!(longest < PATIENCE / 2, "{longest:?}");
        let result = change.join().unwrap();
        assert!(matches!(result, Err(ServiceError::NoAnswer(_))));
    });
}
