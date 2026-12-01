//! kernel/src/process/network/protocols.rs
//!
//! DCCP, IPsec, multicast switches and filter defaults: protocol families that
//! do not open a socket.
//!
//! One slice of `serve_network`: `None` means this family does not serve
//! the number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_protocols(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // DCCP's two buffer calls: `DccpSend` reads a buffer and `DccpRecv`
    // writes one, and the descriptor, the buffer address and the length are
    // `a0`, `a1` and `a2` for both.
    if number == SyscallNumber::DccpSend as usize || number == SyscallNumber::DccpRecv as usize {
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        if length == 0
            || length > net::dccp::MAX_DATAGRAM.max(64 * 1024)
            || !crate::address_space::user_range(
                buffer,
                length,
                number == SyscallNumber::DccpRecv as usize,
            )
        {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The send reads the
        // buffer and the receive writes it, each inside the length checked
        // above.
        let buffer = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
        let outcome = through_registry(&mut context, None, None, Some(buffer));
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            arch::serial::write_str(if number == SyscallNumber::DccpSend as usize {
                " sent a dccp datagram, "
            } else {
                " read a dccp datagram, "
            });
            arch::serial::write_u32(length as u32);
            arch::serial::write_str(if refused {
                " byte(s) asked, refused\n"
            } else {
                " byte(s) of room\n"
            });
        }
        return Some(outcome);
    }

    // DCCP's five calls that name words.  `DccpConnect` names an address and
    // the three others a port or a descriptor; none needs a buffer.
    if number == SyscallNumber::DccpBind as usize
        || number == SyscallNumber::DccpListen as usize
        || number == SyscallNumber::DccpConnect as usize
        || number == SyscallNumber::DccpClose as usize
    {
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            arch::serial::write_str(match number {
                n if n == SyscallNumber::DccpBind as usize => " bound a dccp port, descriptor ",
                n if n == SyscallNumber::DccpListen as usize => {
                    " listened on a dccp port, descriptor "
                }
                n if n == SyscallNumber::DccpConnect as usize => {
                    " connected with dccp, descriptor "
                }
                _ => " closed a dccp connection, ",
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

    // `DccpAccept` is a second accept, and it parks for the same reason
    // `AcceptLocal` does: the Request that answers it arrives on another CPU or
    // in an interrupt, and a handler cannot wait.  The wake is the one
    // `deliver_dccp` makes, after its table's lock is down.
    if number == SyscallNumber::DccpAccept as usize {
        let descriptor = call.arguments[0];
        let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(owner);
        let mut answer = through_registry(&mut context, None, None, None);
        if matches!(answer, CallOutcome::Return(value) if value == usize::MAX) {
            // Nothing was waiting.  The re-check asks the connection table
            // again under the scheduler's lock, and only that table: the
            // descriptor is made after the lock is down, because making one
            // takes the registry's lock, and a handler running under that one
            // takes the scheduler's to ask who owns a descriptor.
            let port = crate::syscall::dccp_listener_port_for(descriptor, Some(owner));
            let retried = crate::scheduler::block_unless(frame, || {
                let port = port?;
                crate::net::dccp_accept(port).transpose()
            });
            answer = match retried {
                Some(Ok(connection)) => CallOutcome::Return(
                    crate::syscall::attach_dccp(connection, owner)
                        .unwrap_or_else(abi::syscall::encode_error),
                ),
                Some(Err(error)) => CallOutcome::Return(abi::syscall::encode_error(error)),
                None => {
                    arch::serial::write_str(
                        "protofire: a program waits to accept a dccp request\n",
                    );
                    if !crate::scheduler::has_selectable() {
                        crate::scheduler::idle_until_woken();
                    }
                    return Some(crate::scheduler::switch_without_saving(frame));
                }
            };
        }
        if let CallOutcome::Return(value) = answer {
            let refused = abi::syscall::is_error_status(value);
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(owner);
            arch::serial::write_str(" accepted a dccp request as descriptor ");
            if refused {
                arch::serial::write_str("refused\n");
            } else {
                arch::serial::write_u32(value as u32);
                arch::serial::write_str("\n");
            }
        }
        return Some(answer);
    }

    // `DccpAccept` is the parking one, and it is handled with the other
    // accept below: a handler that cannot park does not hold a number whose
    // caller may have to wait.

    None
}
