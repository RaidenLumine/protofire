# RFC 0054: Keep shared memory from being writable and executable

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-29
- **Supersedes:** none

## Summary

A shared-memory region chooses one side of W^X for its whole life.  Once
any attach has mapped a region writable, no attach may map it executable;
once any attach has mapped it executable, no attach may map it writable.
A read-only attach is compatible with either choice because it adds no
write or execute permission to the frames.  The rule is recorded on the
region, not on one mapping, so two processes attaching the same key at
different addresses cannot produce a writable mapping and an executable
mapping of the same physical pages.

The region rule is already implemented in `kernel/src/shm/mod.rs` and
`kernel/src/shm/target.rs`; this RFC records why the alternative of
checking one attach at a time is insufficient, and what tests and ABI
notes must accompany it.

## Motivation

`AddressSpace::map_shared` refuses a single mapping that is both writable
and executable, which protects a process from mapping a shared page as
`PROT_WRITE | PROT_EXEC` in one call.  It does not protect the pages
across attaches: process A may attach key K with `PROT_WRITE`, and
process B, or a second attach in A, may attach the same K with
`PROT_EXEC`.  Both mappings reach the same frames, so the physical page
is writable through one mapping and executable through another.  A
program can write code through A's address and execute it through B's
address, which is exactly the pair `SECURITY.md` says the kernel
refuses.  Shared memory is also the one mapping a process can keep after
`fork`, so the pair survives a process split.

## Current state

- `kernel/src/address_space/space.rs::map_shared` checks
  `writable && executable` for one call and then maps every frame with
  those permissions.
- `kernel/src/shm/mod.rs::Region` records key, attach counts, marked
  state, length and frames.  It has no permission state.
- `kernel/src/shm/target.rs::attach` looks up the region, calls
  `begin_attach`, takes frame references and asks the scheduler to map
  the pages with the caller's `PROT_WRITE` / `PROT_EXEC`.
- `kernel/src/syscall/handlers/memory.rs::shm_at` rejects a single
  attach with both bits and passes the two booleans down.
- No host or system test attempts two attaches with conflicting
  protections.

## Design

`Region` gains two sticky booleans: `writable_mode` and
`executable_mode`.  `begin_attach_with(writable, executable)` refuses
when an executable attach meets a region that is or has been writable,
or a writable attach meets a region that is or has been executable;
otherwise it updates the mode bits and increments the pending count as
before.  The bits are set before the mapping is attempted and stay set
for the region's lifetime; a failed attach leaves them set, which is
conservative and avoids a race where a failed or detached attach
reopens the window.

A read-only attach (`PROT_READ`, or a flags word without write or exec)
sets neither bit and is always compatible.  `fork` inherits an existing
mapping unchanged; an inherited mapping already has the same protection
as the parent's because the region's choice was made when the first
mapping was created.  `ShmAt` still refuses `PROT_WRITE | PROT_EXEC` in
one call; the region rule handles the two-call and two-process forms.
The refusal is `Busy` or `PermissionDenied`: the current implementation
returns the same refusal `begin_attach` gives for a marked region, and
the implementer may keep that word or use `PermissionDenied`; it must not
silently downgrade the requested permissions.

The sticky rule is deliberately stronger than tracking live attach
counts.  Tracking counts needs an attach record to know which protection
is being detached, and a transient race between detaching the last
writable attach and attaching an executable one is possible while the
region is still alive.  A region that ever allowed writes can never
allow execution; a program that wants both creates two regions, which
cannot share a physical frame through this interface.

## Alternatives

- **Forbid `PROT_EXEC` on every shared attach.**  Simple and certainly
  safe, but removes a legitimate use of shared code pages and would
  make the ABI flag permanently refused.  The region rule keeps
  executable shared regions possible when they are never made writable.
- **Check live attach counts and reopen the mode when no writable
  mapping remains.**  More permissive, but requires storing the
  protection of each attach and races with a concurrent attach/detach.
  The sticky rule costs a region that changes role only by asking the
  program to create another region.
- **Make `map_shared` copy frames instead of sharing when protections
  conflict.**  That silently turns shared memory into private memory,
  breaking the one promise of the interface.

## Drawbacks

A region cannot be reused for a different protection after all attaches
detach while the region still exists.  Programs that create, attach
writable, detach all, and later attach executable must call `IPC_RMID`
and create a new key.  A failed attach can permanently mark a region
writable or executable even though no mapping survived; this is a
conservative failure rather than a security hole.

## Compatibility and migration

No syscall numbers or record layouts change.  A program that previously
succeeded at mixing writable and executable attaches now receives a
refusal at the second attach.  `PROT_WRITE | PROT_EXEC` in one call was
already refused.  The region record is in kernel memory only and does
not outlive a boot, so there is no on-disk migration.

## How this is proven

- Host tests in `kernel/src/shm/mod.rs`: a region refuses writable
  after executable, refuses executable after writable, allows read-only
  after either, and a failed attach does not clear the chosen mode.
- A `kernel` host test or a target test that calls `ShmAt` twice on one
  key with conflicting protections and checks the second is refused.
- An `apps/systest` case that attaches one key writable in one process
  and executable in another, expects the second to fail, and checks the
  first mapping still reads and writes its own bytes.
- Existing shared-memory, fork and memory system tests stay green.

## Unresolved questions

- Whether a region should clear its mode bits when it becomes vacant
  and is still in the table.  The current decision keeps them sticky;
  changing this needs a synchronization argument for detach versus a new
  attach.
- Whether an executable region should also refuse a read-write attach
  from `fork` after the parent mapped it read-only; the current rule
  only looks at the executable bit, and read-only inheritance adds no
  write permission.
