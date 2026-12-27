//! Monotonic nanosecond clock and drift-free absolute sleep (`TIMER_ABSTIME`).

#[cfg(target_os = "linux")]
mod sys {
    use core::ffi::{c_int, c_long};

    pub const CLOCK_MONOTONIC: c_int = 1;
    pub const TIMER_ABSTIME: c_int = 1;
    pub const EINTR: c_int = 4;

    #[repr(C)]
    #[derive(Copy, Clone)]
    pub struct Timespec {
        pub tv_sec: c_long,
        pub tv_nsec: c_long,
    }

    extern "C" {
        pub fn clock_gettime(clk_id: c_int, tp: *mut Timespec) -> c_int;
        pub fn clock_nanosleep(
            clockid: c_int,
            flags: c_int,
            request: *const Timespec,
            remain: *mut Timespec,
        ) -> c_int;
    }
}

/// Returns current monotonic timestamp in nanoseconds.
#[inline]
pub fn monotonic_now_ns() -> u64 {
    #[cfg(target_os = "linux")]
    {
        let mut ts = sys::Timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        let rc = unsafe { sys::clock_gettime(sys::CLOCK_MONOTONIC, &mut ts) };
        debug_assert_eq!(rc, 0);
        (ts.tv_sec as u64)
            .saturating_mul(1_000_000_000)
            .saturating_add(ts.tv_nsec as u64)
    }

    #[cfg(not(target_os = "linux"))]
    {
        use std::sync::OnceLock;
        use std::time::Instant;
        static ORIGIN: OnceLock<Instant> = OnceLock::new();
        let origin = ORIGIN.get_or_init(Instant::now);
        origin.elapsed().as_nanos() as u64
    }
}

/// Sleeps until an absolute `CLOCK_MONOTONIC` timestamp (nanoseconds).
///
/// Using `TIMER_ABSTIME` eliminates cumulative timer drift over long runtimes.
#[inline]
pub fn sleep_until_ns(target_ns: u64) {
    #[cfg(target_os = "linux")]
    {
        let req = sys::Timespec {
            tv_sec: (target_ns / 1_000_000_000) as core::ffi::c_long,
            tv_nsec: (target_ns % 1_000_000_000) as core::ffi::c_long,
        };
        loop {
            let rc = unsafe {
                sys::clock_nanosleep(
                    sys::CLOCK_MONOTONIC,
                    sys::TIMER_ABSTIME,
                    &req,
                    core::ptr::null_mut(),
                )
            };
            if rc != sys::EINTR {
                break;
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        let now = monotonic_now_ns();
        if target_ns > now {
            std::thread::sleep(std::time::Duration::from_nanos(target_ns - now));
        }
    }
}
