//! The `.plcb` file.
//!
//! All numbers are little-endian.
//!
//! | Field | Size |
//! |---|---|
//! | magic `PLCB` | 4 |
//! | format version | 2 |
//! | SHA-256 of the source | 32 |
//! | step budget per scan | 4 |
//! | number of instructions | 4 |
//! | instructions: opcode, then its operands | 1 + 0 to 21 each |
//! | number of symbols | 4 |
//! | symbols: type, index, retain, name length, name | 1 + 1 + 1 + 4 + length each |
//! | CRC-32 of everything before it | 4 |

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use sha2::{Digest, Sha256};

use crate::{Op, VarType, VmFault, VmProgram, MAX_VM_OPS};

const MAGIC: [u8; 4] = *b"PLCB";
/// Version of the file format. `decode` accepts only this one.
pub const FORMAT_VERSION: u16 = 1;
/// Longest variable name, in bytes.
pub const MAX_SYMBOL_NAME: usize = 128;

/// SHA-256 of the bytes of `main.st`, as stored in [`Artifact::source_hash`].
pub fn source_hash(source: &[u8]) -> [u8; 32] {
    Sha256::digest(source).into()
}

/// Everything the runtime needs to run and show a program.
#[derive(Clone, Debug, PartialEq)]
pub struct Artifact {
    pub program: VmProgram,
    /// In declaration order.
    pub symbols: Vec<Symbol>,
    /// SHA-256 of `main.st`.
    pub source_hash: [u8; 32],
}

/// A variable of the program and where it is stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    pub ty: VarType,
    pub index: u8,
    pub retain: bool,
}

/// Why a `.plcb` file was refused.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ArtifactError {
    /// The file doesn't start with the magic bytes.
    NotAnArtifact,
    UnsupportedVersion(u16),
    BadChecksum,
    /// The file ends too early.
    Truncated,
    /// There are bytes left after the last symbol.
    TrailingBytes,
    TooManyOps(u32),
    TooManySymbols(u32),
    /// Unknown opcode or operand of this instruction.
    BadOp(u32),
    /// Bad name, type or index of this symbol, or the same name or index as another one.
    BadSymbol(u32),
    /// The bytecode didn't pass `VmProgram::verify`.
    Program(VmFault),
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAnArtifact => f.write_str("this is not a .plcb file"),
            Self::UnsupportedVersion(v) => write!(
                f,
                "file format version {v} is not supported, only version {FORMAT_VERSION}"
            ),
            Self::BadChecksum => f.write_str("the checksum is wrong, the file is damaged"),
            Self::Truncated => f.write_str("the file ends too early"),
            Self::TrailingBytes => f.write_str("the file has extra bytes at the end"),
            Self::TooManyOps(n) => write!(f, "{n} instructions, the limit is {MAX_VM_OPS}"),
            Self::TooManySymbols(n) => write!(f, "{n} variables, the limit is {MAX_SYMBOLS}"),
            Self::BadOp(n) => write!(f, "instruction {n} is not valid"),
            Self::BadSymbol(n) => write!(f, "variable {n} is not valid"),
            Self::Program(fault) => write!(f, "the bytecode is not valid: {fault}"),
        }
    }
}

impl core::error::Error for ArtifactError {}

const MAX_SYMBOLS: usize = VarType::Bool.slots() + VarType::Int.slots() + VarType::Real.slots();

impl Artifact {
    /// Puts the parts together and sets `program.crc32`.
    pub fn new(program: VmProgram, symbols: Vec<Symbol>, source_hash: [u8; 32]) -> Self {
        let mut artifact = Self {
            program,
            symbols,
            source_hash,
        };
        artifact.program.crc32 = crc32(&artifact.encode_body());
        artifact
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = self.encode_body();
        let crc = crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    /// The file without its checksum.
    fn encode_body(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        out.extend_from_slice(&self.source_hash);
        out.extend_from_slice(&self.program.max_steps_per_scan.to_le_bytes());
        let code = &self.program.code[..self.program.len.min(MAX_VM_OPS)];
        out.extend_from_slice(&(self.program.len as u32).to_le_bytes());
        for op in code {
            encode_op(*op, &mut out);
        }
        out.extend_from_slice(&(self.symbols.len() as u32).to_le_bytes());
        for symbol in &self.symbols {
            let ty = match symbol.ty {
                VarType::Bool => 0,
                VarType::Int => 1,
                VarType::Real => 2,
            };
            out.extend_from_slice(&[ty, symbol.index, u8::from(symbol.retain)]);
            out.extend_from_slice(&(symbol.name.len() as u32).to_le_bytes());
            out.extend_from_slice(symbol.name.as_bytes());
        }
        out
    }

    /// Checks magic, format version, checksum, sizes, the bytecode (`VmProgram::verify`)
    /// and every symbol. Never panics, whatever the input.
    pub fn decode(bytes: &[u8]) -> Result<Artifact, ArtifactError> {
        let mut r = Reader { bytes };
        if r.array()? != MAGIC {
            return Err(ArtifactError::NotAnArtifact);
        }
        let version = u16::from_le_bytes(r.array()?);
        if version != FORMAT_VERSION {
            return Err(ArtifactError::UnsupportedVersion(version));
        }
        let (body, crc) = r
            .bytes
            .split_last_chunk::<4>()
            .ok_or(ArtifactError::Truncated)?;
        let crc = u32::from_le_bytes(*crc);
        if crc32(&bytes[..bytes.len() - 4]) != crc {
            return Err(ArtifactError::BadChecksum);
        }

        r.bytes = body;
        let source_hash = r.array()?;
        let mut program = VmProgram::empty();
        program.crc32 = crc;
        program.max_steps_per_scan = r.u32()?;
        let ops = r.u32()?;
        if ops as usize > MAX_VM_OPS {
            return Err(ArtifactError::TooManyOps(ops));
        }
        for n in 0..ops {
            let op = decode_op(&mut r)?.ok_or(ArtifactError::BadOp(n))?;
            program
                .push(op)
                .map_err(|_| ArtifactError::TooManyOps(ops))?;
        }
        program.verify().map_err(ArtifactError::Program)?;

        let count = r.u32()?;
        if count as usize > MAX_SYMBOLS {
            return Err(ArtifactError::TooManySymbols(count));
        }
        let mut symbols: Vec<Symbol> = Vec::new();
        for n in 0..count {
            let symbol = decode_symbol(&mut r)?.ok_or(ArtifactError::BadSymbol(n))?;
            let clash = symbols.iter().any(|s| {
                s.name.eq_ignore_ascii_case(&symbol.name)
                    || (s.ty == symbol.ty && s.index == symbol.index)
            });
            if clash {
                return Err(ArtifactError::BadSymbol(n));
            }
            symbols.push(symbol);
        }
        if !r.bytes.is_empty() {
            return Err(ArtifactError::TrailingBytes);
        }
        Ok(Artifact {
            program,
            symbols,
            source_hash,
        })
    }

    /// Finds a variable by name. Upper and lower case are the same.
    pub fn find(&self, name: &str) -> Option<&Symbol> {
        self.symbols
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(name))
    }

    /// True when an online change keeps the meaning of every memory slot: the same names (ignoring
    /// case), types, indexes, order and retain. Timers, edges and PIDs are not compared; they
    /// keep their state by ID.
    pub fn same_layout(&self, other: &Artifact) -> bool {
        self.symbols.len() == other.symbols.len()
            && self.symbols.iter().zip(&other.symbols).all(|(a, b)| {
                a.name.eq_ignore_ascii_case(&b.name)
                    && a.ty == b.ty
                    && a.index == b.index
                    && a.retain == b.retain
            })
    }
}

/// `None` when the symbol is not valid.
fn decode_symbol(r: &mut Reader<'_>) -> Result<Option<Symbol>, ArtifactError> {
    let [ty, index, retain] = r.array()?;
    let name_len = r.u32()? as usize;
    let name = r.take(name_len)?;
    let ty = match ty {
        0 => VarType::Bool,
        1 => VarType::Int,
        2 => VarType::Real,
        _ => return Ok(None),
    };
    let name_ok = name.len() <= MAX_SYMBOL_NAME
        && name.first().is_some_and(|b| !b.is_ascii_digit())
        && name.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_');
    if !name_ok || usize::from(index) >= ty.slots() || retain > 1 {
        return Ok(None);
    }
    Ok(Some(Symbol {
        name: name.iter().copied().map(char::from).collect(),
        ty,
        index,
        retain: retain == 1,
    }))
}

fn encode_op(op: Op, out: &mut Vec<u8>) {
    let mut put = |opcode: u8, operands: &[u8]| {
        out.push(opcode);
        out.extend_from_slice(operands);
    };
    match op {
        Op::Halt => put(0, &[]),
        Op::PushBool(v) => put(1, &[u8::from(v)]),
        Op::PushInt(v) => put(2, &v.to_le_bytes()),
        Op::PushReal(v) => put(3, &v.to_le_bytes()),
        Op::LoadDi { byte, bit } => put(4, &[byte, bit]),
        Op::LoadDq { byte, bit } => put(5, &[byte, bit]),
        Op::StoreDq { byte, bit } => put(6, &[byte, bit]),
        Op::LoadAi { ch } => put(7, &[ch]),
        Op::LoadAq { ch } => put(8, &[ch]),
        Op::StoreAq { ch } => put(9, &[ch]),
        Op::LoadEncPos { ch } => put(10, &[ch]),
        Op::LoadBool(n) => put(11, &[n]),
        Op::StoreBool(n) => put(12, &[n]),
        Op::LoadInt(n) => put(13, &[n]),
        Op::StoreInt(n) => put(14, &[n]),
        Op::LoadReal(n) => put(15, &[n]),
        Op::StoreReal(n) => put(16, &[n]),
        Op::Not => put(17, &[]),
        Op::And => put(18, &[]),
        Op::Or => put(19, &[]),
        Op::Xor => put(20, &[]),
        Op::AddInt => put(21, &[]),
        Op::SubInt => put(22, &[]),
        Op::MulInt => put(23, &[]),
        Op::DivInt => put(24, &[]),
        Op::NegInt => put(25, &[]),
        Op::AddReal => put(26, &[]),
        Op::SubReal => put(27, &[]),
        Op::MulReal => put(28, &[]),
        Op::DivReal => put(29, &[]),
        Op::NegReal => put(30, &[]),
        Op::IntToReal => put(31, &[]),
        Op::RealToInt => put(32, &[]),
        Op::EqInt => put(33, &[]),
        Op::NeInt => put(34, &[]),
        Op::LtInt => put(35, &[]),
        Op::LeInt => put(36, &[]),
        Op::GtInt => put(37, &[]),
        Op::GeInt => put(38, &[]),
        Op::EqReal => put(39, &[]),
        Op::NeReal => put(40, &[]),
        Op::LtReal => put(41, &[]),
        Op::LeReal => put(42, &[]),
        Op::GtReal => put(43, &[]),
        Op::GeReal => put(44, &[]),
        Op::Jump(target) => put(45, &target.to_le_bytes()),
        Op::JumpIfFalse(target) => put(46, &target.to_le_bytes()),
        Op::CallTon { id, pt_ms } => {
            put(47, &[id]);
            out.extend_from_slice(&pt_ms.to_le_bytes());
        }
        Op::CallTof { id, pt_ms } => {
            put(48, &[id]);
            out.extend_from_slice(&pt_ms.to_le_bytes());
        }
        Op::CallRTrig { id } => put(49, &[id]),
        Op::CallFTrig { id } => put(50, &[id]),
        Op::CallPid {
            id,
            kp,
            ki,
            kd,
            out_min,
            out_max,
        } => {
            put(51, &[id]);
            for v in [kp, ki, kd, out_min, out_max] {
                out.extend_from_slice(&v.to_le_bytes());
            }
        }
    }
}

/// `None` when the opcode or a BOOL operand is unknown. `verify` checks the other operands.
fn decode_op(r: &mut Reader<'_>) -> Result<Option<Op>, ArtifactError> {
    Ok(Some(match r.u8()? {
        0 => Op::Halt,
        1 => match r.u8()? {
            0 => Op::PushBool(false),
            1 => Op::PushBool(true),
            _ => return Ok(None),
        },
        2 => Op::PushInt(i32::from_le_bytes(r.array()?)),
        3 => Op::PushReal(f64::from_le_bytes(r.array()?)),
        4 => {
            let [byte, bit] = r.array()?;
            Op::LoadDi { byte, bit }
        }
        5 => {
            let [byte, bit] = r.array()?;
            Op::LoadDq { byte, bit }
        }
        6 => {
            let [byte, bit] = r.array()?;
            Op::StoreDq { byte, bit }
        }
        7 => Op::LoadAi { ch: r.u8()? },
        8 => Op::LoadAq { ch: r.u8()? },
        9 => Op::StoreAq { ch: r.u8()? },
        10 => Op::LoadEncPos { ch: r.u8()? },
        11 => Op::LoadBool(r.u8()?),
        12 => Op::StoreBool(r.u8()?),
        13 => Op::LoadInt(r.u8()?),
        14 => Op::StoreInt(r.u8()?),
        15 => Op::LoadReal(r.u8()?),
        16 => Op::StoreReal(r.u8()?),
        17 => Op::Not,
        18 => Op::And,
        19 => Op::Or,
        20 => Op::Xor,
        21 => Op::AddInt,
        22 => Op::SubInt,
        23 => Op::MulInt,
        24 => Op::DivInt,
        25 => Op::NegInt,
        26 => Op::AddReal,
        27 => Op::SubReal,
        28 => Op::MulReal,
        29 => Op::DivReal,
        30 => Op::NegReal,
        31 => Op::IntToReal,
        32 => Op::RealToInt,
        33 => Op::EqInt,
        34 => Op::NeInt,
        35 => Op::LtInt,
        36 => Op::LeInt,
        37 => Op::GtInt,
        38 => Op::GeInt,
        39 => Op::EqReal,
        40 => Op::NeReal,
        41 => Op::LtReal,
        42 => Op::LeReal,
        43 => Op::GtReal,
        44 => Op::GeReal,
        45 => Op::Jump(u16::from_le_bytes(r.array()?)),
        46 => Op::JumpIfFalse(u16::from_le_bytes(r.array()?)),
        47 => Op::CallTon {
            id: r.u8()?,
            pt_ms: r.u32()?,
        },
        48 => Op::CallTof {
            id: r.u8()?,
            pt_ms: r.u32()?,
        },
        49 => Op::CallRTrig { id: r.u8()? },
        50 => Op::CallFTrig { id: r.u8()? },
        51 => Op::CallPid {
            id: r.u8()?,
            kp: r.f32()?,
            ki: r.f32()?,
            kd: r.f32()?,
            out_min: r.f32()?,
            out_max: r.f32()?,
        },
        _ => return Ok(None),
    }))
}

/// Reads from the front of a byte slice and never past its end.
struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], ArtifactError> {
        let (head, tail) = self
            .bytes
            .split_at_checked(len)
            .ok_or(ArtifactError::Truncated)?;
        self.bytes = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], ArtifactError> {
        let (head, tail) = self
            .bytes
            .split_first_chunk()
            .ok_or(ArtifactError::Truncated)?;
        self.bytes = tail;
        Ok(*head)
    }

    fn u8(&mut self) -> Result<u8, ArtifactError> {
        self.array().map(|[b]| b)
    }

    fn u32(&mut self) -> Result<u32, ArtifactError> {
        self.array().map(u32::from_le_bytes)
    }

    fn f32(&mut self) -> Result<f32, ArtifactError> {
        self.array().map(f32::from_le_bytes)
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}
