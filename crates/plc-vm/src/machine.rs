//! The memory of a running program, and one scan.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;
use core::hint::black_box;

use super::fault::VmError;
use super::memory::{
    DATA_START, INPUT_BYTES, IO_BYTES, MAX_DYNAMIC_CALLS, OUTPUTS_START, OUTPUT_BYTES, STACK_PLACES,
};
use super::run::{
    run, Call, Caller, Entry, Hook, MarkCounter, NoHook, Parts, PauseAtMark, PcRecorder, Registers,
    StepOutcome,
};
use super::verify::function_needs;
use super::{CopyPlan, IoBytes, Program, VmFault};

/// Counters and current status of one task, for the runtime, status API and metrics.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TaskState {
    pub starts: u64,
    pub ends: u64,
    pub left_out: u64,
    pub open_scans: u32,
    pub longest_scans: u32,
    pub longest_steps: u64,
}

struct Task {
    stack: Box<[u64; STACK_PLACES]>,
    callers: [Caller; MAX_DYNAMIC_CALLS],
    refs: Box<[u64]>,
    /// Exclusive end of this task's frame slice in `memory`.
    frame_end: u32,
    call: Call,
    at: Registers,
    open: bool,
    started_in: u64,
    /// Index into `TaskInfo::programs`.
    program: usize,
    /// Frozen program time for this run (R-16.5.1).
    now_ns: i64,
    /// Steps executed so far in the current open run.
    run_steps: u64,
    /// Saved inputs and outputs while this task is paused.
    image: [u8; IO_BYTES],
}

pub struct Machine {
    program: Arc<Program>,
    /// What a call needs of each function, close together.
    entries: Box<[Entry]>,
    memory: Box<[u8]>,
    /// Per-task runtime state, in `Program::tasks` (`machine.toml`) order.
    tasks: Box<[Task]>,
    /// Per-task public counters, in `Program::tasks` (`machine.toml`) order.
    states: Box<[TaskState]>,
    /// Task indices sorted by `(task.every, index)` (R-16.2.2).
    order: Box<[usize]>,
    /// The program time (R-9.1.1).
    now_ns: i64,
    /// Whether there was a scan. The first one adds nothing to the program time.
    started: bool,
    /// Scans since the last START (or `drop_runs`). A task starts when `tick % every == 0`.
    tick: u64,
    /// Whether an online change is waiting (R-16.7.1).
    holding: bool,
    /// Whether the slow-task slice was used up in the last scan.
    slice_used_up: bool,
    /// Bit `i` is set if task `i` ran in the last scan.
    tasks_run: u16,
}

/// Supplies the per-task [`Hook`] for one scan without duplicating the scheduler.
trait ScanHooks {
    type TaskHook<'a>: Hook
    where
        Self: 'a;

    fn for_task<'a>(&'a mut self, task: usize, marks: &'a [u8]) -> Self::TaskHook<'a>;
}

impl ScanHooks for NoHook {
    type TaskHook<'a> = NoHook;

    #[inline(always)]
    fn for_task<'a>(&'a mut self, _task: usize, _marks: &'a [u8]) -> Self::TaskHook<'a> {
        NoHook
    }
}

impl ScanHooks for PcRecorder<'_> {
    type TaskHook<'a>
        = PcRecorder<'a>
    where
        Self: 'a;

    #[inline(always)]
    fn for_task<'a>(&'a mut self, _task: usize, _marks: &'a [u8]) -> Self::TaskHook<'a> {
        PcRecorder(self.0)
    }
}

struct MarksHook<'a>(&'a mut [u64]);

impl ScanHooks for MarksHook<'_> {
    type TaskHook<'a>
        = MarkCounter<'a>
    where
        Self: 'a;

    #[inline(always)]
    fn for_task<'a>(&'a mut self, task: usize, marks: &'a [u8]) -> Self::TaskHook<'a> {
        MarkCounter {
            marks,
            count: self.0.get_mut(task),
        }
    }
}

impl Machine {
    /// Allocates everything that the program needs, with all start values. Call it outside the
    /// scan. The verifier must have accepted `program`.
    pub fn new(program: Arc<Program>) -> Self {
        // The system hands out zeroed memory only when it is used for the first time. Writing
        // every byte here means that the scan never waits for that. `black_box` keeps the
        // compiler from asking for zeroed memory after all.
        let mut memory = vec![1u8; program.memory_len as usize].into_boxed_slice();
        black_box(&mut memory).fill(0);
        let start = memory.iter_mut().skip(DATA_START as usize);
        for (byte, value) in start.zip(&program.image) {
            *byte = *value;
        }
        let needs = function_needs(&program);
        let entries = program
            .functions
            .iter()
            .zip(needs)
            .map(|(f, n)| Entry::new(f, n))
            .collect();
        let tasks: Box<[Task]> = program
            .tasks
            .iter()
            .enumerate()
            .map(|(task_idx, info)| {
                let mut stack = Box::new([1u64; STACK_PLACES]);
                black_box(&mut *stack).fill(0);
                let mut refs = vec![1u64; info.refs as usize].into_boxed_slice();
                black_box(&mut refs).fill(0);
                let mut callers = [Caller::default(); MAX_DYNAMIC_CALLS];
                black_box(&mut callers);
                let mut image = [1u8; IO_BYTES];
                black_box(&mut image).fill(0);
                let frame_end = program
                    .task_frame_start(task_idx)
                    .saturating_add(info.frames)
                    .min(program.memory_len);
                Task {
                    stack,
                    callers,
                    refs,
                    frame_end,
                    call: Call::default(),
                    at: Registers::default(),
                    open: false,
                    started_in: 0,
                    program: 0,
                    now_ns: 0,
                    run_steps: 0,
                    image,
                }
            })
            .collect();
        let states = vec![TaskState::default(); program.tasks.len()].into_boxed_slice();
        let mut order: Vec<usize> = (0..program.tasks.len()).collect();
        order.sort_by_key(|&i| (program.tasks[i].every, i));
        Self {
            entries,
            tasks,
            states,
            order: order.into_boxed_slice(),
            program,
            memory,
            now_ns: 0,
            started: false,
            tick: 0,
            holding: false,
            slice_used_up: false,
            tasks_run: 0,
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
    pub fn restore(&mut self, data: &[u8], now_ns: i64, plan: &mut CopyPlan) {
        for range in &plan.ranges {
            let from = data.get(range.from as usize..);
            if let Some(bytes) = from.and_then(|rest| rest.get(..range.len as usize)) {
                self.write(range.to, bytes);
            }
        }
        plan.links.apply(&mut self.memory);
        self.now_ns = now_ns;
    }

    /// Drops all open runs (R-16.6.2). The next scan is scan 1 again (`tick = 0`).
    /// Does not allocate.
    pub fn drop_runs(&mut self) {
        self.drop_open_runs();
        self.tasks_run = 0;
    }

    /// Drops open runs on a fault inside `scan` without clearing `tasks_run`, so the trace on
    /// the fault-triggering scan still records which tasks executed before the fault.
    fn drop_open_runs(&mut self) {
        for (task, state) in self.tasks.iter_mut().zip(self.states.iter_mut()) {
            task.open = false;
            state.open_scans = 0;
        }
        self.tick = 0;
        self.slice_used_up = false;
    }

    /// Resets per-task counters (`starts`, `ends`, `left_out`, `open_scans`, `longest_scans`,
    /// `longest_steps`) without allocating. Called on START so task statistics restart on each
    /// START while remaining preserved after a FAULT for inspection.
    pub fn reset_task_stats(&mut self) {
        for state in &mut self.states {
            *state = TaskState::default();
        }
        self.slice_used_up = false;
        self.tasks_run = 0;
    }

    /// While `waits` is true, an online change is waiting (R-16.7.1): slow tasks stop starting
    /// new runs from slowest to fastest, and skipped starts do not count as `left_out`.
    pub fn hold(&mut self, waits: bool) {
        self.holding = waits;
    }

    /// Whether any task currently has an open run.
    pub fn is_open(&self) -> bool {
        self.tasks.iter().any(|task| task.open)
    }

    /// Whether the slow-task slice was used up in the last scan.
    pub fn slice_is_used_up(&self) -> bool {
        self.slice_used_up
    }

    /// Per-task counters and status, in `Program::tasks` (`machine.toml`) order.
    pub fn tasks(&self) -> &[TaskState] {
        &self.states
    }

    /// Bitmask of tasks that ran in the last scan (bit `i` for task `i`).
    pub fn tasks_run(&self) -> u16 {
        self.tasks_run
    }

    /// Runs one scan of all scheduled tasks. Adds `dt_ns` to the program time first, except in
    /// the first scan.
    ///
    /// It doesn't allocate, lock or panic.
    pub fn scan(&mut self, dt_ns: u64, io: &mut IoBytes) -> Result<(), VmFault> {
        self.scan_with(dt_ns, io, &mut NoHook)
    }

    /// Runs one scan, marking every executed instruction address in `executed_pcs`.
    ///
    /// Addresses beyond `executed_pcs.len()` are ignored. Like [`Self::scan`], it doesn't
    /// allocate, lock or panic.
    pub fn scan_with_coverage(
        &mut self,
        dt_ns: u64,
        io: &mut IoBytes,
        executed_pcs: &mut [bool],
    ) -> Result<(), VmFault> {
        self.scan_with(dt_ns, io, &mut PcRecorder(executed_pcs))
    }

    /// Runs one scan, setting `marks_passed[task]` to the number of marked instructions executed
    /// by `task` during this scan (entries beyond `marks_passed.len()` are ignored).
    ///
    /// Like [`Self::scan`], it doesn't allocate, lock or panic.
    pub fn scan_with_marks(
        &mut self,
        dt_ns: u64,
        io: &mut IoBytes,
        marks_passed: &mut [u64],
    ) -> Result<(), VmFault> {
        marks_passed.fill(0);
        self.scan_with(dt_ns, io, &mut MarksHook(marks_passed))
    }

    fn scan_with<H: ScanHooks>(
        &mut self,
        dt_ns: u64,
        io: &mut IoBytes,
        hooks: &mut H,
    ) -> Result<(), VmFault> {
        if self.tasks.is_empty() || self.memory.len() < IO_BYTES {
            return Err(VmFault {
                error: VmError::Internal,
                pc: 0,
                this: 0,
                value: 0,
                task: 0,
            });
        }
        if self.started {
            self.now_ns = self.now_ns.saturating_add_unsigned(dt_ns);
        }
        self.started = true;
        let scan_tick = self.tick;
        self.tick = self.tick.wrapping_add(1);
        self.slice_used_up = false;
        self.tasks_run = 0;

        // Fast path for a single `every == 1` task with one PROGRAM: zero scheduling overhead.
        if self.tasks.len() == 1
            && self.program.tasks[0].every == 1
            && self.program.tasks[0].programs.len() == 1
        {
            return self.scan_single(io, hooks);
        }

        // Clear output bits that no task writes (R-14.2.6).
        for (output, &written) in io.outputs.iter_mut().zip(&self.program.written) {
            *output &= written;
        }

        let mut fast_budget = self.program.steps_per_scan;
        let mut slice_budget = self.program.steps_per_slice;

        for pos in 0..self.order.len() {
            let idx = self.order[pos];
            let every = self.program.tasks[idx].every;
            if every == 0 {
                self.drop_runs();
                return Err(VmFault {
                    error: VmError::Internal,
                    pc: 0,
                    this: 0,
                    value: 0,
                    task: idx as u8,
                });
            }
            let is_fast = every == 1;
            let is_due = scan_tick.is_multiple_of(u64::from(every));

            if is_due {
                if self.tasks[idx].open {
                    // Per R-16.2.5: skipped starts during online-change hold do not count as left out.
                    if !self.holding {
                        self.states[idx].left_out += 1;
                    }
                } else {
                    // Per R-16.7.1: while holding, fast tasks keep running; slow tasks stop starting
                    // once no slower task has an open run.
                    let can_start = if !self.holding || is_fast {
                        true
                    } else {
                        self.order[pos + 1..]
                            .iter()
                            .any(|&slower| self.tasks[slower].open)
                    };
                    if can_start {
                        let task = &mut self.tasks[idx];
                        let Some(regs) = init_program(&self.program, idx, 0, &mut task.refs) else {
                            self.drop_open_runs();
                            return Err(VmFault {
                                error: VmError::Internal,
                                pc: 0,
                                this: 0,
                                value: 0,
                                task: idx as u8,
                            });
                        };
                        task.open = true;
                        task.started_in = scan_tick;
                        task.program = 0;
                        task.now_ns = self.now_ns;
                        task.run_steps = 0;
                        task.at = regs;
                        task.image[..INPUT_BYTES].copy_from_slice(&io.inputs);
                        task.image[INPUT_BYTES..IO_BYTES].copy_from_slice(&io.outputs);
                        self.states[idx].starts += 1;
                    }
                }
            }

            if !self.tasks[idx].open {
                continue;
            }

            if is_fast {
                self.run_fast_task(idx, io, &mut fast_budget, hooks)?;
            } else if slice_budget > 0 {
                self.run_slow_task(idx, scan_tick, io, &mut slice_budget, hooks)?;
            }
        }

        // Check F0008 (R-16.2.6) and update open_scans for all still-open tasks.
        let scan_us = u64::from(self.program.scan_us.max(1));
        let min_scans = 100_000u64.div_ceil(scan_us);
        for &idx in &self.order {
            if !self.tasks[idx].open {
                continue;
            }
            let open_scans =
                (scan_tick - self.tasks[idx].started_in + 1).min(u64::from(u32::MAX)) as u32;
            let state = &mut self.states[idx];
            state.open_scans = open_scans;
            state.longest_scans = state.longest_scans.max(open_scans);
            state.longest_steps = state.longest_steps.max(self.tasks[idx].run_steps);
            let limit_scans = (10 * u64::from(self.program.tasks[idx].every)).max(min_scans);
            if u64::from(open_scans) >= limit_scans {
                let at = self.tasks[idx].at;
                self.drop_open_runs();
                return Err(VmFault {
                    error: VmError::TaskTooLong,
                    pc: at.pc as u32,
                    this: at.call.this as u32,
                    value: i64::from(open_scans),
                    task: idx as u8,
                });
            }
        }

        Ok(())
    }

    fn scan_single<H: ScanHooks>(
        &mut self,
        io: &mut IoBytes,
        hooks: &mut H,
    ) -> Result<(), VmFault> {
        for (output, &written) in io.outputs.iter_mut().zip(&self.program.written) {
            *output &= written;
        }
        let (inputs, rest) = self.memory.split_at_mut(OUTPUTS_START as usize);
        inputs.copy_from_slice(&io.inputs);
        rest[..OUTPUT_BYTES].copy_from_slice(&io.outputs);

        let Some(regs) = init_program(&self.program, 0, 0, &mut self.tasks[0].refs) else {
            self.drop_open_runs();
            return Err(VmFault {
                error: VmError::Internal,
                pc: 0,
                this: 0,
                value: 0,
                task: 0,
            });
        };
        self.states[0].starts += 1;
        self.tasks_run = 1;

        let outcome = {
            let task = &mut self.tasks[0];
            let parts = Parts {
                entries: &self.entries,
                memory: &mut self.memory,
                refs: &mut task.refs,
                stack: &mut task.stack,
                callers: &mut task.callers,
                frame_end: task.frame_end,
                call: &mut task.call,
            };
            let mut hook = hooks.for_task(0, &self.program.marks);
            run(
                &self.program,
                parts,
                self.now_ns,
                self.program.steps_per_scan,
                regs,
                &mut hook,
            )
        };

        match outcome {
            Ok(StepOutcome::Done { steps_used }) => {
                merge_outputs(io, &self.memory, &self.program.written);
                let state = &mut self.states[0];
                state.ends += 1;
                state.open_scans = 0;
                state.longest_scans = state.longest_scans.max(1);
                state.longest_steps = state.longest_steps.max(u64::from(steps_used));
                Ok(())
            }
            Ok(StepOutcome::BudgetExhausted { regs, .. }) => {
                self.memory[OUTPUTS_START as usize..IO_BYTES].copy_from_slice(&io.outputs);
                self.drop_open_runs();
                Err(VmFault {
                    error: VmError::TooManySteps,
                    pc: regs.pc as u32,
                    this: regs.call.this as u32,
                    value: 0,
                    task: 0,
                })
            }
            Ok(StepOutcome::Paused { regs, .. }) => {
                self.memory[OUTPUTS_START as usize..IO_BYTES].copy_from_slice(&io.outputs);
                self.drop_open_runs();
                Err(VmFault {
                    error: VmError::Internal,
                    pc: regs.pc as u32,
                    this: regs.call.this as u32,
                    value: 0,
                    task: 0,
                })
            }
            Err(mut fault) => {
                self.memory[OUTPUTS_START as usize..IO_BYTES].copy_from_slice(&io.outputs);
                fault.task = 0;
                self.drop_open_runs();
                Err(fault)
            }
        }
    }

    fn run_fast_task<H: ScanHooks>(
        &mut self,
        idx: usize,
        io: &mut IoBytes,
        fast_budget: &mut u32,
        hooks: &mut H,
    ) -> Result<(), VmFault> {
        self.memory[..IO_BYTES].copy_from_slice(&self.tasks[idx].image);
        self.tasks_run |= 1u16 << idx;

        let num_programs = self.program.tasks[idx].programs.len();
        for prog_slot in 0..num_programs {
            if prog_slot > 0 {
                let Some(regs) =
                    init_program(&self.program, idx, prog_slot, &mut self.tasks[idx].refs)
                else {
                    self.drop_open_runs();
                    return Err(VmFault {
                        error: VmError::Internal,
                        pc: 0,
                        this: 0,
                        value: 0,
                        task: idx as u8,
                    });
                };
                self.tasks[idx].at = regs;
            }
            let outcome = {
                let task = &mut self.tasks[idx];
                let parts = Parts {
                    entries: &self.entries,
                    memory: &mut self.memory,
                    refs: &mut task.refs,
                    stack: &mut task.stack,
                    callers: &mut task.callers,
                    frame_end: task.frame_end,
                    call: &mut task.call,
                };
                let mut hook = hooks.for_task(idx, &self.program.marks);
                run(
                    &self.program,
                    parts,
                    task.now_ns,
                    *fast_budget,
                    task.at,
                    &mut hook,
                )
            };
            match outcome {
                Ok(StepOutcome::Done { steps_used }) => {
                    *fast_budget -= steps_used;
                    self.tasks[idx].run_steps += u64::from(steps_used);
                }
                Ok(StepOutcome::BudgetExhausted { regs, .. }) => {
                    self.drop_open_runs();
                    return Err(VmFault {
                        error: VmError::TooManySteps,
                        pc: regs.pc as u32,
                        this: regs.call.this as u32,
                        value: 0,
                        task: idx as u8,
                    });
                }
                Ok(StepOutcome::Paused { regs, .. }) => {
                    self.drop_open_runs();
                    return Err(VmFault {
                        error: VmError::Internal,
                        pc: regs.pc as u32,
                        this: regs.call.this as u32,
                        value: 0,
                        task: idx as u8,
                    });
                }
                Err(mut fault) => {
                    fault.task = idx as u8;
                    self.drop_open_runs();
                    return Err(fault);
                }
            }
        }

        merge_outputs(io, &self.memory, &self.program.tasks[idx].written);
        let run_steps = self.tasks[idx].run_steps;
        self.tasks[idx].open = false;
        let state = &mut self.states[idx];
        state.ends += 1;
        state.open_scans = 0;
        state.longest_scans = state.longest_scans.max(1);
        state.longest_steps = state.longest_steps.max(run_steps);
        Ok(())
    }

    fn run_slow_task<H: ScanHooks>(
        &mut self,
        idx: usize,
        scan_tick: u64,
        io: &mut IoBytes,
        slice_budget: &mut u32,
        hooks: &mut H,
    ) -> Result<(), VmFault> {
        self.memory[..IO_BYTES].copy_from_slice(&self.tasks[idx].image);
        self.tasks_run |= 1u16 << idx;

        let num_programs = self.program.tasks[idx].programs.len();
        loop {
            let now_ns = self.tasks[idx].now_ns;
            let at = self.tasks[idx].at;
            let outcome = {
                let task = &mut self.tasks[idx];
                let parts = Parts {
                    entries: &self.entries,
                    memory: &mut self.memory,
                    refs: &mut task.refs,
                    stack: &mut task.stack,
                    callers: &mut task.callers,
                    frame_end: task.frame_end,
                    call: &mut task.call,
                };
                let mut hook = hooks.for_task(idx, &self.program.marks);
                run(&self.program, parts, now_ns, *slice_budget, at, &mut hook)
            };
            match outcome {
                Ok(StepOutcome::Done { steps_used }) => {
                    *slice_budget -= steps_used;
                    self.tasks[idx].run_steps += u64::from(steps_used);
                    self.tasks[idx].program += 1;
                    if self.tasks[idx].program < num_programs {
                        let next_slot = self.tasks[idx].program;
                        let Some(regs) =
                            init_program(&self.program, idx, next_slot, &mut self.tasks[idx].refs)
                        else {
                            self.drop_open_runs();
                            return Err(VmFault {
                                error: VmError::Internal,
                                pc: 0,
                                this: 0,
                                value: 0,
                                task: idx as u8,
                            });
                        };
                        self.tasks[idx].at = regs;
                        if *slice_budget == 0 {
                            self.slice_used_up = true;
                            self.tasks[idx]
                                .image
                                .copy_from_slice(&self.memory[..IO_BYTES]);
                            return Ok(());
                        }
                    } else {
                        if *slice_budget == 0 {
                            self.slice_used_up = true;
                        }
                        self.finish_slow_task(idx, scan_tick, io);
                        return Ok(());
                    }
                }
                Ok(StepOutcome::BudgetExhausted { regs, steps_used }) => {
                    self.slice_used_up = true;
                    *slice_budget = 0;
                    self.tasks[idx].run_steps += u64::from(steps_used);
                    self.tasks[idx].at = regs;

                    // Phase 2: advance until the next mark (or end of current PROGRAM),
                    // capped by `steps_per_scan` so missing marks cleanly fault with F0004.
                    let p2_outcome = {
                        let task = &mut self.tasks[idx];
                        let parts = Parts {
                            entries: &self.entries,
                            memory: &mut self.memory,
                            refs: &mut task.refs,
                            stack: &mut task.stack,
                            callers: &mut task.callers,
                            frame_end: task.frame_end,
                            call: &mut task.call,
                        };
                        let mut inner = hooks.for_task(idx, &self.program.marks);
                        let mut pause = PauseAtMark {
                            marks: &self.program.marks,
                            inner: &mut inner,
                            can_pause: steps_used > 0,
                        };
                        run(
                            &self.program,
                            parts,
                            now_ns,
                            self.program.steps_per_scan,
                            regs,
                            &mut pause,
                        )
                    };
                    match p2_outcome {
                        Ok(StepOutcome::Paused {
                            regs,
                            steps_used: p2_steps,
                        }) => {
                            self.tasks[idx].run_steps += u64::from(p2_steps);
                            self.tasks[idx].at = regs;
                            self.tasks[idx]
                                .image
                                .copy_from_slice(&self.memory[..IO_BYTES]);
                            return Ok(());
                        }
                        Ok(StepOutcome::Done {
                            steps_used: p2_steps,
                        }) => {
                            self.tasks[idx].run_steps += u64::from(p2_steps);
                            self.tasks[idx].program += 1;
                            if self.tasks[idx].program < num_programs {
                                let next_slot = self.tasks[idx].program;
                                let Some(regs) = init_program(
                                    &self.program,
                                    idx,
                                    next_slot,
                                    &mut self.tasks[idx].refs,
                                ) else {
                                    self.drop_open_runs();
                                    return Err(VmFault {
                                        error: VmError::Internal,
                                        pc: 0,
                                        this: 0,
                                        value: 0,
                                        task: idx as u8,
                                    });
                                };
                                self.tasks[idx].at = regs;
                                self.tasks[idx]
                                    .image
                                    .copy_from_slice(&self.memory[..IO_BYTES]);
                                return Ok(());
                            } else {
                                self.finish_slow_task(idx, scan_tick, io);
                                return Ok(());
                            }
                        }
                        Ok(StepOutcome::BudgetExhausted { regs, .. }) => {
                            self.drop_open_runs();
                            return Err(VmFault {
                                error: VmError::TooManySteps,
                                pc: regs.pc as u32,
                                this: regs.call.this as u32,
                                value: 0,
                                task: idx as u8,
                            });
                        }
                        Err(mut fault) => {
                            fault.task = idx as u8;
                            self.drop_open_runs();
                            return Err(fault);
                        }
                    }
                }
                Ok(StepOutcome::Paused { regs, .. }) => {
                    self.drop_open_runs();
                    return Err(VmFault {
                        error: VmError::Internal,
                        pc: regs.pc as u32,
                        this: regs.call.this as u32,
                        value: 0,
                        task: idx as u8,
                    });
                }
                Err(mut fault) => {
                    fault.task = idx as u8;
                    self.drop_open_runs();
                    return Err(fault);
                }
            }
        }
    }

    fn finish_slow_task(&mut self, idx: usize, scan_tick: u64, io: &mut IoBytes) {
        merge_outputs(io, &self.memory, &self.program.tasks[idx].written);
        let task = &mut self.tasks[idx];
        let scans = (scan_tick - task.started_in + 1).min(u64::from(u32::MAX)) as u32;
        let run_steps = task.run_steps;
        task.open = false;
        let state = &mut self.states[idx];
        state.ends += 1;
        state.open_scans = 0;
        state.longest_scans = state.longest_scans.max(scans);
        state.longest_steps = state.longest_steps.max(run_steps);
    }

    /// Continues where `old` stopped: takes the values in `plan`, the program time, and the scan
    /// tick counter. Runs in the scan and doesn't allocate. A range outside one of the memories is
    /// left out; a plan that was made for these two programs has none.
    ///
    /// References and interfaces get the new address of their variable. `plan` tells afterwards
    /// which ones became `NULL`.
    pub fn take_over(&mut self, old: &Machine, plan: &mut CopyPlan) {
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
        plan.links.apply(&mut self.memory);
        self.now_ns = old.now_ns;
        self.started = old.started;
        self.tick = old.tick;
        self.holding = false;
    }
}

fn init_program(
    program: &Program,
    task_idx: usize,
    prog_slot: usize,
    refs: &mut [u64],
) -> Option<Registers> {
    let func_idx = usize::from(*program.tasks.get(task_idx)?.programs.get(prog_slot)?);
    let func = program.functions.get(func_idx)?;
    let refs_end = func.refs.len();
    if refs_end > 0 {
        refs.get_mut(..refs_end)?.fill(0);
    }
    Some(Registers {
        pc: func.start as usize,
        call: Call {
            this: 0,
            frame: program.task_frame_start(task_idx),
            refs: 0,
            refs_end: refs_end as u32,
        },
        stack_depth: 0,
        calls: 0,
    })
}

fn merge_outputs(io: &mut IoBytes, memory: &[u8], written: &[u8; OUTPUT_BYTES]) {
    let mem_out = &memory[OUTPUTS_START as usize..IO_BYTES];
    for ((out, &mem), &mask) in io.outputs.iter_mut().zip(mem_out).zip(written) {
        *out = (*out & !mask) | (mem & mask);
    }
}
