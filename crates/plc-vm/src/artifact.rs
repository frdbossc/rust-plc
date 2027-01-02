//! The `.plcb` file: everything that the compiler makes and the runtime needs.
//!
//! `PLCB`, the version, the source hash, the parts of [`Program`], [`Symbols`], [`Lines`] and
//! [`Alarms`] in the order of their fields, and a CRC-32 of everything before it. Numbers are little-endian,
//! and every list starts with its number of items as 4 bytes. A change here needs a new
//! [`FORMAT_VERSION`].

use alloc::boxed::Box;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::fmt;

use sha2::{Digest, Sha256};

use super::check::SymbolError;
use super::memory::{
    MAX_ALARMS, MAX_NAMES, MAX_OPS, MAX_PROGRAMS, MAX_TABLE, MAX_TASKS, MAX_TYPES, OUTPUT_BYTES,
};
use super::{
    op, verify, AlarmClass, AlarmText, Alarms, BlockInfo, CaseRange, CaseTable, Elementary, Family,
    Flags, Function, IndexTable, Kind, LineEntry, Lines, Numbered, Op, Place, Program, Symbol,
    Symbols, TaskInfo, TypeDef, TypeId, VerifyError,
};

/// What the compiler makes and the runtime needs. Copies are cheap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub program: Arc<Program>,
    pub symbols: Arc<Symbols>,
    pub lines: Arc<Lines>,
    /// The texts of the alarms. [`Alarms::list`] gives all alarms.
    pub alarms: Arc<Alarms>,
    /// See [`source_hash`].
    pub source_hash: [u8; 32],
}

/// SHA-256 of all source files, given as path and text: for each file, by order of path, the
/// length of the path as 8 bytes, the path, the length of the text as 8 bytes and the text.
/// The order in `files` doesn't matter, and CR LF counts as LF: git may give the same file other
/// line ends on another PC.
pub fn source_hash(files: &[(String, Vec<u8>)]) -> [u8; 32] {
    let mut files: Vec<_> = files.iter().collect();
    files.sort();
    let mut hash = Sha256::new();
    for (path, text) in files {
        let is_kept = |i: &usize| text[*i..].first_chunk() != Some(b"\r\n");
        let text: Vec<u8> = (0..text.len()).filter(is_kept).map(|i| text[i]).collect();
        for part in [path.as_bytes(), &text] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
    }
    hash.finalize().into()
}

pub const FORMAT_VERSION: u16 = 8;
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
    Alarms,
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
            Self::Alarms => f.write_str("the table of alarms is not valid"),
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
        self.alarms.put(&mut out);
        let crc = crc32(&out);
        crc.put(&mut out);
        out
    }

    /// Reads a file and checks everything in it, so what comes out can run. The memory that it
    /// needs is a few times the length of the file, whatever is in there.
    pub fn decode(file: &[u8]) -> Result<Self, ArtifactError> {
        let bytes = file.strip_prefix(&MAGIC).ok_or(ArtifactError::NotPlcb)?;
        let version = bytes.split_first_chunk().ok_or(ArtifactError::Checksum)?;
        let (version, bytes) = (u16::from_le_bytes(*version.0), version.1);
        if version != FORMAT_VERSION {
            return Err(ArtifactError::Version(version));
        }
        let (parts, crc) = bytes.split_last_chunk().ok_or(ArtifactError::Checksum)?;
        let id = u32::from_le_bytes(*crc);
        if crc32(&file[..file.len() - crc.len()]) != id {
            return Err(ArtifactError::Checksum);
        }

        let (source_hash, mut program, symbols, lines, alarms) =
            read(parts).ok_or(ArtifactError::Malformed)?;
        program.id = id;
        verify(&program).map_err(ArtifactError::Program)?;
        let checked = symbols.check(program.data_end);
        checked.map_err(ArtifactError::Symbols)?;
        program
            .set_places(&symbols)
            .map_err(|reason| ArtifactError::Symbols(SymbolError::of(reason)))?;
        let names = symbols.check_standard_names();
        names.map_err(ArtifactError::Symbols)?;
        if !lines.check(program.code.len()) {
            return Err(ArtifactError::Lines);
        }
        // An alarm that runs and isn't in the list would come without anybody seeing it.
        let runs_alarm = |op: &Op| matches!(op, Op::RunAlarm { .. });
        let is_missing = alarms.0.is_empty() && program.code.iter().any(runs_alarm);
        if is_missing || !alarms.check(&symbols) {
            return Err(ArtifactError::Alarms);
        }
        Ok(Self {
            program: Arc::new(program),
            symbols: Arc::new(symbols),
            lines: Arc::new(lines),
            alarms: Arc::new(alarms),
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
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        let from = &mut Reader::new(bytes);
        let symbols = Self::take(from)?;
        from.bytes.is_empty().then_some(symbols)
    }

    /// Whether [`Symbols::decode`] accepts so many (R-12.1.9).
    pub fn is_too_large(&self) -> bool {
        let names = self.types.iter().map(|ty| match ty {
            TypeDef::Elementary(_)
            | TypeDef::Text { .. }
            | TypeDef::Array { .. }
            | TypeDef::Reference { .. } => 0,
            TypeDef::Interface { .. } => 1,
            TypeDef::Enumeration { values, .. } => 1 + values.len(),
            TypeDef::Structure { members, .. } => 1 + members.len(),
        });
        self.types.len() > MAX_TYPES || names.sum::<usize>() + self.roots.len() > MAX_NAMES
    }
}

/// `None` also when something is left at the end.
fn read(bytes: &[u8]) -> Option<([u8; 32], Program, Symbols, Lines, Alarms)> {
    let from = &mut Reader::new(bytes);
    let parts = (
        Part::take(from)?,
        Part::take(from)?,
        Part::take(from)?,
        Part::take(from)?,
        Part::take(from)?,
    );
    from.bytes.is_empty().then_some(parts)
}

/// What is left of a file.
pub(super) struct Reader<'b> {
    bytes: &'b [u8],
    /// How many texts may still come. A text without letters has 4 bytes in the file and many
    /// more in memory.
    texts: usize,
}

impl<'b> Reader<'b> {
    fn new(bytes: &'b [u8]) -> Self {
        // Names of POUs and files, and texts of alarms.
        let texts = 4 * MAX_TABLE;
        Self { bytes, texts }
    }
}

/// Something in the file.
pub(super) trait Part: Sized {
    /// The fewest bytes that it can have, 1 or more.
    const MIN: usize;
    /// The most in one list. Only for what is much larger in memory than in the file.
    const MOST: usize = usize::MAX;
    fn put(&self, out: &mut Vec<u8>);
    /// Takes its bytes from the front. `None` when they are missing or have no meaning.
    fn take(from: &mut Reader) -> Option<Self>;
}

/// What can be an operand of an instruction looks the same elsewhere.
macro_rules! operands {
    ($($ty:ty)*) => {$(
        impl Part for $ty {
            const MIN: usize = <$ty as op::Operand>::LEN;
            fn put(&self, out: &mut Vec<u8>) {
                op::Operand::put(*self, out);
            }
            fn take(from: &mut Reader) -> Option<Self> {
                op::Operand::take(&mut from.bytes)
            }
        }
    )*};
}
operands!(bool u8 u16 u32 u64 i16 i32 i64 Elementary Kind AlarmClass);

/// Bytes without their number in front.
impl<const N: usize> Part for [u8; N] {
    const MIN: usize = N;
    fn put(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(self);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        let (head, rest) = from.bytes.split_first_chunk()?;
        from.bytes = rest;
        Some(*head)
    }
}

impl<T: Part> Part for Vec<T> {
    const MIN: usize = <u32 as Part>::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        put_list(self, out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        let count = u32::take(from)? as usize;
        if count > T::MOST || count > from.bytes.len() / T::MIN {
            return None;
        }
        // The list grows with what is really there: a wrong number reserves nothing.
        let mut items = Vec::with_capacity(count.min(1024));
        for _ in 0..count {
            items.push(T::take(from)?);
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
    fn take(from: &mut Reader) -> Option<Self> {
        Vec::take(from).map(Vec::into_boxed_slice)
    }
}

impl Part for String {
    const MIN: usize = Vec::<u8>::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        put_list(self.as_bytes(), out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        from.texts = from.texts.checked_sub(1)?;
        String::from_utf8(Vec::take(from)?).ok()
    }
}

impl Part for Arc<str> {
    const MIN: usize = String::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        put_list(self.as_bytes(), out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        String::take(from).map(Arc::from)
    }
}

/// One byte tells whether there is one.
impl<T: Part> Part for Option<T> {
    const MIN: usize = bool::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        self.is_some().put(out);
        if let Some(value) = self {
            value.put(out);
        }
    }
    fn take(from: &mut Reader) -> Option<Self> {
        Some(match bool::take(from)? {
            true => Some(T::take(from)?),
            false => None,
        })
    }
}

impl<A: Part, B: Part> Part for (A, B) {
    const MIN: usize = A::MIN + B::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        self.0.put(out);
        self.1.put(out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        Some((A::take(from)?, B::take(from)?))
    }
}

/// The fields one after the other.
macro_rules! fields {
    ($($name:ident $([$most:expr])? { $($field:tt: $ty:ty),* $(; $extra:ident: $value:expr)? })*) => {$(
        impl Part for $name {
            const MIN: usize = 0 $(+ <$ty as Part>::MIN)*;
            $(const MOST: usize = $most;)?
            fn put(&self, out: &mut Vec<u8>) {
                $(self.$field.put(out);)*
            }
            fn take(from: &mut Reader) -> Option<Self> {
                Some(Self { $($field: <$ty as Part>::take(from)?,)* $($extra: $value)? })
            }
        }
    )*};
}
fn take_bounded<T: Part>(from: &mut Reader, most: usize) -> Option<Box<[T]>> {
    let count = u32::take(from)? as usize;
    if count > most.min(T::MOST) || count > from.bytes.len() / T::MIN {
        return None;
    }
    let mut items = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        items.push(T::take(from)?);
    }
    Some(items.into_boxed_slice())
}

impl Part for Program {
    const MIN: usize = 6 * <u32 as Part>::MIN + 11 * <Vec<u8> as Part>::MIN + OUTPUT_BYTES;
    fn put(&self, out: &mut Vec<u8>) {
        self.scan_us.put(out);
        self.steps_per_scan.put(out);
        self.steps_per_slice.put(out);
        self.memory_len.put(out);
        self.data_end.put(out);
        self.frames.put(out);
        self.code.put(out);
        self.marks.put(out);
        self.functions.put(out);
        self.tasks.put(out);
        self.numbers.put(out);
        self.indexes.put(out);
        self.cases.put(out);
        self.blocks.put(out);
        self.families.put(out);
        self.extends.put(out);
        self.image.put(out);
        self.written.put(out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        Some(Self {
            id: 0,
            scan_us: Part::take(from)?,
            steps_per_scan: Part::take(from)?,
            steps_per_slice: Part::take(from)?,
            memory_len: Part::take(from)?,
            data_end: Part::take(from)?,
            frames: Part::take(from)?,
            code: Part::take(from)?,
            marks: take_bounded(from, MAX_OPS.div_ceil(8))?,
            functions: Part::take(from)?,
            tasks: Part::take(from)?,
            numbers: Part::take(from)?,
            indexes: Part::take(from)?,
            cases: Part::take(from)?,
            blocks: Part::take(from)?,
            families: Part::take(from)?,
            extends: Part::take(from)?,
            image: Part::take(from)?,
            written: Part::take(from)?,
        })
    }
}

impl Part for BlockInfo {
    const MIN: usize = <u32 as Part>::MIN + <Box<[u16]> as Part>::MIN;
    const MOST: usize = MAX_TABLE;
    fn put(&self, out: &mut Vec<u8>) {
        self.size.put(out);
        self.is.put(out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        Some(Self {
            size: Part::take(from)?,
            is: take_bounded(from, MAX_TABLE)?,
            at: Box::default(),
        })
    }
}

impl Part for Family {
    const MIN: usize = <Box<[u32]> as Part>::MIN + <u16 as Part>::MIN + <Box<[u16]> as Part>::MIN;
    const MOST: usize = MAX_TABLE;
    fn put(&self, out: &mut Vec<u8>) {
        self.in_outs.put(out);
        self.first.put(out);
        self.functions.put(out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        Some(Self {
            in_outs: take_bounded(from, MAX_TABLE)?,
            first: Part::take(from)?,
            functions: take_bounded(from, MAX_TABLE)?,
        })
    }
}

impl Part for TaskInfo {
    const MIN: usize =
        String::MIN + 3 * <u32 as Part>::MIN + <Box<[u16]> as Part>::MIN + OUTPUT_BYTES;
    const MOST: usize = MAX_TASKS;
    fn put(&self, out: &mut Vec<u8>) {
        self.name.put(out);
        self.every.put(out);
        self.programs.put(out);
        self.written.put(out);
        self.frames.put(out);
        self.refs.put(out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        Some(Self {
            name: Part::take(from)?,
            every: Part::take(from)?,
            programs: take_bounded(from, MAX_PROGRAMS)?,
            written: Part::take(from)?,
            frames: Part::take(from)?,
            refs: Part::take(from)?,
        })
    }
}

fields! {
    Function [MAX_TABLE] {
        name: String, start: u32, end: u32, this_size: u32, window: u32, in_outs: u32,
        refs: Box<[u32]>
    }
    IndexTable { low: i32, count: u32, stride: u32 }
    CaseTable [MAX_TABLE] { unsigned: bool, ranges: Box<[CaseRange]>, other: u32 }
    CaseRange { low: i64, high: i64, to: u32 }
    Symbol { name: String, ty: TypeId, place: Place, flags: Flags }
    TypeId { 0: u32 }
    Numbered [MAX_TABLE] { ty: TypeId, is: Vec<TypeId> }
    Lines { files: Vec<String>, entries: Vec<LineEntry> }
    LineEntry { pc: u32, file: u16, line: u32 }
    AlarmText [MAX_ALARMS as usize] {
        owner: Option<TypeId>, member: u32, class: AlarmClass, text: Arc<str>
    }
    Alarms { 0: Vec<AlarmText> }
}

impl Part for Symbols {
    const MIN: usize = Vec::<TypeDef>::MIN + Vec::<Symbol>::MIN + Vec::<Numbered>::MIN;
    fn put(&self, out: &mut Vec<u8>) {
        self.types.put(out);
        self.roots.put(out);
        self.numbered.put(out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        from.texts = MAX_NAMES;
        let symbols = Self {
            types: Part::take(from)?,
            roots: Part::take(from)?,
            numbered: Part::take(from)?,
        };
        from.texts = 4 * MAX_TABLE;
        Some(symbols)
    }
}

impl Part for Op {
    const MIN: usize = 1;
    const MOST: usize = MAX_OPS;
    fn put(&self, out: &mut Vec<u8>) {
        self.encode(out);
    }
    fn take(from: &mut Reader) -> Option<Self> {
        Op::decode(&mut from.bytes)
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
    fn take(from: &mut Reader) -> Option<Self> {
        Some(match u8::take(from)? {
            0 => Self::Byte(Part::take(from)?),
            1 => Self::Bit(Part::take(from)?, Part::take(from)?),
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
    fn take(from: &mut Reader) -> Option<Self> {
        let bits = u8::take(from)?;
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
    const MOST: usize = MAX_TYPES;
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
            Self::Reference { to } => {
                5u8.put(out);
                to.put(out);
            }
            Self::Interface { name } => {
                6u8.put(out);
                name.put(out);
            }
        }
    }
    fn take(from: &mut Reader) -> Option<Self> {
        Some(match u8::take(from)? {
            0 => Self::Elementary(Part::take(from)?),
            1 => Self::Text {
                max: Part::take(from)?,
            },
            2 => Self::Enumeration {
                name: Part::take(from)?,
                values: Part::take(from)?,
            },
            3 => Self::Structure {
                name: Part::take(from)?,
                kind: Part::take(from)?,
                size: Part::take(from)?,
                members: Part::take(from)?,
            },
            4 => Self::Array {
                bounds: Part::take(from)?,
                element: Part::take(from)?,
                stride: Part::take(from)?,
            },
            5 => Self::Reference {
                to: Part::take(from)?,
            },
            6 => Self::Interface {
                name: Part::take(from)?,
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
