# RFC 0028: Check the maintainer map in p0

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-12
- **Supersedes:** none

## Summary

Issue 5 proposed four gates. RFC 0027 landed three and deferred the fourth
because RFC 0024 had not yet settled what a `MAINTAINERS` entry means. RFC 0024
is now accepted and implemented, so the fourth gate can be stated precisely:
every entry names a maintainer who appears in `AUTHORS`, and every `F:` field
matches at least one tracked path. This is a mechanical check of an existing
policy, not a change to who reviews what.

## Motivation

`MAINTAINERS` currently says its path rules are what "scripts will implement
when there is a script". A reader can still check the file by hand, but a typo
in an `F:` field or an `M:` name that is not in `AUTHORS` leaves an entry that
looks like coverage and answers nothing. That is the same failure the marker,
licence and inventory gates were added to prevent.

RFC 0027 records the deferral and says the decision is later, not a blocker.
RFC 0024 has since fixed the meaning of `M:`, `R:` and `F:`, added the
`tools/rag/` entry, and is implemented. The gate no longer has to guess what
it is enforcing.

## Current state

- `MAINTAINERS` is split into entries by blank lines. Each entry has one or
  more `M:` lines, zero or more `R:` and `F:` lines, and a `T:` summary.
- `AUTHORS` records contributors as `Name <address>`, one per non-comment
  line. The three current maintainers all appear there.
- `F:` values are either the wildcard `*`, a directory prefix such as
  `arch/` or `fs/`, or an exact file such as `justfile` and
  `docs/fmts/syscall-abi.md`.
- No check reads `MAINTAINERS` today. `scripts/verify.sh` runs the other
  text gates in `p0`.

## Design

A new `p0` script reads `MAINTAINERS` and `AUTHORS` and uses `git ls-files`
for the set of tracked paths. It splits `MAINTAINERS` into entries at blank
lines and ignores the header comments before the first entry. For each entry
it refuses:

- no `M:` line, or an `M:` value that does not equal a contributor line in
  `AUTHORS`;
- no `F:` line;
- an `F:` value that matches no tracked path. The wildcard matches when the
  tree has any tracked path, which is the fallback entry's meaning. A
  non-wildcard value matches a tracked path exactly, or as a directory
  prefix followed by `/`.

The script prints one `MAINTAINERS:entry: reason` line per offence and a
count, then exits non-zero if any offence was found. It is called from
`run_p0` beside the other text gates, with a failure message that names the
rule.

The sentence in `MAINTAINERS` that says the path rule is for a script "when
there is a script" is updated in the commit that adds the check. The review
rule itself stays where RFC 0024 put it: the gate checks the map, it does
not decide which reviewer a change needs.

## Alternatives

1. **Require `R:` values to be in `AUTHORS` too.** Rejected: Issue 5 names
   `M:` only, and a reviewer need not be a past contributor. Adding the rule
   here would change policy under a gate that was proposed as mechanical.
2. **Require every tracked path to be named by an `F:` field.** Rejected:
   the whole-tree fallback already covers every path, and a file can be
   covered by a broad prefix on purpose. Coverage is not what a stale entry
   gets wrong.
3. **Use `find` instead of `git ls-files`.** Rejected: a build output or a
   scratch file would make a typo'd pattern look valid. The gate checks the
   tree a commit records, not the working directory's extras.
4. **Resolve the most specific owner for every path.** Rejected: that is a
   review-routing tool, not a check that the map is well formed. A gate that
   did both would mix two failures in one report.

## Drawbacks

One more `p0` step runs `git ls-files`, so it needs a real checkout. CI and
the development host both have one; a source archive cannot run the gate,
and that is consistent with the commit-message gate, which also reads
history.

The pattern language stays deliberately simple. A typo that still names an
existing directory passes, and a directory prefix that is broader than the
entry's intent passes too. The gate catches entries that name nothing, not
entries that name the wrong thing; a reviewer still reads `T:`.

## Compatibility and migration

No ABI, disk format, boot line, machine or test-count change. All current
entries already satisfy the rule, so `MAINTAINERS` keeps its maintainers and
paths. The only migration is the header sentence pointing at the check once
it exists.

## How this is proven

- A planted `F:` field that matches no tracked path is refused, and a
  planted `M:` name absent from `AUTHORS` is refused. Both are reverted
  before the gate lands.
- `sh scripts/verify.sh p0` and `sh scripts/verify.sh p3` pass on the clean
  tree after the gate lands.
- `sh scripts/check-commits.sh` passes over the two commits this decision
  needs: this RFC's acceptance and the gate.
- `git diff --check` is clean.

## Unresolved questions

- Whether `R:` values should also be checked against `AUTHORS` is left for a
  later policy decision. It is not part of this gate.
