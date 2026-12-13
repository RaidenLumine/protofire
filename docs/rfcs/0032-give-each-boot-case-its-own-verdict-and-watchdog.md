# RFC 0032: Give each boot case its own verdict and watchdog

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-13
- **Supersedes:** none

## Summary

Add one evidence type to the boot gate: a set of named cases, each with a begin
line, one terminal pass-or-fail line, and a per-case watchdog owned by the
program that runs it. The gate requires a pass verdict for every named case and
a count of cases that ran. It does not score elapsed time, compare times
between machines, or promote a duration into a gate range. This is the shape
the contest's CAgent runner uses, with its scoring half removed, and it is the
vocabulary RFC 0031's load program will speak.

## Motivation

`tools/xtask/src/gate.rs` is all-or-nothing. It walks required rows, nonzero
rows, calibrated ranges, repeated, paired and absent rows, and on the first
miss it dumps the log and stops. For a boot of seconds that is enough: one
line names the missing step. For a run of minutes with several cases contending
for the same CPUs, it is not. One case that hangs before its last line makes
the gate fail with a wall of text and no answer to the only useful question,
which case.

The contest's CAgent runner answers that question with a shape worth taking:
each named case runs as its own item, gets its own timeout, and prints
`testcase <name> pass|reject <ms>`. The judge turns that into a per-item
verdict. The part to take is the itemised verdict and the itemised watchdog.
The part not to take is the bonus: CAgent adds ten percent when elapsed time is
under half the timeout, and BuildStorm gives 120 of 200 points to a compile
clock. `docs/roadmap.md`'s "Decisions not to" records why this tree does not
serve a number, and RFC 0030's boundary keeps contest scoring in Ciallo.

There is a second, smaller reason. A single whole-log matcher cannot say
whether a case ran at all. A program that returned early, or a case that was
never wired in, leaves the gate green if the other required lines are present.
This tree's recurring defect is code written, wired and never executed; a count
of cases that ran is the check that names it.

## Current state

- `Machine` in `tools/xtask/src/machine.rs` owns every evidence list:
  `required_lines`, `controller_rows`, `nonzero_lines`, `baseline_rows`,
  `repeated_lines`, `paired_lines`, `absent_lines`. Each answers one question
  about one serial log. None answers "which case failed".
- `gate::check` in `tools/xtask/src/gate.rs` consumes one `Boot.log` and loops
  over those lists. `expect_line` compares whole lines after trimming `\r`.
  A count is read by `leading_count` when a row needs one, which is how
  nonzero and calibrated-range rows work.
- `build::run` in `tools/xtask/src/build.rs` waits one host deadline.
  `scripts/verify.sh` passes 180 seconds. The kernel halts instead of exiting,
  so reaching the deadline is not by itself a verdict.
- RFC 0031 proposes `apps/load`, a native program with named cases, and names
  this RFC as the definition of its line shape and watchdog. No such program or
  case vocabulary exists in the tree today.
- `CLOCK_MONOTONIC` is already a native constant in `user_abi/src/lib.rs`, so a
  ring-3 program can measure its own case without a new call.

## Design

### The line vocabulary

Three lines, each written by one complete call to `WriteDebug` from the program
that owns the case, so a line cannot be assembled from fragments that another
task interleaves:

```
protofire: case <name> begin
protofire: case <name> pass
protofire: case <name> fail <reason>
protofire: cases <ran> of <expected> passed
```

`<name>` is a token with no spaces, taken from the program's fixed case list.
`<reason>` is one token from a fixed set: `timeout`, `answer`, `fault`, or
`cleanup`. The gate does not interpret the reason; it names it in the failure
message so a reader can tell a stalled case from a wrong answer.

A case may print its begin line when it starts and exactly one terminal line
when it ends. Nothing between the two is required. The summary is printed once
after all cases have reached a terminal line, or after the program gives up on
one.

### The watchdog

Each case has a watchdog budget owned by the program, not by the gate. The
program checks the native monotonic clock at its loop bound and, if the budget
is gone before the case's own condition is met, prints `fail timeout` and moves
to the next case. A case with a broken clock or a call that never returns is
not rescued by that check; the host deadline ends the boot, and the gate fails
on the missing terminal line with that case named. The two layers answer
different questions: the program's budget says "this case gave up", and the
missing line plus the host deadline says "this case never came back".

The budget is a correctness bound, not a score. No line carries an elapsed
number, no row in `Machine` carries a budget, and no gate compares one case's
duration with another's or with a previous boot. There is nothing to reward
and nothing to game. A reader who wants a duration measures it with the tools
already described in `docs/status.md`, outside the gate.

### The gate matcher

Add one method to `Machine`, `timed_cases()`, returning a per-machine list of
case names and the expected count. The check runs after the existing rows and
applies to the same single boot log:

1. For each name, require its begin line and exactly one terminal line. A
   second terminal line is a failure, because a case that reports twice is a
   case whose verdict cannot be trusted.
2. Require the terminal line to be `pass`. A `fail` line fails the check with
   the case name and reason quoted from that line.
3. Require the summary count to equal the number of names in the list. More
   means a case reported that the gate did not name; fewer means a case was
   dropped, which is the never-executed defect this shape is for.
4. Write the verdicts into the failure message, one line per case, so the
   reader sees which cases passed before the one that did not. Dump the whole
   log only after that summary, not instead of it.

The matcher has host unit tests in `tools/xtask/src/gate/` against fixture logs:
all pass, one `fail`, a begin with no terminal, a duplicated terminal, a wrong
summary count, and an empty log. A test that only feeds a green log cannot show
the matcher can fail.

### What stays

All existing evidence lists and matchers keep their meaning and their order.
A machine that has no `timed_cases` rows is checked exactly as today; the new
rows are additive and are only required of a boot that runs a case program.
The host deadline in `build::run`, the tier structure in `scripts/verify.sh`
and the foreign judges are untouched.

## Alternatives

1. **Score by elapsed time as CAgent and BuildStorm do.** This reads like a
   way to make performance visible, and it is the one not taken. A score turns
   the clock into the target: a case can pass faster by doing less, and two
   machines with different CPU counts stop being comparable. It also puts a
   number in a gate that `docs/roadmap.md` refuses to serve, and repeats on
   this tree a contest rule whose full cost Ciallo already measures. Rejected.

2. **Keep one whole-log verdict and let the reader grep the log.** That is
   today's behaviour, and it fails with a dump rather than a case name. A
   minutes-long boot with concurrent cases is exactly where the dump stops
   being useful. Rejected once a second class of boot exists.

3. **Parse case markers in a Python judge like the contest's.** The tree's
   own reason for writing the gate in Rust applies here: a marker parser in a
   shell or Python file is a string nothing tests, and it would duplicate the
   matcher already in `tools/xtask/src/gate.rs`. Rejected.

4. **Time each phase on the host between begin and end lines.** The host sees
   QEMU scheduling and serial buffering, not the kernel's case, and a phase
   that never ends would need the same missing-line rule anyway. It would also
   reintroduce a number that invites a target. Rejected.

## Drawbacks

The serial log gains three line forms that every reader must recognise, and
the gate gains another evidence list with its own fixtures. A per-case budget
is a constant that has to be set from a real run and then held fixed; set too
tight it fails a sound case on a slow runner, and set too loose it stops
catching a stall. The count assertion means adding a case to the program
requires changing the machine list in the same change, which is deliberate
coupling but more work than adding a line. Finally, a verdict vocabulary of
one token per failure cannot describe a subtle wrong answer; the raw log is
still where a reader goes after the named case.

## Compatibility and migration

No ABI, syscall number, disk format, boot line or existing evidence row
changes. A boot that runs no case program prints no case lines and is checked
exactly as before. A tree that builds the load program but has not enabled
`check-load` is valid; the same tree with `check-load` enabled but no case rows
has nothing to assert and must say so rather than pass. A machine that cannot
start enough CPUs to run the declared cases fails on the count row rather than
silently checking fewer. The opt-out in RFC 0031 prints that it declined, so a
green line from a skipped run does not read like one that checked cases.

## How this is proven

- The matcher's host unit tests cover all-pass, one fail, missing terminal,
  duplicated terminal, wrong count and empty log, with the failure message
  asserted to name the offending case.
- `cargo xtask check-load --machine <m>` is run for each bootable machine and
  the RFC record quotes the case verdict rows from one boot each.
- A mutation is required: remove one case's terminal line from a fixture and
  show the check failing with that case named.
- `sh scripts/verify.sh p3` passes with the step enabled and
  `sh scripts/check-docs.sh` resolves every path named here.

## Unresolved questions

- The exact budget per case is to be taken from the first real boot, with
  headroom, in the way RFC 0029 calibrated the existing ranges. A budget set
  before that boot would be a guess.
- Whether `fail <reason>` should carry a byte count or an instruction pointer
  is left open. The fixed reason token set is enough to name which case and
  which kind of failure; a richer shape is a later RFC if one case needs it.
