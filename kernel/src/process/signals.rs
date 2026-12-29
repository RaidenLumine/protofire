//! kernel/src/process/signals.rs
//!
//! Signals and faults: sending one, waiting for one, the mask, the handler a
//! program installs for its own faults, and the return from one.
//!
//! The decoder and executor pair: the decoder validates the
//! words against the caller's memory view, and the executor runs the request
//! against an explicit execution context.

#![cfg_attr(not(target_os = "none"), allow(dead_code))]

use super::SIGNAL_KNOWN_MASK;
use super::SIGNAL_RECORD_BYTES;
use super::dispatch::Diagnostics;
use super::dispatch::Execution;
use super::dispatch::Request;
use super::dispatch::UserMemory;
use abi::Error;
use abi::SyscallNumber;
use arch::CallOutcome;

/// Decode a signal or fault call into a typed request.
pub(crate) fn decode_signals(
    number: SyscallNumber,
    args: [usize; 6],
    memory: &dyn UserMemory,
) -> Result<Request, Error> {
    use SyscallNumber::*;
    match number {
        InstallExceptionHandler => {
            let address = args[0];
            if address != 0 && !memory.in_window(address, 1) {
                return Err(Error::InvalidArgument);
            }
            Ok(Request::InstallExceptionHandler { address })
        }
        ReturnFromException => {
            let resume = args[0];
            if !memory.in_window(resume, 1) {
                return Err(Error::InvalidArgument);
            }
            Ok(Request::ReturnFromException {
                resume,
                value: args[1],
            })
        }
        SendSignal => {
            let signal = args[1];
            if !abi::process::is_valid_process_signal(signal)
                || syscall::validate_known_flags(args[3], abi::process::PROCESS_SIGNAL_KNOWN_FLAGS)
                    .is_err()
            {
                return Err(Error::InvalidArgument);
            }
            let pid = u32::try_from(args[0]).map_err(|_| Error::InvalidArgument)?;
            Ok(Request::SendSignal {
                pid,
                signal,
                payload: args[2],
            })
        }
        WaitSignal => {
            let record = args[0];
            let length = args[1];
            if length < SIGNAL_RECORD_BYTES || !memory.writable(record, length) {
                return Err(Error::InvalidArgument);
            }
            Ok(Request::WaitSignal { record, length })
        }
        SetSignalMask => {
            let mask = args[0];
            let flags = args[1];
            if syscall::validate_known_flags(flags, abi::process::PROCESS_SIGNAL_KNOWN_FLAGS)
                .is_err()
                || mask & !SIGNAL_KNOWN_MASK != 0
            {
                return Err(Error::InvalidArgument);
            }
            Ok(Request::SetSignalMask { mask: mask as u32 })
        }
        SigSuspend => {
            let mask = args[0];
            let flags = args[1];
            let record = args[2];
            let length = args[3];
            if syscall::validate_known_flags(flags, abi::process::PROCESS_SIGNAL_KNOWN_FLAGS)
                .is_err()
                || mask & !SIGNAL_KNOWN_MASK != 0
                || length < SIGNAL_RECORD_BYTES
                || !memory.writable(record, length)
            {
                return Err(Error::InvalidArgument);
            }
            Ok(Request::SigSuspend {
                mask: mask as u32,
                record,
                length,
            })
        }
        SetSignalHandler => {
            let signal = args[0];
            let action = args[1];
            let handler = args[2];
            let flags = args[3];
            if action > 1
                || syscall::validate_known_flags(flags, abi::process::PROCESS_SIGNAL_KNOWN_FLAGS)
                    .is_err()
                || !abi::process::is_valid_process_signal(signal)
                || signal == abi::process::SIGKILL
                || (action == 1 && (handler == 0 || !memory.in_window(handler, 1)))
            {
                return Err(Error::InvalidArgument);
            }
            Ok(Request::SetSignalHandler {
                signal,
                action,
                handler,
            })
        }
        SigReturn => {
            let resume = args[0];
            if !memory.in_window(resume, 1) {
                return Err(Error::InvalidArgument);
            }
            Ok(Request::SigReturn { resume })
        }
        _ => Err(Error::NotImplemented),
    }
}

/// Execute a decoded signal or fault request.
pub(crate) fn execute_signals(
    request: &Request,
    env: &mut dyn Execution,
    diag: &mut dyn Diagnostics,
) -> CallOutcome {
    match request {
        Request::InstallExceptionHandler { address } => {
            if !env.install_exception_handler(*address) {
                return CallOutcome::Return(abi::syscall::encode_error(Error::NotFound));
            }
            diag.write_str("protofire: process ");
            diag.write_u32(env.current_pid().unwrap_or(0));
            if *address == 0 {
                diag.write_str(" withdrew its fault handler\n");
            } else {
                diag.write_str(" installed a fault handler at ");
                diag.write_hex(*address as u64);
                diag.write_str("\n");
            }
            CallOutcome::Return(0)
        }
        Request::ReturnFromException { resume, value } => {
            env.return_from_exception(*resume, *value);
            CallOutcome::Exit
        }
        Request::SendSignal {
            pid,
            signal,
            payload,
        } => {
            let sender = env.current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
            match env.send_signal(sender, *pid, *signal, *payload) {
                Ok(()) => {
                    diag.write_str("protofire: process ");
                    diag.write_u32(sender);
                    diag.write_str(" sent signal ");
                    diag.write_u32(*signal as u32);
                    diag.write_str(" to process ");
                    diag.write_u32(*pid);
                    diag.write_str("\n");
                    CallOutcome::Return(0)
                }
                Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
            }
        }
        Request::WaitSignal { record, .. } => match env.wait_signal() {
            Some((signal, sender_pid, payload)) => {
                env.write_signal_record(*record, signal, sender_pid, payload);
                diag.write_str("protofire: a signal wait answered signal ");
                diag.write_u32(signal as u32);
                diag.write_str(" from process ");
                diag.write_u32(sender_pid);
                diag.write_str("\n");
                CallOutcome::Return(0)
            }
            None => {
                if !env.has_selectable() {
                    env.idle_until_woken();
                }
                env.switch_without_saving()
            }
        },
        Request::SetSignalMask { mask } => CallOutcome::Return(env.set_signal_mask(*mask) as usize),
        Request::SigSuspend { mask, record, .. } => match env.sigsuspend(*mask) {
            Some((signal, sender_pid, payload)) => {
                env.write_signal_record(*record, signal, sender_pid, payload);
                diag.write_str("protofire: a suspend answered signal ");
                diag.write_u32(signal as u32);
                diag.write_str(" from process ");
                diag.write_u32(sender_pid);
                diag.write_str(", mask put back\n");
                CallOutcome::Return(0)
            }
            None => {
                if !env.has_selectable() {
                    env.idle_until_woken();
                }
                env.switch_without_saving()
            }
        },
        Request::SetSignalHandler {
            signal,
            action,
            handler,
        } => {
            if env.set_signal_handler(*signal, *action, *handler) {
                CallOutcome::Return(0)
            } else {
                CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument))
            }
        }
        Request::SigReturn { resume } => {
            if env.signal_return(*resume) {
                CallOutcome::Exit
            } else {
                CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument))
            }
        }
        _ => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
    }
}
