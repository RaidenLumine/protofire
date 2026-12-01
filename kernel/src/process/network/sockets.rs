//! kernel/src/process/network/sockets.rs
//!
//! Sockets: datagrams, raw packets, streams and the two accepts that park.
//!
//! One slice of `serve_network`: `None` means this family does not serve
//! the number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_sockets(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // The datagram calls that answer at once: a bind, and a send.  The
    // receive is the branch below, because it parks, a handler that cannot
    // park does not hold a number whose caller may have to wait.
    // The raw socket's three calls, in one branch because two of them are
    // words and the third is the buffer `SendRawPacket` carries.  A raw call
    // is **not** a datagram call: the descriptor names a protocol rather than
    // a port, and `SendRawPacket`'s `a2` is the destination address's width
    // where `SendToUdp`'s is the buffer's pointer.  Sharing the datagram
    // branch, which the first version of this did, served a raw send with the
    // datagram handler and printed the payload **pointer** as a byte count.
    if number == SyscallNumber::CreateRawSocket as usize
        || number == SyscallNumber::SendRawPacket as usize
    {
        let send_buffer = if number == SyscallNumber::SendRawPacket as usize {
            let buffer = call.arguments[3];
            let length = call.arguments[4];
            if !crate::address_space::user_range(buffer, length, false) {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::InvalidArgument,
                )));
            }
            // SAFETY: the range is inside the user window and not empty,
            // which `user_range` checked, and the pages behind it are mapped in
            // the calling task's own root.  The handler
            // reads the bytes.
            Some(unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) })
        } else {
            None
        };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, send_buffer);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            if number == SyscallNumber::CreateRawSocket as usize {
                arch::serial::write_str(" made a raw socket for protocol ");
                arch::serial::write_u32(call.arguments[0] as u32);
                arch::serial::write_str(" as descriptor ");
                arch::serial::write_u32(answer as u32);
            } else {
                arch::serial::write_str(" sent a raw packet of ");
                arch::serial::write_u32(answer as u32);
                arch::serial::write_str(" byte(s)\n");
            }
            arch::serial::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::BindUdp as usize || number == SyscallNumber::SendToUdp as usize {
        // `SendToUdp` carries a buffer: `a2` the bytes, `a3` their length,
        // the same shape a file write is.  `BindUdp` names no address at
        // all, and its slots are the handler's to refuse.
        //
        // `SendRawPacket` carries one too, at `a3`/`a4`, because its `a1` and
        // `a2` are the destination's address and width: a raw send names a
        // family before it names its bytes.  `CreateRawSocket` takes no buffer
        // and shares the branch only because its arguments are words.
        let send_buffer = if number == SyscallNumber::SendToUdp as usize {
            let buffer = call.arguments[2];
            let length = call.arguments[3];
            if !crate::address_space::user_range(buffer, length, false) {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::InvalidArgument,
                )));
            }
            // SAFETY: the range is inside the user window and not empty,
            // which `user_range` checked, and the pages behind it are mapped in
            // the calling task's own root.  The
            // handler reads the bytes; a copy-on-write page demoted by an
            // earlier write faults into the resolver like any other access.
            Some(unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) })
        } else {
            None
        };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, send_buffer);
        // The evidence, printed by the kernel because a program has no way to
        // print one: the port bound and the descriptor it became, or the
        // datagram's own size beside the address and port it named.
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            if number == SyscallNumber::BindUdp as usize {
                arch::serial::write_str(" bound port ");
                arch::serial::write_u32(call.arguments[0] as u32);
                arch::serial::write_str(" as descriptor ");
                arch::serial::write_u32(answer as u32);
            } else {
                arch::serial::write_str(" sent ");
                arch::serial::write_u32(call.arguments[3] as u32);
                arch::serial::write_str(" byte(s) to ");
                write_ipv4_word(call.arguments[1]);
                arch::serial::write_str(" port ");
                arch::serial::write_u32(call.arguments[4] as u32);
            }
            arch::serial::write_str("\n");
        }
        return Some(outcome);
    }

    // The receive: one datagram from a bound socket, or a park until one
    // arrives.
    //
    // The park is the pipe reader's shape, and for the same reason: between
    // this call's own check and the park, a sender on another CPU can
    // deliver, and the wake that fact sends can fire into the gap.  The
    // re-check and the park are one critical section, so the delivery has
    // exactly two orders to find, the datagram first, and this call
    // answers it here, or the task parked first, and the delivery's wake
    // ends the wait.
    //
    // Before both, the card's ring is drained: a frame the card is holding
    // is a datagram in a queue rather than a wait that answers nothing.
    if number == SyscallNumber::RecvFromUdp as usize {
        let descriptor = call.arguments[0];
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        let sender_record = call.arguments[3];
        let sender_len = call.arguments[4];
        // `a5` is the flags word, and zero is what every caller before the
        // IPv6 side passed.  A bit this build does not define is refused
        // rather than ignored: a program that asked for a shape the kernel
        // silently dropped would read the record it did not get.
        let flags = call.arguments[5];
        if syscall::validate_known_flags(flags, abi::network::RECV_FROM_UDP_KNOWN_FLAGS).is_err() {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        // The record's required size follows the flag: a caller that set it is
        // asking for the sixteen-byte sender and gets refused if it passed a
        // record that cannot hold one.
        let record_size = if flags & abi::network::NETWORK_FLAG_IPV6 != 0 {
            abi::network::UDP_SENDER6_RECORD_SIZE
        } else {
            abi::network::UDP_SENDER_RECORD_SIZE
        };
        if !crate::address_space::user_range(buffer, length, true)
            || !crate::address_space::user_range(sender_record, sender_len, true)
            || sender_len < record_size
        {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let Some(socket) = crate::syscall::udp_socket_for(descriptor, caller) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut bytes = match bounce_buffer(length, BOUNCE_MAX) {
            Ok(bytes) => bytes,
            Err(error) => return Some(CallOutcome::Return(abi::syscall::encode_error(error))),
        };
        let mut record = [0u8; abi::network::UDP_SENDER6_RECORD_SIZE];
        let sender_len = sender_len.min(record.len());
        let sender = &mut record[..sender_len];

        crate::net::pump();
        let mut answer = receive_datagram_answer(&socket, &mut bytes, sender);
        if answer.is_none() {
            answer = crate::scheduler::block_unless(frame, || {
                receive_datagram_answer(&socket, &mut bytes, sender)
            });
        }
        return Some(match answer {
            None => {
                // Parked.  Resume something else; the frame was saved at the
                // call, so a wake returns here and the call is retried, and
                // the retry drains the card before it asks its question
                // again.
                arch::serial::write_str("protofire: a program blocks on a datagram socket\n");
                if !crate::scheduler::has_selectable() {
                    crate::scheduler::idle_until_woken();
                }
                crate::scheduler::switch_without_saving(frame)
            }
            Some((status, filled)) => {
                if !abi::syscall::is_error_status(status) {
                    copy_to_user(buffer, &bytes[..status]);
                    copy_to_user(sender_record, &sender[..filled]);
                    // The sender the record now holds is the line's evidence:
                    // a receive that answered names where its datagram came
                    // from, which a caller can compare against the peer it
                    // expected.
                    let address = usize::from_le_bytes(
                        sender[..8].try_into().expect("the record's address word"),
                    );
                    let port = usize::from_le_bytes(
                        sender[8..16].try_into().expect("the record's port word"),
                    );
                    arch::serial::write_str("protofire: process ");
                    arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                    arch::serial::write_str(" received ");
                    arch::serial::write_u32(status as u32);
                    arch::serial::write_str(" byte(s) from ");
                    write_ipv4_word(address);
                    arch::serial::write_str(" port ");
                    arch::serial::write_u32(port as u32);
                    arch::serial::write_str("\n");
                }
                CallOutcome::Return(status)
            }
        });
    }

    // A receive from a raw socket: a packet whose protocol number this side
    // named, or a park until one arrives.  The shape is the datagram
    // receiver's, and the two differences are the ones the call's arguments
    // state: there is no port to report, and the sender's record is sixteen
    // bytes for an IPv6 source and four for IPv4, which the record's own
    // length tells apart.
    if number == SyscallNumber::RecvRawPacket as usize {
        let descriptor = call.arguments[0];
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        let sender_record = call.arguments[3];
        // `a4` is the record's length and also the width of the source
        // address a program expects: four for IPv4 and sixteen for IPv6.  The
        // call has no flags word of its own, so the width is stated rather
        // than flagged, and a width that names neither family is refused.
        let sender_len = call.arguments[4];
        if sender_len != 4 && sender_len != 16 {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        if !crate::address_space::user_range(buffer, length, true)
            || !crate::address_space::user_range(sender_record, sender_len, true)
        {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let Some(socket) = crate::syscall::raw_socket_for(descriptor, caller) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut bytes = match bounce_buffer(length, BOUNCE_MAX) {
            Ok(bytes) => bytes,
            Err(error) => return Some(CallOutcome::Return(abi::syscall::encode_error(error))),
        };
        let mut record = [0u8; 16];
        let sender = &mut record[..sender_len];

        // The card's ring is drained before the question is asked, the same
        // reason the datagram receive drains it: a frame the card is holding
        // is a packet in a queue rather than a wait that answers nothing.
        crate::net::pump();
        let ask = |socket: &alloc::sync::Arc<crate::net::RawSocket>,
                   destination: &mut [u8],
                   sender: &mut [u8]|
         -> Option<(usize, usize)> {
            match socket.try_recv(destination) {
                Err(error) => Some((abi::syscall::encode_error(error), 0)),
                Ok(None) => None,
                Ok(Some((source, count))) => {
                    let filled = match source {
                        net::address::Address::V4(bytes) => {
                            if sender.len() < 4 {
                                return Some((
                                    abi::syscall::encode_error(abi::Error::InvalidArgument),
                                    0,
                                ));
                            }
                            sender[..4].copy_from_slice(&bytes);
                            4
                        }
                        net::address::Address::V6(bytes) => {
                            if sender.len() < 16 {
                                return Some((
                                    abi::syscall::encode_error(abi::Error::InvalidArgument),
                                    0,
                                ));
                            }
                            sender[..16].copy_from_slice(&bytes);
                            16
                        }
                    };
                    Some((count, filled))
                }
            }
        };
        let mut answer = ask(&socket, &mut bytes, sender);
        if answer.is_none() {
            answer = crate::scheduler::block_unless(frame, || ask(&socket, &mut bytes, sender));
        }
        return Some(match answer {
            None => {
                arch::serial::write_str("protofire: a program blocks on a raw socket\n");
                if !crate::scheduler::has_selectable() {
                    crate::scheduler::idle_until_woken();
                }
                crate::scheduler::switch_without_saving(frame)
            }
            Some((status, filled)) => {
                if !abi::syscall::is_error_status(status) {
                    copy_to_user(buffer, &bytes[..status]);
                    copy_to_user(sender_record, &sender[..filled]);
                    arch::serial::write_str("protofire: process ");
                    arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                    arch::serial::write_str(" received a raw packet, ");
                    arch::serial::write_u32(status as u32);
                    arch::serial::write_str(" byte(s)\n");
                }
                CallOutcome::Return(status)
            }
        });
    }

    // The stream calls that answer at once: a listen, and a connect.  The
    // accept parks, and it is the branch below.
    if number == SyscallNumber::ListenTcp as usize || number == SyscallNumber::ConnectTcp as usize {
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            if number == SyscallNumber::ListenTcp as usize {
                arch::serial::write_str(" listening on port ");
                arch::serial::write_u32(call.arguments[0] as u32);
                arch::serial::write_str(" as descriptor ");
            } else {
                arch::serial::write_str(" connected to ");
                write_ipv4_word(call.arguments[0]);
                arch::serial::write_str(" port ");
                arch::serial::write_u32(call.arguments[1] as u32);
                arch::serial::write_str(" as stream ");
            }
            arch::serial::write_u32(answer as u32);
            arch::serial::write_str("\n");
        }
        return Some(outcome);
    }

    // The local accept: a connection from a name's queue, or a park until a
    // connect puts one there.  The handler answers `usize::MAX` for an empty
    // queue rather than parking itself, because it holds the registry's lock
    // and parking needs the scheduler; this branch is where the two meet.
    //
    // The wake is the connect's, which is a scheduler wake like the stream's,
    // and the re-check under the scheduler's lock is what closes the gap
    // between the `accept` above and the park: a connection made on another
    // CPU in that window would otherwise wake a task that had not parked yet.
    if number == SyscallNumber::AcceptLocal as usize {
        let descriptor = call.arguments[0];
        let owner = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(owner);
        let mut answer = through_registry(&mut context, None, None, None);
        if matches!(answer, CallOutcome::Return(value) if value == usize::MAX) {
            // The queue was empty.  The re-check asks the same handler again
            // under the scheduler's lock; every answer but `usize::MAX` is the
            // call's answer.
            //
            // Only the queue is asked there.  The descriptor is made after the
            // lock is down, because making one takes the registry's lock, and
            // a handler running under that one takes the scheduler's to ask
            // who owns a descriptor.
            let name = crate::syscall::local_name_for(descriptor, Some(owner));
            let retried = crate::scheduler::block_unless(frame, || {
                let name = name.as_deref()?;
                match crate::local::accept(name.as_bytes()) {
                    Ok(Some(halves)) => Some(Ok(halves)),
                    // The queue is still empty, or the name went: the first is
                    // the park's own case and the second is an error this
                    // cannot answer from inside a re-check that must decide
                    // park or not.
                    Ok(None) => None,
                    Err(error) => Some(Err(error)),
                }
            });
            answer = match retried {
                Some(Ok(halves)) => CallOutcome::Return(
                    crate::syscall::attach_local(halves, owner)
                        .unwrap_or_else(|| abi::syscall::encode_error(abi::Error::OutOfMemory)),
                ),
                Some(Err(error)) => CallOutcome::Return(abi::syscall::encode_error(error)),
                None => {
                    arch::serial::write_str(
                        "protofire: a program waits to accept a local connection\n",
                    );
                    if !crate::scheduler::has_selectable() {
                        crate::scheduler::idle_until_woken();
                    }
                    return Some(crate::scheduler::switch_without_saving(frame));
                }
            };
        }
        if let CallOutcome::Return(value) = answer
            && !abi::syscall::is_error_status(value)
        {
            arch::serial::write_str("protofire: process ");
            arch::serial::write_u32(owner);
            arch::serial::write_str(" accepted a local connection as descriptor ");
            arch::serial::write_u32(value as u32);
            arch::serial::write_str("\n");
        }
        return Some(answer);
    }

    // The accept: one stream from a listener's pending list, or a park
    // until a client's SYN opens one.  The re-check under the scheduler's
    // lock is the same one every park here makes, and the SYN that fills
    // the list is what wakes it, the demux's own wake, which fires when a
    // connection opened or bytes arrived.
    if number == SyscallNumber::AcceptTcp as usize {
        let descriptor = call.arguments[0];
        let Some(listener) = crate::syscall::tcp_listener_for(descriptor, caller) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        crate::net::pump();
        let mut answer = crate::net::tcp_accept(listener);
        if answer == Ok(None) {
            match crate::scheduler::block_unless(frame, || match crate::net::tcp_accept(listener) {
                Ok(None) => None,
                other => Some(other),
            }) {
                Some(retried) => answer = retried,
                None => {
                    arch::serial::write_str("protofire: a program waits to accept a stream\n");
                    if !crate::scheduler::has_selectable() {
                        crate::scheduler::idle_until_woken();
                    }
                    return Some(crate::scheduler::switch_without_saving(frame));
                }
            }
        }
        return Some(match answer {
            Ok(Some(stream)) => {
                let owner =
                    crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
                match crate::syscall::attach_tcp_stream(stream, owner) {
                    Some(descriptor) => {
                        arch::serial::write_str("protofire: process ");
                        arch::serial::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                        arch::serial::write_str(" accepted a stream as descriptor ");
                        arch::serial::write_u32(descriptor as u32);
                        arch::serial::write_str("\n");
                        CallOutcome::Return(descriptor)
                    }
                    None => {
                        CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotImplemented))
                    }
                }
            }
            Ok(None) => CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotFound)),
            Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
        });
    }

    None
}
