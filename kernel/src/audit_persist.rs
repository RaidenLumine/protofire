//! kernel/src/audit_persist.rs
//!
//! The audit ring's second half: records reach a file on a mounted
//! filesystem.
//!
//! ## Why this lives in `kernel`
//!
//! `libs/audit` owns the record and the ring and says in its own header why
//! it does not open a file: the path and the periodic job name `fs` and the
//! scheduler, which a layer-0 crate may not do.  This module names all three,
//! which is exactly what the layer above the record is for.
//!
//! ## What is written
//!
//! The file is an append-only sequence of the same 256-byte records
//! `AuditReadLog` hands to a caller.  There is no header: a reader walks it
//! in record-sized steps.  Records are selected by `sequence` rather than
//! consumed, so a read of the log and a drain through the syscall do not
//! compete for the same bytes.
//!
//! ## What proves it
//!
//! This build emits nothing into the ring, so no boot can print the line
//! below.  The host tests write records into a mounted filesystem and read
//! the file back, which is where the mechanism is proven.

#[cfg(any(target_os = "none", test))]
use abi::Error;
#[cfg(any(target_os = "none", test))]
use audit::AuditRecord;
#[cfg(target_os = "none")]
use core::sync::atomic::AtomicU64;
#[cfg(target_os = "none")]
use core::sync::atomic::AtomicUsize;
#[cfg(target_os = "none")]
use core::sync::atomic::Ordering;
#[cfg(any(target_os = "none", test))]
use fs::MountTable;
#[cfg(any(target_os = "none", test))]
use fs::NodeKind;

/// The log's path.
#[cfg(any(target_os = "none", test))]
const LOG_PATH: &str = "/btrfs/audit.log";

/// How many program-context passes between two polls of the ring.
///
/// The write takes a filesystem lock, so it belongs where the write-back job
/// belongs: `crate::deferred::run`, not the tick.  Counting passes rather
/// than ticks keeps the period on the same clock as that job.
#[cfg(target_os = "none")]
const PERIOD_CALLS: usize = 64;

/// The highest sequence already written to the file.
#[cfg(target_os = "none")]
static LAST_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Passes since the last poll.
#[cfg(target_os = "none")]
static CALLS: AtomicUsize = AtomicUsize::new(0);

/// Whether the boot line has been printed.
#[cfg(target_os = "none")]
static ANNOUNCED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Whether the one failure line has been printed.
#[cfg(target_os = "none")]
static COMPLAINED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Poll the ring and append what is new, when a period has passed.
///
/// Called from [`crate::deferred::run`].  A missing mount, a failed create
/// and a short write are all reported once and retried later; none of them
/// is a reason to stop a boot.
#[cfg(target_os = "none")]
pub(crate) fn run() {
    if CALLS.fetch_add(1, Ordering::Relaxed) + 1 < PERIOD_CALLS {
        return;
    }
    CALLS.store(0, Ordering::Relaxed);

    let Some(table) = crate::syscall::table::mounted_table() else {
        announce_failure("no mount table");
        return;
    };
    let mut records = [AuditRecord::zeroed(); 8];
    let count = crate::process::power::audit_snapshot(&mut records);
    let last = LAST_SEQUENCE.load(Ordering::Relaxed);
    let mut fresh: alloc::vec::Vec<AuditRecord> = alloc::vec::Vec::new();
    for record in records.iter().take(count) {
        if record.sequence > last {
            fresh.push(*record);
        }
    }
    if fresh.is_empty() {
        return;
    }

    match append_records(&table, LOG_PATH, &fresh) {
        Ok(written) => {
            if let Some(last_record) = fresh.get(written.wrapping_sub(1)) {
                LAST_SEQUENCE.store(last_record.sequence, Ordering::Relaxed);
            }
            #[cfg(target_os = "none")]
            if !ANNOUNCED.swap(true, Ordering::Relaxed) {
                arch::serial::write_str("protofire: persisted ");
                arch::serial::write_u32(written as u32);
                arch::serial::write_str(" audit record(s) to ");
                arch::serial::write_str(LOG_PATH);
                arch::serial::write_str("\n");
            }
        }
        Err(error) => announce_failure(error.as_str()),
    }
}

/// Say once why persistence is not happening.
#[cfg(target_os = "none")]
fn announce_failure(reason: &str) {
    if !COMPLAINED.swap(true, Ordering::Relaxed) {
        arch::serial::write_str("protofire: audit log not written: ");
        arch::serial::write_str(reason);
        arch::serial::write_str("\n");
    }
}

/// Append records at the end of `path`, creating the file if needed.
///
/// The write is one call with all the bytes, so a short answer is a failure
/// rather than a partial record.  Nothing here truncates: an existing log is
/// a log someone already wrote.
#[cfg(any(target_os = "none", test))]
pub(crate) fn append_records(
    table: &MountTable,
    path: &str,
    records: &[AuditRecord],
) -> Result<usize, Error> {
    let (filesystem, relative) = table.resolve(path)?;
    let node = match filesystem.lookup(&relative) {
        Ok(node) => node,
        Err(Error::NotFound) => filesystem.create_file(&relative)?,
        Err(error) => return Err(error),
    };
    if node.kind() != NodeKind::File {
        return Err(Error::InvalidArgument);
    }

    let mut bytes = alloc::vec::Vec::with_capacity(records.len() * 256);
    for record in records {
        bytes.extend_from_slice(&crate::process::power::record_bytes(record));
    }
    let offset = node.size() as u64;
    let written = node.write(offset, &bytes)?;
    if written != bytes.len() {
        return Err(Error::DeviceError);
    }
    Ok(records.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::sync::Arc;
    use audit::AuditEventType;

    fn table() -> MountTable {
        let table = MountTable::new();
        let scratch = fs::TmpFsVolume::new("tmpfs", 64 * 1024);
        table
            .mount("/", "tmpfs", "memory", Arc::new(scratch))
            .expect("mount the scratch filesystem");
        let (root, _) = table.resolve("/").expect("the root filesystem");
        root.create_dir("/btrfs")
            .expect("the log's parent directory");
        table
    }

    fn sample(sequence: u64, payload: &[u8]) -> AuditRecord {
        let mut record = AuditRecord::zeroed();
        record.fill(
            sequence,
            sequence,
            sequence + 7,
            AuditEventType::ConfigChange,
            12,
            34,
            -5,
            payload,
        );
        record
    }

    fn log_bytes(table: &MountTable, path: &str) -> alloc::vec::Vec<u8> {
        let node = table.lookup(path).expect("the log file");
        let mut bytes = alloc::vec![0u8; node.size()];
        assert_eq!(node.read(0, &mut bytes).expect("read the log"), bytes.len());
        bytes
    }

    #[test]
    fn a_log_file_gets_the_exact_record_bytes() {
        let table = table();
        let record = sample(1, b"first");
        assert_eq!(append_records(&table, LOG_PATH, &[record]), Ok(1));
        let bytes = log_bytes(&table, LOG_PATH);
        assert_eq!(bytes.len(), 256);
        assert_eq!(
            bytes.as_slice(),
            crate::process::power::record_bytes(&record).as_slice()
        );
    }

    #[test]
    fn a_second_append_lands_after_the_first() {
        let table = table();
        let first = sample(1, b"first");
        let second = sample(2, b"second");
        assert_eq!(append_records(&table, LOG_PATH, &[first]), Ok(1));
        assert_eq!(append_records(&table, LOG_PATH, &[second]), Ok(1));
        let bytes = log_bytes(&table, LOG_PATH);
        assert_eq!(bytes.len(), 512);
        assert_eq!(
            &bytes[..256],
            crate::process::power::record_bytes(&first).as_slice()
        );
        assert_eq!(
            &bytes[256..],
            crate::process::power::record_bytes(&second).as_slice()
        );
    }

    #[test]
    fn a_path_with_no_parent_writes_nothing() {
        let table = table();
        let record = sample(1, b"never written");
        assert_eq!(
            append_records(&table, "/absent/audit.log", &[record]),
            Err(Error::NotFound)
        );
        assert!(table.lookup("/absent/audit.log").is_err());
        assert!(table.lookup(LOG_PATH).is_err());
    }
}
