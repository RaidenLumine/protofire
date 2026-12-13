# RFC 0033: Allow merges in the history

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-13
- **Supersedes:** none

## Summary

Let `master` be a DAG rather than a line. A branch may land through a merge
commit, and the merge may be an ordinary two-parent merge, an octopus merge with
three or more parents, or a strategy merge (`-s ours`, `-X ours`, `-X theirs`).
This reverses the settled policy in `docs/fmts/commits.md` §8 and
`CONTRIBUTING.md`, which refuse a merge because `master` lands by fast-forward.
The reason is collaboration: a linear, fast-forward-only history makes every
pull request rebase onto the tip, so one merged branch forces every other open
branch to rebase and force-push, resolving the same conflicts again. Keeping a
merge instead records that a line of work was integrated as a unit, with its
source as the second parent. This is only about the shape of the history and
the rules that check it: no release cadence, tag trust chain or branch
restriction comes with it. This RFC decides the shape and the rules; changing
the gate is the implementation commit that follows acceptance.

## Motivation

The current rule is sound for one author. It stops being free with several
people working at once. With `master` linear and `--ff-only` mandatory, every
branch must be rebased onto the tip before it lands. When one branch merges,
every other open branch is now behind, so each is rebased and force-pushed,
and the same conflict is resolved by different people in different branches.
A merge commit records none of that: the history cannot say "these five commits
arrived together, from that tree", because there is no second parent to point
at the source.

A merge commit records that fact in history. It is an integration event with
two parents: the first is the line being integrated into, the second is where
the work came from. A reader can follow `git log --graph`, see where a branch
entered, and bisect a regression to the merge itself. The topology is not
decoration; it is the record of what was integrated together and when.

The reason to change is narrow: maintaining a linear history is unnecessary
work when several people land changes together. It costs a rebase and a
force-push on every open branch each time one branch merges, and buys nothing
that a checked merge cannot also buy. This decision changes only that rule.
It sets no release cadence, adds no tag trust chain, and restricts no branch
from being merged; those are separate questions this tree has not asked.

That is why this is an RFC and not a commit: the linearity rule is stated as
settled in three places, and a decision recorded as settled is changed by a
decision document, not by editing a script.

## Current state

Three files state the linear policy, and one hook carries a latent hole that
only becomes dangerous once merges are allowed:

- `docs/fmts/commits.md` §8 says a merge commit in the range is refused, and
  gives the reason: `master` lands by fast-forward and a merge cannot be
  fast-forwarded. It names the fix as `git rebase origin/master`.
- `CONTRIBUTING.md` says "Rebase, do not merge", lands with
  `git merge --ff-only <branch>`, and states that `--ff-only` is not a
  preference but what makes linearity a fact.
- `scripts/check-commits.sh` counts parents with
  `git rev-list --parents -n 1 | wc -w`: a commit with two or more parents
  (more than two words) is reported as a merge, the range fails, and the author
  is told to rebase.
- `scripts/hooks/commit-msg` step 3 exits 0 for any subject starting with
  `Merge ` or `Revert `, **before** the ASCII, length, body, `Signed-off-by`
  and trailer-order checks. Today that exemption is harmless because there are
  no merge commits to land. Once merges are allowed it becomes a hole: a merge
  subject skips the signature check, so a signed-off-by-free merge would pass
  the only gate that reads commit messages.

`docs/roadmap.md` and `docs/status.md` describe the current shape as a settled
decision, so this is a change of policy, which is exactly the case the RFC
process in `docs/rfcs/README.md` exists for.

## Design

### The shape of the history

`master` becomes a DAG rather than a line. A landing may fast-forward when the
branch is already a descendant, and otherwise creates a two-parent merge. The
integration command changes from `git merge --ff-only <branch>` to
`git merge <branch>`: fast-forward when git can, merge commit when it cannot.
That keeps a merge only where two lines of work must be joined. It is not
`git merge --no-ff` everywhere, which would fill the log with empty merges
for no information.

A contributor still rebases their **own unpublished** work before review, and
`git rebase --autosquash` still folds fixups. What changes is published work:
a branch already integrated into `master` is never rewritten underneath the
merge that names it. `git push --force-with-lease` stays the rule for a branch
that has not been integrated yet.

### The three merge shapes

**An ordinary merge** has two parents: one topic branch joined to `master`.
Its subject is generated by git (`Merge branch 'name'`) and its body names what
came in and why. It carries `Signed-off-by:` from the integrator, as every
commit does.

**An octopus merge** has three or more parents and joins several independent
topics in one commit. Its body lists each parent branch, because a reader
running `git bisect` on the merge needs to know which line a regression came
from.
The `parents > 2` test in `scripts/check-commits.sh` currently rejects this
shape outright; the new rule accepts it when the sources are listed.

**A strategy merge** is where `-s ours` and `-X ours` / `-X theirs` live. This
is the dangerous shape and the reason this RFC states an explicit obligation.
`-s ours` records a merge whose tree is exactly the first parent: it declares
integration while discarding the other side's content. That is precisely the
defect RFC 0032 refuses to let a gate hide: work that looks wired in but was
never executed. So a strategy merge must carry a `Strategy:` line in the body
naming the option used and the reason:

```
Strategy: ours: the change landed in <sha>; this merge records the branch only
```

The gate can check that the declaration is **present**, not that it is
**true**: a message cannot reveal which tree a strategy produced. Like
`Signed-off-by:`, the line is an accountable claim a reviewer can grep, not a
technical proof. A merge that used `-s ours` without the line is refused; a
merge that declares a strategy it did not use is a review defect, the same
class as a false sign-off.

### The hook's exemption becomes a hole

Today `scripts/hooks/commit-msg` step 3 does `"Merge "*|"Revert "*) exit 0`
before every other check, so a `Merge …` subject skips the subject rules **and**
the `Signed-off-by:` check. That is harmless while no merge exists. Once merges
land it becomes a privilege: the one commit shape that builds the shared
history would be the one shape nobody signed.

The exemption is narrowed, not removed. Git generates the subject of a merge,
so the rules that inspect prose written by the author (type prefix, imperative
mood, generic-word list) do not apply to it. The rules that protect the
history do: `Signed-off-by:`, ASCII body, wrapped body, trailer order. A
`Revert …` subject is treated the same way: git generates its subject, but the
revert is a new commit with an author who must sign it.

A subject that merely *starts* with `Merge ` is not proof of two parents; any
author can type it. So the hook's narrowed exemption only relaxes prose rules;
the check that a commit really is a merge, and that its declared sources match
its parents, belongs to `scripts/check-commits.sh`, which reads the graph.

### What `check-commits.sh` checks instead

The script stops failing on `parents > 2` and starts checking merge commits:

1. A merge must carry `Signed-off-by:`, enforced by the hook and restated here
   because the gate must not depend on a hook the author installed by hand.
2. The parent count decides the shape. Two parents need a subject naming the
   branch. Three or more need a body listing every source, one per line, so
   bisect has a map.
3. A strategy merge needs the `Strategy:` line described above. A merge whose
   body names a strategy is checked for the line; the gate cannot detect an
   undeclared `-s ours` from the message alone, and says so rather than
   pretending it can.
4. Every merge commit's tree must pass the same gate as an ordinary commit.
   A bisect landing on a merge must find a buildable tree, so an unbuilt or
   red intermediate state cannot be sealed inside a merge.

The range stays `origin/master..HEAD`. The script still refuses a commit whose
parents it cannot resolve, for the same reason it refuses an unresolvable
range: a check that walked nothing must not read as a pass.

### Why these rules go into the gate

This tree keeps what it can in CI. A rule that lives only in prose is a rule
that drifts, and the drift is invisible until a merge that violates it has
already landed. So the obligations above are checks in
`scripts/check-commits.sh` and `scripts/hooks/commit-msg`, not guidance in
`docs/fmts/commits.md` alone. The gate cannot prove a declared strategy was
actually used, and it says so. For what it can see (parent count, sign-off,
source list, declaration) it refuses rather than warns. This is the same rule
the tree applies to every other claim it makes: if a rule can be checked, it
is checked, not left to a reviewer's memory.

### What changes in the documents

Three places state the old rule and all three move with the decision:
`docs/fmts/commits.md` §8 drops "a merge commit in the range is refused",
`CONTRIBUTING.md` replaces "Rebase, do not merge" and the `--ff-only` landing
command with the merge-aware flow, and `AGENTS.md` updates its one-line gate
summary. These edits are the implementation of this RFC, not this RFC itself;
they land with the gate change so the document and the code agree in one
commit.

## Alternatives

1. **Keep ff-only linear history.** This is today's rule and it is simple,
   but every new branch must be rebased onto a moving `master`, so one merged
   PR forces a rebase and force-push on every open PR. Review diffs drift as
   the base moves. Rejected: it does not scale to several people landing work
   at once, which is the reason for the change.

2. **Squash every PR into one commit on `master`.** This keeps `master` linear
   without rebasing contributors, and is what hosting platforms do by default.
   It also throws away every intermediate commit, so bisect lands on one large
   change and cannot narrow it down; `docs/fmts/commits.md` §8 already requires
   "nothing is squashed at merge" for that reason. Rejected.

3. **Allow ordinary merges only; ban octopus and strategy merges.** This
   fixes multi-person landing with a smaller surface, and is a serious option.
   It is not taken because a banned strategy merge does not stop: it just
   moves to a merge made outside the gate with no `Strategy:` declaration.
   Keeping it in the gate and requiring the declaration is the safer half.

4. **Leave the `Merge`/`Revert` hook exemption intact.** Smallest diff, but it
   makes the commits that build shared history the only unsigned ones.
   Rejected: the exemption was written for a tree with no merges; its premise
   is gone.

## Drawbacks

- `git log` becomes a graph. Readers must reach for `--graph --first-parent`
   to follow one line, and the simple linear story is lost.
- A git-generated merge subject carries little information, so the body must
   name the sources. A merge with an empty body is a merge nobody can bisect
   usefully.
- Bisect across an octopus merge is ambiguous without the source list, which
   is why the list is mandatory rather than advised.
- `-s ours` can declare integration that did not happen. The `Strategy:` line
   makes the claim greppable but cannot make it true; a dishonest sign-off
   remains possible. The gate accepts this limit explicitly.
- Narrowing the hook exemption changes behaviour for `Revert …` commits that
   were previously unsigned. They will need a sign-off from the day this
   lands.

## Compatibility and migration

No ABI, syscall number, disk format, boot line or evidence row changes. This
is a history-shape and gate-policy change only.

Published history is not retroactive, as `docs/fmts/commits.md` already says:
merges that predate this decision are not rechecked, and the linear commits
already on `master` stay as they are. The change takes effect at the commit
that flips the gate. From that point a range may contain merges; before it,
one may not. `scripts/check-commits.sh` reports which rule it applied so a
reader of a past gate run can tell.

When the gate flips, `check-commits.sh`, the hook, and the three documents
move in the same commit. A tree with the gate flipped but the documents still
saying "rebase, do not merge" is the inconsistency this tree refuses.

## How this is proven

The implementation commit carries mutation tests, so the new rules are shown
to refuse what they claim to refuse:

- `check-commits.sh` accepts an ordinary two-parent merge with a source in the
  subject and a sign-off; accepts an octopus merge whose body lists each
  source; accepts a strategy merge carrying `Strategy:`.
- The same check refuses an octopus merge with no source list, and refuses a
  strategy merge with no `Strategy:` line. A check that only fed it green logs
  would prove nothing.
- The hook refuses a `Merge …` subject with no `Signed-off-by:`, the exact
  case the old exemption let through, and still accepts an ordinary signed
  `fix: …` commit unchanged.
- `sh scripts/verify.sh p0` passes with the changed gate, and
  `sh scripts/check-docs.sh` resolves every path cited here.

This document stays `Draft` until the commit that changes the gate; it moves
to `Accepted` with that decision and to `Implemented` when the gate change is
in the tree.

## Unresolved questions

- Whether a fast-forward landing should be forced to `--no-ff` so every
  integration has a merge commit. The design above lets git fast-forward when
  it can; a reader who wants every integration recorded would choose the
  stricter rule instead.
- Whether `-s ours` should be banned outright rather than declared. The
  declaration is chosen so the merge stays visible to the gate; the ban is the
  stricter option if a real merge shows the declaration is not enough.
- Whether the source list in an octopus body needs to name commit hashes as
  well as branch names. Branch names are movable; a hash would pin the
  sources at integration time but make the body noisier.
