# RFC 0049: Make process state and wait reasons queryable

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Two changes make a process's state observable without sleeping and guessing.
First, `ListProcesses` lists one record per process (its main thread) with a
correct thread id, leaving threads to `ListThreads`; today every thread is
reported as a duplicate process with the main pid written into the thread id.
Second, a new call `QueryProcess(pid, record, length)` (next free number, 209)
answers a fixed-size detail record for one pid: state, wait reason and
detail, thread count, parent, uid/gid, status and reported bit, last CPU, and
the process name.  The wait reason is recorded when the scheduler parks a
task, so a system test can assert a child is parked in a given wait rather
than sampling at a chosen moment.

Depends on RFC 0047 for the dispatch entry and decoder, and RFC 0048 for the
thread semantics the count reports.

## Motivation

A system test that wants to prove "the parent parks until the child exits" or
"a zombie stays visible until it is waited for" has only `ListProcesses` and
`ListThreads` today.  `ProcessSnapshot` in
`kernel/src/scheduler/core/mod.rs` carries pid, tid, parent, state, uid, gid,
status, status_reported and last_cpu; the two calls in
`kernel/src/process/introspect.rs` fill the `ProcessRecord` of
`abi/src/introspect.rs`.  State says `SLEEPING`, `BLOCKED`, `WAITING` or
`FINISHED` but not what a waiter is waiting for: a process parked in
`WaitProcessOf(pid)`, in `WaitSignal`, on a pipe and in `Sleep` can all show
a variant of the same two states.  A test therefore uses `sys_sleep` to let a
child settle and reads a dump; the sleep is a guess about scheduling, not an
observation.

There is also a listing defect.  `list_processes` in
`kernel/src/process/introspect.rs` walks `Scheduler::process_listing`, which
returns one snapshot per task including threads, and writes
`process.pid as usize` into the record's thread id with a comment that "one
task is one thread in this kernel".  Spawned threads exist since RFC 0018, so
a process with two threads is currently listed as two processes, both with
the main pid and both with `thread_id = pid`; `ListThreads` writes the real
`tid`.  A test that counts processes to watch for leaks cannot rely on the
record count.

`/proc` in `kernel/src/procfs.rs` serves only version, uptime, mounts and a
count of processes; `Prctl` in `kernel/src/process/introspect.rs` can set and
read the calling process's name but nothing reads another process's name.

## Current state

- `abi/src/introspect.rs::ProcessRecord` is ten words with a `reserved` word
  documented for a later record to grow into; size and offsets have tests.
  Changing this record's layout would break the walk arithmetic and existing
  callers such as `apps/init/src/main.rs`, so the new detail record is a
  separate shape answered by a new call.
- `Scheduler::process_listing` in `kernel/src/scheduler/core/mod.rs` maps
  every task; `Scheduler::consume_exit_status` and the wait parking functions
  are in `kernel/src/scheduler/core/wait.rs`.
- Task state is `State` in `kernel/src/scheduler/task.rs` with `Runnable`,
  `Sleeping`, `Blocked`, `Waiting` and `Finished`; park sites are `sleep_until`,
  `block_unless_exit`, `block_unless_pid`, `wait_signal_current`,
  `sigsuspend_current`, `wait_on`, `block_on_object` and the epoll/timer park
  paths, some calling a shared block helper.
- `kernel/src/process/introspect.rs` serves `ListProcesses`, `ListThreads`,
  `ListProcessFaults`, `KernelLog`, affinity and `Prctl`.
- `abi/src/number.rs` ends at `FileTimestamps = 207`; after RFC 0048 the last
  variant is a thread wait and `PUBLIC_SYSCALL_COUNT` moves with each plan.

## Design

### Listing semantics

`ListProcesses` returns one `ProcessRecord` per **process**: main threads
(`tid == pid`) only, with `thread_id = pid`.  `ListThreads` keeps returning
one record per task with each task's real tid.  Both use the same record
shape and existing size; `reserved` stays zero.  A host test over
`Scheduler::process_listing` (or a filtered helper beside it) asserts that a
process with one spawned thread produces one process record and two thread
records, and that the process record's thread id equals the pid.  No required
boot line asserts a process count (the required line is `protofire: listed the
machine's own processes`, and the boot's listing exercise checks pid and
parent fields), so the boot's own single-process listings are unchanged; any
host test or fixture that records `listed N process(es)` is checked and
updated where a live thread changes it.

### Recording a wait reason

`Task` gains a wait reason set by the park that put it in that state and
cleared when it runs again:

- `Sleep`: sleep with its deadline (the existing `Sleeping` state's until);
- `Exit`: parked waiting for a process to finish, anonymous form;
- `Process(pid)`: parked in `WaitProcessOf(pid)`;
- `Signal`: parked in `WaitSignal` or `SigSuspend`;
- `Thread(tid)`: parked in RFC 0048's `WaitThread`;
- `Object(kind)`: parked on a wait key (pipe, futex, event, object);
- `None` for a runnable or finished task.

The reason is a plain field on the task, written only by the scheduler while
the task is parked and read under the scheduler lock, so it needs no
synchronisation of its own.  `ProcessSnapshot` carries it as a small enum plus
one word of detail (the pid, tid or deadline).  The reason is independent of
the `State` value: `block_unless_exit` and `block_unless_pid` park through
`Scheduler::block` as `Blocked` (not `Waiting`, which is the wait-key state
`Waiting { key, deadline }`), so a process wait reports `PROCESS_STATE_BLOCKED`
plus a `Process` reason, and `state` keeps its current mapping.

### The detail record and call

`QueryProcess(pid, record, length)` with `pid` naming a process (its main
thread):

- `length < PROCESS_DETAIL_RECORD_SIZE` → `InvalidArgument`; the pointer is
  validated writable through the decoder's memory view; padding in a record
  is not read back.
- Unknown pid, or a number that is not any process's main thread (such as a
  thread's own tid), → `NotFound`.
- Writes the record and answers zero.

The record in `abi/src/introspect.rs` is a new `ProcessDetailRecord` with
fixed-word fields and fixed byte arrays, laid out and pinned by tests the way
the existing records are:

| field | content |
|---|---|
| `pid`, `parent` | ids |
| `state` | one of the existing `PROCESS_STATE_*` values |
| `wait_kind`, `wait_detail` | the reason above and its pid/tid/deadline |
| `thread_count` | non-finished tasks of this pid, counting the main thread |
| `uid`, `gid` | identity |
| `status`, `status_reported` | exit status and whether a wait consumed it |
| `last_cpu` | as in `ProcessRecord` |
| `name_len`, `name` | the task's `process_name` bytes and length |

The image path is deliberately not in this record: it is up to
`CURRENT_DIR_MAX` bytes and would dominate a fixed record.  A separate
`ImagePath`-shaped query, or reusing the existing single-path call, can be a
follow-up; the name is short, already set by `Prctl`, and enough to identify
a process in a test that named it.

Records from `Scheduler` are snapshotted into a kernel-side value before the
lock is released, then copied out through the decoder's write view, the
pattern `ListProcesses` already follows.

### What `/proc` becomes

This plan does not extend the `/proc` filesystem.  Its four nodes stay; the
ring-3 calls are the supported query surface, and a text file that formats
the same data is a presentation layer that can come later without ABI change.

## Alternatives

**Put the extra fields in `ProcessRecord::reserved`.**  One word can carry a
packed wait kind, but not a name, a thread count and a detail; packing three
facts into one word is the kind of encoding this ABI avoids.  A new record and
call is additive and keeps the ten-word walk that existing programs use.

**Extend `ProcessRecord` in place.**  Rejected: every caller indexes
`record_size * n` and existing programs' buffers would be too small or
misaligned; a new record is how the ABI grows.

**Add `/proc/<pid>` nodes.**  A usable idea for a person, but ring-3 parsing
of text files in tests adds a format dependency without adding a fact.

**Report wait reasons through `ListProcesses` by adding a second, larger
listing call.**  That is `QueryProcess` with a longer buffer; a single-pid
call is simpler and enough for a test that knows which child it created.

## Drawbacks

- A new syscall and a new record layout to keep in step with `ProcessSnapshot`
  through per-call offset tests.
- Recording wait reasons touches every park site in the scheduler; a site
  that forgets to clear the reason when a task becomes runnable shows stale
  data, so the test list covers each park kind and a clear-on-dispatch check.
- The `ListProcesses` count changes for a process with live threads.  That is
  the correction, but a boot line that counted thread duplicates changes with
  it and must be adjusted honestly rather than hidden.

## Compatibility and migration

`QueryProcess` is additive; `ListProcesses`'s record shape is unchanged and
only its row set becomes correct (threads appear once, in `ListThreads`).  A
program that wanted every task from `ListProcesses` must use `ListThreads`;
the change updates `docs/fmts/syscall-abi.md`, `docs/status.md`'s
introspection section, and the comments in `kernel/src/process/introspect.rs`
that claim one task is one thread.  `abi/src/number.rs` moves the count and its
pinned tests.

## How this is proven

Host tests:

- `Scheduler::process_listing` (or its process-filter helper) returns one
  record per main thread and the thread's own tid in thread records;
- each park function sets the expected wait reason and each dispatch clears
  it; sleep, process wait, named wait, signal wait, object wait and thread
  wait each have one;
- thread counts group by pid and ignore finished threads once released;
- the detail record's size and every field offset are pinned in
  `abi/src/introspect.rs` tests, mirroring `ProcessRecord`;
- `QueryProcess`'s decoder rejects a short buffer and a bad pointer and its
  executor maps unknown pids to `NotFound`.

Ring-3 system tests in `apps/systest/src/main.rs` (quick suite), without
using a sleep as an ordering device:

- `query-wait-reason`: a child announces on a pipe that it is about to wait,
  then parks in `WaitProcessOf` on a sleeping grandchild; the parent polls
  `QueryProcess(child)` in a bounded loop until the state is
  `PROCESS_STATE_BLOCKED` with `wait_kind == Process` and the wait detail
  equal to the grandchild's pid; the poll is bounded by the case budget, not a
  fixed sleep;
- `query-zombie-and-threads`: a finished child reported by `QueryProcess`
  shows `FINISHED`, `status_reported == 0` and the exit status; after
  `WaitProcessOf` consumes it the record still answers (or is gone only if
  its slot was reused first) with `status_reported == 1`; a process with one
  live spawned thread shows `thread_count == 2` and is listed once by
  `ListProcesses`, twice by `ListThreads`;
- `query-name`: a child sets its name with `Prctl`, the parent reads it back
  through `QueryProcess`.

## Execution plan

1. **Listing fix.**  Filter `ListProcesses` to main threads and write the
   real thread id; add the host test; adjust any boot expectation whose count
   included thread duplicates.  Done when `cargo test -p kernel` passes and
   the four-image boot still matches.
2. **Wait reasons.**  Add the reason field and enum to
   `kernel/src/scheduler/task.rs`, set and clear at every park and dispatch
   site, add the snapshot fields.  Done when each park kind's host test
   passes and a reason is `None` for runnable tasks.
3. **Record and call.**  Add number 209 as `QueryProcess` in `abi/src/number.rs`, the record
   and offset tests in
   `abi/src/introspect.rs`, the decoder and executor on the RFC 0047 table,
   and the `user_abi` wrapper.  Done when `cargo test -p abi -p user_abi`
   passes and the handler tests cover the error mapping.
4. **System cases.**  Add the three named cases to the quick list and
   `tools/xtask/src/gate/expected.rs`, using pipe handshakes and bounded
   polling.  Done when all four images pass the quick suite.
5. **Documents and floor.**  Update `docs/fmts/syscall-abi.md`,
   `docs/status.md`, `scripts/crate-tests-baseline.txt`; run
   `sh scripts/verify.sh p0` and the p2 tier.

**Stop conditions:** if a case cannot observe a state without an unbounded
spin or a fixed sleep, stop and add the missing wait reason rather than
loosening the assertion.

## Unresolved questions

- Whether the process image path deserves its own query call or a longer
  record.
- Whether `/proc` should later expose the same detail per pid.
- Whether a thread's unconsumed exit status belongs in the thread's
  `ProcessRecord`; this plan leaves the record shape alone and keeps status in
  the detail call.
