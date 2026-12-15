# RFC 0039: Port the old shell's commands into a shell core

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-15
- **Supersedes:** none

## Summary

The shell this tree ships is a self-check: seven builtins, a line editor and
nothing else.  The previous tree (v0.8.15, restored beside this one) had a
shell with about fifty builtins, pipelines, redirections, globbing,
`if/for/while` and aliases.  This RFC proposes porting **behaviour**, not
code, into a `shell-core` crate that is written against this tree's own
`user_abi`, is host-testable without a machine, and keeps the terminal
decisions RFC 0037 and RFC 0038 made.

It landed in six phases.  The command table, the evaluator and the language
all live in `libs/shell-core`; `apps/shell` keeps the terminal, the heap and
the ring-3 loop, and supplies the `Sys` implementation over `user_abi`.

- **Landed:** the tokenizer and argv (quotes keep a space in one argument),
  `;`, `&&`, `||`, one pipe, `<`/`>`/`>>`, glob expansion (`*`, `?`, `[...]`),
  variables (`$NAME`, `${NAME}`, `$?`, `$#`, `$1`..`$4`, `$*`, `$@`), alias
  expansion, the `if`/`for`/`while`/`until` control flow with multi-line
  continuation, and forty-five builtins: `help`, `exit`, `echo`, `pwd`, `cd`,
  `env`, `true`, `false`, `ls`, `cat`, `mkdir`, `rm`, `touch`, `mv`, `cp`,
  `stat`, `head`, `tail`, `wc`, `grep`, `sort`, `uniq`, `hexdump`, `ps`,
  `kill`, `dmesg`, `mount`, `umount`, `df`, `du`, `find`, `diff`, `uname`,
  `uptime`, `sysinfo`, `history`, `alias`, `unalias`, `export`, `shift`, `read`,
  `source`, `clear`, `sleep` and `test`.
- **Landed, the boundary:** `sys::Sys` is the semantic call surface (no ABI
  number or record offset leaks into layer 0), `Context` carries the machine,
  the input descriptor, the output target and the history, `CmdResult` is the
  status `&&`, `||` and `if` branch on, and `eval` runs lines, pipes,
  redirections and control flow against that context.  `apps/shell/src/abi_sys.rs`
  implements `Sys` over `user_abi`; a `FakeSys` in the crate's host tests
  holds an in-memory filesystem, descriptors, pipes and counters and drives
  every builtin and workflow through `eval::run_line`.
- **Deviation from the sketch below:** the working directory and process
  environment stay with the kernel (`cd` calls `SetCurrentDir` and relative
  paths resolve there); the shell's variables, aliases and positional
  parameters stay in the crate's language state.  Diagnostics are written to
  the context's output as they happen and `CmdResult` carries the status.
- **Still out of scope:** the deferred commands and their reasons in phase 6,
  and the `ls -l` record growth the unresolved questions name.  The hot paths
  still use fixed buffers because they run on a one-page stack.

## Motivation

A person who types `ls` expects it sorted, `cd` expects a working directory,
and a shell that offers `help` with seven lines is a debug console, not a
shell.  The previous tree is the reference for what a Protofire shell does,
and it is available: its shell lives under the restored tree's
src/user/program/shell and its commands under shared/src/commands, with
shared/src/dispatch.rs as the table.

The new tree cannot import that code.  The old shell ran partly in ring 0, used
`kernel::console`, `kernel::process::Scheduler` and kernel `Mutex` globals, and
its command functions took a `String`-returning shape built on an allocator the
kernel owned.  This tree's shell is a ring-3 program whose calls are the
`user_abi` wrappers, whose terminal is user space (RFC 0037), whose output is
`WriteConsole` (RFC 0038), and whose heap, if it wants one, is `brk`.  Porting
the old source would import the old kernel's assumptions; porting the
behaviour keeps the new tree's boundaries.

## Design

### The crates

- `apps/shell` stays the binary: it owns the serial line, the line editor, the
  history, and the read-eval-print loop.
- A new `shell-core` crate (`no_std`, `alloc`) holds:
  - `line`: words, quotes, operators (`;`, `&&`, `||`, `|`, `<`, `>`, `>>`)
    and the pipe split.
  - `language`: `$VAR`, `${VAR}`, `$?`, positional parameters, alias
    expansion, statement splitting and the continuation block.
  - `glob`: `*`, `?`, `[...]` matching, expanded against a directory listing
    the caller supplies.
  - `eval`: the evaluator, pipelines, redirections and
    `if/for/while/until`.
  - `commands`: the command table and every builtin.
  - `context` and `sys`: the trait for every call a command makes and the
    context carrying it, so a host test supplies a fake filesystem and a
    machine supplies `user_abi`.
  - `catalog`, `history`: the syntax keywords with `parse_usize`, and the
    line history.

### The command table

The old dispatch is a `match` of about fifty arms.  This one is a table:

```rust
pub struct Command {
    pub usage: &'static str,
    pub summary: &'static str,
    pub run: fn(&mut Context<'_>, &[&[u8]]) -> CmdResult,
}

pub static COMMANDS: &[Command] = &[...];
```

`help` is generated from the table, so a command that exists is a command
`help` names and a test can walk every row.  A `match` that forgot the help
text is what made the old tree's help drift.

`Context` carries what a command may touch:

```rust
pub struct Context<'a> {
    pub sys: &'a dyn Sys,
    pub history: &'a mut History,
    pub input: Option<usize>,
    pub output: Output,
}
```

A command returns a `CmdResult`; it does not print through a global.  That is
what lets a host test assert a command's bytes without a UART and lets a
pipeline put a file on the command's output.

### What the new architecture changes

- **Ring 3 and `user_abi`.**  A command calls the same wrapper a program does.
  `mount`, `umount`, `list_mounts`, `list_processes`, `send_signal`,
  `spawn`, `wait_process_of`, `brk` and the descriptor calls all exist; a
  command that needs one this ABI does not serve answers
  `NotImplemented` with a reason rather than reaching into the kernel.
- **The terminal is the shell's.**  The kernel console is a log; the prompt,
  echo, editing and history are `apps/shell`'s (RFC 0037), and output goes
  through `WriteConsole` (RFC 0038).  A command's output is bytes on a
  descriptor, and the shell decides where they land.
- **No kernel globals.**  `cwd`, environment, aliases, positional parameters
  and the shell's status live in the shell process.  The old tree's
  `crate::kernel::sync::Mutex` statics have no counterpart here.
- **A heap is the shell's to make.**  The old commands build `String`s and
  `Vec`s.  The new shell has none today; the port backs `alloc` with a
  `brk`-grown arena.  A command that only reads or writes descriptors can be
  written without allocating, and the core is expected to keep the hot paths
  (`echo`, `cat`, `ls`) allocation-light.
- **No job control.**  The ABI has no session, process group or controlling
  terminal, so `&`, `jobs`, `fg` and `bg` are out of scope: a background
  process would have no one to stop it and no terminal to give back.  The
  RFC states this rather than porting a promise the kernel cannot keep.
- **Sorted listings.**  `read_dir` now answers in name order (the namespace
  sorts), so `ls` is sorted without the shell sorting a directory itself.
- **A screen, not only a serial line.**  Every line the shell writes also
  reaches the framebuffer console, which repaints the row a newline ended.
  A command that prints a hundred lines costs a hundred rows, not a hundred
  screens.

### Phases

Each phase ends with the gate green and a `check-shell` script that exercises
it on all four machines.

1. **Core.**  Tokenizer, expansion, glob, pipeline, redirection,
   `;`/`&&`/`||`, the command table, `help`, `exit`, `echo`, `pwd`, `cd`,
   `env`, `export`, `true`, `false`.
2. **Files.**  `ls` (`-a`, `-l` where `stat` can answer), `cat`, `mkdir`,
   `rm` (`-r`), `mv`, `cp`, `touch`, `stat`, `df`, `du`, `find`.
3. **Text.**  `head`, `tail`, `wc`, `grep`, `sort`, `uniq`, `diff`,
   `hexdump`.
4. **System.**  `ps`, `kill`, `uname`, `uptime`, `dmesg`, `sysinfo`,
   `history`, `sleep`, `clear`, `test`, `mount`, `umount`, `list mounts`.
5. **Language.**  `if/for/while/until`, `source`, `alias`, `shift`, `read`,
   `set -e` semantics for `&&`.
6. **Deferred, and the reasons.**  `top`, `sched`, `trace`, `perf` need
   scheduler and tracing interfaces this tree does not expose to ring 3;
   `login`, `su`, `passwd`, `useradd`, `userdel`, `whoami`, `id`, `chown`
   need the account model the old tree had and this one has not; `fuse`,
   `virgl`, `lumina` and the demo launchers are that tree's demos and stay
   there.  Each is a line in the RFC, not a silent absence from `help`.

### Testing

- `shell-core` compiles on the host with a fake `Sys`: tokenizer, expansion,
  glob, dispatch and every pure command (text filters, `echo`, `test`) are
  unit tests with no machine.
- `apps/shell` keeps its host tests for the line editor and history.
- `check-shell` grows a script that runs a workflow in `/tmp/shell-test`:
  `mkdir`, `echo hello > a`, `cat a`, `ls`, `grep`, `wc`, `cp`, `mv`, `rm`,
  `stat`, `df`, `ps`, `uname`.  The gate asserts the bytes the guest prints,
  not that a command returned: the guest's own output is the evidence.
- The gate's fixed script stays the deterministic half; a command whose
  output depends on a machine's devices is checked for its shape, not its
  count.

## Alternatives

- **Import `shared/` as it stands.**  It depends on the old kernel's console,
  scheduler, `Mutex` and ABI; the import would drag the old tree's ring-0
  design into this one, which is the boundary this tree was built to draw.
- **Keep the seven-command shell.**  It is enough to prove the kernel runs a
  program; it is not a shell, and the person using it said so.
- **A command per external program.**  The old tree spawned ring-3 utilities
  for a few commands, but a shell whose `cd` is a process is a shell that
  cannot change its own directory.  Builtins stay builtins; `spawn` is for
  programs that are not shell state.

## Drawbacks

- The shell binary grows with the command table and the heap.  The image has
  room, and a command is only linked when it is in the table.
- A `Sys` trait is one more indirection per call.  The host tests and the
  fake filesystem are the reason it exists.
- Six phases is a long project; phase 1 alone changes the shell's shape.

## How this is proven

- Each phase: `cargo test --offline --workspace`, clippy, the extended
  `check-shell` on every machine, and `sh scripts/verify.sh p3`.
- `help` walks `COMMANDS`; a test asserts every row's name is unique and
  every row has a summary.
- The status page gains the command list when phase 1 lands, not before.

## Unresolved questions

- The pipe and redirection reader moved into `eval` with the rest of the
  evaluator; no part of it stayed in the binary.
- Whether `ls -l` can be honest with the `stat` record this ABI returns
  (sixteen bytes) or whether the record grows first.
- Whether `mount` belongs in the shell at all once init owns the namespace,
  or whether it should be an init verb a person never types.
