//! kernel/src/process/epoll.rs
//!
//! The epoll family: making an instance, changing its interest list, and
//! waiting for what it finds ready.
//!
//! ## What this family serves
//!
//! Three numbers.  `EpollCreate` makes an instance, `EpollCtl` changes its
//! interest list, `EpollWait` parks on the instance's key until one of its
//! interests is ready or its deadline passes.  The mechanism under all
//! three, the registration table and the fan-out, is `crate::epoll`'s.
//!
//! ## The scan holds no lock
//!
//! A readiness question takes the registry's lock, and the registry's comes
//! before the scheduler's everywhere: a handler asks who owns a descriptor,
//! and a signal descriptor asks what is pending, both with the registry held.
//! A scan inside the park's recheck took the two the other way round, which is
//! a deadlock between two CPUs and, for a signal descriptor, between one CPU
//! and itself.  So the scan runs first, and the recheck compares one number:
//! the instance's count of wakes, read before the scan.  A wake that arrived
//! in between moved it, and the scan is made again.

use abi::Error;
use abi::epoll as epoll_abi;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// How many records one wait's answer holds.
const ANSWER_EVENTS: usize = epoll_abi::EPOLL_MAX_EVENTS;

/// One ready descriptor, waiting to be written out.
#[derive(Clone, Copy)]
struct Ready {
    events: u32,
    data: u64,
}

/// Serve the epoll family, or answer `None` when the number is something else.
pub(crate) fn serve_epoll(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    if number == SyscallNumber::EpollCreate as usize {
        return Some(create(call));
    }
    if number == SyscallNumber::EpollCtl as usize {
        return Some(ctl(call, caller));
    }
    if number == SyscallNumber::EpollWait as usize {
        return Some(wait(call, frame, caller));
    }
    None
}

/// Serve `EpollCreate(flags)`: an instance with an empty interest list.
///
/// The flags are zero: a meaning this ABI has not taken up is refused
/// rather than ignored, the rule `TimerFd`'s flags word keeps.
fn create(call: arch::CallFrame) -> CallOutcome {
    use abi::syscall::encode_error;

    let flags = call.arguments[0];
    if flags != 0 {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
    let epoll = alloc::sync::Arc::new(crate::epoll::Epoll::new());
    let Some(descriptor) = crate::syscall::table::attach_epoll(epoll.clone(), owner) else {
        return CallOutcome::Return(encode_error(Error::OutOfMemory));
    };
    arch::serial::write_str("protofire: epoll made, descriptor ");
    arch::serial::write_u32(descriptor as u32);
    arch::serial::write_str(", key ");
    arch::serial::write_hex(epoll.key().value());
    arch::serial::write_str("\n");
    CallOutcome::Return(descriptor)
}

/// Read the record an interest is set with, from the caller's memory.
///
/// Two words: the events, the caller's own data word.  `None` is a pointer
/// this caller may not read there, and the answer for it is the caller's to
/// retry, which is why this reads rather than the table.
fn read_interest_record(address: usize) -> Option<(u32, u64)> {
    if !crate::address_space::user_range(address, epoll_abi::EPOLL_EVENT_BYTES, false) {
        return None;
    }
    // SAFETY: the range is inside the user window and not empty, which
    // `user_range` checked, and the pages behind it are mapped in the
    // calling task's own root.
    let record =
        unsafe { core::slice::from_raw_parts(address as *const u8, epoll_abi::EPOLL_EVENT_BYTES) };
    let mut events = [0u8; 4];
    events.copy_from_slice(&record[epoll_abi::EPOLL_EVENT_EVENTS_OFFSET..][..4]);
    let mut data = [0u8; 8];
    data.copy_from_slice(&record[epoll_abi::EPOLL_EVENT_DATA_OFFSET..][..8]);
    Some((u32::from_le_bytes(events), u64::from_le_bytes(data)))
}

/// Serve `EpollCtl(epfd, operation, fd, record)`: the interest list changed.
fn ctl(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let epfd = call.arguments[0];
    let operation = call.arguments[1];
    let fd = call.arguments[2];
    let record = call.arguments[3];

    if !epoll_abi::epoll_operation_known(operation) {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let Some(epoll) = crate::syscall::table::epoll_at(epfd, caller) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };

    if operation == epoll_abi::EPOLL_CTL_DEL {
        // Resolve the caller's object key (if the descriptor is still open) so
        // a forked child that inherited both the epoll instance and the target
        // descriptor can delete the parent's entry without letting an unrelated
        // process delete a different object sharing the same fd number.
        let (object, pipe_end) = crate::syscall::table::interest_target_at(fd, caller)
            .ok()
            .unwrap_or((None, None));
        // A removal takes the interest out and its registration with it,
        // and wakes the instance, because a waiter parked on a list this
        // call just shortened is a waiter whose answer may have changed.
        if let Some(removed) = epoll.remove(fd, caller, object, pipe_end) {
            if let Some(object) = removed.object {
                crate::epoll::unregister(object, epoll.key());
            }
            let woken = epoll.wake();
            if woken > 0 {
                // SAFETY: the boot's own IPI path, installed before any
                // program ran.
                unsafe { arch::send_ipi_to_others() };
            }
            arch::serial::write_str("protofire: epoll removed descriptor ");
            arch::serial::write_u32(fd as u32);
            arch::serial::write_str("\n");
            return CallOutcome::Return(0);
        }
        return CallOutcome::Return(encode_error(Error::NotFound));
    }

    // ADD and MOD both carry the record, and both ask about the descriptor
    // before they touch the list: an interest on a descriptor this caller
    // does not hold, or on one whose readiness varies without a wake to
    // name it, is refused here rather than parked on later.
    let Some((events, data)) = read_interest_record(record) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    if !epoll_abi::epoll_events_known(events) {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let (object, pipe_end) = match crate::syscall::table::interest_target_at(fd, caller) {
        Ok(target) => target,
        Err(error) => return CallOutcome::Return(encode_error(error)),
    };
    let interest = crate::epoll::Interest {
        descriptor: fd,
        caller,
        events,
        data,
        object,
        pipe_end,
    };
    let replaced_object = match operation {
        epoll_abi::EPOLL_CTL_ADD => {
            if !epoll.add(interest) {
                return CallOutcome::Return(encode_error(Error::AlreadyExists));
            }
            None
        }
        // The only other operation here is MOD: the dispatch checked the
        // operation and DEL went above, so a third arm is unreachable and
        // the list change below is the modify.
        _ => match epoll.modify(interest) {
            Some(previous) => previous,
            None => return CallOutcome::Return(encode_error(Error::NotFound)),
        },
    };
    if let Some(previous) = replaced_object
        && Some(previous) != object
    {
        crate::epoll::unregister(previous, epoll.key());
    }
    // A file's interest is registered under no key, because its readiness
    // never changes and there is nothing to fan out to; every other kind
    // registers, and that is what makes the wake reach this instance.
    if let Some(object) = object {
        crate::epoll::register(object, epoll.instance());
    }
    let woken = epoll.wake();
    if woken > 0 {
        // SAFETY: the boot's own IPI path, installed before any program ran.
        unsafe { arch::send_ipi_to_others() };
    }
    arch::serial::write_str(if operation == epoll_abi::EPOLL_CTL_ADD {
        "protofire: epoll added descriptor "
    } else {
        "protofire: epoll modified descriptor "
    });
    arch::serial::write_u32(fd as u32);
    arch::serial::write_str("\n");
    CallOutcome::Return(0)
}

/// Serve `EpollWait(epfd, events, max, timeout)`: the descriptors ready now.
///
/// The park's recheck is the instance's count of wakes, and a wake that fires
/// the key retries the call, so the retry is the scan that sees the change.  A
/// wake that fired for an entry that is not ready any more is a spurious
/// wakeup this scan absorbs, and a timeout is the deadline the park
/// carries, ended by the same pass that ends a `Sleep`.
fn wait(call: arch::CallFrame, frame: &mut arch::Context, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let epfd = call.arguments[0];
    let buffer = call.arguments[1];
    let max_events = call.arguments[2];
    let timeout = call.arguments[3] as u64;

    let Some(epoll) = crate::syscall::table::epoll_at(epfd, caller) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    if max_events == 0 || max_events > ANSWER_EVENTS {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let answer_bytes = max_events * epoll_abi::EPOLL_EVENT_BYTES;
    if !crate::process::prepare_user_write(buffer, answer_bytes) {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    // `usize::MAX` is for ever, the shape a caller that passed `-1` sends.
    //
    // The deadline is the **stored** one when this entry is the re-entry the
    // rewind made, and a fresh conversion when it is not.  A relative
    // timeout recomputed by a re-entry would be a new wait: the wake that
    // ends the first one re-enters the call, the recomputation re-arms, and
    // the wait that ran out would never answer.  So the first entry stores
    // its conversion in the task's wait slot, the re-entry takes it and sees
    // the clock has passed, and the answer "zero, the wait ran out" is what
    // the re-entry returns.  Measured: without the slot the boot's reader
    // cycled park, wake and park for the whole of the machine's patience,
    // each park one fresh deadline long.
    let mut deadline = None;
    let mut expired = false;
    match crate::scheduler::take_wait_deadline() {
        Some(until) => {
            if crate::scheduler::clock_now().is_some_and(|now| now >= until) {
                expired = true;
            } else {
                deadline = Some(until);
                crate::scheduler::store_wait_deadline(until);
            }
        }
        None if timeout != usize::MAX as u64 && timeout != 0 => {
            match crate::scheduler::deadline_in_microseconds(timeout.saturating_mul(1_000)) {
                Some(until) => {
                    deadline = Some(until);
                    crate::scheduler::store_wait_deadline(until);
                }
                // A build with no clock cannot honour a timeout, the answer
                // `Sleep` gives on the same build.
                None => return CallOutcome::Return(encode_error(Error::NotImplemented)),
            }
        }
        None => {}
    };
    if expired {
        arch::serial::write_str("protofire: epoll wait answered nothing on its deadline\n");
        return CallOutcome::Return(0);
    }

    let mut ready: [Ready; ANSWER_EVENTS] = [Ready { events: 0, data: 0 }; ANSWER_EVENTS];

    let key = epoll.key();
    let outcome = loop {
        let seen = epoll.wakes();
        let found = scan(&epoll, caller, &mut ready[..max_events]);
        // A zero timeout answers now rather than parking; anything else with
        // nothing ready parks, and the wake or the expiry retries the call.
        // The expiry's own answer is the re-entry's, through the wait slot the
        // deadline was stored in.
        if found > 0 || timeout == 0 {
            break Some(found);
        }
        // Snapshot timer handles outside `SCHEDULER.lock()` so the recheck
        // closure only reads atomic deadlines and never acquires
        // `REGISTRY.lock()` under `SCHEDULER.lock()`.
        let timers = registered_timers(&epoll, caller);
        let timer_deadline = earliest_timer_deadline(&timers);
        let park_deadline = match (deadline, timer_deadline) {
            (Some(user), Some(timer)) => Some(user.min(timer)),
            (Some(user), None) => Some(user),
            (None, Some(timer)) => Some(timer),
            (None, None) => None,
        };
        let moved = crate::scheduler::block_on_object(key, park_deadline, frame, || {
            (epoll.wakes() != seen || earliest_timer_deadline(&timers) != timer_deadline)
                .then_some(())
        });
        if moved.is_none() {
            break None;
        }
    };

    let Some(count) = outcome else {
        // Parked, with the wait slot holding the deadline the expiry will
        // answer through.  The pipe's shape from here: **switch without
        // saving**,
        // because `advance` would save the frame it is given over the
        // rewound copy, and the wake would resume after the call instead of
        // at it.
        arch::serial::write_str("protofire: epoll parked one waiter on its key\n");
        if !crate::scheduler::has_selectable() {
            crate::scheduler::idle_until_woken();
        }
        return crate::scheduler::switch_without_saving(frame);
    };

    // The wait is answered, and the slot with it: a deadline consumed by a
    // ready answer is a deadline that must not outlive the wait it was
    // stored for.
    crate::scheduler::clear_wait_deadline();

    // SAFETY: `answer_bytes` were admitted writable above, and `count` is
    // at most `max_events`, so the writes stay inside what was admitted.
    let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, answer_bytes) };
    for (index, entry) in ready.iter().take(count).enumerate() {
        let at = index * epoll_abi::EPOLL_EVENT_BYTES;
        destination[at + epoll_abi::EPOLL_EVENT_EVENTS_OFFSET..][..4]
            .copy_from_slice(&entry.events.to_le_bytes());
        destination[at + epoll_abi::EPOLL_EVENT_DATA_OFFSET..][..8]
            .copy_from_slice(&entry.data.to_le_bytes());
    }
    if count == 0 {
        arch::serial::write_str("protofire: epoll wait answered nothing on its deadline\n");
    } else {
        arch::serial::write_str("protofire: epoll wait answered ");
        arch::serial::write_u32(count as u32);
        arch::serial::write_str(" descriptor(s)\n");
    }
    CallOutcome::Return(count)
}

/// Collect the live timer objects referenced by `epoll`'s interests.
fn registered_timers(
    epoll: &crate::epoll::Epoll,
    waiter: Option<u32>,
) -> alloc::vec::Vec<alloc::sync::Arc<crate::timer::Timer>> {
    let mut timers = alloc::vec::Vec::new();
    for interest in epoll.interest() {
        if let Some(timer) = crate::syscall::table::timer_for_interest(
            interest.descriptor,
            interest.object,
            interest.caller,
            waiter,
        ) {
            timers.push(timer);
        }
    }
    timers
}

/// Earliest armed timer deadline among the snapshotted timers, if any.
fn earliest_timer_deadline(timers: &[alloc::sync::Arc<crate::timer::Timer>]) -> Option<u64> {
    let mut earliest: Option<u64> = None;
    for timer in timers {
        let deadline = timer.deadline();
        if deadline == 0 {
            continue;
        }
        earliest = Some(match earliest {
            Some(current) => current.min(deadline),
            None => deadline,
        });
    }
    earliest
}

/// Fill `ready` with what the instance's interests answer now, and answer how
/// many entries that was.
///
/// An entry whose descriptor names nothing any more, or names another object,
/// is dropped and its registration taken back: a descriptor number a later
/// open reuses is a stranger.  A live descriptor that reports `POLL_ERR` stays
/// registered and reports `EPOLL_ERR`.
fn scan(epoll: &crate::epoll::Epoll, waiter: Option<u32>, ready: &mut [Ready]) -> usize {
    let mut found = 0usize;
    for interest in epoll.interest() {
        if found >= ready.len() {
            break;
        }
        let Some(readiness) = crate::syscall::table::readiness_of_interest(
            interest.descriptor,
            interest.object,
            interest.pipe_end,
            interest.caller,
            waiter,
        ) else {
            let removed = epoll.remove(
                interest.descriptor,
                interest.caller,
                interest.object,
                interest.pipe_end,
            );
            if let (Some(_), Some(object)) = (removed, interest.object) {
                crate::epoll::unregister(object, epoll.key());
            }
            arch::serial::write_str("protofire: epoll dropped a dead interest, descriptor ");
            arch::serial::write_u32(interest.descriptor as u32);
            arch::serial::write_str("\n");
            continue;
        };
        let mut reported = 0u32;
        if readiness & abi::fs::POLL_IN != 0 && interest.events & epoll_abi::EPOLL_IN != 0 {
            reported |= epoll_abi::EPOLL_IN;
        }
        if readiness & abi::fs::POLL_OUT != 0 && interest.events & epoll_abi::EPOLL_OUT != 0 {
            reported |= epoll_abi::EPOLL_OUT;
        }
        if readiness & abi::fs::POLL_HUP != 0 {
            reported |= epoll_abi::EPOLL_HUP;
        }
        if readiness & abi::fs::POLL_ERR != 0 {
            reported |= epoll_abi::EPOLL_ERR;
        }
        if reported == 0 {
            continue;
        }
        ready[found] = Ready {
            events: reported,
            data: interest.data,
        };
        found += 1;
    }
    found
}
