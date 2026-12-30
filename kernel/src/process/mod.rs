//! kernel/src/process/mod.rs
//!
//! One program, running at EL0, calling back into the kernel.
//!
//! What the kernel does with a program's supervisor call: two kinds of
//! answer.  The calls whose object lives in the scheduler or the pipe
//! `Exit`, `Sleep`, a pipe's `Read` and `Write`, `Fork`, `ExecProcess`,
//! `GetPid`, `GetPpid`, the three waits and `Pipe`, are served here,
//! because their object is.  Everything else is forwarded to the registry's
//! table, after this file has done the one thing only it can do: turned the
//! ring-3 words into the borrows the handlers take.  A number with neither
//! a branch here nor a handler in the table answers `NotImplemented`.
//!
//! The image a program runs is machine code, so it lives in `arch` and this
//! file asks for it.  An array here would have to be right for three
//! architectures, and there is no array that is: `svc` and `x8` are aarch64's,
//! `int $0x80` and `eax` are x86_64's.  The two moved to their machines in the
//! change that added the second machine's ring 3, and the comment that
//! described them stayed behind for a while afterwards.
//!
//! ## Sleeping
//!
//! `Sleep` is the first call that does not answer immediately.  It records a
//! deadline in the scheduler and answers `Exit`-shaped, not because the
//! program has ended, but because the frame the handler holds must describe
//! what runs next, and what runs next is another task.  The program resumes
//! when the timer wakes it, with its context exactly as the trap saved it.

/// A program's bytes, for a caller that writes them into a frame.
///
/// Asked of the machine: a program is machine code, and the array is this
/// architecture's, `svc` and `x8` on aarch64, `int $0x80` and `eax` on x86_64.
/// The kernel names one function and gets whichever machine answered.
pub fn program_bytes(number: u16) -> [u8; arch::PROGRAM_LEN] {
    arch::program_bytes(number)
}

/// A program's length in bytes.
pub const PROGRAM_LEN: usize = arch::PROGRAM_LEN;

/// The number of the program that reads the pipe.
pub const PIPE_READER: u16 = arch::PIPE_READER;

/// The number of the program that writes to it.
pub const PIPE_WRITER: u16 = arch::PIPE_WRITER;

/// Where the `n`th program's pages go.
///
/// Each program gets a gigabyte of the user window, far more than it uses and
/// far enough apart that one overrunning its pages cannot reach another's.  The
/// spacing is the point: two programs at the same address would be two programs
/// whose address spaces differ and whose *virtual* addresses collide, which is
/// correct and makes a log that says "0x80_0000_0000" twice less useful.
pub const fn program_base(number: u16) -> usize {
    crate::address_space::USER_BASE + (number as usize) * 0x4000_0000
}

/// Where the `n`th program's stack top is.
///
/// The **end** of the stack page, not its start.  The page is mapped at
/// `program_base + 0x1000`, and a stack pointer at its first byte has no stack:
/// the first `push` writes the byte before it, which is unmapped.  Every
/// earlier program ran without touching the stack, so this was invisible until
/// one did, the pipe reader's first instruction is a load from `[rsp]`, and it
/// took a page fault.
pub const fn program_stack_top(number: u16) -> usize {
    program_base(number) + 0x2000
}

/// The page the `n`th program's stack lives on.
pub const fn program_stack_page(number: u16) -> usize {
    program_base(number) + 0x1000
}

/// How far below the stack top `exec` starts the image it hands over.
///
/// The stack's top is a boundary, not storage, the same rule the boot's
/// hand-over keeps, so `exec` writes its words below it and starts the image
/// with the pointer moved down to them.  The block is the one inheritance an
/// `exec` has, and it is four words followed by strings:
///
/// | word | what |
/// |---|---|
/// | `[sp + 0]` | a user pointer to the NUL-terminated path |
/// | `[sp + 8]` | how many arguments the program was given |
/// | `[sp + 16]` | a user pointer to the first argument's bytes |
/// | `[sp + 24]` | a user pointer to the environment's records |
///
/// The path sits at [`EXEC_PATH_OFFSET`] and the arguments after it, and the
/// environment's records after those, so a program that only wants the path
/// reads the word it always did.  A program with no arguments gets a zero count
/// and an argument pointer that names the empty string, which is why `ArgCount`
/// answering zero is a fact rather than a refusal.  The environment is the one
/// record [`DEFAULT_ENVIRONMENT`] names, because this kernel has no caller to
/// pass one and no call to set one; a spawner-passed environment is a third
/// word on the spawn calls, which is an ABI decision for 1.0.
///
/// The 96 is deliberate: a program's own push writes below its hand-over
/// pointer, 16 bytes down on aarch64 and riscv64, 8 on x86_64, and the
/// first version's 64-byte block put the path's tail *inside* that push
/// zone.  The aarch64 parent's push overwrote the path's `t` and NUL with
/// the pointer's own bytes, the copy read a truncated string, and the exec
/// failed with a path nobody could have guessed.  The block now ends 32
/// bytes below the hand-over pointer, past every machine's push write.  The
/// size is 512 and not 256 because of what a legal spawn may put in it: a
/// path of 128 bytes and an argument string of 128, each with their
/// terminators, plus the environment's record, is 300 bytes from the block's
/// 32-byte header -- more than the 256 the first version reserved, which a
/// worst-case spawn would have written past the block's top and into the
/// hand-over push the size exists to protect.
pub const EXEC_BLOCK_BYTES: usize = 512;

/// Where in the `exec` block the path's bytes begin.
///
/// Past the four words the block starts with: the path pointer, the argument
/// count, the argument pointer and the environment pointer.  The first version
/// left this at 16, which is where the argument pointer now sits, and writing
/// one over the other destroyed the path: measured, a program that read `[sp]`
/// got a pointer to a string whose first byte was part of a word that had been
/// overwritten.
pub const EXEC_PATH_OFFSET: usize = 32;

/// The environment every program is started with, as NUL-terminated records.
///
/// One record, and it is the one fact about this system the kernel can state
/// without asking anything: the directory the image's own programs live in, so
/// a program that wants to run another has a place to look.  A kernel-written
/// environment and not an inherited one, because there is nothing to inherit
/// -- the boot's first program has no parent that typed one -- and no call to
/// set one; `EnvCount` answers the record count and `EnvValue` copies a
/// record, and both are answers about bytes this kernel really wrote.
pub const DEFAULT_ENVIRONMENT: &[u8] = b"PATH=/system/bin";

/// What the kernel does with a program's supervisor call.
///
/// `Write` prints a fixed line, the program's arguments are not read, because
/// a pointer in a register is an address this kernel has no way to validate
/// yet, and reading one would be trusting a value from ring 3.  `Exit` ends the
/// program.  Everything else answers `NotImplemented`, which is what the
/// registry would say anyway and says here without a lookup.
/// Run the device work a tick asked for, then serve the call.
///
/// The drain is **before** the handler and not after it, which is the whole
/// point: a program reading the console makes a call in a loop, and input the
/// previous tick asked for has to be in the queue when **this** read looks at
/// it.  Draining after the answer was the first version and it was measured
/// failing: two boots in eight reached the shell's prompt without the byte the
/// gate types, because each read found the queue as it was a moment earlier.
///
/// It is here rather than in each family because every ring-3 call passes
/// through this one function, and a drain placed per-family would be a place
/// to forget.
#[cfg(target_os = "none")]
pub fn serve(call: arch::CallFrame, frame: &mut arch::Context) -> arch::CallOutcome {
    crate::deferred::run();
    // Before any argument is read: when any process has sibling threads, a
    // sibling that is unmapping pages has to know that no call of this process
    // holds a pointer into them.
    let _call_guard = if crate::shootdown::call_tracking_active() {
        crate::scheduler::current_pid().map(crate::shootdown::enter_call)
    } else {
        None
    };
    serve_inner(call, frame)
}

#[cfg(target_os = "none")]
fn serve_inner(call: arch::CallFrame, frame: &mut arch::Context) -> arch::CallOutcome {
    use arch::CallOutcome;

    let Some(number) = syscall::SyscallNumber::from_number(call.number) else {
        return CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotImplemented));
    };
    match dispatch::entry(number) {
        dispatch::Entry::Typed { decode, execute } => {
            let memory = dispatch::KernelMemory;
            match decode(number, call.arguments, &memory) {
                Ok(request) => {
                    let mut environment = dispatch::KernelExecution { frame };
                    let mut diagnostics = dispatch::SerialDiagnostics;
                    execute(&request, &mut environment, &mut diagnostics)
                }
                Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
            }
        }
        // The memory family builds its own context from one identity snapshot,
        // so the dispatcher does not take the scheduler's lock for a caller
        // pid the family never reads.  Every other family receives the pid it
        // uses to own descriptors.
        dispatch::Entry::Family(dispatch::Family::Memory) => {
            serve_family(dispatch::Family::Memory, call, frame, call.number, None)
        }
        dispatch::Entry::Family(family) => {
            let caller = crate::scheduler::current_pid();
            serve_family(family, call, frame, call.number, caller)
        }
        dispatch::Entry::NotImplemented(reason) => {
            debug_assert!(!reason.is_empty());
            CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotImplemented))
        }
    }
}

/// Route one number to the family function that still serves it.
#[cfg(target_os = "none")]
fn serve_family(
    family: dispatch::Family,
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> arch::CallOutcome {
    use dispatch::Family;
    let served = match family {
        Family::Introspect => serve_introspect(call, frame, number, caller),
        Family::Identity => serve_identity(call, frame, number, caller),
        Family::Futex => serve_futex(call, frame, number),
        Family::Memory => serve_memory(call, frame, number, caller),
        Family::Timer => serve_timer(call, frame, number, caller),
        Family::Epoll => serve_epoll(call, frame, number, caller),
        Family::Mq => serve_mq(call, frame, number, caller),
        Family::App => serve_app(call, frame, number, caller),
        Family::Mount => serve_mount(call, frame, number, caller),
        Family::Power => serve_power(call, frame, number, caller),
        Family::Gpu => serve_gpu(call, frame, number, caller),
        Family::Service => serve_service(call, frame, number, caller),
        Family::Network => serve_network(call, frame, number, caller),
        Family::Io => serve_io(call, frame, number, caller),
    };
    served.unwrap_or_else(|| {
        arch::CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotImplemented))
    })
}

// The families, each in a file of its own.  `serve` is the list; a family is
// the branches, and the split is by what a call does rather than by length.
#[cfg(target_os = "none")]
mod app;
// The wrappers are called from target-only handlers; a host build has no
// syscalls and no lines to keep quiet.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
pub(crate) mod diag;
mod dispatch;
#[cfg(target_os = "none")]
mod epoll;
#[cfg(target_os = "none")]
mod futex;
#[cfg(target_os = "none")]
mod gpu;
#[cfg(target_os = "none")]
mod identity;
#[cfg(target_os = "none")]
pub(crate) use identity::privileged;
#[cfg(target_os = "none")]
mod introspect;
#[cfg(target_os = "none")]
mod io;
mod lifecycle;
#[cfg(target_os = "none")]
mod memory;
#[cfg(target_os = "none")]
mod mount;
#[cfg(target_os = "none")]
mod mq;
#[cfg(target_os = "none")]
mod network;
// The audit half of this family is also used by `audit_persist`, whose host
// tests need the record encoding.  Only the machine's calls inside the file
// are gated, so the module itself can be built on either host.
pub(crate) mod power;
#[cfg(target_os = "none")]
mod service;
mod signals;
#[cfg(target_os = "none")]
mod timer;

#[cfg(target_os = "none")]
use app::serve_app;
#[cfg(target_os = "none")]
use epoll::serve_epoll;
#[cfg(target_os = "none")]
use futex::serve as serve_futex;
#[cfg(target_os = "none")]
use gpu::serve_gpu;
#[cfg(target_os = "none")]
use identity::serve_identity;
#[cfg(target_os = "none")]
use introspect::serve_introspect;
#[cfg(target_os = "none")]
use io::serve_io;
#[cfg(target_os = "none")]
use memory::serve_memory;
#[cfg(target_os = "none")]
use mount::serve_mount;
#[cfg(target_os = "none")]
use mq::serve_mq;
#[cfg(target_os = "none")]
use network::serve_network;
#[cfg(target_os = "none")]
use power::serve_power;
#[cfg(target_os = "none")]
use service::serve_service;
#[cfg(target_os = "none")]
use timer::serve_timer;

/// The mask bits the ABI defines: one per signal, `1..=31`, except
/// `SIGKILL`.
///
/// Bit 0 and everything above the range are signals this ABI does not
/// define, and a mask word that named one would be a promise about a signal
/// no send can carry.  `SIGKILL` is refused as well because it is neither
/// blockable nor catchable: a process cannot hold back its own termination.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
const SIGNAL_KNOWN_MASK: usize = 0xFFFF_FDFE;

/// The byte length of the ABI's `ProcessSignalRecord`, the record `WaitSignal`
/// answers with: three words, signal, sender, payload.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
const SIGNAL_RECORD_BYTES: usize = 24;

/// Write a `ProcessSignalRecord` into the caller's memory, little-endian word
/// by word, the same layout rule `Stat`'s record keeps.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
fn write_signal_record(buffer: &mut [u8], signal: usize, sender_pid: u32, payload: usize) {
    buffer[..8].copy_from_slice(&signal.to_le_bytes());
    buffer[8..16].copy_from_slice(&(sender_pid as usize).to_le_bytes());
    buffer[16..24].copy_from_slice(&payload.to_le_bytes());
}

/// Copy a NUL-terminated path out of the caller's memory, answering it as a
/// `&str` that borrows the buffer the caller hands in.
///
/// One shape for both `Open` and `ExecProcess`, which take the same kind of
/// argument: an address in the caller's memory.  Every byte is checked against
/// the user window before it is read, the length is bounded, the string must
/// be UTF-8, and the copy happens once, the caller's bytes are the kernel's
/// for the length of the call, which is what makes the rest of the handler
/// ordinary kernel code.  The buffer is the caller's: the borrow must not
/// outlive the stack slot the copied bytes live in.
/// Read a length-delimited name out of the caller's memory.
///
/// The calls that name a host take a pointer and a length rather than a
/// NUL-terminated string, which is the one difference between them and a
/// path: a name is bytes and its length is the caller's, so there is nothing
/// to scan for.  The bytes are checked to be UTF-8 here, because a name is
/// text a program will print and a handler that took a byte string would put
/// a program's chosen garbage into the log.
#[cfg(target_os = "none")]
fn copy_user_name(
    name_ptr: usize,
    length: usize,
    bytes: &mut [u8; NAME_MAX],
) -> Result<&str, abi::Error> {
    if length == 0
        || length > NAME_MAX
        || !crate::address_space::user_range(name_ptr, length, false)
    {
        return Err(abi::Error::InvalidArgument);
    }
    // SAFETY: the range is inside the user window and mapped in the calling
    // task's own root, which `user_range` checked, and the pages behind it are
    // that task's mappings, installed on this CPU.
    let source = unsafe { core::slice::from_raw_parts(name_ptr as *const u8, length) };
    bytes[..length].copy_from_slice(source);
    core::str::from_utf8(&bytes[..length]).map_err(|_| abi::Error::InvalidArgument)
}

/// The longest name a call that names a host moves in one buffer, from the
/// ABI that states it.
#[cfg(target_os = "none")]
const NAME_MAX: usize = abi::network::HOST_NAME_MAX;

#[cfg(target_os = "none")]
fn copy_user_path(path_ptr: usize, bytes: &mut [u8; OPEN_PATH_MAX]) -> Result<&str, abi::Error> {
    let mut length = 0;
    loop {
        // The add is checked, not the sum: `path_ptr + length` overflows for a
        // pointer near the top of the address space, which a debug build turns
        // into a panic **in the kernel** and a release build into a wrapped
        // number that the window check would then judge on its own, probably
        // admitting it.  A caller that names `usize::MAX` is one the kernel
        // must refuse, not one it computes an address for.
        let Some(address) = path_ptr.checked_add(length) else {
            return Err(abi::Error::InvalidArgument);
        };
        if length == OPEN_PATH_MAX || !crate::address_space::user_range(address, 1, false) {
            return Err(abi::Error::InvalidArgument);
        }
        // SAFETY: the byte is in the user window and mapped in the calling
        // task's own root, which `user_range` just checked.
        let byte = unsafe { *(address as *const u8) };
        bytes[length] = byte;
        if byte == 0 {
            break;
        }
        length += 1;
    }
    core::str::from_utf8(&bytes[..length]).map_err(|_| abi::Error::InvalidArgument)
}

/// A syscall context carrying the caller's pid, label and ids from one lock.
///
/// The kernel reads the three facts together at entry, so a handler's policy
/// check does not take the scheduler's lock a second time.  Root derives the
/// system label every boot program had; a lowered uid derives the user label.
/// A caller with no running task, the host tests and kernel-internal probes,
/// falls back to the system label the decoders carried previously.
pub(crate) fn caller_context(number: usize, args: [usize; 6]) -> syscall::SyscallContext {
    match crate::scheduler::current_identity() {
        Some((pid, uid, gid)) => syscall::SyscallContext::new(number, args)
            .with_identity(security::token::SecurityToken::mac_label_for_uid(uid))
            .with_caller(pid)
            .with_caller_ids(uid, gid),
        None => syscall::SyscallContext::new(number, args)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::programs::BOOT_PROCESS),
    }
}

/// The security token for the calling process's identity.
///
/// A context built by [`caller_context`] carries the caller's real uid and
/// gid; a host test or a kernel call with no process falls back to the label
/// token `for_mac_type`, which does not bypass the mode bits.
pub(crate) fn caller_token(context: &syscall::SyscallContext) -> security::token::SecurityToken {
    match (context.caller_uid, context.caller_gid) {
        (Some(uid), Some(gid)) => security::token::SecurityToken::for_caller(uid, gid),
        _ => security::token::SecurityToken::for_mac_type(
            context
                .identity
                .unwrap_or(security::mac::MAC_TYPE_UNLABELED),
        ),
    }
}

/// The most bytes one call carries through a kernel buffer.
///
/// A datagram is never longer, and a stream or a pipe answers a short read for
/// the rest, which is what its caller already loops on.
#[cfg(target_os = "none")]
const BOUNCE_MAX: usize = 64 * 1024;

/// A kernel buffer for a call that answers bytes, at most `length` long.
///
/// A read that parks asks its question again under the scheduler's lock, and a
/// page a fork shared is writable only through a fault whose resolver takes
/// that same lock.  Writing the program's buffer from there is a CPU waiting
/// for itself, and writing it under the object's own lock is the same wait in
/// two steps: this CPU holds the ring and wants the scheduler, the other holds
/// the scheduler and wants the ring.  So the bytes land here, and
/// [`copy_to_user`] moves them once every lock is down.
///
/// `OutOfMemory` rather than an abort when the heap has no room: the length is
/// the program's word.
#[cfg(target_os = "none")]
fn bounce_buffer(length: usize, limit: usize) -> Result<alloc::vec::Vec<u8>, abi::Error> {
    let length = length.min(limit);
    let mut buffer = alloc::vec::Vec::new();
    buffer
        .try_reserve_exact(length)
        .map_err(|_| abi::Error::OutOfMemory)?;
    buffer.resize(length, 0);
    Ok(buffer)
}

/// Validate a user write buffer and eagerly resolve any copy-on-write pages
/// inside it before a kernel store touches the range.
///
/// On riscv64 a supervisor store to a read-only COW page raises an unhandled
/// fault instead of invoking the user write-fault resolver.  Resolving here
/// keeps kernel writes portable and lock-order safe.
#[cfg(target_os = "none")]
pub(crate) fn prepare_user_write(address: usize, length: usize) -> bool {
    if length == 0 {
        return true;
    }
    if !crate::address_space::user_range(address, length, true) {
        return false;
    }
    let Some(root) = arch::installed_root_table() else {
        return false;
    };
    let first = address & !(paging::PAGE_SIZE - 1);
    let last = (address + length - 1) & !(paging::PAGE_SIZE - 1);
    let mut page = first;
    while page <= last {
        let writable = crate::address_space::permissions_of(root, page)
            .is_some_and(|perms| perms.is_some_and(|set| set.writable));
        if !writable {
            let resolved =
                crate::scheduler::with_current_space(crate::per_cpu::current_slot(), |space| {
                    crate::address_space::resolve_copy_on_write(space, page)
                })
                .unwrap_or(false);
            if !resolved {
                return false;
            }
        }
        page += paging::PAGE_SIZE;
    }
    true
}

/// Move bytes the kernel holds into a range `user_range` admitted for writing.
///
/// The caller holds no lock: resolving a copy-on-write page takes the
/// scheduler's lock before the store.
#[cfg(target_os = "none")]
fn copy_to_user(address: usize, bytes: &[u8]) {
    if !prepare_user_write(address, bytes.len()) {
        return;
    }
    // SAFETY: `prepare_user_write` verified the range is inside the user window
    // and resolved any COW page so every page touched is writable in this
    // task's root; `bytes` is kernel memory the range cannot overlap.
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), address as *mut u8, bytes.len()) };
}

/// Take one datagram from a bound socket, answering the call's status word and
/// how many bytes of the sender record it filled.
///
/// `None` is "nothing arrived", which is the caller's signal to park;
/// `Some` is the answer, the byte count, or an error encoded the ABI's way.
/// The sender record is written here, because the receive that answers and
/// the re-check under the park's lock must fill the same record the same
/// way, and one writer is how that stays true.
#[cfg(target_os = "none")]
fn receive_datagram_answer(
    socket: &alloc::sync::Arc<crate::net::UdpSocket>,
    destination: &mut [u8],
    sender: &mut [u8],
) -> Option<(usize, usize)> {
    match socket.try_recv(destination) {
        Err(error) => Some((abi::syscall::encode_error(error), 0)),
        Ok(None) => None,
        Ok(Some((source, source_port, count))) => {
            // The record's shape follows the address's family.  A caller that
            // passes the flag gets the sixteen-byte record it asked for; one
            // that passes zero gets the two-word record it always did, and a
            // datagram from an IPv6 peer has no two-word form, which is why
            // this answers `InvalidArgument` rather than truncating an
            // address into a word a program would read as something else.
            let filled = match source {
                net::address::Address::V4(bytes) => {
                    let record = abi::network::UdpSenderRecord {
                        address: abi::network::pack_address(bytes),
                        port: source_port as usize,
                    };
                    sender[..8].copy_from_slice(&record.address.to_le_bytes());
                    sender[8..16].copy_from_slice(&record.port.to_le_bytes());
                    abi::network::UDP_SENDER_RECORD_SIZE
                }
                net::address::Address::V6(bytes) => {
                    if sender.len() < abi::network::UDP_SENDER6_RECORD_SIZE {
                        return Some((abi::syscall::encode_error(abi::Error::InvalidArgument), 0));
                    }
                    sender[..16].copy_from_slice(&bytes);
                    sender[16..16 + core::mem::size_of::<usize>()]
                        .copy_from_slice(&(source_port as usize).to_le_bytes());
                    abi::network::UDP_SENDER6_RECORD_SIZE
                }
            };
            Some((count, filled))
        }
    }
}

/// Write four bytes as a dotted quad, from the word the ABI packs them in.
///
/// The same shape `devices.rs`'s writer is, one layer down: a byte per
/// octet, through `write_str`, so the line stays one line.
#[cfg(target_os = "none")]
fn write_ipv4_word(word: usize) {
    for (index, byte) in abi::network::unpack_address(word).iter().enumerate() {
        if index != 0 {
            arch::serial::write_str(".");
        }
        arch::serial::write_u32(*byte as u32);
    }
}

/// The name a `Stat` evidence line prints for the ABI's kind word.
///
/// The words are the log's, not the wire's: the record carries the number,
/// and a boot line that printed the number would be one a reader had to
/// decode against the ABI to read at all.
#[cfg(target_os = "none")]
fn stat_kind_name(kind: usize) -> &'static str {
    match kind {
        abi::fs::FILE_KIND_DIRECTORY => "directory",
        abi::fs::FILE_KIND_FILE => "file",
        abi::fs::FILE_KIND_DEVICE => "device",
        abi::fs::FILE_KIND_SYMLINK => "symlink",
        _ => "unknown",
    }
}

/// The longest path a ring-3 `Open` or `ExecProcess` may name.
///
/// The registry's [`PATH_MAX`](crate::syscall::PATH_MAX) is the format's bound;
/// this is the copy's, because the copy happens on a trap stack that one page
/// of memory has to hold, frame and all.  A path this kernel mounts is a few
/// dozen bytes, and a caller that needs more is a caller a later change can
/// serve from the heap.
#[cfg(target_os = "none")]
const OPEN_PATH_MAX: usize = 128;

#[cfg(target_os = "none")]
/// Hand a built context to the installed registry, and turn its answer into
/// the outcome a program reads.
///
/// One spelling of the registry round-trip: the success value goes back as the
/// call's answer, a registry error goes back encoded the ABI's own way, and no
/// registry at all answers `NotImplemented`, which is the same word the
/// fallthrough below answers for a number no handler serves.
fn through_registry(
    context: &mut syscall::SyscallContext,
    path: Option<&str>,
    second_path: Option<&str>,
    buffer: Option<&mut [u8]>,
) -> arch::CallOutcome {
    let mut arguments = crate::syscall::Arguments {
        context,
        path,
        second_path,
        buffer,
        read_buffer: None,
        second_buffer: None,
    };
    finish_registry_call(&mut arguments)
}

/// [`through_registry`] for calls whose primary user buffer is read-only.
#[cfg(target_os = "none")]
fn through_registry_read(
    context: &mut syscall::SyscallContext,
    path: Option<&str>,
    read_buffer: Option<&[u8]>,
    second_buffer: Option<&[u8]>,
) -> arch::CallOutcome {
    let mut arguments = crate::syscall::Arguments {
        context,
        path,
        second_path: None,
        buffer: None,
        read_buffer,
        second_buffer,
    };
    finish_registry_call(&mut arguments)
}

/// [`through_registry`] with a second read-only buffer.
///
/// `SetXattr` and `GetXattr` are the two calls that name two buffers, and this
/// is the reason it exists rather than a fifth parameter on every other caller:
/// a call that carries a name and a value reaches the registry here, and every
/// call that carries one goes through the four-argument form above.
///
/// Target only: the calls that carry two windows are the ones the trap path
/// hands a caller's memory to, and a host has no trap path.
#[cfg(target_os = "none")]
fn through_registry_with(
    context: &mut syscall::SyscallContext,
    path: Option<&str>,
    second_path: Option<&str>,
    buffer: Option<&mut [u8]>,
    second_buffer: Option<&[u8]>,
) -> arch::CallOutcome {
    let mut arguments = crate::syscall::Arguments {
        context,
        path,
        second_path,
        buffer,
        read_buffer: None,
        second_buffer,
    };
    finish_registry_call(&mut arguments)
}

/// The decoded `FileTimestamps` path's registry call.
///
/// The typed decoder has already copied and validated the path and record
/// range, so this builds the context the registry handler takes and returns
/// the handler's answer as the error or success the executor expects.
#[cfg(target_os = "none")]
pub(crate) fn file_timestamps_from_ring3(
    path: &str,
    record: usize,
    length: usize,
) -> Result<(), abi::Error> {
    if !prepare_user_write(record, length) {
        return Err(abi::Error::InvalidArgument);
    }
    let number = syscall::SyscallNumber::FileTimestamps as usize;
    let mut context = crate::process::caller_context(number, [0, 0, 0, 0, 0, 0]);
    // SAFETY: `prepare_user_write` verified the range is writable and resolved
    // any COW page in the calling task's own root before acquiring REGISTRY.
    let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
    match through_registry(&mut context, Some(path), None, Some(destination)) {
        arch::CallOutcome::Return(status) => abi::syscall::decode_result(status).map(|_| ()),
        arch::CallOutcome::Exit => Err(abi::Error::InternalError),
    }
}

/// `QueryProcess`'s production half, called by the typed executor.
#[cfg(target_os = "none")]
pub(crate) fn query_process_from_ring3(
    pid: u32,
    record: usize,
    length: usize,
) -> Result<(), abi::Error> {
    introspect::query_process_from_ring3(pid, record, length)
}

/// Serve one call and act on its outcome.
///
/// The wake and the yield are here rather than in a handler because a handler
/// runs with the registry's lock held, and the scheduler's lock is one a parked
/// task holds while it re-checks its fact: a wake from inside one is a lock
/// order two CPUs can invert.  Both entry points above end here so the two
/// copies of that rule cannot drift.
#[cfg(target_os = "none")]
fn finish_registry_call(arguments: &mut crate::syscall::Arguments<'_>) -> arch::CallOutcome {
    match crate::syscall::serve(arguments) {
        Some(Ok(dispatch)) => {
            // A call that made something a parked task waits for wakes
            // **here**, after the registry's lock is gone: a handler runs with
            // that lock held, and the scheduler's lock is one a parked task
            // holds while it re-checks its fact, so a wake from inside the
            // handler is a lock order two CPUs can invert.
            if dispatch.wake {
                // The wake is here and not in the handler: a handler runs with
                // the registry's lock held, and a parked task holds the
                // scheduler's while it re-checks its fact, so a wake from
                // inside one is a lock order two CPUs can invert.
                #[cfg(target_os = "none")]
                {
                    let woken = crate::scheduler::wake_blocked();
                    if woken > 0 {
                        // SAFETY: the boot's own IPI path, installed before
                        // any program ran.
                        unsafe { arch::send_ipi_to_others() };
                    }
                    arch::serial::write_str("protofire: a local connect woke ");
                    arch::serial::write_u32(woken as u32);
                    arch::serial::write_str(" blocked task(s), descriptor ");
                    arch::serial::write_u32(dispatch.value as u32);
                    arch::serial::write_str("\n");
                }
                #[cfg(not(target_os = "none"))]
                let _ = dispatch.value;
            }
            arch::CallOutcome::Return(dispatch.value)
        }
        Some(Err(error)) => arch::CallOutcome::Return(abi::syscall::encode_error(error)),
        None => arch::CallOutcome::Return(abi::syscall::encode_error(abi::Error::NotImplemented)),
    }
}

/// What the program's `Write` prints.
///
/// Fixed, and the program passes no pointer: a program's buffer is an address
/// in ring 3, and this kernel has no way to check one yet.  A handler that
/// dereferenced `x1` would be reading whatever the program put there, which is
/// the promise `kernel/src/syscall/mod.rs` refuses to make, and this is the
/// same refusal one layer down.
/// The length `Write` answers with.
///
/// A program compares nothing today, the return path is proven by the exit
/// status of a program that does, but the number is what the call answers and
/// a program that read `x0` would find it here.
#[cfg(target_os = "none")]
const PROGRAM_OUTPUT: usize = 21;

#[cfg(test)]
mod tests {
    /// A program's pages are in its own window, and two windows do not overlap.
    ///
    /// The spacing is what makes an overrun visible: two programs at one
    /// address would be two whose virtual addresses collide, and a fault in one
    /// would read as a fault in the other.
    #[test]
    fn two_programs_get_different_windows() {
        let one = super::program_base(1);
        let two = super::program_base(2);
        assert_ne!(one, two);
        assert!(one >= crate::address_space::USER_BASE);
        assert!(
            two - one >= 0x4000_0000,
            "a gigabyte apart, so an overrun does not reach the next program"
        );
        assert!(super::program_stack_top(1) > super::program_base(1));
        assert!(super::program_stack_top(1) < super::program_base(2));
        assert!(
            super::program_stack_page(1) < super::program_stack_top(1),
            "the stack page is below the pointer that starts in it"
        );
    }
}
