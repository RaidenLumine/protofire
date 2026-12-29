//! kernel/src/process/io/writes.rs
//!
//! Writes: local connections, pipes, streams, the console and file data.
//!
//! One slice of `serve_io`: `None` means this family does not serve the
//! number and the dispatcher tries the next one.

pub(super) fn serve_writes(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // A write to a local-domain connection: the writer half of the
    // descriptor's two.  The wake is the pipe's, and the count is what the
    // pipe carried: a full pipe answers a short write, which is the contract a
    // program's loop already handles.
    // One lookup routes and serves. The old guard looked the descriptor up
    // again to get the halves it had just thrown away.
    if number == SyscallNumber::Write as usize
        && call.arguments[2] != 0
        && let Some(halves) = match crate::syscall::table::local_halves_with_rights(
            call.arguments[0],
            caller,
            rights::HANDLE_RIGHT_WRITE,
        ) {
            Ok(halves) => Some(halves),
            Err(abi::Error::PermissionDenied) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::PermissionDenied,
                )));
            }
            Err(_) => None,
        }
    {
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        if !crate::address_space::user_range(buffer, length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let pipe = halves.writer.pipe().clone();
        // SAFETY: the range was validated above and the page tables are the
        // ones this task runs through, so the buffer is readable from here.
        let source = unsafe { core::slice::from_raw_parts(buffer as *const u8, length) };
        let progress = match halves.writer.try_write(&pipe, source) {
            Ok(progress) => progress,
            Err(error) => return Some(CallOutcome::Return(abi::syscall::encode_error(error))),
        };
        return Some(match progress {
            crate::pipe::Progress::Done(count) => {
                if count > 0 {
                    let woken = crate::scheduler::wake_blocked();
                    // The same event through the second wake, so a task
                    // parked on the pipe's own key is released too.  Both
                    // are kept because both kinds of waiter exist: a
                    // broadcast is correct where the waiter re-checks, a
                    // key where it cannot, and a pipe's reader can be
                    // either. The one call: the keyed wake and the fan-out
                    // to the instances registered on this pipe together,
                    // the fold the wake fan-out requires, because either half alone
                    // would leave a reader or a waiter asleep through the
                    // write.
                    let keyed = crate::epoll::notify(pipe.key());
                    crate::process::diag::write_str("protofire: a local write woke ");
                    crate::process::diag::write_u32(woken as u32);
                    crate::process::diag::write_str(" blocked and ");
                    crate::process::diag::write_u32(keyed as u32);
                    crate::process::diag::write_str(" keyed task(s)\n");
                    if woken + keyed > 0 {
                        // SAFETY: the boot's own IPI path, installed before
                        // any program ran.
                        // SAFETY: the boot's own IPI path, installed before
                        // any program ran.
                        unsafe { arch::send_ipi_to_others() };
                    }
                }
                CallOutcome::Return(count)
            }
            // A full pipe with a reader: this boot does not park a writer,
            // for the reason the plain pipe's branch gives, and zero says
            // the bytes did not go.
            crate::pipe::Progress::Block => CallOutcome::Return(0),
        });
    }
    // A write to a pipe, recognised by the descriptor naming one.
    //
    // The test is the table, not the argument: a program's `Write` is also how
    // it announces which program it is, and that call passes a small number
    // where a pipe's descriptor would be.  A range check could not tell the two
    // apart, aarch64's `x0` holds the stack top for every program, and the
    // first version's did exactly that, so the announcement was served as a
    // pipe write and the program printed once.
    // A pipe write is a write *with a length*, which the announcing `Write`
    // never has.
    //
    // The descriptor test alone is not enough, and this is the defect that
    // showed it: a program's first instructions have no reason to set `edi`, so
    // it holds whatever the boot left, zero, and zero is a valid descriptor
    // once a pipe exists.  The announcement was then served as a pipe write and
    // the program printed nothing.  A length is what the announcing call
    // genuinely lacks and a real write genuinely has.
    if number == SyscallNumber::Write as usize
        && call.arguments[2] != 0
        && let Some(end) = match crate::syscall::table::pipe_end_with_rights(
            call.arguments[0],
            caller,
            rights::HANDLE_RIGHT_WRITE,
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
        // `Write(descriptor, buffer, length)`, where the descriptor names a
        // pipe's write end.
        //
        // The same validation the read uses, for the same reason: an
        // address from ring 3 is a number, and reading it because a program
        // said so is the one thing the kernel must not do.
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        if !crate::address_space::user_range(buffer, length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let pipe = end.pipe().clone();
        // The boot demonstration's ordering, and only its ordering.
        //
        // `needs_parked_reader` is false for every pipe in the system but
        // the one `kernel/src/programs.rs` marks, so this branch is dead on
        // a shell's `echo | cat` and on every other pipe a program makes.
        // That confinement is what the two attempts before this one got
        // wrong: a wait on every write ordered the boot's pair and also
        // changed when every other writer ran.
        //
        // ## Why `None` for the deadline, and what that costs
        //
        // The wait ends on the reader's park and on nothing else, so there
        // is no duration to give it.  What a deadline would buy is a writer
        // that recovers when the reader never parks -- and the reader can
        // fail to park two ways, both of which this boot cannot reach:
        //
        // * It exits before its `Read`.  A `Drop` on the read end decrements
        //   `readers` and does **not** wake `writer_key`, so this park would
        //   never end.  The boot's reader is a fixed image whose first call is
        //   the `Read`, and the writer is started after it.
        // * It never exists.  Same shape: the count goes nowhere.
        //
        // Both are real boundaries of this mechanism rather than of this
        // call, and neither is reachable from the boot that uses it.  A
        // change that marks a second pipe this way, or that makes a marked
        // pipe's reader something other than a fixed image, has to give
        // `close_reader` the wake this park needs -- the fix belongs there,
        // in the drop, because that is the moment the reader's promise
        // stops being true.  Writing a deadline here instead would hide the
        // same defect behind a timeout that reports a park as a write.
        if pipe.needs_parked_reader() {
            match crate::scheduler::block_on_object(pipe.writer_key(), None, frame, || {
                if !pipe.needs_parked_reader() {
                    Some(())
                } else {
                    None
                }
            }) {
                Some(()) => {}
                None => {
                    // Parked.  The frame was rewound to this call, so the
                    // wake re-enters it and the re-check above answers
                    // then; the switch is the `without_saving` kind for the
                    // reason the keyboard's is, a saving switch would
                    // resume the program after the call.
                    //
                    // `idle_until_woken` runs only when nothing else can:
                    // with the reader still runnable this switch finds it,
                    // and the reader's park is what wakes this task.
                    if !crate::scheduler::has_selectable() {
                        crate::scheduler::idle_until_woken();
                    }
                    return Some(crate::scheduler::switch_without_saving(frame));
                }
            }
        }
        // SAFETY: the range was validated above and the page tables are
        // this task's, so the buffer is readable from here.
        let source = unsafe { core::slice::from_raw_parts(buffer as *const u8, length) };

        let progress = match end.try_write(&pipe, source) {
            Ok(progress) => progress,
            Err(error) => return Some(CallOutcome::Return(abi::syscall::encode_error(error))),
        };
        return Some(match progress {
            crate::pipe::Progress::Done(count) => {
                // A writer that put bytes in is what a blocked reader was
                // waiting for, so this is where the wake belongs.  Waking
                // before answering means the reader is selectable by the
                // time the next scheduling decision looks.
                if count > 0 {
                    let woken = crate::scheduler::wake_blocked();
                    // The second wake, for a reader parked on the pipe's
                    // key rather than in a broadcast re-check.  Both are
                    // kept: a pipe's reader can be either kind, and
                    // releasing only one would leave the other parked with
                    // the bytes in the ring. The one call, for the reason
                    // the local write's gives: the keyed wake and the
                    // fan-out together, or the half forgotten is a reader
                    // or a waiter asleep.
                    let keyed = crate::epoll::notify(pipe.key());
                    // Reported **whether or not a task was blocked**.  The
                    // count is the fact, and zero is a fact: the reader was
                    // already awake, or had not yet reached its wait, and
                    // the bytes it asked for are in the pipe either way.
                    // Printing only the non-zero case made the line a
                    // function of an interleaving, and the gate requires
                    // it, 2 of 100 runs found the reader awake when the
                    // write landed and failed a boot that did everything
                    // right.
                    crate::process::diag::write_str("protofire: a write woke ");
                    crate::process::diag::write_u32(woken as u32);
                    crate::process::diag::write_str(" blocked and ");
                    crate::process::diag::write_u32(keyed as u32);
                    crate::process::diag::write_str(" keyed task(s)\n");
                    if woken + keyed > 0 {
                        // The task that woke may be held by another CPU,
                        // and that CPU is parked in a wait whose own clock
                        // may not move: without this, the woken task stays
                        // Runnable and unclaimed for ever, and both cores
                        // end up waiting.
                        // SAFETY: the boot's own IPI path, installed before
                        // any program ran.
                        unsafe { arch::send_ipi_to_others() };
                    }
                }
                CallOutcome::Return(count)
            }
            // A full pipe with a reader: the writer could block here, and
            // this boot does not make it.  Answering zero says the bytes
            // did not go, which is a fact the program can act on; blocking
            // instead would be a second place a task can park and a second
            // place to get wrong, and no program in this tree fills a pipe.
            crate::pipe::Progress::Block => CallOutcome::Return(0),
        });
    }

    None
}
