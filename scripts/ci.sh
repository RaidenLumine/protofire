#!/usr/bin/env sh
# File: scripts/ci.sh
# Purpose: The continuous integration run, as a command a person can repeat.
#
# ## What this is
#
# CI runs this script and nothing else.  The workflow that calls it is four
# lines, and that is deliberate: a rule that exists only inside a YAML file is a
# rule no local command can reproduce, so the two drift and the one a
# contributor can run is the one that stops being updated.  Everything here is
# spelled as a command in this tree.
#
# ## What it runs, and what it leaves out
#
# `sh scripts/verify.sh p1`, the static release tier, plus
# `scripts/check-commits.sh` over the pull request's commits.  The tiers made
# `p0` the daily floor and moved rustdoc, clippy and the remaining target
# builds to `p1`; CI keeps those static release checks.
#
# CI does not reach `p2` or `p3`.  A runner is not this tree's development
# host: it may have no `qemu` installed, no `/dev/kvm`, and no budget for a TCG
# boot of four machine descriptions.  The boot is therefore still the
# contributor's, on the development host.  A tier that failed for a reason the
# tree cannot fix is a tier people stop reading.
#
# The **load boot** and the **interactive shell boot** are boot-tier steps in
# `p2` and are left to the same host.  `p2` can decline them with
# `VERIFY_NO_LOAD=1` and `VERIFY_NO_SHELL=1`, and the decline prints a line.
#
# The **foreign judges** are also left to the contributor's `p3`.  Each mounts
# a volume the format's own tool made, so each needs a tool a runner does not
# install: `exfatprogs`, `btrfs-progs`, `e2fsprogs`, `xorriso`, `ntfs-3g`,
# `mtools`.  They run in the local full gate for the reason
# `scripts/check-exfat-image.sh`'s header gives: it found five defects the
# format's own suite could not, and a judge outside every gate runs once and
# then rots.
#
# ## The range
#
# `scripts/check-commits.sh` chooses its own range: `origin/master..HEAD` when
# that ref resolves, and `HEAD` with a note when it does not.  A CI checkout
# that fetched one commit therefore still checks the commit it has, and says
# which range it checked.
#
# Usage:
#   sh scripts/ci.sh

set -eu

cd "$(dirname "$0")/.."

printf '==> ci: sh scripts/verify.sh p1 (static release tier)\n'
sh scripts/verify.sh p1

printf '==> ci: sh scripts/check-commits.sh\n'
sh scripts/check-commits.sh

printf 'ci: passed (p1 is the static release tier; run `sh scripts/verify.sh p2` and `p3` on the development host)\n'
