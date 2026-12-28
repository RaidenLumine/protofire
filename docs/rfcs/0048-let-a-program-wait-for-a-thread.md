# RFC 0048: Let a program wait for a thread and read its status

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Add one syscall, `WaitThread(tid)` (next free number, 208), by which a process
waits for one of its spawned threads to finish and receives the thread's
`Exit` status exactly once.  It blocks while the thread runs, answers
`NotFound` for a tid that is not a live or unreported sibling of the caller's
process, and `InvalidArgument` for the process's own pid or the caller's own
tid.  Consuming the
status marks the thread's task slot reusable, and a process's final exit
releases all of its unreported finished threads, fixing a leak where a
spawned thread's slot is never reused today.

Depends on RFC 0047 for the dispatch entry and decoder, and on RFC 0045 for
the slot cap it helps satisfy.

## Motivation

Threads can be started with `ThreadSpawn` in
`kernel/src/process/lifecycle.rs`, and `ListThreads` names their tids, but no
call reports how one ended.  The exit path in
`kernel/src/scheduler/core/switch.rs` stores `task.status = status` for every
exiting task, while only the main thread's status is recorded in the exit
history and consumed by `consume_exit_status` in
`kernel/src/scheduler/core/wait.rs`.  A thread's status is therefore written
and unreadable.

The same omission leaks task slots.  `Scheduler::admit_task` in
`kernel/src/scheduler/core/mod.rs` reuses a slot only when
`state == Finished && status_reported && space.is_none()`.  A thread exits as
`Finished` with `status_reported = false`, and nothing ever sets it to true,
so every `ThreadSpawn` permanently consumes one slot.  The host test
`a_thread_s_exit_does_not_answer_for_its_process` in
`kernel/src/scheduler/tests.rs` pins the correct half (a thread exit must
not answer as the process's status) but does not look at the thread's own
slot afterwards.  With RFC 0045's cap this leak becomes a refusal that a
long-running program provokes by joining threads it never could wait for.

## Current state

- `Scheduler::spawn_thread` in `kernel/src/scheduler/core/life.rs` assigns a
  fresh `tid` from `next_pid`, copies the template's identity, affinity,
  image path, arguments, directory and name, and admits a task with no space.
- A spawned thread shares its process's pid; `GetPid` answers the pid,
  `ListThreads` answers the tid; `only_the_last_thread_of_a_process_ends_it`
  pins that the process continues until its last thread exits.
- `Scheduler::exec_current` refuses to run when a sibling thread exists
  (`may_exec`); ending siblings on `exec` is a separate decision not made here.
- `abi/src/number.rs` has no thread wait; its last variant is
  `FileTimestamps = 207` and `PUBLIC_SYSCALL_COUNT` is derived from it.
  `user_abi/src/lib.rs` has `sys_thread_spawn` and no wait wrapper.
- Calling requirements from `docs/fmts/syscall-abi.md` section 5 apply: add
  the variant, move the count, register the handler, update the frozen-range
  tests, document and test.

## Design

### The call

`WaitThread(tid)` takes one word, the thread id from `ThreadSpawn`, and no
buffer.  It answers:

- the thread's exit status (the value passed to `Exit`, or `FAULT_STATUS` for
  a thread that died from a fault), once;
- `NotFound` when the tid names no task, names a task of another process, or
  names a thread whose status has already been consumed;
- `InvalidArgument` when `tid` equals the caller's own pid or the caller's own
  tid: the main thread is waited for with `WaitProcessOf`, keeping the two
  calls apart, and a thread naming itself would park on its own exit.

The target must be a spawned thread and not the caller:
`task.pid == caller_pid && task.tid == tid && task.tid != task.pid &&
task.tid != caller_tid`.  Any thread of the process may wait for any other
spawned thread of the process, the main thread or a sibling.  A live target
parks the caller; the existing exit wake
resumes the wait for a retry, the same discipline as `block_unless_pid` in
`kernel/src/scheduler/core/wait.rs`.  If the target has finished before the
call, the status is returned without parking.

The consuming call sets the target's `status_reported = true`, which together
with its absent space makes the slot reusable by the next admission.  A
thread that has finished but has not been waited for stays waitable until the
process ends; that is what makes a join reliable rather than a race.

### Reclaiming at process end

When a process's last thread exits (the existing `begin_exit` answer `true`
and `process_ends` in `kernel/src/scheduler/core/switch.rs`, where RFC 0044's
orphan release runs), every finished spawned thread of that pid whose status
is unreported is marked reported:
there is no thread left that could wait for it.  The main thread's zombie is
handled by RFC 0044's parent rule, not by this one.

### Status rules unchanged for processes

`consume_exit_status` keeps matching only the main thread; `WaitProcess` and
`WaitProcessOf` never return a thread's status; the exit history records only
main-thread exits.  A thread's status is only ever answerable through
`WaitThread` and only while its process lives.

## Alternatives

**Auto-reap thread exits with no way to read the status.**  This fixes the
slot leak with less surface, but loses the result of every thread's work and
leaves a program unable to tell a thread that finished from one that failed.
It is simpler, and would be the fallback if `WaitThread` were rejected as too
much ABI.

**Make `WaitProcessOf` answer threads too.**  Rejected: host tests and the
process model deliberately separate the two, and a parent waiting on a child
must not consume a thread's status.

**Return the status when the thread exits through a shared-memory mailbox the
program sets up.**  Rejected: that is a program convention with no kernel
enforcement, cannot wake a waiter, and does not let the kernel reclaim the
slot safely.

**Add a detach flag to `ThreadSpawn`.**  Not needed: an unjoined finished
thread is released at process exit, and the process that cares can call
`WaitThread`.  If detached threads in long-lived processes become a need, a
flag is additive.

## Drawbacks

- One more syscall number (208) moves `PUBLIC_SYSCALL_COUNT` to 209, the
  pinned tests in `abi/src/number.rs`, the table size, and the ABI document.
- A long-lived process that spawns threads and never waits still keeps
  finished thread slots until it exits; `WaitThread` is the release path, and
  the status documentation must say so.
- A thread's `Exit` status is now part of the contract, whereas today it is
  an unread field; a thread whose code exits with a meaningless status still
  stores one, which costs nothing and reads as the value passed.

## Compatibility and migration

The call is additive; no existing number changes meaning.  `docs/fmts/syscall-abi.md`
gets the new number and record-free contract, `user_abi/src/lib.rs` the
wrapper `sys_wait_thread`, `abi/src/number.rs` the variant and updated count
test, and `docs/status.md` the thread-wait section and the slot-reclaim rule.
A program built before this change is unaffected.

## How this is proven

Host tests in `kernel/src/scheduler/tests.rs`:

- a finished thread's status is returned once, and a second wait is
  `NotFound`;
- a wait for a running thread parks and is woken by its exit;
- a tid of another process is `NotFound`, and the process's own pid or the
  caller's own tid is `InvalidArgument`;
- a finished thread's slot is reusable after its wait, and is not reusable
  before it;
- a process's final exit marks its finished unwaited threads reported, making
  their slots reusable;
- `WaitProcessOf` still ignores a thread's exit (the existing
  `a_thread_s_exit_does_not_answer_for_its_process` remains);
- a thread dying by fault reports `FAULT_STATUS` through the wait.

Decoder and handler tests from RFC 0047: the decoder rejects a missing
argument shape if one exists (the call has one word and no pointers), and the
executor maps the scheduler's answers to return values.

Ring-3 system tests in `apps/systest/src/main.rs` (quick suite):
`thread-lifecycle` spawns a thread on a mapped stack, has it write a shared
page and exit with a known value, then joins it and checks both the status and
the shared byte; a second join is `NotFound`; a fork child attempting to join
the parent's tid is `NotFound`.  A full-suite case `thread-churn` spawns and
joins more threads than `MAX_TASKS` sequentially, proving the slots are
reclaimed instead of hitting RFC 0045's cap.

## Execution plan

1. **ABI and wrapper.**  Add `WaitThread = 208` in `abi/src/number.rs`, move
   `PUBLIC_SYSCALL_COUNT` and its pinned tests, add the ABI document entry and
   the `user_abi` wrapper.  Done when `cargo test -p abi -p user_abi` passes.
2. **Scheduler query.**  Add the thread-wait query and consume path in
   `kernel/src/scheduler/core/wait.rs` and `mod.rs`, using the main-thread
   exclusion and the process's pid; add the final-exit release of finished
   thread tasks.  Done when the host tests above pass.
3. **Dispatch entry.**  Add the decode/execute pair to the RFC 0047 table and
   remove nothing else; map `InvalidArgument`/`NotFound`/status as specified.
   Done when the handler tests pass and the existing boot lines are unchanged.
4. **System cases.**  Add `thread-lifecycle` to the quick list and
   `thread-churn` to the full list in `apps/systest/src/main.rs` and
   `tools/xtask/src/gate/expected.rs`; use a pipe handshake or a shared page
   for ordering, no timing assumptions.  Done when the quick suite passes on
   all four images and the full suite on x86_64.
5. **Documents and floor.**  Update `docs/status.md`, re-record
   `scripts/crate-tests-baseline.txt`, and run `sh scripts/verify.sh p0` and
   the p2 and p3 tiers.

**Stop conditions:** if the thread wait starts changing process wait results
or the exit history, stop and split that change out; the two status spaces stay
separate.

## Unresolved questions

- Should `ThreadSpawn` gain a detached flag so an unjoined thread is released
  at exit instead of process end?  Not needed for this plan.
- Should `exec` end sibling threads rather than refuse?  That is a separate
  behaviour change on `may_exec`.
- Whether a thread's status should be visible in `ListThreads` before it is
  consumed; RFC 0049's snapshot can decide.
