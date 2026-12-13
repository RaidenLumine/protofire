#!/usr/bin/env sh
# File: scripts/check-docs.sh
# Purpose: Fail when a document names a file the tree does not have.
#
# A document that cites a path is making a claim a reader will follow.  When the
# path moves and the sentence does not, the reader is sent to a file that is not
# there, and the document still reads as authoritative, which is what makes this
# class of drift expensive: nobody can tell a claim about the code from a claim
# about a tree that no longer exists.
#
# The previous tree learned this twice.  An audit of its `docs/` found twelve
# citations of files that were not there: four that had moved when a module was
# reorganised, and the rest that had never existed.  Then a crate split moved
# forty-four more, and a header rule caught those but only because it happened to
# look at the first line of every source file.
#
# ## The checks
#
# The documents checked are every Markdown file at the root of the tree and
# every one under `docs/`, one level deep: `docs/` and its subdirectories,
# because a specification under `docs/fmts/` cites paths for the same reason a
# README does and a gate that skipped it would be checking the documents that
# cite least.  A crate's own `//!` header is not checked here: the compiler
# reads it, and a path in a doc comment is a citation a reader follows the same
# way, but the crate headers are also where a mechanism is stated in prose
# that names no files, and a gate over all of them would mostly be checking
# prose.
#
# 1. A backticked path with a separator (`docs/architecture.md`,
#    `scripts/layering.txt`, `bootloader/src/main.rs`) must exist.
# 2. A backticked bare filename (`check-layering.sh`, `service_tests.rs`) must
#    exist somewhere under the tree.  A document says `check-layering.sh` because
#    the directory it is in is prose; requiring the full path in every sentence
#    would make the prose worse and the check no stronger.
# 3. A relative Markdown link must resolve from the document that holds it, and
#    an anchor on that link must name a heading the target actually has.  The
#    path half is exact; the anchor half is exact for the anchors the tree uses.
#
# The anchor check exists because the path check cannot see a fragment: it
# stops at `#`, so `status.md#an-old-heading` passed as long as `status.md`
# existed.  The long-history cut removed headings that anchors still named,
# and nothing said so.  A link into a heading that is gone sends a reader to
# the top of a file and reads as if it answered the sentence that cited it.
#
# What is not checked: prose, and paths written as patterns (`src/...`,
# `{cell,profiler}`).  A pattern is written in backticks like any other path,
# but names a set of files rather than one, so its existence cannot be checked.
# External URLs and absolute paths are left to their own hosts; only links
# into this tree are checked.

set -eu

cd "$(dirname "$0")/.."

GIT="${GIT:-git}"

# The documents this gate reads, asked of git rather than listed as globs.  A
# `*.md` glob at a fixed depth is a list that silently stops covering a
# directory added later, which is what happened to `docs/rfcs/`: four documents
# and their citations went unchecked and nothing said so.  A tracked file is one
# a reader can reach, so `git ls-files` is the set and `vendor/` is the one
# exclusion, for the reason the punctuation gate states.
documents() {
    "$GIT" ls-files '*.md' | grep -v '^vendor/'
}

work="$(mktemp -d)"
cleanup() {
    rm -rf "$work"
}
trap cleanup EXIT INT TERM

failed=0

# Every backticked token that looks like a path, with the document and line it
# came from.
#
# The token set is "contains a dot-extension we care about": a `.sh`, `.txt`,
# `.md`, `.rs`, `.toml`, `.ld`, `.S`.  That is deliberately narrow: a backticked
# `VecDeque` is not a path, and a check that guessed would refuse prose.
# Every Markdown document the tree ships, found rather than listed: a
# list is the thing that goes stale, and this one did.  It was four globs
# (`*.md LICENSES/*.md docs/*.md docs/fmts/*.md`) and by the time anyone
# counted, `docs/rfcs/` and `certs/` had arrived outside all four: 5 of
# the 24 tracked documents were unchecked, and the gate reported a count
# that read as coverage.  `documents` asks git instead, because a
# document that is not tracked is not shipped.
for document in $(documents); do
    [ -f "$document" ] || continue
    grep -n -oE '`[A-Za-z0-9_./{}*<>-]+\.(sh|txt|md|rs|toml|ld|S)`' "$document" \
        | sed 's/`//g' \
        | while IFS=: read -r line path; do
            # A pattern is not a file.
            case "$path" in
                *"..."*|*"<"*|*">"*|*"{"*|*"}"*|*"*"*) continue ;;
            esac
            printf '%s\t%s\t%s\n' "$document" "$line" "$path"
        done
done >"$work/paths.txt"

while IFS="$(printf '\t')" read -r document line path; do
    case "$path" in
        */*)
            if [ ! -e "$path" ]; then
                printf '%s:%s: no such path `%s`\n' "$document" "$line" "$path" >&2
                failed=1
            fi
            ;;
        *)
            # A bare name: found anywhere under the tree.
            if ! find . -name "$path" -not -path './target/*' -not -path './.git/*' \
                -print -quit | grep -q .; then
                printf '%s:%s: no file named `%s`\n' "$document" "$line" "$path" >&2
                failed=1
            fi
            ;;
    esac
done <"$work/paths.txt"

# GitHub's heading anchor: lower-case, punctuation dropped, spaces turned into
# hyphens.  The last part is the one a reader follows, so the rule has to match
# the host's or the check refuses a link that works.  Repeated headings gain a
# `-1`, `-2` suffix on the second and later occurrence; the counter is kept
# here so adding one later does not turn an existing link into a false alarm.
#
# The non-ASCII stripping is deliberate and narrow: the tree's one non-ASCII
# heading is a title no link names, and a slug that kept it would need a
# locale-aware case fold this POSIX shell cannot promise.  A link to such a
# heading is reported as missing rather than silently accepted.
heading_anchors() {
    awk '
        /^#{1,6} / {
            title = $0
            sub(/^#{1,6} /, "", title)
            slug = tolower(title)
            gsub(/[^a-z0-9 _-]/, "", slug)
            gsub(/ /, "-", slug)
            if (seen[slug]++) slug = slug "-" (seen[slug] - 1)
            print slug
        }
    ' "$1"
}

# Relative Markdown links resolve from the document that holds them.
# Every Markdown document the tree ships, found rather than listed: a
# list is the thing that goes stale, and this one did.  It was four globs
# (`*.md LICENSES/*.md docs/*.md docs/fmts/*.md`) and by the time anyone
# counted, `docs/rfcs/` and `certs/` had arrived outside all four: 5 of
# the 24 tracked documents were unchecked, and the gate reported a count
# that read as coverage.  `documents` asks git instead, because a
# document that is not tracked is not shipped.
for document in $(documents); do
    [ -f "$document" ] || continue
    directory="$(dirname "$document")"
    grep -oE '\]\([^)]*\)' "$document" 2>/dev/null \
        | sed -E 's/^\]\((.*)\)$/\1/' \
        | while read -r target; do
            case "$target" in
                http://*|https://*|mailto:*|/*|\#*) continue ;;
            esac
            # Split the fragment off before the path check: the path a link
            # names is still a path whether or not it carries an anchor.
            path="${target%%#*}"
            anchor=""
            case "$target" in
                *"#"*) anchor="${target#*#}" ;;
            esac
            if [ ! -e "$directory/$path" ]; then
                printf '%s: link `%s` does not resolve\n' "$document" "$path" >&2
                exit 1
            fi
            [ -n "$anchor" ] || continue
            # An anchor only means something on a Markdown file this tree
            # holds.  On an image or an archive it is a fragment another
            # reader interprets, not a heading here.
            case "$path" in
                *.md) ;;
                *) continue ;;
            esac
            if ! heading_anchors "$directory/$path" | grep -Fxq "$anchor"; then
                printf '%s: link `%s` names no heading in `%s`\n' \
                    "$document" "$target" "$directory/$path" >&2
                exit 1
            fi
        done || failed=1
done

# Same-document links carry no path, so the loop above skips them; check their
# anchors against the document that holds them.
for document in $(documents); do
    [ -f "$document" ] || continue
    grep -oE '\]\(#[^)]*\)' "$document" 2>/dev/null \
        | sed -E 's/^\]\(#(.*)\)$/\1/' \
        | while read -r anchor; do
            if ! heading_anchors "$document" | grep -Fxq "$anchor"; then
                printf '%s: link `#%s` names no heading in this file\n' \
                    "$document" "$anchor" >&2
                exit 1
            fi
        done || failed=1
done

if [ "$failed" != "0" ]; then
    exit 1
fi

citations="$(wc -l <"$work/paths.txt" | tr -d ' ')"
printf 'docs check passed: %s citation(s) resolve\n' "$citations"
