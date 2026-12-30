# RFC 0052: Make signals process-scoped and authorize the sender

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-29
- **Supersedes:** none

## Summary

Signals belong to a process, not to a task slot, and a program may signal
only itself, a process with the same uid, or a process when the sender is
root.  The process owns one signal ring, one handler table, one delivery
slot and a bounded stack of displaced contexts; every thread reaches that
state through its pid.  Delivery redirects the target at its next entry
to user mode, never overwrites a context that is already displaced, and
turns a handled signal into a wake that ends a blocked, waiting or
sleeping state.

This RFC records the policy that the identity work of RFC 0050 implies
and the state model the current per-task fields could not express.  The
address validation and the first uid check are already in the tree; the
state model and delivery rules below are the remaining contract.

## Motivation

RFC 0018 put the signal ring on the process by filing it in the task
whose `tid == pid`, the main thread.  `WaitSignal`, the signalfd path
and `SetSignalHandler` in `kernel/src/scheduler/core/wait.rs` still read
or write the calling task's own fields, so a spawned thread sees an empty
ring and installs a handler the sender never consults.  A signal sent to
a process whose main thread already exited reaches a finished task, and
a second thread cannot receive anything addressed to the process.

The delivery path has three independent defects.  A handler revoked
between the send and the next tick is still treated as delivered: the
kernel overwrites argument registers and then finds no handler, so the
program resumes with corrupted registers and the signal is lost.  A
second signal delivered while one handler is still on the stack
overwrites the single `delivery_saved` context, so the outer `SigReturn`
has nothing to restore.  `SigSuspend` sets its saved mask and re-enters
the call after a direct handler returns, so it rebuilds the temporary
mask and parks again instead of returning.

Sending has no authorization at all: any ring-3 process can send
`SIGKILL` or a payload to any pid.  The uid rule now in
`Scheduler::send_signal_to` closes the direct cross-user case, and this
RFC sets the complete rule, including the MAC hook and the process-level
target lookup.

## Current state

- `kernel/src/scheduler/task.rs` stores `signals`, `signal_handlers`,
  `delivery`, `delivery_saved` and `suspend_restore` on each `Task`.
- `kernel/src/scheduler/core/wait.rs` sends to the task with
  `tid == pid`, queues a handled signal into `delivery`, wakes only
  `State::Blocked`, and holds `sigsuspend_current` and its single saved
  mask.
- `kernel/src/process/signals.rs` validates signal numbers, masks and
  flags, and now rejects handler and resume addresses outside the user
  window and refuses to set a signal mask bit for `SIGKILL`.
- `kernel/src/scheduler/core/switch.rs::deliver_pending` takes the one
  delivery, writes the frame and saves the displaced context.
- `security/src/mac/check.rs` has `check_process` with
  `MAC_PERM_SIGNAL`; no signal path calls it yet.
- `apps/systest/src/main.rs` covers killing a child, a full ring and the
  basic handler delivery; none of the cases above has a test.

## Design

### Ownership

Add a `ProcessSignals` record owned by the scheduler and looked up by
pid.  It holds the pending ring, the handler table, the delivery slot,
the displaced-context stack and the saved `SigSuspend` mask.  A `Task`
keeps only its pid and tid; every signal call resolves the record from
`current_pid` or from the target pid.  A thread that exits leaves the
record alive while any sibling is unfinished; the last thread releases
it.

`SetSignalHandler`, `WaitSignal`, signalfd and `SigSuspend` operate on
the record for the calling process, so a handler installed by one thread
is visible to a sender targeting the process and to every waiting
thread.  A `fork` starts an empty handler table and delivery state;
the blocked mask is inherited as POSIX requires.  A spawned thread shares
the parent's record.

### Authorization

`send_signal_to` first finds the target process; a pid with no unfinished
task is `NotFound`.  It then allows the send only when one of these
holds:

- the sender pid has no task (the kernel's own path and host tests);
- the sender task's uid is `ROOT_USER_ID`;
- the sender task's uid equals the target process's uid.

When the MAC policy is enabled, the caller's label is the subject, the
target's label is the target, and `mac::check_process` is asked with
`MAC_PERM_SIGNAL` before the delivery is queued or the termination is
requested.  Refusal is `PermissionDenied`; the caller must not learn
whether a differently-owned pid exists beyond the `NotFound` that a
missing process already gives.  `SIGKILL` uses the same check and
bypasses only masking and the handler table, not authorization.

### Delivery

- Resolve the handler before writing any frame register.  If the signal
  is blocked, has no handler, or the delivery stack is full, leave it in
  the ring instead of consuming it.
- Each delivery pushes the displaced context onto a bounded stack
  instead of overwriting the one `delivery_saved`.  The stack depth is a
  fixed small constant (start with eight); `SigReturn` pops one context
  and fails only when the stack is empty.  The stack belongs to the
  process record so nested handlers from different threads stay paired.
- A signal with a handler wakes any non-finished target task that is
  `Blocked`, `Waiting` or `Sleeping`: set it `Runnable`, clear its wait
  reason and send the inter-CPU line.  A task already `Runnable` is left
  alone.  A futex waiter awoken this way retries and returns its normal
  race answer; the signal handler runs at the next user-mode boundary.
- When a signal is delivered to a task parked in `SigSuspend`, record
  that the call was interrupted.  `SigReturn` restores the caller's
  original mask and makes the interrupted `SigSuspend` return its
  interrupted answer instead of re-entering the park.  A direct handler
  must not consume the saved mask permanently.
- `SIGKILL` remains a termination request on every task of the target
  process: it ignores mask and handler, wakes all wait states, and stops
  every CPU from returning to the target's user context.  It does not
  interact with the delivery stack.

### Address checks

Already implemented and kept: `InstallExceptionHandler` accepts zero or
an address in the user window; `SetSignalHandler` with action 1 requires
a non-zero handler in the user window; `ReturnFromException`, `SigReturn`
and the signal record destination are checked against the caller's user
window before any frame change.

## Alternatives

- **Keep per-task signal state and route every sibling call to the main
  task.**  This is smaller, but a main thread that exits makes the
  record unreachable while siblings live, and every call needs a search
  for the main task.  A process record removes that special case.
- **Disallow signals on multithreaded processes.**  It would avoid the
  shared-state work, but it contradicts RFC 0018 and would make a
  program unable to interrupt its own worker.
- **Let any process signal any uid, treating the machine as single-user.**
  RFC 0050 introduced real uids and the mode-bit boundary; leaving
  cross-uid kill open makes that boundary cosmetic.
- **Queue every signal and deliver only at explicit waits.**  Simpler,
  but a signal handler would not interrupt a blocking sleep or futex
  wait and would not meet the existing "handled signal does not wait for
  a wait" reading in `send_signal_to`.

## Drawbacks

The scheduler grows a process record beside the task table, and the
lookup is by pid rather than by task index.  The displacement stack costs
a fixed amount per process even when no handler nests.  MAC checks add a
policy-dependent answer to a call that previously had none; a policy
that denies `MAC_PERM_SIGNAL` will refuse sends that the uid rule alone
would allow.

## Compatibility and migration

No ABI numbers change and no message format changes.  Programs that
relied on any process being signalable will see `PermissionDenied` for a
different uid.  A handler installed from a non-main thread becomes
effective for the whole process, which is the documented behaviour this
RFC fixes.  Tests and boot logs that count per-task signal lines should
name the process-level record instead.

## How this is proven

- Host scheduler tests for: a signal sent to a process reaches a spawned
  thread's wait; handlers are visible across threads; a full delivery
  stack leaves the signal queued; a revoked handler does not touch the
  frame; nested handlers restore both contexts; `SigSuspend` returns
  after its handler; a handled signal wakes `Waiting` and `Sleeping`.
- `apps/systest` cases for: cross-uid signalling denied, root to uid 1000
  allowed, self-signal allowed, handler address outside the window
  refused, nested handlers both running, `SIGKILL` still terminates all
  threads.
- Existing signal, kill and thread system tests remain green in the
  quick and full suites.

## Unresolved questions

- Whether the MAC process check should deny when the policy is disabled.
  The current tree disables enforcement by default; the uid rule is the
  floor and the MAC hook is additive.
- Whether a failed nested delivery should report `Busy` or keep the
  signal queued silently.  The design keeps it queued; a caller-visible
  distinction can be added if a program needs it.
- The exact interrupted error word for `SigSuspend` follows the existing
  ABI error encoding; the implementer should use the existing error
  value rather than adding a new syscall return shape.
