use plc_core::{FTrig, Pid, PidConfig, ProcessImage, RTrig, Tof, Ton};

use crate::{
    Op, Value, VarType, VmError, VmFault, VmProgram, AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES,
    MAX_VM_BOOLS, MAX_VM_FTRIGS, MAX_VM_INTS, MAX_VM_PIDS, MAX_VM_REALS, MAX_VM_RTRIGS,
    MAX_VM_STACK, MAX_VM_TOFS, MAX_VM_TONS,
};

/// The values a program can hold, small enough to publish from the scan.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct VarImage {
    pub bools: [bool; MAX_VM_BOOLS],
    pub ints: [i32; MAX_VM_INTS],
    pub reals: [f64; MAX_VM_REALS],
}

impl Default for VarImage {
    fn default() -> Self {
        Self::new()
    }
}

impl VarImage {
    pub const fn new() -> Self {
        Self {
            bools: [false; MAX_VM_BOOLS],
            ints: [0; MAX_VM_INTS],
            reals: [0.0; MAX_VM_REALS],
        }
    }

    /// `None` when the index doesn't exist.
    pub fn read(&self, ty: VarType, index: u8) -> Option<Value> {
        let i = usize::from(index);
        match ty {
            VarType::Bool => self.bools.get(i).copied().map(Value::Bool),
            VarType::Int => self.ints.get(i).copied().map(Value::Int),
            VarType::Real => self.reals.get(i).copied().map(Value::Real),
        }
    }

    fn write(&mut self, ty: VarType, index: u8, value: Value) -> Result<(), VmError> {
        let i = usize::from(index);
        match (ty, value) {
            (VarType::Bool, Value::Bool(v)) => *slot(&mut self.bools, i)? = v,
            (VarType::Int, Value::Int(v)) => *slot(&mut self.ints, i)? = v,
            (VarType::Real, Value::Real(v)) => *slot(&mut self.reals, i)? = v,
            _ => return Err(VmError::TypeMismatch),
        }
        Ok(())
    }
}

/// Memory of a running program: variables, timers, edges and PIDs. It stays when the program is
/// replaced, so an online change continues with the same values.
#[derive(Copy, Clone, Debug)]
pub struct VmState {
    vars: VarImage,
    tons: [Ton; MAX_VM_TONS],
    tofs: [Tof; MAX_VM_TOFS],
    rtrigs: [RTrig; MAX_VM_RTRIGS],
    ftrigs: [FTrig; MAX_VM_FTRIGS],
    pids: [Pid; MAX_VM_PIDS],
}

impl Default for VmState {
    fn default() -> Self {
        Self::new()
    }
}

impl VmState {
    pub const fn new() -> Self {
        Self {
            vars: VarImage::new(),
            tons: [Ton::new(0); MAX_VM_TONS],
            tofs: [Tof::new(0); MAX_VM_TOFS],
            rtrigs: [RTrig::new(); MAX_VM_RTRIGS],
            ftrigs: [FTrig::new(); MAX_VM_FTRIGS],
            pids: [Pid::new(PidConfig {
                kp: 0.0,
                ki: 0.0,
                kd: 0.0,
                out_min: 0.0,
                out_max: 0.0,
            }); MAX_VM_PIDS],
        }
    }

    /// A copy of all variables.
    pub fn vars(&self) -> VarImage {
        self.vars
    }

    /// `None` when the index doesn't exist.
    pub fn read(&self, ty: VarType, index: u8) -> Option<Value> {
        self.vars.read(ty, index)
    }

    /// The type of `value` must be `ty`; nothing is converted.
    pub fn write(&mut self, ty: VarType, index: u8, value: Value) -> Result<(), VmError> {
        self.vars.write(ty, index, value)
    }

    /// Runs one scan.
    ///
    /// The program should have passed [`VmProgram::verify`]. Then the only possible error is
    /// `StepBudgetExceeded`. Another program gives an error too, never a panic. After an error,
    /// variables and outputs keep what the program wrote before it stopped; the caller must put
    /// the outputs in a safe state.
    pub fn execute<const AXES: usize>(
        &mut self,
        prog: &VmProgram,
        period_ns: u64,
        io: &mut ProcessImage<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES>,
    ) -> Result<(), VmFault> {
        let mut pc = 0;
        self.run(prog, period_ns, io, &mut pc)
            .map_err(|error| VmFault {
                error,
                pc: u16::try_from(pc).unwrap_or(u16::MAX),
            })
    }

    /// On an error, `pc` is the instruction that failed.
    fn run<const AXES: usize>(
        &mut self,
        prog: &VmProgram,
        period_ns: u64,
        io: &mut ProcessImage<DI_BYTES, DQ_BYTES, AI_CHANNELS, AQ_CHANNELS, AXES>,
        pc: &mut usize,
    ) -> Result<(), VmError> {
        let mut stack = Stack::new();
        let mut steps = 0;

        while *pc < prog.len {
            if steps >= prog.max_steps_per_scan {
                return Err(VmError::StepBudgetExceeded);
            }
            steps += 1;
            let op = *prog.code.get(*pc).ok_or(VmError::ProgramTooLarge)?;
            let mut next = *pc + 1;

            match op {
                Op::Halt => return Ok(()),
                Op::PushBool(v) => stack.push(Value::Bool(v))?,
                Op::PushInt(v) => stack.push(Value::Int(v))?,
                Op::PushReal(v) => stack.push(Value::Real(v))?,

                Op::LoadDi { byte, bit } => {
                    stack.push(Value::Bool(io.di.get(usize::from(byte), bit)))?;
                }
                Op::LoadDq { byte, bit } => {
                    stack.push(Value::Bool(io.dq.get(usize::from(byte), bit)))?;
                }
                Op::StoreDq { byte, bit } => {
                    let v = stack.pop_bool()?;
                    io.dq.set(usize::from(byte), bit, v);
                }
                Op::LoadAi { ch } => stack.push(Value::Int(*channel(&mut io.ai, ch)?))?,
                Op::LoadAq { ch } => stack.push(Value::Int(*channel(&mut io.aq, ch)?))?,
                Op::StoreAq { ch } => *channel(&mut io.aq, ch)? = stack.pop_int()?,
                Op::LoadEncPos { ch } => {
                    stack.push(Value::Int(channel(&mut io.encoders_in, ch)?.position))?;
                }

                Op::LoadBool(i) => self.load(&mut stack, VarType::Bool, i)?,
                Op::LoadInt(i) => self.load(&mut stack, VarType::Int, i)?,
                Op::LoadReal(i) => self.load(&mut stack, VarType::Real, i)?,
                Op::StoreBool(i) => self.vars.write(VarType::Bool, i, stack.pop()?)?,
                Op::StoreInt(i) => self.vars.write(VarType::Int, i, stack.pop()?)?,
                Op::StoreReal(i) => self.vars.write(VarType::Real, i, stack.pop()?)?,

                Op::Not => {
                    let v = stack.pop_bool()?;
                    stack.push(Value::Bool(!v))?;
                }
                Op::And => stack.bools(|a, b| a && b)?,
                Op::Or => stack.bools(|a, b| a || b)?,
                Op::Xor => stack.bools(|a, b| a ^ b)?,

                Op::AddInt => stack.ints(|a, b| Value::Int(a.saturating_add(b)))?,
                Op::SubInt => stack.ints(|a, b| Value::Int(a.saturating_sub(b)))?,
                Op::MulInt => stack.ints(|a, b| Value::Int(a.saturating_mul(b)))?,
                Op::DivInt => stack.ints(|a, b| {
                    Value::Int(match b {
                        0 => 0,
                        _ => a.saturating_div(b),
                    })
                })?,
                Op::NegInt => {
                    let v = stack.pop_int()?;
                    stack.push(Value::Int(v.saturating_neg()))?;
                }
                Op::AddReal => stack.reals(|a, b| Value::Real(a + b))?,
                Op::SubReal => stack.reals(|a, b| Value::Real(a - b))?,
                Op::MulReal => stack.reals(|a, b| Value::Real(a * b))?,
                Op::DivReal => {
                    stack.reals(|a, b| Value::Real(if b == 0.0 { 0.0 } else { a / b }))?;
                }
                Op::NegReal => {
                    let v = stack.pop_real()?;
                    stack.push(Value::Real(-v))?;
                }
                Op::IntToReal => {
                    let v = stack.pop_int()?;
                    stack.push(Value::Real(f64::from(v)))?;
                }
                Op::RealToInt => {
                    let v = stack.pop_real()?;
                    stack.push(Value::Int(real_to_int(v)))?;
                }

                Op::EqInt => stack.ints(|a, b| Value::Bool(a == b))?,
                Op::NeInt => stack.ints(|a, b| Value::Bool(a != b))?,
                Op::LtInt => stack.ints(|a, b| Value::Bool(a < b))?,
                Op::LeInt => stack.ints(|a, b| Value::Bool(a <= b))?,
                Op::GtInt => stack.ints(|a, b| Value::Bool(a > b))?,
                Op::GeInt => stack.ints(|a, b| Value::Bool(a >= b))?,
                Op::EqReal => stack.reals(|a, b| Value::Bool(a == b))?,
                Op::NeReal => stack.reals(|a, b| Value::Bool(a != b))?,
                Op::LtReal => stack.reals(|a, b| Value::Bool(a < b))?,
                Op::LeReal => stack.reals(|a, b| Value::Bool(a <= b))?,
                Op::GtReal => stack.reals(|a, b| Value::Bool(a > b))?,
                Op::GeReal => stack.reals(|a, b| Value::Bool(a >= b))?,

                Op::Jump(target) => next = usize::from(target),
                Op::JumpIfFalse(target) => {
                    if !stack.pop_bool()? {
                        next = usize::from(target);
                    }
                }

                Op::CallTon { id, pt_ms } => {
                    let input = stack.pop_bool()?;
                    let timer = slot(&mut self.tons, usize::from(id))?;
                    timer.pt_ns = u64::from(pt_ms) * 1_000_000;
                    stack.push(Value::Bool(timer.update(input, period_ns)))?;
                }
                Op::CallTof { id, pt_ms } => {
                    let input = stack.pop_bool()?;
                    let timer = slot(&mut self.tofs, usize::from(id))?;
                    timer.pt_ns = u64::from(pt_ms) * 1_000_000;
                    stack.push(Value::Bool(timer.update(input, period_ns)))?;
                }
                Op::CallRTrig { id } => {
                    let clk = stack.pop_bool()?;
                    let edge = slot(&mut self.rtrigs, usize::from(id))?;
                    stack.push(Value::Bool(edge.update(clk)))?;
                }
                Op::CallFTrig { id } => {
                    let clk = stack.pop_bool()?;
                    let edge = slot(&mut self.ftrigs, usize::from(id))?;
                    stack.push(Value::Bool(edge.update(clk)))?;
                }
                Op::CallPid {
                    id,
                    kp,
                    ki,
                    kd,
                    out_min,
                    out_max,
                } => {
                    let pv = stack.pop_real()?;
                    let setpoint = stack.pop_real()?;
                    // `Pid::update` panics on limits that `verify` refuses.
                    op.check_operands(prog.len)?;
                    let pid = slot(&mut self.pids, usize::from(id))?;
                    pid.cfg = PidConfig {
                        kp: f64::from(kp),
                        ki: f64::from(ki),
                        kd: f64::from(kd),
                        out_min: f64::from(out_min),
                        out_max: f64::from(out_max),
                    };
                    let dt_secs = period_ns as f64 / 1_000_000_000.0;
                    stack.push(Value::Real(pid.update(setpoint, pv, dt_secs)))?;
                }
            }
            *pc = next;
        }
        Ok(())
    }

    fn load(&self, stack: &mut Stack, ty: VarType, index: u8) -> Result<(), VmError> {
        stack.push(self.vars.read(ty, index).ok_or(VmError::InvalidIndex)?)
    }
}

fn slot<T>(items: &mut [T], index: usize) -> Result<&mut T, VmError> {
    items.get_mut(index).ok_or(VmError::InvalidIndex)
}

fn channel<T>(items: &mut [T], ch: u8) -> Result<&mut T, VmError> {
    items
        .get_mut(usize::from(ch))
        .ok_or(VmError::InvalidAddress)
}

/// Rounds to the nearest whole number, halves to the even one. Outside the INT range it gives
/// the nearest limit, and 0 for NaN.
fn real_to_int(v: f64) -> i32 {
    // Drops the fraction. Saturates, and gives 0 for NaN.
    let whole = v as i64;
    let rest = v - whole as f64;
    let up = rest > 0.5 || (rest == 0.5 && whole % 2 != 0);
    let down = rest < -0.5 || (rest == -0.5 && whole % 2 != 0);
    whole
        .saturating_add(i64::from(up) - i64::from(down))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

struct Stack {
    values: [Value; MAX_VM_STACK],
    len: usize,
}

impl Stack {
    fn new() -> Self {
        Self {
            values: [Value::Int(0); MAX_VM_STACK],
            len: 0,
        }
    }

    fn push(&mut self, value: Value) -> Result<(), VmError> {
        *self
            .values
            .get_mut(self.len)
            .ok_or(VmError::StackOverflow)? = value;
        self.len += 1;
        Ok(())
    }

    fn pop(&mut self) -> Result<Value, VmError> {
        self.len = self.len.checked_sub(1).ok_or(VmError::StackUnderflow)?;
        self.values
            .get(self.len)
            .copied()
            .ok_or(VmError::StackOverflow)
    }

    fn pop_bool(&mut self) -> Result<bool, VmError> {
        match self.pop()? {
            Value::Bool(v) => Ok(v),
            _ => Err(VmError::TypeMismatch),
        }
    }

    fn pop_int(&mut self) -> Result<i32, VmError> {
        match self.pop()? {
            Value::Int(v) => Ok(v),
            _ => Err(VmError::TypeMismatch),
        }
    }

    fn pop_real(&mut self) -> Result<f64, VmError> {
        match self.pop()? {
            Value::Real(v) => Ok(v),
            _ => Err(VmError::TypeMismatch),
        }
    }

    fn bools(&mut self, f: impl FnOnce(bool, bool) -> bool) -> Result<(), VmError> {
        let b = self.pop_bool()?;
        let a = self.pop_bool()?;
        self.push(Value::Bool(f(a, b)))
    }

    fn ints(&mut self, f: impl FnOnce(i32, i32) -> Value) -> Result<(), VmError> {
        let b = self.pop_int()?;
        let a = self.pop_int()?;
        self.push(f(a, b))
    }

    fn reals(&mut self, f: impl FnOnce(f64, f64) -> Value) -> Result<(), VmError> {
        let b = self.pop_real()?;
        let a = self.pop_real()?;
        self.push(f(a, b))
    }
}

#[cfg(test)]
mod tests {
    use super::real_to_int;

    #[test]
    fn real_to_int_rounds_halves_to_even_and_saturates() {
        for (real, int) in [
            (0.0, 0),
            (0.499_999_999_999_999_94, 0),
            (0.5, 0),
            (-0.5, 0),
            (0.500_000_000_000_000_1, 1),
            (1.5, 2),
            (-1.5, -2),
            (2.5, 2),
            (-2.5, -2),
            (2.7, 3),
            (-2.7, -3),
            (2_147_483_646.5, i32::MAX - 1),
            (2_147_483_647.0, i32::MAX),
            (2_147_483_647.5, i32::MAX),
            (-2_147_483_647.5, i32::MIN),
            (-2_147_483_648.5, i32::MIN),
            (1e300, i32::MAX),
            (-1e300, i32::MIN),
            (f64::INFINITY, i32::MAX),
            (f64::NEG_INFINITY, i32::MIN),
            (f64::NAN, 0),
        ] {
            assert_eq!(real_to_int(real), int, "{real}");
        }
    }

    #[test]
    fn real_to_int_matches_the_standard_library() {
        for i in -4_000..4_000 {
            let v = f64::from(i) / 8.0;
            assert_eq!(real_to_int(v), libstd_round(v), "{v}");
        }
    }

    fn libstd_round(v: f64) -> i32 {
        extern crate std;
        v.round_ties_even() as i32
    }
}
