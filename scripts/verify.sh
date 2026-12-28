#!/usr/bin/env sh
# File: scripts/verify.sh
# Purpose: Run the tiered verification gate.
#
# ## The tiers
#
# RFC 0041 makes p0 the daily floor and moves the expensive steps up.  The
# tiers accumulate: each runs everything below it and adds its own, and moving
# a check to a later tier never makes it optional or weaker.
#
# p0 is the daily floor and the default: formatting, the source and document
# invariants (headers, punctuation, markers, citations, licences, inventory,
# maintainers, RFCs and commits), the justfile's one-line alias rule, every
# crate's tests, the six ratchet scripts, and the x86_64 kernel build.  It omits
# rustdoc and clippy because each rebuilds the workspace in a different mode.
#
# p1 is the static release tier: cargo doc, clippy in every configuration the
# tree builds (host and target, every declared feature), and the other two
# kernel targets.  CI runs this tier.
#
# p2 is the boot release tier: every machine with an image is started under
# QEMU and required to print its lines, the x86_64 stick is unplugged and comes
# back, the four-CPU load boots run, and the interactive shell boot types its
# script at each machine.  A tree that compiles and never runs is a tree whose
# boot path has not been exercised since the last change to it, and every
# defect this project has found in its own boot path was found by a boot.
#
# p3 is the full release floor: p2 plus the foreign judges, one per format,
# each mounting a volume the format's own tool made and handing the result to
# that tool's checker.
#
# Usage:
#   sh scripts/verify.sh            # p0, the daily floor
#   sh scripts/verify.sh p1         # p0 + static release checks
#   sh scripts/verify.sh p2         # p1 + every boot
#   sh scripts/verify.sh p3         # p2 + the foreign judges
#   VERIFY_TIER=p3 sh scripts/verify.sh
#   VERIFY_NO_BOOT=1 sh scripts/verify.sh p2   # the boot tier without images
#   VERIFY_NO_LOAD=1 sh scripts/verify.sh p2   # the boot tier without load boots
#   VERIFY_NO_SHELL=1 sh scripts/verify.sh p2  # the boot tier without shell boots
#   VERIFY_NO_SYSTEM=1 sh scripts/verify.sh p2  # the boot tier without system-test boots
#   VERIFY_NO_JUDGES=1 sh scripts/verify.sh p3 # the floor without a foreign judge
#   VERIFY_TIMING=1 sh scripts/verify.sh p3    # print elapsed seconds at each step

set -eu

cd "$(dirname "$0")/.."

VERIFY_TIER="${1:-${VERIFY_TIER:-p0}}"

case "$VERIFY_TIER" in
    p0|P0) VERIFY_TIER="p0" ;;
    p1|P1) VERIFY_TIER="p1" ;;
    p2|P2) VERIFY_TIER="p2" ;;
    p3|P3) VERIFY_TIER="p3" ;;
    *)
        printf 'unsupported tier: %s (one of p0, p1, p2, p3)\n' "$VERIFY_TIER" >&2
        exit 1
        ;;
esac

# The machines the static release tier lints and builds.  p0 builds x86_64 once
# to keep the bare-metal path honest; p1 lints all three and builds the other
# two.  A kernel that compiles for one architecture and not the others is a
# kernel whose architecture split is not finished, and the failure is cheapest
# to find here.
MACHINES="x86_64-unknown-none aarch64-unknown-none riscv64gc-unknown-none-elf"

# The machines with an image that boots, which is a subset of the ones that
# build.  A machine is added here when `cargo xtask check --machine` has
# required lines for it, and not before: `xtask` refuses a machine with no
# expected lines rather than passing a check that asserted nothing.
# riscv64 is in because its image boots: the OpenSBI hand-off, the device
# tree, the kernel's own page table and the heap are all exercised, and the
# machine's required lines are the evidence.
# `riscv64-aia` is the same image on a tree that names an APLIC and an IMSIC
# instead of a PLIC: the APLIC, the IMSIC and a PCI device's message are only
# exercised there, and a gate that booted only the PLIC machine called the
# whole AIA path implemented rather than verified.
BOOTABLE_MACHINES="x86_64 aarch64 riscv64 riscv64-aia"

# A caller can decline the boot, and the line p2 prints when it does is the
# difference between "the boot passed" and "the boot did not run".  A gate that
# boots has to keep that distinction visible: a log with no image in it and a
# log with a passing image in it otherwise read the same, and the second is the
# one a reader assumes.  A runner may have no QEMU and no `/dev/kvm`, so a
# caller can decline the boot; the development host runs p2 and p3 without it.
NO_BOOT="${VERIFY_NO_BOOT:-0}"

# The foreign judges are declined the same way the boot is, and for the same
# reason: they need tools a runner does not install.  The variable is read
# here so `run_p3` can name it; a development host runs the judges without it.
NO_JUDGES="${VERIFY_NO_JUDGES:-0}"

# The load boot is declined the same way: it runs four machines for minutes,
# which a runner may not spare.  The p2 line it prints names the decline, so a
# green run that never ran a load is not read as one that did.
NO_LOAD="${VERIFY_NO_LOAD:-0}"

# The interactive shell boot needs the same QEMU and keyboard as the load
# boot, so a runner declines it the same way.  A local p2 runs it: unlike the
# other boot steps it asserts a person-facing path, and a gate that never ran
# it could call a broken shell implemented.
NO_SHELL="${VERIFY_NO_SHELL:-0}"

# The system-test boot: one short boot per bootable machine in p2 for the
# quick cases, and the full suite in p3.  Declined the same way as the other
# boots, with the line that says so.
NO_SYSTEM="${VERIFY_NO_SYSTEM:-0}"

# Optional timing: every step line names how many seconds have passed since the
# run started, so the gap between adjacent lines is the previous step's cost.
# The default output stays byte-for-byte what a log reader already expects.
VERIFY_STARTED="$(date +%s)"
timing_enabled() {
    [ "${VERIFY_TIMING:-0}" = "1" ]
}

step() {
    if timing_enabled; then
        elapsed=$(( $(date +%s) - VERIFY_STARTED ))
        printf '==> verify[%s]: %s [%ss]\n' "$VERIFY_TIER" "$1" "$elapsed"
    else
        printf '==> verify[%s]: %s\n' "$VERIFY_TIER" "$1"
    fi
}

fail() {
    if timing_enabled; then
        elapsed=$(( $(date +%s) - VERIFY_STARTED ))
        printf 'verify[%s] failed after %ss: %s\n' "$VERIFY_TIER" "$elapsed" "$1" >&2
    else
        printf 'verify[%s] failed: %s\n' "$VERIFY_TIER" "$1" >&2
    fi
    exit 1
}

# The file-header rule docs/fmts/comments.md states: line 1 is `//! ` and the
# path from the repository root, line 2 is a bare `//!`, and a blank line
# separates the header block from the first body line.  The report answers
# coverage rather than a bare pass so a run that checked nothing cannot look
# the same as one that checked everything.
check_source_headers() {
    # One pass instead of four `sed` processes per file: the old loop cost
    # about a minute on a warm tree, more than the rest of p0 together.  The
    # rule it checks is unchanged.
    #
    # `vendor/` is excluded, and the exclusion is the exception that proves the
    # rule rather than a hole in it.  The header rule is about **this tree's**
    # files: line 1 names the file's own path so a reader who finds it in
    # isolation knows where it came from.  A vendored crate's source is
    # cargo's, and its `.cargo-checksum.json` is a hash of the bytes:
    # rewriting it would make cargo reject the source it cannot verify.
    python3 - <<'PY'
import os
import sys

path_ok = 0
blank_ok = 0
separated_ok = 0
files = []
for base, directories, names in os.walk("."):
    directories[:] = [d for d in directories if d not in (".git", "target", "vendor")]
    for name in names:
        if name.endswith(".rs"):
            files.append(os.path.join(base, name)[2:])

for file in sorted(files):
    with open(file, encoding="utf-8", errors="replace") as source:
        lines = source.read().splitlines()
    first = lines[0] if lines else ""
    second = lines[1] if len(lines) > 1 else ""
    third = lines[2] if len(lines) > 2 else ""
    if first == "//! " + file:
        path_ok += 1
    else:
        print(f'bad header path: {file} (line 1 is "{first}")', file=sys.stderr)
    if second == "//!":
        blank_ok += 1
    else:
        print(f'bad header line 2: {file} (expected a bare "//!", got "{second}")', file=sys.stderr)
    if third and not third.startswith("//!"):
        print(f'bad header line 3: {file} (expected a description line or the blank separator, got "{third}")', file=sys.stderr)
    index = 2
    while index < len(lines) and lines[index].startswith("//!"):
        index += 1
    if index < len(lines) and lines[index] == "":
        separated_ok += 1
    else:
        print(f"header runs into the body: {file}", file=sys.stderr)

total = len(files)
print(f"check_source_headers: path={path_ok} blank={blank_ok} separated={separated_ok} total={total}")
sys.exit(0 if path_ok == total and blank_ok == total and separated_ok == total else 1)
PY
}

run_p0() {
    step "cargo fmt --check"
    cargo fmt --all -- --check || fail "formatting"

    # The headers, before anything that reads them: a file whose first line
    # names a path it is not at is a reader already lost, and the split that
    # moved crates around moved several without moving their headers.
    step "check_source_headers"
    check_source_headers || fail "a Rust file's header does not name its own path, or does not end where the header block ends"

    # Documents before code: a citation that does not resolve is cheaper to find
    # than to follow, and the check costs a fraction of a build.
    # The punctuation `docs/fmts/comments.md` names as not used: an em dash,
    # and a rule line of box-drawing characters.  The rule is prose and stayed
    # prose until the tree held 1,600 lines that broke it, which is the case
    # `AGENTS.md`'s "a rule that can be a gate belongs in a gate" describes.
    step "scripts/check-comment-punctuation.sh"
    sh scripts/check-comment-punctuation.sh \
        || fail "a comment or a document uses punctuation the style refuses"

    # The marker forms the style document names, and the file-level dead-code
    # suppressions AGENTS.md asks about. Both rules were prose until Issue 15
    # made them mechanical; RFC 0027 says why the word `probe` is not banned.
    step "scripts/check-markers.sh"
    sh scripts/check-markers.sh \
        || fail "a named debug marker or an unconditional file-level dead_code suppression is present"

    step "scripts/check-docs.sh"
    sh scripts/check-docs.sh || fail "a document cites a file the tree does not have"

    # The licence split is a file-type rule, and RFC 0025's proof that the six
    # published declarations agree was a search nobody ran. The search is now
    # a gate, with the one historical mention tied to the commit it records.
    step "scripts/check-licences.sh"
    sh scripts/check-licences.sh \
        || fail "a licence declaration does not state the tree's current choice"

    # The human map says how many crates each shelf holds. A prose count went
    # stale once already; RFC 0027 makes the table this reads the authority.
    step "scripts/check-docs-inventory.sh"
    sh scripts/check-docs-inventory.sh \
        || fail "a shelf count in docs/tree.md does not match its manifests"

    # RFC 0028 closes the last Issue 5 gate. A MAINTAINERS entry that names
    # nobody in AUTHORS or a path the tree does not track is worse than no
    # entry: it reads as review coverage and answers nothing.
    step "scripts/check-maintainers.sh"
    sh scripts/check-maintainers.sh \
        || fail "a MAINTAINERS entry does not name a person and a real path"

    # The design record's own invariants: one decimal number per RFC, a status
    # from the fixed set, supersede links that agree at both ends, and an index
    # generated from the documents rather than maintained beside them.  It runs
    # here and not in a later tier because a document that disagrees with itself
    # is the same class of failure as a citation that does not resolve, and it
    # costs a fraction of a build.
    step "scripts/check-rfcs.sh"
    sh scripts/check-rfcs.sh || fail "the RFC directory and its index disagree with themselves"

    # The commit message is part of the change, and until this step nothing in
    # the gate read `git log`: `scripts/hooks/commit-msg` runs at `git commit`
    # only if a contributor installed it by hand, so a message could break every
    # rule in `docs/fmts/commits.md` and this tier stayed green.  The script
    # pipes each commit through that same hook rather than restating its rules,
    # so the check at commit time and the check here cannot disagree.  It also
    # reads the graph: RFC 0033 lets a merge land, but only with its source,
    # signature, strategy declaration and a tree that builds.
    step "scripts/check-commits.sh"
    sh scripts/check-commits.sh \
        || fail "a commit message or merge breaks the rules in docs/fmts/commits.md"

    # The justfile is an alias table, and its rule was prose in its own header
    # and `README.md` until a recipe with a parameter and a two-branch shell
    # body broke both while the file still parsed.  The check lives beside the
    # CLI it reads, so its refusal paths are host tests and a new xtask
    # subcommand or machine needs no edit to the check.  It runs before the
    # doc build because a broken alias is a cheap find.
    step "cargo xtask check-justfile"
    cargo run --offline --quiet -p xtask -- check-justfile \
        || fail "the justfile breaks its one-line alias rule or omits an xtask command or machine"

    step "cargo test --workspace"
    # `--workspace` runs each crate's own tests, which is the point of the
    # crate split: a failure names the crate that caused it.
    cargo test --offline --workspace || fail "a crate's tests failed"

    # One bare-metal target keeps the kernel's own path honest without paying
    # for all three targets on every edit; p1 builds the other two.
    step "cargo build -p kernel --target x86_64-unknown-none"
    cargo build --offline -p kernel --target x86_64-unknown-none \
        || fail "the kernel does not build for x86_64-unknown-none"

    # The architecture census: a `target_arch` gate outside `arch/` is a place a
    # fourth machine has to be taught, and nothing else in the build notices one.
    step "scripts/check-arch-fanout.sh"
    sh scripts/check-arch-fanout.sh || fail "an architecture gate outside arch/"

    # The dependency census: every crate may name only the crates below it, and
    # `scripts/layering.txt` is where the order is stated.  "No cycles" alone
    # would be the weaker rule: an acyclic graph can still put the filesystem
    # above the scheduler and be wrong in a way no compiler sees.
    step "scripts/check-layering.sh"
    sh scripts/check-layering.sh || fail "a dependency that crosses a layer upward"

    # The test census: a crate the workspace builds and nothing runs is the
    # crate split not paying for itself, and a test that disappeared is a defect
    # that stopped being caught.
    step "scripts/check-crate-tests.sh"
    sh scripts/check-crate-tests.sh || fail "a crate with no tests, or one whose tests fell"

    # The repository itself: a file that is ignored and tracked is one a reader
    # misunderstands, and a committed build product is one a clone pays for.
    # Neither is a defect a compiler or a boot can see.
    step "scripts/check-repo-integrity.sh"
    sh scripts/check-repo-integrity.sh || fail "an ignored file is tracked, or a product is"

    # The other direction of the same question, and the one that had no answer:
    # a file that is **not** tracked and is ignored.  `git add -A` skips one
    # without a word, so a source file hidden by an ignore rule reaches neither
    # the index nor the commit — which is how `.mailmap` was written, added, and
    # absent from the commit whose message said it was added.
    step "scripts/check-ignored-files.sh"
    sh scripts/check-ignored-files.sh \
        || fail "an ignore rule hides a file that is not a build product"

    # The old tree's absent-module list, in the direction that matters: a module
    # it names must still not be here.  Its first run found `layout` counted as
    # absent while `fs/src/layout.rs` was implemented, which is the shape this
    # exists for.  A tree that grows something the list does not name is not a
    # failure: the list is what the old tree carried, and growing is the tree
    # doing more.
    step "scripts/check-absent-list.sh"
    sh scripts/check-absent-list.sh \
        || fail "the absent-module list names a module this tree has"
}

run_p1() {
    run_p0

    # The two checks that need a different compiler mode.  RFC 0041 moved them
    # out of the daily floor because rustdoc and clippy each rebuild the
    # workspace, but kept them in the static release tier because each has
    # found a defect no other step here finds.
    step "cargo doc --workspace"
    RUSTDOCFLAGS="-D warnings" cargo doc --offline --workspace --no-deps \
        || fail "a doc comment links to an item the crate does not have"

    # A feature branch no build enables is dead code that still looks like a
    # capability.  Compiling every declared feature here is what keeps the
    # counters, the heap audit and the xHCI fault injections from rotting;
    # booting the last two would deliberately break the driver, so they are
    # compiled and linted, never run.
    step "cargo clippy --workspace --all-features"
    cargo clippy --offline --workspace --all-targets --all-features -- -D warnings \
        || fail "clippy"

    for machine in $MACHINES; do
        step "cargo clippy -p kernel --target $machine --all-features"
        cargo clippy --offline -p kernel --target "$machine" --all-features -- -D warnings \
            || fail "clippy for $machine"
    done

    # p0 builds x86_64 once; the static release tier builds every kernel the
    # tree claims, so a machine that stopped compiling aarch64 or riscv64 cannot
    # hide behind the daily floor.
    for machine in aarch64-unknown-none riscv64gc-unknown-none-elf; do
        step "cargo build -p kernel --target $machine"
        cargo build --offline -p kernel --target "$machine" \
            || fail "the kernel does not build for $machine"
    done
}

run_p2() {
    run_p1

    # Every machine whose image this tree can boot is booted here, not just the
    # one whose console printed first.
    #
    # This is the rule the tree keeps relearning: a machine's boot is either
    # exercised or it is not, and a machine that is only built has never had an
    # instruction fetched from it.  aarch64 printed four lines and stopped after
    # the heap, and a gate that booted only x86_64 called that green, so p2 now
    # boots each machine that has an image, and riscv64 is added when it has
    # one rather than when someone remembers.
    if [ "$NO_BOOT" = "1" ]; then
        step "boot declined (VERIFY_NO_BOOT=1)"
        printf 'verify[%s]: boot declined (VERIFY_NO_BOOT=1), this run did not start an image\n' \
            "$VERIFY_TIER"
    else
        for machine in $BOOTABLE_MACHINES; do
            step "cargo xtask check --machine $machine"
            # The check default is sixty seconds, and the boot source records
            # that window losing one run in seven (tools/xtask/src/build.rs).
            # A longer window lets this gate finish the assertions it already
            # makes; it does not make any one of them weaker.
            cargo run --offline --quiet -p xtask -- check --machine "$machine" \
                --timeout 180 \
                || fail "the $machine image did not print its required lines"
        done
        # The unplug, and the device that comes back.
        #
        # Its own boot rather than a step of `check`, because it cannot be one:
        # a removal during a boot compacts the block-device list under the
        # programs that read it, and waiting for the boot's lines instead leaves
        # a halted machine with no tick to drain the controller's event ring.
        # Measured both ways; `tools/xtask/src/hotplug.rs` states it in full.
        #
        # Only the machine with an xHCI controller has a stick to pull, and only
        # it has the bus.  The command answers an error on any other machine,
        # which is why the loop names one rather than asking each in turn.
        step "cargo xtask hotplug --machine x86_64"
        cargo run --offline --quiet -p xtask -- hotplug --machine x86_64 \
            || fail "the x86_64 machine did not survive an unplug and a re-insertion"
    fi

    # The load boot: one native program on four CPUs, with a per-case verdict
    # and watchdog instead of a score.  It is a separate step with a longer
    # deadline because the short boot's log must stay byte-for-byte the same
    # and minutes of contention must not hide a boot failure.  `VERIFY_NO_LOAD`
    # declines it, saying so, the way the boot and the judges are declined.
    if [ "$NO_LOAD" = "1" ]; then
        step "load boot declined (VERIFY_NO_LOAD=1)"
        printf 'verify[%s]: load boot declined (VERIFY_NO_LOAD=1), this run checked no cases\n' \
            "$VERIFY_TIER"
    else
        for machine in $BOOTABLE_MACHINES; do
            step "cargo xtask check-load --machine $machine"
            cargo run --offline --quiet -p xtask -- check-load --machine "$machine" \
                --timeout 180 \
                || fail "the load cases did not pass on $machine"
        done
    fi

    # The interactive shell boot: the shell at the first-program path, a fixed
    # script written to its serial line, and the guest's own answers as the
    # evidence.  The terminal is the UART, which every image has, so this is
    # one boot per machine rather than x86_64's keyboard alone.  `VERIFY_NO_SHELL`
    # declines it for the same host reason as the load boot and says so.
    if [ "$NO_SHELL" = "1" ]; then
        step "interactive shell boot declined (VERIFY_NO_SHELL=1)"
        printf 'verify[%s]: interactive shell boot declined (VERIFY_NO_SHELL=1), this run typed no keys\n' \
            "$VERIFY_TIER"
    else
        for machine in $BOOTABLE_MACHINES; do
            step "cargo xtask check-shell --machine $machine"
            cargo run --offline --quiet -p xtask -- check-shell --machine "$machine" \
                --timeout 120 \
                || fail "the interactive shell did not pass on $machine"
        done
    fi

    # The system-test boot: one short boot per bootable machine, its named
    # cases each answering for themselves.  The quick suite is small on
    # purpose; the heavy cases wait for p3.  `VERIFY_NO_SYSTEM=1` declines the
    # boot and prints that it did.
    if [ "$NO_SYSTEM" = "1" ]; then
        step "system-test boot declined (VERIFY_NO_SYSTEM=1)"
        printf 'verify[%s]: system-test boot declined (VERIFY_NO_SYSTEM=1), this run checked no system cases\n' \
            "$VERIFY_TIER"
    else
        for machine in $BOOTABLE_MACHINES; do
            step "cargo xtask system-test --machine $machine --suite quick"
            cargo run --offline --quiet -p xtask -- system-test --machine "$machine" \
                --suite quick --timeout 120 \
                || fail "the system cases did not pass on $machine"
        done
    fi
}

run_p3() {
    run_p2

    # The full system-test suite: the quick cases plus the heavier ones
    # (many-files and large-write), on every bootable machine.  The same
    # decline flag that skips the quick boot names the skip here.
    if [ "$NO_SYSTEM" = "1" ]; then
        step "full system-test suite declined (VERIFY_NO_SYSTEM=1)"
        printf 'verify[%s]: full system-test suite declined (VERIFY_NO_SYSTEM=1), this run checked no heavy cases\n' \
            "$VERIFY_TIER"
    else
        for machine in $BOOTABLE_MACHINES; do
            step "cargo xtask system-test --machine $machine --suite full"
            cargo run --offline --quiet -p xtask -- system-test --machine "$machine" \
                --suite full --timeout 180 \
                || fail "the full system cases did not pass on $machine"
        done
    fi

    # The foreign judges: one per format, each mounting a volume the format's
    # own tool made and handing the result to that tool's checker.
    #
    # They are here and not in an earlier tier for a measured reason.  Every
    # one of them needs a tool this tree does not vendor -- `mkfs.exfat`,
    # `mkfs.btrfs`, `mke2fs`, `xorriso` -- so a tier that ran them would fail
    # on a machine that has no exfatprogs, and a gate that fails for a reason
    # the tree cannot fix is a gate people stop reading.  p3 is the floor a
    # contributor runs on the host where those tools are installed, and
    # `VERIFY_NO_JUDGES=1` is what a host without them declines.
    #
    # `VERIFY_NO_JUDGES=1` declines them, the way `VERIFY_NO_BOOT=1` declines
    # the image, and it prints a line so a green run cannot be mistaken for a
    # run that judged anything.  A runner installs no exfatprogs, and the
    # alternative -- a check that skipped itself quietly when its tool was
    # missing -- is the shape every one of these scripts' headers argues
    # against; a development host runs p3 with the tools installed.
    #
    # Why they belong in a tier at all, and the reason this was not obvious:
    # `scripts/check-exfat-image.sh` found five exFAT defects that its own
    # suite could not, because the fixtures wrote what the reader expected.
    # A judge outside every gate is a judge that runs once, in the session
    # that writes it, and then rots.  The list is the eleven that exist: ten
    # formats and the partition table.  A format with no judge is
    # `docs/roadmap.md`'s to record, not this loop's.
    if [ "$NO_JUDGES" = "1" ]; then
        step "foreign judges declined (VERIFY_NO_JUDGES=1)"
        printf 'verify[%s]: foreign judges declined (VERIFY_NO_JUDGES=1), this run mounted no foreign volume\n' \
            "$VERIFY_TIER"
    else
        for judge in btrfs ext4 fat32 ntfs iso9660 partition exfat xfs erofs f2fs squashfs; do
            step "scripts/check-$judge-image.sh"
            sh "scripts/check-$judge-image.sh" \
                || fail "the $judge driver did not satisfy the tool that owns the format"
        done
    fi
}

case "$VERIFY_TIER" in
    p0) run_p0 ;;
    p1) run_p1 ;;
    p2) run_p2 ;;
    p3) run_p3 ;;
esac

if timing_enabled; then
    elapsed=$(( $(date +%s) - VERIFY_STARTED ))
    printf 'verify[%s]: passed in %ss\n' "$VERIFY_TIER" "$elapsed"
else
    printf 'verify[%s]: passed\n' "$VERIFY_TIER"
fi
