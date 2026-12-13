# RFC 0034: Check the load boot's online CPU count

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-13
- **Supersedes:** none

## Summary

Make the load program print how many CPUs the kernel says are online, and
make `check-load` fail when that number differs from the CPU count the host
asked QEMU to start. The load boot is described as a four-CPU boot, but no
evidence in its log shows that the kernel started four. This adds one line
to the log and one assertion to the gate, without adding a score, a range or
a new boot.

## Motivation

RFC 0031 put a bounded native load in p3 and RFC 0032 gave each of its cases
its own verdict and watchdog. `fork-wait` already reads the kernel's online
count to size its fork batches, so the information exists inside the program.
It is never written down. A kernel that brings up one CPU and reports one can
run all four cases one after another, pass every verdict and still be called
a four-CPU load boot by the gate and by `docs/status.md`. The count that makes
the workload meaningful is the one thing the evidence does not contain.

The contest's BuildStorm judge handles the same problem from the other side.
Its result line carries `cores`, and the judge compares that guest-reported
number with the core count expected for the architecture. The host config is
the authority, because a guest cannot make several CPUs exist by describing
them. What is worth taking is that cross-check. What is not taken is the
judge's soft failure: it only prints a warning. A gate row that can be
ignored is not a gate row.

## Current state

- `BootMode::smp` in `tools/xtask/src/build.rs` returns 2 for a normal boot
  and 4 for a load boot. `build_image` passes that value to
  `Machine::qemu_arguments`, so the host already knows the expected count.
- `online_cpus` in `apps/load/src/main.rs` reads word 5 of the scheduler
  `SYSTEM_INFO` record and clamps the result into `1..=MAX_WORKERS`. It is
  used only to choose the fork batch size in `fork-wait`.
- `logic.rs` builds the load's line forms and has host unit tests for each.
  It has no line carrying a CPU count.
- `check_cases` in `tools/xtask/src/gate/cases.rs` reads the begin, terminal
  and summary lines. It compares the summary count with the case list, not
  the machine's shape. `check_load` in `tools/xtask/src/gate.rs` calls it and
  prints one line per passing case.
- A normal riscv64 boot already requires `protofire: cpus online = 2` in its
  expected rows, and an x86_64 load boot prints its own `cpus online = 4`
  from the boot path. No load boot checks that line today. The boot already
  owns that prefix, so the load program needs a distinct one.

## Design

### The guest line

The load program writes this line once, before the first case begins:

```
protofire: load cpus online = <n>
```

The `load` word matters. The first boot with the unprefixed form printed two
`cpus online` lines: one from the boot path and one from the program, so an
assertion that requires one line failed on a healthy four-CPU boot. The
prefix names the writer and keeps the guest observation separate from the
boot's own line.

`<n>` is decimal and comes only from `online_cpus`. A line builder in
`logic.rs` writes it into the same 128-byte buffer the verdict lines use, and
the program emits it with one debug call, like every other line in this
vocabulary. There is no request from the host and no value supplied by the
guest other than the count it observed.

The count is clamped to the program's worker array, so this line is not a
general topology census. It answers one question: does the kernel's own
scheduler record agree with the four CPUs this load boot started. A kernel
that reported more than the program could address would fail the comparison
rather than silently pass.

### The host assertion

`check_load` checks the case verdicts first, so a failing case still names
itself. It then requires exactly one CPU line in the same log and parses its
number. The expected number is `BootMode::Load`'s `smp` value, held on the
host side and shared with the QEMU argument builder as one constant. The
guest never supplies the value it is compared against.

A missing line, a malformed number, two such lines, or a number that differs
from the host count all fail the check. The failure message names both
numbers and the machine, then appends the log, in the order the case matcher
already uses. On success the gate prints one extra line beside the case
verdicts:

```
check-load cpus: 4 (host smp 4)
```

This is an equality check against a known launch configuration. There is no
range, no baseline, no repeated sample and no numeric score to move. The
guest's number cannot earn anything by being larger or smaller.

### Ownership

The host owns the expected count. The load program owns the observation and
the single debug write. The matcher in `cases.rs` owns the parsing and the
failure message. No evidence list on `Machine` grows a row, because only a
boot that runs the load program prints this line.

## Alternatives

1. **Leave the count implicit and keep trusting the case verdicts.** This is
   today's behaviour and it accepts a single-CPU kernel as a four-CPU load.
   Rejected: the workload's shape is part of what the gate claims to check.

2. **Have the host infer the guest's count from QEMU or from the host's own
   core count.** The host already chose the count when it built the QEMU
   arguments; reading it back from another source adds a second authority
   that can disagree. Rejected.

3. **Let the kernel print its topology during normal boot only.** Normal
   boots start two CPUs and have different evidence lists. This is a
   property of the load boot and belongs in its log. Rejected as the place
   for the assertion, though the existing normal-boot row stays.

4. **Warn on a mismatch, as the contest judge does.** A warning leaves the
   gate green while the claim in `docs/status.md` is false. Rejected.

5. **Add a new syscall for the gate to ask the kernel directly.** The
   scheduler `SYSTEM_INFO` record already carries the count and the load
   program already reads it. A new interface would be a larger change for
   the same assertion. Rejected.

## Drawbacks

The load log gains one line that every reader must recognise, and the gate
gains one more way to fail after the cases have all passed. The emitted count
is clamped to `MAX_WORKERS`, so the line cannot serve as a general census of
a machine with more CPUs. A load boot on a machine with a different `smp`
value would need the host constant changed in the same change, which is the
same coupling the case list already has.

## Compatibility and migration

No ABI, syscall number, disk format, boot line for a normal boot or existing
evidence row changes. A normal boot prints nothing new and is checked exactly
as before. A load boot that already passes gains one line; a load boot whose
kernel reports a different count now fails with that reason named. The
`VERIFY_NO_LOAD` opt-out still declines the whole check and says so, so a
skipped boot cannot be read as one that checked topology.

## How this is proven

- `logic.rs` gets a host unit test for the exact count line.
- `cases.rs` gets host unit tests for a matching count, a missing line, a
  malformed number, a duplicate line and a mismatched count. Each failure
  test asserts that the message names the offending value.
- `cargo xtask check-load --machine <m>` is run for each bootable machine,
  and the record shows the new `check-load cpus` line beside the four case
  verdicts.
- A mutation removes or changes the count line in a fixture and shows the
  matcher failing, so a green log alone is not accepted.
- `sh scripts/verify.sh p3` passes with the check enabled and
  `sh scripts/check-docs.sh` resolves every path named here.

## Unresolved questions

- Whether other topology fields in the scheduler record deserve their own
  load lines is left open. This RFC asserts only the count the load workload
  depends on.
- Whether normal boots on all machines should require a count row is left
  open. One machine already does, and changing all four is a separate policy
  change.
