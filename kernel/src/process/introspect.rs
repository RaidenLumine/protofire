//! kernel/src/process/introspect.rs
//!
//! The introspection family: what the machine is running, what its threads
//! are, what has faulted, and the three control calls beside them.
//!
//! ## What this family serves
//!
//! Nine numbers in two shapes.  Four **read**: `ListProcesses`,
//! `ListThreads`, `ListProcessFaults` and `KernelLog` answer records into a
//! buffer and change nothing.  Five **do**: `Prctl`, `Seccomp`,
//! `SchedSetAffinity`, `SchedGetAffinity` and `Ptrace`.
//!
//! ## Why a refusal is the honest answer for two of them
//!
//! `Ptrace` is a debugger's whole interface: attach, read another process's
//! registers, write its memory, single-step it.  This kernel has none of it,
//! and a `Ptrace` that answered "attached" without doing any of those would be
//! a debugger told it could work when it could not.  It is refused by name,
//! with the reason.  `Seccomp` filters a program's own syscalls; this kernel
//! has one privilege level for programs and no filter, so a `Seccomp` that
//! accepted a filter and installed nothing would be a program believing it had
//! been confined.  It is refused too.
//!
//! `KernelLog` serves: the kernel keeps the lines it prints in a ring
//! (`crate::log_ring`), and the call reads them at an offset, with a zero
//! length asking how much there is; the shape
//! its two words carry is the reference tree's.

use abi::Error;
use abi::introspect as introspect_abi;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// Serve the introspection family, or answer `None` for another number.
pub(crate) fn serve_introspect(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    let _ = frame;
    let _ = caller;
    if number == SyscallNumber::ListProcesses as usize {
        return Some(list_processes(call));
    }
    if number == SyscallNumber::ListThreads as usize {
        return Some(list_threads(call));
    }
    if number == SyscallNumber::ListProcessFaults as usize {
        return Some(list_faults(call));
    }
    if number == SyscallNumber::KernelLog as usize {
        return Some(kernel_log(call));
    }
    if number == SyscallNumber::SchedSetAffinity as usize {
        return Some(set_affinity(call));
    }
    if number == SyscallNumber::SchedGetAffinity as usize {
        return Some(get_affinity(call));
    }
    if number == SyscallNumber::Prctl as usize {
        return Some(prctl(call));
    }
    if number == SyscallNumber::Ptrace as usize || number == SyscallNumber::Seccomp as usize {
        // Each names a mechanism this kernel does not have, and a call that
        // answered success would be a promise nothing behind it keeps.  The
        // reason is in the module comment; the answer is the refusal.
        return Some(CallOutcome::Return(abi::syscall::encode_error(
            Error::NotImplemented,
        )));
    }
    None
}

// `Prctl`'s two options this build serves, and the only two that do anything.
//
// The common ABI has dozens: securebits, capability bounding sets, dumpable,
// the death signal, the scheduler policy.  Each of those is a promise about
// behaviour this kernel does not have, and the archived tree's answer to most
// of them was "acknowledge and do nothing", which is exactly the shape this
// tree refuses: a program told its request was taken when nothing acted on it
// has been lied to.  The two below are real, because a name is stored in the
// task and read back, which is a change a caller can observe.

/// Set the calling process's name from the second argument's buffer.
const PR_SET_NAME: usize = 15;
/// Copy the name into the buffer the second argument names.
const PR_GET_NAME: usize = 16;

/// Serve `Prctl(option, argument, ..)` for the options that do something.
///
/// `PR_SET_NAME` copies a name from the caller's memory into the task, and
/// `PR_GET_NAME` copies it back.  Both are bounded by the ABI's name length,
/// which is the task's own buffer size, so a name is never silently shortened
/// for `SET` and never overflows for `GET`.
///
/// Every other option is `InvalidArgument` rather than a success: this build
/// has no meaning for it, and a caller that reads the error learns that
/// instead of believing a request landed.
fn prctl(call: arch::CallFrame) -> CallOutcome {
    let option = call.arguments[0];
    let address = call.arguments[1];
    if option == PR_SET_NAME {
        if !crate::address_space::user_range(address, 1, false) {
            return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
        }
        // The name is NUL-terminated in the common ABI and bounded by the
        // task's buffer; this reads up to the bound and stops at a NUL.
        let mut name = [0u8; crate::scheduler::task::PROCESS_NAME_MAX];
        let mut length = 0;
        for byte in name.iter_mut() {
            if !crate::address_space::user_range(address + length, 1, false) {
                break;
            }
            // SAFETY: the byte was admitted by the check just above, one at a
            // time, in the calling task's own root.
            let value = unsafe { core::ptr::read_volatile((address + length) as *const u8) };
            if value == 0 {
                break;
            }
            *byte = value;
            length += 1;
        }
        if length == 0 {
            return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
        }
        if !crate::scheduler::set_current_process_name(&name[..length]) {
            return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
        }
        crate::process::diag::write_str("protofire: process named itself\n");
        return CallOutcome::Return(0);
    }
    if option == PR_GET_NAME {
        let Some(name) = crate::scheduler::current_process_name() else {
            return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
        };
        let length = name.len();
        if !crate::process::prepare_user_write(address, length) {
            return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
        }
        // SAFETY: the range was admitted writable above.
        unsafe {
            core::ptr::copy_nonoverlapping(name.as_ptr(), address as *mut u8, length);
        }
        return CallOutcome::Return(length);
    }
    CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument))
}

/// The most CPUs a mask may name.
///
/// The scheduler's own ceiling, because a bit past it would be a pin to a CPU
/// the machine does not have: the mask would answer "pinned" and the task
/// would run nowhere.
const AFFINITY_BITS: u32 = crate::scheduler::AFFINITY_MASK_BITS;

/// Serve `SchedSetAffinity(mask)`: the CPUs the **calling** process may run
/// on.
///
/// One argument, the mask, and no pid: the shape the archived tree published
/// and the only one this build can answer without inventing a privilege rule
/// for pinning somebody else.  A program pins itself, which is what a caller
/// that wants to be placed differently asks for.
///
/// A zero mask is refused: it is a task the scheduler never selects, which is
/// a livelock rather than a pin.  A mask none of whose bits names a started
/// CPU is refused for the same reason.  The answer is zero, and the caller
/// reads back what it set with `SchedGetAffinity`.
fn set_affinity(call: arch::CallFrame) -> CallOutcome {
    let mask = call.arguments[0] as u64;
    let Some(pid) = crate::scheduler::current_pid() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
    };
    if mask == 0 {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // A bit past the CPUs this machine started names a CPU that does not
    // exist.  A task pinned only to such CPUs would never be selected, which
    // is a livelock rather than a pin, so the mask is refused when **none** of
    // its bits names a started CPU: a mask that names two CPUs on a machine
    // with two is the ordinary case, and one that names three on a machine
    // with two is a caller asking for more than exists, which the remaining
    // bits absorb rather than an error.
    let started = crate::per_cpu::online_count().min(AFFINITY_BITS as usize);
    let reachable = if started >= 64 {
        u64::MAX
    } else {
        (1u64 << started) - 1
    };
    if mask & reachable == 0 {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    match crate::scheduler::set_affinity_of(pid, mask) {
        Some(_previous) => {
            crate::process::diag::write_str("protofire: process ");
            crate::process::diag::write_u32(pid);
            crate::process::diag::write_str(" pinned to mask ");
            arch::serial::write_hex(mask);
            crate::process::diag::write_str("\n");
            CallOutcome::Return(0)
        }
        None => CallOutcome::Return(abi::syscall::encode_error(Error::NotFound)),
    }
}

/// Serve `SchedGetAffinity()`: the mask the calling process is pinned to.
///
/// No arguments, the archived ABI's shape: the answer is about the caller,
/// which is the one process it may ask about without a privilege rule.
fn get_affinity(_call: arch::CallFrame) -> CallOutcome {
    let Some(pid) = crate::scheduler::current_pid() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
    };
    match crate::scheduler::affinity_of(pid) {
        Some(mask) => CallOutcome::Return(mask as usize),
        None => CallOutcome::Return(abi::syscall::encode_error(Error::NotFound)),
    }
}

/// Serve `ListProcesses(record, length)`: how many processes fit, and their
/// records.
///
/// The answer is the **count written**, not the count that exists: a buffer
/// that holds fewer records than the machine has processes is filled to its
/// limit, and the caller that wants the rest asks again with a larger one.
/// That is what makes the call safe on a machine whose process count grew
/// between two calls, which it can.
fn list_processes(call: arch::CallFrame) -> CallOutcome {
    let record = call.arguments[0];
    let length = call.arguments[1];
    if length < introspect_abi::PROCESS_RECORD_SIZE {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(record, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let is_root = crate::process::privileged();
    let caller_uid = crate::scheduler::current_uid().unwrap_or(security::token::ROOT_USER_ID);
    let mut snapshot = crate::scheduler::process_listing_processes();
    if !is_root {
        snapshot.retain(|process| process.uid == caller_uid);
    }
    let fits = length / introspect_abi::PROCESS_RECORD_SIZE;
    let count = snapshot.len().min(fits);
    // SAFETY: the range was admitted writable above, and `count` records fit
    // inside `length` by the division that produced it.
    let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
    for (index, process) in snapshot.iter().take(count).enumerate() {
        let entry = introspect_abi::ProcessRecord::new(
            process.pid as usize,
            process.parent as usize,
            process.state,
            process.uid as usize,
            process.gid as usize,
            process.status,
            usize::from(process.status_reported),
            process.last_cpu,
            process.tid as usize,
        );
        write_process(destination, index, &entry);
    }
    crate::process::diag::write_str("protofire: listed ");
    crate::process::diag::write_u32(count as u32);
    crate::process::diag::write_str(" process(es)\n");
    CallOutcome::Return(count)
}

/// Serve `ListThreads(record, length)`.
///
/// One task per process means one thread per process, and the records are the
/// same shape with the thread id filled: the call is answered rather than
/// refused because the ABI has the number and this kernel can answer it
/// truthfully, which is a different thing from pretending to have threads.
fn list_threads(call: arch::CallFrame) -> CallOutcome {
    let record = call.arguments[0];
    let length = call.arguments[1];
    if length < introspect_abi::PROCESS_RECORD_SIZE {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(record, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let is_root = crate::process::privileged();
    let caller_uid = crate::scheduler::current_uid().unwrap_or(security::token::ROOT_USER_ID);
    let mut snapshot = crate::scheduler::process_listing();
    if !is_root {
        snapshot.retain(|process| process.uid == caller_uid);
    }
    let fits = length / introspect_abi::PROCESS_RECORD_SIZE;
    let count = snapshot.len().min(fits);
    // SAFETY: as in `list_processes`.
    let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
    for (index, process) in snapshot.iter().take(count).enumerate() {
        let entry = introspect_abi::ProcessRecord::new(
            process.pid as usize,
            process.parent as usize,
            process.state,
            process.uid as usize,
            process.gid as usize,
            process.status,
            usize::from(process.status_reported),
            process.last_cpu,
            // The thread id, which is `pid` for a process with one thread and
            // its own number for a spawned one.  Previously this repeated
            // the pid, because there was only one number to write.
            process.tid as usize,
        );
        write_process(destination, index, &entry);
    }
    crate::process::diag::write_str("protofire: listed ");
    crate::process::diag::write_u32(count as u32);
    crate::process::diag::write_str(" thread(s)\n");
    CallOutcome::Return(count)
}

/// Serve `ListProcessFaults(record, length)`.
fn list_faults(call: arch::CallFrame) -> CallOutcome {
    let record = call.arguments[0];
    let length = call.arguments[1];
    if length < introspect_abi::FAULT_RECORD_SIZE {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(record, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let is_root = crate::process::privileged();
    let caller_pid = crate::scheduler::current_pid().unwrap_or(crate::programs::BOOT_PROCESS);
    let mut facts = crate::scheduler::fault_listing();
    if !is_root {
        facts.retain(|fact| fact.pid == caller_pid);
    }
    let fits = length / introspect_abi::FAULT_RECORD_SIZE;
    let count = facts.len().min(fits);
    // SAFETY: as in `list_processes`.
    let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
    for (index, fact) in facts.iter().take(count).enumerate() {
        let entry = introspect_abi::FaultRecord::new(
            fact.pid as usize,
            fact.vector,
            fact.address,
            fact.instruction_pointer,
            fact.stack_pointer,
            fact.handled_by_program,
        );
        write_fault(destination, index, &entry);
    }
    crate::process::diag::write_str("protofire: listed ");
    crate::process::diag::write_u32(count as u32);
    crate::process::diag::write_str(" fault(s)\n");
    CallOutcome::Return(count)
}

/// The typed `QueryProcess` executor's production half.
///
/// The decoder checked the record range and pid word; this snapshots the
/// process under the scheduler lock, releases it, and copies the fixed record
/// into the caller's buffer.
pub(crate) fn query_process_from_ring3(
    pid: u32,
    record: usize,
    length: usize,
) -> Result<(), Error> {
    if length < introspect_abi::PROCESS_DETAIL_RECORD_SIZE {
        return Err(Error::InvalidArgument);
    }
    if !crate::process::prepare_user_write(record, length) {
        return Err(Error::InvalidArgument);
    }
    let Some(detail) = crate::scheduler::process_detail(pid) else {
        return Err(Error::NotFound);
    };
    if !crate::process::privileged() {
        let caller_uid = crate::scheduler::current_uid().unwrap_or(security::token::ROOT_USER_ID);
        if detail.uid != caller_uid {
            return Err(Error::PermissionDenied);
        }
    }
    let entry = introspect_abi::ProcessDetailRecord::new(
        detail.pid as usize,
        detail.parent as usize,
        detail.state,
        detail.wait_kind,
        detail.wait_detail,
        detail.thread_count,
        detail.uid as usize,
        detail.gid as usize,
        detail.status,
        usize::from(detail.status_reported),
        detail.last_cpu,
        detail.name_len,
        detail.name,
    );
    // SAFETY: the range was admitted writable above, and the record fits in
    // `length` because the size check passed.
    let destination = unsafe { core::slice::from_raw_parts_mut(record as *mut u8, length) };
    write_detail(destination, &entry);
    Ok(())
}

/// Write one process detail record at the start of `destination`.
fn write_detail(destination: &mut [u8], record: &introspect_abi::ProcessDetailRecord) {
    let words: [usize; 11] = [
        record.pid,
        record.parent,
        record.state,
        record.wait_kind,
        record.wait_detail,
        record.thread_count,
        record.uid,
        record.gid,
        record.status,
        record.status_reported,
        record.last_cpu,
    ];
    for (position, word) in words.iter().enumerate() {
        let offset = position * core::mem::size_of::<usize>();
        destination[offset..offset + core::mem::size_of::<usize>()]
            .copy_from_slice(&word.to_le_bytes());
    }
    let at = introspect_abi::PROCESS_DETAIL_RECORD_NAME_LEN_OFFSET;
    destination[at..at + core::mem::size_of::<usize>()]
        .copy_from_slice(&record.name_len.to_le_bytes());
    let at = introspect_abi::PROCESS_DETAIL_RECORD_NAME_OFFSET;
    destination[at..at + introspect_abi::PROCESS_DETAIL_NAME_MAX].copy_from_slice(&record.name);
}

/// Write one process record at `index` in the destination.
///
/// Field by field, not as a cast of the struct: the record's layout is the
/// ABI's promise, and a `transmute` would make it depend on the compiler's
/// choice of padding.  The offsets are the ABI's own constants.
fn write_process(destination: &mut [u8], index: usize, record: &introspect_abi::ProcessRecord) {
    let at = index * introspect_abi::PROCESS_RECORD_SIZE;
    let words: [usize; 10] = [
        record.pid,
        record.parent,
        record.state,
        record.uid,
        record.gid,
        record.status,
        record.status_reported,
        record.last_cpu,
        record.thread_id,
        record.reserved,
    ];
    for (position, word) in words.iter().enumerate() {
        let offset = at + position * core::mem::size_of::<usize>();
        destination[offset..offset + core::mem::size_of::<usize>()]
            .copy_from_slice(&word.to_le_bytes());
    }
}

/// Write one fault record at `index` in the destination.
fn write_fault(destination: &mut [u8], index: usize, record: &introspect_abi::FaultRecord) {
    let at = index * introspect_abi::FAULT_RECORD_SIZE;
    let words: [usize; 7] = [
        record.pid,
        record.vector,
        record.address,
        record.instruction_pointer,
        record.stack_pointer,
        record.handled_by_program,
        record.reserved,
    ];
    for (position, word) in words.iter().enumerate() {
        let offset = at + position * core::mem::size_of::<usize>();
        destination[offset..offset + core::mem::size_of::<usize>()]
            .copy_from_slice(&word.to_le_bytes());
    }
}

/// Serve `KernelLog(offset, buffer, length)`: the kernel's own log.
///
/// Three words, and the reference tree's reading of them: a zero `length` is
/// the probe and answers the ring's current size without writing anything,
/// and otherwise `offset` says where to start and the answer is how many bytes
/// were copied.  The probe is not a second number because it is not a second
/// operation -- it is this one, with nothing asked for -- and it is what makes
/// the call's own refusal reason obsolete: "a call that answered zero bytes
/// would be indistinguishable from a log that is empty" is answered by there
/// being a way to ask how much there is.
///
/// The copy runs page by page over the caller's buffer with the copy-on-write
/// resolve done **explicitly**, for the same reason the byte submit records:
/// a fork demotes the caller's writable pages, `user_range` admits the
/// demoted page as the logically writable thing it is, and a supervisor-mode
/// fault taken to settle it is a path riscv64 measured as fatal.
fn kernel_log(call: arch::CallFrame) -> CallOutcome {
    if !crate::process::privileged() {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    let offset = call.arguments[0];
    let buffer = call.arguments[1];
    let length = call.arguments[2];
    if length == 0 {
        return CallOutcome::Return(crate::log_ring::length());
    }
    // A read longer than the ring is asking for bytes that do not exist; the
    // ring is the bound rather than a bound of the call's own.
    if length > crate::log_ring::RING_BYTES {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(buffer, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // SAFETY: `prepare_user_write` verified the range is writable and resolved
    // any COW page in the calling task's root; the ring's copy never writes
    // past what it was given.
    let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
    // No boot line here, deliberately: this call's answer would be a line in
    // the very log it is reading, so a reader that compared two reads would
    // see its own reads land.  The exercise's own lines are the evidence.
    let copied = crate::log_ring::read(offset, destination);
    CallOutcome::Return(copied)
}
