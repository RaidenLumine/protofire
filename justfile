# File: justfile
# Purpose: The thin entry point.  Workflows live in `tools/xtask`; this file
#          names them, so a reader can find every command in one screen.
#
# `just` is not part of the Rust toolchain and not a dependency of anything
# here, so it has to be installed once:
#
#     cargo install just
#
# or, on a distribution that packages it, `apt install just` / `dnf install
# just` / `pacman -S just`.  A package is preferred where one exists: the
# distribution keeps it current, and a `cargo install` copy has to be updated by
# hand.
#
# Nothing in the gate *needs* it.  `scripts/verify.sh` and the `cargo run -p
# xtask` commands are what a gate actually runs; this file is a shorter way to
# spell them, and a reader with no `just` can copy the command out of a recipe
# and run it directly.  That is why the recipes are one line each and name the
# command they run — the file is a set of aliases, not a build system.
#
# The rule for adding a recipe: if it needs an argument, a conditional, or more
# than one command that has to be ordered, it belongs in xtask instead.  The
# previous tree's `Makefile` grew to over a thousand lines of shell, and the
# cost was a gate (`check-make-targets`) whose whole job was checking that the
# recipes, `.PHONY` and `help` still agreed.  Here the gate is
# `cargo xtask check-justfile`: it refuses a recipe that takes a parameter,
# spans lines or carries shell syntax, and it refuses an alias whose xtask
# command or machine does not exist.

# List the recipes.
default:
    @just --list

# Format check.
fmt-check:
    cargo fmt --all -- --check

# Format.
fmt:
    cargo fmt --all

# Clean.
clean:
    cargo clean

# Run every crate's tests.
test:
    cargo test --offline --workspace

# Lint.
clippy:
    cargo clippy --offline --workspace --all-targets -- -D warnings

# The gate at p0: formatting, documents, builds and tests.
verify:
    sh scripts/verify.sh p0

# The gate at p1: p0 and every machine boot.
verify-p1:
    sh scripts/verify.sh p1

# The gate at p2: p1 and the censuses and integrity checks.
verify-p2:
    sh scripts/verify.sh p2

# The gate at p3, the release floor.
verify-p3:
    sh scripts/verify.sh p3

# Build every crate.
build:
    cargo build --offline --workspace

# Build one machine's image.  `just build-x86_64`, `just build-aarch64`,
# `just build-riscv64`.
build-x86_64:
    cargo run --offline --quiet -p xtask -- build --machine x86_64

build-aarch64:
    cargo run --offline --quiet -p xtask -- build --machine aarch64

build-riscv64:
    cargo run --offline --quiet -p xtask -- build --machine riscv64

# Boot the x86_64 image and keep its serial output, without a terminal.
boot-x86_64:
    cargo run --offline --quiet -p xtask -- run --machine x86_64

# Boot the aarch64 image (through QEMU's -kernel path) and keep its serial
# output, without a terminal.
boot-aarch64:
    cargo run --offline --quiet -p xtask -- run --machine aarch64

# Boot the riscv64 image (through OpenSBI) and keep its serial output, without
# a terminal.
boot-riscv64:
    cargo run --offline --quiet -p xtask -- run --machine riscv64

# Boot the riscv64 image on the AIA machine and keep its serial output,
# without a terminal.
boot-riscv64-aia:
    cargo run --offline --quiet -p xtask -- run --machine riscv64-aia

# Type-check the whole workspace for the host.
check:
    cargo check --offline --workspace

# Boot the x86_64 image and require its first console line.
check-x86_64:
    cargo run --offline --quiet -p xtask -- check --machine x86_64

# Boot the aarch64 image and require its console lines.
check-aarch64:
    cargo run --offline --quiet -p xtask -- check --machine aarch64

# Boot the riscv64 image and require its console lines.
check-riscv64:
    cargo run --offline --quiet -p xtask -- check --machine riscv64

# Boot the riscv64 image on the AIA machine and require the lines only that
# machine prints.
check-riscv64-aia:
    cargo run --offline --quiet -p xtask -- check --machine riscv64-aia

# Boot x86_64 and type at its shell.  The terminal is the serial line, the way
# `make qemu` in xv6 and the old tree's `make run` made it.
run-x86_64:
    cargo run --offline --quiet -p xtask -- shell --machine x86_64

# Boot aarch64 and type at its shell, over the serial line.
run-aarch64:
    cargo run --offline --quiet -p xtask -- shell --machine aarch64

# Boot riscv64 and type at its shell, over the serial line.
run-riscv64:
    cargo run --offline --quiet -p xtask -- shell --machine riscv64

# Boot the AIA machine and type at its shell: the same image, on a tree that
# names an APLIC and an IMSIC.
run-riscv64-aia:
    cargo run --offline --quiet -p xtask -- shell --machine riscv64-aia

# Boot x86_64, unplug its USB stick and plug it back.  Its own boot rather than
# a step of `check`: see `tools/xtask/src/hotplug.rs` for why it cannot be one.
hotplug:
    cargo run --offline --quiet -p xtask -- hotplug --machine x86_64
