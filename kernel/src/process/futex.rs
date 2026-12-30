//! kernel/src/process/futex.rs
//!
//! `Futex`, served: two operations over one scheduler primitive.
//!
//! ## The whole of futex's correctness
//!
//! The comparison of the user's word against the value it was told to expect
//! happens **under the same scheduler lock the wake takes**.  A waiter that
//! read the word before taking the lock could park after the wake it wanted had
//! already fired, and nothing would ever wake it.
//! [`crate::scheduler::wait_on_futex_unless`] is where that is arranged, and
//! its signature is the arrangement: the read is a closure it calls with the
//! lock held, so a caller cannot accidentally read first.
//!
//! That is also why the kernel reads user memory here at all.  Every other call
//! validates a pointer and then reads through it while holding only the tables'
//! lock; this one holds the scheduler's while it reads, which is a new kind of
//! access for that subsystem.  The short form of why it is safe: the page is
//! already reachable because the validator said so, and the only fault it can
//! still take is copy-on-write, whose resolver takes the tables' lock and not
//! the scheduler's, which is the order this kernel already keeps.
//!
//! ## What this file does not do
//!
//! It never re-reads the word after a wake.  A spurious wakeup is allowed by
//! futex's contract and the program's own loop is the authority; a re-read
//! would be a second opinion about a word the waker may already have changed.

use abi::Error;
use abi::futex as futex_abi;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// The wire word's size, in bytes.  A futex word is 32 bits and the ABI says
/// so; the validator is asked about this many bytes at the address.
const WORD_BYTES: usize = 4;

/// Serve `Futex`, or answer `None` when the number is something else.
///
/// `Futex(address, operation, value, timeout)`:
///
/// - `address` is the user word, 32 bits, and the address is what a waiter is
///   filed under as well;
/// - `operation` is [`futex_abi::FUTEX_WAIT`] or [`futex_abi::FUTEX_WAKE`];
/// - `value` is the word's expected content for a wait, and the bound for a
///   wake;
/// - `timeout` is a relative timeout in microseconds for a wait, and must be
///   zero for a wake.
pub fn serve(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
) -> Option<CallOutcome> {
    if number != SyscallNumber::Futex as usize {
        return None;
    }
    Some(dispatch(call, frame))
}

#[cfg(target_os = "none")]
fn dispatch(call: arch::CallFrame, frame: &mut arch::Context) -> CallOutcome {
    use abi::syscall::encode_error;

    let address = call.arguments[0];
    let operation = call.arguments[1];
    let value = call.arguments[2];
    let timeout = call.arguments[3];

    // The operation first: a number this ABI does not define is refused rather
    // than ignored, so a program built against a wider futex gets an error
    // instead of a call that silently did nothing.
    if !futex_abi::futex_operation_known(operation) {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }

    // A wake needs only the key; a wait needs the word too.  Both need the
    // address to be the caller's, aligned for the 32-bit word, and translated.
    if !address.is_multiple_of(WORD_BYTES)
        || !crate::address_space::user_range(address, WORD_BYTES, false)
    {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let Some((physical, offset)) = crate::address_space::frame_at(address) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    // The key is the physical frame and the offset inside it, never the virtual
    // address: two processes sharing a region need not map it at the same
    // address, and a key made from one would leave them unable to find each
    // other.
    let key = crate::scheduler::task::FutexKey {
        frame: physical,
        offset,
    };

    if operation == futex_abi::FUTEX_WAKE {
        // A wake takes no timeout.  A non-zero one is a caller whose arguments
        // do not fit the operation it named.
        if timeout != 0 {
            return CallOutcome::Return(encode_error(Error::InvalidArgument));
        }
        let woken = crate::scheduler::wake_futex(key, value);
        if woken > 0 {
            // SAFETY: the boot's inter-processor interrupt path, installed
            // before any program ran.  A task parked on another CPU is
            // `Runnable` in the table now, and that CPU has to be told.
            unsafe { arch::send_ipi_to_others() };
        }
        arch::serial::write_str("protofire: futex woke ");
        arch::serial::write_u32(woken as u32);
        arch::serial::write_str(" waiter(s) on one key\n");
        return CallOutcome::Return(woken);
    }

    // FUTEX_WAIT.  The deadline is optional, and converting it is the clock's
    // job: a build with no clock cannot honour a timeout and says so rather
    // than parking for ever.
    let deadline = if timeout == 0 {
        None
    } else {
        match crate::scheduler::deadline_in_microseconds(timeout as u64) {
            Some(until) => Some(until),
            None => return CallOutcome::Return(encode_error(Error::NotImplemented)),
        }
    };

    let Ok(expected) = u32::try_from(value) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };

    // The compare runs **inside** the scheduler's lock, which is the argument
    // this whole call is arranged around.  `parked` is `Some(false)` when the
    // word had moved by the time the lock was taken, which is the ordinary race
    // the caller retries.
    let parked = crate::scheduler::wait_on_futex_unless(key, expected, deadline, frame, || {
        // SAFETY: the address was admitted for four bytes above, and the
        // scheduler's lock is held for the whole of this read and the park
        // that may follow it.
        unsafe { core::ptr::read_volatile(address as *const u32) }
    });

    match parked {
        // The word moved between the caller's check and this one: the call was
        // well formed and lost the race, which is what `WouldBlock` says and
        // why neither `InvalidArgument` nor `Busy` would do.
        Some(false) => CallOutcome::Return(encode_error(Error::WouldBlock)),
        Some(true) => {
            arch::serial::write_str("protofire: futex parked one task on one key\n");
            // The wait answers zero when the task resumes, and the value has
            // to be in **this** frame: `advance` saves the frame it is given
            // into the task it is leaving, so a zero written anywhere else is
            // a zero the program never sees.  Measured: without this the child
            // exited with the syscall **number** left in its return register.
            arch::set_return_value(frame, 0);
            // The task is parked, so the frame must describe whatever runs
            // next: the rule `Sleep` follows, for the same reason.
            match crate::scheduler::advance(frame, false) {
                CallOutcome::Return(_) => CallOutcome::Exit,
                CallOutcome::Exit => {
                    arch::serial::write_str("protofire: nothing runnable for this cpu, waiting\n");
                    crate::scheduler::idle_until_woken();
                    crate::scheduler::switch_without_saving(frame)
                }
            }
        }
        // No scheduler, which is a host build.  A program told it waited would
        // be one whose ordering lied.
        None => CallOutcome::Return(encode_error(Error::NotImplemented)),
    }
}

/// A host has no page tables and no scheduler to park on.
#[cfg(not(target_os = "none"))]
fn dispatch(_call: arch::CallFrame, _frame: &mut arch::Context) -> CallOutcome {
    CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented))
}
