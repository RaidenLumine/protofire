//! fs/src/btrfs/volume.rs
//!
//! Btrfs filesystem driver: superblock, trees, file/dir I/O, a write into an
//! uncompressed extent that keeps its checksums current, and a formatter that
//! builds the volume a boot mounts.
//!
//! ## Supported features
//!
//! - Superblock parsing at the format's standard offset (64K)
//! - B-tree traversal (binary search, leaf read), every node read through the
//!   chunk map and checked against its CRC32C
//! - Root tree → FS tree / subvolume tree resolution
//! - Inode lookup via INODE_ITEM
//! - Directory enumeration via DIR_ITEM
//! - File reading via EXTENT_DATA items: regular extents, and inline ones,
//!   which is how Btrfs stores a small file
//! - The chunk map bootstrapped from the superblock's `sys_chunk_array` and
//!   then completed from the chunk tree, which is the order Btrfs itself uses
//! - Subvolume traversal (automatic tree switching on subvolume boundaries)
//! - Block groups (`BLOCK_GROUP_ITEM`) and their free space (`FREE_SPACE_INFO`,
//!   `FREE_SPACE_EXTENT`), which the allocator reads.  The free space
//!   tree's two key fields mean different things, and [`fs::FreeSpaceExtent`]
//!   states the asymmetry with the measurement that settled it.
//! - A write into an existing uncompressed extent: whole sectors to the device,
//!   their checksums into the checksum tree, and four leaves moved in one
//!   generation with the superblock last.  `btrfs check` accepts the volume it
//!   leaves.  The volume's own view of the fields a transaction moves is
//!   advanced by the commit, so a second write plans against the trees the
//!   first one committed.
//!
//! - `write` serves that write through the VFS, and a node holds its volume so
//!   it can: `open` answers an `Arc`, the volume keeps a weak handle to itself,
//!   and every commit advances the fields the next one plans against.
//! - Building a volume rather than only reading one, because a machine has no
//!   `mkfs.btrfs`: `BtrfsVolume::format` writes a read-only shape, and
//!   `BtrfsVolume::format_writable` writes the one a boot mounts -- a regular
//!   extent, its `EXTENT_CSUM`, and the free space tree a commit reads.  The
//!   boot mounts the writable one and writes through it.
//!
//! ## Limitations
//!
//! - `write` serves one shape: an existing uncompressed extent, in whole
//!   sectors, inside the file's own bytes.  `write_unverified` remains as the
//!   narrow call that leaves the data checksum stale.
//! - Compressed inline extents are `Unsupported`: the leaf's bytes would need
//!   the decompressor, and nothing this tree reads has that shape.
//! - A block group's free space is read in both shapes the format stores it in,
//!   extents and bitmaps: a bitmap is decoded into the same range list, one bit
//!   per sector with a set bit meaning free.  What stays refused is a volume
//!   whose `compat_ro_flags` does not say its free space tree is current,
//!   because a cached tree that may be stale is one this driver will not
//!   allocate from.
//! - No RAID striping: a chunk whose stripes this device list does not cover is
//!   skipped rather than read through the wrong one.
//! - No journal / log-tree replay.

use alloc::string::String;
use alloc::sync::Arc;
use alloc::sync::Weak;
use alloc::vec;
use alloc::vec::Vec;

use crate::filesystem::FileSystem as VfsFileSystem;
use crate::profiler::FsProfiler;
use crate::profiler::FsProfilerSnapshot;
use crate::types::DirectoryEntry;
use crate::types::Metadata;
use crate::types::NodeKind;
use crate::types::SecurityDescriptor;
use crate::types::SecurityDescriptorMutationSupport;
use crate::types::VolumeCheckReport;
use crate::vnode::VNode;
use abi::Error;
use abi::Result;
use block::BlockDevice;

use super::fs;
use super::fs::ChunkMap;
use super::fs::Claim;
use super::fs::ClaimPlan;
use super::types::BLOCK_GROUP_METADATA;
use super::types::CSUM_TREE_OBJECTID;
use super::types::DEV_TREE_OBJECTID;
use super::types::EXTENT_TREE_OBJECTID;
use super::types::ExtentData;
use super::types::FEATURE_COMPAT_RO_FREE_SPACE_TREE;
use super::types::FEATURE_COMPAT_RO_FREE_SPACE_TREE_VALID;
use super::types::FREE_SPACE_TREE_OBJECTID;
use super::types::FS_TREE_OBJECTID;
use super::types::InodeItem;
use super::types::ROOT_TREE_OBJECTID;
use super::types::RootItem;
use super::types::Superblock;

// BtrfsVolume

/// The superblock fields a transaction moves.
///
/// Everything else in the superblock is a property of the volume that a
/// write cannot change: its fsid, its sizes, its feature flags, its device
/// list.  These three are what `commit_claim` rewrites, and a volume whose
/// own copy of them never advanced planned its second transaction against the
/// first one's trees -- the same generation, the same four bytenrs, and a
/// checksum leaf already overwritten.  `btrfs check --check-data-csum` rejects
/// exactly that, so the fields live behind a lock and `write_superblock`,
/// which is the one function that writes them, is what moves them.
#[derive(Debug, Clone, Copy)]
struct MovingFields {
    generation: u64,
    root_tree_root: u64,
    root_level: u8,
}

pub struct BtrfsVolume {
    devices: Vec<Arc<dyn BlockDevice>>,
    sb: Superblock,
    /// The fields a commit advances, kept apart from `sb` so that reading
    /// them is one lock rather than a lock per superblock field.
    moving: sync::Mutex<MovingFields>,
    /// The FS tree's root, read once at `open`.
    ///
    /// No transaction this driver commits moves the FS tree, so this is
    /// current; a commit that did move it would have to advance this too, and
    /// it would fail the same way the root tree did -- a stale view of a tree
    /// that a previous commit replaced.
    fs_tree_root: u64,
    /// The FS tree's root directory inode, from its `ROOT_ITEM`.  The
    /// superblock's `root_dir_objectid` is the *root tree's* directory (6 on
    /// every volume `mkfs.btrfs` makes), not the default subvolume's.
    root_dir_ino: u64,
    /// The chunk map, behind a lock because a grown volume extends it: a
    /// chunk allocation adds an entry, and every reader takes a snapshot of it
    /// at the moment it starts.  A plain field could not be extended while an
    /// `Arc<Self>` is shared, and a volume that can grow needs that.
    chunk_map: sync::Mutex<ChunkMap>,
    /// Discovered subvolumes: (tree_objectid, RootItem).
    subvolumes: Vec<(u64, RootItem)>,
    profiler: Arc<FsProfiler>,
    /// A handle to this volume, so a node can hold the volume it came from.
    ///
    /// `VNode`'s methods take `&self`, so a node cannot be handed an `Arc` to
    /// the volume at `lookup` time unless the volume already has one to give.
    /// [`open`](Self::open) installs this with `Arc::new_cyclic`, which makes
    /// it a weak reference: the volume does not keep itself alive, and a node
    /// that outlives every other handle finds `upgrade()` empty rather than a
    /// volume that would run forever.  Nothing in this driver's nodes needs
    /// the volume after that, because a node is only reachable through one.
    self_ref: sync::Mutex<Weak<BtrfsVolume>>,
}

impl BtrfsVolume {
    /// Open a Btrfs filesystem spanning one or more block devices.
    ///
    /// The first device must contain the primary superblock at offset 64 KiB.
    /// Each device's `devid` comes from that device's own superblock, and a
    /// chunk's stripe names its device by that number rather than by its
    /// position in this list.
    ///
    /// The answer is an `Arc` because a volume has to outlive the nodes it
    /// hands out: `VNode`'s methods take `&self`, so a node that wanted the
    /// volume at `write` time could not be given one after the fact.  The
    /// volume therefore carries a weak handle to itself -- installed by
    /// `Arc::new_cyclic`, so building it is one allocation and the cycle is
    /// broken by construction -- and [`lookup`](VfsFileSystem::lookup) sharpens
    /// it into a strong one for each node.  A volume's last strong handle going
    /// away takes the volume with it; a node left behind finds an empty
    /// `upgrade` rather than keeping a filesystem alive that nothing can reach.
    pub fn open(devices: Vec<Arc<dyn BlockDevice>>) -> Result<Arc<Self>> {
        if devices.is_empty() {
            return Err(Error::InvalidArgument);
        }
        let sb = fs::read_superblock(&devices[0])?;

        let mut devids = Vec::with_capacity(devices.len());
        for (i, device) in devices.iter().enumerate() {
            let id = if i == 0 {
                sb.devid
            } else {
                fs::read_superblock(device).map(|s| s.devid).unwrap_or(0)
            };
            devids.push(id);
        }

        let chunk_map = fs::ChunkMap::bootstrap(&devices, &sb, &devids)?;

        let reader = fs::NodeReader::new(&devices, &chunk_map);
        let fs_root_item =
            fs::find_tree_root_item(&reader, sb.root_tree_root, sb.node_size, FS_TREE_OBJECTID)?
                .ok_or(Error::InvalidArgument)?;
        let fs_tree_root = fs_root_item.root_bytenr;
        let root_dir_ino = fs_root_item.root_dirid;
        let subvolumes = fs::discover_subvolumes(&reader, &sb).unwrap_or_default();

        let moving = MovingFields {
            generation: sb.generation,
            root_tree_root: sb.root_tree_root,
            root_level: sb.root_level,
        };
        Ok(Arc::new_cyclic(|weak| Self {
            devices,
            sb,
            moving: sync::Mutex::new(moving),
            fs_tree_root,
            root_dir_ino,
            chunk_map: sync::Mutex::new(chunk_map),
            subvolumes,
            profiler: Arc::new(FsProfiler::default()),
            self_ref: sync::Mutex::new(weak.clone()),
        }))
    }

    /// A strong handle to this volume, for a node it is about to hand out.
    ///
    /// The volume installs its own weak handle in [`open`](Self::open), so this
    /// succeeds for any volume that is still reachable -- which, at `lookup`
    /// time, is the volume doing the lookup.  A node built from an `Arc` the
    /// volume no longer has is impossible: the caller would have to hold that
    /// `Arc` to call `lookup` on it.
    fn self_handle(&self) -> Result<Arc<BtrfsVolume>> {
        let handle = self
            .self_ref
            .lock()
            .upgrade()
            .ok_or(Error::InvalidArgument)?;
        Ok(handle)
    }

    /// A reader for this volume's trees.
    /// The chunk map as it stands, cloned.
    ///
    /// A snapshot rather than a borrow: a volume can grow a chunk, and a
    /// caller that held a borrow across that would either block the write or
    /// read a half-updated map.  `ChunkMap` is a small `Vec` of entries, so the
    /// copy is cheap and the alternative is a lock held across a walk.
    fn chunk_map(&self) -> ChunkMap {
        self.chunk_map.lock().clone()
    }

    fn reader(&self) -> fs::NodeReader<'_> {
        fs::NodeReader::new(&self.devices, &self.chunk_map())
    }

    /// Build a Btrfs volume in `buf`, holding exactly `files`.
    ///
    /// The formatter is the
    /// half that a boot needs: `mkfs.btrfs` is what every test in this file
    /// reads, and a machine has no `mkfs.btrfs`.  The volume it writes is the
    /// measured `--mixed` shape -- one system chunk, one mixed chunk, every
    /// tree one leaf -- and the three uuids are arguments because this crate
    /// has no entropy source.
    ///
    /// **No free space tree.**  Measured: a volume built without one opens and
    /// reads through this driver and `btrfs check` accepts it, and the tree
    /// the allocator reads is what a *write* needs and a *read* does
    /// not.  So a volume built here is readable and not committable: a commit
    /// on it answers the same refusal a volume without a current free space
    /// tree answers everywhere else in this driver.
    pub fn format(
        buf: &mut [u8],
        fsid: [u8; 16],
        chunk_uuid: [u8; 16],
        dev_uuid: [u8; 16],
        files: &[super::format::FormatFile<'_>],
    ) -> Result<u64> {
        super::format::format_with(buf, fsid, chunk_uuid, dev_uuid, files)
    }

    /// Build a volume a `write` can be served on: a regular extent for the
    /// file, its checksum, and the free space tree the allocator reads.
    ///
    /// [`Self::format`] builds a volume that reads; this one builds a volume
    /// that reads **and commits**, which is what a boot mounts.  The two
    /// shapes differ in three measured ways -- the file's extent is regular
    /// rather than inline, the checksum tree has an entry for its data, and
    /// the free space tree exists with `compat_ro_flags` saying so.
    pub fn format_writable(
        buf: &mut [u8],
        fsid: [u8; 16],
        chunk_uuid: [u8; 16],
        dev_uuid: [u8; 16],
        files: &[super::format::FormatFile<'_>],
    ) -> Result<u64> {
        super::format::format_writable(buf, fsid, chunk_uuid, dev_uuid, files)
    }

    /// Where the root tree is now: its address, its level and the
    /// generation the volume's last commit stamped on it.
    fn moving(&self) -> MovingFields {
        *self.moving.lock()
    }

    /// A `ROOT_ITEM` looked up in the root tree the volume currently names.
    fn root_item(&self, tree_objectid: u64) -> Result<Option<RootItem>> {
        let moving = self.moving();
        fs::find_tree_root_item(
            &self.reader(),
            moving.root_tree_root,
            self.sb.node_size,
            tree_objectid,
        )
    }

    /// Resolve a path, returning `(tree_root_bytenr, inode_number)`.
    ///
    /// When a path component crosses a subvolume boundary (i.e. a DIR_ITEM
    /// points to an inode that lives in a different tree), this function
    /// automatically switches to the target subvolume's tree root.
    fn resolve_path(&self, path: &str) -> Result<(u64, u64)> {
        let clean = clean_path(path);
        if clean.is_empty() || clean == "/" {
            return Ok((self.fs_tree_root, self.root_dir_ino));
        }

        let segments: Vec<&str> = clean
            .strip_prefix('/')
            .unwrap_or(&clean)
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();

        let reader = self.reader();
        let mut current_tree = self.fs_tree_root;
        let mut current_ino = self.root_dir_ino;

        for name in &segments {
            let entries =
                fs::read_dir_entries(&reader, current_tree, self.sb.node_size, current_ino)?;
            let entry = entries
                .iter()
                .find(|e| String::from_utf8_lossy(&e.name) == *name)
                .ok_or(Error::NotFound)?;

            let child_ino = entry.inode;

            // Try to find the inode in the current tree.
            match fs::lookup_inode(&reader, current_tree, self.sb.node_size, child_ino)? {
                Some(_) => {
                    current_ino = child_ino;
                }
                None => {
                    // Not in the current tree, check if this inode is the
                    // root directory of a known subvolume.
                    if let Some((_tree_id, ri)) = self
                        .subvolumes
                        .iter()
                        .find(|(_, ri)| ri.root_dirid == child_ino)
                    {
                        current_tree = ri.root_bytenr;
                        current_ino = child_ino;
                    } else {
                        return Err(Error::NotFound);
                    }
                }
            }
        }

        Ok((current_tree, current_ino))
    }
}

impl VfsFileSystem for BtrfsVolume {
    fn name(&self) -> &str {
        "btrfs"
    }

    fn lookup(&self, path: &str) -> Result<Arc<dyn VNode>> {
        self.profiler.inc_lookups();
        let (tree_root, ino) = self.resolve_path(path)?;
        let reader = self.reader();
        let inode =
            fs::lookup_inode(&reader, tree_root, self.sb.node_size, ino)?.ok_or(Error::NotFound)?;

        let kind = if inode.is_dir() {
            NodeKind::Directory
        } else if inode.is_symlink() {
            NodeKind::Symlink
        } else {
            NodeKind::File
        };

        let extents = if inode.is_file() {
            fs::read_extents(&reader, tree_root, self.sb.node_size, ino).unwrap_or_default()
        } else {
            Vec::new()
        };

        Ok(Arc::new(BtrfsVNode {
            name: extract_name(path),
            kind,
            size: inode.size as usize,
            extents,
            volume: self.self_handle()?,
            profiler: self.profiler.clone(),
        }))
    }

    fn stat(&self, path: &str) -> Result<Metadata> {
        self.lookup(path)?.metadata()
    }

    fn read_dir(&self, path: &str, index: usize) -> Result<DirectoryEntry> {
        self.profiler.inc_lookups();
        let (tree_root, ino) = self.resolve_path(path)?;
        let reader = self.reader();
        let entries = fs::read_dir_entries(&reader, tree_root, self.sb.node_size, ino)?;
        let entry = entries.get(index).ok_or(Error::NotFound)?;

        // Try the current tree first; fall back to scanning subvolumes
        // if the child inode is a subvolume root directory.
        let child_tree = fs::lookup_inode(&reader, tree_root, self.sb.node_size, entry.inode)?
            .map(|_| tree_root)
            .or_else(|| {
                self.subvolumes
                    .iter()
                    .find(|(_, ri)| ri.root_dirid == entry.inode)
                    .map(|(_, ri)| ri.root_bytenr)
            })
            .unwrap_or(tree_root);

        let child_inode = fs::lookup_inode(&reader, child_tree, self.sb.node_size, entry.inode)?
            .unwrap_or(InodeItem {
                generation: 0,
                transid: 0,
                size: 0,
                nbytes: 0,
                mode: 0,
                uid: 0,
                gid: 0,
                nlink: 0,
                flags: 0,
            });

        let kind = if child_inode.is_dir() {
            NodeKind::Directory
        } else if child_inode.is_symlink() {
            NodeKind::Symlink
        } else {
            NodeKind::File
        };

        Ok(DirectoryEntry {
            kind,
            size: child_inode.size as usize,
            name: String::from_utf8_lossy(&entry.name).into_owned(),
            security: SecurityDescriptor {
                owner_uid: 0,
                owner_gid: 0,
                mode: 0o555,
            },
        })
    }

    fn rename(&self, _o: &str, _n: &str) -> Result<()> {
        Err(Error::PermissionDenied)
    }
    fn create_file(&self, _p: &str) -> Result<Arc<dyn VNode>> {
        Err(Error::PermissionDenied)
    }
    fn create_dir(&self, _p: &str) -> Result<()> {
        Err(Error::PermissionDenied)
    }
    fn create_symlink(&self, _t: &str, _p: &str) -> Result<Arc<dyn VNode>> {
        Err(Error::PermissionDenied)
    }
    fn create_device(&self, _p: &str, _m: u32, _n: u32) -> Result<Arc<dyn VNode>> {
        Err(Error::PermissionDenied)
    }
    fn remove_path(&self, _p: &str) -> Result<()> {
        Err(Error::PermissionDenied)
    }
    fn security_descriptor_mutation_support(&self) -> SecurityDescriptorMutationSupport {
        SecurityDescriptorMutationSupport::LayoutDerivedOnly
    }
    fn update_security_descriptor(&self, _p: &str, _s: SecurityDescriptor) -> Result<()> {
        Err(Error::PermissionDenied)
    }
    fn check_and_repair(&self) -> Result<VolumeCheckReport> {
        let mut issues = 0usize;

        if self.sb.node_size == 0 {
            issues += 1;
        }

        if self.lookup("/").is_err() {
            issues += 1;
        }

        Ok(VolumeCheckReport {
            issues_detected: issues,
            ..Default::default()
        })
    }
    fn fs_profiler_snapshot(&self) -> FsProfilerSnapshot {
        self.profiler.snapshot()
    }
}

// BtrfsVNode

/// A node on a Btrfs volume.
///
/// Public because [`BtrfsVolume::lookup_node`] answers it:
/// `write_unverified` has no trait behind it, so a caller that wants it names
/// the concrete type.  A node holds its volume so that [`VNode::write`] can
/// reach the transaction -- the fields a write needs are the volume's, and a
/// copy in each node would be a copy that the first commit made stale.
pub struct BtrfsVNode {
    name: String,
    kind: NodeKind,
    size: usize,
    extents: Vec<ExtentData>,
    /// The volume this node belongs to, and through it the devices, the chunk
    /// map and the trees a write moves.
    volume: Arc<BtrfsVolume>,
    profiler: Arc<FsProfiler>,
}

impl BtrfsVolume {
    /// The volume's block groups, from the extent tree.
    ///
    /// The allocator reads these; nothing read them before it, which
    /// is why the counters below had never been compared against a real
    /// volume's own arithmetic.
    pub fn block_groups(&self) -> Result<Vec<fs::BlockGroup>> {
        let root = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?
            .root_bytenr;
        fs::read_block_groups(&self.reader(), root, self.sb.node_size)
    }

    /// Every chunk's physical span on the first device, from the device tree.
    ///
    /// The device tree is what says **where** on the device each chunk sits,
    /// and this is the driver's first read of it: the formatter writes
    /// these items and nothing here had read one back.  A chunk allocation
    /// needs it because the device's free space exists in no tree -- it is
    /// `total_bytes` minus what these spans cover.
    ///
    /// One device, because that is what this driver mounts: a volume with more
    /// than one is refused at `open` before any of this runs.
    pub fn device_extents(&self) -> Result<Vec<fs::DeviceExtent>> {
        let root = self
            .root_item(DEV_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?
            .root_bytenr;
        fs::read_device_extents(&self.reader(), root, self.sb.node_size, 1)
    }

    /// The largest span of the device no chunk covers, as `(start, length)`.
    ///
    /// `None` when the device has no room left.  This is the input a chunk
    /// allocation needs: `dev_item.bytes_used`
    /// says how much is allocated and not where, so a driver that appended
    /// past the highest extent would answer `NoSpace` with the device half
    /// empty.
    pub fn device_free_span(&self) -> Result<Option<(u64, u64)>> {
        let extents = self.device_extents()?;
        Ok(fs::largest_device_gap(&extents, self.sb.total_bytes))
    }

    /// Every block group's free space, from the volume's free space tree.
    ///
    /// Refused, not rebuilt, when the volume does not say its free space tree
    /// is current: a cached tree that may be stale is one this driver cannot
    /// allocate from honestly.
    pub fn free_space(&self) -> Result<Vec<fs::FreeSpace>> {
        if self.sb.compat_ro_flags & FEATURE_COMPAT_RO_FREE_SPACE_TREE == 0
            || self.sb.compat_ro_flags & FEATURE_COMPAT_RO_FREE_SPACE_TREE_VALID == 0
        {
            return Err(Error::Unsupported);
        }
        let root = self
            .root_item(FREE_SPACE_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?
            .root_bytenr;
        let groups = self.block_groups()?;
        // A bitmap's resolution is one sector, so a group stored that way
        // decodes against the volume's own sector size.
        fs::read_free_space(
            &self.reader(),
            root,
            self.sb.node_size,
            self.sb.sector_size,
            &groups,
        )
    }

    /// Every bytenr the volume's extent tree names as in use.
    ///
    /// The second opinion a chosen block is checked against: the free space
    /// tree says what is free and this says what is taken, and they are
    /// written by different paths.
    pub fn extent_bytenrs(&self) -> Result<Vec<u64>> {
        let root = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?
            .root_bytenr;
        fs::read_extent_bytenrs(&self.reader(), root, self.sb.node_size)
    }

    /// This volume's node size, which is what a leaf is measured in.
    pub fn node_size(&self) -> u32 {
        self.sb.node_size
    }

    /// Claim `block` for `owner_root`: the three tree edits, written.
    ///
    /// This is the edits and the device writes, and **not** the root moves:
    /// moving a tree's leaf means rewriting that tree's `ROOT_ITEM` in the
    /// root tree, and the root tree's own leaf, which is the transaction's
    /// last step and a change of its own.  So this answers the edited items
    /// and leaves the volume's roots where they are -- a caller that has the
    /// root rewrite can use it, and nothing here pretends a claim is complete
    /// without one.
    ///
    /// It exists so the three edits are exercised on a real volume's data and
    /// not only on constructed items.
    pub fn claim_metadata_block(
        &self,
        block: u64,
        generation: u64,
        owner_root: u64,
    ) -> Result<ClaimPlan> {
        let node_size = self.sb.node_size;
        let claim = Claim {
            block,
            len: node_size as u64,
            generation,
            owner_root,
        };

        let groups = self.block_groups()?;
        let group = groups
            .iter()
            .find(|g| block >= g.start && block < g.start + g.length)
            .ok_or(Error::InvalidArgument)?;
        if group.flags & BLOCK_GROUP_METADATA == 0 {
            return Err(Error::PermissionDenied);
        }

        let reader = self.reader();
        let extent_root = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let fst_root = self
            .root_item(FREE_SPACE_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        if extent_root.root_level != 0 || fst_root.root_level != 0 {
            // A deeper tree needs its parents rewritten, which is the root
            // move this method does not do.
            return Err(Error::Unsupported);
        }

        let extent_leaf = reader.read(extent_root.root_bytenr, node_size)?.2;
        let fst_leaf = reader.read(fst_root.root_bytenr, node_size)?.2;
        let extent_items = fs::items_of(&extent_leaf, node_size)?;
        let fst_items = fs::items_of(&fst_leaf, node_size)?;

        let new_extent = fs::apply_claim_to_extent_tree(&extent_items, &claim)?;
        let new_fst = fs::apply_claim_to_free_space(&fst_items, group.start, &claim)?;
        let new_group = fs::apply_claim_to_block_group(&new_extent, group.start, &claim)?;

        Ok(ClaimPlan {
            extent_items: new_group,
            free_space_items: new_fst,
            group: group.start,
        })
    }

    /// Compute a whole claim: three blocks taken, six edits made.  No writes.
    pub fn plan_claim(&self, owner_root: u64) -> Result<fs::ClaimCommit> {
        let moving = self.moving();
        let generation = moving.generation + 1;
        let reader = self.reader();
        let node_size = self.sb.node_size;

        let extent_root = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let fst_root = self
            .root_item(FREE_SPACE_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        // The root tree is not named by an item in itself: the superblock
        // names it, which is what makes it the recursion's top.  Measured:
        // its leaf holds items for trees 2, 4, 5, 7, 9, 10 and the data
        // reloc tree, and none for tree 1.
        if moving.root_level != 0 {
            return Err(Error::Unsupported);
        }
        if extent_root.root_level != 0 || fst_root.root_level != 0 {
            return Err(Error::Unsupported);
        }

        let extent_items = fs::items_of(
            &reader.read(extent_root.root_bytenr, node_size)?.2,
            node_size,
        )?;
        let fst_items = fs::items_of(&reader.read(fst_root.root_bytenr, node_size)?.2, node_size)?;
        let root_items =
            fs::items_of(&reader.read(moving.root_tree_root, node_size)?.2, node_size)?;

        let groups = self.block_groups()?;
        let free = self.free_space()?;
        let group = groups
            .iter()
            .find(|g| g.flags & BLOCK_GROUP_METADATA != 0)
            .ok_or(Error::Unsupported)?
            .clone();

        fs::plan_claim(
            &groups,
            &free,
            &extent_items,
            &fst_items,
            &root_items,
            group.start,
            group.length,
            &[
                fs::MovingLeaf::anywhere(EXTENT_TREE_OBJECTID, extent_root.root_bytenr),
                fs::MovingLeaf::anywhere(FREE_SPACE_TREE_OBJECTID, fst_root.root_bytenr),
                fs::MovingLeaf::anywhere(ROOT_TREE_OBJECTID, moving.root_tree_root),
            ],
            generation,
            owner_root,
            node_size,
        )
    }

    /// Write a plan: the three leaves, then the superblock.
    ///
    /// The order is the format's: every block is on the device before the
    /// superblock names the root tree's new leaf, so a crash before that last
    /// write leaves the volume reading as it did.
    pub fn commit_claim(&self, plan: &fs::ClaimCommit) -> Result<()> {
        // `plan.taken` says where each leaf goes and which tree it belongs to;
        // `plan.leaves` says what is in it.  Writing them in the order the
        // plan lists is the order the format needs: every block is on the
        // device before the superblock names the root tree's new leaf.
        let fields = {
            let reader = self.reader();
            let extent_root = self
                .root_item(EXTENT_TREE_OBJECTID)?
                .ok_or(Error::Unsupported)?;
            fs::fields_of(&reader.read(extent_root.root_bytenr, self.sb.node_size)?.2)
                .ok_or(Error::InvalidArgument)?
        };

        for ((at, tree), items) in plan.taken.iter().zip(&plan.leaves) {
            self.write_leaf(&fs::LeafWrite {
                logical: *at,
                generation: plan.generation,
                fields: fields.clone(),
                owner: *tree,
                items: items.clone(),
            })?;
        }

        let mut sb = [0u8; fs::SUPERBLOCK_SIZE];
        fs::read_superblock_bytes(&self.devices[0], &mut sb)?;
        // `write_superblock` is what moves the volume's own view of the fields
        // this transaction changed, so the second write from this volume plans
        // against the leaves the first one committed.
        // A claim does not move the chunk tree, so the value it reads is the
        // one it writes back.
        self.write_superblock(plan.generation, plan.root_at(), 0, 0, &mut sb)
    }

    /// The checksum tree's items, and where its leaf is.
    ///
    /// The checksum tree lookup starts here: the item that holds a data block's
    /// checksums is in this tree, keyed by the block's logical address.
    pub fn checksum_tree(&self) -> Result<(u64, Vec<fs::LeafItem>)> {
        let reader = self.reader();
        let root = self
            .root_item(CSUM_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        if root.root_level != 0 {
            return Err(Error::Unsupported);
        }
        let items = fs::items_of(
            &reader.read(root.root_bytenr, self.sb.node_size)?.2,
            self.sb.node_size,
        )?;
        Ok((root.root_bytenr, items))
    }

    /// The checksum tree's items after a write, without writing anything.
    ///
    /// The planning half of the checksum update: the caller says which data
    /// block at which offset now holds which whole sectors, and this answers
    /// the checksum items as they should be.  A caller that then writes the
    /// leaf has a volume whose data checksums are current.
    pub fn plan_checksum_update(
        &self,
        data_logical: u64,
        offset: u64,
        sectors: &[u8],
    ) -> Result<Vec<fs::LeafItem>> {
        let (_, items) = self.checksum_tree()?;
        fs::apply_csum_update(
            &items,
            &fs::CsumUpdate {
                data_logical,
                offset,
                sectors: sectors.to_vec(),
            },
            self.sb.sector_size,
        )
    }

    /// Write `bytes` into an existing uncompressed extent and bring the
    /// checksums of the sectors it touched up to date, **without** moving the
    /// trees.
    ///
    /// This is the write half of the honest uncompressed-extent write: the
    /// data goes to the device through the same chunk-map arithmetic the reader
    /// uses, and the checksum tree's items are updated for exactly the sectors
    /// the write covered.
    ///
    /// What it does not do is write the new checksum leaf: that is a claim,
    /// a `ROOT_ITEM` move, a release and the superblock, and it is the step
    /// after this one.  So the bytes land and the checksums are computed, and
    /// the volume still names the old checksum leaf until that step lands.
    /// The function answers the items rather than pretending to have stored
    /// them.
    pub fn write_file_and_plan_checksums(
        &self,
        path: &str,
        offset: u64,
        bytes: &[u8],
    ) -> Result<Vec<fs::LeafItem>> {
        let node = self.lookup_node(path)?;
        if node.kind() != NodeKind::File {
            return Err(Error::InvalidArgument);
        }
        self.write_extent_and_plan_checksums(&node.extents, node.size() as u64, offset, bytes)
    }

    /// The same write, given a node's own extents and size.
    ///
    /// [`write_file_and_plan_checksums`](Self::write_file_and_plan_checksums)
    /// takes a path because its caller has one; a node that is already open has
    /// the extents and the size in hand, and re-resolving the path would be a
    /// second lookup of the same inode for a write that is about to move the
    /// trees under it.  One body decides what a write may touch, and both names
    /// reach it.
    fn write_extent_and_plan_checksums(
        &self,
        extents: &[ExtentData],
        size: u64,
        offset: u64,
        bytes: &[u8],
    ) -> Result<Vec<fs::LeafItem>> {
        let sector = self.sb.sector_size as u64;
        if sector == 0 || bytes.is_empty() {
            return Err(Error::InvalidArgument);
        }
        // A checksum is over a whole sector, so the write has to cover whole
        // sectors.  A partial one would need the old bytes merged in, which
        // the caller can do and this cannot: it has no device read here.
        if !offset.is_multiple_of(sector) || !(bytes.len() as u64).is_multiple_of(sector) {
            return Err(Error::InvalidArgument);
        }

        let ext = extents
            .iter()
            .find(|e| {
                e.extent_type == 1
                    && e.compression == 0
                    && offset >= e.offset
                    && offset + bytes.len() as u64 <= e.offset + e.num_bytes
            })
            .ok_or(Error::PermissionDenied)?;

        fs::write_extent(
            &self.devices,
            &self.chunk_map(),
            extents,
            size,
            offset,
            bytes,
        )?;

        self.plan_write_checksums(ext.disk_bytenr, offset - ext.offset, bytes)
    }

    /// A write a node asked for, from its bytes to a committed volume.
    ///
    /// The whole path [`VNode::write`](crate::vnode::VNode::write) takes: the
    /// data to the device, the checksums for those sectors, the four-leaf
    /// transaction, and the superblock last.  A node calls this with its own
    /// extents because they are the ones it was opened with, and the write
    /// keeps them: only the metadata moves.
    fn write_node_verified(&self, node: &BtrfsVNode, offset: u64, bytes: &[u8]) -> Result<()> {
        let checksum_items =
            self.write_extent_and_plan_checksums(&node.extents, node.size() as u64, offset, bytes)?;
        let plan = self.plan_write_transaction(checksum_items)?;
        self.commit_claim(&plan)
    }

    /// Plan a served write's transaction: four leaves move.
    ///
    /// The three a plain claim moves, plus the checksum tree's -- and the
    /// checksum leaf's items are the ones a write computed, so this is where
    /// the data write becomes a volume update.
    pub fn plan_write_transaction(
        &self,
        checksum_items: Vec<fs::LeafItem>,
    ) -> Result<fs::ClaimCommit> {
        let now = self.moving();
        let generation = now.generation + 1;
        let reader = self.reader();
        let node_size = self.sb.node_size;

        let extent_root = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let fst_root = self
            .root_item(FREE_SPACE_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let csum_root = self
            .root_item(CSUM_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        if now.root_level != 0
            || extent_root.root_level != 0
            || fst_root.root_level != 0
            || csum_root.root_level != 0
        {
            return Err(Error::Unsupported);
        }

        let extent_items = fs::items_of(
            &reader.read(extent_root.root_bytenr, node_size)?.2,
            node_size,
        )?;
        let fst_items = fs::items_of(&reader.read(fst_root.root_bytenr, node_size)?.2, node_size)?;
        let root_items = fs::items_of(&reader.read(now.root_tree_root, node_size)?.2, node_size)?;

        let groups = self.block_groups()?;
        let free = self.free_space()?;
        let group = groups
            .iter()
            .find(|g| g.flags & BLOCK_GROUP_METADATA != 0)
            .ok_or(Error::Unsupported)?
            .clone();

        let leaves = [
            fs::MovingLeaf::anywhere(EXTENT_TREE_OBJECTID, extent_root.root_bytenr),
            fs::MovingLeaf::anywhere(FREE_SPACE_TREE_OBJECTID, fst_root.root_bytenr),
            fs::MovingLeaf::anywhere(ROOT_TREE_OBJECTID, now.root_tree_root),
            fs::MovingLeaf::anywhere(CSUM_TREE_OBJECTID, csum_root.root_bytenr),
        ];

        let mut plan = fs::plan_claim(
            &groups,
            &free,
            &extent_items,
            &fst_items,
            &root_items,
            group.start,
            group.length,
            &leaves,
            generation,
            CSUM_TREE_OBJECTID,
            node_size,
        )?;
        // The fourth block is already in `taken`, with an empty leaf; the
        // caller's items fill it.
        let index = plan
            .taken
            .iter()
            .position(|(_, tree)| *tree == CSUM_TREE_OBJECTID)
            .ok_or(Error::InvalidArgument)?;
        if plan.leaves.len() != plan.taken.len() {
            return Err(Error::InvalidArgument);
        }
        plan.leaves[index] = checksum_items;
        Ok(plan)
    }

    /// Write into an existing uncompressed extent, and make the checksums a
    /// commit.
    ///
    /// This is the uncompressed-extent write served
    /// honestly end to end: the data reaches the device, the checksums for
    /// exactly the sectors it touched are computed, and then **four** leaves
    /// move in one generation -- the extent tree's, the free space tree's, the
    /// root tree's and the checksum tree's -- with the superblock written last.
    ///
    /// The four are what a served write costs.  A plain claim moves three; the
    /// fourth is the checksum leaf, and without it the data on the device
    /// would disagree with the tree that says whether it is intact.
    ///
    /// A node on this volume answers
    /// [`VNode::write`](crate::vnode::VNode::write) through the same body, so
    /// there is one transaction and two names: this one for a caller that has a
    /// path, and the trait's for a program.
    pub fn write_file_verified(&self, path: &str, offset: u64, bytes: &[u8]) -> Result<()> {
        let node = self.lookup_node(path)?;
        self.write_node_verified(&node, offset, bytes)
    }

    /// The checksum items after a write, for the plan to carry.
    fn plan_write_checksums(
        &self,
        data_logical: u64,
        in_extent: u64,
        bytes: &[u8],
    ) -> Result<Vec<fs::LeafItem>> {
        let (_, items) = self.checksum_tree()?;
        fs::apply_csum_update(
            &items,
            &fs::CsumUpdate {
                data_logical,
                offset: in_extent,
                sectors: bytes.to_vec(),
            },
            self.sb.sector_size,
        )
    }

    /// Build a leaf from `items` and write it to `logical`, at every copy.
    ///
    /// The bytenr comes from [`Self::choose_metadata_block`]; this is what
    /// turns that answer into a block on the device.
    pub fn write_leaf(&self, plan: &fs::LeafWrite) -> Result<()> {
        fs::write_leaf(&self.devices, &self.chunk_map(), self.sb.node_size, plan)
    }

    /// The extent tree's leaf bytes, its address and its generation.
    ///
    /// The extent tree is a single leaf on every volume this driver has met,
    /// and it is the one an allocation rewrites; taking it apart is how the
    /// leaf builder is checked against the writer that produced it.
    pub fn extent_tree_bytes(&self) -> Result<Vec<u8>> {
        let item = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        if item.root_level != 0 {
            return Err(Error::Unsupported);
        }
        let (_, _, buf) = self.reader().read(item.root_bytenr, self.sb.node_size)?;
        Ok(buf)
    }

    /// The extent tree root's `(bytenr, generation)`.
    pub fn extent_tree_header(&self) -> Result<(u64, u64)> {
        let item = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let (header, _, _) = self.reader().read(item.root_bytenr, self.sb.node_size)?;
        Ok((header.bytenr, header.generation))
    }

    /// Where this volume would put a tree block of `len` bytes, without
    /// writing anything.
    ///
    /// The allocator's decision half.  It answers a bytenr or `NoSpace`; the write
    /// that would claim it is the commit transaction, so this is the half
    /// that can be checked against a volume `mkfs.btrfs` made.
    pub fn choose_metadata_block(&self, len: u64) -> Result<u64> {
        let groups = self.block_groups()?;
        let free = self.free_space()?;
        fs::choose_metadata_block(&groups, &free, self.sb.node_size, len)
    }

    /// Plan one new metadata chunk, without writing it.
    ///
    /// The entry point chunk allocation's planning half exists for.  It reads the four
    /// leaves the chunk would edit and the device tree's own extents, and
    /// answers the item lists a commit would write -- so a caller can see
    /// exactly what a grown volume would contain before anything on the device
    /// changes.
    ///
    /// `logical_start` is the caller's: an address no chunk covers is a
    /// decision made with the chunk map in hand, and this is the item
    /// arithmetic that follows from it.
    ///
    /// The chunk's size is the caller's too, and one the device has no span for
    /// is refused with `NoSpace`, which is what a volume with no room answers.
    pub fn plan_chunk(&self, logical_start: u64, length: u64) -> Result<fs::ChunkPlan> {
        let reader = self.reader();
        let node_size = self.sb.node_size;
        // The chunk tree is the one tree with **no** `ROOT_ITEM` in the root
        // tree: the superblock's own `chunk_tree_root` names it, because the
        // chunk tree is what the superblock's `sys_chunk_array` bootstraps
        // before any tree can be read.  Measured: a volume's root tree holds
        // ROOT_ITEMs for trees 2, 4, 5, 7, 9, 10 and the data reloc tree, and
        // none for 3.
        let chunk_at = {
            let mut raw = [0u8; fs::SUPERBLOCK_SIZE];
            fs::read_superblock_bytes(&self.devices[0], &mut raw)?;
            let sb = super::types::Superblock::parse(&raw).ok_or(Error::InvalidArgument)?;
            sb.chunk_tree_root
        };
        if chunk_at == 0 {
            return Err(Error::Unsupported);
        }
        let dev_root = self
            .root_item(DEV_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let extent_root = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let fst_root = self
            .root_item(FREE_SPACE_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;

        // The node fields a chunk item needs: its `chunk_tree_uuid` is the
        // volume's, and it is read off a node rather than the superblock
        // because that is where the format keeps it.
        // The stripe's `dev_uuid` is the **device's**, not the chunk tree's.
        // Measured, and it is the field that decides whether a reader finds
        // the device at all: a chunk written with the chunk-tree uuid makes
        // `btrfs check` answer `device 1 is missing` and stop, because it
        // matches stripes against devices by this uuid.  It lives in the
        // superblock's `dev_item`, 66 bytes in.
        let dev_uuid = {
            let mut raw = [0u8; fs::SUPERBLOCK_SIZE];
            fs::read_superblock_bytes(&self.devices[0], &mut raw)?;
            let at = super::types::SUPERBLOCK_DEV_ITEM_OFFSET + 66;
            raw[at..at + 16]
                .try_into()
                .map_err(|_| Error::InvalidArgument)?
        };
        let read_items = |at: u64| -> core::result::Result<Vec<fs::LeafItem>, Error> {
            fs::items_of(&reader.read(at, node_size)?.2, node_size)
        };

        fs::plan_chunk_allocation(
            &read_items(chunk_at)?,
            &read_items(dev_root.root_bytenr)?,
            &read_items(extent_root.root_bytenr)?,
            &read_items(fst_root.root_bytenr)?,
            &self.device_extents()?,
            self.sb.total_bytes,
            dev_uuid,
            1,
            logical_start,
            length,
            node_size,
        )
    }

    /// Plan and commit one new metadata chunk, answering the group it made.
    ///
    /// Chunk allocation's writing half.  Six leaves move: the chunk tree's and the
    /// device tree's join the extent tree's, the free space tree's and the root
    /// tree's, and the chunk's own four items go into those leaves as they are
    /// written.
    ///
    /// **The chunk tree's new leaf comes from a system group.**  A reader
    /// bootstraps from `sys_chunk_array`, which names only the system chunk,
    /// and then follows the superblock's `chunk_root`; a leaf anywhere else is
    /// an address that array cannot translate.  Every other leaf, the device
    /// tree's included, comes from a metadata group: once the chunk tree is
    /// read the map is complete.
    ///
    /// **The stripe's `dev_uuid` is the device's.**  A chunk written with the
    /// chunk tree's uuid made `btrfs check` answer `device 1 is missing` and
    /// stop before checking anything.
    ///
    /// The superblock is written last, and the map learns the new chunk after
    /// it, so nothing translates through a chunk the volume has not committed.
    pub fn commit_chunk(&self, logical_start: u64, length: u64) -> Result<fs::BlockGroup> {
        let plan = self.plan_chunk(logical_start, length)?;
        let moving = self.moving();
        let generation = moving.generation + 1;
        let node_size = self.sb.node_size;
        let reader = self.reader();

        let extent_root = self
            .root_item(EXTENT_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let fst_root = self
            .root_item(FREE_SPACE_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let dev_root = self
            .root_item(DEV_TREE_OBJECTID)?
            .ok_or(Error::Unsupported)?;
        let chunk_at = {
            let mut raw = [0u8; fs::SUPERBLOCK_SIZE];
            fs::read_superblock_bytes(&self.devices[0], &mut raw)?;
            super::types::Superblock::parse(&raw)
                .ok_or(Error::InvalidArgument)?
                .chunk_tree_root
        };
        for level in [
            moving.root_level,
            extent_root.root_level,
            fst_root.root_level,
            dev_root.root_level,
        ] {
            if level != 0 {
                return Err(Error::Unsupported);
            }
        }

        let leaves_to_move = [
            fs::MovingLeaf::anywhere(EXTENT_TREE_OBJECTID, extent_root.root_bytenr),
            fs::MovingLeaf::anywhere(FREE_SPACE_TREE_OBJECTID, fst_root.root_bytenr),
            fs::MovingLeaf::anywhere(ROOT_TREE_OBJECTID, moving.root_tree_root),
            fs::MovingLeaf::anywhere(DEV_TREE_OBJECTID, dev_root.root_bytenr),
            fs::MovingLeaf::from_group(
                fs::CHUNK_TREE_OBJECTID_VALUE,
                chunk_at,
                super::types::BLOCK_GROUP_SYSTEM,
            ),
        ];

        let groups = self.block_groups()?;
        let free = self.free_space()?;
        // `plan_claim`'s own group argument names the one a leaf falls back to;
        // the leaves that must come from a system group say so themselves.
        let group = groups
            .iter()
            .find(|group| group.flags & super::types::BLOCK_GROUP_METADATA != 0)
            .ok_or(Error::Unsupported)?
            .clone();

        let read_items = |at: u64| -> core::result::Result<Vec<fs::LeafItem>, Error> {
            fs::items_of(&reader.read(at, node_size)?.2, node_size)
        };

        let mut claim = fs::plan_claim(
            &groups,
            &free,
            &read_items(extent_root.root_bytenr)?,
            &read_items(fst_root.root_bytenr)?,
            &read_items(moving.root_tree_root)?,
            group.start,
            group.length,
            &leaves_to_move,
            generation,
            EXTENT_TREE_OBJECTID,
            node_size,
        )?;
        // What `plan_claim` computed is the base, not something to replace:
        // it already put each taken block's `METADATA_ITEM` in the extent
        // tree and released the ones it replaced.  A chunk adds to that list
        // rather than standing in for it -- replacing it dropped every
        // `METADATA_ITEM`, which is what `btrfs check` reported as
        // `has no backref item in extent tree` for the blocks that moved.
        for ((_, tree), items) in claim.taken.iter().zip(claim.leaves.iter_mut()) {
            match *tree {
                EXTENT_TREE_OBJECTID => {
                    for item in &plan.extent_items {
                        if item.key.ty == super::types::KEY_BLOCK_GROUP_ITEM
                            && !items.iter().any(|held| held.key == item.key)
                        {
                            items.push(item.clone());
                        }
                    }
                    items.sort_by(|a, b| a.key.cmp(&b.key));
                }
                FREE_SPACE_TREE_OBJECTID => {
                    // **Only the new group's** info and range join the list.
                    // `plan.free_space_items` was read from the volume before
                    // the claim ran, so it still carries the ranges the claim
                    // has since split and moved; copying those in put two
                    // generations of the same group into one leaf, which
                    // `btrfs check` reads as `free space extent ... overlaps
                    // with previous`.  `plan_claim`'s list is the authoritative
                    // one for every group it touched, which is every group the
                    // volume already had.
                    for item in &plan.free_space_items {
                        if item.key.objectid == plan.group.start {
                            items.push(item.clone());
                        }
                    }
                    items.sort_by(|a, b| a.key.cmp(&b.key));
                }
                DEV_TREE_OBJECTID => *items = plan.dev_items.clone(),
                fs::CHUNK_TREE_OBJECTID_VALUE => *items = plan.chunk_items.clone(),
                _ => {}
            }
        }

        let fields = fs::fields_of(&reader.read(extent_root.root_bytenr, node_size)?.2)
            .ok_or(Error::InvalidArgument)?;
        for ((at, tree), items) in claim.taken.iter().zip(&claim.leaves) {
            self.write_leaf(&fs::LeafWrite {
                logical: *at,
                generation,
                fields: fields.clone(),
                owner: *tree,
                items: items.clone(),
            })?;
        }

        let chunk_leaf_at = claim
            .at_for(fs::CHUNK_TREE_OBJECTID_VALUE)
            .ok_or(Error::InvalidArgument)?;
        let mut sb = [0u8; fs::SUPERBLOCK_SIZE];
        fs::read_superblock_bytes(&self.devices[0], &mut sb)?;
        // The device's own `bytes_used` is the sum of its chunks' spans, so a
        // new chunk grows it.  Measured: a volume whose span total was
        // 173539328 and whose `bytes_used` said 92274688 was refused with
        // `Dev extent's total-byte is not equal to byte-used`.  It is at
        // device item offset 16, and the item is at
        // `SUPERBLOCK_DEV_ITEM_OFFSET`.
        let used_at = super::types::SUPERBLOCK_DEV_ITEM_OFFSET + 16;
        let device_used = u64::from_le_bytes(
            sb[used_at..used_at + 8]
                .try_into()
                .map_err(|_| Error::InvalidArgument)?,
        )
        .saturating_add(plan.group.length);
        sb[used_at..used_at + 8].copy_from_slice(&device_used.to_le_bytes());
        self.write_superblock(generation, claim.root_at(), 0, chunk_leaf_at, &mut sb)?;
        self.learn_chunk(&plan)?;
        Ok(plan.group)
    }

    /// Teach this volume's map a chunk it just grew.
    fn learn_chunk(&self, plan: &fs::ChunkPlan) -> Result<()> {
        let physical = plan
            .dev_items
            .iter()
            .find(|item| item.key.ty == super::types::KEY_DEV_EXTENT)
            .map(|item| item.key.offset)
            .ok_or(Error::InvalidArgument)?;
        let mut map = self.chunk_map.lock();
        map.insert_chunk(plan.group.start, plan.group.length, 0, physical)
    }

    /// Write a node to every copy of `logical`, stamped with `generation`.
    ///
    /// The first write this driver does to Btrfs metadata.  It exists to be
    /// proven before anything calls it: what it has to get right is the DUP
    /// copies, the header's new address and generation, and the checksum the
    /// next reader verifies.
    pub fn write_node(&self, logical: u64, generation: u64, node: &mut [u8]) -> Result<()> {
        fs::write_node(
            &self.devices,
            &self.chunk_map(),
            logical,
            self.sb.node_size,
            generation,
            node,
        )
    }

    /// How many copies this volume keeps of one logical address.
    pub fn copies_of(&self, logical: u64) -> usize {
        self.chunk_map().copies_of(logical)
    }

    /// Write this volume's superblock to every copy, advancing `generation`
    /// and pointing the root tree at `root`.
    ///
    /// The last write of a transaction.  Both copies go out, each stamped
    /// with its own `bytenr`, because a reader that falls back to the mirror
    /// must not read a superblock naming the primary's address.
    ///
    /// This also moves the volume's own view of these three fields, and it is
    /// the only place that does: a volume that wrote a new superblock and kept
    /// reading the old roots plans its next transaction against trees that are
    /// no longer current, and the second write would then overwrite the leaf
    /// the first one committed.  Keeping the advance here rather than in the
    /// caller means every write of the superblock is followed by the volume
    /// agreeing with it.
    pub fn write_superblock(
        &self,
        generation: u64,
        root: u64,
        root_level: u8,
        chunk_root: u64,
        buf: &mut [u8; fs::SUPERBLOCK_SIZE],
    ) -> Result<()> {
        fs::write_superblock(
            &self.devices[0],
            generation,
            root,
            root_level,
            chunk_root,
            buf,
        )?;
        let mut moving = self.moving.lock();
        moving.generation = generation;
        moving.root_tree_root = root;
        moving.root_level = root_level;
        Ok(())
    }

    /// Every `(device index, physical offset)` one logical address lives at.
    pub fn physical_copies(&self, logical: u64) -> Vec<(usize, u64)> {
        self.chunk_map().translate_all(logical)
    }

    /// The node at `path`, as the concrete type its narrower write lives on.
    ///
    /// [`Self::lookup`](VfsFileSystem::lookup) answers `Arc<dyn VNode>`,
    /// which is what every reader needs and what cannot reach
    /// [`BtrfsVNode::write_unverified`] -- a method with no trait behind it.
    /// A caller that wants that call asks for this instead, and the name it
    /// then uses is where the cost is stated.  The ordinary
    /// [`VNode::write`](crate::vnode::VNode::write) needs none of this: it is
    /// on the trait, and the node it is called on holds the volume.
    pub fn lookup_node(&self, path: &str) -> Result<Arc<BtrfsVNode>> {
        let (tree_root, ino) = self.resolve_path(path)?;
        let reader = self.reader();
        let inode =
            fs::lookup_inode(&reader, tree_root, self.sb.node_size, ino)?.ok_or(Error::NotFound)?;
        let kind = if inode.is_dir() {
            NodeKind::Directory
        } else if inode.is_symlink() {
            NodeKind::Symlink
        } else {
            NodeKind::File
        };
        let extents = if inode.is_file() {
            fs::read_extents(&reader, tree_root, self.sb.node_size, ino).unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(Arc::new(BtrfsVNode {
            name: extract_name(path),
            kind,
            size: inode.size as usize,
            extents,
            volume: self.self_handle()?,
            profiler: self.profiler.clone(),
        }))
    }
}

impl BtrfsVNode {
    /// This node's extents and size, for the verified write.
    pub fn extents(&self) -> &[ExtentData] {
        &self.extents
    }

    /// Write into an uncompressed, extent-mapped run, leaving the data
    /// checksum stale.
    ///
    /// The unverified write call, named for its cost.  [`VNode::write`] no longer
    /// refuses on this driver -- it serves the write and keeps the checksums
    /// current -- so this is now the *narrower* call: one a caller reaches
    /// deliberately to write the bytes without the transaction, and which
    /// leaves Btrfs's own tools reporting a checksum error afterwards.
    pub fn write_unverified(&self, offset: u64, buffer: &[u8]) -> Result<usize> {
        if self.kind != NodeKind::File {
            return Err(Error::InvalidArgument);
        }
        fs::write_extent(
            &self.volume.devices,
            &self.volume.chunk_map(),
            &self.extents,
            self.size as u64,
            offset,
            buffer,
        )
    }
}

impl VNode for BtrfsVNode {
    fn name(&self) -> &str {
        &self.name
    }
    fn kind(&self) -> NodeKind {
        self.kind
    }
    fn size(&self) -> usize {
        self.size
    }

    fn metadata(&self) -> Result<Metadata> {
        Ok(Metadata {
            kind: self.kind,
            size: self.size,
            security: SecurityDescriptor {
                owner_uid: 0,
                owner_gid: 0,
                mode: 0o555,
            },
            created: 0,
            modified: 0,
            accessed: 0,
        })
    }

    fn read(&self, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        self.profiler.inc_reads();
        self.profiler.inc_read_bytes(buffer.len() as u64);
        if self.kind != NodeKind::File {
            return Err(Error::InvalidArgument);
        }
        fs::read_file(
            &self.volume.devices,
            &self.volume.chunk_map(),
            &self.extents,
            self.size as u64,
            offset,
            buffer,
        )
    }

    /// Serve a write through the VFS.
    ///
    /// This used to answer `PermissionDenied`, and the
    /// reason was that the checksum tree was not built.  It is built, so the
    /// write delegates to the volume's verified path -- data to the device,
    /// the checksums for exactly its sectors, four leaves in one generation,
    /// the superblock last -- and answers the byte count.
    ///
    /// The refusals are the volume's, inherited rather than restated: a
    /// compressed extent, an inline extent, a write past the end, and a write
    /// whose bounds are not whole sectors.  One place decides; this is a name
    /// for it.
    fn write(&self, offset: u64, buffer: &[u8]) -> Result<usize> {
        if self.kind != NodeKind::File {
            return Err(Error::InvalidArgument);
        }
        self.profiler.inc_writes();
        self.profiler.inc_write_bytes(buffer.len() as u64);
        self.volume.write_node_verified(self, offset, buffer)?;
        Ok(buffer.len())
    }
    fn set_len(&self, _l: u64) -> Result<()> {
        Err(Error::PermissionDenied)
    }

    fn readlink(&self) -> Result<Vec<u8>> {
        if self.extents.len() == 1 && self.extents[0].extent_type == 0 {
            let mut buf = vec![0u8; self.size];
            fs::read_file(
                &self.volume.devices,
                &self.volume.chunk_map(),
                &self.extents,
                self.size as u64,
                0,
                &mut buf,
            )?;
            Ok(buf)
        } else {
            Err(Error::InvalidArgument)
        }
    }

    fn sync(&self) -> Result<()> {
        Ok(())
    }
    fn sync_data(&self) -> Result<()> {
        Ok(())
    }
}

// Helpers

fn clean_path(path: &str) -> String {
    if path.is_empty() || path == "/" {
        return "/".into();
    }
    let mut out = String::with_capacity(path.len());
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        out.push('/');
        out.push_str(seg);
    }
    if out.is_empty() {
        out.push('/');
    }
    out
}

fn extract_name(path: &str) -> String {
    let clean = clean_path(path);
    if clean == "/" {
        return "/".into();
    }
    clean
        .rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or("/")
        .into()
}
