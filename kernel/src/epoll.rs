//! kernel/src/epoll.rs
//!
//! An interest list, and the table that fans a wake out to it.
//!
//! ## What this module is for
//!
//! Every waitable object carries a `WaitKey`, and the wake that fires names the
//! object.  An `epoll_wait` parks on **many** objects at once, so the
//! instance parks on its **own** key, and what this module supplies is the step
//! in between: an object's wake reaches every instance registered for it.
//!
//! ## The two halves
//!
//! The [`Epoll`] object is the interest list and the instance's own key; the
//! registration table below is keyed by **object** key and answers "which
//! instances care about this one".  [`fire`] walks one object's registrations
//! and wakes each instance's key; [`notify`] is that beside the keyed wake
//! itself, because a wake site that called only one half would leave either
//! the parked reader or the parked waiter unreleased.  The table is a short
//! `Vec` scanned linearly, and the cost is the fan-in the instances asked
//! for.

use core::sync::atomic::AtomicUsize;
use core::sync::atomic::Ordering;

use alloc::sync::Arc;
#[cfg(test)]
use alloc::vec;
use alloc::vec::Vec;

use sync::Mutex;

use crate::scheduler::task::WaitKey;

/// One descriptor an instance is interested in.
///
/// The kernel never reads `data`: it is the caller's own word, carried from
/// the `epoll_ctl` that set it to the `epoll_wait` that reports it, the same
/// carriage a signal's payload gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Interest {
    /// The descriptor the interest names, in the process that added it.
    pub descriptor: usize,
    /// The process whose table that number belongs to.
    ///
    /// A fork shares the instance's `Arc`, so the process that waits need
    /// not be the one that added the interest.  Translating the number in
    /// the waiter's table would name a different descriptor, or none.
    pub caller: Option<u32>,
    /// The events asked for, the ABI's own bits.
    pub events: u32,
    /// One word the caller chose, and the kernel never reads.
    pub data: u64,
    /// The key of the object the descriptor names, taken at `epoll_ctl`.
    ///
    /// The registration is keyed by the object, and the scan is the one
    /// moment that learns the object is gone: a descriptor answering
    /// `POLL_ERR` has its entry dropped here and its registration taken
    /// back through this key, because a descriptor number a later open
    /// reuses is a stranger and must not inherit it.  `None` is a
    /// descriptor whose readiness never changes, which is registered under
    /// no key because there is nothing to fan out to.
    pub object: Option<WaitKey>,
    /// Which end of a pipe this interest watches, or `None` for non-pipe
    /// objects.  Both ends of one pipe share a `WaitKey`, so inherited
    /// object-key lookups use this to avoid matching the opposite end.
    pub pipe_end: Option<crate::pipe::Kind>,
}

impl Interest {
    fn same_object(&self, object: Option<WaitKey>, pipe_end: Option<crate::pipe::Kind>) -> bool {
        object.is_some() && self.object == object && self.pipe_end == pipe_end
    }
}

/// What a wake needs to know about an instance: the key its waits park on, and
/// the count of wakes it has been sent.
///
/// The count is what lets a scan run **outside** the scheduler's lock.  A wait
/// reads it, scans, and parks only if it has not moved, with that last
/// comparison made under the lock every wake takes.  A wake moves the count
/// before it takes the lock, so it is either seen by the comparison or finds
/// the task already parked; there is no third order.
#[derive(Debug, Clone)]
pub struct Instance {
    key: WaitKey,
    wakes: Arc<AtomicUsize>,
}

impl Instance {
    fn new() -> Instance {
        Instance {
            key: WaitKey::issue(),
            wakes: Arc::new(AtomicUsize::new(0)),
        }
    }

    /// What a wait on this instance is filed under.
    pub fn key(&self) -> WaitKey {
        self.key
    }

    /// Record a wake, before the keyed wake itself is made.
    pub fn note_wake(&self) {
        self.wakes.fetch_add(1, Ordering::AcqRel);
    }

    fn wakes(&self) -> usize {
        self.wakes.load(Ordering::Acquire)
    }
}

/// An epoll instance: an interest list and the key its waits park on.
pub struct Epoll {
    /// What this instance is interested in, in the order it was added.
    interest: Mutex<Vec<Interest>>,
    /// What a wait on this instance is filed under, and its count of wakes.
    instance: Instance,
}

impl Epoll {
    /// An instance with an empty interest list.
    pub fn new() -> Epoll {
        Epoll {
            interest: Mutex::new(Vec::new()),
            instance: Instance::new(),
        }
    }

    /// What a wait on this instance is filed under.
    pub fn key(&self) -> WaitKey {
        self.instance.key
    }

    /// The handle a registration keeps, which is what a wake reaches through.
    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    /// How many wakes this instance has been sent, read before a scan and
    /// compared again before a park.
    pub fn wakes(&self) -> usize {
        self.instance.wakes()
    }

    /// Wake whatever waits on this instance, counting the wake first.
    pub fn wake(&self) -> usize {
        self.instance.note_wake();
        crate::scheduler::wake_object(self.key(), usize::MAX)
    }

    /// Add one interest, or answer `false` when `(caller, descriptor)` is
    /// already in the list.
    pub fn add(&self, interest: Interest) -> bool {
        let mut list = self.interest.lock();
        if list
            .iter()
            .any(|held| held.descriptor == interest.descriptor && held.caller == interest.caller)
        {
            return false;
        }
        list.push(interest);
        true
    }

    /// Change one interest's events, data and object key, returning the
    /// previous object key (`Some(old_object)`) when found or `None` when
    /// neither `(caller, descriptor)` nor an inherited entry with the same
    /// non-empty `object` key is in the list.
    pub fn modify(&self, interest: Interest) -> Option<Option<WaitKey>> {
        let mut list = self.interest.lock();
        let position = list
            .iter()
            .position(|held| {
                held.descriptor == interest.descriptor && held.caller == interest.caller
            })
            .or_else(|| {
                list.iter()
                    .position(|held| held.same_object(interest.object, interest.pipe_end))
            })?;
        let held = &mut list[position];
        let previous_object = held.object;
        held.descriptor = interest.descriptor;
        held.caller = interest.caller;
        held.events = interest.events;
        held.data = interest.data;
        held.object = interest.object;
        held.pipe_end = interest.pipe_end;
        Some(previous_object)
    }

    /// Take one interest out for `(caller, descriptor)`, or for an inherited
    /// descriptor pointing at the same underlying `object` key, answering the
    /// entry that went.
    ///
    /// The whole entry, and not a `bool`, because the caller that removes
    /// it owes the registration table the same removal, and the object key
    /// the registration is filed under travels with the entry.
    pub fn remove(
        &self,
        descriptor: usize,
        caller: Option<u32>,
        object: Option<WaitKey>,
        pipe_end: Option<crate::pipe::Kind>,
    ) -> Option<Interest> {
        let mut list = self.interest.lock();
        let position = list
            .iter()
            .position(|held| held.descriptor == descriptor && held.caller == caller)
            .or_else(|| {
                list.iter()
                    .position(|held| held.same_object(object, pipe_end))
            })?;
        Some(list.remove(position))
    }

    /// A copy of the interest list, for a scan that must not hold this lock.
    ///
    /// The scan takes the tables' lock for each readiness question, and the
    /// order is always this module's first, so the scan reads a copy and
    /// answers, and nothing holds this lock across a question.
    pub fn interest(&self) -> Vec<Interest> {
        self.interest.lock().clone()
    }
}

impl Default for Epoll {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Epoll {
    fn drop(&mut self) {
        // The instance is gone, and a registration that outlives it is a
        // wake to nobody: a lookup every later fire pays for and an answer
        // nothing receives.  The table's own accounting, run from the
        // object's death, the way an exit releases the descriptors it owns.
        unregister_instance(self.instance.key);
    }
}

/// Which instances are registered on which objects, keyed by object key.
///
/// A `Vec` of pairs, scanned linearly: the fan-in this table serves is one
/// instance's list, not a directory's, and the scan is the cost of the
/// lookup.  When it outgrows that, the change is inside this module and
/// nothing above it moves.
static REGISTRATIONS: Mutex<Vec<(WaitKey, Vec<Instance>)>> = Mutex::new(Vec::new());

/// Register `instance` as interested in `object`.
///
/// A second registration of the same pair is nothing: the wake reaches the
/// instance once either way, and a list of duplicates would only make the
/// walk answer the same wake twice.
pub fn register(object: WaitKey, instance: &Instance) {
    let mut table = REGISTRATIONS.lock();
    let row = match table.iter_mut().find(|(held, _)| *held == object) {
        Some(row) => row,
        None => {
            table.push((object, Vec::new()));
            table.last_mut().unwrap()
        }
    };
    if !row.1.iter().any(|held| held.key == instance.key) {
        row.1.push(instance.clone());
    }
}

/// Take one instance's registration for one object back.
pub fn unregister(object: WaitKey, instance: WaitKey) {
    let mut table = REGISTRATIONS.lock();
    let Some(row) = table.iter_mut().find(|(held, _)| *held == object) else {
        return;
    };
    row.1.retain(|held| held.key != instance);
    // A row with no instances left is the same dead weight: an object key
    // that would be scanned on every fire and answer nothing for ever.
    if row.1.is_empty() {
        let position = table.iter().position(|(held, _)| *held == object);
        if let Some(position) = position {
            table.remove(position);
        }
    }
}

/// Take every registration an instance holds back, from wherever they are.
pub fn unregister_instance(instance: WaitKey) {
    let mut table = REGISTRATIONS.lock();
    for row in table.iter_mut() {
        row.1.retain(|held| held.key != instance);
    }
    table.retain(|(_, instances)| !instances.is_empty());
}

/// Wake every instance registered on `object`, answering the fan-out's
/// width.
///
/// One wake per instance: the instance's key is what its `epoll_wait` parks
/// on, and the retried call re-scans, so a wake that names an instance whose
/// interest is not ready is a spurious wakeup the scan absorbs, the same
/// contract a pipe's re-check keeps.  The answer is how many instances the
/// wake reached **for**, and not how many tasks moved: an instance mid-scan
/// on another CPU is woken without appearing in the table, and how many
/// tasks moved is [`crate::scheduler::wake_object`]'s own answer.
///
/// The caller sends an inter-processor interrupt after this when the answer
/// is non-zero, for the reason `wake_blocked`'s callers do: an instance
/// parked on another CPU is woken in the table but that CPU has to be told
/// to look.
pub fn fire(object: WaitKey) -> usize {
    let instances = registered(object);
    for instance in instances.iter() {
        instance.note_wake();
        crate::scheduler::wake_object(instance.key, usize::MAX);
    }
    instances.len()
}

/// Which instances are registered on `object`, without waking any.
///
/// The lookup [`fire`] is built on, named for the one caller that must not
/// use `fire`: the expiry pass runs with the scheduler's lock already held,
/// and `fire`'s wake would take that lock again.  It takes the instance
/// list and wakes them itself, on the scheduler it already holds, and it owes
/// each the same [`Instance::note_wake`] first.
pub fn registered(object: WaitKey) -> Vec<Instance> {
    REGISTRATIONS
        .lock()
        .iter()
        .find(|(held, _)| *held == object)
        .map(|(_, instances)| instances.clone())
        .unwrap_or_default()
}

/// Wake what parks on `object`, and fan the wake out to its instances.
///
/// The one call a wake site makes, and the reason it is one: a site that
/// called [`crate::scheduler::wake_object`] and [`fire`] separately could
/// call one and forget the other, and the half it forgot is a reader or a
/// waiter that sleeps through the state change it was waiting for.  The
/// answer is the keyed wake's count plus the fan-out's width, and zero
/// means nobody was waiting on either path.
pub fn notify(object: WaitKey) -> usize {
    let keyed = crate::scheduler::wake_object(object, usize::MAX);
    let fanned = fire(object);
    keyed + fanned
}

/// An object is gone: wake its instances once, and take its rows back.
///
/// This is the rule at the close of a registered object: the wake
/// that means **gone**: the instances re-scan, find the descriptor answered
/// `POLL_ERR`, and drop the interest entry themselves, because a descriptor
/// number a later open reuses is a stranger and must not inherit a
/// registration it did not make.  The rows go here rather than at the scan,
/// because the object's death is the one moment that knows the key.
pub fn close_registrations(object: WaitKey) -> usize {
    let woken = fire(object);
    let mut table = REGISTRATIONS.lock();
    table.retain(|(held, _)| *held != object);
    woken
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two instances registered on one object are both woken by one fire.
    #[test]
    fn one_fire_reaches_every_instance_registered() {
        let pipe = crate::pipe::Pipe::new(64);
        let first = Epoll::new();
        let second = Epoll::new();
        register(pipe.key(), first.instance());
        register(pipe.key(), second.instance());

        assert_eq!(fire(pipe.key()), 2, "the wake reached for both");
        // The answer is the width, the registrations, and not how many tasks
        // moved: a second fire fans out to the same two instances whether
        // they were parked or not, and a parked one absorbs the spurious
        // wake in its re-scan.
        assert_eq!(fire(pipe.key()), 2, "the width is the registrations");
    }

    /// An unregistered object's fire answers zero, and unregistering one
    /// instance leaves the other reachable.
    #[test]
    fn unregistering_takes_one_instance_off_the_wake() {
        let pipe = crate::pipe::Pipe::new(64);
        let first = Epoll::new();
        let second = Epoll::new();
        register(pipe.key(), first.instance());
        register(pipe.key(), second.instance());
        unregister(pipe.key(), first.key());

        assert_eq!(fire(pipe.key()), 1, "the remaining instance woke");
        // And an object nobody registered costs one lookup and wakes nobody.
        let stranger = crate::pipe::Pipe::new(64);
        assert_eq!(fire(stranger.key()), 0);
    }

    /// An instance that dies takes every registration it holds with it.
    #[test]
    fn a_dropped_instance_leaves_no_registration_behind() {
        let pipe = crate::pipe::Pipe::new(64);
        let instance = Epoll::new();
        register(pipe.key(), instance.instance());
        assert_eq!(fire(pipe.key()), 1, "reachable while it lives");
        drop(instance);

        assert_eq!(fire(pipe.key()), 0, "nothing to wake, and no row");
    }

    /// An object whose registrations are closed wakes its instances once and
    /// leaves no row, which is the wake that means gone.
    #[test]
    fn closing_an_object_fires_its_instances_and_takes_its_rows_back() {
        let pipe = crate::pipe::Pipe::new(64);
        let instance = Epoll::new();
        register(pipe.key(), instance.instance());

        assert_eq!(close_registrations(pipe.key()), 1);
        assert_eq!(fire(pipe.key()), 0, "the rows are gone");
    }

    /// The interest list keeps the caller's order, refuses a second entry
    /// for one descriptor, and answers the changes a modify and a remove
    /// make.
    #[test]
    fn an_interest_list_adds_once_changes_and_removes() {
        let instance = Epoll::new();
        let first = Interest {
            descriptor: 3,
            caller: None,
            events: 1,
            data: 0x41,
            object: None,
            pipe_end: None,
        };
        let second = Interest {
            descriptor: 4,
            caller: None,
            events: 4,
            data: 0x42,
            object: None,
            pipe_end: None,
        };
        assert!(instance.add(first), "the first add lands");
        assert!(!instance.add(first), "a second add for one fd is a refusal");
        assert!(instance.add(second));
        assert_eq!(
            instance.interest(),
            vec![first, second],
            "the order the caller added, kept"
        );

        let changed = Interest {
            descriptor: 3,
            caller: None,
            events: 4,
            data: 0x43,
            object: None,
            pipe_end: None,
        };
        assert_eq!(instance.modify(changed), Some(None));
        assert_eq!(
            instance.modify(first),
            Some(None),
            "a modify names the descriptor"
        );
        assert_eq!(instance.interest(), vec![first, second]);
        assert!(
            instance
                .modify(Interest {
                    descriptor: 9,
                    caller: None,
                    events: 1,
                    data: 0,
                    object: None,
                    pipe_end: None,
                })
                .is_none(),
            "a modify of a descriptor the list does not hold refuses"
        );

        assert!(instance.remove(3, None, None, None).is_some());
        assert!(
            instance.remove(3, None, None, None).is_none(),
            "a second remove finds nothing"
        );
        assert_eq!(instance.interest(), vec![second]);
    }

    #[test]
    fn interests_are_scoped_by_caller_and_modify_reports_replaced_object() {
        let pipe_a = crate::pipe::Pipe::new(64);
        let pipe_b = crate::pipe::Pipe::new(64);
        let instance = Epoll::new();
        let parent_entry = Interest {
            descriptor: 3,
            caller: Some(10),
            events: 1,
            data: 100,
            object: Some(pipe_a.key()),
            pipe_end: Some(crate::pipe::Kind::Read),
        };
        let child_entry = Interest {
            descriptor: 3,
            caller: Some(11),
            events: 1,
            data: 200,
            object: Some(pipe_b.key()),
            pipe_end: Some(crate::pipe::Kind::Read),
        };
        assert!(instance.add(parent_entry));
        assert!(instance.add(child_entry));

        let updated_parent = Interest {
            object: Some(pipe_b.key()),
            ..parent_entry
        };
        assert_eq!(instance.modify(updated_parent), Some(Some(pipe_a.key())));
        assert_eq!(instance.remove(3, Some(11), None, None), Some(child_entry));
        assert_eq!(instance.interest(), vec![updated_parent]);

        let other_key = crate::pipe::Pipe::new(64).key();
        assert!(
            instance
                .modify(Interest {
                    descriptor: 3,
                    caller: Some(99),
                    events: 2,
                    data: 300,
                    object: Some(other_key),
                    pipe_end: Some(crate::pipe::Kind::Read),
                })
                .is_none(),
            "different underlying object must not modify parent's interest"
        );
        assert!(
            instance
                .modify(Interest {
                    descriptor: 3,
                    caller: Some(16),
                    events: 2,
                    data: 300,
                    object: Some(pipe_b.key()),
                    pipe_end: Some(crate::pipe::Kind::Write),
                })
                .is_none(),
            "opposite pipe end must not match read-end interest"
        );
        let child_modified = Interest {
            descriptor: 7,
            caller: Some(16),
            events: 2,
            data: 300,
            object: Some(pipe_b.key()),
            pipe_end: Some(crate::pipe::Kind::Read),
        };
        assert_eq!(
            instance.modify(child_modified),
            Some(Some(pipe_b.key())),
            "forked child holding the same underlying object may modify it"
        );
        assert!(
            instance
                .remove(7, Some(99), Some(other_key), Some(crate::pipe::Kind::Read))
                .is_none(),
            "different underlying object must not remove parent's interest"
        );
        assert_eq!(
            instance.remove(
                7,
                Some(16),
                Some(pipe_b.key()),
                Some(crate::pipe::Kind::Read)
            ),
            Some(child_modified),
            "forked child holding the same underlying object may remove it"
        );
    }

    /// `notify` is the keyed wake and the fan-out in one call, and its
    /// answer is the sum.
    ///
    /// The keyed half is [`crate::scheduler::wake_object`]'s own behaviour
    /// and the scheduler's tests hold it; this test holds the sum's two
    /// halves on a host, where no scheduler is installed and the keyed half
    /// answers zero: the fan-out's width is what the answer gains, and a
    /// boot is where the two halves are seen moving together.
    #[test]
    fn notify_answers_the_keyed_wake_plus_the_fan_out() {
        let pipe = crate::pipe::Pipe::new(64);
        let instance = Epoll::new();

        // Nobody registered: the keyed wake has no scheduler to wake on a
        // host and the fan-out has nobody to fan to, so the answer is zero.
        assert_eq!(notify(pipe.key()), 0);

        register(pipe.key(), instance.instance());
        assert_eq!(
            notify(pipe.key()),
            1,
            "the fan-out's width, added to the keyed wake's count"
        );
    }

    /// A wake moves the instance's count whether or not anything was parked,
    /// which is what a wait that scanned before the wake compares against.
    #[test]
    fn a_wake_is_counted_for_the_wait_that_has_not_parked_yet() {
        let pipe = crate::pipe::Pipe::new(64);
        let instance = Epoll::new();
        register(pipe.key(), instance.instance());

        let before = instance.wakes();
        fire(pipe.key());
        assert_ne!(instance.wakes(), before, "the fan-out counts");

        let before = instance.wakes();
        instance.wake();
        assert_ne!(instance.wakes(), before, "and so does a changed list");

        let stranger = crate::pipe::Pipe::new(64);
        let before = instance.wakes();
        fire(stranger.key());
        assert_eq!(instance.wakes(), before, "another object's wake does not");
    }
}
