//! What other threads can see of a fieldbus. The scan only stores a flag here.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use plc_core::{AxisCommand, ProcessImage};

/// Copies share the same status.
#[derive(Clone, Debug, Default)]
pub struct BusStatus(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    outputs_off: AtomicBool,
    given_up: AtomicBool,
    start_problem: Mutex<Option<String>>,
}

impl BusStatus {
    /// True when the devices have confirmed that all outputs are off, and nothing was turned on
    /// since. False also when that isn't known.
    pub fn outputs_off(&self) -> bool {
        self.0.outputs_off.load(Ordering::Acquire)
    }

    pub(crate) fn set_outputs_off(&self, off: bool) {
        self.0.outputs_off.store(off, Ordering::Release);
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
}
