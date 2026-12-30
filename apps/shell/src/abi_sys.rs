//! apps/shell/src/abi_sys.rs
//!
//! The ring-3 `Sys` implementation: every call a command makes, through
//! `user_abi`.
//!
//! ## Why this is the only file that names the ABI
//!
//! `shell-core` is layer 0 and names nothing of this tree.  The command table
//! and evaluator are written against the semantic `Sys` trait, and this file
//! is the translation: NUL-terminated paths, the sixteen-byte stat record, the
//! eighty-byte process records, the directory entry layout and the descriptor
//! handles all stop here.  A host test supplies a fake instead.
//!
//! The buffers for paths live on this function's stack for the duration of
//! the synchronous syscall that reads them, which is the lifetime the kernel
//! needs.

use shell_core::sys::FileKind;
use shell_core::sys::Output;
use shell_core::sys::Permission;
use shell_core::sys::ProcessInfo;
use shell_core::sys::ProcessState;
use shell_core::sys::ReadDir;
use shell_core::sys::Stat;
use shell_core::sys::StatError;
use shell_core::sys::Sys;
use shell_core::sys::SysError;
use shell_core::sys::Timestamp;

use user_abi::AT_FDCWD;
use user_abi::CLOCK_MONOTONIC;
use user_abi::OPEN_READ;
use user_abi::OPEN_WRITE_CREATE;
use user_abi::SEEK_END;
use user_abi::SYSTEM_INFO_BYTES;
use user_abi::SYSTEM_INFO_SCHEDULER;
use user_abi::TIME_RECORD_BYTES;
use user_abi::sys_close;
use user_abi::sys_create_dir_at;
use user_abi::sys_current_dir;
use user_abi::sys_env_count;
use user_abi::sys_env_value_at;
use user_abi::sys_exit;
use user_abi::sys_file_timestamps;
use user_abi::sys_get_time_of_day;
use user_abi::sys_kernel_log;
use user_abi::sys_kernel_log_size;
use user_abi::sys_list_processes;
use user_abi::sys_mount;
use user_abi::sys_open;
use user_abi::sys_permission_metadata;
use user_abi::sys_pipe;
use user_abi::sys_read;
use user_abi::sys_read_dir;
use user_abi::sys_read_serial;
use user_abi::sys_remove_path_at;
use user_abi::sys_rename_at;
use user_abi::sys_seek;
use user_abi::sys_send_signal;
use user_abi::sys_set_current_dir;
use user_abi::sys_set_length;
use user_abi::sys_sleep;
use user_abi::sys_stat;
use user_abi::sys_system_info;
use user_abi::sys_umount;
use user_abi::sys_write;
use user_abi::sys_write_console;

/// The longest path a call copies for the kernel, NUL included.
const PATH_BYTES: usize = 256;

/// The longest directory entry name the record holds.
const NAME_BYTES: usize = 64;

/// The zero-valued `Sys` the shell puts in its context.
#[derive(Clone, Copy, Default)]
pub struct AbiSys;

impl AbiSys {
    pub const fn new() -> Self {
        Self
    }
}

/// Copy `path` into `buffer` with its NUL, answering the pointer.
fn c_path(path: &[u8], buffer: &mut [u8; PATH_BYTES]) -> Option<usize> {
    if path.len() >= PATH_BYTES {
        return None;
    }
    buffer[..path.len()].copy_from_slice(path);
    buffer[path.len()] = 0;
    Some(buffer.as_ptr() as usize)
}

/// One little-endian field of a filled kernel record, read at an ABI offset.
fn field<const N: usize>(record: &[u8], offset: usize) -> Option<[u8; N]> {
    record.get(offset..offset.checked_add(N)?)?.try_into().ok()
}

/// One little-endian word of a filled kernel record.
fn word(record: &[u8], index: usize) -> usize {
    let at = index * 8;
    if at + 8 > record.len() {
        return 0;
    }
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&record[at..at + 8]);
    usize::from_le_bytes(bytes)
}

/// The semantic kind for the ABI's stat kind number.
fn kind_of(value: usize) -> FileKind {
    match value {
        1 => FileKind::Directory,
        2 => FileKind::File,
        3 => FileKind::Device,
        4 => FileKind::Symlink,
        _ => FileKind::Other,
    }
}

impl Sys for AbiSys {
    fn write(&self, output: Output, bytes: &[u8]) {
        match output {
            Output::Console => {
                let _ = sys_write_console(bytes);
            }
            Output::Descriptor(descriptor) => {
                let _ = sys_write(descriptor, bytes);
            }
        }
    }

    fn read(&self, descriptor: usize, buffer: &mut [u8]) -> Result<usize, SysError> {
        let answer = sys_read(descriptor, buffer);
        if user_abi::is_error(answer) {
            Err(SysError)
        } else {
            Ok(answer)
        }
    }

    fn write_descriptor(&self, descriptor: usize, bytes: &[u8]) -> Result<usize, SysError> {
        let answer = sys_write(descriptor, bytes);
        if user_abi::is_error(answer) {
            Err(SysError)
        } else {
            Ok(answer)
        }
    }

    fn open_read(&self, path: &[u8]) -> Option<usize> {
        let mut buffer = [0u8; PATH_BYTES];
        let name = c_path(path, &mut buffer)?;
        let descriptor = sys_open(name, OPEN_READ);
        if user_abi::is_error(descriptor) {
            None
        } else {
            Some(descriptor)
        }
    }

    fn open_write(&self, path: &[u8], append: bool) -> Option<usize> {
        let mut buffer = [0u8; PATH_BYTES];
        let name = c_path(path, &mut buffer)?;
        let descriptor = sys_open(name, OPEN_WRITE_CREATE);
        if user_abi::is_error(descriptor) {
            return None;
        }
        if append {
            // `>>` appends: the descriptor opens at zero and the position has
            // to move to the end before the first write, or the append writes
            // over the start of the file (measured: four echoes left one
            // line).
            if user_abi::is_error(sys_seek(descriptor, 0, SEEK_END)) {
                let _ = sys_close(descriptor);
                return None;
            }
        } else {
            let _ = sys_set_length(descriptor, 0);
        }
        Some(descriptor)
    }

    fn close(&self, descriptor: usize) {
        let _ = sys_close(descriptor);
    }

    fn create_dir(&self, path: &[u8]) -> bool {
        let mut buffer = [0u8; PATH_BYTES];
        let Some(name) = c_path(path, &mut buffer) else {
            return false;
        };
        !user_abi::is_error(sys_create_dir_at(AT_FDCWD, name))
    }

    fn remove_path(&self, path: &[u8]) -> bool {
        let mut buffer = [0u8; PATH_BYTES];
        let Some(name) = c_path(path, &mut buffer) else {
            return false;
        };
        !user_abi::is_error(sys_remove_path_at(AT_FDCWD, name))
    }

    fn rename(&self, from: &[u8], to: &[u8]) -> bool {
        let mut from_buffer = [0u8; PATH_BYTES];
        let mut to_buffer = [0u8; PATH_BYTES];
        let (Some(from_name), Some(to_name)) =
            (c_path(from, &mut from_buffer), c_path(to, &mut to_buffer))
        else {
            return false;
        };
        !user_abi::is_error(sys_rename_at(AT_FDCWD, from_name, AT_FDCWD, to_name))
    }

    fn stat(&self, path: &[u8]) -> Option<Stat> {
        self.stat_result(path).ok()
    }

    fn stat_result(&self, path: &[u8]) -> Result<Stat, StatError> {
        let mut buffer = [0u8; PATH_BYTES];
        let Some(name) = c_path(path, &mut buffer) else {
            return Err(StatError::Other);
        };
        let mut record = [0u8; 16];
        let answer = sys_stat(name, &mut record);
        if let Some(error) = user_abi::decode_error(answer) {
            return Err(match error {
                user_abi::Error::NotFound => StatError::NotFound,
                user_abi::Error::PermissionDenied => StatError::PermissionDenied,
                _ => StatError::Other,
            });
        }
        let (kind, size) = user_abi::stat_words(&record);
        Ok(Stat {
            kind: kind_of(kind),
            size,
        })
    }

    fn permission_metadata(&self, path: &[u8]) -> Option<Permission> {
        let mut buffer = [0u8; PATH_BYTES];
        let name = c_path(path, &mut buffer)?;
        let mut record = [0u8; user_abi::PERMISSION_METADATA_RECORD_SIZE];
        if user_abi::is_error(sys_permission_metadata(name, &mut record)) {
            return None;
        }
        Some(Permission {
            owner_uid: u32::from_le_bytes(field::<4>(
                &record,
                user_abi::PERMISSION_METADATA_RECORD_OWNER_UID_OFFSET,
            )?),
            owner_gid: u32::from_le_bytes(field::<4>(
                &record,
                user_abi::PERMISSION_METADATA_RECORD_OWNER_GID_OFFSET,
            )?),
            mode: u16::from_le_bytes(field::<2>(
                &record,
                user_abi::PERMISSION_METADATA_RECORD_MODE_OFFSET,
            )?),
        })
    }

    fn file_timestamps(&self, path: &[u8]) -> Option<Timestamp> {
        let mut buffer = [0u8; PATH_BYTES];
        let name = c_path(path, &mut buffer)?;
        let mut record = [0u8; user_abi::FILE_TIMESTAMPS_RECORD_SIZE];
        if user_abi::is_error(sys_file_timestamps(name, &mut record)) {
            return None;
        }
        let word = |offset: usize| field::<8>(&record, offset).map(u64::from_le_bytes);
        Some(Timestamp {
            created: word(user_abi::FILE_TIMESTAMPS_RECORD_CREATED_OFFSET)?,
            modified: word(user_abi::FILE_TIMESTAMPS_RECORD_MODIFIED_OFFSET)?,
            accessed: word(user_abi::FILE_TIMESTAMPS_RECORD_ACCESSED_OFFSET)?,
        })
    }

    fn read_dir(&self, path: &[u8], index: usize, name: &mut [u8]) -> ReadDir {
        let mut buffer = [0u8; PATH_BYTES];
        let Some(name_ptr) = c_path(path, &mut buffer) else {
            return ReadDir::Error;
        };
        let mut entry = [0u8; NAME_BYTES];
        let written = sys_read_dir(name_ptr, index, &mut entry);
        if user_abi::is_error(written) {
            if user_abi::decode_error(written) == Some(user_abi::Error::NotFound) {
                return ReadDir::NotFound;
            }
            return ReadDir::Error;
        }
        if written == 0 {
            return ReadDir::End;
        }
        let kind = word(&entry, 0);
        let offset = word(&entry, 2);
        let length = word(&entry, 3);
        if offset + length > written || length > name.len() {
            return ReadDir::Error;
        }
        name[..length].copy_from_slice(&entry[offset..offset + length]);
        ReadDir::Entry {
            kind: kind_of(kind),
            len: length,
        }
    }

    fn current_dir(&self, buffer: &mut [u8]) -> Option<usize> {
        let written = sys_current_dir(buffer);
        if user_abi::is_error(written) {
            None
        } else {
            Some(written)
        }
    }

    fn set_current_dir(&self, path: &str) -> bool {
        !user_abi::is_error(sys_set_current_dir(path))
    }

    fn env_count(&self) -> usize {
        let count = sys_env_count();
        if user_abi::is_error(count) { 0 } else { count }
    }

    fn env_value(&self, index: usize, buffer: &mut [u8]) -> Result<usize, SysError> {
        let written = sys_env_value_at(index, buffer);
        if user_abi::is_error(written) {
            Err(SysError)
        } else {
            Ok(written)
        }
    }

    fn mount(&self, target: &str, kind: &str) -> bool {
        !user_abi::is_error(sys_mount(target, kind))
    }

    fn umount(&self, target: &str) -> bool {
        !user_abi::is_error(sys_umount(target))
    }

    fn process_table(&self, out: &mut [ProcessInfo]) -> Result<usize, SysError> {
        let mut buffer = [0u8; 80 * 8];
        let count = sys_list_processes(&mut buffer);
        if user_abi::is_error(count) {
            return Err(SysError);
        }
        let available = count.min(buffer.len() / 80).min(out.len());
        for (index, slot) in out.iter_mut().take(available).enumerate() {
            let record = &buffer[index * 80..index * 80 + 80];
            *slot = ProcessInfo {
                pid: word(record, 0),
                parent: word(record, 1),
                state: match word(record, 2) {
                    0 => ProcessState::Runnable,
                    1 => ProcessState::Sleeping,
                    2 => ProcessState::Blocked,
                    3 => ProcessState::Waiting,
                    4 => ProcessState::Finished,
                    _ => ProcessState::Unknown,
                },
                status: word(record, 4),
            };
        }
        Ok(available)
    }

    fn terminate(&self, pid: usize) -> bool {
        // SIGTERM is 15 in the ABI's signal table; the shell names only the
        // one signal it sends.
        !user_abi::is_error(sys_send_signal(pid, 15, 0))
    }

    fn kernel_log_size(&self) -> Option<usize> {
        let size = sys_kernel_log_size();
        if user_abi::is_error(size) {
            None
        } else {
            Some(size)
        }
    }

    fn kernel_log(&self, offset: usize, buffer: &mut [u8]) -> Result<usize, SysError> {
        let read = sys_kernel_log(offset, buffer);
        if user_abi::is_error(read) {
            Err(SysError)
        } else {
            Ok(read)
        }
    }

    fn system_info(&self) -> Option<[usize; 8]> {
        let mut record = [0u8; SYSTEM_INFO_BYTES];
        if user_abi::is_error(sys_system_info(SYSTEM_INFO_SCHEDULER, &mut record)) {
            return None;
        }
        let mut words = [0usize; 8];
        for (index, slot) in words.iter_mut().enumerate() {
            *slot = word(&record, index);
        }
        Some(words)
    }

    fn monotonic_seconds(&self) -> Option<usize> {
        let mut record = [0u8; TIME_RECORD_BYTES];
        if user_abi::is_error(sys_get_time_of_day(CLOCK_MONOTONIC, &mut record)) {
            return None;
        }
        Some(user_abi::time_words(&record).0)
    }

    fn version(&self) -> &'static [u8] {
        env!("CARGO_PKG_VERSION").as_bytes()
    }

    fn machine_name(&self) -> &'static [u8] {
        match user_abi::ELF_MACHINE {
            62 => b"x86_64".as_slice(),
            183 => b"aarch64".as_slice(),
            243 => b"riscv64".as_slice(),
            _ => b"unknown".as_slice(),
        }
    }

    fn read_serial(&self) -> Option<u8> {
        let mut byte = [0u8; 1];
        let read = sys_read_serial(&mut byte);
        if user_abi::is_error(read) || read == 0 {
            None
        } else {
            Some(byte[0])
        }
    }

    fn sleep_micros(&self, micros: usize) -> bool {
        !user_abi::is_error(sys_sleep(micros))
    }

    fn pipe(&self) -> Option<(usize, usize)> {
        let both = sys_pipe();
        if user_abi::is_error(both) {
            None
        } else {
            Some((both & 0xFFFF, both >> 16))
        }
    }

    fn exit(&self, code: usize) -> ! {
        sys_exit(code)
    }
}
