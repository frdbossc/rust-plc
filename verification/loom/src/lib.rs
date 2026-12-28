//! Exhaustive `loom` model-checking harness for `plc-rt`'s lock-free buffers.
//!
//! Includes the exact `crates/plc-rt/src/spsc.rs` and
//! `crates/plc-rt/src/triple_buffer.rs` source files with `crate::sync` backed
//! by `loom`'s checked `UnsafeCell`, atomics, and `Arc`.

mod sync {
    pub(crate) use loom::cell;
    pub(crate) use loom::sync::Arc;

    pub(crate) mod atomic {
        pub(crate) use loom::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

        #[inline]
        pub(crate) fn load_unsync(atom: &mut AtomicUsize) -> usize {
            atom.with_mut(|v| *v)
        }
    }
}

#[path = "../../../crates/plc-rt/src/spsc.rs"]
pub mod spsc;

#[path = "../../../crates/plc-rt/src/triple_buffer.rs"]
pub mod triple_buffer;
