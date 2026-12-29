//! The compiled program, as the compiler makes it and the VM runs it.

use alloc::boxed::Box;
use alloc::string::String;

use super::memory::{INPUT_BYTES, OUTPUT_BYTES};
use super::Op;

/// A program. The verifier must have accepted it before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// CRC-32 of the `.plcb` file. The compiler leaves it 0; `encode` and `decode` know it.
    pub id: u32,
    /// 1 to [`MAX_STEPS_PER_SCAN`](super::memory::MAX_STEPS_PER_SCAN).
    pub steps_per_scan: u32,
    /// Bytes of the whole memory, from the inputs to the end of the frames.
    pub memory_len: u32,
    /// The first byte after the variables that keep their value.
    pub data_end: u32,
    /// Where the frame of the PROGRAM starts. The frames of the functions that it calls follow.
    pub frames: u32,
    /// The most references that all open calls have together.
    pub ref_places: u32,
    pub code: Box<[Op]>,
    /// Each one only calls functions before it. The last one is the PROGRAM.
    pub functions: Box<[Function]>,
    /// For `PUSH_I64` and `PUSH_D`: the bits of the number.
    pub numbers: Box<[u64]>,
    pub indexes: Box<[IndexTable]>,
    pub cases: Box<[CaseTable]>,
    /// The start of the memory from `DATA_START` on: start values of the variables, then the
    /// constants. What follows, with the frames, starts as 0.
    pub image: Box<[u8]>,
    /// Bits of the outputs that the program can write, by byte of `%Q`.
    pub written: [u8; OUTPUT_BYTES],
}

impl Program {
    /// The POU with this instruction.
    pub fn function_at(&self, pc: u32) -> Option<&Function> {
        let after = self.functions.partition_point(|f| f.end <= pc);
        self.functions.get(after)
    }
}

/// A POU: the instructions from `start` up to but not including `end`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub start: u32,
    pub end: u32,
    /// Bytes of an instance. 0 for a FUNCTION and the PROGRAM; a block has at least 1.
    pub this_size: u32,
    /// Bytes that it uses from the start of its frame on: its parameters, its result, its
    /// temporary variables, and the parameters of the functions that it calls.
    pub window: u32,
    /// How many of `refs` are `VAR_IN_OUT`. They come first, and the caller gives them.
    pub in_outs: u32,
    /// For each reference, how many bytes must be behind its address. Each open call has its
    /// own references. The hidden ones start at address 0.
    pub refs: Box<[u32]>,
}

/// One dimension of an array, for `INDEX`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct IndexTable {
    pub low: i32,
    /// 1 or more.
    pub count: u32,
    /// Bytes from one element to the next, 1 or more.
    pub stride: u32,
}

/// The jumps of a `CASE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaseTable {
    /// Compare as unsigned 64-bit numbers: for ULINT and LWORD.
    pub unsigned: bool,
    /// Sorted by value, as signed or unsigned numbers, without overlap.
    pub ranges: Box<[CaseRange]>,
    /// Where to go when no range has the value.
    pub other: u32,
}

/// Both ends belong to the range. For an unsigned table these are the bits of the numbers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CaseRange {
    pub low: i64,
    pub high: i64,
    pub to: u32,
}

/// The inputs and outputs of one scan, by byte of `%I` and `%Q`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct IoBytes {
    pub inputs: [u8; INPUT_BYTES],
    pub outputs: [u8; OUTPUT_BYTES],
}

impl Default for IoBytes {
    fn default() -> Self {
        Self {
            inputs: [0; INPUT_BYTES],
            outputs: [0; OUTPUT_BYTES],
        }
    }
}
