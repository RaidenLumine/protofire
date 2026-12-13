# RFC 0009: Let EROFS write, on the volumes this driver can already read

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-21
- **Supersedes:** none

## Summary

Give `fs/src/erofs` a write path, scoped to the shape it already reads: a
volume whose files are **flat-mapped and uncompressed**, which is what this
driver accepts today.  A file written at or past its end grows by a block
appended at the volume's end; a write inside the file overwrites the block it
names in place; a create, a directory entry and a rename rewrite the block
their metadata lives in.  Everything outside that scope -- a compressed
volume, a chunked file, a removal that would need a free-space map -- is
refused with the reason, not attempted.

The four read-only formats are four RFCs because they are four formats.  This
is the smallest of the four and it is the one whose write path is definable
without inventing a journal.

## Motivation

[`docs/roadmap.md`](../roadmap.md) records Level 6's remainder as exactly
this: "the goal was that all ten can write, and four of the formats cannot",
and it states that a write path for any of the four "is its own RFC".  The
old tree's `xfs` was read-only too; the three compressed formats have no write
path in either tree.  So this is not a port that was left half-done, it is a
decision four formats are each owed.

Why `erofs` first.  The three others each need a mechanism this tree does not
have, and each costs more than the format:

- `xfs` needs transactional writes and a journal commit, which its own module
  header calls "the format's hardest third".
- `btrfs` needs copy-on-write tree updates and a checksum tree that moves with
  every write.
- `squashfs` needs a compressor, and a written block that changes size moves
  every block after it: its write path is a rebuild.

`erofs` needs none of those.  This driver decodes **flat block mapping only**
-- no compression, no chunked files, 32-byte compact inodes -- and those
limits are what make it the one of the four whose write path is a set of small
decisions rather than a new subsystem.

The cost of leaving it refused is the same cost the other three carry: a
format this tree can read and cannot write, when the level's goal was that
every format it carries can do both.

## Current state

The parts this decision has to fit into, by file.

**The superblock says what the volume is and where its metadata begins.**
[`fs/src/erofs/types.rs`](../../fs/src/erofs/types.rs) parses `blocks` (the
volume's length in blocks), `meta_blkaddr` (where the inode metadata and the
NID table start), `root_nid`, `inos`, and `blkszbits`.  The parse **rejects**
a volume without the NID table and one with the chunked-file feature, which
are the two features whose absence is this write path's precondition.

**An inode carries four direct block pointers and a size.**
`ErofsInodeCompact` is 32 bytes: `i_format` (mode and layout hint), `i_size`,
and `i_u: [u32; 4]` -- four block addresses, which the read path treats as
the file's blocks in order.  A file past four blocks is a file this driver
does not read flat, and the write path does not grow one.

**The read path is a block copy, not a parse.**
[`fs/src/erofs/vfs.rs`](../../fs/src/erofs/vfs.rs) answers a read by walking
the inode's block pointers and copying from the device, and its mutations
answer `PermissionDenied` with a comment that says the driver is read-only.

**The directory is a flat entry list.**
The read path walks a directory's data as a run of
`erofs_dirent` records (name hash, name offset, file type, block offset), with
the names in a strided name block.  A create appends an entry and a name,
which is a write into the block the entry list lives in.

**Two facts the write path needs and the driver does not record.**  There is
no free-block map and no superblock checksum routine in the driver.  The
first is why this RFC allocates by appending; the second is why it recomputes
the checksum only if the superblock moves at all, which it does not.

## Design

### What can be written, and what is refused

The write path accepts exactly the volumes the read path accepts, and refuses
the rest by name:

- **Accepted**: a flat, uncompressed file of at most four blocks (`i_u`'s
  whole width), a directory whose entries fit the blocks it already has, and a
  volume with room past `blocks` to append into.
- **Refused, `PermissionDenied`**: a compressed or chunked volume (the
  superblock already refuses to parse one, so this is a second door closed on
  the same room), and any file grown past four blocks, because a flat inode
  has four pointers and an indirect block is a layout this driver does not
  read.
- **Refused, `NoSpace`**: a create or a growth with no free block left, which
  is the honest answer for a volume whose write path allocates by appending.

The asymmetry between "refused because this driver does not read that shape"
and "refused because the volume is full" is `PermissionDenied` versus
`NoSpace`, and it is stated because a caller can act on the second and cannot
act on the first.

### Overwrite in place, grow by appending

A write at an offset inside the file's current blocks overwrites the block it
names, in place: the file already owns that block, the data does not change
size, and no metadata moves.

A write that reaches past the file's end grows it.  Growth appends: the new
block goes at `blocks`, the volume's current length, and `blocks` becomes one
larger.  That is the allocation policy, and it has a consequence stated
plainly: **a volume written this way grows and never shrinks**, because
there is no free-block map to hand a block back to.  A removal frees the
directory entry and not the file's blocks.

The append is why the superblock is written last: `blocks` is the volume's
own length, and a block appended past it is data the volume does not yet
claim.  The order is data block, then the inode that points at it, then
`blocks` -- so a write interrupted after the first step leaves a volume that
reads exactly as it did, with one unreferenced block past its end.

### Metadata rewrites, and the checksum

A create writes three things: the directory's entry list, a new inode in the
metadata block, and the superblock's `inos` if the inode count changed.  Each
is a read-modify-write of the block that holds it, which is the same shape
`erofs`'s directory format already implies.

The superblock's checksum is recomputed **only** when the superblock is
written, which is on a create or on a volume's first growth.  EROFS's checksum
covers the superblock's own bytes and is seeded with the volume's block size;
the routine that computes it is `crc32c`, which `crypto` already carries.

### The inode's four pointers, and what a fifth block means

`i_u` is sixteen bytes, so four block addresses.  A file of four blocks is a
file whose `i_size` is at most `4 * block_size`.  This driver reads exactly
that shape and nothing else, so the write path's growth **stops at four
blocks** and answers `PermissionDenied` past the fourth, with the reason that
a flat inode has no fifth pointer.

That is a real limit and this document states it rather than hiding it.  The
alternative -- teaching the driver the indirect layout EROFS defines -- is a
larger change to the **read** path first, and it belongs to a later RFC that
widens both halves at once.

### What does not change

The read path, the on-disk layout, and the superblock's own parse are
untouched.  This document adds a writer to a driver whose reader is already
gated, and the gate for a writer is a volume a boot writes and reads back --
the same shape `fat32`, `exfat`, `iso9660` and `ntfs` already prove.

## Alternatives

- **Write the whole image in memory and rewrite the device.**  It loses
  because a mounted volume's image is the length of the volume and a
  filesystem that rewrote it on every create would be a filesystem whose cost
  is the disk's size per operation.
- **Add a free-block map and a bitmap to the volume.**  It loses because EROFS
  has no such structure on disk; adding one is a **new on-disk feature**, not a
  write path, and it would make this driver write volumes that EROFS's own
  tools could not read.  Append-only is the honest reading of a format with no
  allocation structure.
- **Compress on write.**  It loses for the reason `squashfs` is a separate
  RFC: a compressed block's size is the compressor's, and a written block that
  changes size moves every block after it.  This driver does not decode
  compressed blocks and so cannot be asked to encode them.
- **Reuse `MemoryBlockDevice` and never touch the disk.**  It loses because
  the volume's point is that its bytes outlive the process: `fs`'s own tests
  write through a device and read back after a remount, and a write path that
  lived in RAM would pass every test here and lose the first power cycle.

## Drawbacks

- **A volume grows and never shrinks.**  Stated above as a consequence, and it
  is the one a user of this write path will meet first: delete a file and the
  space is not returned.  The remedy is a compactor, which is a separate
  mechanism and not this format's.
- **Four blocks per file.**  A four-block cap is a real limit, and it is the
  read path's limit rather than this document's: a writer that could grow past
  it would write files this driver could not read back, which is a worse
  state than a refusal.
- **A fourth read-modify-write path beside `fat32`, `exfat` and `ntfs`.**
  Those three each carry their own metadata writers, and this makes it four.
  They share their shape -- read a block, change it, write it back -- and they
  do not share code, because each format's block means something different.

## Compatibility and migration

No syscall moves and no wire record changes.  A program that opened an EROFS
volume for writing was answered `PermissionDenied` before this change and now
writes; a program that only read it sees nothing.  A volume written by this
driver is a volume EROFS's own tools read, because nothing on disk moved:
only the bytes this format already defines are written.

The census does not move: this is not a syscall.

## How this is proven

The host suite, which is how this tree proves a format it does not mount in
a boot.  A write path that claimed a boot's line would be claiming evidence
this shape of the tree does not produce for that format.

**The tests**, in the erofs module's own test file where the reader's tests
live, over the same fixture the reader is driven over: a write inside a file
overwrites in place and reads back; a write past the end appends a block,
`blocks` grows, and a **remount** of the device's own bytes reads the data
back, which is what says the write reached the device rather than a buffer; a
create makes an entry the reader finds and a remount finds again; a second
create of one name is `AlreadyExists`; a create under a missing parent is
`NotFound`; a created directory reads back as one; a growth past four blocks
is `PermissionDenied` with the file's bytes unchanged; a removal is
`PermissionDenied` with the file still there; and a write to a symlink is
`InvalidArgument`.

**The mutations**, two, both of which the tests above catch: drop the cache
flush after a write, so the remount reads the volume as it was; and write the
file's size as the write's end rather than the larger of the two, so a write
inside a file shrinks it and the bytes beside the write are gone.

## Unresolved questions

- **Indirect blocks, and files past four.**  The read path would have to learn
  the layout first.  A later RFC widening both halves is the right change.
- **Removal.**  A removal that frees blocks needs an allocator the format does
  not have.  This document refuses nothing it cannot do: it removes the entry
  and leaves the blocks, which is a leak by construction and the price of a
  format with no bitmap.
- **A volume whose `blocks` field disagrees with the device's length.**  The
  parse trusts the superblock, so the write path does too.  A driver that
  checked would be a check this RFC can add the day a boot finds a volume that
  lies, and none has.
