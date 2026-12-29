//! kernel/src/process/mount.rs
//!
//! The mount family: the namespace as a list, a mount made, a mount taken
//! away, and the two calls this build cannot serve.
//!
//! ## What this family serves
//!
//! Three of five.  `ListMounts` answers the table as records, `Mount` puts a
//! filesystem from a known type at a path, `Umount` takes one away.
//! `RepairVolume` and `FuseMount` are refused, and the reasons are facts about
//! this tree rather than omissions: the volume checkers exist but no boot has
//! a volume that needs repairing, and FUSE is a userspace filesystem protocol
//! this kernel has no client for.
//!
//! ## Why `Mount` takes a type and not a device path
//!
//! The archived tree's `Mount(target, fstype, ...)` named a filesystem type
//! and derived a device from it, and that is the shape kept here: the
//! argument is the **type**, and the type names what to construct.  A
//! `Mount` that took a device path and mounted whatever it found there would
//! be a caller naming a disk the kernel has not probed.
//!
//! The two types this build can construct are `tmpfs`, which needs no device,
//! and nothing else: every other filesystem here is built from a volume the
//! boot already probed, and a `Mount` of a type whose volume is unknown would
//! be a mount of nothing.  So `tmpfs` is served and any other type is
//! `Unsupported`, which is the honest answer for "this build has no way to
//! make one of those from a call".

use abi::Error;
use abi::fs as fs_abi;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// Serve the mount family, or answer `None` for another number.
pub(crate) fn serve_mount(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    let _ = frame;
    if number == SyscallNumber::ListMounts as usize {
        return Some(list(call));
    }
    if number == SyscallNumber::Mount as usize {
        return Some(mount(call, caller));
    }
    if number == SyscallNumber::Umount as usize {
        return Some(umount(call, caller));
    }
    if number == SyscallNumber::RepairVolume as usize || number == SyscallNumber::FuseMount as usize
    {
        // The repair checkers exist as a trait method and no volume this boot
        // mounts needs one; FUSE is a protocol this kernel has no client for.
        // A success would tell a caller its volume had been checked or its
        // filesystem was mounted when neither happened.
        return Some(CallOutcome::Return(abi::syscall::encode_error(
            Error::NotImplemented,
        )));
    }
    None
}

/// Copy a string into a fixed field, truncating at the field's bound and
/// leaving the rest zero.
///
/// Truncation rather than refusal: a mount path longer than the record's field
/// is a listing that carries what fits, and the caller that needs the whole
/// path reads it from the namespace by asking for that mount.  A NUL is left
/// at the end so a reader that treats the field as a C string stops there.
fn fill_field(field: &mut [u8], text: &str) {
    let bytes = text.as_bytes();
    let length = bytes.len().min(field.len().saturating_sub(1));
    field[..length].copy_from_slice(&bytes[..length]);
    // The remaining bytes are already zero from `Default`, and the byte after
    // the copy is the terminator.
    if length < field.len() {
        field[length] = 0;
    }
}

/// Serve `ListMounts(record, length)`: how many mount records fit, and their
/// records.
///
/// The count is the records **written**, for the reason every listing in this
/// tree answers that way: a short buffer is filled to its limit and the caller
/// asks again, which is safe on a namespace that changed between two calls.
fn list(call: arch::CallFrame) -> CallOutcome {
    let buffer = call.arguments[0];
    let length = call.arguments[1];
    let record_size = core::mem::size_of::<fs_abi::MountInfoRecord>();
    if length < record_size {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(buffer, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let Some(mounts) = crate::syscall::table::mount_listing() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotFound));
    };
    let fits = length / record_size;
    let count = mounts.len().min(fits);
    // SAFETY: the range was admitted writable above, and `count` records fit
    // inside `length` by the division that produced it.
    let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
    // The ABI struct has alignment padding between its last byte string and
    // its `u64` fields.  Build the record's bytes through the ABI's own field
    // offsets and copy the whole struct image, padding included, rather than
    // concatenating the slices and losing the three bytes the compiler put
    // before `flags`.
    let path_at = core::mem::offset_of!(fs_abi::MountInfoRecord, path);
    let fs_name_at = core::mem::offset_of!(fs_abi::MountInfoRecord, fs_name);
    let device_at = core::mem::offset_of!(fs_abi::MountInfoRecord, device);
    let flags_at = core::mem::offset_of!(fs_abi::MountInfoRecord, flags);
    let reserved_at = core::mem::offset_of!(fs_abi::MountInfoRecord, reserved);
    for (index, mount) in mounts.iter().take(count).enumerate() {
        let mut record = fs_abi::MountInfoRecord::default();
        fill_field(&mut record.path, &mount.path);
        fill_field(&mut record.fs_name, &mount.fs_name);
        fill_field(&mut record.device, &mount.device);
        let mut bytes = [0u8; core::mem::size_of::<fs_abi::MountInfoRecord>()];
        bytes[path_at..path_at + record.path.len()].copy_from_slice(&record.path);
        bytes[fs_name_at..fs_name_at + record.fs_name.len()].copy_from_slice(&record.fs_name);
        bytes[device_at..device_at + record.device.len()].copy_from_slice(&record.device);
        bytes[flags_at..flags_at + core::mem::size_of::<u64>()]
            .copy_from_slice(&record.flags.to_le_bytes());
        bytes[reserved_at..reserved_at + core::mem::size_of::<u64>()]
            .copy_from_slice(&record.reserved.to_le_bytes());
        let at = index * record_size;
        destination[at..at + record_size].copy_from_slice(&bytes);
    }
    crate::process::diag::write_str("protofire: listed ");
    crate::process::diag::write_u32(count as u32);
    crate::process::diag::write_str(" mount(s)\n");
    CallOutcome::Return(count)
}

/// Read a caller string with a bound.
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

/// Serve `Mount(target, target_len, fstype, fstype_len, flags)`.
///
/// `tmpfs` is the one type this build constructs from a call, because it needs
/// no device: everything else here is built from a volume the boot probed, and
/// a call that named one would be asking for a filesystem whose backing the
/// kernel does not have in hand.  A second mount at one path replaces the
/// first, which is the table's own rule and is reported the same way.
fn mount(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    let _ = caller;
    use abi::syscall::encode_error;

    if !crate::process::privileged() {
        return CallOutcome::Return(encode_error(Error::PermissionDenied));
    }
    let flags = call.arguments[4];
    if flags != 0 {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    }
    let Some(target) = read_string(call.arguments[0], call.arguments[1], fs_abi::MOUNT_PATH_MAX)
    else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let Ok(target) = fs::path::normalize_path(&target, "/") else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let Some(kind) = read_string(
        call.arguments[2],
        call.arguments[3],
        fs_abi::MOUNT_FS_NAME_MAX,
    ) else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    if kind != "tmpfs" {
        // A type whose backing this build cannot make from a call is
        // `Unsupported` rather than a mount of nothing.
        return CallOutcome::Return(encode_error(Error::Unsupported));
    }
    let Some(replaced) = crate::syscall::table::mount_tmpfs(&target) else {
        return CallOutcome::Return(encode_error(Error::NotFound));
    };
    crate::process::diag::write_str("protofire: mounted tmpfs at ");
    crate::process::diag::write_str(&target);
    if replaced {
        crate::process::diag::write_str(", replacing what was there");
    }
    crate::process::diag::write_str("\n");
    CallOutcome::Return(0)
}

/// Serve `Umount(target, target_len)`.
fn umount(call: arch::CallFrame, caller: Option<u32>) -> CallOutcome {
    let _ = caller;
    use abi::syscall::encode_error;

    if !crate::process::privileged() {
        return CallOutcome::Return(encode_error(Error::PermissionDenied));
    }
    let Some(target) = read_string(call.arguments[0], call.arguments[1], fs_abi::MOUNT_PATH_MAX)
    else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    let Ok(target) = fs::path::normalize_path(&target, "/") else {
        return CallOutcome::Return(encode_error(Error::InvalidArgument));
    };
    match crate::syscall::table::unmount(&target) {
        Ok(()) => {
            crate::process::diag::write_str("protofire: unmounted ");
            crate::process::diag::write_str(&target);
            crate::process::diag::write_str("\n");
            CallOutcome::Return(0)
        }
        Err(error) => CallOutcome::Return(encode_error(error)),
    }
}
