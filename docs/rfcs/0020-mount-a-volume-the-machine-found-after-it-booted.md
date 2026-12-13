# RFC 0020: Mount a volume the machine found after it booted

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-26
- **Supersedes:** none

## Summary

A storage device that arrives after the boot is enumerated, driven, probed for
geometry and listed, and nothing mounts it.  This document decides what does:
the kernel, on the connection, using a format the volume's own bytes name, at a
mount point chosen from what the namespace already holds.  The removal path
unmounts before the slot is released, so a path never outlives the device
behind it.

## Motivation

The gap this RFC closes was named in its own words: "nothing probes a newly
inserted volume's filesystem", and "a stick pulled out while mounted leaves
the mount in the table, pointing at a device whose slot has been released, so
a write to that path reaches a driver with no device behind it."

The decision was **not taken** at the time:

> **Next, and it needs a decision before it needs code: what number answers
> "mount this device".**

and it lists three shapes without choosing one.  This is that choice, made
before the code, because `docs/rfcs/README.md` requires one for a change that
"adds or changes an interface between subsystems that other code will build on"
and for one that "changes a policy a document states as settled".  The mount
policy is the second kind: `kernel/src/process/mount.rs`'s header argues that
`Mount` **deliberately takes a filesystem type and not a device path**, and
option 2 below would reverse that, so it needs an RFC even to be considered.

## Current state

**What runs, and what shows it.**

- `kernel/src/xhci/`'s `handle_port_status_change` reads `PORTSC`'s
  connect-status-change bit both ways.  A connection resets the port, enables a
  slot and classifies the device; a disconnection calls `release_subtree` and
  `release_slot`.
- `kernel/src/usb_msd.rs`'s `probe_geometry` runs the SCSI INQUIRY, TEST UNIT
  READY and READ CAPACITY sequence, records the device in
  `kernel/src/block_devices.rs`, and calls `block::publish_device`.
- `cargo xtask hotplug` proves all of it: the stick's row leaves the list on
  removal, the keyboard re-arms its interrupt read, and the re-inserted stick is
  recorded again.

**What did not run when this document was written, and does now.**

- `fs` had no function that answered "what filesystem is on this device".  It
  now has `fs::identify::identify_device`, and `kernel/src/usb_msd.rs` calls it
  on the connected device before opening the volume.  The identifier section
  below records the function; this line records that the connection uses it.
- Nothing unmounted; `MountTable::unmount` existed and was tested, but no
  removal path called it.  `kernel/src/xhci/` now calls
  `usb_msd::unmount_what_left` before `release_slot`, in the order the removal
  section below describes.  Both moves are proved by the mount and unmount
  lines the proof section names, so they are not claims without a gate.

**What still does not run, and is a decision rather than a gap.**

- `block::set_device_publisher` has no caller, so `publish_device` returns
  `false` on every boot.  That is an absent landing site, not a dropped
  device: the kernel mounts from the connection, not from a published device.

**The nine `open` signatures differ, and that is the interface this has to
cross.**  Six take `Arc<dyn QueuedBlockDevice>` (`ext4`, `fat32`, `exfat`,
`erofs`, `f2fs`, `pyrofs`), three take `Arc<dyn BlockDevice>` (`squashfs`,
`xfs`, `iso9660`), and `btrfs` takes `Vec<Arc<dyn BlockDevice>>`.  Four return
`Arc<Self>` and five return `Self`.  Every one of them implements `FileSystem`,
which is the common interface a mount needs; the difference is only in how the
volume is constructed.

**The names a mount line uses are per driver, and one of them is not the
format's.**  `pyrofs`'s open takes a `case_sensitive` flag, and its mount name
comes from the volume's own label rather than from a constant.

## Design

**The kernel mounts, on the connection, and the connection is already the
place the device is enumerated.**  This is option 1 of the roadmap's three.

### 1. `fs::identify` answers the format, and it is already written

`fs::identify::identify(&[u8])` is a pure function over a prefix of the volume
that answers `Option<(Format, usize)>`; `identify_device` wraps it over a
`BlockDevice`.  Eleven formats, most-specific first, two orderings pinned by
tests.  It does not validate: a volume whose magic matches and whose body is
corrupt is identified and then fails to open, which is the right division.

This landed as its own commit before this document, because it is useful
without the decision and testable without a machine.

### 2. `fs::volume` opens a device by its format, and it is the one interface

A new function is the only place the nine signatures are named:

```rust
pub fn open(
    format: Format,
    device: Arc<dyn block::QueuedBlockDevice>,
) -> Result<Arc<dyn FileSystem>>;
```

**Every driver is reached through a queued device**, and the three that take a
plain `BlockDevice` take one by upcasting: `QueuedBlockDevice: BlockDevice`, so
`Arc<dyn QueuedBlockDevice>` coerces to `Arc<dyn BlockDevice>` at the call site.
Measured with a two-trait program on the host toolchain: the coercion needs no
`as` and no adapter type.  `btrfs` takes a one-element `Vec`, because a
multi-device volume is a thing this boot does not construct.

The match is exhaustive over `Format`, so a format the identifier learns to
recognise is a compile error here until it is given an open.  That is the
property worth having: the identifier and the opener are the same list.

`pyrofs`'s `case_sensitive` is `true`, which is what every boot site in this
tree passes.

**The device is a `QueuedBlockDevice` and the USB one is not.**  `UsbMsdBlockDevice`
implements `BlockDevice` only, so this design needs either an adapter or a
second impl.  The adapter is small and belongs in `devices/block`: a
`QueuedBlockDevice` whose `queue_depth` is one and whose submits complete in
place is what a synchronous device already is, and `MemoryBlockDevice` is
written that way by hand.  **This is the one piece of new interface the design
needs, and it is named here rather than discovered while coding.**  It landed
with this document as `block::SynchronousDevice`, since a design that names a
missing piece and leaves it missing is a design half in the tree.

### 3. A mount point is chosen, not configured

`/dev/media/<n>`, where `n` is the lowest number the namespace does not already
have a mount at.

**Under `/dev` and not a top-level `/media`.**  This kernel's namespace is seven
subtrees, and removable media is not one of them: a stick is a device, so where
its volume is mounted is a fact about the device and belongs under the subtree
that holds devices.  Linux's top-level `/media` exists because its namespace is
not partitioned by who owns a path.  The path still belongs to `Zone::Dev`, so
a rule about `/dev` reaches it.

`/dev` is a read-only view, so the boot mounts a scratch volume at `/dev/media`
first: `MountTable::read_dir` merges a mount into its **parent's** listing, and
a parent that does not exist is a mount no listing shows.  The alternative -- naming the volume by its label -- needs a
label reader per format, and a volume may not carry one.

`MountTable` grows a call that answers the choice, so the policy is one place:

```rust
pub fn free_mount_point(&self, prefix: &str) -> String;
```

The parent directory is created through the root filesystem when it is absent,
because `MountTable::mount` does not require a mount point's parent to exist and
`read_dir`'s merge only lists a mount whose **parent** it can list.  A mount at
`/dev/media/0` with no `/dev/media` is a mount no listing shows, which is the
defect commit `5e153af8` fixed one level up.

### 4. The removal unmounts first

`release_slot`'s `msd_slot` arm already removes the block-device row.  It gains
an unmount of the mount point that device was given, **before** the row goes, so
a caller that resolves a path during the window cannot reach a device whose ring
has been freed.

The mapping from device to mount point is kept where the mount is made: one
`Mutex<Option<(String, String)>>` in the kernel's volume module holding the
device name and the path it was mounted at.  Not a general registry, because
there is one stick and one mount.

### 5. The failure behaviour

A volume whose format is `None` is **not** mounted and the boot says so once.
A volume whose format is known and whose `open` fails is not mounted and says
so with the driver's own error.  A second device arriving while the first is
mounted takes the next number rather than replacing it.  No failure halts the
machine: a stick is not the boot volume.

## Alternatives

**Option 2: `Mount` grows a device-path form.**  Rejected, and the rejection is
`kernel/src/process/mount.rs`'s own argument: a `Mount` naming a device would
be a caller naming a disk the kernel has not probed, and the kernel would have
to decide whether the name is a device, a volume or a path before it could
answer.  Reversing that is a change to a policy the tree states as settled, and
the policy is right: the kernel has the device, the caller has a path.

**Option 3: a program drives it.**  Rejected for now, not for ever.
`ListBlockDevices` names the device and a program could ask for a mount, but
this needs a way to name a device **as a volume**, which is the map the old tree
had and this one does not.  It is the right shape for a machine where a user
decides what to mount, and that machine has a user-space half this tree has not
built.  Option 1 does not preclude it: a program can unmount and mount what it
likes once the namespace is real.

**Identify in the kernel rather than in `fs`.**  Rejected: `fs::identify` is a
pure function over a byte slice and its eleven cases are host tests that build
the bytes and ask.  In the kernel it would be reachable only by plugging a stick
into a running machine, which is a probe nobody runs twice.

**Name the mount point after the volume's label.**  Deferred, not rejected: it
is a better name than `/dev/media/0` for a person, and it needs a label reader in
each of eleven drivers.  `/dev/media/0` is what the mechanism can choose with what
the tree already has.

## Drawbacks

- **The kernel's policy is not a user's.**  A machine where the user wants to
  choose gets option 1's mounts and no say in them.  That is the price of having
  no user-space half, and the alternative is no mounts at all.
- **`/dev/media/<n>` is a number a person cannot read.**  It is stable within a
  boot and not across boots, because the number depends on what is already
  mounted.
- **The adapter is new interface for one device.**  A `QueuedBlockDevice` over a
  synchronous `BlockDevice` is three methods, and its `queue_depth` of one means
  a filesystem that wants to pipeline gets nothing.  That is honest about the
  device: a BOT transfer is one command at a time.
- **The unmount happens on a path that already runs with the controller's lock
  released**, which is the deferred flag's context.  A removal that arrives
  before the insertion's mount finishes needs the map's lock, and the two orders
  have to be written down where they are taken.

## Compatibility and migration

- **No ABI changes.**  No syscall is renumbered, added or removed; `Mount` keeps
  its shape and its meaning.  A program that mounts a device by path still
  cannot, which is this document's decision and not a regression.
- **No on-disk format changes.**  The identifier reads signatures that are
  already in the formats' specifications.
- **A machine without a USB controller** has no hotplug and mounts exactly what
  it did.  The three other machine builds are unaffected.
- **`set_device_publisher` still has no caller**, and this document does not
  give it one: the kernel mounts from the connection, not from a published
  device.  That absence stays recorded rather than filled for symmetry.

## How this is proven

- **Host tests for the opener**, one per format, in `fs`: a volume the driver's
  own formatter wrote is identified, opened through `fs::volume::open`, and
  listed.  A `Format` the opener does not answer is a compile error, not a test.
- **Host tests for the mount-point choice**: an empty namespace answers
  `/dev/media/0`, one with `/dev/media/0` mounted answers `/dev/media/1`, and a mount point
  whose parent exists is preferred to creating one.
- **The boot's evidence** is new required lines in `tools/xtask/src/gate.rs`:
  the mount on insertion and the unmount on removal, each naming the format and
  the path, from a real QMP plug and unplug.  The line is the claim: a boot that
  mounted and did not say so is indistinguishable from one that did not.
- **`cargo xtask hotplug` gains both assertions**, and the volume it mounts is
  one `mkfs.vfat` wrote, so the mount path meets the driver another
  implementation's volume proves.
- **Mutations to run, and each must fail something**: deleting the unmount
  leaves the removal line without its unmount and a later resolve reaching a
  freed slot; skipping the parent directory's creation makes the mount
  invisible to `ls /media`; opening `pyrofs` with `case_sensitive` false changes
  a lookup's answer.

## Unresolved questions

- **Where the mount appears in a listing.  Settled since this document was
  written.**  `/dev/media/0` needs `/dev/media` to exist before `read_dir`'s
  merge can show it, and `/dev` is a read-only view that cannot make one.  The
  boot now mounts a scratch volume at `/dev/media` before any stick arrives, so
  the parent is a mount and not a write into a volume that may be closed.  The
  directory `devfs` lists is what gives that mount a place to be resolved
  through.
- **Whether a stick's volume is writable.**  `FatVolume` will serve a write.
  A mount made by policy could be read-only until a user says otherwise, and
  nothing in this tree yet says which is the default.
- **What happens to an open descriptor when its volume is unmounted.**  The
  vnode holds an `Arc` to the filesystem, so the filesystem outlives the mount
  and a read through it reaches a device whose slot has gone.  This document
  makes the mount table stop answering, which is not the same as making the
  descriptor fail cleanly.
