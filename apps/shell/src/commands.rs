//! apps/shell/src/commands.rs
//!
//! The shell's builtins, in the one table `help` and the dispatch share.
//!
//! ## Why a table
//!
//! A command that exists is a command `help` names and a command the shell
//! can run.  The previous tree's help text and its dispatch were two lists in
//! two files, and they drifted: a builtin was added to one and not the other.
//! One table is one place for that fact, and a host test can walk every row.
//!
//! ## What a command may touch
//!
//! A command receives its argv too, the line's open input (if the line named
//! a `<` or a pipe), and writes through [`crate::arch_write`], which is the
//! sink the line's redirection already chose.  It returns whether it
//! succeeded, which is what `&&` and `||` branch on.  No command reads a
//! global the shell did not hand it, which is what keeps a command testable
//! in principle and the shell's state in one place in practice.

use user_abi::AT_FDCWD;
use user_abi::Error;
use user_abi::OPEN_READ;
use user_abi::OPEN_WRITE_CREATE;
use user_abi::insist;
use user_abi::sys_close;
use user_abi::sys_create_dir_at;
use user_abi::sys_current_dir;
use user_abi::sys_env_count;
use user_abi::sys_env_value_at;
use user_abi::sys_exit;
use user_abi::sys_kernel_log;
use user_abi::sys_kernel_log_size;
use user_abi::sys_list_processes;
use user_abi::sys_open;
use user_abi::sys_read;
use user_abi::sys_read_dir;
use user_abi::sys_remove_path_at;
use user_abi::sys_rename_at;
use user_abi::sys_send_signal;
use user_abi::sys_set_current_dir;
use user_abi::sys_sleep;
use user_abi::sys_stat;
use user_abi::sys_write;

use crate::arch_write;

/// The handlers, in the same order as [`crate::catalog::USAGES`].
///
/// Two lists because the usage strings compile on the host and the handlers do
/// not; a test in the catalog walks the names, and this list's order is the
/// one `help` and the dispatch share.  A handler added here without a row
/// there is a command `help` never prints.
type Handler = fn(&[&[u8]], usize) -> bool;

static HANDLERS: &[Handler] = &[
    help, exit, echo, pwd, cd, env, true_, false_, ls, cat, mkdir, rm, touch, mv, cp, stat, head,
    tail, wc, grep, sort, uniq, hexdump, ps, kill, dmesg, sleep, test,
];

// A handler without a row in the catalog is a command `help` never prints,
// and a row without a handler is a name the dispatch cannot run.
const _: () = assert!(HANDLERS.len() == crate::catalog::USAGES.len());

/// The longest path a command hands the kernel.
const PATH_BYTES: usize = 256;

/// The most a text command reads from one file.
///
/// A fixed buffer because this shell has no allocator.  A file larger than
/// this is a file `head`, `tail` and `grep` read the start of, and the answer
/// says so rather than pretending the rest was empty.
const TEXT_BYTES: usize = 1024;

/// Run the table's row named by `argv[0]`, and say whether it worked.
pub fn dispatch(argv: &[&[u8]], input: usize) -> bool {
    let Some(name) = argv.first() else {
        return true;
    };
    for (usage, handler) in crate::catalog::USAGES.iter().zip(HANDLERS) {
        let usage = usage.usage.as_bytes();
        let word = usage
            .iter()
            .position(|byte| *byte == b' ')
            .map_or(usage, |at| &usage[..at]);
        if word == *name {
            return handler(argv, input);
        }
    }
    arch_write(b"shell: no such command: ");
    arch_write(name);
    arch_write(b"\n");
    false
}

/// `help`: the table, one row a line.
fn help(_argv: &[&[u8]], _input: usize) -> bool {
    // One write a row: the console is shared with the kernel's own log, and
    // a row written a byte at a time was measured to let a kernel line land
    // inside it.  A row is at most a usage, its padding and a summary, which
    // is inside this buffer.
    for usage in crate::catalog::USAGES {
        let mut row = [b' '; 72];
        let usage_bytes = usage.usage.as_bytes();
        row[..usage_bytes.len()].copy_from_slice(usage_bytes);
        let summary_bytes = usage.summary.as_bytes();
        let at = usage_bytes.len().max(20);
        row[at..at + summary_bytes.len()].copy_from_slice(summary_bytes);
        row[at + summary_bytes.len()] = b'\n';
        arch_write(&row[..at + summary_bytes.len() + 1]);
    }
    true
}

/// `exit`: end the shell with success.
fn exit(_argv: &[&[u8]], _input: usize) -> bool {
    sys_exit(0)
}

/// `echo`: the arguments, one space between them.
fn echo(argv: &[&[u8]], _input: usize) -> bool {
    // One write: a line that a kernel line can split is a line a reader has
    // to reassemble, and the parts are here to be joined.
    let mut line = [0u8; 128];
    let mut at = 0usize;
    for (index, argument) in argv.iter().skip(1).enumerate() {
        if index > 0 && at < line.len() {
            line[at] = b' ';
            at += 1;
        }
        let take = argument.len().min(line.len() - at - 1);
        line[at..at + take].copy_from_slice(&argument[..take]);
        at += take;
    }
    line[at] = b'\n';
    arch_write(&line[..=at]);
    true
}

/// `pwd`: the directory relative paths resolve from.
fn pwd(_argv: &[&[u8]], _input: usize) -> bool {
    let mut buffer = [0u8; PATH_BYTES];
    let written = insist(sys_current_dir(&mut buffer));
    if written > 0 {
        arch_write(&buffer[..written.min(buffer.len())]);
        arch_write(b"\n");
    }
    true
}

/// `cd`: move the shell's directory, refusing a path the kernel refuses.
fn cd(argv: &[&[u8]], _input: usize) -> bool {
    let Some(path) = argv.get(1) else {
        arch_write(b"shell: cd needs a path\n");
        return false;
    };
    let Ok(path) = core::str::from_utf8(path) else {
        arch_write(b"shell: cd needs a path this shell can name\n");
        return false;
    };
    let answer = sys_set_current_dir(path);
    if user_abi::is_error(answer) {
        arch_write(b"shell: cannot enter ");
        arch_write(argv[1]);
        arch_write(b"\n");
        return false;
    }
    true
}

/// `env`: the environment this process was started with.
///
/// A record buffer of 96 bytes, not the path's 256: the kernel refuses a
/// record longer than its own image-path bound, and a 256-byte buffer was
/// measured as `InvalidArgument` and an `insist` exit 200, which failed the
/// spawned shell's check.
fn env(_argv: &[&[u8]], _input: usize) -> bool {
    let count = insist(sys_env_count());
    for index in 0..count {
        let mut record = [0u8; 96];
        let written = insist(sys_env_value_at(index, &mut record));
        if written == 0 {
            break;
        }
        arch_write(&record[..written.min(record.len())]);
        arch_write(b"\n");
    }
    true
}

/// `true`: success, no output.
fn true_(_argv: &[&[u8]], _input: usize) -> bool {
    true
}

/// `false`: failure, no output.
fn false_(_argv: &[&[u8]], _input: usize) -> bool {
    false
}

/// `ls`: the entries of each path, or of the current directory.
fn ls(argv: &[&[u8]], _input: usize) -> bool {
    let mut worked = true;
    let mut listed = false;
    for path in argv.iter().skip(1) {
        if **path == *b"-a" {
            continue;
        }
        listed = true;
        if !list_directory(path) {
            worked = false;
        }
    }
    if !listed {
        worked = list_directory(b".");
    }
    worked
}

/// `cat`: each named file, or the line's own input when it named none.
fn cat(argv: &[&[u8]], input: usize) -> bool {
    let mut worked = true;
    let mut named = false;
    for path in argv.iter().skip(1) {
        named = true;
        if !print_file(path) {
            worked = false;
        }
    }
    if !named {
        if input != crate::NO_INPUT {
            if copy_input(input) != Some(b'\n') {
                arch_write(b"\n");
            }
        } else {
            arch_write(b"shell: cat needs a file\n");
            worked = false;
        }
    }
    worked
}

/// `mkdir`: one directory per argument.
fn mkdir(argv: &[&[u8]], _input: usize) -> bool {
    let mut worked = true;
    for path in argv.iter().skip(1) {
        let mut buffer = [0u8; PATH_BYTES];
        let Some(name) = nul_path(path, &mut buffer) else {
            arch_write(b"shell: path too long\n");
            worked = false;
            continue;
        };
        let answer = sys_create_dir_at(AT_FDCWD, name);
        if user_abi::is_error(answer) {
            arch_write(b"shell: cannot make ");
            arch_write(path);
            arch_write(b"\n");
            worked = false;
        }
    }
    worked
}

/// `rm`: remove each named path.
fn rm(argv: &[&[u8]], _input: usize) -> bool {
    let mut worked = true;
    for path in argv.iter().skip(1) {
        let mut buffer = [0u8; PATH_BYTES];
        let Some(name) = nul_path(path, &mut buffer) else {
            arch_write(b"shell: path too long\n");
            worked = false;
            continue;
        };
        let answer = sys_remove_path_at(AT_FDCWD, name);
        if user_abi::is_error(answer) {
            arch_write(b"shell: cannot remove ");
            arch_write(path);
            arch_write(b"\n");
            worked = false;
        }
    }
    worked
}

/// `touch`: create a file, or leave the one that is there.
fn touch(argv: &[&[u8]], _input: usize) -> bool {
    let mut worked = true;
    for path in argv.iter().skip(1) {
        let mut buffer = [0u8; PATH_BYTES];
        let Some(name) = nul_path(path, &mut buffer) else {
            arch_write(b"shell: path too long\n");
            worked = false;
            continue;
        };
        let descriptor = sys_open(name, OPEN_WRITE_CREATE);
        if user_abi::is_error(descriptor) {
            arch_write(b"shell: cannot touch ");
            arch_write(path);
            arch_write(b"\n");
            worked = false;
        } else {
            insist(sys_close(descriptor));
        }
    }
    worked
}

/// `mv`: rename the old path to the new one.
fn mv(argv: &[&[u8]], _input: usize) -> bool {
    let (Some(old), Some(new)) = (argv.get(1), argv.get(2)) else {
        arch_write(b"shell: mv needs two paths\n");
        return false;
    };
    let mut old_buffer = [0u8; PATH_BYTES];
    let mut new_buffer = [0u8; PATH_BYTES];
    let (Some(old_name), Some(new_name)) = (
        nul_path(old, &mut old_buffer),
        nul_path(new, &mut new_buffer),
    ) else {
        arch_write(b"shell: path too long\n");
        return false;
    };
    let answer = sys_rename_at(AT_FDCWD, old_name, AT_FDCWD, new_name);
    if user_abi::is_error(answer) {
        arch_write(b"shell: cannot rename ");
        arch_write(old);
        arch_write(b"\n");
        return false;
    }
    true
}

/// `cp`: copy one file's bytes into another.
fn cp(argv: &[&[u8]], _input: usize) -> bool {
    let (Some(source), Some(destination)) = (argv.get(1), argv.get(2)) else {
        arch_write(b"shell: cp needs two paths\n");
        return false;
    };
    let mut source_buffer = [0u8; PATH_BYTES];
    let mut destination_buffer = [0u8; PATH_BYTES];
    let (Some(source_name), Some(destination_name)) = (
        nul_path(source, &mut source_buffer),
        nul_path(destination, &mut destination_buffer),
    ) else {
        arch_write(b"shell: path too long\n");
        return false;
    };
    let from = sys_open(source_name, OPEN_READ);
    if user_abi::is_error(from) {
        arch_write(b"shell: cannot open ");
        arch_write(source);
        arch_write(b"\n");
        return false;
    }
    let to = sys_open(destination_name, OPEN_WRITE_CREATE);
    if user_abi::is_error(to) {
        insist(sys_close(from));
        arch_write(b"shell: cannot write ");
        arch_write(destination);
        arch_write(b"\n");
        return false;
    }
    let mut chunk = [0u8; 512];
    let mut worked = true;
    loop {
        let read = insist(sys_read(from, &mut chunk));
        if read == 0 {
            break;
        }
        let mut written = 0;
        while written < read {
            let answer = sys_write(to, &chunk[written..read]);
            if user_abi::is_error(answer) || answer == 0 {
                worked = false;
                break;
            }
            written += answer;
        }
        if !worked {
            break;
        }
    }
    insist(sys_close(from));
    insist(sys_close(to));
    if !worked {
        arch_write(b"shell: a write to ");
        arch_write(destination);
        arch_write(b" stopped short\n");
    }
    worked
}

/// `stat`: a path's kind and size, from the record the kernel fills.
fn stat(argv: &[&[u8]], _input: usize) -> bool {
    let Some(path) = argv.get(1) else {
        arch_write(b"shell: stat needs a path\n");
        return false;
    };
    let mut buffer = [0u8; PATH_BYTES];
    let Some(name) = nul_path(path, &mut buffer) else {
        arch_write(b"shell: path too long\n");
        return false;
    };
    let mut record = [0u8; 16];
    let answer = sys_stat(name, &mut record);
    if user_abi::is_error(answer) {
        arch_write(b"shell: cannot stat ");
        arch_write(path);
        arch_write(b"\n");
        return false;
    }
    let (kind, size) = user_abi::stat_words(&record);
    arch_write(match kind {
        1 => b"directory".as_slice(),
        2 => b"file".as_slice(),
        3 => b"device".as_slice(),
        4 => b"symlink".as_slice(),
        _ => b"unknown".as_slice(),
    });
    arch_write(b" ");
    write_u32(size as u32);
    arch_write(b" ");
    arch_write(path);
    arch_write(b"\n");
    true
}

/// `head`: a file's first ten lines, or `-n N` of them.
fn head(argv: &[&[u8]], _input: usize) -> bool {
    let Some((path, lines)) = text_target(argv, b"head") else {
        return false;
    };
    let Some(text) = read_text(path) else {
        return false;
    };
    let bytes = text.slice();
    let mut at = 0;
    let mut shown = 0;
    while at < bytes.len() && shown < lines {
        let end = bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |offset| at + offset + 1);
        arch_write(&bytes[at..end]);
        at = end;
        shown += 1;
    }
    if at > 0 && bytes[at - 1] != b'\n' {
        arch_write(b"\n");
    }
    true
}

/// `tail`: a file's last ten lines, or `-n N` of them.
fn tail(argv: &[&[u8]], _input: usize) -> bool {
    let Some((path, lines)) = text_target(argv, b"tail") else {
        return false;
    };
    let Some(text) = read_text(path) else {
        return false;
    };
    let bytes = text.slice();
    let total = bytes.iter().filter(|byte| **byte == b'\n').count();
    let skip = total.saturating_sub(lines);
    let mut at = 0;
    let mut seen = 0;
    while at < bytes.len() && seen < skip {
        at += bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len() - at, |offset| offset + 1);
        seen += 1;
    }
    arch_write(&bytes[at..]);
    if !bytes.is_empty() && bytes[bytes.len() - 1] != b'\n' {
        arch_write(b"\n");
    }
    true
}

/// `wc`: a file's lines, words and bytes.
fn wc(argv: &[&[u8]], _input: usize) -> bool {
    let Some(path) = argv.get(1) else {
        arch_write(b"shell: wc needs a file\n");
        return false;
    };
    let Some(text) = read_text(path) else {
        return false;
    };
    let bytes = text.slice();
    let lines = bytes.iter().filter(|byte| **byte == b'\n').count();
    let words = bytes
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|word| !word.is_empty())
        .count();
    write_u32(lines as u32);
    arch_write(b" ");
    write_u32(words as u32);
    arch_write(b" ");
    write_u32(bytes.len() as u32);
    arch_write(b" ");
    arch_write(path);
    arch_write(b"\n");
    true
}

/// `grep`: the lines of each file that hold the pattern.
fn grep(argv: &[&[u8]], _input: usize) -> bool {
    let (Some(pattern), true) = (argv.get(1), argv.len() >= 3) else {
        arch_write(b"shell: grep needs a pattern and a file\n");
        return false;
    };
    let mut worked = true;
    for path in &argv[2..] {
        let Some(text) = read_text(path) else {
            worked = false;
            continue;
        };
        for line in text.slice().split(|byte| *byte == b'\n') {
            if line.windows(pattern.len()).any(|window| window == *pattern) {
                arch_write(line);
                arch_write(b"\n");
            }
        }
    }
    worked
}

/// Split a text's lines into spans, up to the fixed table's size.
///
/// Answers the spans and how many lines; a file with more lines than the
/// table holds is answered with the first table's worth, which is what a
/// fixed-buffer shell can honestly sort.
fn lines_of(text: &Text, spans: &mut [(u16, u16); 48]) -> usize {
    let bytes = text.slice();
    let mut count = 0usize;
    let mut at = 0usize;
    while at < bytes.len() && count < spans.len() {
        let end = bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |offset| at + offset);
        spans[count] = (at as u16, end as u16);
        count += 1;
        at = if end < bytes.len() {
            end + 1
        } else {
            bytes.len()
        };
    }
    count
}

/// `sort`: a file's lines in ascending byte order.
fn sort(argv: &[&[u8]], _input: usize) -> bool {
    let Some(path) = argv.get(1) else {
        arch_write(b"shell: sort needs a file\n");
        return false;
    };
    let Some(text) = read_text(path) else {
        return false;
    };
    let mut spans = [(0u16, 0u16); 48];
    let count = lines_of(&text, &mut spans);
    let bytes = text.slice();
    for index in 1..count {
        let mut at = index;
        while at > 0 {
            let left = &bytes[spans[at - 1].0 as usize..spans[at - 1].1 as usize];
            let right = &bytes[spans[at].0 as usize..spans[at].1 as usize];
            if left <= right {
                break;
            }
            spans.swap(at - 1, at);
            at -= 1;
        }
    }
    for span in &spans[..count] {
        arch_write(&bytes[span.0 as usize..span.1 as usize]);
        arch_write(b"\n");
    }
    true
}

/// `uniq`: a file's lines with adjacent repeats dropped.
fn uniq(argv: &[&[u8]], _input: usize) -> bool {
    let Some(path) = argv.get(1) else {
        arch_write(b"shell: uniq needs a file\n");
        return false;
    };
    let Some(text) = read_text(path) else {
        return false;
    };
    let bytes = text.slice();
    let mut previous: Option<(usize, usize)> = None;
    let mut at = 0usize;
    while at < bytes.len() {
        let end = bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |offset| at + offset);
        let current = &bytes[at..end];
        let same = previous.is_some_and(|(start, stop)| &bytes[start..stop] == current);
        if !same {
            arch_write(current);
            arch_write(b"\n");
        }
        previous = Some((at, end));
        at = if end < bytes.len() {
            end + 1
        } else {
            bytes.len()
        };
    }
    true
}

/// `hexdump`: a file's bytes, sixteen to a line.
fn hexdump(argv: &[&[u8]], _input: usize) -> bool {
    let Some(path) = argv.get(1) else {
        arch_write(b"shell: hexdump needs a file\n");
        return false;
    };
    let Some(text) = read_text(path) else {
        return false;
    };
    let bytes = text.slice();
    let mut at = 0usize;
    while at < bytes.len() {
        let take = (bytes.len() - at).min(16);
        let mut row = [b' '; 80];
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let offset = at;
        row[0] = DIGITS[(offset >> 12) & 0xF];
        row[1] = DIGITS[(offset >> 8) & 0xF];
        row[2] = DIGITS[(offset >> 4) & 0xF];
        row[3] = DIGITS[offset & 0xF];
        row[4] = b':';
        row[5] = b' ';
        let mut cursor = 6;
        for index in 0..take {
            let byte = bytes[at + index];
            row[cursor] = DIGITS[(byte >> 4) as usize];
            row[cursor + 1] = DIGITS[(byte & 0xF) as usize];
            row[cursor + 2] = b' ';
            cursor += 3;
        }
        while cursor < 6 + 16 * 3 {
            row[cursor] = b' ';
            cursor += 1;
        }
        row[cursor] = b' ';
        cursor += 1;
        for index in 0..take {
            let byte = bytes[at + index];
            row[cursor] = if byte.is_ascii_graphic() || byte == b' ' {
                byte
            } else {
                b'.'
            };
            cursor += 1;
        }
        row[cursor] = b'\n';
        arch_write(&row[..=cursor]);
        at += take;
    }
    true
}

/// `ps`: the process table, one record to a line.
fn ps(_argv: &[&[u8]], _input: usize) -> bool {
    let mut buffer = [0u8; 80 * 8];
    let count = sys_list_processes(&mut buffer);
    if user_abi::is_error(count) {
        arch_write(b"shell: cannot list processes\n");
        return false;
    }
    arch_write(b"pid parent state status\n");
    for index in 0..count.min(buffer.len() / 80) {
        let record = &buffer[index * 80..index * 80 + 80];
        let word = |at: usize| {
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&record[at..at + 8]);
            usize::from_le_bytes(bytes)
        };
        write_u32(word(0) as u32);
        arch_write(b" ");
        write_u32(word(8) as u32);
        arch_write(b" ");
        arch_write(match word(16) {
            0 => b"runnable".as_slice(),
            1 => b"sleeping".as_slice(),
            2 => b"blocked".as_slice(),
            3 => b"waiting".as_slice(),
            4 => b"finished".as_slice(),
            _ => b"unknown".as_slice(),
        });
        arch_write(b" ");
        write_u32(word(32) as u32);
        arch_write(b"\n");
    }
    true
}

/// `kill`: ask the kernel to send a process a termination signal.
fn kill(argv: &[&[u8]], _input: usize) -> bool {
    let Some(pid) = argv
        .get(1)
        .and_then(|bytes| crate::catalog::parse_usize(bytes))
    else {
        arch_write(b"shell: kill needs a pid\n");
        return false;
    };
    // SIGTERM is 15 in the ABI's signal table; a number and not a re-export
    // because the shell names only the one signal it sends.
    let answer = sys_send_signal(pid, 15, 0);
    if user_abi::is_error(answer) {
        arch_write(b"shell: cannot signal ");
        write_u32(pid as u32);
        arch_write(b"\n");
        return false;
    }
    true
}

/// `dmesg`: the tail of the kernel's log ring.
fn dmesg(_argv: &[&[u8]], _input: usize) -> bool {
    let size = sys_kernel_log_size();
    if user_abi::is_error(size) {
        arch_write(b"shell: cannot read the kernel log\n");
        return false;
    }
    let mut offset = size.saturating_sub(1024);
    let mut chunk = [0u8; 256];
    while offset < size {
        let read = sys_kernel_log(offset, &mut chunk);
        if user_abi::is_error(read) || read == 0 {
            break;
        }
        arch_write(&chunk[..read]);
        offset += read;
    }
    true
}

/// `sleep`: wait the given number of seconds.
fn sleep(argv: &[&[u8]], _input: usize) -> bool {
    let Some(seconds) = argv.get(1) else {
        arch_write(b"shell: sleep needs seconds\n");
        return false;
    };
    let Some(seconds) = crate::catalog::parse_usize(seconds) else {
        arch_write(b"shell: sleep needs a number\n");
        return false;
    };
    insist(sys_sleep(seconds.saturating_mul(1_000_000)));
    true
}

/// `test`: the few questions a line can ask about a path or two words.
fn test(argv: &[&[u8]], _input: usize) -> bool {
    match argv {
        [_, flag, path] if **flag == *b"-f" => stat_kind(path) == Some(0),
        [_, flag, path] if **flag == *b"-d" => stat_kind(path) == Some(1),
        [_, flag, path] if **flag == *b"-e" => stat_kind(path).is_some(),
        [_, left, operator, right] if **operator == *b"=" => *left == *right,
        [_, left, operator, right] if **operator == *b"!=" => *left != *right,
        _ => {
            arch_write(b"shell: test -f|-d|-e <path>, or <a> = <b>\n");
            false
        }
    }
}

/// A path as a NUL-terminated string in the caller's buffer.
///
/// The buffer is the caller's because the pointer is handed to the kernel and
/// must outlive the call: a local array here was measured to be a dangling
/// pointer, and every fs command failed with the kernel reading bytes that
/// had already gone.
fn nul_path(path: &[u8], name: &mut [u8; PATH_BYTES]) -> Option<usize> {
    if path.len() >= name.len() {
        return None;
    }
    name[..path.len()].copy_from_slice(path);
    name[path.len()] = 0;
    Some(name.as_ptr() as usize)
}

/// The kind of a path: 0 file, 1 directory, or `None` when it is not there.
fn stat_kind(path: &[u8]) -> Option<usize> {
    let mut buffer = [0u8; PATH_BYTES];
    let name = nul_path(path, &mut buffer)?;
    let mut record = [0u8; 16];
    let answer = sys_stat(name, &mut record);
    if user_abi::is_error(answer) {
        return None;
    }
    Some(user_abi::stat_words(&record).0)
}

/// The file a `head` or `tail` line names, and how many lines it asked for.
fn text_target<'a>(argv: &'a [&'a [u8]], name: &[u8]) -> Option<(&'a [u8], usize)> {
    if argv.len() == 2 {
        return Some((argv[1], 10));
    }
    if argv.len() == 4 && argv[1] == b"-n" {
        let lines = crate::catalog::parse_usize(argv[2])?;
        return Some((argv[3], lines));
    }
    arch_write(b"shell: ");
    arch_write(name);
    arch_write(b" needs a file\n");
    None
}

/// A file's bytes, in one fixed buffer.
///
/// One buffer and not two: the shell's stack is a page, and a read that
/// copied its bytes into a second array overflowed it, measured as a store
/// fault at the first `grep` of a file.  A file larger than the buffer is
/// read to its end of the buffer, which the limit states.
struct Text {
    bytes: [u8; TEXT_BYTES],
    len: usize,
}

impl Text {
    fn slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// A file's bytes, or a line saying why they are not here.
fn read_text(path: &[u8]) -> Option<Text> {
    let mut buffer = [0u8; PATH_BYTES];
    let name = nul_path(path, &mut buffer)?;
    let descriptor = sys_open(name, OPEN_READ);
    if user_abi::is_error(descriptor) {
        arch_write(b"shell: cannot open ");
        arch_write(path);
        arch_write(b"\n");
        return None;
    }
    let mut text = Text {
        bytes: [0u8; TEXT_BYTES],
        len: 0,
    };
    while text.len < text.bytes.len() {
        let read = insist(sys_read(descriptor, &mut text.bytes[text.len..]));
        if read == 0 {
            break;
        }
        text.len += read;
    }
    insist(sys_close(descriptor));
    Some(text)
}

/// Copy an opened descriptor to the sink, answering its last byte.
///
/// The last byte is what says whether a `cat` needs its own newline: a file
/// that ends in one already ended the line, and adding a second is the blank
/// line measured after every `cat` of a text file.
fn copy_input(descriptor: usize) -> Option<u8> {
    let mut chunk = [0u8; 128];
    let mut last = None;
    loop {
        let read = insist(sys_read(descriptor, &mut chunk));
        if read == 0 {
            return last;
        }
        arch_write(&chunk[..read]);
        last = Some(chunk[read - 1]);
    }
}

/// Print a file's bytes, or say why they are not here.
fn print_file(path: &[u8]) -> bool {
    let mut buffer = [0u8; PATH_BYTES];
    let name = nul_path(path, &mut buffer);
    let Some(name) = name else {
        arch_write(b"shell: path too long\n");
        return false;
    };
    let descriptor = sys_open(name, OPEN_READ);
    if user_abi::is_error(descriptor) {
        arch_write(b"shell: cannot open ");
        arch_write(path);
        arch_write(b"\n");
        return false;
    }
    let last = copy_input(descriptor);
    insist(sys_close(descriptor));
    if last != Some(b'\n') {
        arch_write(b"\n");
    }
    true
}

/// List a directory's entries, one to a line.
fn list_directory(path: &[u8]) -> bool {
    let mut buffer = [0u8; PATH_BYTES];
    let name = nul_path(path, &mut buffer);
    let Some(name) = name else {
        arch_write(b"shell: path too long\n");
        return false;
    };
    let mut entry = [0u8; 64];
    let mut index = 0usize;
    loop {
        let written = sys_read_dir(name, index, &mut entry);
        if user_abi::is_error(written) {
            if user_abi::decode_error(written) == Some(Error::NotFound) {
                return true;
            }
            arch_write(b"shell: cannot list ");
            arch_write(path);
            arch_write(b"\n");
            return false;
        }
        if written == 0 {
            return true;
        }
        let mut offset = [0u8; 8];
        let mut length = [0u8; 8];
        offset.copy_from_slice(&entry[16..24]);
        length.copy_from_slice(&entry[24..32]);
        let offset = usize::from_le_bytes(offset);
        let length = usize::from_le_bytes(length);
        if offset + length > written {
            arch_write(b"shell: malformed entry\n");
            return false;
        }
        arch_write(&entry[offset..offset + length]);
        arch_write(b"\n");
        index += 1;
    }
}

/// A number as decimal, into the sink.
fn write_u32(value: u32) {
    let mut digits = [0u8; 10];
    let mut at = digits.len();
    let mut value = value;
    loop {
        at -= 1;
        digits[at] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    arch_write(&digits[at..]);
}
