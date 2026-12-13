//! kernel/src/net/probes/security.rs
//!
//! The security probes: boot-time exchanges that prove this layer on a machine.
//!
//! One group per file, because a probe is an exchange a reader follows
//! end to end, and twenty-three of them in one file was a list rather
//! than a document.

use alloc::sync::Arc;

use super::card::RecordingCard;
use crate::net::core::INTERFACE;
use crate::net::core::bind_udp;
use crate::net::core::deliver_udp;
use crate::net::core::send_datagram;
use crate::net::ipsec::ipsec_add_sa;
use crate::net::ipsec::ipsec_add_sp;
use crate::net::ipsec::ipsec_del_sa;
use crate::net::ipsec::ipsec_del_sp;
use crate::net::ipsec::ipsec_open;
use crate::net::ipsec::ipsec_status;

/// Prove that ESP encrypts what leaves and recovers it on arrival, and that a
/// repeat of one packet does not arrive twice.
///
/// Three facts, because ESP is broken three ways and each looks like a working
/// tunnel through a different window.  The frame the card is given must not
/// **contain** the plaintext: a stack that set the protocol number to ESP and
/// sent the datagram unchanged is a stack whose peer decrypts garbage, and a
/// counter saying "encrypted 1" would not show it.  The demux must **recover**
/// the exact bytes: a round trip through the seal and open is a host test, and
/// through the demux is the wiring.  And the same frame delivered twice must
/// produce **one** delivery: the replay window is what makes ESP a protocol and
/// not a cipher.
pub fn ipsec_probe() -> bool {
    const PORT: u16 = 9_108;
    const SPI: u32 = 0x0000_2A2A;
    const PAYLOAD: &[u8] = b"secret";

    let local = {
        let interface = INTERFACE.lock();
        let Some(interface) = interface.as_ref() else {
            return false;
        };
        interface.protocol
    };
    // A destination that is **not** this machine, so the frame reaches the card
    // the probe reads.  A send to the loopback is a send the stack delivers
    // itself, and the sealed bytes it would produce are never composed into a
    // frame: ESP is proven on the wire or not at all.
    let peer = [10, 0, 2, 2];

    // An association and a policy that protects every packet leaving this
    // machine for the peer.
    let mut sa = abi::network::IpsecSaDef {
        flags: 0,
        spi: SPI,
        mode: abi::network::IPSEC_MODE_TRANSPORT,
        proto: abi::network::IPSEC_PROTO_ESP,
        aead_algo: abi::network::IPSEC_AEAD_AES128_GCM,
        auth_algo: 0,
        enc_key_len: 16,
        auth_key_len: 0,
        enc_key: [0; 32],
        auth_key: [0; 32],
        salt: [0; 12],
        src_addr: [0; 4],
        dst_addr: [0; 4],
        tunnel_src: [0; 4],
        tunnel_dst: [0; 4],
        lifetime_bytes: 0,
        lifetime_ticks: 0,
    };
    for (index, byte) in sa.enc_key[..16].iter_mut().enumerate() {
        *byte = (index as u8).wrapping_mul(7).wrapping_add(3);
    }
    sa.salt[..4].copy_from_slice(&[0x5A, 0x5B, 0x5C, 0x5D]);
    let Ok(association) = ipsec_add_sa(&sa) else {
        return false;
    };
    let policy = abi::network::IpsecSpDef {
        flags: 0,
        action: abi::network::IPSEC_ACTION_PROTECT,
        direction: abi::network::IPSEC_DIR_BOTH,
        protocol: u32::from(net::ipv4::PROTOCOL_UDP),
        src_addr: [0; 4],
        src_prefix: 0,
        dst_addr: [0; 4],
        dst_prefix: 0,
        src_port: 0,
        dst_port: PORT as u32,
        sa_id: association,
        reserved: 0,
    };
    if ipsec_add_sp(&policy).is_err() {
        let _ = ipsec_del_sa(SPI);
        return false;
    }

    // A bound port to receive what the demux recovers.
    let Ok(socket) = bind_udp(PORT) else {
        let _ = ipsec_del_sa(SPI);
        return false;
    };

    // The sending half, through the real send path but against a card that
    // records: what the wire would carry is what this reads.
    let recorded = Arc::new(RecordingCard::new());
    let original = {
        let mut interface = INTERFACE.lock();
        let Some(interface) = interface.as_mut() else {
            let _ = ipsec_del_sa(SPI);
            return false;
        };
        let original = interface.card.clone();
        interface.card = recorded.clone();
        original
    };
    // The route to `peer` goes through the gateway, and a frame with no
    // hardware address is a frame the card cannot carry: the cache entry is
    // made up, exactly as the route probe's is.
    {
        let mut interface = INTERFACE.lock();
        if let Some(interface) = interface.as_mut() {
            interface
                .arp
                .learn(interface.gateway, [0x02, 0, 0, 0, 0, 0x03]);
        }
    }
    let sent = send_datagram(net::address::Address::V4(peer), PORT, PORT, PAYLOAD).is_ok();
    {
        let mut interface = INTERFACE.lock();
        if let Some(interface) = interface.as_mut() {
            interface.card = original;
        }
    }

    let frames = recorded.frames();
    let frame = frames.first();
    let protocol = frame.map(|frame| frame[netdev::ETHERNET_HEADER_LEN + 9]);
    let carries_plaintext = frame
        .map(|frame| frame.windows(PAYLOAD.len()).any(|window| window == PAYLOAD))
        .unwrap_or(true);

    // The receiving half: the ESP payload the card was given goes through
    // `ipsec_open` and then through `deliver_udp`, which is what the demux does
    // with a packet that is this machine's.  The demux's own entry point is not
    // used because its first check is `is_for`, and the frame was addressed to
    // the peer on purpose: what a receiver does with a protected packet is
    // decapsulate it, and the address check happened before the packet was this
    // machine's to read.
    let mut first_delivery = 0;
    let mut second_delivery = 0;
    if let Some(frame) = frame {
        let payload = &frame[netdev::ETHERNET_HEADER_LEN + net::ipv4::HEADER_LEN..];
        if let Some((inner, next_header)) = ipsec_open(payload)
            && next_header == net::ipv4::PROTOCOL_UDP
            && inner.len() >= net::udp::HEADER_LEN
        {
            let data = &inner[net::udp::HEADER_LEN..];
            let _ = deliver_udp(
                net::address::Address::V4(local),
                PORT,
                net::address::Address::V4(peer),
                PORT,
                data,
            );
        }
        first_delivery = socket
            .try_recv(&mut [0_u8; 32])
            .ok()
            .flatten()
            .map(|(_, _, count)| count)
            .unwrap_or(0);
        // The same payload again: the replay window must refuse it, and the
        // queue must stay empty.
        let _ = ipsec_open(payload);
        second_delivery = socket
            .try_recv(&mut [0_u8; 32])
            .ok()
            .flatten()
            .map(|(_, _, count)| count)
            .unwrap_or(0);
    }

    let statistics = ipsec_status();
    let _ = ipsec_del_sa(SPI);
    let _ = ipsec_del_sp(1);

    // `statistics` is `(policies, associations, sealed, opened, integrity,
    // replay)`.
    let correct = sent
        && protocol == Some(net::ipv4::PROTOCOL_ESP)
        && !carries_plaintext
        && first_delivery == PAYLOAD.len()
        && second_delivery == 0
        && statistics.2 >= 1
        && statistics.3 >= 1
        && statistics.5 >= 1;
    arch::serial::write_str("protofire: esp sealed ");
    arch::serial::write_u32(statistics.2 as u32);
    arch::serial::write_str(", opened ");
    arch::serial::write_u32(statistics.3 as u32);
    arch::serial::write_str(", the wire carried ");
    arch::serial::write_str(if carries_plaintext {
        "PLAINTEXT"
    } else {
        "ciphertext"
    });
    arch::serial::write_str(", and the replay ");
    arch::serial::write_u32(second_delivery as u32);
    arch::serial::write_str(if correct {
        " byte(s)\n"
    } else {
        ", MISMATCH\n"
    });
    correct
}

/// Prove that TLS 1.3's protocol half runs: a handshake between two endpoints
/// in this machine, and a record each way afterwards.
///
/// There is no TLS peer here and there cannot be one: QEMU's user-mode network
/// answers ARP, ICMP and UDP, and it does not terminate TLS.  So this probe
/// does the one thing that is available and honest: it runs **both sides** of a
/// TLS 1.3 handshake against each other, with a real X25519 exchange, the
/// ladder of RFC 8446 §7.1, and each side verifying the other's Finished.
///
/// What that proves is that the two sides **agree**: one schedule derived
/// twice from one exchange and one transcript, a Finished each side accepts,
/// and records both ways.  What it cannot prove is that a wrong side is
/// **refused**, because both sides here are right: the rejection half is
/// `a_forged_finished_does_not_verify` and the record layer's tag tests, which
/// are host tests, and a boot that printed a rejection line would be a boot
/// whose rejection path ran only under a mutation.  And it does not prove the
/// syscall's connection to a server, because there is none.  `docs/status.md`
/// says all three.
///
/// ## Why every exit prints which one it was
///
/// This probe answers one bool, and its caller stops the whole network chain on
/// a false.  A silent `return false` is therefore a boot that stops with no
/// line naming the step, and a reader cannot distinguish it from a probe that
/// never ran: the only visible symptom is a line missing forty steps later,
/// which is the shape that made the network hunt hard to read.  So each
/// branch names itself, and the two that used to fold
/// distinct failures into an empty value (`write_record` and `read_record`
/// joined by `.ok()`) now say which of the pair refused.
pub fn tls_probe() -> bool {
    use net::tls;

    // Two offers, one each, and the hello both sides hash.
    let (client_offer, client_secret) = tls::Offer::generate([1_u8; 32]);
    let (server_offer, server_secret) = tls::Offer::generate([2_u8; 32]);
    let client_hello = tls::write_handshake(
        tls::HANDSHAKE_CLIENT_HELLO,
        &tls::client_hello_body(&client_offer, Some("example.test")),
    );
    let server_hello = {
        let mut body = alloc::vec![0; 35 + 2 + 1 + 2 + 40];
        body[..2].copy_from_slice(&tls::LEGACY_VERSION.to_be_bytes());
        body[2..34].copy_from_slice(&server_offer.random);
        body[34] = 0;
        body[35..37].copy_from_slice(&tls::Suite::Aes128GcmSha256.code().to_be_bytes());
        body[37] = 0;
        body[38..40].copy_from_slice(&40_u16.to_be_bytes());
        body[40..42].copy_from_slice(&0x0033_u16.to_be_bytes());
        body[42..44].copy_from_slice(&36_u16.to_be_bytes());
        body[44..46].copy_from_slice(&tls::GROUP_X25519.to_be_bytes());
        body[46..48].copy_from_slice(&32_u16.to_be_bytes());
        body[48..80].copy_from_slice(&server_offer.key);
        tls::write_handshake(tls::HANDSHAKE_SERVER_HELLO, &body)
    };

    let mut transcript = tls::Transcript::new();
    transcript.add(&client_hello);
    transcript.add(&server_hello);

    // Every exit below **says which one it was**.  This probe answers one bool
    // and its caller stops the network chain on a false, so a silent `return
    // false` here is a boot that stops with no line naming the step, and a
    // reader cannot tell it from a probe that never ran.  That is not
    // hypothetical: a hunt for an aarch64 fault spent most of its time here,
    // because six branches returned false in silence and the only visible
    // symptom was a missing line forty steps later.
    let Ok(client_shared) = tls::shared_secret(&client_secret, &server_offer.key) else {
        arch::serial::write_str("protofire: tls probe: the client's shared secret was refused\n");
        return false;
    };
    let Ok(server_shared) = tls::shared_secret(&server_secret, &client_offer.key) else {
        arch::serial::write_str("protofire: tls probe: the server's shared secret was refused\n");
        return false;
    };
    // Both sides derive from the same secret, because keygen is deterministic,
    // so an inequality here is one call answering two ways.  It was a real
    // symptom once, and the line says so rather than being a bare false.
    if client_shared != server_shared {
        arch::serial::write_str("protofire: tls probe: the two sides derived different secrets\n");
        return false;
    }

    let client_schedule = tls::Schedule::new(client_shared, transcript.hash(), [0; 32]);
    let server_schedule = tls::Schedule::new(server_shared, transcript.hash(), [0; 32]);

    // The server's Finished, sealed under its handshake keys and opened by the
    // client.
    let mut server_write = tls::Keys::from_secret(
        &server_schedule.server_handshake(),
        tls::Suite::Aes128GcmSha256,
    );
    let mut client_read = tls::Keys::from_secret(
        &server_schedule.server_handshake(),
        tls::Suite::Aes128GcmSha256,
    );
    let server_finished = tls::write_handshake(
        tls::HANDSHAKE_FINISHED,
        &tls::finished_value(&server_schedule.finished_key(true), &transcript.hash()),
    );
    let Ok(record) = tls::write_record(tls::CONTENT_HANDSHAKE, &mut server_write, &server_finished)
    else {
        arch::serial::write_str("protofire: tls probe: sealing the Finished failed\n");
        return false;
    };
    let Ok((plaintext, content_type, _)) = tls::read_record(&mut client_read, &record) else {
        arch::serial::write_str("protofire: tls probe: opening the Finished's record failed\n");
        return false;
    };
    let Ok((messages, _)) = tls::read_handshakes(&plaintext) else {
        arch::serial::write_str("protofire: tls probe: the opened plaintext is not handshakes\n");
        return false;
    };
    // The Finished check is its own value, and it is the one the line reports:
    // a `verified` that also carried the content type would be true when the
    // record parsed and the MAC was never compared.
    let finished_ok = messages.len() == 1
        && messages[0].kind == tls::HANDSHAKE_FINISHED
        && tls::verify_finished(
            &client_schedule.finished_key(true),
            &transcript.hash(),
            &messages[0].body,
        );
    let verified = content_type == tls::CONTENT_HANDSHAKE && finished_ok;

    // The application keys, and one record each way under them.  Each step
    // says which one failed rather than folding both into an empty result: a
    // write that could not seal and a read that could not open are different
    // defects, and `.ok()` over the pair reports them as the same nothing.
    transcript.add(&server_finished);
    let client_app = tls::Schedule::new(client_shared, transcript.hash(), transcript.hash());
    let server_app = tls::Schedule::new(server_shared, transcript.hash(), transcript.hash());
    let mut client_write = tls::Keys::from_secret(
        &client_app.client_application(),
        tls::Suite::Aes128GcmSha256,
    );
    let mut server_read = tls::Keys::from_secret(
        &server_app.client_application(),
        tls::Suite::Aes128GcmSha256,
    );
    let carried =
        match tls::write_record(tls::CONTENT_APPLICATION_DATA, &mut client_write, b"hello") {
            Ok(record) => match tls::read_record(&mut server_read, &record) {
                Ok((plaintext, _, _)) => plaintext,
                Err(_) => {
                    arch::serial::write_str(
                        "protofire: tls probe: the peer could not open the application record\n",
                    );
                    return false;
                }
            },
            Err(_) => {
                arch::serial::write_str(
                    "protofire: tls probe: the client could not seal an application record\n",
                );
                return false;
            }
        };

    // The line reports both numbers and the verdict, and `verified no` is
    // itself the diagnosis: a Finished that did not verify means the two sides
    // disagreed about the schedule or the transcript, which the two shared
    // secrets being equal has already ruled out.  A `carried` that is short is
    // the record layer's answer and the count says how short.
    let correct = verified && carried == b"hello";
    arch::serial::write_str("protofire: tls handshake finished verified ");
    arch::serial::write_str(if verified { "yes" } else { "no" });
    arch::serial::write_str(", and carried ");
    arch::serial::write_u32(carried.len() as u32);
    arch::serial::write_str(" byte(s) under the application keys");
    arch::serial::write_str(if correct { "\n" } else { ", MISMATCH\n" });
    correct
}
