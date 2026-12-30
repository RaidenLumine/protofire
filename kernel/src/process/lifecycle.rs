//! kernel/src/process/lifecycle.rs
//!
//! A program's life: exit, fork, spawn, exec, wait, threads, the two calls
//! that name a process, and sleep.
//!
//! Decoding and execution are separate functions here: the decoder
//! validates the six words against a [`UserMemory`] view and answers a
//! [`Request`], and the executor runs that request against an [`Execution`]
//! and a [`Diagnostics`] sink.  Ring 3 and the host tests call the same two
//! functions.

#![cfg_attr(not(target_os = "none"), allow(dead_code))]

use super::dispatch::Diagnostics;
use super::dispatch::Execution;
use super::dispatch::Request;
use super::dispatch::UserMemory;
use abi::Error;
use abi::SyscallNumber;
use arch::CallOutcome;

/// Decode a lifecycle call into a typed request, or the error the call
/// answers.
pub(crate) fn decode_lifecycle(
    number: SyscallNumber,
    args: [usize; 6],
    memory: &dyn UserMemory,
) -> Result<Request, Error> {
    use SyscallNumber::*;
    match number {
        Exit => Ok(Request::Exit { status: args[0] }),
        Fork => Ok(Request::Fork),
        SpawnProcess => Ok(Request::SpawnProcess {
            path: memory.path(args[0])?,
            arguments: memory.arguments(args[1]),
        }),
        ExecProcess => Ok(Request::ExecProcess {
            path: memory.path(args[0])?,
            arguments: memory.arguments(args[1]),
        }),
        ThreadSpawn => {
            let entry = args[0];
            let argument = args[1];
            let stack_top = args[2];
            if entry == 0 || !memory.in_window(entry, 1) {
                return Err(Error::InvalidArgument);
            }
            if stack_top == 0 || !memory.writable(stack_top.wrapping_sub(1), 1) {
                return Err(Error::InvalidArgument);
            }
            Ok(Request::ThreadSpawn {
                entry,
                argument,
                stack_top,
            })
        }
        WaitProcess => Ok(Request::WaitProcess),
        WaitProcessOf => Ok(Request::WaitProcessOf {
            pid: u32::try_from(args[0]).map_err(|_| Error::InvalidArgument)?,
        }),
        WaitThread => Ok(Request::WaitThread {
            tid: u32::try_from(args[0]).map_err(|_| Error::InvalidArgument)?,
        }),
        GetPid => Ok(Request::GetPid),
        GetPpid => Ok(Request::GetPpid),
        Sleep => Ok(Request::Sleep {
            microseconds: args[0] as u64,
        }),
        _ => Err(Error::NotImplemented),
    }
}

/// Execute a decoded lifecycle request.
pub(crate) fn execute_lifecycle(
    request: &Request,
    env: &mut dyn Execution,
    diag: &mut dyn Diagnostics,
) -> CallOutcome {
    match request {
        Request::Exit { status } => {
            let ran_on = env.current_ran_off_boot_cpu();
            if ran_on != usize::MAX {
                env.note_program_ran_on(ran_on);
            }
            env.end_current(*status)
        }
        Request::Fork => match env.fork() {
            Ok(pid) => {
                diag.write_str("protofire: forked a process, child pid ");
                diag.write_u32(pid);
                diag.write_str("\n");
                CallOutcome::Return(pid as usize)
            }
            Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
        },
        Request::SpawnProcess { path, arguments } => match env.spawn_process(path, arguments) {
            Ok(pid) => {
                diag.write_str("protofire: process ");
                diag.write_u32(env.current_pid().unwrap_or(0));
                diag.write_str(" spawned ");
                diag.write_str(path);
                diag.write_str(" as pid ");
                diag.write_u32(pid);
                diag.write_str("\n");
                CallOutcome::Return(pid as usize)
            }
            Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
        },
        Request::ExecProcess { path, arguments } => match env.exec_current(path, arguments) {
            Ok(pid) => {
                diag.write_str("protofire: process ");
                diag.write_u32(pid);
                diag.write_str(" exec'd ");
                diag.write_str(path);
                diag.write_str("\n");
                CallOutcome::Return(0)
            }
            Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
        },
        Request::ThreadSpawn {
            entry,
            argument,
            stack_top,
        } => match env.spawn_thread(*entry, *argument, *stack_top) {
            Some(tid) => {
                diag.write_str("protofire: thread ");
                diag.write_u32(tid);
                diag.write_str(" started in process ");
                diag.write_u32(env.current_pid().unwrap_or(0));
                diag.write_str(" at ");
                diag.write_hex(*entry as u64);
                diag.write_str("\n");
                CallOutcome::Return(tid as usize)
            }
            None => CallOutcome::Return(abi::syscall::encode_error(Error::OutOfMemory)),
        },
        Request::WaitProcess => match env.wait_process() {
            Some(crate::scheduler::PidWait::Ended(status)) => {
                diag.write_str("protofire: a wait answered status ");
                diag.write_u32(status as u32);
                diag.write_str("\n");
                CallOutcome::Return(status)
            }
            Some(crate::scheduler::PidWait::NoSuchProcess) => {
                diag.write_str("protofire: a wait has nothing to wait for\n");
                CallOutcome::Return(abi::syscall::encode_error(Error::NotFound))
            }
            Some(crate::scheduler::PidWait::NotYet) => {
                diag.write_str("protofire: a program waits for a child\n");
                if !env.has_selectable() {
                    env.idle_until_woken();
                }
                env.switch_without_saving()
            }
            None => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
        },
        Request::WaitProcessOf { pid } => match env.wait_process_of(*pid) {
            Some(crate::scheduler::PidWait::Ended(status)) => {
                diag.write_str("protofire: a wait answered status ");
                diag.write_u32(status as u32);
                diag.write_str(" for process ");
                diag.write_u32(*pid);
                diag.write_str("\n");
                CallOutcome::Return(status)
            }
            Some(crate::scheduler::PidWait::NoSuchProcess) => {
                diag.write_str("protofire: a wait names no unreported process\n");
                CallOutcome::Return(abi::syscall::encode_error(Error::NotFound))
            }
            Some(crate::scheduler::PidWait::NotYet) => {
                diag.write_str("protofire: a program waits for process ");
                diag.write_u32(*pid);
                diag.write_str("\n");
                if !env.has_selectable() {
                    env.idle_until_woken();
                }
                env.switch_without_saving()
            }
            None => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
        },
        Request::WaitThread { tid } => match env.wait_thread(*tid) {
            Some(crate::scheduler::ThreadWait::Ended(status)) => {
                diag.write_str("protofire: a thread wait answered status ");
                diag.write_u32(status as u32);
                diag.write_str(" for thread ");
                diag.write_u32(*tid);
                diag.write_str("\n");
                CallOutcome::Return(status)
            }
            Some(crate::scheduler::ThreadWait::NotYet) => {
                diag.write_str("protofire: a program waits for thread ");
                diag.write_u32(*tid);
                diag.write_str("\n");
                if !env.has_selectable() {
                    env.idle_until_woken();
                }
                env.switch_without_saving()
            }
            Some(crate::scheduler::ThreadWait::NoSuchProcess) => {
                diag.write_str("protofire: a thread wait names no unreported thread\n");
                CallOutcome::Return(abi::syscall::encode_error(Error::NotFound))
            }
            Some(crate::scheduler::ThreadWait::InvalidArgument) => {
                CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument))
            }
            None => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
        },
        Request::GetPid => match env.current_pid() {
            Some(pid) => CallOutcome::Return(pid as usize),
            None => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
        },
        Request::GetPpid => match env.current_parent() {
            Some(parent) => CallOutcome::Return(parent as usize),
            None => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
        },
        Request::Sleep { microseconds } => match env.sleep_for_microseconds(*microseconds) {
            Some(until) => {
                diag.write_str("protofire: a program sleeps until counter ");
                diag.write_u32(until as u32);
                diag.write_str("\n");
                match env.advance(false) {
                    CallOutcome::Return(_) => return CallOutcome::Exit,
                    CallOutcome::Exit => {}
                }
                diag.write_str("protofire: nothing runnable for this cpu, waiting\n");
                env.idle_until_woken();
                env.switch_without_saving()
            }
            None => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
        },
        _ => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
    }
}
