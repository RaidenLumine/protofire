//! apps/shell/src/terminal.rs
//!
//! A line, read from the bytes a terminal sent.
//!
//! ## Why this is a program's module
//!
//! `ReadSerial` hands a program the terminal's characters and says nothing
//! about what they mean: the kernel does not translate, because a layout and
//! an editing model are the program's decisions, the same rule `ReadConsole`
//! states for scancodes.  So the echo, the backspace, the kill and the history
//! walk live here, where a host test can drive them without a UART.
//!
//! ## What the terminal looks like
//!
//! The prompt is `$ ` with no newline, unlike the spawned shell's `$ \n`: a
//! terminal prompt is where the person types, and a line of the kernel's log
//! is not.  A submitted line ends with `\r\n` because the serial writer turns
//! `\n` into `\r\n` itself, and echoing a bare `\n` here would show two.
//!
//! ## What editing is
//!
//! Append, backspace and the kill, with `up` and `down` walking the history
//! the shell already keeps.  There is no cursor and no insert: a character
//! placed mid-line would have to redraw the rest of it, and this terminal's
//! only redraw is the erase the history walk makes.

use crate::history::History;

/// What the terminal shows before a line.
pub const PROMPT: &[u8] = b"$ ";

/// Read one line, echoing what the person types.
///
/// `read` returns the next byte, or `None` when the session is over (the
/// kernel's answer to a machine with no terminal).  `write` emits the echo.
/// The answer is the line's length in `line`; `line` is not cleared, because
/// the bytes past the length are the previous line's and nothing reads them.
pub fn read_line(
    line: &mut [u8],
    history: &mut History,
    mut read: impl FnMut() -> Option<u8>,
    mut write: impl FnMut(&[u8]),
) -> Option<usize> {
    let mut filled = 0usize;
    // 0 is not in an escape, 1 saw `ESC`, 2 saw `ESC [`.
    let mut escape = 0u8;
    loop {
        let byte = read()?;
        if escape == 1 {
            escape = if byte == b'[' { 2 } else { 0 };
            continue;
        }
        if escape == 2 {
            escape = 0;
            match byte {
                // `A` is up, `B` is down.  The other finals are keys this
                // terminal has no meaning for, and consuming them is what
                // keeps their bytes out of the line.
                b'A' => recall(history, line, &mut filled, true, &mut write),
                b'B' => recall(history, line, &mut filled, false, &mut write),
                _ => {}
            }
            continue;
        }
        match byte {
            b'\r' | b'\n' => {
                // The serial writer expands a newline, so the submit ends the
                // line rather than writing the two bytes itself.
                write(b"\n");
                return Some(filled);
            }
            0x7F | 0x08 => {
                if filled > 0 {
                    filled -= 1;
                    write(b"\x08 \x08");
                }
            }
            0x15 => {
                while filled > 0 {
                    filled -= 1;
                    write(b"\x08 \x08");
                }
            }
            0x03 => {
                // Ctrl-C forgets the line, the way a terminal does, and the
                // caller shows a fresh prompt for the empty line that follows.
                write(b"^C\n");
                return Some(0);
            }
            0x1B => escape = 1,
            // Every other control byte is the terminal's or a key this shell
            // has no meaning for.  Dropping it keeps it out of the line.
            0x00..=0x1F => {}
            byte => {
                if filled < line.len() {
                    line[filled] = byte;
                    filled += 1;
                    write(&[byte]);
                }
            }
        }
    }
}

/// Replace the line on screen with the history's, and echo it.
fn recall(
    history: &mut History,
    line: &mut [u8],
    filled: &mut usize,
    older: bool,
    write: &mut impl FnMut(&[u8]),
) {
    for _ in 0..*filled {
        write(b"\x08 \x08");
    }
    let length = if older {
        history.older(line)
    } else {
        history.newer(line)
    };
    *filled = length;
    write(&line[..length]);
}

#[cfg(test)]
mod tests {
    use super::read_line;
    use crate::history::History;
    use crate::history::LINE_BYTES;

    /// Drive the editor over a fixed input and collect its echo.
    fn drive(input: &[u8], history: &mut History) -> (Option<usize>, [u8; LINE_BYTES], Vec<u8>) {
        let mut at = 0usize;
        let mut line = [0u8; LINE_BYTES];
        let mut out = Vec::new();
        let length = read_line(
            &mut line,
            history,
            || {
                let byte = input.get(at).copied();
                at += 1;
                byte
            },
            |bytes| out.extend_from_slice(bytes),
        );
        (length, line, out)
    }

    /// A printable byte is echoed and lands in the line; Enter submits.
    #[test]
    fn a_line_is_echoed_and_submitted() {
        let (length, line, out) = drive(b"hi\r", &mut History::new());
        assert_eq!(length, Some(2));
        assert_eq!(&line[..2], b"hi");
        assert_eq!(out, b"hi\n");
    }

    /// Backspace removes the byte and erases it from the screen in place.
    #[test]
    fn backspace_erases_the_byte_and_the_screen() {
        let (length, line, out) = drive(b"ab\x7fc\r", &mut History::new());
        assert_eq!(length, Some(2));
        assert_eq!(&line[..2], b"ac");
        assert_eq!(out, b"ab\x08 \x08c\n");
    }

    /// Ctrl-U forgets the line and erases every byte it showed.
    #[test]
    fn ctrl_u_forgets_the_line() {
        let (length, _, out) = drive(b"abc\x15\r", &mut History::new());
        assert_eq!(length, Some(0));
        // What is past the length is the previous line's and nothing reads
        // it, so the claim is about the length and not about the buffer.
        assert_eq!(out, b"abc\x08 \x08\x08 \x08\x08 \x08\n");
    }

    /// The escape sequence for `up` is one key, not three characters.
    #[test]
    fn up_recalls_the_previous_line() {
        let mut history = History::new();
        history.remember(b"ls");
        let (length, line, out) = drive(b"\x1b[A\r", &mut history);
        assert_eq!(length, Some(2));
        assert_eq!(&line[..2], b"ls");
        assert_eq!(out, b"ls\n");
    }

    /// Ctrl-C forgets the line and answers zero, which the caller runs as an
    /// empty line so the next prompt appears.
    #[test]
    fn ctrl_c_forgets_the_line() {
        let (length, _, out) = drive(b"ab\x03", &mut History::new());
        assert_eq!(length, Some(0));
        assert_eq!(out, b"ab^C\n");
    }

    /// A reader that answers nothing ends the session rather than spinning.
    #[test]
    fn a_closed_reader_ends_the_line() {
        let (length, _, out) = drive(b"", &mut History::new());
        assert_eq!(length, None);
        assert!(out.is_empty());
    }
}
