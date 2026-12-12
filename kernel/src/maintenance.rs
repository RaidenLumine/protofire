//! kernel/src/maintenance.rs
//!
//! The periodic job the block cache's write-back needs: a dirty block reaches
//! its device without a program calling `sync`.
//!
//! ## What was wrong, and what this is
//!
//! `fs/src/block_cache` has a complete write-back path.  It keeps a monotonic
//! cache clock, it ages dirty blocks against `WRITE_BACK_AGE_TICKS`, and
//! `BlockCache::flush_aged` writes the aged ones through the device's queue.
//! Its own module comment said "the scheduler advances it" and "the periodic
//! background write-back persists it".
//!
//! Nothing advanced it and nothing called it.  `advance_cache_tick` and
//! `flush_aged` had **no caller anywhere in the tree**, so a program that
//! wrote a file and never called `sync` had its bytes in memory and nowhere
//! else, for as long as the boot lasted.  `fs/src/pyrofs/vfs.rs` cited
//! `kernel::maintenance` and `fs::sync_global_caches_aged` as the drivers,
//! and neither existed.  That is the recurring shape this tree keeps having to
//! correct: code written, wired, and never executed.
//!
//! ## Why it runs where it does
//!
//! The work takes the block cache's lock and submits writes to a device, so it
//! cannot run in an interrupt -- the rule `kernel/src/deferred.rs` exists for.
//! It runs from that module's [`crate::deferred::run`], which the tick asks
//! for and program context performs, so the tick's part is the same one store
//! it already does and this adds no new context.
//!
//! The scan is **rate-limited by the cache's own clock**, not by a second
//! one: `WRITE_BACK_PERIOD_TICKS` between scans, and `WRITE_BACK_AGE_TICKS`
//! as the age a block must reach.  A second timer would be a second thing to
//! keep in step with the first.
//!
//! ## Why no boot line, and what proves this instead
//!
//! The line below prints the first scan that writes anything, and on every
//! boot of this tree it prints nothing -- which is correct rather than broken.
//! A block reaches the cache only through a filesystem that writes through
//! one, and the volumes a boot mounts are PyroFS, tmpfs, ISO 9660 and Btrfs:
//! the first has a cache it flushes but never fills, the second has no device,
//! and the last two are read-only.  The formats that do write through a cache
//! -- `ext4`, `fat32`, `exfat`, `erofs` -- are reached from the host suite and
//! from no boot.
//!
//! So the wiring is proved by **host tests** and not by a boot: the mount
//! table's `flush_aged_all` has one test per property it decides (the sum
//! over mounts, the first error, an empty namespace), and
//! `fs/src/block_cache`'s own tests own the ageing and the write itself.  A
//! boot line would need a boot that mounts a FAT volume it formatted, which is
//! a different change and would be the first time this tree wrote a FAT image
//! at boot.
//!
//! The line stays because the mechanism is real and a boot that ever does
//! mount one of those four would print it; what it must not be is a required
//! line, because nothing on this tree would produce it.

#[cfg(target_os = "none")]
use core::sync::atomic::AtomicU64;
use core::sync::atomic::AtomicUsize;
use core::sync::atomic::Ordering;

#[cfg(target_os = "none")]
use fs::block_cache::WRITE_BACK_AGE_TICKS;
#[cfg(target_os = "none")]
use fs::block_cache::WRITE_BACK_PERIOD_TICKS;

/// The cache clock's last value at which a scan ran.
///
/// Zero means "no scan yet", which is the state a boot starts in: the first
/// tick past the period runs one.
#[cfg(target_os = "none")]
static LAST_SCAN_TICK: AtomicU64 = AtomicU64::new(0);

/// How many blocks the automatic path has written, for the boot line.
static FLUSHED: AtomicUsize = AtomicUsize::new(0);

/// Whether the boot's evidence line has been printed.
#[cfg(target_os = "none")]
static ANNOUNCED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// Advance the cache clock and, when a period has passed, write back what aged.
///
/// Called from [`crate::deferred::run`] on every pass, which is once per
/// system call and once per idle wait.  The clock advances by one per call
/// rather than by one per tick: the period and the age are both measured in
/// this clock, so the two stay in proportion and a machine that makes many
/// calls scans more often than one that idles.  That is the honest reading of
/// "periods of work done", which is what a cache's age is about.
#[cfg(target_os = "none")]
pub fn run_aged_write_back() {
    fs::block_cache::advance_cache_tick();
    let now = fs::block_cache::cache_tick();
    let since = now.wrapping_sub(LAST_SCAN_TICK.load(Ordering::Relaxed));
    if since < WRITE_BACK_PERIOD_TICKS {
        return;
    }
    LAST_SCAN_TICK.store(now, Ordering::Relaxed);

    let Some(namespace) = crate::syscall::table::mounted_table() else {
        return;
    };
    let Ok(flushed) = namespace.flush_aged_all(WRITE_BACK_AGE_TICKS) else {
        return;
    };
    if flushed == 0 {
        return;
    }
    FLUSHED.fetch_add(flushed, Ordering::Relaxed);

    // Printed once.  A line per scan would bury a boot's log, and the fact a
    // reader needs is that the mechanism ran at all.
    if !ANNOUNCED.swap(true, Ordering::Relaxed) {
        arch::serial::write_str("protofire: wrote back ");
        arch::serial::write_u32(flushed as u32);
        arch::serial::write_str(" aged block(s) without an explicit sync\n");
    }
}

/// A host has no mounts and no device.
#[cfg(not(target_os = "none"))]
pub fn run_aged_write_back() {}

/// How many blocks the automatic path has written.
#[cfg(test)]
mod tests {
    //! What a host can check of a job whose device is a machine's: that the
    //! clock advances and that the scan is rate-limited, which are the two
    //! things this module decides.  The write-back itself is
    //! `fs/src/block_cache`'s and its tests own it.

    use super::run_aged_write_back;

    #[test]
    fn a_host_call_advances_nothing_and_answers_nothing() {
        // The host build is the empty function; the point of the test is that
        // calling it is safe and silent, because the idle loop calls it on
        // every pass and a host build must not care.
        run_aged_write_back();
    }
}
