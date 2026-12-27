//! Wait-free triple buffer for latest-value telemetry snapshots.
//!
//! Ownership invariant: `writer_idx`, `reader_idx`, and the spare index stored
//! in `state` are always a permutation of `{0, 1, 2}`, so producer and consumer
//! never access the same slot concurrently. Neither side ever blocks or retries.

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

const IDX_MASK: u8 = 0b0011;
const DIRTY_BIT: u8 = 0b1000;

struct Shared<T> {
    slots: [UnsafeCell<T>; 3],
    /// Low 2 bits = spare slot index (`0..=2`), bit 3 = fresh unread frame flag.
    state: AtomicU8,
}

unsafe impl<T: Send> Send for Shared<T> {}
unsafe impl<T: Send> Sync for Shared<T> {}

/// Single-owner writer endpoint (RT thread).
pub struct Writer<T> {
    shared: Arc<Shared<T>>,
    write_idx: u8,
}

/// Single-owner reader endpoint (supervisory / HMI / telemetry thread).
pub struct Reader<T> {
    shared: Arc<Shared<T>>,
    read_idx: u8,
}

/// Creates a wait-free triple buffer initialized with `initial`.
pub fn triple_buffer<T: Copy>(initial: T) -> (Writer<T>, Reader<T>) {
    let shared = Arc::new(Shared {
        slots: [
            UnsafeCell::new(initial),
            UnsafeCell::new(initial),
            UnsafeCell::new(initial),
        ],
        state: AtomicU8::new(1), // spare = slot 1, dirty = false
    });

    (
        Writer {
            shared: Arc::clone(&shared),
            write_idx: 0,
        },
        Reader {
            shared,
            read_idx: 2,
        },
    )
}

impl<T> Writer<T> {
    /// Publishes a new snapshot without blocking or allocating.
    #[inline]
    pub fn publish(&mut self, value: T) {
        unsafe {
            *self.shared.slots[self.write_idx as usize].get() = value;
        }
        let prev = self
            .shared
            .state
            .swap(self.write_idx | DIRTY_BIT, Ordering::AcqRel);
        self.write_idx = prev & IDX_MASK;
    }
}

impl<T> Reader<T> {
    /// Returns a reference to the latest consistent snapshot.
    /// Wait-free: swaps in a newer slot only if the writer published one.
    #[inline]
    pub fn read(&mut self) -> &T {
        if (self.shared.state.load(Ordering::Acquire) & DIRTY_BIT) != 0 {
            let prev = self.shared.state.swap(self.read_idx, Ordering::AcqRel);
            self.read_idx = prev & IDX_MASK;
        }
        unsafe { &*self.shared.slots[self.read_idx as usize].get() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_always_gets_latest_complete_value() {
        let (mut w, mut r) = triple_buffer(0u64);
        assert_eq!(*r.read(), 0);
        w.publish(1);
        w.publish(2);
        w.publish(3);
        assert_eq!(*r.read(), 3);
        assert_eq!(*r.read(), 3);
        w.publish(42);
        assert_eq!(*r.read(), 42);
    }
}
