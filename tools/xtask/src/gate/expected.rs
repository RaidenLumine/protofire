//! tools/xtask/src/gate/expected.rs
//!
//! What each machine's boot must print.
//!
//! The lists answer the gate's questions: did the boot reach a step, do
//! fragments appear on one line, must a line appear twice, must a count be
//! above zero, and what must never appear.  They are methods on `Machine`
//! rather than a table in a shell script so a host test can call one and
//! hand it a log that does not contain the line.
//!
//! ## Where the required lines live
//!
//! `required_lines` is almost all of what this module holds, and it splits by
//! machine rather than by anything else: one image's list is the answer to
//! "did this boot reach every step", which is a question about one machine.
//! The three submodules below own one machine each.  The doc comments around
//! each arm stay here rather than travelling with the lines, because they are
//! about the **choice** -- what this machine's tree names, what a line proves
//! that another would not -- and a reader deciding whether to change a list
//! wants the argument beside the dispatch.
//!
//! The other five lists stay here too, and not for their size: their arms do
//! not split the same way.  `repeated_lines` gives x86_64 a list of its own
//! and the other three a shared one, while `absent_lines` does the opposite,
//! so splitting per machine would write some of them out twice and a reader
//! changing one would have to find the copies.

mod required;

use crate::build::SystestSuite;
use crate::machine::Machine;

impl Machine {
    /// Fragments that have to appear on **one** line, together.
    ///
    /// A separate list from [`Machine::required_lines`] because it answers a
    /// question neither of the other two can: a line that names the fork's two
    /// answers is one fact, and two separate prefix checks would pass on two
    /// lines that said different things.
    pub(crate) fn paired_lines(self) -> &'static [&'static [&'static str]] {
        match self {
            Self::X8664 | Self::Aarch64 => &[
                // The exec'd process exits with the **first byte of the file
                // it read**, `t`, 116, of "the quick brown pyrofox", and the
                // forked child dies by its own bad write, with the kernel's
                // fault status.  The fragments carry their trailing commas on
                // purpose: `1 -> 1` is a *substring* of `1 -> 116`, and a
                // fragment check that matched prefixes would have passed this
                // pair on the old status unchanged.  The comma is the value's
                // boundary.
                // The reader waits for the writer **by pid** and exits with
                // that process's status.  `3 -> 0` is the writer's, so a wait
                // that answered about another process prints a different
                // number here, which is what the unnamed `WaitProcess` could
                // do, answering with the forked child's `139`.
                // The fourteenth process is the timer exercise's reader, and
                // `89` is the mark it exits with when its read answered: one
                // expiry, taken once.  A boot where the reader never woke
                // prints a different fourteenth status or none at all.
                // The fifteenth is the signalfd exercise's reader, and `91`
                // is its mark: the record it took named the signal that was
                // sent and carried the payload it was sent with.  The
                // sixteenth is the epoll exercise's reader, and `92` is its
                // mark: one ready descriptor named by its data word, then a
                // deadline answered with zero.
                &[
                    "exit statuses 1 -> 116,",
                    "2 -> 0,",
                    "3 -> 0,",
                    "4 -> 139,",
                    "14 -> 89,",
                    "15 -> 91,",
                    "16 -> 92,",
                    "17 -> 93,",
                    "18 -> 94,",
                    "19 -> 95,",
                    "20 -> 0,",
                    "21 -> 96",
                ],
                // The fault handler was told the **direction** of the fault it
                // answered.  The pair is one line: the handler's own report
                // plus the direction the machine computed, which the kernel
                // used to replace with a constant zero.  A read would print
                // `, a read` on the same line, so this is the one assertion
                // that can tell the two apart.
                &[" handled its own fault at ", ", a write"],
                // A task was placed on a CPU other than the one it last ran
                // on.  The line names the move when there was one, and **there
                // is not always one**: placement depends on which CPU reaches
                // the queue first, and two boots in twenty never move a task at
                // all.  A gate that required the named move failed on those, so
                // the fact this checks is the count's own line, the record
                // ran, rather than that the boot happened to place a task
                // twice.  `required_lines` carries the prefix.
                //
                // The frame pool's self-check.  x86's required row is only a
                // prefix, because its counts follow what the machine reports;
                // without the outcome a boot that printed `pool check FAILED`
                // passed.  aarch64 pins the whole line already, so this is
                // redundant there.
                &["protofire: frame pool ", ", pool check ok"],
                // SLAAC's required row is a prefix that both failure
                // branches share: "configured nothing" and an address that
                // is not the identifier this MAC makes.  The tail is the
                // claim status.md reads, so require it on the same line
                // and refuse the two failures below.
                &["protofire: slaac configured ", " from its router's prefix"],
            ],
            Self::Riscv64 => &[
                // The reader waits for the writer **by pid** and exits with
                // that process's status.  `3 -> 0` is the writer's, so a wait
                // that answered about another process prints a different
                // number here, which is what the unnamed `WaitProcess` could
                // do, answering with the forked child's `139`.
                // The fourteenth process is the timer exercise's reader, and
                // `89` is the mark it exits with when its read answered: one
                // expiry, taken once.  A boot where the reader never woke
                // prints a different fourteenth status or none at all.
                // The fifteenth is the signalfd exercise's reader, and `91`
                // is its mark: the record it took named the signal that was
                // sent and carried the payload it was sent with.  The
                // sixteenth is the epoll exercise's reader, and `92` is its
                // mark: one ready descriptor named by its data word, then a
                // deadline answered with zero.
                &[
                    "exit statuses 1 -> 116,",
                    "2 -> 0,",
                    "3 -> 0,",
                    "4 -> 139,",
                    "14 -> 89,",
                    "15 -> 91,",
                    "16 -> 92,",
                    "17 -> 93,",
                    "18 -> 94,",
                    "19 -> 95,",
                    "20 -> 0,",
                    "21 -> 96",
                ],
                // The fault handler was told the **direction** of the fault it
                // answered.  The pair is one line: the handler's own report
                // plus the direction the machine computed, which the kernel
                // used to replace with a constant zero.  A read would print
                // `, a read` on the same line, so this is the one assertion
                // that can tell the two apart.
                &[" handled its own fault at ", ", a write"],
                // The second CPU, on one line: the slot the kernel numbered it
                // with, the hart the machine named, that it takes its own
                // interrupts, and the interrupt this boot aimed at it.
                //
                // The hart id is **not** asserted.  Which hart the firmware
                // cold-boots is the firmware's choice, and QEMU alternates
                // between 0 and 1: a boot where it chose 1 printed
                // `cpu 0 id 1` and `cpu 1 id 0`, both correct, and a gate that
                // required `id 1` failed on it once in forty.  What is
                // invariant is the slot the kernel numbered: a started CPU is
                // slot 1, and it is ticking and has taken an interrupt.
                &["cpu 1 id ", ", ticking, "],
                // The started hart said so on a line that names it and says it
                // is online.  A hart that did not come up prints `hart N did
                // not come up` on the same prefix, which carries no ` online`,
                // so the pair is what separates a start from a failure rather
                // than the prefix alone.
                &["hart ", " online"],
                // The external controller, programmed rather than named: the
                // context this hart claims through, the tree's source count the
                // driver used, and the hart line it reaches this hart on.  The
                // context **number** is the consumer's position in the tree and
                // follows the hart firmware cold-booted, so it is not asserted
                //, see `required_lines`.  What the pair holds still is that
                // the count is the tree's and the line is on: a boot whose PLIC
                // was named and never programmed prints `hart line off`, and a
                // driver that read the wrong node prints a different count.
                &[
                    "external controller at 0xc000000, context ",
                    ", 95 source(s), hart line on",
                ],
                &["protofire: slaac configured ", " from its router's prefix"],
            ],
            // The AIA machine: the same kernel on a tree that names an APLIC
            // and an IMSIC.  The first three pairs are the same facts as the
            // PLIC machine's, the programs, the second CPU and the hart, and
            // the rest is what only this machine prints.
            Self::Riscv64Aia => &[
                &[
                    "exit statuses 1 -> 116,",
                    "2 -> 0,",
                    "3 -> 0,",
                    "4 -> 139,",
                    "14 -> 89,",
                    "15 -> 91,",
                    "16 -> 92,",
                    "17 -> 93,",
                    "18 -> 94,",
                    "19 -> 95,",
                    "20 -> 0,",
                    "21 -> 96",
                ],
                // The fault handler was told the **direction** of the fault it
                // answered.  The pair is one line: the handler's own report
                // plus the direction the machine computed, which the kernel
                // used to replace with a constant zero.  A read would print
                // `, a read` on the same line, so this is the one assertion
                // that can tell the two apart.
                &[" handled its own fault at ", ", a write"],
                &["cpu 1 id ", ", ticking, "],
                &["hart ", " online"],
                // The controller is the **IMSIC**, because that is what claims
                // a message: an APLIC in message mode delivers into a hart's
                // file, and the file's claim is the one that answers.  The
                // count is the tree's `riscv,num-ids`; the base and the hart's
                // file index follow the firmware's cold-boot choice, for the
                // reason the PLIC machine's context number is not asserted.
                &[", 255 source(s), hart line on"],
                // The IMSIC's geometry and its self-test, together: the stride
                // is the tree's own arithmetic, the window divided by the
                // `interrupts-extended` pairs, and the identity proves the
                // message path with no device attached.
                // The failure branch prints ` NOT delivered and claimed`,
                // which **contains** `delivered and claimed`, so this pair
                // alone cannot tell the two apart, and `absent_lines` is what
                // refuses the failure text on this machine.
                &[
                    "imsic at 0x28000000, stride ",
                    "hart file ",
                    " identit(ies), self-test identity ",
                    " delivered and claimed",
                ],
                // The APLIC's domain is locked in message mode, so the
                // console's wired source is an identity in the file.
                &[
                    "the aplic is in message mode; wired source ",
                    " delivers as its own imsic identity",
                ],
                // A device's queue mapped to a message, on a machine that can
                // take one.  The page follows the cold-boot hart; the identity
                // and the vector are the boot's choice and are read back from
                // the device before this line is printed.
                &[
                    "block message wired to imsic page ",
                    ", identity ",
                    ", vector ",
                ],
                &["protofire: slaac configured ", " from its router's prefix"],
            ],
        }
    }

    /// The rows a riscv64 machine's **own tree** produces.
    ///
    /// Everything above this is shared: both machines hand off through the same
    /// firmware, build the same table, start the same second hart and run the
    /// same programs.  What differs is the controller their trees name, and
    /// that is what these two lists hold, the PLIC machine's window and the
    /// one console interrupt a line delivers, or the AIA machine's IMSIC, its
    /// message-mode APLIC and the device message it takes.
    pub(crate) fn controller_rows(self) -> &'static [(&'static str, bool)] {
        match self {
            Self::Riscv64Aia => &[
                // The IMSIC, enabled and **self-tested**: the geometry the tree
                // states, and a message written to this hart's own page and
                // claimed back.  The hart-file index and the identity follow
                // the firmware's choice of cold-boot hart, so neither is
                // asserted, `paired_lines` holds the shape.
                ("protofire: imsic at 0x28000000, stride ", false),
                // The APLIC is locked in message mode here, so a wired source
                // becomes an identity in the file rather than a line.  This is
                // the line that says the kernel noticed which mode it has,
                // instead of programming a direct-delivery domain that does not
                // exist on this machine.
                (
                    "protofire: the aplic is in message mode; wired source ",
                    false,
                ),
                // A real device's message, wired end to end: the page, the
                // identity and the vector.  The page follows the hart the
                // firmware cold-booted, so it is a prefix.
                ("protofire: block message wired to imsic page ", false),
                // The console's own message, delivered through the APLIC and
                // claimed as its source's identity.  This is the end of the
                // message path: a source the tree named, an APLIC that turned
                // its wire into a message, a file that delivered it, and a
                // trap that acknowledged the UART and counted it.
                //
                // The count is one because the boot asks for exactly one
                // transmit interrupt and then silences the device, the same
                // shape the PLIC machine's line has, reached by a different
                // mechanism.  A boot whose `sourcecfg`/`target` writes are off
                // by one source delivers identity 9 to a kernel waiting on 10
                // and prints zero here; measured, that is what this machine did
                // before the fix.
                ("protofire: console interrupt(s) taken = 1", true),
            ],
            Self::Riscv64 => &[
                // The external controller, initialized rather than merely
                // named: base, the context this hart claims through, the
                // machine's source count, and the hart line the PLIC reaches
                // it on.  A tree that named the window and a driver that did
                // not program it would print the first three and "off".
                //
                // The context number is **not** asserted, for the reason the
                // hart id is not: it is the consumer's position in the tree's
                // `interrupts-extended`, S-mode on hart N is context `2N+1`,
                // and which hart firmware cold-boots is the firmware's choice.
                // A boot whose firmware picked hart 1 printed `context 3`, and
                // a gate requiring `context 1` failed on it, three boots in
                // fifteen, with the controller programmed and the line taken.
                // What is invariant is the shape, and `paired_lines` carries
                // it.
                (
                    "protofire: external controller at 0xc000000, context ",
                    false,
                ),
                // A real device's interrupt, claimed and taken, not merely a
                // controller that was programmed: the console's UART is source
                // 10, and the count is one because the boot asks it for exactly
                // one interrupt and then silences the device.
                (
                    "protofire: console source 10 enabled at the controller",
                    true,
                ),
                ("protofire: console interrupt(s) taken = 1", true),
            ],
            _ => &[],
        }
    }

    /// Text that must **not** appear anywhere in the log.
    ///
    /// The complement of a required line, and it exists because a failure text
    /// can contain its own success text: the IMSIC self-test prints
    /// ` delivered and claimed` when it worked and ` NOT delivered and claimed`
    /// when it did not, so a required fragment cannot tell them apart.
    /// Measured, deleting the claim from the success path left the required
    /// pair matching the failure line, and the gate stayed green.
    pub(crate) fn absent_lines(self) -> &'static [&'static str] {
        match self {
            Self::X8664 | Self::Aarch64 | Self::Riscv64 => &[
                // The two ways SLAAC can fail while the required prefix still
                // matches: no global address at all, and an address whose
                // identifier does not follow from this interface's MAC.
                "slaac configured nothing",
                "which is not the identifier this mac makes",
                // A fault with no process to charge it to: a CPU returned to a
                // program it no longer held, with the kernel's root installed.
                // The boot goes on to its end, so only this keeps it out.
                "protofire: process 0 died from a fault",
            ],
            Self::Riscv64Aia => &[
                // The same two SLAAC failures as the other machines: this
                // tree still runs the address probe, so the same prefix
                // would otherwise pass on either of them.
                "slaac configured nothing",
                "which is not the identifier this mac makes",
                "NOT delivered and claimed",
                "protofire: process 0 died from a fault",
                // A delivery nobody claimed is silenced by the trap path, and
                // on this machine that means a wired source or a message
                // identity the boot did not expect.  The line is not fatal, so
                // only a check keeps it out of a green boot.
                "unhandled external interrupt",
            ],
        }
    }

    /// Lines whose tail is a count that has to be **above zero**.
    ///
    /// A fourth question, and the one this tree's device messages needed: "the
    /// line appeared with a number" passes on `= 0`, which is exactly what a
    /// wiring that armed every register and took nothing prints.  The count
    /// itself cannot be asserted, an IMSIC file holds one pending bit per
    /// identity, so completions arriving before the first is claimed collapse
    /// into one trap, so the claim is the one the mechanism makes: at least
    /// one device message reached a handler.
    ///
    /// The synthetic filesystems' two counts are here for the same reason and
    /// a different one: a view that mounted and listed nothing prints
    /// `lists 0 service(s)` and `lists 0 device(s)`, which a prefix match
    /// accepts.  Measured: emptying `/dev`'s listing left the gate green until
    /// these lines moved out of `required_lines` and into this list, because
    /// the only thing a prefix asserts is that the line was printed.
    ///
    /// The timer's movement is here for the same reason the status page calls
    /// it a proof: `timer counter 0 ticks apart` was never required, so a
    /// counter that never advanced passed every boot.
    pub(crate) fn nonzero_lines(self) -> &'static [&'static str] {
        match self {
            // The placement rule's preferred arm is a count, not a word:
            // `task placings home 0` satisfies the required prefix, while the
            // status page reads a dozen or more as the rule actually running.
            Self::X8664 | Self::Aarch64 | Self::Riscv64 => &[
                "protofire: /service lists ",
                "protofire: /dev lists ",
                "protofire: task placings home ",
                "protofire: timer counter ",
            ],
            // The two devices' messages.  The block device's line is the one a
            // boot whose wiring ran before the driver's reset prints as `= 0`,
            // which is the defect this gate exists to catch.  The card's is
            // the second identity in the same table: two devices, two bits in
            // the file, two handlers, and each count is its own, a boot that
            // took one device's message and not the other's fails here rather
            // than passing on a total.
            Self::Riscv64Aia => &[
                "protofire: block completion message(s) taken = ",
                "protofire: network message(s) taken = ",
                "protofire: /service lists ",
                "protofire: /dev lists ",
                "protofire: timer counter ",
            ],
        }
    }

    /// Counters whose value has to stay in a calibrated range.
    ///
    /// A nonzero row answers whether a step ran; it cannot see a count that
    /// drifted by an order of magnitude. RFC 0029 adds a range only after
    /// five boots of the same machine stayed inside it, with at least
    /// twenty percent headroom on each side of the observed values. The
    /// ranges are per machine because a frame pool and a device list are
    /// properties of the image, not of the gate.
    pub(crate) fn baseline_rows(self) -> &'static [(&'static str, usize, usize)] {
        match self {
            Self::X8664 => &[
                ("protofire: frame pool ", 104_857, 157_287),
                ("protofire: services installed = ", 1, 3),
                ("protofire: /service lists ", 1, 3),
                ("protofire: /dev lists ", 4, 6),
            ],
            _ => &[
                ("protofire: frame pool ", 13_107, 19_661),
                ("protofire: services installed = ", 1, 3),
                ("protofire: /service lists ", 1, 3),
                ("protofire: /dev lists ", 1, 3),
            ],
        }
    }

    /// Lines the log has to contain more than once, and how many.
    ///
    /// A separate list from [`Machine::required_lines`] because it answers a
    /// different question: that one asks "did the boot reach this step", and
    /// this one asks "did it reach it again after sleeping".  One program's
    /// `Write` appears twice in its image, and a boot that never woke prints
    /// it once.
    pub(crate) fn repeated_lines(self) -> &'static [(&'static str, usize)] {
        match self {
            Self::X8664 => &[
                (" says hello", 6),
                // The prompt, once per line the shell reads: one before the
                // stray `a`, and one after every line the host submits, seven
                // of them, plus the one before the read that times the shell
                // out, and one from the second shell before it finds no key.
                // A count and not a presence, because a prompt that printed
                // once and never again would be a decoration rather than the
                // shell saying it is ready: the count is what says every line
                // began with one.  The prompt is written with a trailing
                // space, which the line matcher trims, so the fragment is the
                // dollar alone.
                ("$", 8),
                // History, counted.  `echo rematch` runs once, `pwd` runs
                // after it, and `up up ret` walks back two entries and runs
                // the first again -- so `rematch` on the console twice is the
                // walk's own evidence, and a shell without a history prints
                // it once.
                ("rematch", 2),
                // The device behind the trait: the exercise opens `block`
                // twice, two handles over one service, and a count is what
                // says both opens reached the table.
                ("protofire: service handle opened for \"block\"", 2),
            ],
            Self::Aarch64 | Self::Riscv64 | Self::Riscv64Aia => &[
                (" says hello", 6),
                ("protofire: service handle opened for \"block\"", 2),
            ],
        }
    }

    /// The lines this machine's boot has to print, in order.
    ///
    /// The first names the loader: a PVH boot and a multiboot2 boot are
    /// different code paths through the same function, so a mismatch is a real
    /// difference rather than a wording preference.
    ///
    /// The second names the page table the kernel built.  The boot assembly
    /// maps four gigabytes identity with 2 MiB pages, every one writable and
    /// cached; this is the kernel's own table, with a 4 KiB granule and a
    /// permission per region.  Reaching the heap line means the swap did not
    /// lose any address the boot was still using.
    ///
    /// The third names the interrupt table, and says the flag is on.  A boot
    /// that installed a table and never enabled interrupts has never taken one,
    /// and the machine's first tick would then be a fault nobody saw; enabling
    /// the flag and staying up is what says the delivery path works.
    ///
    /// The fourth is the heap's own bounds.  It is here rather than treated as
    /// a log line because reaching it means `bounds()` ran, which is what makes
    /// the allocator lay out its free lists, a boot that printed the first
    /// line and stopped before the second has a loader but no heap.  The
    /// address itself is not asserted: it moves with the image, and the gate
    /// is that the line is there, not where it points.
    ///
    /// The fifth names where the block device came from.  The boot falls back
    /// to its in-memory image when the bus has no disk, so "the filesystem
    /// mounted" alone would pass on a machine where the driver never ran;
    /// `virtio-blk on pci` is the line that says it did.
    ///
    /// The sixth names every mounted filesystem and the prefix it owns, and
    /// the seventh is the disc's file read back.  The disc is the one
    /// filesystem the boot cannot have written, so bytes coming out of it came
    /// from the image, which is why it is the line that proves the namespace
    /// rather than the mounts.  The filesystem line also names the three
    /// syscalls the read went through: a boot that read the file by calling
    /// the filesystem directly printed the same bytes and the same label, and
    /// the words `through syscall open/read/close` are the whole claim.
    pub(crate) fn required_lines(self) -> &'static [(&'static str, bool)] {
        match self {
            Self::X8664 => required::x86_64::lines(),
            // The device-tree machine takes the same path, minus the disk: it
            // has no virtio-mmio driver yet, so the boot falls back to its
            // in-memory image and the `block device from` line names that.
            //
            // The interrupt line is required here for the same reason it is
            // required on x86_64, but on this machine it is a stronger claim.
            // `install_interrupt_table` raises a supervisor call after writing
            // `VBAR_EL1` and answers `true` only if it arrived at the entry it
            // should have and returned, so the line means the save/restore
            // path and the vector numbering were both executed.  A machine
            // that reported `false` here printed that instead, and the gate
            // refused it: this is the line that would have caught the boot that
            // stopped after the heap.
            Self::Aarch64 => required::aarch64::lines(),
            // The OpenSBI machine, at the same milestones as the other two:
            // the tree parsed, the kernel's own table installed, the frame
            // pool exercised, the interrupt path proven by a line the machine
            // raised itself, a timer the firmware owns the deadline of, and
            // three programs at U-mode, one asleep, one blocked on a pipe,
            // one writing to it.  The pool's count is exact for the same
            // reason aarch64's is, the numbers are fixed by the machine's
            // memory and the linker's span, so a shape-check would accept a
            // `pool check FAILED` tail.
            // Both riscv64 machines, and the list is the rows **both** print.
            // What each machine's tree names is in `controller_rows`, which the
            // check walks after this one: a slice cannot be appended at compile
            // time, and a second copy of sixty rows would be two lists that
            // have to agree.
            Self::Riscv64 | Self::Riscv64Aia => required::riscv64::lines(),
        }
    }

    /// The cases a load boot must run to a verdict, by name.
    ///
    /// All four machines run the same load program, so the list is shared; it
    /// stays a method on `Machine` so a machine that cannot run one of the
    /// cases can later name a shorter list without changing the matcher.  The
    /// expected count is the list's length, and `check_cases` rejects a boot
    /// whose summary reports fewer (a case was dropped) or more (a case
    /// appeared that the gate did not name).
    pub(crate) fn timed_cases(self) -> &'static [&'static str] {
        let _ = self;
        &["fork-wait", "file-roundtrip", "path-walk", "alloc-churn"]
    }

    /// The cases a system-test boot must run to a verdict, by suite.
    ///
    /// All four machines run the same program and the same suite file, so
    /// each list is shared; it stays a method on `Machine` for the reason
    /// `timed_cases` does.  The quick list is what p2 boots; the full list is
    /// the quick cases plus the heavier ones p3 runs.
    pub(crate) fn systest_cases(self, suite: SystestSuite) -> &'static [&'static str] {
        let _ = self;
        const QUICK: &[&str] = &[
            "process-lifecycle",
            "wait-scope",
            "wait-order",
            "orphan-reap",
            "file-roundtrip",
            "dir-roundtrip",
            "ipc-roundtrip",
            "error-arguments",
            "metadata-records",
            "signal-terminates",
            "kill-releases-a-writer",
            "thread-lifecycle",
            "query-wait-reason",
            "query-zombie-and-threads",
            "query-name",
            "mailbox-exit",
            "close-and-epoll",
            "signal-process",
            "cow-fork-thread",
        ];
        const FULL: &[&str] = &[
            "process-lifecycle",
            "wait-scope",
            "wait-order",
            "orphan-reap",
            "file-roundtrip",
            "dir-roundtrip",
            "ipc-roundtrip",
            "error-arguments",
            "metadata-records",
            "signal-terminates",
            "kill-releases-a-writer",
            "thread-lifecycle",
            "query-wait-reason",
            "query-zombie-and-threads",
            "query-name",
            "mailbox-exit",
            "close-and-epoll",
            "signal-process",
            "cow-fork-thread",
            "process-table-limit",
            "many-files",
            "large-write",
            "thread-churn",
            "stack-guard",
            "identity-drop",
        ];
        match suite {
            SystestSuite::Quick => QUICK,
            SystestSuite::Full => FULL,
        }
    }
}
