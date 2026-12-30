//! kernel/src/syscall/handlers/filesystem/dir.rs
//!
//! The calls that make, name and list directories.

use super::*;

use super::metadata::file_kind;
/// Create a directory at a path.
///
/// Arguments: the path, then five reserved slots that must be zero.  Answers
/// zero.  A path whose parent is not a directory, or whose last name already
/// exists, is the filesystem's refusal to answer.
pub fn create_dir(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let path = arguments.path.ok_or(Error::InvalidArgument)?;
    validate_zeroed_args(arguments.context, 1)?;
    let resolved = table.resolve_at(fs_abi::AT_FDCWD, path, arguments.context.caller_pid)?;
    create_dir_resolved(table, arguments.context, &resolved)
}

/// Create a directory relative to a descriptor.
///
/// Arguments: the descriptor, the path, then four reserved slots that must
/// be zero.
pub fn create_dir_at(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let dirfd = arguments.context.arg(0);
    let path = arguments.path.ok_or(Error::InvalidArgument)?;
    validate_zeroed_args(arguments.context, 2)?;
    let resolved = table.resolve_at(dirfd, path, arguments.context.caller_pid)?;
    create_dir_resolved(table, arguments.context, &resolved)
}

/// The whole of a create-dir, on a path that is already resolved.
fn create_dir_resolved(
    table: &mut SyscallTable,
    context: &SyscallContext,
    resolved: &str,
) -> Result<Dispatch> {
    // A creation is a write: the same permission the open-with-create asks
    // for, asked of the same policy, plus the parent directory's mode bits.
    mac_write_checked(table, context, resolved)?;
    parent_directory_write_checked(table, context, resolved)?;

    let namespace = table.namespace().ok_or(Error::NotFound)?;
    crate::syscall::table::check_ancestor_search(
        namespace,
        resolved,
        crate::process::caller_token(context),
    )?;
    let (filesystem, relative) = namespace.resolve(resolved)?;
    filesystem.create_dir(&relative)?;
    Ok(Dispatch::complete(0))
}

/// Remove the file, directory or symlink at a path.
///
/// Arguments: the path, then five reserved slots that must be zero.  Answers
/// zero.  Whether removing a directory that still holds entries is the
/// filesystem's own rule; the namespace does not have an opinion.
pub fn remove_path(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let path = arguments.path.ok_or(Error::InvalidArgument)?;
    validate_zeroed_args(arguments.context, 1)?;
    let resolved = table.resolve_at(fs_abi::AT_FDCWD, path, arguments.context.caller_pid)?;
    remove_path_resolved(table, arguments.context, &resolved)
}

/// Remove a path relative to a descriptor.
///
/// Arguments: the descriptor, the path, then four reserved slots that must
/// be zero.
pub fn remove_path_at(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let dirfd = arguments.context.arg(0);
    let path = arguments.path.ok_or(Error::InvalidArgument)?;
    validate_zeroed_args(arguments.context, 2)?;
    let resolved = table.resolve_at(dirfd, path, arguments.context.caller_pid)?;
    remove_path_resolved(table, arguments.context, &resolved)
}

/// The whole of a remove, on a path that is already resolved.
fn remove_path_resolved(
    table: &mut SyscallTable,
    context: &SyscallContext,
    resolved: &str,
) -> Result<Dispatch> {
    mac_write_checked(table, context, resolved)?;
    parent_directory_write_checked(table, context, resolved)?;

    let namespace = table.namespace().ok_or(Error::NotFound)?;
    crate::syscall::table::check_ancestor_search(
        namespace,
        resolved,
        crate::process::caller_token(context),
    )?;
    let (filesystem, relative) = namespace.resolve(resolved)?;
    filesystem.remove_path(&relative)?;
    Ok(Dispatch::complete(0))
}

/// Move a name to another path, replacing what the destination names.
///
/// Arguments: the old path, the new path, then four reserved slots that must
/// be zero.  Answers zero.  Both names must belong to the same filesystem
/// the two resolve to two mounts, and a filesystem cannot rename what it
/// does not hold.
pub fn rename(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let old_path = arguments.path.ok_or(Error::InvalidArgument)?;
    let new_path = arguments.second_path.ok_or(Error::InvalidArgument)?;
    validate_zeroed_args(arguments.context, 2)?;
    let old_resolved =
        table.resolve_at(fs_abi::AT_FDCWD, old_path, arguments.context.caller_pid)?;
    let new_resolved =
        table.resolve_at(fs_abi::AT_FDCWD, new_path, arguments.context.caller_pid)?;
    rename_resolved(table, arguments.context, &old_resolved, &new_resolved)
}

/// Rename relative to two descriptors.
///
/// Arguments: the old descriptor, the old path, the new descriptor, the new
/// path, then two reserved slots that must be zero.  Each name anchors at
/// its own descriptor, which is what lets a file move from one directory to
/// another in one call that names both.
pub fn rename_at(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let old_dirfd = arguments.context.arg(0);
    let old_path = arguments.path.ok_or(Error::InvalidArgument)?;
    let new_dirfd = arguments.context.arg(2);
    let new_path = arguments.second_path.ok_or(Error::InvalidArgument)?;
    validate_zeroed_args(arguments.context, 4)?;
    let old_resolved = table.resolve_at(old_dirfd, old_path, arguments.context.caller_pid)?;
    let new_resolved = table.resolve_at(new_dirfd, new_path, arguments.context.caller_pid)?;
    rename_resolved(table, arguments.context, &old_resolved, &new_resolved)
}

/// The whole of a rename, on two paths that are already resolved.
fn rename_resolved(
    table: &mut SyscallTable,
    context: &SyscallContext,
    old_resolved: &str,
    new_resolved: &str,
) -> Result<Dispatch> {
    mac_write_checked(table, context, old_resolved)?;
    mac_write_checked(table, context, new_resolved)?;
    parent_directory_write_checked(table, context, old_resolved)?;
    parent_directory_write_checked(table, context, new_resolved)?;

    let namespace = table.namespace().ok_or(Error::NotFound)?;
    let caller_token = crate::process::caller_token(context);
    crate::syscall::table::check_ancestor_search(namespace, old_resolved, caller_token)?;
    crate::syscall::table::check_ancestor_search(namespace, new_resolved, caller_token)?;
    let (old_filesystem, old_relative) = namespace.resolve(old_resolved)?;
    let (new_filesystem, new_relative) = namespace.resolve(new_resolved)?;
    if !alloc::sync::Arc::ptr_eq(&old_filesystem, &new_filesystem) {
        // A rename that crossed volumes would have to be a copy and a
        // delete, and a copy that failed midway leaves the file in neither
        // place, the one outcome a rename exists to make impossible.
        return Err(Error::Unsupported);
    }
    old_filesystem.rename(&old_relative, &new_relative)?;
    Ok(Dispatch::complete(0))
}

/// List one entry of a directory, by index.
///
/// Arguments: the path, the index, the buffer, its length, then two reserved
/// slots that must be zero.  The record is the ABI's
/// [`fs_abi::DirectoryEntryRecord`], kind, size, and where the name starts
/// with the name's UTF-8 bytes packed directly after it, which is why the
/// answer is how many bytes were written rather than a status: the caller
/// sized the buffer, and the answer says how much of it now means something.
///
/// A buffer too small for the header, or for the whole name, is refused
/// rather than partly written.  The record declares the name's length, so a
/// truncated name would be a record that lies about itself, and a caller
/// that sized its buffer from the last entry it read has a number it can
/// grow, the error tells it to, instead of handing it half a name.
///
/// An index past the directory's end answers `NotFound`, the same word a
/// missing path answers: "there is no such entry" is true of both, and a
/// third answer for the one case a caller uses to end its loop would be a
/// word it had to special-case.
pub fn read_dir(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let path = arguments.path.ok_or(Error::InvalidArgument)?;
    let index = arguments.context.arg(1);
    validate_zeroed_args(arguments.context, 4)?;
    let resolved = table.resolve_at(fs_abi::AT_FDCWD, path, arguments.context.caller_pid)?;
    read_dir_resolved(
        table,
        arguments.context,
        &resolved,
        index,
        arguments.buffer.as_deref_mut(),
    )
}

/// List one entry of the directory a descriptor names.
///
/// Arguments: the descriptor, the index, the buffer, its length, then two
/// reserved slots that must be zero.  The same record and the same answer as
/// [`read_dir`], for the directory the descriptor was opened at.
///
/// This is the call `read_dir` cannot be: a program that opened a directory
/// and wants its entries had to remember the path it opened, and a program
/// handed a descriptor by another call has no path to remember.  The
/// descriptor already carries the name it resolved to, which is what
/// `SyscallTable::path_of` reads.
///
/// The kind check is the descriptor's, so a descriptor that names a regular
/// file answers `InvalidArgument` from the listing rather than from a path
/// that resolved to something with no entries.
pub fn read_dir_fd(table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let descriptor = arguments.context.arg(0);
    let index = arguments.context.arg(1);
    validate_zeroed_args(arguments.context, 4)?;
    let path = table.path_of(descriptor, arguments.context.caller_pid)?;
    read_dir_resolved(
        table,
        arguments.context,
        &path,
        index,
        arguments.buffer.as_deref_mut(),
    )
}

/// The whole of a listing, on a path that is already resolved.
fn read_dir_resolved(
    table: &mut SyscallTable,
    context: &SyscallContext,
    path: &str,
    index: usize,
    buffer: Option<&mut [u8]>,
) -> Result<Dispatch> {
    let subject = crate::process::caller_token(context).mac_type();
    mac::check_file(subject, path, mac::MAC_CLASS_FILE, mac::MAC_PERM_READ, 0)?;

    let buffer = buffer.ok_or(Error::InvalidArgument)?;
    if buffer.len() < fs_abi::DIRECTORY_ENTRY_RECORD_SIZE {
        return Err(Error::InvalidArgument);
    }

    let namespace = table.namespace().ok_or(Error::NotFound)?;
    let caller_token = crate::process::caller_token(context);
    crate::syscall::table::check_ancestor_search(namespace, path, caller_token)?;
    match namespace.lookup(path) {
        Ok(node) => {
            let metadata = node.metadata()?;
            if metadata.kind != fs::NodeKind::Directory {
                return Err(Error::InvalidArgument);
            }
            if !metadata.security.grants_access(
                fs_abi::ACCESS_READ_BIT | fs_abi::ACCESS_EXECUTE_BIT,
                caller_token,
            ) {
                return Err(Error::PermissionDenied);
            }
        }
        Err(Error::NotFound) => {}
        Err(error) => return Err(error),
    }
    // Through the table rather than through the filesystem, because the table
    // is the only thing that knows what is mounted below this directory: a
    // filesystem answers for paths under its own root and cannot see a mount at
    // one of its children.  Without the merge, `ls /` printed the boot volume's
    // two files while seven more filesystems answered paths below `/`.
    let entry = namespace.read_dir(path, index)?;

    let name = entry.name.as_bytes();
    if buffer.len() - fs_abi::DIRECTORY_ENTRY_RECORD_SIZE < name.len() {
        return Err(Error::InvalidArgument);
    }
    let record = fs_abi::DirectoryEntryRecord::new(file_kind(entry.kind), entry.size, name.len());
    let mut at = 0;
    for word in [
        record.kind,
        record.size,
        record.name_offset,
        record.name_len,
    ] {
        buffer[at..at + 8].copy_from_slice(&word.to_le_bytes());
        at += 8;
    }
    buffer[at..at + name.len()].copy_from_slice(name);
    Ok(Dispatch::complete(at + name.len()))
}
