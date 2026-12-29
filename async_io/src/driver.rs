//! async_io/src/driver.rs
//!
//! The loop that drives services, and the answer to "who polls, and when".
//!
//! ## What was open, and what this closes
//!
//! One question was originally left open: **where a pending service's poll
//! runs**.  The clock answers in the call, so nothing had to poll; a device
//! behind the trait brings the question, with the tick as the first
//! candidate to measure.  The kernel measured it -- `service::poll_all` is the
//! tick's poller and the idle loop's -- and this module is the part that had no
//! home: the *decision* of which services to poll and which to wake, as a value
//! a host test can drive.
//!
//! A [`Poller`] is not a scheduler and not an executor.  It holds services by
//! name and polls them; it does not know what a task is, and it never waits.
//! The kernel's tick calls [`Poller::poll_ready`] and wakes what it names; a
//! test calls the same method and reads the same answer.
//!
//! ## Why the poll is per service and not one pass over a list
//!
//! A service that returned `true` has more to give, and a second call may take
//! it -- an interrupt-driven device that drained three of five completions is
//! the case.  A service that returned `true` for ever would spin the caller,
//! so [`Poller::poll_ready`] calls each service **once**: one pass, the answer
//! is the set with news, and the caller decides whether a second pass is worth
//! making.  Bounding it inside the poller would be a policy about how long
//! another crate's code may run, which is the caller's business, not this
//! crate's.

use alloc::vec::Vec;

use crate::completion::Completion;
use crate::service::Service;

/// Why a service could not be added.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddError {
    /// A service already answers to that name.
    ///
    /// Refused rather than replaced: two installers that both believe they own
    /// a name are a disagreement no rule here can settle, and quietly taking
    /// the second would leave the first holding a handle to something it no
    /// longer drives.
    Duplicate,
    /// The poller's own bound is reached.
    ///
    /// Bounded for the reason the completion queue is: a producer that can
    /// outrun its consumer forever is a leak with a polite name, and a boot
    /// that installed services in a loop would be the shape that fills one.
    Full,
}

/// The most services one poller drives.
///
/// The kernel's table has the same bound for the same reason, and this crate
/// carries its own copy rather than importing the kernel's: a number a layer-2
/// crate cannot see is a number it would otherwise have to guess.
pub const MAX_SERVICES: usize = 8;

/// One service the poller drives: its name, and the thing itself.
struct Entry {
    name: &'static str,
    service: alloc::boxed::Box<dyn Service + Send>,
}

/// A set of services a caller drives, and the names it finds them by.
///
/// Nothing here is global: a boot makes one, a test makes another, and neither
/// can see the other's.  That is the lesson `kernel/src/service/table.rs`
/// records in its own tests -- a table reachable only as a global made one test
/// that looked like six.
pub struct Poller {
    entries: Vec<Entry>,
}

impl Poller {
    /// An empty poller.
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Add a service under `name`.
    pub fn add(
        &mut self,
        name: &'static str,
        service: alloc::boxed::Box<dyn Service + Send>,
    ) -> Result<(), AddError> {
        if self.entries.len() >= MAX_SERVICES {
            return Err(AddError::Full);
        }
        if self.entries.iter().any(|entry| entry.name == name) {
            return Err(AddError::Duplicate);
        }
        self.entries.push(Entry { name, service });
        Ok(())
    }

    /// The service answering to `name`, if any.
    pub fn get(&mut self, name: &str) -> Option<&mut alloc::boxed::Box<dyn Service + Send>> {
        self.entries
            .iter_mut()
            .find(|entry| entry.name == name)
            .map(|entry| &mut entry.service)
    }

    /// How many services are installed.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether no service is installed.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Poll every service once, answering the names of those with news.
    ///
    /// One pass, in installation order, and each service is called once: the
    /// answer is what the caller wakes, and a caller that wants a second pass
    /// asks for one.  A service with nothing in flight answers `false` and the
    /// pass costs it one function call, which is the price of not having to
    /// know which services are idle.
    pub fn poll_ready(&mut self) -> Vec<&'static str> {
        let mut ready = Vec::new();
        for entry in &mut self.entries {
            if entry.service.poll() {
                ready.push(entry.name);
            }
        }
        ready
    }

    /// Submit `request` to the service answering to `name`, and take one
    /// completion if it has one.
    ///
    /// The shape every caller that holds a name would otherwise write: look up,
    /// submit, and take what the call produced.  A request that finishes in the
    /// call is answered from the call; one that does not is `None`, and the
    /// **caller** decides whether to poll -- which is the whole point of
    /// keeping the wait out of this crate.
    ///
    /// A name that answers to nothing is `None`, which is a different answer
    /// from a request that was accepted and is still pending; a caller that
    /// cannot tell them apart would report a missing service as a slow one.
    pub fn submit(&mut self, name: &str, request: crate::request::Request) -> Option<Completion> {
        let service = self.get(name)?;
        // A completion the call produced is the answer; one it queued is
        // taken from the queue.  The two are different paths in the trait --
        // `submit` answering `Some` is the fast path -- and a driver that
        // threw the fast one away and asked the queue would report a request
        // that finished immediately as one that never finished.
        if let Some(completion) = service.submit(request) {
            return Some(completion);
        }
        service.take_completion()
    }
}

impl Default for Poller {
    fn default() -> Self {
        Self::new()
    }
}
