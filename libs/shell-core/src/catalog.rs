//! libs/shell-core/src/catalog.rs
//!
//! The small pure shapes every command line parses the same way: control-flow
//! keywords and their summaries, and the decimal parser.
//!
//! ## Where the command table lives
//!
//! The builtin table is `commands::COMMANDS`: one row carries its usage, its
//! summary and its handler, because the handlers are in this crate now and can
//! be host-tested through the `Sys` trait.  This module keeps only the syntax
//! keywords `help` prints after that table.

/// One row: the usage `help` prints and the summary beside it.
pub struct Usage {
    /// The usage, whose first word is the name the dispatch matches.
    pub usage: &'static str,
    /// One line for a person asking what it does.
    pub summary: &'static str,
}

/// The control-flow keywords and their one-line summaries.
///
/// They are syntax rather than handlers, so they are not in the command table; `help`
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
    use super::parse_usize;
    use crate::commands::COMMANDS;

    /// Every row has a name, and no two rows share one.
    #[test]
    fn every_command_has_one_name() {
        let mut names: Vec<&str> = Vec::new();
        for command in COMMANDS {
            let name = command.name();
            assert!(!name.is_empty());
            assert!(!names.contains(&name), "two rows named {name}");
            names.push(name);
        }
        for keyword in KEYWORDS {
            let name = keyword.usage.split(' ').next().expect("a usage has a word");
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
