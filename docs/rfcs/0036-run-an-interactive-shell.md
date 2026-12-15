# RFC 0036: Run an interactive shell

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-14
- **Supersedes:** none

**Superseded in part by [RFC 0037](0037-attach-the-interactive-shell-to-the-serial-line.md).**
The boot mode, the resident shell and the gate rows stand.  RFC 0037 replaces
the monitor `sendkey` bridge with the serial line, so `just shell-<machine>`
is the interactive recipe now and `just run-<machine>` is the log-streaming
boot this document's `run` used to be.

## Summary

Add a fourth boot mode whose first program is the shell itself, talking to a
person at a terminal instead of finishing a self-check.  A new `xtask shell`
command and `just shell-x86_64` recipe start that image, stream its serial
output live, and type what the person types into the guest's keyboard.  The
shipped boot, its self-checks and every gate row stay exactly as they are.

## Motivation

`just run-x86_64` reads like an interactive boot but is not one.  It starts
QEMU with the serial port in a file and the monitor's keyboard driven by a
scripted sequence, waits a fixed sixty seconds, then quits.  A person who wants
to look around the filesystem or try a command has no way in: their keystrokes
never reach the guest, and the terminal shows the boot only after it ends.
The live follow added for `run` fixed the blank screen but not the one-way
console.

The guest already has the other half of what is needed.  `apps/shell` is a real
command interpreter with `help`, `echo`, `pwd`, `ls`, `cat`, `env`, `exit`,
pipes and redirection, reading from the keyboard queue that QEMU's monitor can
drive.  What stops it being interactive is its lifetime, not its commands:
[`apps/shell/src/main.rs`](../../apps/shell/src/main.rs) returns after
`IDLE_US` (one second) with no key, and expects a parent to answer a signal
handshake before it reaches the command loop.

Making that shell reachable is a change to program lifecycle, which the tree
treats as kernel behaviour: the boot's own programs and the gate rows they
produce are a settled interface.  This RFC records the decision before that
code, as [`docs/rfcs/README.md`](README.md) requires.

## Current state

Four things have to fit together, and each is load-bearing for a different
gate.

- **The shell is a self-check, not a resident.** `_start` in
  `apps/shell/src/main.rs` opens the file named by `GREETING_PATH` for its
  `read` count, sends `SIGUSR1` with payload `SH` to its parent and spins until
  the parent answers `ID`, reads one key with a one-second deadline, prints
  any argument it was given, runs `run_commands`, then exits with status 23.
  `run_commands` returns only on the `IDLE_US` timeout (`:292`); `exit` is the
  only other way out.  Its argument today changes nothing except one printed
  line.
- **`init` starts three shells and waits for each.** Two are spawned directly
  at `apps/init/src/main.rs:1196` and `:1228`, both waited for with status 23
  required; the third is supervised by `service_manager` with
  `RUNS_MAX = 2`.  A shell that does not exit would park `init` at its first
  `sys_wait_process_of` and the supervisor at its own, so the boot would never
  reach init's final `sys_exit`.
- **The gate reads the ending.** `kernel/src/programs.rs:608` prints
  `every program exited`, `:623` the `exit statuses` line whose numbers include
  each shell's `23`, and `:693` `address spaces reaped`, all only when the
  scheduler finds no runnable task.  `tools/xtask/src/gate/expected/required/x86_64.rs`
  requires those lines and the supervisor's `2 of 2` rows.  A resident shell
  parked on the keyboard is `Waiting`, which `has_runnable` counts as work, so
  those lines would never be printed and `check` would fail.
- **The first program is chosen by the image, not the kernel.**
  `kernel/src/programs.rs:331` names `/system/bin/init` as `EXEC_PATH_FROM_BOOT`
  and writes it into each new program's stack; `tools/xtask/src/build.rs`
  places a program at that same path in the image.  `BootMode::Load` already
  uses this to put `load` at `INIT_PATH` in a variant image without touching
  the kernel.  `sys_read_console_within(_, 0)` waits for ever when a keyboard
  exists (`kernel/src/process/io/streams.rs:250`), and `user_abi`'s
  `sys_read_console` is that zero-timeout call.

## Design

### A third boot mode for the image

Add `BootMode::Interactive` beside `Normal` and `Load` in
`tools/xtask/src/build.rs`.  Like `Load`, it places a different program at
`INIT_PATH`: the shell.  It keeps `Normal`'s two CPUs, since a person typing at
a shell does not need the load program's four.  Neither `init` nor
`service_manager` runs in this mode; the image still contains them, built by
the same code, but nothing spawns them.  `xtask check` and `xtask check-load`
keep their modes and their expected rows unchanged.  The interactive mode has
two commands: `xtask shell` gives a person the terminal, and `xtask
check-shell` boots the same image with a fixed script typed through the same
bridge.  The second is a gate because the ready line, the keyboard path and
the clean ending are determined even though a person's typing is not.

### One shell binary, two entry paths

The shell tells which boot it is in from a flag it reads at start, set by the
image the same way `INIT_PATH` is: a distinct constant name in the shell's own
exec block is not available, so the shell detects the resident path by its
parent.  As the first program its parent is zero and no handshake can be
answered; spawned by `init` it has a parent that does answer.  Concretely:

- When `sys_get_ppid()` is zero, skip the `SH`/`ID` handshake and the greeting's
  role as an exit-status source; the shell is the boot's program, not a child.
- In that same path, read keys with `sys_read_console` (zero timeout, wait for
  ever) instead of the two one-second deadlines, and make the command loop
  stay when the keyboard is quiet.  The loop's only exits are then `exit` and
  QEMU going away.
- The greeting is still opened and read: the program still has to prove the
  filesystem path works, and keeping one read before the prompt means the
  interactive boot exercises the same open/read/close as the shipped one.

The shipped path, spawned by `init` with a parent, the two deadlines and
status 23, is untouched.  No kernel syscall, ABI number or process-state
rule changes.  The difference lives in one program's entry branch.

### The host side

`xtask shell --machine x86_64` starts the interactive image through the same
boot path as `run`, with `follow` on so the serial log reaches the terminal as
it is written.  It does not run the scripted key thread.  Instead:

- one thread reads lines from the process's stdin, maps each printable
  character to a QEMU `sendkey` name (letters, digits, space, punctuation with
  the shift names the shell already uses), sends `ret` for Enter, and writes
  each through the monitor's stdin with the same per-key gap the gate uses;
- the main loop keeps following serial output, and still notices QEMU exiting
  on its own;
- `exit` typed in the guest ends the shell; QEMU still halts rather than
  exiting, so the host closes it through QMP as `run` does.  A second thread
  can also end the session on host EOF (Ctrl-D), which sends the QMP quit.
- A `just shell-x86_64` recipe calls this command.  It is documented next to
  `run-x86_64`, with the note that only x86_64 has a keyboard: `has_xhci` and
  the virtio keyboard are x86_64-only, and the other machines' kernels answer
  a console read with zero immediately.

The interactive image is a build product like the load image: same target
directory, same disk and NVMe files, produced on demand and removed after the
session.  Nothing is installed and no file in the tree is rewritten.

## Alternatives

- **Type into the running shipped boot instead.**  Rejected: `init` waits for
  each shell to exit and the gate requires the ending rows, so a shell that
  stays would break `check`.  The interactive mode has to be a separate boot.
- **Change `apps/shell` to stay resident for every boot.**  Rejected for the
  same reason, and it would also make the supervisor's `RUNS_MAX = 2` policy
  untestable: no shell would ever exit to be restarted.
- **Give the shell a command-line flag, e.g. `sys_spawn_with(path,
  "interactive")`.**  Rejected as the *entry* signal.  The first program is
  execed with no argument, so a resident shell started as the boot program
  could never receive it; a wrapper would then be needed, and that is one more
  program and one more path to keep in the image.  Parent identity is already
  a fact at entry and needs no new data in the image.
- **Bridge a serial terminal instead of keyboard events.**  Rejected: the
  kernel's serial port is write-only and `sys_read_console_within` reads the
  keyboard queue.  Pointing QEMU's serial at stdin would type into a device
  nobody reads.
- **Make a raw-mode terminal bridge with a new dependency.**  Rejected for
  the first version: line-buffered stdin needs no `libc` or `termios` crate
  and the shell already edits and echoes its own line.  Raw mode can be added
  later without changing the guest side.

## Drawbacks

- One more boot mode and one more image variant to build, documented in
  `docs/status.md` so a reader can see which machine has it.
- The host bridge maps keys by name, so a key the mapping omits or a keyboard
  layout other than the PS/2 Set 1 the shell assumes can type the wrong
  character.  The shell already carries that table; this does not make it
  more general.
- An interactive session keeps QEMU and four disk files alive until `exit` or
  Ctrl-D.  A forgotten session holds those resources; the command has no
  gate-owned timeout by design.
- The gate types a fixed script, so it proves the keyboard path and the
  guest's answers but not a person's experience at a terminal: line-buffered
  input, the pace of typing and where the prompt appears are still only
  observed in a manual session.  The gate does not assert anything about a
  human's timing.

## Compatibility and migration

No on-disk format, syscall number, ABI constant or expected boot row changes.
`init`, the supervisor and `service_manager` keep their current behaviour and
the shipped image is byte-for-byte the same program set it was.  The shell
gains a branch that only its zero-parent entry takes, so a `status 23` shell
spawned by `init` behaves exactly as before.  Nothing is migrated: a new
recipe appears and the old ones keep working.  Machines without a keyboard
get no `shell` recipe and no mode; asking for one on them is refused with a
message rather than starting a session nobody can type into.

## How this is proven

- Host unit tests over the character-to-`sendkey` mapping: every letter,
  digit and punctuation the shell's command set uses maps to a name QEMU
  accepts, and an unmapped character is dropped rather than sent as garbage.
- `cargo test --offline --workspace` and `cargo clippy --offline --workspace
  --all-targets -- -D warnings` pass with the new mode and bridge.
- A manual `just shell-x86_64` session shows a shell prompt, runs `help`,
  `echo` and `pwd` from typed keys with the guest's own echo in the serial
  output, and ends on `exit` with QEMU closing cleanly and the temporary
  disks and log removed.
- `cargo xtask check-shell --machine x86_64` is a step of `p3`.  It waits for
  the ready line, types `help`, `echo <token>`, `pwd` and `exit`, and requires
  the guest's own answer to each, the `every program exited` row and the
  `address spaces reaped` row.  The token is not a word the shell prints on
  its own, so a log that passed without the keyboard cannot pass this step.
  `VERIFY_NO_SHELL=1` declines it for runners without QEMU and prints that it
  declined.
- `sh scripts/verify.sh p3` still passes: the shipped boot's `check` rows,
  `check-load`'s four cases, the foreign judges and the load CPU count are
  unchanged, which is the evidence that the new branch did not move the
  self-check shell.
- `sh scripts/check-commits.sh` passes over the commits that implement this
  decision.

## Unresolved questions

- Whether the shell should print a distinct banner in interactive mode so a
  reader of a saved log can tell it from the self-check shell.  The prompt
  already differs, so this is not required for the first version.
- Whether a future version should use raw mode for keys with no line-buffered
  equivalent.  The guest's own line editor handles backspace, `Ctrl-U` and
  history, so the line-buffered bridge is enough for the command set today.
