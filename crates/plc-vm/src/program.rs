//! The compiled program, as the compiler makes it and the VM runs it.

use alloc::boxed::Box;
use alloc::string::String;

use super::memory::{INPUT_BYTES, OUTPUT_BYTES};
use super::{Op, Run};

/// A task: when it starts, which PROGRAMs it runs, which outputs it writes, and how much frame
/// memory and reference space its open calls need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskInfo {
    pub name: String,
    /// Starts a run every `every` scans (`1..=MAX_TASK_EVERY`).
    pub every: u32,
    /// Indices into `Program::functions` for the PROGRAMs of this task, in run order.
    pub programs: Box<[u16]>,
    /// Bits of `%Q` that this task can write, by byte of `%Q`.
    pub written: [u8; OUTPUT_BYTES],
    /// Bytes of frame memory reserved for this task (multiple of 8).
    pub frames: u32,
    /// Most references that all open calls of this task have together.
    pub refs: u32,
}

/// A program. The verifier must have accepted it before it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// CRC-32 of the `.plcb` file. The compiler leaves it 0; `encode` and `decode` know it.
    pub id: u32,
    /// Scan time in microseconds (`MIN_SCAN_US..=MAX_SCAN_US`).
    pub scan_us: u32,
    /// 1 to [`MAX_STEPS_PER_SCAN`](super::memory::MAX_STEPS_PER_SCAN).
    pub steps_per_scan: u32,
    /// Shared step budget per scan for slow tasks (`every > 1`),
    /// 1 to [`MAX_STEPS_PER_SCAN`](super::memory::MAX_STEPS_PER_SCAN).
    pub steps_per_slice: u32,
    /// Bytes of the whole memory, from the inputs to the end of the frames.
    pub memory_len: u32,
    /// The first byte after the variables that keep their value.
    pub data_end: u32,
    /// Where the frames area starts. Each task gets its own slice of `task.frames` bytes here.
    pub frames: u32,
    pub code: Box<[Op]>,
    /// Bitset, 1 bit per instruction: `marks.len() == code.len().div_ceil(8)`,
    /// bit `pc & 7` of `marks[pc >> 3]`.
    pub marks: Box<[u8]>,
    /// Each one only calls functions before it.
    pub functions: Box<[Function]>,
    /// Tasks in `machine.toml` order (1 to [`MAX_TASKS`](super::memory::MAX_TASKS)).
    pub tasks: Box<[TaskInfo]>,
    /// For `PUSH_I64` and `PUSH_D`: the bits of the number.
    pub numbers: Box<[u64]>,
    pub indexes: Box<[IndexTable]>,
    pub cases: Box<[CaseTable]>,
    /// The types that `AS_BLOCK`, `CALL_V` and references know, by number. The symbols have the
    /// same ones in [`Symbols::numbered`](super::Symbols::numbered).
    pub blocks: Box<[BlockInfo]>,
    /// Virtual dispatch families (`CALL_V`).
    pub families: Box<[Family]>,
    /// A block and the one that it extends, by name: for the message of a fault in a method that
    /// another block has written.
    pub extends: Box<[(String, String)]>,
    /// The start of the memory from `DATA_START` on: start values of the variables, then the
    /// constants. What follows, with the frames, starts as 0.
    pub image: Box<[u8]>,
    /// Bits of the outputs that the program can write, by byte of `%Q` (union of all tasks).
    pub written: [u8; OUTPUT_BYTES],
}

impl Program {
    /// The POU with this instruction.
    pub fn function_at(&self, pc: u32) -> Option<&Function> {
        let after = self.functions.partition_point(|f| f.end <= pc);
        self.functions.get(after)
    }

    /// Whether the block with this name is `base` or extends it, directly or through others.
    pub fn is_a(&self, block: &str, base: &str) -> bool {
        let mut name = block;
        // At most 16 in a right file. A wrong one could have a circle.
        for _ in 0..=self.extends.len() {
            if name.eq_ignore_ascii_case(base) {
                return true;
            }
            let mut all = self.extends.iter();
            match all.find(|(block, _)| block.eq_ignore_ascii_case(name)) {
                Some((_, base)) => name = base,
                None => return false,
            }
        }
        false
    }

    /// Whether instruction `pc` is a mark where a slow task may pause (R-16.3.1).
    pub fn is_mark(&self, pc: usize) -> bool {
        self.marks
            .get(pc >> 3)
            .is_some_and(|byte| (byte >> (pc & 7)) & 1 != 0)
    }

    /// Where the frame slice of `task` starts in memory.
    pub fn task_frame_start(&self, task: usize) -> u32 {
        let offset = self
            .tasks
            .get(..task)
            .unwrap_or(&self.tasks)
            .iter()
            .fold(0u32, |sum, info| sum.wrapping_add(info.frames));
        self.frames.wrapping_add(offset)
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

/// Sentinel in [`Family::functions`] meaning a block has no function in this family.
pub const NO_FUNCTION: u16 = u16::MAX;

/// A type that something can point to: a block, or another type that has a `REF_TO`. With its
/// size, and the blocks and interfaces that it can be used as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockInfo {
    pub size: u32,
    /// Sorted strictly ascending, no duplicates: types of the symbols.
    pub is: Box<[u16]>,
    /// Where each variable of this type stands, sorted. Not in the file:
    /// [`Program::set_places`] works it out from the symbols.
    pub at: Box<[Run]>,
}

/// A virtual dispatch family: one for each method, GET, SET, or body that can have versions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Family {
    /// Byte length of each `VAR_IN_OUT` parameter.
    pub in_outs: Box<[u32]>,
    /// First block number in `functions`.
    pub first: u16,
    /// Function index for block `first + i`, or [`NO_FUNCTION`] (`u16::MAX`) for none.
    pub functions: Box<[u16]>,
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
