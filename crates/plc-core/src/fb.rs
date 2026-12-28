//! IEC 61131-3 standard function blocks with zero heap allocation.

/// Set-dominant bistable latch (`SR`).
#[derive(Copy, Clone, Debug, Default)]
pub struct Sr {
    pub q1: bool,
}

impl Sr {
    pub const fn new() -> Self {
        Self { q1: false }
    }

    #[inline]
    pub fn update(&mut self, set1: bool, reset: bool) -> bool {
        self.q1 = set1 || (!reset && self.q1);
        self.q1
    }
}

/// Reset-dominant bistable latch (`RS`).
#[derive(Copy, Clone, Debug, Default)]
pub struct Rs {
    pub q1: bool,
}

impl Rs {
    pub const fn new() -> Self {
        Self { q1: false }
    }

    #[inline]
    pub fn update(&mut self, set: bool, reset1: bool) -> bool {
        self.q1 = !reset1 && (set || self.q1);
        self.q1
    }
}

// Timers follow IEC 61131-3: the elapsed time is 0 in the scan that sees the edge of the input,
// and every later scan adds the scan time. With a 10 ms scan and the edge in scan 1:
//
// | Preset | TON comes on | TOF goes off | TP goes off |
// |--------|--------------|--------------|-------------|
// | 0 ms   | scan 1       | scan 1       | never on    |
// | 10 ms  | scan 2       | scan 2       | scan 2      |
// | 15 ms  | scan 3       | scan 3       | scan 3      |
// | 20 ms  | scan 3       | scan 3       | scan 3      |

/// On-delay timer (`TON`) with nanosecond resolution.
#[derive(Copy, Clone, Debug)]
pub struct Ton {
    pub pt_ns: u64,
    pub et_ns: u64,
    pub q: bool,
    prev_in: bool,
}

impl Ton {
    pub const fn new(pt_ns: u64) -> Self {
        Self {
            pt_ns,
            et_ns: 0,
            q: false,
            prev_in: false,
        }
    }

    /// A timer as it was stored: `et_ns`, `q`, and the input of the last call.
    pub const fn from_parts(pt_ns: u64, et_ns: u64, q: bool, prev_in: bool) -> Self {
        Self {
            pt_ns,
            et_ns,
            q,
            prev_in,
        }
    }

    #[inline]
    pub fn update(&mut self, input: bool, dt_ns: u64) -> bool {
        self.et_ns = if input && self.prev_in {
            self.et_ns.saturating_add(dt_ns).min(self.pt_ns)
        } else {
            0
        };
        self.prev_in = input;
        self.q = input && self.et_ns >= self.pt_ns;
        self.q
    }

    #[inline]
    pub fn reset(&mut self) {
        self.et_ns = 0;
        self.q = false;
        self.prev_in = false;
    }
}

/// Off-delay timer (`TOF`) with nanosecond resolution.
#[derive(Copy, Clone, Debug)]
pub struct Tof {
    pub pt_ns: u64,
    pub et_ns: u64,
    pub q: bool,
    prev_in: bool,
}

impl Tof {
    pub const fn new(pt_ns: u64) -> Self {
        Self {
            pt_ns,
            et_ns: 0,
            q: false,
            prev_in: false,
        }
    }

    /// A timer as it was stored: `et_ns`, `q`, and the input of the last call.
    pub const fn from_parts(pt_ns: u64, et_ns: u64, q: bool, prev_in: bool) -> Self {
        Self {
            pt_ns,
            et_ns,
            q,
            prev_in,
        }
    }

    #[inline]
    pub fn update(&mut self, input: bool, dt_ns: u64) -> bool {
        if input {
            self.q = true;
            self.et_ns = 0;
        } else if self.q {
            // In the scan of the falling edge the elapsed time is still 0.
            if !self.prev_in {
                self.et_ns = self.et_ns.saturating_add(dt_ns).min(self.pt_ns);
            }
            self.q = self.et_ns < self.pt_ns;
        }
        self.prev_in = input;
        self.q
    }
}

/// Pulse timer (`TP`) with nanosecond resolution.
#[derive(Copy, Clone, Debug)]
pub struct Tp {
    pub pt_ns: u64,
    pub et_ns: u64,
    pub q: bool,
    prev_in: bool,
}

impl Tp {
    pub const fn new(pt_ns: u64) -> Self {
        Self {
            pt_ns,
            et_ns: 0,
            q: false,
            prev_in: false,
        }
    }

    /// A timer as it was stored: `et_ns`, `q`, and the input of the last call.
    pub const fn from_parts(pt_ns: u64, et_ns: u64, q: bool, prev_in: bool) -> Self {
        Self {
            pt_ns,
            et_ns,
            q,
            prev_in,
        }
    }

    #[inline]
    pub fn update(&mut self, input: bool, dt_ns: u64) -> bool {
        let rising = input && !self.prev_in;
        self.prev_in = input;

        // First end a pulse that has run out, so that an edge in the same scan starts a new one.
        if self.q {
            self.et_ns = self.et_ns.saturating_add(dt_ns).min(self.pt_ns);
            self.q = self.et_ns < self.pt_ns;
        }
        if rising && !self.q {
            self.et_ns = 0;
            self.q = self.pt_ns > 0;
        } else if !self.q && !input {
            self.et_ns = 0;
        }

        self.q
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latches() {
        let mut sr = Sr::new();
        assert!(sr.update(true, true));
        let mut rs = Rs::new();
        assert!(!rs.update(true, true));
    }

    #[test]
    fn ton_timer_behavior() {
        let mut ton = Ton::new(10_000_000); // 10 ms
        for _ in 0..10 {
            assert!(!ton.update(true, 1_000_000));
        }
        assert!(ton.update(true, 1_000_000));
        assert!(ton.update(true, 1_000_000));
        assert!(!ton.update(false, 1_000_000));
        assert_eq!(ton.et_ns, 0);
    }

    #[test]
    fn tof_timer_behavior() {
        let mut tof = Tof::new(5_000_000);
        assert!(tof.update(true, 1_000_000));
        for _ in 0..5 {
            assert!(tof.update(false, 1_000_000));
        }
        assert!(!tof.update(false, 1_000_000));
    }

    #[test]
    fn timers_start_at_zero_in_the_scan_of_the_edge() {
        const MS: u64 = 1_000_000;
        // Preset, then the scan in which TON comes on, TOF goes off and TP goes off.
        // The edge of the input is in scan 1. `None`: the TP pulse never starts.
        for (pt, ton, tof, tp) in [
            (0, 1, 1, None),
            (10, 2, 2, Some(2)),
            (15, 3, 3, Some(3)),
            (20, 3, 3, Some(3)),
        ] {
            let mut timer = Ton::new(pt * MS);
            let on = (1..=9).find(|_| timer.update(true, 10 * MS));
            assert_eq!(on, Some(ton), "TON {pt} ms");

            let mut timer = Tof::new(pt * MS);
            assert!(timer.update(true, 10 * MS));
            let off = (1..=9).find(|_| !timer.update(false, 10 * MS));
            assert_eq!(off, Some(tof), "TOF {pt} ms");

            let mut timer = Tp::new(pt * MS);
            let pulse = [1, 2, 3, 4].map(|_| timer.update(true, 10 * MS));
            let expected = [1, 2, 3, 4].map(|n| tp.is_some_and(|off| n < off));
            assert_eq!(pulse, expected, "TP {pt} ms");
        }
    }

    #[test]
    fn elapsed_time_and_retriggering() {
        let mut ton = Ton::new(20);
        ton.update(true, 10);
        assert_eq!(ton.et_ns, 0);
        ton.update(true, 10);
        assert_eq!(ton.et_ns, 10);
        ton.update(false, 10);
        ton.update(true, 10);
        assert_eq!((ton.et_ns, ton.q), (0, false));

        // A new edge in the scan in which the old pulse ends starts a new pulse.
        let mut tp = Tp::new(10);
        let q = [true, false, true, false].map(|input| tp.update(input, 10));
        assert_eq!(q, [true, false, true, false]);
        // An edge while the pulse runs changes nothing.
        let mut tp = Tp::new(30);
        let q = [true, false, true, false, false].map(|input| tp.update(input, 10));
        assert_eq!(q, [true, true, true, false, false]);
    }
}
