use plc_core::{PlcProgram, ScanContext};
use serde_json::json;

use super::testing::{change, compile, scanning, setup, without_scan};
use super::*;

#[test]
fn no_change_succeeds_when_the_scan_does_not_answer() {
    let (service, _scan) = without_scan();
    let inputs = json!({ "%IX0.0": true });
    let program = compile("VAR A : INT; END_VAR A := 2;");
    let changes: [&(dyn Fn() -> Result<()> + Sync); 8] = [
        &|| service.command("stop"),
        &|| service.write_variable("Main.A", &json!(1)),
        &|| change(&service, &program).map(drop),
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
        (&[true][..], Severity::Warn, "%ID84 reports an error"),
        (
            &[true, false],
            Severity::Info,
            "%ID84 no longer reports an error",
        ),
        (
            &[true, false],
            Severity::Warn,
            "%ID84 reported an error for a short time",
        ),
        (
            &[true, false, true],
            Severity::Warn,
            "%ID84 reports an error",
        ),
        (&[false, true], Severity::Warn, "%ID84 reports an error"),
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
    let program = compile("VAR A : INT; END_VAR A := 2;");
    thread::scope(|scope| {
        let change = scope.spawn(|| change(&service, &program));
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

#[test]
fn late_scans_and_lost_frames_are_events_but_not_each_of_them() {
    let mut log = LateLog::default();
    let period = Duration::from_millis(1);
    assert_eq!(log.text(0, 0, period), None);
    let text = log.text(3, 0, period).unwrap();
    assert!(text.contains("message: 3. The time"), "{text}");
    assert!(!text.contains("fieldbus"), "{text}");
    assert_eq!(log.text(4, 7, period), None);
    log.next = Some(Instant::now()); // no wait in a test
    let text = log.text(5, 7, period).unwrap();
    assert!(
        text.contains("message: 2. The time") && text.contains("in time: 7"),
        "{text}"
    );
    log.next = None;
    assert_eq!(log.text(5, 7, period), None);
}

/// One thread saves now and then, as the runtime does it, and another one because of a command.
#[test]
fn an_older_value_is_never_saved_after_a_newer_one() {
    let name = format!("plc-save-order-{}.bin", std::process::id());
    let path = std::env::temp_dir().join(name);
    let artifact = compile("VAR RETAIN n : DINT; END_VAR");
    let mut setup = setup(artifact.clone());
    setup.retain_path = path.clone();
    let in_file = || {
        let mut vm = Vm::new(Arc::clone(&artifact.program));
        let mut file = RetainFile::new(path.clone(), "Test".to_string());
        file.restore(&artifact, &mut vm).0.unwrap();
        let leaf = artifact.symbols.find("Main.n").unwrap();
        artifact.symbols.read(&leaf, vm.data()).unwrap()
    };
    scanning(setup, |service| {
        let stop = AtomicBool::new(false);
        thread::scope(|scope| {
            scope.spawn(|| {
                while !stop.load(Ordering::Acquire) {
                    service.save_retained(Occasion::Last);
                    thread::sleep(Duration::from_micros(500)); // the other one needs the lock too
                }
            });
            let wrong = (1..=100).find(|n| {
                service.write_variable("Main.n", &json!(n)).unwrap();
                assert!(service.save_retained(Occasion::Last));
                thread::sleep(Duration::from_millis(2)); // for the other one to be the last
                in_file() != plc_vm::Value::Int(*n)
            });
            stop.store(true, Ordering::Release);
            assert_eq!(wrong, None);
        });
    });
    std::fs::remove_file(path).unwrap();
}
