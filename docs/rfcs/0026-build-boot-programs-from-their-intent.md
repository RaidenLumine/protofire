# RFC 0026: Build the boot programs from their intent

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-12
- **Supersedes:** none

## Summary

The boot programs are hand-written machine code with a decoding comment on
each instruction. Only riscv64 builds its bytes from named instruction
helpers, so only there is the intent the single source of truth. This
decision brings aarch64 and x86_64 to the same shape: the bytes are built by
`const fn` helpers whose names and arguments say what the instruction is,
and no decoding comment duplicates that fact. A byte that drifts from its
intent then fails to compile the test, rather than sitting beside a comment
that quietly goes stale.

## Motivation

The four boot programs are the tree's evidence that each machine executes
the ABI the kernel serves. `arch/riscv64/src/program.rs:168` constructs its
program from `addi`, `bne_against_zero`, `store_against_sp` and the like,
with the register and immediate as arguments; the intent is the call, and
the word is derived from it. The other two machines store literal words or
bytes with `// mov eax, 6 (Write)` and `// svc #0` beside them. The comment
is a second copy of the truth with no mechanical tie to the word.

Issue 02 in the audit found that a byte changed without its comment is not
caught: changing the `0x06` in a `mov eax, 6` to `0x07` leaves the comment
saying Write and the decoder reporting a different call. Issue 01 found the
same class one level up: the x86_64 decoder's comment claimed a `mov`/`int`
pair while the code checked only the `mov`. That instance is fixed, but the
shape that allowed it remains.

## Current state

- `arch/riscv64/src/program.rs:60-160` has `const fn` encoders for `addi`,
  `bne`, `beq`, `lb` and `sd`; `:168-249` builds the announcing program from
  them, with `ABI` constants for call numbers. Comments are guidance, not
  the source of the word.
- `arch/aarch64/src/program.rs:61-199` stores literal `u32` words for four
  programs. Its header says AArch64 has no immediate encoding as regular as
  RISC-V's, so the words are written out, with decoding comments.
- `arch/x86_64/src/context.rs:654-879` stores literal `u8` arrays for three
  programs, with decoding comments and hand-counted displacements.
- Each crate has tests that decode the bytes for call numbers, immediates,
  branch offsets and the handler offset. Issue 01 added a mutation test on
  x86_64. None of these asserts a word against its comment.

## Design

Introduce, in each of aarch64 and x86_64, a small set of `const fn`
instruction encoders in the same file as the program, following the
riscv64 shape. Each helper takes semantic operands: a register number, an
immediate, a branch displacement, an `abi::SyscallNumber`. The program
arrays become calls to these helpers. Call numbers come from `abi`, never
from a literal that a comment names.

Concretely:

- aarch64 gets `movz`, `subs`, `b_cond`, `svc` and the load/store helpers
  its four programs use. `movz x8, #Write` is written
  `movz(REGISTER_X8, abi::SyscallNumber::Write as u32)`, and the trap is a
  named `SVC` constant rather than `0xD400_0001` repeated.
- x86_64 gets `mov_imm32`, `int_0x80`, `jne_rel8`, `push_imm32`,
  `mov_rip_relative` and the handful of other forms its three programs use.
  A call is `mov_imm32(EAX, abi::SyscallNumber::Write as u32)` followed by
  `INT_0X80`. Branch displacements are passed as the target the author
  means, not as a byte count the author derived by hand.

Decoding comments are kept only where a literal cannot be avoided, for
example the x86_64 `mov rdi, [rsp-64]` that loads the exec pointer, and are
phrased as what the encoding is rather than as a second claim about it.

The tests already in each crate keep decoding the built bytes and checking
the ABI numbers, immediates and branches. Because the bytes now come from
the helpers, those tests check the helpers against the ABI, not a literal
array against a comment.

## Alternatives

1. **Assert the bytes against a table of intended instructions.** The
   table is a second representation of the same fact, written by the same
   person, so a change to the intent has to be made twice. It catches a
   random byte flip, which the current tests partly do already, but not a
   change that is made consistently in both places and is still wrong
   against the ISA. Rejected: it does not make the intent authoritative.
2. **Decode with a host disassembler in `xtask` and assert the instruction
   sequence.** This checks the bytes against the ISA rather than against
   themselves, which is the strongest available proof, but it adds a tool
   dependency and a cross-architecture decode step to the gate, and a
   disassembler for all three ISAs is not present in the build image.
   Deferred: worth revisiting if an in-tree decoder becomes available, but
   not the first step.
3. **Keep the literals and delete the comments**, treating the bytes as the
   only truth. This removes the stale-copy risk but also removes the only
   human-readable account of what the program does. Rejected: the tree
   needs the intent to be legible, not merely correct.

## Drawbacks

The aarch64 and x86_64 program files grow helpers and lose the line-for-line
visual layout where every byte sits beside its meaning. A reader who
currently reads the array as a disassembly has to read helper calls
instead. The encoders themselves have to be right, and a wrong encoder is
shared by every call that uses it; the per-crate decode tests are the check
on that, and are why they stay.

## Compatibility and migration

No format, ABI, boot line or gate expectation changes. The bytes produced
for a given program must be identical to the bytes produced today, so the
boot prints the same lines and the required-line matchers are untouched.
The migration is one machine at a time; a tree with aarch64 converted and
x86_64 not converted has both representations, which is tolerable because
the conversion is local to one crate.

## How this is proven

- Each crate's existing decode tests still pass on the generated bytes,
  with the same call-number, immediate, branch and offset assertions.
- A byte-to-intent check: for each new encoder, a test asserts the encoded
  word or bytes match the documented ISA encoding, using the format
  document in `docs/fmts/` for that machine where one exists.
- The mutation tests for all three machines replace one trap instruction
  with NOPs and assert the decoder loses that call. This is the direct
  check that issue 01 named and issue 02 generalised.
- `sh scripts/verify.sh p3` is green in every intermediate state, including
  the two-crate mixed state.

## Unresolved questions

- Whether the host disassembler in alternative 2 becomes cheap enough,
  once the helpers exist, to replace the per-encoder assertions with a
  single ISA-level check. This is a later decision, not a blocker.
