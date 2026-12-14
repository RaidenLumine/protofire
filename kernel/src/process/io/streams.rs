//! kernel/src/process/io/streams.rs
//!
//! Stream writes and the descriptor-shaped calls beside them: debug output,
//! io_uring creation, block lists, sync, console reads, seek and length.
//!
//! One slice of `serve_io`: `None` means this family does not serve the
//! number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_streams(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // A write to a stream: the bytes go out as one segment, and the answer
    // is the count.  Reached only when the pipe branch above did not
    // return, so the descriptor names a stream the table holds, or it
    // names nothing, and the branch's own test refuses it before a byte is
    // read.
    if number == SyscallNumber::Write as usize
        && call.arguments[2] != 0
        && crate::syscall::tcp_stream_for(call.arguments[0], caller).is_some()
    {
        let descriptor = call.arguments[0];
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        if !crate::address_space::user_range(buffer, length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let Some(stream) = crate::syscall::tcp_stream_for(descriptor, caller) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The stream's send
        // reads the bytes; a copy-on-write page demoted by an earlier write
        // faults into the resolver like any other access.
        let source = unsafe { core::slice::from_raw_parts(buffer as *const u8, length) };
        return Some(match crate::net::tcp_write(stream, source) {
            Ok(count) => {
                crate::process::diag::write_str("protofire: process ");
                crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                crate::process::diag::write_str(" wrote ");
                crate::process::diag::write_u32(count as u32);
                crate::process::diag::write_str(" byte(s) to a stream\n");
                CallOutcome::Return(count)
            }
            Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
        });
    }
    if number == SyscallNumber::WriteDebug as usize {
        // `WriteDebug(buffer, length)`: a program's bytes into the kernel's own
        // log.  The buffer is a ring-3 address, so it is validated before it is
        // read, the same rule every buffer-taking call keeps.
        //
        // The call exists for a program that has opened nothing yet: `Write`
        // needs a descriptor, and a boot's first program uses this to say what
        // it is before it has anything to write through.
        let buffer = call.arguments[0];
        let length = call.arguments[1];
        if !crate::address_space::user_range(buffer, length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and mapped in the calling
        // task's own root, which `user_range` checked.  The bytes are read and
        // nothing is written.
        let source = unsafe { core::slice::from_raw_parts(buffer as *const u8, length) };
        // Through the arch console and not the registry.  The registry's
        // `Arguments` carries a `&mut [u8]`, which is right for a call that
        // writes into a caller's buffer and a lie for one that only reads it:
        // the handler would need a shared reference cast to an exclusive one,
        // which is exactly the aliasing `Arguments` exists to make impossible.
        // A read-only call goes straight to the sink instead.
        if let Ok(text) = core::str::from_utf8(source) {
            arch::serial::write_str(text);
        }
        let _ = &mut context;
        return Some(CallOutcome::Return(length));
    }
    if number == SyscallNumber::WriteConsole as usize {
        // `WriteConsole(buffer, length)`: a program's bytes to the terminal,
        // written as they are given.  `WriteDebug` above is the kernel log's
        // line and is held in the per-CPU buffer until its newline, which is
        // right for a boot line and wrong for a prompt: a `$ ` and the echo
        // of a keystroke have no newline until Enter, and a person typing at
        // that console saw nothing until the line ended.  RFC 0038.
        let buffer = call.arguments[0];
        let length = call.arguments[1];
        if !crate::address_space::user_range(buffer, length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        // SAFETY: the range was admitted readable above for `length` bytes.
        let source = unsafe { core::slice::from_raw_parts(buffer as *const u8, length) };
        if let Ok(text) = core::str::from_utf8(source) {
            arch::serial::write_console(text.as_bytes());
        }
        return Some(CallOutcome::Return(length));
    }
    if number == SyscallNumber::IoUringSetup as usize
        || number == SyscallNumber::IoUringEnter as usize
    {
        // io_uring is a **shared-memory submission and completion ring**: a
        // caller writes entries into a mapping the kernel polls, and the kernel
        // writes completions back into another.  This kernel has neither the
        // ring nor the per-opcode execution path behind it, and what it does
        // have are the blocking calls that already do each operation.  A
        // `Setup` that answered a descriptor for a ring nothing maintains, and
        // an `Enter` that accepted submissions it never ran, would be a caller
        // believing it had a second I/O path when it had a number.  Both are
        // refused by name, which is the answer a caller can act on.
        return Some(CallOutcome::Return(abi::syscall::encode_error(
            abi::Error::NotImplemented,
        )));
    }
    if number == SyscallNumber::ListBlockDevices as usize {
        // `ListBlockDevices(index, record, length)`: one disk this boot found,
        // described into the caller's buffer.  The buffer is a ring-3 address,
        // so the range is checked before the registry sees it.
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        if length == 0 || !crate::address_space::user_range(buffer, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and mapped in the calling
        // task's own root, which `user_range` checked.  The handler writes the
        // record and nothing past it.
        let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
        let outcome = through_registry(&mut context, None, None, Some(destination));
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" listed block device ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Sync as usize {
        // `Sync()`: every mounted filesystem flushed to its device.  No
        // pointer, so the registry is reached directly, and the reserved slots
        // are the handler's to refuse.
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" flushed every mounted filesystem\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::ReadConsole as usize {
        // `ReadConsole(buffer, length)`: the bytes a reader typed.
        //
        // What a program gets is the bytes the driver put there, unchanged:
        // a PS/2 scancode from the USB keyboard and an evdev code from the
        // virtio one are different numbers for the same key, and a
        // translation here would be this kernel choosing a keyboard layout on
        // behalf of every program.  A program that wants characters carries
        // its own table, which is where a layout decision belongs.
        //
        // The park and the deadline are `read_console_queue`'s; the queue is
        // the difference from `ReadSerial`, whose bytes are the terminal's.
        let buffer = call.arguments[0];
        let length = call.arguments[1];
        let timeout_us = call.arguments[2];
        if length == 0 {
            return Some(CallOutcome::Return(0));
        }
        if !crate::address_space::user_range(buffer, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        return Some(read_console_queue(
            frame,
            buffer,
            length,
            timeout_us,
            crate::xhci::KeyboardQueue::present(),
            crate::xhci::KeyboardQueue::key(),
            crate::xhci::KeyboardQueue::take,
            "protofire: console parked a reader on its key\n",
            "protofire: console read answered nothing on its deadline\n",
        ));
    }
    if number == SyscallNumber::ReadSerial as usize {
        // `ReadSerial(buffer, length, timeout)`: the characters a terminal
        // sent, which is the serial line's queue and not a keyboard's.
        //
        // The first call is what switches the UART poll on: the shipped boot
        // never asks for a terminal, and its console reads must keep the
        // answer they had.  The poll runs before the drain so a byte already
        // in the device's FIFO is in the queue before this call parks on an
        // empty one.
        let buffer = call.arguments[0];
        let length = call.arguments[1];
        let timeout_us = call.arguments[2];
        if length == 0 {
            return Some(CallOutcome::Return(0));
        }
        if !crate::address_space::user_range(buffer, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        crate::serial_input::enable();
        crate::serial_input::poll();
        return Some(read_console_queue(
            frame,
            buffer,
            length,
            timeout_us,
            true,
            crate::serial_input::key(),
            crate::serial_input::take,
            // No lines: this call is a terminal's, and the two diagnostics
            // `ReadConsole` prints exist to prove a boot's scripted key.  A
            // terminal's silence is not evidence a gate reads.
            "",
            "",
        ));
    }
    if number == SyscallNumber::Write as usize
        && crate::syscall::table::event_at(call.arguments[0], caller).is_some()
    {
        // `Write(descriptor, buffer, length)`: eight little-endian bytes added
        // to the counter.
        //
        // The wake is the whole point: a reader parked on this event's key is
        // released by name.  It fires **after** the addition, so a reader that
        // takes the lock in between sees the value rather than a wake for
        // something it cannot see.
        let descriptor = call.arguments[0];
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        if length != 8 {
            // A write of anything but one `u64` is a caller whose shape does
            // not fit the object, and accepting a shorter one would have to
            // decide what the missing bytes mean.
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        if !crate::address_space::user_range(buffer, 8, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let Some(event) = crate::syscall::table::event_at(descriptor, caller) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        // SAFETY: eight readable bytes were admitted above.
        let amount = u64::from_le(unsafe { core::ptr::read_volatile(buffer as *const u64) });
        if event.add(amount).is_none() {
            // The counter would pass its maximum, and a wrapped counter is a
            // value the reader was waiting for arriving again from a direction
            // nobody expected.
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let key = event.key();
        let woken = crate::epoll::notify(key);
        if woken > 0 {
            // SAFETY: the boot's own IPI path, installed before any program
            // ran.
            unsafe { arch::send_ipi_to_others() };
        }
        crate::process::diag::write_str("protofire: event write added ");
        crate::process::diag::write_u32(amount as u32);
        crate::process::diag::write_str(", key ");
        arch::serial::write_hex(key.value());
        crate::process::diag::write_str(", woke ");
        crate::process::diag::write_u32(woken as u32);
        crate::process::diag::write_str(" keyed task(s)\n");
        return Some(CallOutcome::Return(8));
    }

    if number == SyscallNumber::Write as usize && call.arguments[2] != 0 {
        // `Write(descriptor, buffer, length)` to a file, through the registry.
        //
        // Reached only when the pipe branch above did not return, so the
        // descriptor names no pipe of this caller's: it names a file the table
        // holds, or it names nothing, and the registry answers the same
        // refusal for both, the answer that does not tell a caller which
        // numbers exist.  The length is what distinguishes a write from the
        // announcement below, the same distinction the pipe branch reads, and
        // the validation is the read's, for the same reason: an address from
        // ring 3 is a number until something checks it.
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        if !crate::address_space::user_range(buffer, length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The handler reads the
        // bytes; a copy-on-write page demoted by an earlier write faults into
        // the resolver like any other access.
        let source = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
        let outcome = through_registry(&mut context, None, None, Some(source));
        if let CallOutcome::Return(count) = outcome
            && !abi::syscall::is_error_status(count)
        {
            // The evidence, printed by the kernel because a program has no
            // other way into this log: a count is only a proof of writing if
            // someone can read it next to the file that holds the bytes.
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" wrote ");
            crate::process::diag::write_u32(count as u32);
            crate::process::diag::write_str(" byte(s) to a file\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::SetLength as usize {
        // `SetLength(descriptor, length)`: the one call of the descriptor
        // family that takes no pointer, so nothing here has to turn a word
        // into a borrow and the registry is reached directly.  The reserved
        // slots are the handler's to refuse, which is where every other
        // word-shaped call leaves them.
        //
        // The line is the evidence the call ran rather than the fallthrough
        // answering `NotImplemented`, and it names the length because a
        // truncate that answered zero without doing one would otherwise print
        // the same thing the successful one does.
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" set descriptor ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str(" to ");
            crate::process::diag::write_u32(call.arguments[1] as u32);
            crate::process::diag::write_str(" byte(s)\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Seek as usize {
        // `Seek(descriptor, offset, whence)`: the second call of this family
        // that takes no pointer.  The offset is a **signed** word, which is
        // the ABI's shape and not this branch's choice, so it is passed
        // through as the caller sent it and the handler reads the sign.
        //
        // The line names both the initial position the caller asked for and
        // the one the call answered, because a seek's answer **is** the new
        // position: a line that printed only zero would be indistinguishable
        // from a call that did nothing, and the two differ by the whole of
        // what the call is for.
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" seeked descriptor ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str(" to ");
            crate::process::diag::write_u32(answer as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Fsync as usize || number == SyscallNumber::Fdatasync as usize {
        // The two flushes, one branch because they differ only in how much of
        // the file they wait for and the handler reads which from the number.
        // Neither takes a pointer.
        //
        // The line is the evidence a refusal cannot give: the answer is zero
        // either way, so a program that flushed nothing and one that flushed
        // everything print the same status.  Naming which of the two ran is
        // what the log can say, and "the file is on the device" is not a fact
        // this boot can observe from ring 3 at all.
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(if number == SyscallNumber::Fsync as usize {
                " flushed descriptor "
            } else {
                " flushed the data of descriptor "
            });
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Fallocate as usize
        || number == SyscallNumber::GetFileFlags as usize
        || number == SyscallNumber::SetFileFlags as usize
    {
        // The punch and the two data-reduction flags.  One branch because none
        // of the three takes a pointer: a descriptor and words, which the
        // handler reads and validates.
        //
        // The line prints the call's own answer rather than a fixed word,
        // because the three answers mean different things: the punch answers
        // zero, the get answers the flags word, and the set answers zero.  A
        // line that printed "zero" for all three would hide the get's, which
        // is the only one of them with anything to report.
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        match outcome {
            CallOutcome::Return(answer) if !abi::syscall::is_error_status(answer) => {
                crate::process::diag::write_str("protofire: process ");
                crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                crate::process::diag::write_str(" asked ");
                crate::process::diag::write_str(if number == SyscallNumber::Fallocate as usize {
                    "for a hole in descriptor "
                } else if number == SyscallNumber::GetFileFlags as usize {
                    "for the flags of descriptor "
                } else {
                    "to change the flags of descriptor "
                });
                crate::process::diag::write_u32(call.arguments[0] as u32);
                crate::process::diag::write_str(", answered ");
                crate::process::diag::write_u32(answer as u32);
                crate::process::diag::write_str("\n");
            }
            _ => {
                // A refusal is reported too, and with the same words: a punch
                // the volume does not implement and a punch that happened are
                // the two outcomes a reader of this log has to tell apart, and
                // the answer's encoding is what does it.
                crate::process::diag::write_str("protofire: process ");
                crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                crate::process::diag::write_str(" was refused a call on descriptor ");
                crate::process::diag::write_u32(call.arguments[0] as u32);
                crate::process::diag::write_str("\n");
            }
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Write as usize {
        // The no-length case: a `Write` whose third argument is zero names no
        // bytes, so it is not a write, and it is the announcement.
        //
        // The program's number is the one value it passes, and it is what makes
        // two programs distinguishable in one log.
        crate::process::diag::write_str("program ");
        crate::process::diag::write_u32(call.arguments[1] as u32);
        crate::process::diag::write_str(" says hello\n");

        // A `Write` does **not** switch.  The first version did, and the bug
        // was invisible in the log and fatal underneath: `advance` replaced the
        // frame with the other task's context, and then this function wrote its
        // own answer into `x0` of *that* context and returned `Return`, so the
        // program resumed was the other one, with its `x0` overwritten by a
        // value meant for this one.  Both printed, and the exit never happened.
        //
        // Switching on exit only is also the honest scheduling policy: a
        // program that made a call and got its answer has no reason to lose the
        // CPU, and nothing here preempts.
        return Some(CallOutcome::Return(PROGRAM_OUTPUT));
    }

    None
}

/// The blocking read a character queue answers.
///
/// `ReadConsole` and `ReadSerial` are the same call over two queues, so the
/// part that took a measurement to get right is written once.  The caller
/// validates the buffer, chooses the queue and names the two lines a log
/// reader uses to tell a parked reader from a deadline.
///
/// The timeout is in microseconds, and zero waits for ever.  A wait is the
/// **rewinding** kind: parking stores the frame with its resume point moved
/// back to this call, and the wake re-executes it.  A relative timeout
/// recomputed on that second pass is a new wait, so the first entry converts
/// once and stores the reading; the re-entry takes it and asks whether it has
/// passed.  That slot is `Task`'s, the same one the epoll wait and the futex
/// use, and `docs/status.md` records the measurement that made it necessary.
// Nine inputs, and each is a fact two queues do not share: the window, the
// queue's presence rule, its key, its byte, and the two lines a log reader
// uses to tell a park from a deadline.  Bundling them would let a caller name
// the wrong queue's line by leaving one out.
#[allow(clippy::too_many_arguments)]
fn read_console_queue(
    frame: &mut arch::Context,
    buffer: usize,
    length: usize,
    timeout_us: usize,
    present: bool,
    key: crate::scheduler::task::WaitKey,
    take: fn() -> Option<u8>,
    parked_line: &str,
    deadline_line: &str,
) -> arch::CallOutcome {
    use arch::CallOutcome;
    // A machine with no keyboard has no key coming, so the answer is zero and
    // it is immediate.  This is the difference between "nothing typed" and
    // "nothing can be typed", and only the machine can draw it: parking here
    // would wait for an event no device on this machine can raise, and the
    // caller's deadline would be a guess about a schedule it cannot see.
    //
    // The queue is drained first, because a byte already in it came from a
    // keyboard that has since gone away, and dropping it would lose a key the
    // program was told about.
    if !present {
        let mut read = 0usize;
        // SAFETY: the range was admitted writable by the caller for `length`
        // bytes, and `read` never passes it.
        unsafe {
            let destination = core::slice::from_raw_parts_mut(buffer as *mut u8, length);
            while read < length {
                match take() {
                    Some(byte) => {
                        destination[read] = byte;
                        read += 1;
                    }
                    None => break,
                }
            }
        }
        return CallOutcome::Return(read);
    }
    let stored = crate::scheduler::take_wait_deadline();
    let deadline = match stored {
        Some(until) => {
            // The second pass: the wait that produced this re-entry is over,
            // and what matters is whether it ended because the deadline
            // passed or because a byte arrived.  The queue is asked first,
            // which is the whole recheck, and it answered nothing above.
            let now = crate::scheduler::clock_now().unwrap_or(until);
            if now >= until {
                crate::scheduler::clear_wait_deadline();
                // A terminal's reader is not the boot's evidence, and a line
                // per expired read would land between a person's keystrokes.
                // The caller that wants the line passes one; the serial one
                // passes none.
                if !deadline_line.is_empty() {
                    crate::process::diag::write_str(deadline_line);
                }
                return CallOutcome::Return(0);
            }
            Some(until)
        }
        None if timeout_us == 0 => None,
        None => match crate::scheduler::deadline_in_microseconds(timeout_us as u64) {
            Some(until) => {
                crate::scheduler::store_wait_deadline(until);
                Some(until)
            }
            // A build with no clock cannot honour a timeout, the answer
            // `Sleep` gives on the same build.
            None => {
                return CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotImplemented));
            }
        },
    };
    // The question runs inside the scheduler's lock, so a byte cannot arrive
    // between the answer and the park.  The wait is the rewinding kind: when
    // the wake fires the task re-enters this call, and the second time the
    // queue has the byte, or the deadline has passed and the answer is zero.
    // Taking the first byte here and the rest after is deliberate: one byte
    // is a keystroke, and a caller asking for more than the queue holds gets
    // what is there rather than a wait for the rest of a buffer nobody
    // promised to fill.
    let Some(first) = crate::scheduler::block_on_object(key, deadline, frame, take) else {
        // Parked, and the pipe's shape from here: **switch without saving**.
        // `advance` would save the frame it is given over the rewound copy
        // `block_on_object` made, and the wake would resume the program after
        // the call instead of at it, which is a read that never completes.
        //
        // The line is the boot's evidence for the keyboard path and is
        // **absent** for the serial one: a terminal parks once per keystroke,
        // and a diagnostic between the prompt and the echo it belongs to
        // makes the session unreadable.  Measured on a person's boot: every
        // typed byte printed `serial parked a reader on its byte` and the
        // line they typed arrived at the shell in pieces.
        if !parked_line.is_empty() {
            crate::process::diag::write_str(parked_line);
        }
        if !crate::scheduler::has_selectable() {
            crate::scheduler::idle_until_woken();
        }
        return crate::scheduler::switch_without_saving(frame);
    };
    // The wait is answered, so the slot it used is cleared: a later wait in
    // this same task must not take a deadline that belonged to this one.
    crate::scheduler::clear_wait_deadline();
    // SAFETY: the range was admitted writable by the caller for `length` bytes,
    // and `read` never passes it.
    unsafe {
        let destination = core::slice::from_raw_parts_mut(buffer as *mut u8, length);
        destination[0] = first;
        let mut read = 1usize;
        while read < length {
            match take() {
                Some(byte) => {
                    destination[read] = byte;
                    read += 1;
                }
                None => break,
            }
        }
        CallOutcome::Return(read)
    }
}
