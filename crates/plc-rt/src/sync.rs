//! Synchronization primitives for lock-free buffers.
//!
//! In normal builds (and under Miri), this wraps `core::cell::UnsafeCell`,
//! `core::sync::atomic`, and `std::sync::Arc` with zero runtime overhead.
//! In `verification/loom`, a crate-local `sync` module with the same API backs
//! the same buffer source files with `loom` primitives for exhaustive
//! weak-memory model checking.

pub(crate) use std::sync::Arc;

pub(crate) mod atomic {
    pub(crate) use core::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

    #[inline]
    pub(crate) fn load_unsync(atom: &mut AtomicUsize) -> usize {
        *atom.get_mut()
    }
}

pub(crate) mod cell {
    #[derive(Debug)]
    pub(crate) struct UnsafeCell<T>(core::cell::UnsafeCell<T>);

    impl<T> UnsafeCell<T> {
        #[inline]
        pub(crate) const fn new(data: T) -> Self {
            Self(core::cell::UnsafeCell::new(data))
        }

        #[inline]
        pub(crate) fn with<R>(&self, f: impl FnOnce(*const T) -> R) -> R {
            f(self.0.get())
        }

        #[inline]
        pub(crate) fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
            f(self.0.get())
        }

        #[inline]
        pub(crate) fn get_raw(&self) -> *const T {
            self.0.get()
        }
    }
}
