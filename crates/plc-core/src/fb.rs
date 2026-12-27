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

/// On-delay timer (`TON`) with nanosecond resolution.
#[derive(Copy, Clone, Debug)]
pub struct Ton {
    pub pt_ns: u64,
    pub et_ns: u64,
    pub q: bool,
}

impl Ton {
    pub const fn new(pt_ns: u64) -> Self {
        Self {
            pt_ns,
            et_ns: 0,
            q: false,
        }
    }

    #[inline]
    pub fn update(&mut self, input: bool, dt_ns: u64) -> bool {
        if input {
            self.et_ns = self.et_ns.saturating_add(dt_ns).min(self.pt_ns);
            self.q = self.et_ns >= self.pt_ns;
        } else {
            self.et_ns = 0;
            self.q = false;
        }
        self.q
    }

    #[inline]
    pub fn reset(&mut self) {
        self.et_ns = 0;
        self.q = false;
    }
}

/// Off-delay timer (`TOF`) with nanosecond resolution.
#[derive(Copy, Clone, Debug)]
pub struct Tof {
    pub pt_ns: u64,
    pub et_ns: u64,
    pub q: bool,
    started: bool,
}

impl Tof {
    pub const fn new(pt_ns: u64) -> Self {
        Self {
            pt_ns,
            et_ns: 0,
            q: false,
            started: false,
        }
    }

    #[inline]
    pub fn update(&mut self, input: bool, dt_ns: u64) -> bool {
        if input {
            self.q = true;
            self.et_ns = 0;
            self.started = true;
        } else if self.started {
            self.et_ns = self.et_ns.saturating_add(dt_ns).min(self.pt_ns);
            if self.et_ns >= self.pt_ns {
                self.q = false;
                self.started = false;
            }
        }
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

    #[inline]
    pub fn update(&mut self, input: bool, dt_ns: u64) -> bool {
        let rising = input && !self.prev_in;
        self.prev_in = input;

        if rising && !self.q {
            self.q = true;
            self.et_ns = 0;
        }

        if self.q {
            self.et_ns = self.et_ns.saturating_add(dt_ns).min(self.pt_ns);
            if self.et_ns >= self.pt_ns {
                self.q = false;
            }
        } else if !input {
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
        for _ in 0..9 {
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
        for _ in 0..4 {
            assert!(tof.update(false, 1_000_000));
        }
        assert!(!tof.update(false, 1_000_000));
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
