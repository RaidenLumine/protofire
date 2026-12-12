# RFC 0029: Close the boot-evidence gaps

- **Status:** Accepted
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-12
- **Supersedes:** none

## Summary

Issue 7 found four kinds of boot evidence that a reader could not re-check:
one missing machine line, synthetic filesystem nodes whose reads were only
counted, boot logs that were never archived, and counters that were only
required to be nonzero. The machine line is already covered by a required
row. This decision states how the other three become checkable: content
checks on named nodes, archived logs used as matcher fixtures, and narrow
counter ranges added only where repeated boots prove they are stable.

## Motivation

`docs/status.md` records that `/proc/uptime` and `/proc/processes` have no
boot line, and that `/service` and `/dev` only prove a nonzero listing. A
view that listed the wrong names or served stale bytes would still pass.

`tools/xtask/src/gate.rs` records two required lines that went missing in
past boots. The failure paths have unit tests, but no archived log proves
that the literal in an expected row is reachable by the matcher that reads
a real boot.

`docs/roadmap.md` says the counters are only checked for being nonzero. A
count that drifts by an order of magnitude is still nonzero, so the gate
cannot tell a changed machine from a changed kernel.

## Current state

- `/proc/version` is already read and compared with the ABI's version, and
  the outcome is a required boot line. The other three `/proc` nodes have
  no boot line.
- `read_the_service` counts `/service`, and `read_the_virtual` counts
  `/dev`. Neither reads a file inside either view.
- Four machines boot under `xtask check`; each has a list of exact and
  prefix required rows, paired rows, repeated rows and nonzero counts.
- The gate adapter has unit tests for `expect_line` and
  `expect_line_prefix`, but no test feeds a captured log to the machine's
  whole required list.
- No boot log is tracked in the tree. Logs made during development live in
  `/tmp` and disappear.

## Design

### 1. Content checks on four nodes

The boot reads four nodes through the mounted namespace and prints one
fixed outcome line for each. The bytes are checked against a fact from
another part of the kernel, not against the bytes the filesystem just
served, so a view that agrees with itself cannot pass:

| Node | Independent fact | Outcome line |
|---|---|---|
| `/proc/uptime` | parses as a decimal tick count above zero with a trailing newline | `protofire: /proc/uptime reads a tick count` |
| `/proc/processes` | equals `scheduler::process_listing().len()` | `protofire: /proc/processes reads the task count` |
| `/service/clock/state` | equals the service table's frozen state | `protofire: /service/clock/state reads frozen` |
| `/dev/<first device>/mode` | is one of the two mode literals the view can serve | `protofire: /dev mode reads a known value` |

The four outcome lines are added to every machine's required rows. A
failed content check prints a distinct line naming the node and the fact
it disagreed with; that line is not required, so a failing boot cannot be
mistaken for a matching one.

This does not add a syscall or change an ABI. The reads use the same
namespace lookup a boot already uses for `/proc/version`.

### 2. Archived logs as matcher fixtures

One real boot log per machine is tracked under the gate adapter. A unit
test includes each log with `include_str!`, walks that machine's exact and
prefix required rows with the same matchers `check` uses, and fails on
the row and the log that do not match. Controller rows are included too,
so a machine's own tree is covered alongside the shared lines.

The fixture is a capture, not a golden log: a value that legitimately
changes between boots stays where the matcher asks for a prefix, and the
fixture is re-captured when an expected row changes. The test answers one
question only, whether the literal a gate requires is reachable by the
matcher that reads a boot. It does not replace booting the machine.

### 3. Counter baselines with tolerance

A machine may name a counter row as `(line prefix, low, high)`. The gate
parses the decimal value after the prefix and fails if it falls outside
the inclusive range. A row is added only after five consecutive boots of
that machine stay inside it, and the range keeps at least twenty percent
headroom on each side of the observed values. A counter whose five boots
cannot satisfy that is left as a nonzero row and named in `docs/roadmap.md`
as still uncalibrated.

The ranges are per machine and next to the other expected rows, because
the values are properties of an image rather than of the gate. A range is
never widened to make a red gate pass; widening one is a change to the
machine's evidence and has to say why in the commit.

### Wiring and prose

The four content rows land with their matchers in one commit. The logs
and fixture test land in a second commit after those rows are live. A
baseline row lands in its own commit once its five boots have been
measured, with the five values in the message.

`docs/status.md` changes the two "no boot line" statements to name the
new rows, and `docs/roadmap.md` records which counters remain uncalibrated
rather than implying all of them now have baselines.

## Alternatives

1. **Require exact process names in `/proc/processes`.** Rejected: the
   node serves a count, not a table. Asking for names would change what
   the node means, which is a different decision from making its current
   answer checkable.
2. **Trust the filesystem's own constant for `/proc/version`-style
   checks.** Rejected: the first version of that line compared the bytes
   with the producer's constant and passed on a deliberately wrong build.
   Every check needs a fact from outside the view it checks.
3. **Store only one shared boot log.** Rejected: a machine's own rows are
   not asserted on the other three, so one log could not answer whether
   every required literal was reachable.
4. **Assert exact counter values.** Rejected: timing and device order
   vary between boots; five calibrated runs would become a flaky gate the
   first time a host was busier. A range with stated headroom answers the
   drift question without that flakiness.
5. **Drop nonzero counters that have no stable range.** Rejected: a
   nonzero counter still proves the step ran; only the drift question is
   open, and removing the row would lose the proof already there.

## Drawbacks

Four more serial lines per boot add a little output and four more rows to
every machine's required list. The `/dev` check names the first device a
listing gives, so a machine with no devices still prints the failure line
and cannot pass; that is deliberate, because a boot that mounts `/dev`
with nothing behind it is the case the row exists to catch.

Archived logs make the tree larger and go stale when an expected line
changes. The fixture test fails loudly at that point, which is the
intended signal: a required literal that no captured boot can produce is
a gate assertion nobody has proven reachable.

Counter ranges need calibration on the machine that will run the gate.
A developer on a much slower host may see a value outside a range that
was stable on the calibration host; the five-run rule and the headroom
reduce that risk but do not remove it. An uncalibrated counter stays a
nonzero row rather than acquiring a guessed range.

## Compatibility and migration

No ABI, disk format, syscall or machine-set change. The four new lines
are boot output, so every required-row count grows; the rows are added in
the same commit that makes the kernel print them. The fixture logs are
new files under the gate adapter and are not read by the boot. The
baseline check is additive and starts with no rows until measured.

## How this is proven

- For each node, a planted wrong byte is refused before the clean boot
  passes; the mutation is described in the commit that adds the row.
- The fixture test is run by `cargo test -p xtask` and refuses a log with
  one required literal removed.
- Five consecutive boots are captured before any baseline row is added;
  the values and the chosen range are printed in the baseline commit.
- `sh scripts/verify.sh p3` passes after each commit, and
  `sh scripts/check-commits.sh` passes over the whole series.
- `git diff --check` is clean.

## Unresolved questions

- Whether counters that cannot be calibrated should be removed from
  `nonzero_lines()` is left open. This decision keeps them as they are.
