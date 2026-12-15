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
# subcommand or machine is missing or unknown, or whose name does not match
# the command and machine it runs.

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

# The daily floor at p0: formatting, invariants, tests, ratchets, one kernel build.
verify:
    sh scripts/verify.sh p0

# The static release tier: p0 plus rustdoc, clippy and the other kernel targets.
verify-p1:
    sh scripts/verify.sh p1

# The boot release tier: p1 plus every machine boot, hotplug, load and shell.
verify-p2:
    sh scripts/verify.sh p2

# The full release floor: p2 plus the foreign judges.
verify-p3:
    sh scripts/verify.sh p3

# Build every crate.
build:
    cargo build --offline --workspace

# Build the x86_64 image.
build-x86_64:
    cargo run --offline --quiet -p xtask -- build --machine x86_64

# Build the aarch64 image.
build-aarch64:
    cargo run --offline --quiet -p xtask -- build --machine aarch64

# Build the riscv64 image.
build-riscv64:
    cargo run --offline --quiet -p xtask -- build --machine riscv64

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

# Boot the riscv64 AIA machine and require the lines only it prints.
check-riscv64-aia:
    cargo run --offline --quiet -p xtask -- check --machine riscv64-aia

# Boot the x86_64 image and keep its serial output, without a terminal.
run-x86_64:
    cargo run --offline --quiet -p xtask -- run --machine x86_64

# Boot the aarch64 image (QEMU's -kernel path) and keep its serial output.
run-aarch64:
    cargo run --offline --quiet -p xtask -- run --machine aarch64

# Boot the riscv64 image (through OpenSBI) and keep its serial output.
run-riscv64:
    cargo run --offline --quiet -p xtask -- run --machine riscv64

# Boot the riscv64 image on the AIA machine and keep its serial output.
run-riscv64-aia:
    cargo run --offline --quiet -p xtask -- run --machine riscv64-aia

# Boot x86_64 and type at its shell, over the serial line.
shell-x86_64:
    cargo run --offline --quiet -p xtask -- shell --machine x86_64

# Boot aarch64 and type at its shell, over the serial line.
shell-aarch64:
    cargo run --offline --quiet -p xtask -- shell --machine aarch64

# Boot riscv64 and type at its shell, over the serial line.
shell-riscv64:
    cargo run --offline --quiet -p xtask -- shell --machine riscv64

# Boot the riscv64 AIA machine and type at its shell, over the serial line.
shell-riscv64-aia:
    cargo run --offline --quiet -p xtask -- shell --machine riscv64-aia

# Boot x86_64 and round-trip its USB stick; see tools/xtask/src/hotplug.rs.
hotplug:
    cargo run --offline --quiet -p xtask -- hotplug --machine x86_64
