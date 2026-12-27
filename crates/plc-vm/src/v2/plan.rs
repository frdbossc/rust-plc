//! What to copy from the memory of the old program to that of the new one.

use alloc::boxed::Box;

/// Most ranges in a plan, so that the copy in the scan stays short.
pub const MAX_COPY_RANGES: usize = 16_384;

/// Bytes that keep their value. Addresses in the memory of the old and the new program.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct CopyRange {
    pub from: u32,
    pub to: u32,
    pub len: u32,
}

/// Made outside the scan, carried out by [`Machine::take_over`](super::Machine::take_over).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CopyPlan {
    pub ranges: Box<[CopyRange]>,
}
