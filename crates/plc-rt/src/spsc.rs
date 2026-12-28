//! Wait-free, lock-free Single-Producer Single-Consumer (SPSC) ring buffer.
//!
//! Designed for passing commands from the non-RT supervisory thread into the
//! RT scan thread (or events out of the RT thread) with zero locks and zero
//! heap allocation on `push` / `pop`.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

#[repr(align(64))]
struct CachePadded<T>(T);

struct RingInner<T, const N: usize> {
    head: CachePadded<AtomicUsize>,
    tail: CachePadded<AtomicUsize>,
    /// `N` places. On the heap from the start: a long queue doesn't fit on a stack.
    buffer: Box<[UnsafeCell<MaybeUninit<T>>]>,
}

unsafe impl<T: Send, const N: usize> Send for RingInner<T, N> {}
unsafe impl<T: Send, const N: usize> Sync for RingInner<T, N> {}

impl<T, const N: usize> Drop for RingInner<T, N> {
    fn drop(&mut self) {
        let head = *self.head.0.get_mut();
        let tail = *self.tail.0.get_mut();
        let mut idx = head;
        let mask = N - 1;
        while idx != tail {
            unsafe {
                (*self.buffer[idx & mask].get()).assume_init_drop();
            }
            idx = idx.wrapping_add(1);
        }
    }
}

/// Producer endpoint (single owner, `!Clone`).
pub struct Producer<T, const N: usize> {
    inner: Arc<RingInner<T, N>>,
}

/// Consumer endpoint (single owner, `!Clone`).
pub struct Consumer<T, const N: usize> {
    inner: Arc<RingInner<T, N>>,
}

/// Creates a bounded wait-free SPSC channel. `N` must be a power of two (`>= 2`).
pub fn channel<T, const N: usize>() -> (Producer<T, N>, Consumer<T, N>) {
    assert!(
        N.is_power_of_two() && N >= 2,
        "SPSC ring buffer capacity N must be a power of two >= 2"
    );

    let place = || UnsafeCell::new(MaybeUninit::uninit());
    let buffer = std::iter::repeat_with(place).take(N).collect();

    let inner = Arc::new(RingInner {
        head: CachePadded(AtomicUsize::new(0)),
        tail: CachePadded(AtomicUsize::new(0)),
        buffer,
    });

    (
        Producer {
            inner: Arc::clone(&inner),
        },
        Consumer { inner },
    )
}

impl<T, const N: usize> Producer<T, N> {
    /// Pushes an item without blocking. Returns `Err(item)` if full.
    #[inline]
    pub fn try_push(&mut self, item: T) -> Result<(), T> {
        let tail = self.inner.tail.0.load(Ordering::Relaxed);
        let head = self.inner.head.0.load(Ordering::Acquire);
        if tail.wrapping_sub(head) >= N {
            return Err(item);
        }
        let slot = tail & (N - 1);
        unsafe {
            (*self.inner.buffer[slot].get()).write(item);
        }
        self.inner
            .tail
            .0
            .store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }
}

impl<T, const N: usize> Consumer<T, N> {
    /// Pops an item without blocking. Returns `None` if empty.
    #[inline]
    pub fn try_pop(&mut self) -> Option<T> {
        let head = self.inner.head.0.load(Ordering::Relaxed);
        let tail = self.inner.tail.0.load(Ordering::Acquire);
        if head == tail {
            return None;
        }
        let slot = head & (N - 1);
        let item = unsafe { (*self.inner.buffer[slot].get()).assume_init_read() };
        self.inner
            .head
            .0
            .store(head.wrapping_add(1), Ordering::Release);
        Some(item)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_order_and_full_empty_bounds() {
        let (mut tx, mut rx) = channel::<u32, 4>();
        assert_eq!(rx.try_pop(), None);
        assert!(tx.try_push(1).is_ok());
        assert!(tx.try_push(2).is_ok());
        assert!(tx.try_push(3).is_ok());
        assert!(tx.try_push(4).is_ok());
        assert_eq!(tx.try_push(5), Err(5));

        assert_eq!(rx.try_pop(), Some(1));
        assert_eq!(rx.try_pop(), Some(2));
        assert!(tx.try_push(5).is_ok());
        assert_eq!(rx.try_pop(), Some(3));
        assert_eq!(rx.try_pop(), Some(4));
        assert_eq!(rx.try_pop(), Some(5));
        assert_eq!(rx.try_pop(), None);
    }
}
