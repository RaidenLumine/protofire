# RFC 0018: Let a process have a second thread

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-23
- **Supersedes:** none

## Summary

Give a process the ability to run two tasks through **one** address space, and
make `ListThreads` report them.  Today one task is one process: every task owns
its own `AddressSpace`, and `ListThreads` answers one record per process with
the thread id equal to the pid.  That was a deliberate state, recorded in
`docs/status.md`, and this document is the change to it.

## Motivation

When this RFC was written, one item was still owed: "One task is one process.
Nothing needs a second thread today, which is why the row is a capability and
not a syscall: a thread is a shape the scheduler, the address space and the
signal record would each have to learn, and a program that wanted one would be
the first to say what it needs from the others."

That last clause is the argument this document answers rather than ignores.  A
program that wants a second thread wants exactly one thing from the kernel:
**two tasks that can see each other's writes**.  Everything else -- a shared
heap, a lock, a join -- is the program's, built on that.  So the kernel's share
of threads is the address space, the identity, and the signal record, and
nothing about scheduling policy.

## Current state

Measured, by reading the scheduler and the address space.

**A task owns its space.**  `Task.space` is `Option<AddressSpace>`
(`kernel/src/scheduler/task.rs`), and `AddressSpace` holds its root frame and a
growable `frames` list by value.  `fork` builds a **second** space with
`fork_from`, sharing individual frames through the pool's co-owner count
(`kernel/src/address_space/space.rs`).  So the sharing machinery exists and is
tested; what does not exist is two tasks naming the *same* space.

**Exit takes the space away.**  On exit the scheduler does
`task.space.take()` (`kernel/src/scheduler/core/switch.rs`), and `reap_finished`
releases whatever is left.  With one owner that is right.  With two it would
free the pages out from under the survivor.

**Identity is one number.**  `Task.pid` is the process's identity and the
thread's, and `ListThreads` writes `pid` into the record's `thread_id`
(`kernel/src/process/introspect.rs`).  A second thread would either collide
with its sibling or need a number of its own.

**Signals name a task by pid.**  `send_signal_to` finds a task by `pid` and
queues into its ring.  A thread with its own identity would need a rule for
which of a process's tasks a signal reaches, and the answer a program expects
is "the process", not "whichever thread".

**The number is free.**  The ABI's highest number is `ServiceSubmitBytes =
202`; 203 is unused, and `docs/fmts/syscall-abi.md` says nothing is frozen
before 1.0.

## Design

### The decision

**A thread is a task that shares its process's address space; the process is
the identity, the thread is the unit of scheduling.**  Two numbers, and the
distinction is the whole design:

- a **process** owns the address space, the signal ring, the fault handler and
  the status a parent waits on;
- a **thread** owns a context, a state, a stack and a place in the run queue.

So `Task` gains the thread's own number and keeps the process's, and the space
moves from the task to the process it belongs to.

### What moves

1. **The space becomes the process's, and does not move.**  `Task.space`
   stays where it is, in the one task that holds it; what changes is that every
   lookup -- the switch's root, a fault's resolver, `Mmap`, `Brk`, `exec`,
   `fork` -- resolves it **through the pid** rather than reading the running
   task's own field.  A spawned thread carries `None` and reaches its process's
   pages through that lookup, which is why no page-table code changed at all.

   This is a correction to the first draft of this document, which moved the
   space into a per-process slot table with an owner count.  That version
   worked on x86_64 and broke aarch64's `init`, and the slot bookkeeping around
   `exec` is where the break lived; keeping the space in the task has no such
   bookkeeping to get wrong.  The attempt's finding is recorded below rather
   than deleted, because the reasoning that led to the simpler shape is the
   useful part.

2. **Identity splits.**  `Task` gains `tid` beside `pid`.  `GetPid` answers the
   **process** id and stays what it was.  A new call answers the thread id, and
   `ListThreads` writes `tid` where it wrote `pid`, so the call's contract -- a
   record per thread -- becomes true instead of nearly true.

3. **A thread is created by a call.**  `ThreadSpawn(entry, argument, stack)`
   starts a second task in the caller's space at `entry` with the given stack
   and argument, and answers its tid.  The program passes the stack because a
   kernel that picked one would be deciding a program's memory layout.

4. **Exit is per thread, and the process outlives the last one.**  A thread's
   `Exit` finishes that thread and wakes whoever joins it.  The **space**
   stays in one task of the process; when the task holding it exits, the space
   passes to a surviving sibling rather than back to the pool, and only the
   last thread out releases it.  A process's status is its **main thread's**,
   which is `tid == pid`, and which is what a `WaitProcessOf` names: a spawned
   thread's exit finishes its task and leaves `status` unset, so a wait cannot
   mistake it for the process ending.

5. **Signals reach the process.**  `send_signal_to` keeps taking a pid and
   queues into the **process's** ring, which lives in the main thread
   (`tid == pid`) rather than in whichever task the search meets first: a
   sibling has its own ring that nothing reads, so a signal queued there would
   be a signal delivered to nobody.

### What does not move

- `fork`, which builds a new **process** and therefore a new space: a fork of a
  threaded process forks the calling thread, and the child has one thread.
  That is what POSIX says and what the existing `fork_from` already does.
- The scheduler's placement, preemption and migration: a thread is a task, and
  every rule that holds for a task holds for it.
- The syscall numbers that serve today, including `GetPid` and `ListThreads`.

### What it costs a program

A program that wants threads must give each one a stack and say where it
starts; there is no implicit thread-local storage, and `ThreadSpawn` does not
copy one.  A lock is the program's, built on whatever the ABI gives for
atomics.  This is stated because a caller used to `pthread_create` will look
for more and should not find it.

## Alternatives

- **Make threads a second process that shares memory through a shm region.**
  It loses because two processes with a shared region do not share a stack, a
  brk or a fault handler, and a thread that could not fault into its process's
  handler would be a thread the program cannot debug.
- **Give each thread its own copy of the space, shared frame by frame, as
  `fork` does.**  It loses on writes: `fork` demotes every page read-only and
  copies on the first write, so a thread writing a variable the other thread
  reads would write to its own copy.  Threads are the opposite requirement.
- **Keep one task and let it run two instruction streams by switching inside
  the kernel.**  It loses because that is a green-thread scheduler, which is a
  policy the kernel would be imposing on a program that has its own.
- **Do nothing, and record threads as refused.**  It is honest and it is what
  the tree did before this RFC.  It loses because the condition quoted above --
  "a program that wanted one would be the first to say what it needs" -- is met
  by a boot whose programs can be given one, and because the shape it needs is
  narrow enough to state in a page, which this page is.

## Drawbacks

- **The address space's ownership is the hardest part of this change.**  A
  `take()` on exit that was correct for one owner silently frees pages a
  surviving thread is using, and the symptom is a fault in the survivor at an
  address that was valid a moment before.  The change has to be all-or-nothing:
  a half-migrated space is worse than none.
- **Two numbers where there was one is a rule a reader has to learn.**  Every
  call that takes a task id has to say which it means, and `send_signal` taking
  a pid while `ThreadJoin` takes a tid is exactly the kind of asymmetry that a
  later reader will get wrong once.
- **A per-process signal ring and a per-thread context have different
  lifetimes.**  A thread that exits must leave the ring intact, and a process
  whose last thread exits must not.

## Compatibility and migration

One new syscall number, 203, and no change to any number that serves.  A
program that never calls `ThreadSpawn` sees exactly what it saw: one thread per
process, `GetPid` unchanged, `ListThreads` answering one record per process
because each process has one thread.  The census now records the calls that
serve threads; the one item this RFC closed is no longer on the roadmap.

The census does not move: this is a new number in a range that is not frozen,
not a renumbering.

## Where this stands

Implemented.  `ThreadSpawn` is served at 203, `Task` carries `tid` beside
`pid`, and the space stays in the one task that holds it -- a spawned thread
carries none and reaches its process's pages through `Scheduler::root_of` and
`Scheduler::space_of`, which resolve by pid.  The exit path hands the space to
a surviving sibling and releases only when the last thread leaves.

Measured on all three machines: x86_64 prints 231 required lines, aarch64 197
(three boots, three passes), riscv64 180, and each prints

```
protofire: a thread outlived its process's main thread
```

with `address spaces reaped 26` for 27 exits on x86_64 and aarch64.  The host
suite is 322 tests, five of them this change's.

Two mutations were measured.  Releasing the space at a thread's exit turns the
boot red, with the surviving thread faulting in the page that was freed
(`fault at 0x80400000dd, read, not mapped`).  Counting a thread's exit as a
process exit turns the boot's statuses line red, which is the defect the gate
caught before any machine was asked about it.

## How this is proven

**The host tests.**  The scheduler's own suite, which builds tasks without a
machine, gains five: a thread shares its process's pid and has a tid of its
own; a listing names each thread by its tid while a wait names the process; a
thread's exit does not answer for its process; a signal sent to a process
reaches its ring and not a sibling's; and a pin applies to every thread of a
process.

**The boot's line.**  The ordering is the proof, and it is deliberately the
opposite of the obvious one.  `init` writes a byte into a page, spawns a
thread, and **exits** -- and only then does the spawned thread read the page
and write it back.  A kernel that released a process's pages when any thread
of it exited has freed them before the thread ran, and the thread's first
access faults at an address that was valid a moment before.

This was measured, and it is why the ordering is what it is: the first version
of this exercise had the *thread* write and the main thread read, and the
mutation below **passed it**.  A spawned thread holds no space, so "let the
exiting thread release it" was a no-op in that shape.  With the ordering
reversed the same mutation fails with `fault at 0x80400000dd, read, not
mapped`, the surviving thread dying in the page that was freed beneath it.

**The accounting.**  The boot's existing `address spaces reaped` line must
still equal the number of **processes**, not threads.  Measured: 27 exits, 26
address spaces, on both x86_64 and aarch64.

**The mutation.**  Let the exiting holder release the space instead of handing
it to a sibling, and the boot line above goes red; measured, with the fault
address in the page the two threads shared.

**The gate caught one defect of its own.**  Counting every `Finished` task as
a process exit put pid 1 in the statuses line twice -- once with the
program's status and once with the thread's -- and the boot's own statuses
line refused it.  The rule that fixed it is `tid == pid`, and it is now what
every process-level question asks.

## What an attempt found

An implementation was written and reverted in the same session, and the
reasons are worth keeping because they are this design's real cost.  The
second attempt kept both findings and changed the shape, and it landed.

**The space table worked, and the boot proved it on x86_64.**  Moving
`AddressSpace` out of `Task` into a per-process slot table with an owner count
took sixteen call sites, the exit path, the reap path and `exec`, and x86_64
booted through it with all 230 lines: a thread spawned, wrote a page the main
thread read, and `ListThreads` named it by its own id.

**Two things it exposed that the design did not predict:**

- **A thread's first argument needs setting.**  `starting_context` builds a
  program entry context and leaves the argument registers zero, so a thread
  entry that reads its argument writes address zero.  Measured as
  `fault at 0x0, write` on the thread's first instruction.  The fix is
  `arch::set_argument(context, 0, argument)`, which is now part of this
  design rather than an implementation detail.
- **A finished task's slot may be reused by a thread**, so a listing's
  **count** is not the measure of whether a thread was admitted: the total can
  stay the same while the record is new.  The proof is the record's tid, and
  a check on the count measures the slot table instead.

**And it broke aarch64, which is why it was reverted.**  After the change
aarch64's `init` faulted at `rsp 0x8040007b00` writing a page the kernel had
left read-only, at `rip 0x8040000234` -- within the first 0x50 bytes of the
image, before any of the thread exercise ran.  Three variants of the `exec`
path were tried (new slot, in-place replace, replace-then-release-after-switch)
and none recovered it; reverting the whole change did.  The defect was in how
the space table interacted with `exec` on that machine.

**The second attempt did not move the space at all, and that was the fix.**
Measured before starting: the reverted tree booted aarch64 three times out of
three, so the fault was the change's and not an intermittent machine.  With
the space left in the task that holds it and every lookup resolved through the
pid, all three machines boot green -- aarch64 three of three, and the same
26-address-spaces-for-27-exits accounting as x86_64.  The lesson is not that
the table was unsound; it is that the table's bookkeeping was a second fact
about who owns what, and the pid already answers that question.

**The proof needed two attempts as well.**  The first ordering -- thread
writes, main thread reads -- passed the mutation that releases the space at any
thread's exit, because a spawned thread holds nothing to release.  Reversing
the ordering, so the main thread exits first and the spawned thread touches
the page afterwards, made the same mutation fail.  A proof that a mutation
cannot break is not a proof.

## Unresolved questions

- **What a `fork` from a threaded process does with the other threads.**  This
  document takes the POSIX answer, which is that the child has only the calling
  thread and its own copy of the space, and does not copy their stacks.  The
  child is a new **process** with one thread, so the other threads of the
  parent do not exist in it at all.  Whether the kernel should refuse a fork
  when other threads exist -- because a child with a lock held and no thread to
  release it is a deadlock -- is a decision this document leaves to the first
  program that does it.
- **What an `exec` from a spawned thread does.**  This document **refuses**
  it, and the refusal is stated rather than accidental: the calling task holds
  no space, so an exec would make it a second holder of its process's pages
  while the sibling still ran the old image in them.  POSIX answers by ending
  every other thread of the process, and this kernel does not do that yet.  A
  later document could take the POSIX shape, which is a signal to every
  sibling and a wait for them to stop.
- **Whether a thread may exit without joining.**  A detached thread is a thread
  whose exit frees its stack and not its process's space.  This document
  requires a join, because the alternative is a stack nobody can say when to
  reclaim.  There is no `ThreadJoin` in this change at all: a thread's exit
  finishes its task, and a program that wants to wait for one spins on the
  memory it shares, which is what `init`'s exercise does.
- **The stack's guard.**  A caller passes a stack top; whether the kernel maps
  a guard page below it is a memory-layout decision this document does not
  make.  The kernel checks the top byte against the page tables, which refuses
  a stack no task has, and nothing more.  [RFC
  0051](0051-guard-the-user-stack-with-an-unmapped-page.md) later gives the
  exec-built process stack a one-page guard; thread stacks stay the caller's
  layout.
