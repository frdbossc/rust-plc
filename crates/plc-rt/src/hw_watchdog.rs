//! Linux `/dev/watchdog` hardware watchdog interface.
//!
//! When armed on an industrial PC with a hardware WDT (`iTCO_wdt`, `sp5100_tco`,
//! Kontron/Advantech WDT, or ARM SoC WDT), a kernel hang or a panic in the scan
//! resets the system and drops the external watchdog safety relay.
//! Intentional clean runtime shutdown writes the Linux magic `'V'` character
//! before closing so planned stops disarm cleanly.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;

pub struct HardwareWatchdog {
    file: Option<File>,
    timeout_secs: u32,
}

#[cfg(target_os = "linux")]
mod sys {
    use core::ffi::{c_int, c_ulong};

    // Linux <linux/watchdog.h> ioctl numbers:
    // _IOR('W', 5, int)  = 0x8004_5705
    // _IOWR('W', 6, int) = 0xC004_5706
    pub const WDIOC_KEEPALIVE: c_ulong = 0x8004_5705;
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

    /// Opens a Linux watchdog device (typically `/dev/watchdog`) and configures
    /// its hardware reset timeout in seconds.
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

    #[inline]
    pub fn is_active(&self) -> bool {
        self.file.is_some()
    }

    #[inline]
    pub fn timeout_secs(&self) -> u32 {
        self.timeout_secs
    }

    /// Sends `WDIOC_KEEPALIVE` (`ioctl`, zero allocation) from the RT loop.
    #[inline]
    pub fn keepalive(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(ref f) = self.file {
            use std::os::fd::AsRawFd;
            let mut dummy: core::ffi::c_int = 0;
            let _ = unsafe { sys::ioctl(f.as_raw_fd(), sys::WDIOC_KEEPALIVE, &mut dummy) };
        }
    }

    /// Writes the Linux magic close byte `'V'` and closes the file descriptor
    /// so an intentional clean shutdown does not trigger a board reset.
    pub fn disarm_and_close(&mut self) {
        if let Some(mut f) = self.file.take() {
            let _ = f.write_all(b"V");
            let _ = f.flush();
        }
    }
}
