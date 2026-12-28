//! abi/src/introspect.rs
//!
//! The wire records the introspection calls answer with: a process, a
//! thread, and a fault.
//!
//! ## Why these are fixed records and not text
//!
//! A listing call answers **many** records into one buffer, and a program
//! walks them.  A fixed header with the state encoded as a number is what lets
//! that walk be arithmetic rather than parsing, and what lets a caller that
//! was built against an older kernel still read the fields it knows.
//!
//! ## What a thread is here
//!
//! One process is one task in this kernel, so `ListThreads` answers the
//! process's single thread.  The call exists because the ABI has the number,
//! and answering it honestly means writing one record per process with the
//! thread id equal to the task's pid.  A build that grew threads would write
//! more records and change nothing else.
//!
//! ## What is not here
//!
//! There is no field for a process's command line, its open files or its
//! memory map.  Each is a state this kernel holds in a shape a fixed record
//! cannot carry, and a field that answered zero for all of them would be a
//! promise the record could not keep.

use core::mem::offset_of;

/// How many bits a process's CPU-affinity mask may name.
///
/// Bounded by the **error encoding** rather than by the machine: an affinity
/// mask is answered as a call's return word, and the ABI's error codes begin
/// fifteen words below `usize::MAX`.  A mask naming every bit would be read
/// back as `InvalidArgument` by every caller, which is what the first version
/// of the affinity exercise found.  Forty-eight leaves room below that floor
/// for any machine this kernel could start.
pub const AFFINITY_MASK_BITS: u32 = 48;

/// A process may be in one of these states, as a listing reports it.
pub const PROCESS_STATE_RUNNABLE: usize = 0;
/// Waiting for a deadline.
pub const PROCESS_STATE_SLEEPING: usize = 1;
/// Waiting for a wake that names an object, with no deadline.
pub const PROCESS_STATE_BLOCKED: usize = 2;
/// Waiting for a wake that names a word or an object's key.
pub const PROCESS_STATE_WAITING: usize = 3;
/// Exited, and never selected again.
pub const PROCESS_STATE_FINISHED: usize = 4;

/// Whether `state` is one this build defines.
pub const fn process_state_known(state: usize) -> bool {
    state <= PROCESS_STATE_FINISHED
}

/// Why a parked task is parked, as `QueryProcess` reports it.
pub const PROCESS_WAIT_NONE: usize = 0;
/// Asleep until a deadline; `wait_detail` is the deadline counter.
pub const PROCESS_WAIT_SLEEP: usize = 1;
/// Waiting for an anonymous child to end.
pub const PROCESS_WAIT_EXIT: usize = 2;
/// Waiting for the named process in `wait_detail`.
pub const PROCESS_WAIT_PROCESS: usize = 3;
/// Waiting for a signal or inside a suspend.
pub const PROCESS_WAIT_SIGNAL: usize = 4;
/// Waiting for the spawned thread in `wait_detail`.
pub const PROCESS_WAIT_THREAD: usize = 5;
/// Waiting on a wait key; `wait_detail` names the key's kind word.
pub const PROCESS_WAIT_OBJECT: usize = 6;

/// Whether `kind` is one of the wait reasons this build defines.
pub const fn process_wait_kind_known(kind: usize) -> bool {
    kind <= PROCESS_WAIT_OBJECT
}

/// One process, as `ListProcesses` and `ListThreads` answer it.
///
/// Ten words, which is what makes the walk arithmetic: a caller reads the
/// count the call answered, then indexes `record_size * n` into its buffer.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessRecord {
    /// The process id the kernel assigned.
    pub pid: usize,
    /// The process that started this one.
    pub parent: usize,
    /// One of the `PROCESS_STATE_*` constants.
    pub state: usize,
    /// The user this process runs as.
    pub uid: usize,
    /// Its primary group.
    pub gid: usize,
    /// The exit status, or zero while it runs.
    pub status: usize,
    /// Whether a wait has already consumed the status.
    pub status_reported: usize,
    /// The CPU slot it last ran on, or `usize::MAX` before its first run.
    pub last_cpu: usize,
    /// The thread id, which for this kernel is the process id.
    pub thread_id: usize,
    /// Reserved, and zero: a field a later record grows into without moving
    /// the ones before it.
    pub reserved: usize,
}

impl ProcessRecord {
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        pid: usize,
        parent: usize,
        state: usize,
        uid: usize,
        gid: usize,
        status: usize,
        status_reported: usize,
        last_cpu: usize,
        thread_id: usize,
    ) -> Self {
        Self {
            pid,
            parent,
            state,
            uid,
            gid,
            status,
            status_reported,
            last_cpu,
            thread_id,
            reserved: 0,
        }
    }
}

/// How many bytes one process record occupies.
pub const PROCESS_RECORD_SIZE: usize = core::mem::size_of::<ProcessRecord>();

/// The most bytes a `ProcessDetailRecord`'s name carries.
pub const PROCESS_DETAIL_NAME_MAX: usize = 16;

/// One process's detail, as `QueryProcess` answers it.
///
/// A separate record from [`ProcessRecord`] because the listing walk indexes
/// `PROCESS_RECORD_SIZE * n` and a longer record would break every caller
/// built against the ten-word shape.  The fields are words in order, then the
/// fixed name bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessDetailRecord {
    /// The process id the kernel assigned.
    pub pid: usize,
    /// The process that started this one.
    pub parent: usize,
    /// One of the `PROCESS_STATE_*` constants.
    pub state: usize,
    /// One of the `PROCESS_WAIT_*` constants.
    pub wait_kind: usize,
    /// The wait reason's pid, tid, deadline or key detail.
    pub wait_detail: usize,
    /// Non-finished tasks of this process, counting the main thread.
    pub thread_count: usize,
    /// The identity the process runs as.
    pub uid: usize,
    /// Its primary group.
    pub gid: usize,
    /// The exit status, or zero while it runs.
    pub status: usize,
    /// Whether a wait has consumed the status.
    pub status_reported: usize,
    /// The CPU slot it last ran on, or `usize::MAX`.
    pub last_cpu: usize,
    /// How many of `name`'s bytes are the process name.
    pub name_len: usize,
    /// The name bytes `Prctl` set, zero padded past `name_len`.
    pub name: [u8; PROCESS_DETAIL_NAME_MAX],
}

impl ProcessDetailRecord {
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        pid: usize,
        parent: usize,
        state: usize,
        wait_kind: usize,
        wait_detail: usize,
        thread_count: usize,
        uid: usize,
        gid: usize,
        status: usize,
        status_reported: usize,
        last_cpu: usize,
        name_len: usize,
        name: [u8; PROCESS_DETAIL_NAME_MAX],
    ) -> Self {
        Self {
            pid,
            parent,
            state,
            wait_kind,
            wait_detail,
            thread_count,
            uid,
            gid,
            status,
            status_reported,
            last_cpu,
            name_len,
            name,
        }
    }
}

/// How many bytes one process detail record occupies.
pub const PROCESS_DETAIL_RECORD_SIZE: usize = core::mem::size_of::<ProcessDetailRecord>();
/// The offset of `pid` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_PID_OFFSET: usize = offset_of!(ProcessDetailRecord, pid);
/// The offset of `parent` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_PARENT_OFFSET: usize = offset_of!(ProcessDetailRecord, parent);
/// The offset of `state` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_STATE_OFFSET: usize = offset_of!(ProcessDetailRecord, state);
/// The offset of `wait_kind` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_WAIT_KIND_OFFSET: usize =
    offset_of!(ProcessDetailRecord, wait_kind);
/// The offset of `wait_detail` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_WAIT_DETAIL_OFFSET: usize =
    offset_of!(ProcessDetailRecord, wait_detail);
/// The offset of `thread_count` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_THREAD_COUNT_OFFSET: usize =
    offset_of!(ProcessDetailRecord, thread_count);
/// The offset of `uid` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_UID_OFFSET: usize = offset_of!(ProcessDetailRecord, uid);
/// The offset of `gid` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_GID_OFFSET: usize = offset_of!(ProcessDetailRecord, gid);
/// The offset of `status` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_STATUS_OFFSET: usize = offset_of!(ProcessDetailRecord, status);
/// The offset of `status_reported` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_STATUS_REPORTED_OFFSET: usize =
    offset_of!(ProcessDetailRecord, status_reported);
/// The offset of `last_cpu` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_LAST_CPU_OFFSET: usize = offset_of!(ProcessDetailRecord, last_cpu);
/// The offset of `name_len` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_NAME_LEN_OFFSET: usize = offset_of!(ProcessDetailRecord, name_len);
/// The offset of `name` in a `ProcessDetailRecord`.
pub const PROCESS_DETAIL_RECORD_NAME_OFFSET: usize = offset_of!(ProcessDetailRecord, name);

/// One fault a process took and the kernel reported.
///
/// A fault is a fact about a moment, so this record is appended rather than
/// overwritten: a program that reads the listing twice and sees one more
/// record knows a process faulted between the two calls.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaultRecord {
    /// The process that faulted.
    pub pid: usize,
    /// The vector the machine named.
    pub vector: usize,
    /// The address the fault named.
    pub address: usize,
    /// The instruction pointer, as the frame held it.
    pub instruction_pointer: usize,
    /// The stack pointer, as the frame held it.
    pub stack_pointer: usize,
    /// Whether a program's own handler took it rather than the kernel.
    pub handled_by_program: usize,
    /// Reserved, and zero for the reason `ProcessRecord::reserved` gives.
    pub reserved: usize,
}

impl FaultRecord {
    #[allow(clippy::too_many_arguments)]
    pub const fn new(
        pid: usize,
        vector: usize,
        address: usize,
        instruction_pointer: usize,
        stack_pointer: usize,
        handled_by_program: bool,
    ) -> Self {
        Self {
            pid,
            vector,
            address,
            instruction_pointer,
            stack_pointer,
            handled_by_program: if handled_by_program { 1 } else { 0 },
            reserved: 0,
        }
    }
}

/// How many bytes one fault record occupies.
pub const FAULT_RECORD_SIZE: usize = core::mem::size_of::<FaultRecord>();

#[cfg(test)]
mod tests {
    use super::*;

    /// The states are the numbers a caller reads, and they are pinned.
    #[test]
    fn the_states_are_pinned() {
        assert_eq!(PROCESS_STATE_RUNNABLE, 0);
        assert_eq!(PROCESS_STATE_SLEEPING, 1);
        assert_eq!(PROCESS_STATE_BLOCKED, 2);
        assert_eq!(PROCESS_STATE_WAITING, 3);
        assert_eq!(PROCESS_STATE_FINISHED, 4);
        assert!(process_state_known(PROCESS_STATE_FINISHED));
        assert!(!process_state_known(5), "past the list");
    }

    /// A process record is ten words, and every field lands where the walk
    /// expects it.
    #[test]
    fn a_process_record_is_ten_words() {
        assert_eq!(PROCESS_RECORD_SIZE, 80);
        let record = ProcessRecord::new(7, 1, PROCESS_STATE_RUNNABLE, 0, 0, 0, 0, 2, 7);
        assert_eq!(record.pid, 7);
        assert_eq!(record.parent, 1);
        assert_eq!(record.thread_id, 7, "one task, one thread");
        assert_eq!(record.reserved, 0);
    }

    /// A fault record carries whether a program's handler took it, as a
    /// number a caller can branch on.
    #[test]
    fn a_fault_record_says_who_took_it() {
        assert_eq!(FAULT_RECORD_SIZE, 56);
        let kernel = FaultRecord::new(3, 14, 0x1000, 0x2000, 0x3000, false);
        assert_eq!(kernel.handled_by_program, 0);
        let program = FaultRecord::new(3, 14, 0x1000, 0x2000, 0x3000, true);
        assert_eq!(program.handled_by_program, 1);
        assert_eq!(program.address, 0x1000);
    }

    /// The wait reason numbers are pinned, and a detail record's layout is
    /// pinned field by field.
    #[test]
    fn a_detail_record_layout_and_wait_kinds_are_pinned() {
        assert_eq!(PROCESS_WAIT_NONE, 0);
        assert_eq!(PROCESS_WAIT_SLEEP, 1);
        assert_eq!(PROCESS_WAIT_EXIT, 2);
        assert_eq!(PROCESS_WAIT_PROCESS, 3);
        assert_eq!(PROCESS_WAIT_SIGNAL, 4);
        assert_eq!(PROCESS_WAIT_THREAD, 5);
        assert_eq!(PROCESS_WAIT_OBJECT, 6);
        assert!(process_wait_kind_known(PROCESS_WAIT_OBJECT));
        assert!(!process_wait_kind_known(7));
        assert_eq!(PROCESS_DETAIL_NAME_MAX, 16);
        assert_eq!(PROCESS_DETAIL_RECORD_SIZE, 112);
        assert_eq!(PROCESS_DETAIL_RECORD_PID_OFFSET, 0);
        assert_eq!(PROCESS_DETAIL_RECORD_PARENT_OFFSET, 8);
        assert_eq!(PROCESS_DETAIL_RECORD_STATE_OFFSET, 16);
        assert_eq!(PROCESS_DETAIL_RECORD_WAIT_KIND_OFFSET, 24);
        assert_eq!(PROCESS_DETAIL_RECORD_WAIT_DETAIL_OFFSET, 32);
        assert_eq!(PROCESS_DETAIL_RECORD_THREAD_COUNT_OFFSET, 40);
        assert_eq!(PROCESS_DETAIL_RECORD_UID_OFFSET, 48);
        assert_eq!(PROCESS_DETAIL_RECORD_GID_OFFSET, 56);
        assert_eq!(PROCESS_DETAIL_RECORD_STATUS_OFFSET, 64);
        assert_eq!(PROCESS_DETAIL_RECORD_STATUS_REPORTED_OFFSET, 72);
        assert_eq!(PROCESS_DETAIL_RECORD_LAST_CPU_OFFSET, 80);
        assert_eq!(PROCESS_DETAIL_RECORD_NAME_LEN_OFFSET, 88);
        assert_eq!(PROCESS_DETAIL_RECORD_NAME_OFFSET, 96);
        let mut name = [0u8; PROCESS_DETAIL_NAME_MAX];
        name[..4].copy_from_slice(b"name");
        let record = ProcessDetailRecord::new(
            7,
            1,
            PROCESS_STATE_BLOCKED,
            PROCESS_WAIT_PROCESS,
            11,
            2,
            0,
            0,
            0,
            0,
            2,
            4,
            name,
        );
        assert_eq!(record.pid, 7);
        assert_eq!(record.wait_kind, PROCESS_WAIT_PROCESS);
        assert_eq!(record.wait_detail, 11);
        assert_eq!(record.thread_count, 2);
        assert_eq!(record.name_len, 4);
        assert_eq!(&record.name[..4], b"name");
    }
}
