//! kernel/src/syscall/table/descriptors.rs
//!
//! Closing, duplicating, and describing a descriptor.
//!
//! One `impl SyscallTable` block of several: Rust lets a type's inherent
//! methods be spread across a module tree, and this file is the slice a
//! reader opens when that is what they came for.  It sees the table's
//! private fields because a child module may reach its parent's items.

use super::*;

/// Side effects collected before descriptors are dropped, applied after the
/// registry lock is released.
#[derive(Default)]
pub(crate) struct CloseEffects {
    pub(crate) woke_pipe_writer: bool,
    pub(crate) keys: alloc::vec::Vec<crate::scheduler::task::WaitKey>,
    pub(crate) local_names: alloc::vec::Vec<alloc::string::String>,
}

impl CloseEffects {
    /// Record the wake, epoll and local-name side effects of dropping
    /// `descriptor`.
    pub(crate) fn record(&mut self, descriptor: &Descriptor) {
        match descriptor {
            Descriptor::Pipe { end, .. } => {
                if end.kind() == crate::pipe::Kind::Write {
                    self.woke_pipe_writer = true;
                }
                self.keys.push(end.pipe().key());
            }
            Descriptor::Local { halves, .. } => {
                self.woke_pipe_writer = true;
                self.keys.push(halves.reader.pipe().key());
                self.keys.push(halves.writer.pipe().key());
            }
            Descriptor::Event { event, .. } => self.keys.push(event.key()),
            Descriptor::Timer { timer, .. } => self.keys.push(timer.key()),
            Descriptor::Mq { queue, .. } => self.keys.push(queue.key()),
            Descriptor::LocalListener { name, .. } => self.local_names.push(name.clone()),
            _ => {}
        }
    }

    /// Whether any side effect needs to run after the lock is dropped.
    pub(crate) fn is_empty(&self) -> bool {
        !self.woke_pipe_writer && self.keys.is_empty() && self.local_names.is_empty()
    }

    /// Release local names, wake blocked pipe readers and notify epoll
    /// instances.  Returns `(woken_blocked, woken_keyed)`.
    pub(crate) fn notify(self, report_close: bool) -> (usize, usize) {
        for name in self.local_names {
            crate::local::release(name.as_bytes());
        }
        let woken = if self.woke_pipe_writer {
            crate::scheduler::wake_blocked()
        } else {
            0
        };
        let mut keyed = 0;
        for key in self.keys {
            keyed += crate::epoll::notify(key);
        }
        if report_close && self.woke_pipe_writer {
            crate::process::diag::write_str("protofire: a close woke ");
            crate::process::diag::write_u32(woken as u32);
            crate::process::diag::write_str(" blocked and ");
            crate::process::diag::write_u32(keyed as u32);
            crate::process::diag::write_str(" keyed task(s)\n");
        }
        if woken + keyed > 0 {
            #[cfg(target_os = "none")]
            // SAFETY: the boot's own IPI path, installed before any program
            // ran.
            unsafe {
                arch::send_ipi_to_others()
            };
        }
        (woken, keyed)
    }
}

impl SyscallTable {
    /// Drain the accumulated close side effects so the caller can run them
    /// after releasing the registry lock.
    pub(crate) fn take_close_effects(&mut self) -> CloseEffects {
        core::mem::take(&mut self.close_effects)
    }

    /// Record close side effects for `taken` (which has already been removed
    /// from `self.descriptors`), suppressing `local::release(name)` while
    /// another open `LocalListener` descriptor still holds the same `name`.
    pub(crate) fn record_close_effect(&mut self, taken: &Descriptor) {
        if let Descriptor::LocalListener { name, .. } = taken {
            let still_open = self.descriptors.iter().any(|slot| {
                matches!(
                    slot,
                    Some(Descriptor::LocalListener { name: held, .. }) if held == name
                )
            });
            if !still_open {
                self.close_effects.record(taken);
            }
            return;
        }
        self.close_effects.record(taken);
    }

    /// Close a descriptor, returning its slot to the table.
    ///
    /// Refused for a descriptor another process opened: a `Close` a program did
    /// not own would end a reader's wait in a process it never touched, which
    /// is the same cross-process reach a bad pointer would give it.
    pub fn close_for(&mut self, number: usize, caller: Option<u32>) -> Result<()> {
        let slot = self.slot_of(number, caller)?;
        let taken = self
            .descriptors
            .get_mut(slot)
            .ok_or(Error::InvalidArgument)?
            .take()
            .ok_or(Error::InvalidArgument)?;
        self.record_close_effect(&taken);
        // The flags are the descriptor's, so closing it clears them.  A slot
        // that kept them would hand the next occupant an `FD_CLOEXEC` nobody
        // set, which `insert` also guards against and this makes redundant
        // rather than merely unlikely.
        self.descriptor_flags[slot] = 0;
        // The rights go with the slot, for the reason the flags do: a number
        // a later open reuses must not arrive carrying a stranger's mask.
        self.descriptor_rights[slot] = 0;
        self.clear_number(caller, number);
        drop(taken);
        Ok(())
    }

    /// Close a descriptor with no ownership check.
    ///
    /// The kernel's own release paths, which already know whose slot they are
    /// taking: `release_owned` walks by owner and the pipe's error path closes
    /// a descriptor it just made.
    pub fn close(&mut self, slot: usize) -> Result<()> {
        // The kernel-side close names a slot, not a process's number.  Find
        // who owns it so the owner's number is cleared too: a slot whose
        // number entry survives a close would make the next open hand back
        // a number the process still thinks is in use.
        let caller = self
            .owner_of(slot)
            .filter(|owner| *owner != crate::programs::BOOT_PROCESS)
            .map(Some)
            .unwrap_or(None);
        let number = self.number_of(caller, slot).unwrap_or(slot);
        self.close_for(number, caller)
    }

    /// The number of descriptors in use, for a boot line that reports it.
    pub fn open_descriptors(&self) -> usize {
        self.descriptors
            .iter()
            .filter(|slot| slot.is_some())
            .count()
    }

    /// Close every descriptor owned by `owner` that carries `FD_CLOEXEC`, and
    /// answer how many went.
    ///
    /// `exec`'s operation, and the whole point of the flag: a descriptor a
    /// program marked close-on-exec does not survive the image that replaces
    /// it. It is a **close**, not a hide, so a pipe's end count drops and a
    /// reader on the other side sees end-of-file, which is what a descriptor
    /// that is gone means.
    ///
    /// A build that never closed one would make `FD_CLOEXEC` a bit nothing acts
    /// on, which is the state `F_SETFD` used to refuse to enter.  This is that
    /// refusal's replacement: the bit is accepted *because* something closes
    /// it.
    pub fn close_on_exec(&mut self, owner: u32) -> usize {
        let mut closed = 0;
        for slot in 0..MAX_DESCRIPTORS {
            if self.descriptor_flags[slot] & fs_abi::FD_CLOEXEC as u8 == 0 {
                continue;
            }
            if self.descriptors[slot].is_none() || self.owner_of(slot) != Some(owner) {
                continue;
            }
            let caller = (owner != crate::programs::BOOT_PROCESS).then_some(owner);
            if let Some(number) = self.number_of(caller, slot) {
                self.clear_number(caller, number);
            }
            if let Some(taken) = self.descriptors[slot].take() {
                self.record_close_effect(&taken);
                drop(taken);
            }
            self.descriptor_flags[slot] = 0;
            self.descriptor_rights[slot] = 0;
            closed += 1;
        }
        closed
    }

    /// Duplicate a descriptor into a free slot, and answer the caller's
    /// lowest free number.
    ///
    /// `Dup`'s whole operation.  The caller keeps the original; the table gains
    /// a second handle on the same thing, which for a file is the same node at
    /// the same offset and for a pipe is the same end with its count raised.
    /// That is the difference the descriptor's own copy already carries,
    /// because a duplicate and a `fork`'s inherited copy are the same operation
    /// on the table and only the owner differs.
    ///
    /// The owner is the caller's, not the original's: a descriptor a process
    /// duplicates is that process's, and a table that kept the original's owner
    /// would hand the copy to a process that no longer exists.
    pub fn duplicate_for(&mut self, number: usize, caller: Option<u32>) -> Result<usize> {
        let slot = self.slot_of(number, caller)?;
        let source = self
            .descriptors
            .get(slot)
            .and_then(|cell| cell.as_ref())
            .ok_or(Error::InvalidArgument)?;
        let owner = caller.unwrap_or(crate::programs::BOOT_PROCESS);
        let copy = source.for_owner(owner);
        // The mask travels with the copy.  `insert` derives a mask from the
        // variant, which for a narrowed handle is the **wider** one it was
        // narrowed from: a `Dup` of a read-only view would hand back the
        // writable right it was granted away from, measured by
        // `a_duplicate_copies_the_mask` failing with 3 where it wanted 1.
        let mask = self.descriptor_rights[slot];
        let flags = self.descriptor_flags[slot];
        let number = self.insert_with_rights(copy, mask)?;
        if let Ok(new_slot) = self.slot_of(number, caller) {
            self.descriptor_flags[new_slot] = flags;
        }
        Ok(number)
    }

    /// Duplicate a descriptor **onto** a number the caller names.
    ///
    /// `Dup2`'s whole operation, and its two departures from
    /// [`Self::duplicate_for`] are the operation rather than convenience: the
    /// target's number is the caller's choice, and if the target already names
    /// an open descriptor that descriptor is closed first -- the sequence a
    /// caller relies on to put a file on standard output without a moment in
    /// which the number is free for another thread to take.
    ///
    /// A target equal to the source is **not** an error and changes nothing:
    /// the ABI's answer is the same number, and a caller that used `Dup2` as a
    /// checked "is this descriptor mine" gets its answer without losing the
    /// descriptor it asked about.
    pub fn duplicate_onto_for(
        &mut self,
        number: usize,
        target_number: usize,
        caller: Option<u32>,
    ) -> Result<usize> {
        let slot = self.slot_of(number, caller)?;
        if target_number >= MAX_DESCRIPTORS {
            return Err(Error::InvalidArgument);
        }
        if target_number == number {
            return Ok(target_number);
        }
        // The target is a number in the caller's table.  If it is free, a
        // slot is taken for it here; if it is in use, that slot is replaced.
        // Either way another process's number cannot name it: the caller's
        // table has no entry for a number it does not own.
        let target_slot = match self.slot_of(target_number, caller) {
            Ok(existing) => existing,
            Err(_) => {
                let free = self
                    .descriptors
                    .iter()
                    .position(Option::is_none)
                    .ok_or(Error::OutOfMemory)?;
                match caller {
                    None | Some(crate::programs::BOOT_PROCESS) => {
                        if free != target_number {
                            return Err(Error::InvalidArgument);
                        }
                    }
                    Some(pid) => {
                        if self
                            .numbers
                            .get(&pid)
                            .is_some_and(|table| table[target_number].is_some())
                        {
                            return Err(Error::InvalidArgument);
                        }
                        self.numbers.entry(pid).or_insert([None; MAX_DESCRIPTORS])[target_number] =
                            Some(free);
                    }
                }
                free
            }
        };
        // Close what the target holds before the copy is made, so a table with
        // no free slot still succeeds: the slot the target occupied is the one
        // the copy goes into, which is what makes `Dup2` usable when the table
        // is full.
        if let Some(replaced) = self.descriptors[target_slot].take() {
            self.record_close_effect(&replaced);
            drop(replaced);
        }
        self.descriptor_flags[target_slot] = 0;
        self.descriptor_rights[target_slot] = 0;
        let source = self
            .descriptors
            .get(slot)
            .and_then(|cell| cell.as_ref())
            .ok_or(Error::InvalidArgument)?;
        let owner = caller.unwrap_or(crate::programs::BOOT_PROCESS);
        self.descriptors[target_slot] = Some(source.for_owner(owner));
        // The copy carries the flags it was duplicated from: a caller that
        // marked a descriptor close-on-exec and then duplicated it to hand it
        // to a child's exec has marked both, which is what one handle means in
        // two slots.
        self.descriptor_flags[target_slot] = self.descriptor_flags[slot];
        // A duplicate is a copy and never a grant: it carries the mask it was
        // duplicated from, which is what one handle in two slots means.
        self.descriptor_rights[target_slot] = self.descriptor_rights[slot];
        Ok(target_number)
    }

    /// Duplicate a descriptor onto the lowest free number **at or above**
    /// `floor`.
    ///
    /// `F_DUPFD`'s operation, and the one place it differs from
    /// [`Self::duplicate_for`] is the floor: a caller that asks for the copy to
    /// be at least seven gets seven or more and never below, which is how a
    /// program reserves the low numbers for the standard streams it is about to
    /// place.
    ///
    /// A floor past the table is refused rather than clamped: a copy above the
    /// last slot does not exist, and answering a lower number instead would
    /// hand back a descriptor the caller did not ask for.
    pub fn duplicate_from_for(
        &mut self,
        number: usize,
        floor: usize,
        caller: Option<u32>,
    ) -> Result<usize> {
        let slot = self.slot_of(number, caller)?;
        if floor >= MAX_DESCRIPTORS {
            return Err(Error::InvalidArgument);
        }
        let source = self
            .descriptors
            .get(slot)
            .and_then(|cell| cell.as_ref())
            .ok_or(Error::InvalidArgument)?;
        let owner = caller.unwrap_or(crate::programs::BOOT_PROCESS);
        let copy = source.for_owner(owner);
        let kernel = matches!(caller, None | Some(crate::programs::BOOT_PROCESS));
        let free = if kernel {
            self.descriptors
                .iter()
                .enumerate()
                .skip(floor)
                .find_map(|(index, cell)| cell.is_none().then_some(index))
                .ok_or(Error::OutOfMemory)?
        } else {
            self.descriptors
                .iter()
                .position(Option::is_none)
                .ok_or(Error::OutOfMemory)?
        };
        let placed = match caller {
            None | Some(crate::programs::BOOT_PROCESS) => free,
            Some(pid) => {
                let table = self.numbers.entry(pid).or_insert([None; MAX_DESCRIPTORS]);
                let placed = (floor..MAX_DESCRIPTORS)
                    .find(|number| table[*number].is_none())
                    .ok_or(Error::OutOfMemory)?;
                table[placed] = Some(free);
                placed
            }
        };
        self.descriptors[free] = Some(copy);
        // The copy carries the source's flags and mask, which is what one
        // handle in two slots means.  A slot a previous close freed keeps
        // neither, and a reused one may still hold them.
        self.descriptor_flags[free] = self.descriptor_flags[slot];
        self.descriptor_rights[free] = self.descriptor_rights[slot];
        Ok(placed)
    }

    /// Whether a descriptor names an open file, and if so the node.
    ///
    /// The per-descriptor `fcntl` commands need the node and not only the
    /// rights: `F_GETFL` reads the node's non-blocking flag and
    /// `F_GETPIPE_SZ` its capacity, and neither is the descriptor's.  The
    /// binding that reaches the node lives here rather than in the handler so
    /// the handler names what it wants instead of reaching into a variant.
    pub(super) fn file_node(
        &self,
        number: usize,
        caller: Option<u32>,
    ) -> Result<&Arc<dyn fs::VNode>> {
        let slot = self.slot_of(number, caller)?;
        let slot = self
            .descriptors
            .get(slot)
            .ok_or(Error::InvalidArgument)?
            .as_ref()
            .ok_or(Error::InvalidArgument)?;
        let Descriptor::File { node, .. } = slot else {
            return Err(Error::InvalidArgument);
        };
        Ok(node)
    }
}
