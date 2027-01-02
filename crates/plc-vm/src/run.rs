//! Runs the instructions of one scan.
//!
//! The verifier has proven the types on the stack and every address, so nothing here checks a
//! type. An address, a table number or a jump is still looked up with `get`, because the
//! alternative is a panic. When a lookup finds nothing, the program stops with F0005.

use super::fault::{VmError, VmFault};
use super::memory::{DATA_START, MAX_DYNAMIC_CALLS, STACK_PLACES};
use super::num::{
    cmp32, cmp64, f32_to_int, f64_to_int, math1_32, math1_64, math2_32, math2_64, math3_32,
    math3_64, trunc32, trunc64,
};
use super::refs::{link, parts};
use super::text::{self, Buffer, Text};
use super::verify::FunctionNeeds;
use super::{blocks, int, CaseTable, Function, MemType, Op, Program, NO_FUNCTION};

/// An open call: what its instructions count from.
#[derive(Copy, Clone, Default)]
pub(super) struct Call {
    /// The current instance: low 32 bits = byte address, high 32 bits = block tag.
    /// 0 in a FUNCTION and a PROGRAM.
    pub this: u64,
    pub frame: u32,
    /// Its first reference, and the first one after them. The next call has its own from there.
    pub refs: u32,
    pub refs_end: u32,
}

/// Everything that a paused task needs to resume at the exact instruction where it stopped.
#[derive(Copy, Clone, Default)]
pub(super) struct Registers {
    pub pc: usize,
    pub call: Call,
    /// Number of values on the value stack (low bits of [`Stack::count`]).
    pub stack_depth: usize,
    /// Number of open caller frames in `callers`.
    pub calls: usize,
}

/// How one invocation of [`run`] stopped (other than a fault).
pub(super) enum StepOutcome {
    /// Current PROGRAM executed `RET` at call depth 0.
    Done { steps_used: u32 },
    /// The hook asked to pause right BEFORE executing `regs.pc`.
    Paused { regs: Registers, steps_used: u32 },
    /// Step budget ran out right BEFORE executing `regs.pc`.
    BudgetExhausted { regs: Registers, steps_used: u32 },
}

/// What `RET` goes back to.
#[derive(Copy, Clone, Default)]
pub(super) struct Caller {
    call: Call,
    pc: u32,
}

/// A function, for the instructions that call it.
#[derive(Copy, Clone)]
pub(super) struct Entry {
    start: u32,
    in_outs: u32,
    /// With the `VAR_IN_OUT`.
    refs: u32,
    need_frames: u64,
    need_refs: u32,
    need_calls: usize,
}

impl Entry {
    pub fn new(function: &Function, needs: FunctionNeeds) -> Self {
        Self {
            start: function.start,
            in_outs: function.in_outs,
            refs: function.refs.len() as u32,
            need_frames: needs.frames,
            need_refs: needs.refs,
            need_calls: needs.calls,
        }
    }
}

/// Receives each instruction address before it executes.
pub(super) trait Hook {
    /// Called before executing `pc`. Return `true` to pause right BEFORE `pc`.
    fn on_pc(&mut self, pc: usize) -> bool;

    /// Called only on the cold path when `pc` ran out of step budget before executing
    /// (so a mark counter does not double-count if Phase 2 retries `pc`).
    #[inline(always)]
    fn undo_pc(&mut self, _pc: usize) {}
}

/// Default hook for normal scans. Compiles away completely.
pub(super) struct NoHook;

impl Hook for NoHook {
    #[inline(always)]
    fn on_pc(&mut self, _: usize) -> bool {
        false
    }
}

/// Marks each executed instruction address in a caller-provided slice.
pub(super) struct PcRecorder<'a>(pub &'a mut [bool]);

impl Hook for PcRecorder<'_> {
    #[inline(always)]
    fn on_pc(&mut self, pc: usize) -> bool {
        if let Some(slot) = self.0.get_mut(pc) {
            *slot = true;
        }
        false
    }
}

/// Counts marks executed by a task in the current scan, without pausing.
pub(super) struct MarkCounter<'a> {
    pub marks: &'a [u8],
    pub count: Option<&'a mut u64>,
}

impl Hook for MarkCounter<'_> {
    #[inline(always)]
    fn on_pc(&mut self, pc: usize) -> bool {
        if let Some(count) = self.count.as_deref_mut() {
            if self
                .marks
                .get(pc >> 3)
                .is_some_and(|byte| (byte >> (pc & 7)) & 1 != 0)
            {
                *count += 1;
            }
        }
        false
    }

    #[inline(always)]
    fn undo_pc(&mut self, pc: usize) {
        if let Some(count) = self.count.as_deref_mut() {
            if self
                .marks
                .get(pc >> 3)
                .is_some_and(|byte| (byte >> (pc & 7)) & 1 != 0)
            {
                *count -= 1;
            }
        }
    }
}

/// Phase-2 hook for slow tasks: pauses right BEFORE the next marked instruction, once
/// `can_pause` is true, so even with `steps_per_slice = 1` a task always advances at least one
/// instruction/statement per slice and never livelocks.
pub(super) struct PauseAtMark<'a, H> {
    pub marks: &'a [u8],
    pub inner: &'a mut H,
    pub can_pause: bool,
}

impl<H: Hook> Hook for PauseAtMark<'_, H> {
    #[inline(always)]
    fn on_pc(&mut self, pc: usize) -> bool {
        if self.can_pause
            && self
                .marks
                .get(pc >> 3)
                .is_some_and(|byte| (byte >> (pc & 7)) & 1 != 0)
        {
            return true;
        }
        self.can_pause = true;
        self.inner.on_pc(pc)
    }

    #[inline(always)]
    fn undo_pc(&mut self, pc: usize) {
        self.inner.undo_pc(pc);
    }
}

/// Everything that a scan changes, except the program time, and what it needs besides the
/// program.
pub(super) struct Parts<'a> {
    pub entries: &'a [Entry],
    pub memory: &'a mut [u8],
    pub refs: &'a mut [u64],
    pub stack: &'a mut [u64; STACK_PLACES],
    pub callers: &'a mut [Caller; MAX_DYNAMIC_CALLS],
    /// Exclusive end of the current task's frame slice in `memory`.
    pub frame_end: u32,
    /// The call that runs. Few instructions need it. As variables of [`run`] it would take the
    /// registers that every instruction needs.
    pub call: &'a mut Call,
}

/// Values without their types: a BOOL is 0 or 1, an integer has 64 bits, a REAL has its bits in
/// the low half.
struct Stack<'a> {
    places: &'a mut [u64; STACK_PLACES],
    /// The number of values on the stack in the low bits, and the steps that are left from
    /// [`STEP`] on. Every instruction changes both. In one variable they stay in one register,
    /// and in two the steps don't: each instruction then waited for the one before to store them.
    ///
    /// It has a sign, so that it also ends when a program takes a value that isn't there. The
    /// verifier refuses such a program, but a loop without an end is too much to bet on that.
    count: i64,
}

/// One step in [`Stack::count`]. Below it is room for one value more than the stack has places.
const STEP: i64 = 2 * STACK_PLACES as i64;
const STEP_SHIFT: u32 = STEP.trailing_zeros();
const _: () = assert!((STEP as u64).is_power_of_two());

#[inline(always)]
fn steps_used(budget: u32, count: i64, failed_steps: u32) -> u32 {
    let remaining =
        ((count >> STEP_SHIFT) + i64::from(failed_steps)).clamp(0, i64::from(budget)) as u32;
    budget - remaining
}

impl Stack<'_> {
    /// Takes steps from the budget. `None` when there aren't enough.
    #[inline(always)]
    fn take_steps(&mut self, steps: u32) -> Option<()> {
        self.count = self.count.wrapping_sub(i64::from(steps) * STEP);
        (self.count >= 0).then_some(())
    }

    /// A place, by the number of values below it. Only the low bits count, which saves a check
    /// for each access.
    #[inline(always)]
    fn place(&mut self, below: i64) -> &mut u64 {
        &mut self.places[below as usize % STACK_PLACES]
    }

    #[inline(always)]
    fn push(&mut self, value: u64) {
        *self.place(self.count) = value;
        self.count = self.count.wrapping_add(1);
    }

    #[inline(always)]
    fn pop(&mut self) -> u64 {
        self.count = self.count.wrapping_sub(1);
        *self.place(self.count)
    }

    #[inline(always)]
    fn push_int(&mut self, value: i64) {
        self.push(value as u64);
    }

    #[inline(always)]
    fn pop_int(&mut self) -> i64 {
        self.pop() as i64
    }

    #[inline(always)]
    fn push_f32(&mut self, value: f32) {
        self.push(u64::from(value.to_bits()));
    }

    #[inline(always)]
    fn pop_f32(&mut self) -> f32 {
        f32::from_bits(self.pop() as u32)
    }

    #[inline(always)]
    fn push_f64(&mut self, value: f64) {
        self.push(value.to_bits());
    }

    #[inline(always)]
    fn pop_f64(&mut self) -> f64 {
        f64::from_bits(self.pop())
    }

    /// The byte address sits in the low 32 bits of a stack address.
    #[inline(always)]
    fn pop_address(&mut self) -> u32 {
        self.pop() as u32
    }
}

#[inline(always)]
fn read<const N: usize>(memory: &[u8], at: u32) -> Option<[u8; N]> {
    memory.get(at as usize..)?.first_chunk().copied()
}

#[inline(always)]
fn write<const N: usize>(memory: &mut [u8], at: u32, bytes: [u8; N]) -> Option<()> {
    *memory.get_mut(at as usize..)?.first_chunk_mut()? = bytes;
    Some(())
}

#[inline(always)]
fn load(memory: &[u8], ty: MemType, at: u32) -> Option<u64> {
    Some(match ty {
        // Something from outside may have written another value than 0 or 1.
        MemType::Bool => u64::from(read(memory, at)? != [0]),
        MemType::I8 => i64::from(i8::from_le_bytes(read(memory, at)?)) as u64,
        MemType::U8 => u64::from(u8::from_le_bytes(read(memory, at)?)),
        MemType::I16 => i64::from(i16::from_le_bytes(read(memory, at)?)) as u64,
        MemType::U16 => u64::from(u16::from_le_bytes(read(memory, at)?)),
        MemType::I32 => i64::from(i32::from_le_bytes(read(memory, at)?)) as u64,
        MemType::U32 | MemType::F32 => u64::from(u32::from_le_bytes(read(memory, at)?)),
        MemType::I64 | MemType::F64 => u64::from_le_bytes(read(memory, at)?),
    })
}

#[inline(always)]
fn store(memory: &mut [u8], ty: MemType, at: u32, value: u64) -> Option<()> {
    match ty.size() {
        1 => write(memory, at, (value as u8).to_le_bytes()),
        2 => write(memory, at, (value as u16).to_le_bytes()),
        4 => write(memory, at, (value as u32).to_le_bytes()),
        _ => write(memory, at, value.to_le_bytes()),
    }
}

/// Copies also when the two overlap.
fn copy(memory: &mut [u8], from: u32, to: u32, len: u32) -> Option<()> {
    let (from, to, len) = (from as usize, to as usize, len as usize);
    let last = memory.len().checked_sub(len)?;
    (from <= last && to <= last).then(|| memory.copy_within(from..from + len, to))
}

/// Where a `CASE` goes. The ranges are sorted.
fn case(table: &CaseTable, value: i64) -> usize {
    let below = |a, b| int::order(a, b, table.unsigned).is_lt();
    let first = table.ranges.partition_point(|r| below(r.high, value));
    match table.ranges.get(first) {
        Some(range) if !below(value, range.low) => range.to as usize,
        _ => table.other as usize,
    }
}

/// The string instructions that give a value. `None` for every other instruction.
fn text_value(op: Op, stack: &mut Stack, memory: &[u8]) -> Option<()> {
    let source = |stack: &mut Stack, max| {
        let rest = memory.get(stack.pop_address() as usize..)?;
        Some(Text::new(rest, max))
    };
    match op {
        Op::StrCmp { cmp, a, b } => {
            let b = source(stack, b)?;
            let a = source(stack, a)?;
            stack.push(u64::from(text::compare(cmp, a, b)));
        }
        Op::StrFind { a, b } => {
            let b = source(stack, b)?;
            let a = source(stack, a)?;
            stack.push_int(text::find(a, b));
        }
        Op::StrLen { src } => {
            let s = source(stack, src)?;
            stack.push_int(text::len(s));
        }
        Op::StrToI { src, ty } => {
            let s = source(stack, src)?;
            stack.push_int(text::str_to_int(s, ty));
        }
        Op::StrToB { src } => {
            let s = source(stack, src)?;
            stack.push(u64::from(text::str_to_bool(s)));
        }
        Op::StrToF { src } => {
            let s = source(stack, src)?;
            stack.push_f32(text::str_to_f32(s));
        }
        Op::StrToD { src } => {
            let s = source(stack, src)?;
            stack.push_f64(text::str_to_f64(s));
        }
        _ => return None,
    }
    Some(())
}

/// The string instructions that write a string. `None` for every other instruction.
fn text_target(op: Op, stack: &mut Stack, memory: &mut [u8]) -> Option<()> {
    let target = stack.pop_address() as usize;
    let mut out: Buffer = [0; _];
    let source = |stack: &mut Stack, max| {
        let rest = memory.get(stack.pop_address() as usize..)?;
        Some(Text::new(rest, max))
    };
    let (dst, len) = match op {
        Op::StrCopy { dst, src } => (dst, text::copy(source(stack, src)?, &mut out)),
        Op::StrLeft { dst, src } => {
            let l = stack.pop_int();
            (dst, text::left(source(stack, src)?, l, &mut out))
        }
        Op::StrRight { dst, src } => {
            let l = stack.pop_int();
            (dst, text::right(source(stack, src)?, l, &mut out))
        }
        Op::StrMid { dst, src } => {
            let (p, l) = (stack.pop_int(), stack.pop_int());
            (dst, text::mid(source(stack, src)?, l, p, &mut out))
        }
        Op::StrDelete { dst, src } => {
            let (p, l) = (stack.pop_int(), stack.pop_int());
            (dst, text::delete(source(stack, src)?, l, p, &mut out))
        }
        Op::StrConcat { dst, a, b } => {
            let b = source(stack, b)?;
            (dst, text::concat(source(stack, a)?, b, &mut out))
        }
        Op::StrInsert { dst, a, b } => {
            let p = stack.pop_int();
            let b = source(stack, b)?;
            (dst, text::insert(source(stack, a)?, b, p, &mut out))
        }
        Op::StrReplace { dst, a, b } => {
            let (p, l) = (stack.pop_int(), stack.pop_int());
            let b = source(stack, b)?;
            (dst, text::replace(source(stack, a)?, b, l, p, &mut out))
        }
        Op::IToStr { dst, unsigned } => {
            (dst, text::int_to_str(stack.pop_int(), unsigned, &mut out))
        }
        Op::BToStr { dst } => (dst, text::bool_to_str(stack.pop() != 0, &mut out)),
        Op::FToStr { dst } => (dst, text::f32_to_str(stack.pop_f32(), &mut out)),
        Op::DToStr { dst } => (dst, text::f64_to_str(stack.pop_f64(), &mut out)),
        _ => return None,
    };
    text::store(memory.get_mut(target..)?, dst, out.get(..len)?);
    Some(())
}

/// Everything about strings. It stands apart, so that its buffer and the copy of the count of the
/// stack don't slow down the other instructions. Gives the new count.
#[inline(never)]
fn text_op(op: Op, places: &mut [u64; STACK_PLACES], count: i64, memory: &mut [u8]) -> Option<i64> {
    let mut stack = Stack { places, count };
    match op {
        Op::StrCmp { .. }
        | Op::StrFind { .. }
        | Op::StrLen { .. }
        | Op::StrToI { .. }
        | Op::StrToB { .. }
        | Op::StrToF { .. }
        | Op::StrToD { .. } => text_value(op, &mut stack, memory)?,
        _ => text_target(op, &mut stack, memory)?,
    }
    Some(stack.count)
}

/// Cold path for `CALL_V`: validates the tagged instance address, resolves the virtual method in
/// `family`, enforces dynamic call/frame/ref limits (`F0007`), and transfers control.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
fn call_v(
    program: &Program,
    entries: &[Entry],
    memory_len: u32,
    refs: &mut [u64],
    callers: &mut [Caller; MAX_DYNAMIC_CALLS],
    call: &mut Call,
    calls: &mut usize,
    frame_end: u32,
    family: u16,
    by: u32,
    tagged: u64,
    return_pc: u32,
) -> Result<usize, VmError> {
    let raw_addr = tagged as u32;
    if raw_addr == 0 {
        return Err(VmError::NullRef);
    }
    let (_, number) = parts(tagged).ok_or(VmError::Internal)?;
    let block_id = u32::from(number);
    let block = program
        .blocks
        .get(usize::from(number))
        .ok_or(VmError::Internal)?;
    let data_end = program.data_end.min(memory_len);
    if raw_addr < DATA_START || u64::from(raw_addr) + u64::from(block.size) > u64::from(data_end) {
        return Err(VmError::Internal);
    }
    let fam = program
        .families
        .get(usize::from(family))
        .ok_or(VmError::Internal)?;
    let offset = block_id
        .checked_sub(u32::from(fam.first))
        .ok_or(VmError::Internal)? as usize;
    let &func_idx = fam.functions.get(offset).ok_or(VmError::Internal)?;
    if func_idx == NO_FUNCTION {
        return Err(VmError::Internal);
    }
    let callee = *entries
        .get(usize::from(func_idx))
        .ok_or(VmError::Internal)?;
    if (*calls).saturating_add(1).saturating_add(callee.need_calls) > MAX_DYNAMIC_CALLS
        || u64::from(call.frame)
            .saturating_add(u64::from(by))
            .saturating_add(callee.need_frames)
            > u64::from(frame_end)
        || u64::from(call.refs_end).saturating_add(u64::from(callee.need_refs)) > refs.len() as u64
    {
        return Err(VmError::TooDeep);
    }
    *callers.get_mut(*calls).ok_or(VmError::Internal)? = Caller {
        call: *call,
        pc: return_pc,
    };
    *calls += 1;
    let next_refs = call.refs_end;
    let next_refs_end = next_refs.wrapping_add(callee.refs);
    if callee.refs > callee.in_outs {
        let hidden = next_refs.wrapping_add(callee.in_outs) as usize;
        refs.get_mut(hidden..next_refs_end as usize)
            .ok_or(VmError::Internal)?
            .fill(0);
    }
    *call = Call {
        this: tagged,
        frame: call.frame.wrapping_add(by),
        refs: next_refs,
        refs_end: next_refs_end,
    };
    Ok(callee.start as usize)
}

/// The instructions for references and interfaces. A value and an address with its number have the
/// same bits.
#[inline(never)]
fn with_link(program: &Program, op: Op, value: u64) -> Result<u64, VmError> {
    match op {
        Op::ToRef => program.to_link(value).map(|()| value),
        Op::Deref { kind, len } => program.deref(value, kind, len).map(|()| value),
        Op::Cast { kind } => program.cast(value, kind),
        _ => Err(VmError::Internal),
    }
}

/// Runs instructions from `regs` with at most `budget` steps, notifying `hook` before each
/// instruction.
pub(super) fn run<H: Hook>(
    program: &Program,
    parts: Parts<'_>,
    now_ns: i64,
    budget: u32,
    regs: Registers,
    hook: &mut H,
) -> Result<StepOutcome, VmFault> {
    let Parts {
        entries,
        memory,
        refs,
        stack: places,
        callers,
        frame_end,
        call,
    } = parts;
    let count = i64::from(budget) * STEP + regs.stack_depth as i64;
    let mut stack = Stack { places, count };
    let mut calls = regs.calls;
    *call = regs.call;
    let mut next = regs.pc;

    loop {
        let pc = next;
        macro_rules! stop {
            ($error:ident, $value:expr) => {
                return Err(VmFault {
                    error: VmError::$error,
                    pc: pc as u32,
                    this: call.this as u32,
                    value: $value,
                    task: 0,
                })
            };
        }
        // The value of an `Option` that the verifier has proven to be there.
        macro_rules! sure {
            ($option:expr) => {
                match $option {
                    Some(value) => value,
                    None => stop!(Internal, 0),
                }
            };
        }
        macro_rules! take_extra_steps {
            ($op:expr) => {
                let total = $op.steps();
                if stack.take_steps(total - 1).is_none() {
                    hook.undo_pc(pc);
                    return Ok(StepOutcome::BudgetExhausted {
                        regs: Registers {
                            pc,
                            call: *call,
                            stack_depth: (stack.count & (STEP - 1)) as usize,
                            calls,
                        },
                        steps_used: steps_used(budget, stack.count, total),
                    });
                }
            };
        }

        if hook.on_pc(pc) {
            return Ok(StepOutcome::Paused {
                regs: Registers {
                    pc,
                    call: *call,
                    stack_depth: (stack.count & (STEP - 1)) as usize,
                    calls,
                },
                steps_used: steps_used(budget, stack.count, 0),
            });
        }
        let op = *sure!(program.code.get(pc));
        next = pc + 1;
        // One for each instruction. Those that cost more take the rest themselves.
        if stack.take_steps(1).is_none() {
            hook.undo_pc(pc);
            return Ok(StepOutcome::BudgetExhausted {
                regs: Registers {
                    pc,
                    call: *call,
                    stack_depth: (stack.count & (STEP - 1)) as usize,
                    calls,
                },
                steps_used: steps_used(budget, stack.count, 1),
            });
        }

        match op {
            Op::Ret => {
                if calls == 0 {
                    return Ok(StepOutcome::Done {
                        steps_used: steps_used(budget, stack.count, 0),
                    });
                }
                calls -= 1;
                let caller = sure!(callers.get(calls));
                (next, *call) = (caller.pc as usize, caller.call);
            }
            Op::Jump { to } => next = to as usize,
            Op::JumpF { to } => {
                if stack.pop() == 0 {
                    next = to as usize;
                }
            }
            Op::JumpT { to } => {
                if stack.pop() != 0 {
                    next = to as usize;
                }
            }
            Op::AndJump { to } => {
                if stack.pop() == 0 {
                    stack.push(0);
                    next = to as usize;
                }
            }
            Op::OrJump { to } => {
                if stack.pop() != 0 {
                    stack.push(1);
                    next = to as usize;
                }
            }
            Op::Case { table } => {
                take_extra_steps!(op);
                let table = sure!(program.cases.get(usize::from(table)));
                next = case(table, stack.pop_int());
            }
            Op::Call { function, by } | Op::CallFb { function, by } => {
                let callee = *sure!(entries.get(usize::from(function)));
                *sure!(callers.get_mut(calls)) = Caller {
                    call: *call,
                    pc: next as u32,
                };
                calls += 1;
                call.frame = call.frame.wrapping_add(by);
                call.refs = call.refs_end;
                call.refs_end = call.refs.wrapping_add(callee.refs);
                // Another function may have left an address with less memory behind it here.
                if callee.refs > callee.in_outs {
                    let hidden = call.refs.wrapping_add(callee.in_outs) as usize;
                    sure!(refs.get_mut(hidden..call.refs_end as usize)).fill(0);
                }
                next = callee.start as usize;
                call.this = match op {
                    Op::CallFb { .. } => stack.pop(),
                    _ => 0,
                };
            }
            Op::CallV { family, by } => {
                let tagged = stack.pop();
                match call_v(
                    program,
                    entries,
                    memory.len() as u32,
                    refs,
                    callers,
                    call,
                    &mut calls,
                    frame_end,
                    family,
                    by,
                    tagged,
                    next as u32,
                ) {
                    Ok(start) => next = start,
                    Err(error) => {
                        return Err(VmFault {
                            error,
                            pc: pc as u32,
                            this: call.this as u32,
                            value: 0,
                            task: 0,
                        });
                    }
                }
            }

            Op::PushB { value } => stack.push(u64::from(value)),
            Op::PushI { value } => stack.push_int(i64::from(value)),
            Op::PushF { bits } => stack.push(u64::from(bits)),
            Op::PushI64 { number } | Op::PushD { number } => {
                stack.push(*sure!(program.numbers.get(number as usize)));
            }
            Op::Addr { at } => stack.push(u64::from(at)),
            Op::AddrThis { offset } => {
                if offset == 0 {
                    stack.push(call.this);
                } else {
                    stack.push(u64::from((call.this as u32).wrapping_add(offset)));
                }
            }
            Op::AddrFrame { offset } => stack.push(u64::from(call.frame.wrapping_add(offset))),
            Op::Offset { offset } => {
                let address = stack.pop_address();
                stack.push(u64::from(address.wrapping_add(offset)));
            }
            Op::Index { table } => {
                let table = sure!(program.indexes.get(usize::from(table)));
                let index = stack.pop_int();
                let address = stack.pop_address();
                // An index below `low` becomes a number that is far above `count`.
                let element = index.wrapping_sub(i64::from(table.low)) as u64;
                if element >= u64::from(table.count) {
                    stop!(IndexOutOfBounds, index);
                }
                let offset = (element as u32).wrapping_mul(table.stride);
                stack.push(u64::from(address.wrapping_add(offset)));
            }
            Op::RefGet { slot } => {
                let place = call.refs as usize + usize::from(slot);
                stack.push(*sure!(refs.get(place)));
            }
            Op::RefSet { slot } => {
                let place = call.refs as usize + usize::from(slot);
                *sure!(refs.get_mut(place)) = stack.pop();
            }
            Op::RefArg { slot } => {
                let place = call.refs_end as usize + usize::from(slot);
                *sure!(refs.get_mut(place)) = stack.pop();
            }
            Op::AsBlock { block } => {
                let raw = stack.pop_address();
                stack.push(link(raw, block));
            }
            Op::ToRef | Op::Deref { .. } | Op::Cast { .. } => {
                let value = stack.pop();
                match with_link(program, op, value) {
                    Ok(value) => stack.push(value),
                    Err(error) => {
                        return Err(VmFault {
                            error,
                            pc: pc as u32,
                            this: call.this as u32,
                            value: 0,
                            task: 0,
                        });
                    }
                }
            }
            Op::Drop => {
                stack.pop();
            }

            Op::Load { ty, at } => stack.push(sure!(load(memory, ty, at))),
            Op::LoadThis { ty, offset } => {
                stack.push(sure!(load(
                    memory,
                    ty,
                    (call.this as u32).wrapping_add(offset)
                )));
            }
            Op::LoadFrame { ty, offset } => {
                stack.push(sure!(load(memory, ty, call.frame.wrapping_add(offset))));
            }
            Op::LoadAt { ty } => {
                let at = stack.pop_address();
                stack.push(sure!(load(memory, ty, at)));
            }
            Op::Store { ty, at } => sure!(store(memory, ty, at, stack.pop())),
            Op::StoreThis { ty, offset } => {
                sure!(store(
                    memory,
                    ty,
                    (call.this as u32).wrapping_add(offset),
                    stack.pop()
                ));
            }
            Op::StoreFrame { ty, offset } => {
                sure!(store(
                    memory,
                    ty,
                    call.frame.wrapping_add(offset),
                    stack.pop()
                ));
            }
            Op::StoreAt { ty } => {
                let at = stack.pop_address();
                sure!(store(memory, ty, at, stack.pop()));
            }
            Op::Copy { len } => {
                take_extra_steps!(op);
                let target = stack.pop_address();
                let source = stack.pop_address();
                sure!(copy(memory, source, target, len));
            }
            Op::Zero { len } => {
                take_extra_steps!(op);
                let target = memory.get_mut(stack.pop_address() as usize..);
                sure!(target.and_then(|rest| rest.get_mut(..len as usize))).fill(0);
            }

            Op::Add { ty } => {
                let (b, a) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::wrap(a.wrapping_add(b), ty));
            }
            Op::Sub { ty } => {
                let (b, a) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::wrap(a.wrapping_sub(b), ty));
            }
            Op::Mul { ty } => {
                let (b, a) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::wrap(a.wrapping_mul(b), ty));
            }
            Op::Div { ty } => {
                let (b, a) = (stack.pop_int(), stack.pop_int());
                match int::div(a, b, ty) {
                    Some(value) => stack.push_int(value),
                    None => stop!(DivisionByZero, 0),
                }
            }
            Op::Mod { ty } => {
                let (b, a) = (stack.pop_int(), stack.pop_int());
                match int::rem(a, b, ty) {
                    Some(value) => stack.push_int(value),
                    None => stop!(DivisionByZero, 0),
                }
            }
            Op::Neg { ty } => {
                let v = stack.pop_int();
                stack.push_int(int::wrap(v.wrapping_neg(), ty));
            }
            Op::Abs { ty } => {
                let v = stack.pop_int();
                stack.push_int(int::abs(v, ty));
            }
            Op::Wrap { ty } => {
                let v = stack.pop_int();
                stack.push_int(int::wrap(v, ty));
            }
            Op::CmpI { cmp, unsigned } => {
                let (b, a) = (stack.pop_int(), stack.pop_int());
                stack.push(u64::from(int::compare(cmp, a, b, unsigned)));
            }
            Op::MinI { unsigned } => {
                let (b, a) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::min(a, b, unsigned));
            }
            Op::MaxI { unsigned } => {
                let (b, a) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::max(a, b, unsigned));
            }
            Op::LimitI { unsigned } => {
                let (high, v, low) = (stack.pop_int(), stack.pop_int(), stack.pop_int());
                let v = int::max(v, low, unsigned);
                stack.push_int(int::min(v, high, unsigned));
            }

            Op::NotB => {
                let v = stack.pop();
                stack.push(v ^ 1);
            }
            Op::AndB | Op::AndI => {
                let (b, a) = (stack.pop(), stack.pop());
                stack.push(a & b);
            }
            Op::OrB | Op::OrI => {
                let (b, a) = (stack.pop(), stack.pop());
                stack.push(a | b);
            }
            Op::XorB | Op::XorI => {
                let (b, a) = (stack.pop(), stack.pop());
                stack.push(a ^ b);
            }
            Op::NotI { ty } => {
                let v = stack.pop_int();
                stack.push_int(int::wrap(!v, ty));
            }
            Op::Shl { ty } => {
                let (n, v) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::shl(v, n, ty));
            }
            Op::Shr { ty } => {
                let (n, v) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::shr(v, n, ty));
            }
            Op::Rol { ty } => {
                let (n, v) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::rol(v, n, ty));
            }
            Op::Ror { ty } => {
                let (n, v) = (stack.pop_int(), stack.pop_int());
                stack.push_int(int::ror(v, n, ty));
            }
            Op::BitGet { bit } => {
                let v = stack.pop();
                stack.push(v >> (bit % 64) & 1);
            }
            Op::BitSet { bit } => {
                let (old, on) = (stack.pop(), stack.pop());
                let bit = bit % 64;
                stack.push(old & !(1 << bit) | on << bit);
            }
            Op::BToI => {}
            Op::IToB => {
                let v = stack.pop();
                stack.push(u64::from(v != 0));
            }

            Op::Select => {
                let (when_true, when_false) = (stack.pop(), stack.pop());
                let chosen = stack.pop() != 0;
                stack.push(if chosen { when_true } else { when_false });
            }
            Op::Mux { inputs } => {
                let first = stack.count.wrapping_sub(inputs.into());
                let k = *stack.place(first.wrapping_sub(1)) as i64;
                let k = k.clamp(0, i64::from(inputs.max(1)) - 1);
                let value = *stack.place(first.wrapping_add(k));
                stack.count = first.wrapping_sub(1);
                stack.push(value);
            }
            Op::LoopTest { ty } => {
                let (step, limit, i) = (stack.pop_int(), stack.pop_int(), stack.pop_int());
                match int::loop_test(i, limit, step, ty) {
                    Some(go_on) => stack.push(u64::from(go_on)),
                    None => stop!(LoopStepIsZero, 0),
                }
            }
            Op::LoopNext { ty } => {
                let (step, limit, i) = (stack.pop_int(), stack.pop_int(), stack.pop_int());
                let (go_on, i) = int::loop_next(i, limit, step, ty);
                stack.push(u64::from(go_on));
                stack.push_int(i);
            }
            Op::Now => stack.push_int(now_ns),

            Op::Math1F { math } => {
                take_extra_steps!(op);
                let v = stack.pop_f32();
                stack.push_f32(math1_32(math, v));
            }
            Op::Math1D { math } => {
                take_extra_steps!(op);
                let v = stack.pop_f64();
                stack.push_f64(math1_64(math, v));
            }
            Op::Math2F { math } => {
                take_extra_steps!(op);
                let (b, a) = (stack.pop_f32(), stack.pop_f32());
                stack.push_f32(math2_32(math, a, b));
            }
            Op::Math2D { math } => {
                take_extra_steps!(op);
                let (b, a) = (stack.pop_f64(), stack.pop_f64());
                stack.push_f64(math2_64(math, a, b));
            }
            Op::Math3F { math } => {
                let (c, b, a) = (stack.pop_f32(), stack.pop_f32(), stack.pop_f32());
                stack.push_f32(math3_32(math, a, b, c));
            }
            Op::Math3D { math } => {
                let (c, b, a) = (stack.pop_f64(), stack.pop_f64(), stack.pop_f64());
                stack.push_f64(math3_64(math, a, b, c));
            }
            Op::CmpF { cmp } => {
                let (b, a) = (stack.pop_f32(), stack.pop_f32());
                stack.push(u64::from(cmp32(cmp, a, b)));
            }
            Op::CmpD { cmp } => {
                let (b, a) = (stack.pop_f64(), stack.pop_f64());
                stack.push(u64::from(cmp64(cmp, a, b)));
            }

            Op::IToF { unsigned } => {
                let v = stack.pop();
                stack.push_f32(if unsigned { v as f32 } else { v as i64 as f32 });
            }
            Op::IToD { unsigned } => {
                let v = stack.pop();
                stack.push_f64(if unsigned { v as f64 } else { v as i64 as f64 });
            }
            Op::FToD => {
                let v = stack.pop_f32();
                stack.push_f64(f64::from(v));
            }
            Op::DToF => {
                let v = stack.pop_f64();
                stack.push_f32(v as f32);
            }
            Op::FToI { ty } => {
                let v = stack.pop_f32();
                stack.push_int(f32_to_int(v, ty));
            }
            Op::DToI { ty } => {
                let v = stack.pop_f64();
                stack.push_int(f64_to_int(v, ty));
            }
            Op::FTrunc => {
                let v = stack.pop_f32();
                stack.push_int(trunc32(v));
            }
            Op::DTrunc => {
                let v = stack.pop_f64();
                stack.push_int(trunc64(v));
            }

            Op::RunBlock { block } => {
                take_extra_steps!(op);
                let instance = memory.get_mut(stack.pop_address() as usize..);
                blocks::run(block, sure!(instance), now_ns);
            }
            Op::RunAlarm { needs_ack } => {
                take_extra_steps!(op);
                let instance = memory.get_mut(stack.pop_address() as usize..);
                blocks::run_alarm(sure!(instance), now_ns, needs_ack);
            }

            Op::StrCopy { .. }
            | Op::StrCmp { .. }
            | Op::StrLen { .. }
            | Op::StrFind { .. }
            | Op::StrLeft { .. }
            | Op::StrRight { .. }
            | Op::StrMid { .. }
            | Op::StrConcat { .. }
            | Op::StrInsert { .. }
            | Op::StrDelete { .. }
            | Op::StrReplace { .. }
            | Op::IToStr { .. }
            | Op::BToStr { .. }
            | Op::FToStr { .. }
            | Op::DToStr { .. }
            | Op::StrToI { .. }
            | Op::StrToB { .. }
            | Op::StrToF { .. }
            | Op::StrToD { .. } => {
                take_extra_steps!(op);
                stack.count = sure!(text_op(op, stack.places, stack.count, memory));
            }
        }
    }
}
