# RFC 0053: Make fork and copy-on-write safe on a shared address space

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-29
- **Supersedes:** none

## Summary

A process with more than one live thread is refused a `fork`, a forked
child does not become runnable until its descriptor table has been copied,
and a process may not spawn a second thread while its address space still
contains copy-on-write pages.  The last rule makes every page table that
can take a COW fault single-threaded, so the existing local TLB flush is
enough and the kernel never needs a shootdown while holding the
scheduler's lock.  Kernel writes to user pages go through a helper that
resolves COW pages before the store instead of relying on a supervisor
fault, which riscv64 turns into a stop.

The child publication state and the threaded-fork refusal are already in
`kernel/src/scheduler/core/life.rs`; the remaining parts are the COW
drain on thread spawn, the fault-handler repair and the user-write
helper.

## Motivation

`fork_current` demotes the parent's writable pages to read-only COW
entries and then calls only the local `flush_translation`.  The comment
it carried assumed no other CPU translates through the parent's root,
which is false for a process with threads: a sibling thread on another
CPU keeps a writable TLB entry and can write the shared frame after the
fork, bypassing the child's snapshot.  `resolve_copy_on_write` has the
same assumption on the fault path and also treats "the PTE is already
writable" as an unresolvable fault, which kills a thread that merely hit
a stale TLB entry.

`fork_current` also admitted the child as `Runnable` before the wrapper
copied descriptors outside the scheduler lock.  A second CPU could run
the child against an empty table, or the child could exit before
`inherit` installed the copy, leaving a leaked descriptor table and a
pipe writer that never closes.

Finally, `user_range(..., write = true)` admits a COW page, and several
handlers then write through the user virtual address directly.  On
riscv64 a supervisor store to a read-only user page raises an unhandled
fault and stops the machine; on other machines it relies on faulting in
kernel mode with locks possibly held.  A program that forks and then
calls `Read`, `ReadDir`, `GetRandom` or a network receive into its stack
can hit this with no unusual input.

## Current state

- `kernel/src/scheduler/core/life.rs::fork_current` builds the child,
  sets its state to `State::Starting`, admits it, and returns
  `(pid, parent_pid)`.  It refuses a parent that has another unfinished
  task (`tid != pid`).  `kernel/src/scheduler/mod.rs::fork_current`
  copies descriptors and then calls `publish_forked`, which moves the
  child from `Starting` to `Runnable` and sends the inter-CPU line.
- `kernel/src/scheduler/task.rs` has the `Starting` state; the snapshot
  code in `kernel/src/scheduler/core/mod.rs` reports it as blocked until
  published.
- `kernel/src/address_space/space.rs::fork_from` and `share_frame`
  demote parent PTEs and flush only the current CPU.
- `kernel/src/address_space/space.rs::resolve_copy_on_write` refuses an
  already-writable PTE and flushes only locally.
- `kernel/src/interrupts.rs::resolve_write_fault` calls the resolver
  through `with_current_space`, which holds the scheduler's lock, so the
  resolver cannot call `shootdown::invalidate_others` there without
  risking a lock-order deadlock.
- `kernel/src/process/mod.rs::copy_to_user` and handlers such as
  `kernel/src/process/io/reads.rs`, `kernel/src/process/io/streams.rs`
  and `kernel/src/process/memory.rs` write through validated user
  pointers directly.
- `apps/systest` has thread-lifecycle and COW tests, but no test of a
  threaded process forking, of a thread-spawned process with COW pages,
  or of a write syscall into a COW stack on riscv64.

## Design

### One rule: COW pages live in single-threaded spaces

Before `spawn_thread` admits a new thread, walk the process's space and
resolve every COW page that belongs to it: for each read-only user leaf
whose frame is marked COW, allocate a private frame, copy the page,
replace the leaf, release the old frame's reference, and update the
space's ownership list.  The calling process currently has only the one
thread (the first thread spawn is the transition), so no other CPU
translates through its root and the local flush is sufficient.  A
process that already has a sibling has no COW pages left by induction.

The consequence is the invariant that every root containing a COW page is
used by exactly one task.  `resolve_copy_on_write` therefore keeps its
local flush, and `fork_from` can keep demoting under the scheduler lock
because a threaded parent is refused before reaching it.

### Fork refusal and error word

`fork_current` checks for any other unfinished task with the same pid and
refuses when one exists, before taking frames or a pid.  The refusal
should answer `InvalidArgument`, not the `OutOfMemory` that an `Option`
return currently maps to; change the lifecycle execution result to
`Result<u32, Error>` (or add a precheck with the same effect) so the
program is told why.  The refusal is the documented limit until a
stop-the-world fork exists.

### Child publication

The existing `Starting` state is kept.  The scheduler holds the child in
`Starting` from `admit_task` until the wrapper has called
`syscall::inherit` outside the scheduler lock and then publishes the
child under the lock.  No kernel path may return the child's pid before
`publish_forked` succeeds.  A `SIGKILL` aimed at a guessed pid while the
child is `Starting` records `termination` but does not make it
`Runnable`; publication checks the termination request and finishes the
child instead of running it.  The parent's descriptor copy remains a
single registry-locked operation; a partial table is still reported by
the returned count, which is the existing `inherit` contract.

### Resolve-on-fault

A write fault on a user page whose PTE is already writable means this
CPU holds a stale read-only TLB entry.  Flush the local translation and
answer the fault as resolved so the instruction retries; do not kill the
process.  A fault on a non-user page or a page whose frame is not marked
COW remains unresolvable.  With the single-threaded COW invariant the
resolver does not need a cross-CPU invalidation; a future change that
allows COW pages in shared roots must first add a shootdown that can run
outside the scheduler lock.

### Kernel writes to user memory

Introduce one helper, for example `write_user_bytes(address, bytes)` in
`kernel/src/process/mod.rs`, and one preflight helper for handlers that
write into a user buffer.  Before the store, walk the pages in the user
range under the tables lock, resolve any COW page into a private writable
page, and only then let the caller write.  `user_range(..., write=true)`
continues to admit COW pages so a syscall buffer on a forked stack is
valid; the resolution moves from "some handlers remember to do it" to
the shared write path.  Every `copy_to_user` call and every handler that
builds `from_raw_parts_mut` for a user destination must use the helper
or call the preflight first.  The preflight must not run with the
scheduler lock held; it takes the tables lock only, in the existing order.

## Alternatives

- **Stop all sibling threads for the duration of a fork and broadcast a
  TLB invalidation after releasing the scheduler lock.**  Closer to POSIX
  and avoids the refusal, but needs a suspend protocol, a second phase in
  the fork syscall and a shootdown that runs after the lock is dropped.
  It is the right future direction; this RFC keeps the smaller safe rule
  first.
- **Resolve COW eagerly on both sides of every fork.**  Correct and
  simple, but turns every fork into a full private copy and defeats the
  copy-on-write memory bound the loader and pool rely on.
- **Rely on the supervisor fault handler for kernel writes on every
  architecture.**  The fault path may run with locks held and is not
  implemented for riscv64 supervisor stores; an explicit preflight is
  portable and testable on a host.
- **Make `spawn_thread` return an error whenever the process has COW
  pages.**  Smaller, but makes a normal fork-then-spawn program fail;
  resolving the pages is the behavior a program expects.

## Drawbacks

A process that forks and then spawns a thread pays a private copy of its
COW pages at the first `spawn_thread`.  `fork` of a multithreaded
process is refused until a stop-the-world implementation exists.  The
preflight adds a page-table walk before a large user write; pages
already writable can be skipped once a leaf is checked.

## Compatibility and migration

No syscall number changes.  Refusing a threaded fork changes the answer
from a successful child to `InvalidArgument`; no current program in the
tree forks from a thread.  The `Starting` state is internal and appears
in process listings as blocked for the short publication window.  Kernel
writes to a COW user page now allocate a private frame before the write
rather than faulting during it; this is invisible to the program except
that riscv64 no longer stops.

## How this is proven

- Host scheduler tests: a child stays unselectable until published; a
  child killed while `Starting` never runs; threaded fork returns the
  refusal; a space with COW pages resolves them all before a thread is
  admitted.
- Address-space tests: resolving an already-writable PTE succeeds and
  flushes; fork demotes only writable private pages; shared mappings keep
  their permissions.
- `apps/systest`: a fork-then-spawn-thread case that writes the stack,
  a syscall writing into a forked stack on riscv64, a 4-CPU fork
  isolation load that checks parent and child do not see each other's
  writes, and a program attempting a threaded fork and checking the
  error word.
- The full gate (`sh scripts/verify.sh p2`) on all four machines, with
  riscv64 exercising the user-write path.

## Unresolved questions

- Whether threaded fork should later be supported with stop-the-world;
  this RFC does not decide the protocol, only the safe refusal now.
- Whether a COW page shared through `fork` may also be `PROT_EXEC`; the
  existing W^X rule refuses writable executable pages at load time, and
  the resolver keeps that refusal.
- Whether the preflight should be exposed as a separate validation phase
  or folded into a typed user-buffer object; the implementer may choose
  either as long as no direct write remains on a COW page.
