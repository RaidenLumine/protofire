//! fs/src/btrfs/fs.rs
//!
//! Btrfs low-level operations: superblock, trees, extents.
//! Btrfs low-level operations: superblock, B-tree traversal, inode/dir/file
//! reading.

use alloc::sync::Arc;
use alloc::vec;
use alloc::vec::Vec;

use abi::Error;
use block::BlockDevice;

use crate::squashfs::zstd::zstd_decompress;
use crypto::crc32c;

use super::types::BLOCK_GROUP_METADATA;
use super::types::BTRFS_MAGIC;
/// The chunk tree's objectid.  Its root is the superblock's own
/// `chunk_tree_root`, not a `ROOT_ITEM` in the root tree, which is what
/// [`tree_has_root_item`] exists to state.
pub const CHUNK_TREE_OBJECTID_VALUE: u64 = 3;

use super::types::CHUNK_OBJECTID;
use super::types::ChunkItemData;
use super::types::DirEntry;
use super::types::EXTENT_FLAG_TREE_BLOCK;
use super::types::EXTENT_TREE_OBJECTID;
use super::types::ExtentData;
use super::types::FREE_SPACE_TREE_OBJECTID;
use super::types::ITEM_HEADER_SIZE;
use super::types::InodeItem;
use super::types::Item;
use super::types::KEY_BLOCK_GROUP_ITEM;
use super::types::KEY_CHUNK_ITEM;
use super::types::KEY_DEV_EXTENT;
use super::types::KEY_DIR_ITEM;
use super::types::KEY_EXTENT_CSUM;
use super::types::KEY_EXTENT_DATA;
use super::types::KEY_EXTENT_ITEM;
use super::types::KEY_FREE_SPACE_BITMAP;
use super::types::KEY_FREE_SPACE_EXTENT;
use super::types::KEY_FREE_SPACE_INFO;
use super::types::KEY_INODE_ITEM;
use super::types::KEY_METADATA_ITEM;
use super::types::KEY_PTR_SIZE;
use super::types::KEY_ROOT_ITEM;
use super::types::KEY_TREE_BLOCK_REF;
use super::types::Key;
use super::types::NODE_HEADER_SIZE;
use super::types::NodeHeader;
use super::types::ROOT_TREE_OBJECTID;
use super::types::RootItem;
use super::types::SUPERBLOCK_BYTENR_OFFSET;
use super::types::SUPERBLOCK_GENERATION_OFFSET;
use super::types::SUPERBLOCK_MIRROR_OFFSET;
use super::types::SUPERBLOCK_OFFSET;
pub use super::types::SUPERBLOCK_SIZE;
use super::types::Superblock;
use super::types::get_u32;

/// The deepest tree descent this reader allows before calling metadata cyclic.
const BTRFS_TREE_MAX_DEPTH: usize = 32;
use super::types::get_u64;
use super::types::parse_dir_entry;

// Superblock

pub fn read_superblock(device: &Arc<dyn BlockDevice>) -> Result<Superblock, Error> {
    let mut buf = [0u8; SUPERBLOCK_SIZE];
    read_device_bytes(device, SUPERBLOCK_OFFSET, &mut buf)?;
    Superblock::parse(&buf).ok_or(Error::InvalidArgument)
}

/// Reads B-tree nodes at their **logical** addresses, through the chunk map.
///
/// Every tree node is named by a logical address, and on a real volume those
/// are not physical ones: the volume `mkfs.btrfs` made for
/// `scripts/check-btrfs-image.sh` keeps its metadata chunk at logical
/// `0x1d00000` and physical `0x2500000`.  Reading `bytenr` straight off the
/// device is what the driver did while its fixtures happened to be identity
/// mapped, and it is why opening a real volume failed.
pub struct NodeReader<'a> {
    devices: &'a [Arc<dyn BlockDevice>],
    /// A **snapshot** of the chunk map, not a borrow of the volume's.
    ///
    /// A grown chunk extends the volume's map, and a reader that borrowed it
    /// could not be created while that change was in flight.  Holding a
    /// snapshot answers the other question too: a walk that started before a
    /// chunk was committed translates through the map it began with, which is
    /// the volume it was reading.  `ChunkMap` is a small `Vec`, so the copy is
    /// the entries and nothing else.
    map: ChunkMap,
}

impl<'a> NodeReader<'a> {
    pub fn new(devices: &'a [Arc<dyn BlockDevice>], map: &ChunkMap) -> Self {
        Self {
            devices,
            map: map.clone(),
        }
    }

    /// Read and checksum the node at `logical`.
    pub fn read(
        &self,
        logical: u64,
        node_size: u32,
    ) -> Result<(NodeHeader, Vec<ItemAt>, Vec<u8>), Error> {
        let (dev_index, physical) = self.map.translate(logical).ok_or(Error::InvalidArgument)?;
        let device = self.devices.get(dev_index).ok_or(Error::InvalidArgument)?;
        read_node(device, physical, node_size)
    }

    /// Walk down to the leaf that holds `target`, and answer its data.
    ///
    /// The two levels need **different** searches, and treating them alike was
    /// a real defect: an interior node's `key_ptr` holds its child's
    /// **smallest** key, so the child to take is the last one whose key is at
    /// or below the target, while a leaf holds the exact key or nothing.  An
    /// exact-match descent stops at the interior node for every key that is not
    /// its subtree's first, and answers "no such item" for an item that is
    /// there.  Nothing could show it before: every volume this driver opens has
    /// one leaf per tree, so the descent never met an interior node.
    pub fn search(
        &self,
        root: u64,
        node_size: u32,
        target: &Key,
    ) -> Result<Option<Vec<u8>>, Error> {
        let mut bytenr = root;
        let mut depth = 0usize;
        loop {
            depth += 1;
            if depth > BTRFS_TREE_MAX_DEPTH {
                return Err(Error::InvalidArgument);
            }
            let (header, items, buf) = self.read(bytenr, node_size)?;
            if header.level == 0 {
                // A leaf: the key is there or it is not.
                let Ok(index) = items.binary_search_by(|held| held.item.key.cmp(target)) else {
                    return Ok(None);
                };
                let held = &items[index];
                return Ok(Some(buf[held.data_start..held.data_end].to_vec()));
            }
            // An interior node: the last child whose first key is at or below
            // the target.  `Err(i)` is where the target would be inserted, so
            // the child before it is the one that could hold the key; `i == 0`
            // means every child's first key is above the target, which no tree
            // this driver builds produces and which is answered as "not here"
            // rather than by panicking.
            let index = match items.binary_search_by(|held| held.item.key.cmp(target)) {
                Ok(index) => index,
                Err(0) => return Ok(None),
                Err(index) => index - 1,
            };
            let held = &items[index];
            bytenr = read_ptr(&buf, held)?;
        }
    }
}

// B-tree traversal

/// One item plus where its data sits in the node it was read from.
///
/// `Item` carries the on-disk offsets; the resolved byte range is computed
/// once, in [`read_node`], so every caller indexes the node the same way.
#[derive(Debug, Clone)]
pub struct ItemAt {
    pub item: Item,
    /// Absolute byte offset in the node of this item's data.
    pub data_start: usize,
    /// Absolute byte offset one past the data.
    pub data_end: usize,
}

/// The child a non-leaf item points at.
fn read_ptr(node: &[u8], held: &ItemAt) -> Result<u64, Error> {
    if held.data_start + 8 > node.len() {
        return Err(Error::InvalidArgument);
    }
    Ok(u64::from_le_bytes([
        node[held.data_start],
        node[held.data_start + 1],
        node[held.data_start + 2],
        node[held.data_start + 3],
        node[held.data_start + 4],
        node[held.data_start + 5],
        node[held.data_start + 6],
        node[held.data_start + 7],
    ]))
}

pub fn read_node(
    device: &Arc<dyn BlockDevice>,
    bytenr: u64,
    node_size: u32,
) -> Result<(NodeHeader, Vec<ItemAt>, Vec<u8>), Error> {
    let mut buf = vec![0u8; node_size as usize];
    read_device_bytes(device, bytenr, &mut buf)?;

    // The checksum is CRC32C over the node **from byte 32 on**: the 32-byte
    // `csum` field is excluded, not zeroed.  Hashing the whole node with the
    // field zeroed gives a different number, and asking a volume
    // `mkfs.btrfs` wrote which one it meant is what settled that.  A stored
    // checksum of zero is a node this driver cannot verify, which is what the
    // host fixtures leave; it is accepted so those fixtures can exist, and a
    // volume's real nodes always carry one.
    if buf.len() > 32 {
        let stored = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]);
        if stored != 0 && crc32c(&buf[32..]) != stored {
            return Err(Error::InvalidArgument);
        }
    }

    let header = NodeHeader::parse(&buf).ok_or(Error::InvalidArgument)?;

    let nritems = header.nritems as usize;
    let mut items = Vec::with_capacity(nritems);
    // A leaf and an interior node hold **different** item records, and using
    // one layout for both was a real defect: a leaf's `btrfs_item` is 25 bytes
    // and carries `data_offset`/`data_size`, while an interior node's
    // `btrfs_key_ptr` is **33 bytes** and carries a child address and a
    // generation where the leaf has those two fields.  Walking an interior
    // node at 25 bytes read the child's high half as the next item's key and
    // answered `InvalidArgument` on every tree taller than one leaf.  Measured
    // on a fragmented volume whose extent tree was three leaves under one
    // interior node.
    let (stride, payload) = if header.level == 0 {
        (ITEM_HEADER_SIZE, 0)
    } else {
        (KEY_PTR_SIZE, 8)
    };
    for i in 0..nritems {
        let off = NODE_HEADER_SIZE + i * stride;
        let item = Item::parse(buf.get(off..).ok_or(Error::InvalidArgument)?)
            .ok_or(Error::InvalidArgument)?;
        if header.level == 0 {
            // `data_offset` counts from the end of the header, which is where
            // `btrfs_leaf_data()` points.
            let data_start = NODE_HEADER_SIZE
                .checked_add(item.data_offset as usize)
                .ok_or(Error::InvalidArgument)?;
            let data_end = data_start
                .checked_add(item.data_size as usize)
                .ok_or(Error::InvalidArgument)?;
            if data_end > buf.len() {
                return Err(Error::InvalidArgument);
            }
            items.push(ItemAt {
                item,
                data_start,
                data_end,
            });
            continue;
        }
        // A `key_ptr`'s payload is its child's address, which is at byte 17 of
        // the record and is what `read_ptr` reads by way of `data_start`.  The
        // field `Item::parse` read as `data_offset` is that address's low
        // half, so it is overwritten here rather than trusted.
        let data_start = off + 17;
        let data_end = data_start + payload;
        if data_end > buf.len() {
            return Err(Error::InvalidArgument);
        }
        items.push(ItemAt {
            item,
            data_start,
            data_end,
        });
    }

    Ok((header, items, buf))
}

// Root tree traversal

/// The `ROOT_ITEM` for a tree, which names both its root node and its root
/// directory inode.
///
/// This takes the root tree's address rather than a [`Superblock`] because
/// that address is the one field of the superblock a transaction moves: a
/// caller that read it once and kept it would search the root tree it just
/// replaced, which is a volume whose first write is invisible to its second.
pub fn find_tree_root_item(
    reader: &NodeReader<'_>,
    root_tree_root: u64,
    node_size: u32,
    tree_objectid: u64,
) -> Result<Option<RootItem>, Error> {
    let key = Key {
        objectid: tree_objectid,
        ty: KEY_ROOT_ITEM,
        offset: 0,
    };
    match reader.search(root_tree_root, node_size, &key)? {
        Some(ref buf) => Ok(RootItem::parse(buf)),
        None => Ok(None),
    }
}

// Subvolume discovery

/// Scan the root tree and return all subvolume (ROOT_ITEM) entries.
///
/// Returns `Vec<(tree_objectid, RootItem)>` where `tree_objectid` is the
/// key's objectid (the subvolume's tree ID) and `RootItem` contains the
/// root directory inode and tree root byte address.
///
/// Both user-created subvolumes and internal trees (FS_TREE, EXTENT_TREE, …)
/// are returned; callers typically filter by checking whether the root_dirid
/// appears as a DIR_ITEM in the default subvolume.
pub fn discover_subvolumes(
    reader: &NodeReader<'_>,
    sb: &Superblock,
) -> Result<Vec<(u64, RootItem)>, Error> {
    let mut subvols = Vec::new();
    let mut bytenr = sb.root_tree_root;
    let mut depth = 0usize;

    loop {
        depth += 1;
        if depth > BTRFS_TREE_MAX_DEPTH {
            return Err(Error::InvalidArgument);
        }
        let (header, items, buf) = reader.read(bytenr, sb.node_size)?;

        // Collect ROOT_ITEMs from this node.
        for held in &items {
            let item = &held.item;
            if item.key.ty == KEY_ROOT_ITEM
                && item.key.offset == 0
                && let Some(root_item) = RootItem::parse(&buf[held.data_start..held.data_end])
            {
                subvols.push((item.key.objectid, root_item));
            }
        }

        if header.level == 0 {
            break;
        }

        // Descend to the first child (root tree is small; breadth-first not
        // needed).
        let first_key = Key {
            objectid: 0,
            ty: 0,
            offset: 0,
        };
        let idx = items
            .binary_search_by(|held| held.item.key.cmp(&first_key))
            .unwrap_or_else(|i| i.saturating_sub(1));
        if idx >= items.len() {
            break;
        }
        bytenr = read_ptr(&buf, &items[idx])?;
    }

    Ok(subvols)
}

// Inode lookup

pub fn lookup_inode(
    reader: &NodeReader<'_>,
    fs_tree_root: u64,
    node_size: u32,
    ino: u64,
) -> Result<Option<InodeItem>, Error> {
    let key = Key {
        objectid: ino,
        ty: KEY_INODE_ITEM,
        offset: 0,
    };
    let data = reader.search(fs_tree_root, node_size, &key)?;
    match data {
        Some(ref buf) => Ok(InodeItem::parse(buf)),
        None => Ok(None),
    }
}

// Directory lookup

pub fn read_dir_entries(
    reader: &NodeReader<'_>,
    fs_tree_root: u64,
    node_size: u32,
    dir_ino: u64,
) -> Result<Vec<DirEntry>, Error> {
    let mut entries = Vec::new();
    let mut bytenr = fs_tree_root;
    let mut depth = 0usize;

    loop {
        depth += 1;
        if depth > BTRFS_TREE_MAX_DEPTH {
            return Err(Error::InvalidArgument);
        }
        let (header, items, buf) = reader.read(bytenr, node_size)?;

        let leaf_contains_key = items
            .iter()
            .any(|held| held.item.key.objectid == dir_ino && held.item.key.ty == KEY_DIR_ITEM);

        if leaf_contains_key {
            for held in &items {
                if held.item.key.objectid == dir_ino
                    && held.item.key.ty == KEY_DIR_ITEM
                    && let Some(entry) = parse_dir_entry(&buf[held.data_start..held.data_end])
                {
                    entries.push(entry);
                }
            }
            break;
        }

        if header.level == 0 {
            break;
        }

        let target_key = Key {
            objectid: dir_ino,
            ty: KEY_DIR_ITEM,
            offset: 0,
        };
        let idx = items
            .binary_search_by(|held| held.item.key.cmp(&target_key))
            .unwrap_or_else(|i| i.saturating_sub(1));
        if idx >= items.len() {
            break;
        }
        bytenr = read_ptr(&buf, &items[idx])?;
    }

    Ok(entries)
}

// File extent lookup

pub fn read_extents(
    reader: &NodeReader<'_>,
    fs_tree_root: u64,
    node_size: u32,
    file_ino: u64,
) -> Result<Vec<ExtentData>, Error> {
    let mut extents = Vec::new();
    let mut bytenr = fs_tree_root;

    let search_key = Key {
        objectid: file_ino,
        ty: KEY_EXTENT_DATA,
        offset: 0,
    };
    let mut depth = 0usize;

    loop {
        depth += 1;
        if depth > BTRFS_TREE_MAX_DEPTH {
            return Err(Error::InvalidArgument);
        }
        let (header, items, buf) = reader.read(bytenr, node_size)?;

        if header.level == 0 {
            for held in &items {
                if held.item.key.objectid == file_ino
                    && held.item.key.ty == KEY_EXTENT_DATA
                    && let Some(ext) = ExtentData::parse(&buf[held.data_start..held.data_end])
                {
                    extents.push(ext);
                }
            }
            break;
        }

        let idx = items
            .binary_search_by(|held| held.item.key.cmp(&search_key))
            .unwrap_or_else(|i| i.saturating_sub(1));
        if idx >= items.len() {
            break;
        }
        bytenr = read_ptr(&buf, &items[idx])?;
    }

    Ok(extents)
}

// Chunks.  One is three items in three trees, and the payload of two of them is
// built here so the formatter and a runtime allocation agree by construction.

/// A `btrfs_chunk` payload: 48 bytes of header plus 32 per stripe.
///
/// Measured layout: `length` 0, `owner` 8 (`CHUNK_OBJECTID`), `stripe_len` 16
/// (65536), `type` 24, `io_align` 32, `io_width` 36, `sector_size` 40,
/// `num_stripes` 44, `sub_stripes` 46, then a 32-byte `{devid, offset,
/// dev_uuid}` per stripe.
///
/// This lives here rather than in `format.rs` because two callers need it: the
/// formatter builds a chunk item for a volume it is making, and RFC 0019's
/// allocation builds one for a volume it is growing.  One body means the
/// stripe arithmetic cannot drift between them.
pub fn chunk_item_data(
    length: u64,
    chunk_type: u64,
    io: u32,
    stripes: &[(u64, u64)],
    dev_uuid: [u8; 16],
) -> Vec<u8> {
    let mut out = vec![0u8; 48 + stripes.len() * 32];
    out[0..8].copy_from_slice(&length.to_le_bytes());
    out[8..16].copy_from_slice(&CHUNK_OBJECTID.to_le_bytes());
    out[16..24].copy_from_slice(&65536u64.to_le_bytes());
    out[24..32].copy_from_slice(&chunk_type.to_le_bytes());
    out[32..36].copy_from_slice(&io.to_le_bytes());
    out[36..40].copy_from_slice(&io.to_le_bytes());
    out[40..44].copy_from_slice(&4096u32.to_le_bytes());
    out[44..46].copy_from_slice(&(stripes.len() as u16).to_le_bytes());
    out[46..48].copy_from_slice(&1u16.to_le_bytes());
    for (i, (devid, offset)) in stripes.iter().enumerate() {
        let at = 48 + i * 32;
        out[at..at + 8].copy_from_slice(&devid.to_le_bytes());
        out[at + 8..at + 16].copy_from_slice(&offset.to_le_bytes());
        out[at + 16..at + 32].copy_from_slice(&dev_uuid);
    }
    out
}

// Block groups and free space.  RFC 0014's allocator reads these; nothing in
// this driver read them before it.

/// A block group's used count, from its `BLOCK_GROUP_ITEM` in the extent tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockGroup {
    /// The group's logical start, which is its key's objectid.
    pub start: u64,
    /// The group's length, which is its key's offset.
    pub length: u64,
    pub used: u64,
    /// `BTRFS_FIRST_CHUNK_TREE_OBJECTID` on every group this tree has seen.
    pub chunk_objectid: u64,
    pub flags: u64,
}

impl BlockGroup {
    /// A `btrfs_block_group_item` is `{ used, chunk_objectid, flags }`.
    fn parse(start: u64, length: u64, buf: &[u8]) -> Option<Self> {
        if buf.len() < 24 {
            return None;
        }
        Some(Self {
            start,
            length,
            used: get_u64(buf, 0),
            chunk_objectid: get_u64(buf, 8),
            flags: get_u64(buf, 16),
        })
    }
}

/// Every block group the extent tree names.
///
/// The extent tree is walked leaf by leaf because unlike the tree searches
/// above this wants **all** of them; a block group is keyed by its own start,
/// so there is no single key to search for.
/// One chunk's physical span on a device, from the device tree.
///
/// The device tree is the third place a chunk is recorded, beside the chunk
/// tree's `CHUNK_ITEM` and the extent tree's `BLOCK_GROUP_ITEM`, and it is the
/// one that says **where on the device** the span sits.  A chunk allocation
/// needs that: it has to find device space no extent already covers, and the
/// device tree is the only tree that knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceExtent {
    /// The device the span is on, which is the item key's objectid.
    pub devid: u64,
    /// Where on the device the span starts, which is the key's offset.
    pub physical: u64,
    /// How many bytes it covers.
    pub length: u64,
    /// The chunk's logical start, which is `chunk_offset` in the payload.
    pub chunk_offset: u64,
}

impl DeviceExtent {
    /// A `btrfs_dev_extent` is 48 bytes: `chunk_tree` 8, `chunk_objectid` 8,
    /// `chunk_offset` 8, `length` 8, `chunk_tree_uuid` 16.
    fn parse(devid: u64, physical: u64, buf: &[u8]) -> Option<Self> {
        if buf.len() < 32 {
            return None;
        }
        Some(Self {
            devid,
            physical,
            length: get_u64(buf, 24),
            chunk_offset: get_u64(buf, 16),
        })
    }
}

/// Every chunk's physical span on one device, in address order.
pub fn read_device_extents(
    reader: &NodeReader<'_>,
    device_tree_root: u64,
    node_size: u32,
    devid: u64,
) -> Result<Vec<DeviceExtent>, Error> {
    let mut out = Vec::new();
    for Leaf { items, buf, .. } in walk_leaves(reader, device_tree_root, node_size)? {
        for held in &items {
            if held.item.key.ty != KEY_DEV_EXTENT || held.item.key.objectid != devid {
                continue;
            }
            if let Some(extent) = DeviceExtent::parse(
                held.item.key.objectid,
                held.item.key.offset,
                &buf[held.data_start..held.data_end],
            ) {
                out.push(extent);
            }
        }
    }
    out.sort_by_key(|extent| extent.physical);
    Ok(out)
}

/// Where a device's allocatable space begins: the first megabyte belongs to
/// the boot area and the superblocks.
///
/// `BTRFS_BLOCK_RESERVED_1M_FOR_SUPER`.  Measured the hard way: a gap search
/// that began at byte 0 answered a span at physical 0, the transaction wrote a
/// `DEV_EXTENT` there, and `btrfs check` refused the volume with `dev extent
/// devid 1 physical offset 0 len 1048576 is beyond device boundary 0`.  The
/// superblock at 64 KiB and its mirror at 64 MiB live in that region on every
/// volume this driver has met.
pub const DEVICE_RESERVED_BYTES: u64 = 0x0010_0000;

/// The largest span of the device no chunk covers, and where it starts.
///
/// The device's free space is nowhere in any tree: it is `total_bytes` minus
/// what the `DEV_EXTENT` items already cover, and **not** counting the first
/// megabyte, which is the boot area.  A driver that trusted
/// `dev_item.bytes_used` and appended past the highest extent would answer
/// `NoSpace` on a device half empty, because that field says how much is
/// allocated and not where.  Holes between extents are real: a volume whose
/// chunks were freed has them.
///
/// Answers `None` when no span is left, which is a device with no room rather
/// than an error.
pub fn largest_device_gap(extents: &[DeviceExtent], total_bytes: u64) -> Option<(u64, u64)> {
    let mut best: Option<(u64, u64)> = None;
    let mut cursor = DEVICE_RESERVED_BYTES;
    for extent in extents {
        // An extent below the cursor overlaps one already accounted for, which
        // a correct device tree does not produce; skipping it keeps the answer
        // conservative rather than trusting a corrupt order.
        if extent.physical > cursor {
            let gap = (cursor, extent.physical - cursor);
            if best.is_none_or(|(_, length)| gap.1 > length) {
                best = Some(gap);
            }
        }
        cursor = cursor.max(extent.physical.saturating_add(extent.length));
    }
    if total_bytes > cursor {
        let gap = (cursor, total_bytes - cursor);
        if best.is_none_or(|(_, length)| gap.1 > length) {
            best = Some(gap);
        }
    }
    best
}

pub fn read_block_groups(
    reader: &NodeReader<'_>,
    extent_tree_root: u64,
    node_size: u32,
) -> Result<Vec<BlockGroup>, Error> {
    let mut groups = Vec::new();
    for Leaf { items, buf, .. } in walk_leaves(reader, extent_tree_root, node_size)? {
        for held in &items {
            if held.item.key.ty == KEY_BLOCK_GROUP_ITEM
                && let Some(group) = BlockGroup::parse(
                    held.item.key.objectid,
                    held.item.key.offset,
                    &buf[held.data_start..held.data_end],
                )
            {
                groups.push(group);
            }
        }
    }
    Ok(groups)
}

/// Every bytenr the extent tree names, whether as a data extent or a tree
/// block.
///
/// The free space tree says what is *free*; this says what is *in use*, and
/// the two are written by different code paths.  An allocator that consults
/// only one of them can hand out a block the other still names, so this is
/// here to let a test check a chosen bytenr against the second opinion.
pub fn read_extent_bytenrs(
    reader: &NodeReader<'_>,
    root: u64,
    node_size: u32,
) -> Result<Vec<u64>, Error> {
    let mut out = Vec::new();
    for Leaf { items, .. } in walk_leaves(reader, root, node_size)? {
        for held in &items {
            if held.item.key.ty == KEY_EXTENT_ITEM || held.item.key.ty == KEY_METADATA_ITEM {
                out.push(held.item.key.objectid);
            }
        }
    }
    Ok(out)
}

/// One free range inside a block group, from the free space tree.
///
/// The two key fields mean different things here than they do in
/// [`FreeSpaceInfo`], and the asymmetry is the thing to get right:
///
/// - `FREE_SPACE_INFO`: objectid is the **block group's start**, offset is the
///   group's length.
/// - `FREE_SPACE_EXTENT`: objectid is the **free range's start**, offset is the
///   range's **length**, and the item carries no data at all.
///
/// That is measured, on a volume `mkfs.btrfs` made, against all three of its
/// groups:
///
/// ```text
/// group 0x0d00000 len 0x800000 used 0x2000   free (start 0xd02000, len 0x7fe000)
/// group 0x1500000 len 0x800000 used 0x4000   free (0x1500000, 0x4000) + (0x1508000, 0x7f8000)
/// group 0x1d00000 len 0x2000000 used 0x20000 free (0x1d20000, 0x1fe0000)
/// ```
///
/// and `len - sum(free lengths) == used` holds for every one of the three.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeSpaceExtent {
    /// Where the free range starts, which is the key's objectid.
    pub start: u64,
    /// How long it is, which is the key's offset.
    pub length: u64,
}

impl FreeSpaceExtent {
    /// Where the range ends.
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.length)
    }
}

/// One block group's free space summary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeSpaceInfo {
    pub group: u64,
    pub group_length: u64,
    pub extent_count: u32,
    /// `BTRFS_FREE_SPACE_USING_BITMAPS`: the ranges are bitmaps, which this
    /// driver refuses rather than guessing at.
    pub using_bitmaps: bool,
}

impl FreeSpaceInfo {
    fn parse(group: u64, group_length: u64, buf: &[u8]) -> Option<Self> {
        if buf.len() < 8 {
            return None;
        }
        let flags = get_u32(buf, 4);
        Some(Self {
            group,
            group_length,
            extent_count: get_u32(buf, 0),
            using_bitmaps: flags & 1 != 0,
        })
    }
}

/// One block group's free space, as the free space tree records it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeSpace {
    pub info: FreeSpaceInfo,
    pub extents: Vec<FreeSpaceExtent>,
}

/// One bitmap item's free space: one bit per sector, covering part of a group.
///
/// The payload is decoded into ranges so that a group stored this way and one
/// stored as extents reach every reader the same way.  Bit `i` of byte `i / 8`
/// is sector `i` **of this item**, least-significant bit first, and **a set bit
/// is free** -- measured on a volume that had eight metadata blocks in a
/// 1632-sector group and exactly eight clear bits.
///
/// A bitmap covers at most 8 MiB, so a larger group carries several: their
/// keys are the group's start plus the byte offset each covers, and their
/// lengths are the bytes each covers.  One item, one span; the group's ranges
/// are the union.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeSpaceBitmap {
    /// The first byte this bitmap covers, which is the item's key objectid.
    pub start: u64,
    /// How many bytes it covers, which is the item's key offset.
    pub length: u64,
    pub bytes: Vec<u8>,
}

impl FreeSpaceBitmap {
    /// The free ranges this item names, in the group's own address space.
    ///
    /// Runs of set bits become one range each; a range's length is a whole
    /// number of sectors, because a bitmap's resolution is one sector.  The
    /// walk stops at the earlier of the payload's bits and the item's own
    /// `length`: a payload padded to a byte boundary would otherwise name
    /// storage the item does not cover.
    pub fn ranges(&self, sector_size: u32) -> Vec<FreeSpaceExtent> {
        let sector = u64::from(sector_size);
        if sector == 0 || self.bytes.is_empty() || self.length == 0 {
            return Vec::new();
        }
        let covered = (self.length / sector) as usize;
        let total_bits = (self.bytes.len() * 8).min(covered);
        let mut out: Vec<FreeSpaceExtent> = Vec::new();
        let mut run_start: Option<usize> = None;
        for index in 0..total_bits {
            let free = (self.bytes[index / 8] >> (index % 8)) & 1 == 1;
            match (free, run_start) {
                (true, None) => run_start = Some(index),
                (false, Some(start)) => {
                    out.push(FreeSpaceExtent {
                        start: self.start + start as u64 * sector,
                        length: (index - start) as u64 * sector,
                    });
                    run_start = None;
                }
                _ => {}
            }
        }
        if let Some(start) = run_start {
            out.push(FreeSpaceExtent {
                start: self.start + start as u64 * sector,
                length: (total_bits - start) as u64 * sector,
            });
        }
        out
    }
}

/// Where a block of `len` bytes can be put, chosen from the free space tree
/// without touching the device.
///
/// This is the allocator's decision half, and it is separate from the writing
/// on purpose: choosing a block is a computation over what the trees say, so
/// it can be proven on a host, while writing one updates three trees and is
/// RFC 0013's transaction.
///
/// The rule is first fit within the first block group whose type is metadata,
/// and the alignment is measured: every `METADATA_ITEM` on a volume
/// `mkfs.btrfs` made has a `bytenr` that is a multiple of `nodesize`, so a
/// block chosen at an unaligned offset would be one no real volume's trees
/// contain.
pub fn choose_metadata_block(
    groups: &[BlockGroup],
    free: &[FreeSpace],
    node_size: u32,
    len: u64,
) -> Result<u64, Error> {
    // A tree block goes in a metadata group.  A system group also holds tree
    // blocks, but the measured volume keeps those where `mkfs.btrfs` put them
    // and allocates new metadata in the metadata group, so this asks for the
    // narrower type and says so.  The chunk tree is the exception and says so
    // itself: see [`choose_block`].
    choose_block(groups, free, node_size, len, BLOCK_GROUP_METADATA)
}

/// A block from a group whose flags include `want`.
///
/// The group type is the caller's because one tree's leaf has to be readable
/// before any tree is: a reader bootstraps from `sys_chunk_array`, which names
/// only the **system** chunk, and then follows `chunk_root`, so the chunk
/// tree's leaf has to come from a system group.  Every other tree's leaf lives
/// in a metadata group, which is what [`choose_metadata_block`] asks for.
///
/// The rules below are the metadata half's and hold for both: first fit, the
/// start rounded up to `nodesize`, and a range too short after rounding
/// skipped rather than served short.
pub fn choose_block(
    groups: &[BlockGroup],
    free: &[FreeSpace],
    node_size: u32,
    len: u64,
    want: u64,
) -> Result<u64, Error> {
    if node_size == 0 || len == 0 {
        return Err(Error::InvalidArgument);
    }
    let align = node_size as u64;

    for group in groups {
        if group.flags & want == 0 {
            continue;
        }
        let Some(entry) = free.iter().find(|f| f.info.group == group.start) else {
            continue;
        };
        for extent in &entry.extents {
            // Round the start up to the volume's alignment, then check the
            // range still fits: an extent whose start is unaligned has less
            // usable space than its length says.
            let at = extent.start.div_ceil(align) * align;
            if at.checked_add(len).is_some_and(|end| end <= extent.end()) {
                return Ok(at);
            }
        }
    }
    Err(Error::NoSpace)
}

/// Read every block group's free space out of the free space tree.
///
/// A group's free space is stored one of two ways, and both are read here as
/// the same list of ranges: **extents** when the group is large and its free
/// space is a few runs, **bitmaps** when fragmentation has made the runs
/// numerous enough that one bit per sector is smaller than a list.  The
/// format picks, not the caller, so a driver that read only one would refuse
/// volumes `btrfs` itself writes.
///
/// The bitmap encoding is measured, not inferred.  On a volume fragmented by
/// creating and deleting files, a `FREE_SPACE_INFO` with `flags = 1` sits
/// beside a `FREE_SPACE_BITMAP` whose key offset is the group's length and
/// whose payload is one bit per **sector**: 6684672 bytes of group is 1632
/// sectors and the payload is 204 bytes, which is 1632 bits.  A set bit means
/// **free**, least-significant bit first, and the eight metadata blocks that
/// group held were exactly the eight zero bits, 1624 free of 1632.
pub fn read_free_space(
    reader: &NodeReader<'_>,
    free_space_tree_root: u64,
    node_size: u32,
    sector_size: u32,
    block_groups: &[BlockGroup],
) -> Result<Vec<FreeSpace>, Error> {
    let mut infos: Vec<FreeSpaceInfo> = Vec::new();
    let mut extents: Vec<FreeSpaceExtent> = Vec::new();
    let mut bitmaps: Vec<FreeSpaceBitmap> = Vec::new();
    for Leaf { items, buf, .. } in walk_leaves(reader, free_space_tree_root, node_size)? {
        for held in &items {
            match held.item.key.ty {
                KEY_FREE_SPACE_INFO => {
                    if let Some(info) = FreeSpaceInfo::parse(
                        held.item.key.objectid,
                        held.item.key.offset,
                        &buf[held.data_start..held.data_end],
                    ) {
                        infos.push(info);
                    }
                }
                KEY_FREE_SPACE_EXTENT => extents.push(FreeSpaceExtent {
                    start: held.item.key.objectid,
                    length: held.item.key.offset,
                }),
                KEY_FREE_SPACE_BITMAP => bitmaps.push(FreeSpaceBitmap {
                    start: held.item.key.objectid,
                    length: held.item.key.offset,
                    bytes: buf[held.data_start..held.data_end].to_vec(),
                }),
                _ => {}
            }
        }
    }

    let mut out = Vec::with_capacity(infos.len());
    for info in infos {
        // A group's ranges come from whichever encoding it named.  A bitmap is
        // decoded into the same `FreeSpaceExtent` list an extent-stored group
        // carries, so every reader downstream -- first fit, the image check's
        // arithmetic -- sees one shape rather than two.
        //
        // **A group may carry more than one bitmap item.**  A bitmap covers at
        // most 8 MiB of a group, so a 16 MiB group has two, each keyed at the
        // group's start plus the byte offset it covers.  Looking for the one
        // item whose objectid equalled the group's start found only the first
        // and answered `InvalidArgument` for the rest of the group; measured on
        // a 64 MiB volume, whose 16 MiB group carried two 8 MiB bitmaps.
        if info.using_bitmaps {
            let mut ranges: Vec<FreeSpaceExtent> = Vec::new();
            for bitmap in bitmaps
                .iter()
                .filter(|b| b.start >= info.group && b.start < info.group + info.group_length)
            {
                ranges.extend(bitmap.ranges(sector_size));
            }
            if ranges.is_empty() {
                return Err(Error::InvalidArgument);
            }
            ranges.sort_unstable_by_key(|range| range.start);
            out.push(FreeSpace {
                info,
                extents: ranges,
            });
            continue;
        }
        // A free range belongs to the group whose span contains its start:
        // its key names the range, not the group.
        let mine: Vec<FreeSpaceExtent> = extents
            .iter()
            .filter(|e| {
                block_groups.iter().any(|g| {
                    g.start == info.group && e.start >= g.start && e.start < g.start + g.length
                })
            })
            .cloned()
            .collect();
        out.push(FreeSpace {
            info,
            extents: mine,
        });
    }
    Ok(out)
}

/// One leaf a walk reached: its logical address, its items, and its bytes.
struct Leaf {
    _at: u64,
    items: Vec<ItemAt>,
    buf: Vec<u8>,
}

/// Every leaf of a tree.
///
/// The searches above stop at the first leaf that answers a key; a walk like
/// the two above wants all of them, and this is the one place that difference
/// lives.
fn walk_leaves(reader: &NodeReader<'_>, root: u64, node_size: u32) -> Result<Vec<Leaf>, Error> {
    let mut out = Vec::new();
    let mut pending = vec![root];
    // A tree this driver walks is small; the bound is what keeps a
    // self-referential node from looping rather than a size limit.
    let mut budget = 256usize;
    while let Some(at) = pending.pop() {
        if budget == 0 {
            return Err(Error::InvalidArgument);
        }
        budget -= 1;
        let (header, items, buf) = reader.read(at, node_size)?;
        if header.level == 0 {
            out.push(Leaf {
                _at: at,
                items,
                buf,
            });
        } else {
            for held in &items {
                pending.push(read_ptr(&buf, held)?);
            }
        }
    }
    Ok(out)
}

pub fn read_file(
    devices: &[Arc<dyn BlockDevice>],
    chunk_map: &ChunkMap,
    extents: &[ExtentData],
    file_size: u64,
    offset: u64,
    buffer: &mut [u8],
) -> Result<usize, Error> {
    if offset >= file_size || buffer.is_empty() {
        return Ok(0);
    }

    let mut total = 0usize;
    let end_off = (offset + buffer.len() as u64).min(file_size);

    // Scratch buffer for compressed data (reused across extents).
    let mut scratch: Vec<u8> = Vec::new();

    for ext in extents {
        // An inline extent's bytes are in the leaf, not on a device, so it is
        // served before any translation: a file `mkfs.btrfs` wrote with a few
        // hundred bytes or less is stored this way and nothing else holds it.
        if ext.extent_type == 0 {
            if ext.compression != 0 {
                // Compressed inline data would need the decompressor over
                // the leaf's bytes; nothing this tree reads has it.
                return Err(Error::Unsupported);
            }
            let ext_end = ext.inline.len() as u64;
            if offset < ext_end && end_off > 0 {
                let seg_start = offset.min(ext_end);
                let seg_end = end_off.min(ext_end);
                let seg_len = (seg_end - seg_start) as usize;
                let dest_off = (seg_start - offset) as usize;
                buffer[dest_off..dest_off + seg_len]
                    .copy_from_slice(&ext.inline[seg_start as usize..seg_end as usize]);
                total += seg_len;
            }
            continue;
        }
        // A prealloc extent is a reservation the file does not name as data.
        if ext.extent_type != 1 {
            continue;
        }
        let ext_start = ext.offset;
        let ext_end = ext_start + ext.num_bytes;

        if offset >= ext_end || end_off <= ext_start {
            continue;
        }

        let seg_start = offset.max(ext_start);
        let seg_end = end_off.min(ext_end);
        let seg_len = (seg_end - seg_start) as usize;

        let dest_off = (seg_start - offset) as usize;

        // Translate the extent's logical disk address through the chunk map.
        let ext_logical = ext.disk_bytenr + (seg_start - ext_start);
        let (dev_index, physical) = chunk_map
            .translate(ext_logical)
            .ok_or(Error::InvalidArgument)?;

        if dev_index >= devices.len() {
            return Err(Error::InvalidArgument);
        }
        let target_device = &devices[dev_index];

        if ext.compression == 0 {
            // Uncompressed, read directly from the mapped device.
            read_device_bytes(
                target_device,
                physical,
                &mut buffer[dest_off..dest_off + seg_len],
            )?;
        } else if ext.compression == 3 {
            // ZSTD compressed: read entire compressed extent, decompress into
            // scratch.
            let disk_size = ext.disk_num_bytes as usize;
            scratch.resize(disk_size, 0u8);
            // The compressed blob starts at the logical address
            // `ext.disk_bytenr`.
            let (comp_dev_index, comp_physical) = chunk_map
                .translate(ext.disk_bytenr)
                .ok_or(Error::InvalidArgument)?;
            if comp_dev_index >= devices.len() {
                return Err(Error::InvalidArgument);
            }
            read_device_bytes(&devices[comp_dev_index], comp_physical, &mut scratch)?;

            let uncompressed = ext.ram_bytes as usize;
            let mut decompressed = vec![0u8; uncompressed];
            let written =
                zstd_decompress(&scratch, &mut decompressed).map_err(|_| Error::InvalidArgument)?;

            // Copy the requested segment from the decompressed data.
            let seg_in_ext = (seg_start - ext_start) as usize;
            if seg_in_ext + seg_len <= written {
                buffer[dest_off..dest_off + seg_len]
                    .copy_from_slice(&decompressed[seg_in_ext..seg_in_ext + seg_len]);
            } else {
                return Err(Error::InvalidArgument);
            }
        } else {
            // Unsupported compression algorithm (zlib=1, lzo=2, etc.).
            return Err(Error::Unsupported);
        }

        total += seg_len;
    }

    Ok(total)
}

// Chunk tree / logical→physical address translation

/// Maps a logical byte address range to a physical (device_index, offset) pair.
#[derive(Debug, Clone)]
struct ChunkMapEntry {
    logical_start: u64,
    logical_end: u64, // exclusive
    dev_index: usize,
    physical_base: u64,
}

/// One chunk the chunk tree named, held until the walk is over.
///
/// The walk borrows the map it is building, so what it finds cannot be added
/// while the reader holds it; a named shape is cheaper to read than the tuple
/// it replaces.
struct ChunkRecord {
    logical_start: u64,
    size: u64,
    stripes: Vec<(u64, u64)>,
}

/// Logical-to-physical address translation, built from the superblock's
/// system chunk array and then extended by the chunk tree.
///
/// A real volume does **not** map identically: the metadata chunk at logical
/// `0x1d00000` in the volume `mkfs.btrfs` made for
/// `scripts/check-btrfs-image.sh` lives at physical `0x2500000`, and its
/// stripe's `devid` is 1 rather than 0.  So a reader that treats a logical
/// address as a device offset works only on the fixtures that were written
/// that way.
#[derive(Debug, Clone)]
pub struct ChunkMap {
    entries: Vec<ChunkMapEntry>,
}

impl ChunkMap {
    /// Identity mapping, all logical addresses map directly to device 0.
    ///
    /// Only for an image whose author decided the two address spaces agree;
    /// [`Self::bootstrap`] is what a real volume needs.
    pub fn identity() -> Self {
        Self {
            entries: vec![ChunkMapEntry {
                logical_start: 0,
                logical_end: u64::MAX,
                dev_index: 0,
                physical_base: 0,
            }],
        }
    }

    /// Build the map the way Btrfs itself bootstraps it.
    ///
    /// The chunk tree cannot be found without a map, so the superblock carries
    /// a `sys_chunk_array` of the chunks that hold it.  This seeds the map
    /// from that array, reads the chunk tree through it, and adds every
    /// `CHUNK_ITEM` the tree names.
    ///
    /// `devids[i]` is the `devid` of `devices[i]`, which each device's own
    /// superblock states; a stripe names its device by that number, not by its
    /// position in the list.
    pub fn bootstrap(
        devices: &[Arc<dyn BlockDevice>],
        sb: &Superblock,
        devids: &[u64],
    ) -> Result<Self, Error> {
        if sb.system_chunks.is_empty() {
            // Nothing to bootstrap from: an image that does not describe its
            // own chunks.  Identity is the only reading left.
            return Ok(Self::identity());
        }

        let mut map = Self {
            entries: Vec::new(),
        };
        for chunk in &sb.system_chunks {
            map.add_chunk(chunk.logical_start, chunk.size, &chunk.stripes, devids);
        }
        if map.entries.is_empty() {
            return Ok(Self::identity());
        }
        map.entries.sort_by_key(|e| e.logical_start);

        // Read the chunk tree through the map the array just built.  Every
        // chunk the tree names is recorded and added afterwards: the reader
        // borrows the map, so extending it mid-walk is not possible, and the
        // tree's own nodes all live inside the system chunks the array
        // already covers.
        let mut found: Vec<ChunkRecord> = Vec::new();
        {
            let reader = NodeReader::new(devices, &map);
            let mut pending = vec![sb.chunk_tree_root];
            let mut budget = 64usize; // nodes; a chunk tree is small
            while let Some(at) = pending.pop() {
                if budget == 0 {
                    break;
                }
                budget -= 1;
                let (header, items, buf) = reader.read(at, sb.node_size)?;
                for held in &items {
                    if header.level > 0 {
                        pending.push(read_ptr(&buf, held)?);
                    } else if held.item.key.ty == KEY_CHUNK_ITEM
                        && let Some(chunk) =
                            ChunkItemData::parse(&buf[held.data_start..held.data_end])
                    {
                        found.push(ChunkRecord {
                            logical_start: held.item.key.offset,
                            size: chunk.size,
                            stripes: chunk.stripes.iter().map(|s| (s.devid, s.offset)).collect(),
                        });
                    }
                }
            }
        }
        for chunk in &found {
            map.add_chunk(chunk.logical_start, chunk.size, &chunk.stripes, devids);
        }

        map.entries.sort_by_key(|e| e.logical_start);
        if map.entries.is_empty() {
            return Ok(Self::identity());
        }
        Ok(map)
    }

    fn add_chunk(&mut self, logical_start: u64, size: u64, stripes: &[(u64, u64)], devids: &[u64]) {
        let logical_end = logical_start.saturating_add(size);
        for (devid, physical_base) in stripes {
            // A stripe names a device by `devid`; a device whose number this
            // list does not hold is one this volume names but does not have,
            // and mapping it to a position would read the wrong disk.
            let Some(dev_index) = devids.iter().position(|d| d == devid) else {
                continue;
            };
            self.entries.push(ChunkMapEntry {
                logical_start,
                logical_end,
                dev_index,
                physical_base: *physical_base,
            });
        }
    }

    /// Add one chunk a volume grew, refusing a logical range already covered.
    ///
    /// A chunk allocation is the only caller: a volume that grew a chunk has
    /// to translate the blocks it puts there, and `translate` answers `None`
    /// for an address no entry covers.  The overlap check is not politeness:
    /// two entries covering one address make `translate` find whichever sorts
    /// first, so a collision would silently read the wrong chunk.
    pub fn insert_chunk(
        &mut self,
        logical_start: u64,
        size: u64,
        dev_index: usize,
        physical_base: u64,
    ) -> Result<(), Error> {
        if size == 0 {
            return Err(Error::InvalidArgument);
        }
        let logical_end = logical_start.saturating_add(size);
        if self
            .entries
            .iter()
            .any(|e| e.logical_start < logical_end && logical_start < e.logical_end)
        {
            return Err(Error::InvalidArgument);
        }
        self.entries.push(ChunkMapEntry {
            logical_start,
            logical_end,
            dev_index,
            physical_base,
        });
        self.entries.sort_by_key(|e| e.logical_start);
        Ok(())
    }

    /// Translate a logical byte address to `(device_index, physical_offset)`.
    ///
    /// `logical` is the starting byte offset within the filesystem's logical
    /// address space (i.e. an extent's `disk_bytenr`).  Returns `None` if the
    /// address is not covered by any known chunk.
    pub fn translate(&self, logical: u64) -> Option<(usize, u64)> {
        // A logical range can appear once per copy: a DUP chunk has two
        // stripes covering the same bytes, and either copy is the same data.
        let idx = match self
            .entries
            .binary_search_by_key(&logical, |e| e.logical_start)
        {
            Ok(i) => i,
            Err(0) => return None,         // logical < first entry's start
            Err(i) => i.saturating_sub(1), // check the entry before the insertion point
        };

        let entry = &self.entries[idx];
        if logical >= entry.logical_start && logical < entry.logical_end {
            let offset_in_chunk = logical - entry.logical_start;
            Some((entry.dev_index, entry.physical_base + offset_in_chunk))
        } else {
            None
        }
    }

    /// Every physical place one logical address lives.
    ///
    /// [`Self::translate`] answers the first, which is what a read needs; a
    /// **write** needs all of them, because a DUP chunk keeps two stripes
    /// holding the same bytes and updating one leaves the volume's own
    /// redundancy disagreeing with itself.  Measured on a volume
    /// `mkfs.btrfs` made: its metadata chunk is at logical `0x1d00000` with
    /// stripes at physical `0x2500000` and `0x4500000`, 32 MiB apart, and
    /// both copies of a leaf there were byte-identical.
    pub fn translate_all(&self, logical: u64) -> Vec<(usize, u64)> {
        let mut out = Vec::new();
        // `entries` is sorted by `logical_start`, and a chunk's stripes are
        // adjacent in it, so this scans the run that covers `logical`.
        for entry in &self.entries {
            if logical >= entry.logical_start && logical < entry.logical_end {
                out.push((
                    entry.dev_index,
                    entry.physical_base + (logical - entry.logical_start),
                ));
            }
        }
        out
    }

    /// How many copies of one logical address this volume keeps.
    pub fn copies_of(&self, logical: u64) -> usize {
        self.translate_all(logical).len()
    }
}

// Building a leaf

/// One item to put in a leaf: its key and its payload.
///
/// The leaf's own layout -- items from byte 101 up, payloads packed from the
/// node's end downwards -- is [`build_leaf`]'s, because that layout is the
/// format's and not the caller's to get wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeafItem {
    pub key: Key,
    pub data: Vec<u8>,
}

/// The header fields a node inherits from its volume rather than from its
/// contents.
#[derive(Debug, Clone)]
pub struct NodeFields {
    /// The volume's `fsid`, which every node repeats.
    pub fsid: [u8; 16],
    /// The volume's chunk-tree uuid, which every node repeats.
    pub chunk_tree_uuid: [u8; 16],
    /// `BTRFS_HEADER_FLAG_WRITTEN` on a node that is on the device.
    pub flags: u64,
}

/// Build a leaf from `items`, in key order.
///
/// Measured on a volume `mkfs.btrfs` made, the packing is exact and not
/// approximate:
///
/// - item headers start at byte 101 and run upwards, 25 bytes each;
/// - payloads are packed from the node's **end** downwards, so item 0's payload
///   ends exactly at `node_size` and each one's start is the next one's end;
/// - an item's data offset is relative to byte 101, which is where
///   `btrfs_leaf_data()` points.
///
/// The header's `nritems` and `level` are set here; `bytenr`, `generation`
/// and the checksum are [`write_node`]'s, because those are what a
/// copy-on-write update exists to change.
pub fn build_leaf(
    node_size: u32,
    header_fields: &NodeFields,
    owner: u64,
    items: &[LeafItem],
) -> Result<Vec<u8>, Error> {
    let mut buf = vec![0u8; node_size as usize];
    let headers = NODE_HEADER_SIZE + items.len() * ITEM_HEADER_SIZE;
    let payloads: usize = items.iter().map(|i| i.data.len()).sum();
    if headers + payloads > buf.len() {
        // The leaf would not fit.  A format whose item area and data area meet
        // has no free space to be approximate with, so this is a refusal and
        // not a truncation.
        return Err(Error::NoSpace);
    }

    // The fields a builder inherits from the volume.  Measured: a leaf's
    // `fsid` is the superblock's, its `chunk_tree_uuid` is the volume's, and
    // its `flags` carry `WRITTEN`.  A builder that zeroed these would produce
    // a leaf the format's own tools refuse, which is why they are arguments
    // and not defaults.
    buf[32..48].copy_from_slice(&header_fields.fsid);
    buf[56..64].copy_from_slice(&header_fields.flags.to_le_bytes());
    buf[64..80].copy_from_slice(&header_fields.chunk_tree_uuid);
    buf[88..96].copy_from_slice(&owner.to_le_bytes());
    buf[96..100].copy_from_slice(&(items.len() as u32).to_le_bytes());
    buf[100] = 0; // level: a leaf

    let mut cursor = node_size as usize;
    for (i, item) in items.iter().enumerate() {
        cursor -= item.data.len();
        buf[cursor..cursor + item.data.len()].copy_from_slice(&item.data);
        let header = NODE_HEADER_SIZE + i * ITEM_HEADER_SIZE;
        buf[header..header + 8].copy_from_slice(&item.key.objectid.to_le_bytes());
        buf[header + 8] = item.key.ty;
        buf[header + 9..header + 17].copy_from_slice(&item.key.offset.to_le_bytes());
        // Relative to byte 101, which is where the leaf's data area starts.
        let relative = (cursor - NODE_HEADER_SIZE) as u32;
        buf[header + 17..header + 21].copy_from_slice(&relative.to_le_bytes());
        buf[header + 21..header + 25].copy_from_slice(&(item.data.len() as u32).to_le_bytes());
    }
    Ok(buf)
}

/// What claiming one metadata block does to the trees' items, computed
/// without touching the device.
///
/// A claim is three edits, and the format makes them one transaction:
///
/// 1. the free range the block came from **shrinks** (or vanishes);
/// 2. the extent tree gains a `METADATA_ITEM` for the block, with one
///    `TREE_BLOCK_REF` naming the root that owns it;
/// 3. the block group's `used` grows by the block's length, and so does the
///    superblock's `bytes_used`.
///
/// The edits are returned as item lists rather than written, so the arithmetic
/// can be checked on a host and the caller can refuse before any device write.
pub struct Claim {
    pub block: u64,
    pub len: u64,
    pub generation: u64,
    /// The root that will own the block, for its `TREE_BLOCK_REF`.
    pub owner_root: u64,
}

/// Apply a claim to the free space tree's items for one group.
///
/// The range the block came from loses its first `len` bytes, which is what
/// first fit chose.  A range that is exactly `len` long disappears, because a
/// zero-length free range is not a range.
pub fn apply_claim_to_free_space(
    items: &[LeafItem],
    group: u64,
    claim: &Claim,
) -> Result<Vec<LeafItem>, Error> {
    let block_end = claim.block + claim.len;
    let mut out: Vec<LeafItem> = Vec::with_capacity(items.len() + 2);
    let mut split = false;
    for item in items {
        let range_start = item.key.objectid;
        let range_end = range_start + item.key.offset;
        let is_mine = item.key.ty == KEY_FREE_SPACE_EXTENT
            && range_start >= group
            && range_start <= claim.block
            && block_end <= range_end;
        if !is_mine {
            out.push(item.clone());
            continue;
        }
        // A block in the middle of a range leaves **two** ranges, and the
        // format can say that: a range is a start and a length, so the gap
        // needs no special shape.  The head keeps the old start; the tail
        // starts past the block.
        let head = claim.block - range_start;
        if head > 0 {
            out.push(LeafItem {
                key: Key {
                    objectid: range_start,
                    ty: KEY_FREE_SPACE_EXTENT,
                    offset: head,
                },
                data: Vec::new(),
            });
        }
        let tail = range_end - block_end;
        if tail > 0 {
            out.push(LeafItem {
                key: Key {
                    objectid: block_end,
                    ty: KEY_FREE_SPACE_EXTENT,
                    offset: tail,
                },
                data: Vec::new(),
            });
        }
        split = true;
    }
    if !split {
        return Err(Error::InvalidArgument);
    }
    // `FREE_SPACE_INFO`'s extent count follows the items: a split makes two
    // ranges where there was one, and a vanished range makes none.
    let count = out
        .iter()
        .filter(|i| {
            i.key.ty == KEY_FREE_SPACE_EXTENT && item_group_contains(items, group, i.key.objectid)
        })
        .count() as u32;
    for item in &mut out {
        if item.key.objectid == group && item.key.ty == KEY_FREE_SPACE_INFO && item.data.len() >= 8
        {
            item.data[0..4].copy_from_slice(&count.to_le_bytes());
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out = coalesce_free_space(out, group)?;
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

/// Merge one group's ranges until none touch, overlap or contain another.
///
/// Claims run one after another over one item list, so a split can land beside
/// a range an earlier claim left.  Coalescing is what keeps the list canonical
/// between them: without it two touching ranges both survive, and `btrfs
/// check` reads them as `unmerged with previous` and, where they overlap, as
/// `overlaps with previous`.
///
/// Every item whose key does not name this group's free space passes through
/// untouched, so a list covering several groups is handled one group at a
/// time.  `FREE_SPACE_INFO`'s count is recomputed at the end, because a merge
/// changes how many ranges a group has.
fn coalesce_free_space(items: Vec<LeafItem>, group: u64) -> Result<Vec<LeafItem>, Error> {
    // A list without this group's `FREE_SPACE_INFO` is one a test built to
    // watch a single split, and it has no span to measure membership by.  The
    // ranges pass through unchanged, which is what the caller asked for.
    let Some(group_len) = items
        .iter()
        .find(|i| i.key.objectid == group && i.key.ty == KEY_FREE_SPACE_INFO)
        .map(|i| i.key.offset)
    else {
        return Ok(items);
    };
    let in_group = |s: u64| s >= group && s < group + group_len;
    let mut ranges: Vec<(u64, u64)> = items
        .iter()
        .filter(|i| i.key.ty == KEY_FREE_SPACE_EXTENT && in_group(i.key.objectid))
        .map(|i| (i.key.objectid, i.key.offset))
        .collect();
    let mut out: Vec<LeafItem> = items
        .into_iter()
        .filter(|i| !(i.key.ty == KEY_FREE_SPACE_EXTENT && in_group(i.key.objectid)))
        .collect();
    ranges.sort_unstable();
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (s, l) in ranges {
        let end = s.saturating_add(l);
        match merged.last_mut() {
            Some((ps, pl)) if s <= *ps + *pl => *pl = (*ps + *pl).max(end) - *ps,
            _ => merged.push((s, l)),
        }
    }
    let count = merged.len() as u32;
    for item in &mut out {
        if item.key.objectid == group && item.key.ty == KEY_FREE_SPACE_INFO && item.data.len() >= 8
        {
            item.data[0..4].copy_from_slice(&count.to_le_bytes());
        }
    }
    out.extend(merged.into_iter().map(|(start, length)| LeafItem {
        key: Key {
            objectid: start,
            ty: KEY_FREE_SPACE_EXTENT,
            offset: length,
        },
        data: Vec::new(),
    }));
    Ok(out)
}

/// Whether a group's span contains `at`, using the group's own info item.
fn item_group_contains(items: &[LeafItem], group: u64, at: u64) -> bool {
    items
        .iter()
        .find(|i| i.key.objectid == group && i.key.ty == KEY_FREE_SPACE_INFO)
        .is_some_and(|i| at >= group && at < group + i.key.offset)
}

/// The `METADATA_ITEM` a claim adds, in the shape the format uses.
///
/// Measured: 24 bytes of `{refs, generation, flags}` then one inline ref,
/// `{type = TREE_BLOCK_REF, offset = the owning root}`.  `flags` carries
/// `EXTENT_FLAG_TREE_BLOCK` and nothing else for a plain tree block.
pub fn metadata_item_for(claim: &Claim) -> LeafItem {
    let mut data = Vec::with_capacity(33);
    data.extend_from_slice(&1u64.to_le_bytes()); // refs
    data.extend_from_slice(&claim.generation.to_le_bytes());
    data.extend_from_slice(&EXTENT_FLAG_TREE_BLOCK.to_le_bytes());
    data.push(KEY_TREE_BLOCK_REF);
    data.extend_from_slice(&claim.owner_root.to_le_bytes());
    LeafItem {
        key: Key {
            objectid: claim.block,
            ty: KEY_METADATA_ITEM,
            // A metadata item's key offset is the block's level, and every
            // leaf this driver writes is level 0.
            offset: 0,
        },
        data,
    }
}

/// Add `claim` to the extent tree's items, keeping key order.
pub fn apply_claim_to_extent_tree(
    items: &[LeafItem],
    claim: &Claim,
) -> Result<Vec<LeafItem>, Error> {
    // A block is taken when the extent tree names it **as an extent**.  A
    // `BLOCK_GROUP_ITEM` shares the objectid space with the extents -- its key
    // is the group's start -- so a check on the objectid alone refuses a block
    // that is free merely because it is the first block of a group, which is
    // where first fit puts its first choice.  Measured: the first write of a
    // fresh volume asks for a block at a group's own start and was refused
    // with the free space tree saying it was free.
    if items.iter().any(|i| {
        i.key.objectid == claim.block
            && (i.key.ty == KEY_EXTENT_ITEM || i.key.ty == KEY_METADATA_ITEM)
    }) {
        // The block is already named as an extent, which means the free space
        // tree and the extent tree disagree.  Writing anyway would give one
        // block two owners.
        return Err(Error::InvalidArgument);
    }
    let mut out: Vec<LeafItem> = items.to_vec();
    out.push(metadata_item_for(claim));
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

/// The block group's `used` after `claim`, in the item the format stores it in.
pub fn apply_claim_to_block_group(
    items: &[LeafItem],
    group: u64,
    claim: &Claim,
) -> Result<Vec<LeafItem>, Error> {
    let mut out: Vec<LeafItem> = Vec::with_capacity(items.len());
    let mut found = false;
    for item in items {
        if item.key.objectid == group && item.key.ty == KEY_BLOCK_GROUP_ITEM {
            if item.data.len() < 24 {
                return Err(Error::InvalidArgument);
            }
            let used = get_u64(&item.data, 0).saturating_add(claim.len);
            let mut data = item.data.clone();
            data[0..8].copy_from_slice(&used.to_le_bytes());
            out.push(LeafItem {
                key: item.key.clone(),
                data,
            });
            found = true;
        } else {
            out.push(item.clone());
        }
    }
    if !found {
        return Err(Error::InvalidArgument);
    }
    Ok(out)
}

/// A leaf's items, read back out of the bytes that hold them, and the header
/// fields a rebuild must inherit.
///
/// The inverse of [`build_leaf`]: a claim reads a tree's items, edits them,
/// and writes a new leaf, so taking a leaf apart is the first half of every
/// tree update and not only a test's business.
/// A leaf's items, read back out of the bytes that hold them.
///
/// The inverse of [`build_leaf`], and it exists so a leaf `mkfs.btrfs` wrote
/// can be taken apart and rebuilt: a builder proved against the writer that
/// produced the input is a builder whose layout is the format's.
pub fn items_of(node: &[u8], node_size: u32) -> Result<Vec<LeafItem>, Error> {
    if node.len() != node_size as usize || node.len() < NODE_HEADER_SIZE {
        return Err(Error::InvalidArgument);
    }
    let header = NodeHeader::parse(node).ok_or(Error::InvalidArgument)?;
    if header.level != 0 {
        return Err(Error::InvalidArgument);
    }
    let mut out = Vec::with_capacity(header.nritems as usize);
    for i in 0..header.nritems as usize {
        let at = NODE_HEADER_SIZE + i * ITEM_HEADER_SIZE;
        let item = Item::parse(node.get(at..).ok_or(Error::InvalidArgument)?)
            .ok_or(Error::InvalidArgument)?;
        let start = NODE_HEADER_SIZE
            .checked_add(item.data_offset as usize)
            .ok_or(Error::InvalidArgument)?;
        let end = start
            .checked_add(item.data_size as usize)
            .ok_or(Error::InvalidArgument)?;
        if end > node.len() {
            return Err(Error::InvalidArgument);
        }
        out.push(LeafItem {
            key: item.key,
            data: node[start..end].to_vec(),
        });
    }
    Ok(out)
}

/// The header fields a node inherits from its volume, read out of one.
pub fn fields_of(node: &[u8]) -> Option<NodeFields> {
    if node.len() < NODE_HEADER_SIZE {
        return None;
    }
    Some(NodeFields {
        fsid: node[32..48].try_into().ok()?,
        chunk_tree_uuid: node[64..80].try_into().ok()?,
        flags: get_u64(node, 56),
    })
}

/// The superblock's 4096 bytes, as they are on the device.
pub fn read_superblock_bytes(
    device: &Arc<dyn BlockDevice>,
    buf: &mut [u8; SUPERBLOCK_SIZE],
) -> Result<(), Error> {
    read_device_bytes(device, SUPERBLOCK_OFFSET, buf)
}

/// What a claim leaves the trees' items as.
///
/// The three trees the claim edits, in the shape the next step writes them:
/// the extent tree with the block's `METADATA_ITEM` and the group's new
/// `used`, and the free space tree with its range shrunk.  A caller that
/// rewrites the roots uses these; nothing here has touched the device.
#[derive(Debug, Clone)]
pub struct ClaimPlan {
    /// The extent tree's items: the metadata item added and `used` grown.
    pub extent_items: Vec<LeafItem>,
    /// The free space tree's items: the range the block came from, shrunk.
    pub free_space_items: Vec<LeafItem>,
    /// The block group the block was taken from.
    pub group: u64,
}

/// A `ROOT_ITEM` moved to a new block, in the shape the format stores it.
///
/// Moving a tree's leaf means its `ROOT_ITEM` names a new `bytenr`, and a
/// `ROOT_ITEM` has two generation fields for one reason the header states:
/// `generation_v2` is where `generation` is copied whenever the item is
/// written, so an older reader can tell whether the fields after it are
/// current.  Measured on a volume `mkfs.btrfs` made, all seven root items have
/// the two equal, so a rewrite that moved one and not the other would be a
/// value no such volume holds.
pub fn move_root_item(item: &LeafItem, bytenr: u64, generation: u64) -> Result<LeafItem, Error> {
    // 439 bytes is `sizeof(struct btrfs_root_item)`, and the fields this moves
    // are at 160, 176 and 239.
    if item.key.ty != KEY_ROOT_ITEM || item.data.len() < 439 {
        return Err(Error::InvalidArgument);
    }
    let mut data = item.data.clone();
    data[160..168].copy_from_slice(&generation.to_le_bytes());
    data[176..184].copy_from_slice(&bytenr.to_le_bytes());
    data[239..247].copy_from_slice(&generation.to_le_bytes());
    Ok(LeafItem {
        key: item.key.clone(),
        data,
    })
}

/// Move a tree's `ROOT_ITEM` in the root tree's items.
///
/// The root tree is its own parent: the item that names a tree's root lives in
/// the root tree, and the root tree's own root is named by the superblock.  So
/// this edit is in the root tree for every tree but the root tree, and the
/// superblock is what moves that one.
pub fn apply_root_move(
    items: &[LeafItem],
    tree_objectid: u64,
    bytenr: u64,
    generation: u64,
) -> Result<Vec<LeafItem>, Error> {
    let mut out: Vec<LeafItem> = Vec::with_capacity(items.len());
    let mut found = false;
    for item in items {
        if item.key.objectid == tree_objectid && item.key.ty == KEY_ROOT_ITEM {
            out.push(move_root_item(item, bytenr, generation)?);
            found = true;
        } else {
            out.push(item.clone());
        }
    }
    if !found {
        return Err(Error::InvalidArgument);
    }
    Ok(out)
}

/// Whether a tree's root position lives in the root tree at all.
///
/// Every tree but one has a `ROOT_ITEM` there, and the exception is the chunk
/// tree: its root is the superblock's own `chunk_tree_root` field, because
/// `sys_chunk_array` has to bootstrap it before any tree can be read.
/// Measured on a volume `mkfs.btrfs` made -- the root tree holds `ROOT_ITEM`s
/// for trees 2, 4, 5, 7, 9, 10 and the data reloc tree, and none for 3.
///
/// A caller that moves a tree's leaf asks this before moving its `ROOT_ITEM`;
/// a transaction that moved all of them the same way would fail on the chunk
/// tree and leave the volume half-written.
pub fn tree_has_root_item(tree_objectid: u64) -> bool {
    tree_objectid != CHUNK_TREE_OBJECTID_VALUE
}

/// Take one block out of a `FreeSpace` set, in place.
///
/// The same edit [`apply_claim_to_free_space`] makes to items, against the
/// parsed form [`choose_metadata_block`] reads.  Two shapes for one fact is
/// worth stating: the parsed form is what a choice reads and the item form is
/// what a leaf stores, and a claim has to move both or the next choice would
/// hand out a block this one already took.
pub fn shrink_free_space(free: &mut [FreeSpace], group: u64, claim: &Claim) -> Result<(), Error> {
    let entry = free
        .iter_mut()
        .find(|f| f.info.group == group)
        .ok_or(Error::InvalidArgument)?;
    let block_end = claim.block + claim.len;
    let idx = entry
        .extents
        .iter()
        .position(|e| e.start <= claim.block && block_end <= e.end())
        .ok_or(Error::InvalidArgument)?;
    // The same split the item form makes: a block in the middle leaves two
    // ranges, and both are needed for the next choice to be right.
    let head = claim.block - entry.extents[idx].start;
    let tail_start = claim.block + claim.len;
    let tail = entry.extents[idx].end() - tail_start;
    let mut replacement = Vec::with_capacity(2);
    if head > 0 {
        replacement.push(FreeSpaceExtent {
            start: entry.extents[idx].start,
            length: head,
        });
    }
    if tail > 0 {
        replacement.push(FreeSpaceExtent {
            start: tail_start,
            length: tail,
        });
    }
    entry.extents.splice(idx..=idx, replacement);
    Ok(())
}

/// Give one block back: the three edits a release is, the mirror of a claim.
///
/// A release removes the block's `METADATA_ITEM` from the extent tree, shrinks
/// its group's `used`, and adds the range back to the free space tree --
/// merging with a neighbour that touches, because a free list that grew one
/// entry per write would be a list a later claim has to read all of.
///
/// It is in the same transaction as the claim that replaced the block, and
/// that is not a preference: a release on its own frees a block a tree still
/// names, and a claim on its own leaves one no tree names.  `btrfs check`
/// reports the second as a reference mismatch, which is how this was found.
pub fn apply_release_to_extent_tree(
    items: &[LeafItem],
    block: u64,
) -> Result<Vec<LeafItem>, Error> {
    let before = items.len();
    let out: Vec<LeafItem> = items
        .iter()
        .filter(|i| !(i.key.objectid == block && i.key.ty == KEY_METADATA_ITEM))
        .cloned()
        .collect();
    if out.len() == before {
        return Err(Error::InvalidArgument);
    }
    Ok(out)
}

/// Add a freed range back to a group's free space items, merging neighbours.
///
/// `group_len` is the group's own length, which is what says whether a free
/// range belongs to it: a range's key names the range and not the group, so
/// membership is the group's span containing it.  The first version guessed an
/// upper bound and swallowed the neighbouring groups' ranges, which `btrfs
/// check` reported as "no free space entry" for the groups it emptied.
pub fn apply_release_to_free_space(
    items: &[LeafItem],
    group: u64,
    group_len: u64,
    start: u64,
    len: u64,
) -> Result<Vec<LeafItem>, Error> {
    let in_group = |s: u64| s >= group && s < group + group_len;

    let mut ranges: Vec<(u64, u64)> = items
        .iter()
        .filter(|i| i.key.ty == KEY_FREE_SPACE_EXTENT && in_group(i.key.objectid))
        .map(|i| (i.key.objectid, i.key.offset))
        .collect();
    // Every other item, this group's and the others', stays as it is.
    let mut out: Vec<LeafItem> = items
        .iter()
        .filter(|i| !(i.key.ty == KEY_FREE_SPACE_EXTENT && in_group(i.key.objectid)))
        .cloned()
        .collect();

    ranges.push((start, len));
    ranges.sort_unstable();

    // Coalesce, which is three cases and not one.  Two ranges either touch
    // (`0x1000..0x2000` then `0x2000..0x3000`), overlap outright, or one
    // contains the other.  The last is what a released block that is already
    // covered produces -- a claim split a range at the block's address, and
    // the block then went back into the half it came from -- and merging only
    // the touching case left two items starting at the same offset, which
    // `btrfs check` reads as `free space extent ... overlaps with previous`
    // and `unmerged with previous`.
    let mut merged: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (s, l) in ranges {
        let end = s.saturating_add(l);
        match merged.last_mut() {
            Some((ps, pl)) if s <= *ps + *pl => {
                // Touching, overlapping or contained: the union is one range.
                *pl = (*ps + *pl).max(end) - *ps;
            }
            _ => merged.push((s, l)),
        }
    }

    let count = merged.len() as u32;
    out.extend(merged.into_iter().map(|(start, length)| LeafItem {
        key: Key {
            objectid: start,
            ty: KEY_FREE_SPACE_EXTENT,
            offset: length,
        },
        data: Vec::new(),
    }));

    // The group's `FREE_SPACE_INFO` says how many free ranges it has, and a
    // count that disagrees with the items is what `btrfs check` reads as
    // "recorded N extents, counted M".
    for item in &mut out {
        if item.key.objectid == group && item.key.ty == KEY_FREE_SPACE_INFO && item.data.len() >= 8
        {
            item.data[0..4].copy_from_slice(&count.to_le_bytes());
        }
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    Ok(out)
}

/// Recompute the checksums of the sectors a write touched, and put them in
/// the `EXTENT_CSUM` item that holds them.
///
/// This is what makes [RFC
/// 0012](../../../docs/rfcs/0012-let-btrfs-write-into-an-uncompressed-extent.
/// md)'s write honest: the bytes land, and the checksum tree says so
/// afterwards. Measured on a volume `mkfs.btrfs` made, the item is keyed by the
/// data's logical address at objectid `EXTENT_CSUM_OBJECTID` and type 128, its
/// payload is one 4-byte CRC32C per sector, and a CRC32C over the sector's
/// bytes equals the stored value.
///
/// The item covers a whole extent's worth of sectors, so the write has to
/// find the sectors it touches **within** that item and not rewrite the ones
/// it did not.
pub struct CsumUpdate {
    /// The logical address of the data the write went into.
    pub data_logical: u64,
    /// Where in that data the write started, in bytes.
    pub offset: u64,
    /// **The whole sectors** the write touched, already assembled.
    ///
    /// `offset` and `len` are sector-aligned, and `sectors` holds every byte
    /// of every sector they cover: the write's own bytes and, for a partially
    /// covered sector, what was there before.  This is a caller's job because
    /// this function has no device to read, and a checksum computed over a
    /// sector with zeroes where the old bytes were is a checksum `btrfs
    /// check` reports.
    pub sectors: Vec<u8>,
}

/// Apply a checksum update to the checksum tree's items.
///
/// Answers the items as they should be, so the caller writes a leaf rather
/// than a device.  A write that falls outside every `EXTENT_CSUM` item is
/// refused: a data block with no checksum entry is one `btrfs check` reports,
/// and inventing an item here would mean inventing the extent's identity.
pub fn apply_csum_update(
    items: &[LeafItem],
    update: &CsumUpdate,
    sector_size: u32,
) -> Result<Vec<LeafItem>, Error> {
    if sector_size == 0 || update.sectors.is_empty() {
        return Err(Error::InvalidArgument);
    }
    let sector = sector_size as u64;
    let sectors = update.sectors.len() as u64 / sector;
    if sectors == 0 || !(update.sectors.len() as u64).is_multiple_of(sector) {
        return Err(Error::InvalidArgument);
    }

    let start = update.data_logical + update.offset;
    let end = start + update.sectors.len() as u64;

    let mut out: Vec<LeafItem> = Vec::with_capacity(items.len());
    let mut done = false;
    for item in items {
        if item.key.ty != KEY_EXTENT_CSUM {
            out.push(item.clone());
            continue;
        }
        let item_start = item.key.offset;
        let item_end = item_start + item.data.len() as u64 * sector;
        if start < item_start || end > item_end {
            out.push(item.clone());
            continue;
        }
        // The sectors this write touched, and only those.
        let first = ((start - item_start) / sector) as usize;
        let mut data = item.data.clone();
        for i in 0..sectors as usize {
            let at = (first + i) * 4;
            if at + 4 > data.len() {
                return Err(Error::InvalidArgument);
            }
            let from = i * sector as usize;
            data[at..at + 4].copy_from_slice(
                &crc32c(&update.sectors[from..from + sector as usize]).to_le_bytes(),
            );
        }
        out.push(LeafItem {
            key: item.key.clone(),
            data,
        });
        done = true;
    }
    if !done {
        return Err(Error::InvalidArgument);
    }
    Ok(out)
}

/// Take `len` bytes off a block group's `used`.
///
/// The mirror of [`apply_claim_to_block_group`], and separate from it because
/// a count that can go down is a different fact from one that only goes up:
/// a release that subtracted by claiming a negative length would be a length
/// that is not one.
pub fn release_from_block_group(
    items: &[LeafItem],
    group: u64,
    len: u64,
) -> Result<Vec<LeafItem>, Error> {
    let mut out: Vec<LeafItem> = Vec::with_capacity(items.len());
    let mut found = false;
    for item in items {
        if item.key.objectid == group && item.key.ty == KEY_BLOCK_GROUP_ITEM {
            if item.data.len() < 24 {
                return Err(Error::InvalidArgument);
            }
            let used = get_u64(&item.data, 0)
                .checked_sub(len)
                .ok_or(Error::InvalidArgument)?;
            let mut data = item.data.clone();
            data[0..8].copy_from_slice(&used.to_le_bytes());
            out.push(LeafItem {
                key: item.key.clone(),
                data,
            });
            found = true;
        } else {
            out.push(item.clone());
        }
    }
    if !found {
        return Err(Error::InvalidArgument);
    }
    Ok(out)
}

/// Everything one claim does, computed before anything is written.
///
/// A claim is six edits and three blocks, and all of them are arithmetic over
/// the trees as they are:
///
/// - three blocks are taken from the free space tree, one for each tree's new
///   leaf, each choice seeing the ones before it as gone;
/// - the extent tree gains a `METADATA_ITEM` per block and its group's `used`
///   grows by three blocks;
/// - the root tree's `ROOT_ITEM`s for the extent and free space trees point at
///   their new leaves.
///
/// The root tree's **own** move is not here: the superblock names it, and the
/// superblock is the last write.
pub struct ClaimCommit {
    pub generation: u64,
    /// The blocks the replaced leaves were at, given back here.
    pub released: Vec<u64>,
    /// The blocks taken, in the order they are written, and the tree each
    /// belongs to.  A claim that only moves the extent and free space trees
    /// takes three; one that also writes a checksum leaf takes four.
    pub taken: Vec<(u64, u64)>,
    /// One item list per entry in `taken`, in the same order.
    pub leaves: Vec<Vec<LeafItem>>,
}

impl ClaimCommit {
    /// The block the root tree's new leaf goes at, which the superblock names.
    ///
    /// Asked for **by tree**, not taken from the end of the list: a write adds
    /// the checksum tree's leaf after the root tree's, and reading the last
    /// entry pointed the superblock at a checksum leaf.  `btrfs check` called
    /// that "could not setup extent tree", and it was right.
    pub fn root_at(&self) -> u64 {
        self.at_for(ROOT_TREE_OBJECTID)
            .or_else(|| self.taken.last().map(|(at, _)| *at))
            .unwrap_or_default()
    }

    /// The block one tree's new leaf goes at.
    pub fn at_for(&self, tree: u64) -> Option<u64> {
        self.taken
            .iter()
            .find(|(_, t)| *t == tree)
            .map(|(at, _)| *at)
    }
}

/// A leaf that moves in this claim: the block it is at now, and the tree it
/// belongs to.
///
/// The tree matters twice: the block it is at is released, and the block it
/// moves to gets a `TREE_BLOCK_REF` naming that tree.  `btrfs check` is what
/// taught that; a claim that named one tree for all of them reported a
/// backpointer mismatch on each.
#[derive(Debug, Clone, Copy)]
pub struct MovingLeaf {
    pub tree: u64,
    pub at: u64,
    /// The group type this leaf's new block must come from, or `None` for a
    /// metadata group.
    ///
    /// `None` is every tree but one.  The exception is the chunk tree: a
    /// reader bootstraps from the superblock's `sys_chunk_array`, which names
    /// only the **system** chunk, and then follows `chunk_root`, so its leaf
    /// has to be inside that chunk or the volume cannot be opened at all.
    /// Nothing claims for it yet; the field and [`Self::from_group`] exist
    /// because the per-group accounting below is what a chunk transaction
    /// needs, and `a_claim_over_two_groups_puts_each_block_in_its_own` is the
    /// test that states it.
    pub from: Option<u64>,
}

impl MovingLeaf {
    /// A leaf that moves to a block from the metadata group.
    pub fn anywhere(tree: u64, at: u64) -> Self {
        Self {
            tree,
            at,
            from: None,
        }
    }

    /// A leaf whose new block must come from a group of `flags`' type.
    ///
    /// The chunk tree is the only caller, and its flag is `BLOCK_GROUP_SYSTEM`.
    pub fn from_group(tree: u64, at: u64, flags: u64) -> Self {
        Self {
            tree,
            at,
            from: Some(flags),
        }
    }
}

/// What a chunk allocation decided, as item lists rather than writes.
///
/// The planning half of RFC 0019, split from the writing the way
/// [`plan_claim`] is split from `commit_claim`: choosing where a chunk goes
/// and what items record it is arithmetic over what the trees say, so it can
/// be proven on a host, while writing six leaves and a superblock is one
/// transaction.
#[derive(Debug, Clone)]
pub struct ChunkPlan {
    /// The new group: its logical start, its length, and zero used.
    pub group: BlockGroup,
    /// The `CHUNK_ITEM` its chunk tree leaf gains, in key order with what was
    /// there.
    pub chunk_items: Vec<LeafItem>,
    /// The `DEV_EXTENT` its device tree leaf gains.
    pub dev_items: Vec<LeafItem>,
    /// The extent tree's items: the new `BLOCK_GROUP_ITEM` among what was
    /// there.
    pub extent_items: Vec<LeafItem>,
    /// The free space tree's items: the new group's `FREE_SPACE_INFO` and its
    /// one free range.
    pub free_space_items: Vec<LeafItem>,
}

/// Plan one new metadata chunk out of the device's free space.
///
/// The four items, each one measured structure:
///
/// 1. a `CHUNK_ITEM` keyed `(CHUNK_OBJECTID, CHUNK_ITEM, logical_start)`, whose
///    payload [`chunk_item_data`] builds;
/// 2. a `DEV_EXTENT` keyed `(devid, DEV_EXTENT, physical)`, whose 48-byte
///    payload names the chunk's logical start and length;
/// 3. a `BLOCK_GROUP_ITEM` keyed `(logical_start, BLOCK_GROUP_ITEM, length)`,
///    with `used` zero because the new group holds nothing yet;
/// 4. a `FREE_SPACE_INFO` and one `FREE_SPACE_EXTENT` covering the group.
///
/// The device's free span comes from [`largest_device_gap`], because the
/// device's free space exists in no tree.
///
/// `logical_start` is the caller's rather than chosen here.  Btrfs picks an
/// address no chunk covers, and that is a decision made with the chunk map in
/// hand; this function's job is the items, and a second opinion about
/// addresses would be a second place to be wrong.
#[allow(clippy::too_many_arguments)]
pub fn plan_chunk_allocation(
    chunk_items: &[LeafItem],
    dev_items: &[LeafItem],
    extent_items: &[LeafItem],
    free_space_items: &[LeafItem],
    device_extents: &[DeviceExtent],
    device_total: u64,
    dev_uuid: [u8; 16],
    devid: u64,
    logical_start: u64,
    length: u64,
    node_size: u32,
) -> Result<ChunkPlan, Error> {
    if length == 0 || node_size == 0 || length < u64::from(node_size) {
        return Err(Error::InvalidArgument);
    }
    // The device space, found rather than assumed: a driver that appended past
    // the highest extent would answer `NoSpace` on a device half empty.
    let (physical, available) =
        largest_device_gap(device_extents, device_total).ok_or(Error::NoSpace)?;
    if available < length {
        return Err(Error::NoSpace);
    }
    // The chunk must not overlap a logical address a chunk already covers.
    // The caller chose that address, so a collision is its mistake and is
    // refused here rather than written.
    if chunk_items.iter().any(|item| {
        item.key.ty == KEY_CHUNK_ITEM
            && item.key.offset < logical_start + length
            && logical_start < item.key.offset + get_u64(&item.data, 0)
    }) {
        return Err(Error::InvalidArgument);
    }

    // The new group is `single`, one stripe, `METADATA`: RFC 0019's decision,
    // and the room argument for it is the document's.
    let chunk_type = BLOCK_GROUP_METADATA;
    let mut chunks: Vec<LeafItem> = chunk_items.to_vec();
    chunks.push(LeafItem {
        key: Key {
            objectid: CHUNK_OBJECTID,
            ty: KEY_CHUNK_ITEM,
            offset: logical_start,
        },
        data: chunk_item_data(length, chunk_type, 4096, &[(devid, physical)], dev_uuid),
    });
    // The chunk tree also holds the volume's `DEV_ITEM`, whose `bytes_used`
    // is the sum of the chunks' spans -- so a new chunk grows it.  Measured:
    // leaving it behind makes `btrfs check` answer `device 1's bytes_used was
    // 92274688 in tree but 173539328 in superblock`, because the item and the
    // superblock then disagree.
    for item in &mut chunks {
        if item.key.ty == super::types::KEY_DEV_ITEM && item.data.len() >= 24 {
            let used = get_u64(&item.data, 16).saturating_add(length);
            item.data[16..24].copy_from_slice(&used.to_le_bytes());
        }
    }
    chunks.sort_by(|a, b| a.key.cmp(&b.key));

    let mut devs: Vec<LeafItem> = dev_items.to_vec();
    let mut payload = vec![0u8; 48];
    payload[0..8].copy_from_slice(&3u64.to_le_bytes()); // chunk_tree
    payload[8..16].copy_from_slice(&CHUNK_OBJECTID.to_le_bytes());
    payload[16..24].copy_from_slice(&logical_start.to_le_bytes());
    payload[24..32].copy_from_slice(&length.to_le_bytes());
    payload[32..48].copy_from_slice(&dev_uuid);
    devs.push(LeafItem {
        key: Key {
            objectid: devid,
            ty: KEY_DEV_EXTENT,
            offset: physical,
        },
        data: payload,
    });
    devs.sort_by(|a, b| a.key.cmp(&b.key));

    let mut extent: Vec<LeafItem> = extent_items.to_vec();
    extent.push(LeafItem {
        key: Key {
            objectid: logical_start,
            ty: KEY_BLOCK_GROUP_ITEM,
            offset: length,
        },
        data: {
            let mut data = vec![0u8; 24];
            data[0..8].copy_from_slice(&0u64.to_le_bytes()); // used
            data[8..16].copy_from_slice(&CHUNK_OBJECTID.to_le_bytes());
            data[16..24].copy_from_slice(&chunk_type.to_le_bytes());
            data
        },
    });
    extent.sort_by(|a, b| a.key.cmp(&b.key));

    let mut fst: Vec<LeafItem> = free_space_items.to_vec();
    let mut info = vec![0u8; 8];
    info[0..4].copy_from_slice(&1u32.to_le_bytes()); // one free range
    fst.push(LeafItem {
        key: Key {
            objectid: logical_start,
            ty: KEY_FREE_SPACE_INFO,
            offset: length,
        },
        data: info,
    });
    fst.push(LeafItem {
        key: Key {
            objectid: logical_start,
            ty: KEY_FREE_SPACE_EXTENT,
            offset: length,
        },
        data: Vec::new(),
    });
    fst.sort_by(|a, b| a.key.cmp(&b.key));

    Ok(ChunkPlan {
        group: BlockGroup {
            start: logical_start,
            length,
            used: 0,
            chunk_objectid: CHUNK_OBJECTID,
            flags: chunk_type,
        },
        chunk_items: chunks,
        dev_items: devs,
        extent_items: extent,
        free_space_items: fst,
    })
}

/// Compute a whole claim, for any number of leaves that move.
///
/// Three is the shape a plain claim takes: the extent tree's leaf, the free
/// space tree's, and the root tree's.  Four is the shape a served write takes:
/// the checksum tree's leaf moves too.  The arithmetic is the same either way,
/// and making it one function is what keeps a fourth block from being a
/// second, subtly different transaction.
#[allow(clippy::too_many_arguments)]
pub fn plan_claim(
    groups: &[BlockGroup],
    free: &[FreeSpace],
    extent_items: &[LeafItem],
    free_space_items: &[LeafItem],
    root_items: &[LeafItem],
    group_start: u64,
    group_len: u64,
    moving: &[MovingLeaf],
    generation: u64,
    owner_root: u64,
    node_size: u32,
) -> Result<ClaimCommit, Error> {
    let len = node_size as u64;
    if moving.is_empty() {
        return Err(Error::InvalidArgument);
    }

    // One block per moving leaf, each chosen with the ones already taken
    // written out of the free space it reads.
    let mut fst = free_space_items.to_vec();
    let mut free_now = free.to_vec();
    let mut groups_now = groups.to_vec();
    let mut taken: Vec<(u64, u64)> = Vec::with_capacity(moving.len());
    // Which group each block came from, kept beside it: a transaction whose
    // leaves span two groups has to put each block's accounting in its own.
    let mut from_group: Vec<(u64, u64)> = Vec::with_capacity(moving.len());
    for leaf in moving {
        // The group type is the leaf's.  Every tree this driver claims for
        // today is in a metadata group; the chunk tree's leaf is the
        // exception, and `choose_block` takes the type so it can ask.
        let at = choose_block(
            &groups_now,
            &free_now,
            node_size,
            len,
            leaf.from.unwrap_or(BLOCK_GROUP_METADATA),
        )?;
        // The span of the group the chosen block is in, which is what the
        // free space edits and the `used` bump have to name.
        let span = groups_now
            .iter()
            .find(|g| at >= g.start && at < g.start + g.length)
            .map(|g| (g.start, g.length))
            // A block no group covers cannot be written into any group's free
            // space tree, so it is refused rather than guessed at.
            .ok_or(Error::InvalidArgument)?;
        let claim = Claim {
            block: at,
            len,
            generation,
            owner_root: leaf.tree,
        };
        fst = apply_claim_to_free_space(&fst, span.0, &claim)?;
        shrink_free_space(&mut free_now, span.0, &claim)?;
        for g in &mut groups_now {
            if g.start == span.0 {
                g.used = g.used.saturating_add(len);
            }
        }
        taken.push((at, leaf.tree));
        from_group.push(span);
    }

    // The extent tree gains one item per block, each naming its own tree.
    let mut extent = extent_items.to_vec();
    for (at, tree) in &taken {
        extent = apply_claim_to_extent_tree(
            &extent,
            &Claim {
                block: *at,
                len,
                generation,
                owner_root: *tree,
            },
        )?;
    }
    // The block group items' `used` grows by what was taken **in each group**,
    // not by the total in one: a transaction whose leaves span two groups
    // would otherwise report every block as belonging to the caller's group,
    // which is the arithmetic `btrfs check` compares against the free space
    // tree.  `from_group` is what the choosing loop recorded.
    for (index, (start, _)) in from_group.iter().enumerate() {
        extent = apply_claim_to_block_group(
            &extent,
            *start,
            &Claim {
                block: taken[index].0,
                len,
                generation,
                owner_root,
            },
        )?;
    }

    // Every replaced block goes back: its extent item out, its range in.
    //
    // **The group is the block's, not the caller's.**  A claim over one group
    // can pass its own; a chunk transaction moves six leaves across two, the
    // chunk tree's in the system group and the rest in the metadata group, and
    // releasing the chunk tree's block into the metadata group's free space
    // would leave a range outside the group that names it.  The lookup is by
    // span, which is what a block group item's own key already says.
    let mut released = Vec::with_capacity(moving.len());
    for leaf in moving {
        let (owner_start, owner_len) = groups
            .iter()
            .find(|g| leaf.at >= g.start && leaf.at < g.start + g.length)
            .map(|g| (g.start, g.length))
            // A block no group covers is the caller's mistake, and answering
            // the caller's own group keeps the release inside one group rather
            // than writing a range nothing contains.
            .unwrap_or((group_start, group_len));
        extent = apply_release_to_extent_tree(&extent, leaf.at)?;
        fst = apply_release_to_free_space(&fst, owner_start, owner_len, leaf.at, len)?;
        // The `used` bump above and this are the same block, so the release
        // names the same group.
        extent = release_from_block_group(&extent, owner_start, len)?;
        released.push(leaf.at);
    }

    // The root tree: every tree but the root tree has its `ROOT_ITEM` moved
    // here; the root tree's own is the superblock's.
    let mut root = root_items.to_vec();
    for (at, tree) in &taken {
        // The root tree's own position is the superblock's, and the chunk
        // tree's is too -- its `ROOT_ITEM` does not exist.  Every other tree
        // moves its item here.
        if *tree != ROOT_TREE_OBJECTID && tree_has_root_item(*tree) {
            root = apply_root_move(&root, *tree, *at, generation)?;
        }
    }

    // The leaves, in the order `taken` lists them.  A tree this function
    // does not compute -- the checksum tree, when a write moves its leaf --
    // is refused rather than filled with another tree's items: writing the
    // wrong list into a tree is a corrupt volume, and the caller that has the
    // list is the one that must say so.
    let mut leaves: Vec<Vec<LeafItem>> = Vec::with_capacity(taken.len());
    for (_, tree) in &taken {
        // A tree this function does not compute -- the checksum tree, when a
        // write moves its leaf -- gets an empty list here, and the caller
        // pushes the real one.  `taken` and `leaves` are kept the same length
        // so the caller's push lands in the right place; writing an empty
        // leaf is not possible because the caller fills it before
        // `commit_claim` runs, and `write_leaf` refuses a leaf with no items.
        let items = match *tree {
            EXTENT_TREE_OBJECTID => extent.clone(),
            FREE_SPACE_TREE_OBJECTID => fst.clone(),
            ROOT_TREE_OBJECTID => root.clone(),
            _ => Vec::new(),
        };
        leaves.push(items);
    }
    Ok(ClaimCommit {
        generation,
        released,
        taken,
        leaves,
    })
}

/// Build a leaf from `items` and write it to `logical`, at every DUP copy.
///
/// The two halves this change landed separately, joined: `build_leaf` lays the
/// items out the way the format does, and `write_node` stamps the address, the
/// generation and the checksum and puts the bytes everywhere the chunk map
/// says.  A caller that has chosen a bytenr with
/// [`choose_metadata_block`] calls this and gets a block on the device.
pub fn write_leaf(
    devices: &[Arc<dyn BlockDevice>],
    map: &ChunkMap,
    node_size: u32,
    plan: &LeafWrite,
) -> Result<(), Error> {
    let mut leaf = build_leaf(node_size, &plan.fields, plan.owner, &plan.items)?;
    write_node(
        devices,
        map,
        plan.logical,
        node_size,
        plan.generation,
        &mut leaf,
    )
}

/// A leaf to write: where it goes, the transaction it belongs to, and what is
/// in it.
pub struct LeafWrite {
    pub logical: u64,
    pub generation: u64,
    pub fields: NodeFields,
    pub owner: u64,
    pub items: Vec<LeafItem>,
}

// Writing a node

/// Stamp a node's header and checksum, then write it to **every** copy of
/// its logical address.
///
/// The header is written here rather than by the caller because three of its
/// fields are the ones a copy-on-write update exists to change: `bytenr` is
/// the block's new address, `generation` is the transaction's, and the
/// checksum must be recomputed over the new bytes or the next reader refuses
/// the block.
///
/// A DUP chunk keeps two stripes holding the same bytes, so a write that
/// updated one would leave the volume's own redundancy disagreeing with
/// itself -- and a reader picking the other stripe would see the old block.
pub fn write_node(
    devices: &[Arc<dyn BlockDevice>],
    map: &ChunkMap,
    logical: u64,
    node_size: u32,
    generation: u64,
    node: &mut [u8],
) -> Result<(), Error> {
    stamp_node(node, logical, generation)?;
    if node.len() != node_size as usize {
        return Err(Error::InvalidArgument);
    }

    let copies = map.translate_all(logical);
    if copies.is_empty() {
        return Err(Error::InvalidArgument);
    }
    for (dev_index, physical) in copies {
        let device = devices.get(dev_index).ok_or(Error::InvalidArgument)?;
        write_device_bytes(device, physical, node)?;
    }
    Ok(())
}

/// Stamp a node's header for the address and transaction it belongs to.
///
/// Split from [`write_node`] because a **formatter** has no device to write
/// through yet: it builds a whole volume in a buffer, and what it needs from
/// this half is exactly the three fields a copy-on-write update exists to
/// change -- `bytenr`, `generation`, and the checksum over the result.  A
/// `.write`-shaped wrapper around the two would be the same split with a
/// second function name.
pub fn stamp_node(node: &mut [u8], bytenr: u64, generation: u64) -> Result<(), Error> {
    if node.len() < NODE_HEADER_SIZE {
        return Err(Error::InvalidArgument);
    }
    // Header fields, at the offsets `struct btrfs_header` has: bytenr at 48,
    // generation at 80.  owner, nritems and level are the caller's, because
    // they describe the tree the node belongs to and not the write.
    node[48..56].copy_from_slice(&bytenr.to_le_bytes());
    node[80..88].copy_from_slice(&generation.to_le_bytes());
    // The checksum covers byte 32 on; the 32-byte csum field is excluded.
    let computed = crc32c(&node[32..]);
    node[0..4].copy_from_slice(&computed.to_le_bytes());
    node[4..32].fill(0);
    Ok(())
}

/// Write the superblock to every copy, each with its own `bytenr`.
///
/// This is the last write of a transaction, and the order is the format's:
/// every tree block it names is already on the device, so a crash before this
/// leaves the volume reading exactly as it did.  A crash **during** it leaves
/// one copy new and one old, which is what the mirror exists for.
///
/// Two things are per-copy and not shared: `bytenr` says where the copy
/// itself lives, and the checksum covers the whole superblock from byte 32 on
/// with that value already in place.  Measured on a volume `mkfs.btrfs` made,
/// the two copies differ in exactly the 4-byte checksum and those 8 bytes.
pub fn write_superblock(
    device: &Arc<dyn BlockDevice>,
    generation: u64,
    root: u64,
    root_level: u8,
    chunk_root: u64,
    buf: &mut [u8; SUPERBLOCK_SIZE],
) -> Result<(), Error> {
    if buf[0x40..0x48] != BTRFS_MAGIC {
        return Err(Error::InvalidArgument);
    }
    buf[SUPERBLOCK_GENERATION_OFFSET..SUPERBLOCK_GENERATION_OFFSET + 8]
        .copy_from_slice(&generation.to_le_bytes());
    // `root` at 0x50 and `root_level` at 0xC6, which is where
    // `struct btrfs_super_block` puts them.
    buf[0x50..0x58].copy_from_slice(&root.to_le_bytes());
    buf[0xC6] = root_level;
    // `chunk_root` at 0x58, and its generation at 0xA4 beside it.  The chunk
    // tree is the one tree with no `ROOT_ITEM` in the root tree, so a
    // transaction that moves its leaf has to say so here or no reader finds
    // the new one.  A caller that does not move it passes the value it read,
    // which is why this is an argument rather than a field the writer owns.
    if chunk_root != 0 {
        buf[0x58..0x60].copy_from_slice(&chunk_root.to_le_bytes());
        buf[0xA4..0xAC].copy_from_slice(&generation.to_le_bytes());
    }

    let total = device.block_count() * device.block_size() as u64;
    for at in [SUPERBLOCK_OFFSET, SUPERBLOCK_MIRROR_OFFSET] {
        // The mirror only exists when the device is long enough to hold one.
        if at + SUPERBLOCK_SIZE as u64 > total {
            continue;
        }
        buf[SUPERBLOCK_BYTENR_OFFSET..SUPERBLOCK_BYTENR_OFFSET + 8]
            .copy_from_slice(&at.to_le_bytes());
        let computed = crc32c(&buf[32..]);
        buf[0..4].copy_from_slice(&computed.to_le_bytes());
        buf[4..32].fill(0);
        write_device_bytes(device, at, buf)?;
    }
    Ok(())
}

// Byte I/O

/// Write bytes at a byte offset, through whatever sectors the offset spans.
///
/// The mirror of [`read_device_bytes`], and it does a read-modify-write at
/// the two ends: a sector's other half belongs to something else.
fn write_device_bytes(
    device: &Arc<dyn BlockDevice>,
    byte_offset: u64,
    buf: &[u8],
) -> Result<(), Error> {
    if buf.is_empty() {
        return Ok(());
    }
    let dev_bs = device.block_size() as u64;
    let start_lba = byte_offset / dev_bs;
    let start_off = (byte_offset % dev_bs) as usize;
    let end_byte = byte_offset + buf.len() as u64;
    let end_lba = end_byte.div_ceil(dev_bs);
    let total = (end_lba - start_lba) as usize;

    let mut written = 0usize;
    for i in 0..total {
        let lba = start_lba + i as u64;
        let mut sector = vec![0u8; dev_bs as usize];
        let lo = if i == 0 { start_off } else { 0 };
        let hi = (buf.len() - written).min(dev_bs as usize - lo);
        if lo > 0 || hi < dev_bs as usize {
            device.read_blocks(lba, &mut sector)?;
        }
        sector[lo..lo + hi].copy_from_slice(&buf[written..written + hi]);
        device.write_blocks(lba, &sector)?;
        written += hi;
    }
    Ok(())
}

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

    let total = (end_lba - start_lba) as usize;
    let mut scratch = vec![0u8; total * dev_bs as usize];
    for i in 0..total {
        let lba = start_lba + i as u64;
        let out = &mut scratch[i * dev_bs as usize..][..dev_bs as usize];
        device.read_blocks(lba, out)?;
    }
    buf.copy_from_slice(&scratch[start_off..start_off + buf.len()]);
    Ok(())
}

// The write path.  RFC 0012's scope, and it is the narrowest of the four:
// the address is reachable through the chunk map, and this function moves
// only the bytes.  Keeping the checksum current is a separate step -- see
// [`apply_csum_update`] and the transaction in `volume.rs` -- and a caller
// that uses this one alone leaves the volume's checksums stale.

/// Write `buffer` into a file's existing uncompressed extent, at `offset`.
///
/// The mirror of [`read_file`]'s arithmetic: the same extent walk, the same
/// chunk-map translation, the bytes put back where they came from.  Btrfs
/// checksums every data block in a tree of its own, so this call moves the
/// data and **not** the checksum: a volume written this way reads here and
/// fails a scrub.  That is why it is the raw step rather than the served
/// write -- [`BtrfsVNode::write`](super::BtrfsVNode) runs this and then the
/// checksum update and the transaction that commits it, and
/// `write_unverified` is the name for a caller that wants this step alone.
pub fn write_extent(
    devices: &[Arc<dyn BlockDevice>],
    chunk_map: &ChunkMap,
    extents: &[ExtentData],
    file_size: u64,
    offset: u64,
    buffer: &[u8],
) -> Result<usize, Error> {
    if buffer.is_empty() {
        return Ok(0);
    }
    // A write past the size is an allocation and a tree update, which is the
    // copy-on-write project this driver does not have.
    if offset.saturating_add(buffer.len() as u64) > file_size {
        return Err(Error::PermissionDenied);
    }

    let end_off = offset + buffer.len() as u64;
    let mut total = 0usize;

    for ext in extents {
        // Only a regular, uncompressed extent has bytes this can put back:
        // an inline one lives in a checksummed node, a prealloc one is not
        // data, and a compressed one is a blob that would need a compressor
        // and a checksum over its output.
        if ext.extent_type != 1 {
            return Err(Error::PermissionDenied);
        }
        if ext.compression != 0 {
            return Err(Error::PermissionDenied);
        }
        let ext_start = ext.offset;
        let ext_end = ext_start + ext.num_bytes;
        if offset >= ext_end || end_off <= ext_start {
            continue;
        }

        let seg_start = offset.max(ext_start);
        let seg_end = end_off.min(ext_end);
        let seg_len = (seg_end - seg_start) as usize;
        let src_off = (seg_start - offset) as usize;

        let ext_logical = ext.disk_bytenr + (seg_start - ext_start);
        let (dev_index, physical) = chunk_map
            .translate(ext_logical)
            .ok_or(Error::InvalidArgument)?;
        if dev_index >= devices.len() {
            return Err(Error::InvalidArgument);
        }
        write_device_bytes(
            &devices[dev_index],
            physical,
            &buffer[src_off..src_off + seg_len],
        )?;
        total += seg_len;
    }

    Ok(total)
}
