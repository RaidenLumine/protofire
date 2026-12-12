# What is here, and why it is shaped this way

This tree does for a machine what one crate did, and it is not that crate
carried across.  Each subsystem arrived as a crate of its own, with its tests,
once it could be built and exercised on its own, and the arrival was a
**reproduction** rather than a copy: a capability the old tree had is here
because this tree decided to have it, and a capability this tree has that the
old one did not is not an addition to somebody else's design.

The distinction is load-bearing rather than pedantic, and it decides how a
reader should read the two questions this tree gets asked.  "Is the old
kernel's feature set here?" is answered by what a machine can do, not by
whether a file exists with the same name: a module the old tree carried and
this one declined is a **decision**, and `docs/roadmap.md` records each with
the reason.  "Does this tree do more?" is answered by what it does that no
machine did before, which is a longer list than an inventory of the old tree
would suggest.

What this document keeps is the part git history cannot answer: **the shape
the tree has now, and the reasons behind it that are still load-bearing.**  A
reason that stops being true is deleted with the code it argued for, in the
same commit.

It is deliberately not a changelog.  Every defect a subsystem cost on its way
in is in the commit that fixed it, the message says what broke, what the wrong
version did, and what the measurement was.

**What it is not, and where that answer lives.**  It is not an inventory of the
tree it replaced, and for a long time this page said so on the grounds that
such a list goes stale the moment it is written.  That reasoning was half
right: a list maintained by hand does go stale, and a reader who takes "every
level is done" for "the old kernel's capability set is here" needs the other
answer somewhere.  The answer is
[`docs/roadmap.md`](roadmap.md#not-in-this-tree)'s: the old tree's modules this
one has no counterpart for, grouped, each with its measured size, what it is,
and what it would take.  It lives there and not here because the three documents split the
question by what the answer is *for*: this page is why the shape is what it is,
the roadmap is what is missing, and the census is what each machine does.  A
list of what is absent is a statement about what is missing, which is the
roadmap's job.

Where a subsystem is *absent* rather than unfinished, the sections below say so
and say what it would take, for the ones whose absence is a decision this page
records.

## The crates

Listed below, and the grouping is what the list is for: a reader who wants to
know where a thing lives should find the crate that owns it, not a directory
tree.  `sh scripts/check-layering.sh` is the census and its baseline is the
authority on the count, which is why no number is written here: a count copied
into prose was already wrong once.

- **`abi`**, the whole wire format, the syscall numbering, and `ELF_MACHINE`,
  the `e_machine` an image for this build's machine must carry.
- **`arch`**, the router: a set of `cfg(target_arch)` re-exports that give the
  kernel one name for each machine's implementation.  It holds no boot,
  interrupt or paging code of its own; those live in the three ports below.
- **`arch_x86_64`, `arch_aarch64`, `arch_riscv64`**, the three ports the router
  above names: boot, interrupts, serial, port I/O, page tables, the exception
  path, the IDT, the GDT and TSS, the local APIC and its timer, the 8259, the
  PL011, the NS16550A, the device-tree handshake, the GIC, the OpenSBI handoff,
  and ring 3 on the machine each one is for.  They are crates rather than
  modules inside `arch` so a machine can be built and tested without the other
  two, and `arch` is the only crate
  that may name one.
- **`bootloader`**, the image entry: one symbol, a panic handler, and
  `kernel_main`.
- **`fs`**, PyroFS, tmpfs, ISO 9660, the mount table and the VFS contract, the
  ten Level 6 formats, and `partition.rs`.
- **`kernel`**, the boot sequence, the syscall registry and the handlers behind
  it, the scheduler and the process model, the address space, device discovery.
- **`memory`**, the frame pool and the region pools.
- **`drivers`**, one crate per device family rather than one directory under one
  name: `drivers/bus/pci` (ports, ECAM, capability walks, BAR enumeration,
  MSI-X), `drivers/virtio/core` (the split virtqueue, feature negotiation, the
  status sequence, the PCI modern transport), `drivers/virtio/block`,
  `drivers/virtio/net`, `drivers/virtio/input` (a second machine's keyboard),
  `drivers/storage/nvme`, `drivers/storage/ahci` and `drivers/usb/xhci`,
  `drivers/display/text`, `drivers/display/vga` and
  `drivers/display/virtio_gpu`, and `drivers/net/e1000` (a placeholder for a
  device this tree does not boot with).
- **`syscall`**, the context and the validators, and the numbering's re-export.
  The handlers are not here: they name the filesystem, the scheduler and the
  address space, and this crate may name none of them.  `kernel/src/syscall/`
  holds them and `boot.rs` installs them.
- **`libs`**, allocator, audit, cell, crypto, fdt, ipc, irq, paging, profiler,
  rights, sync, unicode.  Each is a crate rather than a module under `kernel`
  or `memory` as it once was, because a crate is what can be tested on a host
  without the kernel it belongs to.  `async_io` (the request/completion model
  and the trait the service table's block service implements) and `power` (the
  frequency governor) sit at the top level for the
  same reason; `security` is the MAC policy; and `devices/block` and
  `devices/netdev` are the traits a driver implements and a subsystem above
  reads through, which is why they are named for the device and not the
  subsystem.
- **`net`**, the protocol stack above the frame: Ethernet, ARP, IPv4, ICMP,
  IPv6, ICMPv6, neighbour discovery, UDP and TCP.  It is a pure reader and
  writer, no lock, no `static`, no device, and no address of its own, and the
  state a machine needs (which address, which neighbours, which sockets) is
  `kernel/src/net/mod.rs`'s.  It is `net`, the name the workspace member uses, and
  not `network`.  `virtio_net` is the driver and does not name it: a packet's
  format is the stack's business and the card's is the ring.  Its files sit in
  `link/`, `internet/` and `transport/`, one directory per layer of the frame,
  and the crate root re-exports each module, so the grouping is the reader's
  and not the caller's.
- **`user_abi`**, the ring-3 side of the ABI: the numbering, one call gate per
  machine, and a wrapper per call.  The gates are here and not in `arch`
  because a program the arch layer does not link still has to make a call.
- **`apps`**, `init`, `shell` and `service_manager`.  `init` is a working
  program rather than a shape: the kernel execs it from its own filesystem, and
  it is where every level so far is exercised, it reads the greeting through
  `open`/`read`/`close`, maps a page and reads its break, writes a file and
  reads it back, stats, creates, lists, renames and removes, starts `/bin/shell`
  twice and exchanges signals with each, and reads the clock, the generator and
  both information records.  Its exit status is the greeting's first byte, the
  boot's `exit statuses 1 -> 116`, which is a value no call it makes earlier
  can produce.  It also builds six malformed programs at run time and has the
  loader refuse each, which is the one part of the boot that hands the kernel
  something the tree did not build.
- **`shell`** and **`service_manager`** are the other two programs.
  `shell` is a command loop over the console, with quoting, both redirections,
  a pipe, history, an environment and a prompt, its syntax and history in
  modules of their own so a host can test them.  `service_manager` is the
  supervisor: it starts the service `init` declares, answers its announcement,
  waits for the exit, restarts it once under a bounded policy, and gives up on
  the record.
- **`xtask`**, the build and the gate, and the only crate that runs on the
  host as a program rather than as a test.
- **`sound`** and **`e1000`** are empty placeholders, and **`virt`** is a
  header with no code.  `docs/roadmap.md` states each one's reason.

## Filesystems

**Nine things are mounted on a boot**, and two of them are among the ten
formats: PyroFS at `/`, tmpfs at `/tmp`, an ISO 9660 disc at `/cdrom`, Btrfs at
`/btrfs` -- a volume the boot **builds** rather than ships -- PyroFS again at
`/data` on the one machine with an NVMe controller, a second tmpfs at
`/dev/media`, and the three synthetic filesystems `/proc`, `/service` and
`/dev`.

The order they arrived in is the reason each is there.  tmpfs came second
because the namespace needed a second entry: a table with one entry has never
resolved anything.  ISO 9660 came third because it proved the namespace goes
both ways, a disc cannot be written, and so what comes out of it came from the
image.  Btrfs came fourth to prove the opposite: a format this tree writes as
well as reads, on a volume nothing shipped.

`/data` is the fifth, and it is the one that is a **parity** fact rather
than a demonstration.  Every mount before it took a device from its first byte,
which is a shape no real disk has: a machine's disk carries a partition table,
and the filesystem lives at an offset inside a partition.  `fs/src/partition.rs`
reads an MBR, the EBR chain behind an extended one and a GPT, and x86_64's NVMe
disk now carries a GPT with the PyroFS volume in its first partition at sector
2048.  The mount reads the table and hands the partition to the driver through
`block::BlockSliceDevice`, so the same filesystem driver sees a device that
begins where the partition does.  A boot that took the device from byte zero
reads a protective MBR where a superblock should be, which is the mutation the
gate was checked against.

**The last three are views, not storage, and they live in `kernel/`.**  `/proc`,
`/service` and `/dev` compute every byte from the kernel when it is read -- the
clock, the process listing, the mount table, the service table, the block
device registry -- so nothing about them is a device and nothing is cached.
Their crate placement is the load-bearing part: `fs` is layer 7 and `kernel` is
layer 9, so a `/proc` inside `fs` would have made the filesystem depend on the
scheduler, which is the exact edge `scripts/layering.txt` refuses by name and
the reason the old tree moved its own two out of `fs`.  What makes the port
small is `fs::ReadOnlyFileSystem`: a synthetic filesystem implements four read
methods and the blanket `FileSystem` implementation supplies every mutation as
a refusal, so a view has nowhere to declare a write, let alone forget to refuse
one.

`fs/src/vnode.rs` and `fs/src/filesystem.rs` carry the *contract*: what a node
is and what a filesystem answers.  The namespace is `fs/src/mount.rs` and
`fs/src/path.rs`, a mount table, longest-prefix resolution, path
normalization.  What is not here is the *handle table*, which belongs to the
process layer because a handle belongs to a process.

ISO 9660 was the pattern the rest followed: it is a **reader**, with field
offsets named and tested rather than a packed struct cast from a sector, and
every format that arrived after it kept that shape.

All ten are here now, and the four that were readers became writers in the
scopes their formats allow, which is RFC 0009 through RFC 0012's decision
rather than a port finishing: `erofs` writes a flat volume, `squashfs` one
block in place, `xfs` the extents a file already has, and `btrfs` an
uncompressed extent whose data checksums it recomputes and commits, with RFC
0015 to RFC 0017 building the format's own tree update, its allocator, and the
formatter a boot builds its `/btrfs` volume with.
What none of them does is a length change, because each format stores a
length somewhere that every later byte's position is computed from.

Every one of the ten now has a **judge that did not write the volume**:
`btrfs check --check-data-csum`, `mkntfs` with `ntfscp`, `mke2fs` with
`debugfs` and `e2fsck`, `mkfs.vfat` with `mtools` and `fsck.fat`, `mkfs.exfat` with
`fsck.exfat`, `xorriso` for ISO 9660, `mkfs.xfs` with `xfs_db`, `mkfs.erofs`
with `dump.erofs`, `mkfs.f2fs` with `fsck.f2fs`, and `mksquashfs` with
`unsquashfs`.  This is the reproduction's own lesson about fixtures:
every other format's tests mount a volume its own driver built, so a reader and
a writer that agree about a field's offset agree with each other and with no
real volume.  Btrfs's parser read `btrfs_super_block` and `btrfs_header` at
offsets that omitted `flags`, and `btrfs_inode_item` at one that omitted
`block_group`, and its own fixtures agreed with every one of them; a
`mkfs.btrfs` volume is what showed it.  The judges exist because a format is
proved by the tool that owns it, and ext4's found the driver allocating a
block that already held somebody's data and writing `i_blocks` as zero.

## What the second CPU is allowed to do

The first attempt gave the started hart its own timer and nothing else, and it
produced two faults far from their cause: a store page fault inside the device
tree, and a store to address three.  What was missing was not a lock.  It was
three things the hart had never been given, each a register the firmware leaves
alone:

- **`satp`.**  The page table is installed on the hart that builds it.  A
  started hart is entered with `satp` clear, so it ran untranslated while the
  boot hart ran through a table.  The addresses still resolve, because the
  kernel is identity mapped, which is exactly what made the omission invisible:
  what would not have held is every permission the table encodes.
- **A deadline.**  Arming the timer is a firmware call, and the firmware keeps
  one deadline per hart.  The boot hart arming its own left the started hart
  with a line enabled and nothing to fire it.
- **`SIE`.**  The firmware enters a started hart with supervisor interrupts
  masked, and nothing had set them.

There was a smaller defect on the way, and it is the one that made the first
version confusing: the started hart wrote its own slot index into `tp`, and slot
zero is the boot CPU's, so the first started hart read as the CPU that owns the
scheduler, and it ran `wake_expired` while the boot hart was still building the
scheduler.  Slots are now one past the index among started harts, and the boot
hart writes its own zero at entry rather than trusting what firmware left in
the register.

## The line the trap entry draws

The gate that stopped a second hart was a single `return` at the top of the
dispatch: a CPU that was not the boot CPU acknowledged its software line and
returned before the sink.  Removing it was safe because the split it stood in
for already exists further in, on state that says what it means:

- `interrupts::handle` counts the tick on whichever CPU took it and re-arms
  that CPU's own clock, then returns early for any CPU that is not the
  scheduler's owner.
- `scheduler::preempt` refuses a frame that is not a program's, and a CPU that
  never enters U-mode never holds one.

So a started hart takes its clock and its inter-processor interrupt, hands both
to the sink, and touches no task.  What it must not do is claim an external
source: the `Plic` the boot installed carries the boot hart's context, so a
claim through it from another hart completes a source nobody finishes.  That
line stays disabled on a started hart, and if a machine ever enables it the
dispatch says so rather than claiming through the wrong context.

The boot proves the whole path rather than describing it.  After the started
hart records that it is online, the boot hart sends one inter-processor
interrupt through the firmware and waits, bounded, for the count:

    protofire: cpus online = 2
    protofire: ipi to 1 other cpu(s), taken
    protofire: cpu 0 id 0, scheduler owner, 5 tick(s)
    protofire: cpu 1 id 1, ticking, 1 ipi(s), 756 tick(s)

The counts are the evidence the start alone cannot give: a hart that stored its
flag and then stopped prints `not taken` and a tick count of zero.  A taken IPI
means the firmware delivered, `stvec` was where this hart reads it, the trap
entry built a frame on this hart's own stack, and the kernel's handler ran far
enough to count.

## Releasing an exited program's pages

`scheduler::reap` existed and had **no callers** for as long as it existed,
which meant every exit leaked its two image frames, its stack and its page
tables for the length of the boot.  Four programs is small enough that the leak
was invisible, and a program that forked twice would have found the pool
smaller than it was.

The first version of the fix released a task's space at the exit that finished
it, on the argument that the switch that leaves a task clears its slot, so no
CPU is running it.  That argument is wrong, and the boot showed it: **186 page
faults at `0x8080000030`, program 2's stack, in six boots of eight.**  Clearing
the slot is not leaving the root.  The CPU that finds no next task keeps the
finished program's table in its register while it waits, and it can be in its
own trap path with the scheduler's lock not held, so a reaper on the other CPU
sees "no CPU holds this task" and frees a table the first CPU is still walking.

A per-CPU record of the installed root made it worse rather than better: the
window between the record and the register write decides whether a frame is
freed under a live walk, and records written on both sides of that window
produced the same faults at the same address in the same six boots of eight.

So the release is **deferred to the one moment the machine is quiescent**:
every task is `Finished`, and no CPU can still be walking one of those tables.
A finished task's pages are not needed for it to stay finished, so holding them
costs nothing, and the race is removed rather than narrowed.  The pool goes
from 131072 frames free at boot to 131068 after four programs' spaces come back,
and the line is required on all four boot images.

The wait for that quiescence is bounded, and a boot that gives up says so on
the line after the report rather than ending silently.  What a machine has to
do for a CPU to *reach* the point of recording that it stopped is a property of
its interrupt controller, and `docs/status.md` carries that per machine.

## How a crate arrives

1. It moves in with its tests, and `cargo test -p <crate>` runs them on the
   host.
2. Its layer is argued in `scripts/layering.txt` before it is added to the
   workspace; a crate with no layer is the one crate nobody checks.
3. Its test count is recorded in `scripts/crate-tests-baseline.txt`, which is a
   ratchet: the count may rise freely and may not fall.
4. `docs/architecture.md` gains a paragraph if the crate's placement was a
   decision.

A filesystem has one more condition, and it is the user's: it arrives only
after a mount has been verified on a machine.

## What it takes to run on more than two CPUs

### Two to four: constants, and one gate

`MAX_CPUS` in `kernel/src/per_cpu.rs` is what the per-CPU arrays are sized
from; it derives from the machine's own `MAX_SECONDARY_HARTS` rather than being
written a second time.  Raising it is a constant and a boot that starts more
cores, and, on aarch64, one slice of kernel stack per core, which
`kernel_stack_reservation` computes from the same cap.

### Past eight: the hart list, and the interrupt mask

The slot table and the per-CPU records scale with the constant.  What does not
is anything that names a CPU in a **bitmask**: a `GICD_SGIR` target list has
eight bits, and past that a machine needs the affinity-routed interface rather
than the list.

### The real threshold: one scheduler, one lock

Every entry takes one global lock.  A task is not pinned to a CPU: nothing says
where it may run, so the lock is what keeps two CPUs from being handed one
task, and placement is `next_runnable`'s rule, a task the asking CPU last ran,
then a task no CPU has run, then a steal from another CPU.

A per-CPU queue is the shape that would shard that contention, and the cost it
would remove was measured before deciding against it: two rotation scans over
four tasks look at five to seven candidates per placement, which is two linear
passes over an array that fits in a cache line.  Sharding moves that cost and
adds a steal path between queues, which is the same mechanism one indirection
further from the decision.  `docs/status.md` carries the six boots and the
counts.  What would change the arithmetic is many more runnable tasks than
CPUs, and nothing here has that.

The placement rule's own measurement is in `docs/status.md` too: six boots of
the same image read 6, 9, 9, 7, 7 and 16 migrations before the rule and 1, 1,
2, 3, 3 and 3 after it.  A rule that refused the steal would take that to zero
and leave a core idle with work in the queue, which is why the steal stays.
