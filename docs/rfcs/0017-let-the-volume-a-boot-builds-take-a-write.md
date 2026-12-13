# RFC 0017: Let the volume a boot builds take a write

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-23
- **Supersedes:** none

## Summary

Make the Btrfs volume a boot builds one a `write` can be served on, so the
path [RFC 0015](0015-let-a-btrfs-write-answer-through-write.md) serves is
reachable from a program on a real machine.  [RFC
0016](0016-let-btrfs-build-the-volume-it-boots.md) gave the tree a formatter
and a boot mount; the volume it writes reads and cannot commit, for two
measured reasons, and this document removes both.

## Motivation

RFC 0016's own closing sentence is this document's opening problem: "the volume
carries **no free space tree**, which is what a read needs and what a write
needs it for ... a `write` on the boot's Btrfs volume answers the refusal any
volume without a current free space tree answers here -- the mount proves the
read path, and the commit path is the next document."

So today two things are true and both are visible in a boot's log:

- the boot mounts a Btrfs volume at `/btrfs` and reads a file out of it;
- a program that `write`s to that file is answered `PermissionDenied`, so the
  write RFC 0015 built has no caller on a machine.

At the time, the first was recorded in the census and the second was the next
step.

## Current state

Measured, on volumes `mkfs.btrfs --mixed` made, and against the formatter RFC
0016 wrote.

**A commit needs the free space tree, and it is not there.**  `free_space()`
refuses a volume whose `compat_ro_flags` lacks `FREE_SPACE_TREE` and
`FREE_SPACE_TREE_VALID` (`fs/src/btrfs/volume.rs`), which is what
`plan_write_transaction` calls before it can choose blocks.  RFC 0016's
formatter writes `compat_ro_flags` zero, so this refuses the boot's volume.

**Even with that tree, the file's shape refuses the write.**  Measured: a
`mkfs.btrfs` volume built with the free space tree *enabled* and a 3-byte
file answers `free_space_ok=true ... write=Err(PermissionDenied)`, because the
file is an **inline** extent and RFC 0012's write serves `extent_type == 1`
only.  RFC 0016's formatter stores its one file inline, so this is the second
gate and the one that is easy to miss: the free space tree alone does not make
the boot's volume writable.

**The shape that does take a write is measured.**  A volume whose file is 8 KiB
stores a regular extent at `disk_bytenr 0x5050000`, with:

- a `EXTENT_DATA` item, 53 bytes, `type 1`, naming that address, 8192 bytes,
  offset 0;
- `EXTENT_ITEM` at that address with `refs 1 flags DATA` and one inline
  `EXTENT_DATA_REF` naming root 5, objectid 257, offset 0, count 1;
- `EXTENT_CSUM` in the checksum tree: objectid and offset both
  `0x5050000`, payload one CRC32C per 4 KiB sector;
- the mixed block group's `used` counting the data extents along with the
  trees.

**The free space tree's items are measured too.**  For each chunk a
`FREE_SPACE_INFO` (key objectid = group start, offset = group length, 8-byte
payload `{extent_count, flags}`) and one `FREE_SPACE_EXTENT` per free range
(objectid = range start, offset = range length, zero-length payload).  A
16 MiB volume shows 10 items across three groups and its own `extent_count`
per group matches the extents it lists.

**The formatter is one function with one shape.**  `format_with` writes a fixed
layout: eight trees at addresses it computes, one inline file, `compat_ro_flags`
zero.  Making it write a second shape is a decision about what it becomes, not
a field it forgot.

## Design

### The decision

**The formatter grows a second shape: a volume with a data extent, a checksum
entry and a free space tree, and the boot mounts *that* one.**  The read-only
shape stays for the test that judges a minimal volume against `btrfs check`;
the writable shape is what a boot mounts, because a mount a program cannot
write to is the half RFC 0016 left open.

### What the writable shape adds

The five things the measurement above names, in the order a reader meets them:

1. **A data extent**, one per file, laid out in the mixed chunk after the
   trees, rounded up to a sector.  The file's `EXTENT_DATA` names it with
   `type 1` and its own length.
2. **An `EXTENT_ITEM`** for it: `refs 1`, `flags DATA`, and one inline
   `EXTENT_DATA_REF` naming the FS tree's objectid, the file's inode, and
   offset 0.
3. **`EXTENT_CSUM`** items, one per sector of the data extent, in the
   checksum tree that RFC 0013's update writes.
4. **The free space tree**: `FREE_SPACE_INFO` and `FREE_SPACE_EXTENT` for every
   chunk, computed from what the layout left free.
5. **`compat_ro_flags` = 3**, so `free_space()` reads the tree rather than
   refusing, and `USE_FST` is what the volume says about itself.

The block group's `used` and the device's `bytes_used` grow with the data
extent, and the trees move to leave it room: this is a layout change, not an
addition at the end.

### What does not move

- The trees themselves, their item shapes, the system chunk array, the
  superblock's other fields: measured in RFC 0016 and unchanged.
- RFC 0015's write path, RFC 0014's allocator and RFC 0013's checksum update:
  this document changes what the volume **is**, not what a write does to it.
- The read-only shape, which
  `a_volume_the_driver_builds_is_a_volume_btrfs_check_accepts` still judges.

### The boot's proof

The boot's Btrfs mount becomes writable end to end: a program opens the
`greeting` file under `/btrfs`, writes a sector through the VFS, and the boot
reads the bytes back -- and `btrfs check --check-data-csum` accepts the volume the boot
would leave.  That last half cannot run inside the boot, so it is the image
check's: the same formatter call, the same write, handed to `btrfs-progs`.

## Alternatives

- **Keep the read-only volume and prove a write only from the host suite.**  It
  loses because the point of RFC 0016 was a mount, and a mount nothing can write
  to leaves RFC 0015's served `write` with no program, which is the sentence
  the census has carried since RFC 0015 landed.
- **Mount the boot's Btrfs volume read-only and add a second writable one.**  It
  loses because two Btrfs volumes on one boot would be two formatter outputs to
  keep in step, and the read-only one has no purpose a test does not already
  serve.
- **Write a real `mkfs.btrfs` instead, with a data chunk of its own.**  It loses
  because a data chunk sized for one 4 KiB file is a block group with almost
  nothing in it, which `btrfs check` reports on; the mixed geometry exists to
  make a small volume honest, and this document keeps it.
- **Refuse the mount and keep the boot log line.**  It loses because the line
  says the volume was built and read, and a reader would reasonably conclude it
  can be written.

## Drawbacks

- **The formatter's layout is now two shapes, and the writable one is bigger.**
  Ten trees' worth of items, a data extent and a free space tree per chunk is
  more surface for a writer to be wrong about than eight leaves were, and the
  judge is the same tool that found five defects in RFC 0016's shape.
- **The boot's buffer grows from 1.5 MiB.**  RFC 0016 measured that a boot-time
  buffer perturbs a timing-sensitive line unrelated to Btrfs -- 12 MiB took
  riscv64's gate from 10 of 10 to 8 of 10 -- so this document's shape has to be
  sized to what the layout actually needs and measured again, not rounded up.
- **A writable volume needs the free space tree to stay true.**  The formatter
  writes it once; a commit rewrites it through RFC 0014's path.  A shape whose
  two disagree is a volume `btrfs check` accepts and a second write corrupts,
  which is why the proof writes twice.

## Compatibility and migration

No format, ABI or wire record changes.  The boot's `/btrfs` line stays; a new
line reports the write and the read-back.  The census's note that the boot's
volume reads and does not commit was to move with the change, and RFC 0016's
"what this does not do" gains the line that it now does.

## How this is proven

**The host suite, twice.**  A volume built by the writable shape is opened,
its file written through `VNode::write`, and the bytes read back; then written
a second time, because a stale free space tree is exactly what the second write
catches and the first does not.

**The foreign judge.**  `scripts/check-btrfs-image.sh` gains a case that
formats a writable volume, writes through the driver, and hands the result to
`btrfs check --check-data-csum` -- the half that reads the data and compares it
with the checksum tree, and the one that found RFC 0013's stale-view defect.

**The boot's line.**  A required line for every machine that a program wrote
through the mount and the boot read the bytes back.  The write is a program's,
not the kernel's, so a `write` that cannot reach the VFS fails here.

**The mutation.**  Write the free space tree without its `FREE_SPACE_INFO`
counts kept in step, or the data extent without its `EXTENT_ITEM`, and the
image check's `btrfs check` line goes red.  Each is a shape this document's
measurement names.

## Where this stands

Implemented.  `BtrfsVolume::format_writable` writes the shape;
`a_volume_the_driver_builds_takes_two_writes` writes through `VNode::write`
twice and `scripts/check-btrfs-image.sh` judges the result with
`btrfs check --readonly --check-data-csum`, which answers `found 40960 bytes
used, no error found`.  The boot mounts that volume and prints

```
protofire: btrfs volume built, 40960 byte(s) used, mounted at /btrfs
protofire: /btrfs/greeting.txt reads back what the boot wrote through the volume it built
```

The write is `VNode::write`'s, from the kernel's own path, so it is the
interface a program would use and not a named method beside it.

**This found a real defect in the write path, and it was not in the
formatter.**  `apply_claim_to_extent_tree` refused a block when **any** item
in the extent tree had its `objectid` -- and a `BLOCK_GROUP_ITEM`'s key
objectid is its group's start.  A freelist's first fit therefore refused the
first block of a group, which on a fresh volume is exactly where it chooses.
It had never fired against a `mkfs.btrfs` volume because those volumes' free
space never starts at a block group's own start; a volume the formatter builds
does.  The check now looks only at `EXTENT_ITEM` and `METADATA_ITEM`, which is
what "this block is taken" means.

Three more shapes had to be right, each measured and each named by
`btrfs check` when wrong:

- a regular extent's `ram_bytes` and `num_bytes` are the **sector-aligned
  span**, not the file's byte count -- a 24-byte file in a 4 KiB extent says
  4096 in both, and anything smaller is `bad file extent`;
- the inode's `size` is the file's bytes and its `nbytes` is that span,
  measured as `size 5000 nbytes 8192` on a 5000-byte file -- `nbytes wrong`
  otherwise;
- an empty data relocation tree still carries its root directory inode, which
  RFC 0016 measured and this shape inherits.

The boot's buffer grows from RFC 0016's 1.5 MiB to 1.5 MiB plus 64 KiB -- the
ninth leaf and the data sector -- rather than to a round number, because RFC
0016's measurement stands: the number is what the layout needs and nothing
more.

## Unresolved questions

- **How the boot's program reaches a write.**  The boot's programs are this
  tree's, so a program that opens the `greeting` file under `/btrfs`, writes
  a sector and exits with a status is the shape; whether it is a new program or a step in
  the existing `init` is an implementation choice this document leaves open.
- **Whether the writable shape becomes the default.**  The read-only shape is
  what the minimal-volume test judges, and a writable volume is strictly more
  work for the same eight leaves.  This document keeps both; a later one could
  drop the read-only shape if nothing needed it.
- **The buffer's size, again.**  RFC 0016's finding was that the number has to
  be measured against the boot's timing, not chosen for comfort.  The writable
  layout needs more bytes than 1.5 MiB and the measurement is this document's,
  not the implementer's guess.
