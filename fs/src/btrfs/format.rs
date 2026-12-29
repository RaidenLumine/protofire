//! fs/src/btrfs/format.rs
//!
//! Building a Btrfs volume instead of reading one.
//!
//! ## Why a formatter exists here at all
//!
//! Every other way this driver has been used needs a volume somebody else
//! made: `mkfs.btrfs` on the host is the judge, and
//! `scripts/check-btrfs-image.sh` hands its output over.  A boot has no
//! `mkfs.btrfs`, and [`kernel/src/volume.rs`] states the rule that makes
//! shipping one in the tree wrong -- a volume in the tree is one nobody
//! rebuilt, and a format change finds the stale copy before the driver.  So a
//! boot that mounts Btrfs has to build the volume it mounts, the way the
//! PyroFS volume is built, and this module is that half.
//!
//! The formatter writes the volume a boot mounts (see `btrfs/mod.rs`).
//!
//! ## The shape it writes, and why this shape
//!
//! Measured on a volume `mkfs.btrfs --mixed` makes at 32 MiB, every tree this
//! driver reads is one leaf deep and the chunk tree holds two chunks.  The
//! formatter reproduces exactly that:
//!
//! - a **`SYSTEM` chunk** at 1 MiB holding the chunk tree, named in the
//!   superblock's `sys_chunk_array`, because
//!   [`ChunkMap::bootstrap`](super::fs::ChunkMap::bootstrap) cannot read
//!   anything until the array tells it where the chunk tree is;
//! - a **`DATA|METADATA|single` chunk** holding every other tree, which is what
//!   `--mixed` means: one chunk for both kinds, so a small volume has no empty
//!   data group for `btrfs check` to report;
//! - one **inline** extent for the file, so there is no data block and no
//!   checksum entry -- a write to it later is refused by the driver, which is
//!   the format's rule and not this module's;
//! - **no free space tree.**  Measured: a volume built with `-O
//!   ^free-space-tree` opens and reads through this driver and `btrfs check`
//!   accepts it.  The free space tree the allocator reads is the one thing a
//!   *write* needs and a *read* does not, so a mounted volume built here can be
//!   read and cannot be committed to.  That is stated in
//!   [`BtrfsVolume::format`](super::BtrfsVolume::format)'s own documentation
//!   rather than discovered later.
//!
//! ## What has to be exactly right
//!
//! Three things are checksummed or hashed in ways no other field is, and each
//! was measured rather than assumed:
//!
//! 1. a node's checksum is CRC32C over byte 32 on, which is what
//!    [`write_node`](super::fs::write_node) already does;
//! 2. a directory entry's key offset is the name's **CRC32C with seed `!1` and
//!    no final inversion**, a rule that appears nowhere else in the format --
//!    measured against the key `mkfs.btrfs` wrote for `greeting.txt`,
//!    `0x2d57a4f5`, which the seed-`!1` raw CRC reproduces and no standard
//!    CRC32C does;
//! 3. the superblock's `sys_chunk_array` is a bare `btrfs_disk_key` and
//!    `btrfs_chunk` with no item header around them, 97 bytes for one
//!    single-stripe system chunk.

use alloc::vec;
use alloc::vec::Vec;

use abi::Error;

use super::fs::LeafItem;
use super::fs::NodeFields;
use super::types::BLOCK_GROUP_DATA;
use super::types::BLOCK_GROUP_METADATA;
use super::types::BLOCK_GROUP_SYSTEM;
use super::types::BTRFS_MAGIC;
use super::types::EXTENT_CSUM_OBJECTID;
use super::types::EXTENT_FLAG_TREE_BLOCK;
use super::types::EXTENT_TREE_OBJECTID;
use super::types::FEATURE_COMPAT_RO_FREE_SPACE_TREE;
use super::types::FEATURE_COMPAT_RO_FREE_SPACE_TREE_VALID;
use super::types::FREE_SPACE_TREE_OBJECTID;
use super::types::FS_TREE_OBJECTID;
use super::types::KEY_BLOCK_GROUP_ITEM;
use super::types::KEY_CHUNK_ITEM;
use super::types::KEY_DEV_ITEM;
use super::types::KEY_DIR_ITEM;
use super::types::KEY_EXTENT_CSUM;
use super::types::KEY_EXTENT_DATA;
use super::types::KEY_EXTENT_ITEM;
use super::types::KEY_FREE_SPACE_EXTENT;
use super::types::KEY_FREE_SPACE_INFO;
use super::types::KEY_INODE_ITEM;
use super::types::KEY_METADATA_ITEM;
use super::types::KEY_ROOT_ITEM;
use super::types::KEY_TREE_BLOCK_REF;
use super::types::Key;
use super::types::NODE_FLAGS_WRITTEN_MIXED_BACKREF;
use super::types::ROOT_TREE_OBJECTID;
use super::types::SUPERBLOCK_MIRROR_OFFSET;
use super::types::SUPERBLOCK_OFFSET;
use super::types::SUPERBLOCK_SIZE;
use super::types::SUPERBLOCK_SYS_ARRAY_OFFSET;
use super::types::SUPERBLOCK_SYS_ARRAY_SIZE_OFFSET;

/// The volume's sector, which is also its node size on this shape.
const SECTOR_SIZE: u64 = 4096;

/// The chunk-tree owner every chunk and block group uses in its key.
///
/// `BTRFS_FIRST_CHUNK_TREE_OBJECTID`, measured as objectid 256 on a volume
/// `mkfs.btrfs` made.  It is a constant of the format rather than a volume's
/// choice, which is why it is not a field anywhere, and it lives in `types`
/// so the formatter and the runtime chunk writer agree by construction.
use super::types::CHUNK_OBJECTID;

/// The device tree's objectid, from `btrfs_tree.h`, defined once in `types`
/// so this file and the reader in `volume.rs` agree by construction.
use super::types::DEV_TREE_OBJECTID;
/// The uuid tree's objectid.
const UUID_TREE_OBJECTID: u64 = 9;
/// The data relocation tree's objectid, which is `-9`.
const DATA_RELOC_TREE_OBJECTID: u64 = u64::MAX - 8;

/// The inode the formatter's one file is given, measured on `mkfs.btrfs`.
const FILE_INO: u64 = 257;

/// `BTRFS_EXTENT_FLAG_DATA`, the flag an extent item for file data carries.
const EXTENT_FLAG_DATA: u64 = 1 << 0;

/// A regular file's mode: `S_IFREG | 0644`.
const FILE_MODE: u32 = 0o100644;
/// A directory's mode: `S_IFDIR | 0755`.
const DIR_MODE: u32 = 0o040755;

/// Where a formatter-built volume puts its chunks, in logical bytes.
///
/// One of each kind and no stripe of a second device: the measured 32 MiB
/// mixed volume uses 1 MiB for the system chunk and the rest for one mixed
/// chunk, and the formatter keeps those numbers so the two volumes a reader
/// will have seen agree.
const SYSTEM_CHUNK_START: u64 = 0x0010_0000;
const SYSTEM_CHUNK_LENGTH: u64 = 0x0002_0000;
const MIXED_CHUNK_START: u64 = 0x0012_0000;

/// The smallest volume this formatter will build, in bytes.
///
/// The system chunk, then the mixed chunk at least as long as it, plus one
/// node of slack for the last tree.  Nothing here needs 64 MiB: the
/// superblock's mirror is written only on a device long enough to hold it, and
/// a volume this short simply has one copy, which the format allows.
pub const MIN_VOLUME_BYTES: u64 = 0x0016_0000;

/// A tree the formatter writes, named by what the root tree calls it.
struct TreePlan {
    objectid: u64,
    owner: u64,
    root_dirid: u64,
    bytenr: u64,
    generation: u64,
    items: Vec<LeafItem>,
}

/// One file the formatter puts in the volume.
pub struct FormatFile<'a> {
    /// The path, which must be one component under the root: `/name`.
    pub path: &'a str,
    pub data: &'a [u8],
}

/// Fill `buf` with a filesystem holding exactly `files`.
///
/// The `buf` is the whole device, and its length decides the volume's size.
/// `fsid`, `chunk_uuid` and `dev_uuid` are arguments rather than random draws
/// because this crate is `no_std` and has no entropy source: a caller that has
/// one (a boot derives them from its own device) passes them in, and a test
/// passes constants.  Nothing here is secret; the uuids only have to be
/// consistent with each other and with what the volume's own items say.
///
/// Returns the number of bytes used, so a caller can report it without
/// walking the volume.
pub fn format_with(
    buf: &mut [u8],
    fsid: [u8; 16],
    chunk_uuid: [u8; 16],
    dev_uuid: [u8; 16],
    files: &[FormatFile<'_>],
) -> Result<u64, Error> {
    format_shape(buf, fsid, chunk_uuid, dev_uuid, files, false)
}

/// Fill `buf` with a filesystem holding `files` whose bytes are a **regular
/// extent**, with the checksum entry that names it and the free space tree
/// the allocator reads.
///
/// This is the shape a boot mounts.  The read-only
/// [`format_with`] is enough for a volume something reads; a volume something
/// writes needs a file whose extent a write can land in (an inline extent is
/// refused by the format's own rule), a checksum entry for its data, and the
/// free space tree that says where a new block can go.
pub fn format_writable(
    buf: &mut [u8],
    fsid: [u8; 16],
    chunk_uuid: [u8; 16],
    dev_uuid: [u8; 16],
    files: &[FormatFile<'_>],
) -> Result<u64, Error> {
    format_shape(buf, fsid, chunk_uuid, dev_uuid, files, true)
}

fn format_shape(
    buf: &mut [u8],
    fsid: [u8; 16],
    chunk_uuid: [u8; 16],
    dev_uuid: [u8; 16],
    files: &[FormatFile<'_>],
    writable: bool,
) -> Result<u64, Error> {
    let total = buf.len() as u64;
    if total < MIN_VOLUME_BYTES {
        return Err(Error::NoSpace);
    }
    if buf.len() < SUPERBLOCK_OFFSET as usize + SUPERBLOCK_SIZE {
        return Err(Error::NoSpace);
    }
    // A volume puts its chunks at fixed logical addresses, so the device has
    // to be long enough to hold the physical stripes they name.  One device
    // means one stripe per chunk, at the chunk's own address.
    let mixed_length = total - MIXED_CHUNK_START;
    if mixed_length < SYSTEM_CHUNK_LENGTH {
        return Err(Error::NoSpace);
    }

    // One directory entry, one file.  A path with a slash in it would need a
    // directory, and that is a tree shape this formatter does not write.
    if files.len() != 1 {
        return Err(Error::Unsupported);
    }
    let file = &files[0];
    let name = file.path.strip_prefix('/').ok_or(Error::InvalidArgument)?;
    if name.is_empty() || name.contains('/') {
        return Err(Error::Unsupported);
    }
    if name.len() > 255 {
        return Err(Error::InvalidArgument);
    }
    let name_hash = name_hash(name.as_bytes());

    // Every tree lives in the mixed chunk, laid out from its start by
    // `node_size`.  The chunk tree is the exception: it lives in the system
    // chunk, because the system chunk array is what makes it reachable.
    let node_size = 4096u32;
    // The writable shape gives the file a data extent after the trees; the
    // read-only one stores it inline and has none.
    let data_len = if writable { file.data.len() as u64 } else { 0 };
    let layout = Layout::new(node_size as u64, total, data_len, writable);
    let generation = 5u64;
    let fields = NodeFields {
        fsid,
        chunk_tree_uuid: chunk_uuid,
        flags: NODE_FLAGS_WRITTEN_MIXED_BACKREF,
    };

    // The trees, in dependency order.
    let chunk_tree = TreePlan {
        objectid: 3,
        owner: 3,
        root_dirid: 0,
        bytenr: SYSTEM_CHUNK_START,
        generation,
        items: chunk_tree_items(total, dev_uuid, fsid),
    };
    let extent_tree = TreePlan {
        objectid: EXTENT_TREE_OBJECTID,
        owner: EXTENT_TREE_OBJECTID,
        root_dirid: 0,
        bytenr: layout.extent,
        generation,
        items: extent_tree_items(&layout, generation, writable),
    };
    let dev_tree = TreePlan {
        objectid: DEV_TREE_OBJECTID,
        owner: DEV_TREE_OBJECTID,
        root_dirid: 0,
        bytenr: layout.dev,
        generation,
        items: dev_tree_items(total, chunk_uuid),
    };
    let csum_tree = TreePlan {
        objectid: 7,
        owner: 7,
        root_dirid: 0,
        bytenr: layout.csum,
        generation,
        items: csum_items(&layout, file.data),
    };
    let free_space_tree = TreePlan {
        objectid: FREE_SPACE_TREE_OBJECTID,
        owner: FREE_SPACE_TREE_OBJECTID,
        root_dirid: 0,
        bytenr: layout.free_space,
        generation,
        items: if writable {
            free_space_items(&layout)
        } else {
            Vec::new()
        },
    };
    let uuid_tree = TreePlan {
        objectid: UUID_TREE_OBJECTID,
        owner: UUID_TREE_OBJECTID,
        root_dirid: 0,
        bytenr: layout.uuid,
        generation,
        items: Vec::new(),
    };
    let data_reloc = TreePlan {
        objectid: DATA_RELOC_TREE_OBJECTID,
        owner: DATA_RELOC_TREE_OBJECTID,
        // Measured: the data relocation tree names inode 256 as its root
        // directory even though it is empty, and `btrfs check` reports
        // `root <id> root dir 0 not found` for a zero.
        root_dirid: 256,
        bytenr: layout.data_reloc,
        generation,
        // Measured: an empty data relocation tree still holds its root
        // directory inode and the `..` entry that names it, which is what
        // `root <id> root dir 256 not found` is about.
        items: vec![
            inode_item(256, DIR_MODE, 0, 4096, 1, generation),
            inode_ref(256, 256, b"..", 0),
        ],
    };
    let fs_tree = TreePlan {
        objectid: FS_TREE_OBJECTID,
        owner: FS_TREE_OBJECTID,
        root_dirid: 256,
        bytenr: layout.fs,
        generation,
        items: fs_tree_items(
            name.as_bytes(),
            name_hash,
            file.data,
            generation,
            if writable { Some(&layout) } else { None },
        ),
    };
    // The trees the root tree names.  The free space tree is one of them only
    // when the shape has it: a `ROOT_ITEM` for a tree nothing wrote is a root
    // `btrfs check` reports on.
    let mut others: Vec<&TreePlan> =
        vec![&extent_tree, &dev_tree, &csum_tree, &uuid_tree, &data_reloc];
    if writable {
        others.push(&free_space_tree);
    }
    let root_tree = TreePlan {
        objectid: ROOT_TREE_OBJECTID,
        owner: ROOT_TREE_OBJECTID,
        root_dirid: 0,
        bytenr: layout.root,
        generation,
        items: root_tree_items(&fs_tree, &others, generation),
    };

    // Write every leaf.  `write_node` stamps each one's address, generation
    // and checksum, so nothing here computes a checksum by hand.
    for plan in [
        &chunk_tree,
        &extent_tree,
        &dev_tree,
        &csum_tree,
        &uuid_tree,
        &data_reloc,
        &free_space_tree,
        &fs_tree,
        &root_tree,
    ] {
        // A tree the shape does not have is one with no items and no
        // address; writing it would be a leaf nothing names.
        if plan.items.is_empty() && plan.objectid == FREE_SPACE_TREE_OBJECTID && !writable {
            continue;
        }
        write_leaf_into(buf, &fields, plan)?;
    }

    // The file's data, when the shape has an extent for it.
    if layout.data_len > 0 {
        let at = layout.data as usize;
        let end = at + layout.data_len as usize;
        if end > buf.len() {
            return Err(Error::NoSpace);
        }
        buf[at..at + file.data.len()].copy_from_slice(file.data);
    }

    // The superblock, last.  Its `sys_chunk_array` has to name the system
    // chunk before anything can find the chunk tree, and its root tree fields
    // have to name the root tree the loop above wrote.
    write_superblock_into(
        buf,
        total,
        &fields,
        &SuperblockPlan {
            generation,
            root_tree_root: root_tree.bytenr,
            chunk_tree_root: chunk_tree.bytenr,
            bytes_used: layout.volume_used,
            device_allocated: SYSTEM_CHUNK_LENGTH + layout.mixed_length,
            compat_ro: if writable {
                FEATURE_COMPAT_RO_FREE_SPACE_TREE | FEATURE_COMPAT_RO_FREE_SPACE_TREE_VALID
            } else {
                0
            },
            dev_uuid,
        },
    )?;

    // The volume's bytes, which is what the superblock says and the only
    // number a caller can check without walking the trees: the mixed chunk's
    // seven nodes plus the system chunk's one.
    Ok(layout.volume_used)
}

/// One component's name, as the directory item's key offset.
///
/// `btrfs_name_hash`, which is CRC32C seeded with `!1` and **not** inverted at
/// the end.  Measured against `mkfs.btrfs`: `greeting.txt` is offset
/// `0x2d57a4f5`, which this reproduces and which no standard CRC32C gives.
fn name_hash(name: &[u8]) -> u64 {
    crc32c_raw(!1u32, name) as u64
}

/// CRC32C with an arbitrary seed and no final inversion.
///
/// [`crypto::crc32c`] seeds with `!0` and inverts; this is the variant Btrfs
/// uses for a directory entry's name and nowhere else, and it is small enough
/// that a second exported function would be a second thing to keep in step.
fn crc32c_raw(seed: u32, data: &[u8]) -> u32 {
    // The table is `crypto`'s; a raw seeded run over it is five lines, and
    // duplicating the polynomial is what a copy of the table would be.
    let mut crc = seed;
    for &byte in data {
        crc = crypto::crc32c_table_entry((crc & 0xFF) as u8 ^ byte) ^ (crc >> 8);
    }
    crc
}

/// Where every tree goes inside the mixed chunk.
struct Layout {
    extent: u64,
    dev: u64,
    csum: u64,
    uuid: u64,
    data_reloc: u64,
    free_space: u64,
    fs: u64,
    root: u64,
    /// Where the file's data extent goes, when the shape has one.
    data: u64,
    /// Its length in bytes, rounded up to a sector; zero for the read-only
    /// shape.
    data_len: u64,
    /// How many bytes of the mixed chunk the trees in it occupy.  The chunk
    /// tree is the system chunk's and is not part of this.
    used: u64,
    /// How many bytes of the **volume** every tree occupies, which is what the
    /// superblock and the device item report: the mixed chunk's trees plus the
    /// system chunk's.
    volume_used: u64,
    /// The mixed chunk's length, which is its block group's key offset.
    mixed_length: u64,
}

impl Layout {
    /// Lay the trees out, and the data extent after them when `data_len` is
    /// non-zero.
    ///
    /// `with_free_space` adds a leaf for the free space tree.  The read-only
    /// shape has no such tree and no slot for one: measured, a volume this
    /// shape builds uses eight 4 KiB nodes, and a ninth would be a block
    /// nothing names.
    fn new(node_size: u64, total: u64, data_len: u64, with_free_space: bool) -> Self {
        // The chunk tree is in the system chunk; everything else follows in
        // the mixed chunk, one node each.
        let mut next = MIXED_CHUNK_START;
        let mut take = || {
            let at = next;
            next += node_size;
            at
        };
        let extent = take();
        let dev = take();
        let csum = take();
        let uuid = take();
        let data_reloc = take();
        // No free space tree in the read-only shape, so no leaf is reserved
        // for one and the next tree follows directly; the address recorded is
        // the one the next tree will take, which nothing reads then.
        let free_space = if with_free_space { take() } else { data_reloc };
        let fs = take();
        let root = take();
        // A data extent is a sector-aligned run after the last tree.  With
        // no data it is zero and nothing names it.
        let data = next;
        let data_len = data_len.div_ceil(SECTOR_SIZE) * SECTOR_SIZE;
        // The data extent is a sector-aligned run after the last tree; with no
        // data it is zero long and nothing names it.
        next += data_len;
        let used = next - MIXED_CHUNK_START;
        Self {
            extent,
            dev,
            csum,
            uuid,
            data_reloc,
            free_space,
            fs,
            root,
            data,
            data_len,
            used,
            volume_used: used + node_size,
            mixed_length: total - MIXED_CHUNK_START,
        }
    }
}

/// The superblock fields this formatter decides.
struct SuperblockPlan {
    generation: u64,
    root_tree_root: u64,
    chunk_tree_root: u64,
    /// The trees' bytes, which is the superblock's `bytes_used`.  Measured
    /// 32768 on a volume whose device item says 7536640: the two are different
    /// quantities and a superblock carrying the device's number is what
    /// `btrfs check` warns about.
    bytes_used: u64,
    /// The bytes the device's chunks cover, which is the device item's.
    device_allocated: u64,
    /// `compat_ro_flags`: 0 for the read-only shape, and the two free space
    /// tree bits for the writable one.
    compat_ro: u64,
    dev_uuid: [u8; 16],
}

/// One leaf, built and stamped, written into `buf` at its plan's address.
///
/// The address is logical and the volume is one physical device whose chunks
/// start at their own logical addresses, so the physical write is at the same
/// offset.  A formatter for a volume whose chunks are not identity would need
/// the chunk map the reader builds, and that is not a shape this one writes.
fn write_leaf_into(buf: &mut [u8], fields: &NodeFields, plan: &TreePlan) -> Result<(), Error> {
    let node_size = 4096u32;
    let mut node = super::fs::build_leaf(node_size, fields, plan.owner, &plan.items)?;
    super::fs::stamp_node(&mut node, plan.bytenr, plan.generation)?;
    let at = plan.bytenr as usize;
    let end = at
        .checked_add(node.len())
        .filter(|end| *end <= buf.len())
        .ok_or(Error::NoSpace)?;
    buf[at..end].copy_from_slice(&node);
    Ok(())
}

/// The superblock, at both copies, with its own checksum and system array.
fn write_superblock_into(
    buf: &mut [u8],
    total: u64,
    fields: &NodeFields,
    plan: &SuperblockPlan,
) -> Result<(), Error> {
    for at in [SUPERBLOCK_OFFSET, SUPERBLOCK_MIRROR_OFFSET] {
        if at + SUPERBLOCK_SIZE as u64 > total {
            continue;
        }
        let start = at as usize;
        let mut sb = [0u8; SUPERBLOCK_SIZE];
        sb[0x20..0x30].copy_from_slice(&fields.fsid);
        sb[0x30..0x38].copy_from_slice(&at.to_le_bytes());
        sb[0x40..0x48].copy_from_slice(&BTRFS_MAGIC);
        sb[0x48..0x50].copy_from_slice(&plan.generation.to_le_bytes());
        sb[0x50..0x58].copy_from_slice(&plan.root_tree_root.to_le_bytes());
        sb[0x58..0x60].copy_from_slice(&plan.chunk_tree_root.to_le_bytes());
        sb[0x70..0x78].copy_from_slice(&total.to_le_bytes());
        sb[0x78..0x80].copy_from_slice(&plan.bytes_used.to_le_bytes());
        sb[0x80..0x88].copy_from_slice(&6u64.to_le_bytes()); // root_dir_objectid
        sb[0x88..0x90].copy_from_slice(&1u64.to_le_bytes()); // num_devices
        sb[0x90..0x94].copy_from_slice(&4096u32.to_le_bytes()); // sector_size
        sb[0x94..0x98].copy_from_slice(&4096u32.to_le_bytes()); // node_size
        // `stripesize` is the device's, measured 4096 on a volume whose
        // chunk items say `stripe_len` 65536: two fields, two meanings.
        sb[0x9C..0xA0].copy_from_slice(&4096u32.to_le_bytes());
        sb[0xA4..0xAC].copy_from_slice(&plan.generation.to_le_bytes());
        sb[0xB4..0xBC].copy_from_slice(&plan.compat_ro.to_le_bytes());
        // compat 0, and the incompat set: MIXED_BACKREF |
        // BIG_METADATA | EXTENDED_IREF | SKINNY_METADATA | NO_HOLES.
        sb[0xBC..0xC4].copy_from_slice(&0x345u64.to_le_bytes());
        sb[0xC4..0xC6].copy_from_slice(&0u16.to_le_bytes()); // csum_type crc32c
        sb[0xC6] = 0; // root_level
        // dev_item at 201: devid, total_bytes, bytes_used, io_align, io_width,
        // sector_size, type, generation, start_offset, dev_group, seek, bw,
        // dev_uuid at +66, fsid at +82.
        let dev = 201usize;
        sb[dev..dev + 8].copy_from_slice(&1u64.to_le_bytes());
        sb[dev + 8..dev + 16].copy_from_slice(&total.to_le_bytes());
        sb[dev + 16..dev + 24].copy_from_slice(&plan.device_allocated.to_le_bytes());
        sb[dev + 24..dev + 28].copy_from_slice(&4096u32.to_le_bytes());
        sb[dev + 28..dev + 32].copy_from_slice(&4096u32.to_le_bytes());
        sb[dev + 32..dev + 36].copy_from_slice(&4096u32.to_le_bytes());
        sb[dev + 44..dev + 52].copy_from_slice(&plan.generation.to_le_bytes());
        sb[dev + 66..dev + 82].copy_from_slice(&plan.dev_uuid);
        sb[dev + 82..dev + 98].copy_from_slice(&fields.fsid);

        // The system chunk array: one disk key and one chunk, with no item
        // header.  The key's objectid is the chunk tree's owner and its offset
        // is the chunk's logical start; the chunk names a single stripe on
        // device 1 at the same offset.
        let array = sys_array_len();
        sb[SUPERBLOCK_SYS_ARRAY_SIZE_OFFSET..SUPERBLOCK_SYS_ARRAY_SIZE_OFFSET + 4]
            .copy_from_slice(&(array as u32).to_le_bytes());
        write_sys_array(&mut sb[SUPERBLOCK_SYS_ARRAY_OFFSET..], plan.dev_uuid);

        let computed = crypto::crc32c(&sb[32..]);
        sb[0..4].copy_from_slice(&computed.to_le_bytes());
        sb[4..32].fill(0);
        buf[start..start + SUPERBLOCK_SIZE].copy_from_slice(&sb);
    }
    Ok(())
}

/// One system-chunk array entry: a disk key (17) and a one-stripe chunk (80).
fn sys_array_len() -> usize {
    17 + 80
}

fn write_sys_array(out: &mut [u8], dev_uuid: [u8; 16]) {
    // btrfs_disk_key: objectid, type, offset.
    out[0..8].copy_from_slice(&CHUNK_OBJECTID.to_le_bytes());
    out[8] = KEY_CHUNK_ITEM;
    out[9..17].copy_from_slice(&SYSTEM_CHUNK_START.to_le_bytes());
    let head = 17;
    // btrfs_chunk: size, owner, stripe_len, type, io_align, io_width,
    // sector_size, num_stripes, sub_stripes.
    out[head..head + 8].copy_from_slice(&SYSTEM_CHUNK_LENGTH.to_le_bytes());
    out[head + 8..head + 16].copy_from_slice(&CHUNK_OBJECTID.to_le_bytes());
    out[head + 16..head + 24].copy_from_slice(&65536u64.to_le_bytes());
    out[head + 24..head + 32].copy_from_slice(&BLOCK_GROUP_SYSTEM.to_le_bytes());
    out[head + 32..head + 36].copy_from_slice(&4096u32.to_le_bytes());
    out[head + 36..head + 40].copy_from_slice(&4096u32.to_le_bytes());
    out[head + 40..head + 44].copy_from_slice(&4096u32.to_le_bytes());
    out[head + 44..head + 46].copy_from_slice(&1u16.to_le_bytes());
    out[head + 46..head + 48].copy_from_slice(&0u16.to_le_bytes());
    // One stripe: devid, offset, dev_uuid.
    out[head + 48..head + 56].copy_from_slice(&1u64.to_le_bytes());
    out[head + 56..head + 64].copy_from_slice(&SYSTEM_CHUNK_START.to_le_bytes());
    out[head + 64..head + 80].copy_from_slice(&dev_uuid);
}

/// The chunk tree: the device item and the two chunk items.
fn chunk_tree_items(total: u64, dev_uuid: [u8; 16], fsid: [u8; 16]) -> Vec<LeafItem> {
    // A device item's `bytes_used` is the bytes its **chunks** cover, not the
    // bytes its trees occupy: measured as 7536640 on a volume whose trees are
    // 36864, because that is 4 MiB of system chunk plus the mixed chunk.
    let allocated = SYSTEM_CHUNK_LENGTH + (total - MIXED_CHUNK_START);
    let mut dev = vec![0u8; 98];
    dev[0..8].copy_from_slice(&1u64.to_le_bytes());
    dev[8..16].copy_from_slice(&total.to_le_bytes());
    dev[16..24].copy_from_slice(&allocated.to_le_bytes());
    dev[24..28].copy_from_slice(&4096u32.to_le_bytes());
    dev[28..32].copy_from_slice(&4096u32.to_le_bytes());
    dev[32..36].copy_from_slice(&4096u32.to_le_bytes());
    dev[66..82].copy_from_slice(&dev_uuid);
    dev[82..98].copy_from_slice(&fsid);

    let mut items = vec![LeafItem {
        key: Key {
            objectid: 1, // DEV_ITEMS, measured as objectid 1
            ty: KEY_DEV_ITEM,
            offset: 1,
        },
        data: dev,
    }];
    items.push(LeafItem {
        key: Key {
            objectid: CHUNK_OBJECTID,
            ty: KEY_CHUNK_ITEM,
            offset: SYSTEM_CHUNK_START,
        },
        data: super::fs::chunk_item_data(
            SYSTEM_CHUNK_LENGTH,
            2,
            4096,
            &[(1, SYSTEM_CHUNK_START)],
            dev_uuid,
        ),
    });
    items.push(LeafItem {
        key: Key {
            objectid: CHUNK_OBJECTID,
            ty: KEY_CHUNK_ITEM,
            offset: MIXED_CHUNK_START,
        },
        data: super::fs::chunk_item_data(
            total - MIXED_CHUNK_START,
            BLOCK_GROUP_DATA | BLOCK_GROUP_METADATA,
            65536,
            &[(1, MIXED_CHUNK_START)],
            dev_uuid,
        ),
    });
    items
}

/// The extent tree: a block group per chunk, and a tree block per tree.
fn extent_tree_items(layout: &Layout, generation: u64, with_free_space: bool) -> Vec<LeafItem> {
    let mut items = extent_tree_items_inner(layout, generation, with_free_space);
    items.sort_by(|a, b| a.key.cmp(&b.key));
    items
}

fn extent_tree_items_inner(
    layout: &Layout,
    generation: u64,
    with_free_space: bool,
) -> Vec<LeafItem> {
    let mut items = Vec::new();
    // The system chunk's block group and the chunk tree's block in it.
    items.push(block_group(
        SYSTEM_CHUNK_START,
        SYSTEM_CHUNK_LENGTH,
        4096,
        BLOCK_GROUP_SYSTEM,
    ));
    items.push(tree_block(SYSTEM_CHUNK_START, 3, generation));
    // The mixed chunk's block group, with every tree's block.  Its key's
    // offset is the **chunk's** length, measured as 3342336 on the volume
    // this targets, while its payload's `used` is the trees in it -- writing
    // the used count as the length is what `btrfs check` reports as
    // `type mismatch with chunk`.
    let mixed_length = layout.mixed_length;
    items.push(block_group(
        MIXED_CHUNK_START,
        mixed_length,
        layout.used,
        BLOCK_GROUP_DATA | BLOCK_GROUP_METADATA,
    ));
    let mut trees = vec![
        (layout.extent, EXTENT_TREE_OBJECTID),
        (layout.dev, DEV_TREE_OBJECTID),
        (layout.csum, 7),
        (layout.uuid, UUID_TREE_OBJECTID),
        (layout.data_reloc, DATA_RELOC_TREE_OBJECTID),
        (layout.fs, FS_TREE_OBJECTID),
        (layout.root, ROOT_TREE_OBJECTID),
    ];
    if with_free_space {
        trees.push((layout.free_space, FREE_SPACE_TREE_OBJECTID));
    }
    for (at, owner) in trees {
        items.push(tree_block(at, owner, generation));
    }
    // The file's data extent, when this shape has one: an `EXTENT_ITEM` with
    // `flags DATA` and one inline `EXTENT_DATA_REF` naming the FS tree, the
    // inode and the offset.  Measured on a volume `mkfs.btrfs` made with an
    // 8 KiB file.
    if layout.data_len > 0 {
        items.push(data_extent(layout.data, layout.data_len, generation));
    }
    items
}

/// A `btrfs_extent_item` for a data extent, plus its one inline data ref.
///
/// Measured as 53 bytes: the 24-byte extent item (`refs`, `generation`,
/// `flags`) and one packed inline ref, a u8 type and a 28-byte
/// `btrfs_extent_data_ref` (`root`, `objectid`, `offset`, `count`).
fn data_extent(bytenr: u64, length: u64, generation: u64) -> LeafItem {
    let mut data = vec![0u8; 24 + 1 + 28];
    data[0..8].copy_from_slice(&1u64.to_le_bytes()); // refs
    data[8..16].copy_from_slice(&generation.to_le_bytes());
    data[16..24].copy_from_slice(&EXTENT_FLAG_DATA.to_le_bytes());
    data[24] = 178; // KEY_EXTENT_DATA_REF
    data[25..33].copy_from_slice(&FS_TREE_OBJECTID.to_le_bytes()); // root
    data[33..41].copy_from_slice(&FILE_INO.to_le_bytes()); // objectid
    data[41..49].copy_from_slice(&0u64.to_le_bytes()); // offset
    data[49..53].copy_from_slice(&1u32.to_le_bytes()); // count
    LeafItem {
        key: Key {
            objectid: bytenr,
            ty: KEY_EXTENT_ITEM,
            offset: length,
        },
        data,
    }
}

fn block_group(start: u64, length: u64, used: u64, flags: u64) -> LeafItem {
    let mut data = vec![0u8; 24];
    data[0..8].copy_from_slice(&used.to_le_bytes());
    data[8..16].copy_from_slice(&CHUNK_OBJECTID.to_le_bytes());
    data[16..24].copy_from_slice(&flags.to_le_bytes());
    LeafItem {
        key: Key {
            objectid: start,
            ty: KEY_BLOCK_GROUP_ITEM,
            offset: length,
        },
        data,
    }
}

/// A skinny metadata item plus its one tree-block backref.
fn tree_block(bytenr: u64, owner: u64, generation: u64) -> LeafItem {
    // Measured as 33 bytes: the 24-byte btrfs_extent_item (`refs`,
    // `generation`, `flags`) and one packed inline ref, a u8 type and a u64
    // offset.  The dump reads it as `refs 1 gen N flags TREE_BLOCK` then
    // `(176 0x3) tree block backref root CHUNK_TREE`.
    let mut data = vec![0u8; 24 + 9];
    data[0..8].copy_from_slice(&1u64.to_le_bytes()); // refs
    data[8..16].copy_from_slice(&generation.to_le_bytes());
    data[16..24].copy_from_slice(&EXTENT_FLAG_TREE_BLOCK.to_le_bytes());
    data[24] = KEY_TREE_BLOCK_REF;
    data[25..33].copy_from_slice(&owner.to_le_bytes());
    LeafItem {
        key: Key {
            objectid: bytenr,
            ty: KEY_METADATA_ITEM,
            offset: 0,
        },
        data,
    }
}

/// The device tree: the device's stats and one device extent per chunk.
///
/// Measured layout of a `DEV_EXTENT` (48 bytes): `chunk_tree` 8,
/// `chunk_objectid` 8, `chunk_offset` 8, `length` 8, `chunk_tree_uuid` 16.
/// A `DEV_STATS` item (40 bytes of counters, all zero on a fresh volume) comes
/// first because its key sorts before the extents.
fn dev_tree_items(total: u64, chunk_uuid: [u8; 16]) -> Vec<LeafItem> {
    let mut items = vec![LeafItem {
        key: Key {
            objectid: 0, // DEV_STATS
            ty: 249,     // PERSISTENT_ITEM
            offset: 1,
        },
        data: vec![0u8; 40],
    }];
    for (length, chunk_offset) in [
        (SYSTEM_CHUNK_LENGTH, SYSTEM_CHUNK_START),
        (total - MIXED_CHUNK_START, MIXED_CHUNK_START),
    ] {
        let mut data = vec![0u8; 48];
        data[0..8].copy_from_slice(&3u64.to_le_bytes()); // chunk_tree
        data[8..16].copy_from_slice(&CHUNK_OBJECTID.to_le_bytes());
        data[16..24].copy_from_slice(&chunk_offset.to_le_bytes());
        data[24..32].copy_from_slice(&length.to_le_bytes());
        data[32..48].copy_from_slice(&chunk_uuid);
        items.push(LeafItem {
            key: Key {
                objectid: 1,
                ty: 204, // DEV_EXTENT
                offset: chunk_offset,
            },
            data,
        });
    }
    items
}

/// The free space tree: one `FREE_SPACE_INFO` per chunk and one
/// `FREE_SPACE_EXTENT` per free range inside it.
///
/// Measured layout: `FREE_SPACE_INFO`'s key is the group's start and length,
/// and its 8-byte payload is `{extent_count: u32, flags: u32}`;
/// `FREE_SPACE_EXTENT`'s key is the range's start and length, and its payload
/// is empty.  The extents listed here are what each chunk has left after the
/// trees and the data extent, which is what the allocator reads before
/// it claims anything.
fn free_space_items(layout: &Layout) -> Vec<LeafItem> {
    let system_used = SECTOR_SIZE; // the chunk tree's one node
    let system_free = SYSTEM_CHUNK_LENGTH - system_used;
    let mixed_free = layout.mixed_length.saturating_sub(layout.used);

    let mut items = vec![
        free_space_info(SYSTEM_CHUNK_START, SYSTEM_CHUNK_LENGTH, 1),
        free_space_extent(SYSTEM_CHUNK_START + system_used, system_free),
        free_space_info(MIXED_CHUNK_START, layout.mixed_length, 1),
        free_space_extent(MIXED_CHUNK_START + layout.used, mixed_free),
    ];
    items.sort_by(|a, b| a.key.cmp(&b.key));
    items
}

fn free_space_info(group: u64, length: u64, count: u32) -> LeafItem {
    let mut data = vec![0u8; 8];
    data[0..4].copy_from_slice(&count.to_le_bytes());
    data[4..8].copy_from_slice(&0u32.to_le_bytes()); // no bitmaps
    LeafItem {
        key: Key {
            objectid: group,
            ty: KEY_FREE_SPACE_INFO,
            offset: length,
        },
        data,
    }
}

fn free_space_extent(start: u64, length: u64) -> LeafItem {
    LeafItem {
        key: Key {
            objectid: start,
            ty: KEY_FREE_SPACE_EXTENT,
            offset: length,
        },
        data: Vec::new(),
    }
}

/// The checksum tree: one `EXTENT_CSUM` covering the data extent's sectors.
///
/// Measured: objectid is `EXTENT_CSUM_OBJECTID` (`-10`), the key offset is
/// the data extent's logical address, and the payload is one little-endian
/// CRC32C per 4 KiB sector.  The checksum update rewrites exactly these entries
/// when a write lands, so a volume without them is one a scrub reports on.
fn csum_items(layout: &Layout, data: &[u8]) -> Vec<LeafItem> {
    if layout.data_len == 0 {
        return Vec::new();
    }
    let mut payload = Vec::with_capacity(layout.data_len as usize / 4);
    let sectors = layout.data_len as usize / SECTOR_SIZE as usize;
    for index in 0..sectors {
        let at = index * SECTOR_SIZE as usize;
        let mut sector = vec![0u8; SECTOR_SIZE as usize];
        let end = (at + SECTOR_SIZE as usize).min(data.len());
        if at < end {
            sector[..end - at].copy_from_slice(&data[at..end]);
        }
        payload.extend_from_slice(&crypto::crc32c(&sector).to_le_bytes());
    }
    vec![LeafItem {
        key: Key {
            objectid: EXTENT_CSUM_OBJECTID,
            ty: KEY_EXTENT_CSUM,
            offset: layout.data,
        },
        data: payload,
    }]
}

/// The FS tree: the root directory and the one file, stored inline.
fn fs_tree_items(
    name: &[u8],
    name_hash: u64,
    data: &[u8],
    generation: u64,
    extent: Option<&Layout>,
) -> Vec<LeafItem> {
    let mut items = Vec::new();
    // The root directory: inode 256.  Measured across three name lengths: a
    // directory holding one file has `links` 1 and a `size` of
    // `2 * namelen` -- the name counted twice, which is what `btrfs check`'s
    // `dir isize wrong` is measuring.  The entry's own index is 2 because
    // ".." took 1.
    let dir_size = 2 * name.len() as u64;
    items.push(inode_item(256, DIR_MODE, dir_size, 0, 1, generation));
    items.push(inode_ref(256, 256, b"..", 0));
    items.push(dir_item(256, 257, name, 1, name_hash, generation));
    items.push(dir_index(256, 257, name, 1, 2, generation));
    // The file: inode 257, inline extent.  Its inode ref carries the same
    // index as its directory entry, which is what `index mismatch` is about.
    let size = data.len() as u64;
    // A regular extent's inode says `size` = the file's own bytes and
    // `nbytes` = the extent's sector-aligned span; measured on a 5000-byte
    // file as `size 5000 nbytes 8192`.  An inline extent has no separate
    // span, so both are the file's bytes.
    let nbytes = extent.map_or(size, |layout| layout.data_len);
    items.push(inode_item(FILE_INO, FILE_MODE, size, nbytes, 1, generation));
    items.push(inode_ref(FILE_INO, 256, name, 2));
    match extent {
        // A regular extent: the file's bytes live at an address of their own,
        // which is what a write can land in.  An inline extent keeps them in
        // this leaf, and the write path refuses it for exactly that reason.
        Some(layout) => items.push(regular_extent(
            FILE_INO,
            layout,
            data.len() as u64,
            generation,
        )),
        None => items.push(inline_extent(FILE_INO, data, generation)),
    }
    items.sort_by(|a, b| a.key.cmp(&b.key));
    items
}

fn inode_item(
    ino: u64,
    mode: u32,
    size: u64,
    nbytes: u64,
    links: u32,
    generation: u64,
) -> LeafItem {
    let mut data = vec![0u8; 160];
    data[0..8].copy_from_slice(&generation.to_le_bytes()); // generation
    data[8..16].copy_from_slice(&generation.to_le_bytes()); // transid
    data[16..24].copy_from_slice(&size.to_le_bytes());
    data[24..32].copy_from_slice(&nbytes.to_le_bytes());
    data[40..44].copy_from_slice(&links.to_le_bytes()); // nlink
    data[44..48].copy_from_slice(&0u32.to_le_bytes()); // uid
    data[48..52].copy_from_slice(&0u32.to_le_bytes()); // gid
    data[52..56].copy_from_slice(&mode.to_le_bytes());
    LeafItem {
        key: Key {
            objectid: ino,
            ty: KEY_INODE_ITEM,
            offset: 0,
        },
        data,
    }
}

fn inode_ref(ino: u64, parent: u64, name: &[u8], index: u64) -> LeafItem {
    let mut data = vec![0u8; 8 + 2 + name.len()];
    data[0..8].copy_from_slice(&index.to_le_bytes());
    data[8..10].copy_from_slice(&(name.len() as u16).to_le_bytes());
    data[10..10 + name.len()].copy_from_slice(name);
    LeafItem {
        key: Key {
            objectid: ino,
            ty: 12, // INODE_REF
            offset: parent,
        },
        data,
    }
}

fn dir_item(
    ino: u64,
    child: u64,
    name: &[u8],
    file_type: u8,
    hash: u64,
    generation: u64,
) -> LeafItem {
    LeafItem {
        key: Key {
            objectid: ino,
            ty: KEY_DIR_ITEM,
            offset: hash,
        },
        data: dir_item_data(child, name, file_type, generation),
    }
}

fn dir_index(
    ino: u64,
    child: u64,
    name: &[u8],
    file_type: u8,
    index: u64,
    generation: u64,
) -> LeafItem {
    LeafItem {
        key: Key {
            objectid: ino,
            ty: KEY_DIR_ITEM + 12, // DIR_INDEX is 96
            offset: index,
        },
        data: dir_item_data(child, name, file_type, generation),
    }
}

fn dir_item_data(child: u64, name: &[u8], file_type: u8, generation: u64) -> Vec<u8> {
    // location key (17) + transid (8) + data_len (2) + name_len (2) + type (1)
    let mut data = vec![0u8; 30 + name.len()];
    data[0..8].copy_from_slice(&child.to_le_bytes());
    data[8] = KEY_INODE_ITEM;
    data[9..17].copy_from_slice(&0u64.to_le_bytes());
    data[17..25].copy_from_slice(&generation.to_le_bytes());
    data[27..29].copy_from_slice(&(name.len() as u16).to_le_bytes());
    data[29] = file_type;
    data[30..30 + name.len()].copy_from_slice(name);
    data
}

/// A `btrfs_file_extent_item` for a regular extent, 53 bytes.
///
/// Measured: `generation`, `ram_bytes`, `compression`, `encryption`,
/// `other_encoding`, `type 1`, then `disk_bytenr`, `disk_num_bytes`, `offset`
/// and `num_bytes`.  The bytes themselves are the data extent the layout
/// reserved, written after the trees.
fn regular_extent(ino: u64, layout: &Layout, _size: u64, generation: u64) -> LeafItem {
    let mut data = vec![0u8; 53];
    data[0..8].copy_from_slice(&generation.to_le_bytes());
    // `ram_bytes` and `num_bytes` describe the **extent**, measured as the
    // sector-aligned run: a 24-byte file in a 4 KiB extent says 4096 in both,
    // and `btrfs check` calls a smaller number `bad file extent`.
    let spanned = layout.data_len;
    data[8..16].copy_from_slice(&spanned.to_le_bytes()); // ram_bytes
    data[16] = 0; // compression none
    data[17] = 0; // encryption none
    data[20] = 1; // regular
    data[21..29].copy_from_slice(&layout.data.to_le_bytes()); // disk_bytenr
    data[29..37].copy_from_slice(&layout.data_len.to_le_bytes()); // disk_num_bytes
    data[37..45].copy_from_slice(&0u64.to_le_bytes()); // offset
    data[45..53].copy_from_slice(&spanned.to_le_bytes()); // num_bytes
    LeafItem {
        key: Key {
            objectid: ino,
            ty: KEY_EXTENT_DATA,
            offset: 0,
        },
        data,
    }
}

fn inline_extent(ino: u64, data_bytes: &[u8], generation: u64) -> LeafItem {
    let size = data_bytes.len() as u64;
    let mut data = vec![0u8; 21 + data_bytes.len()];
    data[0..8].copy_from_slice(&generation.to_le_bytes());
    data[8..16].copy_from_slice(&size.to_le_bytes()); // ram_bytes
    data[16] = 0; // compression none
    data[20] = 0; // inline
    data[21..21 + data_bytes.len()].copy_from_slice(data_bytes);
    LeafItem {
        key: Key {
            objectid: ino,
            ty: KEY_EXTENT_DATA,
            offset: 0,
        },
        data,
    }
}

/// The root tree: one `ROOT_ITEM` per tree, plus the root tree's own
/// directory inode, which the format requires and nothing else names.
fn root_tree_items(fs_tree: &TreePlan, others: &[&TreePlan], generation: u64) -> Vec<LeafItem> {
    let mut items = Vec::new();
    for plan in others {
        items.push(root_item(plan, generation));
    }
    items.push(root_item(fs_tree, generation));
    // FS_TREE's own inode ref, which `mkfs.btrfs` writes; measured as
    // `(FS_TREE INODE_REF 6)`.
    items.push(LeafItem {
        key: Key {
            objectid: FS_TREE_OBJECTID,
            ty: 12,
            offset: 6,
        },
        data: {
            // `btrfs_inode_ref`: index (8), name_len (2), name.  17 bytes for
            // "default", which is what `mkfs.btrfs` writes.
            let mut d = vec![0u8; 8 + 2 + 7];
            d[0..8].copy_from_slice(&0u64.to_le_bytes());
            d[8..10].copy_from_slice(&7u16.to_le_bytes());
            d[10..17].copy_from_slice(b"default");
            d
        },
    });
    // The root tree's directory inode, which is inode 6 of the root tree.
    items.push(inode_item(6, DIR_MODE, 0, 0, 1, generation));
    items.push(inode_ref(6, 6, b"..", 0));
    // `mkfs.btrfs` names the default subvolume in it; the measured key offset
    // is 2378154706, which is `name_hash("default")`.
    items.push(LeafItem {
        key: Key {
            objectid: 6,
            ty: KEY_DIR_ITEM,
            offset: name_hash(b"default"),
        },
        data: dir_item_data(FS_TREE_OBJECTID, b"default", 1, generation),
    });
    items.sort_by(|a, b| a.key.cmp(&b.key));
    items
}

fn root_item(plan: &TreePlan, generation: u64) -> LeafItem {
    let mut data = vec![0u8; 439];
    // The inode half, measured on a volume `mkfs.btrfs` made: an internal
    // tree's `ROOT_ITEM` still carries an inode there, and `btrfs check`
    // finds each root through it.  Measured values: `generation` and
    // `transid` 3, `size` and `nbytes` 4096, `nlink` 1, `mode` 0o40755.
    // Zeroes there are a volume whose roots the judge cannot see, which is
    // what it reported as `parent ... has no backref item`.
    data[0..8].copy_from_slice(&1u64.to_le_bytes()); // generation
    data[8..16].copy_from_slice(&3u64.to_le_bytes()); // transid
    data[16..24].copy_from_slice(&4096u64.to_le_bytes()); // size
    data[24..32].copy_from_slice(&4096u64.to_le_bytes()); // nbytes
    data[40..44].copy_from_slice(&1u32.to_le_bytes()); // nlink
    data[52..56].copy_from_slice(&DIR_MODE.to_le_bytes());
    data[160..168].copy_from_slice(&plan.generation.to_le_bytes());
    data[168..176].copy_from_slice(&plan.root_dirid.to_le_bytes());
    data[176..184].copy_from_slice(&plan.bytenr.to_le_bytes());
    data[192..200].copy_from_slice(&4096u64.to_le_bytes()); // bytes_used
    data[216..220].copy_from_slice(&1u32.to_le_bytes()); // refs
    data[238] = 0; // level
    data[239..247].copy_from_slice(&plan.generation.to_le_bytes()); // generation_v2
    let _ = generation;
    LeafItem {
        key: Key {
            objectid: plan.objectid,
            ty: KEY_ROOT_ITEM,
            offset: 0,
        },
        data,
    }
}
