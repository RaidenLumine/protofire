# RFC 0047: Split ring-3 decoding from execution and dispatch every call once

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Give every public syscall number one dispatch entry that says how the six
ring-3 words and the caller's memory decode into a typed request, and where
that request executes against explicit state.  Decoding and execution become
functions the host tests can call, the same ones ring 3 calls, and a host test
walks every defined number and asserts it is served exactly once or listed as
deliberately `NotImplemented`.  The external ABI and every boot log stay
unchanged.

This is the testability seam the other plans depend on: RFC 0048, 0049 and
0050 add syscalls, and each one is expected to arrive with host tests for its
decode and a table entry, not just a boot case.

## Motivation

The ring-3 argument decoder is a place defects hide from every host test.
`FileTimestamps` (number 207) had a handler in
`kernel/src/syscall/handlers/filesystem/metadata.rs`, a slot in the table,
and unit tests for the handler; the ring-3 branch in
`kernel/src/process/io/registry.rs` that validates the pointer and copies the
record was missing.  Every program that called 207 got `NotImplemented`, and
only the new system-test boot found it (RFC 0043 records the discovery).  That
branch has since been added in `22b7c322`; no host test would fail if it were
removed again, which is what this RFC's table and decoder tests supply.  The
same shape exists in every family: `kernel/src/process/lifecycle.rs`,
`signals.rs`, `identity.rs`, `memory.rs`, `timer.rs` and `epoll.rs` have no
host tests of their own, because they read raw words from `arch::CallFrame`,
check `address_space::user_range`, call global scheduler functions and write
`arch::serial` directly.  A host test cannot supply any of those.

There are also two dispatch mechanisms.  `kernel/src/process/mod.rs::serve_inner`
tries a chain of family functions (`serve_lifecycle`, `serve_io`, ...), and
the registry in `kernel/src/syscall/table/mod.rs` maps numbers to handlers with
its own table; the ring-3 wrappers in `kernel/src/process/io/` are a third
layer that decodes words to call `through_registry`.  The dispatch table is
sized by `PUBLIC_SYSCALL_COUNT` (`MAX_SYSCALLS` in
`kernel/src/syscall/table/mod.rs`), and `kernel/src/syscall/handlers/mod.rs`
reports the frozen range count with `FROZEN_SYSCALL_COUNT = 121`, but nothing
checks that a number a handler defines is reachable from ring 3.

## Current state

- `kernel/src/process/mod.rs` defines `serve` and `serve_inner`: the former
  drains deferred work and shootdown releases, the latter tries each family in
  order.  Families return `Option<CallOutcome>` and answer `None` when the
  number is another's.
- `kernel/src/process/io.rs` and its children (`registry.rs`, `paths.rs`,
  `reads.rs`, `stream_reads.rs`, `streams.rs`, `writes.rs`) decode words into
  borrowed `Arguments` for the registry handlers in
  `kernel/src/syscall/table/mod.rs`; `kernel/src/process/io/registry.rs`
  alone contains seventeen hand-written
  `.with_identity(security::mac::MAC_TYPE_SYSTEM)` contexts and
  pointer-validation blocks.
- `kernel/src/syscall/table/tests.rs` tests handlers behind the table with a
  local `SyscallTable` and `SyscallContext`; it cannot see whether a handler
  is wired to ring 3 for each number.
- `kernel/src/syscall/handlers/mod.rs` holds
  `FROZEN_SYSCALL_COUNT = 121`; `abi/src/number.rs` holds the sparse enum
  (with retired numbers, so `number as usize` is not dense) and
  `PUBLIC_SYSCALL_COUNT`, whose test pins the last variant and the count.
- `kernel/src/scheduler/tests.rs` drives the scheduler directly with local
  instances and `arch::set_resume_address`; that pattern is the model for
  testing a call's logic on the host without a machine.
- Many families are `#[cfg(target_os = "none")]` (for example `fork_current`
  and `exec_current` in `kernel/src/scheduler/mod.rs` and their `Scheduler`
  halves in `kernel/src/scheduler/core/life.rs`), so making them host-callable
  includes splitting the machine-only half from the logic half.

## Design

### Three added seams

1. **An enumerable syscall list.**  `abi/src/number.rs` gains an `ALL`
   collection containing every `SyscallNumber` variant, generated from the
   same declaration as the enum (a small macro emitting both, or an equivalent
   compile-time check that refuses a variant missing from `ALL`).  Values and
   `PUBLIC_SYSCALL_COUNT` do not change.  A host test iterates `ALL`.

2. **Decode against a memory view.**  A kernel-side decoding layer takes the
   six argument words and a `UserMemory` view and returns either a typed
   request or an `abi::Error`.  The view has the operations the current code
   performs: copy a NUL-terminated path with a bound, validate a writable or
   readable range, copy a record out.  Its production implementation calls
   `address_space::user_range` and the raw pointer copy exactly where the
   handlers do today; its test implementation is a byte map with injectable
   faults and bounds.  A request owns or borrows only kernel-side buffers
   (fixed arrays for paths where `OPEN_PATH_MAX` is used today), so it does
   not depend on the caller's pages after decode.

3. **Explicit state and output.**  Execution takes the scheduler (or a
   context holding it), the descriptor registry it needs, and a diagnostics
   sink instead of reaching for the static `with_scheduler` and
   `arch::serial::write_str`.  The production sink writes the same text to the
   same places in the same order; the test sink records bytes or discards
   them, and tests assert return values and state rather than log text.

### One table

A dispatch table indexed by `SyscallNumber` is the single place a number maps
to behaviour.  Each entry holds the decoder and the executor for that number,
or a deliberate `NotImplemented` entry with its reason.  An exhaustive
`match` on the enum (or a table built from `ALL`) makes a missing entry a
compile error; a host test additionally walks `ALL` and asserts:

- no number has two serving entries;
- every entry whose decoder exists rejects a null pointer and an out-of-range
  length with `InvalidArgument` for the calls that take a pointer;
- every number not in the table is in the explicit unimplemented list.

The family split can remain inside the executors: the table replaces the
top-level `if number == ...` chain and the scattered registry ring-3
wrappers, not the file organisation.

### Migration in phases, each independently green

**Phase A: infrastructure and the process core.**  Add the number list,
`UserMemory`, the diagnostics sink and the table.  Move lifecycle and signals
(`Exit`, `Fork`, `SpawnProcess`, `ExecProcess`, `WaitProcess`, `WaitProcessOf`,
`ThreadSpawn`, `GetPid`, `GetPpid`, `Sleep`, and the signal calls) onto
decode+execute pairs; leave the other families behind their existing chain
until their turn, but ensure each such family is reached through the table
entry rather than an untracked branch.  Host tests cover each moved call's
argument validation and error mapping.

**Phase B: the registry ring-3 decoders.**  Replace the pointer checks and
context construction in `kernel/src/process/io/` with decoders feeding the
existing registry handlers (an execution adapter builds `SyscallContext` and
`Arguments` from the typed request and the caller's identity label).  A host
test reproduces the `FileTimestamps` path end to end through the decoder with
a recorded timestamp, and removing the decoder branch fails it instead of a
boot.

**Phase C: the remaining families.**  Move memory, futex, timer, epoll, mq,
identity, introspect, mount, app, power, gpu, service and network behind the
same table.  No new syscall from RFC 0048-0050 may be added before its family
is on the table, so the new calls are born with host tests.

## Alternatives

**Only add more boot cases.**  Rejected: a boot cannot pass a deliberately
bad pointer without a helper program per case, cannot reach a machine-only
path's error returns cheaply, and attributes failure to a serial line.
`FileTimestamps` was found by a boot; the next one would wait for the next
boot.

**Put `#[cfg(test)]` mock implementations behind the handlers.**  Rejected:
the tests would exercise the mock, not the production decode path, which is
exactly where the last leak was.

**Keep both dispatchers and add a parity test.**  Rejected: a parity test can
check that a number has a handler in both systems only if both systems are
enumerable; the table plus `ALL` gives that property by construction instead
of by a test that can drift.

**Make the handlers themselves the architecture-independent layer without
decoders.**  Rejected: ring-3 decoding is where the raw word becomes a borrow,
and its validation is most of what a program-facing ABI bug is.

## Drawbacks

- The change touches the syscall hot path and every family file.  The cost is
  one indirect call per syscall and the decode buffers that already exist; no
  allocation is added to the existing copy paths.
- Lifetimes on `UserMemory` and the typed requests need care: a request must
  not hold a borrow into user memory across execution.
- `#[cfg(target_os = "none")]` splits in `kernel/src/scheduler/mod.rs` make
  some logic only exist on the target today; moving logic behind a host-callable
  function is real work, not a mechanical rename.
- The enum macro/`ALL` list changes `abi/src/number.rs`, which the frozen-range
  test watches; values stay identical, but the test and any docs that say
  "appending a variant" need to mention the generated list.

## Compatibility and migration

No syscall number, argument, record or response changes; malformed input
continues to get the same error code each handler returns today, and a test
locks each moved call's error behaviour.  The diagnostic lines are written
through the sink in the same order, so boot expectations in
`tools/xtask/src/gate/expected.rs` need no edits.  Each phase lands as its own
change with `sh scripts/verify.sh p0` plus the p2 boot tier green; a phase may
be reverted without touching the other two.

## How this is proven

- Host tests in the kernel for every decode moved in phase A and B: valid
  request, short record, bad pointer, unknown flag, reserved argument
  non-zero (matching each handler's current `validate_zeroed_args`).
- Host tests for the executors that do not need a machine: error mapping and
  state changes, using the local-`Scheduler` pattern from
  `kernel/src/scheduler/tests.rs`.
- The exhaustive dispatch test over `ALL`: every number present once or in the
  unimplemented list with a reason, and no duplicate serving entries.
- A regression test for number 207: the decode path returns the timestamp
  record against a fake memory view, and the test fails if its table entry's
  decoder is removed.
- The four-machine boot suite continues to match its required lines unchanged
  in p2, proving the refactor is behaviour-preserving.
- Mutation check recorded in the change: delete one pointer validation or the
  207 decoder and the corresponding host test fails; if it does not, the test
  is not exercising the production path.

## Execution plan

1. **Enumeration.**  Add `ALL` generation to `abi/src/number.rs` with a test
   that its entries are distinct, in range, and cover the pinned last number;
   update the count test.  Done when `cargo test -p abi` passes.
2. **Seams.**  Add the `UserMemory` trait with production and test
   implementations, the diagnostics sink, an explicit context for scheduler and
   registry access, and the table skeleton with the unimplemented list.  Done
   when the exhaustive dispatch test passes for the empty table plus listed
   exceptions.
3. **Phase A.**  Move lifecycle and signals to decode+execute; keep their
   responses and logged lines identical; add host tests per call.  Done when
   `cargo test -p kernel` passes, the existing boot required lines still pass
   on x86_64, and the moved families no longer branch outside the table.
4. **Phase B.**  Replace the ring-3 wrappers in `kernel/src/process/io/` with
   decoders and adapt the registry handlers; add the 207 regression test and
   decoder tests for the other wrapped calls.  Done when the same boot lines
   pass and every wrapped number's decoder has a host test.
5. **Phase C.**  Move the remaining families family-by-family, each landing
   its own host tests and deleting its branch from `serve_inner`.  Done when
   `serve_inner` contains no number comparison and the only fall-through is
   the table's unimplemented answer.
6. **Documents and floor.**  Update `docs/fmts/syscall-abi.md` section 5 to
   say the table and decoder are the place a new call is added, update
   `docs/status.md` if it names the old dispatch, record the new test counts
   in `scripts/crate-tests-baseline.txt`, and run `sh scripts/verify.sh p0` and
   the p2 boot tier.

**Stop conditions:** if a phase starts changing any boot-visible response or
line, stop and split that behaviour change into its own RFC; this plan is a
seam, not a bug-fix vehicle beyond the 207 regression test.

## Unresolved questions

- The exact shape of the execution context: one `KernelState` struct passed
  everywhere, or per-family context traits.  Phase A's first two families are
  the prototype that decides it.
- Whether the diagnostics sink also becomes the mechanism for RFC 0049's
  query work, or stays separate.
- Whether phase C is required before 1.0; phases A and B carry the process
  plans, the rest is completeness.
