//! user_abi/src/records.rs
//!
//! The read-back side of the ABI's records: a program asks the kernel for a
//! `NetworkStatus` or an `AbiInfo` and gets bytes, and these are the helpers
//! that turn those bytes into fields without naming the kernel.
//!
//! The sizes come from the ABI's own types, so a record that grows on one
//! side of the boundary changes both builds rather than letting a program
//! read its neighbour's word.

/// A `NetworkStatus` record is a word of state and fourteen address bytes.
pub const NETWORK_STATUS_BYTES: usize = core::mem::size_of::<abi::network::NetworkStatusRecord>();

/// The size of the `sockaddr_in` record `GetSockName` and `GetPeerName`
/// write, derived from the ABI's own type rather than restated.
pub const SOCKADDR_IN_BYTES: usize = abi::network::SOCKADDR_IN_SIZE;

/// The family word of a `sockaddr_in` record, in the host's byte order.
pub fn sockaddr_family(record: &[u8]) -> u16 {
    u16::from_ne_bytes([
        record[abi::network::SOCKADDR_IN_FAMILY_OFFSET],
        record[abi::network::SOCKADDR_IN_FAMILY_OFFSET + 1],
    ])
}

/// The port of a `sockaddr_in` record, read back out of network order into the
/// host's.
pub fn sockaddr_port(record: &[u8]) -> u16 {
    u16::from_be_bytes([
        record[abi::network::SOCKADDR_IN_PORT_OFFSET],
        record[abi::network::SOCKADDR_IN_PORT_OFFSET + 1],
    ])
}

/// The address of a `sockaddr_in` record.
pub fn sockaddr_address(record: &[u8]) -> [u8; 4] {
    let at = abi::network::SOCKADDR_IN_ADDRESS_OFFSET;
    [record[at], record[at + 1], record[at + 2], record[at + 3]]
}

pub const IPV6_STATUS_BYTES: usize = core::mem::size_of::<abi::network::Ipv6StatusRecord>();

/// An `AbiInfo` record is two words.
pub const ABI_INFO_BYTES: usize = core::mem::size_of::<abi::AbiInfo>();

/// A `TimeRecord` is two words.
pub const TIME_RECORD_BYTES: usize = core::mem::size_of::<abi::time::TimeRecord>();

/// A `UdpSender6Record` is a sixteen-byte address and a word of port.
pub const UDP_SENDER6_RECORD_BYTES: usize = core::mem::size_of::<abi::network::UdpSender6Record>();

/// A filled `UdpSender6Record`, read back: where the datagram came from.
#[cfg(target_os = "none")]
pub fn sender6_record(record: &[u8; UDP_SENDER6_RECORD_BYTES]) -> ([u8; 16], usize) {
    let mut address = [0_u8; 16];
    address.copy_from_slice(&record[..16]);
    let port = usize::from_le_bytes(
        record[16..16 + core::mem::size_of::<usize>()]
            .try_into()
            .expect("the port word"),
    );
    (address, port)
}

/// A `UdpSenderRecord` is two words: the address, then the port.
pub const UDP_SENDER_RECORD_BYTES: usize = core::mem::size_of::<abi::network::UdpSenderRecord>();

/// A filled `UdpSenderRecord`, read back: where the datagram came from, as
/// the four bytes the wire carries and the port they name.
#[cfg(target_os = "none")]
pub fn sender_record(record: &[u8; UDP_SENDER_RECORD_BYTES]) -> ([u8; 4], usize) {
    let mut address = [0u8; 8];
    let mut port = [0u8; 8];
    address.copy_from_slice(&record[..8]);
    port.copy_from_slice(&record[8..]);
    (
        abi::network::unpack_address(usize::from_le_bytes(address)),
        usize::from_le_bytes(port),
    )
}

/// A filled `NetworkStatus` record, read back: the state word, the card's
/// hardware address, its protocol address, and the gateway.
#[cfg(target_os = "none")]
pub fn network_record(record: &[u8; NETWORK_STATUS_BYTES]) -> (usize, [u8; 6], [u8; 4], [u8; 4]) {
    let mut state_bytes = [0u8; 8];
    state_bytes.copy_from_slice(&record[..8]);
    let mut hardware = [0u8; 6];
    hardware.copy_from_slice(&record[8..14]);
    let mut protocol = [0u8; 4];
    protocol.copy_from_slice(&record[14..18]);
    let mut gateway = [0u8; 4];
    gateway.copy_from_slice(&record[18..22]);
    (
        usize::from_le_bytes(state_bytes),
        hardware,
        protocol,
        gateway,
    )
}

/// The three words and two addresses of an `Ipv6Status` record.
///
/// The addresses are at the offsets `abi::network` names, not at a
/// hand-counted position: the record is `repr(C)` and this is the other side
/// of that boundary, so the two must agree or a program reads its neighbour
/// count out of an address.
#[cfg(target_os = "none")]
pub fn ipv6_status_record(
    record: &[u8; IPV6_STATUS_BYTES],
) -> (usize, usize, usize, [u8; 16], [u8; 16]) {
    let mut state = [0u8; 8];
    state.copy_from_slice(&record[..8]);
    let mut has_global = [0u8; 8];
    has_global.copy_from_slice(&record[8..16]);
    let mut neighbours = [0u8; 8];
    neighbours.copy_from_slice(&record[16..24]);
    let mut link_local = [0u8; 16];
    link_local.copy_from_slice(
        &record[abi::network::IPV6_STATUS_LINK_LOCAL_OFFSET
            ..abi::network::IPV6_STATUS_LINK_LOCAL_OFFSET + 16],
    );
    let mut global = [0u8; 16];
    global.copy_from_slice(
        &record
            [abi::network::IPV6_STATUS_GLOBAL_OFFSET..abi::network::IPV6_STATUS_GLOBAL_OFFSET + 16],
    );
    (
        usize::from_le_bytes(state),
        usize::from_le_bytes(has_global),
        usize::from_le_bytes(neighbours),
        link_local,
        global,
    )
}

/// The two words of a `TimeRecord`: seconds, then nanoseconds.
#[cfg(target_os = "none")]
pub fn time_words(record: &[u8; TIME_RECORD_BYTES]) -> (usize, usize) {
    let mut seconds = [0u8; 8];
    let mut nanoseconds = [0u8; 8];
    seconds.copy_from_slice(&record[..8]);
    nanoseconds.copy_from_slice(&record[8..]);
    (
        usize::from_le_bytes(seconds),
        usize::from_le_bytes(nanoseconds),
    )
}

/// The two words of an `AbiInfo`: the slot count and the frozen count.
///
/// The record carried a version word until the manifest became the version,
/// and that word is gone: a version string is not a `usize`, and a program
/// that needs to compare versions reads it from `/proc/version` rather than
/// taking a release string apart in a register.
#[cfg(target_os = "none")]
pub fn abi_words(record: &[u8; ABI_INFO_BYTES]) -> (usize, usize) {
    let mut words = [0usize; 2];
    for (index, word) in words.iter_mut().enumerate() {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&record[index * 8..index * 8 + 8]);
        *word = usize::from_le_bytes(bytes);
    }
    (words[0], words[1])
}

/// The three words of a filled `ProcessSignalRecord`: the signal, its
/// sender, and the sender's payload, the read-back side of what
/// `wait_signal` fills.
#[cfg(target_os = "none")]
pub fn signal_words(record: &[u8; 24]) -> (usize, usize, usize) {
    let mut signal = [0u8; 8];
    let mut sender = [0u8; 8];
    let mut payload = [0u8; 8];
    signal.copy_from_slice(&record[..8]);
    sender.copy_from_slice(&record[8..16]);
    payload.copy_from_slice(&record[16..]);
    (
        usize::from_le_bytes(signal),
        usize::from_le_bytes(sender),
        usize::from_le_bytes(payload),
    )
}

/// The two words of a filled `FileStat` record, as the ABI lays them out.
#[cfg(target_os = "none")]
pub fn stat_words(record: &[u8; 16]) -> (usize, usize) {
    let mut kind_bytes = [0u8; 8];
    let mut size_bytes = [0u8; 8];
    kind_bytes.copy_from_slice(&record[..8]);
    size_bytes.copy_from_slice(&record[8..]);
    (
        usize::from_le_bytes(kind_bytes),
        usize::from_le_bytes(size_bytes),
    )
}

/// A `FileTimestampsRecord` is three `u64` words.
pub const FILE_TIMESTAMPS_RECORD_BYTES: usize =
    core::mem::size_of::<abi::fs::FileTimestampsRecord>();

/// The three words of a filled `FileTimestampsRecord`: created, modified,
/// accessed.  A zero is a backend that stored no such time.
#[cfg(target_os = "none")]
pub fn file_timestamps_words(record: &[u8; FILE_TIMESTAMPS_RECORD_BYTES]) -> (u64, u64, u64) {
    let word = |at: usize| {
        u64::from_le_bytes(
            record[at..at + 8]
                .try_into()
                .expect("an eight-byte timestamp word"),
        )
    };
    (
        word(abi::fs::FILE_TIMESTAMPS_RECORD_CREATED_OFFSET),
        word(abi::fs::FILE_TIMESTAMPS_RECORD_MODIFIED_OFFSET),
        word(abi::fs::FILE_TIMESTAMPS_RECORD_ACCESSED_OFFSET),
    )
}
