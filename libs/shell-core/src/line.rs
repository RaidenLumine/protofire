//! libs/shell-core/src/line.rs
//!
//! The shell's syntax: how a line of typed bytes becomes a command, its
//! argument, and a redirection.
//!
//! ## Why the syntax is a module and not a loop
//!
//! The kernel hands a program the bytes a keyboard sent and nothing more.  What
//! turns those bytes into words is a language, and a language is a program's
//! decision: this crate is where the decision lives, which is the same reason
//! the layout table that turns scancodes into characters lives here.
//!
//! It is a separate file, compiled for the host as well as the machine, because
//! the interesting behaviour is a parser and a parser is testable without a
//! boot.  The shell's commands need a keyboard, a filesystem and ring 3; its
//! syntax needs an array of bytes.  Keeping the two apart is what lets the
//! syntax have tests that run in a second.
//!
//! ## The language, in full
//!
//! - The command is the first word.  Its argument is **everything after the
//!   first unquoted run of spaces**, which is why `cat /a b` names the file `/a
//!   b`: this shell's commands take one argument, and spaces inside it were
//!   never the problem.
//! - A `"` starts and ends a quoted run.  Inside one, every byte is itself: a
//!   space is a space and a `>` is a character.  That is the whole of what
//!   quoting adds, and it is additive: `cat /a b` and `cat "/a b"` reach the
//!   same file.
//! - Outside quotes, `>` starts a redirection, and its path is the rest of the
//!   line, dequoted.  `>>` appends instead of truncating.
//! - There is no escape character, so a path cannot contain a `"`.  That is a
//!   limit of the language and not of the filesystem, and it is written here
//!   rather than discovered later: `"` is the one byte the syntax spends.
//! - A quoted run that never closes is an error, never a guess.  The two
//!   readings of such a line (take the rest, or stop at the quote) name
//!   different files and neither is the one the typist can check.
//!
//! ## The defect this replaced
//!
//! The parser before this one scanned for `>` with no notion of quotes, so
//! `echo "a > b"` was read as a command writing `b"` into a file, and the `a`
//! was lost.  A quote that changes nothing would be a syntax, not a fix, which
//! is why the gate types exactly that line.

use alloc::vec::Vec;

/// The longest a dequoted line may be, in bytes.
///
/// One line's worth, because dequoting only ever removes bytes: what it writes
/// cannot come out longer than the line it read, and a buffer that could not
/// hold the line would be a limit the language does not have.
pub const WORDS_BYTES: usize = 96;

/// What a line can say that this syntax cannot read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// A quoted run that never closed.
    Unterminated,
    /// A `>` or a `<` with no path after it.
    EmptyRedirect,
    /// A line that named one redirection kind twice, so one of the two paths is
    /// not the one the typist can see.
    TwoOfAKind,
    /// A `|` with a command missing on one side of it.
    EmptyPipe,
    /// A dequoted run longer than the buffer it was read into.
    TooLong,
}

impl Error {
    /// The line the shell prints for this error, without its newline.
    ///
    /// The text names what is wrong and not where: a shell that said "column
    /// 14" would be one whose message a typist has to map back onto a line the
    /// terminal already echoed.
    pub fn message(self) -> &'static [u8] {
        match self {
            Self::Unterminated => b"shell: unterminated quote",
            Self::EmptyRedirect => b"shell: a redirection needs a path",
            Self::TwoOfAKind => b"shell: one < and one > is the most a line carries",
            Self::EmptyPipe => b"shell: a pipe needs a command on both sides",
            Self::TooLong => b"shell: line too long",
        }
    }
}

/// One line, parsed: where each piece is in the buffers the caller supplied.
///
/// Ranges and not slices, so the parse borrows nothing: the caller owns the
/// buffers holding the dequoted bytes, and a parser returning references into
/// them would tie three lifetimes together to say what three numbers already
/// say.
///
/// An empty range is a piece the line did not have: `> /tmp/x` alone has no
/// command, `help` alone has no argument, and an empty output or input range is
/// a redirection the line did not name.
#[derive(Debug, PartialEq, Eq)]
pub struct Parsed {
    /// The command, dequoted, as a range into the words buffer.
    pub command: core::ops::Range<usize>,
    /// Where the command segment ends in the line: the first operator's
    /// position, or the line's length.  A caller that tokenizes the segment
    /// into arguments needs the same boundary the parser used.
    pub command_end: usize,
    /// The argument, dequoted, as a range into the words buffer.
    pub argument: core::ops::Range<usize>,
    /// The output path, dequoted, as a range into the path buffer.  Empty when
    /// the line named no `>`.
    pub output: core::ops::Range<usize>,
    /// Whether the output redirection appends rather than truncates.
    pub appending: bool,
    /// The input path, dequoted, as a range into the path buffer.  Empty when
    /// the line named no `<`.
    pub input: core::ops::Range<usize>,
}

/// The first `needle` the line does not quote.
///
/// A quoted run is walked over whole, which is what makes `echo "a > b"` a line
/// with no redirection in it: the `>` is inside the quotes, so no unquoted one
/// exists and the caller is told nothing was found.
///
/// An unterminated quote ends the search with `None`, and deliberately: nothing
/// after an opening quote is outside it, so a `>` beyond that point is quoted
/// by the same rule that quotes everything else there.  Such a line is refused
/// by [`parse`], which is where "this line has no reading" belongs.
pub fn find(line: &[u8], needle: u8) -> Option<usize> {
    let mut at = 0;
    while at < line.len() {
        if line[at] == b'"' {
            at += 1;
            while at < line.len() && line[at] != b'"' {
                at += 1;
            }
            if at >= line.len() {
                return None;
            }
            at += 1;
            continue;
        }
        if line[at] == needle {
            return Some(at);
        }
        at += 1;
    }
    None
}

/// Read one line into its pieces.
///
/// `words` receives the command and then the argument, back to back; `path`
/// receives the redirections' paths, in the order the line names them.  Both
/// buffers are the caller's, because a `no_std` shell has no allocator and a
/// line's lifetime is one iteration of the command loop.
///
/// The line is walked as the segments between its unquoted operators, which is
/// what lets one line carry both kinds: `cat < a > b` is a copy, and the walk
/// is what keeps either operator's path from swallowing the other's operator.
/// A second operator of one kind has no reading this shell can defend, two
/// outputs name two files and one command writes one, so it is refused rather
/// than resolved by order.
pub fn parse(line: &[u8], words: &mut [u8], path: &mut [u8]) -> Result<Parsed, Error> {
    let mut output: Option<(core::ops::Range<usize>, bool)> = None;
    let mut input: Option<core::ops::Range<usize>> = None;
    // Where the first unquoted operator sits, which is where the command's
    // argument ends: an argument that ran past it would be carrying the
    // operator and another command's path as its own bytes.
    let mut first_operator: Option<usize> = None;
    let mut written = 0usize;
    // The read position, and the operator waiting for the segment that follows
    // it: `Some((input, appends))` after `<`, `>` or `>>` is met, `None` while
    // the line has only said its command.
    let mut at = 0usize;
    let mut waiting: Option<(bool, bool)> = None;
    // Where the command segment ends: the first one's trimmed length, and the
    // whole line when it named no operator at all.
    let mut command_segment_end = 0usize;

    loop {
        let greater = find(&line[at..], b'>').map(|offset| offset + at);
        let lesser = find(&line[at..], b'<').map(|offset| offset + at);
        let operator = match (greater, lesser) {
            (None, None) => None,
            (Some(greater), None) => Some(greater),
            (None, Some(lesser)) => Some(lesser),
            (Some(greater), Some(lesser)) => Some(greater.min(lesser)),
        };

        // The segment this pass opens with: everything up to the operator, or
        // the rest of the line when no operator is left.
        let segment_end = operator.unwrap_or(line.len());
        let segment = &line[at..segment_end];
        match waiting {
            None => {
                // The command segment, with its trailing spaces taken off: a
                // command line that ended in spaces never ran them as bytes.
                let mut end = segment.len();
                while end > 0 && segment[end - 1] == b' ' {
                    end -= 1;
                }
                command_segment_end = end;
            }
            Some((wants_input, appends)) => {
                // The segment's trailing spaces are separators, the same rule
                // the command segment follows: a path that ends in them ends
                // there whether or not an operator follows, and a quoted path
                // keeps its spaces because the quote is what names them.
                let mut end = segment.len();
                while end > 0 && segment[end - 1] == b' ' {
                    end -= 1;
                }
                let start = written;
                written = dequote(&segment[..end], path, written)?;
                if start == written {
                    return Err(Error::EmptyRedirect);
                }
                if wants_input {
                    if input.is_some() {
                        return Err(Error::TwoOfAKind);
                    }
                    input = Some(start..written);
                } else {
                    if output.is_some() {
                        return Err(Error::TwoOfAKind);
                    }
                    output = Some((start..written, appends));
                }
            }
        }

        let Some(position) = operator else {
            break;
        };
        if first_operator.is_none() {
            first_operator = Some(position);
        }
        // What the operator is: `<`, or `>` with a second beside it making the
        // appending kind.  The read continues past whichever was named.
        let wants_input = line[position] == b'<';
        let appends = !wants_input && position + 1 < line.len() && line[position + 1] == b'>';
        waiting = Some((wants_input, appends));
        at = position + if appends { 2 } else { 1 };
        // Spaces between an operator and its path are separators and not bytes:
        // a path with leading spaces names them quoted or not at all.
        while at < line.len() && line[at] == b' ' {
            at += 1;
        }
    }

    // The command, and then the rest of its segment as the one argument.  The
    // run of spaces after the command is skipped rather than passed on: a
    // command that received it would see a leading blank it never asked for,
    // The command word ends at its first unquoted space, and the argument is
    // the rest of the command segment: the operator's path is not the
    // argument's, and a command that received it would be carrying bytes the
    // operator named.  The segment's trailing spaces are already off, which is
    // the one trim: a command line that ended in spaces never ran them as
    // bytes, whether or not an operator followed.
    let command_word_end = find(&line[..command_segment_end], b' ').unwrap_or(command_segment_end);
    let command_length = dequote(&line[..command_word_end], words, 0)?;
    let mut argument_at = command_word_end;
    while argument_at < command_segment_end && line[argument_at] == b' ' {
        argument_at += 1;
    }
    let argument_end = dequote(
        &line[argument_at..command_segment_end],
        words,
        command_length,
    )?;

    Ok(Parsed {
        command: 0..command_length,
        command_end: command_segment_end,
        argument: command_length..argument_end,
        output: output.clone().map_or(0..0, |(range, _)| range),
        appending: output.is_some_and(|(_, appends)| appends),
        input: input.unwrap_or(0..0),
    })
}

/// Split a line at its unquoted `|`s, answering every command stage in order.
///
/// A pipe is one command's output becoming the next command's input, and the
/// split is quote-aware by the same [`find`] the redirections walk through: a
/// `|` inside quotes is a character the argument carries, which is what makes
/// `echo "a | b"` a print and not a pipe.  `None` is a line with no pipe in it,
/// which is the common case and the one every line before this function took.
/// Each stage is trimmed of the spaces around its pipe, so `a|b` and `a | b`
/// are the same two commands.  A pipe with a command missing on either side is
/// refused rather than skipped.
pub fn split_pipe(line: &[u8]) -> Result<Option<Vec<&[u8]>>, Error> {
    if find(line, b'|').is_none() {
        return Ok(None);
    }
    let mut stages = Vec::new();
    let mut rest = line;
    loop {
        match find(rest, b'|') {
            None => {
                let last = trim_trailing_spaces(rest);
                if last.is_empty() {
                    return Err(Error::EmptyPipe);
                }
                stages.push(last);
                return Ok(Some(stages));
            }
            Some(at) => {
                let stage = trim_trailing_spaces(&rest[..at]);
                let mut next_start = at + 1;
                while next_start < rest.len() && rest[next_start] == b' ' {
                    next_start += 1;
                }
                if stage.is_empty() || next_start == rest.len() {
                    return Err(Error::EmptyPipe);
                }
                stages.push(stage);
                rest = &rest[next_start..];
            }
        }
    }
}

fn trim_trailing_spaces(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    while end > 0 && line[end - 1] == b' ' {
        end -= 1;
    }
    &line[..end]
}

/// Copy a run into `out` starting at `at`, without its quotes, answering where
/// the copied bytes end.
///
/// The end and not a length: two runs share one buffer, and the second one's
/// start is the first one's end.
fn dequote(run: &[u8], out: &mut [u8], at: usize) -> Result<usize, Error> {
    let mut written = at;
    let mut cursor = 0;
    while cursor < run.len() {
        if run[cursor] == b'"' {
            cursor += 1;
            while cursor < run.len() && run[cursor] != b'"' {
                written = push(out, written, run[cursor])?;
                cursor += 1;
            }
            if cursor >= run.len() {
                return Err(Error::Unterminated);
            }
            cursor += 1;
            continue;
        }
        written = push(out, written, run[cursor])?;
        cursor += 1;
    }
    Ok(written)
}

/// One byte into a bounded buffer, answering the next free position.
fn push(out: &mut [u8], at: usize, byte: u8) -> Result<usize, Error> {
    if at >= out.len() {
        return Err(Error::TooLong);
    }
    out[at] = byte;
    Ok(at + 1)
}

/// The most words one command line can name.
///
/// A fixed array because this shell has no allocator: a command that wanted
/// more than eight arguments is a command whose line the parser refuses
/// rather than one that silently loses its tail.
pub const MAX_ARGV: usize = 8;

/// Split a command segment into words, preserving quoted spaces.
///
/// The dequoted buffer is the caller's, and the answer is spans into it, so a
/// word is a slice of bytes the line did not have to copy twice.  A quoted run
/// is one word even when it holds spaces, which is the difference between
/// `echo "a b"` and `echo a b`: the first names one argument and the second
/// names two.
///
/// Spaces and tabs separate; a quote starts a run that ends at the matching
/// quote and never at the line's end.  An empty quoted run is a word with no
/// bytes, because `""` is an argument and not the absence of one.
pub fn tokenize(
    segment: &[u8],
    out: &mut [u8],
) -> Result<([core::ops::Range<usize>; MAX_ARGV], usize), Error> {
    let mut spans: [core::ops::Range<usize>; MAX_ARGV] = core::array::from_fn(|_| 0..0);
    let mut argc = 0usize;
    let mut written = 0usize;
    let mut at = 0usize;
    let mut in_word = false;
    while at < segment.len() {
        match segment[at] {
            b' ' | b'\t' => {
                in_word = false;
                at += 1;
            }
            b'"' => {
                if !in_word {
                    if argc == MAX_ARGV {
                        return Err(Error::TooLong);
                    }
                    spans[argc] = written..written;
                    argc += 1;
                    in_word = true;
                }
                at += 1;
                while at < segment.len() && segment[at] != b'"' {
                    written = push(out, written, segment[at])?;
                    at += 1;
                }
                if at >= segment.len() {
                    return Err(Error::Unterminated);
                }
                at += 1;
                spans[argc - 1].end = written;
            }
            byte => {
                if !in_word {
                    if argc == MAX_ARGV {
                        return Err(Error::TooLong);
                    }
                    spans[argc] = written..written;
                    argc += 1;
                    in_word = true;
                }
                written = push(out, written, byte)?;
                at += 1;
                spans[argc - 1].end = written;
            }
        }
    }
    Ok((spans, argc))
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::*;

    use super::Error;
    use super::Parsed;
    use super::WORDS_BYTES;
    use super::find;
    use super::parse;
    use super::split_pipe;

    /// A path buffer, wide enough that no test here is about its size.
    const PATH_BYTES: usize = 256;

    /// A line's parse, as text: the command, the argument, the output path, the
    /// input path, and whether the output appends.
    ///
    /// The buffers die with this function, so the answer is assembled as
    /// `String`s: a test that compared ranges into a dead buffer would be
    /// asserting nothing about the bytes.
    fn parsed(line: &[u8]) -> Result<(String, String, String, String, bool), Error> {
        let mut words = [0u8; WORDS_BYTES];
        let mut path = [0u8; PATH_BYTES];
        let parsed = parse(line, &mut words, &mut path)?;
        let text = |buffer: &[u8], range: core::ops::Range<usize>| {
            String::from_utf8(buffer[range].to_vec()).expect("ascii in, ascii out")
        };
        Ok((
            text(&words, parsed.command.clone()),
            text(&words, parsed.argument.clone()),
            text(&path, parsed.output),
            text(&path, parsed.input),
            parsed.appending,
        ))
    }

    /// A line with no redirection.
    fn plain(command: &str, argument: &str) -> (String, String, String, String, bool) {
        (
            command.to_string(),
            argument.to_string(),
            String::new(),
            String::new(),
            false,
        )
    }

    /// A line with one redirection, of the kind the name says.
    fn writing(
        command: &str,
        argument: &str,
        output: &str,
    ) -> (String, String, String, String, bool) {
        (
            command.to_string(),
            argument.to_string(),
            output.to_string(),
            String::new(),
            false,
        )
    }

    /// A plain line: a command, one space, an argument.
    #[test]
    fn a_plain_line_is_a_command_and_its_rest() {
        assert_eq!(
            parsed(b"cat /greeting.txt").expect("nothing to refuse"),
            plain("cat", "/greeting.txt")
        );
        assert_eq!(
            parsed(b"help").expect("nothing to refuse"),
            plain("help", "")
        );
    }

    /// The argument keeps its interior spaces, which is what the old split at
    /// the first run of spaces already did.
    ///
    /// The two spaces after `echo` are one separator; the ones inside the
    /// argument are the argument's, and this is the assertion that quoting
    /// stays **additive**: it does not reinterpret a line that already worked.
    #[test]
    fn the_argument_is_everything_after_the_first_run_of_spaces() {
        // The one trailing space the line carries is the command segment's,
        // and the segment's trailing spaces are separators with nothing after
        // them, so they are not the argument's bytes.  The two inside are.
        assert_eq!(
            parsed(b"echo  a  b ").expect("nothing to refuse"),
            plain("echo", "a  b")
        );
        assert_eq!(
            parsed(b"cat /tmp/a b").expect("nothing to refuse"),
            plain("cat", "/tmp/a b")
        );
    }

    /// The argument stops at the first operator: the path after an operator is
    /// the operator's, and an argument that ran past it would be carrying
    /// another command's bytes as its own.
    #[test]
    fn the_argument_ends_where_the_first_operator_begins() {
        assert_eq!(
            parsed(b"cat < /a").expect("one input"),
            (
                "cat".to_string(),
                String::new(),
                String::new(),
                "/a".to_string(),
                false
            )
        );
    }

    /// A quoted run loses its quotes and keeps every other byte.
    #[test]
    fn a_quoted_run_loses_its_quotes_and_keeps_its_bytes() {
        assert_eq!(
            parsed(b"cat \"/tmp/a b\"").expect("one closed run"),
            plain("cat", "/tmp/a b")
        );
        // The quoted form and the unquoted one reach the same argument, which
        // is what makes quoting additive rather than a second language.
        assert_eq!(
            parsed(b"cat /tmp/a b").expect("nothing to refuse"),
            plain("cat", "/tmp/a b")
        );
        assert_eq!(
            parsed(b"echo a\"  \"b").expect("quotes in the middle"),
            plain("echo", "a  b")
        );
    }

    /// An unterminated quote is an error, not the rest of the line.
    ///
    /// Both readings are plausible and they name different files, which is why
    /// neither is taken.  A shell that guessed would create a file whose name
    /// the typist cannot see on the line they typed.
    #[test]
    fn an_unterminated_quote_is_refused() {
        assert_eq!(parsed(b"cat \"a b").err(), Some(Error::Unterminated));
        assert_eq!(parsed(b"\"").err(), Some(Error::Unterminated));
        assert_eq!(parsed(b"echo a > \"x").err(), Some(Error::Unterminated));
    }

    /// A `>` inside quotes is a character, and one outside is an operator.
    ///
    /// This is the assertion the typed gate line rests on.  Measured against
    /// the parser this module replaced: it scanned for `>` with no notion of
    /// quotes, so `echo "a > b"` was read as a command writing `b"` into a file
    /// and the `a` was lost.
    #[test]
    fn a_quoted_redirect_is_a_character() {
        assert_eq!(find(b"echo \"a > b\"", b'>'), None);
        assert_eq!(find(b"echo a > b", b'>'), Some(7));
        assert_eq!(
            parsed(b"echo \"a > b\"").expect("nothing to refuse"),
            plain("echo", "a > b")
        );
    }

    /// A `<` inside quotes is a character by the same rule.
    #[test]
    fn a_quoted_input_is_a_character() {
        assert_eq!(find(b"echo \"a < b\"", b'<'), None);
        assert_eq!(
            parsed(b"echo \"a < b\"").expect("nothing to refuse"),
            plain("echo", "a < b")
        );
    }

    /// The output path is dequoted, so a space in it survives.
    #[test]
    fn a_quoted_output_path_keeps_its_space() {
        assert_eq!(
            parsed(b"echo hi > \"/tmp/q u\"").expect("one path"),
            writing("echo", "hi", "/tmp/q u")
        );
    }

    /// `<` names an input, and both kinds on one line is a copy.
    #[test]
    fn an_input_and_an_output_can_share_a_line() {
        let mut words = [0u8; WORDS_BYTES];
        let mut path = [0u8; PATH_BYTES];
        let parsed = parse(b"cat < /a > /b", &mut words, &mut path).expect("two paths");
        assert_eq!(&words[parsed.command], b"cat");
        assert!(parsed.argument.is_empty());
        assert_eq!(&path[parsed.input], b"/a");
        assert_eq!(&path[parsed.output], b"/b");
        assert!(!parsed.appending);
    }

    /// `>>` appends, and the path starts after both bytes.
    #[test]
    fn a_double_redirect_appends() {
        let mut words = [0u8; WORDS_BYTES];
        let mut path = [0u8; PATH_BYTES];
        let parsed = parse(b"cat a >> b", &mut words, &mut path).expect("one path");
        assert_eq!(&words[parsed.command], b"cat");
        assert_eq!(&words[parsed.argument], b"a");
        assert_eq!(&path[parsed.output], b"b");
        assert!(parsed.appending);
    }

    /// A redirection with no path is refused rather than read as an empty name.
    #[test]
    fn a_redirect_needs_a_path() {
        let mut words = [0u8; WORDS_BYTES];
        let mut path = [0u8; PATH_BYTES];
        assert_eq!(
            parse(b"echo hi >", &mut words, &mut path).err(),
            Some(Error::EmptyRedirect)
        );
        assert_eq!(
            parse(b"echo hi >  ", &mut words, &mut path).err(),
            Some(Error::EmptyRedirect)
        );
        assert_eq!(
            parse(b"cat <", &mut words, &mut path).err(),
            Some(Error::EmptyRedirect)
        );
        // Two operators with nothing between them: the first one's path is the
        // empty segment the second leaves behind.
        assert_eq!(
            parse(b"cat < > b", &mut words, &mut path).err(),
            Some(Error::EmptyRedirect)
        );
    }

    /// One redirection of each kind, and no more: a second of either kind names
    /// a file the line's own command could never write or read.
    #[test]
    fn a_second_redirection_of_a_kind_is_refused() {
        let mut words = [0u8; WORDS_BYTES];
        let mut path = [0u8; PATH_BYTES];
        assert_eq!(
            parse(b"cat < a > b > c", &mut words, &mut path).err(),
            Some(Error::TwoOfAKind)
        );
        assert_eq!(
            parse(b"cat < a < b", &mut words, &mut path).err(),
            Some(Error::TwoOfAKind)
        );
    }

    /// A line with only a redirection has no command, and says so by having an
    /// empty range rather than by naming one.
    #[test]
    fn a_line_with_only_a_redirect_has_no_command() {
        let mut words = [0u8; WORDS_BYTES];
        let mut path = [0u8; PATH_BYTES];
        let parsed = parse(b"> /tmp/x", &mut words, &mut path).expect("one path");
        assert!(parsed.command.is_empty());
        assert!(parsed.argument.is_empty());
        assert_eq!(&path[parsed.output], b"/tmp/x");
    }

    /// A line that does not fit is refused rather than truncated.
    #[test]
    fn a_line_that_does_not_fit_is_refused() {
        let mut words = [0u8; 4];
        let mut path = [0u8; PATH_BYTES];
        assert_eq!(
            parse(b"abcd e", &mut words, &mut path).err(),
            Some(Error::TooLong)
        );
    }

    /// A `|` splits the line into stages, and a quoted one is a character.
    #[test]
    fn a_pipe_splits_the_line_and_a_quoted_one_is_a_character() {
        assert_eq!(
            split_pipe(b"echo piped | cat").expect("one pipe"),
            Some(alloc::vec![&b"echo piped"[..], &b"cat"[..]])
        );
        // The split trims the spaces each side carries, which is what makes
        // `echo piped|cat` and the spaced form the same two commands.
        assert_eq!(
            split_pipe(b"echo piped |cat").expect("one pipe"),
            Some(alloc::vec![&b"echo piped"[..], &b"cat"[..]])
        );
        assert_eq!(split_pipe(b"echo \"a | b\"").expect("no pipe"), None);
        // A `|` with a command missing on a side is refused.
        assert_eq!(split_pipe(b"| cat").err(), Some(Error::EmptyPipe));
        assert_eq!(split_pipe(b"echo hi |").err(), Some(Error::EmptyPipe));
        assert_eq!(split_pipe(b"echo hi | | cat").err(), Some(Error::EmptyPipe));
        // Every stage of a chain is kept, in order.
        assert_eq!(
            split_pipe(b"a | b |c").expect("a chain"),
            Some(alloc::vec![&b"a"[..], &b"b"[..], &b"c"[..]])
        );
        // A quoted pipe inside one stage does not split that stage.
        assert_eq!(
            split_pipe(b"echo \"a | b\" | cat").expect("one pipe"),
            Some(alloc::vec![&b"echo \"a | b\""[..], &b"cat"[..]])
        );
    }

    /// A command segment becomes words, with a quoted run one word.
    #[test]
    fn tokenize_keeps_a_quoted_run_one_word() {
        let mut out = [0u8; WORDS_BYTES];
        let (spans, argc) = super::tokenize(b"echo \"a b\" c", &mut out).expect("closed");
        assert_eq!(argc, 3);
        assert_eq!(&out[spans[0].clone()], b"echo");
        assert_eq!(&out[spans[1].clone()], b"a b");
        assert_eq!(&out[spans[2].clone()], b"c");

        let (spans, argc) = super::tokenize(b"cp \"/a b\" \"/c d\"", &mut out).expect("closed");
        assert_eq!(argc, 3);
        assert_eq!(&out[spans[1].clone()], b"/a b");
        assert_eq!(&out[spans[2].clone()], b"/c d");
    }

    /// A quoted empty run is one argument with no bytes.
    #[test]
    fn tokenize_counts_an_empty_quoted_word() {
        let mut out = [0u8; WORDS_BYTES];
        let (spans, argc) = super::tokenize(b"echo \"\" x", &mut out).expect("closed");
        assert_eq!(argc, 3);
        assert!(spans[1].is_empty());
        assert_eq!(&out[spans[2].clone()], b"x");
    }

    /// An unterminated quote in a segment is refused by the tokenizer too.
    #[test]
    fn tokenize_refuses_an_unterminated_quote() {
        let mut out = [0u8; WORDS_BYTES];
        assert_eq!(
            super::tokenize(b"echo \"a", &mut out).err(),
            Some(Error::Unterminated)
        );
    }

    /// The parse borrows nothing, which is what lets a caller reuse one buffer
    /// for every line it reads.
    #[test]
    fn the_answer_is_ranges_and_not_references() {
        let parsed: Parsed = {
            let mut words = [0u8; WORDS_BYTES];
            let mut path = [0u8; PATH_BYTES];
            parse(b"ls /tmp", &mut words, &mut path).expect("nothing to refuse")
        };
        // The buffers above are gone; the ranges still name what they said.
        assert_eq!(parsed.command, 0..2);
        assert_eq!(parsed.argument, 2..6);
    }
}
