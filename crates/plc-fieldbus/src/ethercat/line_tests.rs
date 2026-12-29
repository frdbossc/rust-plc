//! The driver on a simulated line: start, faults, restart and the watchdog of the devices.

use std::io::ErrorKind;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use plc_core::{Fieldbus, PlcError, ProcessImage};
use plc_rt::RtConfig;

use super::link::open_interface;
use super::simulated_line::{Kind, Line};
use super::EtherCatAdapter;
use crate::config::{EtherCatConfig, IoSlaveMapping};
use crate::line_check::Terminal;

type Image = ProcessImage<2, 2, 2, 2, 0>;

const DEADLINE: Duration = Duration::from_secs(30);
const PERIOD: Duration = Duration::from_millis(20);

/// Of the scan, and so of the devices.
const WATCHDOG: Duration = Duration::from_secs(2);

const LINE: [Kind; 3] = [
    Kind {
        name: "EK1100",
        vendor_id: 0x0000_0002,
        product_code: 0x044C_2C52,
        revision: 0x0012_0000,
        input_bits: 0,
        output_bits: 0,
        has_watchdog: false,
    },
    Kind {
        name: "EL1008",
        vendor_id: 0x0000_0002,
        product_code: 0x03F0_3052,
        revision: 0x0012_0000,
        input_bits: 8,
        output_bits: 0,
        has_watchdog: false,
    },
    Kind {
        name: "EL2004",
        vendor_id: 0x0000_0002,
        product_code: 0x07D4_3052,
        revision: 0x0012_0000,
        input_bits: 0,
        output_bits: 4,
        has_watchdog: true,
    },
];

/// The rack of `LINE`. A busy PC must not trip the watchdog.
fn bus(line: &Line) -> EtherCatAdapter {
    let io = |position, di_len, dq_len| IoSlaveMapping {
        position,
        vendor_id: None,
        product_code: None,
        di_offset: 0,
        di_len,
        dq_offset: 0,
        dq_len,
    };
    let config = EtherCatConfig {
        interface: "test0".to_string(),
        tx_rx_cpu_core: None,
        cycle_period_ns: PERIOD.as_nanos() as u64,
        max_wkc_errors: 3,
        io_slaves: vec![io(1, 1, 0), io(2, 0, 1)],
        analog_slaves: Vec::new(),
        encoder_slaves: Vec::new(),
        drives: Vec::new(),
    };
    let terminals = (1..).zip(&LINE).map(|(slot, kind)| Terminal {
        slot,
        name: kind.name.to_string(),
        vendor_id: Some(kind.vendor_id),
        product_code: Some(kind.product_code),
        revision: Some(kind.revision),
    });
    let no_rt = RtConfig {
        cpu_core: None,
        fifo_priority: None,
        lock_memory: false,
        prefault_stack_bytes: 0,
    };
    let mut bus = EtherCatAdapter::new(config, terminals.collect(), no_rt, WATCHDOG).unwrap();
    bus.open = Some(line.open());
    bus
}

fn init(bus: &mut EtherCatAdapter) -> Result<(), PlcError> {
    Fieldbus::<2, 2, 2, 2, 0>::init(bus)
}

fn stop(bus: &mut EtherCatAdapter) {
    Fieldbus::<2, 2, 2, 2, 0>::safe_stop(bus);
}

fn outputs(byte: u8) -> Image {
    let mut image = Image::new();
    image.dq.set_byte(0, byte);
    image
}

/// Scans until `done`. A busy PC may lose a frame, but not all of them.
#[track_caller]
fn scan_until(bus: &mut EtherCatAdapter, out: u8, done: impl Fn(&Image) -> bool) {
    let start = Instant::now();
    let mut image = outputs(out);
    loop {
        bus.write_outputs(&image).unwrap();
        let _ = bus.read_inputs(&mut image);
        if done(&image) {
            return;
        }
        assert!(start.elapsed() < DEADLINE);
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_line_starts_exchanges_and_stops() {
    let line = Line::new(&LINE);
    let mut bus = bus(&line);
    let status = bus.status();
    init(&mut bus).unwrap();
    assert_eq!(status.start_problem(), None);
    assert!(status.outputs_off());
    assert_eq!(status.expected_wkc(), 3);
    assert_eq!(status.take_warnings(), Vec::<String>::new());

    line.device(1, |d| d.set_input(0, 0xA5));
    scan_until(&mut bus, 0b0110, |image| image.di.byte(0) == 0xA5);
    scan_until(&mut bus, 0b0110, |_| {
        line.device(2, |d| d.outputs()) == [0b0110]
    });
    assert!(!status.outputs_off());
    assert_eq!(status.last_wkc(), 3);
    assert_eq!(status.wkc_mismatches(), 0);

    stop(&mut bus);
    assert!(status.outputs_off());
    assert_eq!(line.device(2, |d| d.outputs()), [0]);
    assert_eq!(line.device(2, |d| d.state()), 1, "INIT");
}

#[test]
fn the_devices_turn_their_outputs_off_when_the_plc_is_gone() {
    let line = Line::new(&LINE);
    let mut bus = bus(&line);
    init(&mut bus).unwrap();
    // The device came with 100 ms.
    assert_eq!(line.device(2, |d| d.watchdog()), Some(WATCHDOG));
    // One without outputs keeps what it had.
    assert_eq!(line.device(1, |d| d.u16_at(0x0420)), 1000);
    scan_until(&mut bus, 1, |_| line.device(2, |d| d.outputs()) == [1]);
    assert_eq!(line.device(2, |d| d.watchdog_trips), 0);
    // No scan any more, as after a hang or a crash.
    let start = Instant::now();
    while line.device(2, |d| d.outputs()) != [0] {
        assert!(start.elapsed() < DEADLINE);
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(line.device(2, |d| d.watchdog_trips), 1);
}

#[test]
fn a_watchdog_that_cannot_be_set_stops_the_start_and_a_missing_one_is_a_warning() {
    let line = Line::new(&LINE);
    line.device(2, |d| d.ignores_watchdog_time = true);
    let mut bus_1 = bus(&line);
    assert_eq!(init(&mut bus_1), Err(PlcError::InvalidConfig));
    let problem = bus_1.status().start_problem().unwrap();
    assert!(
        problem.starts_with("slot 3 (EL2004): its watchdog can't be set"),
        "{problem}"
    );

    let mut kinds = LINE;
    kinds[2].has_watchdog = false;
    let mut bus_2 = bus(&Line::new(&kinds));
    init(&mut bus_2).unwrap();
    let warnings = bus_2.status().take_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].starts_with("slot 3 (EL2004) has no watchdog"));
}

#[test]
fn a_line_that_does_not_match_the_rack_is_refused() {
    let mut kinds = LINE;
    kinds[1].input_bits = 16;
    let mut bus_1 = bus(&Line::new(&kinds));
    assert_eq!(init(&mut bus_1), Err(PlcError::InvalidConfig));
    let problem = bus_1.status().start_problem().unwrap();
    assert!(
        problem.starts_with("slot 2 (EL1008): expected 1 input and 0 output bytes, found 2 and 0"),
        "{problem}"
    );
    assert!(problem.contains("\"EL1008\""), "{problem}");

    let line = Line::new(&LINE[..2]);
    let mut bus_2 = bus(&line);
    assert_eq!(init(&mut bus_2), Err(PlcError::InvalidConfig));
    let problem = bus_2.status().start_problem().unwrap();
    assert!(
        problem.starts_with("slot 3 (EL2004): there is no device"),
        "{problem}"
    );
    // Nothing got as far as OP.
    assert!(line.device(1, |d| d.state()) <= 2);
}

#[test]
fn a_lost_or_late_frame_is_one_error_and_no_more() {
    let line = Line::new(&LINE);
    let mut bus = bus(&line);
    init(&mut bus).unwrap();
    line.device(1, |d| d.set_input(0, 1));
    scan_until(&mut bus, 1, |image| image.di.byte(0) == 1);
    let status = bus.status();

    for round in 0..40 {
        let before = status.lost_frames();
        let mut image = outputs(1);
        image.di.set_byte(0, 7);
        if round % 2 == 0 {
            line.lose(1);
        } else {
            line.delay_one(PERIOD); // twice the time that a scan waits
        }
        let start = Instant::now();
        assert_eq!(bus.read_inputs(&mut image), Err(PlcError::FieldbusFault));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert_eq!(image.di.byte(0), 7, "the last inputs stay");
        assert_eq!(status.lost_frames(), before + 1);
        // More frames than the storage has places, so none of them may stay occupied. ethercrab's
        // own loop would have ended at the first late frame.
        scan_until(&mut bus, 1, |image| image.di.byte(0) == 1);
    }
    assert_eq!(line.opened(), 1);
}

#[test]
fn a_cut_cable_is_a_lost_bus_and_the_line_starts_again() {
    let line = Line::new(&LINE);
    let mut bus = bus(&line);
    let status = bus.status();
    for round in 0..5 {
        init(&mut bus).unwrap();
        scan_until(&mut bus, 1, |_| line.device(2, |d| d.outputs()) == [1]);
        line.cut(true);
        let mut image = outputs(1);
        let start = Instant::now();
        let errors: Vec<_> = (0..3).map(|_| bus.read_inputs(&mut image)).collect();
        assert_eq!(errors[2], Err(PlcError::CommunicationLost), "{errors:?}");
        assert!(start.elapsed() < Duration::from_secs(2));
        stop(&mut bus);
        assert!(!status.outputs_off(), "nobody has confirmed it");

        // Without the cable a start fails with the reason.
        assert_eq!(init(&mut bus), Err(PlcError::FieldbusNotInitialized));
        let problem = status.start_problem().unwrap();
        assert!(problem.starts_with("EtherCAT on test0: "), "{problem}");
        stop(&mut bus);
        line.cut(false);
        if round == 0 {
            // The start turns off what was left on, also before the watchdog does.
            line.device(2, |d| assert!(d.watchdog().is_some()));
        }
    }
    init(&mut bus).unwrap();
    assert!(status.outputs_off());
    assert_eq!(status.start_problem(), None);
    let frames = line.frames();
    scan_until(&mut bus, 0, |_| line.frames() > frames + 5);
    assert_eq!(line.opened(), 1, "the same socket and thread all the time");
}

#[test]
fn a_network_interface_can_come_later() {
    let line = Line::new(&LINE);
    line.remove_interface(true);
    let mut bus = bus(&line);
    let start = Instant::now();
    assert_eq!(init(&mut bus), Err(PlcError::FieldbusNotInitialized));
    assert!(start.elapsed() < Duration::from_secs(10));
    let problem = bus.status().start_problem().unwrap();
    assert_eq!(problem, "EtherCAT on test0: no such device");
    line.remove_interface(false);
    init(&mut bus).unwrap();
    assert_eq!(line.opened(), 1);
}

/// Needs the right to open raw sockets, as the PLC does.
#[test]
fn the_real_socket_carries_the_frames() {
    let network = match open_interface("lo") {
        Ok(network) => network,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            eprintln!("skipped: no right to open a raw socket");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let line = Line::new(&LINE);
    let is_over = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| line.serve_interface(network, || is_over.load(Ordering::Relaxed)));
        let mut bus = bus(&line);
        bus.open = Some(Box::new(|| open_interface("lo")));
        let result = init(&mut bus);
        if result.is_ok() {
            line.device(1, |d| d.set_input(0, 9));
            scan_until(&mut bus, 2, |image| {
                image.di.byte(0) == 9 && line.device(2, |d| d.outputs()) == [2]
            });
            stop(&mut bus);
        }
        is_over.store(true, Ordering::Relaxed);
        assert_eq!(result, Ok(()), "{:?}", bus.status().start_problem());
        assert!(bus.status().outputs_off());
    });
    let error = open_interface("no-such-interface").unwrap_err();
    assert!(error.to_string().contains("no-such-interface"), "{error}");
}

#[test]
fn a_device_that_does_not_go_to_op_is_a_reason() {
    let line = Line::new(&LINE);
    line.device(1, |d| d.refuses_op = true);
    let mut bus = bus(&line);
    assert_eq!(init(&mut bus), Err(PlcError::FieldbusFault));
    let problem = bus.status().start_problem().unwrap();
    assert_eq!(problem, "not every device goes to the state OP");
    line.device(1, |d| d.refuses_op = false);
    init(&mut bus).unwrap();
}

#[test]
fn a_device_with_wrong_identity_is_refused_with_exact_diff() {
    let mut kinds = LINE;
    kinds[1].name = "EL2008";
    kinds[1].vendor_id = 0x0000_0099;
    kinds[1].product_code = 0x07D8_3052;
    kinds[1].revision = 0x0011_0000;
    let line = Line::new(&kinds);
    let mut bus = bus(&line);
    assert_eq!(init(&mut bus), Err(PlcError::InvalidConfig));
    let problem = bus.status().start_problem().unwrap();
    assert_eq!(
        problem,
        "slot 2 (EL1008): vendor 0x00000099 != expected 0x00000002, \
         product 0x07D83052 != expected 0x03F03052, \
         revision 0x00110000 != expected 0x00120000 (found \"EL2008\")"
    );
    // Nothing got as far as OP.
    assert!(line.device(1, |d| d.state()) <= 2);
}

#[test]
fn a_working_counter_below_expected_causes_a_fault() {
    let line = Line::new(&LINE);
    let mut bus = bus(&line);
    let status = bus.status();
    init(&mut bus).unwrap();
    assert_eq!(status.expected_wkc(), 3);
    line.device(1, |d| d.set_input(0, 0x5A));
    scan_until(&mut bus, 1, |image| image.di.byte(0) == 0x5A);
    assert_eq!(status.last_wkc(), 3);
    assert_eq!(status.wkc_mismatches(), 0);

    // Device 2 (EL2004, output WKC +2) stops contributing to WKC while device 1 still answers
    // with WKC == 1 (< expected 3).
    line.device(2, |d| d.drop_wkc = true);
    let mut image = outputs(1);
    image.di.set_byte(0, 0x33);
    let before_lost = status.lost_frames();
    let errors: Vec<_> = (0..3).map(|_| bus.read_inputs(&mut image)).collect();
    assert_eq!(
        errors,
        vec![
            Err(PlcError::FieldbusFault),
            Err(PlcError::FieldbusFault),
            Err(PlcError::CommunicationLost),
        ]
    );
    assert_eq!(image.di.byte(0), 0x33, "the last inputs stay");
    assert_eq!(status.last_wkc(), 1);
    assert_eq!(status.wkc_mismatches(), 3);
    assert_eq!(status.lost_frames(), before_lost);
}
