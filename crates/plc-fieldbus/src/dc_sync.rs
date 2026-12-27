//! Distributed Clocks (DC SYNC0) Proportional-Integral phase-lock controller.
//!
//! Keeps the Linux `CLOCK_MONOTONIC` scan wakeup deadline phase-aligned with
//! the EtherCAT reference SubDevice hardware clock so PDO frames consistently
//! arrive at the target shift point (typically `period_ns / 2` away from SYNC0).

use plc_core::ClockSyncOffset;

#[derive(Copy, Clone, Debug)]
pub struct DcClockPi {
    period_ns: i64,
    target_offset_ns: i64,
    kp: f64,
    ki: f64,
    integral_ns: f64,
    max_adjust_ns: i64,
    last_phase_error_ns: i64,
}

impl DcClockPi {
    pub fn new(period_ns: u64, target_offset_ns: u64) -> Self {
        let p = period_ns.max(10_000) as i64;
        // Max single-cycle adjustment capped at 5% of cycle period for smooth lock.
        let max_adj = (p / 20).max(500);
        Self {
            period_ns: p,
            target_offset_ns: (target_offset_ns as i64).rem_euclid(p),
            kp: 0.15,
            ki: 0.005,
            integral_ns: 0.0,
            max_adjust_ns: max_adj,
            last_phase_error_ns: 0,
        }
    }

    pub fn last_phase_error_ns(&self) -> i64 {
        self.last_phase_error_ns
    }

    pub fn reset(&mut self) {
        self.integral_ns = 0.0;
        self.last_phase_error_ns = 0;
    }

    /// Computes next deadline adjustment from measured `cycle_start_offset_ns`
    /// (`0..period_ns`, distance from SYNC0 pulse to frame arrival at reference clock).
    #[inline]
    pub fn update(&mut self, cycle_start_offset_ns: u64) -> ClockSyncOffset {
        let half = self.period_ns / 2;
        let measured = (cycle_start_offset_ns as i64).rem_euclid(self.period_ns);
        // Wrapped signed phase error in [-period/2, +period/2)
        // If frame arrived earlier than target_offset, error > 0 -> delay next wakeup (+adjust_ns).
        let raw_err = self.target_offset_ns - measured;
        let err = (raw_err + half).rem_euclid(self.period_ns) - half;
        self.last_phase_error_ns = err;

        let candidate_i = (self.integral_ns + self.ki * (err as f64))
            .clamp(-(self.max_adjust_ns as f64), self.max_adjust_ns as f64);
        self.integral_ns = candidate_i;

        let out = (self.kp * (err as f64) + self.integral_ns).round() as i64;
        ClockSyncOffset {
            adjust_ns: out.clamp(-self.max_adjust_ns, self.max_adjust_ns),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pi_controller_locks_phase_under_crystal_drift() {
        let period_ns = 1_000_000u64; // 1 ms
        let target_shift = 500_000u64; // 500 us
        let mut pi = DcClockPi::new(period_ns, target_shift);

        // Start 180 us off phase with a +40 ns/cycle (40 ppm) local oscillator drift.
        let mut arrival_ns: i64 = 320_000;
        let drift_per_cycle_ns: i64 = 40;

        for _ in 0..800 {
            let adj = pi.update(arrival_ns.rem_euclid(period_ns as i64) as u64);
            arrival_ns =
                (arrival_ns + drift_per_cycle_ns + adj.adjust_ns).rem_euclid(period_ns as i64);
        }

        // Phase error should converge to < 150 nanoseconds (< 0.15 us)!
        assert!(
            pi.last_phase_error_ns().abs() < 150,
            "residual phase error too high: {} ns",
            pi.last_phase_error_ns()
        );
    }
}
