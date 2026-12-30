//! kernel/src/service/block.rs
//!
//! The boot's block device behind the service trait, and the record that lets
//! the install reach it.
//!
//! ## Why the wrapper and not the driver
//!
//! The device the boot attaches answers `block`'s two traits, and the service
//! table holds `dyn Service`.  `BlockService` is the translation between
//! them: it holds the same `Arc<dyn QueuedBlockDevice>` the volume mounts on
//! and implements `Service` over it, so the device the filesystem reads and
//! the device a program's handle names are one object, not two adapters
//! pretending to be one disk.  The trait boundary keeps its
//! borrowing discipline is this module's contract: the bytes a request names
//! are kernel memory the submitter owns, never a user page.
//!
//! ## Why one transfer at a time
//!
//! A completion names its request by token, and `take_completion` pops the
//! oldest one the service owes.  With two transfers in flight, two waiters
//! and one queue, the oldest completion can belong to the waiter that is not
//! the one taking -- a pairing a FIFO cannot repair, because a completion
//! taken by the wrong waiter is gone.  So the service holds **one** transfer:
//! a submit while a transfer is outstanding, or while its completion is
//! still untaken, is refused `Busy`, and at most one completion ever waits.
//! One submitter then always takes its own, which is the guarantee the
//! counted rule gives `async_io`'s own service by a shorter road.
//!
//! ## Why `cancel` declines
//!
//! The operation is in the device's hands: a queued transfer cannot be
//! un-taken, and the completion that arrives is the transfer's real outcome.
//! That is the case the trait's own header names -- a service that has
//! already taken the operation cannot un-take it -- and the honest answer is
//! `false`: the caller that asked to stop keeps its record and keeps waiting,
//! exactly as it would have without asking.  Nothing in this kernel cancels
//! today; the byte submit parks until its transfer finishes, and the park
//! ends only back into the call that made it.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

use async_io::BlockOp;
use async_io::Completion;
use async_io::CompletionQueue;
use async_io::Request;
use async_io::RequestId;
use async_io::Service;
use block::QueuedBlockDevice;
use block::RequestState;
use sync::Mutex;

use crate::service::table;

/// The device the boot attached, kept where the install can reach it.
///
/// `mount_everything` picks the device the volume mounts on and records it
/// here; `install_all` reads it back when it fills the service table.  The
/// order is the boot's own: the mount runs before the table closes, so the
/// record is always filled when the install asks.  **Written only during
/// boot**, the same rule the table itself keeps: the device is this boot's
/// fact, and nothing at run time replaces it.
static BOOT_DEVICE: Mutex<Option<Arc<dyn QueuedBlockDevice>>> = Mutex::new(None);

/// Record the device the boot attached, for the service install to find.
pub(crate) fn record_boot_device(device: Arc<dyn QueuedBlockDevice>) {
    *BOOT_DEVICE.lock() = Some(device);
}

/// The device the boot recorded, if it recorded one.
pub(crate) fn boot_device() -> Option<Arc<dyn QueuedBlockDevice>> {
    BOOT_DEVICE.lock().clone()
}

/// Bounce buffers belonging to submitters that died before their device
/// transfer completed.  The bounce stays allocated here until the matching
/// ticket completes, so DMA never writes into freed memory.
static ABANDONED: Mutex<Vec<(RequestId, Vec<u8>)>> = Mutex::new(Vec::new());

/// Record an in-flight block submit as abandoned when its submitter exits.
///
/// The bounce vector is retained until the matching completion arrives in
/// `BlockService::poll`, at which point the completion is discarded and the
/// bounce is freed.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
pub(crate) fn abandon(token: RequestId, bounce: Vec<u8>) {
    ABANDONED.lock().push((token, bounce));
}

/// Remove and free the abandoned bounce for `token`, returning whether one was
/// recorded.
fn take_abandoned(token: RequestId) -> bool {
    let mut guard = ABANDONED.lock();
    if let Some(index) = guard.iter().position(|(id, _)| *id == token) {
        let (_id, _bounce) = guard.swap_remove(index);
        true
    } else {
        false
    }
}

/// Whether `token` belongs to an abandoned submit.
pub(crate) fn is_abandoned(token: RequestId) -> bool {
    ABANDONED.lock().iter().any(|(id, _)| *id == token)
}

/// One transfer the service has accepted and the device has not finished.
struct PendingTransfer {
    /// The token the transfer was submitted under, which the completion
    /// carries back.
    id: RequestId,
    /// The device's own name for the transfer.
    ticket: block::Ticket,
    /// The byte count the completion answers with.
    length: usize,
}

/// The boot's block device, as a service.
pub struct BlockService {
    /// The device the volume mounts on.
    device: Arc<dyn QueuedBlockDevice>,
    /// The transfer in flight, if one is.  One, not a queue: the depth the
    /// header argues for.
    pending: Option<PendingTransfer>,
    /// Where completions go, until the submitter takes them.
    completions: CompletionQueue,
}

impl BlockService {
    /// A service over `device`.
    ///
    /// Four completions, which a depth of one makes academic -- the queue
    /// holds the one completion the one transfer produces, four times over --
    /// and named because a capacity the caller can read is a capacity the
    /// tests can drive to full.
    pub fn new(device: Arc<dyn QueuedBlockDevice>) -> Self {
        Self {
            device,
            pending: None,
            completions: CompletionQueue::new(4),
        }
    }

    /// The service, in the form the table stores.
    ///
    /// The same shape the clock's `shared` builds: the table holds services
    /// of different kinds behind one type, and the trait object is made where
    /// the service is.
    pub fn shared(device: Arc<dyn QueuedBlockDevice>) -> table::Shared {
        Arc::new(Mutex::new(
            Box::new(Self::new(device)) as Box<dyn Service + Send>
        ))
    }

    /// Discard any queued completions that belong to abandoned submitters,
    /// freeing their retained bounce buffers.
    fn discard_abandoned_completions(&mut self) {
        let mut kept = Vec::new();
        while let Some(completion) = self.completions.pop() {
            if !take_abandoned(completion.id) {
                kept.push(completion);
            }
        }
        for completion in kept {
            let _ = self.completions.push(completion);
        }
    }

    /// Whether a transfer of `count` blocks at `sector` is inside the device.
    ///
    /// The device's own size is the truth the check reads: a service over a
    /// smaller device refuses a larger transfer, and the arithmetic is
    /// checked because a sector a caller chose is a number the device did
    /// not choose.
    fn range_is_valid(&self, sector: u64, count: usize) -> bool {
        if count == 0 {
            return false;
        }
        let Some(end) = sector.checked_add(count as u64) else {
            return false;
        };
        end <= self.device.block_count()
    }
}

impl Service for BlockService {
    /// Take one read of the device, into the buffer the request names.
    ///
    /// The request's words are the tree's own convention: the token carries
    /// the operation, the first word the buffer's address, the second its
    /// length.  The buffer is the submitter's bounce, and the contract at
    /// the `unsafe` below says whose it is and for how long.
    fn submit(&mut self, request: Request) -> Option<Completion> {
        let (sector, count) = match BlockOp::decode(request.id) {
            Some(BlockOp::Read { sector, count }) => (sector, count),
            // A write is refused here so the policy lives in one place, the
            // same answer ring 3 gets from the call that checks the
            // direction first.
            Some(BlockOp::Write { .. }) => {
                return Some(Completion::err(request.id, abi::Error::PermissionDenied));
            }
            None => {
                return Some(Completion::err(request.id, abi::Error::InvalidArgument));
            }
        };
        if request.length != count * block::BLOCK_SIZE || !self.range_is_valid(sector, count) {
            return Some(Completion::err(request.id, abi::Error::InvalidArgument));
        }
        self.discard_abandoned_completions();
        if self.pending.is_some() || !self.completions.is_empty() || is_abandoned(request.id) {
            return Some(Completion::err(request.id, abi::Error::Busy));
        }
        // SAFETY: the address is the submitter's bounce, kernel memory the
        // submit path owns for the life of this request; the submitter keeps
        // it unopened and alive from this call until the completion is
        // taken, and no other transfer names it.  That is the contract
        // `submit_read` states for the buffer: live until a poll answers
        // `Done`, and named by one read.
        let buffer =
            unsafe { core::slice::from_raw_parts_mut(request.argument as *mut u8, request.length) };
        // SAFETY: `buffer` is the slice whose liveness the paragraph above
        // argues, and `submit_read`'s own contract is the same one: the
        // device reads the buffer's blocks in, the slice stays live and
        // unopened until the ticket answers `Done`, and no second transfer
        // names it.
        let ticket = match unsafe { self.device.submit_read(sector, buffer) } {
            Ok(ticket) => ticket,
            Err(error) => return Some(Completion::err(request.id, error)),
        };
        if ticket.is_done() {
            // A device of depth one finished inside the submit, and the fast
            // path is the honest answer: a caller that queued this would
            // poll for work that is already done.
            return Some(Completion::ok(request.id, request.length));
        }
        self.pending = Some(PendingTransfer {
            id: request.id,
            ticket,
            length: request.length,
        });
        None
    }

    /// Drive the transfer in flight, and report whether a completion is
    /// ready -- the trait's word, not "something changed".
    fn poll(&mut self) -> bool {
        let Some(pending) = self.pending.take() else {
            self.discard_abandoned_completions();
            return !self.completions.is_empty();
        };
        match self.device.poll(pending.ticket) {
            RequestState::Done(Ok(())) => {
                // An abandoned submitter's completion is discarded and its
                // bounce buffer is dropped here, after the device is done.
                if take_abandoned(pending.id) {
                    return false;
                }
                let pushed = self
                    .completions
                    .push(Completion::ok(pending.id, pending.length));
                debug_assert!(
                    pushed.is_ok(),
                    "a transfer accepted against an empty queue found it full"
                );
                true
            }
            RequestState::Done(Err(error)) => {
                if take_abandoned(pending.id) {
                    return false;
                }
                let pushed = self.completions.push(Completion::err(pending.id, error));
                debug_assert!(
                    pushed.is_ok(),
                    "a transfer accepted against an empty queue found it full"
                );
                true
            }
            RequestState::Pending => {
                self.pending = Some(pending);
                false
            }
        }
    }

    /// Decline: the operation is in the device's hands, and the completion
    /// that arrives is the transfer's own.  The header says why this is the
    /// honest answer and not a stub.
    fn cancel(&mut self, _id: RequestId) -> bool {
        false
    }

    /// Take one completion, if the service owes one.
    fn take_completion(&mut self) -> Option<Completion> {
        while let Some(completion) = self.completions.pop() {
            if take_abandoned(completion.id) {
                continue;
            }
            return Some(completion);
        }
        None
    }
}

/// Install the boot's device under [`crate::service::BLOCK_NAME`].
///
/// The device is the caller's, which is what makes the install testable: a
/// test builds the service over the device it has, and the boot builds it
/// over the device the mount attached.
pub fn install(device: Arc<dyn QueuedBlockDevice>) -> Result<(), table::InstallError> {
    table::install(crate::service::BLOCK_NAME, BlockService::shared(device))
}

#[cfg(test)]
mod tests {
    //! The wrapper's tests, on a host, over devices the block crate builds
    //! here: the in-memory device, which answers in the call, and a fake
    //! queued device, which holds a ticket until the test finishes it.  The
    //! boot's own evidence for the install is the boot's; what a host can
    //! prove is the translation, and that is what these drive.

    use alloc::sync::Arc;

    use async_io::Request;
    use async_io::RequestId;
    use async_io::Service;
    use block::BLOCK_SIZE;
    use block::BlockDevice;
    use block::MemoryBlockDevice;
    use sync::Mutex;

    use super::BlockService;

    /// A device that copies at the submit and holds the ticket until the
    /// test says the transfer finished, which is what a queued card does
    /// between the kick and the used ring.
    struct HoldingDevice {
        storage: Mutex<alloc::vec::Vec<u8>>,
        outstanding: Mutex<alloc::vec::Vec<u64>>,
        finished: Mutex<alloc::vec::Vec<u64>>,
        next_id: Mutex<u64>,
    }

    impl HoldingDevice {
        fn new(blocks: usize) -> Arc<Self> {
            Arc::new(Self {
                storage: Mutex::new(alloc::vec![0_u8; blocks * BLOCK_SIZE]),
                outstanding: Mutex::new(alloc::vec![]),
                finished: Mutex::new(alloc::vec![]),
                next_id: Mutex::new(1),
            })
        }

        /// Let the ticket the last submit handed out finish.
        fn finish_one(&self) {
            let mut outstanding = self.outstanding.lock();
            if let Some(id) = outstanding.pop() {
                self.finished.lock().push(id);
            }
        }
    }

    impl BlockDevice for HoldingDevice {
        fn name(&self) -> &str {
            "holding"
        }

        fn block_count(&self) -> u64 {
            (self.storage.lock().len() / BLOCK_SIZE) as u64
        }

        fn is_read_only(&self) -> bool {
            false
        }

        fn read_blocks(&self, lba: u64, buffer: &mut [u8]) -> abi::Result<()> {
            let start = lba as usize * BLOCK_SIZE;
            buffer.copy_from_slice(&self.storage.lock()[start..start + buffer.len()]);
            Ok(())
        }

        fn write_blocks(&self, lba: u64, data: &[u8]) -> abi::Result<()> {
            let start = lba as usize * BLOCK_SIZE;
            self.storage.lock()[start..start + data.len()].copy_from_slice(data);
            Ok(())
        }
    }

    impl block::QueuedBlockDevice for HoldingDevice {
        fn as_block_device(&self) -> &dyn BlockDevice {
            self
        }

        unsafe fn submit_read(&self, lba: u64, buffer: &mut [u8]) -> abi::Result<block::Ticket> {
            self.read_blocks(lba, buffer)?;
            let mut next = self.next_id.lock();
            let id = *next;
            *next += 1;
            self.outstanding.lock().push(id);
            Ok(block::Ticket::new(id))
        }

        fn poll(&self, ticket: block::Ticket) -> block::RequestState {
            let mut finished = self.finished.lock();
            if let Some(at) = finished.iter().position(|id| *id == ticket.id()) {
                finished.swap_remove(at);
                self.outstanding.lock().retain(|id| *id != ticket.id());
                return block::RequestState::Done(Ok(()));
            }
            if self.outstanding.lock().iter().any(|id| *id == ticket.id()) {
                return block::RequestState::Pending;
            }
            block::RequestState::Done(Err(abi::Error::InvalidArgument))
        }
    }

    /// The token a read of one sector at `sector` is submitted under, with
    /// the sequence the kernel's own path would put there.
    fn read_token(sector: u64) -> RequestId {
        async_io::BlockOp::Read { sector, count: 1 }.token(7)
    }

    /// A read the in-memory device answers in the call, and the bytes are
    /// the device's own.
    #[test]
    fn a_read_of_the_memory_device_answers_in_the_call() {
        let mut image = alloc::vec![0_u8; BLOCK_SIZE];
        image[..4].copy_from_slice(b"PYRO");
        let device = MemoryBlockDevice::new("memory", image, false);
        let mut service = BlockService::new(device);
        let mut bounce = alloc::vec![0_u8; BLOCK_SIZE];
        let request =
            Request::with_arguments(read_token(0), bounce.as_mut_ptr() as u64, BLOCK_SIZE);
        let completion = service
            .submit(request)
            .expect("a depth-one device finishes in the call");
        assert_eq!(completion.id, read_token(0));
        assert!(completion.is_ok());
        assert_eq!(
            completion.status,
            async_io::CompletionStatus::Ok(BLOCK_SIZE),
            "the answer is the byte count"
        );
        assert_eq!(
            &bounce[..4],
            b"PYRO",
            "the device's bytes reached the bounce"
        );
        assert!(!service.poll(), "nothing is left to poll for");
        assert!(service.take_completion().is_none());
    }

    /// The pending arm: the queued device holds the ticket, `poll` finishes
    /// it, and the completion carries the token and the count.
    #[test]
    fn a_queued_transfer_completes_when_its_device_does() {
        let device = HoldingDevice::new(4);
        let mut service = BlockService::new(device.clone());
        let mut bounce = alloc::vec![0_u8; BLOCK_SIZE];
        let request =
            Request::with_arguments(read_token(1), bounce.as_mut_ptr() as u64, BLOCK_SIZE);
        assert!(
            service.submit(request).is_none(),
            "a queued device leaves the transfer pending"
        );
        assert!(!service.poll(), "the device has not finished yet");
        device.finish_one();
        assert!(service.poll(), "the finished transfer has its completion");
        let completion = service
            .take_completion()
            .expect("the poll said a completion is ready");
        assert_eq!(completion.id, read_token(1));
        assert!(completion.is_ok());
        assert!(!service.poll());
        assert!(service.take_completion().is_none());
    }

    /// A range past the device's end is refused before the device sees it.
    #[test]
    fn a_transfer_past_the_end_is_refused() {
        let device = MemoryBlockDevice::new("memory", alloc::vec![0_u8; BLOCK_SIZE], false);
        let mut service = BlockService::new(device);
        let bounce = alloc::vec![0_u8; BLOCK_SIZE];
        let request = Request::with_arguments(
            async_io::BlockOp::Read {
                sector: 1,
                count: 1,
            }
            .token(7),
            bounce.as_ptr() as u64,
            BLOCK_SIZE,
        );
        let completion = service
            .submit(request)
            .expect("a refusal is a completion, not a queue entry");
        assert!(!completion.is_ok(), "the range is outside the device");
    }

    /// A write is refused by the service itself, the one place the policy
    /// lives, whatever caller reached for it.
    #[test]
    fn a_write_is_refused_by_the_service() {
        let device = MemoryBlockDevice::new("memory", alloc::vec![0_u8; BLOCK_SIZE], false);
        let mut service = BlockService::new(device);
        let bounce = alloc::vec![0_u8; BLOCK_SIZE];
        let request = Request::with_arguments(
            async_io::BlockOp::Write {
                sector: 0,
                count: 1,
            }
            .token(7),
            bounce.as_ptr() as u64,
            BLOCK_SIZE,
        );
        let completion = service.submit(request).expect("the refusal is in-call");
        assert!(
            !completion.is_ok(),
            "the volume is not a program's to write"
        );
    }

    /// A second submit while the first is outstanding, or before its
    /// completion is taken, is `Busy`: one transfer at a time is what keeps
    /// one submitter's completion from being taken by another.
    #[test]
    fn a_second_transfer_while_one_is_owed_is_busy() {
        let device = HoldingDevice::new(4);
        let mut service = BlockService::new(device.clone());
        let bounce = alloc::vec![0_u8; BLOCK_SIZE];
        let first = Request::with_arguments(read_token(0), bounce.as_ptr() as u64, BLOCK_SIZE);
        assert!(service.submit(first).is_none(), "the first is pending");
        let second = Request::with_arguments(read_token(1), bounce.as_ptr() as u64, BLOCK_SIZE);
        let completion = service.submit(second).expect("the refusal is in-call");
        assert!(!completion.is_ok(), "the service holds one transfer");
        // The same hold lasts past the transfer, until its completion is
        // taken: a completion in the queue is a completion a waiter is on
        // the way to take.
        device.finish_one();
        assert!(service.poll(), "the transfer finished");
        let third = Request::with_arguments(read_token(2), bounce.as_ptr() as u64, BLOCK_SIZE);
        let completion = service.submit(third).expect("the refusal is in-call");
        assert!(!completion.is_ok(), "the untaken completion still holds");
        let taken = service.take_completion().expect("the first is ready");
        assert!(taken.is_ok());
        let fourth = Request::with_arguments(read_token(2), bounce.as_ptr() as u64, BLOCK_SIZE);
        assert!(
            service.submit(fourth).is_none(),
            "with the queue drained the service takes work again"
        );
    }

    /// A cancel is declined: the operation is in the device's hands, and the
    /// transfer still completes with its own outcome.
    #[test]
    fn a_cancel_is_declined_and_the_transfer_still_completes() {
        let device = HoldingDevice::new(4);
        let mut service = BlockService::new(device.clone());
        let bounce = alloc::vec![0_u8; BLOCK_SIZE];
        let request = Request::with_arguments(read_token(0), bounce.as_ptr() as u64, BLOCK_SIZE);
        assert!(service.submit(request).is_none());
        assert!(
            !service.cancel(read_token(0)),
            "a queued transfer cannot be un-taken"
        );
        device.finish_one();
        assert!(service.poll(), "the transfer finishes anyway");
        let completion = service
            .take_completion()
            .expect("the transfer's own completion");
        assert!(
            completion.is_ok(),
            "the outcome is the transfer's, not the cancel's"
        );
    }

    /// An abandoned transfer retains its bounce until the device completes,
    /// discards its stale completion, and lets the next submit proceed.
    #[test]
    fn an_abandoned_transfer_releases_its_bounce_on_completion_and_unblocks_the_service() {
        let device = HoldingDevice::new(4);
        let mut service = BlockService::new(device.clone());
        let mut bounce = alloc::vec![0_u8; BLOCK_SIZE];
        let token = async_io::BlockOp::Read {
            sector: 0,
            count: 1,
        }
        .token(99_001);
        let request = Request::with_arguments(token, bounce.as_mut_ptr() as u64, BLOCK_SIZE);
        assert!(service.submit(request).is_none());
        super::abandon(token, bounce);
        assert!(super::is_abandoned(token));

        device.finish_one();
        assert!(!service.poll(), "abandoned completion is discarded");
        assert!(
            !super::is_abandoned(token),
            "bounce is freed after the device finishes"
        );
        assert!(service.take_completion().is_none());

        let next_bounce = alloc::vec![0_u8; BLOCK_SIZE];
        let next = Request::with_arguments(read_token(1), next_bounce.as_ptr() as u64, BLOCK_SIZE);
        assert!(
            service.submit(next).is_none(),
            "the service accepts a new transfer after the abandoned one finishes"
        );
    }

    /// Submitting a request whose token collides with a live abandoned bounce
    /// is refused with `Busy` instead of reusing the token.
    #[test]
    fn submitting_a_token_currently_abandoned_is_refused() {
        let device = HoldingDevice::new(4);
        let mut service = BlockService::new(device);
        let token = async_io::BlockOp::Read {
            sector: 0,
            count: 1,
        }
        .token(99_002);
        let bounce = alloc::vec![0_u8; BLOCK_SIZE];
        super::abandon(token, bounce);

        let colliding = alloc::vec![0_u8; BLOCK_SIZE];
        let request = Request::with_arguments(token, colliding.as_ptr() as u64, BLOCK_SIZE);
        let outcome = service
            .submit(request)
            .expect("colliding token must be answered immediately");
        assert_eq!(outcome, async_io::Completion::err(token, abi::Error::Busy));
        assert!(super::take_abandoned(token));
    }
}
