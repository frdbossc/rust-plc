//! Watches the scan thread from outside. A scan that never returns can't end itself, and its
//! thread can't be stopped. So the process ends, and systemd starts it again.

use std::io;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plc_rt::{apply_rt_settings, Pulse, PulseWatch, RtConfig};

use crate::events::Severity;
use crate::fault::Cause;
use crate::log;
use crate::service::Service;

/// The exit code after a scan that never returned.
pub const EXIT_HANG: i32 = 3;

const CHECK_INTERVAL: Duration = Duration::from_millis(20);
/// For the device to confirm that its outputs are off.
const OUTPUTS_OFF_LIMIT: Duration = Duration::from_secs(5);
const LOG_LIMIT: Duration = Duration::from_millis(500);

/// A scan is over the watchdog time long before this. The rest is for a PC that is busy.
pub fn timeout(watchdog_timeout: Duration) -> Duration {
    (2 * watchdog_timeout).max(watchdog_timeout + Duration::from_secs(1))
}

/// Above the scan and the frames of the bus, and never on the CPU core that a scan in an endless
/// loop would keep for itself.
fn rt_settings(scan: &RtConfig) -> RtConfig {
    RtConfig {
        cpu_core: scan.cpu_core.map(|core| usize::from(core == 0)),
        fifo_priority: scan.fifo_priority.map(|p| (p + 10).min(99)),
        lock_memory: scan.lock_memory,
        prefault_stack_bytes: 0,
    }
}

/// Runs until `stop` is set. The scan thread shares only `pulse` with it, which has no locks.
pub fn spawn(
    pulse: Arc<Pulse>,
    scan_rt: &RtConfig,
    service: Arc<Service>,
    stop: Arc<AtomicBool>,
) -> io::Result<JoinHandle<()>> {
    let rt = rt_settings(scan_rt);
    thread::Builder::new()
        .name("plc-hang-watch".to_string())
        .spawn(move || {
            for warning in apply_rt_settings(&rt).warnings {
                service.log(Severity::Warn, "Realtime", warning);
            }
            let mut watch = PulseWatch::new(&pulse);
            while !stop.load(Ordering::Acquire) {
                if let Some(silent) = watch.overdue(&pulse) {
                    end_process(&service, silent);
                }
                thread::park_timeout(CHECK_INTERVAL);
            }
        })
}

fn end_process(service: &Service, silent: Duration) -> ! {
    let ms = u32::try_from(silent.as_millis()).unwrap_or(u32::MAX);
    service.scan_died(Cause::Hang { ms });
    let start = Instant::now();
    if service.turn_outputs_off() {
        while !service.outputs_off() && start.elapsed() < OUTPUTS_OFF_LIMIT {
            thread::sleep(Duration::from_millis(5));
        }
    }
    let text = if service.outputs_off() {
        "The outputs are off. The process ends".to_string()
    } else {
        service.not_confirmed("The process ends")
    };
    service.log(Severity::Fault, "PLC", text);
    log::flush(LOG_LIMIT);
    process::exit(EXIT_HANG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_is_above_the_scan_and_on_another_core() {
        let settings = |cpu_core, fifo_priority| {
            let rt = rt_settings(&RtConfig {
                cpu_core,
                fifo_priority,
                ..RtConfig::default()
            });
            (rt.cpu_core, rt.fifo_priority)
        };
        assert_eq!(settings(Some(2), Some(80)), (Some(0), Some(90)));
        assert_eq!(settings(Some(0), Some(95)), (Some(1), Some(99)));
        assert_eq!(settings(None, None), (None, None));
    }

    #[test]
    fn a_scan_that_only_takes_long_is_no_hang() {
        for ms in [20, 500, 20_000] {
            let watchdog = Duration::from_millis(ms);
            assert!(timeout(watchdog) >= watchdog + Duration::from_secs(1));
        }
    }
}
