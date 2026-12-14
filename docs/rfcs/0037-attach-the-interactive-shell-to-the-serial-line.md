# RFC 0037: Attach the interactive shell to the serial line

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-14
- **Supersedes:** none

## Summary

The interactive boot introduced by RFC 0036 gets its keys from the **serial
line**, the way a QEMU terminal has always carried them, instead of from the
monitor's `sendkey`.  Three pieces make that real: a UART receive path in each
architecture's serial driver, a `ReadSerial` call that hands a program the
bytes the terminal sent, and a resident shell that reads them, echoes them and
edits its line in the program.  `just run-<machine>` and `just shell-<machine>`
then start the image with QEMU's serial port on this terminal, so a person
types at the guest rather than at the monitor.

The shipped boot, its self-checks, every gate row and `ReadConsole`'s
contract stay exactly as they are.

## Motivation

`cargo xtask shell` does not behave like a terminal, and the reason is the
channel, not the shell.  Its keys travel from the host's line-buffered stdin
to QEMU's monitor as `sendkey` names with a 180 ms gap between each, because a
burst of six has been measured to arrive as fewer than six.  A person
therefore types a whole line before anything reaches the guest, cannot use
backspace in the guest, cannot see their own typing, and cannot type on any
machine without an xHCI keyboard.  `just run-<machine>` is worse: it boots the
shipped image, streams a log and waits for a sixty-second deadline, so the
terminal is one-way.

Both older systems this tree was built beside do the obvious thing instead:

- The previous Protofire tree's `make run` was documented as "x86_64 demo
  shell on QEMU q35, interactive over serial (no window)".  Its serial driver
  polled COM1's receive register and fed the bytes to the console TTY, and its
  shell read lines from that console.
- xv6's `make qemu` runs `qemu ... -nographic`; the guest's console driver
  reads the UART, so the terminal's stdin is the guest's stdin without a
  translation layer.

QEMU already puts a stdio character device in raw mode when it is a terminal.
The missing half is entirely in this tree: nothing reads the UART.

## Current state

- `arch/x86_64/src/serial.rs`, `arch/aarch64/src/serial.rs` and
  `arch/riscv64/src/serial.rs` transmit and only transmit.  The x86_64 driver
  has the `inb`/`outb` helpers an input path needs; the other two have
  `read_reg` and a transmitter-empty check.
- `kernel/src/process/io/streams.rs` serves `ReadConsole` from
  `xhci::KeyboardQueue`, which holds PS/2 Set 1 scancodes.  Its own comment
  states the contract: the kernel does not translate, because a keyboard
  layout is the program's decision.
- `apps/shell/src/main.rs` translates those scancodes with its own table,
  keeps shift and Ctrl state, and edits a line in a 96-byte buffer.  It does
  not echo: the bytes it accepts are never written back, which is invisible
  when the host types a whole line at once and wrong for a terminal.
- `tools/xtask/src/build.rs` gives every boot `-serial file:<log>` and, on a
  machine with a keyboard, `-monitor stdio`.  The monitor's `sendkey` is the
  only input channel, and `run_shell` refuses a machine without an xHCI
  keyboard.

## Design

### Read the UART in each architecture

Add `try_read_byte() -> Option<u8>` to each serial driver, next to the
existing transmit path and with the same register naming:

- x86_64: line status register bit 0 is "data ready"; read the data register
  when it is set.
- aarch64: the PL011 flag register bit 4 is `RXFE`; read the data register
  when it is clear.
- riscv64: the 16550 line status register bit 0 is "data ready"; read the
  data register when it is set.

None of them enables the receive interrupt.  The kernel already has one place
that polls devices on a period, `crate::deferred::run`, which the timer tick
asks for and program context performs; a poll there costs a register read a
tick and keeps the three machines identical.  Enabling a UART interrupt would
add a fourth machine-specific line to route before the first key, which is a
mechanism for a device that does not need one.

### A serial queue and a call that reads it

`kernel/src/serial_input.rs` holds a 64-byte queue, a wait key and a presence
rule, shaped like `xhci::KeyboardQueue` and for the same reasons: a program
parking on an empty queue is the only way a reader waits without spinning,
and one key for the queue is what makes one keypress wake one reader.

`crate::deferred::run` drains `arch::serial::try_read_byte` into that queue
and wakes it.  The queue is **enabled by its first reader**: until a program
calls `ReadSerial`, the poll is a no-op, so the shipped boot's console reads
do not gain a wait they never had.

`ReadSerial(buffer, length, timeout_us)` is appended as syscall number 204 and
served beside `ReadConsole` in `kernel/src/process/io/streams.rs`.  Its three arguments
and its park-and-deadline behaviour are `ReadConsole`'s; what differs is the
queue and the fact that the answer is the terminal's **characters**, not a
keyboard's scancodes.  `ReadConsole` is not renumbered, reshaped or reread.

### The shell owns the terminal

`apps/shell`'s resident branch, the one whose parent is zero, reads
`ReadSerial` instead of `ReadConsole`.  A new module, `apps/shell/src/terminal.rs`,
turns those bytes into a line: printable bytes are appended **and echoed**,
`\r` and `\n` submit, `0x7F` and `0x08` erase a byte with the three-byte
`\b \b` erase, `0x15` (Ctrl-U) forgets the line, and `ESC [` `A`/`B` walk the
history the shell already keeps.  The prompt becomes `$ ` with no newline,
because it is a terminal prompt rather than a line of the kernel's log.

The spawned shell keeps its scancode path, its one-second idle budget and its
`$ \n` prompt: it is a self-check that `init` waits for, and moving its input
would move the boot's rows.  The terminal module takes its reader and writer
as functions, so its editing has host tests and neither build needs a UART to
exercise it.

### The host attaches the terminal

`tools/xtask` gains an interactive form of `run_inner` that passes
`-serial stdio` instead of `-serial file:`, drops `-monitor stdio`, inherits
the terminal's stdin and tees QEMU's stdout into the log the loop watches.
The loop still ends on `address spaces reaped` and still quits through QMP, so
a shell that exits returns the terminal to the host.  A machine with a
keyboard keeps the old monitor path for the gate's scripted boots; the
interactive path no longer needs a keyboard at all.

`just run-<machine>` becomes that interactive boot on every machine with an
image.  The log-streaming boot it used to be moves to `just boot-<machine>`,
which is what `xtask run` still is.  `just shell-<machine>` keeps its name as
the explicit spelling of the same thing for one machine.

`check-shell` writes its script to QEMU's stdin after the ready line instead
of typing it through the monitor, and p3 runs it for every bootable machine
rather than x86_64 alone.  The expected rows do not change: the ready line,
the four answers and the two ending rows are the same bytes.

## Alternatives

- **Raw terminal mode on the host and one `sendkey` per byte.**  No kernel
  change, but the 180 ms gap exists because bursts are lost, so typing would
  be laggy and lossy; there is no paste, no multi-key chord, no way to run
  over a pipe, and no path for the machines without an xHCI keyboard.
- **A kernel console with a line discipline.**  This is what the previous tree
  had, and it duplicates the shell's editor in the kernel and puts a layout
  decision there, which `ReadConsole`'s own comment says belongs in the
  program.
- **Translate serial ASCII to PS/2 scancodes in the kernel.**  It would leave
  the shell untouched, but it would put a US keyboard layout in the kernel
  and make the console's bytes mean two different things depending on their
  source, which is worse than a second call.

## Drawbacks

- One more syscall and one more queue to keep in step with `ReadConsole`.
- A program that reads the serial line owns its echo and editing, so a
  program that does not implement them gets a terminal it cannot see.
- The UART is polled; a byte that arrives while no reader is parked waits in
  the 16-byte FIFO and is drained at the next poll.  A paste longer than the
  FIFO loses what the device drops, which is the same limit the console has
  always had.

## Compatibility and migration

A new number, 204, is appended; no number moves and no existing call changes
its arguments or its answer.  `PUBLIC_SYSCALL_COUNT` grows by one, which a
program built against the old count satisfies because the rule is that a
program's count must not exceed the kernel's.  The boot images, their
self-checks and every gate row are unchanged; a `boot-<machine>` run is
byte-for-byte the old `run-<machine>`.

## How this is proven

- Host tests for the terminal module: a printable byte is echoed and lands in
  the line, a backspace erases both the byte and the screen, Ctrl-U forgets
  the line, `\r` submits, and an escape sequence is read as one key rather
  than three characters.
- `cargo test --offline --workspace` and `cargo clippy --offline --workspace
  --all-targets -- -D warnings` pass with the new call and queue.
- `cargo xtask check-shell --machine <each bootable machine>` boots the
  interactive image, writes `help`, `echo <token>`, `pwd` and `exit` to its
  serial stdin, and requires the guest's own answer to each plus the two
  ending rows.  `VERIFY_NO_SHELL=1` declines it and prints that it did.
- A manual `just run-x86_64` session shows a `$ ` prompt, echoes each
  keystroke, erases a mistyped byte, runs `help`, `pwd` and `exit`, and
  returns the terminal when the shell exits.  The same session on aarch64 and
  riscv64 is the evidence that the serial path is the machine's and not
  x86_64's.
- `sh scripts/verify.sh p3` still passes, with the boot and load rows
  unchanged.

## Unresolved questions

- Whether a paste larger than the 16-byte UART FIFO should be buffered in the
  kernel rather than dropped by the device.  The first version takes the
  device's answer.
- Whether `ReadSerial` should be a descriptor instead of a call.  A device
  model is the tree's larger missing piece, and this call is the smallest
  shape that makes a terminal work without it.
