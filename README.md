# 源火内核 Protofire Kernel

A `no_std` bare-metal kernel for x86_64, aarch64 and riscv64, written as a
workspace of crates so that every part of it can be built and tested on its own.

It is an independent kernel.  Other systems are read for what they got right and
not treated as the authority: where this tree follows a convention, the reason
is in the file that follows it.

Its syscall ABI is its own.  Protofire is the research base, not the contest
kernel: Ciallo is the fork that serves Linux ELFs and carries LoongArch64.
[RFC 0030](docs/rfcs/0030-keep-the-native-abi-in-protofire.md) records why the
two roles stay apart and what would have to change to reverse that.

## Building and running

Linux, x86_64.  One development host is supported and `rust-toolchain.toml` says
why: a tree that also carries Windows and macOS on Intel pays a cost that is not
the code, it is that every measurement has three answers, every script has a
shell-difference branch, and a defect that appears on one host is found by
whoever ran the gate there.

Three things are needed, and the first two are enough to **test** the tree:

```sh
# 1. The toolchain the tree pins.  rustup reads rust-toolchain.toml.
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh

# 2. `just` runs the recipes below.  It is not a build dependency: every recipe
#    is one line naming one command, and `scripts/verify.sh` is what a gate
#    actually runs, so a reader without `just` can copy the command out.
cargo install just        # or: apt install just / dnf install just

# 3. QEMU, only for the tiers that boot something.
#    `cargo test --workspace` and `sh scripts/verify.sh p0` need neither QEMU
#    nor a boot: they build every crate and run its tests on the host.
#
#    Debian / Ubuntu
apt install qemu-system-x86 qemu-system-arm qemu-system-misc
#
#    Fedora / RHEL
dnf install qemu-system-x86 qemu-system-arm qemu-system-misc
#
#    Arch Linux
pacman -S qemu-system-x86 qemu-system-arm qemu-system-misc
```

```sh
just build-x86_64     # the image, into target/x86_64-unknown-none/debug/bootloader
just run-x86_64       # boot it and keep the serial output, without a terminal
just shell-x86_64     # boot it and type at its shell, over the serial line
just check-x86_64     # boot it and require what it prints
```

`just --list` shows every recipe.  A recipe is one line naming one command;
anything with an argument or a conditional lives in `tools/xtask`, which is Rust
so that its assertions can be tested without an emulator.  `cargo xtask
check-justfile`, run by the gate, refuses a recipe that breaks that rule or
omits or misspells the xtask subcommand or machine it runs, or misnames the
recipe.  Nothing in the gate
*needs* `just`, `scripts/verify.sh` is what a gate actually runs.

### A first change

The smallest useful contribution is a document correction: `docs/status.md` and
`docs/parity.md` state what the code does, and when the two disagree the code
is right and the document is the bug.  `sh scripts/verify.sh p0` proves a
document-only change without booting anything, because `check-docs` refuses a
citation that does not resolve and `check_source_headers` refuses a header that
names a path it is not at.

`CONTRIBUTING.md` is the list a change has to satisfy, `docs/fmts/` is the
format each kind of file is written in, and `MAINTAINERS` says who reviews what.

## The gate

```sh
sh scripts/verify.sh p3
```

`p0` refuses what would make a change unreadable or unreviewable before any
code runs: formatting, source headers, comment punctuation and markers,
document citations and their own invariants, licences, the documentation
inventory, the maintainer map, the commits in the range, every crate's tests,
and builds of the workspace and the kernel for every target.  `p1` boots
every machine with an image, x86_64, aarch64, riscv64 and riscv64-aia, checks
each image's own required lines, and finishes with the x86_64 hotplug run.
Three architectures, four images: the second riscv64 image names an APLIC and
an IMSIC instead of a PLIC.  `p2` adds five checks: architecture fan-out,
layering, per-crate test counts, and repository integrity in both directions.
`p3` adds clippy in every configuration, including every declared feature, a
load boot on four CPUs that checks four named cases with a watchdog each, an
interactive shell boot per image that writes a fixed script to its serial line
and checks the guest's answers, and the foreign judges that mount volumes made
by the formats' own tools.

A census is a ratchet: it records a number, refuses growth, and refuses a
baseline row that no longer describes the tree.  Meeting one by recording a new
number is a change that argues for it in the baseline's own prose.

## Where to read next

- **Why is the tree shaped this way, and which crate may name which?**
  [`docs/architecture.md`](docs/architecture.md).
- **What is here, and why does it have the shape it has?**
  [`docs/parity.md`](docs/parity.md).
- **Which subsystems are in, which are not, and where is the code?**
  [`docs/status.md`](docs/status.md).
- **How does the asynchronous model work?**, [`docs/async_io.md`](docs/async_io.md).
- **What does a change have to satisfy?**, [`CONTRIBUTING.md`](CONTRIBUTING.md).
- **What may a contributor rely on, and what is review-only?**
  [`AGENTS.md`](AGENTS.md).
- **What does a gate refuse?**, the gate's own header comment.
- **What does the kernel enforce, and what does it not?**
  [`SECURITY.md`](SECURITY.md).
- **How is participation expected to go?**
  [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md).

## Licence

Source code is Apache-2.0; prose is CC BY-SA 4.0.  [`LICENSES/README.md`](LICENSES/README.md)
says which files fall on which side and why the split exists.
