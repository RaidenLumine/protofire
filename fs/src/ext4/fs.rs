//! fs/src/ext4/fs.rs
//!
//! The volume's core: block input and output through the cache, inode and
//! block-group input and output, the indirect-block model, directory scanning
//! and mutation, the allocator, and the flush that carries the journal's
//! transaction around it.  The extent tree is `extents.rs`.
//!
//! ## The two block-mapping models, and why both are here
//!
//! ext4 volumes map a file's blocks two ways: an extent tree rooted in the
//! inode's `i_block` area, or the classic direct-and-indirect pointer array
//! an ext2 volume uses.  A volume whose superblock carries the extents
//! feature gives regular files the tree.  Directories this driver makes take
//! the array, directories another tool made may have either, and an inode
//! keeps the model it was made with.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use sync::Mutex;

use abi::Error;
use abi::Result;

use crate::block_cache::BlockCache;
use block::BLOCK_SIZE;
use unicode::eq_unicode_insensitive;

use crate::types::Metadata;
use crate::types::NodeKind;
use crate::types::SecurityDescriptor;

use super::checksum;
use super::constants::*;
use super::journal::JournalWriter;
use super::journal::replay_ext4_journal;
use super::types::*;

/// How many parsed inodes the volume keeps in memory.
///
/// A `stat` or `open` of a three-component path reads the same directory and
/// file inodes on every call; with the block cache indexed separately, the
/// remaining cost of a repeated lookup was re-reading those inode slots and
/// allocating a block buffer for each.  Every metadata write clears the
/// cache, so a reader never sees a stale inode after a create, truncate or
/// size update.
const INODE_CACHE_KEPT: usize = 64;

/// Parsed inodes kept from earlier reads, keyed by inode number.
#[derive(Default)]
struct InodeCache {
    entries: Vec<(u32, Ext4Inode)>,
}

/// The volume's internal state, shared between the [`super::Ext4Volume`] and
/// every node it hands out.
pub(super) struct Ext4Fs {
    pub(super) device: Arc<dyn block::QueuedBlockDevice>,
    pub(super) cache: BlockCache,
    pub(super) sb: Ext4Superblock,
    bg_descriptors: Mutex<Vec<Ext4BgDescriptor>>,
    /// Whether the device refused writes to begin with: every mutating
    /// operation answers [`Error::PermissionDenied`] when it is.
    read_only: bool,
    /// One block-sized scratch buffer, reused rather than reallocated on
    /// every indirect-block pointer read.
    block_buf: Mutex<Vec<u8>>,
    /// The journal's writer, when the volume carries a journal and was
    /// mounted writable.  Metadata writes are logged to it before they land.
    journal_writer: Option<Mutex<JournalWriter>>,
    /// Whether the journal had something to replay at open, which
    /// `check_and_repair` reports.
    pub(super) journal_replayed: bool,
    /// Parsed inodes kept from earlier reads, cleared by every metadata write.
    inode_cache: Mutex<InodeCache>,
    pub(super) profiler: crate::profiler::FsProfiler,
}

impl Ext4Fs {
    /// Open a volume from a device: validate the superblock, cache the group
    /// descriptors, replay a dirty journal, and open the writer when the
    /// volume is writable.
    ///
    /// The device arrives as its queued half, which is what the cache reads
    /// and writes through; every device this tree has implements both
    /// halves, and the queued one is the superset the cache needs.
    pub(super) fn open(device: Arc<dyn block::QueuedBlockDevice>) -> Result<Self> {
        let read_only = device.is_read_only();
        let cache = BlockCache::new(device.clone());
        let sb = Self::read_superblock(&cache)?;
        let block_size = sb.block_size();
        let bg_descriptors = Self::read_bg_descriptors(&sb, &cache)?;

        // A dirty journal replays before anything reads a byte: its
        // transactions describe writes the crash cut short, and the volume
        // those writes touched is not the volume the disk holds until they
        // land.
        let mut journal_writer = None;
        let mut journal_replayed = false;
        if sb.feature_compat & EXT4_FEATURE_COMPAT_HAS_JOURNAL != 0 {
            match replay_ext4_journal(&cache, &sb, &bg_descriptors) {
                Ok(replayed) => journal_replayed = replayed,
                Err(_) => {
                    // Replay failed; the volume mounts with the journal
                    // ignored rather than refused, a volume a broken
                    // journal leaves is still a volume, and refusing it
                    // would leave the machine with no disk at all.
                }
            }
            if !read_only
                && let Ok(journal_inode) =
                    read_inode_raw(&cache, &sb, &bg_descriptors, EXT4_JOURNAL_INO)
                && let Some(writer) = JournalWriter::open(&cache, &journal_inode, &sb)
            {
                journal_writer = Some(Mutex::new(writer));
            }
        }

        Ok(Self {
            device,
            cache,
            sb,
            bg_descriptors: Mutex::new(bg_descriptors),
            read_only,
            block_buf: Mutex::new(vec![0_u8; block_size]),
            journal_writer,
            journal_replayed,
            inode_cache: Mutex::new(InodeCache::default()),
            profiler: crate::profiler::FsProfiler::default(),
        })
    }

    pub(super) fn block_size(&self) -> usize {
        self.sb.block_size()
    }

    fn sectors_per_block(&self) -> u64 {
        (self.block_size() / BLOCK_SIZE) as u64
    }

    /// Whether the volume takes writes at all.
    pub(super) fn check_writable(&self) -> Result<()> {
        if self.read_only {
            Err(Error::PermissionDenied)
        } else {
            Ok(())
        }
    }

    fn block_to_lba(&self, ext4_block: u64) -> u64 {
        ext4_block * self.sectors_per_block()
    }

    /// Read one ext4 block, which may span several of the device's sectors.
    pub(super) fn read_block(&self, ext4_block: u64, buffer: &mut [u8]) -> Result<()> {
        let block_size = self.block_size();
        let lba = self.block_to_lba(ext4_block);
        let sector_count = self.sectors_per_block() as usize;

        assert!(buffer.len() >= block_size);
        for i in 0..sector_count {
            let sector_buf = &mut buffer[i * BLOCK_SIZE..(i + 1) * BLOCK_SIZE];
            self.cache.read_cached(lba + i as u64, sector_buf)?;
        }
        Ok(())
    }

    /// Write one file data block through the cache, not the journal.
    ///
    /// A crash may leave a file's newest bytes missing, which is what
    /// data=writeback promises; it cannot leave the volume's metadata
    /// pointing at a half-written block, because metadata still goes through
    /// [`Self::write_block`].  Journalling the data as well doubled every
    /// byte written and wrapped the journal on every large write.
    pub(super) fn write_data_block(&self, ext4_block: u64, data: &[u8]) -> Result<()> {
        self.check_writable()?;
        let lba = self.block_to_lba(ext4_block);
        let sector_count = self.sectors_per_block() as usize;
        assert!(data.len() >= self.block_size());
        for i in 0..sector_count {
            let chunk = &data[i * BLOCK_SIZE..(i + 1) * BLOCK_SIZE];
            self.cache.write_back(lba + i as u64, chunk)?;
        }
        Ok(())
    }

    /// Write one ext4 block through the journal and the cache.
    ///
    /// The write-ahead log comes first: the block is journalled before it is
    /// written to its final place, which is what makes a crash leave the
    /// volume with the transaction's older self rather than a half-written
    /// newer one.  This is the metadata path; file data uses
    /// [`Self::write_data_block`].
    pub(super) fn write_block(&self, ext4_block: u64, data: &[u8]) -> Result<()> {
        self.check_writable()?;
        self.inode_cache.lock().entries.clear();
        if let Some(ref jw) = self.journal_writer {
            let mut jw = jw.lock();
            let _ = jw.write_block(&self.cache, ext4_block, data);
        }
        let lba = self.block_to_lba(ext4_block);
        let sector_count = self.sectors_per_block() as usize;
        assert!(data.len() >= self.block_size());
        for i in 0..sector_count {
            let chunk = &data[i * BLOCK_SIZE..(i + 1) * BLOCK_SIZE];
            self.cache.write_back(lba + i as u64, chunk)?;
        }
        Ok(())
    }

    /// The flush everything ends with: the journal's transaction around the
    /// metadata flush, the group descriptors and superblock inside it, and
    /// the cache's own write-back when there is no journal to order it.
    pub(super) fn flush_all(&self) -> Result<()> {
        if let Some(ref jw) = self.journal_writer {
            let mut jw = jw.lock();
            jw.begin_tx(&self.cache)?;
            drop(jw);
            self.write_bg_descriptors()?;
            self.write_superblock()?;
            let mut jw = self.journal_writer.as_ref().expect("checked above").lock();
            jw.commit_tx(&self.cache)?;
        } else {
            self.write_bg_descriptors()?;
            self.write_superblock()?;
            self.cache.flush()?;
            self.device.flush()?;
        }
        Ok(())
    }

    // the superblock and the group descriptors

    /// Read and validate the superblock.
    ///
    /// The three feature words are consecutive from `0x5C`, and they are read
    /// in that order: compat at `0x5C`, incompat at `0x60`.  An earlier
    /// version of the driver this arithmetic came from read them one word
    /// late, which made every real volume look like it carried unknown
    /// incompat features, and nothing in that tree could see it, because the
    /// only test that opened the driver fed it random bytes and accepted any
    /// error.
    pub(super) fn read_superblock(cache: &BlockCache) -> Result<Ext4Superblock> {
        let start_lba = SUPERBLOCK_BYTE_OFFSET / BLOCK_SIZE as u64;
        let lba_count = SUPERBLOCK_SIZE / BLOCK_SIZE;
        let mut raw = [0_u8; SUPERBLOCK_SIZE];

        for i in 0..lba_count {
            let mut sector = [0_u8; BLOCK_SIZE];
            cache.read_cached(start_lba + i as u64, &mut sector)?;
            let offset = i * BLOCK_SIZE;
            let end = (offset + BLOCK_SIZE).min(SUPERBLOCK_SIZE);
            raw[offset..end].copy_from_slice(&sector[..end - offset]);
        }

        let magic = u16::from_le_bytes([raw[0x38], raw[0x39]]);
        if magic != EXT4_MAGIC {
            return Err(Error::NotFound);
        }

        let word = |at: usize| u32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]]);
        let half = |at: usize| u16::from_le_bytes([raw[at], raw[at + 1]]);
        let feature_incompat = word(0x60);
        let feature_ro_compat = word(0x64);
        let wide = feature_incompat & EXT4_FEATURE_INCOMPAT_64BIT != 0;
        let checksums = feature_ro_compat & EXT4_FEATURE_RO_COMPAT_METADATA_CSUM != 0;

        let sb = Ext4Superblock {
            inodes_count: u32::from_le_bytes([raw[0x00], raw[0x01], raw[0x02], raw[0x03]]),
            blocks_count: u32::from_le_bytes([raw[0x04], raw[0x05], raw[0x06], raw[0x07]]),
            first_data_block: u32::from_le_bytes([raw[0x14], raw[0x15], raw[0x16], raw[0x17]]),
            log_block_size: u32::from_le_bytes([raw[0x18], raw[0x19], raw[0x1A], raw[0x1B]]),
            blocks_per_group: u32::from_le_bytes([raw[0x20], raw[0x21], raw[0x22], raw[0x23]]),
            inodes_per_group: u32::from_le_bytes([raw[0x28], raw[0x29], raw[0x2A], raw[0x2B]]),
            magic,
            rev_level: u32::from_le_bytes([raw[0x4C], raw[0x4D], raw[0x4E], raw[0x4F]]),
            inode_size: u16::from_le_bytes([raw[0x58], raw[0x59]]),
            feature_compat: u32::from_le_bytes([raw[0x5C], raw[0x5D], raw[0x5E], raw[0x5F]]),
            feature_incompat,
            feature_ro_compat,
            desc_size: if wide { half(0xFE) as usize } else { 32 },
            reserved_gdt_blocks: half(0xCE) as u32,
            backup_groups: [word(0x24C), word(0x250)],
            checksum_seed: checksums.then(|| {
                if feature_incompat & EXT4_FEATURE_INCOMPAT_CSUM_SEED != 0 {
                    word(0x270)
                } else {
                    checksum::crc(!0, &raw[0x68..0x78])
                }
            }),
        };

        // A volume whose incompat word names a feature this driver cannot
        // read is a volume whose bytes this driver would be guessing at.
        if sb.feature_incompat & !EXT4_FEATURE_INCOMPAT_SUPPORTED != 0 {
            return Err(Error::Unsupported);
        }

        let block_size = sb.block_size();
        if !(1024..=4096).contains(&block_size) || !block_size.is_power_of_two() {
            return Err(Error::DeviceError);
        }

        // Block numbers here are 32 bits, and so is every descriptor field
        // read, so a volume that needs the high halves is refused whole.
        if wide && word(0x150) != 0 {
            return Err(Error::Unsupported);
        }
        let narrowest = if wide { 64 } else { 32 };
        if sb.blocks_per_group == 0
            || sb.inodes_per_group == 0
            || sb.blocks_count <= sb.first_data_block
            || !sb.desc_size.is_power_of_two()
            || !(narrowest..=block_size).contains(&sb.desc_size)
        {
            return Err(Error::DeviceError);
        }

        let inode_size = inode_size_of(&sb);
        if !(EXT4_GOOD_OLD_INODE_SIZE..=block_size).contains(&inode_size) {
            return Err(Error::InvalidArgument);
        }
        // Every inode number must land in a group descriptor that exists.
        if u64::from(sb.inodes_count)
            > u64::from(sb.block_group_count()) * u64::from(sb.inodes_per_group)
        {
            return Err(Error::DeviceError);
        }

        Ok(sb)
    }

    pub(super) fn read_bg_descriptors(
        sb: &Ext4Superblock,
        cache: &BlockCache,
    ) -> Result<Vec<Ext4BgDescriptor>> {
        let block_size = sb.block_size();
        let num_groups = sb.block_group_count() as usize;
        // With blocks larger than the boot block's kilobyte, the superblock
        // occupies block one and the descriptors begin at block two; with
        // 1024-byte blocks the superblock shares the boot block's space and
        // the descriptors begin at two regardless.  The first_data_block the
        // format names is one for larger blocks and zero for 1024-byte ones,
        // and the descriptor table sits one past it either way.
        let first_bg_block: u64 = if block_size > 1024 { 1 } else { 2 };
        let bg_size_per_entry = sb.desc_size;
        let entries_per_block = block_size / bg_size_per_entry;
        let bg_table_blocks = num_groups.div_ceil(entries_per_block);
        let mut entries = Vec::with_capacity(num_groups.min(4096));

        for block_idx in 0..bg_table_blocks {
            let ext4_block = first_bg_block + block_idx as u64;
            let lba = ext4_block * (block_size / BLOCK_SIZE) as u64;
            let sectors = block_size / BLOCK_SIZE;
            let mut block_buf = vec![0_u8; block_size];

            for i in 0..sectors {
                let mut sector = [0_u8; BLOCK_SIZE];
                cache.read_cached(lba + i as u64, &mut sector)?;
                let offset = i * BLOCK_SIZE;
                let len = BLOCK_SIZE.min(block_size - offset);
                block_buf[offset..offset + len].copy_from_slice(&sector[..len]);
            }

            let entries_this_block = entries_per_block.min(num_groups - entries.len());
            for i in 0..entries_this_block {
                let offset = i * bg_size_per_entry;
                let e = &block_buf[offset..offset + bg_size_per_entry];
                entries.push(Ext4BgDescriptor {
                    bg_block_bitmap: u32::from_le_bytes([e[0], e[1], e[2], e[3]]),
                    bg_inode_bitmap: u32::from_le_bytes([e[4], e[5], e[6], e[7]]),
                    bg_inode_table: u32::from_le_bytes([e[8], e[9], e[10], e[11]]),
                    bg_free_blocks_count: u16::from_le_bytes([e[12], e[13]]),
                    bg_free_inodes_count: u16::from_le_bytes([e[14], e[15]]),
                    bg_used_dirs_count: u16::from_le_bytes([e[16], e[17]]),
                    bg_flags: if sb.has_group_flags() {
                        u16::from_le_bytes([e[0x12], e[0x13]])
                    } else {
                        0
                    },
                    bg_itable_unused: u16::from_le_bytes([e[0x1C], e[0x1D]]),
                    block_bitmap_dirty: false,
                    inode_bitmap_dirty: false,
                });
            }
        }

        Ok(entries)
    }

    // inodes

    pub(super) fn read_inode(&self, ino: u32) -> Result<Ext4Inode> {
        if ino == 0 || ino > self.sb.inodes_count {
            return Err(Error::InvalidArgument);
        }
        if let Some(inode) = self
            .inode_cache
            .lock()
            .entries
            .iter()
            .find(|(number, _)| *number == ino)
            .map(|(_, inode)| inode.clone())
        {
            return Ok(inode);
        }

        let group = self.sb.group_of_ino(ino);
        let index = self.sb.inode_index_in_group(ino);
        let descriptors = self.bg_descriptors.lock();
        let bg = descriptors
            .get(group as usize)
            .ok_or(Error::InvalidArgument)?;

        let inode_size = inode_size_of(&self.sb);
        let inode_table_block = bg.bg_inode_table as u64;
        let block_size = self.block_size();
        let inodes_per_block = block_size / inode_size;
        let block_offset = (index as usize) / inodes_per_block;
        let inode_offset_in_block = (index as usize) % inodes_per_block;

        let mut block_buf = vec![0_u8; block_size];
        self.read_block(inode_table_block + block_offset as u64, &mut block_buf)?;

        let raw = &block_buf
            [inode_offset_in_block * inode_size..(inode_offset_in_block + 1) * inode_size];
        let inode = read_ext4_inode(raw);
        let mut cache = self.inode_cache.lock();
        if let Some((_, slot)) = cache.entries.iter_mut().find(|(number, _)| *number == ino) {
            *slot = inode.clone();
        } else {
            if cache.entries.len() >= INODE_CACHE_KEPT {
                cache.entries.remove(0);
            }
            cache.entries.push((ino, inode.clone()));
        }
        Ok(inode)
    }

    /// Write an inode's fields back to its table slot, leaving the bytes this
    /// driver does not read -- timestamps' high halves, an attribute block, the
    /// extra part -- as they were.
    pub(super) fn write_inode_raw(&self, ino: u32, inode: &Ext4Inode) -> Result<()> {
        self.modify_inode_slot(ino, |raw| put_inode(raw, inode))
    }

    /// Change an inode's slot in its table block, and seal it.
    fn modify_inode_slot(&self, ino: u32, change: impl FnOnce(&mut [u8])) -> Result<()> {
        let inode_size = inode_size_of(&self.sb);
        let group = self.sb.group_of_ino(ino);
        let index = self.sb.inode_index_in_group(ino) as usize;
        let table = self
            .bg_descriptors
            .lock()
            .get(group as usize)
            .ok_or(Error::InvalidArgument)?
            .bg_inode_table as u64;
        let block_size = self.block_size();
        let per_block = block_size / inode_size;
        let block = table + (index / per_block) as u64;
        let at = index % per_block * inode_size;

        let mut buf = vec![0_u8; block_size];
        self.read_block(block, &mut buf)?;
        let raw = &mut buf[at..at + inode_size];
        change(raw);
        if let Some(seed) = self.sb.checksum_seed {
            checksum::seal_inode(seed, ino, raw);
        }
        self.write_block(block, &buf)
    }

    /// Write a newly-allocated inode: all zeroes but the mode, the link
    /// count, and, for a regular file on an extents volume, an empty
    /// extent-tree header.  Directories this driver makes never use extents;
    /// their blocks go through the pointer array.
    fn write_fresh_inode(&self, ino: u32, mode: u16, uid: u32, gid: u32) -> Result<()> {
        let mut inode = Ext4Inode {
            mode,
            uid: uid as u16,
            size_low: 0,
            atime: 0,
            ctime: 0,
            mtime: 0,
            gid: gid as u16,
            links_count: 1,
            blocks_lo: 0,
            block: [0; EXT4_TIND_BLOCK + 1],
            uid_high: (uid >> 16) as u16,
            gid_high: (gid >> 16) as u16,
            flags: 0,
            size_high: 0,
            generation: 0,
        };
        if self.sb.has_extents() && mode & EXT4_S_IFMT == EXT4_S_IFREG {
            let mut root = [0_u8; 60];
            write_extent_header(
                &mut root,
                &Ext4ExtentHeader {
                    eh_magic: EXT4_EXT_MAGIC,
                    eh_entries: 0,
                    eh_max: 4,
                    eh_depth: 0,
                    eh_generation: 0,
                },
            );
            write_inode_block_bytes(&mut inode, &root);
            inode.flags = EXT4_EXTENTS_FL;
        }
        self.modify_inode_slot(ino, |raw| {
            raw.fill(0);
            put_inode(raw, &inode);
            if raw.len() >= 256 {
                raw[0x80..0x82].copy_from_slice(&EXT4_EXTRA_ISIZE.to_le_bytes());
            }
        })
    }

    /// Zero an inode's table slot, which is what freeing it leaves behind.
    fn write_inode_zero(&self, ino: u32) -> Result<()> {
        self.modify_inode_slot(ino, |raw| raw.fill(0))
    }

    /// The inode's facts, as the VFS's own record names them.
    pub(super) fn stat_inode(&self, inode: &Ext4Inode) -> Metadata {
        Metadata::new(inode.kind(), inode.file_size() as usize).with_security(
            SecurityDescriptor::new(
                inode.owner_uid(),
                inode.owner_gid(),
                inode.permission_mode(),
            ),
        )
    }

    // the block-mapping models

    /// Read a file's bytes at an offset, mapping each logical block through
    /// the inode's own model.
    pub(super) fn read_inode_data(
        &self,
        inode: &Ext4Inode,
        offset: u64,
        buffer: &mut [u8],
    ) -> Result<usize> {
        let file_size = inode.file_size();
        if offset >= file_size {
            return Ok(0);
        }

        let block_size = self.block_size() as u64;
        let max_bytes = ((file_size - offset) as usize).min(buffer.len());
        let start_block = (offset / block_size) as usize;
        let block_off = (offset % block_size) as usize;
        let mut bytes_read = 0;
        let mut remaining = max_bytes;
        // The number of block windows this read spans, not the absolute
        // block number of the last one.  Using `start_block +` here counted
        // the blocks *before* the offset as well, which a non-zero offset
        // then read twice; the `bytes_read >= max_bytes` break hid it for a
        // read from zero.
        let blocks_to_visit = (remaining + block_off).div_ceil(block_size as usize);

        for rel_block in 0..blocks_to_visit {
            if remaining == 0 {
                break;
            }
            let abs_block = start_block + rel_block;
            let copy_start = if rel_block == 0 { block_off } else { 0 };
            let copy_end = (copy_start + remaining).min(block_size as usize);
            let copy_len = copy_end - copy_start;

            // An unmapped block is a hole in a sparse file, and its bytes
            // read as zero.  The caller's buffer is zeroed by construction,
            // so leaving it is the answer; what must not happen is stopping
            // the read here, which would report a short read for every byte
            // after the hole.  A program image with a hole in the middle of
            // its data was read only up to the hole and refused as truncated.
            if let Some(phys_block) = self.map_inode_block(inode, abs_block)? {
                let mut block_buf = vec![0_u8; block_size as usize];
                self.read_block(phys_block, &mut block_buf)?;
                buffer[bytes_read..bytes_read + copy_len]
                    .copy_from_slice(&block_buf[copy_start..copy_start + copy_len]);
            }
            bytes_read += copy_len;
            remaining -= copy_len;
        }

        Ok(bytes_read)
    }

    /// Map a logical block through whichever model the inode uses.
    fn map_inode_block(&self, inode: &Ext4Inode, block_idx: usize) -> Result<Option<u64>> {
        if inode.has_extents() {
            return self.map_inode_block_extents(inode, block_idx);
        }

        let block_size = self.block_size();

        if block_idx < EXT4_NDIR_BLOCKS {
            let phys = inode.block_ptr(block_idx);
            return Ok(if phys == 0 { None } else { Some(phys) });
        }

        let ptrs_per_blk = ptrs_per_block(block_size);

        // Singly-indirect.
        if block_idx < EXT4_NDIR_BLOCKS + ptrs_per_blk {
            let indirect_blk = inode.block_ptr(EXT4_IND_BLOCK);
            if indirect_blk == 0 {
                return Ok(None);
            }
            let idx = block_idx - EXT4_NDIR_BLOCKS;
            let ptr = self.read_block_ptr(indirect_blk, idx)?;
            return Ok(if ptr == 0 { None } else { Some(ptr) });
        }

        // Doubly-indirect.
        let dind_start = EXT4_NDIR_BLOCKS + ptrs_per_blk;
        let dind_count = ptrs_per_blk * ptrs_per_blk;
        if block_idx < dind_start + dind_count {
            let dind_blk = inode.block_ptr(EXT4_DIND_BLOCK);
            if dind_blk == 0 {
                return Ok(None);
            }
            let offset = block_idx - dind_start;
            let outer_idx = offset / ptrs_per_blk;
            let inner_idx = offset % ptrs_per_blk;
            let indirect_blk = self.read_block_ptr(dind_blk, outer_idx)?;
            if indirect_blk == 0 {
                return Ok(None);
            }
            let ptr = self.read_block_ptr(indirect_blk, inner_idx)?;
            return Ok(if ptr == 0 { None } else { Some(ptr) });
        }

        // Triply-indirect.
        let ti_start = dind_start + dind_count;
        let ti_count = ptrs_per_blk * ptrs_per_blk * ptrs_per_blk;
        if block_idx < ti_start + ti_count {
            let tind_blk = inode.block_ptr(EXT4_TIND_BLOCK);
            if tind_blk == 0 {
                return Ok(None);
            }
            let offset = block_idx - ti_start;
            let l1_idx = offset / (ptrs_per_blk * ptrs_per_blk);
            let rest = offset % (ptrs_per_blk * ptrs_per_blk);
            let l2_idx = rest / ptrs_per_blk;
            let l3_idx = rest % ptrs_per_blk;
            let dind_blk = self.read_block_ptr(tind_blk, l1_idx)?;
            if dind_blk == 0 {
                return Ok(None);
            }
            let ind_blk = self.read_block_ptr(dind_blk, l2_idx)?;
            if ind_blk == 0 {
                return Ok(None);
            }
            let ptr = self.read_block_ptr(ind_blk, l3_idx)?;
            return Ok(if ptr == 0 { None } else { Some(ptr) });
        }

        Ok(None)
    }

    /// Read one pointer out of an indirect block.
    fn read_block_ptr(&self, blk: u64, idx: usize) -> Result<u64> {
        let block_size = self.block_size();
        let ptrs = ptrs_per_block(block_size);
        if idx >= ptrs {
            return Err(Error::InvalidArgument);
        }
        let mut buf = self.block_buf.lock();
        buf.resize(block_size, 0);
        self.read_block(blk, &mut buf)?;
        let off = idx * 4;
        Ok(u64::from(u32::from_le_bytes([
            buf[off],
            buf[off + 1],
            buf[off + 2],
            buf[off + 3],
        ])))
    }

    /// Read every pointer an indirect block holds, in order, one cached
    /// read where a caller would otherwise have made one per pointer.
    fn read_block_ptrs(&self, blk: u64) -> Result<Vec<u64>> {
        let block_size = self.block_size();
        let ptrs = ptrs_per_block(block_size);
        let mut buf = self.block_buf.lock();
        buf.resize(block_size, 0);
        self.read_block(blk, &mut buf)?;
        let mut out = Vec::with_capacity(ptrs);
        for i in 0..ptrs {
            let off = i * 4;
            let ptr = u64::from(u32::from_le_bytes([
                buf[off],
                buf[off + 1],
                buf[off + 2],
                buf[off + 3],
            ]));
            out.push(ptr);
        }
        Ok(out)
    }

    /// Write one pointer inside an indirect block.
    fn write_block_ptr(&self, blk: u64, idx: usize, value: u64) -> Result<()> {
        let block_size = self.block_size();
        let ptrs = ptrs_per_block(block_size);
        if idx >= ptrs {
            return Err(Error::InvalidArgument);
        }
        let mut buf = self.block_buf.lock();
        buf.resize(block_size, 0);
        self.read_block(blk, &mut buf)?;
        let off = idx * 4;
        buf[off..off + 4].copy_from_slice(&(value as u32).to_le_bytes());
        self.write_block(blk, &buf)
    }

    // the allocator

    /// A group's first block.  A block bitmap's bit 0 is this block, and the
    /// first group's is `first_data_block` rather than block 0: with 1 KiB
    /// blocks that field is 1, and reading the bitmap as if it were 0 handed
    /// out a block that already held a file's data -- which a foreign check
    /// caught and no fixture could.
    fn group_start(&self, group: usize) -> u64 {
        group as u64 * self.sb.blocks_per_group as u64 + self.sb.first_data_block as u64
    }

    /// How many blocks a group has: the last one may be short.
    fn group_blocks(&self, group: usize) -> usize {
        (self.sb.blocks_count as u64 - self.group_start(group)).min(self.sb.blocks_per_group as u64)
            as usize
    }

    /// A group's block bitmap, made from the group's layout when the disk has
    /// none yet.
    pub(super) fn block_bitmap(&self, group: usize) -> Result<Vec<u8>> {
        let (block, uninit, free) = {
            let guard = self.bg_descriptors.lock();
            let bg = guard.get(group).ok_or(Error::InvalidArgument)?;
            (
                bg.bg_block_bitmap as u64,
                bg.bg_flags & EXT4_BG_BLOCK_UNINIT != 0,
                bg.bg_free_blocks_count as usize,
            )
        };
        let mut bitmap = vec![0_u8; self.block_size()];
        if !uninit {
            self.read_block(block, &mut bitmap)?;
            return Ok(bitmap);
        }

        let start = self.group_start(group);
        let blocks = self.group_blocks(group);
        let mut take = |first: u64, count: u64| {
            for block in first.max(start)..(first + count).min(start + blocks as u64) {
                set_bit(&mut bitmap, (block - start) as usize);
            }
        };
        if self.sb.group_has_super(group as u32) {
            let per_block = (self.block_size() / self.sb.desc_size) as u32;
            let table = self.sb.block_group_count().div_ceil(per_block);
            take(start, (1 + table + self.sb.reserved_gdt_blocks) as u64);
        }
        // A flexible group keeps the bitmaps and tables of others.
        let table = (self.sb.inodes_per_group as usize * inode_size_of(&self.sb))
            .div_ceil(self.block_size()) as u64;
        for bg in self.bg_descriptors.lock().iter() {
            take(bg.bg_block_bitmap as u64, 1);
            take(bg.bg_inode_bitmap as u64, 1);
            take(bg.bg_inode_table as u64, table);
        }
        // What the layout leaves has to be what the descriptor counts, or this
        // is not the layout the volume was made with.
        let used: usize = bitmap.iter().map(|byte| byte.count_ones() as usize).sum();
        if blocks - used != free {
            return Err(Error::DeviceError);
        }
        for bit in blocks..bitmap.len() * 8 {
            set_bit(&mut bitmap, bit);
        }
        Ok(bitmap)
    }

    /// Write a group's block bitmap, and count what changed in it.
    fn store_block_bitmap(&self, group: usize, bitmap: &[u8], freed: i16) -> Result<()> {
        let block = self
            .bg_descriptors
            .lock()
            .get(group)
            .ok_or(Error::InvalidArgument)?
            .bg_block_bitmap as u64;
        self.write_block(block, bitmap)?;
        let mut guard = self.bg_descriptors.lock();
        let bg = guard.get_mut(group).ok_or(Error::InvalidArgument)?;
        bg.bg_flags &= !EXT4_BG_BLOCK_UNINIT;
        bg.block_bitmap_dirty = true;
        bg.bg_free_blocks_count = bg.bg_free_blocks_count.saturating_add_signed(freed);
        Ok(())
    }

    /// A group's inode bitmap: every inode free, when the disk has none yet.
    pub(super) fn inode_bitmap(&self, group: usize) -> Result<Vec<u8>> {
        let (block, uninit) = {
            let guard = self.bg_descriptors.lock();
            let bg = guard.get(group).ok_or(Error::InvalidArgument)?;
            (
                bg.bg_inode_bitmap as u64,
                bg.bg_flags & EXT4_BG_INODE_UNINIT != 0,
            )
        };
        let mut bitmap = vec![0_u8; self.block_size()];
        if uninit {
            for bit in self.sb.inodes_per_group as usize..bitmap.len() * 8 {
                set_bit(&mut bitmap, bit);
            }
        } else {
            self.read_block(block, &mut bitmap)?;
        }
        Ok(bitmap)
    }

    /// Write a group's inode bitmap, and count what changed in it.
    fn store_inode_bitmap(&self, group: usize, bitmap: &[u8], freed: i16) -> Result<()> {
        let block = self
            .bg_descriptors
            .lock()
            .get(group)
            .ok_or(Error::InvalidArgument)?
            .bg_inode_bitmap as u64;
        self.write_block(block, bitmap)?;
        let mut guard = self.bg_descriptors.lock();
        let bg = guard.get_mut(group).ok_or(Error::InvalidArgument)?;
        bg.bg_flags &= !EXT4_BG_INODE_UNINIT;
        bg.inode_bitmap_dirty = true;
        bg.bg_free_inodes_count = bg.bg_free_inodes_count.saturating_add_signed(freed);
        Ok(())
    }

    /// Allocate one block, by scanning the group bitmaps in order.
    pub(super) fn allocate_block(&self) -> Result<u64> {
        self.check_writable()?;
        for group in 0..self.sb.block_group_count() as usize {
            let free = self
                .bg_descriptors
                .lock()
                .get(group)
                .ok_or(Error::InvalidArgument)?
                .bg_free_blocks_count;
            if free == 0 {
                continue;
            }
            let mut bitmap = self.block_bitmap(group)?;
            let Some(bit) = first_clear_bit(&bitmap, self.group_blocks(group)) else {
                continue;
            };
            set_bit(&mut bitmap, bit);
            self.store_block_bitmap(group, &bitmap, -1)?;
            return Ok(self.group_start(group) + bit as u64);
        }
        Err(Error::OutOfMemory)
    }

    /// Allocate a block that `inode` owns, data or metadata, and count it.
    ///
    /// `i_blocks` is in **512-byte sectors**, not the file system's blocks: a
    /// 1 KiB volume counts each as two.  `e2fsck` compares it against what the
    /// inode really holds.
    pub(super) fn allocate_for(&self, inode: &mut Ext4Inode) -> Result<u64> {
        let block = self.allocate_block()?;
        inode.blocks_lo = inode
            .blocks_lo
            .saturating_add((self.block_size() / 512) as u32);
        Ok(block)
    }

    /// Give back a block [`Self::allocate_for`] counted.
    pub(super) fn free_for(&self, inode: &mut Ext4Inode, block: u64) -> Result<()> {
        self.free_block(block)?;
        inode.blocks_lo = inode
            .blocks_lo
            .saturating_sub((self.block_size() / 512) as u32);
        Ok(())
    }

    /// Free one block: clear its bitmap bit and count it back.
    pub(super) fn free_block(&self, block_num: u64) -> Result<()> {
        self.check_writable()?;
        let local = block_num
            .checked_sub(self.sb.first_data_block as u64)
            .ok_or(Error::InvalidArgument)?;
        let group = (local / self.sb.blocks_per_group as u64) as usize;
        let bit = (local % self.sb.blocks_per_group as u64) as usize;
        if group >= self.sb.block_group_count() as usize {
            return Err(Error::InvalidArgument);
        }
        let mut bitmap = self.block_bitmap(group)?;
        clear_bit(&mut bitmap, bit)?;
        self.store_block_bitmap(group, &bitmap, 1)
    }

    /// Allocate an inode, initialise it, and answer its number.
    ///
    /// Bit N of group G's bitmap maps to inode `G * inodes_per_group + N +
    /// 1`, because the format numbers inodes from one and inode zero does
    /// not exist.
    pub(super) fn allocate_inode(&self, mode: u16, uid: u32, gid: u32) -> Result<u32> {
        self.check_writable()?;
        let per_group = self.sb.inodes_per_group;
        for group in 0..self.sb.block_group_count() as usize {
            let base = group as u32 * per_group;
            let mut bitmap = self.inode_bitmap(group)?;
            let inodes = per_group.min(self.sb.inodes_count.saturating_sub(base));
            let Some(bit) = first_clear_bit(&bitmap, inodes as usize) else {
                continue;
            };
            // A group in use has both its bitmaps on the disk.
            let uninit = self
                .bg_descriptors
                .lock()
                .get(group)
                .ok_or(Error::InvalidArgument)?
                .bg_flags
                & EXT4_BG_BLOCK_UNINIT
                != 0;
            if uninit {
                let blocks = self.block_bitmap(group)?;
                self.store_block_bitmap(group, &blocks, 0)?;
            }
            set_bit(&mut bitmap, bit);
            self.store_inode_bitmap(group, &bitmap, -1)?;
            {
                let mut guard = self.bg_descriptors.lock();
                let bg = guard.get_mut(group).ok_or(Error::InvalidArgument)?;
                let after = (per_group as usize - bit - 1) as u16;
                bg.bg_itable_unused = bg.bg_itable_unused.min(after);
                if mode & EXT4_S_IFMT == EXT4_S_IFDIR {
                    bg.bg_used_dirs_count = bg.bg_used_dirs_count.saturating_add(1);
                }
            }
            let ino = base + bit as u32 + 1;
            self.write_fresh_inode(ino, mode, uid, gid)?;
            return Ok(ino);
        }
        Err(Error::OutOfMemory)
    }

    /// Free an inode: clear the bitmap bit, zero the table slot, count it
    /// back, and keep the group's directory count honest.
    pub(super) fn free_inode(&self, ino: u32) -> Result<()> {
        self.check_writable()?;
        // The inode is still on disk, so the group's directory count can be
        // kept honest from the mode it still carries.
        let directory = self.read_inode(ino)?.mode & EXT4_S_IFMT == EXT4_S_IFDIR;
        let group = self.sb.group_of_ino(ino) as usize;
        let mut bitmap = self.inode_bitmap(group)?;
        clear_bit(&mut bitmap, self.sb.inode_index_in_group(ino) as usize)?;
        self.store_inode_bitmap(group, &bitmap, 1)?;
        if directory {
            let mut guard = self.bg_descriptors.lock();
            let bg = guard.get_mut(group).ok_or(Error::InvalidArgument)?;
            bg.bg_used_dirs_count = bg.bg_used_dirs_count.saturating_sub(1);
        }
        self.write_inode_zero(ino)
    }

    // the indirect model's allocation

    /// The block behind `block_idx`, allocated when there is none, and whether
    /// it was: a fresh block holds its last owner's bytes, which the caller
    /// must not read as the file's.
    pub(super) fn allocate_inode_block(
        &self,
        ino: u32,
        inode: &mut Ext4Inode,
        block_idx: usize,
    ) -> Result<(u64, bool)> {
        if let Some(block) = self.map_inode_block(inode, block_idx)? {
            return Ok((block, false));
        }
        let block = if inode.has_extents() {
            self.allocate_extent_block(ino, inode, block_idx)?
        } else {
            self.allocate_inode_block_indirect(inode, block_idx)?
        };
        Ok((block, true))
    }

    /// The pointer-array model's allocation, through all three indirect
    /// levels.
    fn allocate_inode_block_indirect(
        &self,
        inode: &mut Ext4Inode,
        block_idx: usize,
    ) -> Result<u64> {
        let block_size = self.block_size();
        let ptrs = ptrs_per_block(block_size);

        // Direct blocks.
        if block_idx < EXT4_NDIR_BLOCKS {
            if inode.block[block_idx] == 0 {
                let new_block = self.allocate_for(inode)? as u32;
                inode.block[block_idx] = new_block;
            }
            return Ok(inode.block[block_idx] as u64);
        }

        // Singly-indirect.
        let si_start = EXT4_NDIR_BLOCKS;
        if block_idx < si_start + ptrs {
            if inode.block[EXT4_IND_BLOCK] == 0 {
                let new_indirect = self.allocate_for(inode)? as u32;
                inode.block[EXT4_IND_BLOCK] = new_indirect;
                {
                    let mut buf = self.block_buf.lock();
                    buf.resize(block_size, 0);
                    buf.fill(0);
                    self.write_block(new_indirect as u64, &buf)?;
                }
            }
            let indirect_blk = inode.block[EXT4_IND_BLOCK] as u64;
            let idx = block_idx - si_start;
            let existing = self.read_block_ptr(indirect_blk, idx)?;
            if existing == 0 {
                let new_data = self.allocate_for(inode)? as u32;
                self.write_block_ptr(indirect_blk, idx, new_data as u64)?;
                return Ok(new_data as u64);
            }
            return Ok(existing);
        }

        // Doubly-indirect.
        let di_start = si_start + ptrs;
        let di_count = ptrs * ptrs;
        if block_idx < di_start + di_count {
            if inode.block[EXT4_DIND_BLOCK] == 0 {
                let new_dind = self.allocate_for(inode)? as u32;
                inode.block[EXT4_DIND_BLOCK] = new_dind;
                {
                    let mut buf = self.block_buf.lock();
                    buf.resize(block_size, 0);
                    buf.fill(0);
                    self.write_block(new_dind as u64, &buf)?;
                }
            }
            let dind_blk = inode.block[EXT4_DIND_BLOCK] as u64;
            let offset = block_idx - di_start;
            let outer_idx = offset / ptrs;
            let inner_idx = offset % ptrs;

            let existing_outer = self.read_block_ptr(dind_blk, outer_idx)?;
            let inner_blk = if existing_outer == 0 {
                let new_inner = self.allocate_for(inode)? as u32;
                self.write_block_ptr(dind_blk, outer_idx, new_inner as u64)?;
                {
                    let mut buf = self.block_buf.lock();
                    buf.resize(block_size, 0);
                    buf.fill(0);
                    self.write_block(new_inner as u64, &buf)?;
                }
                new_inner as u64
            } else {
                existing_outer
            };

            let existing_inner = self.read_block_ptr(inner_blk, inner_idx)?;
            if existing_inner == 0 {
                let new_data = self.allocate_for(inode)? as u32;
                self.write_block_ptr(inner_blk, inner_idx, new_data as u64)?;
                return Ok(new_data as u64);
            }
            return Ok(existing_inner);
        }

        // Triply-indirect.
        let ti_start = di_start + di_count;
        let ti_count = ptrs * ptrs * ptrs;
        if block_idx < ti_start + ti_count {
            if inode.block[EXT4_TIND_BLOCK] == 0 {
                let new_tind = self.allocate_for(inode)? as u32;
                inode.block[EXT4_TIND_BLOCK] = new_tind;
                {
                    let mut buf = self.block_buf.lock();
                    buf.resize(block_size, 0);
                    buf.fill(0);
                    self.write_block(new_tind as u64, &buf)?;
                }
            }
            let tind_blk = inode.block[EXT4_TIND_BLOCK] as u64;
            let offset = block_idx - ti_start;
            let l1_idx = offset / (ptrs * ptrs);
            let rest = offset % (ptrs * ptrs);
            let l2_idx = rest / ptrs;
            let l3_idx = rest % ptrs;

            let existing_l1 = self.read_block_ptr(tind_blk, l1_idx)?;
            let dind_blk = if existing_l1 == 0 {
                let new_dind = self.allocate_for(inode)? as u32;
                self.write_block_ptr(tind_blk, l1_idx, new_dind as u64)?;
                {
                    let mut buf = self.block_buf.lock();
                    buf.resize(block_size, 0);
                    buf.fill(0);
                    self.write_block(new_dind as u64, &buf)?;
                }
                new_dind as u64
            } else {
                existing_l1
            };

            let existing_l2 = self.read_block_ptr(dind_blk, l2_idx)?;
            let ind_blk = if existing_l2 == 0 {
                let new_ind = self.allocate_for(inode)? as u32;
                self.write_block_ptr(dind_blk, l2_idx, new_ind as u64)?;
                {
                    let mut buf = self.block_buf.lock();
                    buf.resize(block_size, 0);
                    buf.fill(0);
                    self.write_block(new_ind as u64, &buf)?;
                }
                new_ind as u64
            } else {
                existing_l2
            };

            let existing_data = self.read_block_ptr(ind_blk, l3_idx)?;
            if existing_data == 0 {
                let new_data = self.allocate_for(inode)? as u32;
                self.write_block_ptr(ind_blk, l3_idx, new_data as u64)?;
                return Ok(new_data as u64);
            }
            return Ok(existing_data);
        }

        Err(Error::InvalidArgument)
    }

    /// Free every block an inode owns through the pointer array, indirect
    /// blocks included, reading each level's pointers in one cached read.
    pub(super) fn free_inode_blocks(&self, ino: u32) -> Result<()> {
        let inode = self.read_inode(ino)?;

        // Device nodes and fast symlinks store their payload in the pointer
        // array itself: a device number, a target path.  Nothing to free.
        let inner_kind = inode.mode & EXT4_S_IFMT;
        if inner_kind == EXT4_S_IFCHR || inner_kind == EXT4_S_IFBLK || inner_kind == EXT4_S_IFLNK {
            return Ok(());
        }

        if inode.has_extents() {
            return self.free_extent_blocks(&inode);
        }

        for i in 0..EXT4_NDIR_BLOCKS {
            let blk = inode.block_ptr(i);
            if blk != 0 {
                self.free_block(blk)?;
            }
        }

        let indirect_blk = inode.block_ptr(EXT4_IND_BLOCK);
        if indirect_blk != 0 {
            let ptrs = self.read_block_ptrs(indirect_blk)?;
            for &p in &ptrs {
                if p != 0 {
                    self.free_block(p)?;
                }
            }
            self.free_block(indirect_blk)?;
        }

        let dind_blk = inode.block_ptr(EXT4_DIND_BLOCK);
        if dind_blk != 0 {
            let outer_ptrs = self.read_block_ptrs(dind_blk)?;
            for &inner_blk in &outer_ptrs {
                if inner_blk != 0 {
                    let inner_ptrs = self.read_block_ptrs(inner_blk)?;
                    for &p in &inner_ptrs {
                        if p != 0 {
                            self.free_block(p)?;
                        }
                    }
                    self.free_block(inner_blk)?;
                }
            }
            self.free_block(dind_blk)?;
        }

        let tind_blk = inode.block_ptr(EXT4_TIND_BLOCK);
        if tind_blk != 0 {
            let l1_ptrs = self.read_block_ptrs(tind_blk)?;
            for &l2_blk in &l1_ptrs {
                if l2_blk != 0 {
                    let l2_ptrs = self.read_block_ptrs(l2_blk)?;
                    for &l3_blk in &l2_ptrs {
                        if l3_blk != 0 {
                            let l3_ptrs = self.read_block_ptrs(l3_blk)?;
                            for &p in &l3_ptrs {
                                if p != 0 {
                                    self.free_block(p)?;
                                }
                            }
                            self.free_block(l3_blk)?;
                        }
                    }
                    self.free_block(l2_blk)?;
                }
            }
            self.free_block(tind_blk)?;
        }

        Ok(())
    }

    // file data

    /// Write bytes to a file's inode, allocating what the chain needs, and
    /// move the size when the write runs past the end.
    pub(super) fn write_file_data(&self, ino: u32, file_offset: u64, data: &[u8]) -> Result<usize> {
        self.check_writable()?;
        if data.is_empty() {
            return Ok(0);
        }

        let block_size = self.block_size() as u64;
        let mut inode = self.read_inode(ino)?;
        if inode.kind() != NodeKind::File {
            return Err(Error::InvalidArgument);
        }

        let start_block_idx = (file_offset / block_size) as usize;
        let block_off = (file_offset % block_size) as usize;
        let mut bytes_written: usize = 0;
        let total_writable = data.len();
        let total_blocks_needed =
            start_block_idx + (total_writable + block_off).div_ceil(block_size as usize);

        for rel_block in 0..total_blocks_needed.saturating_sub(start_block_idx) {
            let abs_block_idx = start_block_idx + rel_block;
            if bytes_written >= total_writable {
                break;
            }

            let (phys_block, fresh) =
                match self.allocate_inode_block(ino, &mut inode, abs_block_idx) {
                    Ok(found) => found,
                    // A volume that fills part way is a short write: the blocks
                    // already taken are the file's, and the inode has to say
                    // so.
                    Err(_) if bytes_written > 0 => break,
                    Err(error) => return Err(error),
                };

            // Read, modify, write: a partial block write must not take the
            // bytes before or after it, and a fresh block has none to keep.
            let mut buf = vec![0_u8; block_size as usize];
            if !fresh {
                self.read_block(phys_block, &mut buf)?;
            }

            let copy_start = if rel_block == 0 { block_off } else { 0 };
            let copy_len = (total_writable - bytes_written).min(block_size as usize - copy_start);
            buf[copy_start..copy_start + copy_len]
                .copy_from_slice(&data[bytes_written..bytes_written + copy_len]);

            self.write_data_block(phys_block, &buf)?;
            bytes_written += copy_len;
        }

        let new_end = file_offset + bytes_written as u64;
        let current_size = inode.file_size();
        if new_end > current_size {
            inode.size_low = new_end as u32;
            inode.size_high = (new_end >> 32) as u32;
        }
        self.write_inode_raw(ino, &inode)?;

        Ok(bytes_written)
    }

    // directories

    /// Read every entry a directory holds.  Names that are not UTF-8 come
    /// through with replacement characters rather than being dropped: a
    /// listing that hides entries is a listing that lies about the volume.
    pub(super) fn read_dir_entries(&self, dir_inode: &Ext4Inode) -> Result<Vec<Ext4DirEntry>> {
        let file_size = dir_inode.file_size();
        let block_size = self.block_size() as u64;
        if file_size == 0 {
            return Ok(Vec::new());
        }

        let mut entries = Vec::new();
        let mut offset: u64 = 0;

        while offset < file_size {
            let block_idx = (offset / block_size) as usize;
            let block_off = (offset % block_size) as usize;

            let Some(phys_block) = self.map_inode_block(dir_inode, block_idx)? else {
                break;
            };

            let mut block_buf = vec![0_u8; block_size as usize];
            self.read_block(phys_block, &mut block_buf)?;

            let mut pos = block_off;
            while pos + 8 <= block_size as usize {
                let rec_len = u16::from_le_bytes([block_buf[pos + 4], block_buf[pos + 5]]) as usize;
                if rec_len == 0 || rec_len < 8 {
                    break;
                }
                let name_len = block_buf[pos + 6] as usize;
                let inode = u32::from_le_bytes([
                    block_buf[pos],
                    block_buf[pos + 1],
                    block_buf[pos + 2],
                    block_buf[pos + 3],
                ]);
                let file_type = block_buf[pos + 7];

                if inode != 0 && pos + 8 + name_len <= block_size as usize {
                    let name_bytes = &block_buf[pos + 8..pos + 8 + name_len];
                    let name = String::from_utf8_lossy(name_bytes).into_owned();
                    entries.push(Ext4DirEntry {
                        inode,
                        name,
                        file_type,
                    });
                }

                pos += rec_len;
                if pos >= block_size as usize {
                    break;
                }
            }

            offset = ((offset / block_size) + 1) * block_size;
        }

        Ok(entries)
    }

    /// Remove one entry from a directory, by merging its space into the
    /// entry before it, or, when it is the block's first, by zeroing its
    /// inode number, which is what an unused first slot reads as.
    pub(super) fn remove_dir_entry(&self, dir_ino: u32, name: &str) -> Result<()> {
        let dir_inode = self.read_inode(dir_ino)?;
        if dir_inode.kind() != NodeKind::Directory {
            return Err(Error::InvalidArgument);
        }

        let block_size = self.block_size();
        let dir_size = dir_inode.file_size();
        if dir_size == 0 {
            return Err(Error::NotFound);
        }

        let name_bytes = name.as_bytes();
        let total_blocks = dir_size.div_ceil(block_size as u64) as usize;

        for block_idx in 0..total_blocks {
            let Some(phys_block) = self.map_inode_block(&dir_inode, block_idx)? else {
                continue;
            };

            let mut buf = vec![0_u8; block_size];
            self.read_block(phys_block, &mut buf)?;

            let mut pos: usize = 0;
            let mut prev_pos: Option<(usize, usize)> = None;

            while pos + 8 <= block_size {
                let rec_len = u16::from_le_bytes([buf[pos + 4], buf[pos + 5]]) as usize;
                if rec_len == 0 || rec_len < 8 {
                    break;
                }
                let name_len = buf[pos + 6] as usize;
                let inode_num =
                    u32::from_le_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]);

                if inode_num != 0
                    && name_len == name_bytes.len()
                    && pos + 8 + name_len <= block_size
                    && &buf[pos + 8..pos + 8 + name_len] == name_bytes
                {
                    if self.sb.checksum_seed.is_some() && !checksum::has_dir_tail(&buf) {
                        return Err(Error::DeviceError);
                    }
                    if let Some((prev_p, prev_rl)) = prev_pos {
                        let new_prev_len = prev_rl + rec_len;
                        buf[prev_p + 4..prev_p + 6]
                            .copy_from_slice(&(new_prev_len as u16).to_le_bytes());
                    } else {
                        buf[pos..pos + 4].copy_from_slice(&0u32.to_le_bytes());
                    }

                    return self.write_dir_block(dir_ino, &dir_inode, phys_block, &mut buf);
                }

                prev_pos = Some((pos, rec_len));
                pos += rec_len;
            }
        }

        Err(Error::NotFound)
    }

    /// Where a directory block's entries end: at the checksum's tail entry, on
    /// a volume that has them, and at the block's end on one that does not.
    fn dir_entries_end(&self) -> usize {
        let tail = match self.sb.checksum_seed {
            Some(_) => checksum::DIR_TAIL_BYTES,
            None => 0,
        };
        self.block_size() - tail
    }

    /// Seal a directory's block and write it.
    fn write_dir_block(
        &self,
        ino: u32,
        inode: &Ext4Inode,
        block: u64,
        buf: &mut [u8],
    ) -> Result<()> {
        if let Some(seed) = self.sb.checksum_seed {
            checksum::seal_dir_block(checksum::inode_seed(seed, ino, inode.generation), buf);
        }
        self.write_block(block, buf)
    }

    /// Append a block to a directory and write `buf` as its contents.
    fn append_dir_block(&self, ino: u32, inode: &mut Ext4Inode, buf: &mut [u8]) -> Result<()> {
        let index = inode.file_size().div_ceil(self.block_size() as u64);
        let (block, _) = self.allocate_inode_block(ino, inode, index as usize)?;
        self.write_dir_block(ino, inode, block, buf)?;
        inode.size_low = ((index + 1) * self.block_size() as u64) as u32;
        self.write_inode_raw(ino, inode)
    }

    /// A directory's first block: itself, its parent, and the rest free.
    fn dots_block(&self, ino: u32, parent: u32) -> Vec<u8> {
        let mut buf = vec![0_u8; self.block_size()];
        put_dir_entry(&mut buf, 0, 12, ino, b".", EXT4_FT_DIR);
        let rest = self.dir_entries_end() - 12;
        put_dir_entry(&mut buf, 12, rest, parent, b"..", EXT4_FT_DIR);
        buf
    }

    /// Give a fresh directory inode its dot entries, and count both links: the
    /// parent's name for it, and its own.
    pub(super) fn init_directory(&self, ino: u32, parent: u32) -> Result<()> {
        let mut inode = self.read_inode(ino)?;
        inode.links_count = 2;
        self.append_dir_block(ino, &mut inode, &mut self.dots_block(ino, parent))
    }

    /// Count one link more or fewer: a parent has one from the `..` of each
    /// child.  A count of one is the format's "too many to count".
    pub(super) fn adjust_links(&self, ino: u32, change: i16) -> Result<()> {
        let mut inode = self.read_inode(ino)?;
        if inode.links_count > 1 {
            inode.links_count = inode.links_count.saturating_add_signed(change);
        }
        self.write_inode_raw(ino, &inode)
    }

    /// Point a moved directory's `..` at its new parent.
    pub(super) fn set_dir_parent(&self, ino: u32, parent: u32) -> Result<()> {
        let mut inode = self.read_inode(ino)?;
        self.drop_dir_index(ino, &mut inode)?;
        let Some(block) = self.map_inode_block(&inode, 0)? else {
            return Ok(());
        };
        let mut buf = vec![0_u8; self.block_size()];
        self.read_block(block, &mut buf)?;
        if buf[18] != 2 || &buf[20..22] != b".." {
            return Ok(());
        }
        buf[12..16].copy_from_slice(&parent.to_le_bytes());
        self.write_dir_block(ino, &inode, block, &mut buf)
    }

    /// Turn an indexed directory back into a plain one.
    ///
    /// A name this driver adds is not in the index, and a reader that trusts
    /// the index would not find it.  The names themselves are in ordinary
    /// blocks either way: what goes is the index, whose blocks pose as empty
    /// ones already, and become so.
    fn drop_dir_index(&self, ino: u32, inode: &mut Ext4Inode) -> Result<()> {
        if !inode.has_index() {
            return Ok(());
        }
        let block_size = self.block_size();
        let blocks = inode.file_size().div_ceil(block_size as u64) as usize;
        for index in 0..blocks {
            let Some(block) = self.map_inode_block(inode, index)? else {
                return Err(Error::DeviceError);
            };
            let mut buf = vec![0_u8; block_size];
            self.read_block(block, &mut buf)?;
            let (first, length, _) = dir_record(&buf, 0);
            if index == 0 {
                buf = self.dots_block(ino, dir_record(&buf, 12).0);
            } else if first == 0 && length == block_size {
                buf.fill(0);
                put_dir_entry(&mut buf, 0, self.dir_entries_end(), 0, b"", 0);
            } else {
                continue;
            }
            self.write_dir_block(ino, inode, block, &mut buf)?;
        }
        inode.flags &= !EXT4_INDEX_FL;
        self.write_inode_raw(ino, inode)
    }

    /// Add one entry to a directory: in the first block with room for it, or
    /// in a block of its own when none has.
    pub(super) fn add_dir_entry(
        &self,
        dir_ino: u32,
        child_ino: u32,
        name: &str,
        file_type: u8,
    ) -> Result<()> {
        let mut dir_inode = self.read_inode(dir_ino)?;
        if dir_inode.kind() != NodeKind::Directory {
            return Err(Error::InvalidArgument);
        }
        let name = name.as_bytes();
        if name.is_empty() || name.len() > 255 {
            return Err(Error::InvalidArgument);
        }
        self.drop_dir_index(dir_ino, &mut dir_inode)?;

        let needed = dir_record_size(name.len());
        let end = self.dir_entries_end();
        let mut buf = vec![0_u8; self.block_size()];
        let blocks = dir_inode.file_size().div_ceil(buf.len() as u64) as usize;
        for index in 0..blocks {
            let Some(block) = self.map_inode_block(&dir_inode, index)? else {
                continue;
            };
            self.read_block(block, &mut buf)?;
            if self.sb.checksum_seed.is_some() && !checksum::has_dir_tail(&buf) {
                return Err(Error::DeviceError);
            }
            let mut at = 0;
            while at + 8 <= end {
                let (ino, length, name_len) = dir_record(&buf, at);
                if length < 8 || at + length > end {
                    break;
                }
                // An entry that names nothing is all room; one that does has
                // what its record runs past its name.
                let used = if ino == 0 {
                    0
                } else {
                    dir_record_size(name_len)
                };
                if length >= used + needed {
                    if used > 0 {
                        buf[at + 4..at + 6].copy_from_slice(&(used as u16).to_le_bytes());
                    }
                    let room = length - used;
                    put_dir_entry(&mut buf, at + used, room, child_ino, name, file_type);
                    return self.write_dir_block(dir_ino, &dir_inode, block, &mut buf);
                }
                at += length;
            }
        }

        buf.fill(0);
        put_dir_entry(&mut buf, 0, end, child_ino, name, file_type);
        self.append_dir_block(dir_ino, &mut dir_inode, &mut buf)
    }

    // path resolution

    /// Resolve a path to its inode, following symlinks up to eight levels
    /// past which the walk is a loop, and a loop answered is a hang.
    pub(super) fn walk_path(&self, path: &str) -> Result<(u32, Ext4Inode)> {
        self.walk_path_limited(path, 0)
    }

    fn walk_path_limited(&self, path: &str, depth: usize) -> Result<(u32, Ext4Inode)> {
        const MAX_SYMLINK_DEPTH: usize = 8;
        if depth > MAX_SYMLINK_DEPTH {
            return Err(Error::InvalidArgument);
        }

        if path == "/" {
            return Ok((EXT4_ROOT_INO, self.read_inode(EXT4_ROOT_INO)?));
        }

        let components: Vec<&str> = path
            .trim_start_matches('/')
            .split('/')
            .filter(|c| !c.is_empty())
            .collect();

        let mut current_ino = EXT4_ROOT_INO;
        let mut current_inode = self.read_inode(current_ino)?;
        let mut walked = String::new();

        for (i, component) in components.iter().enumerate() {
            if current_inode.kind() != NodeKind::Directory {
                return Err(Error::NotFound);
            }
            let entries = self.read_dir_entries(&current_inode)?;
            let found = if current_inode.has_casefold() {
                entries
                    .iter()
                    .find(|e| eq_unicode_insensitive(e.name.as_str(), component))
            } else {
                entries.iter().find(|e| e.name.as_str() == *component)
            };
            let entry_ino = match found {
                Some(entry) => entry.inode,
                None => return Err(Error::NotFound),
            };

            let entry_inode = self.read_inode(entry_ino)?;
            walked.push('/');
            walked.push_str(component);

            if entry_inode.kind() == NodeKind::Symlink {
                let target = self.read_symlink_target(&entry_inode)?;
                let target_str =
                    core::str::from_utf8(&target).map_err(|_| Error::InvalidArgument)?;

                let suffix: String = if i + 1 < components.len() {
                    let rest: Vec<&str> = components[i + 1..].to_vec();
                    alloc::format!("/{}", rest.join("/"))
                } else {
                    String::new()
                };

                let resolved = if target_str.starts_with('/') {
                    alloc::format!("{}{}", target_str, suffix)
                } else {
                    alloc::format!(
                        "{}/{}",
                        walked.rsplit_once('/').map(|(p, _)| p).unwrap_or(""),
                        target_str
                    ) + &suffix
                };

                return self.walk_path_limited(&resolved, depth + 1);
            }

            current_ino = entry_ino;
            current_inode = entry_inode;
        }

        Ok((current_ino, current_inode))
    }

    /// A fast symlink's target: sixty bytes or fewer, stored in the pointer
    /// array itself.
    pub(super) fn read_symlink_target(&self, inode: &Ext4Inode) -> Result<Vec<u8>> {
        let len = (inode.size_low as usize).min(60);
        let mut target = [0_u8; 60];
        for (slot, word) in inode.block.iter().enumerate().take(15) {
            let off = slot * 4;
            target[off..off + 4].copy_from_slice(&word.to_le_bytes());
        }
        Ok(target[..len].to_vec())
    }

    /// A device node's number, from the pointer array's first slot.
    pub(super) fn read_device_id(&self, inode: &Ext4Inode) -> Result<(u32, u32)> {
        let dev = inode.block[0];
        let major = dev >> 8;
        let minor = dev & 0xFF;
        Ok((major, minor))
    }

    // the flush's metadata writers

    /// Write the superblock's free counts back, preserving every field this
    /// driver does not own.
    pub(super) fn write_superblock(&self) -> Result<()> {
        let start_lba = SUPERBLOCK_BYTE_OFFSET / BLOCK_SIZE as u64;
        let mut raw = [0_u8; SUPERBLOCK_SIZE];

        for i in 0..(SUPERBLOCK_SIZE / BLOCK_SIZE) {
            let mut sector = [0_u8; BLOCK_SIZE];
            self.cache.read_cached(start_lba + i as u64, &mut sector)?;
            let offset = i * BLOCK_SIZE;
            let end = (offset + BLOCK_SIZE).min(SUPERBLOCK_SIZE);
            raw[offset..end].copy_from_slice(&sector[..end - offset]);
        }

        // The groups' counts, summed: every group has some of both.
        let (blocks, inodes) =
            self.bg_descriptors
                .lock()
                .iter()
                .fold((0, 0), |(blocks, inodes), bg| {
                    (
                        blocks + bg.bg_free_blocks_count as u32,
                        inodes + bg.bg_free_inodes_count as u32,
                    )
                });
        raw[0x0C..0x10].copy_from_slice(&blocks.to_le_bytes());
        raw[0x10..0x14].copy_from_slice(&inodes.to_le_bytes());
        if self.sb.checksum_seed.is_some() {
            checksum::seal_superblock(&mut raw);
        }

        for i in 0..(SUPERBLOCK_SIZE / BLOCK_SIZE) {
            let offset = i * BLOCK_SIZE;
            self.cache
                .write_through(start_lba + i as u64, &raw[offset..offset + BLOCK_SIZE])?;
        }
        Ok(())
    }

    /// Write the group descriptors' counts and flags back, preserving the rest,
    /// with the sum of each bitmap this mount wrote.
    pub(super) fn write_bg_descriptors(&self) -> Result<()> {
        let block_size = self.block_size();
        let first_bg_block: u64 = if block_size > 1024 { 1 } else { 2 };
        let bg_size_per_entry = self.sb.desc_size;
        let entries_per_block = block_size / bg_size_per_entry;
        let num_groups = self.sb.block_group_count() as usize;
        let bg_table_blocks = num_groups.div_ceil(entries_per_block);

        let mut groups = self.bg_descriptors.lock();

        for block_idx in 0..bg_table_blocks {
            let ext4_block = first_bg_block + block_idx as u64;
            let mut buf = vec![0_u8; block_size];
            self.read_block(ext4_block, &mut buf)?;

            let entries_this_block =
                entries_per_block.min(num_groups - block_idx * entries_per_block);
            for i in 0..entries_this_block {
                let group_idx = block_idx * entries_per_block + i;
                let offset = i * bg_size_per_entry;
                let e = &mut buf[offset..offset + bg_size_per_entry];
                let bg = groups.get_mut(group_idx).ok_or(Error::InvalidArgument)?;
                e[0x0C..0x0E].copy_from_slice(&bg.bg_free_blocks_count.to_le_bytes());
                e[0x0E..0x10].copy_from_slice(&bg.bg_free_inodes_count.to_le_bytes());
                e[0x10..0x12].copy_from_slice(&bg.bg_used_dirs_count.to_le_bytes());
                if self.sb.has_group_flags() {
                    e[0x12..0x14].copy_from_slice(&bg.bg_flags.to_le_bytes());
                    e[0x1C..0x1E].copy_from_slice(&bg.bg_itable_unused.to_le_bytes());
                }
                let Some(seed) = self.sb.checksum_seed else {
                    continue;
                };
                // Each bitmap's sum covers the bits the group has, and keeps
                // its high half in the part a 64-byte descriptor adds.
                for (dirty, bitmap, bits, low, high) in [
                    (
                        &mut bg.block_bitmap_dirty,
                        bg.bg_block_bitmap,
                        self.sb.blocks_per_group,
                        0x18,
                        0x38,
                    ),
                    (
                        &mut bg.inode_bitmap_dirty,
                        bg.bg_inode_bitmap,
                        self.sb.inodes_per_group,
                        0x1A,
                        0x3A,
                    ),
                ] {
                    if !*dirty {
                        continue;
                    }
                    let mut bytes = vec![0_u8; block_size];
                    self.read_block(bitmap as u64, &mut bytes)?;
                    let sum = checksum::crc(seed, &bytes[..bits as usize / 8]);
                    e[low..low + 2].copy_from_slice(&(sum as u16).to_le_bytes());
                    if e.len() >= high + 2 {
                        e[high..high + 2].copy_from_slice(&((sum >> 16) as u16).to_le_bytes());
                    }
                    *dirty = false;
                }
                checksum::seal_descriptor(seed, group_idx as u32, e);
            }

            self.write_block(ext4_block, &buf)?;
        }
        Ok(())
    }
}

/// Write the fields this driver keeps into an inode's slot.
fn put_inode(raw: &mut [u8], inode: &Ext4Inode) {
    raw[0x00..0x02].copy_from_slice(&inode.mode.to_le_bytes());
    raw[0x02..0x04].copy_from_slice(&inode.uid.to_le_bytes());
    raw[0x04..0x08].copy_from_slice(&inode.size_low.to_le_bytes());
    raw[0x08..0x0C].copy_from_slice(&inode.atime.to_le_bytes());
    raw[0x0C..0x10].copy_from_slice(&inode.ctime.to_le_bytes());
    raw[0x10..0x14].copy_from_slice(&inode.mtime.to_le_bytes());
    raw[0x18..0x1A].copy_from_slice(&inode.gid.to_le_bytes());
    raw[0x1A..0x1C].copy_from_slice(&inode.links_count.to_le_bytes());
    raw[0x1C..0x20].copy_from_slice(&inode.blocks_lo.to_le_bytes());
    raw[0x20..0x24].copy_from_slice(&inode.flags.to_le_bytes());
    raw[0x28..0x64].copy_from_slice(&inode_block_bytes(inode));
    raw[0x64..0x68].copy_from_slice(&inode.generation.to_le_bytes());
    raw[0x6C..0x70].copy_from_slice(&inode.size_high.to_le_bytes());
    raw[0x78..0x7A].copy_from_slice(&inode.uid_high.to_le_bytes());
    raw[0x7A..0x7C].copy_from_slice(&inode.gid_high.to_le_bytes());
}

/// The lowest of a bitmap's first `bits` bits that is clear.
fn first_clear_bit(bitmap: &[u8], bits: usize) -> Option<usize> {
    let byte = bitmap.iter().position(|byte| *byte != 0xFF)?;
    let bit = byte * 8 + bitmap[byte].trailing_ones() as usize;
    (bit < bits).then_some(bit)
}

fn set_bit(bitmap: &mut [u8], bit: usize) {
    bitmap[bit / 8] |= 1 << (bit % 8);
}

/// Clear a bit that has to be set: freeing what is free is a caller's error,
/// and counting it would make the volume's own.
fn clear_bit(bitmap: &mut [u8], bit: usize) -> Result<()> {
    let byte = bitmap.get_mut(bit / 8).ok_or(Error::InvalidArgument)?;
    if *byte & (1 << (bit % 8)) == 0 {
        return Err(Error::InvalidArgument);
    }
    *byte &= !(1 << (bit % 8));
    Ok(())
}

/// A directory record's inode, length and name length.
fn dir_record(block: &[u8], at: usize) -> (u32, usize, usize) {
    (
        u32::from_le_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]]),
        u16::from_le_bytes([block[at + 4], block[at + 5]]) as usize,
        block[at + 6] as usize,
    )
}

/// The room a name of `name_len` bytes takes as a record.
fn dir_record_size(name_len: usize) -> usize {
    (8 + name_len).next_multiple_of(4)
}

/// Write one directory record.
fn put_dir_entry(block: &mut [u8], at: usize, length: usize, ino: u32, name: &[u8], file_type: u8) {
    block[at..at + 4].copy_from_slice(&ino.to_le_bytes());
    block[at + 4..at + 6].copy_from_slice(&(length as u16).to_le_bytes());
    block[at + 6] = name.len() as u8;
    block[at + 7] = file_type;
    block[at + 8..at + 8 + name.len()].copy_from_slice(name);
}

/// The inode size a volume's revision gives it: fixed at 128 bytes for a
/// revision-zero volume, and read from the superblock for anything newer.
pub(super) fn inode_size_of(sb: &Ext4Superblock) -> usize {
    if sb.rev_level >= 1 {
        sb.inode_size as usize
    } else {
        EXT4_GOOD_OLD_INODE_SIZE
    }
}

/// Read an inode without a volume, for the journal's open.
pub(super) fn read_inode_raw(
    cache: &BlockCache,
    sb: &Ext4Superblock,
    bgs: &[Ext4BgDescriptor],
    ino: u32,
) -> Result<Ext4Inode> {
    let block_size = sb.block_size();
    let inode_size = inode_size_of(sb);
    let bg_idx = sb.group_of_ino(ino);
    let inode_idx = sb.inode_index_in_group(ino);
    let bg = bgs.get(bg_idx as usize).ok_or(Error::InvalidArgument)?;
    let inode_table_block = bg.bg_inode_table as u64;
    let inodes_per_block = block_size / inode_size;
    let block_offset = inode_idx as usize / inodes_per_block;
    let offset_in_block = (inode_idx as usize % inodes_per_block) * inode_size;

    let lba = inode_table_block * (block_size as u64 / BLOCK_SIZE as u64);
    let sector_count = block_size / BLOCK_SIZE;
    let mut buf = vec![0u8; block_size];
    for i in 0..sector_count {
        cache.read_cached(
            lba + block_offset as u64 * sector_count as u64 + i as u64,
            &mut buf[i * BLOCK_SIZE..(i + 1) * BLOCK_SIZE],
        )?;
    }
    let raw = &buf[offset_in_block..offset_in_block + inode_size];
    Ok(read_ext4_inode(raw))
}
