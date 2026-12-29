//! kernel/src/process/timer.rs
//!
//! The timer family: making a timer, arming it, asking how much is left, and
//! ending it.
//!
//! ## What this family serves
//!
//! Four numbers.  `TimerCreate` makes a timer that is not armed, `TimerSetTime`
//! arms or disarms one, `TimerGetTime` answers the time left, `TimerDelete`
//! ends one.  The read that parks until the deadline is the `Read` family's,
//! in `io.rs` beside the event's, because it is descriptor I/O and this file
//! is control.
//!
//! ## What is not here
//!
//! A POSIX timer's expiry reaches its owner through a signal named in a
//! `sigevent`; this family has none.  A timer here is observed by reading its
//! descriptor or by asking `TimerGetTime`, and a caller that passes a non-zero
//! `sigevent` pointer is refused rather than silently given a timer that
//! never signals: a call whose meaning it understood only in part is a call
//! to refuse, the rule the futex's absent operations follow.

use abi::Error;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// Serve the timer family, or answer `None` when the number is something else.
pub(crate) fn serve_timer(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    let _ = frame;
    if number == SyscallNumber::TimerCreate as usize {
        return Some(create(call));
    }
    if number == SyscallNumber::TimerSetTime as usize {
        return Some(set_time(call, caller));
    }
    if number == SyscallNumber::TimerGetTime as usize {
        return Some(get_time(call, caller));
    }
    if number == SyscallNumber::TimerDelete as usize {
        return Some(delete(call, caller));
    }
    None
}

/// Serve `TimerCreate(clock, sigevent)`: a timer that is not armed.
///
/// The clock must be zero.  This machine has one clock, the counter the
/// scheduler compares deadlines against, and a caller naming another is one
/// this ABI cannot serve honestly: answering the only clock while accepting
/// the name of any would be a lie the caller's own code pays for.  The
/// `sigevent` must be zero for the reason the module comment gives.
fn create(call: arch::CallFrame) -> CallOutcome {
    use abi::syscall::encode_error;

    let clock = call.arguments[0];
    let sigevent = call.arguments[1];
    if clock != 0 || sigevent != 0 {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
    let timer = alloc::sync::Arc::new(crate::timer::Timer::new());
    let Some(descriptor) = crate::syscall::table::attach_timer(timer, owner) else {
        return CallOutcome::Return(encode_error(Error::OutOfMemory));
    };
    arch::serial::write_str("protofire: timer made, descriptor ");
    arch::serial::write_u32(descriptor as u32);
    arch::serial::write_str(", disarmed\n");
    CallOutcome::Return(descriptor)
}

/// Serve `TimerSetTime(descriptor, microseconds, flags)`: arm, or disarm.
///
/// A zero duration disarms the timer and leaves nothing to fire.  A non-zero
/// one arms it to fire once, that many microseconds from now; arming an
/// already-armed timer replaces the deadline, which is the reading
/// `timer_settime` has always had.  The re-arm wakes the timer's key, so a
/// reader parked on the old deadline looks again and parks on the new one
/// rather than sleeping until a moment the timer no longer names.
fn set_time(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let descriptor = call.arguments[0];
    let microseconds = call.arguments[1] as u64;
    let flags = call.arguments[2];
    if flags != 0 {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let timer = match crate::syscall::table::timer_at_with_rights(
        descriptor,
        caller,
        rights::HANDLE_RIGHT_WRITE,
    ) {
        Ok(timer) => timer,
        Err(error) => {
            return CallOutcome::Return(encode_error(if error == Error::PermissionDenied {
                Error::PermissionDenied
            } else {
                Error::InvalidArgument
            }));
        }
    };
    let deadline = if microseconds == 0 {
        timer.disarm();
        None
    } else {
        match crate::scheduler::deadline_in_microseconds(microseconds) {
            Some(until) => {
                timer.arm(until);
                Some(until)
            }
            // A build with no clock cannot honour a duration and says so
            // rather than arming a timer that never fires, the answer
            // `Sleep` gives on the same build.
            None => return CallOutcome::Return(encode_error(Error::NotImplemented)),
        }
    };
    // The one call: the keyed wake and the fan-out together, so an instance
    // registered on this timer also re-scans, and a reader parked on the old
    // deadline and a waiter on the instance's key both get the news.
    let woken = crate::epoll::notify(timer.key());
    if woken > 0 {
        // SAFETY: the boot's inter-processor interrupt path, installed
        // before any program ran.  A reader parked on another CPU is
        // `Runnable` in the table now, and that CPU has to be told.
        unsafe { arch::send_ipi_to_others() };
    }
    match deadline {
        Some(until) => {
            arch::serial::write_str("protofire: timer armed to counter ");
            arch::serial::write_u32(until as u32);
        }
        None => arch::serial::write_str("protofire: timer disarmed"),
    }
    arch::serial::write_str(", woke ");
    arch::serial::write_u32(woken as u32);
    arch::serial::write_str(" reader(s)\n");
    CallOutcome::Return(0)
}

/// Serve `TimerGetTime(descriptor)`: the microseconds left, or zero.
///
/// Zero covers both "expired" and "disarmed", which is the answer a caller
/// that asks a moment late wants either way: there is nothing left to wait
/// for.  A disarmed timer and a fired one are told apart by the read, not by
/// this number.
fn get_time(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let descriptor = call.arguments[0];
    let timer = match crate::syscall::table::timer_at_with_rights(
        descriptor,
        caller,
        rights::HANDLE_RIGHT_READ,
    ) {
        Ok(timer) => timer,
        Err(error) => {
            return CallOutcome::Return(encode_error(if error == Error::PermissionDenied {
                Error::PermissionDenied
            } else {
                Error::InvalidArgument
            }));
        }
    };
    let deadline = timer.deadline();
    let remaining = if deadline == 0 {
        Some(0)
    } else {
        crate::scheduler::remaining_microseconds(deadline)
    };
    let Some(remaining) = remaining else {
        return CallOutcome::Return(encode_error(Error::NotImplemented));
    };
    arch::serial::write_str("protofire: timer gettime answered a remaining time\n");
    CallOutcome::Return(remaining as usize)
}

/// Serve `TimerDelete(descriptor)`: the timer ends, its slot is returned.
///
/// The close is the table's own, on the same terms every descriptor closes:
/// the holder's word, and nobody else's.  A reader parked on the timer keeps
/// its deadline, so the clock still releases it at the moment the timer was
/// armed to; what it finds then is a descriptor that no longer names a timer,
/// and the read answers the error for that.
fn delete(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let descriptor = call.arguments[0];
    match crate::syscall::table::close_timer_for(descriptor, caller) {
        Ok(()) => {
            arch::serial::write_str("protofire: timer deleted, descriptor ");
            arch::serial::write_u32(descriptor as u32);
            arch::serial::write_str("\n");
            CallOutcome::Return(0)
        }
        Err(error) => CallOutcome::Return(encode_error(error)),
    }
}
