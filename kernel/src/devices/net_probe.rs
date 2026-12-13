//! kernel/src/devices/net_probe.rs
//!
//! The boot's one exchange with a network card.
//!
//! Finding the card is a bus scan in `devices`; what happens after it is a
//! self-test of both queues: an ARP request for the gateway, a ping, and a UDP
//! exchange, each bounded by elapsed time on the machine's counter.  A machine
//! without a card prints nothing and boots as it did before, so the probe is
//! evidence and not a dependency of the boot.
//!
//! The deadline arithmetic is here rather than in a utility module because it
//! is the part of a probe a host can check: the bound was once a count of
//! wakes, and a busy machine satisfied it in milliseconds.

#[cfg(target_os = "none")]
use super::FoundVirtio;
#[cfg(target_os = "none")]
use super::NETWORK_MESSAGE;
#[cfg(target_os = "none")]
use super::VirtioIds;
#[cfg(target_os = "none")]
use super::find_virtio;
#[cfg(target_os = "none")]
use super::note_network_message_interrupt;
#[cfg(target_os = "none")]
use super::wire_device_message;

/// The class code a network controller carries.
///
/// `0x02` is network and `0x00` is Ethernet, so a virtio network card reports
/// `0x02 / 0x00 / 0x00`.  It is a separate constant from the storage class
/// because a device is found by what it *is*, not by what driver happens to be
/// looking for it: a scan that matched only the vendor and device id would
/// hand a block driver a network card on a machine where the two ids collided.
///
/// A host build has no bus to scan, so the family is only compiled where its
/// only user is: `exercise_network`.
#[cfg(target_os = "none")]
const CLASS_NETWORK: u8 = 0x02;

/// QEMU's `virtio-net-pci`: device `0x1041` for the modern interface,
/// `0x1000` for the transitional one.
#[cfg(target_os = "none")]
const DEVICE_VIRTIO_NET_MODERN: u16 = 0x1041;
#[cfg(target_os = "none")]
const DEVICE_VIRTIO_NET_TRANSITIONAL: u16 = 0x1000;

/// A network card's ids.  Only a machine scans for one.
#[cfg(target_os = "none")]
const NETWORK_IDS: VirtioIds = VirtioIds {
    modern: DEVICE_VIRTIO_NET_MODERN,
    transitional: DEVICE_VIRTIO_NET_TRANSITIONAL,
    class: CLASS_NETWORK,
};

/// The gateway a boot asks about, as QEMU's user-mode network answers it.
///
/// `-netdev user` puts the guest on `10.0.2.0/24` with the gateway at `.2`, and
/// it answers an ARP request for that address without any configuration.  The
/// guest's own address is `.15`, which is the one the request carries as its
/// sender.  Neither number is negotiated: they are QEMU's defaults, named here
/// because a request for an address nothing owns gets no reply and the exchange
/// would look like a card that does not receive.
#[cfg(target_os = "none")]
const GATEWAY_PROTOCOL: [u8; 4] = [10, 0, 2, 2];

/// The address this boot claims on that network.
#[cfg(target_os = "none")]
const OUR_PROTOCOL: [u8; 4] = [10, 0, 2, 15];

/// How long a probe waits for its answer, measured on the machine's counter.
///
/// Two seconds, and the number is a **duration** rather than a count of
/// turns.  Each wait arms the timer for [`TURN_US`] and stops the core until
/// an interrupt ends it, and the interrupt that ends it need not be that
/// timer's: the card's message, another CPU's wake, and the scheduler's own
/// tick all do.  So a loop bounded by the number of wakes it saw stops after
/// as many wakes as the machine happened to make, which on a busy host was
/// **123 wakes in 4.3 milliseconds**, not the two seconds the count was meant
/// to express.  Measured under eight busy cores the exchange failed in 3 of 8
/// aarch64 boots, all of them on this bound and none of them on the wire.
///
/// The counter is the machine's monotonic one, the same reading
/// `time::now` divides and the same register the scheduler's deadlines use,
/// so the bound is elapsed time on every machine rather than a guess about
/// how often an interrupt arrives.
#[cfg(target_os = "none")]
const WAIT_BUDGET_US: u64 = 2_000_000;

/// How long one slice waits before the timer itself ends it.
///
/// A turn's own duration, and only that: what a turn costs is not what bounds
/// the exchange, [`WAIT_BUDGET_US`] is.  One twentieth of a second keeps the
/// slice short enough that a card which answers during it is seen promptly and
/// long enough that an idle wait is not a spin.
#[cfg(target_os = "none")]
const TURN_US: u64 = 50_000;

/// The turn count a probe falls back on when the machine cannot express a
/// deadline.
///
/// A machine whose counter has no rate cannot convert a duration into readings,
/// and a bound of "no bound" is a boot that hangs on a card that never answers.
/// So the count stays as the honest fallback it always was, and the deadline
/// above is what a machine that can measure uses.  Forty turns of a twentieth
/// of a second is two seconds when each turn really is a slice.
#[cfg(target_os = "none")]
const TURNS_FALLBACK: u32 = 40;

/// Ask the gateway who it is, and print the answer.
///
/// This is the self-test the frame path exists for.  It exercises four things a
/// bring-up cannot: the transmit chain with a real frame in it, the device's
/// own send path, the receive chain, and the device's receive path.  The
/// evidence is the line, and every field on it came out of the reply's bytes.
///
/// ## Why the reply is not waited for with a timeout
///
/// It is.  A card that never answers is a card that is not working, and the
/// line says which of the four steps failed instead of hanging the boot: the
/// request's own completion, the reply's arrival, and the two addresses the
/// reply names.
///
/// ## What a machine without a card prints
///
/// Nothing, and that is the design: a boot with no network is the ordinary
/// state on two of the three machines, and a line that said so on every boot
/// would be noise a reader learns to skip.
#[cfg(target_os = "none")]
pub fn exercise_network() -> bool {
    let Some((transport, device, config)) = find_virtio(&NETWORK_IDS, "virtio-net") else {
        return false;
    };

    let card = match virtio_net::VirtioNet::new(transport.clone()) {
        Ok(card) => card,
        Err(error) => {
            arch::serial::write_str("protofire: virtio-net refused the device: ");
            arch::serial::write_str(match error {
                abi::Error::Unsupported => "unsupported",
                abi::Error::DeviceError => "device error",
                abi::Error::InvalidArgument => "invalid argument",
                abi::Error::Busy => "busy",
                abi::Error::TimedOut => "timed out",
                _ => "error",
            });
            arch::serial::write_str("\n");
            return false;
        }
    };

    let mac = card.mac();
    arch::serial::write_str("protofire: virtio-net up, address ");
    write_mac(mac);
    arch::serial::write_str(", receive queue ");
    arch::serial::write_u32(card.receive_queue_size() as u32);
    arch::serial::write_str(", transmit queue ");
    arch::serial::write_u32(card.transmit_queue_size() as u32);
    arch::serial::write_str("\n");

    // The card becomes the interface the kernel keeps, and the exchanges
    // below fill its state: the ARP cache the wire's answers go into, the
    // addresses the network calls read back.  Installing here, before the
    // exchanges, not after, is what makes the exercise prove the same state
    // a program's calls will read.
    //
    // The address is a placeholder for the length of one exchange: DHCP runs
    // next and replaces it with what a server granted.  Installing first is
    // what lets the DHCP exchange use the interface's card without a second
    // path to it.
    crate::net::install(crate::net::Interface::new(
        card.clone(),
        mac,
        OUR_PROTOCOL,
        GATEWAY_PROTOCOL,
    ));

    // The receive queue's message, wired **after** the driver for the reason
    // the block device's is: the driver's first step is a reset, and a reset
    // forgets every queue's vector.
    #[cfg(target_os = "none")]
    let wired = {
        let found = FoundVirtio {
            transport: transport.clone(),
            device,
            config,
        };
        wire_device_message(&found, NETWORK_MESSAGE, note_network_message_interrupt)
    };
    #[cfg(not(target_os = "none"))]
    let wired = false;
    let _ = wired;

    // A buffer posted **before** the request goes out.  A driver that sent
    // first would be relying on the card holding the answer until a buffer
    // appeared, and a real card drops a frame it has nowhere to put.
    if card.post_receive_buffer().is_err() {
        arch::serial::write_str("protofire: virtio-net could not post a receive buffer\n");
        return false;
    }

    // What the network says this machine is, asked **after** a receive buffer
    // is posted: a server's answer arrives on the same ring the exchanges
    // below use, and a probe that ran before the buffer existed would send a
    // DISCOVER no card could deliver the reply to.
    if let Some(lease) = crate::net::dhcp_probe() {
        arch::serial::write_str("protofire: dhcp leased ");
        write_protocol(lease.address);
        arch::serial::write_str(" from ");
        match lease.server {
            Some(server) => write_protocol(server),
            None => arch::serial::write_str("an unnamed server"),
        }
        arch::serial::write_str(", router ");
        match lease.router {
            Some(router) => write_protocol(router),
            None => arch::serial::write_str("none"),
        }
        arch::serial::write_str("\n");
        crate::net::configure(&lease);
    } else {
        arch::serial::write_str("protofire: dhcp found no server; keeping the built-in address\n");
    }

    // The ARP exchange asks the wire who holds the gateway's address, and the
    // cache keeps the answer: every later consumer of that address resolves
    // through the table first, and the wire is asked only what it does not
    // hold.  The ping that follows is the first such consumer.
    if !arp_exchange(&card, mac) {
        return false;
    }

    // The ping: an echo request to the gateway, and the reply parsed.  A reply
    // that matches the request's identifier, sequence and data is a packet
    // another machine built, the round trip IPv4 can carry, on a wire that
    // answers without being configured.
    if !ping_gateway(&card, mac) {
        return false;
    }

    // The IPv6 side: a neighbour solicitation this stack answers itself, and
    // an echo request it answers itself, both through the receive path's own
    // demux.  QEMU's user-mode network forwards IPv6 but implements no NDP,
    // so a probe aimed at its gateway would ask a question nothing on that
    // side answers; a loopback over the wire is the exchange that proves the
    // path without pretending the emulated network is a neighbour.
    if !crate::net::ipv6_probe() {
        return false;
    }

    // The reassembly: a datagram split the way a shrinking path splits one,
    // delivered through the demux, and read back whole.  Every later
    // datagram sizable enough to be split arrives through this path, and
    // without it such a datagram is dropped in pieces.
    if !crate::net::reassembly_probe() {
        return false;
    }

    // The name: one lookup through the server the lease named.  This is the
    // exchange that proves the resolver rather than the parser: a query this
    // stack built went out, and an answer another machine built came back.
    //
    // Its result does **not** stop the chain, and that is a decision the gate
    // already made: the lookup needs a network with a resolver behind it, and
    // the line is deliberately not one the gate requires, because a gate that
    // fails because the host has no working DNS is a gate nobody can fix from
    // this tree.  The probe's own line is the evidence either way.
    //
    // Measured, and the reason this had to change: the reply is on the wire
    // and the resolver parses it, but the host's own DNS occasionally takes
    // seconds.  Thirteen boots answered in 0.2 to 2.5 milliseconds and one in
    // 6820, which is three hundred times the wait.  Treating that as a
    // failure of this stack cost four unrelated lines, the stateless
    // configuration, both IPv6 transports and the stream, all of which the
    // gate does require.
    let _ = crate::net::dns_probe();

    // Stateless configuration: a router's advertisement through the receive
    // path, and the global address it makes.  No router this tree boots sends
    // one, which is why the boot writes it; what a real router needs is
    // nothing this probe does not exercise.
    if !crate::net::slaac_probe() {
        return false;
    }

    // The IPv6 transports: a datagram and a stream to this machine's own
    // link-local address, both through the demux.  The exchange above proved
    // the IPv6 *answering* paths; this proves the two transports carry over
    // IPv6 at all, which is a separate claim and a separate line.
    if !crate::net::ipv6_transport_probe() {
        return false;
    }

    // The datagram: one UDP send to a port nothing owns, and the refusal
    // that comes back, the peer's proof that a datagram this stack built
    // arrived with its header intact.
    if !send_udp_probe(&card, mac) {
        return false;
    }

    // The stream: a listener, a client, an echo, and the close that ends
    // both ends, the whole of a TCP exchange, on loopback.
    if !crate::net::tcp_probe() {
        return false;
    }

    // The recovery: a segment this stack refuses to deliver, and the
    // retransmission that puts it back.  Every exchange above runs on a wire
    // that loses nothing, so none of them can tell a stack that retransmits
    // from one with no queue at all; this makes the loss and reads the
    // recovery.
    if !crate::net::retransmission_probe() {
        return false;
    }

    // The reordering: a stream's two halves delivered the wrong way round,
    // which no wire this gate boots does on its own.  A stack that dropped
    // the early half leaves the peer's inbox short by exactly it.
    if !crate::net::out_of_order_probe() {
        return false;
    }

    // The path's size: a fragmentation-needed report, built here because no
    // wire this gate boots sends one, handed to the demux a received frame
    // goes through.  A stream that read the report has a smaller segment size
    // afterwards, which is the number on the line.
    if !crate::net::path_mtu_probe() {
        return false;
    }

    // The IPv6 half of the same question, and a separate exchange because the
    // message's MTU word moves the quotation eight bytes in rather than four.
    if !crate::net::path_mtu6_probe() {
        return false;
    }

    // The window: a stream's buffer filled and read back, because no exchange
    // this gate runs carries enough bytes for a shrinking window to differ
    // from a constant one.
    if !crate::net::window_probe() {
        return false;
    }

    // The other window: the one the **peer** advertises, which bounds what
    // this side sends rather than what it holds.  Both ends of every exchange
    // above advertise the same number, so the probe states one on the peer's
    // behalf and reads what the sender does with it.
    if !crate::net::peer_window_probe() {
        return false;
    }

    // The route table: a prefix more specific than the default route, and the
    // frame following it.  A stack with one gateway passes this by accident
    // only if it never looks at the destination, which is the defect.
    if !crate::net::route_probe() {
        return false;
    }

    // The timeout: measured from a peer's answers rather than assumed, with
    // the second answer deliberately later than the first so the estimate has
    // to move.
    if !crate::net::round_trip_probe() {
        return false;
    }

    // The frame path's data offset: two TCP segments through the demux, one
    // with an option and one without, and a stream's inbox that holds their
    // data and neither header.  Every other exchange runs on the loopback,
    // which hands a connection the payload it built and never a frame.
    if !crate::net::frame_data_probe() {
        return false;
    }

    // The filter: a rule installed and the packet it names **not delivered**,
    // then the same packet delivered once the rule is gone.  Both halves,
    // because a filter that always drops and one that never does each pass one
    // of them, and a filter whose rules are consulted by nothing while an
    // `enabled` flag nothing sets says otherwise passes neither.
    if !crate::net::filter_probe() {
        return false;
    }

    // Multicast forwarding: a frame through the demux, an entry that names
    // it, and what the card was actually told.  Three things at once, because
    // a forwarding path can be broken three ways and each looks right through
    // a different window: a table nothing reads sends nothing, a forwarder
    // that does not spend a hop loops, and a copy that rebuilt its payload
    // forwards bytes nobody sent.
    if !crate::net::multicast_probe() {
        return false;
    }

    // X.509 has no boot probe, and the reason is a measurement rather than a
    // preference.  A chain check calls ECDSA, and on aarch64 that call fails
    // **after `ping_gateway` below has run** while passing at the top of this
    // function.  A probe here would fail
    // every aarch64 boot and name X.509 as the culprit, so the subsystem's
    // evidence is its host tests until that defect is found.  The defect is
    // not in `libs/crypto`; the same source verifies correctly through the
    // harness the entry describes.

    // TLS 1.3's protocol half: both sides of a handshake against each other,
    // a real X25519 exchange, and each verifying the other's Finished.  There
    // is no TLS peer on this machine and the probe says so where it is; what it
    // proves is the schedule, the transcript and the record layer.
    if !crate::net::tls_probe() {
        return false;
    }

    // DCCP: a whole connection on this machine through the real demux, which
    // is the one path that exercises the state machine without a peer.  A
    // stack that stored headers and had no states passes nothing here.
    if !crate::net::dccp_probe() {
        return false;
    }

    // IPsec: ESP sealing what leaves, the demux recovering it, and the replay
    // window dropping the second copy.  The three are one exchange because a
    // tunnel is broken three ways and each looks like a working one: a
    // protocol number with the plaintext still inside, a cipher that does not
    // round trip through the demux, and a window that lets a repeat through.
    if !crate::net::ipsec_probe() {
        return false;
    }

    // The raw socket: a protocol number instead of a port, a packet this
    // machine sends itself, and the demux handing it back.  The source address
    // on the packet it receives is the stack's, which is what says the header
    // was composed here and not by the caller.
    if !crate::net::raw_probe() {
        return false;
    }

    // The options: a receive buffer and a send buffer set through the same
    // call a program uses, and the two numbers each one governs read back
    // afterwards.  A ring-3 set and get proves the call is wired; this proves
    // the number changed the connection.
    if !crate::net::option_effect_probe() {
        return false;
    }

    // The congestion window: grown by acknowledgements and collapsed by a
    // timeout, on an exchange long enough to see both.  Every other boot
    // exchange finishes before the window matters.
    if !crate::net::congestion_probe() {
        return false;
    }

    // The third of the lease's three states: a broadcast request with no
    // server named, which no boot reaches on its own because a server's
    // default lease is a day.
    crate::net::rebind_probe()
}

/// Ask the wire who holds the gateway's address, and put the answer in the
/// cache.
///
/// This is the exchange the frame path exists for: the transmit chain with a
/// real frame in it, the device's send path, the receive chain, and the
/// device's receive path.  The evidence is the reply's line, and every field
/// on it came out of the reply's bytes.
#[cfg(target_os = "none")]
fn arp_exchange(card: &virtio_net::VirtioNet, mac: [u8; 6]) -> bool {
    // **Submitted, not completed.**  The request goes out and this boot does
    // not wait for the transmit queue to retire it, because the reply is what
    // it wants and the two travel independently: waiting for the send first
    // hides the receive wait entirely, measured, the reply was already in the
    // ring by the time the send finished, so the receive loop took zero turns
    // and could not tell a working message from a poll that never needed one.
    // QEMU's user-mode network can drop this request, so the boot asks more
    // than once.  Measured: one boot in twenty lost the reply on aarch64,
    // and the loss was here rather than in the datagram that follows, which
    // is the exchange a resend was added to first.  The request is the same
    // frame every time, because nothing about the question changes and a
    // second question with a different shape would be a different exchange.
    const ASK_ATTEMPTS: u32 = 3;
    let request = net::arp::request(mac, OUR_PROTOCOL, GATEWAY_PROTOCOL);
    let mut questions_asked = 0;

    let mut frame = [0_u8; virtio_net::RECEIVE_BUFFER_LEN];
    let mut waits = 0;
    // SAFETY: the timer's line is enabled by `tick::bring_up`, which the boot
    // ran before this.
    let frequency = unsafe { arch::timer_frequency() };
    let deadline = answer_deadline();
    for attempt in 0..ASK_ATTEMPTS {
        if let Err(error) = card.submit_frame(&request) {
            arch::serial::write_str("protofire: virtio-net could not send the arp request: ");
            arch::serial::write_str(match error {
                abi::Error::TimedOut => "timed out",
                abi::Error::Busy => "busy",
                abi::Error::DeviceError => "device error",
                _ => "error",
            });
            arch::serial::write_str("\n");
            return false;
        }
        questions_asked += 1;
        // The bound is the deadline, and `waits` is the evidence rather than
        // the bound: it counts the wakes this exchange spent, which a reader
        // reads against the line's own answer.  The count is also the fallback
        // bound on a machine that cannot express a deadline, and only there.
        let attempt_end = (attempt + 1) * (TURNS_FALLBACK + 1);
        loop {
            match card.receive_frame(&mut frame) {
                Ok(Some(length)) => {
                    // A frame that is not the reply is skipped rather than
                    // fatal.  The wire carries strangers' frames, and before
                    // the resend existed this branch was the whole exchange's
                    // verdict: one frame that was not this reply ended the
                    // probe, including a reply to somebody else's question.
                    // Skipping it costs a read, and the frame's own bytes are
                    // still what has to match below.
                    let Some(arp) = net::arp::parse(&frame[..length]) else {
                        continue;
                    };
                    if arp.operation != 2 {
                        continue;
                    }
                    // The wait count is the evidence that the message did the
                    // work: a reply that arrives after one wait was delivered
                    // by the card's interrupt, and one that arrives after many
                    // is the bound's doing.  Printed before the reply's fields
                    // so a reader sees how the frame got here beside what it
                    // says.
                    arch::serial::write_str("protofire: virtio-net waited ");
                    arch::serial::write_u32(waits);
                    arch::serial::write_str(" time(s) for the reply\n");
                    arch::serial::write_str("protofire: virtio-net arp reply ");
                    write_mac(arp.sender_hardware);
                    arch::serial::write_str(" holds ");
                    write_ipv4(arp.sender_protocol);
                    arch::serial::write_str(", asked by ");
                    write_mac(arp.target_hardware);
                    arch::serial::write_str(" for ");
                    write_ipv4(arp.target_protocol);
                    arch::serial::write_str("\n");
                    // The answer goes in the table, and the table is read back
                    // for the same question, the second resolve answers from
                    // the cache, which is the whole reason the answer was kept.
                    // The wire was asked once, and stays asked once for the
                    // rest of the boot: the ping and the datagram that follow
                    // resolve here first.
                    crate::net::arp_learn(arp.sender_protocol, arp.sender_hardware);
                    arch::serial::write_str("protofire: arp cache holds ");
                    write_ipv4(arp.sender_protocol);
                    arch::serial::write_str(" at ");
                    write_mac(arp.sender_hardware);
                    arch::serial::write_str(", the wire asked ");
                    arch::serial::write_u32(questions_asked);
                    arch::serial::write_str(" time(s)\n");
                    if crate::net::arp_hardware_for(GATEWAY_PROTOCOL) == Some(arp.sender_hardware) {
                        arch::serial::write_str("protofire: arp cache answered ");
                        write_ipv4(GATEWAY_PROTOCOL);
                        arch::serial::write_str(" again without the wire\n");
                    }
                    // The reply has to be the answer to the question this boot
                    // asked, or it is a frame from somewhere else that happened
                    // to parse.  Checked rather than assumed: a card that
                    // received its own request would pass every test above.
                    return arp.target_hardware == mac
                        && arp.target_protocol == OUR_PROTOCOL
                        && arp.sender_protocol == GATEWAY_PROTOCOL;
                }
                Ok(None) => {
                    waits += 1;
                    // The deadline ends the exchange, and the turn count only
                    // ends it on a machine whose counter has no rate to give.
                    // Both are checked because either alone is a bug: a count
                    // is not elapsed time, and a deadline needs a rate.
                    if past_deadline(deadline) || (deadline.is_none() && waits >= attempt_end) {
                        // This attempt's budget is spent; the next one asks
                        // again.
                        break;
                    }
                    wait_one_turn(frequency);
                }
                Err(_) => {
                    arch::serial::write_str("protofire: virtio-net receive buffer too small\n");
                    return false;
                }
            }
        }
    }

    arch::serial::write_str("protofire: virtio-net arp request went unanswered after ");
    arch::serial::write_u32(questions_asked);
    arch::serial::write_str(" request(s), ");
    arch::serial::write_u32(waits);
    arch::serial::write_str(" turn(s)\n");
    false
}

/// Ping the gateway: one echo request out, and the reply parsed and matched.
///
/// The exchange proves the IPv4 layer on a machine, which no host test can:
/// the request is built through `net`'s own writers, and the reply that comes
/// back was built by QEMU's user-mode network, a checksum it verified, an
/// identifier and sequence it carried back, and the data it echoed.  A reply
/// that does not match all three is somebody else's packet, and the boot says
/// so instead of claiming the round trip.
///
/// ## Why the wait is bounded the way the ARP exchange's is
///
/// By the machine's own timer, one slice per turn: `wait_for_a_wakeup` does
/// not return without an interrupt, so a card that never answers would sit in
/// the wait for ever on a turn count.  The timer's interrupt is the one that
/// ends a turn where the card's never comes.
#[cfg(target_os = "none")]
fn ping_gateway(card: &virtio_net::VirtioNet, mac: [u8; 6]) -> bool {
    // The gateway's hardware address, from the cache: the exchange's answer
    // being reused, which is the reason it was kept.  A boot that reaches the
    // ping without an ARP reply has no address to send to, and the line says
    // that rather than sending to nobody.
    let Some(gateway_hardware) = crate::net::arp_hardware_for(GATEWAY_PROTOCOL) else {
        arch::serial::write_str("protofire: icmp has no gateway address to ping\n");
        return false;
    };

    const PAYLOAD: &[u8] = b"protofire";
    const IDENTIFIER: u16 = 1;
    const SEQUENCE: u16 = 1;
    let icmp_len = net::icmp::echo_len(PAYLOAD.len());
    let packet_len = netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN + icmp_len;

    // The request: an Ethernet header to the gateway, an IPv4 header to its
    // address, and the echo message in the payload, each layer written at
    // the offset the one before it ended at, which is the wire's own order.
    let mut frame = [0_u8; virtio_net::RECEIVE_BUFFER_LEN];
    net::ethernet::write_header(
        &mut frame,
        gateway_hardware,
        mac,
        net::ethernet::ETHERTYPE_IPV4,
    );
    net::ipv4::write_header(
        &mut frame[netdev::ETHERNET_HEADER_LEN..],
        OUR_PROTOCOL,
        GATEWAY_PROTOCOL,
        net::ipv4::PROTOCOL_ICMP,
        icmp_len,
    );
    net::icmp::write_echo_request(
        &mut frame[netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN..],
        IDENTIFIER,
        SEQUENCE,
        PAYLOAD,
    );

    // A buffer posted **before** the request goes out, for the reason the
    // ARP exchange's was: a real card drops a frame it has nowhere to put,
    // and the reply is the whole point of the send.
    if card.post_receive_buffer().is_err() {
        arch::serial::write_str("protofire: icmp could not post a receive buffer\n");
        return false;
    }
    if let Err(error) = card.submit_frame(&frame[..packet_len]) {
        arch::serial::write_str("protofire: icmp could not send the echo request: ");
        arch::serial::write_str(match error {
            abi::Error::TimedOut => "timed out",
            abi::Error::Busy => "busy",
            abi::Error::DeviceError => "device error",
            _ => "error",
        });
        arch::serial::write_str("\n");
        return false;
    }

    let mut waits = 0;
    // SAFETY: the timer's line is enabled by `tick::bring_up`, which the boot
    // ran before this.
    let frequency = unsafe { arch::timer_frequency() };
    let deadline = answer_deadline();
    loop {
        match card.receive_frame(&mut frame) {
            Ok(Some(length)) => {
                // The buffer the frame came in is spent; the next one to
                // arrive needs another, which is what re-posting here is for.
                let _ = card.post_receive_buffer();
                let frame = &frame[..length];
                // Demux by what the frame says, not by what this loop wants:
                // a frame that is not an IPv4 echo reply is skipped, because
                // the wire carries strangers' frames too and a match that
                // could not refuse one would claim the first thing that
                // parsed.
                if netdev::ethertype(frame) != Some(net::ethernet::ETHERTYPE_IPV4) {
                    continue;
                }
                let Some(packet) = net::ipv4::parse(&frame[netdev::ETHERNET_HEADER_LEN..]) else {
                    continue;
                };
                if packet.header.protocol != net::ipv4::PROTOCOL_ICMP {
                    continue;
                }
                let at = netdev::ETHERNET_HEADER_LEN + packet.payload_at;
                let icmp = &frame[at..at + packet.payload_len];
                let Some(echo) = net::icmp::parse(icmp) else {
                    continue;
                };
                if echo.kind != net::icmp::ECHO_REPLY
                    || echo.identifier != IDENTIFIER
                    || echo.sequence != SEQUENCE
                {
                    continue;
                }
                if icmp[net::icmp::HEADER_LEN..] != *PAYLOAD {
                    continue;
                }
                // The line is the evidence, and every number on it came out
                // of the reply: the address it names, the length it echoed,
                // and the wait that says how the frame got here.
                arch::serial::write_str("protofire: icmp echo reply from ");
                write_ipv4(packet.header.source);
                arch::serial::write_str(", ");
                arch::serial::write_u32(packet.payload_len as u32);
                arch::serial::write_str(" byte(s), waited ");
                arch::serial::write_u32(waits);
                arch::serial::write_str(" time(s)\n");
                return true;
            }
            Ok(None) => {
                waits += 1;
                // The deadline is the bound, and the turn count only a
                // fallback for a machine whose counter has no rate to give.
                if past_deadline(deadline) || (deadline.is_none() && waits > TURNS_FALLBACK) {
                    arch::serial::write_str("protofire: icmp echo request went unanswered after ");
                    arch::serial::write_u32(waits);
                    arch::serial::write_str(" turn(s)\n");
                    return false;
                }
                wait_one_turn(frequency);
            }
            Err(_) => {
                arch::serial::write_str("protofire: icmp receive buffer too small\n");
                return false;
            }
        }
    }
}

/// Send UDP datagrams to a port on the gateway nothing owns, and read the
/// refusal back.
///
/// A port nothing listens on is the one datagram a peer is guaranteed to
/// answer, and the answer is ICMP's port unreachable carrying the original
/// datagram's first bytes, which is how the line proves a peer received a
/// datagram this stack built, parsed its header, and named the port it came
/// from.  The exchange is a real one: the refusal was built by QEMU's
/// user-mode network, and the port it names on the line came out of the
/// embedded original, not out of this boot's own constants alone.
///
/// QEMU's user-mode network can drop the first datagram while the host is
/// busy, even after the ARP and ICMP exchanges immediately before this one
/// succeeded.  A bounded resend keeps the assertion the same: every reply
/// still has to carry this datagram's source port.  It only gives the
/// emulated wire more than one chance to deliver the request.
#[cfg(target_os = "none")]
fn send_udp_probe(card: &virtio_net::VirtioNet, mac: [u8; 6]) -> bool {
    let Some(gateway_hardware) = crate::net::arp_hardware_for(GATEWAY_PROTOCOL) else {
        arch::serial::write_str("protofire: udp has no gateway address to send to\n");
        return false;
    };

    const PAYLOAD: &[u8] = b"protofire";
    const OUR_PORT: u16 = 40000;
    const THEIR_PORT: u16 = 8612;
    const SEND_ATTEMPTS: u32 = 3;
    let udp_len = net::udp::datagram_len(PAYLOAD.len());
    let packet_len = netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN + udp_len;

    // The datagram: Ethernet to the gateway, IPv4 to its address, and the
    // datagram in the payload, the same three layers the ping wrote, with
    // UDP's pseudo-header checksum in the place ICMP's message checksum was.
    let mut outbound = [0_u8; virtio_net::RECEIVE_BUFFER_LEN];
    net::ethernet::write_header(
        &mut outbound,
        gateway_hardware,
        mac,
        net::ethernet::ETHERTYPE_IPV4,
    );
    net::ipv4::write_header(
        &mut outbound[netdev::ETHERNET_HEADER_LEN..],
        OUR_PROTOCOL,
        GATEWAY_PROTOCOL,
        net::ipv4::PROTOCOL_UDP,
        udp_len,
    );
    net::udp::write_datagram(
        &mut outbound[netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN..],
        OUR_PROTOCOL,
        GATEWAY_PROTOCOL,
        OUR_PORT,
        THEIR_PORT,
        PAYLOAD,
    );

    let mut waits = 0;
    // SAFETY: the timer's line is enabled by `tick::bring_up`, which the boot
    // ran before this.
    let frequency = unsafe { arch::timer_frequency() };
    let deadline = answer_deadline();
    if card.post_receive_buffer().is_err() {
        arch::serial::write_str("protofire: udp could not post a receive buffer\n");
        return false;
    }
    for attempt in 0..SEND_ATTEMPTS {
        if let Err(error) = card.submit_frame(&outbound[..packet_len]) {
            arch::serial::write_str("protofire: udp could not send the datagram: ");
            arch::serial::write_str(match error {
                abi::Error::TimedOut => "timed out",
                abi::Error::Busy => "busy",
                abi::Error::DeviceError => "device error",
                _ => "error",
            });
            arch::serial::write_str("\n");
            return false;
        }

        // The deadline is the bound and `waits` is the evidence, for the reason
        // the ARP exchange's comment gives.  The count is the fallback bound
        // only on a machine that cannot express a deadline.
        let attempt_end = (attempt + 1) * (TURNS_FALLBACK + 1);
        let mut frame = [0_u8; virtio_net::RECEIVE_BUFFER_LEN];
        // Frames this attempt may read that are not the reply.  `waits` bounds
        // the silent case and cannot bound this one: a wire that keeps sending
        // strangers' frames never increments it, so the loop below would spin
        // for ever without ever reaching a wait.  The limit is per attempt and
        // generous, because the ring holds the boot's own traffic as well.
        const STRANGER_FRAMES: u32 = 256;
        let mut strangers = 0;
        loop {
            match card.receive_frame(&mut frame) {
                Ok(Some(length)) => {
                    // No buffer is re-posted here.  `receive_frame` posts one
                    // as it hands the frame over, which is the driver's own
                    // invariant: "one buffer in, one buffer back".  A caller
                    // that posted here as well would grow the ring by one
                    // buffer per frame read, and the count the boot made would
                    // stop being the count the card holds.
                    strangers += 1;
                    if strangers > STRANGER_FRAMES {
                        break;
                    }
                    let frame = &frame[..length];
                    if netdev::ethertype(frame) != Some(net::ethernet::ETHERTYPE_IPV4) {
                        continue;
                    }
                    let Some(packet) = net::ipv4::parse(&frame[netdev::ETHERNET_HEADER_LEN..])
                    else {
                        continue;
                    };
                    if packet.header.protocol != net::ipv4::PROTOCOL_ICMP {
                        continue;
                    }
                    let at = netdev::ETHERNET_HEADER_LEN + packet.payload_at;
                    let icmp = &frame[at..at + packet.payload_len];
                    let Some(message) = net::icmp::parse(icmp) else {
                        continue;
                    };
                    if message.kind != net::icmp::DESTINATION_UNREACHABLE
                        || message.code != net::icmp::PORT_UNREACHABLE
                    {
                        continue;
                    }
                    // The original datagram the error carries names the
                    // sender this stack claimed to be: its IPv4 header
                    // parses, and the UDP header inside it answers the port
                    // the datagram was sent from.  A refusal about somebody
                    // else's datagram is not this boot's evidence.
                    let original = &icmp[net::icmp::ORIGINAL_DATAGRAM_AT..];
                    let Some(embedded) = net::ipv4::parse(original) else {
                        continue;
                    };
                    let Some(datagram) = net::udp::parse(
                        &original[embedded.payload_at..],
                        embedded.header.source,
                        embedded.header.destination,
                    ) else {
                        continue;
                    };
                    if datagram.source_port != OUR_PORT {
                        continue;
                    }
                    arch::serial::write_str("protofire: udp sent from port ");
                    arch::serial::write_u32(OUR_PORT as u32);
                    arch::serial::write_str(", refused by ");
                    write_ipv4(packet.header.source);
                    arch::serial::write_str(": port unreachable, waited ");
                    arch::serial::write_u32(waits);
                    arch::serial::write_str(" time(s)\n");
                    return true;
                }
                Ok(None) => {
                    waits += 1;
                    if past_deadline(deadline) || (deadline.is_none() && waits >= attempt_end) {
                        break;
                    }
                    wait_one_turn(frequency);
                }
                Err(_) => {
                    arch::serial::write_str("protofire: udp receive buffer too small\n");
                    return false;
                }
            }
        }
    }

    arch::serial::write_str("protofire: udp datagram went unanswered after ");
    arch::serial::write_u32(waits);
    arch::serial::write_str(" turn(s)\n");
    false
}

/// Spend one bounded turn waiting for a frame: arm the machine's timer for a
/// slice, then stop this core until an interrupt ends it.
///
/// ## Why the wait is bounded this way at all
///
/// The first version of the ARP exchange counted turns and stopped after a
/// `WAIT_LIMIT` of them, which is not a bound at all: `wait_for_a_wakeup`
/// does not return until an interrupt arrives, so a card that never sent one
/// left the count at 1 and the boot in the wait for ever, measured, the
/// checker's own timeout was what ended that boot.  So each turn arms the
/// machine's timer for a slice and the interrupt that ends the wait is either
/// the card's, which is the one that matters, or the timer's, which is a turn
/// spent and nothing more.  The loop re-checks the ring after every wake, so a
/// wake from the timer or an IPI costs a turn and nothing else.
///
/// ## What a turn is *not*
///
/// A turn is not a fixed duration, and counting them is not a bound on
/// elapsed time.  Every interrupt on this CPU ends a turn: the card's, the
/// timer's, another CPU's wake IPI, and the scheduler's own preemption tick.
/// Under load the last two arrive often enough that a loop counting turns
/// spends its whole budget in milliseconds.  Measured on aarch64 with eight
/// cores busy: the ARP exchange exhausted 123 turns in **4.3 milliseconds**
/// and failed 3 boots in 8, while its own comment claimed two seconds.  So the
/// bound a probe is given is a deadline on [`arch::timer_counter`], and a turn
/// is only how the wait sleeps between looks.
#[cfg(target_os = "none")]
fn wait_one_turn(frequency: Option<u64>) {
    if let Some(frequency) = frequency {
        // SAFETY: the timer's line is enabled, which is `arm_timer`'s
        // contract; the boot brought the timer up before this ran.
        unsafe { arch::arm_timer(frequency, TURN_US) };
    }
    arch::wait_for_a_wakeup();
}

/// The deadline a probe's answer has to arrive by, on the machine's counter.
///
/// A counter reading rather than a duration because the loop compares readings:
/// converting once here is what makes every comparison an integer one.
///
/// The rate is [`arch::clock_frequency`], which is the **counter's** rate, and
/// not [`arch::timer_frequency`], which is the timer's.  They are the same
/// number on aarch64 and riscv64 and are deliberately different on x86_64,
/// where the timer is the local APIC's countdown and the counter is the
/// timestamp counter: converting with the APIC's rate would put the deadline
/// at a fraction of the budget, and the exchange would fail faster the faster
/// the machine is.  It is the same rate [`crate::time::now`] divides by.
///
/// `None` when the machine cannot say how fast its counter moves, which is a
/// machine where no bound can be expressed at all; the caller then falls back
/// to the turn count, and says so.
#[cfg(target_os = "none")]
fn answer_deadline() -> Option<u64> {
    // SAFETY: reads the machine's clock rate, which the boot measured before
    // any program ran and nothing writes afterwards.
    let rate = unsafe { arch::clock_frequency() }?;
    if rate == 0 {
        return None;
    }
    // SAFETY: a counter read with no side effect; the counter has been running
    // since the machine powered on.
    let now = unsafe { arch::timer_counter() };
    // The conversion is the machine's, and a slice longer than the counter can
    // express is clamped there rather than wrapping here.
    let mut budget = arch::ticks_for_microseconds(rate, WAIT_BUDGET_US);
    // A rate this machine reported and a budget this big should never produce
    // zero, and a zero budget is a deadline of "now": an exchange that had not
    // started would be over before its first frame.  The floor states that.
    if budget == 0 {
        budget = 1;
    }
    Some(deadline_from(now, budget))
}

/// Whether a probe's deadline has passed, by the machine's counter.
///
/// A saturating subtraction rather than `now >= deadline`: a counter that went
/// backwards is a machine whose deadline is meaningless, and "not yet" is the
/// answer that waits rather than the one that fails a working exchange.
#[cfg(target_os = "none")]
fn past_deadline(deadline: Option<u64>) -> bool {
    let Some(deadline) = deadline else {
        return false;
    };
    // SAFETY: read-only; the counter has been running since the boot.
    let now = unsafe { arch::timer_counter() };
    reached(deadline, now)
}

/// The last counter reading a probe's answer may arrive by.
///
/// Pure, so a host can pin the arithmetic: `now` is a counter reading and
/// `budget` is how many ticks the wait is worth.  Saturating on both ends
/// because a counter near `u64::MAX` is a machine that has been running a long
/// time and wrapping here would turn the longest wait into the shortest one.
///
/// The history this pins: the wait used to be bounded by a **count of turns**,
/// which is not elapsed time.  Every interrupt on the CPU ends a turn, and
/// under load the timer's tick and other CPUs' wakes arrive often enough that a
/// whole budget was spent in milliseconds.  Measured on aarch64 with eight
/// cores busy: `123 turn(s)` in 4.3 ms against a comment claiming two seconds,
/// failing 3 of 8 boots.  A deadline in counter ticks is the bound the exchange
/// wanted.
///
/// `any(test, ...)` because the only caller is the bare-metal wait: on the host
/// there is no counter and nothing to bound, and the function is compiled for
/// the tests below that pin its arithmetic.
#[cfg(any(test, target_os = "none"))]
fn deadline_from(now: u64, budget: u64) -> u64 {
    now.saturating_add(budget)
}

/// Whether `now` has reached `deadline`.
///
/// A separate function because the answer is the whole loop's exit condition
/// and because "the counter went backwards" needs a stated answer: `now <
/// deadline` is not a wrap, it is a machine whose deadline is ahead of it, and
/// the wait continues.  A counter that wrapped to a small number looks the same
/// and also continues, which is the safe direction: the next turn's read either
/// returns a large number and ends the wait, or the timer's own slice bounds
/// it.  Compiled for the host for the reason [`deadline_from`] gives.
#[cfg(any(test, target_os = "none"))]
fn reached(deadline: u64, now: u64) -> bool {
    now >= deadline
}

/// Write six bytes as an address a reader recognizes.
///
/// Two hex digits per octet, through `write_str`, which is what the rest of the
/// boot uses and what keeps a line in one buffer: `write_byte` goes straight to
/// the UART on x86_64, so a line that mixed the two came out with the address's
/// digits ahead of the text before them.
/// Write an IPv4 address as four dot-separated octets.
#[cfg(target_os = "none")]
fn write_protocol(address: [u8; 4]) {
    for (index, byte) in address.iter().enumerate() {
        if index != 0 {
            arch::serial::write_str(".");
        }
        arch::serial::write_u32(*byte as u32);
    }
}

#[cfg(target_os = "none")]
fn write_mac(mac: [u8; 6]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for (index, byte) in mac.iter().enumerate() {
        if index != 0 {
            arch::serial::write_str(":");
        }
        let pair = [
            DIGITS[(byte >> 4) as usize] as char,
            DIGITS[(byte & 0x0F) as usize] as char,
        ];
        arch::serial::write_str(pair.iter().collect::<alloc::string::String>().as_str());
    }
}

/// Write four bytes as a dotted quad, which is how the request carries them.
#[cfg(target_os = "none")]
fn write_ipv4(address: [u8; 4]) {
    for (index, byte) in address.iter().enumerate() {
        if index != 0 {
            arch::serial::write_str(".");
        }
        arch::serial::write_u32(*byte as u32);
    }
}

#[cfg(test)]
mod tests {
    //! The deadline arithmetic, which is the part a probe's bound is made of.
    //!
    //! A probe's waits are a machine read and a comparison, and the comparison
    //! is where the bound was wrong: the exchange used to be bounded by a count
    //! of wakes, which is not elapsed time.  The two functions below are the
    //! arithmetic that replaced it, and they are pure so a host can pin them
    //! without a counter.

    use super::deadline_from;
    use super::reached;

    /// A deadline is the reading plus the budget, and not the budget itself.
    ///
    /// The defect this replaced compared a **count of wakes** against a count,
    /// so a busy machine satisfied it in milliseconds.  A deadline that was
    /// the budget alone, rather than the reading plus it, would be a reading in
    /// the past on any machine that had been up for the budget's worth of
    /// ticks, which is every machine by the time a probe runs.
    #[test]
    fn a_deadline_is_the_reading_plus_the_budget() {
        assert_eq!(deadline_from(1_000, 500), 1_500);
        assert_eq!(deadline_from(0, 1), 1);
    }

    /// A reading at or past the deadline has reached it, and one before it has
    /// not.
    ///
    /// The boundary is inclusive on purpose: a probe that armed its budget
    /// exactly is a probe that waited its whole budget, and the next turn would
    /// be the first one past it.
    #[test]
    fn a_reading_at_the_deadline_has_reached_it() {
        assert!(!reached(1_500, 1_499));
        assert!(reached(1_500, 1_500));
        assert!(reached(1_500, 1_501));
    }

    /// A counter that has nearly wrapped saturates instead of wrapping.
    ///
    /// `u64::MAX - 1` plus a budget of two would wrap to one, which is a
    /// deadline the very next read passes: the longest possible wait would
    /// become the shortest.  Saturation makes it the last reading the counter
    /// has, which is the largest wait the type can express.
    #[test]
    fn a_deadline_near_the_end_of_the_counter_saturates() {
        assert_eq!(deadline_from(u64::MAX - 1, 2), u64::MAX);
        assert_eq!(deadline_from(u64::MAX, 1), u64::MAX);
    }
}
