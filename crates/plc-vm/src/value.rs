//! The value of one variable, for everything outside the program.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

use super::text::{self, Text};
use super::{time, Elementary, Leaf, Place, Symbols, TypeDef};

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
    /// What a reference or interface points to, as a path. `None` for `NULL`. Only
    /// [`Symbols::read`] gives it, and nobody can write it.
    Path(Option<String>),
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
            // These need the symbols.
            TypeDef::Reference { .. } | TypeDef::Interface { .. } => return None,
            TypeDef::Structure { .. } | TypeDef::Array { .. } => return None,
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

/// A value in the form that JSON and TOML share (section 10 of `docs/design/language.md`). The
/// API, scenario files and `plcctl` all go through here.
#[derive(Clone, Debug, PartialEq)]
pub enum Plain {
    Bool(bool),
    Integer(i128),
    Real(f64),
    Text(String),
    /// NaN and infinity, which JSON doesn't have.
    Nothing,
}

/// Whether numbers of this type need more than the 53 bits that some JSON readers have.
fn is_long(ty: Elementary) -> bool {
    matches!(ty, Elementary::Lint | Elementary::Ulint | Elementary::Lword)
}

impl Value {
    /// `ty` is the type that the value was read with.
    pub fn to_plain(&self, ty: &TypeDef) -> Plain {
        let integer = |value: i128| match ty {
            TypeDef::Elementary(ty) if is_long(*ty) => Plain::Text(value.to_string()),
            _ => Plain::Integer(value),
        };
        let real = |value: f64| match value.is_finite() {
            true => Plain::Real(value),
            false => Plain::Nothing,
        };
        match self {
            Self::Bool(value) => Plain::Bool(*value),
            Self::Int(value) => integer((*value).into()),
            Self::Uint(value) => integer((*value).into()),
            // The shortest digits of the REAL: 0.1 and not 0.10000000149011612.
            Self::Real(value) => real(format!("{value}").parse().unwrap_or(f64::NAN)),
            Self::Lreal(value) => real(*value),
            Self::Time(value) => Plain::Text(time::to_text(*value)),
            Self::Path(path) => path.clone().map_or(Plain::Nothing, Plain::Text),
            Self::Text(bytes) => Plain::Text(bytes.iter().copied().map(char::from).collect()),
            Self::Enumeration(number) => {
                let values = match ty {
                    TypeDef::Enumeration { values, .. } => values.as_slice(),
                    _ => &[],
                };
                let name = values.iter().find(|(_, n)| n == number);
                name.map_or(Plain::Nothing, |(name, _)| Plain::Text(name.clone()))
            }
        }
    }

    /// `None` when `plain` isn't a value of this type; [`TypeDef::wanted`] says what is. A whole
    /// number is also a REAL, and a LINT, ULINT or LWORD can be a number or text.
    pub fn from_plain(ty: &TypeDef, plain: &Plain) -> Option<Self> {
        let elementary = match (ty, plain) {
            (TypeDef::Elementary(elementary), _) => *elementary,
            (TypeDef::Text { max }, Plain::Text(text)) => {
                let bytes = text.chars().map(|c| u8::try_from(c).ok());
                let bytes: Vec<u8> = bytes.collect::<Option<_>>()?;
                return (bytes.len() <= usize::from(*max)).then_some(Self::Text(bytes));
            }
            (TypeDef::Enumeration { values, .. }, Plain::Text(text)) => {
                let named = values.iter().find(|(n, _)| n.eq_ignore_ascii_case(text));
                return named.map(|(_, number)| Self::Enumeration(*number));
            }
            _ => return None,
        };
        let value = match (elementary, plain) {
            (Elementary::Bool, Plain::Bool(value)) => Self::Bool(*value),
            (Elementary::Time, Plain::Text(text)) => Self::Time(time::parse(text).ok()?),
            (Elementary::Real, Plain::Integer(value)) => Self::Real(*value as f32),
            (Elementary::Real, Plain::Real(value)) => Self::Real(*value as f32),
            (Elementary::Lreal, Plain::Integer(value)) => Self::Lreal(*value as f64),
            (Elementary::Lreal, Plain::Real(value)) => Self::Lreal(*value),
            (ty, Plain::Integer(value)) => whole(ty, *value)?,
            (ty, Plain::Text(text)) if is_long(ty) => {
                let digits = text.strip_prefix('-').unwrap_or(text);
                let is_number = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
                whole(ty, text.parse().ok().filter(|_| is_number)?)?
            }
            _ => return None,
        };
        let is_finite = match value {
            Self::Real(value) => value.is_finite(),
            Self::Lreal(value) => value.is_finite(),
            _ => true,
        };
        is_finite.then_some(value)
    }
}

/// `None` when the number doesn't fit, and for a type that isn't an integer or bit string.
fn whole(ty: Elementary, value: i128) -> Option<Value> {
    let int = ty.int_type().filter(|_| ty != Elementary::Time)?;
    let value = if int.is_signed() {
        Value::Int(value.try_into().ok()?)
    } else {
        Value::Uint(value.try_into().ok()?)
    };
    value.to_bytes(&TypeDef::Elementary(ty)).map(|_| value)
}

impl TypeDef {
    /// What a value of this type looks like, for a message: `a whole number from 0 to 255`.
    pub fn wanted(&self) -> String {
        let ty = match self {
            Self::Elementary(ty) => *ty,
            Self::Text { max } => return format!("a text of at most {max} characters"),
            Self::Enumeration { values, .. } => {
                let names: Vec<_> = values.iter().map(|(name, _)| name.as_str()).collect();
                return format!("one of {}", names.join(", "));
            }
            Self::Structure { .. } | Self::Array { .. } => return "one of its parts".to_string(),
            Self::Reference { .. } | Self::Interface { .. } => {
                return "nothing from outside: only the program can write it".to_string();
            }
        };
        match (ty, ty.int_type()) {
            (Elementary::Bool, _) => "true or false".to_string(),
            (Elementary::Time, _) => time::wanted(),
            (_, Some(int)) => {
                let bits = int.bits();
                let (low, high) = if int.is_signed() {
                    (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1)
                } else {
                    (0, (1i128 << bits) - 1)
                };
                format!("a whole number from {low} to {high}")
            }
            _ => "a finite number".to_string(),
        }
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
            Place::Byte(at) => {
                let (ty, bytes) = (self.get(leaf.ty)?, data.get(at as usize..)?);
                match ty.is_link() {
                    true => {
                        let link = u64::from_le_bytes(first(bytes)?);
                        Some(Value::Path(self.linked_path(link)))
                    }
                    false => Value::read(ty, bytes),
                }
            }
            Place::Bit(at, bit) => {
                let byte = data.get(at as usize)?;
                Some(Value::Bool(byte.checked_shr(bit.into())? & 1 == 1))
            }
        }
    }
}
