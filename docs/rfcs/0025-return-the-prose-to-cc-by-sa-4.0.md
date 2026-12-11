# RFC 0025: Return the prose to CC BY-SA 4.0

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-11
- **Supersedes:** none

## Summary

The prose half of this tree moves from CC BY 4.0 back to CC BY-SA 4.0.
The source half stays Apache-2.0.  The maintainer has obtained explicit
permission from the two outside contributors whose documentation commits
were made under CC BY 4.0, so the switch covers the whole corpus.

## Motivation

The maintainer has decided to return the prose to CC BY-SA 4.0.  Commit
`de414291` records the earlier choice to move it to CC BY 4.0; this
decision reverses that choice.

The current state is written down in `LICENSES/README.md`, `NOTICE`,
`README.md`, `AGENTS.md`, `CONTRIBUTING.md` and `MAINTAINERS`, and the
legal code lives beside the licence README.  All of those have to move
together: a tree whose declarations disagree about its own licence is
worse than either choice.

## Current state

- `LICENSES/README.md` splits by file type: source under Apache-2.0,
  prose, every `.md`, under CC BY 4.0.  Its earlier section records the
  `de414291` choice.
- `NOTICE` names CC BY 4.0 and the `by/4.0/legalcode` URL.  `README.md`,
  `AGENTS.md`, `CONTRIBUTING.md` and `MAINTAINERS` repeat the same
  choice; `MAINTAINERS` qualifies `docs/` as prose under CC BY 4.0.
- The old CC BY licence text carries the CC BY 4.0 legal code.  The tree
  no longer has a CC BY-SA text: `de414291` renamed it away.
- The `DCO` says a contribution lands under the licence the file
  indicates.  `de414291` landed on 2026-11-08.  Every documentation
  commit by comyugetsu is from 2026-11-18 or later, and yeyu's
  documentation commit `481ce1ea` is from 2026-12-08, so neither
  contributed prose under the earlier CC BY-SA period.  Both signed
  under CC BY 4.0.
- The maintainer has obtained explicit permission from comyugetsu
  <475567850@qq.com> and yeyu <2969033575@qq.com> to license their
  documentation contributions under CC BY-SA 4.0.  `AUTHORS` records
  them; nothing in `AUTHORS` carries legal weight, so the permission is
  recorded here instead.
- `Cargo.toml` declares `license = "Apache-2.0"` for the workspace,
  and no source file carries a CC BY header.

## Design

- Prose this tree wrote returns to CC BY-SA 4.0: every Markdown document it
  authored, `NOTICE`, and the prose in the licence README.  The third-party
  documents under `vendor/` keep their own licences.  Source files keep
  Apache-2.0, including rustdoc comments, because the split is by file type
  and this decision does not redraw it.
- The old CC BY licence text is replaced by
  `LICENSES/CC-BY-SA-4.0.txt`.  The text is the legal code this tree
  carried before `de414291`, recovered from that commit's parent
  rather than fetched again.  It has eight sections and Section 3's
  `b. ShareAlike`, which are the shape only BY-SA has.
- Every declaration is updated to name CC BY-SA 4.0 and the
  `by-sa/4.0/legalcode` URL.  `LICENSES/README.md` keeps the history of
  the earlier choice and describes what CC BY-SA asks: attribution and
  share-alike for adapted material.
- No contribution is grandfathered under CC BY 4.0: the permission
  from both outside contributors covers their documentation commits,
  and the tree can state one licence for all of its prose.
- No gate, ABI, format or machine changes.  This is a licence and
  documentation change only.

## Alternatives

- Keep CC BY 4.0.  Rejected; this decision reverses the choice.
- Move only new prose to CC BY-SA and leave the old contributions under
  CC BY 4.0.  Rejected: permission from both outside contributors
  removes the need for a split corpus.
- Move the source half too.  Rejected: the split is by file type and
  this decision does not redraw it.

## Drawbacks

- The boundary between Apache-2.0 source and CC BY-SA prose stays a
  file-type rule.  A paragraph inside a `.rs` doc comment remains
  Apache-2.0; this is unchanged from the current split, but it is
  still a boundary a reader has to know.
- Adaptations of the documentation now carry the same licence.
  Quoting a paragraph in an issue or a model's context is not an
  adaptation of the corpus; publishing a derived manual is.
- The legal code is restored from this tree's own history.  It is the
  text the tree shipped before `de414291`, checked for the eight
  sections and the ShareAlike clause, not a fresh network fetch.
- Two licence texts must still be maintained, one per side of the
  split.

## Compatibility and migration

- No code, syscall ABI, on-disk format, image or boot line moves.
- All declarations and the licence text land in one commit, so there
  is no intermediate state where the tree claims two different prose
  licences.
- Copies and forks made while the tree was CC BY 4.0 keep their own
  licence.  This decision governs this tree's documentation from the
  commit that lands it onward.
- Contributors signing the DCO after this change certify under the
  licence the files then indicate, which is CC BY-SA 4.0 for prose.

## How this is proven

- `sh scripts/verify.sh p3` is green.  It includes `check-docs.sh`,
  which resolves every path a document cites, so a stale reference to
  the old licence text fails.
- `sh scripts/check-rfcs.sh --record` regenerates the RFC index from
  the documents, and `sh scripts/check-rfcs.sh` then passes.
- No declaration states CC BY 4.0 as the current licence: the six
  declarations this record names are now checked by
  [`scripts/check-licences.sh`](../../scripts/check-licences.sh), which
  finds only CC BY-SA 4.0 as the live choice.  The older licence is named
  only as history, tied to `de414291`, and in this record.
- `sh scripts/check-commits.sh <range>` and `git diff --check` pass
  on the commits that land this decision.
