//! kernel/src/syscall/handlers/policy.rs
//!
//! The MAC policy: its status, its mode, its rules, and the two checks a write
//! makes.
//!
//! One family of the calls `syscall::handlers` serves.  It sees the
//! module's imports because a child module may reach its parent's items.

use super::*;

/// Report the MAC policy's state.
///
/// Arguments: five reserved slots that must be zero.  Answers
/// `enabled | default_deny << 1 | rule_count << 8 | label_count << 32`.
///
/// A packed word rather than a struct because a syscall returns one `usize`,
/// and a program that wanted four fields would otherwise need a second call per
/// field.  The layout is stated here and in no other place, which is what lets
/// it be a number.
pub fn mac_get_status(
    _table: &mut SyscallTable,
    arguments: &mut Arguments<'_>,
) -> Result<Dispatch> {
    validate_zeroed_args(arguments.context, 0)?;
    let state = mac::policy_state().lock();
    let mut value = 0usize;
    if state.policy.enabled {
        value |= 1;
    }
    if state.policy.default_deny {
        value |= 1 << 1;
    }
    value |= state.policy.rule_count().min(0xFF) << 8;
    value |= state.label_count().min(0xFFFF) << 32;
    Ok(Dispatch::complete(value))
}

/// Turn enforcement on or off.
///
/// Arguments: `0` disables, `1` enables, then four reserved slots that must be
/// zero.  Answers the previous state.
///
/// Disabling is permitted and is not a security hole in this kernel: the policy
/// is off at boot, so a program that can call this already runs as something
/// the kernel trusts.  When there is a process layer, this becomes a call the
/// policy itself gates, which is why the handler does not check `identity`
/// today rather than because it forgot.
pub fn mac_set_mode(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let enable = arguments.context.arg(0);
    if enable > 1 {
        return Err(Error::InvalidArgument);
    }
    validate_zeroed_args(arguments.context, 1)?;
    let mut state = mac::policy_state().lock();
    let previous = state.policy.enabled;
    state.policy.enabled = enable == 1;
    Ok(Dispatch::complete(usize::from(previous)))
}

/// Add one allow rule.
///
/// Arguments: `subject, object, class, permissions, replace`, then one reserved
/// slot that must be zero.  Answers the number of rules after the addition.
///
/// The five values are the rule's own fields in the order
/// [`mac::MacRule`] declares them, so a caller that read the type knows the
/// argument order without reading this function.  An unknown class or type is
/// refused rather than stored: a rule matching nothing is a rule that silently
/// does nothing, and a policy is the wrong place for a silent no-op.
pub fn mac_add_rule(_table: &mut SyscallTable, arguments: &mut Arguments<'_>) -> Result<Dispatch> {
    let subject = arguments.context.arg(0) as mac::MacType;
    let object = arguments.context.arg(1) as mac::MacType;
    let class = arguments.context.arg(2) as mac::MacClass;
    let perms = arguments.context.arg(3) as mac::MacPermission;
    let replace = arguments.context.arg(4);
    if replace > 1 {
        return Err(Error::InvalidArgument);
    }
    validate_zeroed_args(arguments.context, 5)?;

    if !mac::is_known_type(subject) || !mac::is_known_type(object) {
        return Err(Error::InvalidArgument);
    }
    if !mac::is_known_class(class) {
        return Err(Error::InvalidArgument);
    }

    let rule = mac::MacRule {
        subject,
        object,
        class,
        perms,
    };
    let mut state = mac::policy_state().lock();
    state.policy.add_rule(rule, replace == 1);
    Ok(Dispatch::complete(state.policy.rule_count()))
}

/// Ask whether this caller may write this path, and whether the path is
/// writable at all.
///
/// The three mutations share the question and the order: the policy is asked
/// before the path resolves, so a denial does not tell the caller whether
/// the path exists.  A caller with no identity is unlabelled, which is what
/// `open` treats it as too.
///
/// Two questions and not one, for the reason `open_resolved` gives: the policy
/// answers who is asking, and the mount answers whether anything writes there.
/// Folding them together would make `/system`'s refusal depend on a caller
/// lacking a permission rather than on the mount being the running code, and a
/// caller granted everything would be granted that too.
pub(super) fn mac_write_checked(
    table: &SyscallTable,
    context: &SyscallContext,
    path: &str,
) -> Result<()> {
    let subject = crate::process::caller_token(context).mac_type();
    mac::check_file(subject, path, mac::MAC_CLASS_FILE, mac::MAC_PERM_WRITE, 0)?;
    write_allowed_by_mount(table, path)
}

/// Refuse a write into a place that is closed to writes.
///
/// Two questions, and both are asked because the answer can come from either.
///
/// **The path's zone**, which says what the path is.  This is the one that
/// decides on every machine this tree boots today: no machine has a second
/// partition to mount at `/system`, so `/system` is a directory in the boot
/// volume and the mount that answers for `/system/bin/init` claims nothing.
/// Asking only the mount would leave the system area writable on every boot,
/// and the layout would be a statement of intent rather than a rule.
///
/// **The mount's flags**, which say what the volume is.  A `/system` mounted
/// as its own read-only volume is refused here too, and so is anything else a
/// boot chooses to mount read-only.  This half is not redundant: a boot may
/// mount a recovery or installer volume read-only at a path no zone names.
///
/// See `fs::layout::Zone::for_path` for why the path and the mount are
/// different questions, and `open_resolved` for why neither is the policy's.
pub(super) fn write_allowed_by_mount(table: &SyscallTable, path: &str) -> Result<()> {
    if fs::layout::Zone::refuses_write(path) {
        return Err(Error::PermissionDenied);
    }
    match table.namespace() {
        Some(namespace)
            if namespace
                .flags_for(path)
                .is_some_and(fs::mount::MountFlags::is_read_only) =>
        {
            Err(Error::PermissionDenied)
        }
        _ => Ok(()),
    }
}

/// Refuse a path change whose parent directory the caller may not write.
///
/// The MAC check and the mount's read-only flag say what the policy allows;
/// the directory's own mode bits say whether this caller may add, remove or
/// rename entries in it.  Both are asked: a file created inside a directory
/// is a write to that directory even when the file itself did not exist yet.
pub(super) fn parent_directory_write_checked(
    table: &SyscallTable,
    context: &SyscallContext,
    resolved: &str,
) -> Result<()> {
    let parent = match resolved.rfind('/') {
        Some(0) | None => "/",
        Some(index) => &resolved[..index],
    };
    let namespace = table.namespace().ok_or(Error::NotFound)?;
    let node = match namespace.lookup(parent) {
        Ok(node) => node,
        // A mount point's own root is not a directory entry in the filesystem
        // below it, so a lookup of the mount path answers `NotFound` while
        // the operation itself may still succeed.  A truly absent parent is
        // refused by the filesystem's own call, which is the answer the caller
        // would have received anyway.
        Err(Error::NotFound) => return Ok(()),
        Err(error) => return Err(error),
    };
    let metadata = node.metadata()?;
    if metadata.kind != fs::types::NodeKind::Directory {
        return Err(Error::InvalidArgument);
    }
    if !metadata.security.grants_access(
        fs_abi::ACCESS_WRITE_BIT | fs_abi::ACCESS_EXECUTE_BIT,
        crate::process::caller_token(context),
    ) {
        return Err(Error::PermissionDenied);
    }
    Ok(())
}
