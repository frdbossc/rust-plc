//! The value of one variable, for everything outside the program.

use alloc::vec;
use alloc::vec::Vec;

use super::text::{self, Text};
use super::{Elementary, Leaf, Place, Symbols, TypeDef};

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    /// SINT, INT, DINT and LINT.
    Int(i64),
    /// USINT, UINT, UDINT, ULINT and the bit strings.
    Uint(u64),
    Real(f32),
    Lreal(f64),
    /// In nanoseconds.
    Time(i64),
    /// Each byte is a character of Latin-1.
    Text(Vec<u8>),
    /// The number. The name is in the type.
    Enumeration(i16),
}

impl Value {
    /// Reads a variable of this type at the start of `bytes`. `None` for a structure or array,
    /// and when there aren't enough bytes.
    pub fn read(ty: &TypeDef, bytes: &[u8]) -> Option<Self> {
        let elementary = match ty {
            TypeDef::Elementary(elementary) => *elementary,
            TypeDef::Text { max } => {
                let bytes = bytes.get(..=usize::from(*max))?;
                return Some(Self::Text(Text::new(bytes, *max).chars().to_vec()));
            }
            TypeDef::Enumeration { .. } => {
                return Some(Self::Enumeration(i16::from_le_bytes(first(bytes)?)));
            }
            _ => return None,
        };
        Some(match elementary {
            Elementary::Bool => Self::Bool(first(bytes)? != [0]),
            Elementary::Sint => Self::Int(i8::from_le_bytes(first(bytes)?).into()),
            Elementary::Int => Self::Int(i16::from_le_bytes(first(bytes)?).into()),
            Elementary::Dint => Self::Int(i32::from_le_bytes(first(bytes)?).into()),
            Elementary::Lint => Self::Int(i64::from_le_bytes(first(bytes)?)),
            Elementary::Byte | Elementary::Usint => {
                Self::Uint(u8::from_le_bytes(first(bytes)?).into())
            }
            Elementary::Word | Elementary::Uint => {
                Self::Uint(u16::from_le_bytes(first(bytes)?).into())
            }
            Elementary::Dword | Elementary::Udint => {
                Self::Uint(u32::from_le_bytes(first(bytes)?).into())
            }
            Elementary::Lword | Elementary::Ulint => Self::Uint(u64::from_le_bytes(first(bytes)?)),
            Elementary::Real => Self::Real(f32::from_le_bytes(first(bytes)?)),
            Elementary::Lreal => Self::Lreal(f64::from_le_bytes(first(bytes)?)),
            Elementary::Time => Self::Time(i64::from_le_bytes(first(bytes)?)),
        })
    }

    /// The bytes to write into a variable of this type. A STRING gives its length and characters,
    /// and nothing for the rest. `None` when the type can't hold the value: another kind of
    /// value, a number outside the range, a text that is too long, or a number that isn't in the
    /// enumeration.
    pub fn to_bytes(&self, ty: &TypeDef) -> Option<Vec<u8>> {
        let elementary = match (self, ty) {
            (_, TypeDef::Elementary(elementary)) => *elementary,
            (Self::Text(chars), TypeDef::Text { max }) if chars.len() <= usize::from(*max) => {
                let mut bytes = vec![0; chars.len() + 1];
                text::store(&mut bytes, *max, chars);
                return Some(bytes);
            }
            (Self::Enumeration(number), TypeDef::Enumeration { values, .. }) => {
                let is_there = values.iter().any(|(_, n)| n == number);
                return is_there.then(|| number.to_le_bytes().to_vec());
            }
            _ => return None,
        };
        let bits = match (self, elementary) {
            (Self::Bool(value), Elementary::Bool) => u64::from(*value),
            (
                Self::Int(value),
                Elementary::Sint | Elementary::Int | Elementary::Dint | Elementary::Lint,
            )
            | (Self::Time(value), Elementary::Time) => *value as u64,
            (
                Self::Uint(value),
                Elementary::Byte
                | Elementary::Word
                | Elementary::Dword
                | Elementary::Lword
                | Elementary::Usint
                | Elementary::Uint
                | Elementary::Udint
                | Elementary::Ulint,
            ) => *value,
            (Self::Real(value), Elementary::Real) => value.to_bits().into(),
            (Self::Lreal(value), Elementary::Lreal) => value.to_bits(),
            _ => return None,
        };
        let mut bytes = bits.to_le_bytes().to_vec();
        bytes.truncate(elementary.size() as usize);
        // A number outside the range doesn't come back as it was.
        let same = match self {
            Self::Int(_) | Self::Uint(_) => Self::read(ty, &bytes).as_ref() == Some(self),
            _ => true,
        };
        same.then_some(bytes)
    }
}

fn first<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
    bytes.first_chunk().copied()
}

impl Symbols {
    /// Reads a variable from [`Machine::data`](super::Machine::data). `None` for a structure or
    /// array.
    pub fn read(&self, leaf: &Leaf, data: &[u8]) -> Option<Value> {
        match leaf.place {
            Place::Byte(at) => Value::read(self.get(leaf.ty)?, data.get(at as usize..)?),
            Place::Bit(at, bit) => {
                let byte = data.get(at as usize)?;
                Some(Value::Bool(byte.checked_shr(bit.into())? & 1 == 1))
            }
        }
    }
}
