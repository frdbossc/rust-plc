//! Records the process image of the last scans. When a fault appears, it records a few scans
//! more and then holds still, so that the moments before and after the fault can be read.
//!
//! Allocates nothing.

use plc_core::ProcessImage;

/// Scans in one recording.
pub const TRACE_CAPACITY: usize = 256;
/// Scans recorded from the fault on, before the recording holds still.
pub const POST_TRIGGER_SAMPLES: usize = 64;

/// One scan: the process image with forces applied, and the timing.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct TraceSample<const DI: usize, const DO: usize, const AI: usize, const AO: usize> {
    pub cycle: u64,
    pub di: [u8; DI],
    pub dq: [u8; DO],
    pub ai: [i32; AI],
    pub aq: [i32; AO],
    pub fault_code: u16,
    pub wakeup_jitter_us: i32,
    pub exec_us: u32,
    pub tasks_run: u16,
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize>
    TraceSample<DI, DO, AI, AO>
{
    pub const fn new() -> Self {
        Self {
            cycle: 0,
            di: [0; DI],
            dq: [0; DO],
            ai: [0; AI],
            aq: [0; AO],
            fault_code: 0,
            wakeup_jitter_us: 0,
            exec_us: 0,
            tasks_run: 0,
        }
    }

    pub fn of_scan<const AXES: usize>(
        cycle: u64,
        image: &ProcessImage<DI, DO, AI, AO, AXES>,
        fault_code: u16,
        wakeup_jitter_ns: i64,
        exec_ns: u64,
        tasks_run: u16,
    ) -> Self {
        let jitter_us = wakeup_jitter_ns / 1_000;
        Self {
            cycle,
            di: *image.di.as_bytes(),
            dq: *image.dq.as_bytes(),
            ai: image.ai,
            aq: image.aq,
            fault_code,
            wakeup_jitter_us: jitter_us.clamp(i32::MIN.into(), i32::MAX.into()) as i32,
            exec_us: u32::try_from(exec_ns / 1_000).unwrap_or(u32::MAX),
            tasks_run,
        }
    }
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize> Default
    for TraceSample<DI, DO, AI, AO>
{
    fn default() -> Self {
        Self::new()
    }
}

/// A copy of the recording, oldest sample first. Only the first `len` samples count.
#[derive(Copy, Clone, Debug)]
pub struct TraceCapture<const DI: usize, const DO: usize, const AI: usize, const AO: usize> {
    pub len: usize,
    pub frozen: bool,
    pub trigger_cycle: Option<u64>,
    pub samples: [TraceSample<DI, DO, AI, AO>; TRACE_CAPACITY],
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize> Default
    for TraceCapture<DI, DO, AI, AO>
{
    fn default() -> Self {
        Self {
            len: 0,
            frozen: false,
            trigger_cycle: None,
            samples: [TraceSample::new(); TRACE_CAPACITY],
        }
    }
}

pub struct TraceRecorder<const DI: usize, const DO: usize, const AI: usize, const AO: usize> {
    ring: [TraceSample<DI, DO, AI, AO>; TRACE_CAPACITY],
    write_pos: usize,
    len: usize,
    prev_fault: u16,
    /// Samples still to record after the trigger.
    remaining: Option<usize>,
    frozen: bool,
    trigger_cycle: Option<u64>,
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize> Default
    for TraceRecorder<DI, DO, AI, AO>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize>
    TraceRecorder<DI, DO, AI, AO>
{
    pub const fn new() -> Self {
        Self {
            ring: [TraceSample::new(); TRACE_CAPACITY],
            write_pos: 0,
            len: 0,
            prev_fault: 0,
            remaining: None,
            frozen: false,
            trigger_cycle: None,
        }
    }

    pub fn is_frozen(&self) -> bool {
        self.frozen
    }

    /// Starts an empty recording. A fault that is still there doesn't trigger it again.
    pub fn rearm(&mut self) {
        self.write_pos = 0;
        self.len = 0;
        self.remaining = None;
        self.frozen = false;
        self.trigger_cycle = None;
    }

    /// Holds the recording as it is, because no more scans will follow.
    pub fn freeze(&mut self) {
        self.frozen = true;
    }

    /// Adds one scan. Returns true when the recording froze with this sample.
    pub fn record(&mut self, sample: TraceSample<DI, DO, AI, AO>) -> bool {
        let triggered = sample.fault_code != 0 && self.prev_fault == 0;
        self.prev_fault = sample.fault_code;
        if self.frozen {
            return false;
        }

        self.ring[self.write_pos] = sample;
        self.write_pos = (self.write_pos + 1) % TRACE_CAPACITY;
        self.len = (self.len + 1).min(TRACE_CAPACITY);

        if triggered && self.remaining.is_none() {
            self.trigger_cycle = Some(sample.cycle);
            self.remaining = Some(POST_TRIGGER_SAMPLES);
        }
        if let Some(remaining) = self.remaining.as_mut() {
            *remaining -= 1;
            self.frozen = *remaining == 0;
        }
        self.frozen
    }

    pub fn snapshot(&self) -> TraceCapture<DI, DO, AI, AO> {
        let mut capture = TraceCapture {
            len: self.len,
            frozen: self.frozen,
            trigger_cycle: self.trigger_cycle,
            ..TraceCapture::default()
        };
        let oldest = (self.write_pos + TRACE_CAPACITY - self.len) % TRACE_CAPACITY;
        for (i, slot) in capture.samples.iter_mut().take(self.len).enumerate() {
            *slot = self.ring[(oldest + i) % TRACE_CAPACITY];
        }
        capture
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Recorder = TraceRecorder<1, 1, 1, 1>;

    fn sample(cycle: u64, fault_code: u16) -> TraceSample<1, 1, 1, 1> {
        TraceSample {
            cycle,
            fault_code,
            ..TraceSample::new()
        }
    }

    #[test]
    fn freezes_some_scans_after_a_fault_appears() {
        let mut rec = Recorder::new();
        let mut froze_at = None;
        for cycle in 0..400 {
            if rec.record(sample(cycle, u16::from(cycle >= 200))) {
                froze_at = Some(cycle);
            }
        }
        assert_eq!(froze_at, Some(263));
        let capture = rec.snapshot();
        assert!(capture.frozen);
        assert_eq!(capture.trigger_cycle, Some(200));
        assert_eq!(capture.len, TRACE_CAPACITY);
        assert_eq!(capture.samples[0].cycle, 8);
        assert_eq!(capture.samples[TRACE_CAPACITY - 1].cycle, 263);
    }

    #[test]
    fn rearm_starts_empty_and_waits_for_a_new_fault() {
        let mut rec = Recorder::new();
        for cycle in 0..100 {
            rec.record(sample(cycle, 1));
        }
        assert!(rec.is_frozen());

        rec.rearm();
        assert_eq!(rec.snapshot().len, 0);
        for cycle in 100..300 {
            assert!(!rec.record(sample(cycle, 1)), "the old fault triggered");
        }
        rec.record(sample(300, 0));
        rec.record(sample(301, 2));
        let capture = rec.snapshot();
        assert_eq!(capture.trigger_cycle, Some(301));
        assert_eq!(capture.len, 202);
        assert_eq!(capture.samples[0].cycle, 100);
        assert_eq!(capture.samples[201].cycle, 301);
    }

    #[test]
    fn a_sample_holds_the_raw_image() {
        let mut image = ProcessImage::<2, 1, 1, 2, 0>::new();
        image.di.set(1, 7, true);
        image.dq.set(0, 0, true);
        image.ai[0] = -5;
        image.aq[1] = 6;
        let s = TraceSample::of_scan(9, &image, 3, -2_500, 7_999, 0b101);
        assert_eq!((s.cycle, s.di, s.dq), (9, [0, 128], [1]));
        assert_eq!((s.ai, s.aq), ([-5], [0, 6]));
        assert_eq!(
            (s.fault_code, s.wakeup_jitter_us, s.exec_us, s.tasks_run),
            (3, -2, 7, 0b101)
        );
    }
}
