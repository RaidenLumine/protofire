//! kernel/src/process/app.rs
//!
//! The app's own calls: what it was started with, where it is, and the four
//! calls that move a process aside or hand memory back.
//!
//! ## What this family serves
//!
//! `ImagePath` answers the path this process was started from, which the
//! `exec` block carries.  `ArgCount` answers one for a program started with a
//! string and zero for one started without, and `EnvCount` answers the records
//! the kernel wrote into the same block: those are facts about what the caller
//! handed over, and not stubs.  `CurrentDir` and `SetCurrentDir` read and write
//! the task's directory, and `AT_FDCWD` resolves against it.  `Yield` gives the
//! CPU up.
//!
//! ## What is refused, and why
//!
//! `AppId`, `AppVersion`, `ManifestPath`, `CompactMemory`, `Mlock`, `Munlock`
//! and `Madvise` are refused by name.  The first three are facts about a
//! package system this kernel does not have; `CompactMemory` needs a
//! compactor; and the three memory calls need a pager, which a machine with no
//! swap has nothing for.  Each refusal is the answer for "this build has no
//! meaning for that number", which is what a caller can act on, rather than a
//! success it cannot.

use abi::Error;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// The most bytes an image path may hold, which is the mount path's bound.
const IMAGE_PATH_MAX: usize = abi::fs::MOUNT_PATH_MAX;

/// Serve the app family, or answer `None` for another number.
pub(crate) fn serve_app(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    let _ = frame;
    let _ = caller;
    if number == SyscallNumber::ImagePath as usize {
        return Some(image_path(call));
    }
    if number == SyscallNumber::ArgCount as usize {
        // One string or none, and never a split: `SpawnProcess` and
        // `ExecProcess` hand the kernel the caller's argument text unchanged,
        // and splitting it on spaces is quoting's job.  So a program was given
        // one argument when its text is not empty, and zero when it is, which
        // is what an existing caller that passed nothing still sees.
        let count = match crate::scheduler::current_arguments() {
            Some(arguments) if !arguments.is_empty() => 1,
            _ => 0,
        };
        return Some(CallOutcome::Return(count));
    }
    if number == SyscallNumber::EnvCount as usize {
        // The records the kernel wrote into the exec block, counted: one
        // record per NUL-terminated string in [`DEFAULT_ENVIRONMENT`].  A
        // count of the bytes this kernel really wrote, which is why it is a
        // fact and not a stub.
        let environment = crate::process::DEFAULT_ENVIRONMENT;
        let count = environment
            .split(|byte| *byte == 0)
            .filter(|record| !record.is_empty())
            .count();
        return Some(CallOutcome::Return(count));
    }
    if number == SyscallNumber::EnvValue as usize {
        return Some(environment_value(call));
    }
    if number == SyscallNumber::CurrentDir as usize {
        return Some(current_dir(call));
    }
    if number == SyscallNumber::SetDiagnosticQuiet as usize {
        // `SetDiagnosticQuiet(flag)`: the calling program's own per-call
        // lines, which it turns off when it is a person's terminal.
        // A pid past the mask is refused rather than aliased.
        return Some(
            if crate::scheduler::set_diagnostics_quiet(call.arguments[0] != 0) {
                CallOutcome::Return(0)
            } else {
                CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument))
            },
        );
    }
    if number == SyscallNumber::SetCurrentDir as usize {
        return Some(set_current_dir(call));
    }
    if number == SyscallNumber::Yield as usize {
        return Some(yield_cpu(frame));
    }
    if number == SyscallNumber::ArgValue as usize {
        return Some(argument_value(call));
    }
    if number == SyscallNumber::AppId as usize
        || number == SyscallNumber::AppVersion as usize
        || number == SyscallNumber::ManifestPath as usize
        || number == SyscallNumber::CompactMemory as usize
        || number == SyscallNumber::Mlock as usize
        || number == SyscallNumber::Munlock as usize
        || number == SyscallNumber::Madvise as usize
        || number == SyscallNumber::RestartSyscall as usize
    {
        // Each needs something this build does not have: a package identity, a
        // compactor, a pager, or a saved call to restart.  `RestartSyscall` is
        // here because nothing in this kernel sets up the state it would
        // resume, so a success would be a call answering about a restart that
        // never happened.
        let _ = call;
        return Some(CallOutcome::Return(abi::syscall::encode_error(
            Error::NotImplemented,
        )));
    }
    None
}

/// Serve `ImagePath(buffer, length)`: the path this process was started from.
///
/// The bytes are in the `exec` block the kernel wrote below the stack top,
/// and the pointer to them is what the program's first stack word holds.  This
/// answers the same string by reading it back through the caller's own stack
/// pointer, which is the only place the kernel keeps it: there is no per-task
/// path field, because the program already has one and a second copy is a
/// second thing to keep in step.
fn image_path(call: arch::CallFrame) -> CallOutcome {
    let buffer = call.arguments[0];
    let length = call.arguments[1];
    if length == 0 || length > IMAGE_PATH_MAX {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(buffer, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let Some(path) = crate::scheduler::current_image_path() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
    };
    if length < path.len() + 1 {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // SAFETY: the range was admitted writable above, and the path plus its
    // terminator fits inside `length` by the check just above.
    unsafe {
        core::ptr::copy_nonoverlapping(path.as_ptr(), buffer as *mut u8, path.len());
        core::ptr::write_volatile((buffer + path.len()) as *mut u8, 0);
    }
    crate::process::diag::write_str("protofire: answered the image path\n");
    CallOutcome::Return(path.len())
}

/// Serve `ArgValue(buffer, length)`: the arguments this process was started
/// with.
///
/// One string, or zero bytes when it was given none.  The kernel copies what
/// the spawner passed and nothing else: it does not split, so a program that
/// wants words does its own splitting, which is where quoting would live if
/// this tree had quoting.
fn argument_value(call: arch::CallFrame) -> CallOutcome {
    // `a0` is the index, `a1` the buffer and `a2` its length, which is the
    // order `user_abi::sys_arg_value` writes.  There is one argument, so an
    // index past zero names nothing and answers zero bytes rather than an
    // error: a caller walking the indices until the answer is empty would
    // otherwise be told its loop is wrong.
    let index = call.arguments[0];
    let buffer = call.arguments[1];
    let length = call.arguments[2];
    if index != 0 {
        return CallOutcome::Return(0);
    }
    if length > IMAGE_PATH_MAX {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let Some(arguments) = crate::scheduler::current_arguments() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
    };
    if arguments.is_empty() {
        // No arguments is zero bytes and not an error, the same fact `ArgCount`
        // reports.  A buffer of any length is enough for it.
        return CallOutcome::Return(0);
    }
    if length < arguments.len() + 1 {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(buffer, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // SAFETY: the range was admitted writable above, and the arguments plus
    // their terminator fit inside `length` by the check above.
    unsafe {
        core::ptr::copy_nonoverlapping(arguments.as_ptr(), buffer as *mut u8, arguments.len());
        core::ptr::write_volatile((buffer + arguments.len()) as *mut u8, 0);
    }
    crate::process::diag::write_str("protofire: answered the arguments\n");
    CallOutcome::Return(arguments.len())
}

/// Serve `EnvValue(index, buffer, length)`: the environment record at `index`.
///
/// The records are the bytes this kernel wrote into the caller's exec block,
/// each NUL-terminated, and the index walks them in the order they were
/// written.  An index past the end answers zero bytes rather than an error,
/// the same reading `ArgValue` gives its own index, because a caller walking
/// the records until one comes back empty would otherwise be told its loop is
/// wrong.
fn environment_value(call: arch::CallFrame) -> CallOutcome {
    let index = call.arguments[0];
    let buffer = call.arguments[1];
    let length = call.arguments[2];
    let environment = crate::process::DEFAULT_ENVIRONMENT;
    let wanted = match environment
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
        .nth(index)
    {
        Some(record) => record,
        None => return CallOutcome::Return(0),
    };
    if length > IMAGE_PATH_MAX {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if length < wanted.len() + 1 {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(buffer, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // SAFETY: the range was admitted writable above, and the record plus its
    // terminator fit inside `length` by the check just above.
    unsafe {
        core::ptr::copy_nonoverlapping(wanted.as_ptr(), buffer as *mut u8, wanted.len());
        core::ptr::write_volatile((buffer + wanted.len()) as *mut u8, 0);
    }
    crate::process::diag::write_str("protofire: answered the environment\n");
    CallOutcome::Return(wanted.len())
}

/// Serve `CurrentDir(buffer, length)`: the caller's directory.
fn current_dir(call: arch::CallFrame) -> CallOutcome {
    let buffer = call.arguments[0];
    let length = call.arguments[1];
    let Some(dir) = crate::scheduler::current_dir() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
    };
    if length < dir.len() {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(buffer, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // SAFETY: the range was admitted writable above and `dir.len()` is at most
    // `length` by the check just above.
    unsafe {
        core::ptr::copy_nonoverlapping(dir.as_ptr(), buffer as *mut u8, dir.len());
    }
    CallOutcome::Return(dir.len())
}

/// Serve `SetCurrentDir(path, length)`: the caller's directory changes.
///
/// The path is normalised against the current one and must name a directory
/// the namespace can resolve: a program that set its directory to a path
/// nothing answers would have a working directory every later relative path
/// failed under, with nothing to say why.
fn set_current_dir(call: arch::CallFrame) -> CallOutcome {
    let address = call.arguments[0];
    let length = call.arguments[1];
    let Some(path) = read_string(address, length, crate::scheduler::task::CURRENT_DIR_MAX) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    let base = crate::scheduler::current_dir()
        .and_then(|bytes| alloc::string::String::from_utf8(bytes).ok())
        .unwrap_or_else(|| alloc::string::String::from("/"));
    let Ok(resolved) = fs::path::normalize_path(&path, &base) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    let token = match (
        crate::scheduler::current_uid(),
        crate::scheduler::current_gid(),
    ) {
        (Some(uid), Some(gid)) => security::token::SecurityToken::for_caller(uid, gid),
        _ => security::token::SecurityToken::for_mac_type(security::mac::MAC_TYPE_SYSTEM),
    };
    if security::mac::check_file(
        token.mac_type(),
        &resolved,
        security::mac::MAC_CLASS_FILE,
        security::mac::MAC_PERM_READ,
        0,
    )
    .is_err()
    {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    // The directory has to exist, actually be a directory, and allow search.
    if let Err(error) = crate::syscall::table::lookup_directory_checked(&resolved, token) {
        return CallOutcome::Return(abi::syscall::encode_error(error));
    }
    if !crate::scheduler::set_current_dir(resolved.as_bytes()) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    crate::process::diag::write_str("protofire: process changed its directory\n");
    CallOutcome::Return(0)
}

/// Read a caller string with a bound.
pub(crate) fn read_string(
    address: usize,
    length: usize,
    bound: usize,
) -> Option<alloc::string::String> {
    if length == 0 || length > bound {
        return None;
    }
    if !crate::address_space::user_range(address, length, false) {
        return None;
    }
    // SAFETY: the range is inside the user window and not empty, which
    // `user_range` checked, and the pages behind it are mapped in the calling
    // task's own root.
    let bytes = unsafe { core::slice::from_raw_parts(address as *const u8, length) };
    core::str::from_utf8(bytes)
        .ok()
        .map(alloc::string::String::from)
}

/// Serve `Yield()`: the calling task gives up its CPU.
///
/// The frame is saved and the scheduler picks the next task, which is the
/// same path a preemption takes.  A machine with nothing else runnable comes
/// back to this task, which is what a yield with one task must do rather than
/// stopping.
fn yield_cpu(frame: &mut arch::Context) -> CallOutcome {
    if matches!(
        crate::scheduler::advance(frame, false),
        arch::CallOutcome::Return(_)
    ) {
        crate::process::diag::write_str("protofire: a process yielded its cpu\n");
        return CallOutcome::Exit;
    }
    crate::process::diag::write_str("protofire: nothing runnable for this cpu, waiting\n");
    crate::scheduler::idle_until_woken();
    crate::scheduler::switch_without_saving(frame)
}
