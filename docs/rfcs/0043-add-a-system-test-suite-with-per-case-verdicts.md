# RFC 0043: Add a system-test suite with per-case verdicts

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Add one native program, `systest`, that runs a list of named system-level
scenarios on a booted machine and gives each its own verdict in the vocabulary
RFC 0032 already fixes.  A host command, `xtask system-test`, boots an image
variant with that program at the first-program path, requires every named case
to pass, and rejects a run whose summary count does not match the list.

The quick suite runs once per bootable machine in the p2 gate, adding one
short boot to the three p2 already makes per image.  Heavier cases live behind
a full suite in p3 and behind an explicit decline flag.  Shell scenarios stay in
the existing interactive shell boot.  Nothing changes in the ABI, on disk, or
in p0 and p1, and no existing boot log changes.

## Motivation

The tree has two strong ends of the test range and a thin middle.  Host tests
check a crate without a boot: 2300 tests, a driver through its trait, a
filesystem against its own fixtures, a shell against `FakeSys`.  Boot gates
check that a machine reached its lines, that the load program's four
scheduler-and-filesystem cases each answered, that a fixed script typed into
the shell gets its answers, and that foreign tools accept the bytes eleven
filesystem drivers wrote.  None of those is a place to put a stateful,
end-to-end scenario with a required result and its own verdict.

Three recent defects show the gap.  The virtio block driver returned
`TimedOut` while the device still owned a read into the caller's buffer; the
host test with a fake transport can pin the driver, but the path through the
block cache to a real completion only runs in a boot.  A block flush spent one
full poll budget per queued write and quietly dropped a dirty victim when its
write failed; only a boot exercises the queue depth and the cache together.
ext4's inode cache, parent-inode reuse and journalled file writes were changed
on the strength of host fixtures and a foreign judge, with no boot case that
creates, rewrites, renames and reads back on a mounted machine.  Each of those
was found by a person or a platform run and then deserved a minimal case that
stays.

There is also no place to say what "system-tested" means for a capability.  A
syscall has a number test and a handler test; whether a ring-3 program ever
called it end to end on a real machine is a different question, and today only
the shell's fixed script and the boot's required lines answer parts of it.

RFC 0032 deliberately chose a per-case vocabulary, and RFC 0031's load program
uses it for four cases under contention.  What is missing is not another
vocabulary but the sequential, stateful, requirement-shaped cases that are not
about contention and should be named one at a time when they fail.

## Current state

- `tools/xtask/src/gate/cases.rs` reads the RFC 0032 protocol: one begin line
  `protofire: case <name> begin`, one terminal line `protofire: case <name>
  pass` or `protofire: case <name> fail <reason>`, and one summary line
  `protofire: cases <ran> of <expected> passed`.  `check_cases` returns a
  verdict per named case and rejects a missing, duplicated or never-begun one.
  The reason tokens are `timeout`, `answer`, `fault` and `cleanup`.
- `tools/xtask/src/gate/expected.rs` holds the expected case list as
  `Machine::timed_cases`, currently the four load cases, and the comment there
  records why the list lives on the machine rather than only in the guest.
- `apps/load/src/main.rs` is the first program a load boot execs on four CPUs.
  Its cases are bounded by fixed iteration counts and a monotonic watchdog; its
  host-testable decision logic lives in `apps/load/src/logic.rs`.
- `tools/xtask/src/build.rs` has `Mode::Normal`, `Mode::Load` and `Mode::Shell`,
  and builds variant images that differ only in which ELF sits at the kernel's
  first-program path.  `run_load` boots with four CPUs; `run_shell_scripted`
  types a fixed script into the serial line.
- `scripts/verify.sh` p2 boots each bootable machine three times (the required
  boot, the load boot and the interactive shell boot) plus the x86_64 hotplug
  run.  `VERIFY_NO_BOOT`, `VERIFY_NO_LOAD` and `VERIFY_NO_SHELL` decline their
  steps and print that they did.  p3 adds the foreign format judges.
- `docs/fmts/testing.md` states the principle this RFC keeps: a property a host
  test reaches without a boot belongs in the crate, and the boot is for what a
  host cannot reach.  Its closing section also describes an older tier layout;
  updating it is part of implementing this RFC.
- The native ABI exposes no call that starts a process as a different uid or
  changes one: `GetUid` and `GetGid` read, `SpawnProcess` does not name an
  owner.  Every program a boot starts so far runs as root.

## Design

### One guest program, one boot, named cases

The suite is a new native program, `systest`, built from a small crate under
`apps/` and placed at the first-program path by a new build mode beside `Load`
and `Shell`.  It runs the same sequential shape on every machine with an
image, with the normal boot's CPU count rather than the load boot's four:
what it tests is user-visible behaviour of the whole path, and contention is
the load program's subject, not this one's.

Each case is a function that returns pass or a reason token.  A case:

- writes its begin line in one debug call, runs its scenario, writes exactly
  one terminal line in one debug call, and never lets two cases interleave
  verdicts;
- works in a path of its own under `/tmp`, and removes it on the way out, so
  a failure in one case cannot make the next one fail for the wrong reason;
- is bounded by a fixed amount of work and a monotonic watchdog, and never
  turns a duration into a pass or fail condition;
- leaves the program running when it fails, so the summary still reports every
  case that ran and the failure names the case that broke.

The line vocabulary is exactly RFC 0032's, including the summary line.  That
is a decision, not a coincidence: the host matcher, `check_cases`, is already
tested against missing begin lines, missing terminals, duplicates and wrong
summary counts, and a new vocabulary would be a second matcher to test.  The
program prints the same `protofire: case ...` and `protofire: cases <ran> of
<expected> passed` lines, and the host passes a different named list to the
same matcher.  A guest that drops a case, renames one or runs one its gate did
not name fails on the count or the missing line, the same way a load case does.

### Suites and where they run

**`quick`** is the p2 suite.  Its target is a guest time of at most about ten
seconds per image and a fixed, small case list that covers the cross-boundary
paths that exist on every machine:

- process lifecycle: fork, a child's exit status observed by its parent, and a
  spawned program;
- file round trip: create, write across a block boundary, read back, extend,
  truncate, stat;
- directory round trip: make, list, rename, remove, and the refusal when a
  directory still holds children;
- IPC round trip: a pipe's bytes and a shared-memory region created, written,
  read and removed;
- error arguments: bad pointers, short records, invalid lengths and closed
  descriptors returned as errors while the caller keeps running;
- metadata records: permission and timestamp records for a file the caller
  owns, through each public call shape.

The exact list and iteration bounds are still open; they are settled by a
measurement on each image before the gate step is fixed, the way the load
program's counts were calibrated rather than guessed.

**`full`** is the p3 suite: the same program with cases that are bounded but
slower or leave more state behind, for example creating and removing many
files, exercising exhaustion of descriptors or memory through the public
calls, and larger sequential writes.  It is a separate named list on the same
boot shape, not a second program.

**Persistence across reboot** is host-orchestrated rather than a single guest
case: a host command boots a machine on a writable volume, runs one case that
writes and syncs, reboots the same volume, and runs a case that reads back.
Which machines have a writable volume to keep across two boots is an open
question; a machine without one runs no persistence case and does not report a
vacuous pass.

**Shell scenarios do not get a new boot.**  The interactive shell boot in
`check_shell` already types a script at the serial line and compares answers;
scenarios that need the shell (built-ins, pipes, redirections, record commands
and error messages) are added there as additional commands and expected
answers.  The boot already happens, so the extra cost is the guest time of the
commands themselves.

### Host entry point

`xtask` gains a `system-test` subcommand:

- `--machine` names the image, as every other boot command does;
- `--suite` is `quick` (the default) or `full`;
- `--timeout` is the outer host deadline, as for `check-shell` and `check-load`.

It builds the image variant, boots it through the same QEMU harness, and reads
the log through the same `cases::check_cases` with the machine's expected list
for that suite.  On success it prints each named case's verdict, as
`check-load` does, because a green summary alone cannot say which cases were
read.  On failure it names the failing case and its reason before the log is
shown.

### Cost in the gate

- **p0 and p1 do not change.**  No boot runs there; no system case runs on the
  host.  The new crate's host tests join the existing per-crate test step at no
  meaningful cost.
- **p2 gains one boot per bootable machine.**  Today p2 boots each of four
  machines three times (required lines, load, shell); a quick system boot makes
  that four.  The new boot is deliberately shorter than the load boot: no
  contention, no four-CPU workload, fixed small cases.  Expect the wall-time
  growth to be one short boot per image, on the order of a few seconds per
  image on a normal host, measured before the step is enabled and recorded in
  the implementing commit.  If a machine's quick suite cannot hold the bound,
  the case moves to `full` rather than the suite slowing p2.
- **p3 gains the full suite**, where heavier cases already sit beside the
  foreign judges.
- **Declining is visible.**  `VERIFY_NO_SYSTEM=1` skips the system boots and
  prints that it declined, matching the existing flags; a run that started no
  image does not print a pass.
- **No retries.**  A case that fails fails; a gate that retried until green
  would hide exactly the race-conditioned defects system cases are meant to
  keep.

## Alternatives

**Add the cases to `apps/load`.**  The load program is four CPUs of
contention with concurrent cases and a minutes-scale deadline; its four cases
are about the scheduler, allocator and path cache under load.  A sequential
stateful scenario needs its own named list, its own small time bound and its
own failure attribution, and folding it into the load would make an unrelated
load regression read as a system-case failure.  Reusing the line vocabulary
gets the shared logic without sharing the program.

**Put everything in the interactive shell boot.**  Shell commands can check
user-visible shell behaviour but cannot call an arbitrary syscall, observe an
error token or exercise record boundaries directly; using the shell as the
system-test driver would test the shell's parser while trying to test the
kernel.  Shell scenarios belong in the shell boot; ABI and filesystem
scenarios belong in a ring-3 program.

**Drive QEMU from a host test framework.**  A host-side script can start QEMU
and read a log, which is what `xtask` already does.  Replacing it with Python
or another framework would add a dependency, duplicate the build and UART
handling, and move assertions out of the tested matcher in
`tools/xtask/src/gate.rs`.  The tree's existing rule is that gate decisions are
code with their own tests.

**Add a p4 tier.**  The tiers accumulate and describe speed against
confidence; a fourth tier would be a place a check can live and never be run.
Quick system cases belong where the boots already run, p2, and heavier ones
where the slow checks already run, p3.

**Reuse a Linux conformance suite.**  `docs/fmts/syscall-abi.md` fixes a native
ABI; there is no Linux syscall layer for a Linux suite to exercise, and the
project does not serve another system's interface.

## Drawbacks

- p2 gets slower by roughly one short boot per image.  The cost is bounded and
  measured, not free, and a slow quick case is moved to the full suite rather
  than accepted in the daily floor.
- The expected case names exist in two places, as they do for the load
  program: the guest's case list and the host's machine list.  The count and
  missing-line checks make drift a red gate, not a silent pass, but a rename
  is still two edits.
- Quick cases run sequentially and mostly with one caller, so they do not
  prove concurrent behaviour; the load boot and the host scheduler tests keep
  that job.  A case that passes once does not prove the absence of a race.
- A kernel panic or fault inside a case ends the boot and hides every later
  case; the boot log still names the case that began, and the gate reports the
  missing terminals.  This is the same failure shape RFC 0032 chose.
- Persistence across reboot needs a writable volume and a two-boot
  orchestration, so it cannot cover a machine that has no such volume.

## Compatibility and migration

No syscall number, record layout, on-disk format or shell syntax changes.  The
normal boot, load boot and shell boot images keep their current bytes for the
paths they already place; the system image is one more variant of the same
image builder.  A machine with no system case list would fail the gate rather
than pass silently, so adding a machine means adding its expected list.  The
interactive shell script grows, which changes only the script the gate types,
not the shell.  `docs/fmts/testing.md`, `docs/status.md` and the boot section
of `docs/roadmap.md` are updated when the step lands.

## How this is proven

- Host tests in the new program's decision logic cover the begin, pass, fail
  and summary line builders, the watchdog boundary and the rule that a failed
  case lets the next case run.
- Host tests in `tools/xtask` cover the new suite's expected list: a log
  missing a case, a log with an extra case and a log with a duplicate terminal
  each fail, and each verdict is printed.
- Mutation checks in a real boot: remove a case from the guest's list and the
  summary count fails; rename one and the missing case is named; make a case
  return early without its terminal and the gate names it; break one of the
  syscalls a case calls and that case, not an unrelated one, fails.
- The first quick boot on x86_64 did fail two cases before the patch landed:
  `metadata-records` reported `fault` and `error-arguments` reported `answer`
  because `FileTimestamps` had a handler and a table slot but no branch in the
  ring-3 argument decoder in `kernel/src/process/io/registry.rs`, so a program
  calling 207 got `NotImplemented`.  The decoder branch fixes it; the quick
  suite then passes on x86_64, aarch64, riscv64 and riscv64-aia, and the full
  suite passes on x86_64.
- Each quick case that guards a defect already fixed is checked to fail
  against the defect before it is accepted; a case that cannot fail is worse
  than no case.
- The p2 wall time on each image is measured before and after the step is
  enabled and recorded with the implementation, and `VERIFY_NO_SYSTEM=1` is
  run to show the declined line rather than a silent green.
- `sh scripts/verify.sh p2` and `p3` are green, and `scripts/check-crate-tests.sh`
  sees the new crate's tests without any crate losing a count.

## Unresolved questions

- The exact quick case list, per-case iteration bounds and the time each
  machine takes to run them; the ten-second target is a design bound, not a
  measurement yet.
- Whether a non-root caller can be produced with the current ABI.  `GetUid`
  and `GetGid` read and `SpawnProcess` names no owner, so a denial case may
  have to stay a host test, or wait for an ABI change of its own.
- Which machines can keep a writable volume across two boots, and where the
  persistence suite's image lives between them.
- Whether the line-composing helper currently inside the load program's logic
  becomes a small shared helper crate, or the short composer is repeated in
  `systest` to keep the two programs independent.
- Whether a generated capability manifest (syscall families and filesystem
  behaviours mapped to host tests, boot lines and system cases) should follow
  once the case names settle, and whether it should be a gate or a review
  table.
