//! kernel/src/scheduler/core/wait.rs
//!
//! The two ways a task stops being runnable, and the wakes that undo them.
//!
//! A sleep waits for the clock and a block waits for another task; the state a
//! task carries says which, and the difference is what ends the wait.  Folding
//! them together would mean inventing a deadline for a wait that has none.
//!
//! The frame is saved **here**, not by a later `schedule`.  A task that stops
//! must resume where it asked to, and the only copy of that position is the
//! trap frame the call arrived in.  Leaving the save to whichever scheduling
//! call happens next worked only while a call always happened: with every task
//! asleep the boot idles instead, and the task then woke at whatever position
//! its context last held.

use arch::Context;

use super::Scheduler;
use crate::scheduler::task::State;
use crate::scheduler::task::WaitKey;
use crate::scheduler::task::WaitKeyKind;
use crate::scheduler::task::WaitReason;

impl Scheduler {
    /// Put the current task to sleep until the machine's counter reads `until`.
    ///
    /// It records a deadline and takes the current task out of the rotation.
    /// It does **not** switch: the caller is a call handler, and the frame it
    /// holds belongs to the program that just asked.  The switch happens when
    /// the handler answers `Exit`-shaped, which is what `process::serve` does
    /// for `Sleep`, and the scheduler then picks the next runnable task.
    ///
    /// A duration is what a program asks for and a deadline is what a scheduler
    /// compares.  Converting once, here, keeps every comparison in one clock:
    /// the machine's counter, whose rate the caller measured.
    pub fn sleep_until(&mut self, cpu: usize, until: u64, frame: &Context) {
        if let Some(index) = self.running.get(cpu).copied().flatten()
            && let Some(task) = self.tasks.get_mut(index)
        {
            // The frame is saved **here**, not by a later `schedule`.
            //
            // A task that sleeps must resume where it asked to, and the only
            // copy of that position is the trap frame the call arrived in.
            // Leaving the save to whichever scheduling call happens next worked
            // only while a call always happened: with every task asleep the
            // boot idles instead, and the task then woke at whatever position
            // its context last held, the first version resumed program 2 at
            // its `Sleep` every time, printing the same line forever.
            task.context = *frame;
            task.state = State::Sleeping { until };
            task.wait_reason = WaitReason::Sleep { until };
        }
    }

    /// Wake every task whose deadline has passed, answering how many woke.
    ///
    /// Called from the timer's interrupt, before the scheduler is asked for the
    /// next task, a task that slept past its deadline is runnable *now*, and a
    /// pass that ran first would find nothing to do and stop the machine with
    /// work left.
    pub fn wake_expired(&mut self, now: u64) -> usize {
        let mut woken = 0;
        for index in 0..self.tasks.len() {
            // One walk for both states.  A `Waiting` task with no deadline is
            // not expired by anything the clock says, and a `Waiting` one with
            // a deadline is the same comparison a `Sleeping` one gets: the
            // timer does not care which kind of wait it ended, and giving it a
            // second walk or a second state would be the same answer written
            // twice.
            let deadline = match self.tasks[index].state {
                State::Sleeping { until } => Some(until),
                State::Waiting { deadline, .. } => deadline,
                _ => None,
            };
            let Some(until) = deadline else {
                continue;
            };
            if now < until {
                continue;
            }
            // The expiry is the object's state change too, when the wait was
            // parked on one: a timer's deadline passing is the fact an
            // instance registered on it is waiting to learn, so the fan-out
            // runs from here.  The instances are taken **without** waking
            // them through `fire`, because this pass holds the scheduler's
            // lock and `fire`'s wake would take it again; the wake is
            // `wake_key` on the scheduler this pass already holds.
            let object = match self.tasks[index].state {
                State::Waiting {
                    key: WaitKeyKind::Object(object),
                    ..
                } => Some(object),
                _ => None,
            };
            self.tasks[index].state = State::Runnable;
            self.tasks[index].wait_reason = WaitReason::None;
            woken += 1;
            if let Some(object) = object {
                for instance in crate::epoll::registered(object) {
                    instance.note_wake();
                    self.wake_key(WaitKeyKind::Object(instance.key()), usize::MAX);
                }
            }
        }
        woken
    }

    /// Park the current task until another task wakes it.
    ///
    /// The frame is saved here for the reason `sleep_until` gives: the position
    /// to resume at exists only in the trap frame the call arrived in, and a
    /// blocked task has no later scheduling call to rely on.
    ///
    /// ## The saved resume points back at the call
    ///
    /// A trap leaves `ELR_EL1` at the instruction **after** the `svc`, which
    /// is what an answered call wants: the handler wrote the answer and the
    /// program continues.  A **parked** call was not answered, its handler
    /// found the wait real and is leaving it for a wake, so resuming after
    /// the call would skip it, and the program would continue with whatever its
    /// answer register held from the call before.  The wake is what retries the
    /// call, and that is only true if the saved position is the call itself.
    ///
    /// This lives **here**, in the park, rather than at every caller: the
    /// rewind is part of what parking means, and a caller that had to remember
    /// it would be a caller that could forget.  The first attempt did put it at
    /// the callers and rewound the wrong copy, `task.context = *frame` had
    /// already copied the frame, so the saved position kept pointing past the
    /// call and the wait never resumed.
    pub fn block(&mut self, cpu: usize, frame: &Context) {
        self.block_with_reason(cpu, frame, WaitReason::None);
    }

    /// Park the current task with the reason a query reports.
    ///
    /// The reason is cleared by every wake back to `Runnable`, so it names
    /// only the wait that is actually in flight.
    pub(crate) fn block_with_reason(&mut self, cpu: usize, frame: &Context, reason: WaitReason) {
        if let Some(task) = self.running.get(cpu).copied().flatten()
            && let Some(task) = self.tasks.get_mut(task)
        {
            task.context = *frame;
            arch::restart_the_call(&mut task.context);
            task.state = State::Blocked;
            task.wait_reason = reason;
        }
    }

    /// Park the current task unless `recheck` answers its wait's question now.
    ///
    /// `Some(answer)` means the fact the task was about to wait for has already
    /// arrived: the task is left runnable and the answer comes back for the
    /// caller to hand the program.  `None` means the wait is real, and the task
    /// is parked here, frame and all, for a wake to end.
    ///
    /// The sequencing with [`Self::wake_blocked`] is the reason this exists.
    /// A caller that checks a fact, then parks, has a gap between the two, and
    /// on a machine with two CPUs the wake can fire inside it, the task then
    /// parks **after** the wake it was waiting for, and nothing will ever wake
    /// it.  The caller of this method holds the same lock
    /// [`Self::wake_blocked`]
    /// takes while `recheck` runs and the state is written, which leaves the
    /// wake and the park exactly two orders: the fact arrived first and the
    /// re-check sees it, or the task is in the blocked set before the wake
    /// looks.  The gap is gone, not narrowed.
    pub fn block_unless<T>(
        &mut self,
        cpu: usize,
        frame: &Context,
        recheck: impl FnOnce() -> Option<T>,
    ) -> Option<T> {
        let answer = recheck();
        if answer.is_none() {
            self.block(cpu, frame);
        }
        answer
    }

    /// Park the current task until one of its children exits, unless one has.
    ///
    /// The wait `WaitProcess` makes, written with the same discipline as
    /// [`Self::block_unless`] and for the same reason: the caller's own check
    /// (has a child finished?) and the park have a gap, and on a machine with
    /// two CPUs a child's exit can fire inside it, waking a blocked set that
    /// does not hold the waiter yet.  The re-check reads the child exits under
    /// the same lock, so a child that died while the call was deciding to wait
    /// answers the call at once, and one that dies after finds the task in the
    /// blocked set.
    ///
    /// The answer is a [`PidWait`] like the named wait's: `Ended(status)` is
    /// the first child to exit, consumed here; `NotYet` is a living child and
    /// the caller parked; `NoSuchProcess` is no child to wait for at all, so a
    /// caller with none is told rather than parked for ever.
    pub fn block_unless_exit(&mut self, cpu: usize, frame: &Context) -> PidWait {
        let Some(caller) = self.current_pid(cpu) else {
            return PidWait::NoSuchProcess;
        };
        if let Some(status) = self.first_child_exit(caller) {
            return PidWait::Ended(status);
        }
        if !self.has_living_child(caller) {
            return PidWait::NoSuchProcess;
        }
        self.block_with_reason(cpu, frame, WaitReason::Exit);
        PidWait::NotYet
    }

    /// Consume the first unreported finished child of `caller`, by exit order.
    ///
    /// "First" is the child that exited first, recorded on the task when the
    /// main thread's status was stored, not the first slot in the table: a
    /// task vector ordered by admission would answer a later child before an
    /// earlier one whenever the earlier one was forked second.  The status is
    /// marked reported as it is read, so an anonymous wait reaps the zombie
    /// exactly as the named one does.
    fn first_child_exit(&mut self, caller: u32) -> Option<usize> {
        let index = self
            .tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| {
                Self::is_child_of(caller, task) && task.status.is_some() && !task.status_reported
            })
            .min_by_key(|(index, task)| (task.exit_order, *index))
            .map(|(index, _)| index)?;
        let task = self.tasks.get_mut(index)?;
        task.status_reported = true;
        task.status
    }

    /// Park the current task until the named process `pid` exits, unless it has.
    ///
    /// `WaitProcessOf`'s park, with the same lock discipline as
    /// [`Self::block_unless_exit`]: the lookup and the park are one critical
    /// section, so the target's exit either happened before the lookup saw it
    /// or finds the waiter already in the blocked set.  The named wait is by
    /// pid across the tree; only a main thread naming its own pid is refused,
    /// because that would be a task parking on itself.
    ///
    /// Answers a [`PidWait`], because the three outcomes are genuinely
    /// different and a caller that folded any two of them together would be
    /// wrong:
    ///
    /// - the process ended, with its status;
    /// - no unreported process has that pid, a fact to report, not a reason to
    ///   wait;
    /// - it exists and has not ended, which is the one case that parks.
    pub fn block_unless_pid(&mut self, cpu: usize, frame: &Context, pid: u32) -> PidWait {
        // The main thread cannot wait on its own process; that would be a task
        // parking on itself.  A spawned thread of the same process may, which
        // is how `apps/init` proves its pages outlive its main thread.
        if let Some((caller_pid, caller_tid)) = self
            .running
            .get(cpu)
            .copied()
            .flatten()
            .and_then(|index| self.tasks.get(index))
            .map(|task| (task.pid, task.tid))
            && caller_pid == pid
            && caller_tid == caller_pid
        {
            return PidWait::NoSuchProcess;
        }
        let answer = self.consume_exit_status(pid);
        if matches!(answer, PidWait::NotYet) {
            self.block_with_reason(cpu, frame, WaitReason::Process(pid));
        }
        answer
    }

    /// Park the current task until spawned thread `tid` ends, unless it has.
    ///
    /// `WaitThread`'s park, with the same lock discipline as the process
    /// waits: the status lookup, the consumption and the park are one critical
    /// section, so the thread's exit either answers at once or finds the
    /// waiter already blocked.  The target must be a non-main thread of the
    /// caller's own process that is not the caller itself; the caller's own
    /// pid or tid is `InvalidArgument`, another process's thread or an
    /// already consumed tid is `NoSuchProcess`.
    pub fn block_unless_thread(&mut self, cpu: usize, frame: &Context, tid: u32) -> ThreadWait {
        let Some((caller_pid, caller_tid)) = self
            .running
            .get(cpu)
            .copied()
            .flatten()
            .and_then(|index| self.tasks.get(index))
            .map(|task| (task.pid, task.tid))
        else {
            return ThreadWait::NoSuchProcess;
        };
        if tid == caller_pid || tid == caller_tid {
            return ThreadWait::InvalidArgument;
        }
        let Some(index) = self.tasks.iter().position(|task| {
            task.pid == caller_pid
                && task.tid == tid
                && task.tid != task.pid
                && task.tid != caller_tid
        }) else {
            return ThreadWait::NoSuchProcess;
        };
        if self.tasks[index].status_reported {
            return ThreadWait::NoSuchProcess;
        }
        match self.tasks[index].status {
            Some(status) => {
                self.tasks[index].status_reported = true;
                ThreadWait::Ended(status)
            }
            None if self.tasks[index].state == State::Finished => ThreadWait::NoSuchProcess,
            None => {
                self.block_with_reason(cpu, frame, WaitReason::Thread(tid));
                ThreadWait::NotYet
            }
        }
    }

    /// Consume the exit status of `pid`, if a wait for that process may take it.
    ///
    /// The named wait is by pid across the tree, as it has always been: the
    /// boot's pipe reader waits for the writer it is not a child of, and a
    /// spawned thread waits for its own process's main thread.  The anonymous
    /// wait is the one scoped to the caller's children.
    ///
    /// The **main thread's** status, which is `tid == pid`: a spawned thread
    /// that exits finishes its task and leaves `status` `None`, so a search
    /// that did not exclude it would find the sibling first, answer `NotYet`,
    /// and park a waiter beside a process whose main thread had already
    /// finished.
    pub(crate) fn consume_exit_status(&mut self, pid: u32) -> PidWait {
        let Some(index) = self
            .tasks
            .iter()
            .position(|task| task.pid == pid && task.tid == task.pid)
        else {
            return PidWait::NoSuchProcess;
        };
        if self.tasks[index].status_reported {
            return PidWait::NoSuchProcess;
        }
        match self.tasks[index].status {
            Some(status) => {
                self.tasks[index].status_reported = true;
                PidWait::Ended(status)
            }
            None => PidWait::NotYet,
        }
    }

    /// Queue a signal for `pid`, from `sender_pid`, and wake what waits.
    ///
    /// The target must exist, an unknown pid is `NotFound`, the answer a
    /// caller checks its own argument against, and a full ring is `Busy`,
    /// which is the target saying it is not consuming rather than the
    /// kernel losing what it was sent.  The wake is the pipe write's: the
    /// waiter retries under the wake, so a signal that arrives while the
    /// waiter is deciding to park finds the task in the blocked set.
    pub fn send_signal_to(
        &mut self,
        sender_pid: u32,
        pid: u32,
        signal: usize,
        payload: usize,
    ) -> Result<(), abi::Error> {
        // The sender is identified by its task, when one carries the number.
        // A kernel-internal caller with no task is allowed, which is the same
        // reading the mode checks give a context with no process.  A sender
        // with a task may signal only its own user, unless it is root.
        let sender_uid = self
            .tasks
            .iter()
            .find(|task| task.pid == sender_pid && task.tid == task.pid)
            .or_else(|| self.tasks.iter().find(|task| task.pid == sender_pid))
            .map(|task| task.user_id);
        let may_signal = |target_uid: u32| -> Result<(), abi::Error> {
            let Some(uid) = sender_uid else {
                return Ok(());
            };
            if uid != security::token::ROOT_USER_ID && uid != target_uid {
                return Err(abi::Error::PermissionDenied);
            }
            let subject = security::token::SecurityToken::for_caller(uid, 0).mac_type();
            let target = security::token::SecurityToken::for_caller(target_uid, 0).mac_type();
            security::mac::check_process(
                subject,
                target,
                security::mac::types::MAC_PERM_SIGNAL,
                uid,
            )
        };
        // `SIGKILL` is the one signal whose action is termination: it ends
        // the whole process and every thread of it, does not queue a record,
        // and is not subject to the ring's room or the target's mask.  A
        // process with no unfinished task is already gone, so a send to it is
        // `NotFound` rather than a record nobody will read.
        if signal == abi::process::SIGKILL {
            let target_uid = self
                .tasks
                .iter()
                .find(|task| task.pid == pid && task.state != State::Finished && !task.exiting)
                .map(|task| task.user_id)
                .ok_or(abi::Error::NotFound)?;
            may_signal(target_uid)?;
            for task in &mut self.tasks {
                if task.pid != pid || task.state == State::Finished || task.exiting {
                    continue;
                }
                task.termination = Some(abi::process::PROCESS_TERMINATED_STATUS);
                if task.state != State::Runnable && !matches!(task.state, State::Starting) {
                    task.state = State::Runnable;
                }
                task.wait_reason = WaitReason::None;
            }
            self.wake_blocked();
            self.wake_other_cpus_after_send();
            return Ok(());
        }
        // Signals belong to the process record keyed by `pid`, reachable as
        // long as any thread of the process is unfinished.
        let (target_uid, unblocked) = {
            let mut found_uid = None;
            let mut unblocked = false;
            for task in &self.tasks {
                if task.pid != pid || task.state == State::Finished || task.exiting {
                    continue;
                }
                if found_uid.is_none() {
                    found_uid = Some(task.user_id);
                }
                if task.signal_mask & (1 << signal) == 0 {
                    unblocked = true;
                }
            }
            (found_uid.ok_or(abi::Error::NotFound)?, unblocked)
        };
        may_signal(target_uid)?;
        let delivered = {
            let signals = self.signals.entry(pid).or_default();
            if unblocked && signals.handler_for(signal).is_some() && signals.delivery.is_none() {
                signals.delivery = Some(crate::scheduler::task::PendingSignal {
                    signal,
                    sender_pid,
                    payload,
                });
                true
            } else {
                signals.queue_signal(signal, sender_pid, payload)?;
                false
            }
        };
        if delivered {
            // Wake any blocked, waiting or sleeping task of the target process
            // so the handled signal runs at its next user-mode boundary.
            for task in &mut self.tasks {
                if task.pid != pid || task.state == State::Finished || task.exiting {
                    continue;
                }
                if matches!(
                    task.state,
                    State::Blocked | State::Waiting { .. } | State::Sleeping { .. }
                ) {
                    task.state = State::Runnable;
                    task.wait_reason = WaitReason::None;
                }
            }
        }
        self.wake_blocked();
        self.wake_other_cpus_after_send();
        Ok(())
    }

    /// Raise the inter-CPU line after a send changed a target's state.
    ///
    /// **A wake is a state change, and a parked CPU does not see one.**  The
    /// wait this ends is `wfe` on this tree's aarch64, and `wfe` returns for
    /// an event rather than for a memory write; the inter-CPU line is what
    /// sets one.  The pipe's write and close paths send it after their wake
    /// for exactly this reason.  This path, the one `WaitSignal` and
    /// `SigSuspend` park on, and the one that carries a handled signal to a
    /// program's own handler, did not, and a boot whose waiter was parked on
    /// another core ended at `a program waits for process N` with the record
    /// sitting unread in its ring.
    ///
    /// Sent whether or not a task was parked, because the target that needs
    /// it is usually the **running** one: a delivery or a termination is seen
    /// at the target's next scheduler entry, and a target spinning in ring 3
    /// has no entry until an interrupt reaches its CPU.  The tick would be
    /// that interrupt, except this tree's own history records a started core
    /// whose timer expires without its PPI ever reaching the distributor.
    /// Conditional on a parked task, the line a running target needed was
    /// never raised.
    fn wake_other_cpus_after_send(&self) {
        #[cfg(target_os = "none")]
        // SAFETY: the boot's own inter-CPU line, installed before any program
        // ran.
        unsafe {
            arch::send_ipi_to_others()
        };
    }

    /// Take this task's oldest pending signal, or park it until one arrives.
    ///
    /// The same discipline as [`Self::block_unless_exit`]: the caller's own
    /// check, is a signal here?, and the park have a gap, and a signal
    /// sent inside that gap wakes the blocked set, which is why the send
    /// wakes.  The record travels as the three fields the ABI's
    /// `ProcessSignalRecord` carries.
    pub fn wait_signal_current(
        &mut self,
        cpu: usize,
        frame: &Context,
    ) -> Option<(usize, u32, usize)> {
        let (pid, mask) = self
            .running
            .get(cpu)
            .copied()
            .flatten()
            .and_then(|index| self.tasks.get(index))
            .map(|task| (task.pid, task.signal_mask))?;
        let answer = self
            .signals
            .get_mut(&pid)
            .and_then(|signals| signals.take_signal(mask))
            .map(|pending| (pending.signal, pending.sender_pid, pending.payload));
        if answer.is_none() {
            self.block_with_reason(cpu, frame, WaitReason::Signal);
        }
        answer
    }

    /// Move `descriptor` into `pid`'s handle mailbox, and wake the blocked
    /// set.
    ///
    ///
    /// The same shape a signal's send takes, and for the same reason: the
    /// peer may be parked in `ReceiveHandle`, the push is the state change
    /// that ends it, and a parked CPU does not see a state change without the
    /// inter-CPU line.  The error carries the descriptor **back**: a peer
    /// that does not exist is `NotFound`, a full mailbox is `WouldBlock`, and
    /// a move that failed must not lose the handle it was moving, which is
    /// the failure the sender's path puts back.
    ///
    /// A machine's method, and gated as one: the mailbox is task state a host
    /// build has no caller for, and a host that compiled it would be
    /// compiling a field no host process ever fills.
    #[cfg(target_os = "none")]
    pub(crate) fn send_handle_to(
        &mut self,
        donor_pid: u32,
        pid: u32,
        descriptor: crate::syscall::table::Descriptor,
        rights: u32,
    ) -> Result<(), (abi::Error, crate::syscall::table::Descriptor)> {
        // Enforce uid isolation: root may send handles to any live process,
        // while non-root callers may only send to processes sharing their uid.
        let donor_uid = self
            .tasks
            .iter()
            .find(|task| task.pid == donor_pid)
            .map(|task| task.user_id)
            .unwrap_or(security::token::ROOT_USER_ID);
        // The main thread's mailbox: the handle a process receives is the
        // process's, and a spawn that put it in a sibling's box would leave it
        // there, because only the main thread's `ReceiveHandle` reads.
        // Reject exiting or finished targets so no handle lands after
        // `release_descriptors_for` has already drained the mailbox.
        let Some(target) = self.tasks.iter_mut().find(|task| {
            task.pid == pid
                && task.tid == task.pid
                && task.state != State::Finished
                && !task.exiting
        }) else {
            return Err((abi::Error::NotFound, descriptor));
        };
        if donor_uid != security::token::ROOT_USER_ID && donor_uid != target.user_id {
            return Err((abi::Error::PermissionDenied, descriptor));
        }
        target.push_handle(descriptor, donor_pid, rights)?;
        self.wake_blocked();
        #[cfg(target_os = "none")]
        // SAFETY: the boot's own inter-CPU line, installed before any program
        // ran.  The same send the signal path makes, for the same reason.
        unsafe {
            arch::send_ipi_to_others()
        };
        Ok(())
    }

    /// Take this task's oldest moved handle, or park it until one arrives.
    ///
    /// The park is `block`'s, so the wake that ends it is a send's broadcast,
    /// and the retry is the call itself: a handle moved between the check and
    /// the park wakes the blocked set, which is why the send wakes.  A
    /// machine's method, for the reason `send_handle_to` states.
    #[cfg(target_os = "none")]
    pub(crate) fn receive_handle_current(
        &mut self,
        cpu: usize,
        frame: &Context,
    ) -> Option<(crate::syscall::table::Descriptor, u32, u32)> {
        let answer = self
            .running
            .get(cpu)
            .copied()
            .flatten()
            .and_then(|index| self.tasks.get_mut(index))
            .and_then(|task| task.take_handle());
        if answer.is_none() {
            self.block(cpu, frame);
        }
        answer
    }

    /// Take this task's oldest pending signal the mask names, or park it
    /// until one arrives.
    ///
    /// [`Self::wait_signal_current`]'s shape with the reader's own selection
    /// in place of the task's mask, for the reason `take_signal_in` gives.
    /// The park is `block`'s, so the wake that ends it is a send's broadcast,
    /// and a signal outside the mask that woke the task is a retry that finds
    /// nothing and parks again: the wake says *something arrived*, the mask
    /// says whether this reader takes it.
    pub fn wait_signal_in_current(
        &mut self,
        cpu: usize,
        frame: &Context,
        mask: u32,
    ) -> Option<(usize, u32, usize)> {
        let pid = self
            .running
            .get(cpu)
            .copied()
            .flatten()
            .and_then(|index| self.tasks.get(index))
            .map(|task| task.pid)?;
        let answer = self
            .signals
            .get_mut(&pid)
            .and_then(|signals| signals.take_signal_in(mask))
            .map(|pending| (pending.signal, pending.sender_pid, pending.payload));
        if answer.is_none() {
            self.block_with_reason(cpu, frame, WaitReason::Signal);
        }
        answer
    }

    /// Set the running task's signal mask, answering what it was.
    ///
    /// A mask bit is a signal's number: bit 10 blocks `SIGUSR1`.  The
    /// answer is the previous mask, which is what lets a caller put back
    /// what it found rather than what it assumed.
    pub fn set_signal_mask_current(&mut self, cpu: usize, mask: u32) -> u32 {
        let previous = self
            .running
            .get(cpu)
            .copied()
            .flatten()
            .and_then(|index| self.tasks.get(index))
            .map(|task| task.signal_mask)
            .unwrap_or(0);
        if let Some(index) = self.running.get(cpu).copied().flatten()
            && let Some(task) = self.tasks.get_mut(index)
        {
            task.signal_mask = mask;
        }
        previous
    }

    /// Take the running task's wait deadline, answering what was stored.
    ///
    /// The re-entry's half of the wait-deadline slot: the call that parked
    /// stored its conversion, and this is it coming back.  Taking clears,
    /// because a deadline answered once is a deadline answered.
    pub fn take_wait_deadline_current(&mut self, cpu: usize) -> Option<u64> {
        let index = self.running.get(cpu).copied().flatten()?;
        let task = self.tasks.get_mut(index)?;
        task.wait_until.take()
    }

    /// Store the running task's wait deadline, the first entry's conversion.
    pub fn store_wait_deadline_current(&mut self, cpu: usize, until: u64) {
        if let Some(index) = self.running.get(cpu).copied().flatten()
            && let Some(task) = self.tasks.get_mut(index)
        {
            task.wait_until = Some(until);
        }
    }

    /// Clear the running task's wait deadline, the answering path's take.
    pub fn clear_wait_deadline_current(&mut self, cpu: usize) {
        if let Some(index) = self.running.get(cpu).copied().flatten()
            && let Some(task) = self.tasks.get_mut(index)
        {
            task.wait_until = None;
        }
    }

    /// Store the running task's byte-submit record, the first entry's half.
    ///
    /// The record is the re-entry's discriminator, so it is stored before the
    /// park and taken at the answering path, the same single-writer rule the
    /// wait deadline's slot keeps: the task's own CPU is the only writer
    /// while the task runs.
    #[cfg(target_os = "none")]
    pub(crate) fn store_submit_record_current(
        &mut self,
        cpu: usize,
        record: crate::scheduler::task::ServiceSubmit,
    ) {
        if let Some(index) = self.running.get(cpu).copied().flatten()
            && let Some(task) = self.tasks.get_mut(index)
        {
            task.service_submit = Some(record);
            task.service_submit_depth = task.saved_depth;
        }
    }

    /// Whether the running task holds an in-flight submit record owned by an
    /// outer signal nesting depth.
    #[cfg(target_os = "none")]
    pub(crate) fn has_outer_submit_record_current(&self, cpu: usize) -> bool {
        let Some(index) = self.running.get(cpu).copied().flatten() else {
            return false;
        };
        let Some(task) = self.tasks.get(index) else {
            return false;
        };
        task.service_submit.is_some() && task.service_submit_depth != task.saved_depth
    }

    /// Take the running task's byte-submit record, answering what was stored.
    ///
    /// Taking clears: a record answered once is a record answered, and a
    /// re-entry that parks again stores a fresh one.
    #[cfg(target_os = "none")]
    pub(crate) fn take_submit_record_current(
        &mut self,
        cpu: usize,
    ) -> Option<crate::scheduler::task::ServiceSubmit> {
        let index = self.running.get(cpu).copied().flatten()?;
        let task = self.tasks.get_mut(index)?;
        if task.service_submit_depth != task.saved_depth {
            return None;
        }
        task.service_submit.take()
    }

    /// Run the calling task's ring under `mask`, and answer an unblocked
    /// signal with the mask put back.
    ///
    /// The park is the subtlety: the wake resumes the **call**, so the retry
    /// re-enters with the same argument and cannot know what the mask was
    /// before the first entry.  The task's own slot carries it, set on the
    /// first entry, taken on the answering path, which is what makes the
    /// restore survive a park.
    pub fn sigsuspend_current(
        &mut self,
        cpu: usize,
        frame: &Context,
        mask: u32,
    ) -> Option<(usize, u32, usize)> {
        let index = self.running.get(cpu).copied().flatten()?;
        let pid = self.tasks.get(index).map(|task| task.pid)?;
        if self.tasks[index].suspend_interrupted {
            self.tasks[index].suspend_interrupted = false;
            if let Some(restore) = self.tasks[index].suspend_restore.take() {
                self.tasks[index].signal_mask = restore;
            }
            return Some((0, 0, 0));
        }
        if self.tasks[index].suspend_restore.is_none() {
            self.tasks[index].suspend_restore = Some(self.tasks[index].signal_mask);
        }
        self.tasks[index].signal_mask = mask;
        let answer = self.signals.entry(pid).or_default().take_signal(mask);
        if answer.is_some()
            && let Some(restore) = self.tasks[index].suspend_restore.take()
        {
            self.tasks[index].signal_mask = restore;
        }
        match answer {
            Some(pending) => Some((pending.signal, pending.sender_pid, pending.payload)),
            None => {
                self.block_with_reason(cpu, frame, WaitReason::Signal);
                None
            }
        }
    }

    /// Install or withdraw the running task's handler for one signal.
    ///
    /// The address is the program's own code, in its own space, the same
    /// trust an exception handler's install already extends, and the reason
    /// the address means nothing until the task's next install names it.
    pub fn set_signal_handler_current(
        &mut self,
        cpu: usize,
        signal: usize,
        action: usize,
        handler: usize,
    ) -> bool {
        let Some(index) = self.running.get(cpu).copied().flatten() else {
            return false;
        };
        let Some(pid) = self.tasks.get(index).map(|task| task.pid) else {
            return false;
        };
        if !abi::process::is_valid_process_signal(signal) || signal == abi::process::SIGKILL {
            return false;
        }
        let signals = self.signals.entry(pid).or_default();
        match action {
            0 => signals.set_handler(signal, None),
            1 if handler != 0 => signals.set_handler(signal, Some(handler)),
            _ => return false,
        }
        true
    }

    /// Wake every blocked task, answering how many.
    ///
    /// Every blocked task wakes, because a wait queue would record *which*
    /// task waits on *which* object, and this kernel has one blocking object
    /// and one blocked task in the boot that proves it.  Waking all of them is
    /// the correct behaviour for a pipe's reader and a writer, and several
    /// readers on one pipe may all make progress; it is wrong for anything
    /// that needs one exact waiter.  The queue
    /// arrives with the second such object; until then a wake that names its
    /// waiters would be a queue with one entry and a lookup.
    pub fn wake_blocked(&mut self) -> usize {
        let mut woken = 0;
        for task in &mut self.tasks {
            if task.state == State::Blocked {
                task.state = State::Runnable;
                task.wait_reason = WaitReason::None;
                woken += 1;
            }
        }
        woken
    }

    /// Park the current task on `key`, with an optional deadline.
    ///
    /// This is `block`'s counterpart for a wait whose wake has to name it, and
    /// it saves the frame for the same reason: the position to resume at exists
    /// only in the trap frame the call arrived in.
    ///
    /// Unlike `block`, this does **not** rewind the saved position to the call.
    /// A blocked call was left unanswered so its wake retries it; a futex wait
    /// returns to the program, which re-reads the word itself.  That is futex's
    /// contract and the reason the kernel never looks at the word again.
    pub fn wait_on(
        &mut self,
        cpu: usize,
        key: WaitKeyKind,
        deadline: Option<u64>,
        frame: &Context,
    ) {
        if let Some(task) = self.running.get(cpu).copied().flatten()
            && let Some(task) = self.tasks.get_mut(task)
        {
            task.context = *frame;
            task.state = State::Waiting { key, deadline };
            task.wait_reason = WaitReason::Object(key);
        }
    }

    /// Park the current task on `key` **unless** `word` already moved.
    ///
    /// The whole of futex's correctness is in this signature: `recheck` runs
    /// with the scheduler's lock held, so a waiter cannot decide to park after
    /// the wake it wanted has already fired.  A caller that compared the word
    /// first and called `wait_on` afterwards would reopen exactly that window.
    ///
    /// `recheck` answers the current word.  The wait parks when it equals
    /// `expected` and declines when it does not, and the caller learns which
    /// through the answer: `Some(true)` parked, `Some(false)` the word had
    /// moved, `None` there is no scheduler.
    pub fn wait_on_unless(
        &mut self,
        cpu: usize,
        key: WaitKeyKind,
        expected: u32,
        deadline: Option<u64>,
        frame: &Context,
        recheck: impl FnOnce() -> u32,
    ) -> Option<bool> {
        let current = recheck();
        if current != expected {
            return Some(false);
        }
        let task = self.running.get(cpu).copied().flatten()?;
        let task = self.tasks.get_mut(task)?;
        task.context = *frame;
        // The wait answers zero when it returns, and the value has to be
        // written here rather than when the wake happens: the wake only makes
        // the task runnable, and the frame this task resumes on is the one
        // being saved now.  A wait that left the register alone made its child
        // exit with the status of whatever call came before, measured: a child
        // that should have exited zero exited one.
        //
        // Unlike `block`, the saved position is **not** rewound to the call.
        // A blocked call was left unanswered so its wake retries it; a futex
        // wait returns, and the program re-reads the word itself.
        arch::set_return_value(&mut task.context, 0);
        task.state = State::Waiting { key, deadline };
        task.wait_reason = WaitReason::Object(key);
        Some(true)
    }

    /// Park the current task on an object's key **with the call rewound**.
    ///
    /// The counterpart of [`Self::wait_on_unless`], and the difference is where
    /// the answer comes from when the wait ends.  A futex word lives in user
    /// memory, so the kernel may not re-read it, the task resumes after the
    /// call, and the program's own loop is the authority.  An object's state is
    /// kernel memory, so the wake can **retry the call**: the frame is rewound
    /// to the syscall, the task resumes by re-entering it, and the read that
    /// parked finds the object ready and completes.
    ///
    /// This is `block_unless`'s shape with `Waiting { key }` instead of
    /// `Blocked`, which is what makes the wake name the object rather than
    /// broadcast: a wake for one event must not release a waiter on another.
    ///
    /// `deadline` is the clock value at which the wait ends on its own, the
    /// same comparison a `Sleeping` task gets, and `wake_expired` walks it in
    /// the same pass.  A timer's reader parks here with the timer's expiry,
    /// which is what makes the clock itself the wake: nothing has to watch the
    /// timer, because the pass that wakes every sleeper already runs.  `None`
    /// is the ordinary wait, ended by a wake and nothing else.
    pub fn block_on_object<T>(
        &mut self,
        cpu: usize,
        key: WaitKey,
        deadline: Option<u64>,
        frame: &Context,
        recheck: impl FnOnce() -> Option<T>,
    ) -> Option<T> {
        let answer = recheck();
        if answer.is_some() {
            return answer;
        }
        if let Some(task) = self.running.get(cpu).copied().flatten()
            && let Some(task) = self.tasks.get_mut(task)
        {
            task.context = *frame;
            // The rewind is the whole point, and it is `block`'s, for the
            // reason `block` gives: a parked call was not answered, so
            // resuming after it would skip the read the wake was for.
            arch::restart_the_call(&mut task.context);
            task.state = State::Waiting {
                key: WaitKeyKind::Object(key),
                deadline,
            };
            task.wait_reason = WaitReason::Object(WaitKeyKind::Object(key));
        }
        None
    }

    /// Wake up to `count` tasks parked on `key`, answering how many woke.
    ///
    /// Only `Waiting` tasks with this key move, and at most `count` of them.
    /// `Blocked` and `Sleeping` are untouched: a broadcast would break the
    /// bound `FUTEX_WAKE(n)` promises, and a program that used that number to
    /// decide whether anyone was listening would then be told the truth by
    /// luck.
    ///
    /// The walk is in table order, which is the order tasks were added.  That
    /// is not fair in any scheduling sense and it is not meant to be: a bound
    /// needs *some* deterministic order, and a caller that wants fairness asks
    /// for more waiters rather than for a different selection rule.
    pub fn wake_key(&mut self, key: WaitKeyKind, count: usize) -> usize {
        let mut woken = 0;
        for task in &mut self.tasks {
            if woken >= count {
                break;
            }
            if let State::Waiting { key: parked, .. } = task.state
                && parked == key
            {
                task.state = State::Runnable;
                task.wait_reason = WaitReason::None;
                woken += 1;
            }
        }
        woken
    }

    /// How many tasks are blocked rather than asleep, runnable or finished.
    pub fn blocked(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.state == State::Blocked)
            .count()
    }

    /// How many tasks are asleep.
    pub fn sleeping(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| matches!(task.state, State::Sleeping { .. }))
            .count()
    }

    /// How many tasks are parked on a futex key.
    pub fn waiting(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| matches!(task.state, State::Waiting { .. }))
            .count()
    }
}

/// What a wait on one pid found.
///
/// Three outcomes rather than an `Option<Option<_>>`: the nested option has
/// the same three cases but nothing forces a caller to name them, and the
/// mistake it invites, treating "no such process" as "not yet", is a wait
/// that parks for ever on a pid nothing will ever have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PidWait {
    /// The process ended, with the status it exited with.
    Ended(usize),
    /// It exists and has not ended: the caller parks, and its exit wakes.
    NotYet,
    /// No unreported task has that pid.  Either no process ever had it, or a
    /// wait already consumed its zombie status.
    NoSuchProcess,
}

/// What a wait on one spawned thread found.
///
/// Four outcomes because the thread wait distinguishes a bad argument from a
/// tid that names nothing: the caller's own pid or tid is `InvalidArgument`
/// rather than `NotFound`, and a tid of another process or an already consumed
/// thread is `NotFound`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadWait {
    /// The thread ended with this status, consumed once.
    Ended(usize),
    /// It is running; the caller parks and its exit wakes it.
    NotYet,
    /// No live or unreported sibling thread has that tid.
    NoSuchProcess,
    /// The tid is the caller's own pid or tid.
    InvalidArgument,
}
