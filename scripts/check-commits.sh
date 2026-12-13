#!/usr/bin/env sh
# File: scripts/check-commits.sh
# Purpose: Run the commit-message hook over a range of commits, and check merges.
#
# ## Why this exists
#
# `scripts/hooks/commit-msg` is installed by hand and runs on `git commit`.  A
# contributor who never installs it writes whatever they like, and until this
# script existed nothing in the gate read `git log`: a commit message could
# break every rule in `docs/fmts/commits.md` and `sh scripts/verify.sh p3`
# stayed green.  A rule that only a hook nobody installed enforces is a rule
# with no gate behind it.
#
# ## It does not reimplement the message rules
#
# The range is walked, each commit's message is written to a file, and the file
# is handed to the same hook.  There is one implementation of the message
# rules, in `scripts/hooks/commit-msg`, so the check a contributor gets at
# `git commit` and the check the gate runs cannot disagree.  A second
# implementation would be a second thing to keep in step, which is the drift
# this tree's gates exist to refuse.  The hook now keeps its signature and
# wrapping checks on generated Merge and Revert subjects (RFC 0033).
#
# ## The range
#
# `origin/master..HEAD` when that ref resolves: the commits this branch adds.  A
# commit already on `origin/master` is published history, and
# `docs/fmts/commits.md` says the rules are not retroactive.
#
# On `master` with nothing unpushed the range is empty, which is the normal
# case for a maintainer who commits and pushes in the same session.  That is
# not a hole: the hook is installed in that maintainer's clone, so the message
# was checked at `git commit`, and this script's job is the pull request whose
# author may not have installed it.
#
# When `origin/master` does not resolve, which is a clone that has never
# fetched and a CI checkout that fetched one commit, the fork point cannot be
# found.  The script then checks `HEAD` alone and **says so**: checking one
# commit is less than checking the range, and a reader has to be able to tell
# which happened.  It does not fall back to an empty range, because a gate that
# silently checked nothing is the exact failure this script exists to catch.
#
# ## The shape of the history
#
# RFC 0033 makes `master` a DAG.  This script no longer refuses a merge by
# counting parents; it checks the extra obligations a merge carries.  A
# two-parent merge needs a generated subject naming its source, an octopus
# merge needs one `Source: <name>` line per parent past the first, and a
# strategy merge needs a `Strategy:` line.  Every merge needs a sign-off and a
# tree that builds.  The gate cannot tell whether a declared strategy was
# actually used or whether a named source is the real parent; those are
# accountable claims, the same class as a sign-off, and the check says so.
#
# A merge's tree is exported to a temporary directory and run through
# `cargo check --offline --workspace`.  A bisect that lands on a merge must
# find a tree that builds, so a red intermediate state cannot be hidden in the
# merge.  The range is walked in full, so every commit in it still gets the
# hook, whether it is a merge or not.
#
# Usage:
#   sh scripts/check-commits.sh                  # origin/master..HEAD, or HEAD
#   sh scripts/check-commits.sh <base>..<head>   # an explicit range
#   CARGO_TARGET_DIR=/path sh scripts/check-commits.sh <range>

set -eu

cd "$(dirname "$0")/.."

GIT="${GIT:-git}"
CARGO="${CARGO:-cargo}"

if [ "$#" -ge 1 ]; then
    RANGE="$1"
    NOTE=""
elif "$GIT" rev-parse --verify --quiet origin/master >/dev/null 2>&1; then
    RANGE="origin/master..HEAD"
    NOTE=""
else
    RANGE="HEAD"
    NOTE="origin/master did not resolve, so only HEAD was checked; fetch to check a range"
fi

hook="scripts/hooks/commit-msg"
[ -x "$hook" ] || {
    printf 'check-commits: %s is not executable\n' "$hook" >&2
    exit 1
}

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT INT TERM

repo="$(pwd)"
target="${CARGO_TARGET_DIR:-$repo/target}"
case "$target" in
    /*) ;;
    *) target="$repo/$target" ;;
esac

# Resolve the range before walking it, so a range that names a commit this
# clone does not have is a failure with a message rather than an empty list
# that reads as a pass.
if ! commits="$("$GIT" rev-list "$RANGE" 2>"$work/err")"; then
    printf 'check-commits: cannot resolve the range `%s`:\n' "$RANGE" >&2
    sed 's/^/  /' "$work/err" >&2
    printf '\nAn unresolvable range is a failure, not a pass: a gate that\n' >&2
    printf 'checked no commit would report the result this script exists to\n' >&2
    printf 'refuse.\n' >&2
    exit 1
fi

printf 'check-commits: merge policy is RFC 0033 (a DAG with checked merges)\n'

checked_trees="$work/trees"
: > "$checked_trees"

# A merge's tree is evidence that the integration state builds.  Trees repeat
# when several merges land together, so each tree is checked once.
build_merge_tree() {
    commit="$1"
    short="$2"
    tree="$("$GIT" rev-parse "$commit^{tree}")"
    if grep -qx "$tree" "$checked_trees"; then
        return 0
    fi

    tree_dir="$work/tree"
    rm -rf "$tree_dir"
    mkdir -p "$tree_dir"
    if ! "$GIT" archive -o "$work/archive.tar" "$commit" 2>"$work/err"; then
        printf 'cannot export the tree of merge %s\n' "$short" >&2
        sed 's/^/  /' "$work/err" >&2
        return 1
    fi
    # -m leaves the extracted files' mtimes alone: a checkout into a temporary
    # directory does not need the commit's timestamps, and restoring them can
    # fail on hosts that restrict utime.
    if ! tar -xmf "$work/archive.tar" -C "$tree_dir" 2>"$work/err"; then
        printf 'cannot unpack the tree of merge %s\n' "$short" >&2
        sed 's/^/  /' "$work/err" >&2
        return 1
    fi
    if [ ! -f "$tree_dir/Cargo.toml" ]; then
        printf 'merge %s has no Cargo.toml at its root\n' "$short" >&2
        return 1
    fi
    if ! (cd "$tree_dir" && CARGO_TARGET_DIR="$target" \
            "$CARGO" check --offline --workspace >"$work/cargo.log" 2>&1); then
        printf 'the tree of merge %s does not build\n' "$short" >&2
        sed 's/^/  /' "$work/cargo.log" >&2
        return 1
    fi
    printf '%s\n' "$tree" >> "$checked_trees"
}

# The message rules live in the hook.  These are the graph rules only: what
# the hook cannot see because it reads one message, not a parent list.
merge_rules() {
    commit="$1"
    short="$2"
    parent_count="$3"
    message="$work/message"
    subject="$(sed -n '1p' "$message")"
    bad=0

    # Restated here because the gate must not depend on a hook the author
    # installed by hand, even though it uses that hook's file to check prose.
    if ! grep -q '^Signed-off-by:' "$message"; then
        printf 'merge %s has no Signed-off-by trailer\n' "$short" >&2
        bad=1
    fi
    case "$subject" in
        "Merge "*) : ;;
        *) printf 'merge %s subject does not name a merge: %s\n' \
                "$short" "$subject" >&2
           bad=1 ;;
    esac

    if [ "$parent_count" -eq 2 ]; then
        # Git quotes the branch name, or names the pull request.  Either one
        # gives a bisect reader the line that came in.
        if ! printf '%s\n' "$subject" | grep -Eq "pull request #|'"; then
            printf 'merge %s subject names no source: %s\n' "$short" "$subject" >&2
            bad=1
        fi
    else
        # The first parent is the line integrated into; the sources are the
        # other parents, one line each.
        expected_sources=$((parent_count - 1))
        sources="$(grep -c '^Source: ' "$message" || true)"
        if [ "$sources" -ne "$expected_sources" ]; then
            printf 'merge %s brings %s source(s) but has %s Source line(s)\n' \
                "$short" "$expected_sources" "$sources" >&2
            bad=1
        fi
        if grep -q '^Source:[[:space:]]*$' "$message"; then
            printf 'merge %s has an empty Source line\n' "$short" >&2
            bad=1
        fi
    fi

    # The gate can see a strategy named in the body, not one that was used
    # silently.  A `Strategy:` line is an accountable claim a reviewer greps.
    if tail -n +2 "$message" | \
        LC_ALL=C grep -Eiq -- '-s[[:space:]]+ours|-X[[:space:]]+(ours|theirs)'; then
        if ! grep -q '^Strategy: ' "$message"; then
            printf 'merge %s names a strategy but has no Strategy: line\n' "$short" >&2
            bad=1
        fi
    fi

    if ! build_merge_tree "$commit" "$short"; then
        bad=1
    fi
    [ "$bad" -eq 0 ]
}

count=0
failed=0
merges=0
for commit in $commits; do
    short="$("$GIT" rev-parse --short "$commit")"
    subject="$("$GIT" log -1 --format=%s "$commit")"
    parent_list="$("$GIT" show -s --format=%P "$commit")"
    parent_count="$(printf '%s\n' "$parent_list" | wc -w | tr -d ' ')"
    "$GIT" log -1 --format=%B "$commit" > "$work/message"

    : > "$work/merge.err"
    merge_problem=0
    if [ "$parent_count" -ge 2 ]; then
        if ! merge_rules "$commit" "$short" "$parent_count" 2>>"$work/merge.err"; then
            merge_problem=1
        fi
    fi

    hook_problem=0
    if ! "$hook" "$work/message" >"$work/out" 2>&1; then
        hook_problem=1
    fi

    if [ "$merge_problem" -eq 0 ] && [ "$hook_problem" -eq 0 ]; then
        count=$((count + 1))
        if [ "$parent_count" -ge 2 ]; then
            merges=$((merges + 1))
            printf 'check-commits: merge %s: %s parent(s), tree builds\n' \
                "$short" "$parent_count"
        fi
        continue
    fi

    printf 'check-commits: %s %s\n' "$short" "$subject" >&2
    [ "$hook_problem" -eq 0 ] || sed 's/^/  /' "$work/out" >&2
    [ "$merge_problem" -eq 0 ] || sed 's/^/  /' "$work/merge.err" >&2
    failed=$((failed + 1))
done

if [ "$failed" -ne 0 ]; then
    printf '\ncheck-commits: %d of %d commit(s) in `%s` break the message or merge rules.\n' \
        "$failed" "$((count + failed))" "$RANGE" >&2
    printf 'docs/fmts/commits.md is the specification and RFC 0033 is the\n' >&2
    printf 'decision.  Fix the message with git commit --amend or a rebase,\n' >&2
    printf 'then re-run this check.\n' >&2
    exit 1
fi

# An empty range is the one result that must not borrow the wording of a pass.
# `HEAD` on `origin/master` with nothing unpushed is exactly this case, and a
# line reading "every message obeys the hook" over zero commits is a claim about
# nothing, which is the reading `AGENTS.md` refuses.  It is not a failure: a
# maintainer who committed and pushed already had the hook run at `git commit`.
if [ "$count" -eq 0 ]; then
    printf 'check-commits: no commits in `%s`, so no message was checked\n' "$RANGE"
    printf 'check-commits: this is not a pass for any message; commit on a branch\n'
    printf 'check-commits: so the range is non-empty, and install the hook\n'
    printf 'check-commits: (see docs/fmts/commits.md) so `git commit` checks it\n'
    exit 0
fi

suffix=""
if [ "$merges" -ne 0 ]; then
    suffix=" and $merges merge(s) pass the shape and tree checks"
fi
printf 'check-commits: %d commit(s) in `%s`, every message obeys the hook%s\n' \
    "$count" "$RANGE" "$suffix"
[ -z "$NOTE" ] || printf 'check-commits: %s\n' "$NOTE"
