//! The memory of a running program, and one scan.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec;
use core::hint::black_box;

use super::memory::{DATA_START, MAX_CALLS, OUTPUTS_START, STACK_PLACES};
use super::run::{run, run_with_hook, Caller, Parts, PcRecorder};
use super::{CopyPlan, IoBytes, Program, VmFault};

pub struct Machine {
    program: Arc<Program>,
    memory: Box<[u8]>,
    /// The address of each reference. `REF_SET` writes them; 0 is fine before that.
    refs: Box<[u32]>,
    stack: Box<[u64; STACK_PLACES]>,
    callers: [Caller; MAX_CALLS],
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
            refs: vec![0; program.refs.len()].into_boxed_slice(),
            stack: Box::new([0; STACK_PLACES]),
            callers: [Caller::default(); MAX_CALLS],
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

    /// Sets the program time of a machine that has not run yet.
    pub fn set_now_ns(&mut self, now_ns: i64) {
        self.now_ns = now_ns;
    }

    /// Takes over values from a file: `data` is the memory of the program that wrote them, from
    /// address 0, and `now_ns` its program time. For a machine that has not run yet.
    pub fn restore(&mut self, data: &[u8], now_ns: i64, plan: &CopyPlan) {
        for range in &plan.ranges {
            let from = data.get(range.from as usize..);
            if let Some(bytes) = from.and_then(|rest| rest.get(..range.len as usize)) {
                self.write(range.to, bytes);
            }
        }
        self.now_ns = now_ns;
    }

    /// Runs the PROGRAM once. Adds `dt_ns` to the program time first, except in the first scan.
    /// The outputs in `io` are those of the last scan; the program starts with the ones that it
    /// can write itself. They are given back also after a fault.
    ///
    /// It doesn't allocate, lock or panic.
    pub fn scan(&mut self, dt_ns: u64, io: &mut IoBytes) -> Result<(), VmFault> {
        self.prepare_scan(dt_ns, io);
        let parts = Parts {
            memory: &mut self.memory,
            refs: &mut self.refs,
            stack: &mut self.stack,
            callers: &mut self.callers,
        };
        let result = run(&self.program, parts, self.now_ns);
        self.finish_scan(io);
        result
    }

    /// Runs the PROGRAM once, marking every executed instruction address in `executed_pcs`.
    ///
    /// Addresses beyond `executed_pcs.len()` are ignored. Like [`Self::scan`], it doesn't
    /// allocate, lock or panic.
    pub fn scan_with_coverage(
        &mut self,
        dt_ns: u64,
        io: &mut IoBytes,
        executed_pcs: &mut [bool],
    ) -> Result<(), VmFault> {
        self.prepare_scan(dt_ns, io);
        let parts = Parts {
            memory: &mut self.memory,
            refs: &mut self.refs,
            stack: &mut self.stack,
            callers: &mut self.callers,
        };
        let result = run_with_hook(
            &self.program,
            parts,
            self.now_ns,
            &mut PcRecorder(executed_pcs),
        );
        self.finish_scan(io);
        result
    }

    #[inline(always)]
    fn prepare_scan(&mut self, dt_ns: u64, io: &IoBytes) {
        if self.started {
            self.now_ns = self.now_ns.saturating_add_unsigned(dt_ns);
        }
        self.started = true;

        let (inputs, rest) = self.memory.split_at_mut(OUTPUTS_START as usize);
        inputs.copy_from_slice(&io.inputs);
        let written = io.outputs.iter().zip(&self.program.written);
        for (byte, (output, written)) in rest.iter_mut().zip(written) {
            *byte = output & written;
        }
    }

    #[inline(always)]
    fn finish_scan(&self, io: &mut IoBytes) {
        let outputs = self.memory.iter().skip(OUTPUTS_START as usize);
        for (output, byte) in io.outputs.iter_mut().zip(outputs) {
            *output = *byte;
        }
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
