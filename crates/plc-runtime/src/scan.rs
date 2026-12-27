//! The scan thread.

use std::io;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::thread::{self, JoinHandle};

use plc_rt::{apply_rt_settings, CyclicEngine, EngineConfig, HardwareWatchdog, RtConfig};

use crate::bus::Bus;
use crate::events::Severity;
use crate::fault::{Cause, Fault};
use crate::service::{ScanSide, Service};

const STACK_BYTES: usize = 4 * 1024 * 1024;
const HW_WATCHDOG_TIMEOUT_S: u32 = 5;

pub struct ScanConfig {
    pub engine: EngineConfig,
    pub rt: RtConfig,
    /// Such as `/dev/watchdog`.
    pub hw_watchdog: Option<PathBuf>,
}

/// Starts the scan. It runs until `stop` is set, or ends by itself and tells the service.
pub fn spawn(
    config: ScanConfig,
    mut bus: Bus,
    side: ScanSide,
    service: Arc<Service>,
    stop: Arc<AtomicBool>,
) -> io::Result<JoinHandle<()>> {
    thread::Builder::new()
        .name("plc-scan".to_string())
        .stack_size(STACK_BYTES)
        .spawn(move || {
            for warning in apply_rt_settings(&config.rt).warnings {
                service.log(Severity::Warn, "Realtime", warning);
            }
            let path = config.hw_watchdog;
            let watchdog_log = Arc::clone(&service);
            let engine = CyclicEngine::new(config.engine);
            let ScanSide { mut host, channels } = side;
            let run = catch_unwind(AssertUnwindSafe(|| {
                engine.run(
                    &mut *bus,
                    &mut host,
                    &stop,
                    || open_watchdog(path, &watchdog_log),
                    channels,
                    |cycle, image, host, jitter| host.frame(cycle, image, jitter),
                )
            }));
            let cause = match run {
                Ok(report) => report.exit_error.map(Cause::Engine),
                Err(_) => {
                    // The engine didn't get to turn the outputs off.
                    let _ = catch_unwind(AssertUnwindSafe(|| bus.safe_stop()));
                    Some(Cause::Panic)
                }
            };
            if let Some(cause) = cause {
                let cycle = service.frame().cycle;
                service.scan_ended(Fault { cause, cycle });
            }
        })
}

/// A watchdog that can't open is a warning.
fn open_watchdog(path: Option<PathBuf>, service: &Service) -> HardwareWatchdog {
    let Some(path) = path else {
        return HardwareWatchdog::disabled();
    };
    HardwareWatchdog::open_device(&path, HW_WATCHDOG_TIMEOUT_S).unwrap_or_else(|e| {
        let text = format!("the hardware watchdog is off: {e}");
        service.log(Severity::Warn, "Realtime", text);
        HardwareWatchdog::disabled()
    })
}

#[cfg(test)]
mod tests;
