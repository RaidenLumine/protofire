# RFC 0013: Let Btrfs update the checksum tree a data write invalidates

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-22
- **Supersedes:** none

## Summary

Give `fs/src/btrfs` the copy-on-write update that makes
[RFC 0012's](0012-let-btrfs-write-into-an-uncompressed-extent.md) data write
honest: after the bytes land, recompute the CRC32C of every sector the write
touched, and rewrite the `EXTENT_CSUM` item that holds them -- the leaf it
lives in, every parent up to the checksum tree's root, the root tree's
`ROOT_ITEM` for that tree, and the superblock.

That is a **copy-on-write** update, and this document is the measurement of
what one costs, done before the code exists.  The measurement found a third
subsystem RFC 0012 did not name: a new tree block needs a **bytenr this volume
does not hold yet**, which means a free-space map that this driver does not
have.  So the decision below is not "build the checksum tree"; it is what the
checksum tree can be built on, and what has to come first.

## Motivation

RFC 0012 serves a write with a call named `write_unverified`, and the name is
the defect: the bytes read back through this driver and fail a scrub through
Btrfs's own tools, because the data checksums were left stale.  RFC 0012's
"Unresolved questions" names the checksum-tree update as the project that
would make `write` servable.

The premise of that work is a reader that can find the checksum tree on a
volume the format made.  Until this round the reader could not open one at all:
it parsed the superblock and node headers one field short and its fixtures
wrote the same short layout, which is now fixed and judged by
`scripts/check-btrfs-image.sh`.  So this document is the first that can assume
a reader that meets the format.

## Current state

The parts this decision has to fit into, by file and by measurement.

**The driver reads the checksum tree's shape, once the tree is pointed
at.**  A volume `mkfs.btrfs` made, with an 8 KiB file, holds one
`EXTENT_CSUM` item: objectid `BTRFS_EXTENT_CSUM_OBJECTID`
(`-10`, i.e. `18446744073709551606`), type `128`, and the item's key
`offset` is the data's **logical address**.  Its payload is one 4-byte
CRC32C per sector (`0x90` bytes of the superblock), and both checksums of the
8 KiB file match a CRC32C computed over the data it names.  That is the whole
of the structure a write has to update.

**The trees are found by `ROOT_ITEM`, and the driver already parses that.**
`fs::find_tree_root_item` walks the root tree for `(objectid, KEY_ROOT_ITEM,
0)` and answers the `RootItem`, which names the tree's root `bytenr` and its
`level`.  The checksum tree is objectid `7`; on the measured volume it is one
leaf at level 0 with a generation one behind the superblock's.

**A COW update needs a bytenr the volume does not hold yet, and there is no
allocator.**  `fs/src/btrfs` has no `EXTENT_ITEM`, no `EXTENT_TREE`, no
`BLOCK_GROUP_ITEM`, and no free-space map: the key types it parses are
`INODE_ITEM`, `EXTENT_DATA`, `DIR_ITEM`, `ROOT_ITEM`, `ROOT_BACKREF`,
`ROOT_REF`, `DEV_ITEM` and `CHUNK_ITEM`.  A new leaf has to live at an address
no tree and no extent names, and finding one means reading the **extent tree**
for what is taken and the block group items for what the chunk holds.  That is
a second subsystem, and it is the one RFC 0012 did not name.

**A metadata chunk is DUP, and a write must update both copies.**  On the
measured volume the metadata chunk at logical `0x1d00000` has two stripes, at
physical `0x2500000` and `0x4500000`, and both copies of the checksum leaf are
byte-identical.  A COW write that updated one copy would leave a volume whose
two copies disagree, which is the failure DUP exists to survive.

**The superblock is checksummed, and its checksum is over its own first 32
bytes excluded.**  `scripts/check-btrfs-image.sh` measured the node rule
(CRC32C over the node from byte 32 on); the superblock carries the same
32-byte `csum` field and needs the same rule.  The driver has no routine that
writes a superblock at all today.

## Design

### The decision

**Build the allocator first, then the checksum tree on top of it** -- and
state, here, that the allocator is a document of its own.

The reason is not preference.  A COW update's first act is to choose a bytenr,
and every choice needs the extent tree, because the extent tree is what says
which blocks a volume has already given out.  Writing a leaf without it is
writing over data the volume still references, which is worse than the stale
checksum this document exists to remove.  So the order is forced by the
format, and a document that pretended otherwise would be the "refuse
everything" RFC 0012 argued against wearing the other mask.

### What the checksum update will do, when its turn comes

1. For every sector the data write touched, recompute CRC32C over the
   sector's bytes.
2. Locate the `EXTENT_CSUM` item that covers the extent's logical range.  The
   key's `offset` is that range's start; the payload is the checksums in
   sector order.
3. Rewrite that leaf with a new generation, at a new bytenr from the
   allocator, and add **two** extent-tree records: the new block is in use, and
   the old one is free.
4. Rewrite every parent on the path to the checksum tree's root, each at its
   own new bytenr, in the same transaction.
5. Update the checksum tree's `ROOT_ITEM` in the root tree (bytenr, level,
   generation), rewriting that leaf and its parents too.
6. Write the superblock last: a new generation, the root tree's root, its
   level, and the checksum tree's generation, with the checksum recomputed.
7. Write every DUP copy of every block written in steps 3 to 6.

### What the allocator has to answer

- **Which metadata chunks exist**, from the chunk tree: the measured volume
  has one system chunk, one data chunk and one metadata chunk, each with its
  own type bits and stripes.
- **Which blocks a metadata chunk has given out**, from the extent tree: an
  `EXTENT_ITEM` per in-use block, with the `EXTENT_DATA_REF`/`TREE_BLOCK_REF`
  that says who holds it.
- **A block group's used count**, so the volume's `bytes_used` moves with the
  allocation rather than drifting.

### What is refused, and stays refused

- **`write` was held back until the checksum update was in the tree and the
  gate that judges it accepted the volume.**  That condition is met and the
  hold is over: [RFC 0015](0015-let-a-btrfs-write-answer-through-write.md)
  served `write`, which is this document's own next step rather than a
  reversal of it.  What stays refused is the rest of this list.
- **Compressed extents stay refused**, for RFC 0012's reason and one more: a
  compressed extent's checksum is over the compressed blob, so the update
  needs the compressor.
- **Every metadata mutation stays refused**, because the allocator and the
  transaction are what they need, and they are what this document says has to
  come first.

### Why the order is the decision

Three documents could be written in two orders:

- **Checksum tree first, allocator patched in afterwards.**  It loses because
  it cannot be built: step 3 of the update has no bytenr to name.  Every
  intermediate state would be a volume this driver corrupts, which is not a
  state a gate can hold.
- **Allocator first, checksum tree on top.**  It costs one document and one
  change before RFC 0012's defect is removed, and it makes each step a volume
  a foreign reader accepts.  This is the decision.
- **Neither, and keep `write_unverified` as the answer.**  It is what the tree
  does today and it loses narrowly: the defect is real, the format is read
  well enough to fix it, and RFC 0012 already recorded the work as owed.

## Alternatives

- **Write the checksum in place, into the existing leaf.**  It loses for RFC
  0012's reason and a measured one: the leaf is checksummed as a node, and
  every ancestor names its bytenr, so an in-place write is a corrupt tree on
  both DUP copies at once.
- **Allocate the new leaf at the end of the device, outside any chunk.**  It
  loses because a bytenr outside every chunk is one the chunk map cannot
  translate, so the block would be unreachable after a remount -- the write
  would appear to work and the volume would lose the checksum.
- **Append to the metadata chunk without the extent tree.**  It loses on the
  first block the extent tree already gave out: the append would land on live
  metadata, and the difference between "the tail of the chunk" and "the tail
  of what is in use" is exactly what the extent tree holds.
- **Skip the DUP copies.**  It loses because the volume's own redundancy
  exists to compare them; one copy updated is a volume whose second copy is
  stale in a way no reader detects until the primary fails.

## Drawbacks

- **Two documents and two changes before RFC 0012's defect is gone.**  The
  cost is time, and the alternative is a corrupt volume.
- **An allocator is a real subsystem.**  Extent items, backrefs, block groups
  and their used counts; the format's own bookkeeping, and the part of Btrfs
  that is hardest to get right on a volume that already holds data.
- **A transaction boundary has to be chosen.**  This document writes the
  superblock last, which is the format's own convention, and states it as the
  point a crash leaves the old volume rather than a half-updated one.

## Compatibility and migration

No syscall or wire record changes: this is a filesystem's own metadata.  The
census does not move.

When this document was written every program still saw `PermissionDenied`
from a Btrfs `write`, because the update it describes was the missing piece.
That piece is in the tree and
[RFC 0015](0015-let-a-btrfs-write-answer-through-write.md) served the write
on top of it: this document's next step, and RFC 0012's "Unresolved
questions" answered, recorded as an update to that RFC rather than a
supersede because the decision it records (serve only behind a named call) is
the one being completed, not reversed.  A volume this driver updates is one
`btrfs check` accepts, which is what made the step legal to take.

## How this is proven

The foreign judge, extended, plus the host suite.

**The tests**: a write into an uncompressed extent through a new
`write_verified` call, then a **remount** that reads the file, and a checksum
tree walk that finds the item, reads its payload, and compares each stored
CRC32C against a CRC32C computed over the data it names -- the shape the
measurement above already performed by hand on a real volume.  The
superblock's own checksum is recomputed and checked the same way.

**The foreign judge**: `scripts/check-btrfs-image.sh` gains a section that
writes through the driver, then has `btrfs check` (from `btrfs-progs`, which
the script already requires) walk the volume the driver left.  A stale data
checksum is what `btrfs check` reports, so the check is the one that would have
caught RFC 0012's defect, and the check that proves this one fixed it.

**The mutations**, three: skip the checksum recompute, so the stored CRC32C is
the old one and `btrfs check` reports a mismatch; update one DUP copy, so a
comparison of the two copies fails; and write the superblock before the leaf,
so a crash point leaves a volume whose root names a block it never wrote.

**What is not proven, named**: crash atomicity on real power loss.  The
superblock-last ordering is the format's convention and a crash injected
between two writes is a test this tree can build; a power cycle is not.

## Where this stands

Implemented.  Every piece is in the tree and proven, and the write is served.

- The allocator: [RFC 0014](0014-let-btrfs-allocate-a-metadata-block.md) is
  implemented, and `btrfs check` accepts the volumes a claim leaves.
- The checksum update: `apply_csum_update` recomputes exactly the sectors a
  write touched, checked against a real volume's own `EXTENT_CSUM` item.
- The write half: `write_file_and_plan_checksums` writes whole sectors into an
  existing extent and answers the checksum items for them, and a real volume
  checks that the bytes reached the device and that the device's bytes hash to
  the planned checksums.
- The served write: `write_file_verified` moves four leaves in one generation
  -- the extent tree's, the free space tree's, the root tree's and the
  checksum tree's -- releases the replaced blocks, and writes the superblock
  last.  `btrfs check` accepts the volume it leaves, and a fresh mount returns
  the bytes written.
- The caller: [RFC 0015](0015-let-a-btrfs-write-answer-through-write.md)
  reached this path from `write`, so a program on a machine gets here and not
  only the host suite.  [RFC 0017](0017-let-the-volume-a-boot-builds-take-a-write.md)
  made the volume a boot mounts one of these, and the boot writes a sector
  through it.

## Unresolved questions

- **The allocator's own document.**  Extent items and block groups are a
  subsystem whose decisions (which block to choose, how backrefs are written,
  what a full chunk does) are not this document's.
  [RFC 0014](0014-let-btrfs-allocate-a-metadata-block.md) is that document,
  and its measurement found the format does most of the work: the volume
  carries a free space tree, so the allocator reads one rather than
  rebuilding one.  What it also found is that a change there is **three**
  tree updates, not one, which is why the transaction this document's step 6
  names has more in it than a checksum leaf.
- **Data-checksum-only, or all metadata too.**  The checksum tree covers file
  data; the metadata's own checksums are per node and are recomputed as a
  matter of writing the node.  This document's update recomputes both, and the
  distinction is worth stating because RFC 0012's name refers to the data half.
- **The transaction boundary.**  This document writes the superblock last.  A
  second superblock copy and the backup roots are part of what a real
  transaction writes, and the allocator's document should decide them.
