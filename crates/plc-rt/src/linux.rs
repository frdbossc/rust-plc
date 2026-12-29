//! Linux real-time thread configuration: `SCHED_FIFO`, CPU affinity,
//! `mlockall`, and stack pre-faulting.
//!
//! When running without `CAP_SYS_NICE` / `CAP_IPC_LOCK` (e.g., on a dev laptop),
//! `apply_rt_settings` records warnings in `RtApplyReport` instead of panicking
//! so simulation runs continue seamlessly.

#[derive(Clone, Debug)]
pub struct RtConfig {
    /// Pin the RT thread to this logical CPU core (`None` = do not pin).
    pub cpu_core: Option<usize>,
    /// `SCHED_FIFO` real-time priority (`1..=99`, typical PLC core: `80`).
    pub fifo_priority: Option<i32>,
    /// Lock current and future process memory pages (`mlockall`).
    pub lock_memory: bool,
    /// Stack size in bytes to touch before entering the RT loop.
    pub prefault_stack_bytes: usize,
}

impl Default for RtConfig {
    fn default() -> Self {
        Self {
            cpu_core: None,
            fifo_priority: Some(80),
            lock_memory: true,
            prefault_stack_bytes: 128 * 1024,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct RtApplyReport {
    pub affinity_applied: bool,
    pub scheduler_applied: bool,
    pub memory_locked: bool,
    pub stack_prefaulted: bool,
    pub warnings: Vec<String>,
}

/// Touches stack pages before entering the deterministic scan loop to avoid
/// minor page faults during early cycles.
#[inline(never)]
pub fn prefault_stack(bytes: usize) {
    // Fault in 4 KiB page increments using a fixed chunk so we never risk a huge frame.
    const CHUNK: usize = 4096;
    let pages = bytes.div_ceil(CHUNK);
    fn touch_recursive(remaining: usize) {
        if remaining == 0 {
            return;
        }
        let mut buf = [0u8; CHUNK];
        // Volatile write prevents the optimizer from eliding the stack allocation.
        unsafe {
            core::ptr::write_volatile(&mut buf[0], remaining as u8);
            core::ptr::write_volatile(&mut buf[CHUNK - 1], 0xA5);
        }
        touch_recursive(remaining - 1);
    }
    touch_recursive(pages.min(64));
}

#[cfg(target_os = "linux")]
mod sys {
    use core::ffi::c_int;

    pub const SCHED_FIFO: c_int = 1;
    pub const MCL_CURRENT: c_int = 1;
    pub const MCL_FUTURE: c_int = 2;

    #[repr(C)]
    pub struct SchedParam {
        pub sched_priority: c_int,
    }

    #[repr(C)]
    pub struct CpuSet {
        pub bits: [u64; 16], // 1024 CPUs (matches glibc CPU_SETSIZE)
    }

    impl CpuSet {
        pub fn single(cpu: usize) -> Option<Self> {
            if cpu >= 1024 {
                return None;
            }
            let mut set = Self { bits: [0; 16] };
            set.bits[cpu / 64] |= 1u64 << (cpu % 64);
            Some(set)
        }
    }

    extern "C" {
        pub fn sched_setscheduler(pid: c_int, policy: c_int, param: *const SchedParam) -> c_int;
        pub fn sched_setaffinity(pid: c_int, cpusetsize: usize, mask: *const CpuSet) -> c_int;
        pub fn mlockall(flags: c_int) -> c_int;
    }
}

/// Applies configured Linux RT policies to the calling thread.
pub fn apply_rt_settings(cfg: &RtConfig) -> RtApplyReport {
    let mut report = RtApplyReport::default();

    #[cfg(target_os = "linux")]
    {
        if cfg.lock_memory {
            let rc = unsafe { sys::mlockall(sys::MCL_CURRENT | sys::MCL_FUTURE) };
            if rc == 0 {
                report.memory_locked = true;
            } else {
                let err = std::io::Error::last_os_error();
                report.warnings.push(format!(
                    "mlockall failed ({err}); grant CAP_IPC_LOCK for hard RT"
                ));
            }
        }

        if let Some(core) = cfg.cpu_core {
            match sys::CpuSet::single(core) {
                Some(set) => {
                    let rc = unsafe {
                        sys::sched_setaffinity(0, core::mem::size_of::<sys::CpuSet>(), &set)
                    };
                    if rc == 0 {
                        report.affinity_applied = true;
                    } else {
                        let err = std::io::Error::last_os_error();
                        report
                            .warnings
                            .push(format!("sched_setaffinity(cpu={core}) failed ({err})"));
                    }
                }
                None => {
                    report
                        .warnings
                        .push(format!("cpu_core={core} exceeds Linux CPU_SETSIZE (1024)"));
                }
            }
        }

        if let Some(prio) = cfg.fifo_priority {
            let clamped = prio.clamp(1, 99);
            let param = sys::SchedParam {
                sched_priority: clamped,
            };
            let rc = unsafe { sys::sched_setscheduler(0, sys::SCHED_FIFO, &param) };
            if rc == 0 {
                report.scheduler_applied = true;
            } else {
                let err = std::io::Error::last_os_error();
                report.warnings.push(format!(
                    "SCHED_FIFO(prio={clamped}) failed ({err}); running normal priority (grant CAP_SYS_NICE for RT)"
                ));
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        if cfg.lock_memory || cfg.cpu_core.is_some() || cfg.fifo_priority.is_some() {
            report
                .warnings
                .push("non-Linux host: SCHED_FIFO/affinity/mlockall skipped".to_string());
        }
    }

    if cfg.prefault_stack_bytes > 0 {
        prefault_stack(cfg.prefault_stack_bytes);
        report.stack_prefaulted = true;
    }

    report
}
