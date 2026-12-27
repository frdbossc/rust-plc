//! No-hardware fieldbus resilience & `machine.toml` mapping verification tests.
//!
//! Proves:
//! 1. `project/machine.toml` derives a valid `EtherCatConfig` (IO slaves, CiA 402
//!    drives, DC SYNC0) and `ModbusTcpConfig`.
//! 2. Running `CyclicEngine` + `PackagingCellProgram` over a real TCP loopback
//!    `ModbusTcpFieldbus` exchanges real MBAP frames and trips cleanly to safe
//!    state (`PlcError::CommunicationLost`, zeroed outputs) when the peer drops
//!    mid-run (simulating pulling the Ethernet cable).

use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use plc_core::PlcError;
use plc_fieldbus::{ModbusTcpConfig, ModbusTcpFieldbus};
use plc_rt::{spsc_channel, triple_buffer, CyclicEngine, EngineConfig, RtConfig};
use plc_runtime::app::{MachineState, OperatorCmd, PackagingCellProgram, TelemetryFrame};
use plc_runtime::project_store::{build_ethercat_config, build_modbus_config, load_machine_config};
use plc_runtime::retentive::RetainData;

#[test]
fn machine_toml_derives_valid_ethercat_and_modbus_configs() {
    let cfg = load_machine_config();
    assert!(
        cfg.slots.len() >= 7,
        "expected at least 7 slots in machine.toml"
    );

    let ecat = build_ethercat_config(&cfg, None, Some(1), 3);
    assert!(
        ecat.validate_full::<8, 8, 8, 8, 2>().is_ok(),
        "EtherCatConfig derived from machine.toml must validate against ProcessImage<8,8,8,8,2>"
    );
    assert_eq!(ecat.io_slaves.len(), 2, "EL1008 DI + EL2008 DO");
    assert_eq!(ecat.analog_slaves.len(), 1, "EL3004/EL4004 Analog I/O");
    assert_eq!(ecat.analog_slaves[0].ai_channels, 4);
    assert_eq!(ecat.analog_slaves[0].aq_channels, 4);
    assert_eq!(ecat.drives.len(), 2, "CiA402-Axis0 + CiA402-Axis1");
    assert!(ecat.uses_dc_sync0());
    assert_eq!(ecat.drives[0].axis_index, 0);
    assert_eq!(ecat.drives[1].axis_index, 1);

    let mb = build_modbus_config(&cfg, Some("127.0.0.1:1502"), 3)
        .expect("explicit modbus override must parse");
    assert_eq!(mb.remote_addr.port(), 1502);
    assert_eq!(mb.max_comm_errors, 3);
}

fn spawn_cable_unplug_modbus_server(
    kill_after_frames: usize,
) -> (
    std::net::SocketAddr,
    Arc<AtomicUsize>,
    thread::JoinHandle<()>,
) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    let served = Arc::new(AtomicUsize::new(0));
    let served_bg = Arc::clone(&served);

    let handle = thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));

        loop {
            let mut hdr = [0u8; 7];
            if stream.read_exact(&mut hdr).is_err() {
                break;
            }
            let tx_id = [hdr[0], hdr[1]];
            let pdu_len = u16::from_be_bytes([hdr[4], hdr[5]]) as usize;
            let unit_id = hdr[6];
            if pdu_len == 0 || pdu_len > 260 {
                break;
            }
            let mut pdu = vec![0u8; pdu_len - 1];
            if stream.read_exact(&mut pdu).is_err() {
                break;
            }

            let count = served_bg.fetch_add(1, Ordering::Relaxed) + 1;
            if count > kill_after_frames {
                // Simulate pulling the Ethernet cable: drop connection immediately and stop listening.
                drop(stream);
                drop(listener);
                return;
            }

            let fc = pdu[0];
            let resp_pdu: Vec<u8> = match fc {
                // FC 0x02 Read Discrete Inputs: bit 0 (E-Stop OK) + bit 7 (24V PowerGood) = 0x81
                0x02 => vec![0x02, 0x01, 0x81],
                // FC 0x04 Read Input Registers: 1 word = 13926 (~85.0 C)
                0x04 => vec![0x04, 0x02, 0x36, 0x66],
                // FC 0x0F Write Multiple Coils echo
                0x0F => vec![0x0F, pdu[1], pdu[2], pdu[3], pdu[4]],
                // FC 0x10 Write Multiple Registers echo
                0x10 => vec![0x10, pdu[1], pdu[2], pdu[3], pdu[4]],
                other => vec![other | 0x80, 0x01],
            };

            let resp_len = (resp_pdu.len() + 1) as u16;
            let mut frame = Vec::with_capacity(7 + resp_pdu.len());
            frame.extend_from_slice(&tx_id);
            frame.extend_from_slice(&[0x00, 0x00]);
            frame.extend_from_slice(&resp_len.to_be_bytes());
            frame.push(unit_id);
            frame.extend_from_slice(&resp_pdu);

            if stream.write_all(&frame).is_err() {
                break;
            }
        }
    });

    (addr, served, handle)
}

#[test]
fn modbus_tcp_cable_unplug_trips_cyclic_engine_to_safe_state() {
    // Allow initial init() poll + several live polls, then yank the cable!
    let (addr, served, server_handle) = spawn_cable_unplug_modbus_server(10);

    let mb_cfg = ModbusTcpConfig {
        remote_addr: addr,
        unit_id: 1,
        socket_timeout: Duration::from_millis(40),
        poll_interval: Duration::from_millis(5),
        di_start_addr: 0,
        di_bit_count: 8,
        dq_start_addr: 0,
        dq_bit_count: 8,
        ai_start_addr: 0,
        ai_reg_count: 1,
        aq_start_addr: 0,
        aq_reg_count: 1,
        max_comm_errors: 2,
    };

    let mut fieldbus = ModbusTcpFieldbus::<8, 8, 8, 8, 2>::new(mb_cfg);
    let (_cmd_tx, cmd_rx) = spsc_channel::<OperatorCmd, 64>();
    let mut program = PackagingCellProgram::new(cmd_rx, RetainData::default());
    let (tel_tx, mut tel_rx) = triple_buffer(TelemetryFrame::default());

    let engine_cfg = EngineConfig {
        period: Duration::from_millis(2),
        watchdog_timeout: Duration::from_millis(200),
        hw_watchdog_device: None,
        max_cycles: Some(500),
        telemetry_divider: 1,
        rt: RtConfig {
            cpu_core: None,
            fifo_priority: None,
            lock_memory: false,
            prefault_stack_bytes: 0,
        },
        max_consecutive_bus_errors: 3,
        max_consecutive_overruns: None,
        ..EngineConfig::default()
    };

    let report = CyclicEngine::new(engine_cfg).run_with_commissioning(
        &mut fieldbus,
        &mut program,
        Arc::new(AtomicBool::new(false)),
        tel_tx,
        None,
        |cycle, io, prog, jit, forces| prog.build_telemetry(cycle, io, jit, forces),
        |cycle, io, prog, jit_ns, exec_ns| prog.extract_trace_sample(cycle, io, jit_ns, exec_ns),
    );

    let _ = server_handle.join();

    assert!(
        served.load(Ordering::Relaxed) >= 10,
        "must exchange real Modbus TCP frames before cable unplug"
    );
    assert_eq!(
        report.exit_error,
        Some(PlcError::CommunicationLost),
        "cable unplug must trip CyclicEngine with CommunicationLost"
    );

    let final_tel = tel_rx.read();
    assert_eq!(
        final_tel.machine_state,
        MachineState::Fault,
        "program must enter Fault safe state on bus loss"
    );
    assert_eq!(final_tel.dq0, 0, "all digital outputs must be de-energized");
    assert_eq!(
        final_tel.heater_cv_pct, 0.0,
        "heater SSR output must be 0.0% on safe-state shutdown"
    );
}
