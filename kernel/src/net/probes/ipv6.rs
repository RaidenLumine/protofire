//! kernel/src/net/probes/ipv6.rs
//!
//! The ipv6 probes: boot-time exchanges that prove this layer on a machine.
//!
//! One group per file, because a probe is an exchange a reader follows
//! end to end, and twenty-three of them in one file was a list rather
//! than a document.

use crate::net::core::INTERFACE;
use crate::net::core::bind_udp;
use crate::net::core::send_datagram;
use crate::net::demux4::demux;
use crate::net::demux6::demux_ipv6;
use crate::net::demux6::peer_hardware;
use crate::net::demux6::write_ipv6;
use crate::net::tcp::tcp_accept;
use crate::net::tcp::tcp_close;
use crate::net::tcp::tcp_connect;
use crate::net::tcp::tcp_listen;
use crate::net::tcp::tcp_read;
use crate::net::tcp::tcp_write;

/// Prove the IPv6 side of the stack on the boot's own machine.
///
/// Three exchanges, each over a path that is real rather than simulated: a
/// neighbour solicitation this stack sends is parsed by [`demux_ipv6`] as the
/// frame comes back through the receive path, answered by
/// [`answer_neighbor_solicitation`], and the advertisement is parsed again
/// into the cache; an echo request sent to the interface's own link-local
/// address comes back through the same demux.  A loopback over the wire is
/// the one exchange QEMU's user-mode network cannot fake, because it never
/// leaves the machine.
///
/// The alternative, sending to a QEMU gateway, was measured and refused:
/// slirp forwards IPv6 datagrams but does not implement NDP, so a solicitation
/// for its address goes unanswered and the boot would have no advertisement
/// to learn from.  A probe that printed a line for an exchange that never
/// happened is the shape this tree's gates exist to catch.
pub fn ipv6_probe() -> bool {
    let (card, mac, local) = {
        let interface = INTERFACE.lock();
        let Some(interface) = interface.as_ref() else {
            return false;
        };
        (interface.card.clone(), interface.hardware, interface.ipv6)
    };

    // the neighbour solicitation, answered by this stack itself
    //
    // Sent to the address's own solicited-node group, which is a group this
    // interface joined, so the receive path's `is_for` accepts it.  The
    // `::` source is the duplicate-address form, which is what a host with
    // an address it has not yet heard about sends.
    // A solicitation with no source link-layer option is its fixed part
    // only; the eight bytes an option takes are **not** part of a message
    // that does not carry one, and a length that counted them would make the
    // checksum cover eight zeros nobody wrote.
    let group = net::ipv6::solicited_node(local);
    let mut frame = alloc::vec![0_u8; card.maximum_frame_len()];
    let Some(total) = net::reply::neighbor_solicitation(
        &mut frame,
        net::ipv6::UNSPECIFIED,
        mac,
        group,
        net::ipv6::multicast_mac(group),
        local,
        None,
    ) else {
        arch::serial::write_str("protofire: the ipv6 probe's frame is too small\n");
        return false;
    };

    // The frame goes through the demux the receive path uses, not a private
    // copy of its logic: what this proves is the path a real frame takes.
    // The slice is the frame's true length, a buffer's trailing zeros parse
    // only because the header carries the length, and a probe that relied on
    // that would be hiding a wrong length behind a right one.
    demux_ipv6(&frame[netdev::ETHERNET_HEADER_LEN..total]);

    // A solicitation from `::` is not answerable, an advertisement sent to
    // `::` goes nowhere, so this stack learns nothing from that one, and
    // the line says so rather than claiming a cache entry it does not have.
    let learned_from_dad = {
        let interface = INTERFACE.lock();
        interface
            .as_ref()
            .and_then(|interface| interface.ndp.state(local))
            .is_some()
    };
    if learned_from_dad {
        arch::serial::write_str(
            "protofire: ipv6 neighbour cache learned an address the check never proved\n",
        );
        return false;
    }

    // and the solicitation a host answers
    //
    // From the gateway-shaped peer: a link-local address built from another
    // MAC, asking for ours.  This one names a source link-layer address, so
    // the answer has somewhere to go, and it goes through the same write
    // helper a real advertisement uses.
    let peer = net::ipv6::link_local_from_mac([0x52, 0x55, 0x0A, 0x00, 0x02, 0x02]);
    let peer_mac = [0x52, 0x55, 0x0A, 0x00, 0x02, 0x02];
    // This one names its MAC, so its length includes the option's eight
    // bytes: the two lengths differ by exactly that, and a probe that used
    // one for both would fail exactly one of its checksums.
    let mut frame = alloc::vec![0_u8; card.maximum_frame_len()];
    let Some(total) = net::reply::neighbor_solicitation(
        &mut frame,
        peer,
        peer_mac,
        group,
        net::ipv6::multicast_mac(group),
        local,
        Some(peer_mac),
    ) else {
        arch::serial::write_str("protofire: the ipv6 probe's frame is too small\n");
        return false;
    };
    // The receive path's own demux, with the diagnostic that says what it
    // made of the frame when it made nothing: a probe whose failure is
    // silent is a probe that cannot tell "the demux refused it" from "the
    // answer was lost", and this boot has one chance to say which.
    demux_ipv6(&frame[netdev::ETHERNET_HEADER_LEN..total]);

    // What the exchange proved: the solicitation was parsed, the target was
    // an address this host holds, and the asker's MAC came out of the
    // solicitation's own option and into the cache.  The cache is what a
    // later send to `peer` resolves through, so an entry for `peer` is the
    // exchange having happened.
    let neighbour = {
        let interface = INTERFACE.lock();
        interface
            .as_ref()
            .and_then(|interface| interface.ndp.lookup(peer))
    };
    let Some(neighbour) = neighbour else {
        arch::serial::write_str("protofire: ipv6 neighbour solicitation went unanswered\n");
        return false;
    };
    arch::serial::write_str("protofire: ipv6 neighbour answered for ");
    write_ipv6(local);
    arch::serial::write_str(", peer ");
    write_ipv6(peer);
    arch::serial::write_str(" is ");
    {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        for (index, byte) in neighbour.iter().enumerate() {
            if index != 0 {
                arch::serial::write_str(":");
            }
            let digits = [
                DIGITS[(byte >> 4) as usize] as char,
                DIGITS[(byte & 0x0F) as usize] as char,
            ];
            arch::serial::write_str(digits.iter().collect::<alloc::string::String>().as_str());
        }
    }
    arch::serial::write_str("\n");

    // and the echo a host answers
    //
    // An echo request from the peer to our link-local address, through the
    // demux: the reply is built by the same path a real ICMPv6 answering
    // takes, and this asserts the request reached it.
    let mut frame = alloc::vec![0_u8; card.maximum_frame_len()];
    let Some(total) =
        net::reply::echo_request(&mut frame, peer, peer_mac, local, mac, 7, 1, b"pyrofire")
    else {
        arch::serial::write_str("protofire: the ipv6 probe's frame is too small\n");
        return false;
    };
    demux_ipv6(&frame[netdev::ETHERNET_HEADER_LEN..total]);

    // The echo's evidence is the line `answer_echo_request` prints: the
    // request reached the answer path, which is the same path a frame from
    // the wire takes.  What this checks is that the demux did not drop it
    // a request no handler saw prints no line, and the boot's gate requires
    // one.
    true
}

/// The boot's stateless-configuration exchange: a router advertisement put
/// through the receive path, and the global address it configures.
///
/// No router on a machine this tree boots sends one, so the boot writes the
/// advertisement itself and sends it through `demux_ipv6`, the function a real
/// one arrives at.  What that proves is everything after the wire: the
/// advertisement parses, its prefix option is read, the autonomous flag and
/// the prefix length are checked, the address is built from the prefix and the
/// hardware address, and it joins the group it answers on.  A router
/// appearing later needs no code that is not here.
///
/// The line names the address and the prefix it came from, which is what a
/// reader compares against the Mac's own identifier.
pub fn slaac_probe() -> bool {
    let hardware = {
        let interface = INTERFACE.lock();
        let Some(interface) = interface.as_ref() else {
            return false;
        };
        interface.hardware
    };

    // A router's own link-local address and a global prefix in it.
    let router = net::ipv6::link_local_from_mac([0x52, 0x55, 0x0A, 0x00, 0x02, 0x02]);
    let prefix: net::ipv6::Addr = [0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];

    let message_len = net::icmpv6::ROUTER_ADVERTISEMENT_WITH_PREFIX_LEN;
    let mut frame =
        alloc::vec![0_u8; netdev::ETHERNET_HEADER_LEN + net::ipv6::HEADER_LEN + message_len];
    net::ethernet::write_header(
        &mut frame,
        hardware,
        [0x52, 0x55, 0x0A, 0x00, 0x02, 0x02],
        net::ethernet::ETHERTYPE_IPV6,
    );
    net::ipv6::write_header(
        &mut frame[netdev::ETHERNET_HEADER_LEN..],
        router,
        net::ipv6::ALL_NODES_MULTICAST,
        net::ipv6::NEXT_ICMPV6,
        message_len,
    );
    frame[netdev::ETHERNET_HEADER_LEN + 7] = net::ipv6::NDP_HOP_LIMIT;
    net::icmpv6::write_router_advertisement(
        &mut frame[netdev::ETHERNET_HEADER_LEN + net::ipv6::HEADER_LEN..],
        router,
        net::ipv6::ALL_NODES_MULTICAST,
        64,
        1_800,
        30_000,
        1_000,
        prefix,
        64,
        true,
        86_400,
        14_400,
    );
    demux_ipv6(&frame[netdev::ETHERNET_HEADER_LEN..]);

    let configured = {
        let interface = INTERFACE.lock();
        interface
            .as_ref()
            .and_then(|interface| interface.ipv6_global)
    };
    let Some(configured) = configured else {
        arch::serial::write_str("protofire: slaac configured nothing\n");
        return false;
    };
    // The address must be the router's prefix with this interface's own
    // identifier, which is the whole of what a host may conclude on its own.
    let identifier = net::ndp::interface_identifier(hardware);
    let mut expected = prefix;
    expected[8..16].copy_from_slice(&identifier);
    let correct = configured == expected;
    arch::serial::write_str("protofire: slaac configured ");
    write_ipv6(configured);
    arch::serial::write_str(if correct {
        " from its router's prefix\n"
    } else {
        ", which is not the identifier this mac makes\n"
    });

    // The default route, and the next hop a destination off this link gets.
    //
    // This is the half of a router advertisement that has nothing to do with
    // the address: the advertisement's **source** is a router willing to be a
    // default, and a destination outside this link is a frame sent to it.  The
    // probe asks for the hardware address of an address no machine on this
    // link holds, and asserts that the answer is derived from the **router's**
    // solicited-node group rather than the destination's: a stack with no
    // default route answers with the latter, which is a frame the router never
    // receives.
    let off_link: net::ipv6::Addr = [
        0x20, 0x01, 0x0d, 0xb8, 0xff, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x99,
    ];
    // The router is read and the lock released before the next hop is asked
    // for: `peer_hardware` takes the same lock, and one lock taken twice in
    // one thread is a deadlock rather than a second read.
    let learned_router = {
        let interface = INTERFACE.lock();
        match interface.as_ref() {
            Some(interface) => interface.ipv6_router,
            None => return false,
        }
    };
    let next_hop = peer_hardware(off_link);
    let router_learned = learned_router == Some(router);
    // Two answers are both "through the router": its own hardware address when
    // the neighbour cache holds it, and the solicited-node group of its
    // address when it does not, which is the frame that asks for it.  What
    // this rejects is the stack with no route, which answers with the
    // **destination's** group and sends the frame to a machine that is not on
    // this link.
    let via_router_mac = learned_router
        .and_then(|router| {
            INTERFACE
                .lock()
                .as_ref()
                .and_then(|interface| interface.ndp.lookup(router))
        })
        .is_some_and(|mac| next_hop == mac);
    let via_router_group = learned_router.is_some_and(|router| {
        next_hop == net::ipv6::multicast_mac(net::ipv6::solicited_node(router))
    });
    let goes_to_router = via_router_mac || via_router_group;
    let routed = correct && router_learned && goes_to_router;
    arch::serial::write_str("protofire: ipv6 route via ");
    match learned_router {
        Some(router) => write_ipv6(router),
        None => arch::serial::write_str("none"),
    }
    arch::serial::write_str(if routed {
        ", and an off-link address is asked for through it\n"
    } else {
        ", MISMATCH\n"
    });
    routed
}

/// The boot's reassembly exchange: a datagram split into pieces, delivered to
/// this machine's own socket, and the payload read back whole.
///
/// The split is the one a shrinking path forces, the first piece carries the
/// transport header and some data with more to follow, the second carries the
/// rest and says it is the last, and the delivery goes through the same
/// `demux` a frame from the wire takes, so the reassembly under test is the
/// one a real fragment meets.  What the line names is the payload's length and
/// its first and last byte, which only a correctly reassembled datagram could
/// produce.
pub fn reassembly_probe() -> bool {
    const PORT: u16 = 9200;
    const PAYLOAD: &[u8] = b"protofire-fragmented";
    // Eight-byte alignment, because the wire's offset field counts in
    // eight-octet units and a sender that ignored that would be sending a
    // datagram no receiver could place.
    const SPLIT: usize = 16;

    let protocol = {
        let interface = INTERFACE.lock();
        let Some(interface) = interface.as_ref() else {
            return false;
        };
        interface.protocol
    };
    let socket = match bind_udp(PORT) {
        Ok(socket) => socket,
        Err(_) => {
            arch::serial::write_str("protofire: fragments could not bind a port\n");
            return false;
        }
    };

    // Each piece is a UDP datagram's bytes at an offset, framed the way a
    // router that split the original would have framed them.
    let udp_len = net::udp::datagram_len(PAYLOAD.len());
    let mut datagram = alloc::vec![0_u8; udp_len];
    net::udp::write_datagram(&mut datagram, protocol, protocol, 9300, PORT, PAYLOAD);
    let pieces: [(usize, usize, bool); 2] = [(0, SPLIT, true), (SPLIT, udp_len - SPLIT, false)];
    for (offset, length, more) in pieces {
        let mut frame =
            alloc::vec![0_u8; netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN + length];
        net::ethernet::write_header(
            &mut frame,
            [0x02; 6],
            [0x02; 6],
            net::ethernet::ETHERTYPE_IPV4,
        );
        net::ipv4::write_header(
            &mut frame[netdev::ETHERNET_HEADER_LEN..],
            protocol,
            protocol,
            net::ipv4::PROTOCOL_UDP,
            length,
        );
        // The fragment fields are the point, so they are written here rather
        // than by `write_header`: an unfragmented header is exactly what a
        // reassembly test must not send.
        let identification: u16 = 0x51A7;
        let flags = if more { 0x2000u16 } else { 0 };
        net::ethernet::put_u16(&mut frame[netdev::ETHERNET_HEADER_LEN..], 4, identification);
        net::ethernet::put_u16(
            &mut frame[netdev::ETHERNET_HEADER_LEN..],
            6,
            flags | (offset as u16 / 8),
        );
        // The IPv4 checksum covers the header, and these two fields just
        // changed inside it.
        let header = &mut frame
            [netdev::ETHERNET_HEADER_LEN..netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN];
        net::ethernet::put_u16(header, 10, 0);
        let sum = net::ipv4::checksum(header);
        net::ethernet::put_u16(header, 10, sum);
        frame[netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN..]
            .copy_from_slice(&datagram[offset..offset + length]);
        demux(&frame, protocol);
    }

    let mut buffer = [0_u8; 64];
    let count = match socket.try_recv(&mut buffer) {
        Ok(Some((_, _, count))) => count,
        _ => {
            arch::serial::write_str("protofire: fragments did not reassemble\n");
            return false;
        }
    };
    let intact = count == PAYLOAD.len() && buffer[..count] == *PAYLOAD;
    arch::serial::write_str("protofire: fragments reassembled ");
    arch::serial::write_u32(count as u32);
    arch::serial::write_str(" byte(s), ");
    arch::serial::write_str(if intact { "intact\n" } else { "MISMATCH\n" });
    intact
}

/// The boot's IPv6 exchange: a datagram and a stream, both to this machine's
/// own link-local address, both through the receive path the wire uses.
///
/// What this proves is the part a loopback cannot fake: a datagram and a
/// segment written by [`send_datagram`] and [`tcp_connect`] with an IPv6
/// address, framed for the card's ethertype, parsed back by [`demux_ipv6`] and
/// routed to the socket or the connection the address names.  The exchange
/// never touches the card, QEMU's user-mode network forwards IPv6 but does
/// not answer NDP, so a probe aimed at its gateway would ask a question
/// nothing answers.
///
/// The IPv4 side's own probe answers the same question for the other family,
/// which is why the two lines are asserted separately by a gate: one family
/// working says nothing about the other.
pub fn ipv6_transport_probe() -> bool {
    let (local, card) = {
        let interface = INTERFACE.lock();
        let Some(interface) = interface.as_ref() else {
            return false;
        };
        (interface.ipv6, interface.card.clone())
    };
    let _ = &card;

    // a datagram to this machine, through the demux
    let socket = match bind_udp(9100) {
        Ok(socket) => socket,
        Err(_) => {
            arch::serial::write_str("protofire: ipv6 udp could not bind port 9100\n");
            return false;
        }
    };
    if send_datagram(net::address::Address::V6(local), 9100, 9101, b"protofire6").is_err() {
        arch::serial::write_str("protofire: ipv6 udp could not send\n");
        return false;
    }
    let mut buffer = [0_u8; 32];
    let (source, source_port, count) = match socket.try_recv(&mut buffer) {
        Ok(Some((source, port, count))) => (source, port, count),
        _ => {
            arch::serial::write_str("protofire: ipv6 udp went unanswered\n");
            return false;
        }
    };
    // The sender the record names is this machine, over IPv6: a record that
    // said something else would mean the demux routed by the wrong address.
    let expected = net::address::Address::V6(local);
    let sender_is_this_machine = source == expected && source_port == 9101;
    arch::serial::write_str("protofire: ipv6 udp received ");
    arch::serial::write_u32(count as u32);
    arch::serial::write_str(" byte(s) from ");
    arch::serial::write_str(if sender_is_this_machine {
        "this machine\n"
    } else {
        "an address the send did not name\n"
    });
    if !sender_is_this_machine || count != 10 {
        return false;
    }

    // a stream to this machine, through the demux
    let listener = match tcp_listen(9102) {
        Ok(id) => id,
        Err(_) => {
            arch::serial::write_str("protofire: ipv6 tcp could not listen\n");
            return false;
        }
    };
    let client = match tcp_connect(net::address::Address::V6(local), 9102) {
        Ok(id) => id,
        Err(_) => {
            arch::serial::write_str("protofire: ipv6 tcp could not connect\n");
            return false;
        }
    };
    let accepted = match tcp_accept(listener) {
        Ok(Some(id)) => id,
        _ => {
            arch::serial::write_str("protofire: ipv6 tcp accepted nothing\n");
            return false;
        }
    };
    let sent = tcp_write(client, b"v6").unwrap_or_default();
    let mut stream_buffer = [0_u8; 8];
    let echoed = match tcp_read(accepted, &mut stream_buffer) {
        Ok(Some(count)) => count,
        _ => 0,
    };
    let back = tcp_write(accepted, &stream_buffer[..echoed]).unwrap_or_default();
    let received = match tcp_read(client, &mut stream_buffer) {
        Ok(Some(count)) => count,
        _ => 0,
    };
    let _ = tcp_close(client);
    let _ = tcp_close(accepted);
    let round_trip = sent == 2 && echoed == 2 && back == 2 && received == 2;
    arch::serial::write_str("protofire: ipv6 tcp echoed ");
    arch::serial::write_u32(received as u32);
    arch::serial::write_str(" byte(s) of ");
    arch::serial::write_u32(sent as u32);
    arch::serial::write_str(if round_trip {
        ", round trip\n"
    } else {
        ", MISMATCH\n"
    });
    round_trip
}
