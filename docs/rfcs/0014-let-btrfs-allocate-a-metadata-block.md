# RFC 0014: Let Btrfs allocate a metadata block, and give one back

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-22
- **Supersedes:** none

## Summary

Give `fs/src/btrfs` the one thing a copy-on-write update needs before it can
write anything: a way to choose a **bytenr the volume does not already hold**
for a metadata block, and a way to hand one back.  This is the allocator
[RFC 0013](0013-let-btrfs-update-the-checksum-tree.md) found was owed, and
the measurement below found the format does most of the work already.

Btrfs keeps a **free space tree**.  A volume `mkfs.btrfs` made in 2026 sets
`FREE_SPACE_TREE` and `FREE_SPACE_TREE_VALID` in its `compat_ro_flags`, and
that tree holds, per block group, the ranges the group has not given out.  So
the allocator does not invent a data structure, it reads one.  What it has to
get right is that a single allocation is **three** tree updates, and a
release is three more.

**What is implemented as this document is proposed, and what is not.**  Two
halves are in the tree and the third is not.

The **reading** half: `BtrfsVolume::block_groups` and
`BtrfsVolume::free_space` parse the three trees, and
`scripts/check-btrfs-image.sh` checks, on a volume `mkfs.btrfs` made, that
each group's `length - sum(free lengths) == used` -- three groups, three
agreements, and the assertion fails when either key field is read the other
way round.

The **choosing** half: `choose_metadata_block` answers a bytenr without
touching the device, and it is checked two ways.  Against a real volume, the
block it picks is inside a free range, aligned to `nodesize`, and **not named
by any extent item** -- the second opinion, because the free space tree and
the extent tree are written by different paths.  On constructed ranges, five
host tests state the rules a real volume cannot show: a range whose start is
unaligned is served from the first aligned offset inside it, a range too
short after rounding is skipped rather than served short, a data group is
never chosen for a tree block, no room is `NoSpace`, and the choice is the
lowest address that fits.  Deleting the alignment, or dropping the metadata
group filter, fails those tests; both were run.

The **writing primitive**: `write_node` stamps a node's `bytenr`, its
`generation` and its checksum, and writes it to **every** copy of its
logical address.  That last part is the whole reason it is its own change:
the measured volume's metadata chunk is DUP, with stripes 32 MiB apart, and
a write that updated one would leave the volume's own redundancy disagreeing
with itself -- a reader picking the other stripe would see the old block.
The check proves it three ways on a real volume: both physical copies carry
the new generation, both carry a checksum `crc32c(node[32..])` agrees with,
and the trees that were already there still read back through the same
checksum verification.  Writing one copy, or covering the wrong byte range in
the checksum, both fail it.

**The commit's last write**: `write_superblock` advances the generation,
points `root` at the new tree root, and writes both copies -- 64 KiB and
64 MiB -- each stamped with its own `bytenr`.  Measured, the two copies of a
volume `mkfs.btrfs` made differ in exactly six bytes: the 4-byte checksum and
the 8-byte `bytenr`.  So the mirror cannot copy the primary's address without
sending a reader to the wrong place.  The check asserts per copy: the magic,
its own address, the new generation, the new root, and a checksum over byte 32
on.  Writing only the primary fails, stamping both with the primary's address
fails, and hashing the wrong range fails.

**The leaf builder and the chain**: `build_leaf` lays items out as the format
does -- headers from byte 101 upwards, payloads from the node's end downwards,
data offsets relative to byte 101 -- and `write_leaf` joins it to `write_node`.
On a real volume the check runs the whole chain: choose an address, take the
extent tree's own items out of the leaf `mkfs.btrfs` wrote, build, write, read
back through the verifying reader, and compare every key and payload.  The gap
between the item area and the data area is deliberately not compared: a real
leaf keeps stale item headers there, which is not a rule a builder must
reproduce.

**The claim's three edits**: `apply_claim_to_free_space`,
`apply_claim_to_extent_tree` and `apply_claim_to_block_group` compute what a
claim does to each tree, and `claim_metadata_block` runs them on a real
volume's items.  The identities are asserted as equalities: the free range
loses exactly one block, the extent tree gains exactly one `METADATA_ITEM` in
key order, and `used` grows by exactly that block.  Three mutations were run
and each fails.

**The commit**: `plan_claim` computes it and `commit_claim` writes it -- three
blocks taken, three `METADATA_ITEM`s added, two `ROOT_ITEM`s moved, three
blocks released, the superblock last -- and `btrfs check` accepts the volume
it leaves.  Giving a block back turned out to be part of the same transaction
rather than a second change: the first version did not, and `btrfs check`
named every replaced block as a reference mismatch.

**What stays owed** is not correctness but scope.  A claim this driver makes
is one it also has to be asked for: no syscall reaches it, `write` still
answers `PermissionDenied` on a Btrfs volume, and the checksum tree RFC 0013
describes is still the next document.

## Motivation

[RFC 0013](0013-let-btrfs-update-the-checksum-tree.md) established the order:
a checksum-tree update rewrites a leaf, a rewritten leaf needs a new bytenr,
and nothing in this driver can choose one.  So the checksum tree waits on
this; this document is the first half of that work.

The scope is deliberately narrow, and this is the part worth stating: the
allocator is built to serve **this driver's own metadata rewrites**, not to
be a general Btrfs allocator.  It picks the smallest free range that fits, in
one block group, for a tree block.  It does not do data extents, it does not
balance, it does not allocate a new chunk.

## Current state

The parts this decision has to fit into, measured on a volume
`mkfs.btrfs` made, not on the host fixtures:

**The volume says it has a free space tree, in two flags.**  `compat_ro_flags`
is `0x3`: bit 0 `FREE_SPACE_TREE` and bit 1 `FREE_SPACE_TREE_VALID`.  The
first says the tree exists, the second says the cached state in it is current.
A driver that read only the first would have to rebuild it from the extent
tree; this one can trust it.  `fs/src/btrfs/types.rs` parses neither flag
today.

**The tree is objectid 10, and its items are three key types.**  From
`include/uapi/linux/btrfs_tree.h`: `FREE_SPACE_INFO_KEY` 198,
`FREE_SPACE_EXTENT_KEY` 199, `FREE_SPACE_BITMAP_KEY` 200.  The measured
volume's tree is one leaf at level 0 with seven items.

**The block group a metadata allocation lands in is a chunk's first
`stripe_len`-sized unit.**  On the measured volume the metadata chunk is at
logical `0x1d00000`, `0x2000000` bytes, DUP (two stripes, one at physical
`0x2500000` and one at `0x4500000`), and its block group item says
`used = 131072`.

**`BLOCK_GROUP_ITEM_KEY` 192 carries the group's used count.**
`btrfs_block_group_item` is `{ used, chunk_objectid, flags }`, 24 bytes.
`chunk_objectid` is `256`, `BTRFS_FIRST_CHUNK_TREE_OBJECTID`, on every group
the measured volume has.

**The extent tree records both shapes of block.**  `EXTENT_ITEM_KEY` 168 for
a data extent, and `METADATA_ITEM_KEY` 169 for a tree block.  169 exists
because the volume sets `SKINNY_METADATA` (incompat bit 8): a metadata block's
extent item carries no `tree_block_info`, and its key's `offset` is the
block's level rather than its length.  The measured volume's extent tree is
one leaf holding thirteen items: **one** `EXTENT_ITEM`, **nine**
`METADATA_ITEM`s and **three** `BLOCK_GROUP_ITEM`s.  A driver that read only
`EXTENT_ITEM` would therefore see one of the ten blocks, and this document's
allocator writes exactly the 169 shape it needs to read back.

**`FREE_SPACE_EXTENT`'s length is in its key, and its data size is zero.**
This is the fact a reader will get wrong first, so it is stated with its
proof: on the measured volume the metadata group's one free extent is
`(objectid 0x1d00000, type 199, offset 0x1fe0000)` with `data_size = 0`, and
`0x2000000 - 0x1fe0000 = 0x20000`, which is exactly the `used` the same
group's block group item reports.  The `offset` is the free range's
**length**, and the free range starts at the end of what is used.

**Nothing in the driver reads any of this.**  `fs/src/btrfs/types.rs` defines
eight key types, none of them 168, 169, 192, 198, 199 or 200.

## Design

### The decision

**Allocate from the free space tree, and update three trees per change,
with the free space tree's own leaf rewritten through the same path the
checksum tree will use.**

The alternative -- rebuilding free space by walking the extent tree -- loses
because the volume already answered the question, and a rebuild is the
expensive half of a mount done on every write.

### What an allocation does

`allocate(block_group, len)` returns a bytenr or `NoSpace`:

1. Find the block group's `FREE_SPACE_INFO` item, then its `FREE_SPACE_EXTENT`
   items.  A group whose `flags` bit 0 is set keeps bitmaps instead, and this
   document refuses those, because the measured volume has none and a bitmap
   reader nobody has exercised is a claim this tree's rules do not allow.
2. Take the first free range that is at least `len` long.  Doing it by first
   fit rather than best fit is a decision: the measured volume's free extents
   are large and few, so first fit wastes nothing measurable, and best fit
   would need every free extent in memory to choose between them.
3. Write three items: shrink or remove the free extent in the free space
   tree, add a `METADATA_ITEM` (169) for the block in the extent tree, and add
   `len` to the block group's `used`.
4. Add the free space tree's own leaf rewrite to the transaction, because
   step 3 just changed that tree too, and its leaf is one of the blocks the
   next allocation must not hand out twice.

### What a release does

The mirror, and the reason it is in the same document: a transaction that
rewrites a leaf frees the old one, so an allocator without a release would
leak a metadata block per write, and a volume would run out on a long boot.
Release merges with an adjacent free extent when one touches, which is what
keeps the free list from growing one entry per write.

### The transaction, named

Both operations take part in **one** generation.  The allocator does not
write the superblock; it answers what changed, and
[RFC 0013](0013-let-btrfs-update-the-checksum-tree.md)'s update writes the
superblock last with the generation that names every block it wrote.  A
crash between two writes leaves the old generation, which is why the order
matters and why it is stated here rather than left to the caller.

### What is refused

- **`NoSpace`** when no free range in the group is long enough, which is the
  honest answer and not a silent fallback to another group.  A driver that
  fell back would be a driver that allocated in a chunk it had not checked.
- **`Unsupported`** for a group whose free space is kept in bitmaps
  (`FREE_SPACE_USING_BITMAPS`), and for a volume without
  `FREE_SPACE_TREE_VALID`, because the second says the tree may be stale and
  rebuilding it is the other half of a mount.
- **`PermissionDenied`** for a data extent: this document allocates metadata
  blocks for the driver's own rewrites and nothing else.  Writing a file's
  data is RFC 0012's path, and growing a file is the allocation-plus-tree-
  update RFC 0012 refused.

## Alternatives

- **Rebuild free space from the extent tree at mount, and keep it in RAM.**
  It loses because the volume carries the answer, and the rebuild is a walk
  of every extent item on every mount -- 169 items on a fresh volume, and a
  real one has millions.  It is the fallback a volume without
  `FREE_SPACE_TREE` would need, and this document refuses that volume instead.
- **Allocate by appending past the highest bytenr in use.**  It is what RFC
  0009 does for EROFS, and it loses here because a Btrfs chunk's space is not
  contiguous with the next chunk: appending past what is used would leave the
  group's `used` disagreeing with its free space, and the next `btrfs check`
  would report it.
- **Best fit instead of first fit.**  It loses on measurement: the free
  extents on the measured volume are one to two per group, so there is
  nothing to choose between, and best fit costs a full read of the group's
  free list per allocation.
- **Do nothing, and let the checksum tree allocate outside any chunk.**  It
  is the alternative RFC 0013 already refused: a bytenr no chunk covers is a
  block the chunk map cannot translate, so the write would be unreachable
  after a remount.

## Drawbacks

- **Three trees per allocation.**  The free space tree, the extent tree and
  the block group item, and each is a leaf rewrite with its own parents.  So
  one data write grows from "a leaf and its parents" to "three leaves and
  their parents", and the transaction is what keeps it one generation.
- **First fit is a policy with a measurement behind it now.**  A fragmented
  volume was made and first fit was read on it; it takes the lowest range that
  fits, which for a 4 KiB allocation also preserves the large ranges.  What
  would reopen this is an allocation larger than the smallest range worth
  keeping, and nothing in this driver makes one.
- **No chunk allocation, in this document.**  A group that fills up is
  `NoSpace`, not a new chunk.  Growing a volume means writing a chunk item, a
  device extent and a block group in one transaction, which is [RFC
  0019](0019-let-btrfs-grow-a-chunk-when-a-group-fills.md).

## Compatibility and migration

No syscall or wire record changes, and the census does not move.  When this
document was written `write` still answered `PermissionDenied` on a Btrfs
volume, because the allocator is a prerequisite for RFC 0013's update and that
is what makes `write` servable.  Both halves landed and
[RFC 0015](0015-let-a-btrfs-write-answer-through-write.md) served the write,
so the prerequisite this paragraph recorded is now the path a write takes.

The driver refuses a volume without `FREE_SPACE_TREE_VALID` rather than
falling back, so a volume it could read and now refuses is a volume whose
free space it could not have trusted.  That is a narrowing, and it is the
honest direction when the alternative is writing into a block the free space
tree had already given out.

## How this is proven

The host suite plus the foreign judge, the same pair the checksum tree will
use.

**What the reading half is proven by, now.**  `scripts/check-btrfs-image.sh`
builds a volume `mkfs.btrfs` made and reads its three trees through the
driver.  The assertion is the format's own arithmetic, per group:
`group length - sum(free lengths) == used`, where the length and the `used`
come from the **extent tree** and the free lengths from the **free space
tree**.  Three groups, three agreements.  It is checked per group and not
once, because one group agreeing is the shape a parser that reads one key
field the wrong way round still passes.

The two mutations that matter here were run and both fail the check: reading
a `FREE_SPACE_EXTENT`'s length from the wrong field, so the free total is
zero and `length - 0 != used`; and swapping `FREE_SPACE_INFO`'s objectid and
offset, which is the asymmetry this document warns about, so no group matches
its own free space at all.

**What the choosing half is proven by, now.**  Two ways, because the rules
split into ones a real volume shows and ones it does not.

Against the volume `mkfs.btrfs` made, the block `choose_metadata_block`
answers is asserted to be inside a free range, aligned to `nodesize`, and
**not named by any extent item**.  The third is the one that matters and the
reason it is asserted separately: the free space tree and the extent tree are
written by different paths, so a driver that consults one can hand out a
block the other still holds.  The check reads every extent item to have that
second opinion.

On constructed ranges, five host tests state what a real volume cannot show,
because its metadata groups happen to hold aligned free ranges: a range whose
start is unaligned is served from the first aligned offset inside it; a range
too short **after** rounding is skipped rather than served short; a data
group is never chosen; no room is `NoSpace`; and the choice is the lowest
address that fits, so two runs agree.  The unaligned case is not
hypothetical: a real volume holds a free range starting at `0xd02000` with
`nodesize` 16384, which is 8 KiB into a node.

The mutations were run.  Deleting the rounding fails two of the five tests.
Dropping the metadata group filter fails a third.

**The host tests and the writing half, when it lands.**  A fixture built to
the measured layout, one whose `compat_ro_flags` names the free space tree,
whose block group items carry `used`, and whose free space items carry their
length in the key:

- an allocation answers a bytenr inside the group's free range, and a second
  allocation answers a different one;
- the free extent shrinks by the allocation's length, and the block group's
  `used` grows by it, so the two agree;
- a release gives the block back, merges with its neighbour when one touches,
  and the item count does not grow across a write-then-release;
- an allocation with no free range long enough is `NoSpace` and changes
  nothing;
- a group with the bitmap flag, and a volume without
  `FREE_SPACE_TREE_VALID`, are both refused with `Unsupported`.  The second
  is already in the tree: `BtrfsVolume::free_space` refuses it before it
  reads anything.

**The foreign judge, extended**: the check gains a section that allocates and
releases through the driver and then has `btrfs check` walk the volume.  A
free space tree that disagrees with the extent tree is what `btrfs check`
reports, so that is the check that would catch the writing half's own bug
class.

**The writing half's mutations**: do not shrink the free extent, so the next
allocation hands out a block twice and `btrfs check` reports it; do not bump
the block group's `used`, so the group's arithmetic disagrees with its free
space; and do not merge on release, so the item count grows without bound
across a write-then-release and the third allocation fails sooner than it
should.

**What is not proven, named**: fragmenting a volume until first fit matters
badly enough to change policy.  A fragmented volume now exists -- see "Best
fit" below, which reports what first fit chose on it -- but the measurement
argues the opposite of its own question: with a 4 KiB allocation, choosing the
small hole is the behaviour one wants, so no policy change is owed.

## Where this stands

Implemented.  Both halves this document names are in the tree, each judged by
the test the section above asked for:

- **Reading**: `BtrfsVolume::free_space` reads the free space tree, and
  `scripts/check-btrfs-image.sh` asserts the per-group arithmetic
  `length - sum(free lengths) == used` against a volume `mkfs.btrfs` made.
  Both encodings the format stores a group's free space in are read: extents,
  and bitmaps decoded to the same range list, one bit per sector with a set
  bit meaning free.  `a_bitmap_group_reads_as_ranges_and_its_arithmetic_holds`
  is the fixture, and the encoding behind it was measured on a fragmented
  volume rather than inferred.
- **Choosing**: `choose_metadata_block` answers an aligned block inside a
  free range that no extent item names, checked against a real volume, and
  the five constructed-range tests state the rules a real volume cannot show.
- **Writing**: `claim_metadata_block` and `apply_claim_to_extent_tree` move
  the block, and `a_committed_claim_is_a_volume_btrfs_check_accepts` hands
  the result to `btrfs check`, which accepts it.  The claim is what
  [RFC 0013](0013-let-btrfs-update-the-checksum-tree.md)'s transaction uses
  for every new block, so this path runs on every served Btrfs write.

The `apply_claim_to_extent_tree` defect this path found is
[RFC 0017](0017-let-the-volume-a-boot-builds-take-a-write.md)'s record: it
refused a block when any item carried its objectid, and a
`BLOCK_GROUP_ITEM`'s objectid is its group's start, so first fit refused the
first block of a group exactly where a volume the formatter builds begins.

**What stays owed** is chunk allocation, and it is written down rather than
left here: [RFC 0019](0019-let-btrfs-grow-a-chunk-when-a-group-fills.md).
Bitmaps came off the list: they are read, and the encoding is measured.  The
policy question came off too, with an answer rather than a change: the
fragmented volume showed first fit choosing small ranges, which is what a
4 KiB allocation wants.

## Unresolved questions

- **Bitmaps.**  **Answered and implemented.**  A group whose free space is
  stored as bitmaps is now read: the bitmap is decoded into the same range
  list an extent-stored group carries, so first fit and the image check's
  arithmetic see one shape.  The encoding was measured on a volume
  `mkfs.btrfs` made and then fragmented by creating and deleting two hundred
  files: one bit per **sector**, least-significant bit first, a set bit means
  **free**.  The group was 6684672 bytes, which is 1632 sectors, and the
  payload was 204 bytes, which is 1632 bits; the eight metadata blocks it held
  were exactly the eight clear bits, and the five runs of set bits are what
  the decoder answers.  This entry asked for "a volume `mkfs.btrfs` makes with
  small groups", and that turned out not to be how the format decides:
  bitmaps appear when **fragmentation** makes the runs numerous, not when the
  group is small.  No `mkfs.btrfs` option produces one from an empty volume.
- **Chunk allocation.**  Growing a volume means a chunk item, a device
  extent, and the system chunk array Btrfs's own bootstrap uses.  That is the
  third document this path needs, and it is [RFC
  0019](0019-let-btrfs-grow-a-chunk-when-a-group-fills.md): the chunk, the
  device extent, the block group, the free space entry, and the transaction
  that writes all of them in one generation.
- **Best fit.**  **Answered by measurement, and first fit stays.**  A
  fragmented volume now exists: 64 MiB, 120 files created and every other one
  deleted, whose three metadata groups carried 17, 18 and 37 free ranges with
  the largest range in one of them **8 MiB**.  First fit answers the lowest
  range that fits, and on that volume it chose a 256 KiB range where an 8 MiB
  one was available, and a **4 KiB** range where a 299 KiB one was.

  That looks wrong and is not, for a reason this document's own scope states:
  an allocation here is `node_size` bytes, which is 4096, so **every** range
  of 4 KiB or more serves it equally well.  Which range is taken therefore
  costs nothing at the moment of choosing, and what it costs later is
  fragmentation -- and there first fit is what one wants: it fills the small
  range and leaves the large one whole, where a policy that took the largest
  first would shatter it and leave the small holes for later.  So the
  measurement does not argue for best fit; it argues that the policy is right
  for the size of allocation this driver makes, and it would stop being right
  only if an allocation grew past the smallest range worth keeping.

  `first_fit_takes_the_lowest_range_that_fits_and_leaves_the_large_ones`
  asserts the two facts that make it right: a range smaller than the request is
  skipped, and with two ranges that fit, the lower one is taken.  Reversing the
  loop fails it.
