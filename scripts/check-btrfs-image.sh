#!/usr/bin/env sh
# File: scripts/check-btrfs-image.sh
# Purpose: Prove the Btrfs driver on a volume it did **not** build.
#
# Why this exists
# ---------------
# Every other Btrfs test mounts a fixture `fs/src/btrfs/tests.rs` builds, and
# the fixtures are written by the same code that parses them.  That is a real
# weakness and it was not theoretical here: the parser read `btrfs_super_block`
# and `btrfs_header` at offsets that omitted a field, and the fixtures wrote
# the same omitted field, so the suite passed on a driver that could not open
# a single volume `mkfs.btrfs` has ever made.  Opening one failed immediately
# with `InvalidArgument`.
#
# This check makes a volume with `mkfs.btrfs`, populates it with `-r` (a
# directory, so no root is needed), and hands it to the driver through the
# test `a_volume_mkfs_btrfs_wrote_is_read`.  The driver must list the host's
# names and read both files' bytes: a small one, which Btrfs stores as an
# **inline extent** in the tree leaf, and a large one, which is an ordinary
# extent reached through the chunk map.  Both shapes matter: the chunk map on
# a real volume is not the identity (its metadata chunk at logical 0x1d00000
# lives at physical 0x2500000) and a driver that assumed identity read the
# wrong bytes.
#
# Nothing here needs root: `mkfs.btrfs -r` builds the image from a directory.
# The tools are required rather than optional -- a check that skipped itself
# when they were missing would report nothing, which is the direction this
# repository does not go.
#
# The second test rebuilds a leaf `mkfs.btrfs` wrote from its own items and
# compares the header, every key and every payload.  The gap between the item
# area and the data area is deliberately not compared: a real leaf keeps stale
# bytes there from items it used to hold, which is not a rule a builder has to
# reproduce.
#
# The boot path is *not* what this proves: mounting Btrfs at boot needs the
# zone dispatch to know the type, which is a step of its own.  What is proven
# here is the driver on the format.
#
# Usage:
#   sh scripts/check-btrfs-image.sh [timeout-seconds]

set -eu

cd "$(dirname "$0")/.."

CARGO="${CARGO:-cargo}"

fail() {
    echo "btrfs image check: $1" >&2
    exit 1
}

for tool in mkfs.btrfs; do
    command -v "$tool" >/dev/null 2>&1 ||
        fail "$tool is not installed (btrfs-progs); this check cannot report anything without it"
done

work="$(mktemp -d)"
cleanup() { rm -r "$work"; }
trap cleanup EXIT INT TERM

# The content, made here so the test and this script compare against the same
# bytes.  The small file is well under a leaf, so Btrfs stores it inline; the
# large one crosses into a regular extent.
small="$work/small.txt"
large="$work/large.bin"
printf 'hello from the host\n' >"$small"
head -c 8192 /dev/urandom >"$large"

root="$work/root"
mkdir -p "$root"
cp "$small" "$root/small.txt"
cp "$large" "$root/large.bin"

volume="$work/volume.btrfs"
truncate -s 256M "$volume"
# `mkfs.btrfs -r` builds the volume from the directory, so the files are in
# the image before the driver sees it and no mount of the host's own is
# needed.
#
# `^block-group-tree` is named because btrfs-progs 6.19 turned that feature on
# by default.  It moves the block group items out of the extent tree into a
# tree of their own, which the driver does not read: it opens such a volume and
# lists its files, and refuses to allocate on it.  The layout asked for here is
# the one the driver writes, whichever release of the tool is installed.
mkfs.btrfs -q -O ^block-group-tree -r "$root" -L protofire-btrfs "$volume" >"$work/mkfs.log" 2>&1 ||
    { cat "$work/mkfs.log" >&2; fail "mkfs.btrfs could not make the volume"; }

# The driver's own copy, so the control image stays as `mkfs.btrfs` left it.
under_test="$work/under-test.btrfs"
cp "$volume" "$under_test"

PROTOFIRE_BTRFS_IMAGE="$under_test" \
PROTOFIRE_BTRFS_SMALL="$small" \
PROTOFIRE_BTRFS_LARGE="$large" \
PROTOFIRE_BTRFS_OUT="$work/written.btrfs" \
PROTOFIRE_BTRFS_OUT_WRITE="$work/written-write.btrfs" \
PROTOFIRE_BTRFS_OUT_FORMAT="$work/formatted.btrfs" \
PROTOFIRE_BTRFS_OUT_FORMAT_WRITE="$work/formatted-write.btrfs" \
PROTOFIRE_BTRFS_OUT_CHUNK="$work/grown.btrfs" \
    "$CARGO" test --offline -p fs --lib -- --ignored btrfs:: ||
    fail "a check against the volume mkfs.btrfs made failed"

# The verdict that comes from outside: `btrfs check` on the volume the
# driver wrote.  A tree that disagrees with itself, or a root naming a leaf no
# tree holds, is what it reports.
if command -v btrfs >/dev/null 2>&1; then
    btrfs check --readonly "$work/written.btrfs" >"$work/check.log" 2>&1 ||
        { cat "$work/check.log" >&2; fail "btrfs check does not accept the volume the driver wrote"; }
    printf 'btrfs check accepted the volume the driver wrote\n'
    # `--check-data-csum` is the half that reads the data and compares it with
    # the checksum tree.  The plain check skips that, and skipping it is
    # exactly what let a stale in-memory root tree pass: the leaves agreed
    # with the superblock they named and only the bytes underneath disagreed.
    btrfs check --readonly --check-data-csum "$work/written-write.btrfs" >"$work/check-write.log" 2>&1 ||
        { cat "$work/check-write.log" >&2; fail "btrfs check does not accept the volume the served write left"; }
    printf 'btrfs check accepted the volume the served write left, data checksums included\n'
    btrfs check --readonly "$work/formatted.btrfs" >"$work/check-format.log" 2>&1 ||
        { cat "$work/check-format.log" >&2; fail "btrfs check does not accept the volume the driver built"; }
    printf 'btrfs check accepted the volume the driver built\n'
    btrfs check --readonly --check-data-csum "$work/formatted-write.btrfs" >"$work/check-format-write.log" 2>&1 ||
        { cat "$work/check-format-write.log" >&2; fail "btrfs check does not accept the writable volume the driver built and wrote twice"; }
    printf 'btrfs check accepted the volume the driver built and wrote twice, data checksums included\n'
    # A volume the driver **grew a chunk on**: five leaves moved, four of them
    # gaining an item that describes the new chunk.  This is the only place
    # `btrfs check` sees one.
    btrfs check --readonly "$work/grown.btrfs" >"$work/check-grown.log" 2>&1 ||
        { cat "$work/check-grown.log" >&2; fail "btrfs check does not accept the volume the driver grew"; }
    printf 'btrfs check accepted the volume the driver grew a chunk on\n'
else
    fail "btrfs is not installed (btrfs-progs); the foreign judge cannot run"
fi

printf 'btrfs image check passed: opened a volume mkfs.btrfs made, read its inline and extent files, rebuilt a leaf from its own items, committed a claim, served a write, and built a volume of its own -- every volume btrfs check accepts, and the served write also with data checksums\n'
