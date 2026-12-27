//! Software scan watchdog to catch stalled cycles or runaway logic.

#[derive(Copy, Clone, Debug)]
pub struct SoftwareWatchdog {
    timeout_ns: u64,
    last_kick_ns: u64,
    armed: bool,
    tripped: bool,
}

impl SoftwareWatchdog {
    pub const fn new(timeout_ns: u64) -> Self {
        Self {
            timeout_ns,
            last_kick_ns: 0,
            armed: false,
            tripped: false,
        }
    }

    #[inline]
    pub fn kick(&mut self, now_ns: u64) {
        self.last_kick_ns = now_ns;
        self.armed = true;
    }

    #[inline]
    pub fn check(&mut self, now_ns: u64) -> bool {
        if !self.armed || self.tripped {
            return !self.tripped;
        }
        if now_ns.saturating_sub(self.last_kick_ns) > self.timeout_ns {
            self.tripped = true;
            return false;
        }
        true
    }

    #[inline]
    pub fn is_tripped(&self) -> bool {
        self.tripped
    }

    pub fn reset(&mut self) {
        self.armed = false;
        self.tripped = false;
        self.last_kick_ns = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_trips_after_timeout() {
        let mut wd = SoftwareWatchdog::new(5_000_000);
        wd.kick(1_000_000);
        assert!(wd.check(5_000_000));
        assert!(!wd.check(6_000_001));
        assert!(wd.is_tripped());
        wd.reset();
        assert!(!wd.is_tripped());
    }
}
