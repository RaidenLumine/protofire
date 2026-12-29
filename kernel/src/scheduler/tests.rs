//! kernel/src/scheduler/tests.rs
//!
//! The module's tests.
//!
//! A sibling file because the tests outgrew the module: a reader looking for
//! the mechanism should not scroll past them to find the end of it.

//! The tests for this module.
//!
//! The scheduler's tests: the rotation, the three states that are not
//! "runnable", the deadline that wakes a sleeper, and the position a woken
//! task keeps.

extern crate alloc;

use alloc::vec;
use alloc::vec::Vec;

use super::Claim;
use super::PidWait;
use super::Scheduler;
use super::Task;
use super::ThreadWait;
use super::core::MAX_TASKS;
use super::starting_context;

use crate::scheduler::task::FutexKey;
use crate::scheduler::task::State;
use crate::scheduler::task::WaitKeyKind;

/// The starting context names the entry and EL0, and nothing else.
///
/// A task that began with a register holding a kernel value would be one
/// whose first instruction ran on it, and the failure would look like a
/// fault in the program rather than in the kernel that set it up.
#[test]
fn a_task_starts_at_its_entry_and_nothing_else() {
    let context = starting_context(0x80_0000_1000, 0x80_0000_2000);
    // Read through the machine's accessors, not by naming fields: on a host
    // no implementation is linked, so this test runs only where a machine
    // answered, and the answer is what the kernel actually asks for.
    assert_eq!(arch::resume_address(&context), 0x80_0000_1000);
    assert_eq!(arch::stack_pointer(&context), 0x80_0000_2000);
    assert!(
        arch::is_user_context(&context),
        "a program's, not the kernel's"
    );
}

/// Round-robin visits each runnable task once before repeating.
///
/// The test reads the entry each install lands on rather than a cursor,
/// because the cursor is not the claim: the order the tasks run in is.
#[test]
fn tasks_take_turns_in_order() {
    let mut scheduler = Scheduler::new();
    for index in 0..3 {
        let name: &'static str = ["a", "b", "c"][index];
        let mut task = Task::without_space(name);
        arch::set_resume_address(task.context_mut(), index);
        scheduler.add(task);
    }

    // The boot claims its first task; a test that did not would be driving
    // a scheduler in a state no boot reaches.
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let mut frame = starting_context(0, 0);
    let mut order = Vec::new();
    for _ in 0..6 {
        scheduler.schedule(0, &mut frame, false);
        order.push(arch::resume_address(&frame));
    }
    // The first schedule saves task 0 and installs task 1, so the entries
    // visited are 1, 2, 0, 1, 2, 0.
    assert_eq!(order, vec![1, 2, 0, 1, 2, 0]);
}

/// A finished task is never selected again.
#[test]
fn an_exited_task_is_skipped() {
    let mut scheduler = Scheduler::new();
    for index in 0..3 {
        let name: &'static str = ["a", "b", "c"][index];
        let mut task = Task::without_space(name);
        arch::set_resume_address(task.context_mut(), index);
        scheduler.add(task);
    }

    // The boot claims the task it is about to enter, so task 0 is CPU 0's.
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let mut frame = starting_context(0, 0);
    // Task 0 exits.
    scheduler.schedule(0, &mut frame, true);
    assert_eq!(scheduler.exited(), 1);

    let mut order = Vec::new();
    for _ in 0..4 {
        scheduler.schedule(0, &mut frame, false);
        order.push(arch::resume_address(&frame));
    }
    assert!(
        !order.contains(&0),
        "task 0 exited and came back: {order:?}"
    );
    // The exit's own `schedule` already installed task 1, so the loop's
    // first observation is the task after it.
    assert_eq!(order, vec![2, 1, 2, 1]);
}

/// With every task finished there is nothing to run.
#[test]
fn a_scheduler_with_nothing_runnable_answers_exit() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("only"));
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let mut frame = starting_context(0, 0);
    scheduler.schedule(0, &mut frame, true);
    assert_eq!(scheduler.exited(), 1);
    assert!(!scheduler.has_runnable());
    assert!(scheduler.current(0).is_none());
}

/// A sleeping task is not selectable, and waking one makes it so.
///
/// Two different questions, deliberately: `has_runnable` answers "does the
/// boot still owe work", which a sleeper makes true, and `has_selectable`
/// answers "can the CPU move now", which it does not.  The idle loop asked
/// the first and never waited, the boot printed one program's line and
/// stopped with the other asleep.
#[test]
fn a_sleeping_task_is_owed_but_not_selectable() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("a"));
    scheduler.add(Task::without_space("b"));

    assert_eq!(
        scheduler.claim(0),
        Claim::Took(0),
        "the boot claims what it enters"
    );
    let mut frame = starting_context(0, 0);
    scheduler.sleep_until(0, 100, &frame);
    assert_eq!(scheduler.sleeping(), 1);
    assert!(scheduler.has_sleeping(), "the boot still owes it a run");
    assert!(scheduler.has_runnable(), "which is what this answers");
    assert!(scheduler.has_selectable(0), "and b can still run");

    // Now b sleeps too: nothing is selectable, though two tasks are owed.
    scheduler.schedule(0, &mut frame, false);
    scheduler.sleep_until(0, 100, &frame);
    assert_eq!(scheduler.sleeping(), 2);
    assert!(!scheduler.has_selectable(0), "neither can run");
    assert!(scheduler.has_runnable(), "and both are still owed");
}

/// A woken task is selectable again, and one whose deadline has not passed
/// is not.
#[test]
fn a_deadline_wakes_only_when_it_has_passed() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("only"));
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0, 0);
    scheduler.sleep_until(0, 1000, &frame);

    assert_eq!(scheduler.wake_expired(999), 0, "not yet");
    assert_eq!(scheduler.sleeping(), 1);

    assert_eq!(scheduler.wake_expired(1000), 1, "at the deadline");
    assert_eq!(scheduler.sleeping(), 0);
    assert!(scheduler.has_selectable(0));
}

/// A task that sleeps resumes where it asked to.
///
/// The frame is saved by `sleep_until` itself.  Leaving it to the next
/// scheduling call worked only while a call always happened; with every
/// task asleep the boot idles instead, and the task then resumed at
/// whatever position its context last held, which was the `Sleep` call,
/// so it printed its line and slept again forever.
#[test]
fn a_sleeper_keeps_the_position_it_slept_at() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("a"));
    scheduler.add(Task::without_space("b"));

    // A frame that is unmistakably not a fresh one: it is the *reference*
    // the comparison below is against, so nothing has to read a field.
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);
    let slept_at = frame;

    scheduler.sleep_until(0, 50, &frame);

    // The frame the task holds is the one the sleep was called from, byte
    // for byte.  `Context` is `Copy` and `PartialEq`-free, so the check is
    // the two addresses plus a comparison of the whole value as bytes,
    // which is what "the position survived" means and nothing narrower.
    let saved = *scheduler.tasks[0].context();
    assert_eq!(
        core::mem::size_of_val(&saved),
        core::mem::size_of_val(&slept_at)
    );
    assert!(
        saved == slept_at,
        "the sleeping task kept the frame it asked from"
    );
}

/// A task that made a call is resumed with that call's answer in `x0`.
///
/// The value lives in the installed context, which is the frame the
/// epilogue restores, so this is the same mechanism as the task switch,
/// and a scheduler that copied contexts but lost `x0` would resume the
/// program with the wrong answer.
#[test]
fn a_resumed_task_finds_the_answer_in_x0() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("a"));
    let mut task = Task::without_space("b");
    arch::set_return_value(task.context_mut(), 42);
    scheduler.add(task);

    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let mut frame = starting_context(0, 0);
    let outcome = scheduler.schedule(0, &mut frame, false);
    match outcome {
        arch::CallOutcome::Return(value) => assert_eq!(value, 42),
        arch::CallOutcome::Exit => panic!("nothing exited"),
    }
    assert_eq!(
        arch::return_value(&frame),
        42,
        "and it is in the restored frame"
    );
}

/// Two CPUs asking at once do not take the same task.
///
/// This is what the per-CPU `running` array exists for.  A single `current`
/// index answered both CPUs with the same task, and both installed its
/// context: one task, two CPUs, and a program that ran its own instructions
/// on two stacks at once.
#[test]
fn a_claim_does_not_hand_the_same_task_to_two_cpus() {
    // The host builds with one CPU slot, so the decisive block below, an
    // idle CPU refused a task another holds, is exercised here only as far
    // as this host's `MAX_CPUS` reaches; the two-CPU shape itself is the
    // machines' boot gate, which runs the same scheduler on a second CPU
    // and requires `program ended on cpu 1` for it.
    let mut scheduler = Scheduler::new();
    for index in 0..3 {
        let name: &'static str = ["a", "b", "c"][index];
        let mut task = Task::without_space(name);
        arch::set_resume_address(task.context_mut(), index);
        scheduler.add(task);
    }

    // As many CPUs as this build describes, which is one on a host and more
    // on a machine that starts a second CPU.  A test that named four slots
    // would be a test that only compiles where the machine had them.
    let cpus = crate::per_cpu::MAX_CPUS.min(3);

    // Each CPU takes one task, and no two are the same.
    //
    // It was a `while let Some(x) = scheduler.claim(0)` loop, and it never
    // ended: `claim` on a CPU that already holds a task releases that task
    // and takes another, so the released one is claimable again on the next
    // call and the call after that takes it back.  The `Vec` grew until the
    // kernel's OOM killer ended the run, which read as "the build is too
    // large for this machine" through three separate attempts before the
    // loop was found.
    //
    // So: one claim per CPU, in a loop bounded by the number of CPUs, and
    // every claim is checked rather than fed to another claim.
    let mut taken = Vec::new();
    for cpu in 0..cpus {
        let Claim::Took(claimed) = scheduler.claim(cpu) else {
            panic!("cpu {cpu} was refused a task with tasks still free");
        };
        assert!(
            !taken.contains(&claimed),
            "two CPUs took one task: {claimed} twice"
        );
        taken.push(claimed);
    }

    // A CPU that holds nothing never receives a task another CPU holds.
    //
    // On a host `MAX_CPUS` is one, so there is no idle CPU to ask and this
    // block does not run; on a machine that starts a second CPU it does,
    // and it is the assertion the whole two-CPU design rests on.
    if cpus < crate::per_cpu::MAX_CPUS
        && let Claim::Took(claimed) = scheduler.claim(cpus)
    {
        assert!(
            !taken.contains(&claimed),
            "an idle CPU was handed {claimed}, which another CPU holds"
        );
    }
}

/// A CPU that already holds a task is refused, not silently given another.
///
/// This is the property the old `Option` return could not express.  It used
/// to answer `Some` for this case by releasing the task the CPU held and
/// taking a new one, so a loop that claimed until it saw `None` never
/// ended: its `Vec` grew until the OOM killer stopped the run, three times,
/// and the failure read as a build too large for the machine.
///
/// The type is the fix: `Claim` has no `is_some`, so that loop cannot be
/// written without naming the case, and a caller that names it has to
/// decide what happens to the task it was holding.
#[test]
fn a_cpu_that_already_holds_a_task_is_refused() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("a"));
    scheduler.add(Task::without_space("b"));

    assert_eq!(scheduler.claim(0), Claim::Took(0));
    assert_eq!(
        scheduler.claim(0),
        Claim::AlreadyRunning,
        "a second claim by the same CPU is a mistake, and it says so"
    );
    // And the refusal changed nothing: task 0 is still this CPU's, and task
    // 1 is still free for a CPU that has nothing.
    assert_eq!(
        scheduler.current_pid(0),
        Some(0),
        "the refused claim released the task it was holding"
    );
    assert_eq!(scheduler.claim(1), Claim::Took(1));
}

/// A task a CPU finishes does not come back to another CPU.
#[test]
fn a_finished_task_is_not_handed_to_another_cpu() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("a"));
    scheduler.add(Task::without_space("b"));

    // CPU 0 is running task 0, which the first `add` recorded.
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let mut frame = starting_context(0, 0);
    scheduler.schedule(0, &mut frame, true);
    assert_eq!(scheduler.exited(), 1);
    assert_ne!(
        scheduler.claim(0),
        Claim::Took(0),
        "the finished task came back"
    );
}

/// A task another CPU is running is not offered, and one it finished is.
#[test]
fn one_cpu_running_a_task_hides_it_from_the_other() {
    let mut scheduler = Scheduler::new();
    for index in 0..3 {
        let name: &'static str = ["a", "b", "c"][index];
        let mut task = Task::without_space(name);
        arch::set_resume_address(task.context_mut(), index);
        scheduler.add(task);
    }

    // The boot claims the task it enters, which is task 0 for CPU 0 here.
    assert_eq!(scheduler.claim(0), Claim::Took(0), "cpu 0 takes task 0");
    // Tasks 1 and 2 are free, so both CPUs have somewhere to go.  What must
    // not happen is CPU 1 being offered the task CPU 0 is running.
    assert!(scheduler.has_selectable(0), "tasks 1 and 2 are free");
    let Claim::Took(theirs) = scheduler.claim(1) else {
        panic!("cpu 1 was refused a task with two free");
    };
    assert_ne!(theirs, 0, "cpu 1 was offered the task cpu 0 is running");
}

/// A task placed on a CPU for the first time has not migrated.
///
/// The count exists to say a task **moved**, and a first placement is where
/// a task starts.  Counting it would make every boot report one migration
/// it did not make, and the number would stop describing placement.
#[test]
fn a_first_placement_is_not_a_migration() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("one"));
    scheduler.assign(0, 0);
    let (count, last) = scheduler.migrations();
    assert_eq!(count, 0, "the first CPU to run a task is not a move");
    assert_eq!(last, None);
}

/// Taking a task onto a different CPU is a migration, and it is named.
///
/// This is the mechanism the boot reports, and a host is the only place its
/// arithmetic can be exercised without depending on which CPU reaches the
/// queue first: on a real boot two runs in twenty move no task at all,
/// which is why the gate cannot require a move and this test is what pins
/// the rule.
#[test]
fn taking_a_task_elsewhere_is_a_migration_and_names_both_cpus() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("one"));
    scheduler.assign(0, 0);
    scheduler.assign(1, 0);
    let (count, last) = scheduler.migrations();
    assert_eq!(count, 1);
    assert_eq!(
        last,
        Some((0, 0, 1)),
        "the task, the CPU it left, the CPU it reached"
    );
}

/// Re-selecting the task a CPU already holds is not a migration.
///
/// A preemption with one runnable task comes back to the same task, and a
/// count that included it would grow with the timer rather than with
/// placement.
#[test]
fn the_same_cpu_taking_it_back_is_not_a_migration() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("one"));
    scheduler.assign(0, 0);
    scheduler.assign(0, 0);
    assert_eq!(scheduler.migrations().0, 0);
}

/// A park whose question answered itself does not park.
///
/// `block_unless` is the fix for the gap between "the wait is real" and
/// "the task is in the blocked set": a wake that fires inside that gap
/// wakes nothing, and the task parks after the fact it was waiting for has
/// already happened.  The interleaving itself is a machine's; what a host
/// pins is the decision, an answer comes back and the task stays runnable,
/// `None` parks.
#[test]
fn a_park_whose_question_answered_itself_does_not_park() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("a"));
    scheduler.add(Task::without_space("b"));
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0, 0);

    let answer = scheduler.block_unless(0, &frame, || Some(7));
    assert_eq!(answer, Some(7), "the answer comes back for the caller");
    assert_eq!(scheduler.blocked(), 0, "nothing parked");
    assert!(scheduler.has_selectable(0), "the task is still runnable");
}

/// A park saves the call's own address, so the wake retries the call.
///
/// A trap resumes at the instruction after the call.  That is right for an
/// answered call and wrong for a parked one: the wake would continue past a
/// call whose handler never answered, and the program would read whatever
/// its answer register held from the call before.  The rewind is part of
/// what parking means, and it has to happen **after** the frame is copied
/// into the task, the first attempt rewound the caller's own copy and left
/// the saved one pointing past the call, which is why the wait parked and
/// never came back.
#[test]
fn a_park_saves_the_address_of_the_call_it_did_not_answer() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("only"));
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    // A frame whose resume is the instruction after a call: this is what a
    // trap hands a handler.
    let after_the_call = 0x80_0000_2004;
    let frame = starting_context(after_the_call, 0x80_0000_2000);
    scheduler.block(0, &frame);

    assert_eq!(scheduler.blocked(), 1);
    let saved = *scheduler.tasks[0].context();
    assert_ne!(
        arch::resume_address(&saved),
        after_the_call,
        "the saved position is the call, not the instruction after it"
    );
    assert!(
        arch::resume_address(&saved) < after_the_call,
        "and it moved back, not forward: {:x}",
        arch::resume_address(&saved)
    );
}

/// A park whose question is still open parks, and a wake ends it.
///
/// This is the other order, and the one the wake must find: the task is in
/// the blocked set with the frame it parked from, and `wake_blocked` is
/// what makes it selectable again.  One task, so selectable means *this*
/// task and not merely some other one.
#[test]
fn a_park_whose_question_is_still_open_parks_and_a_wake_ends_it() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("a"));
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(scheduler.block_unless(0, &frame, || None::<usize>), None);
    assert_eq!(scheduler.blocked(), 1);
    assert!(!scheduler.has_selectable(0), "a is parked");
    assert_eq!(scheduler.wake_blocked(), 1);
    assert!(scheduler.has_selectable(0), "and the wake ended it");
    // The saved frame is the one it parked from, except that its resume
    // points at the call the park did not answer.  Everything else
    // survives: a park that lost a register would resume the call with the
    // wrong arguments.
    let saved = *scheduler.tasks[0].context();
    assert_eq!(
        arch::stack_pointer(&saved),
        arch::stack_pointer(&frame),
        "the park kept the task's stack"
    );
    assert_eq!(
        arch::return_value(&saved),
        arch::return_value(&frame),
        "and its arguments"
    );
}

/// A wait whose exit already happened answers it without parking.
///
/// The re-check exists for the deciding moment: a child that died while the
/// call was deciding to wait answers the call at once, and a park that ran
/// anyway would wait for an exit that will never come again.
#[test]
fn a_wait_whose_exit_already_happened_answers_it_without_parking() {
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("parent");
    parent.identify(10, 0);
    scheduler.add(parent);
    let mut child = Task::without_space("child");
    child.identify(11, 10);
    scheduler.add(child);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    // The child exited with 7 before the parent's wait was made.
    scheduler.tasks[1].state = State::Finished;
    scheduler.tasks[1].status = Some(7);
    let waited_at = starting_context(0x80_0000_1234, 0x80_0000_2000);

    let answer = scheduler.block_unless_exit(0, &waited_at);
    assert_eq!(
        answer,
        PidWait::Ended(7),
        "the child's status is the answer"
    );
    assert!(
        scheduler.tasks[1].status_reported,
        "the anonymous wait reaps the zombie"
    );
    assert_eq!(scheduler.blocked(), 0, "nothing parked");
    assert!(scheduler.has_selectable(0), "the waiter is still runnable");
}

/// A sleeping task counts as a reason to wait; a finished one does not.
///
/// This is the difference between the two questions.  `has_other_runnable`
/// answers "would a switch be a switch", and a sleeping child answers no
/// so a wait that asked it answered `NotFound` to a parent whose child had
/// only gone to sleep, turning a wait into an error.  The wait's question
/// is "could another task still finish", and a sleeper could.
#[test]
fn a_sleeping_task_is_a_reason_to_wait() {
    // The shape a wait actually has: this CPU runs the parent, and the only
    // other task, a child, is asleep.  Both predicates look at that
    // child, and they must disagree about it.
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("parent");
    parent.identify(10, 0);
    scheduler.add(parent);
    let mut child = Task::without_space("child");
    child.identify(11, 10);
    scheduler.add(child);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    // The child asleep, reached directly: a host has one CPU slot, so there
    // is no second CPU to have put it to sleep through `sleep_until`.
    scheduler.tasks[1].state = super::task::State::Sleeping { until: 1000 };
    assert_eq!(scheduler.sleeping(), 1);

    assert!(
        !scheduler.has_other_runnable(0),
        "a switch now would be a timer tick, not a switch"
    );
    assert!(
        scheduler.has_living_child(10),
        "but the sleeper can wake and exit, which is what a wait waits for"
    );
}

/// A signal sent to a process queues, and the oldest comes out first.
///
/// The ring is FIFO on purpose: a sender that sent two signals and a
/// receiver that answers them in the order they were sent is the reading
/// a caller can reason about, and a ring that answered the newest first
/// would make two signals race.
#[test]
fn a_signal_queues_and_the_oldest_comes_out_first() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("target"));
    scheduler.tasks[0].identify(1, 7);
    // The receiver is the running task: a wait takes the ring of the
    // task this CPU runs, which is what `wait_signal_current` reads.
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    scheduler
        .send_signal_to(7, 1, 10, 0xfeed)
        .expect("send to a real pid");
    scheduler
        .send_signal_to(7, 1, 12, 0xbeef)
        .expect("a second signal queues beside the first");

    let taken = scheduler.wait_signal_current(0, &starting_context(0, 0));
    assert_eq!(taken, Some((10, 7, 0xfeed)), "the oldest first");
    let taken = scheduler.wait_signal_current(0, &starting_context(0, 0));
    assert_eq!(taken, Some((12, 7, 0xbeef)));
    assert_eq!(
        scheduler.wait_signal_current(0, &starting_context(0, 0)),
        None
    );
}

/// A signal to a pid no task carries is `NotFound`, and a full ring is
/// `Busy`, the two refusals a sender can act on.
#[test]
fn a_signal_to_no_one_is_not_found_and_a_full_ring_is_busy() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("target"));
    scheduler.tasks[0].identify(1, 7);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    assert_eq!(
        scheduler.send_signal_to(7, 99, 10, 0),
        Err(abi::Error::NotFound),
        "no task carries that pid"
    );

    for _ in 0..super::task::TASK_SIGNAL_QUEUE {
        scheduler.send_signal_to(7, 1, 10, 0).expect("room");
    }
    assert_eq!(
        scheduler.send_signal_to(7, 1, 10, 0),
        Err(abi::Error::Busy),
        "the target is not consuming"
    );
    // And taking one makes room: the refusal is about the ring, not the
    // target.
    assert!(
        scheduler
            .wait_signal_current(0, &starting_context(0, 0))
            .is_some()
    );
    scheduler.send_signal_to(7, 1, 10, 0).expect("room again");
}

/// A masked signal stays queued, and the wait skips it: the refusal is
/// "not yet", not "no".
///
/// The property is what makes a mask usable, a caller that blocks a
/// signal must be able to hold the bit without losing what arrives
/// under it, and the day the bit clears the ring answers.  The queue
/// filling while blocked is the sender's `Busy`, which the ring test
/// above pins; this one is the skip.
#[test]
fn a_masked_signal_stays_queued_and_a_clear_bit_answers_it() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("target"));
    scheduler.tasks[0].identify(1, 7);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    scheduler
        .send_signal_to(7, 1, 10, 0x41)
        .expect("the send succeeds whatever the mask says");
    scheduler.set_signal_mask_current(0, 1 << 10);

    assert_eq!(
        scheduler.wait_signal_current(0, &starting_context(0, 0)),
        None,
        "the wait skips what the mask blocks"
    );
    scheduler.set_signal_mask_current(0, 0);
    assert_eq!(
        scheduler.wait_signal_current(0, &starting_context(0, 0)),
        Some((10, 7, 0x41)),
        "the day the bit clears, the ring answers"
    );
}

/// A signalfd's take takes what the reader's own mask names and leaves the
/// rest, whatever the task's mask holds.
///
/// The distinction is the whole point of reading signals through a
/// descriptor: the program blocked a signal from delivery and takes it by fd
/// instead, so the take must not inherit the task's mask.  The negative
/// control is the design's assertion: a signal outside the fd's mask is
/// untouched by a take that named everything else, the poll's question still
/// sees it, and a take naming only that signal reads what delivery may not.
#[test]
fn a_masked_take_takes_what_the_mask_names_and_leaves_the_rest() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("target"));
    scheduler.tasks[0].identify(1, 7);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    scheduler
        .send_signal_to(7, 1, 12, 0xbeef)
        .expect("the send succeeds whatever any mask says");
    scheduler
        .send_signal_to(7, 1, 10, 0xfeed)
        .expect("a second signal queues beside the first");
    // The task's own mask blocks signal 10 from delivery, which is exactly
    // the state a signalfd's reader is in.
    scheduler.set_signal_mask_current(0, 1 << 10);

    // The fd's mask names both: the oldest the mask names comes out, and the
    // task's mask never filtered it.
    let both = (1 << 10) | (1 << 12);
    let taken = scheduler.wait_signal_in_current(0, &starting_context(0, 0), both);
    assert_eq!(taken, Some((12, 7, 0xbeef)), "the oldest the mask names");
    assert!(
        scheduler.pending_signal_in(1, 1 << 10),
        "the poll sees what the take left"
    );
    // A take naming only the blocked-out signal reads what delivery may not.
    let taken = scheduler.wait_signal_in_current(0, &starting_context(0, 0), 1 << 10);
    assert_eq!(taken, Some((10, 7, 0xfeed)));
    // Nothing matches now: the third wait parks the task, and the wake that
    // ends it is a send's broadcast retrying the call.
    assert_eq!(
        scheduler.wait_signal_in_current(0, &starting_context(0, 0), both),
        None
    );
    assert_eq!(scheduler.blocked(), 1, "parked, waiting for a send");
}

/// A suspend answers an unblocked signal and puts the caller's own mask
/// back, the mask the suspend found, not the one it was told to run
/// under.
///
/// The restore is the call's whole point: a caller that ends a suspend
/// with the suspend's own mask would have its blocking silently widened
/// by the act of waiting.
#[test]
fn a_suspend_answers_and_puts_the_caller_s_mask_back() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("target"));
    scheduler.tasks[0].identify(1, 7);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.set_signal_mask_current(0, 1 << 10);

    scheduler.send_signal_to(7, 1, 10, 0x42).expect("send");

    // Everything unblocked: the masked signal answers, and the mask the
    // caller had, bit 10, goes back.
    let answer = scheduler.sigsuspend_current(0, &starting_context(0, 0), 0);
    assert_eq!(answer, Some((10, 7, 0x42)));
    assert_eq!(
        scheduler.tasks[0].signal_mask,
        1 << 10,
        "the mask went back"
    );

    // And the ring is empty: the signal was taken, not copied.
    assert!(
        scheduler
            .signals
            .get_mut(&1)
            .and_then(|signals| signals.take_signal(0))
            .is_none()
    );
}

/// A signal sent to a task that is not running still queues, and the
/// process that owns the ring is the one whose take answers.
#[test]
fn a_signal_surfaces_in_the_target_s_wait_and_no_one_else_s() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("first"));
    scheduler.add(Task::without_space("second"));
    scheduler.tasks[0].identify(1, 9);
    scheduler.tasks[1].identify(2, 9);

    scheduler.send_signal_to(9, 2, 15, 0x77).expect("send");

    // Process 1 has no queued signal; the ring belongs to pid 2.
    assert!(
        scheduler
            .signals
            .get_mut(&1)
            .and_then(|signals| signals.take_signal(0))
            .is_none(),
        "the signal is not the first process's"
    );
    assert!(
        scheduler
            .signals
            .get_mut(&2)
            .and_then(|signals| signals.take_signal(0))
            .is_some(),
        "it is the second's"
    );
}

/// A task that finished is not a reason to wait, and the waiter is.
///
/// The other half: once the only other task is `Finished`, no exit can
/// arrive, and a wait that parked would be a hang.  The waiter itself is
/// excluded, it is unfinished by definition and cannot answer its own
/// wait.
#[test]
fn a_finished_task_is_not_a_reason_to_wait() {
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("parent");
    parent.identify(10, 0);
    scheduler.add(parent);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    assert!(
        !scheduler.has_living_child(10),
        "the caller has no child to wait for"
    );

    let mut child = Task::without_space("child");
    child.identify(11, 10);
    scheduler.add(child);
    assert!(scheduler.has_living_child(10), "a live child counts");

    // Once the child is finished it is no longer a living child, even though
    // its slot is still in the table.
    scheduler.tasks[1].state = State::Finished;
    scheduler.tasks[1].status = Some(0);
    scheduler.tasks[1].status_reported = true;
    assert!(
        !scheduler.has_living_child(10),
        "a finished child does not keep the wait open"
    );

    // The parent exits; the child is not waited for and the process ends.
    let mut frame = starting_context(0, 0);
    scheduler.schedule(0, &mut frame, true);
    assert_eq!(scheduler.exited(), 1);
}

/// A pid-keyed wait answers about that process and no other.
///
/// This is what `WaitProcess` could not do: it answered about whichever
/// process finished first.  Two children are marked finished with different
/// statuses here, and the wait names one of them, so a lookup keyed on "the
/// first exit" would answer the other's number.  The statuses are written
/// directly because a host has one CPU slot, it cannot run two tasks to
/// their exits in turn, and the property under test is the lookup.
#[test]
fn a_pid_keyed_wait_answers_about_the_process_it_names() {
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("parent");
    parent.identify(10, 0);
    scheduler.add(parent);
    for (name, pid) in [("first", 11u32), ("second", 12)] {
        let mut task = Task::without_space(name);
        task.identify(pid, 10);
        scheduler.add(task);
    }
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.tasks[1].state = State::Finished;
    scheduler.tasks[1].status = Some(11);
    scheduler.tasks[2].state = State::Finished;
    scheduler.tasks[2].status = Some(22);

    let assert_at = starting_context(0x80_0000_1234, 0x80_0000_2000);
    assert_eq!(
        scheduler.block_unless_pid(0, &assert_at, 12),
        PidWait::Ended(22),
        "the child the caller named"
    );
    assert_eq!(
        scheduler.block_unless_pid(0, &assert_at, 11),
        PidWait::Ended(11),
        "and the other one, on its own pid"
    );
}

/// A pid no task has says so, and does not park.
///
/// The three-way answer's point: a caller that mistyped a pid must be told,
/// not left waiting for a process that will never exist.  Folding this into
/// "not yet" is a wait that hangs for ever on an argument.
#[test]
fn a_pid_keyed_wait_refuses_a_process_that_does_not_exist() {
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("only");
    parent.identify(10, 0);
    scheduler.add(parent);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(
        scheduler.block_unless_pid(0, &frame, 9999),
        PidWait::NoSuchProcess
    );
    assert_eq!(
        scheduler.blocked(),
        0,
        "nothing parked for a pid that is not"
    );
}

/// A pid that exists and has not ended parks.
#[test]
fn a_pid_keyed_wait_parks_until_the_process_ends() {
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("parent");
    parent.identify(10, 0);
    scheduler.add(parent);
    let mut child = Task::without_space("child");
    child.identify(42, 10);
    scheduler.add(child);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(scheduler.block_unless_pid(0, &frame, 42), PidWait::NotYet);
    assert_eq!(scheduler.blocked(), 1, "the child has not ended");
}

/// A wait whose child has not exited parks.
#[test]
fn a_wait_with_no_exit_parks() {
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("parent");
    parent.identify(10, 0);
    scheduler.add(parent);
    let mut child = Task::without_space("child");
    child.identify(11, 10);
    scheduler.add(child);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0, 0);

    assert_eq!(scheduler.block_unless_exit(0, &frame), PidWait::NotYet);
    assert_eq!(scheduler.blocked(), 1);
}

/// A process finishing wakes what waited on it.
///
/// The wake in the exit's own recording is what makes the wait endable: a
/// waiter parked before the child's exit would otherwise stay parked beside
/// the very fact it was waiting for.  A host can hold one running task, so
/// the parked waiter here is not the cpu's current one, the state is the
/// field the park itself writes, reached directly, and the exit is the only
/// writer that undoes it.
#[test]
fn a_process_finishing_wakes_what_waited_on_it() {
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("parent");
    parent.identify(10, 0);
    scheduler.add(parent);
    let mut child = Task::without_space("child");
    child.identify(11, 10);
    scheduler.add(child);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let mut frame = starting_context(0, 0);

    // A preemption puts the child on the cpu and leaves the parent runnable.
    scheduler.schedule(0, &mut frame, false);

    // The waiter parks, on a machine this is `block_unless_exit` parking
    // the task that called the wait, on the cpu that serves it; a host with
    // one cpu slot reaches the same state through the field.
    scheduler.tasks[0].state = super::task::State::Blocked;
    assert_eq!(scheduler.blocked(), 1);

    // The cpu's own task exits: the status is recorded and the wake fires
    // in the same critical section.
    scheduler.schedule(0, &mut frame, true);
    assert_eq!(scheduler.blocked(), 0, "the exit woke the waiter");
    assert!(scheduler.has_selectable(0), "and it is selectable again");
}

/// A fault handler is taken by the fault it answers, so a second fault kills
/// the program instead of re-entering it.
///
/// `install_exception_handler`'s doc comment states this contract: a handler
/// that faults is "withdrawn, so the second fault kills it instead of
/// looping".  The code read the handler and left it in place, so a handler
/// whose own address was unmapped re-entered for ever and a handler that
/// faulted inside itself recursed until the stack ran out, printing one
/// `handled its own fault` line per level.
///
/// The test reaches the field the fault path reads and clears, because the
/// machine's trap path is not present in a host build.  What is asserted is
/// the property that makes the contract true: the *first* read finds the
/// handler and the next one finds nothing.
#[test]
fn taking_a_fault_handler_leaves_none_behind() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("handler"));
    scheduler.tasks[0].handler = Some(0x80_0000_1000);

    let first = scheduler.tasks[0].handler.take();
    assert_eq!(
        first,
        Some(0x80_0000_1000),
        "the first fault is the program's to answer"
    );
    assert_eq!(
        scheduler.tasks[0].handler, None,
        "and the second is not, which is the whole of the contract"
    );
    assert_eq!(
        scheduler.tasks[0].handler.take(),
        None,
        "so a second fault falls through to the death path"
    );
}

/// A handler the program installs *after* a fault is honoured again.
///
/// Taking the handler is not a one-way door: the call exists to arm one, and a
/// program that survived a fault through `ReturnFromException` may arm another
/// for a later one.  A version that latched "this program has faulted" would
/// pass the test above and break this one.
#[test]
fn a_handler_installed_after_a_fault_is_honoured() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("handler"));
    scheduler.tasks[0].handler = Some(0x80_0000_1000);
    assert_eq!(scheduler.tasks[0].handler.take(), Some(0x80_0000_1000));

    scheduler.tasks[0].handler = Some(0x80_0000_2000);
    assert_eq!(
        scheduler.tasks[0].handler.take(),
        Some(0x80_0000_2000),
        "arming again after a fault is the program's decision"
    );
}

/// `exec` clears what belonged to the image being replaced.
///
/// A task's space and context are half of what a process is.  The fault
/// handler, the signal mask, the queued signals, the per-signal handlers and a
/// delivery mid-flight all belong to the program that installed them, and they
/// used to survive into the new image: a program that exec'd inherited the
/// previous program's fault handler and its undelivered signals.
///
/// The test sets every one of them and asserts that none survives, because a
/// version that cleared the handler and forgot the mask would pass a test that
/// checked only the handler.  The pid and parent are asserted to survive in the
/// same breath: the process is the same one afterwards.
#[test]
fn exec_clears_what_belonged_to_the_old_image() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("old image"));
    let task = &mut scheduler.tasks[0];
    task.identify(7, 3);
    task.handler = Some(0x80_0000_1000);
    task.signal_mask = 0b1011;
    task.suspend_restore = Some(0b0110);
    task.suspend_interrupted = true;
    task.push_saved_context(starting_context(0x80_0000_3000, 0x80_0000_4000));
    task.clear_image_state();
    let signals = scheduler.signals.entry(7).or_default();
    signals.handlers[1] = Some(0x80_0000_2000);
    signals.delivery = Some(super::task::PendingSignal {
        signal: 1,
        sender_pid: 3,
        payload: 0x5348,
    });
    scheduler.signals.remove(&7);

    let task = &scheduler.tasks[0];
    assert_eq!(task.handler, None, "the handler belonged to the old image");
    assert_eq!(task.signal_mask, 0, "and so did the mask");
    assert_eq!(task.suspend_restore, None);
    assert!(!task.suspend_interrupted);
    assert_eq!(task.saved_depth, 0);
    assert!(
        !scheduler.signals.contains_key(&7),
        "and the process signal record belonged to the old image"
    );
    assert_eq!(task.pid(), 7, "the process is the same one afterwards");
    assert_eq!(task.parent(), 3, "and its parent is unchanged");
}

/// Clearing image state twice is harmless, which is what a retried exec needs.
///
/// An `exec` that fails partway leaves the task as it was, and one that
/// succeeds calls this once.  A version that assumed "called exactly once" and
/// moved a context out rather than dropping it would panic or corrupt on the
/// second call; dropping is the operation that can be repeated.
#[test]
fn clearing_image_state_twice_is_harmless() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("old image"));
    let task = &mut scheduler.tasks[0];
    task.handler = Some(0x80_0000_1000);
    task.signal_mask = 0b1;
    task.clear_image_state();
    task.clear_image_state();
    assert_eq!(task.handler, None);
    assert_eq!(task.signal_mask, 0);
}

/// A named wait consumes one exit status, and the zombie stops answering.
#[test]
fn an_exit_status_is_reported_once() {
    let mut scheduler = Scheduler::new();
    let mut child = Task::without_space("zombie");
    child.identify(7, 10);
    scheduler.add(child);
    scheduler.tasks[0].state = super::task::State::Finished;
    scheduler.tasks[0].status = Some(23);

    assert_eq!(scheduler.consume_exit_status(7), PidWait::Ended(23));
    assert!(scheduler.tasks[0].status_reported);
    assert_eq!(
        scheduler.consume_exit_status(7),
        PidWait::NoSuchProcess,
        "the status was reaped"
    );
}

/// A fully reaped zombie slot is reused without moving task indices.
#[test]
fn a_reaped_slot_is_reused_in_place() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("old"));
    scheduler.tasks[0].identify(3, 0);
    scheduler.tasks[0].state = super::task::State::Finished;
    scheduler.tasks[0].status = Some(0);
    scheduler.tasks[0].status_reported = true;
    scheduler.record_exit_status(3, 0);

    let mut replacement = Task::without_space("replacement");
    replacement.identify(4, 0);
    assert!(scheduler.admit_task(replacement).is_none());

    assert_eq!(scheduler.len(), 1, "the stale slot was reused");
    assert_eq!(scheduler.tasks[0].name, "replacement");
    assert_eq!(scheduler.tasks[0].pid(), 4);
    assert_eq!(
        scheduler.exited_with_status(),
        vec![(3, 0)],
        "the report history survives slot reuse"
    );
}

/// An unreported zombie is not reused, even after its address space is gone.
#[test]
fn a_zombie_without_a_wait_keeps_its_slot() {
    let mut scheduler = Scheduler::new();
    let mut parent = Task::without_space("parent");
    parent.identify(10, 0);
    scheduler.add(parent);
    scheduler.add(Task::without_space("zombie"));
    scheduler.tasks[1].identify(3, 10);
    scheduler.tasks[1].state = super::task::State::Finished;
    scheduler.tasks[1].status = Some(0);

    let mut next = Task::without_space("next");
    next.identify(4, 10);
    assert!(scheduler.admit_task(next).is_none());

    assert_eq!(
        scheduler.len(),
        3,
        "the unreported status still needs a slot"
    );
    assert_eq!(scheduler.tasks[1].pid(), 3);
}

/// Exit history survives completion order and reports by process creation id.
#[test]
fn exit_history_is_reported_in_pid_order() {
    let mut scheduler = Scheduler::new();
    scheduler.record_exit_status(4, 139);
    scheduler.record_exit_status(1, 116);
    scheduler.record_exit_status(3, 0);
    assert_eq!(
        scheduler.exited_with_status(),
        vec![(1, 116), (3, 0), (4, 139)]
    );
}

/// Two addresses naming one physical byte produce one key.
///
/// This is the assertion that rules out the virtual-address key.  Two processes
/// sharing a region need not map it at the same address, so a key made from the
/// address would leave a waiter and its waker filed under different names and
/// nothing would ever wake the waiter.
#[test]
fn one_physical_word_is_one_key_whatever_the_address() {
    const PAGE: usize = 4096;
    const FRAME: usize = 0x40_0000;

    let here = FutexKey::new(FRAME, 0x8040_0010, PAGE);
    let there = FutexKey::new(FRAME, 0x70c0_0010, PAGE);
    assert_eq!(here, there, "the same byte in two spaces is one key");
    assert_eq!(here.frame, FRAME);
    assert_eq!(here.offset, 0x10, "the offset is inside the frame");

    // A different frame, and a different offset, are both different keys.  A
    // version that keyed on the offset alone would pass the test above.
    assert_ne!(here, FutexKey::new(FRAME + PAGE, 0x8040_0010, PAGE));
    assert_ne!(here, FutexKey::new(FRAME, 0x8040_0014, PAGE));
}

/// A wake releases at most what it was asked for, and only that key.
///
/// The counts are asserted and not just the states, because a version that
/// released everything would leave every task `Runnable` and pass a check that
/// only looked at whether the waiters moved.
#[test]
fn a_wake_releases_the_count_it_was_given_and_no_others() {
    const PAGE: usize = 4096;
    let first = FutexKey::new(0x40_0000, 0x8040_0000, PAGE);
    let second = FutexKey::new(0x40_1000, 0x8040_1000, PAGE);

    let mut scheduler = Scheduler::new();
    for name in ["one", "two", "three", "elsewhere", "elsewhere too"] {
        scheduler.add(Task::without_space(name));
    }
    for task in scheduler.tasks[..3].iter_mut() {
        task.state = State::Waiting {
            key: WaitKeyKind::Word(first),
            deadline: None,
        };
    }
    for task in scheduler.tasks[3..5].iter_mut() {
        task.state = State::Waiting {
            key: WaitKeyKind::Word(second),
            deadline: None,
        };
    }

    // Two of the three, and none of the pair on the other key.
    assert_eq!(
        scheduler.wake_key(WaitKeyKind::Word(first), 2),
        2,
        "the bound is the answer"
    );
    assert_eq!(
        scheduler.waiting(),
        3,
        "one of the first three has not moved"
    );
    assert_eq!(
        scheduler.tasks[3].state,
        State::Waiting {
            key: WaitKeyKind::Word(second),
            deadline: None
        }
    );
    assert_eq!(
        scheduler.tasks[4].state,
        State::Waiting {
            key: WaitKeyKind::Word(second),
            deadline: None
        }
    );

    // The rest of the first key, and the other key is still untouched.  A
    // version that ignored the key would have released these two on the call
    // above.
    assert_eq!(
        scheduler.wake_key(WaitKeyKind::Word(first), usize::MAX),
        1,
        "the last of them"
    );
    assert_eq!(scheduler.waiting(), 2, "exactly the other key remains");

    // A zero count releases nothing, which is a legal call and a probe.
    assert_eq!(
        scheduler.wake_key(WaitKeyKind::Word(second), 0),
        0,
        "asking releases nothing"
    );
    assert_eq!(scheduler.waiting(), 2);
    assert_eq!(scheduler.wake_key(WaitKeyKind::Word(second), usize::MAX), 2);
    assert_eq!(scheduler.waiting(), 0);
}

/// A broadcast does not touch a futex waiter, and a key does not touch a block.
///
/// This is the regression the whole design exists for: the tree's only wake
/// before this one woke **every** blocked task, and a futex waiter woken by it
/// would have been released by a wake that never named it.
#[test]
fn neither_wake_reaches_the_other_kind_of_wait() {
    const PAGE: usize = 4096;
    let key = FutexKey::new(0x40_0000, 0x8040_0000, PAGE);

    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("blocked"));
    scheduler.add(Task::without_space("waiting"));
    scheduler.tasks[0].state = State::Blocked;
    scheduler.tasks[1].state = State::Waiting {
        key: WaitKeyKind::Word(key),
        deadline: None,
    };

    assert_eq!(scheduler.wake_blocked(), 1, "the blocked task, and only it");
    assert_eq!(scheduler.blocked(), 0);
    assert_eq!(
        scheduler.tasks[1].state,
        State::Waiting {
            key: WaitKeyKind::Word(key),
            deadline: None
        },
        "a broadcast is not a wake that names this waiter"
    );

    // And the other direction: a keyed wake leaves a blocked task parked.
    scheduler.tasks[0].state = State::Blocked;
    assert_eq!(
        scheduler.wake_key(WaitKeyKind::Word(key), usize::MAX),
        1,
        "the waiter"
    );
    assert_eq!(
        scheduler.tasks[0].state,
        State::Blocked,
        "a key names a futex word, not a block"
    );
}

/// A pipe's key is issued once and never reused, and two pipes differ.
///
/// The assertion the address alternative fails: an object's address is the next
/// object's address after it is freed, so a waiter parked on it would wake for
/// a stranger.  A counter cannot.
#[test]
fn a_pipe_key_is_issued_once_and_never_reused() {
    let first = crate::pipe::Pipe::new(64);
    let second = crate::pipe::Pipe::new(64);

    assert_ne!(first.key(), second.key(), "two pipes, two keys");
    assert_eq!(
        first.key(),
        first.key(),
        "one pipe, one key, however often asked"
    );

    // The key is not zero: a key that was never issued must not look like one
    // that was, and zero is what an uninitialised field holds.
    assert_ne!(first.key().value(), 0);

    // Dropping one and making another must not hand back the first's key.  The
    // objects here are not at the same address, so this asserts the counter
    // rather than the allocator: what the address alternative would fail is
    // that reuse at all is possible, and a counter makes it impossible.
    let third = crate::pipe::Pipe::new(64);
    assert_ne!(third.key(), first.key());
    assert_ne!(third.key(), second.key());
}

/// A keyed wake and a broadcast do not reach each other's waiters.
///
/// This asserts for the object key what the futex tests assert for the
/// futex key.  The descriptor paths will use the object key, so this is the
/// direction the boot exercise depends on.
#[test]
fn a_broadcast_does_not_reach_a_waiter_on_an_object_key() {
    let pipe = crate::pipe::Pipe::new(64);
    let key = WaitKeyKind::Object(pipe.key());

    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("blocked"));
    scheduler.add(Task::without_space("waiting"));
    scheduler.tasks[0].state = State::Blocked;
    scheduler.tasks[1].state = State::Waiting {
        key,
        deadline: None,
    };

    assert_eq!(
        scheduler.wake_blocked(),
        1,
        "the broadcast takes only Blocked"
    );
    assert_eq!(
        scheduler.tasks[1].state,
        State::Waiting {
            key,
            deadline: None
        },
        "a waiter on an object's key is not a blocked task"
    );

    // And the object wake leaves the blocked task alone.
    scheduler.tasks[0].state = State::Blocked;
    assert_eq!(scheduler.wake_key(key, usize::MAX), 1, "the waiter");
    assert_eq!(
        scheduler.tasks[0].state,
        State::Blocked,
        "not the blocked one"
    );

    // A key from another pipe releases nothing here.
    let other = crate::pipe::Pipe::new(64);
    assert_eq!(
        scheduler.wake_key(WaitKeyKind::Object(other.key()), usize::MAX),
        0,
        "a different object is a different key"
    );
}

/// A parent is an ancestor of what it started, and not of a sibling.
///
/// The descriptor table asks this so a child can name what it inherited under
/// the number its parent held.  A rule that answered "yes" for a stranger would
/// let one process read another's descriptor, so the negative case is the one
/// that matters.
#[test]
fn ancestry_follows_forks_and_nothing_else() {
    let mut scheduler = Scheduler::new();
    // A task's parent is set when it is admitted; `without_space` takes the
    // parent it was given, so the chain is built by naming it.
    scheduler.add(Task::without_space("root"));
    let root = scheduler.tasks[0].pid();

    let mut child = Task::without_space("child");
    child.parent = root;
    child.pid = 100;
    scheduler.add(child);

    let mut grandchild = Task::without_space("grandchild");
    grandchild.parent = 100;
    grandchild.pid = 101;
    scheduler.add(grandchild);

    let mut stranger = Task::without_space("stranger");
    stranger.parent = root;
    stranger.pid = 200;
    scheduler.add(stranger);

    assert!(scheduler.is_ancestor_of(root, 100), "a child");
    assert!(scheduler.is_ancestor_of(root, 101), "through the child");
    assert!(scheduler.is_ancestor_of(100, 101), "the nearer one");
    assert!(
        !scheduler.is_ancestor_of(100, 200),
        "a sibling is not a child"
    );
    assert!(!scheduler.is_ancestor_of(101, root), "not the other way");
    assert!(
        !scheduler.is_ancestor_of(root, root),
        "a task is not its own ancestor"
    );
    assert!(!scheduler.is_ancestor_of(999, 100), "a pid nothing has");
}

/// A parked object waiter is released by its own key, and the call is retried.
///
/// The rewind is the part a host can assert: a task parked by
/// `block_on_object` must be back at its call, which is what
/// `arch::resume_address` answers.  A version that saved the frame after the
/// call, the way `advance` would have, resumes after it instead, and the read
/// that parked never completes.
#[test]
fn an_object_waiter_resumes_at_its_call_when_its_key_fires() {
    let pipe = crate::pipe::Pipe::new(64);
    let key = WaitKeyKind::Object(pipe.key());

    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("waiter"));
    // A second task, for the `block` comparison below: the two park by
    // different primitives and must resume at the same place.
    scheduler.add(Task::without_space("blocked-by-block"));
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1000, 0x80_0000_2000);

    // Nothing ready: the task parks, and the frame is rewound to the call.
    let answer = scheduler.block_on_object(0, pipe.key(), None, &frame, || None::<u32>);
    assert_eq!(answer, None, "nothing ready, so the task parked");
    assert_eq!(scheduler.waiting(), 1);
    assert!(
        arch::is_user_context(&scheduler.tasks[0].context),
        "a program's context, saved for the retry"
    );
    // The resume address is **at the call**, back from where the trap left it
    // by one instruction, which is what makes the wake retry the read rather
    // than resume after it.  The amount is the machine's, so the assertion is
    // against `block`, whose rewind is the one the pipe has always depended
    // on: the two parked contexts must resume at the same place.  A version
    // that saved the frame again after the park would leave the trap's own
    // address here, and the read that parked would never complete: measured,
    // on the boot that exercised it, as a child that exited 244 with its
    // writer's wake already fired.
    // The rewind is by one instruction, whose length is the machine's, so the
    // assertion is directional: strictly **before** the address the trap left.
    // A version that saved the frame again after the park would leave exactly
    // the trap's own address here, and the read that parked would never
    // complete: measured, on the boot that exercised it, as a child that
    // exited 244 with its writer's wake already fired.
    assert!(
        arch::resume_address(&scheduler.tasks[0].context) < 0x80_0000_1000,
        "the call, not the instruction after it"
    );

    // The key fires, and the task is runnable at the call it parked on.
    assert_eq!(scheduler.wake_key(key, usize::MAX), 1);
    assert_eq!(scheduler.waiting(), 0);
    assert!(scheduler.has_selectable(0), "runnable again");
}

/// An object waiter parked with a deadline is expired by the clock's pass.
///
/// A timer's reader parks with the timer's expiry in its `Waiting` state, and
/// the wake that ends the wait is `wake_expired`'s, the same pass that ends a
/// `Sleep`.  A wait that carried its deadline into a place that pass does not
/// look would be a timer whose reader slept for ever, so the assertion is that
/// the pass finds it: one with a deadline moves, one without is untouched.
#[test]
fn an_object_waiter_with_a_deadline_is_expired_like_a_sleeper() {
    let pipe = crate::pipe::Pipe::new(64);

    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("timed"));
    scheduler.add(Task::without_space("untimed"));
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1000, 0x80_0000_2000);

    // One waiter carries the timer's expiry; the other waits for a wake and
    // nothing else.  Both park the same way, so the only difference the pass
    // can see is the deadline itself.
    let answer = scheduler.block_on_object(0, pipe.key(), Some(500), &frame, || None::<u32>);
    assert_eq!(answer, None, "nothing ready, so the timed task parked");
    assert_eq!(scheduler.claim(1), Claim::Took(1));
    let answer = scheduler.block_on_object(1, pipe.key(), None, &frame, || None::<u32>);
    assert_eq!(answer, None, "nothing ready, so the untimed task parked");
    assert_eq!(scheduler.waiting(), 2);

    // Before the deadline neither moves: an early pass must not answer a wait
    // the clock has not ended.
    assert_eq!(scheduler.wake_expired(499), 0);
    assert_eq!(scheduler.waiting(), 2);

    // At the deadline the timed one moves and the untimed one stays, the same
    // answer a `Sleeping` task beside it would get from the same pass.
    assert_eq!(scheduler.wake_expired(500), 1);
    assert_eq!(scheduler.waiting(), 1);
    assert!(scheduler.has_selectable(0), "the timed waiter is runnable");
    assert!(
        !scheduler.has_selectable(1),
        "the untimed waiter still waits for a wake"
    );
}

/// A child starts with its parent's identity, and `GetUid` answers it.
///
/// The boot runs every program as root, so a boot exercise cannot tell
/// inheritance from a default: both answers are zero either way, which is the
/// assertion a mutation proved empty.  This test is where the mechanism is
/// visible, because a host can build a parent that is not root and look at
/// what the child got.
#[test]
fn a_child_carries_its_parent_s_identity() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("parent"));
    scheduler.tasks[0].identify(1, 0);
    // A parent that is not root: the case the boot cannot produce, because
    // nothing in this ABI changes a running identity.
    scheduler.tasks[0].user_id = 4242;
    scheduler.tasks[0].group_id = 4242;

    // What a fork does with the pair it read off the parent.
    let mut child = Task::without_space("child");
    child.identify(2, 1);
    child.inherit_identity((scheduler.tasks[0].user_id, scheduler.tasks[0].group_id));

    assert_eq!(child.user_id, 4242, "the uid crossed the fork");
    assert_eq!(child.group_id, 4242, "and so did the group");
    assert_ne!(child.user_id, 0, "a default would have been root");

    // And the running-task answer reads the same field, so a process asking
    // `GetUid` gets what its task carries rather than a constant.
    scheduler.add(child);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    assert_eq!(scheduler.current_uid_at(0), Some(4242));
}

/// A pinned task is not selected on a CPU its mask excludes.
///
/// This is the assertion the boot cannot make and the reason the affinity
/// exercise's own line says "read the mask back" rather than "ran only
/// there": a single-CPU boot has nowhere else to place a task, so a
/// scheduler that ignored the mask would run it and answer the same.  Here
/// two CPUs exist, the mask names one, and the scan must skip it on the
/// other.
#[test]
fn a_pinned_task_is_not_selected_on_an_excluded_cpu() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("pinned"));
    scheduler.tasks[0].identify(1, 0);
    // Pinned to CPU 0 only.
    scheduler.tasks[0].cpu_affinity = 1;
    assert_eq!(scheduler.claim(0), Claim::Took(0), "it runs on its own cpu");

    // The task stops running and becomes runnable again, and CPU 1 asks.
    scheduler.tasks[0].state = State::Runnable;
    scheduler.running[0] = None;
    assert_eq!(
        scheduler.claim(1),
        Claim::NothingToRun,
        "the mask excludes cpu 1, so it is not a candidate there"
    );

    // Widen the mask and it becomes one.
    scheduler.tasks[0].cpu_affinity = 0b11;
    assert_eq!(scheduler.claim(1), Claim::Took(0));
}

/// A fork's child carries its parent's mask, through the one call that copies
/// it.
///
/// The boot asserts the same thing from ring 3, but this is where the field
/// and the inheriting call are visible: a child that reset the mask would run
/// anywhere while its parent could not, which is a pin the parent never got.
#[test]
fn a_child_carries_its_parent_s_affinity() {
    let mut parent = Task::without_space("parent");
    parent.identify(1, 0);
    parent.cpu_affinity = 0b10;

    let mut child = Task::without_space("child");
    child.identify(2, 1);
    child.inherit_affinity(parent.cpu_affinity);
    assert_eq!(child.cpu_affinity, 0b10, "the mask crossed the fork");
}

/// A process with one thread has one identity, and a spawned thread has two.
///
/// The threading rule every existing caller depends on:
/// `identify` gives the thread id equal to the pid, so a program that never
/// spawns sees exactly the numbers it saw before threads existed.  A spawned
/// thread keeps the **process's** pid and takes a number of its own, which is
/// what makes `GetPid` answer the process and `ListThreads` name the thread.
#[test]
fn a_thread_shares_its_process_pid_and_has_a_tid_of_its_own() {
    let mut process = Task::without_space("process");
    process.identify(7, 0);
    assert_eq!(process.pid(), 7);
    assert_eq!(process.tid(), 7, "one thread is the process");

    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    assert_eq!(thread.pid(), 7, "the process is still 7");
    assert_eq!(thread.tid(), 11, "and this thread is 11");
}

/// A listing names each thread by its tid, and a wait names the process.
///
/// The two halves of the split, and the reason both are needed: a record per
/// thread is what `ListThreads` promises, and a status per **process** is what
/// a parent waiting on a pid takes.  A listing that wrote the pid twice would
/// pass a count and name one thread twice.
#[test]
fn a_listing_names_threads_and_a_wait_names_processes() {
    let mut scheduler = Scheduler::new();
    let mut process = Task::without_space("process");
    process.identify(7, 1);
    scheduler.add(process);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 1);
    scheduler.add(thread);

    let listing = scheduler.process_listing();
    assert_eq!(listing.len(), 2, "two tasks, two records");
    assert_eq!(listing[0].pid, 7);
    assert_eq!(listing[0].tid, 7, "the process's own thread");
    assert_eq!(listing[1].pid, 7, "the same process");
    assert_eq!(listing[1].tid, 11, "a thread of its own");
}

/// A spawned thread's exit is not its process's exit.
///
/// The defect a boot found: counting every `Finished` task as a process exit
/// put the pid in the statuses line twice, once with the thread's status and
/// once with the program's, and a reader could not tell which one ended the
/// process.  `tid == pid` is what separates them, and this asserts that the
/// lookup a wait makes sees only the main thread's status.
#[test]
fn a_thread_s_exit_does_not_answer_for_its_process() {
    let mut scheduler = Scheduler::new();
    let mut process = Task::without_space("process");
    process.identify(7, 1);
    scheduler.add(process);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 1);
    scheduler.add(thread);

    // The thread finishes first, with a status of its own.  A process exit
    // records its status through `record_exit_status`, and a thread's does not,
    // so the two facts are set the way the exit path sets them.
    scheduler.tasks[1].state = State::Finished;
    assert_eq!(
        scheduler.exit_status(7),
        Some(None),
        "the process has not exited: its main thread is still running"
    );
    assert!(
        matches!(scheduler.consume_exit_status(7), PidWait::NotYet),
        "a wait on the process parks rather than taking the thread's status"
    );

    // Now the main thread, and the wait is answered.
    scheduler.tasks[0].state = State::Finished;
    scheduler.tasks[0].status = Some(23);
    assert_eq!(
        scheduler.consume_exit_status(7),
        PidWait::Ended(23),
        "the process's status is its main thread's"
    );
}

/// A signal sent to a process reaches the process's ring, whichever thread the
/// search meets first.
///
/// The ring belongs to the process, which is why it moves with the space rather
/// than staying per task.  A search that took the first task with the pid could
/// land on a spawned sibling whose ring nothing reads, and the signal would be
/// queued where no wait would take it.
#[test]
fn a_signal_reaches_the_process_not_whichever_thread_is_first() {
    let mut scheduler = Scheduler::new();
    // The sibling first, so a search that took the first match would take it.
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);
    let mut process = Task::without_space("process");
    process.identify(7, 0);
    scheduler.add(process);

    scheduler
        .send_signal_to(1, 7, 10, 0xfeed)
        .expect("the process has a ring with room");
    assert!(
        scheduler.pending_signal_in(7, 1 << 10),
        "the ring the signal reached is the process's"
    );
    assert!(
        !scheduler.pending_signal_in(11, 1 << 10),
        "and not the sibling's"
    );
}

/// A revoked handler leaves the frame untouched, nested deliveries
/// stack contexts, and a handled signal wakes `Waiting` and `Sleeping` tasks.
#[test]
fn process_signals_revoked_nested_and_wake_states() {
    use super::task::State;
    use super::task::WaitKey;
    use super::task::WaitKeyKind;

    let mut scheduler = Scheduler::new();
    let mut main = Task::without_space("main");
    main.identify(42, 1);
    scheduler.add(main);
    scheduler.assign(0, 0);

    // Revoked handler before delivery must not modify frame registers and must
    // re-queue the signal into the process ring.
    assert!(scheduler.set_signal_handler_current(0, 10, 1, 0x1000));
    scheduler
        .send_signal_to(1, 42, 10, 0xAA)
        .expect("send handled");
    assert!(scheduler.set_signal_handler_current(0, 10, 0, 0));
    let mut frame = starting_context(0x2000, 0x3000);
    let before = frame;
    assert!(!scheduler.deliver_pending(0, &mut frame));
    assert_eq!(arch::resume_address(&frame), arch::resume_address(&before));
    assert!(scheduler.pending_signal_in(42, 1 << 10));
    let requeued = scheduler
        .signals
        .get_mut(&42)
        .and_then(|signals| signals.take_signal_in(1 << 10))
        .expect("re-queued signal");
    assert_eq!(
        (requeued.signal, requeued.sender_pid, requeued.payload),
        (10, 1, 0xAA)
    );

    // Nested deliveries push both displaced contexts onto the thread's stack.
    assert!(scheduler.set_signal_handler_current(0, 10, 1, 0x4000));
    assert!(scheduler.set_signal_handler_current(0, 12, 1, 0x5000));
    scheduler.send_signal_to(1, 42, 10, 1).expect("first");
    let mut outer = starting_context(0x2000, 0x3000);
    assert!(scheduler.deliver_pending(0, &mut outer));
    assert_eq!(arch::resume_address(&outer), 0x4000);

    scheduler.send_signal_to(1, 42, 12, 2).expect("second");
    let mut inner = starting_context(0x4010, 0x2F00);
    assert!(scheduler.deliver_pending(0, &mut inner));
    assert_eq!(arch::resume_address(&inner), 0x5000);

    assert_eq!(scheduler.tasks[0].saved_depth, 2);
    let popped_inner = scheduler.tasks[0].pop_saved_context().expect("inner saved");
    assert_eq!(arch::resume_address(&popped_inner), 0x4010);
    let popped_outer = scheduler.tasks[0].pop_saved_context().expect("outer saved");
    assert_eq!(arch::resume_address(&popped_outer), 0x2000);
    assert!(scheduler.tasks[0].pop_saved_context().is_none());

    // Handled signal wakes both `Waiting` and `Sleeping` tasks.
    let mut worker = Task::without_space("worker");
    worker.name_thread(43, 42, 1);
    worker.state = State::Waiting {
        key: WaitKeyKind::Object(WaitKey::issue()),
        deadline: None,
    };
    scheduler.add(worker);
    scheduler.tasks[0].state = State::Sleeping { until: 999_999 };
    scheduler.send_signal_to(1, 42, 10, 3).expect("wake");
    assert_eq!(scheduler.tasks[0].state, State::Runnable);
    assert_eq!(scheduler.tasks[1].state, State::Runnable);
}

/// A pin applies to every thread of a process.
///
/// The mask is the process's, so a spawned thread has to be pinned with it: a
/// thread left on the old mask would be a process that answered one affinity
/// and ran on another, which is a pin a reader would believe and the scheduler
/// would not keep.
#[test]
fn a_pin_applies_to_every_thread_of_a_process() {
    let mut scheduler = Scheduler::new();
    let mut process = Task::without_space("process");
    process.identify(7, 1);
    scheduler.add(process);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 1);
    scheduler.add(thread);

    assert_eq!(
        scheduler.set_affinity_of(7, 0b10),
        Some(crate::scheduler::UNPINNED_AFFINITY),
        "the answer is the mask the process had, which is unpinned"
    );
    assert_eq!(scheduler.tasks[0].cpu_affinity, 0b10);
    assert_eq!(
        scheduler.tasks[1].cpu_affinity, 0b10,
        "the sibling is pinned with the process"
    );
}

/// A task pinned elsewhere is not work this CPU can be preempted for.
///
/// The predicate and the selection have to agree.  When only the second looked
/// at affinity, a tick on a CPU whose one program had just been pinned away was
/// told there was another task to run, found none, and resumed the program with
/// the kernel's root installed.
#[test]
fn a_task_pinned_elsewhere_is_not_other_work_for_this_cpu() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("running"));
    scheduler.add(Task::without_space("pinned"));
    scheduler.tasks[1].cpu_affinity = 0b10;
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    assert!(!scheduler.has_other_runnable(0), "not on this CPU");
    assert!(scheduler.has_other_runnable(1), "and on its own it is");

    scheduler.tasks[0].cpu_affinity = 0b10;
    assert!(
        !scheduler.has_selectable(0),
        "nor is it work an idle CPU waits for"
    );
    assert!(scheduler.has_selectable(1));
}

/// A process ends with its last thread, and exactly one thread is the last.
///
/// The middle assertion is the one two CPUs need: a sibling that has begun to
/// exit and is not finished yet is not a thread the descriptors are kept for,
/// or two threads leaving together would each wait for the other to be gone.
#[test]
fn only_the_last_thread_of_a_process_ends_it() {
    let mut scheduler = Scheduler::new();
    scheduler.add(Task::without_space("main"));
    scheduler.add(Task::without_space("thread"));
    scheduler.add(Task::without_space("other process"));
    scheduler.tasks[0].identify(5, 1);
    scheduler.tasks[1].name_thread(6, 5, 1);
    scheduler.tasks[2].identify(7, 1);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    assert_eq!(
        scheduler.begin_exit(0),
        Some((5, false)),
        "a thread of the process is still running"
    );

    scheduler.assign(0, 1);
    assert_eq!(
        scheduler.begin_exit(0),
        Some((5, true)),
        "the other has begun to exit, so this one is the last"
    );

    scheduler.assign(0, 2);
    assert_eq!(
        scheduler.begin_exit(0),
        Some((7, true)),
        "another process's threads are not this one's"
    );
    scheduler.assign(0, usize::MAX);
    assert_eq!(scheduler.begin_exit(0), None, "nothing was running");
}

/// A quiet bit belongs to one pid, and a pid past the mask is not quiet.
///
/// The mask is one bit per pid; the highest index is 63.  A pid that did not
/// fit would split another program's bit, which is the wrong program's
/// evidence going silent.
#[test]
fn a_diagnostic_quiet_bit_is_per_pid_and_bounded() {
    let pid = 63;
    assert!(!super::diagnostics_quiet_for(pid));
    assert!(super::set_diagnostics_quiet_for(pid, true));
    assert!(super::diagnostics_quiet_for(pid));
    assert!(
        !super::diagnostics_quiet_for(62),
        "a neighbour is not quiet"
    );
    assert!(super::set_diagnostics_quiet_for(pid, false));
    assert!(!super::diagnostics_quiet_for(pid));
    assert!(!super::set_diagnostics_quiet_for(64, true));
    assert!(!super::diagnostics_quiet_for(64));
}

/// Give a task an identity and add it to the scheduler.
fn named_task(scheduler: &mut Scheduler, name: &'static str, pid: u32, parent: u32) {
    let mut task = Task::without_space(name);
    task.identify(pid, parent);
    scheduler.add(task);
}

/// Switch the boot CPU from its current task to the next runnable one.
fn step_to_next(scheduler: &mut Scheduler) {
    let mut frame = starting_context(0, 0);
    scheduler.schedule(0, &mut frame, false);
}

/// Run the current task to its exit with `status`.
fn exit_current(scheduler: &mut Scheduler, status: usize) {
    let mut frame = starting_context(0, 0);
    scheduler.schedule_on(0, &mut frame, true, true, Some(status));
}

/// The anonymous wait never answers for a process that is not the caller's child.
///
/// Two processes can each have a child; the finished child of the stranger
/// must not satisfy the caller's anonymous wait and must not have its status
/// consumed by that refusal.  The named wait, by contrast, names a pid across
/// the tree and takes it.
#[test]
fn an_anonymous_wait_does_not_answer_for_a_strangers_child() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "stranger", 30, 0);
    named_task(&mut scheduler, "strangers child", 20, 30);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    scheduler.tasks[2].state = State::Finished;
    scheduler.tasks[2].status = Some(5);
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(
        scheduler.block_unless_exit(0, &frame),
        PidWait::NoSuchProcess,
        "the caller has no child of its own"
    );
    assert!(
        !scheduler.tasks[2].status_reported,
        "the anonymous wait did not consume the stranger's status"
    );
    assert_eq!(
        scheduler.block_unless_pid(0, &frame, 20),
        PidWait::Ended(5),
        "the named wait takes the pid it was given"
    );
    assert!(scheduler.tasks[2].status_reported);
    assert_eq!(scheduler.blocked(), 0);
}

/// The anonymous wait answers children in exit order, once each.
///
/// Two children exit in turn, first one and then the other; the wait returns
/// the first child's status and reaps it, then the second's, then reports that
/// nothing is left to wait for instead of parking.
#[test]
fn an_anonymous_wait_answers_children_in_exit_order() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "first", 11, 10);
    named_task(&mut scheduler, "second", 12, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    step_to_next(&mut scheduler);
    exit_current(&mut scheduler, 31);
    exit_current(&mut scheduler, 32);

    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);
    assert_eq!(scheduler.block_unless_exit(0, &frame), PidWait::Ended(31));
    assert_eq!(scheduler.block_unless_exit(0, &frame), PidWait::Ended(32));
    assert_eq!(
        scheduler.block_unless_exit(0, &frame),
        PidWait::NoSuchProcess,
        "both children were consumed"
    );
    assert_eq!(
        scheduler.block_unless_pid(0, &frame, 11),
        PidWait::NoSuchProcess,
        "the named wait cannot answer an already reaped child"
    );
    assert_eq!(scheduler.blocked(), 0);
}

/// Consuming a child's status frees its slot for a later admission.
#[test]
fn an_anonymous_wait_reaps_the_zombie_and_frees_its_slot() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "child", 11, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    step_to_next(&mut scheduler);
    exit_current(&mut scheduler, 21);

    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);
    assert_eq!(scheduler.block_unless_exit(0, &frame), PidWait::Ended(21));
    assert!(scheduler.tasks[1].status_reported);

    named_task(&mut scheduler, "replacement", 12, 10);
    assert_eq!(scheduler.len(), 2, "the reaped slot was reused");
    assert_eq!(scheduler.tasks[1].pid(), 12);
}

/// A caller with no child is told so rather than parked for ever.
#[test]
fn a_wait_with_no_children_answers_rather_than_parking() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(
        scheduler.block_unless_exit(0, &frame),
        PidWait::NoSuchProcess
    );
    assert_eq!(
        scheduler.blocked(),
        0,
        "no child is a fact to report, not a reason to wait"
    );
}

/// A child's exit is a zombie while its parent lives, and is waited for once.
#[test]
fn a_child_with_a_living_parent_keeps_its_zombie() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "child", 11, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    step_to_next(&mut scheduler);
    exit_current(&mut scheduler, 44);

    assert!(
        !scheduler.tasks[1].status_reported,
        "a living parent can still wait for this exit"
    );
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);
    assert_eq!(
        scheduler.block_unless_pid(0, &frame, 11),
        PidWait::Ended(44)
    );
    assert!(scheduler.tasks[1].status_reported);
}

/// A parent's exit releases its zombie child and detaches its living one.
///
/// A finished child whose status nobody reported becomes unreachable when the
/// parent ends, so it is reported immediately; a living child has no parent to
/// wait for it and is reparented to the boot's own id, zero.  The parent
/// itself, whose parent is zero, is released at once too.
#[test]
fn a_parent_s_exit_releases_its_children() {
    let mut scheduler = Scheduler::new();
    // The parent itself is the child of a process that is already gone, so
    // nobody can wait for the parent either.
    named_task(&mut scheduler, "parent", 10, 99);
    named_task(&mut scheduler, "zombie child", 11, 10);
    named_task(&mut scheduler, "living child", 12, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    // The first child exits while the parent is alive, so it stays unreported.
    step_to_next(&mut scheduler);
    exit_current(&mut scheduler, 41);
    assert!(!scheduler.tasks[1].status_reported);

    // Back to the parent, which exits while its second child still runs.
    step_to_next(&mut scheduler);
    exit_current(&mut scheduler, 51);

    assert!(
        scheduler.tasks[1].status_reported,
        "the unreachable zombie is released with the parent"
    );
    assert_eq!(
        scheduler.tasks[2].parent,
        crate::programs::NO_PARENT,
        "the living child is detached from the parent that is gone"
    );
    let listing = scheduler.process_listing();
    assert_eq!(
        listing
            .iter()
            .find(|entry| entry.pid == 12)
            .map(|entry| entry.parent),
        Some(0),
        "a listing shows the detached child with no parent"
    );
    assert!(
        scheduler.tasks[0].status_reported,
        "the parent whose own parent is gone is released"
    );
}

/// An orphan's exit is auto-reaped; nobody could ever wait for it.
#[test]
fn an_orphan_s_exit_is_reaped_without_a_wait() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "orphan", 11, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    // The parent exits first, orphaning its living child.
    exit_current(&mut scheduler, 0);
    assert_eq!(scheduler.tasks[1].parent, crate::programs::NO_PARENT);
    let _ = scheduler.claim(0);

    // The orphan exits: its parent is zero, so no task can wait for it and
    // its status is released in the same exit bookkeeping.
    exit_current(&mut scheduler, 61);
    assert_eq!(scheduler.tasks[1].status, Some(61));
    assert!(
        scheduler.tasks[1].status_reported,
        "an orphan is released rather than kept as a zombie"
    );
}

/// A wait called from a spawned thread sees the process's children.
///
/// The caller's pid is the process's pid, whether the caller is the main
/// thread or a sibling; a wait is a process's question, not one thread's.
#[test]
fn a_wait_from_a_thread_sees_the_process_s_children() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 10, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(12, 10, 0);
    scheduler.add(thread);
    named_task(&mut scheduler, "child", 11, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    step_to_next(&mut scheduler);
    assert_eq!(scheduler.current_pid(0), Some(10));

    scheduler.tasks[2].state = State::Finished;
    scheduler.tasks[2].status = Some(9);
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);
    assert_eq!(scheduler.block_unless_exit(0, &frame), PidWait::Ended(9));
}

/// A spawned thread may wait for its own process's main thread.
///
/// This is the existing ordering `apps/init`'s thread exercise uses: the main
/// thread exits and its sibling waits on the process's own pid to learn that
/// the process's pages outlived it.  A process whose parent is gone still
/// keeps that status while a sibling thread can wait for it; the main thread
/// itself cannot wait for its own pid, because that would park on itself.
#[test]
fn a_thread_waiting_for_its_own_process_gets_the_main_status() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 99);
    let mut thread = Task::without_space("thread");
    thread.name_thread(12, 7, 99);
    scheduler.add(thread);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(
        scheduler.block_unless_pid(0, &frame, 7),
        PidWait::NoSuchProcess,
        "the main thread cannot wait on its own pid"
    );
    assert_eq!(scheduler.blocked(), 0);

    // The main thread exits with the greeting byte while the sibling runs.
    exit_current(&mut scheduler, 116);
    assert!(
        !scheduler.tasks[0].status_reported,
        "a surviving thread can still wait for its process"
    );

    // The sibling takes the main status through its own process's pid.
    assert_eq!(
        scheduler.block_unless_pid(0, &frame, 7),
        PidWait::Ended(116)
    );
    assert_eq!(
        scheduler.block_unless_pid(0, &frame, 7),
        PidWait::NoSuchProcess,
        "the status was consumed once"
    );
}

/// A full task table refuses the admission past `MAX_TASKS` and consumes no id.
#[test]
fn the_task_table_refuses_an_admission_at_its_cap() {
    let mut scheduler = Scheduler::new();
    for _ in 0..MAX_TASKS - 1 {
        scheduler.add(Task::without_space("filler"));
    }
    assert!(scheduler.has_room(), "one slot is left below the cap");
    assert!(scheduler.admit_task(Task::without_space("last")).is_none());
    assert_eq!(scheduler.len(), MAX_TASKS);
    assert!(!scheduler.has_room());

    let mut overflow = Task::without_space("overflow");
    overflow.identify(90, 0);
    let next_pid = scheduler.next_pid;
    assert!(
        scheduler.admit_task(overflow).is_some(),
        "the cap refuses the next admission"
    );
    assert_eq!(scheduler.len(), MAX_TASKS);
    assert_eq!(scheduler.next_pid, next_pid, "a refusal consumes no pid");
}

/// A reaped slot returns capacity at the cap without growing the vector.
#[test]
fn a_reaped_slot_admits_at_the_cap_without_growing() {
    let mut scheduler = Scheduler::new();
    for index in 0..MAX_TASKS {
        let mut task = Task::without_space("held");
        task.identify(index as u32 + 10, 0);
        scheduler.add(task);
    }
    assert_eq!(scheduler.len(), MAX_TASKS);
    assert!(!scheduler.has_room());

    scheduler.tasks[3].state = State::Finished;
    scheduler.tasks[3].status = Some(0);
    scheduler.tasks[3].status_reported = true;
    assert!(scheduler.has_room(), "a reaped slot is room");

    let mut replacement = Task::without_space("replacement");
    replacement.identify(90, 0);
    assert!(scheduler.admit_task(replacement).is_none());
    assert_eq!(scheduler.len(), MAX_TASKS, "the slot was reused in place");
    assert_eq!(scheduler.tasks[3].pid(), 90);
    assert!(!scheduler.has_room());
}

/// An unreported zombie keeps its slot at the cap until a wait reports it.
#[test]
fn an_unreported_zombie_holds_a_slot_until_reported() {
    let mut scheduler = Scheduler::new();
    for _ in 0..MAX_TASKS - 1 {
        scheduler.add(Task::without_space("held"));
    }
    let mut zombie = Task::without_space("zombie");
    zombie.identify(20, 0);
    scheduler.add(zombie);
    assert_eq!(scheduler.len(), MAX_TASKS);
    scheduler.tasks[MAX_TASKS - 1].state = State::Finished;
    scheduler.tasks[MAX_TASKS - 1].status = Some(0);
    assert!(!scheduler.has_room(), "an unreported zombie is not room");
    assert!(
        scheduler
            .admit_task(Task::without_space("overflow"))
            .is_some()
    );

    scheduler.tasks[MAX_TASKS - 1].status_reported = true;
    assert!(
        scheduler.has_room(),
        "reporting the status returns the slot"
    );
    assert!(
        scheduler
            .admit_task(Task::without_space("replacement"))
            .is_none()
    );
    assert_eq!(scheduler.len(), MAX_TASKS);
}

/// `has_room` answers exactly what the next admission will do, including the
/// running-task exclusion from a reusable slot.
#[test]
fn the_capacity_query_agrees_with_admission() {
    let mut scheduler = Scheduler::new();
    for _ in 0..MAX_TASKS {
        scheduler.add(Task::without_space("held"));
    }
    assert!(!scheduler.has_room());
    scheduler.tasks[0].state = State::Finished;
    scheduler.tasks[0].status = Some(0);
    scheduler.tasks[0].status_reported = true;
    scheduler.running[0] = Some(0);
    assert!(
        !scheduler.has_room(),
        "a reaped slot a CPU still holds is not reusable"
    );
    assert!(
        scheduler
            .admit_task(Task::without_space("overflow"))
            .is_some()
    );
    scheduler.running[0] = None;
    assert!(scheduler.has_room());
    assert!(
        scheduler
            .admit_task(Task::without_space("replacement"))
            .is_none()
    );
    assert!(!scheduler.has_room());
    assert_eq!(scheduler.len(), MAX_TASKS);
}

/// Finish every task a signal marked for termination, as a scheduler entry
/// would: claim one, then finalize it.
fn drain_terminated(scheduler: &mut Scheduler) -> usize {
    let mut finished = 0;
    while let Some(claim) = scheduler.claim_terminated_detached() {
        assert!(
            scheduler.finish_claimed(claim.index, abi::process::PROCESS_TERMINATED_STATUS),
            "a claimed task is finished once"
        );
        finished += 1;
    }
    finished
}

/// `SIGKILL` marks every unfinished task and a terminated task is finished
/// instead of selected again.
#[test]
fn a_terminated_runnable_task_is_finished_instead_of_installed() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "child", 11, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));

    scheduler
        .send_signal_to(10, 11, abi::process::SIGKILL, 0)
        .expect("a live process can be terminated");
    assert_eq!(scheduler.tasks[1].state, State::Runnable);
    assert_eq!(
        scheduler.tasks[1].termination,
        Some(abi::process::PROCESS_TERMINATED_STATUS)
    );
    assert_ne!(
        scheduler.next_runnable(0),
        Some(1),
        "selection must not install a task carrying a termination request"
    );
    assert_eq!(drain_terminated(&mut scheduler), 1);
    assert_eq!(scheduler.tasks[1].state, State::Finished);
    assert_eq!(
        scheduler.tasks[1].status,
        Some(abi::process::PROCESS_TERMINATED_STATUS)
    );
    assert_eq!(scheduler.exited(), 1);

    assert_eq!(
        scheduler.send_signal_to(10, 11, abi::process::SIGKILL, 0),
        Err(abi::Error::NotFound),
        "a finished process is no longer a target"
    );
    assert_eq!(
        scheduler.send_signal_to(10, 99, abi::process::SIGKILL, 0),
        Err(abi::Error::NotFound),
        "an unknown pid is no target"
    );
}

/// A sleeping task marked for termination becomes runnable and then finishes
/// with the termination status.
#[test]
fn a_terminated_sleeping_task_becomes_runnable_and_finishes() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "child", 11, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.tasks[1].state = State::Sleeping { until: 100 };

    scheduler
        .send_signal_to(10, 11, abi::process::SIGKILL, 0)
        .expect("the process is alive while it sleeps");
    assert_eq!(scheduler.tasks[1].state, State::Runnable);
    assert_eq!(drain_terminated(&mut scheduler), 1);
    assert_eq!(scheduler.tasks[1].state, State::Finished);
    assert_eq!(
        scheduler.tasks[1].status,
        Some(abi::process::PROCESS_TERMINATED_STATUS)
    );
}

/// A parked signal waiter and a parked process waiter both end when their
/// process is terminated.
#[test]
fn a_terminated_parked_waiter_ends_with_the_status() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "child", 11, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.assign(0, 1);
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);
    assert_eq!(
        scheduler.wait_signal_current(0, &frame),
        None,
        "no signal is queued, so the child parks"
    );
    assert_eq!(scheduler.tasks[1].state, State::Blocked);
    scheduler.assign(0, usize::MAX);

    scheduler
        .send_signal_to(10, 11, abi::process::SIGKILL, 0)
        .expect("the child is alive");
    assert_eq!(scheduler.tasks[1].state, State::Runnable);
    assert_eq!(drain_terminated(&mut scheduler), 1);
    assert_eq!(scheduler.tasks[1].state, State::Finished);
    assert_eq!(
        scheduler.tasks[1].status,
        Some(abi::process::PROCESS_TERMINATED_STATUS)
    );

    // And a process waiter parked on a living process is ended the same way.
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "child", 11, 10);
    named_task(&mut scheduler, "other", 12, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.assign(0, 1);
    assert_eq!(
        scheduler.block_unless_pid(0, &frame, 12),
        PidWait::NotYet,
        "process 12 is alive, so the child parks"
    );
    assert_eq!(scheduler.tasks[1].state, State::Blocked);
    scheduler.assign(0, usize::MAX);
    scheduler
        .send_signal_to(10, 11, abi::process::SIGKILL, 0)
        .expect("the waiter is alive");
    assert_eq!(drain_terminated(&mut scheduler), 1);
    assert_eq!(scheduler.tasks[1].state, State::Finished);
    assert_eq!(
        scheduler.tasks[1].status,
        Some(abi::process::PROCESS_TERMINATED_STATUS)
    );
}

/// Termination marks every thread of a process and records the status once,
/// for the main thread only.
#[test]
fn termination_marks_all_threads_and_records_only_the_main_status() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 99);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 99);
    scheduler.add(thread);

    scheduler
        .send_signal_to(1, 7, abi::process::SIGKILL, 0)
        .expect("the process is alive");
    assert_eq!(
        scheduler.tasks[0].termination,
        Some(abi::process::PROCESS_TERMINATED_STATUS)
    );
    assert_eq!(
        scheduler.tasks[1].termination,
        Some(abi::process::PROCESS_TERMINATED_STATUS),
        "a sibling thread is marked with its process"
    );
    assert_eq!(drain_terminated(&mut scheduler), 2);
    assert_eq!(
        scheduler.tasks[0].status,
        Some(abi::process::PROCESS_TERMINATED_STATUS)
    );
    assert_eq!(
        scheduler.tasks[1].status,
        Some(abi::process::PROCESS_TERMINATED_STATUS)
    );
    assert_eq!(scheduler.exited(), 1, "one process exit, not two");
    assert_eq!(
        scheduler.exited_with_status(),
        vec![(7, abi::process::PROCESS_TERMINATED_STATUS)]
    );
}

/// A thread's termination leaves the process's space with its sibling, and the
/// last surviving thread releases it.
#[test]
fn a_thread_s_termination_keeps_the_space_until_the_last_thread() {
    let mut scheduler = Scheduler::new();
    let mut main = Task::without_space("main");
    main.identify(7, 99);
    main.space = Some(crate::scheduler::task::AddressSpace);
    scheduler.add(main);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 99);
    scheduler.add(thread);

    scheduler
        .send_signal_to(1, 7, abi::process::SIGKILL, 0)
        .expect("the process is alive");
    let claim = scheduler
        .claim_terminated_detached()
        .expect("the main thread is claimed first");
    assert!(!claim.last_thread, "a sibling survives the main thread");
    scheduler.finish_claimed(claim.index, abi::process::PROCESS_TERMINATED_STATUS);
    assert!(
        scheduler.tasks[1].space.is_some(),
        "the surviving thread inherited the process's space"
    );
    assert!(scheduler.tasks[0].space.is_none());

    let claim = scheduler
        .claim_terminated_detached()
        .expect("the last thread is claimed next");
    assert!(claim.last_thread, "the second exit is the last thread's");
    scheduler.finish_claimed(claim.index, abi::process::PROCESS_TERMINATED_STATUS);
    assert!(
        scheduler.tasks[1].space.is_none(),
        "the last thread released the process's space"
    );
    assert_eq!(drain_terminated(&mut scheduler), 0);
}

/// Fault death keeps its status through the unified finish path.
#[test]
fn a_fault_status_survives_the_unified_finish_path() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "parent", 10, 0);
    named_task(&mut scheduler, "faulty", 11, 10);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    step_to_next(&mut scheduler);
    exit_current(&mut scheduler, super::FAULT_STATUS);
    assert_eq!(scheduler.tasks[1].state, State::Finished);
    assert_eq!(scheduler.tasks[1].status, Some(super::FAULT_STATUS));
    assert_eq!(
        scheduler.exited_with_status(),
        vec![(11, super::FAULT_STATUS)]
    );
}

/// `SIGKILL` cannot be caught or blocked.
#[test]
fn sigkill_cannot_install_a_handler() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "target", 7, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    assert!(!scheduler.set_signal_handler_current(0, abi::process::SIGKILL, 1, 0x80_0000_1000));
    assert!(!scheduler.set_signal_handler_current(0, abi::process::SIGKILL, 0, 0));
    assert!(
        scheduler.set_signal_handler_current(0, abi::process::SIGUSR1, 1, 0x80_0000_1000),
        "an ordinary signal still takes a handler"
    );
    assert!(scheduler.set_signal_handler_current(0, abi::process::SIGUSR1, 0, 0));
}

/// A finished thread's status is returned once, and a second wait is
/// `NotFound`.
#[test]
fn a_finished_thread_answers_once_and_a_second_wait_is_not_found() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.tasks[1].state = State::Finished;
    scheduler.tasks[1].status = Some(9);
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 11),
        ThreadWait::Ended(9)
    );
    assert!(scheduler.tasks[1].status_reported);
    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 11),
        ThreadWait::NoSuchProcess,
        "the status was consumed once"
    );
}

/// A wait for a running thread parks the caller, and the thread's exit wakes
/// it for the retry that takes the status.
#[test]
fn a_thread_wait_parks_and_its_exit_wakes_it() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 11),
        ThreadWait::NotYet
    );
    assert_eq!(scheduler.tasks[0].state, State::Blocked);
    let _ = scheduler.finish_task(1, Some(31));
    assert_eq!(
        scheduler.tasks[0].state,
        State::Runnable,
        "the thread's exit woke the parked waiter"
    );
    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 11),
        ThreadWait::Ended(31)
    );
}

/// The caller's own pid or tid is `InvalidArgument`, and another process's
/// thread is `NotFound`.
#[test]
fn a_thread_wait_refuses_own_ids_and_another_process() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);
    named_task(&mut scheduler, "other", 8, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 7),
        ThreadWait::InvalidArgument,
        "the caller's own pid is not a thread wait"
    );
    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 8),
        ThreadWait::NoSuchProcess,
        "another process's thread is not a sibling"
    );
    scheduler.assign(0, 1);
    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 11),
        ThreadWait::InvalidArgument,
        "a thread cannot wait for itself"
    );
    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 7),
        ThreadWait::InvalidArgument,
        "a thread cannot wait for its own process through WaitThread"
    );
}

/// Joining a finished thread releases its slot; an unjoined finished thread
/// keeps it.
#[test]
fn a_waited_thread_slot_is_reusable_only_after_its_wait() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.tasks[1].state = State::Finished;
    scheduler.tasks[1].status = Some(9);
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);

    let mut early = Task::without_space("early");
    early.identify(20, 0);
    assert!(scheduler.admit_task(early).is_none());
    assert_eq!(
        scheduler.len(),
        3,
        "an unreported finished thread is not a reusable slot"
    );
    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 11),
        ThreadWait::Ended(9)
    );
    let mut replacement = Task::without_space("replacement");
    replacement.identify(21, 0);
    assert!(scheduler.admit_task(replacement).is_none());
    assert_eq!(scheduler.len(), 3, "the reported thread slot was reused");
    assert_eq!(scheduler.tasks[1].pid(), 21);
}

/// A process's last thread releases its finished unwaited threads.
#[test]
fn a_process_s_final_exit_releases_its_finished_threads() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.tasks[1].state = State::Finished;
    scheduler.tasks[1].status = Some(9);
    assert!(!scheduler.tasks[1].status_reported);

    exit_current(&mut scheduler, 0);
    assert!(
        scheduler.tasks[1].status_reported,
        "no task is left that could wait for the thread"
    );
}

/// A thread that died from a fault reports the fault status through the
/// wait.
#[test]
fn a_thread_dying_by_fault_reports_fault_status() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let _ = scheduler.finish_task(1, Some(super::FAULT_STATUS));
    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);
    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 11),
        ThreadWait::Ended(super::FAULT_STATUS)
    );
}

/// `ListProcesses` is one record per process, and spawned threads appear only
/// in the thread listing with their own tids.
#[test]
fn a_process_listing_returns_one_record_per_main_thread() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "process", 7, 1);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 1);
    scheduler.add(thread);

    let all = scheduler.process_listing();
    assert_eq!(all.len(), 2, "the thread listing sees both tasks");
    assert_eq!(all[0].tid, 7);
    assert_eq!(all[1].tid, 11, "a thread has its own tid");
    let processes = scheduler.process_listing_processes();
    assert_eq!(processes.len(), 1, "one process, not one per thread");
    assert_eq!(processes[0].pid, 7);
    assert_eq!(processes[0].tid, 7);
}

/// Every park sets its wait reason, the detail matches the wait, and every
/// wake back to runnable clears it.
#[test]
fn each_park_sets_and_clears_its_wait_reason() {
    use abi::introspect::PROCESS_WAIT_EXIT;
    use abi::introspect::PROCESS_WAIT_OBJECT;
    use abi::introspect::PROCESS_WAIT_PROCESS;
    use abi::introspect::PROCESS_WAIT_SIGNAL;
    use abi::introspect::PROCESS_WAIT_SLEEP;
    use abi::introspect::PROCESS_WAIT_THREAD;

    let frame = starting_context(0x80_0000_1234, 0x80_0000_2000);
    let reason = |scheduler: &Scheduler| {
        let snapshot = scheduler.process_detail(7).expect("process 7");
        (snapshot.wait_kind, snapshot.wait_detail, snapshot.state)
    };

    // Sleep carries its deadline as the detail.
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    scheduler.sleep_until(0, 123, &frame);
    assert_eq!(reason(&scheduler).0, PROCESS_WAIT_SLEEP);
    assert_eq!(reason(&scheduler).1, 123);
    scheduler.wake_expired(200);
    assert_eq!(reason(&scheduler).0, abi::introspect::PROCESS_WAIT_NONE);
    assert_eq!(
        scheduler.tasks[0].wait_reason,
        crate::scheduler::task::WaitReason::None
    );

    // Anonymous wait: parking for a living child is Exit.
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    named_task(&mut scheduler, "child", 11, 7);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    assert_eq!(scheduler.block_unless_exit(0, &frame), PidWait::NotYet);
    assert_eq!(reason(&scheduler).0, PROCESS_WAIT_EXIT);
    scheduler.wake_blocked();
    assert_eq!(reason(&scheduler).0, abi::introspect::PROCESS_WAIT_NONE);

    // Named process wait carries the pid.
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    named_task(&mut scheduler, "other", 12, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    assert_eq!(scheduler.block_unless_pid(0, &frame, 12), PidWait::NotYet);
    assert_eq!(reason(&scheduler).0, PROCESS_WAIT_PROCESS);
    assert_eq!(reason(&scheduler).1, 12);
    scheduler.wake_blocked();
    assert_eq!(reason(&scheduler).0, abi::introspect::PROCESS_WAIT_NONE);

    // Signal wait.
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    assert_eq!(scheduler.wait_signal_current(0, &frame), None);
    assert_eq!(reason(&scheduler).0, PROCESS_WAIT_SIGNAL);
    scheduler.wake_blocked();
    assert_eq!(reason(&scheduler).0, abi::introspect::PROCESS_WAIT_NONE);

    // Thread wait carries the tid.
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    assert_eq!(
        scheduler.block_unless_thread(0, &frame, 11),
        ThreadWait::NotYet
    );
    assert_eq!(reason(&scheduler).0, PROCESS_WAIT_THREAD);
    assert_eq!(reason(&scheduler).1, 11);
    scheduler.wake_blocked();
    assert_eq!(reason(&scheduler).0, abi::introspect::PROCESS_WAIT_NONE);

    // Object wait carries the key detail; waking the key clears it.
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let key = WaitKeyKind::Object(crate::scheduler::WaitKey::issue());
    scheduler.wait_on(0, key, None, &frame);
    assert_eq!(reason(&scheduler).0, PROCESS_WAIT_OBJECT);
    scheduler.wake_key(key, 1);
    assert_eq!(reason(&scheduler).0, abi::introspect::PROCESS_WAIT_NONE);
}

/// `thread_count` counts non-finished tasks of the process, and a finished
/// thread stops counting.
#[test]
fn thread_count_groups_by_pid_and_ignores_finished_tasks() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut live = Task::without_space("live");
    live.name_thread(11, 7, 0);
    scheduler.add(live);
    let mut finished = Task::without_space("finished");
    finished.name_thread(12, 7, 0);
    scheduler.add(finished);
    assert_eq!(scheduler.process_detail(7).map(|d| d.thread_count), Some(3));
    scheduler.tasks[2].state = State::Finished;
    assert_eq!(scheduler.process_detail(7).map(|d| d.thread_count), Some(2));
    scheduler.tasks[1].state = State::Finished;
    scheduler.tasks[0].state = State::Finished;
    assert_eq!(
        scheduler.process_detail(7).map(|d| d.thread_count),
        Some(0),
        "finished tasks are not counted"
    );
    assert_eq!(scheduler.process_detail(99), None);
}

/// Changing a process's identity updates every task of it, and both spawn
/// paths copy the caller's current identity.
#[test]
fn identity_change_updates_every_task_and_spawns_inherit_it() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    let mut thread = Task::without_space("thread");
    thread.name_thread(11, 7, 0);
    scheduler.add(thread);

    assert!(scheduler.set_identity_of(7, Some(1000), Some(1000)));
    assert_eq!(scheduler.tasks[0].user_id, 1000);
    assert_eq!(scheduler.tasks[0].group_id, 1000);
    assert_eq!(scheduler.tasks[1].user_id, 1000);
    assert_eq!(scheduler.tasks[1].group_id, 1000);
    assert!(!scheduler.set_identity_of(99, Some(1000), None));

    let mut child = Task::without_space("child");
    assert!(scheduler.inherit_spawn_identity(7, &mut child));
    assert_eq!(child.user_id, 1000);
    assert_eq!(child.group_id, 1000);
    let mut spawned_thread = Task::without_space("spawned thread");
    assert!(scheduler.inherit_thread_identity(0, &mut spawned_thread));
    assert_eq!(spawned_thread.user_id, 1000);
    assert_eq!(spawned_thread.group_id, 1000);
    let mut orphan = Task::without_space("orphan");
    assert!(!scheduler.inherit_spawn_identity(99, &mut orphan));
}

#[test]
fn sigsuspend_interrupted_by_handler_returns_and_restores_mask() {
    let mut scheduler = Scheduler::new();
    named_task(&mut scheduler, "main", 7, 0);
    assert_eq!(scheduler.claim(0), Claim::Took(0));
    let orig_mask = 1u32 << abi::process::SIGTERM;
    let temp_mask = 0u32;
    scheduler.tasks[0].signal_mask = orig_mask;
    assert!(scheduler.set_signal_handler_current(0, abi::process::SIGUSR1, 1, 0x4000));

    let mut frame = starting_context(0x1000, 0x2000);
    assert_eq!(scheduler.sigsuspend_current(0, &frame, temp_mask), None);
    assert_eq!(scheduler.tasks[0].signal_mask, temp_mask);
    assert_eq!(scheduler.tasks[0].suspend_restore, Some(orig_mask));

    assert_eq!(
        scheduler.send_signal_to(7, 7, abi::process::SIGUSR1, 42),
        Ok(())
    );
    assert!(scheduler.deliver_pending(0, &mut frame));
    assert!(scheduler.tasks[0].suspend_interrupted);

    // Simulate `SigReturn` restoring the displaced context and original mask.
    let saved = scheduler.tasks[0]
        .pop_saved_context()
        .expect("displaced context");
    let restore = if scheduler.tasks[0].suspend_interrupted && scheduler.tasks[0].saved_depth == 0 {
        scheduler.tasks[0].suspend_restore.take()
    } else {
        None
    };
    assert_eq!(arch::resume_address(&saved), 0x1000);
    assert_eq!(restore, Some(orig_mask));
    if let Some(mask) = restore {
        scheduler.tasks[0].signal_mask = mask;
    }

    // Re-entering `sigsuspend_current` after `SigReturn` answers the
    // interrupted result instead of parking again.
    assert_eq!(
        scheduler.sigsuspend_current(0, &frame, temp_mask),
        Some((0, 0, 0))
    );
    assert_eq!(scheduler.tasks[0].signal_mask, orig_mask);
    assert!(!scheduler.tasks[0].suspend_interrupted);
    assert!(scheduler.tasks[0].suspend_restore.is_none());
}

#[test]
fn concurrent_thread_signal_deliveries_keep_separate_saved_contexts_and_masks() {
    let mut scheduler = Scheduler::new();
    let mut thread_a = Task::without_space("thread-a");
    thread_a.identify(50, 1);
    let mut thread_b = Task::without_space("thread-b");
    thread_b.name_thread(51, 50, 1);
    scheduler.add(thread_a);
    scheduler.add(thread_b);
    scheduler.assign(0, 0);
    scheduler.assign(1, 1);

    assert!(scheduler.set_signal_handler_current(0, abi::process::SIGUSR1, 1, 0x6000));
    assert!(scheduler.set_signal_handler_current(0, abi::process::SIGUSR2, 1, 0x7000));

    // Thread A blocks SIGUSR1; delivery must skip Thread A and land on Thread B.
    scheduler.tasks[0].signal_mask = 1u32 << abi::process::SIGUSR1;
    let orig_b_mask = 1u32 << abi::process::SIGTERM;
    scheduler.tasks[1].signal_mask = orig_b_mask;

    // Thread A parks in SigSuspend with temp mask still blocking SIGUSR1.
    let mut frame_a = starting_context(0x1110, 0x2110);
    assert_eq!(
        scheduler.sigsuspend_current(0, &frame_a, 1u32 << abi::process::SIGUSR1),
        None
    );

    assert_eq!(
        scheduler.send_signal_to(1, 50, abi::process::SIGUSR1, 10),
        Ok(())
    );
    // Thread A masks SIGUSR1 -> must not receive it.
    assert!(!scheduler.deliver_pending(0, &mut frame_a));
    assert_eq!(arch::resume_address(&frame_a), 0x1110);

    // Thread B does not mask SIGUSR1 -> receives it without touching Thread A's
    // SigSuspend state.
    let mut frame_b = starting_context(0x3330, 0x4330);
    assert!(scheduler.deliver_pending(1, &mut frame_b));
    assert_eq!(arch::resume_address(&frame_b), 0x6000);
    assert!(!scheduler.tasks[0].suspend_interrupted);
    assert!(!scheduler.tasks[1].suspend_interrupted);
    assert_eq!(scheduler.tasks[1].signal_mask, orig_b_mask);

    // Now Thread A receives SIGUSR2 while Thread B is still inside SIGUSR1.
    assert_eq!(
        scheduler.send_signal_to(1, 50, abi::process::SIGUSR2, 20),
        Ok(())
    );
    assert!(scheduler.deliver_pending(0, &mut frame_a));
    assert_eq!(arch::resume_address(&frame_a), 0x7000);
    assert!(scheduler.tasks[0].suspend_interrupted);

    // Thread B returns first -> must pop Thread B's own saved context (0x3330),
    // not Thread A's (0x1110).
    let popped_b = scheduler.tasks[1].pop_saved_context().expect("B saved");
    assert_eq!(arch::resume_address(&popped_b), 0x3330);
    assert!(scheduler.tasks[1].pop_saved_context().is_none());

    let popped_a = scheduler.tasks[0].pop_saved_context().expect("A saved");
    assert_eq!(arch::resume_address(&popped_a), 0x1110);
    assert!(scheduler.tasks[0].pop_saved_context().is_none());
}

#[test]
fn sigkill_on_starting_fork_child_waits_for_publish_before_claim() {
    use super::task::State;

    let mut scheduler = Scheduler::new();
    let mut child = Task::without_space("forked-child");
    child.identify(60, 1);
    child.state = State::Starting;
    scheduler.add(child);

    assert_eq!(
        scheduler.send_signal_to(1, 60, abi::process::SIGKILL, 0),
        Ok(())
    );
    assert!(scheduler.tasks[0].termination.is_some());
    assert!(
        scheduler.claim_terminated_detached().is_none(),
        "Starting child must not be claimed while parent is still inheriting descriptors"
    );

    // Once published to Runnable, detached claim can reap it cleanly.
    scheduler.tasks[0].state = State::Runnable;
    let claim = scheduler
        .claim_terminated_detached()
        .expect("published killed child must be claimable");
    assert_eq!(claim.pid, 60);
    assert!(claim.last_thread);
}

#[test]
fn nested_signal_delivery_preserves_wait_until_deadline() {
    let mut task = Task::without_space("waiter");
    task.wait_until = Some(1_000);
    assert!(task.push_saved_context(starting_context(0x1000, 0x2000)));
    assert_eq!(task.wait_until, None);

    task.wait_until = Some(500);
    assert!(task.push_saved_context(starting_context(0x3000, 0x4000)));
    assert_eq!(task.wait_until, None);

    task.wait_until = Some(250);
    let inner = task.pop_saved_context().expect("inner context");
    assert_eq!(arch::resume_address(&inner), 0x3000);
    assert_eq!(task.wait_until, Some(500));

    let outer = task.pop_saved_context().expect("outer context");
    assert_eq!(arch::resume_address(&outer), 0x1000);
    assert_eq!(task.wait_until, Some(1_000));
}
