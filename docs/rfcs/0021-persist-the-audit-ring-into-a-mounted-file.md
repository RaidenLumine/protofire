# RFC 0021: Persist the audit ring into a mounted file

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-28
- **Supersedes:** none

## Summary

The audit ring is a buffer in memory.  This document decides how the kernel
writes its records into a file on a mounted filesystem, without moving the
record format or the filesystem into each other's crate.  The log is an
append-only stream of the record bytes this tree already defines, written from
program context at a fixed path, and it never changes what `AuditReadLog`
means to a caller.

## Motivation

The old tree's `maintenance.rs` had an audit half this tree did not carry:
"its audit half is still owed."  `libs/audit/src/lib.rs` says why
it is not there: the record and the ring are data, while opening a log file
and reading a boot argument name `fs` and the scheduler, so persistence
"moves with the filesystem rather than with the record."

That is a layering fact, not a reason to leave the gap unnamed.  A change that
starts a subsystem and decides a file format needs an RFC before code, per
`docs/rfcs/README.md`.  This is that decision.

## Current state

- `libs/audit` owns `AuditRecord`, a 256-byte `repr(C)` layout whose offsets
  are pinned by tests, and `AuditBuffer`, a ring with `peek_records`,
  `read_events` and `commit_read`.  It opens no file and names no boot
  argument.
- `kernel/src/process/power.rs` owns the one `AUDIT` ring, the enable mask,
  and `AuditSetEnable` and `AuditReadLog`.  The latter copies records out and
  commits the read, so a second read does not repeat them.  The file's header
  states that this build emits nothing into the ring, which is true.
- `kernel/src/maintenance.rs` has the shape a periodic kernel job takes in
  this tree: called from `crate::deferred::run`, which the tick asks and
  program context performs.  Its own header records that a job which touches
  a filesystem lock cannot run in the tick's context.
- `fs/src/mount.rs` gives a kernel caller `Namespace::resolve`, and a
  filesystem gives it `create_file` and a node's `write` and `set_len`.
- `kernel/src/volume.rs` mounts a writable Btrfs volume at `/btrfs` on every
  machine, built in memory from bytes the boot formats.  It also mounts a
  tmpfs at `/tmp`.  No boot argument path exists in `abi` or `arch`, and
  adding one would cross every machine's boot handoff.

## Design

**Path.**  The log is `/btrfs/audit.log`, one kernel constant.  There is no
boot argument.  `/btrfs` is the mounted filesystem that exercises a real
write path on all four machine builds; `/tmp` is scratch and the root volume
is not writable.  A boot whose Btrfs mount failed skips persistence and says
so once rather than falling back to a different filesystem.

**Format.**  The file is an append-only sequence of 256-byte records, the
bytes `record_bytes` already writes through `AuditReadLog`.  There is no
header, index or checksum inside the log: a reader walks it in 256-byte
steps, and the record's own `sequence` and `id` say what each one is.  A new
file is created empty; every later append writes at the file's current size.
Nothing overwrites a record already on the filesystem.

**Trigger and ownership.**  A kernel module called from
`crate::deferred::run` beside the write-back job polls the ring on a period
measured by the same call count.  It peeks records without committing them,
selects those whose `sequence` is greater than the last one written, and
appends them.  On success it advances that last sequence.  `AuditReadLog`
keeps its drain semantics: a caller who drains records before the periodic
job sees them is still the owner of that read, and this change does not turn
a read into a filesystem write.  Sequence comparison, not consumption, is
what keeps a second append from repeating the first.

**Failure.**  A path that cannot resolve, a file that cannot be created, and
a write that comes up short are all reported once and retried on a later
period.  No failure halts a boot or panics in the tick.  The first successful
append prints one boot line naming how many records were written; it is not
a required line, because this build emits nothing into the ring and the line
correctly stays silent on every boot.

**Layering.**  The implementation lives in `kernel`, which may name `fs` and
`audit`.  `libs/audit` keeps its layer-0 shape and learns nothing about
files.  No syscall number, ABI field or on-disk format changes.

## Alternatives

- **A boot argument naming the log path.**  It would need a new field in the
  boot handoff and changes in three architecture crates to name a path no
  boot in this tree has a use for.  The fixed path can be replaced later by a
  decision that has a consumer, and that decision would supersede this one.
- **Persistence inside `libs/audit`.**  The crate is layer 0 and would have
  to name `fs` and the scheduler, which `scripts/layering.txt` forbids.  The
  crate's own header already says the opposite.
- **Writing in `AuditReadLog`.**  That would couple a syscall to a
  filesystem write, make a read fail because a disk is full, and change the
  call's contract.  A caller that drains wants records, not an implicit
  sync.
- **Writing to `/tmp`.**  It is memory that disappears on any reset and does
  not exercise the block write-back path that `/btrfs` does.
- **Registering a service.**  The service table freezes at boot and no
  caller asks for an audit service.  A registry for one consumer that does
  not exist is the shape `kernel/src/service/table.rs` warns about.

## Drawbacks

The path is not configurable without a later RFC.  The volumes a boot mounts
are memory-backed, so "persisted" here means written into the mounted
filesystem, not necessarily into bytes that survive a machine reset.  The
periodic scan costs one lock pass even when the ring is empty.  A ring that
wraps and reuses a sequence number could write a record twice; the format has
no wrap counter, and this decision does not invent one.

## Compatibility and migration

No existing file, volume, syscall or boot line changes.  A boot that has no
Btrfs mount behaves exactly as before, with one line saying why.  A log file
left from an earlier boot is appended to, never replaced, and a reader that
does not know the new file ignores it.  Machines that never enable auditing
never create the file.

## How this is proven

- Host tests in `kernel` build a `MountTable`, mount a writable filesystem,
  and call the append function directly.  `a_log_file_gets_the_exact_record_bytes`
  checks the file's bytes against the record encoding,
  `a_second_append_lands_after_the_first` checks that an append does not
  overwrite, and `a_path_with_no_parent_writes_nothing` checks that a path
  that cannot resolve writes nothing.  Removing the write call fails the
  first test, so the test can fail.
- `sh scripts/verify.sh p3` runs with the new tests, the crate test-count
  ratchet and the layering census.
- The boot line is not required and stays absent on this tree, for the
  reason the module states: the ring starts empty and nothing emits into it.
  A boot line is evidence only once there is an emitter.

## Unresolved questions

- What a caller that drains the ring before the periodic job should see is
  still the caller's contract; this decision leaves `AuditReadLog` as the
  owner of that read.  If an emitter is added later, the loss window needs a
  separate decision about who commits the read.
- Whether a future persistent disk should replace `/btrfs` as the log's home
  depends on a boot that mounts one and would supersede the path chosen here.
