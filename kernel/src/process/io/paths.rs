//! kernel/src/process/io/paths.rs
//!
//! Path calls: mutations, the *At forms and the operations anchored at a
//! descriptor.
//!
//! One slice of `serve_io`: `None` means this family does not serve the
//! number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_paths(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // The path mutations: make a directory, take a name away, move a name.
    // They take paths the same way `Open` and `Stat` do, and the rename's
    // second path is the one call whose path borrow arrives in a second slot.
    if number == SyscallNumber::CreateDir as usize || number == SyscallNumber::RemovePath as usize {
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, Some(path), None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            let verb = if number == SyscallNumber::CreateDir as usize {
                "created directory"
            } else {
                "removed"
            };
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" ");
            crate::process::diag::write_str(verb);
            crate::process::diag::write_str(" ");
            crate::process::diag::write_str(path);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Rename as usize {
        let mut old_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(old_path) = copy_user_path(call.arguments[0], &mut old_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut new_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(new_path) = copy_user_path(call.arguments[1], &mut new_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, Some(old_path), Some(new_path), None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" renamed ");
            crate::process::diag::write_str(old_path);
            crate::process::diag::write_str(" to ");
            crate::process::diag::write_str(new_path);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::ReadDir as usize {
        // `ReadDir(path, index, buffer, length)`: one entry of the directory
        // at the path, written into the caller's buffer as the ABI's record
        // with the name packed after it.  The answer is the bytes written,
        // and the evidence line names the path and the index, the entry's
        // name is in the record the caller now holds.
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let buffer = call.arguments[2];
        let length = call.arguments[3];
        if !crate::address_space::user_range(buffer, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The handler writes the
        // record and the name, and nothing past either.
        let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
        let outcome = through_registry(&mut context, Some(path), None, Some(destination));
        return Some(outcome);
    }
    if number == SyscallNumber::StatFd as usize || number == SyscallNumber::ReadDirFd as usize {
        // The two readings asked of a descriptor instead of a path:
        // `StatFd(descriptor, record, length)` and
        // `ReadDirFd(descriptor, index, buffer, length)`.
        //
        // One branch because the two differ only in where the buffer sits and
        // what the handler does with it, which is the same reading the
        // socket-option pair gets: the record is `a1` and `a2` for the stat,
        // `a2` and `a3` for the listing, and the index the listing reads in
        // between is a word the stat does not have.
        //
        // Neither copies a path: the descriptor already resolved one, and the
        // handler reads it from the table.  What this branch does owe the
        // registry is the buffer's validation, because a ring-3 address is a
        // number until something checks it.
        let is_stat = number == SyscallNumber::StatFd as usize;
        let (buffer, length) = if is_stat {
            (call.arguments[1], call.arguments[2])
        } else {
            (call.arguments[2], call.arguments[3])
        };
        if !crate::address_space::user_range(buffer, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The stat writes the
        // sixteen-byte record and the listing writes the record and the name,
        // nothing past either.
        let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
        let outcome = through_registry(&mut context, None, None, Some(destination));
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            // The line names the descriptor rather than a path, because the
            // descriptor is all this call was given: a program that never knew
            // the path is the reason the call exists, and a line that printed
            // one would be the kernel reporting a fact it was not told.
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(if is_stat {
                " stat'd descriptor "
            } else {
                " listed descriptor "
            });
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }

    // The `*At` calls: the same five operations their plain twins serve, with
    // the path anchored at a descriptor instead of at the root.  The
    // descriptor travels in the first argument, the path in the second
    // including for the rename, whose second name brings its own anchor in
    // the third.
    if number == SyscallNumber::OpenAt as usize
        || number == SyscallNumber::CreateDirAt as usize
        || number == SyscallNumber::RemovePathAt as usize
    {
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[1], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, Some(path), None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            let verb = match number {
                n if n == SyscallNumber::OpenAt as usize => "opened",
                n if n == SyscallNumber::CreateDirAt as usize => "created directory",
                _ => "removed",
            };
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" ");
            crate::process::diag::write_str(verb);
            crate::process::diag::write_str(" ");
            crate::process::diag::write_str(path);
            crate::process::diag::write_str(" via descriptor ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::StatAt as usize {
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[1], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let record = call.arguments[2];
        let length = call.arguments[3];
        if !crate::address_space::user_range(record, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The handler writes the
        // record and nothing past it.
        let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
        let outcome = through_registry(&mut context, Some(path), None, Some(destination));
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
            && let (Ok(kind), Ok(size)) = (
                destination[..8].try_into().map(usize::from_le_bytes),
                destination[8..16].try_into().map(usize::from_le_bytes),
            )
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" stat'd ");
            crate::process::diag::write_str(path);
            crate::process::diag::write_str(" via descriptor ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str(", kind ");
            crate::process::diag::write_str(stat_kind_name(kind));
            crate::process::diag::write_str(", size ");
            crate::process::diag::write_u32(size as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::RenameAt as usize {
        let mut old_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(old_path) = copy_user_path(call.arguments[1], &mut old_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut new_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(new_path) = copy_user_path(call.arguments[3], &mut new_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, Some(old_path), Some(new_path), None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" renamed ");
            crate::process::diag::write_str(old_path);
            crate::process::diag::write_str(" via descriptor ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str(" to ");
            crate::process::diag::write_str(new_path);
            crate::process::diag::write_str(" via descriptor ");
            crate::process::diag::write_u32(call.arguments[2] as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }

    None
}
