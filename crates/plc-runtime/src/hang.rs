//! Watches the scan thread from outside. A scan that never returns can't end itself, and its
//! thread can't be stopped. So the process ends, and systemd starts it again.

use std::io;
use std::process;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use plc_fieldbus::BusStatus;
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
    let (rt_ready_tx, rt_ready_rx) = mpsc::sync_channel::<()>(1);
    let handle = thread::Builder::new()
        .name("plc-hang-watch".to_string())
        .spawn(move || {
            for warning in apply_rt_settings(&rt).warnings {
                service.log(Severity::Warn, "Realtime", warning);
            }
            let _ = rt_ready_tx.send(());
            let mut watch = PulseWatch::new(&pulse);
            while !stop.load(Ordering::Acquire) {
                if let Some(silent) = watch.overdue(&pulse) {
                    end_process(&service, silent);
                }
                thread::park_timeout(CHECK_INTERVAL);
            }
        })?;
    let _ = rt_ready_rx.recv();
    Ok(handle)
}

fn end_process(service: &Arc<Service>, silent: Duration) -> ! {
    make_safe(service, silent);
    log::flush(LOG_LIMIT);
    process::exit(EXIT_HANG)
}

/// Turns the outputs off and tells about it. The scan thread may hold any lock, or keep a thread
/// that holds one off its CPU core. So this thread takes none, and the log gets its own.
fn make_safe(service: &Arc<Service>, silent: Duration) {
    let bus = service.bus_status();
    let can_turn_off = bus.is_some_and(BusStatus::turn_off);
    let ms = u32::try_from(silent.as_millis()).unwrap_or(u32::MAX);
    service.scan_died(Cause::Hang { ms });
    tell(service, |service| {
        service.watch(); // the fault itself
    });

    let start = Instant::now();
    let are_off = || bus.is_none_or(BusStatus::outputs_off);
    while can_turn_off && !are_off() && start.elapsed() < OUTPUTS_OFF_LIMIT {
        thread::sleep(Duration::from_millis(5));
    }
    let are_off = are_off();
    let told = tell(service, move |service| {
        let text = if are_off {
            "The outputs are off. The process ends".to_string()
        } else {
            service.not_confirmed("The process ends")
        };
        let text = format!("{text}, and retained variables stay as they were at the last save");
        service.log(Severity::Fault, "PLC", text);
    });
    let start = Instant::now();
    while told.as_ref().is_some_and(|t| !t.is_finished()) && start.elapsed() < LOG_LIMIT {
        thread::sleep(Duration::from_millis(5));
    }
}

/// Runs `log` on another thread. `None` when there is none.
fn tell(
    service: &Arc<Service>,
    log: impl FnOnce(&Service) + Send + 'static,
) -> Option<JoinHandle<()>> {
    let service = Arc::clone(service);
    let thread = thread::Builder::new().name("plc-hang-log".to_string());
    thread.spawn(move || log(&service)).ok()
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

    #[test]
    fn a_lock_that_the_scan_holds_does_not_hold_up_the_end() {
        let service = Arc::new(crate::service::testing::without_scan().0);
        let held = service.lock_frames_for_test();
        let start = Instant::now();
        make_safe(&service, Duration::from_millis(1500));
        assert!(start.elapsed() < Duration::from_secs(5));
        drop(held);
        let status = service.status();
        assert_eq!(status.state, "FAULT");
        let fault = status.fault.unwrap();
        assert_eq!(fault.code, 8);
        assert!(fault.message.contains("1500 ms"), "{}", fault.message);
    }
}
