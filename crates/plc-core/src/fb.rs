//! IEC 61131-3 standard function blocks with zero heap allocation.

/// Rising-edge detector (`R_TRIG`).
#[derive(Copy, Clone, Debug, Default)]
pub struct RTrig {
    prev: bool,
    pub q: bool,
}

impl RTrig {
    pub const fn new() -> Self {
        Self {
            prev: false,
            q: false,
        }
    }

    #[inline]
    pub fn update(&mut self, clk: bool) -> bool {
        self.q = clk && !self.prev;
        self.prev = clk;
        self.q
    }
}

/// Falling-edge detector (`F_TRIG`).
#[derive(Copy, Clone, Debug, Default)]
pub struct FTrig {
    prev: bool,
    pub q: bool,
}

impl FTrig {
    pub const fn new() -> Self {
        Self {
            prev: false,
            q: false,
        }
    }

    #[inline]
    pub fn update(&mut self, clk: bool) -> bool {
        self.q = !clk && self.prev;
        self.prev = clk;
        self.q
    }
}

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

/// Two-point hysteresis comparator (for deadband control/alarms).
#[derive(Copy, Clone, Debug)]
pub struct Hysteresis {
    pub low: f64,
    pub high: f64,
    pub state: bool,
}

impl Hysteresis {
    pub const fn new(low: f64, high: f64) -> Self {
        Self {
            low,
            high,
            state: false,
        }
    }

    #[inline]
    pub fn update(&mut self, value: f64) -> bool {
        if value >= self.high {
            self.state = true;
        } else if value <= self.low {
            self.state = false;
        }
        self.state
    }
}

/// Parameters for the deterministic PID controller.
#[derive(Copy, Clone, Debug)]
pub struct PidConfig {
    pub kp: f64,
    pub ki: f64,
    pub kd: f64,
    pub out_min: f64,
    pub out_max: f64,
}

/// Discrete PID controller with anti-windup clamping and derivative-on-measurement.
#[derive(Copy, Clone, Debug)]
pub struct Pid {
    pub cfg: PidConfig,
    integral: f64,
    prev_pv: f64,
    initialized: bool,
    pub last_output: f64,
}

impl Pid {
    pub const fn new(cfg: PidConfig) -> Self {
        Self {
            cfg,
            integral: 0.0,
            prev_pv: 0.0,
            initialized: false,
            last_output: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.integral = 0.0;
        self.prev_pv = 0.0;
        self.initialized = false;
        self.last_output = 0.0;
    }

    /// Computes control output for `(setpoint, pv, dt_secs)`.
    ///
    /// When an input or a result is NaN or infinite, the output and the stored state stay as they
    /// were, so the controller goes on normally with the next good value.
    #[inline]
    pub fn update(&mut self, setpoint: f64, pv: f64, dt_secs: f64) -> f64 {
        if dt_secs <= 0.0 {
            return self.last_output;
        }

        let err = setpoint - pv;
        let p = self.cfg.kp * err;

        let d = if self.initialized {
            -self.cfg.kd * (pv - self.prev_pv) / dt_secs
        } else {
            0.0
        };

        // Candidate integral step with conditional integration (anti-windup).
        let next_integral = self.integral + self.cfg.ki * err * dt_secs;
        let raw_out = p + next_integral + d;
        if !(err.is_finite() && next_integral.is_finite() && raw_out.is_finite()) {
            return self.last_output;
        }
        self.initialized = true;
        self.prev_pv = pv;
        let clamped = raw_out.clamp(self.cfg.out_min, self.cfg.out_max);

        let saturated_high = raw_out > self.cfg.out_max && err > 0.0;
        let saturated_low = raw_out < self.cfg.out_min && err < 0.0;
        if !saturated_high && !saturated_low {
            self.integral = next_integral;
        }

        self.last_output = clamped;
        clamped
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_triggers_and_latches() {
        let mut r = RTrig::new();
        let mut f = FTrig::new();
        assert!(!r.update(false));
        assert!(r.update(true));
        assert!(!r.update(true));
        assert!(!f.update(false));
        assert!(!f.update(true));
        assert!(f.update(false));
        assert!(!f.update(false));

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

    #[test]
    fn pid_converges_and_clamps() {
        let mut pid = Pid::new(PidConfig {
            kp: 2.0,
            ki: 1.0,
            kd: 0.1,
            out_min: 0.0,
            out_max: 100.0,
        });
        let out = pid.update(80.0, 20.0, 0.01);
        assert!((0.0..=100.0).contains(&out));
        assert_eq!(out, 100.0); // 2 * 60 = 120 -> clamped to 100
    }

    #[test]
    fn pid_ignores_values_that_are_not_finite() {
        let cfg = PidConfig {
            kp: 1.0,
            ki: 1.0,
            kd: 0.1,
            out_min: 0.0,
            out_max: 100.0,
        };
        let mut pid = Pid::new(cfg);
        let mut reference = Pid::new(cfg);
        let mut last = 0.0;
        for _ in 0..10 {
            last = pid.update(20.0, 10.0, 0.01);
            reference.update(20.0, 10.0, 0.01);
        }
        for (setpoint, pv, dt) in [
            (20.0, f64::NAN, 0.01),
            (20.0, f64::INFINITY, 0.01),
            (f64::NEG_INFINITY, 10.0, 0.01),
            (f64::NAN, 10.0, 0.01),
            (20.0, 10.0, f64::NAN),
            (f64::MAX, -f64::MAX, 0.01), // the difference overflows
        ] {
            assert_eq!(pid.update(setpoint, pv, dt), last, "{setpoint} {pv} {dt}");
        }
        assert_eq!(
            pid.update(20.0, 11.0, 0.01),
            reference.update(20.0, 11.0, 0.01)
        );

        // A bad first value must not count as the start.
        let mut pid = Pid::new(cfg);
        assert_eq!(pid.update(20.0, f64::NAN, 0.01), 0.0);
        let mut reference = Pid::new(cfg);
        assert_eq!(
            pid.update(20.0, 10.0, 0.01),
            reference.update(20.0, 10.0, 0.01)
        );
    }
}
