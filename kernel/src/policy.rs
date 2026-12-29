//! kernel/src/policy.rs
//!
//! The MAC policy, asked both ways through the real handler.
//!
//! ## Why this goes through `open` and not through `check_file`
//!
//! The first version of this called `check_file` directly.  Deleting the check
//! from the `open` handler changed no output at all: the probe was testing the
//! policy, which was already known to work, and not the **wiring**, which is
//! the only thing in question.
//!
//! So both cases here are `open` calls through the installed registry, with the
//! one field that differs being the caller's identity.  Deleting the check
//! makes the untrusted open succeed, the boot prints `MISPOLICED`, and the gate
//! goes red, which is the property the line is for.

use crate::volume::BOOT_VOLUME_LABEL;

/// The path the policy is asked about, and the one the boot reads.
const BOOT_GREETING_PATH: &str = "/greeting.txt";

/// Enable the policy, install the rules granting read and write, and make
/// `open` decide both ways.
///
/// The rules are installed for `MAC_TYPE_UNLABELED` (what
/// `object_type_for_path` answers for a path under no labelled prefix),
/// `MAC_TYPE_TMP` (the scratch mount) and `MAC_TYPE_USER` (the `/data` zone
/// and the user home under `/data/users/guest`).  The last is the zone a
/// shell reads and writes for its user; without it `ls /data` answered
/// `PermissionDenied` and looked like an empty directory with an error.
///
/// The rules grant **write** as well as read, because the boot's programs do
/// more than read.  Write is what every file-creating call a program makes is
/// policed by, `open` with the create flag, the path mutations and their
/// `*At` forms all ask it.  Without it the policy's read-only rule would let
/// a program read everything and write nothing, and the first program to try
/// would have met a denial whose reason was a rule the boot never chose to
/// have.
pub fn exercise() {
    use security::mac;

    // Three rules granting two permissions each: the system label may read
    // and write unlabelled files, the scratch zone and the user data zone.
    //
    // A rule's permission field is a set, `decision` answers allow when the
    // rule holds every permission the request asks for, so read and write
    // are one rule per object, not two that would otherwise have to be added
    // with `replace` off to avoid displacing each other: `add_rule` with
    // `replace` on removes every rule for the same subject, object and class
    // before adding, which is how a second add would have taken the read
    // rule away.
    //
    // `MAC_TYPE_TMP` is `/tmp`: the layout resolves it to the scratch type,
    // and the scratch zone is the one the boot mounts *for its programs*, a
    // policy whose system label could not write the filesystem it provided
    // for writing would have every one of its programs' first writes meet a
    // denial whose reason was a rule the boot never chose to have.
    // `MAC_TYPE_USER` is `/data`, the persistent user zone: the shell reads
    // its home and writes user files there.
    {
        let mut state = mac::policy_state().lock();
        for object in [
            mac::MAC_TYPE_UNLABELED,
            mac::MAC_TYPE_TMP,
            mac::MAC_TYPE_USER,
        ] {
            state.policy.add_rule(
                mac::MacRule {
                    subject: mac::MAC_TYPE_SYSTEM,
                    object,
                    class: mac::MAC_CLASS_FILE,
                    perms: mac::MAC_PERM_READ | mac::MAC_PERM_WRITE,
                },
                true,
            );
        }
        // A third rule, and it is the one the CorePC layout needs: **read**
        // of the system area, and nothing else.
        //
        // `/system` is where the machine's own code lives -- `init`, `shell`
        // and the service manager are under `/system/bin` -- so the label the
        // boot runs as has to be able to read it.  Without this rule the first
        // `exec` of a program under `/system` answers `PermissionDenied`,
        // which is what happened the moment the programs moved there: the
        // object type became `MAC_TYPE_SYSTEM` and no rule covered it.
        //
        // **Read and not read-write.**  The write half is refused by the
        // mount's flag and by the zone, which are two places that do not need
        // a token to be asked and cannot be granted by one.  A rule with write
        // here would make the policy say a system subject may write the system
        // area, which is exactly the statement `/system` exists to deny.
        state.policy.add_rule(
            mac::MacRule {
                subject: mac::MAC_TYPE_SYSTEM,
                object: mac::MAC_TYPE_SYSTEM,
                class: mac::MAC_CLASS_FILE,
                perms: mac::MAC_PERM_READ,
            },
            true,
        );
        // A lowered user identity derives the user-class label (RFC 0050);
        // it may read and write the scratch and user-data zones, the same
        // objects its root predecessor could.
        for object in [mac::MAC_TYPE_TMP, mac::MAC_TYPE_USER] {
            state.policy.add_rule(
                mac::MacRule {
                    subject: mac::MAC_TYPE_USER,
                    object,
                    class: mac::MAC_CLASS_FILE,
                    perms: mac::MAC_PERM_READ | mac::MAC_PERM_WRITE,
                },
                true,
            );
        }
        // Lowered users also need read access to `/system` so `spawn`/`exec`
        // (which read images under the caller's label per RFC 0055) can load
        // programs; writes remain denied by policy, zone and mount flags.
        state.policy.add_rule(
            mac::MacRule {
                subject: mac::MAC_TYPE_USER,
                object: mac::MAC_TYPE_SYSTEM,
                class: mac::MAC_CLASS_FILE,
                perms: mac::MAC_PERM_READ,
            },
            true,
        );
        // Process signalling rules (RFC 0052): system subjects (root) may
        // signal system and user processes, and user subjects may signal user
        // processes; the uid check in `send_signal_to` remains the floor.
        for (subject, object) in [
            (mac::MAC_TYPE_SYSTEM, mac::MAC_TYPE_SYSTEM),
            (mac::MAC_TYPE_SYSTEM, mac::MAC_TYPE_USER),
            (mac::MAC_TYPE_USER, mac::MAC_TYPE_USER),
        ] {
            state.policy.add_rule(
                mac::MacRule {
                    subject,
                    object,
                    class: mac::MAC_CLASS_PROCESS,
                    perms: mac::types::MAC_PERM_SIGNAL,
                },
                true,
            );
        }
        state.policy.enabled = true;
    }

    let (rules, labels) = {
        let state = mac::policy_state().lock();
        (state.policy.rule_count(), state.label_count())
    };
    arch::serial::write_str("protofire: mac policy enabled, ");
    arch::serial::write_u32(rules as u32);
    arch::serial::write_str(" rule(s), ");
    arch::serial::write_u32(labels as u32);
    arch::serial::write_str(" label(s)\n");

    // The same open twice, differing only in who is asking.
    for (identity, expected, name) in [
        (mac::MAC_TYPE_SYSTEM, true, "system"),
        (mac::MAC_TYPE_UNTRUSTED, false, "untrusted"),
    ] {
        let outcome = open_as(identity);
        arch::serial::write_str("protofire: mac ");
        arch::serial::write_str(match outcome {
            true if expected => "allowed ",
            false if !expected => "denied ",
            _ => "MISPOLICED ",
        });
        arch::serial::write_str(name);
        arch::serial::write_str(" read of ");
        arch::serial::write_str(BOOT_GREETING_PATH);
        arch::serial::write_str("\n");
    }

    // The label is named here rather than in the caller because the line above
    // reports it; keeping the constant beside its one use is what stops it from
    // drifting into a second copy.
    let _ = BOOT_VOLUME_LABEL;
}

/// Open the boot's file as `identity`, answering whether it was allowed.
///
/// Through the installed registry and the real handler, so the answer covers
/// the policy **and** the decision to consult it.  The descriptor is closed
/// again, because a probe that leaked one would make the boot's own read fail
/// for a reason that is this function's.
fn open_as(identity: u32) -> bool {
    use crate::syscall::Arguments;
    use ::syscall::SyscallContext;

    let mut context = SyscallContext::new(
        ::syscall::SyscallNumber::Open as usize,
        [0, abi::fs::OPEN_FLAG_READ, 0, 0, 0, 0],
    )
    .with_identity(identity);
    let mut arguments = Arguments {
        context: &mut context,
        path: Some(BOOT_GREETING_PATH),
        second_path: None,
        buffer: None,
        second_buffer: None,
    };

    match crate::syscall::serve(&mut arguments) {
        Some(Ok(dispatch)) => {
            let mut context = SyscallContext::new(
                ::syscall::SyscallNumber::Close as usize,
                [dispatch.value, 0, 0, 0, 0, 0],
            );
            let mut arguments = Arguments::plain(&mut context);
            let _ = crate::syscall::serve(&mut arguments);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    //! The two tables that name a path, pinned together.
    //!
    //! There are two, and neither can name the other: `fs::layout` is the
    //! namespace's own statement (layer 7) and `security::mac`'s prefixes are
    //! the policy's (layer 6), and `security` may not name `fs`.  So the
    //! relationship lives here, at the layer that may name both, as a test
    //! rather than as prose: a path the layout calls one thing and the policy
    //! labels another is a rule about a subtree nobody is enforcing.
    //!
    //! Measured: this is not hypothetical.  `/system` gained a MAC label and a
    //! zone at different times, and the first `exec` of a program under
    //! `/system` was refused by the policy the moment the file moved there,
    //! because the label existed and no rule covered it.

    use fs::layout::Zone;
    use security::mac;

    /// Every zone the policy labels is labelled with the type it means.
    ///
    /// Three of the seven are labelled: `/system`, `/apps` and `/data`, plus
    /// `/dev` and `/tmp`.  `/proc` and `/service` are unlabelled on purpose:
    /// a view the kernel serves has no user-visible mutation for a label to
    /// guard, so the policy has nothing to say about it and says so by
    /// answering `MAC_TYPE_UNLABELED`.
    #[test]
    fn the_layout_and_the_labels_agree_about_which_zone_is_which() {
        for (zone, expected) in [
            (Zone::System, mac::MAC_TYPE_SYSTEM),
            (Zone::Apps, mac::MAC_TYPE_APPS),
            (Zone::Data, mac::MAC_TYPE_USER),
            (Zone::Dev, mac::MAC_TYPE_DEVICE),
            (Zone::Temp, mac::MAC_TYPE_TMP),
        ] {
            assert_eq!(
                mac::object_type_for_path(zone.root()),
                expected,
                "{zone:?} is labelled with the type it means"
            );
            // And a path under the root, which is the case a rule is actually
            // asked about.
            let mut inside = alloc::string::String::from(zone.root());
            inside.push_str("/a-file");
            assert_eq!(
                mac::object_type_for_path(&inside),
                expected,
                "{inside} is inside {zone:?}"
            );
        }
    }

    /// The two views are unlabelled, and that is a decision rather than an
    /// omission.
    ///
    /// A synthetic filesystem refuses every mutation in its own
    /// implementation, so a label over it would be a second answer to a
    /// question already answered, and the two could disagree.
    #[test]
    fn the_two_views_are_unlabelled() {
        for zone in [Zone::Proc, Zone::Service] {
            assert_eq!(
                mac::object_type_for_path(zone.root()),
                mac::MAC_TYPE_UNLABELED,
                "{zone:?} has no mutation for a label to guard"
            );
        }
    }

    /// A path that shares a zone's first characters but is not inside it is
    /// unlabelled by both tables.
    ///
    /// `/database` is the case a byte-prefix comparison gets wrong in both, and
    /// the two getting it wrong together is worse than either alone: the
    /// layout would refuse a write the policy allowed, or the reverse.
    #[test]
    fn a_lookalike_path_is_not_in_a_zone() {
        assert_eq!(Zone::for_path("/database"), None);
        assert_eq!(
            mac::object_type_for_path("/database"),
            mac::MAC_TYPE_UNLABELED
        );
    }
}
