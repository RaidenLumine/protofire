# RFC 0055: Put administrative and filesystem bypasses under the identity policy

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-29
- **Supersedes:** none

## Summary

Every mutating or administrative syscall is checked against the caller's
real identity, not only the main open/read path.  `Mount`, `Umount`,
`MacSetPathType`, `AuditSetEnable`, `AuditReadLog` and opening the
`block` service require root.  Extended attributes, directory creation
and removal, rename and `Open(CREATE)` check the caller's MAC label, the
mount's read-only state and the parent directory's mode bits.  `exec`
and `spawn` read the image with the caller's uid/gid and the normalized
path.  File descriptor operations enforce the rights mask recorded for
the descriptor, and a failed `SendHandle` restores the donor's mask.
Signal delivery authorization is RFC 0052's subject and is referenced
here rather than duplicated.

This RFC is the boundary statement behind the fixes in the current
batch.  Some details remain open; the implementation checklist names
them.

## Motivation

RFC 0050 gave a process a real uid/gid and made `open_resolved` check an
existing file's mode bits, but it left a ring of bypasses:

- `Mount` and `Umount` in `kernel/src/process/mount.rs` ignore the caller
  argument, so any process can replace a mount or unmount `/system`.
- `MacSetPathType`, `AuditSetEnable` and `AuditReadLog` in
  `kernel/src/process/power.rs` drop the caller, so a lowered process can
  relabel a system path to a label the policy allows, disable audit or
  drain the audit ring.
- `xattr.rs` calls the filesystem directly without MAC, mount or mode
  checks.  `CreateDir`, `RemovePath`, `Rename` and the create branch of
  `open_resolved` check MAC but not the parent directory's mode bits, so
  a lowered process can add or remove entries in a root-owned directory.
- `exec` reads the image through `read_file` with the hard-coded
  `MAC_TYPE_SYSTEM` and checks MAC before path normalization, so a
  lowered process can execute a file whose label or mode bits refuse a
  direct open, and a path such as `/data/../system/x` is judged at its
  unnormalized prefix.
- `ServiceOpen("block")` has no caller check and `ServiceSubmitBytes`
  allows reads of any sector in the device, below every filesystem and
  MAC decision.
- File operations check only the descriptor's `readable`/`writable`
  booleans, not `descriptor_rights`, so a handle sent with
  `HANDLE_RIGHT_READ` can still write; a failed `SendHandle` reinstalls
  the descriptor through `insert_unowned` and expands its mask to the
  variant default.
- `kernel/src/syscall/table/mod.rs::take_owned` leaves the slot's flags
  and rights behind for the next occupant.

## Current state

The policy is now implemented across the following files:

- `kernel/src/process/mount.rs`: `mount` and `umount` check
  `privileged()` before changing the namespace; `ListMounts` writes the
  ABI record through field offsets so padding is not overwritten.
- `kernel/src/process/power.rs`: audit and MAC label calls check
  `privileged()`.
- `kernel/src/process/identity.rs` exports the one `privileged()` helper
  for these checks.
- `kernel/src/syscall/handlers/filesystem/xattr.rs`: all four calls
  authorize the path through MAC, the mount/zone check for writes, and
  the file's mode bits for read or write.
- `kernel/src/syscall/handlers/policy.rs::parent_directory_write_checked`:
  create, remove, rename and create-on-open check the parent directory's
  write and execute bits; a mount point whose root cannot be looked up as
  a directory entry is left to the filesystem's own answer.
- `kernel/src/scheduler/core/life.rs` and
  `kernel/src/syscall/table/mod.rs::read_file`: exec and spawn normalize
  the path, check the caller's MAC label and require the caller's read
  mode bit on the image.
- `kernel/src/process/service.rs`: opening `block` requires root; a
  failed handle send reinstalls the donor's held mask.
- `kernel/src/syscall/table/file_ops.rs` and `flags.rs`: read, write,
  truncate, hole punch and file flags check the recorded rights mask.
- `kernel/src/process/signals.rs` and `kernel/src/scheduler/core/wait.rs`: handler
  and resume addresses are validated against the user window and
  non-SIGKILL sends are authorized by uid (RFC 0052 completes this).

## Design

### Privilege rule

Root is `uid == ROOT_USER_ID` from the scheduler's current task; a call
with no current task (host tests, kernel-internal probes) is not root.
The following calls refuse a non-root caller with `PermissionDenied`:

`Mount`, `Umount`, `MacSetPathType`, `AuditSetEnable`, `AuditReadLog`,
and `ServiceOpen` for `crate::service::BLOCK_NAME`.

Other services remain openable by name, because they are capability
endpoints with their own descriptor rights; only the raw block service
bypasses the filesystem and is made root-only here.

### Filesystem checks

Every path call checks the caller's token against the operation it is
about to perform:

- write operations: MAC write check, read-only mount and zone check, and
  the target's or parent directory's write/execute mode bits;
- read operations: MAC read check and the target's read mode bits;
- `exec`/`spawn`: normalize the path first, check MAC read against the
  caller's derived label, then require read access on the image.  A
  future extension may also require execute mode, but kernel images are
  currently created with the default file mode and requiring execute
  would break the boot without changing the mode-creation policy first.

A lookup failure for a mount's own root is not treated as a mode-bit
grant: the operation still reaches the filesystem, which is the layer
that can refuse a missing or non-directory target.  A future change can
teach the mount table to expose a root node and remove that exception.

### Descriptor rights

`SyscallTable` keeps the granted mask beside each slot.  Every file
operation that reads, writes or changes metadata checks the matching
bit in that mask before the node call.  `Duplicate` copies the mask;
`Dup2` replaces the target and clears the old occupant's flags and
rights; `take_owned` clears the slot's flags and rights after taking
the descriptor; a failed send reinstalls the descriptor with the
donor's original held mask.  A descriptor received with a narrower mask
therefore cannot use the old wider booleans behind it.

## Alternatives

- **Check only MAC and trust the root label.**  Simpler, but the uid
  boundary from RFC 0050 was introduced precisely so a lowered process
  cannot reach root-only operations.
- **Make the block service writable too and define per-sector policy.**
  The service currently refuses writes at the service layer.  Keeping
  reads root-only closes the bypass now; a future RFC can add a volume
  policy if programs need raw reads.
- **Enforce mode bits by rewriting descriptor booleans when a handle is
  narrowed.**  This duplicates policy in the variant and still leaves
  operations that do not consult the booleans; enforcing the mask at
  every operation is one rule.  The implementation can still narrow the
  booleans as an extra invariant if desired.
- **Refuse all non-root mounts by hiding the syscall numbers.**  The ABI
  is frozen; a runtime `PermissionDenied` is the answer programs can
  handle and the one tests can observe.

## Drawbacks

Programs that opened the block service from a non-root uid now fail; the
tree's boot tools and system tests run as root and continue.  And
`Open(CREATE)` in a directory whose parent cannot be looked up falls
back to the filesystem's refusal, which is weaker than an explicit mode
check for a mount root.  Requiring parent write bits also refuses
creating a file in a directory with mode 0555 even if the volume is
writable, which is the intended mode-bit boundary.

## Compatibility and migration

No syscall numbers change.  Non-root callers see `PermissionDenied` on
the administrative calls and the block service, and on file mutations
their mode bits do not grant.  Host tests that build a syscall context
with no identity still use the guest token; tests that need root set the
caller ids.  Boot programs run as root and keep their current paths.

## How this is proven

- Host syscall tests for: root-only mount/audit/MAC/block open; xattr
  read and write refused for a stranger, allowed for the owner; create,
  remove and rename refused without parent write bits; descriptor opened
  read-write and sent with read-only rights refuses write and truncate;
  a failed send restores the narrower mask; a duplicate copies the mask.
- `apps/systest` identity-drop cases remain green and add a non-root
  `ExecProcess` of a mode-denied file and a non-root `RemovePath` of a
  root-owned file.
- Boot logs and `sh scripts/verify.sh p2` still start `init` as root and
  pass all machines.

## Unresolved questions

- Whether the MAC policy should also be checked on signal delivery when
  MAC is disabled; RFC 0052 carries that question.
- Whether `exec` should require the execute mode bit once boot images
  are created with an execute mode; current images use the default file
  mode.
- Whether a mount root should expose a synthetic node so the parent
  directory check does not need its lookup-failure exception.
