//! What other threads can see of a fieldbus. The scan only stores a flag here.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use plc_core::{AxisCommand, ProcessImage};

/// Copies share the same status.
#[derive(Clone, Debug, Default)]
pub struct BusStatus(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    outputs_off: AtomicBool,
    /// The exchange must end and the outputs must go off.
    stop: AtomicBool,
    /// A thread of the bus sees `stop` also when the scan hangs.
    has_worker: AtomicBool,
    given_up: AtomicBool,
    lost_frames: AtomicU64,
    expected_wkc: AtomicU16,
    last_wkc: AtomicU16,
    wkc_mismatches: AtomicU64,
    start_problem: Mutex<Option<String>>,
    warnings: Mutex<Vec<String>>,
}

impl BusStatus {
    /// True when the devices have confirmed that all outputs are off, and nothing was turned on
    /// since. False also when that isn't known.
    pub fn outputs_off(&self) -> bool {
        self.0.outputs_off.load(Ordering::SeqCst)
    }

    pub(crate) fn set_outputs_off(&self, off: bool) {
        self.0.outputs_off.store(off, Ordering::SeqCst);
    }

    /// Exchanges without an answer in time.
    pub fn lost_frames(&self) -> u64 {
        self.0.lost_frames.load(Ordering::Relaxed)
    }

    pub(crate) fn count_lost_frame(&self) {
        self.0.lost_frames.fetch_add(1, Ordering::Relaxed);
    }

    /// Expected EtherCAT working counter for the active line, or 0 when not applicable.
    pub fn expected_wkc(&self) -> u16 {
        self.0.expected_wkc.load(Ordering::Relaxed)
    }

    #[cfg_attr(not(all(feature = "ethercat", target_os = "linux")), allow(dead_code))]
    pub(crate) fn set_expected_wkc(&self, wkc: u16) {
        self.0.expected_wkc.store(wkc, Ordering::Relaxed);
    }

    /// Working counter reported by the last answered EtherCAT exchange.
    pub fn last_wkc(&self) -> u16 {
        self.0.last_wkc.load(Ordering::Relaxed)
    }

    #[cfg_attr(not(all(feature = "ethercat", target_os = "linux")), allow(dead_code))]
    pub(crate) fn record_wkc(&self, wkc: u16) {
        self.0.last_wkc.store(wkc, Ordering::Relaxed);
    }

    /// Answered exchanges whose working counter differed from `expected_wkc`.
    pub fn wkc_mismatches(&self) -> u64 {
        self.0.wkc_mismatches.load(Ordering::Relaxed)
    }

    #[cfg_attr(not(all(feature = "ethercat", target_os = "linux")), allow(dead_code))]
    pub(crate) fn count_wkc_mismatch(&self) {
        self.0.wkc_mismatches.fetch_add(1, Ordering::Relaxed);
    }

    /// Turns the outputs off without the scan, when the bus can do that. `outputs_off` tells when
    /// it is done.
    pub fn turn_off(&self) -> bool {
        self.set_stop(true);
        self.0.has_worker.load(Ordering::Acquire)
    }

    pub(crate) fn set_has_worker(&self) {
        self.0.has_worker.store(true, Ordering::Release);
    }

    pub(crate) fn set_stop(&self, stop: bool) {
        self.0.stop.store(stop, Ordering::SeqCst);
    }

    pub(crate) fn must_stop(&self) -> bool {
        self.0.stop.load(Ordering::SeqCst)
    }

    /// Why the bus did not start. The text is for the user.
    pub fn start_problem(&self) -> Option<String> {
        let problem = self.0.start_problem.lock();
        problem.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Only for the start and never in the scan: it locks.
    pub(crate) fn set_start_problem(&self, problem: Option<String>) {
        let mut current = self.0.start_problem.lock();
        **current.as_mut().unwrap_or_else(|e| e.get_mut()) = problem;
    }

    /// What the start of the bus found and could not change. Each text is given once.
    pub fn take_warnings(&self) -> Vec<String> {
        let mut warnings = self.0.warnings.lock();
        std::mem::take(warnings.as_mut().unwrap_or_else(|e| e.get_mut()))
    }

    /// Only for the start, as `set_start_problem`.
    #[cfg_attr(not(feature = "ethercat"), allow(dead_code))]
    pub(crate) fn warn(&self, text: String) {
        let mut warnings = self.0.warnings.lock();
        warnings.as_mut().unwrap_or_else(|e| e.get_mut()).push(text);
    }

    /// Ends the attempts to turn the outputs off at a device that can't be reached.
    pub fn give_up(&self) {
        self.0.given_up.store(true, Ordering::Release);
    }

    pub(crate) fn has_given_up(&self) -> bool {
        self.0.given_up.load(Ordering::Acquire)
    }
}

/// Whether nothing is on in the outputs of `image`, including the commands to drives.
pub fn outputs_are_off<
    const DI: usize,
    const DO: usize,
    const AI: usize,
    const AO: usize,
    const AXES: usize,
>(
    image: &ProcessImage<DI, DO, AI, AO, AXES>,
) -> bool {
    image.dq.as_bytes().iter().all(|&byte| byte == 0)
        && image.aq.iter().all(|&value| value == 0)
        && image.axes_out.iter().all(|c| *c == AxisCommand::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    type Image = ProcessImage<1, 2, 1, 2, 1>;

    #[test]
    fn any_output_counts() {
        let mut image = Image::new();
        image.di.set(0, 0, true);
        image.ai[0] = 5;
        assert!(outputs_are_off(&image));
        let mut on = image;
        on.dq.set(1, 7, true);
        assert!(!outputs_are_off(&on));
        let mut on = image;
        on.aq[1] = -1;
        assert!(!outputs_are_off(&on));
        let mut on = image;
        on.axes_out[0].control_word = 6;
        assert!(!outputs_are_off(&on));
    }

    #[test]
    fn wkc_counters_are_tracked_atomically() {
        let status = BusStatus::default();
        assert_eq!(status.expected_wkc(), 0);
        assert_eq!(status.last_wkc(), 0);
        assert_eq!(status.wkc_mismatches(), 0);

        status.set_expected_wkc(3);
        status.record_wkc(1);
        status.count_wkc_mismatch();
        status.count_wkc_mismatch();

        assert_eq!(status.expected_wkc(), 3);
        assert_eq!(status.last_wkc(), 1);
        assert_eq!(status.wkc_mismatches(), 2);
    }
}
