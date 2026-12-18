# RFC 0042: Expose file timestamps to programs

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-18
- **Supersedes:** none

## Summary

`fs::Metadata` has carried `created`, `modified` and `accessed` since the
filesystem layer was written, but no ABI record exposes them and no syscall
returns them.  This RFC adds one syscall, `FileTimestamps` (#207), and one
record, `FileTimestampsRecord`, so a program can read the three times of a
path.  The sixteen-byte `FileStat` record stays sixteen bytes: ownership and
mode already took their own `permission_metadata` call rather than widening
it, and timestamps follow the same boundary.  The shell reads the new record
through `Sys::file_timestamps` and shows modification time in `stat`, `ls -l`
and `tree -D`.

## Motivation

`stat` reported only a path's kind and size.  `ls` and `tree` gained owner and
mode by reaching for the separate ownership record, which showed the shape of
the answer to "what else is in a file's metadata": the data is in the
filesystem, the public stat record is deliberately small, and the way to
expose a new field is a sibling record and syscall rather than a larger stat.

Timestamps are the remaining field with that shape.  ext4 reads ctime, mtime
and atime off the inode; FAT32 and exFAT decode their DOS timestamps; tmpfs
stamps entries when a clock was injected.  Until now a program could see none
of it.  A listing that wants to show when a file changed had no call to make.

`GetTimeOfDay` (#70) does not answer this.  It reads the monotonic counter, and
its wall-clock id is `Unsupported` on a kernel with no real-time clock driver.
A file's mtime is a value stored on the medium, available even when the machine
cannot say what time it is now; conflating the two would make a listing show a
time the kernel had to invent.

## Current state

`Metadata` (`fs/src/types.rs`) holds `created`, `modified` and `accessed` as
`u64` Unix epoch seconds, with zero meaning "the backend has no value".  The
public records `FileStat` and `DirectoryEntryRecord` carry kind and size only;
`PermissionMetadataRecord` carries uid, gid and mode; no record carries time.
`FsMetadataAbiExposureBoundary` is the boundary that keeps those public records
narrow, and `MetadataAbiCandidateView` is what feeds it.  `abi/src/number.rs`
assigns up to `SetDiagnosticQuiet = 206`, and `PUBLIC_SYSCALL_COUNT` is derived
from the last number.

## Design

### The record

`FileTimestampsRecord` lives in `abi/src/fs.rs` beside the other filesystem
records:

```
offset  size  field
     0     8   created   (u64, little endian)
     8     8   modified  (u64, little endian)
    16     8   accessed  (u64, little endian)
```

Twenty-four bytes, no padding.  A zero field means the backend had no value;
it is not a date in 1970 and a reader must not render it as one.  The record's
size and each field's offset are constants the kernel writes by and the
program reads by, and both sides pin them in tests.

### The syscall

`FileTimestamps = 207` takes the path, the record, its length and three
reserved slots that must be zero, the same argument shape as
`permission_metadata`.  The kernel checks read permission on the path (as
`stat` does), resolves it, reads the filesystem's metadata and writes the three
words.  A short buffer or a nonzero reserved slot is `InvalidArgument`.

Only the path form is added.  Descriptor-anchored forms exist for `stat` and
`permission_metadata` because a program handed a descriptor often cannot name
its path; the shell's listing commands walk names, so a path is what they have.
An `at` or `fd` form can be added later without moving 207.

No MAC or permission field is added: reading a file's time is the same read of
its face as a stat, and is policed by the same check.  The record answers "what
is stored", not "may this caller act".

### The exposure boundary

`MetadataAbiCandidateView` gains the three `u64`s and a
`file_timestamps_record()` conversion.  `build_metadata_abi_candidate_view`
takes them from `Metadata`.  The existing `public_file_stat_record()` keeps
writing two words, and `current_public_record_tail_words()` stays zero: the
sixteen-byte stat record is not a place timestamps are being promoted into.

### The shell

`Sys` gains `Timestamp { created, modified, accessed }` and
`file_timestamps(path)`.  `abi_sys.rs` calls the new wrapper and decodes the
three little-endian words.  A fake used by host tests carries a timestamp table
and defaults absent entries to zero, matching a filesystem with no clock.

- `stat <path>` prints the three times as `created <n>`, `modified <n>` and
  `accessed <n>`.
- `ls -l` adds the modification time after the size.
- `tree -D` adds it to each row; without `-D`, rows keep their current shape.

Times are printed as epoch seconds, not a calendar date.  The kernel has no
wall clock to turn a stored second count into a date, and a user-space date
formatter is a separate concern from exposing the value.  Zero prints as `0`,
so a tree on a filesystem without times says so plainly rather than showing a
false 1970 date.

## Alternatives

**Widen `FileStat`.**  It would put time in every stat and in every directory
entry record, make the wire format grow, and repeat on every path what a
listing reads from metadata it already asked for.  Ownership chose a sibling
record for exactly this reason; timestamps keep that shape.

**Reuse `TimeRecord`.**  It is the answer to `GetTimeOfDay`: two `usize` words
for a clock reading, not stored file metadata, with no field for "the backend
has no value" and the wrong width for a `u64` epoch on a 32-bit target.

**Derive mtime from the clock.**  Wrong for the same reason `GetTimeOfDay` is
the wrong call: a stored timestamp is data on the medium and exists even on a
machine that cannot tell the current time.

## Consequences

A new syscall number is consumed, `PUBLIC_SYSCALL_COUNT` becomes 207 and every
target's dispatch table gains a slot.  The record-size and number tests pin the
new facts.  Backends that leave timestamps at zero, namely PyroFS, btrfs,
squashfs, erofs, iso9660, xfs and f2fs, report zero through the new call; this is a
truthful answer for a filesystem that stores no times, not a regression.

`stat`, `ls -l` and `tree` each make one more syscall per path they describe.
That is the cost of a record kept separate from the stat record, and it is only
paid by commands that ask for time.
