//! kernel/src/syscall/table/file_ops.rs
//!
//! The byte operations that reach a file through a descriptor.
//!
//! One `impl SyscallTable` block of several: Rust lets a type's inherent
//! methods be spread across a module tree, and this file is the slice a
//! reader opens when that is what they came for.  It sees the table's
//! private fields because a child module may reach its parent's items.

use super::*;

impl SyscallTable {
    /// Read from a descriptor, at `offset` or at its own position.
    pub(crate) fn read_at(
        &mut self,
        descriptor_index: usize,
        offset_arg: usize,
        buffer: &mut [u8],
        caller: Option<u32>,
    ) -> Result<usize> {
        let descriptor_index = self.slot_of(descriptor_index, caller)?;
        if self
            .descriptors
            .get(descriptor_index)
            .and_then(|slot| slot.as_ref())
            .is_none()
        {
            return Err(Error::InvalidArgument);
        }
        let held = self.descriptor_rights[descriptor_index];
        if held & rights::HANDLE_RIGHT_READ == 0 {
            return Err(Error::PermissionDenied);
        }
        let descriptor = self
            .descriptors
            .get_mut(descriptor_index)
            .ok_or(Error::InvalidArgument)?
            .as_mut()
            .ok_or(Error::InvalidArgument)?;

        // A pipe is read through the pipe path, whose blocking semantics are
        // the pipe's: a read that may park the caller is not this handler's
        // shape.  A descriptor that names a pipe end answers "wrong kind"
        // rather than pretending to be a file.
        let Descriptor::File {
            node,
            readable,
            offset,
            ..
        } = descriptor
        else {
            return Err(Error::InvalidArgument);
        };

        if !*readable {
            return Err(Error::PermissionDenied);
        }

        let at_current = offset_arg == READ_OFFSET_CURRENT;
        let start = if at_current {
            *offset
        } else {
            offset_arg as u64
        };

        let count = node.read(start, buffer)?;
        // An explicit offset is a peek, not a step: the descriptor's own
        // position moves only when the caller asked to read from it.  A
        // position that moved on every probe would make "read a header, then
        // continue from where I was" impossible to express.
        if at_current {
            *offset = start + count as u64;
        }
        Ok(count)
    }

    /// Write to a descriptor, at its own position.
    ///
    /// The mirror of [`Self::read_at`] without the explicit-offset form: a
    /// write starts where the descriptor is and moves it by the bytes
    /// accepted, which is what makes "append by writing again" one call.  The
    /// checks run in the order a write that cannot be attempted should fail
    /// in, owner, then kind, then the right, so a refusal answers before
    /// the node sees a byte.
    ///
    /// A zero-length write to a descriptor the caller may write is a success
    /// of zero rather than an error: nothing was asked for, so nothing failed.
    pub(crate) fn write_at(
        &mut self,
        descriptor_index: usize,
        buffer: &[u8],
        caller: Option<u32>,
    ) -> Result<usize> {
        let descriptor_index = self.slot_of(descriptor_index, caller)?;
        if self
            .descriptors
            .get(descriptor_index)
            .and_then(|slot| slot.as_ref())
            .is_none()
        {
            return Err(Error::InvalidArgument);
        }
        let held = self.descriptor_rights[descriptor_index];
        if held & rights::HANDLE_RIGHT_WRITE == 0 {
            return Err(Error::PermissionDenied);
        }
        let descriptor = self
            .descriptors
            .get_mut(descriptor_index)
            .ok_or(Error::InvalidArgument)?
            .as_mut()
            .ok_or(Error::InvalidArgument)?;

        // A pipe end is written through the pipe path, whose blocking
        // semantics are the pipe's; the ring-3 branch that serves it answers
        // before the registry is reached.  A write that arrives here naming
        // one is a write to the wrong kind of thing, and "wrong kind" is the
        // answer, not a silent fall-through to the node.
        let Descriptor::File {
            node,
            writable,
            offset,
            ..
        } = descriptor
        else {
            return Err(Error::InvalidArgument);
        };

        if !*writable
            || !super::allows(
                self.descriptor_rights[descriptor_index],
                rights::HANDLE_RIGHT_WRITE,
            )
        {
            return Err(Error::PermissionDenied);
        }

        if buffer.is_empty() {
            return Ok(0);
        }

        let count = node.write(*offset, buffer)?;
        *offset += count as u64;
        Ok(count)
    }

    /// Shorten or extend the file a descriptor names.
    ///
    /// The checks are [`Self::write_at`]'s, in the same order and for the same
    /// reason: a truncate is a mutation of the file's bytes, so it takes the
    /// same right, and a descriptor opened for reading answers
    /// `PermissionDenied` rather than letting the node's own `set_len` decide.
    ///
    /// The descriptor's offset does **not** move.  A truncate is not a seek:
    /// POSIX leaves the position where it was, and moving it would make "write
    /// a header, truncate the tail, append" a sequence whose third call
    /// overwrites the header.  A position past the new end is legal and reads
    /// as end of file, which is a fact a caller can observe and act on.
    ///
    /// A node that refuses is the node's answer: `tmpfs` and PyroFS both
    /// implement this, the synthetic volumes refuse with the same
    /// `PermissionDenied` their `write` answers, and a directory refuses
    /// because a directory has no length to set.
    pub(crate) fn set_len_at(
        &mut self,
        descriptor_index: usize,
        length: u64,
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
            .get_mut(descriptor_index)
            .ok_or(Error::InvalidArgument)?
            .as_mut()
            .ok_or(Error::InvalidArgument)?;

        let Descriptor::File { node, writable, .. } = descriptor else {
            return Err(Error::InvalidArgument);
        };

        if !*writable
            || !super::allows(
                self.descriptor_rights[descriptor_index],
                rights::HANDLE_RIGHT_WRITE,
            )
        {
            return Err(Error::PermissionDenied);
        }

        node.set_len(length)
    }

    /// Move a descriptor's position, and answer where it now is.
    ///
    /// Five readings of the offset, and the two families differ in more than
    /// their arithmetic:
    ///
    /// `SEEK_SET`, `SEEK_CUR` and `SEEK_END` are a **distance** from a base,
    /// so the offset is signed and a result below zero is refused rather than
    /// wrapped.  The arithmetic goes through `i128` so that neither a base
    /// near `u64::MAX` nor an offset near `i64::MIN` can overflow the sum; an
    /// offset that does not fit is `InvalidArgument`, which is a word the
    /// caller can act on.
    ///
    /// A position **past the end of the file** is legal and stays.  POSIX
    /// permits it, and this tree's writes already read a position past the end
    /// as end of file; refusing it here would be a rule the read path does not
    /// keep, and a caller seeking to `size + n` to reserve is a caller the
    /// write path serves.
    ///
    /// `SEEK_DATA` and `SEEK_HOLE` are not distances: their offset is
    /// absolute, the answer is the node's, and the position **moves to the
    /// answer**, which is what makes them a seek rather than a query.  An
    /// offset past the end is refused, and a node with nothing to report
    /// answers `NotFound` and leaves the position alone, the way a refused
    /// seek does.  A node that cannot say where its holes are refuses with
    /// `NotImplemented`, which is a different claim from "there are none".
    ///
    /// The right is the reader's: a seek moves where the next read starts and
    /// says nothing about the bytes, so a descriptor opened read-only may seek.
    /// A pipe end and a socket are refused, because neither has a position.
    pub(crate) fn seek_at(
        &mut self,
        descriptor_index: usize,
        offset: i64,
        whence: usize,
        caller: Option<u32>,
    ) -> Result<u64> {
        let descriptor_index = self.slot_of(descriptor_index, caller)?;
        let descriptor = self
            .descriptors
            .get_mut(descriptor_index)
            .ok_or(Error::InvalidArgument)?
            .as_mut()
            .ok_or(Error::InvalidArgument)?;

        let Descriptor::File {
            node,
            offset: position,
            ..
        } = descriptor
        else {
            return Err(Error::InvalidArgument);
        };

        // The two extent questions first, because their offset is absolute and
        // they answer the node's number rather than a sum.
        let extent = match whence {
            fs_abi::SEEK_DATA => Some(ExtentKind::Data),
            fs_abi::SEEK_HOLE => Some(ExtentKind::Hole),
            _ => None,
        };
        if let Some(kind) = extent {
            let start = u64::try_from(offset).map_err(|_| Error::InvalidArgument)?;
            if start > node.size() as u64 {
                return Err(Error::InvalidArgument);
            }
            let at = node.next_extent(start, kind)?.ok_or(Error::NotFound)?;
            *position = at;
            return Ok(at);
        }

        let base = match whence {
            fs_abi::SEEK_SET => 0_i128,
            fs_abi::SEEK_CUR => *position as i128,
            fs_abi::SEEK_END => node.size() as i128,
            _ => return Err(Error::InvalidArgument),
        };
        let next = base
            .checked_add(offset as i128)
            .ok_or(Error::InvalidArgument)?;
        // One conversion refuses both ends: a sum below zero and a sum above
        // `u64::MAX` are both outside the range a position can hold, so the
        // refusal is `try_from`'s rather than a comparison beside it.  A
        // `next < 0` check before this was written, and no test could tell it
        // was there: deleting it changed nothing, which is what a redundant
        // refusal looks like from the outside.
        let next = u64::try_from(next).map_err(|_| Error::InvalidArgument)?;
        *position = next;
        Ok(next)
    }

    /// Flush a descriptor's file to stable storage.
    ///
    /// `data_only` is `Fdatasync`'s difference from `Fsync`: the data reaches
    /// the device and the metadata that describes the data's location does not
    /// wait.  Both go through `VNode`, whose `sync_data` defaults to `sync`: a
    /// filesystem that cannot separate the two is honest by answering the
    /// stronger flush, which is what a caller of the weaker one can act on.
    ///
    /// The right is the **writer's** for the reason a write is: this is the
    /// call that makes bytes the caller wrote durable, and a descriptor opened
    /// for reading has no bytes of its own to make durable.  A caller that
    /// only opened for reading and wants the file on disk is asking on behalf
    /// of data it did not write, which is `Sync`'s job rather than this one's.
    ///
    /// A pipe end, a socket and a stream are refused: none of them is a file
    /// with a stable storage behind it.  A node whose filesystem has nothing to
    /// flush answers `Ok(())` rather than `NotImplemented`, because "there is
    /// nothing to do" is a success and the caller's contract is kept either
    /// way: `tmpfs` answers that, and its bytes are already the only copy.
    pub(crate) fn sync_at(
        &mut self,
        descriptor_index: usize,
        data_only: bool,
        caller: Option<u32>,
    ) -> Result<()> {
        let descriptor_index = self.slot_of(descriptor_index, caller)?;
        let descriptor = self
            .descriptors
            .get(descriptor_index)
            .ok_or(Error::InvalidArgument)?
            .as_ref()
            .ok_or(Error::InvalidArgument)?;

        let Descriptor::File { node, writable, .. } = descriptor else {
            return Err(Error::InvalidArgument);
        };

        if !*writable
            || !super::allows(
                self.descriptor_rights[descriptor_index],
                rights::HANDLE_RIGHT_WRITE,
            )
        {
            return Err(Error::PermissionDenied);
        }

        if data_only {
            node.sync_data()
        } else {
            node.sync()
        }
    }

    /// Punch a hole: the range reads as zeros and the storage behind it goes
    /// back to the volume.
    ///
    /// The length of the file does not change.  That is the difference from
    /// [`Self::set_len_at`], and it is why this is a separate call rather than
    /// a flag on that one: a caller that wanted the file shorter asked
    /// `SetLength`, and one that wants the bytes inside it released asked
    /// this.
    ///
    /// The right is the writer's, for the reason every mutation here keeps:
    /// the bytes' content changes, so the descriptor must have been opened for
    /// writing.  A node that does not make holes refuses with
    /// `NotImplemented`, which is a different claim from a node that refuses
    /// the right; the default `VNode::punch_hole` answers `PermissionDenied`
    /// because that is what a read-only node's every mutation answers, and a
    /// filesystem that could make holes but was asked by the wrong descriptor
    /// is the case the check above already covers.
    pub(crate) fn punch_hole_at(
        &mut self,
        descriptor_index: usize,
        offset: u64,
        length: u64,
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

        if !*writable
            || !super::allows(
                self.descriptor_rights[descriptor_index],
                rights::HANDLE_RIGHT_WRITE,
            )
        {
            return Err(Error::PermissionDenied);
        }

        node.punch_hole(offset, length)
    }
}
