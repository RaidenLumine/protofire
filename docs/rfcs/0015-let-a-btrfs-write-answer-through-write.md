# RFC 0015: Let a Btrfs write answer through `write`

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-22
- **Supersedes:** none

## Summary

Let `BtrfsVNode::write` serve a write instead of answering
`PermissionDenied`.  [RFC 0012](0012-let-btrfs-write-into-an-uncompressed-extent.md)
kept it refused for exactly one reason -- "the checksum tree is the project
that would make `write` servable" -- and that project is now built:
`write_file_verified` moves four leaves in one generation and `btrfs check`
accepts the volume it leaves.  The refusal's premise is gone, so the refusal
should go with it.

The work is not a flag flip.  A `BtrfsVNode` does not hold the volume it came
from, and a write needs the volume's superblock, its tree roots and its block
groups.  So the change has two parts: the volume becomes shareable, and
`write` delegates to it.

## Motivation

`docs/status.md` used to record, in the filesystem section, that `write`
"still answers `PermissionDenied` on a Btrfs volume, which is the other half of
the same decision: the served call and the refusal are one choice".  That was
true when the choice was made, and this document's own change is what retired
the sentence.  RFC 0012 named the condition under which it would stop being
true:

> A later RFC that builds it makes `write` servable and retires
> `write_unverified`.

The tree now carries that later work: RFC 0013's checksum update, RFC 0014's
allocator, and the four-leaf transaction that joins them.  So the condition
RFC 0012 stated has been met, and leaving `write` refused makes the tree's
documentation describe a state its code has left.

What a caller loses today is not a little: `write` is the call every program
uses, `write_unverified` reaches nothing from ring 3, and a Btrfs volume
mounted by this tree is the only filesystem here that a program cannot write
to through the ordinary interface.

## Current state

The parts this decision has to fit into, by file and by measurement.

**The served write exists and is judged.**  `BtrfsVolume::write_file_verified`
writes whole sectors into an existing uncompressed extent, computes the
checksums for exactly those sectors, and moves four leaves -- the extent
tree's, the free space tree's, the root tree's and the checksum tree's -- with
the replaced blocks released and the superblock last.
`scripts/check-btrfs-image.sh` hands that volume to `btrfs-progs` and prints
`btrfs check accepted the volume the served write left`.

**A node does not hold its volume.**  `BtrfsVNode` is
`{ name, kind, size, extents, devices, chunk_map, profiler }`.  The three
fields a transaction needs and it lacks are the superblock, the tree roots
(which `BtrfsVolume` keeps as `sb` and, for the fields a commit moves, as
`moving`) and the block groups (read on demand through
`BtrfsVolume::block_groups`).  Copying them into every node would put a second
copy of the volume's identity in each one, and the generation in those copies
would go stale on the first write.  That is no longer a prediction: the same
staleness inside `BtrfsVolume` itself made a second write plan the first
one's transaction over again -- the same generation, the same four bytenrs --
and `btrfs check --check-data-csum` rejected the volume it left.  A copy in
every node would be that failure in every node, with no single place to
advance it from.

**`BtrfsVolume` is not shared.**  It is constructed by `open` and held by
value; there is no `Arc` around it, so a node cannot point back at it.  Every
construction site is in `fs/src/btrfs/tests.rs`, which means the refactor's
blast radius is the driver and its own suite -- the VFS does not mount Btrfs
today, so no other crate holds the type.

**`write_unverified` still has a job.**  It serves an extent write without
touching the checksums, and RFC 0012 kept it for a caller that accepts that.
Nothing about serving `write` removes the need for a call that says what it
costs; it removes the need for it to be the *only* write path.

**The VFS's contract is `write`.**  `fs/src/vnode.rs`'s `VNode::write` is what
every program reaches, and `fs/src/mount.rs`'s path is what a program's handle
goes through.  A filesystem that answers `PermissionDenied` there is one the
VFS cannot write to, whatever else it offers.

## Design

### The decision

**`write` serves a write into an existing uncompressed extent, and answers
`PermissionDenied` only for the shapes this driver cannot update honestly.**
The shapes are the same ones `write_file_verified` already refuses: a
compressed extent, an inline extent, a write that would change the length, and
a write that is not sector-aligned in and out.

That last one deserves its own sentence, because it is the one a caller will
meet first: a checksum covers a whole sector, so a write of 500 bytes inside a
4096-byte sector has no checksum that describes it.  The refusal names
`InvalidArgument` and says the length must be sector-aligned -- the caller can
meet that, and nothing else in the refusal is about the format.

### What moves

**`BtrfsVolume` becomes `Arc<BtrfsVolumeInner>` in everything but name.**  The
minimal change is a private inner type holding the fields the driver already
has, with the existing methods delegating; `open` answers `Arc<...>`.  A
`BtrfsVNode` then carries `Arc<BtrfsVolumeInner>` and delegates `write` to the
volume's own path.

Two alternatives were considered and both lose:

- **Copy the superblock and roots into each node.**  It loses because the
  generation is exactly the field a write changes, and every other node's
  copy would then be one generation behind.  A node holding a stale
  generation is a node that would write a tree block into the previous
  transaction.
- **Make `write` re-`open` the volume from the devices.**  It loses because
  `open` reads the superblock and every tree root, and doing that per write
  is a mount's worth of reads for one sector's worth of bytes.

### What `write` does

`BtrfsVNode::write(offset, buffer)` calls the volume's
`write_file_verified` and answers `Ok(buffer.len())`.  The volume's function
already refuses what it cannot serve, so `write` inherits those refusals
without restating them -- one place decides, and `write` is a name for it.

`write_unverified` stays, unchanged, with its own name and its own refusal of
the checksum gap.  It is now a *narrower* call than `write` rather than the
only one, which is the shape RFC 0012 was reaching for when it said the call
should carry its cost.

### What does not move

- The checksum path, the allocator, the transaction: `write` delegates and
  adds no arithmetic of its own.
- The ABI: no syscall changes.  A program's `write` already reaches
  `VNode::write`, so nothing new is exposed -- a volume that answered
  `PermissionDenied` now answers bytes.
- `write_unverified`'s name, signature and behaviour.

## Alternatives

- **Serve `write` by widening `write_unverified` to serve more shapes.**  It
  loses because the shapes it refuses are refusals of the *format*, not of the
  call: a compressed extent needs a compressor and a checksum over its output.
- **Keep `write` refused and add a new VFS method.**  It loses because the
  VFS's contract is `write`, and a second method every caller has to know
  about is the same mistake in the other direction.
- **Serve `write` for aligned sectors only, and refuse the rest with
  `PermissionDenied`.**  It is what this document does, except the refusal is
  `InvalidArgument`: a caller can fix an alignment, and `PermissionDenied`
  says it cannot.

## Drawbacks

- **A node now holds its volume, so the two cannot be dropped separately.**
  That is a cycle the `Arc` does not have (a volume does not hold its nodes),
  so a node outliving its volume is impossible and a volume outliving its
  nodes is the normal case.
- **`write`'s refusals are inherited, not restated.**  A reader of
  `BtrfsVNode::write` sees a delegation and has to follow it to learn what it
  refuses.  That is the cost of one place deciding, and it is the cheaper
  direction: two copies of a refusal list drift.
- **A sector-aligned length is a new requirement on callers.**  It is the
  format's, and RFC 0011 and RFC 0012 already stated it for their own paths.

## Compatibility and migration

No syscall or wire record changes.  A program that wrote to a Btrfs file was
answered `PermissionDenied` and now gets bytes; a program that read one sees
nothing.  `write_unverified` keeps its signature and behaviour, so its callers
see nothing either.

The census's paragraph saying `write` "still answers `PermissionDenied`" was
to move with the change, and RFC 0012's status gains a line saying the
condition it named has been met.

The census does not move: this is not a syscall.

## How this is proven

The host suite plus the foreign judge, the same pair RFC 0014 used.

**The host tests**: a `write` through the `VNode` trait into an existing
uncompressed extent reads back through a fresh mount, and a `write` to a
compressed extent, an inline extent, a write past the size and an unaligned
write each keep their own refusal.  The suite already has the parts; what is
new is the delegation, so the test that matters is the one that goes through
`VNode::write` and not through `write_file_verified`.

**The foreign judge**: `scripts/check-btrfs-image.sh` gains a section that
writes through `VNode::write` and hands the volume to `btrfs check`.  It
already does this for `write_file_verified`; the addition is that the call
goes through the trait, so the path a program takes is the path judged.

**The mutation**: make `write` call `write_unverified` instead, so the data
lands and the checksums do not, and `btrfs check` reports it.  That is the
defect this document exists to prevent, and the judge that caught it three
times already.

**What is not proven**: a program writing through a mount.  No boot mounted
Btrfs when this was written, so it was a library-level `write`.  A boot mounts
one now -- [RFC 0016](0016-let-btrfs-build-the-volume-it-boots.md) builds the
volume the boot mounts at `/btrfs` -- but that volume carries no free space
tree, so it reads and does not commit.  A program's `write` reaching this path
still waits on a formatter that writes one.

## Where this stands

Implemented in `cdc4602f`'s successor, and the three predictions above were
checked one at a time.

- **The host test** is
  `a_write_through_the_vnode_trait_passes_btrfs_check`.  It was the served
  write's test before this moved, and now it calls `VNode::write` twice -- the
  same two sectors, because the second write is what catches a stale view.
  Two further host tests pin the refusals `write` inherits:
  `write_inherits_the_volumes_refusals` and
  `btrfs_multi_device_write_inherits_the_refusals`.
- **The foreign judge** is the same section of `scripts/check-btrfs-image.sh`,
  and it reads `btrfs check accepted the volume the served write left, data
  checksums included`.
- **The mutation** was run twice, and both failed as predicted.  `write`
  calling `write_unverified` makes the host test fail at its first assertion,
  and a volume written that way is rejected by
  `btrfs check --check-data-csum` on its own:
  `mirror 1 bytenr 13631488 csum 0x82926142 expected csum 0x9e5059c1`.

Two things the implementation changed from what this document predicted:

- **`open` answers `Arc<BtrfsVolume>`.**  The document said "`Arc` in
  everything but name", and the smaller change was to make `open` return the
  `Arc` and let the volume hold a `Weak` to itself, installed by
  `Arc::new_cyclic`.  No inner type was needed, and no method signature
  changed.
- **A whole-sector write past the file's bytes is still `PermissionDenied`.**
  The document listed "a write that would change the length" among the
  refusals without naming its code.  It is the version `write_extent` already
  answered, so `write` inherits it: growth is `PermissionDenied` because the
  format cannot be talked into it, while a ragged length is
  `InvalidArgument` because the caller can fix that.

## Unresolved questions

- **Mounting Btrfs at boot.**  A served `write` that no program can reach is
  still a library's.  The zone dispatch in `fs/src/filesystem` is what a boot
  would need, and it is a step of its own.
- **A check-and-repair pass.**  `check_and_repair` counts issues and repairs
  none; a volume whose checksums a write has kept current is one it could
  verify, and that is a different document.
- **Writing through a page cache.**  Every write here goes to the device
  through the caller's buffer; a cached write would need a dirty-page record
  and a flush, which is the VFS's business and not this driver's.
