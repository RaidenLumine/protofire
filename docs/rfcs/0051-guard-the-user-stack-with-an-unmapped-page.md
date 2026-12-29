# RFC 0051: Guard the user stack with an unmapped page

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Leave one unmapped page between an exec-built process's image and its
one-page stack, so a stack that runs past its page faults (status 139, or the
program's own fault handler) instead of writing into the image's last page.
The exec layout moves the stack page and the initial `Brk` up by one page
and changes nothing else: same stack size, same window, same `Mmap`
reservation rule, no syscall or record change, and thread stacks stay the
caller's layout as RFC 0018 left them.

This is a small layout decision, not part of the RFC 0045-0050 process work.
It can land independently, although it is easiest before those plans add
boot expectations of their own.

## Motivation

The audit recorded in `docs/status.md` concluded that the page below the user
stack was the image's own last page and that no guard page followed from it.
That conclusion holds only while the image's last page is read-only.  For a
normal Rust user program whose last segment is the writable data and `.bss`
page, the stack grows straight into its own static state and the store
succeeds.

Measured on riscv64: the shell's `Text` value held a 1024-byte array on its
one-page stack.  `grep` and `df` pushed the stack into the executable's
writable `.bss` page just below it, overwriting the heap's bump state (`HEAP`
in `apps/shell/src/heap.rs`, a static in the executable's last page placed by
the exec layout in `kernel/src/scheduler/core/life.rs`).  The next allocation
asked `Brk` for what was now text bytes, the allocation failed, and the shell
spun in its panic loop, so the interactive gate hung at `df` after printing
only the table header.  `8e4f5ef9` moved the buffer to the `brk` heap; that
fixes this program, not the layout.  A different program with a deep call
chain or a large stack local will do the same thing again, and when it does
the kernel sees nothing at all.

A guard page converts that silent corruption into an ordinary user fault.  A
program that has installed a fault handler can see it (`InstallExceptionHandler`
in `kernel/src/process/signals.rs`); a program without one is finished with
status `FAULT_STATUS` (139) by `die_from_fault` in
`kernel/src/scheduler/mod.rs`, and the boot line already names the fault.  The
kernel does not gain a new mechanism; it only stops mapping a page the program
was not supposed to use.

RFC 0018 left the thread stack's guard to the caller as a memory-layout
decision.  This RFC keeps that boundary: only the process stack that `exec`
builds gets a kernel-placed guard.  `docs/status.md`'s one-page stack note
and stack-buffer budgets remain true because the stack stays one page.

## Current state

- `Scheduler::build_image_space` in `kernel/src/scheduler/core/life.rs` maps
  each load segment, computes `image_top` from the loader's segments
  (`kernel/src/loader.rs`), and places the stack at
  `stack_page = (image_top + PAGE_SIZE) & !(PAGE_SIZE - 1)`, the first page
  strictly above the image's last byte.  The page immediately below the stack,
  `stack_page - PAGE_SIZE`, is the image's own last page when `image_top` does
  not end on a page boundary (the shell's `.bss` page is that page), and an
  unmapped page when the image ends on a boundary.  The stack is one RW user
  frame, so overflow faults only in the aligned case.
- The same function sets `stack_top = stack_page + PAGE_SIZE`,
  `break_base = stack_page + PAGE_SIZE`, and the window from
  `process::program_base(1)` to `program_base(1) + USER_WINDOW`
  (`kernel/src/process/mod.rs`, `kernel/src/address_space/mod.rs`).
  `AddressSpace::set_break` in `kernel/src/address_space/space.rs` grows the
  break upward from `break_base`; `AddressSpace::reserve` and `place` take
  `Mmap` reservations down from the window end.
- The exec block (`EXEC_BLOCK_BYTES`, `EXEC_PATH_OFFSET`) occupies the top
  `EXEC_BLOCK_BYTES` of the stack page (`block_top = stack_top -
  EXEC_BLOCK_BYTES`), and the child's starting stack pointer is `block_top`.
- `AddressSpace::fork_from` shares the parent's mapped pages through
  copy-on-write, so a page that is unmapped in the parent is unmapped in the
  child too.  No extra bookkeeping is needed for a guard that owns no frame.
- `ThreadSpawn` in `kernel/src/process/lifecycle.rs` takes the caller's
  `stack_top` and validates only that the top byte is writable;
  `Scheduler::spawn_thread` uses it as given.  The kernel does not map or
  place thread stacks.
- The boot's machine-code programs are built by `kernel/src/programs.rs` with
  the static `program_base`, `program_stack_page` and `program_stack_top`
  helpers in `kernel/src/process/mod.rs`.  That is a different construction
  from the exec layout and is not touched by this RFC.
- `docs/status.md` records the old audit conclusion, the corrected limit
  (read-only last pages only) and the shell incident, and leaves the guard
  decision to this RFC.
- The boot gate's memory-call lines in
  `tools/xtask/src/gate/expected/required/x86_64.rs`,
  `tools/xtask/src/gate/expected/required/aarch64.rs` and
  `tools/xtask/src/gate/expected/required/riscv64.rs` match the `0x80` prefix
  rather than an exact address; `docs/status.md`'s examples and a few gate
  fixtures carry exact old addresses and are listed under migration.
- The user stack is one page by design (`docs/status.md`), and shell code
  already moves large buffers to the `brk` heap (`source` in
  `libs/shell-core/src/commands.rs`, and `Text` since `8e4f5ef9`).

## Design

### The layout

For an image ending at `image_top`:

1. The page strictly above the image's last byte is the guard:
   `guard_page = (image_top + PAGE_SIZE) & !(PAGE_SIZE - 1)`, which is
   `image_top` rounded up to the next page when the image ends mid-page and
   `image_top + PAGE_SIZE` when it already ends on a boundary.
2. The stack page is `stack_page = guard_page + PAGE_SIZE`; the stack remains
   one RW user frame at `stack_page`.
3. `stack_top = stack_page + PAGE_SIZE`; the exec block is placed at the top
   of that page as before; `break_base = stack_top`, so `Brk` still grows from
   one page past the stack and cannot collide with it.
4. `guard_page` is never mapped and owns no frame.  `AddressSpace::own` and
   the frame pool are not called for it, `fork_from` has nothing to share,
   and `MAX_IMAGE_FRAMES` is unchanged because the frame count is unchanged.
5. The window and `Mmap` reservation rule are unchanged:
   `Mmap` still counts down from the window top and `set_break` still refuses
   to cross the cursor or any mapped page.

The arithmetic should be one pure function (returning guard page, stack page,
stack top and break base) rather than scattered constants, so a host test can
pin it and the exec path cannot drift from the documentation.

### What faults

A store below the stack page lands on the unmapped guard page: the machine's
user fault path reports it and either runs the program's installed handler or
finishes the task with status 139.  A read below the stack faults the same
way.  The guard sits strictly between the image's last page and the stack, so
the image's contents are no longer writable from a stack overflow.

Thread stacks are unchanged: the caller owns their placement, as RFC 0018
states, and `ThreadSpawn`'s single-byte top check stays the whole validation.
A caller that wants a guarded thread stack maps a guard page itself with its
own `Mmap` layout; a kernel-provided thread-stack helper is not part of this
change.

The boot's own machine-code programs are unchanged as well: they run from the
kernel's static layout, not from an ELF image with a data page, and their
stack helpers stay as they are.

### Address shift

Every exec-built program's stack page and initial `Brk` answer move up by
exactly one page.  `Brk(0)` answers the new `break_base`, the first `Brk`
allocation lands one page later, and the stack pointer starts one page later.
Nothing in the ABI promises an absolute stack or break address, and the boot's
required memory-call lines accept the new addresses because they match the
`0x80` prefix.  `docs/status.md`'s example addresses, any fixture that records
the old break address, and host tests that construct the layout with expected
addresses need the new values in the same change.

## Alternatives

**Grow the stack to several pages without a guard.**  This hides more
overflows by giving them room, but an overflow past the new limit still lands
in the image or in a neighbouring mapping, and the shell's buffer budgets in
`docs/status.md` are written against a one-page stack.  A larger stack is
compatible with a guard and can be considered later; it is not a substitute.

**Grow the stack on demand by faulting into a reserved region.**  This is the
most capable option, but the kernel would have to remember a growth range
below the stack and distinguish "grow" from "a real fault" for every user
fault.  That is a new fault-resolver rule, not a one-page layout fix, and the
tree's programs already avoid deep stacks.

**Remove the stack's adjacency to the image by moving the stack to the window
top and putting `Mmap` below it.**  A larger reordering of the user window,
touching `Mmap`, `Brk`, every address-space test and every boot address line.
The one-page guard achieves the safety with one page shift.

**Leave the layout as it is and rely on program discipline.**  Rejected: the
shell incident was caused by a reasonable 1024-byte local and was silent for
an unknown time before `df` exposed it; every future program would have to
know the exact page its linker script ended on.

## Drawbacks

- Every exec-built program's stack and initial break addresses change by one
  page; documentation examples, fixtures and address-sensitive host tests
  must move with them.
- One page of each process's window is permanently unusable.  It costs no
  physical frame, and the window is 1 GiB per program, so the cost is an
  address, not memory.
- A program that catches faults now observes a fault on a stack overflow
  where it previously may have survived with corrupted static data.  That is
  the intent, but a program that relied on the silent case (none in-tree) sees
  a new fault.
- The guard does not cover caller-mapped thread stacks, so a deep thread
  stack can still cross into whatever the caller mapped below it.  That stays
  the caller's layout, as RFC 0018 recorded.

## Compatibility and migration

No syscall number, argument or record changes.  The visible change is the
one-page shift of the exec-built stack page, `stack_top` and `break_base`;
`docs/status.md` says what the layout is and updates its example addresses.
`docs/rfcs/0018-let-a-process-have-a-second-thread.md`'s guard note remains
true for caller-provided thread stacks.  `docs/status.md`'s one-page stack
note stays true.  Any test or fixture that names an exact stack or `Brk`
address from the exec layout is updated with the implementation; a
half-deployed change that moved `stack_page` without also moving `break_base`
would let `Brk` map the guard page and must not land on its own.

## How this is proven

Host tests in `kernel/src/address_space/space.rs` (or wherever the layout
helper lives, provided it compiles for the host):

- for an image ending mid-page and for one ending on a page boundary, the
  guard page is one page above the image's last page, the stack page is one
  page above the guard, `stack_top` is one page above the stack page, and
  `break_base == stack_top`;
- the guard page is absent from the space's mapped pages after the layout is
  built, and `fork_from` leaves it absent in the child;
- `AddressSpace::set_break` and `reserve` still accept the shifted
  `break_base` and still refuse to cross the cursor.

Ring-3 system test in `apps/systest/src/main.rs` (full suite, so the quick
suite keeps its current budget): `stack-guard` forks a child that takes the
address of a local, aligns it down to a page boundary, subtracts eight and
writes one byte; the parent's `WaitProcessOf` must answer `FAULT_STATUS`
(139).  With the guard absent and the `.bss` page mapped below the stack, the
store succeeds and the child exits 0 instead, so the case fails on the
mutation.  The existing `apps/systest` cases and the four-machine `check`
required lines must pass unchanged apart from the documented address shift,
and `sh scripts/verify.sh p2` runs the full suite.

## Execution plan

1. **Layout helper.**  Add the pure guard/stack/break arithmetic and use it
   in `Scheduler::build_image_space` in
   `kernel/src/scheduler/core/life.rs`; map only the stack frame, leave the
   guard unmapped, keep `break_base == stack_top` and the window unchanged.
   Done when the host tests for both image alignments pass.
2. **Tests and cases.**  Add the `stack-guard` full-suite case in
   `apps/systest/src/main.rs` and its expectation in
   `tools/xtask/src/gate/expected.rs`; adjust any host test that counted on
   the old stack or break address.  Done when the full suite passes on
   x86_64 and the quick suite still fits.
3. **Documents.**  Update `docs/status.md`'s stack paragraph and address
   examples, and the guard note in
   `docs/rfcs/0018-let-a-process-have-a-second-thread.md` if it should name
   RFC 0051 for process stacks.  Done when `check-docs` resolves every
   citation.
4. **Floor.**  Run `sh scripts/verify.sh p0`, the four-image `check` boot,
   and `sh scripts/verify.sh p2`.

**Stop conditions:** if any existing boot line, test or program depends on
the old adjacency of stack and image in a way not explained by the one-page
shift, stop and handle that dependence in this RFC rather than weakening the
guard; if a program in-tree starts faulting on a legitimately used stack,
fix the program's stack use or split a stack-size decision out instead of
removing the guard.

## Unresolved questions

- Whether the one-page user stack should later grow to a fixed larger size
  with the same guard below it; this RFC keeps one page so the documented
  buffer budgets stay valid.
- Whether a kernel helper should map guarded thread stacks, or whether
  callers keep that responsibility as RFC 0018 left it.
- Whether the boot's machine-code programs should eventually share the guard
  layout; they have no ELF data page and are constructed separately today.
