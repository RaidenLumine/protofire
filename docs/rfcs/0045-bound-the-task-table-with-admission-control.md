# RFC 0045: Bound the task table with admission control

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Give the scheduler one explicit cap on task slots, `MAX_TASKS = 64`, counting
processes and threads together and including zombies until they are released.
`fork`, `spawn` and `ThreadSpawn` check for room **before** allocating an
address space, building an image or taking a pid, and answer `OutOfMemory`
when the table is full without consuming a pid or leaking what they built.  A
released slot (`status_reported` plus no space) returns the capacity.

Depends on RFC 0044 for orphan reaping and RFC 0048 for thread slot reclaim;
without those, unwaited zombies and joined-less threads hold slots and the cap
would arrive earlier than a program's own accounting predicts.

## Motivation

`Scheduler.tasks` is a plain `Vec<Task>` in
`kernel/src/scheduler/core/mod.rs` and nothing bounds its length.  A fork loop
grows the kernel heap until an allocation fails somewhere unrelated, and the
failure is not a value a program can handle.  The tree already treats bounded
kernel resources as a rule: the descriptor table is capped, the signal ring is
eight entries and answers `Busy`, and the frame pool reports `OutOfMemory`:
the task table is the exception.

The refusal also has to happen before side effects.  `fork_current` in
`kernel/src/scheduler/core/life.rs` copies an address space before the child
exists; `spawn_process` in `kernel/src/scheduler/mod.rs` builds and loads an
image before taking the scheduler lock; `spawn_thread` in `life.rs` takes a
fresh tid before admitting the task.  A refusal that happens inside
`admit_task` after those steps would drop a whole address space, load a file
for nothing, or burn an id on a call that failed.

## Current state

- `Scheduler::admit_task` replaces a fully reaped slot (finished, status
  reported, no space and not currently claimed by a CPU) or pushes; it has no
  capacity test and returns nothing.
- `Scheduler::fork_current` in `kernel/src/scheduler/core/life.rs` returns
  `Option<(usize, u32)>` (the child slot and pid); the public
  `scheduler::fork_current` wrapper in `kernel/src/scheduler/mod.rs` answers
  `Option<u32>`, and the `Fork` handler in `kernel/src/process/lifecycle.rs`
  maps `None` to `OutOfMemory`.  Its failures are machine and allocation
  failures, not a table limit.
- `Scheduler::spawn_from_file` in `kernel/src/scheduler/core/life.rs` returns
  `Result<u32, abi::Error>` and consumes the image built by `spawn_process` in
  `kernel/src/scheduler/mod.rs`; `Scheduler::spawn_thread` in that same
  `life.rs` returns `Option<u32>`.  The spawn handler maps the error through,
  the thread handler maps `None` to `OutOfMemory`.
- `kernel/src/programs.rs` adds the boot's first tasks through `Scheduler::add`.
- The load program in `apps/load/src/main.rs` runs at most eight workers
  (`MAX_WORKERS`) per case on four CPUs; the boot tree's peak is well below
  the proposed cap, but the exact measured peak belongs in the change that
  sets the number.
- `abi/src/error.rs` has `OutOfMemory`; there is no dedicated
  resource-exhausted variant.

## Design

### The cap

- `MAX_TASKS = 64` is a scheduler constant, not an ABI constant; a program
  does not need to read it, and a system test discovers the limit by asking
  until the refusal.
- Capacity is a slot, not a live process: a finished task waiting for its
  parent to consume the status still occupies a slot, which is what makes a
  wait the way capacity comes back.  `admit_task` already considers a slot
  reusable when `Finished && status_reported && space.is_none()` and no CPU
  holds it (`!running.contains(&Some(index))`); the cap is
  `tasks.len() < MAX_TASKS || reusable_slot_exists`.
- A per-uid quota is **not** in this plan.  Every process runs as the only
  user today; the second identity arrives in RFC 0050, and a quota with one
  possible uid is a constant.  It can be added then without changing the
  refusal code.

### Admission points

- Add a scheduler query answering whether room exists now (`has_room`) that
  checks the reusable-slot condition.
- `fork_current`: check before `fork_from` copies the parent's space and
  before the pid is allocated.  A failed check leaves no child and no copied
  pages.
- `spawn_process`: check before `build_image_space` reads and maps the file;
  re-check inside `spawn_from_file` under the lock because another CPU can
  take the last slot in between.  If the second check fails, release the
  already-built space with the existing release contract and return
  `OutOfMemory` without consuming a pid.
- `spawn_thread`: check before taking the tid and before constructing the
  task; the existing `None` mapping to `OutOfMemory` stays.
- `admit_task` becomes fallible for callers that can refuse.  The boot's own
  `Scheduler::add` calls stay infallible where the caller is the boot and the
  count is known to be far below the cap; the implementation keeps an
  assertion there so a boot that outgrows the cap fails loudly rather than
  truncating.

### Failure contract

The refusal is `OutOfMemory`, the same code `ThreadSpawn` already uses when
its pool cannot hold the thread, and the same code a failed space allocation
returns.  A new error variant is rejected below.  The refusal must not:

- consume a pid or tid (`next_pid` stays where it was);
- leave a built space or image mapped;
- leave a task slot in the table.

## Alternatives

**Rely on allocation failure.**  Rejected: the kernel's allocator failure is
not a result a ring-3 program can receive reliably, the scheduler's scans and
the task vector are already O(tasks), and there is no deterministic way to
test an allocation failure from a boot.

**Add a `TooManyTasks` error code.**  Rejected for this change: it grows the
ABI's error set for a state `OutOfMemory` already describes, and existing
callers already treat `OutOfMemory` as "the kernel cannot take more of this".
If the project later wants programs to distinguish retry-after-wait from
genuine memory pressure, that is an ABI change with its own compatibility
argument.

**Per-process tree budget (limit children of one parent).**  Deferred: a fork
bomb is bounded by the global cap already, and a tree budget needs the child
accounting RFC 0044 introduces only for wait ownership.  A tree cap can be
added on top without changing this refusal.

## Drawbacks

- The constant must be chosen with headroom for the largest boot workload.
  Sixty-four is chosen against a peak in the single digits; the implementing
  change measures the load boot and records the peak beside the constant.
- A legitimate program with more than 64 concurrent tasks is refused.  The
  tree has no workloads at that scale and no configurable `rlimit`; a
  configurable soft cap would be a separate ABI plan.
- `OutOfMemory` conflates "the table is full" with "the allocator said no".
  Programs that retry forever on either would spin; the wait contract in RFC
  0044 gives them a clean way to make room.

## Compatibility and migration

No new syscall and no record change.  `docs/status.md` states the cap and that
a task slot includes zombies and threads.  `docs/fmts/syscall-abi.md`'s error
notes for `Fork`, `SpawnProcess` and `ThreadSpawn` gain "the task table is
full" as a meaning of `OutOfMemory`.  `kernel/src/programs.rs`'s boot add path
and every `Scheduler::add` in tests keep compiling through the infallible
entry; only runtime creation goes through the fallible route.

## How this is proven

Host tests in `kernel/src/scheduler/tests.rs`:

- fill the table to `MAX_TASKS - 1`, admit one, then refuse the next;
- a reusable slot (finished, reported, no space) accepts an admission at the
  cap without growing the vector;
- an unreported zombie holds its slot and keeps the table full until reported;
- the planning query answers "no room" exactly when admission would push past
  the cap.

Ring-3 system tests in `apps/systest/src/main.rs` (full suite, because the
case reaches the cap and leaves many slots to reclaim):

- `process-table-limit`: fork children until the call returns `OutOfMemory`;
  assert the failure happened within a bounded number of attempts, wait for
  every child, then fork one more and assert it succeeds, proving refusal,
  boundedness, and that waiting returns capacity;
- the spawn refusal path leaves `next_pid` unmoved: a later successful spawn's
  pid is the one the counter would have given next without a gap consumed by
  the refused calls (asserted through the pid sequence of two successful
  spawns around the refusals).

The system-test expectations are in `tools/xtask/src/gate/expected.rs`.  The
full suite runs in p3 on x86_64; `scripts/verify.sh p3` is the gate.  A
mutation check is part of the change: removing the early check in
`spawn_process` must fail the leaked-space assertion in a host test or be
caught by the system case, and if it is neither, the test is not good enough.

## Execution plan

1. **Cap and query.**  Add `MAX_TASKS` and the capacity query in
   `kernel/src/scheduler/core/mod.rs`; assert in the infallible boot `add`.
   Done when the host tests for filling, reusing and refusing pass.
2. **Admission in the three creators.**  Add the early checks and the
   authoritative re-check to `fork_current` in `life.rs`, `spawn_process` and
   `spawn_from_file` in `kernel/src/scheduler/mod.rs`, and `spawn_thread` in
   `life.rs`; release a built image on the losing race.  Done when the refusal
   leaves no space, no task and no consumed pid, proven by host tests where
   possible and the system case otherwise.
3. **System case.**  Add `process-table-limit` to the full list, with its
   hands-free cleanup path so a failure does not leave the boot with a full
   table and a stalled case.  Done when the full suite passes on x86_64.
4. **Documents and floor.**  Update `docs/status.md`, the error notes in
   `docs/fmts/syscall-abi.md`, record the measured boot peak beside the
   constant, update `scripts/crate-tests-baseline.txt`, and run
   `sh scripts/verify.sh p0` and the p3 check that runs the full suite.

**Stop conditions:** if measuring the load boot shows a peak anywhere near 64,
pick a larger constant before landing rather than moving the workload; the cap
is not a scoring target.

## Unresolved questions

- The measured peaks at the cap's introduction are 6 tasks for the normal
  x86_64 boot and 7 for the four-CPU load boot; 64 is kept with headroom
  rather than set to the peak.  Whether a later workload needs a different
  value is the constant's own review, not a change to the contract.
- Whether the cap should be visible through `SystemInfo`; that belongs with
  RFC 0049's query work if it is wanted at all.
- Per-uid admission once RFC 0050 makes more than one identity possible.
