//! kernel/src/syscall/table/flags.rs
//!
//! The flag words a descriptor and a file carry.
//!
//! One `impl SyscallTable` block of several: Rust lets a type's inherent
//! methods be spread across a module tree, and this file is the slice a
//! reader opens when that is what they came for.  It sees the table's
//! private fields because a child module may reach its parent's items.

use super::*;

impl SyscallTable {
    /// The per-descriptor flags a number carries.
    ///
    /// `F_GETFD`'s answer and `SetFdFlags`'s read-back.  Refused for a number
    /// that is not this caller's descriptor, the same answer every other call
    /// gives: a number that is not a descriptor to the caller is not one at
    /// all.
    pub fn descriptor_flags_at(&self, descriptor: usize, caller: Option<u32>) -> Result<u8> {
        let descriptor = self.slot_of(descriptor, caller)?;
        if self
            .descriptors
            .get(descriptor)
            .and_then(|slot| slot.as_ref())
            .is_none()
        {
            return Err(Error::InvalidArgument);
        }
        Ok(self.descriptor_flags[descriptor])
    }

    /// Set one descriptor's flags.
    ///
    /// `SetFdFlags`'s whole operation and `F_SETFD`'s.  The caller validates
    /// the mask against the ABI's known bits before this, so a bit outside them
    /// never reaches here; what this refuses is a number that is not a
    /// descriptor, which is the one fact the mask cannot tell it.
    pub fn set_descriptor_flags_at(
        &mut self,
        descriptor: usize,
        flags: u8,
        caller: Option<u32>,
    ) -> Result<()> {
        let descriptor = self.slot_of(descriptor, caller)?;
        if self
            .descriptors
            .get(descriptor)
            .and_then(|slot| slot.as_ref())
            .is_none()
        {
            return Err(Error::InvalidArgument);
        }
        self.descriptor_flags[descriptor] = flags;
        Ok(())
    }

    /// The open-file status flags a descriptor reports: its access mode and the
    /// node's non-blocking bit.
    ///
    /// `F_GETFL`'s answer.  The access mode is the descriptor's, because an
    /// open for reading and an open for writing are two rights the same node
    /// can be held with; the non-blocking bit is the **node's**, because it
    /// belongs to the open file description and this tree's descriptor does not
    /// keep one. That is a divergence from what POSIX promises two descriptors
    /// on one file would see, and it is stated here rather than left for a
    /// reader to find: every node that never blocks answers false, so nothing
    /// observes it.
    pub fn status_flags_at(&self, descriptor: usize, caller: Option<u32>) -> Result<usize> {
        let descriptor = self.slot_of(descriptor, caller)?;
        let slot = self
            .descriptors
            .get(descriptor)
            .ok_or(Error::InvalidArgument)?
            .as_ref()
            .ok_or(Error::InvalidArgument)?;
        let Descriptor::File {
            readable,
            writable,
            node,
            ..
        } = slot
        else {
            return Err(Error::InvalidArgument);
        };
        let mut flags = if *readable && *writable {
            fs_abi::OPEN_FLAG_READ | fs_abi::OPEN_FLAG_WRITE
        } else if *writable {
            fs_abi::OPEN_FLAG_WRITE
        } else {
            fs_abi::OPEN_FLAG_READ
        };
        if node.is_nonblocking() {
            flags |= fs_abi::O_NONBLOCK;
        }
        Ok(flags)
    }

    /// Set the non-blocking bit on a descriptor's node.
    ///
    /// `F_SETFL`'s operation.  Only [`fs_abi::O_NONBLOCK`] is settable, and
    /// that restriction is the ABI's: the other status bits name an access
    /// mode, and an access mode is the open's and not a later call's.
    pub fn set_status_flags_at(
        &self,
        descriptor: usize,
        flags: usize,
        caller: Option<u32>,
    ) -> Result<()> {
        syscall::validate_known_flags(flags, fs_abi::O_NONBLOCK)?;
        let slot = self.slot_of(descriptor, caller)?;
        if self.descriptor_rights[slot] & (rights::HANDLE_RIGHT_READ | rights::HANDLE_RIGHT_WRITE)
            == 0
        {
            return Err(Error::PermissionDenied);
        }
        let node = self.file_node(descriptor, caller)?;
        node.set_nonblocking(flags & fs_abi::O_NONBLOCK != 0)
    }

    /// Read the per-file data-reduction flags a descriptor names.
    ///
    /// Answers the flags word, which is what the caller reads; the ABI's record
    /// is one `u32`, so a handler that had to fill a buffer would be wrapping a
    /// word in a record for no reason.  A filesystem that does not carry the
    /// flags refuses with `Unsupported` through the node's own default.
    ///
    /// The right is the reader's: reading which flags a file carries changes
    /// nothing about it.
    pub(crate) fn file_flags_at(
        &self,
        descriptor_index: usize,
        caller: Option<u32>,
    ) -> Result<u32> {
        let descriptor_index = self.slot_of(descriptor_index, caller)?;
        let descriptor = self
            .descriptors
            .get(descriptor_index)
            .ok_or(Error::InvalidArgument)?
            .as_ref()
            .ok_or(Error::InvalidArgument)?;

        let Descriptor::File { node, .. } = descriptor else {
            return Err(Error::InvalidArgument);
        };

        node.get_file_flags()
    }

    /// Change the per-file data-reduction flags a descriptor names.
    ///
    /// `set` turns bits on and `clear` turns them off, and a bit in both is
    /// refused rather than resolved to one of the two: a caller that asked for
    /// both meant something this call does not do.  The caller validates the
    /// mask against [`fs_abi::FILE_FLAG_KNOWN_MASK`] before this, so a bit
    /// outside it never reaches the node.
    ///
    /// The right is the writer's, because the flags are the file's metadata and
    /// changing one is a mutation of it.
    pub(crate) fn set_file_flags_at(
        &mut self,
        descriptor_index: usize,
        set: u32,
        clear: u32,
        caller: Option<u32>,
    ) -> Result<()> {
        let descriptor_index = self.slot_of(descriptor_index, caller)?;
        if self
            .descriptors
            .get(descriptor_index)
            .and_then(|slot| slot.as_ref())
            .is_none()
        {
            return Err(Error::InvalidArgument);
        }
        if self.descriptor_rights[descriptor_index] & rights::HANDLE_RIGHT_WRITE == 0 {
            return Err(Error::PermissionDenied);
        }
        let descriptor = self
            .descriptors
            .get(descriptor_index)
            .ok_or(Error::InvalidArgument)?
            .as_ref()
            .ok_or(Error::InvalidArgument)?;

        let Descriptor::File { node, writable, .. } = descriptor else {
            return Err(Error::InvalidArgument);
        };

        if !*writable {
            return Err(Error::PermissionDenied);
        }

        node.set_file_flags(set, clear)
    }
}
