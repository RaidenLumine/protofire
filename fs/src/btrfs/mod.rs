//! fs/src/btrfs/mod.rs
//!
//! Btrfs: the superblock and the trees it names, checksummed at every level,
//! read through the chunk map the volume itself carries, written into an
//! uncompressed extent with the data checksums kept current, and built -- a
//! formatter writes the volume a boot mounts and writes through.
//!
//! ## What the offsets are measured against
//!
//! Every structure here is `offsetof` against the packed structs in the
//! kernel's `include/uapi/linux/btrfs_tree.h`, and the reader is judged by a
//! volume `mkfs.btrfs` made -- `scripts/check-btrfs-image.sh` builds one and
//! hands it over.
//!
//! That check exists because it was needed.  The parser read
//! `btrfs_super_block` and `btrfs_header` at offsets that omitted a field,
//! and `btrfs_inode_item` at offsets that omitted `block_group`, while the
//! host fixtures wrote the same omissions -- so the suite passed on a driver
//! that could not open **any** volume `mkfs.btrfs` has made.  Four further
//! facts came out of the same measurement and none of them was in a fixture:
//! the node checksum covers the node from byte 32 on rather than the whole
//! node with the field zeroed, an item's `data_offset` counts from the end of
//! the header rather than the start of the node, a real chunk map is not the
//! identity (metadata at logical `0x1d00000` in the check's volume lies at
//! physical `0x2500000`), and a small file is stored as an **inline extent**
//! in the leaf, which this driver answered zero bytes for.
//!
//! ## Why the write has its own name
//!
//! Btrfs checksums every data block in a `KEY_EXTENT_CSUM` item, and for a
//! while this driver parsed no such tree: it verified B-tree **nodes** and
//! never file data, so a write here read back here and failed a scrub there.
//! That is why `write_unverified` was given its own name while `write` stayed
//! refused.  The tree is built now, so `write` serves the write and keeps the
//! checksums current; `write_unverified` stays as the narrower call it always
//! was, still named for the cost it carries.
//!
//! ## Why there is a formatter
//!
//! Every volume this driver read for most of its life was one `mkfs.btrfs` on
//! the host made, which is the right judge and not a boot: a machine has no
//! `mkfs.btrfs`, and `kernel/src/volume.rs` says a volume shipped in the tree
//! is one nobody rebuilt.  So `format.rs` writes the volume a boot mounts,
//! the way `pyrofs::PyroFS::build_image` writes the boot's own.  The volume it
//! writes carries no free space tree -- it reads, and what it would take to be
//! written is the allocator.

pub(crate) mod format;
pub(crate) mod fs;
#[cfg(test)]
mod tests;
pub(crate) mod types;
mod volume;

pub use format::FormatFile;
pub use format::MIN_VOLUME_BYTES;
pub use volume::BtrfsVNode;
pub use volume::BtrfsVolume;
