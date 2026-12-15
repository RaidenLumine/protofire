//! kernel/src/volume.rs
//!
//! The boot's storage: the image it builds, the device it mounts on, the
//! namespace it assembles, and the one read that proves the whole path.
//!
//! ## Why the image is built rather than shipped
//!
//! A volume in the tree would be one nobody rebuilt, and a format change would
//! find the stale copy before it found the code.  So the boot builds its PyroFS
//! image, writes it to a real disk when the machine has one, mounts it through
//! the driver, and reads a file back, which is what turns "the crates compile"
//! into "the filesystem works on a machine".
//!
//! ## Why three filesystems
//!
//! A mount table with one entry has never resolved anything.  The boot's volume
//! owns `/`, a tmpfs owns `/tmp` so the table answers by longest prefix, and an
//! ISO 9660 disc owns `/cdrom`, read-only, and therefore the one whose
//! contents cannot have been changed since the image was built.

use crate::halt;
use block::BlockDevice;

/// The label the boot's volume carries.
pub const BOOT_VOLUME_LABEL: &str = "protofire";

/// The label the boot's ISO 9660 disc carries.
const ISO_LABEL: &str = "bootdisc";

/// The path the NVMe namespace's file is read at, through the mount.
const NVME_NOTE_PATH: &str = "/data/note.txt";

/// What that file says.
///
/// A string no other file in the tree contains, and one the **host** wrote:
/// a read that returned it came off the second disk, through the controller,
/// the queues and the mount table, and no part of this boot wrote it.
const NVME_NOTE_CONTENT: &[u8] = b"written by the host, read over nvme";

/// Where the block device came from, when it came from the bus.
///
/// A constant rather than a string compare against a literal in two places:
/// the boot line and the probe's condition are one fact.
const SOURCE_VIRTIO: &str = "virtio-blk on pci";

/// The tmpfs mounted at `/tmp`, sized to what a boot's scratch space is worth.
///
/// A megabyte, and a bound rather than a promise: the volume refuses a write
/// past it, which is what stops a scratch filesystem from being a heap leak
/// with a path.
const TMPFS_BYTES: usize = 1024 * 1024;

/// The label the boot's Btrfs volume carries.
const BTRFS_LABEL: &str = "protofire-btrfs";

/// The bytes the boot's Btrfs volume is **built** with, and what it expects
/// after the write.
///
/// A whole sector, because a checksum covers a whole sector and RFC 0015's
/// write refuses a ragged one.  The pattern is a function of the index, so the
/// expected bytes are the same constant the formatter was handed.
const BTRFS_CONTENT: &[u8; 4096] = &BTRFS_PATTERN;

/// The sector pattern the built volume and its write share.
const BTRFS_PATTERN: [u8; 4096] = {
    let mut bytes = [0u8; 4096];
    let mut i = 0;
    while i < 4096 {
        bytes[i] = (i % 199) as u8;
        i += 1;
    }
    bytes
};

/// The sector the boot writes over the file's, through the mount.
///
/// A different pattern from the formatter's, so a read that returns it came
/// from the write and not from the image the volume was built with.
const BTRFS_WRITE: [u8; 4096] = {
    let mut bytes = [0u8; 4096];
    let mut i = 0;
    while i < 4096 {
        bytes[i] = (i % 241) as u8;
        i += 1;
    }
    bytes
};

/// The path the boot reads out of its Btrfs volume, through the mount table.
const BTRFS_PATH: &str = "/btrfs/greeting.txt";

/// A Btrfs volume's size: the formatter's own floor plus the file's extent.
///
/// The writable shape writes nine 4 KiB nodes and one data sector, so the
/// volume holds its two chunks and that sector; `MIN_VOLUME_BYTES` is where the
/// chunk arithmetic lands, and the extra 64 KiB covers the ninth node and the
/// data.  A boot that allocated more would be spending startup memory on a
/// proof -- measured, 12 MiB of it perturbed a boot line unrelated to Btrfs.
const BTRFS_VOLUME_BYTES: usize = fs::btrfs::MIN_VOLUME_BYTES as usize + 0x10000;

/// The sector the driver's probe writes and reads back.
///
/// The disk's **far end**, the boot's volume is built at block 0 and a
/// loaded image plus the filesystem's own tables reach only a few hundred
/// blocks, so the probe writes on bytes no filesystem structure uses, at a
/// distance no growth of the volume reaches.  It used to sit at block 63,
/// "past the superblock" being the whole of the argument, and a volume that
/// grew a real program into it would have taken the probe's bytes as its
/// own.
const BOOT_DISK_PROBE_SECTOR: u64 = 2040;

/// The bytes the probe writes.
///
/// A string no other file in the tree contains, for the same reason the volume
/// content is: a comparison against a constant that the device never received
/// would pass on a device that was never written.
const BOOT_DISK_PROBE: &[u8] = b"protofire writes this sector";

/// What the boot writes into its volume and reads back.
///
/// A string no other file in the tree contains: a check that compared a
/// constant against itself would pass on a volume that was never written.
const BOOT_VOLUME_CONTENT: &[u8] = b"the quick brown pyrofox";

/// Extra inode, dirent and data-block capacity the boot image is built with.
///
/// `PyroFs::build_image` sizes its tables to exactly the entries handed over,
/// so a directory the boot creates after mounting would meet `OutOfMemory`.
/// The zone directories and `/data/users/guest` need a handful of slots and
/// ordinary user files need the rest.
const BOOT_VOLUME_EXTRA_INODES: usize = 64;
const BOOT_VOLUME_EXTRA_DIR_ENTRIES: usize = 128;
const BOOT_VOLUME_EXTRA_DATA_BLOCKS: usize = 256;

/// The path the boot opens and reads, and the one `exec` hands the image it
/// starts.
pub(crate) const BOOT_VOLUME_PATH: &str = "/greeting.txt";

/// Build the boot's volume, attach it to a device, and assemble the namespace.
///
/// Answers the namespace as an `Arc`, which is what the syscall registry is
/// handed and what the synthetic views hold weakly.  The strong edge is the
/// registry's: the table owns `/proc`, so a view that held it strongly would
/// be a cycle.
pub fn mount_everything() -> alloc::sync::Arc<fs::MountTable> {
    // The image the boot builds, rather than one shipped in the tree.  The
    // headroom leaves room for the zone directories and the guest home the
    // boot makes after mounting, and for ordinary files a shell writes.
    let image = match fs::pyrofs::PyroFs::build_image_with_headroom(
        BOOT_VOLUME_LABEL,
        &[fs::pyrofs::ImageEntry {
            path: "/greeting.txt",
            data: BOOT_VOLUME_CONTENT,
        }],
        BOOT_VOLUME_EXTRA_INODES,
        BOOT_VOLUME_EXTRA_DIR_ENTRIES,
        BOOT_VOLUME_EXTRA_DATA_BLOCKS,
    ) {
        Ok(image) => image,
        Err(_) => {
            arch::serial::write_str("protofire: filesystem image build FAILED\n");
            halt()
        }
    };

    let (device, source) = attach_device(image.clone());
    arch::serial::write_str("protofire: block device from ");
    arch::serial::write_str(source);
    arch::serial::write_str("\n");

    if source == SOURCE_VIRTIO {
        probe_device(&device);
    }

    // The list a program can ask for, filled from the device the boot actually
    // attached.  Recorded before the filesystem opens it, so a mount that fails
    // still leaves a machine whose disk is named rather than a machine with no
    // disks at all.
    let listed = crate::block_devices::record(
        device.name(),
        device.block_size(),
        device.block_count(),
        device.is_read_only(),
    );
    arch::serial::write_str("protofire: block devices listed ");
    arch::serial::write_u32(crate::block_devices::count() as u32);
    if !listed {
        arch::serial::write_str(", and the list was FULL: this machine has a disk it cannot name");
    }
    arch::serial::write_str("\n");

    format_if_empty(&device, &image, source);
    let volume = open_volume(device);

    let mut namespace = fs::MountTable::new();
    namespace
        .mount(
            "/",
            "pyrofs",
            BOOT_VOLUME_LABEL,
            alloc::sync::Arc::new(volume),
        )
        .unwrap_or_else(|_| halt());
    let scratch = fs::TmpFsVolume::new("tmpfs", TMPFS_BYTES);
    namespace
        .mount("/tmp", "tmpfs", "memory", alloc::sync::Arc::new(scratch))
        .unwrap_or_else(|_| halt());
    ensure_zone_directories(&namespace);
    mount_disc(&mut namespace);
    mount_nvme(&mut namespace);
    mount_btrfs(&mut namespace);
    ensure_user_home(&namespace);
    // The strong edge is created before the views are mounted: the table owns
    // them, and a view that held a strong edge back would be a cycle.  The
    // boot keeps this Arc until the registry takes it, so the weak edges are
    // live for every read in between.
    let namespace = alloc::sync::Arc::new(namespace);
    mount_virtual(&namespace);

    arch::serial::write_str("protofire: namespace: ");
    arch::serial::write_str(&fs::mount::describe(&namespace));
    arch::serial::write_str("\n");

    read_the_disc(&namespace);
    read_the_nvme(&namespace);
    read_the_btrfs(&namespace);
    read_the_virtual(&namespace);
    namespace
}

/// Read `/service` once the table has been filled.
///
/// This is separate from the mount-time read because of **when** it can run:
/// the three filesystems are mounted before the service table is installed,
/// and a `/service` read at mount time would count an empty table and report
/// zero services on a boot that installed two.  The filesystem itself is fine
/// either way -- its source is a function, so it answers the table's current
/// state -- but the boot's evidence has to be taken after the table is full,
/// or the line proves the wrong thing.
pub fn read_the_service() {
    let Some(namespace) = crate::syscall::table::mounted_table() else {
        return;
    };
    let services = count_entries(&namespace, "/service");
    arch::serial::write_str("protofire: /service lists ");
    arch::serial::write_u32(services as u32);
    arch::serial::write_str(" service(s), installed and frozen\n");

    // Read one service's state here, after `install_all` has filled the table
    // and frozen it. The mount-time read would see an empty table and prove
    // nothing about a service that did not exist yet.
    arch::serial::write_str("protofire: /service/clock/state ");
    let frozen = crate::service::table::is_frozen();
    let mut buffer = [0u8; 32];
    match node_text(&namespace, "/service/clock/state", &mut buffer) {
        Some(count) => arch::serial::write_str(service_state_outcome(frozen, &buffer[..count])),
        None => arch::serial::write_str("FAILED to read\n"),
    }
}

/// The outcome line for the service state, named after the state it read.
///
/// The boot freezes the table after installing its services, so `installed`
/// here is a defect.  Printing `reads frozen` for it would let an unfrozen
/// boot satisfy a required row it had no right to; this line is not required,
/// so the gate refuses that boot.  Both arms still compare the bytes with
/// the table's own state, which is the fact from outside the view.
fn service_state_outcome(frozen: bool, bytes: &[u8]) -> &'static str {
    let expected: &[u8] = if frozen { b"frozen\n" } else { b"installed\n" };
    if bytes != expected {
        return "reads another state\n";
    }
    if frozen {
        "reads frozen\n"
    } else {
        "reads installed, not frozen\n"
    }
}

/// Mount the three synthetic filesystems: system state, not storage.
///
/// These have no device and nothing to open: every byte they serve is computed
/// from the kernel at the moment it is read, which is why they are mounted here
/// -- after the scheduler, the clock and the block device registry all exist --
/// and not by `fs`, which is the layer below every one of those.
///
/// The order is the order a reader expects to find them: what the build is,
/// what is running, what the disks are.
fn mount_virtual(namespace: &alloc::sync::Arc<fs::MountTable>) {
    namespace
        .mount(
            "/proc",
            crate::procfs::FS_NAME,
            crate::procfs::MOUNT_DEVICE,
            alloc::sync::Arc::new(crate::procfs::ProcFs::new(alloc::sync::Arc::downgrade(
                namespace,
            ))),
        )
        .unwrap_or_else(|_| halt());
    namespace
        .mount(
            "/service",
            crate::servicefs::FS_NAME,
            crate::servicefs::MOUNT_DEVICE,
            alloc::sync::Arc::new(crate::servicefs::ServiceFs::new()),
        )
        .unwrap_or_else(|_| halt());
    namespace
        .mount(
            "/dev",
            crate::devfs::FS_NAME,
            crate::devfs::MOUNT_DEVICE,
            alloc::sync::Arc::new(crate::devfs::DevFs::new()),
        )
        .unwrap_or_else(|_| halt());
    // A writable volume at `/dev/media`, so a volume from removable media has
    // a real parent to be numbered under.
    //
    // `/dev` is a read-only view and cannot make a directory, so the name it
    // lists would be a name nothing could sit under: `MountTable::read_dir`
    // merges a mount into its **parent's** listing, which means the parent has
    // to exist before the mount can be seen.  This mounts a tmpfs there for
    // that reason and for no other; the sticks themselves are mounted one
    // level down, at `/dev/media/<n>`.
    let media = fs::TmpFsVolume::new("dev-media", TMPFS_BYTES);
    namespace
        .mount(
            "/dev/media",
            "tmpfs",
            "memory",
            alloc::sync::Arc::new(media),
        )
        .unwrap_or_else(|_| halt());
}

/// Make each zone's root exist as a directory in the boot volume.
///
/// The layout names seven subtrees, and three of them are
/// **directories in the root volume** rather than volumes of their own:
/// `/system` holds the boot's programs, `/apps` is where an install would
/// write, and `/data` is the user area when no NVMe volume answers there.
/// A layout that named a subtree nothing had made would be a rule about a
/// path nothing could reach, which is the state this tree was in before the
/// layout existed: `object_type_for_path("/system")` answered `SYSTEM` and a
/// lookup of `/system` answered `NotFound`.
///
/// The other four are mounts made elsewhere in this function (`/tmp` here,
/// `/dev`, `/proc` and `/service` by [`mount_virtual`]), so they need
/// nothing.  The three remaining are made here if they are absent.
///
/// `AlreadyExists` is the ordinary answer for a boot whose volume already holds
/// the directory, so it is not an error.  Anything else is reported and the
/// boot goes on: a directory that could not be made is a zone a program cannot
/// reach, which is worth a line and is not worth stopping a machine that has a
/// working namespace without it.
fn ensure_zone_directories(namespace: &fs::MountTable) {
    for zone in [
        fs::layout::Zone::System,
        fs::layout::Zone::Apps,
        fs::layout::Zone::Data,
    ] {
        let root = zone.root();
        if namespace.lookup(root).is_ok() {
            continue;
        }
        let created = match namespace.resolve("/") {
            Ok((filesystem, _)) => filesystem.create_dir(root),
            Err(error) => Err(error),
        };
        match created {
            Ok(()) => {
                arch::serial::write_str("protofire: ");
                arch::serial::write_str(root);
                arch::serial::write_str(" made in the boot volume\n");
            }
            Err(abi::Error::AlreadyExists) => {}
            Err(error) => {
                arch::serial::write_str("protofire: ");
                arch::serial::write_str(root);
                arch::serial::write_str(" could not be made: ");
                arch::serial::write_str(error.as_str());
                arch::serial::write_str("\n");
            }
        }
    }
}

/// Make the guest user's home exist under `/data`.
///
/// The previous tree's data zone carried `/data/users/guest`, with
/// `documents` and `downloads` under it, and the shell's user data belongs
/// there.  The directories are made through the namespace's own filesystem:
/// on x86_64 that is the NVMe PyroFS volume mounted at `/data`, and on a
/// machine without a controller it is the `/data` directory the zone step
/// made in the boot volume.  Each path is looked up before it is created, so
/// a volume that already holds the home costs one lookup per level, and
/// `AlreadyExists` from a concurrent or pre-existing tree is not an error.
fn ensure_user_home(namespace: &fs::MountTable) {
    for path in [
        "/data",
        "/data/users",
        "/data/users/guest",
        "/data/users/guest/documents",
        "/data/users/guest/downloads",
    ] {
        if namespace.lookup(path).is_ok() {
            continue;
        }
        let created = match namespace.resolve(path) {
            Ok((filesystem, relative)) => filesystem.create_dir(&relative),
            Err(error) => Err(error),
        };
        match created {
            Ok(()) | Err(abi::Error::AlreadyExists) => {}
            Err(error) => {
                arch::serial::write_str("protofire: ");
                arch::serial::write_str(path);
                arch::serial::write_str(" could not be made: ");
                arch::serial::write_str(error.as_str());
                arch::serial::write_str("\n");
            }
        }
    }
}

/// Read one node out of each synthetic filesystem, so the boot proves the view
/// answers rather than only that it mounted.
///
/// `/proc/version` is the one whose content is a constant of the build, which
/// makes it the node a boot can assert against exactly; the other two are
/// counted, because their contents are whatever this boot happens to have.
fn read_the_virtual(namespace: &fs::MountTable) {
    arch::serial::write_str("protofire: /proc/version ");
    match namespace.lookup("/proc/version") {
        Ok(node) => {
            let mut buffer = [0u8; 64];
            match node.read(0, &mut buffer) {
                // Asserted against the **ABI's** number rather than against
                // `procfs::VERSION`, which is the bytes the filesystem just
                // served: comparing a value with itself cannot fail, and the
                // first version of this line did exactly that.  Measured: with
                // the constant set to `wrong`, a self-comparison still printed
                // "reads back" and the boot stayed green.
                Ok(count) if is_the_builds_version(&buffer[..count]) => {
                    arch::serial::write_str("reads back from the kernel\n")
                }
                Ok(_) => arch::serial::write_str("reads other bytes than the build's\n"),
                Err(_) => arch::serial::write_str("FAILED to read\n"),
            }
        }
        Err(_) => arch::serial::write_str("FAILED to find\n"),
    }

    let mut buffer = [0u8; 64];
    arch::serial::write_str("protofire: /proc/uptime ");
    match node_text(namespace, "/proc/uptime", &mut buffer) {
        Some(count) if is_a_tick_count(&buffer[..count]) => {
            arch::serial::write_str("reads a tick count\n")
        }
        Some(_) => arch::serial::write_str("reads other bytes than a tick count\n"),
        None => arch::serial::write_str("FAILED to read\n"),
    }

    arch::serial::write_str("protofire: /proc/processes ");
    let expected_processes = alloc::format!("{}\n", crate::scheduler::process_listing().len());
    match node_text(namespace, "/proc/processes", &mut buffer) {
        Some(count) if buffer[..count] == *expected_processes.as_bytes() => {
            arch::serial::write_str("reads the task count\n")
        }
        Some(_) => arch::serial::write_str("reads other bytes than the task count\n"),
        None => arch::serial::write_str("FAILED to read\n"),
    }

    arch::serial::write_str("protofire: /dev mode ");
    match first_device_name(namespace) {
        Some(device) => {
            let path = alloc::format!("/dev/{device}/mode");
            match node_text(namespace, &path, &mut buffer) {
                Some(count)
                    if buffer[..count] == *b"read-only\n" || buffer[..count] == *b"writable\n" =>
                {
                    arch::serial::write_str("reads a known value\n")
                }
                Some(_) => arch::serial::write_str("reads another value\n"),
                None => arch::serial::write_str("FAILED to read\n"),
            }
        }
        None => arch::serial::write_str("FAILED to find a device\n"),
    }

    let devices = count_entries(namespace, "/dev");
    arch::serial::write_str("protofire: /dev lists ");
    arch::serial::write_u32(devices as u32);
    arch::serial::write_str(" device(s)\n");
}

/// Read a node's first bytes through the namespace a boot already holds.
fn node_text(namespace: &fs::MountTable, path: &str, buffer: &mut [u8]) -> Option<usize> {
    let node = namespace.lookup(path).ok()?;
    node.read(0, buffer).ok()
}

/// The tick counter as `procfs` writes it: a positive decimal and a newline.
fn is_a_tick_count(bytes: &[u8]) -> bool {
    let Some(digits) = bytes.strip_suffix(b"\n") else {
        return false;
    };
    !digits.is_empty() && digits.iter().all(|byte| byte.is_ascii_digit()) && digits != b"0"
}

/// The first device a `/dev` listing answers, whose mode the boot reads.
fn first_device_name(namespace: &fs::MountTable) -> Option<alloc::string::String> {
    let (filesystem, relative) = namespace.resolve("/dev").ok()?;
    filesystem
        .read_dir(&relative, 0)
        .ok()
        .map(|entry| entry.name)
}

/// Whether `bytes` is what `/proc/version` should say, derived from the ABI
/// rather than from the filesystem that served it.
fn is_the_builds_version(bytes: &[u8]) -> bool {
    let mut expected = alloc::format!("protofire {}\n", abi::system::VERSION);
    let matches = expected.as_bytes() == bytes;
    expected.clear();
    matches
}

/// How many entries a directory answers, which is what a synthetic filesystem's
/// listing is evidence of: a view that mounted but listed nothing would be a
/// mount with nothing behind it.
///
/// The table answers a *path* to a node; a listing is a filesystem's, so the
/// path is resolved to its mount and relative path first.  That is the same
/// two steps a call through the registry takes, done here because this runs
/// before the registry exists.
fn count_entries(namespace: &fs::MountTable, path: &str) -> usize {
    let Ok((filesystem, relative)) = namespace.resolve(path) else {
        return 0;
    };
    let mut count = 0;
    while filesystem.read_dir(&relative, count).is_ok() {
        count += 1;
    }
    count
}

/// Pick the device the volume mounts on, and say where it came from.
///
/// The order is deliberate.  A boot that only knew the disk could not say
/// anything on a machine without one; a boot that only knew the image would
/// never run a driver.  Trying the bus first means the driver path is the one a
/// machine with a disk exercises, and the image is the fallback that keeps a
/// machine without one bootable.
fn attach_device(
    image: alloc::vec::Vec<u8>,
) -> (alloc::sync::Arc<dyn block::QueuedBlockDevice>, &'static str) {
    match crate::devices::find_virtio_block() {
        Some(found) => {
            let transport: alloc::sync::Arc<dyn virtio_core::Transport> = found.transport.clone();
            let device = match virtio_block::VirtioBlock::new(transport) {
                Ok(device) => device,
                Err(_) => {
                    let memory = block::MemoryBlockDevice::new(BOOT_VOLUME_LABEL, image, false);
                    return (memory, "memory (the virtio driver refused the device)");
                }
            };
            // What the negotiation got, said out loud.  The flush bit is the
            // one negotiated feature whose absence is not visible any other
            // way: a device without it ignores a flush request, so the only
            // evidence used to be a `Fsync` that took seconds and failed.  One
            // line here is what turns "the driver asked" into "the device
            // answered", and the two differ on every card that does not
            // implement flushing.
            #[cfg(target_os = "none")]
            {
                arch::serial::write_str("protofire: virtio-blk negotiated flush=");
                arch::serial::write_str(if device.can_flush() { "yes" } else { "no" });
                arch::serial::write_str("\n");
            }
            // **After** the driver, and that order is the whole of it: the
            // driver's first step is a device reset, and a reset is the device
            // forgetting every queue's interrupt state.  Wired before it, the
            // table entry and the queue vector are both discarded and the
            // device's completions are dropped at the transport with nothing
            // printed anywhere, measured, 0 of 4 boots, against 8 of 8 with
            // the wiring here.
            //
            // The result is not checked because there is nothing a boot could
            // do differently: a machine whose tree names no IMSIC answers
            // `false`, and the driver polls either way.  The line the wiring
            // prints is the evidence for a reader.
            #[cfg(target_os = "none")]
            let _ = crate::devices::wire_device_message(
                &found,
                crate::devices::BLOCK_MESSAGE,
                crate::devices::note_block_message_interrupt,
            );
            // The device the volume mounts on is the device the service table
            // serves: recorded here, installed under `block` when the table
            // fills.  One object, two readers, which is the point of the
            // wrapper.
            crate::service::block::record_boot_device(device.clone());
            (device, SOURCE_VIRTIO)
        }
        None => {
            let memory = block::MemoryBlockDevice::new(BOOT_VOLUME_LABEL, image, false);
            // The fallback is the volume's device the same way the card is:
            // recorded, so a machine without the card still serves `block`.
            crate::service::block::record_boot_device(memory.clone());
            (memory, "memory (no virtio-blk on the bus)")
        }
    }
}

/// Write one sector and read it back, before the filesystem touches the device.
///
/// The mount below would exercise the same path and would fail on an empty disk
/// for a reason that says nothing about the driver.  This is the driver's own
/// check, and it runs only when a real device answered, the in-memory fallback
/// has no disk to write.
fn probe_device(device: &alloc::sync::Arc<dyn block::QueuedBlockDevice>) {
    let mut probe_sector = [0u8; 512];
    probe_sector[..BOOT_DISK_PROBE.len()].copy_from_slice(BOOT_DISK_PROBE);
    let mut read_back = [0u8; 512];
    let written = device.write_blocks(BOOT_DISK_PROBE_SECTOR, &probe_sector);
    let read = device.read_blocks(BOOT_DISK_PROBE_SECTOR, &mut read_back);
    arch::serial::write_str("protofire: virtio-blk ");
    if written.is_ok() && read.is_ok() && read_back == probe_sector {
        arch::serial::write_str("wrote and read back sector ");
        arch::serial::write_u32(BOOT_DISK_PROBE_SECTOR as u32);
    } else {
        arch::serial::write_str("FAILED the write-and-read-back probe: write=");
        match written {
            Ok(()) => arch::serial::write_str("ok"),
            Err(error) => arch::serial::write_str(error.as_str()),
        }
        arch::serial::write_str(" read=");
        match read {
            Ok(()) => arch::serial::write_str("ok"),
            Err(error) => arch::serial::write_str(error.as_str()),
        }
        arch::serial::write_str(" first=");
        arch::serial::write_hex(read_back[0] as u64);
    }
    arch::serial::write_str("\n");

    // The count of the device's own completion interrupts is reported at the
    // boot's end, beside the other machine facts, and not here: on a machine
    // whose hart line comes up after this probe, the device's message is held
    // pending until that line is on, so a count read here would describe the
    // ordering of the boot rather than the mechanism.  See
    // `programs::report_and_finish`, where the total is the boot's.
}

/// Write the image to a disk that is not a PyroFS volume.
///
/// QEMU's disk starts empty, so the first boot writes the image and every later
/// step reads it back through the driver, which is what makes the mount a read
/// from a device rather than from a `Vec`.  The check is the mount itself: a
/// volume that opens is one to use, and one that does not is a disk to format.
/// Trying to open first is what keeps a second boot from overwriting what the
/// first wrote.
fn format_if_empty(
    device: &alloc::sync::Arc<dyn block::QueuedBlockDevice>,
    image: &[u8],
    source: &str,
) {
    if fs::pyrofs::PyroFs::open(device.clone()).is_ok() {
        return;
    }
    if source == SOURCE_VIRTIO {
        arch::serial::write_str("protofire: formatting the disk with the boot image\n");
        if device.write_blocks(0, image).is_err() {
            arch::serial::write_str("protofire: writing the image to the disk FAILED\n");
            halt()
        }
    }
    // An in-memory device already holds exactly this image; rebuilding it would
    // be the same bytes twice.
}

/// Open the volume, or stop with the reason.
fn open_volume(device: alloc::sync::Arc<dyn block::QueuedBlockDevice>) -> fs::pyrofs::PyroFsVolume {
    match fs::pyrofs::PyroFs::open(device) {
        Ok(volume) => fs::pyrofs::PyroFsVolume::new(volume),
        Err(error) => {
            arch::serial::write_str("protofire: filesystem mount FAILED: ");
            arch::serial::write_str(error.as_str());
            arch::serial::write_str("\n");
            halt()
        }
    }
}

/// Build a Btrfs volume, mount it, and read a file back through the table.
///
/// The volume is **built**, not shipped: [RFC
/// 0016](../../docs/rfcs/0016-let-btrfs-build-the-volume-it-boots.md) makes a
/// boot construct the Btrfs volume the way it constructs the PyroFS one, and
/// the formatter is the half that lets it.  Three uuids are derived from the
/// label rather than drawn: this crate has no entropy source at this point in
/// the boot, and the format only asks that they be consistent, so folding the
/// label is the honest way to say where they came from.
///
/// A volume that does not open is **skipped rather than fatal**, for the
/// reason the NVMe namespace is: the boot's own volume is the one a machine
/// cannot boot without, and a Btrfs volume built here is a second filesystem
/// proving a second driver.  A boot that halted because the formatter refused
/// would be one where a filesystem nobody asked for stopped the power button.
fn mount_btrfs(namespace: &mut fs::MountTable) {
    let mut image = alloc::vec![0u8; BTRFS_VOLUME_BYTES];
    let (fsid, chunk_uuid, dev_uuid) = btrfs_uuids();
    let files = [fs::btrfs::FormatFile {
        path: "/greeting.txt",
        data: BTRFS_CONTENT,
    }];
    let used = match fs::btrfs::BtrfsVolume::format_writable(
        &mut image, fsid, chunk_uuid, dev_uuid, &files,
    ) {
        Ok(used) => used,
        Err(error) => {
            arch::serial::write_str("protofire: btrfs format FAILED: ");
            arch::serial::write_str(error.as_str());
            arch::serial::write_str("\n");
            return;
        }
    };

    let device: alloc::sync::Arc<dyn block::QueuedBlockDevice> =
        block::MemoryBlockDevice::new(BTRFS_LABEL, image, false);
    match fs::btrfs::BtrfsVolume::open(alloc::vec![device]) {
        Ok(volume) => match namespace.mount("/btrfs", "btrfs", BTRFS_LABEL, volume) {
            Ok(_) => {
                arch::serial::write_str("protofire: btrfs volume built, ");
                arch::serial::write_u32(used as u32);
                arch::serial::write_str(" byte(s) used, mounted at /btrfs\n");
            }
            Err(error) => {
                arch::serial::write_str("protofire: btrfs mount FAILED: ");
                arch::serial::write_str(error.as_str());
                arch::serial::write_str("\n");
            }
        },
        Err(error) => {
            arch::serial::write_str("protofire: the volume the boot built does not open: ");
            arch::serial::write_str(error.as_str());
            arch::serial::write_str("\n");
        }
    }
}

/// Three uuids for the boot's Btrfs volume, folded from the label.
///
/// The format only needs them consistent with each other and with its own
/// items; it never needs them unguessable.  Folding the label through FNV-1a
/// and stepping it per uuid says exactly where they came from, which a random
/// draw could not without an entropy source this boot does not have here.
fn btrfs_uuids() -> ([u8; 16], [u8; 16], [u8; 16]) {
    let label = BTRFS_LABEL.as_bytes();
    let fold = |salt: u8| {
        let mut state: u64 = 0xcbf2_9ce4_8422_2325 ^ salt as u64;
        for &byte in label {
            state ^= byte as u64;
            state = state.wrapping_mul(0x0000_0100_0000_01b3);
        }
        let mut uuid = [0u8; 16];
        for (i, chunk) in uuid.chunks_mut(8).enumerate() {
            let value = state ^ (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            chunk.copy_from_slice(&value.to_le_bytes());
        }
        uuid
    };
    (fold(1), fold(2), fold(3))
}

/// Write the Btrfs volume's file through the mount table, and read it back.
///
/// Two claims in one line, and both matter: the file's **first** bytes are the
/// formatter's, which says the mount resolves and the read works, and the
/// bytes **after** the write are the pattern the boot wrote, which says a
/// `write` reached the VFS, the checksum tree, the free space tree and the
/// superblock -- the path RFC 0015 serves and RFC 0017 made reachable from a
/// boot.
///
/// The write goes through `VNode::write`, which is the call a program makes;
/// a boot that could only call a named method would prove the driver and not
/// the interface.
fn read_the_btrfs(namespace: &fs::MountTable) {
    arch::serial::write_str("protofire: ");
    arch::serial::write_str(BTRFS_PATH);
    arch::serial::write_str(" ");
    let node = match namespace.lookup(BTRFS_PATH) {
        Ok(node) => node,
        Err(_) => {
            arch::serial::write_str("FAILED to find\n");
            return;
        }
    };

    // The bytes the formatter put there, before anything writes.
    let mut built = [0u8; 4096];
    match node.read(0, &mut built) {
        Ok(count) if count == BTRFS_CONTENT.len() && built == *BTRFS_CONTENT => {}
        Ok(count) => {
            arch::serial::write_str("read ");
            arch::serial::write_u32(count as u32);
            arch::serial::write_str(" bytes that are not the volume's\n");
            return;
        }
        Err(error) => {
            arch::serial::write_str("FAILED to read: ");
            arch::serial::write_str(error.as_str());
            arch::serial::write_str("\n");
            return;
        }
    }

    match node.write(0, &BTRFS_WRITE) {
        Ok(count) if count == BTRFS_WRITE.len() => {}
        Ok(count) => {
            arch::serial::write_str("wrote ");
            arch::serial::write_u32(count as u32);
            arch::serial::write_str(" byte(s), not a sector\n");
            return;
        }
        Err(error) => {
            arch::serial::write_str("FAILED to write: ");
            arch::serial::write_str(error.as_str());
            arch::serial::write_str("\n");
            return;
        }
    }

    let mut written = [0u8; 4096];
    match node.read(0, &mut written) {
        Ok(count) if count == BTRFS_WRITE.len() && written == BTRFS_WRITE => {
            arch::serial::write_str("reads back what the boot wrote through the volume it built\n")
        }
        Ok(count) => {
            arch::serial::write_str("read ");
            arch::serial::write_u32(count as u32);
            arch::serial::write_str(" byte(s) that are not the write\n")
        }
        Err(error) => {
            arch::serial::write_str("FAILED to read the write back: ");
            arch::serial::write_str(error.as_str());
            arch::serial::write_str("\n")
        }
    }
}

/// Mount the ISO 9660 disc the boot builds.
///
/// ISO 9660 is read-only, which is why it is the one that proves the namespace
/// rather than the two before it: it cannot be written, so what it holds is
/// what the image was built with, and a read that returns those bytes came from
/// the disc.  The image is built here for the same reason the PyroFS one is.
fn mount_disc(namespace: &mut fs::MountTable) {
    let disc = crate::iso_disc::build();
    let disc_device: alloc::sync::Arc<dyn block::QueuedBlockDevice> =
        block::MemoryBlockDevice::new(ISO_LABEL, disc, true);
    match fs::iso9660::Iso9660Volume::open(disc_device) {
        Ok(volume) => {
            namespace
                .mount("/cdrom", "iso9660", ISO_LABEL, volume)
                .unwrap_or_else(|_| halt());
        }
        Err(_) => {
            arch::serial::write_str("protofire: iso9660 disc FAILED to mount\n");
            halt()
        }
    }
}

/// Read a file off the disc, through the namespace rather than the volume.
///
/// The tmpfs on `/tmp` is empty and the boot's own volume was written by the
/// boot; the disc is the one filesystem whose contents came from an image and
/// cannot have been changed since.  A read that returns those bytes came from
/// the disc, through the mount table, and no other explanation fits.
fn read_the_disc(namespace: &fs::MountTable) {
    arch::serial::write_str("protofire: /cdrom/README.TXT ");
    match namespace.lookup("/cdrom/README.TXT") {
        Ok(node) => {
            let mut buffer = [0u8; 64];
            match node.read(0, &mut buffer) {
                Ok(count)
                    if count == crate::iso_disc::DISC_CONTENT.len()
                        && buffer[..count] == *crate::iso_disc::DISC_CONTENT =>
                {
                    arch::serial::write_str("reads back from the disc\n")
                }
                Ok(count) => {
                    arch::serial::write_str("read ");
                    arch::serial::write_u32(count as u32);
                    arch::serial::write_str(" bytes that are not the disc's\n")
                }
                Err(error) => {
                    arch::serial::write_str("FAILED to read: ");
                    arch::serial::write_str(error.as_str());
                    arch::serial::write_str("\n")
                }
            }
        }
        Err(_) => arch::serial::write_str("FAILED to find\n"),
    }
}

/// Mount the NVMe namespace at `/data`, when the machine has a controller.
///
/// The completion-queue-first order the controller's own bring-up uses is not
/// repeated here because the device arrived complete: `nvme::bring_up` ran
/// before this file did, so what it hands over is a device that has already
/// proven it reads and writes.
///
/// A volume that does not open is **skipped rather than fatal**, and that is a
/// different decision from the disc's above: the boot volume is the one a
/// machine without a disk cannot boot without, and the disc is built here, so
/// either failing leaves a machine that cannot do what it says.  The second
/// disk is a machine fact the host may have left empty, and a boot that halted
/// because of it would be one where pulling a drive stopped the power button.
fn mount_nvme(namespace: &mut fs::MountTable) {
    let Some(device) = crate::nvme::device() else {
        return;
    };
    // The name in the table's line is the **device's**, as the boot volume's
    // is: `(nvme0n1)` says which disk the table resolved, and the label is
    // already in the superblock it opened.
    let name = alloc::string::String::from(device.name());

    // The disk's partition table, read before anything is mounted from it: a
    // real disk puts one first, and the filesystem is inside.  The boot's own
    // NVMe image carries a GPT with the volume in its first partition, so the
    // line this prints is the evidence that the table was read rather than
    // skipped -- a mount that took the device from its first byte would fail
    // on a disk whose first byte is a protective MBR.
    let partitions = fs::partition::read_table(device.as_ref());
    let (source, volume_device) = match partitions {
        Ok(partitions) if !partitions.is_empty() => {
            let first = partitions[0];
            arch::serial::write_str("protofire: nvme partition table: ");
            arch::serial::write_u32(partitions.len() as u32);
            arch::serial::write_str(" partition(s), the first at ");
            arch::serial::write_hex(first.start);
            arch::serial::write_str("\n");
            let slice = block::BlockSliceDevice::new(
                device.name(),
                device.clone(),
                first.offset() / block::BLOCK_SIZE as u64,
                first.length() / block::BLOCK_SIZE as u64,
                device.is_read_only(),
            );
            (
                "partition",
                slice as alloc::sync::Arc<dyn block::QueuedBlockDevice>,
            )
        }
        _ => (
            "whole device",
            device as alloc::sync::Arc<dyn block::QueuedBlockDevice>,
        ),
    };
    arch::serial::write_str("protofire: nvme namespace from the ");
    arch::serial::write_str(source);
    arch::serial::write_str("\n");
    match fs::pyrofs::PyroFs::open(volume_device) {
        Ok(volume) => {
            let volume = fs::pyrofs::PyroFsVolume::new(volume);
            match namespace.mount("/data", "pyrofs", &name, alloc::sync::Arc::new(volume)) {
                Ok(_) => arch::serial::write_str("protofire: nvme namespace mounted at /data\n"),
                Err(error) => {
                    arch::serial::write_str("protofire: nvme namespace FAILED to mount: ");
                    arch::serial::write_str(error.as_str());
                    arch::serial::write_str("\n");
                }
            }
        }
        Err(_) => {
            arch::serial::write_str("protofire: nvme namespace is not a pyrofs volume\n");
        }
    }
}

/// Read a file off the NVMe namespace, through the mount table.
///
/// The same doubt the disc's read answers, and the reason it is worth its own
/// line: the bytes were written by the host into the disk's image, so a read
/// that returns them came off the second disk, through the controller, and no
/// part of this boot wrote them.  A namespace that mounted and cannot read is
/// worse than one that refused to mount, because the first lies to every
/// caller that trusts the table.
fn read_the_nvme(namespace: &fs::MountTable) {
    if crate::nvme::device().is_none() {
        return;
    }
    arch::serial::write_str("protofire: /data/note.txt ");
    match namespace.lookup(NVME_NOTE_PATH) {
        Ok(node) => {
            let mut buffer = [0u8; 64];
            match node.read(0, &mut buffer) {
                Ok(count)
                    if count == NVME_NOTE_CONTENT.len()
                        && buffer[..count] == *NVME_NOTE_CONTENT =>
                {
                    arch::serial::write_str("reads back over nvme\n")
                }
                Ok(count) => {
                    arch::serial::write_str("read ");
                    arch::serial::write_u32(count as u32);
                    arch::serial::write_str(" bytes that are not the namespace's\n")
                }
                Err(error) => {
                    arch::serial::write_str("FAILED to read: ");
                    arch::serial::write_str(error.as_str());
                    arch::serial::write_str("\n")
                }
            }
        }
        Err(_) => arch::serial::write_str("FAILED to find\n"),
    }
}

/// Read the boot's file through the syscall table.
///
/// Three calls, open, read, close, each built the way a program builds one: a
/// number, six argument words, and a value or an error back.  The result is
/// whether the bytes are the ones the image was built with; a caller that wants
/// the reason a boot failed has the console, which is what the boot prints.
///
/// The buffer is a local rather than a fixed address, and it reaches the
/// handler as a borrow.  That is the whole of this function's contribution to
/// safety: nothing here turns a number into a pointer.
pub fn read_greeting_through_syscall() -> bool {
    use crate::syscall::Arguments;
    use ::syscall::SyscallContext;

    // open(path, flags)
    //
    // The identity is the boot's own: the kernel reads its volume as the system
    // label, which is the subject the installed policy allows.  A caller with
    // no identity is unlabelled, and the same policy denies it, which is what
    // the boot's deny case demonstrates rather than asserts.
    let mut context = SyscallContext::new(
        ::syscall::SyscallNumber::Open as usize,
        [0, abi::fs::OPEN_FLAG_READ, 0, 0, 0, 0],
    )
    .with_identity(security::mac::MAC_TYPE_SYSTEM);
    let mut arguments = Arguments {
        context: &mut context,
        path: Some(BOOT_VOLUME_PATH),
        second_path: None,
        buffer: None,
        second_buffer: None,
    };
    // Through the installed registry, not a table this function was handed.
    // The boot's own read is the first call served by the static the boot
    // installed, which is what makes "the registry outlives the boot" a claim
    // with a call behind it.
    let Some(Ok(dispatch)) = crate::syscall::serve(&mut arguments) else {
        return false;
    };
    let descriptor = dispatch.value;

    // read(descriptor, offset, buffer)
    let mut buffer = [0u8; BOOT_VOLUME_CONTENT.len()];
    let mut context = SyscallContext::new(
        ::syscall::SyscallNumber::Read as usize,
        [descriptor, crate::syscall::READ_OFFSET_CURRENT, 0, 0, 0, 0],
    );
    let mut arguments = Arguments {
        context: &mut context,
        path: None,
        second_path: None,
        buffer: Some(&mut buffer),
        second_buffer: None,
    };
    let read_ok = match crate::syscall::serve(&mut arguments) {
        Some(Ok(dispatch)) => {
            dispatch.value == BOOT_VOLUME_CONTENT.len() && buffer == *BOOT_VOLUME_CONTENT
        }
        _ => false,
    };

    // close(descriptor)
    //
    // The close runs even when the read failed: a slot left open in a table
    // this small is the kind of leak that shows up as a limit much later.
    let mut context = SyscallContext::new(
        ::syscall::SyscallNumber::Close as usize,
        [descriptor, 0, 0, 0, 0, 0],
    );
    let mut arguments = Arguments::plain(&mut context);
    let close_ok = matches!(crate::syscall::serve(&mut arguments), Some(Ok(_)));

    read_ok && close_ok && crate::syscall::open_descriptors() == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A device big enough for the probe sector and one volume block.
    fn probe_device_storage() -> alloc::sync::Arc<dyn block::QueuedBlockDevice> {
        let bytes = alloc::vec![0u8; ((BOOT_DISK_PROBE_SECTOR + 1) * 512) as usize];
        block::MemoryBlockDevice::new("probe-disk", bytes, false)
    }

    fn boot_image(seed: u8) -> alloc::vec::Vec<u8> {
        let text = [b'A' + seed, 0];
        fs::pyrofs::PyroFs::build_image(
            "test-volume",
            &[fs::pyrofs::ImageEntry {
                path: "/greeting.txt",
                data: &text,
            }],
        )
        .expect("build a boot image")
    }

    #[test]
    fn a_probe_stays_clear_of_the_filesystem_block() {
        // The probe writes at the disk's far end and the volume is built at
        // block 0.  If the two ever overlap, every boot corrupts its own
        // filesystem in a way the mount would blame on the driver.
        let device = probe_device_storage();
        let mut first = [0u8; 512];
        for (i, byte) in first.iter_mut().enumerate() {
            *byte = i as u8;
        }
        device.write_blocks(0, &first).unwrap();

        probe_device(&device);

        // The probe's bytes are where the constant says, and the volume's
        // first block is still the one the formatter wrote.
        let mut probed = [0u8; 512];
        device
            .read_blocks(BOOT_DISK_PROBE_SECTOR, &mut probed)
            .unwrap();
        assert_eq!(&probed[..BOOT_DISK_PROBE.len()], BOOT_DISK_PROBE);
        let mut after = [0u8; 512];
        device.read_blocks(0, &mut after).unwrap();
        assert_eq!(after, first, "the probe overwrote the volume's first block");
    }

    #[test]
    fn formatting_an_existing_volume_leaves_its_bytes_alone() {
        // QEMU's disk is rebuilt on every boot, so p3 only ever sees the
        // empty-disk path.  This is the other boot, the one where a volume is
        // already there: writing the image again would destroy its contents.
        let first = boot_image(0);
        let second = boot_image(1);
        assert_ne!(first, second, "the two images must differ to test this");
        let device: alloc::sync::Arc<dyn block::QueuedBlockDevice> =
            block::MemoryBlockDevice::new("disk", first.clone(), false);

        let mut before = alloc::vec![0u8; first.len()];
        {
            let mut at = 0;
            while at < first.len() {
                let end = (at + 512).min(first.len());
                device
                    .read_blocks(at as u64 / 512, &mut before[at..end])
                    .unwrap();
                at = end;
            }
        }

        format_if_empty(&device, &second, SOURCE_VIRTIO);

        let mut after = alloc::vec![0u8; first.len()];
        for (at, chunk) in after.chunks_mut(512).enumerate() {
            device.read_blocks(at as u64, chunk).unwrap();
        }
        assert_eq!(after, before, "an existing volume was reformatted");
    }

    #[test]
    fn an_invalid_memory_device_is_not_written() {
        // A memory device that does not already hold a volume fails the open
        // but must not take the virtio-only write path.  The source guard is
        // the only thing standing between it and an erase.
        let image = boot_image(0);
        let blank = alloc::vec![0u8; image.len().max(4096)];
        let device: alloc::sync::Arc<dyn block::QueuedBlockDevice> =
            block::MemoryBlockDevice::new("memory", blank, false);
        format_if_empty(&device, &image, "memory (no virtio-blk on the bus)");
        let mut after = alloc::vec![0u8; image.len().max(4096)];
        for (at, chunk) in after.chunks_mut(512).enumerate() {
            device.read_blocks(at as u64, chunk).unwrap();
        }
        assert_eq!(
            after,
            alloc::vec![0u8; after.len()],
            "memory fallback was written"
        );
    }

    #[test]
    fn an_empty_virtio_disk_gets_the_image_written() {
        // The first-boot path, on the only branch that writes.  Without this
        // the guard test above could pass by never writing at all.
        let image = boot_image(2);
        let blank = alloc::vec![0u8; image.len().max(4096)];
        let device: alloc::sync::Arc<dyn block::QueuedBlockDevice> =
            block::MemoryBlockDevice::new("disk", blank, false);
        format_if_empty(&device, &image, SOURCE_VIRTIO);
        assert!(
            fs::pyrofs::PyroFs::open(device).is_ok(),
            "the disk was not formatted"
        );
    }

    #[test]
    fn btrfs_uuids_are_stable_and_distinct() {
        let (a, b, c) = btrfs_uuids();
        assert_ne!(a, [0u8; 16]);
        assert_ne!(b, [0u8; 16]);
        assert_ne!(c, [0u8; 16]);
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_ne!(a, c);
        assert_eq!(btrfs_uuids(), (a, b, c), "a fold of a label must be stable");
    }

    #[test]
    fn the_boot_makes_the_guest_home_under_data() {
        let namespace = fs::MountTable::new();
        let volume = alloc::sync::Arc::new(fs::TmpFsVolume::new("tmpfs", 64 * 1024));
        namespace
            .mount("/", "tmpfs", "memory", volume)
            .expect("mount tmpfs");
        ensure_user_home(&namespace);
        assert!(namespace.lookup("/data/users/guest").is_ok());
        assert!(namespace.lookup("/data/users/guest/documents").is_ok());
        assert!(namespace.lookup("/data/users/guest/downloads").is_ok());
        // A second boot over an existing home leaves it alone.
        ensure_user_home(&namespace);
        assert!(namespace.lookup("/data/users/guest").is_ok());
    }

    #[test]
    fn the_version_check_uses_the_builds_version() {
        let mut right = alloc::format!("protofire {}\n", abi::system::VERSION);
        assert!(is_the_builds_version(right.as_bytes()));
        right.clear();
        assert!(!is_the_builds_version(b"not the build's version\n"));
        assert!(!is_the_builds_version(b""));
    }

    #[test]
    fn the_tick_count_check_needs_a_positive_decimal() {
        assert!(is_a_tick_count(b"123\n"));
        assert!(!is_a_tick_count(b"0\n"));
        assert!(!is_a_tick_count(b"12x\n"));
        assert!(!is_a_tick_count(b"123"));
    }

    #[test]
    fn the_service_state_line_names_the_state_it_read() {
        assert_eq!(service_state_outcome(true, b"frozen\n"), "reads frozen\n");
        assert_eq!(
            service_state_outcome(false, b"installed\n"),
            "reads installed, not frozen\n"
        );
        assert_eq!(
            service_state_outcome(true, b"installed\n"),
            "reads another state\n"
        );
        assert_eq!(
            service_state_outcome(false, b"frozen\n"),
            "reads another state\n"
        );
    }
}
