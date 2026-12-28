//! tools/xtask/src/build.rs
//!
//! Building an image and booting it: the whole of this tool's contact with the
//! outside world.
//!
//! Two external processes and no third.  `cargo` builds the kernel and
//! `qemu-system-*` runs it, and both are here rather than in `main` because
//! everything that shells out is something a unit test cannot call, and the
//! split is what leaves the decision half testable.

use std::io::BufReader;
use std::io::IsTerminal;
use std::io::Write as _;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Stdio;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;

use anyhow::anyhow;

use crate::machine::Machine;

/// The disk a boot is given: 1 MiB, which is more than the boot reads and
/// enough that the driver's first writes cannot fail for want of space.
const DISK_BYTES: usize = 1024 * 1024;

/// The volume the NVMe namespace carries, and the file the boot reads back.
///
/// Two copies of each, here and in `kernel/src/volume.rs`, for the same reason
/// the boot volume's label is two copies: the disk is formatted **here** and
/// the read-back line is what polices the pairing.
const NVME_VOLUME_LABEL: &str = "nvme";
const NVME_NOTE_PATH: &str = "/note.txt";
const NVME_NOTE_CONTENT: &[u8] = b"written by the host, read over nvme";
/// The readme inside the guest's documents directory on the NVMe volume,
/// whose root is mounted at `/data`.
const NVME_README_PATH: &str = "/users/guest/documents/readme.txt";
/// What that readme says.
const HOME_README_CONTENT: &[u8] = b"User data lives under /data/users/guest.\n";
/// The welcome file inside the guest's downloads directory on the NVMe volume.
const NVME_WELCOME_PATH: &str = "/users/guest/downloads/welcome.txt";
/// What that welcome says.
const HOME_WELCOME_CONTENT: &[u8] = b"Downloads for the guest user.\n";
/// The readme at the same home on the boot volume, which owns `/data` when a
/// machine has no NVMe controller.
const BOOT_HOME_README_PATH: &str = "/data/users/guest/documents/readme.txt";
/// The welcome file at that home.
const BOOT_HOME_WELCOME_PATH: &str = "/data/users/guest/downloads/welcome.txt";

/// The disk the NVMe controller is given: 16 MiB.
///
/// A namespace's block count is what the probe reads back, so the number has to
/// be large enough that the size in the Identify answer is unambiguous, and
/// small enough that creating the file costs nothing.  16 MiB is 32768 blocks
/// of 512 bytes, which is not a power of two in the answer's low bytes and so
/// cannot be confused with the zeroed memory around it.
const NVME_DISK_BYTES: usize = 16 * 1024 * 1024;
/// Extra capacity the boot images carry beyond their fixed entries.
///
/// The boot makes `/apps`, `/data` and the guest home under `/data` at run
/// time, and a shell writes user files there.  `build_image` sizes the inode
/// and dirent tables to exactly the entries it is handed, so a boot image
/// with no headroom answered `OutOfMemory` on `/data/users`; these reserve
/// enough slots and data blocks for the home tree and ordinary user files.
const BOOT_VOLUME_EXTRA_INODES: usize = 64;
const BOOT_VOLUME_EXTRA_DIR_ENTRIES: usize = 128;
const BOOT_VOLUME_EXTRA_DATA_BLOCKS: usize = 256;

/// The disk the SATA controller is given: 32 MiB.
///
/// A different size from the NVMe disk on purpose: two disks whose capacities
/// read the same would make the boot's two identify lines indistinguishable,
/// and a reader checking one against the other would be guessing.
const SATA_DISK_BYTES: usize = 32 * 1024 * 1024;

/// The SATA disk's far block, as the kernel's probe expects to find it.
///
/// Two copies of one constant, here and in `kernel/src/ahci.rs`, for the same
/// reason the NVMe disk's magic is two copies: a read the driver could
/// satisfy from its own memory is not evidence.  Drift and the read answers
/// garbage and the gate goes red.
const SATA_DISK_MAGIC: &[u8; 8] = b"PFATAH01";

/// The disk the USB storage device is given: 33 MiB.
///
/// A third size, so the MSC driver's geometry line names a number the other
/// two disks' lines cannot be confused with.
///
/// 33 and not 8, because a stick now carries a **filesystem**: the hotplug
/// path identifies the volume and mounts it, and a blank image has no
/// superblock to identify.  `mkfs.vfat -F 32` warns below 33 MiB that the
/// cluster count is under the format's suggested minimum, and a check that
/// shipped a warning-producing volume would be proving the driver on a shape
/// the format's own tool calls marginal.
const USB_DISK_BYTES: usize = 33 * 1024 * 1024;

/// The disk's first block, as the kernel's probe expects to find it.
///
/// Two copies of one constant, here and in `kernel/src/nvme.rs`, for the same
/// reason the volume's label is two copies: a read the kernel could satisfy
/// from its own memory is not evidence, so the disk says something only the
/// **host** wrote, and the boot's line is what polices the pairing.  Drift and
/// the read answers garbage and the gate goes red.
const NVME_DISK_MAGIC: &[u8; 8] = b"PFNVME01";

/// The volume's label and the greeting file, as the kernel's own constants
/// name them.
///
/// Two copies of each string, here and in `kernel/src/volume.rs`, because
/// the disk is formatted **here**, before the machine runs, and the kernel's
/// self-check reads back the constant it carries.  The boot's read-back line
/// is what polices the pairing: drift and the gate goes red.
const VOLUME_LABEL: &str = "protofire";
const GREETING_PATH: &str = "/greeting.txt";
const GREETING_CONTENT: &[u8] = b"the quick brown pyrofox";
const INIT_PATH: &str = "/system/bin/init";
const SHELL_PATH: &str = "/system/bin/shell";
const SERVICE_MANAGER_PATH: &str = "/system/bin/service_manager";
/// The path the system-test program spawns its own helper copy from.
const SYSTEST_PATH: &str = "/system/bin/systest";
/// The file that tells the system-test program which suite to run, because
/// the kernel's first-program path takes no arguments.
const SYSTEST_SUITE_PATH: &str = "/system/systest-suite";

/// The profile every boot's `init` is built in.
///
/// One constant because the build and the read have to name the same
/// directory: the first version built the default profile and read the
/// release one, which a tree that had never built it by hand could not
/// satisfy, the gate failed with "no such file" on a clean clone and only
/// passed on a machine where an earlier manual build had left the file.
const INIT_PROFILE: &str = "release";

/// CPUs a load boot starts.  The gate compares this with what the guest
/// reports, so the build argument and the assertion cannot drift apart.
pub(crate) const LOAD_SMP: u8 = 4;

/// Which system-test cases the guest program runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, clap::ValueEnum)]
pub(crate) enum SystestSuite {
    /// The small cases every bootable machine runs in p2.
    Quick,
    /// The quick cases plus the heavier ones p3 runs.
    Full,
}

/// Which program the kernel execs first, and how many CPUs the image gets.
///
/// The kernel's first path is a compile-time constant, so a load boot selects
/// its program by placing the load ELF at `INIT_PATH` in a variant image: the
/// normal boot's image, its log and its `-smp 2` stay byte-for-byte the same.
/// The load boot asks for four CPUs, which every machine can start, so the
/// cases contend on more than one hart.
#[derive(Clone, Copy)]
pub(crate) enum BootMode {
    /// The shipped boot: `init` at `INIT_PATH`, two CPUs.
    Normal,
    /// The load boot: the load program at `INIT_PATH`, four CPUs.
    Load,
    /// The interactive boot: the shell at `INIT_PATH`, two CPUs.  No scripted
    /// keys and no gate rows; a person drives it through the host's stdin.
    Interactive,
    /// The system-test boot: `systest` at `INIT_PATH`, two CPUs, the suite
    /// named by a file the image carries.
    Systest(SystestSuite),
}

impl BootMode {
    fn smp(self) -> u8 {
        match self {
            Self::Normal | Self::Interactive | Self::Systest(_) => 2,
            Self::Load => LOAD_SMP,
        }
    }

    fn is_load(self) -> bool {
        matches!(self, Self::Load)
    }

    fn is_interactive(self) -> bool {
        matches!(self, Self::Interactive)
    }

    fn is_systest(self) -> bool {
        matches!(self, Self::Systest(_))
    }

    fn systest_suite(self) -> Option<SystestSuite> {
        match self {
            Self::Systest(suite) => Some(suite),
            _ => None,
        }
    }
}

/// The linker script every machine's `init` is linked with.
///
/// One constant, and not a per-machine table: the script carries no machine
/// fact.  It fixes the base the kernel's user window computes and lets the
/// target triple choose the container, which is why `arch/<machine>/`, where
/// the kernel's scripts live, because their load addresses *are* their
/// machines' loader conventions, is the wrong home for this one.
const INIT_LINKER_SCRIPT: &str = "apps/init/linker.ld";

/// Build one program crate for `machine`'s target, answering the ELF's bytes.
///
/// The program's own linker script fixes its base, and its Rust flags are
/// named here rather than in a config so the kernel's are not inherited: a
/// program links as PIC, because its window base is far past the absolute
/// relocations a static build would emit, and the precompiled core the
/// sysroot carries is built with the default code model, which the program's
/// own CGUs must not contradict.  Every shipped program goes through here
/// `init` and, since the tree carried two, `shell`, so their images share
/// one construction and one set of flags rather than two.
fn build_program(machine: Machine, package: &str) -> Result<Vec<u8>> {
    // The image is a PIE container with `relocation-model=pic` alone, and a
    // PIE's calls to its own library symbols go through a GOT whose slots
    // are filled by `R_X86_64_RELATIVE` relocations the kernel's loader does
    // not apply, measured: the first program big enough to make the linker
    // route a `bcmp` through the GOT died on its first comparison, at
    // address 0.  `-no-pie` resolves those slots at link time, which is
    // honest for an image whose load address the linker script fixes anyway;
    // the kernel's own build, which does relocate, is a different command
    // and does not inherit this one's flags.
    let rustflags = format!(
        "-C link-arg=-T{INIT_LINKER_SCRIPT} -C link-arg=--strip-debug \
         -C relocation-model=pic -C link-arg=-no-pie"
    );
    let mut command = Command::new("cargo");
    command
        .args(["build", "--offline", "-p"])
        .arg(package)
        .arg("--target")
        .arg(machine.triple())
        .args(["--profile", INIT_PROFILE])
        .env("RUSTFLAGS", &rustflags);
    if !command
        .status()
        .context("running cargo build for apps/init")?
        .success()
    {
        bail!("cargo build failed for {} on {}", package, machine.triple());
    }
    let elf = target_dir()
        .join(machine.triple())
        .join(INIT_PROFILE)
        .join(package);
    std::fs::read(&elf)
        .with_context(|| format!("reading the built {} at {}", package, elf.display()))
}

/// Where cargo put the target tree, which is not always `target/`.
///
/// A caller that sets `CARGO_TARGET_DIR` puts every build there, and this
/// tree's own verification sets it to keep a stale `target/doc` out of the
/// way.  Reading it here is what keeps the image and programs this tool boots
/// the ones cargo just built: the two disagreed once, and the gate booted the
/// previous build or failed on a file that existed where cargo did not put it.
fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target"))
}

/// Where cargo puts the image for a target and profile.
fn image_path(machine: Machine, profile: &str) -> PathBuf {
    target_dir()
        .join(machine.triple())
        .join(profile)
        .join("bootloader")
}

/// Build the image for one machine.
pub(crate) fn build(machine: Machine, profile: &str) -> Result<()> {
    let mut command = Command::new("cargo");
    command
        .args(["build", "--offline", "-p", "bootloader", "--target"])
        .arg(machine.triple());
    if profile == "release" {
        command.arg("--release");
    }
    let status = command
        .status()
        .context("running cargo build for the bootloader")?;
    if !status.success() {
        bail!("cargo build failed for {}", machine.triple());
    }

    let image = image_path(machine, profile);
    if !image.exists() {
        bail!("the build succeeded but no image is at {}", image.display());
    }
    Ok(())
}

/// Boot one machine's image, returning the serial log's text.
///
/// The timeout is not a failure: this kernel halts rather than exiting, so a
/// machine that is still running when the clock expires is the expected
/// outcome.  What the caller does with the log is where success is decided.
///
/// `follow` is for a person at a terminal.  It streams newly written serial
/// bytes to stdout while the machine runs, because a boot that prints for
/// sixty seconds into a file and dumps it at the end reads as a hang to the
/// person waiting.  The file is still the returned log: the gate asserts
/// against the same bytes the terminal showed, and a `log` path keeps its
/// copy.  Gates pass `false` so their own verdicts are not buried in a log.
pub(crate) fn run(
    machine: Machine,
    profile: &str,
    timeout: u64,
    log: Option<&Path>,
    follow: bool,
) -> Result<Boot> {
    run_inner(
        machine,
        profile,
        timeout,
        log,
        None,
        BootMode::Normal,
        follow,
        None,
    )
}

/// Boot a machine with the load program as its first process on four CPUs.
///
/// The returned log is what the per-case verdict matcher reads; everything
/// else about the boot, including the deadline rule, is `run`'s.
pub(crate) fn run_load(machine: Machine, profile: &str, timeout: u64) -> Result<Boot> {
    run_inner(
        machine,
        profile,
        timeout,
        None,
        None,
        BootMode::Load,
        false,
        None,
    )
}

/// Boot a machine with the system-test program as its first process.
///
/// The suite is named by a file in the image, because the kernel's
/// first-program path takes no arguments.  The returned log is what the
/// per-case verdict matcher reads; everything else about the boot, including
/// the deadline rule, is `run`'s.
pub(crate) fn run_systest(
    machine: Machine,
    profile: &str,
    timeout: u64,
    suite: SystestSuite,
) -> Result<Boot> {
    run_inner(
        machine,
        profile,
        timeout,
        None,
        None,
        BootMode::Systest(suite),
        false,
        None,
    )
}

/// Boot the shell as the machine's first program and give the terminal to a
/// person.
///
/// There is no deadline: a shell session ends when its `exit` command ends the
/// process or when the host's stdin reaches EOF.  `run_inner` still streams
/// the serial log, and quits QMP when the guest reports that its programs are
/// gone, so neither path leaves a machine behind.  Machines without a keyboard
/// are refused here rather than started with no way to type into them.
pub(crate) fn run_shell(machine: Machine, profile: &str) -> Result<Boot> {
    run_shell_inner(machine, profile, None, 0)
}

/// Boot the same shell, but type a fixed script instead of reading a terminal.
///
/// The gate needs the same image, the same keyboard and the same resident
/// shell as a person gets, with one difference: its keys are known in advance
/// and it has to finish.  `timeout` is a real deadline here -- a shell that
/// never sees `exit` must fail the gate rather than hold it -- while a person's
/// `run_shell` keeps the unbounded session it had.
pub(crate) fn run_shell_scripted(
    machine: Machine,
    profile: &str,
    script: &str,
    timeout: u64,
) -> Result<Boot> {
    run_shell_inner(machine, profile, Some(script), timeout)
}

fn run_shell_inner(
    machine: Machine,
    profile: &str,
    script: Option<&str>,
    timeout: u64,
) -> Result<Boot> {
    // No keyboard check: the terminal is the serial line, and every machine
    // this tree boots has one.  The xHCI keyboard is what the old sendkey
    // bridge needed, and the interactive path stopped using it.
    run_inner(
        machine,
        profile,
        timeout,
        None,
        None,
        BootMode::Interactive,
        script.is_none(),
        script,
    )
}

/// Boot a machine, and run `during` once a chosen line appears in its log.
///
/// The hook is how the hotplug check reaches a **running** machine: an unplug
/// has to happen while the ticks are still firing, because a halted machine has
/// no tick left to drain the controller's event ring.  Doing it from outside
/// this function would mean a second copy of every step below -- the disk
/// files, the monitor socket, the monitor's stdin -- and two copies of a boot
/// is two things to keep in step.
pub(crate) fn run_with_hotplug(
    machine: Machine,
    profile: &str,
    timeout: u64,
    wait_for: &str,
) -> Result<crate::hotplug::HotplugReport> {
    let boot = run_inner(
        machine,
        profile,
        timeout,
        None,
        Some(wait_for),
        BootMode::Normal,
        false,
        None,
    )?;
    Ok(crate::hotplug::HotplugReport { log: boot.log })
}

// Eight inputs, each from a different caller's concern, and this is the one
// place they meet.  Keeping them positional means a caller has to name every
// one: a struct with convenient defaults could let a gate forget a deadline.
#[allow(clippy::too_many_arguments)]
fn run_inner(
    machine: Machine,
    profile: &str,
    timeout: u64,
    log: Option<&Path>,
    hotplug_after: Option<&str>,
    mode: BootMode,
    follow: bool,
    shell_script: Option<&str>,
) -> Result<Boot> {
    build(machine, profile)?;

    let image = image_path(machine, profile);

    // The disk the machine boots with.  A file rather than a constant buffer:
    // the driver writes to it, and QEMU refuses a `raw` drive over a file that
    // does not exist unless it is told to create one, so the file is created
    // here, sized to what a boot's writes can reach.
    let disk = std::env::temp_dir().join(format!(
        "protofire-{}-{}.disk",
        machine.triple(),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&disk);

    // The NVMe controller's own disk.  Separate from the one above for the
    // reason the machine's arguments give: the virtio driver mounts that one,
    // and the NVMe probe reads this one to prove the controller rather than to
    // mount a second volume.  It is left empty, so what the probe reads back is
    // whatever the device holds rather than something this tool wrote, and it
    // is only created for the machine that has the controller.
    let nvme_disk = std::env::temp_dir().join(format!(
        "protofire-{}-{}.nvme",
        machine.triple(),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&nvme_disk);
    let sata_disk = std::env::temp_dir().join(format!(
        "protofire-{}-{}.sata",
        machine.triple(),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&sata_disk);
    let usb_disk = std::env::temp_dir().join(format!(
        "protofire-{}-{}.usb",
        machine.triple(),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&usb_disk);
    if machine.has_xhci() {
        std::fs::write(&usb_disk, vec![0u8; USB_DISK_BYTES])
            .with_context(|| format!("creating the USB disk at {}", usb_disk.display()))?;
        // A FAT32 volume with one file, made by the tool that owns the format.
        //
        // The stick used to be blank, which was enough while the driver only
        // probed its geometry.  It is not enough now: the hotplug path
        // identifies the volume's filesystem and mounts it, so the stick has
        // to carry one, and a superblock this tree's own formatter wrote would
        // prove only that the reader agrees with the writer.  `mkfs.vfat` and
        // `mcopy` are the same foreign judge `scripts/check-fat32-image.sh`
        // uses, applied to the volume a boot mounts.
        format_usb_disk(&usb_disk)
            .with_context(|| format!("formatting the USB disk at {}", usb_disk.display()))?;
    }

    // The file QEMU's WAV backend writes what the codec's voice produced into.
    //
    // This is the audio path's evidence and it lives outside the guest on
    // purpose: the driver's log line says it wrote the samples, which is the
    // driver's claim about itself, and this file is the host's observation of
    // the same event.  Only the second can say a tone was actually played, and
    // only its frequency can say the codec was told the right rate.  The same
    // shape as the screen's screendump and the USB disk's host-side read.
    let audio_path = std::env::temp_dir().join(format!(
        "protofire-{}-{}.wav",
        machine.triple(),
        std::process::id()
    ));
    let _ = std::fs::remove_file(&audio_path);

    if machine.has_ahci() {
        // The far block is the magic the kernel's probe reads back, and the
        // rest is left as the device holds it: nothing mounts this disk yet,
        // and a probe that read a volume it built itself would prove nothing.
        let mut sata_bytes = vec![0u8; SATA_DISK_BYTES];
        let magic_at = SATA_DISK_BYTES - 512;
        sata_bytes[magic_at..magic_at + SATA_DISK_MAGIC.len()].copy_from_slice(SATA_DISK_MAGIC);
        std::fs::write(&sata_disk, sata_bytes)
            .with_context(|| format!("creating the SATA disk at {}", sata_disk.display()))?;
    }

    if machine.has_nvme() {
        // A real volume at the front, so the namespace the boot mounts over
        // this controller has something in it to read; and the magic at the
        // far block, because block zero of a filesystem is its superblock.
        // The kernel reads the magic back from the last block and reads the
        // file through the mount, and each line polices one pairing.
        // The guest home is part of the image rather than created by the
        // boot: both volumes carry the same home, and a boot that only reads
        // them needs no directory creation before the programs start.
        let nvme_volume = fs::pyrofs::PyroFs::build_image_with_headroom(
            NVME_VOLUME_LABEL,
            &[
                fs::pyrofs::ImageEntry {
                    path: NVME_NOTE_PATH,
                    data: NVME_NOTE_CONTENT,
                },
                fs::pyrofs::ImageEntry {
                    path: NVME_README_PATH,
                    data: HOME_README_CONTENT,
                },
                fs::pyrofs::ImageEntry {
                    path: NVME_WELCOME_PATH,
                    data: HOME_WELCOME_CONTENT,
                },
            ],
            BOOT_VOLUME_EXTRA_INODES,
            BOOT_VOLUME_EXTRA_DIR_ENTRIES,
            BOOT_VOLUME_EXTRA_DATA_BLOCKS,
        )
        .map_err(|error| anyhow!("building the NVMe volume failed: {error:?}"))?;
        // A **partitioned** disk, because that is what a real one is: a GPT at
        // the front and the volume inside its first partition.  The boot has
        // to read the table to find the volume, which is the whole point of
        // `fs/src/partition.rs` -- a mount that took the device from its first
        // byte would read the protective MBR as a filesystem and fail.
        let mut nvme_bytes = vec![0u8; NVME_DISK_BYTES];
        let first_sector = 2048u64;
        let partition_bytes =
            (nvme_volume.len().min(NVME_DISK_BYTES - 4096) as u64).div_ceil(512) * 512;
        let volume_at = first_sector as usize * 512;
        let volume_len = (partition_bytes as usize).min(NVME_DISK_BYTES - volume_at);
        nvme_bytes[volume_at..volume_at + volume_len].copy_from_slice(&nvme_volume[..volume_len]);
        // The table is written by `fs`, which reads it: one opinion about the
        // format rather than two.
        fs::partition::write_gpt(
            &mut nvme_bytes,
            first_sector,
            partition_bytes / 512,
            // The Linux filesystem data GUID.
            [
                0xAF, 0x3D, 0xC6, 0x0F, 0x83, 0x84, 0x72, 0x47, 0x8E, 0x79, 0x3D, 0x69, 0xD8, 0x47,
                0x7D, 0xE4,
            ],
        )
        .map_err(|error| anyhow!("writing the NVMe disk's partition table failed: {error:?}"))?;
        let magic_at = NVME_DISK_BYTES - 512;
        nvme_bytes[magic_at..magic_at + NVME_DISK_MAGIC.len()].copy_from_slice(NVME_DISK_MAGIC);
        std::fs::write(&nvme_disk, nvme_bytes)
            .with_context(|| format!("creating the NVMe disk at {}", nvme_disk.display()))?;
    }

    // The volume, formatted **here**: the greeting the boot's self-check reads
    // back, and `/system/bin/init`, the compiled program the kernel execs from
    // its own filesystem.  A PyroFS image built on the host from the same crate
    // the kernel mounts, the disk file is the delivery channel, and the
    // kernel's `format_if_empty` finds it already a volume.
    // The first program is `init` on a normal boot and `load` on a load boot.
    // Both are placed at `INIT_PATH`, the path the kernel execs from its
    // compile-time constant; whichever is not first is still built so the two
    // images differ only in which bytes that one path holds.  A load boot puts
    // `init` at its own path too, so the load program could spawn it, but the
    // program does not: the verdict lines are the load's alone.
    let init = build_program(machine, "init")?;
    let shell = build_program(machine, "shell")?;
    let service_manager = build_program(machine, "service_manager")?;
    let load = if mode.is_load() {
        Some(build_program(machine, "load")?)
    } else {
        None
    };
    let systest = if mode.is_systest() {
        Some(build_program(machine, "systest")?)
    } else {
        None
    };
    // The interactive image puts the shell where `init` or `load` would be.
    // Its parent is then zero, which is the shell's own signal to stay: the
    // shipped image still starts `init`, and no other program changes.  A
    // system-test image puts `systest` there, and also at its own path so a
    // case can spawn a copy of it.
    let first = if mode.is_interactive() {
        &shell
    } else if let Some(load) = load.as_ref() {
        load
    } else if let Some(systest) = systest.as_ref() {
        systest
    } else {
        &init
    };
    let mut volume_entries = vec![
        fs::pyrofs::ImageEntry {
            path: GREETING_PATH,
            data: GREETING_CONTENT,
        },
        fs::pyrofs::ImageEntry {
            path: INIT_PATH,
            data: first,
        },
        fs::pyrofs::ImageEntry {
            path: SHELL_PATH,
            data: &shell,
        },
        fs::pyrofs::ImageEntry {
            path: SERVICE_MANAGER_PATH,
            data: &service_manager,
        },
        // The `/data` home belongs to the image: a machine with an NVMe
        // controller mounts that volume over `/data`, and one without reads
        // the boot volume's `/data` directory, so both carry the same tree.
        fs::pyrofs::ImageEntry {
            path: BOOT_HOME_README_PATH,
            data: HOME_README_CONTENT,
        },
        fs::pyrofs::ImageEntry {
            path: BOOT_HOME_WELCOME_PATH,
            data: HOME_WELCOME_CONTENT,
        },
    ];
    if let Some(systest) = systest.as_ref() {
        volume_entries.push(fs::pyrofs::ImageEntry {
            path: SYSTEST_PATH,
            data: systest,
        });
        let suite: &[u8] = match mode.systest_suite() {
            Some(SystestSuite::Full) => b"full\n",
            _ => b"quick\n",
        };
        volume_entries.push(fs::pyrofs::ImageEntry {
            path: SYSTEST_SUITE_PATH,
            data: suite,
        });
    }
    let volume = fs::pyrofs::PyroFs::build_image_with_headroom(
        VOLUME_LABEL,
        &volume_entries,
        BOOT_VOLUME_EXTRA_INODES,
        BOOT_VOLUME_EXTRA_DIR_ENTRIES,
        BOOT_VOLUME_EXTRA_DATA_BLOCKS,
    )
    .map_err(|error| anyhow!("building the PyroFS volume failed: {error:?}"))?;
    let mut disk_bytes = vec![0u8; DISK_BYTES];
    let volume_len = volume.len().min(DISK_BYTES);
    disk_bytes[..volume_len].copy_from_slice(&volume[..volume_len]);
    std::fs::write(&disk, disk_bytes.as_slice())
        .with_context(|| format!("creating the disk at {}", disk.display()))?;
    let machine_arguments = machine.qemu_arguments(
        &disk,
        &nvme_disk,
        &sata_disk,
        &usb_disk,
        &audio_path,
        mode.smp(),
    );
    if machine_arguments.is_empty() {
        bail!(
            "{} has no boot arguments yet: its image cannot be booted, so there is \
             nothing to assert about it",
            machine.triple()
        );
    }

    // The log is a file rather than a pipe: QEMU writes to it until it is
    // killed, and reading a pipe to end-of-file would block on a guest that
    // never exits.
    let log_path = match log {
        Some(path) => path.to_path_buf(),
        None => std::env::temp_dir().join(format!(
            "protofire-{}-{}.log",
            machine.triple(),
            std::process::id()
        )),
    };
    if log_path.exists() {
        std::fs::remove_file(&log_path).ok();
    }

    let mut command = Command::new(machine.qemu());
    // The QMP socket the virtio keyboard's key is typed through.
    //
    // The monitor's `sendkey` names no console, so it reaches the first
    // console-less input handler -- the USB keyboard.  `input-send-event` is
    // the one that names a console, and its `device` argument is the console
    // the machine bound that keyboard to; the two keyboards are therefore
    // typed through two different channels, each one addressed to its own.
    let qmp_path = std::env::temp_dir().join(format!(
        "protofire-{}-{}.qmp",
        machine.triple(),
        std::process::id()
    ));
    // The socket is opened for the keyboard's key and the screen's screendump,
    // and now for the tone's file as well.  A machine is given it when it has
    // any of the three things that need it.
    if machine.has_xhci() || machine.has_gpu() || machine.has_audio() || mode.is_interactive() {
        let _ = std::fs::remove_file(&qmp_path);
        command.arg("-qmp");
        command.arg(format!(
            "unix:path={},server=on,wait=off",
            qmp_path.display()
        ));
    }

    // Where the sweep of the machine's screen goes.
    //
    // A PPM written by QEMU's own `screendump`, which reads the **host's**
    // image of a scanout rather than anything the guest says about it.  That is
    // the whole point of it: a boot's line is the driver's claim and a
    // screendump is the device's state, and only the second can say a pixel
    // reached a display.  A machine with no GPU has no screen and no file.
    let screen_path = machine.has_gpu().then(|| {
        std::env::temp_dir().join(format!(
            "protofire-{}-{}.ppm",
            machine.triple(),
            std::process::id()
        ))
    });
    if let Some(path) = screen_path.as_ref() {
        let _ = std::fs::remove_file(path);
    }
    command
        .args(&machine_arguments)
        .arg("-kernel")
        .arg(&image)
        .args(["-display", "none", "-no-reboot", "-no-shutdown"]);

    if mode.is_interactive() {
        // The terminal is the serial port, the way xv6's `-nographic` and the
        // previous tree's `make run` made it: QEMU's stdio character device
        // puts a terminal in raw mode and carries the person's bytes to the
        // guest's UART.  The monitor cannot ride stdio beside it, so the QMP
        // socket is the only channel left and it is the one that quits.
        //
        // `-nographic` is what puts the host terminal in raw mode, so a
        // keystroke reaches the guest without waiting for Enter and the host
        // does not echo it twice, and it leaves Ctrl-A X as a way out of a
        // session whose guest stopped answering.  `-monitor none` keeps the
        // monitor it would otherwise mux onto the line off it: the serial
        // port owns stdio here, and the QMP socket is the quit channel.
        //
        // stdout is piped rather than inherited: this process has to see the
        // guest's last line to know the session ended, and it tees the same
        // bytes back to the terminal so a person sees them once.
        command.args(["-nographic", "-monitor", "none"]);
        command.arg("-serial").arg("stdio");
        command.stdout(Stdio::piped());
        if shell_script.is_some() {
            // The gate writes its script and keeps the pipe open.
            command.stdin(Stdio::piped());
        } else {
            // A person's terminal.  QEMU reads it directly, so this process
            // never sits between the keyboard and the guest.
            command.stdin(Stdio::inherit());
        }
        command.stderr(Stdio::inherit());
    } else {
        command
            .arg("-serial")
            .arg(format!("file:{}", log_path.display()))
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        // The keyboard's report, typed by the **monitor**: a gate that waited
        // for a human to press a key would never run twice the same way, and
        // the monitor's `sendkey` is what makes a key arrive on a machine
        // nobody is touching.  The monitor rides stdio (the serial console
        // rides its file), the keys are sent once the boot is well past the
        // program exercise that reads the console -- a report still in the
        // queue then would be bytes that exercise's `ReadConsole` check did
        // not expect -- and the two keys are `a` then `b`, so a reader can
        // tell the reports apart.  A machine with no keyboard is not given a
        // monitor at all.
        if machine.has_xhci() {
            command.args(["-monitor", "stdio"]);
            command.stdin(Stdio::piped());
        }
    }

    // A person's interactive boot owns this terminal while it runs.
    //
    // The mode is set after the build and before the spawn: the build takes
    // seconds, and a terminal left raw that long would swallow what was
    // typed at it.  A gate's stdin is a pipe and is not a terminal, so the
    // scripted path never reaches `stty` at all.
    let _terminal =
        (mode.is_interactive() && shell_script.is_none() && std::io::stdin().is_terminal())
            .then(crate::terminal::Terminal::raw);

    let mut child = command
        .spawn()
        .with_context(|| format!("starting {}", machine.qemu()))?;

    // The terminal's two halves, when this boot has one.
    //
    // QEMU writes the serial output to its stdout, and this process has to
    // read it twice: once to show it to the person and once to append it to the
    // log the loop watches.  A reader thread does both and ends at QEMU's
    // end-of-file, so the log is complete when the thread is joined.
    let terminal_reader = if mode.is_interactive() {
        let mut qemu_stdout = child.stdout.take().expect("the serial port's stdout");
        let path = log_path.clone();
        let echo = follow;
        Some(std::thread::spawn(move || {
            use std::io::Read;
            use std::io::Write;
            let _ = std::fs::remove_file(&path);
            let mut log = std::fs::File::create(&path).ok();
            let mut screen = std::io::stdout().lock();
            let mut chunk = [0u8; 4096];
            loop {
                match qemu_stdout.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(read) => {
                        if let Some(log) = log.as_mut() {
                            let _ = log.write_all(&chunk[..read]);
                            let _ = log.flush();
                        }
                        if echo {
                            // A terminal closed under the boot is not a boot
                            // failure; the file keeps the whole log either way.
                            if screen.write_all(&chunk[..read]).is_err() {
                                return;
                            }
                            let _ = screen.flush();
                        }
                    }
                    Err(_) => break,
                }
            }
        }))
    } else {
        None
    };

    // The gate's script, written to the serial line once the shell says it is
    // ready.  The pipe stays open: closing QEMU's stdin would look to the
    // character device like the terminal going away, and this boot ends on the
    // guest's own `exit`, not on an end-of-file.
    if let Some(script) = shell_script.map(str::to_owned) {
        let mut stdin = child.stdin.take().expect("the serial port's stdin");
        let log_for_ready = log_path.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            use std::io::Seek;
            use std::io::Write;
            for _ in 0..600 {
                if std::fs::read_to_string(&log_for_ready)
                    .map(|text| text.contains("protofire: interactive shell ready"))
                    .unwrap_or(false)
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            for line in script.lines() {
                // The guest's receiver is a 16-byte FIFO and a line can be
                // longer than it.  A line written in one call was measured to
                // lose its tail, and even 50 ms between eight-byte chunks
                // dropped chunks on a loaded host: the guest has to schedule a
                // deferred poll before the next chunk arrives.  The shell
                // echoes each byte it takes, so the sender writes one chunk
                // and waits for its echo in the log before sending the next.
                let bytes = format!("{line}\n");
                for chunk in bytes.as_bytes().chunks(8) {
                    let mut needle = chunk;
                    if needle.last() == Some(&b'\n') {
                        needle = &needle[..needle.len() - 1];
                    }
                    let start = std::fs::metadata(&log_for_ready)
                        .map(|metadata| metadata.len())
                        .unwrap_or(0);
                    let _ = stdin.write_all(chunk);
                    let _ = stdin.flush();
                    let mut waited = 0;
                    while !needle.is_empty() && waited < 200 {
                        if let Ok(mut file) = std::fs::File::open(&log_for_ready) {
                            let _ = file.seek(std::io::SeekFrom::Start(start));
                            let mut tail = Vec::new();
                            if file.read_to_end(&mut tail).is_ok()
                                && tail.windows(needle.len()).any(|window| window == needle)
                            {
                                break;
                            }
                        }
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        waited += 1;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            std::mem::forget(stdin);
        });
    }

    // The screen, read from the device rather than from the guest.
    //
    // The boot paints a band and presents it, and the band is only visible if
    // the whole path ran: the resource was created, memory was attached, a
    // scanout pointed at it, the pixels were transferred into the host's image,
    // and that image was flushed.  So the thread waits for the boot's own
    // presented line and then asks QEMU for a screendump, which is the host's
    // image of the scanout.  A boot that never printed the line leaves no file,
    // and the gate's screen check says so.
    if let Some(screen_path) = screen_path.clone() {
        let log_for_screen = log_path.clone();
        let qmp_for_screen = qmp_path.clone();
        std::thread::spawn(move || {
            for _ in 0..600 {
                if std::fs::read_to_string(&log_for_screen)
                    .map(|text| text.contains("protofire: virtio-gpu scanout "))
                    .unwrap_or(false)
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            // One more tick's worth of time, so the presentation the line
            // reports is not racing the read of it.
            std::thread::sleep(std::time::Duration::from_millis(500));
            screendump(&qmp_for_screen, &screen_path);
        });
    }

    // The unplug-and-return, when the caller asked for one.
    //
    // It runs on its own thread and waits for the line it was given, so the
    // boot it is testing is a running machine: an unplug after the halt has no
    // tick to drain the controller's event ring and reports nothing.  The
    // thread does not touch the monitor's stdin, which the key thread owns.
    if let Some(wait_for) = hotplug_after {
        let log_for_unplug = log_path.clone();
        let qmp_for_unplug = qmp_path.clone();
        let wait_for = wait_for.to_string();
        let usb_disk_for_unplug = usb_disk.clone();
        std::thread::spawn(move || {
            if !crate::hotplug::wait_for_line(&log_for_unplug, &wait_for, 60) {
                // Silent return here made a failed check read as a device the
                // kernel never noticed.  The line is the trigger, so a boot
                // that never printed it unplugged nothing, and the gate has to
                // be able to say which of the two happened.
                eprintln!(
                    "hotplug: the boot never printed {wait_for:?} within 60 s, so nothing was unplugged"
                );
                return;
            }
            trace("the list line is up; unplugging in 1500 ms");
            // The boot has to be past the point the list is judged at, and the
            // unplug compacts that list: doing it earlier was measured to move
            // the descriptor a program reports.
            std::thread::sleep(std::time::Duration::from_millis(1500));
            let started = std::time::Instant::now();
            match unplug_and_return(&qmp_for_unplug, &usb_disk_for_unplug) {
                Ok(()) => trace(&format!(
                    "unplug and re-insertion finished in {} ms",
                    started.elapsed().as_millis()
                )),
                Err(error) => eprintln!("hotplug: the unplug did not run: {error:#}"),
            }
        });
    }

    if machine.has_xhci() && !mode.is_interactive() {
        // SAFETY: irrelevant -- this is a host side, not a guest one.
        let mut stdin = child.stdin.take().expect("the monitor's stdin");
        let log_for_keys = log_path.clone();
        let qmp_for_keys = qmp_path.clone();
        std::thread::spawn(move || {
            // The keys go in **after** the boot's own program exercise reads
            // the console: that check asserts nothing was typed, and a report
            // still in the queue when it runs is bytes the check did not
            // expect -- measured, exit 255.  The log is the signal, and the
            // line is the program's device-list call, which runs *after* that
            // check and *before* the boot halts: typing earlier risks the
            // check, typing later risks a machine that has already stopped.
            // A boot that never gets there is a boot the keys were never for.
            for _ in 0..600 {
                if std::fs::read_to_string(&log_for_keys)
                    .map(|text| text.contains("protofire: process 1 listed block device 0"))
                    .unwrap_or(false)
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            // The USB keyboard hears the monitor's key, and the virtio one
            // hears the key QMP addresses to the console it is bound to.
            // `a` and `b` so a reader can tell the two reports apart.
            {
                use std::io::Write as _;
                let _ = writeln!(stdin, "sendkey a");
                let _ = stdin.flush();
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            send_key_over_qmp(&qmp_for_keys, "b");
            // A **command**, typed into the shell the `a` above reached.
            //
            // The shell reads a line and runs it, so this is the only way to
            // prove the command set works end to end: `h e l p` fills its line
            // buffer, `ret` submits it, and the shell prints the command list.
            // Typed through the monitor rather than QMP because that is the
            // channel the USB keyboard hears, which is the one the first shell
            // holds.  One key at a time with a gap, because the driver reads a
            // report per key and two in one window would be one report.
            {
                use std::io::Write as _;
                // `ret` first, because the `a` the keyboard report carried is
                // already in the shell's line buffer: without it the line reads
                // `ahelp` and the shell reports a command nobody typed.
                // Measured.
                for key in ["ret", "h", "e", "l", "p", "ret"] {
                    let _ = writeln!(stdin, "sendkey {key}");
                    let _ = stdin.flush();
                    std::thread::sleep(std::time::Duration::from_millis(KEY_GAP_MS));
                }
                // A redirection, typed the way a person types one: `>` is
                // `shift-dot` on a US layout, which is the shift handling's own
                // evidence as well as the redirection's.
                type_keys(
                    &mut stdin,
                    &[
                        "e",
                        "c",
                        "h",
                        "o",
                        "spc",
                        "h",
                        "i",
                        "spc",
                        "shift-dot",
                        "spc",
                        "slash",
                        "t",
                        "m",
                        "p",
                        "slash",
                        "r",
                        "e",
                        "d",
                        "i",
                        "r",
                        "ret",
                    ],
                );
                // And read it back, so the file the redirection wrote is proven
                // by a different call than the one that wrote it.
                type_keys(
                    &mut stdin,
                    &[
                        "c", "a", "t", "spc", "slash", "t", "m", "p", "slash", "r", "e", "d", "i",
                        "r", "ret",
                    ],
                );
                // **Quoting**, typed as a person types it: `"` is
                // `shift-apostrophe` on a US layout, and the line is the exact
                // one the parser this build replaced read wrongly.
                //
                // That parser scanned for `>` with no notion of quotes, so this
                // line became a command writing `b"` into a file and an `echo`
                // of `"a`: the console got nothing and a stray file appeared.
                // The line required below is `a > b`, which only a parser that
                // skips quoted runs can print.
                type_keys(
                    &mut stdin,
                    &[
                        "e",
                        "c",
                        "h",
                        "o",
                        "spc",
                        "shift-apostrophe",
                        "a",
                        "spc",
                        "shift-dot",
                        "spc",
                        "b",
                        "shift-apostrophe",
                        "ret",
                    ],
                );
                // A path with a space in it, which the roadmap named as the one
                // thing quoting exists for.  Written through a quoted
                // redirection and read back through a quoted argument, so the
                // dequoted bytes are the filesystem's and not the parser's.
                type_keys(
                    &mut stdin,
                    &[
                        "e",
                        "c",
                        "h",
                        "o",
                        "spc",
                        "q",
                        "u",
                        "o",
                        "t",
                        "e",
                        "d",
                        "spc",
                        "shift-dot",
                        "spc",
                        "shift-apostrophe",
                        "slash",
                        "t",
                        "m",
                        "p",
                        "slash",
                        "q",
                        "spc",
                        "u",
                        "shift-apostrophe",
                        "ret",
                    ],
                );
                type_keys(
                    &mut stdin,
                    &[
                        "c",
                        "a",
                        "t",
                        "spc",
                        "shift-apostrophe",
                        "slash",
                        "t",
                        "m",
                        "p",
                        "slash",
                        "q",
                        "spc",
                        "u",
                        "shift-apostrophe",
                        "ret",
                    ],
                );
                // An input redirection, `<` being `shift-comma` on a US
                // layout.  `cat` with no file named reads from where the
                // operator pointed, so the greeting's bytes reach the console
                // through a descriptor the shell opened rather than a path the
                // command was given.
                type_keys(
                    &mut stdin,
                    &[
                        "c",
                        "a",
                        "t",
                        "spc",
                        "shift-comma",
                        "spc",
                        "slash",
                        "g",
                        "r",
                        "e",
                        "e",
                        "t",
                        "i",
                        "n",
                        "g",
                        "dot",
                        "t",
                        "x",
                        "t",
                        "ret",
                    ],
                );
                // A pipe, `|` being `shift-backslash` on a US layout.  The
                // left command's output goes into the kernel's pipe and the
                // right command reads it, so `piped` on the console is the
                // read end's, and the write end was closed before the read
                // began.
                type_keys(
                    &mut stdin,
                    &[
                        "e",
                        "c",
                        "h",
                        "o",
                        "spc",
                        "p",
                        "i",
                        "p",
                        "e",
                        "d",
                        "spc",
                        "shift-backslash",
                        "spc",
                        "c",
                        "a",
                        "t",
                        "ret",
                    ],
                );
                // History, and the editing beyond backspace that a console
                // whose output is a log can show.  `echo rematch` runs once;
                // `pwd` runs after it; `up up ret` walks back two entries and
                // runs `echo rematch` again, so the log carries `rematch`
                // twice and only a walk that named the right line could have
                // printed the second.  Then a line half typed and killed with
                // `ctrl-u`: what survives is `kept`, which a shell without
                // the kill would have answered as one long argument.
                type_keys(
                    &mut stdin,
                    &[
                        "e", "c", "h", "o", "spc", "r", "e", "m", "a", "t", "c", "h", "ret",
                    ],
                );
                type_keys(&mut stdin, &["p", "w", "d", "ret"]);
                type_keys(&mut stdin, &["up", "up", "ret"]);
                type_keys(
                    &mut stdin,
                    &["e", "c", "h", "o", "spc", "g", "h", "o", "s", "t"],
                );
                type_keys(&mut stdin, &["ctrl-u"]);
                type_keys(&mut stdin, &["e", "c", "h", "o", "spc", "k", "e", "p", "t"]);
                type_keys(&mut stdin, &["ret"]);
                // The environment, read by the program that was given it:
                // `env` walks the records the kernel wrote into the shell's
                // own exec block and prints one to a line.
                type_keys(&mut stdin, &["e", "n", "v", "ret"]);
            }
            // Wait for the fcntl exercise, which asserts a descriptor number
            // and is therefore the last thing a removal may disturb.  The
            // removal compacts the block-device list, and a program that listed
            // the devices before it took a row's index; a removal before this
            // point was measured to change the descriptor the fcntl exercise
            // reports, `descriptor 6` became `descriptor 0`, and the boot
            // failed on a line about nothing to do with USB.
            //
            // The line is the one the gate requires and not a later one.
            // `flushed every mounted filesystem` comes six lines after it and
            // says nothing about the descriptors a removal would move, so a
            // wait on it would hand this thread a reason to finish that has
            // nothing to do with what the wait protects.
            for _ in 0..600 {
                if std::fs::read_to_string(&log_for_keys)
                    .map(|text| {
                        text.contains("protofire: process 1 fcntl command 3 on descriptor 6")
                    })
                    .unwrap_or(false)
                {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            // The unplug belongs to `xtask hotplug` and not to this thread.
            //
            // It was here first, and it made `check` unreliable: a removal
            // during a boot compacts the block-device list under the programs
            // that already read it, so `fcntl ... descriptor 6` became
            // `descriptor 0` and the boot failed on a line about nothing to do
            // with USB.  It also lengthened the boot past the sixty-second
            // window often enough to lose one run in seven.  Both are measured
            // and both are why the check has a boot of its own.
            //
            // The monitor stays open; QEMU owns the pipe from here.
            std::mem::forget(stdin);
        });
    }

    // Sleep in small steps rather than one long one, so a machine that exits
    // early, a crash, a bad image, is noticed without waiting the whole
    // budget.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(timeout);
    let interactive = mode.is_interactive();
    // The terminal reader thread above streams an interactive boot's output,
    // and the loop below shows a serial file's new bytes.  Following both would
    // show every line twice, so the file path is off for the terminal.
    let mut follow = follow && !interactive;
    // A person's shell has no clock: it ends on `exit`.  A scripted shell is a
    // gate and must end, so the deadline applies to it even though it is the
    // same interactive boot.
    let bounded = !interactive || shell_script.is_some();
    // Bytes already shown on stdout, when a person is watching.  QEMU appends
    // to the serial file, so an offset is enough to emit each new run of bytes
    // once.  Reading the whole file every tick is fine: a boot writes tens of
    // kilobytes, and fifty milliseconds is far below the terminal's patience.
    let mut shown = 0usize;
    loop {
        if follow
            && let Ok(bytes) = std::fs::read(&log_path)
            && bytes.len() > shown
        {
            let fresh = &bytes[shown..];
            let out = std::io::stdout();
            let mut out = out.lock();
            // A broken pipe is the reader closing the terminal, not a boot
            // failure; stop following rather than failing a boot that is
            // still running.  The file keeps the full log.
            if out.write_all(fresh).is_err() || out.flush().is_err() {
                // Nothing further is gained by trying again each tick.
                follow = false;
            }
            shown = bytes.len();
        }
        // `exit` in the guest ends its shell, and the kernel's last row says
        // the address spaces are gone.  Quit through QMP there rather than
        // leaving QEMU halted until a deadline, which a person at a terminal
        // is not waiting for and a gate should not need.
        if interactive
            && std::fs::read_to_string(&log_path)
                .map(|text| text.contains("protofire: address spaces reaped"))
                .unwrap_or(false)
        {
            quit_and_wait(&mut child, &qmp_path);
            break;
        }
        if let Some(status) = child.try_wait().context("waiting for qemu")? {
            // A non-zero status is QEMU refusing the image.  That is a real
            // failure and the log is empty, which the caller would otherwise
            // read as "the boot printed nothing".
            if !status.success() {
                let text = std::fs::read_to_string(&log_path).unwrap_or_default();
                bail!(
                    "{} exited with {status} before the timeout; serial log:\n{text}",
                    machine.qemu()
                );
            }
            break;
        }
        if bounded && std::time::Instant::now() >= deadline {
            // The expected path: the kernel halted and QEMU is still running.
            quit_and_wait(&mut child, &qmp_path);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    // The terminal reader ends at QEMU's end-of-file, and joining it is what
    // makes the log complete before this function reads it back.
    if let Some(reader) = terminal_reader {
        let _ = reader.join();
    }

    let text = std::fs::read_to_string(&log_path)
        .with_context(|| format!("reading the serial log at {}", log_path.display()))?;
    if follow {
        // The machine can write its last lines between the final poll and the
        // quit.  Read the whole file once more and show only what was missed;
        // an empty tail prints nothing and costs one small read.
        let bytes = text.as_bytes();
        if bytes.len() > shown {
            let out = std::io::stdout();
            let mut out = out.lock();
            let _ = out.write_all(&bytes[shown..]);
            let _ = out.flush();
        }
    }
    let screen = screen_path
        .as_ref()
        .and_then(|path| std::fs::read(path).ok());
    // The tone, as the host heard it.  Read before the file is removed.  Not
    // optional on the machine side -- every machine gets the controller -- but
    // `None` when the backend never opened the file, which is the machine the
    // gate's audio check reports.
    let audio = std::fs::read(&audio_path).ok();
    if log.is_none() {
        // A temporary log is this run's only copy; a caller that wants to read
        // it after a failure has to ask for a path.
        let _ = std::fs::remove_file(&log_path);
    }
    if let Some(path) = screen_path.as_ref() {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_file(&audio_path);
    let _ = std::fs::remove_file(&qmp_path);
    // The four disk images, and this is a defect that cost real time.
    //
    // A boot writes them and nothing removed them, so every run left 1 MiB, 16
    // MiB, 32 MiB and 33 MiB behind.  The last grew from 8 MiB when the USB
    // stick learned to carry a FAT32 volume, and a session of gate runs filled
    // the machine's write quota: the *next* run then failed with "Disk quota
    // exceeded" from inside `fs::partition::write_gpt`'s file write, which
    // reads as a disk-image defect and is not one.  Measured: `/tmp` held 6.0
    // GB of them, and removing them made a 5 MiB write succeed again.
    //
    // The images are this run's and nothing else reads them: a caller that
    // wants one after the boot has to ask for a path, the same rule the log
    // follows.
    for path in [&disk, &nvme_disk, &sata_disk, &usb_disk] {
        let _ = std::fs::remove_file(path);
    }
    Ok(Boot {
        log: text,
        screen,
        audio,
    })
}

/// One boot: what the serial port said, what the screen showed, and what the
/// host's audio backend wrote.
///
/// The screen is a screendump's bytes, taken after the boot reported its
/// scanout, and `None` on a machine with no GPU.  It is a PPM, which is the
/// format QEMU's own `screendump` writes and one this tool can parse without a
/// decoder crate: a text header and then three bytes a pixel.  The audio is
/// the WAV the `-audiodev wav` backend wrote, and `None` on a machine with no
/// controller; it is parsed for the same reason, by reading its own header and
/// then the samples.
pub(crate) struct Boot {
    pub log: String,
    pub screen: Option<Vec<u8>>,
    pub audio: Option<Vec<u8>>,
}

/// Type one key at the virtio keyboard, through QMP.
///
/// The monitor's `sendkey` reaches the first input handler that named no
/// console, and that is the USB keyboard.  This path is the other half: QEMU's
/// input layer has exactly one handler per event, and `input-send-event` names
/// the **console** whose handler takes it, so the key arrives at the virtio
/// keyboard the machine bound to that console and at nothing else.
///
/// A failure here is silent on purpose: the machine's log is what says whether
/// the key arrived, and a thread that printed its own error would be a second
/// account of one fact.  A key that never arrives leaves the gate's line
/// missing, which is the failure this caller wants seen.
fn send_key_over_qmp(qmp_path: &std::path::Path, qcode: &str) {
    use std::io::Read as _;
    use std::io::Write as _;

    // QEMU creates the socket at startup, so a connect that fails is a machine
    // that has not got there yet.
    let mut connected = None;
    for _ in 0..100 {
        match std::os::unix::net::UnixStream::connect(qmp_path) {
            Ok(stream) => {
                connected = Some(stream);
                break;
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
    let Some(mut stream) = connected else {
        return;
    };

    // QMP greets, and wants the capability handshake before anything else.
    // The replies are read rather than parsed: this caller asks one question
    // and the machine's log is the answer it can check.
    let mut reply = [0u8; 4096];
    let _ = stream.read(&mut reply);
    let _ = writeln!(stream, "{{\"execute\":\"qmp_capabilities\"}}");
    let _ = stream.read(&mut reply);

    // A press and the release that follows it, the pair a real key sends.
    for down in [true, false] {
        let event = format!(
            "{{\"execute\":\"input-send-event\",\"arguments\":{{\"device\":\"{VGA_CONSOLE_ID}\",\
             \"events\":[{{\"type\":\"key\",\"data\":{{\"down\":{down},\
             \"key\":{{\"type\":\"qcode\",\"data\":\"{qcode}\"}}}}}}]}}}}"
        );
        let _ = writeln!(stream, "{event}");
        let _ = stream.read(&mut reply);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// The gap between two keys typed through the monitor.
///
/// The USB keyboard reads one report per key, and two reports inside one
/// window reach the guest as one.  Ninety milliseconds held only while the
/// image's timing happened to agree with it: after an unrelated change to
/// the kernel's size, three consecutive boots each lost a different typed
/// line (0 of 3 completed); at this gap the same image completed 3 of 3.
/// The assertion did not move; the stimulus did.
const KEY_GAP_MS: u64 = 180;

/// Type one key at the USB keyboard, through QEMU's monitor.
///
/// One key at a time with a gap, because the driver reads a report per key and
/// two reports inside one window would be one report: a burst of six keys has
/// been measured to reach the guest as fewer than six.  The gap is a constant
/// here because every caller wants the same one, and the loop is a function so
/// that a run of keys reads as the line it types rather than as six lines of
/// `writeln`.
fn type_keys(stdin: &mut impl std::io::Write, keys: &[&str]) {
    for key in keys {
        let _ = writeln!(stdin, "sendkey {key}");
        let _ = stdin.flush();
        std::thread::sleep(std::time::Duration::from_millis(KEY_GAP_MS));
    }
}

/// The console the virtio keyboard is bound to, as the machine's arguments
/// name it.
///
/// Two copies of one name, here and in `machine.rs`, because the device is
/// created there and addressed here: a drift would be a key typed at a
/// console no keyboard is bound to, which QEMU refuses with "not bound to a
/// QemuConsole" rather than delivering it anywhere.
const VGA_CONSOLE_ID: &str = "disp0";

/// Ask QEMU for a screendump of the virtio GPU's scanout, into `path`.
///
/// Take the USB stick off the bus, and put it back.
///
/// Two QMP facts, both measured, and each one cost a run before it was known.
///
/// **The reply is not the first line.**  QMP interleaves events with answers,
/// and `device_del` produces `DEVICE_DELETED`: a caller that read one line got
/// the event and sent the next command unacknowledged.
///
/// **The drive goes with the device.**  A `-drive if=none` is attached to the
/// function that names it, so removing the function removes the backend; adding
/// it back by `drive=usb0` answers `Property 'usb-storage.drive' can't find
/// value 'usb0'`.  The file is named again through `blockdev-add`, which is why
/// this function takes the disk's path.
///
/// Both directions are what a real cable does: the port's connect-status change
/// bit moves and the driver finds out from its own event ring.  Nothing is told
/// to the guest directly, which is the point -- the path under test is the one
/// a person at a machine takes.
fn unplug_and_return(qmp_path: &std::path::Path, disk: &std::path::Path) -> Result<()> {
    use std::io::BufRead as _;

    let mut stream = crate::hotplug::connect_qmp(qmp_path)
        .with_context(|| format!("no QMP socket appeared at {}", qmp_path.display()))?;
    let clone = stream
        .try_clone()
        .context("cloning the QMP socket so a reader can wait on its replies")?;
    let mut reader = BufReader::new(clone);
    // The greeting arrives before anything is sent.
    let mut greeting = String::new();
    let _ = reader.read_line(&mut greeting);
    let mut send =
        |command: String| crate::hotplug::qmp_until_reply(&mut stream, &mut reader, &command);
    send("{\"execute\":\"qmp_capabilities\"}".to_string())
        .context("QMP refused the capability handshake")?;

    // The stick: out, and back with a backend of its own.
    take_off(&mut send, "usbdisk")?;
    let add_back = format!(
        "{{\"execute\":\"blockdev-add\",\"arguments\":{{\"driver\":\"file\",\
         \"node-name\":\"usbfile\",\"filename\":\"{}\"}}}}",
        disk.display()
    );
    send(add_back).context("QMP refused blockdev-add for the stick")?;
    send(
        "{\"execute\":\"device_add\",\"arguments\":{\"driver\":\"usb-storage\",\
         \"id\":\"usbdisk\",\"drive\":\"usbfile\"}}"
            .to_string(),
    )
    .context("QMP refused device_add for the stick")?;

    // The keyboard: out, and back.  Half of this tree's input is a HID report
    // from a USB keyboard, and an interrupt-IN read that is not re-armed after
    // a re-insertion is a keyboard a machine keeps for its whole life and never
    // hears again.  Nothing else proves that re-arm happened: the boot's own
    // `HID keyboard ready` line is written once, by the first enumeration.
    take_off(&mut send, "usbkbd")?;
    send(
        "{\"execute\":\"device_add\",\"arguments\":{\"driver\":\"usb-kbd\",\
         \"id\":\"usbkbd\"}}"
            .to_string(),
    )
    .context("QMP refused device_add for the keyboard")?;
    Ok(())
}

/// Report a stage of the unplug when `PROTOFIRE_HOTPLUG_TRACE` is set.
///
/// The unplug runs on its own thread against a serial log, so a failure that
/// stops it leaves a gate red with no statement of which stage refused.  Off by
/// default: a passing run prints one line, and a failing one can be asked where
/// it stopped without changing the binary.
fn trace(message: &str) {
    if std::env::var_os("PROTOFIRE_HOTPLUG_TRACE").is_some() {
        eprintln!("hotplug: {message}");
    }
}

/// Take one device off the bus and give the guest time to notice.
///
/// The wait is what makes this a removal rather than an intention: the
/// controller raises the port's connect-status change bit, and the tick drains
/// it on some later period.  Two seconds is a couple of those.
fn take_off(send: &mut impl FnMut(String) -> Result<()>, id: &str) -> Result<()> {
    send(format!(
        "{{\"execute\":\"device_del\",\"arguments\":{{\"id\":\"{id}\"}}}}"
    ))
    .with_context(|| format!("QMP refused device_del for {id}"))?;
    trace(&format!(
        "device_del {id} accepted; waiting 2000 ms for a tick"
    ));
    std::thread::sleep(std::time::Duration::from_millis(2000));
    Ok(())
}

/// A screendump reads the **host's** image of the display, which is the only
/// thing that can say a guest's pixels reached a screen: the guest's own line
/// says what the driver asked for, and the transfer and the flush are what put
/// the bytes where a display reads them.  The device is named rather than
/// chosen because a machine with two displays would otherwise be a screendump
/// of whichever one QEMU picked.
///
/// A failure is silent: the gate reads the file, and a missing file is the
/// sentence it wants to print.
fn screendump(qmp_path: &std::path::Path, path: &std::path::Path) {
    use std::io::Read as _;
    use std::io::Write as _;

    let mut connected = None;
    for _ in 0..100 {
        match std::os::unix::net::UnixStream::connect(qmp_path) {
            Ok(stream) => {
                connected = Some(stream);
                break;
            }
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
    let Some(mut stream) = connected else {
        return;
    };
    let mut reply = [0u8; 4096];
    let _ = stream.read(&mut reply);
    let _ = writeln!(stream, "{{\"execute\":\"qmp_capabilities\"}}");
    let _ = stream.read(&mut reply);
    let _ = writeln!(
        stream,
        "{{\"execute\":\"screendump\",\"arguments\":{{\"filename\":\"{}\",\"device\":\"{GPU_CONSOLE_ID}\"}}}}",
        path.display()
    );
    let _ = stream.read(&mut reply);
}

/// Quit QMP and wait for the process before this caller removes its files.
///
/// A `quit` is a request, not a signal: the emulator closes the backends it
/// opened and flushes their buffers before it leaves.  `kill` would leave a
/// WAV with a correct header and no samples, which reads like a driver that
/// played nothing.  The wait is short and ends in a kill only when the monitor
/// did not answer, so a machine cannot hold the gate or an interactive session
/// open for ever.
fn quit_and_wait(child: &mut std::process::Child, qmp_path: &std::path::Path) {
    quit_over_qmp(qmp_path);
    for _ in 0..100 {
        if child.try_wait().ok().flatten().is_some() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Ask QEMU to exit through its monitor, so its own exit path runs.
///
/// A `quit` is a request the emulator answers in its main loop: it stops the
/// devices, closes the backends it opened and only then leaves.  That ordering
/// is the whole reason this exists.  QEMU's WAV backend accumulates samples in
/// a buffer and writes them when it is closed, so a `kill` -- which is SIGKILL,
/// and cannot be caught -- leaves a file whose header is right and whose data
/// chunk is empty.  Measured: the same boot that reports playing 38400 bytes
/// leaves 6.3 MB of zeroes under SIGKILL and 185,000 non-zero samples under a
/// clean quit.
///
/// A machine with no monitor socket has no audio controller and nothing this
/// is for, so a failed connect returns without a word: the gate reads the
/// files, and a missing one is the sentence it wants to print.
fn quit_over_qmp(qmp_path: &std::path::Path) {
    use std::io::Read as _;
    use std::io::Write as _;

    let Ok(mut stream) = std::os::unix::net::UnixStream::connect(qmp_path) else {
        return;
    };
    let mut reply = [0u8; 4096];
    let _ = stream.read(&mut reply);
    let _ = writeln!(stream, "{{\"execute\":\"qmp_capabilities\"}}");
    let _ = stream.read(&mut reply);
    let _ = writeln!(stream, "{{\"execute\":\"quit\"}}");
    // No wait for the answer: QEMU may close the socket as it exits, and a
    // read on a closed stream is the success this path expects.
    let _ = stream.read(&mut reply);
}

/// The virtio GPU's device id, as the machine's arguments name it.
const GPU_CONSOLE_ID: &str = "gpu0";

/// The file the FAT32 volume on the USB stick carries.
///
/// A name and bytes the kernel never wrote, so a read that answers them came
/// off the stick rather than out of the driver's own memory.  The name is 8.3
/// because `mcopy` writes a long-name entry beside anything longer, and the
/// entry set is a second shape a mount does not need to prove.
pub(crate) const USB_STICK_FILE: &str = "STICK.TXT";

/// What the file on the USB stick holds.
pub(crate) const USB_STICK_CONTENT: &str = "a volume that arrived after the boot";

/// Make the USB stick a FAT32 volume with one file on it.
///
/// The tools are required rather than optional, the rule the other image
/// checks keep: a check that skipped itself when a tool was missing would
/// report nothing, and a green line from a run that proved nothing reads like
/// one that proved something.
fn format_usb_disk(path: &Path) -> Result<()> {
    for tool in ["mkfs.vfat", "mcopy"] {
        let found = Command::new("sh")
            .arg("-c")
            .arg(format!("command -v {tool}"))
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false);
        if !found {
            bail!(
                "{tool} is not installed (dosfstools and mtools); the USB stick cannot \
                 carry a filesystem without it, and a stick without one is a volume the \
                 mount path has nothing to mount"
            );
        }
    }

    let status = Command::new("mkfs.vfat")
        .args(["-F", "32", "-n", "PROTOFIRE"])
        .arg(path)
        .status()
        .context("running mkfs.vfat")?;
    if !status.success() {
        bail!("mkfs.vfat refused the USB disk");
    }

    // A host file, copied on with `mcopy` so its name and bytes are ones this
    // tree never chose.
    let source =
        std::env::temp_dir().join(format!("protofire-usb-stick-{}.txt", std::process::id()));
    std::fs::write(&source, USB_STICK_CONTENT)
        .with_context(|| format!("writing the stick's file at {}", source.display()))?;
    let status = Command::new("mcopy")
        .env("MTOOLS_SKIP_CHECK", "1")
        .arg("-i")
        .arg(path)
        .arg(&source)
        .arg(format!("::{USB_STICK_FILE}"))
        .status()
        .context("running mcopy")?;
    let _ = std::fs::remove_file(&source);
    if !status.success() {
        bail!("mcopy could not put a file on the USB disk");
    }
    Ok(())
}
