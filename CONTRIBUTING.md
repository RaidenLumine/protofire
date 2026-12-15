# Contributing

## What this tree is

A `no_std` bare-metal kernel for x86_64, aarch64 and riscv64, organised as a
workspace of crates so that every part of it can be built and tested on its own.
`docs/architecture.md` says why the crates are where they are; this document says
what a change has to satisfy.

## The floor

```sh
sh scripts/verify.sh
```

That is `p0`, the daily floor and the whole of what "green" means for an
ordinary change.  RFC 0041 records why the expensive checks moved out of it.
The tiers accumulate, so `p1` runs `p0` and adds more, and so on.

- **`p0`** runs `cargo fmt --check`, `check_source_headers`,
  `scripts/check-comment-punctuation.sh`, `scripts/check-markers.sh`,
  `scripts/check-docs.sh`, `scripts/check-licences.sh`,
  `scripts/check-docs-inventory.sh`, `scripts/check-maintainers.sh`,
  `scripts/check-rfcs.sh`, `scripts/check-commits.sh`,
  `cargo xtask check-justfile`, `cargo test --workspace`, the six ratchet
  scripts (`check-arch-fanout.sh`, `check-layering.sh`, `check-crate-tests.sh`,
  `check-repo-integrity.sh`, `check-ignored-files.sh`, `check-absent-list.sh`)
  and one `x86_64-unknown-none` kernel build.  A separate workspace build is
  not repeated because `cargo test --workspace` compiles every workspace
  member.
- **`p1`** adds `cargo doc --workspace`, `cargo clippy` on the host and each
  bare-metal target with `--all-features`, and the aarch64 and riscv64 kernel
  builds.  CI runs this static release tier.
- **`p2`** adds `cargo xtask check --machine <machine>` for each machine with
  an image, the x86_64 hotplug run, `cargo xtask check-load` and
  `cargo xtask check-shell`.  A boot that does not print its required lines is
  a failure.  `VERIFY_NO_BOOT=1`, `VERIFY_NO_LOAD=1` and `VERIFY_NO_SHELL=1`
  decline the three boot steps and print that they did.
- **`p3`** adds the foreign judges.  Each `scripts/check-<format>-image.sh`
  mounts a volume its own tool made and hands the result to that tool's
  checker.  `VERIFY_NO_JUDGES=1` declines them and prints that it did.

Moving a check to a later tier does not make it optional or weaker.  A change
that claims a release tier has to say which one it ran.

`just --list` is the short form of the commands; the recipes are one line each
and name the command they run.  `cargo xtask check-justfile`, in p0, refuses a
recipe that adds an argument, a condition or a second command.

## Continuous integration

`.github/workflows/ci.yml` runs `scripts/ci.sh` on every pull request.  It runs
`sh scripts/verify.sh p1` plus `scripts/check-commits.sh` over the pull request
commits, so it keeps the static release checks and leaves the boot tiers and
the foreign judges to the contributor's development host.  CI does not reach
`p2` or `p3`: a runner may have no QEMU and no `/dev/kvm`, and the load boot
also needs `mcopy`, which a runner does not install.

Two rules follow from that shape, and both are why the workflow is work and a
comment and nothing else:

- **The workflow defines nothing.**  It calls one script, and the script is in
  the tree where a contributor can run it.  A rule that exists only inside a
  YAML file is a rule no local command reproduces, which is the drift
  `AGENTS.md`'s "a rule that can be a gate belongs in a gate" argues against.
- **A green CI is not a boot.**  CI does not start an image.  A release claim
  that names `p2` or `p3` belongs to the development host where QEMU and the
  foreign judge tools are installed.

When a boot is declined locally, the run says so, and the line names the tier
it ran:

```
verify[p2]: boot declined (VERIFY_NO_BOOT=1), this run did not start an image
verify[p2]: load boot declined (VERIFY_NO_LOAD=1), this run checked no cases
verify[p2]: interactive shell boot declined (VERIFY_NO_SHELL=1), this run typed no keys
```

Those lines are the difference between "the boot passed" and "the boot did
not run", which is the one distinction a gate that boots has to keep visible.

The commit message is checked by `scripts/check-commits.sh`, which is in the
gate and in CI.  It applies `scripts/hooks/commit-msg` to every commit in the
range, so a message that breaks `docs/fmts/commits.md` fails a run even in a
clone where the hook was never installed.  Install the hook anyway, with the
command in that specification: the check is cheaper at `git commit` than in a
run that has already built the workspace.

## What a change has to carry

**Its gates.**  A behaviour change that no gate exercises is not verified, it is
implemented.  If the mechanism is new, a gate that runs it belongs in the same
change, and if that gate cannot exist yet, the change says so rather than
implying it ran.

**Its documents.**  `docs/architecture.md` for a layering decision, the crate's
own `//!` header for a mechanism.  A document that describes a tree you would
have to guess at is worse than no document.

**Its ratchets.**  Each census records a number.  A change that moves one moves
the baseline in the same commit, with the argument in the baseline's own prose.
The gate refuses a baseline that no longer describes the tree, in either
direction.

## Sending a change

**Work happens on a branch.**  `master` is a landing strip, not a workbench:
every commit that arrives was already reviewed on a branch.  It lands by
fast-forward when git can and by a merge commit when it cannot, as
[RFC 0033](docs/rfcs/0033-allow-merges-in-the-history.md) decided.  This applies
to the maintainer as much as to a contributor, and for a mechanical reason
rather than a stylistic one: the gate's commit-message check reads
`origin/master..HEAD`, which on `master` with nothing unpushed is empty, and an
empty range checks no message at all
([`scripts/check-commits.sh`](scripts/check-commits.sh) says so rather than
calling it a pass).

Name the branch for the change: `futex-wake-key`, not `fix` or `my-work`.

```sh
git switch -c futex-wake-key origin/master
# work, commit
git rebase --autosquash origin/master
sh scripts/verify.sh
git push -u origin futex-wake-key
```

A maintainer lands the branch with an ordinary merge:

```sh
git switch master && git merge futex-wake-key && git push
```

That fast-forwards when git can and records a two-parent merge when it cannot.
Do not add `--no-ff` to every landing: a merge whose second parent carries no
new line is an empty event, not a record of integration.

That puts three things on the author:

- **Rebase your own unpublished work.**  `git rebase origin/master` before
  asking for review is still normal, and `git rebase --autosquash` folds a
  `fixup!` into the commit it belongs to.  Nothing is squashed at merge, so a
  `fixup!` that reaches the pull request reaches `master`.
- **Never rewrite a branch that has been joined.**  The merge names its second
  parent; rebasing that branch underneath the merge would make the recorded
  source point at commits the branch no longer has.  Use
  `git push --force-with-lease` only before integration, never `--force`.
- **Give a merge a readable body.**  Git's subject names the branch or the pull
  request.  An octopus merge adds one `Source: <name>` line per parent past the
  first.  A merge using `-s ours`, `-X ours` or `-X theirs` adds
  `Strategy: <option>: <reason>`.  Every merge carries `Signed-off-by:` and its
  tree must build; `scripts/check-commits.sh` checks all of those and says that
  a declaration is an accountable claim, not a proof.

Say in the pull request that you rewrote an unpublished branch, so a reviewer
knows why the diff moved.

**One pull request, one change.**  It may carry several commits when the change
is honestly several steps, but each commit has to stand on its own and pass the
gate on its own, because that is the unit a bisect will land on.

### What review asks

The gate is necessary and not sufficient.  A reviewer reads four questions:

1. **Does the change do what it says, and only that?**  A drive-by fix is a
   second pull request.
2. **Does it carry its evidence?**  A behaviour change names the gate or the log
   line that shows the mechanism ran.
3. **Does it move the documents it invalidates?**  `docs/status.md` for what
   exists, the RFC's status for what was decided, the crate's `//!` header for
   how it works.
4. **Does it leave the tree easier to change?**  This is the one question no
   other rule here answers, and the reviewer is the only reader who can.

**Timing.**  A maintainer gives a pull request its first substantive response
within seven days.  If seven days pass with nothing, comment on the pull request
and say so: the promise is the tree's, and a missed one is a defect in this
document rather than in your change.

**Approval means** the reviewer has read the diff, run the gate, and is willing
to have their name on the commit.  A green CI run is a precondition, not an
approval.

## Attribution

Three roles, and they never cross: **people own the work, tools assist.**

| Trailer | Names | Required | Form |
| --- | --- | --- | --- |
| `Signed-off-by:` | a person | on every commit | `Name <email>` |
| `Co-authored-by:` | a person | one per human co-author | `Name <email>` |
| `Assisted-by:` | a tool | when a tool wrote or shaped the change | `AGENT:MODEL [TOOLS]` |

`Signed-off-by:` is the Developer's Certificate of Origin, version 1.1
([`DCO`](DCO)): by adding it you state that you wrote the change, or have the
right to submit it, and that you submit it under this tree's licence.  `git
commit -s` adds it.  A tool never signs, because a tool cannot make that
statement.

`Assisted-by:` has no address, because a tool has none, and it names the tool
rather than the person driving it:

```
Assisted-by: Claude:claude-sonnet-4.5 coccinelle
Assisted-by: Deepseek:Deepseek-V4.1-Flash-1017
```

A change a model drafted and a person read is assisted.  A change a person wrote
and a formatter reformatted is not: `cargo fmt` and `clippy` are part of the
build, not collaborators.

**Your contribution lands under this tree's licences.**  Code under Apache-2.0,
prose under CC BY-SA 4.0, as [`NOTICE`](NOTICE) states.  There is no separate
agreement to sign and no copyright assignment to make.

Trailers come last, after one blank line, in the order the table lists them.
They are exempt from the 72-column body wrap; keep each on one line.

## Language

Source code, comments, doc comments, commit messages, and every document under
`docs/` are written in **English**.  Issues and pull requests may be written in
English or Simplified Chinese.

The split is not about who is welcome.  It is about what a reader can search.
`git log`, `grep` and `rustdoc` are the whole of how this tree is looked
through, and a rule stated in two languages is a rule where the two statements
drift and the search finds one of them.  A conversation is read once, by the
person it answers; a document is read by everyone who arrives later.

An authored commit message outside ASCII is refused by
`scripts/hooks/commit-msg` and by `scripts/check-commits.sh`.  A git-generated
`Merge` or `Revert` subject is exempt from the prose rules, but its body is
still checked.  A comment outside ASCII is not: a name, a quotation
or a symbol sometimes has no English spelling, and the reviewer decides whether
the one in front of them is that case.  Write the issue in the language you
argue in, and the artifact in the one the tree reads.

## Becoming a maintainer

[`MAINTAINERS`](MAINTAINERS) names one person for the whole tree today.  That is
a fact about the tree's age, not a rule about who may join.  There are two
paths, because owning a path one change creates and joining an area that
already has an owner ask different questions.
[`RFC 0024`](docs/rfcs/0024-let-the-author-of-a-new-area-maintain-it.md) is the
record of why they are separate.

**A new area** is a directory, or a bounded set of files with a coherent
purpose, that one change creates and that no existing entry names more
specifically than the whole-tree fallback.  Its author is its maintainer if
the author agrees.  The introducing change adds the `M:`, `F:` and `T:` lines
that name the person, the paths and the area's relation to the gate.  An
existing maintainer accepts the change under the normal review rule, and no
other maintainer objects within seven days.  A new directory inside an
existing subsystem is not a new area; neither is a split of an existing
entry.  Those use the path below.

**An existing subsystem** has a maintainer when all three hold:

- they have landed **three changes** to it that a reviewer did not have to
  rewrite, which is the only measure of judgement this tree has;
- they have reviewed at least one change to it, and the review caught something
  or asked a question the author had not considered;
- an existing maintainer nominates them in a commit that adds an `M:` row to
  `MAINTAINERS`, and no other maintainer objects within seven days.

## Adding a crate

1. **Pick the layer by what the crate is**, not by what it happens to need.  If it
   needs something above it, either the layer is wrong or the dependency is.
   `docs/architecture.md` has the argument for each layer.
2. **Add it to `scripts/layering.txt`** with the reason.  The gate refuses a crate
   the spec does not name, and refuses a spec row whose crate has gone.
3. **Give it a test.**  The gate refuses a crate above a small size with none,
   unless its row carries the reason it cannot have one, which is a sentence a
   reviewer can disagree with, not a silence.
4. **Record it**: `sh scripts/check-crate-tests.sh --record`, in the same change.

A crate's own `//!` header says what it is, what it names and, the part that
matters, *why it is a crate rather than a module*.  "It is 400 lines" is not a
reason.  "Four layers need it and may not depend on each other" is.

## Writing a test that can fail

A test that cannot fail is worse than no test, because it is counted.

- **Break the code and watch it fail.**  Every gate in this tree that matters has
  been mutation-tested: flip a constant, delete an assertion, make the expected
  line impossible, and confirm the gate goes red.  A gate that stays green under
  a mutation is measuring nothing.
- **Test the property, not the implementation.**  `check-crate-tests.sh` exists
  because a `#[cfg(test)]` module in a crate that does not compile reports zero;
  two architecture crates had carried assertions for weeks that had never been
  compiled once.
- **An assertion about a value the build chose is a prefix match.**  The boot's
  heap address moves with the image; the gate requires the line's shape and not
  its value, because a check that named an address would fail a correct kernel the
  first time a symbol moved.

## The rules that no gate can check

- **A probe that did not fire is zero information**, unless the run reproduced the
  bug.  Measure the reproduction rate before and after a fix.
- **One boot, one log.**  Read conclusions out of a single boot's log; never reason
  across builds.
- **A red gate means the product is broken.**  Fix it, or make the failure
  attributable.  Never widen a gate or loosen its tolerance to go green.
- **One change per commit.**  A commit is the change, its gates and its
  documents, and nothing else.
- **Ask before** renumbering a syscall, raising a ratchet, or touching an
  address-space activation path.  Correcting what an existing number means is
  permitted before 1.0 and `docs/fmts/syscall-abi.md` §3.2 is the rule.

## Where the rest lives

- **Why is this crate here, and what may it name?**, `docs/architecture.md` and
  `scripts/layering.txt`.
- **How does the asynchronous model work?**, `docs/async_io.md`.
- **What exists and what is missing?**, each crate's `//!` header, and
  `docs/status.md` for the per-machine census.
- **What does a gate refuse?**, the gate's own header comment.
