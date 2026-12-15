//! kernel/src/process/network/info.rs
//!
//! Time, randomness and the information records the kernel writes into a
//! caller's buffer.
//!
//! One slice of `serve_network`: `None` means this family does not serve
//! the number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_info(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // The time, randomness and the two information calls.  All four write a
    // record into a buffer the caller named, so all four need the one thing
    // only this file can do: turn a ring-3 address into a borrow, after
    // checking the range.
    //
    // `GetRandom` is the one call in this group whose *length* arrives in the
    // same slot its buffer does not: `a0` is the buffer and `a1` the length,
    // which is the shape the ABI published for it and the shape the handler
    // reads.  The other three take the record and its length in `a1`/`a2` (and
    // `a0` is the clock or the selector), so the pair to validate is the second
    // and third words rather than the first two.
    if number == SyscallNumber::GetTimeOfDay as usize
        || number == SyscallNumber::GetRandom as usize
        || number == SyscallNumber::SystemInfo as usize
        || number == SyscallNumber::AbiInfo as usize
        || number == SyscallNumber::NetworkStatus as usize
        || number == SyscallNumber::Ipv6Status as usize
        // The name and a socket's two ends are records too, and they park
        // nothing: what they report is a fact the kernel already holds.
        || number == SyscallNumber::GetHostName as usize
        || number == SyscallNumber::GetSockName as usize
        || number == SyscallNumber::GetPeerName as usize
    {
        // `GetRandom` names its buffer and its length in `a0`/`a1`.  `AbiInfo`
        // and `NetworkStatus` name the record in `a0` and its length in `a1`,
        // because neither has a selector to make room for.  `GetTimeOfDay`
        // and `SystemInfo` each have one, so their record and length are
        // `a1`/`a2`.  Reading the wrong pair here validates an address that
        // is not the buffer, and the refusal it produces looks exactly like
        // a machine that does not serve the call.
        let (record, length) = match number {
            n if n == SyscallNumber::GetRandom as usize => (call.arguments[0], call.arguments[1]),
            n if n == SyscallNumber::AbiInfo as usize => (call.arguments[0], call.arguments[1]),
            n if n == SyscallNumber::NetworkStatus as usize => {
                (call.arguments[0], call.arguments[1])
            }
            // The same shape as `NetworkStatus`: the record in `a0` and its
            // length in `a1`, because this call has no selector to make room
            // for either.
            n if n == SyscallNumber::Ipv6Status as usize => (call.arguments[0], call.arguments[1]),
            // A name is written where `NetworkStatus` writes its record: the
            // buffer in `a0` and its length in `a1`.
            n if n == SyscallNumber::GetHostName as usize => (call.arguments[0], call.arguments[1]),
            // A socket's ends name the descriptor first, so the record and its
            // length move to `a1` and `a2`: reading the wrong pair validates a
            // descriptor as an address, and the refusal that produces is
            // indistinguishable from a machine that does not serve the call.
            n if n == SyscallNumber::GetSockName as usize
                || n == SyscallNumber::GetPeerName as usize =>
            {
                (call.arguments[1], call.arguments[2])
            }
            _ => (call.arguments[1], call.arguments[2]),
        };
        if !crate::address_space::user_range(record, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The handlers write the
        // record and nothing past it, which is what their length check is for.
        let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
        let outcome = through_registry(&mut context, None, None, Some(destination));
        // A socket's own end prints what it answered, because it is the one of
        // these records whose content is a fact about a connection rather than
        // about the machine: the port and the address a program reads back are
        // the ones the kernel's table holds, and a handler that wrote zeros
        // would pass a check that only looked at the size.
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
            && (number == SyscallNumber::GetSockName as usize
                || number == SyscallNumber::GetPeerName as usize)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(if number == SyscallNumber::GetSockName as usize {
                " socket is "
            } else {
                " peer is "
            });
            write_ipv4_word(u32::from_be_bytes([
                destination[abi::network::SOCKADDR_IN_ADDRESS_OFFSET],
                destination[abi::network::SOCKADDR_IN_ADDRESS_OFFSET + 1],
                destination[abi::network::SOCKADDR_IN_ADDRESS_OFFSET + 2],
                destination[abi::network::SOCKADDR_IN_ADDRESS_OFFSET + 3],
            ]) as usize);
            crate::process::diag::write_str(":");
            crate::process::diag::write_u32(u16::from_be_bytes([
                destination[abi::network::SOCKADDR_IN_PORT_OFFSET],
                destination[abi::network::SOCKADDR_IN_PORT_OFFSET + 1],
            ]) as u32);
            crate::process::diag::write_str("\n");
        }
        // The evidence, printed by the kernel because a program has no way to
        // print one.  The line names the call and the first word of what it
        // answered, which is the part that cannot be a constant: a time's
        // seconds move, and a random call's first word is bytes the generator
        // produced.
        //
        // A refused call prints too.  Without that, a call the handler refused
        // is indistinguishable in the log from one the program never made
        // which is exactly the ambiguity the first boot of this group had, and
        // it cost a boot to find.
        if let CallOutcome::Return(answer) = outcome {
            let refused = abi::syscall::is_error_status(answer);
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(match number {
                n if n == SyscallNumber::GetTimeOfDay as usize => " read the clock, ",
                n if n == SyscallNumber::GetRandom as usize => " drew random bytes, ",
                n if n == SyscallNumber::SystemInfo as usize => " asked the system, ",
                n if n == SyscallNumber::NetworkStatus as usize => " asked the network, ",
                n if n == SyscallNumber::Ipv6Status as usize => " asked the ipv6 side, ",
                _ => " asked the ABI, ",
            });
            crate::process::diag::write_u32(length as u32);
            crate::process::diag::write_str(if refused {
                " byte(s) asked, refused\n"
            } else {
                " byte(s)\n"
            });
        }
        return Some(outcome);
    }

    None
}
