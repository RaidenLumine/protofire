//! libs/shell-core/src/tests.rs
//!
//! The host tests for the command table and the evaluator.
//!
//! ## What is driven
//!
//! A [`FakeSys`] holds an in-memory filesystem, descriptors, a console
//! capture and the system counters.  Every test runs real lines through
//! [`crate::eval::run_line`] against it, so the tokenizer, expansion, glob,
//! control flow, redirections, pipes and command handlers are exercised
//! without a machine.  The bytes asserted are the bytes the console target
//! would have received.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::string::String;
use std::vec;
use std::vec::Vec;

use crate::context::Context;
use crate::history::History;
use crate::sys::FileKind;
use crate::sys::Output;
use crate::sys::Permission;
use crate::sys::ProcessInfo;
use crate::sys::ProcessState;
use crate::sys::ReadDir;
use crate::sys::Stat;
use crate::sys::StatError;
use crate::sys::Sys;
use crate::sys::SysError;
use crate::sys::Timestamp;

enum Descriptor {
    ReadFile { data: Vec<u8>, at: usize },
    WriteFile { path: Vec<u8> },
    PipeRead { id: usize },
    PipeWrite { id: usize },
}

/// An in-memory `Sys` for host tests.
struct FakeSys {
    files: RefCell<BTreeMap<Vec<u8>, Vec<u8>>>,
    dirs: RefCell<BTreeSet<Vec<u8>>>,
    denied: RefCell<BTreeSet<Vec<u8>>>,
    permissions: RefCell<BTreeMap<Vec<u8>, Permission>>,
    timestamps: RefCell<BTreeMap<Vec<u8>, Timestamp>>,
    cwd: RefCell<Vec<u8>>,
    descriptors: RefCell<BTreeMap<usize, Descriptor>>,
    next_descriptor: RefCell<usize>,
    pipes: RefCell<BTreeMap<usize, Vec<u8>>>,
    next_pipe: RefCell<usize>,
    console: RefCell<Vec<u8>>,
    env: RefCell<Vec<Vec<u8>>>,
    serial: RefCell<Vec<u8>>,
    log: RefCell<Vec<u8>>,
    signals: RefCell<Vec<usize>>,
    mounted: RefCell<Vec<Vec<u8>>>,
}

impl FakeSys {
    fn new() -> Self {
        let mut dirs = BTreeSet::new();
        dirs.insert(b"/".to_vec());
        dirs.insert(b"/tmp".to_vec());
        dirs.insert(b"/proc".to_vec());
        let mut files = BTreeMap::new();
        files.insert(b"/proc/mounts".to_vec(), b"rootfs / rootfs\n".to_vec());
        let env = vec![b"PATH=/bin".to_vec(), b"HOME=/root".to_vec()];
        Self {
            files: RefCell::new(files),
            dirs: RefCell::new(dirs),
            denied: RefCell::new(BTreeSet::new()),
            permissions: RefCell::new(BTreeMap::new()),
            timestamps: RefCell::new(BTreeMap::new()),
            cwd: RefCell::new(b"/".to_vec()),
            descriptors: RefCell::new(BTreeMap::new()),
            next_descriptor: RefCell::new(3),
            pipes: RefCell::new(BTreeMap::new()),
            next_pipe: RefCell::new(0),
            console: RefCell::new(Vec::new()),
            env: RefCell::new(env),
            serial: RefCell::new(Vec::new()),
            log: RefCell::new(b"boot line\n".to_vec()),
            signals: RefCell::new(Vec::new()),
            mounted: RefCell::new(vec![b"/".to_vec()]),
        }
    }

    fn add_dir(&self, path: &[u8]) {
        self.dirs.borrow_mut().insert(self.resolve(path));
    }

    fn add_file(&self, path: &[u8], content: &[u8]) {
        let resolved = self.resolve(path);
        self.files.borrow_mut().insert(resolved, content.to_vec());
    }

    fn deny_stat(&self, path: &[u8]) {
        self.denied.borrow_mut().insert(self.resolve(path));
    }

    /// Override the ownership and mode a path reports.
    fn set_permission(&self, path: &[u8], permission: Permission) {
        self.permissions
            .borrow_mut()
            .insert(self.resolve(path), permission);
    }

    /// Set the three times a path reports.
    fn set_timestamps(&self, path: &[u8], timestamp: Timestamp) {
        self.timestamps
            .borrow_mut()
            .insert(self.resolve(path), timestamp);
    }

    fn take_output(&self) -> String {
        let bytes = core::mem::take(&mut *self.console.borrow_mut());
        String::from_utf8(bytes).expect("utf8 output")
    }

    fn file(&self, path: &[u8]) -> Option<String> {
        let resolved = self.resolve(path);
        self.files
            .borrow()
            .get(&resolved)
            .map(|bytes| String::from_utf8(bytes.clone()).expect("utf8 file"))
    }

    fn resolve(&self, path: &[u8]) -> Vec<u8> {
        let mut parts: Vec<Vec<u8>> = Vec::new();
        if !path.starts_with(b"/") {
            let cwd = self.cwd.borrow();
            for segment in cwd.split(|byte| *byte == b'/') {
                if !segment.is_empty() {
                    parts.push(segment.to_vec());
                }
            }
        }
        for segment in path.split(|byte| *byte == b'/') {
            match segment {
                b"" | b"." => {}
                b".." => {
                    parts.pop();
                }
                name => parts.push(name.to_vec()),
            }
        }
        let mut out = Vec::new();
        for part in parts {
            out.push(b'/');
            out.extend_from_slice(&part);
        }
        if out.is_empty() {
            out.push(b'/');
        }
        out
    }

    fn parent_of(path: &[u8]) -> Vec<u8> {
        match path.iter().rposition(|byte| *byte == b'/') {
            Some(0) | None => b"/".to_vec(),
            Some(at) => path[..at].to_vec(),
        }
    }
}

impl Sys for FakeSys {
    fn write(&self, output: Output, bytes: &[u8]) {
        match output {
            Output::Console => self.console.borrow_mut().extend_from_slice(bytes),
            Output::Descriptor(descriptor) => {
                let _ = self.write_descriptor(descriptor, bytes);
            }
        }
    }

    fn read(&self, descriptor: usize, buffer: &mut [u8]) -> Result<usize, SysError> {
        let mut descriptors = self.descriptors.borrow_mut();
        let Some(open) = descriptors.get_mut(&descriptor) else {
            return Err(SysError);
        };
        match open {
            Descriptor::ReadFile { data, at } => {
                let take = (data.len() - *at).min(buffer.len());
                buffer[..take].copy_from_slice(&data[*at..*at + take]);
                *at += take;
                Ok(take)
            }
            Descriptor::PipeRead { id } => {
                let mut pipes = self.pipes.borrow_mut();
                let Some(pipe) = pipes.get_mut(id) else {
                    return Err(SysError);
                };
                let take = pipe.len().min(buffer.len());
                let taken: Vec<u8> = pipe.drain(..take).collect();
                buffer[..take].copy_from_slice(&taken);
                Ok(take)
            }
            _ => Err(SysError),
        }
    }

    fn write_descriptor(&self, descriptor: usize, bytes: &[u8]) -> Result<usize, SysError> {
        let descriptors = self.descriptors.borrow();
        let Some(open) = descriptors.get(&descriptor) else {
            return Err(SysError);
        };
        match open {
            Descriptor::PipeWrite { id } => {
                let mut pipes = self.pipes.borrow_mut();
                let Some(pipe) = pipes.get_mut(id) else {
                    return Err(SysError);
                };
                pipe.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            Descriptor::WriteFile { path } => {
                let mut files = self.files.borrow_mut();
                let file = files.entry(path.clone()).or_default();
                file.extend_from_slice(bytes);
                Ok(bytes.len())
            }
            _ => Err(SysError),
        }
    }

    fn open_read(&self, path: &[u8]) -> Option<usize> {
        let resolved = self.resolve(path);
        let data = self.files.borrow().get(&resolved)?.clone();
        let mut next = self.next_descriptor.borrow_mut();
        let descriptor = *next;
        *next += 1;
        self.descriptors
            .borrow_mut()
            .insert(descriptor, Descriptor::ReadFile { data, at: 0 });
        Some(descriptor)
    }

    fn open_write(&self, path: &[u8], append: bool) -> Option<usize> {
        let resolved = self.resolve(path);
        if resolved == b"/" || !self.dirs.borrow().contains(&Self::parent_of(&resolved)) {
            return None;
        }
        if !append {
            self.files.borrow_mut().insert(resolved.clone(), Vec::new());
        } else {
            self.files.borrow_mut().entry(resolved.clone()).or_default();
        }
        let mut next = self.next_descriptor.borrow_mut();
        let descriptor = *next;
        *next += 1;
        self.descriptors
            .borrow_mut()
            .insert(descriptor, Descriptor::WriteFile { path: resolved });
        Some(descriptor)
    }

    fn close(&self, descriptor: usize) {
        self.descriptors.borrow_mut().remove(&descriptor);
    }

    fn create_dir(&self, path: &[u8]) -> bool {
        let resolved = self.resolve(path);
        if self.dirs.borrow().contains(&resolved) {
            return false;
        }
        if !self.dirs.borrow().contains(&Self::parent_of(&resolved)) {
            return false;
        }
        self.dirs.borrow_mut().insert(resolved);
        true
    }

    fn remove_path(&self, path: &[u8]) -> bool {
        let resolved = self.resolve(path);
        self.files.borrow_mut().remove(&resolved).is_some()
    }

    fn rename(&self, from: &[u8], to: &[u8]) -> bool {
        let from = self.resolve(from);
        let to = self.resolve(to);
        let Some(content) = self.files.borrow_mut().remove(&from) else {
            return false;
        };
        if !self.dirs.borrow().contains(&Self::parent_of(&to)) {
            self.files.borrow_mut().insert(from, content);
            return false;
        }
        self.files.borrow_mut().insert(to, content);
        true
    }

    fn stat(&self, path: &[u8]) -> Option<Stat> {
        self.stat_result(path).ok()
    }

    fn stat_result(&self, path: &[u8]) -> Result<Stat, StatError> {
        let resolved = self.resolve(path);
        if self.denied.borrow().contains(&resolved) {
            return Err(StatError::PermissionDenied);
        }
        if self.dirs.borrow().contains(&resolved) {
            return Ok(Stat {
                kind: FileKind::Directory,
                size: 0,
            });
        }
        self.files
            .borrow()
            .get(&resolved)
            .map(|bytes| Stat {
                kind: FileKind::File,
                size: bytes.len(),
            })
            .ok_or(StatError::NotFound)
    }

    fn permission_metadata(&self, path: &[u8]) -> Option<Permission> {
        let resolved = self.resolve(path);
        if let Some(permission) = self.permissions.borrow().get(&resolved) {
            return Some(*permission);
        }
        if self.dirs.borrow().contains(&resolved) {
            return Some(Permission {
                owner_uid: 0,
                owner_gid: 0,
                mode: 0o755,
            });
        }
        self.files
            .borrow()
            .contains_key(&resolved)
            .then_some(Permission {
                owner_uid: 0,
                owner_gid: 0,
                mode: 0o644,
            })
    }

    fn file_timestamps(&self, path: &[u8]) -> Option<Timestamp> {
        let resolved = self.resolve(path);
        if let Some(timestamp) = self.timestamps.borrow().get(&resolved) {
            return Some(*timestamp);
        }
        // A path that exists but was never stamped answers zero, the same way
        // a backend with no clock does; a path that does not exist answers
        // `None`.
        if self.dirs.borrow().contains(&resolved) || self.files.borrow().contains_key(&resolved) {
            return Some(Timestamp {
                created: 0,
                modified: 0,
                accessed: 0,
            });
        }
        None
    }

    fn read_dir(&self, path: &[u8], index: usize, name: &mut [u8]) -> ReadDir {
        let resolved = self.resolve(path);
        if !self.dirs.borrow().contains(&resolved) {
            return ReadDir::NotFound;
        }
        let mut names: BTreeSet<Vec<u8>> = BTreeSet::new();
        let prefix = if resolved == b"/" {
            b"/".to_vec()
        } else {
            let mut prefix = resolved.clone();
            prefix.push(b'/');
            prefix
        };
        let mut children: BTreeMap<Vec<u8>, FileKind> = BTreeMap::new();
        for dir in self.dirs.borrow().iter() {
            if dir.len() > prefix.len() && dir.starts_with(&prefix) {
                let rest = &dir[prefix.len()..];
                if !rest.contains(&b'/') {
                    children.insert(rest.to_vec(), FileKind::Directory);
                }
            }
        }
        for file in self.files.borrow().keys() {
            if file.len() > prefix.len() && file.starts_with(&prefix) {
                let rest = &file[prefix.len()..];
                if !rest.contains(&b'/') {
                    children.entry(rest.to_vec()).or_insert(FileKind::File);
                }
            }
        }
        names.extend(children.keys().cloned());
        if index >= names.len() {
            return ReadDir::End;
        }
        let entry = names.iter().nth(index).expect("in range").clone();
        if entry.len() > name.len() {
            return ReadDir::Error;
        }
        name[..entry.len()].copy_from_slice(&entry);
        let kind = children.get(&entry).copied().unwrap_or(FileKind::File);
        ReadDir::Entry {
            kind,
            len: entry.len(),
        }
    }

    fn current_dir(&self, buffer: &mut [u8]) -> Option<usize> {
        let cwd = self.cwd.borrow();
        if cwd.len() > buffer.len() {
            return None;
        }
        buffer[..cwd.len()].copy_from_slice(&cwd);
        Some(cwd.len())
    }

    fn set_current_dir(&self, path: &str) -> bool {
        let resolved = self.resolve(path.as_bytes());
        if !self.dirs.borrow().contains(&resolved) {
            return false;
        }
        *self.cwd.borrow_mut() = resolved;
        true
    }

    fn env_count(&self) -> usize {
        self.env.borrow().len()
    }

    fn env_value(&self, index: usize, buffer: &mut [u8]) -> Result<usize, SysError> {
        let env = self.env.borrow();
        let Some(record) = env.get(index) else {
            return Err(SysError);
        };
        let take = record.len().min(buffer.len());
        buffer[..take].copy_from_slice(&record[..take]);
        Ok(take)
    }

    fn mount(&self, target: &str, kind: &str) -> bool {
        if target.is_empty() || kind.is_empty() {
            return false;
        }
        self.mounted.borrow_mut().push(target.as_bytes().to_vec());
        let mut files = self.files.borrow_mut();
        let mounts = files.entry(b"/proc/mounts".to_vec()).or_default();
        mounts.extend_from_slice(target.as_bytes());
        mounts.push(b' ');
        mounts.extend_from_slice(kind.as_bytes());
        mounts.extend_from_slice(b" none\n");
        true
    }

    fn umount(&self, target: &str) -> bool {
        let mounted = self.mounted.borrow();
        mounted.iter().any(|entry| entry == target.as_bytes())
    }

    fn process_table(&self, out: &mut [ProcessInfo]) -> Result<usize, SysError> {
        let table = [
            ProcessInfo {
                pid: 1,
                parent: 0,
                state: ProcessState::Runnable,
                status: 0,
            },
            ProcessInfo {
                pid: 2,
                parent: 1,
                state: ProcessState::Finished,
                status: 0,
            },
        ];
        let take = table.len().min(out.len());
        out[..take].copy_from_slice(&table[..take]);
        Ok(take)
    }

    fn terminate(&self, pid: usize) -> bool {
        self.signals.borrow_mut().push(pid);
        true
    }

    fn kernel_log_size(&self) -> Option<usize> {
        Some(self.log.borrow().len())
    }

    fn kernel_log(&self, offset: usize, buffer: &mut [u8]) -> Result<usize, SysError> {
        let log = self.log.borrow();
        if offset >= log.len() {
            return Ok(0);
        }
        let take = (log.len() - offset).min(buffer.len());
        buffer[..take].copy_from_slice(&log[offset..offset + take]);
        Ok(take)
    }

    fn system_info(&self) -> Option<[usize; 8]> {
        Some([11, 2, 3, 4, 5, 4, 100, 50])
    }

    fn monotonic_seconds(&self) -> Option<usize> {
        Some(42)
    }

    fn version(&self) -> &'static [u8] {
        b"0.8.0-test"
    }

    fn machine_name(&self) -> &'static [u8] {
        b"x86_64"
    }

    fn read_serial(&self) -> Option<u8> {
        let mut serial = self.serial.borrow_mut();
        if serial.is_empty() {
            None
        } else {
            Some(serial.remove(0))
        }
    }

    fn sleep_micros(&self, _micros: usize) -> bool {
        true
    }

    fn pipe(&self) -> Option<(usize, usize)> {
        let id = {
            let mut next = self.next_pipe.borrow_mut();
            let id = *next;
            *next += 1;
            id
        };
        self.pipes.borrow_mut().insert(id, Vec::new());
        let mut next = self.next_descriptor.borrow_mut();
        let read_end = *next;
        *next += 1;
        let write_end = *next;
        *next += 1;
        self.descriptors
            .borrow_mut()
            .insert(read_end, Descriptor::PipeRead { id });
        self.descriptors
            .borrow_mut()
            .insert(write_end, Descriptor::PipeWrite { id });
        Some((read_end, write_end))
    }

    fn exit(&self, code: usize) -> ! {
        panic!("fake exit {code}");
    }
}

fn run_with(sys: &FakeSys, history: &mut History, line: &[u8]) -> bool {
    let mut records = crate::records::RecordBus::new();
    let mut ctx = Context {
        sys,
        history,
        input: None,
        output: Output::Console,
        records: &mut records,
    };
    crate::eval::run_line(&mut ctx, line)
}

fn run(sys: &FakeSys, line: &str) -> bool {
    let mut history = History::new();
    run_with(sys, &mut history, line.as_bytes())
}

/// `echo`, `false`, `true` and an unknown word answer the status the branch
/// operators read and print the bytes a terminal would show.
#[test]
fn echo_and_status_run_through_dispatch() {
    let sys = FakeSys::new();
    assert!(run(&sys, "echo hello world"));
    assert_eq!(sys.take_output(), "hello world\n");
    assert!(run(&sys, "echo \"a b\" c"));
    assert_eq!(sys.take_output(), "a b c\n");
    assert!(!run(&sys, "false"));
    assert!(run(&sys, "true"));
    assert!(!run(&sys, "nonexistent"));
    assert_eq!(sys.take_output(), "shell: no such command: nonexistent\n");
}

/// The filesystem commands create, copy, move, stat, list and remove through
/// the fake filesystem.
#[test]
fn filesystem_commands_round_trip() {
    let sys = FakeSys::new();
    assert!(run(&sys, "mkdir /tmp/t"));
    assert!(run(&sys, "echo hello > /tmp/t/a"));
    assert_eq!(sys.file(b"/tmp/t/a").as_deref(), Some("hello\n"));
    assert!(run(&sys, "cat /tmp/t/a"));
    assert_eq!(sys.take_output(), "hello\n");
    assert!(run(&sys, "cp /tmp/t/a /tmp/t/b"));
    assert!(run(&sys, "mv /tmp/t/b /tmp/t/c"));
    assert_eq!(sys.file(b"/tmp/t/c").as_deref(), Some("hello\n"));
    assert!(run(&sys, "ls /tmp/t"));
    assert_eq!(sys.take_output(), "a\nc\n");
    assert!(run(&sys, "stat /tmp/t/c"));
    assert_eq!(
        sys.take_output(),
        "file 6 -rw-r--r-- 0/0 /tmp/t/c\ncreated 0\nmodified 0\naccessed 0\n"
    );
    assert!(run(&sys, "rm /tmp/t/c"));
    assert!(run(&sys, "rm /tmp/t/a"));
    assert!(!run(&sys, "test -f /tmp/t/a"));
    assert!(run(&sys, "test -d /tmp/t"));
}

/// Text filters read the fixed buffer and write the same answers the machine
/// prints.
#[test]
fn text_filters_transform_a_file() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/s", b"b\nb\na\n");
    assert!(run(&sys, "sort /tmp/s"));
    assert_eq!(sys.take_output(), "a\nb\nb\n");
    assert!(run(&sys, "uniq /tmp/s"));
    assert_eq!(sys.take_output(), "b\na\n");
    assert!(run(&sys, "wc /tmp/s"));
    assert_eq!(sys.take_output(), "3 3 6 /tmp/s\n");
    assert!(run(&sys, "head -n 2 /tmp/s"));
    assert_eq!(sys.take_output(), "b\nb\n");
    assert!(run(&sys, "tail -n 1 /tmp/s"));
    assert_eq!(sys.take_output(), "a\n");
    assert!(run(&sys, "grep b /tmp/s"));
    assert_eq!(sys.take_output(), "b\nb\n");
    assert!(run(&sys, "hexdump /tmp/s"));
    let hex = sys.take_output();
    assert!(hex.starts_with("0000: 62 0a 62 0a 61 0a "));
    assert!(hex.ends_with("b.b.a.\n"));
}

/// Text filters read the line's input, whether it came from `<` or a `|`.
///
/// Only `cat` read `ctx.input` before this; `grep X f | wc` named no path for
/// `wc`, so it answered a need for a file instead of counting the pipe.
#[test]
fn text_filters_read_the_line_input() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/s", b"b\nb\na\n");

    assert!(run(&sys, "wc < /tmp/s"));
    assert_eq!(sys.take_output(), "3 3 6\n");
    assert!(run(&sys, "cat /tmp/s | wc"));
    assert_eq!(sys.take_output(), "3 3 6\n");

    assert!(run(&sys, "cat /tmp/s | grep b"));
    assert_eq!(sys.take_output(), "b\nb\n");
    assert!(run(&sys, "sort < /tmp/s"));
    assert_eq!(sys.take_output(), "a\nb\nb\n");
    assert!(run(&sys, "cat /tmp/s | uniq"));
    assert_eq!(sys.take_output(), "b\na\n");
    assert!(run(&sys, "head -n 1 < /tmp/s"));
    assert_eq!(sys.take_output(), "b\n");
    assert!(run(&sys, "cat /tmp/s | tail -n 1"));
    assert_eq!(sys.take_output(), "a\n");

    // No path and no input is a need, not an empty answer.
    assert!(!run(&sys, "wc"));
    assert_eq!(sys.take_output(), "shell: wc needs a file or an input\n");
    assert!(!run(&sys, "grep b"));
    assert_eq!(sys.take_output(), "shell: grep needs a file or an input\n");
}

/// grep's flags fold case, invert, number and count, and combine in one run.
#[test]
fn grep_flags_filter_and_report() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/s", b"Banana\nbanana\napple\n");

    assert!(run(&sys, "grep -i banana /tmp/s"));
    assert_eq!(sys.take_output(), "Banana\nbanana\n");
    assert!(run(&sys, "grep -v banana /tmp/s"));
    assert_eq!(sys.take_output(), "Banana\napple\n");
    assert!(run(&sys, "grep -n banana /tmp/s"));
    assert_eq!(sys.take_output(), "2:banana\n");
    assert!(run(&sys, "grep -c banana /tmp/s"));
    assert_eq!(sys.take_output(), "1\n");
    assert!(run(&sys, "grep -iv apple /tmp/s"));
    assert_eq!(sys.take_output(), "Banana\nbanana\n");

    assert!(run(&sys, "grep -i -n APPLE /tmp/s"));
    assert_eq!(sys.take_output(), "3:apple\n");

    assert!(!run(&sys, "grep -z x /tmp/s"));
    assert_eq!(sys.take_output(), "shell: grep: unknown option: -z\n");
    assert!(run(&sys, "grep -- -i /tmp/s"));
    assert_eq!(sys.take_output(), "");
}

/// wc selects its columns with -l/-w/-c, in a fixed order even when combined.
#[test]
fn wc_flags_select_columns() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/s", b"b\nb\na\n");

    assert!(run(&sys, "wc -l /tmp/s"));
    assert_eq!(sys.take_output(), "3 /tmp/s\n");
    assert!(run(&sys, "wc -w /tmp/s"));
    assert_eq!(sys.take_output(), "3 /tmp/s\n");
    assert!(run(&sys, "wc -c /tmp/s"));
    assert_eq!(sys.take_output(), "6 /tmp/s\n");
    assert!(run(&sys, "wc -lw /tmp/s"));
    assert_eq!(sys.take_output(), "3 3 /tmp/s\n");
    assert!(run(&sys, "wc -cl /tmp/s"));
    assert_eq!(sys.take_output(), "3 6 /tmp/s\n");

    assert!(run(&sys, "cat /tmp/s | wc -l"));
    assert_eq!(sys.take_output(), "3\n");
    assert!(!run(&sys, "wc -q /tmp/s"));
    assert_eq!(sys.take_output(), "shell: wc: unknown option: -q\n");
}

/// sort reverses or drops adjacent duplicates after sorting; uniq -c counts
/// each run of equal adjacent lines.
#[test]
fn sort_and_uniq_flags() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/s", b"b\na\nb\n");

    assert!(run(&sys, "sort /tmp/s"));
    assert_eq!(sys.take_output(), "a\nb\nb\n");
    assert!(run(&sys, "sort -r /tmp/s"));
    assert_eq!(sys.take_output(), "b\nb\na\n");
    assert!(run(&sys, "sort -u /tmp/s"));
    assert_eq!(sys.take_output(), "a\nb\n");
    assert!(run(&sys, "sort -ru /tmp/s"));
    assert_eq!(sys.take_output(), "b\na\n");

    sys.add_file(b"/tmp/r", b"a\na\nb\na\n");
    assert!(run(&sys, "uniq -c /tmp/r"));
    assert_eq!(sys.take_output(), "2 a\n1 b\n1 a\n");
    assert!(run(&sys, "uniq /tmp/r"));
    assert_eq!(sys.take_output(), "a\nb\na\n");

    assert!(!run(&sys, "sort -x /tmp/s"));
    assert_eq!(sys.take_output(), "shell: sort: unknown option: -x\n");
}

/// Value-taking flags count bytes for head and tail, and cap hexdump's dump.
#[test]
fn value_flags_limit_bytes() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/s", b"b\nb\na\n");

    assert!(run(&sys, "head -c 3 /tmp/s"));
    assert_eq!(sys.take_output(), "b\nb");
    assert!(run(&sys, "head -c 2 < /tmp/s"));
    assert_eq!(sys.take_output(), "b\n");
    assert!(run(&sys, "cat /tmp/s | head -c 4"));
    assert_eq!(sys.take_output(), "b\nb\n");
    assert!(run(&sys, "head -c 0 /tmp/s"));
    assert_eq!(sys.take_output(), "");
    assert!(run(&sys, "head -c 20 /tmp/s"));
    assert_eq!(sys.take_output(), "b\nb\na\n");

    assert!(run(&sys, "tail -c 3 /tmp/s"));
    assert_eq!(sys.take_output(), "\na\n");
    assert!(run(&sys, "tail -c 2 < /tmp/s"));
    assert_eq!(sys.take_output(), "a\n");
    assert!(run(&sys, "cat /tmp/s | tail -c 4"));
    assert_eq!(sys.take_output(), "b\na\n");
    assert!(run(&sys, "tail -c 0 /tmp/s"));
    assert_eq!(sys.take_output(), "");
    assert!(run(&sys, "tail -c 20 /tmp/s"));
    assert_eq!(sys.take_output(), "b\nb\na\n");

    assert!(run(&sys, "hexdump -n 3 /tmp/s"));
    let hex = sys.take_output();
    assert!(hex.starts_with("0000: 62 0a 62"));
    assert!(hex.ends_with("b.b\n"));
    assert!(!hex.contains("61 0a"));
    assert!(run(&sys, "hexdump -n 2 < /tmp/s"));
    assert!(sys.take_output().ends_with("b.\n"));
    assert!(run(&sys, "hexdump -n 0 /tmp/s"));
    assert_eq!(sys.take_output(), "");

    // A flag with no number is a need, not a file named `3`.
    assert!(!run(&sys, "head -c /tmp/s"));
    assert_eq!(sys.take_output(), "shell: head needs a number after -c\n");
    assert!(!run(&sys, "hexdump -n x /tmp/s"));
    assert_eq!(
        sys.take_output(),
        "shell: hexdump needs a number after -n\n"
    );
    assert!(!run(&sys, "tail -c 2 /tmp/s /tmp/r"));
    assert_eq!(sys.take_output(), "shell: tail accepts one file\n");
    assert!(!run(&sys, "head -c 2"));
    assert_eq!(sys.take_output(), "shell: head needs a file or an input\n");
}

/// An empty pattern matches every line and never calls `windows(0)`, which
/// panics.  A trailing newline is not itself an empty line to print.
#[test]
fn grep_empty_pattern_matches_every_line() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/s", b"b\nb\na\n");
    assert!(run(&sys, "grep \"\" /tmp/s"));
    assert_eq!(sys.take_output(), "b\nb\na\n");
    sys.add_file(b"/tmp/empty", b"");
    assert!(run(&sys, "grep \"\" /tmp/empty"));
    assert_eq!(sys.take_output(), "");
}

/// `diff` reports the lines two files disagree on and says so when equal.
#[test]
fn diff_prints_disagreements() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/a", b"one\ntwo\n");
    sys.add_file(b"/tmp/b", b"one\nthree\n");
    assert!(run(&sys, "diff /tmp/a /tmp/b"));
    assert_eq!(sys.take_output(), "  one\n< two\n> three\n");
    assert!(run(&sys, "diff /tmp/a /tmp/a"));
    assert_eq!(sys.take_output(), "  one\n  two\n(no differences)\n");
}

/// Globs expand against the directory they name and a pattern with no match
/// stays as typed.
#[test]
fn glob_expands_against_the_directory() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/g");
    sys.add_file(b"/tmp/g/a.txt", b"a");
    sys.add_file(b"/tmp/g/b.txt", b"b");
    sys.add_file(b"/tmp/g/c.bin", b"c");
    assert!(run(&sys, "echo /tmp/g/*.txt"));
    assert_eq!(sys.take_output(), "/tmp/g/a.txt /tmp/g/b.txt\n");
    assert!(run(&sys, "echo /tmp/g/?.bin"));
    assert_eq!(sys.take_output(), "/tmp/g/c.bin\n");
    assert!(run(&sys, "echo /tmp/g/*.none"));
    assert_eq!(sys.take_output(), "/tmp/g/*.none\n");
}

/// Variables, aliases and control flow run through the language state.
#[test]
fn language_control_flow_and_aliases() {
    let sys = FakeSys::new();
    assert!(run(&sys, "export x=world"));
    assert!(run(&sys, "echo $x ${x}"));
    assert_eq!(sys.take_output(), "world world\n");
    assert!(run(&sys, "alias ll=\"echo aliased\""));
    assert!(run(&sys, "ll one"));
    assert_eq!(sys.take_output(), "aliased one\n");
    assert!(run(&sys, "unalias ll"));
    assert!(!run(&sys, "ll"));
    assert_eq!(sys.take_output(), "shell: no such command: ll\n");
    assert!(run(&sys, "if true; then echo yes; else echo no; fi"));
    assert_eq!(sys.take_output(), "yes\n");
    assert!(run(
        &sys,
        "if false; then echo no; elif true; then echo elif; else echo no; fi"
    ));
    assert_eq!(sys.take_output(), "elif\n");
    assert!(run(&sys, "for i in a b; do echo $i; done"));
    assert_eq!(sys.take_output(), "a\nb\n");
    assert!(run(&sys, "false || echo recovered"));
    assert_eq!(sys.take_output(), "recovered\n");
    assert!(run(&sys, "true && echo yes"));
    assert_eq!(sys.take_output(), "yes\n");
}

/// `source` runs a file's lines in the same context and restores the
/// positional parameters afterwards.
#[test]
fn source_runs_a_file() {
    let sys = FakeSys::new();
    sys.add_file(b"/tmp/s", b"echo from-source\nexport v=5\necho $v\n");
    assert!(run(&sys, "source /tmp/s"));
    assert_eq!(sys.take_output(), "from-source\n5\n");
}

/// Redirection writes to the descriptor and a pipe carries the left
/// command's bytes into the right command.
#[test]
fn redirection_and_pipe_use_descriptors() {
    let sys = FakeSys::new();
    assert!(run(&sys, "echo redirected > /tmp/out"));
    assert_eq!(sys.take_output(), "");
    assert_eq!(sys.file(b"/tmp/out").as_deref(), Some("redirected\n"));
    assert!(run(&sys, "echo more >> /tmp/out"));
    assert_eq!(sys.file(b"/tmp/out").as_deref(), Some("redirected\nmore\n"));
    assert!(run(&sys, "cat < /tmp/out"));
    assert_eq!(sys.take_output(), "redirected\nmore\n");
    assert!(run(&sys, "echo piped | cat"));
    assert_eq!(sys.take_output(), "piped\n");
}

/// System commands print from the `Sys` counters and records.
#[test]
fn system_commands_read_the_fake_machine() {
    let sys = FakeSys::new();
    assert!(run(&sys, "pwd"));
    assert_eq!(sys.take_output(), "/\n");
    assert!(run(&sys, "cd /tmp"));
    assert!(run(&sys, "pwd"));
    assert_eq!(sys.take_output(), "/tmp\n");
    assert!(run(&sys, "env"));
    assert_eq!(sys.take_output(), "PATH=/bin\nHOME=/root\n");
    assert!(run(&sys, "uname -a"));
    assert_eq!(sys.take_output(), "Protofire 0.8.0-test x86_64\n");
    assert!(run(&sys, "uptime"));
    assert_eq!(
        sys.take_output(),
        "up 42s, 4 cpus, 11 switches, 2 exited, 4 sleeping\n"
    );
    assert!(run(&sys, "sysinfo"));
    assert!(sys.take_output().starts_with("switches: 11\n"));
    assert!(run(&sys, "ps"));
    assert_eq!(
        sys.take_output(),
        "pid parent state status\n1 0 runnable 0\n2 1 finished 0\n"
    );
    assert!(run(&sys, "dmesg"));
    assert_eq!(sys.take_output(), "boot line\n");
    assert!(run(&sys, "kill 7"));
    assert_eq!(*sys.signals.borrow(), vec![7]);
    assert!(run(&sys, "mount /m tmpfs"));
    assert!(run(&sys, "umount /m"));
    assert!(run(&sys, "df"));
    assert!(
        sys.take_output()
            .starts_with("Filesystem      Type     Mounted on\n")
    );
}

/// `history` numbers the lines the shell recorded, and `read` takes one from
/// the serial line; `clear` prints a screen of newlines.
#[test]
fn history_read_and_clear() {
    let sys = FakeSys::new();
    let mut history = History::new();
    history.remember(b"echo one");
    history.remember(b"echo two");
    assert!(run_with(&sys, &mut history, b"history"));
    assert_eq!(sys.take_output(), "   1  echo one\n   2  echo two\n");
    *sys.serial.borrow_mut() = b"hello\n".to_vec();
    assert!(run_with(&sys, &mut history, b"read value"));
    assert_eq!(sys.take_output(), "hello\n");
    assert!(run_with(&sys, &mut history, b"echo $value"));
    assert_eq!(sys.take_output(), "hello\n");
    assert!(run_with(&sys, &mut history, b"clear"));
    assert_eq!(sys.take_output(), "\n".repeat(24));
}

/// `find` and `du` walk the fake directory tree, and `test` compares words.
#[test]
fn find_du_and_word_tests() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/d");
    sys.add_file(b"/tmp/d/one.txt", b"abc");
    sys.add_file(b"/tmp/d/two.bin", b"abcd");
    sys.add_dir(b"/tmp/d/sub");
    sys.add_file(b"/tmp/d/sub/three.txt", b"a");
    assert!(run(&sys, "find /tmp/d txt"));
    assert_eq!(
        sys.take_output(),
        "[file] /tmp/d/one.txt\n[file] /tmp/d/sub/three.txt\n"
    );
    assert!(run(&sys, "du /tmp/d"));
    assert_eq!(sys.take_output(), "8\t/tmp/d\n");
    assert!(run(&sys, "test one = one"));
    assert!(!run(&sys, "test one = two"));
}

/// `tree` draws one directory with ASCII elbows, a trailing slash on
/// directories, and a count of what it held.
#[test]
fn tree_draws_branches_and_counts() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/d");
    sys.add_file(b"/tmp/d/one.txt", b"abc");
    sys.add_dir(b"/tmp/d/sub");
    sys.add_file(b"/tmp/d/sub/three.txt", b"a");
    sys.add_file(b"/tmp/d/two.bin", b"abcd");
    assert!(run(&sys, "tree /tmp/d"));
    assert_eq!(
        sys.take_output(),
        "/tmp/d\n|-- [-rw-r--r-- 0/0] one.txt\n|-- [drwxr-xr-x 0/0] sub/\n|   `-- [-rw-r--r-- 0/0] three.txt\n`-- [-rw-r--r-- 0/0] two.bin\n\n1 directories, 3 files\n"
    );
}

/// A guide column is drawn for every ancestor that still had siblings, so
/// the `|` reaches down past a last child into its own subtree.
#[test]
fn tree_extends_guide_columns() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/g");
    sys.add_dir(b"/tmp/g/a");
    sys.add_dir(b"/tmp/g/a/b");
    sys.add_file(b"/tmp/g/a/b/f", b"f");
    sys.add_file(b"/tmp/g/a/c", b"c");
    assert!(run(&sys, "tree /tmp/g"));
    assert_eq!(
        sys.take_output(),
        "/tmp/g\n`-- [drwxr-xr-x 0/0] a/\n    |-- [drwxr-xr-x 0/0] b/\n    |   `-- [-rw-r--r-- 0/0] f\n    `-- [-rw-r--r-- 0/0] c\n\n2 directories, 2 files\n"
    );
}

/// Ownership and mode come from the permission record, not from the stat
/// record: `stat` and `tree` both show the override a path reports.
#[test]
fn permissions_drive_stat_and_tree_columns() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/p");
    sys.add_file(b"/tmp/p/note", b"x");
    sys.set_permission(
        b"/tmp/p",
        Permission {
            owner_uid: 1000,
            owner_gid: 1001,
            mode: 0o700,
        },
    );
    sys.set_permission(
        b"/tmp/p/note",
        Permission {
            owner_uid: 7,
            owner_gid: 8,
            mode: 0o640,
        },
    );
    sys.set_timestamps(
        b"/tmp/p/note",
        Timestamp {
            created: 1_700_000_000,
            modified: 1_700_000_100,
            accessed: 1_700_000_200,
        },
    );
    assert!(run(&sys, "stat /tmp/p"));
    assert_eq!(
        sys.take_output(),
        "directory 0 drwx------ 1000/1001 /tmp/p\ncreated 0\nmodified 0\naccessed 0\n"
    );
    assert!(run(&sys, "stat /tmp/p/note"));
    assert_eq!(
        sys.take_output(),
        "file 1 -rw-r----- 7/8 /tmp/p/note\ncreated 1700000000\nmodified 1700000100\naccessed 1700000200\n"
    );
    assert!(run(&sys, "tree /tmp/p"));
    assert_eq!(
        sys.take_output(),
        "/tmp/p\n`-- [-rw-r----- 7/8] note\n\n0 directories, 1 files\n"
    );
    assert!(run(&sys, "tree -D /tmp/p"));
    assert_eq!(
        sys.take_output(),
        "/tmp/p\n`-- [-rw-r----- 7/8] 1700000100 note\n\n0 directories, 1 files\n"
    );
}

/// `ls -l` reads the same ownership and stat records the other commands do,
/// and options are parsed before any path is listed.
#[test]
fn ls_long_shows_mode_owner_and_size() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/l");
    sys.add_file(b"/tmp/l/one.txt", b"abc");
    sys.add_dir(b"/tmp/l/sub");
    sys.set_permission(
        b"/tmp/l/one.txt",
        Permission {
            owner_uid: 12,
            owner_gid: 34,
            mode: 0o640,
        },
    );
    sys.set_timestamps(
        b"/tmp/l/one.txt",
        Timestamp {
            created: 1_700_000_000,
            modified: 1_700_000_300,
            accessed: 1_700_000_400,
        },
    );
    assert!(run(&sys, "ls -l /tmp/l"));
    assert_eq!(
        sys.take_output(),
        "-rw-r----- 12/34 3 1700000300 one.txt\ndrwxr-xr-x 0/0 0 0 sub\n"
    );
    assert!(run(&sys, "ls -al /tmp/l"));
    assert_eq!(
        sys.take_output(),
        "-rw-r----- 12/34 3 1700000300 one.txt\ndrwxr-xr-x 0/0 0 0 sub\n"
    );
    assert!(!run(&sys, "ls -z /tmp/l"));
    assert_eq!(sys.take_output(), "shell: ls: unknown option: -z\n");
}

/// `--` ends option parsing, so a path that looks like a flag stays a path.
#[test]
fn ls_double_dash_keeps_a_dashed_path() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/l");
    sys.add_dir(b"/tmp/l/-d");
    sys.add_file(b"/tmp/l/-d/inside", b"x");
    assert!(run(&sys, "cd /tmp/l"));
    sys.take_output();
    assert!(run(&sys, "ls -- -d"));
    assert_eq!(sys.take_output(), "inside\n");
}

/// `tree` defaults to the current directory and refuses a path that is not a
/// directory.
#[test]
fn tree_defaults_to_cwd_and_refuses_a_file() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/d");
    sys.add_file(b"/tmp/d/one.txt", b"abc");
    assert!(run(&sys, "cd /tmp/d"));
    sys.take_output();
    assert!(run(&sys, "tree"));
    assert_eq!(
        sys.take_output(),
        ".\n`-- [-rw-r--r-- 0/0] one.txt\n\n0 directories, 1 files\n"
    );
    assert!(!run(&sys, "tree /tmp/d/one.txt"));
    assert_eq!(
        sys.take_output(),
        "shell: not a directory: /tmp/d/one.txt\n"
    );
}

/// `tree -D` prints modification time as epoch seconds, and an unknown flag
/// fails the line.
#[test]
fn tree_d_shows_mtime_and_refuses_unknown_flags() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/c");
    sys.add_file(b"/tmp/c/f", b"x");
    sys.set_timestamps(
        b"/tmp/c/f",
        Timestamp {
            created: 1_600_000_000,
            modified: 1_600_000_500,
            accessed: 1_600_000_900,
        },
    );
    assert!(run(&sys, "tree -D /tmp/c"));
    assert_eq!(
        sys.take_output(),
        "/tmp/c\n`-- [-rw-r--r-- 0/0] 1600000500 f\n\n0 directories, 1 files\n"
    );
    assert!(!run(&sys, "tree -L 2 /tmp/c"));
    assert_eq!(sys.take_output(), "shell: tree: unknown option: -L\n");
}

/// `help` prints the command table and keywords, and the table's names are
/// unique.
#[test]
fn help_prints_the_table() {
    let sys = FakeSys::new();
    assert!(run(&sys, "help"));
    let out = sys.take_output();
    assert!(out.contains("help                this list\n"));
    assert!(out.contains("if <command>; then ...; fi"));
    let mut names = Vec::new();
    for command in crate::commands::COMMANDS {
        assert!(!names.contains(&command.name()));
        names.push(command.name());
        assert!(!command.summary.is_empty());
    }
}

/// `ls --records` carries a record set through the pipe's structured channel,
/// and the record operators filter, project, sort, count and format it.
#[test]
fn structured_pipeline_filters_projects_sorts_and_formats() {
    use crate::records::Cell;

    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/data");
    sys.add_file(b"/tmp/data/a.txt", b"1234567890");
    sys.add_file(b"/tmp/data/b.txt", b"12345");
    sys.add_dir(b"/tmp/data/sub");

    // Standalone, the flag renders a table so it reads the same at a terminal.
    assert!(run(&sys, "ls --records /tmp/data"));
    let out = sys.take_output();
    assert!(
        out.starts_with("name "),
        "standalone renders a table: {out}"
    );
    assert!(out.contains("a.txt"));

    assert!(run(&sys, "ls --records /tmp/data | where size gt 6"));
    let out = sys.take_output();
    assert!(out.starts_with("name "), "header row present: {out}");
    assert!(out.contains("a.txt"), "entry above the threshold kept");
    assert!(!out.contains("b.txt"), "entry below the threshold dropped");
    assert!(!out.contains("sub"), "zero-byte directory is dropped");

    assert!(run(&sys, "ls --records /tmp/data | select name,size"));
    let out = sys.take_output();
    assert!(out.starts_with("name "), "projection keeps its own header");
    assert!(out.contains("a.txt"));
    assert!(!out.contains("kind"), "unselected column is gone");

    assert!(run(&sys, "ls --records /tmp/data | sort -r size"));
    let out = sys.take_output();
    let big = out.find("a.txt").expect("a.txt present");
    let small = out.find("b.txt").expect("b.txt present");
    assert!(
        big < small,
        "reverse sort puts the larger size first:\n{out}"
    );

    assert!(run(&sys, "ls --records /tmp/data | count"));
    assert_eq!(sys.take_output(), "count\n3\n");

    assert!(run(&sys, "ls --records /tmp/data | format csv"));
    let out = sys.take_output();
    assert!(out.starts_with("name,kind,size\n"));
    assert!(out.contains("a.txt,file,10\n"));

    // The record values really are typed: the size of the selected row is a
    // number, not the text the table printed.
    let mut set = crate::records::RecordSet::new(&crate::records::ENTRY_SCHEMA);
    set.push_row(&[Cell::Text(b"a.txt"), Cell::Text(b"file"), Cell::Uint(10)])
        .unwrap();
    assert_eq!(
        crate::records::where_filter(&set, "size", crate::records::CompareOp::Gt, b"9")
            .unwrap()
            .len(),
        1
    );
}

/// A record operator refuses text input instead of inventing columns.
#[test]
fn structured_operators_refuse_text_input() {
    let sys = FakeSys::new();
    assert!(!run(&sys, "where size gt 6"));
    assert_eq!(sys.take_output(), "shell: where needs structured input\n");
    assert!(!run(&sys, "count"));
    assert_eq!(sys.take_output(), "shell: count needs structured input\n");
}

/// A chain carries records from stage to stage without rendering a table
/// between the operators, and the last stage renders once.
#[test]
fn a_structured_chain_carries_records_through_every_stage() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/data");
    sys.add_file(b"/tmp/data/a.txt", b"1234567890");
    sys.add_file(b"/tmp/data/b.txt", b"12345");
    sys.add_dir(b"/tmp/data/sub");

    assert!(run(
        &sys,
        "ls --records /tmp/data | where kind eq file | sort -r name | select name"
    ));
    let out = sys.take_output();
    assert!(
        out.starts_with("name\n"),
        "only the projected column: {out}"
    );
    assert!(!out.contains("kind"), "the dropped columns never return");
    let b = out.find("b.txt").expect("b.txt present");
    let a = out.find("a.txt").expect("a.txt present");
    assert!(b < a, "reverse name sort puts b.txt first:\n{out}");

    assert!(run(
        &sys,
        "ls --records /tmp/data | where size gt 0 | count"
    ));
    assert_eq!(sys.take_output(), "count\n2\n");

    assert!(run(
        &sys,
        "ls --records /tmp/data | where size gt 6 | format json"
    ));
    let out = sys.take_output();
    assert_eq!(
        out,
        "[{\"name\":\"a.txt\",\"kind\":\"file\",\"size\":10}]\n"
    );
}

/// `ls --json` and `ls --csv` are text outputs, so a text pipe downstream
/// still works; `ls --records` ahead of a text consumer renders its table
/// rather than leaving the pipe empty.
#[test]
fn json_and_csv_are_text_outputs_and_text_consumers_still_see_bytes() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/data");
    sys.add_file(b"/tmp/data/a.txt", b"1234567890");
    sys.add_file(b"/tmp/data/b.txt", b"12345");

    assert!(run(&sys, "ls --json /tmp/data"));
    let out = sys.take_output();
    assert!(out.starts_with("[{\"name\":\""), "json array: {out}");
    assert!(out.contains("\"name\":\"a.txt\""));
    assert!(out.contains("\"size\":10"));

    assert!(run(&sys, "ls --csv /tmp/data"));
    let out = sys.take_output();
    assert!(out.starts_with("name,kind,size\n"));
    assert!(out.contains("a.txt,file,10\n"));

    assert!(run(&sys, "ls --records /tmp/data | grep a.txt"));
    let out = sys.take_output();
    assert!(out.contains("a.txt"), "the table reached grep: {out}");
    assert!(!out.contains("b.txt"), "grep filtered the bytes: {out}");
}

/// A text chain of three stages splits the bytes across two pipes.
#[test]
fn a_three_stage_byte_pipe_carries_bytes_between_stages() {
    let sys = FakeSys::new();
    assert!(run(&sys, "echo piped | cat | cat"));
    assert_eq!(sys.take_output(), "piped\n");
}

/// `stat --records` and `stat --json` expose the rows the text layout
/// prints, and the set feeds the record operators.
#[test]
fn stat_emits_a_record_row() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/r");
    sys.add_file(b"/tmp/r/note.txt", b"abc");
    sys.set_permission(
        b"/tmp/r/note.txt",
        Permission {
            owner_uid: 7,
            owner_gid: 8,
            mode: 0o640,
        },
    );
    sys.set_timestamps(
        b"/tmp/r/note.txt",
        Timestamp {
            created: 1_700_000_000,
            modified: 1_700_000_100,
            accessed: 1_700_000_200,
        },
    );
    assert!(run(&sys, "stat --json /tmp/r/note.txt"));
    let out = sys.take_output();
    assert!(out.contains("\"name\":\"/tmp/r/note.txt\""), "{out}");
    assert!(out.contains("\"kind\":\"file\""), "{out}");
    assert!(out.contains("\"size\":3"), "{out}");
    assert!(out.contains("\"mode\":416"), "0o640 is 416: {out}");
    assert!(out.contains("\"uid\":7"), "{out}");
    assert!(out.contains("\"gid\":8"), "{out}");
    assert!(out.contains("\"modified\":1700000100"), "{out}");

    assert!(run(
        &sys,
        "stat --records /tmp/r/note.txt | where size eq 3 | select name,kind"
    ));
    let out = sys.take_output();
    assert!(out.starts_with("name "), "{out}");
    assert!(out.contains("note.txt"), "{out}");
    assert!(
        !out.contains("mode"),
        "the projection drops unselected columns: {out}"
    );
}

/// `ps` and `df` emit their table rows as structured sets and still render
/// a table at a terminal.
#[test]
fn ps_and_df_emit_their_rows() {
    let sys = FakeSys::new();
    assert!(run(&sys, "ps --json"));
    let out = sys.take_output();
    assert!(
        out.starts_with("[{\"pid\":1,\"parent\":0,\"state\":\"runnable\",\"status\":0}"),
        "{out}"
    );

    assert!(run(
        &sys,
        "ps --records | where state eq finished | select pid"
    ));
    assert_eq!(sys.take_output(), "pid\n2\n");

    assert!(run(&sys, "df --json"));
    let out = sys.take_output();
    assert!(out.contains("\"device\":\"rootfs\""), "{out}");
    assert!(out.contains("\"target\":\"rootfs\""), "{out}");

    assert!(run(&sys, "ps --records"));
    assert!(sys.take_output().starts_with("pid "));
}

/// `find` and `tree` collect their walks into record sets instead of
/// printing labels and branch lines.
#[test]
fn find_and_tree_emit_records() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/w");
    sys.add_file(b"/tmp/w/one.txt", b"abc");
    sys.add_dir(b"/tmp/w/sub");
    sys.add_file(b"/tmp/w/sub/three.txt", b"a");

    assert!(run(
        &sys,
        "find --records /tmp/w txt | where kind eq file | count"
    ));
    assert_eq!(sys.take_output(), "count\n2\n");

    assert!(run(&sys, "find --json /tmp/w txt"));
    let out = sys.take_output();
    assert!(
        out.contains("\"path\":\"/tmp/w/one.txt\",\"kind\":\"file\""),
        "{out}"
    );

    assert!(run(
        &sys,
        "tree --records /tmp/w | where kind eq directory | select path"
    ));
    let out = sys.take_output();
    assert!(out.contains("/tmp/w/sub"), "{out}");
    assert!(!out.contains("one.txt"), "filtered to directories: {out}");

    assert!(run(&sys, "tree --json /tmp/w"));
    let out = sys.take_output();
    assert!(
        out.contains("\"path\":\"/tmp/w/sub/three.txt\",\"kind\":\"file\",\"depth\":1"),
        "{out}"
    );
}

#[test]
fn tree_find_and_ls_long_distinguish_permission_denied_and_not_found() {
    let sys = FakeSys::new();
    sys.add_dir(b"/tmp/p");
    sys.add_file(b"/tmp/p/secret", b"top-secret");
    sys.deny_stat(b"/tmp/p/secret");
    sys.add_dir(b"/tmp/locked");
    sys.deny_stat(b"/tmp/locked");

    assert!(!run(&sys, "tree /tmp/locked"));
    assert_eq!(sys.take_output(), "shell: permission denied: /tmp/locked\n");

    assert!(!run(&sys, "find /tmp/locked x"));
    assert_eq!(sys.take_output(), "shell: permission denied: /tmp/locked\n");

    assert!(!run(&sys, "tree /tmp/missing"));
    assert_eq!(sys.take_output(), "shell: not found: /tmp/missing\n");

    assert!(!run(&sys, "find /tmp/missing x"));
    assert_eq!(sys.take_output(), "shell: not found: /tmp/missing\n");

    assert!(!run(&sys, "ls -l /tmp/p"));
    let out = sys.take_output();
    assert!(
        out.contains("secret (permission denied)"),
        "ls -l should report permission denied explicitly: {out}"
    );
}
