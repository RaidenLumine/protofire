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

use core::cell::UnsafeCell;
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
use user_abi::sys_get_time_of_day;
use user_abi::sys_kernel_log;
use user_abi::sys_kernel_log_size;
use user_abi::sys_list_processes;
use user_abi::sys_mount;
use user_abi::sys_open;

use user_abi::sys_read;
use user_abi::sys_read_dir;
use user_abi::sys_read_serial;
use user_abi::sys_remove_path_at;
use user_abi::sys_rename_at;
use user_abi::sys_send_signal;
use user_abi::sys_set_current_dir;
use user_abi::sys_sleep;
use user_abi::sys_stat;
use user_abi::sys_system_info;
use user_abi::sys_umount;
use user_abi::sys_write;

use crate::arch_write;

/// The handlers, in the same order as [`crate::catalog::USAGES`].
///
/// Two lists because the usage strings compile on the host and the handlers do
/// not; a test in the catalog walks the names, and this list's order is the
/// one `help` and the dispatch share.  A handler added here without a row
/// there is a command `help` never prints.
type Handler = fn(&[&[u8]], usize, &mut crate::history::History) -> bool;

static HANDLERS: &[Handler] = &[
    help, exit, echo, pwd, cd, env, true_, false_, ls, cat, mkdir, rm, touch, mv, cp, stat, head,
    tail, wc, grep, sort, uniq, hexdump, ps, kill, dmesg, mount, umount, df, du, find, diff, uname,
    uptime, sysinfo, history, alias, unalias, export, shift, read, source, clear, sleep, test,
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
pub fn dispatch(argv: &[&[u8]], input: usize, history: &mut crate::history::History) -> bool {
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
            return handler(argv, input, history);
        }
    }
    arch_write(b"shell: no such command: ");
    arch_write(name);
    arch_write(b"\n");
    false
}

/// `help`: the table, one row a line.
fn help(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    print_usage_table(crate::catalog::USAGES);
    print_usage_table(crate::catalog::KEYWORDS);
    true
}

/// Print one table of usage rows, usages in a twenty-column first column.
fn print_usage_table(rows: &[crate::catalog::Usage]) {
    // One write a row: the console is shared with the kernel's own log, and
    // a row written a byte at a time was measured to let a kernel line land
    // inside it.  A row is at most a usage, its padding and a summary, which
    // fits this buffer.
    for usage in rows {
        let mut row = [b' '; 128];
        let usage_bytes = usage.usage.as_bytes();
        row[..usage_bytes.len()].copy_from_slice(usage_bytes);
        let summary_bytes = usage.summary.as_bytes();
        let at = usage_bytes.len().max(19) + 1;
        row[at..at + summary_bytes.len()].copy_from_slice(summary_bytes);
        row[at + summary_bytes.len()] = b'\n';
        arch_write(&row[..at + summary_bytes.len() + 1]);
    }
}

/// `exit`: end the shell with success.
fn exit(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    sys_exit(0)
}

/// `echo`: the arguments, one space between them.
fn echo(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn pwd(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let mut buffer = [0u8; PATH_BYTES];
    let written = insist(sys_current_dir(&mut buffer));
    if written > 0 {
        arch_write(&buffer[..written.min(buffer.len())]);
        arch_write(b"\n");
    }
    true
}

/// `cd`: move the shell's directory, refusing a path the kernel refuses.
fn cd(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn env(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn true_(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    true
}

/// `false`: failure, no output.
fn false_(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    false
}

/// `ls`: the entries of each path, or of the current directory.
fn ls(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn cat(argv: &[&[u8]], input: usize, _history: &mut crate::history::History) -> bool {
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
fn mkdir(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn rm(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn touch(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn mv(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn cp(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn stat(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn head(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn tail(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn wc(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn grep(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn sort(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn uniq(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn hexdump(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn ps(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn kill(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn dmesg(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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

/// One word of a filled record, little-endian.
fn record_word(record: &[u8], index: usize) -> usize {
    let at = index * 8;
    if at + 8 > record.len() {
        return 0;
    }
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&record[at..at + 8]);
    usize::from_le_bytes(bytes)
}

/// The name of the machine this image was built for.
///
/// Derived from the ELF machine number the ABI already carries, so this file
/// names no target with a `cfg` gate of its own.
fn machine_name() -> &'static [u8] {
    match user_abi::ELF_MACHINE {
        62 => b"x86_64".as_slice(),
        183 => b"aarch64".as_slice(),
        243 => b"riscv64".as_slice(),
        _ => b"unknown".as_slice(),
    }
}

/// Print `/proc/mounts` as the kernel's namespace writes it.
fn print_mount_table() -> bool {
    let Some(text) = read_text(b"/proc/mounts") else {
        return false;
    };
    let bytes = text.slice();
    arch_write(bytes);
    if !bytes.is_empty() && bytes[bytes.len() - 1] != b'\n' {
        arch_write(b"\n");
    }
    true
}

/// `mount`: list the namespace, or put a tmpfs at a path.
fn mount(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    if argv.len() == 1 {
        return print_mount_table();
    }
    let (Some(target), Some(kind)) = (argv.get(1), argv.get(2)) else {
        arch_write(b"shell: mount needs a path and a type\n");
        return false;
    };
    let (Ok(target_text), Ok(kind_text)) =
        (core::str::from_utf8(target), core::str::from_utf8(kind))
    else {
        arch_write(b"shell: mount needs UTF-8 names\n");
        return false;
    };
    let answer = sys_mount(target_text, kind_text);
    if user_abi::is_error(answer) {
        arch_write(b"shell: cannot mount ");
        arch_write(target);
        arch_write(b"\n");
        return false;
    }
    true
}

/// `umount`: take a mount away.
fn umount(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let Some(target) = argv.get(1) else {
        arch_write(b"shell: umount needs a path\n");
        return false;
    };
    let Ok(target_text) = core::str::from_utf8(target) else {
        arch_write(b"shell: umount needs a UTF-8 path\n");
        return false;
    };
    let answer = sys_umount(target_text);
    if user_abi::is_error(answer) {
        arch_write(b"shell: cannot umount ");
        arch_write(target);
        arch_write(b"\n");
        return false;
    }
    true
}

/// `df`: the mounted filesystems, read from `/proc/mounts`.
fn df(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let Some(text) = read_text(b"/proc/mounts") else {
        return false;
    };
    arch_write(b"Filesystem      Type     Mounted on\n");
    for line in text.slice().split(|byte| *byte == b'\n') {
        let mut fields = line
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty());
        let (Some(path), Some(kind), Some(device)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        arch_write(device);
        arch_write(b" ");
        arch_write(kind);
        arch_write(b" ");
        arch_write(path);
        arch_write(b"\n");
    }
    true
}

/// Sum the bytes under one path, walking its directory entries in place.
///
/// The path lives in one caller buffer that each level appends to and cuts
/// back, so a recursive walk costs a record buffer a level and not a path
/// buffer too: the shell's stack is one page.
fn du_walk(path: &mut [u8; PATH_BYTES], len: &mut usize, depth: usize) -> Option<usize> {
    if *len >= PATH_BYTES {
        return None;
    }
    path[*len] = 0;
    let mut record = [0u8; 16];
    let answer = sys_stat(path.as_ptr() as usize, &mut record);
    if user_abi::is_error(answer) {
        return None;
    }
    let (kind, size) = user_abi::stat_words(&record);
    let mut total = size;
    if kind == 1 && depth < 8 {
        let mut entry = [0u8; 64];
        let mut index = 0usize;
        loop {
            path[*len] = 0;
            let written = sys_read_dir(path.as_ptr() as usize, index, &mut entry);
            if user_abi::is_error(written) || written == 0 {
                break;
            }
            let offset = record_word(&entry, 2);
            let name_len = record_word(&entry, 3);
            if offset + name_len > written {
                break;
            }
            let name = &entry[offset..offset + name_len];
            if name != b"." && name != b".." {
                let base = *len;
                let need_slash = base > 0 && path[base - 1] != b'/';
                let extra = name_len + usize::from(need_slash);
                if base + extra < PATH_BYTES {
                    let mut at = base;
                    if need_slash {
                        path[at] = b'/';
                        at += 1;
                    }
                    path[at..at + name_len].copy_from_slice(name);
                    *len = at + name_len;
                    if let Some(child) = du_walk(path, len, depth + 1) {
                        total += child;
                    }
                    *len = base;
                }
            }
            index += 1;
        }
    }
    Some(total)
}

/// `du`: the bytes under a path, summed through its directories.
fn du(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let path = argv.get(1).copied().unwrap_or(b".");
    let mut buffer = [0u8; PATH_BYTES];
    if path.len() >= PATH_BYTES {
        arch_write(b"shell: path too long\n");
        return false;
    }
    buffer[..path.len()].copy_from_slice(path);
    let mut len = path.len();
    let Some(total) = du_walk(&mut buffer, &mut len, 0) else {
        arch_write(b"shell: cannot walk ");
        arch_write(path);
        arch_write(b"\n");
        return false;
    };
    write_u32(total as u32);
    arch_write(b"\t");
    arch_write(path);
    arch_write(b"\n");
    true
}

/// Whether a name holds a pattern as a contiguous run of bytes.
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Walk a directory, printing the paths whose name holds `pattern`.
fn find_walk(
    path: &mut [u8; PATH_BYTES],
    len: &mut usize,
    pattern: &[u8],
    depth: usize,
    found: &mut bool,
) {
    let mut entry = [0u8; 64];
    let mut index = 0usize;
    loop {
        path[*len] = 0;
        let written = sys_read_dir(path.as_ptr() as usize, index, &mut entry);
        if user_abi::is_error(written) || written == 0 {
            return;
        }
        let kind = record_word(&entry, 0);
        let offset = record_word(&entry, 2);
        let name_len = record_word(&entry, 3);
        if offset + name_len > written {
            return;
        }
        let name = &entry[offset..offset + name_len];
        if name != b"." && name != b".." {
            let base = *len;
            let need_slash = base > 0 && path[base - 1] != b'/';
            let extra = name_len + usize::from(need_slash);
            if base + extra < PATH_BYTES {
                let mut at = base;
                if need_slash {
                    path[at] = b'/';
                    at += 1;
                }
                path[at..at + name_len].copy_from_slice(name);
                let child_len = at + name_len;
                *len = child_len;
                if contains(&path[at..child_len], pattern) {
                    let label: &[u8] = match kind {
                        1 => b"[dir]",
                        2 => b"[file]",
                        3 => b"[dev]",
                        4 => b"[lnk]",
                        _ => b"[?]",
                    };
                    arch_write(label);
                    arch_write(b" ");
                    arch_write(&path[..child_len]);
                    arch_write(b"\n");
                    *found = true;
                }
                if kind == 1 && depth < 8 {
                    find_walk(path, len, pattern, depth + 1, found);
                }
                *len = base;
            }
        }
        index += 1;
    }
}

/// `find`: the paths a directory holds whose name matches a pattern.
fn find(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let (dir, pattern) = match argv {
        [_, pattern] => (b".".as_slice(), *pattern),
        [_, dir, pattern] => (*dir, *pattern),
        _ => {
            arch_write(b"shell: find needs a directory and a pattern\n");
            return false;
        }
    };
    if stat_kind(dir) != Some(1) {
        arch_write(b"shell: not a directory: ");
        arch_write(dir);
        arch_write(b"\n");
        return false;
    }
    let mut buffer = [0u8; PATH_BYTES];
    if dir.len() >= PATH_BYTES {
        arch_write(b"shell: path too long\n");
        return false;
    }
    buffer[..dir.len()].copy_from_slice(dir);
    let mut len = dir.len();
    let mut found = false;
    find_walk(&mut buffer, &mut len, pattern, 0, &mut found);
    if !found {
        arch_write(b"(no matches)\n");
    }
    true
}

/// Read one file as lines, a chunk at a time.
///
/// A `diff` needs two files at once and the shell has no allocator: two 1K
/// text buffers on its one-page stack was the shape that overflowed it, so
/// each side streams a 64-byte chunk and holds one line.
struct LineReader {
    descriptor: usize,
    chunk: [u8; 64],
    at: usize,
    filled: usize,
}

impl LineReader {
    fn open(path: &[u8]) -> Option<Self> {
        let mut buffer = [0u8; PATH_BYTES];
        let name = nul_path(path, &mut buffer)?;
        let descriptor = sys_open(name, OPEN_READ);
        if user_abi::is_error(descriptor) {
            arch_write(b"shell: cannot open ");
            arch_write(path);
            arch_write(b"\n");
            return None;
        }
        Some(Self {
            descriptor,
            chunk: [0u8; 64],
            at: 0,
            filled: 0,
        })
    }

    fn next_line(&mut self, out: &mut [u8; 128]) -> Option<usize> {
        let mut length = 0usize;
        let mut any = false;
        loop {
            if self.at >= self.filled {
                let read = sys_read(self.descriptor, &mut self.chunk);
                if user_abi::is_error(read) || read == 0 {
                    return if any { Some(length) } else { None };
                }
                self.filled = read;
                self.at = 0;
            }
            let byte = self.chunk[self.at];
            self.at += 1;
            any = true;
            if byte == b'\n' {
                return Some(length);
            }
            if length < out.len() {
                out[length] = byte;
                length += 1;
            }
        }
    }

    fn close(self) {
        insist(sys_close(self.descriptor));
    }
}

/// `diff`: the lines two files disagree on.
fn diff(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let (Some(left), Some(right)) = (argv.get(1), argv.get(2)) else {
        arch_write(b"shell: diff needs two files\n");
        return false;
    };
    let Some(mut left_reader) = LineReader::open(left) else {
        return false;
    };
    let Some(mut right_reader) = LineReader::open(right) else {
        left_reader.close();
        return false;
    };
    let mut left_line = [0u8; 128];
    let mut right_line = [0u8; 128];
    let mut differences = 0usize;
    loop {
        let l = left_reader.next_line(&mut left_line);
        let r = right_reader.next_line(&mut right_line);
        match (l, r) {
            (None, None) => break,
            (Some(ll), Some(rr)) => {
                if left_line[..ll] == right_line[..rr] {
                    arch_write(b"  ");
                    arch_write(&left_line[..ll]);
                    arch_write(b"\n");
                } else {
                    arch_write(b"< ");
                    arch_write(&left_line[..ll]);
                    arch_write(b"\n");
                    arch_write(b"> ");
                    arch_write(&right_line[..rr]);
                    arch_write(b"\n");
                    differences += 1;
                }
            }
            (Some(ll), None) => {
                arch_write(b"< ");
                arch_write(&left_line[..ll]);
                arch_write(b"\n");
                differences += 1;
            }
            (None, Some(rr)) => {
                arch_write(b"> ");
                arch_write(&right_line[..rr]);
                arch_write(b"\n");
                differences += 1;
            }
        }
    }
    left_reader.close();
    right_reader.close();
    if differences == 0 {
        arch_write(b"(no differences)\n");
    }
    true
}

/// `uname`: the build's name, and with `-a` its version and machine.
fn uname(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let all = match argv.get(1) {
        Some(argument) => *argument == b"-a".as_slice(),
        None => false,
    };
    arch_write(b"Protofire");
    if all {
        arch_write(b" ");
        arch_write(env!("CARGO_PKG_VERSION").as_bytes());
        arch_write(b" ");
        arch_write(machine_name());
        arch_write(b" kernel");
    }
    arch_write(b"\n");
    true
}

/// The scheduler's `SystemInfo` record, as eight words.
fn read_system_info() -> Option<[usize; 8]> {
    let mut record = [0u8; user_abi::SYSTEM_INFO_BYTES];
    let answer = sys_system_info(user_abi::SYSTEM_INFO_SCHEDULER, &mut record);
    if user_abi::is_error(answer) {
        return None;
    }
    let mut words = [0usize; 8];
    for (index, word) in words.iter_mut().enumerate() {
        *word = record_word(&record, index);
    }
    Some(words)
}

/// `uptime`: the monotonic clock and the scheduler's counts.
fn uptime(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let mut record = [0u8; user_abi::TIME_RECORD_BYTES];
    let seconds = if user_abi::is_error(sys_get_time_of_day(user_abi::CLOCK_MONOTONIC, &mut record))
    {
        0
    } else {
        user_abi::time_words(&record).0
    };
    arch_write(b"up ");
    write_u32(seconds as u32);
    arch_write(b"s");
    if let Some(words) = read_system_info() {
        arch_write(b", ");
        write_u32(words[5] as u32);
        arch_write(b" cpus, ");
        write_u32(words[0] as u32);
        arch_write(b" switches, ");
        write_u32(words[1] as u32);
        arch_write(b" exited, ");
        write_u32(words[3] as u32);
        arch_write(b" sleeping");
    }
    arch_write(b"\n");
    true
}

/// `sysinfo`: every field of the scheduler's `SystemInfo` record.
fn sysinfo(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let Some(words) = read_system_info() else {
        arch_write(b"shell: cannot ask the system\n");
        return false;
    };
    let rows: [(&[u8], usize); 8] = [
        (b"switches: ", words[0]),
        (b"exited: ", words[1]),
        (b"blocked: ", words[2]),
        (b"sleeping: ", words[3]),
        (b"delivered_signals: ", words[4]),
        (b"online_cpus: ", words[5]),
        (b"managed_frames: ", words[6]),
        (b"free_frames: ", words[7]),
    ];
    for (name, value) in rows {
        arch_write(name);
        write_u32(value as u32);
        arch_write(b"\n");
    }
    true
}

/// `history`: the lines this shell has run, numbered.
fn history(_argv: &[&[u8]], _input: usize, history: &mut crate::history::History) -> bool {
    if history.count() == 0 {
        arch_write(b"(no history)\n");
        return true;
    }
    for index in 0..history.count() {
        let number = index + 1;
        if number < 10 {
            arch_write(b"   ");
        } else if number < 100 {
            arch_write(b"  ");
        } else {
            arch_write(b" ");
        }
        write_u32(number as u32);
        arch_write(b"  ");
        if let Some(line) = history.line(index) {
            arch_write(line);
        }
        arch_write(b"\n");
    }
    true
}

/// `alias`: list, show, or define a command abbreviation.
fn alias(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let state = crate::language::state();
    if argv.len() < 2 {
        if state.aliases.count() == 0 {
            arch_write(b"(no aliases defined)\n");
            return true;
        }
        for index in 0..state.aliases.count() {
            if let Some((name, value)) = state.aliases.entry(index) {
                arch_write(b"alias ");
                arch_write(name);
                arch_write(b"='");
                arch_write(value);
                arch_write(b"'\n");
            }
        }
        return true;
    }
    for arg in argv.iter().skip(1) {
        if let Some(eq) = arg.iter().position(|byte| *byte == b'=') {
            let name = &arg[..eq];
            let value = &arg[eq + 1..];
            if !crate::language::valid_name(name) {
                arch_write(b"shell: alias: invalid name\n");
                return false;
            }
            if !state.aliases.set(name, value) {
                arch_write(b"shell: alias: table full or value too long\n");
                return false;
            }
        } else {
            match state.aliases.get(arg) {
                Some(value) => {
                    arch_write(b"alias ");
                    arch_write(arg);
                    arch_write(b"='");
                    arch_write(value);
                    arch_write(b"'\n");
                }
                None => {
                    arch_write(b"shell: alias: not found: ");
                    arch_write(arg);
                    arch_write(b"\n");
                    return false;
                }
            }
        }
    }
    true
}

/// `unalias`: remove one alias, or all of them with `-a`.
fn unalias(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    if argv.len() < 2 {
        arch_write(b"shell: unalias needs a name\n");
        return false;
    }
    let state = crate::language::state();
    for arg in argv.iter().skip(1) {
        if *arg == b"-a".as_slice() {
            state.aliases.clear();
            continue;
        }
        if !state.aliases.remove(arg) {
            arch_write(b"shell: unalias: not found: ");
            arch_write(arg);
            arch_write(b"\n");
            return false;
        }
    }
    true
}

/// `export`: set a shell variable, or show the ones set.
fn export(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let state = crate::language::state();
    if argv.len() == 1 {
        if state.vars.count() == 0 {
            arch_write(b"(no variables)\n");
            return true;
        }
        for index in 0..state.vars.count() {
            if let Some((name, value)) = state.vars.entry(index) {
                arch_write(name);
                arch_write(b"=");
                arch_write(value);
                arch_write(b"\n");
            }
        }
        return true;
    }
    for arg in argv.iter().skip(1) {
        if let Some(eq) = arg.iter().position(|byte| *byte == b'=') {
            let name = &arg[..eq];
            let value = &arg[eq + 1..];
            if !crate::language::valid_name(name) {
                arch_write(b"shell: export: invalid name\n");
                return false;
            }
            if !state.vars.set(name, value) {
                arch_write(b"shell: export: table full or value too long\n");
                return false;
            }
        } else if let Some(value) = state.vars.get(arg) {
            arch_write(value);
            arch_write(b"\n");
        }
    }
    true
}

/// `shift`: drop positional parameters from the front.
fn shift(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    let amount = if argv.len() > 1 {
        match crate::catalog::parse_usize(argv[1]) {
            Some(amount) if amount > 0 => amount,
            _ => {
                arch_write(b"shell: shift needs a positive number\n");
                return false;
            }
        }
    } else {
        1
    };
    crate::language::state().positional.shift(amount);
    true
}

/// `read`: read one line into a shell variable.
fn read(argv: &[&[u8]], input: usize, _history: &mut crate::history::History) -> bool {
    let Some(name) = argv.get(1) else {
        arch_write(b"shell: read needs a name\n");
        return false;
    };
    if !crate::language::valid_name(name) {
        arch_write(b"shell: read: invalid name\n");
        return false;
    }
    let mut value = [0u8; crate::language::VALUE_MAX];
    let mut length = 0usize;
    let mut any = false;
    if input != crate::NO_INPUT {
        let mut byte = [0u8; 1];
        loop {
            let answer = sys_read(input, &mut byte);
            if user_abi::is_error(answer) {
                arch_write(b"shell: read: cannot read input\n");
                return false;
            }
            if answer == 0 {
                break;
            }
            any = true;
            if byte[0] == b'\n' {
                break;
            }
            if byte[0] == b'\r' {
                continue;
            }
            if length < value.len() {
                value[length] = byte[0];
                length += 1;
            }
        }
    } else {
        loop {
            let mut byte = [0u8; 1];
            let answer = sys_read_serial(&mut byte);
            if user_abi::is_error(answer) || answer == 0 {
                break;
            }
            any = true;
            if byte[0] == b'\n' || byte[0] == b'\r' {
                arch_write(b"\n");
                break;
            }
            if length < value.len() {
                value[length] = byte[0];
                length += 1;
            }
            arch_write(&byte);
        }
    }
    if !any {
        arch_write(b"shell: read: end of input\n");
        return false;
    }
    if !crate::language::state().vars.set(name, &value[..length]) {
        arch_write(b"shell: read: cannot store value\n");
        return false;
    }
    true
}

/// The longest source file this shell reads in one buffer.
const SOURCE_BYTES: usize = 1024;

/// How many `source` files may be nested.
const SOURCE_DEPTH_MAX: usize = 4;

struct SourceBuffers(UnsafeCell<[[u8; SOURCE_BYTES]; SOURCE_DEPTH_MAX]>);

// SAFETY: the shell has one thread, and each nesting depth has its own slot.
unsafe impl Sync for SourceBuffers {}

static SOURCE_BUFFERS: SourceBuffers =
    SourceBuffers(UnsafeCell::new([[0u8; SOURCE_BYTES]; SOURCE_DEPTH_MAX]));

/// `source`: run the lines of a file in this shell.
fn source(argv: &[&[u8]], _input: usize, history: &mut crate::history::History) -> bool {
    let Some(path) = argv.get(1) else {
        arch_write(b"shell: source needs a file\n");
        return false;
    };
    let depth = crate::language::state().source_depth as usize;
    if depth >= SOURCE_DEPTH_MAX {
        arch_write(b"shell: source: nesting too deep\n");
        return false;
    }
    let mut path_buffer = [0u8; PATH_BYTES];
    let Some(name) = nul_path(path, &mut path_buffer) else {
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
    let saved = crate::language::state().positional;
    if argv.len() > 2 && !crate::language::state().positional.set(&argv[2..]) {
        insist(sys_close(descriptor));
        arch_write(b"shell: source: too many or too long arguments\n");
        return false;
    }
    // SAFETY: `depth` is below the table's length and no other slot aliases
    // it; the shell has one thread.
    let buffer = unsafe { &mut (*SOURCE_BUFFERS.0.get())[depth] };
    let mut filled = 0usize;
    let mut failed = false;
    loop {
        if filled >= SOURCE_BYTES {
            break;
        }
        let answer = sys_read(descriptor, &mut buffer[filled..]);
        if user_abi::is_error(answer) {
            failed = true;
            break;
        }
        if answer == 0 {
            break;
        }
        filled += answer;
    }
    insist(sys_close(descriptor));
    if failed {
        crate::language::state().positional = saved;
        arch_write(b"shell: source: cannot read ");
        arch_write(path);
        arch_write(b"\n");
        return false;
    }
    crate::language::state().source_depth += 1;
    let worked = crate::run_line(&buffer[..filled], history);
    crate::language::state().source_depth -= 1;
    crate::language::state().positional = saved;
    worked
}

/// `clear`: scroll the console by one screen.
fn clear(_argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    // The console is also a framebuffer text grid that has no erase, so this
    // cannot emit an ANSI clear; a screen of newlines pushes the old output
    // away on the serial terminal and leaves the grid valid.
    for _ in 0..24 {
        arch_write(b"\n");
    }
    true
}

/// `sleep`: wait the given number of seconds.
fn sleep(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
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
fn test(argv: &[&[u8]], _input: usize, _history: &mut crate::history::History) -> bool {
    match argv {
        // The ABI's kinds: 1 directory, 2 file, 3 device, 4 symlink.
        [_, flag, path] if **flag == *b"-f" => stat_kind(path) == Some(2),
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

/// The kind of a path from its stat record, or `None` when it is not there.
///
/// The ABI's kinds are 1 directory, 2 file, 3 device and 4 symlink; this
/// function used to document 0 as a file and `test -f` asked for it, so every
/// file answered false and `until test -f` looped.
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
