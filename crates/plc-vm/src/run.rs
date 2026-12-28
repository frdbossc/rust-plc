//! Runs the instructions of one scan.
//!
//! The verifier has proven the types on the stack and every address, so nothing here checks a
//! type. An address, a table number or a jump is still looked up with `get`, because the
//! alternative is a panic. When a lookup finds nothing, the program stops with F0005.

use super::fault::{VmError, VmFault};
use super::memory::{MAX_CALLS, STACK_PLACES};
use super::num::{
    cmp32, cmp64, f32_to_int, f64_to_int, math1_32, math1_64, math2_32, math2_64, math3_32,
    math3_64, trunc32, trunc64,
};
use super::text::{self, Buffer, Text};
use super::{blocks, int, CaseTable, MemType, Op, Program};

/// What `RET` goes back to.
#[derive(Copy, Clone, Default)]
pub(super) struct Caller {
    pc: usize,
    this: u32,
}

/// Receives each instruction address that executes during a scan.
pub(super) trait Hook {
    fn on_pc(&mut self, pc: usize);
}

/// Default hook for normal scans. Compiles away completely.
pub(super) struct NoHook;

impl Hook for NoHook {
    #[inline(always)]
    fn on_pc(&mut self, _: usize) {}
}

/// Marks each executed instruction address in a caller-provided slice.
pub(super) struct PcRecorder<'a>(pub &'a mut [bool]);

impl Hook for PcRecorder<'_> {
    #[inline(always)]
    fn on_pc(&mut self, pc: usize) {
        if let Some(slot) = self.0.get_mut(pc) {
            *slot = true;
        }
    }
}

/// Everything that a scan changes, except the program time.
pub(super) struct Parts<'a> {
    pub memory: &'a mut [u8],
    pub refs: &'a mut [u32],
    pub stack: &'a mut [u64; STACK_PLACES],
    pub callers: &'a mut [Caller; MAX_CALLS],
}

/// Values without their types: a BOOL is 0 or 1, an integer has 64 bits, a REAL has its bits in
/// the low half.
struct Stack<'a> {
    places: &'a mut [u64; STACK_PLACES],
    /// Values on the stack. Only its low bits count, which saves a check for each access.
    len: usize,
}

impl Stack<'_> {
    #[inline(always)]
    fn push(&mut self, value: u64) {
        self.places[self.len % STACK_PLACES] = value;
        self.len = self.len.wrapping_add(1);
    }

    #[inline(always)]
    fn pop(&mut self) -> u64 {
        self.len = self.len.wrapping_sub(1);
        self.places[self.len % STACK_PLACES]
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

    /// The addresses on the stack have 32 bits.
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

/// Everything about strings. It stands apart, so that its buffer and the copy of the length of
/// the stack don't slow down the other instructions. Gives the new length.
#[inline(never)]
fn text_op(
    op: Op,
    places: &mut [u64; STACK_PLACES],
    len: usize,
    memory: &mut [u8],
) -> Option<usize> {
    let mut stack = Stack { places, len };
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
    Some(stack.len)
}

/// Runs the PROGRAM once.
pub(super) fn run(program: &Program, parts: Parts<'_>, now_ns: i64) -> Result<(), VmFault> {
    run_with_hook(program, parts, now_ns, &mut NoHook)
}

/// Runs the PROGRAM once, notifying `hook` of every executed instruction.
pub(super) fn run_with_hook<H: Hook>(
    program: &Program,
    parts: Parts<'_>,
    now_ns: i64,
    hook: &mut H,
) -> Result<(), VmFault> {
    let Parts {
        memory,
        refs,
        stack: places,
        callers,
    } = parts;
    let mut stack = Stack { places, len: 0 };
    let mut calls = 0;
    let mut steps = program.steps_per_scan;
    let mut this = 0;
    let mut next = program.functions.last().map_or(0, |f| f.start as usize);

    loop {
        let pc = next;
        macro_rules! stop {
            ($error:ident, $value:expr) => {
                return Err(VmFault {
                    error: VmError::$error,
                    pc: pc as u32,
                    this,
                    value: $value,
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
        macro_rules! take_steps {
            ($count:expr) => {
                match steps.checked_sub($count) {
                    Some(left) => steps = left,
                    None => stop!(TooManySteps, 0),
                }
            };
        }

        let op = *sure!(program.code.get(pc));
        next = pc + 1;
        // One for each instruction. Those that cost more take the rest themselves.
        take_steps!(1);
        hook.on_pc(pc);

        match op {
            Op::Ret => {
                if calls == 0 {
                    return Ok(());
                }
                calls -= 1;
                let caller = sure!(callers.get(calls));
                (next, this) = (caller.pc, caller.this);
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
                take_steps!(op.steps() - 1);
                let table = sure!(program.cases.get(usize::from(table)));
                next = case(table, stack.pop_int());
            }
            Op::Call { function } | Op::CallFb { function } => {
                let callee = sure!(program.functions.get(usize::from(function)));
                *sure!(callers.get_mut(calls)) = Caller { pc: next, this };
                calls += 1;
                next = callee.start as usize;
                this = match op {
                    Op::CallFb { .. } => stack.pop_address(),
                    _ => 0,
                };
            }

            Op::PushB { value } => stack.push(u64::from(value)),
            Op::PushI { value } => stack.push_int(i64::from(value)),
            Op::PushF { bits } => stack.push(u64::from(bits)),
            Op::PushI64 { number } | Op::PushD { number } => {
                stack.push(*sure!(program.numbers.get(number as usize)));
            }
            Op::Addr { at } => stack.push(u64::from(at)),
            Op::AddrThis { offset } => stack.push(u64::from(this.wrapping_add(offset))),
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
                stack.push(u64::from(*sure!(refs.get(usize::from(slot)))));
            }
            Op::RefSet { slot } => {
                *sure!(refs.get_mut(usize::from(slot))) = stack.pop_address();
            }
            Op::Drop => {
                stack.pop();
            }

            Op::Load { ty, at } => stack.push(sure!(load(memory, ty, at))),
            Op::LoadThis { ty, offset } => {
                stack.push(sure!(load(memory, ty, this.wrapping_add(offset))));
            }
            Op::LoadAt { ty } => {
                let at = stack.pop_address();
                stack.push(sure!(load(memory, ty, at)));
            }
            Op::Store { ty, at } => sure!(store(memory, ty, at, stack.pop())),
            Op::StoreThis { ty, offset } => {
                sure!(store(memory, ty, this.wrapping_add(offset), stack.pop()));
            }
            Op::StoreAt { ty } => {
                let at = stack.pop_address();
                sure!(store(memory, ty, at, stack.pop()));
            }
            Op::Copy { len } => {
                take_steps!(op.steps() - 1);
                let target = stack.pop_address();
                let source = stack.pop_address();
                sure!(copy(memory, source, target, len));
            }
            Op::Zero { len } => {
                take_steps!(op.steps() - 1);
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
                let first = stack.len.wrapping_sub(usize::from(inputs));
                let k = stack.places[first.wrapping_sub(1) % STACK_PLACES] as i64;
                let k = k.clamp(0, i64::from(inputs.max(1)) - 1) as usize;
                let value = stack.places[first.wrapping_add(k) % STACK_PLACES];
                stack.len = first.wrapping_sub(1);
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
                take_steps!(op.steps() - 1);
                let v = stack.pop_f32();
                stack.push_f32(math1_32(math, v));
            }
            Op::Math1D { math } => {
                take_steps!(op.steps() - 1);
                let v = stack.pop_f64();
                stack.push_f64(math1_64(math, v));
            }
            Op::Math2F { math } => {
                take_steps!(op.steps() - 1);
                let (b, a) = (stack.pop_f32(), stack.pop_f32());
                stack.push_f32(math2_32(math, a, b));
            }
            Op::Math2D { math } => {
                take_steps!(op.steps() - 1);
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
                take_steps!(op.steps() - 1);
                let instance = memory.get_mut(stack.pop_address() as usize..);
                blocks::run(block, sure!(instance), now_ns);
            }
            Op::RunAlarm { needs_ack } => {
                take_steps!(op.steps() - 1);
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
                take_steps!(op.steps() - 1);
                stack.len = sure!(text_op(op, stack.places, stack.len, memory));
            }
        }
    }
}
