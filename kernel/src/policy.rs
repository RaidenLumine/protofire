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

/// Install the boot's MAC rules into `policy`.
///
/// Kept as a pure function over `MacPolicy` so host tests can verify the exact
/// rule set installed at boot without mutating the process-global policy state
/// concurrently with other tests.
pub(crate) fn install_default_rules(policy: &mut security::mac::policy::MacPolicy) {
    use security::mac;

    // System label: read and write unlabelled files, the scratch zone (`/tmp`),
    // and the persistent user zone (`/data`).
    for object in [
        mac::MAC_TYPE_UNLABELED,
        mac::MAC_TYPE_TMP,
        mac::MAC_TYPE_USER,
    ] {
        policy.add_rule(
            mac::MacRule {
                subject: mac::MAC_TYPE_SYSTEM,
                object,
                class: mac::MAC_CLASS_FILE,
                perms: mac::MAC_PERM_READ | mac::MAC_PERM_WRITE,
            },
            true,
        );
    }
    // `/apps` (`Zone::Apps`) is writable and executable for the system label
    // so installers and administrative shells can inspect, create, update, and
    // run installed applications.
    policy.add_rule(
        mac::MacRule {
            subject: mac::MAC_TYPE_SYSTEM,
            object: mac::MAC_TYPE_APPS,
            class: mac::MAC_CLASS_FILE,
            perms: mac::MAC_PERM_READ | mac::MAC_PERM_WRITE | mac::types::MAC_PERM_EXEC,
        },
        true,
    );
    // `/dev` (`Zone::Dev`) allows read and write for the system label so
    // system tasks can inspect device views and access writable device nodes
    // or mounted removable media under `/dev/media`.
    policy.add_rule(
        mac::MacRule {
            subject: mac::MAC_TYPE_SYSTEM,
            object: mac::MAC_TYPE_DEVICE,
            class: mac::MAC_CLASS_FILE,
            perms: mac::MAC_PERM_READ | mac::MAC_PERM_WRITE,
        },
        true,
    );
    // `/system` (`Zone::System`): **read** only, never write.  The write half
    // is refused by policy, zone, and mount flags alike.
    policy.add_rule(
        mac::MacRule {
            subject: mac::MAC_TYPE_SYSTEM,
            object: mac::MAC_TYPE_SYSTEM,
            class: mac::MAC_CLASS_FILE,
            perms: mac::MAC_PERM_READ,
        },
        true,
    );
    // Lowered user identity (`MAC_TYPE_USER`): may read and write `/tmp` and
    // `/data`.
    for object in [mac::MAC_TYPE_TMP, mac::MAC_TYPE_USER] {
        policy.add_rule(
            mac::MacRule {
                subject: mac::MAC_TYPE_USER,
                object,
                class: mac::MAC_CLASS_FILE,
                perms: mac::MAC_PERM_READ | mac::MAC_PERM_WRITE,
            },
            true,
        );
    }
    // Lowered users may read `/system` and read/execute `/apps` to run
    // installed programs, and may read `/dev` to stat/list/read device views.
    // Writes to `/system`, `/apps`, and `/dev` remain denied under default-deny.
    policy.add_rule(
        mac::MacRule {
            subject: mac::MAC_TYPE_USER,
            object: mac::MAC_TYPE_SYSTEM,
            class: mac::MAC_CLASS_FILE,
            perms: mac::MAC_PERM_READ,
        },
        true,
    );
    policy.add_rule(
        mac::MacRule {
            subject: mac::MAC_TYPE_USER,
            object: mac::MAC_TYPE_APPS,
            class: mac::MAC_CLASS_FILE,
            perms: mac::MAC_PERM_READ | mac::types::MAC_PERM_EXEC,
        },
        true,
    );
    policy.add_rule(
        mac::MacRule {
            subject: mac::MAC_TYPE_USER,
            object: mac::MAC_TYPE_DEVICE,
            class: mac::MAC_CLASS_FILE,
            perms: mac::MAC_PERM_READ,
        },
        true,
    );
    // Process signalling rules: system subjects (root) may signal system and
    // user processes, and user subjects may signal user processes; the uid
    // check in `send_signal_to` remains the floor.
    for (subject, object) in [
        (mac::MAC_TYPE_SYSTEM, mac::MAC_TYPE_SYSTEM),
        (mac::MAC_TYPE_SYSTEM, mac::MAC_TYPE_USER),
        (mac::MAC_TYPE_USER, mac::MAC_TYPE_USER),
    ] {
        policy.add_rule(
            mac::MacRule {
                subject,
                object,
                class: mac::MAC_CLASS_PROCESS,
                perms: mac::types::MAC_PERM_SIGNAL,
            },
            true,
        );
    }
    policy.enabled = true;
}

/// Enable the policy, install the rules granting read and write, and make
/// `open` decide both ways.
///
/// The rules cover `MAC_TYPE_UNLABELED`, `MAC_TYPE_TMP`, `MAC_TYPE_USER`,
/// `MAC_TYPE_SYSTEM`, `MAC_TYPE_APPS`, and `MAC_TYPE_DEVICE` while keeping
/// `default_deny` enabled so untrusted subjects and ungranted operations
/// remain refused.
pub fn exercise() {
    use security::mac;

    {
        let mut state = mac::policy_state().lock();
        install_default_rules(&mut state.policy);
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
        read_buffer: None,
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

    /// Default MAC rules cover `/apps` and `/dev` for both system and lowered
    /// user identities while keeping `default_deny` active.
    #[test]
    fn default_rules_cover_apps_and_dev_with_default_deny_intact() {
        let mut policy = mac::policy::MacPolicy::new();
        super::install_default_rules(&mut policy);
        assert!(policy.enabled);
        assert!(policy.default_deny);

        let apps_obj = mac::object_type_for_path("/apps/foo");
        let dev_obj = mac::object_type_for_path("/dev/virtio-blk0/mode");
        assert_eq!(apps_obj, mac::MAC_TYPE_APPS);
        assert_eq!(dev_obj, mac::MAC_TYPE_DEVICE);

        // System (root): stat/read_dir/open(READ), mkdir/open(WRITE), and exec
        // on `/apps`; stat/read_dir/open(READ|WRITE) on `/dev`.
        for perm in [
            mac::MAC_PERM_READ,
            mac::MAC_PERM_WRITE,
            mac::types::MAC_PERM_EXEC,
            mac::MAC_PERM_READ | mac::MAC_PERM_WRITE,
        ] {
            assert_eq!(
                policy.decision(mac::MAC_TYPE_SYSTEM, apps_obj, mac::MAC_CLASS_FILE, perm),
                Some(true),
                "system should have perm {perm} on /apps"
            );
        }
        for perm in [
            mac::MAC_PERM_READ,
            mac::MAC_PERM_WRITE,
            mac::MAC_PERM_READ | mac::MAC_PERM_WRITE,
        ] {
            assert_eq!(
                policy.decision(mac::MAC_TYPE_SYSTEM, dev_obj, mac::MAC_CLASS_FILE, perm),
                Some(true),
                "system should have perm {perm} on /dev"
            );
        }

        // Lowered user: stat/read_dir/open(READ) and exec on `/apps`,
        // stat/read_dir/open(READ) on `/dev`; writes to `/apps` and `/dev`
        // (such as `mkdir /apps/foo` or `open(WRITE)`) remain denied.
        assert_eq!(
            policy.decision(
                mac::MAC_TYPE_USER,
                apps_obj,
                mac::MAC_CLASS_FILE,
                mac::MAC_PERM_READ
            ),
            Some(true)
        );
        assert_eq!(
            policy.decision(
                mac::MAC_TYPE_USER,
                apps_obj,
                mac::MAC_CLASS_FILE,
                mac::types::MAC_PERM_EXEC
            ),
            Some(true)
        );
        assert_eq!(
            policy.decision(
                mac::MAC_TYPE_USER,
                apps_obj,
                mac::MAC_CLASS_FILE,
                mac::MAC_PERM_WRITE
            ),
            Some(false)
        );
        assert_eq!(
            policy.decision(
                mac::MAC_TYPE_USER,
                dev_obj,
                mac::MAC_CLASS_FILE,
                mac::MAC_PERM_READ
            ),
            Some(true)
        );
        assert_eq!(
            policy.decision(
                mac::MAC_TYPE_USER,
                dev_obj,
                mac::MAC_CLASS_FILE,
                mac::MAC_PERM_WRITE
            ),
            Some(false)
        );

        // Untrusted subject remains denied under default_deny.
        assert_eq!(
            policy.decision(
                mac::MAC_TYPE_UNTRUSTED,
                apps_obj,
                mac::MAC_CLASS_FILE,
                mac::MAC_PERM_READ
            ),
            Some(false)
        );
        assert_eq!(
            policy.decision(
                mac::MAC_TYPE_UNTRUSTED,
                dev_obj,
                mac::MAC_CLASS_FILE,
                mac::MAC_PERM_READ
            ),
            Some(false)
        );
    }
}
