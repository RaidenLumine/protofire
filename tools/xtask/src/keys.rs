//! tools/xtask/src/keys.rs
//!
//! Host keystrokes to QEMU `sendkey` names.
//!
//! The shell's keyboard is a PS/2 device, and the monitor is how this tree
//! types at it.  A person at `xtask shell` types characters; QEMU wants key
//! names.  The mapping lives here so that the bridge itself is a loop over
//! lines and every character decision is a table a host test can read.
//!
//! A character with no name is dropped, not guessed.  Sending a different key
//! would type into the guest, which is worse than a missing character: the
//! shell would run a command nobody asked for.

const LETTERS: [&str; 26] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u", "v", "w", "x", "y", "z",
];

const SHIFTED_LETTERS: [&str; 26] = [
    "shift-a", "shift-b", "shift-c", "shift-d", "shift-e", "shift-f", "shift-g", "shift-h",
    "shift-i", "shift-j", "shift-k", "shift-l", "shift-m", "shift-n", "shift-o", "shift-p",
    "shift-q", "shift-r", "shift-s", "shift-t", "shift-u", "shift-v", "shift-w", "shift-x",
    "shift-y", "shift-z",
];

const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// The line's key names, in the order a person typed them.
///
/// `\n` is the submit and becomes `ret`.  The shell echoes and edits its own
/// line, so the host sends only the printables and the two edits it knows:
/// backspace and Ctrl-U.  A line-buffered stdin cannot deliver an arrow before
/// Enter, so history is out of scope for the bridge.
pub(crate) fn key_names(line: &str) -> Vec<&'static str> {
    let mut keys = Vec::new();
    for character in line.chars() {
        let key = match character {
            '\n' => "ret",
            '\r' | '\t' => continue,
            ' ' => "spc",
            'a'..='z' => LETTERS[(character as u8 - b'a') as usize],
            'A'..='Z' => SHIFTED_LETTERS[(character as u8 - b'A') as usize],
            '0'..='9' => DIGITS[(character as u8 - b'0') as usize],
            // The unshifted punctuation the shell's commands use.
            '`' => "grave",
            '-' => "minus",
            '=' => "equal",
            '[' => "bracketleft",
            ']' => "bracketright",
            '\\' => "backslash",
            ';' => "semicolon",
            '\'' => "apostrophe",
            ',' => "comma",
            '.' => "dot",
            '/' => "slash",
            // The shifted pair of each of those keys, which is where the
            // shell's redirection, pipe, quoting and path syntax live.
            '~' => "shift-grave",
            '_' => "shift-minus",
            '+' => "shift-equal",
            '{' => "shift-bracketleft",
            '}' => "shift-bracketright",
            '|' => "shift-backslash",
            ':' => "shift-semicolon",
            '"' => "shift-apostrophe",
            '<' => "shift-comma",
            '>' => "shift-dot",
            '?' => "shift-slash",
            '!' => "shift-1",
            '@' => "shift-2",
            '#' => "shift-3",
            '$' => "shift-4",
            '%' => "shift-5",
            '^' => "shift-6",
            '&' => "shift-7",
            '*' => "shift-8",
            '(' => "shift-9",
            ')' => "shift-0",
            // The guest's own line editor handles these; the bridge only has
            // to deliver the key it was given.
            '\u{0008}' | '\u{007f}' => "backspace",
            '\u{0015}' => "ctrl-u",
            // No QEMU name was chosen for it.  Dropping it keeps the guest's
            // line from gaining a command the person did not type.
            _ => continue,
        };
        keys.push(key);
    }
    keys
}

#[cfg(test)]
mod tests {
    use super::key_names;

    #[test]
    fn a_command_line_maps_to_the_keys_the_gate_types() {
        assert_eq!(key_names("help\n"), ["h", "e", "l", "p", "ret"]);
        assert_eq!(
            key_names("echo hi > /tmp/x\n"),
            [
                "e",
                "c",
                "h",
                "o",
                "spc",
                "h",
                "i",
                "spc",
                "shift-dot",
                "spc",
                "slash",
                "t",
                "m",
                "p",
                "slash",
                "x",
                "ret"
            ]
        );
    }

    #[test]
    fn every_shifted_character_the_shell_parses_has_a_name() {
        assert_eq!(
            key_names("\"a\" | b\n"),
            [
                "shift-apostrophe",
                "a",
                "shift-apostrophe",
                "spc",
                "shift-backslash",
                "spc",
                "b",
                "ret"
            ]
        );
        assert_eq!(
            key_names("cat < /greeting.txt\n"),
            [
                "c",
                "a",
                "t",
                "spc",
                "shift-comma",
                "spc",
                "slash",
                "g",
                "r",
                "e",
                "e",
                "t",
                "i",
                "n",
                "g",
                "dot",
                "t",
                "x",
                "t",
                "ret"
            ]
        );
        for character in 'A'..='Z' {
            let expected = format!("shift-{}", character.to_ascii_lowercase());
            let keys = key_names(&format!("{character}\n"));
            assert_eq!(keys.len(), 2);
            assert_eq!(keys[0], expected);
            assert_eq!(keys[1], "ret");
        }
        for digit in '0'..='9' {
            let expected = digit.to_string();
            let keys = key_names(&format!("{digit}\n"));
            assert_eq!(keys.len(), 2);
            assert_eq!(keys[0], expected);
            assert_eq!(keys[1], "ret");
        }
    }

    #[test]
    fn an_unmapped_character_is_dropped_not_guessed() {
        assert_eq!(key_names("a\u{2603}b\n"), ["a", "b", "ret"]);
        assert!(key_names("").is_empty());
    }

    #[test]
    fn backspace_and_ctrl_u_reach_the_guest_editor() {
        assert_eq!(
            key_names("ab\u{0008}c\u{0015}\n"),
            ["a", "b", "backspace", "c", "ctrl-u", "ret"]
        );
    }
}
