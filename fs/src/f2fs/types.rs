//! fs/src/f2fs/types.rs
//!
//! f2fs's on-disk structures, the in-memory forms this driver reads them
//! into, and the serialisation between the two, superblock, NAT and SIT
//! entries, the checkpoint with its inline NAT journal, the inode, and the
//! directory entries.
//!
//! Every multi-byte field is little-endian.  The inode's layout is this
//! volume's own contiguous arrangement, written and read only by this
//! module's two helpers, which is what keeps the offsets in `constants` and
//! the fields here one fact written twice that the tests pin together.

use alloc::string::String;
use alloc::string::ToString;
use alloc::vec::Vec;

use crate::types::NodeKind;

use super::constants::*;

// the superblock

/// A parsed f2fs superblock, from the volume's `F2FS_SUPER_OFFSET`.
///
/// ## The layout is the kernel's, and the first version was a different one
///
/// Every offset and every field here is `struct f2fs_super_block` from the
/// kernel's `include/linux/f2fs_fs.h`, which is the format's own definition.
/// The first version of this driver read a layout of its own invention: the
/// superblock at byte 0 instead of 1024, `segment_count_main` where
/// `segment_count_ckpt` belongs, and three trailing fields -- `nat_entry_cnt`,
/// `sit_entry_cnt`, `node_count` -- that **do not exist in the format at all**.
///
/// Those three are the interesting ones, because they are derivable and the
/// specification never stores them: the number of NAT entries is a function of
/// the main area's segments, and the SIT's of the NAT segments.  A reader that
/// looked for them at invented offsets read zeros, built a zero-entry cache,
/// and every write failed with an out-of-memory from a table that was empty by
/// construction.  `scripts/check-f2fs-image.sh` is what showed it.
#[derive(Debug, Clone)]
pub(super) struct F2fsSuperblock {
    pub(super) magic: u32,
    pub(super) major_ver: u16,
    pub(super) minor_ver: u16,
    pub(super) log_sectorsize: u32,
    pub(super) log_sectors_per_block: u32,
    pub(super) log_blocksize: u32,
    pub(super) log_blocks_per_seg: u32,
    pub(super) segs_per_sec: u32,
    pub(super) secs_per_zone: u32,
    pub(super) checksum_offset: u32,
    pub(super) block_count: u64,
    pub(super) section_count: u32,
    pub(super) segment_count: u32,
    /// Segments the checkpoint area owns.
    pub(super) segment_count_ckpt: u32,
    /// Segments the SIT area owns.
    pub(super) segment_count_sit: u32,
    /// Segments the NAT area owns.
    pub(super) segment_count_nat: u32,
    /// Segments the SSA area owns.
    pub(super) segment_count_ssa: u32,
    pub(super) segment_count_main: u32,
    pub(super) segment0_blkaddr: u32,
    pub(super) cp_blkaddr: u32,
    pub(super) sit_blkaddr: u32,
    pub(super) nat_blkaddr: u32,
    pub(super) ssa_blkaddr: u32,
    pub(super) main_blkaddr: u32,
    pub(super) root_ino: u32,
    pub(super) node_ino: u32,
    pub(super) meta_ino: u32,
    pub(super) cp_payload: u32,
    pub(super) feature: u32,
}

impl F2fsSuperblock {
    /// The block size in bytes: two to the `log_blocksize`.
    pub(super) fn block_size(&self) -> usize {
        1usize << self.log_blocksize
    }

    /// Blocks per segment: two to the `log_blocks_per_seg`.
    pub(super) fn blocks_per_seg(&self) -> u32 {
        1u32 << self.log_blocks_per_seg
    }

    /// How many blocks the NAT area covers.
    ///
    /// The format does not store this, and the driver's first version invented
    /// a field for it.  The kernel's `init_node_manager` derives it:
    /// `segment_count_nat` counts the area's segments **in pairs**, so the
    /// usable count is half of it, and each segment is `1 <<
    /// log_blocks_per_seg` blocks.
    pub(super) fn nat_blocks(&self) -> u32 {
        (self.segment_count_nat >> 1) * self.blocks_per_seg()
    }

    /// How many NAT entries fit: eight per block in a 4 KiB block's own
    /// arithmetic, which the caller's entry size decides.
    pub(super) fn nat_entry_count(&self) -> usize {
        (self.nat_blocks() as usize) * (self.block_size() / F2FS_NAT_ENTRY_SIZE)
    }

    /// How many blocks the SIT area covers, derived the same way: the
    /// specification's `segment.c` halves `segment_count_sit` for the same
    /// paired-segment reason.
    pub(super) fn sit_blocks(&self) -> u32 {
        (self.segment_count_sit >> 1) * self.blocks_per_seg()
    }

    /// The SIT entry index of a **main-area** segment: the table is indexed
    /// by the segment's own number in the main area, which is what the
    /// checkpoint's SIT journal names and what `fsck.f2fs` compares against.
    /// Measured: the journal on a `mkfs.f2fs` volume names segments 0, 1, 2,
    /// 3, 27 and 13 for a volume whose root's node is the main area's block
    /// zero and whose root's data block sits in its segment 3.
    pub(super) fn main_seg_to_sit_index(&self, segno: u32) -> u32 {
        segno
    }

    /// The total SIT entries the volume's table covers: one per main-area
    /// segment.
    pub(super) fn sit_total_entries(&self) -> u32 {
        self.segment_count_main
    }
}

/// A little-endian word read from `raw` at `off`.
fn read_word(raw: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]])
}

/// A little-endian half-word read from `raw` at `off`.
fn read_half(raw: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([raw[off], raw[off + 1]])
}

/// A little-endian double word read from `raw` at `off`.
fn read_dword(raw: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        raw[off],
        raw[off + 1],
        raw[off + 2],
        raw[off + 3],
        raw[off + 4],
        raw[off + 5],
        raw[off + 6],
        raw[off + 7],
    ])
}

/// Parse a superblock from a 4096-byte raw buffer.
pub(super) fn parse_f2fs_superblock(raw: &[u8]) -> F2fsSuperblock {
    F2fsSuperblock {
        magic: read_word(raw, F2FS_SB_MAGIC_OFF),
        major_ver: read_half(raw, F2FS_SB_MAJOR_VER_OFF),
        minor_ver: read_half(raw, F2FS_SB_MINOR_VER_OFF),
        log_sectorsize: read_word(raw, F2FS_SB_LOG_SECTORSIZE_OFF),
        log_sectors_per_block: read_word(raw, F2FS_SB_LOG_SECTORS_PER_BLOCK_OFF),
        log_blocksize: read_word(raw, F2FS_SB_LOG_BLOCKSIZE_OFF),
        log_blocks_per_seg: read_word(raw, F2FS_SB_LOG_BLOCKS_PER_SEG_OFF),
        segs_per_sec: read_word(raw, F2FS_SB_SEGS_PER_SEC_OFF),
        secs_per_zone: read_word(raw, F2FS_SB_SECS_PER_ZONE_OFF),
        checksum_offset: read_word(raw, F2FS_SB_CHECKSUM_OFFSET_OFF),
        block_count: read_dword(raw, F2FS_SB_BLOCK_COUNT_OFF),
        section_count: read_word(raw, F2FS_SB_SECTION_COUNT_OFF),
        segment_count: read_word(raw, F2FS_SB_SEGMENT_COUNT_OFF),
        segment_count_ckpt: read_word(raw, F2FS_SB_SEGMENT_COUNT_CKPT_OFF),
        segment_count_sit: read_word(raw, F2FS_SB_SEGMENT_COUNT_SIT_OFF),
        segment_count_nat: read_word(raw, F2FS_SB_SEGMENT_COUNT_NAT_OFF),
        segment_count_ssa: read_word(raw, F2FS_SB_SEGMENT_COUNT_SSA_OFF),
        segment_count_main: read_word(raw, F2FS_SB_SEGMENT_COUNT_MAIN_OFF),
        segment0_blkaddr: read_word(raw, F2FS_SB_SEGMENT0_BLKADDR_OFF),
        cp_blkaddr: read_word(raw, F2FS_SB_CP_BLKADDR_OFF),
        sit_blkaddr: read_word(raw, F2FS_SB_SIT_BLKADDR_OFF),
        nat_blkaddr: read_word(raw, F2FS_SB_NAT_BLKADDR_OFF),
        ssa_blkaddr: read_word(raw, F2FS_SB_SSA_BLKADDR_OFF),
        main_blkaddr: read_word(raw, F2FS_SB_MAIN_BLKADDR_OFF),
        root_ino: read_word(raw, F2FS_SB_ROOT_INO_OFF),
        node_ino: read_word(raw, F2FS_SB_NODE_INO_OFF),
        meta_ino: read_word(raw, F2FS_SB_META_INO_OFF),
        cp_payload: read_word(raw, F2FS_SB_CP_PAYLOAD_OFF),
        feature: read_word(raw, F2FS_SB_FEATURE_OFF),
    }
}

/// Serialise a superblock into a 4096-byte raw buffer.
fn write_word(raw: &mut [u8], off: usize, value: u32) {
    raw[off..off + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_half(raw: &mut [u8], off: usize, value: u16) {
    raw[off..off + 2].copy_from_slice(&value.to_le_bytes());
}

fn write_dword(raw: &mut [u8], off: usize, value: u64) {
    raw[off..off + 8].copy_from_slice(&value.to_le_bytes());
}

pub(super) fn write_f2fs_superblock(sb: &F2fsSuperblock, raw: &mut [u8]) {
    write_word(raw, F2FS_SB_MAGIC_OFF, sb.magic);
    write_half(raw, F2FS_SB_MAJOR_VER_OFF, sb.major_ver);
    write_half(raw, F2FS_SB_MINOR_VER_OFF, sb.minor_ver);
    write_word(raw, F2FS_SB_LOG_SECTORSIZE_OFF, sb.log_sectorsize);
    write_word(
        raw,
        F2FS_SB_LOG_SECTORS_PER_BLOCK_OFF,
        sb.log_sectors_per_block,
    );
    write_word(raw, F2FS_SB_LOG_BLOCKSIZE_OFF, sb.log_blocksize);
    write_word(raw, F2FS_SB_LOG_BLOCKS_PER_SEG_OFF, sb.log_blocks_per_seg);
    write_word(raw, F2FS_SB_SEGS_PER_SEC_OFF, sb.segs_per_sec);
    write_word(raw, F2FS_SB_SECS_PER_ZONE_OFF, sb.secs_per_zone);
    write_word(raw, F2FS_SB_CHECKSUM_OFFSET_OFF, sb.checksum_offset);
    write_dword(raw, F2FS_SB_BLOCK_COUNT_OFF, sb.block_count);
    write_word(raw, F2FS_SB_SECTION_COUNT_OFF, sb.section_count);
    write_word(raw, F2FS_SB_SEGMENT_COUNT_OFF, sb.segment_count);
    write_word(raw, F2FS_SB_SEGMENT_COUNT_CKPT_OFF, sb.segment_count_ckpt);
    write_word(raw, F2FS_SB_SEGMENT_COUNT_SIT_OFF, sb.segment_count_sit);
    write_word(raw, F2FS_SB_SEGMENT_COUNT_NAT_OFF, sb.segment_count_nat);
    write_word(raw, F2FS_SB_SEGMENT_COUNT_SSA_OFF, sb.segment_count_ssa);
    write_word(raw, F2FS_SB_SEGMENT_COUNT_MAIN_OFF, sb.segment_count_main);
    write_word(raw, F2FS_SB_SEGMENT0_BLKADDR_OFF, sb.segment0_blkaddr);
    write_word(raw, F2FS_SB_CP_BLKADDR_OFF, sb.cp_blkaddr);
    write_word(raw, F2FS_SB_SIT_BLKADDR_OFF, sb.sit_blkaddr);
    write_word(raw, F2FS_SB_NAT_BLKADDR_OFF, sb.nat_blkaddr);
    write_word(raw, F2FS_SB_SSA_BLKADDR_OFF, sb.ssa_blkaddr);
    write_word(raw, F2FS_SB_MAIN_BLKADDR_OFF, sb.main_blkaddr);
    write_word(raw, F2FS_SB_ROOT_INO_OFF, sb.root_ino);
    write_word(raw, F2FS_SB_NODE_INO_OFF, sb.node_ino);
    write_word(raw, F2FS_SB_META_INO_OFF, sb.meta_ino);
    write_word(raw, F2FS_SB_CP_PAYLOAD_OFF, sb.cp_payload);
    write_word(raw, F2FS_SB_FEATURE_OFF, sb.feature);
}

// NAT entries

/// A NAT (Node Address Table) entry: which block a node id lives in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct F2fsNatEntry {
    /// The node's physical block address; zero means the NID is free.
    pub(super) block_addr: u32,
    /// The owner inode's NID.
    pub(super) ino: u32,
}

/// Parse a NAT entry from eight raw bytes.
pub(super) fn parse_nat_entry(raw: &[u8]) -> F2fsNatEntry {
    F2fsNatEntry {
        block_addr: u32::from_le_bytes([raw[5], raw[6], raw[7], raw[8]]),
        ino: u32::from_le_bytes([raw[1], raw[2], raw[3], raw[4]]),
    }
}

/// Serialise a NAT entry into eight bytes.
pub(super) fn write_nat_entry(entry: &F2fsNatEntry, raw: &mut [u8]) {
    raw[0] = 0; // version
    raw[1..5].copy_from_slice(&entry.ino.to_le_bytes());
    raw[5..9].copy_from_slice(&entry.block_addr.to_le_bytes());
}

// SIT entries

/// A SIT (Segment Information Table) entry: which blocks in one segment
/// hold valid data.
#[derive(Debug, Clone)]
pub(super) struct F2fsSitEntry {
    /// How many blocks of this segment are valid -- the word's low ten bits.
    /// The high six carry the segment type (`GET_SIT_TYPE`): a tool-made
    /// volume's words name their segments hot node, warm data and the rest,
    /// and a writer that read the whole word as a count and wrote it back
    /// whole also **rewrote the type to hot node** on a data segment.
    pub(super) vblocks: u16,
    /// The segment type, the word's high six bits, preserved on write-back.
    pub(super) seg_type: u16,
    /// One bit per block, sixty-four bytes for a 512-block segment.
    pub(super) valid_map: [u8; 64],
}

/// The mask the format puts on the SIT word's low bits: ten of them, enough
/// to count a full segment's blocks.
pub(super) const F2FS_SIT_VBLOCKS_MASK: u16 = 0x03FF;

impl F2fsSitEntry {
    /// The segment type the SIT word's high bits carry, as the format's
    /// `CURSEG_*` numbers it: hot node 0, warm node 1, cold node 2, hot data
    /// 3, warm data 4, cold data 5.
    pub(super) fn set_type(&mut self, seg_type: u16) {
        self.seg_type = seg_type;
    }
    /// Whether the block at `offset` within the segment is valid.
    /// The bit a block's offset occupies in `valid_map`, **most significant
    /// first**.
    ///
    /// This is the order `f2fs-tools` writes and reads -- `f2fs_set_bit` and
    /// `f2fs_test_bit` in its `lib/libf2fs.c` mask `1 << (7 - (nr & 7))` --
    /// and it is the order the entry on a `mkfs.f2fs` volume carries.
    /// Measured: the checker's own repair writes `0x30` for a segment whose
    /// blocks two and three are live, which is the MSB reading of those two
    /// offsets; the LSB reading of the same byte is blocks four and five.
    /// The first version of this driver wrote LSB, so every SIT entry it left
    /// described the wrong eight blocks and the checker compared a bitmap no
    /// walk could match.
    fn bit_mask(offset: u16) -> (usize, u8) {
        (offset as usize / 8, 1 << (7 - (offset as usize % 8)))
    }

    pub(super) fn is_valid(&self, offset: u16) -> bool {
        let (idx, mask) = Self::bit_mask(offset);
        self.valid_map[idx] & mask != 0
    }

    /// Mark the block at `offset` valid.
    pub(super) fn mark_valid(&mut self, offset: u16) {
        let (idx, mask) = Self::bit_mask(offset);
        if self.valid_map[idx] & mask == 0 {
            self.valid_map[idx] |= mask;
            self.vblocks += 1;
        }
    }

    /// Mark the block at `offset` invalid.
    pub(super) fn mark_invalid(&mut self, offset: u16) {
        let (idx, mask) = Self::bit_mask(offset);
        if self.valid_map[idx] & mask != 0 {
            self.valid_map[idx] &= !mask;
            self.vblocks = self.vblocks.saturating_sub(1);
        }
    }
}

/// Parse a SIT entry from the seventy-four raw bytes the format packs it
/// in -- `vblocks`, the valid map, and eight bytes of mtime the driver does
/// not carry.
pub(super) fn parse_sit_entry(raw: &[u8]) -> F2fsSitEntry {
    let word = u16::from_le_bytes([raw[0], raw[1]]);
    let mut valid_map = [0u8; 64];
    valid_map.copy_from_slice(&raw[2..66]);
    F2fsSitEntry {
        vblocks: word & F2FS_SIT_VBLOCKS_MASK,
        seg_type: word >> 10,
        valid_map,
    }
}

/// Serialise a SIT entry's own two fields into the seventy-four-byte slot;
/// the mtime bytes at the end belong to the volume and stay as the caller
/// read them.
pub(super) fn write_sit_entry(entry: &F2fsSitEntry, raw: &mut [u8]) {
    let word = (entry.seg_type << 10) | (entry.vblocks & F2FS_SIT_VBLOCKS_MASK);
    raw[0..2].copy_from_slice(&word.to_le_bytes());
    raw[2..66].copy_from_slice(&entry.valid_map);
}

// the checkpoint

/// A parsed checkpoint: the fields the driver reads and writes, each at the
/// offset `struct f2fs_checkpoint` in the kernel's `include/linux/f2fs_fs.h`
/// packs it.
///
/// ## The first version invented a layout the format does not have
///
/// It read `nat_ver` and `sit_ver` at 8 and 16 -- fields that **do not
/// exist**: the checkpoint has one `checkpoint_ver` and keeps its NAT and
/// SIT version *bitmaps* in the trailing bytes, not two counters in the
/// header.  It read `next_free_nid` at 24, which is `rsvd_segment_count`,
/// and an inline NAT journal at 48, where `cur_node_segno[]` lives.  On a
/// `mkfs.f2fs` volume that read a journal count of one out of the active
/// node segment's number and an entry whose NID was `0xFFFFFFFF` out of
/// padding, and every mount then ran one bogus journal step over the NAT.
/// The format's journal is not here at all: it lives in the pack's summary
/// blocks (`cp_pack_start_sum` on), which this driver does not read.
#[derive(Debug, Clone)]
pub(super) struct F2fsCheckpoint {
    /// The checkpoint's version, monotonic, larger is newer.
    pub(super) check_ver: u64,
    /// The flags word: `CP_UMOUNT_FLAG` and friends.
    pub(super) ckpt_flags: u32,
    pub(super) valid_block_count: u64,
    pub(super) valid_node_count: u32,
    pub(super) valid_inode_count: u32,
    /// The allocator's hint for the next free NID.
    pub(super) next_free_nid: u32,
    /// The active node segment and how far into it the last session wrote,
    /// then the data segment's pair.  The mount continues from here; the
    /// checkpoint commits it.
    pub(super) cur_node_segno: u32,
    pub(super) cur_node_blkoff: u16,
    pub(super) cur_data_segno: u32,
    pub(super) cur_data_blkoff: u16,
    /// Where the pack's summary blocks start, in blocks from the pack's
    /// head -- the NAT journal's home.
    pub(super) cp_pack_start_sum: u32,
    /// Which checkpoint copy (0 or 1) won.
    pub(super) cp_copy: u8,
}

/// Parse a checkpoint from a raw CP pack.
///
/// `cp_copy` names which copy this is, for the toggle the writer uses.
pub(super) fn parse_f2fs_checkpoint(raw: &[u8], cp_copy: u8) -> F2fsCheckpoint {
    F2fsCheckpoint {
        check_ver: read_dword(raw, F2FS_CP_CHECK_VER_OFF),
        ckpt_flags: read_word(raw, F2FS_CP_CKPT_FLAGS_OFF),
        valid_block_count: read_dword(raw, F2FS_CP_VALID_BLOCK_COUNT_OFF),
        valid_node_count: read_word(raw, F2FS_CP_VALID_NODE_COUNT_OFF),
        valid_inode_count: read_word(raw, F2FS_CP_VALID_INODE_COUNT_OFF),
        next_free_nid: read_word(raw, F2FS_CP_NEXT_FREE_NID_OFF),
        cp_pack_start_sum: read_word(raw, F2FS_CP_PACK_START_SUM_OFF),
        cur_node_segno: read_word(raw, F2FS_CP_CUR_NODE_SEGNO_OFF),
        cur_node_blkoff: read_half(raw, F2FS_CP_CUR_NODE_BLKOFF_OFF),
        cur_data_segno: read_word(raw, F2FS_CP_CUR_DATA_SEGNO_OFF),
        cur_data_blkoff: read_half(raw, F2FS_CP_CUR_DATA_BLKOFF_OFF),
        cp_copy,
    }
}

/// Write the driver's own checkpoint fields into a zeroed CP block.
///
/// This is for a volume with no previous checkpoint to preserve -- the
/// formatter's two fresh copies.  A checkpoint this driver *commits* goes
/// through [`super::checkpoint::patch_checkpoint`], which keeps every field
/// the driver does not own -- `user_block_count`, the segment policy, the
/// active segment tables, the version bitmaps -- exactly as the winning
/// pack held them, the way a read-modify-write keeps the volume's own facts.
pub(super) fn write_f2fs_checkpoint(cp: &F2fsCheckpoint, raw: &mut [u8]) {
    write_dword(raw, F2FS_CP_CHECK_VER_OFF, cp.check_ver);
    write_word(raw, F2FS_CP_CKPT_FLAGS_OFF, cp.ckpt_flags);
    write_dword(raw, F2FS_CP_VALID_BLOCK_COUNT_OFF, cp.valid_block_count);
    write_word(raw, F2FS_CP_VALID_NODE_COUNT_OFF, cp.valid_node_count);
    write_word(raw, F2FS_CP_VALID_INODE_COUNT_OFF, cp.valid_inode_count);
    write_word(raw, F2FS_CP_NEXT_FREE_NID_OFF, cp.next_free_nid);
    write_word(raw, F2FS_CP_PACK_START_SUM_OFF, cp.cp_pack_start_sum);
    write_word(raw, F2FS_CP_CUR_NODE_SEGNO_OFF, cp.cur_node_segno);
    write_half(raw, F2FS_CP_CUR_NODE_BLKOFF_OFF, cp.cur_node_blkoff);
    write_word(raw, F2FS_CP_CUR_DATA_SEGNO_OFF, cp.cur_data_segno);
    write_half(raw, F2FS_CP_CUR_DATA_BLKOFF_OFF, cp.cur_data_blkoff);
}

// the inode

/// A parsed inode.  The direct block addresses are the whole of the
/// mapping this driver reads: zero is a hole, all-ones is a fresh
/// reservation.
#[derive(Debug, Clone)]
pub(super) struct F2fsInode {
    pub(super) i_mode: u16,
    pub(super) i_uid: u32,
    pub(super) i_gid: u32,
    pub(super) i_links: u32,
    pub(super) i_size: u64,
    /// Block count in 512-byte sectors, as the format counts it.
    pub(super) i_blocks: u64,
    pub(super) i_atime: u64,
    pub(super) i_ctime: u64,
    pub(super) i_mtime: u64,
    pub(super) i_atime_nsec: u32,
    pub(super) i_ctime_nsec: u32,
    pub(super) i_mtime_nsec: u32,
    pub(super) i_xattr_nid: u32,
    pub(super) i_flags: u32,
    pub(super) i_addr: [u32; F2FS_ADDRS_PER_INODE],
}

impl F2fsInode {
    /// The node's kind, from the mode word's type bits.
    pub(super) fn kind(&self) -> NodeKind {
        match self.i_mode & F2FS_S_IFMT {
            F2FS_S_IFDIR => NodeKind::Directory,
            F2FS_S_IFREG => NodeKind::File,
            F2FS_S_IFCHR | F2FS_S_IFBLK => NodeKind::Device,
            F2FS_S_IFLNK => NodeKind::Symlink,
            _ => NodeKind::File,
        }
    }

    /// The file's size in bytes.
    pub(super) fn file_size(&self) -> u64 {
        self.i_size
    }

    /// The mode word's permission bits.
    pub(super) fn permission_mode(&self) -> u16 {
        self.i_mode & 0o777
    }
}

/// Parse an inode from a 4096-byte raw inode block.
pub(super) fn parse_f2fs_inode(raw: &[u8]) -> F2fsInode {
    let word =
        |off: usize| u32::from_le_bytes([raw[off], raw[off + 1], raw[off + 2], raw[off + 3]]);
    let dword = |off: usize| {
        u64::from_le_bytes([
            raw[off],
            raw[off + 1],
            raw[off + 2],
            raw[off + 3],
            raw[off + 4],
            raw[off + 5],
            raw[off + 6],
            raw[off + 7],
        ])
    };

    let mut i_addr = [0u32; F2FS_ADDRS_PER_INODE];
    for (i, addr) in i_addr.iter_mut().enumerate() {
        *addr = word(F2FS_INODE_ADDR_OFF + i * 4);
    }

    F2fsInode {
        i_mode: u16::from_le_bytes([raw[F2FS_INODE_MODE_OFF], raw[F2FS_INODE_MODE_OFF + 1]]),
        i_uid: word(F2FS_INODE_UID_OFF),
        i_gid: word(F2FS_INODE_GID_OFF),
        i_links: word(F2FS_INODE_LINKS_OFF),
        i_size: dword(F2FS_INODE_SIZE_OFF),
        i_blocks: dword(F2FS_INODE_BLOCKS_OFF),
        i_atime: dword(F2FS_INODE_ATIME_OFF),
        i_ctime: dword(F2FS_INODE_CTIME_OFF),
        i_mtime: dword(F2FS_INODE_MTIME_OFF),
        i_atime_nsec: word(F2FS_INODE_ATIME_NSEC_OFF),
        i_ctime_nsec: word(F2FS_INODE_CTIME_NSEC_OFF),
        i_mtime_nsec: word(F2FS_INODE_MTIME_NSEC_OFF),
        i_xattr_nid: word(F2FS_INODE_XATTR_NID_OFF),
        i_flags: word(F2FS_INODE_FLAGS_OFF),
        i_addr,
    }
}

/// Serialise an inode into a 4096-byte raw inode block.
pub(super) fn write_f2fs_inode(inode: &F2fsInode, raw: &mut [u8]) {
    raw[F2FS_INODE_MODE_OFF..F2FS_INODE_MODE_OFF + 2].copy_from_slice(&inode.i_mode.to_le_bytes());
    write_word(raw, F2FS_INODE_UID_OFF, inode.i_uid);
    write_word(raw, F2FS_INODE_GID_OFF, inode.i_gid);
    write_word(raw, F2FS_INODE_LINKS_OFF, inode.i_links);
    write_dword(raw, F2FS_INODE_SIZE_OFF, inode.i_size);
    write_dword(raw, F2FS_INODE_BLOCKS_OFF, inode.i_blocks);
    write_dword(raw, F2FS_INODE_ATIME_OFF, inode.i_atime);
    write_dword(raw, F2FS_INODE_CTIME_OFF, inode.i_ctime);
    write_dword(raw, F2FS_INODE_MTIME_OFF, inode.i_mtime);
    write_word(raw, F2FS_INODE_ATIME_NSEC_OFF, inode.i_atime_nsec);
    write_word(raw, F2FS_INODE_CTIME_NSEC_OFF, inode.i_ctime_nsec);
    write_word(raw, F2FS_INODE_MTIME_NSEC_OFF, inode.i_mtime_nsec);
    write_word(raw, F2FS_INODE_XATTR_NID_OFF, inode.i_xattr_nid);
    write_word(raw, F2FS_INODE_FLAGS_OFF, inode.i_flags);

    for (i, addr) in inode.i_addr.iter().enumerate() {
        write_word(raw, F2FS_INODE_ADDR_OFF + i * 4, *addr);
    }
}

// directory entries

/// A parsed directory entry.
pub(super) struct F2fsDirEntry {
    /// The child's NID.
    pub(super) ino: u32,
    /// The file-type code.
    pub(super) file_type: u8,
    /// The name, as the wire carried it.
    pub(super) name: String,
}

/// Parse every entry a raw data block holds.
///
/// The record is thirteen bytes of header plus the name, aligned to four:
/// `rec_len`, `name_len`, `file_type`, `hash`, `ino`, then the name.  An
/// entry whose `ino` is zero is deleted, and skipped.
/// The layout of one directory block, as the specification defines it.
///
/// ```text
/// +--------+----------+-------------------+-----------------------+
/// | bitmap | reserved | dir_entry[entries]| filename[entries][8] |
/// +--------+----------+-------------------+-----------------------+
/// ```
///
/// where `entries = (8 * blocksize) / ((11 + 8) * 8 + 1)`,
/// `bitmap_size = ceil(entries / 8)` and `reserved = blocksize - bitmap_size -
/// 19 * entries`.
///
/// ## The driver's first reader was a different format entirely
///
/// It walked the block as a chain of `rec_len`-tagged records -- the ext2
/// layout -- and read `ino` from offset 9 of each.  No f2fs volume has that
/// shape: measured on one `mkfs.f2fs` made, the block's first 27 bytes are a
/// bitmap, the entries start at 30, and the names are in a table of their own
/// at 2384.  A reader of the ext2 shape found a first "record" whose length was
/// the bitmap's low half and a name that was part of another entry's inode
/// number, and the root directory listed nothing.
#[derive(Debug, Clone, Copy)]
pub(super) struct F2fsDentryBlock {
    pub entries: usize,
    pub bitmap_size: usize,
    pub entries_offset: usize,
    pub names_offset: usize,
}

impl F2fsDentryBlock {
    /// The geometry of a directory block of `block_size` bytes.
    pub fn for_block(block_size: usize) -> Self {
        const SIZE_OF_DIR_ENTRY: usize = 11;
        const F2FS_SLOT_LEN: usize = 8;
        let entries = (8 * block_size) / ((SIZE_OF_DIR_ENTRY + F2FS_SLOT_LEN) * 8 + 1);
        let bitmap_size = entries.div_ceil(8);
        let reserved = block_size - bitmap_size - (SIZE_OF_DIR_ENTRY + F2FS_SLOT_LEN) * entries;
        let entries_offset = bitmap_size + reserved;
        let names_offset = entries_offset + SIZE_OF_DIR_ENTRY * entries;
        Self {
            entries,
            bitmap_size,
            entries_offset,
            names_offset,
        }
    }

    /// Whether slot `index` holds an entry, per the block's bitmap.
    fn occupied(&self, data: &[u8], index: usize) -> bool {
        let byte = index / 8;
        if byte >= self.bitmap_size {
            return false;
        }
        data[byte] >> (index % 8) & 1 != 0
    }
}

/// How many slots a name of `name_len` bytes covers, the format's
/// `GET_DENTRY_SLOTS`: the name's bytes spread over consecutive eight-byte
/// slots, each with its own bitmap bit.
fn dentry_slots(name_len: usize) -> usize {
    name_len.div_ceil(F2FS_SLOT_LEN)
}

/// Parse a directory block into its entries, in slot order.
///
/// The walk is the kernel's `find_in_block`: an occupied slot whose record
/// has a name length is an entry, and the cursor jumps the name's whole slot
/// span; an occupied slot with a zero name length is a continuation slot or
/// a deleted entry, and costs one slot.  A name's bytes run from its first
/// slot's name-table row across as many rows as the length needs, which is
/// why `hello.txt` reads whole and not as the eight bytes one slot covers.
pub(super) fn parse_f2fs_dir_entries(data: &[u8]) -> Vec<F2fsDirEntry> {
    let geometry = F2fsDentryBlock::for_block(data.len());
    let mut entries = Vec::new();
    let mut slot = 0;

    while slot < geometry.entries {
        if !geometry.occupied(data, slot) {
            slot += 1;
            continue;
        }
        let at = geometry.entries_offset + slot * 11;
        if at + 11 > data.len() {
            break;
        }
        let ino = u32::from_le_bytes([data[at + 4], data[at + 5], data[at + 6], data[at + 7]]);
        let name_len = u16::from_le_bytes([data[at + 8], data[at + 9]]) as usize;
        let file_type = data[at + 10];
        // A name length of zero marks the continuation slots of the name
        // before this one, and a deleted entry; either way one slot moves
        // the cursor, exactly as the kernel's walk does.
        if name_len == 0 {
            slot += 1;
            continue;
        }
        if ino == 0 || name_len > F2FS_NAME_LEN {
            slot += dentry_slots(name_len.max(1));
            continue;
        }
        let name_at = geometry.names_offset + slot * F2FS_SLOT_LEN;
        if name_at + name_len > data.len() {
            break;
        }
        entries.push(F2fsDirEntry {
            ino,
            file_type,
            name: String::from_utf8_lossy(&data[name_at..name_at + name_len]).to_string(),
        });
        slot += dentry_slots(name_len);
    }

    entries
}

/// The directory hash the format stores with every entry, as the kernel's
/// `f2fs_dentry_hash` computes it: a TEA round over four-byte runs of the
/// name, seeded `0x67452301..`, the low word answering.  The dot entries
/// carry zero -- `F2FS_DOT_HASH` -- and a real name carries this: measured
/// against `fsck.f2fs`, which named `0x5107c3f3` for a nine-byte name this
/// driver had stored with a zero.
pub(super) fn dentry_hash(name: &[u8]) -> u32 {
    const DELTA: u32 = 0x9E37_79B9;

    fn str2hashbuf(msg: &[u8], len: usize, num: usize) -> [u32; 4] {
        let mut pad = (len as u32) | ((len as u32) << 8);
        pad |= pad << 16;
        let mut buf = [pad; 4];
        let mut val = pad;
        let mut at = 0usize;
        let mut filled = 0usize;
        // The reference decrements its slot count as it fills and again
        // after, so the tail's fill runs in signed arithmetic: a name that
        // fills every slot exactly leaves the count at zero and the two
        // post-loop writes do not run.
        let mut remaining = num as i64;
        let take = len.min(num * 4);
        while at < take {
            if at.is_multiple_of(4) {
                val = pad;
            }
            val = (msg[at] as u32).wrapping_add(val << 8);
            if at % 4 == 3 {
                buf[filled] = val;
                filled += 1;
                remaining -= 1;
                val = pad;
            }
            at += 1;
        }
        remaining -= 1;
        if remaining >= 0 {
            buf[filled] = val;
            filled += 1;
        }
        while {
            remaining -= 1;
            remaining >= 0
        } {
            buf[filled] = pad;
            filled += 1;
        }
        buf
    }

    fn tea_transform(buf: &mut [u32; 4], inp: &[u32; 4]) {
        let mut sum = 0u32;
        let (mut b0, mut b1) = (buf[0], buf[1]);
        let (a, b, c, d) = (inp[0], inp[1], inp[2], inp[3]);
        for _ in 0..16 {
            sum = sum.wrapping_add(DELTA);
            b0 = b0.wrapping_add(
                ((b1 << 4).wrapping_add(a)) ^ b1.wrapping_add(sum) ^ ((b1 >> 5).wrapping_add(b)),
            );
            b1 = b1.wrapping_add(
                ((b0 << 4).wrapping_add(c)) ^ b0.wrapping_add(sum) ^ ((b0 >> 5).wrapping_add(d)),
            );
        }
        buf[0] = buf[0].wrapping_add(b0);
        buf[1] = buf[1].wrapping_add(b1);
    }

    let mut buf = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let full = name;
    let mut at = 0usize;
    let mut len = full.len();
    loop {
        let inp = str2hashbuf(&full[at..], len, 4);
        tea_transform(&mut buf, &inp);
        at += 16;
        if len <= 16 {
            break;
        }
        len -= 16;
    }
    buf[0]
}

/// Serialise a whole directory block holding `entries`, answering the bytes.
///
/// The block is written from scratch rather than appended to: the format's slot
/// table and its name table have to stay the same length, so a caller with a
/// new listing writes the block it wants.  Every entry takes the slots its
/// name covers: the record sits in the first one, the name's bytes run across
/// all of them, and each gets its bitmap bit, so the slot cursor the parser
/// walks is the one this write laid down.
pub(super) fn write_f2fs_dir_block(data: &mut [u8], entries: &[(u32, &str, u8)]) -> usize {
    let geometry = F2fsDentryBlock::for_block(data.len());
    data.fill(0);

    let mut slot = 0usize;
    for (ino, name, file_type) in entries {
        let name_bytes = name.as_bytes();
        let name_len = name_bytes.len().min(F2FS_NAME_LEN);
        let slots = dentry_slots(name_len.max(1));
        if slot + slots > geometry.entries {
            break;
        }
        data[slot / 8] |= 1 << (slot % 8);
        let at = geometry.entries_offset + slot * 11;
        // The hash the format stores with the entry: zero for the dot
        // entries, the TEA hash of the name for everything else.
        let hash = if *name == "." || *name == ".." {
            0u32
        } else {
            dentry_hash(&name_bytes[..name_len])
        };
        data[at..at + 4].copy_from_slice(&hash.to_le_bytes());
        data[at + 4..at + 8].copy_from_slice(&ino.to_le_bytes());
        data[at + 8..at + 10].copy_from_slice(&(name_len as u16).to_le_bytes());
        data[at + 10] = *file_type;
        let name_at = geometry.names_offset + slot * F2FS_SLOT_LEN;
        data[name_at..name_at + name_len].copy_from_slice(name_bytes);
        for extra in 1..slots {
            let next = slot + extra;
            data[next / 8] |= 1 << (next % 8);
        }
        slot += slots;
    }

    entries.len()
}

// the memory caches

/// The NAT cache: entries indexed by NID, whose zero block address is what
/// "free" reads as.
#[derive(Debug, Clone)]
pub(super) struct F2fsNatCache {
    pub(super) entries: Vec<F2fsNatEntry>,
}

/// The SIT cache: validity per segment, and the segments that are free.
#[derive(Debug, Clone)]
pub(super) struct F2fsSitCache {
    pub(super) entries: Vec<F2fsSitEntry>,
    pub(super) free_segments: Vec<u32>,
    /// The segments the checkpoint's SIT journal covered at mount.  Their
    /// entries live in the journal rather than in the area, so the first
    /// checkpoint this session commits has to write them into the area --
    /// otherwise the area keeps whatever stale bytes it had and the journal
    /// it no longer carries loses the only copy.
    pub(super) from_journal: Vec<u32>,
}
