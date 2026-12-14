# RFC 0040: Quiet a program's own diagnostics

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-15
- **Supersedes:** none

## Summary

Add `SetDiagnosticQuiet` (number 206).  A program turns the kernel's per-call
diagnostic lines off for **itself**, and the terminal a person types at stops
showing `process 1 opened ...` between a command and its answer.

The kernel's own boot lines, and every other program's diagnostics, are
unchanged.

## Motivation

The console is the kernel's log, and the per-call lines are the boot's
evidence: `init`'s checks print `opened`, `created directory`, `wrote`,
`renamed`, `removed`, `stat'd` and the pipe lines so a reader can see which
mechanism ran.  A shell is a program that does those calls for a person, and
the same lines land between the prompt and its answer.  Measured: `ls`, `cat`,
`mkdir` and every redirection printed several kernel lines, and the interactive
gate's workflow was unreadable without them being removed.

The evidence is the **boot's**, and a person's shell is not the boot.  This is
the distinction the call gives a program, not a change to which kernel lines
exist.

## Design

- A bitmask in the scheduler: one bit per pid.  A pid above the mask's width
  is answered `false` rather than aliased onto another bit.
- `SetDiagnosticQuiet(flag)`: sets or clears the calling pid's bit, answers
  zero.  Fork gives the child its own pid and therefore the loud default; a
  program that wants quiet sets it after the fork, which is what `exec` keeps
  and the shell does once.
- `crate::process::diag` wraps the diagnostics' `write_str` and `write_u32`:
  when the calling pid's bit is set the bytes are dropped.  The files that
  write only kernel diagnostics use the wrapper throughout; `streams.rs`,
  which also carries a program's own `WriteDebug`/`WriteConsole` bytes, keeps
  those on the raw path and wraps only its diagnostic blocks.
- `apps/shell` sets the bit before its first call, so its greeting open is
  quiet too.

## Alternatives

- **Remove the per-call lines from the kernel.**  They are the boot's
  evidence, and removing them would take the gate's proof with them.
- **A global quiet flag.**  A shell that set it would silence `init`'s checks
  in the same boot, which is the one program the lines exist for.
- **A shell that filters its own console.**  A program's bytes are the
  kernel's log; a program cannot take back what the kernel already printed.

## Drawbacks

- One syscall number and a 64-pid mask.  A boot with more than 64 processes
  on one image would leave the extra pids loud; this tree's gate boots fewer,
  and the answer is a false rather than a wrong bit.
- A program's diagnostics are its own to silence, and a debugging session
  that wants them sets the flag back.

## How this is proven

- The interactive gate's workflow prints the command answers with no
  `protofire: process 1 ...` line between them.
- `init`'s boot rows are unchanged.
- A scheduler test sets, reads and clears a bit for a pid and for one above
  the mask.

## Unresolved questions

- Whether the mask should grow to a per-task field if a boot ever exceeds 64
  processes.  The pid allocator is the place that would say so.
