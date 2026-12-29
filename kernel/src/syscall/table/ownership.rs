//! kernel/src/syscall/table/ownership.rs
//!
//! Who owns a descriptor, and how ownership moves.
//!
//! One `impl SyscallTable` block of several: Rust lets a type's inherent
//! methods be spread across a module tree, and this file is the slice a
//! reader opens when that is what they came for.  It sees the table's
//! private fields because a child module may reach its parent's items.

use super::*;

impl SyscallTable {
    /// The process that holds a descriptor, if one does.
    pub(crate) fn owner_of(&self, descriptor: usize) -> Option<u32> {
        match self.descriptors.get(descriptor)? {
            Some(Descriptor::File { owner, .. })
            | Some(Descriptor::Pipe { owner, .. })
            | Some(Descriptor::UdpSocket { owner, .. })
            | Some(Descriptor::TcpListener { owner, .. })
            | Some(Descriptor::TcpStream { owner, .. })
            | Some(Descriptor::Local { owner, .. })
            | Some(Descriptor::Event { owner, .. })
            | Some(Descriptor::Timer { owner, .. })
            | Some(Descriptor::Signal { owner, .. })
            | Some(Descriptor::Epoll { owner, .. })
            | Some(Descriptor::Mq { owner, .. })
            | Some(Descriptor::LocalListener { owner, .. })
            | Some(Descriptor::Raw { owner, .. })
            | Some(Descriptor::DccpBound { owner, .. })
            | Some(Descriptor::DccpListener { owner, .. })
            | Some(Descriptor::DccpConnection { owner, .. })
            | Some(Descriptor::Service { owner, .. }) => Some(*owner),
            None => None,
        }
    }

    /// The slot `number` names to this caller, or the error to answer with.
    ///
    /// A descriptor number belongs to a process: the caller's table is the only
    /// route from a number to a slot, and a child's copy sits at the number
    /// its parent held.  There is no ancestor rule to reach through, because
    /// a number that is not in this caller's table names nothing to it.
    /// `InvalidArgument` and not `PermissionDenied` for the same reason the
    /// ownership check used: a caller told "denied" learns that the slot
    /// exists and can probe which numbers are in use.
    ///
    /// A caller with no pid, and the boot process, name slots directly.  The
    /// kernel reads a file through the table before any program exists.
    pub(super) fn slot_of(&self, number: usize, caller: Option<u32>) -> Result<usize> {
        if number >= MAX_DESCRIPTORS {
            return Err(Error::InvalidArgument);
        }
        match caller {
            None | Some(crate::programs::BOOT_PROCESS) => Ok(number),
            Some(pid) => self
                .numbers
                .get(&pid)
                .and_then(|table| table[number])
                .filter(|slot| *slot < MAX_DESCRIPTORS && self.descriptors[*slot].is_some())
                .ok_or(Error::InvalidArgument),
        }
    }

    /// Clear one number from a caller's table, dropping an empty table.
    pub(super) fn clear_number(&mut self, caller: Option<u32>, number: usize) {
        let Some(pid) = caller.filter(|pid| *pid != crate::programs::BOOT_PROCESS) else {
            return;
        };
        let Some(table) = self.numbers.get_mut(&pid) else {
            return;
        };
        table[number] = None;
        if table.iter().all(Option::is_none) {
            self.numbers.remove(&pid);
        }
    }

    /// The number a caller names `slot` by, if it does.
    pub(super) fn number_of(&self, caller: Option<u32>, slot: usize) -> Option<usize> {
        let pid = caller?;
        if pid == crate::programs::BOOT_PROCESS {
            return Some(slot);
        }
        self.numbers
            .get(&pid)?
            .iter()
            .position(|entry| *entry == Some(slot))
    }

    /// Reserve a free slot and the caller's lowest free number for it.
    ///
    /// A new slot first, then a number: a table with a free number but no
    /// free slot takes nothing, and the reverse leaves a number pointing at
    /// no descriptor.  The boot process keeps naming slots directly.
    pub(super) fn reserve(&mut self, caller: Option<u32>) -> Result<(usize, usize)> {
        let slot = self
            .descriptors
            .iter()
            .position(Option::is_none)
            .ok_or(Error::OutOfMemory)?;
        let number = match caller {
            None | Some(crate::programs::BOOT_PROCESS) => slot,
            Some(pid) => {
                // The free number is found before an empty table is made:
                // a full table refuses and takes nothing, not even the
                // map entry a failed open would otherwise leave behind.
                let number = self
                    .numbers
                    .get(&pid)
                    .map(|table| table.iter().position(Option::is_none))
                    .unwrap_or(Some(0))
                    .ok_or(Error::OutOfMemory)?;
                self.numbers.entry(pid).or_insert([None; MAX_DESCRIPTORS])[number] = Some(slot);
                number
            }
        };
        Ok((number, slot))
    }

    /// Install a descriptor at a caller-chosen number.
    ///
    /// `Dup2` and `fork` need this rather than [`Self::reserve`]: their number
    /// is fixed by the call or by the parent's table.  A slot is still taken
    /// from the machine-wide pool.
    pub(super) fn install_at(
        &mut self,
        caller: Option<u32>,
        number: usize,
        descriptor: Descriptor,
        rights: u32,
    ) -> Result<()> {
        if number >= MAX_DESCRIPTORS {
            return Err(Error::InvalidArgument);
        }
        let slot = self
            .descriptors
            .iter()
            .position(Option::is_none)
            .ok_or(Error::OutOfMemory)?;
        match caller {
            None | Some(crate::programs::BOOT_PROCESS) => {
                if number != slot {
                    return Err(Error::InvalidArgument);
                }
            }
            Some(pid) => {
                if self
                    .numbers
                    .get(&pid)
                    .is_some_and(|table| table[number].is_some())
                {
                    return Err(Error::InvalidArgument);
                }
                self.numbers.entry(pid).or_insert([None; MAX_DESCRIPTORS])[number] = Some(slot);
            }
        }
        self.descriptors[slot] = Some(descriptor);
        self.descriptor_flags[slot] = 0;
        self.descriptor_rights[slot] = rights;
        Ok(())
    }

    /// Copy every descriptor `parent` holds to `child`, answering how many.
    ///
    /// `fork`'s inheritance: a child starts with its parent's open
    /// descriptors, owned by the child, so closing or reading them is the
    /// child's own business and the parent's slots are untouched.  A pipe's
    /// count rises with each end copied, because the child holds a handle the
    /// pipe must wait for.
    ///
    /// Answers the count so the boot can report it; `0` for a parent with
    /// nothing open.
    pub(crate) fn inherit(&mut self, parent: u32, child: u32) -> usize {
        // Collected first: `install_at` borrows the table mutably while the
        // sources are read from it.  The parent's numbers, not its slots, are
        // what the child must inherit, because a number is a process's.
        let mut inherited = alloc::vec::Vec::new();
        if let Some(table) = self.numbers.get(&parent) {
            for (number, slot) in table.iter().enumerate() {
                let Some(slot) = *slot else {
                    continue;
                };
                let Some(descriptor) = self.descriptors[slot].as_ref() else {
                    continue;
                };
                // The mask travels with the copy, for `duplicate_for`'s
                // reason: deriving the variant's default would hand a child
                // a right its parent had been granted away from.
                inherited.push((
                    number,
                    descriptor.for_owner(child),
                    self.descriptor_rights[slot],
                ));
            }
        }
        let mut copied = 0;
        for (number, descriptor, mask) in inherited {
            if self
                .install_at(Some(child), number, descriptor, mask)
                .is_ok()
            {
                copied += 1;
            } else {
                // The table is full.  What was copied stays and the count says
                // how much: a `fork` that half-succeeded is a state a program
                // can observe, and it is better reported than hidden.
                break;
            }
        }
        copied
    }

    /// Take a descriptor **out** of the table, owner-checked, answering it.
    ///
    /// A transfer's half: the donor's slot goes when the send answers, which
    /// is what makes the send a move, and the descriptor that comes back is
    /// still the donor's until the receiver's install re-owns it.  A number
    /// the caller does not own is `InvalidArgument`, the same reading the
    /// owner check everywhere else keeps: the slot is not a descriptor to
    /// this caller at all, and saying so names nothing about which numbers
    /// are in use.
    #[cfg(target_os = "none")]
    #[cfg(target_os = "none")]
    pub(crate) fn take_owned(&mut self, number: usize, caller: Option<u32>) -> Result<Descriptor> {
        let slot = self.slot_of(number, caller)?;
        let taken = self
            .descriptors
            .get_mut(slot)
            .ok_or(Error::InvalidArgument)?
            .take()
            .ok_or(Error::InvalidArgument)?;
        self.clear_number(caller, number);
        // Flags and rights belong to the slot's occupant, not to the slot:
        // the move takes the descriptor and leaves nothing of its mask behind.
        self.descriptor_flags[slot] = 0;
        self.descriptor_rights[slot] = 0;
        Ok(taken)
    }

    /// Release everything `owner` still holds, answering how many were closed.
    ///
    /// The exit path's release.  A process that exits without closing what it
    /// opened would otherwise leave its ends in the table for ever: a pipe's
    /// write end would keep a reader waiting for a writer that had ceased to
    /// exist, and the slot would be unreachable, a descriptor number a program
    /// could name only after it had gone.
    ///
    /// Dropping a `Descriptor` is the whole close: a pipe `End`'s drop moves
    /// the pipe's count, which is what turns a reader's "no bytes yet" into
    /// end-of-file.  So this is the same release a `Close` makes, done for
    /// every slot the process owned.
    ///
    /// Answers the count rather than nothing so the caller can report it: a
    /// boot line saying how many a process's exit released is what makes the
    /// release observable rather than assumed.
    pub(crate) fn release_owned(&mut self, owner: u32) -> usize {
        // Every name this process was listening on, taken before the slots go:
        // the name is `crate::local`'s state and not the table's, and a
        // listener's descriptor dropped without it would hold a name nothing
        // could bind again.  Collected first because the release reads the
        // slot while the loop below takes it.
        let names = self.local_names_of(owner);
        let mut released = 0;
        for index in 0..MAX_DESCRIPTORS {
            let owned = match &self.descriptors[index] {
                Some(Descriptor::File { owner: held, .. })
                | Some(Descriptor::Pipe { owner: held, .. })
                | Some(Descriptor::UdpSocket { owner: held, .. })
                | Some(Descriptor::TcpListener { owner: held, .. })
                | Some(Descriptor::TcpStream { owner: held, .. })
                | Some(Descriptor::Local { owner: held, .. })
                | Some(Descriptor::LocalListener { owner: held, .. })
                | Some(Descriptor::Event { owner: held, .. })
                | Some(Descriptor::Timer { owner: held, .. })
                | Some(Descriptor::Signal { owner: held, .. })
                | Some(Descriptor::Epoll { owner: held, .. })
                | Some(Descriptor::Mq { owner: held, .. })
                | Some(Descriptor::Raw { owner: held, .. })
                | Some(Descriptor::DccpBound { owner: held, .. })
                | Some(Descriptor::DccpListener { owner: held, .. })
                | Some(Descriptor::DccpConnection { owner: held, .. })
                | Some(Descriptor::Service { owner: held, .. }) => *held == owner,
                None => false,
            };
            if owned && let Some(taken) = self.descriptors[index].take() {
                self.close_effects.record(&taken);
                self.descriptor_flags[index] = 0;
                self.descriptor_rights[index] = 0;
                drop(taken);
                released += 1;
            }
        }
        // Retain explicit local-name cleanup for any descriptor whose name was
        // already recorded, even before `notify` runs outside the lock.
        for name in names {
            if !self
                .close_effects
                .local_names
                .iter()
                .any(|existing| existing == &name)
            {
                self.close_effects.local_names.push(name);
            }
        }
        // The process is gone, so no number of its may name a slot again.
        self.numbers.remove(&owner);
        released
    }
}
