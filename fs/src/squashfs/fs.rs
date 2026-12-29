//! fs/src/squashfs/fs.rs
//!
//! The reader's mechanics: metadata block chains, the inode table, directory
//! walks, file data with its block list, and the fragment table the tails
//! live in.  Every convention here is the format's own, and the two that the
//! first version had backwards are worth naming because they are the reason
//! no `mksquashfs` volume could be read at all:
//!
//! - A block's kind bit means **stored when set**, for metadata (`1 << 15` in
//!   the two-byte header) and for data (`1 << 24` in an inode's block list) and
//!   for fragment sizes alike.  `SQUASHFS_COMPRESSED_BIT` and
//!   `SQUASHFS_COMPRESSED_BIT_BLOCK` are both "uncompressed" flags.
//! - A data block carries **no length on the disk**.  Its size is the word in
//!   the owning inode's block list, and the compressed bytes begin at the
//!   address the previous block's size put them at.  A reader that looked for a
//!   header read the first two bytes of the compressed stream as one.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use abi::Error;
use block::BlockDevice;
use inflate::inflate_zlib;

use crate::types::XattrEntry;

use super::types::BLOCK_SIZE_MASK;
use super::types::BLOCK_STORED;
use super::types::COMPRESSION_GZIP;
use super::types::COMPRESSION_LZ4;
use super::types::COMPRESSION_ZSTD;
use super::types::DirInode;
use super::types::FileInode;
use super::types::FragmentEntry;
use super::types::METADATA_SIZE;
use super::types::ParsedDirEntry;
use super::types::Superblock;
use super::types::TABLE_ABSENT;
use super::types::XATTR_INDEX_ENTRY_SIZE;
use super::types::XATTR_PREFIX_MASK;
use super::types::XATTR_SECURITY;
use super::types::XATTR_TABLE_HEADER_SIZE;
use super::types::XATTR_TRUSTED;
use super::types::XATTR_TYPE_MASK;
use super::types::XATTR_USER;
use super::types::XATTR_VALUE_OOL;
use super::types::XATTRS_PER_INDEX_BLOCK;
use super::types::get_u16;
use super::types::get_u32;
use super::types::get_u64;
use super::types::parse_dir_entries;
use super::types::parse_fragment_entry;
use super::types::parse_inode;

// Superblock

pub fn read_superblock(device: &Arc<dyn BlockDevice>) -> Result<Superblock, Error> {
    let mut buf = [0u8; super::types::SUPERBLOCK_SIZE];
    read_device_bytes(device, 0, &mut buf)?;
    Superblock::parse(&buf).ok_or(Error::InvalidArgument)
}

// Decompression

/// Decompress one block of the volume's own compression into `out`, answering
/// the bytes written.  Gzip is the wrapper the format puts around deflate --
/// measured, a metadata block's first bytes are `78 da` -- and lzma, lzo and
/// xz are the codecs this tree does not carry, named rather than guessed.
pub fn decompress(sb: &Superblock, input: &[u8], out: &mut [u8]) -> Result<usize, Error> {
    match sb.compression {
        COMPRESSION_GZIP => inflate_zlib(input, out).map_err(|_| Error::InvalidArgument),
        COMPRESSION_LZ4 => crate::compress::lz4_decompress(input, out),
        COMPRESSION_ZSTD => super::zstd::zstd_decompress(input, out),
        _ => Err(Error::Unsupported),
    }
}

// Inode table loading

/// Load and decompress the inode table: the metadata chain from
/// `inode_table_start` to `directory_table_start`, both absolute byte
/// positions the superblock names.  The first version read the chain from
/// "just after the superblock", which on a real volume is the data blocks'
/// own bytes, not a table anyone wrote.
pub fn load_inode_table(device: &Arc<dyn BlockDevice>, sb: &Superblock) -> Result<Vec<u8>, Error> {
    if sb.inode_table_start + 2 > sb.directory_table_start
        || sb.directory_table_start > sb.bytes_used
    {
        return Err(Error::InvalidArgument);
    }
    read_metadata_chain(device, sb, sb.inode_table_start, sb.directory_table_start)
}

// Directory reading

/// Read a directory's entries, walking the directory table from the inode's
/// own `start_block`/`offset` for the `file_size` bytes its metadata spans.
///
/// The walk is the kernel's `squashfs_readdir`: groups of one 12-byte header
/// and `count + 1` entries, each entry advancing the consumed count by its
/// record and its name, until the count reaches the directory's size.  The
/// entries' inode positions are relative to the **inode** table, which is
/// what the header's `start_block` blocks count.
pub fn read_dir_entries(
    device: &Arc<dyn BlockDevice>,
    sb: &Superblock,
    dir_inode: &DirInode,
) -> Result<Vec<ParsedDirEntry>, Error> {
    if dir_inode.file_size == 0 {
        return Ok(Vec::new());
    }
    let start = sb.directory_table_start + dir_inode.start_block as u64;
    let end = start + dir_inode.file_size as u64;
    if end > sb.bytes_used {
        return Err(Error::InvalidArgument);
    }
    let whole = read_metadata_chain(device, sb, start, end)?;

    // The walk begins at the inode's own offset within the chain's first
    // block, and the bytes it consumes are what `file_size` bounds.
    let from = dir_inode.offset as usize;
    if from >= whole.len() {
        return Err(Error::InvalidArgument);
    }
    Ok(parse_dir_entries(&whole[from..]))
}

// File data reading

/// Read file data at an arbitrary offset into `buffer`.
///
/// The blocks are consecutive on the disk and each one's length is the word
/// the inode's block list carries: bit 24 set is stored, clear is
/// compressed, and the low 24 bits are the on-disk length either way.  A
/// file whose size is not a whole number of blocks ends in a fragment --
/// the fragment table names its block, the inode's `offset` the position
/// within it -- and the tail comes from there, decompressed whole and
/// sliced.
pub fn read_file(
    device: &Arc<dyn BlockDevice>,
    sb: &Superblock,
    file: &FileInode,
    offset: u64,
    buffer: &mut [u8],
) -> Result<usize, Error> {
    if offset >= file.file_size {
        return Ok(0);
    }
    if buffer.is_empty() {
        return Ok(0);
    }

    let block_size = sb.block_size.max(1) as u64;
    let want_end = offset
        .checked_add(buffer.len() as u64)
        .ok_or(Error::InvalidArgument)?
        .min(file.file_size);
    let want = (want_end - offset) as usize;
    let mut written = 0usize;

    // The full data blocks, each read from its own position and length.
    let full = file.block_list.len();
    let mut disk_at = file.start_block;
    for (index, &size_word) in file.block_list.iter().enumerate() {
        // Where this block's bytes sit in the file, and what the read
        // wants from them.
        let file_start = (index as u64)
            .checked_mul(block_size)
            .ok_or(Error::InvalidArgument)?;
        let file_end = file_start
            .checked_add(block_size)
            .ok_or(Error::InvalidArgument)?;
        let block_bytes = (size_word & BLOCK_SIZE_MASK) as u64;
        if want_end <= file_start || offset >= file_end {
            disk_at = disk_at
                .checked_add(block_bytes)
                .ok_or(Error::InvalidArgument)?;
            continue;
        }
        let mut out = vec![0u8; sb.block_size.max(1) as usize];
        let got = read_one_block(device, sb, disk_at, size_word, &mut out)?;
        disk_at = disk_at
            .checked_add(block_bytes)
            .ok_or(Error::InvalidArgument)?;

        // The block's own extent: a stored or compressed block never
        // decompresses past the block size, and the file's last full block
        // may hold less.
        let usable_end = (file_end as usize).min(file.file_size as usize);
        let usable = got.min(usable_end - file_start as usize);
        let from = offset.saturating_sub(file_start) as usize;
        let to = want_end.saturating_sub(file_start).min(usable as u64) as usize;
        if from < to {
            let bytes = &out[from..to];
            buffer[written..written + bytes.len()].copy_from_slice(bytes);
            written += bytes.len();
        }
        if written >= want {
            break;
        }
    }
    let _ = full;

    // The tail, from the fragment the inode names.
    if let Some((fragment_index, fragment_offset)) = file.fragment {
        let tail_start = full as u64 * block_size;
        if want_end > tail_start && offset < file.file_size {
            let tail_len = (file.file_size - tail_start) as usize;
            let fragment = read_fragment(device, sb, fragment_index)?;
            let mut block = vec![0u8; METADATA_SIZE as usize];
            let got = read_one_block(device, sb, fragment.start_block, fragment.size, &mut block)?;
            let usable = got.min(METADATA_SIZE as usize);
            let from = (fragment_offset as usize).min(usable);
            let to = from
                .checked_add(tail_len)
                .ok_or(Error::InvalidArgument)?
                .min(usable);
            if to <= from {
                return Err(Error::InvalidArgument);
            }
            let slice_from = (offset.max(tail_start) - tail_start) as usize;
            let slice_to = (want_end.max(tail_start) - tail_start) as usize;
            let lo = from.checked_add(slice_from).ok_or(Error::InvalidArgument)?;
            let hi = from.checked_add(slice_to).ok_or(Error::InvalidArgument)?;
            if lo > hi || hi > to {
                return Err(Error::InvalidArgument);
            }
            let bytes = &block[lo..hi];
            buffer[written..written + bytes.len()].copy_from_slice(bytes);
            written += bytes.len();
        }
    }

    Ok(written.min(want))
}

/// Read and, if its size word says so, decompress one block whose on-disk
/// bytes begin at `disk_at`, into `out`.  The size word is the format's own:
/// bit 24 names stored, the low 24 the length.
fn read_one_block(
    device: &Arc<dyn BlockDevice>,
    sb: &Superblock,
    disk_at: u64,
    size_word: u32,
    out: &mut [u8],
) -> Result<usize, Error> {
    let length = (size_word & BLOCK_SIZE_MASK) as usize;
    if length == 0 {
        return Ok(0);
    }
    if length > out.len() {
        return Err(Error::InvalidArgument);
    }
    let raw = read_device_vec(device, disk_at, length)?;
    if size_word & BLOCK_STORED != 0 {
        let n = out.len().min(raw.len());
        out[..n].copy_from_slice(&raw[..n]);
        Ok(n)
    } else {
        decompress(sb, &raw, out)
    }
}

/// Look up one fragment table entry.
///
/// The table's index is plain u64s at `fragment_table_start`, one per
/// metadata block of entries -- `SQUASHFS_FRAGMENT_INDEXES(fragments)` of
/// them -- and each indexed block is metadata-format compressed, holding up
/// to 512 sixteen-byte entries.
fn read_fragment(
    device: &Arc<dyn BlockDevice>,
    sb: &Superblock,
    fragment_index: u32,
) -> Result<FragmentEntry, Error> {
    if sb.fragments == 0
        || fragment_index >= sb.fragments
        || sb.fragment_table_start == TABLE_ABSENT
    {
        return Err(Error::InvalidArgument);
    }
    let per_block = sb.fragments_per_block();
    let slot = fragment_index / per_block;
    let within = (fragment_index % per_block) as usize * 16;

    let index_at = sb.fragment_table_start + slot as u64 * 8;
    let mut index_word = [0u8; 8];
    read_device_bytes(device, index_at, &mut index_word)?;
    let block_at = u64::from_le_bytes(index_word);
    if block_at == TABLE_ABSENT {
        return Err(Error::InvalidArgument);
    }

    let mut block = vec![0u8; METADATA_SIZE as usize];
    read_metadata_block_at(device, sb, block_at, &mut block)?;
    parse_fragment_entry(&block[within..within + 16]).ok_or(Error::InvalidArgument)
}

// Extended attributes

/// Turn an xattr position into an offset in the decompressed value stream.
///
/// The format packs a metadata-block index in the high sixteen bits and a
/// byte offset within that block in the low ones, the same shape an inode
/// reference carries.  The chain read below concatenates those blocks at
/// `METADATA_SIZE` strides, so the block index becomes the stride's offset.
fn xattr_position(position: u64) -> Option<usize> {
    let block = (position >> 16) as usize;
    let offset = (position & 0xFFFF) as usize;
    block
        .checked_mul(METADATA_SIZE as usize)?
        .checked_add(offset)
}

/// Read one inode's extended attributes.
///
/// The inode carries an xattr ID, which indexes a table of sixteen-byte
/// entries at `xattr_id_table_start`.  Each entry names a position in the
/// value stream and a count; the stream itself is a metadata chain from
/// `xattr_table_start` to the ID table.  The type word's low byte selects a
/// namespace whose prefix the format does not store, and bit eight says the
/// value is a reference to another position in the same stream.
pub fn read_xattrs(
    device: &Arc<dyn BlockDevice>,
    sb: &Superblock,
    id: u32,
) -> Result<Vec<XattrEntry>, Error> {
    let table_at = sb.xattr_id_table_start;
    if table_at == TABLE_ABSENT {
        return Ok(Vec::new());
    }
    if table_at > sb.bytes_used || sb.bytes_used - table_at < XATTR_TABLE_HEADER_SIZE as u64 {
        return Err(Error::InvalidArgument);
    }
    let mut header = [0u8; XATTR_TABLE_HEADER_SIZE];
    read_device_bytes(device, table_at, &mut header)?;
    let values_start = get_u64(&header, 0);
    let ids = get_u32(&header, 8);
    if id >= ids || values_start >= table_at {
        return Err(Error::InvalidArgument);
    }

    let slot = (id as usize) / XATTRS_PER_INDEX_BLOCK;
    let index_at = table_at + XATTR_TABLE_HEADER_SIZE as u64 + slot as u64 * 8;
    let mut pointer = [0u8; 8];
    read_device_bytes(device, index_at, &mut pointer)?;
    let index_block = u64::from_le_bytes(pointer);
    if index_block == TABLE_ABSENT || index_block >= table_at {
        return Err(Error::InvalidArgument);
    }

    let mut index = vec![0u8; METADATA_SIZE as usize];
    read_metadata_block_at(device, sb, index_block, &mut index)?;
    let within = (id as usize % XATTRS_PER_INDEX_BLOCK) * XATTR_INDEX_ENTRY_SIZE;
    if within + XATTR_INDEX_ENTRY_SIZE > index.len() {
        return Err(Error::InvalidArgument);
    }
    let position = get_u64(&index, within);
    let count = get_u32(&index, within + 8);

    let stream = read_metadata_chain(device, sb, values_start, table_at)?;
    let mut at = xattr_position(position).ok_or(Error::InvalidArgument)?;
    let mut out = Vec::new();
    for _ in 0..count {
        have(&stream, at, 4)?;
        let word = get_u16(&stream, at);
        let name_len = get_u16(&stream, at + 2) as usize;
        at += 4;
        have(&stream, at, name_len + 4)?;
        let name = stream[at..at + name_len].to_vec();
        at += name_len;
        let inline_len = get_u32(&stream, at) as usize;
        at += 4;

        // A type with bits outside the namespace and the OOL flag names a
        // prefix this reader cannot form, so the attribute is skipped just
        // as another reader skips a name it has no handler for.
        let prefix: Option<&[u8]> = if word & !XATTR_TYPE_MASK != 0 {
            None
        } else {
            match word & XATTR_PREFIX_MASK {
                XATTR_USER => Some(b"user."),
                XATTR_TRUSTED => Some(b"trusted."),
                XATTR_SECURITY => Some(b"security."),
                _ => None,
            }
        };

        let value = if word & XATTR_VALUE_OOL != 0 {
            // An OOL value's inline area is a `vsize` word that must say
            // eight, then the eight-byte reference.  The real value starts
            // with its own `vsize` word at the referenced position.
            if inline_len != 8 {
                return Err(Error::InvalidArgument);
            }
            have(&stream, at, 8)?;
            let mut reference = [0u8; 8];
            reference.copy_from_slice(&stream[at..at + 8]);
            at += 8;
            let elsewhere =
                xattr_position(u64::from_le_bytes(reference)).ok_or(Error::InvalidArgument)?;
            have(&stream, elsewhere, 4)?;
            let value_len = get_u32(&stream, elsewhere) as usize;
            have(&stream, elsewhere + 4, value_len)?;
            stream[elsewhere + 4..elsewhere + 4 + value_len].to_vec()
        } else {
            have(&stream, at, inline_len)?;
            let inline = stream[at..at + inline_len].to_vec();
            at += inline_len;
            inline
        };

        if let Some(prefix) = prefix {
            let mut full = Vec::with_capacity(prefix.len() + name.len());
            full.extend_from_slice(prefix);
            full.extend_from_slice(&name);
            out.push(XattrEntry::new(full, value));
        }
    }
    Ok(out)
}

/// Answer whether `need` bytes are readable from `at` without slicing past
/// the end.  Written as subtraction so an `at` beyond the end is one check
/// rather than an overflow waiting to happen.
fn have(stream: &[u8], at: usize, need: usize) -> Result<(), Error> {
    if at > stream.len() || stream.len() - at < need {
        Err(Error::InvalidArgument)
    } else {
        Ok(())
    }
}

// Metadata block chains

/// Read a metadata chain from `start` to `end`, both absolute byte
/// positions, concatenating the blocks' decompressed bytes.
///
/// Each block is a two-byte header -- bit 15 set means stored, the low 15
/// the on-disk length -- followed by those bytes.  The first version had
/// that bit inverted, so every `mksquashfs` volume read as compressed what
/// the tool stored and as stored what it compressed.
pub fn read_metadata_chain(
    device: &Arc<dyn BlockDevice>,
    sb: &Superblock,
    start: u64,
    end: u64,
) -> Result<Vec<u8>, Error> {
    let mut output = Vec::new();
    let mut at = start;
    while at + 2 <= end {
        let mut hdr = [0u8; 2];
        read_device_bytes(device, at, &mut hdr)?;
        let word = u16::from_le_bytes(hdr);
        let length = (word & !super::types::METADATA_STORED) as usize;
        at += 2;
        if length == 0 {
            break;
        }
        let raw = read_device_vec(device, at, length)?;
        at += length as u64;

        if word & super::types::METADATA_STORED != 0 {
            output.extend_from_slice(&raw);
        } else {
            let mut out = vec![0u8; METADATA_SIZE as usize];
            let n = decompress(sb, &raw, &mut out)?;
            output.extend_from_slice(&out[..n]);
        }
    }
    Ok(output)
}

/// Decompress one metadata-format block at an absolute position into `out`.
///
/// The xattr tables and the fragment table store their entries this way,
/// which is why the position is absolute and the header is read here rather
/// than assumed.
fn read_metadata_block_at(
    device: &Arc<dyn BlockDevice>,
    sb: &Superblock,
    at: u64,
    out: &mut [u8],
) -> Result<(), Error> {
    let mut hdr = [0u8; 2];
    read_device_bytes(device, at, &mut hdr)?;
    let word = u16::from_le_bytes(hdr);
    let length = (word & !super::types::METADATA_STORED) as usize;
    if length == 0 {
        return Err(Error::InvalidArgument);
    }
    let raw = read_device_vec(device, at + 2, length)?;
    if word & super::types::METADATA_STORED != 0 {
        let n = out.len().min(raw.len());
        out[..n].copy_from_slice(&raw[..n]);
    } else {
        decompress(sb, &raw, out)?;
    }
    Ok(())
}

/// An inode table, re-parsed through [`parse_inode`] with the volume's block
/// size, which is what a file's block list length is derived from.
pub fn inode_at(
    table: &[u8],
    sb: &Superblock,
    position: usize,
) -> Result<(super::types::Inode, usize), Error> {
    parse_inode(table, position, sb.block_size).ok_or(Error::InvalidArgument)
}

// Block-device byte I/O

fn read_device_bytes(
    device: &Arc<dyn BlockDevice>,
    byte_offset: u64,
    buf: &mut [u8],
) -> Result<(), Error> {
    if buf.is_empty() {
        return Ok(());
    }

    let dev_bs = device.block_size() as u64;
    let start_lba = byte_offset / dev_bs;
    let start_off = (byte_offset % dev_bs) as usize;
    let end_byte = byte_offset + buf.len() as u64;
    let end_lba = end_byte.div_ceil(dev_bs);

    let total_blocks = (end_lba - start_lba) as usize;
    let mut scratch = vec![0u8; total_blocks * dev_bs as usize];

    for i in 0..total_blocks {
        let lba = start_lba + i as u64;
        let block_buf = &mut scratch[i * dev_bs as usize..][..dev_bs as usize];
        device.read_blocks(lba, block_buf)?;
    }

    buf.copy_from_slice(&scratch[start_off..start_off + buf.len()]);
    Ok(())
}

fn read_device_vec(
    device: &Arc<dyn BlockDevice>,
    byte_offset: u64,
    len: usize,
) -> Result<Vec<u8>, Error> {
    let mut buf = vec![0u8; len];
    read_device_bytes(device, byte_offset, &mut buf)?;
    Ok(buf)
}

// The write path.  Scope: one operation on one shape, a write that
// fits the single uncompressed block the file already has.  SquashFS stores
// each block's length in the inode's block list, and a write that changed a
// length would have to rewrite that list in compressed metadata, which moves
// the table.  An in-place write changes no length and moves nothing.

/// Write `data` into the device at `byte_offset`, changing only the sectors it
/// touches.
///
/// The mirror of [`read_device_bytes`], and it is a read-modify-write per
/// sector at the two ends: a write that starts or ends inside a sector must
/// keep the bytes beside it, because the sector's other half belongs to
/// something else.
pub fn write_device_bytes(
    device: &Arc<dyn BlockDevice>,
    byte_offset: u64,
    data: &[u8],
) -> Result<(), Error> {
    if data.is_empty() {
        return Ok(());
    }
    let dev_bs = device.block_size() as u64;
    let start_lba = byte_offset / dev_bs;
    let start_off = (byte_offset % dev_bs) as usize;
    let end_byte = byte_offset + data.len() as u64;
    let end_lba = end_byte.div_ceil(dev_bs);
    let total_blocks = (end_lba - start_lba) as usize;

    let mut written = 0usize;
    for i in 0..total_blocks {
        let lba = start_lba + i as u64;
        let mut sector = vec![0u8; dev_bs as usize];
        // The first and last sectors are changed, not replaced: the bytes
        // beside the write are somebody else's.
        let lo = if i == 0 { start_off } else { 0 };
        let hi = (data.len() - written).min(dev_bs as usize - lo);
        if lo > 0 || hi < dev_bs as usize {
            device.read_blocks(lba, &mut sector)?;
        }
        sector[lo..lo + hi].copy_from_slice(&data[written..written + hi]);
        device.write_blocks(lba, &sector)?;
        written += hi;
    }
    Ok(())
}

/// Whether a file's data is one uncompressed block this driver can overwrite.
///
/// The facts the write path is keyed on come from the inode now, not from a
/// header: the block list's one entry says stored, and the file's size fits
/// the block.  A compressed block, a multi-block file and a file with a
/// fragment are all shapes whose lengths would move.
pub fn in_place_target(sb: &Superblock, file: &FileInode) -> Result<InPlaceBlock, Error> {
    if file.file_size == 0 || file.file_size > sb.block_size as u64 {
        return Err(Error::PermissionDenied);
    }
    if file.fragment.is_some() {
        return Err(Error::PermissionDenied);
    }
    let first = *file.block_list.first().ok_or(Error::PermissionDenied)?;
    if first & BLOCK_STORED == 0 {
        // Compressed: the tree has no compressor, and a recompressed block of
        // a different size would move every byte after it.
        return Err(Error::PermissionDenied);
    }
    Ok(InPlaceBlock {
        data_at: file.start_block,
        block_len: (first & BLOCK_SIZE_MASK) as usize,
    })
}

/// Where an in-place write lands, and how much room the block has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InPlaceBlock {
    /// The device byte offset of the block's first data byte.
    pub data_at: u64,
    /// How many bytes the block holds.
    pub block_len: usize,
}

/// Overwrite part of a file's one uncompressed block, in place.
///
/// The whole write path: the bytes go where the file's block already
/// is, and no length on the volume changes, so nothing after the block moves.
pub fn write_file_in_place(
    device: &Arc<dyn BlockDevice>,
    _sb: &Superblock,
    file: &FileInode,
    offset: u64,
    buffer: &[u8],
) -> Result<usize, Error> {
    let target = in_place_target(_sb, file)?;
    let end = offset.saturating_add(buffer.len() as u64);
    if end > file.file_size {
        // Growing a SquashFS file means a new block and a new inode, which is
        // a create by another name; and the block's own length is what the
        // inode's block list says, so a write past it would need that list
        // rewritten in compressed metadata.
        return Err(Error::PermissionDenied);
    }
    if buffer.is_empty() {
        return Ok(0);
    }
    if end > target.block_len as u64 {
        return Err(Error::NoSpace);
    }
    write_device_bytes(device, target.data_at + offset, buffer)?;
    Ok(buffer.len())
}
