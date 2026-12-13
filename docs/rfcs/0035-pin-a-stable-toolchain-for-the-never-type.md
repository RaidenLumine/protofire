# RFC 0035: Pin a stable toolchain for the never type

- **Status:** Draft
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-14
- **Supersedes:** none

## Summary

Move the pinned Rust toolchain from `nightly-2026-11-02` to the exact stable
release `1.100.0`, keep the same components and bare-metal targets, and remove
the formatter settings that only nightly honours. Stable 1.100 stabilized the
never type `!`, so new code can use it in type position without a feature gate.
This change enables that capability; it does not force a use of `!` where the
tree has no never-shaped type today.

## Motivation

`rust-toolchain.toml` pins a nightly from 2026-11-01. The workspace has no
`#![feature(...)]` gates and no `-Z` flags outside vendored sources, so the
nightly pin buys nothing the compiler needs today. It costs two things.

First, Rust 1.100, released after that nightly, stabilized the never type.
`!` can now appear in type position, for example `Result<T, !>` for an
operation that cannot fail, without `#![feature(never_type)]`. A tree pinned
to the old nightly cannot rely on that being stable across an upgrade. The
capability itself is worth having: an error type with no values is the honest
way to say a path cannot fail, and the tree currently has neither an
`Infallible` workaround nor an empty enum standing in for it.

Second, the nightly formatter is part of the gate. `.rustfmt.toml` sets
`unstable_features = true` and several options a stable `rustfmt` ignores with
warnings. A reader who runs `cargo fmt` with the pinned toolchain gets output
that a stable reader cannot reproduce exactly.

The change is deliberate rather than automatic. The gate pins the compiler,
so a toolchain move is a policy decision and needs a decision record before
the files move.

## Current state

- `rust-toolchain.toml` pins `nightly-2026-11-02`, `minimal`, with `clippy`,
  `rustfmt`, `llvm-tools-preview`, and the three bare-metal targets
  `x86_64-unknown-none`, `aarch64-unknown-none` and
  `riscv64gc-unknown-none-elf`.
- `Cargo.toml` sets `edition = "2024"`. That edition is stable well before
  1.100, so it does not require nightly.
- No non-vendored `.rs` file has a `#![feature(...)]` attribute, and no build
  config passes `-Z`. The workspace already compiles on stable for the host
  target: `cargo +stable test --offline --locked --workspace` passes with the
  installed stable 1.100.0.
- Stable `rustfmt` accepts the current `.rustfmt.toml` and its `--check` run
  passes, but prints twelve warnings for nightly-only keys such as
  `generated_marker_line_search_limit`, `group_imports`,
  `required_version`, and `unstable_features`.
- Stable `clippy` 1.100 with `-D warnings` finds one new lint that the pinned
  nightly did not: `manual_is_multiple_of` at
  `libs/inflate/src/decoder.rs:53`.
- `docs/fmts/code-style.md` currently says the formatter configuration needs
  nightly. That sentence becomes false after the move.
- `docs/fmts/unsafe-and-safety.md` already says clippy counts are tied to the
  pinned toolchain and are re-recorded when a bump moves them. This RFC keeps
  that rule.

## Design

### The pin

`rust-toolchain.toml` changes `channel` from `nightly-2026-11-02` to
`1.100.0`. The exact stable release is chosen over the rolling `stable`
channel because a gate that follows a moving channel changes its clippy lint
set without a commit. The date-pinned nightly is the same kind of decision:
readers can reproduce the gate months later. Nothing else in the `[toolchain]`
table changes: the same components and the same three targets are installed
for the new channel.

Rust 1.100 is the first stable release with the never type stabilized. A
future stable release is a separate decision, recorded in its own RFC when
the cost is more than a re-record.

### The formatter

The nightly-only keys are removed from `.rustfmt.toml`:
`generated_marker_line_search_limit`, `condense_wildcard_suffixes`, `color`,
`required_version`, `unstable_features`, `skip_children`,
`show_parse_errors`, `error_on_line_overflow`, `error_on_unformatted`,
`ignore`, `emit_mode`, and `make_backup`. The remaining stable keys keep the
same values. `docs/fmts/code-style.md` stops saying that nightly is required.

No source file is reformatted by this change. `cargo fmt --all -- --check`
must be clean under the pinned stable toolchain before and after the key
removal.

### The clippy fix

`libs/inflate/src/decoder.rs:53` changes the divisibility test from
`x % 31 != 0` to `!x.is_multiple_of(31)`. This is a behavior-preserving
response to a stable lint, not a change to the inflate format. If other
clippy diagnostics appear once the whole workspace is checked with the
pinned stable toolchain, they are fixed in this same change or the RFC is
rejected with the evidence kept.

### The never type

No file is required to start using `!`. The capability is the point of the
move: after the pin changes, a new function may write `Result<T, !>` in type
position without a feature gate, and a future change can decide where that
is clearer than a custom empty error enum. This RFC does not invent a use to
justify itself. A future use still has to fit the interface and documentation
rules that already apply.

## Alternatives

- **Keep the nightly pin.** This avoids all gate churn, but the tree keeps a
  toolchain nobody needs for code and does not get a stable never type. A
  future upgrade would face the same clippy and formatter reconciliation
  later, with less evidence about why it was done.
- **Bump to a newer nightly.** A nightly from after 1.100 also has `!`, but it
  keeps the formatter keys unstable and leaves clippy and rustfmt on a
  changing channel. It buys the never type without removing the reason this
  RFC exists.
- **Use the rolling `stable` channel.** This also gives the never type, but
  the gate would change whenever a new stable release appears. The one clippy
  lint found while testing 1.100 is enough evidence that such changes are
  real, not theoretical.
- **Add `#![feature(never_type)]` to the current nightly.** This makes the
  syntax available on a nightly only, and adds a feature gate the tree does
  not otherwise need. It is the opposite of the requested stable capability.

## Drawbacks

- An exact stable pin still needs a deliberate upgrade later. That is the
  same discipline as the date-pinned nightly and is accepted.
- The three bare-metal targets and `llvm-tools-preview` must be present for
  the new channel. A machine that only has the old nightly installed cannot
  run p0 until `rustup` fetches them.
- Stable clippy can disagree with the old nightly on style lints. The inflate
  fix is the first such disagreement; the full gate has to find the rest.
- Image bytes may differ because the compiler and LLVM version differ. The
  boot and load gates, not an assumption about byte equality, decide whether
  that matters.
- The never type is available but unused. A reader looking for a `!` in the
  diff will not find one; the capability is in the toolchain pin.

## Compatibility and migration

The syscall ABI, on-disk formats, on-wire formats, and boot protocols do not
change. Vendored crates and `Cargo.lock` stay as they are; stable 1.100 reads
the lockfile and builds the vendored dependencies. A contributor refreshes
their environment with `rustup` because `rust-toolchain.toml` names a
different channel.

A half-migrated tree is one where a contributor builds with an old toolchain
while the gate uses the pinned one. `rustc --version` resolves the active
toolchain from the repository root, so the fix is to let `rustup` install what
the pin asks for. Boot images produced by two different toolchains are not
compared byte for byte; each gate boots the image its own build produced.

If the new pin fails a gate, the rollback is to revert the pin, the formatter
keys, the clippy fix, and the documentation line together. A partially rolled
back tree would have a stable clippy fix on an old toolchain and a formatter
configuration that no longer matches its documentation.

## How this is proven

- A compile-only probe outside the tree uses `!` in type position with the
  pinned stable compiler. It is evidence for the capability, not a test the
  kernel needs.
- `cargo fmt --all -- --check` is clean and prints no unstable-option
  warnings under the pinned toolchain.
- `cargo test --offline --workspace` passes.
- `cargo clippy --offline --workspace --all-targets -- -D warnings` passes.
- `sh scripts/verify.sh p0` passes, including kernel builds for all three
  targets.
- `sh scripts/verify.sh p3` passes on the development host, including the
  four-machine boot, the four-machine load boot with its CPU-count check,
  clippy in every configuration, and the foreign judges.
- `sh scripts/check-commits.sh` passes over the commits that implement this
  decision.

## Unresolved questions

- Where, if anywhere, a `!` in type position makes an existing interface
  clearer than the error type it uses now. That is a separate change with its
  own justification.
- Whether a future stable bump is worth another RFC when it only re-records
  lint counts. The current rule says re-record in the bump; this RFC does not
  change that rule.
