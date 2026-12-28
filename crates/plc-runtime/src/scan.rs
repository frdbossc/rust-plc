//! The scan thread. It starts the bus, scans until something ends that, and starts the bus again
//! when it is told to or when the project wants it. Between the scans it still answers requests.

use std::io;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plc_core::{PlcError, PlcProgram};
use plc_rt::{
    apply_rt_settings, CyclicEngine, EngineConfig, HardwareWatchdog, Pulse, RtConfig, ScanChannels,
};

use crate::bus::Bus;
use crate::events::Severity;
use crate::fault::Cause;
use crate::host::{Frame, ProgramHost};
use crate::service::{ScanSide, Service};
use crate::state::State;
use crate::{AI_CHANNELS, AQ_CHANNELS, AXES, DI_BYTES, DQ_BYTES};

const STACK_BYTES: usize = 4 * 1024 * 1024;
const HW_WATCHDOG_TIMEOUT_S: u32 = 5;
/// Between two looks at the requests while no scan runs.
const IDLE_PERIOD: Duration = Duration::from_millis(10);
/// A bus that needs longer to start hangs.
const BUS_START_LIMIT: Duration = Duration::from_secs(180);
/// Before the first attempt to start the bus again. Each one after that waits twice as long.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// After scans for this long the pauses start from the beginning.
const STABLE: Duration = Duration::from_secs(30);

pub struct ScanConfig {
    pub engine: EngineConfig,
    pub rt: RtConfig,
    /// Refuse RUN when any requested real-time setting fails at startup.
    pub require_rt: bool,
    /// Such as `/dev/watchdog`.
    pub hw_watchdog: Option<PathBuf>,
}

type Engine = CyclicEngine<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES>;
type Channels = ScanChannels<Frame, DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS>;

struct Scan {
    bus: Bus,
    engine: Engine,
    host: ProgramHost,
    channels: Channels,
    hw_watchdog: Option<PathBuf>,
    pulse: Arc<Pulse>,
    service: Arc<Service>,
    stop: Arc<AtomicBool>,
}

/// Starts the thread. It runs until `stop` is set, or until a bug ends it and it tells the
/// service. `pulse` shows that it is alive.
pub fn spawn(
    config: ScanConfig,
    bus: Bus,
    side: ScanSide,
    service: Arc<Service>,
    stop: Arc<AtomicBool>,
    pulse: Arc<Pulse>,
) -> io::Result<JoinHandle<()>> {
    let (rt_ready_tx, rt_ready_rx) = mpsc::sync_channel::<()>(1);
    let handle = thread::Builder::new()
        .name("plc-scan".to_string())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            let ScanSide { mut host, channels } = side;
            let report = apply_rt_settings(&config.rt);
            for warning in &report.warnings {
                service.log(Severity::Warn, "Realtime", warning.clone());
            }
            if config.require_rt && !report.warnings.is_empty() {
                let reason = report.warnings.join("; ");
                service.block_run(reason.clone());
                host.forbid_run();
                service.log(
                    Severity::Warn,
                    "Realtime",
                    format!("--require-rt refused RUN: {reason}"),
                );
            }
            let _ = rt_ready_tx.send(());
            let mut scan = Scan {
                bus,
                engine: CyclicEngine::new(config.engine, Arc::clone(&pulse)),
                host,
                channels,
                hw_watchdog: config.hw_watchdog,
                pulse,
                service,
                stop,
            };
            if catch_unwind(AssertUnwindSafe(|| scan.run())).is_err() {
                // The engine didn't get to turn the outputs off.
                let _ = catch_unwind(AssertUnwindSafe(|| scan.bus.safe_stop()));
                // Nor to give out the last values.
                let _ = catch_unwind(AssertUnwindSafe(|| {
                    let mut image = *scan.engine.image();
                    image.clear_outputs();
                    scan.host.on_engine_end(&image);
                }));
                scan.service.scan_died(Cause::Panic);
                let text = "The scan thread is gone. plc-runtime must be restarted";
                scan.service.log(Severity::Fault, "PLC", text.to_string());
            }
            scan.service.scan_is_over();
            scan.pulse.end();
        })?;
    // Wait until real-time settings have been applied and any failures logged at startup.
    let _ = rt_ready_rx.recv();
    Ok(handle)
}

impl Scan {
    fn run(&mut self) {
        let mut pause = FIRST_PAUSE;
        let mut is_told = false;
        while !self.is_stopping() {
            match self.start_bus() {
                Ok(()) => {
                    let start = Instant::now();
                    if self.scan().is_none() {
                        return;
                    }
                    is_told = false;
                    if start.elapsed() >= STABLE {
                        pause = FIRST_PAUSE;
                    }
                }
                Err(error) => {
                    self.bus.safe_stop();
                    self.host.bus_did_not_start(error);
                }
            }
            if !self.wait_for_start(pause, is_told) {
                return;
            }
            is_told = true;
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    fn is_stopping(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    /// Starts the bus on another thread, because that can take long and requests must go on.
    fn start_bus(&mut self) -> Result<(), PlcError> {
        let begin = Instant::now();
        self.idle();
        let Scan {
            bus,
            engine,
            host,
            channels,
            ..
        } = self;
        let result = thread::scope(|scope| {
            let starter = thread::Builder::new()
                .name("plc-bus-start".to_string())
                .spawn_scoped(scope, || bus.init())
                .map_err(|_| PlcError::FieldbusNotInitialized)?;
            while !starter.is_finished() {
                // After the limit there are no more signs of life, and the process ends.
                if begin.elapsed() < BUS_START_LIMIT {
                    engine.idle(host, channels, make_frame);
                }
                thread::sleep(Duration::from_millis(1));
            }
            starter.join().unwrap_or_else(|bug| resume_unwind(bug))
        });
        if result.is_ok() {
            // No time for more: a device may turn its outputs off when the first scan is late.
            self.host.bus_started();
        }
        result
    }

    /// Returns why the scan ended by itself.
    fn scan(&mut self) -> Option<PlcError> {
        let (path, service) = (&self.hw_watchdog, &self.service);
        let report = self.engine.run(
            &mut *self.bus,
            &mut self.host,
            &self.stop,
            || open_watchdog(path.as_ref(), service),
            &mut self.channels,
            make_frame,
        );
        report.exit_error
    }

    fn idle(&mut self) {
        self.engine
            .idle(&mut self.host, &mut self.channels, make_frame);
    }

    /// In FAULT until somebody resets it, or until `pause` is over when the PLC goes on by
    /// itself. False when the process stops. `is_told`: the events say already that no scan runs.
    /// Attempts for hours would otherwise push the first fault out of them.
    fn wait_for_start(&mut self, pause: Duration, mut is_told: bool) -> bool {
        let due = Instant::now() + pause;
        while !self.is_stopping() {
            let left = due.saturating_duration_since(Instant::now());
            let retry_in = self.host.retry_is_planned().then_some(left);
            if retry_in == Some(Duration::ZERO) {
                self.host.retry_is_due();
            }
            self.host.set_retry_in(retry_in);
            self.idle();
            if self.host.state() == State::Starting {
                self.host.set_retry_in(None);
                return true;
            }
            if !is_told {
                is_told = true;
                self.service.scan_ended(retry_in);
            }
            thread::sleep(IDLE_PERIOD);
        }
        false
    }
}

fn make_frame(
    cycle: u64,
    image: &crate::Image,
    host: &ProgramHost,
    jitter: &plc_rt::JitterSnapshot,
) -> Frame {
    host.frame(cycle, image, jitter)
}

/// A watchdog that can't open is a warning.
fn open_watchdog(path: Option<&PathBuf>, service: &Service) -> HardwareWatchdog {
    let Some(path) = path else {
        return HardwareWatchdog::disabled();
    };
    HardwareWatchdog::open_device(path, HW_WATCHDOG_TIMEOUT_S).unwrap_or_else(|e| {
        let text = format!("the hardware watchdog is off: {e}");
        service.log(Severity::Warn, "Realtime", text);
        HardwareWatchdog::disabled()
    })
}

#[cfg(test)]
mod tests;
