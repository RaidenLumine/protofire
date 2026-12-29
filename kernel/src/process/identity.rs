//! kernel/src/process/identity.rs
//!
//! The identity family: who the caller runs as, and the user database's
//! calls.
//!
//! ## What this family serves
//!
//! Six numbers here, and `SetUid` and `SetGid` are typed dispatch entries:
//! `GetUid` and `GetGid` answer the running process's identity; `SetUid` and
//! `SetGid` lower it one way to a registered account; `AddUser`,
//! `RemoveUser` and `SetUserPassword` are the table's writes, and
//! `SetSecurityDescriptor` is the file-owner call the descriptors in `fs`
//! already model.
//!
//! ## Who may do what
//!
//! The three writes and the descriptor call are gated on the caller's
//! identity: uid zero, which is what the boot runs as.  That is the whole of
//! this build's privilege model, and it is stated rather than implied: there
//! is no capability, no `CAP_*`, and no role token, because the ABI has none.
//! A non-root caller gets `PermissionDenied`, which is the honest answer for
//! "this build has one privileged identity and you are not it".
//!
//! ## What a password is, and what is missing
//!
//! `SetUserPassword` stores a salt and a `pbkdf2` hash, and `security::users`
//! can check one, but **no syscall in this ABI verifies a password**, so
//! nothing authenticates with what it stores.  The gap is written here because
//! it is the difference between "the storage exists" and "login works", and a
//! reader who mistook one for the other would be reading this file wrong.
//! `docs/status.md` records the same fact.

use abi::Error;
use abi::identity as identity_abi;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// The identity the privileged calls require.
///
/// Zero, and named rather than written at each check: a second caller that
/// wanted a different answer would change this one line and see every site
/// it governs.
const PRIVILEGED_UID: security::token::UserId = security::token::ROOT_USER_ID;

/// Serve the identity family, or answer `None` when the number is another's.
pub(crate) fn serve_identity(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    let _ = frame;
    if number == SyscallNumber::GetUid as usize {
        return Some(get_uid());
    }
    if number == SyscallNumber::GetGid as usize {
        return Some(get_gid());
    }
    if number == SyscallNumber::AddUser as usize {
        return Some(add_user(call));
    }
    if number == SyscallNumber::RemoveUser as usize {
        return Some(remove_user(call));
    }
    if number == SyscallNumber::SetUserPassword as usize {
        return Some(set_user_password(call));
    }
    if number == SyscallNumber::SetSecurityDescriptor as usize {
        return Some(set_security_descriptor(call, caller));
    }
    None
}

/// Whether the running process may take a privileged action.
///
/// The answer is its user id, and nothing else today.  A process table lookup
/// that fails is `false` rather than an error: a call from no process is not a
/// call from the kernel.
pub(crate) fn privileged() -> bool {
    crate::scheduler::current_uid().is_some_and(|uid| uid == PRIVILEGED_UID)
}

/// Serve `GetUid()`: the running process's user id.
fn get_uid() -> CallOutcome {
    match crate::scheduler::current_uid() {
        Some(uid) => CallOutcome::Return(uid as usize),
        None => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
    }
}

/// Serve `GetGid()`: the running process's primary group id.
fn get_gid() -> CallOutcome {
    match crate::scheduler::current_gid() {
        Some(gid) => CallOutcome::Return(gid as usize),
        None => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
    }
}

/// Read a user string, one of a name, a home path or a password, from the
/// caller's memory.
///
/// The length is the caller's word and is checked against the ABI's bound
/// before anything reads through it: a length past the bound is a caller this
/// call cannot serve, and one of zero is a name that names nothing.
fn read_string(address: usize, length: usize, bound: usize) -> Option<alloc::string::String> {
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

/// Serve `AddUser(name, name_len, uid, gid, home, home_len)`.
fn add_user(call: arch::CallFrame) -> CallOutcome {
    use abi::syscall::encode_error;

    if !privileged() {
        return CallOutcome::Return(encode_error(Error::PermissionDenied));
    }
    let Some(name) = read_string(
        call.arguments[0],
        call.arguments[1],
        identity_abi::USER_NAME_MAX,
    ) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let Ok(uid) = u32::try_from(call.arguments[2]) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let Ok(gid) = u32::try_from(call.arguments[3]) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let Some(home) = read_string(
        call.arguments[4],
        call.arguments[5],
        identity_abi::USER_HOME_MAX,
    ) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    match security::users::add(&name, uid, gid, &home) {
        Ok(()) => {
            arch::serial::write_str("protofire: user added, uid ");
            arch::serial::write_u32(uid);
            arch::serial::write_str("\n");
            CallOutcome::Return(0)
        }
        Err(error) => CallOutcome::Return(encode_error(error)),
    }
}

/// Serve `RemoveUser(uid)`.
fn remove_user(call: arch::CallFrame) -> CallOutcome {
    use abi::syscall::encode_error;

    if !privileged() {
        return CallOutcome::Return(encode_error(Error::PermissionDenied));
    }
    let Ok(uid) = u32::try_from(call.arguments[0]) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    match security::users::remove(uid) {
        Ok(()) => {
            arch::serial::write_str("protofire: user removed, uid ");
            arch::serial::write_u32(uid);
            arch::serial::write_str("\n");
            CallOutcome::Return(0)
        }
        Err(error) => CallOutcome::Return(encode_error(error)),
    }
}

/// Serve `SetUserPassword(name, name_len, password, password_len)`.
fn set_user_password(call: arch::CallFrame) -> CallOutcome {
    use abi::syscall::encode_error;

    if !privileged() {
        return CallOutcome::Return(encode_error(Error::PermissionDenied));
    }
    let Some(name) = read_string(
        call.arguments[0],
        call.arguments[1],
        identity_abi::USER_NAME_MAX,
    ) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let Some(password) = read_string(
        call.arguments[2],
        call.arguments[3],
        identity_abi::USER_PASSWORD_MAX,
    ) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    match security::users::set_password(&name, &password) {
        Ok(()) => {
            arch::serial::write_str("protofire: password stored for one user\n");
            CallOutcome::Return(0)
        }
        Err(error) => CallOutcome::Return(encode_error(error)),
    }
}

/// Serve `SetSecurityDescriptor(path, path_len, flags, mode, uid, gid)`.
///
/// The flags are the ABI's three bits, each saying which of the three fields
/// the caller means to change.  The mode is checked against the ABI's ceiling
/// before the filesystem sees it, because a mode past it is a word with bits
/// this ABI does not define, and a filesystem that accepted one would store a
/// number no reader could interpret.
///
/// The update is the filesystem's own, through the trait method that already
/// exists: `update_security_descriptor`.  A filesystem that answers
/// `Unsupported` is telling the truth about itself, and the call passes that
/// answer through rather than pretending it stored something.
fn set_security_descriptor(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    use abi::syscall::encode_error;

    if !privileged() {
        return CallOutcome::Return(encode_error(Error::PermissionDenied));
    }
    let flags = call.arguments[2];
    if flags & !abi::fs::SECURITY_DESCRIPTOR_UPDATE_KNOWN_FLAGS != 0 {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let mode = call.arguments[3] as u16;
    if flags & abi::fs::SECURITY_DESCRIPTOR_UPDATE_MODE != 0 && mode & !fs::MAX_PERMISSION_MODE != 0
    {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let Some(path) = read_string(
        call.arguments[0],
        call.arguments[1],
        identity_abi::USER_HOME_MAX,
    ) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let Some((filesystem, relative)) = crate::syscall::table::resolve_for_update(&path, caller)
    else {
        return CallOutcome::Return(encode_error(Error::NotFound));
    };
    // The current descriptor, then the fields the caller named over it: the
    // call changes what it was told to and leaves the rest alone, which is
    // what the flags word means.
    let current = match filesystem.stat(&relative) {
        Ok(metadata) => metadata.security,
        Err(error) => return CallOutcome::Return(encode_error(error)),
    };
    let mut updated = current;
    if flags & abi::fs::SECURITY_DESCRIPTOR_UPDATE_MODE != 0 {
        updated.mode = mode;
    }
    if flags & abi::fs::SECURITY_DESCRIPTOR_UPDATE_OWNER_UID != 0 {
        let Ok(uid) = u32::try_from(call.arguments[4]) else {
            return CallOutcome::Return(encode_error(Error::InvalidArgument));
        };
        updated.owner_uid = uid;
    }
    if flags & abi::fs::SECURITY_DESCRIPTOR_UPDATE_OWNER_GID != 0 {
        let Ok(gid) = u32::try_from(call.arguments[5]) else {
            return CallOutcome::Return(encode_error(Error::InvalidArgument));
        };
        updated.owner_gid = gid;
    }
    match filesystem.update_security_descriptor(&relative, updated) {
        Ok(()) => {
            arch::serial::write_str("protofire: descriptor set on one path\n");
            CallOutcome::Return(0)
        }
        Err(error) => CallOutcome::Return(encode_error(error)),
    }
}
