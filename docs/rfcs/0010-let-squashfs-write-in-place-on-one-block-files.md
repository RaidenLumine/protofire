# RFC 0010: Let SquashFS write, in place, on the one-block files it reads

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-21
- **Supersedes:** none

## Summary

Give `fs/src/squashfs` a write path, scoped to the only shape its reader
actually reaches: a file whose data is **one uncompressed block**, overwritten
in place.  A write that fits the block the file already has changes those
bytes.  A write that would change the block's size, a create, a removal, a
file with more than one block, and a volume whose blocks are compressed are
all refused with the reason.  There is no compressor in this tree and this
document does not add one.

That is a small write path, and this document argues that it is the honest
one: SquashFS's format is a **pipeline of compressed blocks**, so a writer
that changed a block's length would move every byte after it, and a writer
that kept the length would have to recompress a block it cannot compress.

## Motivation

Level 6's remainder is four read-only formats, and each is owed its own RFC;
[RFC 0009](0009-let-erofs-write-on-the-volumes-it-can-read.md) took the first.
This is the second, and it is the one where the scope has to be decided
before any code, because the *format* and the *driver* disagree about what is
writable:

- The **format** defines compressed and uncompressed blocks
  (`BLOCK_IS_COMPRESSED`, `METADATA_UNCOMPRESSED`), so a volume whose blocks
  are all raw is a legal SquashFS volume.
- The **driver** reads those raw blocks already: `read_file` answers a block
  whose header says uncompressed by copying it, with no decompressor involved.
- The **tree** has no compressor.  `lz4_decompress` and `zstd_decompress`
  exist and their encoders do not, and adding an encoder is a change to
  `crypto` or a new crate, not a filesystem's write path.

So the writable set is "the blocks this driver copies", and the refusals are
everything the file's own layout would have to move.

## Current state

The parts this decision has to fit into, by file.

**A file inode names one starting block.**
[`fs/src/squashfs/types.rs`](../../fs/src/squashfs/types.rs)'s `FileInode` is
`{ nlink, file_size, start_block, fragments }`.  There is no block list in the
inode this driver parses, so it cannot walk a multi-block file even to read
it.

**The reader takes the first block and stops.**
[`fs/src/squashfs/fs.rs`](../../fs/src/squashfs/fs.rs)'s `read_file` computes
`base = SUPERBLOCK_SIZE + start_block * block_size`, reads a two-byte header,
and copies the block's bytes -- decompressed when the header says so, raw when
it does not.  It never advances to a second block: a read past the first
block's content is cut short by `content.len()` and answers fewer bytes than
the file's size says, which is a short read nothing in the driver reports.
Every file the tests build is smaller than one block, so the limit has never
been visible.  That is what makes "a file this driver reads" mean "a file of
at most one block" for the purpose of a write path, and it is stated here
because a write path keyed on the same limit would be built on a reader whose
own limit nobody wrote down.

**The metadata is a chain of framed blocks.**  An inode table and a directory
table are runs of 8 KiB-uncompressed metadata blocks, each with a two-byte
header whose size field carries `METADATA_UNCOMPRESSED`.  A create would append
to both tables and move every table that follows them, which is the pipeline
problem in miniature.

**Every mutation is refused in the volume's own impl.**
[`fs/src/squashfs/volume.rs`](../../fs/src/squashfs/volume.rs) answers
`PermissionDenied` for `write`, `set_len`, `create_file`, `create_dir`,
`remove_path` and `rename`, with a header that states the driver is read-only.

**The superblock's `bytes_used` is the volume's length.**  It is parsed and
never written, and this write path does not change it: an in-place overwrite
changes no length.

## Design

### What is written

Exactly one operation: `write(offset, buffer)` on a file whose data is one
uncompressed block, where `offset + buffer.len()` is at most the file's
`file_size`.  The bytes go into that block, in place, through the block
device, at the block's own position.  Nothing else on the volume moves,
because nothing else changes.

`set_len` is refused: a truncation would either leave the block's tail as
stale bytes the file no longer names, or need the block rewritten at a new
length, and both are the pipeline problem.

### What is refused

Each refusal names the fact a caller cannot change:

- **`PermissionDenied`** for a file with more than one block, because this
  driver reads one block and a writer that wrote a second would write bytes
  the reader could not reach.
- **`PermissionDenied`** for a compressed block, because the tree has no
  compressor, and recompressing to a **different** length would move every
  byte after the block.
- **`PermissionDenied`** for a write past `file_size`, because growing a
  SquashFS file means a new block and a new inode, which is a create by
  another name.
- **`PermissionDenied`** for `create_file`, `create_dir`, `remove_path` and
  `rename`, with their own reasons in the code: a create appends to the inode
  and directory tables, and those are framed chains whose growth moves the
  tables after them.
- **`NoSpace`** for a write whose own length exceeds the block the file has,
  which is the same refusal as a growth wearing an in-place write's clothes.

### Why in-place is the right line

A write that keeps the block's length changes no offset in the volume.  Every
other write changes the block's length, and SquashFS stores each block's
length in a header that every later block's position is computed from -- so a
changed length moves the rest of the volume, including the tables whose
positions the superblock names.  That is a **rebuild**, and a rebuild from a
reader that has no compressor is not a write path.

The line is therefore the format's own: a write path exists for the shapes
whose length does not move, and every shape whose length moves is a different
document.

## Alternatives

- **Add an LZ4 or ZSTD encoder and recompress.**  It loses because a
  recompressed block has the compressor's length and not the original's, so
  the volume after the block still has to move.  Adding the encoder without
  solving that is the encoder doing the easy half.
- **Rebuild the volume image in memory and rewrite it.**  It is what a
  compressor-less writer that wanted creates would have to do: read every
  block, change what changed, write every block back at a new offset.  It
  loses as a **write path** because its cost is the volume's size per
  operation, and it is the same argument RFC 0009 refused for EROFS.
- **Keep the block's length by padding a shorter payload.**  A block that
  shrank could be written short and the header left saying the old length, but
  the bytes past the payload are then a reader's stale data, and a header that
  lies about its own length is a volume whose next reader reads garbage.  It
  loses to the refusal, which says what happened.
- **Do nothing, and leave the format read-only.**  It is what the tree does
  today and it loses narrowly: an in-place write to an uncompressed block is
  a write this format defines, this driver reads, and no compressor is needed
  for.

## Drawbacks

- **A narrow write path.**  One operation on one shape.  A reader may ask
  whether it earns a document; it does, because the refusals above are the
  decision, and the last four RFCs' pattern is that a refusal with a stated
  reason is what a reader can act on.
- **It makes the driver's read limit visible.**  `read_file` reads one block,
  which nobody noticed while every test file fit one.  A write path keyed on
  "one block" states that limit in the code rather than leaving it implicit;
  widening the **reader** to a block list is the change that would widen both.
- **In-place writes are not crash-atomic.**  A write interrupted half-way
  leaves half the new bytes and half the old, and SquashFS has no journal to
  replay.  The format's answer is that a SquashFS volume is built once and
  mounted read-only, which is exactly why this document keeps the write path
  as small as it can.

## Compatibility and migration

No syscall or wire record changes.  A program written against a SquashFS
volume gets `PermissionDenied` for everything but an in-place write to a raw
single-block file, and that one now succeeds.  The census does not move.

A volume written this way is still a SquashFS volume: no offset moved, no
header changed, and the bytes written are bytes the reader already copies.

## How this is proven

The host suite, which is how this tree proves a filesystem it does not mount
in a boot.

**The tests**, over the fixture the reader's tests already build: a write
inside an uncompressed single-block file reads back through a fresh mount; a
write whose length would grow the file is refused; a write to a compressed
block is refused and the block reads as it did; a write to a multi-block file
is refused; `set_len`, `create_file`, `remove_path` and `rename` keep the
refusals their tests already assert, with `NoSpace` for the one length case.

**The mutations**, two: write the block without the device flush, so the
remount reads the old bytes; and let a write past `file_size` through, so the
file's bytes past its size are written and the reader's own end-of-file check
is what the test reads instead.

## Unresolved questions

- **A block list, and files past one block.**  The **reader** would have to
  learn it first, and both halves widen together in a later RFC.
- **A compressor, and creates.**  A create needs the tables to grow, which
  needs either a rebuild or a compressor that keeps block lengths -- and a
  compressor does not keep lengths.  A create is therefore a rebuild, and a
  rebuild is a different document with a different cost.
- **Crash atomicity.**  A journal is a format feature SquashFS does not have.
  A volume rebuilt in one pass from a reader is the shape that would make a
  crash visible as "the old volume or the new one", and that is the rebuild
  document's question.
