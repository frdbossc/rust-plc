//! A Modbus device with 8 coils and one register that keep their value, as real outputs do.
//! Tests look at these, not at what the PLC says about them.
//!
//! The tests of `plc-runtime` use this file too.
#![allow(dead_code)] // each test file uses a part of this

use std::io::{self, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const DEADLINE: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, Default)]
pub struct Outputs {
    pub coils: u8,
    pub register: u16,
    /// Each change, with the number of the connection that made it.
    pub log: Vec<String>,
    pub connections: u32,
    /// Write requests, also those that changed nothing.
    pub writes: u64,
    /// Write requests with something on.
    pub writes_on: u64,
    /// The connection of each write that got an exception.
    pub refused: Vec<u32>,
    /// When the last output went off.
    pub off_since: Option<Instant>,
}

impl Outputs {
    pub fn are_off(&self) -> bool {
        self.coils == 0 && self.register == 0
    }
}

#[derive(Default)]
struct Shared {
    outputs: Mutex<Outputs>,
    streams: Mutex<Vec<TcpStream>>,
    down: AtomicBool,
    refuse_writes: AtomicBool,
    delay_ms: AtomicU64,
    gone: AtomicBool,
}

pub struct Device {
    pub address: SocketAddr,
    shared: Arc<Shared>,
}

impl Device {
    /// All inputs are on, and the input register is 100.
    pub fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let shared = Arc::new(Shared::default());
        let for_thread = Arc::clone(&shared);
        thread::spawn(move || accept(&listener, &for_thread));
        Self { address, shared }
    }

    /// Breaks all connections, and every new one, until `connect` is called. The outputs stay as
    /// they are.
    pub fn disconnect(&self) {
        self.shared.down.store(true, Ordering::SeqCst);
        for stream in self.shared.streams.lock().unwrap().drain(..) {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    pub fn connect(&self) {
        self.shared.down.store(false, Ordering::SeqCst);
    }

    /// Each request still acts at once, but its answer takes this long.
    pub fn answer_after(&self, delay: Duration) {
        let ms = delay.as_millis() as u64;
        self.shared.delay_ms.store(ms, Ordering::SeqCst);
    }

    /// Answers every write with an exception, and doesn't do it.
    pub fn refuse_writes(&self, refuse: bool) {
        self.shared.refuse_writes.store(refuse, Ordering::SeqCst);
    }

    /// As after a crash of another PLC.
    pub fn set(&self, coils: u8, register: u16) {
        let mut outputs = self.shared.outputs.lock().unwrap();
        outputs.coils = coils;
        outputs.register = register;
    }

    pub fn outputs(&self) -> Outputs {
        self.shared.outputs.lock().unwrap().clone()
    }

    /// Waits until `done` is true for the outputs of this device.
    #[track_caller]
    pub fn wait(&self, done: impl Fn(&Outputs) -> bool) -> Outputs {
        let start = Instant::now();
        loop {
            let outputs = self.outputs();
            if done(&outputs) {
                return outputs;
            }
            assert!(start.elapsed() < DEADLINE, "still {outputs:?}");
            thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        self.shared.gone.store(true, Ordering::SeqCst);
        self.disconnect();
        let _ = TcpStream::connect(self.address); // ends the wait for the next connection
    }
}

fn accept(listener: &TcpListener, shared: &Arc<Shared>) {
    for stream in listener.incoming() {
        if shared.gone.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        let Ok(copy) = stream.try_clone() else {
            continue;
        };
        shared.streams.lock().unwrap().push(copy);
        if shared.down.load(Ordering::SeqCst) {
            let _ = stream.shutdown(Shutdown::Both);
            continue;
        }
        let number = {
            let mut outputs = shared.outputs.lock().unwrap();
            outputs.connections += 1;
            outputs.connections
        };
        let shared = Arc::clone(shared);
        thread::spawn(move || serve(stream, number, &shared));
    }
}

fn serve(mut stream: TcpStream, number: u32, shared: &Shared) -> io::Result<()> {
    loop {
        let mut header = [0; 7];
        stream.read_exact(&mut header)?;
        let mut request = vec![0; usize::from(u16::from_be_bytes([header[4], header[5]])) - 1];
        stream.read_exact(&mut request)?;
        if shared.down.load(Ordering::SeqCst) {
            return Ok(());
        }
        let answer = act(&request, number, shared);
        let delay = shared.delay_ms.load(Ordering::SeqCst);
        if delay > 0 {
            thread::sleep(Duration::from_millis(delay));
        }
        header[4..6].copy_from_slice(&(answer.len() as u16 + 1).to_be_bytes());
        stream.write_all(&[&header[..], &answer].concat())?;
    }
}

/// Does what the request says and returns the answer.
fn act(request: &[u8], number: u32, shared: &Shared) -> Vec<u8> {
    let mut outputs = shared.outputs.lock().unwrap();
    let is_write = matches!(request[0], 0x0F | 0x10);
    if is_write && shared.refuse_writes.load(Ordering::SeqCst) {
        outputs.refused.push(number);
        return vec![request[0] | 0x80, 4];
    }
    let old = (outputs.coils, outputs.register);
    let on = match request[0] {
        0x02 => return vec![0x02, 1, 0xFF],
        0x04 => return vec![0x04, 2, 0, 100],
        0x0F => {
            outputs.coils = request[6];
            request[6] != 0
        }
        0x10 => {
            outputs.register = u16::from_be_bytes([request[6], request[7]]);
            outputs.register != 0
        }
        other => return vec![other | 0x80, 1],
    };
    outputs.writes += 1;
    outputs.writes_on += u64::from(on);
    let new = (outputs.coils, outputs.register);
    if new != old {
        let text = format!("connection {number}: {old:?} -> {new:?}");
        outputs.log.push(text);
        outputs.off_since = outputs.are_off().then(Instant::now);
    }
    request[..5].to_vec()
}
