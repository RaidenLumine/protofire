//! user_abi/src/lib.rs
//!
//! The wrappers a program of this kernel is written against: the numbering,
//! the one call gate per machine, and the typed-on-nothing helpers above them.
//!
//! ## Why this crate exists
//!
//! `docs/fmts/syscall-abi.md` §8 records the convention and the reason: a
//! program carries no kernel crate, so without a crate both sides compile
//! against, every program spells the gate itself, and two programs that each
//! spell it are two places for one fact to drift.  This is that crate.
//!
//! ## Where the numbering lives
//!
//! In `abi`, beside the records and the flags it names with it.  The numbers
//! are the one thing of this tree both sides of the privilege boundary name,
//! and this tree's `abi` carries nothing of the kernel that a program would
//! inherit by naming it, so every constant here is derived from abi's own
//! value, and a number that moves in `abi` breaks this crate's build instead
//! of drifting until a host test notices.  (The literal copy this crate used
//! to carry, and its justification, "a program compiles against the
//! numbering, not against the kernel's `abi` crate", were the previous
//! tree's, where `abi` did carry the kernel.)  The call-site names stay this
//! crate's: a program writes `SYS_OPEN`, and the enum keeps the wire's own
//! spelling.
//!
//! ## The shape
//!
//! One gate per machine, six argument words in, one answer out, plus the
//! `exit` that does not return: two pieces of assembly each, and every
//! operation above them is a machine-independent wrapper that names the
//! number and packs the slots.  A new architecture teaches this crate two
//! calls, not one per operation.
//!
//! The wrappers answer the **raw status word**.  The ABI encodes an error as
//! a word with its high bit set, which makes `is_error` the one test a
//! program needs; `insist` is the fail-fast form, for a program whose next
//! step is meaningless after a refused one.

#![cfg_attr(target_os = "none", no_std)]

mod records;
pub use records::*;

#[cfg(target_os = "none")]
use core::arch::asm;

// The numbering, taken from `abi`: each constant here is the call-site
// spelling of one of the ABI's own values.

use abi::SyscallNumber;

/// `Open`, and the rest of the file interface.
pub const SYS_OPEN: usize = SyscallNumber::Open as usize;
/// `Exit`.
pub const SYS_EXIT: usize = SyscallNumber::Exit as usize;
/// `WriteDebug`, a program's own bytes into the kernel's log.
pub const SYS_WRITE_DEBUG: usize = SyscallNumber::WriteDebug as usize;
/// `WriteConsole`, a program's bytes to the terminal as they are given.
pub const SYS_WRITE_CONSOLE: usize = SyscallNumber::WriteConsole as usize;
/// `SetDiagnosticQuiet`, whether the kernel's per-call lines are printed.
pub const SYS_SET_DIAGNOSTIC_QUIET: usize = SyscallNumber::SetDiagnosticQuiet as usize;
/// `FileTimestamps`, the three epoch-second times of a path.
pub const SYS_FILE_TIMESTAMPS: usize = SyscallNumber::FileTimestamps as usize;
/// `ListBlockDevices`, one disk the boot found.
pub const SYS_LIST_BLOCK_DEVICES: usize = SyscallNumber::ListBlockDevices as usize;
/// `Sync`, every mounted filesystem flushed.
pub const SYS_SYNC: usize = SyscallNumber::Sync as usize;
/// `ReadConsole`, one line of input, which this machine cannot yet supply.
pub const SYS_READ_CONSOLE: usize = SyscallNumber::ReadConsole as usize;
/// `ReadSerial`, the characters the terminal sent down the serial line.
pub const SYS_READ_SERIAL: usize = SyscallNumber::ReadSerial as usize;
/// `Read`, from a descriptor.
pub const SYS_READ: usize = SyscallNumber::Read as usize;
/// `Write`, to a file or a pipe.
pub const SYS_WRITE: usize = SyscallNumber::Write as usize;
/// `Close`.
pub const SYS_CLOSE: usize = SyscallNumber::Close as usize;
/// `Dup`, a duplicate on the lowest free descriptor.
pub const SYS_DUP: usize = SyscallNumber::Dup as usize;
/// `Dup2`, a duplicate on a descriptor the caller names.
pub const SYS_DUP2: usize = SyscallNumber::Dup2 as usize;
/// `Fcntl`, the descriptor control call.
pub const SYS_FCNTL: usize = SyscallNumber::Fcntl as usize;
/// The packed xattr record's size and the offsets a caller walks it with.
///
/// A program parses what the kernel wrote, so these come from `abi` rather
/// than being restated: a drift between the two would be a list whose second
/// record is read from inside the first one's value.
pub const XATTR_ENTRY_RECORD_SIZE: usize = abi::fs::XATTR_ENTRY_RECORD_SIZE;
/// Where a packed record's name length sits.
pub const XATTR_ENTRY_RECORD_NAME_LEN_OFFSET: usize = abi::fs::XATTR_ENTRY_RECORD_NAME_LEN_OFFSET;
/// Where a packed record's name starts, from the record's own first byte.
pub const XATTR_ENTRY_RECORD_NAME_OFFSET_OFFSET: usize =
    abi::fs::XATTR_ENTRY_RECORD_NAME_OFFSET_OFFSET;
/// The three access bits an `AccessQuery` requirement is made of.
pub const ACCESS_READ_BIT: u16 = abi::fs::ACCESS_READ_BIT;
/// The write bit.
pub const ACCESS_WRITE_BIT: u16 = abi::fs::ACCESS_WRITE_BIT;
/// The execute bit.
pub const ACCESS_EXECUTE_BIT: u16 = abi::fs::ACCESS_EXECUTE_BIT;
/// The flag word's "the requirement is met" bit.
pub const ACCESS_QUERY_FLAG_ALLOWED: u32 = abi::fs::ACCESS_QUERY_FLAG_ALLOWED;

/// The access record's size and the offsets a caller reads it with.
pub const ACCESS_QUERY_RECORD_SIZE: usize = abi::fs::ACCESS_QUERY_RECORD_SIZE;
/// Where the granted bits sit.
pub const ACCESS_QUERY_RECORD_GRANTED_MODE_BITS_OFFSET: usize =
    abi::fs::ACCESS_QUERY_RECORD_GRANTED_MODE_BITS_OFFSET;
/// Where the flag word sits.
pub const ACCESS_QUERY_RECORD_FLAGS_OFFSET: usize = abi::fs::ACCESS_QUERY_RECORD_FLAGS_OFFSET;

/// The ownership record's size and the offsets a caller reads it with.
pub const PERMISSION_METADATA_RECORD_SIZE: usize = abi::fs::PERMISSION_METADATA_RECORD_SIZE;
/// Where the owner's uid sits.
pub const PERMISSION_METADATA_RECORD_OWNER_UID_OFFSET: usize =
    abi::fs::PERMISSION_METADATA_RECORD_OWNER_UID_OFFSET;
/// Where the owner's gid sits.
pub const PERMISSION_METADATA_RECORD_OWNER_GID_OFFSET: usize =
    abi::fs::PERMISSION_METADATA_RECORD_OWNER_GID_OFFSET;
/// Where the mode sits.
pub const PERMISSION_METADATA_RECORD_MODE_OFFSET: usize =
    abi::fs::PERMISSION_METADATA_RECORD_MODE_OFFSET;

/// The timestamp record's size and the offsets a caller reads it with.
pub const FILE_TIMESTAMPS_RECORD_SIZE: usize = abi::fs::FILE_TIMESTAMPS_RECORD_SIZE;
/// Where the creation time sits.
pub const FILE_TIMESTAMPS_RECORD_CREATED_OFFSET: usize =
    abi::fs::FILE_TIMESTAMPS_RECORD_CREATED_OFFSET;
/// Where the modification time sits.
pub const FILE_TIMESTAMPS_RECORD_MODIFIED_OFFSET: usize =
    abi::fs::FILE_TIMESTAMPS_RECORD_MODIFIED_OFFSET;
/// Where the access time sits.
pub const FILE_TIMESTAMPS_RECORD_ACCESSED_OFFSET: usize =
    abi::fs::FILE_TIMESTAMPS_RECORD_ACCESSED_OFFSET;

/// Where a packed record's value starts, from the record's own first byte.
pub const XATTR_ENTRY_RECORD_VALUE_OFFSET_OFFSET: usize =
    abi::fs::XATTR_ENTRY_RECORD_VALUE_OFFSET_OFFSET;
/// How long a packed record's value is.
pub const XATTR_ENTRY_RECORD_VALUE_LEN_OFFSET: usize = abi::fs::XATTR_ENTRY_RECORD_VALUE_LEN_OFFSET;

/// `SetXattr`, attach an extended attribute.
pub const SYS_SET_XATTR: usize = SyscallNumber::SetXattr as usize;
/// `GetXattr`, read one extended attribute's value.
pub const SYS_GET_XATTR: usize = SyscallNumber::GetXattr as usize;
/// `ListXattr`, the packed list of a path's attributes.
pub const SYS_LIST_XATTR: usize = SyscallNumber::ListXattr as usize;
/// `RemoveXattr`, remove one extended attribute.
pub const SYS_REMOVE_XATTR: usize = SyscallNumber::RemoveXattr as usize;
/// `AccessQuery`, whether the caller may do something with a path.
pub const SYS_ACCESS_QUERY: usize = SyscallNumber::AccessQuery as usize;
/// `AccessQueryAt`, the same question anchored at a descriptor.
pub const SYS_ACCESS_QUERY_AT: usize = SyscallNumber::AccessQueryAt as usize;
/// `AccessQueryFd`, the same question about a descriptor's file.
pub const SYS_ACCESS_QUERY_FD: usize = SyscallNumber::AccessQueryFd as usize;
/// `PermissionMetadata`, who owns a path and what its mode is.
pub const SYS_PERMISSION_METADATA: usize = SyscallNumber::PermissionMetadata as usize;
/// `PermissionMetadataAt`, the same read anchored at a descriptor.
pub const SYS_PERMISSION_METADATA_AT: usize = SyscallNumber::PermissionMetadataAt as usize;
/// `PermissionMetadataFd`, the same read about a descriptor's file.
pub const SYS_PERMISSION_METADATA_FD: usize = SyscallNumber::PermissionMetadataFd as usize;
/// `SetFdFlags`, the per-descriptor flags.
pub const SYS_SET_FD_FLAGS: usize = SyscallNumber::SetFdFlags as usize;
/// `Poll`, the readiness question over an array of descriptors.
pub const SYS_POLL: usize = SyscallNumber::Poll as usize;

/// The poll record, re-exported from the ABI it is the wire format of.
pub use abi::fs::PollFd;
/// There is data to read.
pub const POLL_IN: u16 = abi::fs::POLL_IN;
/// Writing will not block.
pub const POLL_OUT: u16 = abi::fs::POLL_OUT;
/// The poll record's size.
pub const POLL_FD_SIZE: usize = abi::fs::POLL_FD_SIZE;
/// `FD_CLOEXEC`, the one per-descriptor flag this build defines.
pub const FD_CLOEXEC: usize = abi::fs::FD_CLOEXEC;
/// `SetLength`, a descriptor's new length.
pub const SYS_SET_LENGTH: usize = SyscallNumber::SetLength as usize;
/// `Seek`, a descriptor's new position.
pub const SYS_SEEK: usize = SyscallNumber::Seek as usize;
/// `Fsync`, the data and its metadata.
pub const SYS_FSYNC: usize = SyscallNumber::Fsync as usize;
/// `Fdatasync`, the data alone.
pub const SYS_FDATASYNC: usize = SyscallNumber::Fdatasync as usize;
/// `Fallocate`, the one mode this build defines being a punch.
pub const SYS_FALLOCATE: usize = SyscallNumber::Fallocate as usize;
/// `GetFileFlags`, the per-file data-reduction flags.
pub const SYS_GET_FILE_FLAGS: usize = SyscallNumber::GetFileFlags as usize;
/// `SetFileFlags`, the same flags, as two masks.
pub const SYS_SET_FILE_FLAGS: usize = SyscallNumber::SetFileFlags as usize;
/// `Stat`, by path.
pub const SYS_STAT: usize = SyscallNumber::Stat as usize;
/// `ReadDir`, by path and index.
pub const SYS_READ_DIR: usize = SyscallNumber::ReadDir as usize;
/// `StatFd`, by descriptor.
pub const SYS_STAT_FD: usize = SyscallNumber::StatFd as usize;
/// `ReadDirFd`, by descriptor and index.
pub const SYS_READ_DIR_FD: usize = SyscallNumber::ReadDirFd as usize;
/// `OpenAt`, relative to a descriptor.
pub const SYS_OPEN_AT: usize = SyscallNumber::OpenAt as usize;
/// `StatAt`, relative to a descriptor.
pub const SYS_STAT_AT: usize = SyscallNumber::StatAt as usize;
/// `RenameAt`, each side anchored at its own descriptor.
pub const SYS_RENAME_AT: usize = SyscallNumber::RenameAt as usize;
/// `CreateDirAt`, relative to a descriptor.
pub const SYS_CREATE_DIR_AT: usize = SyscallNumber::CreateDirAt as usize;
/// `RemovePathAt`, relative to a descriptor.
pub const SYS_REMOVE_PATH_AT: usize = SyscallNumber::RemovePathAt as usize;
/// `SendSignal`, a signal to one process.
pub const SYS_SEND_SIGNAL: usize = SyscallNumber::SendSignal as usize;
/// `WaitSignal`, one pending signal's record.
pub const SYS_WAIT_SIGNAL: usize = SyscallNumber::WaitSignal as usize;
/// `SpawnProcess`, a new process running the program at a path.
pub const SYS_SPAWN_PROCESS: usize = SyscallNumber::SpawnProcess as usize;
/// `Fork`, a copy of the calling process, answered differently on each side.
pub const SYS_FORK: usize = SyscallNumber::Fork as usize;
/// `ConnectTcp`, a stream to an address and a port.
pub const SYS_CONNECT_TCP: usize = SyscallNumber::ConnectTcp as usize;
/// `ListenTcp`, a listening port an accept is called on.
pub const SYS_LISTEN_TCP: usize = SyscallNumber::ListenTcp as usize;
/// `AcceptTcp`, one stream from a listener's pending list.
pub const SYS_ACCEPT_TCP: usize = SyscallNumber::AcceptTcp as usize;
/// `GetPpid`, the caller's parent.
pub const SYS_GETPPID: usize = SyscallNumber::GetPpid as usize;
pub use abi::epoll::EPOLL_CTL_ADD;
pub use abi::epoll::EPOLL_CTL_DEL;
pub use abi::epoll::EPOLL_ERR;
pub use abi::epoll::EPOLL_EVENT_BYTES;
pub use abi::epoll::EPOLL_EVENT_DATA_OFFSET;
pub use abi::epoll::EPOLL_EVENT_EVENTS_OFFSET;
pub use abi::epoll::EPOLL_IN;
pub use abi::epoll::EPOLL_OUT;
pub use abi::fs::MOUNT_DEVICE_MAX;
pub use abi::fs::MOUNT_FS_NAME_MAX;
pub use abi::fs::MOUNT_PATH_MAX;
/// `SIGUSR1`, the signal a program may use for anything of its own.
pub use abi::fs::MountInfoRecord;
pub use abi::fs::SECURITY_DESCRIPTOR_UPDATE_KNOWN_FLAGS;
pub use abi::fs::SECURITY_DESCRIPTOR_UPDATE_MODE;
pub use abi::fs::SECURITY_DESCRIPTOR_UPDATE_OWNER_GID;
pub use abi::fs::SECURITY_DESCRIPTOR_UPDATE_OWNER_UID;
pub use abi::identity::USER_HOME_MAX;
pub use abi::identity::USER_NAME_MAX;
pub use abi::identity::USER_PASSWORD_MAX;
pub use abi::introspect::AFFINITY_MASK_BITS;
pub use abi::introspect::FAULT_RECORD_SIZE;
pub use abi::introspect::FaultRecord;
pub use abi::introspect::PROCESS_DETAIL_NAME_MAX;
pub use abi::introspect::PROCESS_DETAIL_RECORD_GID_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_LAST_CPU_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_NAME_LEN_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_NAME_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_PARENT_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_PID_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_SIZE;
pub use abi::introspect::PROCESS_DETAIL_RECORD_STATE_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_STATUS_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_STATUS_REPORTED_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_THREAD_COUNT_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_UID_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_WAIT_DETAIL_OFFSET;
pub use abi::introspect::PROCESS_DETAIL_RECORD_WAIT_KIND_OFFSET;
pub use abi::introspect::PROCESS_RECORD_SIZE;
pub use abi::introspect::PROCESS_STATE_BLOCKED;
pub use abi::introspect::PROCESS_STATE_FINISHED;
pub use abi::introspect::PROCESS_STATE_RUNNABLE;
pub use abi::introspect::PROCESS_STATE_SLEEPING;
pub use abi::introspect::PROCESS_STATE_WAITING;
pub use abi::introspect::PROCESS_WAIT_EXIT;
pub use abi::introspect::PROCESS_WAIT_NONE;
pub use abi::introspect::PROCESS_WAIT_OBJECT;
pub use abi::introspect::PROCESS_WAIT_PROCESS;
pub use abi::introspect::PROCESS_WAIT_SIGNAL;
pub use abi::introspect::PROCESS_WAIT_SLEEP;
pub use abi::introspect::PROCESS_WAIT_THREAD;
pub use abi::introspect::ProcessRecord;
pub use abi::process::PROCESS_TERMINATED_STATUS;
pub use abi::process::SIGKILL;
pub use abi::process::SIGUSR1;
pub use abi::process::SIGUSR2;
/// `SetSignalMask`, the caller's block set.
pub const SYS_SET_SIGNAL_MASK: usize = SyscallNumber::SetSignalMask as usize;
/// `SigSuspend`, a ring run under a mask until an unblocked signal answers.
pub const SYS_SIGSUSPEND: usize = SyscallNumber::SigSuspend as usize;
/// `SetSignalHandler`, the program's own code for one signal.
pub const SYS_SET_SIGNAL_HANDLER: usize = SyscallNumber::SetSignalHandler as usize;
/// `SigReturn`, the resume a delivered signal's handler exits through.
pub const SYS_SIGRETURN: usize = SyscallNumber::SigReturn as usize;
/// `WaitProcess`, any child's exit status.
pub const SYS_WAIT_PROCESS: usize = SyscallNumber::WaitProcess as usize;
/// `WaitProcessOf`, one named process's exit status.
pub const SYS_WAIT_PROCESS_OF: usize = SyscallNumber::WaitProcessOf as usize;
/// `WaitThread`, one spawned thread's exit status.
pub const SYS_WAIT_THREAD: usize = SyscallNumber::WaitThread as usize;
/// `QueryProcess`, one process's detail record.
pub const SYS_QUERY_PROCESS: usize = SyscallNumber::QueryProcess as usize;
/// `SetUid`, lower the calling process's user id.
pub const SYS_SET_UID: usize = SyscallNumber::SetUid as usize;
/// `SetGid`, lower the calling process's primary group.
pub const SYS_SET_GID: usize = SyscallNumber::SetGid as usize;
/// `ExecProcess`, this process's image replaced.
pub const SYS_EXEC_PROCESS: usize = SyscallNumber::ExecProcess as usize;
/// `Mmap`, anonymous private memory.
pub const SYS_MMAP: usize = SyscallNumber::Mmap as usize;
/// `Munmap`, a range of pages taken away.
pub const SYS_MUNMAP: usize = SyscallNumber::Munmap as usize;
/// `Brk`, the program's break.
pub const SYS_BRK: usize = SyscallNumber::Brk as usize;
/// `ShmGet`, a shared region named by a key, or made if the caller asked.
pub const SYS_SHM_GET: usize = SyscallNumber::ShmGet as usize;
/// `ShmAt`, one region mapped into the calling process.
pub const SYS_SHM_AT: usize = SyscallNumber::ShmAt as usize;
/// `ShmDt`, one attach of a region taken away.
pub const SYS_SHM_DT: usize = SyscallNumber::ShmDt as usize;
/// `ShmCtl`, a region marked for destruction or described.
pub const SYS_SHM_CTL: usize = SyscallNumber::ShmCtl as usize;
/// `Futex`, a keyed wait and the wake that names it.
pub const SYS_FUTEX: usize = SyscallNumber::Futex as usize;
/// `Sleep`, the calling task parked until a deadline.
pub const SYS_SLEEP: usize = SyscallNumber::Sleep as usize;
/// `Pipe`, one pipe made, the read end answered and the write end behind it.
pub const SYS_PIPE: usize = SyscallNumber::Pipe as usize;
/// `EventFd`, an event counter named by a descriptor.
pub const SYS_EVENT_FD: usize = SyscallNumber::EventFd as usize;
/// `SignalFd`, a descriptor that reads a process's signals.
pub const SYS_SIGNAL_FD: usize = SyscallNumber::SignalFd as usize;
/// `TimerFd`, a timer named by a descriptor.
pub const SYS_TIMER_FD: usize = SyscallNumber::TimerFd as usize;
/// `TimerCreate`, a timer that is not armed.
pub const SYS_TIMER_CREATE: usize = SyscallNumber::TimerCreate as usize;
/// `TimerSetTime`, a timer armed or disarmed.
pub const SYS_TIMER_SETTIME: usize = SyscallNumber::TimerSetTime as usize;
/// `TimerGetTime`, the time a timer has left.
pub const SYS_TIMER_GETTIME: usize = SyscallNumber::TimerGetTime as usize;
/// `TimerDelete`, a timer ended.
pub const SYS_TIMER_DELETE: usize = SyscallNumber::TimerDelete as usize;
/// `EpollCreate`, an epoll instance.
pub const SYS_EPOLL_CREATE: usize = SyscallNumber::EpollCreate as usize;
/// `EpollCtl`, an instance's interest list changed.
pub const SYS_EPOLL_CTL: usize = SyscallNumber::EpollCtl as usize;
/// `EpollWait`, the descriptors an instance finds ready.
pub const SYS_EPOLL_WAIT: usize = SyscallNumber::EpollWait as usize;
/// `IoUringSetup`, a submission ring this build does not have.
pub const SYS_IO_URING_SETUP: usize = SyscallNumber::IoUringSetup as usize;
/// `IoUringEnter`, submission and reaping this build does not have.
pub const SYS_IO_URING_ENTER: usize = SyscallNumber::IoUringEnter as usize;
/// `GpuDeviceInfo`, the display's size and state.
pub const SYS_GPU_DEVICE_INFO: usize = SyscallNumber::GpuDeviceInfo as usize;
/// `GpuSetScanout`, the display put back on the device.
pub const SYS_GPU_SET_SCANOUT: usize = SyscallNumber::GpuSetScanout as usize;
/// `GpuCtxCreate`, a 3D context this build does not have.
pub const SYS_GPU_CTX_CREATE: usize = SyscallNumber::GpuCtxCreate as usize;
/// `CpufreqGet`, the CPU's rate in KHz.
pub const SYS_CPUFREQ_GET: usize = SyscallNumber::CpufreqGet as usize;
/// `CpufreqSet`, a rate this build cannot set.
pub const SYS_CPUFREQ_SET: usize = SyscallNumber::CpufreqSet as usize;
/// `CpufreqGetRange`, the rate range.
pub const SYS_CPUFREQ_GET_RANGE: usize = SyscallNumber::CpufreqGetRange as usize;
/// `AuditSetEnable`, which audit events are recorded.
pub const SYS_AUDIT_SET_ENABLE: usize = SyscallNumber::AuditSetEnable as usize;
/// Every audit event type this build defines.
///
/// Seven bits, one per type the record's `event_type` byte names.  A caller
/// that sets a bit above them is refused, which is what makes this the set a
/// program can ask for rather than a word the kernel stores and never reads.
pub const AUDIT_ENABLE_ALL: usize = 0x7F;
/// `AuditReadLog`, the records the ring holds.
pub const SYS_AUDIT_READ_LOG: usize = SyscallNumber::AuditReadLog as usize;
/// `MacSetPathType`, a path's MAC label.
pub const SYS_MAC_SET_PATH_TYPE: usize = SyscallNumber::MacSetPathType as usize;
/// `ArgCount`, the program's argument count.
pub const SYS_ARG_COUNT: usize = SyscallNumber::ArgCount as usize;
/// The argument string a program was started with.
pub const SYS_ARG_VALUE: usize = SyscallNumber::ArgValue as usize;
/// `EnvCount`, the program's environment count.
pub const SYS_ENV_COUNT: usize = SyscallNumber::EnvCount as usize;
/// The environment string a program was started with.
pub const SYS_ENV_VALUE: usize = SyscallNumber::EnvValue as usize;
/// `ServiceOpen`, a handle to the service a name names.
pub const SYS_SERVICE_OPEN: usize = SyscallNumber::ServiceOpen as usize;
/// `ServiceSubmit`, one request through a service handle.
pub const SYS_SERVICE_SUBMIT: usize = SyscallNumber::ServiceSubmit as usize;
/// `SendHandle`, move a handle to another process.
pub const SYS_SEND_HANDLE: usize = SyscallNumber::SendHandle as usize;
/// `ReceiveHandle`, take the oldest handle the mailbox holds.
pub const SYS_RECEIVE_HANDLE: usize = SyscallNumber::ReceiveHandle as usize;
/// `ServiceSubmitBytes`, one read of a device through a service handle.
pub const SYS_SERVICE_SUBMIT_BYTES: usize = SyscallNumber::ServiceSubmitBytes as usize;
/// `HANDLE_RIGHT_READ`, the right a handle needs to read what it names.
pub const HANDLE_RIGHT_READ: u32 = 1;
/// `HANDLE_RIGHT_WRITE`, the right a handle needs to write it.
pub const HANDLE_RIGHT_WRITE: u32 = 2;

/// The byte submit's read direction.
pub const SERVICE_READ: usize = 0;
/// The byte submit's write direction, refused by this build.
pub const SERVICE_WRITE: usize = 1;
/// `CurrentDir`, where a relative path resolves.
pub const SYS_CURRENT_DIR: usize = SyscallNumber::CurrentDir as usize;
/// `SetCurrentDir`, change where a relative path resolves.
pub const SYS_SET_CURRENT_DIR: usize = SyscallNumber::SetCurrentDir as usize;
/// `ImagePath`, the path this process was started from.
pub const SYS_IMAGE_PATH: usize = SyscallNumber::ImagePath as usize;
/// `Yield`, give the CPU up.
pub const SYS_YIELD: usize = SyscallNumber::Yield as usize;
/// `ListMounts`, the namespace as records.
pub const SYS_LIST_MOUNTS: usize = SyscallNumber::ListMounts as usize;
/// `Mount`, a filesystem mounted at a path.
pub const SYS_MOUNT: usize = SyscallNumber::Mount as usize;
/// `Umount`, a mount taken away.
pub const SYS_UMOUNT: usize = SyscallNumber::Umount as usize;
/// `Prctl`, the process-control options this build serves.
pub const SYS_PRCTL: usize = SyscallNumber::Prctl as usize;
/// Set the calling process's name.
pub const PR_SET_NAME: usize = 15;
/// Copy the calling process's name back.
pub const PR_GET_NAME: usize = 16;
/// `SchedSetAffinity`, the CPUs a process may run on.
pub const SYS_SCHED_SET_AFFINITY: usize = SyscallNumber::SchedSetAffinity as usize;
/// `SchedGetAffinity`, the mask a process is pinned to.
pub const SYS_SCHED_GET_AFFINITY: usize = SyscallNumber::SchedGetAffinity as usize;
/// `GetPid`, the running process's id.
pub const SYS_GET_PID: usize = SyscallNumber::GetPid as usize;
/// `ListProcesses`, the machine's processes as records.
pub const SYS_LIST_PROCESSES: usize = SyscallNumber::ListProcesses as usize;
/// `ThreadSpawn`, a second thread in the caller's process.
pub const SYS_THREAD_SPAWN: usize = SyscallNumber::ThreadSpawn as usize;
/// `ListThreads`, one record per thread of every process.
pub const SYS_LIST_THREADS: usize = SyscallNumber::ListThreads as usize;
/// `ListProcessFaults`, the faults the kernel has reported.
pub const SYS_LIST_PROCESS_FAULTS: usize = SyscallNumber::ListProcessFaults as usize;
/// `KernelLog`, the lines the kernel has printed, read at an offset.
///
/// A zero length asks how much there is: the probe exists so that an empty
/// log and no log at all cannot read alike.  RFC 0007 is the decision.
pub const SYS_KERNEL_LOG: usize = SyscallNumber::KernelLog as usize;
/// `GetUid`, the running process's user id.
pub const SYS_GET_UID: usize = SyscallNumber::GetUid as usize;
/// `GetGid`, the running process's primary group.
pub const SYS_GET_GID: usize = SyscallNumber::GetGid as usize;
/// `AddUser`, an account added to the table.
pub const SYS_ADD_USER: usize = SyscallNumber::AddUser as usize;
/// `RemoveUser`, an account removed by uid.
pub const SYS_REMOVE_USER: usize = SyscallNumber::RemoveUser as usize;
/// `SetUserPassword`, an account's password stored as salt and hash.
pub const SYS_SET_USER_PASSWORD: usize = SyscallNumber::SetUserPassword as usize;
/// `SetSecurityDescriptor`, a path's owner and mode changed.
pub const SYS_SET_SECURITY_DESCRIPTOR: usize = SyscallNumber::SetSecurityDescriptor as usize;
/// `MqOpen`, a message queue made or found.
pub const SYS_MQ_OPEN: usize = SyscallNumber::MqOpen as usize;
/// `MqClose`, a queue descriptor returned.
pub const SYS_MQ_CLOSE: usize = SyscallNumber::MqClose as usize;
/// `MqSend`, one message sent.
pub const SYS_MQ_SEND: usize = SyscallNumber::MqSend as usize;
/// `MqReceive`, the oldest message taken.
pub const SYS_MQ_RECEIVE: usize = SyscallNumber::MqReceive as usize;
/// `MqNotify`, a send-from-empty's registration.
pub const SYS_MQ_NOTIFY: usize = SyscallNumber::MqNotify as usize;
/// `MqUnlink`, a queue's name removed.
pub const SYS_MQ_UNLINK: usize = SyscallNumber::MqUnlink as usize;
/// `AbiInfo`, what this build's interface is.
pub const SYS_ABI_INFO: usize = SyscallNumber::AbiInfo as usize;
/// `SystemInfo`, what the machine has been doing.
pub const SYS_SYSTEM_INFO: usize = SyscallNumber::SystemInfo as usize;
/// `GetTimeOfDay`, one clock's reading.
pub const SYS_GET_TIME_OF_DAY: usize = SyscallNumber::GetTimeOfDay as usize;
/// `GetRandom`, bytes from the kernel's generator.
pub const SYS_GET_RANDOM: usize = SyscallNumber::GetRandom as usize;
/// The selector `SystemInfo` serves.
pub use abi::system::SYSTEM_INFO_SCHEDULER;
/// `NetworkStatus`, what the machine's network is.
pub const SYS_NETWORK_STATUS: usize = SyscallNumber::NetworkStatus as usize;
/// `BindUdp`, a datagram socket on a port.
pub const SYS_BIND_UDP: usize = SyscallNumber::BindUdp as usize;
/// `SendToUdp`, one datagram out.
pub const SYS_SEND_TO_UDP: usize = SyscallNumber::SendToUdp as usize;
/// `RecvFromUdp`, one datagram in.
pub const SYS_RECV_FROM_UDP: usize = SyscallNumber::RecvFromUdp as usize;
/// `ipv6_status(record)`: the interface's IPv6 side.
pub const SYS_IPV6_STATUS: usize = SyscallNumber::Ipv6Status as usize;

/// Whether a status word means failure.
///
/// Re-exported so a program that calls these wrappers does not also have to
/// name `abi`: the two crates are one ABI seen from two sides, and a program
/// that had to import both would be choosing between them for no reason.
pub use abi::syscall::is_error_status;

pub use abi::ELF_MACHINE;
/// Decode a status word into the error it carries, or `None` when it is a
/// success.
///
/// Re-exported with `is_error_status` for the same reason: a program that
/// calls these wrappers and checks a status needs the error the status means,
/// and it should not have to name `abi` to find out.
///
/// [`Error`] itself is re-exported beside them, because a program that stores
/// a decoded error in a `let` binding has to name its type: `decode_error`'s
/// answer is `Option<abi::Error>`, and a program that could compare against
/// [`NOT_FOUND`] but not write `Option<Error>` would have to depend on `abi`
/// for the one thing this block exists to spare it.
pub use abi::Error;

pub const NOT_FOUND: abi::Error = abi::Error::NotFound;

pub fn decode_error(status: usize) -> Option<Error> {
    abi::syscall::decode_result(status).err()
}

/// The error a refused user pointer carries, re-exported so a program can name
/// it without depending on `abi`.
///
/// A program that hands the kernel a pointer has one failure worth telling
/// apart from the rest: the pointer was refused, which says nothing about the
/// thing it was going to name.  Naming the variant here is what lets a program
/// assert the specific refusal rather than accept any error word.
pub const INVALID_ARGUMENT: abi::Error = abi::Error::InvalidArgument;

/// Whether a status word is the refusal a number this build does not serve
/// answers.
///
/// The one answer that means "this call was never wired", which is what a
/// program checking that a number reached a handler must rule out: every other
/// refusal says something about the arguments or the machine, and this one says
/// something about the build.
pub fn is_not_implemented(status: usize) -> bool {
    decode_error(status) == Some(abi::Error::NotImplemented)
}

pub const SYS_GET_HOST_NAME: usize = SyscallNumber::GetHostName as usize;
pub const SYS_SET_HOST_NAME: usize = SyscallNumber::SetHostName as usize;
pub const SYS_GET_SOCK_NAME: usize = SyscallNumber::GetSockName as usize;
pub const SYS_GET_PEER_NAME: usize = SyscallNumber::GetPeerName as usize;
pub const SYS_RESOLVE_HOSTNAME: usize = SyscallNumber::ResolveHostname as usize;
/// The two option calls, and the level and names this build serves.
pub const SYS_SET_SOCK_OPT: usize = SyscallNumber::SetSockOpt as usize;
pub const SYS_GET_SOCK_OPT: usize = SyscallNumber::GetSockOpt as usize;
pub use abi::network::IPPROTO_TCP;
pub use abi::network::SO_RCVBUF;
pub use abi::network::SO_SNDBUF;
pub use abi::network::SOL_SOCKET;
pub use abi::network::TCP_NODELAY;

/// The three local-domain calls, and the bound a name has.
pub const SYS_BIND_LOCAL: usize = SyscallNumber::BindLocal as usize;
pub const SYS_CONNECT_LOCAL: usize = SyscallNumber::ConnectLocal as usize;
pub const SYS_ACCEPT_LOCAL: usize = SyscallNumber::AcceptLocal as usize;
pub use abi::network::HOST_NAME_MAX as LOCAL_NAME_MAX;

/// The three raw-socket calls.
pub const SYS_CREATE_RAW_SOCKET: usize = SyscallNumber::CreateRawSocket as usize;
pub const SYS_SEND_RAW_PACKET: usize = SyscallNumber::SendRawPacket as usize;
pub const SYS_RECV_RAW_PACKET: usize = SyscallNumber::RecvRawPacket as usize;
/// The state word for a card the kernel drives.
pub use abi::network::NETWORK_STATUS_UP;
/// The machine's own counter, the only clock this build answers.
pub use abi::time::CLOCK_MONOTONIC;
/// A `SystemInfo` record is eight words.
pub const SYSTEM_INFO_BYTES: usize = core::mem::size_of::<abi::SystemInfo>();

// The flags and values the wrappers' callers pass, taken from `abi` where abi
// names them.  `MMAP_BYTES` is the one literal: it is a call-site convenience
// one page, the smallest mapping worth asking for, and not a wire value.

/// Open for reading only.
pub const OPEN_READ: usize = abi::fs::OPEN_FLAG_READ;
/// Open for writing, creating the file when it is not there.
pub const OPEN_WRITE_CREATE: usize = abi::fs::OPEN_FLAG_WRITE | abi::fs::OPEN_FLAG_CREATE;
/// `fcntl`'s commands, as the ABI names them.  Re-exported rather than
/// restated: a program compiled against a different value would ask for a
/// command the kernel reads as another.
pub const F_DUPFD: usize = abi::fs::F_DUPFD;
/// Read the open-file status flags.
pub const F_GETFL: usize = abi::fs::F_GETFL;
/// Set the open-file status flags; only `O_NONBLOCK` is settable.
pub const F_SETFL: usize = abi::fs::F_SETFL;
/// Read the per-descriptor flags.
pub const F_GETFD: usize = abi::fs::F_GETFD;
/// Set the per-descriptor flags.
pub const F_SETFD: usize = abi::fs::F_SETFD;
/// Read a pipe's buffer capacity.
pub const F_GETPIPE_SZ: usize = abi::fs::F_GETPIPE_SZ;
/// Set a pipe's buffer capacity.
pub const F_SETPIPE_SZ: usize = abi::fs::F_SETPIPE_SZ;
/// The size of the ABI's block-device record, and the offsets of its words.
///
/// A program reads the record the handler filled, so the layout it parses is
/// the one the kernel wrote; deriving both from `abi` is what keeps them
/// agreeing.
pub const BLOCK_DEVICE_INFO_RECORD_SIZE: usize = abi::fs::BLOCK_DEVICE_INFO_RECORD_SIZE;
/// Where the record's block size is.
pub const BLOCK_DEVICE_INFO_BLOCK_SIZE_OFFSET: usize =
    abi::fs::BLOCK_DEVICE_INFO_RECORD_BLOCK_SIZE_OFFSET;
/// Where the record's block count is.
pub const BLOCK_DEVICE_INFO_BLOCK_COUNT_OFFSET: usize =
    abi::fs::BLOCK_DEVICE_INFO_RECORD_BLOCK_COUNT_OFFSET;
/// Where the record's read-only flag is.
pub const BLOCK_DEVICE_INFO_READ_ONLY_OFFSET: usize =
    abi::fs::BLOCK_DEVICE_INFO_RECORD_READ_ONLY_OFFSET;

/// The only `Fallocate` mode this build defines: punch a hole, keep the size.
pub const PUNCH_HOLE_KEEP_SIZE: usize =
    abi::fs::FALLOC_FL_PUNCH_HOLE | abi::fs::FALLOC_FL_KEEP_SIZE;
/// Per-file transparent compression.
pub const FILE_FLAG_COMPRESSED: u32 = abi::fs::FILE_FLAG_COMPRESSED;
/// `Seek` from an absolute offset.
pub const SEEK_SET: usize = abi::fs::SEEK_SET;
/// `Seek` from the current position, forwards or back.
pub const SEEK_CUR: usize = abi::fs::SEEK_CUR;
/// `Seek` from the end of the file, forwards or back.
pub const SEEK_END: usize = abi::fs::SEEK_END;
/// `Seek` to the first byte of data at or after an absolute offset.
pub const SEEK_DATA: usize = abi::fs::SEEK_DATA;
/// `Seek` to the first byte of a hole at or after an absolute offset.
pub const SEEK_HOLE: usize = abi::fs::SEEK_HOLE;
/// Readable and writable, and not executable: the kernel refuses
/// write-xor-execute together, and a page of data is not a page of code.
pub const PROT_READ_WRITE: usize = abi::memory::PROT_READ | abi::memory::PROT_WRITE;
/// Anonymous private memory: the only kind this kernel maps.
pub const MAP_ANONYMOUS_PRIVATE: usize = abi::memory::MAP_ANONYMOUS | abi::memory::MAP_PRIVATE;
/// One page, the smallest mapping worth asking for.
pub const MMAP_BYTES: usize = 4096;
/// The descriptor value that means "resolve from the caller's own base".
pub use abi::fs::AT_FDCWD;

// The gate, one per machine.
//
// Six argument words in, one answer out, the whole of the ABI's calling
// convention, which is why there is one of these and not one per operation.

/// The call gate: `int 0x80`, arguments in `rdi`..`r9`, answer in `rax`.
#[cfg(all(target_os = "none", target_arch = "x86_64"))]
pub fn syscall6(
    number: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
) -> usize {
    let answer: u64;
    // SAFETY: `int 0x80` with the arguments in the registers the ABI names;
    // the kernel validates every one of them and answers with a value.
    unsafe {
        asm!(
            "int 0x80",
            inlateout("rax") number as u64 => answer,
            in("rdi") a0 as u64,
            in("rsi") a1 as u64,
            in("rdx") a2 as u64,
            // `int 0x80`, so the fourth argument is `rcx` and not `r10`: the
            // tree's call gate is the interrupt, and the trap entry reads the
            // six words from `rdi, rsi, rdx, rcx, r8, r9`.  Writing `r10` put
            // the flags where nothing reads them, and every call was refused
            // as `InvalidArgument`, measured, both calls answered `-1` on
            // x86_64 while the other two machines were fine.
            in("rcx") a3 as u64,
            in("r8") a4 as u64,
            in("r9") a5 as u64,
            options(nostack)
        );
    }
    answer as usize
}

/// The call gate: `svc #0`, number in `x8`, arguments in `x0`..`x5`.
#[cfg(all(target_os = "none", target_arch = "aarch64"))]
pub fn syscall6(
    number: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
) -> usize {
    let answer: usize;
    // SAFETY: `svc #0` with the arguments in the registers the ABI names.
    unsafe {
        asm!(
            "svc #0",
            in("x8") number,
            inlateout("x0") a0 => answer,
            in("x1") a1,
            in("x2") a2,
            in("x3") a3,
            in("x4") a4,
            in("x5") a5,
            options(nostack)
        );
    }
    answer
}

/// The call gate: `ecall`, number in `a7`, arguments in `a0`..`a5`.
#[cfg(all(target_os = "none", target_arch = "riscv64"))]
pub fn syscall6(
    number: usize,
    a0: usize,
    a1: usize,
    a2: usize,
    a3: usize,
    a4: usize,
    a5: usize,
) -> usize {
    let answer: usize;
    // SAFETY: `ecall` with the arguments in the registers the ABI names.
    unsafe {
        asm!(
            "ecall",
            in("a7") number,
            inlateout("a0") a0 => answer,
            in("a1") a1,
            in("a2") a2,
            in("a3") a3,
            in("a4") a4,
            in("a5") a5,
            options(nostack)
        );
    }
    answer
}

/// `exit(status)`: control does not come back.
///
/// One piece of assembly per machine beside the gate, because the gate
/// returns and this does not: a wrapper over the gate would have to lie
/// about what happens after it.
#[cfg(all(target_os = "none", target_arch = "x86_64"))]
pub fn sys_exit(status: usize) -> ! {
    unsafe {
        asm!(
            "int 0x80",
            in("rax") SYS_EXIT as u64,
            in("rdi") status as u64,
            options(noreturn, nostack)
        );
    }
}

/// `exit(status)`: control does not come back.
#[cfg(all(target_os = "none", target_arch = "aarch64"))]
pub fn sys_exit(status: usize) -> ! {
    unsafe {
        asm!(
            "svc #0",
            in("x8") SYS_EXIT,
            in("x0") status,
            options(noreturn, nostack)
        );
    }
}

/// `exit(status)`: control does not come back.
#[cfg(all(target_os = "none", target_arch = "riscv64"))]
pub fn sys_exit(status: usize) -> ! {
    unsafe {
        asm!(
            "ecall",
            in("a7") SYS_EXIT,
            in("a0") status,
            options(noreturn, nostack)
        );
    }
}

// The operations, machine-independent: each names its number and packs its
// slots, which is the whole of what a wrapper is for.

/// `open(path, flags)`: the descriptor, or the ABI's error encoding.
///
/// `path` is a NUL-terminated string's address, the shape the kernel's copy
/// reads; the wrappers take addresses rather than slices because a slice
/// with a NUL in it is a slice that lies about where the string ends.
#[cfg(target_os = "none")]
pub fn sys_open(path: usize, flags: usize) -> usize {
    syscall6(SYS_OPEN, path, flags, 0, 0, 0, 0)
}

/// `list_block_devices(index, record)`: zero, with the record filled.
///
/// The record's size is the ABI's own constant, so a program compiled against
/// this wrapper cannot disagree with the kernel about the layout: the number
/// moves in `abi` and both sides rebuild.
#[cfg(target_os = "none")]
pub fn sys_list_block_devices(
    index: usize,
    record: &mut [u8; BLOCK_DEVICE_INFO_RECORD_SIZE],
) -> usize {
    syscall6(
        SYS_LIST_BLOCK_DEVICES,
        index,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
    )
}

/// `sync()`: zero once every mounted filesystem has flushed.
#[cfg(target_os = "none")]
pub fn sys_sync() -> usize {
    syscall6(SYS_SYNC, 0, 0, 0, 0, 0, 0)
}

/// `write_debug(buffer)`: the bytes taken.
///
/// The call a program uses before it has opened anything: `write` needs a
/// descriptor, and a program's first act is often to say what it is.
#[cfg(target_os = "none")]
pub fn sys_write_debug(buffer: &[u8]) -> usize {
    syscall6(
        SYS_WRITE_DEBUG,
        buffer.as_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
        0,
    )
}

/// `write_console(bytes)`: the terminal's bytes, not the log's line.
///
/// `WriteDebug` buffers a line so a kernel line is atomic; a prompt and an
/// echo have no newline until the person presses Enter, so a program that
/// wants them seen as they are given calls this instead.
#[cfg(target_os = "none")]
pub fn sys_write_console(bytes: &[u8]) -> usize {
    syscall6(
        SYS_WRITE_CONSOLE,
        bytes.as_ptr() as usize,
        bytes.len(),
        0,
        0,
        0,
        0,
    )
}

/// `set_diagnostic_quiet(flag)`: this program's own per-call lines.
///
/// The console is the kernel's log; a shell that turned the boot's evidence
/// off for the whole machine would be silencing `init`'s checks, so the call
/// is per pid and the shell turns it on for itself (RFC 0040).
#[cfg(target_os = "none")]
pub fn sys_set_diagnostic_quiet(flag: bool) -> usize {
    syscall6(SYS_SET_DIAGNOSTIC_QUIET, usize::from(flag), 0, 0, 0, 0, 0)
}

/// `read_console(buffer)`: wait for a byte, with no deadline.
///
/// The call **parks** until the console queue has something, so this is the
/// shape a shell reads a line with.  What it writes is the driver's bytes and
/// not characters: the kernel does not translate, because a keyboard layout is
/// the program's decision.
#[cfg(target_os = "none")]
pub fn sys_read_console(buffer: &mut [u8]) -> usize {
    sys_read_console_within(buffer, 0)
}

/// `read_console(buffer, timeout)`: wait at most `timeout_us` microseconds.
///
/// A `timeout_us` of **zero** waits for ever, which is why there is a separate
/// name for it rather than making every caller write a constant.  The answer is
/// the bytes read, and zero means the deadline passed with nothing typed, not
/// "no such call".
#[cfg(target_os = "none")]
pub fn sys_read_console_within(buffer: &mut [u8], timeout_us: usize) -> usize {
    syscall6(
        SYS_READ_CONSOLE,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        timeout_us,
        0,
        0,
        0,
    )
}

/// `read_serial(buffer)`: wait for a terminal byte, with no deadline.
///
/// The shape [`sys_read_console`] has, over the serial queue instead of the
/// keyboard one: a shell reading a line parks here.  The bytes are the
/// terminal's characters, not a keyboard's scancodes, so the program that
/// wants a line carries the editing and the layout.
#[cfg(target_os = "none")]
pub fn sys_read_serial(buffer: &mut [u8]) -> usize {
    sys_read_serial_within(buffer, 0)
}

/// `read_serial(buffer, timeout)`: wait at most `timeout_us` microseconds.
///
/// A `timeout_us` of **zero** waits for ever, the same convention
/// [`sys_read_console_within`] has.  Zero as the answer means the deadline
/// passed with nothing sent.
#[cfg(target_os = "none")]
pub fn sys_read_serial_within(buffer: &mut [u8], timeout_us: usize) -> usize {
    syscall6(
        SYS_READ_SERIAL,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        timeout_us,
        0,
        0,
        0,
    )
}

/// `read(descriptor, buffer)`: the byte count.
///
/// Reads from the descriptor's own position, which is what a caller that
/// just wants the next bytes asks for; the offset slot travels as
/// `READ_OFFSET_CURRENT`.
#[cfg(target_os = "none")]
pub fn sys_read(descriptor: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_READ,
        descriptor,
        usize::MAX,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
    )
}

/// `write(descriptor, buffer)`: the bytes accepted.
#[cfg(target_os = "none")]
pub fn sys_write(descriptor: usize, buffer: &[u8]) -> usize {
    syscall6(
        SYS_WRITE,
        descriptor,
        buffer.as_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `close(descriptor)`.
#[cfg(target_os = "none")]
pub fn sys_close(descriptor: usize) -> usize {
    syscall6(SYS_CLOSE, descriptor, 0, 0, 0, 0, 0)
}

/// `dup(descriptor)`: the new descriptor's number, or an error's encoding.
///
/// The copy and the original are two handles on one thing: a file's node is
/// shared and its offset is not, and a pipe's end counts the copy as a live
/// handle, so a reader sees end-of-file only after both have gone.
#[cfg(target_os = "none")]
pub fn sys_dup(descriptor: usize) -> usize {
    syscall6(SYS_DUP, descriptor, 0, 0, 0, 0, 0)
}

/// `dup2(descriptor, target)`: the target, or an error's encoding.
///
/// The number is the caller's, and whatever the target held is closed first,
/// so this succeeds even when every slot is in use -- which is what makes it
/// the call a program uses to put a file on standard output.
#[cfg(target_os = "none")]
pub fn sys_dup2(descriptor: usize, target: usize) -> usize {
    syscall6(SYS_DUP2, descriptor, target, 0, 0, 0, 0)
}

/// `fcntl(descriptor, command, argument)`: the command's answer.
///
/// `F_DUPFD` answers the new descriptor, `F_GETFL` its status flags,
/// `F_GETFD` the (empty) per-descriptor flags, and the two pipe commands a
/// capacity; the setting commands answer zero.
#[cfg(target_os = "none")]
pub fn sys_fcntl(descriptor: usize, command: usize, argument: usize) -> usize {
    syscall6(SYS_FCNTL, descriptor, command, argument, 0, 0, 0)
}

/// `set_xattr(path, name, value)`: zero, or an error's encoding.
///
/// The path and the name are NUL-terminated strings, and the name's length is
/// its length **without** the terminator: the kernel reads exactly the bytes it
/// is told about, because an attribute name is a map key and a key with a
/// trailing zero is a different key.
#[cfg(target_os = "none")]
pub fn sys_set_xattr(path: usize, name: &[u8], value: &[u8]) -> usize {
    let name_length = name.len().saturating_sub(1);
    syscall6(
        SYS_SET_XATTR,
        path,
        name.as_ptr() as usize,
        name_length,
        value.as_ptr() as usize,
        value.len(),
        0,
    )
}

/// `get_xattr(path, name, buffer)`: the value's length, or an error.
///
/// A buffer too small for the value is refused rather than truncated, so a
/// caller that knows the size reads it in one call and one that does not asks
/// with an empty buffer first.
#[cfg(target_os = "none")]
pub fn sys_get_xattr(path: usize, name: &[u8], buffer: &mut [u8]) -> usize {
    let name_length = name.len().saturating_sub(1);
    syscall6(
        SYS_GET_XATTR,
        path,
        name.as_ptr() as usize,
        name_length,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
    )
}

/// `list_xattr(path, buffer)`: the packed list's byte count, or an error.
#[cfg(target_os = "none")]
pub fn sys_list_xattr(path: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_LIST_XATTR,
        path,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `remove_xattr(path, name)`: zero, or an error's encoding.
#[cfg(target_os = "none")]
pub fn sys_remove_xattr(path: usize, name: &[u8]) -> usize {
    syscall6(
        SYS_REMOVE_XATTR,
        path,
        name.as_ptr() as usize,
        name.len().saturating_sub(1),
        0,
        0,
        0,
    )
}

/// `set_fd_flags(descriptor, flags)`: zero, or an error's encoding.
#[cfg(target_os = "none")]
pub fn sys_set_fd_flags(descriptor: usize, flags: usize) -> usize {
    syscall6(SYS_SET_FD_FLAGS, descriptor, flags, 0, 0, 0, 0)
}

/// `poll(records)`: how many records came out ready.
///
/// The records are the ABI's `PollFd`, and the call writes each `revents` in
/// place.  It does not block: a zero answer means "nothing yet", and the caller
/// asks again after its own wait.
#[cfg(target_os = "none")]
pub fn sys_poll(records: &mut [PollFd]) -> usize {
    syscall6(
        SYS_POLL,
        records.as_mut_ptr() as usize,
        records.len(),
        0,
        0,
        0,
        0,
    )
}

/// `access_query(path, required, record)`: zero, with the record filled.
///
/// The record is the ABI's `AccessQueryRecord`: the bits required, the bits
/// granted, and a flag word saying whether the requirement is met.
#[cfg(target_os = "none")]
pub fn sys_access_query(path: usize, required: u16, record: &mut [u8]) -> usize {
    syscall6(
        SYS_ACCESS_QUERY,
        path,
        usize::from(required),
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
    )
}

/// `permission_metadata(path, record)`: zero, with the record filled.
///
/// The record is the ABI's `PermissionMetadataRecord`: the owner's uid and gid
/// and the mode.
#[cfg(target_os = "none")]
pub fn sys_permission_metadata(path: usize, record: &mut [u8]) -> usize {
    syscall6(
        SYS_PERMISSION_METADATA,
        path,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
    )
}

/// `file_timestamps(path, record)`: zero, with the record filled.
///
/// The record is the ABI's `FileTimestampsRecord`: three little-endian `u64`
/// epoch seconds.  A zero field means the backend stored no such time.
#[cfg(target_os = "none")]
pub fn sys_file_timestamps(path: usize, record: &mut [u8]) -> usize {
    syscall6(
        SYS_FILE_TIMESTAMPS,
        path,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
    )
}

/// `set_length(descriptor, length)`: zero, or an error's encoding.
///
/// The descriptor's own position does not move, so a caller that writes,
/// truncates and writes again appends rather than overwriting.
#[cfg(target_os = "none")]
pub fn sys_set_length(descriptor: usize, length: usize) -> usize {
    syscall6(SYS_SET_LENGTH, descriptor, length, 0, 0, 0, 0)
}

/// `seek(descriptor, offset, whence)`: the new position.
///
/// The offset is signed, so a caller steps backwards by passing a negative
/// one; the word travels as a `usize` because that is the register's width,
/// and the kernel reads the sign back.
#[cfg(target_os = "none")]
pub fn sys_seek(descriptor: usize, offset: i64, whence: usize) -> usize {
    syscall6(SYS_SEEK, descriptor, offset as usize, whence, 0, 0, 0)
}

/// `fsync(descriptor)`: zero once the file and its metadata are durable.
#[cfg(target_os = "none")]
pub fn sys_fsync(descriptor: usize) -> usize {
    syscall6(SYS_FSYNC, descriptor, 0, 0, 0, 0, 0)
}

/// `fdatasync(descriptor)`: zero once the file's data is durable.
#[cfg(target_os = "none")]
pub fn sys_fdatasync(descriptor: usize) -> usize {
    syscall6(SYS_FDATASYNC, descriptor, 0, 0, 0, 0, 0)
}

/// `fallocate(descriptor, mode, offset, length)`: zero, or an error's encoding.
#[cfg(target_os = "none")]
pub fn sys_fallocate(descriptor: usize, mode: usize, offset: usize, length: usize) -> usize {
    syscall6(SYS_FALLOCATE, descriptor, mode, offset, length, 0, 0)
}

/// `get_file_flags(descriptor)`: the flags word, or an error's encoding.
#[cfg(target_os = "none")]
pub fn sys_get_file_flags(descriptor: usize) -> usize {
    syscall6(SYS_GET_FILE_FLAGS, descriptor, 0, 0, 0, 0, 0)
}

/// `set_file_flags(descriptor, set, clear)`: zero, or an error's encoding.
#[cfg(target_os = "none")]
pub fn sys_set_file_flags(descriptor: usize, set: u32, clear: u32) -> usize {
    syscall6(
        SYS_SET_FILE_FLAGS,
        descriptor,
        set as usize,
        clear as usize,
        0,
        0,
        0,
    )
}

/// `stat(path, record)`: zero, with the record filled.
///
/// The record is the ABI's `FileStat`: kind in the first word, size in the
/// second, little-endian, [`stat_words`] is the read-back side of that.
#[cfg(target_os = "none")]
pub fn sys_stat(path: usize, record: &mut [u8; 16]) -> usize {
    syscall6(
        SYS_STAT,
        path,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
    )
}

/// `read_dir(path, index, buffer)`: the bytes written.
#[cfg(target_os = "none")]
pub fn sys_read_dir(path: usize, index: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_READ_DIR,
        path,
        index,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
    )
}

/// `stat_fd(descriptor, record)`: zero, with the record filled.
///
/// The same sixteen-byte record [`sys_stat`] fills, for the file the
/// descriptor holds rather than for a path the caller would have to know.
#[cfg(target_os = "none")]
pub fn sys_stat_fd(descriptor: usize, record: &mut [u8; 16]) -> usize {
    syscall6(
        SYS_STAT_FD,
        descriptor,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
    )
}

/// `read_dir_fd(descriptor, index, buffer)`: the bytes written.
#[cfg(target_os = "none")]
pub fn sys_read_dir_fd(descriptor: usize, index: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_READ_DIR_FD,
        descriptor,
        index,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
    )
}

/// `open_at(dirfd, path, flags)`: the descriptor, or the error encoding.
#[cfg(target_os = "none")]
pub fn sys_open_at(dirfd: usize, path: usize, flags: usize) -> usize {
    syscall6(SYS_OPEN_AT, dirfd, path, flags, 0, 0, 0)
}

/// `stat_at(dirfd, path, record)`: zero, with the record filled.
#[cfg(target_os = "none")]
pub fn sys_stat_at(dirfd: usize, path: usize, record: &mut [u8; 16]) -> usize {
    syscall6(
        SYS_STAT_AT,
        dirfd,
        path,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
    )
}

/// `rename_at(old_dirfd, old_path, new_dirfd, new_path)`.
#[cfg(target_os = "none")]
pub fn sys_rename_at(
    old_dirfd: usize,
    old_path: usize,
    new_dirfd: usize,
    new_path: usize,
) -> usize {
    syscall6(
        SYS_RENAME_AT,
        old_dirfd,
        old_path,
        new_dirfd,
        new_path,
        0,
        0,
    )
}

/// `create_dir_at(dirfd, path)`.
#[cfg(target_os = "none")]
pub fn sys_create_dir_at(dirfd: usize, path: usize) -> usize {
    syscall6(SYS_CREATE_DIR_AT, dirfd, path, 0, 0, 0, 0)
}

/// `remove_path_at(dirfd, path)`.
#[cfg(target_os = "none")]
pub fn sys_remove_path_at(dirfd: usize, path: usize) -> usize {
    syscall6(SYS_REMOVE_PATH_AT, dirfd, path, 0, 0, 0, 0)
}

/// `send_signal(pid, signal, payload)`: zero, or the error encoding.
#[cfg(target_os = "none")]
pub fn sys_send_signal(pid: usize, signal: usize, payload: usize) -> usize {
    syscall6(SYS_SEND_SIGNAL, pid, signal, payload, 0, 0, 0)
}

/// `signalfd(mask, flags)`: a descriptor that reads this process's signals.
///
/// The mask is one bit per signal and this reader's own selection; a read
/// parks until a signal it names is queued and answers the record.  Holding
/// a signal back from delivery with the task's own mask is what the
/// descriptor is for, and the mask there does not filter this read.
#[cfg(target_os = "none")]
pub fn sys_signalfd(mask: usize, flags: usize) -> usize {
    syscall6(SYS_SIGNAL_FD, mask, flags, 0, 0, 0, 0)
}

/// `wait_signal(record)`: zero, with the record filled, the signal, its
/// sender, and the sender's payload.  Blocks until a signal arrives.
#[cfg(target_os = "none")]
pub fn sys_wait_signal(record: &mut [u8; 24]) -> usize {
    syscall6(
        SYS_WAIT_SIGNAL,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `set_signal_mask(mask)`: the mask the caller had.
#[cfg(target_os = "none")]
pub fn sys_set_signal_mask(mask: usize) -> usize {
    syscall6(SYS_SET_SIGNAL_MASK, mask, 0, 0, 0, 0, 0)
}

/// `sigsuspend(mask, record)`: zero, with the record filled, an unblocked
/// signal that arrived under the mask, with the previous mask put back.
#[cfg(target_os = "none")]
pub fn sys_sigsuspend(mask: usize, record: &mut [u8; 24]) -> usize {
    syscall6(
        SYS_SIGSUSPEND,
        mask,
        0,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
    )
}

/// `set_signal_handler(signal, action, handler)`: zero when the action was
/// taken.  Action `1` installs, `0` withdraws.
#[cfg(target_os = "none")]
pub fn sys_set_signal_handler(signal: usize, action: usize, handler: usize) -> usize {
    syscall6(SYS_SET_SIGNAL_HANDLER, signal, action, handler, 0, 0, 0)
}

/// `sigreturn(resume)`: the delivered-signal handler's way out.  The kernel
/// puts the displaced registers back and the interrupted flow resumes at
/// `resume`; control does not come back to the handler.
#[cfg(target_os = "none")]
pub fn sys_sigreturn(resume: usize) -> usize {
    syscall6(SYS_SIGRETURN, resume, 0, 0, 0, 0, 0)
}

/// `return_from_exception(resume, value)`: the handler's way out.  The
/// interrupted flow resumes at `resume`, reading `value` as the interrupted
/// call's answer; control does not come back to the handler.
#[cfg(target_os = "none")]
pub fn sys_return_from_exception(resume: usize, value: usize) -> usize {
    syscall6(
        SyscallNumber::ReturnFromException as usize,
        resume,
        value,
        0,
        0,
        0,
        0,
    )
}

/// `get_ppid()`: the caller's parent's pid.
#[cfg(target_os = "none")]
pub fn sys_get_ppid() -> usize {
    syscall6(SYS_GETPPID, 0, 0, 0, 0, 0, 0)
}

/// `spawn_process(path)`: the new process's pid, or the error encoding.
///
/// The caller becomes the parent, which is what makes the pid worth
/// having: the wait that supervises names it.
#[cfg(target_os = "none")]
pub fn sys_spawn(path: usize) -> usize {
    // Flagged zero: "no arguments" said the old way, so this call is byte for
    // byte what it was before the argument existed.
    syscall6(SYS_SPAWN_PROCESS, path, 0, 0, 0, 0, 0)
}

/// `spawn_process(path, arguments)`: the same, with arguments the child reads.
///
/// `arguments` is a user pointer to a NUL-terminated string, or **zero** for
/// none, and the kernel stores it unchanged: it is one string and not a list,
/// so the child's `ArgCount` is one and `ArgValue(0)` is the whole of it.  A
/// program that wants words splits them itself, which is where quoting lives.
#[cfg(target_os = "none")]
pub fn sys_spawn_with(path: usize, arguments: usize) -> usize {
    syscall6(SYS_SPAWN_PROCESS, path, arguments, 0, 0, 0, 0)
}

/// `exec(path, arguments)`: this process's image replaced, or an error.
///
/// Both are NUL-terminated and `arguments` may be zero.  Answering at all is
/// the failure: a call that worked has no caller left to answer.
#[cfg(target_os = "none")]
pub fn sys_exec(path: usize, arguments: usize) -> usize {
    syscall6(SYS_EXEC_PROCESS, path, arguments, 0, 0, 0, 0)
}

/// `fork()`: the child learns zero, the parent learns the child's pid.
#[cfg(target_os = "none")]
pub fn sys_fork() -> usize {
    syscall6(SYS_FORK, 0, 0, 0, 0, 0, 0)
}

/// `wait_process()`: any child's exit status, first to exit first.
///
/// Blocks until one of the caller's children has ended; a caller with no
/// children answers the error encoding rather than parking for ever.
#[cfg(target_os = "none")]
pub fn sys_wait_process() -> usize {
    syscall6(SYS_WAIT_PROCESS, 0, 0, 0, 0, 0, 0)
}

/// `wait_process_of(pid)`: that child's exit status.
///
/// Blocks until the named child has ended; a pid that is not one of the
/// caller's children answers the error encoding rather than parking for ever.
#[cfg(target_os = "none")]
pub fn sys_wait_process_of(pid: usize) -> usize {
    syscall6(SYS_WAIT_PROCESS_OF, pid, 0, 0, 0, 0, 0)
}

/// `wait_thread(tid)`: that spawned thread's exit status, once.
///
/// Blocks until the thread ends, answers `NotFound` when the tid is not a
/// live or unreported sibling of the caller's process, and `InvalidArgument`
/// for the caller's own pid or tid.
#[cfg(target_os = "none")]
pub fn sys_wait_thread(tid: usize) -> usize {
    syscall6(SYS_WAIT_THREAD, tid, 0, 0, 0, 0, 0)
}

/// `query_process(pid, record)`: zero, with the detail record filled.
///
/// Answers `NotFound` for a pid that is not a process's main thread and
/// `InvalidArgument` for a short record or a buffer outside the caller's
/// memory.
#[cfg(target_os = "none")]
pub fn sys_query_process(pid: usize, record: &mut [u8; PROCESS_DETAIL_RECORD_SIZE]) -> usize {
    syscall6(
        SYS_QUERY_PROCESS,
        pid,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
    )
}

/// `shm_get(key, bytes, flags)`: a region's identifier, or an error encoding.
///
/// A key of zero is `IPC_PRIVATE`: a region nobody else can find by name, and
/// the caller must pass the answer to whoever should map it.  A named key needs
/// `IPC_CREAT` to make a region the first time.
#[cfg(target_os = "none")]
pub fn sys_shm_get(key: i32, bytes: usize, flags: usize) -> usize {
    syscall6(SYS_SHM_GET, key as usize, bytes, flags, 0, 0, 0)
}

/// `event_fd(initial)`: a descriptor naming an event counter.
///
/// The counter starts at `initial`.  A write adds to it and a read takes the
/// whole of it, so one descriptor is a signal one task raises and another
/// waits for.
#[cfg(target_os = "none")]
pub fn sys_event_fd(initial: usize) -> usize {
    syscall6(SYS_EVENT_FD, initial, 0, 0, 0, 0, 0)
}

/// `pipe()`: one pipe, the read end answered and the write end the next
/// number.
#[cfg(target_os = "none")]
pub fn sys_pipe() -> usize {
    syscall6(SYS_PIPE, 0, 0, 0, 0, 0, 0)
}

/// `gpu_device_info(record)`: the display's width, height, state and format.
///
/// A machine with no display device answers `NotFound`.
#[cfg(target_os = "none")]
pub fn sys_gpu_device_info(record: &mut [u8]) -> usize {
    syscall6(
        SYS_GPU_DEVICE_INFO,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `gpu_set_scanout()`: put the display back on the device.
#[cfg(target_os = "none")]
pub fn sys_gpu_set_scanout() -> usize {
    syscall6(SYS_GPU_SET_SCANOUT, 0, 0, 0, 0, 0, 0)
}

/// `cpufreq_get()`: the CPU's rate, in kilohertz.
#[cfg(target_os = "none")]
pub fn sys_cpufreq_get() -> usize {
    syscall6(SYS_CPUFREQ_GET, 0, 0, 0, 0, 0, 0)
}

/// `cpufreq_get_range()`: the minimum and maximum rate, low half then high.
#[cfg(target_os = "none")]
pub fn sys_cpufreq_get_range() -> usize {
    syscall6(SYS_CPUFREQ_GET_RANGE, 0, 0, 0, 0, 0, 0)
}

/// `audit_set_enable(mask)`: which audit events are recorded.
#[cfg(target_os = "none")]
pub fn sys_audit_set_enable(mask: usize) -> usize {
    syscall6(SYS_AUDIT_SET_ENABLE, mask, 0, 0, 0, 0, 0)
}

/// `audit_read_log(record)`: the audit records the ring holds.
#[cfg(target_os = "none")]
pub fn sys_audit_read_log(record: &mut [u8]) -> usize {
    syscall6(
        SYS_AUDIT_READ_LOG,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `mac_set_path_type(path, label)`: a path's MAC label.
#[cfg(target_os = "none")]
pub fn sys_mac_set_path_type(path: &str, label: usize) -> usize {
    syscall6(
        SYS_MAC_SET_PATH_TYPE,
        path.as_ptr() as usize,
        path.len(),
        label,
        0,
        0,
        0,
    )
}

/// `arg_count()`: one when the program was started with arguments, else zero.
///
/// One and not a word count: what a spawner passes is a single string and the
/// kernel stores it unchanged, so a program that wants separate words splits
/// the string [`sys_arg_value`] answers.
#[cfg(target_os = "none")]
pub fn sys_arg_count() -> usize {
    syscall6(SYS_ARG_COUNT, 0, 0, 0, 0, 0, 0)
}

/// `arg_value(buffer)`: the argument string, NUL-terminated, and its length.
///
/// Zero bytes when the program was given none, which is the same fact
/// [`sys_arg_count`] reports as zero.
#[cfg(target_os = "none")]
pub fn sys_arg_value(buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_ARG_VALUE,
        0,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `env_count()`: how many environment strings this program has.
#[cfg(target_os = "none")]
pub fn sys_env_count() -> usize {
    syscall6(SYS_ENV_COUNT, 0, 0, 0, 0, 0, 0)
}

/// `service_open(name)`: a handle to the service the name names.
///
/// The name is spelled as its bytes and its length, the way a path is; the
/// descriptor that comes back is the handle, and a name the boot never
/// installed answers `NotFound`.
#[cfg(target_os = "none")]
pub fn sys_service_open(name: &str) -> usize {
    syscall6(
        SYS_SERVICE_OPEN,
        name.as_ptr() as usize,
        name.len(),
        0,
        0,
        0,
        0,
    )
}

/// `service_submit(descriptor, argument, length)`: one request through a
/// handle, answered with the completion's value.
///
/// The two words are the request's own, opaque to the kernel and read by the
/// service; the clock ignores both and answers the machine's counter.
#[cfg(target_os = "none")]
pub fn sys_service_submit(descriptor: usize, argument: u64, length: usize) -> usize {
    syscall6(
        SYS_SERVICE_SUBMIT,
        descriptor,
        argument as usize,
        length,
        0,
        0,
        0,
    )
}

/// `send_handle(descriptor, peer)`: the handle moves, and the donor's slot
/// goes.  A peer that does not exist, or a mailbox that is full, answers an
/// error and the handle is back at a descriptor the answer names.
#[cfg(target_os = "none")]
pub fn sys_send_handle(descriptor: usize, peer: usize) -> usize {
    sys_send_handle_with_rights(descriptor, peer, HANDLE_RIGHT_READ | HANDLE_RIGHT_WRITE)
}

/// `send_handle(descriptor, peer, rights)`: the handle moves, narrowed to the
/// rights the donor grants.
///
/// The third word is RFC 0008's mask, and it must be inside what the donor
/// holds: a grant outside its own rights is refused and the handle stays
/// where it was.  `sys_send_handle` is the whole-handle spelling, which is
/// what a donor that means "all of it" says.
#[cfg(target_os = "none")]
pub fn sys_send_handle_with_rights(descriptor: usize, peer: usize, rights: u32) -> usize {
    syscall6(SYS_SEND_HANDLE, descriptor, peer, rights as usize, 0, 0, 0)
}

/// `receive_handle()`: the oldest moved handle, as this process's own
/// descriptor.  Parks until one arrives, the same rewinding park a signal's
/// wait makes.
#[cfg(target_os = "none")]
pub fn sys_receive_handle() -> usize {
    syscall6(SYS_RECEIVE_HANDLE, 0, 0, 0, 0, 0, 0)
}

/// `service_submit_bytes(descriptor, direction, sector, buffer, length)`: one
/// read of a device through a service handle.
///
/// The five words are the call's own, and the answer is the byte count on
/// success.  The bytes travel in kernel memory the kernel owns: the buffer
/// is the caller's, and the kernel copies the device's answer into it after
/// the transfer finishes, which is why a read that parks is safe to wait in.
/// A write is refused `PermissionDenied` by this build, and the direction
/// constants say which word is which.
#[cfg(target_os = "none")]
pub fn sys_service_submit_bytes(
    descriptor: usize,
    direction: usize,
    sector: u64,
    buffer: usize,
    length: usize,
) -> usize {
    syscall6(
        SYS_SERVICE_SUBMIT_BYTES,
        descriptor,
        direction,
        sector as usize,
        buffer,
        length,
        0,
    )
}

/// `env_value(buffer)`: the first environment string this program has.
///
/// One string, the same shape `arg_value` answers: the kernel keeps the
/// records it wrote, and the index slot travels as zero because the first is
/// the one a program asks for by name.
#[cfg(target_os = "none")]
pub fn sys_env_value(buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_ENV_VALUE,
        0,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `env_value(index, buffer)`: one environment record by its index.
///
/// The index-aware twin of [`sys_env_value`], which always asks for the first:
/// a shell listing the environment needs record `index`, and the kernel's
/// handler has taken an index all along.
#[cfg(target_os = "none")]
pub fn sys_env_value_at(index: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_ENV_VALUE,
        index,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `kernel_log(offset, buffer)`: the kernel's log, from `offset` on.
///
/// The answer is how many bytes were copied, and an offset at the end answers
/// zero rather than an error: a reader that polls with the size it last read
/// depends on exactly that.  `sys_kernel_log_size` is the probe, the same call
/// with nothing asked for.
#[cfg(target_os = "none")]
pub fn sys_kernel_log(offset: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_KERNEL_LOG,
        offset,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `kernel_log` probe: how many bytes the kernel's log currently holds.
#[cfg(target_os = "none")]
pub fn sys_kernel_log_size() -> usize {
    syscall6(SYS_KERNEL_LOG, 0, 0, 0, 0, 0, 0)
}

/// `current_dir(buffer)`: the calling process's directory.
#[cfg(target_os = "none")]
pub fn sys_current_dir(buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_CURRENT_DIR,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
        0,
    )
}

/// `set_current_dir(path)`: where a relative path resolves from now on.
#[cfg(target_os = "none")]
pub fn sys_set_current_dir(path: &str) -> usize {
    syscall6(
        SYS_SET_CURRENT_DIR,
        path.as_ptr() as usize,
        path.len(),
        0,
        0,
        0,
        0,
    )
}

/// `image_path(buffer)`: the path this process was started from.
#[cfg(target_os = "none")]
pub fn sys_image_path(buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_IMAGE_PATH,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
        0,
    )
}

/// `yield_now()`: give the CPU up and be scheduled again later.
#[cfg(target_os = "none")]
pub fn sys_yield() -> usize {
    syscall6(SYS_YIELD, 0, 0, 0, 0, 0, 0)
}

/// `list_mounts(record, length)`: how many mount records the buffer holds.
#[cfg(target_os = "none")]
pub fn sys_list_mounts(record: &mut [u8]) -> usize {
    syscall6(
        SYS_LIST_MOUNTS,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `mount(target, fstype)`: a filesystem at a path.
///
/// `tmpfs` is the one type this build makes from a call; any other is
/// `Unsupported`, because a filesystem built from a volume the boot probed
/// cannot be made again from a name.
#[cfg(target_os = "none")]
pub fn sys_mount(target: &str, fstype: &str) -> usize {
    syscall6(
        SYS_MOUNT,
        target.as_ptr() as usize,
        target.len(),
        fstype.as_ptr() as usize,
        fstype.len(),
        0,
        0,
    )
}

/// `umount(target)`: the mount at that path taken away.
#[cfg(target_os = "none")]
pub fn sys_umount(target: &str) -> usize {
    syscall6(
        SYS_UMOUNT,
        target.as_ptr() as usize,
        target.len(),
        0,
        0,
        0,
        0,
    )
}

/// `prctl(option, argument)`: the process-control options this build serves.
///
/// `PR_SET_NAME` copies a NUL-terminated name from `argument`; `PR_GET_NAME`
/// copies the name back to it and answers its length.  Every other option is
/// `InvalidArgument`, because this build has no meaning for it.
#[cfg(target_os = "none")]
pub fn sys_prctl(option: usize, argument: usize) -> usize {
    syscall6(SYS_PRCTL, option, argument, 0, 0, 0, 0)
}

/// `sched_setaffinity(mask)`: pin the calling process to a mask of CPUs.
///
/// The mask is one bit per CPU slot.  A program pins itself: the call takes
/// no pid, which is the shape this ABI published.
#[cfg(target_os = "none")]
pub fn sys_sched_set_affinity(mask: usize) -> usize {
    syscall6(SYS_SCHED_SET_AFFINITY, mask, 0, 0, 0, 0, 0)
}

/// `sched_getaffinity()`: the mask the calling process is pinned to.
#[cfg(target_os = "none")]
pub fn sys_sched_get_affinity() -> usize {
    syscall6(SYS_SCHED_GET_AFFINITY, 0, 0, 0, 0, 0, 0)
}

/// `getpid()`: the running process's id.
#[cfg(target_os = "none")]
pub fn sys_get_pid() -> usize {
    syscall6(SYS_GET_PID, 0, 0, 0, 0, 0, 0)
}

/// `list_processes(record, length)`: how many process records the buffer
/// holds, filled from the first.
#[cfg(target_os = "none")]
pub fn sys_list_processes(record: &mut [u8]) -> usize {
    syscall6(
        SYS_LIST_PROCESSES,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `list_threads(record, length)`: one record per thread of every process.
#[cfg(target_os = "none")]
pub fn sys_list_threads(record: &mut [u8]) -> usize {
    syscall6(
        SYS_LIST_THREADS,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `thread_spawn(entry, argument, stack_top)`: a second thread in this process.
///
/// Answers the thread's id, or an error.  The stack is the caller's, and its
/// **top** is what this takes: a thread starts with its stack pointer there and
/// grows down, the same convention a program's first instruction sees.
#[cfg(target_os = "none")]
pub fn sys_thread_spawn(
    entry: extern "C" fn(usize) -> !,
    argument: usize,
    stack_top: usize,
) -> usize {
    syscall6(
        SYS_THREAD_SPAWN,
        entry as *const () as usize,
        argument,
        stack_top,
        0,
        0,
        0,
    )
}

/// `list_process_faults(record, length)`: the faults the kernel reported.
#[cfg(target_os = "none")]
pub fn sys_list_process_faults(record: &mut [u8]) -> usize {
    syscall6(
        SYS_LIST_PROCESS_FAULTS,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `getuid()`: the running process's user id.
#[cfg(target_os = "none")]
pub fn sys_get_uid() -> usize {
    syscall6(SYS_GET_UID, 0, 0, 0, 0, 0, 0)
}

/// `getgid()`: the running process's primary group.
#[cfg(target_os = "none")]
pub fn sys_get_gid() -> usize {
    syscall6(SYS_GET_GID, 0, 0, 0, 0, 0, 0)
}

/// `set_uid(uid)`: zero on a successful drop, or the error encoding.
///
/// Only a registered uid can be chosen; once lowered the process cannot
/// raise itself back.
#[cfg(target_os = "none")]
pub fn sys_set_uid(uid: usize) -> usize {
    syscall6(SYS_SET_UID, uid, 0, 0, 0, 0, 0)
}

/// `set_gid(gid)`: zero on a successful drop, or the error encoding.
#[cfg(target_os = "none")]
pub fn sys_set_gid(gid: usize) -> usize {
    syscall6(SYS_SET_GID, gid, 0, 0, 0, 0, 0)
}

/// `add_user(name, uid, gid, home)`: a new account.
#[cfg(target_os = "none")]
pub fn sys_add_user(name: &str, uid: usize, gid: usize, home: &str) -> usize {
    syscall6(
        SYS_ADD_USER,
        name.as_ptr() as usize,
        name.len(),
        uid,
        gid,
        home.as_ptr() as usize,
        home.len(),
    )
}

/// `remove_user(uid)`: the account with that uid goes.
#[cfg(target_os = "none")]
pub fn sys_remove_user(uid: usize) -> usize {
    syscall6(SYS_REMOVE_USER, uid, 0, 0, 0, 0, 0)
}

/// `set_user_password(name, password)`: the account's password stored as a
/// salt and a hash.
///
/// No call in this ABI verifies one: this stores, and nothing asks.
#[cfg(target_os = "none")]
pub fn sys_set_user_password(name: &str, password: &str) -> usize {
    syscall6(
        SYS_SET_USER_PASSWORD,
        name.as_ptr() as usize,
        name.len(),
        password.as_ptr() as usize,
        password.len(),
        0,
        0,
    )
}

/// `set_security_descriptor(path, flags, mode, uid, gid)`: a path's owner
/// and mode changed.
///
/// The flags are the ABI's three bits, each saying which field the caller
/// means to change.
#[cfg(target_os = "none")]
pub fn sys_set_security_descriptor(
    path: &str,
    flags: usize,
    mode: usize,
    uid: usize,
    gid: usize,
) -> usize {
    syscall6(
        SYS_SET_SECURITY_DESCRIPTOR,
        path.as_ptr() as usize,
        path.len(),
        flags,
        mode,
        uid,
        gid,
    )
}

/// `mq_open(key, capacity, max_message, flags)`: a descriptor naming a
/// message queue.
///
/// The flags are the shared-memory call's own: `IPC_CREAT` to create when
/// the key names none, and `IPC_PRIVATE` for a queue nobody else can find.
#[cfg(target_os = "none")]
pub fn sys_mq_open(key: i32, capacity: usize, max_message: usize, flags: usize) -> usize {
    syscall6(
        SYS_MQ_OPEN,
        key as u32 as usize,
        capacity,
        max_message,
        flags,
        0,
        0,
    )
}

/// `mq_close(descriptor)`: the descriptor returned, the queue shared on.
#[cfg(target_os = "none")]
pub fn sys_mq_close(descriptor: usize) -> usize {
    syscall6(SYS_MQ_CLOSE, descriptor, 0, 0, 0, 0, 0)
}

/// `mq_send(descriptor, message, priority)`: one message, at the back.
///
/// A full queue parks the caller until a receive makes room.  The priority
/// is zero: priorities are a meaning this queue has not taken up.
#[cfg(target_os = "none")]
pub fn sys_mq_send(descriptor: usize, message: &[u8]) -> usize {
    syscall6(
        SYS_MQ_SEND,
        descriptor,
        message.as_ptr() as usize,
        message.len(),
        0,
        0,
        0,
    )
}

/// `mq_receive(descriptor, buffer)`: the oldest message's length.
///
/// An empty queue parks the caller until a send fills it.  A buffer smaller
/// than the message is a refusal that leaves the message where it was.
#[cfg(target_os = "none")]
pub fn sys_mq_receive(descriptor: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_MQ_RECEIVE,
        descriptor,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `mq_notify(descriptor, signal, payload)`: who a send from empty tells.
///
/// A signal of zero withdraws the registration.
#[cfg(target_os = "none")]
pub fn sys_mq_notify(descriptor: usize, signal: usize, payload: usize) -> usize {
    syscall6(SYS_MQ_NOTIFY, descriptor, signal, payload, 0, 0, 0)
}

/// `mq_unlink(key, flags)`: the name removed, `IPC_RMID` the flag.
#[cfg(target_os = "none")]
pub fn sys_mq_unlink(key: i32) -> usize {
    syscall6(
        SYS_MQ_UNLINK,
        key as u32 as usize,
        abi::memory::IPC_RMID,
        0,
        0,
        0,
        0,
    )
}

/// `timer_fd(microseconds, flags)`: a descriptor naming a one-shot timer.
///
/// A non-zero duration arms the timer to fire once, that long from now; zero
/// makes a disarmed one for a caller that means to arm it through
/// `timer_settime`.  A read parks until the timer fires and answers the
/// expiry count as eight bytes.
#[cfg(target_os = "none")]
pub fn sys_timer_fd(microseconds: usize, flags: usize) -> usize {
    syscall6(SYS_TIMER_FD, microseconds, flags, 0, 0, 0, 0)
}

/// `timer_create(clock, sigevent)`: a timer that is not armed.
///
/// The clock is zero, this machine's only one, and so is the `sigevent`: an
/// expiry here is observed by reading the descriptor or by `timer_gettime`,
/// not by a signal.
#[cfg(target_os = "none")]
pub fn sys_timer_create(clock: usize, sigevent: usize) -> usize {
    syscall6(SYS_TIMER_CREATE, clock, sigevent, 0, 0, 0, 0)
}

/// `timer_settime(descriptor, microseconds, flags)`: arm, or disarm with zero.
///
/// Arming an already-armed timer replaces its deadline.  A read parked on the
/// old one looks again and parks on the new.
#[cfg(target_os = "none")]
pub fn sys_timer_settime(descriptor: usize, microseconds: usize) -> usize {
    syscall6(SYS_TIMER_SETTIME, descriptor, microseconds, 0, 0, 0, 0)
}

/// `timer_gettime(descriptor)`: the microseconds left, or zero when there is
/// nothing left to wait for.
#[cfg(target_os = "none")]
pub fn sys_timer_gettime(descriptor: usize) -> usize {
    syscall6(SYS_TIMER_GETTIME, descriptor, 0, 0, 0, 0, 0)
}

/// `timer_delete(descriptor)`: the timer ends and its descriptor is returned.
#[cfg(target_os = "none")]
pub fn sys_timer_delete(descriptor: usize) -> usize {
    syscall6(SYS_TIMER_DELETE, descriptor, 0, 0, 0, 0, 0)
}

/// `epoll_create(flags)`: a descriptor naming an epoll instance.
///
/// The flags are zero: a meaning this build has not taken up is refused
/// rather than ignored.
#[cfg(target_os = "none")]
pub fn sys_epoll_create(flags: usize) -> usize {
    syscall6(SYS_EPOLL_CREATE, flags, 0, 0, 0, 0, 0)
}

/// `epoll_ctl(epfd, operation, fd, events, data)`: the interest list changed.
///
/// The record the ABI carries, events and the caller's own data word, is
/// built here, so a caller passes the two words rather than a pointer into
/// its own memory.  A `DEL` takes no record, and the two words are ignored.
#[cfg(target_os = "none")]
pub fn sys_epoll_ctl(epfd: usize, operation: usize, fd: usize, events: u32, data: u64) -> usize {
    let mut record = [0u8; abi::epoll::EPOLL_EVENT_BYTES];
    record[abi::epoll::EPOLL_EVENT_EVENTS_OFFSET..][..4].copy_from_slice(&events.to_le_bytes());
    record[abi::epoll::EPOLL_EVENT_DATA_OFFSET..][..8].copy_from_slice(&data.to_le_bytes());
    syscall6(
        SYS_EPOLL_CTL,
        epfd,
        operation,
        fd,
        record.as_ptr() as usize,
        0,
        0,
    )
}

/// `epoll_wait(epfd, events, max, timeout_ms)`: the descriptors ready now.
///
/// `events` receives up to `max` records of the shape the record above
/// has, and the answer is how many were written.  A timeout of
/// `usize::MAX` waits for ever, zero does not wait at all, and any other
/// value is a deadline in milliseconds.
#[cfg(target_os = "none")]
pub fn sys_epoll_wait(
    epfd: usize,
    events: &mut [u8],
    max_events: usize,
    timeout_milliseconds: usize,
) -> usize {
    syscall6(
        SYS_EPOLL_WAIT,
        epfd,
        events.as_mut_ptr() as usize,
        max_events,
        timeout_milliseconds,
        0,
        0,
    )
}

/// `sleep(microseconds)`: park until the deadline, answering zero.
#[cfg(target_os = "none")]
pub fn sys_sleep(microseconds: usize) -> usize {
    syscall6(SYS_SLEEP, microseconds, 0, 0, 0, 0, 0)
}

/// `futex_wait(word, expected, timeout)`: park until woken, or the word moves.
///
/// Answers zero when the caller was woken.  A negative-shaped word is an error:
/// `WouldBlock` when the word already held another value, which is the race the
/// call exists for and the caller retries.
#[cfg(target_os = "none")]
pub fn sys_futex_wait(word: &u32, expected: u32, timeout_microseconds: usize) -> usize {
    syscall6(
        SYS_FUTEX,
        word as *const u32 as usize,
        abi::futex::FUTEX_WAIT,
        expected as usize,
        timeout_microseconds,
        0,
        0,
    )
}

/// `futex_wake(word, count)`: release up to `count` waiters on that word.
///
/// Answers how many were released, which is at most `count` and may be zero.
#[cfg(target_os = "none")]
pub fn sys_futex_wake(word: &u32, count: usize) -> usize {
    syscall6(
        SYS_FUTEX,
        word as *const u32 as usize,
        abi::futex::FUTEX_WAKE,
        count,
        0,
        0,
        0,
    )
}

/// `shm_at(identifier, address, protection)`: where the region was mapped.
///
/// `address` must be zero: the kernel chooses where a region goes, because a
/// fixed address is a program asserting a number about a space it does not own.
/// The protection word is the attach's own: `PROT_READ` always and `PROT_WRITE`
/// if the caller means to write the region.
#[cfg(target_os = "none")]
pub fn sys_shm_at(identifier: usize, address: usize, protection: usize) -> usize {
    syscall6(SYS_SHM_AT, identifier, address, protection, 0, 0, 0)
}

/// `shm_dt(address)`: zero, or an error encoding.
///
/// The address is the one `sys_shm_at` answered.  The region survives: an
/// attach is one process's mapping, and a region outlives the process that made
/// it.
#[cfg(target_os = "none")]
pub fn sys_shm_dt(address: usize) -> usize {
    syscall6(SYS_SHM_DT, address, 0, 0, 0, 0, 0)
}

/// `shm_ctl(identifier, IPC_RMID)`: mark a region destroyed.
///
/// The region goes when its last attach does, not now: freeing a region a
/// program still has mapped would take memory out from under it.
#[cfg(target_os = "none")]
pub fn sys_shm_remove(identifier: usize) -> usize {
    syscall6(SYS_SHM_CTL, identifier, SYS_SHM_COMMAND_REMOVE, 0, 0, 0, 0)
}

/// The `IPC_RMID` command word, re-exported so a program need not spell it.
pub const SYS_SHM_COMMAND_REMOVE: usize = abi::memory::IPC_RMID;
/// `IPC_CREAT`, the flag a `ShmGet` needs to make a named region.
pub const IPC_CREAT: usize = abi::memory::IPC_CREAT;
/// Unix's `IPC_PRIVATE`: a queue or a region nobody else can find by name.
pub const IPC_PRIVATE: i32 = abi::memory::IPC_PRIVATE;
/// The read protection bit, as `ShmAt` and `Mmap` take it.
pub const PROT_READ: usize = abi::memory::PROT_READ;
/// The write protection bit, as `ShmAt` and `Mmap` take it.
pub const PROT_WRITE: usize = abi::memory::PROT_WRITE;

/// `mmap(hint, length, prot, flags)`: the base address, or an error encoding.
#[cfg(target_os = "none")]
pub fn sys_mmap(hint: usize, length: usize, protection: usize, flags: usize) -> usize {
    syscall6(SYS_MMAP, hint, length, protection, flags, 0, 0)
}

/// `current_dir` into an address that may not be mapped.
///
/// The address is a word and not a slice, because a slice over a page that is
/// not there may not exist.  What a caller learns is whether the kernel admits
/// the address, which it checks before it writes.
#[cfg(target_os = "none")]
pub fn sys_current_dir_at(address: usize, length: usize) -> usize {
    syscall6(SYS_CURRENT_DIR, address, length, 0, 0, 0, 0)
}

/// `munmap(address, length)`: how many pages were taken away.
#[cfg(target_os = "none")]
pub fn sys_munmap(address: usize, length: usize) -> usize {
    syscall6(SYS_MUNMAP, address, length, 0, 0, 0, 0)
}

/// `brk(new_break)`: the break the kernel now holds.
#[cfg(target_os = "none")]
pub fn sys_brk(requested: usize) -> usize {
    syscall6(SYS_BRK, requested, 0, 0, 0, 0, 0)
}

/// `get_time_of_day(clock, record)`: zero, with the record filled.
#[cfg(target_os = "none")]
pub fn sys_get_time_of_day(clock: usize, record: &mut [u8; TIME_RECORD_BYTES]) -> usize {
    syscall6(
        SYS_GET_TIME_OF_DAY,
        clock,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
    )
}

/// `get_random(buffer)`: how many bytes were written.
#[cfg(target_os = "none")]
pub fn sys_get_random(buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_GET_RANDOM,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
        0,
    )
}

/// `system_info(selector, record)`: zero, with the record filled.
#[cfg(target_os = "none")]
pub fn sys_system_info(selector: usize, record: &mut [u8; SYSTEM_INFO_BYTES]) -> usize {
    syscall6(
        SYS_SYSTEM_INFO,
        selector,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
    )
}

/// `abi_info(record)`: zero, with the record filled.
#[cfg(target_os = "none")]
pub fn sys_abi_info(record: &mut [u8; ABI_INFO_BYTES]) -> usize {
    syscall6(
        SYS_ABI_INFO,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `network_status(record)`: zero, with the record filled, whether a card
/// is up, and the addresses it answers for.
#[cfg(target_os = "none")]
pub fn sys_network_status(record: &mut [u8; NETWORK_STATUS_BYTES]) -> usize {
    syscall6(
        SYS_NETWORK_STATUS,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `get_host_name(buffer)`: the name's length, or an error status.
///
/// A machine that was never named answers zero, which is not an error: the
/// name is empty and the caller has nothing to print.
#[cfg(target_os = "none")]
pub fn sys_get_host_name(buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_GET_HOST_NAME,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
        0,
    )
}

/// `set_host_name(name)`: zero, or an error status.
#[cfg(target_os = "none")]
pub fn sys_set_host_name(name: &str) -> usize {
    syscall6(
        SYS_SET_HOST_NAME,
        name.as_ptr() as usize,
        name.len(),
        0,
        0,
        0,
        0,
    )
}

/// `get_sock_name(descriptor, buffer)`: the record's size, or an error.
#[cfg(target_os = "none")]
pub fn sys_get_sock_name(descriptor: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_GET_SOCK_NAME,
        descriptor,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `get_peer_name(descriptor, buffer)`: the record's size, or an error.
#[cfg(target_os = "none")]
pub fn sys_get_peer_name(descriptor: usize, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_GET_PEER_NAME,
        descriptor,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
        0,
        0,
    )
}

/// `resolve_hostname(name)`: the address as one word in network order, or an
/// error status.
#[cfg(target_os = "none")]
pub fn sys_resolve_hostname(name: &str) -> usize {
    syscall6(
        SYS_RESOLVE_HOSTNAME,
        name.as_ptr() as usize,
        name.len(),
        0,
        0,
        0,
        0,
    )
}

/// `set_sock_opt(descriptor, level, name, value)`: zero, or an error status.
///
/// The value is a byte for a flag and a word for a size, which is what
/// [`abi::network`] states for each option; a caller that passes the wrong
/// width for the option it names gets `InvalidArgument` rather than a value
/// this stack read out of padding.
#[cfg(target_os = "none")]
pub fn sys_set_sock_opt(descriptor: usize, level: u32, name: u32, value: &[u8]) -> usize {
    syscall6(
        SYS_SET_SOCK_OPT,
        descriptor,
        level as usize,
        name as usize,
        value.as_ptr() as usize,
        value.len(),
        0,
    )
}

/// `get_sock_opt(descriptor, level, name, buffer)`: the bytes written, or an
/// error status.
#[cfg(target_os = "none")]
pub fn sys_get_sock_opt(descriptor: usize, level: u32, name: u32, buffer: &mut [u8]) -> usize {
    syscall6(
        SYS_GET_SOCK_OPT,
        descriptor,
        level as usize,
        name as usize,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        0,
    )
}

/// `bind_local(name)`: the listener's descriptor, or an error status.
///
/// The name is bytes and not a path: nothing resolves it through a namespace,
/// and a filesystem may hold a file of the same name.  A name is copied into
/// kernel memory, which is why its length is bounded.
#[cfg(target_os = "none")]
pub fn sys_bind_local(name: &[u8]) -> usize {
    syscall6(
        SYS_BIND_LOCAL,
        name.as_ptr() as usize,
        name.len(),
        0,
        0,
        0,
        0,
    )
}

/// `connect_local(name)`: the connection's descriptor, or an error status.
#[cfg(target_os = "none")]
pub fn sys_connect_local(name: &[u8]) -> usize {
    syscall6(
        SYS_CONNECT_LOCAL,
        name.as_ptr() as usize,
        name.len(),
        0,
        0,
        0,
        0,
    )
}

/// `accept_local(listener)`: the accepted connection's descriptor, or an error
/// status.  Parks until a connect arrives, which is the kernel's business and
/// not this wrapper's.
#[cfg(target_os = "none")]
pub fn sys_accept_local(listener: usize) -> usize {
    syscall6(SYS_ACCEPT_LOCAL, listener, 0, 0, 0, 0, 0)
}

/// `create_raw_socket(protocol)`: the descriptor, or an error status.
///
/// The protocol is the IP header's own number, so a program implementing a
/// protocol this stack does not have names it the way the wire does.
#[cfg(target_os = "none")]
pub fn sys_create_raw_socket(protocol: u8) -> usize {
    syscall6(SYS_CREATE_RAW_SOCKET, protocol as usize, 0, 0, 0, 0, 0)
}

/// `send_raw_packet(descriptor, destination, payload)`: the bytes sent, or an
/// error status.
///
/// `destination` is the four-byte address packed by
/// [`abi::network::pack_address`], and the width the call states is four, which
/// is the family this build's raw send composes a header for.
#[cfg(target_os = "none")]
pub fn sys_send_raw_packet(descriptor: usize, destination: usize, payload: &[u8]) -> usize {
    syscall6(
        SYS_SEND_RAW_PACKET,
        descriptor,
        destination,
        4,
        payload.as_ptr() as usize,
        payload.len(),
        0,
    )
}

/// `recv_raw_packet(descriptor, buffer, sender)`: the bytes written, or an
/// error status.
///
/// `sender` is four bytes, the width of an IPv4 source this build's receive
/// reports; the call's length word doubles as that width and is checked
/// against the width of the address it writes.
#[cfg(target_os = "none")]
pub fn sys_recv_raw_packet(descriptor: usize, buffer: &mut [u8], sender: &mut [u8; 4]) -> usize {
    syscall6(
        SYS_RECV_RAW_PACKET,
        descriptor,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        sender.as_mut_ptr() as usize,
        sender.len(),
        0,
    )
}

/// `ipv6_status(record)`: zero, with the record filled, the interface's
/// link-local address, whether a router configured a global one, and how
/// many neighbours its cache holds.
#[cfg(target_os = "none")]
pub fn sys_ipv6_status(record: &mut [u8; IPV6_STATUS_BYTES]) -> usize {
    syscall6(
        SYS_IPV6_STATUS,
        record.as_mut_ptr() as usize,
        record.len(),
        0,
        0,
        0,
        0,
    )
}

/// `bind_udp(port)`: the descriptor the datagram calls carry back.
#[cfg(target_os = "none")]
pub fn sys_bind_udp(port: usize) -> usize {
    syscall6(SYS_BIND_UDP, port, 0, 0, 0, 0, 0)
}

/// `send_to_udp(descriptor, destination, buffer, port)`: the bytes accepted.
///
/// The destination is four bytes packed into one word by
/// [`user_abi::pack_address`](abi::network::pack_address), the wire's own
/// byte order, because a syscall argument is a word, and an address that
/// crossed as a pointer would be an address this program has no reason to
/// hold.
#[cfg(target_os = "none")]
pub fn sys_send_to_udp(descriptor: usize, destination: usize, buffer: &[u8], port: usize) -> usize {
    syscall6(
        SYS_SEND_TO_UDP,
        descriptor,
        destination,
        buffer.as_ptr() as usize,
        buffer.len(),
        port,
        0,
    )
}

/// `send_to_udp6(descriptor, destination, buffer, port)`: the bytes sent to an
/// IPv6 destination.
///
/// The same number and the same slots as `sys_send_to_udp`; what differs is
/// that `a1` is a pointer to the sixteen-byte address and `a5` carries
/// [`NETWORK_FLAG_IPV6`](abi::network::NETWORK_FLAG_IPV6).  A program that
/// calls the IPv4 form keeps passing zero, which is the whole of what makes
/// this additive.
#[cfg(target_os = "none")]
pub fn sys_send_to_udp6(
    descriptor: usize,
    destination: &[u8; 16],
    buffer: &[u8],
    port: usize,
) -> usize {
    syscall6(
        SYS_SEND_TO_UDP,
        descriptor,
        destination.as_ptr() as usize,
        buffer.as_ptr() as usize,
        buffer.len(),
        port,
        abi::network::NETWORK_FLAG_IPV6,
    )
}

/// `recv_from_udp(descriptor, buffer, sender)`: the bytes received, with
/// `sender` filled by the sender record the ABI defines.  Blocks until a
/// datagram arrives.
#[cfg(target_os = "none")]
pub fn sys_recv_from_udp(
    descriptor: usize,
    buffer: &mut [u8],
    sender: &mut [u8; UDP_SENDER_RECORD_BYTES],
) -> usize {
    syscall6(
        SYS_RECV_FROM_UDP,
        descriptor,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        sender.as_mut_ptr() as usize,
        sender.len(),
        0,
    )
}

/// `recv_from_udp6(descriptor, buffer, sender)`: a datagram whose sender may
/// be an IPv6 address.
///
/// The same number as `sys_recv_from_udp`, with the flag set: `a4` names the
/// wider record's length, which is what the kernel checks before it writes.
#[cfg(target_os = "none")]
pub fn sys_recv_from_udp6(
    descriptor: usize,
    buffer: &mut [u8],
    sender: &mut [u8; UDP_SENDER6_RECORD_BYTES],
) -> usize {
    syscall6(
        SYS_RECV_FROM_UDP,
        descriptor,
        buffer.as_mut_ptr() as usize,
        buffer.len(),
        sender.as_mut_ptr() as usize,
        sender.len(),
        abi::network::NETWORK_FLAG_IPV6,
    )
}

/// `listen_tcp(port)`: the descriptor the accept is called on.
#[cfg(target_os = "none")]
pub fn sys_listen_tcp(port: usize) -> usize {
    syscall6(SYS_LISTEN_TCP, port, 0, 0, 0, 0, 0)
}

/// `connect_tcp(destination, port)`: the descriptor the stream is read and
/// written through.  The destination is packed the way `send_to_udp`'s is.
#[cfg(target_os = "none")]
pub fn sys_connect_tcp(destination: usize, port: usize) -> usize {
    syscall6(SYS_CONNECT_TCP, destination, port, 0, 0, 0, 0)
}

/// `connect_tcp6(destination, port)`: a stream to an IPv6 peer.
///
/// The same number as `sys_connect_tcp`, with `a0` a pointer to sixteen bytes
/// instead of a packed word and `a2` carrying the flag.
#[cfg(target_os = "none")]
pub fn sys_connect_tcp6(destination: &[u8; 16], port: usize) -> usize {
    syscall6(
        SYS_CONNECT_TCP,
        destination.as_ptr() as usize,
        port,
        abi::network::NETWORK_FLAG_IPV6,
        0,
        0,
        0,
    )
}

/// `accept_tcp(listener)`: the descriptor of one stream from the listener's
/// pending list.  Blocks until a client's handshake opens one.
#[cfg(target_os = "none")]
pub fn sys_accept_tcp(listener: usize) -> usize {
    syscall6(SYS_ACCEPT_TCP, listener, 0, 0, 0, 0, 0)
}

/// An IPv4 address packed into one word, the first byte in the highest byte
/// of the low word: `10.0.2.2` is `0x0A000202`.
pub use abi::network::pack_address;

/// Whether a syscall's answer is the ABI's error encoding.
///
/// The ABI encodes an error as a word with its high bit set, which is the one
/// test a program needs: a successful answer is a small positive number, a
/// descriptor, a count, an address inside the user window.
#[cfg(target_os = "none")]
pub const fn is_error(answer: usize) -> bool {
    answer & (1 << (usize::BITS - 1)) != 0
}

/// End the program because a step did not do what it was told.
///
/// Any answer the caller cannot use ends it here, with a status the boot's
/// exit line shows as not the program's ordinary byte, which is how a
/// broken step turns the gate red instead of the program printing something
/// plausible and carrying on over a hole.  Which step broke is the kernel
/// log's to say: every call's answer is printed beside the mechanism that
/// served it.
#[cfg(target_os = "none")]
pub fn insist(answer: usize) -> usize {
    if is_error(answer) {
        sys_exit(200);
    }
    answer
}

#[cfg(test)]
mod tests {
    //! The frozen numbers, from the program's side.
    //!
    //! Deriving the constants from `abi` makes a rename there a compile error
    //! here; what a derivation cannot pin is the *value*.  A number a program
    //! hard-codes is a number these constants have to keep being, the frozen
    //! range's own rule, `0..=120` (`docs/fmts/syscall-abi.md`), and these
    //! literals are the guard.  `cargo test -p user_abi` runs them on a host,
    //! with no kernel involved.

    use super::SYS_BRK;
    use super::SYS_CLOSE;
    use super::SYS_MMAP;
    use super::SYS_OPEN;
    use super::SYS_READ;
    use super::SYS_WRITE;

    /// The frozen range's boundary, from the program's side: a number a
    /// program hard-codes is a number these constants have to keep being.
    #[test]
    fn the_frozen_numbers_this_crate_carries_have_not_moved() {
        assert_eq!(SYS_OPEN, 2);
        assert_eq!(SYS_READ, 5);
        assert_eq!(SYS_WRITE, 6);
        assert_eq!(SYS_CLOSE, 7);
        assert_eq!(SYS_MMAP, 67);
        assert_eq!(SYS_BRK, 92);
        assert_eq!(abi::SyscallNumber::EpollWait as usize, 120);
    }
}
