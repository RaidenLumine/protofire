# Documentation Specification

> **Status:** normative, except where a rule is marked *convention*.
> **Applies to:** every Markdown document in the tree, this directory included.

A document is read in two ways. It is rendered by a Markdown viewer, and it is
read as plain text in a terminal, a diff, an editor without a preview, or a
pager over `git show`. The second way is not an edge case: a diff is the form a
reviewer sees first, and not everyone has a renderer installed. Write for the
plain-text reader first and the rendered reader second. Anything that only
makes sense when rendered is a document that fails the reader who has no
renderer.

---

## 1. Write for the raw reader

The raw form of a document is the text itself, with the Markdown marks still in
it. A reader without a plugin sees `**bold**`, `` `code` ``, link targets and
table pipes exactly as written. Before choosing a construct, read how it looks
unrendered.

- **Prose is the default.** A paragraph reads the same rendered and raw. Most
  of what a document needs to say is prose, and prose is the safest thing to
  write.
- **Links carry their target in the text.** Prefer a link whose words say where
  it goes, such as the links to `commits.md` in this directory's README, over
  `click here`. In raw form the target is visible either way, but the sentence
  around it should still make sense when the link syntax is ignored.
- **Code and paths go in backticks.** This is not decoration: it tells the raw
  reader where a literal name begins and ends, and a backticked path is one of
  the things [`scripts/check-docs.sh`](../../scripts/check-docs.sh) checks for
  existence. A path in plain prose is not a claim the gate can see.
- **Keep lines readable unwrapped.** A line does not need a hard width limit in
  Markdown, but a paragraph that is one 400-character line makes a diff show
  the whole paragraph as changed when one word moves. Wrap prose at a width a
  terminal can show, around 80 columns, so a diff stays local.

### Tables are a last resort

**Convention (review, not enforced): prefer not to write a Markdown table
unless a table is genuinely the clearest form.**

A table is hard to read unrendered. The pipes that separate cells compete with
the pipes inside code, a long cell makes every row in the table wrap in the raw
text, and a diff that changes one cell often shows the whole table. A list,
a definition-style paragraph, or a short subsection says the same thing in a
form that reads the same with and without a renderer.

Before writing a table, ask whether the content is really a table: rows that
share columns and need to be compared cell by cell. If the reader only needs a
list of things, or a list of names with explanations, write a list. If the
reader needs two or three rows of fixed values, prose is shorter.

Two cases are exempt from this convention, and a table in either case is
fine:

- **A generated table** written between marker comments by a script, such as
  the RFC index in [`docs/rfcs/README.md`](../rfcs/README.md). It is not
  hand-maintained, so the readability cost is paid once by the generator and
  the content is always current.
- **A short comparison table** whose columns are the point: a few rows of
  fixed, short values that a reader scans across. A table of statuses and
  subjects is this; a table with paragraphs in the cells is not.

This is a convention, not a gate. There is no script that decides whether a
table was necessary, and there should not be one: the test is a judgement about
the reader, which a machine cannot make. A reviewer can ask for a table to be
rewritten as prose; a gate cannot.

---

## 2. Structure

- **One top-level heading**, naming the document. The specifications in
  `docs/fmts/` add a `Status` and `Applies to` block under it; keep that form
  when adding one here.
- **Sections numbered in `docs/fmts/` specifications**, as `## 1.`, `## 2.`.
  Outside that directory, use plain headings; the number is for documents that
  other documents cite by section, and adding numbers where nobody cites them
  is work for no reader.
- **A horizontal rule between major sections** in `docs/fmts/` only, matching
  the existing specifications. Elsewhere it is optional.
- **Put the rule before the rationale.** A reader looking for what to do should
  find it in the first sentence of a section; the reason follows. This is the
  shape the other specifications use and it is what a reader skimming for one
  answer expects.

---

## 3. Links, paths and anchors

- **A relative Markdown link must resolve from the document that holds it.**
  [`scripts/check-docs.sh`](../../scripts/check-docs.sh) checks this for every
  Markdown file git tracks, and reports the document and the target when one
  does not resolve.
- **A fragment in a link must be a real heading in the target.** The same check
  compares the fragment against the target's headings using GitHub's anchor
  rule: lower-cased, punctuation removed, spaces turned into hyphens, duplicate
  headings suffixed `-1`, `-2`. Renaming a heading therefore breaks any link
  that names it. `check-docs` reports both kinds of broken link the same way.
- **Cite a document by its path, not by a title that may change.** A path is
  what the gate can check and what a reader can open.
- **Write paths in backticks, patterns included.** Backticks mark a path-shaped
  token for the raw reader. A pattern such as `src/...` or `{cell,profiler}`
  names a set of files rather than one real path, so
  [`scripts/check-docs.sh`](../../scripts/check-docs.sh) skips the existence
  check for it; it still goes in backticks like any other path.

---

## 4. Generated content

Some text in the tree is written by a script and compared against a generated
copy, so that a hand edit and a drift are the same failure. The RFC index is
the example: the table between the `rfcs-table` markers in
[`docs/rfcs/README.md`](../rfcs/README.md) is produced by
[`scripts/check-rfcs.sh`](../../scripts/check-rfcs.sh) from the RFC files
themselves.

- **Do not hand-edit a generated region.** Change the source the generator
  reads, then regenerate. Editing the output makes the next check fail, and
  leaves the generator and the document disagreeing until someone does it
  properly.
- **Keep the markers.** The start and end comments are how the generator knows
  its region. A document without them cannot be checked, which is reported as
  a failure rather than silently skipped.
- **A regenerated file is part of the change that caused it.** When a decision
  changes an RFC's status, the index moves in the same commit. A tree whose
  generated table disagrees with its source is incomplete.

---

## 5. What is enforced, and what is not

At `p0`, [`scripts/check-docs.sh`](../../scripts/check-docs.sh) checks that
every Markdown link resolves and that every fragment names a real heading.
[`scripts/check-rfcs.sh`](../../scripts/check-rfcs.sh) checks the RFC
directory's numbers, statuses and generated index. Punctuation rules live in
[`comments.md`](comments.md) and are enforced by
[`scripts/check-comment-punctuation.sh`](../../scripts/check-comment-punctuation.sh).

Everything else here is **convention**. Raw readability, the preference for
prose over tables, line width, heading structure and where to put a rule are
matters of judgement. Nothing will reject a document for getting them wrong.
They are still rules: a reviewer can ask for a change, and the reason is in
this document rather than in one person's memory.

---

## 6. Adding or changing a specification

This directory is part of the codebase and changes like everything else.

- **Add a document here when a class of writing needs a rule that another
  document does not cover.** Add its entry to
  [`docs/fmts/README.md`](README.md) in the same change, under "The documents",
  and say what it governs and when to read it.
- **If a change alters a convention, update this document in the same change.**
  A rule that lives only in a review comment is a rule nobody can look up.
- **Prefer a narrower rule to a broader one.** "Prefer prose to tables unless a
  table is the clearest form" gives a reader something to act on; "no tables"
  would be refused the first time a generated index needed one. The exceptions
  are part of the rule, not a hole in it.
