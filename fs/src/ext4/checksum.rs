//! fs/src/ext4/checksum.rs
//!
//! `metadata_csum`: the CRC32C each metadata structure carries, and where.
//!
//! Every function here takes the structure's own bytes and writes the checksum
//! into them, so a caller seals a block as the last thing before writing it.
//! The value stored is the running CRC **without** the final inversion
//! [`crypto::crc32c`] applies, and what it starts from differs by structure:
//! the superblock from all ones, everything else from the volume's seed, and
//! what belongs to one inode from that inode's number and generation on top of
//! it, so a block copied under another inode does not verify.

/// The bytes a directory block gives to its checksum: an entry of its own,
/// naming inode zero, which a reader that knows nothing of it walks past.
pub(super) const DIR_TAIL_BYTES: usize = 12;

/// The file-type byte that marks the tail entry.
const DIR_TAIL_FILE_TYPE: u8 = 0xDE;

/// CRC32C continued from `seed`, with no final inversion.
pub(super) fn crc(seed: u32, data: &[u8]) -> u32 {
    data.iter().fold(seed, |crc, byte| {
        crypto::crc32c_table_entry(crc as u8 ^ byte) ^ (crc >> 8)
    })
}

/// The seed of everything that belongs to inode `ino`.
pub(super) fn inode_seed(volume_seed: u32, ino: u32, generation: u32) -> u32 {
    crc(
        crc(volume_seed, &ino.to_le_bytes()),
        &generation.to_le_bytes(),
    )
}

/// Seal the superblock's kilobyte: its last word covers all before it.
pub(super) fn seal_superblock(raw: &mut [u8]) {
    let sum = crc(!0, &raw[..0x3FC]);
    raw[0x3FC..0x400].copy_from_slice(&sum.to_le_bytes());
}

/// Seal one group descriptor, whose field keeps the low half of the sum.
pub(super) fn seal_descriptor(volume_seed: u32, group: u32, raw: &mut [u8]) {
    raw[0x1E..0x20].fill(0);
    let sum = crc(crc(volume_seed, &group.to_le_bytes()), raw);
    raw[0x1E..0x20].copy_from_slice(&(sum as u16).to_le_bytes());
}

/// Seal one inode, in its table slot's full width.
///
/// The high half has a field only where the inode says its extra part reaches
/// that far.  A freed slot is all zeroes and stays so, which is the one
/// content a checker accepts without a sum.
pub(super) fn seal_inode(volume_seed: u32, ino: u32, raw: &mut [u8]) {
    if raw.iter().all(|byte| *byte == 0) {
        return;
    }
    let has_high = raw.len() > 0x84 && u16::from_le_bytes([raw[0x80], raw[0x81]]) >= 4;
    let generation = u32::from_le_bytes([raw[0x64], raw[0x65], raw[0x66], raw[0x67]]);
    raw[0x7C..0x7E].fill(0);
    if has_high {
        raw[0x82..0x84].fill(0);
    }
    let sum = crc(inode_seed(volume_seed, ino, generation), raw);
    raw[0x7C..0x7E].copy_from_slice(&(sum as u16).to_le_bytes());
    if has_high {
        raw[0x82..0x84].copy_from_slice(&((sum >> 16) as u16).to_le_bytes());
    }
}

/// Whether a directory block ends in the tail entry.
pub(super) fn has_dir_tail(block: &[u8]) -> bool {
    let tail = &block[block.len() - DIR_TAIL_BYTES..];
    tail[..8] == [0, 0, 0, 0, DIR_TAIL_BYTES as u8, 0, 0, DIR_TAIL_FILE_TYPE]
}

/// Write a directory block's tail entry and the sum inside it.
pub(super) fn seal_dir_block(inode_seed: u32, block: &mut [u8]) {
    let at = block.len() - DIR_TAIL_BYTES;
    let sum = crc(inode_seed, &block[..at]);
    block[at..].fill(0);
    block[at + 4] = DIR_TAIL_BYTES as u8;
    block[at + 7] = DIR_TAIL_FILE_TYPE;
    block[at + 8..].copy_from_slice(&sum.to_le_bytes());
}

/// Seal an extent-tree block: the sum follows the last entry it has room for.
pub(super) fn seal_extent_node(inode_seed: u32, block: &mut [u8]) {
    let at = 12 + (block.len() - 12) / 12 * 12;
    let sum = crc(inode_seed, &block[..at]);
    block[at..at + 4].copy_from_slice(&sum.to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check value every CRC32C implementation publishes, less the final
    /// inversion this format leaves out.
    #[test]
    fn the_sum_is_crc32c_without_its_last_inversion() {
        assert_eq!(crc(!0, b"123456789"), !0xE306_9283);
        assert_eq!(crc(crc(!0, b"1234"), b"56789"), !0xE306_9283);
    }

    /// A sealed directory block keeps its entries and gains a tail the format
    /// recognises, and a block without one is told apart from it.
    #[test]
    fn a_directory_tail_is_recognised() {
        let mut block = [7_u8; 1024];
        assert!(!has_dir_tail(&block));
        seal_dir_block(1, &mut block);
        assert!(has_dir_tail(&block));
        assert!(block[..1012].iter().all(|byte| *byte == 7));
    }

    /// A freed inode stays zero, and the field's own bytes do not feed the sum.
    #[test]
    fn an_inode_seals_the_same_twice() {
        let mut free = [0_u8; 256];
        seal_inode(1, 12, &mut free);
        assert_eq!(free, [0; 256]);
        let mut raw = [3_u8; 256];
        seal_inode(1, 12, &mut raw);
        let once = raw;
        seal_inode(1, 12, &mut raw);
        assert_eq!(raw, once);
        seal_inode(1, 13, &mut raw);
        assert_ne!(raw, once, "the inode's number is part of the sum");
    }
}
