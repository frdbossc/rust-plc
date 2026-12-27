//! End-to-end TCP wire-protocol integration test for `ModbusTcpClient` and
//! the wait-free RT-bridged `ModbusTcpFieldbus`.

use core::sync::atomic::{AtomicBool, Ordering};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use plc_core::{Fieldbus, ProcessImage};
use plc_fieldbus::{ModbusError, ModbusTcpClient, ModbusTcpConfig, ModbusTcpFieldbus};

#[derive(Default)]
struct MockSlaveState {
    coils: [bool; 32],
    discrete_inputs: [bool; 32],
    holding_regs: [u16; 16],
    input_regs: [u16; 16],
}

fn spawn_mock_modbus_server(
    state: Arc<Mutex<MockSlaveState>>,
    stop: Arc<AtomicBool>,
) -> (std::net::SocketAddr, thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();

    let handle = thread::spawn(move || {
        while !stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let st = Arc::clone(&state);
                    let st_stop = Arc::clone(&stop);
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
                    thread::spawn(move || {
                        let mut hdr = [0u8; 7];
                        while !st_stop.load(Ordering::Acquire) {
                            if stream.read_exact(&mut hdr).is_err() {
                                break;
                            }
                            let tx_id = u16::from_be_bytes([hdr[0], hdr[1]]);
                            let len = u16::from_be_bytes([hdr[4], hdr[5]]) as usize;
                            let unit = hdr[6];
                            let mut pdu = vec![0u8; len - 1];
                            if stream.read_exact(&mut pdu).is_err() {
                                break;
                            }

                            let resp_pdu = handle_pdu(&mut st.lock().unwrap(), &pdu);
                            let mut out = Vec::with_capacity(7 + resp_pdu.len());
                            out.extend_from_slice(&tx_id.to_be_bytes());
                            out.extend_from_slice(&0u16.to_be_bytes());
                            out.extend_from_slice(&((1 + resp_pdu.len()) as u16).to_be_bytes());
                            out.push(unit);
                            out.extend_from_slice(&resp_pdu);
                            if stream.write_all(&out).is_err() {
                                break;
                            }
                        }
                    });
                }
                Err(_) => thread::sleep(Duration::from_millis(5)),
            }
        }
    });

    (addr, handle)
}

fn handle_pdu(st: &mut MockSlaveState, pdu: &[u8]) -> Vec<u8> {
    let fc = pdu[0];
    match fc {
        0x01 | 0x02 => {
            let start = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
            let count = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
            let src = if fc == 0x01 {
                &st.coils
            } else {
                &st.discrete_inputs
            };
            if start + count > src.len() {
                return vec![fc | 0x80, 0x02]; // Illegal Data Address
            }
            let bytes = count.div_ceil(8);
            let mut out = vec![fc, bytes as u8];
            let mut packed = vec![0u8; bytes];
            for (i, &bit) in src[start..start + count].iter().enumerate() {
                if bit {
                    packed[i / 8] |= 1u8 << (i % 8);
                }
            }
            out.extend_from_slice(&packed);
            out
        }
        0x03 | 0x04 => {
            let start = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
            let count = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
            let src = if fc == 0x03 {
                &st.holding_regs
            } else {
                &st.input_regs
            };
            if start + count > src.len() {
                return vec![fc | 0x80, 0x02];
            }
            let mut out = vec![fc, (count * 2) as u8];
            for &word in &src[start..start + count] {
                out.extend_from_slice(&word.to_be_bytes());
            }
            out
        }
        0x05 => {
            let addr = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
            let val = u16::from_be_bytes([pdu[3], pdu[4]]);
            st.coils[addr] = val == 0xFF00;
            pdu.to_vec()
        }
        0x06 => {
            let addr = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
            let val = u16::from_be_bytes([pdu[3], pdu[4]]);
            st.holding_regs[addr] = val;
            pdu.to_vec()
        }
        0x0F => {
            let start = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
            let count = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
            let data = &pdu[6..];
            for (i, slot) in st.coils[start..start + count].iter_mut().enumerate() {
                *slot = (data[i / 8] & (1u8 << (i % 8))) != 0;
            }
            pdu[..5].to_vec()
        }
        0x10 => {
            let start = u16::from_be_bytes([pdu[1], pdu[2]]) as usize;
            let count = u16::from_be_bytes([pdu[3], pdu[4]]) as usize;
            for (i, slot) in st.holding_regs[start..start + count].iter_mut().enumerate() {
                let hi = pdu[6 + i * 2];
                let lo = pdu[7 + i * 2];
                *slot = u16::from_be_bytes([hi, lo]);
            }
            pdu[..5].to_vec()
        }
        _ => vec![fc | 0x80, 0x01],
    }
}

#[test]
fn modbus_client_and_wait_free_fieldbus_exchange_real_tcp_frames() {
    let state = Arc::new(Mutex::new(MockSlaveState::default()));
    {
        let mut s = state.lock().unwrap();
        s.discrete_inputs[0] = true;
        s.discrete_inputs[5] = true;
        s.input_regs[0] = 13_824;
        s.input_regs[1] = (-500i16) as u16;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let (addr, server_handle) = spawn_mock_modbus_server(Arc::clone(&state), Arc::clone(&stop));

    // 1. Direct wire-level Function Code & Exception tests
    {
        let mut client =
            ModbusTcpClient::connect(addr, 1, Duration::from_millis(500)).expect("connect");
        client.write_single_coil(3, true).unwrap();
        assert_eq!(
            client.read_coils(0, 4).unwrap(),
            vec![false, false, false, true]
        );

        client.write_single_register(2, 4321).unwrap();
        assert_eq!(client.read_holding_registers(2, 1).unwrap(), vec![4321]);

        let err = client.read_input_registers(100, 4).unwrap_err();
        assert_eq!(
            err,
            ModbusError::Exception {
                function: 0x04,
                code: 0x02
            }
        );
    }

    // 2. End-to-end wait-free `ModbusTcpFieldbus` cyclic test
    let mut bus = ModbusTcpFieldbus::<2, 2, 4, 4, 0>::new(ModbusTcpConfig {
        remote_addr: addr,
        unit_id: 1,
        socket_timeout: Duration::from_millis(300),
        poll_interval: Duration::from_millis(5),
        di_start_addr: 0,
        di_bit_count: 8,
        dq_start_addr: 0,
        dq_bit_count: 8,
        ai_start_addr: 0,
        ai_reg_count: 2,
        aq_start_addr: 0,
        aq_reg_count: 2,
        max_comm_errors: 3,
    });

    bus.init().expect("bus init");
    let mut img = ProcessImage::<2, 2, 4, 4, 0>::new();
    bus.read_inputs(&mut img).unwrap();
    assert!(img.di.get(0, 0));
    assert!(img.di.get(0, 5));
    assert_eq!(img.ai[0], 13_824);
    assert_eq!(img.ai[1], -500);

    img.dq.set(0, 1, true);
    img.dq.set(0, 7, true);
    img.aq[0] = 27_648;
    img.aq[1] = -1234;
    bus.write_outputs(&img).unwrap();

    // Wait briefly for non-RT TCP polling worker to transmit outputs to slave.
    thread::sleep(Duration::from_millis(30));
    {
        let s = state.lock().unwrap();
        assert!(s.coils[1]);
        assert!(s.coils[7]);
        assert_eq!(s.holding_regs[0], 27_648);
        assert_eq!(s.holding_regs[1] as i16, -1234);
    }

    // Safe stop must zero remote coils and holding registers cleanly.
    bus.safe_stop();
    {
        let s = state.lock().unwrap();
        assert!(!s.coils[1]);
        assert_eq!(s.holding_regs[0], 0);
    }

    stop.store(true, Ordering::Release);
    let _ = server_handle.join();
}
