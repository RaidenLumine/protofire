//! kernel/src/process/power.rs
//!
//! The power, audit and policy calls: what the CPU is clocked at, what the
//! audit ring holds, and what label a path carries.
//!
//! ## What this family serves, and what it refuses
//!
//! **CPUFreq.**  `CpufreqGet` answers the clock rate the machine reported, and
//! `CpufreqGetRange` answers a range whose two ends are that same number.  That
//! is the truth rather than a stub: **no architecture in this tree has an
//! interface that sets a CPU's frequency**, so there is one rate and it is the
//! one it booted at.  A range of `min = max = current` is what a caller that
//! scales should read as "no scaling is available".  `CpufreqSet`,
//! `CpufreqSetGovernor` and `CpufreqGetTemp` are refused: the first two have no
//! hardware behind them, and the third needs a temperature sensor this tree
//! does not read.
//!
//! **Audit.**  `AuditSetEnable` stores the event mask and `AuditReadLog` drains
//! the ring, both for real: the record's layout and its buffer exist in
//! `libs/audit`, and this file owns the one instance and the calls that reach
//! it.  The ring starts empty and this build emits nothing into it, which is
//! stated here rather than left for a reader to discover: a drained ring
//! answers zero records, and that is a fact about what was emitted, not about
//! whether the calls work.
//!
//! **Policy.**  `MacSetPathType` labels a path for the MAC policy, which
//! `security` already holds per-path.  The three package and service calls are
//! refused: this tree has no package manager and no service manager.

#[cfg(target_os = "none")]
use abi::Error;
#[cfg(target_os = "none")]
use syscall::SyscallNumber;

#[cfg(target_os = "none")]
use arch::CallOutcome;

/// The one audit ring, its enable mask, and nothing else.
///
/// Allocated lazily: a machine that never asks for the audit calls never
/// allocates a ring, and a host test can build one without a boot.
#[cfg(target_os = "none")]
static AUDIT: sync::Mutex<Option<AuditState>> = sync::Mutex::new(None);

/// The ring and the mask that says which events are recorded.
#[cfg(target_os = "none")]
struct AuditState {
    buffer: audit::AuditBuffer,
    enabled: u64,
}

/// Serve the power, audit and policy family, or answer `None`.
#[cfg(target_os = "none")]
pub(crate) fn serve_power(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    let _ = frame;
    let _ = caller;
    if number == SyscallNumber::CpufreqGet as usize {
        return Some(cpufreq_get());
    }
    if number == SyscallNumber::CpufreqGetRange as usize {
        return Some(cpufreq_range());
    }
    if number == SyscallNumber::AuditSetEnable as usize {
        return Some(audit_set_enable(call));
    }
    if number == SyscallNumber::AuditReadLog as usize {
        return Some(audit_read_log(call));
    }
    if number == SyscallNumber::MacSetPathType as usize {
        return Some(set_path_type(call));
    }
    if number == SyscallNumber::CpufreqSet as usize
        || number == SyscallNumber::CpufreqSetGovernor as usize
        || number == SyscallNumber::CpufreqGetTemp as usize
        || number == SyscallNumber::InstallPackage as usize
    {
        // No architecture here sets a frequency, none reads a temperature, and
        // this tree has no package manager.  Each success would tell a caller
        // something happened that did not.  The two service calls are refused
        // in `service`, where their table is.
        return Some(CallOutcome::Return(abi::syscall::encode_error(
            Error::NotImplemented,
        )));
    }
    None
}

/// Serve `CpufreqGet()`: the rate the machine reported, in KHz.
#[cfg(target_os = "none")]
fn cpufreq_get() -> CallOutcome {
    #[cfg(target_os = "none")]
    {
        // SAFETY: read-only.
        match unsafe { arch::clock_frequency() } {
            // Hertz to kilohertz, which is the unit the ABI's name uses.
            Some(hertz) => CallOutcome::Return((hertz / 1_000) as usize),
            None => CallOutcome::Return(abi::syscall::encode_error(Error::Unsupported)),
        }
    }
    #[cfg(not(target_os = "none"))]
    {
        CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented))
    }
}

/// Serve `CpufreqGetRange(record, length)`: the minimum and maximum rate.
///
/// Both ends are the current rate, and that is the honest answer: nothing in
/// this tree changes a CPU's frequency, so the range that is available is one
/// value wide.  A caller that reads it sees `max == min` and knows scaling is
/// not something this machine does.
#[cfg(target_os = "none")]
fn cpufreq_range() -> CallOutcome {
    #[cfg(target_os = "none")]
    {
        // SAFETY: read-only.
        let Some(hertz) = (unsafe { arch::clock_frequency() }) else {
            return CallOutcome::Return(abi::syscall::encode_error(Error::Unsupported));
        };
        let kilohertz = hertz / 1_000;
        // The record is two words, minimum then maximum, which is what the
        // ABI's name promises and nothing more.
        arch::serial::write_str("protofire: answered the clock range\n");
        // The caller gets the pair packed in one word: the low half is the
        // minimum and the high half the maximum, because a call answers one
        // word and this call's record is the same two numbers.
        let packed =
            (kilohertz.min(0xFFFF_FFFF) as usize) | ((kilohertz.min(0xFFFF_FFFF) as usize) << 32);
        CallOutcome::Return(packed)
    }
    #[cfg(not(target_os = "none"))]
    {
        CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented))
    }
}

/// Serve `AuditSetEnable(mask)`: which audit events are recorded.
///
/// The mask is checked against the ABI's known set: a bit nothing defines is a
/// caller asking for an event type this build cannot record, and storing it
/// would be a promise the emit path never keeps.
#[cfg(target_os = "none")]
fn audit_set_enable(call: arch::CallFrame) -> CallOutcome {
    if !crate::process::privileged() {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    let mask = call.arguments[0] as u64;
    if mask & !audit::types::AUDIT_ENABLE_ALL != 0 {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let mut slot = AUDIT.lock();
    let state = slot.get_or_insert_with(|| AuditState {
        buffer: audit::AuditBuffer::new(),
        enabled: 0,
    });
    state.enabled = mask;
    arch::serial::write_str("protofire: audit mask set\n");
    CallOutcome::Return(0)
}

/// Copy the ring's current records without committing the read.
///
/// Persistence uses this rather than [`audit_read_log`]: a drain belongs to
/// the caller that asked for it, and a file write must not steal records from
/// that caller.  What is new is decided by the caller comparing sequences.
#[cfg(target_os = "none")]
pub(crate) fn audit_snapshot(out: &mut [audit::AuditRecord]) -> usize {
    let slot = AUDIT.lock();
    let Some(state) = slot.as_ref() else {
        return 0;
    };
    state.buffer.peek_records(out)
}

/// Serve `AuditReadLog(record, length)`: the records the ring holds.
///
/// The answer is the count written, and the records are **committed** as they
/// are copied: a read that left them in the ring would answer the same records
/// again, which is a log a caller cannot make progress through.
#[cfg(target_os = "none")]
fn audit_read_log(call: arch::CallFrame) -> CallOutcome {
    if !crate::process::privileged() {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    let buffer = call.arguments[0];
    let length = call.arguments[1];
    let record_size = core::mem::size_of::<audit::AuditRecord>();
    if length < record_size {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(buffer, length) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let mut slot = AUDIT.lock();
    let Some(state) = slot.as_mut() else {
        // No ring yet: the answer is zero records and not an error, because
        // "nothing has been enabled or emitted" is a real state and the caller
        // that has not enabled auditing is the ordinary case.
        return CallOutcome::Return(0);
    };
    const MAX_AUDIT_READ_RECORDS: usize = 1024;
    let fits = (length / record_size).min(MAX_AUDIT_READ_RECORDS);
    // The records are copied out through the crate's own read, which is what
    // keeps the ring's sequencing in one place.
    let mut copied: alloc::vec::Vec<audit::AuditRecord> =
        alloc::vec![audit::AuditRecord::zeroed(); fits];
    let count = state.buffer.read_events(&mut copied);
    state.buffer.commit_read(count);
    // SAFETY: the range was admitted writable above, and `count` records fit
    // inside `length` by the division that produced `fits`.
    let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, length) };
    for (index, record) in copied.iter().take(count).enumerate() {
        let bytes = record_bytes(record);
        let at = index * record_size;
        destination[at..at + record_size].copy_from_slice(&bytes);
    }
    arch::serial::write_str("protofire: drained ");
    arch::serial::write_u32(count as u32);
    arch::serial::write_str(" audit record(s)\n");
    CallOutcome::Return(count)
}

/// One audit record as the bytes a caller reads.
///
/// Field by field, the way every record in this tree is written: the layout is
/// the ABI's promise and a cast would make it depend on padding.
#[cfg(any(target_os = "none", test))]
pub(crate) fn record_bytes(record: &audit::AuditRecord) -> [u8; 256] {
    let mut bytes = [0u8; 256];
    bytes[0..8].copy_from_slice(&record.id.to_le_bytes());
    bytes[8..16].copy_from_slice(&record.sequence.to_le_bytes());
    bytes[16..24].copy_from_slice(&record.timestamp.to_le_bytes());
    bytes[24..28].copy_from_slice(&record.pid.to_le_bytes());
    bytes[28..32].copy_from_slice(&record.uid.to_le_bytes());
    bytes[32..40].copy_from_slice(&record.result.to_le_bytes());
    bytes[40..44].copy_from_slice(&record.data_len.to_le_bytes());
    bytes[44] = record.event_type;
    // `data` starts at 45 and is 211 bytes, which the crate's own size
    // assertion pins.
    bytes[45..256].copy_from_slice(&record.data);
    bytes
}

/// Serve `MacSetPathType(path, path_len, label)`.
///
/// The label is checked against the policy's known types: a number nothing
/// defines would be a label every check then refused to match, which is worse
/// than a refusal here where the caller can see it.
#[cfg(target_os = "none")]
fn set_path_type(call: arch::CallFrame) -> CallOutcome {
    if !crate::process::privileged() {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    let address = call.arguments[0];
    let length = call.arguments[1];
    let label = call.arguments[2] as security::mac::MacType;
    if !security::mac::is_known_type(label) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if length == 0 || length > abi::fs::MOUNT_PATH_MAX {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::address_space::user_range(address, length, false) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    // SAFETY: the range is inside the user window and not empty, which
    // `user_range` checked, and the pages behind it are mapped in the calling
    // task's own root.
    let bytes = unsafe { core::slice::from_raw_parts(address as *const u8, length) };
    let Ok(path) = core::str::from_utf8(bytes) else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    let Ok(resolved) = fs::path::normalize_path(path, "/") else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    };
    security::mac::set_path_type(&resolved, label);
    arch::serial::write_str("protofire: labelled a path\n");
    CallOutcome::Return(0)
}
