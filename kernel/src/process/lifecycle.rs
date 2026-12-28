//! kernel/src/process/lifecycle.rs
//!
//! A program's life: exit, fork, spawn, exec, wait, and the two calls that name
//! a process.
//!
//! One family of `serve`'s branches, moved out so the dispatcher reads as a
//! list of families.  `None` means this family does not serve `number` and
//! `serve` tries the next one; `Some(outcome)` is the call's answer and ends
//! the dispatch.

use super::OPEN_PATH_MAX;
use super::copy_user_path;

pub(crate) fn serve_lifecycle(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    if number == SyscallNumber::Exit as usize {
        // The scheduler decides what runs next and puts that task's context in
        // the frame.  When nothing is left there is nothing to resume, and
        // `eret`-ing into a program that asked to exit would run it again from
        // the instruction after the `svc`, forever.
        // The status is `Exit`'s first argument, which is where every
        // machine's call convention puts it, `edi` on x86_64, `a0`/`x0` on the
        // others.  Reading a return register instead would be wrong on the one
        // machine whose two registers differ.
        let status = call.arguments[0];
        // Which CPU ran this program beside the boot one, reported once per
        // exit so the log says how many programs finished on a CPU other than
        // the boot's.  This is the evidence parallel execution leaves: the two
        // CPUs' switch counts alone cannot say whether a program ran anywhere
        // but CPU 0.
        //
        // The question is **where the program has run**, not where it is
        // exiting.  Those differ whenever a task is migrated back to the boot
        // CPU between its last work and its exit, which this scheduler does,
        // and `task migrations` reports, and reading the exit's own CPU said
        // "no program ran in parallel" about a program whose tick count on the
        // started CPU was in the hundreds.  Four boots in fifteen printed the
        // contradiction.
        let ran_on = crate::scheduler::current_ran_off_boot_cpu();
        if ran_on != usize::MAX {
            crate::programs::note_program_ran_on(ran_on);
        }
        // A CPU that gets no next task waits for work, or reports and stops
        // when the machine is finished; neither returns an uninstalled frame,
        // which is what makes the `sret` that follows always a real program.
        let outcome = crate::scheduler::end_current(frame, status);
        return Some(outcome);
    }
    if number == SyscallNumber::Sleep as usize {
        // `Sleep(microseconds)`.
        //
        // The argument is a duration and the scheduler wants a deadline, so the
        // conversion happens once, in the machine's own clock.  A call with no
        // scheduler behind it answers `NotImplemented` rather than pretending
        // to sleep: a host build has no timer, and a program told it slept
        // would be a program whose timing lied.
        let microseconds = call.arguments[0] as u64;
        match crate::scheduler::sleep_for_microseconds(microseconds, frame) {
            Some(until) => {
                arch::serial::write_str("protofire: a program sleeps until counter ");
                arch::serial::write_u32(until as u32);
                arch::serial::write_str("\n");
                // The program is asleep, so the frame must describe whatever
                // runs next.
                //
                // `advance` saves the frame it was given into the *current*
                // task before choosing the next one, and the current task is
                // the one that just went to sleep, whose context was saved by
                // `sleep_for_microseconds`.  Saving again is harmless; what is
                // not is that `advance` answers `Exit` when nothing else is
                // runnable, and `Exit` tells the trap path to resume the frame
                // it has, a sleeping program.
                //
                // So the two cases are not separate after all, the first
                // version thought they were, and the difference was a ghost.
                // `advance` can answer `Exit` with tasks still runnable: the
                // one runnable task can be the one **another CPU is already
                // running**, excluded by the running array, and an `Exit` here
                // means the frame was not replaced.  Resuming it ran this
                // program while its task was still asleep and no CPU held it
                // a process with no entry in the running array, the one
                // invariant the exclusion set is.  The boot showed the shape in
                // full: the ghost announced, forked (refused, no task to fork
                // from), exec'd (refused the same way), and spun at its end,
                // while the task that owned it slept on; a tick's preemption
                // was what happened to reinstall the real context.  So an
                // `Exit` falls into the same wait the every-task-asleep case
                // uses, and the wake that ends the sleep is what installs
                // whatever runs next, through the call that does *not* save,
                // because the frame arriving here is the boot's kernel frame
                // and the task it would be saved into is asleep with a program
                // context that must not be clobbered.
                match crate::scheduler::advance(frame, false) {
                    // A next task was installed; the epilogue resumes it.
                    arch::CallOutcome::Return(_) => return Some(arch::CallOutcome::Exit),
                    arch::CallOutcome::Exit => {}
                }
                arch::serial::write_str("protofire: nothing runnable for this cpu, waiting\n");
                crate::scheduler::idle_until_woken();
                return Some(crate::scheduler::switch_without_saving(frame));
            }
            None => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::NotImplemented,
                )));
            }
        }
    }

    // Fork: the running process shared with a child.
    //
    // ## The one instruction that answers two ways
    //
    // Both processes resume at the instruction after the `int`/`svc`/`ecall`;
    // the kernel distinguishes them by what it writes into the return register.
    // The **parent** learns the child's pid, and the **child** learns zero.
    // That is the whole of `fork`'s interface, and it is why the answer is not
    // put in the frame here for the child: the child's frame is its parent's,
    // taken whole, and the value this writes is the value only the parent sees.
    if number == SyscallNumber::Fork as usize {
        return Some(match crate::scheduler::fork_current(frame) {
            Some(pid) => {
                arch::serial::write_str("protofire: forked a process, child pid ");
                arch::serial::write_u32(pid);
                arch::serial::write_str("\n");
                CallOutcome::Return(pid as usize)
            }
            None => CallOutcome::Return(abi::syscall::encode_error(abi::Error::OutOfMemory)),
        });
    }

    // Starting a process the caller chose, rather than becoming one.
    //
    // `ExecProcess` replaces the calling task; `SpawnProcess` grows the
    // machine by one task that did not exist, named by the file the caller
    // picked, and answers the pid, which is the number a supervisor needs,
    // because the wait that supervises names a pid.
    if number == SyscallNumber::SpawnProcess as usize {
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut argument_bytes = [0u8; OPEN_PATH_MAX];
        let arguments =
            match crate::process::fill_optional_text(call.arguments[1], &mut argument_bytes) {
                Ok(length) => core::str::from_utf8(&argument_bytes[..length]).unwrap_or(""),
                Err(_) => {
                    return Some(CallOutcome::Return(abi::syscall::encode_error(
                        abi::Error::InvalidArgument,
                    )));
                }
            };
        match crate::scheduler::spawn_process(path, arguments) {
            Ok(pid) => {
                // The one line that says the machine grew: the caller, the
                // file it named, and the pid the kernel answered, the
                // number a later wait carries.
                arch::serial::write_str("protofire: process ");
                arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                arch::serial::write_str(" spawned ");
                arch::serial::write_str(path);
                arch::serial::write_str(" as pid ");
                arch::serial::write_u32(pid);
                arch::serial::write_str("\n");
                return Some(CallOutcome::Return(pid as usize));
            }
            // The error that happened, which the caller acts on differently:
            // a missing program is its path, a malformed one is the file's
            // shape, and only the third is the pool.  Answering one code for
            // all three is what this used to do.
            Err(error) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(error)));
            }
        }
    }

    // Exec: the running process becomes the file it names.
    //
    // The argument is a NUL-terminated path in the caller's memory, copied
    // with the same bound and the same check the `Open` branch uses, an
    // address from ring 3 is a number until something validates it.  The
    // kernel reads the file through the registry's own namespace, loads it,
    // and maps it; the task keeps its pid and its parent, and everything else
    // is the new program's, which is the whole of what `exec` is.
    if number == SyscallNumber::ExecProcess as usize {
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut argument_bytes = [0u8; OPEN_PATH_MAX];
        let arguments =
            match crate::process::fill_optional_text(call.arguments[1], &mut argument_bytes) {
                Ok(length) => core::str::from_utf8(&argument_bytes[..length]).unwrap_or(""),
                Err(_) => {
                    return Some(CallOutcome::Return(abi::syscall::encode_error(
                        abi::Error::InvalidArgument,
                    )));
                }
            };
        return Some(
            match crate::scheduler::exec_current(frame, path, arguments) {
                Ok(pid) => {
                    // The one line that says the mechanism ran: the task that
                    // called is the task named, and the file is the one it
                    // asked to become.  A reader can pair this with the exit
                    // statuses the exec'd task's status is the first byte of
                    // the file it read, which only a task that ran could
                    // report.
                    arch::serial::write_str("protofire: process ");
                    arch::serial::write_u32(pid);
                    arch::serial::write_str(" exec'd ");
                    arch::serial::write_str(path);
                    arch::serial::write_str("\n");
                    CallOutcome::Return(0)
                }
                // The error that happened, and it is the scheduler's rather
                // than this branch's to choose: the loader names an image it
                // will not map, the filesystem names a path it cannot read,
                // and the pool names itself.  Collapsing them into one code
                // told a program its memory was full when its file was not a
                // program.
                Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
            },
        );
    }

    // Who is asking, and who started them.
    //
    // The answers come from the task the scheduler is running, not from the
    // call: a program does not send its own id, and one that could would be a
    // program answering a question about itself.
    if number == SyscallNumber::GetPid as usize {
        return Some(match crate::scheduler::current_pid() {
            Some(pid) => CallOutcome::Return(pid as usize),
            None => CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotImplemented)),
        });
    }
    if number == SyscallNumber::GetPpid as usize {
        return Some(match crate::scheduler::current_parent() {
            Some(parent) => CallOutcome::Return(parent as usize),
            None => CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotImplemented)),
        });
    }

    // A second thread in the caller's own process.
    //
    // Three words, and each is a decision the kernel refuses to make for the
    // program: where the thread starts, what it is handed, and which stack it
    // runs on.  The stack's top is checked to be a byte the caller actually
    // has and may write, because a thread whose stack is not mapped would
    // fault on its first push and the fault would name a page the program had
    // been told was fine.
    //
    // The answer is the thread's id, which is **not** `GetPid`'s answer: the
    // process keeps its id, and this names the unit of scheduling.
    if number == SyscallNumber::ThreadSpawn as usize {
        let entry = call.arguments[0];
        let argument = call.arguments[1];
        let stack_top = call.arguments[2];
        if entry == 0 || !crate::address_space::is_user_range(entry, 1) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        // One byte at the top of the stack, not the whole extent: the caller
        // owns its layout, and validating how much stack a thread uses would
        // be the kernel deciding that for it.
        if stack_top == 0 || !crate::address_space::user_range(stack_top - 1, 1, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let cpu = crate::per_cpu::current_slot();
        return Some(
            match crate::scheduler::spawn_thread(cpu, entry, argument, stack_top) {
                Some(tid) => {
                    arch::serial::write_str("protofire: thread ");
                    arch::serial::write_u32(tid);
                    arch::serial::write_str(" started in process ");
                    arch::serial::write_u32(caller.unwrap_or(0));
                    arch::serial::write_str(" at ");
                    arch::serial::write_hex(entry as u64);
                    arch::serial::write_str("\n");
                    CallOutcome::Return(tid as usize)
                }
                None => CallOutcome::Return(abi::syscall::encode_error(abi::Error::OutOfMemory)),
            },
        );
    }

    // Waiting for a child to end.
    //
    // The caller is a process and the wait is about its own children: a main
    // thread whose parent is the caller.  A finished child answers with its
    // status and is consumed (reaped) by the same call; a living child means
    // the caller parks until an exit wakes it; no child at all is `NotFound`
    // rather than a wait that would never be answered.  The first child to
    // exit is chosen by exit order, not by table order, so two children are
    // answered in the order they ended.
    //
    // A wait with nothing finished **blocks** rather than spinning: the caller
    // is parked like a pipe's reader, and a child's exit is what wakes it.
    if number == SyscallNumber::WaitProcess as usize {
        match crate::scheduler::block_unless_exit(frame) {
            Some(crate::scheduler::PidWait::Ended(status)) => {
                arch::serial::write_str("protofire: a wait answered status ");
                arch::serial::write_u32(status as u32);
                arch::serial::write_str("\n");
                return Some(CallOutcome::Return(status));
            }
            Some(crate::scheduler::PidWait::NoSuchProcess) => {
                arch::serial::write_str("protofire: a wait has nothing to wait for\n");
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::NotFound,
                )));
            }
            Some(crate::scheduler::PidWait::NotYet) => {
                arch::serial::write_str("protofire: a program waits for a child\n");
                if !crate::scheduler::has_selectable() {
                    crate::scheduler::idle_until_woken();
                }
                // **Answer with the switch, not `Exit` after throwing it
                // away.**  `switch_without_saving` installs the next task's
                // context into `frame` and answers `Return`; discarding that
                // and answering `Exit` leaves the frame describing *this*
                // task, so the epilogue resumes the waiter at the instruction
                // after its `svc` with `x0` still holding whatever the call
                // before left, the wait skipped, and the program exits with
                // a number the wait never answered.
                return Some(crate::scheduler::switch_without_saving(frame));
            }
            // No scheduler: nothing can be waited for, and the honest answer
            // is the one a host build gives for anything it cannot serve.
            None => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::NotImplemented,
                )));
            }
        }
    }

    // Waiting for **one named** process: `WaitProcessOf(pid)`.
    //
    // The other half of the wait pair.  `WaitProcessOf` names one pid and
    // waits for that process wherever it is in the tree: the boot's pipe
    // reader waits for the writer by pid, and a spawned thread waits for its
    // own process's main thread by pid.  The anonymous `WaitProcess` above is
    // the one scoped to the caller's children.  A pid no unreported process
    // has, or an already consumed status, is `NotFound`.
    //
    // Three outcomes, and the difference between them is why the answer is not
    // a bare `Option`:
    //
    // - the process ended: its status, consumed once;
    // - no unreported process has that pid: `NotFound`, either because it never
    //   existed or a wait already consumed it;
    // - it has not ended yet: park, and its exit is what wakes the park.
    if number == SyscallNumber::WaitProcessOf as usize {
        let pid = call.arguments[0] as u32;
        match crate::scheduler::block_unless_pid(frame, pid) {
            Some(crate::scheduler::PidWait::Ended(status)) => {
                arch::serial::write_str("protofire: a wait answered status ");
                arch::serial::write_u32(status as u32);
                arch::serial::write_str(" for process ");
                arch::serial::write_u32(pid);
                arch::serial::write_str("\n");
                return Some(CallOutcome::Return(status));
            }
            Some(crate::scheduler::PidWait::NoSuchProcess) => {
                arch::serial::write_str("protofire: a wait names no unreported process\n");
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::NotFound,
                )));
            }
            Some(crate::scheduler::PidWait::NotYet) => {
                // Parked: its exit is what wakes this, and the retry asks
                // again with the same pid.
                arch::serial::write_str("protofire: a program waits for process ");
                arch::serial::write_u32(pid);
                arch::serial::write_str("\n");
                if !crate::scheduler::has_selectable() {
                    crate::scheduler::idle_until_woken();
                }
                return Some(crate::scheduler::switch_without_saving(frame));
            }
            // No scheduler: nothing can be waited for, and the honest answer
            // is the one a host build gives for anything it cannot serve.
            None => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::NotImplemented,
                )));
            }
        }
    }

    None
}
