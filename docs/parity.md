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
tree it replaced.  The old tree's modules this one has no counterpart for are
named in `scripts/check-absent-list.sh`; the three documents split the question
by what the answer is *for*: this page is why the shape is what it is, the
roadmap is what is missing, and the census is what each machine does.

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
block that already held somebody's data and writing `i_blocks` as zero.  The
ext4 judge also runs the driver on 4 KiB volumes carrying `metadata_csum`,
`64bit` and extent-mapped, hash-indexed directories, with and without
`flex_bg`, and requires `e2fsck -fn` to accept what the driver wrote back.
The btrfs judge asks `mkfs.btrfs` for `-O ^block-group-tree`, because
btrfs-progs 6.19 turned that feature on by default while the driver does not
read the separate block-group tree; the volume under test is the layout the
driver reads and writes.

