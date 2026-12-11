# Licences

Two licences cover this tree, and which one applies depends on what the file is.

- **Source code**, every `.rs`, `.S`, `.ld`, `Cargo.toml`, `justfile` and
  script, is [Apache-2.0](Apache-2.0.txt).
- **Prose this tree wrote**, every `.md`, this file included, is
  [CC BY-SA 4.0](CC-BY-SA-4.0.txt).  The `.md` files under `vendor/` are
  third-party crate documents and keep their own licences.
- **The certificate fixtures under `certs/`** are under whatever their own
  files state.

## Why two

A licence written for software and a licence written for prose ask different
questions.  Apache-2.0 is about patents, source distribution and the state of
modified files; CC BY-SA is about attribution and about a derived work
staying under the same terms.  A README under Apache-2.0 is legally fine
and is a poor fit: nothing in it is a patent question, and the section
about "modified source files" has nothing to say about a paragraph.

## What CC BY-SA asks of a document's author

- **Attribution**, name this project and say what you changed.
- **Share-alike**, a document derived from one of ours carries the same
  licence, so the documentation stays documentation anyone can improve.

Nothing is asked of someone who merely *reads* the documents or *builds* the
kernel, which is what the Apache-2.0 half covers.

## The return to share-alike

Commit `de414291` moved this prose from CC BY-SA 4.0 to CC BY 4.0.  Its
argument is recorded there.

[RFC 0025](../docs/rfcs/0025-return-the-prose-to-cc-by-sa-4.0.md) records the
decision to return to share-alike and the permission from the two outside
contributors whose prose had landed under that earlier choice.  No
contribution is left under the old terms.

The source half is unchanged, and the two halves are still separated by what a
file *is*: `.md` against `.rs`, with no file in both.  A doc comment inside a
`.rs` file is source for this split, not prose.

## The source-code half, in one paragraph

Apache-2.0, and every source file carries its provenance at the top.  There is
no per-file licence header: a header repeated in four hundred files is four
hundred places to update and one more thing to read before the code.  The
crate-level rule, what this crate is, what it may name, and where its code came
from, lives in each crate's `//!` header, which is the form
[`NOTICE`](../NOTICE) describes.
