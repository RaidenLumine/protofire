//! libs/shell-core/src/commands.rs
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
//! A command receives a [`Context`] and its argv: the context carries the
//! machine behind the [`Sys`](crate::sys::Sys) trait, the line's open input, the output a
//! redirection or pipe chose, and the history.  It returns a [`CmdResult`],
//! which is what `&&`, `||` and `if` branch on.  No handler calls a ring-3
//! wrapper or prints through a global, which is what lets a host test drive a
//! command against a fake filesystem and read the exact bytes it printed.

use alloc::vec;
use alloc::vec::Vec;

use crate::context::Context;
use crate::records::Cell;
use crate::records::ENTRY_SCHEMA;
use crate::records::FOUND_SCHEMA;
use crate::records::MOUNT_SCHEMA;
use crate::records::PROCESS_SCHEMA;
use crate::records::RecordSet;
use crate::records::STAT_SCHEMA;
use crate::records::TREE_SCHEMA;
use crate::records::count_rows;
use crate::records::format_csv;
use crate::records::format_json;
use crate::records::format_table;
use crate::records::kind_name;
use crate::records::parse_compare_op;
use crate::records::process_state_name;
use crate::records::select_fields;
use crate::records::sort_rows;
use crate::records::where_filter;
use crate::sys::FileKind;
use crate::sys::Permission;
use crate::sys::ProcessInfo;
use crate::sys::ReadDir;
use crate::sys::StatError;
use crate::sys::SysError;
use crate::sys::Timestamp;

/// The longest path a command hands the kernel.
const PATH_BYTES: usize = 256;

/// The most a text command reads from one file.
///
/// A fixed buffer because this shell has no allocator for a line's text.  A
/// file larger than this is a file `head`, `tail` and `grep` read the start
/// of, and the answer says so rather than pretending the rest was empty.
const TEXT_BYTES: usize = 1024;

/// Whether a command succeeded.
///
/// The shell's branch operators and `if` need one fact from a command, and
/// the diagnostics are bytes written to the context's output as they happen;
/// a host test asserts those bytes and the status separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CmdResult {
    pub status: bool,
}

impl CmdResult {
    pub const SUCCESS: Self = Self { status: true };
    pub const FAILURE: Self = Self { status: false };

    pub fn from_bool(ok: bool) -> Self {
        if ok { Self::SUCCESS } else { Self::FAILURE }
    }

    pub fn succeeded(self) -> bool {
        self.status
    }
}

/// One builtin: the usage `help` prints, the summary beside it, and the code.
pub struct Command {
    pub usage: &'static str,
    pub summary: &'static str,
    pub run: fn(&mut Context<'_>, &[&[u8]]) -> CmdResult,
}

impl Command {
    /// The first word of the usage, which is what the dispatch matches.
    pub fn name(&self) -> &'static str {
        self.usage.split(' ').next().expect("a usage has a word")
    }
}

/// Every builtin, in the order `help` prints and the dispatch walks.
///
/// A row without a handler or a handler without a row cannot drift silently:
/// the closure names the handler in the same declaration that gives its usage.
pub static COMMANDS: &[Command] = &[
    Command {
        usage: "help",
        summary: "this list",
        run: |ctx, argv| CmdResult::from_bool(help(ctx, argv)),
    },
    Command {
        usage: "exit",
        summary: "leave the shell",
        run: |ctx, argv| CmdResult::from_bool(exit(ctx, argv)),
    },
    Command {
        usage: "echo <text>",
        summary: "print the text",
        run: |ctx, argv| CmdResult::from_bool(echo(ctx, argv)),
    },
    Command {
        usage: "pwd",
        summary: "the current directory",
        run: |ctx, argv| CmdResult::from_bool(pwd(ctx, argv)),
    },
    Command {
        usage: "cd <path>",
        summary: "move the current directory",
        run: |ctx, argv| CmdResult::from_bool(cd(ctx, argv)),
    },
    Command {
        usage: "env",
        summary: "the environment, one record to a line",
        run: |ctx, argv| CmdResult::from_bool(env(ctx, argv)),
    },
    Command {
        usage: "true",
        summary: "answer success",
        run: |ctx, argv| CmdResult::from_bool(true_(ctx, argv)),
    },
    Command {
        usage: "false",
        summary: "answer failure",
        run: |ctx, argv| CmdResult::from_bool(false_(ctx, argv)),
    },
    Command {
        usage: "ls [-al] [--records|--csv|--json] [path]",
        summary: "list a directory, -l adding owner and mode, --json structured",
        run: |ctx, argv| CmdResult::from_bool(ls(ctx, argv)),
    },
    Command {
        usage: "cat [path]",
        summary: "print a file",
        run: |ctx, argv| CmdResult::from_bool(cat(ctx, argv)),
    },
    Command {
        usage: "mkdir <path>",
        summary: "make a directory",
        run: |ctx, argv| CmdResult::from_bool(mkdir(ctx, argv)),
    },
    Command {
        usage: "rm <path>",
        summary: "remove a file",
        run: |ctx, argv| CmdResult::from_bool(rm(ctx, argv)),
    },
    Command {
        usage: "touch <path>",
        summary: "make an empty file",
        run: |ctx, argv| CmdResult::from_bool(touch(ctx, argv)),
    },
    Command {
        usage: "mv <old> <new>",
        summary: "rename a path",
        run: |ctx, argv| CmdResult::from_bool(mv(ctx, argv)),
    },
    Command {
        usage: "cp <old> <new>",
        summary: "copy a file",
        run: |ctx, argv| CmdResult::from_bool(cp(ctx, argv)),
    },
    Command {
        usage: "stat [--records|--csv|--json] <path>",
        summary: "a path's kind, size, owner, mode and times",
        run: |ctx, argv| CmdResult::from_bool(stat(ctx, argv)),
    },
    Command {
        usage: "head [-n N | -c N] [path]",
        summary: "a text's first ten lines",
        run: |ctx, argv| CmdResult::from_bool(head(ctx, argv)),
    },
    Command {
        usage: "tail [-n N | -c N] [path]",
        summary: "a text's last ten lines",
        run: |ctx, argv| CmdResult::from_bool(tail(ctx, argv)),
    },
    Command {
        usage: "wc [-lwc] [path]",
        summary: "a text's lines, words and bytes",
        run: |ctx, argv| CmdResult::from_bool(wc(ctx, argv)),
    },
    Command {
        usage: "grep [-ivnc] <text> [path]",
        summary: "the lines a text holds",
        run: |ctx, argv| CmdResult::from_bool(grep(ctx, argv)),
    },
    Command {
        usage: "sort [-ru] [path]",
        summary: "a text's lines in order",
        run: |ctx, argv| CmdResult::from_bool(sort(ctx, argv)),
    },
    Command {
        usage: "where <field> <op> <value>",
        summary: "keep the structured rows a comparison holds",
        run: |ctx, argv| CmdResult::from_bool(where_(ctx, argv)),
    },
    Command {
        usage: "select <fields>",
        summary: "keep only the named structured fields",
        run: |ctx, argv| CmdResult::from_bool(select_(ctx, argv)),
    },
    Command {
        usage: "count",
        summary: "count the structured rows",
        run: |ctx, argv| CmdResult::from_bool(count(ctx, argv)),
    },
    Command {
        usage: "format <table|csv|json>",
        summary: "render structured rows as text",
        run: |ctx, argv| CmdResult::from_bool(format(ctx, argv)),
    },
    Command {
        usage: "uniq [-c] [path]",
        summary: "a text's lines without repeats",
        run: |ctx, argv| CmdResult::from_bool(uniq(ctx, argv)),
    },
    Command {
        usage: "hexdump [-n N] [path]",
        summary: "a text's bytes in hex",
        run: |ctx, argv| CmdResult::from_bool(hexdump(ctx, argv)),
    },
    Command {
        usage: "ps [--records|--csv|--json]",
        summary: "the processes",
        run: |ctx, argv| CmdResult::from_bool(ps(ctx, argv)),
    },
    Command {
        usage: "kill <pid>",
        summary: "send a process a signal",
        run: |ctx, argv| CmdResult::from_bool(kill(ctx, argv)),
    },
    Command {
        usage: "dmesg",
        summary: "the kernel's log",
        run: |ctx, argv| CmdResult::from_bool(dmesg(ctx, argv)),
    },
    Command {
        usage: "mount <path> <type>",
        summary: "list mounts, or mount tmpfs at a path",
        run: |ctx, argv| CmdResult::from_bool(mount(ctx, argv)),
    },
    Command {
        usage: "umount <path>",
        summary: "remove a mount",
        run: |ctx, argv| CmdResult::from_bool(umount(ctx, argv)),
    },
    Command {
        usage: "df [--records|--csv|--json]",
        summary: "the mounted filesystems",
        run: |ctx, argv| CmdResult::from_bool(df(ctx, argv)),
    },
    Command {
        usage: "du [path]",
        summary: "the bytes under a path",
        run: |ctx, argv| CmdResult::from_bool(du(ctx, argv)),
    },
    Command {
        usage: "find [--records|--csv|--json] [dir] <pattern>",
        summary: "the paths a directory holds",
        run: |ctx, argv| CmdResult::from_bool(find(ctx, argv)),
    },
    Command {
        usage: "tree [-D] [--records|--csv|--json] [path]",
        summary: "a directory's tree, branch by branch",
        run: |ctx, argv| CmdResult::from_bool(tree(ctx, argv)),
    },
    Command {
        usage: "diff <a> <b>",
        summary: "the lines two files disagree on",
        run: |ctx, argv| CmdResult::from_bool(diff(ctx, argv)),
    },
    Command {
        usage: "uname [-a]",
        summary: "the system's name",
        run: |ctx, argv| CmdResult::from_bool(uname(ctx, argv)),
    },
    Command {
        usage: "uptime",
        summary: "how long the machine has run",
        run: |ctx, argv| CmdResult::from_bool(uptime(ctx, argv)),
    },
    Command {
        usage: "sysinfo",
        summary: "the scheduler's counters",
        run: |ctx, argv| CmdResult::from_bool(sysinfo(ctx, argv)),
    },
    Command {
        usage: "history",
        summary: "the lines this shell ran",
        run: |ctx, argv| CmdResult::from_bool(history(ctx, argv)),
    },
    Command {
        usage: "alias [name=value]",
        summary: "list or define command abbreviations",
        run: |ctx, argv| CmdResult::from_bool(alias(ctx, argv)),
    },
    Command {
        usage: "unalias <name>",
        summary: "remove an alias",
        run: |ctx, argv| CmdResult::from_bool(unalias(ctx, argv)),
    },
    Command {
        usage: "export [name=value]",
        summary: "set or show shell variables",
        run: |ctx, argv| CmdResult::from_bool(export(ctx, argv)),
    },
    Command {
        usage: "shift [n]",
        summary: "drop positional parameters",
        run: |ctx, argv| CmdResult::from_bool(shift(ctx, argv)),
    },
    Command {
        usage: "read <name>",
        summary: "read a line into a variable",
        run: |ctx, argv| CmdResult::from_bool(read(ctx, argv)),
    },
    Command {
        usage: "source <file> [args]",
        summary: "run the lines of a file",
        run: |ctx, argv| CmdResult::from_bool(source(ctx, argv)),
    },
    Command {
        usage: "clear",
        summary: "push the console output away",
        run: |ctx, argv| CmdResult::from_bool(clear(ctx, argv)),
    },
    Command {
        usage: "sleep <seconds>",
        summary: "wait for a while",
        run: |ctx, argv| CmdResult::from_bool(sleep(ctx, argv)),
    },
    Command {
        usage: "test -f <path>",
        summary: "ask whether a path is a file",
        run: |ctx, argv| CmdResult::from_bool(test(ctx, argv)),
    },
];

/// Run the table's row named by `argv[0]`, and answer its status.
pub fn dispatch(ctx: &mut Context<'_>, argv: &[&[u8]]) -> CmdResult {
    let Some(name) = argv.first() else {
        return CmdResult::SUCCESS;
    };
    for command in COMMANDS {
        if command.name().as_bytes() == *name {
            return (command.run)(ctx, argv);
        }
    }
    ctx.out(b"shell: no such command: ");
    ctx.out(name);
    ctx.out(b"\n");
    CmdResult::FAILURE
}

/// `help`: the table, one row a line.
fn help(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    for command in COMMANDS {
        print_row(ctx, command.usage, command.summary);
    }
    for keyword in crate::catalog::KEYWORDS {
        print_row(ctx, keyword.usage, keyword.summary);
    }
    true
}

/// Print one usage row, usages in a twenty-column first column.
fn print_row(ctx: &Context<'_>, usage: &str, summary: &str) {
    // One write a row: the console is shared with the kernel's own log, and
    // a row written a byte at a time was measured to let a kernel line land
    // inside it.  A row is at most a usage, its padding and a summary, which
    // fits this buffer.
    let mut row = [b' '; 128];
    let usage_bytes = usage.as_bytes();
    row[..usage_bytes.len()].copy_from_slice(usage_bytes);
    let summary_bytes = summary.as_bytes();
    let at = usage_bytes.len().max(19) + 1;
    row[at..at + summary_bytes.len()].copy_from_slice(summary_bytes);
    row[at + summary_bytes.len()] = b'\n';
    ctx.out(&row[..at + summary_bytes.len() + 1]);
}

/// `exit`: end the shell with success.
fn exit(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    ctx.sys.exit(0)
}

/// `echo`: the arguments, one space between them.
fn echo(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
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
    ctx.out(&line[..=at]);
    true
}

/// `pwd`: the directory relative paths resolve from.
fn pwd(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    let mut buffer = [0u8; PATH_BYTES];
    let Some(written) = ctx.sys.current_dir(&mut buffer) else {
        return false;
    };
    if written > 0 {
        ctx.out(&buffer[..written.min(buffer.len())]);
        ctx.out(b"\n");
    }
    true
}

/// `cd`: move the shell's directory, refusing a path the kernel refuses.
fn cd(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(path) = argv.get(1) else {
        ctx.out(b"shell: cd needs a path\n");
        return false;
    };
    let Ok(path) = core::str::from_utf8(path) else {
        ctx.out(b"shell: cd needs a path this shell can name\n");
        return false;
    };
    if !ctx.sys.set_current_dir(path) {
        ctx.out(b"shell: cannot enter ");
        ctx.out(argv[1]);
        ctx.out(b"\n");
        return false;
    }
    true
}

/// `env`: the environment this process was started with.
///
/// A record buffer of 96 bytes, not 256: the kernel refuses a record longer
/// than its own image-path bound, and a 256-byte buffer was measured as
/// `InvalidArgument` and an `insist` exit 200, which failed the spawned
/// shell's check.
fn env(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    let count = ctx.sys.env_count();
    for index in 0..count {
        let mut record = [0u8; 96];
        let Ok(written) = ctx.sys.env_value(index, &mut record) else {
            break;
        };
        if written == 0 {
            break;
        }
        ctx.out(&record[..written.min(record.len())]);
        ctx.out(b"\n");
    }
    true
}

/// `true`: success, no output.
fn true_(_ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    true
}

/// `false`: failure, no output.
fn false_(_ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    false
}

/// What form a table command's output takes.
///
/// `Text` is the command's own column layout.  `Records` is the structured
/// rows: on the pipe's channel when the next stage reads records, else a
/// table.  `Csv` and `Json` render those rows as text either way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RecordForm {
    Text,
    Records,
    Csv,
    Json,
}

/// The form a `--records`/`--csv`/`--json` word names, if it names one.
fn record_form_flag(arg: &[u8]) -> Option<RecordForm> {
    match arg {
        b"--records" => Some(RecordForm::Records),
        b"--csv" => Some(RecordForm::Csv),
        b"--json" => Some(RecordForm::Json),
        _ => None,
    }
}

/// Hand a producer's record set to the next stage that reads records, or
/// render it as the form the flags asked for.
fn emit_produced_records(ctx: &mut Context<'_>, set: RecordSet, form: RecordForm) {
    match form {
        RecordForm::Csv => {
            let out = format_csv(&set);
            ctx.out(&out);
        }
        RecordForm::Json => {
            let out = format_json(&set);
            ctx.out(&out);
        }
        RecordForm::Records | RecordForm::Text => {
            if ctx.records.piped() && ctx.records.next_structured() {
                ctx.records.put(set);
            } else {
                let out = format_table(&set);
                ctx.out(&out);
            }
        }
    }
}

/// `ls`: the entries of each path, or of the current directory.
///
/// `-a` is accepted but changes nothing: this shell already lists dot
/// entries.  `-l` adds mode, owner, size and modification time, from the same
/// records `stat` and `tree` read.  `--records` builds the entry rows, and
/// `--csv`/`--json` render those rows as machine-readable text.  `--` ends
/// the options so a path beginning with `-` stays a path.
fn ls(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut worked = true;
    let mut listed = false;
    let mut long = false;
    let mut render: Option<RecordForm> = None;
    let mut options = true;
    for path in argv.iter().skip(1) {
        if options && **path == *b"--" {
            options = false;
            continue;
        }
        if options && let Some(form) = record_form_flag(path) {
            render = Some(form);
            continue;
        }
        if options && path.len() > 1 && path[0] == b'-' {
            let mut known = true;
            for flag in &path[1..] {
                match *flag {
                    b'a' => {}
                    b'l' => long = true,
                    _ => known = false,
                }
            }
            if known {
                continue;
            }
            ctx.out(b"shell: ls: unknown option: ");
            ctx.out(path);
            ctx.out(b"\n");
            return false;
        }
        listed = true;
        let done = if let Some(form) = render {
            list_directory_records(ctx, path, form)
        } else if long {
            list_directory_long(ctx, path)
        } else {
            list_directory(ctx, path)
        };
        if !done {
            worked = false;
        }
    }
    if !listed {
        worked = if let Some(form) = render {
            list_directory_records(ctx, b".", form)
        } else if long {
            list_directory_long(ctx, b".")
        } else {
            list_directory(ctx, b".")
        };
    }
    worked
}

/// `cat`: each named file, or the line's own input when it named none.
fn cat(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut worked = true;
    let mut named = false;
    for path in argv.iter().skip(1) {
        named = true;
        if !print_file(ctx, path) {
            worked = false;
        }
    }
    if !named {
        if let Some(input) = ctx.input {
            if copy_input(ctx, input) != Some(b'\n') {
                ctx.out(b"\n");
            }
        } else {
            ctx.out(b"shell: cat needs a file\n");
            worked = false;
        }
    }
    worked
}

/// `mkdir`: one directory per argument.
fn mkdir(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut worked = true;
    for path in argv.iter().skip(1) {
        if !ctx.sys.create_dir(path) {
            ctx.out(b"shell: cannot make ");
            ctx.out(path);
            ctx.out(b"\n");
            worked = false;
        }
    }
    worked
}

/// `rm`: remove each named path.
fn rm(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut worked = true;
    for path in argv.iter().skip(1) {
        if !ctx.sys.remove_path(path) {
            ctx.out(b"shell: cannot remove ");
            ctx.out(path);
            ctx.out(b"\n");
            worked = false;
        }
    }
    worked
}

/// `touch`: create a file, or leave the one that is there.
fn touch(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut worked = true;
    for path in argv.iter().skip(1) {
        let Some(descriptor) = ctx.sys.open_write(path, false) else {
            ctx.out(b"shell: cannot touch ");
            ctx.out(path);
            ctx.out(b"\n");
            worked = false;
            continue;
        };
        ctx.sys.close(descriptor);
    }
    worked
}

/// `mv`: rename the old path to the new one.
fn mv(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let (Some(old), Some(new)) = (argv.get(1), argv.get(2)) else {
        ctx.out(b"shell: mv needs two paths\n");
        return false;
    };
    if !ctx.sys.rename(old, new) {
        ctx.out(b"shell: cannot rename ");
        ctx.out(old);
        ctx.out(b"\n");
        return false;
    }
    true
}

/// `cp`: copy one file's bytes into another.
fn cp(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let (Some(source), Some(destination)) = (argv.get(1), argv.get(2)) else {
        ctx.out(b"shell: cp needs two paths\n");
        return false;
    };
    let Some(from) = ctx.sys.open_read(source) else {
        ctx.out(b"shell: cannot open ");
        ctx.out(source);
        ctx.out(b"\n");
        return false;
    };
    let Some(to) = ctx.sys.open_write(destination, false) else {
        ctx.sys.close(from);
        ctx.out(b"shell: cannot write ");
        ctx.out(destination);
        ctx.out(b"\n");
        return false;
    };
    let mut chunk = [0u8; 512];
    let mut worked = true;
    loop {
        let Ok(read) = ctx.sys.read(from, &mut chunk) else {
            worked = false;
            break;
        };
        if read == 0 {
            break;
        }
        let mut written = 0;
        while written < read {
            let Ok(answer) = ctx.sys.write_descriptor(to, &chunk[written..read]) else {
                worked = false;
                break;
            };
            if answer == 0 {
                worked = false;
                break;
            }
            written += answer;
        }
        if !worked {
            break;
        }
    }
    ctx.sys.close(from);
    ctx.sys.close(to);
    if !worked {
        ctx.out(b"shell: a write to ");
        ctx.out(destination);
        ctx.out(b" stopped short\n");
    }
    worked
}

/// The ten ASCII characters a mode prints as: `d` or `-`, then owner, group
/// and other read/write/execute triples.
///
/// The ABI's ownership record has no file-type bit, so the first character
/// comes from the stat kind instead of from the mode.
fn mode_string(mode: u16, directory: bool) -> [u8; 10] {
    let mut text = [b'-'; 10];
    if directory {
        text[0] = b'd';
    }
    for (slot, shift) in [6u16, 3, 0].into_iter().enumerate() {
        let bits = (mode >> shift) & 0o7;
        let at = 1 + slot * 3;
        text[at] = if bits & 4 != 0 { b'r' } else { b'-' };
        text[at + 1] = if bits & 2 != 0 { b'w' } else { b'-' };
        text[at + 2] = if bits & 1 != 0 { b'x' } else { b'-' };
    }
    text
}

/// Append an unsigned decimal to a fixed row, stopping if it fills up.
fn append_u32(row: &mut [u8], at: &mut usize, value: u32) {
    let mut digits = [0u8; 10];
    let mut filled = 0usize;
    let mut left = value;
    loop {
        digits[filled] = b'0' + (left % 10) as u8;
        filled += 1;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    while filled > 0 {
        filled -= 1;
        if *at >= row.len() {
            return;
        }
        row[*at] = digits[filled];
        *at += 1;
    }
}

/// Append a `u64` as decimal, for epoch seconds in a tree row.
fn append_u64(row: &mut [u8], at: &mut usize, value: u64) {
    let mut digits = [0u8; 20];
    let mut filled = 0usize;
    let mut left = value;
    loop {
        digits[filled] = b'0' + (left % 10) as u8;
        filled += 1;
        left /= 10;
        if left == 0 {
            break;
        }
    }
    while filled > 0 {
        filled -= 1;
        if *at >= row.len() {
            return;
        }
        row[*at] = digits[filled];
        *at += 1;
    }
}

/// `stat`: a path's kind, size, owner, mode and three times.
///
/// The times are epoch seconds and come from `file_timestamps`, not from a
/// clock: zero means the backend stored no such time.  `--records`, `--csv`
/// and `--json` emit the same facts as a one-row `stat` set; a missing
/// permission or time record is a null field, not a zero someone could read
/// as real.
fn stat(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut form = RecordForm::Text;
    let mut path: Option<&[u8]> = None;
    for arg in argv.iter().skip(1) {
        if let Some(picked) = record_form_flag(arg) {
            form = picked;
            continue;
        }
        if !arg.is_empty() && arg[0] == b'-' {
            ctx.out(b"shell: stat: unknown option: ");
            ctx.out(arg);
            ctx.out(b"\n");
            return false;
        }
        path = Some(arg);
    }
    let Some(path) = path else {
        ctx.out(b"shell: stat needs a path\n");
        return false;
    };
    let Some(answer) = ctx.sys.stat(path) else {
        ctx.out(b"shell: cannot stat ");
        ctx.out(path);
        ctx.out(b"\n");
        return false;
    };
    if form == RecordForm::Text {
        print_stat_text(ctx, path, answer);
        return true;
    }
    let (mode, uid, gid) = match ctx.sys.permission_metadata(path) {
        Some(permission) => (
            Cell::Uint(permission.mode as u64),
            Cell::Uint(permission.owner_uid as u64),
            Cell::Uint(permission.owner_gid as u64),
        ),
        None => (Cell::Null, Cell::Null, Cell::Null),
    };
    let (created, modified, accessed) = match ctx.sys.file_timestamps(path) {
        Some(timestamp) => (
            Cell::Uint(timestamp.created),
            Cell::Uint(timestamp.modified),
            Cell::Uint(timestamp.accessed),
        ),
        None => (Cell::Null, Cell::Null, Cell::Null),
    };
    let mut set = RecordSet::new(&STAT_SCHEMA);
    let row = [
        Cell::Text(path),
        Cell::Text(kind_name(answer.kind)),
        Cell::Uint(answer.size as u64),
        mode,
        uid,
        gid,
        created,
        modified,
        accessed,
    ];
    if let Err(message) = set.push_row(&row) {
        ctx.out(b"shell: stat: ");
        ctx.out(message.as_bytes());
        ctx.out(b"\n");
        return false;
    }
    emit_produced_records(ctx, set, form);
    true
}

/// `stat`'s own column layout: one line of facts, then the three times.
fn print_stat_text(ctx: &Context<'_>, path: &[u8], answer: crate::sys::Stat) {
    ctx.out(match answer.kind {
        FileKind::Directory => b"directory".as_slice(),
        FileKind::File => b"file".as_slice(),
        FileKind::Device => b"device".as_slice(),
        FileKind::Symlink => b"symlink".as_slice(),
        FileKind::Other => b"unknown".as_slice(),
    });
    ctx.out(b" ");
    ctx.write_u32(answer.size as u32);
    ctx.out(b" ");
    match ctx.sys.permission_metadata(path) {
        Some(permission) => {
            let mode = mode_string(permission.mode, answer.kind == FileKind::Directory);
            ctx.out(&mode);
            ctx.out(b" ");
            ctx.write_u32(permission.owner_uid);
            ctx.out(b"/");
            ctx.write_u32(permission.owner_gid);
        }
        None => ctx.out(b"---------- ?/?"),
    }
    ctx.out(b" ");
    ctx.out(path);
    ctx.out(b"\n");
    match ctx.sys.file_timestamps(path) {
        Some(timestamp) => {
            ctx.out(b"created ");
            ctx.write_u64(timestamp.created);
            ctx.out(b"\nmodified ");
            ctx.write_u64(timestamp.modified);
            ctx.out(b"\naccessed ");
            ctx.write_u64(timestamp.accessed);
            ctx.out(b"\n");
        }
        None => ctx.out(b"timestamps unavailable\n"),
    }
}

/// `head`: a text's first ten lines, or `-n N` of them.
fn head(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(limit) = text_target(ctx, argv, b"head") else {
        return false;
    };
    let Some(text) = read_source(ctx, limit.path, b"head") else {
        return false;
    };
    let bytes = text.slice();
    if limit.bytes {
        ctx.out(&bytes[..limit.count.min(bytes.len())]);
        return true;
    }
    let mut at = 0;
    let mut shown = 0;
    while at < bytes.len() && shown < limit.count {
        let end = bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |offset| at + offset + 1);
        ctx.out(&bytes[at..end]);
        at = end;
        shown += 1;
    }
    if at > 0 && bytes[at - 1] != b'\n' {
        ctx.out(b"\n");
    }
    true
}

/// `tail`: a text's last ten lines, or `-n N` of them.
fn tail(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(limit) = text_target(ctx, argv, b"tail") else {
        return false;
    };
    let Some(text) = read_source(ctx, limit.path, b"tail") else {
        return false;
    };
    let bytes = text.slice();
    if limit.bytes {
        ctx.out(&bytes[bytes.len().saturating_sub(limit.count)..]);
        return true;
    }
    let total = bytes.iter().filter(|byte| **byte == b'\n').count();
    let skip = total.saturating_sub(limit.count);
    let mut at = 0;
    let mut seen = 0;
    while at < bytes.len() && seen < skip {
        at += bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len() - at, |offset| offset + 1);
        seen += 1;
    }
    ctx.out(&bytes[at..]);
    if !bytes.is_empty() && bytes[bytes.len() - 1] != b'\n' {
        ctx.out(b"\n");
    }
    true
}

/// `wc`: a text's lines, words and bytes.
///
/// With no flags all three are printed, in that order.  `-l`, `-w` and `-c`
/// select which columns appear; combined, they still print in that fixed
/// order.  A named path is named after the columns; a line's input is not.
fn wc(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    const ORDER: &[u8] = b"lwc";
    let Some((mask, at)) = parse_short_flags(ctx, argv, ORDER, b"wc") else {
        return false;
    };
    let path = argv.get(at).copied();
    let Some(text) = read_source(ctx, path, b"wc") else {
        return false;
    };
    let bytes = text.slice();
    let lines = bytes.iter().filter(|byte| **byte == b'\n').count();
    let words = bytes
        .split(|byte| byte.is_ascii_whitespace())
        .filter(|word| !word.is_empty())
        .count();
    let flag = |letter: u8| mask & (1 << ORDER.iter().position(|f| *f == letter).unwrap()) != 0;
    let all = mask == 0;
    let mut first = true;
    let mut column = |ctx: &Context<'_>, value: usize, wanted: bool| {
        if wanted || all {
            if !first {
                ctx.out(b" ");
            }
            ctx.write_u32(value as u32);
            first = false;
        }
    };
    column(ctx, lines, flag(b'l'));
    column(ctx, words, flag(b'w'));
    column(ctx, bytes.len(), flag(b'c'));
    if let Some(path) = path {
        ctx.out(b" ");
        ctx.out(path);
    }
    ctx.out(b"\n");
    true
}

/// What `grep` was asked to do, read from its flags before the pattern.
struct GrepFlags {
    ignore_case: bool,
    invert: bool,
    number: bool,
    count: bool,
}

impl GrepFlags {
    /// The flag order is the bit order `parse_short_flags` assigns.
    const ORDER: &'static [u8] = b"ivnc";

    fn from_mask(mask: u8) -> Self {
        let bit =
            |flag: u8| mask & (1 << Self::ORDER.iter().position(|f| *f == flag).unwrap()) != 0;
        Self {
            ignore_case: bit(b'i'),
            invert: bit(b'v'),
            number: bit(b'n'),
            count: bit(b'c'),
        }
    }
}

/// Write the lines of one text that hold the pattern.
///
/// An empty pattern matches every line, the way a substring of length zero is
/// present in each one.  Calling `windows(0)` here would panic, which is why
/// the empty case is taken before it.  `-c` reports the count instead of the
/// lines; `-n` prefixes each line with its number; `-v` takes the lines the
/// pattern does not match.
fn grep_text(ctx: &Context<'_>, text: &Text, pattern: &[u8], flags: &GrepFlags) {
    let bytes = text.slice();
    let mut lines = bytes.split(|byte| *byte == b'\n').peekable();
    let mut number = 0usize;
    let mut count = 0usize;
    while let Some(line) = lines.next() {
        // A final newline ends the last line; it is not an empty line after
        // it.  That one empty tail would match an empty pattern and print a
        // line the file does not hold.
        if line.is_empty()
            && lines.peek().is_none()
            && (bytes.is_empty() || bytes.last() == Some(&b'\n'))
        {
            break;
        }
        number += 1;
        let holds = if flags.ignore_case {
            contains_folded(line, pattern)
        } else {
            pattern.is_empty() || line.windows(pattern.len()).any(|window| window == pattern)
        };
        if holds == flags.invert {
            continue;
        }
        count += 1;
        if flags.count {
            continue;
        }
        if flags.number {
            ctx.write_u32(number as u32);
            ctx.out(b":");
        }
        ctx.out(line);
        ctx.out(b"\n");
    }
    if flags.count {
        ctx.write_u32(count as u32);
        ctx.out(b"\n");
    }
}

/// `grep`: the lines of each text that hold the pattern.
///
/// Flags come before the pattern: `-i` folds ASCII case, `-v` inverts the
/// match, `-n` numbers lines and `-c` counts them.  With no path, `grep`
/// reads the line's input, so `grep X f | grep Y` works.
fn grep(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some((mask, at)) = parse_short_flags(ctx, argv, GrepFlags::ORDER, b"grep") else {
        return false;
    };
    let Some(pattern) = argv.get(at) else {
        ctx.out(b"shell: grep needs a pattern\n");
        return false;
    };
    let flags = GrepFlags::from_mask(mask);
    let paths = &argv[at + 1..];
    if !paths.is_empty() {
        let mut worked = true;
        for path in paths {
            let Some(text) = read_text(ctx, path) else {
                worked = false;
                continue;
            };
            grep_text(ctx, &text, pattern, &flags);
        }
        worked
    } else if let Some(input) = ctx.input {
        grep_text(ctx, &fill_text(ctx, input), pattern, &flags);
        true
    } else {
        ctx.out(b"shell: grep needs a file or an input\n");
        false
    }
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

/// `sort`: a text's lines in ascending byte order.
fn sort(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    if let Some(set) = ctx.records.take() {
        let mut reverse = false;
        let mut field: Option<&[u8]> = None;
        for word in argv.iter().skip(1) {
            if **word == *b"-r" {
                reverse = true;
            } else if field.is_none() {
                field = Some(*word);
            }
        }
        let Some(field) = field else {
            ctx.out(b"shell: sort: needs a field\n");
            return false;
        };
        let Ok(field) = core::str::from_utf8(field) else {
            ctx.out(b"shell: sort: field name is not text\n");
            return false;
        };
        return match sort_rows(&set, field, reverse) {
            Ok(sorted) => {
                emit_records(ctx, sorted);
                true
            }
            Err(message) => {
                ctx.out(b"shell: sort: ");
                ctx.out(message.as_bytes());
                ctx.out(b"\n");
                false
            }
        };
    }
    const ORDER: &[u8] = b"ru";
    let Some((mask, at)) = parse_short_flags(ctx, argv, ORDER, b"sort") else {
        return false;
    };
    let Some(text) = read_source(ctx, argv.get(at).copied(), b"sort") else {
        return false;
    };
    let reverse = mask & 1 != 0;
    let unique = mask & (1 << 1) != 0;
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
    let mut previous: Option<&[u8]> = None;
    let mut index = 0usize;
    while index < count {
        let slot = if reverse { count - 1 - index } else { index };
        let span = &spans[slot];
        let line = &bytes[span.0 as usize..span.1 as usize];
        if !unique || previous != Some(line) {
            ctx.out(line);
            ctx.out(b"\n");
            previous = Some(line);
        }
        index += 1;
    }
    true
}

/// `uniq`: a text's lines with adjacent repeats dropped.
fn uniq(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    const ORDER: &[u8] = b"c";
    let Some((mask, at)) = parse_short_flags(ctx, argv, ORDER, b"uniq") else {
        return false;
    };
    let Some(text) = read_source(ctx, argv.get(at).copied(), b"uniq") else {
        return false;
    };
    let count_runs = mask & 1 != 0;
    let bytes = text.slice();
    let mut previous: Option<(usize, usize)> = None;
    let mut repeats = 0usize;
    let mut at = 0usize;
    while at < bytes.len() {
        let end = bytes[at..]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |offset| at + offset);
        let current = &bytes[at..end];
        let same = previous.is_some_and(|(start, stop)| &bytes[start..stop] == current);
        if !same {
            if let Some((start, stop)) = previous {
                if count_runs {
                    ctx.write_u32(repeats as u32);
                    ctx.out(b" ");
                }
                ctx.out(&bytes[start..stop]);
                ctx.out(b"\n");
            }
            repeats = 0;
        }
        repeats += 1;
        previous = Some((at, end));
        at = if end < bytes.len() {
            end + 1
        } else {
            bytes.len()
        };
    }
    if let Some((start, stop)) = previous {
        if count_runs {
            ctx.write_u32(repeats as u32);
            ctx.out(b" ");
        }
        ctx.out(&bytes[start..stop]);
        ctx.out(b"\n");
    }
    true
}

/// `hexdump`: a text's bytes, sixteen to a line.
fn hexdump(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some((flag, index)) = parse_value_flag(ctx, argv, b"n", b"hexdump") else {
        return false;
    };
    let Some(path) = one_path(ctx, argv, index, b"hexdump") else {
        return false;
    };
    let Some(text) = read_source(ctx, path, b"hexdump") else {
        return false;
    };
    let all = text.slice();
    let bytes = match flag {
        Some((_, count)) => &all[..count.min(all.len())],
        None => all,
    };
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
        ctx.out(&row[..=cursor]);
        at += take;
    }
    true
}

/// `ps`: the process table, one record to a line.
///
/// `--records`, `--csv` and `--json` emit the same rows as a `process` set.
fn ps(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut form = RecordForm::Text;
    for arg in argv.iter().skip(1) {
        if let Some(picked) = record_form_flag(arg) {
            form = picked;
            continue;
        }
        ctx.out(b"shell: ps: unknown argument: ");
        ctx.out(arg);
        ctx.out(b"\n");
        return false;
    }
    let mut table = [ProcessInfo::default(); 8];
    let Ok(count) = ctx.sys.process_table(&mut table) else {
        ctx.out(b"shell: cannot list processes\n");
        return false;
    };
    let rows = &table[..count.min(table.len())];
    if form == RecordForm::Text {
        ctx.out(b"pid parent state status\n");
        for info in rows {
            ctx.write_u32(info.pid as u32);
            ctx.out(b" ");
            ctx.write_u32(info.parent as u32);
            ctx.out(b" ");
            ctx.out(process_state_name(info.state));
            ctx.out(b" ");
            ctx.write_u32(info.status as u32);
            ctx.out(b"\n");
        }
        return true;
    }
    let mut set = RecordSet::new(&PROCESS_SCHEMA);
    for info in rows {
        let row = [
            Cell::Uint(info.pid as u64),
            Cell::Uint(info.parent as u64),
            Cell::Text(process_state_name(info.state)),
            Cell::Uint(info.status as u64),
        ];
        if let Err(message) = set.push_row(&row) {
            ctx.out(b"shell: ps: ");
            ctx.out(message.as_bytes());
            ctx.out(b"\n");
            return false;
        }
    }
    emit_produced_records(ctx, set, form);
    true
}

/// `kill`: ask the kernel to send a process a termination signal.
fn kill(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(pid) = argv
        .get(1)
        .and_then(|bytes| crate::catalog::parse_usize(bytes))
    else {
        ctx.out(b"shell: kill needs a pid\n");
        return false;
    };
    if !ctx.sys.terminate(pid) {
        ctx.out(b"shell: cannot signal ");
        ctx.write_u32(pid as u32);
        ctx.out(b"\n");
        return false;
    }
    true
}

/// `dmesg`: the tail of the kernel's log ring.
fn dmesg(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    let Some(size) = ctx.sys.kernel_log_size() else {
        ctx.out(b"shell: cannot read the kernel log\n");
        return false;
    };
    let mut offset = size.saturating_sub(1024);
    let mut chunk = [0u8; 256];
    while offset < size {
        let Ok(read) = ctx.sys.kernel_log(offset, &mut chunk) else {
            break;
        };
        if read == 0 {
            break;
        }
        ctx.out(&chunk[..read]);
        offset += read;
    }
    true
}

/// Print `/proc/mounts` as the kernel's namespace writes it.
fn print_mount_table(ctx: &Context<'_>) -> bool {
    let Some(text) = read_text(ctx, b"/proc/mounts") else {
        return false;
    };
    let bytes = text.slice();
    ctx.out(bytes);
    if !bytes.is_empty() && bytes[bytes.len() - 1] != b'\n' {
        ctx.out(b"\n");
    }
    true
}

/// `mount`: list the namespace, or put a tmpfs at a path.
fn mount(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    if argv.len() == 1 {
        return print_mount_table(ctx);
    }
    let (Some(target), Some(kind)) = (argv.get(1), argv.get(2)) else {
        ctx.out(b"shell: mount needs a path and a type\n");
        return false;
    };
    let (Ok(target_text), Ok(kind_text)) =
        (core::str::from_utf8(target), core::str::from_utf8(kind))
    else {
        ctx.out(b"shell: mount needs UTF-8 names\n");
        return false;
    };
    if !ctx.sys.mount(target_text, kind_text) {
        ctx.out(b"shell: cannot mount ");
        ctx.out(target);
        ctx.out(b"\n");
        return false;
    }
    true
}

/// `umount`: take a mount away.
fn umount(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(target) = argv.get(1) else {
        ctx.out(b"shell: umount needs a path\n");
        return false;
    };
    let Ok(target_text) = core::str::from_utf8(target) else {
        ctx.out(b"shell: umount needs a UTF-8 path\n");
        return false;
    };
    if !ctx.sys.umount(target_text) {
        ctx.out(b"shell: cannot umount ");
        ctx.out(target);
        ctx.out(b"\n");
        return false;
    }
    true
}

/// `df`: the mounted filesystems, read from `/proc/mounts`.
///
/// `--records`, `--csv` and `--json` emit the same rows as a `mount` set.
fn df(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut form = RecordForm::Text;
    for arg in argv.iter().skip(1) {
        if let Some(picked) = record_form_flag(arg) {
            form = picked;
            continue;
        }
        ctx.out(b"shell: df: unknown argument: ");
        ctx.out(arg);
        ctx.out(b"\n");
        return false;
    }
    let Some(text) = read_text(ctx, b"/proc/mounts") else {
        return false;
    };
    if form == RecordForm::Text {
        ctx.out(b"Filesystem      Type     Mounted on\n");
    }
    let mut set = RecordSet::new(&MOUNT_SCHEMA);
    for line in text.slice().split(|byte| *byte == b'\n') {
        let mut fields = line
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty());
        let (Some(path), Some(kind), Some(device)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if form == RecordForm::Text {
            ctx.out(device);
            ctx.out(b" ");
            ctx.out(kind);
            ctx.out(b" ");
            ctx.out(path);
            ctx.out(b"\n");
        } else {
            let row = [Cell::Text(device), Cell::Text(kind), Cell::Text(path)];
            if let Err(message) = set.push_row(&row) {
                ctx.out(b"shell: df: ");
                ctx.out(message.as_bytes());
                ctx.out(b"\n");
                return false;
            }
        }
    }
    if form != RecordForm::Text {
        emit_produced_records(ctx, set, form);
    }
    true
}

/// One directory level in an iterative walk.
#[derive(Clone, Copy)]
struct WalkFrame {
    path_len: usize,
    index: usize,
}

/// Sum the bytes under one path, walking its directory entries with an
/// explicit fixed-size frame stack so deep trees stay inside the shell's
/// single-page stack.
fn du_walk(ctx: &Context<'_>, path: &mut [u8; PATH_BYTES], len: &mut usize) -> Option<usize> {
    if *len >= PATH_BYTES {
        return None;
    }
    let root_len = *len;
    len_min(path, &root_len);
    let root_stat = ctx.sys.stat(&path[..root_len])?;
    let mut total = root_stat.size;
    if root_stat.kind != FileKind::Directory {
        return Some(total);
    }

    let mut stack = [WalkFrame {
        path_len: 0,
        index: 0,
    }; 8];
    stack[0] = WalkFrame {
        path_len: root_len,
        index: 0,
    };
    let mut top = 1usize;
    let mut name = [0u8; 64];

    while top > 0 {
        let depth = top - 1;
        let base = stack[depth].path_len;
        let index = stack[depth].index;
        stack[depth].index += 1;

        let ReadDir::Entry { len: name_len, .. } =
            ctx.sys.read_dir(&path[..base], index, &mut name)
        else {
            top -= 1;
            continue;
        };
        let entry_name = &name[..name_len];
        if entry_name == b"." || entry_name == b".." {
            continue;
        }
        let need_slash = base > 0 && path[base - 1] != b'/';
        let extra = name_len + usize::from(need_slash);
        if base + extra >= PATH_BYTES {
            continue;
        }
        let mut at = base;
        if need_slash {
            path[at] = b'/';
            at += 1;
        }
        path[at..at + name_len].copy_from_slice(entry_name);
        let child_len = at + name_len;
        path[child_len] = 0;

        if let Some(child_stat) = ctx.sys.stat(&path[..child_len]) {
            total += child_stat.size;
            if child_stat.kind == FileKind::Directory && top < stack.len() {
                stack[top] = WalkFrame {
                    path_len: child_len,
                    index: 0,
                };
                top += 1;
            }
        }
    }

    *len = root_len;
    len_min(path, len);
    Some(total)
}

/// Store the NUL that ends the path at the current length.
fn len_min(path: &mut [u8; PATH_BYTES], len: &usize) {
    if *len < PATH_BYTES {
        path[*len] = 0;
    }
}

/// `du`: the bytes under a path, summed through its directories.
fn du(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let path = argv.get(1).copied().unwrap_or(b".");
    let mut buffer = [0u8; PATH_BYTES];
    if path.len() >= PATH_BYTES {
        ctx.out(b"shell: path too long\n");
        return false;
    }
    buffer[..path.len()].copy_from_slice(path);
    let mut len = path.len();
    let Some(total) = du_walk(ctx, &mut buffer, &mut len) else {
        ctx.out(b"shell: cannot walk ");
        ctx.out(path);
        ctx.out(b"\n");
        return false;
    };
    ctx.write_u32(total as u32);
    ctx.out(b"\t");
    ctx.out(path);
    ctx.out(b"\n");
    true
}

/// Whether a name holds a pattern as a contiguous run of bytes.
fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    needle.is_empty()
        || haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

/// Walk a directory iteratively, printing the paths whose name holds
/// `pattern`, or pushing them into `records` when a record form asked for rows.
///
/// Uses an explicit fixed-size frame stack instead of recursion so deep
/// directory trees fit comfortably inside the shell's single-page stack.
/// Answers `false` when the record set is full, which stops the walk.
fn find_walk(
    ctx: &Context<'_>,
    path: &mut [u8; PATH_BYTES],
    len: &mut usize,
    pattern: &[u8],
    found: &mut bool,
    mut records: Option<&mut RecordSet>,
) -> bool {
    let root_len = *len;
    if root_len >= PATH_BYTES {
        return true;
    }
    let mut stack = [WalkFrame {
        path_len: 0,
        index: 0,
    }; 9];
    stack[0] = WalkFrame {
        path_len: root_len,
        index: 0,
    };
    let mut top = 1usize;
    let mut name = [0u8; 64];

    while top > 0 {
        let depth = top - 1;
        let base = stack[depth].path_len;
        let index = stack[depth].index;
        stack[depth].index += 1;

        let ReadDir::Entry {
            kind,
            len: name_len,
        } = ctx.sys.read_dir(&path[..base], index, &mut name)
        else {
            top -= 1;
            continue;
        };
        let entry_name = &name[..name_len];
        if entry_name == b"." || entry_name == b".." {
            continue;
        }
        let need_slash = base > 0 && path[base - 1] != b'/';
        let extra = name_len + usize::from(need_slash);
        if base + extra >= PATH_BYTES {
            continue;
        }
        let mut at = base;
        if need_slash {
            path[at] = b'/';
            at += 1;
        }
        path[at..at + name_len].copy_from_slice(entry_name);
        let child_len = at + name_len;
        path[child_len] = 0;

        if contains(&path[at..child_len], pattern) {
            *found = true;
            match records.as_deref_mut() {
                Some(set) => {
                    let row = [Cell::Text(&path[..child_len]), Cell::Text(kind_name(kind))];
                    if set.push_row(&row).is_err() {
                        *len = root_len;
                        len_min(path, len);
                        return false;
                    }
                }
                None => {
                    let label: &[u8] = match kind {
                        FileKind::Directory => b"[dir]",
                        FileKind::File => b"[file]",
                        FileKind::Device => b"[dev]",
                        FileKind::Symlink => b"[lnk]",
                        FileKind::Other => b"[?]",
                    };
                    ctx.out(label);
                    ctx.out(b" ");
                    ctx.out(&path[..child_len]);
                    ctx.out(b"\n");
                }
            }
        }
        if kind == FileKind::Directory && top < stack.len() {
            stack[top] = WalkFrame {
                path_len: child_len,
                index: 0,
            };
            top += 1;
        }
    }

    *len = root_len;
    len_min(path, len);
    true
}

/// `find`: the paths a directory holds whose name matches a pattern.
///
/// `--records`, `--csv` and `--json` emit the matches as a `found` set of
/// path and kind.
fn find(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut form = RecordForm::Text;
    let mut positional: [Option<&[u8]>; 2] = [None, None];
    let mut count = 0usize;
    for arg in argv.iter().skip(1) {
        if let Some(picked) = record_form_flag(arg) {
            form = picked;
            continue;
        }
        if count == positional.len() {
            ctx.out(b"shell: find needs a directory and a pattern\n");
            return false;
        }
        positional[count] = Some(arg);
        count += 1;
    }
    let (dir, pattern) = match count {
        1 => (b".".as_slice(), positional[0].unwrap_or(b"")),
        2 => (positional[0].unwrap_or(b""), positional[1].unwrap_or(b"")),
        _ => {
            ctx.out(b"shell: find needs a directory and a pattern\n");
            return false;
        }
    };
    if !require_directory(ctx, dir) {
        return false;
    }
    let mut buffer = [0u8; PATH_BYTES];
    if dir.len() >= PATH_BYTES {
        ctx.out(b"shell: path too long\n");
        return false;
    }
    buffer[..dir.len()].copy_from_slice(dir);
    let mut len = dir.len();
    let mut found = false;
    let mut set = if form == RecordForm::Text {
        None
    } else {
        Some(RecordSet::new(&FOUND_SCHEMA))
    };
    if !find_walk(
        ctx,
        &mut buffer,
        &mut len,
        pattern,
        &mut found,
        set.as_mut(),
    ) {
        ctx.out(b"shell: find: record set is full\n");
        return false;
    }
    if let Some(set) = set {
        emit_produced_records(ctx, set, form);
        return true;
    }
    if !found {
        ctx.out(b"(no matches)\n");
    }
    true
}

/// How deep a `tree` follows directories before it stops.
const TREE_DEPTH: usize = 8;

/// The tree's two counters, filled as entries are printed.
struct TreeCounts {
    dirs: u32,
    files: u32,
}

/// What a tree row shows beside its name: the permission block and, with
/// `-D`, the modification time.  One value keeps `tree_row` within seven
/// arguments as both columns grew.
struct TreeRowAttrs {
    permission: Option<Permission>,
    show_time: bool,
    timestamp: Option<Timestamp>,
}

/// Print one row of a tree: the ancestor guide columns, the elbow to this
/// entry, its name, and a trailing slash for a directory.
///
/// One write for the whole row, the reason `print_row` writes a `help` line in
/// one call: a row written a byte at a time lets a kernel log line land inside
/// it.  The guide columns are `|   ` or four spaces, the elbow is `|-- ` or
/// `` `-- ``, then `[<mode> <uid>/<gid>]` and, with `-D`, the modification
/// time before the name.  Eight levels of guides, the permission block, a
/// `u64` time and a name fit the buffer; a longer name is cut.
fn tree_row(
    ctx: &Context<'_>,
    guides: u16,
    depth: usize,
    last: bool,
    name: &[u8],
    directory: bool,
    attrs: TreeRowAttrs,
) {
    let TreeRowAttrs {
        permission,
        show_time,
        timestamp,
    } = attrs;
    let mut row = [b' '; 192];
    let mut at = 0usize;
    for level in 0..depth {
        let piece: &[u8] = if guides & (1 << level) != 0 {
            b"|   "
        } else {
            b"    "
        };
        row[at..at + piece.len()].copy_from_slice(piece);
        at += piece.len();
    }
    let elbow: &[u8] = if last { b"`-- " } else { b"|-- " };
    row[at..at + elbow.len()].copy_from_slice(elbow);
    at += elbow.len();
    row[at] = b'[';
    at += 1;
    match permission {
        Some(permission) => {
            row[at..at + 10].copy_from_slice(&mode_string(permission.mode, directory));
            at += 10;
            row[at] = b' ';
            at += 1;
            append_u32(&mut row, &mut at, permission.owner_uid);
            row[at] = b'/';
            at += 1;
            append_u32(&mut row, &mut at, permission.owner_gid);
        }
        None => {
            row[at..at + 14].copy_from_slice(b"---------- ?/?");
            at += 14;
        }
    }
    row[at..at + 2].copy_from_slice(b"] ");
    at += 2;
    if show_time {
        match timestamp {
            Some(timestamp) => append_u64(&mut row, &mut at, timestamp.modified),
            None => {
                let mark = b"?";
                row[at..at + mark.len()].copy_from_slice(mark);
                at += mark.len();
            }
        }
        if at < row.len() {
            row[at] = b' ';
            at += 1;
        }
    }
    let take = name.len().min(row.len().saturating_sub(at + 2));
    row[at..at + take].copy_from_slice(&name[..take]);
    at += take;
    if directory {
        row[at] = b'/';
        at += 1;
    }
    row[at] = b'\n';
    at += 1;
    ctx.out(&row[..at]);
}

/// Whether directory `path` has an entry at or after `index`.
///
/// `read_dir` answers by index, so the tree can look ahead one entry to know
/// whether the one it is printing is the last sibling.  `.` and `..` are not
/// rows in the tree, so they are skipped here just as the walk skips them.
fn tree_has_entry_at(ctx: &Context<'_>, path: &[u8], mut index: usize) -> bool {
    let mut name = [0u8; 64];
    loop {
        match ctx.sys.read_dir(path, index, &mut name) {
            ReadDir::Entry { len, .. } if len == 1 && name[0] == b'.' => index += 1,
            ReadDir::Entry { len, .. } if len == 2 && name[0] == b'.' && name[1] == b'.' => {
                index += 1
            }
            ReadDir::Entry { .. } => return true,
            _ => return false,
        }
    }
}

/// Where a tree walk sends its rows: console text with an optional time
/// column, or a record set of path, kind and depth.
struct TreeSink<'a> {
    show_time: bool,
    records: Option<&'a mut RecordSet>,
}

/// One directory level in an iterative `tree` walk.
#[derive(Clone, Copy)]
struct TreeFrame {
    path_len: usize,
    index: usize,
    guides: u16,
}

/// Walk a directory tree iteratively, printing each entry as a row or
/// collecting the rows in `sink.records`.
///
/// The `guides` bitmap remembers, for each ancestor level, whether that level
/// still had siblings after the branch taken to reach here: bit `level` set
/// draws `|` in that column.  Using an explicit fixed-size frame stack and a
/// single shared path/name buffer avoids per-level stack frames so both text
/// and `--records`/`--csv`/`--json` walks stay inside the shell's single-page
/// stack.  Answers `false` when the record set is full, which stops the walk.
fn tree_walk(
    ctx: &Context<'_>,
    path: &mut [u8; PATH_BYTES],
    len: &mut usize,
    counts: &mut TreeCounts,
    sink: &mut TreeSink<'_>,
) -> bool {
    let root_len = *len;
    if root_len >= PATH_BYTES {
        return true;
    }
    let mut stack = [TreeFrame {
        path_len: 0,
        index: 0,
        guides: 0,
    }; TREE_DEPTH];
    stack[0] = TreeFrame {
        path_len: root_len,
        index: 0,
        guides: 0,
    };
    let mut top = 1usize;
    let mut name = [0u8; 64];

    while top > 0 {
        let depth = top - 1;
        let base = stack[depth].path_len;
        let index = stack[depth].index;
        let guides = stack[depth].guides;
        stack[depth].index += 1;

        let ReadDir::Entry {
            kind,
            len: name_len,
        } = ctx.sys.read_dir(&path[..base], index, &mut name)
        else {
            top -= 1;
            continue;
        };
        let entry = &name[..name_len];
        if entry == b"." || entry == b".." {
            continue;
        }

        let need_slash = base > 0 && path[base - 1] != b'/';
        let extra = name_len + usize::from(need_slash);
        if base + extra >= PATH_BYTES {
            continue;
        }

        let collecting = sink.records.is_some();
        let last = if collecting {
            false
        } else {
            !tree_has_entry_at(ctx, &path[..base], index + 1)
        };

        let mut at = base;
        if need_slash {
            path[at] = b'/';
            at += 1;
        }
        path[at..at + name_len].copy_from_slice(entry);
        let child_len = at + name_len;
        path[child_len] = 0;

        if let Some(set) = sink.records.as_deref_mut() {
            let row = [
                Cell::Text(&path[..child_len]),
                Cell::Text(kind_name(kind)),
                Cell::Uint(depth as u64),
            ];
            if set.push_row(&row).is_err() {
                *len = root_len;
                len_min(path, len);
                return false;
            }
        } else {
            let permission = ctx.sys.permission_metadata(&path[..child_len]);
            let timestamp = if sink.show_time {
                ctx.sys.file_timestamps(&path[..child_len])
            } else {
                None
            };
            tree_row(
                ctx,
                guides,
                depth,
                last,
                entry,
                kind == FileKind::Directory,
                TreeRowAttrs {
                    permission,
                    show_time: sink.show_time,
                    timestamp,
                },
            );
        }
        if kind == FileKind::Directory {
            counts.dirs += 1;
        } else {
            counts.files += 1;
        }

        if kind == FileKind::Directory && depth + 1 < TREE_DEPTH {
            let child_guides = if last { guides } else { guides | (1 << depth) };
            stack[top] = TreeFrame {
                path_len: child_len,
                index: 0,
                guides: child_guides,
            };
            top += 1;
        }
    }

    *len = root_len;
    len_min(path, len);
    true
}

/// `tree`: a directory drawn as branches, with a count of what it held.
///
/// `-D` adds each entry's modification time as epoch seconds before its name;
/// without it, rows keep their branch line, permission block and name.  The
/// time comes from `file_timestamps`, so a backend that stored none shows `?`.
/// `--records`, `--csv` and `--json` emit each entry as a `tree` row of path,
/// kind and depth instead of drawing branches.
fn tree(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let mut show_time = false;
    let mut form = RecordForm::Text;
    let mut path: &[u8] = b".";
    for arg in argv.iter().skip(1) {
        if *arg == *b"-D" {
            show_time = true;
            continue;
        }
        if let Some(picked) = record_form_flag(arg) {
            form = picked;
            continue;
        }
        if !arg.is_empty() && arg[0] == b'-' {
            ctx.out(b"shell: tree: unknown option: ");
            ctx.out(arg);
            ctx.out(b"\n");
            return false;
        }
        path = arg;
    }
    if !require_directory(ctx, path) {
        return false;
    }
    let mut buffer = [0u8; PATH_BYTES];
    if path.len() >= PATH_BYTES {
        ctx.out(b"shell: path too long\n");
        return false;
    }
    buffer[..path.len()].copy_from_slice(path);
    let mut len = path.len();
    let mut counts = TreeCounts { dirs: 0, files: 0 };
    let mut set = if form == RecordForm::Text {
        None
    } else {
        Some(RecordSet::new(&TREE_SCHEMA))
    };
    if form == RecordForm::Text {
        ctx.out(path);
        ctx.out(b"\n");
    }
    let worked = {
        let mut sink = TreeSink {
            show_time,
            records: set.as_mut(),
        };
        tree_walk(ctx, &mut buffer, &mut len, &mut counts, &mut sink)
    };
    if !worked {
        ctx.out(b"shell: tree: record set is full\n");
        return false;
    }
    if let Some(set) = set {
        emit_produced_records(ctx, set, form);
        return true;
    }
    ctx.out(b"\n");
    ctx.write_u32(counts.dirs);
    ctx.out(b" directories, ");
    ctx.write_u32(counts.files);
    ctx.out(b" files\n");
    true
}

/// Read one file as lines, a chunk at a time.
///
/// A `diff` needs two files at once; each side streams a 64-byte chunk and
/// holds one line, so two files cost two small states and not two text
/// buffers on the shell's one-page stack.
struct LineReader {
    descriptor: usize,
    chunk: [u8; 64],
    at: usize,
    filled: usize,
}

impl LineReader {
    fn open(ctx: &Context<'_>, path: &[u8]) -> Option<Self> {
        let Some(descriptor) = ctx.sys.open_read(path) else {
            ctx.out(b"shell: cannot open ");
            ctx.out(path);
            ctx.out(b"\n");
            return None;
        };
        Some(Self {
            descriptor,
            chunk: [0u8; 64],
            at: 0,
            filled: 0,
        })
    }

    fn next_line(&mut self, ctx: &Context<'_>, out: &mut [u8; 128]) -> Option<usize> {
        let mut length = 0usize;
        let mut any = false;
        loop {
            if self.at >= self.filled {
                let Ok(read) = ctx.sys.read(self.descriptor, &mut self.chunk) else {
                    return if any { Some(length) } else { None };
                };
                if read == 0 {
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

    fn close(self, ctx: &Context<'_>) {
        ctx.sys.close(self.descriptor);
    }
}

/// `diff`: the lines two files disagree on.
fn diff(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let (Some(left), Some(right)) = (argv.get(1), argv.get(2)) else {
        ctx.out(b"shell: diff needs two files\n");
        return false;
    };
    let Some(mut left_reader) = LineReader::open(ctx, left) else {
        return false;
    };
    let Some(mut right_reader) = LineReader::open(ctx, right) else {
        left_reader.close(ctx);
        return false;
    };
    let mut left_line = [0u8; 128];
    let mut right_line = [0u8; 128];
    let mut differences = 0usize;
    loop {
        let l = left_reader.next_line(ctx, &mut left_line);
        let r = right_reader.next_line(ctx, &mut right_line);
        match (l, r) {
            (None, None) => break,
            (Some(ll), Some(rr)) => {
                if left_line[..ll] == right_line[..rr] {
                    ctx.out(b"  ");
                    ctx.out(&left_line[..ll]);
                    ctx.out(b"\n");
                } else {
                    ctx.out(b"< ");
                    ctx.out(&left_line[..ll]);
                    ctx.out(b"\n");
                    ctx.out(b"> ");
                    ctx.out(&right_line[..rr]);
                    ctx.out(b"\n");
                    differences += 1;
                }
            }
            (Some(ll), None) => {
                ctx.out(b"< ");
                ctx.out(&left_line[..ll]);
                ctx.out(b"\n");
                differences += 1;
            }
            (None, Some(rr)) => {
                ctx.out(b"> ");
                ctx.out(&right_line[..rr]);
                ctx.out(b"\n");
                differences += 1;
            }
        }
    }
    left_reader.close(ctx);
    right_reader.close(ctx);
    if differences == 0 {
        ctx.out(b"(no differences)\n");
    }
    true
}

/// `uname`: the build's name, and with `-a` its version and machine.
///
/// The answer is `Protofire <version> <machine>`, the parts this kernel has:
/// a hostname and the rest of `uname -a`'s columns would name facts a user
/// database and a session model this tree does not serve yet.
fn uname(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let all = match argv.get(1) {
        Some(argument) => *argument == b"-a".as_slice(),
        None => false,
    };
    ctx.out(b"Protofire");
    if all {
        ctx.out(b" ");
        ctx.out(ctx.sys.version());
        ctx.out(b" ");
        ctx.out(ctx.sys.machine_name());
    }
    ctx.out(b"\n");
    true
}

/// The scheduler's `SystemInfo` record, as eight words.
fn read_system_info(ctx: &Context<'_>) -> Option<[usize; 8]> {
    ctx.sys.system_info()
}

/// `uptime`: the monotonic clock and the scheduler's counts.
fn uptime(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    let seconds = ctx.sys.monotonic_seconds().unwrap_or(0);
    ctx.out(b"up ");
    ctx.write_u32(seconds as u32);
    ctx.out(b"s");
    if let Some(words) = read_system_info(ctx) {
        ctx.out(b", ");
        ctx.write_u32(words[5] as u32);
        ctx.out(b" cpus, ");
        ctx.write_u32(words[0] as u32);
        ctx.out(b" switches, ");
        ctx.write_u32(words[1] as u32);
        ctx.out(b" exited, ");
        ctx.write_u32(words[3] as u32);
        ctx.out(b" sleeping");
    }
    ctx.out(b"\n");
    true
}

/// `sysinfo`: every field of the scheduler's `SystemInfo` record.
fn sysinfo(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    let Some(words) = read_system_info(ctx) else {
        ctx.out(b"shell: cannot ask the system\n");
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
        ctx.out(name);
        ctx.write_u32(value as u32);
        ctx.out(b"\n");
    }
    true
}

/// `history`: the lines this shell has run, numbered.
fn history(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    if ctx.history.count() == 0 {
        ctx.out(b"(no history)\n");
        return true;
    }
    for index in 0..ctx.history.count() {
        let number = index + 1;
        if number < 10 {
            ctx.out(b"   ");
        } else if number < 100 {
            ctx.out(b"  ");
        } else {
            ctx.out(b" ");
        }
        ctx.write_u32(number as u32);
        ctx.out(b"  ");
        if let Some(line) = ctx.history.line(index) {
            ctx.out(line);
        }
        ctx.out(b"\n");
    }
    true
}

/// `alias`: list, show, or define a command abbreviation.
fn alias(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let state = crate::language::state();
    if argv.len() < 2 {
        if state.aliases.count() == 0 {
            ctx.out(b"(no aliases defined)\n");
            return true;
        }
        for index in 0..state.aliases.count() {
            if let Some((name, value)) = state.aliases.entry(index) {
                ctx.out(b"alias ");
                ctx.out(name);
                ctx.out(b"='");
                ctx.out(value);
                ctx.out(b"'\n");
            }
        }
        return true;
    }
    for arg in argv.iter().skip(1) {
        if let Some(eq) = arg.iter().position(|byte| *byte == b'=') {
            let name = &arg[..eq];
            let value = &arg[eq + 1..];
            if !crate::language::valid_name(name) {
                ctx.out(b"shell: alias: invalid name\n");
                return false;
            }
            if !state.aliases.set(name, value) {
                ctx.out(b"shell: alias: table full or value too long\n");
                return false;
            }
        } else {
            match state.aliases.get(arg) {
                Some(value) => {
                    ctx.out(b"alias ");
                    ctx.out(arg);
                    ctx.out(b"='");
                    ctx.out(value);
                    ctx.out(b"'\n");
                }
                None => {
                    ctx.out(b"shell: alias: not found: ");
                    ctx.out(arg);
                    ctx.out(b"\n");
                    return false;
                }
            }
        }
    }
    true
}

/// `unalias`: remove one alias, or all of them with `-a`.
fn unalias(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    if argv.len() < 2 {
        ctx.out(b"shell: unalias needs a name\n");
        return false;
    }
    let state = crate::language::state();
    for arg in argv.iter().skip(1) {
        if *arg == b"-a".as_slice() {
            state.aliases.clear();
            continue;
        }
        if !state.aliases.remove(arg) {
            ctx.out(b"shell: unalias: not found: ");
            ctx.out(arg);
            ctx.out(b"\n");
            return false;
        }
    }
    true
}

/// `export`: set a shell variable, or show the ones set.
fn export(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let state = crate::language::state();
    if argv.len() == 1 {
        if state.vars.count() == 0 {
            ctx.out(b"(no variables)\n");
            return true;
        }
        for index in 0..state.vars.count() {
            if let Some((name, value)) = state.vars.entry(index) {
                ctx.out(name);
                ctx.out(b"=");
                ctx.out(value);
                ctx.out(b"\n");
            }
        }
        return true;
    }
    for arg in argv.iter().skip(1) {
        if let Some(eq) = arg.iter().position(|byte| *byte == b'=') {
            let name = &arg[..eq];
            let value = &arg[eq + 1..];
            if !crate::language::valid_name(name) {
                ctx.out(b"shell: export: invalid name\n");
                return false;
            }
            if !state.vars.set(name, value) {
                ctx.out(b"shell: export: table full or value too long\n");
                return false;
            }
        } else if let Some(value) = state.vars.get(arg) {
            ctx.out(value);
            ctx.out(b"\n");
        }
    }
    true
}

/// `shift`: drop positional parameters from the front.
fn shift(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let amount = if argv.len() > 1 {
        match crate::catalog::parse_usize(argv[1]) {
            Some(amount) if amount > 0 => amount,
            _ => {
                ctx.out(b"shell: shift needs a positive number\n");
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
fn read(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(name) = argv.get(1) else {
        ctx.out(b"shell: read needs a name\n");
        return false;
    };
    if !crate::language::valid_name(name) {
        ctx.out(b"shell: read: invalid name\n");
        return false;
    }
    let mut value = [0u8; crate::language::VALUE_MAX];
    let mut length = 0usize;
    let mut any = false;
    if let Some(input) = ctx.input {
        let mut byte = [0u8; 1];
        loop {
            let Ok(answer) = ctx.sys.read(input, &mut byte) else {
                ctx.out(b"shell: read: cannot read input\n");
                return false;
            };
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
        while let Some(byte) = ctx.sys.read_serial() {
            any = true;
            if byte == b'\n' || byte == b'\r' {
                ctx.out(b"\n");
                break;
            }
            if length < value.len() {
                value[length] = byte;
                length += 1;
            }
            ctx.out(&[byte]);
        }
    }
    if !any {
        ctx.out(b"shell: read: end of input\n");
        return false;
    }
    if !crate::language::state().vars.set(name, &value[..length]) {
        ctx.out(b"shell: read: cannot store value\n");
        return false;
    }
    true
}

/// The longest source file this shell reads in one buffer.
const SOURCE_BYTES: usize = 4096;

/// How many `source` files may be nested.
const SOURCE_DEPTH_MAX: usize = 4;

/// `source`: run the lines of a file in this shell.
fn source(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(path) = argv.get(1) else {
        ctx.out(b"shell: source needs a file\n");
        return false;
    };
    let depth = crate::language::state().source_depth as usize;
    if depth >= SOURCE_DEPTH_MAX {
        ctx.out(b"shell: source: nesting too deep\n");
        return false;
    }
    let Some(descriptor) = ctx.sys.open_read(path) else {
        ctx.out(b"shell: cannot open ");
        ctx.out(path);
        ctx.out(b"\n");
        return false;
    };
    crate::language::state().swap_saved_positional(depth);
    if argv.len() > 2 && !crate::language::state().positional.set(&argv[2..]) {
        ctx.sys.close(descriptor);
        ctx.out(b"shell: source: too many or too long arguments\n");
        crate::language::state().swap_saved_positional(depth);
        return false;
    }
    // The buffer comes from the `brk` heap, not the one-page stack: a sourced
    // file can be much larger than a line, and `alloc` is what the heap is for.
    let mut buffer = vec![0u8; SOURCE_BYTES];
    let mut filled = 0usize;
    let mut failed = false;
    loop {
        if filled >= SOURCE_BYTES {
            break;
        }
        match ctx.sys.read(descriptor, &mut buffer[filled..]) {
            Ok(0) => break,
            Ok(answer) => filled += answer,
            Err(SysError) => {
                failed = true;
                break;
            }
        }
    }
    ctx.sys.close(descriptor);
    if failed {
        crate::language::state().swap_saved_positional(depth);
        ctx.out(b"shell: source: cannot read ");
        ctx.out(path);
        ctx.out(b"\n");
        return false;
    }
    crate::language::state().source_depth += 1;
    let worked = crate::eval::run_line(ctx, &buffer[..filled]);
    crate::language::state().source_depth -= 1;
    crate::language::state().swap_saved_positional(depth);
    worked
}

/// `clear`: scroll the console by one screen.
fn clear(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    // The console is also a framebuffer text grid that has no erase, so this
    // cannot emit an ANSI clear; a screen of newlines pushes the old output
    // away on the serial terminal and leaves the grid valid.
    for _ in 0..24 {
        ctx.out(b"\n");
    }
    true
}

/// `sleep`: wait the given number of seconds.
fn sleep(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(seconds) = argv.get(1) else {
        ctx.out(b"shell: sleep needs seconds\n");
        return false;
    };
    let Some(seconds) = crate::catalog::parse_usize(seconds) else {
        ctx.out(b"shell: sleep needs a number\n");
        return false;
    };
    ctx.sys.sleep_micros(seconds.saturating_mul(1_000_000));
    true
}

/// `test`: the few questions a line can ask about a path or two words.
fn test(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    match argv {
        [_, flag, path] if **flag == *b"-f" => stat_kind(ctx, path) == Ok(FileKind::File),
        [_, flag, path] if **flag == *b"-d" => stat_kind(ctx, path) == Ok(FileKind::Directory),
        [_, flag, path] if **flag == *b"-e" => stat_kind(ctx, path).is_ok(),
        [_, left, operator, right] if **operator == *b"=" => *left == *right,
        [_, left, operator, right] if **operator == *b"!=" => *left != *right,
        _ => {
            ctx.out(b"shell: test -f|-d|-e <path>, or <a> = <b>\n");
            false
        }
    }
}

/// The kind of a path, preserving why `stat` failed.
fn stat_kind(ctx: &Context<'_>, path: &[u8]) -> Result<FileKind, StatError> {
    ctx.sys.stat_result(path).map(|stat| stat.kind)
}

/// Verify that `path` is a directory, printing a distinct message when access
/// was denied, the path does not exist, or it names a non-directory.
fn require_directory(ctx: &Context<'_>, path: &[u8]) -> bool {
    match stat_kind(ctx, path) {
        Ok(FileKind::Directory) => true,
        Ok(_) => {
            ctx.out(b"shell: not a directory: ");
            ctx.out(path);
            ctx.out(b"\n");
            false
        }
        Err(StatError::PermissionDenied) => {
            ctx.out(b"shell: permission denied: ");
            ctx.out(path);
            ctx.out(b"\n");
            false
        }
        Err(StatError::NotFound) => {
            ctx.out(b"shell: not found: ");
            ctx.out(path);
            ctx.out(b"\n");
            false
        }
        Err(StatError::Other) => {
            ctx.out(b"shell: cannot stat: ");
            ctx.out(path);
            ctx.out(b"\n");
            false
        }
    }
}

/// A value-taking short option found before an optional path.
///
/// Recognises `-n 5` and `-c 5`, with the value in the word after the flag.
/// The flag byte and its value come back with the index of the next word, so
/// the caller can take one optional path from there.  With no such option the
/// flag is absent and the index is 1, leaving the first word as the path.
fn parse_value_flag(
    ctx: &Context<'_>,
    argv: &[&[u8]],
    known: &[u8],
    name: &[u8],
) -> Option<(Option<(u8, usize)>, usize)> {
    let Some(first) = argv.get(1) else {
        return Some((None, 1));
    };
    if first.len() != 2 || first[0] != b'-' || !known.contains(&first[1]) {
        return Some((None, 1));
    }
    let flag = first[1];
    let Some(value) = argv
        .get(2)
        .and_then(|word| crate::catalog::parse_usize(word))
    else {
        ctx.out(b"shell: ");
        ctx.out(name);
        ctx.out(b" needs a number after -");
        ctx.out(&first[1..]);
        ctx.out(b"\n");
        return None;
    };
    Some((Some((flag, value)), 3))
}

/// One optional path starting at `at`, or a refusal if more words remain.
fn one_path<'a>(
    ctx: &Context<'_>,
    argv: &'a [&'a [u8]],
    at: usize,
    name: &[u8],
) -> Option<Option<&'a [u8]>> {
    match argv.len() - at {
        0 => Some(None),
        1 => Some(Some(argv[at])),
        _ => {
            ctx.out(b"shell: ");
            ctx.out(name);
            ctx.out(b" accepts one file\n");
            None
        }
    }
}

/// How much of a text `head` or `tail` shows, and from where.
struct TextLimit<'a> {
    count: usize,
    bytes: bool,
    path: Option<&'a [u8]>,
}

/// The amount a `head` or `tail` line asked for, and its optional path.
///
/// `-n N` counts lines and `-c N` counts bytes; both work with or without a
/// path.  A line with no path reads its input, which `<` and `|` supply like
/// a named file.  Without a flag the count is ten lines.
fn text_target<'a>(ctx: &Context<'_>, argv: &'a [&'a [u8]], name: &[u8]) -> Option<TextLimit<'a>> {
    let (flag, at) = parse_value_flag(ctx, argv, b"nc", name)?;
    let (count, bytes) = flag.map_or((10, false), |(flag, value)| (value, flag == b'c'));
    let path = one_path(ctx, argv, at, name)?;
    Some(TextLimit { count, bytes, path })
}

/// A file's bytes, up to [`TEXT_BYTES`], held on the heap.
///
/// The bytes sit in a `Vec` rather than an array inside this value because the
/// shell's stack is one page: a 1024-byte array held across a command's call
/// chain overran it on riscv64, and the overflow wrote silently into the page
/// below the stack, the program's own `.bss`, where the heap's bump state
/// lives.  A file larger than the budget is read to its end, which the limit
/// states.
struct Text {
    bytes: Vec<u8>,
    len: usize,
}

impl Text {
    fn slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// Read bytes from an already-open descriptor into a heap buffer.
///
/// The caller owns the descriptor and closes it.  A line's input is a pipe end
/// the evaluator owns, so a filter reading it borrows the descriptor here and
/// leaves the close to the caller that opened it.
fn fill_text(ctx: &Context<'_>, descriptor: usize) -> Text {
    let mut bytes = vec![0u8; TEXT_BYTES];
    let mut len = 0usize;
    while len < bytes.len() {
        let Ok(read) = ctx.sys.read(descriptor, &mut bytes[len..]) else {
            break;
        };
        if read == 0 {
            break;
        }
        len += read;
    }
    Text { bytes, len }
}

/// A file's bytes, or a line saying why they are not here.
fn read_text(ctx: &Context<'_>, path: &[u8]) -> Option<Text> {
    let Some(descriptor) = ctx.sys.open_read(path) else {
        ctx.out(b"shell: cannot open ");
        ctx.out(path);
        ctx.out(b"\n");
        return None;
    };
    let text = fill_text(ctx, descriptor);
    ctx.sys.close(descriptor);
    Some(text)
}

/// The bytes a text filter works on: an optional path, or the line's input.
///
/// A filter with no path reads the descriptor the line opened for `<` or the
/// left half of a `|`.  That descriptor belongs to the evaluator, so it is
/// borrowed and not closed here.  Without either, the filter says what it
/// needs rather than working on an empty text.
fn read_source(ctx: &Context<'_>, path: Option<&[u8]>, name: &[u8]) -> Option<Text> {
    if let Some(path) = path {
        return read_text(ctx, path);
    }
    if let Some(input) = ctx.input {
        return Some(fill_text(ctx, input));
    }
    ctx.out(b"shell: ");
    ctx.out(name);
    ctx.out(b" needs a file or an input\n");
    None
}

/// A bit for each short flag a command accepts before its first plain word.
///
/// Combined runs such as `-iv` are accepted, `--` ends the options so a word
/// beginning with `-` stays usable, and an unknown flag is refused rather
/// than read as a pattern or path.  Bit `n` is the flag at `known[n]`.
fn parse_short_flags(
    ctx: &Context<'_>,
    argv: &[&[u8]],
    known: &[u8],
    name: &[u8],
) -> Option<(u8, usize)> {
    let mut mask = 0u8;
    let mut index = 1usize;
    while let Some(arg) = argv.get(index) {
        if arg.len() == 2 && arg[0] == b'-' && arg[1] == b'-' {
            return Some((mask, index + 1));
        }
        if arg.len() > 1 && arg[0] == b'-' {
            for flag in &arg[1..] {
                let Some(bit) = known.iter().position(|known| known == flag) else {
                    ctx.out(b"shell: ");
                    ctx.out(name);
                    ctx.out(b": unknown option: ");
                    ctx.out(arg);
                    ctx.out(b"\n");
                    return None;
                };
                mask |= 1 << bit;
            }
            index += 1;
            continue;
        }
        break;
    }
    Some((mask, index))
}

/// Whether a text holds a pattern under ASCII case folding.
fn contains_folded(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack.windows(needle.len()).any(|window| {
        window
            .iter()
            .zip(needle.iter())
            .all(|(byte, wanted)| byte.eq_ignore_ascii_case(wanted))
    })
}

/// Copy an opened descriptor to the sink, answering its last byte.
///
/// The last byte is what says whether a `cat` needs its own newline: a file
/// that ends in one already ended the line, and adding a second is the blank
/// line measured after every `cat` of a text file.
fn copy_input(ctx: &Context<'_>, descriptor: usize) -> Option<u8> {
    let mut chunk = [0u8; 128];
    let mut last = None;
    loop {
        let Ok(read) = ctx.sys.read(descriptor, &mut chunk) else {
            return last;
        };
        if read == 0 {
            return last;
        }
        ctx.out(&chunk[..read]);
        last = Some(chunk[read - 1]);
    }
}

/// Print a file's bytes, or say why they are not here.
fn print_file(ctx: &Context<'_>, path: &[u8]) -> bool {
    let Some(descriptor) = ctx.sys.open_read(path) else {
        ctx.out(b"shell: cannot open ");
        ctx.out(path);
        ctx.out(b"\n");
        return false;
    };
    let last = copy_input(ctx, descriptor);
    ctx.sys.close(descriptor);
    if last != Some(b'\n') {
        ctx.out(b"\n");
    }
    true
}

/// List a directory's entries, one to a line.
fn list_directory(ctx: &Context<'_>, path: &[u8]) -> bool {
    let mut name = [0u8; 64];
    let mut index = 0usize;
    loop {
        match ctx.sys.read_dir(path, index, &mut name) {
            ReadDir::Entry { len, .. } => {
                ctx.out(&name[..len]);
                ctx.out(b"\n");
                index += 1;
            }
            ReadDir::End | ReadDir::NotFound => return true,
            ReadDir::Error => {
                ctx.out(b"shell: cannot list ");
                ctx.out(path);
                ctx.out(b"\n");
                return false;
            }
        }
    }
}

/// `ls -l`: one entry per row, with mode, owner and size before the name.
///
/// `read_dir` supplies a name and a kind; the stat and ownership records are
/// asked for by that entry's full path, rebuilt in one buffer each row.  A
/// missing record prints `?` rather than a zero someone could mistake for a
/// real mode or size.
fn list_directory_long(ctx: &Context<'_>, path: &[u8]) -> bool {
    let mut name = [0u8; 64];
    let mut full = [0u8; PATH_BYTES];
    if path.len() >= full.len() {
        ctx.out(b"shell: path too long\n");
        return false;
    }
    full[..path.len()].copy_from_slice(path);
    let mut base = path.len();
    if base > 0 && full[base - 1] != b'/' {
        full[base] = b'/';
        base += 1;
    }
    let mut index = 0usize;
    let mut had_permission_error = false;
    loop {
        let (length, kind) = match ctx.sys.read_dir(path, index, &mut name) {
            ReadDir::Entry { len, kind } => (len, kind),
            ReadDir::End | ReadDir::NotFound => return !had_permission_error,
            ReadDir::Error => {
                ctx.out(b"shell: cannot list ");
                ctx.out(path);
                ctx.out(b"\n");
                return false;
            }
        };
        let take = length.min(full.len().saturating_sub(base + 1));
        full[base..base + take].copy_from_slice(&name[..take]);
        let entry = &full[..base + take];
        let permission = ctx.sys.permission_metadata(entry);
        match permission {
            Some(permission) => ctx.out(&mode_string(permission.mode, kind == FileKind::Directory)),
            None => ctx.out(b"----------"),
        }
        ctx.out(b" ");
        match permission {
            Some(permission) => {
                ctx.write_u32(permission.owner_uid);
                ctx.out(b"/");
                ctx.write_u32(permission.owner_gid);
            }
            None => ctx.out(b"?/?"),
        }
        ctx.out(b" ");
        let mut entry_denied = false;
        match ctx.sys.stat_result(entry) {
            Ok(stat) => ctx.write_u32(stat.size as u32),
            Err(StatError::PermissionDenied) => {
                entry_denied = true;
                had_permission_error = true;
                ctx.out(b"?");
            }
            Err(_) => ctx.out(b"?"),
        }
        ctx.out(b" ");
        match ctx.sys.file_timestamps(entry) {
            Some(timestamp) => ctx.write_u64(timestamp.modified),
            None => ctx.out(b"?"),
        }
        ctx.out(b" ");
        ctx.out(&name[..length]);
        if entry_denied {
            ctx.out(b" (permission denied)");
        }
        ctx.out(b"\n");
        index += 1;
    }
}

/// `ls --records`: one structured row per entry, with name, kind and size.
///
/// In a pipe whose next stage reads records the set goes on the context's
/// record channel, so the next command takes it without text ever being
/// rendered.  Otherwise it is rendered as a table, or as the machine form
/// `--csv`/`--json` named, so the same flag reads the same at a terminal.
fn list_directory_records(ctx: &mut Context<'_>, path: &[u8], form: RecordForm) -> bool {
    let mut name = [0u8; 64];
    let mut full = [0u8; PATH_BYTES];
    if path.len() >= full.len() {
        ctx.out(b"shell: path too long\n");
        return false;
    }
    full[..path.len()].copy_from_slice(path);
    let mut base = path.len();
    if base > 0 && full[base - 1] != b'/' {
        full[base] = b'/';
        base += 1;
    }
    let mut set = RecordSet::new(&ENTRY_SCHEMA);
    let mut index = 0usize;
    loop {
        let (length, kind) = match ctx.sys.read_dir(path, index, &mut name) {
            ReadDir::Entry { len, kind } => (len, kind),
            ReadDir::End | ReadDir::NotFound => break,
            ReadDir::Error => {
                ctx.out(b"shell: cannot list ");
                ctx.out(path);
                ctx.out(b"\n");
                return false;
            }
        };
        let take = length.min(full.len().saturating_sub(base + 1));
        full[base..base + take].copy_from_slice(&name[..take]);
        let entry = &full[..base + take];
        let size = ctx
            .sys
            .stat(entry)
            .map(|stat| stat.size as u64)
            .unwrap_or(0);
        let row = [
            Cell::Text(&name[..length]),
            Cell::Text(kind_name(kind)),
            Cell::Uint(size),
        ];
        if let Err(message) = set.push_row(&row) {
            ctx.out(b"shell: ls: ");
            ctx.out(message.as_bytes());
            ctx.out(b"\n");
            return false;
        }
        index += 1;
    }
    emit_produced_records(ctx, set, form);
    true
}

/// The structured rows a record operator consumes, or a diagnostic naming
/// the command that needed them.
fn structured_input(ctx: &mut Context<'_>, command: &[u8]) -> Option<RecordSet> {
    match ctx.records.take() {
        Some(set) => Some(set),
        None => {
            ctx.out(b"shell: ");
            ctx.out(command);
            ctx.out(b" needs structured input\n");
            None
        }
    }
}

/// Hand a record operator's result to the next stage that reads records, or
/// render it as a table when this stage ends the line.
fn emit_records(ctx: &mut Context<'_>, set: RecordSet) {
    if ctx.records.next_structured() {
        ctx.records.put(set);
    } else {
        let out = format_table(&set);
        ctx.out(&out);
    }
}

/// `where <field> <op> <value>`: keep the rows one comparison holds.
fn where_(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(set) = structured_input(ctx, b"where") else {
        return false;
    };
    let (Some(field), Some(op_token), Some(literal)) = (argv.get(1), argv.get(2), argv.get(3))
    else {
        ctx.out(b"shell: usage: where <field> <op> <value>\n");
        return false;
    };
    let Ok(field) = core::str::from_utf8(field) else {
        ctx.out(b"shell: where: field name is not text\n");
        return false;
    };
    let Some(op) = parse_compare_op(op_token) else {
        ctx.out(b"shell: where: unknown operator: ");
        ctx.out(op_token);
        ctx.out(b"\n");
        return false;
    };
    match where_filter(&set, field, op, literal) {
        Ok(filtered) => {
            emit_records(ctx, filtered);
            true
        }
        Err(message) => {
            ctx.out(b"shell: where: ");
            ctx.out(message.as_bytes());
            ctx.out(b"\n");
            false
        }
    }
}

/// `select <field>[,<field>...]`: project the named fields in order.
fn select_(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(set) = structured_input(ctx, b"select") else {
        return false;
    };
    if argv.len() < 2 {
        ctx.out(b"shell: usage: select <field>[,<field>...]\n");
        return false;
    }
    let mut names = Vec::new();
    for word in argv.iter().skip(1) {
        let Ok(text) = core::str::from_utf8(word) else {
            ctx.out(b"shell: select: field name is not text\n");
            return false;
        };
        for name in text.split(',') {
            if !name.is_empty() {
                names.push(name);
            }
        }
    }
    if names.is_empty() {
        ctx.out(b"shell: select needs a field\n");
        return false;
    }
    match select_fields(&set, &names) {
        Ok(projected) => {
            emit_records(ctx, projected);
            true
        }
        Err(message) => {
            ctx.out(b"shell: select: ");
            ctx.out(message.as_bytes());
            ctx.out(b"\n");
            false
        }
    }
}

/// `count`: the number of structured rows, as one row.
fn count(ctx: &mut Context<'_>, _argv: &[&[u8]]) -> bool {
    let Some(set) = structured_input(ctx, b"count") else {
        return false;
    };
    let counted = count_rows(&set);
    emit_records(ctx, counted);
    true
}

/// `format <table|csv|json>`: render structured rows as text.
fn format(ctx: &mut Context<'_>, argv: &[&[u8]]) -> bool {
    let Some(set) = structured_input(ctx, b"format") else {
        return false;
    };
    let kind = argv.get(1).copied().unwrap_or(b"table");
    let out = match kind {
        b"table" => format_table(&set),
        b"csv" => format_csv(&set),
        b"json" => format_json(&set),
        _ => {
            ctx.out(b"shell: format: unknown kind: ");
            ctx.out(kind);
            ctx.out(b"\n");
            return false;
        }
    };
    ctx.out(&out);
    true
}
