//! Zero-allocation cycle jitter and execution-time histogram tracker.

/// Number of microsecond histogram buckets for wakeup jitter (|actual - deadline|).
pub const HISTOGRAM_BUCKETS: usize = 32;

/// Upper bounds in microseconds for each bucket.
const BUCKET_BOUNDS_US: [u64; HISTOGRAM_BUCKETS] = [
    1,
    2,
    5,
    10,
    15,
    20,
    30,
    40,
    50,
    75,
    100,
    125,
    150,
    200,
    250,
    300,
    400,
    500,
    750,
    1000,
    1500,
    2000,
    3000,
    4000,
    5000,
    7500,
    10_000,
    15_000,
    25_000,
    50_000,
    100_000,
    u64::MAX,
];

/// Read-only copy-safe snapshot exported to the supervisory thread.
#[derive(Copy, Clone, Debug)]
pub struct JitterSnapshot {
    pub cycles: u64,
    pub overruns: u64,
    pub last_wakeup_jitter_ns: i64,
    pub min_wakeup_jitter_ns: i64,
    pub max_wakeup_jitter_ns: i64,
    pub max_abs_jitter_ns: u64,
    pub avg_abs_jitter_ns: u64,
    pub p50_abs_jitter_us: u64,
    pub p95_abs_jitter_us: u64,
    pub p99_abs_jitter_us: u64,
    pub p999_abs_jitter_us: u64,
    pub last_exec_ns: u64,
    pub min_exec_ns: u64,
    pub max_exec_ns: u64,
    pub avg_exec_ns: u64,
    pub buckets: [u64; HISTOGRAM_BUCKETS],
}

impl Default for JitterSnapshot {
    fn default() -> Self {
        Self {
            cycles: 0,
            overruns: 0,
            last_wakeup_jitter_ns: 0,
            min_wakeup_jitter_ns: 0,
            max_wakeup_jitter_ns: 0,
            max_abs_jitter_ns: 0,
            avg_abs_jitter_ns: 0,
            p50_abs_jitter_us: 0,
            p95_abs_jitter_us: 0,
            p99_abs_jitter_us: 0,
            p999_abs_jitter_us: 0,
            last_exec_ns: 0,
            min_exec_ns: 0,
            max_exec_ns: 0,
            avg_exec_ns: 0,
            buckets: [0; HISTOGRAM_BUCKETS],
        }
    }
}

impl JitterSnapshot {
    /// Returns the `(bucket_upper_us, count)` pairs for non-empty histogram bins.
    pub fn bucket_bounds() -> &'static [u64; HISTOGRAM_BUCKETS] {
        &BUCKET_BOUNDS_US
    }
}

/// Accumulates RT timing metrics with zero heap allocations.
#[derive(Clone, Debug)]
pub struct JitterStats {
    cycles: u64,
    overruns: u64,
    last_wakeup_jitter_ns: i64,
    min_wakeup_jitter_ns: i64,
    max_wakeup_jitter_ns: i64,
    max_abs_jitter_ns: u64,
    sum_abs_jitter_ns: u128,
    last_exec_ns: u64,
    min_exec_ns: u64,
    max_exec_ns: u64,
    sum_exec_ns: u128,
    buckets: [u64; HISTOGRAM_BUCKETS],
}

impl Default for JitterStats {
    fn default() -> Self {
        Self::new()
    }
}

impl JitterStats {
    pub const fn new() -> Self {
        Self {
            cycles: 0,
            overruns: 0,
            last_wakeup_jitter_ns: 0,
            min_wakeup_jitter_ns: i64::MAX,
            max_wakeup_jitter_ns: i64::MIN,
            max_abs_jitter_ns: 0,
            sum_abs_jitter_ns: 0,
            last_exec_ns: 0,
            min_exec_ns: u64::MAX,
            max_exec_ns: 0,
            sum_exec_ns: 0,
            buckets: [0; HISTOGRAM_BUCKETS],
        }
    }

    #[inline]
    pub fn record(&mut self, wakeup_jitter_ns: i64, exec_ns: u64, overrun: bool) {
        self.cycles = self.cycles.saturating_add(1);
        if overrun {
            self.overruns = self.overruns.saturating_add(1);
        }

        self.last_wakeup_jitter_ns = wakeup_jitter_ns;
        if wakeup_jitter_ns < self.min_wakeup_jitter_ns {
            self.min_wakeup_jitter_ns = wakeup_jitter_ns;
        }
        if wakeup_jitter_ns > self.max_wakeup_jitter_ns {
            self.max_wakeup_jitter_ns = wakeup_jitter_ns;
        }

        let abs_jitter = wakeup_jitter_ns.unsigned_abs();
        if abs_jitter > self.max_abs_jitter_ns {
            self.max_abs_jitter_ns = abs_jitter;
        }
        self.sum_abs_jitter_ns += abs_jitter as u128;

        let jitter_us = abs_jitter / 1_000;
        let idx = bucket_index(jitter_us);
        self.buckets[idx] = self.buckets[idx].saturating_add(1);

        self.last_exec_ns = exec_ns;
        if exec_ns < self.min_exec_ns {
            self.min_exec_ns = exec_ns;
        }
        if exec_ns > self.max_exec_ns {
            self.max_exec_ns = exec_ns;
        }
        self.sum_exec_ns += exec_ns as u128;
    }

    #[inline]
    pub fn snapshot(&self) -> JitterSnapshot {
        if self.cycles == 0 {
            return JitterSnapshot::default();
        }
        JitterSnapshot {
            cycles: self.cycles,
            overruns: self.overruns,
            last_wakeup_jitter_ns: self.last_wakeup_jitter_ns,
            min_wakeup_jitter_ns: self.min_wakeup_jitter_ns,
            max_wakeup_jitter_ns: self.max_wakeup_jitter_ns,
            max_abs_jitter_ns: self.max_abs_jitter_ns,
            avg_abs_jitter_ns: (self.sum_abs_jitter_ns / self.cycles as u128) as u64,
            p50_abs_jitter_us: self.percentile_us(0.50),
            p95_abs_jitter_us: self.percentile_us(0.95),
            p99_abs_jitter_us: self.percentile_us(0.99),
            p999_abs_jitter_us: self.percentile_us(0.999),
            last_exec_ns: self.last_exec_ns,
            min_exec_ns: self.min_exec_ns,
            max_exec_ns: self.max_exec_ns,
            avg_exec_ns: (self.sum_exec_ns / self.cycles as u128) as u64,
            buckets: self.buckets,
        }
    }

    fn percentile_us(&self, q: f64) -> u64 {
        let target = ((self.cycles as f64) * q).ceil() as u64;
        let mut cumulative = 0u64;
        for (i, &count) in self.buckets.iter().enumerate() {
            cumulative += count;
            if cumulative >= target {
                return BUCKET_BOUNDS_US[i];
            }
        }
        BUCKET_BOUNDS_US[HISTOGRAM_BUCKETS - 1]
    }
}

#[inline]
fn bucket_index(jitter_us: u64) -> usize {
    for (i, &bound) in BUCKET_BOUNDS_US.iter().enumerate() {
        if jitter_us <= bound {
            return i;
        }
    }
    HISTOGRAM_BUCKETS - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_percentiles_and_overruns() {
        let mut stats = JitterStats::new();
        for i in 0..100 {
            let jitter_ns = if i == 99 { 250_000 } else { 12_000 };
            stats.record(jitter_ns, 50_000, i == 99);
        }
        let snap = stats.snapshot();
        assert_eq!(snap.cycles, 100);
        assert_eq!(snap.overruns, 1);
        assert_eq!(snap.p50_abs_jitter_us, 15);
        assert_eq!(snap.p99_abs_jitter_us, 15);
        assert_eq!(snap.p999_abs_jitter_us, 250);
        assert_eq!(snap.max_abs_jitter_ns, 250_000);
    }
}
