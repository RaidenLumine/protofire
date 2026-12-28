//! kernel/src/process/io/registry.rs
//!
//! The registry's descriptor calls: open, close, dup, xattrs, permission and
//! stat.
//!
//! One slice of `serve_io`: `None` means this family does not serve the
//! number and the dispatcher tries the next one.

use super::*;

pub(super) fn serve_registry(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // The registry's calls, from a program that has no borrow to hand anyone.
    //
    // The registry's handlers take `Arguments`, whose address-shaped fields are
    // *borrows*, a shape that exists precisely so no handler ever turns a
    // word into a pointer.  A program cannot hand over a borrow: it hands over
    // words, and this is the one place that turns them back, behind the check
    // that makes the turn sound.  `user_range` asks two questions: the range is
    // one a program of this kernel could have mapped, and every page of it is
    // mapped in the calling task's own root, for reading or for writing as the
    // call needs.  A write into a page copy-on-write demoted is admitted
    // because the resolver can serve that fault, which is why that path exists.
    if number == SyscallNumber::Open as usize {
        // `Open(path, flags)`: the path is a NUL-terminated string in the
        // caller's memory, the flags are the ABI's own open flags, and the two
        // reserved slots stay zero.  A NUL-terminated path needs no length
        // slot, which is what keeps the kernel-side shape, path as a borrow,
        // flags in the first argument, and the ring-3 shape one shape.
        let flags = call.arguments[1];
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };

        // **A relative path resolves against the caller's directory.**  The
        // registry normalises against `/`, which is right for the boot and
        // wrong for a program that changed its directory: `SetCurrentDir`
        // would then be a call that answered success while every later
        // relative open landed somewhere else.  The path is made absolute
        // here, where the scheduler is reachable, and the registry sees one
        // path either way.
        // A second buffer for the resolved path: the caller's bytes are still
        // borrowed by `path`, and rewriting the array it points into would be
        // two live borrows of one buffer.
        let mut resolved_bytes = [0u8; OPEN_PATH_MAX];
        let path = if path.starts_with('/') {
            path
        } else {
            let base = crate::scheduler::current_dir()
                .and_then(|bytes| alloc::string::String::from_utf8(bytes).ok())
                .unwrap_or_else(|| alloc::string::String::from("/"));
            match fs::path::normalize_path(path, &base) {
                Ok(resolved) => {
                    let bytes = resolved.as_bytes();
                    let length = bytes.len().min(resolved_bytes.len());
                    resolved_bytes[..length].copy_from_slice(&bytes[..length]);
                    match core::str::from_utf8(&resolved_bytes[..length]) {
                        Ok(text) => text,
                        Err(_) => {
                            return Some(CallOutcome::Return(abi::syscall::encode_error(
                                abi::Error::InvalidArgument,
                            )));
                        }
                    }
                }
                Err(_) => {
                    return Some(CallOutcome::Return(abi::syscall::encode_error(
                        abi::Error::InvalidArgument,
                    )));
                }
            }
        };

        // The caller's identity is the boot's own label.  A program this boot
        // started speaks with the boot's voice; there is no per-process label
        // yet, and the change that introduces one is the change that decides
        // what a program is allowed to be.
        let mut context = syscall::SyscallContext::new(number, [0, flags, 0, 0, 0, 0])
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, Some(path), None, None);
        if let CallOutcome::Return(descriptor) = outcome {
            // **Only a descriptor is an open.**  The registry answers an error
            // the same way it answers a value, the ABI's error encoding is a
            // number near `usize::MAX`, so a caller that printed the line
            // without asking printed "opened /greeting.txt" for a path the
            // namespace had refused.  The gate's own evidence then said the
            // mechanism ran when what ran was the refusal, which is the failure
            // mode this tree's rules name: a claim no gate exercises.
            if !abi::syscall::is_error_status(descriptor) {
                crate::process::diag::write_str("protofire: process ");
                crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                crate::process::diag::write_str(" opened ");
                crate::process::diag::write_str(path);
                crate::process::diag::write_str("\n");
            }
            return Some(CallOutcome::Return(descriptor));
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Read as usize
        && crate::pipe::lookup_for(call.arguments[0], caller).is_none()
        && crate::syscall::tcp_stream_for(call.arguments[0], caller).is_none()
        // A local end's read is `(descriptor, buffer, length)`, which is the
        // pipe's shape and not this branch's `(descriptor, offset, buffer,
        // length)`.  Without this test the call fell through to here, which
        // read `a2` as a pointer and `a3` as a length: the buffer was the
        // length word and the length was whatever the program's register held,
        // so the read was refused for a range the program never named.  Both
        // halves of this exchange failed that way, and the exit statuses, 243
        // and 245, are what found it.
        && crate::syscall::local_halves_for(call.arguments[0], caller).is_none()
    {
        // `Read(descriptor, offset, buffer, length)`: a file descriptor in the
        // registry's table, the buffer a range of the caller's own memory.  A
        // pipe descriptor never reaches here, the branch above answered it
        // and a stream descriptor never does either, because its read is the
        // stream's to park on.  The registry answers `InvalidArgument` for
        // both anyway, because their reads are not the file's to serve.
        let buffer = call.arguments[2];
        let length = call.arguments[3];
        if length == 0 {
            return Some(CallOutcome::Return(0));
        }
        if !crate::address_space::user_range(buffer, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(
            number,
            [call.arguments[0], call.arguments[1], buffer, length, 0, 0],
        )
        .with_identity(security::mac::MAC_TYPE_SYSTEM)
        .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and not empty, which
        // `user_range` checked, and the pages behind it are mapped in the
        // calling task's own root.  The handler writes only
        // what the filesystem read.
        let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
        return Some(through_registry(
            &mut context,
            None,
            None,
            Some(destination),
        ));
    }
    if number == SyscallNumber::Close as usize {
        // `Close(descriptor)`: the registry returns the slot, whether it named
        // a file or a pipe's end.  Dropping the end is the pipe's own
        // accounting moving, which is what makes a reader's end-of-file real.
        //
        // The end is recognised **before** the close: afterwards the descriptor
        // is gone and no answer could tell a pipe's write end from a file's.
        // A write end going away is the fact a blocked reader is parked waiting
        // to learn, no bytes are ever coming, so the close wakes what a
        // write would have woken.  Waking a reader whose pipe still has
        // another write handle is harmless: it retries its read, sees a
        // writer, and parks again.
        // The key has to be taken **before** the close, for the reason the
        // comment above gives about the end itself: afterwards the descriptor
        // is gone and nothing can tell one pipe from a file.
        // The keys have to be taken **before** the close, for the reason the
        // comment above gives about the end itself: afterwards the descriptor
        // is gone and nothing can tell one pipe from a file, or an event from
        // nothing.  Three kinds carry a key, and a close of any of them is
        // the fact a parked waiter on its key is waiting to learn.
        let closing_end = crate::pipe::lookup_for(call.arguments[0], caller);
        let closes_a_write_end = closing_end
            .as_ref()
            .is_some_and(|end| end.kind() == crate::pipe::Kind::Write);
        let closing_keys = [
            closing_end.as_ref().map(|end| end.pipe().key()),
            crate::syscall::table::event_at(call.arguments[0], caller).map(|event| event.key()),
            crate::syscall::table::timer_at(call.arguments[0], caller).map(|timer| timer.key()),
        ];
        let mut context = syscall::SyscallContext::new(number, [call.arguments[0], 0, 0, 0, 0, 0])
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if matches!(outcome, CallOutcome::Return(0)) {
            // The keyed wake is now the fan-out too: the instances registered
            // on what closed wake once, re-scan, and the one whose descriptor
            // answers `POLL_ERR` drops its entry itself, which is the wake
            // that means **gone**.  The write end keeps its broadcast, for
            // the reader whose re-check is the EOF fact.
            let woken = if closes_a_write_end {
                crate::scheduler::wake_blocked()
            } else {
                0
            };
            let mut keyed = 0;
            for key in closing_keys.into_iter().flatten() {
                keyed += crate::epoll::notify(key);
            }
            // Reported whether or not anyone was blocked, for the reason the
            // write's wake is: the count is the fact, and a zero means the
            // reader was already awake.  A line printed only on the non-zero
            // case would depend on an interleaving rather than on the close
            // having happened.
            if closes_a_write_end {
                crate::process::diag::write_str("protofire: a close woke ");
                crate::process::diag::write_u32(woken as u32);
                crate::process::diag::write_str(" blocked and ");
                crate::process::diag::write_u32(keyed as u32);
                crate::process::diag::write_str(" keyed task(s)\n");
            }
            if woken + keyed > 0 {
                // The task that woke may be held by another CPU parked in a
                // wait, and only the IPI ends that wait.
                // SAFETY: the boot's own IPI path, installed before any
                // program ran.
                unsafe { arch::send_ipi_to_others() };
            }
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Dup as usize {
        // `Dup(descriptor)`: a second handle on the same thing, on the lowest
        // free number.  No pointer, so the registry is reached directly and the
        // five reserved slots are the handler's to refuse.
        //
        // The line is the new number, which is a fact only this path can
        // report: a program's descriptor numbers are its own and it prints none
        // of them, and a `Dup` that answered without making a handle would be
        // indistinguishable from one that worked.
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" duplicated descriptor ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str(" as ");
            crate::process::diag::write_u32(answer as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Dup2 as usize {
        // `Dup2(descriptor, target)`: the copy lands on the number the caller
        // named, and whatever that number held is closed first.  The line says
        // where it landed and that the answer was that target, which is the one
        // property separating this call from `Dup`.
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" placed descriptor ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str(" on ");
            crate::process::diag::write_u32(answer as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Fcntl as usize {
        // `Fcntl(descriptor, command, argument)`: seven commands over one
        // number, none of which takes a user pointer, so the registry is
        // reached directly.
        //
        // The line names the command and its answer.  A command word is a
        // number the program chose, so a boot that printed only the answer
        // could not say which command produced it -- and `F_GETFL` answering
        // three and `F_DUPFD` answering three are two very different facts.
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if let CallOutcome::Return(answer) = outcome
            && !abi::syscall::is_error_status(answer)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" fcntl command ");
            crate::process::diag::write_u32(call.arguments[1] as u32);
            crate::process::diag::write_str(" on descriptor ");
            crate::process::diag::write_u32(call.arguments[0] as u32);
            crate::process::diag::write_str(" answered ");
            crate::process::diag::write_u32(answer as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::SetXattr as usize {
        // `SetXattr(path, name, name_len, value, value_len)`: three user
        // windows in one call, which is why this is the branch that names both
        // of the registry's buffer slots.  The name goes in the mutable slot
        // and the value in the read-only one; the handler reads the name and
        // never writes either.
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let name = call.arguments[1];
        let name_length = call.arguments[2];
        if !crate::address_space::user_range(name, name_length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let value = call.arguments[3];
        let value_length = call.arguments[4];
        if !crate::address_space::user_range(value, value_length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        // SAFETY: both ranges are inside the user window, which
        // `user_range` checked, and the pages behind them are mapped in the
        // calling task's own root.  The handler reads both
        // and writes neither.
        // SAFETY: both ranges passed `user_range` above, which walks the
        // calling task's own root; the handler reads the name and writes the
        // value, each inside the length it was given.
        let name = unsafe { core::slice::from_raw_parts_mut(name as *mut u8, name_length) };
        // SAFETY: as above; the value range was validated with the read flag.
        let value = unsafe { core::slice::from_raw_parts(value as *const u8, value_length) };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome =
            through_registry_with(&mut context, Some(path), None, Some(name), Some(value));
        if matches!(outcome, CallOutcome::Return(0)) {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" set an attribute, ");
            crate::process::diag::write_u32(name_length as u32);
            crate::process::diag::write_str(" byte name, ");
            crate::process::diag::write_u32(value_length as u32);
            crate::process::diag::write_str(" byte value\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::GetXattr as usize {
        // `GetXattr(path, name, name_len, buffer, length)`: the name is the
        // read-only second slot and the destination is the mutable first one.
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let name = call.arguments[1];
        let name_length = call.arguments[2];
        if !crate::address_space::user_range(name, name_length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let destination = call.arguments[3];
        let length = call.arguments[4];
        if !crate::address_space::user_range(destination, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        // SAFETY: both ranges are inside the user window and mapped in the
        // calling task's own root, which `user_range` checked.  The handler
        // writes the destination and reads the name.
        let name = unsafe { core::slice::from_raw_parts(name as *const u8, name_length) };
        // SAFETY: the destination passed `user_range` above with the write
        // flag, so every page of it is writable in this task's own root.
        let destination =
            unsafe { core::slice::from_raw_parts_mut(destination as *mut u8, length) };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry_with(
            &mut context,
            Some(path),
            None,
            Some(destination),
            Some(name),
        );
        if let CallOutcome::Return(read) = outcome
            && !abi::syscall::is_error_status(read)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" read attribute, ");
            crate::process::diag::write_u32(read as u32);
            crate::process::diag::write_str(" byte value\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::ListXattr as usize {
        // `ListXattr(path, buffer, length)`: the packed list goes into one
        // buffer, and its length is the answer.
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let buffer = call.arguments[1];
        let length = call.arguments[2];
        if !crate::address_space::user_range(buffer, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and mapped in the calling
        // task's own root, which `user_range` checked.  The handler writes the
        // packed list and nothing past it.
        let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
        let outcome = through_registry(&mut context, Some(path), None, Some(destination));
        if let CallOutcome::Return(filled) = outcome
            && !abi::syscall::is_error_status(filled)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" listed attributes, ");
            crate::process::diag::write_u32(filled as u32);
            crate::process::diag::write_str(" packed byte(s)\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::RemoveXattr as usize {
        // `RemoveXattr(path, name, name_len)`: the name is the only buffer.
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let name = call.arguments[1];
        let name_length = call.arguments[2];
        if !crate::address_space::user_range(name, name_length, false) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        // SAFETY: the range is inside the user window and the handler only
        // reads it.
        let name = unsafe { core::slice::from_raw_parts_mut(name as *mut u8, name_length) };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, Some(path), None, Some(name));
        return Some(outcome);
    }
    if number == SyscallNumber::FileTimestamps as usize {
        // `FileTimestamps(path, record, length)`: the path first, then the
        // twenty-four-byte record the handler fills.  RFC 0042 added the
        // handler and the public table slot, and this ring-3 decoder did not
        // name it, so every program that called 207 was answered
        // `NotImplemented` while the handler's own tests passed.  The first
        // system-test boot of the metadata case is what found the gap.
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let record = call.arguments[1];
        let length = call.arguments[2];
        if !crate::address_space::user_range(record, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and mapped in the
        // calling task's own root, which `user_range` checked.  The handler
        // writes the record and nothing past it.
        let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
        let outcome = through_registry(&mut context, Some(path), None, Some(destination));
        return Some(outcome);
    }
    if number == SyscallNumber::PermissionMetadata as usize
        || number == SyscallNumber::PermissionMetadataFd as usize
    {
        // Both write an eight-byte record into the caller's buffer.  The path
        // form names it in argument 0, the descriptor form in argument 1, and
        // the record and its length follow.
        let (path_argument, record_argument) =
            if number == SyscallNumber::PermissionMetadata as usize {
                (0, 1)
            } else {
                // The descriptor form has no path, so the first argument is the
                // descriptor and the path comes from the table.
                (usize::MAX, 1)
            };
        let record = call.arguments[record_argument];
        let length = call.arguments[record_argument + 1];
        if !crate::address_space::user_range(record, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let path = if path_argument == usize::MAX {
            None
        } else {
            match copy_user_path(call.arguments[path_argument], &mut path_bytes) {
                Ok(path) => Some(path),
                Err(_) => {
                    return Some(CallOutcome::Return(abi::syscall::encode_error(
                        abi::Error::InvalidArgument,
                    )));
                }
            }
        };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and mapped in the calling
        // task's own root, which `user_range` checked.  The handler writes the
        // record and nothing past it.
        let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
        let outcome = through_registry(&mut context, path, None, Some(destination));
        if matches!(outcome, CallOutcome::Return(0)) && length >= 8 {
            // The mode, in decimal, which is the field a reader can compare
            // against what the filesystem created.  The uid and gid are the
            // root's on every volume this boot mounts, so the mode is the
            // number that varies.  Decimal rather than octal because the
            // serial writer has no octal form, and a `0o` prefix in front of a
            // decimal number would be a line that lies about its own base.
            // The mode's offset is the ABI's, not a number read off the
            // struct: the record is `u32, u32, u16, u16` and the mode is the
            // third field, at eight.  Reading `[6]` and `[7]` gave the high
            // half of the gid, and the line said `mode 0`.
            let offset = abi::fs::PERMISSION_METADATA_RECORD_MODE_OFFSET;
            let mode = u16::from_le_bytes([destination[offset], destination[offset + 1]]);
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" permission metadata, mode ");
            crate::process::diag::write_u32(u32::from(mode & 0o7777));
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::PermissionMetadataAt as usize {
        // The anchored form: the descriptor, the path, the record, its length.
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
        // SAFETY: as above.
        let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
        let outcome = through_registry(&mut context, Some(path), None, Some(destination));
        return Some(outcome);
    }
    if number == SyscallNumber::AccessQuery as usize
        || number == SyscallNumber::AccessQueryAt as usize
        || number == SyscallNumber::AccessQueryFd as usize
    {
        // The three access queries: the path (or descriptor) first, the
        // required bits next, then the record and its length.  Which argument
        // is the record depends on whether the form carries a path.  The
        // required bits need no handling here: the context carries the whole
        // argument row, and the handler reads them where the ABI puts them.
        let record_argument = if number == SyscallNumber::AccessQueryAt as usize {
            3
        } else {
            2
        };
        let record = call.arguments[record_argument];
        let length = call.arguments[record_argument + 1];
        if !crate::address_space::user_range(record, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let path = if number == SyscallNumber::AccessQueryFd as usize {
            None
        } else {
            let at = if number == SyscallNumber::AccessQueryAt as usize {
                1
            } else {
                0
            };
            match copy_user_path(call.arguments[at], &mut path_bytes) {
                Ok(path) => Some(path),
                Err(_) => {
                    return Some(CallOutcome::Return(abi::syscall::encode_error(
                        abi::Error::InvalidArgument,
                    )));
                }
            }
        };
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: as above.
        let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
        let outcome = through_registry(&mut context, path, None, Some(destination));
        if matches!(outcome, CallOutcome::Return(0)) && length >= 8 {
            let granted = u16::from_le_bytes([destination[2], destination[3]]);
            let flags = u32::from_le_bytes([
                destination[4],
                destination[5],
                destination[6],
                destination[7],
            ]);
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" access query, granted ");
            crate::process::diag::write_u32(u32::from(granted));
            crate::process::diag::write_str(" of a possible 7, allowed=");
            crate::process::diag::write_u32(u32::from(
                flags & abi::fs::ACCESS_QUERY_FLAG_ALLOWED != 0,
            ));
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Poll as usize {
        // `Poll(array, count, timeout)`: the array is the caller's records and
        // the answer is how many came out ready.  The timeout is accepted and
        // not acted on, which the handler's comment states: parking needs the
        // scheduler and this path holds the registry's lock.
        let array = call.arguments[0];
        let count = call.arguments[1];
        let length = match count.checked_mul(abi::fs::POLL_FD_SIZE) {
            Some(length) => length,
            None => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::InvalidArgument,
                )));
            }
        };
        if !crate::address_space::user_range(array, length, true) {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        // SAFETY: the range is inside the user window and mapped in the calling
        // task's own root, which `user_range` checked.  The handler writes each
        // record's `revents` and nothing past the array.
        let records = unsafe { core::slice::from_raw_parts_mut(array as *mut u8, length) };
        let outcome = through_registry(&mut context, None, None, Some(records));
        if let CallOutcome::Return(ready) = outcome
            && !abi::syscall::is_error_status(ready)
        {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" polled ");
            crate::process::diag::write_u32(count as u32);
            crate::process::diag::write_str(" descriptor(s), ");
            crate::process::diag::write_u32(ready as u32);
            crate::process::diag::write_str(" ready\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::SetFdFlags as usize {
        // `SetFdFlags(descriptor, flags)`: no pointer, so the registry is
        // reached directly.  Without this branch the call falls through to the
        // unregistered answer, and a program that set a flag would be told its
        // number does not exist.
        let descriptor = call.arguments[0];
        let flags = call.arguments[1];
        let mut context = syscall::SyscallContext::new(number, call.arguments)
            .with_identity(security::mac::MAC_TYPE_SYSTEM)
            .with_caller(crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS));
        let outcome = through_registry(&mut context, None, None, None);
        if matches!(outcome, CallOutcome::Return(0)) {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" set descriptor ");
            crate::process::diag::write_u32(descriptor as u32);
            crate::process::diag::write_str(" flags to ");
            crate::process::diag::write_u32(flags as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }
    if number == SyscallNumber::Stat as usize {
        // `Stat(path, record, length)`: the path is a NUL-terminated string in
        // the caller's memory, the record is where the kernel writes the ABI's
        // sixteen-byte `FileStat`, and the length is how much room the caller
        // made.  The copy is the `Open` branch's, and so is the reason for it.
        let mut path_bytes = [0u8; OPEN_PATH_MAX];
        let Ok(path) = copy_user_path(call.arguments[0], &mut path_bytes) else {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        };
        let record = call.arguments[1];
        let length = call.arguments[2];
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
            // The record reached the caller's memory, and the borrow that
            // carried it can be read back here: the line is the kernel
            // reporting what it answered, so the boot log carries the fact
            // without trusting the program to report it.
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
            crate::process::diag::write_str(" stat'd ");
            crate::process::diag::write_str(path);
            crate::process::diag::write_str(", kind ");
            crate::process::diag::write_str(stat_kind_name(kind));
            crate::process::diag::write_str(", size ");
            crate::process::diag::write_u32(size as u32);
            crate::process::diag::write_str("\n");
        }
        return Some(outcome);
    }

    None
}
