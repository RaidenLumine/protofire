//! kernel/src/syscall/table/paths.rs
//!
//! Resolving a path through the namespace, and naming one.
//!
//! One `impl SyscallTable` block of several: Rust lets a type's inherent
//! methods be spread across a module tree, and this file is the slice a
//! reader opens when that is what they came for.  It sees the table's
//! private fields because a child module may reach its parent's items.

use super::*;

impl SyscallTable {
    /// The path a `*At` call's argument names, given the descriptor it is
    /// relative to.
    ///
    /// Three readings, in the order they are decided: an absolute path is
    /// anchored at the root and the descriptor is bypassed, a caller that
    /// named `/x` from where it was meant `/x`; the `AT_FDCWD` sentinel asks
    /// for the caller's own current directory, which starts at `/` and is
    /// what `SetCurrentDir` moves;
    /// anything else resolves against the directory the descriptor was
    /// opened from, which is what makes the descriptor the anchor.
    ///
    /// A descriptor that names no file of this caller's, a pipe end, or a
    /// file that is not a directory is refused before the path is looked
    /// at: a non-directory is not a place a relative path can be relative
    /// from, and the answer is the same one for every reason it cannot be.
    pub(crate) fn resolve_at(
        &self,
        dirfd: usize,
        path: &str,
        caller: Option<u32>,
    ) -> Result<alloc::string::String> {
        if dirfd == fs_abi::AT_FDCWD {
            // The caller's own directory, not the root: a program that
            // changed its directory expects its next relative path to land
            // under it, and `SetCurrentDir` was a call that did nothing while
            // this answered `/` every time.
            let base = crate::scheduler::current_dir()
                .and_then(|bytes| alloc::string::String::from_utf8(bytes).ok())
                .unwrap_or_else(|| alloc::string::String::from("/"));
            return fs::path::normalize_path(path, &base);
        }
        let dirfd = self.slot_of(dirfd, caller)?;
        let descriptor = self
            .descriptors
            .get(dirfd)
            .ok_or(Error::InvalidArgument)?
            .as_ref()
            .ok_or(Error::InvalidArgument)?;
        let Descriptor::File {
            node, path: base, ..
        } = descriptor
        else {
            return Err(Error::InvalidArgument);
        };
        if node.kind() != fs::types::NodeKind::Directory {
            return Err(Error::InvalidArgument);
        }
        fs::path::normalize_path(path, base)
    }

    /// The path a descriptor was opened at.
    ///
    /// The descriptor's own anchor, which is what the calls that name a
    /// descriptor **instead of** a path need: `StatFd` and `ReadDirFd` ask
    /// about the file the descriptor holds, and the only thing this table must
    /// say to answer them is which name that descriptor resolved to.
    ///
    /// A descriptor that names no file of this caller's, or a pipe end, socket
    /// or stream, is refused: none of those has a path in the namespace, so
    /// none of them is something a stat or a listing could describe.  The
    /// refusal is the same word for every reason, which is the reading
    /// [`Self::resolve_at`] keeps and for the same reason.
    ///
    /// Answers an owned copy rather than a borrow because the call that asked
    /// is about to need the table mutably, and the path is a `String` the
    /// descriptor already owns.
    pub(crate) fn path_of(
        &self,
        descriptor: usize,
        caller: Option<u32>,
    ) -> Result<alloc::string::String> {
        let descriptor = self.slot_of(descriptor, caller)?;
        let descriptor = self
            .descriptors
            .get(descriptor)
            .ok_or(Error::InvalidArgument)?
            .as_ref()
            .ok_or(Error::InvalidArgument)?;
        match descriptor {
            Descriptor::File { path, .. } => Ok(path.clone()),
            _ => Err(Error::InvalidArgument),
        }
    }

    /// The rights the slot's descriptor carries, if the slot is occupied.
    #[cfg(any(test, target_os = "none"))]
    #[cfg(test)]
    pub(crate) fn rights_at(&self, descriptor: usize) -> Option<u32> {
        if self.descriptors.get(descriptor)?.is_none() {
            return None;
        }
        Some(self.descriptor_rights[descriptor])
    }
}
