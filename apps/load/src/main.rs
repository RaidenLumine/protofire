//! apps/load/src/main.rs
//!
//! A native program that puts a bounded, concurrent load on the kernel and
//! prints one verdict per named case.  It is the load shape RFC 0031 takes
//! from the contest's BuildStorm without its toolchain, and it speaks the
//! verdict vocabulary RFC 0032 defines.  Every call is a native one through
//! `user_abi`: no Linux number, no errno, no dynamic loader.
//!
//! The program is the first one a load boot execs.  The four cases contend
//! for the scheduler, the allocator and the path cache at once: `fork-wait`
//! has children write into a shared page, `alloc-churn` maps and writes pages
//! on several tasks, `file-roundtrip` and `path-walk` walk the filesystem.
//! Each case has a fixed loop count and a monotonic watchdog from `logic`;
//! it never spins on a wall clock and never assigns itself a score.
//!
//! Only a bare-metal build makes syscalls.  The host build is a typecheck with
//! an empty `main`; the decision logic lives in `logic`, whose tests run on
//! the host.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

// The decision logic is used by the bare-metal program and by the host tests,
// but a plain host build only typechecks the empty `main` above: without this
// gate every item in `logic` reads as dead code to clippy.
#[cfg(any(test, target_os = "none"))]
mod logic;

#[cfg(target_os = "none")]
use core::hint::spin_loop;

#[cfg(target_os = "none")]
use user_abi::AT_FDCWD;
#[cfg(target_os = "none")]
use user_abi::CLOCK_MONOTONIC;
#[cfg(target_os = "none")]
use user_abi::IPC_CREAT;
#[cfg(target_os = "none")]
use user_abi::MAP_ANONYMOUS_PRIVATE;
#[cfg(target_os = "none")]
use user_abi::NOT_FOUND;
#[cfg(target_os = "none")]
use user_abi::OPEN_READ;
#[cfg(target_os = "none")]
use user_abi::OPEN_WRITE_CREATE;
#[cfg(target_os = "none")]
use user_abi::PROT_READ_WRITE;
#[cfg(target_os = "none")]
use user_abi::SYSTEM_INFO_BYTES;
#[cfg(target_os = "none")]
use user_abi::SYSTEM_INFO_SCHEDULER;
#[cfg(target_os = "none")]
use user_abi::TIME_RECORD_BYTES;
#[cfg(target_os = "none")]
use user_abi::decode_error;
#[cfg(target_os = "none")]
use user_abi::insist;
#[cfg(target_os = "none")]
use user_abi::is_error;
#[cfg(target_os = "none")]
use user_abi::stat_words;
#[cfg(target_os = "none")]
use user_abi::sys_close;
#[cfg(target_os = "none")]
use user_abi::sys_create_dir_at;
#[cfg(target_os = "none")]
use user_abi::sys_exit;
#[cfg(target_os = "none")]
use user_abi::sys_fork;
#[cfg(target_os = "none")]
use user_abi::sys_get_time_of_day;
#[cfg(target_os = "none")]
use user_abi::sys_mmap;
#[cfg(target_os = "none")]
use user_abi::sys_munmap;
#[cfg(target_os = "none")]
use user_abi::sys_open;
#[cfg(target_os = "none")]
use user_abi::sys_open_at;
#[cfg(target_os = "none")]
use user_abi::sys_read;
#[cfg(target_os = "none")]
use user_abi::sys_read_dir;
#[cfg(target_os = "none")]
use user_abi::sys_remove_path_at;
#[cfg(target_os = "none")]
use user_abi::sys_rename_at;
#[cfg(target_os = "none")]
use user_abi::sys_shm_at;
#[cfg(target_os = "none")]
use user_abi::sys_shm_dt;
#[cfg(target_os = "none")]
use user_abi::sys_shm_get;
#[cfg(target_os = "none")]
use user_abi::sys_shm_remove;
#[cfg(target_os = "none")]
use user_abi::sys_stat;
#[cfg(target_os = "none")]
use user_abi::sys_system_info;
#[cfg(target_os = "none")]
use user_abi::sys_wait_process_of;
#[cfg(target_os = "none")]
use user_abi::sys_write;
#[cfg(target_os = "none")]
use user_abi::sys_write_debug;
#[cfg(target_os = "none")]
use user_abi::time_words;

#[cfg(not(target_os = "none"))]
fn main() {}

/// The four cases, in the order the program runs and the gate names them.
#[cfg(target_os = "none")]
const CASES: [&str; 4] = ["fork-wait", "file-roundtrip", "path-walk", "alloc-churn"];

/// Iterations per case.  Calibrated on one boot per machine with headroom;
/// they are a fixed amount of work, never a duration target.
#[cfg(target_os = "none")]
const ITERATIONS: usize = 64;

/// Per-case watchdog budget in nanoseconds.  A correctness bound, not a score.
///
/// Calibrated on x86_64 with one instrumented boot that printed each case's
/// monotonic elapsed seconds: fork-wait 5, file-roundtrip 5, path-walk 0,
/// alloc-churn 12.  The slowest was alloc-churn; under emulation the same
/// case measured over 30 seconds on a slower host, so the budget is 60
/// seconds, several times the observed work without letting a stalled case
/// run without end.  A case that reaches it is stalled, not merely slow.
#[cfg(target_os = "none")]
const WATCHDOG_NS: u64 = 60_000_000_000;

/// Most workers a case forks in one batch.  Eight covers every machine's CPU
/// count (at most five) with headroom and keeps the stack arrays small.
#[cfg(target_os = "none")]
const MAX_WORKERS: usize = 8;

/// Pages a worker maps at once in `alloc-churn`.
#[cfg(target_os = "none")]
const CHURN_PAGES: usize = 4;

/// The shared-page key for `fork-wait`.  Named so the whole case uses one
/// region and children inherit the mapping across the fork.
#[cfg(target_os = "none")]
const SHM_KEY: i32 = 0x4c4f;

#[cfg(target_os = "none")]
const PAGE_BYTES: usize = 4096;

#[cfg(target_os = "none")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {
        spin_loop();
    }
}

/// Write one verdict line in a single debug call, so a concurrent task cannot
/// interleave a second line between its fragments.
#[cfg(target_os = "none")]
fn emit(buffer: &mut [u8; 128], used: usize) {
    insist(sys_write_debug(&buffer[..used]));
}

/// Whether a removal left the name gone.  A name that was already absent is
/// just as clean as one this call removed, and a case that removes its file
/// inside the loop must not fail its cleanup on the second, redundant remove.
/// Any other error is a real cleanup failure and stays visible.
#[cfg(target_os = "none")]
fn removed_or_absent(status: usize) -> bool {
    !is_error(status) || decode_error(status) == Some(NOT_FOUND)
}

/// Read `CLOCK_MONOTONIC` into the pure logic's `Time`.
#[cfg(target_os = "none")]
fn now() -> logic::Time {
    let mut record = [0u8; TIME_RECORD_BYTES];
    insist(sys_get_time_of_day(CLOCK_MONOTONIC, &mut record));
    let (seconds, nanoseconds) = time_words(&record);
    logic::Time {
        seconds,
        nanoseconds,
    }
}

/// Bytes of `SYSTEM_INFO` word at `index`.
#[cfg(target_os = "none")]
fn system_word(record: &[u8; SYSTEM_INFO_BYTES], index: usize) -> usize {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&record[index * 8..index * 8 + 8]);
    usize::from_le_bytes(bytes)
}

/// How many CPUs the boot started, from the kernel's own scheduler record.
#[cfg(target_os = "none")]
fn online_cpus() -> usize {
    let mut record = [0u8; SYSTEM_INFO_BYTES];
    insist(sys_system_info(SYSTEM_INFO_SCHEDULER, &mut record));
    // Word 5 is `online_cpus` in `abi::system::SystemInfo`.
    core::cmp::min(MAX_WORKERS, core::cmp::max(1, system_word(&record, 5)))
}

/// `fork-wait`: children each write a distinct byte slot in one shared page
/// and exit with the slot's mark; the parent waits for each, checks its exit
/// status, then reads every slot back.  Pass means no child faulted and every
/// byte crossed the shared mapping.  The region is removed on every path.
#[cfg(target_os = "none")]
fn fork_wait(budget: logic::Budget) -> Result<(), logic::Reason> {
    let region = insist(sys_shm_get(SHM_KEY, PAGE_BYTES, IPC_CREAT));
    let base = insist(sys_shm_at(region, 0, PROT_READ_WRITE));
    let mut answer = Ok(());
    let mut done = 0usize;

    while done < budget.iterations && answer.is_ok() {
        let batch = core::cmp::min(online_cpus(), budget.iterations - done);
        // The mark names a byte slot and the child's exit status; the pid is
        // what `wait_process_of` takes.  They are not the same number: mark 1
        // is this process's own pid, and waiting on it parks the parent on
        // itself.  A first boot caught exactly that hang.
        let mut marks = [0usize; MAX_WORKERS];
        let mut children = [0usize; MAX_WORKERS];
        let mut spawned = 0usize;
        while spawned < batch {
            let mark = done + spawned + 1;
            let child = sys_fork();
            if is_error(child) {
                answer = Err(logic::Reason::Fault);
                break;
            }
            if child == 0 {
                // SAFETY: `shm_at` mapped this page writable before the fork,
                // fork preserved the shared mapping, and `mark - 1` indexes
                // one byte inside the PAGE_BYTES region this case owns.
                unsafe { core::ptr::write_volatile((base + mark - 1) as *mut u8, mark as u8) };
                sys_exit(mark);
            }
            children[spawned] = child;
            marks[spawned] = mark;
            spawned += 1;
        }
        if answer.is_err() {
            break;
        }
        for slot in 0..spawned {
            let status = sys_wait_process_of(children[slot]);
            if status != marks[slot] {
                answer = Err(logic::Reason::Answer);
                break;
            }
        }
        if answer.is_err() {
            break;
        }
        // SAFETY: each child wrote `base + done + spawned` above, and `done`
        // is still this batch's first slot here. Reading `base + done + slot`
        // therefore checks what this batch wrote, not the previous batch's
        // marks; `done + spawned` is at most ITERATIONS and the page is longer.
        for slot in 0..spawned {
            let at = done + slot;
            let seen = unsafe { core::ptr::read_volatile((base + at) as *const u8) as usize };
            if seen != at + 1 {
                answer = Err(logic::Reason::Answer);
                break;
            }
        }
        if answer.is_err() {
            break;
        }
        done += spawned;
        if budget.stop(done, now()) == Some(logic::Stop::Timeout) {
            answer = Err(logic::Reason::Timeout);
        }
    }

    insist(sys_shm_dt(base));
    insist(sys_shm_remove(region));
    answer
}

/// Open or make the scratch directory the load owns, through the root anchor.
#[cfg(target_os = "none")]
fn scratch_dir() -> usize {
    let existing = sys_open(LOAD_ROOT.as_ptr() as usize, OPEN_READ);
    if !is_error(existing) {
        return existing;
    }
    insist(sys_create_dir_at(AT_FDCWD, LOAD_ROOT.as_ptr() as usize));
    insist(sys_open(LOAD_ROOT.as_ptr() as usize, OPEN_READ))
}

#[cfg(target_os = "none")]
static LOAD_ROOT: &[u8] = b"/tmp/load\0";
#[cfg(target_os = "none")]
static ROUNDTRIP_NAME: &[u8] = b"roundtrip\0";
#[cfg(target_os = "none")]
static RENAMED_NAME: &[u8] = b"renamed\0";
#[cfg(target_os = "none")]
static WALK_DIR: &[u8] = b"walk\0";

/// `file-roundtrip`: create a file in the scratch dir, write it, seek back and
/// read it, stat it, rename it, then remove it.  Repeated on a fixed count.
#[cfg(target_os = "none")]
fn file_roundtrip(budget: logic::Budget) -> Result<(), logic::Reason> {
    let dir = scratch_dir();
    let mut answer = Ok(());
    let mut done = 0usize;

    while done < budget.iterations && answer.is_ok() {
        let fd = sys_open_at(dir, ROUNDTRIP_NAME.as_ptr() as usize, OPEN_WRITE_CREATE);
        if is_error(fd) {
            answer = Err(logic::Reason::Fault);
            break;
        }
        insist(sys_write(fd, b"load"));
        // Reopen to read the file's bytes, not the descriptor's position.
        insist(sys_close(fd));
        let read_fd = insist(sys_open_at(
            dir,
            ROUNDTRIP_NAME.as_ptr() as usize,
            OPEN_READ,
        ));
        let mut back = [0u8; 4];
        let count = sys_read(read_fd, &mut back);
        insist(sys_close(read_fd));
        if is_error(count) || count != 4 || &back != b"load" {
            answer = Err(logic::Reason::Answer);
            break;
        }
        let mut record = [0u8; 16];
        insist(sys_stat(
            b"/tmp/load/roundtrip\0".as_ptr() as usize,
            &mut record,
        ));
        let (kind, size) = stat_words(&record);
        if kind != 2 || size != 4 {
            answer = Err(logic::Reason::Answer);
            break;
        }
        insist(sys_rename_at(
            dir,
            ROUNDTRIP_NAME.as_ptr() as usize,
            dir,
            RENAMED_NAME.as_ptr() as usize,
        ));
        insist(sys_remove_path_at(dir, RENAMED_NAME.as_ptr() as usize));
        done += 1;
        if budget.stop(done, now()) == Some(logic::Stop::Timeout) {
            answer = Err(logic::Reason::Timeout);
        }
    }

    // A failure in the middle leaves `roundtrip` or `renamed` behind; remove
    // both so the next boot starts clean either way.  A removal that fails
    // while a file was created is the `cleanup` verdict, not a green case.
    let a = sys_remove_path_at(dir, ROUNDTRIP_NAME.as_ptr() as usize);
    let b = sys_remove_path_at(dir, RENAMED_NAME.as_ptr() as usize);
    insist(sys_close(dir));
    if (!removed_or_absent(a) || !removed_or_absent(b)) && answer.is_ok() {
        return Err(logic::Reason::Cleanup);
    }
    answer
}

/// `path-walk`: make a directory of small files, then list and stat them all,
/// exercising the path and `read_dir` loops, then remove the directory.
#[cfg(target_os = "none")]
fn path_walk(budget: logic::Budget) -> Result<(), logic::Reason> {
    let dir = scratch_dir();
    let _ = sys_create_dir_at(dir, WALK_DIR.as_ptr() as usize);
    let walk = insist(sys_open_at(dir, WALK_DIR.as_ptr() as usize, OPEN_READ));
    let files = core::cmp::min(budget.iterations, MAX_WORKERS * 2);
    let mut answer = Ok(());
    let mut done = 0usize;

    for index in 0..files {
        let path = walk_name(index);
        let fd = sys_open_at(walk, path.as_ptr() as usize, OPEN_WRITE_CREATE);
        if is_error(fd) {
            answer = Err(logic::Reason::Fault);
            break;
        }
        insist(sys_close(fd));
        done += 1;
        // The file count is this case's loop bound, so the watchdog is read
        // there as in the other cases: a stalled open is a timeout, not a
        // green case that merely created fewer files.
        if budget.stop(done, now()) == Some(logic::Stop::Timeout) {
            answer = Err(logic::Reason::Timeout);
            break;
        }
    }

    if answer.is_ok() {
        let mut entry = [0u8; 64];
        let mut listed = 0usize;
        loop {
            let bytes = sys_read_dir(walk_path().as_ptr() as usize, listed, &mut entry);
            if is_error(bytes) || bytes == 0 {
                break;
            }
            listed += 1;
            if listed > files + 4 {
                answer = Err(logic::Reason::Answer);
                break;
            }
        }
        if answer.is_ok() && listed < files {
            answer = Err(logic::Reason::Answer);
        }
    }

    let mut cleaned = true;
    for index in 0..files {
        let path = walk_name(index);
        if !removed_or_absent(sys_remove_path_at(walk, path.as_ptr() as usize)) {
            cleaned = false;
        }
    }
    if !removed_or_absent(sys_remove_path_at(dir, WALK_DIR.as_ptr() as usize)) {
        cleaned = false;
    }
    insist(sys_close(walk));
    insist(sys_close(dir));
    if !cleaned && answer.is_ok() {
        return Err(logic::Reason::Cleanup);
    }
    answer
}

/// The NUL-terminated name of one walk file, built on the stack.
#[cfg(target_os = "none")]
fn walk_name(index: usize) -> [u8; 8] {
    let mut name = [0u8; 8];
    name[0] = b'f';
    name[1] = b'0' + (index / 10) as u8;
    name[2] = b'0' + (index % 10) as u8;
    name
}

/// The absolute path of the walk directory, for `read_dir` by path.
#[cfg(target_os = "none")]
fn walk_path() -> [u8; 16] {
    let mut path = [0u8; 16];
    let literal = b"/tmp/load/walk\0";
    path[..literal.len()].copy_from_slice(literal);
    path
}

/// `alloc-churn`: map pages and write them on several tasks at once, then
/// unmap.  Pass means every worker exited cleanly.
#[cfg(target_os = "none")]
fn alloc_churn(budget: logic::Budget) -> Result<(), logic::Reason> {
    let mut answer = Ok(());
    let mut done = 0usize;

    while done < budget.iterations && answer.is_ok() {
        let batch = core::cmp::min(online_cpus(), budget.iterations - done);
        let mut children = [0usize; MAX_WORKERS];
        let mut spawned = 0usize;
        while spawned < batch {
            let child = sys_fork();
            if is_error(child) {
                answer = Err(logic::Reason::Fault);
                break;
            }
            if child == 0 {
                let mut pages = [0usize; CHURN_PAGES];
                let mut mapped = 0usize;
                while mapped < CHURN_PAGES {
                    let base = sys_mmap(0, PAGE_BYTES, PROT_READ_WRITE, MAP_ANONYMOUS_PRIVATE);
                    if is_error(base) {
                        sys_exit(90);
                    }
                    pages[mapped] = base;
                    mapped += 1;
                }
                // SAFETY: each address came from `mmap` as a writable page of
                // PAGE_BYTES with no other mapping sharing these private pages.
                for base in pages {
                    unsafe { core::ptr::write_volatile(base as *mut u8, 0x5a) };
                }
                for base in pages {
                    insist(sys_munmap(base, PAGE_BYTES));
                }
                sys_exit(0);
            }
            children[spawned] = child;
            spawned += 1;
        }
        if answer.is_err() {
            break;
        }
        for slot in 0..spawned {
            let status = sys_wait_process_of(children[slot]);
            if status != 0 {
                answer = Err(logic::Reason::Fault);
                break;
            }
        }
        if answer.is_err() {
            break;
        }
        done += spawned;
        if budget.stop(done, now()) == Some(logic::Stop::Timeout) {
            answer = Err(logic::Reason::Timeout);
        }
    }
    answer
}

/// Run one named case, printing its begin and exactly one terminal line.
///
/// The deadline starts with this case, not with the program, so a case that
/// runs after a slow one still gets its whole budget.
#[cfg(target_os = "none")]
fn run_case(name: &str, case: fn(logic::Budget) -> Result<(), logic::Reason>) -> bool {
    let mut buffer = [0u8; 128];
    let n = logic::begin_line(&mut buffer, name);
    emit(&mut buffer, n);

    let budget = logic::Budget::new(now(), ITERATIONS, WATCHDOG_NS);
    let outcome = case(budget);
    let n = match outcome {
        Ok(()) => logic::pass_line(&mut buffer, name),
        Err(reason) => logic::fail_line(&mut buffer, name, reason),
    };
    emit(&mut buffer, n);
    outcome.is_ok()
}

/// The case function for a name from the fixed list.
#[cfg(target_os = "none")]
fn dispatch(name: &str) -> fn(logic::Budget) -> Result<(), logic::Reason> {
    match name {
        "fork-wait" => fork_wait,
        "file-roundtrip" => file_roundtrip,
        "path-walk" => path_walk,
        "alloc-churn" => alloc_churn,
        _ => unreachable!(),
    }
}

#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut buffer = [0u8; 128];
    // RFC 0034: the host compares this with the CPUs it started before it
    // trusts any of the case verdicts below.
    let n = logic::cpus_line(&mut buffer, online_cpus());
    emit(&mut buffer, n);

    let mut ran = 0usize;

    for name in CASES {
        if run_case(name, dispatch(name)) {
            ran += 1;
        }
    }

    let n = logic::summary_line(&mut buffer, ran, CASES.len());
    emit(&mut buffer, n);
    sys_exit(0)
}
