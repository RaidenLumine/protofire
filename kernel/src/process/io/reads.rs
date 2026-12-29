//! kernel/src/process/io/reads.rs
//!
//! Reads and the descriptors that feed them: pipes, eventfd, timerfd and
//! signalfd.
//!
//! One slice of `serve_io`: `None` means this family does not serve the
//! number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_reads(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // A read from a local-domain connection: the reader half of the
    // descriptor's two.
    //
    // The slots are a **stream's**, `a1` the offset, `a2` the buffer and `a3`
    // its length, because that is how `sys_read` packs one: the wrapper sends
    // the read-from-here sentinel in `a1` and the address after it.  The pipe
    // branch below reads `a1` and `a2`, which is right only for the boot's own
    // calls, whose arguments are built by hand, and this branch started as a
    // copy of it: every ring-3 read of a local end was therefore refused for a
    // range whose "buffer" was the sentinel `0xffff_ffff_ffff_ffff`.  Both
    // halves of the exchange failed that way, and the exit statuses 243 and
    // 245 are what found it.
    // One lookup routes and serves. The old guard looked the descriptor up
    // again to get the halves it had just thrown away.
    if number == SyscallNumber::Read as usize {
        match crate::syscall::table::local_halves_with_rights(
            call.arguments[0],
            caller,
            rights::HANDLE_RIGHT_READ,
        ) {
            Err(abi::Error::PermissionDenied) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::PermissionDenied,
                )));
            }
            Ok(halves) => {
                let buffer = call.arguments[2];
                let length = call.arguments[3];
                if length == 0 {
                    return Some(CallOutcome::Return(0));
                }
                if !crate::process::prepare_user_write(buffer, length) {
                    return Some(CallOutcome::Return(abi::syscall::encode_error(
                        abi::Error::InvalidArgument,
                    )));
                }
                let pipe = halves.reader.pipe().clone();
                let mut bytes = match bounce_buffer(length, BOUNCE_MAX) {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        return Some(CallOutcome::Return(abi::syscall::encode_error(error)));
                    }
                };
                let progress = match halves.reader.try_read(&pipe, &mut bytes) {
                    Ok(progress) => progress,
                    Err(error) => {
                        return Some(CallOutcome::Return(abi::syscall::encode_error(error)));
                    }
                };
                return Some(match progress {
                    crate::pipe::Progress::Done(count) => {
                        copy_to_user(buffer, &bytes[..count]);
                        CallOutcome::Return(count)
                    }
                    crate::pipe::Progress::Block => {
                        match crate::scheduler::block_unless(frame, || {
                            match halves.reader.try_read(&pipe, &mut bytes) {
                                Ok(crate::pipe::Progress::Done(count)) => Some(Ok(count)),
                                Ok(crate::pipe::Progress::Block) => None,
                                Err(error) => Some(Err(error)),
                            }
                        }) {
                            Some(Ok(count)) => {
                                copy_to_user(buffer, &bytes[..count]);
                                CallOutcome::Return(count)
                            }
                            Some(Err(error)) => {
                                CallOutcome::Return(abi::syscall::encode_error(error))
                            }
                            None => {
                                crate::process::diag::write_str(
                                    "protofire: a program blocks on a local socket\n",
                                );
                                if !crate::scheduler::has_selectable() {
                                    crate::scheduler::idle_until_woken();
                                }
                                crate::scheduler::switch_without_saving(frame)
                            }
                        }
                    }
                });
            }
            Err(_) => {}
        }
    }
    if number == SyscallNumber::Read as usize
        && let Some(end) = match crate::syscall::table::pipe_end_with_rights(
            call.arguments[0],
            caller,
            rights::HANDLE_RIGHT_READ,
        ) {
            Ok(end) => Some(end),
            Err(abi::Error::PermissionDenied) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::PermissionDenied,
                )));
            }
            Err(_) => None,
        }
    {
        // `Read(descriptor, buffer, length)`, where the descriptor names a
        // pipe.
        //
        // The buffer is the third word and its length the fourth, the
        // layout every other `Read` branch takes, because the second word
        // is the offset slot and a ring-3 caller passes
        // `READ_OFFSET_CURRENT` there, which is `usize::MAX` and a pointer
        // no window contains.  Measured: this branch read the buffer from
        // the offset slot, the boot's own reader never noticed because its
        // frames are hand-built, and the first ring-3 `Read` on a pipe was
        // refused with `refused a pointer outside the user window at
        // 0xffffffffffffffff`.
        //
        // `try_read` answers `Block` only when the pipe could still fill,
        // no bytes now, and a writer alive.  That is the one case where
        // waiting is right: a drained pipe whose writers are gone answers
        // `Done(0)` and a program's loop ends, which is what end-of-file
        // is.
        let buffer = call.arguments[2];
        let length = call.arguments[3];
        if length == 0 {
            return Some(CallOutcome::Return(0));
        }
        if !crate::process::prepare_user_write(buffer, length) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let pipe = end.pipe().clone();
        let mut bytes = match bounce_buffer(length, BOUNCE_MAX) {
            Ok(bytes) => bytes,
            Err(error) => return Some(CallOutcome::Return(abi::syscall::encode_error(error))),
        };

        // The pipe is behind an `Arc` the descriptor table holds, and its
        // buffer is a cell, so this reads it through the shared reference
        // rather than needing to own it.
        let progress = match end.try_read(&pipe, &mut bytes) {
            Ok(progress) => progress,
            Err(error) => return Some(CallOutcome::Return(abi::syscall::encode_error(error))),
        };
        return Some(match progress {
            crate::pipe::Progress::Done(count) => {
                copy_to_user(buffer, &bytes[..count]);
                report_boot_pipe_read(&pipe, &bytes[..count]);
                CallOutcome::Return(count)
            }
            crate::pipe::Progress::Block => {
                // Park, but let the park ask the question once more under
                // the scheduler's own lock.  Between the `Block` above and
                // the park, a writer on another CPU can put bytes in or
                // close its write end, and the wake that fact sends can
                // fire into the gap: a task parked after the wake it was
                // waiting for is a task parked for ever.  The re-check and
                // the park are one critical section, so the wake has only
                // two orders to find, the fact first, and this call answers
                // it here, or the task first, and the wake ends the wait.
                match crate::scheduler::block_unless(frame, || {
                    match end.try_read(&pipe, &mut bytes) {
                        Ok(crate::pipe::Progress::Done(count)) => Some(Ok(count)),
                        Ok(crate::pipe::Progress::Block) => None,
                        Err(error) => Some(Err(error)),
                    }
                }) {
                    // The wait answered itself: bytes arrived, or the write
                    // end closed, in the deciding moment.  The answer is
                    // the read's.
                    Some(Ok(count)) => {
                        copy_to_user(buffer, &bytes[..count]);
                        report_boot_pipe_read(&pipe, &bytes[..count]);
                        CallOutcome::Return(count)
                    }
                    Some(Err(error)) => CallOutcome::Return(abi::syscall::encode_error(error)),
                    None => {
                        // Parked.  Resume something else; the frame was
                        // saved, so a wake returns here and the call is
                        // retried by the program, which is what makes this
                        // a short read rather than a lost one.
                        crate::process::diag::write_str("protofire: a program blocks on a pipe\n");
                        if pipe.note_reader_parked() {
                            crate::scheduler::wake_object(pipe.writer_key(), 1);
                        }
                        if !crate::scheduler::has_selectable() {
                            // Nothing else can run: wait for the wake the
                            // same way a sleep waits for its deadline.
                            crate::scheduler::idle_until_woken();
                        }
                        // Install whatever can run next and answer with it.
                        // This task's frame was saved by the park, so the
                        // wake resumes the read.  The answer is the
                        // switch's, not `Exit` on a frame still describing
                        // this task: that shape resumed the reader at the
                        // instruction after its `svc` with the previous
                        // call's answer in its register, which is a read
                        // that never happened.
                        crate::scheduler::switch_without_saving(frame)
                    }
                }
            }
        });
    }

    if number == SyscallNumber::Pipe as usize {
        // `Pipe()`: make one and answer the read end's descriptor.  The write
        // end is the next number, because a call answers one word and two
        // descriptors do not fit in one.
        //
        // A file can be read at an offset and answered from memory; the answer
        // is there before the call.  A pipe's answer may not exist yet, and
        // that is the whole difference this call exists to make real.
        let pipe = alloc::sync::Arc::new(crate::pipe::Pipe::new(ipc::DEFAULT_PIPE_CAPACITY));
        // Two handles on one buffer, and the pipe's own counts follow: it is
        // created with one reader and one writer, which is exactly the pair
        // this makes.
        // The caller owns both ends: a program that makes a pipe and exits
        // without closing it leaves nothing behind, and the reader of the end
        // it wrote to sees end-of-file.
        let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
        let Some(read) = crate::pipe::attach(crate::pipe::End::reader(pipe.clone()), owner) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::OutOfMemory,
            )));
        };
        let Some(write) = crate::pipe::attach(crate::pipe::End::writer(pipe), owner) else {
            // The read end is already in the table, and a call that answered an
            // error has no descriptor to give back: leaving it there is a slot
            // a program can never name or close, and a program that retried
            // would leak one per attempt.  `Close` is the same release the
            // caller would have made.
            let mut context = crate::process::caller_context(
                SyscallNumber::Close as usize,
                [read, 0, 0, 0, 0, 0],
            );
            let _ = through_registry(&mut context, None, None, None);
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::OutOfMemory,
            )));
        };
        crate::process::diag::write_str("protofire: pipe made, read ");
        crate::process::diag::write_u32(read as u32);
        crate::process::diag::write_str(", write ");
        crate::process::diag::write_u32(write as u32);
        crate::process::diag::write_str("\n");
        // The read end goes in `rax` and the write end above it: the ABI
        // answers one word, and a program reads both from one number rather
        // than making a second call that could not know which pipe it meant.
        return Some(CallOutcome::Return(read | (write << 16)));
    }

    if number == SyscallNumber::WriteDebug as usize {
        // nothing
    }
    if number == SyscallNumber::EventFd as usize {
        // `EventFd(initial)`: a counter and a descriptor that names it.
        //
        // The argument is the counter's starting value.  Zero is the ordinary
        // case and the only one the boot uses; a non-zero start is admitted
        // because a program that makes an event to mean "already happened" is
        // one this call has no reason to refuse.
        let initial = call.arguments[0] as u64;
        let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
        let event = alloc::sync::Arc::new(crate::eventfd::EventFd::new());
        if initial != 0 && event.add(initial).is_none() {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let Some(descriptor) = crate::syscall::table::attach_event(event.clone(), owner) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::OutOfMemory,
            )));
        };
        crate::process::diag::write_str("protofire: event made, descriptor ");
        crate::process::diag::write_u32(descriptor as u32);
        crate::process::diag::write_str(", key ");
        arch::serial::write_hex(event.key().value());
        crate::process::diag::write_str("\n");
        return Some(CallOutcome::Return(descriptor));
    }

    if number == SyscallNumber::Read as usize
        && crate::syscall::table::event_at(call.arguments[0], caller).is_some()
    {
        // `Read(descriptor, offset, buffer, length)`: the whole counter, moved
        // into the buffer as eight little-endian bytes.
        //
        // The read **parks** when the counter is empty, and this is the branch
        // the whole `WaitKey` layer exists for: the waiter is released by a
        // write that names the event's key, not by a broadcast it would have to
        // re-check.  A pipe can re-check because its condition is in the
        // kernel; a program's event is not, so the wake has to name it.
        let descriptor = call.arguments[0];
        let buffer = call.arguments[2];
        let length = call.arguments[3];
        if length < 8 {
            // An event is one `u64`, and a buffer too small to hold it would be
            // a read that took the counter and lost part of it.
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        if !buffer.is_multiple_of(8) || !crate::process::prepare_user_write(buffer, 8) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let event = match crate::syscall::table::event_at_with_rights(
            descriptor,
            caller,
            rights::HANDLE_RIGHT_READ,
        ) {
            Ok(event) => event,
            Err(abi::Error::PermissionDenied) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::PermissionDenied,
                )));
            }
            Err(_) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::InvalidArgument,
                )));
            }
        };
        let key = event.key();
        // The question runs inside the scheduler's lock, so a write cannot
        // land between the answer and the park.  The wait is the **rewinding**
        // kind: when the wake fires, the task re-enters this call, and the
        // `take` below is the one that succeeds.  That is the pipe's shape
        // with a named wake, and it is why the counter can be re-read where a
        // futex word's cannot: the counter is kernel memory.
        let Some(value) = crate::scheduler::block_on_object(key, None, frame, || event.take())
        else {
            // Parked, and the pipe's shape from here: **switch without
            // saving**.  `advance` would save the frame it is given into the
            // task that just parked, over the rewound copy `block_on_object`
            // made, and the wake would then resume the program after the call
            // instead of at it, which is a read that never completes.  The
            // frame is already saved; that is what makes the retry the wake
            // produces land back in this branch.
            crate::process::diag::write_str("protofire: event parked one reader on its key\n");
            if !crate::scheduler::has_selectable() {
                crate::scheduler::idle_until_woken();
            }
            return Some(crate::scheduler::switch_without_saving(frame));
        };
        // SAFETY: eight bytes were admitted writable above.
        unsafe {
            core::ptr::write_volatile(buffer as *mut u64, value.to_le());
        }
        crate::process::diag::write_str("protofire: event read took ");
        crate::process::diag::write_u32(value as u32);
        crate::process::diag::write_str(", key ");
        arch::serial::write_hex(key.value());
        crate::process::diag::write_str("\n");
        return Some(CallOutcome::Return(8));
    }

    if number == SyscallNumber::TimerFd as usize {
        // `TimerFd(microseconds, flags)`: a timer and a descriptor that names
        // it, armed once when a duration came with the call and left disarmed
        // when the duration was zero, for the caller that means to arm it
        // through `TimerSetTime`.  The flags must be zero: a non-blocking
        // timer and a close-on-exec one are meanings this ABI has not taken
        // up, and a flag word that meant nothing would be a caller whose
        // request was ignored rather than served.
        let microseconds = call.arguments[0] as u64;
        let flags = call.arguments[1];
        if flags != 0 {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
        let timer = alloc::sync::Arc::new(crate::timer::Timer::new());
        if microseconds != 0 {
            match crate::scheduler::deadline_in_microseconds(microseconds) {
                Some(until) => timer.arm(until),
                // A build with no clock cannot honour a duration, the answer
                // `Sleep` gives on the same build.
                None => {
                    return Some(CallOutcome::Return(abi::syscall::encode_error(
                        abi::Error::NotImplemented,
                    )));
                }
            }
        }
        let Some(descriptor) = crate::syscall::table::attach_timer(timer.clone(), owner) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::OutOfMemory,
            )));
        };
        crate::process::diag::write_str("protofire: timer made, descriptor ");
        crate::process::diag::write_u32(descriptor as u32);
        crate::process::diag::write_str(", key ");
        arch::serial::write_hex(timer.key().value());
        crate::process::diag::write_str("\n");
        return Some(CallOutcome::Return(descriptor));
    }

    if number == SyscallNumber::SignalFd as usize {
        // `SignalFd(mask, flags)`: a descriptor that reads this process's
        // signals, the mask one bit per signal and the reader's own
        // selection.  A bit outside the signals the ABI defines names a
        // signal no send can carry, and a mask of zero names none, so a read
        // through it could never answer: both are refused rather than
        // accepted, the rule a futex operation nobody defines follows.  The
        // flags must be zero, a meaning this ABI has not taken up.
        let mask = call.arguments[0];
        let flags = call.arguments[1];
        if flags != 0
            || mask == 0
            || mask & !super::super::SIGNAL_KNOWN_MASK != 0
            || syscall::validate_known_flags(flags, abi::process::PROCESS_SIGNAL_KNOWN_FLAGS)
                .is_err()
        {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
        let Some(descriptor) = crate::syscall::table::attach_signalfd(mask as u32, owner) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::OutOfMemory,
            )));
        };
        crate::process::diag::write_str("protofire: signalfd made, descriptor ");
        crate::process::diag::write_u32(descriptor as u32);
        crate::process::diag::write_str(", mask ");
        arch::serial::write_hex(mask as u64);
        crate::process::diag::write_str("\n");
        return Some(CallOutcome::Return(descriptor));
    }

    if number == SyscallNumber::Read as usize
        && crate::syscall::table::timer_at(call.arguments[0], caller).is_some()
    {
        // `Read(descriptor, offset, buffer, length)`: the expiry count, one,
        // moved into the buffer as eight little-endian bytes.
        //
        // The read **parks** until the deadline, and this is the wait whose
        // wake is the clock: the deadline rides the park, and `wake_expired`,
        // the pass that ends every `Sleep`, ends this one in the same walk.
        // The park is still the rewinding kind, so a re-arm that lands between
        // the park and the deadline wakes the key and the retried read parks
        // on the new deadline instead of sleeping to the old one.
        let descriptor = call.arguments[0];
        let buffer = call.arguments[2];
        let length = call.arguments[3];
        if length < 8 {
            // A timer answers one `u64`, and a buffer too small to hold it
            // would be a read that took the expiry and lost part of it.
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        if !buffer.is_multiple_of(8) || !crate::process::prepare_user_write(buffer, 8) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let timer = match crate::syscall::table::timer_at_with_rights(
            descriptor,
            caller,
            rights::HANDLE_RIGHT_READ,
        ) {
            Ok(timer) => timer,
            Err(abi::Error::PermissionDenied) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::PermissionDenied,
                )));
            }
            Err(_) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::InvalidArgument,
                )));
            }
        };
        let key = timer.key();
        let (deadline, count) = loop {
            let deadline = timer.deadline();
            // A disarmed timer parks with no deadline and waits for the arming;
            // an armed one parks with its deadline and waits for the clock.
            let wait_until = if deadline == 0 { None } else { Some(deadline) };
            enum TimerCheck {
                Expired(u64),
                Rearmed,
            }
            // The question runs inside the scheduler's lock, so a re-arm cannot
            // land between the deadline snapshot and the park.
            match crate::scheduler::block_on_object(key, wait_until, frame, || {
                if let Some(count) =
                    crate::scheduler::clock_now().and_then(|now| timer.take_expired(now))
                {
                    return Some(TimerCheck::Expired(count));
                }
                (timer.deadline() != deadline).then_some(TimerCheck::Rearmed)
            }) {
                Some(TimerCheck::Expired(count)) => break (deadline, Some(count)),
                Some(TimerCheck::Rearmed) => continue,
                None => break (deadline, None),
            }
        };
        let Some(count) = count else {
            crate::process::diag::write_str("protofire: timer parked one reader until counter ");
            crate::process::diag::write_hex(deadline);
            crate::process::diag::write_str("\n");
            // The pipe's shape from here: **switch without saving**.  The
            // rewound copy `block_on_object` made is the only resume the wake
            // can retry, and `advance` would overwrite it with the frame as
            // it stands, which resumes after the call and loses the read.
            if !crate::scheduler::has_selectable() {
                crate::scheduler::idle_until_woken();
            }
            return Some(crate::scheduler::switch_without_saving(frame));
        };
        // SAFETY: eight bytes were admitted writable above.
        unsafe {
            core::ptr::write_volatile(buffer as *mut u64, count.to_le());
        }
        crate::process::diag::write_str("protofire: timer fired, its reader took one expiry\n");
        return Some(CallOutcome::Return(8));
    }

    if number == SyscallNumber::Read as usize
        && crate::syscall::table::signalfd_mask_at(call.arguments[0], caller).is_some()
    {
        // `Read(descriptor, offset, buffer, length)`: the ABI's
        // `ProcessSignalRecord`, signal, sender, payload, taken from this
        // process's ring under the descriptor's mask.
        //
        // The read **parks** when the ring holds nothing the mask names, and
        // this is `WaitSignal`'s shape, not the event's: the state is the
        // task's own ring, the wake that fills it is a send's broadcast, and
        // the park rewinds so the retried read is the one that takes the
        // record.  The mask is the descriptor's, not the task's, for the
        // reason `take_signal_in` gives: holding a signal back from delivery
        // is why the program reads it through a descriptor at all.
        let descriptor = call.arguments[0];
        let buffer = call.arguments[2];
        let length = call.arguments[3];
        let mask = match crate::syscall::table::signalfd_mask_with_rights(
            descriptor,
            caller,
            rights::HANDLE_RIGHT_READ,
        ) {
            Ok(mask) => mask,
            Err(abi::Error::PermissionDenied) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::PermissionDenied,
                )));
            }
            Err(_) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::InvalidArgument,
                )));
            }
        };
        if length < super::super::SIGNAL_RECORD_BYTES {
            // A record shorter than the record is a take that loses its tail,
            // the refusal `WaitSignal` makes for the same reason.
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        if !crate::process::prepare_user_write(buffer, length) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The write puts the record and nothing
        // past it.
        let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
        match crate::scheduler::wait_signal_in(frame, mask) {
            Some((signal, sender_pid, payload)) => {
                super::super::write_signal_record(destination, signal, sender_pid, payload);
                crate::process::diag::write_str("protofire: signalfd answered signal ");
                crate::process::diag::write_u32(signal as u32);
                crate::process::diag::write_str(" from process ");
                crate::process::diag::write_u32(sender_pid);
                crate::process::diag::write_str("\n");
                return Some(CallOutcome::Return(super::super::SIGNAL_RECORD_BYTES));
            }
            // Parked: the send's wake resumes the call for a retry, the
            // `WaitSignal` shape from here too, a switch **without** saving
            // because the frame `block` saved is the one the retry lands on.
            None => {
                if !crate::scheduler::has_selectable() {
                    crate::scheduler::idle_until_woken();
                }
                return Some(crate::scheduler::switch_without_saving(frame));
            }
        }
    }

    None
}
