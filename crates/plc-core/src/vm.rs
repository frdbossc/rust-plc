//! Deterministic, `#![no_std]`, zero-allocation Hybrid PLC Logic VM.
//!
//! Runs bounded bytecode (`max_steps_per_scan`) for machine sequences, interlocks,
//! and glue logic while delegating heavy real-time primitives (`TON`, `TOF`,
//! `R_TRIG`, `F_TRIG`, anti-windup `PID`) to compiled native Rust function blocks.
//!
//! - Zero heap allocations (`Copy` bytecode image for wait-free `TripleBuffer` hot-reload)
//! - Bounded execution (infinite loops trip `VmError::StepBudgetExceeded` safely)
//! - Zero panics (checked stack, bounds, and safe divide-by-zero)

use crate::fb::{FTrig, Pid, PidConfig, RTrig, Tof, Ton};
use crate::types::ProcessImage;

pub const MAX_VM_OPS: usize = 512;
pub const MAX_VM_STACK: usize = 64;
pub const MAX_VM_BOOLS: usize = 64;
pub const MAX_VM_INTS: usize = 64;
pub const MAX_VM_REALS: usize = 32;
pub const MAX_VM_TONS: usize = 16;
pub const MAX_VM_TOFS: usize = 8;
pub const MAX_VM_RTRIGS: usize = 16;
pub const MAX_VM_FTRIGS: usize = 8;
pub const MAX_VM_PIDS: usize = 4;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VmError {
    ProgramTooLarge,
    InvalidJumpTarget(u16),
    InvalidIndex,
    StackOverflow,
    StackUnderflow,
    TypeMismatch,
    StepBudgetExceeded,
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Real(f64),
}

impl Default for Value {
    fn default() -> Self {
        Self::Int(0)
    }
}

/// Compact bytecode instruction executed by the deterministic PLC VM.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Op {
    Nop,
    Halt,

    // Constants
    PushBool(bool),
    PushInt(i32),
    PushReal(f64),

    // Process Image I/O
    LoadDi {
        byte: u8,
        bit: u8,
    },
    LoadDq {
        byte: u8,
        bit: u8,
    },
    StoreDq {
        byte: u8,
        bit: u8,
    },
    LoadAi {
        ch: u8,
    },
    StoreAq {
        ch: u8,
    },
    LoadEncPos {
        ch: u8,
    },

    // Retentive / Internal VM memory
    LoadBool(u8),
    StoreBool(u8),
    LoadInt(u8),
    StoreInt(u8),
    LoadReal(u8),
    StoreReal(u8),

    // Boolean logic
    Not,
    And,
    Or,
    Xor,

    // Arithmetic (safe div-by-zero -> 0)
    AddInt,
    SubInt,
    MulInt,
    DivInt,
    AddReal,
    SubReal,
    MulReal,
    DivReal,
    IntToReal,
    RealToInt,

    // Comparisons (produce Bool)
    EqInt,
    NeInt,
    LtInt,
    LeInt,
    GtInt,
    GeInt,
    LtReal,
    GtReal,

    // Control flow
    Jump(u16),
    JumpIfFalse(u16),

    // Native Rust Function Blocks (Hybrid architecture)
    CallTon {
        id: u8,
        pt_ms: u32,
    },
    CallTof {
        id: u8,
        pt_ms: u32,
    },
    CallRTrig {
        id: u8,
    },
    CallFTrig {
        id: u8,
    },
    CallPid {
        id: u8,
        kp: f32,
        ki: f32,
        kd: f32,
        out_min: f32,
        out_max: f32,
    },
}

/// Fixed-size, `Copy` compiled bytecode program safe to hot-reload via `TripleBuffer`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VmProgram {
    pub revision: u32,
    pub crc32: u32,
    pub len: usize,
    pub max_steps_per_scan: u32,
    pub code: [Op; MAX_VM_OPS],
}

impl Default for VmProgram {
    fn default() -> Self {
        Self::empty()
    }
}

impl VmProgram {
    pub const fn empty() -> Self {
        Self {
            revision: 0,
            crc32: 0,
            len: 0,
            max_steps_per_scan: 2_048,
            code: [Op::Halt; MAX_VM_OPS],
        }
    }

    pub fn push(&mut self, op: Op) -> Result<u16, VmError> {
        if self.len >= MAX_VM_OPS {
            return Err(VmError::ProgramTooLarge);
        }
        let idx = self.len as u16;
        self.code[self.len] = op;
        self.len += 1;
        Ok(idx)
    }

    /// Static bytecode verifier run BEFORE handing a program to the RT thread.
    pub fn verify(&self) -> Result<(), VmError> {
        if self.len > MAX_VM_OPS {
            return Err(VmError::ProgramTooLarge);
        }
        for i in 0..self.len {
            match self.code[i] {
                Op::Jump(t) | Op::JumpIfFalse(t) if usize::from(t) > self.len => {
                    return Err(VmError::InvalidJumpTarget(t));
                }
                Op::LoadBool(n) | Op::StoreBool(n) if usize::from(n) >= MAX_VM_BOOLS => {
                    return Err(VmError::InvalidIndex);
                }
                Op::LoadInt(n) | Op::StoreInt(n) if usize::from(n) >= MAX_VM_INTS => {
                    return Err(VmError::InvalidIndex);
                }
                Op::LoadReal(n) | Op::StoreReal(n) if usize::from(n) >= MAX_VM_REALS => {
                    return Err(VmError::InvalidIndex);
                }
                Op::CallTon { id, .. } if usize::from(id) >= MAX_VM_TONS => {
                    return Err(VmError::InvalidIndex);
                }
                Op::CallTof { id, .. } if usize::from(id) >= MAX_VM_TOFS => {
                    return Err(VmError::InvalidIndex);
                }
                Op::CallRTrig { id } if usize::from(id) >= MAX_VM_RTRIGS => {
                    return Err(VmError::InvalidIndex);
                }
                Op::CallFTrig { id } if usize::from(id) >= MAX_VM_FTRIGS => {
                    return Err(VmError::InvalidIndex);
                }
                Op::CallPid { id, .. } if usize::from(id) >= MAX_VM_PIDS => {
                    return Err(VmError::InvalidIndex);
                }
                _ => {}
            }
        }
        Ok(())
    }
}

/// Persistent VM memory & native Function Block instances (preserved across hot-reloads).
#[derive(Copy, Clone, Debug)]
pub struct VmState {
    pub bools: [bool; MAX_VM_BOOLS],
    pub ints: [i32; MAX_VM_INTS],
    pub reals: [f64; MAX_VM_REALS],
    pub tons: [Ton; MAX_VM_TONS],
    pub tofs: [Tof; MAX_VM_TOFS],
    pub rtrigs: [RTrig; MAX_VM_RTRIGS],
    pub ftrigs: [FTrig; MAX_VM_FTRIGS],
    pub pids: [Pid; MAX_VM_PIDS],
    pub last_steps_executed: u32,
}

impl Default for VmState {
    fn default() -> Self {
        Self::new()
    }
}

impl VmState {
    pub const fn new() -> Self {
        Self {
            bools: [false; MAX_VM_BOOLS],
            ints: [0; MAX_VM_INTS],
            reals: [0.0; MAX_VM_REALS],
            tons: [Ton::new(0); MAX_VM_TONS],
            tofs: [Tof::new(0); MAX_VM_TOFS],
            rtrigs: [RTrig::new(); MAX_VM_RTRIGS],
            ftrigs: [FTrig::new(); MAX_VM_FTRIGS],
            pids: [Pid::new(PidConfig {
                kp: 1.0,
                ki: 0.0,
                kd: 0.0,
                out_min: 0.0,
                out_max: 100.0,
            }); MAX_VM_PIDS],
            last_steps_executed: 0,
        }
    }

    /// Executes one deterministic scan of `prog` against `io` with hard step budget.
    pub fn execute<
        const DI: usize,
        const DO: usize,
        const AI: usize,
        const AO: usize,
        const AXES: usize,
    >(
        &mut self,
        prog: &VmProgram,
        period_ns: u64,
        io: &mut ProcessImage<DI, DO, AI, AO, AXES>,
    ) -> Result<(), VmError> {
        let mut stack = [Value::Int(0); MAX_VM_STACK];
        let mut sp: usize = 0;
        let mut pc: usize = 0;
        let mut steps: u32 = 0;
        let budget = prog.max_steps_per_scan.max(1);
        let dt_secs = period_ns as f64 / 1_000_000_000.0;

        let push =
            |stack: &mut [Value; MAX_VM_STACK], sp: &mut usize, v: Value| -> Result<(), VmError> {
                if *sp >= MAX_VM_STACK {
                    return Err(VmError::StackOverflow);
                }
                stack[*sp] = v;
                *sp += 1;
                Ok(())
            };
        let pop = |stack: &[Value; MAX_VM_STACK], sp: &mut usize| -> Result<Value, VmError> {
            if *sp == 0 {
                return Err(VmError::StackUnderflow);
            }
            *sp -= 1;
            Ok(stack[*sp])
        };

        while pc < prog.len {
            steps = steps.saturating_add(1);
            if steps > budget {
                self.last_steps_executed = steps;
                return Err(VmError::StepBudgetExceeded);
            }
            let op = prog.code[pc];
            pc += 1;

            match op {
                Op::Nop => {}
                Op::Halt => break,
                Op::PushBool(v) => push(&mut stack, &mut sp, Value::Bool(v))?,
                Op::PushInt(v) => push(&mut stack, &mut sp, Value::Int(v))?,
                Op::PushReal(v) => push(&mut stack, &mut sp, Value::Real(v))?,

                Op::LoadDi { byte, bit } => {
                    push(
                        &mut stack,
                        &mut sp,
                        Value::Bool(io.di.get(usize::from(byte), bit)),
                    )?;
                }
                Op::LoadDq { byte, bit } => {
                    push(
                        &mut stack,
                        &mut sp,
                        Value::Bool(io.dq.get(usize::from(byte), bit)),
                    )?;
                }
                Op::StoreDq { byte, bit } => {
                    let b = as_bool(pop(&stack, &mut sp)?)?;
                    io.dq.set(usize::from(byte), bit, b);
                }
                Op::LoadAi { ch } => {
                    let v = io.ai.get(usize::from(ch)).copied().unwrap_or(0);
                    push(&mut stack, &mut sp, Value::Int(v))?;
                }
                Op::StoreAq { ch } => {
                    let v = as_int(pop(&stack, &mut sp)?)?;
                    if let Some(dst) = io.aq.get_mut(usize::from(ch)) {
                        *dst = v;
                    }
                }
                Op::LoadEncPos { ch } => {
                    let v = io
                        .encoders_in
                        .get(usize::from(ch))
                        .map(|e| e.position)
                        .unwrap_or(0);
                    push(&mut stack, &mut sp, Value::Int(v))?;
                }

                Op::LoadBool(i) => {
                    push(&mut stack, &mut sp, Value::Bool(self.bools[usize::from(i)]))?
                }
                Op::StoreBool(i) => self.bools[usize::from(i)] = as_bool(pop(&stack, &mut sp)?)?,
                Op::LoadInt(i) => push(&mut stack, &mut sp, Value::Int(self.ints[usize::from(i)]))?,
                Op::StoreInt(i) => self.ints[usize::from(i)] = as_int(pop(&stack, &mut sp)?)?,
                Op::LoadReal(i) => {
                    push(&mut stack, &mut sp, Value::Real(self.reals[usize::from(i)]))?
                }
                Op::StoreReal(i) => self.reals[usize::from(i)] = as_real(pop(&stack, &mut sp)?)?,

                Op::Not => {
                    let a = as_bool(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(!a))?;
                }
                Op::And => {
                    let b = as_bool(pop(&stack, &mut sp)?)?;
                    let a = as_bool(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a && b))?;
                }
                Op::Or => {
                    let b = as_bool(pop(&stack, &mut sp)?)?;
                    let a = as_bool(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a || b))?;
                }
                Op::Xor => {
                    let b = as_bool(pop(&stack, &mut sp)?)?;
                    let a = as_bool(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a ^ b))?;
                }

                Op::AddInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Int(a.saturating_add(b)))?;
                }
                Op::SubInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Int(a.saturating_sub(b)))?;
                }
                Op::MulInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Int(a.saturating_mul(b)))?;
                }
                Op::DivInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(
                        &mut stack,
                        &mut sp,
                        Value::Int(if b == 0 { 0 } else { a / b }),
                    )?;
                }
                Op::AddReal => {
                    let b = as_real(pop(&stack, &mut sp)?)?;
                    let a = as_real(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Real(a + b))?;
                }
                Op::SubReal => {
                    let b = as_real(pop(&stack, &mut sp)?)?;
                    let a = as_real(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Real(a - b))?;
                }
                Op::MulReal => {
                    let b = as_real(pop(&stack, &mut sp)?)?;
                    let a = as_real(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Real(a * b))?;
                }
                Op::DivReal => {
                    let b = as_real(pop(&stack, &mut sp)?)?;
                    let a = as_real(pop(&stack, &mut sp)?)?;
                    push(
                        &mut stack,
                        &mut sp,
                        Value::Real(if b == 0.0 { 0.0 } else { a / b }),
                    )?;
                }
                Op::IntToReal => {
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Real(f64::from(a)))?;
                }
                Op::RealToInt => {
                    let a = as_real(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Int(a as i32))?;
                }

                Op::EqInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a == b))?;
                }
                Op::NeInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a != b))?;
                }
                Op::LtInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a < b))?;
                }
                Op::LeInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a <= b))?;
                }
                Op::GtInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a > b))?;
                }
                Op::GeInt => {
                    let b = as_int(pop(&stack, &mut sp)?)?;
                    let a = as_int(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a >= b))?;
                }
                Op::LtReal => {
                    let b = as_real(pop(&stack, &mut sp)?)?;
                    let a = as_real(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a < b))?;
                }
                Op::GtReal => {
                    let b = as_real(pop(&stack, &mut sp)?)?;
                    let a = as_real(pop(&stack, &mut sp)?)?;
                    push(&mut stack, &mut sp, Value::Bool(a > b))?;
                }

                Op::Jump(target) => pc = usize::from(target),
                Op::JumpIfFalse(target) => {
                    if !as_bool(pop(&stack, &mut sp)?)? {
                        pc = usize::from(target);
                    }
                }

                Op::CallTon { id, pt_ms } => {
                    let input = as_bool(pop(&stack, &mut sp)?)?;
                    let t = &mut self.tons[usize::from(id)];
                    t.pt_ns = u64::from(pt_ms).saturating_mul(1_000_000);
                    let q = t.update(input, period_ns);
                    push(&mut stack, &mut sp, Value::Bool(q))?;
                }
                Op::CallTof { id, pt_ms } => {
                    let input = as_bool(pop(&stack, &mut sp)?)?;
                    let t = &mut self.tofs[usize::from(id)];
                    t.pt_ns = u64::from(pt_ms).saturating_mul(1_000_000);
                    let q = t.update(input, period_ns);
                    push(&mut stack, &mut sp, Value::Bool(q))?;
                }
                Op::CallRTrig { id } => {
                    let clk = as_bool(pop(&stack, &mut sp)?)?;
                    let q = self.rtrigs[usize::from(id)].update(clk);
                    push(&mut stack, &mut sp, Value::Bool(q))?;
                }
                Op::CallFTrig { id } => {
                    let clk = as_bool(pop(&stack, &mut sp)?)?;
                    let q = self.ftrigs[usize::from(id)].update(clk);
                    push(&mut stack, &mut sp, Value::Bool(q))?;
                }
                Op::CallPid {
                    id,
                    kp,
                    ki,
                    kd,
                    out_min,
                    out_max,
                } => {
                    let pv = as_real(pop(&stack, &mut sp)?)?;
                    let sp_val = as_real(pop(&stack, &mut sp)?)?;
                    let pid = &mut self.pids[usize::from(id)];
                    pid.cfg.kp = f64::from(kp);
                    pid.cfg.ki = f64::from(ki);
                    pid.cfg.kd = f64::from(kd);
                    pid.cfg.out_min = f64::from(out_min);
                    pid.cfg.out_max = f64::from(out_max);
                    let cv = pid.update(sp_val, pv, dt_secs);
                    push(&mut stack, &mut sp, Value::Real(cv))?;
                }
            }
        }

        self.last_steps_executed = steps;
        Ok(())
    }
}

#[inline]
fn as_bool(v: Value) -> Result<bool, VmError> {
    match v {
        Value::Bool(b) => Ok(b),
        _ => Err(VmError::TypeMismatch),
    }
}

#[inline]
fn as_int(v: Value) -> Result<i32, VmError> {
    match v {
        Value::Int(i) => Ok(i),
        Value::Real(r) => Ok(r as i32),
        Value::Bool(b) => Ok(i32::from(b)),
    }
}

#[inline]
fn as_real(v: Value) -> Result<f64, VmError> {
    match v {
        Value::Real(r) => Ok(r),
        Value::Int(i) => Ok(f64::from(i)),
        Value::Bool(b) => Ok(if b { 1.0 } else { 0.0 }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vm_catches_infinite_loop_with_step_budget() {
        let mut prog = VmProgram::empty();
        prog.max_steps_per_scan = 32;
        prog.push(Op::Jump(0)).unwrap();
        assert!(prog.verify().is_ok());

        let mut state = VmState::new();
        let mut io = ProcessImage::<1, 1, 1, 1, 1>::new();
        assert_eq!(
            state.execute(&prog, 1_000_000, &mut io),
            Err(VmError::StepBudgetExceeded)
        );
    }

    #[test]
    fn vm_verifier_rejects_invalid_jump_and_index() {
        let mut prog = VmProgram::empty();
        prog.push(Op::Jump(99)).unwrap();
        assert_eq!(prog.verify(), Err(VmError::InvalidJumpTarget(99)));

        let mut prog2 = VmProgram::empty();
        prog2.push(Op::LoadBool(200)).unwrap();
        assert_eq!(prog2.verify(), Err(VmError::InvalidIndex));
    }
}
