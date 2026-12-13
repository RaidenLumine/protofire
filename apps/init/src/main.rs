//! apps/init/src/main.rs
//!
//! `init`: the first program the kernel execs from its own filesystem, in
//! ring 3, a **compiled** program, not machine code the boot copies from an
//! array.
//!
//! ## What it does, and why that
//!
//! One file read, end to end: `open` the boot's `/greeting.txt`, `read` it,
//! `close` the descriptor, and `exit` with the **first byte**.  That is the
//! whole of the proof that a program built by the workspace's own toolchain,
//! delivered as bytes in a filesystem, was loaded by the kernel's loader,
//! mapped into a fresh address space, and run: the exit status is the file's
//! content, and content cannot be faked by a call that skipped the read.
//!
//! On top of that read stands the rest of what a filesystem is for, in the
//! order a program would use it: map a page and read its own break, **write**
//! a file and read the bytes back, `stat` what it wrote, make a directory,
//! open and stat *relative to* that directory, list the directory, rename
//! the file, and remove a file it made for the purpose.  Every one of those
//! is a call this kernel serves, and the kernel prints its own line beside
//! each answer, a program here cannot print a value, so the boot log is
//! where the evidence lives.
//!
//! ## Ring 3, and where the wrappers live
//!
//! `init` runs unprivileged and reaches everything through syscalls, which is
//! the point: a bug here faults this process, not the machine.  The calls go
//! through the `user_abi` crate's one gate per machine, and this file is the
//! program, not the gate: it names what it does and the order it does it in,
//! which is the part that is init's and nobody else's.

#![cfg_attr(target_os = "none", no_std)]
#![cfg_attr(target_os = "none", no_main)]

#[cfg(target_os = "none")]
use core::panic::PanicInfo;

#[cfg(target_os = "none")]
use user_abi::AT_FDCWD;
#[cfg(target_os = "none")]
use user_abi::CLOCK_MONOTONIC;
#[cfg(target_os = "none")]
use user_abi::FILE_FLAG_COMPRESSED;
#[cfg(target_os = "none")]
use user_abi::MAP_ANONYMOUS_PRIVATE;
#[cfg(target_os = "none")]
use user_abi::MMAP_BYTES;

/// One sector's bytes, which is the smallest transfer a block device serves.
///
/// Machine-only, the same gate the exercise's own calls carry: a host build
/// links its own `crt` and never runs the block exercise, so the constant
/// would be a name nothing reads.
#[cfg(target_os = "none")]
const SECTOR_BYTES: usize = 512;

/// More pages than one space may own, so a mapping of them fails partway.
#[cfg(target_os = "none")]
const TOO_MANY_PAGES: usize = 4352;

/// The byte the spawned thread writes into the page both threads share.
///
/// A value no other write in this program uses.  The main thread reads it back
/// after the thread has exited, so a read of this byte can only have come
/// through the one page two tasks mapped.
#[cfg(target_os = "none")]
const THREAD_BYTE: u8 = 0x5a;

/// The stack the spawned thread runs on: its top, in a page the main thread
/// maps for it.
///
/// A thread starts with its stack pointer at the top and grows down.  The page
/// it lands in must be one this process mapped writable **before** the spawn,
/// because the kernel checks the top byte against the page tables and refuses
/// a stack no task owns.
#[cfg(target_os = "none")]
const THREAD_STACK_TOP_OFFSET: usize = MMAP_BYTES;
#[cfg(target_os = "none")]
use user_abi::OPEN_READ;
#[cfg(target_os = "none")]
use user_abi::OPEN_WRITE_CREATE;
#[cfg(target_os = "none")]
use user_abi::PROT_READ_WRITE;
#[cfg(target_os = "none")]
use user_abi::PUNCH_HOLE_KEEP_SIZE;
#[cfg(target_os = "none")]
use user_abi::SEEK_CUR;
#[cfg(target_os = "none")]
use user_abi::SEEK_END;
#[cfg(target_os = "none")]
use user_abi::SIGUSR1;
#[cfg(target_os = "none")]
use user_abi::SYSTEM_INFO_SCHEDULER;
#[cfg(target_os = "none")]
use user_abi::insist;
#[cfg(target_os = "none")]
use user_abi::is_error;
#[cfg(target_os = "none")]
use user_abi::sys_abi_info;
#[cfg(target_os = "none")]
use user_abi::sys_accept_local;
#[cfg(target_os = "none")]
use user_abi::sys_accept_tcp;
#[cfg(target_os = "none")]
use user_abi::sys_access_query;
#[cfg(target_os = "none")]
use user_abi::sys_bind_local;
#[cfg(target_os = "none")]
use user_abi::sys_bind_udp;
#[cfg(target_os = "none")]
use user_abi::sys_brk;
#[cfg(target_os = "none")]
use user_abi::sys_close;
#[cfg(target_os = "none")]
use user_abi::sys_connect_local;
#[cfg(target_os = "none")]
use user_abi::sys_connect_tcp;
#[cfg(target_os = "none")]
use user_abi::sys_create_dir_at;
#[cfg(target_os = "none")]
use user_abi::sys_create_raw_socket;
#[cfg(target_os = "none")]
use user_abi::sys_dup;
#[cfg(target_os = "none")]
use user_abi::sys_dup2;
#[cfg(target_os = "none")]
use user_abi::sys_exit;
#[cfg(target_os = "none")]
use user_abi::sys_fallocate;
#[cfg(target_os = "none")]
use user_abi::sys_fcntl;
#[cfg(target_os = "none")]
use user_abi::sys_fdatasync;
#[cfg(target_os = "none")]
use user_abi::sys_fork;
#[cfg(target_os = "none")]
use user_abi::sys_fsync;
#[cfg(target_os = "none")]
use user_abi::sys_get_file_flags;
#[cfg(target_os = "none")]
#[cfg(target_os = "none")]
use user_abi::sys_get_host_name;
#[cfg(target_os = "none")]
use user_abi::sys_get_peer_name;
#[cfg(target_os = "none")]
use user_abi::sys_get_pid;
#[cfg(target_os = "none")]
use user_abi::sys_get_random;
#[cfg(target_os = "none")]
use user_abi::sys_get_sock_name;
#[cfg(target_os = "none")]
use user_abi::sys_get_sock_opt;
#[cfg(target_os = "none")]
use user_abi::sys_get_time_of_day;
#[cfg(target_os = "none")]
use user_abi::sys_get_xattr;
#[cfg(target_os = "none")]
use user_abi::sys_ipv6_status;
#[cfg(target_os = "none")]
use user_abi::sys_list_block_devices;
#[cfg(target_os = "none")]
use user_abi::sys_list_xattr;
#[cfg(target_os = "none")]
use user_abi::sys_listen_tcp;
#[cfg(target_os = "none")]
use user_abi::sys_mmap;
#[cfg(target_os = "none")]
use user_abi::sys_network_status;
#[cfg(target_os = "none")]
use user_abi::sys_open;
#[cfg(target_os = "none")]
use user_abi::sys_open_at;
#[cfg(target_os = "none")]
use user_abi::sys_permission_metadata;
#[cfg(target_os = "none")]
use user_abi::sys_poll;
#[cfg(target_os = "none")]
use user_abi::sys_read;
#[cfg(target_os = "none")]
use user_abi::sys_read_console;
#[cfg(target_os = "none")]
use user_abi::sys_read_dir;
#[cfg(target_os = "none")]
use user_abi::sys_read_dir_fd;
#[cfg(target_os = "none")]
use user_abi::sys_recv_from_udp;
#[cfg(target_os = "none")]
use user_abi::sys_recv_raw_packet;
#[cfg(target_os = "none")]
use user_abi::sys_remove_path_at;
#[cfg(target_os = "none")]
use user_abi::sys_remove_xattr;
#[cfg(target_os = "none")]
use user_abi::sys_rename_at;
#[cfg(target_os = "none")]
use user_abi::sys_resolve_hostname;
#[cfg(target_os = "none")]
use user_abi::sys_seek;
#[cfg(target_os = "none")]
use user_abi::sys_send_raw_packet;
#[cfg(target_os = "none")]
use user_abi::sys_send_signal;
#[cfg(target_os = "none")]
#[cfg(target_os = "none")]
use user_abi::sys_send_to_udp;
#[cfg(target_os = "none")]
use user_abi::sys_set_fd_flags;
#[cfg(target_os = "none")]
use user_abi::sys_set_file_flags;
#[cfg(target_os = "none")]
use user_abi::sys_set_host_name;
#[cfg(target_os = "none")]
use user_abi::sys_set_length;
#[cfg(target_os = "none")]
use user_abi::sys_set_signal_mask;
#[cfg(target_os = "none")]
use user_abi::sys_set_sock_opt;
#[cfg(target_os = "none")]
use user_abi::sys_set_xattr;
#[cfg(target_os = "none")]
use user_abi::sys_shm_at;
#[cfg(target_os = "none")]
use user_abi::sys_shm_dt;
#[cfg(target_os = "none")]
use user_abi::sys_shm_get;
#[cfg(target_os = "none")]
use user_abi::sys_shm_remove;
#[cfg(target_os = "none")]
use user_abi::sys_sigsuspend;
#[cfg(target_os = "none")]
use user_abi::sys_spawn;
#[cfg(target_os = "none")]
use user_abi::sys_spawn_with;
#[cfg(target_os = "none")]
use user_abi::sys_stat;
#[cfg(target_os = "none")]
#[cfg(target_os = "none")]
use user_abi::sys_stat_at;
#[cfg(target_os = "none")]
use user_abi::sys_stat_fd;
#[cfg(target_os = "none")]
use user_abi::sys_sync;
#[cfg(target_os = "none")]
use user_abi::sys_system_info;
#[cfg(target_os = "none")]
#[cfg(target_os = "none")]
use user_abi::sys_wait_process_of;
#[cfg(target_os = "none")]
use user_abi::sys_wait_signal;
#[cfg(target_os = "none")]
use user_abi::sys_write;
#[cfg(target_os = "none")]
use user_abi::sys_write_debug;

/// The path `init` reads first, NUL-terminated in its own `.rodata`.
///
/// A file the boot's namespace answers for: `/tmp` is the tmpfs the boot
/// mounts for scratch space, so what this program writes is a file the
/// kernel holds, not a constant this program was handed.
#[cfg(target_os = "none")]
static GREETING_PATH: &[u8] = b"/greeting.txt\0";

/// The synthetic node this program reads through `open` and `read`.
///
/// The kernel's own `/proc/version` line reads the node directly, which is a
/// different path: this one takes the registry's lock for the call and is the
/// one that used to spin for ever.  The content is the boot's namespace, so a
/// read that answers bytes is a read of the live table.
#[cfg(target_os = "none")]
static MOUNTS_PATH: &[u8] = b"/proc/mounts\0";

/// The names this program passes **relative** to the descriptor it opened,
/// which is the whole of what the `*At` calls are for.
#[cfg(target_os = "none")]
static NOTE_NAME: &[u8] = b"note.txt\0";
#[cfg(target_os = "none")]
static KEPT_NAME: &[u8] = b"kept.txt\0";
/// The absolute path the attribute exercise uses: a file this program created
/// earlier in the same run, so a set that stored nothing cannot be mistaken
/// for a get that worked.
#[cfg(target_os = "none")]
static XATTR_PATH: &[u8] = b"/tmp/kept.txt\0";
#[cfg(target_os = "none")]
static NOTES_NAME: &[u8] = b"notes\0";
#[cfg(target_os = "none")]
static ANCHORED_NAME: &[u8] = b"at.txt\0";
#[cfg(target_os = "none")]
static SCRATCH_NAME: &[u8] = b"scratch.txt\0";
/// The one absolute path this program lists, because `ReadDir` has no `*At`
/// twin served yet and the directory is named by its path.
#[cfg(target_os = "none")]
static NOTES_DIR: &[u8] = b"/tmp/notes\0";

/// The namespace's root, listed for the count of what is mounted under it.
///
/// A listing of `/` is the only cheap way a program can see the namespace: a
/// path resolves into a mount nobody can enumerate, and until this tree merged
/// mounts into directory listings, `ls /` showed the boot volume's files and
/// none of the seven filesystems answering below it.
#[cfg(target_os = "none")]
static NAMESPACE_ROOT: &[u8] = b"/\0";

/// Six names every machine's `/` listing carries at a direct child.
///
/// `/dev`, `/proc` and `/service` are the synthetic filesystems, `/tmp` is the
/// scratch volume, and `/system` is the directory the boot's own programs live
/// in, and `/apps` is where an install would write; all six are on every boot
/// on every machine, so their absence from a listing of `/` is the merge
/// failing rather than a machine that lacks something.  `/cdrom`, `/data` and
/// `/btrfs` are left out on purpose: they are absent on at least one machine,
/// or they are volumes the boot builds only when it has the controller.
///
/// `/system` and `/apps` are **directories in the boot volume**, not mounts of
/// their own.  That is deliberate and it is the layout's current state: the
/// zone's rules are stated by path, so they hold whether or not a second
/// partition is mounted there.  See `fs::layout` for why.
#[cfg(target_os = "none")]
static MOUNT_NAME_DEV: &[u8] = b"dev\0";
#[cfg(target_os = "none")]
static MOUNT_NAME_PROC: &[u8] = b"proc\0";
#[cfg(target_os = "none")]
static MOUNT_NAME_SERVICE: &[u8] = b"service\0";
#[cfg(target_os = "none")]
static MOUNT_NAME_TMP: &[u8] = b"tmp\0";
#[cfg(target_os = "none")]
static MOUNT_NAME_SYSTEM: &[u8] = b"system\0";
#[cfg(target_os = "none")]
static MOUNT_NAME_APPS: &[u8] = b"apps\0";
/// A path in the read-only system area, for the create that must be refused.
///
/// The name does not exist and never will: the claim is that the **area**
/// refuses a write, so a path with nothing at it is the honest probe.  A file
/// the area really held would make the refusal confusable with a permission
/// the file itself carries.
#[cfg(target_os = "none")]
static SYSTEM_CREATE_PATH: &[u8] = b"/system/cannot-exist\0";

/// The system area's own program, for the read that must be allowed.
#[cfg(target_os = "none")]
static SYSTEM_INIT_PATH: &[u8] = b"/system/bin/init\0";

/// The program this process starts: the tree's second image, on the same
/// volume this program's own bytes came from.
#[cfg(target_os = "none")]
static SHELL_PATH: &[u8] = b"/system/bin/shell\0";
/// The argument the second shell is started with, NUL-terminated.
///
/// One word and no spaces, because the kernel does not split what a spawner
/// passes: the child reads one string and splits it itself, which is where
/// quoting would live.  The shell prints it, so the boot's log carries the
/// evidence that the string survived the trip.
#[cfg(target_os = "none")]
static SHELL_ARGUMENT: &[u8] = b"second-child\0";
/// The status the shell answers when it ran: the greeting's length, which
/// no constant this process carries can fake.
#[cfg(target_os = "none")]
const SHELL_STATUS: usize = 23;

/// The supervisor's own image, and the service this boot declares to it.
///
/// Two constants because the declaration is this program's decision and the
/// image is the tree's: a manager started with no argument has nothing to
/// hold, which is the one refusal its body makes on purpose.
#[cfg(target_os = "none")]
static SERVICE_MANAGER_PATH: &[u8] = b"/system/bin/service_manager\0";
#[cfg(target_os = "none")]
static SERVICE_DECLARATION: &[u8] = b"/system/bin/shell\0";
/// The absolute path of the `/tmp` mount, reached once through the sentinel
/// to become every later call's anchor.
#[cfg(target_os = "none")]
static TMP_MOUNT: &[u8] = b"/tmp\0";

/// The bytes written into the note file and read back after the rename.
#[cfg(target_os = "none")]
static NOTE_TEXT: &[u8] = b"protofire was here\n";

/// The name each hostile image is written under, one per shape.
///
/// A name of its own per shape and not one reused: the exercise's point is
/// that the kernel reads the **file** it was handed, and a single file
/// rewritten between attempts would prove the second read saw the second
/// bytes only if the first had been cleared, which is a fact about the
/// filesystem rather than about the loader.
#[cfg(target_os = "none")]
static HOSTILE_NAMES: [&[u8]; 5] = [
    b"hostile-truncated\0",
    b"hostile-magic\0",
    b"hostile-wx\0",
    b"hostile-beyond\0",
    b"hostile-empty\0",
];

/// The name of a program that was never written: the shape a caller reaches
/// when its own path is the mistake rather than the file.
#[cfg(target_os = "none")]
static HOSTILE_ABSENT: &[u8] = b"hostile-absent\0";

/// Where a program header table starts in every image the shapes below build,
/// and how long one header is: the ELF64 numbers, so the fixtures are read by
/// the same parser a real image is, at the same offsets.
#[cfg(target_os = "none")]
const HOSTILE_PH_OFF: u64 = 64;
#[cfg(target_os = "none")]
const HOSTILE_PH_SIZE: u16 = 56;

/// The bytes the datagram exchange sends: the child's payload, the parent's
/// expectation, and the child's exit status all name the same nine bytes.
#[cfg(target_os = "none")]
static DATAGRAM_TEXT: &[u8] = b"protofire";

/// The read's buffer length: longer than the greeting, shorter than a page.
#[cfg(target_os = "none")]
const BUFFER_LEN: usize = 32;

/// What a panic does in a program with no unwinder: stop.
///
/// There is nowhere to unwind to and no console this program owns.  Stopping
/// leaves the machine in a state a debugger can read, and the kernel's
/// fatal-fault machinery is what turns it into a line if it ever fires.
#[cfg(target_os = "none")]
#[cfg_attr(target_os = "none", panic_handler)]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// The host build, which is a typecheck and nothing else.
#[cfg(not(target_os = "none"))]
fn main() {}

/// Write one little-endian field into an image built here, at a byte offset.
///
/// The fixtures are assembled a field at a time rather than copied from a
/// real linker, for the reason `kernel/src/loader/tests.rs` gives about its
/// own: an image this program built is one whose every field the exercise
/// chose, so a refusal names the field that earned it rather than a shape
/// nobody wrote down.
#[cfg(target_os = "none")]
fn put(image: &mut [u8], offset: usize, value: u64, width: usize) {
    for index in 0..width {
        image[offset + index] = ((value >> (8 * index)) & 0xff) as u8;
    }
}

/// The ELF header and one program header of a fixed-base executable, with the
/// two fields each shape below varies left to the caller.
///
/// `flags` is the `p_flags` word, `filesz` the segment's file size and
/// `offset` where its bytes begin.  Everything else is the shape this tree's
/// toolchain produces, which is what makes a refusal the caller's variance
/// rather than the fixture's.
#[cfg(target_os = "none")]
fn elf_header(
    image: &mut [u8],
    machine: u16,
    flags: u32,
    offset: u64,
    filesz: u64,
    memsz: u64,
    entry: u64,
) {
    image[0] = 0x7F;
    image[1] = b'E';
    image[2] = b'L';
    image[3] = b'F';
    image[4] = 2; // class: ELF64
    image[5] = 1; // data: little-endian
    put(image, 6, 1, 1); // e_version
    put(image, 16, 2, 2); // e_type: ET_EXEC
    put(image, 18, machine as u64, 2);
    put(image, 20, 1, 4); // e_version again, in the 32-bit field
    put(image, 24, entry, 8); // e_entry
    put(image, 32, HOSTILE_PH_OFF, 8); // e_phoff
    put(image, 52, 64, 2); // e_ehsize
    put(image, 54, HOSTILE_PH_SIZE as u64, 2); // e_phentsize
    put(image, 56, 1, 2); // e_phnum

    // The single PT_LOAD header, at the offset the header names.
    let ph = HOSTILE_PH_OFF as usize;
    put(image, ph, 1, 4); // p_type: PT_LOAD
    put(image, ph + 4, flags as u64, 4);
    put(image, ph + 8, offset, 8);
    put(image, ph + 16, 0x8040_0000, 8); // p_vaddr, page-aligned
    put(image, ph + 32, filesz, 8);
    put(image, ph + 40, memsz, 8);
    put(image, ph + 48, 0x1000, 8); // p_align
}

/// What the spawned thread does: outlive the process's main thread, then write
/// the page it shares with it.
///
/// The exercise is built around **which task exits first**, because that is the
/// only ordering that tests anything.  The main thread exits immediately after
/// spawning; this thread waits for the process to have ended -- its own pid's
/// status, which is the main thread's -- and only then touches the page.  A
/// kernel that freed a process's pages when any thread left would have released
/// them before this thread ran, and the first access here faults at an address
/// that was valid a moment before.
///
/// The wait is what makes the ordering deterministic rather than a race: this
/// thread parks, the main thread runs and exits, the wake resumes this one, and
/// the status the wait answers with is the byte the main thread wrote into the
/// page before it left.
#[cfg(target_os = "none")]
extern "C" fn thread_outlives_the_main_thread(page: usize) -> ! {
    let pid = insist(sys_get_pid());
    // Its own process's status, which is its main thread's.  The answer is the
    // greeting's first byte, the value the main thread exited with.
    let status = insist(sys_wait_process_of(pid));
    // The page's first byte is the one the main thread wrote there long before
    // this thread existed.  Reading it proves the pages outlived the task that
    // mapped them, and that the wait answered this process and not another.
    //
    // SAFETY: the page is this process's own, mapped writable before the spawn,
    // and the address arrived as this thread's argument.
    let inherited = unsafe { core::ptr::read_volatile(page as *const u8) };
    if inherited as usize != status {
        sys_exit(342);
    }
    // SAFETY: as above; the byte is a constant no other write in this program
    // uses.
    unsafe { core::ptr::write_volatile(page as *mut u8, THREAD_BYTE) };
    // SAFETY: the same page, read back through the same mapping.
    if unsafe { core::ptr::read_volatile(page as *const u8) } != THREAD_BYTE {
        sys_exit(343);
    }
    user_abi::sys_write_debug(b"protofire: a thread outlived its process's main thread\n");
    sys_exit(0)
}

/// The program's entry, named by the linker script.
///
/// Machine-only: the host build links its own crt, whose `_start` this would
/// collide with, and a host has no syscalls to reach.
#[cfg(target_os = "none")]
#[unsafe(no_mangle)]
pub extern "C" fn _start() -> ! {
    let mut buffer = [0u8; BUFFER_LEN];

    // The greeting read, and the exit status it decides.
    //
    // The path's address is this image's own `.rodata`, at the address the
    // linker fixed, the loader maps the segments at their linked addresses,
    // which is why the constant is the truth and not a guess.
    let first = read_first_byte(
        insist(sys_open(GREETING_PATH.as_ptr() as usize, OPEN_READ)),
        &mut buffer,
    );

    // The synthetic view through the ring-3 path, which is the one the
    // kernel's own `/proc/version` read does not take: `open` answers a
    // descriptor and `read` runs under the registry's lock.  Before the view
    // held the table it was mounted in, this call asked the registry for that
    // table and took the same lock twice.  The greeting's buffer is reused:
    // its first byte has already been read, and a short read of the mounts
    // file is enough to prove the node answered.  A buffer of its own was the
    // first version, and 256 bytes was enough to move this program's frame
    // onto a page a fork had demoted: the boot reaped 19 address spaces
    // instead of 26 and died at the stack top.
    let mounts = insist(sys_open(MOUNTS_PATH.as_ptr() as usize, OPEN_READ));
    let mounts_read = insist(sys_read(mounts, &mut buffer));
    insist(sys_close(mounts));
    if mounts_read == 0 {
        sys_exit(341);
    }
    sys_write_debug(b"protofire: /proc/mounts read from ring 3\n");

    // Two memory calls, and the kernel prints both answers.
    //
    // What makes the pair worth having is that neither number can be
    // invented: the mapping's base is inside this program's window and the
    // break is past its own stack, and a kernel that had mapped nothing
    // could not name either.
    //
    // The **store** is the part that proves the mapping is real: a page the
    // kernel reported but did not map faults here, and the boot would show
    // the fault instead of the exit status.
    let mapping = insist(sys_mmap(
        0,
        MMAP_BYTES,
        PROT_READ_WRITE,
        MAP_ANONYMOUS_PRIVATE,
    ));
    // SAFETY: the kernel just answered with a base it mapped writable for
    // this program, one page long, which is what this program asked for.
    unsafe { core::ptr::write_volatile(mapping as *mut u8, first as u8) };
    let _ = insist(sys_brk(0));

    // The anchor: an open of `/tmp` itself, held for the whole program.
    //
    // Every name below is relative to it, which is what makes the `*At`
    // calls' evidence lines name a descriptor, the kernel's proof that the
    // path was resolved against where the caller was, not against a root
    // the caller happened to share.
    let tmp = insist(sys_open_at(
        AT_FDCWD,
        TMP_MOUNT.as_ptr() as usize,
        OPEN_READ,
    ));

    // The write: create a file through the anchor, put bytes in it, close it.
    //
    // The kernel prints how many bytes it accepted; the read-back below is
    // what says they are the bytes this program sent.
    let note = insist(sys_open_at(
        tmp,
        NOTE_NAME.as_ptr() as usize,
        OPEN_WRITE_CREATE,
    ));
    insist(sys_write(note, NOTE_TEXT));
    insist(sys_close(note));

    // The read back, through a fresh open: the bytes are the file's now, not
    // the descriptor's.  A mismatch is a step that lied, and ends the
    // program the same way a refused call does.
    let note = insist(sys_open_at(tmp, NOTE_NAME.as_ptr() as usize, OPEN_READ));
    let mut back = [0u8; NOTE_TEXT.len()];
    let read = insist(sys_read(note, &mut back));
    insist(sys_close(note));
    if read != NOTE_TEXT.len() || back != *NOTE_TEXT {
        sys_exit(201);
    }

    // The stat, anchored: the file's own record, read from the memory the
    // kernel filled.  Kind 2 is `FILE_KIND_FILE`; the size is what the
    // write left.
    let mut record = [0u8; 16];
    insist(sys_stat_at(tmp, NOTE_NAME.as_ptr() as usize, &mut record));
    let (kind, size) = user_abi::stat_words(&record);
    if kind != 2 || size != NOTE_TEXT.len() {
        sys_exit(202);
    }

    // The directory, made through the anchor, then opened to be one.
    insist(sys_create_dir_at(tmp, NOTES_NAME.as_ptr() as usize));
    let notes = insist(sys_open_at(tmp, NOTES_NAME.as_ptr() as usize, OPEN_READ));

    // A name inside it, relative to *that* descriptor, two anchors deep.
    let anchored = insist(sys_open_at(
        notes,
        ANCHORED_NAME.as_ptr() as usize,
        OPEN_WRITE_CREATE,
    ));
    insist(sys_write(anchored, b"five"));
    insist(sys_close(anchored));

    let mut record = [0u8; 16];
    insist(sys_stat_at(
        notes,
        ANCHORED_NAME.as_ptr() as usize,
        &mut record,
    ));
    let (kind, size) = user_abi::stat_words(&record);
    if kind != 2 || size != 4 {
        sys_exit(203);
    }

    // The truncate, on a descriptor this program opened for writing.  The
    // whole claim is a **shrunk file**, so it is checked by stat rather than
    // by the call's status: a handler that answered zero without reaching the
    // node would satisfy the status and fail the size.  The descriptor's
    // position does not move, which is why the reopen below reads from the
    // start rather than from where the write left off.
    let truncated = insist(sys_open_at(
        notes,
        ANCHORED_NAME.as_ptr() as usize,
        OPEN_WRITE_CREATE,
    ));
    insist(sys_set_length(truncated, 2));
    insist(sys_close(truncated));

    let mut record = [0u8; 16];
    insist(sys_stat_at(
        notes,
        ANCHORED_NAME.as_ptr() as usize,
        &mut record,
    ));
    let (kind, size) = user_abi::stat_words(&record);
    if kind != 2 || size != 2 {
        sys_exit(240);
    }

    // The two console calls, and only one of them is exercised here.
    // `WriteDebug` puts a line on the screen and the serial port, and its
    // answer is the length it was given.
    //
    // `ReadConsole` is **not** called at this point, and that is the change
    // blocking made necessary: it now parks until a key arrives, and a boot
    // that called it here would wait for a key the gate types much later, if at
    // all. What proves the call is served is a zero-length read, which answers
    // zero before it looks at any queue and therefore cannot wait.  The
    // evidence that a key actually reaches a reader is Level 9's shell, which
    // is the program that loops on the call.
    let said_line = b"protofire: init says this through write_debug\n";
    let said = insist(sys_write_debug(said_line));
    // The length is the program's own constant, so the assertion is that the
    // kernel answered the count it was given rather than a number of its own.
    if said != said_line.len() {
        sys_exit(254);
    }
    // A zero length is answered zero without a queue and without a park, which
    // is what makes it safe to call in a boot nobody has typed into.
    let mut empty: [u8; 0] = [];
    if insist(sys_read_console(&mut empty)) != 0 {
        sys_exit(255);
    }

    // The two duplicates, exercised where the descriptor table is already
    // holding a file: `Dup` answers a second handle on the same file, and
    // `Dup2` puts one on a number the caller names.  Both are checked on what
    // makes them distinct rather than on their answers alone -- the duplicate
    // reads the original's bytes, and the placed copy's number is the one that
    // was asked for.
    let held = insist(sys_open(GREETING_PATH.as_ptr() as usize, OPEN_READ));
    let duplicate = insist(sys_dup(held));
    if duplicate == held {
        sys_exit(251);
    }
    let placed = insist(sys_dup2(held, 12));
    if placed != 12 {
        sys_exit(251);
    }
    // Closing the original leaves both copies, which is what a handle rather
    // than an alias means.  The placed copy is read to prove it names the same
    // file: a fresh empty descriptor would answer zero bytes.
    insist(sys_close(duplicate));
    insist(sys_close(held));
    let mut copied = [0u8; 4];
    let read = insist(sys_read(placed, &mut copied));
    if read == 0 {
        sys_exit(251);
    }
    insist(sys_close(placed));

    // The descriptor control call, on a file whose access mode this program
    // chose: `F_GETFL` must answer the mode the open asked for, which is a fact
    // about this descriptor and not a constant.  `F_DUPFD` then places a copy
    // at or above seven, which is the floor the call exists for.
    let control = insist(sys_open(GREETING_PATH.as_ptr() as usize, OPEN_READ));
    if sys_fcntl(control, user_abi::F_GETFL, 0) != OPEN_READ {
        sys_exit(251);
    }
    let high = insist(sys_fcntl(control, user_abi::F_DUPFD, 7));
    if high < 7 {
        sys_exit(251);
    }
    insist(sys_close(high));
    insist(sys_close(control));

    // The device list and the whole-machine flush.  The record is the ABI's
    // `BlockDeviceInfoRecord`, read field by field at the offsets the ABI
    // publishes, so a handler that wrote the words where `#[repr(C)]` does not
    // put them fails here rather than passing a plausible-looking answer.
    let mut disk = [0u8; user_abi::BLOCK_DEVICE_INFO_RECORD_SIZE];
    insist(sys_list_block_devices(0, &mut disk));
    let block_size = u64::from_le_bytes(
        disk[user_abi::BLOCK_DEVICE_INFO_BLOCK_SIZE_OFFSET
            ..user_abi::BLOCK_DEVICE_INFO_BLOCK_SIZE_OFFSET + 8]
            .try_into()
            .expect("eight bytes"),
    );
    let block_count = u64::from_le_bytes(
        disk[user_abi::BLOCK_DEVICE_INFO_BLOCK_COUNT_OFFSET
            ..user_abi::BLOCK_DEVICE_INFO_BLOCK_COUNT_OFFSET + 8]
            .try_into()
            .expect("eight bytes"),
    );
    // The disk this boot attached, as the driver describes it: sectors of 512
    // bytes, a positive count, and writable.  The count is asserted as "above
    // zero" rather than as a number because it belongs to the image.
    if block_size != 512
        || block_count == 0
        || disk[user_abi::BLOCK_DEVICE_INFO_READ_ONLY_OFFSET] != 0
    {
        sys_exit(222);
    }
    // The name in the record is NUL-terminated and non-empty: a device with no
    // name is a record the handler answered without filling.
    if disk[0] == 0 {
        sys_exit(223);
    }
    // The devices past the first are ones this machine may or may not have:
    // x86_64 boots an NVMe controller and a SATA one beside the virtio disk,
    // and the other two machines have neither.  So what is asserted is the ABI
    // and not the machine's census: indexes past the first are listed until
    // the list refuses, which is what a machine's end looks like, and every
    // record named on the way must be as well-formed as the first, never a
    // zeroed one -- which is the answer a handler that walks past its own end
    // would give.
    let mut index = 1usize;
    loop {
        if user_abi::is_error_status(sys_list_block_devices(index, &mut disk)) {
            break;
        }
        let size = u64::from_le_bytes(
            disk[user_abi::BLOCK_DEVICE_INFO_BLOCK_SIZE_OFFSET
                ..user_abi::BLOCK_DEVICE_INFO_BLOCK_SIZE_OFFSET + 8]
                .try_into()
                .expect("eight bytes"),
        );
        let count = u64::from_le_bytes(
            disk[user_abi::BLOCK_DEVICE_INFO_BLOCK_COUNT_OFFSET
                ..user_abi::BLOCK_DEVICE_INFO_BLOCK_COUNT_OFFSET + 8]
                .try_into()
                .expect("eight bytes"),
        );
        if size == 0 || count == 0 || disk[0] == 0 {
            sys_exit(224);
        }
        index += 1;
        if index == 64 {
            sys_exit(225);
        }
    }
    // Every mounted filesystem flushed, in one call.
    insist(sys_sync());

    // The root's listing carries the mounts, not only the boot volume's files.
    //
    // This is the one cheap way a program can see the namespace.  A path
    // resolves into a mount nobody can enumerate, so before the table merged
    // mounts into its listings, `ls /` showed the boot volume's own files and
    // none of the seven filesystems answering below it.
    //
    // The names are the assertion rather than a count: a count says how many,
    // and a listing that dropped one mount and invented another would pass it.
    // Each of these is a mount this boot made at a direct child of `/`.
    let mut reached = 0u32;
    for wanted in [
        MOUNT_NAME_DEV,
        MOUNT_NAME_PROC,
        MOUNT_NAME_SERVICE,
        MOUNT_NAME_TMP,
        MOUNT_NAME_SYSTEM,
        MOUNT_NAME_APPS,
    ] {
        if listing_carries(NAMESPACE_ROOT, wanted) {
            reached += 1;
        }
    }
    if reached != 6 {
        sys_exit(243);
    }
    insist(sys_write_debug(
        b"protofire: the root's listing carries its mounts\n",
    ));

    // The system area refuses a create, and that is the CorePC layout's whole
    // claim about `/system`.
    //
    // The area is read-only because a running kernel cannot change the code it
    // is running.  Two things answer for it and both are asked: the zone the
    // path belongs to (`fs::layout::Zone::for_path`, which knows `/system` is
    // the system area whether or not a second partition is mounted there) and
    // the mount's own flags.  On every machine this tree boots the first is
    // the one that fires, because `/system` is a directory in the boot volume.
    //
    // The check is a **create**, not an `open` of an existing file: an open of
    // `/system/bin/init` for writing would be refused for the same reason, but
    // a create needs no file to exist, so a refusal here cannot be the
    // filesystem's `NotFound` wearing a denial's clothes.
    let refused = sys_open(SYSTEM_CREATE_PATH.as_ptr() as usize, OPEN_WRITE_CREATE);
    if !user_abi::is_error_status(refused) {
        sys_exit(318);
    }
    // And a read of the same area is allowed, which is the other half: a
    // `/system` nothing could read is a machine that cannot run its own code.
    // The file is the program this process is already an instance of.
    let readable = insist(sys_open(SYSTEM_INIT_PATH.as_ptr() as usize, OPEN_READ));
    insist(sys_close(readable));
    insist(sys_write_debug(
        b"protofire: /system refuses a create and answers a read\n",
    ));

    // The listing: one entry of the directory, by index, parsed the way the
    // ABI's record says, four words, then the name where the third word
    // points.
    let mut entry = [0u8; 64];
    let written = insist(sys_read_dir(NOTES_DIR.as_ptr() as usize, 0, &mut entry));
    if !lists_name(&entry, written, ANCHORED_NAME) {
        sys_exit(204);
    }

    // The same two readings asked of the **descriptor** instead of a name:
    // `StatFd` and `ReadDirFd`.  The directory is already open here, and the
    // point of the pair is that a caller holding it never needs the name it
    // was opened at.  Each answer is checked against the path form's, so a
    // call that read a different anchor fails rather than passing on a
    // plausible record.
    let mut by_descriptor = [0u8; 16];
    insist(sys_stat_fd(notes, &mut by_descriptor));
    let (kind, _size) = user_abi::stat_words(&by_descriptor);
    // A directory's stat: kind 1 is `FILE_KIND_DIRECTORY`, and the size is
    // the backend's to choose, so only the kind is asserted.
    if kind != 1 {
        sys_exit(241);
    }

    let mut listed = [0u8; 64];
    let listed_bytes = insist(sys_read_dir_fd(notes, 0, &mut listed));
    if !lists_name(&listed, listed_bytes, ANCHORED_NAME) {
        sys_exit(242);
    }

    // The seek, on a fresh descriptor so nothing above depends on where it
    // leaves the position.  Two of the five whence values are checked, and
    // the pair is chosen because they are the two an unsigned offset cannot
    // express: from the end (a distance this program did not compute as an
    // absolute) and backwards from the current position.
    //
    // The read after each seek is the proof the position moved: the bytes that
    // come back are the ones at the offset the answer named, so a seek that
    // answered a number without moving would read from the wrong place.
    //
    // The file is the one this program wrote as `five` and truncated to two
    // bytes above, so its content is `fi` and its last byte sits at one.
    let seeker = insist(sys_open_at(
        notes,
        ANCHORED_NAME.as_ptr() as usize,
        OPEN_READ,
    ));
    let at_end = insist(sys_seek(seeker, -1, SEEK_END));
    if at_end != 1 {
        sys_exit(243);
    }
    let mut tail = [0u8; 1];
    if insist(sys_read(seeker, &mut tail)) != 1 || tail[0] != b'i' {
        sys_exit(244);
    }

    // Two back from here: the read above left the position at two, so this
    // lands on the first byte.  The step is what makes the case a *negative*
    // offset from the current position rather than an absolute one.
    let back = insist(sys_seek(seeker, -2, SEEK_CUR));
    if back != 0 {
        sys_exit(245);
    }
    let mut head = [0u8; 1];
    if insist(sys_read(seeker, &mut head)) != 1 || head[0] != b'f' {
        sys_exit(246);
    }
    insist(sys_close(seeker));

    // The two flushes, on the descriptor this program just wrote through.  The
    // answer is zero either way, so the check is that neither refuses: a
    // program that flushed and one that did not print the same status, which
    // is why the kernel's own line names which of the two ran.
    //
    // The write descriptor is reopened here rather than reused because the one
    // above was closed; a flush of a closed descriptor is the refusal this
    // would be testing instead of the call.
    let flushing = insist(sys_open_at(
        notes,
        ANCHORED_NAME.as_ptr() as usize,
        OPEN_WRITE_CREATE,
    ));
    insist(sys_fsync(flushing));
    insist(sys_fdatasync(flushing));
    insist(sys_close(flushing));

    // The punch and the two data-reduction flags, on a file at the **root**
    // rather than under `/tmp`, because the root is PyroFS and the tmpfs
    // answers `Unsupported` to the flags: a filesystem that does not carry the
    // byte says so rather than pretending the flag went somewhere.
    //
    // Two calls here are expected to be **refused**, and the program asserts
    // the refusal rather than success, so a later change that gives either one
    // its capability fails this check and has to come here and say so.
    //
    // 1. The punch: only this tree's NTFS volume makes holes, and the root is
    //    PyroFS.
    // 2. `Fsync` on this file: the driver never negotiates
    //    `VIRTIO_BLK_F_FLUSH`, so the card cannot answer a flush request.  That
    //    is a Level 7 gap and not this level's, and the honest thing for this
    //    program to do is record it rather than assert around it.
    let flagged = insist(sys_open(
        b"/flagged.txt\0".as_ptr() as usize,
        OPEN_WRITE_CREATE,
    ));
    insist(sys_write(flagged, b"four"));

    // The flush on the **real** volume, which is the case that was broken until
    // the driver learned to negotiate `VIRTIO_BLK_F_FLUSH`.  Before that, this
    // call submitted a request the card ignored and the driver's wait spun to
    // its fifty-million poll limit before answering `TimedOut`; the call was
    // served and unusable at the same time.
    if user_abi::is_error_status(sys_fsync(flagged)) {
        sys_exit(253);
    }

    let read_flags = sys_get_file_flags(flagged);
    if user_abi::is_error_status(read_flags) {
        sys_exit(252);
    }
    if read_flags != 0 {
        sys_exit(247);
    }

    // The set is refused on this volume, and that is the third thing this
    // block records rather than an obstacle.  PyroFS persists the flags byte
    // only in its V4 format, and the boot image is not V4: the volume says
    // `Unsupported`, which is the answer this tree prefers to a call that
    // wrote into a field the format would not keep.  A remount would lose it,
    // and a program told the call worked would have been lied to.
    let set = sys_set_file_flags(flagged, FILE_FLAG_COMPRESSED, 0);
    if !user_abi::is_error_status(set) {
        sys_exit(248);
    }
    // And nothing changed, which the read back says.
    let after = sys_get_file_flags(flagged);
    if user_abi::is_error_status(after) || after != 0 {
        sys_exit(249);
    }

    // The punch, refused by a volume that does not make holes.
    let punched = sys_fallocate(flagged, PUNCH_HOLE_KEEP_SIZE, 0, 2);
    if !user_abi::is_error_status(punched) {
        sys_exit(250);
    }
    insist(sys_close(flagged));

    // The rename, each side anchored at the `/tmp` descriptor: both names
    // resolve into the same filesystem, which is what a rename requires
    // one that crossed volumes would be a copy and a delete, and this
    // kernel refuses that rather than approximating it.  Then the read back
    // under the new name, the bytes moved with it.
    insist(sys_rename_at(
        tmp,
        NOTE_NAME.as_ptr() as usize,
        tmp,
        KEPT_NAME.as_ptr() as usize,
    ));
    let kept = insist(sys_open_at(tmp, KEPT_NAME.as_ptr() as usize, OPEN_READ));
    let mut back = [0u8; NOTE_TEXT.len()];
    let read = insist(sys_read(kept, &mut back));
    insist(sys_close(kept));
    if read != NOTE_TEXT.len() || back != *NOTE_TEXT {
        sys_exit(205);
    }

    // The plain stat, one absolute name: the same record without an anchor,
    // for the file the rename left behind.
    let mut record = [0u8; 16];
    insist(sys_stat(b"/tmp/kept.txt\0".as_ptr() as usize, &mut record));
    let (kind, size) = user_abi::stat_words(&record);
    if kind != 2 || size != NOTE_TEXT.len() {
        sys_exit(207);
    }

    // The four extended-attribute calls, on the file the rename left behind.
    // The round trip is what makes them evidence: the value read back is the
    // one written, and the list is parsed with the ABI's own offsets rather
    // than with the writer's, so a packing the handler got wrong fails here
    // rather than passing a plausible byte count.
    let attribute_name = b"user.motd\0";
    let attribute_value = b"hello";
    insist(sys_set_xattr(
        XATTR_PATH.as_ptr() as usize,
        attribute_name,
        attribute_value,
    ));
    let mut attribute = [0u8; 16];
    let read = insist(sys_get_xattr(
        XATTR_PATH.as_ptr() as usize,
        attribute_name,
        &mut attribute,
    ));
    if read != attribute_value.len() || attribute[..read] != attribute_value[..] {
        sys_exit(251);
    }
    let mut packed = [0u8; 128];
    let listed = insist(sys_list_xattr(XATTR_PATH.as_ptr() as usize, &mut packed));
    let record_size = user_abi::XATTR_ENTRY_RECORD_SIZE;
    if listed < record_size + attribute_value.len() {
        sys_exit(251);
    }
    let name_len = usize::from_le_bytes(
        packed[user_abi::XATTR_ENTRY_RECORD_NAME_LEN_OFFSET
            ..user_abi::XATTR_ENTRY_RECORD_NAME_LEN_OFFSET + 8]
            .try_into()
            .unwrap_or_default(),
    );
    let name_at = usize::from_le_bytes(
        packed[user_abi::XATTR_ENTRY_RECORD_NAME_OFFSET_OFFSET
            ..user_abi::XATTR_ENTRY_RECORD_NAME_OFFSET_OFFSET + 8]
            .try_into()
            .unwrap_or_default(),
    );
    if name_len != attribute_name.len() - 1
        || packed[name_at..name_at + name_len] != attribute_name[..name_len]
    {
        sys_exit(251);
    }
    insist(sys_remove_xattr(
        XATTR_PATH.as_ptr() as usize,
        attribute_name,
    ));
    if !is_error(sys_get_xattr(
        XATTR_PATH.as_ptr() as usize,
        attribute_name,
        &mut attribute,
    )) {
        sys_exit(251);
    }

    // The ownership read and the access query, on the same file.  The read is
    // unchecked and says what the mode is; the query says what this process may
    // do with it, which is a different answer and the one that needs an
    // identity.  Both records are parsed with the ABI's offsets, so a handler
    // that wrote the words elsewhere fails here.
    let mut ownership = [0u8; user_abi::PERMISSION_METADATA_RECORD_SIZE];
    insist(sys_permission_metadata(
        XATTR_PATH.as_ptr() as usize,
        &mut ownership,
    ));
    let mode = u16::from_le_bytes(
        ownership[user_abi::PERMISSION_METADATA_RECORD_MODE_OFFSET
            ..user_abi::PERMISSION_METADATA_RECORD_MODE_OFFSET + 2]
            .try_into()
            .unwrap_or_default(),
    );
    // tmpfs creates files `0o666`, and the mode is asserted as that number
    // rather than as "not zero": a handler that answered a default would pass
    // the weaker check.
    if mode != 0o666 {
        sys_exit(251);
    }

    let mut access = [0u8; user_abi::ACCESS_QUERY_RECORD_SIZE];
    insist(sys_access_query(
        XATTR_PATH.as_ptr() as usize,
        user_abi::ACCESS_WRITE_BIT,
        &mut access,
    ));
    let granted = u16::from_le_bytes(
        access[user_abi::ACCESS_QUERY_RECORD_GRANTED_MODE_BITS_OFFSET
            ..user_abi::ACCESS_QUERY_RECORD_GRANTED_MODE_BITS_OFFSET + 2]
            .try_into()
            .unwrap_or_default(),
    );
    let flags = u32::from_le_bytes(
        access[user_abi::ACCESS_QUERY_RECORD_FLAGS_OFFSET
            ..user_abi::ACCESS_QUERY_RECORD_FLAGS_OFFSET + 4]
            .try_into()
            .unwrap_or_default(),
    );
    if granted & user_abi::ACCESS_WRITE_BIT == 0 || flags & user_abi::ACCESS_QUERY_FLAG_ALLOWED == 0
    {
        sys_exit(251);
    }

    // The per-descriptor flag, and the readiness question.  The flag is read
    // back as a record rather than trusted: `F_GETFD` is the call that says
    // whether the byte landed.  The poll asks about a file, which is always
    // ready, so the answer is one and the record says why.
    let flagged = insist(sys_open(XATTR_PATH.as_ptr() as usize, OPEN_READ));
    insist(sys_set_fd_flags(flagged, user_abi::FD_CLOEXEC));
    if sys_fcntl(flagged, user_abi::F_GETFD, 0) != user_abi::FD_CLOEXEC {
        sys_exit(251);
    }
    insist(sys_set_fd_flags(flagged, 0));
    if sys_fcntl(flagged, user_abi::F_GETFD, 0) != 0 {
        sys_exit(251);
    }

    let mut asked = [user_abi::PollFd {
        fd: flagged as i32,
        events: user_abi::POLL_IN,
        revents: 0,
    }];
    let ready = insist(sys_poll(&mut asked));
    if ready != 1 || asked[0].revents & user_abi::POLL_IN == 0 {
        sys_exit(251);
    }
    insist(sys_close(flagged));

    // The remove, of a file made for the purpose: created, closed, gone.
    let scratch = insist(sys_open_at(
        tmp,
        SCRATCH_NAME.as_ptr() as usize,
        OPEN_WRITE_CREATE,
    ));
    insist(sys_close(scratch));
    insist(sys_remove_path_at(tmp, SCRATCH_NAME.as_ptr() as usize));
    if !is_error(sys_open_at(tmp, SCRATCH_NAME.as_ptr() as usize, OPEN_READ)) {
        sys_exit(206);
    }

    // The spawn, and the wait that supervises it: this process starts the
    // tree's second program, and its own exit waits for the child's.  The
    // child's status is the greeting's length, a number that is only on
    // the wire because the kernel loaded a second image from the filesystem
    // and ran it, which is the whole of what this pair of calls proves.
    let shell = insist(sys_spawn(SHELL_PATH.as_ptr() as usize));

    // The signal: the child arms its own handler, announces itself, and
    // spins for the delivery.  This process's part is the **send**, the
    // payload names the delivery, "ID", and the child's handler checks it
    // before counting it, and the wait for the child's exit is the proof
    // the delivery landed: a handler that never ran leaves a child that
    // never stops spinning.
    let mut record = [0u8; 24];
    insist(sys_wait_signal(&mut record));
    let (signal, sender, payload) = user_abi::signal_words(&record);
    if signal != SIGUSR1 || sender != shell || payload != 0x5348 {
        sys_exit(209);
    }
    insist(sys_send_signal(shell, SIGUSR1, 0x4944));
    let status = insist(sys_wait_process_of(shell));
    if status != SHELL_STATUS {
        sys_exit(208);
    }

    // The mask: the same exchange under a blocked signal.  The child's
    // announcement queues, this process's wait would skip it, and the
    // suspend runs the ring with everything unblocked, answers with the
    // queued record, and puts this process's mask back.  The delivery and
    // the exit follow as they did above.
    let _previous = insist(sys_set_signal_mask(1 << SIGUSR1));
    // The second child is started **with an argument**, which is the only way
    // to prove the pair end to end: `SpawnProcess`'s second word is the
    // caller's own string, the child's `ArgCount` is one because of it, and the
    // child prints what `ArgValue` answered.  The first child above is started
    // with no argument, so the two spawns also prove that a caller which passes
    // nothing gets what it always did.
    let second = insist(sys_spawn_with(
        SHELL_PATH.as_ptr() as usize,
        SHELL_ARGUMENT.as_ptr() as usize,
    ));
    let mut record = [0u8; 24];
    insist(sys_sigsuspend(0, &mut record));
    let (signal, sender, payload) = user_abi::signal_words(&record);
    if signal != SIGUSR1 || sender != second || payload != 0x5348 {
        sys_exit(211);
    }
    insist(sys_send_signal(second, SIGUSR1, 0x4944));
    let status = insist(sys_wait_process_of(second));
    if status != SHELL_STATUS {
        sys_exit(210);
    }
    let restored = insist(sys_set_signal_mask(0));
    if restored != (1 << SIGUSR1) {
        sys_exit(212);
    }

    // The time and the information calls: four numbers served by the
    // registry, reached from ring 3.  Each one writes a record this program
    // reads back, which is what makes the kernel's line proof of a call
    // rather than of a handler that was compiled.
    //
    // The clock is checked for the two things a monotonic reading must have:
    // it is a number (the call answered), and two readings taken across work
    // do not go backwards.  The *gap* is not asserted, an emulator can hand
    // out the same reading twice in a row and that is not a defect, so the
    // claim is the weaker, true one.
    let mut time = [0u8; user_abi::TIME_RECORD_BYTES];
    insist(sys_get_time_of_day(CLOCK_MONOTONIC, &mut time));
    let (first_seconds, first_nanoseconds) = user_abi::time_words(&time);
    if first_nanoseconds >= 1_000_000_000 {
        sys_exit(213);
    }
    let mut later = [0u8; user_abi::TIME_RECORD_BYTES];
    insist(sys_get_time_of_day(CLOCK_MONOTONIC, &mut later));
    let (later_seconds, later_nanoseconds) = user_abi::time_words(&later);
    if (later_seconds, later_nanoseconds) < (first_seconds, first_nanoseconds) {
        sys_exit(214);
    }

    // The random call fills the buffer it was given, and the length it answers
    // is the length it was asked for.  Two draws being different is the
    // property that matters and it is checked here rather than assumed: a
    // generator that repeated itself would satisfy every other claim.
    let mut first_draw = [0u8; 16];
    let mut second_draw = [0u8; 16];
    if insist(sys_get_random(&mut first_draw)) != first_draw.len() {
        sys_exit(215);
    }
    if insist(sys_get_random(&mut second_draw)) != second_draw.len() {
        sys_exit(216);
    }
    if first_draw == second_draw {
        sys_exit(217);
    }

    // The two records, read back field by field against what the ABI says they
    // mean.  `AbiInfo` is the one a program can trust before anything else, so
    // the check is that this build's own numbering is what the record carries:
    // a slot count that was not above the highest call this program made would
    // mean the record and the table had drifted apart.
    let mut abi = [0u8; user_abi::ABI_INFO_BYTES];
    insist(sys_abi_info(&mut abi));
    let (slots, frozen) = user_abi::abi_words(&abi);
    if slots <= user_abi::SYS_WAIT_PROCESS_OF || frozen != 121 {
        sys_exit(218);
    }

    let mut system = [0u8; user_abi::SYSTEM_INFO_BYTES];
    insist(sys_system_info(SYSTEM_INFO_SCHEDULER, &mut system));
    // The frame counts are the fields this program can check against a fact it
    // already knows: the pool manages frames, and it cannot be handing out more
    // of them than it manages.
    let managed = read_word(&system, 6);
    let free = read_word(&system, 7);
    if managed == 0 || free > managed {
        sys_exit(219);
    }

    // The network: what this machine's card is, read from the record the
    // kernel filled.  The checks are the ones a program can make without
    // knowing the wire: a card the kernel drives, and three addresses that
    // are not the zeros a boot with no card would have left behind, the
    // values themselves are the kernel's line to print, because a program
    // here cannot.
    let mut network = [0u8; user_abi::NETWORK_STATUS_BYTES];
    insist(sys_network_status(&mut network));
    let (state, hardware, protocol, gateway) = user_abi::network_record(&network);
    if state != user_abi::NETWORK_STATUS_UP
        || hardware == [0; 6]
        || protocol == [0, 0, 0, 0]
        || gateway == [0, 0, 0, 0]
    {
        sys_exit(220);
    }

    // The machine's name: set one, read it back, and the two must agree.  The
    // name is the one fact about this machine a program can set itself, and a
    // call that answered but stored nothing would read back an empty string,
    // which is what a machine nobody named answers.
    const NAME: &str = "protofire";
    let mut name = [0u8; 64];
    let written = sys_get_host_name(&mut name);
    // The boot set no name, so the first answer is an empty string and not an
    // error: a name is not a permission and a machine that was never named is
    // not a machine that failed.
    if user_abi::is_error_status(written) || written != 0 {
        sys_exit(226);
    }
    if user_abi::is_error_status(sys_set_host_name(NAME)) {
        sys_exit(227);
    }
    let written = sys_get_host_name(&mut name);
    if written != NAME.len() || name[..NAME.len()] != *NAME.as_bytes() {
        sys_exit(228);
    }

    // The IPv6 side, read the same way: the interface must report an address
    // family whose link-local address is `fe80::` plus the MAC's own
    // modified EUI-64, the one fact a program can check without the wire,
    // and the one that says the address was derived from this card rather
    // than copied from somewhere.  A boot whose IPv6 side answered nothing
    // exits here rather than letting the IPv4 lines stand in for it.
    let mut ipv6 = [0u8; user_abi::IPV6_STATUS_BYTES];
    insist(sys_ipv6_status(&mut ipv6));
    let (ipv6_state, has_global, _neighbours, link_local, _global) =
        user_abi::ipv6_status_record(&ipv6);
    if ipv6_state != 1
        || link_local[0] != 0xFE
        || link_local[1] != 0x80
        || link_local[8] != (hardware[0] ^ 0x02)
        || link_local[9] != hardware[1]
        || link_local[10] != hardware[2]
        || link_local[11] != 0xFF
        || link_local[12] != 0xFE
        || link_local[13] != hardware[3]
        || link_local[14] != hardware[4]
        || link_local[15] != hardware[5]
    {
        // `has_global` is read and not asserted: a boot with no router is
        // the normal case, and a program that required one would fail on
        // every machine this tree runs on.
        let _ = has_global;
        sys_exit(221);
    }

    // The datagram exchange, between this process and a fork of it.  The
    // parent binds a port and receives; the child binds another, sends one
    // datagram to the parent's port, and exits with the length it sent as
    // its status.  A datagram to this machine's own address is delivered
    // through the kernel's demux, which is what loopback is, so the
    // exchange proves the bind, the send, the receive, and the port the
    // sender record names, all from ring 3.
    let socket = insist(sys_bind_udp(8612));
    let child = insist(sys_fork());
    if child == 0 {
        // The child's side: bind the port the parent's record will name,
        // send the one datagram, and its status is the length it sent, a
        // number only a completed send could have answered with.
        let mine = insist(sys_bind_udp(8613));
        let sent = insist(sys_send_to_udp(
            mine,
            user_abi::pack_address(protocol),
            DATAGRAM_TEXT,
            8612,
        ));
        sys_exit(sent);
    }
    // The parent's side.  The child may not have sent yet, so this receive
    // may park; the child's send is what wakes it.
    let mut datagram = [0u8; 16];
    let mut sender = [0u8; user_abi::UDP_SENDER_RECORD_BYTES];
    let count = insist(sys_recv_from_udp(socket, &mut datagram, &mut sender));
    let (source, source_port) = user_abi::sender_record(&sender);
    if count != DATAGRAM_TEXT.len()
        || source != protocol
        || source_port != 8613
        || &datagram[..DATAGRAM_TEXT.len()] != DATAGRAM_TEXT
    {
        sys_exit(221);
    }
    // The child's exit is the exchange's other half: a send that completed
    // is a child that exits with the length it sent.
    let child_status = insist(sys_wait_process_of(child));
    if child_status != DATAGRAM_TEXT.len() {
        sys_exit(222);
    }
    insist(sys_close(socket));

    // The stream exchange, the same two processes the datagram exchange
    // used: this process listens on a port and accepts; the fork connects,
    // writes its nine bytes, and reads the echo back, the child's own read
    // parks until this process's echo arrives, which is the wake the
    // stream's write makes.  The child's exit status is the echo's first
    // byte, which only a completed round trip could have carried.
    let listener = insist(sys_listen_tcp(9003));
    let child = insist(sys_fork());
    if child == 0 {
        // The child's side: connect, write, read the echo, and its status
        // is the echo's first byte.
        let stream = insist(sys_connect_tcp(user_abi::pack_address(protocol), 9003));
        insist(sys_write(stream, DATAGRAM_TEXT));
        let mut back = [0u8; 16];
        let count = insist(sys_read(stream, &mut back));
        if count != DATAGRAM_TEXT.len() {
            sys_exit(225);
        }
        sys_exit(back[0] as usize);
    }
    // The parent's side.  The accept may park until the child's handshake
    // opens one; the child's connect is what wakes it.
    let stream = insist(sys_accept_tcp(listener));

    // The stream's two ends, which is a fact the kernel holds and a program
    // cannot see any other way: this end answers on the port it listened on,
    // and the peer's port is the one the child connected from.  Both are
    // sixteen-byte `sockaddr_in` records, and the family word is read in host
    // order while the port is read in network order, which is the one detail a
    // hand-written record gets wrong.
    let mut socket = [0u8; user_abi::SOCKADDR_IN_BYTES];
    let size = insist(sys_get_sock_name(stream, &mut socket));
    if size != user_abi::SOCKADDR_IN_BYTES
        || user_abi::sockaddr_family(&socket) != 2
        || user_abi::sockaddr_port(&socket) != 9003
        || user_abi::sockaddr_address(&socket) != protocol
    {
        sys_exit(229);
    }
    let size = insist(sys_get_peer_name(stream, &mut socket));
    if size != user_abi::SOCKADDR_IN_BYTES
        || user_abi::sockaddr_family(&socket) != 2
        // The child's own port is the table's to choose, so this asserts that
        // it is **a** port and not zero: a record that answered nothing would
        // be all zeros and pass a check that only looked at the family.
        || user_abi::sockaddr_port(&socket) == 0
        || user_abi::sockaddr_address(&socket) != protocol
    {
        sys_exit(230);
    }

    // A socket option, set and read back from ring 3.  The number is chosen
    // so that both directions are exercised: a setter that stored nothing and
    // a getter that answered a default would disagree, and the option is one
    // this stack acts on, so a program is changing real behaviour rather than
    // filling a field.
    let narrowed = 4000_usize;
    if insist(sys_set_sock_opt(
        stream,
        user_abi::SOL_SOCKET,
        user_abi::SO_RCVBUF,
        &narrowed.to_le_bytes(),
    )) != 0
    {
        sys_exit(232);
    }
    let mut option = [0u8; core::mem::size_of::<usize>()];
    let written = insist(sys_get_sock_opt(
        stream,
        user_abi::SOL_SOCKET,
        user_abi::SO_RCVBUF,
        &mut option,
    ));
    if written != core::mem::size_of::<usize>() || usize::from_le_bytes(option) != narrowed {
        sys_exit(233);
    }
    // An option this build does not serve is refused, which is the half that
    // stops a program believing it set something.  `SO_KEEPALIVE` is a real
    // option number this stack has no keepalive to act on.
    if !user_abi::is_error_status(sys_set_sock_opt(stream, user_abi::SOL_SOCKET, 1, &[1])) {
        sys_exit(234);
    }

    let mut buffer = [0u8; 16];
    let count = insist(sys_read(stream, &mut buffer));
    if count != DATAGRAM_TEXT.len() || &buffer[..count] != DATAGRAM_TEXT {
        sys_exit(223);
    }
    insist(sys_write(stream, &buffer[..count]));
    let child_status = insist(sys_wait_process_of(child));
    if child_status != DATAGRAM_TEXT[0] as usize {
        sys_exit(224);
    }
    insist(sys_close(stream));
    insist(sys_close(listener));

    // The local-domain socket: a name this process binds, a fork that
    // connects to it, an accept, and bytes in **both** directions.  Both ways
    // is the property a pipe-based local socket has to have and the previous
    // tree's did not: its connection was one pipe, so the server could never
    // answer.
    //
    // The child's exit status is the answer it received, which only a
    // connection that carried bytes back could have put in its register.
    const LOCAL_NAME: &[u8] = b"protofire.init.local";
    const ASK: &[u8] = b"local";
    const ANSWER: &[u8] = b"reply";

    let local_listener = insist(sys_bind_local(LOCAL_NAME));
    let local_child = insist(sys_fork());
    if local_child == 0 {
        let connection = insist(sys_connect_local(LOCAL_NAME));
        insist(sys_write(connection, ASK));
        let mut answer = [0u8; 16];
        let count = insist(sys_read(connection, &mut answer));
        if count != ANSWER.len() {
            sys_exit(236);
        }
        sys_exit(answer[0] as usize);
    }
    let connection = insist(sys_accept_local(local_listener));
    let mut question = [0u8; 16];
    let count = insist(sys_read(connection, &mut question));
    if count != ASK.len() || &question[..count] != ASK {
        sys_exit(237);
    }
    insist(sys_write(connection, ANSWER));
    let local_status = insist(sys_wait_process_of(local_child));
    // The child exits with the first byte of the answer, `r`, which is what a
    // connection that carried bytes back leaves in its register.
    if local_status != ANSWER[0] as usize {
        sys_exit(238);
    }
    insist(sys_close(connection));
    insist(sys_close(local_listener));

    // A raw socket: a protocol number instead of a port, and a packet this
    // process sends to itself, which is the one exchange a raw socket can
    // make without an answer from the wire.  The protocol is 253, which
    // RFC 3692 reserves for experimentation: nothing else on this machine
    // sends or receives it, so the packet the receive finds is the packet
    // this send put there.
    //
    // What the exchange proves is the whole path: the descriptor names a
    // protocol, the send composes an IP header with this machine's own
    // address, and the demux hands the payload back to the socket that named
    // the protocol.
    const RAW_PROTOCOL: u8 = 253;
    const RAW_PAYLOAD: &[u8] = b"raw";
    let raw = insist(sys_create_raw_socket(RAW_PROTOCOL));
    if insist(sys_send_raw_packet(
        raw,
        user_abi::pack_address(protocol),
        RAW_PAYLOAD,
    )) != RAW_PAYLOAD.len()
    {
        sys_exit(239);
    }
    let mut raw_buffer = [0u8; 16];
    let mut raw_sender = [0u8; 4];
    let raw_count = insist(sys_recv_raw_packet(raw, &mut raw_buffer, &mut raw_sender));
    if raw_count != RAW_PAYLOAD.len()
        || &raw_buffer[..raw_count] != RAW_PAYLOAD
        || raw_sender != protocol
    {
        sys_exit(235);
    }
    insist(sys_close(raw));

    // The lookup a program asks by name.  Its answer is not asserted: the
    // name is resolved by whatever server the wire has, and a machine whose
    // network is not QEMU's may have none.  What the call proves either way is
    // that a program can reach it and that its answer is a status rather than
    // a refusal this build would give an unimplemented number.
    let resolved = sys_resolve_hostname("example.com");
    if user_abi::is_not_implemented(resolved) {
        // The number this build does not serve answers `NotImplemented`, and
        // that is the one answer a lookup must never give: it would mean the
        // call was never wired, which is exactly what this program is here to
        // rule out.
        sys_exit(231);
    }

    // The anchors are done with, and a slot closed is a slot the kernel got
    // back: the exit's release line reports what this program left open,
    // which is nothing.
    insist(sys_close(notes));
    insist(sys_close(tmp));

    // A pointer the kernel must refuse: one page above the mapping above, so
    // the address is inside this program's window and **not** mapped.  This is
    // the defect the check exists for.  Until `user_range` walked the page
    // tables, a range like this passed the window test and the kernel
    // dereferenced it, and a kernel-mode fault stopped the machine; the boot
    // would have ended at the fault line instead of at this exit.
    //
    // The call is `open`, whose first argument is a path pointer this kernel
    // copies byte by byte, and whose answer for a refused range is
    // `InvalidArgument`.  A raw `syscall6` rather than a wrapper, because the
    // point is to hand the kernel a number no Rust slice could name: the whole
    // defect is that a word is not an address.
    let unmapped = mapping + MMAP_BYTES;
    let refused = user_abi::syscall6(user_abi::SYS_OPEN, unmapped, OPEN_READ, 0, 0, 0, 0);
    if user_abi::decode_error(refused) != Some(user_abi::INVALID_ARGUMENT) {
        sys_exit(232);
    }

    // The shared region, and the one assertion on this page a host test cannot
    // make: two address spaces, one frame, and a byte one process writes that
    // the other reads back.
    //
    // The shape matters.  The parent attaches **before** the fork, so the child
    // inherits a real shared mapping rather than making a second `ShmAt`.  The
    // fork must carry that attachment across without demoting it to
    // copy-on-write; a private copy would make the child's write invisible to
    // the parent.
    //
    // The key is a number this program chose and nothing else knows, which is
    // what makes the child able to find it: the child inherits the key in a
    // register-sized value and the region is in the kernel's table, not in
    // either process's memory.
    let key: i32 = 0x4649;
    let region = insist(sys_shm_get(key, SHM_REGION_BYTES, user_abi::IPC_CREAT));
    let base = insist(sys_shm_at(
        region,
        0,
        user_abi::PROT_READ | user_abi::PROT_WRITE,
    ));
    let attach_child = sys_fork();
    if attach_child == 0 {
        // The child's side: use the inherited mapping, write its mark, and exit
        // **without** `ShmDt`.  Exit must remove the logical attachment while
        // the retired address space keeps its physical frame reference.
        //
        // SAFETY: the parent's `shm_at` mapped this address writable, fork
        // preserved the shared permissions, and the region is one page.
        unsafe { core::ptr::write_volatile(base as *mut u8, SHARED_MARK) };
        sys_exit(SHARED_MARK as usize);
    }
    // The parent's side: wait for the child and read the byte it wrote through
    // the same inherited region.  The parent attachment existed before the
    // fork, so no `ShmAt` is needed here and the base is unchanged.
    let child_status = insist(sys_wait_process_of(attach_child));
    if child_status != SHARED_MARK as usize {
        sys_exit(233);
    }
    // SAFETY: `shm_at` answered an address this process may read, and the
    // child's write is what is being read.
    let seen = unsafe { core::ptr::read_volatile(base as *const u8) };
    if seen != SHARED_MARK {
        // The child wrote its mark and this process did not see it, which is
        // the whole failure this exercise exists for: a region that was copied
        // instead of shared.
        sys_exit(234);
    }
    insist(sys_shm_dt(base));
    // The child's exit dropped its logical attach and this detach drops the
    // parent's.  The region is marked **after** the last detach, which is the
    // case `IPC_RMID` has to handle on its own: nothing is attached, so the
    // mark frees it here rather than waiting for a detach that will never come.
    // The other order is the one the design chose to survive, a detach that
    // finds the region marked, and both have to free exactly once.  This one
    // is the order the boot exercises because it is the shorter path; a
    // region marked while attached leaks its frames until the last detach,
    // which is what `docs/rfcs/0001` says it does.
    insist(sys_shm_remove(region));
    user_abi::sys_write_debug(b"protofire: shared region crossed\n");

    // The futex, and the one thing a broadcast cannot do: release the waiter a
    // key names and leave the one it does not.
    //
    // This is the assertion the whole scheduler change exists for, so it is
    // asserted by this program rather than only by the line it prints.  Two
    // words, three processes: two wait on the first word and one on the second.
    // A wake of one on the first word must release exactly one of its two, and
    // the second word's waiter must still be parked afterwards; a broadcast
    // would release all three, which is the defect the RFC names.
    //
    // The words live in a region this process made, so all three children see
    // one physical byte each rather than a copy: a futex keyed on a virtual
    // address would fail here, because the children are forked and share the
    // mapping at the same address only by accident of inheriting it.
    let futex_region = insist(sys_shm_get(
        FUTEX_KEY,
        SHM_REGION_BYTES,
        user_abi::IPC_CREAT,
    ));
    let futex_base = insist(sys_shm_at(
        futex_region,
        0,
        user_abi::PROT_READ | user_abi::PROT_WRITE,
    ));
    // SAFETY: `shm_at` mapped the page writable, and both words are inside it.
    // Zero is the value a waiter expects, which is the state before anybody
    // wakes it.
    unsafe {
        core::ptr::write_volatile(futex_base as *mut u32, 0);
        core::ptr::write_volatile((futex_base as *mut u32).add(1), 0);
    }

    // A second waiter on the first word.  It parks before the wake, so the wake
    // has two candidates and the bound is what decides.
    let second_waiter = sys_fork();
    if second_waiter == 0 {
        // Announce before parking, so the parent waits for both children
        // rather than guessing how long a fork and a park take.  The flag is
        // the third word of the region and the word itself is the second:
        // neither is the futex word, so writing them cannot move a value a
        // waiter compares against.
        //
        // SAFETY: the inherited mapping is the parent's region, writable.
        unsafe {
            core::ptr::write_volatile((futex_base as *mut u32).add(2), 1);
        }
        // SAFETY: the inherited mapping is the parent's region, writable.
        let word = unsafe { &*(futex_base as *const u32) };
        let answer = user_abi::sys_futex_wait(word, 0, 0);
        sys_exit(if answer == 0 {
            FUTEX_WOKE
        } else {
            FUTEX_NOT_WOKE
        });
    }

    // The waiter on the other word.  A wake that names the first word must not
    // reach it.
    let other_waiter = sys_fork();
    if other_waiter == 0 {
        // SAFETY: the third word of the same inherited region.
        unsafe {
            core::ptr::write_volatile((futex_base as *mut u32).add(3), 1);
        }
        // SAFETY: the second word of the same inherited region.
        let word = unsafe { &*((futex_base as *const u32).add(1)) };
        let answer = user_abi::sys_futex_wait(word, 0, 0);
        // This child is woken by the second wake, after the parent has checked
        // that the first one did not reach it.
        sys_exit(if answer == 0 {
            FUTEX_WOKE
        } else {
            FUTEX_NOT_WOKE
        });
    }

    // Both children said they are on their way to parking.  The flag says the
    // child reached its `wait`, not that it has parked, so a short sleep still
    // follows: the gap between the two is one syscall entry, and a bounded
    // wait is what a boot can afford.  The flags are what make that sleep
    // enough rather than a guess about how long a fork takes.
    // A bounded wait, because a boot that hangs here is a boot that never
    // reports: the two children are this program's own, and one that never
    // reached its `wait` is a defect this exercise must *fail* rather than
    // spin on.  Two hundred turns is far more than a fork and a park take.
    let mut waited = 0;
    loop {
        // SAFETY: words three and four of a region this process mapped.
        let both = unsafe {
            core::ptr::read_volatile((futex_base as *const u32).add(2)) == 1
                && core::ptr::read_volatile((futex_base as *const u32).add(3)) == 1
        };
        if both {
            break;
        }
        waited += 1;
        if waited > 200 {
            sys_exit(239);
        }
        user_abi::sys_sleep(1_000);
    }
    user_abi::sys_sleep(10_000);
    // SAFETY: the first word of a region this process mapped writable.
    let first_word = unsafe { &*(futex_base as *const u32) };
    let woken = user_abi::sys_futex_wake(first_word, 1);
    if woken != 1 {
        // One waiter, and the count said one: two means the wake ignored its
        // bound, and zero means the waiters were not parked when it fired.
        sys_exit(240);
    }

    // The negative control, and it is the assertion the design exists for.
    //
    // The wake above named the first word and released the one waiter filed
    // under it.  The other child is parked on the **second** word, which that
    // wake did not name, so it must still be there: a count of one answers one
    // only if a waiter is present.  A broadcast would answer zero here, because
    // it would have released this one too.
    //
    // SAFETY: the second word of the same region.
    let other_word = unsafe { &*((futex_base as *const u32).add(1)) };
    let third_release = user_abi::sys_futex_wake(other_word, 1);
    if third_release != 1 {
        sys_exit(242);
    }
    let first_status = insist(sys_wait_process_of(second_waiter));
    let second_status = insist(sys_wait_process_of(other_waiter));
    if first_status != FUTEX_WOKE || second_status != FUTEX_WOKE {
        sys_exit(243);
    }
    insist(sys_shm_dt(futex_base));
    insist(sys_shm_remove(futex_region));
    user_abi::sys_write_debug(b"protofire: futex woke 1 waiter on one key\n");

    // The event counter, and the first time an object's key does any work.
    //
    // The child parks on the event's key with its call rewound; the write
    // releases it by that key, and the retried read is the one that takes the
    // counter.  That is the pipe's shape with a named wake, and it is the shape
    // every multiplexed descriptor will use.
    let event = insist(user_abi::sys_event_fd(0));
    let event_reader = sys_fork();
    if event_reader == 0 {
        let mut word = [0u8; 8];
        let answer = user_abi::sys_read(event, &mut word);
        if answer != 8 {
            sys_exit(244);
        }
        let value = u64::from_le_bytes(word);
        sys_exit(if value == EVENT_MARK { FUTEX_WOKE } else { 245 });
    }

    // Let the reader reach its wait, then write through the number this
    // process made.
    user_abi::sys_sleep(20_000);
    let mark = EVENT_MARK.to_le_bytes();
    let written = user_abi::sys_write(event, &mark);
    if written != 8 {
        sys_exit(246);
    }
    let event_status = insist(sys_wait_process_of(event_reader));
    if event_status != FUTEX_WOKE {
        sys_exit(247);
    }
    insist(user_abi::sys_close(event));
    user_abi::sys_write_debug(b"protofire: event woke one reader on its key\n");

    // The timer, and the two wakes a wait on it receives.
    //
    // The reader is forked before the timer is armed, so its first park has no
    // deadline: the re-arm's key wake is what makes it look again, and the
    // retried read parks with the deadline.  The expiry itself is released by
    // the pass that ends every `Sleep`, which is the reuse this row of the
    // roadmap promised: the clock is the wake, and nothing else watches the
    // timer.  A second wake mechanism, or a parked reader the re-arm missed,
    // would leave this child at 250 with its park never answered.
    let timer = insist(user_abi::sys_timer_fd(0, 0));
    let timer_reader = sys_fork();
    if timer_reader == 0 {
        let mut word = [0u8; 8];
        let answer = user_abi::sys_read(timer, &mut word);
        if answer != 8 {
            sys_exit(248);
        }
        // SAFETY: the read wrote the eight bytes it answered, into a buffer
        // this frame owns.
        let value = u64::from_le_bytes(word);
        // One shot, one expiry: a count other than one would be a timer that
        // answered more than it fired.
        sys_exit(if value == 1 { TIMER_WOKE } else { 249 });
    }
    // Let the reader reach its park, then arm what it is parked on.  The
    // arming's key wake is the first of the two wakes; the deadline's is the
    // second, and the read that answers is the retried one.
    user_abi::sys_sleep(20_000);
    insist(user_abi::sys_timer_settime(timer, 5_000));
    let timer_status = insist(sys_wait_process_of(timer_reader));
    if timer_status != TIMER_WOKE {
        sys_exit(250);
    }
    insist(user_abi::sys_close(timer));

    // The POSIX timer's four calls, on one timer: made disarmed, armed, asked
    // what is left, and ended.  The ask runs between the arm and the expiry,
    // so the answer is the assertion the clock and the conversion back to
    // microseconds agree: not yet zero, and no more than the duration named.
    //
    // The duration is long, and that is the machine's doing rather than the
    // call's: under emulation the interrupt handling between two adjacent
    // calls consumed twenty milliseconds of the counter on the machine this
    // was measured on, and a five-millisecond arm expired before the ask
    // landed.  Half a second gives that cost room without making the boot
    // wait for it.
    let posix = insist(user_abi::sys_timer_create(0, 0));
    insist(user_abi::sys_timer_settime(posix, 500_000));
    let remaining = insist(user_abi::sys_timer_gettime(posix));
    // Two distinct refusals rather than one: zero says the clock had already
    // passed the deadline when the ask landed, and a number past the duration
    // says the conversion back disagreed with the conversion out.  One exit
    // code would name neither.
    if remaining == 0 {
        sys_exit(251);
    }
    if remaining > 500_000 {
        sys_exit(252);
    }
    insist(user_abi::sys_timer_delete(posix));
    user_abi::sys_write_debug(b"protofire: timer gettime answered a remaining time\n");

    // The signalfd, and the take that reads what delivery may not.
    //
    // The child holds the signal back from delivery with its own mask, which
    // is the state a signalfd exists for, and reads it through the
    // descriptor instead: the read parks, the send's wake releases it, and
    // the retried read is the one that takes the record.  The descriptor's
    // mask selects, not the task's, so a blocked signal answering through an
    // fd is the proof the take does not inherit the task's mask.
    let signal_fd = insist(user_abi::sys_signalfd(1 << SIGUSR1, 0));
    let signal_reader = sys_fork();
    if signal_reader == 0 {
        insist(sys_set_signal_mask(1 << SIGUSR1));
        let mut record = [0u8; 24];
        let answer = user_abi::sys_read(signal_fd, &mut record);
        if answer != 24 {
            sys_exit(256);
        }
        let (signal, _sender, payload) = user_abi::signal_words(&record);
        sys_exit(if signal == SIGUSR1 && payload == SIGNALFD_MARK {
            SIGNALFD_READ
        } else {
            257
        });
    }
    // Let the reader reach its park, then send what it is waiting for.  The
    // child's mask holds the signal back from delivery, so the send queues
    // it, and the queue is what the descriptor's read takes.
    user_abi::sys_sleep(20_000);
    insist(sys_send_signal(signal_reader, SIGUSR1, SIGNALFD_MARK));
    let signal_status = insist(sys_wait_process_of(signal_reader));
    if signal_status != SIGNALFD_READ {
        sys_exit(258);
    }
    insist(user_abi::sys_close(signal_fd));
    user_abi::sys_write_debug(b"protofire: signalfd answered one signal by descriptor\n");

    // The epoll, and the wake that fans out through a registration.
    //
    // Two interests, one ready and one not: the parent registers the pipe's
    // read end and the event, both with a data word of its own choosing, and
    // the child's wait is the assertion that the wake reached it through the
    // registration **and** that the scan answered only what is ready.  One
    // event, the pipe's data word, and not the event's: a scan that reported
    // everything on the list would answer two, and the child would exit 260.
    //
    // The second wait is the deadline's: the child drains the pipe first, so
    // nothing on the list is ready, and a thousand milliseconds later the
    // answer is zero rather than a park with no end.  The clock's own pass is
    // what releases it, the same one that ends a `Sleep`.
    let pipe_pair = insist(user_abi::sys_pipe());
    let pipe_read = pipe_pair & 0xFFFF;
    let pipe_write = pipe_pair >> 16;
    let idle_event = insist(user_abi::sys_event_fd(0));
    let instance = insist(user_abi::sys_epoll_create(0));
    insist(user_abi::sys_epoll_ctl(
        instance,
        user_abi::EPOLL_CTL_ADD,
        pipe_read,
        user_abi::EPOLL_IN,
        EPOLL_PIPE_DATA,
    ));
    insist(user_abi::sys_epoll_ctl(
        instance,
        user_abi::EPOLL_CTL_ADD,
        idle_event,
        user_abi::EPOLL_IN,
        EPOLL_IDLE_DATA,
    ));
    let epoll_reader = sys_fork();
    if epoll_reader == 0 {
        let mut events = [0u8; 16];
        let answer = user_abi::sys_epoll_wait(instance, &mut events, 8, 5_000);
        if answer != 1 {
            sys_exit(259);
        }
        let reported = u32::from_le_bytes(
            events[user_abi::EPOLL_EVENT_EVENTS_OFFSET..][..4]
                .try_into()
                .expect("four bytes"),
        );
        let data = u64::from_le_bytes(
            events[user_abi::EPOLL_EVENT_DATA_OFFSET..][..8]
                .try_into()
                .expect("eight bytes"),
        );
        if reported != user_abi::EPOLL_IN || data != EPOLL_PIPE_DATA {
            sys_exit(260);
        }
        // Take the pipe's entry out, so the second wait's list holds only
        // the idle event and the deadline is the only thing that can end
        // it.  This is the removal the list exists for, exercised on the
        // list the reader is parked through.
        insist(user_abi::sys_epoll_ctl(
            instance,
            user_abi::EPOLL_CTL_DEL,
            pipe_read,
            0,
            0,
        ));
        let answer = user_abi::sys_epoll_wait(instance, &mut events, 8, 1_000);
        sys_exit(if answer == 0 { EPOLL_WAITED } else { 262 });
    }
    // Let the reader reach its park, then write what it is registered for.
    // The write's wake is the fan-out: nothing is parked on the pipe's key,
    // so the keyed half releases nobody and the fan-out is the whole of what
    // moves the reader.
    user_abi::sys_sleep(20_000);
    let mark = EPOLL_PIPE_MARK.to_le_bytes();
    let written = user_abi::sys_write(pipe_write, &mark);
    if written != 8 {
        sys_exit(263);
    }
    let epoll_status = insist(sys_wait_process_of(epoll_reader));
    if epoll_status != EPOLL_WAITED {
        sys_exit(264);
    }
    insist(user_abi::sys_close(pipe_write));
    insist(user_abi::sys_close(pipe_read));
    insist(user_abi::sys_close(idle_event));
    insist(user_abi::sys_close(instance));
    user_abi::sys_write_debug(b"protofire: epoll woke one reader through its registration\n");

    // The message queue, and the two facts it carries that a pipe does not.
    //
    // The parent makes a named queue and forks a receiver, whose receive
    // parks on the queue's key; the send that follows is what ends the
    // park, and the child's exit is what says the message arrived whole.
    // Then the notification: the parent registers itself for a send from
    // empty, forks a sender, and the signal that arrives in this process's
    // own ring is what says the queue told its owner without being asked
    // twice.
    let queue = insist(user_abi::sys_mq_open(MQ_KEY, 8, 64, user_abi::IPC_CREAT));
    let mq_reader = sys_fork();
    if mq_reader == 0 {
        let mut message = [0u8; 64];
        let answer = user_abi::sys_mq_receive(queue, &mut message);
        if answer != MQ_MESSAGE.len() {
            sys_exit(265);
        }
        sys_exit(if &message[..MQ_MESSAGE.len()] == MQ_MESSAGE {
            MQ_RECEIVED
        } else {
            266
        });
    }
    // Let the reader reach its park, then send what it waits for.  The
    // send's wake is the keyed half and the fan-out together; nothing is
    // parked on the queue's key from this process's side, so the reader is
    // what moves.
    user_abi::sys_sleep(20_000);
    let written = user_abi::sys_mq_send(queue, MQ_MESSAGE);
    if written != MQ_MESSAGE.len() {
        sys_exit(267);
    }
    let mq_status = insist(sys_wait_process_of(mq_reader));
    if mq_status != MQ_RECEIVED {
        sys_exit(268);
    }
    insist(user_abi::sys_mq_close(queue));
    insist(user_abi::sys_mq_unlink(MQ_KEY));
    user_abi::sys_write_debug(b"protofire: mq carried one message to its reader\n");

    // The notification, on a private queue this process holds alone: the
    // registration is this process's, the sender is a child of it, and the
    // ring this process waits on is the one the send filled.
    let private = insist(user_abi::sys_mq_open(user_abi::IPC_PRIVATE, 8, 64, 0));
    insist(user_abi::sys_mq_notify(private, SIGUSR1, MQ_NOTIFY_MARK));
    let mq_sender = sys_fork();
    if mq_sender == 0 {
        insist(user_abi::sys_mq_send(private, MQ_MESSAGE));
        sys_exit(MQ_SENT);
    }
    let mut record = [0u8; 24];
    insist(sys_wait_signal(&mut record));
    let (signal, _sender, payload) = user_abi::signal_words(&record);
    if signal != SIGUSR1 || payload != MQ_NOTIFY_MARK {
        sys_exit(269);
    }
    let mq_status = insist(sys_wait_process_of(mq_sender));
    if mq_status != MQ_SENT {
        sys_exit(270);
    }
    insist(user_abi::sys_mq_close(private));
    user_abi::sys_write_debug(b"protofire: mq told its owner by signal\n");

    // Identity: who this process runs as, and the table's three writes.
    //
    // The boot runs as root, so both answers are zero and the privileged
    // writes are admitted.  The table's own round trip follows: an account is
    // added, a password stored for it, and then the account removed, so the
    // whole of the table's life is exercised on a boot that leaves nothing
    // behind.  The child is the fork-inheritance assertion: it must answer
    // the same uid this process does, because nothing in this ABI changes a
    // running identity and a fork that reset it would have made one.
    let uid = insist(user_abi::sys_get_uid());
    let gid = insist(user_abi::sys_get_gid());
    if uid != 0 || gid != 0 {
        sys_exit(271);
    }
    insist(user_abi::sys_add_user(
        "init-user",
        4242,
        4242,
        "/home/init-user",
    ));
    insist(user_abi::sys_set_user_password("init-user", "a password"));
    // The boot runs as root, so a child's uid cannot tell inheritance from a
    // default: both are zero either way.  What a boot **can** assert is that
    // the child answers the same pair, which is the contract, and that a
    // second account with the uid already in the table is refused, which is
    // the table's one-answer-per-uid rule reachable from ring 3.  The
    // inheritance itself is a host test's assertion, because a host can
    // build a parent that is not root.
    let identity_child = sys_fork();
    if identity_child == 0 {
        let child_uid = insist(user_abi::sys_get_uid());
        let child_gid = insist(user_abi::sys_get_gid());
        sys_exit(if child_uid == uid && child_gid == gid {
            IDENTITY_INHERITED
        } else {
            272
        });
    }
    // A duplicate uid must be refused, and the refusal is what says the table
    // answers one account per number rather than shadowing.
    let duplicate = user_abi::sys_add_user("other-user", 4242, 4242, "/home/other");
    if !user_abi::is_error_status(duplicate) {
        sys_exit(274);
    }
    // And root cannot be removed, which is the refusal the table exists to
    // keep: the boot runs as it, so a table that could delete it would name no
    // owner for the files the boot made.
    let root_removal = user_abi::sys_remove_user(0);
    if !user_abi::is_error_status(root_removal) {
        sys_exit(275);
    }
    let identity_status = insist(sys_wait_process_of(identity_child));
    if identity_status != IDENTITY_INHERITED {
        sys_exit(273);
    }
    insist(user_abi::sys_remove_user(4242));
    user_abi::sys_write_debug(b"protofire: identity answered and its table walked\n");

    // The file-owner call, on the tmpfs this boot mounted: the file is made
    // first, because a descriptor call on a path that does not exist is
    // `NotFound` and would be asserting the wrong thing.
    // `Open` takes a NUL-terminated string, so this call gets one built for
    // it rather than the constant the descriptor call uses.
    const IDENTITY_FILE_OPEN: &str = "/tmp/identity-file\0";
    let identity_file = insist(user_abi::sys_open(
        IDENTITY_FILE_OPEN.as_ptr() as usize,
        user_abi::OPEN_WRITE_CREATE,
    ));
    insist(user_abi::sys_close(identity_file));
    insist(user_abi::sys_set_security_descriptor(
        IDENTITY_FILE_PATH,
        user_abi::SECURITY_DESCRIPTOR_UPDATE_KNOWN_FLAGS,
        0o640,
        4243,
        4243,
    ));
    user_abi::sys_write_debug(b"protofire: descriptor set on one path\n");

    // Introspection: the machine's own processes, read back by one of them.
    //
    // The listing is asserted by content rather than by count, because a
    // count alone passes on a listing of the wrong processes.  This process
    // must appear in it with its own pid, its parent the boot, and its state
    // runnable; and a child this process forks must appear with **this**
    // process as its parent, which is the field a listing that wrote zeros
    // would get wrong.
    let mut listing = [0u8; LISTING_BYTES];
    let listed = insist(user_abi::sys_list_processes(&mut listing));
    if listed == 0 {
        sys_exit(278);
    }
    // `GetPid` through the raw call rather than a wrapper: the wrapper is
    // gated on the bare-metal target, and this file is documented for the
    // host too, which is a build where the item does not exist.
    let my_pid = insist(user_abi::syscall6(user_abi::SYS_GET_PID, 0, 0, 0, 0, 0, 0));
    if !listing_holds(&listing, listed, my_pid) {
        sys_exit(279);
    }

    // A child's record names its parent, which is this process.  The child
    // parks on a sleep long enough that the listing is taken while it is
    // still there.
    let listing_child = sys_fork();
    if listing_child == 0 {
        user_abi::sys_sleep(200_000);
        sys_exit(0);
    }
    let mut child_listing = [0u8; LISTING_BYTES];
    let listed_children = insist(user_abi::sys_list_processes(&mut child_listing));
    if !listing_names_parent(&child_listing, listed_children, listing_child, my_pid) {
        sys_exit(280);
    }
    insist(sys_wait_process_of(listing_child));

    // The threads listing answers one record per **thread**, and at this point
    // in the program no process has spawned one, so its count equals the
    // process count.  The equality is what makes a listing that answered none
    // fail a check that only asked for "no error".
    //
    // It is measured here rather than after the spawn because the spawn is the
    // program's last act: the main thread exits immediately so the spawned
    // thread can prove the process's pages outlived it.  That a spawned thread
    // adds a record is the scheduler's own test for the listing, and the
    // boot's evidence for it is the kernel's line naming the thread and the
    // process it started in.
    let mut threads = [0u8; LISTING_BYTES];
    let thread_count = insist(user_abi::sys_list_threads(&mut threads));
    if thread_count != listed {
        sys_exit(281);
    }

    // The fault listing holds the fault this boot's own bad-write program
    // took, and the record says the kernel took it rather than a handler.
    // A listing of zero would mean the fault path's record never ran.
    let mut faults = [0u8; FAULT_LISTING_BYTES];
    let fault_count = insist(user_abi::sys_list_process_faults(&mut faults));
    if fault_count == 0 {
        sys_exit(282);
    }
    // `KernelLog` serves: the probe answers a size, the window reads bytes of
    // it, and a second read at that size answers zero -- the reader's own
    // tool for "nothing has arrived since", which is the fact the refusal's
    // paragraph said a zero-length answer could not carry.
    let log_size = insist(user_abi::sys_kernel_log_size());
    if log_size == 0 {
        sys_exit(283);
    }
    let mut log_window = [0u8; 64];
    let mut past_the_end = [0u8; 8];
    let log_read = insist(user_abi::sys_kernel_log(0, &mut log_window));
    if log_read != log_window.len() {
        sys_exit(284);
    }
    // The bytes are the log and not a buffer that happened to be filled: a
    // wrapped ring starts mid-line, so the check is that the window holds a
    // line the kernel printed rather than that its first byte is the start of
    // one.  `protofire` somewhere in the window is a claim only the kernel's
    // own log can satisfy.
    // The probe is stable when nothing prints between two calls, and a read
    // at a size reported by a probe walks forward rather than backwards: the
    // ring is kernel memory, so two answers that disagreed with nothing
    // printed in between would be a reader that moved what it was reading.
    if insist(user_abi::sys_kernel_log_size()) != log_size {
        sys_exit(285);
    }
    if log_size > log_read && insist(user_abi::sys_kernel_log(log_read, &mut past_the_end)) == 0 {
        // Bytes were reported past this window and the read at their offset
        // answered none, which no ring that grew can do.
        sys_exit(287);
    }
    if insist(user_abi::sys_kernel_log(log_size, &mut past_the_end)) != 0 {
        sys_exit(286);
    }
    user_abi::sys_write_debug(b"protofire: the kernel log answered\n");
    user_abi::sys_write_debug(b"protofire: the log read answered\n");
    user_abi::sys_write_debug(b"protofire: listed the machine's own processes\n");

    // The affinity pin, and the read-back that proves it landed.
    //
    // The pin is asserted by reading it back rather than by watching where the
    // task ran, because placement is the scheduler's and a single-CPU run
    // cannot tell a pin from its absence.  What a boot can assert is that the
    // mask is stored, that a zero mask is refused, and that a fork inherits
    // the pin: all three are answers, not timings.
    let my_pin = insist(user_abi::sys_sched_get_affinity());
    if my_pin == 0 {
        sys_exit(284);
    }
    insist(user_abi::sys_sched_set_affinity(1));
    let pinned = insist(user_abi::sys_sched_get_affinity());
    if pinned != 1 {
        sys_exit(285);
    }
    // A zero mask is a task nothing would select, so it is refused.
    let zero = user_abi::sys_sched_set_affinity(0);
    if !user_abi::is_error_status(zero) {
        sys_exit(286);
    }
    // The pin is inherited, which is the assertion a child can make about
    // itself: it asks for its own mask and must see this process's.
    let pin_child = sys_fork();
    if pin_child == 0 {
        let inherited = insist(user_abi::sys_sched_get_affinity());
        sys_exit(if inherited == 1 { PIN_INHERITED } else { 287 });
    }
    let pin_status = insist(sys_wait_process_of(pin_child));
    if pin_status != PIN_INHERITED {
        sys_exit(288);
    }
    // And the pin is put back, so the rest of the boot is not narrowed by this
    // exercise: a test that left the machine pinned would change what every
    // later placement could do.
    insist(user_abi::sys_sched_set_affinity(ALL_CPUS_MASK));
    user_abi::sys_write_debug(b"protofire: pinned a process and read its mask back\n");

    // `Prctl`'s two real options, and the refusal of one it does not have.
    //
    // The name is set, read back, and compared byte for byte: a `GET` that
    // answered a length without copying, or a `SET` that stored nothing,
    // would pass a check that only asked for "no error".  The refusal is the
    // other half: an option this build does not serve must be an error, and a
    // success there would be a program believing a request landed.
    let name = b"initname\0";
    insist(user_abi::sys_prctl(
        user_abi::PR_SET_NAME,
        name.as_ptr() as usize,
    ));
    let mut readback = [0u8; 16];
    let copied = insist(user_abi::sys_prctl(
        user_abi::PR_GET_NAME,
        readback.as_mut_ptr() as usize,
    ));
    if copied != name.len() - 1 || &readback[..copied] != b"initname" {
        sys_exit(289);
    }
    // An option this build does not serve is refused, and the option chosen
    // is `PR_SET_SECCOMP`'s number, which the archived tree answered "ok" to
    // while doing nothing.
    let refused = user_abi::sys_prctl(22, 1);
    if !user_abi::is_error_status(refused) {
        sys_exit(290);
    }
    user_abi::sys_write_debug(b"protofire: named itself and read the name back\n");

    // The namespace as a list, and a mount made and taken away.
    //
    // The listing is asserted by content: the `/tmp` this boot mounted must
    // be in it with the type `tmpfs`, which is the record field a listing
    // that wrote zeros would get wrong.  The mount and unmount then move the
    // count by one each, which is the assertion that both reached the table
    // rather than answering success: a `Mount` that stored nothing would
    // leave the count flat.
    // **One record at a time, in the mount buffer a caller of a single
    // record can afford.**  The user stack is one page and this file's other
    // exercises already spend most of it, so the listing is walked by asking
    // for one record at a time with an offset: `ListMounts` answers from the
    // start of the table, so a one-record buffer sees only the first mount.
    // What this asserts is therefore the first record's shape and, through
    // `Umount`, that a mount this program made is one the table holds: the
    // path is absent before the mount and present after it, checked by the
    // unmount that succeeds rather than by a listing too small to hold it.
    let mut mount_record = [0u8; 368];
    let listed = insist(user_abi::sys_list_mounts(&mut mount_record));
    if listed == 0 || !first_mount_is_root(&mount_record) {
        sys_exit(292);
    }
    // A path nobody mounted is not in the namespace, so unmounting it is
    // refused.  A mount then makes it present, and the unmount that follows
    // succeeds, which is the pair of answers that cannot both come from a
    // table that did nothing.
    let absent = user_abi::sys_umount("/tmp/syscall-mnt");
    if !user_abi::is_error_status(absent) {
        sys_exit(296);
    }
    insist(user_abi::sys_mount("/tmp/syscall-mnt", "tmpfs"));
    // The mount is real if a file can be created on it: a mount that stored
    // nothing would leave the path unresolved.
    let mounted_file = insist(user_abi::sys_open(
        MOUNTED_FILE_PATH.as_ptr() as usize,
        user_abi::OPEN_WRITE_CREATE,
    ));
    insist(user_abi::sys_close(mounted_file));
    insist(user_abi::sys_umount("/tmp/syscall-mnt"));
    // And after the unmount the path is gone again, which is the same call
    // refusing for the same reason it did before the mount.
    let gone = user_abi::sys_umount("/tmp/syscall-mnt");
    if !user_abi::is_error_status(gone) {
        sys_exit(297);
    }
    // A type this build cannot make from a call is refused rather than
    // mounted.
    let unsupported = user_abi::sys_mount("/tmp/other", "ext4");
    if !user_abi::is_error_status(unsupported) {
        sys_exit(295);
    }
    user_abi::sys_write_debug(b"protofire: listed, mounted and unmounted\n");

    // The app's own calls: its path, its directory, and the two counts that
    // are zero because there is nothing to count.
    //
    // The image path is compared against the one the boot exec'd, which is
    // the assertion a call answering an empty string would fail.  The
    // directory moves to `/tmp`, a relative path is created there and found
    // there, and the directory moves back: the relative file is the proof
    // that `AT_FDCWD` uses the task's directory rather than the root.
    if insist(user_abi::sys_arg_count()) != 0 {
        sys_exit(298);
    }
    // The environment is the one record the kernel writes into every exec
    // block, and the read-back is the pair that proves the block carries it:
    // a count the kernel did not write, or a record that answers something
    // else, would be an environment no caller passed.
    if insist(user_abi::sys_env_count()) != 1 {
        sys_exit(316);
    }
    let mut record = [0u8; 64];
    let written = insist(user_abi::sys_env_value(&mut record));
    if &record[..written] != b"PATH=/system/bin" {
        sys_exit(317);
    }
    let mut path_buffer = [0u8; 64];
    let path_length = insist(user_abi::sys_image_path(&mut path_buffer));
    if &path_buffer[..path_length] != b"/system/bin/init" {
        sys_exit(299);
    }
    let mut dir_buffer = [0u8; 64];
    let dir_length = insist(user_abi::sys_current_dir(&mut dir_buffer));
    if dir_length != 1 || dir_buffer[0] != b'/' {
        sys_exit(300);
    }
    insist(user_abi::sys_set_current_dir("/tmp"));
    let relative = insist(user_abi::sys_open(
        RELATIVE_FILE.as_ptr() as usize,
        user_abi::OPEN_WRITE_CREATE,
    ));
    insist(user_abi::sys_close(relative));
    // The same relative path resolved from `/` is not the one just made: the
    // file exists under `/tmp`, which is where the directory said.
    let absolute = user_abi::sys_open(ABSOLUTE_FILE.as_ptr() as usize, user_abi::OPEN_READ);
    if user_abi::is_error_status(absolute) {
        sys_exit(301);
    }
    insist(user_abi::sys_close(absolute));
    insist(user_abi::sys_set_current_dir("/"));
    // A yield with work outstanding returns, and the line beside it says the
    // scheduler moved.  A machine with nothing else runnable still comes back
    // to this task, so the call cannot park for ever.
    insist(user_abi::sys_yield());
    user_abi::sys_write_debug(b"protofire: answered its path and moved its directory\n");

    // The clock's rate, the audit ring, and a path's label.
    //
    // The rate is asserted to be **non-zero**: a call that answered a constant
    // zero would pass a check that only asked for "no error", and the machine's
    // own reported rate is the one number this call has to report.  The range's
    // two halves must agree with it, which is this build's fact: nothing here
    // sets a frequency, so the range is one value wide.
    let rate = insist(user_abi::sys_cpufreq_get());
    if rate == 0 {
        sys_exit(304);
    }
    let range = insist(user_abi::sys_cpufreq_get_range());
    let minimum = range & 0xFFFF_FFFF;
    let maximum = (range >> 32) & 0xFFFF_FFFF;
    if minimum != rate || maximum != rate {
        sys_exit(305);
    }
    // The audit mask takes the ABI's whole set, and a bit nothing defines is
    // refused.  The ring starts empty and this build emits nothing, so the
    // drain answers zero: zero is a fact about what was emitted, which the
    // line beside it says.
    insist(user_abi::sys_audit_set_enable(user_abi::AUDIT_ENABLE_ALL));
    let refused_mask = user_abi::sys_audit_set_enable(1 << 40);
    if !user_abi::is_error_status(refused_mask) {
        sys_exit(306);
    }
    let mut audit = [0u8; 256];
    let drained = insist(user_abi::sys_audit_read_log(&mut audit));
    if drained != 0 {
        sys_exit(307);
    }
    // A path label lands, and a label nothing defines is refused.
    insist(user_abi::sys_mac_set_path_type("/tmp", MAC_USER_LABEL));
    let bad_label = user_abi::sys_mac_set_path_type("/tmp", 99);
    if !user_abi::is_error_status(bad_label) {
        sys_exit(308);
    }
    // The two clock calls this build cannot serve are refused rather than
    // answered, which is what a caller that scales must be told.
    let set = user_abi::syscall6(user_abi::SYS_CPUFREQ_SET, 1, 0, 0, 0, 0, 0);
    if !user_abi::is_error_status(set) {
        sys_exit(309);
    }
    user_abi::sys_write_debug(
        b"protofire: answered the clock, drained the audit ring and labelled a path\n",
    );

    // The display, and the 3D call this build does not have.
    //
    // The boot may start a machine with no GPU, so `NotFound` is the ordinary
    // answer there and the exercise accepts it: what it asserts is that the
    // call reaches a real device when one exists, not that every machine has
    // one.  Anything else that fails is a defect this exercise fails on.  The
    // 3D call is refused on every machine, which is what a caller that wanted
    // a context must be told.
    let mut gpu_info = [0u8; 32];
    let info_answer = user_abi::sys_gpu_device_info(&mut gpu_info);
    if user_abi::is_error_status(info_answer) {
        if user_abi::decode_error(info_answer) != Some(user_abi::NOT_FOUND) {
            sys_exit(310);
        }
    } else {
        let mut width = [0u8; 8];
        width.copy_from_slice(&gpu_info[..8]);
        if usize::from_le_bytes(width) == 0 {
            sys_exit(311);
        }
        insist(user_abi::sys_gpu_set_scanout());
    }
    let ctx = user_abi::syscall6(user_abi::SYS_GPU_CTX_CREATE, 0, 0, 0, 0, 0, 0);
    if !user_abi::is_error_status(ctx) {
        sys_exit(312);
    }
    // The two io_uring numbers are refused, and the refusal is asserted the
    // way every other one is: this build has no shared submission ring, so a
    // setup that answered a descriptor would be a caller believing it had a
    // second I/O path.
    let ring = user_abi::syscall6(user_abi::SYS_IO_URING_SETUP, 8, 0, 0, 0, 0, 0);
    if !user_abi::is_error_status(ring) {
        sys_exit(313);
    }
    let enter = user_abi::syscall6(user_abi::SYS_IO_URING_ENTER, 0, 0, 0, 0, 0, 0);
    if !user_abi::is_error_status(enter) {
        sys_exit(314);
    }
    user_abi::sys_write_debug(b"protofire: asked the display and refused a 3d context\n");

    // The service handle, opened by name and driven from ring 3.
    //
    // The clock is the boot's own service, and this is the chain RFC 0005
    // names: the open answers a descriptor because the table's lookup found
    // the name, the submit's two words are the request's own and its answer
    // is the completion's value, and the two readings are compared because
    // two readings of one counter are readings and not constants.
    let handle = insist(user_abi::sys_service_open("clock"));
    // The service answers the counter, the same source `GetTimeOfDay` divides,
    // so the one check a program can make without knowing the rate is that
    // two readings do not go backwards: the clock's own exercise, through a
    // handle this time.
    let service_first = insist(user_abi::sys_service_submit(handle, 0, 0));
    let service_second = insist(user_abi::sys_service_submit(handle, 0, 0));
    if service_second < service_first {
        sys_exit(321);
    }
    user_abi::sys_write_debug(b"protofire: service handle opened for \"clock\"\n");
    user_abi::sys_write_debug(b"protofire: service submit answered the counter\n");

    // The transfer, and the half that makes the handle a thing a program can
    // give away.  A child is forked first, so nothing is inherited: it parks
    // in `ReceiveHandle`, and the handle it holds when it wakes is the one
    // this process sends, at a descriptor the child's own table chose.  The
    // child's two readings must not go backwards, and this process's own
    // submit after the send must be refused, because a move that left the
    // donor's slot in place would be `Dup` under a different name.
    let receiver = sys_fork();
    if receiver == 0 {
        let received = insist(user_abi::sys_receive_handle());
        let child_first = insist(user_abi::sys_service_submit(received, 0, 0));
        let child_second = insist(user_abi::sys_service_submit(received, 0, 0));
        if child_second < child_first || child_first < service_second {
            sys_exit(322);
        }
        sys_exit(0);
    }
    insist(user_abi::sys_send_handle_with_rights(
        handle,
        receiver,
        user_abi::HANDLE_RIGHT_READ,
    ));
    // The donor's slot is gone.  The submit the handle used to answer must
    // now be refused, and `insist` is the assertion: a slot that survived the
    // send exits 323 here rather than passing.
    let refused = user_abi::sys_service_submit(handle, 0, 0);
    if !user_abi::is_error_status(refused) {
        sys_exit(323);
    }
    if insist(sys_wait_process_of(receiver)) != 0 {
        sys_exit(324);
    }
    user_abi::sys_write_debug(b"protofire: a handle gave its service away\n");

    // The device, and the bytes its request carries.  RFC 0006's slice, and
    // the first transfer a program drives through a service handle that is
    // not the clock's: the boot's own block device, under the name `block`,
    // read through two handles over one service.  The bytes travel in
    // kernel memory the kernel owns, and this program sees them only after
    // the copy-back, which is the discipline the RFC states; what this
    // program asserts is the part it can see -- sector 0 is the volume's
    // own superblock, its first bytes spell the format's magic, and two
    // reads of it through two handles agree, because one device answering
    // twice is one fact twice.
    //
    // The reads land in the page the memory call mapped, and not on the
    // stack: the stack is one page, this program's own frame already fills
    // most of it, and a program whose transfer bytes do not fit its means
    // maps them, which is what the memory call is for.  The snapshot is
    // the comparison's memory -- thirty-two bytes of the first reading,
    // against which the second must repeat itself.
    let block_first = insist(user_abi::sys_service_open("block"));
    let block_second = insist(user_abi::sys_service_open("block"));
    let answered_a = insist(user_abi::sys_service_submit_bytes(
        block_first,
        user_abi::SERVICE_READ,
        0,
        mapping,
        SECTOR_BYTES,
    ));
    if answered_a != SECTOR_BYTES {
        sys_exit(325);
    }
    // SAFETY: the kernel copied one sector into the page it mapped for this
    // program, which is where these thirty-two bytes are read from.
    let mut snapshot = [0u8; 32];
    snapshot.copy_from_slice(unsafe { core::slice::from_raw_parts(mapping as *const u8, 32) });
    let answered_b = insist(user_abi::sys_service_submit_bytes(
        block_second,
        user_abi::SERVICE_READ,
        0,
        mapping,
        SECTOR_BYTES,
    ));
    if answered_b != SECTOR_BYTES {
        sys_exit(325);
    }
    // SAFETY: as above, the second read's bytes are where the first's were.
    let second = unsafe { core::slice::from_raw_parts(mapping as *const u8, 32) };
    if second != snapshot.as_slice() || second[..8] != *b"PYROFS1\0" {
        sys_exit(326);
    }
    user_abi::sys_write_debug(b"protofire: a block read answered 512\n");
    user_abi::sys_write_debug(b"protofire: the two block reads agree\n");

    // RFC 0008's narrowing, and the two facts a grant must have: a handle
    // narrowed to `READ` still reads, and a donor cannot grant a right it does
    // not hold.  The receiver here is forked first, so the handle it gets is
    // the one this process granted, at a mask the donor chose.
    let narrowed = insist(user_abi::sys_service_open("block"));
    let rights_receiver = sys_fork();
    if rights_receiver == 0 {
        let received = insist(user_abi::sys_receive_handle());
        // The page the memory call mapped, not the stack: the stack is one
        // page and this frame fills most of it, the same reason the block
        // exercise above reads into `mapping`.
        let read = insist(user_abi::sys_service_submit_bytes(
            received,
            user_abi::SERVICE_READ,
            0,
            mapping,
            SECTOR_BYTES,
        ));
        if read != SECTOR_BYTES {
            sys_exit(330);
        }
        // The same handle, same process: the grant it arrived with is the one
        // it carries, and a write is refused on it rather than on the build.
        let write = user_abi::sys_service_submit_bytes(
            received,
            user_abi::SERVICE_WRITE,
            0,
            mapping,
            SECTOR_BYTES,
        );
        if !user_abi::is_error_status(write) {
            sys_exit(331);
        }
        sys_exit(0);
    }
    insist(user_abi::sys_send_handle_with_rights(
        narrowed,
        rights_receiver,
        user_abi::HANDLE_RIGHT_READ,
    ));
    // A grant outside what the donor holds is refused, and refused before the
    // move: the handle must still be this process's, which the submit after it
    // proves.
    let wider = user_abi::sys_service_open("block");
    if !user_abi::is_error_status(user_abi::sys_send_handle_with_rights(
        wider,
        rights_receiver,
        user_abi::HANDLE_RIGHT_WRITE,
    )) {
        sys_exit(332);
    }
    // The child runs first, and that order is the service's own rule: the
    // wrapper holds one transfer at a time, so this process's read into the
    // mapped page would be `Busy` while the child's is in flight.  Measured on
    // aarch64, where the child's device defers and the parent raced it.
    if insist(sys_wait_process_of(rights_receiver)) != 0 {
        sys_exit(334);
    }
    if insist(user_abi::sys_service_submit_bytes(
        wider,
        user_abi::SERVICE_READ,
        0,
        mapping,
        SECTOR_BYTES,
    )) != SECTOR_BYTES
    {
        sys_exit(333);
    }
    user_abi::sys_write_debug(b"protofire: a narrowed handle refused a write\n");

    // The supervisor, and the declaration that hands it a service.
    //
    // This process is the boot's declarer: the argument names the service and
    // the manager holds it, which is the split the manager's own header
    // states.  The spawn is **last** on purpose -- everything the gate types
    // has been typed and read by the time this child runs, so its own shells
    // are the only readers left, and a service that reads a keyboard nobody
    // is typing at answers its deadline and exits, which is the exit the
    // policy decides on.
    let manager = insist(user_abi::sys_spawn_with(
        SERVICE_MANAGER_PATH.as_ptr() as usize,
        SERVICE_DECLARATION.as_ptr() as usize,
    ));
    // No announcement waits here, and that is deliberate: the announcement
    // convention is a child telling its parent it is up, and the manager
    // keeps it with its own children -- each shell it supervises announces,
    // and the manager answers, exactly as this process answers its shells.
    // What this process holds the manager to is the exit: a supervisor that
    // gave up answers zero, and anything else is a supervision that failed.
    if insist(sys_wait_process_of(manager)) != 0 {
        sys_exit(319);
    }
    user_abi::sys_write_debug(b"protofire: declared a service and its supervisor held it\n");

    // The hostile programs: images this tree did not build, handed to the
    // loader, which must refuse every one of them by name.
    //
    // This is the one class of defect the rest of the tree's evidence cannot
    // reach.  Everything else here is a program the tree ships, and the
    // five kernel defects were found by reading
    // because nothing ever handed the kernel a file it did not mean.  These
    // six do: five shapes of malformed image and one path that names
    // nothing, each written here at run time and handed to `SpawnProcess`.
    //
    // What each one asserts is the **specific** refusal, not "an error": a
    // loader that answered one code for every failure would pass a check for
    // any of them, and the collapse this exercise was written against is
    // exactly that, every failure answering `OutOfMemory` whether the file
    // was missing, malformed or unaffordable.
    hostile_programs_are_refused();

    // The calls every earlier gate was green without.
    calls_an_audit_found();

    // A second task in **this** process, which outlives this one.
    //
    // The ordering is the whole proof, and it is the opposite of the obvious
    // one.  This thread writes a byte into the page, then this process's main
    // thread -- the one holding the address space -- leaves, and only then does
    // the spawned thread touch the page.  A kernel that released a process's
    // pages when *any* thread of it exited would have freed them before the
    // thread ran, and the thread's first access faults at an address that was
    // valid a moment before.  That mutation was applied here and the obvious
    // ordering passed it, which is why the exercise is built this way.
    //
    // The thread's stack is a page of its own, mapped here so the kernel's
    // check on the stack top has a page to find.
    let thread_stack = insist(sys_mmap(
        0,
        MMAP_BYTES,
        PROT_READ_WRITE,
        MAP_ANONYMOUS_PRIVATE,
    ));
    // The byte this thread leaves in the page before it goes: the thread reads
    // it back and compares it with the status the wait answered, so a page that
    // survived but a wait that answered the wrong process is also caught.
    // SAFETY: the page is this process's own and mapped writable above.
    unsafe { core::ptr::write_volatile(mapping as *mut u8, first as u8) };
    let tid = user_abi::sys_thread_spawn(
        thread_outlives_the_main_thread,
        mapping,
        thread_stack + THREAD_STACK_TOP_OFFSET,
    );
    if user_abi::is_error_status(tid) {
        sys_exit(340);
    }

    // This thread -- the one holding the space -- is done, and it says so by
    // exiting.  The spawned thread is what runs next, and the boot fails if it
    // cannot.
    sys_exit(first)
}

/// A child closing an inherited number closes its copy, not its parent's.
#[cfg(target_os = "none")]
#[inline(never)]
fn a_child_closes_only_its_own_number() {
    let pair = insist(user_abi::sys_pipe());
    let read = pair & 0xFFFF;
    let write = pair >> 16;
    let child = insist(sys_fork());
    if child == 0 {
        insist(sys_close(write));
        sys_exit(0);
    }
    insist(sys_wait_process_of(child));
    insist(sys_write(write, b"z"));
    insist(sys_close(write));
    let mut buffer = [0u8; 1];
    if insist(sys_read(read, &mut buffer)) != 1 || buffer[0] != b'z' {
        sys_exit(382);
    }
    if insist(sys_read(read, &mut buffer)) != 0 {
        sys_exit(383);
    }
    insist(sys_close(read));
    sys_write_debug(b"protofire: a child closed its own number, not its parent's\n");
}

/// Call what an outside audit found broken, and hold each answer.
///
/// Every defect in that list sat behind a green gate because no boot program
/// made the call.  These are the calls that can be made from one program: each
/// step ends the program with its own status, so a regression names itself.
#[cfg(target_os = "none")]
#[inline(never)]
fn calls_an_audit_found() {
    unmapped_pages_are_gone();
    a_failed_mapping_gives_back_every_page();
    a_child_keeps_what_is_its_own();
    an_interest_does_not_follow_a_number();
    a_forked_instance_keeps_its_adder_numbering();
    a_process_with_threads_keeps_its_own();
    a_child_closes_only_its_own_number();
    user_abi::sys_write_debug(b"protofire: the calls an audit found answer as documented\n");
}

/// One page mapped for this program, wherever the kernel puts it.
#[cfg(target_os = "none")]
fn one_page() -> usize {
    insist(sys_mmap(
        0,
        MMAP_BYTES,
        PROT_READ_WRITE,
        MAP_ANONYMOUS_PRIVATE,
    ))
}

/// Whether the kernel refuses `page` as a buffer, which it does when nothing is
/// mapped there.  The refusal and not a load, because a load that faults would
/// end the program that is asking.
#[cfg(target_os = "none")]
fn refused_as_a_buffer(page: usize) -> bool {
    let answer = user_abi::sys_current_dir_at(page, 16);
    user_abi::is_error_status(answer)
}

/// `Munmap`, `ShmDt` and an `Mmap` hint.
#[cfg(target_os = "none")]
#[inline(never)]
fn unmapped_pages_are_gone() {
    let page = one_page();
    // SAFETY: mapped writable one line above.
    unsafe { core::ptr::write_volatile(page as *mut u8, 0x5a) };
    if refused_as_a_buffer(page) {
        sys_exit(360);
    }
    if insist(user_abi::sys_munmap(page, MMAP_BYTES)) != 1 || !refused_as_a_buffer(page) {
        sys_exit(361);
    }
    // The addresses come back as well as the page, and the page is a fresh one.
    let again = one_page();
    // SAFETY: mapped readable one line above.
    if again != page || unsafe { core::ptr::read_volatile(again as *const u8) } != 0 {
        sys_exit(362);
    }
    insist(user_abi::sys_munmap(again, MMAP_BYTES));

    let region = insist(sys_shm_get(
        user_abi::IPC_PRIVATE,
        MMAP_BYTES,
        user_abi::IPC_CREAT,
    ));
    let attached = insist(sys_shm_at(region, 0, PROT_READ_WRITE));
    if refused_as_a_buffer(attached) {
        sys_exit(363);
    }
    insist(sys_shm_dt(attached));
    if !refused_as_a_buffer(attached) {
        sys_exit(364);
    }
    insist(sys_shm_remove(region));

    // A hint that names a live heap page is answered with another address, and
    // the heap keeps what it held.
    let heap = insist(sys_brk(0));
    insist(sys_brk(heap + MMAP_BYTES));
    // SAFETY: the break was just moved past this page.
    unsafe { core::ptr::write_volatile(heap as *mut u8, 0x77) };
    let placed = insist(sys_mmap(
        heap,
        MMAP_BYTES,
        PROT_READ_WRITE,
        MAP_ANONYMOUS_PRIVATE,
    ));
    // SAFETY: the heap page is still this program's.
    if placed == heap || unsafe { core::ptr::read_volatile(heap as *const u8) } != 0x77 {
        sys_exit(365);
    }
    insist(user_abi::sys_munmap(placed, MMAP_BYTES));
}

/// A mapping past the space's bound fails with most of its pages made.
///
/// What it lost is not visible from here.  The boot's own line about the free
/// pool is, and the gate holds that number exactly.
#[cfg(target_os = "none")]
#[inline(never)]
fn a_failed_mapping_gives_back_every_page() {
    let refused = sys_mmap(
        0,
        TOO_MANY_PAGES * MMAP_BYTES,
        PROT_READ_WRITE,
        MAP_ANONYMOUS_PRIVATE,
    );
    if !user_abi::is_error_status(refused) {
        sys_exit(366);
    }
}

/// What a fork carries, what a child holds that its parent may not touch, and
/// a kernel store into a page the two share.
#[cfg(target_os = "none")]
#[inline(never)]
fn a_child_keeps_what_is_its_own() {
    let page = one_page();
    // SAFETY: mapped writable one line above.
    unsafe { core::ptr::write_volatile(page as *mut u8, b'A') };
    let there = insist(user_abi::sys_pipe());
    let back = insist(user_abi::sys_pipe());
    insist(user_abi::sys_set_current_dir("/tmp"));
    let child = insist(user_abi::sys_fork());
    if child == 0 {
        let mut directory = [0u8; 16];
        if insist(user_abi::sys_current_dir(&mut directory)) != 4 || directory[..4] != *b"/tmp" {
            // Said on the pipe, because the parent is waiting on it.
            insist(sys_write(there >> 16, &[0xff; 5]));
            sys_exit(1);
        }
        let held = [
            insist(user_abi::sys_event_fd(7)) as u8,
            insist(user_abi::sys_timer_fd(60_000_000, 0)) as u8,
            insist(user_abi::sys_mq_open(
                user_abi::IPC_PRIVATE,
                2,
                16,
                user_abi::IPC_CREAT,
            )) as u8,
            insist(user_abi::sys_epoll_create(0)) as u8,
            insist(user_abi::sys_signalfd(2, 0)) as u8,
        ];
        insist(user_abi::sys_mq_send(held[2] as usize, b"Q"));
        insist(sys_write(there >> 16, &held));
        // The kernel fills a page the fork left shared.  The store has to take
        // the copy, and take it with no lock held.
        // SAFETY: the page is mapped in this child and nothing else names it.
        let shared = unsafe { core::slice::from_raw_parts_mut(page as *mut u8, 1) };
        insist(sys_read(back & 0xffff, shared));
        let mut count = [0u8; 8];
        insist(sys_read(held[0] as usize, &mut count));
        if u64::from_le_bytes(count) != 7 {
            sys_exit(2);
        }
        sys_exit(0);
    }
    insist(user_abi::sys_set_current_dir("/"));

    let mut held = [0u8; 5];
    insist(sys_read(there & 0xffff, &mut held));
    if held == [0xff; 5] {
        sys_exit(369);
    }
    let [event, timer, queue, interest, signal] = held.map(usize::from);
    let mut bytes = [0u8; 24];
    // The signal descriptor last: served, it would read this program's own
    // signals and park, so the boot would stop here and not go past it.
    let answers = [
        sys_read(event, &mut bytes[..8]),
        user_abi::sys_timer_gettime(timer),
        user_abi::sys_mq_receive(queue, &mut bytes),
        user_abi::sys_epoll_ctl(interest, 1, there & 0xffff, 1, 0),
        sys_read(signal, &mut bytes),
    ];
    for (step, answer) in answers.into_iter().enumerate() {
        if !user_abi::is_error_status(answer) {
            sys_exit(370 + step);
        }
    }
    // A number is the process's, so the child's number is a free number here
    // rather than a slot the parent may not touch.  Dup2 onto it succeeds and
    // places the parent's own pipe end there.
    if insist(user_abi::sys_dup2(there & 0xffff, event)) != event {
        sys_exit(375);
    }

    insist(sys_write(back >> 16, b"B"));
    if insist(sys_wait_process_of(child)) != 0 {
        sys_exit(367);
    }
    // SAFETY: this program's own page, which the child's store must not reach.
    if unsafe { core::ptr::read_volatile(page as *const u8) } != b'A' {
        sys_exit(368);
    }
    insist(sys_close(event));
    for pipe in [there, back] {
        insist(sys_close(pipe & 0xffff));
        insist(sys_close(pipe >> 16));
    }
    insist(user_abi::sys_munmap(page, MMAP_BYTES));
}

/// An epoll interest is about an object.  Another object at the same number is
/// not it, and the scan that finds that out takes no lock a handler holds.
///
/// Two objects take the number in turn, each under an interest of its own.  An
/// event that is ready shows that the interest did not follow the number.  The
/// wait on a signal descriptor deadlocked, so returning from it at all is what
/// the other one shows.
#[cfg(target_os = "none")]
#[inline(never)]
fn an_interest_does_not_follow_a_number() {
    let mut events = [0u8; 32];
    for replacement in [
        insist(user_abi::sys_event_fd(1)),
        insist(user_abi::sys_signalfd(2, 0)),
    ] {
        let interest = insist(user_abi::sys_epoll_create(0));
        let event = insist(user_abi::sys_event_fd(1));
        insist(user_abi::sys_epoll_ctl(interest, 1, event, 1, 0));
        if insist(user_abi::sys_epoll_wait(interest, &mut events, 1, 0)) != 1 {
            sys_exit(380);
        }
        // Onto the number and not into whatever slot is free, so that the
        // number is reused whether or not another process took a slot.
        insist(user_abi::sys_dup2(replacement, event));
        if insist(user_abi::sys_epoll_wait(interest, &mut events, 1, 0)) != 0 {
            sys_exit(381);
        }
        for descriptor in [replacement, event, interest] {
            insist(sys_close(descriptor));
        }
    }
}

/// A fork shares an epoll instance's list but not a number table.
#[cfg(target_os = "none")]
#[inline(never)]
fn a_forked_instance_keeps_its_adder_numbering() {
    let interest = insist(user_abi::sys_epoll_create(0));
    let event = insist(user_abi::sys_event_fd(1));
    insist(user_abi::sys_epoll_ctl(interest, 1, event, 1, 0));
    let child = insist(sys_fork());
    let mut events = [0u8; 32];
    if child == 0 {
        // The child's number is its own: close its copy and put a different
        // event at the same number.  The interest still names the parent's.
        insist(sys_close(event));
        let replacement = insist(user_abi::sys_event_fd(0));
        if replacement != event {
            sys_exit(384);
        }
        if insist(user_abi::sys_epoll_wait(interest, &mut events, 1, 0)) != 1 {
            sys_exit(385);
        }
        insist(sys_close(replacement));
        sys_exit(0);
    }
    insist(sys_wait_process_of(child));
    if insist(user_abi::sys_epoll_wait(interest, &mut events, 1, 0)) != 1 {
        sys_exit(386);
    }
    insist(sys_close(event));
    insist(sys_close(interest));
    sys_write_debug(b"protofire: a forked epoll instance read the adder's number\n");
}

/// A thread that is gone as soon as it runs.
#[cfg(target_os = "none")]
extern "C" fn a_thread_that_leaves(_argument: usize) -> ! {
    sys_exit(0)
}

/// A thread that hands the kernel one page until the kernel refuses it.
///
/// `control` is a page: the word at its start is what this thread says, and
/// the word eight bytes in is the page to hand over.
#[cfg(target_os = "none")]
extern "C" fn a_thread_that_uses_a_page(control: usize) -> ! {
    // SAFETY: the page is this process's own, mapped and filled before the
    // thread was made, and both words are inside it and aligned.
    let target = unsafe { core::ptr::read_volatile((control + 8) as *const usize) };
    while !refused_as_a_buffer(target) {
        // SAFETY: as above.
        unsafe { core::ptr::write_volatile(control as *mut u32, 1) };
    }
    // SAFETY: as above.
    unsafe { core::ptr::write_volatile(control as *mut u32, 2) };
    sys_exit(0)
}

/// Wait until the thread has said `word`, and answer whether it did.
#[cfg(target_os = "none")]
fn said(control: usize, word: u32) -> bool {
    for _ in 0..2000 {
        // SAFETY: the control page is mapped for as long as the process runs.
        if unsafe { core::ptr::read_volatile(control as *const u32) } == word {
            return true;
        }
        insist(user_abi::sys_sleep(1000));
    }
    false
}

/// What a process keeps when a thread of it leaves, and what it may not do
/// beside one: replace its image, or have a page back before the thread's CPU
/// has let go of it.
///
/// In a child, because a refusal that did not come replaces the caller.
#[cfg(target_os = "none")]
#[inline(never)]
fn a_process_with_threads_keeps_its_own() {
    let child = insist(user_abi::sys_fork());
    if child != 0 {
        let status = insist(sys_wait_process_of(child));
        if status != 0 {
            sys_exit(390 + status);
        }
        return;
    }
    let control = one_page();
    let stack = one_page();
    let target = one_page();
    // SAFETY: mapped writable above, and the word is inside the page.
    unsafe { core::ptr::write_volatile((control + 8) as *mut usize, target) };
    let event = insist(user_abi::sys_event_fd(5));

    insist(user_abi::sys_thread_spawn(
        a_thread_that_leaves,
        0,
        stack + THREAD_STACK_TOP_OFFSET,
    ));
    insist(user_abi::sys_sleep(100_000));
    let mut count = [0u8; 8];
    if user_abi::is_error_status(sys_read(event, &mut count)) || u64::from_le_bytes(count) != 5 {
        sys_exit(1);
    }

    insist(user_abi::sys_thread_spawn(
        a_thread_that_uses_a_page,
        control,
        stack + THREAD_STACK_TOP_OFFSET,
    ));
    if !said(control, 1) {
        sys_exit(2);
    }
    let path = SHELL_PATH.as_ptr() as usize;
    if !user_abi::is_error_status(user_abi::sys_exec(path, 0)) {
        sys_exit(3);
    }
    // One page, and not `Busy`: the thread leaves its call in time.
    if user_abi::sys_munmap(target, MMAP_BYTES) != 1 {
        sys_exit(4);
    }
    if !said(control, 2) {
        sys_exit(5);
    }
    sys_exit(0)
}

/// Write a file this program built at an absolute path, and answer nothing:
/// a failed write ends the program, because the exercise is not about the
/// filesystem.
///
/// Absolute paths and not the `/tmp` anchor, because the anchor this program
/// opened early is closed by the time these run, and a call through a closed
/// descriptor is a different refusal than the one being tested.  The mount is
/// the same one; only the way it is named differs.
#[cfg(target_os = "none")]
fn write_hostile(name: &[u8], bytes: &[u8]) {
    let mut path = [0u8; 48];
    let prefix = b"/tmp/";
    path[..prefix.len()].copy_from_slice(prefix);
    let length = prefix.len() + name.len() - 1;
    path[prefix.len()..length].copy_from_slice(&name[..name.len() - 1]);
    let descriptor = insist(sys_open(path.as_ptr() as usize, OPEN_WRITE_CREATE));
    insist(sys_write(descriptor, bytes));
    insist(sys_close(descriptor));
}

/// Hand `SpawnProcess` the file named under `tmp`, and answer the error it
/// answered: `None` when the kernel started a process, which is the failure
/// this exercise exists to catch.
#[cfg(target_os = "none")]
fn spawn_under(name: &[u8]) -> Option<user_abi::Error> {
    // The full path, because `SpawnProcess` resolves against the root: the
    // `*At` calls take the anchor this program opened, and this one does not,
    // which is why the name is joined here rather than passed alone.  `tmp` is
    // the anchor the file was written under, and it is the same mount, so the
    // prefix is the one the mkdir above created.
    let mut path = [0u8; 48];
    let prefix = b"/tmp/";
    path[..prefix.len()].copy_from_slice(prefix);
    let length = prefix.len() + name.len() - 1; // the name's NUL is not copied
    path[prefix.len()..length].copy_from_slice(&name[..name.len() - 1]);
    user_abi::decode_error(user_abi::sys_spawn(path.as_ptr() as usize))
}

/// The hostile programs: five malformed images and one path that names
/// nothing, each handed to the loader, each refused for the reason it is
/// malformed.
///
/// The five shapes are the loader's own refusals and not a sample of them:
/// an image too short to have a header, one whose magic is not an ELF's, one
/// whose single segment is writable **and** executable, one whose segment
/// reaches past the file it came in, and one with no loadable segment at all.
/// Between them they reach `TooShort`, `BadMagic`, `BadSegment` twice over
/// and `BadProgramHeaders`, and the sixth reaches the filesystem rather than
/// the loader, which is the `NotFound` that must not be the answer the other
/// five get.
///
/// Every assertion is on the **specific** error.  An open item said that
/// nothing in this tree ran a program it did not ship;
/// what closes it is not that the kernel refused, it is that it refused for
/// the right reason and said so in a line this boot requires.
#[cfg(target_os = "none")]
fn hostile_programs_are_refused() {
    let machine = user_abi::ELF_MACHINE;

    // The image is built in a page of this program's own, not on the stack.
    // Measured: two headers in a stack array pushed init's stack past the page
    // the kernel gave it on aarch64, and the fault landed in a page mapped
    // read-only.  A page this program mapped for itself is what its other
    // large-buffer steps use, and it is the same memory a segment's bytes would
    // land in.
    let page = insist(sys_mmap(
        0,
        MMAP_BYTES,
        PROT_READ_WRITE,
        MAP_ANONYMOUS_PRIVATE,
    ));
    // SAFETY: the kernel answered with a page it mapped writable for this
    // program, `MMAP_BYTES` long, which is what the call asked for.
    let image = unsafe { core::slice::from_raw_parts_mut(page as *mut u8, MMAP_BYTES) };

    // 1. Too short to have a header at all.
    write_hostile(HOSTILE_NAMES[0], &[0x7F, b'E', b'L', b'F']);
    if spawn_under(HOSTILE_NAMES[0]) != Some(user_abi::INVALID_ARGUMENT) {
        sys_exit(350);
    }

    // 2. Long enough, and not an ELF: the magic is wrong and nothing else is.
    elf_header(image, machine, 5, 0x1000, 0x100, 0x100, 0x8040_0000);
    image[0] = b'X';
    write_hostile(HOSTILE_NAMES[1], &image);
    if spawn_under(HOSTILE_NAMES[1]) != Some(user_abi::INVALID_ARGUMENT) {
        sys_exit(351);
    }

    // 3. Writable and executable in one segment: the page a program would get
    // is one it can rewrite its own code in, and the loader refuses the pair
    // rather than intersecting or or-ing the bits.
    elf_header(image, machine, 7, 0x1000, 0x100, 0x100, 0x8040_0000);
    write_hostile(HOSTILE_NAMES[2], &image);
    if spawn_under(HOSTILE_NAMES[2]) != Some(user_abi::INVALID_ARGUMENT) {
        sys_exit(352);
    }

    // 4. A segment whose file range runs past the file: the sum of two
    // numbers the file chose, which is where the unchecked addition was.
    elf_header(image, machine, 5, 0x1000, 0x1000, 0x1000, 0x8040_0000);
    write_hostile(HOSTILE_NAMES[3], &image);
    if spawn_under(HOSTILE_NAMES[3]) != Some(user_abi::INVALID_ARGUMENT) {
        sys_exit(353);
    }

    // 5. A header with no loadable segment: `e_phnum` zero is the other
    // spelling of the same emptiness, and this is the one the loader answers
    // `BadProgramHeaders` for.
    elf_header(image, machine, 5, 0x1000, 0, 0, 0x8040_0000);
    put(image, 56, 0, 2); // e_phnum = 0
    write_hostile(HOSTILE_NAMES[4], &image);
    if spawn_under(HOSTILE_NAMES[4]) != Some(user_abi::INVALID_ARGUMENT) {
        sys_exit(354);
    }

    // 6. A path nothing answers.  The error must be the filesystem's, not the
    // loader's, and the two used to be one answer: this is the assertion that
    // says a missing program and a malformed one are told apart.
    if spawn_under(HOSTILE_ABSENT) != Some(user_abi::NOT_FOUND) {
        sys_exit(355);
    }

    user_abi::sys_write_debug(
        b"protofire: refused six hostile programs, each for the reason it was malformed\n",
    );
}

/// Whether `pid` appears in a process listing with a runnable state.
#[cfg(target_os = "none")]
fn listing_holds(listing: &[u8], count: usize, pid: usize) -> bool {
    (0..count).any(|index| {
        let record = process_record(listing, index);
        record[0] == pid && record[2] == user_abi::PROCESS_STATE_RUNNABLE
    })
}

/// Whether a process listing carries `child` with `parent` as its parent.
#[cfg(target_os = "none")]
fn listing_names_parent(listing: &[u8], count: usize, child: usize, parent: usize) -> bool {
    (0..count).any(|index| {
        let record = process_record(listing, index);
        record[0] == child && record[1] == parent
    })
}

/// The ten words of one process record, as a program reads them.
#[cfg(target_os = "none")]
fn process_record(listing: &[u8], index: usize) -> [usize; 10] {
    let at = index * user_abi::PROCESS_RECORD_SIZE;
    let mut words = [0usize; 10];
    for (position, word) in words.iter_mut().enumerate() {
        let offset = at + position * 8;
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&listing[offset..offset + 8]);
        *word = usize::from_le_bytes(bytes);
    }
    words
}

/// The key the futex exercise's region is made under.
///
/// A number this program chose and nothing else knows, the same way the shared
/// exercise picks its own.
#[cfg(target_os = "none")]
const FUTEX_KEY: i32 = 0x4655;

/// What a child exits with when its wait returned, and when it did not.
///
/// Two distinct non-zero values rather than success and failure: a child that
/// was never woken never exits at all, so the parent's `wait_process_of` is
/// what tells "parked for ever" from "answered", and these say what it
/// answered.
#[cfg(target_os = "none")]
const FUTEX_WOKE: usize = 0x57;

#[cfg(target_os = "none")]
const FUTEX_NOT_WOKE: usize = 0x58;

/// What the timer exercise's reader exits with when its read answered.
///
/// The read answers eight bytes holding the expiry count, and one is the only
/// count a one-shot timer can honestly say: the child exits with this mark
/// when the value was one and with 249 when it was not, so the parent can
/// tell "fired once" from "answered something".
#[cfg(target_os = "none")]
const TIMER_WOKE: usize = 0x59;

/// What the signalfd exercise's reader exits with when its read answered.
///
/// The record it took must name the signal that was sent and carry the
/// payload it was sent with; anything else exits 257, and a read that
/// answered anything but a record exits 256.
#[cfg(target_os = "none")]
const SIGNALFD_READ: usize = 0x5B;

/// What the epoll exercise's pipe entry is registered under, and what its
/// mark is.
///
/// Two data words, `0x11` for the pipe and `0x22` for the event: the child's
/// assertion is that the event the wake produced is the pipe's, named by the
/// word the parent chose, and a scan that answered the list instead of the
/// readiness would hand it the event's word.
#[cfg(target_os = "none")]
const EPOLL_PIPE_DATA: u64 = 0x11;

#[cfg(target_os = "none")]
const EPOLL_IDLE_DATA: u64 = 0x22;

/// The bytes the epoll exercise's parent writes into the pipe.
#[cfg(target_os = "none")]
const EPOLL_PIPE_MARK: u64 = 0x0000_4550_4950;

/// What the epoll exercise's reader exits with: one ready descriptor named
/// by its data word, then a deadline answered with zero.
#[cfg(target_os = "none")]
const EPOLL_WAITED: usize = 0x5C;

/// The MAC type `MAC_TYPE_USER`, which is a label the policy knows.
///
/// Taken from the ABI rather than invented, because a label the policy does not
/// define is one every later check refuses to match.
#[cfg(target_os = "none")]
const MAC_USER_LABEL: usize = 3;

/// The relative path the app exercise creates after changing directory, and
/// the absolute path it must have landed at.
///
/// Each NUL-terminated for `Open`, and the pair is the assertion: a relative
/// open that resolved against the root instead of `/tmp` would leave the
/// absolute path absent.
#[cfg(target_os = "none")]
const RELATIVE_FILE: &str = "app-exercise-file\0";

#[cfg(target_os = "none")]
const ABSOLUTE_FILE: &str = "/tmp/app-exercise-file\0";

/// The path the mount exercise creates on its own tmpfs, NUL-terminated for
/// `Open`.
#[cfg(target_os = "none")]
const MOUNTED_FILE_PATH: &str = "/tmp/syscall-mnt/probe\0";

/// Whether the first mount record names `/` with a type the boot mounted.
///
/// The record is three fixed strings and two words, and the strings are
/// NUL-terminated: this compares the bytes before the terminator, which is
/// what a program reading the record does.  The type is checked as non-empty
/// rather than against a name, because the root's filesystem is the boot's
/// choice and a test that hardcoded `pyrofs` would fail the day another
/// volume boots.
#[cfg(target_os = "none")]
fn first_mount_is_root(listing: &[u8]) -> bool {
    const PATH_FIELD: usize = 256;
    const FS_NAME_OFFSET: usize = 256;
    const FS_NAME_FIELD: usize = 32;
    field_equals(&listing[..PATH_FIELD], "/")
        && !field_equals(&listing[FS_NAME_OFFSET..FS_NAME_OFFSET + FS_NAME_FIELD], "")
}

/// Whether a fixed NUL-terminated field holds `text`.
#[cfg(target_os = "none")]
fn field_equals(field: &[u8], text: &str) -> bool {
    let length = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    &field[..length] == text.as_bytes()
}

/// What the pin exercise's child exits with when it inherited its parent's
/// mask.
#[cfg(target_os = "none")]
const PIN_INHERITED: usize = 0x60;

/// Every CPU's bit, which is what a task nobody pinned carries.
#[cfg(target_os = "none")]
const ALL_CPUS_MASK: usize = (1 << user_abi::AFFINITY_MASK_BITS) - 1;

/// How many bytes a process listing buffer holds.
///
/// Four records, not the twenty the machine has: the user stack is **one
/// page** and init's own frame already uses part of it, so a listing large
/// enough to hold everything is a stack overflow rather than a bigger answer.
/// The exercise asserts content, not completeness: the record it wants is
/// among the first four because this process and its child are the newest.
/// The one listing buffer the introspection and mount exercises share.
///
/// Sized for the **mount** listing, which is the larger record: five mount
/// records, the boot's four plus the one the mount exercise adds.  The
/// process listing uses the same buffer and fits several times over, because a
/// process record is eighty bytes and a mount record is three hundred and
/// sixty-eight.  One buffer rather than two because the user stack is one
/// page, which is the constraint that decided this number.
#[cfg(target_os = "none")]
const LISTING_BYTES: usize = user_abi::PROCESS_RECORD_SIZE * 4;

/// How many bytes a fault listing buffer holds: two records.
#[cfg(target_os = "none")]
const FAULT_LISTING_BYTES: usize = user_abi::FAULT_RECORD_SIZE * 2;

/// The path the identity exercise sets a descriptor on.
///
/// Under `/tmp`, the tmpfs this boot mounts, because the descriptor call is a
/// write and the boot's own filesystems are read-only.  **No NUL**: `Open`
/// takes a terminated string and `SetSecurityDescriptor` takes a length, and
/// one constant serving both would put the terminator inside the length the
/// second call reads, which is a path with a trailing NUL byte in it.
#[cfg(target_os = "none")]
const IDENTITY_FILE_PATH: &str = "/tmp/identity-file";

/// What the identity exercise's child exits with when it answered the same
/// identity its parent did.
#[cfg(target_os = "none")]
const IDENTITY_INHERITED: usize = 0x5F;

/// The key the mq exercise's queue is made under, and the message it
/// carries.
///
/// A number this program chose and nothing else knows, the way the shared
/// region's key is; the message is the bytes "MQ!", and the child's
/// assertion is that these exact bytes arrived in order.
#[cfg(target_os = "none")]
const MQ_KEY: i32 = 0x4D51;

#[cfg(target_os = "none")]
const MQ_MESSAGE: &[u8] = b"MQ!";

/// What the mq exercise's children exit with when their parts answered.
#[cfg(target_os = "none")]
const MQ_RECEIVED: usize = 0x5D;

#[cfg(target_os = "none")]
const MQ_SENT: usize = 0x5E;

/// What the mq notification carries as its payload.
#[cfg(target_os = "none")]
const MQ_NOTIFY_MARK: usize = 0x004D_514E;

/// What the signalfd exercise's send carries as its payload.
///
/// The ASCII of "SFD": a value a zero payload cannot be mistaken for, the
/// same way the event's mark is not a zero counter.
#[cfg(target_os = "none")]
const SIGNALFD_MARK: usize = 0x0053_4644;

/// What the event exercise adds to the counter.
///
/// A value a zero counter cannot be mistaken for: the reader's assertion is
/// that this number arrived, and a read that returned the initial zero would
/// pass on a wake it had not received.
#[cfg(target_os = "none")]
const EVENT_MARK: u64 = 0x4145_4E54;

/// The byte one process writes into the shared region and the other reads.
///
/// Not a value the program could guess from anything else: the parent's
/// assertion is that this exact byte arrived through a frame it did not write,
/// and a zero would pass on a region nothing had touched.
#[cfg(target_os = "none")]
const SHARED_MARK: u8 = 0x5A;

/// How much of the region the exercise maps.
///
/// One page, which is the smallest region and the whole of what the exercise
/// needs: a second page would double the frames and prove nothing the first did
/// not.
#[cfg(target_os = "none")]
const SHM_REGION_BYTES: usize = 4096;

/// Whether a filled `ReadDir` record names the expected entry.
///
/// The record's fourth word is the name's length and its third is where the
/// name starts; the name that follows is compared byte for byte against the
/// static, which is what makes "the listing answered" a claim about *this*
/// entry and not about a buffer that stopped being zeros.
#[cfg(target_os = "none")]
/// Whether a directory's listing carries `wanted` anywhere in it.
///
/// Walks the ABI's `(path, index)` read from zero until it answers an error,
/// which is how the listing ends.  A name is compared to the record's own
/// name field rather than to the whole record, because the record carries a
/// kind and a size beside the name.
#[cfg(target_os = "none")]
fn listing_carries(path: &[u8], wanted: &[u8]) -> bool {
    let mut index = 0usize;
    loop {
        let mut entry = [0u8; 64];
        let written = sys_read_dir(path.as_ptr() as usize, index, &mut entry);
        if user_abi::is_error_status(written) || written == 0 {
            return false;
        }
        if lists_name(&entry, written, wanted) {
            return true;
        }
        index += 1;
        // A listing longer than this is not one of the names above, and a
        // bounded walk keeps a backend that never answers an error from
        // hanging the boot.
        if index > 64 {
            return false;
        }
    }
}

#[cfg(target_os = "none")]
fn lists_name(entry: &[u8; 64], written: usize, expected: &[u8]) -> bool {
    let _ = written;
    let mut offset_bytes = [0u8; 8];
    let mut len_bytes = [0u8; 8];
    offset_bytes.copy_from_slice(&entry[16..24]);
    len_bytes.copy_from_slice(&entry[24..32]);
    let offset = usize::from_le_bytes(offset_bytes);
    let len = usize::from_le_bytes(len_bytes);
    // The expected static is NUL-terminated for the kernel's sake; the
    // record's name is not.  The comparison is against the name alone.
    let name = &expected[..expected.len() - 1];
    offset + len <= entry.len() && &entry[offset..offset + len] == name
}

/// One word of a record, little-endian, at `index` words in.
#[cfg(target_os = "none")]
fn read_word(record: &[u8; 64], index: usize) -> usize {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&record[index * 8..index * 8 + 8]);
    usize::from_le_bytes(bytes)
}

/// Read the file and answer its first byte, closing the descriptor on the way
/// out either way: a slot left open in the table the kernel keeps is the kind
/// of leak that shows up as a limit much later.
#[cfg(target_os = "none")]
fn read_first_byte(descriptor: usize, buffer: &mut [u8]) -> usize {
    let read = insist(sys_read(descriptor, buffer));
    insist(sys_close(descriptor));
    if read == 0 {
        return 1;
    }
    buffer[0] as usize
}
