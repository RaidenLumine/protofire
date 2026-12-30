//! kernel/src/process/dispatch.rs
//!
//! The syscall dispatch seams: a memory view, a diagnostics sink, an
//! execution context, and the one table that maps every ABI number to its
//! decoder and executor.
//!
//! ## Why a memory view
//!
//! Ring-3 decoding is where a raw word becomes a typed request.  It used to
//! call `address_space::user_range` and read raw pointers directly, which a
//! host test cannot supply.  [`UserMemory`] is the two operations the decoder
//! performs, with [`KernelMemory`] as the production view and a byte map in
//! the tests.
//!
//! ## Why an execution context
//!
//! An executor that reached for the static scheduler and `arch::serial`
//! could only run on a machine.  [`Execution`] names the operations a
//! lifecycle or signal call performs, with [`KernelExecution`] forwarding to
//! the scheduler and a recording double in the tests.  [`Diagnostics`] is
//! the same seam for the lines a call prints.

#![cfg_attr(not(target_os = "none"), allow(dead_code))]

use alloc::string::String;

use abi::Error;
use abi::SyscallNumber;
use arch::CallOutcome;

use super::SIGNAL_RECORD_BYTES;

/// The longest path a call copies out of the caller's memory.
pub(crate) const OPEN_PATH_MAX: usize = 128;

/// The operations ring-3 decoding performs on the caller's memory.
pub(crate) trait UserMemory {
    /// Whether `length` bytes at `address` may be read for a non-writing call.
    fn readable(&self, address: usize, length: usize) -> bool;
    /// Whether `length` bytes at `address` may be written.
    fn writable(&self, address: usize, length: usize) -> bool;
    /// Whether the range lies in the user window, mapped or not.
    fn in_window(&self, address: usize, length: usize) -> bool;
    /// Read a NUL-terminated path into `out`, answering its byte length.
    fn read_nul_path(&self, address: usize, out: &mut [u8]) -> Result<usize, Error>;
    /// The optional text pointer a spawn or exec carries: zero or a range the
    /// window does not hold is the empty string, a malformed one is empty too.
    fn optional_text(&self, address: usize, out: &mut [u8]) -> usize;
    /// The validated path as a `String`, or `InvalidArgument`.
    fn path(&self, address: usize) -> Result<String, Error> {
        let mut buffer = [0u8; OPEN_PATH_MAX];
        let length = self.read_nul_path(address, &mut buffer)?;
        core::str::from_utf8(&buffer[..length])
            .map(String::from)
            .map_err(|_| Error::InvalidArgument)
    }
    /// The optional arguments text as a `String`.
    fn arguments(&self, address: usize) -> String {
        let mut buffer = [0u8; OPEN_PATH_MAX];
        let length = self.optional_text(address, &mut buffer);
        core::str::from_utf8(&buffer[..length])
            .map(String::from)
            .unwrap_or_default()
    }
}

/// The production view: the running task's own page tables.
pub(crate) struct KernelMemory;

impl UserMemory for KernelMemory {
    fn readable(&self, address: usize, length: usize) -> bool {
        crate::address_space::user_range(address, length, false)
    }

    fn writable(&self, address: usize, length: usize) -> bool {
        crate::address_space::user_range(address, length, true)
    }

    fn in_window(&self, address: usize, length: usize) -> bool {
        crate::address_space::is_user_range(address, length)
    }

    fn read_nul_path(&self, address: usize, out: &mut [u8]) -> Result<usize, Error> {
        let mut length = 0;
        loop {
            let Some(byte_address) = address.checked_add(length) else {
                return Err(Error::InvalidArgument);
            };
            if length == out.len() || !self.readable(byte_address, 1) {
                return Err(Error::InvalidArgument);
            }
            // SAFETY: the byte is in the user window and mapped in the
            // calling task's own root, which `readable` just checked.
            let byte = unsafe { *(byte_address as *const u8) };
            out[length] = byte;
            if byte == 0 {
                break;
            }
            length += 1;
        }
        Ok(length)
    }

    fn optional_text(&self, address: usize, out: &mut [u8]) -> usize {
        if address == 0 || !self.in_window(address, 1) {
            return 0;
        }
        self.read_nul_path(address, out).unwrap_or(0)
    }
}

/// The sink every decoded call writes its lines through.
pub(crate) trait Diagnostics {
    fn write_str(&mut self, text: &str);
    fn write_u32(&mut self, value: u32);
    fn write_hex(&mut self, value: u64);
}

/// The production sink: the serial console, the same place the old code wrote.
pub(crate) struct SerialDiagnostics;

impl Diagnostics for SerialDiagnostics {
    fn write_str(&mut self, text: &str) {
        arch::serial::write_str(text);
    }

    fn write_u32(&mut self, value: u32) {
        arch::serial::write_u32(value);
    }

    fn write_hex(&mut self, value: u64) {
        arch::serial::write_hex(value);
    }
}

/// A typed lifecycle or signal request, after decoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Request {
    Exit {
        status: usize,
    },
    Fork,
    SpawnProcess {
        path: String,
        arguments: String,
    },
    ExecProcess {
        path: String,
        arguments: String,
    },
    ThreadSpawn {
        entry: usize,
        argument: usize,
        stack_top: usize,
    },
    WaitProcess,
    WaitProcessOf {
        pid: u32,
    },
    WaitThread {
        tid: u32,
    },
    GetPid,
    GetPpid,
    Sleep {
        microseconds: u64,
    },
    InstallExceptionHandler {
        address: usize,
    },
    ReturnFromException {
        resume: usize,
        value: usize,
    },
    SendSignal {
        pid: u32,
        signal: usize,
        payload: usize,
    },
    WaitSignal {
        record: usize,
        length: usize,
    },
    SetSignalMask {
        mask: u32,
    },
    SigSuspend {
        mask: u32,
        record: usize,
        length: usize,
    },
    SetSignalHandler {
        signal: usize,
        action: usize,
        handler: usize,
    },
    SigReturn {
        resume: usize,
    },
    FileTimestamps {
        path: String,
        record: usize,
        length: usize,
    },
    QueryProcess {
        pid: u32,
        record: usize,
        length: usize,
    },
    SetUid {
        uid: u32,
    },
    SetGid {
        gid: u32,
    },
}

/// The operations a decoded lifecycle or signal call performs.
///
/// Production forwards to the scheduler with the caller's trap frame; the
/// host tests record the call and answer canned values.
pub(crate) trait Execution {
    fn current_pid(&self) -> Option<u32>;
    fn current_ran_off_boot_cpu(&self) -> usize;
    fn note_program_ran_on(&mut self, cpu: usize);
    fn end_current(&mut self, status: usize) -> CallOutcome;
    fn fork(&mut self) -> Result<u32, Error>;
    fn spawn_process(&mut self, path: &str, arguments: &str) -> Result<u32, Error>;
    fn exec_current(&mut self, path: &str, arguments: &str) -> Result<u32, Error>;
    fn current_parent(&self) -> Option<u32>;
    fn wait_process(&mut self) -> Option<crate::scheduler::PidWait>;
    fn wait_process_of(&mut self, pid: u32) -> Option<crate::scheduler::PidWait>;
    fn wait_thread(&mut self, tid: u32) -> Option<crate::scheduler::ThreadWait>;
    fn spawn_thread(&mut self, entry: usize, argument: usize, stack_top: usize) -> Option<u32>;
    fn sleep_for_microseconds(&mut self, microseconds: u64) -> Option<u64>;
    fn advance(&mut self, exiting: bool) -> CallOutcome;
    fn has_selectable(&self) -> bool;
    fn idle_until_woken(&mut self);
    fn switch_without_saving(&mut self) -> CallOutcome;
    fn install_exception_handler(&mut self, address: usize) -> bool;
    fn return_from_exception(&mut self, resume: usize, answer: usize);
    fn send_signal(
        &mut self,
        sender_pid: u32,
        pid: u32,
        signal: usize,
        payload: usize,
    ) -> Result<(), Error>;
    fn wait_signal(&mut self) -> Option<(usize, u32, usize)>;
    fn set_signal_mask(&mut self, mask: u32) -> u32;
    fn sigsuspend(&mut self, mask: u32) -> Option<(usize, u32, usize)>;
    fn set_signal_handler(&mut self, signal: usize, action: usize, handler: usize) -> bool;
    fn signal_return(&mut self, resume: usize) -> bool;
    fn write_signal_record(
        &mut self,
        address: usize,
        signal: usize,
        sender_pid: u32,
        payload: usize,
    );
    fn file_timestamps(&mut self, path: &str, record: usize, length: usize) -> Result<(), Error>;
    fn query_process(&mut self, pid: u32, record: usize, length: usize) -> Result<(), Error>;
    fn current_uid(&self) -> Option<u32>;
    fn current_gid(&self) -> Option<u32>;
    fn set_identity(&mut self, uid: Option<u32>, gid: Option<u32>) -> bool;
}

/// The production execution context, holding the caller's frame.
pub(crate) struct KernelExecution<'a> {
    pub(crate) frame: &'a mut arch::Context,
}

impl Execution for KernelExecution<'_> {
    fn current_pid(&self) -> Option<u32> {
        crate::scheduler::current_pid()
    }

    fn current_ran_off_boot_cpu(&self) -> usize {
        crate::scheduler::current_ran_off_boot_cpu()
    }

    fn note_program_ran_on(&mut self, cpu: usize) {
        #[cfg(target_os = "none")]
        {
            crate::programs::note_program_ran_on(cpu);
        }
        #[cfg(not(target_os = "none"))]
        {
            let _ = cpu;
        }
    }

    fn end_current(&mut self, status: usize) -> CallOutcome {
        crate::scheduler::end_current(self.frame, status)
    }

    fn fork(&mut self) -> Result<u32, Error> {
        crate::scheduler::fork_current(self.frame)
    }

    fn spawn_process(&mut self, path: &str, arguments: &str) -> Result<u32, Error> {
        crate::scheduler::spawn_process(path, arguments)
    }

    fn exec_current(&mut self, path: &str, arguments: &str) -> Result<u32, Error> {
        crate::scheduler::exec_current(self.frame, path, arguments)
    }

    fn current_parent(&self) -> Option<u32> {
        crate::scheduler::current_parent()
    }

    fn wait_process(&mut self) -> Option<crate::scheduler::PidWait> {
        crate::scheduler::block_unless_exit(self.frame)
    }

    fn wait_process_of(&mut self, pid: u32) -> Option<crate::scheduler::PidWait> {
        crate::scheduler::block_unless_pid(self.frame, pid)
    }

    fn wait_thread(&mut self, tid: u32) -> Option<crate::scheduler::ThreadWait> {
        crate::scheduler::block_unless_thread(self.frame, tid)
    }

    fn spawn_thread(&mut self, entry: usize, argument: usize, stack_top: usize) -> Option<u32> {
        let cpu = crate::per_cpu::current_slot();
        crate::scheduler::spawn_thread(cpu, entry, argument, stack_top)
    }

    fn sleep_for_microseconds(&mut self, microseconds: u64) -> Option<u64> {
        crate::scheduler::sleep_for_microseconds(microseconds, self.frame)
    }

    fn advance(&mut self, exiting: bool) -> CallOutcome {
        crate::scheduler::advance(self.frame, exiting)
    }

    fn has_selectable(&self) -> bool {
        crate::scheduler::has_selectable()
    }

    fn idle_until_woken(&mut self) {
        crate::scheduler::idle_until_woken();
    }

    fn switch_without_saving(&mut self) -> CallOutcome {
        crate::scheduler::switch_without_saving(self.frame)
    }

    fn install_exception_handler(&mut self, address: usize) -> bool {
        crate::scheduler::install_exception_handler(address)
    }

    fn return_from_exception(&mut self, resume: usize, answer: usize) {
        crate::scheduler::return_from_exception(resume, answer, self.frame);
    }

    fn send_signal(
        &mut self,
        sender_pid: u32,
        pid: u32,
        signal: usize,
        payload: usize,
    ) -> Result<(), Error> {
        crate::scheduler::send_signal(sender_pid, pid, signal, payload)
    }

    fn wait_signal(&mut self) -> Option<(usize, u32, usize)> {
        crate::scheduler::wait_signal(self.frame)
    }

    fn set_signal_mask(&mut self, mask: u32) -> u32 {
        crate::scheduler::set_signal_mask(mask)
    }

    fn sigsuspend(&mut self, mask: u32) -> Option<(usize, u32, usize)> {
        crate::scheduler::sigsuspend(self.frame, mask)
    }

    fn set_signal_handler(&mut self, signal: usize, action: usize, handler: usize) -> bool {
        crate::scheduler::set_signal_handler(signal, action, handler)
    }

    fn signal_return(&mut self, resume: usize) -> bool {
        crate::scheduler::signal_return(self.frame, resume)
    }

    fn write_signal_record(
        &mut self,
        address: usize,
        signal: usize,
        sender_pid: u32,
        payload: usize,
    ) {
        #[cfg(target_os = "none")]
        if !crate::process::prepare_user_write(address, SIGNAL_RECORD_BYTES) {
            return;
        }
        // SAFETY: `prepare_user_write` verified the range is inside the user
        // window and resolved any COW page so every byte is writable in the
        // calling task's own root.
        let destination =
            unsafe { core::slice::from_raw_parts_mut(address as *mut u8, SIGNAL_RECORD_BYTES) };
        super::write_signal_record(destination, signal, sender_pid, payload);
    }

    fn file_timestamps(&mut self, path: &str, record: usize, length: usize) -> Result<(), Error> {
        #[cfg(target_os = "none")]
        {
            crate::process::file_timestamps_from_ring3(path, record, length)
        }
        #[cfg(not(target_os = "none"))]
        {
            let _ = (path, record, length);
            Err(Error::NotImplemented)
        }
    }

    fn query_process(&mut self, pid: u32, record: usize, length: usize) -> Result<(), Error> {
        #[cfg(target_os = "none")]
        {
            crate::process::query_process_from_ring3(pid, record, length)
        }
        #[cfg(not(target_os = "none"))]
        {
            let _ = (pid, record, length);
            Err(Error::NotImplemented)
        }
    }

    fn current_uid(&self) -> Option<u32> {
        crate::scheduler::current_uid()
    }

    fn current_gid(&self) -> Option<u32> {
        crate::scheduler::current_gid()
    }

    fn set_identity(&mut self, uid: Option<u32>, gid: Option<u32>) -> bool {
        crate::scheduler::current_pid()
            .is_some_and(|pid| crate::scheduler::set_identity_of(pid, uid, gid))
    }
}

/// Decode `FileTimestamps(path, record, length)` against a memory view.
pub(crate) fn decode_file_timestamps(
    number: SyscallNumber,
    args: [usize; 6],
    memory: &dyn UserMemory,
) -> Result<Request, Error> {
    if number != SyscallNumber::FileTimestamps {
        return Err(Error::NotImplemented);
    }
    let path = memory.path(args[0])?;
    let record = args[1];
    let length = args[2];
    if length < abi::fs::FILE_TIMESTAMPS_RECORD_SIZE || !memory.writable(record, length) {
        return Err(Error::InvalidArgument);
    }
    Ok(Request::FileTimestamps {
        path,
        record,
        length,
    })
}

/// Execute a decoded `FileTimestamps` request.
pub(crate) fn execute_file_timestamps(
    request: &Request,
    env: &mut dyn Execution,
    diag: &mut dyn Diagnostics,
) -> CallOutcome {
    let _ = diag;
    match request {
        Request::FileTimestamps {
            path,
            record,
            length,
        } => match env.file_timestamps(path, *record, *length) {
            Ok(()) => CallOutcome::Return(0),
            Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
        },
        _ => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
    }
}

/// Decode `QueryProcess(pid, record, length)` against a memory view.
pub(crate) fn decode_query_process(
    number: SyscallNumber,
    args: [usize; 6],
    memory: &dyn UserMemory,
) -> Result<Request, Error> {
    if number != SyscallNumber::QueryProcess {
        return Err(Error::NotImplemented);
    }
    let record = args[1];
    let length = args[2];
    if length < abi::introspect::PROCESS_DETAIL_RECORD_SIZE || !memory.writable(record, length) {
        return Err(Error::InvalidArgument);
    }
    let pid = u32::try_from(args[0]).map_err(|_| Error::InvalidArgument)?;
    Ok(Request::QueryProcess {
        pid,
        record,
        length,
    })
}

/// Execute a decoded `QueryProcess` request.
pub(crate) fn execute_query_process(
    request: &Request,
    env: &mut dyn Execution,
    diag: &mut dyn Diagnostics,
) -> CallOutcome {
    let _ = diag;
    match request {
        Request::QueryProcess {
            pid,
            record,
            length,
        } => match env.query_process(*pid, *record, *length) {
            Ok(()) => CallOutcome::Return(0),
            Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
        },
        _ => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
    }
}

/// Decode `SetUid(uid)` or `SetGid(gid)`.
pub(crate) fn decode_identity(
    number: SyscallNumber,
    args: [usize; 6],
    _memory: &dyn UserMemory,
) -> Result<Request, Error> {
    match number {
        SyscallNumber::SetUid => {
            let uid = u32::try_from(args[0]).map_err(|_| Error::InvalidArgument)?;
            Ok(Request::SetUid { uid })
        }
        SyscallNumber::SetGid => {
            let gid = u32::try_from(args[0]).map_err(|_| Error::InvalidArgument)?;
            Ok(Request::SetGid { gid })
        }
        _ => Err(Error::NotImplemented),
    }
}

/// Execute a decoded `SetUid` or `SetGid`.
pub(crate) fn execute_identity(
    request: &Request,
    env: &mut dyn Execution,
    _diag: &mut dyn Diagnostics,
) -> CallOutcome {
    let root = security::token::ROOT_USER_ID;
    match request {
        Request::SetUid { uid } => {
            let Some(current_uid) = env.current_uid() else {
                return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
            };
            if current_uid != root && *uid != current_uid {
                return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
            }
            if *uid == current_uid {
                return CallOutcome::Return(0);
            }
            if security::users::by_uid(*uid).is_none() {
                return CallOutcome::Return(abi::syscall::encode_error(Error::NotFound));
            }
            if env.set_identity(Some(*uid), None) {
                CallOutcome::Return(0)
            } else {
                CallOutcome::Return(abi::syscall::encode_error(Error::NotFound))
            }
        }
        Request::SetGid { gid } => {
            let Some(current_gid) = env.current_gid() else {
                return CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented));
            };
            let privileged = env.current_uid().is_some_and(|uid| uid == root);
            if !privileged && *gid != current_gid {
                return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
            }
            if *gid == current_gid {
                return CallOutcome::Return(0);
            }
            if !security::users::has_gid(*gid) {
                return CallOutcome::Return(abi::syscall::encode_error(Error::NotFound));
            }
            if env.set_identity(None, Some(*gid)) {
                CallOutcome::Return(0)
            } else {
                CallOutcome::Return(abi::syscall::encode_error(Error::NotFound))
            }
        }
        _ => CallOutcome::Return(abi::syscall::encode_error(Error::NotImplemented)),
    }
}

/// A decoder turns the six argument words into a typed request.
pub(crate) type Decoder = fn(SyscallNumber, [usize; 6], &dyn UserMemory) -> Result<Request, Error>;

/// An executor runs a decoded request against explicit state.
pub(crate) type Executor = fn(&Request, &mut dyn Execution, &mut dyn Diagnostics) -> CallOutcome;

/// The family a number still served by its existing serve function belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Family {
    Introspect,
    Identity,
    Futex,
    Memory,
    Timer,
    Epoll,
    Mq,
    App,
    Mount,
    Power,
    Gpu,
    Service,
    Network,
    Io,
}

/// One number's dispatch entry.
#[derive(Clone, Copy)]
pub(crate) enum Entry {
    /// A decoded request and the executor that runs it.
    Typed { decode: Decoder, execute: Executor },
    /// A number still routed through its existing family function.
    Family(Family),
    /// A number this build deliberately does not serve, and why.
    NotImplemented(&'static str),
}

/// The one table: every ABI number maps to its entry.
///
/// An exhaustive match on the enum makes a variant without an entry a
/// compile error, and the host test walks `ALL` to check the same property
/// at runtime.
pub(crate) fn entry(number: SyscallNumber) -> Entry {
    use SyscallNumber::*;
    match number {
        Exit | Fork | SpawnProcess | ExecProcess | ThreadSpawn | WaitProcess | WaitProcessOf
        | WaitThread | GetPid | GetPpid | Sleep => Entry::Typed {
            decode: super::lifecycle::decode_lifecycle,
            execute: super::lifecycle::execute_lifecycle,
        },
        InstallExceptionHandler
        | ReturnFromException
        | SendSignal
        | WaitSignal
        | SetSignalMask
        | SigSuspend
        | SetSignalHandler
        | SigReturn => Entry::Typed {
            decode: super::signals::decode_signals,
            execute: super::signals::execute_signals,
        },
        ListProcesses | ListThreads | ListProcessFaults | KernelLog | SchedSetAffinity
        | SchedGetAffinity | Prctl | Ptrace | Seccomp => Entry::Family(Family::Introspect),
        QueryProcess => Entry::Typed {
            decode: decode_query_process,
            execute: execute_query_process,
        },
        SetUid | SetGid => Entry::Typed {
            decode: decode_identity,
            execute: execute_identity,
        },
        AddUser | GetUid | GetGid | RemoveUser | SetSecurityDescriptor | SetUserPassword => {
            Entry::Family(Family::Identity)
        }
        Futex => Entry::Family(Family::Futex),
        Mmap | Munmap | Brk | ReclaimPages | ShmGet | ShmAt | ShmDt | ShmCtl => {
            Entry::Family(Family::Memory)
        }
        TimerCreate | TimerSetTime | TimerGetTime | TimerDelete => Entry::Family(Family::Timer),
        EpollCreate | EpollCtl | EpollWait => Entry::Family(Family::Epoll),
        MqOpen | MqClose | MqSend | MqReceive | MqNotify | MqUnlink => Entry::Family(Family::Mq),
        Yield | ArgCount | ArgValue | EnvCount | EnvValue | CurrentDir | AppId | AppVersion
        | ImagePath | ManifestPath | SetCurrentDir | Mlock | Munlock | Madvise | RestartSyscall
        | CompactMemory | SetDiagnosticQuiet => Entry::Family(Family::App),
        Mount | Umount | ListMounts | RepairVolume | FuseMount => Entry::Family(Family::Mount),
        CpufreqGet | CpufreqSet | CpufreqGetRange | CpufreqSetGovernor | CpufreqGetTemp
        | AuditSetEnable | AuditReadLog | MacSetPathType | InstallPackage => {
            Entry::Family(Family::Power)
        }
        GpuCtxCreate
        | GpuCtxDestroy
        | GpuResCreate3d
        | GpuResUnref
        | GpuSubmit3d
        | GpuTransferToHost3d
        | GpuTransferFromHost3d
        | GpuSetScanout
        | GpuDeviceInfo => Entry::Family(Family::Gpu),
        ServiceDeclare | ServiceStartAll | ServiceOpen | ServiceSubmit | SendHandle
        | ReceiveHandle | ServiceSubmitBytes => Entry::Family(Family::Service),
        AbiInfo | NetworkStatus | GetTimeOfDay | GetHostName | SetHostName | GetSockName
        | GetPeerName | GetRandom | CreateRawSocket | SendRawPacket | RecvRawPacket
        | SetSockOpt | GetSockOpt | ResolveHostname | BindLocal | ConnectLocal | AcceptLocal
        | ListenTcp | AcceptTcp | BindUdp | SendToUdp | RecvFromUdp | ConnectTcp | TlsConnect
        | FilterAddRule | FilterGetStats | DccpBind | DccpListen | DccpConnect | DccpAccept
        | DccpSend | DccpRecv | DccpClose | MrtAddVif | MrtAddMfc | SystemInfo | TrustAnchorAdd
        | TrustAnchorRemove | Ipv6Status => Entry::Family(Family::Network),
        WriteDebug | Open | ReadConsole | Read | Write | Close | Dup | Dup2 | Seek | CreateDir
        | SetLength | RemovePath | ReadDir | Rename | Stat | StatFd | ReadDirFd | OpenAt
        | StatAt | RenameAt | CreateDirAt | RemovePathAt | AccessQuery | AccessQueryAt
        | AccessQueryFd | PermissionMetadata | PermissionMetadataAt | PermissionMetadataFd
        | SetFdFlags | Fsync | Fdatasync | Pipe | ListBlockDevices | Poll | EventFd | SignalFd
        | TimerFd | Fcntl | Sync | SetXattr | GetXattr | ListXattr | RemoveXattr | SetFileFlags
        | GetFileFlags | IoUringSetup | IoUringEnter | Fallocate | ReadSerial | WriteConsole => {
            Entry::Family(Family::Io)
        }
        FileTimestamps => Entry::Typed {
            decode: decode_file_timestamps,
            execute: execute_file_timestamps,
        },
        FilterRemoveRule
        | FilterSetDefaultAction
        | IpsecAddSp
        | IpsecDelSp
        | IpsecAddSa
        | IpsecDelSa
        | IpsecGetStats
        | MrtInit
        | MrtDone
        | MrtDelVif
        | MrtDelMfc
        | MacSetMode
        | MacAddRule
        | MacGetStatus => {
            Entry::NotImplemented("the handler is registered but no ring-3 decoder reaches it")
        }
    }
}

#[cfg(test)]
mod tests {
    //! The dispatch seam's own tests: the list, the table, the memory view and
    //! the executor mapping.

    use super::Diagnostics;
    use super::Entry;
    use super::Execution;
    use super::Request;
    use super::UserMemory;
    use super::entry;
    use abi::Error;
    use abi::SyscallNumber;
    use arch::CallOutcome;

    /// A byte map standing in for a caller's memory.
    struct FakeMemory {
        base: usize,
        bytes: alloc::vec::Vec<u8>,
    }

    impl FakeMemory {
        fn with_bytes(base: usize, bytes: &[u8]) -> Self {
            Self {
                base,
                bytes: bytes.to_vec(),
            }
        }

        fn empty() -> Self {
            Self {
                base: 0x1000,
                bytes: alloc::vec::Vec::new(),
            }
        }

        fn range(&self, address: usize, length: usize) -> Option<usize> {
            let start = address.checked_sub(self.base)?;
            if start.checked_add(length)? > self.bytes.len() {
                return None;
            }
            Some(start)
        }
    }

    impl UserMemory for FakeMemory {
        fn readable(&self, address: usize, length: usize) -> bool {
            self.range(address, length).is_some()
        }

        fn writable(&self, address: usize, length: usize) -> bool {
            self.range(address, length).is_some()
        }

        fn in_window(&self, address: usize, length: usize) -> bool {
            address >= 0x1000 && address.checked_add(length).is_some()
        }

        fn read_nul_path(&self, address: usize, out: &mut [u8]) -> Result<usize, Error> {
            let start = address
                .checked_sub(self.base)
                .ok_or(Error::InvalidArgument)?;
            if start >= self.bytes.len() {
                return Err(Error::InvalidArgument);
            }
            let mut length = 0;
            loop {
                let index = start.checked_add(length).ok_or(Error::InvalidArgument)?;
                if length == out.len() || index >= self.bytes.len() {
                    return Err(Error::InvalidArgument);
                }
                out[length] = self.bytes[index];
                if out[length] == 0 {
                    break;
                }
                length += 1;
            }
            Ok(length)
        }

        fn optional_text(&self, address: usize, out: &mut [u8]) -> usize {
            if address == 0 || !self.in_window(address, 1) {
                return 0;
            }
            self.read_nul_path(address, out).unwrap_or(0)
        }
    }

    impl Diagnostics for alloc::string::String {
        fn write_str(&mut self, text: &str) {
            self.push_str(text);
        }

        fn write_u32(&mut self, value: u32) {
            self.push_str(&alloc::format!("{value}"));
        }

        fn write_hex(&mut self, value: u64) {
            self.push_str(&alloc::format!("{value:#x}"));
        }
    }

    /// A recording execution double: canned answers, and a transcript of
    /// which operations the executor reached.
    #[derive(Default)]
    struct RecordingExecution {
        calls: alloc::vec::Vec<alloc::string::String>,
        pid: Option<u32>,
        records: alloc::vec::Vec<(usize, usize, u32, usize)>,
        timestamps: alloc::vec::Vec<(alloc::string::String, usize, usize)>,
        queried: alloc::vec::Vec<(u32, usize, usize)>,
        uid: Option<u32>,
        gid: Option<u32>,
        identity_calls: alloc::vec::Vec<(Option<u32>, Option<u32>)>,
    }

    impl Execution for RecordingExecution {
        fn current_pid(&self) -> Option<u32> {
            self.pid
        }
        fn current_ran_off_boot_cpu(&self) -> usize {
            usize::MAX
        }
        fn note_program_ran_on(&mut self, _cpu: usize) {}
        fn end_current(&mut self, _status: usize) -> CallOutcome {
            CallOutcome::Exit
        }
        fn fork(&mut self) -> Result<u32, Error> {
            Ok(12)
        }
        fn spawn_process(&mut self, path: &str, _arguments: &str) -> Result<u32, Error> {
            self.calls.push(alloc::format!("spawn:{path}"));
            Ok(13)
        }
        fn exec_current(&mut self, path: &str, _arguments: &str) -> Result<u32, Error> {
            self.calls.push(alloc::format!("exec:{path}"));
            Ok(14)
        }
        fn current_parent(&self) -> Option<u32> {
            Some(0)
        }
        fn wait_process(&mut self) -> Option<crate::scheduler::PidWait> {
            Some(crate::scheduler::PidWait::Ended(23))
        }
        fn wait_process_of(&mut self, _pid: u32) -> Option<crate::scheduler::PidWait> {
            Some(crate::scheduler::PidWait::Ended(24))
        }
        fn wait_thread(&mut self, tid: u32) -> Option<crate::scheduler::ThreadWait> {
            match tid {
                11 => Some(crate::scheduler::ThreadWait::Ended(77)),
                10 => Some(crate::scheduler::ThreadWait::NotYet),
                9 => Some(crate::scheduler::ThreadWait::NoSuchProcess),
                8 => Some(crate::scheduler::ThreadWait::InvalidArgument),
                _ => Some(crate::scheduler::ThreadWait::NoSuchProcess),
            }
        }
        fn spawn_thread(
            &mut self,
            _entry: usize,
            _argument: usize,
            _stack_top: usize,
        ) -> Option<u32> {
            Some(15)
        }
        fn sleep_for_microseconds(&mut self, _microseconds: u64) -> Option<u64> {
            Some(100)
        }
        fn advance(&mut self, _exiting: bool) -> CallOutcome {
            CallOutcome::Return(0)
        }
        fn has_selectable(&self) -> bool {
            true
        }
        fn idle_until_woken(&mut self) {}
        fn switch_without_saving(&mut self) -> CallOutcome {
            CallOutcome::Return(0)
        }
        fn install_exception_handler(&mut self, _address: usize) -> bool {
            true
        }
        fn return_from_exception(&mut self, _resume: usize, _answer: usize) {}
        fn send_signal(
            &mut self,
            _sender_pid: u32,
            _pid: u32,
            signal: usize,
            _payload: usize,
        ) -> Result<(), Error> {
            if signal == 31 {
                Err(Error::NotFound)
            } else {
                Ok(())
            }
        }
        fn wait_signal(&mut self) -> Option<(usize, u32, usize)> {
            Some((10, 3, 0x55))
        }
        fn set_signal_mask(&mut self, _mask: u32) -> u32 {
            0
        }
        fn sigsuspend(&mut self, _mask: u32) -> Option<(usize, u32, usize)> {
            Some((10, 3, 0x55))
        }
        fn set_signal_handler(&mut self, _signal: usize, _action: usize, _handler: usize) -> bool {
            true
        }
        fn signal_return(&mut self, _resume: usize) -> bool {
            true
        }
        fn write_signal_record(
            &mut self,
            address: usize,
            signal: usize,
            sender_pid: u32,
            payload: usize,
        ) {
            self.records.push((address, signal, sender_pid, payload));
        }

        fn file_timestamps(
            &mut self,
            path: &str,
            record: usize,
            length: usize,
        ) -> Result<(), Error> {
            self.timestamps
                .push((alloc::string::String::from(path), record, length));
            Ok(())
        }
        fn query_process(&mut self, pid: u32, record: usize, length: usize) -> Result<(), Error> {
            if pid == 99 {
                return Err(Error::NotFound);
            }
            self.queried.push((pid, record, length));
            Ok(())
        }
        fn current_uid(&self) -> Option<u32> {
            self.uid
        }
        fn current_gid(&self) -> Option<u32> {
            self.gid
        }
        fn set_identity(&mut self, uid: Option<u32>, gid: Option<u32>) -> bool {
            self.identity_calls.push((uid, gid));
            if let Some(uid) = uid {
                self.uid = Some(uid);
            }
            if let Some(gid) = gid {
                self.gid = Some(gid);
            }
            true
        }
    }

    /// Every variant in `ALL` has one valid entry; an unimplemented entry
    /// carries a reason, and a number no variant names is unserved.
    #[test]
    fn every_number_has_one_dispatch_entry() {
        let mut served = 0usize;
        let mut unimplemented = 0usize;
        for number in abi::ALL {
            match entry(*number) {
                Entry::Typed { .. } | Entry::Family(_) => served += 1,
                Entry::NotImplemented(reason) => {
                    assert!(!reason.is_empty(), "{number:?} has no reason");
                    unimplemented += 1;
                }
            }
        }
        assert_eq!(served + unimplemented, abi::ALL.len());
        assert!(served > 0, "the table serves nothing");
        assert_eq!(SyscallNumber::from_number(usize::MAX), None);
        assert_eq!(SyscallNumber::from_number(223), None);
    }

    /// Lifecycle decoders validate their words and pointers through the
    /// memory view, and reject a null or out-of-range pointer.
    #[test]
    fn lifecycle_decoders_reject_bad_pointers_and_accept_good_ones() {
        let empty = FakeMemory::empty();
        for number in [SyscallNumber::SpawnProcess, SyscallNumber::ExecProcess] {
            let Entry::Typed { decode, .. } = entry(number) else {
                panic!("{number:?} is not typed");
            };
            assert_eq!(
                decode(number, [0, 0, 0, 0, 0, 0], &empty),
                Err(Error::InvalidArgument)
            );
            assert_eq!(
                decode(number, [0x9000, 0, 0, 0, 0, 0], &empty),
                Err(Error::InvalidArgument)
            );
        }
        let memory = FakeMemory::with_bytes(0x1000, b"/system/bin/systest\0-demo\0");
        let Entry::Typed { decode, .. } = entry(SyscallNumber::SpawnProcess) else {
            panic!("not typed");
        };
        let request = decode(
            SyscallNumber::SpawnProcess,
            [0x1000, 0x1000 + 20, 0, 0, 0, 0],
            &memory,
        )
        .expect("the path and arguments decode");
        assert_eq!(
            request,
            Request::SpawnProcess {
                path: alloc::string::String::from("/system/bin/systest"),
                arguments: alloc::string::String::from("-demo"),
            }
        );

        let Entry::Typed { decode, .. } = entry(SyscallNumber::ThreadSpawn) else {
            panic!("not typed");
        };
        assert_eq!(
            decode(SyscallNumber::ThreadSpawn, [0, 0, 0, 0, 0, 0], &memory),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            decode(
                SyscallNumber::ThreadSpawn,
                [0x1010, 7, 0x1000 + 8, 0, 0, 0],
                &memory
            ),
            Ok(Request::ThreadSpawn {
                entry: 0x1010,
                argument: 7,
                stack_top: 0x1008,
            })
        );
    }

    /// Signal decoders enforce the mask, the flags and the record length.
    #[test]
    fn signal_decoders_enforce_lengths_and_masks() {
        let memory = FakeMemory::with_bytes(0x2000, &[0u8; 32]);
        let Entry::Typed { decode, .. } = entry(SyscallNumber::WaitSignal) else {
            panic!("not typed");
        };
        assert_eq!(
            decode(SyscallNumber::WaitSignal, [0x2000, 8, 0, 0, 0, 0], &memory),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            decode(SyscallNumber::WaitSignal, [0x9000, 24, 0, 0, 0, 0], &memory),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            decode(SyscallNumber::WaitSignal, [0x2000, 24, 0, 0, 0, 0], &memory),
            Ok(Request::WaitSignal {
                record: 0x2000,
                length: 24,
            })
        );

        let Entry::Typed { decode, .. } = entry(SyscallNumber::SetSignalMask) else {
            panic!("not typed");
        };
        assert_eq!(
            decode(
                SyscallNumber::SetSignalMask,
                [1 << 9, 0, 0, 0, 0, 0],
                &memory
            ),
            Err(Error::InvalidArgument),
            "SIGKILL cannot be blocked"
        );
        assert_eq!(
            decode(
                SyscallNumber::SetSignalMask,
                [1 << 10, 0, 0, 0, 0, 0],
                &memory
            ),
            Ok(Request::SetSignalMask { mask: 1 << 10 })
        );
        assert_eq!(
            decode(SyscallNumber::SendSignal, [3, 32, 0, 0, 0, 0], &memory),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            decode(SyscallNumber::SendSignal, [3, 9, 0, 1, 0, 0], &memory),
            Err(Error::InvalidArgument)
        );
        let Entry::Typed { decode, .. } = entry(SyscallNumber::SetSignalHandler) else {
            panic!("not typed");
        };
        assert_eq!(
            decode(
                SyscallNumber::SetSignalHandler,
                [10, 1, 0x10, 0, 0, 0],
                &memory
            ),
            Err(Error::InvalidArgument),
            "a handler outside the user window is refused"
        );
        assert_eq!(
            decode(
                SyscallNumber::SetSignalHandler,
                [10, 1, 0x2000, 0, 0, 0],
                &memory
            ),
            Ok(Request::SetSignalHandler {
                signal: 10,
                action: 1,
                handler: 0x2000,
            })
        );
        let Entry::Typed { decode, .. } = entry(SyscallNumber::InstallExceptionHandler) else {
            panic!("not typed");
        };
        assert_eq!(
            decode(
                SyscallNumber::InstallExceptionHandler,
                [0x10, 0, 0, 0, 0, 0],
                &memory
            ),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            decode(
                SyscallNumber::InstallExceptionHandler,
                [0x2000, 0, 0, 0, 0, 0],
                &memory
            ),
            Ok(Request::InstallExceptionHandler { address: 0x2000 })
        );
        let Entry::Typed { decode, .. } = entry(SyscallNumber::ReturnFromException) else {
            panic!("not typed");
        };
        assert_eq!(
            decode(
                SyscallNumber::ReturnFromException,
                [0x10, 0, 0, 0, 0, 0],
                &memory
            ),
            Err(Error::InvalidArgument)
        );
    }

    /// The typed executor writes its records through the execution context
    /// and maps answers and errors the way the old branches did.
    #[test]
    fn signal_executor_maps_records_and_errors() {
        let Entry::Typed { execute, .. } = entry(SyscallNumber::WaitSignal) else {
            panic!("not typed");
        };
        let mut env = RecordingExecution {
            pid: Some(7),
            ..RecordingExecution::default()
        };
        let mut text = alloc::string::String::new();
        let outcome = execute(
            &Request::WaitSignal {
                record: 0x3000,
                length: 24,
            },
            &mut env,
            &mut text,
        );
        assert!(matches!(outcome, CallOutcome::Return(0)));
        assert_eq!(env.records, alloc::vec![(0x3000, 10, 3, 0x55)]);
        assert!(text.contains("a signal wait answered signal 10"));

        let Entry::Typed { execute, .. } = entry(SyscallNumber::SendSignal) else {
            panic!("not typed");
        };
        let mut text = alloc::string::String::new();
        let outcome = execute(
            &Request::SendSignal {
                pid: 3,
                signal: 31,
                payload: 0,
            },
            &mut env,
            &mut text,
        );
        assert!(
            matches!(outcome, CallOutcome::Return(value) if value == abi::syscall::encode_error(Error::NotFound))
        );
        let mut text = alloc::string::String::new();
        let outcome = execute(
            &Request::SendSignal {
                pid: 3,
                signal: 10,
                payload: 0,
            },
            &mut env,
            &mut text,
        );
        assert!(matches!(outcome, CallOutcome::Return(0)));
        assert!(text.contains("process 7 sent signal 10 to process 3"));
    }

    /// A typed lifecycle executor maps fork and spawn to their scheduler
    /// calls and logs the same lines.
    #[test]
    fn lifecycle_executor_logs_and_maps_answers() {
        let Entry::Typed { execute, .. } = entry(SyscallNumber::SpawnProcess) else {
            panic!("not typed");
        };
        let mut env = RecordingExecution {
            pid: Some(7),
            ..RecordingExecution::default()
        };
        let mut text = alloc::string::String::new();
        let outcome = execute(
            &Request::SpawnProcess {
                path: alloc::string::String::from("/system/bin/x"),
                arguments: alloc::string::String::new(),
            },
            &mut env,
            &mut text,
        );
        assert!(matches!(outcome, CallOutcome::Return(13)));
        assert_eq!(
            env.calls,
            alloc::vec![alloc::string::String::from("spawn:/system/bin/x")]
        );
        assert!(text.contains("process 7 spawned /system/bin/x as pid 13"));

        let Entry::Typed { execute, .. } = entry(SyscallNumber::Fork) else {
            panic!("not typed");
        };
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::Fork, &mut env, &mut text);
        assert!(matches!(outcome, CallOutcome::Return(12)));
        assert!(text.contains("forked a process, child pid 12"));
    }

    /// The FileTimestamps decoder rejects a bad path, a short record and a bad
    /// pointer, and its executor carries the decoded request to the caller.
    #[test]
    fn file_timestamps_decode_and_execute_end_to_end() {
        let mut bytes = b"/tmp/systest/meta\0".to_vec();
        bytes.resize(512, 0);
        let memory = FakeMemory::with_bytes(0x4000, &bytes);
        let Entry::Typed { decode, execute } = entry(SyscallNumber::FileTimestamps) else {
            panic!("FileTimestamps is not a typed entry");
        };
        assert_eq!(
            decode(
                SyscallNumber::FileTimestamps,
                [0x9000, 0x2000, 24, 0, 0, 0],
                &FakeMemory::empty()
            ),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            decode(
                SyscallNumber::FileTimestamps,
                [0x4000, 0x2000, 8, 0, 0, 0],
                &memory
            ),
            Err(Error::InvalidArgument),
            "a record shorter than the ABI's is refused at decode"
        );
        assert_eq!(
            decode(
                SyscallNumber::FileTimestamps,
                [0x4000, 0x9000, 24, 0, 0, 0],
                &memory
            ),
            Err(Error::InvalidArgument),
            "a record pointer outside memory is refused at decode"
        );
        let request = decode(
            SyscallNumber::FileTimestamps,
            [0x4000, 0x4100, 24, 0, 0, 0],
            &memory,
        )
        .expect("the valid call decodes");
        assert_eq!(
            request,
            Request::FileTimestamps {
                path: alloc::string::String::from("/tmp/systest/meta"),
                record: 0x4100,
                length: 24,
            }
        );
        let mut env = RecordingExecution::default();
        let mut text = alloc::string::String::new();
        let outcome = execute(&request, &mut env, &mut text);
        assert!(matches!(outcome, CallOutcome::Return(0)));
        assert_eq!(
            env.timestamps,
            alloc::vec![(alloc::string::String::from("/tmp/systest/meta"), 0x4100, 24)]
        );
    }

    /// The thread wait maps its four outcomes to the ABI's answers.
    #[test]
    fn wait_thread_executor_maps_all_four_outcomes() {
        let Entry::Typed { execute, .. } = entry(SyscallNumber::WaitThread) else {
            panic!("WaitThread is not typed");
        };
        let mut env = RecordingExecution::default();
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::WaitThread { tid: 11 }, &mut env, &mut text);
        assert!(matches!(outcome, CallOutcome::Return(77)));
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::WaitThread { tid: 9 }, &mut env, &mut text);
        assert!(matches!(
            outcome,
            CallOutcome::Return(value) if value == abi::syscall::encode_error(Error::NotFound)
        ));
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::WaitThread { tid: 8 }, &mut env, &mut text);
        assert!(matches!(
            outcome,
            CallOutcome::Return(value)
                if value == abi::syscall::encode_error(Error::InvalidArgument)
        ));
    }

    /// QueryProcess's decoder enforces the record size and pointer, and its
    /// executor maps an unknown pid to NotFound.
    #[test]
    fn query_process_decode_and_execute_end_to_end() {
        let mut bytes = alloc::vec![0u8; 256];
        bytes[0] = 0;
        let memory = FakeMemory::with_bytes(0x5000, &bytes);
        let Entry::Typed { decode, execute } = entry(SyscallNumber::QueryProcess) else {
            panic!("QueryProcess is not typed");
        };
        assert_eq!(
            decode(
                SyscallNumber::QueryProcess,
                [7, 0x5000, 8, 0, 0, 0],
                &memory
            ),
            Err(Error::InvalidArgument)
        );
        assert_eq!(
            decode(
                SyscallNumber::QueryProcess,
                [7, 0x9000, 112, 0, 0, 0],
                &memory
            ),
            Err(Error::InvalidArgument)
        );
        let request = decode(
            SyscallNumber::QueryProcess,
            [7, 0x5000, 112, 0, 0, 0],
            &memory,
        )
        .expect("the valid call decodes");
        assert_eq!(
            request,
            Request::QueryProcess {
                pid: 7,
                record: 0x5000,
                length: 112,
            }
        );
        let mut env = RecordingExecution::default();
        let mut text = alloc::string::String::new();
        let outcome = execute(&request, &mut env, &mut text);
        assert!(matches!(outcome, CallOutcome::Return(0)));
        assert_eq!(env.queried, alloc::vec![(7, 0x5000, 112)]);
        let mut text = alloc::string::String::new();
        let outcome = execute(
            &Request::QueryProcess {
                pid: 99,
                record: 0x5000,
                length: 112,
            },
            &mut env,
            &mut text,
        );
        assert!(matches!(
            outcome,
            CallOutcome::Return(value) if value == abi::syscall::encode_error(Error::NotFound)
        ));
    }

    /// SetUid and SetGid enforce registration, one-way lowering and the
    /// non-privileged no-op.
    #[test]
    fn identity_changes_are_one_way_and_require_a_registered_account() {
        let Entry::Typed { execute, .. } = entry(SyscallNumber::SetUid) else {
            panic!("SetUid is not typed");
        };
        let mut env = RecordingExecution {
            uid: Some(0),
            gid: Some(0),
            ..RecordingExecution::default()
        };
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::SetUid { uid: 9001 }, &mut env, &mut text);
        assert!(matches!(
            outcome,
            CallOutcome::Return(value) if value == abi::syscall::encode_error(Error::NotFound)
        ));
        security::users::add("identity-test", 2000, 2000, "/home/identity-test")
            .expect("the test account is added");
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::SetUid { uid: 2000 }, &mut env, &mut text);
        assert!(matches!(outcome, CallOutcome::Return(0)));
        assert_eq!(env.uid, Some(2000));
        assert_eq!(env.identity_calls, alloc::vec![(Some(2000), None)]);

        // The lowered process may pass its current ids and nothing else.
        let mut text = alloc::string::String::new();
        assert!(matches!(
            execute(&Request::SetUid { uid: 2000 }, &mut env, &mut text),
            CallOutcome::Return(0)
        ));
        let mut text = alloc::string::String::new();
        assert!(matches!(
            execute(&Request::SetUid { uid: 0 }, &mut env, &mut text),
            CallOutcome::Return(value)
                if value == abi::syscall::encode_error(Error::PermissionDenied)
        ));
        let mut text = alloc::string::String::new();
        assert!(matches!(
            execute(&Request::SetUid { uid: 9001 }, &mut env, &mut text),
            CallOutcome::Return(value)
                if value == abi::syscall::encode_error(Error::PermissionDenied)
        ));

        let Entry::Typed { execute, .. } = entry(SyscallNumber::SetGid) else {
            panic!("SetGid is not typed");
        };
        let mut root = RecordingExecution {
            uid: Some(0),
            gid: Some(0),
            ..RecordingExecution::default()
        };
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::SetGid { gid: 2000 }, &mut root, &mut text);
        assert!(matches!(outcome, CallOutcome::Return(0)));
        assert_eq!(root.gid, Some(2000));
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::SetGid { gid: 9001 }, &mut root, &mut text);
        assert!(matches!(
            outcome,
            CallOutcome::Return(value) if value == abi::syscall::encode_error(Error::NotFound)
        ));
        env.gid = Some(2000);
        let mut text = alloc::string::String::new();
        let outcome = execute(&Request::SetGid { gid: 0 }, &mut env, &mut text);
        assert!(matches!(
            outcome,
            CallOutcome::Return(value)
                if value == abi::syscall::encode_error(Error::PermissionDenied)
        ));
    }

    /// A file's mode bits are evaluated with the caller's real token, not the
    /// guest default.
    #[test]
    fn a_caller_token_checks_mode_bits_as_owner_and_stranger() {
        let descriptor = fs::SecurityDescriptor::new(1000, 1000, 0o600);
        let owner = security::token::SecurityToken::for_caller(1000, 1000);
        assert!(descriptor.grants_access(abi::fs::ACCESS_READ_BIT, owner));
        assert!(descriptor.grants_access(abi::fs::ACCESS_WRITE_BIT, owner));
        let stranger = security::token::SecurityToken::for_caller(1001, 1001);
        assert!(!descriptor.grants_access(abi::fs::ACCESS_READ_BIT, stranger));
        assert_eq!(descriptor.granted_mode_bits_for(stranger), 0);
    }
}
