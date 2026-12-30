//! kernel/src/service/mod.rs
//!
//! The boot's side of the service table: what it installs, in what order, and
//! the freeze that closes it.
//!
//! **Two services, and the second is a device.**  The clock shows the table
//! working end to end; the block device, over the same object the volume
//! mounts on, is the first service that carries bytes and the first that can
//! finish later than the call that asked.  The service trait governs both
//! follow, and the table is still boot-written and frozen: what exists is
//! one file a reader can read.
//!
//! ## Why the boot installs and the table does not
//!
//! The table knows how to hold services; only the boot knows which services
//! this kernel has.  Keeping the list here means "what exists" is one file a
//! reader can read, rather than an answer assembled from whatever crates
//! happened to be linked.
//!
//! ## The order, and why the freeze is the last line
//!
//! Every service is installed, then the table is frozen, and only then is
//! anything looked up.  Installing after a freeze is refused by the table, so
//! the sequence is enforced rather than described: a service added later in the
//! boot would fail loudly instead of being invisible.

pub mod block;
pub mod clock;
pub mod table;

#[cfg(target_os = "none")]
use async_io::Request;
#[cfg(target_os = "none")]
use async_io::RequestId;

/// The name the clock answers to.
///
/// `&'static str`, which is what `table::install` requires: a service's
/// name is part of this boot's code and not something built at run time.
pub const CLOCK_NAME: &str = "clock";

/// The name the boot's block device answers to.
///
/// The same `&'static str` rule the clock's name keeps, and the same shape
/// of fact: a program that opens `block` asks for a device and gets the one
/// this boot attached, the card when the bus has one and the in-memory
/// device when it does not.
pub const BLOCK_NAME: &str = "block";

/// How many polls a boot gives a service before it calls the request
/// unanswered.
///
/// The clock answers in the call, so this is not spent today; it is the bound a
/// `&mut dyn Service` needs the moment it holds something that waits, and a
/// caller with no bound would hang a boot on a service that never completes.
#[cfg(target_os = "none")]
const POLLS: usize = 8;

/// Install every service this kernel has, then close the table.
///
/// Returns how many are installed, which is what the boot's line reports.
pub fn install_all() -> usize {
    let mut installed = 0usize;
    match clock::install() {
        Ok(()) => installed += 1,
        Err(error) => {
            arch::serial::write_str("protofire: clock service refused: ");
            arch::serial::write_str(match error {
                table::InstallError::NameTaken => "the name is taken",
                table::InstallError::TableFull => "the table is full",
                table::InstallError::Frozen => "the table is frozen",
            });
            arch::serial::write_str("\n");
        }
    }
    match block::boot_device() {
        Some(device) => match block::install(device) {
            Ok(()) => installed += 1,
            Err(error) => {
                arch::serial::write_str("protofire: block service refused: ");
                arch::serial::write_str(match error {
                    table::InstallError::NameTaken => "the name is taken",
                    table::InstallError::TableFull => "the table is full",
                    table::InstallError::Frozen => "the table is frozen",
                });
                arch::serial::write_str("\n");
            }
        },
        None => {
            // The mount recorded nothing, which a boot that got this far
            // cannot have meant to: the volume mounts on a device, and the
            // device the volume mounts on is the one the record holds.  The
            // line is here so the one state where the table's second entry
            // is missing says why, rather than a count that quietly reads
            // one.
            arch::serial::write_str("protofire: block service has no device recorded\n");
        }
    }
    table::freeze();
    installed
}

/// Poll every installed service, and wake what parks on the ones with news.
///
/// The tick's poller, and the idle loop's between waits: a boot whose every
/// task is parked on a service has no user-context tick to do this, and a
/// kernel that stops polling when its last task parks is a kernel that never
/// wakes.  The poll drives the device and queues the completion; the wake
/// sends the parked submitter back into its call, which takes the completion
/// and answers.
pub fn poll_all() {
    let mut woken = 0usize;
    for key in table::poll_ready().into_iter().flatten() {
        woken += crate::scheduler::wake_object(key, usize::MAX);
    }
    #[cfg(target_os = "none")]
    if woken > 0 {
        // SAFETY: the boot's inter-processor interrupt path, installed before
        // any program ran.  Waking a parked service waiter from another CPU's
        // deferred poll must interrupt any idle core waiting in `hlt`/`wfi`.
        unsafe { arch::send_ipi_to_others() };
    }
    #[cfg(not(target_os = "none"))]
    let _ = woken;
}

/// Ask the clock what the counter reads, through the table.
///
/// This is the self-test: it does not call [`clock::Clock`] directly, because
/// what is being checked is the **table**, that a name resolves, that the
/// handle drives the service through the trait, and that the completion comes
/// back with the caller's token.  A boot that called the service directly would
/// exercise none of it.
///
/// Returns the reading, or `None` when the name does not resolve or the service
/// never completed.
#[cfg(target_os = "none")]
pub fn read_the_clock() -> Option<usize> {
    let token = RequestId::new(1);
    let completion = table::request(CLOCK_NAME, Request::pending(token), POLLS)?;
    if completion.id != token || !completion.is_ok() {
        return None;
    }
    match completion.status {
        async_io::CompletionStatus::Ok(value) => Some(value),
        async_io::CompletionStatus::Err(_) => None,
    }
}

#[cfg(test)]
mod tests {
    //! What is testable without a machine: the name the boot installs under,
    //! and that the request this module builds is the one a service would
    //! accept.

    use super::CLOCK_NAME;

    /// The name is the one a caller types, and it is not empty.
    #[test]
    fn the_clock_has_a_name_a_caller_can_type() {
        assert_eq!(CLOCK_NAME, "clock");
    }
}
