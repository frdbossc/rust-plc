//! An EtherCAT line in memory, for tests of the driver: the registers, the EEPROM, the mapping of
//! the process data, the states and the watchdog of each device. Written from the EtherCAT
//! specification (ETG.1000.4 and ETG.2010), and only as far as the driver uses it. It is no proof
//! that a real terminal does the same.

use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixDatagram;
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use super::link::Open;

const MEMORY: usize = 0x2000;
const AL_CONTROL: usize = 0x0120;
const AL_STATUS: usize = 0x0130;
const EEPROM_CONTROL: usize = 0x0502;
const EEPROM_ADDRESS: usize = 0x0504;
const EEPROM_DATA: usize = 0x0508;
const FMMU: usize = 0x0600;
const SYNC_MANAGER: usize = 0x0800;
/// Where the process data is in the memory of a device.
const OUTPUT_DATA: usize = 0x0F00;
const INPUT_DATA: usize = 0x1000;

const SAFE_OP: u8 = 4;
const OP: u8 = 8;
const ERROR: u8 = 0x10;

/// A terminal with this many bits of process data. The control byte of the sync manager for the
/// outputs says whether it has a watchdog.
#[derive(Clone, Debug)]
pub struct Kind {
    pub name: &'static str,
    pub vendor_id: u32,
    pub product_code: u32,
    pub revision: u32,
    pub input_bits: u8,
    pub output_bits: u8,
    pub has_watchdog: bool,
}

pub struct Device {
    memory: Vec<u8>,
    eeprom: Vec<u8>,
    output_bytes: usize,
    last_frame: Instant,
    /// Process data came since SAFE-OP. A real device may need that before it goes to OP, and its
    /// watchdog runs from there on.
    has_data: bool,
    /// False for a coupler.
    needs_data: bool,
    /// The register for the watchdog time keeps its value, as in a device without a watchdog.
    pub ignores_watchdog_time: bool,
    pub refuses_op: bool,
    /// Simulates a slave failing to process its PDI datagram so its WKC contribution is omitted.
    pub drop_wkc: bool,
    pub watchdog_trips: u32,
}

impl Device {
    fn new(kind: &Kind) -> Self {
        let mut memory = vec![0; MEMORY];
        memory[AL_STATUS] = 1; // INIT
        memory[0x0110] = 0b0011_0000; // links on both sides
        memory[0x0400..0x0402].copy_from_slice(&2498u16.to_le_bytes());
        memory[0x0420..0x0422].copy_from_slice(&1000u16.to_le_bytes());
        Self {
            memory,
            eeprom: eeprom(kind),
            output_bytes: usize::from(kind.output_bits).div_ceil(8),
            last_frame: Instant::now(),
            has_data: false,
            needs_data: kind.input_bits + kind.output_bits > 0,
            ignores_watchdog_time: false,
            refuses_op: false,
            drop_wkc: false,
            watchdog_trips: 0,
        }
    }

    pub fn u16_at(&self, address: usize) -> u16 {
        u16::from_le_bytes([self.memory[address], self.memory[address + 1]])
    }

    fn u32_at(&self, address: usize) -> usize {
        usize::from(self.u16_at(address)) | usize::from(self.u16_at(address + 2)) << 16
    }

    pub fn state(&self) -> u8 {
        self.memory[AL_STATUS]
    }

    /// What is at the clamps: nothing without OP.
    pub fn outputs(&self) -> Vec<u8> {
        if self.state() == OP {
            self.memory[OUTPUT_DATA..OUTPUT_DATA + self.output_bytes].to_vec()
        } else {
            vec![0; self.output_bytes]
        }
    }

    pub fn set_input(&mut self, byte: usize, value: u8) {
        self.memory[INPUT_DATA + byte] = value;
    }

    fn write(&mut self, address: usize, data: &[u8]) {
        for (i, byte) in data.iter().enumerate() {
            let address = address + i;
            let is_fixed = self.ignores_watchdog_time && (0x0420..0x0422).contains(&address);
            if address < MEMORY && !is_fixed {
                self.memory[address] = *byte;
            }
        }
        let touches = |register: usize| (address..address + data.len()).contains(&register);
        if touches(AL_CONTROL) {
            let wanted = self.memory[AL_CONTROL] & 0x0F;
            if wanted == SAFE_OP {
                self.has_data = !self.needs_data;
            }
            if wanted != OP || (self.has_data && !self.refuses_op) {
                self.memory[AL_STATUS] = wanted;
            }
            self.last_frame = Instant::now();
        }
        if touches(EEPROM_CONTROL + 1) && self.memory[EEPROM_CONTROL + 1] & 1 != 0 {
            let start = self.u32_at(EEPROM_ADDRESS) * 2;
            for i in 0..4 {
                self.memory[EEPROM_DATA + i] = self.eeprom.get(start + i).copied().unwrap_or(0xFF);
            }
            self.memory[EEPROM_CONTROL + 1] = 0; // done, no error
        }
    }

    fn read(&self, address: usize, data: &mut [u8]) {
        for (i, byte) in data.iter_mut().enumerate() {
            *byte = self.memory.get(address + i).copied().unwrap_or(0);
        }
    }

    /// The part of a logical frame that is mapped to this device. Returns the working counter.
    fn exchange(&mut self, start: usize, data: &mut [u8]) -> u16 {
        let mut counter = 0;
        for fmmu in (FMMU..FMMU + 16 * 16).step_by(16) {
            let (logical, len) = (self.u32_at(fmmu), usize::from(self.u16_at(fmmu + 4)));
            let physical = usize::from(self.u16_at(fmmu + 8));
            let (kind, is_active) = (self.memory[fmmu + 11], self.memory[fmmu + 12] & 1 != 0);
            let is_inside = logical >= start && logical + len <= start + data.len();
            if !is_active || len == 0 || !is_inside {
                continue;
            }
            let part = &mut data[logical - start..logical - start + len];
            if kind & 1 != 0 && self.state() & 0x0F >= SAFE_OP {
                part.copy_from_slice(&self.memory[physical..physical + len]);
                if !self.drop_wkc {
                    counter += 1;
                }
            }
            if kind & 2 != 0 && self.state() & 0x0F >= SAFE_OP {
                self.memory[physical..physical + len].copy_from_slice(part);
                self.last_frame = Instant::now();
                if !self.drop_wkc {
                    counter += 2;
                }
            }
        }
        if counter > 0 {
            self.has_data = true;
            let wants_op = self.memory[AL_CONTROL] & 0x0F == OP && !self.refuses_op;
            if wants_op && self.state() == SAFE_OP {
                self.memory[AL_STATUS] = OP;
            }
        }
        counter
    }

    /// The time of the watchdog as it is set, when a sync manager for outputs has it on.
    pub fn watchdog(&self) -> Option<Duration> {
        let managers = (SYNC_MANAGER..SYNC_MANAGER + 8 * 8).step_by(8);
        let is_watched = managers.into_iter().any(|sm| {
            let (control, is_active) = (self.memory[sm + 4], self.memory[sm + 6] & 1 != 0);
            is_active && control & 0b0100_1111 == 0b0100_0100
        });
        let count = Duration::from_nanos(40) * (u32::from(self.u16_at(0x0400)) + 2);
        is_watched.then(|| count * u32::from(self.u16_at(0x0420)))
    }

    fn check_watchdog(&mut self) {
        let is_late = |limit| self.last_frame.elapsed() > limit;
        if self.state() == OP && self.watchdog().is_some_and(is_late) {
            self.memory[AL_STATUS] = SAFE_OP | ERROR;
            self.memory[OUTPUT_DATA..INPUT_DATA].fill(0);
            self.watchdog_trips += 1;
        }
    }
}

/// The content of the EEPROM of ETG.2010, without a mailbox.
fn eeprom(kind: &Kind) -> Vec<u8> {
    let mut bytes = vec![0; 0x80];
    bytes[0x10..0x14].copy_from_slice(&kind.vendor_id.to_le_bytes());
    bytes[0x14..0x18].copy_from_slice(&kind.product_code.to_le_bytes());
    bytes[0x18..0x1C].copy_from_slice(&kind.revision.to_le_bytes());
    let mut category = |number: u16, content: &[u8]| {
        let words = content.len().div_ceil(2);
        bytes.extend_from_slice(&number.to_le_bytes());
        bytes.extend_from_slice(&(words as u16).to_le_bytes());
        bytes.extend_from_slice(content);
        bytes.resize(bytes.len().next_multiple_of(2), 0);
    };
    let mut strings = vec![1, kind.name.len() as u8];
    strings.extend_from_slice(kind.name.as_bytes());
    category(10, &strings);
    let mut general = [0; 32];
    general[2] = 1; // the order number is string 1
    category(30, &general);

    let mut fmmus = Vec::new();
    let mut managers = Vec::new();
    let mut pdos = Vec::new();
    for (bits, is_output) in [(kind.output_bits, true), (kind.input_bits, false)] {
        if bits == 0 {
            continue;
        }
        let index = fmmus.len() as u8;
        fmmus.push(if is_output { 1 } else { 2 });
        let (address, control, usage) = if is_output {
            let watchdog = if kind.has_watchdog { 0x40 } else { 0 };
            (OUTPUT_DATA as u16, 0x04 | watchdog, 3)
        } else {
            (INPUT_DATA as u16, 0x00, 4)
        };
        managers.extend_from_slice(&address.to_le_bytes());
        managers.extend_from_slice(&u16::from(bits.div_ceil(8)).to_le_bytes());
        managers.extend_from_slice(&[control, 0, 1, usage]);
        let mut pdo = vec![0, if is_output { 0x16 } else { 0x1A }, 1, index, 0, 0, 0, 0];
        pdo.extend_from_slice(&[0, 0x60, 1, 0, 0, bits, 0, 0]);
        pdos.push((if is_output { 51 } else { 50 }, pdo));
    }
    if !fmmus.is_empty() {
        category(40, &fmmus);
        category(41, &managers);
    }
    for (number, pdo) in pdos {
        category(number, &pdo);
    }
    bytes.extend_from_slice(&[0xFF; 4]);
    bytes
}

#[derive(Default)]
struct Faults {
    is_cut: bool,
    lose_next: u32,
    delay_next: Option<Duration>,
    no_interface: bool,
}

struct State {
    devices: Vec<Device>,
    faults: Faults,
    frames: u64,
    opened: u32,
}

#[derive(Clone)]
pub struct Line(Arc<Mutex<State>>);

impl Line {
    pub fn new(kinds: &[Kind]) -> Self {
        Self(Arc::new(Mutex::new(State {
            devices: kinds.iter().map(Device::new).collect(),
            faults: Faults::default(),
            frames: 0,
            opened: 0,
        })))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    pub fn device<T>(&self, position: usize, look: impl FnOnce(&mut Device) -> T) -> T {
        look(&mut self.lock().devices[position])
    }

    /// No frame comes back any more, until the cable is back.
    pub fn cut(&self, is_cut: bool) {
        self.lock().faults.is_cut = is_cut;
    }

    pub fn lose(&self, frames: u32) {
        self.lock().faults.lose_next = frames;
    }

    /// The next frame comes back after this time.
    pub fn delay_one(&self, delay: Duration) {
        self.lock().faults.delay_next = Some(delay);
    }

    pub fn remove_interface(&self, is_gone: bool) {
        self.lock().faults.no_interface = is_gone;
    }

    pub fn frames(&self) -> u64 {
        self.lock().frames
    }

    pub fn opened(&self) -> u32 {
        self.lock().opened
    }

    /// For the driver, instead of a raw socket.
    pub fn open(&self) -> Open {
        let line = self.clone();
        Box::new(move || {
            let mut state = line.lock();
            if state.faults.no_interface {
                return Err(io::Error::other("no such device"));
            }
            state.opened += 1;
            drop(state);
            let (driver, network) = UnixDatagram::pair()?;
            driver.set_nonblocking(true)?;
            network.set_read_timeout(Some(Duration::from_millis(1)))?;
            let line = line.clone();
            thread::spawn(move || {
                // A closed end gives no error for reading, but for writing.
                line.serve(&network, || network.send(&[]).is_err());
            });
            Ok(File::from(OwnedFd::from(driver)))
        })
    }

    /// On a network interface, until `is_over`.
    pub fn serve_interface(&self, network: File, is_over: impl Fn() -> bool) {
        // Any socket can be used through this type.
        let network = UnixDatagram::from(OwnedFd::from(network));
        network.set_nonblocking(false).unwrap();
        network
            .set_read_timeout(Some(Duration::from_millis(1)))
            .unwrap();
        self.serve(&network, is_over);
    }

    fn serve(&self, network: &UnixDatagram, is_over: impl Fn() -> bool) {
        let mut buffer = [0; 1600];
        loop {
            let received = network.recv(&mut buffer);
            let mut state = self.lock();
            for device in &mut state.devices {
                device.check_watchdog();
            }
            let len = match received {
                Ok(0) => return,
                Ok(len) => len,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    drop(state);
                    if is_over() {
                        return;
                    }
                    continue;
                }
                Err(_) => return,
            };
            let is_own_answer = buffer[6] & 0x02 != 0; // on a loopback interface
            if state.faults.is_cut || is_own_answer {
                continue;
            }
            state.frames += 1;
            if state.faults.lose_next > 0 {
                state.faults.lose_next -= 1;
                continue;
            }
            let delay = state.faults.delay_next.take();
            pass_through(&mut state.devices, &mut buffer[..len]);
            drop(state);
            if let Some(delay) = delay {
                thread::sleep(delay);
            }
            let _ = network.send(&buffer[..len]);
        }
    }
}

/// Lets a frame go through all devices.
fn pass_through(devices: &mut [Device], frame: &mut [u8]) {
    frame[6] |= 0x02; // the first device marks the frame
    let mut at = 16;
    loop {
        let command = frame[at];
        let address = u32::from_le_bytes(frame[at + 2..at + 6].try_into().unwrap());
        let flags = u16::from_le_bytes([frame[at + 6], frame[at + 7]]);
        let len = usize::from(flags & 0x07FF);
        let (data, rest) = frame[at + 10..].split_at_mut(len);
        let counter = datagram(devices, command, address, data);
        let old = u16::from_le_bytes([rest[0], rest[1]]);
        rest[..2].copy_from_slice(&(old + counter).to_le_bytes());
        if command <= 9 {
            // By position: each device counts it up.
            let device = (address as u16).wrapping_add(devices.len() as u16);
            if matches!(command, 1..=3 | 7..=9) {
                frame[at + 2..at + 4].copy_from_slice(&device.to_le_bytes());
            }
        }
        at += 10 + len + 2;
        if flags & 0x8000 == 0 {
            return;
        }
    }
}

/// Returns what it adds to the working counter.
fn datagram(devices: &mut [Device], command: u8, address: u32, data: &mut [u8]) -> u16 {
    let (station, register) = (address as u16, usize::from((address >> 16) as u16));
    let mut counter = 0;
    let sent = data.to_vec();
    for (position, device) in devices.iter_mut().enumerate() {
        let is_at_position = station.wrapping_add(position as u16) == 0;
        let is_station = device.u16_at(0x0010) == station;
        let (reads, writes) = match command {
            1 => (is_at_position, false),
            2 => (false, is_at_position),
            4 => (is_station, false),
            5 => (false, is_station),
            7 => {
                let mut own = vec![0; data.len()];
                device.read(register, &mut own);
                for (byte, own) in data.iter_mut().zip(own) {
                    *byte |= own;
                }
                counter += 1;
                continue;
            }
            8 => (false, true),
            12 => {
                counter += device.exchange(address as usize, data);
                continue;
            }
            other => panic!("the driver sends command {other}, which this line does not know"),
        };
        if reads {
            device.read(register, data);
        }
        if writes {
            device.write(register, &sent);
        }
        counter += u16::from(reads || writes);
    }
    counter
}
