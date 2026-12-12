//! tools/xtask/src/gate/expected/required/aarch64.rs
//!
//! What the Aarch64 boot must print, as `required_lines` answers it.
//!
//! One machine per file, because that is the unit a reader asks about:
//! "did this image reach every step it should" is a question about one
//! machine, and the answer for four of them in one match arm was three
//! thousand lines with no boundary a reader could hold.

/// The lines this machine's boot must print.
///
/// The boolean is whether the match must be exact (`true`) or may be a
/// prefix (`false`), which is the distinction `gate.rs` explains.
pub(crate) fn lines() -> &'static [(&'static str, bool)] {
    &[
        // The policy, asked twice through the real handler.
        //
        // A rule the boot installs allows one label and not
        // another, and both cases go through `open` rather than
        // calling the policy directly.  That is what makes these
        // lines a check on the *wiring*: deleting the check from
        // `open` turns "denied" into "MISPOLICED", which the gate
        // refuses.
        ("protofire: mac policy enabled, ", false),
        ("protofire: the root's listing carries its mounts", true),
        (
            "protofire: /system refuses a create and answers a read",
            true,
        ),
        // The audio controller: every machine is given one, and the
        // driver is one file on every bus, so the three lines are
        // required on all three machines rather than on the one
        // whose tree happens to carry the device.  The rate they
        // name is measured from the host's WAV by `check_audio`,
        // which is the half a serial log cannot carry: these say
        // the driver thinks it played, and only the file says a
        // tone came out at the rate the boot asked for.
        ("protofire: hda at ", false),
        ("protofire: hda playback: output converter nid=", false),
        ("protofire: hda played 38400 byte(s) of 440 Hz", false),
        // The frame pool, and the allocator exercised rather than
        // described.  The count of tables taken from frames is zero
        // on this machine, its spare tables are enough, so the
        // check is what stands in for a branch that has never run.
        // A program at EL0, and its calls served.
        //
        // `program mapped 1` means a frame of machine code was
        // mapped `user`, without that bit the `eret` into EL0
        // faults on its first fetch.  `hello from ring 3` is the
        // program's `Write` reaching the console through the trap
        // path.
        ("protofire: entering ring 3", true),
        // Two cores, and the same evidence x86_64 requires: the
        // PSCI start reached a core that came up and recorded it,
        // the interrupt the boot sent it arrived, and a program ran
        // on it to its exit.  A gate at one core would accept a
        // PSCI call that never worked.
        ("protofire: hart 1 online", true),
        ("protofire: ipi to 1 other cpu(s), taken", true),
        ("protofire: cpu 1 id 1, ticking, ", false),
        ("protofire: work available, started cpus woken", true),
        ("protofire: cpu 1 runs process ", false),
        ("protofire: program ended on cpu 1", true),
        ("protofire: parallel, programs ended on ", false),
        // Every finished program's address space went back, and the
        // pool it returned to is reported beside it.  The second
        // line is the stronger claim: all twenty-five -- the
        // supervisor's own two runs and the transfer's receiver
        // included -- were released by the switch that left them
        // after installing the next or kernel root, not by the
        // final fallback sweep.
        (
            "protofire: address spaces reaped 30, 16384 frame(s) free",
            true,
        ),
        ("protofire: address spaces reaped at switch = 30", true),
        // `init` unmaps one page beside a live thread.  The other CPU
        // answered twice: once to say that no call of the process held
        // the page, and once before its frame went back.  Both numbers
        // are answers and not sends, so a call that asked nobody prints
        // a zero here.
        (
            "protofire: unmaps beside a thread, 1 answer(s) to the hold, 1 to the release, 0 refused",
            true,
        ),
        // One invalidation, acknowledged, and no wait ran out.
        // This core's ECAM window is past the identity map, so the
        // boot creates a mapping for it after the second core is
        // up, and that one mapping is the whole broadcast this
        // machine sends.
        (
            "protofire: tlb shootdown 1 sent, 1 acknowledged, 0 timed out",
            true,
        ),
        // The placement rule's own record.  The count is the number
        // of times a task was taken onto a CPU other than the one
        // it last ran on; it is not always above zero, because
        // whether a task moves depends on which CPU reaches the
        // queue first, and two boots in twenty move none.  What
        // this line proves is that the record ran and answered,
        // which `assign` is the only writer of.
        ("protofire: task migrations ", false),
        // The placement rule's preferred half: a switch put a task
        // back on the CPU it last ran on.  Required because a rule
        // that never preferred anything still printed the migration
        // line above, the two numbers are what a reader compares,
        // and a boot whose home count was zero moved every task it
        // placed.
        ("protofire: task placings home ", false),
        // Three programs, each in an address space of its own,
        // at addresses no other program can reach.
        ("protofire: program 1 mapped at ", false),
        ("protofire: program 2 mapped at ", false),
        ("protofire: program 3 mapped at ", false),
        // A read that had nothing to read and waited for another
        // task. The wake below is the only thing that ends it, so
        // the pair is the claim: a task blocked, and a task's write
        // is what moved it.
        ("protofire: a program blocks on a pipe", true),
        ("protofire: a write woke ", false),
        // And the reader waited for a process to end, on the
        // same boot.  The **line** is the assertion rather than
        // an exit status: `WaitProcess` promises "some process
        // finished", not "the one you meant", so a status a
        // reader reported could be another process's.  Which of
        // the answer's two spellings appears is the race the
        // program cannot control; both mean the call returned.
        ("protofire: a wait answered status ", false),
        ("protofire: process 2 released ", false),
        // The program took a fault **it answered itself**: the
        // reader installs a handler, stores into its own code
        // page (a write no resolver answers), and the kernel
        // resumes it at the handler instead of killing it.  The
        // `program 64 says hello` line below is the handler's own
        // and the status is 0, which only a program that came back
        // can print.
        ("protofire: process 3 installed a fault handler at ", false),
        ("protofire: process 3 handled its own fault at ", false),
        // The child inherited its parent's descriptors: the
        // announcing program makes a pipe before it forks, and both
        // ends are copied to the child, owned by it.  Without the
        // copy the child would find every inherited number refused,
        // because the table checks the owner.
        ("protofire: forked process 4 inherited ", false),
        // Both ran, in order, each printing its own number.  One
        // program twice would read the same as one program once,
        // which is why the number comes from the program and not
        // from a kernel counter.
        ("program 1 says hello", true),
        ("program 2 says hello", true),
        // The payload the pipe reader got back, not just the wake.
        ("protofire: the pipe reader read back abcd", true),
        // And the switch happened once and every exit was counted.
        // Deleting the `TTBR0_EL1` write leaves program 2's entry
        // unmapped and the boot stops at an instruction abort;
        // deleting the context restore resumes program 1 in program
        // 2's space.
        ("protofire: every program exited, ", false),
        // The fork, as two statuses that are the same call's two
        // answers: the parent (pid 1) exits with its child's pid,
        // and that child (pid 4) exits with zero.  A fork that
        // copied nothing, or answered the same value to both,
        // prints neither pair.
        ("protofire: forked a process, child pid 4", true),
        // The fork's two faults, as the two answers they get.  The
        // fork shares the stack page read-only, so each process's
        // first write faults, and the count decides: one write
        // finds the page still shared and is **copied**, the other
        // finds itself the last holder and is handed the frame
        // outright.  Either order is correct, so the check is that
        // both answers exist.
        ("protofire: copy-on-write copy at ", false),
        ("protofire: copy-on-write promote at ", false),
        // The exec, as a line that names both sides of the change:
        // the task that called and the image it became.  This
        // boot's facts are pid 1 and image 4, so the line is
        // required whole.  The opened line under it is the
        // identity claim: the kernel names the process that opened
        // the boot's file, read from the scheduler's own record.
        // The loader's own line, required as a prefix: the segment
        // count and the entry are the compiled image's facts, and
        // the line is what separates "the loader ran" from "a
        // program ran".
        ("protofire: loaded /system/bin/init, ", false),
        ("protofire: process 1 exec'd /system/bin/init", true),
        ("protofire: process 1 opened /greeting.txt", true),
        // The refused pointer: an address inside the program's own
        // window that its page tables do not map.  This is the line
        // the defect produced as a **kernel fault** and a stopped
        // machine before `user_range` walked the root; requiring it
        // is requiring that the check ran on a real call from ring
        // 3 and answered `InvalidArgument` instead of dereferencing
        // the number.
        //
        // A prefix, because the address is the program's mapping
        // and moves with it.  The program asserts the specific
        // error itself (exit 232 on anything else), so a kernel
        // that refused for some other reason fails on the status
        // rather than passing here.
        (
            "protofire: refused a pointer to an unmapped page at ",
            false,
        ),
        // W^X, counted out of the page tables on every fork.  This
        // is the one measurement the rule has: the parent's pages
        // are walked before the fork demotes them, and the number
        // is how many are writable **and** executable.  Required
        // whole with the zero, because the defect was
        // that this number was not zero: `AddressSpace::map`
        // hardcoded the execute bit, so a program's stack and data
        // were both.  A probe putting that bit back made this line
        // read 1.
        (
            "protofire: the parent has 0 writable-executable page(s)",
            true,
        ),
        // Shared memory, as the one assertion a host cannot make: a
        // region attached in two address spaces, a byte one process
        // writes and the other reads back.  The line is the
        // parent's own `WriteDebug` and it appears only after the
        // byte it read was the one the child wrote; exit
        // 234 is what a region that was copied instead of shared
        // produces, and a probe mapping private copies in place of
        // the region's frames printed no line and exited 234.
        ("protofire: shared region crossed", true),
        // The futex exercise's line, and the negative control
        // behind it.  The line says a keyed wake released exactly
        // one waiter on one key; a broadcast also releases one, so
        // the line alone cannot tell them apart.  What separates
        // them is asserted by the program: a second waiter on
        // another key has to still be parked after the first wake,
        // and the program exits with a status other than its
        // greeting if it is not.  Measured: with `wake_key`
        // replaced by a broadcast the boot fails at that
        // assertion and never prints this line.
        ("protofire: futex woke 1 waiter on one key", true),
        // The event exercise: a reader parks on an object's key
        // with its call rewound, a write releases it by that key,
        // and the retried read is what takes the counter.  The line
        // is the wake's own count plus the read's, and it is
        // required whole. Measured: with the rewind removed the
        // wake still fires and the read never completes, and this
        // line never prints.
        ("protofire: event woke one reader on its key", true),
        // The timer exercise: a reader parks on a disarmed timer,
        // the re-arm wakes it by key, and the expiry is released by
        // the same pass that ends a `Sleep`.  The fired line is the
        // retried read having taken its expiry; the gettime line is
        // the four POSIX calls having run with the ask between arm
        // and expiry. Measured: with the deadline dropped from the
        // park the reader waits for a wake nothing sends, and the
        // fired line never prints.
        ("protofire: timer fired, its reader took one expiry", true),
        ("protofire: timer gettime answered a remaining time", true),
        // The signalfd exercise: the child holds the signal back
        // from delivery with its own mask and reads it through the
        // descriptor, whose mask selects.  The line is required
        // whole and the child's exit is pinned in the statuses
        // pair below, because the kernel's own answered line would
        // print even for a record the program then rejects; the
        // program's assertion is the record's content, and the
        // exit is what says it passed.
        (
            "protofire: signalfd answered one signal by descriptor",
            true,
        ),
        // The mq exercise: a reader parks on the queue's key, the
        // send ends the park, and the message arrives whole; then
        // a send from empty queues the registered signal for the
        // owner's own ring.  The lines are the two facts a queue
        // carries that a pipe does not, and the children's exits
        // are pinned in the statuses pair below, because a
        // message half delivered would still wake a reader.
        ("protofire: mq carried one message to its reader", true),
        ("protofire: mq told its owner by signal", true),
        // The identity exercise, for the reason the first list's
        // comment gives.
        ("protofire: user added, uid ", false),
        ("protofire: password stored for one user", true),
        ("protofire: user removed, uid ", false),
        ("protofire: identity answered and its table walked", true),
        ("protofire: descriptor set on one path", true),
        // The introspection exercise, for the reason the first
        // list's comment gives.
        ("protofire: listed the machine's own processes", true),
        // The kernel's log, read back by a program: the probe's
        // size, a window of it, and the reader's own two contracts.
        // The lines are the program's, because the call prints
        // nothing -- a boot line about reading the log would be a
        // line in the log it is reading.
        ("protofire: the kernel log answered", true),
        ("protofire: the log read answered", true),
        // RFC 0008's narrowing: a narrowed handle still reads and
        // refuses a write, and a donor cannot grant a right it does
        // not hold.
        (
            "protofire: a send refused a grant outside the donor's rights",
            true,
        ),
        ("protofire: a narrowed handle refused a write", true),
        // The hostile programs: six files `init` built at run time
        // and handed to `SpawnProcess`, five malformed images and
        // one path that names nothing.  This is the line the tree's
        // one Open defect closes on -- nothing here ran a program
        // the tree did not ship -- and it is stronger than "the
        // kernel refused": every assertion behind it compares the
        // **specific** error, so a kernel that answered one code
        // for every failure would exit before printing it.
        (
            "protofire: refused six hostile programs, each for the reason it was malformed",
            true,
        ),
        // The calls an outside audit found broken, made by a program: an
        // unmap, a detach, a hint, a mapping that fails partway, a fork's
        // directory, six calls on another process's descriptor, a kernel
        // store into a shared page, an epoll interest whose number was
        // reused, and what a process with threads keeps and may not do.  A
        // step that fails exits with its own status instead.
        (
            "protofire: the calls an audit found answer as documented",
            true,
        ),
        // RFC 0022: a child closes the copy at its own number, and a
        // parent still reads and writes through the number it knows.
        (
            "protofire: a child closed its own number, not its parent's",
            true,
        ),
        // An interest belongs to the number table of the process that
        // added it, even when another process waits on the same instance.
        (
            "protofire: a forked epoll instance read the adder's number",
            true,
        ),
        // RFC 0018's proof, as a line only a real second task could
        // print: a thread the kernel spawned wrote a byte into a
        // page this process mapped, and the process read it back
        // **after** the thread exited.  A design that shared
        // nothing reads the greeting's byte instead, and one that
        // freed the process's pages at a thread's exit faults
        // before reaching this line.
        (
            "protofire: a thread outlived its process's main thread",
            true,
        ),
        // The affinity exercise, for the reason the first list's
        // comment gives.
        ("protofire: pinned a process and read its mask back", true),
        // The `Prctl` exercise, for the reason the first list's
        // comment gives.
        ("protofire: named itself and read the name back", true),
        // The mount exercise, for the reason the first list's
        // comment gives.
        ("protofire: listed, mounted and unmounted", true),
        // The app's own calls, for the reason the first list's
        // comment gives.
        ("protofire: answered its path and moved its directory", true),
        // The clock, the audit ring and a path's label.  The
        // range's two halves are asserted against the rate, the
        // mask refuses a bit nothing defines, and the drain answers
        // zero because this build emits nothing.  Measured: with
        // the range answering zero the boot exits 305.
        (
            "protofire: answered the clock, drained the audit ring and labelled a path",
            true,
        ),
        // The display, and the 3D context this build refuses.
        // Measured: with the width answering zero the boot exits
        // 311.
        (
            "protofire: asked the display and refused a 3d context",
            true,
        ),
        // The child's death, as the kernel reports it: which
        // process, the address its write named, and the status
        // the pair reads.  A prefix, because the address is the
        // program's own code page and the vector is the machine's
        // answer.
        ("protofire: process 4 died from a fault at ", false),
        // The frame pool, and the allocator exercised rather than
        // described.  The whole line, because its tail is the
        // outcome: a prefix would accept `pool check FAILED`, the
        // numbers before it being the same on both runs, and only
        // the last word says whether the allocator handed the
        // frame back.
        (
            "protofire: frame pool 16384 frame(s), 16384 free, 0 in page tables, pool check ok",
            true,
        ),
        ("protofire: mac allowed ", false),
        ("protofire: mac denied ", false),
        ("protofire: syscall table installed, ", false),
        ("protofire: time origin ", false),
        ("protofire: random seeded, two reads differ", true),
        (
            concat!(
                "protofire ",
                env!("CARGO_PKG_VERSION"),
                ": entered via dtb, console up, stage 1"
            ),
            true,
        ),
        (
            "protofire: page table built and installed, 4 KiB granule",
            true,
        ),
        ("protofire: interrupt table installed, interrupts on", true),
        ("protofire: timer armed at ", false),
        ("protofire: the timer preempted, ", false),
        // The path exercised, not the flag set.
        //
        // "Interrupts on" is a flag; a boot that printed it and
        // never took an interrupt has said nothing about whether
        // the machine can.  This line means a controller delivered
        // a line, the vector fired, the handler ran and the
        // interrupt was finished, and the check behind it can fail:
        // with the raise disabled the boot prints "raised but not
        // delivered" instead.
        ("protofire: interrupt delivered to its handler", true),
        ("protofire: heap at ", false),
        // The heap walked by the allocator's own invariant after
        // the mount, reporting that the walk saw a carved heap.  A
        // prefix rather than the whole line, because the byte count
        // moves with the allocation sequence; the boot refuses an
        // untouched arena itself and prints a line this prefix does
        // not match.
        ("protofire: heap checked after mount, carved ", false),
        // The driver running on the device, and doing real I/O on
        // it.
        //
        // `block device from memory` is the fallback: a machine
        // with no disk prints it and boots anyway, which is correct
        // and is not the same claim.  These two lines name the
        // virtio path, and the second is a sector leaving the
        // machine and coming back through the driver's own queue.
        ("protofire: block device from virtio-blk on pci", true),
        // The network card, and the ARP exchange that proves both
        // queues.  The first line is the bring-up, the second is a
        // frame leaving and the reply coming back, the only
        // evidence this tree has that the frame path runs on a
        // machine.
        //
        // The reply's own fields are on the line, and the driver
        // returns false when they are not the answer to the
        // question it asked.  So requiring the line at all is
        // requiring that the card sent a frame, received one, and
        // that the one it received was addressed back to it.
        // The service table, and one service reached through it.
        // The first line is the boot installing what it offers and
        // closing the table; the second is a request submitted by
        // **name**, driven through the trait, and answered with the
        // machine's own counter.  A boot that printed the first
        // without the second would have a table nothing could use.
        ("protofire: services installed = 2, frozen", true),
        ("protofire: service handle opened for \"clock\"", true),
        ("protofire: service submit answered the counter", true),
        // The transfer, and the pair that proves it moved.  The
        // send names the process it moved the handle to and the
        // receive names the process it came from, so the two lines
        // pair in one log; a copy that left the donor's slot in
        // place would print the first and never the second's
        // refusal, which the program's own check asserts with its
        // exit.
        ("protofire: a handle moved to process ", false),
        ("protofire: a handle received from process ", false),
        ("protofire: clock service answered ", false),
        // The device behind the trait: the double read and its
        // agreement, the same pair the other machines require.
        ("protofire: a block read answered 512", true),
        ("protofire: the two block reads agree", true),
        // The memory calls, answered by the kernel because a
        // program cannot print a value.  `67` is `Mmap` and `92` is
        // `Brk`; the numbers are the ABI's, so the line is also a
        // check that the program's own constants reached the calls
        // they name.
        //
        // Both addresses have to be inside the program's window,
        // and the mapping's is **not** an error code: a kernel that
        // refused the call would print an encoding whose high bit
        // is set, and the two lines would still be there.
        ("protofire: program memory call 67 answered 0x80", false),
        ("protofire: program memory call 92 answered 0x80", false),
        // The filesystem interface, exercised by the program the
        // boot execs: a file written and read back, a directory
        // made and listed, a rename and a remove, and the `*At`
        // calls resolving a relative name against a descriptor
        // the program opened.  The two `wrote` lines are exact
        // the counts are the program's own constants, and the
        // anchored lines are prefixes because the descriptor
        // number is the table's to hand out, not the gate's to
        // pin.
        ("protofire: process 1 wrote 19 byte(s) to a file", true),
        ("protofire: process 1 wrote 4 byte(s) to a file", true),
        (
            "protofire: process 1 stat'd /tmp/kept.txt, kind file, size 19",
            true,
        ),
        ("protofire: process 1 read /tmp/notes entry 0", true),
        (
            "protofire: process 1 created directory notes via descriptor ",
            false,
        ),
        ("protofire: process 1 stat'd at.txt via descriptor ", false),
        // The truncate, on the descriptor the program opened for
        // writing.  A prefix because the descriptor is the table's
        // to hand out; the size check beside it is the program's
        // own, so a handler that answered zero without reaching the
        // node would leave the file long and end the program at its
        // stat.
        ("protofire: process 1 set descriptor ", false),
        // The two readings asked of a descriptor rather than a
        // name.  A prefix because neither line carries anything but
        // the number the table handed out; the record and the entry
        // beside them are the program's own comparisons, so a call
        // that answered the wrong anchor ends the program instead.
        ("protofire: process 1 stat'd descriptor ", false),
        ("protofire: process 1 listed descriptor ", false),
        // The seek, twice: from the end and backwards from where it
        // landed. A prefix because the position is the answer and
        // the number is the file's; what the program does with it,
        // a read of one byte compared against `fi`, is what turns
        // the line into evidence that the position moved rather
        // than being reported.
        ("protofire: process 1 seeked descriptor ", false),
        // The two flushes.  Their answer is zero whether the node
        // was reached or not, so the line naming which one ran is
        // the only thing this boot can say about them; whether the
        // bytes left the machine is not a fact ring 3 can observe.
        ("protofire: process 1 flushed descriptor ", false),
        (
            "protofire: process 1 flushed the data of descriptor ",
            false,
        ),
        // The punch and the two data-reduction flags.  The punch
        // is the refusal this boot expects, because the root is
        // PyroFS and only the NTFS volume makes holes; the flags
        // round trip, and their lines carry the word the program
        // read back.
        (
            "protofire: process 1 asked for the flags of descriptor ",
            false,
        ),
        (
            "protofire: process 1 was refused a call on descriptor ",
            false,
        ),
        (
            "protofire: process 1 renamed note.txt via descriptor ",
            false,
        ),
        (
            "protofire: process 1 removed scratch.txt via descriptor ",
            false,
        ),
        // The process model: a program starts another program
        // and waits for it by pid, and the signal exchange
        // between them runs both ways, the child's cooperative
        // send, the parent's delivery to the child's own
        // handler, and the queued record a suspend answers.  The
        // pids are the table's, so prefixes.
        (
            "protofire: process 1 spawned /system/bin/shell as pid ",
            false,
        ),
        ("protofire: a wait answered status 23 for process ", false),
        (
            "protofire: a signal wait answered signal 10 from process ",
            false,
        ),
        (
            "protofire: a suspend answered signal 10 from process ",
            false,
        ),
        // The time and the information calls, reached from ring 3
        // and answered by the registry.  Two lines each for the
        // clock and the generator because the program calls each
        // twice, the clock to check it does not go backwards, the
        // generator to check two draws differ, and one line each
        // for the two records.  The length on the line is the
        // program's own buffer size, which is a fact about the
        // program and not about the kernel.
        ("protofire: process 1 read the clock, 16 byte(s)", true),
        ("protofire: process 1 drew random bytes, 16 byte(s)", true),
        ("protofire: process 1 asked the ABI, 16 byte(s)", true),
        ("protofire: process 1 asked the system, 64 byte(s)", true),
        ("protofire: process 1 asked the network, 24 byte(s)", true),
        ("protofire: virtio-net up, address ", false),
        ("protofire: virtio-net arp reply ", false),
        // The IPv6 side, over the same card and the same receive
        // path: a neighbour solicitation this stack answered, the
        // line names the address asked about and the peer's MAC it
        // took out of the solicitation's own option, and an echo
        // request it replied to, with the identifier and sequence
        // the request carried.
        //
        // Both are loopbacks through `demux_ipv6`, which is the
        // path a frame off the wire takes.  QEMU's user-mode
        // network was measured and refused for this: `ipv6=on`
        // makes slirp stop answering IPv4 ARP, so enabling it costs
        // four working IPv4 exchanges to reach a neighbour that
        // does not answer NDP anyway.
        ("protofire: ipv6 neighbour answered for fe80:", false),
        ("protofire: ipv6 echo reply to fe80:", false),
        // And the ring-3 half: a program reads the IPv6 record and
        // checks the link-local address against the MAC it was told
        // about, `fe80::` plus the modified EUI-64, the one fact a
        // program can verify without the wire.
        ("protofire: process 1 asked the ipv6 side, 56 byte(s)", true),
        // And the two transports over IPv6: a datagram and a
        // stream, both to this machine's own link-local address,
        // both through the receive path.  The lines above prove the
        // answering paths; these prove a datagram and a segment
        // carry over IPv6 at all, which nothing else here does.
        (
            "protofire: ipv6 udp received 10 byte(s) from this machine",
            true,
        ),
        // And the reassembly: a datagram split the way a
        // shrinking path splits one, put back together through the
        // demux, and read whole.  Without it a fragment is a
        // datagram dropped in pieces, which no line here shows.
        ("protofire: fragments reassembled 20 byte(s), intact", true),
        ("protofire: dhcp leased ", false),
        ("protofire: slaac configured ", false),
        // The other half of the same advertisement: its source is a
        // default router, and an address off this link is asked for
        // through it rather than sent to its own solicited-node
        // group.
        (
            "protofire: ipv6 route via fe80:0000:0000:0000:5055:0aff:fe00:0202, ",
            false,
        ),
        (
            "protofire: ipv6 tcp echoed 2 byte(s) of 2, round trip",
            true,
        ),
        // The cache, for the reason the x86_64 list states: the
        // answer is kept, and the second ask reads it back.
        ("protofire: arp cache holds ", false),
        (
            "protofire: arp cache answered 10.0.2.2 again without the wire",
            true,
        ),
        // The ping, for the reason the x86_64 list states: the
        // reply is a packet another machine built, matched
        // against what the request sent.
        ("protofire: icmp echo reply from 10.0.2.2, ", false),
        // The datagram, for the same reason: the refusal names
        // the port this stack sent from, out of the original
        // datagram the error carries.
        ("protofire: udp sent from port 40000, refused by ", false),
        // The exchange, for the reason the x86_64 list states:
        // the bind, the fork, the child's send, and the receive
        // that answers it, each line naming what only a
        // delivered datagram could have carried.
        ("protofire: process 1 bound port 8612 as descriptor ", false),
        (
            "protofire: process 7 sent 9 byte(s) to 10.0.2.15 port 8612",
            true,
        ),
        (
            "protofire: process 1 received 9 byte(s) from 10.0.2.15 port 8613",
            true,
        ),
        // The stream, for the reason the x86_64 list states:
        // the exchange is loopback, and the echo's exact length
        // is what a dropped byte could not say.
        ("protofire: tcp connected, listener ", false),
        ("protofire: tcp echoed 9 byte(s) of 9, round trip", true),
        ("protofire: tcp closed, both ends held in time wait", true),
        // The recovery: a segment the probe refuses to deliver,
        // and the retransmission that puts it back.  The same line
        // the other machines gate on, for the same reason: no wire
        // this gate boots loses a frame, so this is the only one
        // that can tell a stack with a queue from one without.
        (
            "protofire: tcp recovered 1 attempt(s), 12 byte(s), intact",
            true,
        ),
        // A program setting and reading back the machine's name,
        // from ring 3: the pair of calls a program can make about
        // this machine and cannot see any other way.  The status is
        // exact, because the call answering anything else is the
        // one that says it was not wired.
        ("protofire: process 1 set the machine's name, 0", true),
        // A socket's two ends, read back by the program that owns
        // it.  The own end is exact: the port it listened on and
        // the address the boot's lease gave.  The peer's port is
        // the table's to choose, so that line is a prefix.
        ("protofire: process 1 socket is 10.0.2.15:9003", true),
        ("protofire: process 1 peer is 10.0.2.15:", false),
        // The reordering: a stream's two halves delivered the wrong
        // way round, which no wire this gate boots does on its own.
        // The held count is the cache taking the early half; the
        // byte count is the peer's own inbox once the gap closed.
        (
            "protofire: tcp reordered 1 held, 19 byte(s), in order",
            true,
        ),
        // The path's size: a fragmentation-needed report the probe
        // builds, because no wire this gate boots sends one, handed
        // to the demux a received frame goes through.  The two
        // numbers are the stream's segment size before and after,
        // so a stack that read the report and did nothing with it
        // prints the same number twice.
        (
            "protofire: path mtu 1460 -> 536, the report reached the stream",
            true,
        ),
        // The IPv6 half, and the layout difference that makes it a
        // separate exchange: a packet-too-big report's MTU word
        // takes the four bytes an IPv4 error leaves unused, so the
        // quotation starts eight bytes in.
        (
            "protofire: path mtu6 1460 -> 1220, the report reached the stream",
            true,
        ),
        // The window: a stream's buffer filled with one segment and
        // a byte past it refused.  No exchange this gate runs
        // carries enough bytes for a shrinking window to differ
        // from a constant one, which is why this is its own
        // exchange.
        (
            "protofire: window 8192 -> 0, and a byte past it was refused",
            true,
        ),
        // The window the peer advertises: a bare acknowledgement
        // states a full buffer, a write carries nothing, and the
        // same write carries nine bytes once the peer reopens.
        (
            "protofire: peer window 8192 -> 0 -> 9, the peer's window bounded the write",
            true,
        ),
        // The socket options, from ring 3.
        ("protofire: process 1 set socket option 5 answered 0", true),
        ("protofire: process 1 read socket option 5 answered 8", true),
        ("protofire: process 1 set socket option 1 refused", true),
        (
            "protofire: options window 8192 -> 1000, congestion 14600 -> 4380, both options moved what they govern",
            true,
        ),
        (
            "protofire: local socket 5 byte(s) forward, 6 back, both ways through one name",
            true,
        ),
        (
            "protofire: raw socket sent 10 byte(s) as protocol 253, and received 10 from this machine",
            true,
        ),
        (
            "protofire: filter dropped the datagram under a rule: yes, delivered it once removed: yes, and an outbound rule kept a frame off the card: yes",
            true,
        ),
        (
            "protofire: multicast forwarded 1 frame(s), ttl 5 -> 4, payload intact",
            true,
        ),
        (
            "protofire: esp sealed 1, opened 1, the wire carried ciphertext, and the replay 0 byte(s)",
            true,
        ),
        ("protofire: dccp client open, carried 4 byte(s)", true),
        (
            "protofire: tls handshake finished verified yes, and carried 5 byte(s) under the application keys",
            true,
        ),
        (
            "protofire: frame data 8 byte(s) sent, 8 held, the headers stayed out of the stream",
            true,
        ),
        (
            "protofire: routes 1 -> 2, and the longer prefix chose 2",
            true,
        ),
        ("protofire: round trip ", false),
        ("protofire: the estimate moved with the measurement", true),
        (
            "protofire: process 1 bound the local name, descriptor ",
            false,
        ),
        (
            "protofire: process 9 connected to the local name, descriptor ",
            false,
        ),
        ("protofire: a local connect woke ", false),
        (
            "protofire: process 1 accepted a local connection as descriptor ",
            false,
        ),
        // The same two options, read back where they act: a receive
        // buffer is the window the connection advertises next, and
        // a send buffer is the congestion window it will not
        // exceed.
        (
            "protofire: options window 8192 -> 1000, congestion 14600 -> 4380, both options moved what they govern",
            true,
        ),
        (
            "protofire: local socket 5 byte(s) forward, 6 back, both ways through one name",
            true,
        ),
        (
            "protofire: raw socket sent 10 byte(s) as protocol 253, and received 10 from this machine",
            true,
        ),
        (
            "protofire: filter dropped the datagram under a rule: yes, delivered it once removed: yes, and an outbound rule kept a frame off the card: yes",
            true,
        ),
        (
            "protofire: multicast forwarded 1 frame(s), ttl 5 -> 4, payload intact",
            true,
        ),
        (
            "protofire: esp sealed 1, opened 1, the wire carried ciphertext, and the replay 0 byte(s)",
            true,
        ),
        ("protofire: dccp client open, carried 4 byte(s)", true),
        (
            "protofire: tls handshake finished verified yes, and carried 5 byte(s) under the application keys",
            true,
        ),
        (
            "protofire: frame data 8 byte(s) sent, 8 held, the headers stayed out of the stream",
            true,
        ),
        ("protofire: round trip ", false),
        ("protofire: the estimate moved with the measurement", true),
        (
            "protofire: process 1 bound the local name, descriptor ",
            false,
        ),
        (
            "protofire: process 9 connected to the local name, descriptor ",
            false,
        ),
        ("protofire: a local connect woke ", false),
        (
            "protofire: process 1 accepted a local connection as descriptor ",
            false,
        ),
        // The congestion window, on an exchange long enough to see
        // it move: ten acknowledgements grow it and a timeout
        // collapses it.  Every other boot exchange finishes before
        // the window matters.
        (
            "protofire: congestion 14600 -> 15240 -> 1460, grew and then collapsed",
            true,
        ),
        // The third of the lease's three states: a broadcast
        // request with no server named, which a server answers.  A
        // boot never reaches it on its own because a server's
        // default lease is a day.
        ("protofire: rebind sent, the wire answered", true),
        // The exchange, for the reason the x86_64 list states:
        // the child's exit status is the echo's first byte.
        (
            "protofire: process 1 listening on port 9003 as descriptor ",
            false,
        ),
        (
            "protofire: process 8 connected to 10.0.2.15 port 9003 as stream ",
            false,
        ),
        ("protofire: process 8 wrote 9 byte(s) to a stream", true),
        (
            "protofire: process 1 accepted a stream as descriptor ",
            false,
        ),
        ("protofire: process 1 read 9 byte(s) from a stream", true),
        ("protofire: process 1 wrote 9 byte(s) to a stream", true),
        ("protofire: process 8 read 9 byte(s) from a stream", true),
        // The stream exchange, from ring 3: the same two programs
        // the datagram exchange used.  The listen and the accept
        // are prefixes, the descriptor number is the table's, and
        // the connect, the two writes and the two reads are exact:
        // the lengths are the program's own constant, and the
        // child's exit status is the echo's first byte, which only
        // a completed round trip could have carried.
        (
            "protofire: process 1 listening on port 9003 as descriptor ",
            false,
        ),
        (
            "protofire: process 8 connected to 10.0.2.15 port 9003 as stream ",
            false,
        ),
        ("protofire: process 8 wrote 9 byte(s) to a stream", true),
        (
            "protofire: process 1 accepted a stream as descriptor ",
            false,
        ),
        ("protofire: process 1 read 9 byte(s) from a stream", true),
        ("protofire: process 1 wrote 9 byte(s) to a stream", true),
        ("protofire: process 8 read 9 byte(s) from a stream", true),
        ("protofire: virtio-blk wrote and read back sector ", false),
        // The negotiated flush bit.  Its absence was invisible
        // until a `Fsync` took seconds and failed, so the line is
        // what turns "the driver asked" into "the device answered".
        ("protofire: virtio-blk negotiated flush=", false),
        (
            "protofire: namespace: pyrofs on / (protofire), tmpfs on /tmp (memory), iso9660 on /cdrom (bootdisc), btrfs on /btrfs (protofire-btrfs), procfs on /proc (/dev/protofire-procfs), servicefs on /service (/dev/protofire-servicefs), devfs on /dev (/dev/protofire-devfs), tmpfs on /dev/media (memory)",
            true,
        ),
        // The three synthetic filesystems: system state exposed as
        // files. Each line is a read **through its own mount**, so
        // a view that mounted and answered nothing would fail here.
        // `/proc/version` is asserted against the bytes the build
        // defines, which is the one node whose content is a
        // constant; the counts are prefixes because what they count
        // is the machine's (four block devices on x86_64, one
        // elsewhere).
        ("protofire: /proc/version reads back from the kernel", true),
        // RFC 0029: the other synthetic nodes are checked against a fact
        // from outside the view that serves them, not against themselves.
        ("protofire: /proc/uptime reads a tick count", true),
        ("protofire: /proc/processes reads the task count", true),
        ("protofire: /service/clock/state reads frozen", true),
        ("protofire: /dev mode reads a known value", true),
        // The same view through the ring-3 path, which is the
        // registry's lock rather than the direct node read.
        ("protofire: /proc/mounts read from ring 3", true),
        (
            "protofire: /btrfs/greeting.txt reads back what the boot wrote through the volume it built",
            true,
        ),
        (
            "protofire: /cdrom/README.TXT reads back from the disc",
            true,
        ),
        (
            "protofire: filesystem mounted and read /greeting.txt through syscall open/read/close, label ",
            false,
        ),
    ]
}
