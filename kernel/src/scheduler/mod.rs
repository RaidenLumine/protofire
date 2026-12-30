//! kernel/src/scheduler/mod.rs
//!
//! A boot's programs, taking turns, and the fork and exec that change what a
//! task is.
//!
//! A task here is a saved `Context`, the whole trap frame, and the address
//! space it runs in.  There is no kernel stack per task, because a task never
//! has one of its own to be suspended on: a program runs at ring 3, so the
//! only time it is inside the kernel is inside a trap, and the trap path's
//! frame *is* its saved state.
//!
//! ## The three files
//!
//! | File | What it holds |
//! |---|---|
//! | [`task`] | what a task is: its context, its space, its state |
//! | [`core`] | the tasks, the current one, and the switch |
//! | this file | the installed scheduler and the questions a trap asks it |
//!
//! The split is by subject: a reader asking "what is a task" reads `task`, one
//! asking "how does a switch work" reads `scheduler`, and one asking "who is
//! runnable" reads the free functions here, which are what the trap path, the
//! timer's handler and the idle loop call.
//!
//! A real scheduler decides by priority, by how long a task has run, and by
//! what it is waiting for.  Those are decisions about *when* to switch.  This
//! kernel switches at two moments: a program made a call, and the timer fired.
//! Both are the machine's, not the policy's, so the policy is "the next one",
//! and saying so is more useful than a weight table that decides nothing.

//! It was one structure reached through a `SyncUnsafeCell` with no lock, which
//! was sound only because one CPU ever wrote it.  A second CPU taking a timer
//! tick reaches `preempt`, and a second CPU serving a call reaches `advance`:
//! two `&mut Scheduler` over one `Vec<Task>` is undefined behaviour, and the
//! symptom, a task resumed with another CPU's context, is a fault far from its
//! cause.
//!
//! So every entry below takes one lock.  It is a **global** lock and not one
//! queue per CPU, and the choice is deliberate.  A task is already free to be
//! placed anywhere, nothing pins it, the `running` array is the only binding,
//! and leaving it is what every switch does, so what a sharded scheduler adds
//! is a *decision* about contention, and this kernel has no load to produce the
//! cost the lock is paying.
//!
//! What a per-CPU queue does **not** need here is a TLB shootdown, and the
//! earlier version of this paragraph said it did.  Every machine's
//! `switch_address_space` is a whole-TLB flush, so the CPU that leaves a task
//! has already discarded its translations, and a task taken elsewhere costs one
//! flush.  The broadcast is for the **shared** kernel tables, and it is
//! [`crate::shootdown`]'s.
//!
//! The lock masks interrupts while it is held, which is what keeps a tick from
//! arriving on this CPU mid-update and taking the lock again.  Callers that
//! take several of these entry points in sequence are holding nothing between
//! them, so the nesting that would deadlock does not exist.

pub mod core;
pub mod task;

pub use core::Claim;
pub use core::FaultFact;
pub use core::ProcessSnapshot;
pub use core::Scheduler;
pub use core::wait::PidWait;
pub use core::wait::ThreadWait;
pub use task::Task;
pub use task::starting_context;

use arch::CallFrame;

#[cfg(target_os = "none")]
use crate::address_space::AddressSpace;
use crate::scheduler::task::FutexKey;
use crate::scheduler::task::WaitKey;
use crate::scheduler::task::WaitKeyKind;

/// The scheduler the boot installed, behind the lock every CPU takes.
///
/// A `static` for the same reason the syscall registry is one: a supervisor
/// call arrives from a trap with no context to be handed anything, so the table
/// it needs has to be reachable without one.
static SCHEDULER: sync::Mutex<Option<Scheduler>> = sync::Mutex::new(None);

/// Run `f` with the installed scheduler, holding the lock.
///
/// One place that spells the lock, so no entry point can forget it and no
/// caller can hold it across another.  The closure receives the `Option`
/// rather than the scheduler because "nothing installed" is a state every
/// entry point answers differently.
///
/// ## The lock order
///
/// **The registry's lock is taken before the scheduler's, and never the other
/// way.**  Both are `sync::Mutex`, which masks interrupts and is not
/// reentrant, so one task taking them in one order and then the other spins
/// for ever on one CPU, and two CPUs doing it wait for each other -- on a
/// machine where this lock is one global value, so every CPU waits.
///
/// The registry's side may take this one: a handler that asks who owns a
/// descriptor, what the current directory is or whether a signal is pending
/// runs under the registry's lock and reaches the scheduler.  What may not
/// happen is this lock held while the registry's is taken, and three calls
/// used to do exactly that from inside a `with_scheduler` closure:
/// `syscall::read_file` (while an image was built), `syscall::inherit` (while
/// a fork copied descriptors) and `syscall::close_on_exec` (while an exec
/// cleared them).  All three are taken **before** the lock now, by
/// `exec_current`, `spawn_process` and `fork_current` below.
fn with_scheduler<R>(f: impl FnOnce(&mut Option<Scheduler>) -> R) -> R {
    let mut guard = SCHEDULER.lock();
    f(&mut guard)
}

/// The CPU this call is running on, which is the one a switch belongs to.
///
/// Read before the lock is taken, from the machine's own register, so it cannot
/// change while the lock is held and cannot be confused with another CPU's.
fn this_cpu() -> usize {
    crate::per_cpu::current_slot()
}

/// Install the scheduler the boot built.
///
/// # Safety
///
/// Called once, before any program runs.
pub unsafe fn install(scheduler: Scheduler) {
    // SAFETY: the caller promises this is the only write and that it happens
    // before EL0 is entered.  The lock is what makes the write visible to a
    // second CPU that installs a trap later.
    *SCHEDULER.lock() = Some(scheduler);
}

/// The status a process dies with when a fault no resolver answered.
///
/// A program's own `Exit` carries the status the program chose; a death by
/// fault carries one the kernel chose, and the two must never be mistakable.
/// 139 is the shape the wider world gives a process killed by its own bad
/// memory access, 128 plus the signal number, and this kernel's meaning is
/// written here rather than borrowed from there: the program died of a fault,
/// not of an exit, and the boot line that reports the death names the fault
/// beside it.
pub const FAULT_STATUS: usize = 139;

/// Kill the running process: its task becomes `Finished` with
/// [`FAULT_STATUS`], and whatever runs next is installed into the frame.
///
/// Called from the machines' fault tails, with the fault's vector, the
/// address it named and whether the access was a write, after the diagnostic
/// has printed; the line above the death says what the access was, this line
/// says who paid for it.  A fault in **kernel** code never reaches here: the
/// machines' tails ask `is_user_context` first, and a fault the kernel takes
/// is still the machine stopping, because a kernel that cannot trust its own
/// translations has nothing left to schedule for.
///
/// The direction is `Option` and it is the machine's answer, not this
/// function's: a device's line has none, a page fault has one, and a handler
/// that was told "read" for a write is a handler a copy-on-write cannot be
/// built on.
///
/// The task's space is **not** released here.  The CPU taking the fault has
/// the task's root installed, and the exclusion the exits rely on, every
/// task finished, every other CPU told, does not hold; the space goes back
/// with the rest at the machine's end, the same deferral an exit takes.
pub fn die_from_fault(
    frame: &mut arch::Context,
    vector: usize,
    address: usize,
    write: Option<bool>,
) {
    // The fact is recorded before either path takes it, because both are
    // faults: one a program's handler answered and one that killed it.  The
    // listing reports both and says which, which is the difference between a
    // program that handled its faults and a program that did not.
    record_fault(FaultFact {
        pid: current_pid().unwrap_or(0),
        vector,
        address,
        instruction_pointer: arch::resume_address(frame),
        stack_pointer: arch::stack_pointer(frame),
        handled_by_program: false,
    });
    // A program that installed a handler takes the fault itself: the handler
    // is entered with the fault's vector, address and direction in the three
    // argument registers, and `ReturnFromException` is how it comes back.  The
    // frame is replaced with one that resumes at the handler, so the trap
    // path's own restore returns **into the program's handler** rather than
    // into the instruction that faulted.
    if hand_the_fault_to_the_program(frame, vector, address, write) {
        // The handler took it, and the record says so: the fault is not the
        // program's death, and a listing that could not tell the two apart
        // would report every handled fault as a death.
        mark_fault_handled();
        return;
    }
    arch::serial::write_str("protofire: process ");
    arch::serial::write_u32(current_pid().unwrap_or(0));
    arch::serial::write_str(" died from a fault at ");
    arch::serial::write_hex(address as u64);
    arch::serial::write_str(" (vector ");
    arch::serial::write_u32(vector as u32);
    arch::serial::write_str("), status ");
    arch::serial::write_u32(FAULT_STATUS as u32);
    arch::serial::write_str(", rip ");
    arch::serial::write_hex(arch::resume_address(frame) as u64);
    arch::serial::write_str(", rsp ");
    arch::serial::write_hex(arch::stack_pointer(frame) as u64);
    arch::serial::write_str("\n");
    end_current(frame, FAULT_STATUS);
}

/// End the running task with `status`, and its process if it was the last.
///
/// The one way out, whether the program called `Exit` or a fault ended it: a
/// descriptor is the process's, and a process that ends releases every slot it
/// owned, the same `Drop` a `Close` runs, which for a pipe end is what moves
/// the pipe's count and ends a reader's wait.  Two exits that each did their
/// own part of this is how a fault came to leave every slot taken.
///
/// A thread that is not the last releases nothing.  What its siblings opened
/// is theirs to go on using.
///
/// The release comes before the exit, because the exit's wake is what a reader
/// parked on one of those pipes is waiting for, and it is made outside the
/// scheduler's lock, because it takes the registry's.
pub fn end_current(frame: &mut arch::Context, status: usize) -> arch::CallOutcome {
    let cpu = this_cpu();
    let ended = with_scheduler(|scheduler| scheduler.as_mut()?.begin_exit(cpu));
    match ended {
        Some((pid, true)) => release_descriptors_for(pid),
        Some((_, false)) => abandon_current_submit(cpu),
        None => {}
    }
    advance_with_status(frame, true, status)
}

/// Abandon any in-flight block submit held by the task currently running on `cpu`.
fn abandon_current_submit(cpu: usize) {
    #[cfg(not(target_os = "none"))]
    let _ = cpu;
    #[cfg(target_os = "none")]
    {
        let record = with_scheduler(|scheduler| {
            let scheduler = scheduler.as_mut()?;
            let index = scheduler.running.get(cpu).copied().flatten()?;
            scheduler.tasks.get_mut(index)?.service_submit.take()
        });
        if let Some(record) = record {
            crate::service::block::abandon(record.token, record.bounce);
        }
    }
}

/// Abandon any in-flight block submit held by task slot `index`.
fn abandon_task_submit_at(index: usize) {
    #[cfg(not(target_os = "none"))]
    let _ = index;
    #[cfg(target_os = "none")]
    {
        let record = with_scheduler(|scheduler| {
            scheduler
                .as_mut()?
                .tasks
                .get_mut(index)?
                .service_submit
                .take()
        });
        if let Some(record) = record {
            crate::service::block::abandon(record.token, record.bounce);
        }
    }
}

/// Release every descriptor `pid` owns, drain its handle mailbox, abandon any
/// in-flight block submit, and report how many descriptors went back.
///
/// Called outside the scheduler's lock: the registry and block service have
/// their own locks and the order is scheduler-then-registry (see
/// `with_scheduler`'s lock-order note).
fn release_descriptors_for(pid: u32) {
    #[cfg(target_os = "none")]
    let (mailbox, submits) = with_scheduler(|scheduler| {
        let mut mailbox = alloc::vec::Vec::new();
        let mut submits = alloc::vec::Vec::new();
        if let Some(scheduler) = scheduler.as_mut() {
            for task in &mut scheduler.tasks {
                if task.pid == pid {
                    mailbox.extend(task.drain_handle_mailbox());
                    if let Some(record) = task.service_submit.take() {
                        submits.push(record);
                    }
                }
            }
        }
        (mailbox, submits)
    });
    if let Some(released) = crate::syscall::release_owned(pid)
        && released > 0
    {
        arch::serial::write_str("protofire: process ");
        arch::serial::write_u32(pid);
        arch::serial::write_str(" released ");
        arch::serial::write_u32(released as u32);
        arch::serial::write_str(" descriptor(s)\n");
    }
    #[cfg(target_os = "none")]
    {
        if !mailbox.is_empty() {
            crate::syscall::table::release_descriptors(mailbox);
        }
        for record in submits {
            crate::service::block::abandon(record.token, record.bounce);
        }
    }
}

/// Claim the task `cpu` runs when a signal marked it for termination, release
/// its descriptors when it is the process's last thread, and answer the
/// status to finish it with.
fn claim_terminated_current(cpu: usize) -> Option<usize> {
    let claim = with_scheduler(|scheduler| scheduler.as_mut()?.claim_terminated_current(cpu));
    let claim = claim?;
    if claim.last_thread {
        release_descriptors_for(claim.pid);
    } else {
        abandon_task_submit_at(claim.index);
    }
    Some(abi::process::PROCESS_TERMINATED_STATUS)
}

/// Finish one task a signal marked for termination and that no CPU is running,
/// answering whether one was claimed.
///
/// Descriptor release runs between the claim and the finish, outside the
/// scheduler's lock, for the reason `release_descriptors_for` gives.
fn finish_one_terminated() -> bool {
    let claim = with_scheduler(|scheduler| scheduler.as_mut()?.claim_terminated_detached());
    let Some(claim) = claim else {
        return false;
    };
    if claim.last_thread {
        release_descriptors_for(claim.pid);
    } else {
        abandon_task_submit_at(claim.index);
    }
    with_scheduler(|scheduler| {
        scheduler.as_mut().is_some_and(|scheduler| {
            scheduler.finish_claimed(claim.index, abi::process::PROCESS_TERMINATED_STATUS)
        })
    });
    true
}

/// Finish every terminated task no CPU is running.
///
/// Each scheduler entry calls this before selecting the next task, so a
/// parked or sleeping task that was sent `SIGKILL` is finished by whichever
/// CPU next enters the scheduler rather than installed again.
fn finish_terminated_tasks() {
    while finish_one_terminated() {}
}

/// What a task nobody pinned carries: every CPU a mask may name.
///
/// **Not `u64::MAX`.**  A mask is answered through a syscall, and the ABI's
/// error codes start at `usize::MAX - 14`, so a full-width mask would be read
/// back as `InvalidArgument` by every caller.  This is every bit below the
/// ABI's ceiling, which is the largest mask a program can receive as a value.
pub const UNPINNED_AFFINITY: u64 = (1u64 << AFFINITY_MASK_BITS) - 1;

/// The path the calling process's image was built from.
pub fn current_image_path() -> Option<alloc::vec::Vec<u8>> {
    #[cfg(target_os = "none")]
    {
        let cpu = this_cpu();
        with_scheduler(|scheduler| {
            let scheduler = scheduler.as_ref()?;
            let index = scheduler.running.get(cpu).copied().flatten()?;
            let task = scheduler.tasks.get(index)?;
            Some(task.image_path[..task.image_path_len].to_vec())
        })
    }
    #[cfg(not(target_os = "none"))]
    {
        None
    }
}

/// The arguments the running task was started with, as bytes.
///
/// The same reading as [`current_image_path`], from the task's own copy rather
/// than from the exec block: `ArgValue` is a syscall, and a syscall has no
/// program stack pointer to reach the block through.
///
/// `None` when no task is running, which a host build always is and a boot is
/// only before the first program.  An empty answer is "no arguments", which is
/// the ordinary case and not a failure.
pub fn current_arguments() -> Option<alloc::vec::Vec<u8>> {
    #[cfg(target_os = "none")]
    {
        let cpu = this_cpu();
        with_scheduler(|scheduler| {
            let scheduler = scheduler.as_ref()?;
            let index = scheduler.running.get(cpu).copied().flatten()?;
            let task = scheduler.tasks.get(index)?;
            Some(task.arguments[..task.arguments_len].to_vec())
        })
    }
    #[cfg(not(target_os = "none"))]
    {
        None
    }
}

/// The address the caller's image path sits at, read out of its own hand-over
/// block.
///
/// The `exec` block's first word is a pointer to the NUL-terminated path the
/// kernel wrote beside it, and a program's stack pointer starts at that word.
/// This reads it back rather than keeping a second copy on the task, which
/// would be a path the two could disagree about.
///
/// `None` when the calling task has no context to read, and on a host.
pub fn image_path_pointer() -> Option<usize> {
    #[cfg(target_os = "none")]
    {
        let cpu = this_cpu();
        with_scheduler(|scheduler| {
            let scheduler = scheduler.as_ref()?;
            let index = scheduler.running.get(cpu).copied().flatten()?;
            let task = scheduler.tasks.get(index)?;
            let stack = arch::stack_pointer(&task.context);
            // The hand-over word is at the stack pointer, and the pointer it
            // holds is the path's address.
            crate::address_space::user_range(stack, ::core::mem::size_of::<usize>(), false).then(
                || {
                    // SAFETY: the word was admitted inside the caller's own
                    // window above; it is the one the kernel wrote when it
                    // built the image.
                    unsafe { ::core::ptr::read_volatile(stack as *const usize) }
                },
            )
        })
    }
    #[cfg(not(target_os = "none"))]
    {
        None
    }
}

/// The calling process's current directory.
pub fn current_dir() -> Option<alloc::vec::Vec<u8>> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_ref().and_then(|s| s.current_dir_at(cpu)))
}

/// Set the calling process's current directory.
pub fn set_current_dir(dir: &[u8]) -> bool {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .is_some_and(|s| s.set_current_dir(cpu, dir))
    })
}

/// The name the calling process gave itself, for `Prctl`'s get.
pub fn current_process_name() -> Option<alloc::vec::Vec<u8>> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_ref().and_then(|s| s.current_name_at(cpu)))
}

/// Set the calling process's name, for `Prctl`'s set.
pub fn set_current_process_name(name: &[u8]) -> bool {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .is_some_and(|s| s.set_current_name(cpu, name))
    })
}

/// The CPUs `pid` may run on, or `None` when no task has that pid.
pub fn affinity_of(pid: u32) -> Option<u64> {
    with_scheduler(|scheduler| scheduler.as_ref().and_then(|s| s.affinity_of(pid)))
}

/// Set the CPUs `pid` may run on, answering the mask it had.
pub fn set_affinity_of(pid: u32, mask: u64) -> Option<u64> {
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .and_then(|s| s.set_affinity_of(pid, mask))
    })
}

/// Every process, as the listing answers them.
///
/// A snapshot: the records are copied out under the lock, because the caller
/// writes them into a program's buffer and the lock must not be held across
/// that.
pub fn process_listing() -> alloc::vec::Vec<ProcessSnapshot> {
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .map(|s| s.process_listing())
            .unwrap_or_default()
    })
}

/// Every process's main thread, for `ListProcesses`.
pub fn process_listing_processes() -> alloc::vec::Vec<ProcessSnapshot> {
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .map(|s| s.process_listing_processes())
            .unwrap_or_default()
    })
}

/// One process's detail snapshot, for `QueryProcess`.
pub fn process_detail(pid: u32) -> Option<ProcessSnapshot> {
    with_scheduler(|scheduler| scheduler.as_ref()?.process_detail(pid))
}

/// Every fault the kernel reported, oldest first.
pub fn fault_listing() -> alloc::vec::Vec<FaultFact> {
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .map(|s| s.faults().to_vec())
            .unwrap_or_default()
    })
}

/// Record one fault in the scheduler's history.
fn record_fault(fact: FaultFact) {
    with_scheduler(|scheduler| {
        if let Some(scheduler) = scheduler.as_mut() {
            scheduler.record_fault(fact);
        }
    });
}

/// Mark the fault just recorded as one a program's handler took.
///
/// The last record and no argument, because this is called from the one place
/// that knows a handler ran, immediately after the record that named the
/// fault, with the scheduler's lock not held across the hand-off.
fn mark_fault_handled() {
    with_scheduler(|scheduler| {
        if let Some(scheduler) = scheduler.as_mut() {
            scheduler.mark_last_fault_handled();
        }
    });
}

/// Record the fault handler a program installed, or clear it.
///
/// `InstallExceptionHandler(address)` names a virtual address in the caller's
/// own space; `0` withdraws a handler.  The address is not validated against
/// the program's mappings here: it is the program's own pointer, and an
/// unmapped one faults when the handler is entered, which is the program's
/// mistake and reaches the same fault path it came from, with the handler
/// withdrawn, so the second fault kills it instead of looping.
///
/// Answers whether a running task was found, which a call from ring 3 always
/// has.
pub fn install_exception_handler(address: usize) -> bool {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        let Some(scheduler) = scheduler.as_mut() else {
            return false;
        };
        let Some(index) = scheduler.running.get(cpu).copied().flatten() else {
            return false;
        };
        let Some(task) = scheduler.tasks.get_mut(index) else {
            return false;
        };
        task.handler = (address != 0).then_some(address);
        true
    })
}

/// Answer from a handler the program installed, resuming where it faulted.
///
/// `ReturnFromException`'s carrier.  The fault's frame was replaced when the
/// handler was entered, so the position the program faulted at is no longer in
/// the context the scheduler holds, it was overwritten by the handler's own
/// call.  What this restores is therefore not the faulting instruction but the
/// handler's caller: the handler returns to the instruction **after** its own
/// `svc`, with the value the program gives as the call's answer.
///
/// Returns the answer for the trap path to put in the return register.
pub fn return_from_exception(resume: usize, answer: usize, frame: &mut arch::Context) {
    // The handler names where to continue.  The kernel does not have an
    // opinion: a fixed-width machine could add its instruction's size, and
    // x86_64 could not, so the caller supplies the address and this is the one
    // rule that works on all three.
    arch::set_resume_address(frame, resume);
    arch::set_return_value(frame, answer);
}

/// Hand a fault to the program that took it, if it installed a handler.
///
/// Answers whether it did.  The handler is entered as a function call the
/// program never made: its three argument registers carry the vector, the
/// faulting address, and the direction (`1` for a write), and the frame is
/// rewritten so the trap path's epilogue returns to the handler instead of the
/// instruction that faulted.
///
/// The registers the faulting code had are **not** preserved across this: a
/// handler that wanted them would need them passed, and three words is what
/// the ABI's argument registers hold.  What survives is everything the handler
/// itself touches, which is the contract `ReturnFromException` completes.
///
/// The handler runs on the program's own stack, `sp` is untouched, so a
/// guard page's fault reaches it with the stack exactly as the program left it,
/// and a handler that recurses into its own fault runs out of stack the way
/// any runaway does.
#[cfg(target_os = "none")]
fn hand_the_fault_to_the_program(
    frame: &mut arch::Context,
    vector: usize,
    address: usize,
    write: Option<bool>,
) -> bool {
    // The handler is **taken**, not read: one lock acquisition answers "was one
    // installed" and clears it, because the two facts are one decision.  The
    // doc comment on `install_exception_handler` states the contract this
    // implements: a handler that faults is withdrawn, so the second fault kills
    // it instead of looping.  Reading the handler and leaving it in place was
    // the defect: a handler whose own address is unmapped re-entered for ever,
    // and a handler that faults inside itself recursed until the stack ran out,
    // with the log's `handled its own fault` line printing once per level.
    //
    // Taking it here is also what makes `ReturnFromException`'s contract
    // honest: the program can install a new handler afterwards if it wants one
    // for a later fault, which is a decision at the call and not a default.
    let Some(handler) = with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut()?;
        let cpu = this_cpu();
        let index = scheduler.running.get(cpu).copied().flatten()?;
        scheduler.tasks.get_mut(index)?.handler.take()
    }) else {
        return false;
    };

    arch::serial::write_str("protofire: process ");
    arch::serial::write_u32(current_pid().unwrap_or(0));
    arch::serial::write_str(" handled its own fault at ");
    arch::serial::write_hex(address as u64);
    arch::serial::write_str(" (vector ");
    arch::serial::write_u32(vector as u32);

    // The handler is entered as a function call with four arguments in the
    // ABI's argument registers:
    //
    // 0. the exception vector,
    // 1. the faulting address,
    // 2. the direction (`1` for a write, `0` for a read),
    // 3. the address of the instruction that faulted.
    //
    // The second is the machine's answer and it used to be a constant zero,
    // which is the defect this line fixes: a handler was told every fault was
    // a read, so a copy-on-write handler could not tell the event it exists
    // for from a program reaching an address it was never given.  All three
    // machines compute the direction already; it was dropped at the sink
    // boundary and nothing downstream could recover it.
    //
    // The fourth is why the kernel does not compute a resume itself.
    //
    // It travels in the **fifth** argument register, not the fourth: on
    // x86_64 the fourth is `rcx`, and `int 0x80` saves its return address
    // there, so a value put in it arrives at the handler as whatever the
    // instruction left.  Measured: the handler resumed at `0x1`, a supervisor
    // read, because `rcx` had been overwritten.  `r8` is the first argument
    // register the call instruction does not touch.  A
    // machine whose instructions are a fixed width can add four; **x86_64's
    // are not**, so an instruction length is not a constant the kernel can
    // name.  The program knows its own instructions, so the resume is the
    // handler's answer: `ReturnFromException(resume, value)` names where to
    // continue and what the call answers.
    let faulting_instruction = arch::resume_address(frame);
    arch::set_return_value(frame, vector);
    arch::set_argument(frame, 1, address);
    arch::set_argument(frame, 2, write.unwrap_or(false) as usize);
    arch::set_argument(frame, 4, faulting_instruction);
    arch::set_resume_address(frame, handler);
    // The direction, read **back out of the frame** rather than from the
    // variable the line above wrote from.  It is the difference between a log
    // line that reports what this function meant to do and one that reports
    // what the handler will actually find: writing `0` into argument 2 while
    // logging `write` would pass a check on the variable and fail the program
    // it was meant to inform.  Measured: with the argument set to a constant
    // and this line reading the variable, the line still said `, a write`
    // while the handler was told every fault was a read.
    arch::serial::write_str(if arch::argument(frame, 2) != 0 {
        "), a write\n"
    } else {
        "), a read\n"
    });
    true
}

/// A host has no trap path to hand a fault to.
#[cfg(not(target_os = "none"))]
fn hand_the_fault_to_the_program(
    _frame: &mut arch::Context,
    _vector: usize,
    _address: usize,
    _write: Option<bool>,
) -> bool {
    false
}

/// Install the next task's context without saving the frame it was given,
/// waiting through the wakes other CPUs take.
///
/// For the idle path: the boot waiting for a wakeup holds a kernel frame, and
/// saving it into a task would replace that task's saved program state with a
/// kernel address.  See `Scheduler::schedule_from`.
///
/// ## Why the wait is here and not in the caller
///
/// A caller reaches this having just seen "something is selectable", the end
/// of an idle wait, a write that woke a reader, and that check and this
/// switch are **two lock acquisitions, not one**.  In the window between them
/// another CPU can take the very task the check saw, and the switch then
/// finds nothing: the slot is cleared and `Exit` comes back meaning "the
/// frame was not replaced".  A caller that resumed its frame on that answer
/// would run a program whose task another CPU holds or whose state is still
/// asleep, a process with no entry in the `running` array, which is the one
/// invariant the exclusion set is.  The boot showed the shape: an announce
/// printed by a process the scheduler had no record of, twice from one resume
/// address.  So the loser of the race waits here, for the wake that names
/// work, and retries, the frame is installed exactly once, and only while
/// this CPU owns it.
///
/// Answers what `advance` answers: `Return` once a task's context is in the
/// frame, `Exit` only when the machine has no work left to wait for.
pub fn switch_without_saving(frame: &mut arch::Context) -> arch::CallOutcome {
    let mut idle_turns = 0u32;
    let cpu = this_cpu();
    finish_terminated_tasks();
    let mut pending_status = claim_terminated_current(cpu);
    loop {
        finish_terminated_tasks();
        let outcome = with_scheduler(|scheduler| match scheduler {
            Some(scheduler) => match pending_status.take() {
                Some(status) => scheduler.schedule_on(cpu, frame, true, false, Some(status)),
                None => scheduler.schedule_on(cpu, frame, false, false, None),
            },
            None => arch::CallOutcome::Exit,
        });
        match outcome {
            // Work exists somewhere, a task sleeping, blocked, or runnable
            // so the emptiness was the race, and the wake that ends it is the
            // timer's line or another CPU's IPI.
            //
            // **Unless the boot is over**, which is the same guard
            // `advance_with_status` carries: this loop has no other branch that
            // reaches `park`, and a CPU that never says it has stopped is what
            // the reaping side waits on.  The wait between turns is a bounded
            // spin now, so the guard is reachable.
            arch::CallOutcome::Exit if has_runnable() && !crate::programs::boot_has_ended() => {
                let idle_guard = crate::shootdown::suspend_call_for_idle();
                // Drain deferred device work (including block service polling)
                // so a task parked in `switch_without_saving` without first
                // entering `idle_until_woken` still receives its completion.
                crate::deferred::run();
                if has_selectable() {
                    idle_guard.disarm();
                    continue;
                }
                idle_turns += 1;
                if idle_turns.is_multiple_of(IDLE_PINGS_BEFORE_A_PING) {
                    wake_the_other_cpus();
                }
                arch::wait_for_a_wakeup();
                crate::deferred::run();
                idle_guard.disarm();
            }
            // **Nothing is left.**  This used to hand `Exit` back and rely on
            // the caller's trap path to notice, and it did not: the epilogue
            // restored a frame that belonged to a program which had already
            // finished, and the machine sat there with every task `Finished`,
            // no CPU running, and no report line.  The end of the machine is
            // this function's to say, because this is where the last absence
            // becomes known.
            arch::CallOutcome::Exit => crate::programs::report_and_finish(),
            other => return other,
        }
    }
}

/// Save the current task, install the next one's context, and answer.
///
/// `None` runs when the boot never installed a scheduler, which is the state a
/// host build is in.
pub fn advance_with_status(
    frame: &mut arch::Context,
    exiting: bool,
    status: usize,
) -> arch::CallOutcome {
    let cpu = this_cpu();
    finish_terminated_tasks();
    if schedule_on_this_cpu(cpu, frame, exiting, status) {
        return arch::CallOutcome::Exit;
    }

    // Nothing was installed, so the frame is still the *finished* program's:
    // returning `Exit` would tell the trap path to `sret` to the instruction
    // after its last one, past the end of its image, which on this machine is a
    // zero word and the fault is `illegal instruction` at offset 21 words.
    //
    // So this CPU waits here instead.  Two ways out, and they are different
    // questions:
    //
    // - **Another CPU still has work.**  This one waits for the interrupt that
    //   changes that, and tries again.  It must not stop the machine: the other
    //   CPU is inside a program, and a boot that stopped here would end with
    //   programs that had not run.
    // - **Nothing anywhere is runnable.**  The machine is finished, and every
    //   CPU should stop.  That is the only case that ends a boot.
    //
    // ## The ping, and the hang it answers
    //
    // Two CPUs can reach this loop having seen each other's work and each gone
    // to `wfi` for the interrupt that would announce it: the one that would
    // have woken them is the one they each expected, and neither sends it.  The
    // machine then has every task finished, `has_runnable` false, and no CPU
    // running, a deadlock that looks exactly like a slow boot, and that
    // reproduced on two boots in thirty with the report waiting on a CPU asleep
    // in `wfi`.
    //
    // So the loop counts its own idle turns and, after enough of them to know
    // the wait is not going to be ended by someone else, sends the inter-CPU
    // line itself.  The ping cost is one interrupt per turn of an idle CPU
    // while nothing is runnable, which is bounded by how long the machine takes
    // to finish rather than by any deadline.
    let idle_guard = crate::shootdown::suspend_call_for_idle();
    let mut idle_turns = 0u32;
    loop {
        if !has_runnable() {
            // The machine is finished: report what ran, then stop every CPU.
            crate::programs::report_and_finish()
        }
        // **And the boot may have been declared over by another CPU.**
        //
        // This is the branch whose absence kept a started core from ever
        // recording that it had stopped.  `boot_is_finished`, the one place a
        // CPU says "I will not touch a user space again", is called only from
        // the started core's `wait_for_work`, and a core that has entered a
        // program never returns there.  So a core waiting *here* had no
        // instruction that could satisfy the reaping side, and the boot ended
        // `ended without confirmation from 1 cpu(s)` after a hundred million
        // turns of a wait that could not end.
        //
        // The check could not simply be added earlier: the wait between the two
        // turns was a `wfi`, and on this machine a started core's second `wfi`
        // never returned, its timer was expired and its line enabled and the
        // distributor never had the interrupt pending.  `wait_for_a_wakeup`
        // waits on the **event** now, which the inter-CPU wake sets with a
        // `sev` beside its SGI, so the park ends on a call this kernel makes
        // rather than on an interrupt the controller may not deliver.  Measured
        // on that change: 22 unconfirmed boots in 40 with the interrupt wait,
        // none in 100 with the event wait, and none in 40 more with the bounded
        // spin behind it removed, the event is what ends it.
        //
        // `boot_has_ended` and not `boot_is_finished`: this CPU is still here,
        // deciding.  The record is made in `report_and_finish`, where the
        // decision is taken and the halt follows.
        if crate::programs::boot_has_ended() {
            crate::programs::report_and_finish()
        }
        // Run deferred device work (including device service polling moved out
        // of the timer interrupt) in program context so a task parked only on
        // a service completion wakes even when no other task is runnable.
        crate::deferred::run();
        if has_selectable() {
            finish_terminated_tasks();
            if schedule_on_this_cpu(cpu, frame, false, 0) {
                idle_guard.disarm();
                return arch::CallOutcome::Exit;
            }
            continue;
        }
        arch::wait_for_a_wakeup();
        crate::deferred::run();
        idle_turns += 1;
        if idle_turns.is_multiple_of(IDLE_PINGS_BEFORE_A_PING) {
            wake_the_other_cpus();
        }
        finish_terminated_tasks();
        if schedule_on_this_cpu(cpu, frame, false, 0) {
            idle_guard.disarm();
            return arch::CallOutcome::Exit;
        }
    }
}

/// How many idle turns a CPU takes before it wakes the others itself.
///
/// Large enough that an ordinary wait, a sleep's deadline, a pipe's write
/// never reaches it: those are woken by a timer that is running anyway, and a
/// ping on every turn would turn an idle machine into a broadcast storm.  Small
/// enough that the two-CPU deadlock above is broken within a boot's patience.
const IDLE_PINGS_BEFORE_A_PING: u32 = 64;

/// Send the inter-CPU line, or nothing on a machine that has none.
///
/// The kernel's own name for the arch call, so the idle loops do not have to
/// carry a `cfg` for a fact about the machine: a host build has no CPUs to
/// wake and no `send_ipi_to_others` to call.
fn wake_the_other_cpus() {
    #[cfg(target_os = "none")]
    {
        // SAFETY: the boot's own inter-CPU line, installed before any program
        // ran.
        unsafe { arch::send_ipi_to_others() };
    }
}

/// Install the next task for `cpu`, answering whether one was installed.
///
/// One spelling of the switch, because the two callers differ only in whether
/// they save the frame: an exiting program's frame is its own last one, and a
/// CPU waiting between tasks holds a kernel frame that no task owns.
fn schedule_on_this_cpu(
    cpu: usize,
    frame: &mut arch::Context,
    exiting: bool,
    status: usize,
) -> bool {
    with_scheduler(|scheduler| match scheduler {
        Some(scheduler) => {
            if exiting {
                scheduler.schedule_with_status(cpu, frame, true, true, Some(status));
            } else {
                // The frame belongs to no task here: this CPU is between
                // programs, so there is nothing to save into.
                scheduler.schedule_with_status(cpu, frame, false, false, None);
            }
            scheduler.holds_a_task(cpu)
        }
        None => false,
    })
}

pub fn advance(frame: &mut arch::Context, exiting: bool) -> arch::CallOutcome {
    let cpu = this_cpu();
    finish_terminated_tasks();
    if !exiting && let Some(status) = claim_terminated_current(cpu) {
        return with_scheduler(|scheduler| match scheduler {
            Some(scheduler) => scheduler.schedule_with_status(cpu, frame, true, true, Some(status)),
            None => arch::CallOutcome::Exit,
        });
    }
    with_scheduler(|scheduler| match scheduler {
        Some(scheduler) => scheduler.schedule(cpu, frame, exiting),
        None => arch::CallOutcome::Exit,
    })
}

/// Sweep finished task spaces left by a failed in-switch release.
///
/// The normal path releases a space in the switch that leaves it, after the
/// next root or the kernel root is installed.  This call runs when the machine
/// is finished and catches a space whose root switch failed, where every CPU is
/// parked and the old boot-end argument still holds.
///
/// A task whose space is already gone is skipped.  The answer is cumulative, so
/// a final sweep that finds nothing new still reports the spaces released at
/// their exits.
#[cfg(target_os = "none")]
pub fn reap_address_spaces() -> usize {
    with_scheduler(|scheduler| match scheduler {
        Some(scheduler) => scheduler.reap_finished(),
        None => 0,
    })
}

/// How many finished process spaces the leaving switch released.
#[cfg(target_os = "none")]
pub fn spaces_reaped_at_switch() -> usize {
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .map_or(0, |scheduler| scheduler.spaces_reaped_at_switch)
    })
}

/// A host has no address space or switch that releases one.
#[cfg(not(target_os = "none"))]
pub fn spaces_reaped_at_switch() -> usize {
    0
}

/// A host build has no address space to release.
#[cfg(not(target_os = "none"))]
pub fn reap_address_spaces() -> usize {
    0
}

/// How many switches, exits and signal deliveries the installed scheduler
/// has seen.
///
/// `(switches, exited, delivered)`, or zeros when nothing ran.
pub fn statistics() -> (usize, usize, usize) {
    with_scheduler(|scheduler| {
        scheduler.as_ref().map_or((0, 0, 0), |scheduler| {
            (
                scheduler.switches(),
                scheduler.exited(),
                scheduler.delivered_signals,
            )
        })
    })
}

/// How many tasks were taken onto a CPU other than the one they last ran on,
/// and the most recent one as `(pid, from, to)`.
///
/// The count is the placement rule's own record.  A task is not pinned to a
/// CPU: the only binding is the scheduler's `running` array, so any task that
/// left its CPU may be selected by another, and this says whether one was.  It
/// is a **measurement**, not a policy: this kernel has no load balancer, and a
/// zero here means no task was ever placed twice, not that placement is
/// refused.
pub fn migrations() -> (usize, Option<(u32, usize, usize)>) {
    with_scheduler(|scheduler| match scheduler {
        Some(scheduler) => {
            let (count, last) = scheduler.migrations();
            let named =
                last.and_then(|(task, from, to)| scheduler.pid_at(task).map(|pid| (pid, from, to)));
            (count, named)
        }
        None => (0, None),
    })
}

/// The root the first task runs through.
///
/// Read out of the static because the boot installs the scheduler and then
/// enters a program: the value it built is gone by then, and the entry into EL0
/// has to translate through the first task's root rather than the kernel's.
#[cfg(target_os = "none")]
pub fn first_root() -> Option<usize> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .and_then(|scheduler| scheduler.current_root(cpu))
    })
}

/// Whether a scheduler is installed and still has work.
pub fn has_runnable() -> bool {
    with_scheduler(|scheduler| scheduler.as_ref().is_some_and(Scheduler::has_runnable))
}

/// Preempt: put the next task's context in `frame` and switch to its space.
///
/// `advance` answers a call: the frame it is given belongs to a task that asked
/// for something, and the caller does something with the answer.  This is
/// called from an interrupt, where the frame belongs to whatever the program
/// was doing, so there is no call, no answer, and nothing to report to anyone.
/// The only thing that matters is that the frame the epilogue restores is the
/// next task's.
///
/// A timer that fires in a system with one runnable task is a timer, not a
/// switch.  Counting it would make the boot's switch total depend on how long
/// the program ran, and the number would stop describing the scheduler.
pub fn preempt(frame: &mut arch::Context) {
    // Only from a program.
    //
    // A timer fires at EL1 as well as at EL0, the kernel's own boot code takes
    // ticks, and its saved context is a kernel one.  Installing a program's
    // context over it would resume a ring-3 program from inside a kernel stack
    // that nothing will ever unwind, and the boot stops mid-line: the first run
    // of this printed `program 1 mappe` and nothing more.
    //
    // A kernel frame's saved state does not name a program's ring, and the
    // machine answers the question rather than this file decoding it:
    // `SPSR_EL1` and `cs` say "which ring and which exception level" in two
    // different encodings, and neither belongs here.
    if !arch::is_user_context(frame) {
        return;
    }

    enum Preemption {
        Nothing,
        Finish { pid: u32, last_thread: bool },
        Schedule(arch::CallOutcome),
    }
    finish_terminated_tasks();
    let cpu = this_cpu();
    let step = with_scheduler(|scheduler| {
        let Some(scheduler) = scheduler else {
            return Preemption::Nothing;
        };
        if let Some(claim) = scheduler.claim_terminated_current(cpu) {
            return Preemption::Finish {
                pid: claim.pid,
                last_thread: claim.last_thread,
            };
        }
        // No switch is not no work: a signal the running program armed for
        // is one it does not read on a wait, and the tick that finds no one
        // to switch to is still the one moment the running task's frame can
        // be redirected, it is saved, owned by this CPU, and about to be
        // resumed.  A timer in a system with one runnable task stays a
        // timer, the switch count does not move, and the delivery moves,
        // because it is the signal's arrival, not a scheduling decision.
        if !scheduler.has_other_runnable(cpu) {
            if let Some(index) = scheduler.running.get(cpu).copied().flatten() {
                scheduler.deliver_pending(index, frame);
            }
            return Preemption::Nothing;
        }
        Preemption::Schedule(scheduler.schedule(cpu, frame, false))
    });
    match step {
        Preemption::Finish { pid, last_thread } => {
            if last_thread {
                release_descriptors_for(pid);
            } else {
                abandon_current_submit(cpu);
            }
            let outcome = with_scheduler(|scheduler| match scheduler {
                Some(scheduler) => scheduler.schedule_with_status(
                    cpu,
                    frame,
                    true,
                    true,
                    Some(abi::process::PROCESS_TERMINATED_STATUS),
                ),
                None => arch::CallOutcome::Exit,
            });
            if matches!(outcome, arch::CallOutcome::Exit) {
                switch_without_saving(frame);
            }
        }
        // `Exit` is "nothing was installed": the frame still describes a task
        // this CPU no longer holds, and the kernel's root is under it.  The
        // question above is the selection's own, so this does not happen;
        // returning to the program if it did would be a fetch through a table
        // that has no program in it, so the CPU looks for work instead.
        Preemption::Schedule(arch::CallOutcome::Exit) => {
            switch_without_saving(frame);
        }
        Preemption::Schedule(_) | Preemption::Nothing => {}
    }
}

/// Put the running program to sleep for `microseconds`.
///
/// Answers the counter reading it will wake at, so a boot line can report the
/// deadline rather than the duration, the two differ by however long the
/// program has been running.
///
/// `None` when no scheduler is installed, which is the state a host build is
/// in.
pub fn sleep_for_microseconds(microseconds: u64, frame: &arch::Context) -> Option<u64> {
    #[cfg(target_os = "none")]
    {
        // The **clock's** rate, not the timer's: `timer_counter` is what
        // `until` is compared against, and on a machine whose two clocks run at
        // different rates a duration converted with the timer's would be a
        // deadline that is right by accident.
        // SAFETY: read-only.
        let frequency = unsafe { arch::clock_frequency() }?;
        // SAFETY: read-only.
        let now = unsafe { arch::timer_counter() };
        let until = now.saturating_add(arch::ticks_for_microseconds(frequency, microseconds));
        let cpu = this_cpu();
        with_scheduler(|scheduler| {
            scheduler.as_mut()?.sleep_until(cpu, until, frame);
            Some(until)
        })
    }
    #[cfg(not(target_os = "none"))]
    {
        // A host has no timer, so a program that asked to sleep is told the
        // call is not served rather than told it slept.
        let _ = (microseconds, frame);
        None
    }
}

/// Wake every sleeping task whose deadline has passed, answering how many.
///
/// Called from the timer's interrupt.  A host build has no scheduler and
/// answers zero, which is the correct number of tasks a host woke.
pub fn wake_expired() -> usize {
    #[cfg(target_os = "none")]
    {
        // SAFETY: read-only.
        let now = unsafe { arch::timer_counter() };
        with_scheduler(|scheduler| {
            scheduler
                .as_mut()
                .map_or(0, |scheduler| scheduler.wake_expired(now))
        })
    }
    #[cfg(not(target_os = "none"))]
    {
        0
    }
}

/// Whether a task other than the running one can be selected right now.
///
/// The question a sleep handler asks before it hands the frame over: with
/// another task runnable the switch is a normal one, and with none the boot
/// waits instead.
pub fn has_other_runnable() -> bool {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .is_some_and(|scheduler| scheduler.has_other_runnable(cpu))
    })
}

/// Whether any installed task could be selected right now.
pub fn has_selectable() -> bool {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .is_some_and(|scheduler| scheduler.has_selectable(cpu))
    })
}

/// Park the running task until another task wakes it.
///
/// `None` when no scheduler is installed, which is the state a host build is in
/// and the state a boot is in before it installs one.
pub fn block(frame: &arch::Context) -> bool {
    let cpu = this_cpu();
    with_scheduler(|scheduler| match scheduler {
        Some(scheduler) => {
            scheduler.block(cpu, frame);
            true
        }
        None => false,
    })
}

/// Park the running task unless `recheck` answers its wait's question now.
///
/// `recheck` asks the waiting caller's own question again, `try_read` for a
/// pipe's reader, **under the same lock** [`wake_blocked`] takes, which is
/// what makes the park and the wake a two-order story instead of a race: the
/// fact arrived before the re-check and the answer comes back for the caller
/// to hand the program, or the task is parked before the wake looks and the
/// wake ends it.  A park that ran its check outside this lock would be a task
/// that can park after the wake it was waiting for has already fired, and
/// nothing would ever wake it.
///
/// `Some(answer)` is that answer, and the caller responds to the program at
/// once; `None` is a parked task, and the caller's next step is the wait it
/// was already shaped for.
pub fn block_unless<T>(frame: &arch::Context, recheck: impl FnOnce() -> Option<T>) -> Option<T> {
    let cpu = this_cpu();
    let mut answer: Option<T> = None;
    with_scheduler(|scheduler| {
        answer = recheck();
        if answer.is_none()
            && let Some(scheduler) = scheduler
        {
            scheduler.block(cpu, frame);
        }
    });
    answer
}

/// Park the running task until the named process `pid` exits, unless it has.
///
/// `None` when no scheduler is installed, the state before the boot installs
/// one and the state a host test that never installs one is in.  Otherwise the
/// answer is the scheduler's [`PidWait`], which names all three outcomes so a
/// caller cannot fold "no such process" into "not yet".  The named wait is by
/// pid across the tree; a main thread naming its own pid is refused.
pub fn block_unless_pid(frame: &arch::Context, pid: u32) -> Option<PidWait> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .map(|scheduler| scheduler.block_unless_pid(cpu, frame, pid))
    })
}

/// Park the running task until spawned thread `tid` ends, unless it has.
///
/// `WaitThread`'s entry, answering the scheduler's four-way [`ThreadWait`];
/// `None` when no scheduler is installed, the host build's state.
pub fn block_unless_thread(frame: &arch::Context, tid: u32) -> Option<ThreadWait> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .map(|scheduler| scheduler.block_unless_thread(cpu, frame, tid))
    })
}

/// Wake every blocked task, answering how many.
///
/// Called when something a blocked task was waiting for changed, a pipe's
/// writer putting bytes in, its write end closing, or a process exiting.
pub fn wake_blocked() -> usize {
    with_scheduler(|scheduler| scheduler.as_mut().map_or(0, Scheduler::wake_blocked))
}

/// Park the calling task on a futex key unless the word already moved.
///
/// `read` is called **inside** the scheduler's lock, and that is the whole
/// reason this wrapper exists rather than the caller calling the two halves
/// itself: a caller that read the word first and parked second would reopen the
/// window the lock is there to close, a waker firing between the two.
///
/// `None` when there is no scheduler, which a host build is: a call that could
/// not park would answer the program as though it had waited, and a program
/// told that would be one whose ordering lied.  `Some(false)` when the word had
/// moved, `Some(true)` when the task parked.
pub fn wait_on_futex_unless(
    key: FutexKey,
    expected: u32,
    deadline: Option<u64>,
    frame: &arch::Context,
    read: impl FnOnce() -> u32,
) -> Option<bool> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler.as_mut().and_then(|s| {
            s.wait_on_unless(cpu, WaitKeyKind::Word(key), expected, deadline, frame, read)
        })
    })
}

/// The counter value `microseconds` from now, in the clock the scheduler
/// compares against.
///
/// `None` on a build with no clock, which is a host: a deadline invented there
/// would be a number nothing ever reaches.
pub fn deadline_in_microseconds(microseconds: u64) -> Option<u64> {
    #[cfg(target_os = "none")]
    {
        // SAFETY: read-only.
        let frequency = unsafe { arch::clock_frequency() }?;
        // SAFETY: read-only.
        let now = unsafe { arch::timer_counter() };
        Some(now.saturating_add(arch::ticks_for_microseconds(frequency, microseconds)))
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = microseconds;
        None
    }
}

/// The clock the scheduler compares deadlines against, as it stands now.
///
/// The value a `Sleep`'s conversion produces and `wake_expired` compares
/// against, named so a caller asks the clock rather than reconstructing it:
/// a caller that added its own ticks to a remembered now would be a second
/// definition of "now" running beside the scheduler's.
///
/// `None` on a build with no clock, which is a host.
pub fn clock_now() -> Option<u64> {
    #[cfg(target_os = "none")]
    {
        // SAFETY: read-only.
        Some(unsafe { arch::timer_counter() })
    }
    #[cfg(not(target_os = "none"))]
    {
        None
    }
}

/// How many microseconds stand between the clock and `deadline`.
///
/// Zero once the clock has passed it, which is the answer "expired now" and
/// the one a caller that asked a moment late still wants.  `None` on a build
/// with no clock, for the reason [`deadline_in_microseconds`] gives.
pub fn remaining_microseconds(deadline: u64) -> Option<u64> {
    #[cfg(target_os = "none")]
    {
        // SAFETY: read-only.
        let frequency = unsafe { arch::clock_frequency() }?;
        // SAFETY: read-only.
        let now = unsafe { arch::timer_counter() };
        let left = deadline.saturating_sub(now);
        Some(left.saturating_mul(1_000_000) / frequency)
    }
    #[cfg(not(target_os = "none"))]
    {
        let _ = deadline;
        None
    }
}

/// Release up to `count` tasks parked on `key`, answering how many woke.
///
/// The caller sends an inter-processor interrupt after this when the answer is
/// non-zero, for the reason `wake_blocked`'s callers do: a task parked on
/// another CPU is woken in the table but that CPU has to be told to look.
pub fn wake_futex(key: FutexKey, count: usize) -> usize {
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .map_or(0, |s| s.wake_key(WaitKeyKind::Word(key), count))
    })
}

/// Park the calling task on an object's key **with the call rewound**, or
/// answer the question if it already holds.
///
/// `recheck` is the object's own condition, asked once inside the scheduler's
/// lock.  It answering `Some` completes the call here; it answering `None`
/// parks the task as `Waiting { key }` with the saved position rewound to the
/// syscall, so the wake retries the call rather than resuming after it.  That
/// is the pipe's shape with a named wake, and it is the shape an event's read
/// takes: the counter is kernel memory, so the retry can read it, which a
/// futex word's cannot.
///
/// `deadline` is the clock value at which the wait ends on its own, walked by
/// the same `wake_expired` pass that ends a `Sleep`.  A timer's read passes its
/// expiry, which is what makes the clock the wake; every other caller passes
/// `None`.
pub fn block_on_object<T>(
    key: WaitKey,
    deadline: Option<u64>,
    frame: &arch::Context,
    recheck: impl FnOnce() -> Option<T>,
) -> Option<T> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .and_then(|s| s.block_on_object(cpu, key, deadline, frame, recheck))
    })
}

/// Release up to `count` tasks parked on an object's key.
pub fn wake_object(key: WaitKey, count: usize) -> usize {
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .map_or(0, |s| s.wake_key(WaitKeyKind::Object(key), count))
    })
}

/// Store the running task's byte-submit record, the first entry's half.
#[cfg(target_os = "none")]
pub(crate) fn store_submit_record(record: crate::scheduler::task::ServiceSubmit) {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        if let Some(scheduler) = scheduler.as_mut() {
            scheduler.store_submit_record_current(cpu, record);
        }
    })
}

/// Whether the running task has an in-flight block submit owned by an outer
/// signal nesting depth.
#[cfg(target_os = "none")]
pub(crate) fn has_outer_submit_record() -> bool {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .is_some_and(|s| s.has_outer_submit_record_current(cpu))
    })
}

/// Take the running task's byte-submit record, answering what was stored.
#[cfg(target_os = "none")]
pub(crate) fn take_submit_record() -> Option<crate::scheduler::task::ServiceSubmit> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .and_then(|s| s.take_submit_record_current(cpu))
    })
}

/// How many tasks are parked on a futex key, for the boot's own report.
pub fn futex_waiters() -> usize {
    with_scheduler(|scheduler| scheduler.as_ref().map_or(0, Scheduler::waiting))
}

/// How many tasks were placed back on the CPU they last ran on, and the most
/// recent as `(pid, cpu)`.
///
/// The placement rule's own record, reported beside the migration count: the
/// two partition the placements, and a boot whose home count is zero left
/// nothing where it was.  The pid is the scheduler's answer, so a line names a
/// process a reader can find elsewhere in the log.
pub fn placings_home() -> (usize, Option<(u32, usize)>) {
    with_scheduler(|scheduler| match scheduler {
        Some(scheduler) => {
            let (count, last) = scheduler.placings_home();
            let named = last.and_then(|(task, cpu)| scheduler.pid_at(task).map(|pid| (pid, cpu)));
            (count, named)
        }
        None => (0, None),
    })
}

/// Park the running task until one of its children exits, unless one already has.
///
/// `WaitProcess`'s own park.  The child exits are read **under the same
/// lock** the exit's wake takes, the discipline [`block_unless`] argues, so
/// the exit and the park have exactly two orders: the child died first and its
/// status comes back for the caller, or the task is parked before the exit's
/// wake looks and the wake ends it.  The answer is a [`PidWait`] like the
/// named wait's: `Ended(status)` answers the call, `NotYet` is a parked task,
/// and `NoSuchProcess` is no child to wait for at all.  `None` is no
/// scheduler installed, the host build's state.
pub fn block_unless_exit(frame: &arch::Context) -> Option<PidWait> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_mut().map(|s| s.block_unless_exit(cpu, frame)))
}

/// How many installed tasks are blocked, for a boot line that reports it.
pub fn blocked() -> usize {
    with_scheduler(|scheduler| scheduler.as_ref().map_or(0, Scheduler::blocked))
}

/// Whether any installed task is asleep rather than runnable or finished.
///
/// The question a sleep handler asks: with the running task asleep and no other
/// runnable, the boot has to wait for a tick instead of stopping, and this is
/// what says the wait has a reason.
pub fn has_sleeping() -> bool {
    with_scheduler(|scheduler| scheduler.as_ref().is_some_and(Scheduler::has_sleeping))
}

/// How many installed tasks are asleep, for a boot line that reports it.
pub fn sleeping() -> usize {
    with_scheduler(|scheduler| scheduler.as_ref().map_or(0, Scheduler::sleeping))
}

/// Take a task for `cpu`, answering which one.
///
/// The one operation that marks a task taken.  A started CPU calls this when it
/// is woken, and gets `NothingToRun` until the boot has built a task it may
/// run.
///
/// Answers a [`Claim`] rather than an `Option` so "this CPU already holds a
/// task" is a value the caller has to name: that case used to be answered by
/// silently releasing the old task, and a loop written against the old type
/// exhausted memory before anyone saw what it was doing.
pub fn claim(cpu: usize) -> Claim {
    with_scheduler(|scheduler| match scheduler {
        Some(scheduler) => scheduler.claim(cpu),
        // No scheduler at all is the same answer as an empty one, and it is the
        // honest one: there is nothing to take.
        None => Claim::NothingToRun,
    })
}

/// A task's root table and saved frame, for a CPU about to enter it.
///
/// The two together are what an entry into a program needs, and neither is
/// useful alone: the frame says where to start, the root says which mapping
/// that address is in.  `None` for a task of a process that has no space,
/// which no program the boot builds has.
#[cfg(target_os = "none")]
pub fn start_of(task: usize) -> Option<(usize, arch::Context)> {
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_ref()?;
        // The process's space, found through the pid.  A task holds it only
        // when it is the *first* of its process; a spawned thread answers the
        // sibling's root, and reading the task's own field would answer `None`
        // and enter the program on the kernel's table.
        let root = scheduler.root_of(task)?;
        Some((root, *scheduler.tasks.get(task)?.context()))
    })
}

/// The process id a task index names.
pub fn pid_of(task: usize) -> Option<u32> {
    with_scheduler(|scheduler| scheduler.as_ref()?.tasks.get(task).map(Task::pid))
}

/// Run `f` with the address space of the task `cpu` is running.
///
/// The write-fault resolver's way in: a fault arrives with no task named, and
/// the task it belongs to is the one this CPU marked as running, a program
/// faults while it runs, and the kernel's own code that touches a program's
/// pages does so while serving that program's call.  `None` when no scheduler
/// is installed or the CPU holds no task, which is the host's permanent state
/// and the boot's before it enters ring 3.
///
/// The closure runs under the scheduler's lock, and the resolver takes the
/// pool's inside it, the same order a fork holds the two, which is the only
/// order any code here takes them, and therefore the only order that cannot
/// deadlock against the rest.
#[cfg(target_os = "none")]
pub(crate) fn with_current_space<R>(
    cpu: usize,
    f: impl FnOnce(&mut AddressSpace) -> R,
) -> Option<R> {
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut()?;
        let task = scheduler.running.get(cpu).copied().flatten()?;
        let space = scheduler.space_of(task)?;
        Some(f(space))
    })
}

/// Map anonymous pages into the running process's space, answering the base.
///
/// `Mmap`'s work, and the reason it lives here rather than in the handler: the
/// space belongs to a task, the task belongs to the scheduler, and reaching it
/// takes the scheduler's lock.  The handler validates and formats; this is the
/// one place that knows which space "the caller's" means.
///
/// Answers `None` when there is no running task with a space, or when the
/// window has no room, or when the frames ran out, three different refusals
/// the handler cannot tell apart, and does not need to: all three are
/// `InvalidArgument` or `OutOfMemory`, and the program learns only that the
/// mapping did not happen.
#[cfg(target_os = "none")]
pub(crate) fn map_current(
    cpu: usize,
    hint: usize,
    length: usize,
    writable: bool,
    executable: bool,
) -> Option<usize> {
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut()?;
        let task = scheduler.running.get(cpu).copied().flatten()?;
        let space = scheduler.space_of(task)?;
        let base = space.reserve(hint, length)?;
        // SAFETY: the space is the running task's, so it is the installed one
        // and `map_anonymous` requires the opposite.  That is why this cannot
        // be called from a trap that is already translating through it.
        //
        // The mapping is into the *current* space, which the CPU is using: the
        // new pages are outside every address the program is executing or
        // reading at this instant, so the entries it changes are ones no
        // instruction is mid-way through.  A stale TLB entry for them cannot
        // exist, because nothing had mapped them.
        let mapped = unsafe { space.map_anonymous(base, length, writable, executable) };
        retire_frames(scheduler, task);
        mapped.then_some(base)
    })
}

/// The running process's pid, when another thread of it could be in a call.
#[cfg(target_os = "none")]
pub(crate) fn current_pid_if_threaded() -> Option<u32> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_ref()?;
        let task = scheduler.running.get(cpu).copied().flatten()?;
        let pid = scheduler.tasks.get(task)?.pid();
        scheduler.surviving_thread(task, pid).map(|_| pid)
    })
}

/// Take what an unmap retired from a task's space and give it back, or hold it
/// when another thread of the process could still reach it.
///
/// Called by every operation that can unmap, with the lock it already holds.
/// The holding half is settled by the trap path once the lock is down.
#[cfg(target_os = "none")]
fn retire_frames(scheduler: &mut Scheduler, task: usize) {
    let Some(pid) = scheduler.tasks.get(task).map(Task::pid) else {
        return;
    };
    let threaded = scheduler.surviving_thread(task, pid).is_some();
    if let Some(space) = scheduler.space_of(task) {
        let frames = space.take_retired();
        crate::address_space::retire(frames, threaded);
    }
}

/// Unmap a range from the running process's space, answering the page count.
///
/// `Munmap`'s work.  The safety note on [`map_current`] applies unchanged, with
/// one addition: unmapping a range the program is **currently executing from**
/// or reading through would fault the very instruction that asked, which is a
/// program's own mistake and one the machine reports as a fault rather than the
/// kernel refusing.
#[cfg(target_os = "none")]
pub(crate) fn unmap_current(cpu: usize, base: usize, length: usize) -> Option<usize> {
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut()?;
        let task = scheduler.running.get(cpu).copied().flatten()?;
        let space = scheduler.space_of(task)?;
        if space.shared_range_overlaps(base, length) {
            return None;
        }
        // SAFETY: as `map_current`.
        let taken = unsafe { space.unmap_range(base, length) };
        retire_frames(scheduler, task);
        Some(taken)
    })
}

/// Map a shared region into the running process, answering the base.
///
/// `ShmAt`'s work, and the reason it is here rather than in `shm`: the space
/// belongs to a task and reaching it takes the scheduler's lock, the same
/// division `map_current` makes.  What it does **not** do is the part that
/// matters: it does not count the frames, and it does not mark anything
/// copy-on-write.  Counting is `shm`'s, because the region is `shm`'s, and not
/// marking is the whole difference between this and a fork.
///
/// Every page is recorded in the space's ownership list before any is mapped,
/// so a full record is refused with nothing written; a mapping that fails after
/// some pages are live unmaps those and disowns them, and the references the
/// caller counted are the caller's to take back.
#[cfg(target_os = "none")]
pub(crate) fn attach_shared(
    cpu: usize,
    identifier: i32,
    frames: &[usize],
    bytes: usize,
    writable: bool,
    executable: bool,
) -> Option<usize> {
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut()?;
        let task = scheduler.running.get(cpu).copied().flatten()?;
        let space = scheduler.space_of(task)?;
        let base = space.reserve(0, bytes)?;
        // The record is checked **before** the mapping, so a full record is a
        // refusal that costs nothing.  `remember_attach` is the writer and this
        // is the one place its answer is read, which keeps "is there room" in
        // the type that has the room.
        if !space.has_attach_room() {
            return None;
        }
        // SAFETY: the space is the running task's, so every address the region
        // takes is one it does not map yet, which is `reserve`'s answer and
        // the note `map_current` gives applies unchanged.
        if !unsafe { space.map_shared(base, frames, writable, executable) } {
            return None;
        }
        // The record goes in after the mapping succeeded; the room was checked
        // above, so this cannot fail, and a `false` here would be a state this
        // function created rather than one it found.
        space.remember_attach(base, identifier, frames.len());
        Some(base)
    })
}

/// Take the shared attach at `address` out of the running process, answering
/// the region it named and the frames it held.
///
/// The frames are answered rather than released, because releasing one takes
/// the page-table lock and this function holds the scheduler's; the caller
/// retires each after this returns, with the third answer, whether another
/// thread of the process could still reach them.
#[cfg(target_os = "none")]
pub(crate) fn detach_shared(
    cpu: usize,
    address: usize,
) -> Option<(i32, alloc::vec::Vec<usize>, bool)> {
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut()?;
        let task = scheduler.running.get(cpu).copied().flatten()?;
        let pid = scheduler.tasks.get(task)?.pid();
        let threaded = scheduler.surviving_thread(task, pid).is_some();
        let space = scheduler.space_of(task)?;
        // SAFETY: the space is the running task's and the address is one it
        // names; a `ShmDt` of an address this task is executing from is the
        // program's own mistake, and the machine reports it as a fault.
        let (identifier, frames) = unsafe { space.unmap_shared(address) }?;
        Some((identifier, frames, threaded))
    })
}

/// Read or set the running process's break.
///
/// `Some(current)` for a query, and the new break for a set that the space
/// accepted.  The **space** decides what is acceptable: it knows the window,
/// the stack above the image, and how many frames it already owns.
#[cfg(target_os = "none")]
pub(crate) fn brk_current(cpu: usize, requested: usize) -> Option<usize> {
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut()?;
        let task = scheduler.running.get(cpu).copied().flatten()?;
        let space = scheduler.space_of(task)?;
        // SAFETY: as `map_current`, the space is the running task's and the
        // pages a break adds are above every address it is using.
        let answer = unsafe { space.set_break(requested) };
        retire_frames(scheduler, task);
        answer
    })
}

/// Give back the pages the running process's space holds and no table names.
///
/// `ReclaimPages`'s work, and the only set this kernel can identify without
/// scanning every program's tables: a frame the space still records but whose
/// entry was cleared, by a `Munmap` that failed partway, or by a mapping the
/// space undid, is a frame nothing can reach and the space still owns.
///
/// `target` bounds the walk, zero meaning "all of them".  Answers how many
/// frames went back to the pool.
#[cfg(target_os = "none")]
pub(crate) fn reclaim_current(cpu: usize, target: usize) -> Option<usize> {
    with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut()?;
        let task = scheduler.running.get(cpu).copied().flatten()?;
        let space = scheduler.space_of(task)?;
        // SAFETY: as `map_current`, the space belongs to the running task.
        Some(unsafe { space.reclaim_unmapped(target) })
    })
}

/// Fork the running process: share its pages with a new task and hand the
/// context down.
///
/// The child inherits its parent's pages, the same frames, writable ones
/// demoted read-only for the copy-on-write fault that copies them if either
/// side writes, its parent's context (so it resumes at the instruction after
/// the `fork`), and a pid of its own.  What it does **not** inherit is the
/// parent's return value: the fork returns the child's pid to the parent and
/// zero to the child, which is the one difference the two processes running
/// the same instruction see.
///
/// A forked child resumes exactly where its parent asked, with the parent's
/// registers, including the stack pointer, which points into the page the two
/// now share.  A context built from scratch instead starts a task at the
/// beginning of a program of its own; that is a different call, `exec`, which
/// the kernel serves separately.
///
/// Answers the child's pid, or `None` when the share could not be made.
#[cfg(target_os = "none")]
pub fn fork_current(frame: &arch::Context) -> Result<u32, abi::Error> {
    let cpu = this_cpu();
    let (pid, parent) = with_scheduler(|scheduler| {
        let scheduler = scheduler.as_mut().ok_or(abi::Error::NotImplemented)?;
        scheduler.fork_current(cpu, frame)
    })?;

    // The child's descriptors are copied **here**, outside the scheduler's
    // lock: `inherit` takes the registry's, and a handler under the registry's
    // lock takes this one.  The two in one order everywhere is what makes the
    // pair safe, and this was the one place the order was the other way.
    //
    // Reported when it copied something: a boot whose programs open nothing
    // before forking has no line here, and a line for every fork would say the
    // mechanism ran on a boot that never used it.
    if let Some(copied) = crate::syscall::inherit(parent, pid as u32)
        && copied > 0
    {
        arch::serial::write_str("protofire: forked process ");
        arch::serial::write_u32(pid as u32);
        arch::serial::write_str(" inherited ");
        arch::serial::write_u32(copied as u32);
        arch::serial::write_str(" descriptor(s)\n");
    }
    // The child was held while its descriptors were copied; publish it only
    // after that copy is complete, so no CPU can run it against an empty table.
    // If `SIGKILL` arrived while the child was `Starting`, finish it now that
    // `inherit` has finished copying descriptors.
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .is_some_and(|scheduler| scheduler.publish_forked(pid as u32))
    });
    finish_terminated_tasks();
    // SAFETY: the boot's own IPI path, installed before any program ran.
    unsafe { arch::send_ipi_to_others() };
    Ok(pid as u32)
}

/// A host has no address space to copy, so a fork is a call the machine
/// cannot serve, reported as such rather than as a pid nobody can use.
#[cfg(not(target_os = "none"))]
pub fn fork_current(_frame: &arch::Context) -> Result<u32, abi::Error> {
    Err(abi::Error::NotImplemented)
}

/// A program image, built and ready to become a task: its space, the entry
/// point the loader chose, and the stack top its exec block sits under.
///
/// A named tuple rather than three loose values because one of them owns a
/// whole address space, and a name is where the release contract is written.
#[cfg(target_os = "none")]
pub(crate) type BuiltImage = (crate::address_space::AddressSpace, usize, usize);

/// Replace the running process's image with the file at `path`, and answer
/// its pid.
///
/// The error is the one that happened, not a single answer for all of them:
/// `NotFound` for a path nothing answers, `PermissionDenied` for an identity
/// the policy refuses, `InvalidArgument` for an image the loader will not map
/// or a call a spawned thread may not make, and `OutOfMemory` when the pool
/// cannot hold the new space.  The caller answers it rather than inventing a
/// pid, and the process keeps running the program it was running.  A single
/// answer for every failure is what this used to do, and it told a program
/// with a path typo that its memory was full.
#[cfg(target_os = "none")]
pub fn exec_current(
    frame: &mut arch::Context,
    path: &str,
    arguments: &str,
) -> Result<u32, abi::Error> {
    // Two things happen **before** the scheduler's lock, and that ordering is
    // the fix this change is for.  Building the image reads the file, and
    // closing the close-on-exec descriptors touches the registry: both take
    // the registry's lock, and a handler running under that lock takes this
    // one.  Two locks taken in one order everywhere cannot deadlock.
    //
    // The refusal comes before both.  An exec that is not going to happen must
    // not have closed the caller's close-on-exec descriptors on the way.
    let cpu = this_cpu();
    if !with_scheduler(|scheduler| scheduler.as_ref().is_some_and(|s| s.may_exec(cpu))) {
        return Err(abi::Error::InvalidArgument);
    }
    let (_, uid, gid) = current_identity().ok_or(abi::Error::NotImplemented)?;
    let built = Scheduler::build_image_space(path, arguments, uid, gid)?;
    let closed = match current_pid() {
        Some(pid) => crate::syscall::close_on_exec(pid),
        None => 0,
    };
    if closed > 0
        && let Some(pid) = current_pid()
    {
        arch::serial::write_str("protofire: process ");
        arch::serial::write_u32(pid);
        arch::serial::write_str(" closed ");
        arch::serial::write_u32(closed as u32);
        arch::serial::write_str(" close-on-exec descriptor(s)\n");
    }
    with_scheduler(|scheduler| {
        let Some(scheduler) = scheduler.as_mut() else {
            // SAFETY: built for this call; nothing has installed it.
            unsafe { built.0.release() };
            return Err(abi::Error::NotImplemented);
        };
        scheduler.exec_current(cpu, frame, path, arguments, built)
    })
}

/// A host has no file to become and no window to become it in.
#[cfg(not(target_os = "none"))]
pub fn exec_current(
    _frame: &mut arch::Context,
    _path: &str,
    _arguments: &str,
) -> Result<u32, abi::Error> {
    Err(abi::Error::NotImplemented)
}

/// Whether the task table can take one more task now.
///
/// The early query `spawn_process` makes before building an image; the
/// authoritative answer is `Scheduler::has_room` under the lock.
pub fn has_room() -> bool {
    with_scheduler(|scheduler| scheduler.as_ref().is_some_and(|s| s.has_room()))
}

/// Start a new process running the program at `path`, and answer its pid.
///
/// The caller is the parent, which is what makes the child a process the
/// caller can wait for: [`WaitProcessOf`] names a pid, and a supervisor that
/// started the child is the caller that knows which pid to name.
///
/// The error travels unchanged from [`Scheduler::spawn_from_file`], for the
/// reason `exec_current`'s doc states.
#[cfg(target_os = "none")]
pub fn spawn_process(path: &str, arguments: &str) -> Result<u32, abi::Error> {
    let Some((caller, uid, gid)) = current_identity() else {
        return Err(abi::Error::NotImplemented);
    };
    // A table with no room refuses before the image is read and mapped; the
    // check is repeated under the scheduler's lock in `spawn_from_file`, which
    // is the authoritative one when another CPU can take the last slot.
    if !has_room() {
        return Err(abi::Error::OutOfMemory);
    }
    // Built before the lock, for the reason `exec_current`'s comment gives.
    let built = Scheduler::build_image_space(path, arguments, uid, gid)?;
    with_scheduler(|scheduler| {
        let Some(scheduler) = scheduler.as_mut() else {
            // SAFETY: built for this call; nothing has installed it.
            unsafe { built.0.release() };
            return Err(abi::Error::NotImplemented);
        };
        scheduler.spawn_from_file(path, arguments, caller, built)
    })
}

/// A host has no scheduler to grow and no filesystem to read the program
/// from.
#[cfg(not(target_os = "none"))]
pub fn spawn_process(_path: &str, _arguments: &str) -> Result<u32, abi::Error> {
    Err(abi::Error::NotImplemented)
}

/// Queue a signal for `pid`, from the running process, and wake what waits.
///
/// A process signalling itself crosses no boundary and is not refused; the
/// answer is `NotFound` for a pid no task carries and `Busy` for a target
/// whose ring is full.
#[cfg(target_os = "none")]
pub fn send_signal(
    sender_pid: u32,
    pid: u32,
    signal: usize,
    payload: usize,
) -> Result<(), abi::Error> {
    let mut answer = Err(abi::Error::NotImplemented);
    with_scheduler(|scheduler| {
        if let Some(scheduler) = scheduler.as_mut() {
            answer = scheduler.send_signal_to(sender_pid, pid, signal, payload);
        }
    });
    answer
}

/// A host has no processes to signal.
#[cfg(not(target_os = "none"))]
pub fn send_signal(
    _sender_pid: u32,
    _pid: u32,
    _signal: usize,
    _payload: usize,
) -> Result<(), abi::Error> {
    Err(abi::Error::NotImplemented)
}

/// Move a handle into another process's mailbox, and wake what waits there.
///
/// The descriptor comes in already taken from the donor's table: a move that
/// failed hands it back to the caller, whose own path puts it back, because a
/// move that lost the handle on a failed send would be a close the sender
/// never asked for.
#[cfg(target_os = "none")]
pub(crate) fn send_handle(
    donor_pid: u32,
    pid: u32,
    descriptor: crate::syscall::table::Descriptor,
    rights: u32,
) -> Result<(), (abi::Error, crate::syscall::table::Descriptor)> {
    // Every failure of this move answers the handle back beside its error,
    // and the caller's path is what puts it back: a move that lost the handle
    // on a failed send would be a close the sender never asked for.  The
    // registry's absence is the same kind of failure, and it cannot happen on
    // a machine that is running a program, which is the only caller.
    with_scheduler(|scheduler| match scheduler.as_mut() {
        Some(scheduler) => scheduler.send_handle_to(donor_pid, pid, descriptor, rights),
        None => Err((abi::Error::NotImplemented, descriptor)),
    })
}

/// Take the running process's oldest moved handle, or park it until one
/// arrives.
///
/// `None` is a parked task, whose wake resumes the call for a retry; a
/// descriptor is the mailbox's oldest, still the donor's until the caller's
/// table re-owns it.
#[cfg(target_os = "none")]
pub(crate) fn receive_handle(
    frame: &arch::Context,
) -> Option<(crate::syscall::table::Descriptor, u32, u32)> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_mut()?.receive_handle_current(cpu, frame))
}

/// Take the running process's oldest pending signal, or park it until one
/// arrives.
///
/// The record is `(signal, sender_pid, payload)`; `None` is a parked task,
/// whose wake resumes the call for a retry.
#[cfg(target_os = "none")]
pub fn wait_signal(frame: &arch::Context) -> Option<(usize, u32, usize)> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_mut()?.wait_signal_current(cpu, frame))
}

/// A host has no signals to wait for.
#[cfg(not(target_os = "none"))]
pub fn wait_signal(_frame: &arch::Context) -> Option<(usize, u32, usize)> {
    None
}

/// Take the running process's oldest pending signal the mask names, or park
/// it until one arrives.
///
/// [`wait_signal`] with the reader's own selection in place of the task's
/// mask: a signalfd's reader names the signals it takes, and the task's own
/// mask does not filter for it, because holding a signal back from delivery
/// is why the program reads it through a descriptor at all.
///
/// The record is `(signal, sender_pid, payload)`; `None` is a parked task,
/// whose wake resumes the call for a retry.
#[cfg(target_os = "none")]
pub fn wait_signal_in(frame: &arch::Context, mask: u32) -> Option<(usize, u32, usize)> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_mut()?.wait_signal_in_current(cpu, frame, mask))
}

/// A host has no signals to wait for.
#[cfg(not(target_os = "none"))]
pub fn wait_signal_in(_frame: &arch::Context, _mask: u32) -> Option<(usize, u32, usize)> {
    None
}

/// Whether `pid` holds a pending signal the mask names.
///
/// The question a poll of a signalfd asks, and the one `readiness_at` needs:
/// reporting a signalfd ready with nothing matching queued would make a
/// caller loop on a read that parks.
#[cfg(target_os = "none")]
pub fn pending_signal_in(pid: u32, mask: u32) -> bool {
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .is_some_and(|s| s.pending_signal_in(pid, mask))
    })
}

/// A host has no signals pending.
#[cfg(not(target_os = "none"))]
pub fn pending_signal_in(_pid: u32, _mask: u32) -> bool {
    false
}

/// Set the running process's signal mask, answering what it was.
#[cfg(target_os = "none")]
pub fn set_signal_mask(mask: u32) -> u32 {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .map_or(0, |s| s.set_signal_mask_current(cpu, mask))
    })
}

/// A host has no mask to set.
#[cfg(not(target_os = "none"))]
pub fn set_signal_mask(_mask: u32) -> u32 {
    0
}

/// The running process's user id, if a process is running.
///
/// `current_pid`'s shape and its reason: the answer is the task the scheduler
/// is running, not a number the caller sent.  `None` on a host, which has no
/// processes, and `None` on a machine whose caller is not a task.
#[cfg(target_os = "none")]
pub fn current_uid() -> Option<security::token::UserId> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_ref().and_then(|s| s.current_uid_at(cpu)))
}

/// A host has no identity to answer.
#[cfg(not(target_os = "none"))]
pub fn current_uid() -> Option<security::token::UserId> {
    None
}

/// Change the identity of every task of process `pid`.
pub fn set_identity_of(
    pid: u32,
    uid: Option<security::token::UserId>,
    gid: Option<security::token::GroupId>,
) -> bool {
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .is_some_and(|scheduler| scheduler.set_identity_of(pid, uid, gid))
    })
}

/// The running process's primary group, for the reason [`current_uid`] gives.
#[cfg(target_os = "none")]
pub fn current_gid() -> Option<security::token::GroupId> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_ref().and_then(|s| s.current_gid_at(cpu)))
}

/// A host has no identity to answer.
#[cfg(not(target_os = "none"))]
pub fn current_gid() -> Option<security::token::GroupId> {
    None
}

/// The running task's pid, uid and gid, read under one scheduler lock.
#[cfg(target_os = "none")]
pub fn current_identity() -> Option<(u32, u32, u32)> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .and_then(|scheduler| scheduler.current_identity_at(cpu))
    })
}

/// A host has no identity to answer.
#[cfg(not(target_os = "none"))]
pub fn current_identity() -> Option<(u32, u32, u32)> {
    None
}

/// How many bits an affinity mask may name.
///
/// Bounded by the ABI rather than by the scheduler: a mask is a return value,
/// and the top fifteen words of `usize` are error codes.  Choosing this to be
/// strictly below that floor is what keeps every legal mask a value a caller
/// can read.
pub const AFFINITY_MASK_BITS: u32 = abi::introspect::AFFINITY_MASK_BITS;

/// Take the running task's wait deadline, answering what was stored.
///
/// The deadline of the blocking wait in flight, and the re-entry's way to
/// find it: a wait that answers "zero, the wait ran out" parks the
/// rewinding way, and the wake re-enters the call, which would recompute a
/// relative timeout into a new wait.  The first entry stores; this is the
/// re-entry's take, and the answer is `None` for a first entry and for a
/// wait that carries no deadline.
#[cfg(target_os = "none")]
pub fn take_wait_deadline() -> Option<u64> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()
            .and_then(|s| s.take_wait_deadline_current(cpu))
    })
}

/// A host has no waits in flight.
#[cfg(not(target_os = "none"))]
pub fn take_wait_deadline() -> Option<u64> {
    None
}

/// Store the running task's wait deadline, the first entry's conversion.
#[cfg(target_os = "none")]
pub fn store_wait_deadline(until: u64) {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        if let Some(s) = scheduler.as_mut() {
            s.store_wait_deadline_current(cpu, until);
        }
    })
}

/// A host stores nothing.
#[cfg(not(target_os = "none"))]
pub fn store_wait_deadline(_until: u64) {}

/// Clear the running task's wait deadline, the answering path's take.
#[cfg(target_os = "none")]
pub fn clear_wait_deadline() {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        if let Some(s) = scheduler.as_mut() {
            s.clear_wait_deadline_current(cpu);
        }
    })
}

/// A host clears nothing.
#[cfg(not(target_os = "none"))]
pub fn clear_wait_deadline() {}

/// Run the calling process's ring under `mask` and answer an unblocked
/// signal with the previous mask put back.
#[cfg(target_os = "none")]
pub fn sigsuspend(frame: &arch::Context, mask: u32) -> Option<(usize, u32, usize)> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_mut()?.sigsuspend_current(cpu, frame, mask))
}

/// A host has nothing to suspend.
#[cfg(not(target_os = "none"))]
pub fn sigsuspend(_frame: &arch::Context, _mask: u32) -> Option<(usize, u32, usize)> {
    None
}

/// Install (action `1`) or withdraw (action `0`) a program's handler for one
/// signal, answering whether the action was taken.
#[cfg(target_os = "none")]
pub fn set_signal_handler(signal: usize, action: usize, handler: usize) -> bool {
    let cpu = this_cpu();
    let mut answer = false;
    with_scheduler(|scheduler| {
        if let Some(scheduler) = scheduler.as_mut() {
            answer = scheduler.set_signal_handler_current(cpu, signal, action, handler);
        }
    });
    answer
}

/// A host has no programs to arm.
#[cfg(not(target_os = "none"))]
pub fn set_signal_handler(_signal: usize, _action: usize, _handler: usize) -> bool {
    false
}

/// The delivered-signal handler's exit: the displaced registers go back into
/// the frame, the interrupted flow resumes at `resume`, and nothing comes
/// back to the handler.
#[cfg(target_os = "none")]
pub fn signal_return(frame: &mut arch::Context, resume: usize) -> bool {
    let _ = resume;
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        let Some(scheduler) = scheduler.as_mut() else {
            return false;
        };
        let Some(index) = scheduler.running.get(cpu).copied().flatten() else {
            return false;
        };
        let Some(task) = scheduler.tasks.get_mut(index) else {
            return false;
        };
        let Some(saved) = task.pop_saved_context() else {
            return false;
        };
        if task.suspend_interrupted
            && task.saved_depth == 0
            && let Some(restore) = task.suspend_restore.take()
        {
            task.signal_mask = restore;
        }
        // The whole context comes home, the registers, and the resume the
        // delivery stashed with them, which is the interrupted instruction
        // itself.  The handler's `resume` argument is the same address and
        // is not needed: the context is the truth the kernel kept.
        *frame = saved;
        true
    })
}

/// A host has no delivered signal to return from.
#[cfg(not(target_os = "none"))]
pub fn signal_return(_frame: &mut arch::Context, _resume: usize) -> bool {
    false
}

/// Whether `ancestor` started `descendant`, directly or through more forks.
///
/// The descriptor table's ancestor rule used this until each
/// process its own number-to-slot table; the walk remains a fact a caller of
/// the scheduler can ask for.
pub fn is_ancestor_of(ancestor: u32, descendant: u32) -> bool {
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .is_some_and(|s| s.is_ancestor_of(ancestor, descendant))
    })
}

/// Which programs turned their own per-call diagnostics off.
///
/// One bit per pid, and a pid past the mask is answered `false` rather than
/// aliased onto another program's bit: a wrong answer here would silence
/// someone else's boot evidence, which is the opposite of what the call is.
static DIAGNOSTIC_QUIET: ::core::sync::atomic::AtomicU64 = ::core::sync::atomic::AtomicU64::new(0);

/// Whether `pid` asked the kernel to keep its per-call lines to itself.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
pub(crate) fn diagnostics_quiet_for(pid: u32) -> bool {
    pid < 64 && (DIAGNOSTIC_QUIET.load(::core::sync::atomic::Ordering::Acquire) >> pid) & 1 == 1
}

/// Set or clear `pid`'s bit, answering whether the pid fit the mask.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
pub(crate) fn set_diagnostics_quiet_for(pid: u32, quiet: bool) -> bool {
    if pid >= 64 {
        return false;
    }
    let bit = 1u64 << pid;
    if quiet {
        DIAGNOSTIC_QUIET.fetch_or(bit, ::core::sync::atomic::Ordering::AcqRel);
    } else {
        DIAGNOSTIC_QUIET.fetch_and(!bit, ::core::sync::atomic::Ordering::AcqRel);
    }
    true
}

/// Whether the running program asked for quiet diagnostics.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
pub(crate) fn diagnostics_quiet() -> bool {
    current_pid().is_some_and(diagnostics_quiet_for)
}

/// Set or clear the running program's bit, answering whether it did.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
pub(crate) fn set_diagnostics_quiet(quiet: bool) -> bool {
    current_pid().is_some_and(|pid| set_diagnostics_quiet_for(pid, quiet))
}

/// The boot's own pid, for the scheduler calls that run before any program.
pub fn current_pid() -> Option<u32> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_ref()?.current_pid(cpu))
}

/// Start a second thread in the calling task's process, answering its id.
///
/// The one entry the `ThreadSpawn` handler reaches.  The stack is the caller's
/// and so is the entry; the kernel's share is the task, the identity and the
/// space the thread finds through its pid.
#[cfg(target_os = "none")]
pub fn spawn_thread(cpu: usize, entry: usize, argument: usize, stack_top: usize) -> Option<u32> {
    with_scheduler(|scheduler| {
        scheduler
            .as_mut()?
            .spawn_thread(cpu, entry, argument, stack_top)
    })
}

/// A host has no process to start a thread in.
#[cfg(not(target_os = "none"))]
pub fn spawn_thread(
    _cpu: usize,
    _entry: usize,
    _argument: usize,
    _stack_top: usize,
) -> Option<u32> {
    None
}

/// A non-boot CPU the running task has run on, or `usize::MAX`.
///
/// The question a program's exit asks when the boot reports that programs ran
/// in parallel.  The CPU it exits on is not that question: a task taken back by
/// the boot CPU before its last instruction is still a task that ran beside it,
/// and a report built from the exit's own CPU called those boots "0 non-boot
/// CPUs", four in fifteen, on a boot whose own `task migrations` line named
/// the move.
pub fn current_ran_off_boot_cpu() -> usize {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler.as_ref().map_or(usize::MAX, |scheduler| {
            scheduler.current_ran_off_boot_cpu(cpu)
        })
    })
}

/// The parent of the running task, if a scheduler is installed.
pub fn current_parent() -> Option<u32> {
    let cpu = this_cpu();
    with_scheduler(|scheduler| scheduler.as_ref()?.current_parent(cpu))
}

/// Every process that has exited, with its id and status.
///
/// Reported as a list rather than looked up by a guessed id: the boot's tasks
/// are the processes it built, and asking for pids 1..3 would answer nothing on
/// a boot that numbered them differently.
pub fn exit_statuses() -> alloc::vec::Vec<(u32, usize)> {
    with_scheduler(|scheduler| match scheduler.as_ref() {
        Some(scheduler) => scheduler.exited_with_status(),
        None => alloc::vec::Vec::new(),
    })
}

/// The status a process exited with, if it has exited.
pub fn exit_status(pid: u32) -> Option<Option<usize>> {
    with_scheduler(|scheduler| scheduler.as_ref()?.exit_status(pid))
}

/// Whether a task other than the running one can be selected.
///
/// What a wait asks before it parks: with nothing else runnable no exit can
/// arrive, and blocking would be a hang rather than a wait.
pub fn has_runnable_except_current() -> bool {
    let cpu = this_cpu();
    with_scheduler(|scheduler| {
        scheduler
            .as_ref()
            .is_some_and(|scheduler| scheduler.has_other_runnable(cpu))
    })
}

pub fn is_exit(call: &CallFrame) -> bool {
    call.number == syscall::SyscallNumber::Exit as usize
}

/// Wait here until a sleeping program's deadline passes.
///
/// This replaces a `halt` loop.  When every program is asleep the scheduler
/// has nothing to resume, and the trap path's return would land on a program
/// that is not runnable.  The choices are to stop the machine or to wait for
/// the tick that wakes one; stopping is the boot ending with work left.
///
/// The timer keeps firing, and its handler calls [`wake_expired`], which is
/// what turns a deadline into a runnable task.  The loop below takes the
/// interrupt, the handler wakes a task, and `arch::wait_for_a_wakeup` returns
/// once one is runnable.  The scheduler is then asked for a context and the
/// trap path resumes it.
///
/// A supervisor call arrives through an **interrupt gate**, which clears the
/// interrupt flag on entry, so the kernel runs with interrupts masked for the
/// whole of a served call, and a wait that did not unmask them waits for a tick
/// that can never be delivered.  x86_64's `sti` is that unmask and aarch64 has
/// no such flag to clear.  `arch::wait_for_a_wakeup` is the whole of the
/// machine half: it unmasks where there is something to unmask and stops the
/// core until something says the world changed.  The boot hung once with
/// `every program is asleep, waiting` and no tick, because the kernel had tried
/// to spell `sti` itself.
///
/// On aarch64 that "something" is an **event**, not an interrupt: the timer's
/// PPI was measured not to reach a started core's idle, so a wait on an
/// interrupt there parks a core for ever, 22 boots of 40 ended without
/// confirmation.  [`arch::wait_for_a_wakeup`] waits on `wfe` and the kernel's
/// inter-CPU wake issues a `sev` beside its SGI, which measured 0 of 100.
///
/// A spin bound was here, at a million waits, on the argument that a machine
/// whose timer does not tick should say so rather than hang.  It fired on a
/// healthy aarch64 boot: a `wfi` returns on every tick whether or not that
/// tick ended the wait, so the counter measured the boot's speed and not a
/// fault.  What ends the loop is `wake_expired` turning a deadline into a
/// runnable task, and a machine that never does that is a machine that hangs,
/// with a log that already said "every program is asleep, waiting".
///
/// ## The boot can end while this loops
///
/// The task being waited for can be the last one that is not finished, and the
/// CPU that could have woken it can already be gone.  A debugger attached to a
/// stalled boot caught exactly that: one CPU halted, the other here, waiting
/// for a sleep that belonged to a machine which had already said it was over.
///
/// So the loop asks whether the boot is over and hands the ending to
/// [`crate::programs::report_and_finish`] rather than stopping here.  That call
/// knows whether this CPU is the reporting one or a loser that should stop, and
/// it is what releases the spaces every CPU has finished with; stopping here
/// instead would leave the report to a CPU that had already halted, which is
/// the same deadlock wearing a different hat.
pub fn idle_until_woken() {
    let _idle_guard = crate::shootdown::suspend_call_for_idle();
    while has_sleeping() && !has_selectable() {
        if crate::programs::boot_is_finished() {
            crate::programs::report_and_finish()
        }
        // The deferred device work (including device service polling moved out
        // of the timer interrupt) runs between waits in program context, where
        // it may take locks the interrupt handler must not acquire.
        crate::deferred::run();
        if has_selectable() {
            break;
        }
        arch::wait_for_a_wakeup();
    }
}

#[cfg(test)]
mod tests;
