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
//! (many-files and large-write) for p3.  The image carries the suite name in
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
    use user_abi::PROT_READ_WRITE;
    use user_abi::TIME_RECORD_BYTES;
    use user_abi::decode_error;
    use user_abi::insist;
    use user_abi::is_error;
    use user_abi::stat_words;
    use user_abi::time_words;

    /// The suite list: the small cases run on every bootable machine.
    const CASES_QUICK: [&str; 6] = [
        "process-lifecycle",
        "file-roundtrip",
        "dir-roundtrip",
        "ipc-roundtrip",
        "error-arguments",
        "metadata-records",
    ];

    /// The full suite: the quick cases plus the heavier ones.
    const CASES_FULL: [&str; 8] = [
        "process-lifecycle",
        "file-roundtrip",
        "dir-roundtrip",
        "ipc-roundtrip",
        "error-arguments",
        "metadata-records",
        "many-files",
        "large-write",
    ];

    /// The kernel's permission metadata names a file with kind 2; the value is
    /// `abi::fs::FILE_KIND_FILE`, which programs do not link `abi` to read.
    const FILE_KIND_FILE: usize = 2;

    /// The exit status a spawned copy of this program answers with.
    const SPAWN_EXIT: usize = 42;

    /// Bytes the file-roundtrip case writes and reads back.
    const FILE_BYTES: usize = 600;

    /// Bytes in one large-write chunk and how many chunks a full case writes.
    const CHUNK_BYTES: usize = 512;
    const LARGE_CHUNKS: usize = 64;

    /// Iterations the loop cases may run before the monotonic watchdog stops
    /// them.  A fixed count, never a duration target.
    const ITERATIONS: usize = 128;

    /// Per-case watchdog budget in nanoseconds.  A stalled case fails as
    /// `timeout` instead of holding the boot deadline for the rest of the
    /// suite.
    const WATCHDOG_NS: u64 = 5_000_000_000;

    static SUITE_PATH: &[u8] = b"/system/systest-suite\0";
    static SPAWN_PATH: &[u8] = b"/system/bin/systest\0";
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
            "file-roundtrip" => file_roundtrip,
            "dir-roundtrip" => dir_roundtrip,
            "ipc-roundtrip" => ipc_roundtrip,
            "error-arguments" => error_arguments,
            "metadata-records" => metadata_records,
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
