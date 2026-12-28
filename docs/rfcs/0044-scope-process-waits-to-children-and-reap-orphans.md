# RFC 0044: Scope process waits to children and reap orphans

- **Status:** Draft
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Make `WaitProcess` and `WaitProcessOf` answer only about the caller's own
children, order the anonymous wait by exit order, and have both consume the
status they return.  A process whose parent is no longer running has its zombie
released when it exits, and a parent's unreported zombie children are released
when the parent's last thread exits instead of occupying a task slot for ever.
No syscall number or record layout changes.

This is the first plan in the process series and the base the others build on:
RFC 0046's termination path and RFC 0048's thread reclaim both call the same
reaping rules defined here.

## Motivation

Today a process can take another process's exit status, and a status nobody
waits for keeps a task slot for ever.

- `Scheduler::first_exited` in `kernel/src/scheduler/core/mod.rs` scans the task
  vector for the first finished task with `status.is_some()` and
  `!status_reported`, ignoring who its parent is.
- `Scheduler::consume_exit_status` in `kernel/src/scheduler/core/wait.rs`
  matches a task by pid and main-thread identity (`tid == pid`) and never checks
  `task.parent`.
- The handler for `WaitProcess` in `kernel/src/process/lifecycle.rs` calls
  `first_exit_status()` and only asks `has_other_unfinished()` before parking,
  which is a question about every task in the machine.
- A finished task keeps its slot until `status_reported` is set, because
  `admit_task` in `kernel/src/scheduler/core/mod.rs` reuses a slot only when
  `state == Finished && status_reported && space.is_none()`.  A parent that
  exits without waiting leaves its children's zombies unreachable: no process
  can ever set their `status_reported`, so their slots are never reused.
- `apps/init/src/main.rs` only ever calls `sys_wait_process_of` on its own
  children, and `user_abi/src/lib.rs` exposes no wrapper for the anonymous
  `WaitProcess`, so the scoped rule matches the one user that exists.

The boot's own diagnostics read `exit_history`, not the zombie slots, so
releasing a zombie slot does not change any `exit statuses` line.

## Current state

- `kernel/src/scheduler/task.rs` stores `parent`, set by `Task::identify` and
  inherited by `fork` and `ThreadSpawn`; `Task::parent` exposes it.
- `kernel/src/scheduler/core/mod.rs` owns `tasks`, `first_exited`,
  `admit_task`, `begin_exit`, and `exit_status`.
- `kernel/src/scheduler/core/wait.rs` owns `block_unless_exit`,
  `block_unless_pid`, and `consume_exit_status`, and its module comment already
  says the named wait answers about a process the caller meant.
- `kernel/src/scheduler/core/switch.rs` sets `task.status = status` for every
  exiting task and records an exit in `exit_history` only for the main thread.
- `kernel/src/scheduler/mod.rs` exposes `first_exit_status`,
  `has_other_unfinished`, and the wrapper calls the handlers use.
- The existing host tests that pin today's behaviour live in
  `kernel/src/scheduler/tests.rs`: `a_wait_whose_exit_already_happened_answers_it_without_parking`,
  `a_pid_keyed_wait_answers_about_the_process_it_names`,
  `a_pid_keyed_wait_refuses_a_process_that_does_not_exist`,
  `a_pid_keyed_wait_parks_until_the_process_ends`,
  `a_process_finishing_wakes_what_waited_on_it`,
  `a_zombie_without_a_wait_keeps_its_slot`, and
  `an_exit_status_is_reported_once`.  They must be rewritten, not deleted: the
  new rule gives each one a parent and a second process to be refused.

## Design

### Who may wait

A wait is a question by a process `P` about its children: main-thread tasks
(`tid == pid`) whose `parent == P`.  The caller is the pid the dispatcher
already extracts in `kernel/src/process/mod.rs`; a caller with no pid gets
`NotImplemented`, as every other process call answers.

- `WaitProcess` returns the status of the unreported child that exited first.
  A monotonic exit order is recorded on the task when the main thread's status
  is stored, so "first" means first to exit, not whichever slot comes first in
  the vector.  Both the anonymous and the named wait set
  `status_reported = true`; the anonymous wait no longer leaves a zombie.
- `WaitProcessOf(pid)` accepts `pid` only when that task is a main-thread child
  of the caller.  An unknown pid and a known non-child both answer `NotFound`;
  the code is the same on purpose, because telling a caller "that pid exists,
  but it is not yours" is a fact about another process's table.
- `WaitProcess` with no unreported child and no living child answers
  `NotFound`.  With a living child it parks, and the existing exit wake resumes
  it for a retry; the park decision is "does the caller have a living child",
  not "does the machine have an unfinished task".

### When a zombie is released

A process is alive while any task with its pid is not `Finished`; this covers
the case where the main thread has exited and a sibling thread still runs.
Three rules replace the current permanence:

1. When a main thread finishes and its parent process is not alive, its status
   is marked reported immediately: no process can ever wait for it, so the
   zombie is released at once.  `exit_history` still records the exit.
2. When a process's last thread exits (`begin_exit` answers `true`), every
   unreported finished main-thread child of that pid is marked reported, and
   every living child has `parent` set to `BOOT_PROCESS` (`0`), the value the
   boot's own first programs already carry.
3. A task with `parent == 0` is never waitable; rule 1 releases its zombie at
   exit because no process with pid `0` is alive.

There is no reaper task: this tree's boot programs do not run a wait loop, and
a child that no one can wait for needs its slot back rather than a new parent.

### Interaction with threads and the table

- A thread wait is not a process wait; `consume_exit_status` keeps matching
  only `tid == pid`, so a spawned thread's exit never answers for the process.
- Releasing a zombie means setting `status_reported`, which together with the
  existing space condition makes the slot reusable in `admit_task`.  The table
  cap in RFC 0045 counts slots, so this RFC is what makes waiting a reliable
  way to get capacity back.

## Alternatives

**Keep `WaitProcess` global.**  It is a status theft bug, and a supervisor
waiting for any child would get a stranger's status.  The tree's own comment
admits the old form existed only because the boot had one process tree.

**Reparent orphans to an init-style reaper.**  POSIX does this because a
long-lived init runs a wait loop.  This tree has no such loop, and a reaper
that never waits only moves the leak.  Auto-reaping a task no one can wait for
is smaller and bounded; a future reaper can be added by changing rule 3 alone.

**Add `WNOHANG` or a timeout to the wait.**  Useful and separable.  This RFC
only repairs what the existing calls mean; flags and timeouts would be their
own ABI change with their own cases.

**Introduce `WaitChild` and leave the old calls alone.**  That would leave two
waits with contradictory ownership rules in one ABI.  The existing calls are
not frozen before 1.0 and the tree's own programs already use the named form
correctly.

## Drawbacks

- `WaitProcess` now reaps and is child-scoped: any host test or program that
  used it to observe an unrelated exit changes.  In-tree only tests use it, and
  `init` uses the named wait.
- An orphan's `parent` becomes `0` in listings.  Ancestor history is lost from
  the task table; the boot's exit history still names the pid and status.
- Rewriting the existing scheduler tests is mechanical but touches many of
  them, because the old fixtures never gave a waiter and a child a shared
  parent.

## Compatibility and migration

No syscall number, argument or record changes.  `docs/status.md`'s process
model section must state the child-scoped rule and the orphan release, and the
comments on `first_exit_status` and `consume_exit_status` that describe the
global form are part of the change.  A half-landed change would either scope
the query or the release without the other; both must move together because a
scoped wait with unreaped orphans just leaks more slowly.

## How this is proven

Host tests in `kernel/src/scheduler/tests.rs`:

- a finished child of another process is not returned by `WaitProcess` or
  `WaitProcessOf`;
- `WaitProcess` answers children in exit order, and a second wait on the same
  child is `NotFound`;
- an anonymous wait marks the zombie reported and frees its slot for reuse;
- a process with no living and no unreported children answers `NotFound`
  instead of parking;
- a parent's exit releases an unreported zombie child and detaches a living
  one to `parent == 0`;
- an orphan's exit is auto-reaped, while a child with a living parent keeps
  its zombie until waited;
- a wait from one thread of a process sees the process's children.

System tests in `apps/systest/src/main.rs`, listed in
`tools/xtask/src/gate/expected.rs`:

- `wait-scope`: a child waits on its own grandchild; the parent's attempt to
  wait on the grandchild is `NotFound`; an unrelated child's exit is not
  returned;
- `wait-order`: two children exit in a handshake-defined order and the
  anonymous wait returns their statuses in that order;
- `orphan-reap`: a child forks a grandchild and exits; once the child is
  waited, the grandchild's finish is released without any process waiting for
  it, visible as its disappearance from the listing;
- the quick suite still fits its p2 budget on all four images.

The p0 gate carries the new host tests through `scripts/verify.sh p0`, and
`scripts/crate-tests-baseline.txt` is updated in the same change.

## Execution plan

1. **Scheduler queries.**  Add exit order and child/process-alive helpers in
   `kernel/src/scheduler/core/mod.rs` and `wait.rs`; rewrite the two wait
   queries and `consume_exit_status`; make `WaitProcess` reap.  Done when the
   rewritten and new host tests pass in `cargo test -p kernel`.
2. **Release rules.**  Implement rules 1-3 in the exit path
   (`kernel/src/scheduler/core/switch.rs` and `mod.rs`).  Done when the
   orphan and zombie tests pass, including slot reuse through `admit_task`.
3. **Handler.**  Update `kernel/src/process/lifecycle.rs` so the caller's pid
   scopes the query and the park condition asks about living children; remove
   the global `first_exit_status` path if nothing else calls it.  Done when the
   handler no longer reads a machine-wide exit.
4. **System cases.**  Add the three named cases with pipe or shared-memory
   handshakes (no sleeps used as ordering), update the expectations in
   `tools/xtask/src/gate/expected.rs`, and run `xtask system-test --suite
   quick` on x86_64, aarch64, riscv64 and riscv64-aia.  Done when all four
   report the new cases passing.
5. **Documents and floor.**  Update `docs/status.md`, re-record
   `scripts/crate-tests-baseline.txt`, and run `sh scripts/verify.sh p0` and
   the p2 boot tier.  Done when both pass without an expected-line regression.

**Stop conditions:** if any existing boot program other than tests turns out to
depend on a global wait, stop and record it in this RFC before changing it; do
not add an exception path that keeps the global form alive for one caller.

## Unresolved questions

- Should the boot's first program be a reaper rather than rule 3 auto-reaping
  orphans?  The current answer is no until a program exists that runs a wait
  loop; revisiting means changing one rule, not the call shapes.
- Should an ancestor other than the parent be allowed a status query?  Not in
  this plan; the parent-only rule is what makes ownership obvious.
