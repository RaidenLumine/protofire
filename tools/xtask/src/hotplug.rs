//! tools/xtask/src/hotplug.rs
//!
//! Unplug a running machine's USB stick and keyboard, plug both back, and
//! require what the kernel says about each.
//!
//! ## Why this is not part of `check`
//!
//! It was, and it made `check` unreliable.  The removal compacts the
//! block-device list, so doing it while the boot is still running changes what
//! programs report: `fcntl ... descriptor 6` became `descriptor 0` and the boot
//! failed on a line about nothing to do with USB.  Waiting for those lines
//! instead means waiting past the point the machine stops, and a halted machine
//! has no tick left to drain the controller's event ring, so nothing is
//! reported at all. Measured both ways.
//!
//! The boot also has a sixty-second window that the geometry probe a
//! re-insertion triggers lengthens; one run in seven lost that window when the
//! unplug lived inside `check`.
//!
//! So this is its own command with its own budget.  It boots a machine, waits
//! for the device list, unplugs, plugs back, and requires the lines each of
//! those produces.  It asserts its own lines and nothing else: `check` already
//! proves the boot, and a second copy of those assertions here would be a
//! second place to keep in step.
//!
//! ## What it proves, and what it does not
//!
//! Proves: the removal reaches the driver (the port's connect-status change
//! bit, drained from the tick), the driver releases the slot, and the
//! block-device row leaves the list with it.  Proves: the insertion is
//! enumerated again, and the geometry probe runs for the new device, so it is
//! recorded again.
//!
//! Proves that the volume on the stick is **identified**, mounted
//! at `/dev/media/0`, and read back through the mount table -- the file is one
//! `mcopy` put there, so the bytes are ones this tree never wrote.  Proves the
//! mount goes with the slot **before** the block-device row does, which is the
//! window this ordering exists to close.
//!
//! ## The re-insertion is enumerated twice, and the log says so
//!
//! Measured in one run: after the plug, `device_add` produces two
//! enumerations, so the driver records the device twice -- as block device 2
//! and again as 3 -- and mounts a volume twice.  The second mount is the one
//! that answers, and the first is unmounted first, which writes
//! `the mount at /dev/media/0 went before this one arrived`.  A driver that
//! overwrote its record of where it had mounted would leave the first mount in
//! the table with nothing holding its name.  The count of mount lines is
//! therefore not asserted as one: what is asserted is that a record and a mount
//! follow the removal.

use std::io::BufRead as _;
use std::io::BufReader;
use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;
use std::time::Instant;

use anyhow::Context as _;
use anyhow::Result;
use anyhow::bail;

use crate::build::run_with_hotplug;
use crate::machine::Machine;

/// Boot `machine`, unplug its USB stick at `after` and plug it back.
///
/// The lines this requires are the ones only a real unplug and a real
/// re-insertion can produce.
pub(crate) fn hotplug(machine: Machine, profile: &str, timeout: u64) -> Result<()> {
    if !machine.has_xhci() {
        bail!(
            "{} has no xHCI controller, so it has no USB stick to unplug",
            machine.label()
        );
    }
    let report = run_with_hotplug(
        machine,
        profile,
        timeout,
        "protofire: block devices listed 4",
    )
    .context("booting the machine for the hotplug check")?;

    // The removal reached the driver and took the row with it.
    require(
        &report.log,
        "[usbmsd] its block device row went with the slot",
    )?;
    require(
        &report.log,
        "[xhci  ] port 2: device removed (1 slot(s) released)",
    )?;

    // The re-insertion was enumerated **and** the probe ran for it.
    //
    // Two records in one log is the claim: one from the boot's own bring-up,
    // one from the device that came back.  A count, not a presence check --
    // with one `recorded` line the re-insertion could have been enumerated and
    // left unprobed, which is exactly the state this check was written for.
    // The property is order, not a count: a record must follow the removal.
    //
    // A count was tried and rejected for being unstable for an honest reason.
    // QEMU's `device_add` can produce two enumerations for one insertion -- the
    // controller reports the connection and the port's reset completes as a
    // second event -- and a driver that records the device once per enumeration
    // then writes three lines.  Measured: a run wrote three, and the count
    // assertion called it a failure when the mechanism had worked.  What the
    // check needs to know is that a device was found **after** the one that
    // left was released, and that is what this asks.
    let removed_at = report
        .log
        .find("[usbmsd] its block device row went with the slot");
    let recorded_after =
        removed_at.is_some_and(|at| report.log[at..].contains("[usbmsd] recorded as block device"));
    if !recorded_after {
        bail!(
            "check failed: no device was recorded after the removal; the stick \n\
             was unplugged and either never came back or came back unprobed"
        );
    }

    // And the geometry came back with it: a probe that returned early would
    // leave the capacity at the driver's defaults.
    require(
        &report.log,
        "[usbmsd] USB mass storage: 67584 blocks x 512 bytes",
    )?;

    // The volume that arrived was **mounted**, and the mount is at the path the
    // table chose.
    //
    // This is the claim the whole hotplug chain was built for: before it, a
    // stick was enumerated, driven, probed and listed, and no filesystem ever
    // saw it.  The line names the format the volume's own bytes answered and
    // the path the namespace gave it, which is what a reader needs to tell a
    // mount from a device that merely appeared.
    require(&report.log, "[usbmsd] fat32 volume mounted at /dev/media/0")?;

    // The mounted volume answered a read of the host's own file.
    //
    // A mount that resolves and cannot read is worse than one that refused: it
    // is a path every caller trusts and none can use.  The bytes are ones the
    // host's `mcopy` wrote, so an answer that matches came through the mount
    // table, the FAT32 driver, the BOT transport and the stick.
    require(
        &report.log,
        "[usbmsd] /dev/media/0/STICK.TXT reads back from the stick",
    )?;

    // The mount went with the slot, and it went **before** the row did.
    require(
        &report.log,
        "[usbmsd] the mount at /dev/media/0 went with the slot",
    )?;
    let unmount_at = report
        .log
        .find("[usbmsd] the mount at /dev/media/0 went with the slot");
    let row_at = report
        .log
        .find("[usbmsd] its block device row went with the slot");
    if let (Some(unmount_at), Some(row_at)) = (unmount_at, row_at)
        && unmount_at > row_at
    {
        bail!(
            "check failed: the block device's row went before its mount did; a path \
             that outlives the slot resolves to a device with no ring behind it"
        );
    }

    // The mount came back with the re-inserted stick, in the same path.
    //
    // A stick unplugged and plugged back in has to be mounted again, and the
    // path it takes is the one the table had freed: a count that only grew
    // would answer `/dev/media/1` for a machine's second look at one stick.
    let mounted = report
        .log
        .lines()
        .filter(|line| line.contains("fat32 volume mounted at /dev/media/0"))
        .count();
    if mounted < 2 {
        bail!(
            "check failed: the volume was mounted {mounted} time(s); a stick pulled out \
             and plugged back is identified and mounted again, which writes a second line"
        );
    }

    // The keyboard was pulled and put back, and its interrupt-IN read was armed
    // a **second** time.
    //
    // One line is not enough: the boot writes `HID keyboard ready` once for the
    // first enumeration, so a log carrying one line says nothing about the
    // second.  Two is the claim -- a keyboard that came back and did not re-arm
    // its read writes one, and it is a machine that keeps the keyboard it was
    // born with and never hears it again.
    let ready = report
        .log
        .lines()
        .filter(|line| line.contains("[xhci  ] HID keyboard ready"))
        .count();
    if ready < 2 {
        bail!(
            "check failed: the keyboard was made ready {ready} time(s); a keyboard \
             pulled out and plugged back arms its read again, which writes a \
             second line"
        );
    }

    println!(
        "hotplug passed: {} unplugged its stick and its keyboard, and put both back \
         -- the stick's row went and its geometry returned, and the keyboard \
         armed its read a second time",
        machine.label()
    );
    Ok(())
}

/// Require one line, printing the log when it is not there.
fn require(log: &str, wanted: &str) -> Result<()> {
    if log.contains(wanted) {
        return Ok(());
    }
    let mut message = String::new();
    message.push_str("check failed: the serial log has no line ");
    message.push_str(&format!("{wanted:?}\n"));
    for line in log.lines() {
        message.push_str("    ");
        message.push_str(line);
        message.push('\n');
    }
    bail!("{message}")
}

/// The report one hotplug run produces.
pub(crate) struct HotplugReport {
    /// The serial log, as the machine wrote it.
    pub log: String,
}

/// Connect to a QMP socket, retrying while QEMU creates it.
pub(crate) fn connect_qmp(path: &Path) -> Option<UnixStream> {
    for _ in 0..100 {
        if let Ok(stream) = UnixStream::connect(path) {
            return Some(stream);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    None
}

/// Send one QMP command and read until its reply arrives.
///
/// QMP interleaves asynchronous events with command answers, and `device_del`
/// produces one.  A caller that read a single line got the `DEVICE_DELETED`
/// event and sent its next command unacknowledged -- measured, and the stick
/// never came back.  So this drains whatever arrives until the line carrying
/// `"return"` or `"error"`, which is the only line a caller can act on.
pub(crate) fn qmp_until_reply(
    stream: &mut UnixStream,
    reader: &mut BufReader<UnixStream>,
    command: &str,
) -> Result<()> {
    writeln!(stream, "{command}")?;
    stream.flush()?;
    let mut line = String::new();
    // Bounded, because a monitor that answers nothing is a machine in trouble
    // and this must not hang the gate.
    for _ in 0..16 {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => bail!("the QMP socket closed before the reply arrived"),
            Ok(_) => {
                if line.contains("\"error\"") {
                    bail!("QMP refused {command}: {}", line.trim());
                }
                if line.contains("\"return\"") {
                    return Ok(());
                }
            }
        }
    }
    bail!("QMP never answered {command}")
}

/// Wait until `wanted` appears in the log, or the budget runs out.
pub(crate) fn wait_for_line(log: &Path, wanted: &str, seconds: u64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        if std::fs::read_to_string(log)
            .map(|text| text.contains(wanted))
            .unwrap_or(false)
        {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}
