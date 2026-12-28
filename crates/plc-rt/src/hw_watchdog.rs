//! The hardware watchdog of the PC, `/dev/watchdog` on Linux.
//!
//! From the moment the device is open, something must write to it now and then, otherwise the
//! hardware resets the PC. Only a `V` before the device closes turns it off.

use std::fs::File;
#[cfg(target_os = "linux")]
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

pub struct HardwareWatchdog {
    file: Option<File>,
    timeout_secs: u32,
}

#[cfg(target_os = "linux")]
mod sys {
    use core::ffi::{c_int, c_ulong};

    // _IOWR('W', 6, int) of <linux/watchdog.h>
    pub const WDIOC_SETTIMEOUT: c_ulong = 0xC004_5706;

    extern "C" {
        pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    }
}

impl HardwareWatchdog {
    pub const fn disabled() -> Self {
        Self {
            file: None,
            timeout_secs: 0,
        }
    }

    /// Opens the device. The watchdog runs from here on.
    pub fn open_device(path: &Path, timeout_secs: u32) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        {
            use std::os::fd::AsRawFd;

            let file = OpenOptions::new()
                .write(true)
                .open(path)
                .map_err(|e| format!("open({}) failed: {e}", path.display()))?;

            let mut secs = timeout_secs.max(1) as core::ffi::c_int;
            let rc = unsafe { sys::ioctl(file.as_raw_fd(), sys::WDIOC_SETTIMEOUT, &mut secs) };
            let actual_secs = if rc == 0 {
                secs.max(1) as u32
            } else {
                timeout_secs.max(1)
            };

            Ok(Self {
                file: Some(file),
                timeout_secs: actual_secs,
            })
        }

        #[cfg(not(target_os = "linux"))]
        {
            let _ = (path, timeout_secs);
            Err("hardware /dev/watchdog is only supported on Linux".into())
        }
    }

    pub fn is_active(&self) -> bool {
        self.file.is_some()
    }

    /// The PC gets a reset when this much time passes without `keepalive`.
    pub fn timeout_secs(&self) -> u32 {
        self.timeout_secs
    }

    /// Doesn't allocate.
    pub fn keepalive(&mut self) {
        if let Some(file) = &mut self.file {
            let _ = file.write(&[0]);
        }
    }

    /// Runs `work`, which may take longer than the watchdog allows. After `limit` the watchdog is
    /// no longer kept alive, so work that hangs still resets the PC.
    pub fn keep_alive_during(&mut self, limit: Duration, work: impl FnOnce()) {
        if self.file.is_none() {
            return work();
        }
        let interval = Duration::from_secs(self.timeout_secs.into()) / 4;
        let done = AtomicBool::new(false);
        let start = Instant::now();
        self.keepalive();
        thread::scope(|scope| {
            // Without the thread the work has one timeout to finish.
            let helper = thread::Builder::new()
                .name("plc-watchdog".to_string())
                .spawn_scoped(scope, || {
                    while !done.load(Ordering::Acquire) && start.elapsed() < limit {
                        self.keepalive();
                        thread::park_timeout(interval);
                    }
                });
            let _end = helper.as_ref().ok().map(|helper| EndHelper {
                done: &done,
                helper: helper.thread().clone(),
            });
            work();
        });
    }

    /// Turns the watchdog off.
    pub fn disarm_and_close(&mut self) {
        if let Some(mut file) = self.file.take() {
            let _ = file.write_all(b"V");
        }
    }
}

/// Ends the helper, also when the work panics.
struct EndHelper<'a> {
    done: &'a AtomicBool,
    helper: Thread,
}

impl Drop for EndHelper<'_> {
    fn drop(&mut self) {
        self.done.store(true, Ordering::Release);
        self.helper.unpark();
    }
}
