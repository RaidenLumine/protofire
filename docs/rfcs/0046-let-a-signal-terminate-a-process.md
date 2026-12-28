# RFC 0046: Let a signal terminate a process and finish exits once

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Give `SIGKILL` (9, already a published constant in `abi/src/process.rs`) its
meaning: sending it to a process ends the process and all its threads with
the defined status `137`.  It cannot be caught or blocked, it does not depend
on the target's signal ring being empty, and it works whether the target is
running, sleeping, or parked.  Exit by syscall, exit by fault, and exit by
termination all go through one scheduler-owned finish path that releases the
process's descriptors, shared-memory attachments and address space, wakes
waiters, records the main thread's status and applies RFC 0044's reaping
rules.

No syscall number is added; `SendSignal` carries the call.

## Motivation

A process cannot be stopped from outside except by its own cooperation.  The
signal path in `kernel/src/process/signals.rs` and
`kernel/src/scheduler/core/wait.rs` only queues or delivers a record to the
target's ring, and a full ring answers `Busy`.  A spinning or parked child is
therefore beyond its parent's reach: a test's bounding watchdog is the only
way out, and in a shell a runaway command has no equivalent of a kill.  The
ABI already defines `SIGKILL` alongside `SIGUSR1`, so callers can name the
signal today and get nothing but an ordinary queued record.

The exit paths are also split across the caller's frame and the switch:
`end_current` in `kernel/src/scheduler/mod.rs` releases descriptors and then
calls `advance_with_status`, while the space handoff, shm detach, exit record
and slot retirement happen inside `Scheduler::schedule_on` in
`kernel/src/scheduler/core/switch.rs`.  A termination request targets a task
that may not be the current task on any CPU, so the work has to be callable
for a parked task by the scheduler rather than only from `end_current` on the
target's CPU.

## Current state

- `abi/src/process.rs` defines `SIGKILL = 9` and `is_valid_process_signal`
  accepts the whole range `1..=31`; `SendSignal`, `SetSignalMask`,
  `SigSuspend`, `SetSignalHandler` and `WaitSignal` are served in
  `kernel/src/process/signals.rs`.
- `Scheduler::send_signal_to` in `kernel/src/scheduler/core/wait.rs` finds the
  target's main thread, delivers to the installed handler when unblocked or
  queues into the eight-slot ring, and wakes blocked tasks.
- `Task` in `kernel/src/scheduler/task.rs` carries the signal ring, mask,
  suspend slot, per-signal handlers and delivery slot; no termination field
  exists.
- `end_current` in `kernel/src/scheduler/mod.rs` is the one exit entry for
  both `Exit` and the fault path in the same file; it calls
  `crate::syscall::release_owned(pid)` before the scheduler switch, outside
  the scheduler lock, because the descriptor table has its own lock.
- The fault path ends with `end_current(frame, FAULT_STATUS)`, where
  `FAULT_STATUS = 139`; a process killed for a fault therefore gets 139.
- The boot gate already requires the line `protofire: process 0 died from a
  fault` on the fault boot; no kill path exists for termination.
- `apps/shell/src/abi_sys.rs` mentions `SIGTERM` in a comment only; no
  in-tree program sends `SIGKILL` today.

## Design

### Semantics of `SIGKILL`

- `SendSignal(pid, SIGKILL, payload)` succeeds for any process that has a
  non-finished task with `pid`, and answers `NotFound` when the process is
  unknown or already finished.  The payload is ignored and no signal record is
  queued.
- On acceptance, **every** task of that process gets `termination =
  Some(PROCESS_TERMINATED_STATUS)`; the target need not have room in its
  ring, so a full ring or a handler install cannot resist it.
- If the target's task is `Sleeping`, it becomes `Runnable`; if it is
  `Blocked` or `Waiting`, the existing wake path makes it selectable.  The
  sending path already raises the inter-CPU line, which is what wakes a parked
  CPU; the same line is raised here.
- `PROCESS_TERMINATED_STATUS = 137` is a new `abi::process` constant, matching
  the conventional `128 + SIGKILL`; it is distinct from 0 (a normal exit) and
  from `FAULT_STATUS = 139`.  Only the main thread's exit records this status
  for `WaitProcessOf`; a sibling thread's termination does not answer as a
  second process exit.
- `SetSignalHandler(signal = 9, ...)` and `SetSignalMask`/`SigSuspend` with
  bit 9 set answer `InvalidArgument`: the signal is neither catchable nor
  blockable.  `SIGNAL_KNOWN_MASK` is defined in `kernel/src/process/mod.rs`
  and imported by `kernel/src/process/signals.rs`; bit 9 is in that mask
  today, so both the mask constant and the handler check have to refuse the
  signal.
- The existing sender-authority rule (any sender pid may target any pid, as
  long as the call's flags validate) is inherited unchanged.  Restricting
  termination to a parent or a privileged uid needs the identity model of RFC
  0050 and is not invented here.

### Honoring the request: one finish path

Termination is a property of the task, checked when the scheduler is about to
install a task on a CPU; a task carrying it never resumes user code.

The finish work is extracted from `end_current` and `schedule_on` into one
scheduler operation that, for a task index and a status:

1. marks the task `Finished` with the status (main thread only for the exit
   history and the waitable status);
2. applies the last-thread rule: if a sibling survives, the process's space
   stays with the sibling; if this was the last thread, shm attachments are
   detached and the space is released after the switch, as
   `schedule_on` already does;
3. records the exit, wakes waiters and raises the inter-CPU line;
4. applies RFC 0044's child and orphan release rules;
5. leaves the slot reusable under the existing condition once its
   `status_reported` is set or its parent is gone.

**Descriptor release stays outside the scheduler lock.**  `release_owned`
takes the registry lock, and the boot's lock order is scheduler-then-registry
nowhere; `end_current` deliberately calls it before taking the scheduler's
lock.  A terminated task that is not currently running on a CPU is made
runnable with the termination flag; the CPU that selects it runs the exit
sequence before installing any user context, which gives the same ordering:
release descriptors, wake the pipe readers those descriptors carried (a
writer's death must end a reader's wait), then switch away.  The
implementation may do this by having selection answer that the chosen task
must finish, with the caller driving `end_current`-equivalent work on that
CPU; what is fixed here is that no scheduler-locked path ever takes the
registry lock.

Termination is not instantaneous for a target spinning in ring 3: it is seen
when that CPU next re-enters the scheduler, on the next tick or interrupt.
The tick is the bound; the system case asserts the parent's bounded wait ends,
not a wall-clock latency.

### One exit path, three causes

`Exit`, fault death and termination all call the same finish operation.  The
current split (descriptors in `end_current`, space/shm/status in
`schedule_on`) moves into it; the fault line (`died from a fault`, status
139) and the normal `Exit` keep their exact text and statuses, and the gate
lines that require them stay unchanged.

### Resource ownership audit

The same change audits every per-pid resource against the rule "descriptor
owned, or released by the finish path", recording any exception it finds:

- descriptors (`release_owned`): pipe ends, timer, epoll, mq, signalfd,
  eventfd; `kernel/src/process/timer.rs` and `kernel/src/process/epoll.rs`
  attach their objects as descriptors owned by the pid;
- shared-memory attachments: `AddressSpace::detach_logical_attachments` runs
  from `kernel/src/scheduler/core/switch.rs` at the last thread's exit, and
  `kernel/src/shm/` drops the region's attach count from there;
- address space: released on the last thread's switch;
- service handles: descriptors owned by the pid (`attach_service` in
  `kernel/src/process/service.rs`); the service table itself is boot-installed
  and frozen (`kernel/src/service/mod.rs`, `kernel/src/service/table.rs`) and
  has no per-process entries to clear;
- diagnostic quiet bits: a static pid-bitmask `DIAGNOSTIC_QUIET` in
  `kernel/src/scheduler/mod.rs` (pids below 64, larger refused), not keyed to
  a task slot and not cleared on exit; it is safe today only because pids are
  never reused, so the finish path should clear the bit or the audit must
  record that invariant;
- signal ring, delivery slot and handlers: task-owned fields on `Task`,
  initialised by every constructor for a new task.

## Alternatives

**Add a `TerminateProcess` syscall instead.**  `SIGKILL` is already in the
published ABI and `SendSignal` already accepts it; a second call would leave
the constant lying.  Completing the existing surface is smaller.

**Make `SIGKILL` queue a record like other signals.**  That is what it does
today and it cannot stop a process that does not wait, which is the reason for
this RFC.

**Default actions for every signal (`SIGTERM`, `SIGSTOP`, `SIGCONT`).**  Each
has semantics beyond termination (graceful stop/continue state) and needs its
own design.  This RFC defines only the one signal whose action is "end it
now"; the others can follow the same termination hook later.

**Kill by process group or session.**  No process groups exist in this ABI.
A parent killing its own child by pid is enough and is what the tests need.

## Drawbacks

- A target's user code can run one more tick slice before the CPU sees the
  flag; callers must wait for the process to end, not assume the send stopped
  it synchronously.
- Killing a process that is in the middle of a syscall does not roll back
  partial effects; it is finished at its next scheduler entry, like a fault.
- 137 becomes an observable constant that a parent cannot distinguish from a
  program that happened to call `Exit(137)`.  The tree has no status
  namespacing; the convention is documented and consistent with POSIX's
  status byte only in spirit, not by a record field.
- `SendSignal(SIGKILL)` inherits the any-pid authorization of the signal
  family, which is weaker than a process may expect.

## Compatibility and migration

- `SIGKILL` stops being an ordinary signal: an existing program that installed
  a handler or blocked it now gets `InvalidArgument`.  No in-tree program
  does; the change also updates the comments in `abi/src/process.rs` and
  `docs/fmts/syscall-abi.md`.
- Signal and exit gate lines stay the same; `docs/status.md` gains the
  termination status and the finish-path ownership rule.
- If termination lands before RFC 0047, it is wired through the existing
  family branch; RFC 0047 then moves its decoding to the table like every
  other call.

## How this is proven

Host tests in `kernel/src/scheduler/tests.rs`:

- a terminated runnable task is finished instead of installed;
- a terminated sleeping task becomes runnable and finishes;
- a parked signal or process waiter that is terminated ends with the status;
- termination marks all threads of the process and records the status only
  for the main thread;
- one thread's termination does not end the process's space while a sibling
  survives, and the last surviving thread releases it;
- the existing `Exit` and fault tests still get their statuses (139 included)
  through the unified path.

Ring-3 system tests in `apps/systest/src/main.rs` (quick suite):

- `signal-terminates`: child announces readiness on a pipe, then sleeps; the
  parent sends `SIGKILL`, `WaitProcessOf` answers `PROCESS_TERMINATED_STATUS`,
  a second wait is `NotFound`, and a send to the dead pid is `NotFound`;
- the child also asserts before sleeping that `SetSignalHandler(SIGKILL)` and
  a mask containing bit 9 both answer `InvalidArgument`, and that seven
  queued ordinary signals do not block the kill;
- `kill-releases-a-writer`: a pipe's write end is held only by a sleeping
  child; after the parent kills it, reading the pipe returns zero (EOF),
  proving descriptor release runs on the termination path.

The expectations are listed in `tools/xtask/src/gate/expected.rs`, and the
quick suite runs on all four images in p2.  The existing boot gate's fault
lines are re-run unchanged.

## Execution plan

1. **Constants and refusals.**  Add `PROCESS_TERMINATED_STATUS` to
   `abi/src/process.rs` with its test; make handler install and mask
   validation refuse `SIGKILL` in `kernel/src/process/signals.rs`; update the
   ABI error notes in `docs/fmts/syscall-abi.md`.
2. **Termination field and send path.**  Add the termination slot to `Task`
   and set it in `send_signal_to` for `SIGKILL`; make sleeping/blocked targets
   selectable and raise the inter-CPU line.  Done when host tests observe a
   marked task and the scheduler refuses to run its user context.
3. **Unify the finish path.**  Extract the finish operation from `end_current`
   in `kernel/src/scheduler/mod.rs` and `schedule_on` in
   `kernel/src/scheduler/core/switch.rs`; route `Exit`, fault death and
   termination through it; keep descriptor release outside the scheduler lock
   and integrate RFC 0044's release rules.  Done when the existing exit/fault
   tests and the new termination tests pass.
4. **Audit.**  Walk the per-pid resource list above; fix any resource that is
   neither descriptor-owned nor released in the finish path; record the result
   in `docs/status.md`.  Done when the audit table in the change names every
   per-pid table with its owner.
5. **System cases and floor.**  Add the two named cases, update
   `tools/xtask/src/gate/expected.rs`, update
   `scripts/crate-tests-baseline.txt`, and run `sh scripts/verify.sh p0` and
   the p2 boot tier on all four images.

**Stop conditions:** if the finish refactor would change any existing `Exit`
or fault status or line, stop and split the refactor from termination rather
than adjusting the existing assertions.

## Unresolved questions

- Sender authorization for forced termination: this plan matches signals;
  restricting it should arrive with RFC 0050.
- Default termination for `SIGTERM`, and stop/continue for `SIGSTOP`/`SIGCONT`,
  are deliberately out of scope.
- Whether a killed process's status should be distinguishable in the exit
  history from `Exit(137)`; this plan keeps one status word.
