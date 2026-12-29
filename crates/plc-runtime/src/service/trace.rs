//! The trace of the last scans.

use std::fmt::Write;
use std::sync::atomic::Ordering;

use crate::lock;

use super::{Result, SampleView, Service, TraceView};

impl Service {
    pub fn trace(&self) -> TraceView {
        let mut reader = lock(&self.trace);
        let trace = reader.read();
        let samples = trace.samples[..trace.len].iter().map(|s| SampleView {
            cycle: s.cycle,
            di: s.di,
            dq: s.dq,
            ai: s.ai,
            aq: s.aq,
            fault_code: s.fault_code,
            wakeup_jitter_us: s.wakeup_jitter_us,
            exec_us: s.exec_us,
            tasks_run: s.tasks_run,
        });
        TraceView {
            // After a panic the scan had no chance to freeze it.
            frozen: trace.frozen || self.died.get().is_some(),
            trigger_cycle: trace.trigger_cycle,
            samples: samples.collect(),
        }
    }

    pub fn trace_csv(&self) -> String {
        let mut out = String::from("cycle");
        for area in ["di", "dq", "ai", "aq"] {
            for i in 0..8 {
                let _ = write!(out, ",{area}{i}");
            }
        }
        out.push_str(",fault_code,wakeup_jitter_us,exec_us,tasks_run\n");
        for s in self.trace().samples {
            let bytes = s.di.into_iter().chain(s.dq).map(i32::from);
            let _ = write!(out, "{}", s.cycle);
            for value in bytes.chain(s.ai).chain(s.aq) {
                let _ = write!(out, ",{value}");
            }
            let _ = writeln!(
                out,
                ",{},{},{},{}",
                s.fault_code, s.wakeup_jitter_us, s.exec_us, s.tasks_run
            );
        }
        out
    }

    /// Starts an empty trace that waits for the next fault.
    pub fn rearm_trace(&self) -> Result<()> {
        self.check_scan()?;
        self.trace_rearm.store(true, Ordering::Release);
        self.settle()
    }
}
