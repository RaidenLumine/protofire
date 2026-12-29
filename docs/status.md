# Status

This document is the per-machine census: for each machine, what
the code does today and what it does not do yet.  It deliberately carries no
line counts, file counts, test counts, or completion percentages, those change
with every commit, and a number maintained by hand is a number that will
eventually be wrong.  The tree is the authority for how much code there is;
this document is the authority for what that code does.

Its shape follows from that: **`## What every machine does` is one section per
subsystem**, each stating what the code does and which boot line proves it, and
**the three `## x86_64`, `## AArch64` and `## RISC-V 64` sections carry only
what differs** between them.  Read the first for what exists and the last three
for where it is different; a gap that neither states is a gap this document
does not know about.

Two words are used strictly below:

- **implemented** means the code path exists and is reachable.
- **verified** means a gate boots it or a test pins it.

Where a machine's entry says nothing about a gap, no gap is known and recorded
here, which is not the same as the machine having none.  Where this document
and the tree disagree, the tree is right and this document is the bug;
`scripts/check-docs.sh` enforces the part of that a machine can check: every
path named here has to exist.

**What this document does not cover.**  It is a census of what code this tree
has, machine by machine.  It says nothing about what the tree it replaced had
and this one does not; a reader who takes a green census for a finished
reproduction will believe something false.  The old tree's absent modules are
named in `scripts/check-absent-list.sh`, which is the gate's list rather than
prose in this census.

Every subsystem section below states what exists and the boot line that proves
it.  A subsection whose subject is a mechanism the old tree had and this one
does not is not here at all, which is the same as saying the tree does not
carry it -- the roadmap is where that is stated with a reason.

## Build configurations

The release floor now compiles every declared feature. A flag no script enabled
was a branch nobody built: it could rot behind a green gate while still reading
like a capability. `scripts/verify.sh` passes `--all-features` to the workspace
clippy and to each kernel target, so no recipe has to name a flag any more.
Default builds are unchanged; the two xHCI flags are compiled and linted, never
enabled in a boot, because booting them deliberately breaks the driver.

Kept flags, each with the reason it earns a static release pass:

- `perf_baseline`: the device-command counters are the only measurement that
  can answer the eight-core queue-depth question.
- `fs_profiler`: its operation counters are the measurement surface for the
  filesystem hot paths.
- `alloc_profiler`: the same heap counters are forwarded by `allocator` and
  `memory`; one flag names them in every crate.
- `heap_audit`: canaries and the post-operation walk are the only check for
  heap damage under a concurrent load.
- `xhci_ring_room_leak` and `xhci_contention`: they reproduce the two xHCI
  defects this driver has already had; clippy keeps their branches compilable
  without booting a broken controller.

One flag was deleted: `payload_assembly`.  Its test read a hand-written payload
assembly that is not in this tree, so enabling the flag could only fail.  It is
reintroduced with the file when the payloads move here.

Compiling the branches one at a time before widening the gate found five
latent defects, all fixed in the same change: `CountingDevice` held an
`Arc<dyn BlockDevice>` where `counting_device` hands it a queued device; the
`heap_audit` calls had no `SAFETY` comment for the workspace lint; a test import
was not gated for the feature-on build; removing `invalidate_range` had left
`add_evictions` with no caller; and removing the `flushed` accessor had left
`maintenance.rs`'s `FLUSHED` counter with no reader. The widened static release tier catches
each of those returning.

## What every machine does

The three machines are one kernel.  A boot installs the same frame pool and
heap, mounts PyroFS at `/`, tmpfs at `/tmp`, an ISO 9660 disc at `/cdrom`, a
Btrfs volume the boot **builds** at `/btrfs` (and PyroFS at `/data` on the
machine with an NVMe controller), the three synthetic filesystems `/proc`,
`/service` and `/dev`, a scratch volume at `/dev/media` so a removable volume
has a real parent, and the boot's programs under `/system/bin`, installs the
syscall table, asks the MAC policy both ways, and starts three ring-3
programs: one that sleeps and maps memory, one blocked on a pipe, and one
writing to it.  The sleeping one is `/system/bin/init`, which then does the rest
of the boot's demonstration itself, it forks, spawns `/system/bin/shell` twice,
exchanges signals with each child, and reads the clock and two ABI records, so
the boot's `every program exited` counts **twenty-six** exits from the three
tasks it started: each fork adds a child, and the later ones are the affinity
exercise's, the transfer's receiver, and the narrowing's.

**The namespace is seven subtrees, and they are `fs/src/layout.rs`'s.**  The
layout names each one with the flags and case rule it carries, and two of the
seven are rules rather than directories:

| subtree | what it is | flags |
|---|---|---|
| `/system` | the code the machine is running | read-only, executable |
| `/apps` | what an install writes | executable |
| `/data` | what survives a reboot and an update | user data |
| `/tmp` | scratch, in memory, emptied by a reboot | user data |
| `/dev` | the devices, their facts, and `/dev/media` | none |
| `/proc` | process and kernel state | none |
| `/service` | the local declarations and the registry | none |

**Names in every zone are compared case-sensitively, and the rule is not a
parameter.**  It used to be one: `PyroFs::open` took a `case_sensitive` flag,
`names_match` branched on it, and every caller in the tree passed `true` --
including the `/data` mount that this table used to say was insensitive.  So
the row above named a rule nothing read, which is the shape this document
exists to catch.  The flag is gone rather than wired, because a
case-insensitive name is not a name: two spellings of one name would both
answer one lookup, and which one a listing showed would depend on the order the
volume stored them.

The formats that **are** case-insensitive keep their own rule, because there it
is the format's and not this tree's, and each is answered by the right thing:

- **FAT32** and **exFAT** compare through `unicode::eq_unicode_insensitive`,
  which is what their specifications ask for.
- **ext4** carries `EXT4_CASEFOLD_FL` per directory on the volume and reads it,
  so a volume that set it on one directory and not another is answered the way
  it says.
- **NTFS** reads the volume's own `$UpCase` table -- the tenth record of its
  MFT -- and folds each character through it, which is the format's order and
  not a Unicode one.  A volume whose table cannot be read is compared as its
  names are stored, and the driver says so at `compare_names`.

`/system` and `/apps` are **directories in the boot volume**, not partitions:
no machine has one to mount there yet, which is why the write rule is stated
by **path** (`Zone::refuses_write`) as well as by mount.  A check that asked
only the mount would leave `/system` writable on every boot.  The boot makes
the zone directories when they are absent, so a rule about a path a program
can reach is a rule about a path that exists; `/apps` reports
`protofire: /apps made in the boot volume` the first time a machine needs one.
`/data` is carried by the images: the boot volume holds
`/data/users/guest` with `documents` and `downloads` under it for machines
without a controller, and the NVMe volume mounted over `/data` on x86_64 holds
the same home, the previous tree's data layout.
The kernel's write path asks both halves, and the boot's evidence is

```
protofire: /system refuses a create and answers a read
```

which is the two halves at once: a create in the system area is refused, and a
read of the program the process is already an instance of is not.  Reverting
the zone half and granting the security policy the write both make the line
disappear, measured; the `fs` half is a host test so that the two can be told
apart.
The four parts below are the same on all three machines, so they are stated
once.  A machine's own section carries only what differs.

**Scheduler.**  Preemption, sleeping with a deadline, and a read blocked on a
pipe and woken by a write.  Each task carries a pid, a parent, and the status
it exited with.  `Fork` shares the running process's pages with its child and
hands its context down, writable pages demoted read-only and copied only when a
write faults, once per page that is actually written.  `ExecProcess` rebuilds
the running task around the **file its argument names**, a NUL-terminated path
read through the registry's namespace, parsed by the kernel's ELF64 loader, and
mapped segment by segment at the addresses the loader accepted, with a
writable-executable segment refused by name.  The task keeps its pid, and the
exec'd program opens the boot's own file through `Open`/`Read`/`Close` and
exits with the first byte it read, `116`, the `t` of "the quick brown pyrofox".
Pipes and files share one descriptor numbering per process, and the slots
are one pool for the machine: a per-pid table takes a number to its slot.  The
end of a process's last thread, by `Exit` or by a fault, gives back the table
and every slot it owned, which for a pipe end is the close that ends a
reader's wait.  Every lookup goes through that table, so another process's
number is `InvalidArgument`, the same answer as a number that names nothing,
because "denied" would tell a caller what exists.  A `fork` copies the
parent's descriptors into the child's table at the parent's numbers, owned by
the child; a pipe end copies as a **handle**, so the pipe's count rises and
end-of-file waits for both processes.  The boot's own programs remain
machine code, and `/bin/init` is the workspace's first compiled ring-3 program.

Verified by `the timer preempted, `, `a write woke `,
`forked a process, child pid 4`, `copy-on-write copy at `,
`copy-on-write promote at `, `loaded /bin/init, `, `process 1 exec'd /bin/init`,
`process 1 opened /greeting.txt`, and `exit statuses 1 -> 116`.

A task's exit status is consumed by a wait that reads it.  The anonymous
`WaitProcess` answers only the caller's own children, in recorded exit order
rather than slot order, and consumes and reaps the child it answers;
`WaitProcessOf(pid)` names a process across the tree (the boot's pipe reader
waits for the writer by pid and a spawned thread waits for its own process's
main thread) and also consumes and reaps the status.  Until a wait, a finished
child with a living parent is a zombie and keeps its slot; afterwards a later
spawn or fork replaces that slot in place, so task indices held by the
scheduler stay stable.  A parent's last thread releases its unreported zombie
children and detaches its living children, which listings show with parent
zero; a process whose real parent is gone is released when its exit is
recorded, while a boot-owned program (parent zero) keeps its status for a
named wait.  Exit history is recorded separately from the reusable slot,
retaining the boot report after the zombie itself is gone.

The task table is bounded: at most `MAX_TASKS` (64) tasks, processes and
threads together, with a finished task whose status no wait has consumed
still holding its slot as a zombie.  `Fork`, `SpawnProcess` and `ThreadSpawn`
check for room before copying a space, reading and mapping an image or taking
a pid or tid, and answer `OutOfMemory` when the table is full and no slot is
reusable; the refusal consumes no id, maps no space and takes no slot.
Waiting for a zombie returns its slot.  The measured peaks at the cap's
introduction are 6 tasks for the normal x86_64 boot and 7 for the four-CPU
load boot.  [RFC 0045](rfcs/0045-bound-the-task-table-with-admission-control.md)
is the decision; the full system suite's `process-table-limit` case fills the
table, sees the refusal for both fork and spawn, drains the zombies and
creates again.

**Termination.**  `SendSignal(pid, SIGKILL, payload)` ends the target process
and all its threads with status `PROCESS_TERMINATED_STATUS = 137` ([RFC
0046](rfcs/0046-let-a-signal-terminate-a-process.md)).  The request is a
field on every unfinished task of the target, not a signal record: a full
ring, a mask bit or an installed handler cannot delay it, `SetSignalMask`,
`SigSuspend` and `SetSignalHandler` refuse `SIGKILL` with `InvalidArgument`,
and a target spinning in ring 3 is finished at its next scheduler entry, on
the next tick or interrupt.  A send to a process with no unfinished task is
`NotFound`.  `Exit`, fault death and termination share one scheduler finish
operation; descriptor release stays outside the scheduler lock so the
registry's lock is never taken under it, and the release runs before the
finish that wakes waiters.  The quick system suite's `signal-terminates`
case checks the status, the two refusals, an almost-full ring and the second
wait, and `kill-releases-a-writer` checks that a killed holder of a pipe's
write end releases it so the reader sees end of file.

The per-pid resource audit found every resource owned by a descriptor or
released by that finish path:

| resource | owner and release |
|---|---|
| pipe, timer, epoll, mq, signalfd, eventfd, file descriptors | descriptor table, released by `release_owned` before the finish |
| service handles | descriptors owned by the pid |
| shared-memory attachments | `detach_logical_attachments` on the last thread's finish |
| address space | handed to a surviving thread, or released after the CPU switches off its root |
| diagnostic quiet bit | static pid bitmask, now cleared on the process's last-thread finish |
| signal ring, delivery slot, handlers, termination request | task fields on `Task`, initialised by every constructor |
| service table | boot-installed and frozen, no per-process entries |

### The descriptor and file interface

**Descriptor duplication** is served, `Dup` and `Dup2`, and the pair is what a
program uses to give one handle to a child and keep reading through another.
`Dup` answers the caller's lowest free number and takes the first free slot,
which is also the answer to "is this number in use": a program that wants the
next free descriptor asks by duplicating one.
`Dup2` places the copy on a number the caller names and closes whatever that
number held first, which is what makes it succeed on a full table -- the slot
the target occupied is the one the copy takes -- and what lets a program put a
file on standard output without a window in which the number is free.  A target
equal to the source answers the source and changes nothing, because the caller
asking "is this number mine" must not lose the descriptor it asked about.

The copy is a **handle**, not an alias: for a file it shares the node and keeps
its own offset, and for a pipe it raises the end's count, so a reader sees
end-of-file only after the last handle goes.  Both properties are exercised
from ring 3, and the gate asserts the two numbers the boot printed:

```
protofire: process 1 duplicated descriptor 4 as 5
protofire: process 1 placed descriptor 4 on 12
```

The lines are exact rather than prefixes, because `as 6` is the defect a
duplicate that answered its own source would print.  Measured, making
`duplicate_for` answer the source's number failed the boot: the program's own
`duplicate == held` check exited 251 and the log stopped short of the lines
after it.

**`Fcntl`** is served on the same row, carrying seven commands over one number.
`F_DUPFD` places a copy at or above a floor the caller names, which is how a
program reserves the low numbers for the standard streams it is about to place;
`F_GETFL` answers the descriptor's access mode and the node's non-blocking bit;
`F_SETFL` accepts only `O_NONBLOCK`, because an access mode is the open's and
not a later call's; the two pipe commands answer a capacity, and the set answers
the capacity the ring **became** rather than the one that was asked for, since
the ring rounds to a power of two; and `F_GETFD`/`F_SETFD` read and set
`FD_CLOEXEC`, which `exec` acts on by closing the descriptors that carry it.

The evidence is two exact gate lines, and both numbers are facts about this
boot rather than constants a handler could return:

```
protofire: process 1 fcntl command 3 on descriptor 4 answered 1
protofire: process 1 fcntl command 0 on descriptor 4 answered 7
```

Command 3 is `F_GETFL` answering `OPEN_READ`, and command 0 is `F_DUPFD`
answering the floor itself.  Measured, making `duplicate_from_for` search from
zero instead of from the floor made the floor assertion fail with `left: 1,
right: 7`.

**The four extended-attribute calls** are served on the same row, and they
needed the one thing this ABI genuinely lacked: a wire format for `ListXattr`'s
packed answer.  `fs_abi::XattrEntryRecord` is it, and its shape is
`DirectoryEntryRecord`'s: a fixed header carrying the name's and the value's
lengths and offsets, then the variable bytes.  The two offsets are measured from
the **record's own start**, which is what makes a record readable without
knowing where in the buffer it sits -- a caller walking the list reads one
header and advances by `total_len`.

Every filesystem that has extended attributes already implemented them, so the
handlers are the three branches over a path: set takes the name in the mutable
buffer slot and the value in the read-only one, the only call that names both;
get takes them the other way round, with the destination mutable and the name
read-only; list packs; remove names one.  The limits are the ABI's rather than
the volume's, so a name past `XATTR_NAME_MAX` is refused the same way whichever
filesystem would have stored it.

The evidence is three exact gate lines, and each number is arithmetic only a
correct path reaches:

```
protofire: process 1 set an attribute, 9 byte name, 5 byte value
protofire: process 1 read attribute, 5 byte value
protofire: process 1 listed attributes, 46 packed byte(s)
```

`9` is `user.motd` without its terminator, `5` is `hello`, and `46` is
thirty-two bytes of record header plus the nine name bytes plus the five value
bytes.  Measured, packing the record with a zero value length stopped the boot:
the program's own size check exited 251 before the lines after it could run.

Passing `buffer.len()` where the name's length belonged was the defect this
work found in itself, and it is worth recording because the symptom named
nothing: `insist` answers any error with exit 200, so the boot reported a
program that ended at 200 with no line saying why.  The name is a map key and a
key with a trailing zero is a different key, which is why the wrapper subtracts
the terminator and the kernel reads exactly the bytes it is told about.

**The three access queries and the three ownership reads** close Level 8's first
row.  The reads are the unchecked half: who owns a path and what its mode is,
from `Metadata::permission_metadata_record`, with no identity involved.  The
queries are the checked half and they needed something the dispatcher did not
carry, so `SecurityToken::for_mac_type` is new: a token built from the caller's
MAC label and the guest defaults, which is the most a handler can be handed and
deliberately **not** a kernel token.

That distinction is the mechanism.  `SecurityToken::system` is a kernel token,
`may_bypass_discretionary_permissions` answers true for it, and an access query
computed from one would answer "allowed" for every file in the tree; the call
would be a syscall that only confirms what the caller already knew.  A token
built from the label does not bypass, so the answer is a real reading of the
mode bits.  The evidence is a line whose number would be `7` under the wrong
token:

```
protofire: process 1 permission metadata, mode 438
protofire: process 1 access query, granted 6 of a possible 7, allowed=1
```

`438` is `0o666` in decimal, which is what tmpfs gives a new file rather than
the shared `DEFAULT_FILE_MODE` of `0o644`; `6` is that mode's other-bits.

**`SetFdFlags` and `Poll` close the row**, and the first of them reverses a
decision this tree made in the commit before.  `F_SETFD` used to refuse
`FD_CLOEXEC` on the argument that `exec` kept every descriptor, so a bit nothing
acted on must not be recorded.  That argument was true of the build it was
written for; `exec` now closes what the flag marks, so the bit is accepted
**because** something keeps the promise.  The flag lives in a byte beside each
descriptor rather than in the descriptor enum, because eleven variants and their
eighty construction sites would each have carried a value only one of them uses.
`Dup2` copies the byte with the handle, `close` clears it, and `insert` clears it
so a reused slot cannot inherit a close-on-exec nobody asked for.

`Poll` needed a wire format of its own: `abi` had no event mask at all, so
`fs_abi::PollFd` is new, eight bytes with the descriptor, what the caller wants
and what turned out to be true.  It answers for four of the eleven descriptor
kinds, each a fact this kernel can state: a file is always readable and always
writable, a pipe end answers its ring's state and its writers' liveness, a
local-domain descriptor answers through its two pipe halves, and a listener is
readable when an accept would return at once.  The other seven answer
`POLL_ERR`, and the handler's comment says why: a datagram socket's only
non-destructive question here is `try_recv`, which consumes the datagram it
answers, and a TCP stream has no readiness accessor at all.  `POLL_ERR` is the
honest answer for "this kernel cannot say", where a plausible guess would make a
caller loop on a call that sleeps or miss what arrived.

**The call does not block.**  Its timeout is validated and ignored, because
parking needs the scheduler and the handler runs with the registry's lock held.
A caller that gets zero ready descriptors asks again after its own wait.

```
protofire: process 1 set descriptor 4 flags to 1
protofire: process 1 set descriptor 4 flags to 0
protofire: process 1 polled 1 descriptor(s), 1 ready
```

All three were measured to fail on their own: not storing the flag stopped the
boot at the program's own `F_GETFD` check, and making a file answer unready did
the same at its poll check.  Both
numbers were measured to fail on their own: packing the list with a zero value
length stopped the boot, and building the query's token with
`SecurityToken::system` printed `granted 7 of a possible 7` where the gate
requires `6`.

The pipe's reader also calls `WaitProcess` after its end-of-file read, and the
gate requires the kernel's own `a wait answered status ` line on all three
machines: the guard, the park's retry contract and the exit's wake are on a
path every boot runs.

A park saves its resume **at the call**, not after it: a trap leaves `ELR_EL1`
past the instruction, which is what an answered call wants, and a parked call
has no answer, so resuming past it would skip the handler and leave the
program reading whatever its register held from the call before.  The rewind
lives in `block` (each machine's `arch` answers the call's width, four bytes
for `svc` and `ecall`, two for `int 0x80`), and a host test requires it.

Two things a wait does not promise, one of which is now answered:

- **`WaitProcess` used to answer about *some* process, not the one asked for.**
  The anonymous wait now answers only the caller's own children: it returns
  the child that exited first by recorded exit order, consumes and reaps it,
  and answers `NotFound` when no child remains instead of parking.  The named
  `WaitProcessOf(pid)` (#196) stays by pid across the tree, which is what the
  boot pipe reader's wait for the writer and a spawned thread's wait for its
  own process's main thread rely on; it answers `NotFound` for an unknown or
  already consumed pid, and the main thread cannot name its own pid.
- **The reader's payload and its end-of-file are one call apart.**  The first
  read blocks and a retry returns the writer's four bytes; only the read after
  that sees the closed end.  That is a short read working as the contract says,
  but an image that wants both in one call needs a loop, and this one has none.

A wake reports its count whether or not it woke anyone, because zero is a fact,
a reader already awake is still a reader the bytes reached, and a line that
printed only the non-zero case made the gate depend on an interleaving.
Measured: 120 aarch64 boots with the wake line required, and 60 more with the
wait line required as well, all clean.

### Synchronisation, and what a descriptor number means

**A futex wait is the third kind of stop.**  `Blocked` means "any wake will do
and I will re-check what I care about after", which works for a pipe because
the pipe's condition is in the kernel.  A futex word is in **user** memory, so
the kernel may not re-read it to decide who should have woken, and the wake has
to name the waiter instead: a task parked this way is `Waiting { key,
deadline }`, and `wake_key` releases at most the count it was given.

The key is the **physical frame and the offset inside it**, never the virtual
address.  Two processes sharing a region need not map it at the same address,
and a key made from the address would leave a waiter and its waker filed under
different names, which is a hang with nothing in the log to explain it.

`Futex = 106` serves `FUTEX_WAIT` and `FUTEX_WAKE`.  A wait compares the word
**inside the scheduler's lock**, which is the whole of the call's correctness:
a waiter that read first could park after the wake it wanted had fired.  The
word disagreeing is `WouldBlock`, the error `244b51ce` added, because the call
was well formed and lost a race rather than being malformed.

**A descriptor number is the process's.**  Found while adding the first
object that a program waits on through a descriptor, and recorded here
because every later object inherits it.

The slots are **one pool for the machine**
(`kernel/src/syscall/table/mod.rs`), and a descriptor's `owner` is a single
`u32`.  Each process with anything open has a table from its numbers to those
slots.  `inherit` copies each of the parent's descriptors into a free slot
and enters the copy at the **parent's number** in the child's table, so a
program that makes an object before a `fork` and reads it in the child through
the number the parent was given reaches the child's copy.  One `slot_of`
translates every lookup.

What is measured, and what is not:

- a region mapped before a `fork` **is** shared after it.  A parent writes
  `0xA1B2C3D4` and the child reads it back.  Measured once, with a probe that
  printed a line of its own; the probe is not in the tree, because it proved
  what it was written to prove and the exercise it was serving does not exist;
- a parent's own write and read-back of a word in that region agree;
- a child reading the same word sees a value the parent did not write, which is
  where the investigation stopped.

The two facts together said the defect was not in sharing a region and not in
the write.  It was in the **table**.  `fork` copied each descriptor into a
free slot, so the copy was not at the number the parent held; a child that
named the descriptor by that number was refused by a rule that only accepted
the owner.  The first fix widened `check_owner` to accept an **ancestor**, so
a child could use what its parent opened and a sibling still could not.  RFC
0022 then replaced that answer: a number belongs to a process now, `fork`
  copies the parent's numbers, and the ancestor rule is gone.  RFC 0022
records the rate and the proof.

Three defects were found on the way, each by a boot that failed rather
than by reading:

- **The event's `Write` was reached by the file path first.**
  `kernel/src/process/io.rs` tested `Write` with a non-zero length before the
  event branch, so a program writing its counter was answered by the registry's
  file write, which answered `2` for a descriptor it did not know.  The event
  branch is now first, and the line `event write added ..., key ..., woke N`
  is what says it ran;
- **An object wait inverted its condition, before object waits rewound.**
  The old `wait_on_object_unless` passed `1` where `wait_on_unless` parks when
  the answer **equals** it, so a reader with an empty event declined to park
  and the writer released nobody: `woke 0 keyed task(s)`.  That helper was
  removed when the event read moved to `block_on_object`; the live path is
  `kernel/src/process/io/reads.rs`.  The record explains why the rewinding
  path exists, and does not claim the old helper still runs.
- **`is_ancestor_of` called a task its own ancestor**, because a task whose pid
  is zero and whose parent is zero satisfied the first comparison.  The
  equality is now refused before the walk.

The read that parks is the **rewinding** kind, and that distinction is the one
RFC 0002 drew for the other direction.  A futex word is user memory, so the
kernel may not re-read it, the task resumes after the call, and the program's
own loop is the authority.  An event's counter is kernel memory, so the wake
can **retry the call**: the task parks as `Waiting { key }` with the frame
rewound to the syscall, and the retried read is the one that takes the counter.
The park must be followed by a switch **without** saving, because `advance`
would save the frame again over the rewound copy and the wake would resume the
program after the call instead of at it.  Measured, as the failure this
sentence describes: a child that exited 244 with its writer's wake already
fired.

The boot proves the whole chain on all four machines:

```
protofire: event parked one reader on its key
protofire: event write added ..., key ..., woke 1 keyed task(s)
protofire: event read took ..., key ...
protofire: event woke one reader on its key
```

The last line is required whole, and the wake's count is in the second: a
broadcast would have released more than the one waiter the reader was filed
under, and the exercise's own assertion is that the child's answer is the
written value rather than the initial zero.

The boot proves the keyed wake with three processes over two words: both wait,
one wake releases exactly one waiter on its own key, and the other key's waiter
is still parked afterwards. Required on all four machines:

```
protofire: futex woke 1 waiter on one key
```

That line alone cannot separate a keyed wake from a broadcast, because a
broadcast also releases one when the count is one.  What separates them is what
the program asserts before printing: a wake of one on the first key, then a wake
of one on the second, and the boot fails if the first had already reached the
second.  Measured: with `wake_key` replaced by a broadcast, the boot exits 242
and never prints the line.

### Objects a task waits on

**Timers.**  `TimerFd` and the four POSIX timer calls are one object,
`kernel/src/timer.rs`: a one-shot timer whose deadline is the counter `Sleep`
is converted into.  The read parks the rewinding way with the expiry riding
the park's own deadline, so the wake that ends it is `wake_expired`, the same
pass that ends every `Sleep`; nothing watches the timer.  A re-arm wakes the
object's key, so a reader parked on the old deadline looks again and parks on
the new one rather than sleeping to a moment the timer no longer names.
`TimerCreate` makes a timer that is not armed, and it refuses a named clock
and a `sigevent` pointer rather than ignoring them: one clock exists on this
machine, and an expiry reaches its owner by read or by `TimerGetTime`, not by
a signal.  `TimerSetTime` arms or disarms, `TimerGetTime` answers the
microseconds left, `TimerDelete` closes the descriptor on the terms every
close keeps.  The boot forks a reader onto a disarmed timer, arms it, and the
reader answers one expiry; a POSIX timer is then armed and asked what is
left.  The arm is half a second long, and that is emulation's doing rather
than the call's: on the machine this was measured on, the interrupt handling
between two adjacent calls consumed twenty milliseconds of the counter, and a
five-millisecond arm expired before the ask landed.  Required on all four
machines:

```
protofire: timer fired, its reader took one expiry
protofire: timer gettime answered a remaining time
```

**Signals by descriptor.**  `SignalFd(mask, flags)` makes a descriptor
whose read takes this process's oldest pending signal under the
descriptor's mask and answers the same record `WaitSignal` writes, and
whose read parks, on `block`, when the ring holds nothing the mask
names.  The mask is the reader's own selection and the task's own mask
does not filter it: holding a signal back from delivery is why the
program reads it through a descriptor at all, and `take_signal_in` is
the take that does not inherit the mask.  A mask naming a signal the
ABI does not define, and a mask of zero, are refused rather than
accepted, because a read that could never answer is a park with no wake
behind it.  The boot forks a reader that blocks `SIGUSR1` from delivery
and reads it by descriptor while the parent sends it; the child's exit
status is what says the record's content was checked, and the kernel's
own answered line would print even for a record the program then
rejects.  Required on all four machines:

```
protofire: signalfd answered one signal by descriptor
```

**Readiness by registration.**  `EpollCreate`, `EpollCtl` and `EpollWait`
are one instance and one table.  The instance is a descriptor object with
its own key, and its interest list is the descriptors it was told to ask
about, each with the events it asks for and one word of the caller's own.
The table, `kernel/src/epoll.rs`, is keyed by object key and answers which
instances care about one object; every wake site is now the keyed wake and
the fan-out in one call, `notify`, because a site that called one half
would leave a reader or a waiter asleep through the state change it was
waiting for.  `epoll_wait` parks the rewinding way on the instance's key,
and the retried call is the scan that answers what is ready, level
triggered, `EPOLLET` refused by flag.  The scan holds no lock.  It asks
the registry once per interest, and the registry's lock comes before the
scheduler's everywhere, so asking from inside the park's recheck was the one
path that took them the other way: RFC 0004 placed it there on the premise
that no path holding the registry's takes the scheduler's, and several do.
What the recheck compares instead is the instance's count of wakes, read
before the scan; a wake moves it before it takes the lock, so a wake that
falls between the scan and the park is seen and the scan is made again.  An
entry whose descriptor answers `POLL_ERR`, or names another object than the
one it was added for, is dropped by the wait that sees it, and its
registration goes with it.  A
timeout is the one wait whose answer the rewind cannot carry: a relative
timeout recomputed by the re-entry is a new wait, so the first entry
stores its conversion in the task's wait slot and the re-entry takes it
and answers zero.  Measured, without the slot: park, wake and park
cycled for the whole of the machine's patience, each park one fresh
deadline long.  The boot registers a pipe and an idle event on one
instance, forks a reader, and writes the pipe: one event, the pipe's own
data word, and not the event's, then the entry is taken out and a
thousand-millisecond wait answers zero.  Required on all four machines:

```
protofire: epoll wait answered 1 descriptor(s)
protofire: epoll wait answered nothing on its deadline
protofire: epoll woke one reader through its registration
```

**Messages by name.**  `MqOpen`, `MqClose`, `MqSend`, `MqReceive`,
`MqNotify` and `MqUnlink` are one queue and its table.  The queue is
named the way a shared region is, `IPC_CREAT` to create and
`IPC_PRIVATE` for one nobody else can find, marked for destruction by
`MqUnlink` and freed by the last descriptor rather than by the word that
marked it.  A sender parks when the queue is full and a receiver when it
is empty, both the rewinding way on the queue's one key, and the retried
try is the one that lands.  A message longer than the bound is refused
before fullness matters, and a buffer smaller than the message leaves it
where it was, because a take that truncated would consume a message and
deliver part of it.  The notification is the question
`docs/rfcs/0004` left open, answered in the queue: one per queue, its
subscriber a process rather than a parked task, so a send that moves the
queue from empty to not-empty queues the registered signal for the
registered process and the registration is taken when it fires, because
a notification left in place is a fire alarm that never stops.
Priorities are absent, a send's priority word must be zero; timeouts are
absent, a full send and an empty receive block.  The boot makes a named
queue, forks a reader whose receive parks, and sends one message; then a
private queue, registers itself for a send from empty, and forks a
sender, whose send is what fills this process's own ring.  Required on
all four machines:

```
protofire: mq carried one message to its reader
protofire: mq told its owner by signal
```

### Identity, introspection and the app's own calls

**Identity.**  `GetUid` and `GetGid` answer the running process's user and
group, inherited by fork and spawn; `SetUid` and `SetGid` (210 and 211) lower
the calling process and every thread of it to a registered account, one way,
because the privilege test stays `uid == 0` (RFC 0050).  A registered uid
comes from the user table and a registered gid from any account's primary
group; an unregistered target is `NotFound`, and a lowered caller may pass its
current ids as a no-op and gets `PermissionDenied` for anything else.  The
fixed system label the ring-3 decoders carried is replaced by the derivation
`root -> MAC_TYPE_SYSTEM`, other uids -> `MAC_TYPE_USER`, and the caller's
real uid/gid token is what checks an existing file's mode bits in `open` and
what `AccessQuery` reports, so a lowered process is allowed its own 0600 file
and denied a root-owned 0600 file.  The boot's policy gains user-label rules
for the scratch and user-data zones so that lowered process can still use the
files its root predecessor could.  The full suite's `identity-drop` case
runs the whole drop in a forked child: it registers uid 1000, sets the two
files' descriptors, lowers the gid then the uid, checks the owned file and
the denied root file, checks the administrative refusals, and checks a
forked child, a spawned child and the detail/listing records carry the new
identity.  That is what the exercise's forked child asserts: a fork that reset
the identity to root would answer a different uid from the process that made
it.
`AddUser`, `RemoveUser` and `SetUserPassword` are the user table's writes,
and `SetSecurityDescriptor` is the file-owner call the descriptors in `fs`
already model: the mode and the two owner fields move, and the call passes
the filesystem's own answer through rather than pretending it stored
something a volume refused.  A password is stored as a per-write salt and a
`pbkdf2_hmac_sha256` hash at sixty-four thousand rounds, and the salt moves
on a second `SetUserPassword` so two accounts with one password do not share
a hash.  **No syscall in this ABI verifies a password**: the storage exists
and nothing authenticates with it, which is the difference between this row
and a login, and it is written down rather than implied.  The three writes
and the descriptor call are gated on uid zero, the whole of this build's
privilege model, and a non-root caller gets `PermissionDenied`.  The boot
answers its own identity, walks an account's whole life (added, given a
password, removed), asserts the two refusals a table exists to keep (a
duplicate uid, and root's removal), and sets a descriptor on a file it made
under `/tmp`.  **The inheritance itself is a host test's assertion, not the
boot's**: every program this boot starts runs as root, so a child's uid
cannot tell inheritance from a default, and a boot line claiming otherwise
would be a claim nothing checked.  Measured, as the reason for the split: with
`inherit_identity` emptied the boot passed unchanged, and the host test
`a_child_carries_its_parent_s_identity` fails.  Required on all four machines:

```
protofire: identity answered and its table walked
protofire: descriptor set on one path
```

**Introspection.**  `ListProcesses`, `ListThreads` and `ListProcessFaults`
answer fixed records into a caller's buffer and answer **how many were
written**, which is the count that fit rather than the count that exists: a
short buffer is filled to its limit and the caller asks again, which is what
makes the call safe on a machine whose process count grows between two
calls.  `ListProcesses` returns one record per process (main threads only,
with `thread_id = pid`); `ListThreads` returns one per task with each task's
real tid ([RFC
0018](rfcs/0018-let-a-process-have-a-second-thread.md)).  `QueryProcess(pid)`
(209) answers the fixed `ProcessDetailRecord` for one pid: state, wait kind
and detail, live thread count, parent, uid/gid, status and reported bit, last
CPU, and the name `Prctl` set; a pid that is not a main thread is `NotFound`.
The wait reason is recorded when the scheduler parks a task (sleep deadline,
anonymous child wait, named process, signal, thread, or wait key) and cleared
when it becomes runnable, so a test observes a park rather than sampling.
The fault listing is a history rather than a state, and a fault a program's
own handler took is recorded with that fact, because "the process faulted"
and "the process died" are different and only the second ends it.  `KernelLog`
serves: the kernel keeps the lines it prints in a ring, and the call reads
them at an offset with a zero length asking how much there is.  `Ptrace` and
`Seccomp` are refused: this build has no debugger interface and no syscall
filter, and a call that answered success would be a program believing it had
been given something.
The boot lists its own processes, asserts its own record is runnable and a
forked child's record names **this** process as its parent, checks the
thread listing against the process count -- equal where it is taken, because
no process has spawned yet -- and finds the bad-write program's fault in the
fault listing.  Required on all four machines:

```
protofire: listed the machine's own processes
```

**Threads.**  A process can have more than one task, and the two numbers it
now has are the whole of the distinction: the **process** owns the address
space, the signal ring, the fault handler and the status a parent waits on,
and a **thread** owns a context, a state, a stack and a place in the run
queue ([RFC 0018](rfcs/0018-let-a-process-have-a-second-thread.md)).
`ThreadSpawn(entry, argument, stack)` starts one in the caller's process
with the stack the caller chose, and answers its id; `GetPid` still answers
the process.  **The space does not move**: it stays in the one task that
holds it and every lookup resolves through the pid, so a spawned thread
reaches its process's pages without a second owner and the `exec` path is
untouched.  That is a correction to the attempt RFC 0018 records, which moved
the space into a per-process slot table and broke aarch64's `init`; keeping it
in the task is what made the change land on all three machines.  When the
thread holding the space exits, the space passes to a surviving sibling, and
only the last thread out releases it -- the rule the boot proves, and the
obvious proof (the main thread reading a byte its thread wrote) passes even
when the space is freed early, which is why the boot's ordering is the
thread outliving the main one.  Required on all four machines:

```
protofire: a thread outlived its process's main thread
```

**Joining a thread.**  `WaitThread(tid)` (208) returns one spawned thread's
`Exit` status exactly once, blocking while it runs; a second wait, another
process's thread or an unknown tid is `NotFound`, and the caller's own pid or
tid is `InvalidArgument`.  Consuming the status sets the thread's
`status_reported` so the slot is reusable, and a process's last thread exit
marks its finished unwaited threads reported, which closes the slot leak where
every `ThreadSpawn` used to consume a slot forever.  The quick suite's
`thread-lifecycle` case spawns a thread on a mapped stack, joins it, checks
the status and a shared page byte, checks the second join and another
process's join, and the full suite's `thread-churn` spawns and joins more
threads than `MAX_TASKS` in sequence.  [RFC
0048](rfcs/0048-let-a-program-wait-for-a-thread.md) is the decision.

**The kernel's log, read back by a program.**  Every line the kernel prints is
now also kept: a fixed ring in `kernel/src/log_ring.rs`, filled by a sink the
console calls once per completed line, at the point the device has the line
and the console lock is released -- a sink called while a line was still
buffered put its own announcement in the middle of that line, measured as
`a program woke, 1 of themprotofire: the kernel log ring wrapped`.  `KernelLog`
reads it at an offset, and a zero length is the probe that answers its size,
which is the one shape the call's own old refusal demanded: an empty log and
no log at all must not read alike.

The ring overwrites its oldest bytes rather than refusing a write, because a
log that stops recording when it is full stops when there is most to record,
and its first wrap prints one line saying so.  `init` probes the size, reads a
window, checks that a probe twice in a row agrees, and checks that an offset
past the end answers zero rather than an error -- the reader's own tool for
"nothing has arrived".  The call prints no boot line of its own: a line about
reading the log would land in the log it was reading, which the first version
did, and a reader that compared two reads saw its own reads arrive.

```
protofire: the kernel log answered
protofire: the log read answered
```

The ring's own six host tests drive the arithmetic a boot cannot isolate: a
line at the offset it starts at, a read past the end, a window shorter than
what is left, a full ring keeping its newest bytes, the announce owed once,
and a read that crosses the seam without losing or repeating a byte.

**Affinity.**  `SchedSetAffinity(mask)` pins the **calling** process, and
`SchedGetAffinity()` reads the mask back: one argument and no pid, the shape
the archived tree published, and the only one this build can answer without
inventing a privilege rule for pinning somebody else.  A task carries the
mask, `next_runnable` filters both of its scans by it, and a fork inherits
it.  A zero mask, and a mask none of whose bits names a started CPU, are
refused: a task the scheduler never selects is a livelock rather than a pin.

The mask's width is bounded by the **error encoding** rather than by the
machine, and that is the finding of this row: an affinity mask is a call's
return word, and the ABI's error codes begin fifteen words below
`usize::MAX`.  An unpinned task's first answer was `u64::MAX`, which every
caller read back as `InvalidArgument`; the mask is now every bit below the
ABI's ceiling, measured as an init that exited 291 on a `GetAffinity` it had
just made succeed.  The exercise asserts that the pin is stored, that a zero
mask is refused, and that a fork inherits it, and the placement filter
itself is a **host test's** assertion: a one-CPU boot has nowhere else to
place a task, so a scheduler that ignored the mask would answer the same.
Measured: with the mask not stored the boot exits 285; with the filter
removed the host test `a_pinned_task_is_not_selected_on_an_excluded_cpu`
fails.

**Process control.**  `Prctl` serves exactly two options, `PR_SET_NAME` and
`PR_GET_NAME`, because those two do something a caller can observe: the name
is copied into the task and read back from it.  Every other option is
`InvalidArgument`, and that is the row's decision rather than an omission.
The archived tree answered most of them with "acknowledge and do nothing":
`PR_SET_SECCOMP` returned success and installed no filter, `PR_SET_SECUREBITS`
took a word and stored nothing.  A program told its request landed when
nothing acted on it has been lied to, and this tree refuses that shape.
`Ptrace` and `Seccomp` stay refused for their own reasons, written where the
calls are served; `KernelLog` serves now, and the reason it was refused -- no
ring in memory -- is the mechanism RFC 0007 built.  The boot sets a name, reads it back and
compares it byte for byte, then asserts that an option this build does not
serve is an error.  Required on all four machines:

```
protofire: named itself and read the name back
```

Measured: with the get answering a length without copying the bytes, the
comparison fails and the boot never reaches its statuses line.

**The namespace as a list.**  `ListMounts` answers the mount table as fixed
records, `Mount` puts a `tmpfs` at a path, `Umount` takes it away.
`RepairVolume` and `FuseMount` are refused: the volume checkers exist and no
volume this boot mounts needs one, and FUSE is a protocol this kernel has no
client for.  `tmpfs` is the only type a call can mount, because it needs no
device: every other filesystem here is built from a volume the boot probed,
and a name cannot reconstruct one.

Making that work needed a change under the family: `MountTable` was held
through an `Arc` by every resolution path and its `mount` took `&mut self`,
so a mount could only happen when no other reference existed, which is never
on a machine with a second CPU.  The list now sits behind a lock inside the
table, so a mount takes `&self` and no reader gives its reference up.  The
first version tried `Arc::try_unwrap` and the boot measured the failure: the
strong count was two, because the table's own field and the caller's clone
are two, and every mount was refused.

The listing is asserted by **content**, and the exercise's buffer is larger
than the namespace on purpose: a buffer smaller than the list is filled to
its limit, so a mount appended at the end is one the listing never shows.  The
first version asserted a count delta on a two-record buffer and measured both
lists answering two.  Required on all four machines:

```
protofire: listed, mounted and unmounted
```

**The app's own calls.**  `ImagePath` answers the path the process was
started from, and the kernel keeps it on the task rather than reading it back
out of the `exec` block: that block's pointer is reached through the
**program's** stack pointer, which a syscall does not have in hand, and the
first version measured the failure as a pointer of zero.  `ArgCount` answers
one when the spawner passed a string and zero otherwise, and `EnvCount`
answers the records the kernel wrote into the exec block; `ArgValue` and
`EnvValue` copy those bytes out.  `CurrentDir` and `SetCurrentDir` read and
write the task's directory, and `AT_FDCWD` now resolves against it: it
answered the root before, which made `SetCurrentDir` a call that answered
success while nothing moved.  `Yield` gives the CPU up through the
scheduler's own switch.  `AppId`, `AppVersion`, `ManifestPath`,
`CompactMemory`, `Mlock`, `Munlock`, `Madvise` and `RestartSyscall` are
refused by name, each because this build has no meaning for it: a package
identity it does not have, a compactor, a pager, or a saved call to resume.  The boot answers its path,
moves to `/tmp`, creates a relative path and finds it at the absolute path
that proves where it landed, then moves back.  Required on all four
machines:

```
protofire: answered its path and moved its directory
```

**The clock, the audit ring and the policy.**  `CpufreqGet` answers the rate
the machine reported and `CpufreqGetRange` answers a range whose two ends are
that same number, which is the truth rather than a stub: **no architecture in
this tree has an interface that sets a CPU's frequency**, so the range that is
available is one value wide and a caller that scales reads `max == min` and
knows there is nothing to scale.  `CpufreqSet`, `CpufreqSetGovernor` and
`CpufreqGetTemp` are refused: the first two have no hardware behind them and
the third needs a temperature sensor this tree does not read.  `AuditSetEnable`
stores the event mask and `AuditReadLog` drains the ring, both against the
record and the buffer `libs/audit` already holds; the ring starts empty and
this build emits nothing, so the drain answers zero, which is a fact about what
was emitted rather than about whether the calls work.  `MacSetPathType` labels
a path for the policy `security` already keeps.  The three package and service
calls are refused: this tree has no package manager and no service manager.
The boot reads the rate, checks the range against it, sets the audit mask,
asserts an undefined bit is refused, drains the empty ring, labels `/tmp` and
asserts an unknown label is refused.  Required on all four machines:

```
protofire: answered the clock, drained the audit ring and labelled a path
```

**The audit log.**  RFC 0021 added the half `libs/audit` deliberately left
out: `kernel/src/audit_persist.rs` polls the ring from `deferred::run`, on
the program-context path the write-back job uses, and appends records whose
`sequence` is newer than the last one written to `/btrfs/audit.log`.  It
peeks rather than drains, so `AuditReadLog` keeps its contract with a caller.
A failed mount or short write is reported once and retried, never fatal.  The
file is not created and no boot line is printed on a boot of this tree,
because the ring starts empty and nothing emits into it: host tests mount a
filesystem, write records and read the bytes back, which is where the
mechanism is proved.  The boot volumes are memory-backed, so the file is
persisted into the mounted filesystem rather than into bytes that survive a
machine reset.

**The display.**  `GpuDeviceInfo` answers the mode the virtio-gpu device
gave: width, height, whether the scanout is on, and the format the driver
paints in.  `GpuSetScanout` paints and presents through the driver, the same
two calls the boot's own display path makes.  The other seven are 3D, and
this kernel's display driver speaks **2D** commands only: a `GpuCtxCreate`
that answered a context id would be a caller holding a number for a context
nothing created, so the seven are refused by name.  A machine the boot
started without a display answers `NotFound` for the two that are served, and
the exercise accepts exactly that refusal and no other.  Required on all four
machines:

```
protofire: asked the display and refused a 3d context
```

Measured: with the width answering zero the boot exits 311.

Measured: with the range answering zero the boot exits 305.  The first
attempt at that measurement was **invalid rather than negative**: `xtask
check` reported `Finished in 0.01s`, which is a cached image, so the mutant
never ran.  Forcing a rebuild showed the failure, which is the rule this
tree's own instructions state about a probe that did not fire.

The relative-path resolution needed one more change beside the handler: the
registry normalises an `Open` against `/`, which is right for the boot and
wrong for a program that moved, so the trap path makes the path absolute
against the caller's directory before the registry sees it.

The user stack is **one page**, and that is what the listing buffer's size
is decided by: four records, not the twenty the machine has, because a
buffer large enough to hold everything overflowed the stack, measured as an
init that faulted at a stack address with a garbage resume address.  The page
below it is an unmapped guard page (RFC 0051).

### Faults and devices

**Faults.**  A fault reaches the kernel with its direction and with the
faulting CPU's own table asked what the address is mapped as.  A write to a
page a fork demoted is the copy-on-write event the resolver answers.  A fault
no resolver answers is reported, the task goes `Finished` with the kernel's
status 139, and the next task runs.

A program may answer its own faults: `InstallExceptionHandler` records an
address in the task, a fault is then resumed there with the vector, the
address and the direction in the argument registers, and
`ReturnFromException` resumes the **instruction after the one that faulted**
with the handler's value as the call's answer.  The resume position is held in
the task rather than the frame, because entering the handler replaces the
frame that described the fault.

Verified by `fault at `, `process 4 died from a fault at `,
`exit statuses ... 4 -> 139`, and on every machine `process 3 installed a
fault handler at ` and `process 3 handled its own fault at `: the pipe's reader
stores into its own read-execute code page and the kernel resumes it at the
handler rather than killing it.

The handler receives the faulting instruction's address in the **fifth**
argument register, not the fourth: x86_64's fourth is `rcx`, which `int 0x80`
uses for its return address.  It answers `ReturnFromException(resume, value)`
with the address to continue at, because an instruction's length is the
program's fact and not the kernel's, x86_64's vary.

**Devices.**  The PCI scan, BARs assigned by the boot, a bochs-display found
and given a mode, and virtio-blk attached.  The display is x86_64's alone: the
other two machines' QEMU trees carry no display controller, so a required line
on them would be a requirement the machine cannot meet.  Verified by `block device from virtio-blk on pci`,
`virtio-blk wrote and read back sector `, `virtio-blk negotiated flush=yes`, and,
on x86_64, `display answered VBE ` with `display mode 1024x768 at 32 bpp`.
The last is the flush capability: the driver asks for `VIRTIO_BLK_F_FLUSH`, and
without the line there is no way to tell a device that has it from one that
ignores a flush request, because the second fails by timing out rather than by
answering.

**A queue is counted in requests, and built to the size the transport
programmed.**  `VirtioBlock::queue_depth` answered the descriptor count, but a
data request takes three descriptors, so a flush counted three times as many
writes as fit and stopped at `Busy` with dirty blocks unsent.  It now answers
`(size / 3).max(1)` requests, and `BlockCache` treats `Busy` with its own
writes in flight as a full queue: it stops topping the queue up, waits for
those writes, and goes on with the rest.  `Transport::configure_queue` returns
the size the transport actually programmed, because a legacy MMIO queue caps
at one page's descriptors, and `VirtioBlock::new` builds its ring from that
answer instead of the requested size.  Host tests fill the queue to the depth
the driver names and flush with another caller holding part of it.

The NVMe controller is also up, its namespace is a block device, and the
namespace is **mounted**: the controller is found on the bus, BAR0 is mapped,
it resets and enables, an admin pair identifies it and the namespace, an I/O
pair is created, `NvmeBlockDevice` carries the namespace through the block
interface, and `volume::mount_nvme` mounts that device at `/data` as the
table's fourth entry.  Its evidence is `nvme capability `,
`nvme namespace 1, 32768 block(s) of 512 byte(s)`, `nvme I/O queue pair up`,
`nvme0n1 far block answers PFNVME01` (bytes only the host wrote, at the far
block, because block zero of a filesystem is its superblock),
`nvme0n1 wrote and read back sector `, `nvme0n1 recorded as block device 0`,
the namespace line ending `, pyrofs on /data (nvme0n1)`, and
`/data/note.txt reads back over nvme` -- all required lines of the x86_64
gate, with `process 1 listed block device 1` reading the second record back
from ring 3.  A volume that does not open is skipped rather than fatal: the
boot volume is the one a machine cannot boot without, and the second disk is a
machine fact the host may have left empty.  Its formal half is
`drivers/storage/nvme`, which names nothing of this tree and is tested on a
host: the register offsets, both queue entries, the identify offsets, the ring
arithmetic and the phase walk.

The AHCI controller is also up, and its disk is a block device: found on the
bus by its class, `PI` read for the ports implemented, the first port whose
`PxSSTS.DET` reads three taken, the engine started in the order the
specification gives, and the disk identified and driven through the same
block interface.  Its evidence is `ahci ports implemented `,
`ahci disk on port 0`,
`ahci port 0, 65536 block(s) of 512 byte(s), model QEMU HARDDISK`,
`ahci0 far block answers PFATAH01`,
`ahci0 wrote and read back sector `, and
`ahci0 recorded as block device 1` -- all required lines of the x86_64 gate,
which is the one machine whose tree carries a SATA controller.  A namespace
is not mounted here either; the proof is the device, and a mount is the next
step if a filesystem is ever wanted on it.  Its formal half is
`drivers/storage/ahci`, relocated out of the previous tree's x86_64
architecture crate, which names nothing of this tree and is tested on a host:
BAR5's registers, a port's block, the command header, the PRD entry, the
Host-to-Device FIS and the ATA identify structure.

The xHCI controller is also up, with three USB devices behind it: a keyboard, a
mouse core and a mass-storage stick.  It enumerates the bus, addresses each
device, moves a real SCSI exchange over the bulk endpoints (INQUIRY, a
capacity read, a sector read), records the disk as a third block device, and
reads the keyboard's interrupt endpoint into an HID report whose bytes are a
PS/2 Set 1 scancode.  Its evidence, all required lines of the x86_64 gate:

```
protofire: xhci at 0xfeb94000, 16384 byte(s)
[xhci  ] controller initialised and running
[xhci  ] mass storage initialised at slot 1
[usbmsd] INQUIRY: vendor='QEMU' product='QEMU HARDDISK'
[usbmsd] USB mass storage: 67584 blocks x 512 bytes = 33 MiB
[usbmsd] recorded as block device 2
[xhci  ] HID keyboard ready at slot 2
[hid  ] keyboard report: modifiers=0x00 keys=[04,00,00,00,00,00]
```

The HID line is a key the host typed, not one the boot invented: `xtask` writes
`sendkey a` to QEMU's monitor after the boot's own `ReadConsole` exercise has
finished, and `04` is the HID usage for `a`.  The keyboard report does not
produce a value from the boot's own code, so the line is evidence that an
interrupt-IN transfer completed with a report the device built.  Its formal
half is `drivers/usb/xhci` at layer 0, relocated out of the previous tree's
drivers, with twenty-four host tests on the TRB layout, the descriptor walk,
the report parser and the SCSI command blocks.

**The scancode table had two keys swapped, and no boot could catch it.**
`usb_hid_to_scancode_set1` crossed the HID Usage Tables' page 7 against PS/2
Set 1 make codes, and the arrow block read `Right Arrow => 0x4B` and
`Left Arrow => 0x4D`.  PS/2 Set 1 has left at `0x4B` and right at `0x4D`, so the
two were exchanged -- a horizontal arrow moved the shell's history the wrong
way, and `Left` and `Right` arrived as each other.  Up and down were right,
which is why the table looked plausible: the gate types `up` twice and `ret`
and never a horizontal arrow, so every boot passed.  The whole table is now
checked on a host against the two specifications it crosses, and the arrow
block is asserted on its own so a reader who breaks one sees which.
Mutation-tested: restoring the swapped pair fails two tests by name.

**Hotplug works at the controller and stops at the namespace.**  This is a
statement about this tree and not a defect, and the boundary is worth naming
where the lines are.  `handle_port_status_change` reads the port's connect
status change bit in both directions: a connection resets the port, enables a
slot, addresses the device and classifies it; a disconnection finds the slot by
its route and calls `release_subtree`, which disables the slot, frees the
device context, the endpoint rings and the `DCBAA` entry, and clears the
identity a driver was holding.  A hub's own ports run the same two paths.  A
keyboard or mouse pulled and re-inserted is re-enumerated and its HID read
re-armed.

The storage half follows now, up to a point, and the point is where mounting
begins.  A stick pulled out takes its row in the block-device list with it, and a
stick plugged back is enumerated, probed for geometry and recorded again.  Both
are proved by their own boot rather than by intention: `xtask hotplug` removes
the stick through QMP's `device_del`, puts it back through `device_add`, and
requires `[usbmsd] its block device row went with the slot`, the port's removal
line, a `recorded as block device` line **after** the removal, and a second
`[xhci  ] HID keyboard ready` from the keyboard it pulls at the same time.
Dropping the removal, the deferred probe, or the keyboard's id each fails it.

The probe is the interesting half, because it cannot run where the events are
found.  `xhci_poll` holds the controller's lock, every SCSI transfer takes that
same lock, and `spin::Mutex` is not reentrant, so a probe called from the drain
stops the boot.  `xhci_poll` sets an atomic flag and `deferred::run` performs the
probe from a program context, which is the shape the tick already uses for its
  device polls.  Calling the probe from the event drain was measured deadlocking
the boot, so the flag is set there and the work runs here.

**A pull and a return inside one drain window needs the tick's sample.**  The
port's change bit is a transition and the connect bit is clear only while the
device is away.  The drain runs from deferred work, and a long kernel stretch
can delay it past the two seconds the unplug waits, so a stick pulled and put
back reads as `CSC=1` and `CCS=1`: an arrival with no departure before it.
`xhci::latch_root_port_removals` samples each root port's `PORTSC` from the
timer interrupt with no lock and no allocation and records `CSC=1` with
`CCS=0` in `XHCI_ROOT_PORT_REMOVED`; `service_root_port_changes` consumes the
bit and `handle_port_status_change` releases the slot before the current
register decides whether to enumerate what returned.  A host test pins the
four `PORTSC` combinations.  `xtask hotplug` now names the QMP stage that
failed, and `PROTOFIRE_HOTPLUG_TRACE=1` prints each stage and its timing,
rather than returning from the unplug thread without a word.

**The namespace half follows too: the volume is mounted, read and unmounted.**
`fs::identify` answers the format from the volume's own superblock,
`fs::volume::open` opens a device as that format, and the mount point comes
from `MountTable::free_mount_point`, which picks the lowest number the
namespace has no mount at.  The line is

```
[usbmsd] fat32 volume mounted at /dev/media/0
[usbmsd] /dev/media/0/STICK.TXT reads back from the stick
[usbmsd] the mount at /dev/media/0 went with the slot
```

and the three are required in that order by `xtask hotplug`, with the first two
also required by `check`, because the stick the boot itself found is mounted
too.  The read is the file `xtask` put on the stick with `mcopy`: its name and
bytes are ones this tree never wrote, so an answer that matches came through
the mount table, the FAT32 driver, the BOT transport and the stick.  A mount
that resolved and could not read would be worse than one that refused, which is
why the read and not the mount is the evidence.

**The unmount comes first, and the order is the point.**  Between the slot's
release and the block-device row's removal there is a window in which a path
still resolves to a mount whose device has no ring behind it, so a read through
it reaches a driver that cannot answer.  `release_slot` unmounts before it
removes the row, and `xtask hotplug` asserts the order rather than the presence:
a check for two lines would pass on a build that printed them the wrong way
round.  Dropping the unmount fails it; dropping the boot-time mount fails
`check`.

**The parent directory is made in the root volume, not merely mounted under.**
`MountTable::read_dir` merges a mount into its **parent's** listing, so a mount
at `/dev/media/0` whose parent does not exist is a mount no listing shows: the
defect commit `5e153af8` fixed one level up, at the level below it.  The mount
path creates `/dev/media` in the root filesystem when it is absent, and a volume
that could not be given one says so rather than mounting invisibly.

`MountTable::read_dir` merges the mounts under a path into that path's listing,
so `ls /` names `/dev`, `/proc`, `/service` and `/tmp` beside the boot volume's
own files, and the line `protofire: the root's listing carries its mounts` is
required on all four machine builds.  [RFC 0020](rfcs/0020-mount-a-volume-the-machine-found-after-it-booted.md)
is the decision about who mounts and where.  What is still open is the CorePC
layout the mount points would belong to.

### Input devices and the display

**Virtio input** is up beside the USB device, and the tree now has two
keyboards whose reports are both in the log.  `drivers/virtio/input` at layer 7
holds the device: one event queue whose buffers the driver keeps posted, the
specification's eight-byte event, and a `drain` that hands the caller the event
rather than a meaning.  `kernel/src/virtio_input.rs` is where an evdev key code
becomes a scancode, through the same table `usb_hid` already uses.  Its
evidence, required lines of the x86_64 gate:
`protofire: virtio-input up, event queue posted` and
`[vioin] device event: kind=1, code=48, value=1`.

That second key arrives through a **different channel** from the first, and the
reason is a property of the emulator worth recording.  QEMU's input layer
delivers an event to one handler, not to every device that takes input:
`qemu_input_find_handler` returns the first match and
`qemu_input_event_send_impl` calls exactly that one.  Measured, adding the
virtio keyboard made the USB keyboard's `[hid  ]` line vanish while the virtio
one's arrived, which is the same unicast seen from the other side.  So the two
keyboards are routed apart: the virtio one is bound to its own console
(`VGA,id=disp0`, with `-vga none` so the machine still has exactly one display
for the kernel's probe), the monitor's `sendkey` names no console and reaches
the USB keyboard, and QMP's `input-send-event` names that console and reaches
this one.  `input-send-event`'s `device` argument is a **console** and not a
device: a version that passed a keyboard's id made QEMU abort with
`Property 'qemu-fixed-text-console.device' not found`.

The virtio GPU is also up, and its scanout is **visible from outside the
guest**.  `drivers/display/virtio_gpu` at layer 0 holds the wire format: the
24-byte control header, the command and response numbers, the 2D and 3D bodies,
and the display-info answer, with twenty-three host tests.  The machine's half
is `kernel/src/virtio_gpu.rs`: it finds the function, walks the status
sequence, queries `GET_DISPLAY_INFO`, creates a 2D resource in
`B8G8R8X8_UNORM`, attaches a page-aligned backing of its own, points scanout
zero at it, and then transfers and flushes.  Its evidence, required lines of
the x86_64 gate:

```
protofire: virtio-gpu display 1280x800 at 0,0, resource 1 on scanout 0
protofire: virtio-gpu scanout 1280x800, 16 row(s) of 0x2080e0 presented
```

The mode is the **device's** answer rather than a constant, and the size the
resource was made is that answer's.  The second line is the driver's claim; the
gate's screen check is the other half, and it is what makes this different from
every other device here.  `xtask` asks QEMU for a `screendump` over QMP once
the presented line appears, which is the **host's** image of the scanout, parses
the PPM, and requires every pixel of the band's sixteen rows to be the colour
the boot named and row sixteen not to be.  Both halves were measured to fail on
their own: a changed proof colour failed the serial line, and a gate expecting
twelve rows where the guest painted sixteen failed with
`the band runs past its 12 rows; the pixel at row 12 reads [32, 128, 224]` --
the real pixel the device was showing.

The crate exists because of six wire errors the previous tree carried, and each
would have made its 3D path silently useless.  `CTX_CREATE` was `0x0201` where
the enum makes it `0x0200`, `CTX_DESTROY` was `0x0202` where it is `0x0201`,
`SUBMIT_3D` was `0x0208` where it is `0x0207`; `RESOURCE_CREATE_3D` named its
last three words `levels`, `num_samples` and `stride` where the specification
has `last_level`, `nr_samples` and `flags`, and dropped its padding;
`TRANSFER_HOST_3D` put the resource id before the box so the device read the
box's `x` as the id; and `RESOURCE_CREATE_2D` and `RESOURCE_FLUSH` were sized
from a reader's count of their words rather than from their structs.  Every one
of them is asserted by a host test now.

The nine GPU syscalls (`181..=189`, VIRGL 3D) are **not** landed, and the
reason is the machine rather than the tree: they need a guest-owned resource
table, a DMA path from a user buffer, and `VIRTIO_GPU_F_VIRGL`, which QEMU's
`virtio-gpu-pci` does not offer and `virtio-gpu-gl-pci` will not start without
an OpenGL display backend this host cannot give it.

The PC speaker is the one driver whose value a serial port cannot carry: the
boot plays 1000 Hz and silences it, and
`protofire: pcspkr played 1000 Hz, then silenced` is the required line.  What a
listener hears is out of band, so the check is QEMU's traces -- the command
word `0xB6`, the divisor `0xa9`/`0x04` (1193, which is 1000 Hz), and a gate
transition on port 0x61 -- landing on the hardware the specification names.
The driver is `kernel/src/pcspkr.rs`; there is no formal half because the
whole of it is one divisor and two gate bits, and the ports are the machine's.

**The Intel HDA controller plays a tone on all four boots, and the evidence is
outside the guest.**  `kernel/src/hda.rs` finds an `intel-hda` function on the
bus, brings up its CORB and RIRB engines, walks the codec's tree to an audio
output converter (nid 2 on QEMU's codec), programs the first playback stream
descriptor with 48 kHz / 16-bit / stereo, routes the converter into it, and
writes a 440 Hz square wave into the BDL ring the DMA plays from.  The register
map, the verb layout, the format word and the ring arithmetic are
`drivers/audio/hda`'s, and its 36 host tests are where the fields are checked:
two-byte verbs, the format word's five fields, and the difference between the
descriptor's stream-tag field and the codec's channel field are all facts a
host can hold.

The claim these lines make -- `protofire: hda at ...`, `protofire: hda
playback: output converter nid=2`, `protofire: hda played 38400 byte(s) of 440
Hz through the codec` -- is the driver's own account, and all three are
required.  What proves the samples reached the codec is **QEMU's WAV backend**:
every machine is booted with `-audiodev wav` and an `hda-output` codec, and
the gate reads the file the host wrote and measures the wave's frequency from
its own sign changes.  Measured on all four boots: stereo 16-bit, ~760,000
samples at each peak, and **436.4 Hz** against the 440 Hz requested.

That measurement is the check rather than a flourish, because the four defects
the previous tree's HDA driver carried were all wrong *values* in fields that
exist, and every one of them read back exactly as written:

- the descriptor's reset and run bits swapped, so "start" reset a stream that
  was never running;
- the stream tag written into the codec's channel field instead of the
  descriptor's, so the controller notified stream 0 and nothing played;
- playback on one of the first four descriptors, which the controller hands the
  codec as *capture*;
- `SET_STREAM_FORMAT` sent through the one-byte verb form, which truncated the
  stereo format word (`0x0011`) to `0x0010` -- a valid word for a **mono**
  stream.  The codec answered successfully, every register read back as
  written, and every tone played an octave low.

A gate that counted bytes passes all four.  One that reads the host's file and
measures the frequency catches the last two directly: a mono stream plays a
stereo frame's two samples in sequence, which is exactly half the frequency.

**The controller polls and claims no interrupt**, which is a decision the
previous tree measured and this one keeps.  QEMU's `intel-hda` offers classic
MSI and no MSI-X table, and a claim here is one identity per named table entry,
so a function with no table has nothing to name.  The driver sets
`RIRBCTL_RINTCTL` and nothing routes that line, which is honest: the two waits
it would shorten are bounded polls, and the gate proves the polling path rather
than a signalling one.

**One defect turned up bringing the driver over, and it is worth recording
because it is the same shape.**  `pci::bar::enable_memory_and_bus_master` is
called from `assign_memory_bars`, which only runs for a BAR the kernel
*assigns*.  x86_64's firmware has already assigned them, so bus mastering was
never enabled there, and the command register read `0x103` (memory space, no
bus master).  The controller then accepted every verb, advanced its RIRB write
pointer with each one, and not a single response byte landed in memory: the
DMA had no permission to write it, and every register read back as written.
Measured by removing the enable from `find_hda`: the gate reports 0 frames
played.  With it, the four boots above.

**Audio is behind the driver and not behind a program.**  Nothing in ring 3 can
reach the controller: `/dev` is a read-only facts view, and the service table's
byte path (`ServiceSubmitBytes`) refuses a write by policy.  That is stated
rather than papered over, and the change that gives audio a service needs a
decision about that call's semantics.

The virtio network card is **attached on all four boots**.  `virtio_net` brings
a card up, the same status sequence the block device runs, the address read
from the configuration region under `VIRTIO_NET_F_MAC`, and both queues,
receive 0 and transmit 1, and then moves a frame in each direction.  The
exchange is an ARP request for QEMU's user-mode gateway and the reply:
`qemu_arguments` gives every bootable machine `-netdev user` and a
`virtio-net-pci`, and the gate requires `protofire: virtio-net arp reply ` on
all four.  Measured on x86_64:

```
protofire: virtio-net up, address 52:54:00:12:34:56, receive queue 256, transmit queue 256
protofire: virtio-net arp reply 52:55:0a:00:02:02 holds 10.0.2.2, asked by 52:54:00:12:34:56 for 10.0.2.15
protofire: arp cache holds 10.0.2.2 at 52:55:0a:00:02:02, the wire asked 1 time(s)
protofire: arp cache answered 10.0.2.2 again without the wire
protofire: icmp echo reply from 10.0.2.2, 17 byte(s), waited 1 time(s)
protofire: udp sent from port 40000, refused by 127.0.0.1: port unreachable, waited 1 time(s)
```

The driver's reads of the reply are checked against the request it sent, the
reply has to name this card's address and the address this boot asked about
so the line is evidence that a frame left, a frame arrived, and the frame that
arrived answers the question.  The two lines after it are the answer's second
half: the reply goes into `net`'s ARP cache, and the same question read back
answers from the table, which is why every later consumer of the gateway's
address resolves there first and the wire's ask count stays at one for the
whole boot.  The gate requires both lines on all four machines, the second
exact, because its tail is the one fact a lookup could not vary.

The last line is the ping: an echo request to the gateway, and a reply QEMU's
user-mode network built.  The boot matches the reply's identifier, sequence
and echoed bytes against the request it sent, so the line is evidence that a
packet another machine built parsed through `net`'s IPv4 and ICMP layers
checksum verified on the way in, which a packet this boot had written itself
could never prove.  A frame that is not the reply is skipped rather than
matched, because the wire carries strangers' frames and a match that could
not refuse one would claim the first thing that parsed.  The gate requires
the line on all four machines.

The last line is the datagram: one UDP send to a port on the gateway nothing
owns, and the refusal that comes back.  A port nothing listens on is the one
datagram a peer is guaranteed to answer, ICMP's port unreachable, carrying
the original datagram's first bytes.  The boot parses the embedded original
and reads its UDP header, so the port on the line came out of what the peer
echoed, not out of this boot's own constants: a datagram this stack built
was received, its header parsed, and its source port named back.  The
refusal's source address is `127.0.0.1`, which is the gateway's host side
QEMU's user-mode network speaking as the host it proxies to.  The gate
requires the line on all four machines.

**A boot in twenty lost the exchange, and the lost step was the ARP one.**

Two trees were booted 20 times each on aarch64, alternately, after a resend was
added to the datagram probe.  The tree without any resend failed once:

```
protofire: virtio-net arp request went unanswered after 41 turn(s)
Error: check failed: the serial log has no line starting with "protofire: virtio-net arp reply "
```

The failure was not the datagram.  The ARP request before it never got its
reply, so the boot stopped one step earlier and the UDP probe never ran.  The
tree with the three-send datagram resend failed 0 in 20, which is the direction
its commit claims and not a rate a 20-boot sample can separate from 1 in 20.
What that measurement does support is the attribution: **the loss is in QEMU's
user-mode network, not in the datagram's send**, because both trees lost the
same earlier exchange and only one of them touched the datagram.

**That attribution was wrong, and the section further down corrects it.**  The
loss was not the wire giving up on a request; it was the probe giving up on the
wire.  Its bound was a count of interrupts, and every interrupt on the CPU ends
one, so under load the count ran out in milliseconds and the exchange was
declared unanswered while QEMU's answer was still on its way.  Measured at eight
busy cores: 3 of 8 aarch64 boots failed here, and 0 of 8 once the bound became a
deadline on the machine's counter.  The resend is still worth having, a wire
that drops a request is a real thing, and it was not what that 1 in 20 was.

So the resend belongs in the ARP request, and that is where it went.  Measured
after: **20 of 20 aarch64 boots clean**, against 19 of 20 before.  The number
is the sample and not the defect's size, and it is written that way because 1
in 20 is what a 20-boot sample can just barely see.  A reader who wants a
tighter bound has to run more boots, not read a stronger claim here.

The resend is not a second exchange.  The request is the same frame every time,
because nothing about the question changes, and a reply is accepted on the same
terms whichever attempt produced it: the target hardware and protocol are this
boot's, and the sender's protocol is the gateway's.  The evidence line reports
how many times the wire was asked, so a boot that needed a resend says so
rather than looking like a clean first answer.

Two more things moved with it, and neither follows from "send it again".  **A
frame that is not the reply is skipped rather than fatal**: it used to end the
probe, so one stranger's frame on the wire was the whole exchange's verdict,
and that is also why a resend could not have helped before it changed.  **The
receive loop no longer re-posts a buffer**, because `receive_frame` posts one
as it hands a frame over; the call that was there grew the ring by one buffer
per frame read, and the argument printed beside it described a buffer loss that
the driver had already prevented.

**The resend was verified by forcing it.**  A correct boot answers on the first
question, so the second attempt would have been code no boot ever ran.  A probe
build that dropped the first reply produced `the wire asked 2 time(s)` and a
passing boot; the probe is not in the tree.  Without that step the resend would
have been implemented and never exercised.

Three defects were found by booting, and all three are recorded where they were
found because each was invisible to a host test and to every register read-back:

- **The notify region's multiplier was read from its `length`.**  Section
  4.1.4.4.1 makes the multiplier the dword appended *after* the capability
  structure; `length` is the region's size, as it is for the other two.  With
  the multiplier taken from `length` (0x1000 on QEMU's card) a doorbell landed
  at `off * 0x1000`, past the mapped BAR, and the boot died with
  `write past the mapped BAR` on its first transmit.
- **The header is twelve bytes, not ten.**  A probe that filled the frame with
  its own byte indices had the wire carry `2, 3, 4, …`: the card skipped twelve
  bytes of a buffer whose header the driver wrote as ten.  Two more probes
  pinned the number, a header descriptor declaring eight bytes shifted the
  frame to `4, 5, 6, …`, and a single buffer with twelve leading zeros
  delivered it whole.  The driver writes twelve now, and
  `drivers/virtio/net/src/header.rs` records which measurement decided it.
- **The receive path stripped the wrong header.**  With the card writing twelve
  bytes and the driver reading ten, the reply was on the wire, captured with
  QEMU's `filter-dump`, while the driver parsed the frame four bytes into its
  own ARP message and reported it as not an ARP.

**The card's receive queue has its own message, and it is the second identity in
the same table.**  On `riscv64-aia` both devices wire a queue to an IMSIC
identity, the block device's transmit queue to 200, the card's receive queue to
201, and the boot reports each device's count on its own line:

```
protofire: block message wired to imsic page 0x28000000, identity 200, vector 2, queue 0
protofire: net message wired to imsic page 0x28000000, identity 201, vector 2, queue 0
protofire: block completion message(s) taken = 6
protofire: network message(s) taken = 8
```

Two counts rather than one total is the claim: a sum would say a message
arrived without saying which device sent it.  The gate requires both lines
non-zero on this machine, so a boot that took one device's message and not the
other's fails rather than passing on a total.

**The wiring is one function for both devices now.**  It was a block-device
function that named identity 200, vector 2 and queue 0 in its body; the card
would have been a second copy of the table arithmetic, and a second copy is a
second place the same bug can hide.  `MessagePlan` carries the three numbers and
a name, `wire_device_message` carries the mechanism, and each device names its
own handler, a function pointer, because the registry stores one and the trap
path hands it the identity.  The compile-time assertions moved onto the list of
plans, which is also the only place a **pair** of devices can be checked for
sharing an identity: a per-device pair of assertions could not see the
collision.

**The independence was measured, not assumed.**  With the card's queue vector
left unset, a control that leaves the block device's wiring untouched, the
boot printed `net message wiring refused: ..., queue vector cleared, identity
enabled` and `network message(s) taken = 0`, while `block completion message(s)
taken = 2` did not move.  That is the evidence that the card's 1 is its own
queue's message, and not the block device's count reaching a second counter by
accident.  A first attempt at this control moved the card's *vector number*
instead of failing the write, and the count stayed at 1, a vector a device is
told about is a vector it sends to, whatever number it is, so the control had
not disconnected anything.

**The receive wait is bounded by the timer, and the wait itself has never run.**
The ARP exchange used to spin: a `spin_loop` poll with a turn count.  It now
checks the ring and, when it is empty, arms the machine's timer for a slice and
stops the core until an interrupt arrives, the card's message is one of the two
that can end it, and the timer's is the other.

Two things were measured about that loop, and only two:

- **The loop does end.**  With no receive buffer posted, the card has nowhere to
  put the reply and the loop gives up: the boot prints `virtio-net arp request
  went unanswered after 41 turn(s)` and **continues**, rather than stopping in a
  wait.  That is the difference between a bound and a count that can never be
  reached, the first version of this change counted turns and was killed by the
  checker's timeout instead, because `wait_for_a_wakeup` does not return without
  an interrupt.  What the bound *was* is the paragraph below, which corrects the
  word "bound" in this bullet.
- **The wait branch does not execute on this machine.**  The boot prints
  `virtio-net waited 0 time(s) for the reply`: QEMU puts the reply in the
  receive ring inside the doorbell write, so the ring is already populated when
  the loop first looks.  A frame's arrival does not depend on the message at
  all, measured by removing the card's queue vector, after which the reply
  still arrived and `network message(s) taken` read 0.

So the card's message is **delivered and counted, and the driver does not yet
wait on it in any boot this gate runs**.  That is "implemented", not "verified",
and it stays a gap rather than a claim: making the wait execute needs a machine
whose device completes asynchronously, which QEMU's user-mode network is not.
The count is what the message's own mechanism has for evidence, and it is
required non-zero on the AIA machine.

**The bound was a count of wakes, and a count of wakes is not elapsed time.**
Measured later, and it corrects the first bullet above.  Each turn waits for
*an* interrupt, and the timer's slice is only one of the things that ends one:
the card's message ends it, another CPU's wake IPI ends it, and the scheduler's
own preemption tick ends it.  So a loop bounded by the number of wakes it saw is
bounded by how often the machine happened to interrupt and not by how long it
waited.  With eight cores busy on the host the ARP exchange spent **123 turns
in 4.3 milliseconds** and failed 3 of 8 aarch64 boots, while its own comment
called that count two seconds.  The wire was not the problem: the boots that
failed here answered the request in 0.5 to 10 milliseconds when they answered
at all.

The repair is a deadline on the machine's monotonic counter, the same reading
`time::now` divides and the same register the scheduler's own deadlines use.
`WAIT_BUDGET_US` is the duration, `answer_deadline` converts it once per
exchange, and `past_deadline` is the loop's exit condition.  The turn count
stays as `TURNS_FALLBACK` for a machine whose counter reports no rate, which is
the one machine where a duration cannot be expressed at all.  Measured after:
**0 of 8 loaded aarch64 boots failed on the bound**, against 3 of 8 before, on
the same eight-core load.  Three host tests pin the arithmetic, and two of them
were confirmed to fail when the sum was replaced by the budget alone and when
`>=` became `>`.

### What the user-space half needed, and what it got

"Everything is a service" is a direction, and the user side is the larger half
of it.  When this section was written it listed four prerequisites, in the order
they blocked each other.  All four have landed; this is the honest scorecard,
with the evidence for each.

- The memory layer is **done**: `Mmap`, `Munmap`, `Brk` and `ReclaimPages` are
  served.  Evidence: the `program memory call` lines below.
- A process a program can start is **done**: `SpawnProcess` plus the six signal
  calls.  Evidence: `process 1 spawned /bin/shell as pid 5`.
- A way to reach the table from ring 3 is **done**: every declared number has a
  branch; the census command in `docs/roadmap.md` answers how many serve.
  Evidence: `syscall table installed, <n> number(s) served`.
- **A handle that can be given away** is **done**: `SendHandle` and
  `ReceiveHandle` over a per-process mailbox, narrowed by a rights mask at the
  move.  Evidence: `protofire: a handle moved to process N with rights 1`.

The last one was the one that mattered, and it is the one RFC 0005 served: a
service handle is a `Descriptor` variant carrying the rights it was granted,
and passing one between processes is what makes the service table a thing
programs use rather than a thing the boot fills.

**Memory.**  A program can ask for memory and get it.  `Mmap`, `Munmap`, `Brk`
and `ReclaimPages` are served from ring 3, four numbers that had none, and the
boot shows a program using two of them:

```
protofire: program memory call 67 answered 0x807ffff000
protofire: program memory call 92 answered 0x8040006000
```

`67` is `Mmap` and `92` is `Brk`.  The mapping's base is the last page of init's
own window, reservations count **down** from the top, because the image starts
at the window's base, an unmapped guard page sits above the image, the stack is
one page above the guard, and `Brk` grows up from the stack; growing mappings
down from the top keeps the two ends apart.  The break is one page past that
stack.  Both are addresses the kernel computed from
the program's own layout, and a kernel that had mapped nothing could not name
either, which is why the two lines are the evidence and not the fact that the
call returned.

The store is the other half: init writes a byte into the page it was given, and
the boot reaches its exit status.  A mapping the kernel reported but did not make
would fault there instead.

**The page below the stack is the image's own last page, not a gap.**  An
outside audit read that the page under the user stack is readable, and writable
on x86_64, as a missing guard page.  In the image the probe ran, that page holds
the program's own last segment bytes: `kernel/src/scheduler/core/life.rs` puts
the stack at `image_top + PAGE_SIZE` rounded down to a page boundary, and the
image ends inside that page, so the read is of mapped program bytes.  The store
that faulted on aarch64 and riscv64 is a write to a read-only page, which is the
protection working.  The x86_64 store that appeared to pass was the clear
`CR0.WP` recorded under Fixed: a ring-0 store skipped copy-on-write and landed
in a frame another process still maps.  `e4946adb` sets `CR0.WP` on every CPU,
and its external probe changed the other process's page in 10 of 10 boots before
and none after.  That observation is mapped image bytes plus a defect already
fixed, not an unguarded gap, and it does not by itself call for a layout
change.  It does not make every image's last page safe to cross, though: the
fault above is the protection working only when the last page is **read-only**.
When the image's last page is writable, the data and `.bss` page, a stack that
runs past its page writes into the program's own static data instead of
faulting.  Measured on riscv64, which is the reason the interactive gate hung
at `df`: the shell's `Text` value held a 1024-byte array on its one-page stack,
and `grep` and `df` pushed the stack into the `.bss` page below it and
overwrote the heap's bump state.  The next allocation asked `Brk` for a text
value, the shell spun in its panic loop, and `df` printed its header with
nothing after it.  `8e4f5ef9` moved that buffer to the `brk` heap.  The
one-page stack remains the layout, and [RFC
0051](rfcs/0051-guard-the-user-stack-with-an-unmapped-page.md) now leaves an
unmapped guard page between the image and the stack: `user_stack_layout`
moves the stack page, stack top and break base up one page, the guard owns no
frame, and a stack overflow faults instead of writing into the image.  The
full suite's `stack-guard` case proves it by writing one byte below the child's
stack page and reading `FAULT_STATUS` (139) from the wait.  On x86_64 and riscv64 the guard
also exposed the shell's eight-line history, its line buffer, the eval parser's
byte buffers and `source`'s saved positional set standing on the same one-page
stack as a deep eval frame; the shell now keeps the history, line and eval
buffers on the `brk` heap and the saved positional set in language state, and
`find_walk` no longer copies a path prefix per recursion.

`AddressSpace` changed to make room: the frame list was a fixed array sized by
what an **image** may weigh, and a heap has nothing to do with an image's size.
It is a `Vec` now and the bounds are two, `MAX_IMAGE_FRAMES` (65) for the
loader's budget and `MAX_OWNED_FRAMES` (4096) for what one space may hold.

**Raising that bound was not enough to raise it.**  Two stack arrays had been
sized by it while it was 65: `fork_from`'s page list (98 KiB at 4096) and the
exec path's (32 KiB).  The kernel stack has neither, and every riscv64 boot died
with a store page fault three frames below `USER_BASE`, reported as
`unhandled exception ... on cpu 4294967295`, because the fault had already
destroyed the register that names the CPU.  Both are sized by the image bound
now.  For the exec path that is the set of pages it describes; for `fork_from`
it is not, because its list is of every page the space maps, so a program whose
`Mmap` and `Brk` pages bring it past 65 cannot fork and is answered
`OutOfMemory`.

**Shared memory.**  Two processes can map one region and both see each other's
writes.  `ShmGet`, `ShmAt`, `ShmDt` and `ShmCtl` are served, four frozen numbers
that had no mechanism behind them, and `docs/rfcs/0001` is the decision:
a table from a key to a run of frames that no address space owns, an attach
that maps the region **writable with nothing marked copy-on-write**, and a
detach that frees only when the pool says it was the last owner.

That last clause is the whole difference from `fork`.  A fork makes two spaces
map one frame too, and it demotes the page and marks it, so the first write
gives that process a private copy; a region whose first write unshared would
not be shared memory.  The boot proves the difference rather than asserting it:
`/bin/init` makes and attaches a region, forks, has the child write through the
**inherited** mapping and exit without `ShmDt`, then has the parent read that
byte back from its own mapping:

```
protofire: program shared memory call 100 answered 0x4649
protofire: program shared memory call 101 answered 0x807fffe000
protofire: program shared memory call 102 answered 0x0
protofire: shared region crossed
```

`100` is `ShmGet`, `101` `ShmAt`, `102` `ShmDt`.  The one attach line is the
parent before the fork; the child uses that inherited address instead of making
a second attach.  The crossed line is the parent's own `WriteDebug`, reached
only when the byte it read was the child's.  A probe that mapped private copies
in place of the region's frames printed no line and exited 234, so the exercise
fails on its own claim.

Two defects surfaced here, both found by the boot and neither by a host test.
`fork_from` built the child with `AddressSpace::new`, whose window is `(0, 0)`,
so a forked child's every `Mmap` or `ShmAt` answered `OutOfMemory`: the window,
the break and the map cursor now travel from the parent, because a fork copies
the space and not just its pages.  And `IPC_RMID` only freed when the last
detach found the region marked, so a mark arriving **after** the last detach
left the frames in the pool; the frame census read `131071` where it reads
`131072`, and `mark` now frees a region with no attaches because there is no
later detach to do it.

The lifecycle around those calls is a state machine now.  `ShmGet` creates a
named key atomically, a `ShmAt` is counted as pending until its mapping
finishes, `IPC_RMID` refuses new attaches to a marked region, and an aborted
attach destroys a marked region that its own abort made vacant.  A fork keeps
shared pages writable and records one inherited attach per region instead of
demoting them with the private pages.  Exit and `exec` remove the region
attachments before releasing the old space; the switch that leaves the space
installs the next task's root or the kernel root first.  Generic `Munmap`
refuses a range that overlaps a shared attachment, so `ShmDt` remains the one
path that updates both the page table and the region count.  In a process with
threads each of these calls waits for its siblings to leave theirs, and answers
`Busy`, with nothing changed, when one does not leave in time.

**The file interface.**  A program can write, measure, list, move and remove.
Eleven numbers serve the filesystem now, `Write` (6), `CreateDir` (19),
`RemovePath` (21), `Stat` (27), `ReadDir` (28), `Rename` (29) and the five
`*At` forms (32–36), where a program could previously only open, read and
close, and `Write` printed a fixed line instead of writing anything.  The boot
execs a program that does the whole of it against the tmpfs and shows each
answer beside the call that produced it:

```
protofire: process 1 opened note.txt via descriptor 1
protofire: process 1 wrote 19 byte(s) to a file
protofire: process 1 opened note.txt via descriptor 1
protofire: process 1 stat'd note.txt via descriptor 1, kind file, size 19
protofire: process 1 created directory notes via descriptor 1
protofire: process 1 opened at.txt via descriptor 0
protofire: process 1 wrote 4 byte(s) to a file
protofire: process 1 stat'd at.txt via descriptor 0, kind file, size 4
protofire: process 1 renamed note.txt via descriptor 1 to kept.txt via descriptor 1
protofire: process 1 stat'd /tmp/kept.txt, kind file, size 19
protofire: process 1 removed scratch.txt via descriptor 1
```

The descriptor number on those lines is the table's, not the program's, which
is why the gate takes them as prefixes.  The checks the program makes on its
own are stricter than the lines: it compares the read-back bytes, the stat
record's kind and size, and the listed name against what it wrote, and exits
with a status that is not the greeting's byte when any of them disagrees
so the boot's `exit statuses 1 -> 116` is the whole program's claim, and a
broken step turns the gate red rather than printing something plausible.

The rights a descriptor holds are the open's: a `writable` flag recorded
beside `readable`, refused with `PermissionDenied` on a descriptor that did
not ask.  A create is the volume's own refusal when the volume cannot create,
not the lookup's miss that prompted it.  A rename whose two names resolve to
different filesystems is refused outright, the alternative is a copy and a
delete, whose halfway failure is the one outcome a rename exists to make
impossible.

The `*At` forms anchor on a descriptor, and the anchor is the descriptor's
record: every open now records the path it resolved to, because a node knows
its own last component and nothing of the namespace above it.  An absolute
path bypasses the anchor; the `AT_FDCWD` sentinel anchors at the caller's own
current directory, which starts at `/` and is what `SetCurrentDir` moves;
anything else resolves against the directory the descriptor was opened
from.  A file, a pipe end, or another process's descriptor is not an anchor.

Two defects the first ring-3 exercise found, both recorded because a gate
that had never called these numbers was green through both:

- The five `*At` handlers were wired but **never registered** in the boot's
  table, a silent python replacement in the change that added them skipped
  `boot.rs` and nothing in that change's gate called the numbers.  The first
  program to call one got `NotImplemented`, and the probe that found it is
  the reason the registrations carry a comment.
- A program linked as PIE routes calls to its own library symbols through a
  GOT whose slots are filled by `R_X86_64_RELATIVE` relocations the loader
  does not apply.  The first image big enough to make the linker route a
  `bcmp` that way died jumping to address 0.  init now links `-no-pie`, which
  resolves those slots at link time, honest for an image whose load address
  the linker script fixes, and the flag lives in the command that builds
  init, not in the target's config, so the kernel's own relocatable build is
  untouched.

One entry-assembly defect fell out of the same exercise, on the memory side
of the boundary: x86_64's `iretq`-into-ring-3 left the kernel's own selector,
flags and hand-over pointer in the three registers a program's arguments
travel in (`rdi`, `rdx`, `rcx`, measured), because `iretq` changes rings and
touches no general register.  Every program's first `Write` therefore carried
a length the kernel was right to refuse.  The entry zeroes the program's
registers now, the same clean slate `Context::user` builds and the trap
epilogue restores everywhere else.

The boot's policy grew the permission these calls are policed by: the system
label may read and write unlabelled files, the scratch zone **and** the user
data zone, because `/tmp` is not unlabelled and `/data` is not either: the
layout resolves them to `MAC_TYPE_TMP` and `MAC_TYPE_USER`, and the shell
reads and writes its user's home under `/data/users/guest`.  Without the
`MAC_TYPE_USER` rule `ls /data` answered `PermissionDenied` and looked like an
empty directory with an error.  The rule's permission field is a set, which is
what makes read and write one rule per object; two `add_rule` calls with
`replace` on would have displaced each other, and the first attempt did
exactly that, the boot's own allow probe printed `MISPOLICED`, which is what
caught it.

**The process model.**  A program can start a program, and processes can
signal each other.  Seven numbers serve the level, `SpawnProcess` (25) and
the six signal calls (`SendSignal` 40, `WaitSignal` 41, `SetSignalHandler`
104, `SetSignalMask` 94, `SigReturn` 134, `SigSuspend` 135), and the boot's
`init` runs the whole of it: it starts `/bin/shell`, the child announces
itself with a signal, the parent delivers one to the child's **own handler**,
and each child exits with the greeting's length.

```
protofire: process 1 spawned /bin/shell as pid 5
protofire: process 5 sent signal 10 to process 1
protofire: a signal wait answered signal 10 from process 5
protofire: a suspend answered signal 10 from process 6, mask put back
protofire: every program exited, 19 exit(s), 4456 tick(s), 82 switch(es), 2 signal delivery(ies)
```

The spawn shares one image construction with `exec`, read, parse, map,
stack, exec block, and the child inherits nothing: a fresh process opens
its own files.  The signal's ring is the target's own, eight deep, FIFO,
carrying the sender **with** the signal; a masked signal stays queued and a
wait skips it, which is what a mask means.  A handled, unmasked signal is
**delivered**, the target's context redirected to the program's handler at
the one moment the kernel owns the frame, with the whole displaced context
kept for the handler's `SigReturn`, because a delivery that is not
transparent is a corruption: the measured case was a resumed flow reading
through a base register the handler's own `ecall` had overwritten, one
instruction past an address computation the delivery's resume had skipped.

Two defects the first boot of this found, both in code the signal demo was
the first to exercise:

- The riscv64 trap path destroyed the program's `x5` and `x6` **twice
  over**, the head computed the hart id in `t0`/`t1` before saving them,
  and the epilogue spent the same registers on its own return after
  restoring them.  Every `ecall` cost the program two registers, and
  nothing noticed while the only programs were machine code that reloaded
  before every call.  The shell's compiler kept a value in `t0` across one.
- `preempt` declined to switch when no other task was runnable, and a
  delivery rode the switch, an armed child spinning as the only runnable
  task never got its delivery, and the boot hung with both processes
  waiting for each other.  The delivery now moves without a switch, which
  is what it is: the signal's arrival, not a scheduling decision.

The `user_abi` crate is the other structural fact of the level: the
wrappers every program compiles against, with the numbering derived from
the ABI's own enum, a number that moves in `abi` breaks the program
side's build rather than drifting until a host test notices.

Verified by the lines above on every machine, by the gate's required lines
for the spawn, the two waits and the suspend, and by `protofire: syscall
table installed, N number(s) served` -- the registry's half, with the rest
being the numbers `process/` serves itself.

**A shell that runs commands, and the console read behind it.**  `/bin/shell`
buffers the bytes the keyboard sends, submits a line on `ret`, and serves six
commands: `help`, `echo`, `pwd`, `ls`, `cat` and `exit`.  Its layout table is
the program's, holds the letters, the digits and the punctuation, and treats
shift as state, so a path can be typed.  It prompts before every line it reads,
a `$` on a line of its own, because the console's output is the kernel's own log
and a prompt without its newline would be glued to whatever the kernel printed
next.  It redirects both ways: `>` and `>>` send a command's output to a file, and
`<` names where a command that reads reads from, over one output sink and one
input sink that are each either nothing or a descriptor.  So `echo hi
> /tmp/redir` writes and `cat` reads back what the other wrote, and
`cat < /greeting.txt` prints the greeting through a descriptor the shell opened
rather than a path the command was given -- `cat` is the one command that reads,
so it is the one `<` serves.  One line may carry both kinds, because the parser
walks the line as segments between unquoted operators, and a second operator of
one kind is refused rather than resolved by order.  A `|` joins two commands
through the kernel's own `Pipe`: the left command's sink is the write end, the
write end closes, and the right command reads to the end-of-file that close
makes, so `echo piped | cat` prints what the pipe carried.

The pipe's first ring-3 read caught a kernel defect in the open: the pipe
branch of `Read` took the buffer from the offset slot, which a ring-3 caller
carries as `READ_OFFSET_CURRENT`, and the boot's own pipe reader had never
noticed because its frames are hand-built machine code.  The branch takes the
ABI's own slots now, and the three boot readers take them with it:

```
protofire: pipe made, read 6, write 7
piped
```

`piped` on the console is the read end's, and it cannot be the echo's, because
the echo's sink was the pipe.

**History is the line editing a log console can show.**  The shell keeps the
last eight lines it ran in `libs/shell-core/src/history.rs`, oldest first, a full
array dropping its oldest by copying down; `up` names the line before the one
on screen, `down` the one after, and Ctrl-U forgets the line being typed.  A
recall puts the line's bytes in the buffer, where backspace and typing reach
them, and a submit records the line unless it is the same bytes as the newest,
because a recall-and-resubmit would queue one line twice.  The walk's evidence
is a count: `echo rematch` runs once, `pwd` after it, `up up ret` runs the
first again, so `rematch` twice on the console is the walk's own work.

```
rematch
kept
```

`kept` is the kill's: `echo ghost` was typed and forgotten with `ctrl-u`, and
the line that ran was `echo kept`, which a shell without the chord would have
answered as one long argument.  The arrows' first boot caught a second kernel
defect: the HID report processor injected a make code on every report that
carried its key, so a key held across two polls typed twice, and the walk asked
for two lines named four.  It injects on the press transition now.

**The environment is one record the kernel writes.**  `PATH=/bin` sits in
every exec block after the arguments, the pointer at `[sp + 24]`, because
there is nothing to inherit -- the boot's first program has no parent that
typed one -- and no call to set one.  `EnvCount` answers the record count and
`EnvValue` copies a record, both about bytes the kernel really wrote; `init`
reads the pair back and the shell's `env` prints it.  A spawner-passed
environment would be a third word on the spawn calls, an ABI decision for 1.0.

```
PATH=/bin
```

The exec block grew to 512 bytes for it: a worst-case legal spawn needs 300
bytes from the block's header, and the 256 the first version reserved a
worst-case spawn would have written past the block's top and into the
hand-over push the size exists to protect.  `EnvValue` serving moves the
census, which `docs/roadmap.md`'s command answers.

**A supervisor holds what `init` declares.**  `/bin/service_manager` is the
image's third program, started last on purpose -- everything the gate types
has been read by the time it runs, so its shells are the only readers left.
`init` names the service in the spawn argument; the manager starts it, answers
the announcement, waits for the exit, restarts it once under a bounded policy
(a service runs at most twice), and gives up on the record.  The announcement
convention is kept by the manager toward its own children and not by `init`
toward the manager: a child tells its parent it is up, and what `init` holds
the manager to is the exit.  The restart and the second exit are the lines no
kernel path prints, which is why the gate requires them:

```
service_manager: the policy owes it another run, 2 of 2
service_manager: the service exited with status 23, 2 run(s) done
```

The boot's reaped count rises from 21 to 25 with the supervisor and its two
runs, and to 26 once the transfer and the RFC 0008 narrowing each fork a
receiver as well.  The frame total beside it is unchanged.

**A handle moves between processes, and the move is the RFC's own.**  `init`
opens the clock by name, submits, forks a child that parks in `ReceiveHandle`,
and sends: the donor's slot goes, the child's mailbox gains the handle, and
the child's own two readings must not go backwards against the donor's.  The
parent's next submit is refused, which the program asserts with its exit,
because a move that left the donor's slot in place would be `Dup` under
another name.

```
protofire: a handle moved to process 22
protofire: a handle received from process 1
protofire: a handle gave its service away
```

**A handle carries rights, and a donor narrows them.**  RFC 0008's mask: each
descriptor's rights live in a parallel array beside its slot, derived at
insert from what the variant means -- a file's from the two booleans its open
recorded, a service's `READ`, everything else the full set -- and narrowed
only by a transfer.  `SendHandle` grows a third word, the mask the donor
grants, and refuses a grant outside what it holds **before** the take, so a
refused grant leaves the table as it was.

The four ways a handle multiplies are all copies and never grants, and two of
them were widening until a test said so: `duplicate_for` and `inherit` both
went through `insert`, which derives the mask from the variant and would hand
a `Dup` or a fork the wider default a narrowed handle had been granted away
from.  `a_duplicate_copies_the_mask` failed with 3 where it wanted 1, and the
two paths take the source's mask now.

```
protofire: a send refused a grant outside the donor's rights
protofire: a narrowed handle refused a write
```

The first line is the pre-take check, and the program asserts the handle is
still its own afterwards by reading through it; the second is a handle the
recipient received granted `READ`, refusing the write its mask does not carry.

**The device behind the trait, and the bytes its request carries.**  The
boot's own block device is the table's second entry, under the name `block`,
over the same `Arc` the volume mounts on -- the card when the bus has one, the
in-memory device when it does not, one name either way.  `init` opens it twice,
submits a read of sector 0 through each handle, and asserts the two readings
agree and begin with the volume format's own magic, which is the one check a
program can make that says a device answered twice with its own bytes:

```
protofire: service handle opened for "block"
protofire: a block read answered 512
protofire: the two block reads agree
```

The request the kernel builds carries the tree's own shape -- the operation in
the token, the buffer's address and the length in the two words -- with one
owner changed: the buffer is a **bounce**, kernel memory the submitter's record
owns for the request's life, and the copy back to the caller's buffer happens
after the completion is taken, in the task that owns both ends.  A user pointer
never enters a request, nothing is borrowed across a wait, and the queue's
fixed entries hold one address.

The submit is the first deferring service: the transfer is handed to the
device, the bounded polls a submit affords run first, and past them the task
parks on the service's own key -- the key the install issued, the wake the tick
names after a poll that produced the completion.  The idle loop polls between
waits for the boot whose every task is parked.  The device's own interrupt
stays what it was, a count; the park line printed in five of six boots, so the
gate requires the answers and the log names which path ran.

The copy back does not take a fault on purpose: a fork demotes the caller's
writable pages, `user_range` admits the demoted page as the logically writable
thing it is, and the resolve runs **explicitly**, page by page, before the
copy.  Measured on riscv64, where the faulting form of the same resolve killed
the kernel with a write to a stack address and this form resolves the same page
the way the aarch64 fault path always has.

Its syntax lives in `libs/shell-core/src/line.rs`, beside the layout table and for the
same reason: what turns typed bytes into words is a program's decision, and a
parser is testable without a boot.  Eleven host tests run in a second, and the
interesting one is the defect that made the module.  A command's argument is the
rest of the line after the first run of spaces, so `cat /tmp/a b` was never
ambiguous; the redirection was, because it scanned for `>` with no notion of
quotes.  `echo "a > b"` was read as a command writing `b"` into a file and
echoing `"a`.  Quoting is **additive** rather than a second language: a `"` run
keeps every byte inside it, an unterminated quote is refused instead of guessed
at, and `cat /tmp/a b` and `cat "/tmp/a b"` reach the same file.

The gate types the line the old parser read wrongly and requires its answer, and
it types a quoted path with a space in it, writes through it and reads it back:

```
a > b
protofire: process 5 opened /tmp/q u
quoted
```

`a > b` on a line of its own can only be printed by a parser that skipped the
quoted run; `opened /tmp/q u` is the kernel's own line for a path whose space
survived dequoting, and `quoted` is that file's content read back.  With the
quote-skipping deleted from `find`, the boot fails the gate with
`the serial log has no line "a > b"`, which is the mutation that keeps this
paragraph honest.

**Arguments** are the kernel's other contribution to the level.  `SpawnProcess`
and `ExecProcess` take a caller's string in the word that used to be reserved
zero, the exec block carries it to the new image, and `ArgCount` and `ArgValue`
answer it unchanged: one string, not a list, because splitting is quoting's job
and quoting is a program's decision.  `init` starts one shell with nothing and
one with `second-child`, and the second prints

```
protofire: shell was started with 'second-child'
```

which is the spawner's bytes, the exec block's copy, the task's copy and the
syscall's answer, in that order.  The gate requires it.

`ReadConsole` **parks**, and its third argument is a timeout in microseconds
where zero waits for ever.  The key it hands over is the driver's byte and not a
character, by decision: a PS/2 scancode from the USB keyboard and an evdev code
from the virtio one are different numbers for the same key, so a table in the
kernel would be the kernel choosing a layout for every program.  The shell
carries the table, and one line proves the whole path and the split:

```
protofire: shell read console byte 1e, character 'a'
```

`1e` is PS/2 Set 1's make code for `a`, so a key travelled from the emulated
device through the driver, the queue, a wake, a park and ring 3; `'a'` is the
shell's own table reading it.  The gate types `a`, then `ret` to submit it, then
`help`, and requires `shell: no such command: a` and `help                this list`,
which together say the loop buffered, submitted, parsed and ran.

Three things this needed, and each was a defect measured rather than reasoned:

- **A relative timeout recomputed on the re-entry is a new wait.**  A park is
  the rewinding kind, so the wake re-executes the call; converting the timeout
  again on that pass made the loop park, wake, compute another second and never
  see its deadline expire.  The log was `console parked a reader on its key`
  repeated until the checker's window ran out.  The repair is `Task`'s deadline
  slot: the first entry converts and stores, the re-entry takes that reading and
  asks whether it has passed.  It is the epoll wait's mechanism, not a second
  one.
- **Two shells and one key is a parked reader.**  A boot starts `/bin/shell`
  twice and the host types one key, so a reader with no deadline parked the
  second shell for ever and the boot never finished.  The deadline is what makes
  that safe: the second reader returns zero.
- **A machine with no keyboard has no key coming, and it says so.**  aarch64 and
  riscv64 are configured with no keyboard at all, so `ReadConsole` asks both
  drivers and answers an immediate zero there rather than waiting out a deadline
  that no device can satisfy.  That is "nothing can be typed", which is what
  such a machine has to offer and not the same answer as a caller's own timeout.

**The clock and the generator.**  `GetTimeOfDay` (70), `GetRandom` (75),
`SystemInfo` (53) and `AbiInfo` (39) answer from three different places, and
the boot says which of them it has: the machine's counter divided by the rate
the machine reported, a ChaCha20 stream seeded from that counter, and the
scheduler's own counts.  `init` reads the clock twice, a reading, then
another after work, and the pair must not go backwards, draws two blocks of
randomness that must differ, and reads both records back against the ABI's own
constants.

```
protofire: time origin 0x76344d6e at 2612 MHz
protofire: random seeded, two reads differ
protofire: process 1 read the clock, 16 byte(s)
protofire: process 1 drew random bytes, 16 byte(s)
protofire: process 1 asked the ABI, 24 byte(s)
protofire: process 1 asked the system, 64 byte(s)
```

The time is an interval and not a date: the origin is the reading the boot
saw, recorded once, and every answer is measured from it.  `CLOCK_REALTIME` is
defined and refused with `Unsupported`, because a real-time clock needs a
device driver this kernel does not have and a plausible timestamp nobody read
is worse than an error a caller can act on.

The generator's seed is **timing**, and `docs/roadmap.md` carries the honest
sentence: there is no `RDRAND`/`RDR` probe here, so the bytes are fit for a
nonce, a salt or a shuffle and not for a long-lived key an attacker is
motivated to recover.  Six readings with a spin between them, hashed with the
origin on the end; the stream re-keys from its own state every 1024 blocks, so
an early output does not yield the later ones.

Two defects the first ring-3 boot of this found:

- `AbiInfo` names its record in `a0`, and the intercept read the record and
  length from `a1`/`a2`, the pair every other call in the group uses because
  they have a selector in front.  The length word was validated as an address,
  the range check refused it, and the program exited 200, which is the status
  `insist` uses for a refused call: indistinguishable in the log from a kernel
  that serves nothing.  The refusal prints its own line now.
- The `crypto` dependency the generator needs was absent from `kernel`'s
  manifest, so the module compiled on the host, where `fill` is never called
  and failed only for a target.

Verified by the six lines above on every machine, by the gate's required lines
for all four calls, and by `protofire: syscall table installed, N number(s)
served`.

**The second CPU.**  A task is not pinned, so one that is preempted or woken
is placed again, and the boot counts and names the placement.  Placement
follows a rule rather than the rotation: a task the asking CPU last ran is
offered back to it first, a task no CPU has run comes next, and a task another
CPU ran is taken only when neither exists, the **steal**, which is the one
placement that migrates.  Measured on the same image: `task migrations` read 6,
9, 9, 7, 7 and 16 on six boots before the rule, and 1, 1, 2, 3, 3 and 3 after
it, against 12 to 16 `task placings home`, which is the rule's preferred arm
running, not merely a lower number.

Verified by `hart 1 online`, `ipi to 1 other cpu(s), taken`, `cpu 1 runs process `,
`program ended on cpu 1`, `parallel, programs ended on `, `task migrations `,
`task placings home `, `address spaces reaped 6, `, and `tlb shootdown `.

**A queue per CPU is not a gap, and the measurement says so.**  The offer of
work is still the lock's: every CPU scans the same list rather than taking from
a queue a shard filled toward it.  That is a shape worth changing only if the
scan costs something, so it was measured rather than assumed.  Counting every
candidate the two rotation scans look at, over six boots of the same image:

| boot | switches | candidates scanned | steals |
|---|---|---|---|
| 1 | 23 | 155 | 3 |
| 2 | 24 | 120 | 1 |
| 3 | 29 | 124 | 2 |
| 4 | 24 | 110 | 2 |
| 5 | 28 | 147 | 2 |
| 6 | 23 | 155 | 3 |

Five to seven candidates per placement, with four tasks in the machine and a
hard ceiling of eight: the scan is two linear passes over an array that fits in
a cache line.  Sharding would move that cost, not remove it, and would add a
steal path between queues, the same migration, one indirection further away.
What would change the arithmetic is a machine with many more runnable tasks than
CPUs, and nothing here has that yet.  So the shape stays, and the number is
recorded so the next reader can see it was measured.

Exited programs' spaces are now released at the switch that leaves them.  The
earlier boot-end rule existed because a CPU with no next task kept the finished
program's root installed; release then faulted 186 times in six boots of eight.
The idle path now installs the kernel root before release, and a switch to a
next task installs that task's root first.  This also removes the eight-entry
bound on spaces replaced by `exec`.  The boot requires
`address spaces reaped at switch = 21`: all twenty-one finished process spaces
took the normal path, and none was merely collected by the final fallback
sweep.  The count moves with the boot's program count, and this paragraph names
the number the gate reads today rather than the ten it read when the rule
landed.

The last two hot paths from the performance review were measured and left
alone.  A temporary counter in `epoll::registered` and in `net::pump`, removed
after the run, reported one x86_64 boot:

```
BENCH epoll registered calls 44 instances 4
BENCH net pump calls 781 bytes 1182434
```

The boot took 40418 ticks at 100 microseconds each, about four seconds.
Forty-four calls cloned four instances in total, so most expiry passes found
an empty registration list; a cached iterator would add invalidation to a
list nobody is asking about.  The pump's 781 calls allocated 1514 bytes each,
about 1.18 MB across the whole boot.  That is a real count but not a sustained
server workload, and reusing the buffer would make one frame owned by several
callers with different locks.  That is an interface decision needing an RFC,
not something a four-second boot justifies.  No code or gate line changed for
either path; the numbers are here so the next reader does not measure them
again from scratch.

## The eight-core hot paths

The two hot paths measured above came from a two-CPU boot with three programs.
That is not the shape of a full compile, so the five paths from the later
review were re-measured with the constants the kernel actually uses. RFC 0030
also decided that this tree does not run glibc rustc/cargo, so the workload
cannot be booted here. The measurement is therefore a host proxy, not a
Protofire boot: eight threads pinned to CPUs 0 through 7, 512 cache slots,
512 tasks, 512 path names, 20,000 operations per thread, three runs, using the
loop shapes in `kernel/src/deferred.rs`,
`kernel/src/scheduler/core/switch.rs`, `fs/src/pyrofs/path.rs` and the
allocator's lock. A result below is a statement about that shape, not
about a kernel line being slow on a real compile.

Raw lines, pinned with `taskset -c 0-7`:

```
RUN 1
BENCH008 host threads=8 ops/thread=20000 slots=512 tasks=512 cpus=8 files=512 rounds=20
BENCH008 registry calls=160000 lock_ms=10.925 deferred_steps=274432 file_bytes=1280000 wall_ms=5984.656
BENCH008 pid calls=160000 lock_ms=246.065 wall_ms=33.891
BENCH008 scheduler calls=16000 scan_steps=872063 lock_ms=75.693 wall_ms=9.716
BENCH008 path lookups=20480 comparisons=5253120 wall_ms=30.665
BENCH008 heap_mac calls=160000 lock_ms=421.290 wall_ms=54.335
RUN 2
BENCH008 host threads=8 ops/thread=20000 slots=512 tasks=512 cpus=8 files=512 rounds=20
BENCH008 registry calls=160000 lock_ms=11.788 deferred_steps=274432 file_bytes=1280000 wall_ms=5917.116
BENCH008 pid calls=160000 lock_ms=261.714 wall_ms=34.735
BENCH008 scheduler calls=16000 scan_steps=872090 lock_ms=77.606 wall_ms=9.999
BENCH008 path lookups=20480 comparisons=5253120 wall_ms=32.164
BENCH008 heap_mac calls=160000 lock_ms=441.453 wall_ms=57.033
RUN 3
BENCH008 host threads=8 ops/thread=20000 slots=512 tasks=512 cpus=8 files=512 rounds=20
BENCH008 registry calls=160000 lock_ms=10.995 deferred_steps=274432 file_bytes=1280000 wall_ms=5579.467
BENCH008 pid calls=160000 lock_ms=259.083 wall_ms=34.973
BENCH008 scheduler calls=16000 scan_steps=872041 lock_ms=75.429 wall_ms=9.631
BENCH008 path lookups=20480 comparisons=5253120 wall_ms=30.638
BENCH008 heap_mac calls=160000 lock_ms=426.495 wall_ms=55.100
```

Medians of the three runs:

| Path | Calls and steps | Time inside the lock | Step or call cost | Decision |
| --- | --- | --- | --- | --- |
| `REGISTRY` plus deferred scan | 160000 calls, 274432 scan steps | 11.0 ms | 0.069 us per call, 1.72 scan steps per call | Leave |
| Two `current_pid` locks | 160000 calls | 259.1 ms | 1.62 us per call | Leave, revisit with a real workload |
| Scheduler pick | 16000 calls, 872063 scan steps | 75.7 ms | 4.73 us per pick, 54.5 steps per pick | Leave |
| PyroFS path and `read_dir` | 20480 lookups, 5253120 comparisons | not lock-bound | 256.5 comparisons per lookup, 30.7 ms for 20 rounds | Leave |
| Heap plus two MAC locks | 160000 calls | 426.5 ms | 2.67 us per call | Leave |

1. **`REGISTRY` and the write-back scan: leave.** 160000 dispatches across
   eight threads spent 11.0 ms inside the shared lock, about 0.069 us each.
   The 512-slot scan ran 274432 steps, 1.72 per call, from the 300-call period.
   The harness's 5.9 s wall time is file work, not lock serialization: it read
   1.28 MB in 20000 small-file operations per thread. Sharding the registry
   changes the registration and dispatch interface, which needs an RFC, and
   this measurement gives no reason to start one.
2. **Two `current_pid` locks: leave, but name it as the next thing to watch.**
   A pure-CPU phase with two scheduler-lock acquisitions per call spent 259 ms
   over 160000 calls, 1.62 us each. That is larger than the registry lock
   because no file syscall lets a thread yield between acquisitions. The
   deferred scan's 1.72 steps per call is the cheap half. Dropping one of the
   two reads would change what the shootdown wait is allowed to observe, which
   is a correctness interface rather than a local optimisation, so no change
   belongs in this issue.
3. **Scheduler scan and `wake_blocked`: leave.** 16000 picks made 872063 steps,
   about 54.5 per pick, with 75.7 ms total lock time, 4.73 us per pick.
   `wake_blocked` still walks every task, and a wait queue is exactly the
   mechanism this issue forbids introducing. This scan is the first place to
   revisit if a task-heavy workload is ever measured on Protofire, but a
   per-CPU run queue or a wait queue needs an RFC before code.
4. **PyroFS path and `read_dir`: leave.** 20480 lookups over 512 names made
   5253120 comparisons, 256.5 per lookup, and 20 rounds of lookup plus indexed
   listing took 30.7 ms. A dentry cache needs invalidation rules for create,
   rename and delete, which is an interface decision. Tens of milliseconds for
   a directory far larger than the boot's does not justify those rules.
5. **Heap, `TABLES` and MAC locks: leave.** 160000 allocate and free pairs with
   two MAC checks spent 426.5 ms inside locks, 2.67 us per call. The `TABLES`
   lock has the same global-mutex shape but was not exercised because the
   harness has no fork or mmap path. The heap lock is the largest cost in this
   proxy, yet changing allocator ownership or the two MAC checks changes
   interfaces every syscall uses. That needs a workload on this tree and an
   RFC, not a change made from a host proxy.

No code, gate line or baseline changed for any of the five. The harness and
the raw log were transient to that measurement session; the lines above are
the same bytes, so the argument does not depend on a file outside the tree.

## The load boot's four cases

RFCs 0031 and 0032 put a bounded native load in the boot tier: one program forks and
waits, round-trips a file, walks a directory of files and churns mapped pages,
each with a begin line, one terminal line and its own monotonic budget. One
boot per image, four CPUs, `check-load --machine <m>`:

```
check-load cpus: 4 (host smp 4)
check-load case: fork-wait pass
check-load case: file-roundtrip pass
check-load case: path-walk pass
check-load case: alloc-churn pass
check-load passed: <machine> 4 of 4 cases passed
```

That same four-line verdict, all pass, came from x86_64, aarch64, riscv64 and
riscv64-aia; each boot is one log, and the summary is that log's own count,
not a number carried across runs. A fixture test removes one case's terminal
line and the matcher names that case, so a wall of green text cannot stand in
for a verdict.

RFC 0034 adds the first line above. The load program prints the kernel's own
online CPU count, and the gate compares it with the four CPUs QEMU started.
A kernel that came up on one CPU can no longer pass as a four-CPU load by
running the cases one after another. The comparison is an equality against a
host value, not a range or a score.

The budget is calibrated, not guessed. One instrumented x86_64 boot printed
each case's monotonic elapsed seconds: fork-wait 5, file-roundtrip 5,
path-walk 0, alloc-churn 12. The 60-second per-case budget leaves several
times the slowest observation and still bounds a slow emulated host. A case
that reaches it is stalled, not merely slow.

The load found two defects a short boot would not. Fork-wait first parked
the parent on its own pid: it passed a child's byte-slot mark to
`wait_process_of`, and mark 1 is the parent, so the case never terminated.
File-roundtrip then made the third create/remove cycle underflow a directory's
nlink in `fs/src/tmpfs.rs`, because removing any node charged the parent as
if it were a directory; the comment beside the charge already said only a
directory should. Both are fixed in this tree, each with a regression test
that fails when the fix is reverted.

A later reading of the case bodies found three gaps in the claim above, and
all three are closed. `fork_wait` read `base + slot` on every batch while the
children wrote `base + done + slot`, so only the first batch's bytes were
actually checked. It now reads each batch's own slots and compares them with
the marks the children exited with. `path_walk` took a budget but never
called `Budget::stop`; it now checks the deadline at its file-count bound.
`run_case` gave every case one program-wide start; it now starts each case's
clock when that case begins, so a slow earlier case cannot spend a later
case's budget.

The read-offset fix was mutation-tested on x86_64. One variant let only the
first batch write the shared page. With the old offsets `check-load
--machine x86_64` still reported 4 of 4 cases passing; with the corrected
offsets it named `fork-wait: fail answer`. The restored tree reported 4 of 4
on x86_64, aarch64, riscv64 and riscv64-aia.

**A damaged free block is refused rather than fed to the size-class mapping.**
A free block reached through a bitmap bit can carry a zero, undersized or
unaligned size header; `mapping` asserts its minimum size in debug and
underflows in release, and scanning a volume with many small files is how such
a header is reached.  `retry_class_size` rejects those sizes, logs the damage
through the kernel diagnostic, and advances the search by the class the request
derived, so the allocator answers `OutOfMemory` or keeps searching instead of
panicking on corrupt metadata.  A host test pins the zero, undersized and
unaligned cases and lets an honest size through.

## The system-test boot

RFC 0043 adds a sequential case list beside the load: `systest` runs at the
first-program path, speaks the same begin/pass/fail lines RFC 0032 fixes, and
keeps its cases in their own paths. The quick suite is one boot per machine:

```
system-test case: process-lifecycle pass
system-test case: wait-scope pass
system-test case: wait-order pass
system-test case: orphan-reap pass
system-test case: file-roundtrip pass
system-test case: dir-roundtrip pass
system-test case: ipc-roundtrip pass
system-test case: error-arguments pass
system-test case: metadata-records pass
system-test case: signal-terminates pass
system-test case: kill-releases-a-writer pass
system-test case: thread-lifecycle pass
system-test case: query-wait-reason pass
system-test case: query-zombie-and-threads pass
system-test case: query-name pass
system-test passed: <machine> 15 of 15 cases passed
```

RFC 0044 adds the three wait cases to the quick list: scope by parenthood,
exit order for the anonymous wait, and orphan reaping.  RFC 0046 adds
`signal-terminates` and `kill-releases-a-writer`, RFC 0048 adds
`thread-lifecycle`, and RFC 0049 adds `query-wait-reason`,
`query-zombie-and-threads` and `query-name`.  `cargo xtask system-test
--machine <m> --suite full` adds `process-table-limit`, `many-files`,
`large-write`, `thread-churn` and `identity-drop` for p3. The first quick boot found `FileTimestamps` missing from
the ring-3 argument decoder in `kernel/src/process/io/registry.rs`: the handler
and table slot existed, but every program that called 207 got
`NotImplemented`. The metadata and error cases failed as `fault` and `answer`
until the call was decoded; all four machines now pass quick, and x86_64
passes the full suite.

**One dispatch table, and decode separated from execution.**  Every ABI number
now has one entry in `kernel/src/process/dispatch.rs`, and `serve_inner`
contains no number comparison: it converts the raw word with
`SyscallNumber::from_number` (generated with `ALL` from the same declaration
as the enum) and dispatches from the table.  A lifecycle or signal call has a
decode function that validates the six words against a `UserMemory` view and
returns a typed request, and an executor that runs the request against an
`Execution` context and a `Diagnostics` sink; ring 3 and the host tests call
the same two functions.  The other families are table entries naming their
existing family function, and thirteen numbers whose registry handler has no
ring-3 decoder are explicit `NotImplemented` entries carrying the reason.  The
`FileTimestamps` (207) path is a typed entry too, with a host test that decodes
a valid call, rejects a short record and a bad pointer, and carries the
recorded timestamp request through the executor; removing its table entry or
decoder fails that test instead of a boot.  [RFC
0047](rfcs/0047-split-ring-3-decoding-from-execution.md) is the decision.

## The interactive shell boot

`just shell-x86_64`, spelled `cargo run --offline --quiet -p xtask -- shell
--machine x86_64`, builds an image with the shell at the kernel's
first-program path and gives the terminal to it. The terminal is **QEMU's
serial port**: `-serial stdio` puts this terminal in raw mode, and the guest
reads the bytes with `ReadSerial`, which the kernel serves from a queue its
deferred poll fills from the UART. The shell sees a zero parent, skips the
self-check shell's signal handshake, and stays until `exit`.

The resident shell sleeps two hundred milliseconds so the boot's last two
lines land above the prompt, and then writes its prompt with
`WriteConsole`: a line of its own, not the kernel log's line, so the `$ ` and
each echoed byte appear as they are typed rather than with the Enter that ends
the line (RFC 0038).  The log file keeps every boot line, and
`just run-<machine>` shows them without a terminal.  A session looks like a
terminal, because the program owns the echo and the editing (RFC 0037):

```
protofire: interactive shell ready
$ help
help                this list
echo <text>    print the text
$ echo hello
hello
$ exit
protofire: address spaces reaped 4, 131072 frame(s) free
```

The shipped boot, `init`, the supervisor and every gate row are unchanged: the
spawned shell keeps `ReadConsole`, the PS/2 scancodes and its one-second idle
budget. `just run-<machine>` is the log-streaming boot, without a terminal.

The gate is `cargo run --offline --quiet -p xtask -- check-shell --machine
<m>`, one step of p2 per bootable machine. It writes its script to the serial
line after the ready line:

```
check-shell passed: x86_64 (x86_64-unknown-none) ready, help, echo, pwd, exit
```

It requires the ready line, the guest's own answer to each command and the
kernel's `every program exited` and `address spaces reaped` rows. The token
`echo` prints is chosen so the shell cannot print it on its own, which makes
the line evidence that a byte reached the guest. It does not claim to test a
person's terminal: the keys and their timing are fixed. A runner can decline
this boot with `VERIFY_NO_SHELL=1`, printed as a decline in the p2 log.

The shell's builtins are the table in `libs/shell-core/src/commands.rs`, and `help`
prints that table: `help`, `exit`, `echo`, `pwd`, `cd`, `env`, `true`, `false`,
`ls`, `cat`, `mkdir`, `rm`, `touch`, `mv`, `cp`, `stat`, `head`, `tail`, `wc`,
`grep`, `sort`, `uniq`, `hexdump`, `ps`, `kill`, `dmesg`, `mount`, `umount`,
`df`, `du`, `find`, `tree`, `diff`, `uname`, `uptime`, `sysinfo`, `history`,
`alias`, `unalias`, `export`, `shift`, `read`, `source`, `clear`, `sleep` and
`test`.
The text filters `head`, `tail`, `wc`, `grep`, `sort`, `uniq` and `hexdump`
read either a named path or the line's input, so `cat f | grep x | wc` counts
the lines a pipe carried without naming a file; without a path or an input a
filter says what it needs.  An empty `grep` pattern matches every line and
never calls `windows(0)`, which would panic.  `grep` accepts combined `-i`
(ASCII case folding), `-v` (invert), `-n` (line numbers) and `-c` (count only)
before its pattern, and `--` ends those flags; `wc` accepts `-l`, `-w` and
`-c` to select its columns, which still print in that fixed order.  `sort`
accepts `-r` (reverse) and `-u` (drop adjacent duplicates after sorting), and
`uniq -c` prefixes each run of equal adjacent lines with its count.  A shared
value-flag parser reads `-n N` and `-c N` before a path: `head -c N` and
`tail -c N` take N bytes instead of lines, and `hexdump -n N` dumps only N
bytes; each still works on a path or the line's input.
`uname -a` answers `Protofire <version> <machine>`; the hostname and the rest
of `uname -a`'s columns wait for a session model this tree does not serve yet.
`tree [-D] [path]` walks a directory eight levels deep and prints ASCII elbows
(`|-- `, `` `-- ``) with a slash on directories and a `directories, files`
count at the end; `-D` adds each entry's modification time.  The elbows are ASCII because the kernel does not decode a
program's bytes (RFC 0038): `WriteConsole` passes them as given and the screen
draws one glyph per byte, its font covering `0x20` to `0x7e` only.  UTF-8 box
characters would reach the screen as three bytes and draw three fallback
boxes, so drawing plain text is the caller's decision, not the kernel's.
Each row carries `[<mode> <uid>/<gid>]` before the name; `stat <path>` prints
the same mode and `uid/gid` after the kind and size, and `ls -l` prints mode,
`uid/gid`, size and modification time before each name.  All three read
ownership through the separate `permission_metadata` syscall instead of
widening the sixteen-byte stat record: ownership has its own ABI record, so a
command that only wants a kind or a size still makes one syscall.  Timestamps
take the same shape: `FileTimestamps` (#207) returns `created`, `modified` and
`accessed` as three epoch seconds in their own record, which the shell reads
through `Sys::file_timestamps`.  `stat` prints all three, `ls -l` prints
modification time, and `tree -D` adds it to each row; a zero means the backend
stored no such time, not a 1970 date (RFC 0042).  ext4, FAT32, exFAT and a
clocked tmpfs fill these values; the other backends report zero.
`if`/`then`/`elif`/`else`/`fi`, `for`/`in`/`do`/`done` and
`while`/`until`/`do`/`done` are syntax, listed after the commands; a block
spans lines with a `> ` continuation prompt, expands `$NAME`, `$?`, `$#`,
`$1`..`$4` and `$*`, aliases expand at the command word, and unquoted glob
words expand (`*`, `?`, `[...]`) against their directory.  `libs/shell-core`
holds the whole host-testable shell: line syntax, history, language state,
catalog, glob matching, the command table and the evaluator, written against
the `Sys` trait and `Context` (RFC 0039).  A host test drives every builtin
and a workflow against an in-memory fake filesystem; `apps/shell` owns the
line editor's byte source, the terminal, the `user_abi` implementation of
`Sys`, the heap and the loop.  The heap is a bump allocator over `brk` pages,
and `source` allocates its file buffer from it.  A line carries `;`, `&&` and `||`, one `|` and one `<`/`>`/`>>`; a
quoted run is one argument, and the words reach a command as an argv.
Path calls other than `Open` now resolve a relative path against the process's
current directory, so `cd /tmp/g` makes `ls`, `stat`, `read_dir` and glob
expansion read `/tmp/g` and not `/`.  The gate types a workflow rather than
four lines: it makes a directory, writes the token into a file with a
redirection, reads it back with `cat`, `ls`, `grep` and `wc`, answers `stat`,
`df`, `uname`, `ps`, `find` and a glob, exercises `export`, `alias`, `if`,
`for`, a multi-line `if` and `source`, removes it, and exits.  The shell sets
`SetDiagnosticQuiet` for its own pid (RFC 0040), so the kernel's per-call
lines stay out of the session.

Every machine with an image offers it, because every machine has a UART. QEMU
carries the terminal's bytes to that UART, and the receive path is the
machine's own: COM1's line status bit on x86_64, the PL011's `RXFE` bit on
aarch64, and the 16550's line status bit on riscv64.

## The IPv6 side of the network

IPv6 landed as a second address family on the same card, and the boot proves
three things about it.  All three lines are quoted from one boot of the x86_64
image; the aarch64 and riscv64 machines print them too, each with its own MAC
in the EUI-64.

```
protofire: ipv6 neighbour answered for fe80:0000:0000:0000:5054:00ff:fe12:3456, peer fe80:0000:0000:0000:5055:0aff:fe00:0202 is 52:55:0a:00:02:02
protofire: ipv6 echo reply to fe80:0000:0000:0000:5055:0aff:fe00:0202, identifier 7, sequence 1, 8 byte(s)
protofire: process 1 asked the ipv6 side, 56 byte(s)
```

**What each line is evidence of.**  The first is a neighbour solicitation this
stack built, parsed by the same `demux_ipv6` a frame off the wire takes, whose
target was an address the interface holds and whose source link-layer option
carried the peer's MAC into the cache, the read-back names the peer and the
MAC, so the answer is the exchange's and not a constant.  The second is an echo
request that reached `answer_echo_request` through the same demux, with the
identifier and sequence the request carried.  The third is a ring-3 program
reading the `Ipv6Status` record and checking the link-local address against the
MAC it already knew: `fe80::` plus the modified EUI-64, which is a fact a
program can verify without the wire.

**Why these are loopbacks and not a QEMU exchange.**  `ipv6=on` was tried and
measured: with it on, slirp stops answering IPv4 ARP, and the boot's ARP
exchange, ping and datagram all went silent while the boot still exited zero.
That is a card option that costs four working exchanges to reach a neighbour
slirp does not answer NDP for either, so it is off and the reason is recorded
in `tools/xtask/src/machine.rs` beside it.

**The invariant one of the tests pins.**  Swapping a datagram's source and
destination does **not** break its IPv6 checksum: a sum of sixteen-bit words is
commutative, so the checksum proves the pair of addresses and not the direction
the datagram travelled.  What says a datagram was addressed to this machine is
the IPv6 header's destination field.  The test asserts the non-obvious half and
says why, so a later change that "fixes" the pseudo-header's order fails a test
that explains the invariant instead of silently changing the wire.

**What is not proven here.**  A router advertisement configuring a global
address: the code path is in `net/src/internet/ndp.rs` and the interface holds the
field, but nothing this tree boots on sends one, so the record's `has_global`
is read and not asserted.  Reassembly of a fragmented packet: `walk` reports a
fragment and the demux drops it, because a stack that read the first piece as
the whole packet would answer with a truncated segment that looks complete.
And UDP or TCP over IPv6 through the syscall interface: the socket calls are
frozen with IPv4 addresses in their records, so that needs a family-tagged
address form and its own number.

## x86_64

**Boot.**  Multiboot2 or PVH handoff; the entry assembly's 2 MiB identity map.
Verified by the gate's `entered via pvh` line.

**Console.**  COM1, reached through the port pair.  Every line the gate reads
comes through it.

**Page table.**  The kernel's own 4 KiB-granule table replacing the boot's;
text read-execute, read-only data read, device windows uncached.  Verified by
`page table built and installed, 4 KiB granule`.

**Interrupts.**  The local APIC; the 8259 masked rather than remapped; the
self-test raises the inter-processor interrupt's vector, which the controller
delivers and the kernel counts.  Verified by `interrupt delivered to its handler`.

**Timer and clock.**  The APIC timer, calibrated once against the PIT, and the
TSC as the monotonic clock, calibrated separately.  The two rates differ and
the boot proves both.  Verified by `timer armed at ` and `timer counter `.  That
second line carries a count between its two fragments
`timer counter 5395 ticks apart`, which is why the gate asserts the prefix
rather than a whole line.

**Ring 3.**  A GDT with DPL-3 code and data segments, a TSS whose `RSP0` names
the stack every ring-3 interrupt lands on, a call gate at DPL 3, and an `iretq`
out.  Verified by `descriptor tables installed, TSS loaded` and `entering ring 3`.

**Fault direction.**  From the page-fault error code's `W/R` bit, on vector 14
alone.

**Second CPU.**  The machine's CPU count read from `fw_cfg`, each started
through INIT-SIPI into a copied-down real-mode-to-long-mode page.  A started
CPU loads its own GDT and TSS, its own `IDTR`, its own local APIC and its own
timer, records that it is online, takes its clock, an inter-processor
interrupt and a task from the shared scheduler, and enters ring 3 on it.
Shared-table changes are broadcast and acknowledged.

**The typed shell exercise is timed from outside.**  `tools/xtask/src/build.rs`
sends each shell character as one USB keyboard report through QEMU's monitor,
because the report-per-key path is what the gate means to exercise.  A gap of
90 ms between reports held only while the image's timing agreed with it:
after an unrelated change to the kernel's size, three consecutive boots each
lost a different typed line and completed 0 of 3 runs.  The gap is now 180 ms
measured at 3 of 3 on the same image, with no required line relaxed.  This is
a change to the stimulus, not to what the gate accepts.

## AArch64

**Boot.**  QEMU's `-kernel` raw image at EL1; the device-tree pointer recorded
by the entry.  Verified by the gate's `entered via dtb` line.

**Console.**  The PL011, at the address the tree names.

**Page table.**  The kernel's own 4 KiB table; `TCR_EL1` sized for the full
48-bit walk; the tree's device windows uncached.  Verified by
`page table built and installed, 4 KiB granule`.

**Interrupts.**  The GIC; the self-test raises a software interrupt the
controller delivers.  Verified by `interrupt delivered to its handler`.

**Timer and clock.**  The generic timer, one clock for both the deadline and
the counter.  Its private interrupt is configured **level**-triggered, which is
what `CNTP_CTL_EL0.ISTATUS` staying set until reprogramming makes it, and the
started core's own clock fires from it.  Verified by `timer armed at ` and
`cpu 1 id 1, ticking, `.

**Idle.**  A CPU with nothing to run parks in `wfe` and is woken by the event
the kernel's inter-CPU wake issues.  The mechanism is the **event**, not the
interrupt: `wfe` returns for a `sev` from any core and is untouched by the
controller, so a park ends on a call this kernel makes rather than on a line it
hopes the controller delivers.  Measured: a `wfi` in the idle left a started
core parked in **22 boots of 40**, and the boot ended `ended without
confirmation`; `wfe` beside a `sev` from `send_ipi_to_others` ended clean in
**100 of 100**, and in 40 more with the bounded spin behind the hint removed,
which is what shows the event, not the spin, is what ends the wait.  Verified
by the absence of the confirmation line across those 100 boots and by the
started core's own record (`cpu 1 id 1, ticking, ` with a non-zero tick count).

The mask is not the cause and was ruled out: clearing every bit
(`DAIFClr, #0xf`) and halting still left that core's second `wfi` never
returning.  With `wfe` there is no bound behind it: a core whose event never
comes stays parked, and the boot's own reaping side reports the CPUs that never
confirmed rather than waiting for ever.

The reason a `wfi` there never returned was found later and is not a defect in
this wait: an SGI at the reset priority of zero outranked the timer and, once
acknowledged without a finish, blocked the core's whole interrupt path.  See the
"Fixed" entry below for the trace and the measurement.

**Ring 3.**  `eret` to EL0t, `SP_EL0` carried in the trap frame, FP/SIMD saved
because the compiler provably emits them.  Verified by `entering ring 3`.

**Fault direction.**  From `ESR_EL1`'s WnR bit, on the two data-abort classes.

**Second CPU.**  The tree's cores minus the one firmware cold-booted, started
through PSCI `CPU_ON`.  A started core installs its own vectors and
`TTBR0_EL1`, arms its own timer, records that it is online, takes its clock, an
inter-processor interrupt and a task from the shared scheduler, and enters EL0
on it.  Shared-table changes are broadcast and acknowledged.

Missing: about two boots in a hundred used to end wrong; fixed by masking the
trap entry's restore.  The boot's last exit printed `program ended on cpu 1`
and then the machine either took a data abort one byte past the RAM's top
`fault at 0x60000000, read, mapped read-write, supervisor`, PC in
`exception_entry`'s first `ldp` of a restore, or wedged before `every
program exited`, the reaping side waiting in `send_ipi_to_others` for a core
that halted in the unhandled path.  Measured 2 in 100 and 1 in 60 on the
pre-session baseline, never on x86_64 (80 boots) or riscv64 (20).

The cause was a trap taken during the restore.  The handler **deliberately
unmasks**, a park or a wait clears `I` so the wake can arrive, and returned
with `I` clear, so the restore that writes `ELR_EL1`/`SPSR_EL1`/`SP_EL0` and
reloads 32 SIMD registers ran interruptible.  An IRQ taken there entered the
vector with `SP_EL1` still at the frame, built a second frame over the first
one's, and its `eret` resumed the first restore with a `sp` that a temporary
trap-entry probe showed landing on a **frame-pool page** (`0x449a7000`,
`0x449913c0`) rather than the RAM's top, a saved slot the second frame had
overwritten.  Masking the entry alone was not enough and measured 3 in 200;
masking again after the dispatch, before the restore, measured **200 of 200
clean**.  `eret` reloads `DAIF` from `SPSR_EL1`, so neither mask needs an
unmask.

**Fixed: a boot that stopped between a signal and the wait that follows it.**
With two CPUs and the signal exchange `init` runs, `SpawnProcess`, the child's
announcement, the parent's delivery, the parent's `WaitProcessOf`, a boot
sometimes stopped after `a program waits for process N` and never reached
`every program exited`.  Measured at 4 boots in 10 on the machine the gate
boots.  The scheduler was never at fault: its state read correctly throughout.

**The cause was an interrupt priority, not a lost interrupt.**  This entry said
for two sessions that the started core's private timer line stopped arriving,
because `GICD_ISPENDR0` showed no bit 30 while `CNTP_CTL_EL0.ISTATUS` was set.
That was a symptom read as a cause.  QEMU's `-d int` exception log and its
`gic_*` trace events, from **one** stalled boot, show what actually happened:

- The started core's last acknowledge was `irq 0`, a software interrupt, and
  **no `EOIR` write for it followed**, the SGI stayed active.
- Every later `gic_update_bestirq` for that core read
  `irq 30 priority 128 cpu priority mask 255 cpu running priority 0`: the
  distributor had the timer pending and could not forward it, because a
  priority-128 line cannot preempt a running priority of 0.
- The exception log then recorded **no exception at all** on that core while
  its program kept executing in ring 3 with `IRQs` unmasked, 507 IRQs taken
  and then none, over the remaining twelve million lines of log.

A running priority of 0 is the SGI's, and nothing in this tree ever wrote one.
`GICD_IPRIORITYR` resets to **zero**, zero is the *highest* priority a GIC has,
and `enable_interrupt` never routes an SGI, its enable bits are read-only, so
every inter-processor interrupt outranked the timer's `0x80`.  One un-finished
SGI then blocked that core's entire interrupt path.

`arch/aarch64/src/gic.rs` now writes every software interrupt at
`SOFTWARE_PRIORITY` (`0xA0`, below the device priority) when the controller is
enabled, and a `const` assertion fails the build if the ordering is ever
inverted.  The fix was measured against a control rather than assumed:

| image | boots completed |
|---|---|
| before the change | 4 of 10 |
| with the priority write removed (control) | 2 of 10 |
| with the priority write | **30 of 30** |

The three repairs tried before this one all made the boot worse, which is
consistent with the cause being outside the timer path altogether:

| repair | boots completed |
|---|---|
| none (before the attempts) | 6 of 14 |
| `preempt` waits when it finds an unowned user frame | 4 of 14 |
| `CNTP_CVAL_EL0` accumulated by the handler | 4 of 14 |
| boot core pings the others on every one of its ticks | 4 of 14 |

`wait_for_a_wakeup` still waits on the `sev` **event**, and that is no longer a
workaround for a broken timer: a park should end on a call this kernel makes
rather than on a line it hopes the controller delivers.  The design those three
failed repairs pointed at, "the boot core's tick drives every core", was
never implemented, and this measurement shows it was aimed at the wrong module.

Also ruled out along the way, each by measuring rather than by argument: the
machine's CPU model (cortex-a57 7 in 10, `max` 6 in 10, the same defect); the
GIC version (`virt,gic-version=2` 6 in 10, and `gic-version=3` 0 in 10 because
this tree implements the v2 register interface only); a missing `sev` after the
exit wake (real, fixed, not the whole of it); the order of `idle_until_woken`
and `switch_without_saving` (removing the idle call made it worse, 5 in 6); and
an exit whose `running[cpu]` was already clear (the probe for it never fired);
a stalled global clock (the global `TIMER_TICKS` keeps climbing at a stopped
boot, it is the started core's own count that stops, which is why the per-CPU
census is the number to read); and the `has_runnable`-counts-blocked reading
(the scheduler's state was correct throughout).

Three measurement details are worth keeping, because each cost a wrong
conclusion:

1. An early attempt booted **one** CPU against a disk formatted by the kernel's
   own built-in image, the one that carries the greeting and no init image
   and every such boot stopped five times in five.  That stop was
   `ExecProcess` failing on a file the disk did not have.  Any future
   measurement here has to name which disk it booted.
2. Reading GIC memory through a gdb stub's `x` command **kills the
   connection** on this machine; it is device memory and the stub's translation
   does not carry it.  QEMU's monitor (`xp`) reads it and survives.
3. Four QEMU processes were once left running at the same time, one of them
   holding the gdb port, so "the stalled machine" a later session attached to
   was not the one whose log it read.  The numbers in this entry come from
   single-process runs, sampled twice with the guest executing between the
   samples.

None of this was in the level-4 calls: the same boot stopped at the same line
on the commit before them.

## RISC-V 64

**Boot.**  OpenSBI hands the entry S-mode with the device tree in `a1`; the
image is an ELF at the loader's conventional address.  Verified by the gate's
`entered via dtb` line.

**Console.**  The NS16550A, at the emulated platform's address.

**Page table.**  Sv48, the mode whose four-level walk is the shape the kernel's
shared arithmetic defines; `satp`'s page number at the register's own bits.
Verified by `page table built and installed, 4 KiB granule`.

**Interrupts.**  Four lines, all bits in `sie`: the timer's, the software one
the machine raises on itself, and the external one a PLIC source arrives on.
The PLIC is programmed and the console's UART is claimed as a real source
enabled at the controller, asked for one transmitter interrupt, acknowledged at
the device before the source is completed.  Verified by
`interrupt delivered to its handler`, `external controller at `, and
`console interrupt(s) taken = 1`.

**A delivery the device does not own is not counted as an interrupt.**  The
controller can hand this source over once more after the handler silenced the
UART: the line was asserted when the source became pending, and the controller
delivers what it latched although the device has nothing to say by the time it
is read.  Measured on both the PLIC and the APLIC, six boots each: exactly one
delivery whose `IIR` read says "mine" and exactly one whose read says "not
mine", every time.  The trap path completes the second and returns without
handing it to the sink, so the count describes interrupts rather than
deliveries.  A probe is what found it, without one, the same boot printed
`taken = 1` or `taken = 2` depending on where the print landed.

The AIA's APLIC is driven in **direct delivery mode**: the machine is
described with `riscv,numsource` and `riscv,aplic`, its sources are configured
level-high with a per-source target, and a hart's delivery block claims and
completes.  The boot finds the APLIC before the PLIC, because a machine that
describes one is an AIA machine and the older node beside it is the one the
firmware left for a kernel that does not know the new one.  Measured on
`-machine virt,aia=aplic`: `external controller at 0xd000000, context 0, 96
source(s)` and `console interrupt(s) taken = 2`, with the boot completing in
4 of 4 runs.

**The IMSIC is driven, and the boot walks its message path.**  When the tree
names a supervisor IMSIC, the node whose `interrupts-extended` pairs carry
cause 9; the one carrying 11 is machine mode and is not this kernel's, the boot
reads the group's base, stride and `riscv,num-ids`, enables this hart's file
(`eithreshold` zero, `eidelivery` on), and then proves the path with no device
attached: it enables the file's **highest** identity, one past any a device
could be given, writes that identity into **this hart's own MSI page** exactly
as an MSI-X table entry would, and reads it back with the `stopei` claim.

    protofire: imsic at 0x28000000, stride 4096, hart file 0, 255 identit(ies), self-test identity 254 delivered and claimed

That line is the evidence: the page's address, the bare-identity data word, the
pending bit, the enable bit and the claim were all executed. QEMU's `virt` with
`-machine virt,aia=aplic-imsic` is where it runs, `cargo xtask check --machine
riscv64-aia`, which is part of `sh scripts/verify.sh p2` and therefore of every
tier above it.  It is a **gate machine**, not a measurement made by hand: the
same image the PLIC machine boots, on a tree that names an APLIC and an IMSIC,
with its own required lines.  The default machine and `virt,aia=aplic` print no
such line because their trees name no IMSIC, and the code that would touch
`siselect`/`sireg` is not reached, which is load-bearing rather than tidy,
because on those machines the pair is an **illegal instruction**.  Measured:
`virt` and `virt,aia=aplic` both stop with `unhandled exception 2 (illegal
instruction), address 0x15051073` if the CSRs are read unconditionally, and both
boot to completion when the read is gated on the tree as it now is.

The gate's four kinds of assertion cover what a single boot line cannot, and
each was mutation-tested by breaking the kernel it guards:

| assertion | what it refuses | what broke it |
|---|---|---|
| a required line | the boot never reached this step | an absent line fails |
| paired fragments on one line | two lines that say different things | text change on the IMSIC line fails |
| a count above zero | a wiring that armed every register and took nothing | the pre-reset wiring reads `= 0` and fails |
| text that must not appear | a failure whose words contain its own success | the self-test's failure text fails |

**The APLIC's message mode delivers to the IMSIC, and each source's message
carries its own number.**  On `-machine virt,aia=aplic-imsic` the APLIC is
locked in message mode (`domaincfg` reads `0x80000104`, `DM` set and
read-only), so a wired source becomes a message into the IMSIC.  Each source's
target word names the hart and **the source's own number as the identity**
measured, a constant there put every wired source's message onto identity 1,
which is also the firmware's inter-processor identity (`eie` reads `0x2` at hart
start, set by the firmware), and a trap that claimed identity 1 could not tell
the console's level wire from an IPI: the wire stayed high and the APLIC
re-sent for ever, 16,052 claims in six seconds.  With the identity as the
source's own, the file's enable is the **filter**, only the sources a driver
claims get one, because enabling the whole range turned every wired line with
nobody to answer it into a storm (41,201 deliveries in ten seconds from one
source, silenced at its controller once the trap path stopped re-arming it).
Those boots finish, with `console interrupt(s) taken = 1`, the console's own
message, delivered through the APLIC, claimed as its source's identity, and
acknowledged at the UART.

**That one was an off-by-one in the source arrays, and no register the driver
read could show it.**  The APLIC's `sourcecfg` and `target` arrays are indexed
by **source number, which starts at one**: source `N`'s word is at the array's
base plus `(N - 1) * 4`.  The driver wrote `number * 4`, so every word landed one
source too high.  The console's source 10 therefore carried the target written
for source 9, identity 9, and the APLIC delivered every console message to
identity 9 while the kernel had enabled and was waiting on identity 10.  Every
register read back correctly, because the driver read its own wrong offsets;
`CLRIP` showed the wire asserted at source 10, `SETIE` showed it enabled, and the
file showed identity 10 enabled.  The message was sent and claimed and simply
never recognised.

What found it was QEMU's own MMIO trace, which is external to the guest:

    qemu-system-riscv64 -trace memory_region_ops_write ...
    memory_region_ops_write ... addr 0x28000000 value 0x9 size 4 name 'riscv.imsic'

Identity **9** arriving at the file, written for a kernel waiting on 10, is the
whole of the defect in one line.  After the fix the same trace reads `value 0xa`,
and the count is one on **6 of 6** boots, the same number the PLIC machine has
reached by a different mechanism.  `check --machine riscv64-aia` requires that
one, and reverting the `- 1` makes the gate fail on exactly that line.

**A PCI device's MSI-X reaches the IMSIC, and the reason it once did not is the
order the wiring ran in.**  The block device's queue is mapped to a message: an
MSI-X table entry naming this hart's file page and the bare identity 200,
MSI-X enabled, the queue's vector set, and the identity enabled in the file
every step read back from the device, then the handler registered under the
identity.  Measured on `-machine virt,aia=aplic-imsic`: **8 of 8 boots** take
the completion message, and the census line reports it:

    protofire: block message wired to imsic page 0x28000000, identity 200, vector 2
    protofire: block completion message(s) taken = 6

The count is 2 and not one per completion because an IMSIC file holds **one
pending bit per identity**: completions that arrive before the first is claimed
share the bit, and the number is how many times the trap ran.  Twelve
`virtio_notify` events in QEMU's own trace against two trap deliveries is that
shape, and it is why the count is reported beside the programs rather than
taken to be the device's request count.

The wiring has to run **after** the driver is constructed, and that is the whole
of the defect the previous session could not reproduce: the driver's first step
is a device reset (`write_status(0)`), and a reset is the device forgetting
every queue's interrupt state.  Armed before it, the table entry and the queue
vector are both discarded and the transport drops every completion silently
QEMU's trace records the notifications, and no `virtio_pci_notify` follows
because the queue's vector is `VIRTIO_NO_VECTOR` again.  The same code at the
two positions, one variable apart: **0 of 4** boots before the reset, **8 of 8**
after, with the wiring's own line reading back identically in both runs.  The
one boot that "worked" last session was a race it won, not a mechanism.

Also corrected: the previous note that this file refuses identity 128 was a
measurement of the same defect, not of the identity range.  QEMU's
`riscv_imsic_write` accepts any identity in `1..num_irqs` (255 on this machine),
and writes 20, 128 and 200 all arrived once the wiring ran in the right place.

One limit remains, measured:

- **Only one device's message is claimed.**  The identity is the boot's to hand
  out and the handler table is per identity, so a second device is a second
  identity and a second handler rather than a controller change; what is
  missing is a driver per device, not a message path.  The APLIC's wired sources
  are claimed too, each delivers as its own identity, and the console's is
  both delivered and taken, which the line above records as `taken = 1`.

**Timer and clock.**  The SBI's legacy `set_timer`; arming is a trap into
M-mode, with every clobbered register declared.  The counter's rate comes from
the tree, there being no register that states it.  Verified by `timer armed at 10000 ticks/ms`.

**Scheduler, in addition.**  A sleep is bounded by the largest duration one
`addi` immediate can express, which is the machine's own limit rather than the
scheduler's.

**Ring 3.**  `sret` to U-mode, `sscratch` holding the kernel stack for the trap
back, `sepc` advanced before a handler can park the frame, `SUM` granted once at
the entry.  Verified by `entering ring 3`.

**Fault direction.**  From `scause`, where store and load page faults are two
different numbers.

**Second CPU.**  The tree's hart list minus the hart the firmware cold-booted,
started through the HSM call.  A started hart takes its own stack, its own
`satp`, its own timer and the trap vector, records that it is online, takes its
clock, an inter-processor interrupt and a task from the shared scheduler, and
enters U-mode on it.  Which hart the firmware cold-boots is the firmware's
choice, so the census names the slot the kernel numbered rather than a hart id.

This machine broadcasts no shared-table change, and that is a fact rather than
a gap: its ECAM window is inside the identity map, so nothing is remapped after
the second hart is up.
