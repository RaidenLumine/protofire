//! libs/shell-core/src/eval.rs
//!
//! The evaluator: split a line, substitute, expand globs, run pipelines and
//! redirections, and execute the control-flow statements.
//!
//! ## What it takes
//!
//! Every step runs against a [`Context`]: the machine is behind [`Sys`](crate::sys::Sys), the
//! output is the context's target, and the history is borrowed once for the
//! whole line.  `source` calls back into [`run_line`] with the same context,
//! which is why the evaluator and the command table cannot live apart.
//!
//! The parse buffers are heap `Vec`s so a nested `source` eval still fits the
//! shell's one-page stack; the line itself and the statement ranges stay small
//! fixed arrays.

use alloc::vec;

use crate::context::Context;
use crate::sys::Output;
use crate::sys::ReadDir;

/// A path buffer, long enough for the kernel's bound.
const PATH_BYTES: usize = 256;

/// Split a statement range out of the block it was measured against.
fn statement<'a>(block: &'a [u8], ranges: &[(u16, u16)], index: usize) -> &'a [u8] {
    let (start, end) = ranges[index];
    &block[start as usize..end as usize]
}

/// Take the statement's keyword, advancing past it, or say what was missing.
fn take_keyword<'a>(
    ctx: &Context<'_>,
    block: &'a [u8],
    ranges: &[(u16, u16)],
    limit: usize,
    index: &mut usize,
    expected: &str,
) -> Option<&'a [u8]> {
    if *index >= limit {
        ctx.out(b"shell: expected ");
        ctx.out(expected.as_bytes());
        ctx.out(b"\n");
        return None;
    }
    let current = statement(block, ranges, *index);
    match crate::language::keyword(current) {
        Some((word, rest)) if word == expected => {
            *index += 1;
            Some(rest)
        }
        _ => {
            ctx.out(b"shell: expected ");
            ctx.out(expected.as_bytes());
            ctx.out(b"\n");
            None
        }
    }
}

/// Find the next stop keyword at nesting depth zero.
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
pub fn run_line(ctx: &mut Context<'_>, line: &[u8]) -> bool {
    let mut ranges = [(0u16, 0u16); crate::language::MAX_STATEMENTS];
    let count = crate::language::split_statements(line, &mut ranges);
    let mut index = 0usize;
    eval_range(line, &ranges[..count], &mut index, count, ctx, 0)
}

/// Execute the statements between `index` and `limit`.
fn eval_range(
    block: &[u8],
    ranges: &[(u16, u16)],
    index: &mut usize,
    limit: usize,
    ctx: &mut Context<'_>,
    depth: usize,
) -> bool {
    if depth > 8 {
        ctx.out(b"shell: blocks nested too deep\n");
        return false;
    }
    let mut status = true;
    while *index < limit {
        let current = statement(block, ranges, *index);
        if let Some((keyword, rest)) = crate::language::keyword(current) {
            status = match keyword {
                "if" => eval_if(block, ranges, index, limit, rest, ctx, depth),
                "for" => eval_for(block, ranges, index, limit, rest, ctx, depth),
                "while" => eval_while(block, ranges, index, limit, rest, false, ctx, depth),
                "until" => eval_while(block, ranges, index, limit, rest, true, ctx, depth),
                _ => {
                    ctx.out(b"shell: unexpected ");
                    ctx.out(keyword.as_bytes());
                    ctx.out(b"\n");
                    *index += 1;
                    false
                }
            };
        } else {
            *index += 1;
            status = run_simple_line(current, ctx);
        }
        crate::language::state().last_status = status;
    }
    status
}

/// Execute one `if` / `elif` / `else` / `fi` construct.
#[inline(never)]
fn eval_if(
    block: &[u8],
    ranges: &[(u16, u16)],
    index: &mut usize,
    limit: usize,
    condition: &[u8],
    ctx: &mut Context<'_>,
    depth: usize,
) -> bool {
    if condition.is_empty() {
        ctx.out(b"shell: if needs a condition\n");
        *index += 1;
        return false;
    }
    *index += 1;
    let Some(then_rest) = take_keyword(ctx, block, ranges, limit, index, "then") else {
        return false;
    };
    let condition_ok = run_simple_line(condition, ctx);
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
                status = run_simple_line(rest, ctx);
                crate::language::state().last_status = status;
            }
            let mut cursor = *index;
            status = eval_range(block, ranges, &mut cursor, stop, ctx, depth + 1);
        }
        *index = stop;
        if *index >= limit {
            ctx.out(b"shell: if needs fi\n");
            return false;
        }
        let current = statement(block, ranges, *index);
        let Some((keyword, rest)) = crate::language::keyword(current) else {
            ctx.out(b"shell: if needs fi\n");
            return false;
        };
        match keyword {
            "elif" => {
                *index += 1;
                let Some(elif_rest) = take_keyword(ctx, block, ranges, limit, index, "then") else {
                    return false;
                };
                if !taken {
                    let ok = !rest.is_empty() && run_simple_line(rest, ctx);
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
                        status = run_simple_line(rest, ctx);
                        crate::language::state().last_status = status;
                    }
                    let mut cursor = *index;
                    status = eval_range(block, ranges, &mut cursor, stop2, ctx, depth + 1);
                }
                *index = stop2;
                if *index >= limit
                    || !matches!(
                        crate::language::keyword(statement(block, ranges, *index)),
                        Some(("fi", _))
                    )
                {
                    ctx.out(b"shell: if needs fi\n");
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
                ctx.out(b"shell: if needs fi\n");
                return false;
            }
        }
    }
}

/// Execute one `for <name> in <words>; do ...; done` construct.
#[inline(never)]
fn eval_for(
    block: &[u8],
    ranges: &[(u16, u16)],
    index: &mut usize,
    limit: usize,
    header: &[u8],
    ctx: &mut Context<'_>,
    depth: usize,
) -> bool {
    *index += 1;
    let mut end = 0usize;
    while end < header.len() && header[end] != b' ' && header[end] != b'\t' {
        end += 1;
    }
    if end == 0 {
        ctx.out(b"shell: for needs a name\n");
        return false;
    }
    let name = &header[..end];
    if !crate::language::valid_name(name) {
        ctx.out(b"shell: invalid for name\n");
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
            ctx.out(b"shell: for expects in\n");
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
                ctx.out(b"shell: line too long after expansion\n");
                return false;
            }
        }
    }
    let Some(do_rest) = take_keyword(ctx, block, ranges, limit, index, "do") else {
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
                ctx.out(b"shell: cannot set variable\n");
                status = false;
                break;
            }
            status = run_for_body(block, ranges, body_start, stop, do_rest, ctx, depth);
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
                ctx.out(b"shell: cannot set variable\n");
                status = false;
                break;
            }
            status = run_for_body(block, ranges, body_start, stop, do_rest, ctx, depth);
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
        ctx.out(b"shell: for needs done\n");
        return false;
    }
    *index += 1;
    status
}

/// Run a `for` body once, including any inline `do` command.
fn run_for_body(
    block: &[u8],
    ranges: &[(u16, u16)],
    body_start: usize,
    body_end: usize,
    do_rest: &[u8],
    ctx: &mut Context<'_>,
    depth: usize,
) -> bool {
    let mut status = true;
    if !do_rest.is_empty() {
        status = run_simple_line(do_rest, ctx);
        crate::language::state().last_status = status;
    }
    let mut cursor = body_start;
    let body_status = eval_range(block, ranges, &mut cursor, body_end, ctx, depth + 1);
    if body_start < body_end {
        body_status
    } else {
        status
    }
}

/// Execute one `while` or `until` loop.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn eval_while(
    block: &[u8],
    ranges: &[(u16, u16)],
    index: &mut usize,
    limit: usize,
    condition: &[u8],
    until: bool,
    ctx: &mut Context<'_>,
    depth: usize,
) -> bool {
    if condition.is_empty() {
        ctx.out(b"shell: loop needs a condition\n");
        *index += 1;
        return false;
    }
    *index += 1;
    let Some(do_rest) = take_keyword(ctx, block, ranges, limit, index, "do") else {
        return false;
    };
    let body_start = *index;
    let stop = find_stop(block, ranges, body_start, limit, &["done"]);
    let mut status = true;
    let mut rounds = 0usize;
    loop {
        let ok = run_simple_line(condition, ctx);
        crate::language::state().last_status = ok;
        let go = if until { !ok } else { ok };
        if !go {
            break;
        }
        rounds += 1;
        if rounds > 512 {
            ctx.out(b"shell: loop limit reached\n");
            status = false;
            break;
        }
        if !do_rest.is_empty() {
            status = run_simple_line(do_rest, ctx);
            crate::language::state().last_status = status;
        }
        let mut cursor = body_start;
        let body_status = eval_range(block, ranges, &mut cursor, stop, ctx, depth + 1);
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
        ctx.out(b"shell: loop needs done\n");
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
fn run_simple_line(line: &[u8], ctx: &mut Context<'_>) -> bool {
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
            status = run_segment(ctx, segment);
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

/// Append bytes to an output buffer, refusing to overflow.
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
fn append_globbed(
    ctx: &Context<'_>,
    word: &[u8],
    out: &mut [u8],
    written: &mut usize,
) -> Option<()> {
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
    let mut name = [0u8; 64];
    let mut index = 0usize;
    let mut matched = false;
    let saved = *written;
    while let ReadDir::Entry { len, .. } = ctx.sys.read_dir(dir_bytes, index, &mut name) {
        let entry_name = &name[..len];
        if crate::glob::matches(pattern, entry_name) {
            if matched {
                append_bytes(out, written, b" ")?;
            }
            append_bytes(out, written, prefix)?;
            append_bytes(out, written, entry_name)?;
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
fn glob_expand(ctx: &Context<'_>, line: &[u8], out: &mut [u8]) -> Option<usize> {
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
            append_globbed(ctx, word, out, &mut written)?;
        }
    }
    Some(written)
}

/// Run one command line: a pipe, or one command with its redirections.
///
/// The parse names the command segment, which the tokenizer then splits into
/// words; the two buffers are one line's and reused.  The redirections are
/// opened before the command runs, so a path the filesystem refuses is a line
/// that runs nothing.  The command receives a child context whose input and
/// output are the descriptors the line chose.
#[inline(never)]
fn run_segment(ctx: &mut Context<'_>, line: &[u8]) -> bool {
    if line.is_empty() {
        return true;
    }
    let mut aliased = vec![0u8; 128];
    let mut expanded = vec![0u8; 128];
    let source = match crate::language::state().alias_expand(line, &mut aliased) {
        Some(length) => &aliased[..length],
        None => line,
    };
    let line = match crate::language::state().expand(source, &mut expanded) {
        Some(length) => &expanded[..length],
        None => {
            ctx.out(b"shell: line too long after expansion\n");
            return false;
        }
    };
    if line.is_empty() {
        return true;
    }
    let line = match glob_expand(ctx, line, &mut aliased) {
        Some(length) => &aliased[..length],
        None => {
            ctx.out(b"shell: line too long after glob\n");
            return false;
        }
    };
    if line.is_empty() {
        return true;
    }
    match crate::line::split_pipe(line) {
        Ok(Some(stages)) => return run_pipe(ctx, &stages),
        Ok(None) => {}
        Err(error) => {
            ctx.out(error.message());
            ctx.out(b"\n");
            return false;
        }
    }

    let mut words = vec![0u8; crate::line::WORDS_BYTES];
    let mut path = vec![0u8; PATH_BYTES];
    let parsed = match crate::line::parse(line, &mut words, &mut path) {
        Ok(parsed) => parsed,
        Err(error) => {
            ctx.out(error.message());
            ctx.out(b"\n");
            return false;
        }
    };
    let (spans, argc) = match crate::line::tokenize(&line[..parsed.command_end], &mut words) {
        Ok(answer) => answer,
        Err(error) => {
            ctx.out(error.message());
            ctx.out(b"\n");
            return false;
        }
    };
    let mut argv: alloc::vec::Vec<&[u8]> = vec![&[][..]; crate::line::MAX_ARGV];
    for index in 0..argc {
        argv[index] = &words[spans[index].clone()];
    }

    let opened = if parsed.output.is_empty() {
        Output::Console
    } else {
        match ctx
            .sys
            .open_write(&path[parsed.output.clone()], parsed.appending)
        {
            Some(descriptor) => Output::Descriptor(descriptor),
            None => {
                ctx.out(b"shell: cannot write ");
                ctx.out(&path[parsed.output]);
                ctx.out(b"\n");
                return false;
            }
        }
    };
    let mut input = None;
    let mut refused = false;
    if !parsed.input.is_empty() {
        match ctx.sys.open_read(&path[parsed.input.clone()]) {
            Some(descriptor) => input = Some(descriptor),
            None => refused = true,
        }
        if refused {
            ctx.out(b"shell: cannot read ");
            ctx.out(&path[parsed.input]);
            ctx.out(b"\n");
            if let Output::Descriptor(descriptor) = opened {
                ctx.sys.close(descriptor);
            }
            return false;
        }
    }

    let worked = {
        let mut child = ctx.child(input, opened);
        crate::commands::dispatch(&mut child, &argv[..argc]).succeeded()
    };
    if let Output::Descriptor(descriptor) = opened {
        ctx.sys.close(descriptor);
    }
    if let Some(descriptor) = input {
        ctx.sys.close(descriptor);
    }
    worked
}

/// Run a line that named one or more `|`s: each stage's output becomes the
/// next stage's input, and records ride the context's structured channel
/// beside the bytes when the next stage reads them.
#[inline(never)]
fn run_pipe(ctx: &mut Context<'_>, stages: &[&[u8]]) -> bool {
    ctx.records.begin_pipe();
    let output = ctx.output;
    let mut input: Option<usize> = None;
    let mut worked = true;
    for (index, stage) in stages.iter().enumerate() {
        let stage = *stage;
        let last = index + 1 == stages.len();
        let mut words = vec![0u8; crate::line::WORDS_BYTES];
        let mut path = vec![0u8; PATH_BYTES];
        let parsed = match crate::line::parse(stage, &mut words, &mut path) {
            Ok(parsed) => parsed,
            Err(error) => {
                ctx.out(error.message());
                ctx.out(b"\n");
                worked = false;
                break;
            }
        };
        if !parsed.output.is_empty() || !parsed.input.is_empty() {
            ctx.out(b"shell: a pipe carries a command, and a redirection names another\n");
            worked = false;
            break;
        }
        let (spans, argc) = match crate::line::tokenize(&stage[..parsed.command_end], &mut words) {
            Ok(answer) => answer,
            Err(error) => {
                ctx.out(error.message());
                ctx.out(b"\n");
                worked = false;
                break;
            }
        };
        let mut argv: alloc::vec::Vec<&[u8]> = vec![&[][..]; crate::line::MAX_ARGV];
        for at in 0..argc {
            argv[at] = &words[spans[at].clone()];
        }
        let next_structured = !last && next_stage_reads_records(stages[index + 1]);
        ctx.records.set_next_structured(next_structured);
        let (stage_input, stage_output, next_read) = if last {
            (input, output, None)
        } else {
            let Some((read_end, write_end)) = ctx.sys.pipe() else {
                ctx.out(b"shell: cannot make a pipe\n");
                worked = false;
                break;
            };
            (input, Output::Descriptor(write_end), Some(read_end))
        };
        worked = {
            let mut child = ctx.child(stage_input, stage_output);
            crate::commands::dispatch(&mut child, &argv[..argc]).succeeded()
        };
        if let Output::Descriptor(write_end) = stage_output {
            ctx.sys.close(write_end);
        }
        if let Some(read_end) = input {
            ctx.sys.close(read_end);
        }
        input = next_read;
    }
    if let Some(read_end) = input {
        ctx.sys.close(read_end);
    }
    ctx.records.end_pipe();
    worked
}

/// Whether a stage's command reads the structured channel instead of bytes.
///
/// These are the commands that take a record set from the context; every
/// other command reads its input descriptor, so a record producer before one
/// of them renders text rather than leaving the pipe empty.
fn next_stage_reads_records(stage: &[u8]) -> bool {
    let mut words = [0u8; crate::line::WORDS_BYTES];
    let Ok((spans, argc)) = crate::line::tokenize(stage, &mut words) else {
        return false;
    };
    if argc == 0 {
        return false;
    }
    matches!(
        &words[spans[0].clone()],
        b"where" | b"select" | b"count" | b"format" | b"sort"
    )
}
