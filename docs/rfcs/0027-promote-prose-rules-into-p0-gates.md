# RFC 0027: Promote prose rules into p0 gates

- **Status:** Accepted
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-12
- **Supersedes:** none

## Summary

Three rules are still prose only: no debug markers in a landed change, every
file-level `allow(dead_code)` says when it can go, and the licence declarations
name the tree's current choice. The shelf counts in `docs/tree.md` are prose
too, and already drifted once. This decision adds three small `p0` gates for
those facts and removes the duplicate prose where a gate now says the same
thing.

The gates are deliberately narrow. They refuse named marker forms, not the
word `probe`; file-level dead-code suppressions, not every item-level one;
and the declarations the tree actually publishes, not every mention of a
licence in the corpus.

## Motivation

`AGENTS.md` says a rule that can be a gate belongs in a gate. It also says a
probe must not be left in a commit and a file-level `allow(dead_code)` must
carry its removal condition. `docs/fmts/comments.md` says there is no
`FIXME`, `XXX`, `HACK` or `WARNING` in the codebase. None of that is mechanical
today. Issue 15 of the audit proposed four new gates; three are cheap and
unambiguous once their subjects are stated precisely, and the fourth depends
on the maintainer policy RFC 0024 is still guiding.

The licence declaration has the same shape. RFC 0025 says a search of the six
places that state the prose licence finds only CC BY-SA 4.0 as the live
choice, but `scripts/check-docs.sh` only resolves paths. A wrong licence
string can sit in `NOTICE` with every document citation intact.

The shelf counts have already been wrong: `docs/tree.md` said drivers had five
crates and libs twelve when both had thirteen. Issue 4 corrected the prose,
but prose is what drifted. A gate can count manifests.

## Current state

- `scripts/verify.sh` runs 21 checks at `p0` and above. They cover formatting,
  source headers, comment punctuation, document paths, RFC consistency,
  commit messages, builds, tests, the boot, the censuses and clippy. None
  reads a marker, a licence declaration or a shelf count.
- `docs/fmts/comments.md` quotes the four forbidden markers in a backticked
  sentence and a review checklist. A marker gate must not refuse the document
  that explains the rule.
- The tree uses `probe` as an ordinary verb for hardware and log probes:
  `Apic::probe`, `gicv2m::probe` and `KernelLog::probe` are examples. A gate
  that banned the word would refuse working code.
- Two files have a file-level `#![allow(dead_code)]`, both with a `When to
  remove:` line above them. Dozens of item-level suppressions mark on-disk
  fields that the parser does not read, and several are inline with a reason.
- Six files state the prose licence: `README.md`, `AGENTS.md`,
  `CONTRIBUTING.md`, `MAINTAINERS`, `NOTICE` and `LICENSES/README.md`. Only
  `NOTICE` carries the legal-code URL. `LICENSES/README.md` names CC BY 4.0
  once as history, in a sentence naming commit `de414291`.
- `docs/tree.md` says in prose that `drivers/` and `libs/` hold thirteen
  crates, `apps/` three and `arch/` four. The counts are correct now but not
  machine-readable.

## Design

### 1. `scripts/check-markers.sh`

The script walks tracked and untracked files with a `.rs`, `.sh`, `.py` or
`.md` suffix, excluding `target/` and `vendor/` the way the other text gates
do. For each line it removes inline code spans delimited by backticks before
matching. That is what lets `docs/fmts/comments.md` quote a forbidden marker
without an exemption list, and what lets this RFC name the same markers.

It refuses:

- the whole words `FIXME`, `XXX`, `HACK`, `WARNING` and `TEMPORARY`, outside
  a code span, in any of those files;
- the phrase `temporary probe`, case-insensitive, outside a code span;
- a file-level `#![allow(dead_code)]` with no `When to remove:` line in the
  twenty lines above it.

Whole-word matching and code-span stripping are both part of the rule. A
variable named `WARNING_THRESHOLD` is a threshold, not a marker. A `probe`
method is hardware work and stays legal; the phrase the gate refuses is the
one a temporary debug aid uses.

Item-level `#[allow(dead_code)]` is out of scope. Those attributes sit on
format fields and single items, where the reason is often inline and where a
twenty-line preamble would be worse than the suppression. The rule in
`AGENTS.md` is narrowed to the file-level form, which is the one that hides a
whole file from the compiler.

The script prints one `path:line: reason` per offence and a count, then exits
non-zero if any offence was found.

### 2. `scripts/check-licences.sh`

The script checks the six declarations by name rather than searching the
whole corpus, because the corpus includes `vendor/` and RFCs that describe
the old licence as history.

For each named file it requires the string `CC BY-SA 4.0`. It requires
`https://creativecommons.org/licenses/by-sa/4.0/legalcode` in `NOTICE`, the
one place that links the legal code. It refuses `CC BY 4.0` and
`by/4.0/legalcode` in those files unless the line also names `de414291`, the
commit whose choice is being described. That exception is historical by
construction: a new declaration of the old licence will not name that commit.

It also refuses a `CC BY` or `Creative Commons` header in the first twenty
lines of any tracked `.rs` file. Source is Apache-2.0 by file type, and a
per-file prose header redraws that boundary without a decision.

### 3. `scripts/check-docs-inventory.sh`

`docs/tree.md` gains a small table that the gate parses and a reader can see:

```text
| Shelf | Crates |
|---|---:|
| `arch/` | 4 |
| `drivers/` | 13 |
| `libs/` | 13 |
| `apps/` | 3 |
```

The script reads each row, counts `Cargo.toml` files under the named shelf
excluding `target/`, and fails on a mismatch. It also fails when a shelf that
has a row disappears, so deleting the last crate is not a way to pass. The
prose sentence keeps its words; the table is the part a machine reads.

`drivers/`, `libs/`, `arch/` and `apps/` are the shelves whose counts the tree
states. A single-crate directory is a crate and has no count to keep.

### Wiring and prose

Each script is called from `run_p0` next to the check it resembles: markers
beside comment punctuation, licences beside document checks, inventory beside
the census-style checks. A failing step uses `fail` with a sentence naming the
rule.

Where a gate now states a fact, `AGENTS.md` and `docs/fmts/comments.md` say
which gate states it instead of repeating the matching rule. The reason for
the rule stays in the document; only the mechanical statement moves.

`check-maintainers.sh` is deferred. RFC 0024 is still deciding what
`MAINTAINERS` entries mean, and a gate that counts entries whose meaning may
change would have to be rewritten.

## Alternatives

1. **Ban the word `probe` everywhere.** Rejected: it names a normal operation
   in several drivers and the logger. The gate would refuse code that is not
   a debug aid, and contributors would rename working methods to satisfy it.
2. **Require `When to remove:` above every `allow(dead_code)`.** Rejected:
   most are item-level annotations on wire-format fields, often with an inline
   reason. The change would touch dozens of files and add noise without
   making a file-level suppression any easier to catch.
3. **Extend `check-docs.sh` to check licence text.** Rejected: it answers one
   question, whether a cited path exists. A licence gate answers a different
   question, and combining them would make both harder to mutate-test.
4. **Keep the shelf counts as prose and parse the sentence.** Rejected: the
   sentence uses number words and changes with editorial style. A table in a
   document a reader already reads is a stable contract.

## Drawbacks

Three more `p0` steps add a little time to every run. The text scan reads
files twice, once for punctuation and once for markers; both are cheap next
to a build.

A contributor can hide a marker inside backticks. The exception is deliberate:
the documents that define and audit the rule have to quote it. Hiding a real
debug marker that way is a choice no gate can catch, the same as any other
intentional evasion.

The shelf table duplicates a count that `cargo metadata` already knows. That
is the point: `tree.md` is the human map, and a map that disagrees with the
tree is the defect the gate exists to find. Moving a crate means moving a
table cell in the same commit.

## Compatibility and migration

No ABI, format, boot line, machine or test count changes. The three gates are
documentation and tooling only. They land in separate commits, each with its
own mutation check, so an intermediate state has a subset of the gates and no
false promise that all three exist.

Files that already satisfy a rule need no edit. The two file-level suppressions
already have their removal condition. The six licence statements already name
CC BY-SA 4.0. The shelf table is the only new content, and its numbers are the
ones Issue 4 measured.

## How this is proven

- For each gate, a planted defect is refused: a `TEMPORARY` comment and a
  file-level `allow(dead_code)` without a removal line; an old licence string
  in `NOTICE`; and a wrong shelf count in `docs/tree.md`. Each is reverted
  before the commit that lands its gate.
- `sh scripts/verify.sh p0` and `sh scripts/verify.sh p3` pass with the clean
  tree after each gate lands.
- `sh scripts/check-commits.sh` passes over the four commits the decision
  needs, including this RFC's acceptance and the three gates.
- `git diff --check` is clean.

## Unresolved questions

- Whether `check-maintainers.sh` becomes cheap enough after RFC 0024 settles
  the meaning of its entries. That is a later decision, not a blocker.
