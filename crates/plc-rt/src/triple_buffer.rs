//! Wait-free triple buffer for latest-value telemetry snapshots.
//!
//! Ownership invariant: `writer_idx`, `reader_idx`, and the spare index stored
//! in `state` are always a permutation of `{0, 1, 2}`, so producer and consumer
//! never access the same slot concurrently. Neither side ever blocks or retries.

use crate::sync::atomic::{AtomicU8, Ordering};
use crate::sync::cell::UnsafeCell;
use crate::sync::Arc;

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
    triple_buffer_of([initial; 3])
}

/// Creates a wait-free triple buffer from its three slots, for a `T` that isn't `Copy`. The
/// reader sees the last one first.
pub fn triple_buffer_of<T>(slots: [T; 3]) -> (Writer<T>, Reader<T>) {
    let shared = Arc::new(Shared {
        slots: slots.map(UnsafeCell::new),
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

impl<T: Copy> Writer<T> {
    /// Publishes a new snapshot without blocking or allocating. A `T` that owns memory needs
    /// [`Writer::write_with`], because this would free the old value.
    #[inline]
    pub fn publish(&mut self, value: T) {
        self.write_with(|slot| *slot = value);
    }
}

impl<T> Writer<T> {
    /// Lets `write` change a slot in place and publishes it. The slot holds something that was
    /// published before, or one of the first three, so `write` must set all of it.
    #[inline]
    pub fn write_with(&mut self, write: impl FnOnce(&mut T)) {
        // SAFETY: only this writer uses the slot `write_idx`, see the top of the file, and
        // `&mut self` makes this the only call. When `write` panics nothing is published.
        self.shared.slots[self.write_idx as usize].with_mut(|ptr| write(unsafe { &mut *ptr }));
        let prev = self
            .shared
            .state
            .swap(self.write_idx | DIRTY_BIT, Ordering::AcqRel);
        self.write_idx = prev & IDX_MASK;
    }
}

impl<T> Reader<T> {
    /// Swaps in a newer slot if the writer published one, then passes a reference to `read`.
    /// Wait-free.
    #[inline]
    pub fn read_with<R>(&mut self, read: impl FnOnce(&T) -> R) -> R {
        self.refresh();
        self.shared.slots[self.read_idx as usize].with(|ptr| read(unsafe { &*ptr }))
    }

    /// Returns a reference to the latest consistent snapshot.
    /// Wait-free: swaps in a newer slot only if the writer published one.
    #[cfg(not(loom))]
    #[inline]
    pub fn read(&mut self) -> &T {
        self.refresh();
        unsafe { &*self.shared.slots[self.read_idx as usize].get_raw() }
    }

    #[inline]
    fn refresh(&mut self) {
        if (self.shared.state.load(Ordering::Acquire) & DIRTY_BIT) != 0 {
            let prev = self.shared.state.swap(self.read_idx, Ordering::AcqRel);
            self.read_idx = prev & IDX_MASK;
        }
    }
}

#[cfg(all(test, not(loom)))]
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
        assert_eq!(r.read_with(|v| *v), 3);
        w.publish(42);
        assert_eq!(*r.read(), 42);
    }

    #[test]
    fn slots_with_their_own_memory_are_filled_in_place() {
        let (mut w, mut r) = triple_buffer_of([1, 2, 3].map(|v| vec![v; 4].into_boxed_slice()));
        assert_eq!(**r.read(), [3; 4]);
        let mut places = std::collections::HashSet::new();
        for v in 10..20 {
            w.write_with(|slot| {
                places.insert(slot.as_ptr());
                slot.fill(v);
            });
            assert_eq!(**r.read(), [v; 4]);
        }
        assert!(places.len() <= 3, "no slot was replaced");
    }

    #[test]
    fn a_reader_never_sees_a_slot_that_is_half_written() {
        #[cfg(miri)]
        const LAST: u64 = 128;
        #[cfg(not(miri))]
        const LAST: u64 = 200_000;

        let slot = || vec![0u64; 64].into_boxed_slice();
        let (mut w, mut r) = triple_buffer_of([slot(), slot(), slot()]);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                for v in 1..=LAST {
                    w.write_with(|slot| slot.fill(v));
                }
            });
            let mut last = 0;
            while last < LAST {
                let slot = r.read();
                assert!(slot.iter().all(|v| *v == slot[0]), "{slot:?}");
                assert!(slot[0] >= last, "never back to an older one");
                last = slot[0];
            }
        });
    }
}
