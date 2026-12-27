//! Zero-allocation 1 kHz Digital Oscilloscope & Black-Box Fault Trace Recorder.
//!
//! Continuously records cycle-accurate process waveforms in a fixed circular
//! buffer. When a fault occurs (`fault_code != 0` or E-stop drop), the recorder
//! captures `POST_TRIGGER_SAMPLES` after the trigger event and freezes the
//! waveform so humans or AI agents can inspect the exact pre- and post-fault
//! dynamics down to the individual millisecond.

/// Number of high-speed cyclic samples retained in one oscilloscope capture.
pub const TRACE_CAPACITY: usize = 256;
/// Number of post-trigger samples recorded after a fault edge before freezing.
pub const POST_TRIGGER_SAMPLES: usize = 64;

/// Single cycle-accurate oscilloscope sample (48 bytes, `Copy`).
#[derive(Copy, Clone, Debug, Default)]
pub struct TraceSample {
    pub cycle: u64,
    pub di0: u8,
    pub dq0: u8,
    pub fault_code: u16,
    pub ax0_target: i32,
    pub ax0_pos: i32,
    pub ax0_vel: i32,
    pub ax1_target: i32,
    pub ax1_pos: i32,
    pub heater_pv_x10: i16,
    pub heater_cv_x10: i16,
    pub wakeup_jitter_us: i32,
    pub exec_us: u32,
}

/// Ordered snapshot exported wait-free to the supervisory Web HMI / CSV / MCP plane.
#[derive(Copy, Clone, Debug)]
pub struct TraceCapture {
    pub len: usize,
    pub frozen: bool,
    pub trigger_cycle: Option<u64>,
    pub trigger_fault_code: u16,
    pub samples: [TraceSample; TRACE_CAPACITY],
}

impl Default for TraceCapture {
    fn default() -> Self {
        Self {
            len: 0,
            frozen: false,
            trigger_cycle: None,
            trigger_fault_code: 0,
            samples: [TraceSample::default(); TRACE_CAPACITY],
        }
    }
}

/// Real-time ring-buffer trace recorder (zero heap allocation).
pub struct TraceRecorder {
    ring: [TraceSample; TRACE_CAPACITY],
    write_pos: usize,
    total_written: usize,
    prev_fault: u16,
    post_remaining: Option<usize>,
    frozen: bool,
    trigger_cycle: Option<u64>,
    trigger_fault_code: u16,
}

impl Default for TraceRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl TraceRecorder {
    pub const fn new() -> Self {
        Self {
            ring: [TraceSample {
                cycle: 0,
                di0: 0,
                dq0: 0,
                fault_code: 0,
                ax0_target: 0,
                ax0_pos: 0,
                ax0_vel: 0,
                ax1_target: 0,
                ax1_pos: 0,
                heater_pv_x10: 0,
                heater_cv_x10: 0,
                wakeup_jitter_us: 0,
                exec_us: 0,
            }; TRACE_CAPACITY],
            write_pos: 0,
            total_written: 0,
            prev_fault: 0,
            post_remaining: None,
            frozen: false,
            trigger_cycle: None,
            trigger_fault_code: 0,
        }
    }

    #[inline]
    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// Re-arms the oscilloscope after a frozen fault trace has been acknowledged.
    #[inline]
    pub fn rearm(&mut self) {
        self.frozen = false;
        self.post_remaining = None;
        self.trigger_cycle = None;
        self.trigger_fault_code = 0;
    }

    /// Appends one cycle sample. Automatically arms post-trigger countdown on
    /// rising fault edge (`0 -> non-zero`) and freezes once post-trigger completes.
    #[inline]
    pub fn record(&mut self, sample: TraceSample) -> bool {
        let fault_rising = sample.fault_code != 0 && self.prev_fault == 0;
        self.prev_fault = sample.fault_code;

        if self.frozen {
            return false;
        }

        self.ring[self.write_pos] = sample;
        self.write_pos = (self.write_pos + 1) % TRACE_CAPACITY;
        self.total_written = self.total_written.saturating_add(1);

        if fault_rising && self.post_remaining.is_none() {
            self.trigger_cycle = Some(sample.cycle);
            self.trigger_fault_code = sample.fault_code;
            self.post_remaining = Some(POST_TRIGGER_SAMPLES);
        }

        if let Some(rem) = self.post_remaining {
            if rem <= 1 {
                self.post_remaining = None;
                self.frozen = true;
                return true; // Newly frozen this cycle!
            } else {
                self.post_remaining = Some(rem - 1);
            }
        }

        false
    }

    /// Exports samples in chronological order (`oldest .. newest`) into `TraceCapture`.
    pub fn snapshot(&self) -> TraceCapture {
        let count = self.total_written.min(TRACE_CAPACITY);
        let mut out = [TraceSample::default(); TRACE_CAPACITY];
        let start = if self.total_written >= TRACE_CAPACITY {
            self.write_pos
        } else {
            0
        };
        for (i, slot) in out.iter_mut().take(count).enumerate() {
            *slot = self.ring[(start + i) % TRACE_CAPACITY];
        }
        TraceCapture {
            len: count,
            frozen: self.frozen,
            trigger_cycle: self.trigger_cycle,
            trigger_fault_code: self.trigger_fault_code,
            samples: out,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freezes_after_post_trigger_window_on_fault() {
        let mut rec = TraceRecorder::new();
        for cyc in 0..400u64 {
            let fault = if cyc >= 200 { 0x2310 } else { 0 };
            rec.record(TraceSample {
                cycle: cyc,
                fault_code: fault,
                ax0_pos: cyc as i32 * 10,
                ..TraceSample::default()
            });
        }

        assert!(rec.is_frozen());
        let cap = rec.snapshot();
        assert!(cap.frozen);
        assert_eq!(cap.trigger_cycle, Some(200));
        assert_eq!(cap.trigger_fault_code, 0x2310);
        assert_eq!(cap.len, TRACE_CAPACITY);
        // Last captured cycle must be 200 + POST_TRIGGER_SAMPLES - 1 = 263
        assert_eq!(cap.samples[cap.len - 1].cycle, 263);
        // First captured cycle must be 263 - 255 = 8
        assert_eq!(cap.samples[0].cycle, 8);

        rec.rearm();
        assert!(!rec.is_frozen());
    }
}
