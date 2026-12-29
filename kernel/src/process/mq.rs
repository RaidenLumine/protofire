//! kernel/src/process/mq.rs
//!
//! The message-queue family: making one, closing it, sending, receiving,
//! registering the notification, and removing the name.
//!
//! ## What this family serves
//!
//! Six numbers.  `MqOpen` makes a queue or finds the one a key names, the
//! way `ShmGet` does, `IPC_CREAT` to create and `IPC_PRIVATE` for one
//! nobody else can find; `MqClose` returns the descriptor; `MqSend` and
//! `MqReceive` move the messages, parking the rewinding way on the queue's
//! key when the queue is full or empty; `MqNotify` registers the
//! signal a send from empty queues for its owner; `MqUnlink` marks the
//! name.  The object and its table are `crate::mq`'s, and the notification
//! Notification is answered directly in the queue.

use abi::Error;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// Serve the message-queue family, or answer `None` for another number.
pub(crate) fn serve_mq(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    let _ = frame;
    if number == SyscallNumber::MqOpen as usize {
        return Some(open(call));
    }
    if number == SyscallNumber::MqClose as usize {
        return Some(close(call, caller));
    }
    if number == SyscallNumber::MqSend as usize {
        return Some(send(call, frame, caller));
    }
    if number == SyscallNumber::MqReceive as usize {
        return Some(receive(call, frame, caller));
    }
    if number == SyscallNumber::MqNotify as usize {
        return Some(notify(call, caller));
    }
    if number == SyscallNumber::MqUnlink as usize {
        return Some(unlink(call));
    }
    None
}

/// Serve `MqOpen(key, capacity, max_message, flags)`: make, or find.
///
/// The flags are the shared-memory call's own: `IPC_CREAT` to create the
/// queue when the key names none, and a key of `IPC_PRIVATE` always makes
/// one, under an identifier nothing can name.  A key below zero that is not
/// `IPC_PRIVATE` names nothing this table can hold, and a queue whose
/// capacity or whose message bound is zero is a queue nothing can move
/// through: both are refused rather than made.
fn open(call: arch::CallFrame) -> CallOutcome {
    use abi::syscall::encode_error;

    let Ok(raw_key) = u32::try_from(call.arguments[0]) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let key = raw_key as i32;
    let capacity = call.arguments[1];
    let max_message = call.arguments[2];
    let flags = call.arguments[3];
    if syscall::validate_known_flags(flags, abi::memory::SHM_GET_KNOWN_FLAGS).is_err() {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let create = flags & abi::memory::IPC_CREAT != 0;
    if key != abi::memory::IPC_PRIVATE && key < 0 {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    if crate::mq::validate_bounds(capacity, max_message).is_err() {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
    let uid = crate::scheduler::current_uid().unwrap_or(security::token::ROOT_USER_ID);
    let queue = match crate::mq::find(key) {
        // The bounds are the maker's: a second open of one queue answers
        // the queue, and its bounds stay what the first open set, which is
        // what "one queue" means.
        Some(queue) => {
            if !queue.allows_uid(uid) {
                return CallOutcome::Return(encode_error(Error::PermissionDenied));
            }
            queue
        }
        None => {
            if !create && key != abi::memory::IPC_PRIVATE {
                return CallOutcome::Return(encode_error(Error::NotFound));
            }
            if key == abi::memory::IPC_PRIVATE {
                // A private queue is found by its descriptor and never by a
                // key, so it does not go in the table: the table is the
                // named queues', and an entry holding an `Arc` that only a
                // descriptor holds would be a queue whose death its own
                // close could not bring about.
                let queue = alloc::sync::Arc::new(crate::mq::Queue::new_with_owner(
                    crate::mq::next_private(),
                    capacity,
                    max_message,
                    uid,
                ));
                return match crate::syscall::table::attach_mq(queue, owner) {
                    Some(descriptor) => {
                        arch::serial::write_str("protofire: mq made, descriptor ");
                        arch::serial::write_u32(descriptor as u32);
                        arch::serial::write_str(", private\n");
                        CallOutcome::Return(descriptor)
                    }
                    None => CallOutcome::Return(encode_error(Error::OutOfMemory)),
                };
            }
            let queue = alloc::sync::Arc::new(crate::mq::Queue::new_with_owner(
                key,
                capacity,
                max_message,
                uid,
            ));
            crate::mq::insert(queue.clone());
            queue
        }
    };
    let Some(descriptor) = crate::syscall::table::attach_mq(queue, owner) else {
        return CallOutcome::Return(encode_error(Error::OutOfMemory));
    };
    arch::serial::write_str("protofire: mq made, descriptor ");
    arch::serial::write_u32(descriptor as u32);
    arch::serial::write_str(", named\n");
    CallOutcome::Return(descriptor)
}

/// Serve `MqClose(descriptor)`: the descriptor goes back, the queue stays.
///
/// The close is the table's own, and the queue's life is the `Arc`'s: the
/// last descriptor's close is what drops the last reference, and a mark an
/// `MqUnlink` left is taken by that drop, not by the close of any one
/// handle.
fn close(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let descriptor = call.arguments[0];
    match crate::syscall::table::close_mq_for(descriptor, caller) {
        Ok(()) => {
            arch::serial::write_str("protofire: mq closed, descriptor ");
            arch::serial::write_u32(descriptor as u32);
            arch::serial::write_str("\n");
            CallOutcome::Return(0)
        }
        Err(error) => CallOutcome::Return(encode_error(error)),
    }
}

/// Serve `MqSend(descriptor, buffer, length, priority)`: one message, at
/// the back.
///
/// The priority must be zero: priorities are a meaning this queue has not
/// taken up, and a word that meant nothing would be a caller whose ordering
/// request was silently ignored.  The send parks the rewinding way when the
/// queue is full, and the retried send is the one that lands.
fn send(call: arch::CallFrame, frame: &mut arch::Context, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let descriptor = call.arguments[0];
    let buffer = call.arguments[1];
    let length = call.arguments[2];
    let priority = call.arguments[3];
    if priority != 0 {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let queue = match crate::syscall::table::mq_at_with_rights(
        descriptor,
        caller,
        rights::HANDLE_RIGHT_WRITE,
    ) {
        Ok(queue) => queue,
        Err(error) => {
            return CallOutcome::Return(encode_error(if error == Error::PermissionDenied {
                Error::PermissionDenied
            } else {
                Error::InvalidArgument
            }));
        }
    };
    if length == 0
        || length > queue.max_message()
        || !crate::address_space::user_range(buffer, length, false)
    {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    // Bounce the user message into a kernel `Vec<u8>` before acquiring
    // `SCHEDULER.lock()` so `block_on_object` neither dereferences user memory
    // nor allocates on the heap while holding the scheduler spinlock.
    let mut staged = match super::bounce_buffer(length, queue.max_message()) {
        Ok(mut bytes) => {
            // SAFETY: `user_range(buffer, length, false)` admitted the range
            // inside the calling task's user window, and `bytes.len() == length`.
            unsafe {
                core::ptr::copy_nonoverlapping(buffer as *const u8, bytes.as_mut_ptr(), length);
            }
            Some(bytes)
        }
        Err(error) => return CallOutcome::Return(encode_error(error)),
    };
    let key = queue.key();
    // Only a full queue parks; a message the queue can never take (longer
    // than its bound) is answered with its error instead of being mistaken
    // for "not ready yet", which would park the sender forever.
    let Some(outcome) = crate::scheduler::block_on_object(key, None, frame, || {
        match queue.try_send_owned(&mut staged) {
            Ok(was_empty) => Some(Ok(was_empty)),
            Err(Error::Busy) => None,
            Err(error) => Some(Err(error)),
        }
    }) else {
        // Parked, full, and the pipe's shape from here: the wake retries
        // the send, and the retried one is the send that lands.
        arch::serial::write_str("protofire: mq parked one sender on its key\n");
        if !crate::scheduler::has_selectable() {
            crate::scheduler::idle_until_woken();
        }
        return crate::scheduler::switch_without_saving(frame);
    };
    let was_empty = match outcome {
        Ok(was_empty) => was_empty,
        Err(error) => return CallOutcome::Return(encode_error(error)),
    };
    let woken = crate::epoll::notify(key);
    if woken > 0 {
        // SAFETY: the boot's own IPI path, installed before any program ran.
        unsafe { arch::send_ipi_to_others() };
    }
    // A send that moved the queue from empty to not-empty is the fact the
    // notification's owner asked to be told, once: the registration is
    // taken when it fires, so this is the one send that queues it.
    if was_empty && let Some((pid, signal, payload)) = queue.take_notify() {
        let sender = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
        match crate::scheduler::send_signal(sender, pid, signal, payload) {
            Ok(()) => arch::serial::write_str("protofire: mq notified its owner\n"),
            Err(_) => arch::serial::write_str("protofire: mq notify lost, process gone\n"),
        }
    }
    arch::serial::write_str("protofire: mq send delivered ");
    arch::serial::write_u32(length as u32);
    arch::serial::write_str(" byte(s), woke ");
    arch::serial::write_u32(woken as u32);
    arch::serial::write_str("\n");
    CallOutcome::Return(length)
}

/// Serve `MqReceive(descriptor, buffer, length)`: the oldest message.
///
/// The buffer must hold the whole message, and a take that would truncate
/// is refused with the message left where it was.  The receive parks the
/// rewinding way when the queue is empty, and the retried receive is the
/// one that takes.
fn receive(call: arch::CallFrame, frame: &mut arch::Context, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let descriptor = call.arguments[0];
    let buffer = call.arguments[1];
    let length = call.arguments[2];
    let queue = match crate::syscall::table::mq_at_with_rights(
        descriptor,
        caller,
        rights::HANDLE_RIGHT_READ,
    ) {
        Ok(queue) => queue,
        Err(error) => {
            return CallOutcome::Return(encode_error(if error == Error::PermissionDenied {
                Error::PermissionDenied
            } else {
                Error::InvalidArgument
            }));
        }
    };
    if length == 0 || !crate::process::prepare_user_write(buffer, length) {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    // The take runs under the scheduler's lock, so it fills a kernel buffer:
    // the queue's own bound is enough, because no message is longer.
    let mut bytes = match super::bounce_buffer(length, queue.max_message()) {
        Ok(bytes) => bytes,
        Err(error) => return CallOutcome::Return(encode_error(error)),
    };
    let key = queue.key();
    let outcome = crate::scheduler::block_on_object(key, None, frame, || {
        match queue.try_receive(&mut bytes) {
            Ok(Some(count)) => Some(Ok(count)),
            Ok(None) => None,
            Err(error) => Some(Err(error)),
        }
    });
    let Some(outcome) = outcome else {
        // Parked, empty, and the retried receive is the one that takes.
        arch::serial::write_str("protofire: mq parked one reader on its key\n");
        if !crate::scheduler::has_selectable() {
            crate::scheduler::idle_until_woken();
        }
        return crate::scheduler::switch_without_saving(frame);
    };
    let count = match outcome {
        Ok(count) => count,
        Err(error) => return CallOutcome::Return(encode_error(error)),
    };
    super::copy_to_user(buffer, &bytes[..count]);
    let woken = crate::epoll::notify(key);
    if woken > 0 {
        // SAFETY: the boot's own IPI path, installed before any program ran.
        unsafe { arch::send_ipi_to_others() };
    }
    arch::serial::write_str("protofire: mq receive took ");
    arch::serial::write_u32(count as u32);
    arch::serial::write_str(" byte(s)\n");
    CallOutcome::Return(count)
}

/// Serve `MqNotify(descriptor, signal, payload)`: who a send from empty
/// tells.
///
/// A signal of zero withdraws the registration, which is what a caller that
/// no longer wants the news asks for; a signal outside the ABI's range is
/// refused, for the reason every signal word is checked.
fn notify(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    let descriptor = call.arguments[0];
    let signal = call.arguments[1];
    let payload = call.arguments[2];
    let queue = match crate::syscall::table::mq_at_with_rights(
        descriptor,
        caller,
        rights::HANDLE_RIGHT_WRITE,
    ) {
        Ok(queue) => queue,
        Err(error) => {
            return CallOutcome::Return(encode_error(if error == Error::PermissionDenied {
                Error::PermissionDenied
            } else {
                Error::InvalidArgument
            }));
        }
    };
    let pid = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
    let uid = crate::scheduler::current_uid().unwrap_or(security::token::ROOT_USER_ID);
    if !queue.allows_uid(uid) {
        return CallOutcome::Return(encode_error(Error::PermissionDenied));
    }
    if signal == 0 {
        queue.withdraw_notify();
        arch::serial::write_str("protofire: mq notify withdrawn\n");
        return CallOutcome::Return(0);
    }
    if !abi::process::is_valid_process_signal(signal) || signal == abi::process::SIGKILL {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    queue.register_notify(pid, signal, payload);
    arch::serial::write_str("protofire: mq notify registered for signal ");
    arch::serial::write_u32(signal as u32);
    arch::serial::write_str("\n");
    CallOutcome::Return(0)
}

/// Serve `MqUnlink(key, flags)`: the name goes, the queue waits for its
/// last descriptor.
///
/// The flags carry `IPC_RMID`, the shared-memory call's word, and anything
/// else is a meaning this ABI has not taken up.  A key that names nothing
/// is `NotFound`, the answer a caller checks its own argument against.
fn unlink(call: arch::CallFrame) -> CallOutcome {
    use abi::syscall::encode_error;

    let Ok(raw_key) = u32::try_from(call.arguments[0]) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let key = raw_key as i32;
    let flags = call.arguments[1];
    if flags != abi::memory::IPC_RMID {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let Some(queue) = crate::mq::find(key) else {
        return CallOutcome::Return(encode_error(Error::NotFound));
    };
    let uid = crate::scheduler::current_uid().unwrap_or(security::token::ROOT_USER_ID);
    if !queue.allows_uid(uid) {
        return CallOutcome::Return(encode_error(Error::PermissionDenied));
    }
    queue.mark();
    crate::mq::remove(key);
    arch::serial::write_str("protofire: mq unlinked, key ");
    arch::serial::write_hex(key as u64);
    arch::serial::write_str("\n");
    CallOutcome::Return(0)
}
