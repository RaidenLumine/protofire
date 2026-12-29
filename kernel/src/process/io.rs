//! kernel/src/process/io.rs
//!
//! The descriptor calls: a pipe, and the filesystem through `open`, `read`,
//! `write`, `stat`, the `*At` forms and the directory calls.
//!
//! One family of `serve`'s branches, moved out so the dispatcher reads as a
//! list of families.  `None` means this family does not serve `number` and
//! `serve` tries the next one; `Some(outcome)` is the call's answer and ends
//! the dispatch.

use super::BOUNCE_MAX;
use super::OPEN_PATH_MAX;
use super::PROGRAM_OUTPUT;
use super::bounce_buffer;
use super::copy_to_user;
use super::copy_user_path;
use super::stat_kind_name;
use super::through_registry;
use super::through_registry_read;
use super::through_registry_with;

/// Show the bytes the boot's pipe reader read back, on the console and in the
/// serial log.
///
/// The gate used only to assert the wake, so a writer that sent the wrong
/// bytes passed it: x86 read its payload from `[rsp+16]` while the boot left
/// it at `[rsp+8]`, and sent four zero bytes on every boot.  Reporting what
/// the reader actually got makes that a named line rather than a wake with
/// no evidence of what woke it.
///
/// Only the boot's own demonstration pipe is reported.  `is_boot_demonstration`
/// stays true after the reader parks, unlike `needs_parked_reader`, so the
/// line survives the wake; every other pipe, including a shell's `echo | cat`,
/// keeps its bytes private.  Bytes outside printable ASCII are drawn as `.`
/// so a zero payload shows up as `....` instead of four invisible NULs.
fn report_boot_pipe_read(pipe: &crate::pipe::Pipe, bytes: &[u8]) {
    if bytes.is_empty() || !pipe.is_boot_demonstration() {
        return;
    }
    // One `write_str`, not a `write_str` prefix followed by `write_byte`s:
    // `write_str` buffers a line per CPU and flushes it at the newline, while
    // `write_byte` goes straight to the port.  Mixing them put this line's
    // bytes ahead of its prefix and spliced the next program's announcement
    // into the middle.  Assemble the whole line first and write it once.
    let prefix = b"protofire: the pipe reader read back ";
    let mut line = [0u8; 64];
    let mut at = 0;
    line[..prefix.len()].copy_from_slice(prefix);
    at += prefix.len();
    for &byte in bytes.iter().take(line.len() - at - 1) {
        line[at] = if (0x20..=0x7e).contains(&byte) {
            byte
        } else {
            b'.'
        };
        at += 1;
    }
    line[at] = b'\n';
    at += 1;
    if let Ok(text) = core::str::from_utf8(&line[..at]) {
        arch::serial::write_str(text);
    }
}

mod paths;
mod reads;
mod registry;
mod stream_reads;
mod streams;
mod writes;

/// Dispatch one descriptor call, trying each family in the order the ABI
/// gives them.  A family answers with `Some`; `None` hands the number to the
/// next, so the boot's pipe read is tried before the last stream read.
pub(crate) fn serve_io(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    let _ = (&call, &*frame, number, caller);
    if let Some(outcome) = writes::serve_writes(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = streams::serve_streams(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = reads::serve_reads(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = registry::serve_registry(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = paths::serve_paths(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = stream_reads::serve_stream_reads(call, frame, number, caller) {
        return Some(outcome);
    }
    None
}
