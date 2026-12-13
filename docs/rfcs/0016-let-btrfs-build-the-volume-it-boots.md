# RFC 0016: Let Btrfs build the volume it boots from

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-23
- **Supersedes:** none

## Summary

Make a Btrfs volume part of what a boot **constructs**, the way the PyroFS
volume already is, and mount it at `/btrfs`.  The driver can read and write a
volume; what it cannot do is make one, and a boot cannot mount a volume nobody
built.  So this document is about a **formatter** first and a mount second:
`fs/src/btrfs/format.rs` writes the smallest volume this driver and
`btrfs-progs` both accept, and the boot builds one, mounts it, and reads a file
back through the mount table.

## Motivation

[RFC 0015](0015-let-a-btrfs-write-answer-through-write.md) made `write` serve,
and its own "what is not proven" section names the gap this document closes: "a
program writing through a mount.  No boot mounts Btrfs, so this is a
library-level `write` and the mount path is the change after it."  `docs/status.md`
records the same sentence, and RFC 0015's "Unresolved questions" lists mounting
first.

Today `BtrfsVolume::open` has **no caller outside `fs/src/btrfs/tests.rs`**.
Every Btrfs test drives the driver from the host against an image
`mkfs.btrfs` made, which is the right judge and not a boot: nothing on a
machine resolves a Btrfs path, so nothing on a machine can reach the write RFC
0015 served.

### The volume has to be built, not shipped

`kernel/src/volume.rs`'s own header states the rule this document has to obey:

> A volume in the tree would be one nobody rebuilt, and a format change would
> find the stale copy before it found the code.  So the boot builds its PyroFS
> image, writes it to a real disk when the machine has one, mounts it through
> the driver, and reads a file back.

`fs::pyrofs::PyroFs::build_image` is that half for PyroFS.  Btrfs has no
counterpart, so obeying the rule for Btrfs means writing one -- and the
alternative, shipping an image `mkfs.btrfs` made, is the exact failure the rule
exists to prevent: a format change would find the frozen image before it found
the driver.

## Current state

Measured, on a volume `mkfs.btrfs -r ... --mixed` made, 32 MiB, which is the
shape this document targets.

**Every tree is a single leaf.**  `nodesize` is 4096 with `--mixed`, and a
32 MiB volume puts the chunk tree, the root tree, the FS tree, the extent tree,
the device tree, the uuid tree the free space tree and the checksum tree one
leaf deep.  `read_level` 0 and `root_level` 0 throughout, so the formatter never
writes a pointer node.

**Three chunks cover the volume.**  Measured, the chunk tree holds:

| logical start | length | type |
|---|---|---|
| `0x100000` | 4 MiB | `SYSTEM` (single stripe) |
| `0x500000` | 3.2 MiB | `METADATA|DUP` |

and the mixed volume folds data into the metadata chunk, which is why there is
no separate data chunk on it.  The `sys_chunk_array` in the superblock carries
97 bytes: the `SYSTEM` chunk, which is what `ChunkMap::bootstrap`
(`fs/src/btrfs/fs.rs:869`) needs before it can read the chunk tree at all.

**The boot already has a disk nothing mounts.**  On x86_64 the AHCI controller
brings up a 32 MiB disk, records it as block device 1, and prints
`protofire: ahci0 far block answers PFATAH01`
(`tools/xtask/src/gate/expected/required/x86_64.rs`, in its `lines`).  Nothing mounts it;
the far-block magic is the whole of its proof today.  It is the natural home
for a Btrfs volume: no
new machine argument, no new device, one disk that gains a second job.

**The driver opens and reads that shape.**  Measured during this document's
writing: a 32 MiB `--mixed` volume built from a directory holding one file
opens with `BtrfsVolume::open`, lists the name, and returns the file's bytes
byte for byte; `btrfs check --readonly` reports `no error found`.  So the
target the formatter has to hit is known good against both judges.

**The primitives exist and are the formatter's.**  `build_leaf`
(`fs/src/btrfs/fs.rs:1047`), `write_node` (`:1885`) and `write_superblock`
(`:1928`) already lay out a leaf, stamp a node's address, generation and
checksum, and write the superblock to both copies.  They were written to
*parse* what `mkfs.btrfs` produced; a formatter is their first forward use.
They are `pub` inside a `pub(crate)` module (`fs/src/btrfs/mod.rs:37`), so a
formatter in the same crate reaches them without widening anything.

## Design

### The decision

**A formatter in `fs/src/btrfs/format.rs`, `BtrfsVolume::format`, builds a
volume in memory and the boot mounts it.**  The formatter's output is a
`Vec<u8>` the same way `PyroFs::build_image`'s is, and the boot treats the two
alike: build, put on a device, open, mount, read.

The volume it writes is the smallest one both judges accept: `--mixed`
geometry, 4096-byte nodes, one `SYSTEM` chunk in the system chunk array, one
`METADATA|DUP` chunk holding every tree, one directory inode and one file.

### What the formatter writes, and in what order

The order is the format's, because a reader walks it in that order:

1. **The `SYSTEM` chunk**, which the superblock's `sys_chunk_array` must name
   before `ChunkMap::bootstrap` can read anything.  It holds the chunk tree.
2. **The chunk tree**, whose `DEV_ITEM` names the device and whose two
   `CHUNK_ITEM`s name the `SYSTEM` chunk and the mixed chunk.  Once this leaf
   exists, the map can be built from the superblock alone.
3. **The trees the root tree names** -- FS, extent, device, checksum, free
   space, uuid -- each one leaf, each at an address inside the mixed chunk.
4. **The root tree**, holding one `ROOT_ITEM` per tree above plus the
   `ROOT_TREE_DIR` inode and directory entry the format requires.
5. **The data**, which for one small file is an **inline extent** in the FS
   tree's leaf: no data block to allocate, no checksum entry, no data chunk.
   That is not a shortcut for its own sake -- it is why a 32 MiB volume can
   hold a file with no data block group at all.
6. **The superblock**, last, naming the root tree and the chunk tree, with its
   own checksum over byte 32 on.

The free space tree is written with what each chunk has left, so the allocator
RFC 0014 built can claim a block on the first commit this volume ever sees.

### Where the boot mounts it

`/btrfs`, built at boot, mounted like `/tmp` and `/cdrom`, and read through the
`MountTable` rather than the volume -- the same doubt the disc's read answers,
and the same line it prints.  On a machine with the AHCI disk the volume is
written to that disk and read back through the controller; on a machine without
one the volume is written to the in-memory fallback, exactly as the PyroFS
volume is.  That keeps every machine booting and makes the disk an extra
proof rather than a requirement.

### What the formatter does not do

- **No compression.**  The file is stored uncompressed, inline.
- **No data block group.**  With one inline file there is nothing to put in
  one, and a volume with an empty data group is a shape `btrfs check` dislikes.
- **No second device, no RAID, no chunk allocation.**  One chunk of each kind,
  sized to the volume.
- **No trees deeper than one leaf.**  The size is chosen so this is true, and
  the formatter refuses a volume too small rather than writing a tree it cannot
  make single-leaf.

## Alternatives

- **Ship an image `mkfs.btrfs` made.**  It loses twice: `kernel/src/volume.rs`
  states the rule against it, and a format change would find the stale image
  before the driver.  It is the option the rule was written for.
- **Have `xtask` run `mkfs.btrfs` and hand the image to the guest.**  It loses
  because it makes `btrfs-progs` a gate dependency on every machine that boots
  the image, where today the gate needs only a toolchain and QEMU; and it moves
  the volume's construction off the machine and onto the host, so a boot's log
  would prove the driver can read what the host made rather than that the tree
  can make a volume.  The host-built volume keeps its job as the **judge** --
  `scripts/check-btrfs-image.sh` -- which is the role it is good at.
- **Separate data and metadata chunks, as an older `mkfs.btrfs` makes them.**
  It loses because a data chunk with no data in it is free space `btrfs check`
  reports on, so the volume would need padding to look honest.  The mixed
  geometry exists to make a small volume well-formed.
- **Only mount, and leave the volume's construction for later.**  It loses
  because there is nothing to mount.  Measured during this document's writing:
  a mount with no volume behind it is a `halt`.

## Drawbacks

- **The formatter is a second writer of the format.**  A driver that reads and
  a formatter that writes can disagree, and the disagreement is a volume each
  one accepts and the other does not.  The mitigation is the judge, not a
  promise: every formatter output goes through `btrfs check`, the same tool
  that found three real defects in the write path.
- **A mixed geometry is not what a modern `mkfs.btrfs` makes by default.**  The
  formatter's output is a shape a reader must handle and a default `mkfs` will
  not produce, which is one more shape for the reader to be wrong about.  The
  driver is measured against it before the mount is written, which is why this
  document's "current state" records that measurement.
- **The AHCI disk's far-block magic moves.**  A Btrfs volume written over the
  disk covers its far block, so the `PFATAH01` probe must either run before
  the format or move to a block the volume does not use.  This is the one
  existing gate line the change touches.

## Compatibility and migration

No format, ABI or wire record changes.  The boot gains a mount, a line and a
read; the AHCI probe keeps its line but runs before the format rather than
after.  A machine without the disk mounts the in-memory volume the same way the
PyroFS volume falls back.

The census was to say that a boot mounts Btrfs after this change, and RFC
0015's "what is not proven" gains the line that a boot now mounts one.

## How this is proven

**The formatter against the judge.**  A host test builds a volume with
`BtrfsVolume::format`, hands it to `btrfs check --readonly` through
`scripts/check-btrfs-image.sh`, and asserts `no error found`.  A formatter
whose leaf layout, chunk items or free space are wrong is what that reports.

**The formatter against the driver.**  The same test opens the volume the
formatter made with `BtrfsVolume::open`, lists the name it wrote, and reads the
bytes back.  A formatter and a driver that disagree fail here rather than at a
boot.

**The boot's line.**  `protofire: /btrfs/greeting.txt reads back from the
volume the boot built`, asserted as a required line for every machine in
`tools/xtask/src/gate.rs`.  A boot that mounts and cannot read fails the gate.

**The mutation.**  Write the root tree's leaf without its checksum, or put the
superblock's root back to zero, and the formatter's own `btrfs check` line goes
red.  That is the defect class this document exists to catch.

## Where this stands

Implemented.  `fs/src/btrfs/format.rs` writes the volume;
`a_volume_the_driver_builds_is_a_volume_btrfs_check_accepts` in
`fs/src/btrfs/tests.rs` runs it and hands the result to `btrfs check`, which
answers `found 32768 bytes used, no error found`; and the boot mounts the
volume at `/btrfs` and prints

```
protofire: btrfs volume built, 32768 byte(s) used, mounted at /btrfs
protofire: /btrfs/greeting.txt reads back from the volume the boot built
```

Five things the implementation had to get right, and none was a guess the
first time:

- **`backref_rev` is in the node header's `flags`, not a byte of its own.**
  It is `flags >> 56`, and a node carries `flags 0x0100000000000001`:
  `WRITTEN` in bit 0 and `1` in the top byte.  A node whose flags lack the top
  byte is read as a pre-mixed-backref block, and `btrfs check` then reports
  `parent <bytenr> has no backref item` for **every** block in the volume --
  which is what made this the hardest defect of the five to find from the
  messages.
- **A block group's key offset is the chunk's length**, while its payload's
  `used` is the trees inside it.  Writing the used count as the length is
  `type mismatch with chunk`.
- **A directory's inode size is `2 * namelen`**, measured across three lengths.
  `btrfs check` calls anything else `dir isize wrong`.
- **A `ROOT_ITEM` carries an inode in its first 160 bytes** even for an
  internal tree; zeroes there are roots the judge cannot see.
- **The superblock's `bytes_used` and the device item's are different
  quantities.**  The first is the trees (32768 here); the second is the bytes
  the chunks cover (the whole device).  Writing the trees into the device item
  is a warning about the mismatch.

One more thing the implementation changed from this document's plan.  It first
built a 12 MiB volume, and the boot's riscv64 gate went from 10 of 10 green to
8 of 10: the buffer is allocated during `mount_everything`, and holding twelve
megabytes through a boot perturbed a timing-sensitive line (`a program blocks
on a pipe`) that had nothing to do with Btrfs.  The formatter writes eight
4 KiB nodes and no data blocks, so the volume only has to hold its two chunks;
`MIN_VOLUME_BYTES` is that arithmetic, and the boot now allocates 1.5 MiB.  The
gate went back to 10 of 10.  The tests still use 32 MiB, because a test can
afford a bigger device and the image check judges the same volume a
32 MiB `mkfs.btrfs` would have produced.

What this did not do when it landed, and the volume said so by carrying no
free space tree: a write.  Measured -- a volume without one opens and reads and
`btrfs check` accepts it -- and RFC 0014's allocator is what a commit needs and
a read does not.  [RFC 0017](0017-let-the-volume-a-boot-builds-take-a-write.md)
added the shape that does: a regular extent, its checksum and the tree, and the
boot now mounts that one.

## Unresolved questions

- **Where the volume is written when the disk is present.**  This document
  formats the AHCI disk; the alternative is to keep the disk's probe-only role
  and always use the in-memory volume, which is simpler and gives up the "read
  it back off a real device" half.  The disk is chosen because a mount that
  never reads a device is the shape `kernel/src/volume.rs` already criticises.
- **The far-block probe.**  Moving it or formatting around it is an
  implementation choice this document leaves open; what it fixes is that the
  probe's line stays and its bytes are not clobbered by a volume.
- **A formatter for a volume bigger than one leaf per tree.**  Every tree here
  is one leaf.  A larger volume, or a second file, needs a tree that writes
  pointer nodes, which is the allocator's and the cow update's shape and not
  this document's.
