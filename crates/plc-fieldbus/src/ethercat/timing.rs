//! The times of the EtherCAT line that follow from the scan time.

use std::time::Duration;

/// Makes one count of the watchdog of a device 100 us: 2498 + 2 periods of 25 MHz.
#[cfg_attr(not(feature = "ethercat"), allow(dead_code))]
pub const SM_WATCHDOG_DIVIDER: u16 = 2498;
const SM_WATCHDOG_COUNT: Duration = Duration::from_micros(100);

/// A frame through a short line needs less than this, also with a fast scan.
const SHORTEST_FRAME_TIMEOUT: Duration = Duration::from_micros(200);
/// Without real-time priority the PC may hold up the frame for a while.
const NO_RT_FRAME_TIMEOUT: Duration = Duration::from_millis(5);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timing {
    /// A frame that isn't back in the scan after this time is lost. Half of the scan time, so the
    /// program still fits in the other half.
    pub frame_timeout: Duration,
    /// Without a frame for this time a device turns its outputs off. In counts of 100 us.
    pub sm_watchdog: u16,
}

impl Timing {
    /// `scan_timeout` is the watchdog of the scan. The error is for the user.
    pub fn new(period: Duration, scan_timeout: Duration, real_time: bool) -> Result<Self, String> {
        let shortest = if real_time {
            SHORTEST_FRAME_TIMEOUT
        } else {
            NO_RT_FRAME_TIMEOUT
        };
        Ok(Self {
            frame_timeout: (period / 2).max(shortest),
            sm_watchdog: sm_watchdog(period, scan_timeout)?,
        })
    }
}

fn sm_watchdog(period: Duration, timeout: Duration) -> Result<u16, String> {
    let longest = SM_WATCHDOG_COUNT * u16::MAX.into();
    let timeout = timeout.min(longest);
    // One lost frame must not turn outputs off.
    if timeout < 3 * period {
        return Err(format!(
            "the terminals would turn their outputs off after {timeout:?} without a frame. With \
             a scan every {period:?} that is too short"
        ));
    }
    let counts = timeout.as_nanos() / SM_WATCHDOG_COUNT.as_nanos();
    u16::try_from(counts).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_lost_frame_costs_half_a_scan_at_most() {
        let timeout = |period, real_time| {
            let timing = Timing::new(period, 20 * period, real_time).unwrap();
            timing.frame_timeout
        };
        assert_eq!(timeout(MS, true), Duration::from_micros(500));
        assert_eq!(timeout(10 * MS, true), 5 * MS);
        assert_eq!(timeout(MS / 4, true), Duration::from_micros(200));
        assert_eq!(timeout(MS, false), 5 * MS);
        assert_eq!(timeout(100 * MS, false), 50 * MS);
    }

    #[test]
    fn the_watchdog_of_the_devices_is_the_one_of_the_scan() {
        assert_eq!(sm_watchdog(MS, 20 * MS), Ok(200));
        assert_eq!(sm_watchdog(MS, 500 * MS), Ok(5000));
        // The registers hold 6.5 s at most.
        assert_eq!(sm_watchdog(1000 * MS, 20_000 * MS), Ok(u16::MAX));
        assert_eq!(sm_watchdog(MS, 3 * MS), Ok(30));
        for (period, timeout) in [(MS, 2 * MS), (MS, Duration::ZERO), (3000 * MS, 60_000 * MS)] {
            let error = sm_watchdog(period, timeout).unwrap_err();
            assert!(error.contains("too short"), "{error}");
        }
    }
}
