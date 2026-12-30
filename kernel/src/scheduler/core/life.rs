//! kernel/src/scheduler/core/life.rs
//!
//! The three events in a task's life that are not a switch: it is forked, it
//! becomes another program, and its pages are released.
//!
//! A fork shares the running task's pages with a child, so the child resumes
//! at the instruction after the parent's `fork` with the parent's registers
//! and a read-only view of the parent's pages.  An exec replaces the task's
//! image with another program's and starts it from that image's first
//! instruction, keeping the task, its pid and its window.  The release is the
//! other end: pages go back at the switch that leaves the old root, with a
//! boot-end sweep remaining only as the fallback for a failed root install.

use super::Scheduler;
#[cfg(target_os = "none")]
use crate::scheduler::task::State;
#[cfg(target_os = "none")]
use crate::scheduler::task::Task;
#[cfg(target_os = "none")]
use arch::Context;

impl Scheduler {
    /// Fork the running task.
    ///
    /// Bare metal only: a host has no address space to copy, and a fork that
    /// answered a pid it could not give a space to would be a promise the
    /// machine cannot keep.
    ///
    /// The child is added to the end of the run queue, so a parent that forks
    /// gets its own answer before the child runs: a child that ran first would
    /// return zero before the parent had learned its pid, and a program that
    /// printed the two would show them in the wrong order.
    ///
    /// The frame is handed in rather than read from the task: the context a
    /// task holds is the one its last switch saved, from before
    /// the call that is running now.  A child resuming there would re-execute
    /// its parent's whole path from the last switch, including the `fork` that
    /// created it, and the boot showed exactly that: one fork became seven,
    /// each child forking in turn.
    ///
    /// The frame the trap path holds is the one that names the instruction
    /// **after** the call.  So that is what a child inherits, and the live
    /// frame is also where the parent's answer is written.
    #[cfg(target_os = "none")]
    pub fn fork_current(
        &mut self,
        cpu: usize,
        frame: &Context,
    ) -> Result<(usize, u32), abi::Error> {
        let parent = self
            .running
            .get(cpu)
            .copied()
            .flatten()
            .ok_or(abi::Error::InvalidArgument)?;
        let parent_pid = self
            .tasks
            .get(parent)
            .ok_or(abi::Error::InvalidArgument)?
            .pid();
        // A full table refuses before the parent's pages are copied and before
        // a pid is taken, so the refusal leaves no space, task or id behind.
        if !self.has_room() {
            return Err(abi::Error::OutOfMemory);
        }
        let parent_context = *frame;

        // A fork of a threaded process demotes a space other CPUs are still
        // translating through, and a local TLB flush cannot retract the
        // writable entries they hold.  Refuse with `InvalidArgument` until a
        // stop-the-world fork exists.
        if self.tasks.iter().any(|task| {
            task.pid == parent_pid
                && task.tid != parent_pid
                && task.state != State::Finished
                && !task.exiting
        }) {
            return Err(abi::Error::InvalidArgument);
        }
        let holder = self
            .space_holder(parent_pid)
            .ok_or(abi::Error::OutOfMemory)?;
        let parent_space = self
            .tasks
            .get(holder)
            .and_then(|task| task.space.as_ref())
            .ok_or(abi::Error::OutOfMemory)?;

        // The pages this fork is about, read back out of the **parent's** table
        // before it is demoted.
        //
        // W^X is a property of the pages a program gets, and the fork is the
        // one path that reads a whole space out and builds another from it.
        // What made the defect possible was upstream of the fork: every page a
        // program had was mapped through a wrapper that hardcoded the execute
        // bit, so a stack or a data segment was writable **and** executable
        // before any fork happened, and the child inherited the pair.
        //
        // So the count is taken here, on the parent, and the rule requires it
        // to be zero.  Counting the child instead would count pages the fork
        // has just demoted read-only, which is zero by construction and proves
        // nothing: that was the first version of this line, and a probe that
        // restored the hardcoded execute bit still read zero.
        #[cfg(target_os = "none")]
        {
            let writable_executable = crate::address_space::writable_executable_pages(parent_space);
            arch::serial::write_str("protofire: the parent has ");
            arch::serial::write_u32(writable_executable as u32);
            arch::serial::write_str(" writable-executable page(s)\n");
        }

        // SAFETY: the parent's space is live and this boot is the only writer.
        let child_space = unsafe { crate::address_space::fork_from(parent_space) }
            .ok_or(abi::Error::OutOfMemory)?;

        let pid = self.next_pid;
        self.next_pid += 1;

        // The parent's identity, taken before the child exists so a lookup
        // that failed cannot leave the child root by accident.
        let parent_identity = self
            .tasks
            .iter()
            .find(|task| task.pid() == parent_pid)
            .map(|task| (task.user_id, task.group_id, task.cpu_affinity))
            .unwrap_or((
                security::token::ROOT_USER_ID,
                security::token::ROOT_GROUP_ID,
                crate::scheduler::UNPINNED_AFFINITY,
            ));

        let mut child = Task::new("child", 0, 0, child_space);
        child.identify(pid, parent_pid);
        // A forked child runs the image its parent runs, so its path is the
        // parent's: the one it was built from is the one the program will
        // ask about.
        if let Some(parent) = self.tasks.iter().find(|task| task.pid() == parent_pid) {
            child.image_path = parent.image_path;
            child.image_path_len = parent.image_path_len;
        }
        // And what the calling thread set for itself: where a relative path
        // resolves, the name it goes by, and the arguments it was started
        // with.  The thread's own and not the process's first task's, because
        // the program that asks next is the one that was running.
        let template = self.tasks.get(parent).ok_or(abi::Error::OutOfMemory)?;
        child.current_dir = template.current_dir;
        child.current_dir_len = template.current_dir_len;
        child.process_name = template.process_name;
        child.process_name_len = template.process_name_len;
        child.arguments = template.arguments;
        child.arguments_len = template.arguments_len;
        // The child runs as its parent runs, including an identity the parent
        // lowered before the fork; resetting it to root would give the child a
        // different `GetUid` from the process that made it.
        child.inherit_identity((parent_identity.0, parent_identity.1));
        child.inherit_affinity(parent_identity.2);
        // The context, not a fresh one: the child resumes at the instruction
        // after its parent's `fork`, on the stack page the two now share.
        // Held until the wrapper has copied the parent's descriptors outside
        // this lock; `publish_forked` is what makes it selectable.
        child.state = State::Starting;
        *child.context_mut() = parent_context;
        // And the child's answer is zero, written into its own copy of the
        // frame.  The parent's register is untouched, so the same instruction
        // returns the pid in one process and zero in the other, which is the
        // whole of what `fork` answers.
        arch::set_return_value(child.context_mut(), 0);
        if let Some(mut rejected) = self.admit_task(child) {
            self.next_pid = pid;
            if let Some(space) = rejected.space.take() {
                // SAFETY: the child was never admitted or installed, and its
                // space was built for it alone.
                unsafe { space.release() };
            }
            return Err(abi::Error::OutOfMemory);
        }

        // **The child starts with its parent's descriptors**, copied and owned
        // by the child.  A `fork` that handed the child nothing would make
        // every inherited descriptor a number the child could not use, and
        // because the table refuses another process's slot, the child's first
        // read of a pipe its parent opened would answer `InvalidArgument`
        // rather than data.  The copy raises each pipe end's count, so
        // end-of-file waits for **both** processes to close theirs.
        //
        // The descriptors are copied by the **caller**, outside this lock.
        // `inherit` takes the registry's lock, and a handler running under the
        // registry's lock takes this one, so doing it here would be the same
        // two locks in opposite orders on two CPUs.  The pid travels back with
        // the parent so the caller has both numbers it needs.
        Ok((pid as usize, parent_pid))
    }

    /// Make a forked child selectable once its inherited table is in place.
    #[cfg(target_os = "none")]
    pub(crate) fn publish_forked(&mut self, pid: u32) -> bool {
        let Some(task) = self
            .tasks
            .iter_mut()
            .find(|task| task.pid == pid && task.tid == pid)
        else {
            return false;
        };
        if task.state != State::Starting {
            return false;
        }
        task.state = State::Runnable;
        task.wait_reason = crate::scheduler::task::WaitReason::None;
        true
    }

    /// Replace the running task's image with the file at `path`, and start it
    /// over.
    ///
    /// This is `exec`: the same task, the same pid, the same parent, running a
    /// different program from that program's first instruction.  What carries
    /// over is the **identity** and nothing else, a fresh root, the file's
    /// segments mapped at the addresses the loader accepted, a stack of the
    /// kernel's own choosing above the image, and a context built from
    /// scratch, because a program that asked to become another does not resume
    /// where it was.  The window is the loaded image's own decision now: the
    /// program was linked at a base, and the loader maps what it linked.
    ///
    /// ## The order that makes releasing the old space sound
    ///
    /// The old root is installed on the CPU serving the call when this runs,
    /// and freeing a root the machine is translating through is a fault on the
    /// next instruction.  So the new space is built first, the task is swapped
    /// onto it, and `switch_address_space` installs the new root, which on
    /// every machine is a whole-TLB flush, **before** the old space is
    /// released.  At the moment of the release no CPU translates through the
    /// old root: this one just switched away, the machine's switches all flush,
    /// and the task is marked running here and nowhere else, so no other CPU
    /// ever held it.  A release done before the switch would have the pool
    /// handing the old root's frame to the new space while this CPU still
    /// walked it.
    ///
    /// ## Why the failure is answerless rather than partial
    ///
    /// Every step that can fail happens before the task is touched: the file
    /// is read whole, the image is loaded into a whole new space, and only
    /// then is the task's space, context and frame replaced.  A failure
    /// leaves the task exactly as it was, running the program it was running,
    /// and the caller answers an error rather than a pid.
    /// Read a program file and build the address space it runs in.
    ///
    /// This is the whole of what an image needs, the file read whole from
    /// the registry's filesystem, parsed into segments, mapped page by page
    /// at the addresses the loader accepted, a stack of the kernel's own
    /// choosing above the image, the window and break recorded, and the exec
    /// block written at the stack's top.  Both [`Self::exec_current`] and
    /// [`Self::spawn_from_file`] end here, because both need all of it and
    /// neither half of it is exec's alone; an exec replaces the calling
    /// task's image with what comes back, a spawn hands it to a task that
    /// does not exist yet.
    ///
    /// Answers the space, the entry, and the stack pointer the program
    /// starts at, or **why** the file is not a program this kernel will run.
    ///
    /// The error is not `Option` and that is the whole point of its shape.  A
    /// caller that answered `None` told a program "out of memory" for a file
    /// that did not exist and for an image the loader refused by name, which
    /// are three different facts a program acts on differently: a missing
    /// program is the caller's path mistake, a malformed one is the file's
    /// shape, and only the third is the pool.  Every failure below therefore
    /// names itself, and the loader's own words reach the log rather than
    /// being thrown away -- `LoadError::as_str` had no caller before this.
    ///
    /// Every failure inside releases the space it built, so a refused image
    /// costs the pool nothing, which is also why the parse runs before
    /// `AddressSpace::new` allocates the root: a caller that parsed afterwards
    /// answered an error on a malformed file and left a frame behind for every
    /// attempt, and any ring-3 program can attempt it as often as it likes.
    /// **A pure builder, and that is what fixes a lock order.**  It reads a
    /// file, parses it, allocates frames and maps them, and none of that
    /// touches the scheduler -- which is why the wrappers in
    /// `kernel/src/scheduler/mod.rs` call it **before** `with_scheduler` and
    /// hand the answer in.  It used to be called from inside the lock, and its
    /// first act is `crate::syscall::read_file`, which takes the registry's:
    /// the scheduler's lock held while the registry's was taken, against
    /// handlers that take them the other way.
    #[cfg(target_os = "none")]
    pub(crate) fn build_image_space(
        path: &str,
        arguments: &str,
        uid: u32,
        gid: u32,
    ) -> Result<crate::scheduler::BuiltImage, abi::Error> {
        // The file, whole, from the filesystem the registry serves.  The read
        // is bounded by the loader's own ceiling, a program bigger than this
        // is one the caller refuses before it maps.  Its error is the caller's:
        // `NotFound` for a path nothing answers, `PermissionDenied` for an
        // identity the policy refuses, `OutOfMemory` for a file past the bound.
        let bytes = crate::syscall::read_file(path, uid, gid, crate::loader::MAX_IMAGE_BYTES)?;

        // The image, parsed **before** any frame is taken.  The order is the
        // leak: `AddressSpace::new` allocates the root table, so a caller that
        // parsed afterwards and answered an error on a malformed file left a
        // frame behind for every attempt, and any ring-3 program can attempt
        // it as often as it likes, which makes a local mistake into a way to
        // exhaust the pool.  `load` takes nothing but the bytes, so it goes
        // first and a refused image costs nothing.
        //
        // A refusal is `InvalidArgument`, which is what the loaders's own
        // vocabulary is: every `LoadError` says the file is not an image this
        // kernel maps, and none of them says the pool is short.  The line
        // quotes the loader's reason, because "the file is not an elf image"
        // and "a segment the loader will not map" are one call apart and a
        // program that has to guess which is a program debugging blind.
        let image = match crate::loader::load(&bytes, arch::ELF_MACHINE) {
            Ok(image) => image,
            Err(error) => {
                arch::serial::write_str("protofire: refused ");
                arch::serial::write_str(path);
                arch::serial::write_str(", ");
                arch::serial::write_str(error.as_str());
                arch::serial::write_str("\n");
                return Err(abi::Error::InvalidArgument);
            }
        };
        // Every segment has to land in the window this program is recorded
        // under: the loader checks the whole user range, while the break and
        // the reservation use this one window, and a segment outside it would
        // make those two disagree.
        let window_base = crate::process::program_base(1);
        let window_end = window_base + crate::address_space::USER_WINDOW;
        for segment in image.segments() {
            let Some(end) = segment.virtual_address.checked_add(segment.memory_size) else {
                return Err(abi::Error::InvalidArgument);
            };
            if segment.virtual_address < window_base || end > window_end {
                arch::serial::write_str("protofire: refused ");
                arch::serial::write_str(path);
                arch::serial::write_str(", segment outside its program window\n");
                return Err(abi::Error::InvalidArgument);
            }
        }
        // SAFETY: a fresh root, owned by the space this builder is making and
        // by no other.
        let Some(mut space) = (unsafe { crate::address_space::AddressSpace::new() }) else {
            return Err(abi::Error::OutOfMemory);
        };
        // The loader's own line: the file was read and parsed into segments,
        // which is the one fact the exec'd and opened lines cannot carry
        // they say a program ran, this one says the *loader* ran.
        arch::serial::write_str("protofire: loaded ");
        arch::serial::write_str(path);
        arch::serial::write_str(", ");
        arch::serial::write_u32(image.segment_count as u32);
        arch::serial::write_str(" segment(s), entry ");
        arch::serial::write_hex(image.entry as u64);
        arch::serial::write_str("\n");
        // One slot per page the image can have, not per segment: the list
        // merges segments that share a page, so its size is the page count of
        // the largest image the loader admits.  It was `MAX_SEGMENTS * 2`
        // sixteen, which is a bound on segments and was doing double duty as
        // a bound on pages, and the two are not the same number.
        // `MAX_IMAGE_FRAMES`, not the space's ownership bound: this array is
        // one slot per page an **image** can have, and the ownership bound now
        // also covers what a program acquires at run time.  Sizing this by the
        // latter made it 32 KiB of kernel stack, which is a fault three frames
        // below `USER_BASE` rather than a refusal.
        let mut mapped: [Option<(usize, usize, paging::Permissions)>;
            crate::address_space::MAX_IMAGE_FRAMES] =
            [None; crate::address_space::MAX_IMAGE_FRAMES];
        for segment in image.segments() {
            for plan in crate::loader::pages(segment) {
                let permissions = paging::Permissions {
                    writable: segment.writable,
                    executable: segment.executable,
                    user: true,
                    cache: paging::Cache::Normal,
                };
                let existing = mapped
                    .iter_mut()
                    .find(|slot| matches!(slot, Some((va, _, _)) if *va == plan.virtual_address));
                if let Some(slot) = existing
                    && let Some((_, frame, perms)) = slot
                {
                    // The page is shared: this segment's bytes join the frame
                    // it already has, and its permissions have to be computed
                    // from **both** segments rather than from one union.
                    //
                    // What was here was `|=` on each bit, which is exactly the
                    // pair `loader::checked` refuses arrived at from two
                    // segments that are each legal: a read-write data segment
                    // ending in a page a read-execute text segment starts in
                    // produced read-write-**execute**.  W^X is a rule about the
                    // page a program gets, not about the segment a file
                    // describes, and a page that two segments share has to
                    // satisfy both restrictions.
                    //
                    // The honest answer is a refusal.  The loader's own rule
                    // is that a segment both writable and executable is not
                    // loaded, and the page a shared frame produces is the same
                    // state; a page that must be writable for one segment and
                    // executable for another cannot be given to a program
                    // without breaking that rule.  Intersecting the writable
                    // bits would make the page read-only for the data segment
                    // that needs to write it, which is a different bug with a
                    // fault as its symptom; refusing names the image's shape
                    // as the problem, which is what it is.
                    perms.writable |= permissions.writable;
                    perms.executable |= permissions.executable;
                    if perms.writable && perms.executable {
                        // SAFETY: this space was built by the call chain above
                        // and no instruction since could have installed it,
                        // which is `release`'s contract.
                        unsafe { space.release() };
                        // The page two legal segments share would be writable
                        // and executable, and that is the image's shape rather
                        // than the pool's state, so it is refused as one.
                        return Err(abi::Error::InvalidArgument);
                    }
                    if plan.copy_len > 0 {
                        // SAFETY: both ranges are in bounds, the loader
                        // checked the file range, and the frame is a whole
                        // page whose offset the plan names.
                        unsafe {
                            core::ptr::copy_nonoverlapping(
                                bytes[plan.file_offset..].as_ptr(),
                                (*frame as *mut u8).add(plan.frame_offset),
                                plan.copy_len,
                            );
                        }
                    }
                    // SAFETY: the address passed the loader's window check,
                    // and the frame is this space's own.
                    let mapped_again =
                        unsafe { space.map_page_with(plan.virtual_address, *frame, *perms) };
                    if !mapped_again {
                        // SAFETY: this space was built by the call chain above
                        // and no instruction since could have installed it,
                        // which is `release`'s contract.
                        unsafe { space.release() };
                        return Err(abi::Error::OutOfMemory);
                    }
                    continue;
                }
                // SAFETY: the frame comes from the pool.
                let Some(frame) = crate::address_space::allocate_image_frame() else {
                    // SAFETY: this space was built by the call chain above and
                    // no instruction since could have installed it.
                    unsafe { space.release() };
                    return Err(abi::Error::OutOfMemory);
                };
                if !space.own(frame) {
                    // SAFETY: this space was built by the call chain above and
                    // no instruction since could have installed it, which is
                    // `release`'s contract.
                    unsafe { space.release() };
                    return Err(abi::Error::OutOfMemory);
                }
                if plan.copy_len > 0 {
                    // SAFETY: both ranges are in bounds, the loader checked
                    // the file range, and the frame is a whole page whose
                    // offset the plan names.
                    unsafe {
                        core::ptr::copy_nonoverlapping(
                            bytes[plan.file_offset..].as_ptr(),
                            (frame as *mut u8).add(plan.frame_offset),
                            plan.copy_len,
                        );
                    }
                }
                // SAFETY: the address passed the loader's window check, and
                // the frame is this space's own.
                let mapped_now =
                    unsafe { space.map_page_with(plan.virtual_address, frame, permissions) };
                if !mapped_now {
                    // SAFETY: this space was built by the call chain above and
                    // no instruction since could have installed it, which is
                    // `release`'s contract.
                    unsafe { space.release() };
                    return Err(abi::Error::OutOfMemory);
                }
                let Some(slot) = mapped.iter_mut().find(|slot| slot.is_none()) else {
                    // SAFETY: this space was built by the call chain above and
                    // no instruction since could have installed it, which is
                    // `release`'s contract.
                    unsafe { space.release() };
                    return Err(abi::Error::OutOfMemory);
                };
                *slot = Some((plan.virtual_address, frame, permissions));
            }
        }

        // The stack, one page past the image's own end: the loader's layout is
        // the program's, and the stack is the kernel's addition to it.
        //
        // Answered rather than propagated with `?`: the space exists by now and
        // has frames in it, so every way out of this function has to release it
        // or the frames stay taken.  A `?` here would be the same leak the
        // parse order above was moved to avoid.
        let Some(image_top) = image.image_top() else {
            // SAFETY: this space was built by the call chain above and no
            // instruction since could have installed it, which is
            // `release`'s contract.
            unsafe { space.release() };
            return Err(abi::Error::OutOfMemory);
        };
        // The guard page between the image and the stack owns no frame and is
        // never mapped, so a stack that runs past its page faults instead of
        // writing into the image's last page.
        let layout = crate::address_space::user_stack_layout(image_top);
        let stack_page = layout.stack_page;
        // SAFETY: the frame comes from the pool.
        let Some(stack_frame) = crate::address_space::allocate_image_frame() else {
            // SAFETY: this space was built by the call chain above and no
            // instruction since could have installed it.
            unsafe { space.release() };
            return Err(abi::Error::OutOfMemory);
        };
        if !space.own(stack_frame) {
            // SAFETY: this space was built by the call chain above and no
            // instruction since could have installed it, which is
            // `release`'s contract.
            unsafe { space.release() };
            return Err(abi::Error::OutOfMemory);
        }
        // SAFETY: the address is one page past the loader's checked segments,
        // which puts it in the same window; the frame is this space's own.
        let stack_ok = unsafe {
            space.map_page_with(
                stack_page,
                stack_frame,
                paging::Permissions {
                    writable: true,
                    executable: false,
                    user: true,
                    cache: paging::Cache::Normal,
                },
            )
        };
        if !stack_ok {
            // SAFETY: this space was built by the call chain above and no
            // instruction since could have installed it, which is
            // `release`'s contract.
            unsafe { space.release() };
            return Err(abi::Error::OutOfMemory);
        }
        // Where this program may grow: its window, and the break it grows
        // from.  Recorded here because this is the only place that knows both
        //, the window is what `program_base` names, and the image's end is
        // what the loader computed a few lines up and was, until now, dropped.
        //
        // The break starts **one page past the stack**, so a program's `Brk`
        // cannot grow into its own stack.  The reservations a `Mmap` makes come
        // down from the window's top, so the two ends meet in the middle and
        // the gap between them is what a program can actually use.
        let break_base = layout.break_base;
        space.set_window(window_base, window_end);
        space.set_brk(break_base);

        // The exec block: the one inheritance an `exec` carries.  The words go
        // below the stack top, the pointer starts at them, and the path's
        // bytes sit where [`crate::process::EXEC_PATH_OFFSET`] says, written
        // through the frame's physical address, the same place the boot writes
        // a pipe end into a stack it has not started yet.  The path is the one
        // this exec was called with, which is what a program that wants to
        // re-exec itself reads.
        let stack_top = layout.stack_top;
        let block_top = stack_top - crate::process::EXEC_BLOCK_BYTES;
        // SAFETY: the frame is the new space's own stack, zeroed by the pool
        // and not yet run; the block is `EXEC_BLOCK_BYTES` at its top and the
        // path is far shorter than the block.
        unsafe {
            let block =
                (stack_frame + paging::PAGE_SIZE - crate::process::EXEC_BLOCK_BYTES) as *mut u64;
            // The word at [sp] points at the path's bytes, not at itself: a
            // program reads [sp] and passes it straight to `Open`, so the
            // pointer is the one value that has to name the bytes.
            block.write((block_top + crate::process::EXEC_PATH_OFFSET) as u64);
            let path_at = (block.cast::<u8>()).add(crate::process::EXEC_PATH_OFFSET);
            for (index, byte) in path.as_bytes().iter().enumerate() {
                path_at.add(index).write(*byte);
            }
            path_at.add(path.len()).write(0);

            // The arguments, after the path's NUL.  What the kernel stores is
            // the caller's string **unchanged**: it does not split on spaces,
            // because splitting is quoting's job and quoting is a program's
            // decision, and a kernel that split would be deciding that a path
            // with a space in it cannot be named.  `ArgCount` answers one when
            // this string is not empty, which makes `ArgValue(0)` the whole of
            // what was passed.
            let arguments_at = path_at.add(path.len() + 1);
            for (index, byte) in arguments.as_bytes().iter().enumerate() {
                arguments_at.add(index).write(*byte);
            }
            arguments_at.add(arguments.len()).write(0);
            block.add(1).write(u64::from(!arguments.is_empty()));
            block.add(2).write(if arguments.is_empty() {
                0
            } else {
                (block_top + crate::process::EXEC_PATH_OFFSET + path.len() + 1) as u64
            });

            // The environment, after the arguments: one record the kernel
            // writes into every block, because there is nothing to inherit and
            // no call to set one.  The pointer at [sp + 24] is what a program
            // reads directly, and `EnvValue` copies the same bytes for a
            // program that would rather ask.
            let environment_at = arguments_at.add(arguments.len() + 1);
            for (index, byte) in crate::process::DEFAULT_ENVIRONMENT.iter().enumerate() {
                environment_at.add(index).write(*byte);
            }
            environment_at
                .add(crate::process::DEFAULT_ENVIRONMENT.len())
                .write(0);
            block.add(3).write(
                (block_top
                    + crate::process::EXEC_PATH_OFFSET
                    + path.len()
                    + 1
                    + arguments.len()
                    + 1) as u64,
            );
        }

        Ok((space, image.entry, block_top))
    }

    /// Start a new task running the program at `path`, and answer its pid.
    ///
    /// This is `spawn`: a **new** task, a **new** pid, the caller as its
    /// parent, running a program the caller named.  The image is the shared
    /// [`Self::build_image_space`] construction, the same read, the same
    /// loader, the same stack and exec block an `exec` builds, and what
    /// differs is where it lands: not the calling task's own image, but a
    /// task that did not exist before this call.  The child inherits
    /// nothing: no descriptors, no address space, no position, a fresh
    /// process opens its own files, which is the reading least privilege
    /// needs of a program the caller chose but did not vouch for byte for
    /// byte.
    ///
    /// The child is [`State::Runnable`] when this answers, so the next CPU
    /// that asks for work claims it; nothing here runs it directly, because
    /// the caller keeps the CPU it is on and the answer it is waiting for.
    ///
    /// The error is [`Self::build_image_space`]'s, unchanged: a path nothing
    /// answers, a file the policy refuses, an image the loader will not map,
    /// and a pool that cannot hold the space are four facts and the caller
    /// gets the one that happened.
    #[cfg(target_os = "none")]
    pub fn spawn_from_file(
        &mut self,
        path: &str,
        arguments: &str,
        parent_pid: u32,
        built: crate::scheduler::BuiltImage,
    ) -> Result<u32, abi::Error> {
        let (space, entry, block_top) = built;
        // `spawn_process` checked before building the image; the authoritative
        // check runs here under the scheduler's lock, because another CPU can
        // take the last slot in between.  A refusal releases the built image
        // and consumes no pid.
        if !self.has_room() {
            // SAFETY: built for this call and never installed.
            unsafe { space.release() };
            return Err(abi::Error::OutOfMemory);
        }
        let pid = self.next_pid;
        self.next_pid += 1;

        let mut child = Task::new("child", entry, block_top, space);
        child.identify(pid, parent_pid);
        if !self.inherit_spawn_identity(parent_pid, &mut child) {
            self.next_pid = pid;
            if let Some(space) = child.space.take() {
                // SAFETY: the child was never admitted or installed, and its
                // space was built for it alone.
                unsafe { space.release() };
            }
            return Err(abi::Error::NotFound);
        }
        child.set_image_path(path);
        child.set_arguments(arguments);
        if let Some(mut rejected) = self.admit_task(child) {
            self.next_pid = pid;
            if let Some(space) = rejected.space.take() {
                // SAFETY: the child was never admitted or installed, and its
                // space was built for it alone.
                unsafe { space.release() };
            }
            return Err(abi::Error::OutOfMemory);
        }
        Ok(pid)
    }

    /// Start a second thread in the calling task's process.
    ///
    /// The design chosen, in its smallest form: **the space does not
    /// move.**  It stays in the task that already holds it and the new task
    /// runs in the same one, which is why nothing here touches `exec` or the
    /// page tables.  The two tasks are the same process -- same pid, same
    /// signal ring, same space -- and differ in the three things a thread
    /// really is: a context, a state, and a stack.
    ///
    /// `entry` and `stack_top` are the caller's, because a kernel that picked
    /// a stack would be deciding a program's memory layout.  `argument` goes
    /// into the thread's **first argument register**, and that is not a
    /// detail: `starting_context` builds a program-entry frame and leaves the
    /// argument registers zero, so the first version of this had every thread
    /// write address zero and fault on its first instruction.  Measured as
    /// `fault at 0x0, write`.
    ///
    /// The caller's pid is the process's, and it is what the thread id's
    /// difference is measured against: `GetPid` in the thread answers the
    /// process, `ListThreads` names the thread, and a parent waits on the
    /// process.
    #[cfg(target_os = "none")]
    pub fn spawn_thread(
        &mut self,
        cpu: usize,
        entry: usize,
        argument: usize,
        stack_top: usize,
    ) -> Option<u32> {
        let caller = self.running.get(cpu).copied().flatten()?;
        let (pid, parent) = {
            let task = self.tasks.get(caller)?;
            (task.pid, task.parent)
        };
        // A full table refuses before a thread id is taken and before a task
        // is built, so the refusal consumes no id and leaves no slot.
        if !self.has_room() {
            return None;
        }
        // Before admitting the first sibling thread, resolve every COW page
        // in the process's space so no shared root ever carries a COW entry
        // so no shared root ever carries a COW entry.
        let has_sibling = self.tasks.iter().any(|task| {
            task.pid == pid
                && task.tid != self.tasks[caller].tid
                && task.state != State::Finished
                && !task.exiting
        });
        if !has_sibling
            && let Some(holder) = self.space_holder(pid)
            && let Some(space) = self
                .tasks
                .get_mut(holder)
                .and_then(|task| task.space.as_mut())
            && !crate::address_space::resolve_all_copy_on_write(space)
        {
            return None;
        }
        // A thread of a process that already has one: the pid names the
        // process, and the tid is a fresh number from the same counter, so a
        // tid can never equal a live pid that means something else.
        let tid = self.next_pid;
        self.next_pid += 1;

        // The spawner's own task, used for everything a thread inherits.  Read
        // before the new one is built so a lookup that failed cannot leave a
        // half-copied thread behind.
        let template = self.tasks.get(caller)?;
        let affinity = template.cpu_affinity;
        let path = (template.image_path, template.image_path_len);
        let arguments = (template.arguments, template.arguments_len);
        let directory = (template.current_dir, template.current_dir_len);
        let name = (template.process_name, template.process_name_len);

        // A task whose **space is `None`** and whose process holds one: the
        // space stays where it is, and this task reaches it through the pid.
        let mut thread = Task::new_without_space("thread", entry, stack_top);
        thread.name_thread(tid, pid, parent);
        // The argument, in the register the machine's call convention puts the
        // first one in.  `arch::set_argument` is the same call the signal
        // delivery path makes, so a thread entry reads its argument exactly
        // where a signal handler reads the signal number.
        arch::set_argument(thread.context_mut(), 0, argument);
        self.inherit_thread_identity(caller, &mut thread);
        thread.inherit_affinity(affinity);
        thread.image_path = path.0;
        thread.image_path_len = path.1;
        thread.arguments = arguments.0;
        thread.arguments_len = arguments.1;
        thread.current_dir = directory.0;
        thread.current_dir_len = directory.1;
        thread.process_name = name.0;
        thread.process_name_len = name.1;
        if self.admit_task(thread).is_some() {
            self.next_pid = tid;
            return None;
        }
        crate::shootdown::set_call_tracking(true);
        Some(tid)
    }

    /// Whether the running task may replace its process's image.
    ///
    /// Only a task that is the whole process may.  A sibling would go on
    /// running at addresses that name the new image, on a stack the old one
    /// held, through a root this call frees.  POSIX ends every other thread;
    /// this kernel does not do that yet, and a refusal the program can see is
    /// the honest answer until it does.
    #[cfg(target_os = "none")]
    pub(crate) fn may_exec(&self, cpu: usize) -> bool {
        let Some(index) = self.running.get(cpu).copied().flatten() else {
            return false;
        };
        let Some(task) = self.tasks.get(index) else {
            return false;
        };
        task.space.is_some() && self.surviving_thread(index, task.pid).is_none()
    }

    #[cfg(target_os = "none")]
    pub fn exec_current(
        &mut self,
        cpu: usize,
        frame: &mut Context,
        path: &str,
        arguments: &str,
        built: crate::scheduler::BuiltImage,
    ) -> Result<u32, abi::Error> {
        let (space, entry, block_top) = built;
        let Some(task_index) = self.running.get(cpu).copied().flatten() else {
            // SAFETY: the image was built for this call and no instruction
            // since could have installed it, which is `release`'s contract.
            unsafe { space.release() };
            return Err(abi::Error::InvalidArgument);
        };

        let new_root = space.root();
        // Every exit from here releases the space it built.  The task index
        // came from `running[cpu]` and the space was built around it, so the
        // lookups cannot fail today, but "cannot fail" and "leaks a whole
        // address space if it does" are not a pair worth keeping, and the
        // checked form costs one branch on a path that already parsed a file.
        let Some(task) = self.tasks.get_mut(task_index) else {
            // SAFETY: this space was built by the call chain above and no
            // instruction since could have installed it, which is
            // `release`'s contract.
            unsafe { space.release() };
            return Err(abi::Error::InternalError);
        };
        // `may_exec` refused a spawned thread and a thread with siblings before
        // anything was built, and only this task can have changed that since.
        // The arm stays because the replacement below would otherwise leave the
        // process's pages owned by two tasks, and whichever exited first would
        // free what the other was still running.
        //
        // `InvalidArgument` and not `OutOfMemory`: nothing about the pool is
        // wrong here, and a program that retried on `OutOfMemory` would retry
        // for ever.
        if task.space.is_none() {
            // SAFETY: this space was built by the call chain above and no
            // instruction since could have installed it, which is
            // `release`'s contract.
            unsafe { space.release() };
            return Err(abi::Error::InvalidArgument);
        }
        // The space the task ran in before this call, if it had one of its own.
        // `None` means it ran on the kernel's table, which no ring-3 task does;
        // the arm exists so the possibility is stated, and it carries on rather
        // than returning, because the new space is already installed in the
        // task and it is the one the epilogue will run on.
        let old_space = task.space.replace(space);
        // Everything else that belonged to the image being replaced.  A space
        // and a context are only half of what a process is: the fault handler,
        // the signal mask, the queued signals, the per-signal handlers and a
        // delivery mid-flight all belonged to the program that is going away,
        // and they used to survive into the new image.  A program that exec'd
        // then inherited the previous program's fault handler and its
        // undelivered signals, which is a channel between two images that never
        // agreed to share anything.
        let pid = task.pid;
        task.clear_image_state();
        self.signals.remove(&pid);
        // The new image's path, which is the one the program will read back:
        // `exec` replaced what the task runs, so the path it was started from
        // is this call's argument and not the previous image's.
        task.set_image_path(path);
        task.set_arguments(arguments);
        // A fresh context, not a copy: the program starts at its own first
        // instruction, on a stack that carries the exec block and nothing from
        // the program it replaced.
        *task.context_mut() = crate::scheduler::starting_context(entry, block_top);
        // And the trap frame resumes the new image, because the caller's
        // epilogue is what returns to a program and this task is the one
        // running.
        *frame = *task.context();

        // The close-on-exec descriptors were closed by the **caller**, before
        // this lock: the flag belongs to the image being replaced, and the
        // registry's lock must not be taken while this one is held.  See
        // `exec_current`'s note on the lock order.

        // SAFETY: the new root is a live table this task owns, and every root
        // shares the kernel's entry 0, which covers the code performing the
        // call.
        unsafe { arch::switch_address_space(new_root) };
        // Shared mappings belonged to the image being replaced.  Move their
        // logical attach counts now, then release the old space: this CPU has
        // installed the new root, and no other CPU can hold a task that is not
        // in its running slot.
        if let Some(mut old_space) = old_space {
            for identifier in old_space.detach_logical_attachments() {
                crate::shm::target::release_space_attach(identifier);
            }
            // SAFETY: this CPU switched to the new root above.  A task can be
            // held by one CPU only; every other CPU that ran it switched away
            // before releasing its slot, and an idle CPU installs the kernel
            // root.  The switch above also flushed this CPU's old translations.
            unsafe { old_space.release() };
        }
        Ok(pid)
    }

    /// Sweep any finished task space the exit path could not release.
    ///
    /// The normal path releases a finished space in the switch that leaves it:
    /// the CPU installs the next root, or the kernel root when there is no next
    /// task, before the release.  This sweep remains for a finished task whose
    /// space was not taken by that path, and is safe at boot's end because
    /// every CPU has parked.
    ///
    /// A task whose space is already gone is skipped, so a second call answers
    /// zero instead of freeing a frame twice.
    ///
    /// Answers the cumulative number of process spaces released, not only the
    /// number this final sweep found.  Per-exit reclamation is the normal path
    /// now, so a count local to this call would read zero after doing all the
    /// work correctly.
    #[cfg(target_os = "none")]
    pub fn reap_finished(&mut self) -> usize {
        for task in &mut self.tasks {
            if task.state != State::Finished {
                continue;
            }
            let Some(space) = task.space.take() else {
                continue;
            };
            // SAFETY: the caller promises the machine is finished, so no CPU is
            // running a program and none will: every task is `Finished` and
            // every other CPU has been told to stop.
            unsafe { space.release() };
            self.spaces_reaped += 1;
        }
        self.spaces_reaped
    }
}
