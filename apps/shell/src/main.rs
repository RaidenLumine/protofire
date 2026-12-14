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

pub mod history;
pub mod line;
pub mod terminal;

#[cfg(target_os = "none")]
use core::panic::PanicInfo;

#[cfg(target_os = "none")]
use user_abi::OPEN_READ;
#[cfg(target_os = "none")]
use user_abi::OPEN_WRITE_CREATE;
#[cfg(target_os = "none")]
use user_abi::PROCESS_RECORD_SIZE;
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
use user_abi::sys_current_dir;
#[cfg(target_os = "none")]
use user_abi::sys_env_count;
#[cfg(target_os = "none")]
use user_abi::sys_env_value;
#[cfg(target_os = "none")]
use user_abi::sys_exit;
#[cfg(target_os = "none")]
use user_abi::sys_get_ppid;
#[cfg(target_os = "none")]
use user_abi::sys_list_processes;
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
use user_abi::sys_send_signal;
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
use user_abi::sys_write_debug;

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

/// A directory entry's record, which is the ABI's four words plus the name.
#[cfg(target_os = "none")]
const ENTRY_BYTES: usize = 64;

/// One read of a file, in bytes.
#[cfg(target_os = "none")]
const CHUNK_BYTES: usize = 128;

/// What `help` prints.
#[cfg(target_os = "none")]
const HELP_TEXT: &[u8] = b"help           this list\n\
echo <text>    print the text\n\
env            the environment, one record to a line\n\
pwd            the current directory\n\
ls [path]      list a directory\n\
cat <path>     print a file\n\
up or down     the line before, the line after\n\
ctrl-u         forget this line\nexit           leave the shell\n";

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
            insist(sys_write_debug(&byte));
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
    // The kernel execs the image's first program from its first task while
    // the boot's own exercise is still finishing on other CPUs: a pipe, a
    // fault and a reaping that print their own lines.  A person's session
    // starts after those lines, not in the middle of them.  The exercise's
    // three programs are the only processes beside this one, so the process
    // list is what says they are gone; the wait is bounded so a machine that
    // loses one still gets a prompt rather than a blank screen.
    wait_for_the_boot_exercise();
    // The line the gate waits for and a person reads, and then a clean
    // screen: everything above it is the boot's log, and a terminal whose
    // first prompt sits under two hundred lines of pipe and fault reports is
    // a log, which is what `just boot-<m>` is for.  The ready line is written
    // **before** the erase so it is a line of its own in the log; the escape
    // sequence would otherwise be its first bytes and a check that reads from
    // the line's start would not find it.  The log file keeps every line.
    arch_write(b"protofire: interactive shell ready\n");
    arch_write(b"\x1b[2J\x1b[H");
    let mut line = [0u8; LINE_BYTES];
    let mut history = crate::history::History::new();
    loop {
        arch_write(crate::terminal::PROMPT);
        let mut byte = [0u8; 1];
        let length = crate::terminal::read_line(
            &mut line,
            &mut history,
            || {
                let read = insist(sys_read_serial(&mut byte));
                if read == 0 { None } else { Some(byte[0]) }
            },
            arch_write,
        );
        let Some(length) = length else {
            return;
        };
        // An empty line, including the one Ctrl-C leaves, prints a fresh
        // prompt and runs nothing, which is what a terminal has always done.
        if length == 0 {
            continue;
        }
        history.remember(&line[..length]);
        run_line(&line[..length]);
    }
}

/// Wait until the boot's own exercise programs are gone.
///
/// `ListProcesses` is the call that answers it: while the exercise's three
/// programs run, the listing is four records; once they are reaped, this
/// shell is the only one.  A ten-millisecond sleep between asks keeps the
/// bound cheap, and three hundred of them is three seconds, far longer than
/// the exercise takes and short enough that a machine which never settles
/// still reaches a prompt.
#[cfg(target_os = "none")]
fn wait_for_the_boot_exercise() {
    let mut records = [0u8; PROCESS_RECORD_SIZE * 8];
    for _ in 0..300 {
        let count = insist(sys_list_processes(&mut records));
        if count <= 1 {
            return;
        }
        insist(sys_sleep(10_000));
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
                let read = insist(sys_read_console_within(&mut one, IDLE_US));
                if read == 0 {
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
                run_line(&line[..filled]);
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
                if filled > 0 {
                    filled -= 1;
                }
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

/// Split one line into a command and its argument, and run the command.
///
/// The syntax is [`crate::line`]'s and not this function's: the split is a
/// language, the language has tests that run on the host, and this function is
/// what a machine does with what those tests prove.  The two buffers are here
/// because a `no_std` program has no allocator, and one line's lifetime is one
/// iteration of the command loop.
#[cfg(target_os = "none")]
fn run_line(line: &[u8]) {
    if line.is_empty() {
        return;
    }
    // A pipe splits the line in two before anything parses it: each side is its
    // own command line, with one descriptor between them and no redirection of
    // its own, which is a limit the parse refuses rather than guesses around.
    if let Ok(Some((left_line, right_line))) = crate::line::split_pipe(line) {
        run_pipe(left_line, right_line);
        return;
    } else if let Err(error) = crate::line::split_pipe(line) {
        arch_write(error.message());
        arch_write(b"\n");
        return;
    }

    let mut words = [0u8; crate::line::WORDS_BYTES];
    let mut path = [0u8; PATH_BYTES];
    let parsed = match crate::line::parse(line, &mut words, &mut path) {
        Ok(parsed) => parsed,
        Err(error) => {
            arch_write(error.message());
            arch_write(b"\n");
            return;
        }
    };
    let command = &words[parsed.command.clone()];
    let argument = &words[parsed.argument.clone()];

    // The redirections' descriptors are opened before the command runs, so a
    // path the filesystem refuses is a line that runs nothing rather than one
    // that runs and then finds nowhere to write.  The paths are the parser's,
    // already dequoted, which is what makes `> "/tmp/a b"` open the file `a b`.
    let opened = if parsed.output.is_empty() {
        SINK_CONSOLE
    } else {
        match open_for_write(&path[parsed.output.clone()], parsed.appending) {
            Some(descriptor) => descriptor,
            None => {
                arch_write(b"shell: cannot write ");
                arch_write(&path[parsed.output]);
                arch_write(b"\n");
                return;
            }
        }
    };
    // The input is the other half of the same idea: `<` names where a command
    // that reads reads from, and a path the filesystem refuses is a line that
    // runs nothing.  An output already opened is closed on the way out, which
    // is why this branch returns through the same tail.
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
            return;
        }
    }

    SINK.store(opened, core::sync::atomic::Ordering::Release);
    run_command(command, argument, input);

    // The console is where the next line's output goes, and a descriptor the
    // redirections opened is closed here: a shell that left one open would leak
    // one per line, and this program never exits until it is asked to.
    SINK.store(SINK_CONSOLE, core::sync::atomic::Ordering::Release);
    if opened != SINK_CONSOLE {
        insist(sys_close(opened));
    }
    if input != NO_INPUT {
        insist(sys_close(input));
    }
}

/// Run one command, its output already in [`SINK`] and its input already open.
///
/// The dispatch is its own function because a pipe runs it twice: the left
/// command with the pipe's write end as its sink, the right one with the read
/// end as its input.  A command that reads and finds nothing there has the
/// same answer as one whose file was empty, which is the whole of what a pipe
/// changes.
#[cfg(target_os = "none")]
fn run_command(command: &[u8], argument: &[u8], input: usize) {
    if command.is_empty() {
        // A line that named only a redirection has nothing to run, and saying
        // so would be a message with a hole where the command's name belongs.
    } else if command == b"help" {
        arch_write(HELP_TEXT);
    } else if command == b"echo" {
        arch_write(argument);
        arch_write(b"\n");
    } else if command == b"env" {
        // The records the kernel wrote into this program's exec block, one to
        // a line.  A record the call refused to name is a count the answer
        // cannot back, so the walk stops there rather than printing fewer
        // records than the count named.
        let count = insist(sys_env_count());
        // The index is the loop's bound and nothing else: `sys_env_value` walks
        // the records with its own cursor, so the count is what this needs and
        // the value is not read.
        for _index in 0..count {
            let mut record = [0u8; LINE_BYTES];
            let written = insist(sys_env_value(&mut record));
            if written == 0 {
                break;
            }
            arch_write(&record[..written.min(record.len())]);
            arch_write(b"\n");
        }
    } else if command == b"pwd" {
        // The directory `AT_FDCWD` resolves against, which is the task's own
        // and moves with `SetCurrentDir`.
        let mut buffer = [0u8; PATH_BYTES];
        let written = insist(sys_current_dir(&mut buffer));
        if written > 0 {
            arch_write(&buffer[..written.min(buffer.len())]);
            arch_write(b"\n");
        }
    } else if command == b"ls" {
        list_directory(argument);
    } else if command == b"cat" {
        if argument.is_empty() && input != NO_INPUT {
            // No file named, and an input to read: the command's bytes come
            // from where the line pointed, `<` or a pipe, which is the whole
            // of what an input is.  The ending newline is the one `print_file`
            // writes, and for the same reason: an input that does not end in
            // one would glue the next prompt onto its last line.
            copy_input(input);
            arch_write(b"\n");
        } else {
            print_file(argument);
        }
    } else if command == b"exit" {
        sys_exit(0);
    } else {
        arch_write(b"shell: no such command: ");
        arch_write(command);
        arch_write(b"\n");
    }
}

/// Run a line that named a `|`: the left command's output becomes the right
/// command's input, through a pipe the kernel makes.
///
/// The two commands run in this task, one after the other, which is what makes
/// the closing order the whole mechanism: the write end is closed **before**
/// the right command reads, because a reader sees end-of-file only when every
/// writer is gone, and a shell that read first would park on its own pipe for
/// ever.  A left command whose output outgrows the kernel's ring would park
/// with no reader; this shell's commands answer in bytes, not pages, and the
/// limit is the ring's and not this function's.
#[cfg(target_os = "none")]
fn run_pipe(left_line: &[u8], right_line: &[u8]) {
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
            return;
        }
    };
    // A side that named a redirection is a command with somewhere else to
    // write or read, and the pipe would be a second somewhere.  Refused, so a
    // line that meant one thing is never read as two.
    if !left.output.is_empty()
        || !left.input.is_empty()
        || !right.output.is_empty()
        || !right.input.is_empty()
    {
        arch_write(b"shell: a pipe carries a command, and a redirection names another\n");
        return;
    }

    let both = insist(sys_pipe());
    let read_end = both & 0xFFFF;
    let write_end = both >> 16;

    SINK.store(write_end, core::sync::atomic::Ordering::Release);
    run_command(
        &left_words[left.command.clone()],
        &left_words[left.argument.clone()],
        NO_INPUT,
    );
    SINK.store(SINK_CONSOLE, core::sync::atomic::Ordering::Release);
    // The write end goes before the read: this is the order that turns "no
    // bytes yet" into "no bytes ever" once the buffer drains.
    insist(sys_close(write_end));

    run_command(
        &right_words[right.command.clone()],
        &right_words[right.argument.clone()],
        read_end,
    );
    insist(sys_close(read_end));
}

/// Open a path for a redirection, answering the descriptor.
///
/// `>` truncates and `>>` does not, which is the one difference between them:
/// the create flag is the same, and a truncation is `SetLength(0)` on the
/// descriptor it just opened.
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
    if !append {
        let _ = sys_set_length(descriptor, 0);
    }
    Some(descriptor)
}

/// List the entries of a directory, or of the current one when none is named.
#[cfg(target_os = "none")]
fn list_directory(path: &[u8]) {
    // A path the kernel reads is NUL-terminated, and the caller's words are
    // not: the copy is what gives the kernel the terminator without asking the
    // caller to type one.
    let mut name = [0u8; PATH_BYTES];
    let wanted: &[u8] = if path.is_empty() { b"." } else { path };
    if wanted.len() >= name.len() {
        arch_write(b"shell: path too long\n");
        return;
    }
    name[..wanted.len()].copy_from_slice(wanted);
    name[wanted.len()] = 0;

    let mut entry = [0u8; ENTRY_BYTES];
    let mut index = 0usize;
    loop {
        let written = sys_read_dir(name.as_ptr() as usize, index, &mut entry);
        if user_abi::is_error(written) {
            // The end of a listing is `NotFound`, which is the ABI's way of
            // saying "no more entries" and not a failure.  `insist` here read
            // that as one and exited the shell 200 at the end of every `ls`,
            // measured: the prompt never came back and the boot's status line
            // reported `1 -> 200`.
            if user_abi::decode_error(written) == Some(user_abi::Error::NotFound) {
                return;
            }
            arch_write(b"shell: cannot list ");
            arch_write(path);
            arch_write(b"\n");
            return;
        }
        if written == 0 {
            return;
        }
        let (offset, length) = entry_name(&entry);
        if offset + length > written {
            arch_write(b"shell: malformed entry\n");
            return;
        }
        arch_write(&entry[offset..offset + length]);
        arch_write(b"\n");
        index += 1;
    }
}

/// Print a file's bytes, or say why it could not be read.
#[cfg(target_os = "none")]
fn print_file(path: &[u8]) {
    if path.is_empty() {
        arch_write(b"shell: cat needs a file\n");
        return;
    }
    let mut name = [0u8; PATH_BYTES];
    if path.len() >= name.len() {
        arch_write(b"shell: path too long\n");
        return;
    }
    name[..path.len()].copy_from_slice(path);
    name[path.len()] = 0;

    let opened = sys_open(name.as_ptr() as usize, OPEN_READ);
    if user_abi::is_error(opened) {
        arch_write(b"shell: cannot open ");
        arch_write(path);
        arch_write(b"\n");
        return;
    }
    copy_input(opened);
    insist(sys_close(opened));
    arch_write(b"\n");
}

/// Copy an already-opened input to the output, to its end.
///
/// `cat` is the one command that reads, and its bytes come from wherever the
/// line pointed: a named file here, an input redirection's descriptor there.
/// The loop is shared because the two are the same read once the descriptor
/// exists, and a second loop would be a second place for a short read to hide.
#[cfg(target_os = "none")]
fn copy_input(descriptor: usize) {
    let mut chunk = [0u8; CHUNK_BYTES];
    loop {
        let read = insist(sys_read(descriptor, &mut chunk));
        if read == 0 {
            return;
        }
        arch_write(&chunk[..read]);
    }
}

/// The name a directory entry's record names: `(offset, length)` into the
/// buffer.
#[cfg(target_os = "none")]
fn entry_name(entry: &[u8; ENTRY_BYTES]) -> (usize, usize) {
    let mut offset = [0u8; 8];
    let mut length = [0u8; 8];
    offset.copy_from_slice(&entry[16..24]);
    length.copy_from_slice(&entry[24..32]);
    (usize::from_le_bytes(offset), usize::from_le_bytes(length))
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
fn arch_write(bytes: &[u8]) {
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
        let _ = sys_write_debug(bytes);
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
    let _ = sys_write_debug(&pair);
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
