//! abi/src/futex.rs
//!
//! The wire values a program passes to `Futex`: which operation it asks for,
//! and the timeout argument's two shapes.
//!
//! ## Why the operation is a number and not a flag word
//!
//! `Futex`'s second argument is an operation, and the operations this ABI
//! serves are two.  They are numbered rather than OR-ed as bits because a
//! caller sends one at a time and an unknown bit in a flag word is ambiguous:
//! a kernel that ignored it would answer the wrong question, and one that
//! refused the whole call would refuse a call whose meaning it understood.
//!
//! The values are the ones a program compiled against the common futex ABI
//! already sends, so a program written for that ABI means the same thing here
//! without being rebuilt.  A test pins them for the reason every constant in
//! `abi` is pinned: two builds of the same program with different numbers is a
//! silent wrong answer.
//!
//! ## What is not here
//!
//! `FUTEX_WAIT_BITSET`, `FUTEX_WAKE_BITSET`, `FUTEX_REQUEUE` and the priority
//! inheritance operations are deliberately absent.  Each has a specific
//! reason: a bit-set needs a program that wants several channels on one word,
//! a requeue needs a caller to justify its ordering, and priority inheritance
//! is a promise about a scheduler that has no priorities.  A call naming one of
//! them is refused by number rather than ignored, which is the rule
//! `docs/fmts/syscall-abi.md` states.

/// Park until the word at the address is woken, or until its value moves.
///
/// Answers [`crate::Error::WouldBlock`] when the word
/// already holds another value, which is the ordinary race the caller retries.
pub const FUTEX_WAIT: usize = 0;

/// Release up to the count named in the third argument.
///
/// Answers how many tasks were released, which is at most the count and may be
/// zero.  A zero count releases nothing and is a legal call: it answers whether
/// anyone is waiting at all.
pub const FUTEX_WAKE: usize = 1;

/// Whether `operation` is one this build serves.
///
/// The check is a range rather than a bit test because the values are indices,
/// not flags: `3` is not "WAIT and WAKE", it is an operation this ABI does not
/// define, and a bit test would admit it.
pub const fn futex_operation_known(operation: usize) -> bool {
    operation == FUTEX_WAIT || operation == FUTEX_WAKE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two operations are the numbers a caller sends, and they are pinned.
    #[test]
    fn the_operations_are_pinned() {
        assert_eq!(FUTEX_WAIT, 0);
        assert_eq!(FUTEX_WAKE, 1);
    }

    /// A range and not a bit test: an index above the two is unknown, and so is
    /// the value a bit test would call "both of them".
    #[test]
    fn only_the_two_operations_are_known() {
        assert!(futex_operation_known(FUTEX_WAIT));
        assert!(futex_operation_known(FUTEX_WAKE));
        assert!(!futex_operation_known(2), "an operation nothing defines");
        // 3 is what a caller would send if it read the two as flag bits.  The
        // values are indices, so 3 names no operation and is refused rather
        // than taken as "both".
        assert!(!futex_operation_known(3), "three is not both operations");
    }
}
