use core::fmt;

use crate::{
    VmError, AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES, ENCODERS, MAX_VM_BOOLS, MAX_VM_FTRIGS,
    MAX_VM_INTS, MAX_VM_PIDS, MAX_VM_REALS, MAX_VM_RTRIGS, MAX_VM_TOFS, MAX_VM_TONS,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VarType {
    Bool,
    Int,
    Real,
}

impl VarType {
    /// How many variables of this type a program can have.
    pub const fn slots(self) -> usize {
        match self {
            Self::Bool => MAX_VM_BOOLS,
            Self::Int => MAX_VM_INTS,
            Self::Real => MAX_VM_REALS,
        }
    }
}

impl fmt::Display for VarType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Bool => "BOOL",
            Self::Int => "INT",
            Self::Real => "REAL",
        })
    }
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i32),
    Real(f64),
}

impl Value {
    pub const fn ty(self) -> VarType {
        match self {
            Self::Bool(_) => VarType::Bool,
            Self::Int(_) => VarType::Int,
            Self::Real(_) => VarType::Real,
        }
    }
}

/// One bytecode instruction.
///
/// Instructions take their operands from the stack and push their result. The types must match
/// exactly; only `IntToReal` and `RealToInt` convert.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Op {
    /// Ends the scan. Running past the last instruction does the same.
    Halt,

    PushBool(bool),
    PushInt(i32),
    PushReal(f64),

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
    LoadAq {
        ch: u8,
    },
    StoreAq {
        ch: u8,
    },
    LoadEncPos {
        ch: u8,
    },

    LoadBool(u8),
    StoreBool(u8),
    LoadInt(u8),
    StoreInt(u8),
    LoadReal(u8),
    StoreReal(u8),

    Not,
    And,
    Or,
    Xor,

    AddInt,
    SubInt,
    MulInt,
    DivInt,
    NegInt,
    AddReal,
    SubReal,
    MulReal,
    DivReal,
    NegReal,
    IntToReal,
    RealToInt,

    EqInt,
    NeInt,
    LtInt,
    LeInt,
    GtInt,
    GeInt,
    EqReal,
    NeReal,
    LtReal,
    LeReal,
    GtReal,
    GeReal,

    Jump(u16),
    JumpIfFalse(u16),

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
    /// Takes the setpoint, then the process value on top of it.
    CallPid {
        id: u8,
        kp: f32,
        ki: f32,
        kd: f32,
        out_min: f32,
        out_max: f32,
    },
}

impl Op {
    /// The types this instruction takes from the stack (the last one is on top) and the type
    /// it pushes.
    pub const fn signature(&self) -> (&'static [VarType], Option<VarType>) {
        use VarType::{Bool, Int, Real};
        match self {
            Self::Halt | Self::Jump(_) => (&[], None),
            Self::PushBool(_) | Self::LoadDi { .. } | Self::LoadDq { .. } | Self::LoadBool(_) => {
                (&[], Some(Bool))
            }
            Self::PushInt(_)
            | Self::LoadAi { .. }
            | Self::LoadAq { .. }
            | Self::LoadEncPos { .. }
            | Self::LoadInt(_) => (&[], Some(Int)),
            Self::PushReal(_) | Self::LoadReal(_) => (&[], Some(Real)),
            Self::StoreDq { .. } | Self::StoreBool(_) | Self::JumpIfFalse(_) => (&[Bool], None),
            Self::StoreAq { .. } | Self::StoreInt(_) => (&[Int], None),
            Self::StoreReal(_) => (&[Real], None),
            Self::Not
            | Self::CallTon { .. }
            | Self::CallTof { .. }
            | Self::CallRTrig { .. }
            | Self::CallFTrig { .. } => (&[Bool], Some(Bool)),
            Self::And | Self::Or | Self::Xor => (&[Bool, Bool], Some(Bool)),
            Self::AddInt | Self::SubInt | Self::MulInt | Self::DivInt => (&[Int, Int], Some(Int)),
            Self::NegInt => (&[Int], Some(Int)),
            Self::AddReal
            | Self::SubReal
            | Self::MulReal
            | Self::DivReal
            | Self::CallPid { .. } => (&[Real, Real], Some(Real)),
            Self::NegReal => (&[Real], Some(Real)),
            Self::IntToReal => (&[Int], Some(Real)),
            Self::RealToInt => (&[Real], Some(Int)),
            Self::EqInt | Self::NeInt | Self::LtInt | Self::LeInt | Self::GtInt | Self::GeInt => {
                (&[Int, Int], Some(Bool))
            }
            Self::EqReal
            | Self::NeReal
            | Self::LtReal
            | Self::LeReal
            | Self::GtReal
            | Self::GeReal => (&[Real, Real], Some(Bool)),
        }
    }

    /// Checks the numbers inside the instruction. `len` is the length of the program.
    pub(crate) fn check_operands(&self, len: usize) -> Result<(), VmError> {
        let (number, limit, error) = match *self {
            Self::LoadDi { byte, bit } if bit < 8 => (byte, DI_BYTES, VmError::InvalidAddress),
            Self::LoadDq { byte, bit } | Self::StoreDq { byte, bit } if bit < 8 => {
                (byte, DQ_BYTES, VmError::InvalidAddress)
            }
            Self::LoadDi { .. } | Self::LoadDq { .. } | Self::StoreDq { .. } => {
                return Err(VmError::InvalidAddress);
            }
            Self::LoadAi { ch } => (ch, AI_CHANNELS, VmError::InvalidAddress),
            Self::LoadAq { ch } | Self::StoreAq { ch } => {
                (ch, AQ_CHANNELS, VmError::InvalidAddress)
            }
            Self::LoadEncPos { ch } => (ch, ENCODERS, VmError::InvalidAddress),
            Self::LoadBool(n) | Self::StoreBool(n) => (n, MAX_VM_BOOLS, VmError::InvalidIndex),
            Self::LoadInt(n) | Self::StoreInt(n) => (n, MAX_VM_INTS, VmError::InvalidIndex),
            Self::LoadReal(n) | Self::StoreReal(n) => (n, MAX_VM_REALS, VmError::InvalidIndex),
            Self::CallTon { id, .. } => (id, MAX_VM_TONS, VmError::InvalidIndex),
            Self::CallTof { id, .. } => (id, MAX_VM_TOFS, VmError::InvalidIndex),
            Self::CallRTrig { id } => (id, MAX_VM_RTRIGS, VmError::InvalidIndex),
            Self::CallFTrig { id } => (id, MAX_VM_FTRIGS, VmError::InvalidIndex),
            Self::CallPid {
                id,
                kp,
                ki,
                kd,
                out_min,
                out_max,
            } => {
                let finite = [kp, ki, kd, out_min, out_max].iter().all(|v| v.is_finite());
                if !finite || out_min > out_max {
                    return Err(VmError::InvalidParameter);
                }
                (id, MAX_VM_PIDS, VmError::InvalidIndex)
            }
            Self::Jump(target) | Self::JumpIfFalse(target) if usize::from(target) >= len => {
                return Err(VmError::InvalidJumpTarget(target));
            }
            _ => return Ok(()),
        };
        if usize::from(number) < limit {
            Ok(())
        } else {
            Err(error)
        }
    }
}
