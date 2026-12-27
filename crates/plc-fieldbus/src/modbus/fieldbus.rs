//! The Modbus device as a fieldbus.
//!
//! TCP takes too long and too irregular for a scan. So a worker thread talks to the device, and
//! the scan only exchanges the latest inputs and outputs with it through two triple buffers. That
//! has two consequences:
//!
//! - The worker would go on with old outputs when the scan stands still, and the device could not
//!   notice. So the scan also counts, and when the count stands still the worker writes zeros.
//! - The worker outlives the scan. When the scan has ended, it writes zeros until the device has
//!   confirmed them, also when the device is only back after hours.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use plc_core::{DigitalIo, Fieldbus, PlcError, ProcessImage};
use plc_rt::{triple_buffer, ErrorLimit, TripleBufferReader, TripleBufferWriter};

use super::{ModbusError, ModbusTcpClient, ModbusTcpConfig};
use crate::status::BusStatus;

/// Before and after the scan there is no hurry, so a slow device gets more time: for the first
/// inputs, and to confirm the last zeros.
const PATIENT_TIMEOUT: Duration = Duration::from_secs(1);
const OFF_RETRY: Duration = Duration::from_millis(200);
/// For a worker that is just about to finish with the outputs.
const IDLE_LIMIT: Duration = Duration::from_millis(500);
/// A device may still act on a request this long after its connection broke. Zeros only count
/// when they come later.
const LATE_REQUEST: Duration = Duration::from_millis(500);

#[derive(Copy, Clone)]
struct Inputs<const DI: usize, const AI: usize> {
    di: DigitalIo<DI>,
    ai: [i32; AI],
}

#[derive(Copy, Clone)]
struct Outputs<const DO: usize, const AO: usize> {
    dq: DigitalIo<DO>,
    aq: [i32; AO],
}

impl<const DO: usize, const AO: usize> Outputs<DO, AO> {
    const OFF: Self = Self {
        dq: DigitalIo::new(),
        aq: [0; AO],
    };

    fn are_off(&self) -> bool {
        self.dq.as_bytes().iter().all(|&byte| byte == 0) && self.aq.iter().all(|&value| value == 0)
    }
}

#[derive(Default)]
struct Shared {
    /// Counts the scans.
    scans: AtomicU64,
    operational: AtomicBool,
    /// The worker has nothing to do: the outputs are off and no exchange runs.
    is_idle: AtomicBool,
    status: BusStatus,
}

type StartResult = Result<(), PlcError>;

pub struct ModbusTcpFieldbus<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
> {
    cfg: ModbusTcpConfig,
    inputs: TripleBufferReader<Inputs<DI, AI>>,
    outputs: TripleBufferWriter<Outputs<DO, AO>>,
    shared: Arc<Shared>,
    /// Starts the exchange. The worker ends when this is dropped and the outputs are off.
    starts: Sender<SyncSender<StartResult>>,
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize, const AXES: usize>
    ModbusTcpFieldbus<DI, DO, AI, AO, AXES>
{
    /// When no scan has written outputs for `scan_timeout`, the device gets zeros.
    ///
    /// Call this outside the scan thread: the worker inherits the priority and CPU core of the
    /// thread that makes it. Nothing is sent before `init`.
    pub fn new(cfg: ModbusTcpConfig, scan_timeout: Duration) -> io::Result<Self> {
        let (inputs_writer, inputs) = triple_buffer(Inputs {
            di: DigitalIo::new(),
            ai: [0; AI],
        });
        let (outputs, outputs_reader) = triple_buffer(Outputs::OFF);
        let shared = Arc::new(Shared::default());
        shared.status.set_has_worker();
        shared.is_idle.store(true, Ordering::Release);
        let (starts, start_requests) = mpsc::channel();
        let worker = Worker {
            cfg: cfg.clone(),
            scan_timeout,
            inputs: inputs_writer,
            outputs: outputs_reader,
            shared: Arc::clone(&shared),
            client: None,
            broken_at: None,
        };
        thread::Builder::new()
            .name("plc-modbus".to_string())
            .spawn(move || worker.serve(&start_requests))?;
        Ok(Self {
            cfg,
            inputs,
            outputs,
            shared,
            starts,
        })
    }

    pub fn status(&self) -> BusStatus {
        self.shared.status.clone()
    }
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize, const AXES: usize> Drop
    for ModbusTcpFieldbus<DI, DO, AI, AO, AXES>
{
    fn drop(&mut self) {
        self.shared.status.set_stop(true);
    }
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize, const AXES: usize>
    Fieldbus<DI, DO, AI, AO, AXES> for ModbusTcpFieldbus<DI, DO, AI, AO, AXES>
{
    /// Reads the inputs once, so the first scan has valid ones. After an error the worker turns
    /// the outputs off: another PLC may have left them on.
    ///
    /// Also starts again after a stop, but only when the outputs are off.
    fn init(&mut self) -> StartResult {
        if usize::from(self.cfg.di_bit_count) > DI * 8
            || usize::from(self.cfg.dq_bit_count) > DO * 8
            || usize::from(self.cfg.ai_reg_count) > AI
            || usize::from(self.cfg.aq_reg_count) > AO
        {
            return Err(PlcError::InvalidConfig);
        }
        let start = Instant::now();
        while !self.shared.is_idle.load(Ordering::Acquire) {
            if start.elapsed() >= IDLE_LIMIT {
                // The worker keeps the reason in the status up to date.
                return Err(PlcError::FieldbusNotInitialized);
            }
            thread::sleep(Duration::from_millis(5));
        }
        self.shared.is_idle.store(false, Ordering::Release);
        self.shared.status.set_stop(false);
        let (reply, result) = mpsc::sync_channel(1);
        self.starts
            .send(reply)
            .map_err(|_| PlcError::InvalidState)?;
        // A connect and two requests, and time for a PC that is busy.
        let limit = 3 * PATIENT_TIMEOUT + Duration::from_secs(5);
        result
            .recv_timeout(limit)
            .unwrap_or(Err(PlcError::FieldbusNotInitialized))
    }

    #[inline]
    fn read_inputs(
        &mut self,
        image: &mut ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<(), PlcError> {
        if !self.is_operational() {
            return Err(PlcError::CommunicationLost);
        }
        let inputs = self.inputs.read();
        image.di = inputs.di;
        image.ai = inputs.ai;
        Ok(())
    }

    #[inline]
    fn write_outputs(
        &mut self,
        image: &ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<(), PlcError> {
        if !self.is_operational() {
            return Err(PlcError::CommunicationLost);
        }
        self.outputs.publish(Outputs {
            dq: image.dq,
            aq: image.aq,
        });
        self.shared.scans.fetch_add(1, Ordering::Release);
        Ok(())
    }

    /// Doesn't wait for the device. `BusStatus::outputs_off` tells when it has confirmed.
    fn safe_stop(&mut self) {
        self.outputs.publish(Outputs::OFF);
        self.shared.status.set_stop(true);
        self.shared.operational.store(false, Ordering::Release);
    }

    fn is_operational(&self) -> bool {
        self.shared.operational.load(Ordering::Acquire)
    }

    fn name(&self) -> &str {
        "modbus-tcp"
    }
}

struct Worker<const DI: usize, const DO: usize, const AI: usize, const AO: usize> {
    cfg: ModbusTcpConfig,
    scan_timeout: Duration,
    inputs: TripleBufferWriter<Inputs<DI, AI>>,
    outputs: TripleBufferReader<Outputs<DO, AO>>,
    shared: Arc<Shared>,
    /// `None` after anything went wrong with the last one.
    client: Option<ModbusTcpClient>,
    /// When the last connection broke that may have carried outputs that are on.
    broken_at: Option<Instant>,
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize> Worker<DI, DO, AI, AO> {
    fn serve(mut self, starts: &Receiver<SyncSender<StartResult>>) {
        while let Ok(reply) = starts.recv() {
            let result = self.start();
            self.shared
                .operational
                .store(result.is_ok(), Ordering::Release);
            let is_wanted = reply.send(result).is_ok();
            if result.is_ok() && is_wanted {
                self.exchange_until_stop();
            }
            self.shared.operational.store(false, Ordering::Release);
            self.turn_off();
            self.shared.is_idle.store(true, Ordering::Release);
        }
    }

    fn start(&mut self) -> StartResult {
        let inputs = self.request(PATIENT_TIMEOUT, read_inputs);
        match &inputs {
            Ok(_) => self.shared.status.set_start_problem(None),
            Err(e) => self.report(e),
        }
        self.inputs
            .publish(inputs.map_err(|_| PlcError::FieldbusNotInitialized)?);
        Ok(())
    }

    /// Why the bus did not start, or does not start again.
    fn report(&self, error: &ModbusError) {
        let text = format!("Modbus device {}: {error}", self.cfg.remote_addr);
        self.shared.status.set_start_problem(Some(text));
    }

    /// Ends on a stop, or when the connection is lost.
    fn exchange_until_stop(&mut self) {
        let mut errors = ErrorLimit::new(self.cfg.max_comm_errors);
        let mut scans = self.shared.scans.load(Ordering::Acquire);
        let mut last_scan = Instant::now();
        while !self.shared.status.must_stop() {
            let now = self.shared.scans.load(Ordering::Acquire);
            if now != scans {
                scans = now;
                last_scan = Instant::now();
            }
            let outputs = if last_scan.elapsed() > self.scan_timeout {
                Outputs::OFF
            } else {
                *self.outputs.read()
            };
            if !outputs.are_off() {
                self.shared.status.set_outputs_off(false);
                // Whoever stops the bus and then finds the outputs off can rely on it: a stop
                // that came before the line above is seen here, and nothing is turned on.
                if self.shared.status.must_stop() {
                    return;
                }
            }
            match self.exchange(&outputs) {
                Ok(inputs) => {
                    self.inputs.publish(inputs);
                    errors.clear();
                }
                Err(e) => {
                    if e.breaks_connection() {
                        self.shared.status.count_lost_frame();
                        self.broken_at = Some(Instant::now());
                    }
                    if errors.add() {
                        return;
                    }
                }
            }
            thread::sleep(self.cfg.poll_interval);
        }
    }

    fn exchange(&mut self, outputs: &Outputs<DO, AO>) -> Result<Inputs<DI, AI>, ModbusError> {
        let start = Instant::now();
        let timeout = self.cfg.socket_timeout;
        self.request(timeout, |client, cfg| write_coils(client, cfg, outputs))?;
        self.request(timeout, |client, cfg| write_registers(client, cfg, outputs))?;
        if outputs.are_off() && self.nothing_is_late(start) {
            self.shared.status.set_outputs_off(true);
        }
        self.request(timeout, read_inputs)
    }

    /// Writes zeros over new connections until the device has confirmed them.
    fn turn_off(&mut self) {
        self.client = None;
        let off = Outputs::<DO, AO>::OFF;
        while !self.shared.status.has_given_up() {
            let start = Instant::now();
            // Always both: one of them may work.
            let coils = self.request(PATIENT_TIMEOUT, |client, cfg| {
                write_coils(client, cfg, &off)
            });
            let registers = self.request(PATIENT_TIMEOUT, |client, cfg| {
                write_registers(client, cfg, &off)
            });
            match coils.and(registers) {
                Ok(()) if self.nothing_is_late(start) => {
                    self.shared.status.set_outputs_off(true);
                    break;
                }
                Ok(()) => {}
                Err(e) => self.report(&e),
            }
            thread::sleep(OFF_RETRY);
        }
        self.client = None; // the device may allow only a few connections
    }

    /// Whether zeros that were sent at `start` are the last thing the device acts on.
    fn nothing_is_late(&self, start: Instant) -> bool {
        self.broken_at
            .is_none_or(|broken_at| start.saturating_duration_since(broken_at) >= LATE_REQUEST)
    }

    /// Uses the connection, or a new one when there is none. An error drops it, except when it
    /// was a proper answer.
    fn request<T>(
        &mut self,
        timeout: Duration,
        request: impl FnOnce(&mut ModbusTcpClient, &ModbusTcpConfig) -> Result<T, ModbusError>,
    ) -> Result<T, ModbusError> {
        let mut client = match self.client.take() {
            Some(client) => client,
            None => ModbusTcpClient::connect(self.cfg.remote_addr, self.cfg.unit_id, timeout)?,
        };
        client.timeout = timeout;
        let result = request(&mut client, &self.cfg);
        if !result.as_ref().is_err_and(ModbusError::breaks_connection) {
            self.client = Some(client);
        }
        result
    }
}

fn read_inputs<const DI: usize, const AI: usize>(
    client: &mut ModbusTcpClient,
    cfg: &ModbusTcpConfig,
) -> Result<Inputs<DI, AI>, ModbusError> {
    let mut di = DigitalIo::<DI>::new();
    if cfg.di_bit_count > 0 {
        let bits = client.read_discrete_inputs(cfg.di_start_addr, cfg.di_bit_count)?;
        for (i, &b) in bits.iter().enumerate() {
            di.set(i / 8, (i % 8) as u8, b);
        }
    }

    let mut ai = [0i32; AI];
    if cfg.ai_reg_count > 0 {
        let regs = client.read_input_registers(cfg.ai_start_addr, cfg.ai_reg_count)?;
        for (i, &w) in regs.iter().enumerate() {
            ai[i] = i32::from(w as i16);
        }
    }
    Ok(Inputs { di, ai })
}

fn write_coils<const DO: usize, const AO: usize>(
    client: &mut ModbusTcpClient,
    cfg: &ModbusTcpConfig,
    outputs: &Outputs<DO, AO>,
) -> Result<(), ModbusError> {
    if cfg.dq_bit_count == 0 {
        return Ok(());
    }
    let coils: Vec<bool> = (0..usize::from(cfg.dq_bit_count))
        .map(|i| outputs.dq.get(i / 8, (i % 8) as u8))
        .collect();
    client.write_multiple_coils(cfg.dq_start_addr, &coils)
}

fn write_registers<const DO: usize, const AO: usize>(
    client: &mut ModbusTcpClient,
    cfg: &ModbusTcpConfig,
    outputs: &Outputs<DO, AO>,
) -> Result<(), ModbusError> {
    if cfg.aq_reg_count == 0 {
        return Ok(());
    }
    let registers: Vec<u16> = outputs
        .aq
        .iter()
        .take(usize::from(cfg.aq_reg_count))
        .map(|&value| value.clamp(i16::MIN.into(), i16::MAX.into()) as i16 as u16)
        .collect();
    client.write_multiple_registers(cfg.aq_start_addr, &registers)
}
