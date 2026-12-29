//! kernel/src/syscall/handlers/memory.rs
//!
//! The address space: mappings, shared memory, the break, and reclaiming.
//!
//! One family of the calls `syscall::handlers` serves.  It sees the
//! module's imports because a child module may reach its parent's items.

use super::*;

/// Map anonymous memory, answering the base address.
///
/// `Mmap(addr_hint, length, protection, flags)`: the hint is where the caller
/// would like the mapping, `length` is in bytes and rounded up, the protection
/// is a `PROT_*` set, and the flags are a `MAP_*` set that has to name
/// anonymous private memory, this kernel has no file-backed mapping and no
/// shared one.
///
/// A hint of zero means "somewhere", which is the ordinary call.  A hint that
/// names a specific address is honoured when it is page-aligned and still below
/// the kernel's own descending cursor; a hint it cannot honour is treated as
/// zero rather than refused, because the four numbers this ABI gives a caller
/// have nowhere else to say "I do not care".
pub fn mmap(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let hint = arguments.context.arg(0);
    let length = arguments.context.arg(1);
    let protection = arguments.context.arg(2);
    let flags = arguments.context.arg(3);
    validate_zeroed_args(arguments.context, 4)?;

    if length == 0 || length > memory_abi::MAP_MAX_BYTES {
        return Err(Error::InvalidArgument);
    }
    validate_known_flags(protection, memory_abi::PROT_KNOWN)?;
    validate_known_flags(flags, memory_abi::MAP_KNOWN_FLAGS)?;
    // Anonymous is not optional: a mapping this kernel cannot back with a file
    // is one it must refuse rather than quietly make anonymous.
    if flags & memory_abi::MAP_ANONYMOUS == 0 {
        return Err(Error::InvalidArgument);
    }
    let writable = protection & memory_abi::PROT_WRITE != 0;
    let executable = protection & memory_abi::PROT_EXEC != 0;
    // Write and execute together is the one pair that turns a bug into an
    // exploit, and the loader already refuses it for images.  Refusing it here
    // keeps the rule one rule.
    if writable && executable {
        return Err(Error::InvalidArgument);
    }

    // A host has no page table to map into, so the validation above is the
    // whole of what is testable there and the mapping answers `NotImplemented`.
    // The handler is still the same function, so a host test that exercises the
    // argument rules is exercising the code a machine runs.
    #[cfg(target_os = "none")]
    {
        let mapped = crate::scheduler::map_current(
            crate::per_cpu::current_slot(),
            hint,
            length,
            writable,
            executable,
        )
        .ok_or(Error::OutOfMemory)?;
        Ok(Dispatch::complete(mapped))
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = (hint, length, writable, executable);
        Err(Error::NotImplemented)
    }
}

/// Unmap a range, answering how many pages were taken away.
///
/// `Munmap(addr, length)`: both are byte values, the address is rounded down
/// and the length up, and a range with nothing mapped in it is a success of
/// zero rather than an error, asking to remove what is not there has two true
/// answers and the quiet one is the honest one.
pub fn munmap(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let address = arguments.context.arg(0);
    let length = arguments.context.arg(1);
    validate_zeroed_args(arguments.context, 2)?;

    if length == 0 {
        return Err(Error::InvalidArgument);
    }
    let base = address & !(paging::PAGE_SIZE - 1);
    let rounded = length
        .checked_add(paging::PAGE_SIZE - 1)
        .ok_or(Error::InvalidArgument)?
        & !(paging::PAGE_SIZE - 1);
    if base < crate::address_space::USER_BASE
        || base
            .checked_add(rounded)
            .is_none_or(|end| end > crate::address_space::USER_LIMIT)
    {
        return Err(Error::InvalidArgument);
    }

    #[cfg(target_os = "none")]
    {
        let taken = crate::scheduler::unmap_current(crate::per_cpu::current_slot(), base, rounded)
            .ok_or(Error::InvalidArgument)?;
        Ok(Dispatch::complete(taken))
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = (base, rounded);
        Err(Error::NotImplemented)
    }
}

/// Name a shared region, making it if the caller asked to.
///
/// `ShmGet(key, bytes, flags)`.  `key` is a signed word because a program may
/// pass any name; `0` is `IPC_PRIVATE`, which always makes a region no other
/// process can find by name, and the answer is the identifier as an unsigned
/// 32-bit word: the key itself for a named region, and a word with its top bit
/// set for a private one.
///
/// `IPC_CREAT` is required to make a named region, so a mistyped key is
/// `NotFound` rather than a second region nobody wanted.  An unknown flag bit
/// is `InvalidArgument`, the rule every call in this tree keeps.
///
/// The length is rounded up to a page by the region, and a request of zero is
/// refused here: a name with nothing behind it is not a region.
pub fn shm_get(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let key = arguments.context.arg(0) as i32;
    let bytes = arguments.context.arg(1);
    let flags = arguments.context.arg(2);
    validate_zeroed_args(arguments.context, 3)?;
    validate_known_flags(flags, memory_abi::SHM_GET_KNOWN_FLAGS)?;

    if bytes == 0 || bytes > memory_abi::MAP_MAX_BYTES {
        return Err(Error::InvalidArgument);
    }
    // Negative identifiers belong to `IPC_PRIVATE`.  Letting a named key use
    // one would collide with the counter that hands private identifiers out,
    // making two regions share a name.
    if key < memory_abi::IPC_PRIVATE {
        return Err(Error::InvalidArgument);
    }
    let create = flags & memory_abi::IPC_CREAT != 0;
    let caller_uid = arguments
        .context
        .caller_uid
        .unwrap_or(security::token::ROOT_USER_ID);
    // A key the caller names must exist unless it asked to create it, which is
    // the whole of what `IPC_CREAT` means; `IPC_PRIVATE` skips the question
    // because a private region has no name to find.
    if key != memory_abi::IPC_PRIVATE && !create {
        #[cfg(target_os = "none")]
        {
            let region = crate::shm::target::lookup(key).ok_or(Error::NotFound)?;
            let region = region.lock();
            if !region.allows_uid(caller_uid) {
                return Err(Error::PermissionDenied);
            }
            if region.marked() {
                return Err(Error::Busy);
            }
        }
        #[cfg(not(target_os = "none"))]
        return Err(Error::NotImplemented);
    }

    #[cfg(target_os = "none")]
    {
        let identifier = if key == memory_abi::IPC_PRIVATE {
            let identifier = crate::shm::target::next_private();
            crate::shm::target::create(identifier, bytes, caller_uid).ok_or(Error::OutOfMemory)?;
            identifier
        } else if create {
            // Lookup and creation are one operation.  A split lookup/create
            // lets two CPUs both create the same named key.
            crate::shm::target::get_or_create(key, bytes, caller_uid)?;
            key
        } else {
            let existing = crate::shm::target::lookup(key).ok_or(Error::NotFound)?;
            let existing = existing.lock();
            if !existing.allows_uid(caller_uid) {
                return Err(Error::PermissionDenied);
            }
            if existing.marked() {
                return Err(Error::Busy);
            }
            if bytes > existing.bytes() {
                return Err(Error::InvalidArgument);
            }
            key
        };
        Ok(Dispatch::complete(crate::shm::answer_word(identifier)))
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = (create, caller_uid);
        Err(Error::NotImplemented)
    }
}

/// Map a shared region into the calling process, answering where.
///
/// `ShmAt(identifier, address, flags)`: `address` is zero, because the kernel
/// chooses where a region goes and a fixed address is a program asserting a
/// number about a space it does not own.  The flags are the protection word, so
/// an attach says whether it wants to write the region.
///
/// The mapping is the whole region and it stays writable: nothing is demoted
/// and nothing is marked copy-on-write, which is the whole difference from a
/// fork.
pub fn shm_at(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let identifier = arguments.context.arg(0) as i32;
    let address = arguments.context.arg(1);
    let flags = arguments.context.arg(2);
    validate_zeroed_args(arguments.context, 3)?;
    validate_known_flags(flags, memory_abi::SHM_AT_KNOWN_FLAGS)?;

    if address != 0 {
        // The frozen ABI has a slot for it and this design does not honour it:
        // a fixed address is refused rather than quietly replaced by the
        // kernel's choice, because a program that asked for one and did not
        // get it would read the region through an address it was wrong about.
        return Err(Error::InvalidArgument);
    }
    if identifier == 0 {
        return Err(Error::InvalidArgument);
    }
    let writable = flags & memory_abi::PROT_WRITE != 0;
    let executable = flags & memory_abi::PROT_EXEC != 0;
    if writable && executable {
        return Err(Error::InvalidArgument);
    }

    #[cfg(target_os = "none")]
    {
        let caller_uid = arguments
            .context
            .caller_uid
            .unwrap_or(security::token::ROOT_USER_ID);
        // `attach` owns the whole transition: pending, mapping, then the
        // attached count.  A second count here would make one mapping look like
        // two and prevent `IPC_RMID` from ever reaching zero.
        let base = crate::shm::target::attach(identifier, writable, executable, caller_uid)?;
        Ok(Dispatch::complete(base))
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = (identifier, writable, executable);
        Err(Error::NotImplemented)
    }
}

/// Unmap one attach of a shared region.
///
/// `ShmDt(address)`: the address `ShmAt` answered.  The frames are released and
/// the region survives, because an attach is one process's mapping and a region
/// outlives the process that made it.
pub fn shm_dt(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let address = arguments.context.arg(0);
    validate_zeroed_args(arguments.context, 1)?;
    if address < crate::address_space::USER_BASE || !address.is_multiple_of(paging::PAGE_SIZE) {
        return Err(Error::InvalidArgument);
    }

    #[cfg(target_os = "none")]
    {
        if !crate::shm::target::detach(address) {
            // The address names no attach, so a program handed a number that
            // is not one it got from `ShmAt`: the same answer a descriptor
            // naming nothing gets.
            return Err(Error::NotFound);
        }
        Ok(Dispatch::complete(0))
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = address;
        Err(Error::NotImplemented)
    }
}

/// Change a shared region's life, or answer what it is.
///
/// `ShmCtl(identifier, command, record, length)`.  `IPC_RMID` marks the region
/// for destruction, which happens when its last attach goes; freeing now would
/// take memory out from under a program that still has it mapped.  `IPC_STAT`
/// writes the region's length and attach count into the caller's record.
pub fn shm_ctl(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let identifier = arguments.context.arg(0) as i32;
    let command = arguments.context.arg(1);
    if identifier == 0 {
        return Err(Error::InvalidArgument);
    }

    match command {
        memory_abi::IPC_RMID => {
            // A record is not used by this command, so every slot after the
            // two identifiers must be zero.
            validate_zeroed_args(arguments.context, 2)?;
            #[cfg(target_os = "none")]
            {
                let caller_uid = arguments
                    .context
                    .caller_uid
                    .unwrap_or(security::token::ROOT_USER_ID);
                let region = crate::shm::target::lookup(identifier).ok_or(Error::NotFound)?;
                if !region.lock().allows_uid(caller_uid) {
                    return Err(Error::PermissionDenied);
                }
                if !crate::shm::target::mark(identifier) {
                    return Err(Error::NotFound);
                }
                Ok(Dispatch::complete(0))
            }
            #[cfg(not(target_os = "none"))]
            {
                let _ = identifier;
                Err(Error::NotImplemented)
            }
        }
        memory_abi::IPC_STAT => {
            // The record pointer and its length occupy slots two and three;
            // only the tail after them is reserved and must be zero.
            validate_zeroed_args(arguments.context, 4)?;
            let destination = arguments
                .buffer
                .as_deref_mut()
                .ok_or(Error::InvalidArgument)?;
            if destination.len() < memory_abi::SHM_STAT_SIZE {
                return Err(Error::InvalidArgument);
            }
            #[cfg(target_os = "none")]
            {
                let caller_uid = arguments
                    .context
                    .caller_uid
                    .unwrap_or(security::token::ROOT_USER_ID);
                let region = crate::shm::target::lookup(identifier).ok_or(Error::NotFound)?;
                if !region.lock().allows_uid(caller_uid) {
                    return Err(Error::PermissionDenied);
                }
                let (bytes, attaches) =
                    crate::shm::target::stat(identifier).ok_or(Error::NotFound)?;
                destination[memory_abi::SHM_STAT_BYTES_OFFSET
                    ..memory_abi::SHM_STAT_BYTES_OFFSET + core::mem::size_of::<usize>()]
                    .copy_from_slice(&bytes.to_le_bytes());
                destination[memory_abi::SHM_STAT_ATTACHES_OFFSET
                    ..memory_abi::SHM_STAT_ATTACHES_OFFSET + core::mem::size_of::<usize>()]
                    .copy_from_slice(&attaches.to_le_bytes());
                Ok(Dispatch::complete(0))
            }
            #[cfg(not(target_os = "none"))]
            {
                let _ = identifier;
                Err(Error::NotImplemented)
            }
        }
        _ => Err(Error::InvalidArgument),
    }
}

/// Read or move the program's break.
///
/// `Brk(new_break)`: zero is a query, anything else is a request to grow to
/// that address.  The answer is the break the kernel now holds, so a caller
/// that asked for more than it can have learns what it actually got, which is
/// the whole reason the call answers with a value rather than with success.
pub fn brk(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let requested = arguments.context.arg(0);
    validate_zeroed_args(arguments.context, 1)?;

    #[cfg(target_os = "none")]
    {
        let current = crate::scheduler::brk_current(crate::per_cpu::current_slot(), requested)
            .ok_or(Error::OutOfMemory)?;
        Ok(Dispatch::complete(current))
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = requested;
        Err(Error::NotImplemented)
    }
}

/// Give back pages the space is holding, answering how many came back.
///
/// `ReclaimPages(target)`: `target` is how many pages the caller would like
/// returned and zero means "as many as will go".  This tree's answer is the
/// first that is honest, it walks the space's own records and gives back the
/// ones no page table names any more, which is the only set the kernel can
/// identify without a scan of every program.
///
/// A diagnostic, not a policy: a caller that relied on it to bound its
/// footprint would be relying on the kernel's timing rather than its own
/// bookkeeping.
pub fn reclaim_pages(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let target = arguments.context.arg(0);
    validate_zeroed_args(arguments.context, 1)?;
    #[cfg(target_os = "none")]
    {
        let reclaimed =
            crate::scheduler::reclaim_current(crate::per_cpu::current_slot(), target).unwrap_or(0);
        Ok(Dispatch::complete(reclaimed))
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = target;
        Err(Error::NotImplemented)
    }
}
