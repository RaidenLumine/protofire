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
# `VERIFY_NO_BOOT=1 VERIFY_NO_LOAD=1 VERIFY_NO_SHELL=1 VERIFY_NO_JUDGES=1 sh
# scripts/verify.sh p3`, which is the release floor with the image step, both
# extra boots and the foreign judges declined, plus `scripts/check-commits.sh`
# over the pull request's commits.  The boot is left out because a runner is not this tree's
# development host: it may have no `qemu` installed, no `/dev/kvm`, and no
# budget for a TCG boot of four machine descriptions.  A tier that failed for
# a reason the tree cannot fix is a tier people stop reading.
#
# The boot is therefore still the contributor's, on the development host, and
# `VERIFY_NO_BOOT` prints a line when it is declined so a green CI run cannot be
# mistaken for a run that booted.  `AGENTS.md` and `CONTRIBUTING.md` both say a
# green CI is not the floor; this is the mechanism behind that sentence.
#
# The **foreign judges** are declined for that same reason and by their own
# switch: `VERIFY_NO_JUDGES=1`.  Each mounts a volume the format's own tool
# made, so each needs a tool a runner does not install -- `exfatprogs`,
# `btrfs-progs`, `e2fsprogs`, `xorriso`, `ntfs-3g`, `mtools`.  They run in the
# local p3 for the reason `scripts/check-exfat-image.sh`'s header gives: it
# found five defects the format's own suite could not, and a judge outside
# every gate runs once and then rots.
#
# The **load boot** is declined by its own switch, `VERIFY_NO_LOAD=1`, for the
# same host reason and one of its own: formatting the USB disk needs `mcopy`,
# which a runner does not install.  Measured: the first CI run of RFCs 0031
# and 0032 failed at `check-load --machine x86_64` with `mcopy is not
# installed`, after every static check and judge it could run had passed.
# A local p3 still runs it.
#
# The **interactive shell boot** is declined by `VERIFY_NO_SHELL=1` for the
# same host reason: it boots a machine, waits for the guest's keyboard and
# types at it, and none of that belongs on a runner with no QEMU.  The gate
# itself is in p3, so a development host still checks that the shell is
# reached and answers.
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

printf '==> ci: sh scripts/verify.sh p3 (boot, both extra boots and judges declined)\n'
VERIFY_NO_BOOT=1 VERIFY_NO_LOAD=1 VERIFY_NO_SHELL=1 VERIFY_NO_JUDGES=1 sh scripts/verify.sh p3

printf '==> ci: sh scripts/check-commits.sh\n'
sh scripts/check-commits.sh

printf 'ci: passed (the boot, both extra boots and judges were declined; run `sh scripts/verify.sh p3` on the development host)\n'
