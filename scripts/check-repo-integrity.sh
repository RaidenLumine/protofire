#!/usr/bin/env sh
# File: scripts/check-repo-integrity.sh
# Purpose: Nothing ignored is tracked, and nothing tracked is a build product.
#
# ## The rule
#
# A `.gitignore` describes what a build writes, and what a build writes must not
# be committed.  The two halves of that statement fail differently:
#
#   * a product this tree committed once (`tools/__pycache__` was, before the
#     rule that ignores it existed) is a product a clone pays for and nobody
#     reads;
#   * a file that is tracked **and** matches an ignore rule is the worse state,
#     because git keeps tracking it and the rule silently stops meaning what its
#     author thought.  `git add -f` is how that happens, and a rule added later
#     over an already-tracked file is the other way.
#
# The first is asked by name, against the product extensions this build writes.
# The second is asked by git itself, and the answer has to be empty.
#
# The patterns that matter are extension and directory-name patterns (`*.log`,
# `*.o`, `*.d`, `__pycache__/`), and git applies those at every depth from the
# file that states them.  A copy in each crate would be fourteen copies of a rule
# that already fires, and each copy is a file someone has to keep in step.
#
# A second `.gitignore` is now allowed only for an artifact written in that
# directory alone; RFC 0023 records why.  A root pattern copied into one is
# still drift, so the third check refuses it.  cargo writes one `target/` at
# the root, and that rule belongs here.
#
# The question "does the ignore set still describe the tree" is asked over the
# whole repository here, and the local question is asked at the file that
# answers it.
#
# That the patterns are *complete*.  A build product nobody has written a rule
# for is invisible to the second check, because git has nothing to compare it
# against; the first check names the extensions this build actually writes, so it
# catches those even with no rule.  A product in an extension neither list names
# is caught by a reader looking at the diff, which is what
# `docs/fmts/commits.md` asks for and what no script can do.
#
# Usage:
#   sh scripts/check-repo-integrity.sh

set -eu

cd "$(dirname "$0")/.."

GIT="${GIT:-git}"

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT INT TERM

# Extensions and names a build of this tree writes.  Each is the output of a
# command the gates run, and the list is closed on purpose: a new entry is a new
# thing a build writes, which is a fact worth a line in a diff.
PRODUCTS='*.pyc
*.pyo
*.o
*.d
*.log
*.disk
*.img
*.iso
*.rs.bk
*rustc-ice-*.txt'

# Check one: tracked and ignored.
#
# `--ignored` lists ignored paths, `--cached` restricts that to the index, and
# `--exclude-standard` applies the whole ignore set a clone would have: the
# `.gitignore` chain plus `.git/info/exclude`.
tracked_but_ignored="$("$GIT" ls-files --ignored --cached --exclude-standard)" || exit 1
if [ -n "$tracked_but_ignored" ]; then
    printf 'check-repo-integrity: tracked and ignored:\n' >&2
    printf '%s\n' "$tracked_but_ignored" | sed 's/^/  /' >&2
    printf '\nA file here is tracked, so editing it changes the commit, and ignored,\n' >&2
    printf 'so a reader believes it is a build product.  Either the rule is too wide\n' >&2
    printf 'or the file should not be tracked: `git rm --cached <path>`, or narrow\n' >&2
    printf 'the rule.\n' >&2
    exit 1
fi

# A tracked source may carry a product suffix when the root ignore list says
# so. Check one has already refused a tracked path that ends up ignored, and
# check three refuses a nested negation, so only an explicit rule in the root
# list can reach this exception.
is_root_source() {
    rule="$("$GIT" check-ignore -v --no-index -- "$1" 2>/dev/null || true)"
    [ -n "$rule" ] || return 1
    spec="$(printf '%s\n' "$rule" | cut -f1)"
    [ "$(printf '%s\n' "$spec" | cut -d: -f1)" = ".gitignore" ] || return 1
    case "$(printf '%s\n' "$spec" | cut -d: -f3-)" in
        '!'*) return 0 ;;
        *) return 1 ;;
    esac
}

# Check two: a tracked product by extension, unless a root negation names it.
#
# This is the check the `.gitignore` cannot make about itself: it names the
# products this build writes, so a `git add -f` of one is caught here even if a
# rule for it was never written. The source-file escape hatch is the same one
# the failure below tells a contributor to use.
tracked_products=""
for pattern in $PRODUCTS; do
    found="$("$GIT" ls-files -- ":(glob)**/$pattern" ":(glob)$pattern" 2>/dev/null | sort -u)"
    if [ -n "$found" ]; then
        for path in $found; do
            is_root_source "$path" && continue
            tracked_products="$tracked_products$path
"
        done
    fi
done
if [ -n "$tracked_products" ]; then
    printf 'check-repo-integrity: tracked build products:\n' >&2
    printf '%s\n' "$tracked_products" | sed '/^$/d; s/^/  /' >&2
    printf '\nEach of these is something a build writes.  Remove it with\n' >&2
    printf '`git rm --cached <path>`.  If it is a source file that happens to end\n' >&2
    printf 'this way, add a `!` rule for it to the root .gitignore and say why.\n' >&2
    exit 1
fi

# Check three: a nested ignore list is local.
#
# A nested list may add a rule for an artifact its directory writes, but it
# may not repeat a root rule or override one with a negation.  The question
# is asked with a root-only git view, so the nested file being inspected
# cannot answer for itself.  RFC 0023 records the decision and its reason.
"$GIT" ls-files | python3 - "$work" "$GIT" <<'PY'
import os
import re
import subprocess
import sys

work, git = sys.argv[1], sys.argv[2]
root_view = os.path.join(work, "root-only")
os.mkdir(root_view)
with open(".gitignore", "rb") as src:
    data = src.read()
with open(os.path.join(root_view, ".gitignore"), "wb") as dst:
    dst.write(data)
subprocess.run([git, "init", "-q"], cwd=root_view, check=True)

wildcard = re.compile(r"(?:\*+|\?+|\[[^\]]*\])+")


def probe_for(pattern):
    # A representative path for an ordinary ignore pattern.
    p = pattern.strip()
    if p.startswith("/"):
        p = p[1:]
    if p.endswith("/"):
        return p + "probe"
    match = wildcard.search(p)
    if match:
        return p[: match.start()] + "probe" + p[match.end() :]
    return p


problems = []
tracked = subprocess.check_output([git, "ls-files"], text=True).splitlines()
for ignore_file in tracked:
    if not ignore_file.endswith("/.gitignore"):
        continue
    directory = os.path.dirname(ignore_file)
    kept = 0
    with open(ignore_file, encoding="utf-8") as handle:
        for lineno, raw in enumerate(handle, 1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            if line.startswith("!"):
                problems.append(
                    "%s:%d: nested ignore rule is a negation: %s"
                    % (ignore_file, lineno, line)
                )
                continue
            probe = os.path.join(directory, probe_for(line))
            result = subprocess.run(
                [git, "-C", root_view, "check-ignore", "-q", "--no-index", probe]
            )
            if result.returncode not in (0, 1):
                problems.append(
                    "%s:%d: cannot check pattern %s" % (ignore_file, lineno, line)
                )
                continue
            if result.returncode == 0:
                problems.append(
                    "%s:%d: pattern %s is already covered by the root ignore list"
                    % (ignore_file, lineno, line)
                )
                continue
            kept += 1
    if kept == 0:
        problems.append("%s: no pattern local to this directory" % ignore_file)

if problems:
    print("check-repo-integrity: nested ignore list is not local:", file=sys.stderr)
    for problem in problems:
        print("  " + problem, file=sys.stderr)
    print(
        "\nA nested list is for artifacts only that directory writes.",
        file=sys.stderr,
    )
    print(
        "Delete a root rule here; keep only patterns the root list does not apply.",
        file=sys.stderr,
    )
    print("See RFC 0023 for the decision.", file=sys.stderr)
    sys.exit(1)
PY

printf 'check-repo-integrity: nothing ignored is tracked, no build product is tracked, no root rule is copied\n'
