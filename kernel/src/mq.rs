//! kernel/src/mq.rs
//!
//! A named message queue, and the notification its owner can ask for.
//!
//! ## What it is for
//!
//! A pipe carries a stream; a message queue carries **messages**, bounded in
//! number and in size, between processes that need not both be running: a
//! sender fills, a receiver drains, and either may park on the queue's key
//! until the other moves it.  The queue is named the way a shared region is,
//! keyed by a number a program chose, `IPC_PRIVATE` for one nobody else can
//! find, and marked for destruction the way a region is, freed by the last
//! descriptor rather than by the word that marked it.
//!
//! ## The two waits, and the one key
//!
//! A sender parks when the queue is full and a receiver when it is empty,
//! and both park the rewinding way on the queue's **one** key.  One key for
//! both directions is the pipe's answer for the same reason: a wake that
//! releases a waiter whose try still fails is a spurious wakeup the retry
//! absorbs, and two keys would be two wakes where one fact happened.
//!
//! ## The notification
//!
//! `MqNotify` registers a process and a signal, and a send that moves the
//! queue from **empty** to not-empty queues that signal for that process.
//! Answered directly in the queue: the
//! registration lives **in the queue**, not in the fan-out table, because a
//! queue's notification is one per queue and its subscriber is a process
//! that is not parked on anything.  The fan-out table wakes tasks parked on
//! keys; this wakes a process the way a send does, and the send path is
//! what it reuses.
//!
//! ## What is not here
//!
//! Priorities are absent: a send's priority word must be zero, and the
//! queue is FIFO, because an ordering a caller can rely on is worth more
//! than an ordering nobody asked for.  Timeouts are absent: a full send and
//! an empty receive block, because a caller that cannot afford to wait
//! polls, and `O_NONBLOCK` is a meaning this ABI has not taken up.

use alloc::vec::Vec;

use sync::Mutex;

use crate::scheduler::task::WaitKey;

/// Maximum number of queued messages in one message queue.
pub const MAX_CAPACITY: usize = 256;
/// Maximum byte length of one message.
pub const MAX_MESSAGE_BYTES: usize = 64 * 1024;
/// Maximum total buffered bytes (`capacity * max_message`) per queue.
pub const MAX_QUEUE_BYTES: usize = 512 * 1024;

/// Validate queue capacity and per-message size bounds.
pub fn validate_bounds(capacity: usize, max_message: usize) -> Result<(), abi::Error> {
    if capacity == 0 || max_message == 0 {
        return Err(abi::Error::InvalidArgument);
    }
    if capacity > MAX_CAPACITY || max_message > MAX_MESSAGE_BYTES {
        return Err(abi::Error::InvalidArgument);
    }
    let total = capacity
        .checked_mul(max_message)
        .ok_or(abi::Error::InvalidArgument)?;
    if total > MAX_QUEUE_BYTES {
        return Err(abi::Error::InvalidArgument);
    }
    Ok(())
}

/// How many messages one queue holds at most, and how big each may be.
pub struct Queue {
    /// The named key the queue answers to, or a private identifier.
    pub(crate) named_key: i32,
    /// User id that created this queue (root and the owner may open/unlink it).
    owner_uid: u32,
    /// The most messages the queue holds before a send parks.
    capacity: usize,
    /// The most bytes one message may carry.
    max_message: usize,
    /// The messages, oldest first.
    messages: Mutex<Vec<Vec<u8>>>,
    /// What a wait on this queue is filed under.
    key: WaitKey,
    /// The notification's registration, one per queue.
    notify: Mutex<Option<Notify>>,
    /// Marked for destruction, freed by the last descriptor.
    marked: Mutex<bool>,
}

/// A notification's registration: the process and the signal it asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Notify {
    pid: u32,
    signal: usize,
    payload: usize,
}

impl Queue {
    /// A queue that holds nothing, owned by root, with the bounds its maker named.
    pub fn new(named_key: i32, capacity: usize, max_message: usize) -> Queue {
        Self::new_with_owner(
            named_key,
            capacity,
            max_message,
            security::token::ROOT_USER_ID,
        )
    }

    /// A queue that holds nothing, owned by `owner_uid`.
    pub fn new_with_owner(
        named_key: i32,
        capacity: usize,
        max_message: usize,
        owner_uid: u32,
    ) -> Queue {
        Queue {
            named_key,
            owner_uid,
            capacity,
            max_message,
            messages: Mutex::new(Vec::new()),
            key: WaitKey::issue(),
            notify: Mutex::new(None),
            marked: Mutex::new(false),
        }
    }

    /// Whether `uid` is allowed to open, notify or unlink this queue.
    pub fn allows_uid(&self, uid: u32) -> bool {
        uid == security::token::ROOT_USER_ID || uid == self.owner_uid
    }

    /// What a wait on this queue is filed under.
    pub fn key(&self) -> WaitKey {
        self.key
    }

    /// The named key the queue answers to.
    pub fn named_key(&self) -> i32 {
        self.named_key
    }

    /// Whether the queue is marked for destruction.
    pub fn marked(&self) -> bool {
        *self.marked.lock()
    }

    /// Mark the queue for destruction, answering whether it was unmarked.
    pub fn mark(&self) -> bool {
        let mut marked = self.marked.lock();
        let was = *marked;
        *marked = true;
        !was
    }

    /// Whether the queue holds its full capacity.
    pub fn full(&self) -> bool {
        self.messages.lock().len() >= self.capacity
    }

    /// Whether the queue holds nothing.
    pub fn empty(&self) -> bool {
        self.messages.lock().is_empty()
    }

    /// The most bytes one message may carry.
    pub fn max_message(&self) -> usize {
        self.max_message
    }

    /// Try to move a pre-allocated message into the queue without allocating
    /// under the lock.  Answers `Ok(was_empty)` on success or `Err(Busy)` when
    /// full (leaving `staged` intact for a retry).
    pub fn try_send_owned(&self, staged: &mut Option<Vec<u8>>) -> Result<bool, abi::Error> {
        let len = staged.as_ref().map_or(0, Vec::len);
        if len > self.max_message {
            return Err(abi::Error::InvalidArgument);
        }
        let mut messages = self.messages.lock();
        if messages.len() >= self.capacity {
            return Err(abi::Error::Busy);
        }
        let was_empty = messages.is_empty();
        let message = staged.take().ok_or(abi::Error::InvalidArgument)?;
        messages.push(message);
        Ok(was_empty)
    }

    /// Try to put one message at the back, answering `Ok(was_empty)` or `Busy`
    /// when full.
    ///
    /// A message longer than the queue's bound is the caller's mistake and
    /// is refused before the fullness matters: a queue that truncated would
    /// deliver a message its receiver could not trust.
    pub fn try_send(&self, message: &[u8]) -> Result<bool, abi::Error> {
        if message.len() > self.max_message {
            return Err(abi::Error::InvalidArgument);
        }
        let mut staged = Some(Vec::from(message));
        self.try_send_owned(&mut staged)
    }

    /// Try to take the oldest message, or answer `None` when empty.
    ///
    /// A buffer smaller than the message is a refusal that leaves the
    /// message where it was: a take that truncated would consume a message
    /// and deliver part of it, which is the failure an event's too-small
    /// read is refused for.
    pub fn try_receive(&self, buffer: &mut [u8]) -> Result<Option<usize>, abi::Error> {
        let mut messages = self.messages.lock();
        let Some(message) = messages.first() else {
            return Ok(None);
        };
        if buffer.len() < message.len() {
            return Err(abi::Error::InvalidArgument);
        }
        let message = messages.remove(0);
        buffer[..message.len()].copy_from_slice(&message);
        Ok(Some(message.len()))
    }

    /// Register the notification, answering the one it replaced as the
    /// triple it is.
    ///
    /// One per queue: a second registration replaces the first, which is
    /// what "the queue notifies its owner" means when the owner changes.
    /// The triple and not the record, because the record is this module's
    /// own shape and the caller's answer need not be.
    pub fn register_notify(
        &self,
        pid: u32,
        signal: usize,
        payload: usize,
    ) -> Option<(u32, usize, usize)> {
        let mut notify = self.notify.lock();
        notify
            .replace(Notify {
                pid,
                signal,
                payload,
            })
            .map(|replaced| (replaced.pid, replaced.signal, replaced.payload))
    }

    /// Withdraw the registration, answering whether there was one.
    ///
    /// The caller that no longer wants the news asks for this, and a
    /// withdrawn notification is one a send cannot fire: a cleared slot
    /// and not a zeroed one, because a zeroed slot would fire a signal
    /// nobody asked for at a process nobody named.
    pub fn withdraw_notify(&self) -> bool {
        self.notify.lock().take().is_some()
    }

    /// Take the registration, answering what a send should now notify.
    ///
    /// Taken rather than read so a notification is sent once: a send that
    /// left the registration in place would queue the same signal for every
    /// send from empty, which is a fire alarm that never stops.
    pub fn take_notify(&self) -> Option<(u32, usize, usize)> {
        let notify = self.notify.lock().take()?;
        Some((notify.pid, notify.signal, notify.payload))
    }
}

/// The next identifier a private queue will take.
///
/// Negative and counting down, the way a shared region's is, so a private
/// identifier can never be mistaken for a named key a program chose.
#[cfg(target_os = "none")]
static NEXT_PRIVATE: core::sync::atomic::AtomicI32 = core::sync::atomic::AtomicI32::new(-1);

/// Which identifier the next private queue takes.
#[cfg(target_os = "none")]
pub fn next_private() -> i32 {
    use core::sync::atomic::Ordering;
    NEXT_PRIVATE.fetch_sub(1, Ordering::Relaxed)
}

/// The table of named queues, keyed by the key each answers to.
static QUEUES: sync::Mutex<Vec<alloc::sync::Arc<Queue>>> = sync::Mutex::new(Vec::new());

/// Find the queue `key` names, in the table given.
///
/// A free function over a slice so a host test can exercise the rule, the
/// way `shm::find` is.
pub fn find_in(queues: &[alloc::sync::Arc<Queue>], key: i32) -> Option<alloc::sync::Arc<Queue>> {
    queues.iter().find(|queue| queue.named_key == key).cloned()
}

/// Find the queue `key` names in the installed table.
pub fn find(key: i32) -> Option<alloc::sync::Arc<Queue>> {
    find_in(&QUEUES.lock(), key)
}

/// Put one queue in the installed table.
pub fn insert(queue: alloc::sync::Arc<Queue>) {
    QUEUES.lock().push(queue);
}

/// Remove the queue `key` names, answering whether it was there.
///
/// The mark's own removal: a queue marked and never attached again holds
/// nothing but its name, and this is what frees the name for reuse.
pub fn remove(key: i32) -> bool {
    let mut queues = QUEUES.lock();
    let position = queues.iter().position(|queue| queue.named_key == key);
    match position {
        Some(position) => {
            queues.remove(position);
            true
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh queue holds nothing, is not full and is not marked.
    #[test]
    fn a_fresh_queue_holds_nothing() {
        let queue = Queue::new(7, 4, 64);
        assert!(queue.empty());
        assert!(!queue.full());
        assert!(!queue.marked());
        assert_eq!(queue.max_message(), 64);
    }

    /// A send then a receive move one message, oldest first, and the
    /// second receive finds nothing.
    #[test]
    fn a_message_moves_once_oldest_first() {
        let queue = Queue::new(7, 4, 64);
        queue.try_send(b"first").expect("room");
        queue.try_send(b"second").expect("room");

        let mut buffer = [0u8; 16];
        assert_eq!(queue.try_receive(&mut buffer).expect("readable"), Some(5));
        assert_eq!(&buffer[..5], b"first", "the oldest first");
        assert_eq!(queue.try_receive(&mut buffer).expect("readable"), Some(6));
        assert_eq!(&buffer[..6], b"second");
        assert_eq!(
            queue.try_receive(&mut buffer).expect("readable"),
            None,
            "empty is not a value"
        );
    }

    /// A full queue refuses a send with `Busy`, and a receive makes room.
    #[test]
    fn a_full_queue_refuses_until_it_drains() {
        let queue = Queue::new(7, 2, 64);
        queue.try_send(b"a").expect("room");
        queue.try_send(b"b").expect("room");
        assert!(queue.full());
        assert_eq!(queue.try_send(b"c"), Err(abi::Error::Busy));

        let mut buffer = [0u8; 16];
        assert_eq!(queue.try_receive(&mut buffer).expect("readable"), Some(1));
        queue
            .try_send(b"c")
            .expect("room again, one message came out");
    }

    /// A message longer than the bound is refused before fullness matters,
    /// and a buffer smaller than the message leaves the message where it
    /// was.
    #[test]
    fn the_bounds_are_refusals_that_change_nothing() {
        let queue = Queue::new(7, 2, 4);
        assert_eq!(
            queue.try_send(b"toolong"),
            Err(abi::Error::InvalidArgument),
            "past the message bound"
        );
        queue.try_send(b"abcd").expect("at the bound, so it fits");
        let mut small = [0u8; 2];
        assert_eq!(
            queue.try_receive(&mut small),
            Err(abi::Error::InvalidArgument),
            "a take that would truncate"
        );
        assert!(!queue.empty(), "the refused take left it");
        let mut buffer = [0u8; 16];
        assert_eq!(queue.try_receive(&mut buffer).expect("readable"), Some(4));
    }

    /// The notification is one per queue: a registration replaces, and a
    /// take is once.
    #[test]
    fn a_notification_registers_once_and_is_taken_once() {
        let queue = Queue::new(7, 2, 4);
        assert!(queue.take_notify().is_none(), "nothing registered");
        assert!(
            queue.register_notify(1, 10, 0x41).is_none(),
            "nothing replaced"
        );
        let replaced = queue.register_notify(2, 12, 0x42);
        assert!(
            replaced.is_some_and(|(pid, signal, _)| pid == 1 && signal == 10),
            "the registration it replaced"
        );
        let taken = queue.take_notify();
        assert!(
            taken.is_some_and(|(pid, signal, _)| pid == 2 && signal == 12),
            "the registration that stands"
        );
        assert!(queue.take_notify().is_none(), "taken, not read");
    }

    /// The table answers the key a queue was made under, a private key
    /// never collides with a named one, and a mark is once.
    #[test]
    fn the_table_finds_by_key_and_a_mark_is_once() {
        let queue = alloc::sync::Arc::new(Queue::new(0x4649, 2, 4));
        let mut table: Vec<alloc::sync::Arc<Queue>> = Vec::new();
        assert!(find_in(&table, 0x4649).is_none());
        table.push(queue.clone());
        assert!(find_in(&table, 0x4649).is_some());
        assert_eq!(find_in(&table, 0x4649).unwrap().named_key(), 0x4649);

        assert!(queue.mark());
        assert!(!queue.mark(), "a second mark is not a first");
        assert!(queue.marked());
    }

    #[test]
    fn bounds_owner_and_atomic_was_empty_are_enforced() {
        assert_eq!(validate_bounds(0, 16), Err(abi::Error::InvalidArgument));
        assert_eq!(
            validate_bounds(MAX_CAPACITY + 1, 16),
            Err(abi::Error::InvalidArgument)
        );
        assert_eq!(
            validate_bounds(1, MAX_MESSAGE_BYTES + 1),
            Err(abi::Error::InvalidArgument)
        );
        assert_eq!(
            validate_bounds(MAX_CAPACITY, MAX_MESSAGE_BYTES),
            Err(abi::Error::InvalidArgument)
        );
        assert_eq!(validate_bounds(4, 64), Ok(()));

        let queue = Queue::new_with_owner(9, 2, 16, 1000);
        assert!(queue.allows_uid(0));
        assert!(queue.allows_uid(1000));
        assert!(!queue.allows_uid(1001));

        let mut first = Some(alloc::vec![1, 2, 3]);
        assert_eq!(queue.try_send_owned(&mut first), Ok(true));
        assert!(first.is_none());

        let mut second = Some(alloc::vec![4, 5]);
        assert_eq!(queue.try_send_owned(&mut second), Ok(false));
        assert!(second.is_none());

        let mut third = Some(alloc::vec![6]);
        assert_eq!(queue.try_send_owned(&mut third), Err(abi::Error::Busy));
        assert!(third.is_some());
    }
}
