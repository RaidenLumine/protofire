#!/usr/bin/env sh
# File: scripts/check-ext4-image.sh
# Purpose: Prove the ext4 driver on a volume it did **not** build.
#
# Why this exists
# ---------------
# Every other ext4 test mounts a fixture `Ext4Volume::make` wrote, so the reader
# and the writer agree with each other by construction.  That is the weakness
# `scripts/check-ntfs-image.sh` names in its own header, and the ext4 driver is
# the one the roadmap calls load-bearing for a machine that boots real hardware
# -- the format a Linux-adjacent kernel is asked to read.  It was the only
# load-bearing format without a judge that did not write the volume.
#
# This check makes a volume with `mke2fs`, injects a file with `debugfs` -- a
# name and bytes this driver never wrote -- and hands it to the driver through
# the test `a_volume_mke2fs_wrote_is_read_and_written_back`.  The driver reads
# the host's file, creates one of its own, and leaves the volume where
# `e2fsck` walks its metadata and `debugfs` reads both files back.  So the
# reader is judged by a *foreign* implementation of the format on a volume
# neither of them built.
#
# Nothing here needs root, QEMU or a mount of the host's own: `mke2fs`,
# `debugfs` and `e2fsck` all work on the image file directly.  The tools are
# required rather than optional -- a check that skipped itself when they were
# missing would be a check that reports nothing, which is the direction this
# repository does not go.
#
# The boot path is *not* what this proves: mounting ext4 at boot needs the zone
# dispatch to know the type and a partition table to point it at, which is a
# step of its own.  What is proven here is the driver on the format.
#
# Usage:
#   sh scripts/check-ext4-image.sh [timeout-seconds]

set -eu

cd "$(dirname "$0")/.."

CARGO="${CARGO:-cargo}"

fail() {
    echo "ext4 image check: $1" >&2
    exit 1
}

for tool in mke2fs e2fsck debugfs; do
    command -v "$tool" >/dev/null 2>&1 ||
        fail "$tool is not installed (e2fsprogs); this check cannot report anything without it"
done

work="$(mktemp -d)"
cleanup() { rm -r "$work"; }
trap cleanup EXIT INT TERM

# A volume `mke2fs` makes: 4096 one-kilobyte blocks, one group, the shape the
# driver's own fixtures use so a difference between them is the driver's and
# not the geometry's.
volume="$work/volume.ext4"
dd if=/dev/zero of="$volume" bs=1024 count=4096 status=none
# `-b 1024` is the block size the driver's constants describe; `-O ^has_journal`
# keeps the volume to the shape this driver writes, since a journal is a shape
# of its own and this check is about reading foreign bytes, not replaying one.
if ! mke2fs -q -F -b 1024 -O ^has_journal -L protofire-ext4 "$volume" >"$work/mke2fs.log" 2>&1; then
    cat "$work/mke2fs.log" >&2
    fail "mke2fs could not make the volume"
fi

# The host's file, injected through `debugfs` so its name and bytes are ones
# this driver never chose.
content='hello from the host'
printf '%s' "$content" >"$work/hello.txt"
printf 'write %s hello.txt\n' "$work/hello.txt" >"$work/inject.txt"
if ! debugfs -w -f "$work/inject.txt" "$volume" >"$work/inject.log" 2>&1; then
    cat "$work/inject.log" >&2
    fail "debugfs could not inject the host's file"
fi

# The driver's own copy, so the control image stays as `mke2fs` left it.
under_test="$work/under-test.ext4"
cp "$volume" "$under_test"
written="$work/driver-wrote.ext4"
write='written by the driver'

PROTOFIRE_EXT4_IMAGE="$under_test" \
PROTOFIRE_EXT4_CONTENT="$content" \
PROTOFIRE_EXT4_WRITE="$write" \
PROTOFIRE_EXT4_OUT="$written" \
    "$CARGO" test --offline -p fs --lib -- \
    --ignored --exact "ext4::tests::a_volume_mke2fs_wrote_is_read_and_written_back" ||
    fail "the driver did not read the volume mke2fs made, or did not write it back"

[ -f "$written" ] || fail "the driver left no volume to judge"

# `e2fsprogs`' own reader, on the volume the driver wrote.  `debugfs` lists the
# names and reads the bytes; `e2fsck -fn` walks the metadata without writing.
if ! debugfs -R 'ls -l /' "$written" >"$work/ls.log" 2>&1; then
    cat "$work/ls.log" >&2
    fail "debugfs could not list the volume the driver wrote"
fi
grep -q 'hello.txt' "$work/ls.log" ||
    fail "debugfs does not list the file that was already there"
grep -q 'created.txt' "$work/ls.log" ||
    fail "debugfs does not list the file the driver created"

debugfs -R "cat /hello.txt" "$written" >"$work/hello-read.log" 2>/dev/null ||
    fail "debugfs could not read the file that was already there"
grep -q "$content" "$work/hello-read.log" ||
    fail "the file that was already there changed"

debugfs -R "cat /created.txt" "$written" >"$work/created-read.log" 2>/dev/null ||
    fail "debugfs could not read the file the driver created"
grep -q "$write" "$work/created-read.log" ||
    fail "debugfs reads other bytes than the driver wrote"

if ! e2fsck -fn "$written" >"$work/e2fsck.log" 2>&1; then
    cat "$work/e2fsck.log" >&2
    fail "e2fsck -fn does not accept the volume the driver wrote"
fi

# A volume carrying modern features
# ---------------------------------
# The volume above has 1 KiB blocks and whatever this host's `mke2fs.conf`
# turns on.  This one names the features modern `mke2fs` can produce, above
# all `metadata_csum` and `64bit`: a driver that leaves a checksum stale, or
# takes a 64-byte descriptor for two, wrote a volume that read back perfectly
# through the driver itself.  Small groups put the work across several of
# them, some of which `mke2fs` left uninitialised.  It is made twice: with
# `flex_bg` every group's tables sit in the first, and without it each has its
# own, which an uninitialised bitmap has to show as taken.
tree="$work/tree"
mkdir -p "$tree/host" "$tree/many"
index=0
while [ "$index" -lt 300 ]; do
    echo "$index" >"$tree/many/host-file-with-a-long-name-$index"
    index=$((index + 1))
done
features='has_journal,ext_attr,resize_inode,dir_index,filetype,extent,64bit'
features="$features,sparse_super,large_file,huge_file,dir_nlink"
features="$features,extra_isize,metadata_csum"
for layout in flex_bg ^flex_bg; do
    extra="$work/extra.ext4"
    truncate -s 128M "$extra"
    if ! mke2fs -q -F -b 4096 -I 256 -g 4096 -O "none,$features,$layout" -d "$tree" "$extra" \
        >"$work/extra.log" 2>&1; then
        cat "$work/extra.log" >&2
        fail "mke2fs could not make a volume with these features, $layout"
    fi
    # `-D` indexes the long directory, as a running Linux does; it exits 1 for
    # "corrected", which is what rebuilding a directory is.
    e2fsck -fyD "$extra" >"$work/extra.log" 2>&1 || [ $? -eq 1 ] ||
        fail "e2fsck could not index the volume's directory"
    debugfs -R 'htree_dump /many' "$extra" 2>/dev/null | grep -q 'Root node dump' ||
        fail "the volume under test has no indexed directory to write into"

    worked="$work/extra-worked.ext4"
    PROTOFIRE_EXT4_IMAGE="$extra" PROTOFIRE_EXT4_OUT="$worked" \
        "$CARGO" test --offline -p fs --lib -- \
        --ignored --exact "ext4::tests::a_volume_with_checksums_and_extents_takes_the_work" ||
        fail "the driver did not finish its work on a volume with these features, $layout"

    if ! e2fsck -fn "$worked" >"$work/extra.log" 2>&1; then
        head -60 "$work/extra.log" >&2
        fail "e2fsck -fn does not accept the volume after the driver's work, $layout"
    fi
    for name in one large; do
        debugfs -R "dump /$name $work/$name.read" "$worked" >/dev/null 2>&1 ||
            fail "debugfs could not read /$name"
        cmp "$work/$name.read" "$worked.$name" >&2 ||
            fail "debugfs reads other bytes from /$name than the driver wrote"
    done
done

printf 'ext4 image check passed: read a volume mke2fs made, created a file, and a foreign reader accepts what the driver wrote\n'
