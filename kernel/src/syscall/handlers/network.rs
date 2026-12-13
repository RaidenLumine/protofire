//! kernel/src/syscall/handlers/network.rs
//!
//! The sockets: UDP, TCP, the local family, raw, options, and the card's facts.
//!
//! One family of the calls `syscall::handlers` serves.  It sees the
//! module's imports because a child module may reach its parent's items.

use super::*;

/// Bind a datagram socket to a port, and answer the descriptor.
///
/// Arguments: the port, then five reserved slots that must be zero.  Answers
/// the descriptor, which the datagram calls carry back.  Port zero is
/// refused: it is the wire's "any port", and this stack has no port
/// allocator to answer it with, a caller that wants a port names one.  A
/// port another socket holds answers `AlreadyExists`, which is the wire's
/// own rule that a bound port has one owner.
pub fn bind_udp(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let port = arguments.context.arg(0);
    validate_zeroed_args(arguments.context, 1)?;
    if port == 0 || port > u16::MAX as usize {
        return Err(Error::InvalidArgument);
    }
    let owner = arguments
        .context
        .caller_pid
        .unwrap_or(crate::programs::BOOT_PROCESS);
    let socket = crate::net::bind_udp(port as u16)?;
    let descriptor = table.insert_udp_socket(socket, owner)?;
    Ok(Dispatch::complete(descriptor))
}

/// Send one datagram from a bound socket to an address and a port.
///
/// Arguments: the descriptor; the destination's address, packed by the
/// ABI's own [`abi::network::pack_address`]; the buffer; its length; the
/// destination's port; one reserved slot that must be zero.  Answers the
/// bytes accepted, which is all a datagram send ever promises.  A datagram
/// for this machine is delivered through the demux rather than the card,
/// which is what loopback is.
///
/// The source port is the socket's own bound port, which is what makes the
/// sender an answerable peer: the datagram's header names a port the wire
/// can send an error back to.
pub fn send_to_udp(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let descriptor = arguments.context.arg(0);
    let destination = arguments.context.arg(1);
    let destination_port = arguments.context.arg(4);
    // The flags word is `a5`, and zero is what every caller before the IPv6
    // side passed: `validate_known_flags` refuses a bit this build does not
    // define, so a program cannot ask for a shape the kernel would silently
    // ignore.
    let flags = arguments.context.arg(5);
    validate_known_flags(flags, network_abi::SEND_TO_UDP_KNOWN_FLAGS)?;
    if destination_port == 0 || destination_port > u16::MAX as usize {
        return Err(Error::InvalidArgument);
    }
    let destination = if flags & network_abi::NETWORK_FLAG_IPV6 != 0 {
        // `a1` is a pointer to sixteen bytes in the caller's memory, and the
        // address is read before anything is built: a refused pointer costs
        // no frame.
        net::address::Address::V6(read_user_address6(destination)?)
    } else {
        if destination > u32::MAX as usize {
            return Err(Error::InvalidArgument);
        }
        net::address::Address::V4(network_abi::unpack_address(destination))
    };
    let buffer = arguments.buffer.as_deref().ok_or(Error::InvalidArgument)?;
    if buffer.len() > crate::net::MAX_DATAGRAM_BYTES {
        return Err(Error::InvalidArgument);
    }
    let socket = table
        .udp_socket(descriptor, arguments.context.caller_pid)
        .ok_or(Error::InvalidArgument)?;

    crate::net::send_datagram(destination, destination_port as u16, socket.port(), buffer)?;
    Ok(Dispatch::complete(buffer.len()))
}

/// Read a sixteen-byte IPv6 address from the caller's memory.
///
/// The window is checked here rather than by the caller, because this is where
/// the number stops being a number: `a1` is an address only when the flag says
/// it is one, and the two cases are one branch apart.
///
/// A pointer outside the user window, a length the window cannot hold, or a
/// page the calling task has not mapped is [`Error::InvalidArgument`], the
/// ABI's own refusal, and not a fault.  The mapping is the check this function
/// exists for: the window test alone admitted any number in a gigabyte, and the
/// copy below then faulted with the kernel's own privilege.
///
/// A host build compiles this, because the four handlers that call it are
/// ordinary code that happens to take a pointer; there `user_range` answers the
/// window's question and the walk is the target's.
pub(super) fn read_user_address6(pointer: usize) -> Result<[u8; 16]> {
    if !crate::address_space::user_range(pointer, 16, false) {
        return Err(Error::InvalidArgument);
    }
    // SAFETY: the range is inside the user window and mapped in the calling
    // task's own root, which `user_range` checked.  Sixteen bytes are read and
    // nothing past them.
    let bytes = unsafe { core::slice::from_raw_parts(pointer as *const u8, 16) };
    let mut address = [0_u8; 16];
    address.copy_from_slice(bytes);
    Ok(address)
}

/// Open a listening port, and answer the descriptor an accept is called on.
///
/// Arguments: the port, then five reserved slots that must be zero.  Port
/// zero is refused, for the reason a datagram bind refuses it, and a port
/// another listener holds answers `AlreadyExists`, a listening port has
/// one owner, whatever number of processes hold its descriptor.
pub fn listen_tcp(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let port = arguments.context.arg(0);
    validate_zeroed_args(arguments.context, 1)?;
    if port == 0 || port > u16::MAX as usize {
        return Err(Error::InvalidArgument);
    }
    let listener = crate::net::tcp_listen(port as u16)?;
    let owner = arguments
        .context
        .caller_pid
        .unwrap_or(crate::programs::BOOT_PROCESS);
    let descriptor = table.insert_tcp_listener(listener, owner)?;
    Ok(Dispatch::complete(descriptor))
}

/// Open a stream to an address and a port, and answer the descriptor the
/// stream is read and written through.
///
/// Arguments: the destination's address, packed by the ABI's own
/// [`abi::network::pack_address`]; the destination's port; then four
/// reserved slots that must be zero.  The handshake runs inside the call
/// a connect that answered before the stream was open would be a stream
/// whose first write raced its own handshake, and a destination that is
/// not this machine answers `Unsupported`, because a handshake that waits
/// on the wire is a wait this build does not make a call do.
pub fn connect_tcp(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let destination = arguments.context.arg(0);
    let port = arguments.context.arg(1);
    let flags = arguments.context.arg(2);
    validate_known_flags(flags, network_abi::CONNECT_TCP_KNOWN_FLAGS)?;
    validate_zeroed_args(arguments.context, 3)?;
    if port == 0 || port > u16::MAX as usize {
        return Err(Error::InvalidArgument);
    }
    let destination = if flags & network_abi::NETWORK_FLAG_IPV6 != 0 {
        net::address::Address::V6(read_user_address6(destination)?)
    } else {
        if destination > u32::MAX as usize {
            return Err(Error::InvalidArgument);
        }
        net::address::Address::V4(abi::network::unpack_address(destination))
    };
    let stream = crate::net::tcp_connect(destination, port as u16)?;
    let owner = arguments
        .context
        .caller_pid
        .unwrap_or(crate::programs::BOOT_PROCESS);
    let descriptor = table.insert_tcp_stream(stream, owner)?;
    Ok(Dispatch::complete(descriptor))
}

/// What the network is, on this machine.
///
/// Arguments: the record, its length, then four reserved slots that must be
/// zero.  Answers zero, with the record filled.
///
/// The record is filled from the interface the boot installed, not from
/// constants: a boot whose card never came up installed nothing, and that is
/// the one case this call answers `NotFound` for, a record implies
/// addresses, and a machine with no card has none.  One interface, one
/// address, one gateway is the whole of what this build answers, which is
/// the whole of the routing its wire has.
pub fn network_status(
    _table: &mut SyscallTable,
    arguments: &mut Arguments<'_>,
) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 2)?;

    let buffer = arguments
        .buffer
        .as_deref_mut()
        .ok_or(Error::InvalidArgument)?;
    if buffer.len() < network_abi::NETWORK_STATUS_SIZE {
        return Err(Error::InvalidArgument);
    }

    let record = crate::net::status().ok_or(Error::NotFound)?;
    write_network_status(buffer, &record);
    Ok(Dispatch::complete(0))
}

/// Report the interface's IPv6 side.
///
/// Arguments: the buffer, then two reserved slots that must be zero, the
/// same shape `NetworkStatus` takes, because a program reads the two the same
/// way.  The record is [`abi::network::Ipv6StatusRecord`]'s and the offsets
/// are that crate's, written field by field: the struct is `repr(C)` and a
/// program reads it at the addresses the offsets name, so a writer that
/// assumed a layout would be writing into the wrong bytes on a machine whose
/// compiler disagreed.
pub fn ipv6_status(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 2)?;

    let buffer = arguments
        .buffer
        .as_deref_mut()
        .ok_or(Error::InvalidArgument)?;
    if buffer.len() < abi::network::IPV6_STATUS_SIZE {
        return Err(Error::InvalidArgument);
    }

    let record = crate::net::ipv6_status().ok_or(Error::NotFound)?;
    buffer[0..8].copy_from_slice(&record.state.to_le_bytes());
    buffer[8..16].copy_from_slice(&record.has_global.to_le_bytes());
    buffer[16..24].copy_from_slice(&record.neighbours.to_le_bytes());
    buffer[abi::network::IPV6_STATUS_LINK_LOCAL_OFFSET
        ..abi::network::IPV6_STATUS_LINK_LOCAL_OFFSET + 16]
        .copy_from_slice(&record.link_local);
    buffer[abi::network::IPV6_STATUS_GLOBAL_OFFSET..abi::network::IPV6_STATUS_GLOBAL_OFFSET + 16]
        .copy_from_slice(&record.global);
    Ok(Dispatch::complete(0))
}

/// Report this machine's name.
///
/// Arguments: a buffer and its length.  The answer is the length written, which
/// may be zero: a machine that was never named has no name and not a failure,
/// and a program that treated the two the same would refuse to start on a
/// machine nobody had named.
pub fn get_host_name(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 2)?;
    let buffer = arguments
        .buffer
        .as_deref_mut()
        .ok_or(Error::InvalidArgument)?;
    let written = crate::net::host_name(buffer)?;
    Ok(Dispatch::complete(written))
}

/// Set this machine's name.
///
/// Arguments: the name and its length.  The name is copied, and one that
/// carries a byte a program would not print is refused: a name is text a
/// program will show, and a control character in it is that program's output
/// being rewritten by the name it set.
pub fn set_host_name(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 2)?;
    let name = arguments.path.ok_or(Error::InvalidArgument)?;
    crate::net::set_host_name(name.as_bytes())?;
    Ok(Dispatch::complete(0))
}

/// Resolve a name to an IPv4 address.
///
/// Arguments: the name and its length, and the answer is the address packed
/// into one word in network order, which is the shape this call has always
/// answered with.  The lookup itself is [`crate::net::resolve`], which the
/// boot's own probe already runs against a real server.
///
/// A machine's resolution is a socket, a clock and a retry schedule, and a host
/// build has none of the three, which is why this handler carries the same gate
/// the function it calls does.
#[cfg(target_os = "none")]
pub fn resolve_hostname(
    _table: &mut SyscallTable,
    arguments: &mut Arguments<'_>,
) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 2)?;
    let name = arguments.path.ok_or(Error::InvalidArgument)?;
    let address = crate::net::resolve(name, net::dns::TYPE_A).ok_or(Error::NotFound)?;
    match address {
        net::address::Address::V4(bytes) => {
            Ok(Dispatch::complete(u32::from_be_bytes(bytes) as usize))
        }
        // The lookup asked for an A record, so a six-byte answer is a
        // resolver that answered a question it was not asked.
        net::address::Address::V6(_) => Err(Error::Unsupported),
    }
}

/// Report where one of a socket's ends is.
///
/// Arguments: the descriptor, a buffer and its length, which is the shape
/// `GetSockName` and `GetPeerName` share.  The answer is the record's size,
/// which is what a caller needs to know how much of its buffer was written.
fn socket_end(
    table: &mut SyscallTable,
    arguments: &mut Arguments<'_>,
    end: crate::net::SocketEnd,
) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 3)?;
    let descriptor = arguments.context.args[0];
    let buffer = arguments
        .buffer
        .as_deref_mut()
        .ok_or(Error::InvalidArgument)?;
    if buffer.len() < abi::network::SOCKADDR_IN_SIZE {
        return Err(Error::InvalidArgument);
    }
    let caller = arguments.context.caller_pid;
    // A stream and a datagram socket answer differently: a stream's own port
    // is the one it listens on or connected from, and its peer's is the far
    // end; a datagram socket has an own port and no peer.
    //
    // The lookup goes through the table the dispatcher handed in, and **not**
    // through the free functions beside it: those take the registry's lock,
    // and `serve` is already holding it for the length of this call.  A
    // handler that reached for `tcp_stream_for` would take one lock twice in
    // one thread, which is a hang rather than a second read, and the symptom
    // was a boot that stopped between two lines with nothing refused.
    let (port, peer) = if let Some(id) = table.tcp_stream(descriptor, caller) {
        let ends = crate::net::stream_ends(id).ok_or(Error::InvalidArgument)?;
        (ends.0, Some(ends.1))
    } else if let Some(socket) = table.udp_socket(descriptor, caller) {
        (socket.port(), None)
    } else {
        return Err(Error::InvalidArgument);
    };
    let record = crate::net::socket_address(port, peer, end)?;
    // Written byte by byte at the ABI's offsets, because the struct is
    // `repr(C)` and a program reads it at those addresses: a writer that
    // copied the struct would depend on this build's layout matching the one
    // the program was compiled against.
    buffer[abi::network::SOCKADDR_IN_FAMILY_OFFSET..abi::network::SOCKADDR_IN_FAMILY_OFFSET + 2]
        .copy_from_slice(&record.family.to_ne_bytes());
    buffer[abi::network::SOCKADDR_IN_PORT_OFFSET..abi::network::SOCKADDR_IN_PORT_OFFSET + 2]
        .copy_from_slice(&record.port);
    buffer[abi::network::SOCKADDR_IN_ADDRESS_OFFSET..abi::network::SOCKADDR_IN_ADDRESS_OFFSET + 4]
        .copy_from_slice(&record.address);
    buffer[12..abi::network::SOCKADDR_IN_SIZE].fill(0);
    Ok(Dispatch::complete(abi::network::SOCKADDR_IN_SIZE))
}

/// Report the address this machine's end of a socket answers on.
pub fn get_sock_name(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    socket_end(table, arguments, crate::net::SocketEnd::Local)
}

/// Report the address a socket's peer is.
pub fn get_peer_name(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    socket_end(table, arguments, crate::net::SocketEnd::Peer)
}

/// Bind a name, and answer the descriptor an accept is called on.
///
/// Arguments: the name and its length.  The name is **bytes** and not a path:
/// nothing resolves it through a namespace, and a filesystem may hold a file of
/// the same name, which is what makes this a local socket rather than a file a
/// program would have to create and clean up.
///
/// The descriptor holds the name so its owner's exit releases it.  A name whose
/// listener died without that release could not be bound again until the boot
/// ended.
pub fn bind_local(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 2)?;
    let name = arguments.path.ok_or(Error::InvalidArgument)?;
    let owner = arguments
        .context
        .caller_pid
        .unwrap_or(crate::programs::BOOT_PROCESS);
    crate::local::bind(name.as_bytes())?;
    let descriptor = table.insert_local_listener(alloc::string::String::from(name), owner)?;
    Ok(Dispatch::complete(descriptor))
}

/// Connect to a bound name, and answer the descriptor the connection is read
/// and written through.
///
/// Arguments: the name and its length.  The two pipes are made here, and the
/// halves the descriptor holds are the client's: what it writes goes to the
/// server and what the server writes comes back to it.
pub fn connect_local(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 2)?;
    let name = arguments.path.ok_or(Error::InvalidArgument)?;
    let owner = arguments
        .context
        .caller_pid
        .unwrap_or(crate::programs::BOOT_PROCESS);
    let halves = crate::local::connect(name.as_bytes())?;
    let descriptor = table.insert_local(halves, owner)?;
    // The connection is what a parked accept was waiting for, and this call
    // **says so** rather than waking: the dispatcher holds the registry's lock
    // for the length of this function, and the scheduler's lock is one a
    // parked task holds while it re-checks the queue.  Taking both here would
    // be a deadlock, and the two CPUs can take them in opposite orders, which
    // is worse: it is a deadlock that happens once in seven boots.
    //
    // The caller of `serve` wakes after the lock is released, and
    // `Dispatch::completing` is the flag that tells it to.
    Ok(Dispatch::completing(descriptor))
}

/// Take a waiting connection on a listener, if there is one.
///
/// The answer `usize::MAX` is the trap path's signal that nothing waits: a
/// handler cannot park, for the reason `kernel/src/syscall/mod.rs` gives, so
/// the branch in `process.rs` asks this once and then parks on its own.  Every
/// other answer is a descriptor or an error.
pub fn accept_local(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 1)?;
    let descriptor = arguments.context.arg(0);
    let caller = arguments.context.caller_pid;
    let name = table
        .local_name(descriptor, caller)
        .ok_or(Error::InvalidArgument)?;
    let owner = arguments
        .context
        .caller_pid
        .unwrap_or(crate::programs::BOOT_PROCESS);
    match crate::local::accept(name.as_bytes())? {
        Some(halves) => {
            let accepted = table.insert_local(halves, owner)?;
            Ok(Dispatch::complete(accepted))
        }
        None => Ok(Dispatch::complete(usize::MAX)),
    }
}

/// Create a raw socket bound to an IP protocol number, answering its
/// descriptor.
///
/// Arguments: the protocol number, then five reserved slots that must be zero.
/// Protocol zero is refused: it is the IP header's "no protocol", and a socket
/// bound to it would receive every packet this machine accepts.  A number past
/// a byte is refused too, because the field it goes into is one byte.
///
/// This is a privileged interface on every system that has one, and nothing
/// checks what the bytes say: a raw send composes an IP header with this
/// machine's own source address and the program's payload.  That is the whole
/// reason the call exists, and the MAC policy is where a boot would gate it.
/// This boot's policy does not, and it says so rather than claiming a check
/// that does not run.
pub fn create_raw_socket(
    table: &mut SyscallTable,
    arguments: &mut Arguments<'_>,
) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 2)?;
    let protocol = arguments.context.arg(0);
    if protocol == 0 || protocol > u8::MAX as usize {
        return Err(Error::InvalidArgument);
    }
    let owner = arguments
        .context
        .caller_pid
        .unwrap_or(crate::programs::BOOT_PROCESS);
    let socket = crate::net::create_raw_socket(protocol as u8)?;
    let descriptor = table.insert_raw(socket, owner)?;
    Ok(Dispatch::complete(descriptor))
}

/// Send one raw packet: the protocol's payload, with the header written here.
///
/// Arguments: the descriptor, the destination address packed by the ABI's own
/// [`abi::network::pack_address`], the destination's length (four or sixteen),
/// the payload, its length, and the flags word.  Answers the bytes sent.
///
/// `a2` is the destination's length and not a second buffer: the ABI's shape
/// has the address's width spelled out because a raw send takes either family,
/// and the flags carry the IPv6 bit the datagram calls already use.  A width
/// that names neither family is refused rather than guessed.
pub fn send_raw_packet(
    table: &mut SyscallTable,
    arguments: &mut Arguments<'_>,
) -> Result<Dispatch> {
    let descriptor = arguments.context.arg(0);
    let destination = arguments.context.arg(1);
    let destination_len = arguments.context.arg(2);
    let flags = arguments.context.arg(5);
    validate_known_flags(flags, network_abi::SEND_TO_UDP_KNOWN_FLAGS)?;
    let payload = arguments.buffer.as_deref().ok_or(Error::InvalidArgument)?;
    if payload.is_empty() || payload.len() > crate::net::MAX_DATAGRAM_BYTES {
        return Err(Error::InvalidArgument);
    }
    let socket = table
        .raw_socket(descriptor, arguments.context.caller_pid)
        .ok_or(Error::InvalidArgument)?;
    let destination = match destination_len {
        4 => {
            if destination > u32::MAX as usize {
                return Err(Error::InvalidArgument);
            }
            net::address::Address::V4(network_abi::unpack_address(destination))
        }
        // A sixteen-byte address arrives as a pointer, the same shape the
        // datagram and stream calls take for theirs.
        16 => net::address::Address::V6(read_user_address6(destination)?),
        _ => return Err(Error::InvalidArgument),
    };
    let sent = crate::net::send_raw_packet(socket.protocol(), destination, payload)?;
    Ok(Dispatch::complete(sent))
}

/// The socket a descriptor names, whichever kind it is, as the thing that
/// holds options.
///
/// Both kinds carry a [`net::options::Options`], and the calls that read and
/// write one do not care which kind they reached: `SO_RCVBUF` on a datagram
/// socket is a number it keeps and this stack does not act on, and the same
/// number on a stream is the window it advertises.  The refusal for an option
/// the stack does not serve is the options' own, so a socket of either kind
/// answers it the same way.
enum OptionHolder {
    /// A datagram socket, which holds its options behind its own lock.
    Datagram(Arc<crate::net::UdpSocket>),
    /// A stream, whose options are the connection's.
    Stream(usize),
}

/// Set one option on the socket a descriptor names.
///
/// Arguments: the descriptor, the level, the option's name, the value and its
/// length, then one reserved slot that must be zero.  Answers zero: a setter
/// has nothing to report but success, and the width is the caller's to have
/// stated, not a number it needs back.
///
/// The value is validated before the socket is looked up, so a call with a bad
/// pointer costs no table walk.  A value wider than
/// [`network_abi::SOCK_OPT_MAX`] is refused for the same reason: every option
/// this stack serves is one word, and a caller passing a struct is a caller
/// expecting an option this build does not have.
pub fn set_sock_opt(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 5)?;
    let descriptor = arguments.context.arg(0);
    let level = arguments.context.arg(1) as u32;
    let name = arguments.context.arg(2) as u32;
    let value = arguments.buffer.as_deref().ok_or(Error::InvalidArgument)?;
    if value.is_empty() || value.len() > network_abi::SOCK_OPT_MAX {
        return Err(Error::InvalidArgument);
    }
    let caller = arguments.context.caller_pid;
    match holder(table, descriptor, caller)? {
        OptionHolder::Datagram(socket) => socket.set_option(level, name, value)?,
        OptionHolder::Stream(id) => crate::net::set_stream_option(id, level, name, value)?,
    }
    Ok(Dispatch::complete(0))
}

/// Read one option from the socket a descriptor names.
///
/// Arguments: the descriptor, the level, the option's name, the buffer and its
/// length, then one reserved slot that must be zero.  Answers the bytes
/// written, which is one for a flag and a word for a size.
pub fn get_sock_opt(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 5)?;
    let descriptor = arguments.context.arg(0);
    let level = arguments.context.arg(1) as u32;
    let name = arguments.context.arg(2) as u32;
    let caller = arguments.context.caller_pid;
    let holder = holder(table, descriptor, caller)?;
    let buffer = arguments
        .buffer
        .as_deref_mut()
        .ok_or(Error::InvalidArgument)?;
    if buffer.is_empty() || buffer.len() > network_abi::SOCK_OPT_MAX {
        return Err(Error::InvalidArgument);
    }
    let written = match holder {
        OptionHolder::Datagram(socket) => socket.get_option(level, name, buffer)?,
        OptionHolder::Stream(id) => crate::net::stream_option(id, level, name, buffer)?,
    };
    Ok(Dispatch::complete(written))
}

/// The socket a descriptor names, or the error that says why there is none.
///
/// A descriptor that names a file or a pipe is `InvalidArgument` and not
/// `Unsupported`: a socket option call on something that is not a socket is a
/// caller's mistake about the descriptor, and `Unsupported` would say the
/// machine does not do options, which it does.
fn holder(
    table: &mut SyscallTable,
    descriptor: usize,
    caller: Option<u32>,
) -> Result<OptionHolder> {
    if let Some(id) = table.tcp_stream(descriptor, caller) {
        return Ok(OptionHolder::Stream(id));
    }
    if let Some(socket) = table.udp_socket(descriptor, caller) {
        return Ok(OptionHolder::Datagram(socket));
    }
    Err(Error::InvalidArgument)
}

/// Write a `NetworkStatus` record at the start of a validated buffer: the
/// state word, then the fourteen address bytes the record packed.
fn write_network_status(buffer: &mut [u8], record: &network_abi::NetworkStatusRecord) {
    buffer[0..8].copy_from_slice(&record.state.to_le_bytes());
    buffer[8..8 + network_abi::NETWORK_ADDRESSES_BYTES].copy_from_slice(&record.addresses);
}
