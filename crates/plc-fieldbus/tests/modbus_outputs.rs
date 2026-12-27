//! What the device does when the scan, the network or the device itself doesn't do its part.

mod device;

use std::thread;
use std::time::{Duration, Instant};

use device::Device;
use plc_core::{Fieldbus, PlcError, ProcessImage};
use plc_fieldbus::{BusStatus, ModbusTcpConfig, ModbusTcpFieldbus};

type Image = ProcessImage<2, 2, 2, 2, 0>;
type Bus = ModbusTcpFieldbus<2, 2, 2, 2, 0>;

const DEADLINE: Duration = Duration::from_secs(30);

fn bus(device: &Device, max_comm_errors: u32, scan_timeout: Duration) -> Bus {
    let config = ModbusTcpConfig {
        remote_addr: device.address,
        unit_id: 1,
        socket_timeout: Duration::from_millis(100),
        poll_interval: Duration::from_millis(2),
        di_start_addr: 0,
        di_bit_count: 8,
        dq_start_addr: 0,
        dq_bit_count: 8,
        ai_start_addr: 0,
        ai_reg_count: 1,
        aq_start_addr: 0,
        aq_reg_count: 1,
        max_comm_errors,
    };
    Bus::new(config, scan_timeout).unwrap()
}

fn on() -> Image {
    let mut image = Image::new();
    image.dq.set(0, 2, true);
    image.aq[0] = 500;
    image
}

/// A bus with its outputs on.
fn running(device: &Device) -> Bus {
    let mut bus = bus(device, 10, DEADLINE); // a busy PC may be late a few times
    bus.init().unwrap();
    bus.write_outputs(&on()).unwrap();
    device.wait(|o| (o.coils, o.register) == (4, 500));
    bus
}

#[track_caller]
fn wait(what: impl Fn() -> bool) {
    let start = Instant::now();
    while !what() {
        assert!(start.elapsed() < DEADLINE);
        thread::sleep(Duration::from_millis(1));
    }
}

#[track_caller]
fn wait_until_confirmed(device: &Device, status: &BusStatus) {
    wait(|| status.outputs_off());
    assert!(device.outputs().are_off(), "{:?}", device.outputs());
}

#[test]
fn the_status_follows_the_outputs() {
    let device = Device::start();
    device.set(0xFF, 1);
    let mut bus = bus(&device, 3, DEADLINE);
    let status = bus.status();
    assert!(!status.outputs_off(), "nobody asked the device yet");
    bus.init().unwrap();
    wait_until_confirmed(&device, &status); // zeros before the first scan
    bus.write_outputs(&on()).unwrap();
    device.wait(|o| o.coils == 4);
    assert!(!status.outputs_off());
    bus.write_outputs(&Image::new()).unwrap();
    wait_until_confirmed(&device, &status);
}

#[test]
fn a_stop_turns_the_outputs_off_over_a_new_connection() {
    let device = Device::start();
    let mut bus = running(&device);
    let status = bus.status();
    bus.safe_stop();
    wait_until_confirmed(&device, &status);
    assert_eq!(device.outputs().connections, 2);
    assert_eq!(
        bus.read_inputs(&mut Image::new()),
        Err(PlcError::CommunicationLost)
    );
}

#[test]
fn a_bus_that_is_dropped_turns_the_outputs_off() {
    let device = Device::start();
    let bus = running(&device);
    let status = bus.status();
    drop(bus);
    wait_until_confirmed(&device, &status);
}

#[test]
fn zeros_are_sent_until_a_lost_device_is_back() {
    let device = Device::start();
    let mut bus = running(&device);
    let status = bus.status();
    device.disconnect();
    wait(|| !bus.is_operational());
    bus.safe_stop(); // returns, with the device still away
    drop(bus);
    thread::sleep(Duration::from_secs(1)); // a few attempts that fail
    assert!(!status.outputs_off());
    assert_eq!(device.outputs().coils, 4);
    device.connect();
    wait_until_confirmed(&device, &status);
}

#[test]
fn a_slow_device_gets_all_zeros() {
    let device = Device::start();
    let mut bus = running(&device);
    let status = bus.status();
    device.answer_after(Duration::from_millis(250));
    wait_until_confirmed(&device, &status);
    bus.safe_stop(); // later than the confirmation, which stays
    assert!(status.outputs_off());
    // Nothing that was still under way turns them on again.
    let before = device.outputs();
    thread::sleep(Duration::from_secs(1));
    assert_eq!(device.outputs().log, before.log);
}

#[test]
fn both_writes_are_tried_until_both_are_confirmed() {
    let device = Device::start();
    let mut bus = running(&device);
    let status = bus.status();
    device.refuse_writes(true);
    bus.safe_stop();
    // Coils and register over the second connection.
    device.wait(|o| o.refused.iter().filter(|c| **c == 2).count() >= 4);
    assert!(!status.outputs_off());
    device.refuse_writes(false);
    wait_until_confirmed(&device, &status);
}

#[test]
fn a_device_that_was_away_at_the_start_gets_zeros_when_it_comes() {
    let device = Device::start();
    device.set(3, 3);
    device.disconnect();
    let mut bus = bus(&device, 3, DEADLINE);
    let status = bus.status();
    assert_eq!(bus.init(), Err(PlcError::FieldbusNotInitialized));
    let problem = status.start_problem().unwrap();
    assert!(problem.contains(&device.address.to_string()), "{problem}");
    device.connect();
    wait_until_confirmed(&device, &status);
}

#[test]
fn a_device_that_is_slow_at_the_start_can_still_start() {
    let device = Device::start();
    device.answer_after(Duration::from_millis(300)); // an exchange waits 100 ms
    assert_eq!(bus(&device, 3, DEADLINE).init(), Ok(()));
}

#[test]
fn attempts_end_when_they_are_given_up() {
    let device = Device::start();
    let mut bus = running(&device);
    let status = bus.status();
    device.disconnect();
    bus.safe_stop();
    status.give_up();
    drop(bus);
    // The worker needs one round at most to see it, and each round is a new connection.
    thread::sleep(Duration::from_secs(2));
    device.connect();
    thread::sleep(Duration::from_secs(1));
    assert_eq!(device.outputs().connections, 1);
    assert!(!status.outputs_off());
}

#[test]
fn outputs_go_off_when_the_scan_stands_still() {
    let device = Device::start();
    let mut bus = bus(&device, 3, Duration::from_millis(300));
    let status = bus.status();
    bus.init().unwrap();
    // As long as scans come, the outputs stay on.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(1) || device.outputs().coils != 4 {
        assert!(start.elapsed() < DEADLINE);
        bus.write_outputs(&on()).unwrap();
        thread::sleep(Duration::from_millis(1));
    }
    // Now none come any more, and nobody calls `safe_stop`.
    wait_until_confirmed(&device, &status);
    assert!(bus.is_operational());
    let zeros = device.outputs();
    device.wait(|o| o.writes > zeros.writes + 5);
    assert_eq!(device.outputs().writes_on, zeros.writes_on);
}

#[test]
fn the_nth_error_in_a_row_ends_the_exchange() {
    for limit in [1, 3] {
        let device = Device::start();
        device.refuse_writes(true); // reading works, so `init` does
        let mut bus = bus(&device, limit, DEADLINE);
        bus.init().unwrap();
        wait(|| !bus.is_operational());
        // An exchange ends at the first exception, and that doesn't break the connection. What
        // turns the outputs off has another one.
        let refused = device.wait(|o| o.refused.contains(&2)).refused;
        let in_exchange = refused.iter().filter(|c| **c == 1).count();
        assert_eq!(in_exchange, limit as usize);
    }
}

#[test]
fn a_late_answer_costs_only_the_connection() {
    let device = Device::start();
    let mut bus = bus(&device, u32::MAX, DEADLINE);
    bus.init().unwrap();
    device.answer_after(Duration::from_millis(250));
    device.wait(|o| o.connections >= 3);
    device.answer_after(Duration::ZERO);
    bus.write_outputs(&on()).unwrap();
    device.wait(|o| (o.coils, o.register) == (4, 500));
    // From here on every exchange works, so the connection stays.
    let writes = device.outputs().writes;
    let connections = device.wait(|o| o.writes > writes + 4).connections;
    device.wait(|o| o.writes > writes + 20);
    assert_eq!(device.outputs().connections, connections);
}
