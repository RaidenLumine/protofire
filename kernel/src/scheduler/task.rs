//! kernel/src/scheduler/task.rs
//!
//! What a task is: a saved context, the address space it runs in, and the state
//! that decides whether it can be selected.
//!
//! The first version had `finished: bool`, which is two states and describes
//! exactly the two things the scheduler could do before: run a program, or skip
//! it forever.  Sleeping is a third, and it is not "finished" with a timestamp
//! a sleeping task is *runnable later*, and a scheduler that could not tell
//! the two apart would either wake a dead program or never wake a live one.  A
//! blocked task is a fourth: it waits for another task rather than for a clock,
//! and folding it into `Sleeping` would mean inventing a deadline for a wait
//! that has none.

use arch::Context;

#[cfg(target_os = "none")]
use crate::address_space::AddressSpace;

/// The address space a task runs in.
///
/// A program's pages are a bare-metal structure: a root table is a frame and a
/// frame is a physical address, neither of which a host has.  So on a host the
/// type is empty and every operation on it is absent, which is why the
/// scheduler's tests exercise the *rotation* and not the switching.  Pretending
/// a host had address spaces would be testing a fiction.
#[cfg(not(target_os = "none"))]
#[derive(Debug, Clone, Copy)]
pub struct AddressSpace;

/// Whether a program can run, and when a sleeping one can again.
///
/// The first version had `finished: bool`, which is two states and describes
/// exactly the two things the scheduler could do before: run a program, or skip
/// it forever.  Sleeping is a third, and it is not "finished" with a timestamp
///, a sleeping task is *runnable later*, and a scheduler that could not tell
/// the two apart would either wake a dead program or never wake a live one.
///
/// The deadline is in the machine's own clock, which is why it is a bare
/// `u64` here and `arch::timer_counter()` is what fills it: comparing two
/// readings from the same counter is the only thing this file may assume about
/// time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    /// It can be selected.
    Runnable,
    /// It exists but is not yet published.
    ///
    /// A fork builds the child in this state, copies its descriptors outside
    /// the scheduler's lock, and only then lets it run: a child that became
    /// `Runnable` first could execute before its inherited table existed.
    #[cfg_attr(not(target_os = "none"), allow(dead_code))]
    Starting,
    /// It asked to sleep until the counter reads `until`.
    Sleeping { until: u64 },
    /// It is waiting for another task to wake it, and no deadline applies.
    ///
    /// The difference from `Sleeping` is what ends the wait.  A deadline is the
    /// clock's answer and the timer delivers it; this is another task's answer
    /// and nothing but a `wake` delivery ends it.  A scheduler that folded the
    /// two together would have to invent a deadline for a wait that has none,
    /// and any number it invented would be a read that gives up early.
    Blocked,
    /// It is waiting for a wake that names the word it parked on.
    ///
    /// A futex wait is neither of the two above.  It is not `Blocked`, because
    /// `Blocked` means "any wake will do and I will re-check what I care about
    /// afterwards", which works for a pipe whose condition is in the kernel.  A
    /// futex word lives in **user** memory, so the kernel may not re-read it to
    /// decide whether this task should have woken: the wake has to name it.
    ///
    /// `key` is what names it.  `deadline` is `None` for a wait with no
    /// timeout, and `Some(until)` when the caller passed one, which is the same
    /// clock `Sleeping` compares against.
    Waiting {
        key: WaitKeyKind,
        deadline: Option<u64>,
    },
    /// It exited, and is never selected again.
    Finished,
}

/// What a futex wait is filed under.
///
/// ## Why a frame and an offset rather than an address
///
/// Two processes that share a region need not map it at the same address, and a
/// futex word is normally inside a region two processes share.  A key made from
/// the virtual address would let two tasks park on the same physical word and
/// never see each other's wakes, and the defect would appear as a hang with
/// nothing in the log to explain it.
///
/// The frame is the one the calling task's own root translates the address to,
/// and the offset is the part of the address the frame does not cover.  Two
/// virtual addresses naming one physical byte therefore produce one key, which
/// is exactly what sharing a futex word means.
///
/// A task that maps the same frame twice gets one key for both, which is a
/// corner nobody hits and whose behaviour (it is one word) is defensible.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FutexKey {
    /// The physical frame the word lives in.
    pub frame: usize,
    /// The word's offset inside that frame.
    pub offset: usize,
}

/// What a wait on a **kernel object** is filed under.
///
/// The second naming rule, beside [`FutexKey`], and they differ for a reason
/// that is not a detail: a futex word is named by **where it is**, so its key
/// is a physical frame and an offset; a pipe, a socket or a timer is named by
/// **which object it is**, and an object has an identity the kernel issues
/// rather than an address it happens to occupy.
///
/// ## Why a counter and not the object's address
///
/// An address is unique while the object lives and is reused when it is freed.
/// A task parked on a key made from an address would be woken by the next
/// object allocated there, which is a wake it cannot tell from a real one.  A
/// counter that is never reissued cannot do that, and a `u64` of them is not a
/// resource this tree can exhaust.
///
/// ## Where the counter has to live
///
/// In the **object**, not in the table that hands out descriptors.  `fork`
/// clones a descriptor's object, so two processes hold one pipe; a per-process
/// counter would give them two keys and they would never wake each other.  That
/// is the same defect as keying on a descriptor number, which is per process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitKey(u64);

/// Which naming rule a parked task's key follows.
///
/// Two rules rather than one widened key type, because the two name different
/// things: a futex word is a place in physical memory and a kernel object is an
/// identity the kernel issued.  Folding them into one `u64` would make a futex
/// key and an object key comparable, and nothing should ever compare them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitKeyKind {
    /// A futex word, named by its frame and offset.
    Word(FutexKey),
    /// A kernel object, named by the number the kernel issued it.
    Object(WaitKey),
}

/// Why a task is parked, recorded by the park and read by `QueryProcess`.
///
/// The state alone says asleep, blocked or waiting; this says what it waits
/// for.  A fresh or running task carries `None`, and every wake back to
/// `Runnable` clears the reason so a runnable task never reports a stale one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WaitReason {
    None,
    Sleep { until: u64 },
    Exit,
    Process(u32),
    Signal,
    Thread(u32),
    Object(WaitKeyKind),
}

impl WaitReason {
    /// The `(wait_kind, wait_detail)` pair the ABI record carries.
    pub(crate) fn kind_detail(self) -> (usize, usize) {
        match self {
            WaitReason::None => (abi::introspect::PROCESS_WAIT_NONE, 0),
            WaitReason::Sleep { until } => (abi::introspect::PROCESS_WAIT_SLEEP, until as usize),
            WaitReason::Exit => (abi::introspect::PROCESS_WAIT_EXIT, 0),
            WaitReason::Process(pid) => (abi::introspect::PROCESS_WAIT_PROCESS, pid as usize),
            WaitReason::Signal => (abi::introspect::PROCESS_WAIT_SIGNAL, 0),
            WaitReason::Thread(tid) => (abi::introspect::PROCESS_WAIT_THREAD, tid as usize),
            WaitReason::Object(key) => (
                abi::introspect::PROCESS_WAIT_OBJECT,
                match key {
                    WaitKeyKind::Word(word) => word.frame,
                    WaitKeyKind::Object(object) => object.value() as usize,
                },
            ),
        }
    }
}

/// The counter every object key comes from.
///
/// **One** for the tree, not one per kind of object: a key has to be unique
/// across everything a task might wait on, so a per-kind counter would let a
/// pipe and a timer share a number and a wake would reach a stranger.  It
/// starts at one because zero is what an uninitialised field holds, and a key
/// that was never issued must not look like one that was.
static NEXT_WAIT_KEY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

impl WaitKey {
    /// The key a counter's next value names.
    pub const fn from_counter(value: u64) -> WaitKey {
        WaitKey(value)
    }

    /// Issue a key no object has had before.
    ///
    /// Every kind of object calls **this**, which is what makes a pipe's key
    /// and an event's key comparable only by equality and never by accident:
    /// they come from one sequence, so two keys that differ are two objects.
    pub fn issue() -> WaitKey {
        // `Relaxed` orders nothing but the number, and two objects with keys in
        // either order are still two objects.
        WaitKey(NEXT_WAIT_KEY.fetch_add(1, core::sync::atomic::Ordering::Relaxed))
    }

    /// The number this key carries, for a boot line that reports it.
    pub const fn value(self) -> u64 {
        self.0
    }
}

impl FutexKey {
    /// The key `address` names, given the frame its page translates to.
    ///
    /// `page_size` is a parameter rather than a constant so the rule "same
    /// physical byte, same key" can be stated by a host test without a
    /// machine's page size, and so the offset cannot silently be taken at the
    /// wrong granule.
    pub const fn new(frame: usize, address: usize, page_size: usize) -> FutexKey {
        FutexKey {
            frame,
            offset: address % page_size,
        }
    }
}

/// One byte submit a task has in flight: the state a parked call leaves
/// behind for its own re-entry.
///
/// The byte submit parks the rewinding way, and the wake re-enters the call,
/// which re-runs it from the top with the same arguments.  What tells the
/// re-entry "you are the second half of a submit already handed to the
/// device" is this record, and nothing else: a first entry has none, and a
/// re-entry takes it.  The bounce is owned here, which is the borrowing
/// discipline RFC 0006 states made concrete -- the device reads and writes
/// kernel memory that outlives the wait, and the caller's buffer is a name
/// the copy-back keeps, not a borrow the device holds.
///
/// A forked child starts with `None`: the transfer in flight is the
/// caller's, and a child that inherited it would have two tasks believing
/// they own one bounce.
#[cfg(target_os = "none")]
pub(crate) struct ServiceSubmit {
    /// The token the request was submitted under, which the completion
    /// carries back and the answering path matches.
    pub(crate) token: async_io::RequestId,
    /// The bounce the device fills, owned by this record until the
    /// completion is taken.
    pub(crate) bounce: alloc::vec::Vec<u8>,
    /// The caller's buffer, as an address the first entry admitted writable.
    pub(crate) user_buffer: usize,
    /// The byte count the transfer moves and the completion answers with.
    pub(crate) length: usize,
}

/// One program the scheduler can run.
pub struct Task {
    /// Its name, for a boot line that reports what ran.
    pub name: &'static str,
    /// Where it is in its execution: everything the epilogue restores.
    pub(crate) context: Context,
    /// The pages it can reach, or `None` for a task sharing the kernel's own.
    pub(crate) space: Option<AddressSpace>,
    /// Whether it can run, is waiting for a deadline, or has finished.
    pub(crate) state: State,
    /// Why it is parked, cleared when it becomes runnable or finished.
    pub(crate) wait_reason: WaitReason,
    /// This process's identity, for the calls that ask who is running.
    ///
    /// The boot numbers the tasks it builds 1, 2, 3, with the boot itself as
    /// their parent; a forked child is numbered by the scheduler's counter and
    /// named by the process that forked it.  Either way the number is one the
    /// kernel assigned rather than one the program sent, which is the honest
    /// answer to a question about identity.
    pub(crate) pid: u32,
    /// This thread's own identity, and the pid of the process it belongs to.
    ///
    /// Two numbers where there was one, and the process is the one the earlier
    /// field holds: `GetPid` answers the process, a signal sent to the process
    /// reaches it, and a parent waits on it.  This one names **the unit of
    /// scheduling**, which is what `ListThreads` reports and what a join names.
    ///
    /// A task that never spawns a thread has the same number in both, because
    /// a one-thread process's thread is the process.  That is not an
    /// optimisation: it is what makes every existing caller of `GetPid`,
    /// `ListThreads` and `WaitProcessOf` keep answering what it answered
    /// before threads existed.
    pub(crate) tid: u32,
    /// The process that started this one.
    pub(crate) parent: u32,
    /// What the program answered `Exit` with, once it has exited.
    ///
    /// `None` while it runs: a status before the program chose one would be a
    /// number the kernel invented, and a parent waiting for that answer would
    /// read it as the program's own decision.
    pub(crate) status: Option<usize>,
    /// Whether this task has begun to exit and will run no more of its program.
    ///
    /// Set before the task is `Finished`, and the gap is what it is for.  An
    /// exit releases its process's descriptors only when no other thread is
    /// left to use them, and that release takes the registry's lock, so it
    /// cannot be one step with the scheduler's.  Two threads that exit together
    /// on two CPUs would each see the other still unfinished, and neither would
    /// release; this is what the second of them sees instead.
    pub(crate) exiting: bool,
    /// Whether the claim that began this exit found this task the process's
    /// last thread.  Written by `claim_exit`; read by `finish_task` so the
    /// two steps of one exit agree on the process's end.
    pub(crate) exiting_last: bool,
    /// The status the kernel ends this task with after a `SIGKILL` has
    /// requested its process end, or `None`.
    ///
    /// A termination request is not a signal record: it ignores the ring,
    /// the mask and any handler, and a task carrying it is finished by the
    /// scheduler instead of having its context installed.
    pub(crate) termination: Option<usize>,
    /// Whether a wait has consumed that status.
    ///
    /// A zombie is the pair of a finished task and an unreported status.  Once
    /// a wait answers it, the slot may be reused by a later spawn or fork
    /// without changing any task index held by the scheduler.
    pub(crate) status_reported: bool,
    /// When this main thread exited, relative to the scheduler's other exits.
    ///
    /// The anonymous wait answers the child that exited first, and a task
    /// vector ordered by admission is not ordered by exit.  The number is
    /// assigned once, when the main thread's status is recorded; zero is the
    /// value a task that has not exited carries and the first exit also gets
    /// zero, so the field is read only together with `status`.
    pub(crate) exit_order: u64,
    /// Where this program's fault handler lives, or `None` for a program that
    /// has none.
    ///
    /// A program installs one with `InstallExceptionHandler`, and a fault it
    /// takes is then **its** to answer rather than the kernel's to kill it
    /// for: the trap path resumes the program at this address with the fault's
    /// description in its registers, and `ReturnFromException` is the program
    /// saying it has finished with it.
    ///
    /// The address is a virtual one in the program's own space, so it is only
    /// meaningful together with the `space` this task runs through, which is
    /// why it lives here and not in the registry.
    pub(crate) handler: Option<usize>,
    /// The CPU slot this task last ran on, or `usize::MAX` before its first
    /// run.
    ///
    /// A task is not bound to a CPU: the only binding is the scheduler's
    /// `running` array, and leaving it is what a switch does.  So a task that
    /// was preempted, slept, blocked or exited and was then selected again may
    /// resume on a different CPU, and that is a migration.  The field is what
    /// makes one visible: without it a migrated task is indistinguishable from
    /// a task on its first run, and the boot could not say the mechanism ran.
    ///
    /// It is **not** an affinity.  Nothing pins a task to the CPU recorded
    /// here; the scheduler is free to place it anywhere, and the record only
    /// says where it was.
    pub(crate) last_cpu: usize,
    /// The last CPU other than the boot one this task ran on, or `usize::MAX`
    /// if it never did.
    ///
    /// A separate field from [`last_cpu`](Self::last_cpu), because the two
    /// answer different questions and only one of them survives a migration.
    /// `last_cpu` is where the task was a moment ago; this is whether it has
    /// **ever** run beside the boot CPU, and a task that is taken back by the
    /// boot CPU keeps the second answer while losing the first.
    ///
    /// The difference is what a boot's own evidence line turns on.  A program
    /// that ran hundreds of ticks on the started CPU and then finished on the
    /// boot one, a migration that `task migrations` reports, was a program
    /// that ran in parallel, and reading the CPU at the moment of its exit said
    /// it had not.  The gate required `program ended on cpu 1` and the boot
    /// printed `parallel, programs ended on 0`, both truthfully, because the
    /// program's last instruction happened to run on the other CPU.
    pub(crate) ran_off_boot_cpu: usize,
    /// The signals other processes have sent this one and not been taken.
    ///
    /// A fixed ring rather than a growable list: a sender that fills it has
    /// a target that is not consuming, and `Busy` is the answer that says so
    ///, an unbounded queue would be one process's runaway loop holding
    /// every other task's memory.  The depth is eight, which is what a boot
    /// whose programs exchange one signal needs and far short of a heap's
    /// worth.
    pub(crate) signals: [Option<PendingSignal>; TASK_SIGNAL_QUEUE],
    /// The mask whose bit `n` blocks signal `n`.
    ///
    /// A masked signal still queues, the sender's send succeeded and the
    /// target is not consuming, which is the ring's business, but a wait
    /// does not take it until something clears the bit.  `0` is the fresh
    /// task's mask: everything deliverable.
    pub(crate) signal_mask: u32,
    /// The mask a `SigSuspend` will put back when its signal answers.
    ///
    /// A suspend parks, and the wake resumes the **call**, which re-enters
    /// with the same argument: without this slot the retry could not tell
    /// the mask to restore from the mask it was told to run under, and the
    /// original would be lost to the suspend's own.  `None` is a task not
    /// inside a suspend.
    pub(crate) suspend_restore: Option<u32>,
    /// The absolute deadline of the blocking wait in flight, if one is.
    ///
    /// A wait whose answer is "zero, the wait ran out" parks the rewinding
    /// way, and the wake **re-enters the call**.  Re-entering recomputes
    /// what the call's arguments say, and a relative timeout recomputed is
    /// a new wait: the first entry stores its conversion here, the re-entry
    /// takes it and sees the clock has passed, and the wait that ran out
    /// answers instead of re-arming.  `None` is no wait in flight, and the
    /// task's own CPU is the only writer while the task runs, the same
    /// single-writer rule the suspend's restore slot keeps.
    pub(crate) wait_until: Option<u64>,
    /// The path this task's image was built from, as bytes.
    ///
    /// Written once, when the space is built, and read by `ImagePath`.  It is
    /// a copy of what the exec block also holds, and the copy exists because
    /// reading the block back needs the **program's** stack pointer, which a
    /// syscall does not have in hand: the task's saved context is where it
    /// last parked, not where it is running.  Measured: reading the block gave
    /// a pointer of zero.
    #[cfg(target_os = "none")]
    pub(crate) image_path: [u8; CURRENT_DIR_MAX],
    /// How many of `image_path`'s bytes are the path.
    ///
    /// Both fields are read only on a machine with programs: a host build has
    /// no `exec` and no `ImagePath` caller, so the pair is `none`-only and the
    /// gate that refuses a dead field has nothing to complain about.
    #[cfg(target_os = "none")]
    pub(crate) image_path_len: usize,
    /// The arguments the program was started with, as bytes.
    ///
    /// The exec block carries the same string in the program's own stack, and
    /// this copy exists for the reason `image_path`'s does: `ArgValue` is a
    /// syscall and a syscall has no program stack pointer to read the block
    /// through.  The bytes are the caller's, unchanged, which is what makes
    /// `ArgCount` one and `ArgValue(0)` the whole of what was passed: splitting
    /// on spaces is quoting's job and quoting is a program's decision.
    #[cfg(target_os = "none")]
    pub(crate) arguments: [u8; CURRENT_DIR_MAX],
    /// How many of `arguments`' bytes are the arguments.
    #[cfg(target_os = "none")]
    pub(crate) arguments_len: usize,
    /// The handles other processes have moved here, oldest first, waiting for
    /// this process to receive them.
    ///
    /// A move and not a copy: the donor's slot is gone when the send answers,
    /// so the mailbox is the handle's only home until `ReceiveHandle` installs
    /// it.  Four slots, and a full one is an error the sender is told rather
    /// than a drop nobody sees, which is the same reading `MAX_SERVICES`
    /// states for the service table.
    #[cfg(target_os = "none")]
    pub(crate) handle_mailbox: [Option<crate::syscall::table::Descriptor>; HANDLE_MAILBOX_SLOTS],
    /// Who sent each handle, beside it: the receive's log names the donor,
    /// which is what makes a transfer's two lines pair in one log.
    #[cfg(target_os = "none")]
    pub(crate) handle_senders: [u32; HANDLE_MAILBOX_SLOTS],
    /// The rights each moved handle arrives with, beside it.
    ///
    /// RFC 0008's mask, carried with the handle through the mailbox because
    /// the recipient never opened anything and has nothing to derive it from:
    /// the mask the donor granted is the only record of what the move meant.
    #[cfg(target_os = "none")]
    pub(crate) handle_rights: [u32; HANDLE_MAILBOX_SLOTS],
    /// How many of the mailbox's slots hold a handle.
    #[cfg(target_os = "none")]
    pub(crate) handle_mailbox_len: usize,
    /// The byte submit this task has in flight, if it has one.
    ///
    /// One, not a queue: the call is synchronous-parking, so a task can have
    /// at most one, and the record is the re-entry's discriminator rather
    /// than a table the kernel walks.  `None` is a task that is not inside a
    /// byte submit, which is every task most of the time.
    #[cfg(target_os = "none")]
    pub(crate) service_submit: Option<ServiceSubmit>,
    /// The directory a relative path is resolved against, as bytes.
    ///
    /// `AT_FDCWD` used to mean "the root" everywhere, which made
    /// `SetCurrentDir` a call that could not exist: a program that changed it
    /// would have changed nothing.  The directory is a fixed buffer rather
    /// than a `String` because a task is not allowed to allocate, and a path
    /// past the buffer is refused by the call that would set it rather than
    /// /// truncated here.
    pub(crate) current_dir: [u8; CURRENT_DIR_MAX],
    /// How many of `current_dir`'s bytes are the path.
    pub(crate) current_dir_len: usize,
    /// The name a program gave itself with `Prctl`'s `PR_SET_NAME`, and its
    /// length.
    ///
    /// A separate buffer from `name`, which is the boot's own label for the
    /// task and is `&'static str`: this one a program writes at run time and
    /// reads back, so it is a fixed array with a length rather than a slice.
    /// Sixteen bytes is the ABI's bound, and the reason the record can be
    /// copied out without an allocation.
    pub(crate) process_name: [u8; PROCESS_NAME_MAX],
    /// How many of `process_name`'s bytes are the name.
    pub(crate) process_name_len: usize,
    /// The CPUs this process may run on, one bit per CPU slot.
    ///
    /// **This is an affinity**, and it is the one field the scheduler filters
    /// placement by: a task whose bit for a CPU is clear is not a candidate on
    /// that CPU, at either scan in `next_runnable`.  The default is every bit
    /// set, so a task nobody pinned runs anywhere, and `SchedSetAffinity` is
    /// the only writer.
    ///
    /// It is separate from `last_cpu` on purpose: that one says where the task
    /// was, this says where it may be, and a scheduler that read one for the
    /// other would pin every task to the CPU it first ran on.
    ///
    /// The value is a **width**, and the width is bounded by the ABI rather
    /// than by taste: an unpinned task's mask is read back through a syscall,
    /// and a return word at or above `usize::MAX - 14` is an **error code**.
    /// `u64::MAX` is therefore not a legal answer, which is what the first
    /// version of the exercise found.  The default is every bit the machine
    /// could have and nothing above the ABI's ceiling, so a caller reads back
    /// a mask rather than an error it did not cause.
    pub(crate) cpu_affinity: u64,
    /// The user and group this process runs as.
    ///
    /// What `GetUid` and `GetGid` answer, and what a fork or spawn copies to
    /// its child.  `SetUid` and `SetGid` lower both across every task of the
    /// process (RFC 0050); the field is on the task because a process is what
    /// runs as an identity and a second table keyed by pid would be the same
    /// fact in two places.
    pub(crate) user_id: security::token::UserId,
    /// The process's primary group, for the reason `user_id` gives.
    pub(crate) group_id: security::token::GroupId,
    /// The handlers a program installed, by signal number.
    ///
    /// An installed handler changes what a send **does**: the signal is
    /// delivered, the program's context redirected to the handler with the
    /// record in its argument registers, rather than queued for a wait.
    /// `None` is the default, which is the queue.
    pub(crate) signal_handlers: [Option<usize>; SIGNAL_COUNT],
    /// A signal waiting to be delivered, on the task's next install.
    ///
    /// The task that owns this may be running on another CPU, whose trap
    /// frame is live, a context the kernel must not reach into mid-flight.
    /// So the send only records, and the one place that copies this task's
    /// context into a frame the epilogue is about to resume is where the
    /// redirection happens.
    pub(crate) delivery: Option<PendingSignal>,
    /// The **whole context** a delivery displaced, waiting for the handler's
    /// `SigReturn`.
    ///
    /// The delivery redirects the program's registers to the record, and the
    /// program was interrupted between two instructions that were budgeting
    /// **no call at all**, an address computed into a register with its load
    /// one instruction ahead is the measured case, and a handler that runs on
    /// the interrupted registers destroys exactly such a value by every rule
    /// of its own calling convention.  Six words saved here would cover the
    /// argument registers and nothing else; the whole context is what makes
    /// the delivery transparent, and the task already stores one for a
    /// preemption, so the shape costs nothing new.  `SigReturn` is the only
    /// thing that takes it out.
    pub(crate) delivery_saved: Option<Context>,
}

/// How many signals the ABI defines, `1..=31`, and therefore the width of
/// a handler table indexed by signal.
pub(crate) const SIGNAL_COUNT: usize = 32;

impl Task {
    /// The handler a program installed for `signal`, if it did.
    pub(crate) fn signal_handler_for(&self, signal: usize) -> Option<usize> {
        self.signal_handlers.get(signal).copied().flatten()
    }

    /// Install (or withdraw, with `None`) the handler for one signal.
    pub(crate) fn set_signal_handler(&mut self, signal: usize, handler: Option<usize>) {
        self.signal_handlers[signal] = handler;
    }

    /// Take a pending delivery, if the task has one.
    pub(crate) fn take_delivery(&mut self) -> Option<PendingSignal> {
        self.delivery.take()
    }
}

/// A signal one process sent another, waiting to be taken.
///
/// The sender travels **with** the signal: a signal without a sender is one
/// the receiver cannot blame, and the record `WaitSignal` answers is the
/// three of these fields, not a number alone.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingSignal {
    /// Which signal, `1..=31`, the range the ABI validates at the call.
    pub(crate) signal: usize,
    /// The process that sent it.
    pub(crate) sender_pid: u32,
    /// One word the sender chose, and the kernel never reads.
    pub(crate) payload: usize,
}

/// The most bytes a current directory may hold.
///
/// The mount path bound, which is the longest path any call names, so a
/// directory a program can enter is one it can also name back.
pub const CURRENT_DIR_MAX: usize = 255;

/// How many handles one process's mailbox holds.
///
/// Four, and a full one is an error the sender is told: a mailbox with no
/// bound is a memory leak with a polite name, the same reading the service
/// queue's capacity takes, and four is more than the exercise and the
/// supervisor together need.
pub const HANDLE_MAILBOX_SLOTS: usize = 4;

impl Task {
    /// Move a handle into the mailbox, or answer `WouldBlock` when it is
    /// full.
    ///
    /// The slot's sender is recorded beside the handle, because the receive's
    /// log names the donor and a transfer whose two lines do not pair is a
    /// transfer a reader cannot follow.
    #[cfg(target_os = "none")]
    pub(crate) fn push_handle(
        &mut self,
        descriptor: crate::syscall::table::Descriptor,
        donor: u32,
        rights: u32,
    ) -> Result<(), (abi::Error, crate::syscall::table::Descriptor)> {
        let Some(index) = self.handle_mailbox.iter().position(|slot| slot.is_none()) else {
            // The mailbox is the handle's only home now: a full one answers
            // the handle back, which is what makes a full mailbox an error
            // the sender can recover from rather than a drop nobody sees.
            return Err((abi::Error::WouldBlock, descriptor));
        };
        self.handle_mailbox[index] = Some(descriptor);
        self.handle_senders[index] = donor;
        self.handle_rights[index] = rights;
        self.handle_mailbox_len += 1;
        Ok(())
    }

    /// Take the oldest moved handle with the process that sent it, or `None`
    /// when the mailbox is empty.
    #[cfg(target_os = "none")]
    pub(crate) fn take_handle(&mut self) -> Option<(crate::syscall::table::Descriptor, u32, u32)> {
        let index = self.handle_mailbox.iter().position(|slot| slot.is_some())?;
        let taken = self.handle_mailbox[index].take();
        let donor = self.handle_senders[index];
        let rights = self.handle_rights[index];
        let last = self.handle_mailbox_len - 1;
        // The handles, the donors and the rights shift down together, so the
        // three stay paired: a mask read beside the wrong handle would grant
        // one handle's rights to another, and a mailbox that left its handles
        // in place would drop the second one when the last slot is cleared.
        // A descriptor is not `Copy`, so the handles move one slot at a time.
        for slot in index..last {
            self.handle_mailbox[slot] = self.handle_mailbox[slot + 1].take();
        }
        self.handle_senders.copy_within(index + 1..last + 1, index);
        self.handle_rights.copy_within(index + 1..last + 1, index);
        self.handle_mailbox[last] = None;
        self.handle_senders[last] = 0;
        self.handle_rights[last] = 0;
        self.handle_mailbox_len -= 1;
        taken.map(|descriptor| (descriptor, donor, rights))
    }

    /// Drain every handle still waiting in this task's mailbox and reset all
    /// mailbox metadata so a reused task slot starts clean.
    #[cfg(target_os = "none")]
    pub(crate) fn drain_handle_mailbox(
        &mut self,
    ) -> alloc::vec::Vec<crate::syscall::table::Descriptor> {
        let mut drained = alloc::vec::Vec::new();
        for slot in &mut self.handle_mailbox {
            if let Some(descriptor) = slot.take() {
                drained.push(descriptor);
            }
        }
        self.handle_senders = [0; HANDLE_MAILBOX_SLOTS];
        self.handle_rights = [0; HANDLE_MAILBOX_SLOTS];
        self.handle_mailbox_len = 0;
        drained
    }
}

/// The most bytes a `PR_SET_NAME` name may hold.
///
/// The common ABI's bound, and the size of the task's own buffer: a name is
/// copied in, read back and compared, and a longer one would be a string a
/// caller could hold that the kernel silently shortened.
pub const PROCESS_NAME_MAX: usize = 16;

/// How many unsent signals one task holds.
pub(crate) const TASK_SIGNAL_QUEUE: usize = 8;

impl Task {
    /// Take the oldest pending signal the mask does not block.
    ///
    /// A masked signal stays queued: the wait that skipped it is not a
    /// refusal, it is "not yet", and the day the bit clears the ring
    /// answers.
    pub(crate) fn take_signal(&mut self) -> Option<PendingSignal> {
        let mask = self.signal_mask;
        let taken = self.signals.iter_mut().find(|slot| match slot {
            Some(pending) => mask & (1 << pending.signal) == 0,
            None => false,
        });
        taken.and_then(|slot| slot.take())
    }

    /// Whether a pending signal the mask names is queued.
    pub(crate) fn pending_signal_in(&self, mask: u32) -> bool {
        self.signals
            .iter()
            .any(|slot| matches!(slot, Some(pending) if mask & (1 << pending.signal) != 0))
    }

    /// Take the oldest pending signal the mask names.
    ///
    /// The mask is the reader's own selection, a signalfd's, and not the
    /// task's: the point of taking a signal through a descriptor is that the
    /// program held it back from delivery and reads it by fd instead, so the
    /// task's own mask does not filter here.  A signal outside the mask stays
    /// queued, the same "not yet" a masked wait leaves, and the day a
    /// descriptor naming it reads, the ring answers.
    pub(crate) fn take_signal_in(&mut self, mask: u32) -> Option<PendingSignal> {
        let taken = self.signals.iter_mut().find(|slot| match slot {
            Some(pending) => mask & (1 << pending.signal) != 0,
            None => false,
        });
        taken.and_then(|slot| slot.take())
    }

    /// Queue a signal another process sent, or refuse when the ring is full.
    pub(crate) fn queue_signal(
        &mut self,
        signal: usize,
        sender_pid: u32,
        payload: usize,
    ) -> Result<(), abi::Error> {
        let slot = self
            .signals
            .iter_mut()
            .find(|slot| slot.is_none())
            .ok_or(abi::Error::Busy)?;
        *slot = Some(PendingSignal {
            signal,
            sender_pid,
            payload,
        });
        Ok(())
    }

    /// A task that starts at `entry`, with its stack at `stack_top`, in
    /// `space`.
    #[cfg(target_os = "none")]
    pub fn new(name: &'static str, entry: usize, stack_top: usize, space: AddressSpace) -> Task {
        Task {
            name,
            context: starting_context(entry, stack_top),
            space: Some(space),
            state: State::Runnable,
            wait_reason: WaitReason::None,
            pid: 0,
            tid: 0,
            parent: 0,
            status: None,
            exiting: false,
            exiting_last: false,
            termination: None,
            status_reported: false,
            exit_order: 0,
            handler: None,
            last_cpu: usize::MAX,
            ran_off_boot_cpu: usize::MAX,
            signals: [const { None }; TASK_SIGNAL_QUEUE],
            signal_mask: 0,
            suspend_restore: None,
            wait_until: None,
            #[cfg(target_os = "none")]
            image_path: [0; CURRENT_DIR_MAX],
            #[cfg(target_os = "none")]
            image_path_len: 0,
            #[cfg(target_os = "none")]
            arguments: [0; CURRENT_DIR_MAX],
            #[cfg(target_os = "none")]
            arguments_len: 0,
            #[cfg(target_os = "none")]
            handle_mailbox: [const { None }; HANDLE_MAILBOX_SLOTS],
            #[cfg(target_os = "none")]
            handle_senders: [0; HANDLE_MAILBOX_SLOTS],
            #[cfg(target_os = "none")]
            handle_rights: [0; HANDLE_MAILBOX_SLOTS],
            #[cfg(target_os = "none")]
            handle_mailbox_len: 0,
            #[cfg(target_os = "none")]
            service_submit: None,
            current_dir: {
                let mut dir = [0u8; CURRENT_DIR_MAX];
                dir[0] = b'/';
                dir
            },
            current_dir_len: 1,
            process_name: [0; PROCESS_NAME_MAX],
            process_name_len: 0,
            cpu_affinity: crate::scheduler::UNPINNED_AFFINITY,
            user_id: security::token::ROOT_USER_ID,
            group_id: security::token::ROOT_GROUP_ID,
            signal_handlers: [const { None }; SIGNAL_COUNT],
            delivery: None,
            delivery_saved: None,
        }
    }

    /// A task that shares the kernel's address space.
    ///
    /// For a test, and for a machine whose `enter_user` has no path: a task
    /// with no pages is one that would fault the moment it ran, so this exists
    /// to exercise the rotation and nothing else.
    pub fn without_space(name: &'static str) -> Task {
        Task::new_without_space(name, 0, 0)
    }

    /// A task that starts at `entry` on `stack_top` and holds no space.
    ///
    /// The body of [`Self::without_space`], and the constructor a spawned
    /// thread uses: a thread's process already holds the space, so the thread
    /// itself carries none and reaches the pages through its pid.  The two
    /// callers differ only in whether the entry is real, which is why this
    /// takes it and the test-shaped one does not.
    ///
    /// Not gated to the target: `without_space` is built on it and is itself
    /// ungated, so a doc build -- which is neither the target nor the tests --
    /// would otherwise have a constructor calling one that did not exist.
    /// Nothing here touches a page table or a machine, so nothing needs a gate.
    pub(crate) fn new_without_space(name: &'static str, entry: usize, stack_top: usize) -> Task {
        Task {
            name,
            context: starting_context(entry, stack_top),
            space: None,
            state: State::Runnable,
            wait_reason: WaitReason::None,
            pid: 0,
            tid: 0,
            parent: 0,
            status: None,
            exiting: false,
            exiting_last: false,
            termination: None,
            status_reported: false,
            exit_order: 0,
            handler: None,
            last_cpu: usize::MAX,
            ran_off_boot_cpu: usize::MAX,
            signals: [const { None }; TASK_SIGNAL_QUEUE],
            signal_mask: 0,
            suspend_restore: None,
            wait_until: None,
            #[cfg(target_os = "none")]
            image_path: [0; CURRENT_DIR_MAX],
            #[cfg(target_os = "none")]
            image_path_len: 0,
            #[cfg(target_os = "none")]
            arguments: [0; CURRENT_DIR_MAX],
            #[cfg(target_os = "none")]
            arguments_len: 0,
            #[cfg(target_os = "none")]
            handle_mailbox: [const { None }; HANDLE_MAILBOX_SLOTS],
            #[cfg(target_os = "none")]
            handle_senders: [0; HANDLE_MAILBOX_SLOTS],
            #[cfg(target_os = "none")]
            handle_rights: [0; HANDLE_MAILBOX_SLOTS],
            #[cfg(target_os = "none")]
            handle_mailbox_len: 0,
            #[cfg(target_os = "none")]
            service_submit: None,
            current_dir: {
                let mut dir = [0u8; CURRENT_DIR_MAX];
                dir[0] = b'/';
                dir
            },
            current_dir_len: 1,
            process_name: [0; PROCESS_NAME_MAX],
            process_name_len: 0,
            cpu_affinity: crate::scheduler::UNPINNED_AFFINITY,
            user_id: security::token::ROOT_USER_ID,
            group_id: security::token::ROOT_GROUP_ID,
            signal_handlers: [const { None }; SIGNAL_COUNT],
            delivery: None,
            delivery_saved: None,
        }
    }

    /// Clear everything that belonged to the image this task was running.
    ///
    /// `exec` replaces a task's space and its context, and the two are only
    /// half of what a process *is*: the fault handler, the signal mask, the
    /// queued signals, the per-signal handlers, and a delivery mid-flight all
    /// belong to the program that installed them.  They survived into the new
    /// image, so a program that exec'd inherited the previous program's fault
    /// handler, its mask and its undelivered signals, which is a channel
    /// between two images that never agreed to share anything.
    ///
    /// What is **not** cleared here is deliberate:
    ///
    /// - the pid, the parent and the exit status, because `exec` replaces a
    ///   program in a process and the process is the same one afterwards;
    /// - the descriptors the image left open, because closing them is
    ///   `close_on_exec`'s job and it closes only the ones marked, which is a
    ///   different rule with its own call;
    /// - `last_cpu` and `ran_off_boot_cpu`, because they are the scheduler's
    ///   record of where this *task* ran, not the program's;
    /// - the space and the context, because the caller replaces those itself
    ///   and a method that also did would be a second owner of the same two
    ///   fields.
    ///
    /// Compiled for the target and for the tests, and nowhere else: the exec
    /// path is its one production caller and a host has none, so a host build
    /// with no test would have this method and no caller.
    #[cfg(any(target_os = "none", test))]
    pub(crate) fn clear_image_state(&mut self) {
        self.handler = None;
        self.wait_reason = WaitReason::None;
        self.signal_mask = 0;
        self.suspend_restore = None;
        self.signal_handlers = [const { None }; SIGNAL_COUNT];
        self.signals = [const { None }; TASK_SIGNAL_QUEUE];
        // A delivery mid-flight is one the old image's handler was about to
        // run.  Clearing `delivery` without clearing what it displaced would
        // leave a saved context no `SigReturn` will ever claim.
        self.delivery = None;
        self.delivery_saved = None;
    }

    /// The address space's root, which is what a switch writes.
    #[cfg(target_os = "none")]
    pub fn root(&self) -> Option<usize> {
        self.space.as_ref().map(AddressSpace::root)
    }

    /// A host has no root to switch to, but it does hold the space.
    ///
    /// Reading the field rather than returning a bare `None` keeps the host
    /// build honest about the type: a task on a host *has* no address space,
    /// and the check that says so is this one touching the field it would use.
    #[cfg(not(target_os = "none"))]
    pub fn root(&self) -> Option<usize> {
        self.space.as_ref().map(|_| None).unwrap_or(None)
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The process that started this one.
    pub fn parent(&self) -> u32 {
        self.parent
    }

    /// What this process exited with, once it has exited.
    pub fn status(&self) -> Option<usize> {
        self.status
    }

    /// Copy the parent's affinity, and the identity beside it.
    ///
    /// A fork's child inherits what its parent was allowed to run on, for the
    /// same reason it inherits the identity: a child that could run anywhere
    /// while its parent was pinned would be a pin the parent did not get.
    /// Record the path this task's image was built from.
    #[cfg(target_os = "none")]
    pub(crate) fn set_image_path(&mut self, path: &str) {
        let bytes = path.as_bytes();
        let length = bytes.len().min(self.image_path.len());
        self.image_path[..length].copy_from_slice(&bytes[..length]);
        self.image_path_len = length;
    }

    /// Record the arguments this program was started with.
    ///
    /// Truncated rather than refused, for the reason `set_image_path` does the
    /// same: the exec block already holds the caller's string whole and a
    /// program that reads it through the block gets all of it, so this copy is
    /// the syscall's view and a bound on it is a bound on `ArgValue`'s answer.
    #[cfg(target_os = "none")]
    pub(crate) fn set_arguments(&mut self, arguments: &str) {
        let bytes = arguments.as_bytes();
        let length = bytes.len().min(self.arguments.len());
        self.arguments[..length].copy_from_slice(&bytes[..length]);
        self.arguments_len = length;
    }

    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn inherit_affinity(&mut self, affinity: u64) {
        self.cpu_affinity = affinity;
    }

    /// Copy `(uid, gid)` from the process that forked this one.
    ///
    /// A fork's own inheritance call rather than two field writes at the call
    /// site: the pair is one fact, and a caller that set one and forgot the
    /// other would be a process with a user and no group.
    #[cfg(any(test, target_os = "none"))]
    pub(crate) fn inherit_identity(
        &mut self,
        identity: (security::token::UserId, security::token::GroupId),
    ) {
        self.user_id = identity.0;
        self.group_id = identity.1;
    }

    /// Name this process and its parent.
    ///
    /// The boot calls this once per task it builds, with the boot as the
    /// parent; a fork calls it with the forking process's pid, which is how a
    /// child of a program differs from a child of the boot.
    ///
    /// The thread id starts equal to the pid, which is the one-thread process
    /// this call describes: a process that never spawns has one thread, and
    /// that thread *is* the process.  The crate's own thread-spawn constructor
    /// is what gives a spawned thread a number of its own, so a caller that
    /// only names a process keeps the identity this line wrote.
    pub fn identify(&mut self, pid: u32, parent: u32) {
        self.pid = pid;
        self.tid = pid;
        self.parent = parent;
    }

    /// Give this thread a number of its own.
    ///
    /// Called only by the spawn that creates a second thread in a process that
    /// already exists, so the two numbers differ exactly for the tasks that
    /// are threads of a group.  `pid` is the process it belongs to, which is
    /// the id `GetPid` and a signal name and a parent waits on.
    ///
    /// Gated to the target and the tests, the two configurations that have a
    /// caller: the thread spawn is machine-only and the tests exercise the
    /// identity split directly, so a doc build would otherwise carry a method
    /// nothing calls.
    #[cfg(any(target_os = "none", test))]
    pub(crate) fn name_thread(&mut self, tid: u32, pid: u32, parent: u32) {
        self.tid = tid;
        self.pid = pid;
        self.parent = parent;
    }

    /// This thread's own identity.
    pub fn tid(&self) -> u32 {
        self.tid
    }

    /// The context a switch installs.
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// The context a switch installs, for a caller replacing it.
    pub fn context_mut(&mut self) -> &mut Context {
        &mut self.context
    }
}

/// The context a program begins with.
///
/// Delegated to the machine, because what a frame holds is the machine's: on
/// aarch64 every register but `x0` and `ELR_EL1`, on x86_64 the five words
/// `iretq` pops.  A kernel that built one by naming fields would be a kernel
/// written against one architecture, which is exactly what this file was
/// before the second machine had a ring 3.
pub fn starting_context(entry: usize, stack_top: usize) -> Context {
    arch::starting_context(entry, stack_top)
}
