//! libs/shell-core/src/catalog.rs
//!
//! What the shell offers: one usage and one summary per builtin, and the small
//! shapes a command line parses the same way everywhere.
//!
//! ## Why the list is apart from the handlers
//!
//! The handlers call ring-3 syscalls, which a host has none of, and this
//! crate's host build is where the tests run.  The list is bytes, so it
//! compiles on both sides: `help` prints it, the dispatch walks it, and a host
//! test asserts no two rows share a name.  A table that lived only on the
//! machine could not be tested, and a table duplicated in a host copy would be
//! the drift this module exists to stop.

/// One row: the usage `help` prints and the summary beside it.
pub struct Usage {
    /// The usage, whose first word is the name the dispatch matches.
    pub usage: &'static str,
    /// One line for a person asking what it does.
    pub summary: &'static str,
}

/// Every builtin, in the order `help` prints and the handlers are listed.
pub static USAGES: &[Usage] = &[
    Usage {
        usage: "help",
        summary: "this list",
    },
    Usage {
        usage: "exit",
        summary: "leave the shell",
    },
    Usage {
        usage: "echo <text>",
        summary: "print the text",
    },
    Usage {
        usage: "pwd",
        summary: "the current directory",
    },
    Usage {
        usage: "cd <path>",
        summary: "move the current directory",
    },
    Usage {
        usage: "env",
        summary: "the environment, one record to a line",
    },
    Usage {
        usage: "true",
        summary: "answer success",
    },
    Usage {
        usage: "false",
        summary: "answer failure",
    },
    Usage {
        usage: "ls [path]",
        summary: "list a directory",
    },
    Usage {
        usage: "cat [path]",
        summary: "print a file",
    },
    Usage {
        usage: "mkdir <path>",
        summary: "make a directory",
    },
    Usage {
        usage: "rm <path>",
        summary: "remove a file",
    },
    Usage {
        usage: "touch <path>",
        summary: "make an empty file",
    },
    Usage {
        usage: "mv <old> <new>",
        summary: "rename a path",
    },
    Usage {
        usage: "cp <old> <new>",
        summary: "copy a file",
    },
    Usage {
        usage: "stat <path>",
        summary: "a path's kind and size",
    },
    Usage {
        usage: "head <path>",
        summary: "a file's first ten lines",
    },
    Usage {
        usage: "tail <path>",
        summary: "a file's last ten lines",
    },
    Usage {
        usage: "wc <path>",
        summary: "a file's lines, words and bytes",
    },
    Usage {
        usage: "grep <text> <path>",
        summary: "the lines a file holds",
    },
    Usage {
        usage: "sort <path>",
        summary: "a file's lines in order",
    },
    Usage {
        usage: "uniq <path>",
        summary: "a file's lines without repeats",
    },
    Usage {
        usage: "hexdump <path>",
        summary: "a file's bytes in hex",
    },
    Usage {
        usage: "ps",
        summary: "the processes",
    },
    Usage {
        usage: "kill <pid>",
        summary: "send a process a signal",
    },
    Usage {
        usage: "dmesg",
        summary: "the kernel's log",
    },
    Usage {
        usage: "mount <path> <type>",
        summary: "list mounts, or mount tmpfs at a path",
    },
    Usage {
        usage: "umount <path>",
        summary: "remove a mount",
    },
    Usage {
        usage: "df",
        summary: "the mounted filesystems",
    },
    Usage {
        usage: "du [path]",
        summary: "the bytes under a path",
    },
    Usage {
        usage: "find <dir> <pattern>",
        summary: "the paths a directory holds",
    },
    Usage {
        usage: "diff <a> <b>",
        summary: "the lines two files disagree on",
    },
    Usage {
        usage: "uname [-a]",
        summary: "the system's name",
    },
    Usage {
        usage: "uptime",
        summary: "how long the machine has run",
    },
    Usage {
        usage: "sysinfo",
        summary: "the scheduler's counters",
    },
    Usage {
        usage: "history",
        summary: "the lines this shell ran",
    },
    Usage {
        usage: "alias [name=value]",
        summary: "list or define command abbreviations",
    },
    Usage {
        usage: "unalias <name>",
        summary: "remove an alias",
    },
    Usage {
        usage: "export [name=value]",
        summary: "set or show shell variables",
    },
    Usage {
        usage: "shift [n]",
        summary: "drop positional parameters",
    },
    Usage {
        usage: "read <name>",
        summary: "read a line into a variable",
    },
    Usage {
        usage: "source <file> [args]",
        summary: "run the lines of a file",
    },
    Usage {
        usage: "clear",
        summary: "push the console output away",
    },
    Usage {
        usage: "sleep <seconds>",
        summary: "wait for a while",
    },
    Usage {
        usage: "test -f <path>",
        summary: "ask whether a path is a file",
    },
];

/// The control-flow keywords and their one-line summaries.
///
/// They are syntax rather than handlers, so they are not in [`USAGES`]; `help`
/// prints them after the command table and the name test walks both.
pub static KEYWORDS: &[Usage] = &[
    Usage {
        usage: "if <command>; then ...; fi",
        summary: "run a branch when a command succeeds",
    },
    Usage {
        usage: "for <name> in <words>; do ...; done",
        summary: "run a body once per word",
    },
    Usage {
        usage: "while <command>; do ...; done",
        summary: "repeat while a command succeeds",
    },
    Usage {
        usage: "until <command>; do ...; done",
        summary: "repeat until a command succeeds",
    },
];

/// A decimal number, refusing a shape that is not one.
pub fn parse_usize(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() {
        return None;
    }
    let mut value = 0usize;
    for byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        value = value.checked_mul(10)?.checked_add((byte - b'0') as usize)?;
    }
    Some(value)
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::*;

    use super::KEYWORDS;
    use super::USAGES;
    use super::parse_usize;

    /// Every row has a name, and no two rows share one.
    #[test]
    fn every_command_has_one_name() {
        let mut names: Vec<&str> = Vec::new();
        for usage in USAGES.iter().chain(KEYWORDS) {
            let name = usage.usage.split(' ').next().expect("a usage has a word");
            assert!(!name.is_empty());
            assert!(!names.contains(&name), "two rows named {name}");
            names.push(name);
        }
        assert!(names.contains(&"help"));
        assert!(names.contains(&"if"));
    }

    /// A number is digits and nothing else.
    #[test]
    fn a_number_is_digits_only() {
        assert_eq!(parse_usize(b"0"), Some(0));
        assert_eq!(parse_usize(b"12"), Some(12));
        assert_eq!(parse_usize(b""), None);
        assert_eq!(parse_usize(b"1x"), None);
        assert_eq!(parse_usize(b"-1"), None);
    }
}
