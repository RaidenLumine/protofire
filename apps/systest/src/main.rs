//! apps/systest/src/main.rs
//!
//! A native program that runs named system-level scenarios and prints one
//! verdict per case.  It is the first program a system-test boot execs, and it
//! speaks the verdict vocabulary RFC 0032 defines so the host matcher reads it
//! with no new parser: one begin line, one terminal line and a summary count.
//!
//! ## Two suites, one program
//!
//! `quick` is the p2 suite: process, file, directory, IPC, error-argument and
//! metadata cases, each small and sequential.  `full` adds the heavier cases
//! (process-table-limit, many-files and large-write) for p3.  The image
//! carries the suite name in
//! `/system/systest-suite` because the kernel's first-program path is fixed
//! and takes no arguments.
//!
//! ## Why a spawned copy exits at once
//!
//! `process-lifecycle` spawns this same binary from `/system/bin/systest` and
//! waits for its exit status.  The first program has parent zero; a spawned
//! copy has a parent, and that difference is how the copy knows to exit with
//! its one fixed status instead of running the suite again.
//!
//! Only a bare-metal build makes syscalls.  The host build is a typecheck with
//! an empty `main`; the decision logic lives in `logic`, whose tests run on the
//! host.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// The decision logic is used by the bare-metal program and by the host tests,
// but a plain host build only typechecks the empty `main` above: without this
// gate every item in `logic` reads as dead code to clippy.
#[cfg(any(test, target_os = "none"))]
mod logic;

#[cfg(not(target_os = "none"))]
fn main() {}

#[cfg(target_os = "none")]
mod run {
    use core::hint::spin_loop;

    use crate::logic;
    use user_abi::AT_FDCWD;
    use user_abi::CLOCK_MONOTONIC;
    use user_abi::FILE_TIMESTAMPS_RECORD_SIZE;
    use user_abi::INVALID_ARGUMENT;
    use user_abi::IPC_CREAT;
    use user_abi::NOT_FOUND;
    use user_abi::OPEN_READ;
    use user_abi::OPEN_WRITE_CREATE;
    use user_abi::PERMISSION_METADATA_RECORD_MODE_OFFSET;
    use user_abi::PERMISSION_METADATA_RECORD_OWNER_GID_OFFSET;
    use user_abi::PERMISSION_METADATA_RECORD_OWNER_UID_OFFSET;
    use user_abi::PERMISSION_METADATA_RECORD_SIZE;
    use user_abi::PROCESS_RECORD_SIZE;
    use user_abi::PROCESS_STATE_FINISHED;
    use user_abi::PROT_READ_WRITE;
    use user_abi::TIME_RECORD_BYTES;
    use user_abi::decode_error;
    use user_abi::insist;
    use user_abi::is_error;
    use user_abi::stat_words;
    use user_abi::time_words;

    /// The suite list: the small cases run on every bootable machine.
    const CASES_QUICK: [&str; 19] = [
        "process-lifecycle",
        "wait-scope",
        "wait-order",
        "orphan-reap",
        "file-roundtrip",
        "dir-roundtrip",
        "ipc-roundtrip",
        "error-arguments",
        "metadata-records",
        "signal-terminates",
        "kill-releases-a-writer",
        "thread-lifecycle",
        "query-wait-reason",
        "query-zombie-and-threads",
        "query-name",
        "mailbox-exit",
        "close-and-epoll",
        "signal-process",
        "cow-fork-thread",
    ];

    /// The full suite: the quick cases plus the heavier ones.
    const CASES_FULL: [&str; 25] = [
        "process-lifecycle",
        "wait-scope",
        "wait-order",
        "orphan-reap",
        "file-roundtrip",
        "dir-roundtrip",
        "ipc-roundtrip",
        "error-arguments",
        "metadata-records",
        "signal-terminates",
        "kill-releases-a-writer",
        "thread-lifecycle",
        "query-wait-reason",
        "query-zombie-and-threads",
        "query-name",
        "mailbox-exit",
        "close-and-epoll",
        "signal-process",
        "cow-fork-thread",
        "process-table-limit",
        "many-files",
        "large-write",
        "thread-churn",
        "stack-guard",
        "identity-drop",
    ];

    /// How many process records a listing buffer holds for the cases below.
    const LISTING_BYTES: usize = 16 * PROCESS_RECORD_SIZE;

    /// Microseconds one bounded poll sleeps between readings.  The loop is
    /// bounded by the case's monotonic budget, not by a count of sleeps.
    const POLL_SLEEP_US: usize = 1_000;

    /// The kernel's permission metadata names a file with kind 2; the value is
    /// `abi::fs::FILE_KIND_FILE`, which programs do not link `abi` to read.
    const FILE_KIND_FILE: usize = 2;

    /// The exit status a spawned copy of this program answers with.
    const SPAWN_EXIT: usize = 42;

    /// The exit status a spawned copy answers when it already runs as uid 1000.
    const SPAWNED_UID_EXIT: usize = 1000;

    static ID_UID_PATH: &[u8] = b"/tmp/systest/id-owned\0";
    static ID_ROOT_PATH: &[u8] = b"/tmp/systest/id-root\0";
    const ID_UID_TEXT: &str = "/tmp/systest/id-owned";
    const ID_ROOT_TEXT: &str = "/tmp/systest/id-root";

    /// Bytes the file-roundtrip case writes and reads back.
    const FILE_BYTES: usize = 600;

    /// Bytes in one large-write chunk and how many chunks a full case writes.
    const CHUNK_BYTES: usize = 512;
    const LARGE_CHUNKS: usize = 64;

    /// Iterations the loop cases may run before the monotonic watchdog stops
    /// them.  A fixed count, never a duration target.
    const ITERATIONS: usize = 128;

    /// How many fork attempts the table-limit case makes before concluding the
    /// cap never arrived.  The task table's cap is 64 slots; the bound is
    /// generous headroom and still finite.
    const TABLE_ATTEMPTS: usize = 96;

    /// Per-case watchdog budget in nanoseconds.  A stalled case fails as
    /// `timeout` instead of holding the boot deadline for the rest of the
    /// suite.
    const WATCHDOG_NS: u64 = 10_000_000_000;

    /// The name the query-name child gives itself.
    static CHILD_NAME: &[u8] = b"named-child\0";

    /// The length of `CHILD_NAME` without its terminator.
    const CHILD_NAME_LEN: usize = 11;

    /// The page size the stack-guard layout is built from.
    const STACK_PAGE_BYTES: usize = 4096;

    /// The status the kernel records for a task that dies from a user fault.
    const FAULT_EXIT_STATUS: usize = 139;

    /// The thread that blocks reading a pipe until the case releases it.
    #[cfg(target_os = "none")]
    extern "C" fn thread_reads_gate(fd: usize) -> ! {
        let mut byte = [0u8; 1];
        let _ = user_abi::sys_read(fd, &mut byte);
        user_abi::sys_exit(0)
    }

    /// The byte the lifecycle thread writes into the shared page.
    const THREAD_SHARED_BYTE: u8 = 0xa5;

    /// The status the lifecycle thread exits with.
    const THREAD_EXIT: usize = 77;

    /// How many threads the full churn case spawns and joins in sequence.
    ///
    /// More than `MAX_TASKS` (64) so the case can only pass if each join
    /// returns the thread's slot.
    const CHURN_THREADS: usize = 80;

    /// The thread the lifecycle case spawns: write one shared byte, then exit
    /// with a known status.
    #[cfg(target_os = "none")]
    extern "C" fn thread_writes_and_exits(page: usize) -> ! {
        // SAFETY: the page was mapped writable before the spawn and is passed
        // as the thread's argument.
        unsafe { core::ptr::write_volatile(page as *mut u8, THREAD_SHARED_BYTE) };
        user_abi::sys_exit(THREAD_EXIT)
    }

    /// A thread that exits with the value it was handed, for the churn case.
    #[cfg(target_os = "none")]
    extern "C" fn thread_exits_with(value: usize) -> ! {
        user_abi::sys_exit(value)
    }

    static SUITE_PATH: &[u8] = b"/system/systest-suite\0";
    static SPAWN_PATH: &[u8] = b"/system/bin/systest\0";
    static ABSENT_PROGRAM: &[u8] = b"/system/bin/no-such-program\0";
    static ROOT: &[u8] = b"/tmp/systest\0";

    static FILE_PATH: &[u8] = b"/tmp/systest/file\0";
    static DIR_PATH: &[u8] = b"/tmp/systest/dir\0";
    static CHILD_PATH: &[u8] = b"/tmp/systest/dir/child\0";
    static MOVED_PATH: &[u8] = b"/tmp/systest/dir/moved\0";
    static META_PATH: &[u8] = b"/tmp/systest/meta\0";
    static ABSENT_PATH: &[u8] = b"/tmp/systest/absent\0";
    static ERR_PATH: &[u8] = b"/tmp/systest/errfile\0";
    static MANY_DIR: &[u8] = b"/tmp/systest/many\0";
    static MANY_PREFIX: &[u8] = b"/tmp/systest/many/f";
    static LARGE_PATH: &[u8] = b"/tmp/systest/large\0";

    /// A shared-memory key this case owns.  One boot, one suite, one region.
    const SHM_KEY: i32 = 0x5359;

    #[panic_handler]
    fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
        loop {
            spin_loop();
        }
    }

    /// Write one verdict line in a single debug call, so a concurrent task
    /// cannot interleave a second line between its fragments.
    fn emit(buffer: &mut [u8; 128], used: usize) {
        insist(user_abi::sys_write_debug(&buffer[..used]));
    }

    /// Whether a removal left the name gone.
    fn removed_or_absent(status: usize) -> bool {
        !is_error(status) || decode_error(status) == Some(NOT_FOUND)
    }

    /// Read `CLOCK_MONOTONIC` into the pure logic's `Time`.
    fn now() -> logic::Time {
        let mut record = [0u8; TIME_RECORD_BYTES];
        insist(user_abi::sys_get_time_of_day(CLOCK_MONOTONIC, &mut record));
        let (seconds, nanoseconds) = time_words(&record);
        logic::Time {
            seconds,
            nanoseconds,
        }
    }

    /// Whether the suite file asks for the full cases.
    fn full_suite() -> bool {
        let fd = user_abi::sys_open(SUITE_PATH.as_ptr() as usize, OPEN_READ);
        if is_error(fd) {
            return false;
        }
        let mut buffer = [0u8; 8];
        let count = user_abi::sys_read(fd, &mut buffer);
        let _ = user_abi::sys_close(fd);
        !is_error(count) && count >= 4 && &buffer[..4] == b"full"
    }

    /// A 32-bit little-endian field of a record.
    fn u32_at(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    }

    /// A 16-bit little-endian field of a record.
    fn u16_at(bytes: &[u8], offset: usize) -> u16 {
        u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
    }

    /// Pass or a timeout when the case's single bound expired.
    fn timed(
        answer: Result<(), logic::Reason>,
        budget: logic::Budget,
    ) -> Result<(), logic::Reason> {
        if answer.is_ok() && budget.expired(now()) {
            Err(logic::Reason::Timeout)
        } else {
            answer
        }
    }

    /// The ten words of one process record, as a program reads them.
    fn process_record(listing: &[u8], index: usize) -> [usize; 10] {
        let at = index * PROCESS_RECORD_SIZE;
        let mut words = [0usize; 10];
        for (position, word) in words.iter_mut().enumerate() {
            let offset = at + position * 8;
            let mut bytes = [0u8; 8];
            bytes.copy_from_slice(&listing[offset..offset + 8]);
            *word = usize::from_le_bytes(bytes);
        }
        words
    }

    /// The record for `pid` in a fresh listing: state, parent, status and
    /// whether a wait has reported it.  `None` when the pid is not listed.
    fn process_entry(pid: usize) -> Option<(usize, usize, usize, bool)> {
        let mut listing = [0u8; LISTING_BYTES];
        let count = user_abi::sys_list_processes(&mut listing);
        if is_error(count) {
            return None;
        }
        for index in 0..count {
            let record = process_record(&listing, index);
            if record[0] == pid {
                return Some((record[2], record[1], record[5], record[6] != 0));
            }
        }
        None
    }

    /// Poll a predicate until it holds or the case budget runs out.
    fn poll_until(
        budget: logic::Budget,
        mut ready: impl FnMut() -> bool,
    ) -> Result<(), logic::Reason> {
        loop {
            if ready() {
                return Ok(());
            }
            if budget.expired(now()) {
                return Err(logic::Reason::Timeout);
            }
            let _ = user_abi::sys_sleep(POLL_SLEEP_US);
        }
    }

    /// Write a pid as eight little-endian bytes on a pipe.
    fn write_pid(fd: usize, pid: usize) -> bool {
        let bytes = pid.to_le_bytes();
        user_abi::sys_write(fd, &bytes) == 8
    }

    /// Read a pid written by [`write_pid`].
    fn read_pid(fd: usize) -> Result<usize, logic::Reason> {
        let mut bytes = [0u8; 8];
        let count = user_abi::sys_read(fd, &mut bytes);
        if is_error(count) || count != 8 {
            return Err(logic::Reason::Fault);
        }
        Ok(usize::from_le_bytes(bytes))
    }

    /// Split the packed descriptor pair a pipe answers into its two ends.
    fn pipe_ends(pair: usize) -> (usize, usize) {
        (pair & 0xFFFF, pair >> 16)
    }

    /// Consume any child exits inherited before this program exec'd.
    ///
    /// The image's first program is the boot's own exercise before it execs
    /// this one, and `exec` keeps a process's children: a zombie the exercise
    /// left unreported is still this process's child.  A case that uses the
    /// anonymous wait drains first so its own children are the only exits that
    /// wait can see.
    fn drain_children(budget: logic::Budget) -> Result<(), logic::Reason> {
        loop {
            let stale = user_abi::sys_wait_process();
            if is_error(stale) {
                return Ok(());
            }
            if budget.expired(now()) {
                return Err(logic::Reason::Timeout);
            }
        }
    }

    /// `process-lifecycle`: a forked child's exit status reaches its parent,
    /// and a spawned program runs and answers its status.
    fn process_lifecycle(budget: logic::Budget) -> Result<(), logic::Reason> {
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            user_abi::sys_exit(7);
        }
        if user_abi::sys_wait_process_of(child) != 7 {
            return Err(logic::Reason::Answer);
        }

        let spawned = user_abi::sys_spawn(SPAWN_PATH.as_ptr() as usize);
        if is_error(spawned) {
            return Err(logic::Reason::Fault);
        }
        if user_abi::sys_wait_process_of(spawned) != SPAWN_EXIT {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `wait-scope`: the anonymous wait answers the caller's own child, not a
    /// stranger's finished child; a parent's exit releases its zombie child.
    ///
    /// The child forks a grandchild that exits at once, reports its pid and
    /// parks on a gate.  The parent waits until the grandchild is listed as
    /// finished and unreported, then releases the child.  The anonymous wait
    /// must answer the parent's own child (31), not the grandchild's earlier
    /// status (11); the child's exit releases its unreported zombie grandchild,
    /// and the grandchild pid is no longer waitable by name afterwards.
    fn wait_scope(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let ready = user_abi::sys_pipe();
        let gate = user_abi::sys_pipe();
        if is_error(ready) || is_error(gate) {
            return Err(logic::Reason::Fault);
        }
        let (ready_read, ready_write) = pipe_ends(ready);
        let (gate_read, gate_write) = pipe_ends(gate);
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let _ = user_abi::sys_close(ready_read);
            let _ = user_abi::sys_close(gate_write);
            let grandchild = user_abi::sys_fork();
            if is_error(grandchild) {
                user_abi::sys_exit(90);
            }
            if grandchild == 0 {
                let _ = user_abi::sys_close(ready_write);
                user_abi::sys_exit(11);
            }
            if !write_pid(ready_write, grandchild) {
                user_abi::sys_exit(91);
            }
            let _ = user_abi::sys_close(ready_write);
            let mut byte = [0u8; 1];
            let _ = user_abi::sys_read(gate_read, &mut byte);
            let _ = user_abi::sys_close(gate_read);
            user_abi::sys_exit(31);
        }
        let _ = user_abi::sys_close(gate_read);
        let _ = user_abi::sys_close(ready_write);
        let grandchild = match read_pid(ready_read) {
            Ok(pid) => pid,
            Err(reason) => {
                let _ = user_abi::sys_close(ready_read);
                let _ = user_abi::sys_close(gate_write);
                let _ = user_abi::sys_wait_process_of(child);
                return Err(reason);
            }
        };
        let _ = user_abi::sys_close(ready_read);
        let zombie_ready = poll_until(budget, || {
            matches!(
                process_entry(grandchild),
                Some((PROCESS_STATE_FINISHED, _, 11, false))
            )
        });
        if let Err(reason) = zombie_ready {
            let _ = user_abi::sys_write(gate_write, b"x");
            let _ = user_abi::sys_close(gate_write);
            let _ = user_abi::sys_wait_process_of(child);
            return Err(reason);
        }
        let _ = user_abi::sys_write(gate_write, b"x");
        let _ = user_abi::sys_close(gate_write);
        let status = user_abi::sys_wait_process();
        if status != 31 {
            return Err(if is_error(status) {
                logic::Reason::Fault
            } else {
                logic::Reason::Answer
            });
        }
        let released = poll_until(budget, || {
            matches!(
                process_entry(grandchild),
                Some((PROCESS_STATE_FINISHED, _, 11, true))
            )
        });
        if let Err(reason) = released {
            return Err(reason);
        }
        let refused = user_abi::sys_wait_process_of(grandchild);
        if !is_error(refused) || decode_error(refused) != Some(NOT_FOUND) {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `wait-order`: the anonymous wait answers children in exit order, once.
    ///
    /// The first child exits at once; the parent polls until its record is
    /// finished and unreported.  Only then does it release the second child
    /// through a pipe, so the exit order is fixed by observation rather than
    /// by timing.  The anonymous wait then returns the first child's status,
    /// the second's, and finally `NotFound` because both were reaped.
    fn wait_order(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let gate = user_abi::sys_pipe();
        if is_error(gate) {
            return Err(logic::Reason::Fault);
        }
        let (gate_read, gate_write) = pipe_ends(gate);
        let first = user_abi::sys_fork();
        if is_error(first) {
            return Err(logic::Reason::Fault);
        }
        if first == 0 {
            let _ = user_abi::sys_close(gate_read);
            let _ = user_abi::sys_close(gate_write);
            user_abi::sys_exit(41);
        }
        let second = user_abi::sys_fork();
        if is_error(second) {
            let _ = user_abi::sys_wait_process_of(first);
            return Err(logic::Reason::Fault);
        }
        if second == 0 {
            let _ = user_abi::sys_close(gate_write);
            let mut byte = [0u8; 1];
            let _ = user_abi::sys_read(gate_read, &mut byte);
            user_abi::sys_exit(42);
        }
        let _ = user_abi::sys_close(gate_read);

        let first_finished = poll_until(budget, || {
            matches!(
                process_entry(first),
                Some((PROCESS_STATE_FINISHED, _, _, false))
            )
        });
        if let Err(reason) = first_finished {
            let _ = user_abi::sys_write(gate_write, b"x");
            let _ = user_abi::sys_close(gate_write);
            let _ = user_abi::sys_wait_process_of(first);
            let _ = user_abi::sys_wait_process_of(second);
            return Err(reason);
        }
        let _ = user_abi::sys_write(gate_write, b"x");
        let _ = user_abi::sys_close(gate_write);
        let second_finished = poll_until(budget, || {
            matches!(
                process_entry(second),
                Some((PROCESS_STATE_FINISHED, _, _, false))
            )
        });
        if let Err(reason) = second_finished {
            let _ = user_abi::sys_wait_process_of(second);
            return Err(reason);
        }

        let first_status = user_abi::sys_wait_process();
        if is_error(first_status) {
            return Err(logic::Reason::Fault);
        }
        if first_status != 41 {
            return Err(logic::Reason::Answer);
        }
        let second_status = user_abi::sys_wait_process();
        if is_error(second_status) {
            return Err(logic::Reason::Fault);
        }
        if second_status != 42 {
            return Err(logic::Reason::Answer);
        }
        let none = user_abi::sys_wait_process();
        if !is_error(none) || decode_error(none) != Some(NOT_FOUND) {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `orphan-reap`: a dead parent's child is detached, then released
    /// without a wait, and cannot be waited for.
    ///
    /// The child forks a grandchild that waits on a gate, reports its pid and
    /// exits.  Once the child is waited for, the living grandchild's listing
    /// record shows parent zero; releasing it lets it exit, and its record
    /// becomes finished with its status reported even though this process
    /// never waited for it.  Asking for that pid as if it were a child is
    /// `NotFound`.
    fn orphan_reap(budget: logic::Budget) -> Result<(), logic::Reason> {
        let gate = user_abi::sys_pipe();
        let ready = user_abi::sys_pipe();
        if is_error(gate) || is_error(ready) {
            return Err(logic::Reason::Fault);
        }
        let (gate_read, gate_write) = pipe_ends(gate);
        let (ready_read, ready_write) = pipe_ends(ready);
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let _ = user_abi::sys_close(ready_read);
            let grandchild = user_abi::sys_fork();
            if is_error(grandchild) {
                user_abi::sys_exit(90);
            }
            if grandchild == 0 {
                let _ = user_abi::sys_close(ready_write);
                let _ = user_abi::sys_close(gate_write);
                let mut byte = [0u8; 1];
                let _ = user_abi::sys_read(gate_read, &mut byte);
                user_abi::sys_exit(21);
            }
            if !write_pid(ready_write, grandchild) {
                user_abi::sys_exit(91);
            }
            let _ = user_abi::sys_close(ready_write);
            user_abi::sys_exit(33);
        }
        let _ = user_abi::sys_close(gate_read);
        let _ = user_abi::sys_close(ready_write);
        let grandchild = match read_pid(ready_read) {
            Ok(pid) => pid,
            Err(reason) => {
                let _ = user_abi::sys_close(ready_read);
                let _ = user_abi::sys_close(gate_write);
                let _ = user_abi::sys_wait_process_of(child);
                return Err(reason);
            }
        };
        let _ = user_abi::sys_close(ready_read);
        let status = user_abi::sys_wait_process_of(child);
        if status != 33 {
            let _ = user_abi::sys_write(gate_write, b"x");
            let _ = user_abi::sys_close(gate_write);
            return Err(if is_error(status) {
                logic::Reason::Fault
            } else {
                logic::Reason::Answer
            });
        }
        let detached = poll_until(budget, || {
            matches!(process_entry(grandchild), Some((_, 0, _, _)))
        });
        if let Err(reason) = detached {
            let _ = user_abi::sys_write(gate_write, b"x");
            let _ = user_abi::sys_close(gate_write);
            return Err(reason);
        }
        let _ = user_abi::sys_write(gate_write, b"x");
        let _ = user_abi::sys_close(gate_write);
        let reaped = poll_until(budget, || {
            matches!(
                process_entry(grandchild),
                Some((PROCESS_STATE_FINISHED, 0, 21, true))
            )
        });
        if let Err(reason) = reaped {
            let _ = user_abi::sys_wait_process_of(grandchild);
            return Err(reason);
        }
        let refused = user_abi::sys_wait_process_of(grandchild);
        if !is_error(refused) || decode_error(refused) != Some(NOT_FOUND) {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `process-table-limit`: a full task table refuses creation with
    /// `OutOfMemory` and consumes no id, and waiting returns capacity.
    ///
    /// Children exit at once and stay unreported zombies until waited, so
    /// repeated forks fill the table.  The refused fork and a refused spawn
    /// must both answer `OutOfMemory`; draining the children returns capacity;
    /// two spawned copies after the refusals take the next two pids, proving
    /// neither refusal consumed one.  A fork after the drain succeeds again.
    fn process_table_limit(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let mut forked = 0usize;
        let mut last_child = 0usize;
        let mut refused = false;
        let mut answer = Ok(());
        while forked < TABLE_ATTEMPTS {
            let child = user_abi::sys_fork();
            if is_error(child) {
                if decode_error(child) == Some(user_abi::Error::OutOfMemory) {
                    refused = true;
                } else {
                    answer = Err(logic::Reason::Fault);
                }
                break;
            }
            if child == 0 {
                user_abi::sys_exit(0);
            }
            last_child = child;
            forked += 1;
        }
        if answer.is_ok() && !refused {
            answer = Err(logic::Reason::Answer);
        }

        // The table is full now: a spawn must refuse before reading the
        // image and must not take a pid.  A path that does not exist proves
        // the refusal comes before the file is read: a path error here would
        // mean the image was built for a call the table could not admit.
        if answer.is_ok() {
            let refused_spawn = user_abi::sys_spawn(SPAWN_PATH.as_ptr() as usize);
            if is_error(refused_spawn)
                && decode_error(refused_spawn) == Some(user_abi::Error::OutOfMemory)
            {
                // Refused as required, nothing to clean.
            } else {
                if !is_error(refused_spawn) {
                    let _ = user_abi::sys_wait_process_of(refused_spawn);
                }
                answer = Err(logic::Reason::Answer);
            }
        }
        if answer.is_ok() {
            let refused_missing = user_abi::sys_spawn(ABSENT_PROGRAM.as_ptr() as usize);
            if !is_error(refused_missing)
                || decode_error(refused_missing) != Some(user_abi::Error::OutOfMemory)
            {
                if !is_error(refused_missing) {
                    let _ = user_abi::sys_wait_process_of(refused_missing);
                }
                answer = Err(logic::Reason::Answer);
            }
        }

        // Waiting reaps every zombie and returns the slots, even when a step
        // above already failed, so the next case starts with a free table.
        if let Err(reason) = drain_children(budget) {
            if answer.is_ok() {
                answer = Err(reason);
            }
        }

        if answer.is_ok() {
            let first = user_abi::sys_spawn(SPAWN_PATH.as_ptr() as usize);
            if is_error(first) {
                answer = Err(logic::Reason::Fault);
            } else {
                let first_status = user_abi::sys_wait_process_of(first);
                if first_status != SPAWN_EXIT {
                    answer = Err(if is_error(first_status) {
                        logic::Reason::Fault
                    } else {
                        logic::Reason::Answer
                    });
                } else if first != last_child + 1 {
                    answer = Err(logic::Reason::Answer);
                } else {
                    let second = user_abi::sys_spawn(SPAWN_PATH.as_ptr() as usize);
                    if is_error(second) {
                        answer = Err(logic::Reason::Fault);
                    } else {
                        let second_status = user_abi::sys_wait_process_of(second);
                        if second_status != SPAWN_EXIT {
                            answer = Err(if is_error(second_status) {
                                logic::Reason::Fault
                            } else {
                                logic::Reason::Answer
                            });
                        } else if second != first + 1 {
                            answer = Err(logic::Reason::Answer);
                        }
                    }
                }
            }
        }

        if answer.is_ok() {
            let child = user_abi::sys_fork();
            if is_error(child) {
                answer = Err(logic::Reason::Fault);
            } else if child == 0 {
                user_abi::sys_exit(0);
            } else {
                let status = user_abi::sys_wait_process_of(child);
                if status != 0 {
                    answer = Err(if is_error(status) {
                        logic::Reason::Fault
                    } else {
                        logic::Reason::Answer
                    });
                }
            }
        }
        timed(answer, budget)
    }

    /// `file-roundtrip`: create a file, write across a block boundary, read it
    /// back, stat it, truncate it and remove it.
    fn file_roundtrip(budget: logic::Budget) -> Result<(), logic::Reason> {
        let _ = user_abi::sys_remove_path_at(AT_FDCWD, FILE_PATH.as_ptr() as usize);
        let mut payload = [0u8; FILE_BYTES];
        for (index, byte) in payload.iter_mut().enumerate() {
            *byte = (index % 251) as u8;
        }

        let mut answer = Ok(());
        let fd = user_abi::sys_open_at(AT_FDCWD, FILE_PATH.as_ptr() as usize, OPEN_WRITE_CREATE);
        if is_error(fd) {
            answer = Err(logic::Reason::Fault);
        } else {
            let written = user_abi::sys_write(fd, &payload);
            if is_error(written) || written != FILE_BYTES {
                answer = Err(logic::Reason::Answer);
            }
            let _ = user_abi::sys_close(fd);
        }

        if answer.is_ok() {
            let read_fd = user_abi::sys_open_at(AT_FDCWD, FILE_PATH.as_ptr() as usize, OPEN_READ);
            if is_error(read_fd) {
                answer = Err(logic::Reason::Fault);
            } else {
                let mut back = [0u8; FILE_BYTES];
                let mut got = 0usize;
                while got < FILE_BYTES {
                    let count = user_abi::sys_read(read_fd, &mut back[got..]);
                    if is_error(count) || count == 0 {
                        break;
                    }
                    got += count;
                }
                let _ = user_abi::sys_close(read_fd);
                if got != FILE_BYTES || back != payload {
                    answer = Err(logic::Reason::Answer);
                }
            }
        }

        if answer.is_ok() {
            let mut record = [0u8; 16];
            let status = user_abi::sys_stat(FILE_PATH.as_ptr() as usize, &mut record);
            if is_error(status) {
                answer = Err(logic::Reason::Fault);
            } else {
                let (kind, size) = stat_words(&record);
                if kind != FILE_KIND_FILE || size != FILE_BYTES {
                    answer = Err(logic::Reason::Answer);
                }
            }
        }

        if answer.is_ok() {
            let fd =
                user_abi::sys_open_at(AT_FDCWD, FILE_PATH.as_ptr() as usize, OPEN_WRITE_CREATE);
            if is_error(fd) {
                answer = Err(logic::Reason::Fault);
            } else {
                if is_error(user_abi::sys_set_length(fd, 10)) {
                    answer = Err(logic::Reason::Fault);
                }
                let _ = user_abi::sys_close(fd);
            }
        }
        if answer.is_ok() {
            let mut record = [0u8; 16];
            let status = user_abi::sys_stat(FILE_PATH.as_ptr() as usize, &mut record);
            if is_error(status) {
                answer = Err(logic::Reason::Fault);
            } else {
                let (_, size) = stat_words(&record);
                if size != 10 {
                    answer = Err(logic::Reason::Answer);
                }
            }
        }

        let cleaned = removed_or_absent(user_abi::sys_remove_path_at(
            AT_FDCWD,
            FILE_PATH.as_ptr() as usize,
        ));
        if !cleaned && answer.is_ok() {
            return Err(logic::Reason::Cleanup);
        }
        timed(answer, budget)
    }

    /// `dir-roundtrip`: make a directory, create an entry, list it, rename the
    /// entry, see the non-empty directory refused, then remove everything.
    fn dir_roundtrip(budget: logic::Budget) -> Result<(), logic::Reason> {
        let _ = user_abi::sys_remove_path_at(AT_FDCWD, CHILD_PATH.as_ptr() as usize);
        let _ = user_abi::sys_remove_path_at(AT_FDCWD, MOVED_PATH.as_ptr() as usize);
        let _ = user_abi::sys_remove_path_at(AT_FDCWD, DIR_PATH.as_ptr() as usize);

        let mut answer = Ok(());
        if is_error(user_abi::sys_create_dir_at(
            AT_FDCWD,
            DIR_PATH.as_ptr() as usize,
        )) {
            return Err(logic::Reason::Fault);
        }
        let child = user_abi::sys_open(CHILD_PATH.as_ptr() as usize, OPEN_WRITE_CREATE);
        if is_error(child) {
            answer = Err(logic::Reason::Fault);
        } else {
            let _ = user_abi::sys_close(child);
        }

        if answer.is_ok() {
            let mut entry = [0u8; 64];
            let mut listed = 0usize;
            loop {
                let count = user_abi::sys_read_dir(DIR_PATH.as_ptr() as usize, listed, &mut entry);
                if is_error(count) || count == 0 {
                    break;
                }
                listed += 1;
                if listed > 8 {
                    break;
                }
            }
            if listed == 0 {
                answer = Err(logic::Reason::Answer);
            }
        }

        if answer.is_ok() {
            let renamed = user_abi::sys_rename_at(
                AT_FDCWD,
                CHILD_PATH.as_ptr() as usize,
                AT_FDCWD,
                MOVED_PATH.as_ptr() as usize,
            );
            if is_error(renamed) {
                answer = Err(logic::Reason::Fault);
            }
        }

        if answer.is_ok() {
            let refused = user_abi::sys_remove_path_at(AT_FDCWD, DIR_PATH.as_ptr() as usize);
            if !is_error(refused) {
                answer = Err(logic::Reason::Answer);
            }
        }

        let child_removed = user_abi::sys_remove_path_at(AT_FDCWD, CHILD_PATH.as_ptr() as usize);
        let moved_removed = user_abi::sys_remove_path_at(AT_FDCWD, MOVED_PATH.as_ptr() as usize);
        let dir_removed = user_abi::sys_remove_path_at(AT_FDCWD, DIR_PATH.as_ptr() as usize);
        let cleaned = removed_or_absent(child_removed)
            && removed_or_absent(moved_removed)
            && removed_or_absent(dir_removed);
        if !cleaned && answer.is_ok() {
            return Err(logic::Reason::Cleanup);
        }
        timed(answer, budget)
    }

    /// `ipc-roundtrip`: a pipe carries four bytes both ways and a shared
    /// region is mapped, written, read and removed.
    fn ipc_roundtrip(budget: logic::Budget) -> Result<(), logic::Reason> {
        let pair = user_abi::sys_pipe();
        if is_error(pair) {
            return Err(logic::Reason::Fault);
        }
        let read_end = pair & 0xFFFF;
        let write_end = pair >> 16;
        let written = user_abi::sys_write(write_end, b"ping");
        let mut buffer = [0u8; 4];
        let read = user_abi::sys_read(read_end, &mut buffer);
        let _ = user_abi::sys_close(read_end);
        let _ = user_abi::sys_close(write_end);
        if is_error(written) || written != 4 || is_error(read) || read != 4 || &buffer != b"ping" {
            return Err(logic::Reason::Answer);
        }

        let region = user_abi::sys_shm_get(SHM_KEY, 4096, IPC_CREAT);
        if is_error(region) {
            return Err(logic::Reason::Fault);
        }
        let base = user_abi::sys_shm_at(region, 0, PROT_READ_WRITE);
        if is_error(base) {
            let _ = user_abi::sys_shm_remove(region);
            return Err(logic::Reason::Fault);
        }
        let mut answer = Ok(());
        // SAFETY: `shm_at` mapped a page writable at `base`; the case owns the
        // region until it detaches below.
        unsafe {
            core::ptr::write_volatile(base as *mut u8, 0x5a);
            if core::ptr::read_volatile(base as *const u8) != 0x5a {
                answer = Err(logic::Reason::Answer);
            }
        }
        let detached = user_abi::sys_shm_dt(base);
        let removed = user_abi::sys_shm_remove(region);
        if (is_error(detached) || is_error(removed)) && answer.is_ok() {
            answer = Err(logic::Reason::Cleanup);
        }
        timed(answer, budget)
    }

    /// `error-arguments`: bad paths, descriptors and short records answer
    /// errors and the caller keeps running.
    fn error_arguments(budget: logic::Budget) -> Result<(), logic::Reason> {
        let mut answer = Ok(());

        let missing = user_abi::sys_open(ABSENT_PATH.as_ptr() as usize, OPEN_READ);
        if !is_error(missing) || decode_error(missing) != Some(NOT_FOUND) {
            answer = Err(logic::Reason::Answer);
        }

        let mut buffer = [0u8; 8];
        if !is_error(user_abi::sys_read(0x7FFF, &mut buffer)) {
            answer = Err(logic::Reason::Answer);
        }
        if !is_error(user_abi::sys_set_length(0x7FFF, 1)) {
            answer = Err(logic::Reason::Answer);
        }
        if !is_error(user_abi::sys_close(0x7FFF)) {
            answer = Err(logic::Reason::Answer);
        }

        let mut record = [0u8; 16];
        let missing_stat = user_abi::sys_stat(ABSENT_PATH.as_ptr() as usize, &mut record);
        if !is_error(missing_stat) || decode_error(missing_stat) != Some(NOT_FOUND) {
            answer = Err(logic::Reason::Answer);
        }

        let _ = user_abi::sys_remove_path_at(AT_FDCWD, ERR_PATH.as_ptr() as usize);
        let fd = user_abi::sys_open(ERR_PATH.as_ptr() as usize, OPEN_WRITE_CREATE);
        if is_error(fd) {
            return Err(logic::Reason::Fault);
        }
        let _ = user_abi::sys_close(fd);
        let mut short = [0u8; 2];
        let permission = user_abi::sys_permission_metadata(ERR_PATH.as_ptr() as usize, &mut short);
        if !is_error(permission) || decode_error(permission) != Some(INVALID_ARGUMENT) {
            answer = Err(logic::Reason::Answer);
        }
        let timestamps = user_abi::sys_file_timestamps(ERR_PATH.as_ptr() as usize, &mut short);
        if !is_error(timestamps) || decode_error(timestamps) != Some(INVALID_ARGUMENT) {
            answer = Err(logic::Reason::Answer);
        }

        let works = user_abi::sys_open(ERR_PATH.as_ptr() as usize, OPEN_READ);
        if is_error(works) {
            answer = Err(logic::Reason::Answer);
        } else {
            let _ = user_abi::sys_close(works);
        }
        let cleaned = removed_or_absent(user_abi::sys_remove_path_at(
            AT_FDCWD,
            ERR_PATH.as_ptr() as usize,
        ));
        if !cleaned && answer.is_ok() {
            return Err(logic::Reason::Cleanup);
        }
        timed(answer, budget)
    }

    /// `metadata-records`: stat, permission metadata and timestamps describe
    /// a file this caller made, through the path and descriptor shapes.
    fn metadata_records(budget: logic::Budget) -> Result<(), logic::Reason> {
        let _ = user_abi::sys_remove_path_at(AT_FDCWD, META_PATH.as_ptr() as usize);
        let fd = user_abi::sys_open(META_PATH.as_ptr() as usize, OPEN_WRITE_CREATE);
        if is_error(fd) {
            return Err(logic::Reason::Fault);
        }
        let written = user_abi::sys_write(fd, b"meta");
        let _ = user_abi::sys_close(fd);
        let mut answer = if is_error(written) || written != 4 {
            Err(logic::Reason::Answer)
        } else {
            Ok(())
        };

        let mut record = [0u8; 16];
        let status = user_abi::sys_stat(META_PATH.as_ptr() as usize, &mut record);
        if is_error(status) {
            answer = Err(logic::Reason::Fault);
        } else {
            let (kind, size) = stat_words(&record);
            if kind != FILE_KIND_FILE || size != 4 {
                answer = Err(logic::Reason::Answer);
            }
        }

        if answer.is_ok() {
            let fd = user_abi::sys_open(META_PATH.as_ptr() as usize, OPEN_READ);
            if is_error(fd) {
                answer = Err(logic::Reason::Fault);
            } else {
                let mut by_fd = [0u8; 16];
                let status = user_abi::sys_stat_fd(fd, &mut by_fd);
                let _ = user_abi::sys_close(fd);
                if is_error(status) {
                    answer = Err(logic::Reason::Fault);
                } else {
                    let (_, size) = stat_words(&by_fd);
                    if size != 4 {
                        answer = Err(logic::Reason::Answer);
                    }
                }
            }
        }

        let mut permission = [0u8; PERMISSION_METADATA_RECORD_SIZE];
        let status =
            user_abi::sys_permission_metadata(META_PATH.as_ptr() as usize, &mut permission);
        if is_error(status) {
            answer = Err(logic::Reason::Fault);
        } else {
            let uid = u32_at(&permission, PERMISSION_METADATA_RECORD_OWNER_UID_OFFSET) as usize;
            let gid = u32_at(&permission, PERMISSION_METADATA_RECORD_OWNER_GID_OFFSET) as usize;
            let mode = u16_at(&permission, PERMISSION_METADATA_RECORD_MODE_OFFSET);
            if uid != user_abi::sys_get_uid() || gid != user_abi::sys_get_gid() || mode == 0 {
                answer = Err(logic::Reason::Answer);
            }
        }

        let mut timestamps = [0u8; FILE_TIMESTAMPS_RECORD_SIZE];
        let status = user_abi::sys_file_timestamps(META_PATH.as_ptr() as usize, &mut timestamps);
        if is_error(status) {
            answer = Err(logic::Reason::Fault);
        }

        let cleaned = removed_or_absent(user_abi::sys_remove_path_at(
            AT_FDCWD,
            META_PATH.as_ptr() as usize,
        ));
        if !cleaned && answer.is_ok() {
            return Err(logic::Reason::Cleanup);
        }
        timed(answer, budget)
    }

    /// One path under `many/`, built on the stack with a NUL terminator.
    fn many_path(index: usize) -> [u8; 32] {
        let mut path = [0u8; 32];
        path[..MANY_PREFIX.len()].copy_from_slice(MANY_PREFIX);
        let at = MANY_PREFIX.len();
        path[at] = b'0' + (index / 10) as u8;
        path[at + 1] = b'0' + (index % 10) as u8;
        // The last byte stays zero for the terminator.
        path
    }

    /// `many-files`: create a directory of small files, list them all, remove
    /// them and the directory.  Heavier than the quick cases, so full only.
    fn many_files(budget: logic::Budget) -> Result<(), logic::Reason> {
        let _ = user_abi::sys_remove_path_at(AT_FDCWD, MANY_DIR.as_ptr() as usize);
        if is_error(user_abi::sys_create_dir_at(
            AT_FDCWD,
            MANY_DIR.as_ptr() as usize,
        )) {
            return Err(logic::Reason::Fault);
        }
        let count = core::cmp::min(budget.iterations, 48);
        let mut answer = Ok(());
        let mut done = 0usize;
        while done < count {
            let path = many_path(done);
            let fd = user_abi::sys_open(path.as_ptr() as usize, OPEN_WRITE_CREATE);
            if is_error(fd) {
                answer = Err(logic::Reason::Fault);
                break;
            }
            let _ = user_abi::sys_close(fd);
            done += 1;
            if budget.stop(done, now()) == Some(logic::Stop::Timeout) {
                answer = Err(logic::Reason::Timeout);
                break;
            }
        }

        if answer.is_ok() {
            let mut entry = [0u8; 64];
            let mut listed = 0usize;
            loop {
                let bytes = user_abi::sys_read_dir(MANY_DIR.as_ptr() as usize, listed, &mut entry);
                if is_error(bytes) || bytes == 0 {
                    break;
                }
                listed += 1;
                if listed > count + 8 {
                    break;
                }
            }
            if listed < count {
                answer = Err(logic::Reason::Answer);
            }
        }

        let mut cleaned = true;
        for index in 0..done {
            let path = many_path(index);
            if !removed_or_absent(user_abi::sys_remove_path_at(
                AT_FDCWD,
                path.as_ptr() as usize,
            )) {
                cleaned = false;
            }
        }
        if !removed_or_absent(user_abi::sys_remove_path_at(
            AT_FDCWD,
            MANY_DIR.as_ptr() as usize,
        )) {
            cleaned = false;
        }
        if !cleaned && answer.is_ok() {
            return Err(logic::Reason::Cleanup);
        }
        if answer.is_ok() && budget.expired(now()) {
            return Err(logic::Reason::Timeout);
        }
        answer
    }

    /// `large-write`: write many blocks in a row and read back every one.
    fn large_write(budget: logic::Budget) -> Result<(), logic::Reason> {
        let _ = user_abi::sys_remove_path_at(AT_FDCWD, LARGE_PATH.as_ptr() as usize);
        let fd = user_abi::sys_open(LARGE_PATH.as_ptr() as usize, OPEN_WRITE_CREATE);
        if is_error(fd) {
            return Err(logic::Reason::Fault);
        }
        let mut answer = Ok(());
        let mut chunk = [0u8; CHUNK_BYTES];
        let mut index = 0usize;
        while index < LARGE_CHUNKS {
            for (offset, byte) in chunk.iter_mut().enumerate() {
                *byte = ((index * 31 + offset) % 251) as u8;
            }
            let written = user_abi::sys_write(fd, &chunk);
            if is_error(written) || written != CHUNK_BYTES {
                answer = Err(logic::Reason::Answer);
                break;
            }
            index += 1;
            if budget.stop(index, now()) == Some(logic::Stop::Timeout) {
                answer = Err(logic::Reason::Timeout);
                break;
            }
        }
        let _ = user_abi::sys_close(fd);

        if answer.is_ok() {
            let read_fd = user_abi::sys_open(LARGE_PATH.as_ptr() as usize, OPEN_READ);
            if is_error(read_fd) {
                answer = Err(logic::Reason::Fault);
            } else {
                let mut back = [0u8; CHUNK_BYTES];
                let mut read_index = 0usize;
                while read_index < LARGE_CHUNKS {
                    let mut got = 0usize;
                    while got < CHUNK_BYTES {
                        let count = user_abi::sys_read(read_fd, &mut back[got..]);
                        if is_error(count) || count == 0 {
                            break;
                        }
                        got += count;
                    }
                    if got != CHUNK_BYTES {
                        answer = Err(logic::Reason::Answer);
                        break;
                    }
                    for (offset, byte) in back.iter().enumerate() {
                        if *byte != ((read_index * 31 + offset) % 251) as u8 {
                            answer = Err(logic::Reason::Answer);
                            break;
                        }
                    }
                    if answer.is_err() {
                        break;
                    }
                    read_index += 1;
                    if budget.stop(read_index + LARGE_CHUNKS, now()) == Some(logic::Stop::Timeout) {
                        answer = Err(logic::Reason::Timeout);
                        break;
                    }
                }
                let _ = user_abi::sys_close(read_fd);
            }
        }

        let cleaned = removed_or_absent(user_abi::sys_remove_path_at(
            AT_FDCWD,
            LARGE_PATH.as_ptr() as usize,
        ));
        if !cleaned && answer.is_ok() {
            return Err(logic::Reason::Cleanup);
        }
        if answer.is_ok() && budget.expired(now()) {
            return Err(logic::Reason::Timeout);
        }
        answer
    }

    /// `signal-terminates`: `SIGKILL` ends a sleeping process with status
    /// 137, cannot be caught or blocked, and ignores a nearly full signal ring.
    ///
    /// The child asserts the two refusals and queues seven ordinary signals
    /// before it announces readiness and sleeps.  A handler install or mask
    /// containing bit 9 that succeeded would make the child exit with its own
    /// error status instead, which the parent's wait reports as an answer
    /// failure.  The parent kills, checks the status, checks a second wait and
    /// a send to the dead pid are both `NotFound`.
    fn signal_terminates(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let ready = user_abi::sys_pipe();
        if is_error(ready) {
            return Err(logic::Reason::Fault);
        }
        let (ready_read, ready_write) = pipe_ends(ready);
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let _ = user_abi::sys_close(ready_read);
            let caught = user_abi::sys_set_signal_handler(user_abi::SIGKILL, 1, 0x1000);
            if !is_error(caught) || decode_error(caught) != Some(INVALID_ARGUMENT) {
                user_abi::sys_exit(90);
            }
            let blocked = user_abi::sys_set_signal_mask(1 << user_abi::SIGKILL);
            if !is_error(blocked) || decode_error(blocked) != Some(INVALID_ARGUMENT) {
                user_abi::sys_exit(91);
            }
            let pid = user_abi::sys_get_pid();
            for _ in 0..7 {
                if user_abi::sys_send_signal(pid, user_abi::SIGUSR1, 0) != 0 {
                    user_abi::sys_exit(92);
                }
            }
            if user_abi::sys_write(ready_write, b"r") != 1 {
                user_abi::sys_exit(93);
            }
            let _ = user_abi::sys_close(ready_write);
            let _ = user_abi::sys_sleep(2_000_000);
            user_abi::sys_exit(94);
        }
        let _ = user_abi::sys_close(ready_write);
        let mut ready_byte = [0u8; 1];
        let count = user_abi::sys_read(ready_read, &mut ready_byte);
        let _ = user_abi::sys_close(ready_read);
        if is_error(count) || count != 1 {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Answer);
        }
        let sent = user_abi::sys_send_signal(child, user_abi::SIGKILL, 0);
        if sent != 0 {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(if is_error(sent) {
                logic::Reason::Fault
            } else {
                logic::Reason::Answer
            });
        }
        let status = user_abi::sys_wait_process_of(child);
        if is_error(status) {
            return Err(logic::Reason::Fault);
        }
        if status != user_abi::PROCESS_TERMINATED_STATUS {
            return Err(logic::Reason::Answer);
        }
        let second = user_abi::sys_wait_process_of(child);
        if !is_error(second) || decode_error(second) != Some(NOT_FOUND) {
            return Err(logic::Reason::Answer);
        }
        let dead = user_abi::sys_send_signal(child, user_abi::SIGKILL, 0);
        if !is_error(dead) || decode_error(dead) != Some(NOT_FOUND) {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `kill-releases-a-writer`: killing the only holder of a pipe's write end
    /// releases its descriptor, so the parent's read sees end of file.
    fn kill_releases_a_writer(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let ready = user_abi::sys_pipe();
        let data = user_abi::sys_pipe();
        if is_error(ready) || is_error(data) {
            return Err(logic::Reason::Fault);
        }
        let (ready_read, ready_write) = pipe_ends(ready);
        let (data_read, data_write) = pipe_ends(data);
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let _ = user_abi::sys_close(ready_read);
            let _ = user_abi::sys_close(data_read);
            if user_abi::sys_write(ready_write, b"r") != 1 {
                user_abi::sys_exit(90);
            }
            let _ = user_abi::sys_close(ready_write);
            let _ = user_abi::sys_sleep(2_000_000);
            user_abi::sys_exit(91);
        }
        let _ = user_abi::sys_close(ready_write);
        let _ = user_abi::sys_close(data_write);
        let mut ready_byte = [0u8; 1];
        let count = user_abi::sys_read(ready_read, &mut ready_byte);
        let _ = user_abi::sys_close(ready_read);
        if is_error(count) || count != 1 {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Answer);
        }
        let sent = user_abi::sys_send_signal(child, user_abi::SIGKILL, 0);
        if sent != 0 {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Fault);
        }
        let status = user_abi::sys_wait_process_of(child);
        if is_error(status) {
            let _ = user_abi::sys_close(data_read);
            return Err(logic::Reason::Fault);
        }
        if status != user_abi::PROCESS_TERMINATED_STATUS {
            let _ = user_abi::sys_close(data_read);
            return Err(logic::Reason::Answer);
        }
        let mut byte = [0u8; 1];
        let eof = user_abi::sys_read(data_read, &mut byte);
        let _ = user_abi::sys_close(data_read);
        if is_error(eof) || eof != 0 {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `thread-lifecycle`: spawn a thread on a mapped stack, join it for its
    /// status and shared page write, and prove a second join is `NotFound` and
    /// another process cannot join it.
    fn thread_lifecycle(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let page = user_abi::sys_mmap(
            0,
            user_abi::MMAP_BYTES,
            PROT_READ_WRITE,
            user_abi::MAP_ANONYMOUS_PRIVATE,
        );
        let stack = user_abi::sys_mmap(
            0,
            user_abi::MMAP_BYTES,
            PROT_READ_WRITE,
            user_abi::MAP_ANONYMOUS_PRIVATE,
        );
        if is_error(page) || is_error(stack) {
            return Err(logic::Reason::Fault);
        }
        let tid =
            user_abi::sys_thread_spawn(thread_writes_and_exits, page, stack + user_abi::MMAP_BYTES);
        if is_error(tid) {
            return Err(logic::Reason::Fault);
        }
        let status = user_abi::sys_wait_thread(tid);
        if is_error(status) {
            return Err(logic::Reason::Fault);
        }
        if status != THREAD_EXIT {
            return Err(logic::Reason::Answer);
        }
        // SAFETY: the page was mapped writable above and the thread finished
        // before the wait answered.
        let written = unsafe { core::ptr::read_volatile(page as *const u8) };
        if written != THREAD_SHARED_BYTE {
            return Err(logic::Reason::Answer);
        }
        let second = user_abi::sys_wait_thread(tid);
        if !is_error(second) || decode_error(second) != Some(NOT_FOUND) {
            return Err(logic::Reason::Answer);
        }
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let answer = user_abi::sys_wait_thread(tid);
            if is_error(answer) && decode_error(answer) == Some(NOT_FOUND) {
                user_abi::sys_exit(0);
            }
            user_abi::sys_exit(1);
        }
        let child_status = user_abi::sys_wait_process_of(child);
        if is_error(child_status) {
            return Err(logic::Reason::Fault);
        }
        if child_status != 0 {
            return Err(logic::Reason::Answer);
        }
        let _ = user_abi::sys_munmap(page, user_abi::MMAP_BYTES);
        let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
        timed(Ok(()), budget)
    }

    /// `thread-churn`: spawn and join more threads than the task table holds,
    /// sequentially, proving each join returns the slot for the next spawn.
    fn thread_churn(budget: logic::Budget) -> Result<(), logic::Reason> {
        let stack = user_abi::sys_mmap(
            0,
            user_abi::MMAP_BYTES,
            PROT_READ_WRITE,
            user_abi::MAP_ANONYMOUS_PRIVATE,
        );
        if is_error(stack) {
            return Err(logic::Reason::Fault);
        }
        for index in 0..CHURN_THREADS {
            if budget.expired(now()) {
                let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
                return Err(logic::Reason::Timeout);
            }
            let expected = index + 1;
            let tid = user_abi::sys_thread_spawn(
                thread_exits_with,
                expected,
                stack + user_abi::MMAP_BYTES,
            );
            if is_error(tid) {
                let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
                return Err(logic::Reason::Fault);
            }
            let status = user_abi::sys_wait_thread(tid);
            if is_error(status) {
                let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
                return Err(logic::Reason::Fault);
            }
            if status != expected {
                let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
                return Err(logic::Reason::Answer);
            }
        }
        let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
        timed(Ok(()), budget)
    }

    /// Read one word of a process detail record at its ABI offset.
    fn detail_word(record: &[u8; user_abi::PROCESS_DETAIL_RECORD_SIZE], offset: usize) -> usize {
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&record[offset..offset + 8]);
        usize::from_le_bytes(bytes)
    }

    /// `query-wait-reason`: a parked process reports its wait reason and the
    /// pid it waits for through `QueryProcess`.
    fn query_wait_reason(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let ready = user_abi::sys_pipe();
        let gate = user_abi::sys_pipe();
        if is_error(ready) || is_error(gate) {
            return Err(logic::Reason::Fault);
        }
        let (ready_read, ready_write) = pipe_ends(ready);
        let (gate_read, gate_write) = pipe_ends(gate);
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let _ = user_abi::sys_close(ready_read);
            let _ = user_abi::sys_close(gate_write);
            let grandchild = user_abi::sys_fork();
            if is_error(grandchild) {
                user_abi::sys_exit(90);
            }
            if grandchild == 0 {
                let _ = user_abi::sys_close(ready_write);
                let mut byte = [0u8; 1];
                let _ = user_abi::sys_read(gate_read, &mut byte);
                user_abi::sys_exit(0);
            }
            let _ = user_abi::sys_close(gate_read);
            if !write_pid(ready_write, grandchild) {
                user_abi::sys_exit(91);
            }
            let _ = user_abi::sys_close(ready_write);
            let status = user_abi::sys_wait_process_of(grandchild);
            user_abi::sys_exit(if status == 0 { 0 } else { 92 });
        }
        let _ = user_abi::sys_close(ready_write);
        let _ = user_abi::sys_close(gate_read);
        let grandchild = match read_pid(ready_read) {
            Ok(pid) => pid,
            Err(reason) => {
                let _ = user_abi::sys_close(ready_read);
                let _ = user_abi::sys_write(gate_write, b"x");
                let _ = user_abi::sys_close(gate_write);
                let _ = user_abi::sys_wait_process_of(child);
                return Err(reason);
            }
        };
        let _ = user_abi::sys_close(ready_read);
        let parked = poll_until(budget, || {
            let mut record = [0u8; user_abi::PROCESS_DETAIL_RECORD_SIZE];
            if user_abi::sys_query_process(child, &mut record) != 0 {
                return false;
            }
            detail_word(&record, user_abi::PROCESS_DETAIL_RECORD_STATE_OFFSET)
                == user_abi::PROCESS_STATE_BLOCKED
                && detail_word(&record, user_abi::PROCESS_DETAIL_RECORD_WAIT_KIND_OFFSET)
                    == user_abi::PROCESS_WAIT_PROCESS
                && detail_word(&record, user_abi::PROCESS_DETAIL_RECORD_WAIT_DETAIL_OFFSET)
                    == grandchild
        });
        let _ = user_abi::sys_write(gate_write, b"x");
        let _ = user_abi::sys_close(gate_write);
        if let Err(reason) = parked {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(reason);
        }
        let status = user_abi::sys_wait_process_of(child);
        if is_error(status) {
            return Err(logic::Reason::Fault);
        }
        if status != 0 {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `query-zombie-and-threads`: a zombie reports its status and reported
    /// bit before and after a wait, a live thread counts toward `thread_count`,
    /// and the two listings split processes from threads.
    fn query_zombie_and_threads(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            user_abi::sys_exit(42);
        }
        let zombie = poll_until(budget, || {
            let mut record = [0u8; user_abi::PROCESS_DETAIL_RECORD_SIZE];
            if user_abi::sys_query_process(child, &mut record) != 0 {
                return false;
            }
            detail_word(&record, user_abi::PROCESS_DETAIL_RECORD_STATE_OFFSET)
                == user_abi::PROCESS_STATE_FINISHED
                && detail_word(&record, user_abi::PROCESS_DETAIL_RECORD_STATUS_OFFSET) == 42
                && detail_word(
                    &record,
                    user_abi::PROCESS_DETAIL_RECORD_STATUS_REPORTED_OFFSET,
                ) == 0
        });
        if let Err(reason) = zombie {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(reason);
        }
        let status = user_abi::sys_wait_process_of(child);
        if is_error(status) {
            return Err(logic::Reason::Fault);
        }
        if status != 42 {
            return Err(logic::Reason::Answer);
        }
        let mut record = [0u8; user_abi::PROCESS_DETAIL_RECORD_SIZE];
        if user_abi::sys_query_process(child, &mut record) != 0 {
            return Err(logic::Reason::Answer);
        }
        if detail_word(
            &record,
            user_abi::PROCESS_DETAIL_RECORD_STATUS_REPORTED_OFFSET,
        ) != 1
            || detail_word(&record, user_abi::PROCESS_DETAIL_RECORD_STATUS_OFFSET) != 42
        {
            return Err(logic::Reason::Answer);
        }

        let gate = user_abi::sys_pipe();
        let stack = user_abi::sys_mmap(
            0,
            user_abi::MMAP_BYTES,
            PROT_READ_WRITE,
            user_abi::MAP_ANONYMOUS_PRIVATE,
        );
        if is_error(gate) || is_error(stack) {
            return Err(logic::Reason::Fault);
        }
        let (gate_read, gate_write) = pipe_ends(gate);
        let tid =
            user_abi::sys_thread_spawn(thread_reads_gate, gate_read, stack + user_abi::MMAP_BYTES);
        if is_error(tid) {
            let _ = user_abi::sys_close(gate_read);
            let _ = user_abi::sys_close(gate_write);
            return Err(logic::Reason::Fault);
        }
        let self_pid = user_abi::sys_get_pid();
        let mut record = [0u8; user_abi::PROCESS_DETAIL_RECORD_SIZE];
        let answered = user_abi::sys_query_process(self_pid, &mut record) == 0;
        let count = detail_word(&record, user_abi::PROCESS_DETAIL_RECORD_THREAD_COUNT_OFFSET);
        let mut listing = [0u8; LISTING_BYTES];
        let process_count = user_abi::sys_list_processes(&mut listing);
        let mut listed_processes = 0usize;
        if !is_error(process_count) {
            for index in 0..process_count {
                let entry = process_record(&listing, index);
                if entry[0] == self_pid {
                    listed_processes += 1;
                    if entry[8] != self_pid {
                        return Err(logic::Reason::Answer);
                    }
                }
            }
        }
        let thread_count = user_abi::sys_list_threads(&mut listing);
        let mut listed_threads = 0usize;
        if !is_error(thread_count) {
            for index in 0..thread_count {
                if process_record(&listing, index)[0] == self_pid {
                    listed_threads += 1;
                }
            }
        }
        let _ = user_abi::sys_write(gate_write, b"x");
        let _ = user_abi::sys_close(gate_write);
        let _ = user_abi::sys_close(gate_read);
        let joined = user_abi::sys_wait_thread(tid);
        let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
        if !answered || count != 2 || listed_processes != 1 || listed_threads != 2 {
            return Err(logic::Reason::Answer);
        }
        if is_error(joined) {
            return Err(logic::Reason::Fault);
        }
        if joined != 0 {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `query-name`: a child names itself with `Prctl` and the parent reads
    /// the name back through `QueryProcess`.
    fn query_name(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let ready = user_abi::sys_pipe();
        let gate = user_abi::sys_pipe();
        if is_error(ready) || is_error(gate) {
            return Err(logic::Reason::Fault);
        }
        let (ready_read, ready_write) = pipe_ends(ready);
        let (gate_read, gate_write) = pipe_ends(gate);
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let _ = user_abi::sys_close(ready_read);
            let _ = user_abi::sys_close(gate_write);
            if user_abi::sys_prctl(user_abi::PR_SET_NAME, CHILD_NAME.as_ptr() as usize) != 0 {
                user_abi::sys_exit(90);
            }
            if user_abi::sys_write(ready_write, b"r") != 1 {
                user_abi::sys_exit(91);
            }
            let _ = user_abi::sys_close(ready_write);
            let mut byte = [0u8; 1];
            let _ = user_abi::sys_read(gate_read, &mut byte);
            user_abi::sys_exit(0);
        }
        let _ = user_abi::sys_close(ready_write);
        let _ = user_abi::sys_close(gate_read);
        let mut ready_byte = [0u8; 1];
        let ready_count = user_abi::sys_read(ready_read, &mut ready_byte);
        let _ = user_abi::sys_close(ready_read);
        let _ = user_abi::sys_write(gate_write, b"x");
        let _ = user_abi::sys_close(gate_write);
        if is_error(ready_count) || ready_count != 1 {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Answer);
        }
        let mut record = [0u8; user_abi::PROCESS_DETAIL_RECORD_SIZE];
        if user_abi::sys_query_process(child, &mut record) != 0 {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Answer);
        }
        let name_len = detail_word(&record, user_abi::PROCESS_DETAIL_RECORD_NAME_LEN_OFFSET);
        let name_at = user_abi::PROCESS_DETAIL_RECORD_NAME_OFFSET;
        if name_len != CHILD_NAME_LEN
            || &record[name_at..name_at + CHILD_NAME_LEN] != b"named-child"
        {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Answer);
        }
        let status = user_abi::sys_wait_process_of(child);
        if is_error(status) {
            return Err(logic::Reason::Fault);
        }
        if status != 0 {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// A helper that exits with a nonzero status when a field of the detail
    /// record is not the value the case expects.
    fn expect_detail(
        record: &[u8; user_abi::PROCESS_DETAIL_RECORD_SIZE],
        offset: usize,
        value: usize,
    ) -> bool {
        detail_word(record, offset) == value
    }

    /// `stack-guard`: a child writes one byte just below its stack page and
    /// dies from the guard fault instead of corrupting an adjacent image page.
    fn stack_guard(budget: logic::Budget) -> Result<(), logic::Reason> {
        drain_children(budget)?;
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let mut marker = [0u8; 16];
            // SAFETY: the marker is a live local on this task's own stack.
            unsafe { core::ptr::write_volatile(&mut marker[0], 0x5a) };
            let address = core::ptr::addr_of!(marker) as usize;
            let stack_page = address & !(STACK_PAGE_BYTES - 1);
            // SAFETY: the guard page is unmapped by the layout; the write is
            // the fault this case requires, so a successful store exits zero.
            unsafe { core::ptr::write_volatile((stack_page - 8) as *mut u8, 1) };
            user_abi::sys_exit(0);
        }
        let status = user_abi::sys_wait_process_of(child);
        if is_error(status) {
            return Err(logic::Reason::Fault);
        }
        if status != FAULT_EXIT_STATUS {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `identity-drop`: lower a forked child to a registered uid/gid, check
    /// that its files obey mode bits, that administrative calls refuse it,
    /// and that fork, spawn and the process record carry the new identity.
    fn identity_drop(budget: logic::Budget) -> Result<(), logic::Reason> {
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            // Root work: make two files, write one, and set their owners/modes.
            let uid_path = ID_UID_PATH.as_ptr() as usize;
            let root_path = ID_ROOT_PATH.as_ptr() as usize;
            for path in [ID_UID_PATH, ID_ROOT_PATH] {
                let fd = user_abi::sys_open(path.as_ptr() as usize, OPEN_WRITE_CREATE);
                if is_error(fd) {
                    user_abi::sys_exit(80);
                }
                if path == ID_UID_PATH && user_abi::sys_write(fd, b"hi") != 2 {
                    let _ = user_abi::sys_close(fd);
                    user_abi::sys_exit(81);
                }
                let _ = user_abi::sys_close(fd);
            }
            let all = user_abi::SECURITY_DESCRIPTOR_UPDATE_MODE
                | user_abi::SECURITY_DESCRIPTOR_UPDATE_OWNER_UID
                | user_abi::SECURITY_DESCRIPTOR_UPDATE_OWNER_GID;
            if user_abi::sys_set_security_descriptor(ID_UID_TEXT, all, 0o600, 1000, 1000) != 0 {
                user_abi::sys_exit(82);
            }
            if user_abi::sys_set_security_descriptor(
                ID_ROOT_TEXT,
                user_abi::SECURITY_DESCRIPTOR_UPDATE_MODE,
                0o600,
                0,
                0,
            ) != 0
            {
                user_abi::sys_exit(83);
            }
            if user_abi::sys_add_user("guest1000", 1000, 1000, "/tmp/systest/home") != 0 {
                user_abi::sys_exit(84);
            }
            // Lower the group while still root, then the user id.
            if user_abi::sys_set_gid(1000) != 0 {
                user_abi::sys_exit(85);
            }
            if user_abi::sys_set_uid(1000) != 0 {
                user_abi::sys_exit(86);
            }
            if user_abi::sys_get_uid() != 1000 || user_abi::sys_get_gid() != 1000 {
                user_abi::sys_exit(87);
            }
            // Owned file is readable; root's is denied by its mode bits.
            let fd = user_abi::sys_open(uid_path, OPEN_READ);
            if is_error(fd) {
                user_abi::sys_exit(88);
            }
            let mut bytes = [0u8; 4];
            let count = user_abi::sys_read(fd, &mut bytes);
            let _ = user_abi::sys_close(fd);
            if is_error(count) || count != 2 || &bytes[..2] != b"hi" {
                user_abi::sys_exit(89);
            }
            let denied_read = user_abi::sys_open(root_path, OPEN_READ);
            if !is_error(denied_read)
                || decode_error(denied_read) != Some(user_abi::Error::PermissionDenied)
            {
                if !is_error(denied_read) {
                    let _ = user_abi::sys_close(denied_read);
                }
                user_abi::sys_exit(90);
            }
            let denied_write = user_abi::sys_open(root_path, OPEN_WRITE_CREATE);
            if !is_error(denied_write)
                || decode_error(denied_write) != Some(user_abi::Error::PermissionDenied)
            {
                if !is_error(denied_write) {
                    let _ = user_abi::sys_close(denied_write);
                }
                user_abi::sys_exit(91);
            }
            // Administrative calls refuse a lowered caller.
            if decode_error(user_abi::sys_add_user(
                "guest2",
                1001,
                1001,
                "/tmp/systest/home",
            )) != Some(user_abi::Error::PermissionDenied)
            {
                user_abi::sys_exit(92);
            }
            if decode_error(user_abi::sys_set_security_descriptor(
                ID_ROOT_TEXT,
                user_abi::SECURITY_DESCRIPTOR_UPDATE_MODE,
                0o600,
                0,
                0,
            )) != Some(user_abi::Error::PermissionDenied)
            {
                user_abi::sys_exit(93);
            }
            if decode_error(user_abi::sys_set_uid(0)) != Some(user_abi::Error::PermissionDenied) {
                user_abi::sys_exit(94);
            }
            if user_abi::sys_set_uid(1000) != 0 || user_abi::sys_set_gid(1000) != 0 {
                user_abi::sys_exit(95);
            }
            // A forked child inherits the lowered identity.
            let forked = user_abi::sys_fork();
            if is_error(forked) {
                user_abi::sys_exit(96);
            }
            if forked == 0 {
                let ok = user_abi::sys_get_uid() == 1000 && user_abi::sys_get_gid() == 1000;
                user_abi::sys_exit(if ok { 0 } else { 1 });
            }
            if user_abi::sys_wait_process_of(forked) != 0 {
                user_abi::sys_exit(97);
            }
            // A spawned child inherits it too and reports it by its status.
            let spawned = user_abi::sys_spawn(SPAWN_PATH.as_ptr() as usize);
            if is_error(spawned) {
                user_abi::sys_exit(98);
            }
            if user_abi::sys_wait_process_of(spawned) != SPAWNED_UID_EXIT {
                user_abi::sys_exit(99);
            }
            // The detail record and listing carry the identity on main and
            // thread tasks.
            let self_pid = user_abi::sys_get_pid();
            let mut record = [0u8; user_abi::PROCESS_DETAIL_RECORD_SIZE];
            if user_abi::sys_query_process(self_pid, &mut record) != 0
                || !expect_detail(&record, user_abi::PROCESS_DETAIL_RECORD_UID_OFFSET, 1000)
                || !expect_detail(&record, user_abi::PROCESS_DETAIL_RECORD_GID_OFFSET, 1000)
            {
                user_abi::sys_exit(100);
            }
            let gate = user_abi::sys_pipe();
            let stack = user_abi::sys_mmap(
                0,
                user_abi::MMAP_BYTES,
                PROT_READ_WRITE,
                user_abi::MAP_ANONYMOUS_PRIVATE,
            );
            if is_error(gate) || is_error(stack) {
                user_abi::sys_exit(101);
            }
            let (gate_read, gate_write) = pipe_ends(gate);
            let tid = user_abi::sys_thread_spawn(
                thread_reads_gate,
                gate_read,
                stack + user_abi::MMAP_BYTES,
            );
            if is_error(tid) {
                user_abi::sys_exit(102);
            }
            let mut listing = [0u8; LISTING_BYTES];
            let count = user_abi::sys_list_threads(&mut listing);
            let mut matching = 0usize;
            if !is_error(count) {
                for index in 0..count {
                    let entry = process_record(&listing, index);
                    if entry[0] == self_pid {
                        matching += 1;
                        if entry[3] != 1000 || entry[4] != 1000 {
                            user_abi::sys_exit(103);
                        }
                    }
                }
            }
            let _ = user_abi::sys_write(gate_write, b"x");
            let _ = user_abi::sys_close(gate_write);
            let _ = user_abi::sys_close(gate_read);
            let joined = user_abi::sys_wait_thread(tid);
            let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
            if matching < 2 || is_error(joined) || joined != 0 {
                user_abi::sys_exit(104);
            }
            user_abi::sys_exit(0);
        }
        if let Err(reason) = timed(Ok(()), budget) {
            let _ = user_abi::sys_wait_process_of(child);
            return Err(reason);
        }
        let status = user_abi::sys_wait_process_of(child);
        if is_error(status) {
            return Err(logic::Reason::Fault);
        }
        if status != 0 {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// A thread that waits for `SIGUSR1` with payload `0x52` and exits 0 on match.
    #[cfg(target_os = "none")]
    extern "C" fn thread_waits_signal(ready_write: usize) -> ! {
        let _ = user_abi::sys_write(ready_write, b"r");
        let mut record = [0u8; 24];
        let status = user_abi::sys_wait_signal(&mut record);
        if is_error(status) {
            user_abi::sys_exit(2);
        }
        let signal = usize::from_le_bytes([
            record[0], record[1], record[2], record[3], record[4], record[5], record[6], record[7],
        ]);
        let payload = usize::from_le_bytes([
            record[16], record[17], record[18], record[19], record[20], record[21], record[22],
            record[23],
        ]);
        if signal == user_abi::SIGUSR1 && payload == 0x52 {
            user_abi::sys_exit(0)
        }
        user_abi::sys_exit(1)
    }

    /// A thread that blocks reading a pipe and exits 0 only on EOF.
    #[cfg(target_os = "none")]
    extern "C" fn thread_expects_eof(fd: usize) -> ! {
        let mut byte = [0u8; 1];
        let got = user_abi::sys_read(fd, &mut byte);
        user_abi::sys_exit(if got == 0 { 0 } else { 1 })
    }

    /// `mailbox-exit`: a process exiting with unreceived handles in its
    /// mailbox must release a pipe writer (EOF) and a local listener name.
    fn mailbox_exit(budget: logic::Budget) -> Result<(), logic::Reason> {
        let pipe = user_abi::sys_pipe();
        let sync = user_abi::sys_pipe();
        let gate = user_abi::sys_pipe();
        let listener = user_abi::sys_bind_local(b"systest-mbox");
        if is_error(pipe) || is_error(sync) || is_error(gate) || is_error(listener) {
            return Err(logic::Reason::Fault);
        }
        let (pipe_read, pipe_write) = pipe_ends(pipe);
        let (sync_read, sync_write) = pipe_ends(sync);
        let (gate_read, gate_write) = pipe_ends(gate);

        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let _ = user_abi::sys_close(pipe_read);
            let _ = user_abi::sys_close(pipe_write);
            let _ = user_abi::sys_close(listener);
            let _ = user_abi::sys_close(sync_read);
            let _ = user_abi::sys_close(gate_write);
            let _ = user_abi::sys_write(sync_write, b"1");
            let mut b = [0u8; 1];
            let _ = user_abi::sys_read(gate_read, &mut b);
            // Exit without calling sys_receive_handle().
            user_abi::sys_exit(0);
        }
        let _ = user_abi::sys_close(sync_write);
        let _ = user_abi::sys_close(gate_read);

        let mut b = [0u8; 1];
        if user_abi::sys_read(sync_read, &mut b) != 1 {
            let _ = user_abi::sys_close(gate_write);
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Fault);
        }
        let _ = user_abi::sys_close(sync_read);

        if is_error(user_abi::sys_send_handle(pipe_write, child))
            || is_error(user_abi::sys_send_handle(listener, child))
        {
            let _ = user_abi::sys_close(gate_write);
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Fault);
        }
        let _ = user_abi::sys_close(gate_write);
        if user_abi::sys_wait_process_of(child) != 0 {
            let _ = user_abi::sys_close(pipe_read);
            return Err(logic::Reason::Answer);
        }

        // The dead child's mailbox released both handles: the pipe reads EOF
        // and the local listener name can be bound again.
        let got = user_abi::sys_read(pipe_read, &mut b);
        let _ = user_abi::sys_close(pipe_read);
        if got != 0 {
            return Err(logic::Reason::Answer);
        }
        let rebound = user_abi::sys_bind_local(b"systest-mbox");
        if is_error(rebound) {
            return Err(logic::Reason::Answer);
        }
        let _ = user_abi::sys_close(rebound);
        timed(Ok(()), budget)
    }

    /// `close-and-epoll`: `Dup2` over the last pipe writer wakes a blocked
    /// reader with EOF, a live pipe writer with no readers reports `EPOLL_ERR`
    /// while staying registered, and an epoll wait on a timer returns on expiry.
    fn close_and_epoll(budget: logic::Budget) -> Result<(), logic::Reason> {
        // Part A: Dup2 over the last pipe writer wakes a blocked reader.
        let p = user_abi::sys_pipe();
        let dummy = user_abi::sys_pipe();
        let stack = user_abi::sys_mmap(
            0,
            user_abi::MMAP_BYTES,
            PROT_READ_WRITE,
            user_abi::MAP_ANONYMOUS_PRIVATE,
        );
        if is_error(p) || is_error(dummy) || is_error(stack) {
            return Err(logic::Reason::Fault);
        }
        let (p_read, p_write) = pipe_ends(p);
        let (d_read, d_write) = pipe_ends(dummy);
        let tid =
            user_abi::sys_thread_spawn(thread_expects_eof, p_read, stack + user_abi::MMAP_BYTES);
        if is_error(tid) {
            return Err(logic::Reason::Fault);
        }
        let _ = user_abi::sys_sleep(5_000);
        let dup_ret = user_abi::sys_dup2(d_write, p_write);
        let joined = user_abi::sys_wait_thread(tid);
        let _ = user_abi::sys_close(p_write);
        let _ = user_abi::sys_close(d_write);
        let _ = user_abi::sys_close(d_read);
        let _ = user_abi::sys_close(p_read);
        let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
        if is_error(dup_ret) || is_error(joined) || joined != 0 {
            return Err(logic::Reason::Answer);
        }

        // Part B: live pipe writer with no readers reports EPOLL_ERR and stays
        // in the interest list across repeated waits.
        let p2 = user_abi::sys_pipe();
        let ep = user_abi::sys_epoll_create(0);
        if is_error(p2) || is_error(ep) {
            return Err(logic::Reason::Fault);
        }
        let (p2_read, p2_write) = pipe_ends(p2);
        if is_error(user_abi::sys_epoll_ctl(
            ep,
            user_abi::EPOLL_CTL_ADD,
            p2_write,
            user_abi::EPOLL_OUT,
            0x44,
        )) {
            return Err(logic::Reason::Fault);
        }
        let _ = user_abi::sys_close(p2_read);
        for _ in 0..2 {
            let mut events = [0u8; user_abi::EPOLL_EVENT_BYTES];
            let n = user_abi::sys_epoll_wait(ep, &mut events, 1, 100);
            if is_error(n) || n != 1 {
                let _ = user_abi::sys_close(p2_write);
                let _ = user_abi::sys_close(ep);
                return Err(logic::Reason::Answer);
            }
            let bits = u32::from_le_bytes([
                events[user_abi::EPOLL_EVENT_EVENTS_OFFSET],
                events[user_abi::EPOLL_EVENT_EVENTS_OFFSET + 1],
                events[user_abi::EPOLL_EVENT_EVENTS_OFFSET + 2],
                events[user_abi::EPOLL_EVENT_EVENTS_OFFSET + 3],
            ]);
            if bits & user_abi::EPOLL_ERR == 0 {
                let _ = user_abi::sys_close(p2_write);
                let _ = user_abi::sys_close(ep);
                return Err(logic::Reason::Answer);
            }
        }
        let _ = user_abi::sys_close(p2_write);
        let _ = user_abi::sys_close(ep);

        // Part C: epoll wait on a timer returns when the timer expires with no
        // direct timer reader.
        let tfd = user_abi::sys_timer_fd(20_000, 0);
        let ep2 = user_abi::sys_epoll_create(0);
        if is_error(tfd) || is_error(ep2) {
            return Err(logic::Reason::Fault);
        }
        if is_error(user_abi::sys_epoll_ctl(
            ep2,
            user_abi::EPOLL_CTL_ADD,
            tfd,
            user_abi::EPOLL_IN,
            0x55,
        )) {
            return Err(logic::Reason::Fault);
        }
        let mut events = [0u8; user_abi::EPOLL_EVENT_BYTES];
        let n = user_abi::sys_epoll_wait(ep2, &mut events, 1, 500);
        let _ = user_abi::sys_close(tfd);
        let _ = user_abi::sys_close(ep2);
        if is_error(n) || n != 1 {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `signal-process`: process-scoped signal delivery reaches a spawned
    /// thread, handler addresses outside the user window are refused, and a
    /// lowered uid cannot signal root.
    fn signal_process(budget: logic::Budget) -> Result<(), logic::Reason> {
        // Handler outside the user window is refused.
        let bad = user_abi::sys_set_signal_handler(user_abi::SIGUSR1, 1, usize::MAX - 4096);
        if decode_error(bad) != Some(user_abi::Error::InvalidArgument) {
            return Err(logic::Reason::Answer);
        }

        // Cross-uid signal is denied with PermissionDenied.
        let parent_pid = user_abi::sys_get_pid();
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let add = user_abi::sys_add_user("sigguest", 1001, 1001, "/tmp/systest/home");
            if is_error(add) && decode_error(add) != Some(user_abi::Error::AlreadyExists) {
                user_abi::sys_exit(10);
            }
            if user_abi::sys_set_gid(1001) != 0 || user_abi::sys_set_uid(1001) != 0 {
                user_abi::sys_exit(11);
            }
            let denied = user_abi::sys_send_signal(parent_pid, user_abi::SIGUSR1, 0);
            if decode_error(denied) != Some(user_abi::Error::PermissionDenied) {
                user_abi::sys_exit(12);
            }
            user_abi::sys_exit(0);
        }
        let child_status = user_abi::sys_wait_process_of(child);
        let _ = user_abi::sys_remove_user(1001);
        if child_status != 0 {
            return Err(logic::Reason::Answer);
        }

        // A signal addressed to the process reaches a spawned thread's wait.
        let ready = user_abi::sys_pipe();
        let stack = user_abi::sys_mmap(
            0,
            user_abi::MMAP_BYTES,
            PROT_READ_WRITE,
            user_abi::MAP_ANONYMOUS_PRIVATE,
        );
        if is_error(ready) || is_error(stack) {
            return Err(logic::Reason::Fault);
        }
        let (ready_read, ready_write) = pipe_ends(ready);
        let tid = user_abi::sys_thread_spawn(
            thread_waits_signal,
            ready_write,
            stack + user_abi::MMAP_BYTES,
        );
        if is_error(tid) {
            return Err(logic::Reason::Fault);
        }
        let mut b = [0u8; 1];
        let _ = user_abi::sys_read(ready_read, &mut b);
        let _ = user_abi::sys_sleep(5_000);
        let sent = user_abi::sys_send_signal(parent_pid, user_abi::SIGUSR1, 0x52);
        let joined = user_abi::sys_wait_thread(tid);
        let _ = user_abi::sys_close(ready_read);
        let _ = user_abi::sys_close(ready_write);
        let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
        if is_error(sent) || is_error(joined) || joined != 0 {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// `cow-fork-thread`: threaded fork returns `InvalidArgument`, and a
    /// process that forks, spawns a thread and writes its COW stack via a
    /// syscall isolates parent and child cleanly (including on riscv64).
    fn cow_fork_thread(budget: logic::Budget) -> Result<(), logic::Reason> {
        let gate = user_abi::sys_pipe();
        let stack = user_abi::sys_mmap(
            0,
            user_abi::MMAP_BYTES,
            PROT_READ_WRITE,
            user_abi::MAP_ANONYMOUS_PRIVATE,
        );
        if is_error(gate) || is_error(stack) {
            return Err(logic::Reason::Fault);
        }
        let (gate_read, gate_write) = pipe_ends(gate);
        let tid =
            user_abi::sys_thread_spawn(thread_reads_gate, gate_read, stack + user_abi::MMAP_BYTES);
        if is_error(tid) {
            return Err(logic::Reason::Fault);
        }
        let refused = user_abi::sys_fork();
        let _ = user_abi::sys_write(gate_write, b"g");
        let joined = user_abi::sys_wait_thread(tid);
        let _ = user_abi::sys_close(gate_read);
        let _ = user_abi::sys_close(gate_write);
        let _ = user_abi::sys_munmap(stack, user_abi::MMAP_BYTES);
        if decode_error(refused) != Some(user_abi::Error::InvalidArgument)
            || is_error(joined)
            || joined != 0
        {
            return Err(logic::Reason::Answer);
        }

        // Single-threaded fork, then spawn a thread in the child, then read
        // from a pipe directly into a COW stack buffer.
        let mut buf = *b"parent";
        let data = user_abi::sys_pipe();
        if is_error(data) {
            return Err(logic::Reason::Fault);
        }
        let (data_read, data_write) = pipe_ends(data);
        let child = user_abi::sys_fork();
        if is_error(child) {
            return Err(logic::Reason::Fault);
        }
        if child == 0 {
            let _ = user_abi::sys_close(data_write);
            let cgate = user_abi::sys_pipe();
            let cstack = user_abi::sys_mmap(
                0,
                user_abi::MMAP_BYTES,
                PROT_READ_WRITE,
                user_abi::MAP_ANONYMOUS_PRIVATE,
            );
            if is_error(cgate) || is_error(cstack) {
                user_abi::sys_exit(20);
            }
            let (cg_read, cg_write) = pipe_ends(cgate);
            let ctid = user_abi::sys_thread_spawn(
                thread_reads_gate,
                cg_read,
                cstack + user_abi::MMAP_BYTES,
            );
            if is_error(ctid) {
                user_abi::sys_exit(21);
            }
            let n = user_abi::sys_read(data_read, &mut buf);
            let _ = user_abi::sys_write(cg_write, b"x");
            let _ = user_abi::sys_wait_thread(ctid);
            let _ = user_abi::sys_close(cg_read);
            let _ = user_abi::sys_close(cg_write);
            let _ = user_abi::sys_close(data_read);
            let _ = user_abi::sys_munmap(cstack, user_abi::MMAP_BYTES);
            if n != 6 || &buf != b"cow-ok" {
                user_abi::sys_exit(22);
            }
            user_abi::sys_exit(0);
        }
        let _ = user_abi::sys_close(data_read);
        if user_abi::sys_write(data_write, b"cow-ok") != 6 {
            let _ = user_abi::sys_close(data_write);
            let _ = user_abi::sys_wait_process_of(child);
            return Err(logic::Reason::Fault);
        }
        let _ = user_abi::sys_close(data_write);
        if user_abi::sys_wait_process_of(child) != 0 || &buf != b"parent" {
            return Err(logic::Reason::Answer);
        }
        timed(Ok(()), budget)
    }

    /// Run one named case, printing its begin and exactly one terminal line.
    fn run_case(name: &str, case: fn(logic::Budget) -> Result<(), logic::Reason>) -> bool {
        let mut buffer = [0u8; 128];
        let used = logic::begin_line(&mut buffer, name);
        emit(&mut buffer, used);

        let budget = logic::Budget::new(now(), ITERATIONS, WATCHDOG_NS);
        let outcome = case(budget);
        let used = match outcome {
            Ok(()) => logic::pass_line(&mut buffer, name),
            Err(reason) => logic::fail_line(&mut buffer, name, reason),
        };
        emit(&mut buffer, used);
        outcome.is_ok()
    }

    /// The case function for a name from the suite list.
    fn dispatch(name: &str) -> fn(logic::Budget) -> Result<(), logic::Reason> {
        match name {
            "process-lifecycle" => process_lifecycle,
            "wait-scope" => wait_scope,
            "wait-order" => wait_order,
            "orphan-reap" => orphan_reap,
            "file-roundtrip" => file_roundtrip,
            "dir-roundtrip" => dir_roundtrip,
            "ipc-roundtrip" => ipc_roundtrip,
            "error-arguments" => error_arguments,
            "metadata-records" => metadata_records,
            "signal-terminates" => signal_terminates,
            "kill-releases-a-writer" => kill_releases_a_writer,
            "thread-lifecycle" => thread_lifecycle,
            "query-wait-reason" => query_wait_reason,
            "query-zombie-and-threads" => query_zombie_and_threads,
            "query-name" => query_name,
            "mailbox-exit" => mailbox_exit,
            "close-and-epoll" => close_and_epoll,
            "signal-process" => signal_process,
            "cow-fork-thread" => cow_fork_thread,
            "thread-churn" => thread_churn,
            "stack-guard" => stack_guard,
            "identity-drop" => identity_drop,
            "process-table-limit" => process_table_limit,
            "many-files" => many_files,
            "large-write" => large_write,
            _ => unreachable!(),
        }
    }

    pub(super) fn start() -> ! {
        // A spawned copy has a parent and leaves at once with one fixed
        // status; only the first program, whose parent is zero, runs cases.
        let parent = user_abi::sys_get_ppid();
        if !is_error(parent) && parent != 0 {
            let uid = user_abi::sys_get_uid();
            if !is_error(uid) && uid == 1000 {
                user_abi::sys_exit(SPAWNED_UID_EXIT);
            }
            user_abi::sys_exit(SPAWN_EXIT);
        }

        // The scratch directory is the cases' floor.  A failure to make it is
        // not fatal here: each case that needs it reports its own `fault`, so
        // one cause is named by the case that met it.
        let _ = user_abi::sys_create_dir_at(AT_FDCWD, ROOT.as_ptr() as usize);

        let cases: &[&str] = if full_suite() {
            &CASES_FULL
        } else {
            &CASES_QUICK
        };
        let mut ran = 0usize;
        for name in cases {
            if run_case(name, dispatch(name)) {
                ran += 1;
            }
        }

        let mut buffer = [0u8; 128];
        let used = logic::summary_line(&mut buffer, ran, cases.len());
        emit(&mut buffer, used);
        user_abi::sys_exit(0)
    }
}

#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    run::start()
}
