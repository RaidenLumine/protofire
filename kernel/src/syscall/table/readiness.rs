//! kernel/src/syscall/table/readiness.rs
//!
//! What a descriptor is ready for, and a pipe's capacity.
//!
//! One `impl SyscallTable` block of several: Rust lets a type's inherent
//! methods be spread across a module tree, and this file is the slice a
//! reader opens when that is what they came for.  It sees the table's
//! private fields because a child module may reach its parent's items.

use super::*;

impl SyscallTable {
    /// What is true about a descriptor right now, for `Poll`.
    ///
    /// The answer is a subset of [`fs_abi::POLL_KNOWN_EVENTS`], and each bit is
    /// a fact this kernel can state:
    ///
    /// - A **file** is always readable and always writable.  Its bytes are the
    ///   filesystem's and a read either answers them or answers an error; there
    ///   is no state in which it would block, so a poll on one never waits.
    /// - a **pipe end** is readable when the ring holds bytes and writable when
    ///   it has room.  A read end whose writers are all gone is a hang-up,
    ///   which is the third fact a pipe can have and the one a reader loops on.
    /// - A **local-domain** descriptor is two pipe halves, so it answers the
    ///   read half's state for `POLL_IN` and the write half's for `POLL_OUT`.
    /// - A **listener** is readable when a connection is waiting, because an
    ///   accept would return at once.
    ///
    /// The rest answer [`fs_abi::POLL_ERR`] rather than a guess.  A datagram
    /// socket's only non-destructive question in this tree is `try_recv`, which
    /// consumes the datagram it answers; a TCP stream's buffer has no
    /// readiness accessor at all.  Reporting them ready would make a caller
    /// loop on a call that sleeps, and reporting them unready would make it
    /// miss what arrived: `POLL_ERR` is the honest answer for "this kernel
    /// cannot say".
    pub(crate) fn readiness_at(&self, descriptor: usize, caller: Option<u32>) -> u16 {
        let Ok(descriptor) = self.slot_of(descriptor, caller) else {
            return fs_abi::POLL_ERR;
        };
        self.readiness_of(descriptor, caller)
    }

    /// How ready a descriptor is, if it still names the object an epoll
    /// interest was added for.
    ///
    /// Answers `None` when no live descriptor still references the original
    /// object, and `Some(events)` when it is still alive (including
    /// `Some(POLL_ERR)` for a live object reporting an error, such as a pipe
    /// writer whose readers closed).
    ///
    /// Checks `(descriptor, interest_caller)` first; if the original adder
    /// closed its descriptor or exited after a fork, falls back to matching
    /// any live descriptor referencing the same `(object, pipe_end)`,
    /// preferring `waiter`'s own table.
    pub(crate) fn readiness_of_interest(
        &self,
        descriptor: usize,
        object: Option<crate::scheduler::task::WaitKey>,
        pipe_end: Option<crate::pipe::Kind>,
        interest_caller: Option<u32>,
        waiter: Option<u32>,
    ) -> Option<u16> {
        let effective_caller = waiter.or(interest_caller);
        if let Ok(slot) = self.slot_of(descriptor, interest_caller)
            && self
                .descriptors
                .get(slot)
                .and_then(|cell| cell.as_ref())
                .and_then(|desc| desc.interest_target().ok())
                == Some((object, pipe_end))
        {
            return Some(self.readiness_of(slot, effective_caller));
        }

        let key = object?;
        if waiter != interest_caller
            && let Ok(slot) = self.slot_of(descriptor, waiter)
            && self
                .descriptors
                .get(slot)
                .and_then(|cell| cell.as_ref())
                .and_then(|desc| desc.interest_target().ok())
                == Some((Some(key), pipe_end))
        {
            return Some(self.readiness_of(slot, effective_caller));
        }

        let mut fallback = None;
        for (slot, cell) in self.descriptors.iter().enumerate() {
            let Some(desc) = cell.as_ref() else {
                continue;
            };
            if desc.interest_target().ok() != Some((Some(key), pipe_end)) {
                continue;
            }
            if waiter.is_some() && self.owner_of(slot) == waiter {
                return Some(self.readiness_of(slot, effective_caller));
            }
            if fallback.is_none() {
                fallback = Some(slot);
            }
        }
        fallback.map(|slot| self.readiness_of(slot, effective_caller))
    }

    /// Resolve a timer referenced by an epoll interest, falling back to
    /// object-key matching when the original adder closed its descriptor after
    /// a fork.
    pub(crate) fn timer_for_interest(
        &self,
        descriptor: usize,
        object: Option<crate::scheduler::task::WaitKey>,
        interest_caller: Option<u32>,
        waiter: Option<u32>,
    ) -> Option<Arc<crate::timer::Timer>> {
        if let Ok(slot) = self.slot_of(descriptor, interest_caller)
            && let Some(Some(Descriptor::Timer { timer, .. })) = self.descriptors.get(slot)
            && (object.is_none() || object == Some(timer.key()))
        {
            return Some(Arc::clone(timer));
        }

        let key = object?;
        let mut fallback = None;
        for (slot, cell) in self.descriptors.iter().enumerate() {
            let Some(Descriptor::Timer { timer, .. }) = cell.as_ref() else {
                continue;
            };
            if timer.key() != key {
                continue;
            }
            if waiter.is_some() && self.owner_of(slot) == waiter {
                return Some(Arc::clone(timer));
            }
            if fallback.is_none() {
                fallback = Some(Arc::clone(timer));
            }
        }
        fallback
    }

    /// How ready a slot is, once its number has been translated.
    ///
    /// The two callers have done that: [`Self::readiness_at`] above, and an
    /// epoll scan that resolved the interest's number.
    pub(crate) fn readiness_of(&self, descriptor: usize, caller: Option<u32>) -> u16 {
        let Some(slot) = self
            .descriptors
            .get(descriptor)
            .and_then(|slot| slot.as_ref())
        else {
            return fs_abi::POLL_ERR;
        };
        match slot {
            Descriptor::File { .. } => fs_abi::POLL_IN | fs_abi::POLL_OUT,
            // An event is readable when it holds something and writable
            // always, because adding to a counter cannot fail for lack of room.
            // A count at zero is the state a reader waits out, so it is not
            // `POLL_IN`: the same rule `take` follows when it answers `None`.
            Descriptor::Event { event, .. } => {
                if event.value() > 0 {
                    fs_abi::POLL_IN | fs_abi::POLL_OUT
                } else {
                    fs_abi::POLL_OUT
                }
            }
            // A timer is readable once its deadline has passed and writable
            // always, because re-arming cannot fail for lack of room.  A
            // disarmed one is not readable, which is the state a reader waits
            // out: the same rule the counter at zero follows.
            Descriptor::Timer { timer, .. } => {
                let deadline = timer.deadline();
                let expired = deadline != 0
                    && crate::scheduler::clock_now().is_some_and(|now| now >= deadline);
                if expired {
                    fs_abi::POLL_IN | fs_abi::POLL_OUT
                } else {
                    fs_abi::POLL_OUT
                }
            }
            // A signalfd is readable when a signal its mask names is queued
            // for the caller, and never writable: nothing a program does
            // through it fills a ring only a send fills.  The mask, not the
            // task's, decides readiness, for the reason `take_signal_in`
            // gives.
            Descriptor::Signal { mask, .. } => {
                if caller.is_some_and(|pid| crate::scheduler::pending_signal_in(pid, *mask)) {
                    fs_abi::POLL_IN
                } else {
                    0
                }
            }
            // An instance's own readiness is the one question this table
            // cannot answer: it is "does the interest list hold something
            // ready", which is the scan's answer and not a slot's, and
            // guessing it here would be a second scan in a second place.
            // `POLL_ERR` is the honest answer for "this kernel cannot say",
            // and an interest entry on an instance is refused at `epoll_ctl`
            // for exactly this reason.
            Descriptor::Epoll { .. } => fs_abi::POLL_ERR,
            // A queue is readable while it holds a message and writable
            // while it holds room: the two facts a send and a receive park
            // on, and the same honesty an event's counter keeps.
            Descriptor::Mq { queue, .. } => {
                let mut ready = 0;
                if !queue.empty() {
                    ready |= fs_abi::POLL_IN;
                }
                if !queue.full() {
                    ready |= fs_abi::POLL_OUT;
                }
                ready
            }
            Descriptor::Pipe { end, .. } => {
                let pipe = end.pipe();
                match end.kind() {
                    pipe::Kind::Read => {
                        let mut ready = 0;
                        if pipe.available() > 0 {
                            ready |= fs_abi::POLL_IN;
                        }
                        if !pipe.has_writers() {
                            ready |= fs_abi::POLL_HUP;
                        }
                        ready
                    }
                    pipe::Kind::Write => {
                        if pipe.has_readers() && pipe.remaining() > 0 {
                            fs_abi::POLL_OUT
                        } else if !pipe.has_readers() {
                            // A writer with no reader to take its bytes is the
                            // hang-up on the other side of the same fact.
                            fs_abi::POLL_ERR
                        } else {
                            0
                        }
                    }
                }
            }
            Descriptor::Local { halves, .. } => {
                let reader = halves.reader.pipe();
                let writer = halves.writer.pipe();
                let mut ready = 0;
                if reader.available() > 0 {
                    ready |= fs_abi::POLL_IN;
                }
                if !reader.has_writers() {
                    ready |= fs_abi::POLL_HUP;
                }
                if writer.has_readers() && writer.remaining() > 0 {
                    ready |= fs_abi::POLL_OUT;
                }
                ready
            }
            Descriptor::LocalListener { name, .. } => {
                // A name with a connection waiting is one an accept would take
                // without blocking.  The check does not consume it: it asks the
                // table whether one is there, which is what `accept` would ask
                // second.
                if crate::local::waiting(name.as_bytes()) > 0 {
                    fs_abi::POLL_IN
                } else {
                    0
                }
            }
            Descriptor::TcpListener { listener, .. } => {
                if crate::net::tcp_has_pending(*listener) {
                    fs_abi::POLL_IN
                } else {
                    0
                }
            }
            // The ones the kernel cannot answer.  See the doc comment above;
            // a service handle is not a byte stream, so a poll on it is an
            // error until a readiness question exists for one.
            Descriptor::UdpSocket { .. }
            | Descriptor::TcpStream { .. }
            | Descriptor::Raw { .. }
            | Descriptor::DccpBound { .. }
            | Descriptor::DccpListener { .. }
            | Descriptor::DccpConnection { .. }
            | Descriptor::Service { .. } => fs_abi::POLL_ERR,
        }
    }

    /// A pipe's buffer capacity, when the descriptor names one.
    ///
    /// `F_GETPIPE_SZ`'s answer.  This tree's pipes are not `VNode`s -- a pipe
    /// end is its own descriptor variant, because it has a liveness count a
    /// node does not -- so the capacity comes from [`crate::pipe`] rather than
    /// from the node's `pipe_capacity`, which exists for the filesystems that
    /// model a pipe as a file.
    pub fn pipe_capacity_at(&self, descriptor: usize, caller: Option<u32>) -> Result<usize> {
        let slot = self.slot_of(descriptor, caller)?;
        let Descriptor::Pipe { end, .. } = self
            .descriptors
            .get(slot)
            .and_then(|cell| cell.as_ref())
            .ok_or(Error::InvalidArgument)?
        else {
            return Err(Error::InvalidArgument);
        };
        Ok(end.pipe().capacity())
    }

    /// Resize a pipe's buffer, answering the capacity it became.
    ///
    /// `F_SETPIPE_SZ`'s operation.  The answer is the **resulting** capacity
    /// rather than zero, because the ring rounds a request to a power of two
    /// and clamps it: a caller that asked for 5000 and was given 8192 must be
    /// told 8192, or its next `F_GETPIPE_SZ` is the only way to learn what it
    /// got.
    pub fn set_pipe_capacity_at(
        &self,
        descriptor: usize,
        capacity: usize,
        caller: Option<u32>,
    ) -> Result<usize> {
        let slot = self.slot_of(descriptor, caller)?;
        if self.descriptor_rights[slot] & (rights::HANDLE_RIGHT_READ | rights::HANDLE_RIGHT_WRITE)
            == 0
        {
            return Err(Error::PermissionDenied);
        }
        let Descriptor::Pipe { end, .. } = self
            .descriptors
            .get(slot)
            .and_then(|cell| cell.as_ref())
            .ok_or(Error::InvalidArgument)?
        else {
            return Err(Error::InvalidArgument);
        };
        let pipe = end.pipe();
        pipe.resize(capacity)?;
        Ok(pipe.capacity())
    }
}
