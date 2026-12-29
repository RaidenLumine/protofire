//! fs/src/f2fs/fs.rs
//!
//! The volume's core: mount, geometry, block input and output, inode input
//! and output, directory scan and mutation, path resolution with symlinks,
//! file reading, and the flush that checkpoints everything behind it.
//!
//! ## What this volume's model is
//!
//! f2fs is log-structured: a write never overwrites the block it names, it
//! appends a fresh one to the active segment and moves the pointer.  The
//! NAT says where each node's newest block is; the SIT says which blocks in
//! each segment are still valid; the checkpoint commits both.  Old blocks
//! are invalidated, never erased, reclamation is the garbage collector's
//! work, and this build has none, which is why freeing is a SIT mark and
//! the volume's writes are append-only.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use block::BLOCK_SIZE as DEV_BLOCK_SIZE;
use sync::Mutex;

use abi::Error;
use abi::Result;

use crate::block_cache::BlockCache;
use crate::types::Metadata;
use crate::types::NodeKind;
use crate::types::SecurityDescriptor;

use super::constants::*;
use super::segment::AllocKind;
use super::types::*;

/// The volume's internal state, shared between the [`super::F2fsVolume`]
/// and every node it hands out.
pub(super) struct F2fsFs {
    pub(super) device: Arc<dyn block::QueuedBlockDevice>,
    pub(super) cache: BlockCache,
    pub(super) sb: F2fsSuperblock,
    pub(super) checkpoint: Mutex<F2fsCheckpoint>,
    /// The winning checkpoint pack's raw bytes, `1 + cp_payload` blocks of
    /// them, which every committed checkpoint patches and re-places.
    pub(super) cp_raw: Mutex<Vec<u8>>,
    pub(super) nat_cache: Mutex<F2fsNatCache>,
    pub(super) sit_cache: Mutex<F2fsSitCache>,
    /// The active node segment and the next offset in it, then the data
    /// segment's pair: where the next node block and the next data or
    /// directory block land.  Both come from the checkpoint's own tables at
    /// mount -- the format's answer to "where does appending continue" -- and
    /// go back into the checkpoint at commit.
    pub(super) cur_node_seg: Mutex<u32>,
    pub(super) cur_node_off: Mutex<u32>,
    pub(super) cur_data_seg: Mutex<u32>,
    pub(super) cur_data_off: Mutex<u32>,
    pub(super) block_buf: Mutex<Vec<u8>>,
    /// Whether the device refused writes to begin with.
    pub(super) read_only: bool,
    /// NAT entries changed since the last checkpoint, by NID.
    pub(super) dirty_nat: Mutex<alloc::collections::BTreeMap<u32, F2fsNatEntry>>,
    /// Segment numbers changed since the last checkpoint.
    pub(super) dirty_sit: Mutex<Vec<u32>>,
    /// The compact summary block's data half, as the session builds it: one
    /// seven-byte entry per block the data stream writes, dense from the
    /// segment's first block.  A volume made with the compact summary flag
    /// carries this **inside the checkpoint pack** -- the checker's tree walk
    /// reads it there -- and the first version wrote the entries to the SSA's
    /// per-segment position instead, where nothing on a compact volume looks,
    /// so every data block the tree reached answered a zeroed summary and the
    /// walk dropped it.
    pub(super) compact_summaries: Mutex<Vec<u8>>,
    /// The segments the checkpoint's own active tables name, both streams'
    /// eight slots each.  A stream that outgrows its segment picks a free one
    /// that is not here: those segments belong to the format's other logs,
    /// and writing one without maintaining its slot is a lie the checkpoint
    /// would carry.
    pub(super) reserved_segments: Vec<u32>,
    /// The allocator's hint for where to scan next.
    pub(super) next_nid: Mutex<u32>,
}

impl F2fsFs {
    /// Open a volume: validate the superblock, take the newer checkpoint
    /// copy, build the NAT and SIT caches, and find the first free segment.
    pub(super) fn open(device: Arc<dyn block::QueuedBlockDevice>) -> Result<Self> {
        let read_only = device.is_read_only();
        let cache = BlockCache::new(device.clone());

        let sb = Self::read_superblock(&cache)?;
        let (checkpoint, cp_raw) = Self::read_checkpoint(&cache, &sb)?;
        let nat_cache = Self::init_nat_cache(&cache, &sb)?;
        let sit_cache = Self::init_sit_cache(&cache, &sb, &checkpoint, &cp_raw)?;
        let from_journal = sit_cache.from_journal.clone();
        // The active segments are the checkpoint's own facts, not something
        // to derive from the SIT: measured on a `mkfs.f2fs` volume, the
        // checkpoint names node segment 0 with one block spent and data
        // segment 3 with one spent -- the root's node and its data -- while
        // the SIT's entries are all zero.  An allocator that asked the SIT
        // where to append started at the root's own node block and
        // overwrote it.
        let cur_node_seg = Mutex::new(checkpoint.cur_node_segno);
        let cur_node_off = Mutex::new(checkpoint.cur_node_blkoff as u32);
        let cur_data_seg = Mutex::new(checkpoint.cur_data_segno);
        let cur_data_off = Mutex::new(checkpoint.cur_data_blkoff as u32);
        // Both tables, every slot: measured on a `mkfs.f2fs` volume, the
        // node slots name segments 0, 1 and 2 and the data slots 3, 27 and
        // 13, and a stream that outgrew its segment and took one of those
        // would be writing another log's segment without maintaining its
        // place in the table that names it.
        let table = |at: usize| -> Vec<u32> {
            (0..8)
                .map(|slot| {
                    let mut word = [0u8; 4];
                    word.copy_from_slice(&cp_raw[at + slot * 4..at + slot * 4 + 4]);
                    u32::from_le_bytes(word)
                })
                .filter(|segno| *segno != 0xFFFF_FFFF)
                .collect()
        };
        let mut reserved_segments = table(F2FS_CP_CUR_NODE_SEGNO_OFF);
        reserved_segments.extend(table(F2FS_CP_CUR_DATA_SEGNO_OFF));
        reserved_segments.sort_unstable();
        reserved_segments.dedup();
        let reserved_segments = reserved_segments;

        let block_size = sb.block_size();
        let block_buf = Mutex::new(vec![0u8; block_size]);
        let next_nid = Mutex::new(checkpoint.next_free_nid.max(F2FS_NID_ROOT + 1));

        Ok(Self {
            device,
            cache,
            sb,
            checkpoint: Mutex::new(checkpoint),
            cp_raw: Mutex::new(cp_raw),
            nat_cache: Mutex::new(nat_cache),
            sit_cache: Mutex::new(sit_cache),
            cur_node_seg,
            cur_node_off,
            cur_data_seg,
            cur_data_off,
            block_buf,
            read_only,
            dirty_nat: Mutex::new(alloc::collections::BTreeMap::new()),
            // The segments the journal covered go straight onto the dirty
            // list: their entries are the journal's, not the area's, and the
            // first checkpoint has to land them in the area before the
            // journal it writes stops carrying them.
            dirty_sit: Mutex::new(from_journal),
            compact_summaries: Mutex::new(vec![0u8; block_size]),
            reserved_segments,
            next_nid,
        })
    }

    /// Read and validate the superblock.
    ///
    /// It is at `F2FS_SUPER_OFFSET` (1024) and is 3024 bytes long, so it spans
    /// the first block's second half **and** into the second block: a reader
    /// that took block zero read `magic` and stopped at `root_ino`, and the
    /// driver's first version read block zero from byte 0 and found nothing at
    /// all.  Measured on a `mkfs.f2fs` volume: the bytes at zero are zeroes and
    /// the magic is the first word of the block at 1024.
    fn read_superblock(cache: &BlockCache) -> Result<F2fsSuperblock> {
        let block_size = F2FS_DEFAULT_BLOCK_SIZE;
        // Enough blocks to hold the offset plus the whole structure.
        let needed = F2FS_SUPER_OFFSET + F2FS_SUPERBLOCK_SIZE;
        let blocks = needed.div_ceil(block_size);
        let mut buf = vec![0u8; blocks * block_size];
        let sector_count = buf.len() / DEV_BLOCK_SIZE;
        for i in 0..sector_count {
            cache.read_cached(
                i as u64,
                &mut buf[i * DEV_BLOCK_SIZE..(i + 1) * DEV_BLOCK_SIZE],
            )?;
        }

        let sb = parse_f2fs_superblock(&buf[F2FS_SUPER_OFFSET..]);
        if sb.magic != F2FS_MAGIC {
            return Err(Error::InvalidArgument);
        }

        Ok(sb)
    }

    // geometry

    pub(super) fn block_size(&self) -> usize {
        self.sb.block_size()
    }

    pub(super) fn sectors_per_block(&self) -> u64 {
        self.block_size() as u64 / DEV_BLOCK_SIZE as u64
    }

    pub(super) fn block_to_lba(&self, blkaddr: u32) -> u64 {
        blkaddr as u64 * self.sectors_per_block()
    }

    // block I/O

    /// Read one f2fs block whole.
    pub(super) fn read_fs_block(&self, blkaddr: u32, buffer: &mut [u8]) -> Result<()> {
        let lba = self.block_to_lba(blkaddr);
        let sector_count = self.sectors_per_block() as usize;
        for i in 0..sector_count {
            let sector_buf = &mut buffer[i * DEV_BLOCK_SIZE..(i + 1) * DEV_BLOCK_SIZE];
            self.cache.read_cached(lba + i as u64, sector_buf)?;
        }
        Ok(())
    }

    /// Write one f2fs block through the write-back cache.
    pub(super) fn write_fs_block(&self, blkaddr: u32, data: &[u8]) -> Result<()> {
        let lba = self.block_to_lba(blkaddr);
        let sector_count = self.sectors_per_block() as usize;
        for i in 0..sector_count {
            let chunk = &data[i * DEV_BLOCK_SIZE..(i + 1) * DEV_BLOCK_SIZE];
            self.cache.write_back(lba + i as u64, chunk)?;
        }
        Ok(())
    }

    // inode I/O

    /// Read the inode a NID names, through the NAT.
    pub(super) fn read_inode(&self, nid: u32) -> Result<F2fsInode> {
        let nat = self.nat_cache.lock();
        let entry = nat.entries.get(nid as usize).ok_or(Error::NotFound)?;
        if entry.block_addr == F2FS_NULL_ADDR {
            return Err(Error::NotFound);
        }
        let phys_block = entry.block_addr;
        drop(nat);

        let block_size = self.block_size();
        let mut buf = vec![0u8; block_size];
        self.read_fs_block(phys_block, &mut buf)?;
        Ok(parse_f2fs_inode(&buf))
    }

    /// Write an inode: append a fresh node block to the active node segment
    /// and move the NAT entry, the log-structured way an inode is updated.
    ///
    /// The block carries the node footer the format puts at every node
    /// block's end -- its own NID, the inode that owns it, the checkpoint
    /// version current at the write -- because a node block without a footer
    /// is a block no foreign reader can attribute.
    pub(super) fn write_inode(&self, nid: u32, inode: &F2fsInode) -> Result<()> {
        let block_size = self.block_size();
        let mut buf = vec![0u8; block_size];
        write_f2fs_inode(inode, &mut buf);
        let cp_ver = self.checkpoint.lock().check_ver;
        buf[F2FS_NODE_FOOTER_NID_OFF..F2FS_NODE_FOOTER_NID_OFF + 4]
            .copy_from_slice(&nid.to_le_bytes());
        buf[F2FS_NODE_FOOTER_INO_OFF..F2FS_NODE_FOOTER_INO_OFF + 4]
            .copy_from_slice(&nid.to_le_bytes());
        buf[F2FS_NODE_FOOTER_CP_VER_OFF..F2FS_NODE_FOOTER_CP_VER_OFF + 8]
            .copy_from_slice(&cp_ver.to_le_bytes());
        buf[F2FS_NODE_FOOTER_NEXT_OFF..F2FS_NODE_FOOTER_NEXT_OFF + 4]
            .copy_from_slice(&F2FS_NULL_ADDR.to_le_bytes());

        let phys = self.segment_alloc_block(&buf, AllocKind::Node, (nid, 0))?;
        self.nat_update(nid, phys, nid)?;

        Ok(())
    }

    /// The inode's facts, as the VFS's own record names them.
    pub(super) fn stat_inode(&self, inode: &F2fsInode) -> Metadata {
        Metadata::new(inode.kind(), inode.file_size() as usize).with_security(
            SecurityDescriptor::new(inode.i_uid, inode.i_gid, inode.permission_mode()),
        )
    }

    // directories

    /// Read every entry a directory holds, one data block at a time.
    pub(super) fn read_dir_entries(&self, dir_inode: &F2fsInode) -> Result<Vec<F2fsDirEntry>> {
        let block_size = self.block_size();
        let file_size = dir_inode.file_size();
        let num_blocks = if file_size == 0 {
            0
        } else {
            file_size.div_ceil(block_size as u64) as usize
        };

        let mut entries = Vec::new();
        let mut buf = vec![0u8; block_size];

        for addr_slot in dir_inode.i_addr.iter().take(num_blocks) {
            let phys = *addr_slot;
            if phys == F2FS_NULL_ADDR || phys == F2FS_NEW_ADDR {
                continue;
            }
            self.read_fs_block(phys, &mut buf)?;
            entries.extend(parse_f2fs_dir_entries(&buf));
        }

        Ok(entries)
    }

    /// Look up one name in a directory, answering the child's NID and type.
    pub(super) fn lookup_in_dir(&self, dir_nid: u32, name: &str) -> Result<(u32, u8)> {
        let dir_inode = self.read_inode(dir_nid)?;
        let entries = self.read_dir_entries(&dir_inode)?;
        for entry in &entries {
            if entry.name == name {
                return Ok((entry.ino, entry.file_type));
            }
        }
        Err(Error::NotFound)
    }

    /// Add one entry to a directory: in the last block's slack when there
    /// is room, in a fresh block when there is not.
    pub(super) fn add_dir_entry(
        &self,
        dir_nid: u32,
        child_nid: u32,
        name: &str,
        file_type: u8,
    ) -> Result<()> {
        if name.len() > F2FS_NAME_LEN {
            return Err(Error::InvalidArgument);
        }
        let block_size = self.block_size();
        let mut dir_inode = self.read_inode(dir_nid)?;
        let file_size = dir_inode.file_size();
        let num_blocks = if file_size == 0 {
            0
        } else {
            file_size.div_ceil(block_size as u64) as usize
        };

        let mut buf = vec![0u8; block_size];
        let geometry = F2fsDentryBlock::for_block(block_size);
        // A name covers as many slots as its bytes need eight of, so the
        // block's room is a slot count: the slots every name already in the
        // block takes, plus the new one's, against the block's slot table.
        let needed_slots = name.len().div_ceil(F2FS_SLOT_LEN);

        // A block whose slot table has room takes the entry.
        if num_blocks > 0 && num_blocks <= F2FS_ADDRS_PER_INODE {
            let last_blk_idx = num_blocks - 1;
            let old_phys = dir_inode.i_addr[last_blk_idx];
            if old_phys != F2FS_NULL_ADDR && old_phys != F2FS_NEW_ADDR {
                self.read_fs_block(old_phys, &mut buf)?;
                let mut entries = parse_f2fs_dir_entries(&buf);
                let used_slots: usize = entries
                    .iter()
                    .map(|e| e.name.len().div_ceil(F2FS_SLOT_LEN).max(1))
                    .sum();
                if used_slots + needed_slots <= geometry.entries {
                    entries.push(F2fsDirEntry {
                        ino: child_nid,
                        file_type,
                        name: alloc::string::String::from(name),
                    });
                    let refs: alloc::vec::Vec<(u32, &str, u8)> = entries
                        .iter()
                        .map(|e| (e.ino, e.name.as_str(), e.file_type))
                        .collect();
                    let mut rebuilt = vec![0u8; block_size];
                    write_f2fs_dir_block(&mut rebuilt, &refs);
                    // The log-structured append: the block's new content goes
                    // to a fresh block, and the inode points at it.
                    let new_phys = self.segment_alloc_block(
                        &rebuilt,
                        AllocKind::Data,
                        (dir_nid, last_blk_idx as u16),
                    )?;
                    // The block this pointer let go of is a data block the
                    // SIT still counts: invalidate it the way the node moves
                    // invalidate theirs.
                    self.invalidate_mapped_block(old_phys);
                    dir_inode.i_addr[last_blk_idx] = new_phys;
                    self.write_inode(dir_nid, &dir_inode)?;
                    return Ok(());
                }
            }
        }

        if num_blocks >= F2FS_ADDRS_PER_INODE {
            return Err(Error::DeviceError);
        }

        // A fresh block holding the one entry.
        let mut new_block = vec![0u8; block_size];
        write_f2fs_dir_block(&mut new_block, &[(child_nid, name, file_type)]);
        let new_phys =
            self.segment_alloc_block(&new_block, AllocKind::Data, (dir_nid, num_blocks as u16))?;

        dir_inode.i_addr[num_blocks] = new_phys;
        dir_inode.i_size += block_size as u64;
        self.write_inode(dir_nid, &dir_inode)?;

        Ok(())
    }

    /// Remove one entry by name, rewriting the block without it.
    pub(super) fn remove_dir_entry(&self, dir_nid: u32, name: &str) -> Result<()> {
        let block_size = self.block_size();
        let mut dir_inode = self.read_inode(dir_nid)?;
        let file_size = dir_inode.file_size();
        let num_blocks = if file_size == 0 {
            0
        } else {
            file_size.div_ceil(block_size as u64) as usize
        };

        let mut buf = vec![0u8; block_size];

        for blk_idx in 0..num_blocks.min(F2FS_ADDRS_PER_INODE) {
            let old_phys = dir_inode.i_addr[blk_idx];
            if old_phys == F2FS_NULL_ADDR || old_phys == F2FS_NEW_ADDR {
                continue;
            }
            self.read_fs_block(old_phys, &mut buf)?;

            // The entry the name names, found by the format's own listing and
            // rewritten without it.  This used to walk an ext2-shaped record
            // chain, which no f2fs block has.
            let entries = parse_f2fs_dir_entries(&buf);
            if !entries.iter().any(|entry| entry.name == name) {
                continue;
            }
            let kept: alloc::vec::Vec<(u32, &str, u8)> = entries
                .iter()
                .filter(|entry| entry.name != name)
                .map(|entry| (entry.ino, entry.name.as_str(), entry.file_type))
                .collect();

            let mut rebuilt = vec![0u8; block_size];
            write_f2fs_dir_block(&mut rebuilt, &kept);
            let new_phys =
                self.segment_alloc_block(&rebuilt, AllocKind::Data, (dir_nid, blk_idx as u16))?;
            self.invalidate_mapped_block(old_phys);
            dir_inode.i_addr[blk_idx] = new_phys;
            self.write_inode(dir_nid, &dir_inode)?;
            return Ok(());
        }

        Err(Error::NotFound)
    }

    // path resolution

    /// Resolve a path to its node, following symlinks up to eight levels.
    pub(super) fn walk_path(&self, path: &str) -> Result<(u32, F2fsInode)> {
        self.walk_path_limited(path, 0)
    }

    fn walk_path_limited(&self, path: &str, depth: usize) -> Result<(u32, F2fsInode)> {
        const MAX_SYMLINK_DEPTH: usize = 8;
        if depth > MAX_SYMLINK_DEPTH {
            return Err(Error::InvalidArgument);
        }

        if path == "/" || path.is_empty() {
            let root_inode = self.read_inode(F2FS_NID_ROOT)?;
            return Ok((F2FS_NID_ROOT, root_inode));
        }

        let components: Vec<&str> = path
            .trim_start_matches('/')
            .split('/')
            .filter(|c| !c.is_empty())
            .collect();

        let mut current_nid = F2FS_NID_ROOT;
        let mut walked = String::new();

        for (i, component) in components.iter().enumerate() {
            let dir_inode = self.read_inode(current_nid)?;
            if dir_inode.kind() != NodeKind::Directory {
                return Err(Error::NotFound);
            }

            let (child_nid, _file_type) = self.lookup_in_dir(current_nid, component)?;
            let child_inode = self.read_inode(child_nid)?;

            walked.push('/');
            walked.push_str(component);

            if child_inode.kind() == NodeKind::Symlink {
                let target = self.read_symlink_target(&child_inode)?;
                let target_str =
                    core::str::from_utf8(&target).map_err(|_| Error::InvalidArgument)?;

                let suffix: String = if i + 1 < components.len() {
                    let mut s = String::from("/");
                    for c in &components[i + 1..] {
                        s.push_str(c);
                        s.push('/');
                    }
                    if s.len() > 1 {
                        s.pop();
                    }
                    s
                } else {
                    String::new()
                };

                let resolved = if target_str.starts_with('/') {
                    format!("{}{}", target_str, suffix)
                } else {
                    let parent = walked.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
                    format!("{}/{}{}", parent, target_str, suffix)
                };

                return self.walk_path_limited(&resolved, depth + 1);
            }

            current_nid = child_nid;
        }

        let inode = self.read_inode(current_nid)?;
        Ok((current_nid, inode))
    }

    // file data

    /// Read a file's bytes at an offset, holes reading as zeros.
    pub(super) fn read_file_data(
        &self,
        inode: &F2fsInode,
        offset: u64,
        buffer: &mut [u8],
    ) -> Result<usize> {
        let file_size = inode.file_size();
        if offset >= file_size {
            return Ok(0);
        }

        let block_size = self.block_size() as u64;
        let bytes_to_read = buffer.len().min((file_size - offset) as usize);
        let start_block = (offset / block_size) as usize;
        let block_offset = (offset % block_size) as usize;

        let mut buf = vec![0u8; self.block_size()];
        let mut bytes_read = 0usize;
        let mut remaining = bytes_to_read;
        let mut buf_offset = 0usize;

        for (blk_idx, addr_slot) in inode.i_addr.iter().enumerate().skip(start_block) {
            if remaining == 0 {
                break;
            }

            let phys = *addr_slot;
            if phys == F2FS_NULL_ADDR || phys == F2FS_NEW_ADDR {
                // A hole reads as zeros.
                let n = remaining.min(block_size as usize);
                for b in buffer[buf_offset..buf_offset + n].iter_mut() {
                    *b = 0;
                }
                bytes_read += n;
                buf_offset += n;
                remaining -= n;
                continue;
            }

            self.read_fs_block(phys, &mut buf)?;

            let start = if blk_idx == start_block {
                block_offset
            } else {
                0
            };
            let n = remaining.min(self.block_size() - start);

            buffer[buf_offset..buf_offset + n].copy_from_slice(&buf[start..start + n]);

            bytes_read += n;
            buf_offset += n;
            remaining -= n;
        }

        Ok(bytes_read)
    }

    /// A fast symlink's target, read from the `i_addr` area's own bytes.
    pub(super) fn read_symlink_target(&self, inode: &F2fsInode) -> Result<Vec<u8>> {
        if inode.kind() != NodeKind::Symlink {
            return Err(Error::InvalidArgument);
        }

        let len = inode.file_size() as usize;
        if len == 0 {
            return Ok(Vec::new());
        }

        let stored = F2FS_ADDRS_PER_INODE * 4;
        if len > stored {
            return Err(Error::InvalidArgument);
        }
        let mut target = Vec::with_capacity(len);

        // SAFETY: `i_addr` is a `[u32; N]`, no padding, and the byte length
        // is exactly the number of elements the array holds.
        let raw_addr: &[u8] = unsafe {
            core::slice::from_raw_parts(
                inode.i_addr.as_ptr() as *const u8,
                F2FS_ADDRS_PER_INODE * 4,
            )
        };

        target.extend_from_slice(&raw_addr[..len]);
        Ok(target)
    }

    // the write guard and the flush

    pub(super) fn check_writable(&self) -> Result<()> {
        if self.read_only {
            return Err(Error::PermissionDenied);
        }
        Ok(())
    }

    /// The flush everything ends with: a checkpoint commits the NAT and SIT
    /// state, the superblock follows it, and the cache's dirty blocks go to
    /// the device last.
    pub(super) fn flush_all(&self) -> Result<()> {
        self.write_checkpoint()?;
        self.write_superblock()?;
        self.cache.flush()?;
        self.device.flush()?;
        Ok(())
    }
}
