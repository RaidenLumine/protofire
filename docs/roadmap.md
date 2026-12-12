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

| level | subject | state |
|---|---|---|
| 1 | memory | **done** |
| 2 | the filesystem interface | **done** |
| 3 | the process model | **done** |
| 4 | time and randomness | **done** |
| 5 | the network | **done** |
| 6 | the filesystems | **done**: all ten formats moved, all ten write; the four that were readers write in the scopes [RFC 0009](rfcs/0009-let-erofs-write-on-the-volumes-it-can-read.md) through [RFC 0017](rfcs/0017-let-the-volume-a-boot-builds-take-a-write.md) decided, and Btrfs's whole project closed |
| 7 | the drivers | **done but for two placeholders** (VIRGL has no machine to prove; `e1000` and `sound` are reserved, not blocked) |
| 7.5 | the defects a contributor found | **done**, every one closed with a test that fails without the fix |
| 8 | the mechanisms the numbers name | **done but for two rows**: introspection seven of nine per [RFC 0007](rfcs/0007-give-the-kernel-a-log-ring-and-a-call-that-reads-it.md), io_uring refused; the remaining refusals are named under "Decisions not to" |
| 9 | the programs | **done** |
| 10 | the device model | **done for this tree**: a handle opens, submits and moves per [RFC 0005](rfcs/0005-let-a-program-give-a-handle-to-another-process.md), the boot's block device is behind the trait per [RFC 0006](rfcs/0006-put-a-device-behind-the-service-trait.md), and the narrowing both named is [RFC 0008](rfcs/0008-narrow-a-handle-before-it-is-given-away.md) |

The one line to read if reading one line: **every level is done, nothing in
them is left to build, and the two rows Level 8 still shows are decisions not
to**.  `Ptrace` needs a debugger interface, `Seccomp` a filter, and io_uring a
second way to do what every call above already does; the rest of the refusals
are a hardware interface this tree has no machine for and a package format it
does not have.  The last piece of work these levels named -- Btrfs's checksum
tree -- closed through RFC 0013 to RFC 0017: the update, the allocator, the
four-leaf transaction, a `write` that serves it, and a boot that builds a
writable volume, mounts it at `/btrfs`, writes through it and reads the write
back.

**That is the levels, and it is not the whole of the old tree.**  What this
tree does not have is a second question with a different answer, and it is
answered in [Not in this tree](#not-in-this-tree): about forty modules the
old kernel carried that this one has no counterpart for, grouped by what they
do, sized, and each with the reason it is absent rather than owed.  A reader
who takes "every level is done" for "the old kernel is fully migrated" has
read one sentence too few, which is why the two answers are stated apart.

A third answer follows from the same distinction: some questions are not
asked until the reproduction is over, because until then a format or a
mechanism is being brought over rather than chosen.  [After the
reproduction](#after-the-reproduction) keeps those.  It held one, which of the
ten formats a machine would actually have to read, and that one is answered:
all ten stay.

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

## What exists

The inventory, by what a crate is for.  **No line counts here**: a table of
sizes maintained by hand is wrong within a month, and this one was.  Two
commands answer what it used to:

```sh
sh scripts/check-crate-tests.sh            # every crate, its tests
sh scripts/check-layering.sh               # the crates and their layers
find . -name '*.rs' -not -path './target/*' -not -path './vendor/*' \
  | xargs cat | wc -l                      # the tree's size in lines
```

The tree's size is the third command's answer, which is why none is written
here: the paragraph above says a hand-maintained count is wrong within a month,
and this sentence carried one that was.  The crate count is the stable half,
which `check-crate-tests.sh` states and holds still; it is not copied here for
the same reason.  Its number and the third command's differ because the census
walks each crate's directory and so counts the three machine crates twice,
inside `arch/` and on their own.

### The foundation

| crate | what it is |
|---|---|
| `cell` | a `Sync`-capable `UnsafeCell` |
| `profiler` | operation counters, compiled out when off |
| `unicode` | character conversion and normalisation |
| `rights` | two constants a handle carries; the descriptor table and `ServiceSubmit` read them (RFC 0008) |
| `audit` | an audit record and its ring |
| `abi` | error codes, the syscall numbers, the wire records, boot information |

### Tools a host can test

| crate | what it is |
|---|---|
| `crypto` | SHA-256/512, CRC, ChaCha20, Poly1305, AES, GCM, XTS, HMAC, HKDF, PBKDF2, X25519, ECDSA, RSA |
| `fdt` | the flattened device tree |
| `paging` | a page table and the arithmetic that walks one |
| `irq` | the handler table |
| `ipc` | the pipe's ring buffer |
| `power` | a frequency governor |
| `async_io` | the request/completion model and the trait a service implements; the service table and the block service use it, and the poll driver is `driver::Poller` with the tick as its kernel instance, see `docs/async_io.md` |
| `user_abi` | the ring-3 side of the ABI: the numbering, one call gate per machine, the wrappers |

### The machines

| crate | what it is |
|---|---|
| `arch_x86_64`, `arch_aarch64`, `arch_riscv64` | three real ports: boot, traps, timers, SMP, ring 3 |
| `arch` | the route between them |
| `block` | `BlockDevice` and `QueuedBlockDevice` |
| `memory` | the frame pool and the region pools |

### The subsystems

| crate | what it is |
|---|---|
| `pci` | ECAM and ports, capability walks, BARs, MSI-X |
| `sync` | a spinlock that masks interrupts |
| `syscall` | numbering, the call context, the validators |
| `security` | the MAC policy: rules, types, denials |
| `virtio_core` | queue, feature negotiation, the PCI modern transport |
| `fs` | the VFS, PyroFS, tmpfs, the ten Level 6 formats, and the Btrfs formatter a boot builds its `/btrfs` volume with |
| `virtio_block` | the block driver |
| `virtio_net` | the network card: two queues, ARP in and out |
| `net` | the protocol stack: Ethernet, ARP, IPv4 and IPv6, ICMP, UDP, TCP, DNS, TLS, X.509, IPsec, DCCP, the packet filter and multicast forwarding |
| `kernel/src/service/table.rs` | a boot-written, frozen table from a name to a service; the clock and the block service are installed in it, and `ServiceOpen`, `ServiceSubmit`, `SendHandle`, `ReceiveHandle` and `ServiceSubmitBytes` reach it from ring 3 |
| `allocator` | the TLSF heap |
| `hda` | the Intel HDA wire format: BAR0's registers, the verb layout a codec answers, the format word, the BDL descriptor and the ring arithmetic; the controller that drives it is `kernel/src/hda.rs`, and every boot plays a tone through it |
| `sound` | **an empty placeholder still**: the audio *subsystem* above a driver, which HDA needed no part of.  Filling it is a program-facing interface, not a driver |
| `e1000` | **an empty placeholder**: a card this tree does not boot with, so no gate could exercise a driver for it |
| `virt` | a header and no code: which half of the guest/host question comes first, and why neither is written |

### The kernel and the image

| crate / tool | what it is |
|---|---|
| `kernel` | boot, scheduler, processes, COW, pipes, the address space, the syscall registry, device discovery |
| `bootloader` | the image entry: one symbol, a panic handler, and `kernel_main` |
| `init` | the first program: the filesystem interface, memory, spawn, signals, the clock, the two records, and the declaration that starts the supervisor |
| `shell` | the second program: a command loop over the console, with quoting, both redirections, a pipe, history, an environment and a prompt |
| `service_manager` | the supervisor: starts the service `init` declares, answers its announcement, restarts it under a bounded policy, and gives up on the record |
| `xtask` | the build and the gate |
| `rag` | the hybrid code-search tool under `tools/rag` (Python; not a crate) |

---

## What is missing

One rule decides what belongs here: **a gap is work, a refusal is a decision,
and an absence is neither**.  The three are kept apart because they are acted
on differently: work is scheduled, a decision is revisited only by a new RFC
that argues against the old one, and an absence is a fact a reader should know
before assuming the tree is complete.

### Work owed

**No level owes work.**  Ten levels, all done; the last item was threads, and
it landed.  The table at the top says every level is complete, and
[Not in this tree](#not-in-this-tree) is the other answer to a different
question: what the old tree carried and this one does not, in four groups,
none of which any level names.  The levels being done is not the same as the
tree being defect-free: seven defects were found by reading the kernel, an
eighth by asking what a gate actually asserted, and all eight are fixed.
[Open defects](#open-defects) is where they are recorded.

**The one item that was work and no level named is closed.**  The device
lifecycle -- a stick plugged in after the boot, and what happens to it -- is
[below](#the-device-lifecycle-which-no-level-names).  It was the one item here
that was neither a level's remainder nor the old tree's absence, because the
namespace half of it had never been decided.
[RFC 0020](rfcs/0020-mount-a-volume-the-machine-found-after-it-booted.md) took
the decision and the tree serves it, so what remains below is the record of
what it decided rather than a schedule.

- **Threads.**  [RFC 0018](rfcs/0018-let-a-process-have-a-second-thread.md) is
  **Implemented**: `ThreadSpawn` starts a second task in the caller's process,
  the two numbers it introduces split what a process owns from what a thread
  owns, and the boot proves on all three machines that a spawned thread
  outlives the process's main thread and still reads the page they shared.  The
  attempt the RFC records had moved the address space into a per-process table
  and broken aarch64; the shape that landed keeps the space in the one task
  that holds it, which is why it is the one the RFC now describes.

**The list that used to sit beside it is closed.**  Btrfs's checksum tree was
the one subsystem this page called outstanding, and it closed across five
RFCs: 0013's checksum update, 0014's allocator, the four-leaf transaction,
0015's `write` that serves it, and 0016's formatter, with 0017 making the
volume a boot mounts writable.  The defects a contributor found are closed too,
and so is the last Open item `docs/status.md` carried, that nothing here ran a
program the tree did not build: `init` now builds six hostile images at run
time and each is refused for the reason it is malformed.

**What that leaves is not work.**  A reader who wants the next thing to build
is asking a question this page answers in two parts: the levels are not a
backlog with items left in them, they are finished, and what remains of the old
tree is the modules this tree has no counterpart for, which [Not in this
tree](#not-in-this-tree) states with what each would take.  The device
lifecycle below used to be the exception and is not one now: RFC 0020 decided
it and the tree serves the decision.

### The device lifecycle, which no level names

**This section is closed.  It is not a level, because no level was ever asking
for it, and it is not in [Not in this tree](#not-in-this-tree), because the old
tree did not do it either.**

It split in two, and both halves work: **a stick plugged in after the boot is
seen, driven, probed, listed and mounted, and a removal takes the mount before
it takes the slot.**  The namespace half was undecided when this section was
written, and [RFC 0020](rfcs/0020-mount-a-volume-the-machine-found-after-it-booted.md)
answered it: the kernel probes and mounts on the connection.

#### What works, with the line that says so

- **Hotplug is bidirectional, and it covers hubs.**
  `kernel/src/xhci/`'s `handle_port_status_change` reads `PORTSC`'s connect
  status change bit both ways.  A connection resets the port, enables a slot,
  addresses the device and classifies it as HID keyboard, HID mouse or mass
  storage.  A disconnection finds the slot by its route and calls
  `release_subtree`, which disables the slot and frees the device context, the
  endpoint rings and the `DCBAA` entry.  A hub reports its own ports and the
  same two paths run behind it.
- **A removed stick leaves the list.**  `block_devices::remove` compacts the
  entries after the one it takes out, so `count()` and `get(index)` still agree;
  a hole would make them disagree and a program walking the list would read a
  device that is not there.  Wired into `release_slot`, which is why a pulled
  stick's row goes with it.  Evidence:
  `[usbmsd] its block device row went with the slot`, from a real QMP unplug.
- **A re-inserted stick comes back whole, geometry included.**
  `usb_msd::register_msd` clears the probe's guard on every enumeration, and
  `deferred::run` runs the probe from a context where the controller's lock is
  free.  The flag that carries the request (`MSD_NEEDS_PROBE`) is set by
  `xhci_poll` and read outside it; see [why it cannot run where the events
  are](#why-the-probe-cannot-run-where-the-events-are).
- **A re-inserted keyboard arms its read again.**  The line
  `[xhci  ] HID keyboard ready` is written once per enumeration, so a second
  one is the only thing that can say a pulled keyboard is not a keyboard the
  machine keeps forever without hearing.
- **The volume on the stick is mounted, read and unmounted.**  The format is
  read from the volume's own bytes by `fs::identify::identify_device`, the
  filesystem is opened by `fs::volume::open`, and the mount point is chosen
  from what the namespace already holds.  The file the host put on the stick
  reads back through the mount table, and the mount goes with the slot before
  the block-device row does.  Evidence:
  `[usbmsd] fat32 volume mounted at /dev/media/0`,
  `[usbmsd] /dev/media/0/STICK.TXT reads back from the stick`, and
  `[usbmsd] the mount at /dev/media/0 went with the slot`.

All six are proved by `cargo xtask hotplug`, which boots a machine, takes the
stick and the keyboard off the bus through QMP, puts both back, and asserts
those lines.  The mount and the read-back are asserted by `check` as well,
because a stick the boot itself found is mounted too: the device is new to the
namespace even when it is not new to the machine.  It is its own boot rather than a step of `check`, because a
removal during a boot compacts the block-device list under the programs that
already read it, and because waiting for the boot to finish leaves a halted
machine with no tick to drain the controller's event ring.  See
[why the check has a boot of its own](#why-the-hotplug-check-has-its-own-boot).

#### Why the probe cannot run where the events are

It cannot run inside `handle_port_status_change`.  That function is reached
from `xhci_poll`, which holds the controller's lock, and every SCSI transfer
the probe makes takes that same lock through `with_controller`.  `spin::Mutex`
is not reentrant, so a probe called from the drain locks the CPU against
itself; a build that did it stopped the boot inside `probe_geometry` with the
log ending at the call.

Deferring it to just after `xhci_poll` releases the lock is not enough either:
the bulk transfer needs the controller's own event ring drained, and the
consumer of that ring is the `xhci_poll` whose call frame is still on the
stack.

What works is the shape the tick already uses for its device polls: the poll
**sets an atomic flag** and `deferred::run` performs the work in a program
context.  The flag is outside that module's `PENDING` guard for the reason the
write-back is: "a device has news" and "a device needs finishing" are different
questions.

#### Why the hotplug check has its own boot

Three placements were measured and each failed a different way.  Unplugging
after the boot's device-list line moves the descriptor a program reports
(`fcntl ... descriptor 6` became `descriptor 0`), because the removal compacts
the list under a program that already read it.  Unplugging after the fcntl
exercise lengthens the boot past its sixty-second window one run in seven,
because the probe is a SCSI exchange.  Unplugging after the machine's last line
reports nothing at all, because a halted machine has no tick left.

So `xtask hotplug` is its own command with its own budget, and `check` carries
none of it.

#### What the namespace half now does

**The namespace half works too, and this section used to say it was undecided.**
The three items below were written as "what is not done" until
[RFC 0020](rfcs/0020-mount-a-volume-the-machine-found-after-it-booted.md) was
served; they are the record of what that decision bought, and each carries the
line that shows it.

- **A volume that appeared is identified and mounted, and a removal unmounts
  it first.**  `fs::identify::identify_device` answers the format from the
  volume's own bytes, `fs::volume::open` opens a device as that format, and
  `kernel/src/usb_msd.rs`'s `mount_what_arrived` mounts it under
  `/dev/media/<n>` with the number taken from `MountTable::free_mount_point`.
  The removal unmounts **before** the block-device row leaves, so a path never
  outlives the slot behind it.  Evidence:
  `[usbmsd] fat32 volume mounted at /dev/media/0`,
  `[usbmsd] /dev/media/0/STICK.TXT reads back from the stick`, and
  `[usbmsd] the mount at /dev/media/0 went with the slot`, the first and last
  asserted in the order they must happen.  The stick the machine boots with is
  mounted too: the device is new to the namespace even when it is not new to
  the machine.
- **A user could not see the mounted namespace, and now can.**
  `MountTable::read_dir` merges the mounts under a path into that path's
  listing: the directory's own entries first, then one directory entry per
  mount whose parent is exactly there, with a mount's name shadowing a real
  entry of the same name.  The syscall's directory read goes through the table
  rather than through the filesystem, because a filesystem answers for paths
  under its own root and cannot see a mount at one of its children.
  Before it, `ls /` printed the boot volume's own files and nothing else while
  seven filesystems answered paths below `/`; a mount was reachable by path and
  invisible to a listing.  The evidence is
  `protofire: the root's listing carries its mounts`, a program walking `/` and
  meeting `/dev`, `/proc`, `/service` and `/tmp` there, required on all four
  machine builds.  A directory read of a path this table does not own still
  answers `NotFound`, and a mount's own directory lists its children the same
  way, so the merge is what a listing always was at every level.
- **`set_device_publisher` has no caller, and that is an answered question,
  not a gap.**  It is `devices/block`'s slot for "hand a found device to
  whoever owns the device map", and `usb_msd`'s `publish_device` does return
  `false` on every boot because nothing installs a sink.  What this tree has
  instead is the mount itself: `mount_what_arrived` takes the device it just
  probed and mounts the volume on it, so the device never has to be handed to
  a map to be used.  `kernel/src/block_devices.rs`'s header states the other
  half -- `ListBlockDevices` answers in bus order from a list the boot fills,
  which is a different question from "who owns this device".  The slot stays
  because a second consumer of a found device would want it; the absence of a
  caller is the absence of that consumer, not of the mount.

#### What the old tree had, and why "migrating" is the wrong word

The old tree had three storage zones on the disk -- `/system` read-only,
`/apps` writable and executable, `/data` for user data -- and mounted each as a
volume.  It did **not** auto-mount a hotplugged stick either: it registered the
device in a map keyed by name and left mounting to a caller.

So neither the namespace layout nor the auto-mount is a module this tree failed
to carry.  They are decisions.

**The layout is decided, and its semantics are in the tree.**
`fs/src/layout.rs` names the seven subtrees -- `/system`, `/apps`, `/data`,
`/tmp`, `/dev`, `/proc`, `/service` -- with the flags each one carries, and the boot's programs live under `/system/bin`.  The kernel's write
check asks two questions, both of them this layout's: the path's zone
(`Zone::refuses_write`, host-testable) and the mount's flags.  `/system` refuses
a create on every machine, and the boot's evidence is
`protofire: /system refuses a create and answers a read`.

What is **not** decided, and what this section used to call "the decision", is
the storage behind the zones: `/system` and `/apps` are directories in the boot
volume today, not partitions of their own.  That is what makes the semantics
shippable before the disk is repartitioned, and it is why the rules are stated
by **path** rather than by mount.

**Removable media is `/dev/media`, and it is not a subtree.**  A stick is a
device, so where its volume is mounted is a fact about the device: `/dev` lists
a `media` directory, the boot mounts a scratch volume there so the name has a
real parent, and a stick's own volume is numbered under it.  Linux's top-level
`/media` exists because its namespace is not partitioned by who owns a path;
this one is, and an eighth subtree owned by neither the kernel nor the user's
data would be a name with no answer to "who owns it".

**What the layout names and what each subtree actually holds.**  A name with no
content behind it is the same defect one level down as a mount nobody can list,
so the difference is stated rather than left to look built:

| subtree | in the tree | named and absent |
|---|---|---|
| `/system` | `bin/` with the boot's three programs | `rc.d/`, `trusted-keys/`, `lib/`, `etc/`, `/system/dev`, `/system/logs` |
| `/apps` | the directory, made by the boot | every application, and the install path that would write them |
| `/data` | a PyroFS volume on the NVMe machine | `etc/`, `users/`, `var/log` |
| `/tmp` | the tmpfs, on every machine | nothing |
| `/dev` | the device facts and `/dev/media` | openable nodes (`vda`, `tty0`) and the `attr/` view |
| `/proc` | `version`, `uptime`, `mounts`, `processes` | `self`, `1/`, `cpuinfo`, `meminfo`, and `fd/` |
| `/service` | one directory per installed service | `local/`, `bus/`, `registry/` |

The right-hand column is the old tree's content for the subtrees it had, and
two entries are not porting work at all.  `bus/` is a distributed bus this tree
has no mechanism for: it is a program's job (`apps/distributed_bus` in the old
tree), not a kernel view, and nothing here says it should be one.  And an
openable `/dev/vda` needs a device model -- a `VNode` here is bytes in an
address space, with no dispatch table to turn one into a character device --
which `kernel/src/devfs.rs` states as the reason it serves the read-only half.

`/system/dev` and `/system/logs` are worth their own sentence because they look
like the layout and are not: the old tree mounted the virtual-device view and
the kernel log **inside** `/system`, and this tree mounts the device facts at
`/dev`.  Two names for one thing is a decision, and this tree's is `/dev`:
`/dev` is a subtree in the seven, so the view belongs at its root rather than
under a subtree that `/dev` already describes.

#### The decision that was taken, and the one thing left in it

**Nothing in this section is owed by a level and nothing blocks one.**

**Done, and each with its evidence:** the list became a set; a removal takes
its row; the probe runs from a context where it may; the keyboard re-arms.  All
four are `cargo xtask hotplug`'s assertions.

**Decided and served: the kernel probes and mounts on the connection.**
[RFC 0020](rfcs/0020-mount-a-volume-the-machine-found-after-it-booted.md) is
Accepted, and it chose the first of the three shapes this section used to list
without choosing between.  The reason is the one that section already had:
`Mount` (`kernel/src/process/mount.rs`) deliberately takes a filesystem type
and not a device path, because a caller naming a device would be naming a disk
the kernel has not probed.  Keeping that shape and putting the policy where
every other mount in this tree lives is what the RFC did.

The other two shapes are recorded as refused rather than unconsidered.
`Mount` growing a device-path form is the reversal the module header argues
against, and a program driving it needs a way to name a device as a volume,
which is the map this tree does not have and does not need while the kernel is
the one that probes.

What the RFC added to the tree, so a reader can find it: `fs::identify`'s
`identify_device` (a pure function over a device, which is why the format
detection is host-testable), `fs::volume::open`, `MountTable::free_mount_point`,
and `mount_what_arrived` in `kernel/src/usb_msd.rs`.

**The visibility problem is answered too, and it came first for a reason.**
A mount point nobody can list is a mount nobody can find.
`MountTable::read_dir` merges the mounts under a path into that path's
listing, so `ls /` meets `/dev`, `/proc`, `/service` and `/tmp`, and a stick's
volume appears under `/dev/media` the same way.  The evidence is
`protofire: the root's listing carries its mounts`, required on all four
machine builds.

**The scope question is answered: the driver carries more than one stick.**
`MSD_DEVICE` was a single `Option<MsdDevice>` -- one slot, one set of endpoints,
one tag -- so a second stick's registration **overwrote** the first and the
first stick's mount then pointed at endpoints the controller no longer held.
`MOUNTED_AT` was one entry for the same reason, and its comment said so.  Both
are maps keyed by the xHCI slot now: `MSD_DEVICES` holds a record per slot,
`UsbMsdBlockDevice` carries the slot whose endpoints and tag counter its
transfers name, `bulk_send`/`bulk_recv` are told which slot to submit to
instead of reading a controller field, and `MOUNTED_AT` maps a slot to the
path its volume took.  A removal names its slot, so it unmounts the mount that
belongs to the stick that left rather than whichever it found first.

Three dead things went with it: `msd_slot` and `msd_endpoints` were controller
fields nothing read once the transfers named their own slot, and a device
record that outlived its endpoints is a disk a listing shows and no transfer
reaches -- so the slot release now drops the record too.

**What that refactor left behind, and what closing it took.**  The map was the
half a boot could not check, because every machine this tree boots carries one
stick in one slot.  Two things stayed wrong in the naming, and both reach
`block_devices::remove`, which matches a row **by name**:

- `device_name` held eight entries and a fallback, so every slot from nine up
  answered `usb-msd` -- the same string as slot one.  `xhci::MAX_SLOTS` is 64
  and the controller hands slot numbers out as enumeration goes, so a machine
  with a hub reaches that range.  A removal on such a slot took slot one's row,
  and `ListBlockDevices` could not tell two sticks apart.  The table now has one
  entry per assignable slot, sized from `xhci::MAX_SLOTS` rather than from a
  literal beside it.
- The mount recorded `DEVICE_NAME`, the constant, where it should have recorded
  the slot's own name.  `MountTable` keeps that string and `ListMounts` answers
  it, so two sticks were two mounts with one device between them.

Four host tests hold the property a boot cannot: that no two assignable slots
answer the same name, that slot one still answers the name it had before the
table existed, that the table reaches the last slot `enable_slot` will assign,
and that a number past the table still answers a name rather than an empty
string.  Mutation-tested: cutting the table back to the eight entries it had
fails two of them by name.

### Open defects

**None.**  The last one was a child's `Close` of an inherited number reaching
its parent's slot.  RFC 0022 decided that a number belongs to a process, and
the registry now translates every number through a per-pid table; `init`
closes the copy and still writes through the parent's number, which that
step's required line proves on all four machines.  The sixteen an outside
audit found beside it are fixed and recorded in `docs/status.md` too.

Of the ones before those, four were found by reading the kernel after the synthetic
filesystems landed, two more by reading the multi-stick refactor's own edges,
a seventh in the HID scancode table, and an eighth by asking what a gate
actually asserted; all eight are fixed.  A defect is not
a level and not
an absence, so it was never work this page scheduled nor a group under
[Not in this tree](#not-in-this-tree); it is a claim in the tree that was not
true, and this section existed to say so.  `docs/status.md`'s [The three defects
that were open](status.md#the-three-defects-that-were-open) carries the code
paths, the shapes the fixes took, and what each measurement showed, and its
`/proc/mounts` entry under Fixed carries the fourth.  The fifth and sixth are
[above](#the-device-lifecycle-which-no-level-names), in the device lifecycle's
own record, because both are about the names a slot's device answers to rather
than about a lock or an interrupt.  The seventh is under the xHCI section of
`docs/status.md`, beside the line that proves the keyboard path, and the eighth
is under its pipe entry.

- **The `/proc/mounts` deadlock.**  A synthetic filesystem's node asked the
  registry for the mount table, and the registry's lock was already held.  Fixed
  by giving the view a weak edge to the table it was mounted in.
- **Two slots answering one device name, and a mount recording the constant.**
  Both after the multi-stick refactor, and both reachable only past the eight
  slots the name table covered.  Fixed by sizing the table from
  `xhci::MAX_SLOTS` and by recording the slot's name in the mount.
- **Left and right arrow exchanged in the HID to PS/2 table.**  A horizontal
  arrow moved the shell's history the wrong way; up and down were right, and
  the gate types no horizontal arrow, so every boot passed.  Fixed by the
  specification's two codes, and the whole table is now host-tested.
- **The pipe's payload, which x86 read from one word too far up.**  The gate
  required the wake and never the bytes, so a writer that sent four zero bytes
  passed.  It did: x86's writer read `[rsp + 16]` where the boot leaves the
  payload at `[rsp + 8]`, and the other two machines were right.  Fixed by the
  offset and by a line that names the bytes the reader got back.
- **The registry's lock and the scheduler's.**  Fixed by taking the three
  registry calls **before** the scheduler's lock rather than inside it, and by
  writing the order down at both locks.
- **The timer interrupt's device work.**  Fixed by moving the two allocating
  device polls to `kernel/src/deferred.rs`, which the tick asks and program
  context performs.
- **The block cache's write-back had no driver.**  Its module comment named a
  scheduler call and a `fs::sync_global_caches_aged` that did not exist.  Fixed
  by `kernel/src/maintenance.rs`, reached from `deferred::run`.

The four are not equally proved, and the difference is worth stating
rather than averaging: `/proc/mounts` is the one a boot can catch, and only because
the same change gave `/bin/init` a read of the file -- restoring the old node
now stops the boot at that read, which is a regression test rather than how
the defect was found.  The timer interrupt's fix is caught by removing the
drain and watching boots fail, which proves the mechanism's absence and not
the original shape, since putting the two polls back in the tick leaves every
boot green.  The lock order and the write-back are caught by nothing a boot
does.  Those two are the kind a reader has to be told about, which is why the
paragraph that tells them is the fix's own comment.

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

### Not in this tree

**415K of the old tree, in four groups, and none of it is owed.**  This is the
answer to a question "every level is done" invites and does not give: the
levels are complete, and they were never the whole of `../protofire`.  What
follows is measured -- each size is the old module's own bytes, and "absent"
means a search of this tree finds no implementation, not that the name is
spelled differently.  That search is a gate now rather than a promise:
`scripts/check-absent-list.sh` reads the module names out of the command below
and refuses the run when any of them is implemented here, so a group cannot go
stale the way `layout` did -- it sat in the storage total for nine months after
`fs/src/layout.rs` reproduced it.  The check is one-directional on purpose: a
tree that grows something this list does not name is the tree doing more, which
needs no entry.

They are not a backlog, and the difference matters: work is scheduled, and
nothing here is scheduled.  **The numbers are the command's, not this page's.**
The command at the end of this section prints them, and it is the authority:
a total written by hand has been wrong twice, once when a group's modules were
counted from the wrong glob and once when a module that left the list was
subtracted incompletely.  What this paragraph states is the rule the command
applies, not the four numbers.

**Four modules have left this list**, and they are the reason its size moved:
`procfs`, `servicefs` and `devfs` are mounted on every boot now, under
`kernel/src/`, and `docs/status.md` carries the lines that prove it.  `devfs`
left as its **read-only half** -- a device's facts as files, not an openable
node -- and the difference is stated where the filesystem is described.  They
were 75K of the 145K that the storage-adjacent and kernel-services rows used to
carry.  The fourth is Intel HDA audio, whose three old modules -- the
controller, its protocol half, and the stand-in a machine without a controller
answered under -- became `drivers/audio/hda` and `kernel/src/hda.rs`; the whole
66,568 bytes left the drivers row, not the 64,831 of the two files that look
like the driver.  The third file is the mistake this section's numbers have
made once already.

**One module is counted in no group, and that is deliberate.**
The old tree's `maintenance.rs` is 16,804 bytes covering three jobs: the block
cache's write-back, which is here as `kernel/src/maintenance.rs`; audit
persistence, which `libs/audit` says in its own header it deliberately does not
do; and the network stack's periodic pass, which this tree covers from a
different path (`kernel/src/net/core.rs`'s pump, not a kernel thread).  Two of
the three have a home in this tree and one does not, and no single byte count
can say how much of the file is owed.  So it is named here and summed nowhere.

#### The four groups

| group | size | what it is |
|---|---|---|
| storage-adjacent machinery | **121,721** | installer, LUKS2 and the crypto device it opens, and the A/B system image |
| network long tail | **224,528** | SCTP, multipath routing, WireGuard, PPP and PPPoE, mDNS, NTP, the network profiler |
| kernel services | **44,047** | an OOM killer, NMI, softirqs, CPU topology, a heartbeat, a workload generator, a perf-baseline harness |
| drivers | **34,985** | the standalone keyboard and mouse drivers the old tree had before its USB input path |

The sizes are bytes rather than a rounded `K` because a rounded figure is the
one a reader cannot check: `121,721` is `wc -c` on five named files, and `119K`
is a division this page did.  The command below prints all four and their sum.

**Storage-adjacent machinery** (old `fs/`).  An installer (51K) that adds this
kernel's zones to a disk whose partition table another tool wrote, LUKS2 (30K)
with the crypto device it opens (7K), the A/B system image (25K) that commits
and switches a read-only `/system` slot, and the installer's arithmetic for
where a write lands (4K).  This tree formats the two
volumes a boot needs, PyroFS and Btrfs, and mounts them; what it has nothing
of is a machine's **disk** as a thing with an owner, a table somebody else
wrote, and a running system on it.

The zone layout used to be counted here and is not any more.  It was 9,621
bytes of the old tree's own layout module, and `scripts/check-absent-list.sh`
refused the group because this tree has an `fs/src/layout.rs` of its own: the
seven subtrees, their flags and their case rules, decided in commit
`f34fed95` and argued in the section above.  It is a reproduction rather than
the old module carried across, which is the distinction this page's own
[absence rule](#not-in-this-tree) turns on, and leaving it in the total made
the page claim a capability was missing while the tree ran it.  The partition table used to be on this
list and left it: `fs/src/partition.rs` reads an MBR, the EBR chain and a GPT,
and the x86_64 boot mounts `/data` from a partition.  The rest of the group
would need a device model for a disk this tree has not decided it wants --
something that owns a whole disk rather than one volume at one offset.

**Network protocols** (old `network/`).  SCTP (20K), multipath routing (47K),
WireGuard (51K), PPP (45K) and PPPoE (23K), mDNS (10K), NTP (8K) and the
network profiler (15K).  This tree has Ethernet through TCP and UDP, TLS and
X.509, IPsec, DCCP, DHCP, DNS and the packet filter, which is the set the
network level needed.  Each of the eight is a protocol with a real peer
somewhere, so what is absent is not a mechanism this tree lacks but a protocol
nobody asked it to speak: WireGuard is a tunnel with its own handshake, PPP is
a link layer for a serial port this tree does not drive, and mDNS and NTP are
servers to talk to.  A group member becomes worth building the day a program
here needs to speak it.

**Kernel services** (old `kernel/`).  The OOM killer (7K); NMI handling (4K);
softirqs (3K); CPU topology (2K); a heartbeat (3K); a workload generator (12K);
and the perf-baseline harness (12K).  The old tree's maintenance module is
**not** counted here; the paragraph above says why, and its own entry below
says what became of its three jobs.  Each of the seven is a mechanism this
tree does not have rather than a module it did not copy, and each has a
reason:

- **The OOM killer** selects a victim when the frame pool is exhausted.  This
  tree's pool answers `None` and every caller propagates `OutOfMemory`; there
  is no demand paging and no swap, so the condition the old killer existed for
  is one this tree answers with an error instead of a death.
- **The maintenance loop** was a kernel thread with three jobs.  **The
  write-back one is here now**, as `kernel/src/maintenance.rs`'s
  `run_aged_write_back`, which `deferred::run` drives from program context;
  what it does not have is the thread, because this tree defers work with a
  flag rather than with a task.  Its own module comment cited that loop and
  `fs::sync_global_caches_aged` as the drivers and neither existed, so the
  cache's clock never advanced and a dirty cached block stayed in memory for
  the length of the boot.  That is the recurring shape this tree keeps having
  to correct: code written, wired, and never executed.  Of the other two
  jobs, audit persistence is here now as `kernel/src/audit_persist.rs`, which
  RFC 0021 decides and host tests prove; `libs/audit` still holds only the
  record and the ring, for the reason its own header gives.  The third is the
  network stack's
  periodic pass, and it is **not** absent: `kernel/src/net/core.rs`'s pump
  calls `retransmit_due` and `renew_lease_if_due` on the path that already
  runs while a program waits, so the clock advances without a thread.  What the
  old thread added was a place to run those from; this tree gets the same
  effect from a pump that is already there.  That is why this module is the one
  with no size in the list above: its write-back half landed as
  `kernel/src/maintenance.rs`, its network half was already covered by a
  different path, and its audit half landed as `kernel/src/audit_persist.rs`.
- **NMI handling** and **softirqs** are the two halves of "work that must not
  run in the interrupted context".  This tree has no NMI registry -- vector 2
  reaches the generic path and is reported unhandled -- and it now has the
  smallest possible softirq: `kernel/src/deferred.rs` holds one flag the tick
  sets and program context acts on.  That is not the old tree's eight-vector
  table and is not meant to be: this tree has one kind of deferred work, and a
  table for five consumers would be a shape with nothing behind it.  A second
  kind is a second bit and a second arm in one function, which is the change
  that would argue for the table.
- **CPU topology** (NUMA nodes and distances) has no counterpart: this tree
  collects discontiguous memory banks and has no CPU-to-node mapping.
- **The measurement machinery** -- heartbeat, workload, perf baseline -- is
  partly replaced by `tools/xtask`'s gate, which asserts exact counter lines
  from outside the machine. RFC 0029 adds a per-machine range for four
  counters whose value stayed fixed across five boots: the frame pool, the
  installed service count, the `/service` listing and the `/dev` listing.
  The other counters remain nonzero rows; a count whose five boots cannot
  hold a range with twenty percent headroom is still a weaker check than the
  old design's recorded baseline, and stays that way rather than acquiring a
  guessed tolerance.

**Drivers** (old `drivers/`).  The standalone PS/2 keyboard (27K) and mouse
(7K) drivers.  This tree's input arrives through the virtio input crate and the
xHCI driver, and it has no PS/2 controller path at all: the old tree's keyboard
module is one its own device layer registers, and the absence here is a bus
this tree does not enumerate rather than a function nothing performs.

**Intel HDA audio has left this list.**  It was three modules totalling 66,568
bytes -- a controller, a protocol half and a stand-in -- and it is now
`drivers/audio/hda` (the register map, the verb layout, the format word and the
BDL geometry, tested on a host) plus `kernel/src/hda.rs` (the controller).
Every machine this tree boots is given
an `intel-hda` function, so the path runs on all three rather than compiling
and never executing, and its evidence is outside the guest: QEMU's
`-audiodev wav` backend writes what the codec's voice produced to a file the
gate reads, and it measures the tone's frequency from that file's own waveform.
That measurement is the point rather than a flourish.  Four defects in the old
driver were wrong *values* in fields that exist -- a swapped reset and run bit,
a stream tag written into the codec's channel field, playback on a capture
descriptor, and a two-byte verb sent through the one-byte form, which truncated
a stereo format word into a valid mono one and played every tone an octave low
while every register read back as written.  A gate that counted bytes would
pass all four.

**Audio sits behind the driver and not behind a program.**  The boot plays a
tone; nothing in ring 3 can, because `/dev` is a read-only facts view and the
service table's byte path is the block device's.  A program-facing audio
service is a later change, and it needs a decision this one does not make:
`ServiceSubmitBytes` deliberately refuses a write today, and widening it is a
change to an existing number's semantics.

#### What none of this is

**Not owed.**  No level names any of these, no RFC decides one, and nothing
above blocks on one.  The levels finished without them because a level is what
a dependency order asks for and these are what the old tree happened to carry.

**Not refused either.**  A refusal is a syscall number answering
`NotImplemented` with a reason, and these are modules that were never brought
over rather than calls that declined.  They are absences, which is the third
thing the rule at the top of this section keeps apart from the other two.

**Not a gap in the census.**  `docs/status.md` says what each machine does;
this section says what no machine does because the module is not here.

#### How to re-take this list

Two questions, and each has its own command: **which old modules are gone**,
and **how big are they**.  The first is a name comparison and the second is
`wc -c`, and the four numbers at the top of this section are the second one's
alone.  That separation is the fix for how they went wrong: a hand-summed total
cannot be checked by a reader, and two of this page's have been wrong.

**How big each group is.**  Every module is named, so the command is a list of
paths and not a search.  A module that is a directory (three of the network
ones are) is summed across its files; one that is a single file is read whole.
The old tree's `maintenance.rs` is in no group, and the paragraph above
says why.  It is the only module this section names without a size.

```sh
# Byte count of the modules named after it, files or directories alike.
size() {
  total=0
  for path in "$@"; do
    if [ -d "$path" ]; then
      n=$(find "$path" -name '*.rs' -exec cat {} + 2>/dev/null | wc -c)
    elif [ -f "$path" ]; then
      n=$(wc -c <"$path")
    else
      n=0
    fi
    total=$((total + n))
  done
  printf '%d' "$total"
}
OLD=../protofire/src
echo "storage-adjacent $(size $OLD/fs/luks2.rs $OLD/fs/crypt_device.rs \
  $OLD/fs/install.rs $OLD/fs/system_image.rs $OLD/fs/write_locations.rs)"
echo "network long tail $(size $OLD/network/sctp $OLD/network/mrouting \
  $OLD/network/wireguard $OLD/network/ppp.rs $OLD/network/pppoe.rs \
  $OLD/network/mdns.rs $OLD/network/ntp.rs $OLD/network/net_profiler.rs)"
echo "kernel services $(size $OLD/kernel/oom.rs $OLD/kernel/nmi.rs \
  $OLD/kernel/softirq.rs $OLD/kernel/topology.rs $OLD/kernel/heartbeat.rs \
  $OLD/kernel/workload.rs $OLD/kernel/perf_baseline.rs)"
echo "drivers $(size $OLD/drivers/keyboard.rs $OLD/drivers/mouse.rs)"
```

The command names paths and not patterns for a measured reason.  A glob of
`ppp*` matches the PPP module **and** the PPPoE one beside it, and counting the
two as one group's PPP entry inflated the network total by 23,604 bytes when
this command was first written that way.  A path that does not exist counts zero, so a module
the old tree moved is visible as a zero rather than as an error.

**Which old modules are gone.**  The comparison is a `comm` of the two
listings, and the absences are the old side's names that nothing in this tree
matches after the reorganisation (`tcp`/`udp` moved into
`net/src/transport/`, `virtio_net` into `drivers/virtio/net/`, and so on,
which is why a name match alone reports false misses and this list was read
rather than diffed):

```sh
# Names the old tree had under fs/, network/ and kernel/.
for d in fs network kernel; do ls ../protofire/src/$d | sed 's/\.rs$//'; done \
  | LC_ALL=C sort -u > /tmp/old.txt
# Every file name in this tree, for a name that still exists somewhere.
find . -name '*.rs' -not -path './target/*' | sed 's|.*/||; s/\.rs$//' \
  | LC_ALL=C sort -u > /tmp/new.txt
comm -23 /tmp/old.txt /tmp/new.txt
```

`LC_ALL=C` is not optional: `comm` needs both sides in one byte order, and with
the host's locale the command above prints `comm: not in sorted order` and
answers garbage.

The output is a starting point and **not** a verdict.  Run on the tree as it
stands it names several dozen old modules and most are false misses: `btrfs`,
`ext4` and `xfs` are here under `fs/src/`, `tls` moved into `net/src/`, and
`scheduler` is a directory.  Its line count is not stated here for the reason
the group sizes are the other command's: a number this page can be wrong about
is one the reader cannot check, and this one has been wrong (it said 59 when
the tree named 55).  That is why the four groups above were read by hand
rather than taken from the command's output: the command finds the candidates,
and the reading is what says which are gone.  A name that still appears
somewhere in this tree is not evidence by itself either, so each absence above
was confirmed by looking for an implementation and finding none.

### The syscall census, by family

The numbers that serve and the numbers that refuse are the census command's,
not this page's.  Each refusal has a branch that answers `NotImplemented`, and
they are refused for a reason rather than left unserved:
no architecture here sets a CPU's frequency, none reads a temperature, no
package manager and no shared submission ring, no debugger interface, no
syscall filter, no pager and no compactor, and the display driver speaks 2D.
The refused list is under "Decisions not to" above, and each number is
asserted in a boot.

Every family whose numbers are all served has no row here: the filesystem
interface, the descriptors, shared memory, the extended attributes, the
network, the timers and notifications, multiplexing, the queues, identity and
the app's own calls.  What is left is one family with a partial row and one
refused pair:

| family | numbers | in the kernel today |
|---|---|---|
| introspection and scheduling (`ListProcesses`, `ListThreads`, `ListProcessFaults`, `KernelLog`, `Prctl`, `Ptrace`, `Seccomp`, `SchedSetAffinity`, `SchedGetAffinity`) | 9 | seven serve and two refuse: the three listings, `Prctl`'s two name options, the two affinity calls and `KernelLog` work; `Ptrace` has no debugger and `Seccomp` no filter (RFC 0007 served the log) |
| io_uring (`IoUringSetup`, `IoUringEnter`) | 2 | none, and it is a second way to do what the calls above already do |

The two rows hold four refusals, and the other twenty-one are spread across
the families the measurement section names: seven 3D `Gpu*` calls, three CPU
frequency calls, one package call, three application-identity calls, four
memory calls, `RestartSyscall`, and the filesystem's own `RepairVolume` and
`FuseMount`.  Each number is assigned to one row by name, and
the census's one judgement call is that assignment.  The counts come from the
enum's names, which is how they can be re-taken: `comm -13` of the census
command's two lists is the unserved set, and sorting it by hand into these rows
is the only step that is not a command.

This table has been wrong three ways, and each is worth keeping because each is
a different failure.  It **miscounted** a row: the network row said 34 while the
enum has **43** network names.  A row's undercount is invisible in a total
another row's overcount fills, which is why the rows are asserted to sum and not
only the total.  It then went **stale**: it kept saying 51 served while the
network level served all 43 of its numbers and the rest stood still.  And it
went stale **at scale**: it still listed eighty-seven numbers as unserved after
the commits that served every one of them had landed.  The answer is not a
better table, it is a narrower table: five families came off it entirely when
they finished, which is why the two rows above are the whole of what is left.
The day a row goes from "none" to "done" it comes off this file and
`docs/status.md` gains the boot line that says so.

## After the reproduction

Questions that cannot be answered yet, and are written down so that the end of
the reproduction is not mistaken for the end of them.  Nothing here is owed:
the reproduction is what these wait for, and a level that finished did not
settle any of them.  The one this section opened with is now answered, and its entry says
so rather than disappearing, because a suggestion withdrawn is worth more to a
reader than a section that looks as though it never asked.

### All ten formats stay

This section used to ask which of the ten formats a machine would actually
have to read, and it recorded a suggestion to cull three of them.  **That
suggestion is withdrawn, and the ten stay.**  The question is not answered by
what a boot opens: a format in this tree is a driver that reads and writes
volumes a machine meets, and the last several RFCs of Level 6 are the work of
making each one answer, so deleting one would delete working code and the
evidence with it.  None of them is a placeholder, and none carries a
same-purpose twin whose removal would remove a decision.

The measurement that used to surround the suggestion is kept because it says
something about the ten that is true, not because it argues for a cut:

- **The kernel image opens two of them.**  `iso9660` at `/cdrom` and `btrfs`
  at `/btrfs`; the other eight are reached from the host suite and from no
  boot.  The other two mounts a boot makes are `pyrofs` at `/` and `/data` and
  `tmpfs` at `/tmp`, and those are this tree's own, not among the ten.
- **Every one of the ten has a judge that did not write the volume**:
  `btrfs check --check-data-csum`, `mkntfs` with `ntfscp`, `mke2fs` with
  `debugfs` and `e2fsck`, `mkfs.vfat` with `mtools` and `fsck.fat`, `mkfs.exfat` with
  `fsck.exfat`, `xorriso` for ISO 9660, `mkfs.xfs` with `xfs_db`,
  `mkfs.erofs` with `dump.erofs`, `mkfs.f2fs` with `fsck.f2fs`, and
  `mksquashfs` with `unsquashfs`.  `scripts/check-partition-image.sh` proves
  the partition table rather than a format, so it is not counted here.  All
  ten run in `verify.sh`'s p3 floor behind eleven ignored tests; a host
  without the tools declines them with `VERIFY_NO_JUDGES=1`, the way it can
  decline a boot.

The measurement is what closed the gap it measured: a format is better proved
by the tool that owns it than by a fixture its own driver built, and each
judge found defects its own suite had passed for exactly that reason -- the
exFAT judge found nine, the XFS judge eleven superblock offsets, the F2FS
judge a checkpoint layout the driver had invented, the SquashFS judge a
stored-bit convention the driver had inverted.  What a judge finds is
`docs/status.md`'s to record.

**The absence one level down is closed.**  There was no partition table
parser, so even a perfect `ext4` driver could not mount the second partition of
a real disk.  `fs/src/partition.rs` reads an MBR, the EBR chain behind an
extended one, and a GPT, and `scripts/check-partition-image.sh` proves it on
tables `sfdisk` wrote -- which is how the IEEE-vs-Castagnoli checksum and the
inclusive `last_lba` were found.  The boot uses it now: x86_64's NVMe disk carries a
GPT and `/data` is mounted from its first partition, so a mount that took the
device from its first byte would read a protective MBR as a filesystem.  The
other two machines have no NVMe controller, so nothing there is partitioned
yet.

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

The 7.5 record is a rule rather than a list, and it is the one this tree keeps
re-learning: **the boot's programs are this tree's, so nothing here ever
handed the kernel a pointer, an ELF or a fault it did not mean**, and a defect
in that class survives a green gate.  The five defects and their fixes are in
`docs/status.md`'s Known defects, and **the malformed-image half of the class
is closed**: `init` now builds six hostile images at run time -- five malformed ELFs and a path
that names nothing -- and each is refused for the reason it is malformed, with
the specific error asserted rather than any error.  That is the first finding
in this class whose evidence is a gate instead of a reading, which is what the
rule above asked for.  The other half is not: the sixteen defects in
`docs/status.md`'s Fixed list were ordinary calls no boot program happened to
make.  `init` makes them now, and the gate requires its line;
`docs/status.md` names the few whose failure needs an instant or a device the
boot does not have, and those are held by a host test or by reading.

### Level 8, the mechanisms the numbers name

The level is done except for two rows, and **each is a decision not to**, not
missing work:

- `Ptrace` and `Seccomp` need a debugger interface and a syscall filter.
  Neither exists, and a call that answered success would tell a program it had
  been given something it had not.
- io_uring is a second way to do what every call above already does.
Power, audit and the policy's row, and the rest of the refusals, are the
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
