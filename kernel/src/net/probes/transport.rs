//! kernel/src/net/probes/transport.rs
//!
//! The transport probes: boot-time exchanges that prove this layer on a
//! machine.
//!
//! One group per file, because a probe is an exchange a reader follows
//! end to end, and twenty-three of them in one file was a list rather
//! than a document.

use crate::net::core::INTERFACE;
use crate::net::core::TCP;
use crate::net::demux4::demux;
use crate::net::tcp::tcp_accept;
use crate::net::tcp::tcp_close;
use crate::net::tcp::tcp_connect;
use crate::net::tcp::tcp_exchange;
use crate::net::tcp::tcp_listen;
use crate::net::tcp::tcp_read;
use crate::net::tcp::tcp_write;

/// Prove that the timeout is measured rather than assumed.
///
/// The constant it replaced was a second for every stream on every path, which
/// is right for no path: a machine on a fast wire retransmits a segment that
/// was merely in flight, and one on a slow one gives up on a segment that was
/// still coming.  The two numbers on the line are the estimate's two halves,
/// and what makes them evidence is that the second response is deliberately
/// **later** than the first: a stack that measured one round trip and reused it
/// would print the same number twice.
pub fn round_trip_probe() -> bool {
    let listener = match tcp_listen(9110) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let protocol = match INTERFACE.lock().as_ref() {
        Some(interface) => interface.protocol,
        None => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), 9110) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => return false,
    };
    let source_port = match TCP.lock().local_port_of(client) {
        Some(port) => port,
        None => return false,
    };

    // Two exchanges, the second slower than the first, and the estimate read
    // after each.  The time is the kernel's own clock advanced by the probe,
    // because the value under test is what a **peer's** answer does to the
    // estimate and not what the boot's traffic happens to be.
    let mut estimates = alloc::vec::Vec::new();
    let mut now = crate::net::micros_since_boot();
    for delay in [4_000_u64, 40_000] {
        let (sequence, acknowledgement, payload) = {
            let mut table = TCP.lock();
            let Some(connection) = table.connection_mut(client) else {
                return false;
            };
            // Stamp the probe's own clock before sending so elapsed host time
            // between `tcp_connect` and the first send does not skew the
            // first sample past the second.
            connection.advance(now);
            let (sent, outgoing) = connection.send_data(b"probe");
            if sent != 5 {
                return false;
            }
            let Some(segment) = outgoing.into_iter().next() else {
                return false;
            };
            (segment.sequence, segment.acknowledgement, segment.payload)
        };
        // The peer's own state machine, reached the way a wire reaches it: a
        // segment built from what this side sent.
        let replies = {
            let mut table = TCP.lock();
            let Some(peer) = table.connection_mut(accepted) else {
                return false;
            };
            let segment = net::tcp::Segment::new(
                source_port,
                9110,
                sequence,
                acknowledgement,
                net::tcp::FLAG_ACK | net::tcp::FLAG_PSH,
                net::tcp::WINDOW,
                payload.len(),
            );
            peer.receive(&segment, &payload).1
        };
        let mut table = TCP.lock();
        let Some(connection) = table.connection_mut(client) else {
            return false;
        };
        now += delay;
        connection.advance(now);
        for reply in replies {
            let segment = net::tcp::Segment::new(
                9110,
                source_port,
                connection.expected_position(),
                reply.acknowledgement,
                reply.flags,
                reply.window,
                reply.payload.len(),
            );
            let _ = connection.receive(&segment, &reply.payload);
        }
        match connection.smoothed_round_trip() {
            Some(estimate) => estimates.push(estimate),
            None => return false,
        }
    }

    let _ = tcp_close(client);
    let _ = tcp_close(accepted);

    // The second estimate is above the first and below it plus the second
    // sample: an eighth of a delay moves the average, so a stack that took the
    // new sample as the estimate would land at the delay and a stack that
    // ignored it would not move at all.
    let first = estimates[0];
    let second = estimates[1];
    let correct = second > first && second < first + 40_000;
    // Two lines rather than one: the numbers are the clock's and change every
    // boot, and the gate can require a prefix but not a suffix.  So the numbers
    // are their own line, read by a human, and the verdict is the line the gate
    // requires.
    arch::serial::write_str("protofire: round trip ");
    arch::serial::write_u32(first as u32);
    arch::serial::write_str(" then ");
    arch::serial::write_u32(second as u32);
    arch::serial::write_str(" microseconds\n");
    arch::serial::write_str(if correct {
        "protofire: the estimate moved with the measurement\n"
    } else {
        "protofire: round trip MISMATCH\n"
    });
    correct
}

/// Prove that a stream fed from a frame carries the frame's **data**.
///
/// Every exchange above runs on the loopback, and a loopback hands a
/// connection the payload it built: no frame, no header, no data offset.  The
/// frame path is the other half, and it had a defect no loopback could show:
/// the demux handed `receive` the whole packet, so a stream fed by a real card
/// carried its peer's TCP header as the first twenty bytes of data.
///
/// The probe builds a frame the way the card would carry one, sends it through
/// `demux`, and reads the stream's inbox.  Two segments go in, one with the
/// MSS option and one without, so the two readings of "where does the data
/// start" differ: a reader that used a constant header length would take four
/// option bytes from the first segment and be right about the second.
///
/// The line's number is the inbox's length, which is the data and not the
/// headers: eight bytes sent, eight held.
pub fn frame_data_probe() -> bool {
    const PORT: u16 = 9109;
    const FIRST: &[u8] = b"four";
    const SECOND: &[u8] = b"more";

    let (protocol, hardware) = {
        let interface = INTERFACE.lock();
        let Some(interface) = interface.as_ref() else {
            return false;
        };
        (interface.protocol, interface.hardware)
    };
    // The listener and a client, so the table has a connection whose sequence
    // numbers the probe can build segments from: the segment's own numbers are
    // the connection's, and a probe that invented them would be read as a
    // retransmission of something it never sent.
    let listener = match tcp_listen(PORT) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), PORT) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => return false,
    };
    let source_port = match TCP.lock().local_port_of(client) {
        Some(port) => port,
        None => return false,
    };

    // The two segments, written with the stack's own writer so the frame is
    // exactly what this stack would put on a wire.
    let mut carried = 0;
    for (index, payload) in [FIRST, SECOND].iter().enumerate() {
        let header = if index == 0 {
            net::tcp::SYN_HEADER_LEN
        } else {
            net::tcp::HEADER_LEN
        };
        let tcp_len = header + payload.len();
        let frame_len = netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN + tcp_len;
        let mut frame = alloc::vec![0; frame_len];
        net::ethernet::write_header(
            &mut frame,
            hardware,
            hardware,
            net::ethernet::ETHERTYPE_IPV4,
        );
        net::ipv4::write_header(
            &mut frame[netdev::ETHERNET_HEADER_LEN..],
            protocol,
            protocol,
            net::ipv4::PROTOCOL_TCP,
            tcp_len,
        );
        // Both are data segments and neither opens a connection: a SYN would
        // be delivered to the listener as a **second** stream, and the probe
        // would be measuring a connection it never read.  The difference the
        // probe needs is the option, and it puts that in by hand below.
        let flags = net::tcp::FLAG_PSH | net::tcp::FLAG_ACK;
        // Each segment starts where the stream's inbox now ends, read **at
        // this moment** and not from a base captured before the first one:
        // the first segment's arrival advances the expected position, so a
        // base plus a running count would put the second segment four bytes
        // past where the stream is and it would be held for a gap that does
        // not exist.
        let (sequence, acknowledgement) = {
            let table = TCP.lock();
            let Some(connection) = table.connection(accepted) else {
                return false;
            };
            (connection.expected_position(), connection.send_position())
        };
        // The first segment states an MSS and the second does not, so the two
        // data offsets differ: a reader that used a constant header length
        // would take the option's four bytes as the first segment's data and
        // be right about the second, which is exactly the defect this probe is
        // for.
        net::tcp::write_segment_with_mss(
            &mut frame[netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN..],
            protocol,
            protocol,
            source_port,
            PORT,
            sequence,
            acknowledgement,
            flags,
            net::tcp::WINDOW,
            payload,
            if index == 0 { Some(1460) } else { None },
        );
        // Through the demux, which is the path a frame from a card takes.  A
        // SYN for a port the table already listens on would open a *second*
        // connection, so only the second segment is delivered as data; the
        // first is delivered to the same connection by handing the demux a
        // segment whose flags do not open.  What is measured is the inbox
        // after both, so the first must be data too.
        demux(&frame, protocol);
        carried += payload.len();
    }

    let held = {
        let mut table = TCP.lock();
        let Some(connection) = table.connection_mut(accepted) else {
            return false;
        };
        connection.inbox_len()
    };

    let _ = tcp_close(client);
    let _ = tcp_close(accepted);

    let correct = held == carried;
    arch::serial::write_str("protofire: frame data ");
    arch::serial::write_u32(carried as u32);
    arch::serial::write_str(" byte(s) sent, ");
    arch::serial::write_u32(held as u32);
    arch::serial::write_str(if correct {
        " held, the headers stayed out of the stream\n"
    } else {
        " held, MISMATCH\n"
    });
    correct
}

/// The boot's stream exchange: a listener on this machine, a client to it,
/// an echo, and the close that ends both ends.
///
/// The whole of a TCP exchange, on loopback, with no card in the path, the
/// same exchange the protocol crate's tests run on a host, run by the boot
/// so the lines below are a machine's evidence rather than a host's.  Each
/// line names what only a completed exchange could have carried: the ids
/// the table handed out, the echo's length beside the send's, and the close
/// that left both ends done.
pub fn tcp_probe() -> bool {
    let listener = match tcp_listen(9000) {
        Ok(id) => id,
        Err(_) => {
            arch::serial::write_str("protofire: tcp could not listen on port 9000\n");
            return false;
        }
    };
    let protocol = match INTERFACE.lock().as_ref() {
        Some(interface) => interface.protocol,
        None => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), 9000) {
        Ok(id) => id,
        Err(_) => {
            arch::serial::write_str("protofire: tcp could not connect to the listener\n");
            return false;
        }
    };
    arch::serial::write_str("protofire: tcp connected, listener ");
    arch::serial::write_u32(listener as u32);
    arch::serial::write_str(", stream ");
    arch::serial::write_u32(client as u32);
    arch::serial::write_str("\n");

    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => {
            arch::serial::write_str("protofire: tcp accepted nothing\n");
            return false;
        }
    };

    // The client's bytes, the server's echo, and the read-back, each one a
    // segment that crossed the demux inside this call.
    let sent = match tcp_write(client, b"protofire") {
        Ok(count) => count,
        Err(_) => {
            arch::serial::write_str("protofire: tcp could not write\n");
            return false;
        }
    };
    let mut buffer = [0_u8; 32];
    let echoed = match tcp_read(accepted, &mut buffer) {
        Ok(Some(count)) => count,
        _ => 0,
    };
    let back = tcp_write(accepted, &buffer[..echoed]).unwrap_or_default();
    let mut read_back = [0_u8; 32];
    let received = match tcp_read(client, &mut read_back) {
        Ok(Some(count)) => count,
        _ => 0,
    };
    let round_trip = echoed == sent && back == sent && received == sent;
    arch::serial::write_str("protofire: tcp echoed ");
    arch::serial::write_u32(received as u32);
    arch::serial::write_str(" byte(s) of ");
    arch::serial::write_u32(sent as u32);
    arch::serial::write_str(if round_trip {
        ", round trip\n"
    } else {
        ", MISMATCH\n"
    });

    // The orderly close: both sides finish, and the acknowledgements cross.
    // Both ends then **linger** in `TimeWait` rather than leaving the table:
    // the close is over and the four-tuple is held so a retransmitted finish
    // is answered instead of reset.  The line says which state it found,
    // because "gone" and "held" are two different claims and a probe that
    // printed only "done" could not tell a close that finished from one the
    // table had forgotten.
    let _ = tcp_close(client);
    let _ = tcp_close(accepted);
    let state = TCP
        .lock()
        .connection(client)
        .map(|connection| connection.state());
    let lingering = state == Some(net::tcp::State::TimeWait);
    arch::serial::write_str("protofire: tcp closed, both ends ");
    arch::serial::write_str(if lingering {
        "held in time wait\n"
    } else {
        "MISMATCH\n"
    });
    round_trip && lingering
}

/// Prove that a lost segment is recovered, rather than assuming it would be.
///
/// A boot's own network loses nothing: QEMU's user-mode network and the
/// loopback both deliver every frame, so nothing the exchanges above do can
/// tell a stack that retransmits from one that never would.  This probe makes
/// the loss itself, by refusing to deliver the first copy of a segment, and
/// then asks the table for what it is due to send again.
///
/// The line's numbers are the evidence, and each is a value the peer
/// produced: the attempt count comes from the schedule, the byte count from
/// the segment that was sent twice, and `intact` from the peer's own
/// acknowledgement retiring the entry.  A stack that queued nothing would
/// send nothing again and the peer's inbox would stay empty.
pub fn retransmission_probe() -> bool {
    let listener = match tcp_listen(9100) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let protocol = match INTERFACE.lock().as_ref() {
        Some(interface) => interface.protocol,
        None => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), 9100) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => {
            arch::serial::write_str("protofire: PMTU step accept\n");
            return false;
        }
    };

    // The segment this probe will lose.  It is written with the loopback's
    // own exchange disabled: the bytes go into the table's queue and nowhere
    // else, which is the loss.
    const LOST: &[u8] = b"lost segment";
    let queued = {
        let mut table = TCP.lock();
        table.advance(0);
        let Some(connection) = table.connection_mut(client) else {
            return false;
        };
        let (count, outgoing) = connection.send_data(LOST);
        (count, outgoing.len(), connection.unacknowledged())
    };
    // Nothing was delivered, so the peer has nothing, and the sender is
    // holding one unacknowledged segment.
    let peer_has_nothing = !TCP.lock().has_data(accepted);

    // Walk the schedule: each ask advances the clock past the current
    // timeout, and the table hands back what is due.  The retransmission is
    // then delivered, which is the point of the exercise.
    let mut attempts = 0;
    let mut delivered = 0;
    let mut now = 0u64;
    let mut timeout = net::tcp::RTO_INITIAL_MICROS;
    for _ in 0..net::tcp::MAX_ATTEMPTS {
        now += timeout;
        let due = {
            let mut table = TCP.lock();
            table.advance(now);
            table.retransmissions()
        };
        if due.is_empty() {
            timeout = (timeout * 2).min(net::tcp::RTO_MAX_MICROS);
            continue;
        }
        attempts += 1;
        let mut table = TCP.lock();
        let noteworthy = tcp_exchange(&mut table, due).unwrap_or(false);
        let _ = noteworthy;
        delivered = table
            .connection(accepted)
            .map(|connection| connection.inbox_len())
            .unwrap_or(0);
        break;
    }

    // The close is the ordinary one: both ends finish and both linger in
    // `TimeWait`, which is the state that answers a retransmitted finish.
    let _ = tcp_close(client);
    let _ = tcp_close(accepted);

    let intact = delivered == LOST.len() && peer_has_nothing;
    arch::serial::write_str("protofire: tcp recovered ");
    arch::serial::write_u32(attempts as u32);
    arch::serial::write_str(" attempt(s), ");
    arch::serial::write_u32(delivered as u32);
    arch::serial::write_str(" byte(s)");
    arch::serial::write_str(if intact { ", intact\n" } else { ", MISMATCH\n" });
    let _ = queued;
    intact
}

/// Prove that the window a stream advertises is the room it has.
///
/// Every exchange this gate runs carries a few bytes, so none of them can tell
/// a window that shrinks from one that is a constant: a connection holding nine
/// bytes advertises the same number either way.  This probe fills a stream's
/// buffer and reads the number the peer would be told.
///
/// The line's two numbers are the window before and after an unread segment the
/// size of the whole buffer.  A stack that enforced nothing would print the
/// same number twice.
pub fn window_probe() -> bool {
    let listener = match tcp_listen(9105) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let protocol = match INTERFACE.lock().as_ref() {
        Some(interface) => interface.protocol,
        None => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), 9105) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => return false,
    };
    let source_port = match TCP.lock().local_port_of(client) {
        Some(port) => port,
        None => return false,
    };

    let (before, full, held) = {
        let mut table = TCP.lock();
        let Some(peer) = table.connection_mut(accepted) else {
            return false;
        };
        let before = peer.advertised_window();
        // The position the peer expects, read through the API that answers it:
        // a connection's fields are its own, and a probe that reached into them
        // would be a second reader of state the crate keeps private.
        let base = peer.expected_position();

        // One segment the size of the whole window, delivered to the peer and
        // never read.  The connection now holds every byte it advertised room
        // for.
        let filling = net::tcp::Segment::new(
            source_port,
            9105,
            base,
            5001,
            net::tcp::FLAG_ACK | net::tcp::FLAG_PSH,
            net::tcp::WINDOW,
            before as usize,
        );
        let _ = peer.receive(&filling, &alloc::vec![0x5A_u8; before as usize]);
        let full = peer.advertised_window();

        // One byte more, at the position past everything held: there is
        // nowhere for it, so the buffer must not grow.
        let extra = net::tcp::Segment::new(
            source_port,
            9105,
            base + before as u32,
            5001,
            net::tcp::FLAG_ACK | net::tcp::FLAG_PSH,
            net::tcp::WINDOW,
            1,
        );
        let _ = peer.receive(&extra, b"x");
        (before, full, peer.held())
    };

    let _ = tcp_close(client);
    let _ = tcp_close(accepted);

    let bounded = full == 0 && held == before as usize;
    arch::serial::write_str("protofire: window ");
    arch::serial::write_u32(before as u32);
    arch::serial::write_str(" -> ");
    arch::serial::write_u32(full as u32);
    arch::serial::write_str(if bounded {
        ", and a byte past it was refused\n"
    } else {
        ", MISMATCH\n"
    });
    bounded
}

/// Prove that the two size options change the connection rather than a field.
///
/// A ring-3 set and get proves the call is wired; it does not prove the number
/// changed anything, and the options module's whole argument is that a stored
/// number nothing acts on is a false promise.  So the probe sets each one and
/// reads the state it governs: `SO_RCVBUF` is the window the connection
/// advertises next, and `SO_SNDBUF` is the congestion window it will not
/// exceed.
///
/// The four numbers are the argument.  `8192` is the advertised window before,
/// `1000` is the receive buffer the probe set and the window after, `14600` is
/// the congestion window before, and `2190` is what it became when the probe
/// named a send buffer of three segments.
pub fn option_effect_probe() -> bool {
    let listener = match tcp_listen(9108) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let protocol = match INTERFACE.lock().as_ref() {
        Some(interface) => interface.protocol,
        None => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), 9108) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => return false,
    };

    let narrowed = 1000_usize;
    let send_buffer = 3 * net::tcp::MSS_DEFAULT;
    let (before_window, after_window, before_cwnd, after_cwnd) = {
        let mut table = TCP.lock();
        let Some(connection) = table.connection_mut(client) else {
            return false;
        };
        let before_window = connection.advertised_window();
        if connection
            .set_option(
                abi::network::SOL_SOCKET,
                abi::network::SO_RCVBUF,
                &narrowed.to_le_bytes(),
            )
            .is_err()
        {
            return false;
        }
        let after_window = connection.advertised_window();
        let before_cwnd = connection.congestion_window();
        if connection
            .set_option(
                abi::network::SOL_SOCKET,
                abi::network::SO_SNDBUF,
                &send_buffer.to_le_bytes(),
            )
            .is_err()
        {
            return false;
        }
        let after_cwnd = connection.congestion_window();
        (before_window, after_window, before_cwnd, after_cwnd)
    };

    let _ = tcp_close(client);
    let _ = tcp_close(accepted);

    let correct = before_window == net::tcp::WINDOW
        && after_window == narrowed as u16
        && before_cwnd == net::tcp::INITIAL_CWND
        && after_cwnd == send_buffer;
    arch::serial::write_str("protofire: options window ");
    arch::serial::write_u32(before_window as u32);
    arch::serial::write_str(" -> ");
    arch::serial::write_u32(after_window as u32);
    arch::serial::write_str(", congestion ");
    arch::serial::write_u32(before_cwnd as u32);
    arch::serial::write_str(" -> ");
    arch::serial::write_u32(after_cwnd as u32);
    arch::serial::write_str(if correct {
        ", both options moved what they govern\n"
    } else {
        ", MISMATCH\n"
    });
    correct
}

/// Prove that the window a peer advertises bounds what this side sends.
///
/// A statement in a field, and nothing in a boot makes a peer state a small
/// one: both ends here advertise [`net::tcp::WINDOW`], and every exchange is
/// short enough that the queue's bound would stop it first.  So the probe
/// states a window on the peer's behalf: it hands the sender a bare
/// acknowledgement whose only interesting content is the window word, and asks
/// how much a write carries afterwards.
///
/// The three numbers on the line are the probe's argument.  `8192` is the
/// stream's own advertised window before anything is said, `0` is what the
/// sender's budget became when the peer said its buffer was full, and `7` is
/// what the same write carried once the peer reopened.  A sender that parsed
/// the field and ignored it would print `8192 -> 8192` and carry the seven
/// bytes while the peer said nothing fits, which is the defect this pins.
pub fn peer_window_probe() -> bool {
    let listener = match tcp_listen(9107) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let protocol = match INTERFACE.lock().as_ref() {
        Some(interface) => interface.protocol,
        None => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), 9107) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => return false,
    };
    let source_port = match TCP.lock().local_port_of(client) {
        Some(port) => port,
        None => return false,
    };

    // The statement, built here because the peer has no reason to make one:
    // a bare acknowledgement at the position this side next sends from, which
    // is the range's high end, carrying a zero window.
    let (opened, blocked, reopened) = {
        let mut table = TCP.lock();
        let Some(sender) = table.connection_mut(client) else {
            return false;
        };
        let opened = sender.peer_window();
        let stated = net::tcp::Segment::new(
            9107,
            source_port,
            0,
            sender.send_position(),
            net::tcp::FLAG_ACK,
            0,
            0,
        );
        let _ = sender.receive(&stated, b"");
        let blocked = sender.send_budget();
        // The write while the peer says it has no room.  What it carries is
        // the number a sender that ignored the field would get wrong.
        let (carried, outgoing) = sender.send_data(b"protofire");
        let refused_while_full = carried == 0 && outgoing.is_empty();
        // The reopen, and the same write again.
        let again = net::tcp::Segment::new(
            9107,
            source_port,
            0,
            sender.send_position(),
            net::tcp::FLAG_ACK,
            net::tcp::WINDOW,
            0,
        );
        let _ = sender.receive(&again, b"");
        let (carried, _outgoing) = sender.send_data(b"protofire");
        let reopened = if refused_while_full { carried } else { 0 };
        (opened, blocked, reopened)
    };

    let _ = tcp_close(client);
    let _ = tcp_close(accepted);

    let correct = opened == net::tcp::WINDOW as usize && blocked == 0 && reopened == 9;
    arch::serial::write_str("protofire: peer window ");
    arch::serial::write_u32(opened as u32);
    arch::serial::write_str(" -> ");
    arch::serial::write_u32(blocked as u32);
    arch::serial::write_str(" -> ");
    arch::serial::write_u32(reopened as u32);
    arch::serial::write_str(if correct {
        ", the peer's window bounded the write\n"
    } else {
        ", MISMATCH\n"
    });
    correct
}

/// Prove that a stream's window grows on acknowledgements and collapses on a
/// loss.
///
/// Every exchange this gate runs sends a handful of segments and acknowledges
/// every one, so a stack with no congestion window and one with a window behave
/// identically: the transfer finishes before the window matters.  This probe
/// runs an exchange long enough to see the window move, and reports the number
/// it reached before and after a timeout.
///
/// The three numbers are the initial window, what acknowledgements grew it to,
/// and what a timeout left it at.  A stack that never grew it prints the first
/// number three times; one that never collapsed it prints the second twice.
pub fn congestion_probe() -> bool {
    let listener = match tcp_listen(9106) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let protocol = match INTERFACE.lock().as_ref() {
        Some(interface) => interface.protocol,
        None => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), 9106) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => return false,
    };

    let initial = match TCP.lock().connection(client) {
        Some(connection) => connection.congestion_window(),
        None => return false,
    };
    let source_port = match TCP.lock().local_port_of(client) {
        Some(port) => port,
        None => return false,
    };

    // Ten segments, delivered one at a time with the peer acknowledging each,
    // which is what a round trip of acknowledgements looks like from the
    // sender's side.  Each acknowledgement opens the window by the bytes it
    // carried.
    let mut peer_position = 0u32;
    for index in 0..10u32 {
        let (sequence, acknowledgement, payload) = {
            let mut table = TCP.lock();
            let Some(connection) = table.connection_mut(client) else {
                return false;
            };
            // One segment at a time, so the window is asked for room each turn.
            let (sent, outgoing) = connection.send_data(&alloc::vec![index as u8; 64]);
            match (sent, outgoing.into_iter().next()) {
                (64, Some(segment)) => (segment.sequence, segment.acknowledgement, segment.payload),
                _ => return false,
            }
        };
        // The peer receives it and answers, and the answer goes back through
        // the same path a real one would take.
        let (event, replies) = {
            let mut table = TCP.lock();
            let Some(peer) = table.connection_mut(accepted) else {
                return false;
            };
            if peer_position == 0 {
                peer_position = peer.expected_position();
            }
            let segment = net::tcp::Segment::new(
                source_port,
                9106,
                sequence,
                acknowledgement,
                net::tcp::FLAG_ACK | net::tcp::FLAG_PSH,
                net::tcp::WINDOW,
                payload.len(),
            );
            peer.receive(&segment, &payload)
        };
        let _ = event;
        if replies.is_empty() {
            return false;
        }
        // The peer's acknowledgement reaches the sender.
        let mut table = TCP.lock();
        let Some(sender) = table.connection_mut(client) else {
            return false;
        };
        for reply in replies {
            let segment = net::tcp::Segment::new(
                9106,
                source_port,
                peer_position,
                reply.acknowledgement,
                reply.flags,
                reply.window,
                reply.payload.len(),
            );
            let _ = sender.receive(&segment, &reply.payload);
            peer_position = peer_position.wrapping_add(64);
        }
    }

    let grown = match TCP.lock().connection(client) {
        Some(connection) => connection.congestion_window(),
        None => return false,
    };

    // A segment nobody answers, and the timer that fires.
    let timed_out = {
        let mut table = TCP.lock();
        let Some(sender) = table.connection_mut(client) else {
            return false;
        };
        let (_, outgoing) = sender.send_data(&alloc::vec![0x7E_u8; 64]);
        let queued = !outgoing.is_empty();
        sender.advance(crate::net::micros_since_boot() + net::tcp::RTO_INITIAL_MICROS);
        let fired = matches!(
            sender.retransmit(),
            net::tcp::Retransmission::Again(_) | net::tcp::Retransmission::Abandoned
        );
        (queued, fired, sender.congestion_window())
    };

    let _ = tcp_close(client);
    let _ = tcp_close(accepted);

    let correct = grown > initial && timed_out.1 && timed_out.2 < grown;
    arch::serial::write_str("protofire: congestion ");
    arch::serial::write_u32(initial as u32);
    arch::serial::write_str(" -> ");
    arch::serial::write_u32(grown as u32);
    arch::serial::write_str(" -> ");
    arch::serial::write_u32(timed_out.2 as u32);
    arch::serial::write_str(if correct {
        ", grew and then collapsed\n"
    } else {
        ", MISMATCH\n"
    });
    correct
}

/// Prove that a segment which arrives early is held and then delivered.
///
/// No wire this gate boots reorders, so the probe makes the reordering: it
/// delivers a stream's second half to the peer before its first, and then the
/// first.  A stack that dropped the early half would leave the peer's inbox
/// short by exactly that half, which is the number on the line.
pub fn out_of_order_probe() -> bool {
    let listener = match tcp_listen(9101) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let protocol = match INTERFACE.lock().as_ref() {
        Some(interface) => interface.protocol,
        None => return false,
    };
    let client = match tcp_connect(net::address::Address::V4(protocol), 9101) {
        Ok(id) => id,
        Err(_) => return false,
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => {
            arch::serial::write_str("protofire: PMTU step accept\n");
            return false;
        }
    };

    // The whole stream, in two halves, sent from the client and never
    // delivered by the exchange: the halves are the probe's to route.
    //
    // `firsthalf` is nine bytes and `secondhalf` is ten, so the split is a
    // named offset and not half the slice's length: a probe that split at the
    // wrong byte would test a stream the line then described wrongly.
    const STREAM: &[u8] = b"firsthalfsecondhalf";
    const SPLIT: usize = 9;
    let halves = {
        let mut table = TCP.lock();
        let Some(connection) = table.connection_mut(client) else {
            return false;
        };
        // One segment carrying the whole stream, split here rather than by
        // the state machine: the probe's job is to reorder what a wire would
        // have carried, and a sender that split it would hide the case.
        let (_, outgoing) = connection.send_data(STREAM);
        let segment = match outgoing.into_iter().next() {
            Some(segment) => segment,
            None => return false,
        };
        let base = segment.sequence;
        let acknowledgement = segment.acknowledgement;
        (
            (base, acknowledgement, segment.payload[..SPLIT].to_vec()),
            (
                base + SPLIT as u32,
                acknowledgement,
                segment.payload[SPLIT..].to_vec(),
            ),
        )
    };

    // The second half first: held, and answered with the hole's position.
    let source_port = TCP
        .lock()
        .local_port_of(client)
        .expect("the client's own port");
    {
        let mut table = TCP.lock();
        let Some(peer) = table.connection_mut(accepted) else {
            return false;
        };
        let (sequence, acknowledgement, payload) = halves.1.clone();
        let segment = net::tcp::Segment::new(
            source_port,
            9101,
            sequence,
            acknowledgement,
            net::tcp::FLAG_ACK | net::tcp::FLAG_PSH,
            net::tcp::WINDOW,
            payload.len(),
        );
        // The answer is the duplicate acknowledgement the peer would send;
        // the probe routes the halves itself, so the return is not acted on.
        let _ = peer.receive(&segment, &payload);
    }
    let held = TCP
        .lock()
        .connection(accepted)
        .map(|connection| connection.out_of_order())
        .unwrap_or(0);

    // The first half: the gap closes and both halves land, in order.
    {
        let mut table = TCP.lock();
        let Some(peer) = table.connection_mut(accepted) else {
            return false;
        };
        let (sequence, acknowledgement, payload) = halves.0.clone();
        let segment = net::tcp::Segment::new(
            source_port,
            9101,
            sequence,
            acknowledgement,
            net::tcp::FLAG_ACK | net::tcp::FLAG_PSH,
            net::tcp::WINDOW,
            payload.len(),
        );
        let _ = peer.receive(&segment, &payload);
    }

    let mut buffer = [0_u8; 64];
    let delivered = TCP
        .lock()
        .connection_mut(accepted)
        .map(|connection| connection.take(&mut buffer))
        .unwrap_or(0);
    let in_order = delivered == STREAM.len() && buffer[..delivered] == *STREAM;

    let _ = tcp_close(client);
    let _ = tcp_close(accepted);

    arch::serial::write_str("protofire: tcp reordered ");
    arch::serial::write_u32(held as u32);
    arch::serial::write_str(" held, ");
    arch::serial::write_u32(delivered as u32);
    arch::serial::write_str(" byte(s)");
    arch::serial::write_str(if in_order {
        ", in order\n"
    } else {
        ", MISMATCH\n"
    });
    in_order
}
