# RFC 0038: Write a terminal directly, not through the log

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-14
- **Supersedes:** none

## Summary

Add `WriteConsole` (number 205): the bytes a program writes reach the serial
port **as they are given**, without the per-CPU line buffer that `write_str`
keeps so a kernel line is one atomic burst.  The interactive shell's prompt and
its echo use it, which is what makes them appear between keystrokes instead of
with the Enter that ends the line.

`WriteDebug` and the kernel's own log stay exactly as they are.

## Motivation

The tree buffers a line per CPU in `arch::serial::write_str`: a boot line such
as `protofire: cpu 1 id 1, ticking, 1 ipi(s)` is eight calls, and writing each
through the port would let another CPU's line land between any two of them.
The buffer is flushed at the newline, which is what makes a line atomic.

A terminal's prompt and echo are not lines.  `$ ` has no newline, and neither
does the `q` a person types; both sat in the buffer until Enter supplied the
`\n`, so a session showed nothing while the person typed and then produced the
whole line, prompt included, at once.  Measured with a pipe for input, so the
host's own line discipline was not involved: a byte written to the shell
produced no output until the next newline.

## Design

- Each architecture's serial driver gains `write_console(bytes)`: a loop over
  the existing `write_byte`, which is already immediate, mirrored to the screen
  and independent of the line buffer.
- `WriteConsole(buffer, length)` is appended as syscall 205.  It validates the
  caller's buffer the way `WriteDebug` does and calls `write_console`.  The
  answer is the length, and a buffer that is not UTF-8 writes its valid prefix,
  the same rule `WriteDebug` keeps.
- `apps/shell` sends its console output through `WriteConsole`; a redirection
  still goes through `Write`, and the kernel's own lines still go through
  `write_str` and keep their lockstep.

## Alternatives

- **A `FlushConsole` call beside `WriteDebug`.**  The line buffer is per CPU,
  and a task can migrate between its write and its flush, so the flush would
  empty another CPU's buffer and leave the prompt behind.
- **Make `write_str` unbuffered.**  That is the interleaving the buffer was
  added to stop, measured as `pro0tofire: unhandled exception 12 label(s)`.
- **End every prompt and echo with a newline.**  It would move the cursor off
  the line the person is typing on.

## Drawbacks

- One more syscall number, and a second way for a program to say bytes.  The
  difference is the destination's unit: `WriteDebug` is a line of the log,
  `WriteConsole` is a byte of a terminal.
- A program's console output no longer reaches the kernel's log ring.  It
  reaches the serial port, which is the log a person and the gate read; the
  ring is the kernel's own record and never promised a program's stdout.

## How this is proven

- A pipe-driven session: the prompt and each echoed byte appear before the
  Enter that ends the line, which is the measurement that failed before.
- The four machines' `check-shell` rows are unchanged.
- `cargo test --offline --workspace`, clippy, and `sh scripts/verify.sh p3`
  pass.

## Unresolved questions

- Whether the screen mirror should also be immediate for this path.  It is
  today, because it is the same `write_byte`.
