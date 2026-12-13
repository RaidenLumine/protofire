# Roadmap

What the tree can do, what it cannot, and which gap blocks which.  This file
exists because the answer was being re-derived by hand every time somebody asked
"what is left", and a number found by hand is a number that will be wrong the
next time it is asked.

`docs/status.md` is the per-machine census: what runs, on which machine, with
the boot line that proves it.  This file is the other axis, what is missing,
and in what order the missing pieces depend on each other.  When a level
lands, its evidence moves to the census and this file keeps only the state
and the decision the level turned on.

## Where the levels stand

- Level 1, memory: **done**.
- Level 2, the filesystem interface: **done**.
- Level 3, the process model: **done**.
- Level 4, time and randomness: **done**.
- Level 5, the network: **done**.
- Level 6, the filesystems: **done**.  All ten formats moved and all ten write.
  The four that were readers write in the scopes
  [RFC 0009](rfcs/0009-let-erofs-write-on-the-volumes-it-can-read.md) through
  [RFC 0017](rfcs/0017-let-the-volume-a-boot-builds-take-a-write.md) decided,
  and Btrfs's whole project closed.
- Level 7, the drivers: **done but for two placeholders**.  VIRGL has no machine
  to prove; `e1000` and `sound` are reserved, not blocked.
- Level 7.5, the defects a contributor found: **done**, every one closed with a
  test that fails without the fix.
- Level 8, the mechanisms the numbers name: **done but for two gaps**:
  introspection seven of nine per
  [RFC 0007](rfcs/0007-give-the-kernel-a-log-ring-and-a-call-that-reads-it.md),
  io_uring refused; the remaining refusals are named under "Decisions not to".
- Level 9, the programs: **done**.
- Level 10, the device model: **done for this tree**.  A handle opens, submits
  and moves per
  [RFC 0005](rfcs/0005-let-a-program-give-a-handle-to-another-process.md), the
  boot's block device is behind the trait per
  [RFC 0006](rfcs/0006-put-a-device-behind-the-service-trait.md), and the
  narrowing both named is
  [RFC 0008](rfcs/0008-narrow-a-handle-before-it-is-given-away.md).

The one line to read if reading one line: **every level is done, nothing in
them is left to build, and the two gaps Level 8 still shows are decisions not
to**.  `Ptrace` needs a debugger interface, `Seccomp` a filter, and io_uring a
second way to do what every call above already does; the rest of the refusals
are a hardware interface this tree has no machine for and a package format it
does not have.  The last piece of work these levels named -- Btrfs's checksum
tree -- closed through RFC 0013 to RFC 0017: the update, the allocator, the
four-leaf transaction, a `write` that serves it, and a boot that builds a
writable volume, mounts it at `/btrfs`, writes through it and reads the write
back.

**That is the levels, and it is not the whole of the old tree.**  The old
kernel carried modules this tree has no counterpart for; "every level is done"
does not mean the old tree was fully migrated.  Their names are the list in
`scripts/check-absent-list.sh`, and the gate refuses a tree that implements one
while still calling it absent.

## The measurement, and when it was taken

Everything below is measured, not remembered.  The counts are cheap to re-take:

```sh
# Which syscall numbers are served: a branch in `process/`, or a registry entry.
# Both halves are needed for different calls, so the set is their union, and
# the sort is byte order because `comm` requires both sides in the same one.
grep -rhoE 'SyscallNumber::\w+' kernel/src/process/ kernel/src/boot.rs \
  | sed 's/.*:://' | LC_ALL=C sort -u > /tmp/served.txt

# The ABI's own list, in the same order, so `comm` can compare them.
grep -oE '^[[:space:]]{4}[A-Z][A-Za-z0-9]*[[:space:]]*=[[:space:]]*[0-9]+' \
  abi/src/number.rs | sed 's/[[:space:]]*=.*//; s/^[[:space:]]*//' \
  | LC_ALL=C sort -u > /tmp/declared.txt

echo "declared $(wc -l < /tmp/declared.txt)"
echo "served   $(comm -12 /tmp/served.txt /tmp/declared.txt | wc -l)"
echo "missing  $(comm -13 /tmp/served.txt /tmp/declared.txt | wc -l)"

# Crate sizes and layers
grep -E '^[0-9]+ ' scripts/layering.txt
```

Four machines boot, and **every number the ABI declares has a branch**.  That
is what the census command above answers, and it is the answer to take from the
command rather than from this page: the numbers were 109 before shared memory
landed and 102 before that, and the drift is why this paragraph names its
command and states no count.  A count written here has been wrong three times.

**A branch is not a service, and this paragraph says which is which.**  Some
numbers have a branch that answers `NotImplemented` by name, because this build
has no meaning for them: `Ptrace`, `Seccomp`,
`IoUringSetup`, `IoUringEnter`, `AppId`, `AppVersion`, `ManifestPath`,
`CompactMemory`, `Mlock`, `Munlock`, `Madvise`, `RestartSyscall`,
`RepairVolume`, `FuseMount`, the seven 3D `Gpu*` calls, `CpufreqSet`,
`CpufreqSetGovernor`, `CpufreqGetTemp` and `InstallPackage`.  `KernelLog`
was on this list until RFC 0007 gave it a ring to read.  The list is written
here rather than derived, because a script that guessed which branches refuse
was measured doing it wrong: a first attempt reported `GetPid`, `Sleep` and
`AcceptTcp` as refusals, all three of which serve.  **The list above is the
claim, and it is not tallied**: how many serve and how many refuse is the
census command's answer, taken on the day it is asked.

A refusal is a decision, and what makes it one is the comment beside it: the
family comment says which mechanism is missing, and a later commit that turned
the refusal into a success without that mechanism would be a call answering
about work nothing did.  Each refusal is also asserted by a boot -- the
exercises that call one and require an error -- so the list has evidence
behind it rather than only prose.  What it does **not** have is a mechanical
count: a script that guessed which branches refuse was measured doing it
wrong, and a hand count written here is a number that has been wrong every
time it was edited.

The boot's own line, `syscall table installed, <n> number(s) served`, counts
only the registry's half, the numbers whose handler functions live in
`boot.rs`'s table.  The rest are the ones `process/` serves itself: the
scheduler's, the pipe's, and the ones that need a ring-3 address turned into a
borrow before a handler can see it.  The two halves are not nested, and the
numbers are in the census command's three answers rather than restated here,
which is what keeps this paragraph from drifting the way it did before.

---


## What is missing

One rule decides what belongs here: **a gap is work, a refusal is a decision,
and an absence is neither**.  The three are kept apart because they are acted
on differently: work is scheduled, a decision is revisited only by a new RFC
that argues against the old one, and an absence is a fact a reader should know
before assuming the tree is complete.

### Decisions not to

Each is a refusal with a reason, and revisiting one is a new RFC that argues
against the record -- not a commit that serves the number.

- **`Ptrace`**: this kernel has no debugger interface, and one that answered
  "attached" without reading a register or writing a word would tell a
  debugger it could work when it could not.
- **`Seccomp`**: one privilege level for programs and no filter.  A `Seccomp`
  that accepted a filter and installed nothing would be a program believing it
  had been confined.
- **io_uring**: a second way to do what every call above already does, and
  nothing needs it.
- **The two frequency setters and `CpufreqGetTemp`**: no architecture in this
  tree has an interface that sets a CPU's frequency, and none reads a
  temperature.
- **`InstallPackage`**: it names a package format this tree does not have.
- **The seven 3D `Gpu*` calls**: the display driver speaks 2D commands.  A
  `GpuCtxCreate` that answered a context id would be a caller holding a number
  for a context nothing created.
- **`ServiceDeclare` and `ServiceStartAll`**: the table's freeze is a decision
  and a supervisor's runbook is user space's; RFC 0005 records both.
- **A larger bound on the pages a fork may carry**: `fork_from`'s page list is
  sized by `MAX_IMAGE_FRAMES` (65) and lives on the kernel stack.  Raising that
  bound once put a 98 KiB array there, and every riscv64 boot died with a store
  page fault three frames below `USER_BASE`, as
  [recorded in `docs/status.md`](status.md#what-the-user-space-half-needed-and-what-it-got).
  A program whose `Mmap` and `Brk` pages bring it past 65 is answered
  `OutOfMemory` instead.  Lifting it means moving the array off the stack and
  re-measuring all four machines, which is an RFC against this record and not a
  commit that serves a number.
- **Serving the Linux ABI in Protofire.** Native numbering is the contract
  every program and fixture here uses, and Ciallo already serves contest ELFs
  through a per-task Linux mode, LoongArch64 and four follow-up fixes. This
  tree is the research base; contest compatibility, dynamic linking and
  contest `/proc` semantics belong to the fork. A backport is a new RFC against
  this record, and [RFC 0030](rfcs/0030-keep-the-native-abi-in-protofire.md)
  names the three routes and their costs.

### The syscall census, by family

The numbers that serve and the numbers that refuse are the census command's,
not this page's.  Each refusal has a branch that answers `NotImplemented`, and
they are refused for a reason rather than left unserved:
no architecture here sets a CPU's frequency, none reads a temperature, no
package manager and no shared submission ring, no debugger interface, no
syscall filter, no pager and no compactor, and the display driver speaks 2D.
The refused list is under "Decisions not to" above, and each number is
asserted in a boot.

Every family whose numbers are all served has no entry here: the filesystem
interface, the descriptors, shared memory, the extended attributes, the
network, the timers and notifications, multiplexing, the queues, identity and
the app's own calls.  What is left is one family with a partial result and one
refused pair:

- Introspection and scheduling has nine numbers: `ListProcesses`, `ListThreads`,
  `ListProcessFaults`, `KernelLog`, `Prctl`, `Ptrace`, `Seccomp`,
  `SchedSetAffinity` and `SchedGetAffinity`.  Seven serve and two refuse: the
  three listings, `Prctl`'s two name options, the two affinity calls and
  `KernelLog` work; `Ptrace` has no debugger and `Seccomp` no filter.  RFC 0007
  served the log.
- io_uring has two numbers, `IoUringSetup` and `IoUringEnter`.  None serve, and
  it is a second way to do what the calls above already do.

These two entries hold four refusals, and the other twenty-one are spread across
the families the measurement section names: seven 3D `Gpu*` calls, three CPU
frequency calls, one package call, three application-identity calls, four
memory calls, `RestartSyscall`, and the filesystem's own `RepairVolume` and
`FuseMount`.  Each number is assigned to one family by name, and
the census's one judgement call is that assignment.  The counts come from the
enum's names, which is how they can be re-taken: `comm -13` of the census
command's two lists is the unserved set, and sorting it by hand into these
entries is the only step that is not a command.

This census has been wrong three ways, and each is worth keeping because each
is a different failure.  It **miscounted** a family: the network family said 34
while the enum has **43** network names.  A family's undercount is invisible in
a total another family's overcount fills, which is why the family counts are
asserted to sum and not only the total.  It then went **stale**: it kept saying
51 served while the network level served all 43 of its numbers and the rest
stood still.  And it went stale **at scale**: it still listed eighty-seven
numbers as unserved after the commits that served every one of them had landed.
The answer is a narrower census: five families came off it entirely when
they finished, which is why the two entries above are the whole of what is
left.  The day an entry goes from "none" to "done" it comes off this file and
`docs/status.md` gains the boot line that says so.

## The order

Ten levels, each one a body of work the level above it needed.  This section
keeps what the level **decided** and where its evidence lives; the mechanism
is `docs/kernel/`'s and the census is `docs/status.md`'s, and a level record
that repeated either would be the duplicate this page keeps deleting.

### Levels 1 to 5, the foundation

Memory, the filesystem interface, the process model, time and randomness, and
the network.  Five decision records survive:

- **Reservations count down from the window's top** and the image with its
  stack owns the bottom, so a program's `Mmap` cannot grow into its own code.
- **A descriptor is a number the process's table issues**, not an index into
  the process, and a fork copies the parent's numbers so the child names its
  own copies by them, as
  [RFC 0022](rfcs/0022-say-whose-number-a-descriptor-is.md) decided.
- **A clock id the machine does not have is `NotFound`**, and one the machine
  has but that is unknown is the other error: `GetTimeOfDay` separates the
  two because a caller acts differently on each.
- **The stack's signal record is the ABI's**, three words the handler reads,
  because a handler that had to parse a frame would be a handler that could
  read it wrong.
- **A lease from DHCP has three states, not two**, and the third is a
  broadcast renewal, which is why the interface holds a state machine rather
  than an address.

The evidence for each is the boot lines quoted in `docs/status.md` under the
family it belongs to.

### Level 6, the filesystems

Ten formats, and the level's decision is the one the four write paths share:
**a format writes what its driver reads, and no more**.  RFC 0009 through
RFC 0012 are that decision four times, each stating the scope its format's
own structure forces:

- `erofs`: a flat, uncompressed volume, four direct blocks per file
  ([RFC 0009](rfcs/0009-let-erofs-write-on-the-volumes-it-can-read.md)).
- `squashfs`: one uncompressed block, written in place
  ([RFC 0010](rfcs/0010-let-squashfs-write-in-place-on-one-block-files.md)).
- `xfs`: the extents a file already has, with no allocation, no extent
  update and no journal commit
  ([RFC 0011](rfcs/0011-let-xfs-write-into-the-extents-a-file-already-has.md)).
- `btrfs`: an uncompressed extent, with its data checksums kept current
  ([RFC 0012](rfcs/0012-let-btrfs-write-into-an-uncompressed-extent.md),
  [RFC 0015](rfcs/0015-let-a-btrfs-write-answer-through-write.md)) and the
  formatter that builds the volume a boot writes to
  ([RFC 0016](rfcs/0016-let-btrfs-build-the-volume-it-boots.md),
  [RFC 0017](rfcs/0017-let-the-volume-a-boot-builds-take-a-write.md)).

The other six answer creates, removals and renames as the old tree's did.
**Btrfs's whole project is closed**, which is the COW tree update RFC 0012
declined to call a paragraph: RFC 0013's checksum update, RFC 0014's
allocator, the four-leaf transaction that joins them, RFC 0015's `write` that
serves it, and RFC 0016's formatter.  RFC 0017 made the volume a boot mounts
writable, so a boot builds a Btrfs volume, writes through `/btrfs` and reads
the write back -- the last of these levels' work, and the one that had been
outstanding longest.  Closed is the level, not every question about the
format: [RFC 0019](rfcs/0019-let-btrfs-grow-a-chunk-when-a-group-fills.md)
lets Btrfs grow a chunk when a group fills, and it is **implemented** -- a
volume it grows is one `btrfs check` accepts -- which is scope past what a
level asked for rather than a gap in it.

### Level 7, the drivers, and Level 7.5, the defects

Every driver this tree boots with has a device behind it and a boot line that
proves it; `e1000` is a placeholder with no device to drive, reserved rather
than blocked, `sound` is a placeholder for the interface above a driver rather
than for a driver, and VIRGL has no machine to prove it.

The 7.5 record is a rule rather than a list: **the boot's programs are this
tree's, so nothing here ever handed the kernel a pointer, an ELF or a fault it
did not mean**, and a defect in that class survives a green gate.  The
malformed-image half of the class is closed: `init` builds six hostile images
at run time and each is refused for the reason it is malformed, with the
specific error asserted.  The other half was ordinary calls no boot program
happened to make; `init` makes them now, and the gate requires its line.

### Level 8, the mechanisms the numbers name

The level is done except for two gaps, and **each is a decision not to**, not
missing work:

- `Ptrace` and `Seccomp` need a debugger interface and a syscall filter.
  Neither exists, and a call that answered success would tell a program it had
  been given something it had not.
- io_uring is a second way to do what every call above already does.
The power, audit and policy calls, and the rest of the refusals, are the
"Decisions not to" list above: no architecture here sets a frequency or reads
a temperature, and `InstallPackage` names a package format this tree does not
have.

`RFC 0007` served the last mechanism that was missing rather than refused: the
kernel's log in a ring, read by `KernelLog`.  The seven 3D `Gpu*` calls are
refused because the display driver speaks 2D commands, and they are named one
by one because "and its seven siblings" is what let them fall off a list once.

### Level 9, the programs

A command loop with quoting, both redirections, a pipe, history, an
environment and a prompt; a supervisor that starts the service `init`
declares and restarts it once under a bounded policy.  The decisions worth
keeping: **splitting a command line is a program's job and not the kernel's**,
**quoting is additive rather than a second language**, and **the environment
is one record the kernel writes** because there is nothing to inherit.

### Level 10, the device model

Deliberately last, and the one level whose first step was a decision rather
than a file: making it before the filesystems, the drivers and the mechanisms
had landed would have decided what a descriptor *is* against an incomplete set
of things a descriptor has to name.  Three RFCs are the decision:

- **RFC 0005**: a handle names a service in the boot-frozen table, submits,
  and moves between processes by an explicit send and receive where the
  donor's slot goes.  The kernel routes and checks; what services exist stays
  user space's.
- **RFC 0006**: the boot's block device behind the service trait, with a byte
  submit whose buffer is a kernel bounce, so a user pointer never enters a
  request.
- **RFC 0008**: a rights mask the donor narrows at the move, which is what
  made "what a handle may do" a property of the handle rather than of the
  build.

### In parallel, the drivers

`e1000` and `sound` are placeholders; `virt` is a header stating the
guest/host question with no code because nothing has needed one.  None blocks
a level, each is independent work with its own gate line, and no counts are
given for them for the reason the inventory section gives.

---
## What this file is not

Not a schedule.  Not a claim that the levels are the only order, a driver could
come first, or the filesystem interface before memory if `Write` were wired to
a buffered file.  It is the order the dependencies impose, which is the part
that cannot be chosen.

Not a census.  When a level lands, its line moves to `docs/status.md` with the
boot line that proves it, and this file keeps the state and the decision, the
same rule `docs/status.md` states about itself, one document over.
