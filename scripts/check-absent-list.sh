#!/usr/bin/env sh
# File: scripts/check-absent-list.sh
# Purpose: Keep the old tree's absent-module list true, in the direction that
# matters: a module it names must still be absent from this tree.
#
# ## The claim this checks
#
# The old kernel carried modules this tree deliberately did not bring over.
# The names below are that list; this check refuses a tree that implements one
# while still calling it absent.  The opposite direction is not a defect: this
# tree growing something the list does not name is the tree doing more, which
# needs no entry.
#
# ## Where the names come from
#
# They used to be extracted from the `size` command in `docs/roadmap.md`'s
# "Not in this tree" section.  That kept the page and the gate in sync until
# the page was shortened; the list now lives here, where a gate can read it
# without depending on prose.  The names are the same ones that command sized.
#
# ## What "implemented" means here
#
# A tracked or untracked file whose path ends in the module's own name, outside
# `vendor/`.  A name in a document or a comment is not an implementation.
#
# Usage:
#   sh scripts/check-absent-list.sh

set -eu

cd "$(dirname "$0")/.."

GIT="${GIT:-git}"

# Bare module names the old tree carried and this tree does not.
names="$(cat <<'NAMES'
crypt_device
heartbeat
install
keyboard
luks2
mdns
mouse
mrouting
net_profiler
nmi
ntp
oom
perf_baseline
ppp
pppoe
sctp
softirq
system_image
topology
wireguard
workload
write_locations
NAMES
)"

if [ -z "$names" ]; then
    printf 'check-absent-list: the name list is empty\n' >&2
    printf 'This check would otherwise pass by checking nothing.\n' >&2
    exit 1
fi

# Tracked **and untracked**, for the reason `check-ignored-files.sh` gives about
# the other direction: `git ls-files` alone is a set a file joins only at `git
# add`, and a module written a minute ago is exactly the state this check has to
# see.  Measured: a staged `fs/src/wireguard.rs` fails this check and an
# untracked one passed, which is a gate that could be stepped around by not
# committing yet.
implemented=""
for name in $names; do
    found=$(
        { "$GIT" ls-files; "$GIT" ls-files --others --exclude-standard; } \
            | grep -v '^vendor/' \
            | grep -E "(^|/)${name}(\.rs|/)" || true
    )
    if [ -n "$found" ]; then
        implemented="$implemented$name: $(printf '%s' "$found" | head -1)
"
    fi
done

if [ -n "$implemented" ]; then
    printf 'check-absent-list: these names are implemented and the list calls them absent:\n' >&2
    printf '%s\n' "$implemented" | sed '/^$/d; s/^/  /' >&2
    printf '\nThe names below are the old tree'"'"'s modules this tree does not carry.\n' >&2
    printf 'Two ways out, and they are not the same:\n' >&2
    printf '\n  * the module is now here: take its name out of the list here;\n' >&2
    printf '  * the name matched something unrelated: narrow the pattern here and\n' >&2
    printf '    say why in a comment.\n' >&2
    exit 1
fi

printf 'check-absent-list: %s module(s) the list calls absent, and none is implemented\n' \
    "$(printf '%s\n' "$names" | sed '/^$/d' | wc -l | tr -d ' ')"
