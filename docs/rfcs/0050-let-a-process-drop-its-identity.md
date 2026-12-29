# RFC 0050: Let a process drop its identity and carry it into access checks

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-12-28
- **Supersedes:** none

## Summary

Give a process a real identity it can lower at runtime and have every access
decision see that identity.  Two new calls, `SetUid(uid)` and `SetGid(gid)`
(next free numbers, 210 and 211), let a privileged process switch itself and
all its threads to a registered non-root user; once lowered it cannot raise
itself back, and the existing privileged calls answer `PermissionDenied`.
The caller's uid and group replace the fixed boot label that the ring-3
decoders in `kernel/src/process/io/registry.rs` currently set on every
syscall context, and `spawn_from_file` copies the caller's identity instead
of defaulting a child to root.

This is the largest and last plan of the series, and the one that turns
permission handling from a host-only property into a system-testable one.  It
depends on RFC 0047's table and decoder for the new calls.

## Motivation

A program cannot be anything except root.  `Task` in
`kernel/src/scheduler/task.rs` stores `user_id` and `group_id`, both defaulting
to `ROOT_USER_ID`/`ROOT_GROUP_ID`; `fork_current` and `spawn_thread` copy the
parent's identity, and the comment in `life.rs` says plainly that nothing in
this ABI changes a running process's identity.  `spawn_from_file` does not
even copy it: its child is built with `Task::new` defaults, so a spawned child
is root regardless of who called it.

The identity reaches almost nothing.  `GetUid`/`GetGid` in
`kernel/src/process/identity.rs` read it, and the four administrative calls
(`AddUser`, `RemoveUser`, `SetUserPassword`, `SetSecurityDescriptor`) test
`privileged()` against it.  File access does not: the ring-3 wrappers in
`kernel/src/process/io/registry.rs` construct every `SyscallContext` with
`.with_identity(security::mac::MAC_TYPE_SYSTEM)`, with a comment saying the
caller's identity is the boot's own label because no per-process label exists.
`access_query` in `kernel/src/syscall/handlers/filesystem/metadata.rs` then
builds its token from that label, not the process's uid, and
`SecurityToken::for_mac_type` always supplies the guest ids 1000/1000.  So the
tree cannot construct a non-root caller, cannot test that a lowered process is
denied a mode-protected file, and cannot test that administrative calls refuse
a non-root caller except by constructing a host fixture.

## Current state

- `security/src/token.rs` defines `ROOT_USER_ID = 0`, `ROOT_GROUP_ID = 0`,
  `DEFAULT_GUEST_USER_ID = 1000`, `DEFAULT_GUEST_GROUP_ID = 1000`, and a
  `SecurityToken::for_mac_type` used where only a label is known.
- `security/src/users.rs` holds a registered user table with `by_uid` and
  `add`/`remove`; `kernel/src/process/identity.rs` exposes `AddUser`,
  `RemoveUser`, `SetUserPassword` and `SetSecurityDescriptor` to ring 3,
  each guarded by `privileged()` (uid == `ROOT_USER_ID`).
- `kernel/src/process/io/registry.rs` has seventeen
  `.with_identity(security::mac::MAC_TYPE_SYSTEM)` constructions; the other
  decoders in `kernel/src/process/io/paths.rs`, `kernel/src/process/io/reads.rs`
  and `kernel/src/process/io/streams.rs`, plus
  `kernel/src/process/memory.rs`, `kernel/src/process/network/` and
  `kernel/src/volume.rs`, build contexts the same way; `kernel/src/policy.rs`
  passes an explicit identity through `open_as`.  There are 53
  `.with_identity(` sites across those files.
- `mac::check_file` and `mac::check_process` in `security/src/mac/check.rs`
  take a `MacType` subject and an audit uid and consult only the MAC policy;
  the shipped policy starts with `enabled: false` in
  `security/src/mac/policy.rs`, and `open_resolved` in
  `kernel/src/syscall/handlers/filesystem/io.rs` passes the label with audit
  uid `0`.  Mode bits are evaluated only in `access_query_resolved` in
  `kernel/src/syscall/handlers/filesystem/metadata.rs`, through
  `SecurityToken::for_mac_type(label)`, which gives every label the guest
  uid/gid 1000/1000 rather than the calling process's identity.
- `Scheduler::fork_current` copies `(user_id, group_id, cpu_affinity)` from
  the parent; `spawn_from_file` in `kernel/src/scheduler/core/life.rs` calls
  `Task::new` and `identify`, inheriting nothing; `spawn_thread` copies the
  template's identity.
- `abi/src/number.rs` ends at 207 before this series; RFC 0048 uses 208, RFC
  0049 uses 209, so these calls take 210 and 211.

## Design

### Changing identity

`SetUid(uid)` and `SetGid(gid)`:

- Target uid/gid must be a registered account: uid through
  `security::users::by_uid`, and gid through a lookup the change adds beside
  it (the table has no `by_gid` today, only each user's `gid` field).  An
  unregistered id answers `NotFound`, so a process cannot slide into an id no
  user table describes.
- A privileged caller (`uid == ROOT_USER_ID`) may set any registered uid or
  gid.  A non-privileged caller may pass its current id as a no-op and gets
  `PermissionDenied` for anything else; it can never raise itself.
- The change applies to every task with the caller's pid (the main thread
  and every sibling), because identity is a property of the process.  A thread
  spawned later inherits the new identity through the existing template copy.
- `GetUid`/`GetGid` answer the new values; the process listing shows them;
  `privileged()` now naturally answers false for the listed administrative
  calls, which return `PermissionDenied`.
- No call raises identity after it has left root; the one-way rule is the same
  `privileged()` check, not a separate capability.

Lowering uid does not by itself lower a MAC label unless the label is derived
from it: see the next section.

### Carrying identity into access checks

The hardcoded `MAC_TYPE_SYSTEM` in the decoders is replaced by a single
derivation from the caller's identity, used at every context construction:

- root (`ROOT_USER_ID`) keeps `MAC_TYPE_SYSTEM`, which is what every existing
  program gets today;
- any other registered uid derives the user-class label (`MAC_TYPE_USER`),
  with a `SecurityToken` carrying the process's real uid and gid rather than
  the guest default that `for_mac_type` supplies for an unknown identity;
- the derivation lives in one function in `security` (or beside
  `security::token`), so a family that forgets to use it is a missed call site
  found by the audit, not a second policy.

Deriving the label alone does not make a lowered caller denied a
mode-protected file: `mac::check_file` is the MAC policy (shipped disabled),
and mode bits are consulted only by `AccessQuery` today.  The design therefore
also wires the derived token into `open_resolved` in
`kernel/src/syscall/handlers/filesystem/io.rs`: an `Open` of an existing file
must evaluate the requested read or write permission against the file's
`PermissionMetadata` with that token, answering `PermissionDenied` when the
owner, group and other bits do not grant it.  `AccessQuery` uses the same
token, so its record reports the same decision instead of a guest-uid guess.
Creating a new file keeps the volume's default owner and mode; assigning the
creator's uid/gid and checking directory write bits is out of scope for this
change and named under unresolved questions.

The audit is part of the change: every `.with_identity(...)` or context
construction in `kernel/src/process/`, `kernel/src/syscall/handlers/`,
`kernel/src/volume.rs` and `kernel/src/policy.rs` must call the derivation or
pass an identity already derived from the caller; a host test checks that a
non-root token produced from a given uid grants/denies mode bits as the file's
owner and mode require, and a ring-3 case confirms the end-to-end denial.

`spawn_from_file` in `kernel/src/scheduler/core/life.rs` copies the parent's
`(user_id, group_id)` (and the derived label) from the task named by
`parent_pid` at the time it admits the child, or returns `NotFound` if the
parent vanished; a spawned child runs as its caller, matching `fork`'s
inheritance.  Because the method is `#[cfg(target_os = "none")]`, the copy is
factored into a host-callable helper so a host test can drive it, with the
ring-3 case proving the same on a machine.

### What stays out

- Supplementary groups and group lists are not added; one primary gid is what
  the task stores today.
- A capability set beyond uid == root is not added.  The tree's security
  model is uid-based; splitting capabilities would be its own RFC.
- Changing another process's identity is not added; only self-change.
- Assigning a creator's uid/gid to newly created files and enforcing
  directory write bits are not added; the system case opens existing files.

## Alternatives

**Add `SetUid` without wiring labels into access checks.**  That makes
`GetUid` change and nothing else; a lowered process would still open every
file as the system label.  The tree's own comment names this as the missing
half, and a permission test would pass while access control was absent.

**Use a session/role table instead of uid.**  A separate login mechanism is a
larger design with no consumer here; the user table already exists and uid is
already stored on every task and every file's permission metadata.

**Make identity a per-thread property.**  Threads share a process's address
space, descriptors and files; a process identity is the coherent unit.  Fork
and thread copies continue from the process's current values.

## Drawbacks

- Touches security decisions across many decode sites; a missed site would
  keep the boot label for one family.  The audit list and the test that
  derives the label per family are the guard.
- Existing programs and tests all behave as root, so the default path is
  unchanged, but `spawn_from_file`'s change is observable if a non-root parent
  exists later; until then every spawned child is still root.
- Two new syscall numbers move `PUBLIC_SYSCALL_COUNT`, the pinned tests and
  the ABI document, and the user table gains a required registration before a
  drop can succeed.
- A non-root process cannot perform the in-tree boot's administrative setup;
  the init program and the system tests that need it must drop only after
  finishing privileged work.

## Compatibility and migration

Both calls are additive.  The visible change for existing programs is none:
every boot program runs as root, derives `MAC_TYPE_SYSTEM` as before, and
keeps every privilege.  `spawn_from_file` inherits identity from the parent,
which for existing callers is root.  Update `docs/fmts/syscall-abi.md`,
`docs/status.md` where it describes identity as inherited-only; the family
comment in `kernel/src/process/identity.rs` and the fork identity comment in
`kernel/src/scheduler/core/life.rs`, both of which say nothing in this ABI
changes a running process's identity, must be corrected too.  `SECURITY.md`
does not describe identity today and needs no edit for this clause.

## How this is proven

Host tests:

- setting uid/gid on a process updates every task with its pid and a later
  spawned thread inherits it;
- a non-root caller gets `PermissionDenied` from `AddUser`,
  `RemoveUser`, `SetUserPassword`, `SetSecurityDescriptor`, and from trying to
  change its uid; setting its current uid is a no-op success;
- `SetUid` to an unregistered uid is `NotFound`;
- the derived token from uid 1000 against a file owned by 1000 mode 0600
  grants owner bits and denies another uid; the `access_query` record reports
  that denial in its granted bits (the call itself returns a record, not an
  error), and `open_resolved` returns `PermissionDenied` for the denied case;
- the factored identity-copy helper carries the parent's identity into a
  spawned child's scheduler record, with the ring-3 case below proving the
  same path on a machine.

Ring-3 system tests in `apps/systest/src/main.rs` (full suite, since they
need add-user setup and a mode-protected file):

- `identity-drop`: as root, add a user uid 1000/gid 1000, create two files
  under the scratch directory, one owned by 1000 with mode 0600 and one owned
  by root with mode 0600, through `SetSecurityDescriptor`; `SetUid`/`SetGid`
  to 1000 and assert `GetUid` and `GetGid`; opening and reading the first
  succeeds, opening the second (for read or write) answers `PermissionDenied`;
- after the drop, `AddUser` and `SetSecurityDescriptor` answer
  `PermissionDenied`, and `SetUid(0)` does too;
- a forked child and a spawned child of the dropped process both report uid
  1000 through `GetUid`;
- the identity query through RFC 0049's record shows the uid/gid on the
  process and its threads.

The case must restore nothing (the process cannot regain root); its directory
and file cleanup happens before the drop, or is left harmless in the scratch
path.  Run `identity-drop` as the last full-suite case, or inside a forked
child that the root parent waits for, so the systest process that runs other
cases stays root after this one.

## Execution plan

1. **ABI and wrappers.**  Add `SetUid = 210`, `SetGid = 211` to
   `abi/src/number.rs`, move the count and pinned tests, document both in
   `docs/fmts/syscall-abi.md`, add `user_abi` wrappers.  Done when the `abi`
   and `user_abi` tests pass.
2. **Scheduler identity change.**  Add the one-way change operation over all
   tasks of the caller's pid in `kernel/src/scheduler/core/` and the accessors
   in `kernel/src/scheduler/mod.rs`; make `spawn_from_file` inherit identity.
   Done when the host tests for change, refusal and inheritance pass.
3. **Label derivation and open-path mode check.**  Introduce the single
   derivation function and its token; replace the fixed `MAC_TYPE_SYSTEM`
   contexts in `kernel/src/process/io/registry.rs` and every other decoder
   site; audit the families; enforce the file's mode bits with that token in
   `open_resolved` in
   `kernel/src/syscall/handlers/filesystem/io.rs`, answering
   `PermissionDenied`, and have `AccessQuery` use the same token.  Done when
   the audit has no fixed label left and the host token and open-denial tests
   pass.
4. **Handlers.**  Add the two decode/execute entries on the RFC 0047 table;
   map `NotFound`/`PermissionDenied` per the rules.  Done when the handler
   tests pass.
5. **System case.**  Add `identity-drop` to the full list and
   `tools/xtask/src/gate/expected.rs`, with the setup and cleanup ordered so
   no cleanup needs root after the drop.  Done when the full suite passes on
   x86_64.
6. **Documents and floor.**  Correct the comments claiming identity cannot
   change, update `docs/status.md`, re-record
   `scripts/crate-tests-baseline.txt`, and run `sh scripts/verify.sh p0` and
   the p3 tier that runs the full suite.

**Stop conditions:** if any existing boot program's access relies on the
label being system after a non-root path is introduced, stop and report it;
the boot programs all stay root, so a failure here means an unintended
identity leak, not a reason to relax the rule.

## Unresolved questions

- Whether uid registration should be required for a drop, or any id in the
  user range allowed; this plan requires registration so `by_uid` always
  answers.
- Whether a future capability model replaces `uid == ROOT_USER_ID` as the
  privilege test.
- Whether group membership beyond the primary gid is needed for file access;
  the RFC checks only the primary gid against the file's group.
- Whether newly created files should take the creator's uid/gid and whether
  directory write bits should be enforced on create; both are out of scope
  here, and the system case opens files created before the drop.
