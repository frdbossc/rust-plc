//! Names, types and places of the variables, for everything outside the program itself.

use alloc::string::String;
use alloc::vec::Vec;

use super::memory::MAX_NAME;
use super::op::operand_enum;
use super::{IntType, MemType, Numbered};

operand_enum! {
    /// The elementary types of R-4.1.1.
    Elementary {
        Bool, Byte, Word, Dword, Lword,
        Sint, Usint, Int, Uint, Dint, Udint, Lint, Ulint,
        Real, Lreal, Time,
    }
}

impl Elementary {
    /// The keyword.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bool => "BOOL",
            Self::Byte => "BYTE",
            Self::Word => "WORD",
            Self::Dword => "DWORD",
            Self::Lword => "LWORD",
            Self::Sint => "SINT",
            Self::Usint => "USINT",
            Self::Int => "INT",
            Self::Uint => "UINT",
            Self::Dint => "DINT",
            Self::Udint => "UDINT",
            Self::Lint => "LINT",
            Self::Ulint => "ULINT",
            Self::Real => "REAL",
            Self::Lreal => "LREAL",
            Self::Time => "TIME",
        }
    }

    pub const fn mem_type(self) -> MemType {
        match self {
            Self::Bool => MemType::Bool,
            Self::Sint => MemType::I8,
            Self::Byte | Self::Usint => MemType::U8,
            Self::Int => MemType::I16,
            Self::Word | Self::Uint => MemType::U16,
            Self::Dint => MemType::I32,
            Self::Dword | Self::Udint => MemType::U32,
            Self::Lint | Self::Time | Self::Lword | Self::Ulint => MemType::I64,
            Self::Real => MemType::F32,
            Self::Lreal => MemType::F64,
        }
    }

    /// The range of its values. `None` for BOOL, REAL and LREAL.
    pub const fn int_type(self) -> Option<IntType> {
        Some(match self {
            Self::Sint => IntType::I8,
            Self::Byte | Self::Usint => IntType::U8,
            Self::Int => IntType::I16,
            Self::Word | Self::Uint => IntType::U16,
            Self::Dint => IntType::I32,
            Self::Dword | Self::Udint => IntType::U32,
            Self::Lint | Self::Time => IntType::I64,
            Self::Lword | Self::Ulint => IntType::U64,
            Self::Bool | Self::Real | Self::Lreal => return None,
        })
    }

    /// Bytes in memory. It is also the alignment.
    pub const fn size(self) -> u32 {
        self.mem_type().size()
    }
}

/// Whether a program can declare something with this name (R-1.3.1, R-1.3.3). The words of the
/// language aren't checked.
pub(crate) fn is_name(name: &str) -> bool {
    name.len() <= MAX_NAME
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.contains(|c| c != '_')
}

/// The name of a POU, or that of a method or of a part of a property behind its block:
/// `Motor.Start`, `Motor.Speed.GET`.
pub(crate) fn is_function_name(name: &str) -> bool {
    name.split('.').count() <= 3 && name.split('.').all(is_name)
}

/// Position in [`Symbols::types`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TypeId(pub u32);

/// All variables with a path (R-3.6.1), and their hidden members.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Symbols {
    /// A type only uses types before it.
    pub types: Vec<TypeDef>,
    /// The global variables in the order of the files and declarations, then the PROGRAM as one
    /// structure at address 0.
    pub roots: Vec<Symbol>,
    /// The types that something can point to, by number.
    pub numbered: Vec<Numbered>,
}

/// A variable, or a member of a structure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Symbol {
    /// As declared. A hidden member has a name that starts with `$`.
    pub name: String,
    pub ty: TypeId,
    pub place: Place,
    pub flags: Flags,
}

/// Counts from the start of the structure around it. That is the memory itself for a global
/// variable and for a variable of the PROGRAM.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Byte(u32),
    /// Byte and bit, 0 to 7. Only for a variable with `AT %IX` or `AT %QX`.
    Bit(u32, u8),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeDef {
    Elementary(Elementary),
    /// `STRING[max]`: the length as one byte, then `max` bytes.
    Text {
        max: u8,
    },
    /// An INT with names, in the order of the declaration.
    Enumeration {
        name: String,
        values: Vec<(String, i16)>,
    },
    Structure {
        name: String,
        kind: Kind,
        /// Bytes, with the gap at the end. 0 for the PROGRAM, whose members lie anywhere.
        size: u32,
        members: Vec<Symbol>,
    },
    Array {
        /// First and last index of each dimension. The last dimension changes fastest.
        bounds: Vec<(i32, i32)>,
        element: TypeId,
        /// Bytes from one element to the next.
        stride: u32,
    },
    /// `REF_TO`. `to` may stand behind this type when it is a structure or block: it can have a
    /// reference to itself.
    Reference {
        to: TypeId,
    },
    Interface {
        name: String,
    },
}

operand_enum! {
    Kind { Structure, Block, Program, }
}

impl TypeDef {
    /// The name of an enumeration, structure or block.
    pub fn declared_name(&self) -> Option<&str> {
        match self {
            Self::Enumeration { name, .. }
            | Self::Structure { name, .. }
            | Self::Interface { name } => Some(name),
            Self::Elementary(_)
            | Self::Text { .. }
            | Self::Array { .. }
            | Self::Reference { .. } => None,
        }
    }

    /// Whether it points to another variable. Only the program can write such a value.
    pub fn is_link(&self) -> bool {
        matches!(self, Self::Reference { .. } | Self::Interface { .. })
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Flags {
    /// Declared as RETAIN. What is inside is then retained too, without the flag.
    pub retain: bool,
    /// `VAR_INPUT` of a block.
    pub input: bool,
    /// `VAR_OUTPUT` of a block.
    pub output: bool,
    /// Has no path. It is only there to be copied.
    pub hidden: bool,
    /// A time that changes in every scan, so it is no reason to save. Always hidden too.
    pub clock: bool,
}

impl Flags {
    pub const NONE: Self = Self {
        retain: false,
        input: false,
        output: false,
        hidden: false,
        clock: false,
    };
    pub const INPUT: Self = Self {
        input: true,
        ..Self::NONE
    };
    pub const OUTPUT: Self = Self {
        output: true,
        ..Self::NONE
    };
    pub const HIDDEN: Self = Self {
        hidden: true,
        ..Self::NONE
    };
    pub const CLOCK: Self = Self {
        hidden: true,
        clock: true,
        ..Self::NONE
    };
}
