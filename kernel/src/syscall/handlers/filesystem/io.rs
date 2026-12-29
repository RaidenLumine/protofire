//! kernel/src/syscall/handlers/filesystem/io.rs
//!
//! The path calls that open a file and move its bytes.

use super::*;

/// Open a path and return its descriptor.
///
/// Arguments: the path, the flags, then two reserved slots that must be zero.
///
/// [`OPEN_FLAG_NONE`](fs_abi::OPEN_FLAG_NONE) is read-only: a caller that named
/// no access mode asked for the least it could get, and least privilege is the
/// reading that cannot surprise it with a write it did not name.
pub fn open(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let path = arguments.path.ok_or(Error::InvalidArgument)?;
    let flags = arguments.context.arg(1);
    validate_known_flags(flags, fs_abi::OPEN_KNOWN_FLAGS)?;
    validate_zeroed_args(arguments.context, 2)?;

    // The path is anchored at the root, which is what an `open` without a
    // descriptor to be relative to means; the normalization is the same one
    // the namespace would apply, done here so the descriptor records the
    // path in the form every later `*At` anchor reads.
    let resolved = fs::path::normalize_path(path, "/")?;
    open_resolved(table, arguments.context, &resolved, flags)
}

/// Open a path relative to a descriptor.
///
/// Arguments: the descriptor, the path, the flags, then three reserved slots
/// that must be zero.  A relative path resolves against the directory the
/// descriptor was opened from, `resolve_at` holds the three readings, and
/// the absolute and `AT_FDCWD` cases among them.
pub fn open_at(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let dirfd = arguments.context.arg(0);
    let path = arguments.path.ok_or(Error::InvalidArgument)?;
    let flags = arguments.context.arg(2);
    validate_known_flags(flags, fs_abi::OPEN_KNOWN_FLAGS)?;
    validate_zeroed_args(arguments.context, 3)?;

    let resolved = table.resolve_at(dirfd, path, arguments.context.caller_pid)?;
    open_resolved(table, arguments.context, &resolved, flags)
}

/// The whole of an open, on a path that is already resolved.
///
/// Every open, plain and `*At`, ends here, which is what keeps the policy
/// ask, the create-on-miss reading and the descriptor's recorded fields one
/// flow rather than two.  The flags decide the permission and the rights
/// exactly as they did when this was `open`'s own body; the resolved path is
/// what the policy is asked about, because that is the path the namespace
/// will be asked to open.
fn open_resolved(
    table: &mut SyscallTable,
    context: &SyscallContext,
    resolved: &str,
    flags: usize,
) -> Result<Dispatch> {
    // Who is asking, before what they asked for is resolved.
    //
    // The check comes first because a policy decision that ran after the lookup
    // would have already told the caller whether the path exists: a denial and
    // a "not found" are different answers, and the one that leaks less is the
    // one that does not distinguish them.
    //
    // The action decides the permission.  A descriptor opened for writing is a
    // request to write, and asking the policy about a read would grant a write
    // on the strength of a read rule.
    let subject = crate::process::caller_token(context).mac_type();
    let permission = if flags & (fs_abi::OPEN_FLAG_WRITE | fs_abi::OPEN_FLAG_CREATE) != 0 {
        mac::MAC_PERM_WRITE
    } else {
        mac::MAC_PERM_READ
    };
    mac::check_file(subject, resolved, mac::MAC_CLASS_FILE, permission, 0)?;

    // Then whether this is a place anything writes at all, which is a
    // different question from who is asking.
    //
    // The policy above answers "may this caller write here".  This answers
    // "is this a place a write can land", and the two are asked separately
    // because they can disagree and both answers are wanted: a recovery token
    // may bypass a read-only mount (which is what the old tree's
    // `may_bypass_read_only_mounts` was for), and a caller allowed to write
    // into `/apps` is still refused a write into `/system`.  A single check
    // that folded them together would have to decide which of the two it was
    // reporting, and the refusal a caller sees would name the wrong one.
    //
    // The old tree's `StorageZone::device_read_only` put this at the *device*:
    // `/system`'s slice refused writes itself, so no code path could reach the
    // bytes.  This tree's volumes come from `fs::volume::open`, which is
    // handed a device by whoever mounts it, and a device-level refusal needs
    // each call site to remember.  The zone and the mount are both answered by
    // the namespace, which is the layer that knows the path.
    if flags & (fs_abi::OPEN_FLAG_WRITE | fs_abi::OPEN_FLAG_CREATE) != 0 {
        write_allowed_by_mount(table, resolved)?;
    }

    // Through the namespace: the table resolves the path to a mount and a path
    // relative to it, and the filesystem answers for that.  `open` names no
    // filesystem, which is what lets a second one be mounted without this
    // handler changing.
    let namespace = table.namespace().ok_or(Error::NotFound)?;
    let caller_token = crate::process::caller_token(context);
    crate::syscall::table::check_ancestor_search(namespace, resolved, caller_token)?;
    let (node, created) = match namespace.lookup(resolved) {
        Ok(node) => (node, false),
        // A create that names an existing path is the open that was asked for,
        // so the miss is only a creation when the lookup is the one failure a
        // creation cures.  Every other answer, a volume that refused, a path
        // the table could not resolve, is the lookup's own, and creating on
        // top of it would report a success the filesystem never granted.
        Err(Error::NotFound) if flags & fs_abi::OPEN_FLAG_CREATE != 0 => {
            // Creating the entry is a write to its parent directory, whose
            // mode bits are checked before the filesystem is asked.
            parent_directory_write_checked(table, context, resolved)?;
            let (filesystem, relative) = namespace.resolve(resolved)?;
            filesystem.create_file(&relative)?;
            (namespace.lookup(resolved)?, true)
        }
        Err(error) => return Err(error),
    };
    // An existing file's mode bits are checked against the caller's real
    // identity token.  Creating a new file keeps the volume's default owner
    // and mode, which is the documented identity boundary.
    if !created {
        let metadata = node.metadata()?;
        let mut required: u16 = 0;
        if flags == fs_abi::OPEN_FLAG_NONE || flags & fs_abi::OPEN_FLAG_READ != 0 {
            required |= abi::fs::ACCESS_READ_BIT;
        }
        if flags & fs_abi::OPEN_FLAG_WRITE != 0 {
            required |= abi::fs::ACCESS_WRITE_BIT;
        }
        if !metadata
            .security
            .grants_access(required, crate::process::caller_token(context))
        {
            return Err(Error::PermissionDenied);
        }
    }

    // The opener is the owner: the process that asked, as the kernel recorded
    // it, so its exit can release the slot.  A caller the kernel made itself
    // has no pid, and `0` is the boot's own process, the only one whose
    // descriptor outlives every program by design.
    let owner = context.caller_pid.unwrap_or(crate::programs::BOOT_PROCESS);
    let descriptor = table.insert(Descriptor::File {
        node,
        readable: flags & fs_abi::OPEN_FLAG_READ != 0 || flags == fs_abi::OPEN_FLAG_NONE,
        writable: flags & fs_abi::OPEN_FLAG_WRITE != 0,
        offset: 0,
        path: alloc::string::String::from(resolved),
        owner,
    })?;

    Ok(Dispatch::complete(descriptor))
}

/// Read from a descriptor into the buffer the caller supplied.
///
/// Arguments: the descriptor, the offset, the buffer, its length, then two
/// reserved slots that must be zero.  The offset is the descriptor's own when
/// the caller passes [`crate::syscall::READ_OFFSET_CURRENT`].  The buffer and
/// its length travel in slots because a ring-3 caller has no borrow to hand
/// over, the borrow is built where the call arrives, from the two words
/// and the kernel's own callers leave both zero, which is why the reserved
/// check starts past them rather than at them.
///
/// Returns the number of bytes read, which is short at end of file and zero
/// past it, the reading that lets a caller tell "no more data" from "the call
/// failed", which a status word alone cannot say.
pub fn read(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let descriptor_index = arguments.context.arg(0);
    let offset = arguments.context.arg(1);
    validate_zeroed_args(arguments.context, 4)?;

    let buffer = arguments
        .buffer
        .as_deref_mut()
        .ok_or(Error::InvalidArgument)?;
    if buffer.is_empty() {
        return Ok(Dispatch::complete(0));
    }

    let count = table.read_at(
        descriptor_index,
        offset,
        buffer,
        arguments.context.caller_pid,
    )?;
    Ok(Dispatch::complete(count))
}

/// Write to a descriptor from the buffer the caller supplied.
///
/// Arguments: the descriptor, the buffer, its length, then three reserved
/// slots that must be zero.  The write starts at the descriptor's own
/// position, which moves by the bytes accepted, the same position `read`
/// moves, which is why a program that opens a file, writes it, and reads it
/// back through the same descriptor finds its own bytes.
///
/// The check order is the write's, not the buffer's: a descriptor the caller
/// may not write is refused before a byte of the buffer is looked at, because
/// a write that cannot be attempted has no business having read anything.
pub fn write(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let descriptor_index = arguments.context.arg(0);
    validate_zeroed_args(arguments.context, 3)?;

    let buffer = arguments.buffer.as_deref().ok_or(Error::InvalidArgument)?;
    let count = table.write_at(descriptor_index, buffer, arguments.context.caller_pid)?;
    Ok(Dispatch::complete(count))
}

/// Shorten or extend the file a descriptor names.
///
/// Arguments: the descriptor, the new length, then four reserved slots that
/// must be zero.  Answers zero: a status, not a count, because the length is
/// the caller's own argument and the one number the call could report back is
/// the one it passed in.
///
/// A **truncate is a write**, so the descriptor must have been opened for one.
/// The refusal is `PermissionDenied` and comes before the node is asked, which
/// is the same order [`write()`] keeps: a descriptor without the right has no
/// business reaching the filesystem at all.
///
/// The descriptor's offset does not move, and that is a decision rather than
/// an omission.  A caller that writes a header, truncates a tail and appends
/// expects the third call to land after the second, and a truncate that
/// rewound the position would make it overwrite the header instead.  A
/// position past the new end is legal and reads as end of file.
///
/// The node decides whether it can: `tmpfs` and PyroFS both implement
/// `VNode::set_len`, a synthetic volume refuses with `PermissionDenied` the
/// way it refuses `write`, and a directory refuses because it has no length.
pub fn set_length(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let descriptor_index = arguments.context.arg(0);
    let length = arguments.context.arg(1) as u64;
    validate_zeroed_args(arguments.context, 2)?;

    table.set_len_at(descriptor_index, length, arguments.context.caller_pid)?;
    Ok(Dispatch::complete(0))
}

/// Move a descriptor's position, and answer where it now is.
///
/// Arguments: the descriptor, the offset as a **signed** word, the whence
/// value, then three reserved slots that must be zero.  Answers the new
/// position, not zero: a caller that seeks to the end needs the size, and the
/// only call that would give it is this one's answer.
///
/// The offset is read as `i64` because that is what it is: a seek backwards
/// from the current position is a negative distance, and reading the word as
/// unsigned would turn `-1` into 18446744073709551615 and refuse a call that
/// asked to step back one byte.  The ABI's `a1` is one machine word, so the
/// narrowing is the call's own contract rather than a loss.
///
/// The five whence values are [`fs_abi::SEEK_SET`], [`fs_abi::SEEK_CUR`],
/// [`fs_abi::SEEK_END`], [`fs_abi::SEEK_DATA`] and [`fs_abi::SEEK_HOLE`].  A
/// value outside them is refused rather than treated as `SEEK_SET`: a whence
/// this build does not know is a caller that meant something else.
///
/// The table method holds the arithmetic and the extent questions; this is the
/// argument reading.  A seek needs no buffer and no path, which is why it is
/// one of the few file calls with neither.
pub fn seek(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let descriptor_index = arguments.context.arg(0);
    // The word is the ABI's, and a negative distance is what `SEEK_CUR` with
    // `-1` means: read it signed, which is also what the answer's arithmetic
    // needs.
    let offset = arguments.context.arg(1) as i64;
    let whence = arguments.context.arg(2);
    validate_zeroed_args(arguments.context, 3)?;

    let position = table.seek_at(
        descriptor_index,
        offset,
        whence,
        arguments.context.caller_pid,
    )?;
    Ok(Dispatch::complete(position as usize))
}

/// Flush every mounted filesystem to its device.
///
/// Arguments: five reserved slots that must be zero.  Answers zero.
///
/// This is the whole-machine `sync`, where `Fsync` is the per-descriptor one.
/// A caller that wrote through several files and wants them all durable asks
/// this rather than holding a descriptor for each.
pub fn sync(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 0)?;
    let namespace = table.namespace().ok_or(Error::NotFound)?;
    namespace.sync_all()?;
    Ok(Dispatch::complete(0))
}

/// Write the caller's bytes to the kernel's own log.
///
/// Arguments: the buffer, its length, then four reserved slots that must be
/// zero.  Answers the bytes taken, so a caller learns how much of what it sent
/// arrived rather than only that the call was understood.
///
/// This is the debug channel, and it is deliberately **not** `Write`: `Write`
/// needs a descriptor, which needs an open file or a pipe, and a program that
/// has not got that far yet still has things to say.  A boot's first program
/// uses it to announce itself before it has opened anything.
///
/// The bytes are printed as text.  A caller sends UTF-8 and a byte outside it
/// is drawn as the console's fallback glyph, which is the same rule the screen
/// follows: a control byte does not vanish from the record, it shows up as a
/// box a reader can see.
pub fn write_debug(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let buffer = arguments.buffer.as_deref().ok_or(Error::InvalidArgument)?;
    validate_zeroed_args(arguments.context, 2)?;

    if buffer.is_empty() {
        return Ok(Dispatch::complete(0));
    }
    // Through the arch console rather than a print of this file's own, so the
    // bytes take the same path a kernel line does: the serial port and, when
    // one is installed, the screen.
    let text = core::str::from_utf8(buffer).unwrap_or("");
    if !text.is_empty() {
        arch::serial::write_str(text);
    }
    Ok(Dispatch::complete(buffer.len()))
}
