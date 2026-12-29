//! kernel/src/process/network/names.rs
//!
//! Names and records: host names, packet-filter rules and multicast routes.
//!
//! One slice of `serve_network`: `None` means this family does not serve
//! the number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_names(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // The calls that name a host take a pointer and a length, so their string
    // is copied the way a path is and their answer is a word rather than a
    // record.
    if number == SyscallNumber::SetHostName as usize
        || number == SyscallNumber::ResolveHostname as usize
        || number == SyscallNumber::BindLocal as usize
        || number == SyscallNumber::ConnectLocal as usize
    {
        let mut name_bytes = [0u8; NAME_MAX];
        let Ok(name) = copy_user_name(call.arguments[0], call.arguments[1], &mut name_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut context = crate::process::caller_context(number, call.arguments);
        let outcome = through_registry(&mut context, Some(name), None, None);
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            if number == SyscallNumber::SetHostName as usize {
                arch::serial::write_str(" set the machine's name, ");
            } else if number == SyscallNumber::BindLocal as usize
                || number == SyscallNumber::ConnectLocal as usize
            {
                arch::serial::write_str(if number == SyscallNumber::BindLocal as usize {
                    " bound the local name, descriptor "
                } else {
                    " connected to the local name, descriptor "
                });
            } else {
                arch::serial::write_str(" resolved a name to ");
            }
            if refused {
                arch::serial::write_str("refused\n");
            } else {
                arch::serial::write_u32(answer as u32);
                arch::serial::write_str("\n");
            }
        }
        return Some(outcome);
    }

    // The packet filter's two buffer calls.  `FilterAddRule` names a record in
    // `a0` and its length in `a1`, and the record is read: the rule's every
    // field is a number the caller chose, and the handler is where they are
    // validated.  `FilterGetStats` names its output in `a0` and its length in
    // `a1`, and is written.  One branch because the two calls differ only in
    // which way the bytes move, which is the same reading the socket-option
    // pair gets above.
    if number == SyscallNumber::FilterAddRule as usize
        || number == SyscallNumber::FilterGetStats as usize
    {
        let (record, length) = (call.arguments[0], call.arguments[1]);
        let is_write = number == SyscallNumber::FilterGetStats as usize;
        let range_ok = if is_write {
            crate::process::prepare_user_write(record, length)
        } else {
            crate::address_space::user_range(record, length, false)
        };
        if length == 0
            || length > abi::network::FILTER_RULE_DEF_SIZE.max(abi::network::FILTER_STATS_SIZE)
            || !range_ok
        {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = crate::process::caller_context(number, call.arguments);
        let outcome = if is_write {
            // SAFETY: the range passed `prepare_user_write` above, so every
            // page is writable in the calling task's own root.
            let buffer = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
            through_registry(&mut context, None, None, Some(buffer))
        } else {
            // SAFETY: the range passed `user_range(..., false)` above, and the
            // handler only reads the rule definition.
            let buffer = unsafe { core::slice::from_raw_parts(record as *const u8, length) };
            through_registry_read(&mut context, None, Some(buffer), None)
        };
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            arch::serial::write_str(if number == SyscallNumber::FilterAddRule as usize {
                " added a filter rule, id "
            } else {
                " read the filter's statistics, "
            });
            if refused {
                arch::serial::write_str("refused\n");
            } else {
                arch::serial::write_u32(answer as u32);
                arch::serial::write_str("\n");
            }
        }
        return Some(outcome);
    }

    // The multicast routing records.  `MrtAddVif` and `MrtAddMfc` name a
    // record and its length in `a0`/`a1`, and both are read: every field is a
    // number the caller chose.
    if number == SyscallNumber::MrtAddVif as usize || number == SyscallNumber::MrtAddMfc as usize {
        let (record, length) = (call.arguments[0], call.arguments[1]);
        if length == 0
            || length > abi::network::MRT_VIF_DEF_SIZE.max(abi::network::MRT_MFC_DEF_SIZE)
            || !crate::address_space::user_range(record, length, false)
        {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = crate::process::caller_context(number, call.arguments);
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The handler reads a
        // record of the length it was given, against the size it states.
        let buffer = unsafe { core::slice::from_raw_parts(record as *const u8, length) };
        let outcome = through_registry_read(&mut context, None, Some(buffer), None);
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            arch::serial::write_str(if number == SyscallNumber::MrtAddVif as usize {
                " added a multicast interface, index "
            } else {
                " added a multicast route, "
            });
            if refused {
                arch::serial::write_str("refused\n");
            } else {
                arch::serial::write_u32(answer as u32);
                arch::serial::write_str("\n");
            }
        }
        return Some(outcome);
    }

    None
}
