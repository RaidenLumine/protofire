//! fs/src/squashfs/types.rs
//!
//! SquashFS's on-disk structures, as the format's own definitions pack them:
//! the superblock of `struct squashfs_super_block`, the inodes of the
//! `squashfs_*_inode_header_4` family, the directory table's two records,
//! and a fragment table entry.  Every offset here is that header's, and the
//! parse answers the fields the reader needs.
//!
//! ## The first version read a different document
//!
//! It parsed a layout of this driver's own invention -- a superblock whose
//! `bytes_used` lived at 24 (that is `root_inode`'s upper half), inodes
//! whose file size sat at +8, directory groups that NUL-terminated their
//! names, and a 2-byte length header in front of every data block.  No
//! SquashFS volume carries any of that: measured on a volume
//! `mksquashfs -comp gzip` wrote, the inodes are the 16-byte base plus the
//! type's own fields, a directory entry's name is `size + 1` bytes with no
//! terminator, and a data block's length exists **only** in the inode's
//! block list.  `scripts/check-squashfs-image.sh` is what showed it, the
//! same way `check-exfat-image.sh` found nine.

use alloc::string::String;
use alloc::vec::Vec;

pub const SQUASHFS_MAGIC: u32 = 0x7371_7368; // "hsqs"
/// The superblock is 96 bytes, `sizeof(struct squashfs_super_block)`.
pub const SUPERBLOCK_SIZE: usize = 96;

/// One uncompressed metadata block, `SQUASHFS_METADATA_SIZE`.
pub const METADATA_SIZE: u32 = 8192;
/// An inode reference's low 16 bits: the offset within its metadata block.
pub const INODE_REF_OFFSET_MASK: u64 = 0xFFFF;

/// The compression ids the superblock's `compression` word carries, as the
/// format numbers them: gzip 1, lzma 2, lzo 3, xz 4, lz4 5, zstd 6.  The
/// first version read 2 as LZ4 and 4 as ZSTD, which is lzma and xz by the
/// format's own numbering.  This reader decodes gzip, lz4 and zstd; the
/// other three are named [`abi::Error::Unsupported`] by the dispatch.
pub const COMPRESSION_GZIP: u16 = 1;
pub const COMPRESSION_LZ4: u16 = 5;
pub const COMPRESSION_ZSTD: u16 = 6;

/// Bit 15 of a metadata block's two-byte header: **set** means the block is
/// stored as it is, clear means compressed.  `SQUASHFS_COMPRESSED_BIT` in
/// the header; the first version had the sense inverted, which is the
/// inverse of the only convention a `mksquashfs` volume carries.
pub const METADATA_STORED: u16 = 1 << 15;
/// Bit 24 of a data block's size, or a fragment entry's: **set** means
/// stored.  `SQUASHFS_COMPRESSED_BIT_BLOCK`.
pub const BLOCK_STORED: u32 = 1 << 24;
/// The size word's payload: bit 24 names the kind, bits 0..24 the length.
pub const BLOCK_SIZE_MASK: u32 = !(1 << 24);
/// The fragment index and the xattr and lookup tables use this when there is
/// nothing to point at.
pub const TABLE_ABSENT: u64 = 0xFFFF_FFFF_FFFF_FFFF;

/// The xattr ID table begins with `xattr_table_start`@0, `xattr_ids`@8 and an
/// unused word at 12, then one u64 pointer per metadata block of IDs.  Sixteen
/// bytes per ID is also the index entry's own size, so one metadata block
/// indexes 512 IDs.
pub const XATTR_TABLE_HEADER_SIZE: usize = 16;
pub const XATTR_INDEX_ENTRY_SIZE: usize = 16;
pub const XATTRS_PER_INDEX_BLOCK: usize = METADATA_SIZE as usize / XATTR_INDEX_ENTRY_SIZE;

/// An xattr entry's type word carries the namespace in its low byte and the
/// out-of-line value flag above it.  The three namespaces this driver names
/// are the format's own numbers; a volume naming another is skipped by the
/// reader just as another reader skips a namespace it cannot name.
pub const XATTR_PREFIX_MASK: u16 = 0x00FF;
pub const XATTR_VALUE_OOL: u16 = 1 << 8;
pub const XATTR_TYPE_MASK: u16 = XATTR_PREFIX_MASK | XATTR_VALUE_OOL;
pub const XATTR_USER: u16 = 0;
pub const XATTR_TRUSTED: u16 = 1;
pub const XATTR_SECURITY: u16 = 2;

/// A parsed superblock, at `struct squashfs_super_block`'s own offsets:
/// `s_magic`@0, `inodes`@4, `mkfs_time`@8, `block_size`@12, `fragments`@16,
/// `compression`@20, `block_log`@22, `flags`@24, `no_ids`@26, `s_major`@28,
/// `s_minor`@30, `root_inode`@32, `bytes_used`@40, `id_table_start`@48,
/// `xattr_id_table_start`@56, `inode_table_start`@64,
/// `directory_table_start`@72, `fragment_table_start`@80 and
/// `lookup_table_start`@88.
///
/// The struct carries the fields the reader uses; `inodes`, `no_ids` and
/// `id_table_start` are parsed on the disk and not carried, because nothing
/// answers from them.  `xattr_id_table_start` is carried because the xattr
/// tables sit between the other tables and the end of the volume.
#[derive(Debug, Clone)]
pub struct Superblock {
    pub magic: u32,
    pub block_size: u32,
    pub fragments: u32,
    pub compression: u16,
    /// The root's inode reference: the high bits name the uncompressed
    /// metadata block, the low 16 the offset within it.
    pub root_inode: u64,
    pub bytes_used: u64,
    pub xattr_id_table_start: u64,
    pub inode_table_start: u64,
    pub directory_table_start: u64,
    pub fragment_table_start: u64,
}

impl Superblock {
    pub fn parse(buf: &[u8]) -> Option<Self> {
        if buf.len() < SUPERBLOCK_SIZE {
            return None;
        }
        let magic = get_u32(buf, 0);
        if magic != SQUASHFS_MAGIC {
            return None;
        }
        // The format's own sanity check, the kernel's `squashfs_fill_super`:
        // a superblock whose major version is not this reader's is a volume
        // from another generation of the format, not one misread.
        let major = get_u16(buf, 28);
        if major != 4 {
            return None;
        }
        Some(Self {
            magic,
            block_size: get_u32(buf, 12),
            fragments: get_u32(buf, 16),
            compression: get_u16(buf, 20),
            root_inode: get_u64(buf, 32),
            bytes_used: get_u64(buf, 40),
            xattr_id_table_start: get_u64(buf, 56),
            inode_table_start: get_u64(buf, 64),
            directory_table_start: get_u64(buf, 72),
            fragment_table_start: get_u64(buf, 80),
        })
    }

    /// Where an inode reference points, in the **decompressed** table: the
    /// reference's high bits are the uncompressed metadata block's index and
    /// its low 16 the offset within that block.  The kernel spells it
    /// `SQUASHFS_INODE_BLK(ino) + inode_table_start` for the disk position
    /// and `SQUASHFS_INODE_OFFSET(ino)` within the block.
    pub fn inode_position(&self, reference: u64) -> usize {
        let block = (reference >> 16) as usize;
        let offset = (reference & INODE_REF_OFFSET_MASK) as usize;
        block * METADATA_SIZE as usize + offset
    }

    /// How many fragment-table entries one metadata block holds.
    pub fn fragments_per_block(&self) -> u32 {
        METADATA_SIZE / 16
    }
}

// Inodes

#[derive(Debug, Clone)]
pub enum Inode {
    Directory(DirInode),
    File(FileInode),
    Symlink(SymlinkInode),
}

/// A basic directory inode, type 1: the 16-byte base, then `start_block`@16
/// and `nlink`@20 as u32s, `file_size`@24 and `offset`@26 as u16s, and
/// `parent_inode`@28 -- the link count and parent the driver does not carry.
/// `file_size` bounds the directory's own metadata walk
/// and `start_block`/`offset` say where it begins; a directory past the
/// u16's reach is the extended type 8, which this reader answers as
/// unsupported rather than half-reading.
#[derive(Debug, Clone)]
pub struct DirInode {
    /// Where the directory's entries start: an uncompressed-byte offset from
    /// the directory table's start, the kernel's `->start + directory_table`.
    pub start_block: u32,
    /// The offset within that uncompressed stream where the walk begins.
    pub offset: u16,
    /// The directory's metadata length, the walk's bound.
    pub file_size: u32,
    /// The extended inode's xattr ID, when the inode has one.
    pub xattr: Option<u32>,
}

/// A basic regular-file inode, type 2: the 16-byte base, then `start_block`@16,
/// `fragment`@20, `offset`@24 and `file_size`@28 as u32s, and the block list
/// of u32 sizes from @32.  A file whose size is a whole number of blocks
/// cannot carry a fragment -- the kernel refuses that shape, and this parse
/// answers it as corrupt for the same reason.
#[derive(Debug, Clone)]
pub struct FileInode {
    /// The absolute byte position of the file's first data block.
    pub start_block: u64,
    /// The fragment index and the offset within it that holds the tail.
    pub fragment: Option<(u32, u32)>,
    pub file_size: u64,
    /// One size word per full data block, exactly as the inode carries them.
    pub block_list: Vec<u32>,
    /// The extended inode's xattr ID, when the inode has one.
    pub xattr: Option<u32>,
}

/// A symlink inode, type 3: the 16-byte base, `nlink`@16 -- carried by the
/// parse and not by the driver -- `symlink_size`@20, and the target's bytes
/// from @24.
#[derive(Debug, Clone)]
pub struct SymlinkInode {
    pub target: Vec<u8>,
    /// The extended inode's xattr ID, when the inode has one.
    pub xattr: Option<u32>,
}

/// A fragment table entry, 16 bytes: `start_block`@0 (the absolute byte
/// position of the fragment's block), `size`@32 -- the same bit-24-means-
/// stored word a data block carries -- and `unused`@36.
#[derive(Debug, Clone)]
pub struct FragmentEntry {
    pub start_block: u64,
    pub size: u32,
}

/// How many full data blocks a file of `file_size` bytes has, and what its
/// block list must therefore hold.  A file with a fragment ends in one --
/// the kernel refuses a fragment whose file's size fills its last block
/// exactly -- so the list counts whole blocks only; a file without one puts
/// every block, the partial tail included, in the list.
pub fn full_block_count(file_size: u64, block_size: u64, fragment: bool) -> usize {
    if fragment {
        (file_size / block_size.max(1)) as usize
    } else {
        file_size.div_ceil(block_size.max(1)) as usize
    }
}

/// Parse an inode from the decompressed table at byte `offset`, with the
/// volume's block size, which is what turns a file's size into its block
/// list's length.
///
/// The answer carries the bytes consumed, because a file's block list
/// follows its header and the caller's next inode starts after it.
pub fn parse_inode(table: &[u8], offset: usize, block_size: u32) -> Option<(Inode, usize)> {
    let off = offset;
    if off + 16 > table.len() {
        return None;
    }
    let inode_type = get_u16(table, off);
    match inode_type {
        1 => {
            // Directory: the base, then start_block(4) nlink(4)
            // file_size(2) offset(2) parent(4) -- 32 bytes whole.
            if off + 32 > table.len() {
                return None;
            }
            Some((
                Inode::Directory(DirInode {
                    start_block: get_u32(table, off + 16),
                    offset: get_u16(table, off + 26),
                    file_size: get_u16(table, off + 24) as u32,
                    xattr: None,
                }),
                32,
            ))
        }
        8 => {
            // Extended directory: nlink(4) file_size(4) start_block(4)
            // parent(4) i_count(2) offset(2) xattr(4) -- 40 bytes whole.
            if off + 40 > table.len() {
                return None;
            }
            Some((
                Inode::Directory(DirInode {
                    start_block: get_u32(table, off + 24),
                    offset: get_u16(table, off + 34),
                    file_size: get_u32(table, off + 20),
                    xattr: Some(get_u32(table, off + 36)),
                }),
                40,
            ))
        }
        2 | 9 => {
            // A regular file's base is 32 bytes; the extended form widens
            // start_block and file_size to u64 and moves the block list from
            // 32 to 56, with `xattr`@52 in front of it.  A file with xattrs
            // is an extended inode, so the basic form has no ID to answer.
            let extended = inode_type == 9;
            let header = if extended { 56 } else { 32 };
            if off + header > table.len() {
                return None;
            }
            let start_block = if extended {
                get_u64(table, off + 16)
            } else {
                get_u32(table, off + 16) as u64
            };
            let fragment_index = get_u32(table, if extended { off + 44 } else { off + 20 });
            let fragment_offset = get_u32(table, if extended { off + 48 } else { off + 24 });
            let file_size = if extended {
                get_u64(table, off + 24)
            } else {
                get_u32(table, off + 28) as u64
            };
            let fragment = if fragment_index == 0xFFFF_FFFF {
                None
            } else {
                Some((fragment_index, fragment_offset))
            };
            let blocks = full_block_count(file_size, block_size as u64, fragment.is_some());
            let list_bytes = blocks.checked_mul(4)?;
            let total_len = header.checked_add(list_bytes)?;
            let end = off.checked_add(total_len)?;
            if end > table.len() {
                return None;
            }
            let mut block_list = Vec::with_capacity(blocks);
            for i in 0..blocks {
                block_list.push(get_u32(table, off + header + i * 4));
            }
            Some((
                Inode::File(FileInode {
                    start_block,
                    fragment,
                    file_size,
                    block_list,
                    xattr: if extended {
                        Some(get_u32(table, off + 52))
                    } else {
                        None
                    },
                }),
                total_len,
            ))
        }
        3 | 10 => {
            // Symlink: the base, nlink(4), symlink_size(4), then the bytes.
            // The extended form puts a u32 xattr ID after the target.
            if off + 24 > table.len() {
                return None;
            }
            let target_len = get_u32(table, off + 20) as usize;
            let tail = if inode_type == 10 { 4 } else { 0 };
            if off + 24 + target_len + tail > table.len() {
                return None;
            }
            Some((
                Inode::Symlink(SymlinkInode {
                    target: table[off + 24..off + 24 + target_len].to_vec(),
                    xattr: if inode_type == 10 {
                        Some(get_u32(table, off + 24 + target_len))
                    } else {
                        None
                    },
                }),
                24 + target_len + tail,
            ))
        }
        // Types 4..7 are the device, fifo and socket inodes and 11..14 their
        // extended forms; this driver reads directories, files and symlinks
        // and says so rather than guessing at the rest.
        _ => None,
    }
}

/// A parsed directory entry: the name and where the entry's inode sits in
/// the **decompressed** inode table.  The record's own `type` word -- 1 a
/// directory, 2 a file, 3 a symlink -- is what its inode repeats, and the
/// reader answers kinds from the inode, which is what size and readlink
/// need anyway.
#[derive(Debug, Clone)]
pub struct ParsedDirEntry {
    pub name: String,
    pub inode_offset: u32,
}

/// Parse a decompressed directory table's walk.
///
/// The table is groups of the format's two records: a 12-byte header --
/// `count` holding one less than the group's entry count, the entries'
/// shared inode-table block, and the group's base inode number -- then
/// `count + 1` entries of `offset`(2) `inode_number`(2) `type`(2) `size`(2)
/// and a name of `size + 1` bytes with **no** terminator.  An entry's inode
/// lives at header's block and the entry's own offset, and its number is the
/// header's plus the signed delta; the driver answers the position, which is
/// what lookup needs, and leaves the number to whoever reports one.
pub fn parse_dir_entries(data: &[u8]) -> Vec<ParsedDirEntry> {
    let mut entries = Vec::new();
    let mut offset = 0usize;

    while offset + 12 <= data.len() {
        let count = get_u32(data, offset) as usize + 1;
        let block = get_u32(data, offset + 4) as usize;
        // The header's own 12 bytes, then the entries, are the group's whole
        // extent; a count that would run past the data is a corrupt table
        // and ends the walk where the bytes end.
        let mut at = offset + 12;
        if count > 256 {
            break;
        }
        for _ in 0..count {
            if at + 8 > data.len() {
                return entries;
            }
            let entry_offset = get_u16(data, at) as usize;
            let name_size = get_u16(data, at + 6) as usize + 1;
            if at + 8 + name_size > data.len() {
                return entries;
            }
            let name = String::from_utf8_lossy(&data[at + 8..at + 8 + name_size]).into_owned();
            entries.push(ParsedDirEntry {
                name,
                inode_offset: (block * METADATA_SIZE as usize + entry_offset) as u32,
            });
            at += 8 + name_size;
        }
        offset = at;
    }

    entries
}

/// Parse a fragment table entry from 16 bytes.
pub fn parse_fragment_entry(raw: &[u8]) -> Option<FragmentEntry> {
    if raw.len() < 16 {
        return None;
    }
    Some(FragmentEntry {
        start_block: get_u64(raw, 0),
        size: get_u32(raw, 8),
    })
}

// byte reads

pub fn get_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

pub fn get_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

pub fn get_u64(buf: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        buf[off],
        buf[off + 1],
        buf[off + 2],
        buf[off + 3],
        buf[off + 4],
        buf[off + 5],
        buf[off + 6],
        buf[off + 7],
    ])
}
