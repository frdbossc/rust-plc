//! A sign of life of the scan thread, for a thread that watches it. Lock-free on both sides.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Written by the scan thread only.
#[derive(Debug)]
pub struct Pulse {
    beats: AtomicU64,
    /// How long it may take to the next beat.
    allowed_ns: AtomicU64,
}

impl Pulse {
    pub fn new(allowed: Duration) -> Self {
        Self {
            beats: AtomicU64::new(0),
            allowed_ns: AtomicU64::new(as_ns(allowed)),
        }
    }

    pub fn beat(&self) {
        self.beats.fetch_add(1, Ordering::Release);
    }

    /// A beat, and from here on the next one may take this long.
    pub fn allow(&self, allowed: Duration) {
        self.allowed_ns.store(as_ns(allowed), Ordering::Release);
        self.beat();
    }

    /// No beats follow, and that is right.
    pub fn end(&self) {
        self.allow(Duration::MAX);
    }
}

fn as_ns(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

/// The side of the thread that watches.
#[derive(Debug)]
pub struct PulseWatch {
    beats: u64,
    since: Instant,
}

impl PulseWatch {
    pub fn new(pulse: &Pulse) -> Self {
        Self {
            beats: pulse.beats.load(Ordering::Acquire),
            since: Instant::now(),
        }
    }

    /// How long there was no beat, when that is longer than allowed.
    pub fn overdue(&mut self, pulse: &Pulse) -> Option<Duration> {
        let beats = pulse.beats.load(Ordering::Acquire);
        if beats != self.beats {
            self.beats = beats;
            self.since = Instant::now();
            return None;
        }
        let silent = self.since.elapsed();
        (as_ns(silent) > pulse.allowed_ns.load(Ordering::Acquire)).then_some(silent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_beat_is_noticed_after_the_allowed_time() {
        let pulse = Pulse::new(Duration::from_millis(20));
        let mut watch = PulseWatch::new(&pulse);
        std::thread::sleep(Duration::from_millis(30));
        pulse.beat();
        assert_eq!(watch.overdue(&pulse), None);
        std::thread::sleep(Duration::from_millis(30));
        assert!(watch.overdue(&pulse).unwrap() >= Duration::from_millis(20));

        pulse.allow(Duration::from_secs(3600));
        assert_eq!(watch.overdue(&pulse), None);
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(watch.overdue(&pulse), None);
        pulse.allow(Duration::from_millis(1));
        assert_eq!(watch.overdue(&pulse), None);
        std::thread::sleep(Duration::from_millis(30));
        assert!(watch.overdue(&pulse).is_some());
        pulse.end();
        assert_eq!(watch.overdue(&pulse), None);
        assert_eq!(watch.overdue(&pulse), None);
    }
}
