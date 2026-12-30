//! libs/shell-core/src/sys.rs
//!
//! The machine a command runs on, as the command sees it.
//!
//! ## Why a trait
//!
//! A command in this crate is worth testing without a boot: `echo`, `test`
//! and the text filters are bytes in and bytes out, and the filesystem
//! commands are one in-memory directory.  The ring-3 binary supplies `user_abi`
//! behind this trait and a host test supplies a fake; the command table names
//! neither.  The trait's vocabulary is semantic (`open_read`, `read_dir`,
//! `system_info`) rather than a syscall table, so no ABI number or record
//! offset leaks into the crate that layer 0 keeps free of user_abi.
//!
//! ## Why `write` takes the output
//!
//! The shell's output is not a global: a redirection is a descriptor, a pipe
//! is one end of a pipe, and the console is neither.  Passing the target with
//! the bytes lets a host fake record what a redirected command wrote where the
//! terminal's copy was not.

/// Where a command's bytes go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    /// The terminal, as the kernel's `WriteConsole` reaches it.
    Console,
    /// A descriptor a redirection or a pipe opened.
    Descriptor(usize),
}

/// What kind of thing a path names, in the vocabulary the ABI's stat record
/// uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Directory,
    File,
    Device,
    Symlink,
    Other,
}

/// A path's stat record as the shell reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub kind: FileKind,
    pub size: usize,
}

/// A path's owner and mode, as the shell reads them.
///
/// This stays separate from [`Stat`] on purpose: the public stat record keeps
/// its two words, and ownership travels in its own record.  A command that
/// only needs a kind or a size pays for one syscall; one that prints `ls -l`
/// style columns asks for this as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permission {
    pub owner_uid: u32,
    pub owner_gid: u32,
    pub mode: u16,
}

/// A path's three epoch-second times, as the shell reads them.
///
/// A third sibling of [`Stat`]: the stat record stays two words, and times
/// travel in their own.  A zero field means the backend stored no such time,
/// which is not a date in 1970.  A command that only lists names pays for no
/// extra syscall; one that prints modification time asks for this.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timestamp {
    pub created: u64,
    pub modified: u64,
    pub accessed: u64,
}

/// One answer from a directory walk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadDir {
    /// A name was copied into the caller's buffer; `len` says how many bytes.
    Entry { kind: FileKind, len: usize },
    /// The listing ended.
    End,
    /// There is no such directory (the namespace's `NotFound`).
    NotFound,
    /// The walk failed for another reason.
    Error,
}

/// Why a `stat` call failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatError {
    /// The path does not exist.
    NotFound,
    /// Access to the path or an ancestor directory was denied.
    PermissionDenied,
    /// Any other error from the underlying system.
    Other,
}

/// A call that failed for a reason the caller cannot act on differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SysError;

/// A process's state as `ps` prints it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProcessState {
    Runnable,
    Sleeping,
    Blocked,
    Waiting,
    Finished,
    #[default]
    Unknown,
}

/// One process record, already decoded from the ABI's eighty-byte layout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: usize,
    pub parent: usize,
    pub state: ProcessState,
    pub status: usize,
}

/// Every call a command may make, and every byte it may print.
pub trait Sys {
    /// Write `bytes` to the target: the console, or one descriptor.
    fn write(&self, output: Output, bytes: &[u8]);

    /// Read up to `buffer.len()` bytes from `descriptor`.
    fn read(&self, descriptor: usize, buffer: &mut [u8]) -> Result<usize, SysError>;

    /// Write `bytes` to `descriptor`, answering how many were taken.
    fn write_descriptor(&self, descriptor: usize, bytes: &[u8]) -> Result<usize, SysError>;

    /// Open `path` for reading.
    fn open_read(&self, path: &[u8]) -> Option<usize>;

    /// Open `path` for writing; `append` seeks to the end rather than
    /// truncating.
    fn open_write(&self, path: &[u8], append: bool) -> Option<usize>;

    /// Close `descriptor`.
    fn close(&self, descriptor: usize);

    /// Make a directory at `path`.
    fn create_dir(&self, path: &[u8]) -> bool;

    /// Remove the file at `path`.
    fn remove_path(&self, path: &[u8]) -> bool;

    /// Rename `from` to `to`.
    fn rename(&self, from: &[u8], to: &[u8]) -> bool;

    /// A path's kind and size, or `None` when it is not there.
    fn stat(&self, path: &[u8]) -> Option<Stat>;

    /// A path's kind and size, preserving why a failure occurred.
    fn stat_result(&self, path: &[u8]) -> Result<Stat, StatError> {
        self.stat(path).ok_or(StatError::NotFound)
    }

    /// A path's owner and mode, or `None` when it is not there.
    fn permission_metadata(&self, path: &[u8]) -> Option<Permission>;

    /// A path's creation, modification and access times.
    fn file_timestamps(&self, path: &[u8]) -> Option<Timestamp>;

    /// Entry `index` of the directory at `path`, the name copied into `name`.
    fn read_dir(&self, path: &[u8], index: usize, name: &mut [u8]) -> ReadDir;

    /// The current directory's bytes, into `buffer`.
    fn current_dir(&self, buffer: &mut [u8]) -> Option<usize>;

    /// Make `path` the current directory.
    fn set_current_dir(&self, path: &str) -> bool;

    /// How many environment records this process was started with.
    fn env_count(&self) -> usize;

    /// Environment record `index`, into `buffer`.
    fn env_value(&self, index: usize, buffer: &mut [u8]) -> Result<usize, SysError>;

    /// Mount a filesystem of `kind` at `target`.
    fn mount(&self, target: &str, kind: &str) -> bool;

    /// Unmount `target`.
    fn umount(&self, target: &str) -> bool;

    /// Fill `out` with the process table, answering how many fit.
    fn process_table(&self, out: &mut [ProcessInfo]) -> Result<usize, SysError>;

    /// Send `pid` a termination signal.
    fn terminate(&self, pid: usize) -> bool;

    /// The kernel log ring's size in bytes.
    fn kernel_log_size(&self) -> Option<usize>;

    /// Read the kernel log at `offset` into `buffer`.
    fn kernel_log(&self, offset: usize, buffer: &mut [u8]) -> Result<usize, SysError>;

    /// The scheduler's eight system counters.
    fn system_info(&self) -> Option<[usize; 8]>;

    /// The monotonic clock's seconds.
    fn monotonic_seconds(&self) -> Option<usize>;

    /// The build's version string.
    fn version(&self) -> &'static [u8];

    /// The machine this build targets, as `uname` prints it.
    fn machine_name(&self) -> &'static [u8];

    /// One byte from the serial terminal, or `None` when nothing arrived.
    fn read_serial(&self) -> Option<u8>;

    /// Wait for `micros` microseconds.
    fn sleep_micros(&self, micros: usize) -> bool;

    /// Make a pipe, answering `(read end, write end)`.
    fn pipe(&self) -> Option<(usize, usize)>;

    /// End the program with `code`.
    fn exit(&self, code: usize) -> !;
}
