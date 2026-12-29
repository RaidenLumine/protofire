//! kernel/src/eventfd.rs
//!
//! An event counter a program can wait on.
//!
//! ## What it is for
//!
//! A pipe carries bytes; this carries a number.  `write` adds to the counter
//! and `read` takes the whole of it, so one descriptor is a signal a program
//! can raise from one task and wait for in another without agreeing on what a
//! byte would have meant.
//!
//! ## Why it is the first object with a key
//!
//! Every kernel object a task waits on has a `WaitKey`, and
//! this is the smallest object that can have one: no buffer, no two ends, no
//! peer.  If the key works here it works for a pipe, a socket and whatever
//! comes next, and there is nothing else here for a defect to hide behind.
//!
//! ## What the counter means
//!
//! The value is a `u64` and every arithmetic on it is checked.  A write that
//! would push it past `u64::MAX` is refused rather than wrapped, because a
//! wrapped counter is a value the reader was waiting for arriving again from a
//! direction nobody expected.  A read takes the whole value and leaves zero:
//! the alternative, taking some of it, needs a buffer size to mean something,
//! and this is a counter rather than a queue.

use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering;

use crate::scheduler::task::WaitKey;

/// An event counter.
pub struct EventFd {
    /// What writes have added and reads have not yet taken.
    counter: AtomicU64,
    /// What a wait on this event is filed under.
    ///
    /// In the object for the reason the pipe's is: `fork` clones the
    /// descriptor's object, so two processes hold one event, and a key issued
    /// per process would give them two.
    key: WaitKey,
}

impl EventFd {
    /// An event whose counter starts at zero.
    pub fn new() -> EventFd {
        EventFd {
            counter: AtomicU64::new(0),
            key: WaitKey::issue(),
        }
    }

    /// What a wait on this event is filed under.
    pub fn key(&self) -> WaitKey {
        self.key
    }

    /// What the counter holds now.
    pub fn value(&self) -> u64 {
        self.counter.load(Ordering::Acquire)
    }

    /// Add `amount` to the counter.
    ///
    /// Answers the value the counter held **before** the addition, which is
    /// what makes two writers observable as two events rather than as one
    /// number.  A sum that would pass `u64::MAX` is refused and the counter is
    /// left alone: the write is the event, so a refused write must not be one.
    pub fn add(&self, amount: u64) -> Option<u64> {
        let mut current = self.counter.load(Ordering::Acquire);
        loop {
            let next = current.checked_add(amount)?;
            match self.counter.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(previous) => return Some(previous),
                Err(actual) => current = actual,
            }
        }
    }

    /// Take the whole counter, leaving zero.
    ///
    /// Answers `None` when it was already zero, which is the state a reader
    /// waits out rather than consumes: a read of zero is "nothing has
    /// happened", and answering zero as a value would make a reader loop on a
    /// successful call that told it nothing.
    pub fn take(&self) -> Option<u64> {
        let mut current = self.counter.load(Ordering::Acquire);
        loop {
            if current == 0 {
                return None;
            }
            match self.counter.compare_exchange_weak(
                current,
                0,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(previous) => return Some(previous),
                Err(actual) => current = actual,
            }
        }
    }
}

impl Default for EventFd {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The counter starts empty and a read of empty is "nothing", not zero.
    #[test]
    fn an_empty_event_takes_nothing_and_says_so() {
        let event = EventFd::new();
        assert_eq!(event.value(), 0);
        assert_eq!(event.take(), None, "empty is not a value");
    }

    /// A write adds, a read takes the whole of it, and the second read is
    /// empty.
    #[test]
    fn a_read_takes_the_whole_counter_once() {
        let event = EventFd::new();
        assert_eq!(event.add(7), Some(0), "the value before the addition");
        assert_eq!(event.value(), 7);
        assert_eq!(event.take(), Some(7));
        assert_eq!(event.value(), 0, "taken, not copied");
        assert_eq!(event.take(), None);
    }

    /// Two writers are two events, and the second sees the first's value.
    #[test]
    fn two_writers_see_one_counter() {
        let event = EventFd::new();
        assert_eq!(event.add(3), Some(0));
        assert_eq!(event.add(4), Some(3), "the second saw the first's sum");
        assert_eq!(event.take(), Some(7));
    }

    /// A sum that would pass the maximum is refused and changes nothing.
    ///
    /// A wrapped counter is a value the reader was waiting for arriving again
    /// from a direction nobody expected, so the ceiling is a refusal rather
    /// than a wrap.
    #[test]
    fn a_write_past_the_maximum_is_refused() {
        let event = EventFd::new();
        assert_eq!(event.add(u64::MAX - 1), Some(0));
        assert_eq!(event.add(5), None, "past the top");
        assert_eq!(
            event.value(),
            u64::MAX - 1,
            "the refused write did not land"
        );
    }

    /// Two events have two keys, and one event answers the same key twice.
    #[test]
    fn an_event_key_is_its_own_and_is_never_reissued() {
        let first = EventFd::new();
        let second = EventFd::new();
        assert_ne!(first.key(), second.key());
        assert_eq!(first.key(), first.key());
        assert_ne!(first.key().value(), 0, "zero is not a key");
    }
}
