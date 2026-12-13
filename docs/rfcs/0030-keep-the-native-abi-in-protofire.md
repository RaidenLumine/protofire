# RFC 0030: Keep the native ABI in Protofire

- **Status:** Accepted
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-12
- **Supersedes:** none

## Summary

Protofire keeps its own syscall numbering and does not gain a Linux
compatibility layer or switch to Linux's numbering. The contest kernel Ciallo
is the fork that serves Linux ELFs and carries LoongArch64. The two roles stay
apart because the evidence each gate protects is different, and because the
Linux route has already been built once, with a measured cost, in the other
repository.

## Motivation

The contest test suite in `/home/raidenlumine/code/tool/testsuits-for-oskernel`
builds busybox, rustc and cargo against glibc. None of those can run on
Protofire today: they carry Linux syscall numbers, Linux errno values and,
for the full toolchain, a `PT_INTERP` request the loader refuses. It is tempting
to read that as a missing feature in this tree and to close it here.

It is not one feature. It is a different user contract. `abi/src/number.rs`
declares 202 native numbers, and `docs/roadmap.md` records that every one has a
branch; the boot programs, the fixtures, the required lines and the `user_abi`
wrappers all speak that contract. Changing it would make the tree's own
evidence meaningless. Adding a second contract is possible, but it is a
subsystem with its own test matrix, not a flag.

The decisive fact is that this work is not hypothetical. Ciallo already
implemented it: commit `64e701f2` added a per-task ABI mode and a translation
layer in ten files, about 1032 lines, with RFC 0026 in that repository. Four
later commits (`96fdca47`, `da34a865`, `2899dfaf`, `d07737db`) covered contest
calls, standard descriptors, libc answer shapes and interpreters. The two main
translation files are about 1200 lines now. Ciallo also has the LoongArch64
port, so half the contest platforms are not in this tree at all.

## Current state

- `abi/src/number.rs` is the native numbering, and `docs/fmts/syscall-abi.md`
  fixes it as append-only. `abi/src/error.rs` encodes errors as native wire
  values, not Linux errno.
- `kernel/src/process/mod.rs` is the single dispatch point for ring-3 calls.
  Its families are the native ones, and the boot registers handlers for them.
- `kernel/src/loader.rs` accepts `ET_EXEC` and an interpreter-free `ET_DYN`.
  It rejects `PT_INTERP` by name at line 492, because there is no `ld.so` here
  to give a dynamic program what it asks for.
- The tree's `/proc` views include `/proc/processes`, `/proc/uptime` and
  `/proc/version`.  `/proc/uptime` is a single tick field, not Linux's two
  decimal seconds.
- `arch/` has x86_64, aarch64 and riscv64. There is no LoongArch64 machine to
  boot, even before the user ABI question is asked.
- The Ciallo files abi/src/linux.rs and kernel/src/process/linux_abi.rs
  translate numbers, arguments and errno for a task marked Linux. Their entry
  point is a branch in the process dispatch, not a renumbering of the native
  table.

## Design

The decision is to keep one ABI in this tree. Protofire stays the original
research base: its contract is the one its own programs are built against, and
the gate compares a boot with that contract, not with glibc's.

The boundary with Ciallo is explicit:

| Concern | Protofire | Ciallo |
|---|---|---|
| Syscall numbering and errno | The native contract, append-only | Native plus a per-task Linux mode |
| Contest ELFs, busybox, rustc, cargo | Not a gate target | The gate target |
| Dynamic linking and `PT_INTERP` | Refused with a named error | Accepted where the contest needs it |
| `/proc` semantics | This tree's own introspection | Contest libc's expectations |
| LoongArch64 | No machine | The contest port |
| Defects found in shared code | Fixed here first | Merged from here |

A fix discovered in code both trees own lands in Protofire with its test and
gate, then moves to Ciallo. A capability that exists only to serve a contest
ELF stays in Ciallo. That division keeps one gate honest about one contract
instead of making each tree carry the other's fixtures.

Reversing this decision means writing a new RFC that supersedes this one. If
that happens, the route is the per-task compatibility layer, not a switch:
native programs and their required lines must keep their current bytes.

## Alternatives

1. **Keep the native ABI and add a Linux compatibility layer here.** This is
   the strongest alternative, and it is deliberately not taken. It can be done
   without breaking native programs, because Ciallo proved the per-task shape,
   but the cost is real: a first change of about a thousand lines across the
   ABI, loader, process dispatch, scheduler task, startup stack and stdio,
   then follow-ups for each contest libc quirk. The result would duplicate a
   subsystem Ciallo already owns, and would still not serve a full glibc
   toolchain because dynamic linking and the signal-heavy points remain out of
   scope even there. Rejected for now: no gate in this tree asks for it, and
   the tree that does ask already has it.

2. **Switch the native table to Linux numbers and become a general user-space
   kernel.** This would renumber 202 declarations, every handler's meaning,
   every `user_abi` wrapper, every built program and every gate fixture; rewrite
   the startup stack and errno encoding; add signals, dynamic linking and
   Linux `/proc` semantics; and still leave four of the eight contest platforms
   unbootable without a new architecture. It trades a working evidence base
   for a promise of wider compatibility that cannot be kept with one change.
   Rejected: highest breakage for the least measured benefit.

3. **Add only a small busybox subset behind a feature flag.** This is the
   previous option with a smaller first patch and a worse long-term shape.
   A partial compatibility layer is a promise a caller cannot check: a program
   that uses one of the unmapped calls gets an answer that looks like a kernel
   defect rather than a stated boundary. Ciallo already serves the subset this
   option would name. Rejected as duplication with a false signal.

## Drawbacks

A reader who asks "can Protofire run busybox" gets no, while Ciallo can. That
is a real limitation, and it is the price of keeping one ABI under one gate.
It also means a fix in a shared path has to be made here and carried over,
which is slower than developing only in the fork. The boundary is a decision,
not an absence: it is written down so the answer does not have to be re-derived
from a failed `execve`.

## Compatibility and migration

Nothing moves in this change. No number, record, disk format, boot line,
fixture or gate expectation is altered. p0, p1, p2 and p3 keep their current
meaning, and `sh scripts/verify.sh p3` is the proof that the decision changed
no behaviour.

A future backport, if one is ever argued successfully, migrates by adding a
per-task mode rather than by renumbering. Native tasks keep their stack shape,
their numbers and their errors; Linux tasks get their own stack and errno
table. A tree with both modes is valid during that migration because the mode
is a property of the task, not a global.

## How this is proven

This RFC proves a decision, not a mechanism, so its evidence is the decision
landing in `README.md` and `docs/roadmap.md` with this file cited, plus the
unchanged gate: `sh scripts/verify.sh p3` and `sh scripts/check-rfcs.sh` both
pass. No boot line is claimed, because no code changed.

A future RFC that reverses the decision must do more than point at Ciallo's
logs. It must show a Linux fixture booting on Protofire's own images with the
required lines quoted from one boot each, keep every native fixture's required
lines unchanged, and leave `sh scripts/verify.sh p3` green. A probe that never
fired is not evidence, and a green gate that never ran a Linux program says
nothing about one.

## Unresolved questions

- When, if ever, Protofire is repurposed as a general user-space kernel, this
  decision has to be revisited. The trigger is a gate requirement that names a
  glibc program, not an interest in compatibility by itself.
- The exact subset a future compatibility layer would serve is left open. The
  answer should be the smallest set that a named gate requires, not a guess at
  what a distribution might want.
