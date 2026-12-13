# RFC 0031: Run a bounded multicore load in the gate

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-13
- **Supersedes:** none

## Summary

Add one native-ABI program, `apps/load`, to the boot image and a separate
`cargo xtask check-load` step to the release floor. The program runs a bounded,
concurrent exercise of file, process and memory calls across the CPUs the
machine actually has, and prints a verdict per case. The gate checks the
verdicts from one boot. This is the shape the contest's BuildStorm scores,
without its glibc toolchain, and it answers the two hot-path conclusions in
`docs/status.md` that were left provisional on a real workload.

## Motivation

The four boot images are checked in seconds. The only contention they create
is one pipe write waking one reader, on machines QEMU starts with two CPUs.
Every runtime defect this tree has found was found by a boot, but a boot this
short cannot find one that needs sustained pressure on the scheduler, the
frame pool or the path cache.

`docs/status.md`'s eight-core section says so in its own words. Five paths were
measured; five were left unchanged; two carry a condition: the `current_pid`
lock is to be revisited "with a real workload", and the scheduler scan "needs a
workload on this tree and an RFC, not a change made from a host proxy". RFC
0030 decided this tree does not run glibc rustc and cargo, so BuildStorm's own
binary cannot be that workload. The measurement is a host proxy and says so.

The contest's BuildStorm still offers something worth taking: its load shape.
It runs on eight cores (riscv64) or twelve (loongarch64), compiles for roughly
twenty-seven minutes, and is scored on elapsed time. The useful half is the
first two properties, a long run under real multicore contention, and not the
third. A bounded native load gives this tree evidence about its own hot paths
instead of a proxy's.

## Current state

- `Machine::qemu_arguments` in `tools/xtask/src/machine.rs` starts every boot
  with `-smp 2`. `MAX_SECONDARY_HARTS` is 4 on x86_64 and aarch64, so
  `kernel/src/per_cpu.rs`'s `MAX_CPUS` is 5: two to five CPUs are available
  without a new architecture change. riscv64 uses the same boot/secondary
  arrangement.
- `Cargo.toml` lists `apps/init`, `apps/shell` and `apps/service_manager` as
  workspace members. `tools/xtask/src/build.rs` compiles each through
  `build_program`, places the bytes in the image, and `INIT_PATH` names
  `/system/bin/init` as the program the kernel execs.
- `user_abi/src/lib.rs` exposes the native calls a load needs: `SYS_FORK`,
  `SYS_SPAWN_PROCESS`, `SYS_WAIT_PROCESS_OF`, `SYS_MMAP`, the file calls, and
  `SYS_WRITE_DEBUG`. No Linux number or errno is involved.
- `tools/xtask/src/gate.rs` matches a boot log with required, controller,
  nonzero, calibrated-range, repeated, paired and absent rows. `build::run`
  waits one host deadline; `scripts/verify.sh` passes 180 seconds. The kernel
  halts rather than exiting, so the deadline is not itself the verdict.
- RFC 0030 fixes the native ABI and records that contest compatibility belongs
  to Ciallo. `docs/roadmap.md` records that all ten levels are done and that a
  new target needs a new RFC. This is that RFC.

## Design

Add one program and one gate step, and keep them out of the short boot.

1. **The program.** A new native program, `apps/load/src/main.rs`, becomes a
   fourth workspace member and is built and placed by `build_program` beside
   the other three. It is a
   ring-3 native program: every call goes through `user_abi`, and it uses no
   Linux number, `PT_INTERP`, glibc header or contest fixture. It runs a fixed
   list of named cases, each with a bounded loop:
   - `fork-wait`: fork a child, have it write a byte into a shared page,
     wait for it, read the byte back; repeat with a fixed count.
   - `file-roundtrip`: create a file, write, read back, stat, rename, remove,
     in a directory the load owns.
   - `path-walk`: create many small files, then list and look them up, so the
     path and `read_dir` loops in `fs/src/pyrofs/` are actually walked.
   - `alloc-churn`: mmap and write pages, then unmap, on several tasks at once.

   Each case prints a begin line and one terminal line with a verdict. RFC
   0032 defines the line shape and the per-case watchdog. A case that cannot
   finish uses its own bounded counter and prints a failure rather than
   spinning for ever.

2. **The step.** A new `cargo xtask check-load --machine <m>` command in
   `tools/xtask/src/` boots the same image with a longer host deadline and
   applies the case verdicts from RFC 0032 to that one boot's log. It is added
   to `verify.sh`'s p3 release floor, next to the foreign judges, with a
   `VERIFY_NO_LOAD=1` opt-out for runners that cannot spare the time. `p0`
   through `p2` keep their present meaning, and the normal `check` boot stays
   seconds long. A caller may run `check-load` alone for one machine.

3. **The CPUs.** The load uses the CPUs the machine was given, not a fixed
   eight. `qemu_arguments` gives the load boot `-smp 4` where the machine can
   start four secondary harts, and keeps `-smp 2` for the short boot. The
   program asks the kernel how many CPUs are online and spawns work for each
   one it is told about; it does not assume a count. Evidence is per machine:
   a machine that reports two CPUs has two workers, and its passing verdict
   says the loop ran on two, not that it ran on eight.

4. **The boundary.** No score, no baseline comparison of elapsed time between
   machines, and no target number in a gate range. The load produces pass or
   fail per named case and a count of cases that ran. It does not change an
   ABI, a disk format, a syscall number or an existing required line. The
   scratch files it creates live under a path of its own and are removed by
   the case that made them; a boot that leaves them behind is a failure to
   clean up, not a fixture the next boot may reuse.

## Alternatives

1. **Boot the contest's BuildStorm image and score compile time.** This is the
   strongest-looking option and the one RFC 0030 refuses. It needs glibc,
   rustc, cargo and a `PT_INTERP` loader this tree deliberately does not
   serve; adding them is a subsystem and a second ABI, not a gate step. It
   would also make a time number the target, which `docs/roadmap.md` records
   as a decision not to do. Rejected.

2. **Keep only the host proxy.** It is cheap and already written, and it
   reproduces loop shapes faithfully. But it never enters this kernel's
   scheduler, allocator lock or filesystem, so it cannot promote either
   provisional hot-path conclusion. Kept as a cheap complement, rejected as
   the answer.

3. **Extend the existing boot's three programs with a long loop.** This would
   make every p1 boot a minutes-long run and move the calibrated rows in
   `Machine::baseline_rows`, which RFC 0029 set from five short boots. One
   program that sleeps too long would then hide a boot failure. Rejected.

4. **Add a new tier between p1 and p2.** The tiers accumulate, and a new tier
   would need its own meaning in README, AGENTS.md and every check script's
   documentation. A separate step inside p3 with an opt-out says the same
   thing with one new command rather than a new level of the ladder. Rejected.

## Drawbacks

Full p3 becomes minutes longer per machine, four machines in total, on top of
the boots and the eleven foreign judges. The opt-out keeps CI from paying
that, which also means a broken load can pass a CI gate; the trade is stated
here rather than hidden. The load adds a fourth app crate and new lines in
the serial vocabulary, and its case counts must be calibrated once and then
held fixed. A program that runs on four CPUs in QEMU still cannot reproduce an
eight-core host, so the scheduler conclusion stays conditional on the load's
shape rather than becoming universal.

## Compatibility and migration

Nothing already shipped moves. No ABI, syscall number, disk format, boot
line, required row or baseline range changes; the short boot and its log stay
byte-for-byte the same. The image gains one program, which is additive. A tree
with the program built but the gate step not yet enabled is valid: no case
verdicts are required until `check-load` runs. A tree with the gate step
enabled but the program missing fails with an empty log rather than passing
on absent evidence. `VERIFY_NO_LOAD=1` prints that it declined, so a green
line from a run that skipped the load does not read like one that ran it.

## How this is proven

This RFC proposes a mechanism, so its evidence is the mechanism running.

- The new program at `apps/load/src/main.rs` has host unit tests for each case's
  bounded loop and for the cleanup path; those tests run in p0 through
  `cargo test --workspace`.
- `cargo xtask check-load --machine <m>` is run once for each of x86_64,
  aarch64, riscv64 and riscv64-aia, and the RFC's record quotes the case
  verdict lines from one boot per machine, not a summary assembled across
  runs.
- A mutation is required: remove one case's terminal line from a fixture log
  and show the matcher failing with that case named, so the check is known to
  be able to fail.
- `sh scripts/verify.sh p3` passes with the step enabled, and a run with
  `VERIFY_NO_LOAD=1` prints that it declined. The eight-core host proxy and
  its raw lines stay in `docs/status.md` as the cheaper complement.

## Unresolved questions

- The fixed count per case is to be measured on one boot per machine and then
  set with headroom, in the way RFC 0029 calibrated the existing ranges. A
  count chosen before that measurement would be a guess.
- Whether CI can afford the step is a runner-time decision. It is declined by
  default here until a machine is named that runs it.
- Whether the load boot should ever use more than four secondary harts is left
  open. Raising `MAX_SECONDARY_HARTS` changes stack and BSS layout and needs
  its own three-machine boot evidence and an argument against the record in
  `docs/roadmap.md`.
