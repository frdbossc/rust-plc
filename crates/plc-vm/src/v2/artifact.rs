//! The `.plcb` file: everything that the compiler makes and the runtime needs.
//!
//! `PLCB`, the version, the source hash, the parts of [`Program`], [`Symbols`] and [`Lines`] in
//! the order of their fields, and a CRC-32 of everything before it. Numbers are little-endian,
//! and every list starts with its number of items as 4 bytes. A change here needs a new
//! [`FORMAT_VERSION`].

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use sha2::{Digest, Sha256};

use super::check::SymbolError;
use super::{
    op, verify, CaseRange, CaseTable, Elementary, Flags, Function, IndexTable, Kind, LineEntry,
    Lines, Op, Place, Program, Symbol, Symbols, TypeDef, TypeId, VerifyError,
};

/// What the compiler makes and the runtime needs. Copies are cheap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub program: Arc<Program>,
    pub symbols: Arc<Symbols>,
    pub lines: Arc<Lines>,
    /// See [`source_hash`].
    pub source_hash: [u8; 32],
}

/// SHA-256 of all source files, given as path and text: for each file, by order of path, the
/// length of the path as 8 bytes, the path, the length of the text as 8 bytes and the text.
/// The order in `files` doesn't matter.
pub fn source_hash(files: &[(String, Vec<u8>)]) -> [u8; 32] {
    let mut files: Vec<_> = files.iter().collect();
    files.sort();
    let mut hash = Sha256::new();
    for (path, text) in files {
        for part in [path.as_bytes(), text] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
    hash.finalize().into()
}

pub const FORMAT_VERSION: u16 = 2;
const MAGIC: [u8; 4] = *b"PLCB";

/// Why a file is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtifactError {
    /// It doesn't start with `PLCB`.
    NotPlcb,
    /// Made by another version of the compiler.
    Version(u16),
    /// The CRC is wrong: the file is damaged or not complete.
    Checksum,
    /// The bytes have no meaning, although the CRC is right.
    Malformed,
    Program(VerifyError),
    Symbols(SymbolError),
    Lines,
}

impl fmt::Display for ArtifactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPlcb => f.write_str("this is not a .plcb file"),
            Self::Version(version) => write!(
                f,
                "the file has format {version} and this PLC needs {FORMAT_VERSION}: build the \
                 project again with the plcctl of this PLC"
            ),
            Self::Checksum => f.write_str("the file is damaged or not complete"),
            Self::Malformed => f.write_str("the file has a part without a meaning"),
            Self::Program(e) => write!(f, "the program is not valid: {e}"),
            Self::Symbols(e) => write!(f, "the table of variables is not valid: {e}"),
            Self::Lines => f.write_str("the table of lines is not valid"),
        }
    }
}

impl core::error::Error for ArtifactError {}

impl Artifact {
    /// The bytes of the file. `program.id` isn't in it; [`Artifact::decode`] sets it to the CRC.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        FORMAT_VERSION.put(&mut out);
        self.source_hash.put(&mut out);
        self.program.put(&mut out);
        self.symbols.put(&mut out);
        self.lines.put(&mut out);
        let crc = crc32(&out);
        crc.put(&mut out);
        out
    }

    /// Reads a file and checks everything in it, so what comes out can run. The memory that it
    /// needs grows with the length of the file, whatever numbers are in there.
    pub fn decode(file: &[u8]) -> Result<Self, ArtifactError> {
        let mut bytes = file.strip_prefix(&MAGIC).ok_or(ArtifactError::NotPlcb)?;
        let version = u16::take(&mut bytes).ok_or(ArtifactError::Checksum)?;
        if version != FORMAT_VERSION {
            return Err(ArtifactError::Version(version));
        }
        let (parts, crc) = bytes.split_last_chunk().ok_or(ArtifactError::Checksum)?;
        let id = u32::from_le_bytes(*crc);
        if crc32(&file[..file.len() - crc.len()]) != id {
            return Err(ArtifactError::Checksum);
        }

        let (source_hash, mut program, symbols, lines) =
            read(parts).ok_or(ArtifactError::Malformed)?;
        program.id = id;
        verify(&program).map_err(ArtifactError::Program)?;
        let checked = symbols.check(program.data_end);
        checked.map_err(ArtifactError::Symbols)?;
        if !lines.check(program.code.len()) {
            return Err(ArtifactError::Lines);
        }
        Ok(Self {
            program: Arc::new(program),
            symbols: Arc::new(symbols),
            lines: Arc::new(lines),
            source_hash,
        })
    }
}

impl Symbols {
    /// As they stand in a `.plcb` file, for the file with the retained variables.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.put(&mut out);
        out
    }

    /// `None` when the bytes have no meaning. What comes out needs [`Symbols::check`].
    pub fn decode(mut bytes: &[u8]) -> Option<Self> {
        let symbols = Self::take(&mut bytes)?;
        bytes.is_empty().then_some(symbols)
    }
}

/// `None` also when something is left at the end.
fn read(mut bytes: &[u8]) -> Option<([u8; 32], Program, Symbols, Lines)> {
    let bytes = &mut bytes;
    let parts = (
        Part::take(bytes)?,
        Part::take(bytes)?,
        Part::take(bytes)?,
        Part::take(bytes)?,
    );
    bytes.is_empty().then_some(parts)
}

/// Something in the file.
pub(super) trait Part: Sized {
    /// The fewest bytes that it can have, 1 or more.
    const MIN: usize;
    fn put(&self, out: &mut Vec<u8>);
    /// Takes its bytes from the front. `None` when they are missing or have no meaning.
    fn take(bytes: &mut &[u8]) -> Option<Self>;
}

/// What can be an operand of an instruction looks the same elsewhere.
macro_rules! operands {
    ($($ty:ty)*) => {$(
        impl Part for $ty {
            const MIN: usize = <$ty as op::Operand>::LEN;
            fn put(&self, out: &mut Vec<u8>) {
                op::Operand::put(*self, out);
            }
            fn take(bytes: &mut &[u8]) -> Option<Self> {
                op::Operand::take(bytes)
            }
        }
    )*};
}
operands!(bool u8 u16 u32 u64 i16 i32 i64 Elementary Kind);

/// Bytes without their number in front.
impl<const N: usize> Part for [u8; N] {
    const MIN: usize = N;
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self);
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        let (head, rest) = bytes.split_first_chunk()?;
        *bytes = rest;
        Some(*head)
    }
}

impl<T: Part> Part for Vec<T> {
    const MIN: usize = <u32 as Part>::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        put_list(self, out);
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        let count = u32::take(bytes)? as usize;
        // Checked before the memory is reserved: a wrong number can't ask for more than some
        // times the length of the file.
        if count > bytes.len() / T::MIN {
            return None;
        }
        let mut items = Vec::with_capacity(count);
        for _ in 0..count {
            items.push(T::take(bytes)?);
        }
        Some(items)
    }
}

fn put_list<T: Part>(items: &[T], out: &mut Vec<u8>) {
    (items.len() as u32).put(out);
    items.iter().for_each(|item| item.put(out));
}

impl<T: Part> Part for Box<[T]> {
    const MIN: usize = Vec::<T>::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        put_list(self, out);
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        Vec::take(bytes).map(Vec::into_boxed_slice)
    }
}

impl Part for String {
    const MIN: usize = Vec::<u8>::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        put_list(self.as_bytes(), out);
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        String::from_utf8(Vec::take(bytes)?).ok()
    }
}

impl<A: Part, B: Part> Part for (A, B) {
    const MIN: usize = A::MIN + B::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        self.0.put(out);
        self.1.put(out);
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        Some((A::take(bytes)?, B::take(bytes)?))
    }
}

/// The fields one after the other.
macro_rules! fields {
    ($($name:ident { $($field:tt: $ty:ty),* $(; $extra:ident: $value:expr)? })*) => {$(
        impl Part for $name {
            const MIN: usize = 0 $(+ <$ty as Part>::MIN)*;
            fn put(&self, out: &mut Vec<u8>) {
                $(self.$field.put(out);)*
            }
            fn take(bytes: &mut &[u8]) -> Option<Self> {
                Some(Self { $($field: <$ty>::take(bytes)?,)* $($extra: $value)? })
            }
        }
    )*};
}
fields! {
    Program {
        steps_per_scan: u32, memory_len: u32, data_end: u32, code: Box<[Op]>,
        functions: Box<[Function]>, numbers: Box<[u64]>, indexes: Box<[IndexTable]>,
        cases: Box<[CaseTable]>, refs: Box<[u32]>, image: Box<[u8]>, written: [u8; 80]; id: 0
    }
    Function { name: String, start: u32, end: u32, this_size: u32 }
    IndexTable { low: i32, count: u32, stride: u32 }
    CaseTable { unsigned: bool, ranges: Box<[CaseRange]>, other: u32 }
    CaseRange { low: i64, high: i64, to: u32 }
    Symbols { types: Vec<TypeDef>, roots: Vec<Symbol> }
    Symbol { name: String, ty: TypeId, place: Place, flags: Flags }
    TypeId { 0: u32 }
    Lines { files: Vec<String>, entries: Vec<LineEntry> }
    LineEntry { pc: u32, file: u16, line: u32 }
}

impl Part for Op {
    const MIN: usize = 1;
    fn put(&self, out: &mut Vec<u8>) {
        self.encode(out);
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        Op::decode(bytes)
    }
}

impl Part for Place {
    const MIN: usize = 5;
    fn put(&self, out: &mut Vec<u8>) {
        match *self {
            Self::Byte(at) => (0u8, at).put(out),
            Self::Bit(at, bit) => (1u8, (at, bit)).put(out),
        }
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        Some(match u8::take(bytes)? {
            0 => Self::Byte(Part::take(bytes)?),
            1 => Self::Bit(Part::take(bytes)?, Part::take(bytes)?),
            _ => return None,
        })
    }
}

/// One bit for each flag.
impl Part for Flags {
    const MIN: usize = 1;
    fn put(&self, out: &mut Vec<u8>) {
        let flags = [
            self.retain,
            self.input,
            self.output,
            self.hidden,
            self.clock,
        ];
        let bits = flags
            .iter()
            .rev()
            .fold(0, |bits, on| bits << 1 | u8::from(*on));
        bits.put(out);
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        let bits = u8::take(bytes)?;
        let flag = |bit: u8| bits >> bit & 1 == 1;
        (bits < 1 << 5).then(|| Self {
            retain: flag(0),
            input: flag(1),
            output: flag(2),
            hidden: flag(3),
            clock: flag(4),
        })
    }
}

impl Part for TypeDef {
    const MIN: usize = 2;
    fn put(&self, out: &mut Vec<u8>) {
        match self {
            Self::Elementary(elementary) => {
                0u8.put(out);
                elementary.put(out);
            }
            Self::Text { max } => {
                1u8.put(out);
                max.put(out);
            }
            Self::Enumeration { name, values } => {
                2u8.put(out);
                name.put(out);
                values.put(out);
            }
            Self::Structure {
                name,
                kind,
                size,
                members,
            } => {
                3u8.put(out);
                name.put(out);
                kind.put(out);
                size.put(out);
                members.put(out);
            }
            Self::Array {
                bounds,
                element,
                stride,
            } => {
                4u8.put(out);
                bounds.put(out);
                element.put(out);
                stride.put(out);
            }
        }
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        Some(match u8::take(bytes)? {
            0 => Self::Elementary(Part::take(bytes)?),
            1 => Self::Text {
                max: Part::take(bytes)?,
            },
            2 => Self::Enumeration {
                name: Part::take(bytes)?,
                values: Part::take(bytes)?,
            },
            3 => Self::Structure {
                name: Part::take(bytes)?,
                kind: Part::take(bytes)?,
                size: Part::take(bytes)?,
                members: Part::take(bytes)?,
            },
            4 => Self::Array {
                bounds: Part::take(bytes)?,
                element: Part::take(bytes)?,
                stride: Part::take(bytes)?,
            },
            _ => return None,
        })
    }
}

/// For each value of a byte, what it does to the CRC.
const CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut crc = byte as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            bit += 1;
        }
        table[byte] = crc;
        byte += 1;
    }
    table
};

/// CRC-32 as in zip and Ethernet.
pub fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(u32::MAX, |crc, byte| {
        (crc >> 8) ^ CRC_TABLE[usize::from(crc as u8 ^ byte)]
    })
}
