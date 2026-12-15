# RFC 0041: Make the quick gate the daily floor

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-16
- **Supersedes:** none

## Summary

`sh scripts/verify.sh p3` is the release floor, but a release floor is not a
daily gate: on this tree a warm `p0` before this change took about 103 seconds
and a full `p3` took roughly half an hour with boots and judges.  This RFC makes
`p0` the daily floor and moves the expensive steps up: `p1` is the static
release tier (`cargo doc`, clippy and the other kernel targets), `p2` is the
boot release tier (every machine boot, hotplug, load and shell), and `p3` is
the full release floor (the foreign judges).  No assertion is removed or made
weaker; it only moves to the tier that asks for it.

## Motivation

A gate people avoid is a gate that rots.  The previous tier split put rustdoc,
all three kernel targets, clippy, all four boots, the load boot, the shell boot
and the eleven foreign judges behind `p3`, so a one-line change paid for the
whole release apparatus before it could be reviewed.  The cost was dominated by
separate compiler modes: `cargo doc` and `cargo clippy` each build the workspace
again, and the boot tiers start QEMU.  The cheap checks and the tests did not
need to wait behind them.

Two script costs were already reduced before this change: `check_source_headers`
now runs in one Python pass instead of four `sed` processes per file (about 62
seconds to about 1 second on a warm tree), and `check-crate-tests.sh` counts
from `cargo test -- --list` instead of executing every test a second time.
Those changes make `p0` cheap; they do not change which tier owns each check.

## Current state

`scripts/verify.sh` defines four accumulating tiers.  `p0` runs the source,
document and commit invariants, `cargo xtask check-justfile`, `cargo doc`,
`cargo build --workspace`, all three target builds and `cargo test --workspace`.
`p1` adds the four `xtask check` boots and the x86_64 hotplug run.  `p2` adds the
six ratchet scripts.  `p3` adds clippy in four configurations, the four
`xtask check-load` boots, the four `xtask check-shell` boots and the eleven
foreign judges.  `scripts/ci.sh` runs `p3` with every boot and judge declined.
`AGENTS.md`, `CONTRIBUTING.md`, `README.md` and `justfile` all describe that
division.

## Design

The tiers stay cumulative and keep their names.  The expensive steps move up,
and the ratchets move down to the daily floor.

- **`p0`, the daily floor and default**: formatting, source headers, comment
  punctuation, markers, document citations, licences, the documentation
  inventory, the maintainer map, RFC invariants, commit messages, the justfile
  rule, every crate's tests, the six ratchet scripts, and one bare-metal build
  for `x86_64-unknown-none`.  A separate `cargo build --workspace` is dropped
  because `cargo test --workspace` compiles every workspace member.
- **`p1`, the static release tier**: `cargo doc --workspace`, clippy on the host
  and each bare-metal target with `--all-features`, and the aarch64 and riscv64
  kernel builds.  CI runs this tier plus `scripts/check-commits.sh`.
- **`p2`, the boot release tier**: `cargo xtask check --machine <machine>` for
  every image, the x86_64 hotplug run, `cargo xtask check-load` for every image
  and `cargo xtask check-shell` for every image.  `VERIFY_NO_BOOT=1`,
  `VERIFY_NO_LOAD=1` and `VERIFY_NO_SHELL=1` decline their steps and print the
  decline.
- **`p3`, the full release floor**: the eleven foreign judges, declined by
  `VERIFY_NO_JUDGES=1` with the same printed line.

`justfile` keeps four aliases, and their descriptions say which tier each one
runs.  `scripts/ci.sh` no longer passes decline switches to `p3`; it runs `p1`,
which never boots, and prints that the boot and judge tiers belong to the
development host.  `VERIFY_TIMING=1` keeps working on every tier and reports
seconds at each step, so the next cost decision is measured rather than
guessed.

## Alternatives

- **Keep `p3` as the floor and only optimize scripts.**  The script costs were
  worth fixing and were fixed, but the remaining time is separate rustdoc and
  clippy builds and boot runs.  A faster `p0` would still be gated by them.
- **Select checks from the changed files.**  Faster in theory, but a ratchet
  and a cross-crate dependency are exactly what a diff-local gate misses, and
  the selector would itself need tests and a policy.
- **Drop `cargo doc`, clippy, the load boot or the judges from the release
  tier.**  Each found a defect no other step found, including five exFAT
  defects, the doc-link break and the load-path defects recorded in
  `docs/status.md`.  They stay in a release tier rather than being deleted.
- **Leave the tiers as they are and tell contributors to skip `p3`.**  A gate
  that is skipped by advice rather than by construction is the state this RFC
  exists to remove.

## Drawbacks

A contributor who runs only the default `p0` does not get rustdoc or clippy
failures before opening a pull request.  CI runs `p1` and reports them, but
later than a local pre-push run would.  A release claim must name the tier it
ran: `p0` is the daily floor, `p1` the static release, `p2` the boot release
and `p3` the full floor.

## Compatibility and migration

The tier names keep their meaning as thresholds: `p3` still means every check
and still passes when it passed before.  Only the default (`p0`) and the
membership of each tier change.  The documents and scripts that state the tiers
move in the same change: `AGENTS.md`, `CONTRIBUTING.md`, `README.md`,
`scripts/verify.sh`, `scripts/ci.sh`, `.github/workflows/ci.yml`, `justfile`
and the status notes that name the load and shell boot tiers.  No on-disk
format, syscall ABI or machine image changes.

## How this is proven

- `sh scripts/verify.sh` runs the p0 daily floor and passes with the six
  ratchets and the single x86_64 kernel build included.
- `sh scripts/verify.sh p1` runs p0 plus rustdoc, clippy in four configurations
  and the remaining two kernel targets, and passes.
- `sh scripts/verify.sh p2` with `VERIFY_NO_BOOT=1 VERIFY_NO_LOAD=1
  VERIFY_NO_SHELL=1` reaches all three decline lines and passes; earlier full
  p3 boots on 2026-12-15 already exercised every boot step now in `p2`.
- `sh scripts/verify.sh p3` with `VERIFY_NO_JUDGES=1` reaches the judge decline
  line, and the full p3 run on 2026-12-15 included every judge now in `p3`.
- `just verify`, `just verify-p1`, `just verify-p2` and `just verify-p3` pass
  the justfile alias check and name their tiers in `just --list`.

## Unresolved questions

None.
