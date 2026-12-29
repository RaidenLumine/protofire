//! kernel/src/scheduler/core/mod.rs
//!
//! The scheduler's type, and the questions that read it.
//!
//! ## The files
//!
//! | File | What it holds |
//! |---|---|
//! | this file | what a scheduler is, construction, and "who is running" |
//! | [`switch`] | claiming a task, and installing the next one's context |
//! | [`wait`] | sleeping, blocking, and the wakes that end both |
//! | [`life`] | fork and exec, and the release of a finished program's pages |
//!
//! The split follows the verb.  `switch` moves a CPU between tasks, `wait`
//! moves a task between states, and `life` covers the three events a task has
//! that are neither.  What is left here is the type all three name, plus the
//! read-only questions a trap asks, "who is this CPU running", "is anything
//! runnable", which have no state to change and belong with the state they
//! read.
//!
//! ## One lock, one queue
//!
//! Every entry takes one global lock.  A task is not pinned to a CPU: nothing
//! says where it may run, so the lock is what keeps two CPUs from being handed
//! one task, and placement is whatever `claim` and `next_runnable` decide.  A
//! per-CPU queue would shard the contention and would not change what a task is
//! allowed to do; this kernel has no load to make that worth doing.
//!
//! A switch saves into the task **that** CPU held and marks the next one as
//! **that** CPU's.  That is what keeps two CPUs from being handed one task, and
//! it is why the entry points take `cpu` rather than reading a single field.

pub mod life;
pub mod switch;
pub mod wait;

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use arch::Context;

use super::task::ProcessSignals;
use super::task::State;
use super::task::Task;

/// How many historical exits the boot report retains.
///
/// The machine's own boot has far fewer; the bound keeps a long-running
/// service loop from turning diagnostic history into an unbounded allocation.
pub const EXIT_HISTORY_LIMIT: usize = 256;

/// The most tasks the scheduler holds at once, processes and threads together.
///
/// A slot is a task, and a finished task whose status no wait has consumed is
/// still a zombie that answers a wait, so it keeps its slot.  A slot whose
/// task is finished, reported and holds no space is reusable in place, which
/// is how waiting returns capacity without growing the task vector.  The cap
/// is the scheduler's constant, not an ABI one: a program meets it as
/// `OutOfMemory` from `Fork`, `SpawnProcess` and `ThreadSpawn`.  The value
/// was chosen with headroom against the measured boot peaks at its
/// introduction: the normal x86_64 boot reaches 6 tasks and the four-CPU load
/// boot reaches 7.
pub const MAX_TASKS: usize = 64;

/// One process, as a listing answers it.
///
/// The scheduler's `Task` is not this: a task carries a context, an address
/// space and a signal ring, and a listing that handed those out would be
/// handing a program the kernel's own state.  This is the part of a task that
/// is a fact about the process rather than about how it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessSnapshot {
    pub pid: u32,
    /// The thread this record describes, which equals `pid` for a process with
    /// one thread.  `ListThreads` writes it where it used to write the pid, so
    /// the call's contract -- a record per thread -- is now true rather than
    /// nearly true.
    pub tid: u32,
    pub parent: u32,
    /// One of `abi::introspect::PROCESS_STATE_*`.
    pub state: usize,
    pub uid: u32,
    pub gid: u32,
    /// The exit status, or zero while the process runs.
    pub status: usize,
    pub status_reported: bool,
    /// The CPU it last ran on, or `usize::MAX` before its first run.
    pub last_cpu: usize,
    /// Why the task is parked, as one of `abi::introspect::PROCESS_WAIT_*`.
    pub wait_kind: usize,
    /// The wait reason's pid, tid, deadline or key detail.
    pub wait_detail: usize,
    /// Non-finished tasks of the process, counting the main thread.
    pub thread_count: usize,
    /// The name the task set with `Prctl`, zero padded past `name_len`.
    pub name: [u8; abi::introspect::PROCESS_DETAIL_NAME_MAX],
    /// How many of `name`'s bytes are the name.
    pub name_len: usize,
}

/// One fault, as the listing answers it.
///
/// A fact about a moment rather than a task's current state: the same process
/// may fault twice, and the second does not replace the first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaultFact {
    /// The process that faulted.
    pub pid: u32,
    /// The vector the machine named.
    pub vector: usize,
    /// The address the fault named.
    pub address: usize,
    /// The instruction pointer, as the frame held it.
    pub instruction_pointer: usize,
    /// The stack pointer, as the frame held it.
    pub stack_pointer: usize,
    /// Whether a program's own handler took it rather than the kernel.
    pub handled_by_program: bool,
}

/// One task claimed for finishing, before its descriptors are released.
///
/// Claiming and finalizing are two scheduler lock acquisitions because the
/// descriptor release between them takes the registry's lock.  The claim
/// marks the task `exiting` so two CPUs cannot both own the same finish, and
/// records whether this task is its process's last thread so the release and
/// the finish agree on that one answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ExitClaim {
    pub(crate) index: usize,
    pub(crate) pid: u32,
    pub(crate) last_thread: bool,
}

/// The tasks, and which one each CPU is running.
pub struct Scheduler {
    pub(crate) tasks: Vec<Task>,
    /// The task each CPU is running, by CPU slot.
    ///
    /// One index per CPU and not one index for the machine: with a single
    /// `current`, a second CPU's switch would overwrite the first's, and the
    /// task the first was running would be selected again by the other CPU.
    /// A task in this array is being run by that CPU and is not selectable by
    /// any other; leaving it is what a switch does, and it is why the array is
    /// the exclusion set rather than a separate flag.
    pub(crate) running: [Option<usize>; crate::per_cpu::MAX_CPUS],
    /// How many switches have happened, which the boot line reports.
    pub(crate) switches: usize,
    /// How many signal deliveries the install path has made, which the boot
    /// line reports beside the switches it interrupted.
    pub(crate) delivered_signals: usize,
    /// Programs that have exited.
    pub(crate) exited: usize,
    /// The order number the next main-thread exit takes.
    pub(crate) next_exit_order: u64,
    /// Every exit status, retained after its task slot is reused.
    ///
    /// Kept apart from the task slots because a reaped slot may be reused.
    /// The boot report is a history of the machine's processes, not a snapshot
    /// of whichever zombie slots happen to remain.
    pub(crate) exit_history: alloc::vec::Vec<(u32, usize)>,
    /// Every fault the kernel reported, oldest first.
    ///
    /// Bounded the way the exit history is, and for the same reason: the
    /// listing is a diagnostic, and a boot left running would otherwise turn
    /// it into an unbounded allocation.  A fault a program's own handler took
    /// is recorded too, marked as such, because "the process faulted" and
    /// "the process died" are different facts and only one of them ends it.
    pub(crate) fault_history: alloc::vec::Vec<FaultFact>,
    /// The next process id this scheduler will hand out.
    ///
    /// Above every id the boot gave, so a boot's programs and a forked child
    /// cannot collide: the boot numbers its programs 1..=n, and this starts at
    /// n+1 once the boot has added them.
    pub(crate) next_pid: u32,
    /// How many times a task was placed on a CPU other than the one it last
    /// ran on.
    ///
    /// The placement rule **avoids** this: a task this CPU has run is offered
    /// back to this CPU first, and a task no CPU has run comes next, so a
    /// migration is the rule's last resort, a CPU with nothing warm to take
    /// and work that belongs to another CPU.  This counts the times that
    /// happened, and a boot compares it with
    /// [`homed`](Self::homed): the two partition the placements.
    pub(crate) migrations: usize,
    /// The most recent migration: the task index, the CPU it left, and the CPU
    /// it landed on.
    ///
    /// Kept so the boot can name one instead of only a count.  A total tells a
    /// reader that placement moved; the three numbers tell them what moved and
    /// which way, which is what a line a person reads needs.
    pub(crate) last_migration: Option<(usize, usize, usize)>,
    /// How many times runnable work was placed on the CPU the task last ran
    /// on, rather than on another one.
    ///
    /// The placement rule's own record.  A task is not pinned to a CPU, so the
    /// choice is real: a pass with no preference takes the first runnable task
    /// in the rotation, which is as likely to be one another CPU ran as the one
    /// this CPU ran.  Taking the task back is what keeps it out of
    /// [`migrations`](Self::migrations), and this is how often that happened
    /// zero is a boot whose every switch moved work, which is the defect this
    /// rule was written for.
    pub(crate) homed: usize,
    /// The most recent task placed back on the CPU it last ran on, as
    /// `(task, cpu)`.
    pub(crate) last_homed: Option<(usize, usize)>,
    /// Address spaces released after a process finished.
    ///
    /// This is cumulative rather than "released by the last call", because the
    /// release now happens at the exit that leaves the space.  The boot report
    /// still answers how many process spaces were reclaimed, and a final sweep
    /// that finds nothing new does not reset the number to zero.
    #[cfg(target_os = "none")]
    pub(crate) spaces_reaped: usize,
    /// The part released by the switch that left a finished process.
    ///
    /// Kept separately from the cumulative count so the boot report can prove
    /// that normal processes reclaim at their exits rather than all appearing
    /// to succeed through the final fallback sweep.
    #[cfg(target_os = "none")]
    pub(crate) spaces_reaped_at_switch: usize,
    /// Process-scoped signal state keyed by `pid`.
    pub(crate) signals: BTreeMap<u32, ProcessSignals>,
}

/// What a claim answered.
///
/// Three states, and they are three because a caller has to act differently on
/// each: a task to run, a machine with no work, and a **mistake**.
///
/// The type was `Option<usize>`, and that type could not say "this CPU already
/// has a task".  The past implementation answered `Some` for that case by
/// silently releasing the old task and taking a new one, so a loop that claimed
/// until it saw `None` never terminated: it exhausted memory and the kernel's
/// own OOM killer ended the run, three times, before anyone looked inside the
/// loop.
///
/// With this type the same loop does not compile: `Claim` has no `is_some`, and
/// the pattern that would have to be written, `Claim::Took(_)`, makes a reader
/// ask what happens to the task the CPU was already holding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Claim {
    /// The CPU may run this task, and is now recorded as running it.
    Took(usize),
    /// No task in the machine can run.
    NothingToRun,
    /// This CPU already holds a task.  The caller is wrong, not the machine.
    AlreadyRunning,
}

impl Scheduler {
    pub fn new() -> Scheduler {
        Scheduler {
            tasks: Vec::new(),
            running: [None; crate::per_cpu::MAX_CPUS],
            switches: 0,
            delivered_signals: 0,
            exited: 0,
            next_exit_order: 0,
            exit_history: alloc::vec::Vec::new(),
            fault_history: alloc::vec::Vec::new(),
            next_pid: 1,
            migrations: 0,
            last_migration: None,
            homed: 0,
            last_homed: None,
            #[cfg(target_os = "none")]
            spaces_reaped: 0,
            #[cfg(target_os = "none")]
            spaces_reaped_at_switch: 0,
            signals: BTreeMap::new(),
        }
    }

    /// Add a program to the rotation.
    ///
    /// A task is added free.  Which CPU runs it is decided by
    /// [`claim`](Self::claim), and the boot claims its own first task through
    /// the same call a started CPU uses: a default here would be a second
    /// answer to "who is running this", and the two would disagree the moment
    /// a second CPU took a task at start.
    pub fn add(&mut self, task: Task) {
        // The boot adds a known handful of tasks, far below `MAX_TASKS`.  A
        // boot that outgrew the table is a boot bug, so it fails loudly here
        // rather than silently truncating the rotation.
        assert!(
            self.admit_task(task).is_none(),
            "the boot added more than MAX_TASKS tasks"
        );
    }

    /// The first slot a new task may replace in place.
    ///
    /// A slot is reusable when its task is finished, its status has been
    /// reported so no wait can still answer it, its space has been released,
    /// and no CPU is currently holding it.  Until a wait consumes the status
    /// the slot is a zombie and stays visible.
    fn reusable_slot(&self) -> Option<usize> {
        self.tasks.iter().enumerate().find_map(|(index, held)| {
            (held.state == State::Finished
                && held.status_reported
                && held.space.is_none()
                && !self.running.contains(&Some(index)))
            .then_some(index)
        })
    }

    /// Whether the table can take one more task now.
    ///
    /// True below `MAX_TASKS`, and at the cap when a reusable slot exists, so
    /// the answer is the same question [`Self::admit_task`] asks.
    pub(crate) fn has_room(&self) -> bool {
        self.tasks.len() < MAX_TASKS || self.reusable_slot().is_some()
    }

    /// Put a new task into the rotation, reusing a fully reaped slot first.
    ///
    /// Task indices are held by `running` and by the migration record, so
    /// compacting the vector would invalidate live scheduler state.  A slot
    /// is reusable when its task is finished, its status reported, its space
    /// released and no CPU is holding it, and a new task replaces it in place.
    /// At `MAX_TASKS` with no reusable slot the admission is refused and
    /// answers `Some(task)` so the caller can release whatever it built; an
    /// admitted task answers `None`.  A refusal does not move `next_pid`.
    pub(crate) fn admit_task(&mut self, task: Task) -> Option<Task> {
        let reusable = self.reusable_slot();
        if reusable.is_none() && self.tasks.len() >= MAX_TASKS {
            return Some(task);
        }
        // The id counter follows the ids the boot actually gave, so a forked
        // child cannot collide with a program the boot started.  The update
        // happens only on an admission that succeeds.
        if task.pid() >= self.next_pid {
            self.next_pid = task.pid() + 1;
        }
        if let Some(index) = reusable {
            if self
                .last_migration
                .is_some_and(|(task, _, _)| task == index)
            {
                self.last_migration = None;
            }
            if self.last_homed.is_some_and(|(task, _)| task == index) {
                self.last_homed = None;
            }
            self.tasks[index] = task;
        } else {
            self.tasks.push(task);
        }
        None
    }

    /// The number of programs, for a boot line.
    pub fn len(&self) -> usize {
        self.tasks.len()
    }

    /// Whether there are no programs at all.
    pub fn is_empty(&self) -> bool {
        self.tasks.is_empty()
    }

    pub fn switches(&self) -> usize {
        self.switches
    }

    pub fn exited(&self) -> usize {
        self.exited
    }

    /// How many times a task was taken onto a CPU other than the one it last
    /// ran on, and the most recent one as `(task, from, to)`.
    pub fn migrations(&self) -> (usize, Option<(usize, usize, usize)>) {
        (self.migrations, self.last_migration)
    }

    /// The process id of a task index, for a line that names a task a reader
    /// can recognise.
    pub fn pid_at(&self, task: usize) -> Option<u32> {
        self.tasks.get(task).map(Task::pid)
    }

    /// The task `cpu` is running, while it is not finished.
    pub fn current(&self, cpu: usize) -> Option<&Task> {
        self.tasks
            .get(self.running.get(cpu).copied().flatten()?)
            .filter(|task| task.state != State::Finished)
    }

    /// The root the task `cpu` runs through, if it has one of its own.
    #[cfg(target_os = "none")]
    pub fn current_root(&self, cpu: usize) -> Option<usize> {
        let index = self.running.get(cpu).copied().flatten()?;
        self.root_of(index)
    }

    /// The address space's root for the process `task` belongs to.
    ///
    /// A process's space is held by **exactly one** of its tasks, and a
    /// spawned thread is not the one holding it: this resolves through the
    /// pid, which is the process's identity, rather than reading the task's
    /// own field.  A thread that read its own field would answer `None` and
    /// the switch would install the kernel root under it.
    ///
    /// A task with no space at all, which is the host's and the boot's own
    /// machine-code programs', answers `None`, and the switch installs the
    /// kernel root for it.
    #[cfg(target_os = "none")]
    pub fn root_of(&self, task: usize) -> Option<usize> {
        let pid = self.tasks.get(task)?.pid;
        self.space_holder(pid)
            .and_then(|holder| self.tasks.get(holder))
            .and_then(Task::root)
    }

    /// The task of process `pid` that holds the space, if one does.
    ///
    /// Exactly one at a time: creating a process gives its first task the
    /// space, and a thread leaves it where it is.  A holder that exits hands
    /// it to a sibling, so a lookup that ran between the two would find none
    /// only for a process that has finished entirely.
    #[cfg(target_os = "none")]
    pub(crate) fn space_holder(&self, pid: u32) -> Option<usize> {
        self.tasks
            .iter()
            .position(|held| held.pid == pid && held.space.is_some())
    }

    /// A surviving task of process `pid`, other than `leaving`.
    ///
    /// The task an exiting holder hands its space to.  `None` when this was
    /// the process's last task, which is the ordinary one-thread case and the
    /// one where the space really does go back to the pool.
    ///
    /// A finished sibling is not a survivor: its own exit already ran, and
    /// handing a space to a task nothing will run would leak it.
    ///
    /// A sibling another CPU is **running** is a survivor, and the first
    /// version of this line excluded it, which was the whole defect this
    /// function exists to avoid: the leaving thread would have released its
    /// process's pages while a sibling was executing out of them.  Handing a
    /// space to a task mid-flight is safe because the transfer and the
    /// sibling's own space lookups both happen under the scheduler's lock, so
    /// the sibling never reads the field this writes.
    pub(crate) fn surviving_thread(&self, leaving: usize, pid: u32) -> Option<usize> {
        self.tasks.iter().enumerate().find_map(|(index, held)| {
            (index != leaving && held.pid == pid && held.state != State::Finished).then_some(index)
        })
    }

    /// The address space of the process the task `task` belongs to.
    ///
    /// The mutable counterpart of [`Self::root_of`], and the same rule: the
    /// space belongs to the **process**, so it is found through the pid and
    /// not read off the task.  A thread that mapped a page through its own
    /// (absent) field would fault the first time it used the mapping, and the
    /// fault's address would be the page it had just asked for.
    ///
    /// This walks a small vector to find the holder.  Every caller here is a
    /// syscall or a fault, none is a hot path, and the alternative -- an index
    /// kept beside the pid -- is a second fact that can disagree with the
    /// first.
    #[cfg(target_os = "none")]
    pub(crate) fn space_of(
        &mut self,
        task: usize,
    ) -> Option<&mut crate::address_space::AddressSpace> {
        let pid = self.tasks.get(task)?.pid;
        let holder = self.space_holder(pid)?;
        self.tasks.get_mut(holder)?.space.as_mut()
    }

    /// Record that `cpu` is running `task`.
    ///
    /// What the entry into a program does: a CPU that installs a program's
    /// context by hand, rather than through a switch, has to say which task it
    /// took, or the other CPUs would consider that task free.
    ///
    /// A task that arrives on a CPU other than the one it last ran on has
    /// **migrated**, and that is recorded rather than refused.  Nothing pins a
    /// task to a CPU here: the only binding is this array, and leaving it is
    /// what any switch does, so a task that was preempted or woken is free to
    /// be selected anywhere.  Writing `last_cpu` is what turns the placement
    /// into a fact a boot can report, and [`Self::migrations`] counts the
    /// times the two differed.
    pub fn assign(&mut self, cpu: usize, task: usize) {
        if let Some(slot) = self.running.get_mut(cpu) {
            // `usize::MAX` is this module's "this CPU owns no task".  Storing
            // it as an index would make `is_running_elsewhere` compare against
            // a task number no task has, which happens to be harmless and is
            // not the statement meant: `None` is.
            *slot = if task == usize::MAX { None } else { Some(task) };
        }
        if task != usize::MAX
            && let Some(entry) = self.tasks.get_mut(task)
        {
            if entry.last_cpu != usize::MAX && entry.last_cpu != cpu {
                self.migrations += 1;
                self.last_migration = Some((task, entry.last_cpu, cpu));
            }
            entry.last_cpu = cpu;
            // The other question this placement answers: has this task ever
            // run anywhere but the boot CPU?  Recorded once and kept, because
            // a task taken back by the boot CPU afterwards still ran beside it,
            // and a boot that reported only where a task *finished* said the
            // opposite of what happened.
            if cpu != crate::per_cpu::BOOT_SLOT {
                entry.ran_off_boot_cpu = cpu;
            }
        }
    }
    /// The running task's saved context, copied.
    pub fn current_context(&self, cpu: usize) -> Option<Context> {
        self.tasks
            .get(self.running.get(cpu).copied().flatten()?)
            .map(|task| *task.context())
    }

    /// The process id of the task that is running.
    pub fn current_pid(&self, cpu: usize) -> Option<u32> {
        self.tasks
            .get(self.running.get(cpu).copied().flatten()?)
            .map(Task::pid)
    }

    /// A CPU other than the boot one that the running task has run on, or
    /// `usize::MAX` if it has never left the boot CPU.
    ///
    /// The answer a boot's evidence line needs at the moment a program exits.
    /// The CPU it is exiting on is the wrong question there, a task can be
    /// taken back by the boot CPU between its last work and its exit, and this
    /// is the one that survives a migration.
    pub fn current_ran_off_boot_cpu(&self, cpu: usize) -> usize {
        self.running
            .get(cpu)
            .copied()
            .flatten()
            .and_then(|index| self.tasks.get(index))
            .map_or(usize::MAX, |task| task.ran_off_boot_cpu)
    }

    /// The parent of the task that is running.
    pub fn current_parent(&self, cpu: usize) -> Option<u32> {
        self.tasks
            .get(self.running.get(cpu).copied().flatten()?)
            .map(Task::parent)
    }

    /// The status a process exited with, if a task with that id exists.
    ///
    /// The main thread's, for the reason `consume_exit_status` gives: a
    /// spawned thread's exit is its own and never answers a question about the
    /// process.
    pub fn exit_status(&self, pid: u32) -> Option<Option<usize>> {
        self.tasks
            .iter()
            .find(|task| task.pid == pid && task.tid == task.pid && !task.status_reported)
            .map(Task::status)
    }

    /// Every task that exited with a status, in the order it was added.
    pub fn exited_with_status(&self) -> alloc::vec::Vec<(u32, usize)> {
        let mut exits = self.exit_history.clone();
        // Pids are assigned monotonically, so this restores the historical
        // task-creation order the boot report uses even though live exits are
        // recorded in completion order.
        exits.sort_unstable_by_key(|(pid, _)| *pid);
        exits
    }

    /// Record one fault, dropping the oldest after the diagnostic bound.
    pub(crate) fn record_fault(&mut self, fact: FaultFact) {
        if self.fault_history.len() == EXIT_HISTORY_LIMIT {
            self.fault_history.remove(0);
        }
        self.fault_history.push(fact);
    }

    /// Mark the newest fault as one a program's handler took.
    pub(crate) fn mark_last_fault_handled(&mut self) {
        if let Some(fact) = self.fault_history.last_mut() {
            fact.handled_by_program = true;
        }
    }

    /// Every fault, oldest first.
    pub fn faults(&self) -> &[FaultFact] {
        &self.fault_history
    }

    /// Every process, as a listing answers them.
    ///
    /// The order is the table's, which is the order the tasks were added, so
    /// two readings of a steady list agree.  The state is translated to the
    /// ABI's number here rather than by the caller: the states are this
    /// module's, and a caller that matched on them would be matching on a
    /// shape the scheduler is free to change.
    pub fn process_listing(&self) -> alloc::vec::Vec<ProcessSnapshot> {
        self.tasks
            .iter()
            .map(|task| self.snapshot_of(task))
            .collect()
    }

    /// Every process's main thread, as `ListProcesses` answers them.
    ///
    /// Threads appear once, in `ListThreads`; a process with spawned threads
    /// is one process record here rather than a duplicate per thread.
    pub fn process_listing_processes(&self) -> alloc::vec::Vec<ProcessSnapshot> {
        self.tasks
            .iter()
            .filter(|task| task.tid == task.pid)
            .map(|task| self.snapshot_of(task))
            .collect()
    }

    /// The detail snapshot for one process's main thread.
    pub fn process_detail(&self, pid: u32) -> Option<ProcessSnapshot> {
        self.tasks
            .iter()
            .find(|task| task.pid == pid && task.tid == task.pid)
            .map(|task| self.snapshot_of(task))
    }

    /// One task's snapshot, with its wait reason and process-wide count.
    fn snapshot_of(&self, task: &Task) -> ProcessSnapshot {
        let (wait_kind, wait_detail) = task.wait_reason.kind_detail();
        ProcessSnapshot {
            pid: task.pid,
            tid: task.tid,
            parent: if task.parent == crate::programs::NO_PARENT {
                crate::programs::BOOT_PROCESS
            } else {
                task.parent
            },
            state: match task.state {
                State::Runnable => abi::introspect::PROCESS_STATE_RUNNABLE,
                State::Starting => abi::introspect::PROCESS_STATE_BLOCKED,
                State::Sleeping { .. } => abi::introspect::PROCESS_STATE_SLEEPING,
                State::Blocked => abi::introspect::PROCESS_STATE_BLOCKED,
                State::Waiting { .. } => abi::introspect::PROCESS_STATE_WAITING,
                State::Finished => abi::introspect::PROCESS_STATE_FINISHED,
            },
            uid: task.user_id,
            gid: task.group_id,
            status: task.status.unwrap_or(0),
            status_reported: task.status_reported,
            last_cpu: task.last_cpu,
            wait_kind,
            wait_detail,
            thread_count: self
                .tasks
                .iter()
                .filter(|held| held.pid == task.pid && held.state != State::Finished)
                .count(),
            name: task.process_name,
            name_len: task.process_name_len,
        }
    }

    /// Record one exit, dropping the oldest after the diagnostic bound.
    pub(crate) fn record_exit_status(&mut self, pid: u32, status: usize) {
        if self.exit_history.len() == EXIT_HISTORY_LIMIT {
            self.exit_history.remove(0);
        }
        self.exit_history.push((pid, status));
    }

    /// Whether `pid` names a process that can still run or wait.
    ///
    /// A process is alive while any of its tasks is unfinished and has not
    /// begun to exit.  A parent whose main thread has begun to exit is still
    /// alive when a sibling thread remains; once every task of the pid is
    /// finished or exiting, the process is gone and none of its children can
    /// be waited for any more.  The boot's own id is treated as alive because
    /// the boot owns the programs it starts and their statuses stay observable
    /// by a named wait; the orphan marker is never alive.
    pub(crate) fn process_alive(&self, pid: u32) -> bool {
        if pid == crate::programs::BOOT_PROCESS {
            return true;
        }
        if pid == crate::programs::NO_PARENT {
            return false;
        }
        self.tasks
            .iter()
            .any(|task| task.pid == pid && task.state != State::Finished && !task.exiting)
    }

    /// Whether `task` is a main-thread child of `caller`.
    ///
    /// Only the main thread answers a wait for a process, and a process is
    /// never its own child.  A spawned thread carries its process's pid and
    /// parent, so the main-thread test is what keeps a sibling task from being
    /// mistaken for a child.
    fn is_child_of(caller: u32, task: &Task) -> bool {
        task.tid == task.pid && task.parent == caller && task.pid != caller
    }

    /// Whether `caller` has a child that has not ended.
    ///
    /// The question the anonymous wait asks before parking: a child that is
    /// asleep or parked can still finish, while no child at all is a fact to
    /// report rather than a reason to wait.
    pub(crate) fn has_living_child(&self, caller: u32) -> bool {
        self.tasks
            .iter()
            .any(|task| Self::is_child_of(caller, task) && task.state != State::Finished)
    }

    /// Release what a process that has just ended left behind in the table.
    ///
    /// A finished child whose status nobody reported becomes unreachable the
    /// moment its parent ends, so its zombie is reported here and its slot can
    /// be reused.  A living child has no parent left to wait for it, so its
    /// parent becomes the boot's own id, zero: when it exits it will be
    /// released by the same rule that a parentless process is.  A task whose
    /// parent is already zero is never one of these children.
    fn release_orphaned_children(&mut self, pid: u32) {
        // The process's own main status is kept for its parent when that
        // parent is alive; when it is not and no thread survives, nobody can
        // wait for it either.
        let main_parent = self
            .tasks
            .iter()
            .find(|task| task.pid == pid && task.tid == task.pid)
            .map(|task| task.parent);
        let parent_alive = main_parent.is_some_and(|parent| self.process_alive(parent));
        for task in &mut self.tasks {
            if task.pid == pid
                && task.tid == task.pid
                && task.state == State::Finished
                && !task.status_reported
                && !parent_alive
            {
                task.status_reported = true;
            }
            if task.tid != task.pid || task.parent != pid || task.pid == pid {
                continue;
            }
            if task.state == State::Finished {
                task.status_reported = true;
            } else {
                task.parent = crate::programs::NO_PARENT;
            }
        }
    }

    /// Begin the running task's exit, answering its pid and whether it is the
    /// last thread of its process.
    ///
    /// The last one is the process's end, and what belongs to the process goes
    /// with it.  The mark and the question are one step under this lock, which
    /// is what makes exactly one of two threads exiting together the last.
    pub(crate) fn begin_exit(&mut self, cpu: usize) -> Option<(u32, bool)> {
        let index = self.running.get(cpu).copied().flatten()?;
        let claim = self.claim_exit(index)?;
        Some((claim.pid, claim.last_thread))
    }

    /// Mark `index` as exiting, answering the pid and whether it was the last
    /// thread.
    ///
    /// The claim and the last-thread question are one step under this lock,
    /// which is what makes exactly one of two threads exiting together the
    /// last.  A task already claimed answers `None`: the CPU that owns the
    /// claim is the one that will finish it.
    pub(crate) fn claim_exit(&mut self, index: usize) -> Option<ExitClaim> {
        if self.tasks.get(index)?.exiting {
            return None;
        }
        let pid = self.tasks.get(index)?.pid;
        let last_thread = !self.tasks.iter().enumerate().any(|(other, held)| {
            other != index && held.pid == pid && held.state != State::Finished && !held.exiting
        });
        let task = self.tasks.get_mut(index)?;
        task.exiting = true;
        task.exiting_last = last_thread;
        Some(ExitClaim {
            index,
            pid,
            last_thread,
        })
    }

    /// Claim one terminated task that no CPU is running, so a CPU can finish
    /// it.
    ///
    /// A task a CPU is running is excluded: its own CPU sees the termination
    /// at its next scheduler entry and claims it there, where the address
    /// space root it has installed is known.  A task not in the running array
    /// was switched away from, so releasing its space is safe here.
    pub(crate) fn claim_terminated_detached(&mut self) -> Option<ExitClaim> {
        let index = self.tasks.iter().enumerate().find_map(|(index, task)| {
            (task.termination.is_some()
                && !task.exiting
                && task.state != State::Finished
                && task.state != State::Starting
                && !self.running.contains(&Some(index)))
            .then_some(index)
        })?;
        self.claim_exit(index)
    }

    /// Claim the task `cpu` is running when a signal marked it for termination.
    pub(crate) fn claim_terminated_current(&mut self, cpu: usize) -> Option<ExitClaim> {
        let index = self.running.get(cpu).copied().flatten()?;
        let task = self.tasks.get(index)?;
        if task.termination.is_none() || task.exiting || task.state == State::Finished {
            return None;
        }
        self.claim_exit(index)
    }

    /// Whether `cpu` is one a task may run on.
    fn may_run_on(task: &Task, cpu: usize) -> bool {
        task.cpu_affinity & (1u64 << (cpu % 64)) != 0
    }

    /// Whether a task other than the current one can run.
    ///
    /// A preemption with only one program is a timer tick, not a switch: the
    /// frame would be replaced with the same task's context and the total would
    /// count ticks instead of switches.
    ///
    /// "Can run" means on this CPU.  A question that ignored affinity was
    /// answered yes by a task pinned elsewhere, the selection that followed
    /// found nobody, and the tick returned to the interrupted program with the
    /// kernel's root installed under it.
    pub fn has_other_runnable(&self, cpu: usize) -> bool {
        let mine = self.running.get(cpu).copied().flatten();
        self.tasks.iter().enumerate().any(|(index, task)| {
            index != mine.unwrap_or(usize::MAX)
                && task.state == State::Runnable
                && !self.is_running_elsewhere(cpu, index)
                && Self::may_run_on(task, cpu)
        })
    }

    /// Whether any task can still run, or is waiting to.
    ///
    /// A sleeping task counts: it will run again, so the boot has work left and
    /// must not stop the machine.  Only `Finished` is the "nothing left"
    /// answer, which is why this is not the question a dispatcher asks, see
    /// [`Scheduler::has_selectable`].
    pub fn has_runnable(&self) -> bool {
        self.tasks.iter().any(|task| task.state != State::Finished)
    }

    /// Whether `cpu` holds a task it is running.
    ///
    /// The question a caller asks after a switch to tell the two `Exit`s
    /// apart: one where a next task was installed, and one where the CPU has
    /// nothing and must stop rather than resume a finished program.
    pub fn holds_a_task(&self, cpu: usize) -> bool {
        self.running
            .get(cpu)
            .copied()
            .flatten()
            .is_some_and(|index| {
                self.tasks
                    .get(index)
                    .is_some_and(|task| task.state != State::Finished)
            })
    }

    /// Whether any task could be selected right now.
    ///
    /// The question an idle loop asks, and deliberately different from
    /// [`Scheduler::has_runnable`]: a task that is asleep is still work the boot
    /// owes, and a task that is runnable is one the loop can stop waiting for.
    /// A loop written with `has_runnable` never waits at all, because sleeping
    /// tasks make it true, which is the defect the first version of the idle
    /// had.
    pub fn has_selectable(&self, cpu: usize) -> bool {
        self.tasks.iter().enumerate().any(|(index, task)| {
            task.state == State::Runnable
                && !self.is_running_elsewhere(cpu, index)
                && Self::may_run_on(task, cpu)
        })
    }

    /// Whether any task is asleep rather than runnable or finished.
    ///
    /// The three waiting states are here for one reason: the idle decision asks
    /// this question to tell "nothing to run" from "nothing to run and nothing
    /// will ever wake me".  A state that waits for a wake and is missing from
    /// this list makes a machine with that waiter stop instead of idling, which
    /// is the whole boot gone rather than a slow one.
    pub fn has_sleeping(&self) -> bool {
        self.tasks.iter().any(|task| {
            matches!(
                task.state,
                State::Sleeping { .. } | State::Blocked | State::Waiting { .. }
            )
        })
    }

    /// The user id of the task `cpu` runs, if it runs one.
    pub fn current_uid_at(&self, cpu: usize) -> Option<security::token::UserId> {
        let index = self.running.get(cpu).copied().flatten()?;
        self.tasks.get(index).map(|task| task.user_id)
    }

    /// The primary group of the task `cpu` runs, if it runs one.
    pub fn current_gid_at(&self, cpu: usize) -> Option<security::token::GroupId> {
        let index = self.running.get(cpu).copied().flatten()?;
        self.tasks.get(index).map(|task| task.group_id)
    }

    /// The pid, uid and gid of the task `cpu` runs, in one answer.
    ///
    /// One lookup for the three facts a syscall context needs, so the lock is
    /// taken once rather than once per field.
    pub fn current_identity_at(&self, cpu: usize) -> Option<(u32, u32, u32)> {
        let index = self.running.get(cpu).copied().flatten()?;
        let task = self.tasks.get(index)?;
        Some((task.pid, task.user_id, task.group_id))
    }

    /// The current directory of the task `cpu` runs, or `None`.
    pub fn current_dir_at(&self, cpu: usize) -> Option<alloc::vec::Vec<u8>> {
        let index = self.running.get(cpu).copied().flatten()?;
        let task = self.tasks.get(index)?;
        Some(task.current_dir[..task.current_dir_len].to_vec())
    }

    /// Set the current directory of the task `cpu` runs.
    pub fn set_current_dir(&mut self, cpu: usize, dir: &[u8]) -> bool {
        let Some(index) = self.running.get(cpu).copied().flatten() else {
            return false;
        };
        let Some(task) = self.tasks.get_mut(index) else {
            return false;
        };
        if dir.is_empty() || dir.len() > task.current_dir.len() {
            return false;
        }
        task.current_dir[..dir.len()].copy_from_slice(dir);
        task.current_dir_len = dir.len();
        true
    }

    /// The name the task `cpu` runs gave itself, or `None` when none runs.
    pub fn current_name_at(&self, cpu: usize) -> Option<alloc::vec::Vec<u8>> {
        let index = self.running.get(cpu).copied().flatten()?;
        let task = self.tasks.get(index)?;
        Some(task.process_name[..task.process_name_len].to_vec())
    }

    /// Copy `name` into the task `cpu` runs, answering whether one ran.
    pub fn set_current_name(&mut self, cpu: usize, name: &[u8]) -> bool {
        let Some(index) = self.running.get(cpu).copied().flatten() else {
            return false;
        };
        let Some(task) = self.tasks.get_mut(index) else {
            return false;
        };
        let length = name.len().min(task.process_name.len());
        task.process_name[..length].copy_from_slice(&name[..length]);
        task.process_name_len = length;
        true
    }

    /// Change the identity of every task of process `pid`.
    ///
    /// Identity is a property of the process, so every thread carries the new
    /// values.  Answers whether any task had that pid.
    pub fn set_identity_of(
        &mut self,
        pid: u32,
        uid: Option<security::token::UserId>,
        gid: Option<security::token::GroupId>,
    ) -> bool {
        let mut found = false;
        for task in &mut self.tasks {
            if task.pid == pid {
                found = true;
                if let Some(uid) = uid {
                    task.user_id = uid;
                }
                if let Some(gid) = gid {
                    task.group_id = gid;
                }
            }
        }
        found
    }

    /// Copy the parent process's identity onto a task spawned from it.
    ///
    /// A host-callable helper so the same copy `spawn_from_file` and
    /// `spawn_thread` use is exercised by a host test; answers false when the
    /// parent vanished.
    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn inherit_spawn_identity(&self, parent_pid: u32, child: &mut Task) -> bool {
        let Some(parent) = self.tasks.iter().find(|task| task.pid == parent_pid) else {
            return false;
        };
        child.inherit_identity((parent.user_id, parent.group_id));
        true
    }

    /// Copy the calling task's identity onto a thread it spawns.
    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn inherit_thread_identity(&self, caller: usize, thread: &mut Task) -> bool {
        let Some(template) = self.tasks.get(caller) else {
            return false;
        };
        thread.inherit_identity((template.user_id, template.group_id));
        true
    }

    /// The CPUs `pid` may run on, or `None` when no task has that pid.
    ///
    /// Any task of the process answers: a spawned thread inherits the mask its
    /// process had, and a pin is the process's, so a caller that read a
    /// sibling's copy would get the same number.
    pub fn affinity_of(&self, pid: u32) -> Option<u64> {
        self.tasks
            .iter()
            .find(|task| task.pid == pid)
            .map(|task| task.cpu_affinity)
    }

    /// Set the CPUs `pid` may run on, answering the mask it had.
    ///
    /// A mask of zero is refused by the caller rather than here: this method's
    /// contract is "store what you are given", and a task that could run
    /// nowhere would be a task the scheduler never selects, which is a
    /// livelock dressed as a pin.
    ///
    /// **Every** task of the process is pinned, not just the first found: the
    /// pin is the process's, and leaving a spawned thread on the old mask would
    /// be a process that answered one affinity and ran on another.  The answer
    /// is the mask the process had, read from the first task.
    pub fn set_affinity_of(&mut self, pid: u32, mask: u64) -> Option<u64> {
        let previous = self
            .tasks
            .iter()
            .find(|task| task.pid == pid)
            .map(|task| task.cpu_affinity)?;
        for task in self.tasks.iter_mut().filter(|task| task.pid == pid) {
            task.cpu_affinity = mask;
        }
        Some(previous)
    }

    /// Whether `pid` holds a pending signal the mask names.
    ///
    /// The walk is the ring's own: a delivery to a handler is not here, and
    /// it should not be, because a signal a handler owns is not one a
    /// descriptor's reader takes.  The ring is the process's, so any task of
    /// it answers.
    pub fn pending_signal_in(&self, pid: u32, mask: u32) -> bool {
        self.signals
            .get(&pid)
            .is_some_and(|signals| signals.pending_signal_in(mask))
    }

    /// Whether `ancestor` started `descendant`, directly or through more
    /// forks.
    ///
    /// The descriptor table's ancestor rule used this, and was later removed
    /// that rule: a number is the process's now, and `fork` copies the
    /// parent's numbers.  A parent chain is still a fact a reader of the
    /// scheduler may ask about, so the walk stays.
    ///
    /// A process is not its own ancestor: the walk answers ancestry, not
    /// identity, and a pid reached only by being the start is not a child.
    pub fn is_ancestor_of(&self, ancestor: u32, descendant: u32) -> bool {
        if ancestor == descendant {
            return false;
        }
        let mut current = descendant;
        // Bounded by the number of tasks: a cycle would be a parent chain that
        // loops, which the scheduler never builds, and a bound keeps a corrupt
        // one from spinning here.
        for _ in 0..=self.tasks.len() {
            let Some(task) = self.tasks.iter().find(|task| task.pid == current) else {
                return false;
            };
            if task.parent == ancestor {
                return true;
            }
            if task.parent == current || task.parent == 0 {
                return false;
            }
            current = task.parent;
        }
        false
    }

    /// Whether a CPU other than `cpu` is running `task`.
    pub(super) fn is_running_elsewhere(&self, cpu: usize, task: usize) -> bool {
        self.running
            .iter()
            .enumerate()
            .any(|(index, held)| index != cpu && *held == Some(task))
    }
}

impl Default for Scheduler {
    fn default() -> Self {
        Self::new()
    }
}
