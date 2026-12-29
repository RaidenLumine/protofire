//! kernel/src/process/network/options.rs
//!
//! Socket options, trust anchors and the TLS attempt: calls that name a buffer
//! or a word and answer with a word.
//!
//! One slice of `serve_network`: `None` means this family does not serve
//! the number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_options(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // The two socket-option calls.  Both name a descriptor and a value buffer,
    // and the difference between them is which way the bytes move:
    // `SetSockOpt` reads the value and `GetSockOpt` writes it, so one branch
    // validates the range and hands the buffer to whichever handler the number
    // selects.
    //
    // The value is `a3` in both, because both state the descriptor, the level
    // and the name before it.  The widths differ and that stays the handler's:
    // a set knows how many bytes its option needs, and a get answers how many
    // it wrote.
    if number == SyscallNumber::SetSockOpt as usize || number == SyscallNumber::GetSockOpt as usize
    {
        let value = call.arguments[3];
        let length = call.arguments[4];
        let is_write = number == SyscallNumber::GetSockOpt as usize;
        let range_ok = if is_write {
            crate::process::prepare_user_write(value, length)
        } else {
            crate::address_space::user_range(value, length, false)
        };
        if length == 0 || length > abi::network::SOCK_OPT_MAX || !range_ok {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = crate::process::caller_context(number, call.arguments);
        let outcome = if is_write {
            // SAFETY: the range passed `prepare_user_write` above, so every
            // page is writable in the calling task's own root.
            let buffer = unsafe { core::slice::from_raw_parts_mut(value as *mut u8, length) };
            through_registry(&mut context, None, None, Some(buffer))
        } else {
            // SAFETY: the range passed `user_range(..., false)` above, and the
            // setter only reads from it.
            let buffer = unsafe { core::slice::from_raw_parts(value as *const u8, length) };
            through_registry_read(&mut context, None, Some(buffer), None)
        };
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            arch::serial::write_str(if number == SyscallNumber::SetSockOpt as usize {
                " set socket option "
            } else {
                " read socket option "
            });
            arch::serial::write_u32(call.arguments[2] as u32);
            if refused {
                arch::serial::write_str(" refused\n");
            } else {
                arch::serial::write_str(" answered ");
                arch::serial::write_u32(answer as u32);
                arch::serial::write_str("\n");
            }
        }
        return Some(outcome);
    }

    // `TrustAnchorAdd` names a DER document, so its buffer is borrowed the way
    // every other record-shaped call's is.  `TrustAnchorRemove` names a word
    // and is in the branch below with the others.
    if number == SyscallNumber::TrustAnchorAdd as usize {
        let (record, length) = (call.arguments[0], call.arguments[1]);
        if length == 0
            || length > net::x509::CERTIFICATE_MAX
            || !crate::address_space::user_range(record, length, false)
        {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = crate::process::caller_context(number, call.arguments);
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The handler copies the
        // document and reads nothing past the length checked above.
        let buffer = unsafe { core::slice::from_raw_parts(record as *const u8, length) };
        let outcome = through_registry_read(&mut context, None, Some(buffer), None);
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            arch::serial::write_str(" trusted a root certificate, ");
            if refused {
                arch::serial::write_str("refused\n");
            } else {
                arch::serial::write_str("id ");
                arch::serial::write_u32(answer as u32);
                arch::serial::write_str("\n");
            }
        }
        return Some(outcome);
    }
    if number == SyscallNumber::TrustAnchorRemove as usize {
        let mut context = crate::process::caller_context(number, call.arguments);
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            arch::serial::write_str(" withdrew a root certificate");
            arch::serial::write_str(if refused { ", refused\n" } else { "\n" });
        }
        return Some(outcome);
    }

    // `TlsConnect` names a host with a pointer and a length, so it is copied
    // the way a path is.  Its answer is a word: a refusal here, because the
    // hello it builds has no peer in this machine.
    if number == SyscallNumber::TlsConnect as usize {
        let mut name_bytes = [0u8; NAME_MAX];
        let Ok(host) = copy_user_name(call.arguments[0], call.arguments[1], &mut name_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut context = crate::process::caller_context(number, call.arguments);
        let outcome = through_registry(&mut context, Some(host), None, None);
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            arch::serial::write_str(" asked for a tls connection, ");
            arch::serial::write_str(if refused { "refused\n" } else { "opened\n" });
        }
        return Some(outcome);
    }

    None
}
