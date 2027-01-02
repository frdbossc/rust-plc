//! The instructions. One table gives each instruction its code and operands; [`Op::effect`],
//! [`Op::flow`], [`Op::static_access`] and [`Op::steps`] say the rest. The compiler, the
//! verifier and the VM all use these.
//!
//! What an instruction does is in section 4 of `docs/design/language.md`. The value on top of the
//! stack is the last one in every list here.

use alloc::vec::Vec;
use core::fmt;

use super::blocks::Block;
use super::memory::{MAX_INPUTS, MAX_TEXT};

/// Something that stands behind the code of an instruction in the file.
pub(crate) trait Operand: Sized {
    /// Bytes in the file.
    const LEN: usize;
    fn put(self, out: &mut Vec<u8>);
    /// Takes its bytes from the front. `None` when they are missing or have no meaning.
    fn take(bytes: &mut &[u8]) -> Option<Self>;
    /// Writes it as in the text form of a program.
    fn show(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result;
}

macro_rules! number_operands {
    ($($ty:ty)*) => {$(
        impl Operand for $ty {
            const LEN: usize = size_of::<$ty>();
            fn put(self, out: &mut Vec<u8>) {
                out.extend_from_slice(&self.to_le_bytes());
            }
            fn take(bytes: &mut &[u8]) -> Option<Self> {
                let (head, rest) = bytes.split_first_chunk()?;
                *bytes = rest;
                Some(Self::from_le_bytes(*head))
            }
            fn show(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(self, f)
            }
        }
    )*};
}
number_operands!(u8 u16 u32 u64 i16 i32 i64);

impl Operand for bool {
    const LEN: usize = 1;
    fn put(self, out: &mut Vec<u8>) {
        out.push(u8::from(self));
    }
    fn take(bytes: &mut &[u8]) -> Option<Self> {
        match u8::take(bytes)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    fn show(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if *self { "TRUE" } else { "FALSE" })
    }
}

/// An enum without data that is an operand of one byte: its position in the list.
macro_rules! operand_enum {
    ($(#[$doc:meta])* $name:ident { $($(#[$vdoc:meta])* $variant:ident,)* }) => {
        $(#[$doc])*
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum $name { $($(#[$vdoc])* $variant,)* }

        impl $name {
            /// In the order of their numbers in the file.
            pub const ALL: &[$name] = &[$($name::$variant,)*];
        }

        impl $crate::op::Operand for $name {
            const LEN: usize = 1;
            fn put(self, out: &mut alloc::vec::Vec<u8>) {
                out.push(self as u8);
            }
            fn take(bytes: &mut &[u8]) -> Option<Self> {
                let number = <u8 as $crate::op::Operand>::take(bytes)?;
                Self::ALL.get(usize::from(number)).copied()
            }
            fn show(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(&alloc::format!("{self:?}").to_uppercase())
            }
        }
    };
}
pub(crate) use operand_enum;

operand_enum! {
    /// How a value is stored in memory. ULINT, LWORD, LINT and TIME are all `I64`: the same bits.
    MemType { Bool, I8, U8, I16, U16, I32, U32, I64, F32, F64, }
}

operand_enum! {
    /// The type whose range an integer result gets. BYTE is `U8` and so on, TIME is `I64`.
    IntType { I8, U8, I16, U16, I32, U32, I64, U64, }
}

operand_enum! {
    Cmp { Eq, Ne, Lt, Le, Gt, Ge, }
}

operand_enum! {
    Math1 { Neg, Abs, Sqrt, Ln, Log, Exp, Sin, Cos, Tan, Asin, Acos, Atan, }
}

operand_enum! {
    /// The order of the operands: `Pow` base and exponent, `Atan2` Y and X.
    Math2 { Add, Sub, Mul, Div, Min, Max, Pow, Atan2, }
}

operand_enum! {
    /// `LIMIT(MN, IN, MX)`, `NORM_X(MIN, VALUE, MAX)` and `SCALE_X(MIN, VALUE, MAX)`.
    Math3 { Limit, Norm, Scale, }
}

impl MemType {
    /// Bytes in memory.
    pub const fn size(self) -> u32 {
        match self {
            Self::Bool | Self::I8 | Self::U8 => 1,
            Self::I16 | Self::U16 => 2,
            Self::I32 | Self::U32 | Self::F32 => 4,
            Self::I64 | Self::F64 => 8,
        }
    }

    /// The type on the stack.
    pub const fn slot(self) -> Slot {
        match self {
            Self::Bool => Slot::B,
            Self::F32 => Slot::F,
            Self::F64 => Slot::D,
            _ => Slot::I,
        }
    }
}

impl IntType {
    pub const fn bits(self) -> u32 {
        match self {
            Self::I8 | Self::U8 => 8,
            Self::I16 | Self::U16 => 16,
            Self::I32 | Self::U32 => 32,
            Self::I64 | Self::U64 => 64,
        }
    }

    pub const fn is_signed(self) -> bool {
        matches!(self, Self::I8 | Self::I16 | Self::I32 | Self::I64)
    }
}

/// The type of a value on the stack. Only the verifier and the compiler know it.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Slot {
    /// 0 or 1.
    B,
    /// An integer, bit string, enumeration or TIME, extended to 64 bits.
    I,
    /// A REAL.
    F,
    /// An LREAL.
    D,
}

/// What an instruction takes from the stack.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Take {
    Is(Slot),
    /// Any [`Slot`]. All `Any` of one instruction have the same type.
    Any,
    /// An address with this much memory behind it.
    Address(Need),
}

/// The memory that must be behind an address.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Need {
    /// At least this many bytes.
    Bytes(u32),
    /// More than this many bytes.
    MoreThan(u32),
    /// `count * stride` of this entry of `Program::indexes`.
    Array(u16),
    /// The length of this reference of the current function.
    Ref(u16),
    /// `this_size` of this function.
    Instance(u16),
    /// `size` of this entry of `Program::blocks`.
    Block(u16),
}

/// What an instruction puts on the stack.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Give {
    Is(Slot),
    /// The type of the [`Take::Any`] of this instruction.
    Any,
    Address(Reach),
}

/// How much memory is behind a new address.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Reach {
    /// `memory_len` minus this.
    Memory(u32),
    /// `this_size` of the current function minus this.
    This(u32),
    /// `window` of the current function minus this.
    Frame(u32),
    /// What was behind the address that was taken, minus this.
    Rest(u32),
    /// What was behind the address that was taken, minus `(count - 1) * stride` of this entry
    /// of `Program::indexes`.
    Element(u16),
    /// The length of this reference of the current function.
    Ref(u16),
    /// Preserves the exact number of bytes behind the address that was taken.
    Same,
    /// So many, which the VM checks when it runs.
    Bytes(u32),
}

/// The most values that one instruction takes: `MUX` with all its inputs.
pub const MAX_TAKES: usize = MAX_INPUTS as usize + 1;

/// What an instruction does to the stack when the next instruction follows.
#[derive(Copy, Clone, Debug)]
pub struct Effect {
    takes: [Take; MAX_TAKES],
    taken: usize,
    gives: [Give; 2],
    given: usize,
}

impl Effect {
    fn new(takes: &[Take], gives: &[Give]) -> Self {
        let mut effect = Self {
            takes: [Take::Any; MAX_TAKES],
            taken: takes.len(),
            gives: [Give::Any; 2],
            given: gives.len(),
        };
        effect.takes[..takes.len()].copy_from_slice(takes);
        effect.gives[..gives.len()].copy_from_slice(gives);
        effect
    }

    /// The last one is on top.
    pub fn takes(&self) -> &[Take] {
        &self.takes[..self.taken]
    }

    /// The last one is on top.
    pub fn gives(&self) -> &[Give] {
        &self.gives[..self.given]
    }
}

/// Which instruction runs next.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Flow {
    Next,
    /// `RET`.
    Return,
    Jump(u32),
    /// The next one, or `to`. With `keeps`, the jump leaves the B on the stack that the
    /// instruction otherwise takes: `AND_JUMP` and `OR_JUMP`.
    Branch {
        to: u32,
        keeps: bool,
    },
    /// By this entry of `Program::cases`.
    Case(u16),
}

/// Where the place in an instruction counts from.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Within {
    /// The start of the memory.
    Memory,
    /// The current instance.
    This,
    /// The frame of the current function.
    Frame,
}

/// An access whose place is in the instruction itself.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct StaticAccess {
    pub within: Within,
    pub at: u32,
    /// `at + len` must be inside. For `ADDR`, `ADDR_THIS` and `ADDR_FRAME` this is 1.
    pub len: u32,
}

macro_rules! ops {
    ($($(#[$doc:meta])* $code:literal $text:literal $name:ident $({ $($field:ident: $ty:ty),* })?;)*) => {
        /// One instruction.
        ///
        /// `at` is an address, `offset` counts from the start of an instance or frame, `by` is how
        /// far the frame of the called function is from this one, `to` is the number of an
        /// instruction. `unsigned` is true for ULINT and LWORD only; all smaller types fit
        /// in a signed 64-bit number. `dst`, `src`, `a` and `b` of the string instructions are
        /// maximum lengths, 1 to 254.
        #[derive(Copy, Clone, Debug, PartialEq, Eq)]
        pub enum Op { $($(#[$doc])* $name $({ $($field: $ty),* })?,)* }

        /// Code, name and length in the file of every instruction, in the order of the codes.
        pub const OPS: &[OpInfo] = &[$(OpInfo {
            code: $code,
            name: $text,
            len: 1 $($(+ <$ty as Operand>::LEN)*)?,
        },)*];

        impl Op {
            /// The first byte of the instruction in the file.
            pub const fn code(&self) -> u8 {
                match self { $(Self::$name $({ $($field: _),* })? => $code,)* }
            }

            /// As in the design, such as `AND_JUMP`.
            pub const fn name(&self) -> &'static str {
                match self { $(Self::$name $({ $($field: _),* })? => $text,)* }
            }

            /// Adds the instruction as it stands in the file.
            pub fn encode(self, out: &mut Vec<u8>) {
                out.push(self.code());
                match self { $(Self::$name $({ $($field),* })? => { $($($field.put(out);)*)? })* }
            }

            /// Takes one instruction from the front. `None` when the bytes end too early, or when
            /// the code or an operand has no meaning. The numbers aren't checked: that is
            /// [`Op::operands_ok`] and the verifier.
            pub fn decode(bytes: &mut &[u8]) -> Option<Op> {
                Some(match u8::take(bytes)? {
                    $($code => Self::$name $({ $($field: <$ty as Operand>::take(bytes)?),* })?,)*
                    _ => return None,
                })
            }
        }

        /// The name and the operands, such as `LOAD I16 192`.
        impl fmt::Display for Op {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.name())?;
                match self {
                    $(Self::$name $({ $($field),* })? => {
                        $($(f.write_str(" ")?; $field.show(f)?;)*)?
                    })*
                }
                Ok(())
            }
        }
    };
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OpInfo {
    pub code: u8,
    pub name: &'static str,
    /// Bytes in the file, with the code.
    pub len: usize,
}

ops! {
    0x00 "RET" Ret;
    0x01 "JUMP" Jump { to: u32 };
    0x02 "JUMP_F" JumpF { to: u32 };
    0x03 "JUMP_T" JumpT { to: u32 };
    0x04 "AND_JUMP" AndJump { to: u32 };
    0x05 "OR_JUMP" OrJump { to: u32 };
    0x06 "CASE" Case { table: u16 };
    0x07 "CALL" Call { function: u16, by: u32 };
    0x08 "CALL_FB" CallFb { function: u16, by: u32 };
    0x09 "CALL_V" CallV { family: u16, by: u32 };

    0x10 "PUSH_B" PushB { value: bool };
    0x11 "PUSH_I" PushI { value: i32 };
    0x12 "PUSH_I64" PushI64 { number: u32 };
    /// The bits of the REAL, so that instructions with NaN can be compared.
    0x13 "PUSH_F" PushF { bits: u32 };
    0x14 "PUSH_D" PushD { number: u32 };
    0x15 "ADDR" Addr { at: u32 };
    0x16 "ADDR_THIS" AddrThis { offset: u32 };
    0x17 "OFFSET" Offset { offset: u32 };
    0x18 "INDEX" Index { table: u16 };
    0x19 "REF_GET" RefGet { slot: u16 };
    0x1A "REF_SET" RefSet { slot: u16 };
    0x1B "DROP" Drop;
    0x1C "ADDR_FRAME" AddrFrame { offset: u32 };
    0x1D "REF_ARG" RefArg { slot: u16 };
    0x1E "AS_BLOCK" AsBlock { block: u16 };
    /// The address on the stack, with its number, becomes a value that a variable can hold.
    0x1F "TO_REF" ToRef;

    0x20 "LOAD" Load { ty: MemType, at: u32 };
    0x21 "LOAD_THIS" LoadThis { ty: MemType, offset: u32 };
    0x22 "LOAD_AT" LoadAt { ty: MemType };
    0x23 "STORE" Store { ty: MemType, at: u32 };
    0x24 "STORE_THIS" StoreThis { ty: MemType, offset: u32 };
    0x25 "STORE_AT" StoreAt { ty: MemType };
    0x26 "COPY" Copy { len: u32 };
    0x27 "ZERO" Zero { len: u32 };
    0x28 "LOAD_FRAME" LoadFrame { ty: MemType, offset: u32 };
    0x29 "STORE_FRAME" StoreFrame { ty: MemType, offset: u32 };
    /// A reference or interface becomes the address of what it points to. That must be a variable
    /// that can be used as `kind`, a type of the symbols, and have `len` bytes.
    0x2A "DEREF" Deref { kind: u16, len: u32 };
    /// The same reference or interface when it can be used as `kind`, otherwise `NULL`.
    0x2B "CAST" Cast { kind: u16 };

    0x30 "ADD" Add { ty: IntType };
    0x31 "SUB" Sub { ty: IntType };
    0x32 "MUL" Mul { ty: IntType };
    0x33 "DIV" Div { ty: IntType };
    0x34 "MOD" Mod { ty: IntType };
    0x35 "NEG" Neg { ty: IntType };
    0x36 "ABS" Abs { ty: IntType };
    0x37 "WRAP" Wrap { ty: IntType };
    0x38 "CMP_I" CmpI { cmp: Cmp, unsigned: bool };
    0x39 "MIN_I" MinI { unsigned: bool };
    0x3A "MAX_I" MaxI { unsigned: bool };
    0x3B "LIMIT_I" LimitI { unsigned: bool };

    0x40 "NOT_B" NotB;
    0x41 "AND_B" AndB;
    0x42 "OR_B" OrB;
    0x43 "XOR_B" XorB;
    0x44 "NOT_I" NotI { ty: IntType };
    0x45 "AND_I" AndI;
    0x46 "OR_I" OrI;
    0x47 "XOR_I" XorI;
    0x48 "SHL" Shl { ty: IntType };
    0x49 "SHR" Shr { ty: IntType };
    0x4A "ROL" Rol { ty: IntType };
    0x4B "ROR" Ror { ty: IntType };
    0x4C "BIT_GET" BitGet { bit: u8 };
    0x4D "BIT_SET" BitSet { bit: u8 };

    0x50 "MATH1_F" Math1F { math: Math1 };
    0x51 "MATH1_D" Math1D { math: Math1 };
    0x52 "MATH2_F" Math2F { math: Math2 };
    0x53 "MATH2_D" Math2D { math: Math2 };
    0x54 "MATH3_F" Math3F { math: Math3 };
    0x55 "MATH3_D" Math3D { math: Math3 };
    0x56 "CMP_F" CmpF { cmp: Cmp };
    0x57 "CMP_D" CmpD { cmp: Cmp };

    0x60 "I_TO_F" IToF { unsigned: bool };
    0x61 "I_TO_D" IToD { unsigned: bool };
    0x62 "F_TO_D" FToD;
    0x63 "D_TO_F" DToF;
    0x64 "F_TO_I" FToI { ty: IntType };
    0x65 "D_TO_I" DToI { ty: IntType };
    0x66 "F_TRUNC" FTrunc;
    0x67 "D_TRUNC" DTrunc;
    0x68 "B_TO_I" BToI;
    0x69 "I_TO_B" IToB;

    0x70 "SELECT" Select;
    0x71 "MUX" Mux { inputs: u8 };
    0x72 "LOOP_TEST" LoopTest { ty: IntType };
    0x73 "LOOP_NEXT" LoopNext { ty: IntType };

    0x80 "STR_COPY" StrCopy { dst: u8, src: u8 };
    0x81 "STR_CMP" StrCmp { cmp: Cmp, a: u8, b: u8 };
    0x82 "STR_LEN" StrLen { src: u8 };
    0x83 "STR_FIND" StrFind { a: u8, b: u8 };
    0x84 "STR_LEFT" StrLeft { dst: u8, src: u8 };
    0x85 "STR_RIGHT" StrRight { dst: u8, src: u8 };
    0x86 "STR_MID" StrMid { dst: u8, src: u8 };
    0x87 "STR_CONCAT" StrConcat { dst: u8, a: u8, b: u8 };
    0x88 "STR_INSERT" StrInsert { dst: u8, a: u8, b: u8 };
    0x89 "STR_DELETE" StrDelete { dst: u8, src: u8 };
    0x8A "STR_REPLACE" StrReplace { dst: u8, a: u8, b: u8 };
    0x8B "I_TO_STR" IToStr { dst: u8, unsigned: bool };
    0x8C "B_TO_STR" BToStr { dst: u8 };
    0x8D "F_TO_STR" FToStr { dst: u8 };
    0x8E "D_TO_STR" DToStr { dst: u8 };
    0x8F "STR_TO_I" StrToI { src: u8, ty: IntType };
    0x90 "STR_TO_B" StrToB { src: u8 };
    0x91 "STR_TO_F" StrToF { src: u8 };
    0x92 "STR_TO_D" StrToD { src: u8 };

    0xA0 "BLOCK" RunBlock { block: Block };
    0xA1 "NOW" Now;
    0xA2 "ALARM" RunAlarm { needs_ack: bool };
}

const _: () = assert!(size_of::<Op>() == 8);

impl Op {
    /// What it takes from the stack and puts back, when the next instruction follows. The
    /// `VAR_IN_OUT` of a call aren't on the stack: `REF_ARG` hands them on.
    pub fn effect(&self) -> Effect {
        const TB: Take = Take::Is(Slot::B);
        const TI: Take = Take::Is(Slot::I);
        const TF: Take = Take::Is(Slot::F);
        const TD: Take = Take::Is(Slot::D);
        const B: &[Give] = &[Give::Is(Slot::B)];
        const I: &[Give] = &[Give::Is(Slot::I)];
        const F: &[Give] = &[Give::Is(Slot::F)];
        const D: &[Give] = &[Give::Is(Slot::D)];
        const NONE: &[Give] = &[];

        let bytes = |len: u32| Take::Address(Need::Bytes(len));
        // A string takes one byte more, for its length.
        let text = |max: u8| Take::Address(Need::Bytes(u32::from(max) + 1));
        let e = Effect::new;

        match *self {
            Self::Ret | Self::Jump { .. } | Self::Call { .. } => e(&[], NONE),
            Self::JumpF { .. }
            | Self::JumpT { .. }
            | Self::AndJump { .. }
            | Self::OrJump { .. } => e(&[TB], NONE),
            Self::Case { .. } => e(&[TI], NONE),
            Self::CallFb { function, .. } => e(&[Take::Address(Need::Instance(function))], NONE),
            Self::CallV { .. } => e(&[bytes(1)], NONE),

            Self::PushB { .. } => e(&[], B),
            Self::PushI { .. } | Self::PushI64 { .. } | Self::Now => e(&[], I),
            Self::PushF { .. } => e(&[], F),
            Self::PushD { .. } => e(&[], D),
            Self::Addr { at } => e(&[], &[Give::Address(Reach::Memory(at))]),
            Self::AddrThis { offset } => e(&[], &[Give::Address(Reach::This(offset))]),
            Self::AddrFrame { offset } => e(&[], &[Give::Address(Reach::Frame(offset))]),
            Self::Offset { offset } => e(
                &[Take::Address(Need::MoreThan(offset))],
                &[Give::Address(Reach::Rest(offset))],
            ),
            Self::Index { table } => e(
                &[Take::Address(Need::Array(table)), TI],
                &[Give::Address(Reach::Element(table))],
            ),
            Self::RefGet { slot } => e(&[], &[Give::Address(Reach::Ref(slot))]),
            Self::RefSet { slot } => e(&[Take::Address(Need::Ref(slot))], NONE),
            Self::RefArg { .. } => e(&[bytes(1)], NONE),
            Self::AsBlock { block } => e(
                &[Take::Address(Need::Block(block))],
                &[Give::Address(Reach::Same)],
            ),
            Self::ToRef => e(&[bytes(1)], I),
            Self::Deref { len, .. } => e(&[TI], &[Give::Address(Reach::Bytes(len))]),
            Self::Cast { .. } => e(&[TI], I),
            Self::Drop => e(&[Take::Any], NONE),

            Self::Load { ty, .. } | Self::LoadThis { ty, .. } | Self::LoadFrame { ty, .. } => {
                e(&[], &[Give::Is(ty.slot())])
            }
            Self::LoadAt { ty } => e(&[bytes(ty.size())], &[Give::Is(ty.slot())]),
            Self::Store { ty, .. } | Self::StoreThis { ty, .. } | Self::StoreFrame { ty, .. } => {
                e(&[Take::Is(ty.slot())], NONE)
            }
            Self::StoreAt { ty } => e(&[Take::Is(ty.slot()), bytes(ty.size())], NONE),
            Self::Copy { len } => e(&[bytes(len), bytes(len)], NONE),
            Self::Zero { len } => e(&[bytes(len)], NONE),

            Self::Add { .. }
            | Self::Sub { .. }
            | Self::Mul { .. }
            | Self::Div { .. }
            | Self::Mod { .. }
            | Self::MinI { .. }
            | Self::MaxI { .. }
            | Self::AndI
            | Self::OrI
            | Self::XorI
            | Self::Shl { .. }
            | Self::Shr { .. }
            | Self::Rol { .. }
            | Self::Ror { .. } => e(&[TI, TI], I),
            Self::Neg { .. } | Self::Abs { .. } | Self::Wrap { .. } | Self::NotI { .. } => {
                e(&[TI], I)
            }
            Self::CmpI { .. } => e(&[TI, TI], B),
            Self::LimitI { .. } => e(&[TI, TI, TI], I),
            Self::NotB => e(&[TB], B),
            Self::AndB | Self::OrB | Self::XorB => e(&[TB, TB], B),
            Self::BitGet { .. } => e(&[TI], B),
            Self::BitSet { .. } => e(&[TB, TI], I),

            Self::Math1F { .. } => e(&[TF], F),
            Self::Math1D { .. } => e(&[TD], D),
            Self::Math2F { .. } => e(&[TF, TF], F),
            Self::Math2D { .. } => e(&[TD, TD], D),
            Self::Math3F { .. } => e(&[TF, TF, TF], F),
            Self::Math3D { .. } => e(&[TD, TD, TD], D),
            Self::CmpF { .. } => e(&[TF, TF], B),
            Self::CmpD { .. } => e(&[TD, TD], B),

            Self::IToF { .. } => e(&[TI], F),
            Self::IToD { .. } => e(&[TI], D),
            Self::FToD => e(&[TF], D),
            Self::DToF => e(&[TD], F),
            Self::FToI { .. } | Self::FTrunc => e(&[TF], I),
            Self::DToI { .. } | Self::DTrunc => e(&[TD], I),
            Self::BToI => e(&[TB], I),
            Self::IToB => e(&[TI], B),

            Self::Select => e(&[TB, Take::Any, Take::Any], &[Give::Any]),
            Self::Mux { inputs } => {
                let mut takes = [Take::Any; MAX_TAKES];
                takes[0] = TI;
                let taken = (usize::from(inputs) + 1).min(MAX_TAKES);
                e(&takes[..taken], &[Give::Any])
            }
            Self::LoopTest { .. } => e(&[TI, TI, TI], B),
            Self::LoopNext { .. } => e(&[TI, TI, TI], &[Give::Is(Slot::B), Give::Is(Slot::I)]),

            Self::StrCopy { dst, src } => e(&[text(src), text(dst)], NONE),
            Self::StrCmp { a, b, .. } => e(&[text(a), text(b)], B),
            Self::StrLen { src } => e(&[text(src)], I),
            Self::StrFind { a, b } => e(&[text(a), text(b)], I),
            Self::StrLeft { dst, src } | Self::StrRight { dst, src } => {
                e(&[text(src), TI, text(dst)], NONE)
            }
            Self::StrMid { dst, src } | Self::StrDelete { dst, src } => {
                e(&[text(src), TI, TI, text(dst)], NONE)
            }
            Self::StrConcat { dst, a, b } => e(&[text(a), text(b), text(dst)], NONE),
            Self::StrInsert { dst, a, b } => e(&[text(a), text(b), TI, text(dst)], NONE),
            Self::StrReplace { dst, a, b } => e(&[text(a), text(b), TI, TI, text(dst)], NONE),
            Self::IToStr { dst, .. } => e(&[TI, text(dst)], NONE),
            Self::BToStr { dst } => e(&[TB, text(dst)], NONE),
            Self::FToStr { dst } => e(&[TF, text(dst)], NONE),
            Self::DToStr { dst } => e(&[TD, text(dst)], NONE),
            Self::StrToI { src, .. } => e(&[text(src)], I),
            Self::StrToB { src } => e(&[text(src)], B),
            Self::StrToF { src } => e(&[text(src)], F),
            Self::StrToD { src } => e(&[text(src)], D),

            Self::RunBlock { block } => e(&[bytes(block.size())], NONE),
            Self::RunAlarm { .. } => e(&[bytes(Block::Alarm.size())], NONE),
        }
    }

    /// Which instruction runs next.
    pub const fn flow(&self) -> Flow {
        match *self {
            Self::Ret => Flow::Return,
            Self::Jump { to } => Flow::Jump(to),
            Self::JumpF { to } | Self::JumpT { to } => Flow::Branch { to, keeps: false },
            Self::AndJump { to } | Self::OrJump { to } => Flow::Branch { to, keeps: true },
            Self::Case { table } => Flow::Case(table),
            _ => Flow::Next,
        }
    }

    /// The memory that the instruction names itself.
    pub const fn static_access(&self) -> Option<StaticAccess> {
        let (within, at, len) = match *self {
            Self::Load { ty, at } | Self::Store { ty, at } => (Within::Memory, at, ty.size()),
            Self::LoadThis { ty, offset } | Self::StoreThis { ty, offset } => {
                (Within::This, offset, ty.size())
            }
            Self::LoadFrame { ty, offset } | Self::StoreFrame { ty, offset } => {
                (Within::Frame, offset, ty.size())
            }
            Self::Addr { at } => (Within::Memory, at, 1),
            Self::AddrThis { offset } => (Within::This, offset, 1),
            Self::AddrFrame { offset } => (Within::Frame, offset, 1),
            _ => return None,
        };
        Some(StaticAccess { within, at, len })
    }

    /// Whether the numbers that need nothing else to be checked are in their range: bits,
    /// lengths and the inputs of `MUX`. `ALARM` has an instruction of its own.
    pub fn operands_ok(&self) -> bool {
        let text = |max: u8| (1..=MAX_TEXT).contains(&max);
        match *self {
            Self::Copy { len } | Self::Zero { len } | Self::Deref { len, .. } => len > 0,
            Self::BitGet { bit } | Self::BitSet { bit } => bit < 64,
            Self::Mux { inputs } => (1..=MAX_INPUTS).contains(&inputs),
            Self::RunBlock { block } => block != Block::Alarm,
            Self::StrCopy { dst, src }
            | Self::StrLeft { dst, src }
            | Self::StrRight { dst, src }
            | Self::StrMid { dst, src }
            | Self::StrDelete { dst, src } => text(dst) && text(src),
            Self::StrCmp { a, b, .. } | Self::StrFind { a, b } => text(a) && text(b),
            Self::StrConcat { dst, a, b }
            | Self::StrInsert { dst, a, b }
            | Self::StrReplace { dst, a, b } => text(dst) && text(a) && text(b),
            Self::StrLen { src: max }
            | Self::StrToI { src: max, .. }
            | Self::StrToB { src: max }
            | Self::StrToF { src: max }
            | Self::StrToD { src: max }
            | Self::IToStr { dst: max, .. }
            | Self::BToStr { dst: max }
            | Self::FToStr { dst: max }
            | Self::DToStr { dst: max } => text(max),
            _ => true,
        }
    }

    /// What it takes from the step budget of the scan.
    pub const fn steps(&self) -> u32 {
        const fn texts(a: u8, b: u8, c: u8) -> u32 {
            8 + (a as u32 + b as u32 + c as u32) / 16
        }
        match *self {
            Self::Copy { len } | Self::Zero { len } => 1 + len / 64,
            Self::Case { .. } | Self::RunBlock { .. } | Self::RunAlarm { .. } => 4,
            Self::Math1F { math } | Self::Math1D { math } => match math {
                Math1::Neg | Math1::Abs => 1,
                Math1::Sqrt => 2,
                _ => 16,
            },
            Self::Math2F { math } | Self::Math2D { math } => match math {
                Math2::Pow | Math2::Atan2 => 16,
                _ => 1,
            },
            Self::StrFind { a, b } => 8 + a as u32 * b as u32 / 64,
            Self::StrCopy { dst, src }
            | Self::StrLeft { dst, src }
            | Self::StrRight { dst, src }
            | Self::StrMid { dst, src }
            | Self::StrDelete { dst, src } => texts(dst, src, 0),
            Self::StrConcat { dst, a, b }
            | Self::StrInsert { dst, a, b }
            | Self::StrReplace { dst, a, b } => texts(dst, a, b),
            Self::StrCmp { a, b, .. } => texts(a, b, 0),
            Self::StrLen { .. } => 1,
            Self::IToStr { .. }
            | Self::BToStr { .. }
            | Self::FToStr { .. }
            | Self::DToStr { .. }
            | Self::StrToI { .. }
            | Self::StrToB { .. }
            | Self::StrToF { .. }
            | Self::StrToD { .. } => 64,
            _ => 1,
        }
    }
}
