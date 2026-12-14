//! kernel/src/deferred.rs
//!
//! Device work the timer interrupt asks for and cannot do.
//!
//! ## Why this exists
//!
//! The tick used to call `xhci::poll`, `virtio_input::poll` and
//! `service::poll_all` directly, and a comment above `interrupts::handle` said
//! nothing in an interrupt allocates or blocks.  One of the two was wrong, and
//! it was the comment: a hotplug event reaches `enumerate_port` and
//! allocates a device context and an endpoint ring, `virtio_input` allocates a
//! boxed buffer per event, and every one of them writes a console line.  Worse
//! than the allocation, `xhci::poll` takes the controller's lock -- a
//! `spin::Mutex` that does not mask interrupts -- and the same lock is held by
//! process-context transfers that spin for up to ten million iterations.  A
//! tick landing in one of those spins for ever on a lock the interrupted code
//! cannot release.
//!
//! So the tick now **asks**, and the work runs where it is allowed to: on a
//! program stack, with the heap's lock free to be taken and no interrupt
//! waiting on this one.
//!
//! ## The mechanism, and why it is this small
//!
//! One atomic flag.  The tick sets it; a program-context point swaps it back to
//! false and, if it was set, does the work.  A second tick while the work is
//! running sets the flag again, so a device event that arrives mid-drain is
//! serviced on the next pass rather than lost -- which is the whole reason the
//! flag is swapped rather than tested and cleared.
//!
//! The old tree had a softirq: eight vectors in an `AtomicU32`, a table of
//! handlers registered at boot, drained from every trap tail and the
//! scheduler's loop.  This tree has one kind of deferred work, so it has one
//! flag.  A second kind would be a second bit and a second arm in [`run`]; the
//! table and the vector numbers are what a mechanism with five consumers
//! needs, and inventing them for one would be a shape with nothing behind it.
//!
//! ## Where it runs
//!
//! Two places, and both are program context:
//!
//! - `kernel/src/process/mod.rs`'s `serve` drains it before every system call.
//!   This is the one that matters: a program that reads the console is making a
//!   call, and the tick's request is serviced before that call answers, so the
//!   input a key produced is already in the queue when the read looks for it.
//! - [`crate::scheduler::idle_until_woken`] drains it between waits, which is
//!   the case where no program is running at all and the tick is the only thing
//!   that could have asked.
//!
//! A boot with no programs running and nothing sleeping never drains: there is
//! no program context to run in, and a machine in that state is one the boot
//! has not reached yet.

use core::sync::atomic::AtomicBool;
use core::sync::atomic::Ordering;

/// Whether a tick has asked for device work.
///
/// `Release` on the store and `Acquire` on the swap: the tick's store must be
/// visible to the CPU that does the work, and nothing else is shared between
/// them.  The work itself takes its own locks.
static PENDING: AtomicBool = AtomicBool::new(false);

/// Ask for the device work: called from the timer interrupt.
///
/// One atomic store and nothing else.  It takes no lock, allocates nothing and
/// cannot block, which is the whole contract an interrupt has to keep.
pub fn request() {
    PENDING.store(true, Ordering::Release);
}

/// Whether work is waiting.
///
/// Only the tests below ask: a boot has nothing to say about this that its
/// lines do not already say, and an accessor nobody calls is the dead code
/// this tree refuses elsewhere.  It is not `#[cfg(test)]` because a reader
/// following [`request`] should be able to see what the flag means.
pub fn pending() -> bool {
    PENDING.load(Ordering::Acquire)
}

/// Do the deferred work if a tick asked for it, and advance the cache clock.
///
/// Called from program context only.  The flag is swapped rather than read, so
/// the device work runs once per request however many ticks land while it
/// runs, and a request arriving mid-drain is serviced on the next pass.
///
/// **The write-back runs on every pass, not only when the flag was set.**  Its
/// clock is this module's other piece of state and it has to advance whether or
/// not a device asked for anything: a boot that never presses a key never sets
/// the flag, and a cache whose clock only moved when a key was pressed would
/// never age a block.  The two jobs are different questions -- "a device has
/// news" and "has time passed" -- which is why one is inside the guard and the
/// other is not.
pub fn run() {
    #[cfg(target_os = "none")]
    {
        // The block cache's aged write-back, which had no driver at all: its
        // own module comment said "the scheduler advances it" and nothing did.
        // It takes the cache's lock and submits to a device, which is why it is
        // here and not in the interrupt.
        crate::maintenance::run_aged_write_back();
        // The audit ring's file half, decided by RFC 0021.  It takes a
        // filesystem lock and writes bytes, so it needs the same program
        // context as the write-back job and the same reason for not being in
        // the tick.  Both poll on a period rather than on every pass.
        crate::audit_persist::run();
        // A re-inserted stick needs its geometry probed, and the probe cannot
        // run inside `xhci::poll`: that holds the controller's lock and every
        // SCSI transfer takes it again.  This is the point after the poll
        // returns, in a program context with the heap free -- and it is
        // outside the flag guard for the reason the write-back is: "a device
        // has news" and "a device needs finishing" are different questions,
        // and the hotplug's request is its own flag.
        // A re-inserted USB stick needs its geometry probed, and the probe
        // cannot run where the request is made: `xhci::poll` holds the
        // controller's lock and every SCSI transfer takes it again.  Here the
        // lock is released and this is a program context with the heap free.
        //
        // Outside the `PENDING` guard for the reason the write-back is: "a
        // device has news" and "a device needs finishing" are different
        // questions, and a hotplug sets this flag whether or not a tick also
        // asked for the poll.
        if crate::xhci::take_msd_probe_request() {
            crate::usb_msd::probe_geometry();
            // The geometry is what makes the superblock readable, so the mount
            // follows the probe and not the enumeration.  This is the path a
            // stick takes when it is plugged in **after** the boot; the one the
            // boot itself found is mounted by `boot` once the registry holds
            // the namespace, because at bring-up there is none.
            crate::usb_msd::mount_the_stick_the_boot_found();
        }
    }

    // The swap is the whole guard: on a host there is no device to poll, and
    // an early `return` there would be the one statement the target build does
    // not need.
    if PENDING.swap(false, Ordering::Acquire) {
        #[cfg(target_os = "none")]
        {
            // The controller's event ring and the second input device.  Each
            // takes a lock a process-context path also takes and each can
            // allocate, which is why neither may run in the interrupt.  The
            // services' poller is **not** here: it is what wakes a parked task,
            // so it has to run on the tick -- see `interrupts::handle`.
            crate::xhci::poll();
            crate::virtio_input::poll();
            // The terminal's line.  A program that reads `ReadSerial` is what
            // switched it on, and until then this is one atomic load: the
            // poll's own module says why the receive interrupt is not enabled.
            crate::serial_input::poll();
        }
    }
}

#[cfg(test)]
mod tests {
    //! The flag, on the host: it is a flag and the work it asks for is the
    //! machine's, so what a host can check is that asking is cheap and that a
    //! request is not lost, which is the property the swap exists for.
    //!
    //! The `PENDING` static is process-wide, so these tests serialise.

    use super::pending;
    use super::request;
    use super::run;

    static SERIAL: spin::Mutex<()> = spin::Mutex::new(());

    fn serial() -> spin::MutexGuard<'static, ()> {
        SERIAL.lock()
    }

    #[test]
    fn a_request_is_visible_until_it_is_taken() {
        let _guard = serial();
        run();
        assert!(!pending(), "a quiet start is not pending");
        request();
        assert!(pending(), "a request is visible");
    }

    #[test]
    fn running_takes_the_request() {
        let _guard = serial();
        request();
        run();
        assert!(!pending(), "the request is taken, not merely seen");
    }

    #[test]
    fn a_second_request_survives_a_drain() {
        let _guard = serial();
        // Two requests before one drain is one drain, which is the coalescing
        // the flag does on purpose: the tick asks every time it fires, and the
        // work is idempotent.
        request();
        request();
        run();
        assert!(!pending());
        // But a request made *after* a drain is a new one, which is the
        // property that keeps an event arriving mid-work from being dropped.
        request();
        assert!(pending(), "a request after a drain is a new request");
    }
}
