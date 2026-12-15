//! apps/shell/src/main.rs
//!
//! `shell`: the second program the tree ships, and the first one a program
//! other than the boot can start.
//!
//! ## What it is
//!
//! Not the interactive shell the doc comment once promised, that one needs a
//! console descriptor this kernel does not serve yet.  What it is, is the
//! smallest program whose **running is somebody else's doing**: `init` starts
//! it, and the exit status it answers is the evidence the start worked.  A
//! program that reads the greeting and answers its length is the shortest
//! body whose exit status cannot be produced without the kernel having
//! loaded, mapped and run a second image from the filesystem, 23 is the
//! greeting's length, and no constant this program was handed can fake it.
//!
//! ## Ring 3, and where the wrappers live
//!
//! The calls go through the `user_abi` crate, the same gate `init` uses:
//! two programs that spell the gate separately are two places for one fact
//! to drift, which is why the crate exists.

#![cfg_attr(target_os = "none", no_main)]
// The syntax is compiled on the host as well as on the machine, and the host is
// where its tests run: `cargo test -p shell` links a program that has a `main`,
// so the parser cannot live behind `cfg(target_os = "none")` with the rest.
// `no_std` is the machine's, and it is the only thing that is: the parser names
// `core` and an array, and a test of it needs nothing either.
#![cfg_attr(target_os = "none", no_std)]

#[cfg(target_os = "none")]
extern crate alloc;

pub use shell_core::catalog;
pub use shell_core::glob;
pub use shell_core::history;
pub use shell_core::language;
pub use shell_core::line;

#[cfg(target_os = "none")]
pub mod commands;
#[cfg(target_os = "none")]
pub mod heap;
pub mod terminal;

#[cfg(target_os = "none")]
use core::panic::PanicInfo;

#[cfg(target_os = "none")]
use user_abi::OPEN_READ;
#[cfg(target_os = "none")]
use user_abi::OPEN_WRITE_CREATE;
#[cfg(target_os = "none")]
use user_abi::SEEK_END;
#[cfg(target_os = "none")]
use user_abi::SIGUSR1;
#[cfg(target_os = "none")]
use user_abi::insist;
#[cfg(target_os = "none")]
use user_abi::sys_arg_count;
#[cfg(target_os = "none")]
use user_abi::sys_arg_value;
#[cfg(target_os = "none")]
use user_abi::sys_close;
#[cfg(target_os = "none")]
use user_abi::sys_exit;
#[cfg(target_os = "none")]
use user_abi::sys_get_ppid;
#[cfg(target_os = "none")]
use user_abi::sys_open;
#[cfg(target_os = "none")]
use user_abi::sys_pipe;
#[cfg(target_os = "none")]
use user_abi::sys_read;
#[cfg(target_os = "none")]
use user_abi::sys_read_console_within;
#[cfg(target_os = "none")]
use user_abi::sys_read_dir;
#[cfg(target_os = "none")]
use user_abi::sys_read_serial;
#[cfg(target_os = "none")]
use user_abi::sys_seek;
#[cfg(target_os = "none")]
use user_abi::sys_send_signal;
#[cfg(target_os = "none")]
use user_abi::sys_set_diagnostic_quiet;
#[cfg(target_os = "none")]
use user_abi::sys_set_length;
#[cfg(target_os = "none")]
use user_abi::sys_set_signal_handler;
#[cfg(target_os = "none")]
use user_abi::sys_sigreturn;
#[cfg(target_os = "none")]
use user_abi::sys_sleep;
#[cfg(target_os = "none")]
use user_abi::sys_write;
#[cfg(target_os = "none")]
use user_abi::sys_write_console;

/// The path the shell reads, NUL-terminated in its own `.rodata`: the same
/// file `init` reads, which is what makes the two statuses comparable, the
/// shell answers the file's length where `init` answers its first byte.
#[cfg(target_os = "none")]
static GREETING_PATH: &[u8] = b"/greeting.txt\0";

/// The read's buffer length: longer than the greeting, shorter than a page.
#[cfg(target_os = "none")]
const BUFFER_LEN: usize = 32;

/// How long this shell waits for a keystroke.
///
/// Longer than any keystroke the host types takes to arrive, and far shorter
/// than a checker's patience, so a shell that is not the one the key was meant
/// for returns rather than parking the boot.
#[cfg(target_os = "none")]
const ONE_SECOND_US: usize = 1_000_000;

/// How long the command loop waits between keys once it has one.
///
/// The same reasoning as [`ONE_SECOND_US`] and the same number: a shell whose
/// keyboard has gone quiet returns to its caller rather than blocking the boot
/// on a key nobody will type.
#[cfg(target_os = "none")]
const IDLE_US: usize = 1_000_000;

/// The longest line this shell edits, in bytes.
#[cfg(target_os = "none")]
const LINE_BYTES: usize = 96;

/// A path buffer, including its NUL terminator.
#[cfg(target_os = "none")]
const PATH_BYTES: usize = 256;

/// What a panic does in a program with no unwinder: stop.
#[cfg(target_os = "none")]
#[cfg_attr(target_os = "none", panic_handler)]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// The host build, which is a typecheck and nothing else.
#[cfg(not(target_os = "none"))]
fn main() {}

/// The program's entry, named by the linker script.
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    // This program is a person's terminal, not the boot's check: the kernel's
    // per-call lines are the boot's evidence and land between a prompt and
    // its answer, so this pid turns them off before its first call (RFC 0040).
    insist(sys_set_diagnostic_quiet(true));
    let mut buffer = [0u8; BUFFER_LEN];
    let descriptor = insist(sys_open(GREETING_PATH.as_ptr() as usize, OPEN_READ));
    let read = insist(sys_read(descriptor, &mut buffer));
    insist(sys_close(descriptor));

    // The length is the answer, and a zero read is not one: a program that
    // answered 23 without reading would be answering a constant, which is
    // the one thing this exit status exists to refuse.
    if read == 0 {
        sys_exit(1);
    }

    // The parent tells the two entries apart.  Started by `init`, this
    // process has a parent that answers the signal handshake, and the
    // greeting's read length is the exit status it reports.  Started as the
    // boot's own program it has no parent to answer, so the handshake would
    // spin for ever: this is the resident shell, and a line says so before
    // the first prompt so a reader of the log and the host's key bridge can
    // both tell which shell they are looking at.
    let parent = insist(sys_get_ppid());
    let resident = parent == 0;
    if !resident {
        // The signal, in both directions.  First this process arms its own
        // handler, the address is its own code, and the contract is the fault
        // handler's: the record arrives in the argument registers, and the way
        // out is `ReturnFromException(resume, value)`.  Then it tells the
        // parent it is ready, and spins for the delivery, which the kernel
        // makes at the next install of this context, the first tick after the
        // parent's send, not the send itself, because a context mid-flight on
        // another CPU is the kernel's to leave alone.
        let handler = signal_handler as *const () as usize;
        insist(sys_set_signal_handler(SIGUSR1, 1, handler));
        insist(sys_send_signal(parent, SIGUSR1, 0x5348));
        while DELIVERED.load(core::sync::atomic::Ordering::Acquire) == 0 {
            core::hint::spin_loop();
        }
    }

    // The resident shell is a terminal, and its bytes are the serial line's.
    // A person's typing is slower than any budget, so this loop has no
    // deadline: the kernel parks it until a byte arrives.  `exit` ends the
    // process inside `run_line`; a reader that answers nothing is a machine
    // with no terminal, and the greeting's length is still the honest status.
    if resident {
        run_serial_shell();
        sys_exit(read)
    }

    // One keystroke, read the way a shell reads one: the call **parks** until
    // the console queue has a byte, so this line waits for the gate's typed key
    // instead of spinning on an immediate zero.
    //
    // The deadline is what makes two shells safe.  Both are started from one
    // binary and both reach this point, and the host types exactly one key, so
    // a reader with no deadline would park the second shell for ever and the
    // boot would never finish.  Measured: the first version of this line did
    // that. A second that passes is far longer than a keystroke needs and far
    // shorter than the checker's patience.
    //
    // What arrives is the driver's byte, not a character.  The kernel does not
    // translate (see `process/io.rs`: a layout is a program's decision), so
    // this program carries the PS/2 Set 1 table it was written against and
    // prints both, because the pair is the evidence: the byte proves a key
    // reached ring 3, and the character proves the table in user space read it.
    let mut key = [0u8; 1];
    let typed = insist(sys_read_console_within(&mut key, ONE_SECOND_US));
    if typed == 1 {
        let character = scancode_to_ascii(key[0]);
        arch_write(b"protofire: shell read console byte ");
        write_hex(key[0]);
        arch_write(b", character '");
        if character == 0 {
            arch_write(b"?");
        } else {
            let byte = [character];
            insist(sys_write_console(&byte));
        }
        arch_write(b"'\n");
    } else {
        arch_write(b"protofire: shell read console answered nothing\n");
    }

    // What this program was started with, when it was started with anything.
    // The pair is the argument machinery's whole evidence from ring 3:
    // `ArgCount` is one because a spawner passed a string, and `ArgValue` gives
    // the string back.  A program started with nothing prints nothing here,
    // which is what makes the two spawns in `init` distinguishable in one log.
    if insist(sys_arg_count()) > 0 {
        let mut argument = [0u8; 64];
        let written = insist(sys_arg_value(&mut argument));
        arch_write(b"protofire: shell was started with '");
        arch_write(&argument[..written.min(argument.len())]);
        arch_write(b"'\n");
    }

    // The commands, run from the one key read above.
    //
    // The loop is the shell's real body and the key above is its first
    // keystroke: `run_commands` takes that byte as the start of a line and then
    // keeps reading, so this program does what a shell does rather than reading
    // one byte and exiting.  On a machine with no keyboard the reads return
    // zero at once (the kernel says so rather than parking), the line never
    // ends, and the loop exits without running anything: a shell on a
    // console-less machine prints its prompt and stops, which is the honest
    // behaviour rather than a hang.
    run_commands(if typed == 1 { Some(key[0]) } else { None });

    sys_exit(read)
}

/// The resident shell's loop: read the serial line, run what it names.
///
/// A terminal's bytes are characters, and the kernel does not translate them.
/// This loop hands them to [`crate::terminal`], which echoes, edits and walks
/// the history; a byte the terminal module cannot show never reaches `line`.
///
/// The loop ends when the reader answers nothing, which is a machine with no
/// terminal rather than a person who typed nothing: a person's silence is a
/// park inside `ReadSerial`, not a zero.
#[cfg(target_os = "none")]
fn run_serial_shell() {
    // The boot's own exercise finishes on other CPUs a moment after this
    // program is exec'd, and its last two lines (`program ended`, `released`)
    // would otherwise land on the prompt.  One short sleep moves them above
    // the erase; polling the process list for them was measured to cost three
    // hundred `listed` lines and three seconds, which is a worse silence.
    insist(sys_sleep(200_000));
    // The line the gate waits for and a person reads.  There is no screen
    // erase: the console is also mirrored into the framebuffer, whose text
    // grid does not parse an escape sequence and panicked once the clear's
    // four bytes pushed it past its last cell.  A person scrolls their own
    // terminal; `just boot-<m>` is the log without a prompt.
    arch_write(b"protofire: interactive shell ready\n");
    let mut line = [0u8; LINE_BYTES];
    let mut history = crate::history::History::new();
    loop {
        if crate::language::block_open() {
            arch_write(b"> ");
        } else {
            arch_write(crate::terminal::PROMPT);
        }
        let mut byte = [0u8; 1];
        let length = crate::terminal::read_line(
            &mut line,
            &mut history,
            || {
                let read = sys_read_serial(&mut byte);
                if user_abi::is_error(read) || read == 0 {
                    None
                } else {
                    Some(byte[0])
                }
            },
            arch_write,
        );
        let Some(length) = length else {
            return;
        };
        // An empty line, including the one Ctrl-C leaves, prints a fresh
        // prompt and runs nothing; inside a continuation it abandons the
        // block rather than running half of it.
        if length == 0 {
            crate::language::block_clear();
            continue;
        }
        history.remember(&line[..length]);
        crate::language::block_append(&line[..length]);
        if crate::language::needs_continuation(crate::language::block_bytes()) {
            continue;
        }
        let status = run_line(crate::language::block_bytes(), &mut history);
        crate::language::state().last_status = status;
        crate::language::block_clear();
    }
}

/// What the shell prints when it is ready for a line.
///
/// The console's output is the kernel's own log, so the prompt is a line of
/// its own and not a prefix on one: a prompt printed without its newline would
/// be glued to whatever the kernel printed next, and a log that read
/// `$ protofire: console parked a reader on its key` would be two facts
/// sharing a line.  Ending it is what keeps every other line in the log
/// whole, which matters more here than looking like a terminal.
#[cfg(target_os = "none")]
const PROMPT: &[u8] = b"$ \n";

/// Read lines and run them, starting from a byte already read.
///
/// The first byte comes from the caller because `_start` had to read one anyway
/// to prove the console reaches ring 3; passing it in is what keeps that
/// evidence and the shell's own first keystroke from being two reads of one
/// key.
#[cfg(target_os = "none")]
fn run_commands(first: Option<u8>) {
    let mut line = [0u8; LINE_BYTES];
    let mut filled = 0usize;
    let mut pending = first;
    let mut shifted = false;
    // Ctrl is the second modifier this shell tracks, and the one chord it
    // speaks is the kill: Ctrl and `u` together forget the line, the way a
    // shell that cannot redraw a cursor still has to be able to start over.
    let mut controlled = false;
    // The lines this shell has run, and the walk `up` and `down` make in them.
    let mut history = crate::history::History::new();
    // The prompt is a per-line fact and this is its flag: printed before the
    // first line and again after every submit, and never twice inside one.
    let mut prompted = false;

    loop {
        if !prompted {
            arch_write(PROMPT);
            prompted = true;
        }
        // Take the pending byte if there is one, otherwise park for the next.
        let byte = match pending.take() {
            Some(byte) => byte,
            None => {
                let mut one = [0u8; 1];
                // A console read that answers an error is a console this shell
                // cannot read, which ends the session cleanly rather than with
                // `insist`'s 200: the spawned shell's status is the greeting's
                // length, and 200 failed init's check.
                let read = sys_read_console_within(&mut one, IDLE_US);
                if user_abi::is_error(read) || read == 0 {
                    // The spawned shell has a one-second budget: a boot whose
                    // reader has no key left returns here rather than waiting
                    // for ever, which is what makes two shells on one keyboard
                    // safe.  The resident shell never reaches this function;
                    // its reader is the serial line's and its loop is
                    // `run_serial_shell`.
                    return;
                }
                one[0]
            }
        };

        // Shift is a key like any other here and its own state, which is what
        // makes the shifted characters reachable: the table below answers the
        // unshifted character for a key, and this one bit decides whether the
        // answer is that or its shift pair.  `0x2A` and `0x36` are the left and
        // right shift make codes and their break codes clear it, so a key that
        // goes down and never comes up (a machine losing a report) cannot leave
        // the shell stuck in shift.
        // The arrows are make codes with no character, and they are
        // intercepted before the table for the same reason the modifiers are:
        // no command wants their bytes.  `0x48` is up and `0x50` is down, the
        // make codes the HID mapping hands over without the E0 prefix a real
        // PS/2 keyboard would carry.
        if byte == 0x48 {
            filled = history.older(&mut line);
            continue;
        }
        if byte == 0x50 {
            filled = history.newer(&mut line);
            continue;
        }
        if byte == 0x1D {
            controlled = true;
            continue;
        }
        if byte == 0x9D {
            controlled = false;
            continue;
        }
        if byte == 0x2A || byte == 0x36 {
            shifted = true;
            continue;
        }
        if byte == 0xAA || byte == 0xB6 {
            shifted = false;
            continue;
        }
        let plain = scancode_to_ascii(byte);
        let character = if shifted { shift_of(plain) } else { plain };
        match character {
            // Enter runs the line, which is the whole of the editing model this
            // shell has: no history, no arrows, no cursor movement.
            b'\n' => {
                // The line is submitted, so it is history's: recorded before
                // it runs, because a command that exits (`exit`) never comes
                // back to record it.
                history.remember(&line[..filled]);
                run_line(&line[..filled], &mut history);
                filled = 0;
                // The line is over, so the next one gets its own prompt: the
                // flag, and not a write here, because the write happens at the
                // top of the loop where a fresh line begins.
                prompted = false;
            }
            // Backspace removes the last byte the program put in, which is the
            // program's buffer and not the driver's queue: the kernel's byte
            // for backspace and the one for `Delete` are different keys.
            0x08 => {
                filled = filled.saturating_sub(1);
            }
            // A key with no character, which is every break code and every key
            // the table above does not name.
            0 => {}
            _ => {
                if controlled {
                    // The one chord: Ctrl with `u` forgets the line.  Every
                    // other key under Ctrl is ignored, because a control
                    // character this shell has no meaning for is a byte its
                    // commands would not read back.
                    if character == b'u' {
                        filled = 0;
                    }
                } else if filled < LINE_BYTES {
                    line[filled] = character;
                    filled += 1;
                }
            }
        }
    }
}

/// Split a statement range out of the block it was measured against.
#[cfg(target_os = "none")]
fn statement<'a>(block: &'a [u8], ranges: &[(u16, u16)], index: usize) -> &'a [u8] {
    let (start, end) = ranges[index];
    &block[start as usize..end as usize]
}

/// Take the statement's keyword, advancing past it, or say what was missing.
#[cfg(target_os = "none")]
fn take_keyword<'a>(
    block: &'a [u8],
    ranges: &[(u16, u16)],
    limit: usize,
    index: &mut usize,
    expected: &str,
) -> Option<&'a [u8]> {
    if *index >= limit {
        arch_write(b"shell: expected ");
        arch_write(expected.as_bytes());
        arch_write(b"\n");
        return None;
    }
    let current = statement(block, ranges, *index);
    match crate::language::keyword(current) {
        Some((word, rest)) if word == expected => {
            *index += 1;
            Some(rest)
        }
        _ => {
            arch_write(b"shell: expected ");
            arch_write(expected.as_bytes());
            arch_write(b"\n");
            None
        }
    }
}

/// Find the next stop keyword at nesting depth zero.
#[cfg(target_os = "none")]
fn find_stop(
    block: &[u8],
    ranges: &[(u16, u16)],
    from: usize,
    limit: usize,
    stops: &[&str],
) -> usize {
    let mut depth = 0usize;
    let mut at = from;
    while at < limit {
        if let Some((keyword, _)) = crate::language::keyword(statement(block, ranges, at)) {
            if depth == 0 && stops.contains(&keyword) {
                return at;
            }
            match keyword {
                "if" | "for" | "while" | "until" => depth += 1,
                "fi" | "done" => depth = depth.saturating_sub(1),
                _ => {}
            }
        }
        at += 1;
    }
    limit
}

/// Run one block of statements, including any control-flow constructs.
#[cfg(target_os = "none")]
pub(crate) fn run_line(line: &[u8], history: &mut crate::history::History) -> bool {
    let mut ranges = [(0u16, 0u16); crate::language::MAX_STATEMENTS];
    let count = crate::language::split_statements(line, &mut ranges);
    let mut index = 0usize;
    eval_range(line, &ranges[..count], &mut index, count, history, 0)
}

/// Execute the statements between `index` and `limit`.
#[cfg(target_os = "none")]
fn eval_range(
    block: &[u8],
    ranges: &[(u16, u16)],
    index: &mut usize,
    limit: usize,
    history: &mut crate::history::History,
    depth: usize,
) -> bool {
    if depth > 8 {
        arch_write(b"shell: blocks nested too deep\n");
        return false;
    }
    let mut status = true;
    while *index < limit {
        let current = statement(block, ranges, *index);
        if let Some((keyword, rest)) = crate::language::keyword(current) {
            status = match keyword {
                "if" => eval_if(block, ranges, index, limit, rest, history, depth),
                "for" => eval_for(block, ranges, index, limit, rest, history, depth),
                "while" => eval_while(block, ranges, index, limit, rest, false, history, depth),
                "until" => eval_while(block, ranges, index, limit, rest, true, history, depth),
                _ => {
                    arch_write(b"shell: unexpected ");
                    arch_write(keyword.as_bytes());
                    arch_write(b"\n");
                    *index += 1;
                    false
                }
            };
        } else {
            *index += 1;
            status = run_simple_line(current, history);
        }
        crate::language::state().last_status = status;
    }
    status
}

/// Execute one `if` / `elif` / `else` / `fi` construct.
#[cfg(target_os = "none")]
fn eval_if(
    block: &[u8],
    ranges: &[(u16, u16)],
    index: &mut usize,
    limit: usize,
    condition: &[u8],
    history: &mut crate::history::History,
    depth: usize,
) -> bool {
    if condition.is_empty() {
        arch_write(b"shell: if needs a condition\n");
        *index += 1;
        return false;
    }
    *index += 1;
    let Some(then_rest) = take_keyword(block, ranges, limit, index, "then") else {
        return false;
    };
    let condition_ok = run_simple_line(condition, history);
    crate::language::state().last_status = condition_ok;
    let mut taken = condition_ok;
    let mut active = condition_ok;
    let mut inline: Option<&[u8]> = if condition_ok { Some(then_rest) } else { None };
    let mut status = true;
    loop {
        let stop = find_stop(block, ranges, *index, limit, &["elif", "else", "fi"]);
        if active {
            if let Some(rest) = inline
                && !rest.is_empty()
            {
                status = run_simple_line(rest, history);
                crate::language::state().last_status = status;
            }
            let mut cursor = *index;
            status = eval_range(block, ranges, &mut cursor, stop, history, depth + 1);
        }
        *index = stop;
        if *index >= limit {
            arch_write(b"shell: if needs fi\n");
            return false;
        }
        let current = statement(block, ranges, *index);
        let Some((keyword, rest)) = crate::language::keyword(current) else {
            arch_write(b"shell: if needs fi\n");
            return false;
        };
        match keyword {
            "elif" => {
                *index += 1;
                let Some(elif_rest) = take_keyword(block, ranges, limit, index, "then") else {
                    return false;
                };
                if !taken {
                    let ok = !rest.is_empty() && run_simple_line(rest, history);
                    crate::language::state().last_status = ok;
                    taken = ok;
                    active = ok;
                    inline = if ok { Some(elif_rest) } else { None };
                } else {
                    active = false;
                    inline = None;
                }
            }
            "else" => {
                *index += 1;
                let stop2 = find_stop(block, ranges, *index, limit, &["fi"]);
                if !taken {
                    if !rest.is_empty() {
                        status = run_simple_line(rest, history);
                        crate::language::state().last_status = status;
                    }
                    let mut cursor = *index;
                    status = eval_range(block, ranges, &mut cursor, stop2, history, depth + 1);
                }
                *index = stop2;
                if *index >= limit
                    || !matches!(
                        crate::language::keyword(statement(block, ranges, *index)),
                        Some(("fi", _))
                    )
                {
                    arch_write(b"shell: if needs fi\n");
                    return false;
                }
                *index += 1;
                return status;
            }
            "fi" => {
                *index += 1;
                return status;
            }
            _ => {
                arch_write(b"shell: if needs fi\n");
                return false;
            }
        }
    }
}

/// Execute one `for <name> in <words>; do ...; done` construct.
#[cfg(target_os = "none")]
fn eval_for(
    block: &[u8],
    ranges: &[(u16, u16)],
    index: &mut usize,
    limit: usize,
    header: &[u8],
    history: &mut crate::history::History,
    depth: usize,
) -> bool {
    *index += 1;
    let mut end = 0usize;
    while end < header.len() && header[end] != b' ' && header[end] != b'\t' {
        end += 1;
    }
    if end == 0 {
        arch_write(b"shell: for needs a name\n");
        return false;
    }
    let name = &header[..end];
    if !crate::language::valid_name(name) {
        arch_write(b"shell: invalid for name\n");
        return false;
    }
    let mut rest = &header[end..];
    while let Some((first, tail)) = rest.split_first() {
        if *first == b' ' || *first == b'\t' {
            rest = tail;
        } else {
            break;
        }
    }
    let mut items = [0u8; 128];
    let mut items_len = 0usize;
    let use_positional;
    if rest.is_empty() {
        use_positional = true;
    } else {
        let mut word_end = 0usize;
        while word_end < rest.len() && rest[word_end] != b' ' && rest[word_end] != b'\t' {
            word_end += 1;
        }
        if &rest[..word_end] != b"in" {
            arch_write(b"shell: for expects in\n");
            return false;
        }
        use_positional = false;
        let mut after = &rest[word_end..];
        while let Some((first, tail)) = after.split_first() {
            if *first == b' ' || *first == b'\t' {
                after = tail;
            } else {
                break;
            }
        }
        match crate::language::state().expand(after, &mut items) {
            Some(length) => items_len = length,
            None => {
                arch_write(b"shell: line too long after expansion\n");
                return false;
            }
        }
    }
    let Some(do_rest) = take_keyword(block, ranges, limit, index, "do") else {
        return false;
    };
    let body_start = *index;
    let stop = find_stop(block, ranges, body_start, limit, &["done"]);
    let mut status = true;
    if use_positional {
        let count = crate::language::state().positional.count();
        for at in 0..count {
            let mut item = [0u8; crate::language::POSITIONAL_BYTES];
            let mut length = 0usize;
            if let Some(value) = crate::language::state().positional.get(at) {
                length = value.len().min(item.len());
                item[..length].copy_from_slice(&value[..length]);
            }
            if !crate::language::state().vars.set(name, &item[..length]) {
                arch_write(b"shell: cannot set variable\n");
                status = false;
                break;
            }
            status = run_for_body(block, ranges, body_start, stop, do_rest, history, depth);
            crate::language::state().last_status = status;
        }
    } else {
        let mut at = 0usize;
        while at < items_len {
            while at < items_len && (items[at] == b' ' || items[at] == b'\t') {
                at += 1;
            }
            if at >= items_len {
                break;
            }
            let start = at;
            while at < items_len && items[at] != b' ' && items[at] != b'\t' {
                at += 1;
            }
            let item = &items[start..at];
            if !crate::language::state().vars.set(name, item) {
                arch_write(b"shell: cannot set variable\n");
                status = false;
                break;
            }
            status = run_for_body(block, ranges, body_start, stop, do_rest, history, depth);
            crate::language::state().last_status = status;
        }
    }
    *index = stop;
    if *index >= limit
        || !matches!(
            crate::language::keyword(statement(block, ranges, *index)),
            Some(("done", _))
        )
    {
        arch_write(b"shell: for needs done\n");
        return false;
    }
    *index += 1;
    status
}

/// Run a `for` body once, including any inline `do` command.
#[cfg(target_os = "none")]
fn run_for_body(
    block: &[u8],
    ranges: &[(u16, u16)],
    body_start: usize,
    body_end: usize,
    do_rest: &[u8],
    history: &mut crate::history::History,
    depth: usize,
) -> bool {
    let mut status = true;
    if !do_rest.is_empty() {
        status = run_simple_line(do_rest, history);
        crate::language::state().last_status = status;
    }
    let mut cursor = body_start;
    let body_status = eval_range(block, ranges, &mut cursor, body_end, history, depth + 1);
    if body_start < body_end {
        body_status
    } else {
        status
    }
}

/// Execute one `while` or `until` loop.
#[cfg(target_os = "none")]
#[allow(clippy::too_many_arguments)]
fn eval_while(
    block: &[u8],
    ranges: &[(u16, u16)],
    index: &mut usize,
    limit: usize,
    condition: &[u8],
    until: bool,
    history: &mut crate::history::History,
    depth: usize,
) -> bool {
    if condition.is_empty() {
        arch_write(b"shell: loop needs a condition\n");
        *index += 1;
        return false;
    }
    *index += 1;
    let Some(do_rest) = take_keyword(block, ranges, limit, index, "do") else {
        return false;
    };
    let body_start = *index;
    let stop = find_stop(block, ranges, body_start, limit, &["done"]);
    let mut status = true;
    let mut rounds = 0usize;
    loop {
        let ok = run_simple_line(condition, history);
        crate::language::state().last_status = ok;
        let go = if until { !ok } else { ok };
        if !go {
            break;
        }
        rounds += 1;
        if rounds > 512 {
            arch_write(b"shell: loop limit reached\n");
            status = false;
            break;
        }
        if !do_rest.is_empty() {
            status = run_simple_line(do_rest, history);
            crate::language::state().last_status = status;
        }
        let mut cursor = body_start;
        let body_status = eval_range(block, ranges, &mut cursor, stop, history, depth + 1);
        if body_start < stop {
            status = body_status;
        }
    }
    *index = stop;
    if *index >= limit
        || !matches!(
            crate::language::keyword(statement(block, ranges, *index)),
            Some(("done", _))
        )
    {
        arch_write(b"shell: loop needs done\n");
        return false;
    }
    *index += 1;
    status
}

/// Run every command a line carries, in order, applying `;`, `&&` and `||`.
///
/// The line is split at its unquoted separators before any command parses it:
/// a `;` runs both sides, a `&&` runs its right only after a success, and a
/// `||` only after a failure.  A single `|` is a pipe, not a separator, and a
/// `||` is consumed as one two-byte operator before the pipe scanner sees it.
#[cfg(target_os = "none")]
fn run_simple_line(line: &[u8], history: &mut crate::history::History) -> bool {
    let mut at = 0usize;
    let mut status = true;
    let mut gate = 0u8;
    loop {
        let (end, separator, skip) = next_separator(&line[at..]);
        let segment = &line[at..at + end];
        let runs = match gate {
            1 => status,
            2 => !status,
            _ => true,
        };
        if !segment.is_empty() && runs {
            status = run_segment(segment, history);
            crate::language::state().last_status = status;
        }
        let Some(separator) = separator else {
            return status;
        };
        gate = separator;
        at += end + skip;
        if at >= line.len() {
            return status;
        }
    }
}

/// Where the next top-level `;`, `&&` or `||` sits, and which it is.
///
/// Answers `(end, gate, skip)`: the segment before it, the gate the next
/// segment runs under (1 success, 2 failure, 0 always), and how many bytes to
/// pass the separator.  A `|` that is not doubled and every operator a quote
/// hides are characters, which is why the scan follows quoted runs whole.
#[cfg(target_os = "none")]
fn next_separator(line: &[u8]) -> (usize, Option<u8>, usize) {
    let mut at = 0usize;
    while at < line.len() {
        if line[at] == b'"' {
            at += 1;
            while at < line.len() && line[at] != b'"' {
                at += 1;
            }
            at += 1;
            continue;
        }
        if line[at] == b';' {
            return (at, Some(0), 1);
        }
        if line[at] == b'&' && at + 1 < line.len() && line[at + 1] == b'&' {
            return (at, Some(1), 2);
        }
        if line[at] == b'|' && at + 1 < line.len() && line[at + 1] == b'|' {
            return (at, Some(2), 2);
        }
        at += 1;
    }
    (line.len(), None, line.len())
}

/// One word of a directory entry record, little-endian.
#[cfg(target_os = "none")]
fn entry_word(entry: &[u8], index: usize) -> usize {
    let at = index * 8;
    if at + 8 > entry.len() {
        return 0;
    }
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&entry[at..at + 8]);
    usize::from_le_bytes(bytes)
}

/// Append bytes to an output buffer, refusing to overflow.
#[cfg(target_os = "none")]
fn append_bytes(out: &mut [u8], written: &mut usize, bytes: &[u8]) -> Option<()> {
    if *written + bytes.len() > out.len() {
        return None;
    }
    out[*written..*written + bytes.len()].copy_from_slice(bytes);
    *written += bytes.len();
    Some(())
}

/// Append one word, expanding a glob against the directory it names.
///
/// A word with no match is copied unchanged, the shell's rule for a pattern
/// that named nothing: `ls *.nope` names the pattern rather than running `ls`
/// with no argument.  The directory is the part before the last `/`, or the
/// current one when there is none.
#[cfg(target_os = "none")]
fn append_globbed(word: &[u8], out: &mut [u8], written: &mut usize) -> Option<()> {
    let (prefix, pattern) = match word.iter().rposition(|byte| *byte == b'/') {
        Some(index) => (&word[..=index], &word[index + 1..]),
        None => (&word[..0], word),
    };
    let dir_bytes: &[u8] = if prefix.is_empty() {
        b"."
    } else if prefix == b"/" {
        b"/"
    } else {
        &prefix[..prefix.len() - 1]
    };
    if dir_bytes.len() >= PATH_BYTES {
        return append_bytes(out, written, word);
    }
    let mut dir = [0u8; PATH_BYTES];
    dir[..dir_bytes.len()].copy_from_slice(dir_bytes);
    dir[dir_bytes.len()] = 0;
    let mut entry = [0u8; 64];
    let mut index = 0usize;
    let mut matched = false;
    let saved = *written;
    loop {
        let answer = sys_read_dir(dir.as_ptr() as usize, index, &mut entry);
        if user_abi::is_error(answer) || answer == 0 {
            break;
        }
        let offset = entry_word(&entry, 2);
        let length = entry_word(&entry, 3);
        if offset + length > answer {
            break;
        }
        let name = &entry[offset..offset + length];
        if crate::glob::matches(pattern, name) {
            if matched {
                append_bytes(out, written, b" ")?;
            }
            append_bytes(out, written, prefix)?;
            append_bytes(out, written, name)?;
            matched = true;
        }
        index += 1;
    }
    if !matched {
        *written = saved;
        append_bytes(out, written, word)?;
    }
    Some(())
}

/// Expand unquoted glob words of a line into names from their directories.
#[cfg(target_os = "none")]
fn glob_expand(line: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut written = 0usize;
    let mut at = 0usize;
    let mut quoted = false;
    while at < line.len() {
        let byte = line[at];
        if byte == b'"' {
            quoted = !quoted;
            append_bytes(out, &mut written, &line[at..at + 1])?;
            at += 1;
            continue;
        }
        if !quoted && matches!(byte, b' ' | b'\t' | b';' | b'&' | b'|' | b'<' | b'>') {
            append_bytes(out, &mut written, &line[at..at + 1])?;
            at += 1;
            continue;
        }
        let start = at;
        let mut word_quoted = false;
        while at < line.len() {
            let current = line[at];
            if current == b'"' {
                word_quoted = true;
                quoted = !quoted;
                at += 1;
                continue;
            }
            if !quoted && matches!(current, b' ' | b'\t' | b';' | b'&' | b'|' | b'<' | b'>') {
                break;
            }
            at += 1;
        }
        let word = &line[start..at];
        if word_quoted || !crate::glob::has_glob(word) {
            append_bytes(out, &mut written, word)?;
        } else {
            append_globbed(word, out, &mut written)?;
        }
    }
    Some(written)
}

/// Run one command line: a pipe, or one command with its redirections.
///
/// The parse names the command segment, which the tokenizer then splits into
/// words; the two buffers are one line's and reused, because a `no_std`
/// program has no allocator.  The redirections are opened before the command
/// runs, so a path the filesystem refuses is a line that runs nothing.
#[cfg(target_os = "none")]
fn run_segment(line: &[u8], history: &mut crate::history::History) -> bool {
    if line.is_empty() {
        return true;
    }
    let mut aliased = [0u8; 128];
    let mut expanded = [0u8; 128];
    let source = match crate::language::state().alias_expand(line, &mut aliased) {
        Some(length) => &aliased[..length],
        None => line,
    };
    let line = match crate::language::state().expand(source, &mut expanded) {
        Some(length) => &expanded[..length],
        None => {
            arch_write(b"shell: line too long after expansion\n");
            return false;
        }
    };
    if line.is_empty() {
        return true;
    }
    let line = match glob_expand(line, &mut aliased) {
        Some(length) => &aliased[..length],
        None => {
            arch_write(b"shell: line too long after glob\n");
            return false;
        }
    };
    if line.is_empty() {
        return true;
    }
    if let Ok(Some((left_line, right_line))) = crate::line::split_pipe(line) {
        return run_pipe(left_line, right_line, history);
    } else if let Err(error) = crate::line::split_pipe(line) {
        arch_write(error.message());
        arch_write(b"\n");
        return false;
    }

    let mut words = [0u8; crate::line::WORDS_BYTES];
    let mut path = [0u8; PATH_BYTES];
    let parsed = match crate::line::parse(line, &mut words, &mut path) {
        Ok(parsed) => parsed,
        Err(error) => {
            arch_write(error.message());
            arch_write(b"\n");
            return false;
        }
    };
    let (spans, argc) = match crate::line::tokenize(&line[..parsed.command_end], &mut words) {
        Ok(answer) => answer,
        Err(error) => {
            arch_write(error.message());
            arch_write(b"\n");
            return false;
        }
    };
    let mut argv: [&[u8]; crate::line::MAX_ARGV] = [&[]; crate::line::MAX_ARGV];
    for index in 0..argc {
        argv[index] = &words[spans[index].clone()];
    }

    let opened = if parsed.output.is_empty() {
        SINK_CONSOLE
    } else {
        match open_for_write(&path[parsed.output.clone()], parsed.appending) {
            Some(descriptor) => descriptor,
            None => {
                arch_write(b"shell: cannot write ");
                arch_write(&path[parsed.output]);
                arch_write(b"\n");
                return false;
            }
        }
    };
    let mut input = NO_INPUT;
    let mut refused = false;
    if !parsed.input.is_empty() {
        let mut name = [0u8; PATH_BYTES];
        let input_path = &path[parsed.input.clone()];
        if input_path.len() >= name.len() {
            refused = true;
        } else {
            name[..input_path.len()].copy_from_slice(input_path);
            let descriptor = sys_open(name.as_ptr() as usize, OPEN_READ);
            if user_abi::is_error(descriptor) {
                refused = true;
            } else {
                input = descriptor;
            }
        }
        if refused {
            arch_write(b"shell: cannot read ");
            arch_write(&path[parsed.input]);
            arch_write(b"\n");
            SINK.store(SINK_CONSOLE, core::sync::atomic::Ordering::Release);
            if opened != SINK_CONSOLE {
                insist(sys_close(opened));
            }
            return false;
        }
    }

    SINK.store(opened, core::sync::atomic::Ordering::Release);
    let worked = commands::dispatch(&argv[..argc], input, history);
    SINK.store(SINK_CONSOLE, core::sync::atomic::Ordering::Release);
    if opened != SINK_CONSOLE {
        insist(sys_close(opened));
    }
    if input != NO_INPUT {
        insist(sys_close(input));
    }
    worked
}

/// Run a line that named a `|`: the left command's output becomes the right
/// command's input.
#[cfg(target_os = "none")]
fn run_pipe(left_line: &[u8], right_line: &[u8], history: &mut crate::history::History) -> bool {
    let mut left_words = [0u8; crate::line::WORDS_BYTES];
    let mut left_path = [0u8; PATH_BYTES];
    let mut right_words = [0u8; crate::line::WORDS_BYTES];
    let mut right_path = [0u8; PATH_BYTES];
    let (left, right) = match (
        crate::line::parse(left_line, &mut left_words, &mut left_path),
        crate::line::parse(right_line, &mut right_words, &mut right_path),
    ) {
        (Ok(left), Ok(right)) => (left, right),
        (Err(error), _) | (_, Err(error)) => {
            arch_write(error.message());
            arch_write(b"\n");
            return false;
        }
    };
    if !left.output.is_empty()
        || !left.input.is_empty()
        || !right.output.is_empty()
        || !right.input.is_empty()
    {
        arch_write(b"shell: a pipe carries a command, and a redirection names another\n");
        return false;
    }
    let (left_spans, left_argc) =
        match crate::line::tokenize(&left_line[..left.command_end], &mut left_words) {
            Ok(answer) => answer,
            Err(error) => {
                arch_write(error.message());
                arch_write(b"\n");
                return false;
            }
        };
    let (right_spans, right_argc) =
        match crate::line::tokenize(&right_line[..right.command_end], &mut right_words) {
            Ok(answer) => answer,
            Err(error) => {
                arch_write(error.message());
                arch_write(b"\n");
                return false;
            }
        };
    let mut left_argv: [&[u8]; crate::line::MAX_ARGV] = [&[]; crate::line::MAX_ARGV];
    let mut right_argv: [&[u8]; crate::line::MAX_ARGV] = [&[]; crate::line::MAX_ARGV];
    for index in 0..left_argc {
        left_argv[index] = &left_words[left_spans[index].clone()];
    }
    for index in 0..right_argc {
        right_argv[index] = &right_words[right_spans[index].clone()];
    }

    let both = insist(sys_pipe());
    let read_end = both & 0xFFFF;
    let write_end = both >> 16;

    SINK.store(write_end, core::sync::atomic::Ordering::Release);
    commands::dispatch(&left_argv[..left_argc], NO_INPUT, history);
    SINK.store(SINK_CONSOLE, core::sync::atomic::Ordering::Release);
    insist(sys_close(write_end));

    let worked = commands::dispatch(&right_argv[..right_argc], read_end, history);
    insist(sys_close(read_end));
    worked
}

/// Open a path for a redirection, answering the descriptor.
#[cfg(target_os = "none")]
fn open_for_write(path: &[u8], append: bool) -> Option<usize> {
    let mut name = [0u8; PATH_BYTES];
    if path.len() >= name.len() {
        return None;
    }
    name[..path.len()].copy_from_slice(path);
    name[path.len()] = 0;
    let descriptor = sys_open(name.as_ptr() as usize, OPEN_WRITE_CREATE);
    if user_abi::is_error(descriptor) {
        return None;
    }
    if append {
        // `>>` appends: the descriptor opens at zero and the position has to
        // move to the end before the first write, or the append writes over
        // the start of the file (measured: four echoes left one line).
        if user_abi::is_error(sys_seek(descriptor, 0, SEEK_END)) {
            insist(sys_close(descriptor));
            return None;
        }
    } else {
        let _ = sys_set_length(descriptor, 0);
    }
    Some(descriptor)
}

/// PS/2 Set 1 make codes to the character they type, for the keys this shell
/// speaks.
///
/// The layout is the program's, which is the whole point of the kernel handing
/// over a scancode: a different table here is a different keyboard, and a
/// program that wanted a national layout would carry that table instead.  A
/// break code (bit 7 set) is a key going up and types nothing.
///
/// `0` is "no character", which callers report rather than printing a NUL.
#[cfg(target_os = "none")]
fn scancode_to_ascii(scancode: u8) -> u8 {
    if scancode & 0x80 != 0 {
        return 0;
    }
    match scancode {
        0x1E => b'a',
        0x30 => b'b',
        0x2E => b'c',
        0x20 => b'd',
        0x12 => b'e',
        0x21 => b'f',
        0x22 => b'g',
        0x23 => b'h',
        0x17 => b'i',
        0x24 => b'j',
        0x25 => b'k',
        0x26 => b'l',
        0x32 => b'm',
        0x31 => b'n',
        0x18 => b'o',
        0x19 => b'p',
        0x10 => b'q',
        0x13 => b'r',
        0x1F => b's',
        0x14 => b't',
        0x16 => b'u',
        0x2F => b'v',
        0x11 => b'w',
        0x2D => b'x',
        0x15 => b'y',
        0x2C => b'z',
        0x39 => b' ',
        0x1C => b'\n',
        // The punctuation a path and a redirection need, in PS/2 Set 1's make
        // codes.  Without these a path could not be typed at all, which is what
        // made the first version's `ls /tmp` a line the shell could not
        // receive.
        0x0B => b'0',
        0x02 => b'1',
        0x03 => b'2',
        0x04 => b'3',
        0x05 => b'4',
        0x06 => b'5',
        0x07 => b'6',
        0x08 => b'7',
        0x09 => b'8',
        0x0A => b'9',
        0x0C => b'-',
        0x0D => b'=',
        0x1A => b'[',
        0x1B => b']',
        0x2B => b'\\',
        0x27 => b';',
        0x28 => b'\'',
        0x29 => b'`',
        0x33 => b',',
        0x34 => b'.',
        0x35 => b'/',
        _ => 0,
    }
}

/// The shifted character for one the unshifted table answers.
///
/// Only the pairs a US layout has, and only where the pair is a character the
/// shell uses: a redirection needs `>`, and a path needs none of the shifted
/// punctuation.  A key whose shift is not here answers itself, so a program
/// that held shift by accident types what it meant rather than nothing.
#[cfg(target_os = "none")]
fn shift_of(plain: u8) -> u8 {
    match plain {
        b'1' => b'!',
        b'2' => b'@',
        b'3' => b'#',
        b'4' => b'$',
        b'5' => b'%',
        b'6' => b'^',
        b'7' => b'&',
        b'8' => b'*',
        b'9' => b'(',
        b'0' => b')',
        b'-' => b'_',
        b'=' => b'+',
        b'[' => b'{',
        b']' => b'}',
        b'\\' => b'|',
        b';' => b':',
        b'\'' => b'"',
        b',' => b'<',
        b'.' => b'>',
        b'/' => b'?',
        b'`' => b'~',
        other => other.to_ascii_uppercase(),
    }
}

/// A program's line to the kernel's own log, through `WriteDebug`.
#[cfg(target_os = "none")]
pub(crate) fn arch_write(bytes: &[u8]) {
    write_to(SINK.load(core::sync::atomic::Ordering::Acquire), bytes);
}

/// Write to one target: the kernel's log, or a descriptor `>` opened.
///
/// A redirection is a descriptor and nothing more, which is what makes it the
/// same bytes on the same call: a shell that had a second printing routine for
/// files would be a second thing to keep in step with the first, and the
/// interesting question a redirection asks (`does `Write` reach a file anyone
/// can read back`) would be answered by the wrong code.
#[cfg(target_os = "none")]
fn write_to(target: usize, bytes: &[u8]) {
    if target == SINK_CONSOLE {
        // The terminal's bytes, not the log's line: `WriteDebug` holds a line
        // in the per-CPU buffer until its newline, and a prompt and an echo
        // have none, so they would arrive with the Enter that ended the line.
        let _ = sys_write_console(bytes);
    } else {
        let _ = sys_write(target, bytes);
    }
}

/// Where output goes: the console, or a descriptor a redirection opened.
///
/// A `static` because the run loop is one program's and a target that travelled
/// through every call would be the same value passed a dozen times.  `0` is the
/// console and every descriptor the kernel hands out is at least 3, so the two
/// cannot be confused.
#[cfg(target_os = "none")]
static SINK: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// The console's number in [`SINK`].
#[cfg(target_os = "none")]
const SINK_CONSOLE: usize = 0;

/// What [`SINK_NO_INPUT`] means: the line named no `<`, so a command that reads
/// has nowhere to read from but a file it names.
#[cfg(target_os = "none")]
const NO_INPUT: usize = 0;

/// One byte as two lowercase hex digits, into the log.
#[cfg(target_os = "none")]
fn write_hex(value: u8) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let pair = [
        DIGITS[(value >> 4) as usize],
        DIGITS[(value & 0xF) as usize],
    ];
    let _ = sys_write_console(&pair);
}

/// Whether the handler has run: the spin above waits for exactly this.
#[cfg(target_os = "none")]
static DELIVERED: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// The signal handler, in the contract the kernel delivers under: the
/// signal in the answer register, the sender and its payload beside it, and
/// the interrupted resume as the fourth word.
///
/// The checks are the program's own reading of who spoke and why, a record
/// that disagrees is a delivery this process refuses to count, and the way
/// out is the same `ReturnFromException` the fault handler exits through:
/// the interrupted flow resumes at the address the kernel supplied, reading
/// zero as the answer.  Control does not come back here.
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
extern "C" fn signal_handler(signal: usize, sender: usize, payload: usize, resume: usize) -> ! {
    if signal == SIGUSR1 && payload == 0x4944 {
        DELIVERED.store(1, core::sync::atomic::Ordering::Release);
    }
    let _ = sender;
    sys_sigreturn(resume);
    loop {
        core::hint::spin_loop();
    }
}
