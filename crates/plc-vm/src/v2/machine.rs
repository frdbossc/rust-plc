//! The memory of a running program.
//!
//! Running it follows in step B1, with this signature:
//!
//! ```text
//! pub fn scan(&mut self, dt_ns: u64, io: &mut IoBytes) -> Result<(), VmFault>
//! ```
//!
//! It adds `dt_ns` to the program time, except in the first scan, takes over the inputs and
//! outputs, runs the PROGRAM and gives the outputs back, also after a fault. It never allocates
//! or panics.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec;
use core::hint::black_box;

use super::memory::DATA_START;
use super::{CopyPlan, Program};

pub struct Machine {
    program: Arc<Program>,
    memory: Box<[u8]>,
    /// The program time (R-9.1.1).
    now_ns: i64,
    /// Whether there was a scan. The first one adds nothing to the program time.
    started: bool,
}

impl Machine {
    /// Allocates everything that the program needs, with all start values. Call it outside the
    /// scan. The verifier must have accepted `program`.
    pub fn new(program: Arc<Program>) -> Self {
        // The system hands out zeroed memory only when it is used for the first time. Writing
        // every byte here means that the scan never waits for that. `black_box` keeps the
        // compiler from asking for zeroed memory after all.
        let mut memory = vec![1; program.memory_len as usize].into_boxed_slice();
        black_box(&mut memory).fill(0);
        let start = memory.iter_mut().skip(DATA_START as usize);
        for (byte, value) in start.zip(&program.image) {
            *byte = *value;
        }
        Self {
            program,
            memory,
            now_ns: 0,
            started: false,
        }
    }

    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }

    /// The inputs, the outputs and all variables that keep their value: from address 0 to
    /// `data_end`.
    pub fn data(&self) -> &[u8] {
        let end = self.memory.len().min(self.program.data_end as usize);
        &self.memory[..end]
    }

    /// Changes a variable between two scans. False, and no change, when the bytes aren't all in
    /// the variables. Inputs, outputs, constants and temporary variables can't be changed.
    pub fn write(&mut self, at: u32, bytes: &[u8]) -> bool {
        let end = self.memory.len().min(self.program.data_end as usize);
        let place = self.memory[..end]
            .get_mut(at as usize..)
            .and_then(|rest| rest.get_mut(..bytes.len()));
        match place {
            Some(place) if at >= DATA_START => {
                place.copy_from_slice(bytes);
                true
            }
            _ => false,
        }
    }

    /// The program time, to save with the retained variables.
    pub fn now_ns(&self) -> i64 {
        self.now_ns
    }

    /// Goes on with a saved program time (R-3.5.4). For a machine that has not run yet.
    pub fn set_now_ns(&mut self, now_ns: i64) {
        self.now_ns = now_ns;
    }

    /// Continues where `old` stopped: takes the values in `plan` and the program time. Runs in
    /// the scan and doesn't allocate. A range outside one of the memories is left out; a plan
    /// that was made for these two programs has none.
    pub fn take_over(&mut self, old: &Machine, plan: &CopyPlan) {
        for range in &plan.ranges {
            let len = range.len as usize;
            let from = old.memory.get(range.from as usize..);
            let to = self.memory.get_mut(range.to as usize..);
            if let (Some(from), Some(to)) = (
                from.and_then(|rest| rest.get(..len)),
                to.and_then(|rest| rest.get_mut(..len)),
            ) {
                to.copy_from_slice(from);
            }
        }
        self.now_ns = old.now_ns;
        self.started = old.started;
    }
}
