//! kernel/src/serial_input.rs
//!
//! The bytes a terminal sent down the serial line, and the queue a program
//! reads them from.
//!
//! ## Why this is its own queue
//!
//! `xhci::KeyboardQueue` holds PS/2 Set 1 scancodes, because `ReadConsole`
//! hands a program the driver's bytes and a keyboard layout is the program's
//! decision.  A terminal sends characters, so putting them in the same queue
//! would make one byte mean two things and force the kernel to pick a layout.
//! A second queue and a second call, `ReadSerial`, keep each byte's meaning
//! with the device that produced it.
//!
//! ## Why the poll is deferred
//!
//! Nothing enables the UART's receive interrupt.  The 16550 and the PL011 both
//! raise a line when a byte arrives, and routing that line is a fourth
//! machine-specific step before the first key; the tree already has one place
//! that polls devices on a period and runs in program context,
//! [`crate::deferred::run`].  A poll there costs a status-register read a
//! pass, and all three machines answer the same question with one bit.
//!
//! ## Why the first reader switches it on
//!
//! The shipped boot reads the console with `ReadConsole`, and on a machine
//! with no keyboard that call answers zero at once rather than parking.  An
//! input queue that existed from boot would make every such read wait for a
//! terminal that is a file, not a person, and the boot's own timing would
//! move.  So the queue is inert until a program calls `ReadSerial`; the call
//! that wants a terminal is the call that turns the poll on.

use core::sync::atomic::AtomicBool;
use core::sync::atomic::AtomicU64;
use core::sync::atomic::Ordering;

use crate::scheduler::task::WaitKey;

/// How many bytes the queue holds.
///
/// A line can be a full shell input line (96 bytes) plus its newline, and a
/// queue smaller than one line drops the tail of a long command; sixty-four
/// was measured doing that when a gate typed a 72-byte `echo` line while the
/// shell was still draining.  One hundred and twenty-eight holds a whole line
/// with room to spare and is far below an allocation.
const QUEUE_BYTES: usize = 128;

/// Whether a program has asked for the terminal.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// The queue's bytes, and where the producer and consumer are.
struct Queue {
    bytes: [u8; QUEUE_BYTES],
    read_at: usize,
    write_at: usize,
    filled: usize,
}

static QUEUE: spin::Mutex<Queue> = spin::Mutex::new(Queue {
    bytes: [0; QUEUE_BYTES],
    read_at: 0,
    write_at: 0,
    filled: 0,
});

/// The key a `ReadSerial` parked on an empty queue is filed under.
///
/// Issued lazily and stored, for the reason `xhci::KeyboardQueue`'s is: one
/// key for the queue makes one byte wake the reader, and a key per caller
/// would make it wake one of them at random.
static SERIAL_KEY: AtomicU64 = AtomicU64::new(0);

/// The key a parked serial reader waits on.
pub fn key() -> WaitKey {
    let existing = SERIAL_KEY.load(Ordering::Acquire);
    if existing != 0 {
        return WaitKey::from_counter(existing);
    }
    let issued = WaitKey::issue().value();
    match SERIAL_KEY.compare_exchange(0, issued, Ordering::AcqRel, Ordering::Acquire) {
        Ok(_) => WaitKey::from_counter(issued),
        Err(other) => WaitKey::from_counter(other),
    }
}

/// Whether a program has asked for the serial queue.
///
/// Only the tests ask; the call that sets it is [`enable`].
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// Switch the poll on, once.
///
/// Called by `ReadSerial` before it parks.  A second call is the same call:
/// the flag is a "somebody is reading" bit, not a counter, because there is
/// one terminal and every reader drains the same queue.
pub fn enable() {
    ENABLED.store(true, Ordering::Release);
}

/// Put one byte in, or drop it when the queue is full.
///
/// Wakes a parked reader **after** the lock is down, for the reason every
/// wake in this kernel is outside its producer's lock: the woken task
/// re-enters the call and takes this lock to get the byte.
pub fn inject(byte: u8) {
    let stored = {
        let mut queue = QUEUE.lock();
        if queue.filled == QUEUE_BYTES {
            false
        } else {
            let at = queue.write_at;
            queue.bytes[at] = byte;
            queue.write_at = (at + 1) % QUEUE_BYTES;
            queue.filled += 1;
            true
        }
    };
    if stored {
        crate::scheduler::wake_object(key(), usize::MAX);
    }
}

/// Take one byte out, or `None` when nothing has arrived.
pub fn take() -> Option<u8> {
    let mut queue = QUEUE.lock();
    if queue.filled == 0 {
        return None;
    }
    let byte = queue.bytes[queue.read_at];
    queue.read_at = (queue.read_at + 1) % QUEUE_BYTES;
    queue.filled -= 1;
    Some(byte)
}

/// How many bytes the queue holds.  Tests and a reader that wants to drain.
pub fn pending() -> usize {
    QUEUE.lock().filled
}

/// Drain the UART into the queue, and wake whoever is parked.
///
/// The hardware read and the push happen under the queue's lock so two CPUs
/// running deferred work cannot interleave a status read with another CPU's
/// data read.  The wake is outside it, because the woken reader takes the same
/// lock.
pub fn poll() {
    if !enabled() {
        return;
    }
    let mut stored = 0usize;
    {
        let mut queue = QUEUE.lock();
        // The receive register is read only when the driver says a byte is
        // there, and the driver's answer is the machine's own.  A wrong read
        // would hand a program the last byte again, so the loop trusts the
        // status bit and stops when it clears.
        while let Some(byte) = arch::serial::try_read_byte() {
            if queue.filled == QUEUE_BYTES {
                // The queue is full.  The byte is still in the driver's hands,
                // and dropping it here is the same answer the terminal's own
                // FIFO gives when a reader falls behind.
                continue;
            }
            let at = queue.write_at;
            queue.bytes[at] = byte;
            queue.write_at = (at + 1) % QUEUE_BYTES;
            queue.filled += 1;
            stored += 1;
        }
    }
    if stored != 0 {
        crate::scheduler::wake_object(key(), usize::MAX);
    }
}

/// Empty the queue, for a test that starts from a known-clean state.
#[cfg(test)]
pub(crate) fn clear() {
    let mut queue = QUEUE.lock();
    queue.read_at = 0;
    queue.write_at = 0;
    queue.filled = 0;
}

#[cfg(test)]
mod tests {
    use super::inject;
    use super::pending;
    use super::take;

    /// Serialise the tests: the queue is process-global, and one test's bytes
    /// would otherwise be another's.
    fn serialize() -> spin::MutexGuard<'static, ()> {
        static LOCK: spin::Mutex<()> = spin::Mutex::new(());
        LOCK.lock()
    }

    /// Bytes come out in the order they went in, which is the whole contract
    /// a terminal's reader depends on.
    #[test]
    fn bytes_leave_in_the_order_they_arrived() {
        let _guard = serialize();
        super::clear();
        inject(b'h');
        inject(b'i');
        assert_eq!(take(), Some(b'h'));
        assert_eq!(take(), Some(b'i'));
        assert_eq!(take(), None);
    }

    /// A full queue drops the newest byte rather than overwriting the oldest:
    /// the bytes already promised to a reader keep their place.
    #[test]
    fn a_full_queue_drops_the_arrival() {
        let _guard = serialize();
        super::clear();
        for byte in 0..super::QUEUE_BYTES as u8 {
            inject(byte);
        }
        assert_eq!(pending(), super::QUEUE_BYTES);
        inject(b'x');
        assert_eq!(pending(), super::QUEUE_BYTES);
        assert_eq!(take(), Some(0));
    }

    /// The queue is inert until a program asks for it, which is what keeps the
    /// shipped boot's console reads from waiting on a terminal that is a file.
    #[test]
    fn the_poll_is_off_until_a_reader_asks() {
        let _guard = serialize();
        super::clear();
        super::ENABLED.store(false, core::sync::atomic::Ordering::Release);
        super::poll();
        assert_eq!(pending(), 0);
        assert!(!super::enabled());
    }
}
