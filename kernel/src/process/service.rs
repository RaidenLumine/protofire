//! kernel/src/process/service.rs
//!
//! The service family: a handle to what the boot installed, and a submit
//! through it.
//!
//! ## What this family does not do
//!
//! It does not declare, start, or restart a service.  The kernel's table is
//! boot-written and frozen, and
//! [`docs/rfcs/0005`](../../docs/rfcs/
//! 0005-let-a-program-give-a-handle-to-another-process.md) confirms that rule
//! rather than reopening it: which services exist, in what order they start,
//! and when a crashed one is restarted is the supervisor's runbook, in user
//! space, where a restart is possible.  The two calls the ABI reserved for a
//! runtime declaration, `ServiceDeclare` and `ServiceStartAll`, stay refused
//! here, and this family is where that refusal now lives.

use abi::Error;
use syscall::SyscallNumber;

use async_io::BlockOp;
use async_io::Completion;
use async_io::CompletionStatus;
use async_io::Request;
use async_io::RequestId;

use arch::CallOutcome;

/// The most bytes a service's name may hold, which is the table's own bound.
///
/// The names the boot installs are its own `&'static str`s, the longest of
/// which is a handful of bytes; a bound a caller can exceed by accident is the
/// one that gets refused, and 32 is past every name this tree installs.
const SERVICE_NAME_MAX: usize = 32;

/// How many times a submit polls a service that left its request pending.
///
/// The clock answers in the call, so this is not spent today; it is the bound
/// a submit carries while the poll driver RFC 0005 names as open is still
/// open, and a service that is not done within it answers `TimedOut` rather
/// than parking a caller nothing would wake.
const SUBMIT_POLLS: usize = 8;

/// The most bytes one byte submit transfers, which is the bounce's bound.
///
/// Eight sectors, a page's worth on every machine this tree builds for, and
/// a bound that makes the bounce an allocation the submit path can afford to
/// refuse: a bigger transfer is the caller's loop of submits, and a request
/// whose size nothing bounds would be a bounce the kernel allocates because
/// a program said so.
const SERVICE_BYTES_MAX: usize = 4096;

/// The byte width one sector has, which every device this tree has spoken
/// to uses and the length must be a multiple of.
const SERVICE_SECTOR: usize = block::BLOCK_SIZE;

/// Where the byte submits' tokens come from.
///
/// The sequence bits of `BlockOp::token`, taken from one counter so two
/// submissions never share a token, however close together they arrive.
static SUBMIT_SEQUENCE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

/// Serve the service family, or answer `None` for another number.
pub(crate) fn serve_service(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    if number == SyscallNumber::ServiceOpen as usize {
        return Some(service_open(call, caller));
    }
    if number == SyscallNumber::ServiceSubmit as usize {
        return Some(service_submit(call, caller));
    }
    if number == SyscallNumber::SendHandle as usize {
        return Some(send_handle(call, caller));
    }
    if number == SyscallNumber::ReceiveHandle as usize {
        return receive_handle(frame, caller);
    }
    if number == SyscallNumber::ServiceSubmitBytes as usize {
        return Some(service_submit_bytes(call, frame, caller));
    }
    if number == SyscallNumber::ServiceDeclare as usize
        || number == SyscallNumber::ServiceStartAll as usize
    {
        // The table is boot-written and frozen, and the runbook is user
        // space's: a runtime declaration would reopen the rule the table's
        // own header argues, and a success here would tell a program the
        // kernel keeps a registry it does not keep.
        let _ = call;
        return Some(CallOutcome::Return(abi::syscall::encode_error(
            Error::NotImplemented,
        )));
    }
    None
}

/// Serve `ServiceOpen(name, length)`: a handle to the named service.
///
/// The name is read with the same user-range check every caller string takes,
/// and the table's own lookup answers the `Shared` the descriptor holds.  A
/// name nothing answers is `NotFound`, which is the honest answer for a table
/// the boot closed: the service does not exist, and no amount of retrying
/// makes the frozen table grow.
fn service_open(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    let address = call.arguments[0];
    let length = call.arguments[1];
    let Some(name) = super::app::read_string(address, length, SERVICE_NAME_MAX) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    // The block service reads raw sectors, below every filesystem and MAC
    // decision: only a privileged caller may hold it.
    if name == crate::service::BLOCK_NAME && !crate::process::privileged() {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    let Some(service) = crate::service::table::lookup(&name) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotFound));
    };
    let holder = caller.unwrap_or(crate::programs::BOOT_PROCESS);
    let Some(descriptor) = crate::syscall::table::attach_service(service, name.clone(), holder)
    else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::OutOfMemory));
    };
    arch::serial::write_str("protofire: service handle opened for \"");
    arch::serial::write_str(&name);
    arch::serial::write_str("\"\n");
    CallOutcome::Return(descriptor)
}

/// Serve `SendHandle(descriptor, peer)`: the handle moves.
///
/// The donor's slot is taken first, owner-checked, and the peer's mailbox is
/// where it lands.  Every failure hands the handle back, and the reinstall
/// may answer a different descriptor number than the one the donor named: a
/// successful send empties the slot the number held, so the donor's own
/// record of that number is stale after any send, success or failure.  A
/// send to the caller's own pid is refused: a move whose source and
/// destination are one slot is a `Dup` spelled strangely.
fn send_handle(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    let descriptor = call.arguments[0];
    let peer = call.arguments[1] as u32;
    let granted = call.arguments[2] as u32;
    let donor = caller.unwrap_or(crate::programs::BOOT_PROCESS);
    // A move whose source and destination are one process is a `Dup` spelled
    // strangely, and the refusal names it before anything is taken.
    if caller.is_some_and(|holder| holder == peer) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // A donor cannot give what it does not hold.  The check runs before the
    // take, so a refused grant leaves the table exactly as it was: RFC 0008's
    // rule, and the one line that makes a narrowed handle a grant rather than
    // a request.
    let Some(held) = crate::syscall::table::rights_of(descriptor, caller) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    if granted & !held != 0 {
        arch::serial::write_str("protofire: a send refused a grant outside the donor's rights\n");
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // The take and the move are two steps, and a failure in either hands the
    // handle back: the take's failure never moved anything, and the move's
    // carries it in the error.
    let taken = match crate::syscall::table::take_handle_from(descriptor, caller) {
        Ok(taken) => taken,
        Err(error) => return CallOutcome::Return(abi::syscall::encode_error(error)),
    };
    let (error, taken) = match crate::scheduler::send_handle(donor, peer, taken, granted) {
        Ok(()) => {
            arch::serial::write_str("protofire: a handle moved to process ");
            arch::serial::write_u32(peer);
            arch::serial::write_str(" with rights ");
            arch::serial::write_u32(granted);
            arch::serial::write_str("\n");
            return CallOutcome::Return(0);
        }
        Err((error, taken)) => (error, taken),
    };
    let returned = crate::syscall::table::insert_unowned_with_rights(taken, donor, held);
    arch::serial::write_str("protofire: a send refused, the handle is descriptor ");
    match returned {
        Some(number) => arch::serial::write_u32(number as u32),
        None => arch::serial::write_str("nowhere"),
    }
    arch::serial::write_str("\n");
    CallOutcome::Return(abi::syscall::encode_error(error))
}

/// Serve `ReceiveHandle()`: the oldest handle in the mailbox, installed.
///
/// The install re-owns the handle to this caller, which is the half the
/// transfer's move leaves to the receiver: between the send and the receive
/// the descriptor is nobody's, and the mailbox is where it waits.  An empty
/// mailbox parks the caller, the same rewinding park a signal's wait makes,
/// and the send's wake ends it.
fn receive_handle(frame: &mut arch::Context, caller: Option<u32>) -> Option<CallOutcome> {
    let Some((taken, donor, granted)) = crate::scheduler::receive_handle(frame) else {
        // Parked.  The frame was saved and the call restarts on the wake;
        // answering with this task's own frame would describe a call that
        // never finished.
        return Some(crate::scheduler::switch_without_saving(frame));
    };
    let holder = caller.unwrap_or(crate::programs::BOOT_PROCESS);
    // The recipient's handle carries the mask the donor granted, not the one
    // the object would default to: it never opened anything, so the grant is
    // the only record of what the move meant.
    let Some(descriptor) =
        crate::syscall::table::insert_unowned_with_rights(taken, holder, granted)
    else {
        return Some(CallOutcome::Return(abi::syscall::encode_error(
            Error::OutOfMemory,
        )));
    };
    arch::serial::write_str("protofire: a handle received from process ");
    arch::serial::write_u32(donor);
    arch::serial::write_str("\n");
    Some(CallOutcome::Return(descriptor))
}

/// Serve `ServiceSubmit(descriptor, argument, length)`: one request through a
/// handle.
///
/// The two words are the request's own, and the answer is the completion's
/// value; the clock answers the machine's counter, so a program that submits
/// and reads the value has driven a real source of values from ring 3.  The
/// token the kernel puts on the request is the descriptor's own number, which
/// is the one handle a submit carries and the one a completion returns.
fn service_submit(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    let descriptor = call.arguments[0];
    let argument = call.arguments[1] as u64;
    let length = call.arguments[2];
    // RFC 0008's check: the handle must carry the right the call needs.  A
    // handle narrowed to nothing reaches the object and may not read it,
    // which is the property the grant exists for.
    if !crate::syscall::table::rights_of(descriptor, caller)
        .is_some_and(|held| crate::syscall::table::allows(held, rights::HANDLE_RIGHT_READ))
    {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    let Some((service, name)) = crate::syscall::table::service_at(descriptor, caller) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    let mut service = service.lock();
    let token = RequestId::new(descriptor as u64);
    let mut request = Request::pending(token);
    request.argument = argument;
    request.length = length;
    let completion = match service.submit(request) {
        Some(completion) => completion,
        None => {
            // A service that left the request pending: poll the bounded number
            // of times a call can afford, and answer `TimedOut` past it.  The
            // deadline-slot park RFC 0005 designs lands with the first
            // deferring service, whose poll driver is the open question that
            // document names; no service in this table defers today, so the
            // bound is never spent.
            let mut answered = None;
            for _ in 0..SUBMIT_POLLS {
                service.poll();
                if let Some(completion) = service.take_completion() {
                    answered = Some(completion);
                    break;
                }
            }
            let Some(completion) = answered else {
                arch::serial::write_str("protofire: service submit timed out for \"");
                arch::serial::write_str(&name);
                arch::serial::write_str("\"\n");
                return CallOutcome::Return(abi::syscall::encode_error(Error::TimedOut));
            };
            completion
        }
    };
    if completion.id != token {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    match completion.status {
        CompletionStatus::Ok(value) => CallOutcome::Return(value),
        CompletionStatus::Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
    }
}

/// Serve `ServiceSubmitBytes(descriptor, direction, sector, buffer, length)`:
/// one read of a device through a handle, with the bytes the request moves.
///
/// The two-word submit cannot take bytes, and this is why: a request's buffer
/// address would become a user word, and a user word in the slot the queue
/// treats as kernel memory is the borrow RFC 0006 exists to forbid.  Here the
/// kernel builds the request instead.  The caller's bytes are never handed to
/// a service; the transfer moves them between the device and a **bounce**, a
/// kernel allocation this task's record owns for the request's life, and the
/// copy-back to the caller's buffer happens after the completion is taken, in
/// the task that owns both ends.
///
/// The park is the receive's idiom with a named wake: the record is the
/// re-entry's discriminator, the task parks on the service's own key, and the
/// tick -- or the idle loop, when nothing else runs -- polls the service and
/// wakes it.  A completion that arrived between the submit and the park is
/// answered by the re-check under the scheduler's lock, the same discipline
/// the pipe's waiter keeps.
fn service_submit_bytes(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    caller: Option<u32>,
) -> CallOutcome {
    let descriptor = call.arguments[0];
    let direction = call.arguments[1];
    let sector = call.arguments[2] as u64;
    let buffer = call.arguments[3];
    let length = call.arguments[4];
    // The volume is the boot's, and a raw write under a mounted filesystem is
    // a policy this build has not decided: the narrowing decision RFC 0005
    // holds open is what a write-capable handle would need, and until then
    // the refusal is the answer a caller can act on.
    if direction == 1 {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    if direction != 0
        || length == 0
        || !length.is_multiple_of(SERVICE_SECTOR)
        || length > SERVICE_BYTES_MAX
    {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::address_space::user_range(buffer, length, true) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // RFC 0008's check: the handle must carry the right the call needs.  A
    // handle narrowed to nothing reaches the object and may not read it,
    // which is the property the grant exists for.
    if !crate::syscall::table::rights_of(descriptor, caller)
        .is_some_and(|held| crate::syscall::table::allows(held, rights::HANDLE_RIGHT_READ))
    {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    let Some((service, name)) = crate::syscall::table::service_at(descriptor, caller) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    let Some(key) = crate::service::table::key_for(&name) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };

    // The re-entry.  A record in hand means the first entry already handed
    // the transfer to the device, and the wake that rewound this call into
    // running again is the wake that may have news; nothing here re-submits.
    let mut record = crate::scheduler::take_submit_record();
    if let Some(stored) = record.as_ref() {
        let completion = {
            let mut service = service.lock();
            service.take_completion()
        };
        match completion {
            Some(completion) if completion.id == stored.token => {
                let record = record.take().expect("the record in hand");
                return answer_byte_submit(record, completion);
            }
            // Not the token this record submitted under.  The service holds
            // one transfer at a time, so this is a broken invariant rather
            // than a race; answering the error clears the record a stuck
            // park would keep.
            Some(_) => {
                arch::serial::write_str("protofire: a block submit woke to a stranger's token\n");
                return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
            }
            // A wake with no news: the spurious case.  The record in hand
            // goes back to the park below, and the task waits again.
            None => {}
        }
    }

    // The first entry.  The bounce is the request's only home for bytes, and
    // the record that keeps it alive is built here, before the park, because
    // a completion that arrives inside the submit's own polls must find an
    // owner for the bytes all the same.
    if record.is_none() {
        let token = BlockOp::Read {
            sector,
            count: length / SERVICE_SECTOR,
        }
        .token(SUBMIT_SEQUENCE.fetch_add(1, core::sync::atomic::Ordering::Relaxed));
        let bounce = alloc::vec![0u8; length];
        let request = Request::with_arguments(token, bounce.as_ptr() as u64, length);
        let submitted = {
            let mut service = service.lock();
            service.submit(request)
        };

        // The fast path: a depth-one device finished inside the submit, and
        // a completion that arrives within the bounded polls is one the
        // caller's own polls drove.  Neither waits.
        let polled = match submitted {
            Some(completion) => Some(completion),
            None => {
                let mut service = service.lock();
                let mut answered = None;
                for _ in 0..SUBMIT_POLLS {
                    service.poll();
                    if let Some(completion) = service.take_completion() {
                        answered = Some(completion);
                        break;
                    }
                }
                answered
            }
        };
        if let Some(completion) = polled {
            return answer_byte_submit(
                crate::scheduler::task::ServiceSubmit {
                    token,
                    bounce,
                    user_buffer: buffer,
                    length,
                },
                completion,
            );
        }
        record = Some(crate::scheduler::task::ServiceSubmit {
            token,
            bounce,
            user_buffer: buffer,
            length,
        });
        arch::serial::write_str("protofire: a block submit waits for its device\n");
    }

    // The park, first entry and spurious re-entry alike: the record is
    // stored, the task parks on the service's key with the re-check under
    // the scheduler's lock, and the wake -- the tick's, after a poll that
    // produced the completion -- re-enters this call at the top.
    let record = record.take().expect("the first entry built one");
    crate::scheduler::store_submit_record(record);
    let answered = crate::scheduler::block_on_object(key, None, frame, || {
        let mut service = service.lock();
        service.take_completion()
    });
    let Some(completion) = answered else {
        // Parked.  The frame was saved and rewound; the wake re-enters the
        // call, where the record waits to be taken.
        return crate::scheduler::switch_without_saving(frame);
    };
    let Some(record) = crate::scheduler::take_submit_record() else {
        // The re-check answered, which only happens with a record stored
        // above; a take that found none is the same broken invariant the
        // re-entry's stranger's token names.
        arch::serial::write_str("protofire: a block submit answered with no record\n");
        return CallOutcome::Return(abi::syscall::encode_error(Error::InternalError));
    };
    answer_byte_submit(record, completion)
}

/// Copy the bounce to the caller's buffer and answer the completion.
///
/// The one place the request's bytes cross back to user memory, and the
/// reason the discipline holds: the copy runs in the task that owns the
/// bounce and the buffer, after the completion says the device is done with
/// the bounce, and the range was admitted writable at the first entry of
/// the very call whose record this is.
fn answer_byte_submit(
    record: crate::scheduler::task::ServiceSubmit,
    completion: Completion,
) -> CallOutcome {
    if !crate::address_space::user_range(record.user_buffer, record.length, true) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // The copy-back does not take a fault on purpose.  `user_range` admits a
    // fork-demoted page as the logically writable thing it is, and the
    // resolve that makes the write true runs **here**, page by page, as an
    // explicit call rather than as a supervisor-mode fault the trap path has
    // to classify -- measured on riscv64, where the faulting form killed the
    // kernel and this form resolves the same page the same way.  A page that
    // is neither writable nor copy-on-write is refused rather than written:
    // the caller named it, and a buffer it does not own is not the device's
    // to fill.
    let Some(root) = arch::installed_root_table() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    let first = record.user_buffer & !(paging::PAGE_SIZE - 1);
    let last = (record.user_buffer + record.length - 1) & !(paging::PAGE_SIZE - 1);
    let mut page = first;
    while page <= last {
        let writable = crate::address_space::permissions_of(root, page)
            .is_some_and(|perms| perms.is_some_and(|set| set.writable));
        if !writable {
            let resolved =
                crate::scheduler::with_current_space(crate::per_cpu::current_slot(), |space| {
                    crate::address_space::resolve_copy_on_write(space, page)
                })
                .unwrap_or(false);
            if !resolved {
                arch::serial::write_str("protofire: a block read refused its buffer\n");
                return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
            }
        }
        page += paging::PAGE_SIZE;
    }
    // SAFETY: the range was admitted by `user_range` above, for this task's
    // own buffer, and every page it touches was made writable by the walk
    // above; the bounce holds exactly `length` bytes the device finished
    // writing, which the completion's token matches.
    unsafe {
        core::ptr::copy_nonoverlapping(
            record.bounce.as_ptr(),
            record.user_buffer as *mut u8,
            record.length,
        );
    }
    match completion.status {
        CompletionStatus::Ok(value) => CallOutcome::Return(value),
        CompletionStatus::Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
    }
}
