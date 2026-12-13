# RFC 0022: Say whose number a descriptor is

- **Status:** Implemented
- **Author(s):** comyugetsu <475567850@qq.com>
- **Date:** 2026-12-01
- **Supersedes:** none

## Summary

A child that closes a descriptor it inherited closes its parent's.  Two recorded
decisions cause it together: a fork copies each descriptor into a free slot, and
a child may name a slot its ancestor owns.  This document proposes that a number
belong to a process: each process has its own table from number to slot, and a
fork copies the table, so a child's number names the child's copy.

## Motivation

At the time this RFC was written, the defect was open on every boot that
reached the probe on all three machines.  What it costs a program is the
ordinary shell sequence: fork, close the unused pipe end in the
child, go on using it in the parent.  The parent's end is gone, and the child's
copy, at a number the child was never told, keeps the pipe open for a reader
that waits for end of file.

## Current state

- `kernel/src/syscall/table/mod.rs` holds one array of `MAX_DESCRIPTORS` slots
  for the machine.  A descriptor number is an index into it, and each slot
  records the pid that owns it.
- `inherit` in `kernel/src/syscall/table/ownership.rs` copies a parent's slots
  into free ones, owned by the child.
- `check_owner` in the same file admits the owner and any descendant of it.  Its
  comment gives the reason: the copy is not at the number the parent had, so
  without the rule the child could not name what it holds.
- `close_for` and `duplicate_onto_for` in
  `kernel/src/syscall/table/descriptors.rs` act on the slot the number indexes.
  The second now refuses a target the caller does not own; the first cannot
  refuse one, because the number is the only name the child has.
- `release_owned` gives back what a pid owns when its last thread ends.

## Design

**A number is a process's.**  The registry keeps, for each pid with anything
open, an array of `MAX_DESCRIPTORS` optional slot indices.  The slots stay one
pool for the machine.

**One translation.**  `slot_of(caller, number)` answers the slot, or
`InvalidArgument`.  Every lookup goes through it, and `check_owner`'s ancestor
rule is removed, because a child's own table names everything it inherited.  A
caller with no pid is the kernel's own and keeps naming slots directly.

**Allocation.**  An open, a `Dup` and a `Pipe` take a free slot and the lowest
free number of the caller's table.  Either being full answers `OutOfMemory`, and
nothing is taken.

**Fork.**  `inherit` copies each slot as it does today and enters the copy at
the **parent's number** in the child's table.

**Close, `Dup2`, exec and exit.**  `Close` clears the caller's entry and the slot
it named.  `Dup2` acts on the caller's entry alone, so the refusal of a target
another process holds has nothing left to refuse and goes.  Close-on-exec walks
the caller's table.  The last thread's end releases the table and its slots.

**Passing a handle.**  `SendHandle` moves the slot and enters it at the
receiver's lowest free number, which is the number `ReceiveHandle` already
answers.

**Epoll.**  An interest is held by the object's key, which does not change.

## Alternatives

**Copy into the same number of one machine-wide table.**  Impossible: the
parent's number is the slot the parent is using.

**Make a child's `Close` take the child's copy.**  The close would look for a
slot of the caller's that names the same object.  Two descriptors on one object
are then told apart by nothing, and every other call through the ancestor's
number still reaches the parent's slot.

**Refuse a child's `Close` of an ancestor's number.**  It protects the parent and
leaves the child unable to close what it holds, so a reader waiting for end of
file waits for the child's exit.  It is the smallest change and the natural
stopgap if the design above is not taken.

**A pool of slots per process.**  It removes the shared pool and with it the
bound one process can exhaust.  That is a separate decision about limits, and
this one does not need it.

## Drawbacks

Every lookup gains an index.  Each process with something open costs an array of
`MAX_DESCRIPTORS` entries.  A kernel path that carries a number across a wait
must carry the caller with it, and every such path has to be read once.

## Compatibility and migration

No syscall number and no argument moves.  What a number means does, which
`docs/fmts/syscall-abi.md` section 3.2 permits before 1.0.

A program that opened a descriptor **after** a fork and had its child name it by
that number works today and would stop: the child's table was copied before.
`init` is the one program in the tree to read for that.

The gate asserts exact numbers, `descriptor 4` on x86_64 among them.  Numbers
become the process's lowest free one, so those lines move once, in the change
that moves them.  It lands as one commit: a build with half the lookups
translated would name the wrong slot.

## How this is proven

- Host tests beside `kernel/src/syscall/table/tests.rs`: a child's close leaves
  the parent's descriptor; a child's copy is at the parent's number; a number
  closed in one process is free in that one only; a full table refuses and takes
  nothing.  Restoring the ancestor rule must fail the first.
- A step in `init`'s `calls_an_audit_found`: the child closes the write end it
  inherited, and the parent writes through its own and then reads end of file
  once it has closed it.  Today that step fails.
- The audit's probe T5, before and after, on all three machines.

## Decision

**Accepted on 2026-12-06.**  A number belongs to a process.  Each process
keeps its own number-to-slot table, keyed by pid, and a fork copies the
table at the parent's numbers.  Every lookup goes through
`slot_of(caller, number)`, and `check_owner`'s ancestor rule goes away.
The slots stay one machine-wide pool, and `MAX_DESCRIPTORS` bounds both a
process's table and the pool in this change.  A pool per process is left
as a separate decision about limits, as the alternatives say.

Threads of one process share that table.  RFC 0018 makes identity one
number shared by a process's tasks, so a per-thread table would make two
tasks of one process disagree about what a number means.  `release_owned`
gives the table back when the process's last thread ends.

The stopgap is not taken, first or at all.  Refusing a child's `Close` of
an ancestor's number would protect the parent but leave the child unable
to close what it holds, so a reader would still wait for the child's exit.
It is the fallback for a decision against the design above, not a step
before it; landing it first would add a refusal this decision removes and
would need a second change.

The compatibility cost is accepted.  Section 3.2 of
[`docs/fmts/syscall-abi.md`](../fmts/syscall-abi.md) permits a change of
meaning before 1.0, and no syscall number or argument moves.  The gate
asserts exact numbers, and those lines move once in the commit that
translates the lookups.  That commit also adds the host tests and the step
in `init` that close the defect; the gate line and the host tests record what
each proved.

## Implementation

Landed in one commit on 2026-12-06.  `SyscallTable` holds a per-pid array
from number to slot, and `slot_of` is the one translation every lookup takes.
`insert` derives the owner from the descriptor and installs the number in
that process's table; the boot process keeps naming slots directly.  `fork`
copies the parent's numbers, `Close` and `Dup2` name only the caller's
numbers, and `release_owned` drops the table with the process.

The proof is threefold.  Host tests in `syscall::table::tests` cover the
child's close, a number freed in one process only, and a full table taking
nothing.  `init` forks a child that closes its inherited number, then writes
and reads end of file through the parent's own number; the gate requires
that line on all four machines.  Before the change the same boot failed
with `init` exiting 200 and no such line.
