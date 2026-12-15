//! libs/shell-core/src/glob.rs
//!
//! Shell glob matching: `*`, `?` and `[...]` classes.
//!
//! ## Why this is a matcher and not a walker
//!
//! The filesystem is the binary's to read: this module only answers whether a
//! name matches a pattern.  That keeps the arithmetic (the backtracking star,
//! the class ranges, the negated class) host-testable against names, while
//! the binary turns each match into a path from the directory it lists.
//!
//! ## What it supports
//!
//! A `*` matches any run of bytes, a `?` matches one byte, and a `[...]` class
//! matches one byte named in it, with `a-z` ranges and a leading `!` or `^`
//! negating the class.  A class with no closing `]` is the literal `[`, which
//! is the reading that does not swallow the rest of the name.

/// Whether a word carries an unquoted glob metacharacter.
pub fn has_glob(word: &[u8]) -> bool {
    word.iter().any(|byte| matches!(*byte, b'*' | b'?' | b'['))
}

/// Whether `name` matches `pattern`.
pub fn matches(pattern: &[u8], name: &[u8]) -> bool {
    if pattern.is_empty() {
        return name.is_empty();
    }
    let mut p = 0usize;
    let mut n = 0usize;
    let mut star: Option<(usize, usize)> = None;
    while n < name.len() {
        if p < pattern.len() {
            let byte = pattern[p];
            if byte == b'*' {
                star = Some((p, n));
                p += 1;
                continue;
            }
            if byte == b'?' {
                p += 1;
                n += 1;
                continue;
            }
            if byte == b'[' {
                if let Some((matched, next)) = class_match(pattern, p, name[n]) {
                    if matched {
                        p = next;
                        n += 1;
                        continue;
                    }
                } else if pattern[p] == name[n] {
                    p += 1;
                    n += 1;
                    continue;
                }
            } else if byte == name[n] {
                p += 1;
                n += 1;
                continue;
            }
        }
        if let Some((star_p, star_n)) = star {
            p = star_p + 1;
            n = star_n + 1;
            star = Some((star_p, n));
            continue;
        }
        return false;
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

/// Match one byte against the class starting at `start`, answering whether it
/// matched and where the class ends.
fn class_match(pattern: &[u8], start: usize, byte: u8) -> Option<(bool, usize)> {
    let mut at = start + 1;
    let mut negated = false;
    if at < pattern.len() && (pattern[at] == b'!' || pattern[at] == b'^') {
        negated = true;
        at += 1;
    }
    let mut matched = false;
    let mut first = true;
    while at < pattern.len() {
        if pattern[at] == b']' && !first {
            return Some((matched != negated, at + 1));
        }
        first = false;
        if at + 2 < pattern.len() && pattern[at + 1] == b'-' && pattern[at + 2] != b']' {
            if byte >= pattern[at] && byte <= pattern[at + 2] {
                matched = true;
            }
            at += 3;
        } else {
            if pattern[at] == byte {
                matched = true;
            }
            at += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::*;

    use super::has_glob;
    use super::matches;

    #[test]
    fn star_and_question_match_runs_and_single_bytes() {
        assert!(matches(b"*.txt", b"notes.txt"));
        assert!(matches(b"*.txt", b".txt"));
        assert!(!matches(b"*.txt", b"notes.md"));
        assert!(matches(b"a?c", b"abc"));
        assert!(!matches(b"a?c", b"ac"));
        assert!(matches(b"a*b*c", b"axxbyyc"));
    }

    #[test]
    fn classes_match_sets_ranges_and_negations() {
        assert!(matches(b"file[0-9]", b"file7"));
        assert!(!matches(b"file[0-9]", b"filex"));
        assert!(matches(b"file[!0-9]", b"filex"));
        assert!(!matches(b"file[!0-9]", b"file7"));
        assert!(matches(b"[ab]c", b"ac"));
        assert!(matches(b"[^z]c", b"ac"));
    }

    #[test]
    fn an_unclosed_class_is_a_literal_bracket() {
        assert!(matches(b"a[b", b"a[b"));
        assert!(!matches(b"a[b", b"ab"));
    }

    #[test]
    fn has_glob_spots_the_metacharacters() {
        assert!(has_glob(b"*.rs"));
        assert!(has_glob(b"a?"));
        assert!(has_glob(b"[ab]"));
        assert!(!has_glob(b"plain-name"));
    }
}
