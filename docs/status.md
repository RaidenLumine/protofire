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

**What this document does not cover, and where that answer is.**  It is a
census of what code this tree has, machine by machine.  It says nothing about
what the tree it replaced had and this one does not, and a reader who takes a
green census for a finished reproduction will believe something false: the old
tree's modules are not all here, and
[`docs/roadmap.md`](roadmap.md#not-in-this-tree) states which groups are
absent, each with its size, what it is, and what it would take.  The split is
deliberate: this page answers "what does this machine do", and that page
answers "what is missing".  A census that also carried the absences would be
two documents in one, and the one it would do worse is the census, because a
machine's entry is about code that exists.

Every subsystem section below states what exists and the boot line that proves
it.  A subsection whose subject is a mechanism the old tree had and this one
does not is not here at all, which is the same as saying the tree does not
carry it -- the roadmap is where that is stated with a reason.

## Known defects

Five kernel defects and three engineering ones were reported against this tree
by a contributor, and all five kernel ones were confirmed against the code.  Each
needed a change of its own and a test that fails without it, and the reason they
survived every green gate is itself worth stating: the boot's programs are this
tree's, and nothing in it ever handed the kernel a pointer, an ELF or a fault it
did not mean.  Each one is stated below with its code site, its severity, and
what closed it; `docs/roadmap.md`'s Level 7.5 keeps the list and the rule the
level left behind.  A fourth engineering item was found while fixing the fifth
defect and is recorded with them, so this section's headings say four.

All five are fixed, and so are the four engineering findings: the three the
contributor reported and the retired-space bound, which was part of the fifth
kernel defect and needed its own change once it was understood.  The one item
that was open -- the class rather than an instance, that nothing here ran a
program this tree did not ship -- is fixed too: `init` builds six hostile
images at run time and each is refused for the reason it is malformed, which is
the first of these findings whose evidence is a gate rather than a reading.
Fixing it turned up two more defects on the same path, and they are recorded
with it below.

A later reading found four more defects, and all four are fixed: the
`/proc/mounts` deadlock is under Fixed below, and the other three -- a lock
order, the timer interrupt's device work and a write-back path with no driver
-- are under [the three defects that were
open](#the-three-defects-that-were-open).  Reading the multi-stick refactor's
own edges then found two naming defects that no boot can reach, and both are
fixed and host-tested; the [device
lifecycle](roadmap.md#the-device-lifecycle-which-no-level-names) carries them.
This section is the record of what a contributor reported and what closed it.

**Fixed.**

- **A child's `Close` of an inherited number closed its parent's slot.**
  RFC 0022 made a number a process's.  The registry keeps a per-pid table
  from number to slot, `fork` copies the parent's numbers into the child's
  table, one `slot_of` translates every lookup, and the ancestor rule is
  gone.  Before the change the audit's T5 probe closed the parent's slot
  in 10 of 10 boots on riscv64, 10 of 10 on aarch64 and 9 of 9 on x86_64.
  A boot step in `init` now closes the copy, writes through the parent's
  number and reads end of file; host tests cover the translation, a number
  freed in one process only, and a full table taking nothing.  The step is
  required on all four machines.  Without the fix the x86_64 boot printed
  no such line and `init` exited 200 at the parent's write.

- **Sixteen defects an outside audit found, none of which a gate could see.**
  Each is named at the code that changed, and the list is here because what
  they have in common is the finding: every one sat behind a green gate, on a
  path no boot program takes.

  - *The trap path and the page table.*  A fault the riscv64 kernel took inside
    a call built its frame at the program's `sp`; x86_64 ran with `CR0.WP`
    clear, so a store made for a program skipped copy-on-write; an unmap
    stopped one level short, so `Munmap` and `ShmDt` took nothing away; and a
    mapping that failed partway lost the page it failed on.  x86_64's encoder
    also never set the bit that makes a 2 MiB entry a block.
  - *Locks.*  `EpollWait` scanned readiness under the scheduler's lock, and the
    two parking accepts made a descriptor there: both take the registry's lock
    second, where every handler takes it first.  A parked read also filled the
    program's buffer under the scheduler's lock, and the fault that makes a
    shared page writable takes that lock to resolve.
  - *Descriptors.*  `Dup2` replaced another process's slot; the event, timer,
    queue, signal and epoll lookups did not ask who owned a number; a fault
    released nothing; and one thread's exit released what its siblings held.
  - *Processes.*  An `exec` left sibling threads running in the new image, a
    `fork` lost the caller's directory, an `Mmap` hint replaced a live page, and
    a tick counted a task pinned to another CPU as work for this one.

  An unmap that takes something away needed two things that did not exist
  while it took nothing.  A frame leaves a process with threads only after
  every CPU has dropped its translation, and an unmap there holds the siblings'
  calls at the door until none of them is between checking a pointer and using
  it.  `kernel/src/shootdown.rs` carries both.

  `init` makes these calls, and the gate requires its line, the exact free
  count and the exact number of answers the other CPU gave to its one unmap
  beside a thread.  Not among them: the lock orders
  the two parking accepts and `EpollWait` had wrong, which take two CPUs at one
  instant to show; x86_64's 2 MiB block, which takes a device above 4 GiB; and
  the riscv64 fault inside a call, whose path the copy-on-write store takes but
  whose wrong frame it does not look at.

  Three of the sixteen were recorded as open first, and the rates they were
  seen at before and after are these, from the same archive's statistics file
  for the first, by line, and from this tree's gate for the second:

  - *An unmap that takes nothing away*: `T1 munmap pages` answered 0 in 10 of
    10 boots on each machine (lines 4, 133 and 250), and `T15 read after
    shmdt` still read `0x66` in 10 of 10 on each (7, 136 and 253).
  - *`Dup2` on another process's slot*: served in 10 of 10 on riscv64, 10 of
    10 on aarch64 and 9 of 9 on x86_64 (22, 268 and 151).
  - *A failed mapping that loses a page*: 16382 frames of 16384 after two
    failures, in 5 of 5 on riscv64 and on aarch64 (117 and 361); x86_64's
    boots did not end in time to count (234).
  - After: 0 of 12 boots show any of them, three on each gate machine.

- **Three defects found by writing that exercise.**

  - *`ShmGet` with `IPC_PRIVATE` answered a word that reads as an error.*  A
    private identifier is negative and was widened with its sign, so the
    program saw a failure, could not name the region, and the pool lost its
    frames.  It is answered as an unsigned 32-bit word.
  - *`Munmap` gave back the pages and not the addresses.*  The cursor only
    moved down, so a program that mapped and unmapped in a loop was refused
    once it had walked through its window.
  - *`tlb shootdown every cpu answered` was printed whatever had happened*, and
    x86_64's gate asserts that line and not the count.

- **The pipe demonstration's ordering is a time window, not an event.**  Fixed
  without adding a syscall flag or touching any other pipe in the system:

  - `Pipe` carries a `writer_key`, `await_first_reader`, and `reader_parked`
    latch.  Only `kernel/src/programs.rs` sets `await_first_reader` on the
    boot demonstration pipe.
  - When the demonstration reader parks on an empty pipe in `io.rs`, it
    latches `reader_parked` and wakes `pipe.writer_key()`; if the writer
    arrives first, it parks on `pipe.writer_key()` via
    `scheduler::block_on_object` until the reader has parked.

  The gate was **not** loosened for this, and that is worth recording because
  the change first arrived with it loosened.  `init`'s `fcntl` and `set
  descriptor` lines were briefly relaxed from an exact match to a prefix, on
  the theory that the boot's global descriptor table could hand out a different
  number now that the pipe tasks exit at a different moment.  Measured, it does
  not: nine x86_64 boots -- four `run`s and five `check`s, three of them under
  a full gate's load -- all read `descriptor 6`, and restoring the exact
  assertions left every one of them green at 243 required lines.  The prefixes
  cost three assertions and bought nothing, and the `set descriptor ` one was a
  requirement that could not fail: it also matched the truncate line
  (`set descriptor 6 to 2 byte(s)`) that is asserted separately, so a boot that
  never ran the flag exercise would still have satisfied it.

  The number is `4` now, and the two it moved by are the finding the exact match
  made possible: the boot's fork child dies by a fault, a fault released
  nothing, and the two pipe ends it had inherited were counted into the `6` this
  paragraph called stable.

- **The pipe's payload was never asserted, and x86 sent four zero bytes.**
  The gate required the wake and nothing about the bytes that woke it, so a
  writer that sent the wrong payload passed.  It did send the wrong payload:
  `arch/x86_64/src/context.rs`'s `PIPE_WRITER_PROGRAM` read its four bytes
  from `[rsp + 16]` while `kernel/src/programs.rs`'s `hand_over_pipe` leaves the
  descriptor at `[rsp]` and the payload in the word above it, `[rsp + 8]`.
  aarch64 and riscv64 both read `[rsp + 8]` and were right, so the defect was
  one machine's and the other two boots could not show it.

  The reader now reports what it actually got back, on the boot's own
  demonstration pipe only: `Pipe::is_boot_demonstration` stays true after the
  reader parks, unlike the transient `needs_parked_reader`, so the line survives
  the wake while a shell's `echo | cat` keeps its bytes private.  Bytes outside
  printable ASCII are drawn as `.`, so a zero payload shows as `....` and can
  never satisfy the required line:

  ```
  protofire: the pipe reader read back abcd
  ```

  Required on all four machine builds, which is why x86_64's count moved from
  244 to 245 and each other machine's by one.  Mutation-tested: restoring
  `[rsp + 16]` makes the boot print `....` and fail on exactly that line.

- **exFAT cannot write into a volume `mkfs.exfat` made.**  Fixed across both
  sides of the write path, and it took **nine** defects to get there.  The
  first six were found by handing the driver a 64 MiB volume from exfatprogs
  1.3.2, and each of them is worth stating because the suite was green through
  all six: `fs/src/exfat/tests.rs` wrote the same misreading the reader
  expected, so the two agreed and neither could open a real volume.

  - The boot **checksum** was the unsigned sum of the region's bytes, where
    the specification rotates the accumulator right with its own low bit
    carried into bit 31 and adds the byte, skipping bytes 106, 107 and 112 of
    the **first sector only**.  The stored word on that volume is
    `0x00233237`; the sum gave `0x000010e5` and the rotate reproduces it.  Every
    volume failed `open` with `InvalidArgument`.
  - The allocation **bitmap**'s cluster and length were read from a stream
    extension that follows the `0x81` entry, and no real volume has one there:
    both fields are in that entry's own bytes, at the offsets a stream
    extension would use.  The reader answered `(0, 0)`, so every write failed
    with `Unsupported`.
  - The free-slot scan treated any entry whose in-use bit was clear as free.
    Only a **primary** entry sets that bit, so every secondary entry -- a
    stream extension, a file name -- read as free, and the first slot offered
    was inside the volume label's own record.  It now treats every entry but
    the end marker as occupied.
  - A **secondary** entry's type was matched by its whole byte.  `mkfs.exfat`
    writes a stream extension as `0x40` and a file name as `0x41`, while this
    driver writes `0xC0` and `0xC1`, so a real volume's name and stream were
    never attached to their primary and every lookup answered `NotFound`.
  - The directory walk advanced by `SecondaryCount`, which a real volume's
    **volume label** reports as 9 while its record is two entries: the walk
    jumped from entry 0 to 10 and never read the bitmap at 2, the up-case
    table at 3, or any file after them.
  - The entry-set **position** the write path updates was looked up by those
    same two rules, so a created file never had its length recorded.

  What remained was a missing mechanism rather than a misreading, and it is
  the half that needed a field this driver never read:

  - `S_VALID_DATA_LEN` was offset 12 as a `u32`; the specification puts
    `ValidDataLength` as a `u64` at offset 8.  `fsck.exfat` read
    `90194313216` where the file was 21 bytes, because the four bytes it
    expected at 12 were the high half of a field it took as 64 bits.
  - The file entry's **SetChecksum** (bytes 2 and 3) was never written, and
    neither was the stream entry's **NameHash** (bytes 4 and 5).
  - And so the up-case table itself was never read: the driver located the
    bitmap in the root and stopped.

  The two hashes are 16-bit rotate-adds, which is where the earlier attempts
  went wrong: 32 bits gives `0x29f0d838` for a name of eleven code units where
  the volume's own table gives `0x0229`.  That number was measured rather than
  derived -- `fsck.exfat -y` on a copy of the volume the driver wrote repairs
  the field, and the repaired bytes are the specification's answer.

  `ExfatFs::open` now reads the `0x82` entry and decodes its `0xFFFF`
  compressed identity runs; `name_hash` folds the name through that table;
  `entry_set_checksum` rotates over the whole record skipping its own two
  bytes; and `update_stream_entry` recomputes the checksum after it changes a
  length, because a checksum over bytes that changed is stale.

  `scripts/check-exfat-image.sh` is the judge: it makes a 64 MiB volume with
  `mkfs.exfat`, has the driver write a file, reads it back after a remount,
  and requires `fsck.exfat -n` to answer `clean`.  It is a **foreign**
  judgement, which is the whole point -- the six fixtures that agreed with the
  five defects above could not have caught any of them.  Measured both ways:
  with `name_hash` reading an un-folded code unit the checker answers `the
  name hash of a file is wrong`, and with the checksum recompute removed it
  answers `unknown entry type 0xc0`, so the judge is a requirement that can
  fail.

- **A user pointer's value is checked and its mapping is not.**  Fixed by
  `address_space::user_range(address, length, write)`, which keeps the window
  arithmetic and then walks **the running task's own root** one page at a time,
  through `table::range_allowed`.  Every buffer-taking call site now calls it:
  `open`, `read`, `write`, `stat` and its three relatives, the directory
  listings, the four extended-attribute calls, the three permission-metadata
  reads, the three access queries, `poll`, the signal record, every socket and
  raw-packet buffer, and the two `copy_user_*` helpers.  A **write** is admitted
  on a page the table marks writable and on one the pool marks copy-on-write,
  because that second case is what a fork leaves and refusing it would break
  every program that forked; a read needs only a mapped, user-reachable page.
  The evidence is a line the refusal path prints and the gate requires on all
  three machines, `protofire: refused a pointer to an unmapped page at ...`,
  produced by a call from `/bin/init` with an address inside its own window and
  outside its mappings; with the walk removed the same boot takes 1,737 kernel
  faults at one instruction and never ends.

- **W^X is declared and bypassed.**  `AddressSpace::map` now takes a
  `Permissions` rather than a writability flag with a hardcoded execute bit, so
  every caller states what its page means; `MappedPage` carries `executable` so
  a fork hands the child the parent's permissions with only the demotion
  changed; the copy-on-write resolver refuses a page that would become writable
  and executable; `build_image_space` refuses an image whose two segments share
  a page that needs both; and `map_user_page`, a `pub` helper with no callers
  that mapped into the kernel's own root with both bits, is deleted.  The
  evidence is `protofire: the parent has 0 writable-executable page(s)`, counted
  out of the page tables on every fork and required by the gate; the same line
  read `1` with the old stack mapping put back.  The first version of the line
  counted the **child's** pages after the fork, which reads zero by
  construction because the fork has just demoted them all read-only, and a
  probe that put the execute bit back still read zero, which is what a probe
  reading zero information looks like.  The parent's count before the fork is
  the one that means something.

- **A fault handler is never withdrawn.**  `hand_the_fault_to_the_program` now
  takes the handler instead of reading it, so the second fault falls through to
  the death path rather than re-entering a handler that may be the fault's own
  cause.  Taking it is not a latch: a program may arm another after surviving
  one, which the two host tests pin in both directions.  The boot's handler
  still runs exactly once: `process 3 handled its own fault at
  0x80c0000000 (vector 14)`.

- **The ELF loader has unchecked additions.**  The segment file range, the
  dynamic header's range and the program-header walk are `checked_add` now, and
  the four plain additions that remain each say what vouches for them.  Three
  host tests pin the refusals, and each was confirmed to fail with the checked
  sum replaced by a wrapping one; the loader's own prose records why the obvious
  first version of two of them proved nothing.

- **`exec` does not reset per-process state.**  `Task::clear_image_state`
  clears the fault handler, the signal mask, a suspend in flight, every armed
  signal, the queued signals and a delivery mid-flight, and `exec_current`
  calls it after swapping the space.  The pid, parent, descriptors and the
  scheduler's own `last_cpu` are deliberately kept, which the method states.

**Fixed.**

- **Nothing here ran a hostile program.**  Every defect this section records
  was found by reading, not by a gate, because every program the boot ran was
  one this tree built and nothing ever handed the kernel a file it did not
  mean.  `init` now builds six images itself and hands them to
  `SpawnProcess`: five malformed ELFs and one path that names nothing.
  Between them they reach `TooShort`, `BadMagic`, `BadSegment` twice (a
  writable-executable segment and one whose file range runs past the file),
  `BadProgramHeaders`, and the filesystem's own `NotFound`, and **every one
  asserts the specific error** rather than "some error", which is the
  difference a check for any refusal cannot see.  The evidence is the boot
  line `refused six hostile programs, each for the reason it was malformed`,
  required on all four machine builds, and the kernel's own per-image line
  `refused /tmp/hostile-magic, not an elf image`.  Measured both ways:
  collapsing the loader's refusal back to `OutOfMemory` -- which is what the
  code did before -- fails the boot on the missing line, because the second
  assertion is the one that reads the loader's reason.

  Two defects surfaced while giving that suite something to assert, and both
  are fixed here:

  - **Every `exec` and `spawn` failure answered `OutOfMemory`.**  A missing
    file, a malformed one and a pool too empty were one code, so a program
    with a path typo was told its memory was full, and the loader's ten named
    refusals never reached a caller or the log.  `build_image_space` answers
    `Result<_, abi::Error>` now, the loader's reason is printed on the refusal
    path, and `LoadError::as_str` has its first caller.  A spawned thread's
    `exec` -- a call a thread may not make -- answers `InvalidArgument`, not
    `OutOfMemory`, because a program that retried on "out of memory" would
    retry for ever.
  - **A fault handler was told every fault was a read.**  The handler's second
    argument is documented as the direction and was written as a constant
    `0`, while all three machines computed the direction and dropped it at the
    fault-sink boundary.  The sink takes it now, the frame carries it to the
    handler, and the log line reads the value **back out of the frame** rather
    than from the variable it wrote from: measured, a log line that read the
    variable still said `, a write` with the argument set to zero, which is a
    line reporting an intention instead of a fact.  The evidence is
    `handled its own fault at ... (vector 14), a write`, required on all
    three machines as one line carrying both fragments.

- **`/proc/mounts` took the registry's lock twice.**  Fixed by giving the view
  a weak edge to the table it was mounted in, so the node no longer asks the
  registry for a table whose lock the caller already holds.  The change is in
  `kernel/src/procfs.rs`, `kernel/src/volume.rs` and the boot that creates the
  `Arc`.  The evidence is `protofire: /proc/mounts read from ring 3`, printed
  by `/bin/init` after `open` and `read` and required on all four machine
  builds; with the old node the boot stops at that read.  This is the first
  defect in this section found by reading the tree rather than reported by a
  contributor, and it is here rather than under Open because it is closed.

**Engineering, all four closed.**

- **The retired-space array held eight.**  Fixed by making "no CPU holds the
  root" true at the switch: a CPU with no next task installs the kernel root,
  and a CPU with a next task installs that task's root before the finished
  space is released.  `exec` uses the same rule.  The fixed array is gone, and
  `reap_finished` is now a final fallback for a failed root switch rather than
  the normal reclamation path.
- **The gates' `--offline` could not work on a fresh clone.**  Fixed: `vendor/`
  carries the 25 registry crates and `.cargo/config.toml` points `crates.io` at
  it, verified by cloning the tree, pointing `CARGO_HOME` at an empty directory
  and building offline.  `vendor/README.md` says how to regenerate it.  The `.gitignore` found this
  one, and that is worth recording: `.*` hides every dotfile, `cargo vendor`
  writes `.cargo-checksum.json` beside every crate, and the vendor directory
  was untracked, so `git add -A` would have committed 953 files that did not
  include any checksum, and `cargo` would then have refused the sources it
  could not verify.  `check-ignored-files.sh` names exactly this case in its
  own header.
- **Two documents had drifted.**  Both were corrected, and the finding's real
  content stands: `check-docs.sh` resolves paths and not prose, so a green docs
  gate is not evidence that a number in a document is true.  The censuses in
  `docs/roadmap.md` carry the commands that re-take them, which is the answer
  available.
- **The gates run only what this tree wrote.**  This was the first item under
  Open, and `init`'s six hostile images are what closed the case this tree
  could construct.  What they do not close is the general claim: a path no
  boot runs is a path no gate has exercised, and the `/proc/mounts` read was
  the first defect that reading found.

## The three defects that were open

All three are fixed, and all three were found by reading rather than by a boot.
They are recorded here because what closed them is a change of shape rather
than a bug fix, and the shapes are what a reader needs.

They are three of the four a later reading found.  The fourth, the
`/proc/mounts` deadlock, is under Fixed above, because it is the one a boot can
catch: the same change gave `/bin/init` a read of that file, and restoring the
old node now stops the boot there.

**The block cache's write-back had no driver.**  `fs/src/block_cache` keeps a
cache clock, ages dirty blocks against `WRITE_BACK_AGE_TICKS`, and
`flush_aged` writes the aged ones through the device.  Its module comment said
"the scheduler advances it" and "the periodic background write-back persists
it"; `advance_cache_tick` and `flush_aged` had **no caller anywhere in the
tree**.  `fs/src/pyrofs/vfs.rs` cited `kernel::maintenance` and
`fs::sync_global_caches_aged` as the drivers, and neither existed, so a
program that wrote a cached block and never called `sync` had its bytes in
memory for the length of the boot.

`kernel/src/maintenance.rs`'s `run_aged_write_back` is that driver now,
reached from `deferred::run` in program context: the cache's lock and a
device submit are both things an interrupt may not do.  It keeps the cache's
own clock rather than a second timer, scanning every
`WRITE_BACK_PERIOD_TICKS` and writing blocks older than
`WRITE_BACK_AGE_TICKS`, and `MountTable::flush_aged_all` is the sweep over the
mounts.

**No boot proves it, and the reason is worth stating.**  A block reaches the
cache only through a filesystem that writes through one, and the volumes a
boot mounts are PyroFS, tmpfs, ISO 9660 and Btrfs: PyroFS has a cache it
flushes but never fills, tmpfs has no device, and the last two are read-only.
The formats that do write through a cache (`ext4`, `fat32`, `exfat`, `erofs`)
are reached from the host suite and from no boot.  So the wiring is proved
by three mount-level tests (the sum, the first error, an empty namespace) and
by `fs/src/block_cache`'s own tests for the ageing and the write.  The boot
line exists and prints nothing, which is correct rather than broken; it is
deliberately **not** a required line, because nothing on this tree would
produce it.  A boot that mounts a FAT volume it formatted would be the change
that makes it one.

**The registry's lock and the scheduler's could be taken in opposite orders.**
Both are `sync::Mutex`: interrupt-masking and not reentrant, so a task that
took them one way and then the other spun for ever on one CPU, and two CPUs
doing it each waited for the other.  The registry's side taking the
scheduler's is **allowed and stays** -- a handler that asks who owns a
descriptor, what the current directory is or whether a signal is pending does
it.  What was wrong was the other direction: `fork_current`, `exec_current` and
`spawn_process` held the scheduler's lock and then took the registry's, through
`syscall::inherit`, `syscall::read_file` and `syscall::close_on_exec`.

The fix takes those three **before** the lock.  `Scheduler::build_image_space`
is a builder -- file, loader, frames, pool, no scheduler -- so `exec_current`
and `spawn_process` build the image first and hand it in; `fork_current`
answers the child's pid and the parent's, and the caller copies the
descriptors; `exec_current` closes its close-on-exec descriptors before the
lock and logs the count there.  The order is written at both locks
(`scheduler::with_scheduler` and the `REGISTRY` static), which is where a
reader will look.

**No gate exercises it, and that is stated rather than hidden.**  No boot has
ever been measured deadlocking here, and none will be now: the edge is gone.
What a boot proves is that the three mechanisms still work after moving --
`forked process N inherited K descriptor(s)`, `process N exec'd`, and the
close-on-exec count, all required lines.  What a boot cannot prove is the
absence of an ordering, which is why the change names the order in the code
rather than inventing a measurement that would not have found the old shape
either.

**The timer interrupt did device work while its comment said it did not.**
`interrupts::handle` said nothing in it allocates or blocks; it then called
`xhci::poll`, `virtio_input::poll` and `service::poll_all`.  A hotplug reaches
`enumerate_port`, which allocates a device context and an endpoint ring;
`virtio_input` allocates a boxed buffer per event; and `xhci::poll` takes a
`spin::Mutex` that `usb_msd`'s transfers hold across spins of up to ten
million iterations, so a tick landing in one of those spun for ever on a lock
the interrupted code could not release.

The two **device** polls moved to `kernel/src/deferred.rs`: the tick sets an
atomic flag, and `deferred::run` does the work from program context, after
every system call and between the idle loop's waits.  The flag is swapped
rather than cleared, so a request arriving mid-drain is serviced on the next
pass.

**The services' poller stayed in the tick**, and the reason is a measurement
rather than a preference: it is what wakes a parked task.  Moving it out was
tried and the boot stopped at `a block submit waits for its device` -- a task
parked on a completion is not calling anything, so nothing polled, so the
completion was never taken and no program context came back.  Only the two
polls that allocate and take device locks are deferred.

**Where the drain runs was measured too.**  After the syscall answered was the
first version: two boots in eight reached the shell's prompt without the byte
the gate types, because each read found the queue as it had been a moment
earlier.  Draining **before** the handler is 13 boots of 13 clean, and
`deferred::run` removed from both call sites fails three boots of three on
`[hid  ] keyboard report: modifiers=`.  Each drain alone is redundant, which
is defence in depth and not a hole: the idle loop covers a boot with nothing
running, and the syscall covers a boot with something running.

## Build configurations

The release floor now compiles every declared feature. A flag no script enabled
was a branch nobody built: it could rot behind a green gate while still reading
like a capability. `scripts/verify.sh` passes `--all-features` to the workspace
clippy and to each kernel target, so no recipe has to name a flag any more.
Default builds are unchanged; the two xHCI flags are compiled and linted, never
enabled in a boot, because booting them deliberately breaks the driver.

| Feature | Decision | Why it earns a p3 pass |
| --- | --- | --- |
| `perf_baseline` | Kept | The device-command counters are the only measurement that can answer the eight-core queue-depth question. |
| `fs_profiler` | Kept | Its operation counters are the measurement surface for the filesystem hot paths. |
| `alloc_profiler` | Kept | The same heap counters are forwarded by `allocator` and `memory`; one flag names them in every crate. |
| `heap_audit` | Kept | Canaries and the post-operation walk are the only check for heap damage under a concurrent load. |
| `xhci_ring_room_leak`, `xhci_contention` | Kept | They reproduce the two xHCI defects this driver has already had; clippy keeps their branches compilable without booting a broken controller. |
| `payload_assembly` | Deleted | Its test read a hand-written payload assembly that is not in this tree, so enabling the flag could only fail. It is reintroduced with the file when the payloads move here. |

Compiling the branches one at a time before widening the gate found five
latent defects, all fixed in the same change: `CountingDevice` held an
`Arc<dyn BlockDevice>` where `counting_device` hands it a queued device; the
`heap_audit` calls had no `SAFETY` comment for the workspace lint; a test import
was not gated for the feature-on build; removing `invalidate_range` had left
`add_evictions` with no caller; and removing the `flushed` accessor had left
`maintenance.rs`'s `FLUSHED` counter with no reader. The widened p3 catches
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
both directories when they are absent, so a rule about a path a program can
reach is a rule about a path that exists; `/apps` reports
`protofire: /apps made in the boot volume` the first time a machine needs one.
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

A task's exit status is consumed by a **named** `WaitProcessOf` that reads it.
Until that wait, the finished task is a zombie and keeps its slot; afterwards a
later spawn or fork replaces that slot in place, so task indices held by the
scheduler stay stable.  The anonymous `WaitProcess` retains its older
non-consuming diagnostic contract.  Exit history is recorded separately from
the reusable slot, retaining the boot report after the zombie itself is gone.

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

- **`WaitProcess` answers about *some* process, not the one asked for.**  The
  boot has four, and the forked child exits first, so the status that call
  receives can be `139`, that child's fault status, not the writer's `0`.
  `WaitProcessOf(pid)` (#196) is the answer and the boot's programs use it now:
  it names the process, parks a caller whose pid has not exited, wakes it from
  that exit, and answers `NotFound` for a pid no task has.  `WaitProcess`
  remains for the caller that genuinely wants "whichever finished first".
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
copies the parent's numbers, and the ancestor rule is gone.  The first of the
[three defects that were open](#the-three-defects-that-were-open) records the
rate and the proof.

Three more defects were found on the way, each by a boot that failed rather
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
group, and the two are **inherited**: nothing in this ABI changes a running
identity, so the boot's identity is every process's, and a fork copies it.
That is a statement about this build rather than a design preference, and it
is what the exercise's forked child asserts: a fork that reset the identity
to root would answer a different uid from the process that made it.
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
calls.  A process record carries the pid, the parent, the state, the
identity, the status, whether a wait consumed it, the last CPU, and the
thread id -- equal to the pid for a process with one thread and its own
number for a spawned one ([RFC
0018](rfcs/0018-let-a-process-have-a-second-thread.md)).  The fault
listing is a history rather than a state, and a fault a program's own
handler took is recorded with that fact, because "the process faulted" and
"the process died" are different and only the second ends it.  `KernelLog`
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
init that faulted at a stack address with a garbage resume address.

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
device polls.  The roadmap's
[device lifecycle](roadmap.md#the-device-lifecycle-which-no-level-names)
section states the dead ends that shape was chosen over.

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
is the decision about who mounts and where; the roadmap's
[device lifecycle](roadmap.md#the-device-lifecycle-which-no-level-names)
section carries what is left open, which is the CorePC layout the mount points
would belong to.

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

### The network, by protocol

**The network's first call is served.**  `NetworkStatus` (37) answers from the
interface the boot's exercise installed, the card up, the hardware address
it published, the protocol address this boot claims, and the gateway, and a
program reads the record back through `user_abi`'s wrapper:

```
protofire: process 1 asked the network, 24 byte(s)
```

The boot installs the interface where the card comes up, so the call answers
from state rather than from constants; a machine with no card installed
nothing, and that is the one case the call answers `NotFound` for.  Verified
by the line above on every machine, and by `init`'s own read-back, which
checks the state word and that none of the three addresses is the zeros a
boot with no card would have left.

**The datagram calls are served, and the receive parks.**  `BindUdp` (58) and
`SendToUdp` (59) answer through the registry; `RecvFromUdp` (60) is served by
the trap path, because it parks, the pipe reader's shape, with the same
re-check under the scheduler's lock.  `init` proves the whole of it with a
fork: the parent binds port 8612 and receives, the child binds 8613, sends
one datagram to the parent's port, and exits with the length it sent as its
status.  Measured on x86_64:

```
protofire: process 1 bound port 8612 as descriptor 4
protofire: a program blocks on a datagram socket
protofire: a datagram for port 8612 woke 1 blocked task(s)
protofire: process 7 sent 9 byte(s) to 10.0.2.15 port 8612
protofire: process 1 received 9 byte(s) from 10.0.2.15 port 8613
```

The datagram never touched the card: its destination is this machine's own
address, which is what loopback is, the sender's call and the receiver's
answer meet at the kernel's port table, so the exchange runs identically on
every machine the gate boots.  The wake line's count is a fact about the
interleaving, the way a pipe write's is: the parent parked before the child
sent in this boot, and a child that ran first would have found the datagram
already in its queue, parked nothing, and printed `woke 0`.  The two lines
the gate requires exact are the send's and the receive's, the lengths are
the program's own constant, and the sender record's port came out of the
datagram the kernel delivered, which only a delivered datagram could have
carried.

**The stream is whole, on loopback.**  TCP's state machine lives in `net`
the handshake, the segments, the acknowledgements, and the orderly close
and the boot runs the whole of an exchange through it: a listener on this
machine, a client whose connect completes inside the call, the client's
bytes echoed through the accepted end, and the close that leaves both ends
gone from the table.  Measured on x86_64:

```
protofire: tcp connected, listener 1, stream 2
protofire: tcp echoed 9 byte(s) of 9, round trip
protofire: tcp closed, both ends held in time wait
```

The exchange never touches the card: both ends are connections in the
kernel's own table, and a segment for this machine is delivered to the
peer's state machine inside the same exchange that carried it, which is
what loopback is, and why the exchange runs identically on every machine
the gate boots.

**A lost segment is sent again.**  The stack used to have no queue at all: a
sent segment was forgotten, so the first loss on a real wire hung the stream
for the rest of the boot, and every exchange above ran on a wire that loses
nothing so nothing noticed.  `net::tcp::Connection` now keeps what it sent and
the peer has not acknowledged, and a segment that waits past its timeout is
handed back to the caller to send again, with the timeout doubled, which is
[RFC 6298]'s backoff.  Five attempts, then the stream is abandoned and a
caller's next read answers end of file rather than nothing forever.

The clock is the caller's and the unit is microseconds.  That is not tidiness:
the first version of the reassembly timeout was written as a count of ticks
against a comment describing a hundred-hertz clock, and this kernel's slice is
a hundred **microseconds**, so a thirty-second window was three hundred
milliseconds and the sentence beside it was wrong by a factor of a hundred.
A duration written as a count of ticks moves whenever the slice does, so a
constant that means a duration is now a duration.

No wire this gate boots loses a frame, so a probe makes the loss rather than
waiting for one: it queues a segment without delivering it, walks the
schedule, and delivers what the table says is due.  Measured on x86_64:

```
protofire: tcp recovered 1 attempt(s), 12 byte(s), intact
```

The attempt count is the schedule's and the byte count is the peer's own
inbox, which only a retransmitted copy could have filled.

**A segment that arrives early is held, not dropped.**  The receive path used
to require the peer's position to be exactly the one it expected, so a wire
that reordered made the peer send each early segment again; the stream's speed
became the round trip's.  A segment ahead of the gap is now held, answered with
the duplicate acknowledgement that names the hole, and delivered in sequence
order the moment the gap closes.  A cache filled backwards lands as a whole
stream in one call, which is the assertion that separates "held and delivered"
from "held forever".

Two defects were found by the tests that describe that behaviour, and both
were the sequence arithmetic's.  `trim_held` measured how much of a held
segment the inbox had covered with `inbox_end - sequence`, which wraps to a
huge number for a segment that starts *after* the inbox, so a segment that had
not been delivered at all was deleted as "already covered"; and the direction
test for "is this segment ahead" was the same subtraction, so a straddling
retransmission was read as "far ahead" and held instead of trimmed.  Both are
`seq_before` now, and reverting either fails exactly the test that names it.

A straddling segment is trimmed rather than dropped: it starts before the
expected position and runs past it, which is what a peer's retransmission after
a partial loss looks like, and the bytes past the position are new.

[RFC 6298]: https://www.rfc-editor.org/rfc/rfc6298

**The lease is kept, and its clock is the boot's own.**  `Interface` holds the
`Lease` a server granted, `pump` asks `Lease::duty` what the clocks say, and a
lease at `Renew` sends [RFC 2131]'s unicast `REQUEST` to the server that
granted it.  A failure leaves the lease in place: one unanswered datagram is
not the clock, and tearing down an address to renew it turns a late reply into
an outage.  An expired lease releases the address, because keeping it would put
two machines on one.

The conversion was wrong and this change is what found it.  `lease_from` takes
the caller's unit, and the caller passed `1` while its clock counted
microseconds: an hour's lease was read as expired eighty-six milliseconds
after it was granted, so `duty` would have said `Expired` on the first pump and
the address would have been released before the boot finished printing its
lease line.  Nothing could see it because nothing called `duty`.  The scale is
`MICROS_PER_SECOND` now, and the kernel test goes through `lease_from` rather
than building a `Lease` by hand, because a hand-built one passes whatever scale
the caller used.

**The lease's third state is a broadcast, and it is verified.**  A lease moves
through `Bound`, `Renew` and `Rebind`: a renewal asks the one server that
granted it, and a rebinding asks every server on the link, because the one that
granted it has stopped answering.  The difference is one option's absence, so
`write_request` takes `None` for the server and the frame goes to the broadcast
address from this machine's own address.  Measured on all four boots:

```
protofire: dhcp rebound 10.0.2.15 for 86400 second(s) more
protofire: rebind sent, the wire answered
```

QEMU's user-mode DHCP answers a rebinding, which is what makes this the one of
the lease's three states a gate can prove end to end.  The probe runs it once
after the boot's own grant, and the line reports the server's answer rather
than the request having left.

**A renewal is due at half the lease and no boot can reach it, so it is held
where the difference lives.**  A server's default is a day and half of it does
not pass inside a boot, which is why `Renew` was "implemented" rather than
"verified": the states a boot *does* reach are the grant and the rebinding, and
both are broadcasts.

The gap was not the exchange, which is shared with the rebinding; it was the
**destination**, one address for a renewal and the broadcast for a rebinding.
That choice is a decision about a lease rather than about a frame, so
`net::dhcp::request_destination` owns it now and the kernel's two paths both
call it: the renewal asks `lease.server` and names it in the message, the
rebinding asks `BROADCAST_ADDRESS` and names nobody, and `Bound` and `Expired`
answer nothing because a caller that got there ignored the clock.  Four host
tests hold it, one per state, and the renewal's is the one no boot can write:
a lease that named no server answers `None` rather than guessing an address.

[RFC 2131]: https://www.rfc-editor.org/rfc/rfc2131

**A path that shrinks now tells the stream.**  Two gaps were the same gap: a
write went out as **one** segment, so a write larger than a frame built a frame
the card could not carry; and `demux` had no branch for ICMP at all, so a
router's report about this machine's packet was dropped unread.  Together they
made the failure this tree could not have explained: a sender whose packets are
too large gets silence, retransmits into the same silence five times, and
abandons the stream half a minute later.

A write is now a run of segments no larger than the path's payload, and a
fragmentation-needed report shrinks every stream the four-tuple it quotes
names, so one lost oversized segment fixes every later write.  Measured on
x86_64:

```
protofire: path mtu 1460 -> 536, the report reached the stream
```

The probe builds the report, because no wire this gate boots sends one: the
loopback is one machine and QEMU's user-mode network is a proxy with no router
on the path.  It hands the frame to **the same `demux` a received frame goes
through**, and the two numbers are the stream's segment size before and after.

The probe found three of this change's own defects, and all three were about
which end of a quotation is whose.  The reported MTU was applied with the two
ports swapped, so a loopback exchange shrank the peer's end and the probe read
the sender's unchanged size; the check for "was this packet ours" compared the
quoted packet's **destination**, which is right for a packet sent *to* us and
wrong for the one an error quotes; and the probe itself wrote this machine's
address in both fields, which no real report does and which let the wrong check
pass its own test.  The first two are host tests now, and the third is why the
probe writes the shape a router does.

An ICMP port or host unreachable mid-stream ends the stream it names, because a
party on the path has said the path does not exist; a report about a packet
that did not leave from this machine is refused, because a four-tuple match
alone would let a stranger end a connection by guessing a port.

**The IPv6 side of the same answer.**  `demux_ipv6` dropped every ICMPv6 error
unread, so [RFC 8201]'s packet-too-big had no consumer.  It reads them now, and
the reader is a second function rather than the IPv4 one with a flag, because
the layouts differ in the place the reading starts: an IPv4 error leaves four
bytes unused after its header word and quotes from eight, and IPv6's MTU word
**takes** those four, so its quotation starts at eight for a different reason
and its message ends four bytes later.

```
protofire: path mtu6 1460 -> 1220, the report reached the stream
```

1220 is 1280 less both headers, and 1280 is the floor [RFC 8200] guarantees, so
the number is checkable rather than measured.  The probe's first version
reported no change at all, and the reason was the same one the IPv4 probe had:
the quoted header's payload length claimed twenty bytes of transport while the
quotation carried eight, and a reader that takes the sender's word for a
length reads past what it was given.

**An off-link address now has somewhere to go.**  IPv6 had no default route:
`peer_hardware` answered every destination it did not have in its neighbour
cache with that destination's solicited-node group, so a frame for a machine on
another link went to a group no machine on this link answers.  A router
advertisement's **source** is a router willing to be a default, and its lifetime
says so; the interface records it when the lifetime is non-zero and the source
is link-local, and an address outside this link is now asked for through it.

The advertisement's two facts were entangled, which is why this was one change:
`learn_from_router` returned early when the advertisement carried no prefix, so
a router that offered only a default route taught nothing.  A prefix and a route
are separate, and the function reads both before it returns.

```
protofire: ipv6 route via fe80:0000:0000:0000:5055:0aff:fe00:0202, and an off-link address is asked for through it
```

The probe asks for the hardware address of an address no machine on this link
holds and asserts the answer came from the **router's** group rather than the
destination's.  Removing the route makes that line print `MISMATCH` and the
boot fail, which is the mutation this was checked with.

**Five network numbers moved out of `NotImplemented`.**  They are the frozen
range's own, and the ABI already fixed their contracts, so none of them is a new
decision: `GetHostName` (71) and `SetHostName` (72) are a name this
machine holds, `GetSockName` (73) and `GetPeerName` (74) are a `sockaddr_in`
written from the connection's own four-tuple, and `ResolveHostname` (93) is the
lookup the boot's DNS probe already runs.

```
protofire: process 1 set the machine's name, 0
protofire: process 1 socket is 10.0.2.15:9003
protofire: process 1 peer is 10.0.2.15:49160
protofire: process 1 resolved a name to 1746147226
```

All four are printed from a program at ring 3, not from the kernel: `init` sets
a name and reads it back, asks its own accepted stream where both ends are, and
resolves `example.com`.  That last number is `104.20.23.154`, which is the
address the boot's own DNS probe reports on the line above it, so the two
independently reached the same server.

Writing them found a deadlock that would have hung any handler of this shape.
`serve` holds the registry's lock for the length of a call, and the socket
lookups beside it (`tcp_stream_for`, `udp_socket_for`) take that same lock.  A
handler that reached for the free function instead of the `&mut SyscallTable`
the dispatcher hands it would take one lock twice in one thread, and the
symptom was a boot that stopped between two lines with nothing refused.  The
handlers take the table now, and `docs/fmts/syscall-abi.md`'s handler rule is
what made the difference visible: a handler's arguments include the table for
exactly this reason.

`GetPeerName` on a datagram socket answers `Unsupported`, because a datagram
socket has no peer: it never connected to one.  A stream over IPv6 answers the
same, because the ABI's record is fourteen address bytes and a sixteen-byte
address does not fit it.

**Two more numbers: `SetSockOpt` (79) and `GetSockOpt` (80).**  Three options
are served, and each one changes what it names: `SO_RCVBUF` is the window every
outgoing segment advertises, `SO_SNDBUF` is the congestion window a write may
not exceed, and `TCP_NODELAY` is whether a small write waits for a segment's
worth.  Every other number is `InvalidArgument`, which is the point of having
three rather than fourteen: a table of fourteen stores eleven options nothing
reads, and a field nothing reads is a promise to a program that asks,
not an option.

`SO_REUSEADDR` is deliberately **not** one of the three, and its absence is the
shape of this ABI's limit rather than an oversight: `BindUdp` names a port and
nothing else, so the option would have to be set on a socket that does not exist
yet.  A version that recorded the flag per process and spent it at the next bind
existed for one afternoon and was removed in this change, because no ring-3
program could reach it without a bind to name and the state it added was kernel
memory for a flag nothing observed.

```
protofire: options window 8192 -> 1000, congestion 14600 -> 4380, both options moved what they govern
protofire: process 1 set socket option 5 answered 0
protofire: process 1 read socket option 5 answered 8
protofire: process 1 set socket option 1 refused
```

The first line is the kernel's probe, and the three that follow are printed from
ring 3: `init` narrows its stream's receive buffer, reads the same number back
at the width a size has, and is refused an option this build does not serve.  The
probe is the one that says the numbers changed the connection, which a set and
get round trip cannot show, because a field that stored and returned a number and
was read by nothing would pass it.

[RFC 8200]: https://www.rfc-editor.org/rfc/rfc8200
[RFC 8201]: https://www.rfc-editor.org/rfc/rfc8201

**The window is a fact about the buffers, not a constant.**  `WINDOW` was
carried in every segment and enforced nowhere: this stack told each peer it had
eight kilobytes of room however full its inbox was, so a peer that filled it was
entitled to send more and what stopped it was the connection's memory growing.
The number a segment advertises is now the room the connection has left, the
inbox and the runs held ahead of a gap both counted, and bytes past it are
dropped rather than grown into.  A reader taking bytes reopens it, which is the
half that matters: a window that only ever shrank would close the stream for
good.

```
protofire: window 8192 -> 0, and a byte past it was refused
```

That line needed a probe of its own, because every exchange this gate runs
carries nine bytes or nineteen: a connection holding either advertises the same
number whether or not anything enforces it.  The probe fills the whole buffer
with one segment and reads the number back.

**A deadlock that happened once in seven boots, and the lock order that made
it.**  `ConnectLocal` woke a parked accept from inside its handler, and a
handler runs with the registry's lock held: `serve` takes it for the length of
the call.  So that path was `registry -> scheduler`.  `AcceptLocal`'s park
re-checks the queue from inside the scheduler's lock, which its own comment
argues is what closes the race between a fact and a park, and the re-check
attaches the accepted end, which takes the registry's lock: `scheduler ->
registry`.  One CPU could not do both at once, but two could, and did.

The symptom was a boot that stopped after `forked a process, child pid 9` with
nothing refused, no fault and no line after it, which is a deadlock's shape
rather than a failure's.

The measurement is a controlled pair: the two trees differ by this one patch,
on one machine, with one profile, forty boots each.

| tree | complete boots |
|---|---|
| before the fix, `64f6c138` | 38 of 40 |
| after it, `484b77ab` | **40 of 40** |

Both failures stopped on the same three lines, the last of them the fork the
child is about to connect from.  That is the pair of calls whose locks were
reversed, reached from the two CPUs the boot starts.

What replaced the wake is a flag.  A handler that makes something a parked task waits
for says so (`Dispatch::completing`) instead of waking, and the caller of
`serve` wakes **after** the registry's lock is released.  A handler cannot
arrange that itself, which is why the flag is the mechanism: the order is the
whole point.

```
protofire: a local connect woke 0 blocked task(s), descriptor 12
```

The line is a gate line again, with the descriptor the last field.  It was not
one before because whether a read parks or finds its bytes already there is the
scheduler's choice; the wake itself is not, and it is now printed on every
boot.

**A route table, and the longest match decides.**  The stack had one IPv4
gateway and one IPv6 default router, both fields on the interface: a table with
one entry, which is enough for a machine on one link with one way out and
stops being enough the moment there are two.  `net::route::Table` is the same
arithmetic at every size: a route is a prefix, a length and an optional next
hop, a destination goes to the longest match, and no match is `NotFound`
rather than a guess.

A route with **no** gateway is a destination on the link, which is a case a
single gateway could not express: the frame goes to the destination's own
hardware address instead of a router's.  A `/0` route is a default and needs no
special case, because it loses to every other match by being the shortest.

```
protofire: routes 1 -> 2, and the longer prefix chose 2
```

The probe adds a route to a prefix the default also covers and reads which
hardware address the frame is addressed to.  Searching for the **first** match
instead of the longest prints `chose 1, MISMATCH`, which is the defect the probe
exists for: a stack that never looked at the destination.

A connected subnet is deliberately **not** seeded from the address's class.
The first version did that, and a `/8` guessed from `10.x` made every host in a
private cloud "on the link" and sent frames to addresses no neighbour answers
for.  What adds a connected route is a lease carrying a subnet mask or an
advertisement carrying a prefix, and both state the length rather than guessing.

**The packet filter, and the four calls above the frozen range.**  The ABI
named `FilterAddRule` (122), `FilterRemoveRule` (123),
`FilterSetDefaultAction` (124) and `FilterGetStats` (125) and this build served
none of them, so a program that wanted a policy had numbers to call and
`NotImplemented` to read.  The four are served now, and the mechanism behind
them is `net::filter`'s: an ordered rule list, the first match deciding, a
prefix and a port range in each rule, and a flow table the stateful rules fill
so a reply finds the answer its request already got.

**A filter with an `enabled` flag has a shape that is the bug.**  Such a filter
starts with it `false`, and if no call among its four sets it, every packet takes
the `if !enabled { allow }` path, so the rules a program installed are consulted
by nothing while each call answers success.  There is no flag here to leave off.
A filter with no rules is one
whose default action decides everything, the boot installs one that allows, and
what a call can change is the rules and the default, which are the two things
that decide.

```
protofire: filter dropped the datagram under a rule: yes, delivered it once removed: yes, and an outbound rule kept a frame off the card: yes
```

The line has three verdicts and the boot requires all three, because each half
is passed by a filter that is broken the other way.  The datagram is one this
machine sends itself through the demux; under an inbound deny rule it must
**not** reach the bound port's queue and the drop counter must move, and with
the rule removed the same frame must arrive.  The third verdict is the outbound
half, which the first two cannot cover: the frame goes through the same
`submit_filtered` the three senders call, against a card that counts what
reached it, and a refused send must leave the count at zero.  A send that
submitted the frame and then returned `PermissionDenied` would look like a
refusal from the caller's side and be a packet on the wire, which is why the
count and not the answer is what the line reports.

The filter runs in the demux **before** any transport reads a byte, so a
dropped SYN makes no stream, a dropped datagram fills no queue, and a dropped
fragment spends none of the reassembly cache.  Inbound and outbound are two
decisions because a rule names one direction or both, and the two are separate
functions so a call site cannot pass the wrong one.

`net::filter` is 19 host tests: the match order (including the case a two-rule
test cannot reach, an allow before a deny), a port rule refusing a packet whose
header carried none, a prefix matching every address under it in both families,
the canonical flow key that makes a reply and its request one entry, expiry at
each protocol's own lifetime, the sweep's rate limit, the two bounds refusing
rather than growing, the counters following the verdicts, and the record
validation that refuses a rule no packet could match.

**Multicast routing, and the forwarding it does.**  `MrtInit`, `MrtDone`,
`MrtAddVif`, `MrtDelVif`, `MrtAddMfc` and `MrtDelMfc` (169-174) were named in
the ABI and served by nothing.  All six are served now, and the part worth
saying is not the tables: it is that this stack **forwards**.  A multicast
packet is read because a cache entry names its group, and it leaves by each
interface its entry names with the hop count spent.

Tables alone are not forwarding, and this is the shape to avoid: a cache written
by the syscalls and read only by a `tick` that ages entries out describes a
stream nothing forwards.  That is the same shape as the packet filter's
`enabled` flag, and the probe is built to fail on it.

```
protofire: forwarded multicast from 167772674 to 4009820675 with ttl 4, 1 interface(s)
protofire: multicast forwarded 1 frame(s), ttl 5 -> 4, payload intact
```

Three facts on the required line, because a forwarding path breaks three ways
and each looks right through a different window.  **One frame reached the
card**: a table nothing reads sends nothing.  **The hop count fell from five to
four**: a forwarder that copied the arriving count would loop until something
else stopped it.  **The payload is the sender's**: a copy that rebuilt the frame
around its own bytes would forward a datagram nobody sent.  The probe swaps the
interface's card for one that records, hands the demux a frame a sender would
have built, and reads the frame the card was given, so all three are measured
on the bytes and not on a counter.

The two tables are `net::multicast`'s and the locks are the kernel's, the
arrangement the packet filter uses.  Three pieces of the stack had to grow for
the forwarding to be real, and each has its own test:

- `ipv4::parse` keeps the **time-to-live**, which every receiver ignored and a
  forwarder reads.
- `ipv4::is_for` takes the **groups this machine joined**.  A host that read
  every group's traffic would be a host that had joined all of them, which is
  the mistake the parameter prevents.
- `ipv4::multicast_mac` is [RFC 1112]'s mapping, `01:00:5e` and twenty-three
  bits of the group.  It is lossy on purpose, thirty-two groups to one hardware
  address, and the test asserts two groups that collide rather than pretending
  the mapping is one-to-one.

A **rate limit** is stored and not enforced, and `MrtVifDef::rate_limit` says
so in its own documentation.  A rate needs a clock and a bucket, a drop from
either is silent, and a field that claimed to act would be the `enabled` flag
again under another name.

[RFC 1112]: https://www.rfc-editor.org/rfc/rfc1112

**IPsec: ESP sealed, opened, and replayed against.**  `IpsecAddSp` (164),
`IpsecDelSp` (165), `IpsecAddSa` (166), `IpsecDelSa` (167) and `IpsecGetStats`
(168) were named in the ABI and served by nothing.  All five are served, and the
part that matters is the encapsulation: a datagram a policy protects leaves as
ESP and is recovered on the other side.

```
protofire: esp sealed 1, opened 1, the wire carried ciphertext, and the replay 0 byte(s)
```

Three facts, because ESP is broken three ways and each looks like a working
tunnel through a different window.  **The wire carried ciphertext**: a stack
that set the protocol number to 50 and sent the datagram unchanged is a stack
whose peer decrypts garbage, and a counter saying "encrypted 1" would not show
it.  **The bytes came back**: the round trip runs through `ipsec_open`, which is
the function the demux calls.  **A repeat produced nothing**: the same payload
delivered twice yields one delivery, which is what makes ESP a protocol and not
a cipher.  Mutation-tested: skipping the seal prints `sealed 0 ..., PLAINTEXT,
MISMATCH`; removing the window check prints `opened 2`; sealing with a copy
prints `PLAINTEXT, MISMATCH`.

**The loopback was a real hole, and it is closed.**  `send_datagram`'s loopback
shortcut delivered straight to the port table, so a datagram this machine sent
itself never saw a policy: a protected service was reachable in plaintext by
naming the machine's own address.  The shortcut is about the card and not about
the protocol, so a loopback send is now sealed, opened, and then delivered,
which is also what spends the sequence number a replay would be checked
against.

`net::ipsec` is 16 host tests over both AEADs.  Two of them exist because a
mutation showed the first version could not see the defect:

- the **nonce** test asserts the twelve bytes each algorithm derives.  A round
  trip cannot catch a wrong nonce, because a nonce derived wrongly on both
  sides agrees with itself; the middle word is zero for [RFC 4106] and one for
  [RFC 7634], and that difference is the whole test.
- the **failed tag** test asserts that a forged payload does not advance the
  window.  The window is consulted before the tag and advanced only after it
  verifies, so a stranger cannot burn the sequence numbers the real peer is
  about to use.

AH and tunnel mode are refused with `Unsupported` rather than served: AH needs
the mutable IPv4 fields zeroed before its sum, and tunnel mode needs a second IP
header around the ESP one.  A refusal at the call is better than a packet the
peer's policy drops in silence.

[RFC 4106]: https://www.rfc-editor.org/rfc/rfc4106
[RFC 7634]: https://www.rfc-editor.org/rfc/rfc7634

**DCCP: a second datagram transport, with a state machine that runs.**  The
seven `Dccp*` calls (157-163) were named in the ABI and served by nothing.  All
seven are served, over `net::dccp`: [RFC 4340]'s generic header, the ten packet
types, the nine states, and a connection table with a listener's backlog.

```
protofire: dccp client open, carried 4 byte(s)
```

One line and two claims, because the probe drives a whole connection through
**the function the demux calls**: a Request arrives at a listener, the accept
takes it, the Response opens the client, and the first datagram lands in the
server's inbox.  A stack that stored headers and had no states prints a table of
ports and passes nothing.  Mutation-tested: removing the transition below prints
`carried 0 byte(s), MISMATCH`, and so does delivering no data at all.

**The probe found a state-machine gap, and it is fixed.**  A server in
`ResponseSent` was refusing a `DataAck`, which is the packet a client sends when
its acknowledgement and its first datagram are one segment, so the server refused
the first thing the client ever sent.  `RESPOND -> OPEN` on an acknowledging
`DataAck` is now the transition, and `a_data_ack_opens_a_server_that_sent_its_response`
is the test.

**Three deadlocks were found the same way, and each is a rule now.**  All three
were a lock held across a call that takes it again, on a mutex that is not
reentrant:

- a guard created inside a call's **argument** lives until the whole statement
  ends, so `dccp_connect(..., INTERFACE.lock().as_ref()..., ...)` held the lock
  while `dccp_connect` took it;
- `dccp_send_segment` read the interface and then handed the segment to
  `deliver_dccp`, which reads it too;
- a reply handed back to the demux answers itself, forever, so a segment this
  stack composes for a peer never re-enters `deliver_dccp`.

The probe drives both directions through `deliver_dccp` directly rather than
through the card, and that is stated where the probe is: a frame this machine
addresses to itself comes back through QEMU's network ring, and a probe that
depended on that would be measuring the emulator's reflection rule rather than
this stack.

**The header is written extended and read both ways.**  Sixteen bytes with a
forty-eight-bit sequence number.  A short form's twenty-four bits wrap in
minutes at a stream's rate, and the reader accepts both forms because a peer may
send either.  The **redundant `X` bit** is checked: byte eight's bit 4 and byte
nine's bit 7 carry one value, and a reader that took one and ignored the other
would read a short packet's sequence number from the wrong bytes.

**No CCID**, and the module says so: congestion control is [RFC 4340]'s
pluggable part, and a connection here has what the protocol requires of every
implementation, a sequence space, a window and acknowledgements, and no
algorithm.

`net::dccp` is 28 host tests: the header's round trip for all ten types, the
short form, the reserved types, the redundant bit, a data offset inside the
header, the wrap-safe sequence comparison, and every state transition including
the one above.

[RFC 4340]: https://www.rfc-editor.org/rfc/rfc4340

**TLS 1.3: the protocol, and the call that cannot use it.**  `TlsConnect`
(121) was the last of the 23 above-frozen-range protocol numbers and the largest.
`net::tls` now has the record layer, the key schedule and the handshake
messages, and the call is served as far as this machine allows.

```
protofire: tls handshake finished verified yes, and carried 5 byte(s) under the application keys
```

**Three limits, and none of them is a defect to fix later without a peer.**

First, **there is no TLS server on this machine.**  QEMU's user-mode network
answers ARP, ICMP and UDP, and it does not terminate TLS; `ConnectTcp` refuses a
peer that is not this machine.  So `TlsConnect` opens the stream, builds a
ClientHello, sends it, and answers `Unsupported`, and the boot line says how many
bytes went so the half that ran is visible.  A call that refused without
building a hello would be a number and nothing more.

Second, **`TlsConnect` does not yet drive the certificate verifier from a live
peer handshake.**  `net::x509` reads DER, verifies signatures, enforces CA
constraints and matches subject alternative names, and the trust-anchor calls
use it.  The TLS call still has no server on this machine to exchange a chain
with, so its boot probe carries the handshake half and the certificate work is
proved by host tests against real DER.  A parser that skipped the extension
which says "not for this name" would pass a chain a real client refuses; the
current verifier reads that extension and has no common-name fallback.

Third, **the boot probe proves agreement and not rejection.**  It runs both sides
of a handshake against each other, which is the strongest evidence available
without a peer: a real X25519 exchange, one schedule derived twice from one
transcript, each side's Finished accepted, and a record in each direction under
the application keys.  A mutation that removed the Finished comparison from the
probe did **not** change its line, because both sides here are right.  The
rejection half is host tests, and the mutation that made `finished_value` a
constant was caught by `a_forged_finished_does_not_verify`.

`net::tls` is 18 host tests: the record round trip for both suites, the outer
type being `application_data` whatever the inner one is, the nonce's
construction asserted byte for byte against [RFC 8446] §5.3 (a round trip cannot
catch a wrong nonce, because a nonce built wrongly on both sides agrees with
itself), a failed tag leaving the counter alone, the ClientHello's length fields
walked the way a server walks them, a ServerHello naming a group nobody offered
being refused, and an all-zero X25519 output refused as [RFC 7748] §6.1 requires.

[RFC 8446]: https://www.rfc-editor.org/rfc/rfc8446
[RFC 7748]: https://www.rfc-editor.org/rfc/rfc7748

**X.509: the certificate chain TLS was missing, on host tests.**  `net::x509`
is [RFC 5280]'s certificate: a strict DER reader, the fields a verifier reads,
the signature check that makes a chain a chain, and the name matching that
decides whether the certificate is for the host you meant.  `TrustAnchorAdd`
(194) and `TrustAnchorRemove` (195) are served too, so a program can add a root
and withdraw it.

Thirteen host tests, and the ones that matter are against **real certificates**:
a self-signed root for `example.test`, a root that signs a CA intermediate that
signs a leaf, and a root that signs a `CA:FALSE` intermediate.  Each is DER
openssl wrote, and a document built by this tree's own helper would be one
shaped by the parser's assumptions.

What the tests establish, and each was mutation-checked:

  * a real certificate parses, its **signature verifies under its own key**, and
    a self-signed certificate is its own anchor;
  * a three-hop chain verifies from the root down, and the same chain with an
    intermediate missing is `IssuerMismatch`;
  * a `CA:FALSE` intermediate that signed a leaf is
    `NotACertificateAuthority`, and both signatures in that fixture are real, so
    the refusal is attributable to the rule and not to a bad fixture;
  * the name rules: case folding, one label for a wildcard, the wildcard only
    leftmost, and **no common-name fallback**;
  * the DER reader refuses the indefinite length, a length past the document, a
    long form of more than four bytes, and a multi-valued relative name.

**A defect found in the chain check, and fixed here.**  The CA rule was written
as "every certificate except `chain.first()` must be a CA", which by identity
skipped the rule for a chain of one.  Exempting by **position** is the fix: the
leaf is index zero and nothing hangs below it, and every certificate above it
vouched for the next one down.

**A defect this exposed: ECDSA after the network exercise, found and fixed.**
On aarch64, verifying a chain faulted inside `ecdsa_p256_verify`.  On x86_64 the
same call returned the right answer, and `cargo test -p crypto` passes every one
of its 64 tests on the host.  The cause was the heap's second allocator, recorded
further down this section; the fault is gone now that the free lists are one
`static`, and the chain check after the network reports `verified yes`.

Where it happens was narrowed by measurement rather than by reading, and the
answer is not the one this entry first recorded:

- **`libs/crypto` is not the defect.**  The same source, built for
  `aarch64-unknown-none` by an out-of-tree harness with the kernel's own
  profiles (`opt-level = "s"` with LTO and one codegen unit, and `opt-level = 1`
  with debug assertions and overflow checks), verifies correctly.  So does the
  kernel itself when the call is made from `boot.rs`: `verified=1`, eight times
  in a row, with no network in between.
- **The inputs are not the defect.**  A canary at the failing site prints the
  key, hash, `r` and `s` it is about to pass, and every byte matches the
  constant.
- **The stack is not the defect.**  At the failing call `sp` is
  `0x4499b010`: sixteen-byte aligned, as the ABI requires, with 36 KiB still
  below it to the bottom of the reservation at `0x44992000`.
- **The trap path is not the defect.**  A pattern written to `v0` and read back
  at the failing site matches, so the exception entry is restoring the SIMD
  state it saved.  Masking IRQs around the chain check changed nothing.

**The heap is the defect, and the trigger is not the network.**  Walking the
allocator's own free lists with `verify_kernel_heap` says where the damage
starts: it is clean immediately after `heap::bring_up`, and it is already
damaged before `exercise_network` is called at all.  Bisecting the boot puts the
first break inside `volume::attach_device`'s call to `devices::find_virtio_block`,
and inside that, after the `Arc::new(MappedBar { .. })` that the first BAR's
mapping builds.  Nothing about the network is involved: the earlier entry's
`ping_gateway` was the first consumer big enough to trip over damage that was
already there.

The damage has one shape.  `verify_kernel_heap` panics in `scan_free_lists` with
`block 0x1 outside heap`, and the diagnostics printed around it name the chain:
the free list's head is the heap's first block at `0x4098fa40`, and the block
after it is `0x1`.  `block_next_free` reads the word at `block + 16`, which is
`FREE_NEXT_OFFSET`, and that is also where the payload of an allocated block
begins.  The allocation trace shows an `alloc` at exactly `0x4098fa50`, which is
`0x4098fa40 + 16`: a block was handed out while it was still linked into a free
list, its new owner wrote the reference count over `next_free`, and the walk
then followed `0x1` as a block address.

This is where the record stops claiming and starts asking.  The allocator
removes a block from a free list by recomputing the list from
`block_size(block)` and then scanning **that** list for the block.  If the size
word is not the one the block was inserted under, the scan is a different list,
finds nothing, and leaves the block linked.  That fits every observation above,
and it is a hypothesis rather than a finding: proving it needs a test that
allocates, writes the payload, and then walks the lists, which is the first
thing to write in `libs/allocator` and not a thing this entry did.  A host test
that does exactly that passes for every size from one to five hundred and twelve
bytes, so the allocator's arithmetic is right on the host and the defect is
something the host does not do.

What is measured is narrower, and it is enough to name the subsystem: the free
list's head is the heap's first block, the block the walk reaches next is `0x1`,
the word it read is the one an allocated block's payload begins at, and the
allocation trace records a payload at exactly that address.  The block was
handed out while it was still linked, and its new owner wrote a small integer
over the link.

**There is a write past the end of the heap, and a sentinel proves it.**  Putting
two pattern-filled arrays on either side of the heap's region, in one `repr(C)`
object beside it, and checking them at two points in the boot gives a cleaner
answer than any of the above: both are intact immediately after `heap::bring_up`,
and the one **after** the heap is scribbled before `exercise_network` is called.
So the damage is not the heap's arithmetic going wrong inside its own region.
Something writes past the region's end, and the free list's `0x1` is downstream
of that write.

That experiment is not in the tree.  It is four lines of static and a check,
it changed the heap's address when it was added, and a probe that moves the
thing it measures is not evidence a gate can keep.  It is recorded here because
its result is what the next session should start from, and because reproducing
it is cheaper than the bisect that led to it.

**What the free list holds, measured.**  `AllocatorState` sits at
`0x44989a48` when the heap ends at `0x44989a40`, which is eight bytes: only
`HEAP_TRACE_CURSOR` is between them.  Its `free_lists` array is at `state + 112`,
which is where `offsetof` puts it and not where a reader counting fields by hand
would.  The heap's first block is class 26's list head, and at two points in the
same boot its first four words read:

```text
before the mount   67108864       0  0  0      free, whole, unlinked
after the mount          65       0  1  1      used, 0x41 bytes, link is 1
```

`65` is not a block size: bit 0 is the in-use flag and `0x40` is the extent, so
the block really was handed out at 64 bytes.  The trailing `1` is the reference
count an `Arc` wrote into the payload, which is the same word `block_next_free`
reads as the link.

**And the trace that would explain it makes it go away.**  Instrumenting every
insert and removal by class, every allocation of a block in the heap's first
page, and every coalesce, produced a sequence in which each removal matched an
insert and every class agreed with every size.  It also produced a boot that ran
to the end: the same source, one diagnostic more, and no `0x1`.  That is not the
first time: `0..4` indices instead of `iter().enumerate()` moved the panic to a
data abort, `#[inline(never)]` and a wider `prod` each turned it into a wrong
answer, and the sentinel arrays moved the heap itself.  **Every attempt in this
record that changed the build changed the symptom without changing the
arithmetic**, and that is the single most useful fact about this defect: it is
layout sensitive, so a probe is the worst instrument for it and a gate that only
boots is nearly useless.

What that leaves is a defect a session cannot finish by reading.  The next one
should not add a probe inside the allocator.  It should build the same image
twice with a one-byte difference that does not touch the allocator, confirm the
fault flips, and then use a hardware watchpoint on `free_lists[672]` under
`gdb-multiarch`, which is the tool that does not perturb the layout at all.

**The reproducer is six lines and no certificate.**  Two calls to
`allocator::verify_kernel_heap` are enough with nothing else added:
one immediately after `heap::bring_up` survives, and one immediately after
`volume::mount_everything` panics with `block 0x1 outside heap`.  No `net::x509`,
no ECDSA, no network card, no virtio driver in the picture beyond the disk the
mount opens.  That is the thing to hand the next session, because every earlier
description of this defect needed a certificate and a chain and a boot that ran
long enough to reach them, and none of that is load bearing.

It also says where the search should start.  `mount_everything` builds the
PyroFS image, attaches the block device and does the rest of the mount, and an
earlier bisect in this record already put the first break inside
`volume::attach_device`'s call to `devices::find_virtio_block`, after the
`Arc::new(MappedBar ..)` that the first BAR's mapping builds.  The damage is in
that sequence and not anywhere in the network stack.  The earlier entries spent
a session and a half on the network because a certificate was the first consumer
big enough to fall over; the allocator was already broken before the first frame
was sent.

**A static audit of the allocator's own address range, and what it rules out.**
`AllocatorState` is 5752 bytes with `free_lists` at offset 112 and 704 entries,
measured on the host rather than counted by hand.  `HEAP_MODEL` was 5760 bytes
when this was measured, so the eight bytes in front of the state were
`SpinLock`'s word, and the whole object was the only static in
`[0x44989a48, 0x4498b0c8)`: the next symbol began exactly at the end.  That ruled
out the cheapest explanation, which was an unrelated static beside the allocator
overrunning into it, and it left two ways in: a store through a pointer the
allocator computed, or a store through `&mut AllocatorState` with an index out of
range.

The audit was sound and aimed at a store that never happened.  `HEAP_MODEL` is
zero-sized now: the state it used to hold is the `STATE` static, and the type
carries nothing.  The two writers it named are still the only two, and neither
was ever wrong; the array they wrote was correct for the allocator doing the
writing, and wrong only for the second one that read it.

The page tables sit immediately in front of the heap, which is worth knowing and
is not the answer.  `TABLES` spans `0x40154000..0x40986000` and the heap starts
at `0x40989a40`, so a `Tables` overrun would reach `KERNEL_HEAP` first and the
heap model 64 MiB later.  `re_encode` and `map_device_blocks` both write leaves
whose addresses came from `build`, which builds a table entry for every level
below the root; the device path taken for BARs below four gigabytes is
`re_encode`, which only rewrites an entry that already exists.  Neither reaches
the heap model.

**The checkpoints that survived a one-byte probe, and the ones that did not.**
Writing one character and walking the heap after it puts `build_image` on the
clean side and `find_virtio_block` on the damaged side, with a disk attached.
Two attempts to confirm that on a machine with no disk disagreed with each
other: one boot reported the damage and another reported none, from two
checkpoint layouts.  That is the same instability as everything else in this
record, and it is why the audit above is worth more than the checkpoints: the
address arithmetic is a fact about the image, and a checkpoint result is a fact
about one build of it.

**The gate keeps its debug assertions, so the index branch is ruled out.**  The
gate boots `--profile debug`, which is `[profile.dev]`: `opt-level = 1`,
`panic = "abort"`, and the default `debug-assertions = true`.  That was measured
rather than read off the manifest, with a `debug_assert!(false)` in the boot
that panicked.  So `list_index`'s `debug_assert!((FL_MIN..=FL_MAX).contains(&fl))`
and `debug_assert!(sl < SL_COUNT)` are live in every boot this record describes,
and an out-of-range index would panic inside `list_index` rather than leave a
list corrupted for `scan_free_lists` to find.  **What is left is the other
branch: a block address the allocator computed.**

**The word that is wrong is the first block's link, and the removal that
precedes it is clean.**  Three counters, one token each, on the list class the
heap's whole size maps to:

```text
[672I block=0x40989a40 size=0x4000000 head=0x0]   ensure_init
[672I block=0x40989a40 size=0x4000000 head=0x0]   a second insert of the same block
[672R block=0x40989a40 next=0x0]                  removal, and the head becomes 0
```

The removal sets the head to `0`, which is what a correct unlink does.  The
damage appears **after** it, and the word is not a stray pointer: reading it
back gives `word = 0x1` at `slot = 0x40989a50`, which is `state.start + 16`, the
`next_free` field of the heap's first block.  That block's header says
`size = 0x40` and `used = true`: it was handed out at sixty-four bytes, its new
owner wrote a reference count of one where the link is read, and the list head
still named it.  A sixty-four-byte block does not belong on the class a whole
64 MiB block is filed under.  The counters record one insert and one removal for
that class after `ensure_init`, so whatever put the head back did not go through
`insert_free_block`; which store did is not established, and it is the question
the next attempt should answer.

**The `protofire` reading is back, and it is reproducible.**  An earlier entry
reported `0x7269666f746f7270`, the first eight bytes of the volume label, in the
free lists; a later draft withdrew it on the strength of three runs that saw
`0x1` instead.  That withdrawal was wrong.  The same build, run four times,
reports the label four times, and a checkpoint pair puts it inside
`MemoryBlockDevice::new`: a walk immediately before it survives, and a walk
immediately after it finds `block 0x7269666f746f7270 outside heap`.

The withdrawal's argument was that every write of the label in the tree is a
`copy_from_slice` into a slice, which cannot silently run past its end.  That
argument is right and does not apply, because nothing here writes the label past
anything: the bytes in the free list are the **contents** of the `String`
`name.to_string()` builds, and the only way eight bytes of a heap-resident string
appear at `state + 112 + 5376` is for a store to have been given that address.
A `debug_assert!` in `allocate` that every returned payload lies inside the heap
never fires, so the allocator did not hand out the wrong address either.  What
ships the string's bytes to the allocator's own state is therefore not the
allocator and not PyroFS, and that is the narrowest this record has been.

**A machine with no disk fails the same way, so nothing in virtio is involved.**
Four runs with `virtio-blk-pci` attached and four with no disk at all, on one
build, each reported the damage 4 of 4.  The diskless path takes
`MemoryBlockDevice` and never touches PCI, DMA or a device queue, so the search
has no business in the driver layer.

**Three machines, one defect.**  The same two lines in `kernel_main` that walk
the heap after `mount_everything` report the damage on x86_64 and on riscv64 as
well as on aarch64, and on x86_64 they report it 3 of 3 from one build with the
heap at a fixed address.  Nothing about this is aarch64 specific, and the reason
aarch64 is where it was found is that aarch64's boot is the one whose later
consumers were large enough to fall over.

That matters for the work more than the diagnosis does.  x86_64 boots in seconds
under the gate, its heap address is the same run to run, and the failure is
deterministic there, so it is the machine to reproduce on.  Every earlier
measurement in this record was taken on the slowest of the three.

**The chain's head is valid and its first link is not.**  Reading the slot the
walk complains about, with two words either side, gives:

```text
slot 0x4a25fb8, idx 672
around: 0  0  0xa24a40  0  0
```

The slot holds `0xa24a40`, which is the heap's first block and a perfectly good
address; the words around it are zero.  So the free list is not what was
overwritten.  `0xa24a40` is a **free** block, correctly linked as the head of its
class, and the word that is wrong is the one sixteen bytes into it, which is
where `block_next_free` reads and where an allocated block's payload begins.
That word holds whatever the last writer of the block's payload left there, and
the block is free now, so either the payload was written after the block was
returned to the list or the block was never taken off it.  The counters in the
earlier entry say the removal happened and set the head to zero, which leaves
the first: a payload write that arrives after the block is free again.

**The block a list names is marked used.**  One more line, taken at the walk,
settles what the head is:

```text
free block 0xa23a40  size 0x40  used true  link 0x1
```

The head of class 26's list is a block whose own header says it is in use and
whose extent is sixty-four bytes.  `insert_free_block` beginning
`debug_assert!(!block_is_used(block))`, and that assert is live in this profile,
so the insert that put it there did not go through `insert_free_block`.  The only
other write to `free_lists` is `remove_free_block`'s
`state.free_lists[idx] = next`, and `next` comes from `block_next_free(current)`.
So the head was written from a link the walk itself read out of some block, which
means one free block's `next_free` word held the address of another block rather
than zero or a third free block's address.

That closes the loop this record has been going around, and the sentence it ends
on is a hypothesis with one measurement behind it: a free block's link word
holds payload bytes, `remove_free_block` copies that word into a list head, and
the next walk follows it to a block that is in use.  What the measurement shows
is the last step of that (a list head that is a used block) and the earlier ones
follow from where `next` comes from, but the write that puts payload bytes into a
**free** block's link is the one still to be found, and it is the only one left.

**Five explanations tested with a panic and ruled out.**  Each of these was a
`panic!` at the point where it would have happened, run on x86_64, and each left
the failure unchanged, which is what makes the list worth carrying forward:

- `initialize` runs once, so the heap's first block is linked once.
- No `allocate` returns a payload inside a block a list still names, so the
  allocator never hands out a linked block.
- No `remove_free_block` is asked to remove a block that sits on a different
  class's list, so every removal's class agreed with its block's size.
- No removal meets a block whose link names itself.
- No walk meets a free block whose link is a used block's address before the
  head that is itself a used block.

The last two deserve a note on why they are not contradictory with the head
being a used block.  The removals are all consistent and the walks that were
instrumented did not see a bad link, while the **head** of class 26 is a used
block, and by `mapping` a 64-byte block belongs to class 6, not class 26.  So the word
holding it did not come from any removal that was traced, and it did not come
from `insert_free_block` either, which asserts the block is free.  That is the
shape the next attempt has to explain, and it is narrower than "the heap is
corrupted": **one array element holds an address that belongs to a class it
could not have been filed under.**

**Two more measurements, and one assumption of mine that was wrong.**  The cells
either side of the bad one are zero:

```text
idx 672 near 0 0 a23a40 0 0
```

so this is one word written, not a run of them, and an out-of-range index into
`free_lists` is not what did it.  And a removal never leaves its block at the
head it named, which was checked by panicking in `remove_free_block` when the
slot still held the block on return; that never fired.

The assumption that was wrong is worth recording because it cost a build:
`find_suitable_block` returning a block from a **higher** class than the request
is the TLSF search working as designed, not a defect.  A search for class 48
returning the 64 MiB block of class 672 is exactly what the upward scan is for,
and a check that treats the two classes having to agree as an invariant panics on
the first large allocation:

```text
search asked class 48 got a23a40 of class 672 size 4000000
```

**Three more checks the same way, all clean.**  A block just marked in use is
reachable from no list at any position, not only at a head.  That check was first
written inside one of the three carve branches and missed the other two, which is
worth recording: the branches end at different places and only the last one had
it.  Moved after the branch, it still never fires.  `coalesce` never merges into
a block that is in use, checked at the point where it would have to.  And a
removal never leaves its own block at the head it named.

So the three functions that could put a used block into `free_lists` are each
clean by measurement, and the array element is still wrong.  That contradiction
is the whole of what is left, and it says the store happens somewhere none of
these three functions is on the stack: not the search, not the carve, not the
coalesce, not the removal.

**The instrument matters as much as the machine.**  `panic!` at a candidate
survives where `diag::write` made the fault disappear, and the difference is
that a formatted diagnostic goes through `core::fmt` and the allocator while a
panic does not.  Every earlier attempt in this record that printed a diagnostic
from inside the allocator changed the symptom; the ones that changed the
arithmetic did too.  Every measurement in this entry that is worth having was
taken with a panic on x86_64, which boots in seconds and fails at a fixed
address.

**The defect was not a regression from the restructure.**  A comparison against
the archived tree, read-only source material and not part of this one, found the
heap module there differing in comment wording, in `println!` becoming
`diag::write`, and in one compile-time assert; the allocator differs in how the
lock is spelled and in nothing else, and `MemoryBlockDevice` is byte for byte the
same.  With those files equal and the mount path equal, the defect is in code
both trees share.

What the archived tree does not have is a call to `verify_kernel_heap` anywhere
in its sources.  The function exists there, and nothing invokes it, so the
attributes below were never checked on a boot: the physical walk every boot does
was always clean, and the free lists were only ever read by code that had a
reason to follow one, which is the same asymmetry that let this defect survive
here until a walk was added.

That answers a question worth asking and does not move the search: the defect is
not new, so looking for what the restructure broke would have been looking in the
wrong place.

**The checker now looks at both structures.**  `check_invariants` walked only the
physical chain, which is the reason a walk after every allocation reported clean
on a heap whose next walk panicked: the headers and the boundaries between them
were all exactly right, and the list naming a used block was the one structure
nobody read.  It walks the free lists now, and reports the defect as
`a free list names a block marked in use` rather than leaving the next walk to
trip over an address.

`a_free_list_naming_a_used_block_is_reported` links a freshly carved block as
the head of its own class's list and asserts the walk names the used flag rather
than passing.  Removing the check makes that test fail with
`a list naming a used block walked clean`, so the test is doing the work it says.

With the checker widened, `heap_audit` was turned on for a boot: it audits after
every allocation and every release and reports the first operation that sees
damage.  It reported nothing, which is this record's contradiction stated with
the allocator's own instrument instead of a hand-written panic.  The write is not
inside an allocation or a release, and every later attempt should start from
that.

**And the boot's own check was reading one structure too.**  `verify_kernel_heap`
called `scan_free_lists` and nothing else, while `check_invariants` was reached
only from the audit and the damage report, so the widened check above would
never have run on a boot.  It runs both now, and the boot reports:

```text
a free list names a block marked in use
verify_kernel_heap: HeapDefect { address: 10631744, reason: "a free list names a block marked in use" }
```

`10631744` is `0xa23a40`, the heap's first block, named by the class a whole
64 MiB block is filed under while its own header says it is in use.  That is the
whole of what this record knows, said by the allocator's own invariant rather
than by a probe, and it is the sentence a fix has to answer.

**Its neighbours are exactly right.**  Reading the block and the one the
boundary arithmetic names gives:

```text
at 672  size 0x40  next 0xa23a80  next_size 0x40  next_used true
```

`0xa23a40 + 0x40` is `0xa23a80` and that block's own header agrees, and the one
after it is in use too.  So the heap's physical structure around the bad entry is
sound and the damage is one list entry, not a boundary arithmetic that drifted.

**The answer: there are two allocators, and the checker inspects the one nothing
uses.**  `kernel/src/lib.rs` declares the `#[global_allocator]` as its own
`KernelGlobalAllocator`, `GLOBAL_ALLOCATOR`, and `libs/allocator`'s wrapper keeps
a second one, `HEAP_MODEL`, which `HeapAllocator` and `verify_kernel_heap` go
through.  Both lay their free lists over the same `KERNEL_HEAP` array, and only
the first is ever asked for memory:

```text
model state 0x4a25a48   global state 0xa24008
model remaining 67108864
model remaining after mount 67108864
```

The second number is the whole answer.  `HEAP_MODEL` never allocates anything, so
its `free_lists` still describe the heap as one free 64 MiB block.  The global
allocator, which every `Vec` and `Box` in the kernel goes through, has been
carving that same memory for the whole boot.  So `verify_kernel_heap` walks a
bookkeeping record that stopped being true at the first allocation, and reports a
free list naming a block marked in use because the block really is in use, by the
other allocator.

Nothing was ever corrupt.  Every symptom in this record, from the ECDSA index to
the release build's silence, is what a stale second view of one heap does when
something finally reads it.

That also explains the two properties that made this so hard to chase.  It is
layout sensitive because whether the stale view's first block has been handed out
yet depends on the allocation sequence, and every diagnostic that allocated moved
that sequence.  And `heap_audit` never reported anything because it audits the
global allocator, which is the one that is right.

**The repair: one heap, reached through handles.**  The free lists were a field
of `KernelGlobalAllocator`, so two objects of that type held two views of one
arena.  They are a `static` in `libs/allocator` now, and the type is zero-sized,
so a handle is a way to reach the lists rather than a place to keep them and the
divergence is not something a caller can write down.

Two tests hold the property.  `a_second_handle_sees_the_first_handle_s_allocation`
allocates through one handle and asserts the other one's byte count moved, then
runs the check through the second; with the state put back in a field it fails
with `67108864` free before and after, which is the boot's own number.  And the
boot walks the heap after the mount and prints the verdict the walk reached:

```text
protofire: heap checked after mount, carved 0x51040 byte(s), and the free lists agree
```

The line states the **verdict** and not the byte count, and the first draft of it
got that wrong.  The count moves with the allocation sequence: it read `0x3faefd0`
as free bytes until a comment-only change moved one allocation and it read
`0x3faefc0`, which made the gate report a documentation edit as a defect.  What
does not move is whether the arena was touched at all.  A stale second view still
describes the whole range as free, so the boot compares what the walk reads
against the arena's own size, and an untouched arena prints

```text
protofire: heap check after mount saw an UNTOUCHED heap, so it is reading a second view
```

and panics.  The gate requires the `carved ` prefix, which that sentence does not
begin with, so the regression cannot satisfy the requirement with its own
failure.  Putting the state back in a field was re-run to confirm it: the boot
prints the `UNTOUCHED` line, and the gate fails.

The aarch64 fault that started this search is gone with it: the chain check
after the network exercise reports `verified yes` on four consecutive boots, and
the earlier entries' `0x5` and `0x15` data aborts do not recur.

**The `0x5` family was a second defect, and the allocator repair did not fix
it.**  Those aborts came back, and the claim that they were one damage seen from
four places was wrong for this branch of them.  What found it was reading the
number rather than the story: `0x5` is an exception vector index, not a heap
address.  The aarch64 vector table sets the entry's index in `x16` before
branching to the shared path, and the first version of that table saved `x16`
*after* overwriting it.  An exception is not a call, so the interrupted code is
under no obligation to have finished with a scratch register, and `x25519` keeps
a pointer live in `x16` across a loop the compiler generates inside
`fe25519_mul`.  A timer tick landing in that window replaced the pointer with
`5`, and the next load read address `5`:

```text
protofire: unhandled exception 4 on cpu 0 (ec 37, data abort) at 0x401518d0, address 0x5
```

Three measurements identified it, and each is worth keeping because each ruled
out a competing answer.  Masking interrupts around the arithmetic made the
failure vanish, six boots of six, which put the trap on the writing side.  With
the mask removed, two calls to the same pure function answered differently in
one boot while `sha256` of the same input stayed stable, so the input was intact
and the arithmetic was not.  And `0x15`, `0x1d`, `0x25` and `0x2d` are `0x5`
plus the offsets of a five-element `u64` array, which is a register holding a
vector number being used as a pointer.

The repair is in `arch/aarch64/src/entry.S`: a `vector_entry` macro allocates
the frame and stores the interrupted `x16` **before** it loads the index, and the
shared path no longer subtracts the stack a second time.  Measured after: ten of
ten aarch64 boots pass the TLS probe with eight cores busy on the host, against
three of eight before the change.  Putting the missing store back fails seven of
eight boots under the same load, which is what makes the fix attributable rather
than coincidental.  riscv64's `trap_entry` had already recorded and repaired this
same defect for `t0` and `t1`, which is where the shape of the fix came from.

**The trigger moved twice, and the earlier entries' answers were younger
symptoms.**  The first entry said `libs/crypto`; the second said `ping_gateway`.
Both were true statements about what failed first, and neither was the cause of
the allocator's problem.  What made the difference was walking the allocator's
invariant instead of the call that crashed: the ECDSA index that reached eight
and the release build's silent stop are one damage seen from two places.  The
`0x5` aborts were not that damage, and the paragraph above is where they went.

**Widening `prod` changes the symptom, which is what a corrupted stack looks
like.**  Giving the product's array a sixteen-limb backing store and copying the
first eight out does not fix the arithmetic, but it does change what the fault
looks like: the panic and the data abort both go away, and the chain answers
`verified no`.  That is not evidence about `mul_256_by_256`; it is evidence that
the failure depends on the frame's layout, which is what a stack whose
neighbour has already been overwritten does when a local moves.  Reading it as
an overrun in the multiply is what the earlier entry did, and it is the reading
this entry replaces.

**The release build fails worse than the debug one.**  In the release profile the
boot does not print the panic at all: the last line is the multicast exchange and
the boot stops there.  Debug has the bounds check that names the index; release
has undefined behaviour, and a boot that stops without a word is what it looks
like.  `check --machine aarch64 --profile release` fails with the serial log
ending at that line.

**What is left is the allocator, and that is a different subsystem's change.**
The next step is not a debugger on ECDSA: it is a test that allocates a block,
writes its payload, and then walks the free lists, which is where the missing
unlink shows up without a certificate anywhere in the picture.  The repair
belongs to `libs/allocator` and to whoever writes that test, and this entry's
job is to say that the crash was never in the cipher.

Two things about the search are worth keeping.  The failure moves with the
binary: it is a bounds panic at `ecdsa.rs:492:28` in one build and a silent stop
in another, and that variability is the corruption showing through, not two
defects.  And `verify_kernel_heap` is the instrument that found it: it is what
turned "a cipher crashes after the network" into "the heap is already broken
before the network starts".  It costs a walk of every free list, it exists only
under `debug_assertions`, and it is worth calling from any boot path that has
just done something the allocator has not been asked to do before.

The `0x5`, `0x15`, `0x1d`, `0x25` and `0x2d` aborts this passage used to list
here are **not** that corruption, and the correction is the paragraph further up:
they are an exception vector index read as a pointer, and they have their own
repair in `arch/aarch64/src/entry.S`.  A record that had folded them into the
allocator's defect is why it took a second hunt to find them: the story fit, and
the number did not.

**This is why `net::x509` has no boot probe.**  One would make every aarch64
boot fail on a defect that is not this subsystem's, and the failure would be
attributed to X.509 by whoever read the line.  Its 13 host tests are the whole
of the evidence it has, and the paragraph above the chain check says so where
the module's status is recorded.

What is not here: **revocation** (OCSP and CRLs are a network protocol and a
distribution decision) and **validity windows** (the check needs a clock, and a
verifier that guessed one would check a certificate against a time nobody
chose).

[RFC 5280]: https://www.rfc-editor.org/rfc/rfc5280

**The timeout is measured now, not assumed.**  `RTO_INITIAL_MICROS` was the
timeout for every stream on every path, and one second is right for no path: a
machine on a fast wire retransmits a segment that was merely in flight, and one
on a slow path gives up on a segment still coming.  [RFC 6298]'s estimator is
here: the first acknowledgement that measures a round trip **is** the estimate,
each later one moves it an eighth of the way and the variance a quarter, and the
timeout is `SRTT + 4 * RTTVAR`, floored at a millisecond and capped at sixty.

Two rules make it a measurement rather than a number that moves.  A segment that
was retransmitted contributes **no sample** (Karn's rule): its acknowledgement
cannot say which copy it means, so the round trip it appears to measure may be a
measurement of the timeout.  And a measurement replaces the backoff, because a
path that just answered has said how long it takes.

```
protofire: round trip 7312 then 10910 microseconds
protofire: the estimate moved with the measurement
```

Two lines because the numbers are the machine's clock and change every boot:
the gate can require a prefix and not a suffix, so the verdict is its own line
and the numbers are read by a person.  The mutation is the estimate's: make it
never move and the second line disappears.

[RFC 6298]: https://www.rfc-editor.org/rfc/rfc6298

**The close has its own states now, and three of them it did not have.**  The
state machine had seven, and a close used two: this side's finish was `FinWait`
and the peer's acknowledgement of it went straight to `Closed`.  That is one
state for two jobs, and it lost two facts.  A finish the peer has acknowledged
is not the same as one it has not, because the first is never retransmitted and
the second is.  And `Closed` meant the table forgot the four-tuple at once, so a
peer's retransmitted finish, arriving after the close, found no connection, and
this stack answers a segment for a port nothing owns with a reset, which is a
close the peer did not ask for.

`FinWait2` (done sending, listening for the peer's finish), `Closing` (both
finishes sent and crossed, one acknowledgement still owed) and `TimeWait` (the
close is over and the four-tuple is held) are the states [RFC 793] names for
those cases.  `TimeWait` holds for `2 * MSL`, sixty seconds, and a finish
retransmitted inside it is answered with the same acknowledgement rather than
reset.

```
protofire: tcp closed, both ends held in time wait
```

The mutation is the probe's own: asserting `Closed` prints `both ends
MISMATCH`, and so does a `prune` that drops `TimeWait` the moment it starts.

[RFC 793]: https://www.rfc-editor.org/rfc/rfc793

**The frame path had a defect the loopback could not show.**  Every TCP
exchange this tree runs is a loopback, and a loopback hands a connection the
payload it built: no frame, no header, no data offset.  A frame from a card is
the other path, and both demux functions handed `receive` the **whole packet**,
so a stream fed by a real card carried its peer's twenty-byte TCP header as the
first twenty bytes of data.  QEMU's user-mode network is a real peer, so this
would have been the first thing a non-loopback exchange saw.

The fix is one slice, and the segment says where: `Segment::payload_at` is the
data offset times four, and `payload_len` is the packet less that offset rather
than less a constant `HEADER_LEN`.  The IPv6 parser already did this; the IPv4
one did not, which is the sort of difference a second reader does not see until
a segment carries an option.

```
protofire: frame data 8 byte(s) sent, 8 held, the headers stayed out of the stream
```

The probe builds two frames the way the card would carry them, one with the MSS
option and one without, and sends both through `demux`: a reader that used a
constant header length would take the first segment's option as data and be
right about the second.  Handing `receive` the whole packet prints
`8 byte(s) sent, 52 held, MISMATCH`, which is forty extra bytes: two twenty-byte
headers and one twenty-four.

**A SYN states its MSS, and the option is read.**  The header was always five
words, so this stack never told a peer what it can receive, and never learned
what a peer can: a sender assumed `MSS_DEFAULT` and a peer using RFC 1122's
536-byte default would have discovered the difference as loss.  A SYN now
carries the option, `parse` walks the option list (walked, not searched: a value
byte of an earlier option may be the MSS kind's own number), and
`Connection::note_send_move` applies the peer's number through the same
`limit_segment` a path report uses, so it only ever shrinks.

`TCP_NODELAY` was in the options table and read by nothing, which is the exact
defect that table's own module documents.  It now decides Nagle's rule: a small
write with anything in flight is held unless the option is set.  Three tests
hold the three halves apart, and removing any one of them fails exactly one:
the rule, the option, and the "a full segment is not small" exception.

**The other window, the peer's, is a bound on sending.**  The `window` field was
in every parsed segment and read by nothing: a sender compared the congestion
window and the queue's size, so a peer that advertised less than either was sent
past what it said it would take.  The bound is now the smallest of the three, and
it is kept on the connection as [RFC 793]'s `SND.WND`, read from every segment
whose acknowledgement is in the range that section calls acceptable.

Writing that bound found a second defect, in the send loop rather than in the
window: the loop tested `carried < budget` and then appended a whole MSS, so a
3012-byte budget sent 4380, one segment past the window.  No test had seen it,
because the congestion window is ten whole segments and was the only bound that
was ever smaller; the peer's window is an arbitrary number and made it reachable
on the first write.  A segment is now clamped to what the budget has left.

```
protofire: peer window 8192 -> 0 -> 9, the peer's window bounded the write
```

The probe states a window on the peer's behalf, because both ends of every other
exchange advertise `WINDOW` and nothing in a boot makes a peer say a small
number: a bare acknowledgement carrying zero, a write that carries nothing, and
the same write carrying nine bytes once the peer reopens.  Removing the bound
prints `8192 -> 14600 -> 0, MISMATCH`.

[RFC 793]: https://www.rfc-editor.org/rfc/rfc793

**Three local-domain numbers: `BindLocal` (97), `ConnectLocal` (98),
`AcceptLocal` (99).**  A name two processes meet at, a connection made when one
connects and taken when the other accepts, and bytes in both directions.  The
name is **bytes** and not a filesystem path: nothing resolves it through a
namespace and a filesystem may hold a file of the same name, which is what makes
this a socket rather than a file a program would have to create and clean up.

The connection is **two pipes**, not one.  One pipe per local socket, the client
keeping its write end and the server its read end, is a client that cannot read
what its server answered, which is half of what a socket is.  Two pipes cost one
more buffer per connection and make the connection a connection.
The mutation is the probe's: wire both halves to one pipe and the line reads
`5 byte(s) forward, 0 back, MISMATCH`.

A pipe's counts are its hands, so both ends of both pipes exist at **connect**
and not at accept.  A pipe with no reader handle answers a write with zero, which
is the rule that stops bytes going nowhere; a server's reader made only when it
accepted would have dropped everything a client wrote in between, and the first
version of this did exactly that.

```
protofire: local socket 5 byte(s) forward, 6 back, both ways through one name
protofire: process 1 bound the local name, descriptor 4
protofire: a program waits to accept a local connection
protofire: a local connect woke 1 blocked task(s)
protofire: process 9 connected to the local name, descriptor 12
protofire: process 1 accepted a local connection as descriptor 13
protofire: a program blocks on a local socket
protofire: a local write woke 1 blocked task(s)
```

The last four lines are two ring-3 processes and not the kernel: `init` binds a
name, forks, and the child connects and asks while this process accepts and
answers.  The child's exit status is `114`, the `r` of `reply`, which only a
connection that carried bytes back could have put in its register.  The park and
its wake are printed and are **not** gate lines: whether a read parks or finds
its bytes already there is the scheduler's choice, and requiring that line made
the gate fail on a boot where the child's write landed first, with identical exit
statuses and nothing broken.

Two defects were found by writing this, and both by the exit statuses rather than
by a host test.  A connect that queued a connection and woke nobody left the
server parked for ever, so `ConnectLocal` now wakes.  And the local `Read` branch
was a copy of the pipe's, which reads `a1` and `a2`, while `sys_read` packs a
stream's slots: `a1` the offset, `a2` the buffer, `a3` its length.  Every ring-3
read of a local end was therefore refused for a range whose "buffer" was the
read-from-here sentinel `0xffff_ffff_ffff_ffff`, which is what the exit statuses
`243` and `245` were saying.

**Three more: `CreateRawSocket` (76), `SendRawPacket` (77), `RecvRawPacket`
(78).**  A socket keyed on an IP **protocol number** rather than a port, which
is what lets a program implement a protocol this stack does not have.  The
demux hands it the payload of every packet this machine accepts with that
number, after the stack's own handling has run: an ICMP error a stream acted on
is still a message a program watching ICMP may read, and a stack that deflected
a packet to a raw socket would change its own protocols' meaning when a program
opened one.

The send does **not** take a header.  A program names a protocol and a payload
and the stack composes the IP header, because a program that wrote its own would
also choose its own source address and its own length, and the fields the stack
answers for would become the program's.  A raw send over IPv6 is `Unsupported`
rather than an IPv4-shaped packet: this stack's IPv6 sender writes no extension
chain for its own transports either.

```
protofire: raw socket sent 10 byte(s) as protocol 253, and received 10 from this machine
protofire: process 1 made a raw socket for protocol 253 as descriptor 4
protofire: process 1 sent a raw packet of 3 byte(s)
protofire: process 1 received a raw packet, 3 byte(s)
```

Protocol 253 is [RFC 3692]'s experimental number, so nothing else on the machine
sends or receives it and the packet the receive finds is the one the send put
there.  The kernel's probe sends a frame this machine addresses to itself and
hands it to the **demux**, not to the queue: a loopback that delivered straight
to the socket would exercise the queue and nothing else, and the header is the
part a raw send must get right.

Writing this found two defects, and both made the receive park rather than fail.
The frame's header claimed twenty bytes more than it carried, because the length
passed to `ipv4::write_header` is the payload's and the probe passed the total,
so `parse` refused the packet for a length mismatch.  And `SendRawPacket` shared
the datagram branch, whose `a2` is the buffer's pointer where a raw send's is
the destination address's width: the call was served with the datagram handler
and the log printed the **pointer** as a byte count.  Both are why `init`'s raw
exchange is a gate line and not only the kernel's probe: the ring-3 path is the
one whose argument slots differ.

[RFC 3692]: https://www.rfc-editor.org/rfc/rfc3692

**The stream calls are served, and both halves park.**  `ConnectTcp` (38) and
`ListenTcp` (56) answer through the registry; `AcceptTcp` (57) is served by
the trap path, because it parks, and a stream's data rides the same `Read`
and `Write` a file and a pipe ride.  `init` proves the whole of it with the
same two processes the datagram exchange used: this process listens on port
9003 and accepts, the fork connects, writes nine bytes, and reads the echo
back, the child's own read parks until the echo arrives.  Measured on
x86_64:

```
protofire: process 1 listening on port 9003 as descriptor 4
protofire: a program waits to accept a stream
protofire: a stream event woke 1 blocked task(s)
protofire: process 8 connected to 10.0.2.15 port 9003 as stream 12
protofire: process 8 wrote 9 byte(s) to a stream
protofire: process 1 accepted a stream as descriptor 13
protofire: a program blocks on a stream
protofire: process 1 read 9 byte(s) from a stream
protofire: a stream event woke 1 blocked task(s)
protofire: process 1 wrote 9 byte(s) to a stream
protofire: process 8 read 9 byte(s) from a stream
```

Both parks ran, and each wake is the other process's call: the connect woke
the parked accept, and the echo's write woke the parked read.  The child's
exit status is the echo's first byte, `112`, which is `p`, a number only a
completed round trip could have carried, and the gate requires it as the
status line's own fact.  The accept and the listen are prefixes on every
machine, because the descriptor numbers are the table's to hand out; the
four lines that name lengths are exact.

A network stack above this is done as `docs/roadmap.md` Level 5 promised it:
`net` carries Ethernet, ARP with its cache, IPv4, ICMP, UDP and TCP, and the
seven numbers the level serves are reachable from ring 3.  What it did not
promise stands: the twenty-three protocol numbers beside them, routing
beyond one gateway, DNS beyond a hosts table, and a stream connect to
another machine, each its own level's decision.

**Where the connection table lives.**  The streams a machine holds, the id
per end, the port a listener reserves, the queue a completed handshake waits
in, and the counters that hand out ids and sequence numbers, are
`net::tcp_table::Table`, not `kernel/src/net/mod.rs`.  All of it is protocol
state: the four fields a segment is keyed on are the wire's, and nothing in
the table needs a card, a scheduler or a lock.  What stayed in the kernel is
the part that does: the one lock, whether an address is this machine, which
hardware address a frame goes to, and when a parked task wakes.

The split is what made the table testable off a machine.  Seven host tests
now run the lookups, the id and sequence counters, the listener's pending
queue, the prune, and the rule that only a SYN with no ACK opens a
connection, none of which a boot could isolate.  One of them found a defect
on its first run: `accept_syn` built the SYN with ACK and **dropped** it, so
a caller had no way to answer a client whose handshake it had just accepted.
The function answers the reply now, which is the same shape every other move
in that crate has, compute a value, let the caller decide its wire.

Two more pieces followed it, by the same test: does it need a card, a
scheduler or a lock?

| moved | to | why it was not the kernel's |
|---|---|---|
| a datagram socket's queue | `net::udp_socket::Queue` | the ordering, the `QUEUE_LIMIT`, and the rule that a too-small buffer is refused with the datagram **kept** are the wire's; only the `Arc`, the `Weak` port entry and the wake stayed |
| the echo reply, the advertisement, the echo request and the solicitation | `net::reply` | they are three headers stacked, and composing them in the kernel meant the kernel knew where an ICMPv6 header begins inside a frame |

The second is not tidiness.  A neighbour advertisement's checksum covers a
pseudo-header built from the addresses the answer is sent from and to, and
the first IPv6 round had already produced one wrong checksum, eight bytes of
an option the message did not contain, counted into the length.  Four host
tests now compose each frame and **verify it against the ends it names**, and
one asserts the solicitation's length difference is exactly the option's
eight bytes, which is the defect that round found.  A boot could only ever
learn that by failing.

`kernel/src/net/mod.rs` is 196 lines smaller across the three moves, and every
line that left is arithmetic a host can now run.

**The transports carry over IPv6.**  Until this change the IPv6 side answered
a neighbour and an echo and stopped: a datagram or a segment could be parsed
and never routed, because a socket and a connection were keyed on four bytes.
The state is now keyed on `net::address::Address`, which carries its family
with its bytes, and the demux routes `NEXT_UDP` and `NEXT_TCP` as well as
`NEXT_ICMPV6`.

Two lines say so, and both are asserted on all four machines:

```
protofire: ipv6 udp received 10 byte(s) from this machine
protofire: ipv6 tcp echoed 2 byte(s) of 2, round trip
```

Each is a real round trip through the receive path, not a claim about code: a
datagram written by `send_datagram` with an IPv6 address, framed for the
card's ethertype, parsed back by `demux_ipv6`, routed to the socket the
address names, and read off it, and a stream that opens, carries two bytes,
echoes them and closes, all over IPv6.  The sender the datagram answers with
is checked to be this machine, so a demux that routed by the wrong address
would print the other line and fail.

**The machine negotiates its own address.**  Until this change the protocol
address, the gateway and the name server were three constants in
`device.rs`, named because QEMU's user-mode network happens to use them.  A
machine that is not QEMU's therefore could not join a network at all.

`net::dhcp` is the four-message exchange of RFC 2131, and the boot runs it
before anything else touches the card:

```
protofire: dhcp leased 10.0.2.15 from 10.0.2.2, router 10.0.2.2
```

The address on that line is what slirp granted, not what this tree guessed: the
line is the same three numbers only because slirp's defaults happen to match
the constants that used to be here, and a different server would print
different ones.  A network with no server prints its own line and keeps the
built-in address, which is why this is a probe the boot reports rather than a
step it depends on.

The exchange found one ordering defect while it was being wired: the first
version ran before `post_receive_buffer`, so the DISCOVER went out and no
reply could arrive.  The line said "found no server", which is exactly what a
correct stack on a serverless network says, which is why the boot's own line is
the evidence rather than the absence of an error.

**Names resolve through the server a lease named.**  `net::dns` is the query
this stack builds and the answer it reads back, including the compression
pointers a response uses to spell a name once.  The boot asks a real server:

```
protofire: dns resolved example.com to 104.20.23.154
```

That address came from QEMU's resolver, which forwards to the host's, so the
line is evidence of a name resolved by a machine that is not this one.  It is
deliberately not a gate line: a CI machine may have no network, and a gate that
fails for a reason the tree cannot fix is a gate nobody can rely on.

**A router's prefix configures a global IPv6 address.**  `handle_icmpv6` had no
branch for a router advertisement at all, so the SLAAC code in `net/src/internet/ndp.rs`
had no caller and no machine could reach it.  It has a branch now, and the boot
proves it by putting an advertisement through the same receive path a real one
arrives at:

```
protofire: slaac configured 2001:0db8:0000:0000:5054:00ff:fe12:3456 from its router's prefix
```

The address is the router's prefix with this interface's own modified EUI-64,
which the boot checks against the MAC it knows.  The gate requires the
`from its router's prefix` tail on that line and refuses both
`slaac configured nothing` and `which is not the identifier this mac makes`,
so a stack that built the address from anything else fails here rather than
passing on the shared prefix.  Three refusals live in
`net::ndp::configure_from` rather than at the caller, each RFC 4862's: a prefix
whose autonomous flag is clear, one that is not a /64, and one with no valid
lifetime.

**A fragmented datagram is put back together.**  Both families' receive paths
used to read a piece as the whole or drop it: IPv4 had no reassembly, and IPv6
refused the fragment header outright.  `net::reassembly::Cache` holds the
pieces now, bounded in every direction a sender controls, and asserted on
every machine:

```
protofire: fragments reassembled 20 byte(s), intact
```

The boot's own exchange splits one UDP datagram at an eight-byte-aligned
offset, sends both pieces through the demux the wire uses, and reads the
payload back out of the socket.  The line names the payload's length and that
it is intact, which only a correct reassembly produces.

Two bounds are worth naming because a peer chooses them.  A payload past
sixty-five thousand five hundred and fifteen less a header is refused before
anything is held, and a piece that covers bytes another piece already covered
**and disagrees with them** takes the whole datagram with it, [RFC 5722]'s
rule, and the reason the cache keeps the bytes rather than a bitmap of what
arrived: coverage alone cannot tell a retransmission from an attack, and the
first version of this code could not either until a test failed.

[RFC 5722]: https://www.rfc-editor.org/rfc/rfc5722

**A closed port is now told, not silent.**  `deliver_udp` answers
`Delivery::Unbound` when no socket owns the port, a fact it could not report
before, because "nobody was waiting" and "nobody owns it" were the same
`Ok(0)`.  The demux turns that into [RFC 792]'s port-unreachable report: the
sender's own header and the first eight payload bytes quoted back, so the
sender can match the report to its socket.  Nothing is sent about a datagram
addressed to a group or to the broadcast address, which is [RFC 1122]'s rule.

A boot cannot check the report's contents, a report only goes to a sender
that sent something, and this stack's own senders are the loopback, so the
assertion is a host test that builds the frame `answer_port_unreachable` would
send and reads the sender's source and destination ports back out of the
quote, at the offsets the sender's own header layout puts them.

[RFC 792]: https://www.rfc-editor.org/rfc/rfc792
[RFC 1122]: https://www.rfc-editor.org/rfc/rfc1122

**Crossing the syscall boundary cost no numbers.**  `SendToUdp` (59),
`ConnectTcp` (38) and `RecvFromUdp` (60) all sit below the frozen boundary, and
all three had a reserved word that must be zero.  That word is now a flags
word, and `NETWORK_FLAG_IPV6` is the only bit: with it set, the address slot
is a pointer to sixteen bytes instead of a packed word, and the sender record
is the wider one.  A caller passing zero behaves exactly as it did before,
which is what `docs/fmts/syscall-abi.md` §3.2 permits in the frozen range
"additive *optional* behaviour is the only permitted change", and the section
there now states the flag's meaning per call.

A second number per call was the alternative.  It would have spent
experimental-range numbers to say something the flags word had room for, and
left two spellings of one operation to keep in step.

**Services, built, and deliberately parked.**  A table from a name to a
service, installed during boot and frozen before anything looks one up; a caller
asks for a name and drives what it gets through one trait, without knowing which
crate implements it.  The first
service in it is the clock, whose answer is the machine's own counter, so the
boot shows the shape working end to end rather than only in host tests.  The
second is the boot's own block device, over the same object the volume mounts
on, which RFC 0006 put behind the trait:

```
protofire: services installed = 2, frozen
protofire: clock service answered 0x212ae78a through the table
```

The reading is hardware and not a constant: three boots answered `0x2167a7ec`,
`0x22a11df2` and `0x2134f3b4`.

Two defects were found building it, both in `async_io` and both by writing the
test first:

- **An interleaved submission lost its completion.**  `submit` counted only the
  completions already in the queue, not the ones pending requests would produce,
  so submitting after a poll could spend a slot twice; the transfer ran, the
  device did the work, and `poll` dropped the completion with `let _ =`.  The
  check is `completions + pending` now, and the two pushes that follow assert
  their result instead of discarding it.
- **The trait could not hand a completion back.**  `poll` answered `bool` and
  each service kept its queue in a private field, so a `&mut dyn Service` could
  be driven and never read.  `Service::take_completion` is the fourth method,
  and the test for it is written over the trait object rather than a concrete
  type, a generic bound would have passed without the trait being usable.

Two halves of one crate and one ring-3 program answer to the word "service",
and they are not the same thing:

- **`kernel/src/service/table.rs`** is the table: `install`, `lookup`, `freeze`,
  and a value type so a test can build its own.  It knows how to hold a service
  and nothing about which services exist.  It was a crate of its own (layer 7)
  until its only consumer turned out to be the kernel module beside it, which
  is why it is a module now.
- **`kernel/src/service/` around it** is what this boot installs: `install_all`
  names the clock, `clock.rs` implements it.  A kernel with a second service
  changes this directory and not the table.
- **`apps/service_manager`** is a ring-3 program, and it is where "everything is
  a service" is meant to end up: it supervises processes with lifecycle policies.
  Its own header still says it is a shell because supervising needs a restart
  policy, the spawn, wait and signal calls it was waiting on have since landed,
  so what is missing now is the policy and not the mechanism.

The first two split for a reason worth keeping: the table is a mechanism, the
list is this boot's content, the same division as `fs`'s `MountTable` and
`kernel`'s `volume` module, one the merge made a division inside the crate
rather than between crates.

What a service is, as of the block device: a translation over the device the
volume mounts on, holding the same `Arc` the filesystem reads through.  The
*pending* half is exercised from ring 3: `ServiceSubmitBytes` hands a transfer
to the wrapper, the bounded polls run first, and past them the task parks on
the service's own key until a tick's poll produces the completion.  The boot's
own park line names the path when the device defers.

**The layer is no longer parked.**  This section said, until RFC 0005, that
nothing here was scheduled and that no further work on it should start without
deciding it was time.  The decision was made, and the four documents that made
it are [RFC 0005](rfcs/0005-let-a-program-give-a-handle-to-another-process.md)
(a handle opens by name, submits, and moves between processes),
[RFC 0006](rfcs/0006-put-a-device-behind-the-service-trait.md) (the boot's
block device behind the trait, with a byte submit that parks), and
[RFC 0008](rfcs/0008-narrow-a-handle-before-it-is-given-away.md) (a rights
mask the donor narrows at the move).  Every item the old list named as parked
is now false:

- **A driver implements `Service`**: `kernel/src/service/block.rs` wraps the
  same `Arc<dyn QueuedBlockDevice>` the volume mounts on, and `VirtioBlock`
  itself still answers `QueuedBlockDevice` under it.
- **Syscalls reach the table**: `ServiceOpen` (198), `ServiceSubmit` (199),
  `SendHandle` (200), `ReceiveHandle` (201) and `ServiceSubmitBytes` (202).
  `ServiceDeclare` and `ServiceStartAll` stay refused, and the reason is
  recorded in RFC 0005: the table's freeze is the decision, and a supervisor's
  runbook is user space's.
- **`apps/service_manager` is not a shell**: it starts the declared service,
  answers its announcement, waits for the exit, restarts it once under a
  bounded policy, and gives up on the record.

The four items below were the prerequisites for the user half, and the table
that follows is their scorecard rather than the list.

### What the user-space half needed, and what it got

"Everything is a service" is a direction, and the user side is the larger half
of it.  When this section was written it listed four prerequisites, in the order
they blocked each other.  Three have landed; this is the honest scorecard rather
than the list.

| prerequisite | state | evidence |
|---|---|---|
| the memory layer | **done**, `Mmap`, `Munmap`, `Brk`, `ReclaimPages` served | the `program memory call` lines below |
| a process a program can start | **done**, `SpawnProcess` plus the six signal calls | `process 1 spawned /bin/shell as pid 5` |
| a way to reach the table from ring 3 | **done**, every declared number has a branch; the census command in `docs/roadmap.md` answers how many serve | `syscall table installed, <n> number(s) served` |
| **a handle that can be given away** | **done**, `SendHandle` and `ReceiveHandle` over a per-process mailbox, narrowed by a rights mask at the move | `protofire: a handle moved to process N with rights 1` |

The last one was the one that mattered, and it is the one RFC 0005 served: a
service handle is a `Descriptor` variant carrying the rights it was granted,
and passing one between processes is what makes the service table a thing
programs use rather than a thing the boot fills.

**Memory.**  A program can ask for memory and get it.  `Mmap`, `Munmap`, `Brk`
and `ReclaimPages` are served from ring 3, four numbers that had none, and the
boot shows a program using two of them:

```
protofire: program memory call 67 answered 0x807ffff000
protofire: program memory call 92 answered 0x8040005000
```

`67` is `Mmap` and `92` is `Brk`.  The mapping's base is the last page of init's
own window, reservations count **down** from the top, because the image starts
at the window's base, its stack is one page above the image, and `Brk` grows up
from the stack; growing mappings down from the top keeps the two ends apart.  The
break is one page past that stack.  Both are addresses the kernel computed from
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
and none after.  The observation is mapped image bytes plus a defect already
fixed, not an unguarded gap.  No layout change, guard page or RFC follows from
it.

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
protofire: process 1 read /tmp/notes entry 0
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
label may read and write unlabelled files **and** the scratch zone, because
`/tmp` is not unlabelled, the layout resolves it to `MAC_TYPE_TMP`, and the
scratch zone is the one the boot mounts for its programs.  The rule's
permission field is a set, which is what makes read and write one rule per
object; two `add_rule` calls with `replace` on would have displaced each
other, and the first attempt did exactly that, the boot's own allow probe
printed `MISPOLICED`, which is what caught it.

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
last eight lines it ran in `apps/shell/src/history.rs`, oldest first, a full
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

Its syntax lives in `apps/shell/src/line.rs`, beside the layout table and for the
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
`help`, and requires `shell: no such command: a` and `help           this list`,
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
the raw log are kept in `.workbuddy/measurement/issue-008/` for this session;
the lines above are the same bytes, so the argument does not depend on a file
outside the tree.

## The load boot's four cases

RFCs 0031 and 0032 put a bounded native load in p3: one program forks and
waits, round-trips a file, walks a directory of files and churns mapped pages,
each with a begin line, one terminal line and its own monotonic budget. One
boot per image, four CPUs, `check-load --machine <m>`:

```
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

The budget is calibrated, not guessed. One instrumented x86_64 boot printed
each case's monotonic elapsed seconds: fork-wait 5, file-roundtrip 5,
path-walk 0, alloc-churn 12. The 30-second per-case budget leaves more than
twice the slowest observation. A case that reaches it is stalled, not merely
slow.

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

## The filesystems

Thirteen filesystem modules are in `fs/src/`; the exact list is the
`pub mod` lines in `fs/src/lib.rs`, which the crate-tests census counts.
A boot mounts several of them: the ISO 9660 disc at `/cdrom`, the Btrfs
volume it builds at `/btrfs`, PyroFS at `/` and `/data`, and tmpfs at `/tmp`.
Every mount a boot exercises appears as a required line below, so those
lines, not a count here, are the record of which filesystems a boot reaches.
The formats are proven by the host suites and by the foreign judges in
`scripts/check-<format>-image.sh`, one per format, each of which makes the
volume with the format's own tool and hands the result to that tool's
checker; the evidence is named here so a reader can re-run it rather than
take the word "ported".

**Three synthetic filesystems are mounted too, and they are not among the
ten.**  `/proc`, `/service` and `/dev` are views over the kernel's own state
rather than storage: every byte is computed at the moment it is read, and none
of them writes.  They live in `kernel/src/` and not in `fs/`, because each
reads something `fs` is a layer below -- the scheduler, the service table, the
block device registry -- and `fs` naming the kernel is the edge
`scripts/layering.txt` refuses by name.

- **`kernel/src/procfs.rs`** serves `version`, `uptime`, `mounts` and
  `processes`.  Verified by `protofire: /proc/version reads back from the
  kernel`, a line the boot compares against the bytes derived from the
  manifest's version -- `abi::system::VERSION` -- rather than against the
  constant the filesystem served.
- **`kernel/src/servicefs.rs`** lists the installed services and answers
  `installed` or `frozen` for each.  The table is frozen before any program
  runs, so a ring-3 read always sees `frozen`; `installed` is the state a read
  before the freeze would see, and no program runs then.  The boot prints
  `protofire: /service lists 2 service(s), installed and frozen`; the gate
  matches the `protofire: /service lists ` prefix and a nonzero count, not
  the exact number or the state words.
- **`kernel/src/devfs.rs`** lists the block devices the boot recorded, with
  each one's size, block size, block count and mode, and one directory that is
  not a device.  Verified by `protofire: /dev lists 5 device(s)` on x86_64 and
  `2 device(s)` on the other two: the machine's own disks plus `/dev/media`,
  which the boot mounts a scratch volume at so that a removable volume has a
  real parent to be numbered under.

The two counts are `nonzero_lines` in the gate rather than required-line
prefixes, and that is a measured decision: a prefix match accepts
`lists 0 device(s)`, and emptying `/dev`'s listing left the gate green until
the counts were moved.  What the views prove is that the mount resolves to a
filesystem that answers, not that a line was printed.

The evidence is per node, not per filesystem.  `/proc/version`, `/proc/uptime`
and `/proc/processes` are read by the kernel's own lines, and `/proc/mounts` by
`/bin/init` through `open` and `read`; `/service/clock/state` and a `/dev`
device's `mode` are read the same way.  Each line checks the bytes against a
fact from outside the view that served them: the build's version, a positive
tick count, the scheduler's task count, the frozen service table or one of the
two mode literals.  The whole-tree `/service` and `/dev` counts remain as
separate evidence that a listing answered.  A synthetic filesystem is mounted
by every boot; a node of one is verified only where a line says so.

**`/dev` is the read-only half of the old tree's devfs.**  It answers a
device's facts and nothing else: opening `/dev/console` and writing to it needs
a device vnode with a dispatch table, and this tree has no such mechanism --
a `VNode` here is bytes in an address space.  That half is absent rather than
unfinished, and it is named here so a reader comparing the two trees sees
which half is present.

**A volume whose format is not known in advance can be opened now.**  Until
this landed, every open in the tree named its driver: `fs::pyrofs::PyroFs::open`
and `fs::iso9660::Iso9660Volume::open`, called with a type the boot had chosen
because it built the volume or found the disc.  A device that arrives after the
boot has no such answer, and the ten drivers disagree about how to be opened:
six take an `Arc<dyn QueuedBlockDevice>`, three take an `Arc<dyn BlockDevice>`,
Btrfs takes a `Vec`, and four answer `Arc<Self>` where five answer `Self`.

`fs::volume::open(format, device)` is that one way, and it is the only place
the nine signatures are named.  The match is exhaustive over `identify::Format`,
so a format the identifier learns to recognise is a compile error here until it
is given an open: a table of `Format -> fn` would quietly answer `None` for the
new one, which is a format the tree claims to read and does not.  The queued
device is what the three plain-device drivers get by upcasting, because
`QueuedBlockDevice` refines `BlockDevice` and the coercion needs no conversion.
A device that cannot queue is wrapped by `block::SynchronousDevice`, whose
`queue_depth` of one is what a BOT transfer already is.

Measured by `volume::tests::a_built_volume_is_identified_opened_and_listed`,
which formats a PyroFS, an ext4 and a Btrfs volume, identifies each from its
own bytes, opens it through the one call and lists its root.  Replacing the
ext4 arm with the FAT32 driver fails it with `Ext4 opens: unsupported`.
`identify::tests::a_device_smaller_than_the_largest_signature_is_still_read`
is the test that found the wrapper's over-read; it is the other half of the
same change.

[RFC 0020](rfcs/0020-mount-a-volume-the-machine-found-after-it-booted.md)
decides what mounts such a volume and where.

**All ten formats write, in four different scopes, and the FUSE client is
the protocol.**  `ext4`, `f2fs`, `fat32`, `exfat`, `iso9660` and `ntfs`
implement `FileSystem` and answer creates, removals and writes; `erofs` writes
a whole flat volume per
[RFC 0009](rfcs/0009-let-erofs-write-on-the-volumes-it-can-read.md);
`squashfs` writes one uncompressed block in place per
[RFC 0010](rfcs/0010-let-squashfs-write-in-place-on-one-block-files.md);
`xfs` writes into existing extents per
[RFC 0011](rfcs/0011-let-xfs-write-into-the-extents-a-file-already-has.md);
`btrfs` writes one uncompressed extent and keeps its data checksums current
per [RFC 0012](rfcs/0012-let-btrfs-write-into-an-uncompressed-extent.md) and
[RFC 0015](rfcs/0015-let-a-btrfs-write-answer-through-write.md); `fuse` sends
each mutation to the program on the other side.

The four are not equal and the documents say so.  `btrfs` was the narrowest for
a reason no other format has: it checksums every data block in a
`KEY_EXTENT_CSUM` item in a tree this driver used not to parse -- it verified
B-tree **nodes** and never file data -- so a write through `write_unverified`
read back here and failed a scrub there.  That tree is built now, and `write`
serves the write; `write_unverified` remains as the narrow call that leaves the
checksum stale, named for that cost.

**Btrfs is the one format whose reader had never met a volume the format
made, and it could not open one.**  Every other test in this tree mounts a
fixture the driver's own test file builds; for Btrfs those fixtures wrote the
on-disk layout the parser read, so a field read at the wrong offset agreed
with a field written at the wrong offset.  Measured against
`include/uapi/linux/btrfs_tree.h` and a volume `mkfs.btrfs` made, the parser
read `btrfs_super_block` and `btrfs_header` at offsets that omitted `flags`,
and `btrfs_inode_item` at offsets that omitted `block_group`: `node_size`
came back 0, `root_dir_objectid` read as the volume's byte count, `mode` as a
value that is never a file's, and opening a real volume failed with
`InvalidArgument`.  The same measurement settled four facts no fixture had:
the node checksum covers the node from byte 32 on, an item's `data_offset`
counts from the end of the header, a real chunk map is not the identity, and a
small file is an **inline extent** in the leaf, which the reader answered zero
bytes for.  `scripts/check-btrfs-image.sh` is the judge now: it builds a
volume with `mkfs.btrfs -r`, stores one file inline and one as an extent, and
fails unless the driver lists both and reads both files' bytes.  It fails on
the parser as it was, which is what makes it a gate.

**The trees the allocator will need are read, and that is checked against a
real volume too.**  `BtrfsVolume::block_groups` parses `BLOCK_GROUP_ITEM` from
the extent tree and `BtrfsVolume::free_space` parses `FREE_SPACE_INFO` and
`FREE_SPACE_EXTENT` from the volume's free space tree.  Two facts came out of
measuring them, and neither is what a reader would guess:

- the volume sets `FREE_SPACE_TREE_VALID`, so the tree can be trusted rather
  than rebuilt from the extent tree; a volume that does not say so is refused
  with `Unsupported` rather than allocated from;
- `FREE_SPACE_INFO` and `FREE_SPACE_EXTENT` use their key's two fields for
  **different things**: the info item's objectid is the block group's start
  and its offset is the group's length, while the extent item's objectid is
  the free range's start and its offset is the range's length.  The same
  check that reads them asserts, per group, that `group length - sum(free
  lengths) == used`, with the length and `used` from the extent tree and the
  free lengths from the free space tree.  Three groups, three agreements, and
  swapping either item's two key fields fails it.

**Choosing a block is in the tree; claiming one is not.**
`choose_metadata_block` answers the bytenr a metadata block would go at,
without writing: it rounds a free range's start up to `nodesize`, takes the
first that still fits, and only looks in groups flagged metadata.  Against a
real volume the block it picks is checked to be inside a free range, aligned,
and **not named by any extent item** -- the free space tree and the extent
tree are written by different paths, so one of them is not enough.  Five host
tests state the rules a real volume cannot show, because its metadata groups
happen to hold aligned ranges: an unaligned range is served from the first
aligned offset, a range too short after rounding is skipped, a data group is
never chosen, no room is `NoSpace`, and the choice is the lowest that fits.

**Writing a node is in the tree, and it writes every DUP copy.**
`write_node` stamps a node's `bytenr`, its `generation` and its checksum, then
writes it to **every** physical place the chunk map gives for that logical
address.  The last part is the mechanism: the metadata chunk on a volume
`mkfs.btrfs` made is DUP with stripes 32 MiB apart, so a write that updated
one copy would leave the volume's own redundancy disagreeing with itself, and
a reader taking the other stripe would see the old block.  On a real volume
the check asserts that both copies carry the new generation, that both carry a
checksum `crc32c(node[32..])` agrees with, and that the trees already there
still read back through the same verification.  Writing one copy fails it, and
so does hashing the wrong byte range.

**The superblock is written to both its copies, and each names itself.**
`write_superblock` advances the generation, points `root` at the tree's new
root, and writes 64 KiB and 64 MiB, stamping each copy's own `bytenr` and
computing the checksum over byte 32 on.  Measured on a volume `mkfs.btrfs`
made, the two copies differ in exactly six bytes -- the 4-byte checksum and
the 8-byte `bytenr` -- so a mirror that copied the primary's address would
send a reader to the wrong place.  The check asserts, per copy, the magic, its
own address, the new generation, the new root, and a checksum
`crc32c(superblock[32..])` agrees with.  Writing only the primary fails it,
stamping both with the primary's address fails it, and hashing the wrong range
fails it.

**A leaf can be built and written, and the chain is proven end to end.**
`build_leaf` lays items out the way the format does: headers from byte 101
upwards, payloads packed from the node's end downwards so the first ends
exactly at `node_size`, and each item's data offset relative to byte 101.
`write_leaf` joins it to `write_node`, so a bytenr from
`choose_metadata_block` becomes a block on the device at every DUP copy.  On a
real volume the check runs the whole chain: choose an address, take the extent
tree's own items out of the leaf `mkfs.btrfs` wrote, build, write, read back
through the verifying reader, and compare every key and payload.

One thing the check does **not** compare, and says why: the bytes between the
item area and the data area.  A real leaf keeps stale item headers there from
items it used to hold, which `mkfs.btrfs` does not clear; a builder producing
zeroes there is correct and cannot match byte for byte.

**A claim's three edits are in the tree, computed and checked.**  Claiming
one metadata block is three edits the format makes one transaction:
`apply_claim_to_free_space` shrinks the range the block came from (and drops
it when it was exactly one block, because a zero-length free range is not a
range), `apply_claim_to_extent_tree` adds a `METADATA_ITEM` with one
`TREE_BLOCK_REF` naming its owner, and `apply_claim_to_block_group` grows the
group's `used`.  `claim_metadata_block` runs all three on a real volume's
items and answers them as a plan; it touches no device.

The arithmetic is asserted as equalities, not approximately: the free range
loses exactly one block, the extent tree gains exactly one item in key order
with flags `EXTENT_FLAG_TREE_BLOCK`, and `used` grows by exactly that block.
Five host tests state it on constructed items and one more checks it on
`mkfs.btrfs`'s own; three mutations were run and each fails: not shrinking
the range, not growing `used`, and writing zero flags.

**A whole claim commits, and `btrfs check` accepts the volume it leaves.**
`plan_claim` computes the transaction and `commit_claim` writes it: three
blocks taken from the free space tree, three `METADATA_ITEM`s added, the
group's `used` moved, two `ROOT_ITEM`s pointing at the new leaves, the three
replaced blocks released back, and the superblock last.  The verdict is
`btrfs-progs`': `scripts/check-btrfs-image.sh` hands it the image the driver
wrote and it walks all eight of its phases without a complaint.

What that judge found, and this is the part worth keeping: the first version
did **not** release the replaced blocks, and `btrfs check` named them as
reference mismatches -- a block the extent tree counts and no tree points at.
The second named one tree for all three new blocks, and it reported a
backpointer mismatch on each.  The third emptied the neighbouring groups'
free space with a wrong upper bound, and it reported "no free space entry" for
the groups it emptied.  Each was a real defect and none was visible from this
driver's own reads.

The root tree is the recursion's top and the superblock is what names it:
measured, its leaf holds items for trees 2, 4, 5, 7, 9, 10 and the data reloc
tree, and none for tree 1.

**A data write's checksums can be brought up to date.**  `apply_csum_update`
takes the checksum tree's items and a write, and answers them with the
touched sectors' CRC32C recomputed and every other sector's left exactly as it
was.  Verified against a real volume's own `EXTENT_CSUM` item: the first
sector's checksum is still the one `mkfs.btrfs` shipped, and the second's is
the CRC32C of the bytes written.  The rule that makes it a checksum and not an
approximation: a checksum is over a **whole sector**, so the caller supplies
whole sectors and a ragged length is refused.

This is the half a served write stands on, and the write itself serves now:
`VNode::write` reaches it through `write_node_verified`, which is what the
boot uses to put a sector into the volume it built (the paragraph below on
that volume, and the one on the served write, are the two places it shows).

`write_file_and_plan_checksums` is the two halves together: it writes whole
sectors into an existing uncompressed extent through the chunk map, and answers
the checksum items for exactly those sectors.  On a real volume the check
asserts both and neither alone: the reader returns the bytes that were written,
and the CRC32C of the device's own bytes at the extent's address equals the
checksum the plan carries.  A write that updated one and not the other would
pass one of those and fail the other.

**A served write moves four leaves and `btrfs check` accepts the result.**
`write_file_verified` is the whole path: the data goes to the device, the
checksums for exactly its sectors are computed, and then four leaves move in
one generation -- the extent tree's, the free space tree's, the root tree's
and the checksum tree's -- with the replaced blocks released and the
superblock written last.  `scripts/check-btrfs-image.sh` hands the volume it
left to `btrfs-progs` and reads `btrfs check accepted the volume the served
write left, data checksums included`, and a fresh mount of the same bytes
returns the bytes written.

Generalising the plan to N leaves is what this cost, and it found a defect
that a three-leaf claim could not: the superblock named the **last** block the
plan took, which for a write is the checksum leaf.  `btrfs check` said "could
not setup extent tree", and it was right -- the superblock pointed at a
checksum leaf.  The root's block is now asked for by tree and not by position.

**A second write from the same volume sees the first.**  The commit wrote the
new superblock to the device but kept the volume's own copy of the three
fields it moves -- generation, root tree address, root level -- so the second
transaction was planned against the trees the volume had opened with.  It came
out identical to the first: the same generation, the same four bytenrs, the
checksum leaf overwritten with items computed from the state before it.  The
plain `btrfs check` accepts that volume, because it compares the leaves with
the superblock they name and both agreed; `--check-data-csum` does not, and
reported `mirror 1 bytenr 13631488 csum 0xfc779071 expected csum 0x9e5059c1`.
The fields now live behind a lock that `write_superblock` advances -- the one
function that writes them, so every write of the superblock is followed by the
volume agreeing with it -- and the image check asks `btrfs check` for data
checksums, which is the half that was skipping the bytes.  The served-write
test writes two sectors, not one: one write cannot reach this, because the
failure is only in the second transaction's view of the volume.  Removing the
advance makes that test fail at its first assertion, so the fix and the test
are one change.

What this also settled: `apply_csum_update` at a non-zero offset was **not**
the fault.  A single write to the second sector of an extent passes
`btrfs check --check-data-csum`, and always did.  The value that looked wrong
on every run was read through the stale view, not computed wrongly.

**`write` serves a write now.**  RFC 0012 refused it for one reason -- the
checksum tree was not built -- and that reason is gone, so
[RFC 0015](rfcs/0015-let-a-btrfs-write-answer-through-write.md) retired the
refusal.  `BtrfsVNode::write` delegates to the volume's verified path and
answers the byte count; the refusals it keeps are the format's, not a blanket
one: a compressed extent, an inline extent, a write past the file's bytes
(`PermissionDenied`, because growth is an allocation this driver does not do),
and a write whose bounds are not whole sectors (`InvalidArgument`, because the
caller can fix that and a checksum covers a whole sector).

Two things had to move for it.  `BtrfsVolume::open` answers an `Arc`, and the
volume holds a `Weak` handle to itself installed by `Arc::new_cyclic`, so a
node can hold the volume it came from without a second copy of the
generation that the first commit would make stale.  `write_unverified` keeps
its name and its cost as the narrow call it always was; `write` is the wider
one now, and it is one body with `write_file_verified` behind two names.

Proven by `a_write_through_the_vnode_trait_passes_btrfs_check`, which writes
two sectors through the trait and hands the volume to
`btrfs check --check-data-csum`.  The mutation this decision exists to prevent
was run: `write` calling `write_unverified` fails that test's first assertion,
and the volume it leaves is rejected on its own with
`mirror 1 bytenr 13631488 csum 0x82926142 expected csum 0x9e5059c1`.

**A boot mounts a Btrfs volume it built itself.**  RFC 0015's debt was that no
boot mounted Btrfs, so a served `write` had no program to reach it; what was
under that was larger, because a boot has no `mkfs.btrfs` and
`kernel/src/volume.rs` states that a volume shipped in the tree is one nobody
rebuilt.  [RFC 0016](rfcs/0016-let-btrfs-build-the-volume-it-boots.md) adds the
formatter: `BtrfsVolume::format` writes the measured `--mixed` shape -- one
system chunk, one mixed chunk, every tree one leaf -- and the boot builds one,
mounts it at `/btrfs`, and reads a file back through the table.  The boot
prints `protofire: btrfs volume built, 40960 byte(s) used, mounted at /btrfs`
and `protofire: /btrfs/greeting.txt reads back what the boot wrote through the
volume it built`. Only the greeting line is a required line on all four
machines; the build line is printed but no matcher asserts its exact bytes.

The volume it mounts is **writable**, which is RFC 0017's change.  The
read-only shape RFC 0016 wrote answers `PermissionDenied` to a `write` for two
measured reasons: it has no free space tree, so the allocator has nothing to
read, and its file is an **inline** extent, which RFC 0012's write refuses even
when the tree is there.  `BtrfsVolume::format_writable` fixes both: a regular
extent with its `EXTENT_CSUM`, and a free space tree with `compat_ro_flags` 3.
`a_volume_the_driver_builds_takes_two_writes` writes through `VNode::write`
twice, and `btrfs check --readonly --check-data-csum` answers
`found 40960 bytes used, no error found`.

**That found a real defect in the write path.**  `apply_claim_to_extent_tree`
refused a block when any item in the extent tree had its objectid, and a
`BLOCK_GROUP_ITEM`'s key objectid is its group's **start** -- so first fit
refused the first block of a group, which is where it chooses on a fresh
volume.  It had never fired against a `mkfs.btrfs` volume, whose free space
never begins at a block group's own start, and a volume the formatter builds
does.  The check now looks only at `EXTENT_ITEM` and `METADATA_ITEM`.

Three more measured shapes, each named by `btrfs check` when wrong: a regular
extent's `ram_bytes` and `num_bytes` are the sector-aligned span (a 24-byte
file in a 4 KiB extent says 4096, or `bad file extent`); the inode's `size` is
the file's bytes and its `nbytes` that span (measured `size 5000 nbytes 8192`,
or `nbytes wrong`); and an empty data relocation tree still carries its root
directory inode.

Five on-disk facts the formatter has to get right, and each was measured rather
than assumed: a node's `backref_rev` lives in the header's `flags` high byte
(`flags >> 56`), not in a byte after `level`; a block group's key offset is the
chunk's length while its `used` is its trees; a directory's inode size is
`2 * namelen`; a `ROOT_ITEM` carries an inode in its first 160 bytes even for
an internal tree; and the superblock's `bytes_used` is the trees where the
device item's is the chunks' span.  `btrfs check` names each of the five when
it is wrong, and the volume the formatter writes answers `found 32768 bytes
used, no error found`.

The boot's volume is 1.5 MiB, not the 32 MiB the tests use: the formatter
writes eight 4 KiB nodes and no data blocks, so the volume only has to hold its
two chunks.  The first attempt allocated 12 MiB in `mount_everything` and
perturbed a timing-sensitive boot line that has nothing to do with Btrfs --
riscv64's gate fell from 10 of 10 to 8 of 10 -- and shrinking the buffer to the
formatter's own floor took it back to 10 of 10.

The boot's volume is the **writable** shape, which RFC 0017 added: it carries
the free space tree RFC 0014's allocator reads, a regular extent for its file
and the `EXTENT_CSUM` that names the extent's data.  A boot therefore writes
through the mount and reads its own write back, which is the first time a
`write` on this driver has a caller on a machine rather than in a test.

**A tree with an interior node is read, and reading one found a real defect.**
Every volume this driver opens has one leaf per tree, so the descent through an
interior node had never run.  Two tests now build a two-level extent tree --
an interior node whose two `key_ptr`s name two leaves -- and they found that
`NodeReader::search` required an **exact** key match at every level.  An
interior node's `key_ptr` holds its child's *smallest* key, so that descent
answers "no such item" for every key that is not the first in its subtree;
`discover_subvolumes` already took the last key at or below the target, which
is why the format had two descents and only one of them was right.  `search`
now does the same, and `walk_leaves`, which recursed correctly all along, is
covered by a test for the first time.

Measured: `a_two_level_tree_is_walked_to_every_leaf` reads all three groups
across both leaves, and `a_search_takes_the_last_key_at_or_below_the_target`
reaches an item past the interior node's own key.  Both were checked against
mutations: descending into only the first child leaves one group where three
belong, and restoring the exact match fails the search test.  Neither change
touches the write path, which still refuses a tree deeper than one leaf.

**A group's free space is read in both shapes the format stores.**  RFC 0014
refused a group whose free space is a bitmap, and the refusal was honest: the
volumes this driver had met stored every group as extents.  Bitmaps are read
now, decoded into the same range list, and the encoding is measured rather than
inferred.  A volume `mkfs.btrfs` made was fragmented by creating and deleting
two hundred files, and its free space tree then held a `FREE_SPACE_INFO` with
`flags = 1` beside a `FREE_SPACE_BITMAP`: one bit per **sector**,
least-significant bit first, a set bit meaning **free**.  The group was
6684672 bytes, which is 1632 sectors, and the payload was 204 bytes, which is
1632 bits; the eight metadata blocks it held were exactly the eight clear bits,
and its five runs of set bits are what the decoder answers.

That measurement corrected the entry that asked for it.  RFC 0014 wanted "a
volume `mkfs.btrfs` makes with small groups", and small groups are not how the
format decides: no `mkfs.btrfs` option produces a bitmap from an empty volume,
and a 16 MiB volume's smallest group still stored extents.  Fragmentation is
what makes the runs numerous enough that one bit per sector beats a list.
`a_bitmap_group_reads_as_ranges_and_its_arithmetic_holds` is the fixture and
asserts the same `length - sum(free lengths) == used` every group obeys, with
the mutation -- restoring the refusal -- failing it.

**That work exposed two more defects, and only a real volume could.**  The
first was a group larger than 8 MiB: a bitmap item covers at most that much,
so a 16 MiB group carries **two**, and a reader that looked for the one item
keyed at the group's start answered `InvalidArgument` for the rest.  The keys
are the group's start plus the byte offset each covers, and the decoder now
takes every item whose span lies inside the group.  The second was worse and
older: `read_node` read an interior node's items at the **leaf's** 25-byte
stride, while a `btrfs_key_ptr` is **33** bytes with the child address and a
generation in the bytes a leaf uses for `data_offset` and `data_size`.  Every
tree taller than one leaf therefore failed to read, and the two-level fixture
did not catch it because the fixture made the same mistake: the reader and the
writer agreed with each other and with no real volume.

Measured on a 64 MiB volume fragmented by creating 120 files and deleting
every other one: four groups, one of them 16 MiB with two bitmap items, and an
extent tree of three leaves under one interior node.  Every group reports
`length - sum(free lengths) == used`, and the two-level test fails if the
interior stride goes back to 25.

**The split-bitmap fix first landed without a test that could catch it.**  The
fixture had one bitmap item, keyed at its group's start, and a decoder that
looked for exactly that one item passed it -- the bug only shows when a group
carries a second item starting further in.  The fixture now splits the group's
16 sectors into two 16-sector bitmap items, and reverting the fix makes the
group's arithmetic read 81920 used where it holds 32768.  Recording this
because the commit that fixed it claimed a mutation would fail, and that claim
was wrong until the fixture changed: a fix whose regression test passes
without the fix is a fix nothing guards.

**A group that fills is `NoSpace`, and growing it is proposed.**
`choose_metadata_block` answers `NoSpace` when no metadata group has a range
long enough for a node, and nothing writes a new chunk.  [RFC
0019](rfcs/0019-let-btrfs-grow-a-chunk-when-a-group-fills.md) is the document
that would remove it: it measures the five structures a chunk costs -- a
`CHUNK_ITEM`, a `DEV_EXTENT`, a `BLOCK_GROUP_ITEM`, a `FREE_SPACE_INFO` and,
for a system chunk, a superblock `sys_chunk_array` entry -- and states the
transaction that writes them in one generation.  Measured along the way: a
device's `bytes_used` is the sum of its chunks' spans with `DUP` counted
twice, exactly 92274688 for a 256 MiB volume whose spans are 16, 64 and 8 MiB.
Not implemented.

**The device tree is read now, which chunk allocation needs first.**  It is
the one tree this driver wrote through the formatter and had never read back.
`device_extents` walks it and answers each chunk's physical span;
`device_free_span` answers the largest span no extent covers, which is where a
new chunk's bytes would come from.  The device's free space is in no tree: it
is `total_bytes` minus what the extents cover, and a driver that trusted
`dev_item.bytes_used` and appended past the highest extent would answer
`NoSpace` on a device half empty, because that field says how much is
allocated and not where.  Measured on a 256 MiB volume: five spans summing to
**92274688**, exactly the device's own count, with the largest gap at
105906176 rather than after the last extent.  Five host tests state the
arithmetic a real volume cannot show -- a hole between two chunks, the tail
past the last, the largest winning, a full device, and an overlapping extent
that must not underflow -- and the real volume's test asserts the span sum
equals `dev_item.bytes_used`, which is what proves the reader found every
extent and not a subset.  It runs in `scripts/check-btrfs-image.sh`.

**A chunk allocation is planned and not written.**  `plan_chunk_allocation`
computes the four items a grown chunk records from the device's free span,
without touching a device: a `CHUNK_ITEM`, a `DEV_EXTENT`, a
`BLOCK_GROUP_ITEM` and a `FREE_SPACE_INFO` with its range.  It is the planning
half, the same split `plan_claim` and `commit_claim` use, and five tests state
the keys, the payloads and the arithmetic, plus the refusals: a chunk that does
not fit the device, one whose logical span overlaps an existing chunk, and one
smaller than a node.  The chunk item's builder moved to the fs layer so a
runtime allocation and the formatter's own chunk cannot drift apart.

`BtrfsVolume::plan_chunk` is the entry point, and building it found a format
fact worth recording: **the chunk tree has no `ROOT_ITEM` in the root tree**.
It is named by the superblock's own `chunk_tree_root`, because it is the tree
the `sys_chunk_array` bootstraps before any other can be read.  Measured: a
volume's root tree holds `ROOT_ITEM`s for trees 2, 4, 5, 7, 9, 10 and the data
reloc tree, and none for 3.  A real volume's test asserts the plan's chunk item
and that its device span overlaps no chunk already there.

`write_superblock` carries the chunk root now, and `tree_has_root_item` states
the one tree whose position is not in the root tree, so the six-leaf
transaction has the pieces it needs at the superblock end.

**The map can be extended now, and the writing half is still blocked on
something narrower.**  `ChunkMap` is behind a lock, `insert_chunk` refuses an
overlap, and `NodeReader` holds a snapshot so a walk that began before a chunk
was committed translates through the map it started with.  That removed the
first blocker.

The second one was found by `btrfs check` and is a format rule stated too
loosely in RFC 0019's first draft: **a chunk tree's new leaf has to be inside
the system chunk, not merely inside a chunk the old map covers.**  A reader
bootstraps from `sys_chunk_array`, which names only the system chunk, and then
follows `chunk_root`; a leaf in the mixed chunk is an address that array cannot
translate.  The judge said so exactly: `No mapping for 1232896`, `cannot read
chunk root`, `cannot open file system`.  The formatter's system chunk is
`0x100000..0x120000` and its mixed chunk begins at `0x120000`, so choosing the
chunk tree's block the way every other tree's is chosen puts it where the
bootstrap cannot see it.

Two versions of `commit_chunk` were written and reverted: the first would have
produced a volume whose new group reads back as `None`, the second a volume
`btrfs check` cannot open.  A third attempt found the reason for that: **a
chunk stripe's `dev_uuid` is the device's uuid, not the chunk tree's.**  The
planner passed the chunk-tree uuid, so the new chunk named its stripe with
something no device matched, and `btrfs check` answered `device 1 is missing`
and stopped before checking anything.  Patching that one field in a produced
image made both messages vanish and the check reach the extent tree, which is
how the cause was confirmed rather than guessed.  The planner takes the device
uuid now, from the superblock's `dev_item` 66 bytes in, and the real-volume
test asserts it: zeroing the uuid fails that test.

With the uuid fixed the judge reports ref and backref mismatches for the six
leaves a chunk transaction moves -- `ref mismatch`, `has no backref item in
extent tree`, `owning root ... has no tree block found` -- so what remains is
the extent tree's bookkeeping for moved leaves, not the chunk's own items.

**The writing half landed, and `btrfs check` accepts what it grows.**  A
`mkfs.btrfs` volume is opened, a chunk is committed into the device's free
span, and the result is handed to the judge: `found 155648 bytes used, no
error found`.  `scripts/check-btrfs-image.sh` runs it, so the claim is checked
by the tool that did not write the volume.

Six rules had to be right and five were found by the judge rather than by
reading the format.  A chunk tree's leaf comes from a **system** group,
because a reader bootstraps from `sys_chunk_array` and then follows
`chunk_root`.  The first megabyte of a device is the boot area, not free
space.  A new chunk's logical address follows the chunks already there.  A
stripe's `dev_uuid` is the **device's**, which is what `device 1 is missing`
was about.  A transaction's blocks are counted in their own groups.  And a
chunk's `bytes_used` grows in two places, the chunk tree's device item and the
superblock's copy, or the judge reports them disagreeing.

That bookkeeping had a cause, and it is fixed: `plan_claim` took one
`group_start` for the whole transaction, so every block it chose was counted
in that group and every block it released was returned to it.  A claim or a
write moves leaves inside one group and is unaffected; a chunk transaction
moves six across two, the chunk tree's in the system group and the rest in the
metadata group, and both the claim and the release landed in the wrong place.
Each block's group is found from its own address now, and `choose_block` takes
the group type as an argument so the chunk tree's leaf can ask for a system
group.  `a_claim_over_two_groups_puts_each_block_in_its_own` states it, and
putting every block back in the caller's group fails that test.

`xfs` writes into the extents a file already has, and nothing else.  Its own
module header names what a **full** write path needs -- "allocation,
transaction, journal commit, the format's hardest third" -- and an in-place
write needs none of the three: it allocates nothing, changes no extent, and
touches only data blocks, which XFS does not journal.  A write past the size
is `PermissionDenied` and is a growth; an inline file is refused because its
bytes live in a checksummed inode buffer; the eight metadata mutations are
unchanged.  The cost is stated rather than hidden: an in-place write is not
  crash-atomic, and the remedy is the caller's -- one call, or a rename.  Of
  the formats that stayed readers, several are the old tree's answer carried
  over.  The formats this tree gave a narrow write -- `xfs`, `erofs` and
  `squashfs` ([RFC 0009](rfcs/0009-let-erofs-write-on-the-volumes-it-can-read.md)
  and [RFC 0010](rfcs/0010-let-squashfs-write-in-place-on-one-block-files.md))
  -- write only on the shape their own section below names, and refuse the
  rest.

`squashfs` writes one operation on one shape: a write that fits the single
stored block a file already has, landing in place at the byte offset the
inode's own `start_block` names, which changes no length on the volume and so
moves nothing after the block.  Everything else is refused, and the reasons
are the format's: a compressed block, because the tree has no compressor and
a recompressed block of another size moves every byte after it; a file of
more than one block, because this reader reaches one; a write past the size,
because growth is a create by another name; and the four metadata mutations,
because the inode and directory tables are compressed chains whose growth
moves the tables after them.  The reader the write rides was rebuilt to the
format's own document in the change that added the judge: the stored bits --
`1 << 15` on a metadata header, `1 << 24` on a block size -- had their sense
inverted, the superblock's `bytes_used` was read from `root_inode`'s upper
half, data blocks were given a two-byte length header the format does not
put on the disk (a block's length is its inode's block-list word and
nothing else), directory names were read NUL-terminated where the format
lengths them, and the compression ids were read as LZ4=2 and ZSTD=4 where
the format numbers LZ4 5 and ZSTD 6.  Measured on a volume
`mksquashfs -comp gzip` wrote: the root listed the five names the host
wrote, a one-block file came out of fragment 0, and a 300000-byte file read
back through three compressed blocks and matched the host's own fold of its
bytes.  Three mutations --
both kind bits inverted, a header assumed in front of every data block, a
directory entry's offset ignored -- each fail the judge.

**SquashFS's zstd refusal is judged too.**  The decoder reads raw and RLE
blocks and answers `Unsupported` for a compressed one, because a compressed
block needs FSE and Huffman decoding it does not have.  That was another
sentence nothing checked: `mksquashfs -comp gzip` was the only volume in the
gate, so a decoder that sliced a compressed block's bytes as raw would have
printed the same sentence.  The judge now makes a second volume with
`-comp zstd` and requires the read to answer `Unsupported`.  The volume is
built with `-noI` on purpose: without it `mksquashfs` compresses the inode
table as well, `open` answers `Unsupported` before any data block is reached,
and the test would pass while proving only that a zstd volume cannot be
mounted at all.  Mutation-tested: treating the compressed block as raw makes
the read answer `Ok(32)` and fails the test.

`erofs` writes what this driver reads: a flat, uncompressed volume whose files
are at most four direct blocks.  A write inside a file overwrites in place, a
write past its end appends a block at the volume's length, and a create makes
an entry in the block its directory already has.  Three things it does **not**
do, each with the reason rather than a silent failure: a growth past four
blocks is `PermissionDenied`, because a compact inode's `i_u` is four
pointers and an indirect layout is a shape the **reader** does not have; a
removal is `PermissionDenied`, because there is no free-block map to hand the
blocks back to; and a create with no room for its entry is `NoSpace`.  A
volume written this way grows and never shrinks, which is the price of a
format that carries no allocation structure.  RFC 0009 is the decision.


**What each suite proves.**  Every format's tests build a volume of its own
and mount it, so no test depends on an image nobody rebuilt:

- `cargo test -p fs ext4`, 15 tests, a formatter that writes the superblock
  and the group descriptors so a test needs no host tool, and the JBD2 journal
  replayed and then written; one more is `#[ignore]`d and driven by
  `scripts/check-ext4-image.sh`.
- `cargo test -p fs f2fs`, 13 tests, the segment, node and data paths plus
  the two checkpoint copies and the copy the mount hands the next
  checkpoint to; two more are `#[ignore]`d and driven by
  `scripts/check-f2fs-image.sh`, one reading a volume the tool made and one
  writing on it, both judged by `fsck.f2fs`.
- `cargo test -p fs fat32` and `exfat`, 9 and 6, including FAT12's 12-bit
  packing written into both FAT copies and exFAT's NoFatChain runs.
- `cargo test -p fs iso9660`, 92, the write path's stages in the order it
  took them, with the block map, the tail rule and the two-tree refusals.
- `cargo test -p fs ntfs`, 106, over a fixture built to the structures the
  write path touches; two more are `#[ignore]`d and driven by the harness
  below.
- `cargo test -p fs squashfs`, 47, over a fixture written byte by byte at the
  real format's offsets -- stored metadata, block lengths that live only in
  the inode's block list, directory entries whose names carry no terminator;
  two more are `#[ignore]`d and driven by `scripts/check-squashfs-image.sh`.
- `cargo test -p fs xfs`, `erofs`, `btrfs`, 16, 26 and 55, and
  Btrfs has twelve more `#[ignore]`d that the image check below drives.

**A disk's partition table is read.**  `fs/src/partition.rs` answers an MBR's
four primaries, the EBR chain behind an extended one, and a GPT's entries.  It
is what stands between this tree and a real disk: every filesystem here mounts
one device from its first byte, and a real disk holds a table first.

The layouts were measured, and the measurement corrected two things a first
draft had wrong.  A **GPT's checksum is the IEEE CRC32**, not the Castagnoli
one Btrfs uses -- a host fixture built with the wrong function agreed with
itself and passed, and the table `sfdisk` wrote was refused until it was
switched.  And a GPT entry's `last_lba` is **inclusive**, so a count is one more
than the difference, while an MBR entry names a count directly: one arithmetic
for both is wrong by one sector on every GPT partition.

Run here:

```
partition image check passed: read an MBR and a GPT sfdisk wrote, each at the start and size sfdisk printed
```

**The boot mounts a volume through a table.**  x86_64's NVMe disk is no longer
a volume at byte 0: it carries a GPT, and the volume lives in its first
partition at sector 2048.  `/data` is mounted from that partition, so a mount
that took the device from its first byte would read a protective MBR as a
filesystem and fail.  Required on the machine that has the controller:

```
protofire: nvme partition table: 1 partition(s), the first at 0x800
protofire: nvme namespace from the partition
```

Measured both ways: with the table the boot prints 233 required lines, and
putting the volume back at byte 0 -- so there is no table to read -- makes the
boot fail, because the mount then finds a protective MBR where a superblock
should be.  The writer lives in `fs/src/partition.rs` beside the reader, so one
opinion about the format writes the table the same crate's reader takes apart.

**Eleven foreign judges, one per format or partition table a boot may meet.**  Each makes a volume
with the format's own tool, puts bytes in it this tree never wrote, hands it to
the driver, and lets a foreign implementation judge what comes back.  The shape
has one argument in all four: every fixture in this tree's suites is written by
the same code that parses it, so a reader and a writer that omit the same field
agree with each other and pass.

`sh scripts/check-ext4-image.sh` is the third, and
the one the roadmap's format question asked for: `mke2fs` makes a volume,
`debugfs` injects a file this tree never wrote, the driver reads it and
creates one of its own, and `e2fsck -fn` with `debugfs` judge the result.  It
found three real defects that no fixture could, because every ext4 fixture is a
volume `Ext4Volume::make` wrote and the reader agreed with the writer by
construction:

- **`first_data_block` was never read.**  A bitmap's bit 0 is that block, not
  block 0, so on a 1 KiB volume bit `n` names block `n + 1`.  The formatter
  wrote 0 and every fixture agreed with itself; a `mke2fs` volume has 1, and the
  allocator handed out block 290 while the host's file's data lived there, and
  a create overwrote a foreign file's bytes.
- **`i_blocks` was never written.**  `e2fsck` reports `i_blocks is 0, should be
  2` for a file with data, because the field is in 512-byte sectors and nothing
  kept it.
- **The first fixture-shaped check also had to create before writing**:
  `lookup` answers what is there, and `create_file` is what puts a name there.

Run here:

```
ext4 image check passed: read a volume mke2fs made, created a file, and a foreign reader accepts what the driver wrote
```

`sh scripts/check-ntfs-image.sh` makes a volume
with `mkntfs`, injects a file with `ntfscp`, a name and bytes this tree never
wrote, hands it to the driver, and then has `ntfs-3g`'s own reader list the
names, read both files back, and `ntfsfix -n` walk the metadata of what the
driver wrote.  Its second section does the same for a compressed stream on a
volume `mkntfs -C` made.  Run here:

```
ntfs image check passed: mounted a volume mkntfs made, read the host's file, and a foreign reader accepts what the driver wrote
ntfs image check passed (compressed): the driver decoded the file the host injected back
```

`sh scripts/check-btrfs-image.sh` is the second, and it exists because the
first found nothing while Btrfs was broken: `mkfs.btrfs -r` builds a volume
from a directory, so the host's files are in the image before the driver sees
it, and the test fails unless the driver lists both names and reads both
files' bytes.  Run here:

```
btrfs image check passed: opened a volume mkfs.btrfs made, read its inline and extent files, rebuilt a leaf from its own items, committed a claim, served a write, and built a volume of its own -- every volume btrfs check accepts, and the served write also with data checksums
```

The two shapes are the point.  A small file is an inline extent in the tree
leaf, and a larger one is reached through the chunk map, which on a real
volume is not the identity.  The check fails on the parser as it was, and on
either half reverted independently, which is what gives it the standing the
fixtures did not have.

It has since grown the steps the Btrfs project added: a claim committed and
released, a served write, and -- RFC 0016 and RFC 0017 -- a volume the driver
**builds** itself, one read-only and one written twice.  Every one of them is
judged by `btrfs check`, the served write's and the written volume's with
`--check-data-csum`, which is the half that reads the data and compares it with
the checksum tree.

A punch through the interface, the old tree's third section, needs a userspace
harness this tree does not have yet, and the script says so rather than
skipping it silently.

`sh scripts/check-fat32-image.sh` is the fourth, and it is the one the
hotplug work needed first: a stick is mounted by identifying its format, and
the format a real stick carries is FAT32, so the driver had to meet a volume
`mkfs.vfat` made before anything could be built on it.  It found two defects,
both in the **writer**, and both in the name a file gets:

- **Every name with an extension took a `~1` short name and a long-name
  entry.**  `need_tilde` was `stem_chars.len() > 6 || stem.len() > 8 ||
  !ext.is_empty()`, and the last clause is true of every name that has a dot,
  so created.txt -- eight characters and three, exactly what an 8.3 slot
  holds -- was stored as ``CREATE~1 TXT`` with a long-name entry beside it.  A
  foreign reader shows the short name first, so a person running `mdir` met a
  name they never asked for.
- **Two long names sharing a prefix got the same short name.**  The generator
  appended `~1` unconditionally, so alpha-long-name.txt and
  alpha-long-other.txt both became ``ALPHA-~1TXT``.  FAT requires the eleven
  bytes to be unique in a directory, and `mdir` listed two rows a reader could
  not tell apart.  The fix passes the directory's existing short names in and
  runs the number up until one is free.

Run here:

```
fat32 image check passed: read a volume mkfs.vfat made, created a file, and a foreign reader accepts what the driver wrote
```

`mtools` is the judge -- `mdir` lists, `mtype` reads both files' bytes -- and
`fsck.fat -n` walks the metadata of what the driver wrote, the same second
opinion `e2fsck -fn` gives ext4.  The checker is required, so a host without
dosfstools declines the judge with `VERIFY_NO_JUDGES=1` rather than getting a
green run that checked only names and bytes.

**A fix's first test was a test that could not fail.**  The collision test
originally looked both names up by long name and passed against the unfixed
generator, because the long-name chain beside each entry carries the name and
a walk reads it -- the duplicate short names were invisible through the
interface.  The property the format requires is that the eleven bytes differ,
so the test now reads them off the disk.  Reverting the uniqueness half fails
it with `two entries share the short name "ALPHA-~1TXT"`, and reverting the
8.3 half fails the other new test; both were measured.

`sh scripts/check-iso9660-image.sh` is the fifth, and it is the one whose first
run **passed**.  Every other ISO 9660 test mounts an image
`fs/src/iso9660/tests.rs` builds by hand from the specification's field
offsets, so one reading of one document served as both sides of the question --
the shape this section keeps finding defects in.  The check makes two discs with
`xorriso -as mkisofs`, the tool the format's own project maintains, and a tree
with the shapes a hand-built fixture does not have: a nested directory, a file
with no bytes, a Rock Ridge symlink, and names a case-folded 8.3 identifier
cannot spell.

Run here:

```
iso9660 image check passed: read a Rock Ridge disc and a Joliet one xorriso made, its names, a nested file, an empty file and a symlink target all the host's
```

**A first run that passes is not a result, so two mutations were run against
it.**  Emptying the System Use area -- which is what a reader that ignored
Rock Ridge would do -- fails it with `the host's file: NotFound`, because the
name the host wrote is only in SUSP.  And making the reader prefer the
**first** usable tree instead of the last initially **passed**, which was the
test's own defect rather than the driver's: with Rock Ridge on the same disc
both trees carry the author's names, so every lookup succeeds whichever tree
answered.  `Iso9660Volume::is_joliet` now exposes the choice, the test asserts
it, and the same mutation fails with `the later usable tree is the one a
reader answers from`.

The driver read both discs correctly on the first run, which is worth stating
plainly: unlike Btrfs and FAT32, ISO 9660's reader met a disc another
implementation wrote and had nothing wrong to say about it.

`sh scripts/check-xfs-image.sh`, `sh scripts/check-erofs-image.sh`,
`sh scripts/check-f2fs-image.sh` and `sh scripts/check-squashfs-image.sh` are
the four the judges' build-out added, and every one found a layout the
driver had misread for as long as it existed -- which is the census the
roadmap keeps, measured again:

- **XFS**: eleven superblock offsets.  The driver read a layout of its own
  invention -- `rootino` at 56 where the format puts it, `agblocks` at 84,
  `agcount` at 88, `logstart` at 48 -- all read back from `xfs_db`'s own
  answers on a volume `mkfs.xfs` made.  The judge mounts it, reads the root,
  and `xfs_db` re-reads the volume after.  A later run found the inode core
  had the same defect: `di_size` is at 56, `di_nextents` at 76,
  `di_anextents` at 80, `di_forkoff` at 82 in eight-byte units and
  `di_aformat` at 83, where the reader took them from 24, 32, 36, 20 and 6.
  On a volume `mkfs.xfs` made, a timestamp read as an extent count asked for
  twenty-two gigabytes of capacity in `parse_extents` before any record was
  checked; the judge's backtrace named that frame.  The hand-built builder
  wrote the reader's offsets, which is why all host tests stayed green.
- **EROFS**: five read-path defects plus compression.  The compact inode's
  `i_mode` is a separate field at 4, not bits of `i_format`; a compressed
  file's map header sits at `align8(inode + inode_size + xattr)`, the
  compact index packs two entries per 32-byte pack when the cluster shift
  allows and sixteen when it does not, a pack's head is walked backwards
  from `pblk`, and compressed bytes start from the **end** of their run.
  `mkfs.erofs -z lz4` made the volume; the driver decompressed every file in
  it and folded the bytes to what the host's own tree folds to.  The map
  header's `h_algorithmtype` names the codec -- lz4 zero, lzma one, deflate
  two, zstd three -- and it is read now.  This reader decodes lz4 and deflate;
  a volume naming lzma answers `Unsupported` because there is no decoder,
  and one naming zstd answers the same because this tree's zstd decoder reads
  raw and RLE blocks while `mkfs.erofs` writes compressed ones.  A wrong
  decoder would answer plausible garbage rather than an error, which is why
  neither is guessed at.  The judge mounts volumes made with `-z lz4` and
  `-z deflate`: deflate also sets big pclusters, whose compact index stores a
  CBLKCNT in the first NONHEAD and counts pack blocks differently from lz4,
  so reading a deflate volume through the lz4 walk answered `InvalidArgument`
  for the multi-block file.  The map-header test
  `the_map_header_carries_its_algorithm_and_deflate_is_a_decoder` pins the
  codec numbers, and the two judge volumes pin the walks.

  **The two refusals are judged now, and that took a volume each.**  `Unsupported`
  was a sentence nothing checked: this driver said it answered that for lzma
  and zstd, and no volume in the gate carried either, so a reader that fed lzma
  bytes to the lz4 walk printed the same sentence.  The judge builds both with
  the same tool from the same tree, so the only thing that differs is the
  compressor the map header names, and two tests hold the answer.  LZMA is
  required; zstd is built when the host's `mkfs.erofs` has it and the run says
  so when it does not.  Mutation-tested: removing the early refusal **and**
  turning the decoder fallback into an lz4 decode makes the lzma test fail with
  `Err(InvalidArgument)`, which is a driver that tried and got it wrong rather
  than one that declined.

  A later judge run found the inode form the first volume did not carry:
  `mkfs.erofs` writes 64-byte extended inodes when a file has sub-second
  timestamps.  The NID still names a 32-byte slot -- an extended inode takes
  two -- but its inline data and compression map begin after 64 bytes, not
  32.  Reading them at the compact offset returned a root listing of NULs
  and lost every file; the judge now pins timestamps with nanoseconds so
  both the reader and the volume agree on the extended form every run.
  A volume whose extended `i_size` needs the high word is refused rather
  than truncated to the driver's u32-facing API.
- **F2FS**: seven defects, the checkpoint the largest.  The format's second
  checkpoint copy sits one **segment** on -- `cp_blkaddr +
  blocks_per_seg`, measured at 1024 on a volume whose first copy is at 512,
  while the driver had it at `cp_blkaddr + 1`, inside the first copy's pack
  -- the checkpoint's fields were a layout of the driver's invention
  (`next_free_nid` is at 152, not 24; the versions are trailing bitmaps,
  not two counters), the inline NAT journal it thought it read is
  `cur_node_segno[]` on a real volume, directory names span as many
  eight-byte slots as they need, so a nine-byte name was stored as its first
  eight and every write survived a sync and died on the next mount's lookup;
  and the
  SIT cache built entries past the main area's end, each zero reading as a
  free segment.  Measured: a second mount picked "segment 2" of two and
  wrote one block past the device.  Six mutations pin the fixes.

  The judge's **write** half then found six more, and they are the ones a
  read-only check could not: the checkpoint's CRC is a table CRC-32 seeded
  with the format's magic rather than the zlib one; the pack's last block is
  the checkpoint's own mirror; the active segment tables are where appending
  continues, and a mount that ignored them wrote over the root's own node;
  a NAT entry carries its owner inode and a node block its footer; a data
  block's summary has two homes, the compact block inside the pack and the
  SSA block at `ssa + segno`; and a SIT entry is seventy-four bytes, not
  sixty-six.  The last one is worth naming on its own because it took the
  longest: **a SIT entry's `valid_map` is most-significant-bit first**.
  `f2fs-tools` masks `1 << (7 - (nr & 7))` in `lib/libf2fs.c`, so a segment
  whose blocks two and three are live stores `0x30`, and the same byte read
  least-significant-first describes blocks four and five.  The driver wrote
  LSB, every SIT entry it left described the wrong eight blocks, and
  `fsck.f2fs`'s bitmap comparison -- the one verdict that stayed red through
  every other fix -- could not match a walk it agreed with block for block.
  Reverting that one shift turns the judge red again.
- **SquashFS**: the reader was rebuilt to the format's document.  The kind
  bits had their sense inverted (`1 << 15` and `1 << 24` both mean
  **stored**), the superblock's `bytes_used` was read from `root_inode`'s
  upper half, data blocks were given a two-byte header the format does not
  put on the disk, directory names were read NUL-terminated where the
  format lengths them, and the compression ids were read as LZ4=2 and
  ZSTD=4 where the format numbers LZ4 5 and ZSTD 6.  `mksquashfs -comp gzip`
  made the volume, so gzip also had to exist: `libs/inflate` is the DEFLATE
  decoder the format needed, a layer-0 crate by the same rule that puts a
  cipher there, tested against streams zlib produced at three levels and
  verified through the zlib wrapper's own Adler-32.

  The xattr path had answered an empty list: the reader stopped at basic
  inodes and never read the ID table.  It now parses the extended directory,
  file and symlink inodes (8, 9 and 10), follows the inode's ID through the
  ID table's index blocks and the metadata value stream, and forms the
  `user.`, `trusted.` and `security.` prefixes the format leaves out.  An
  out-of-line value is a four-byte length word of eight followed by a packed
  block/offset reference, not an inline value; the judge sets the same long
  value on two files so `mksquashfs` deduplicates it into that form, and
  checks both files' answers.  Unknown namespaces are skipped rather than
  guessed, and a basic inode still has no ID to follow.

All ten judges run in `verify.sh`'s p3 floor; a host without the tools
declines them with `VERIFY_NO_JUDGES=1`.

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
riscv64-aia`, which is part of `sh scripts/verify.sh p1` and therefore of every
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
