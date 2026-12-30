# Protofire RFCs

An RFC is a design document for a change that is too large to argue inside a
commit: it states the problem, the options that were really considered, the
decision, and what would show the decision was wrong.  This directory is where
those documents live, and this file is the process that produces them.

The code remains the source of truth about *what exists*,
[`docs/status.md`](../status.md) is the summary of that, and
[`docs/roadmap.md`](../roadmap.md) is what is missing and in what order.  An RFC
is the record of *what was decided and why*, including the options that were not
taken, which no amount of reading the final diff can recover.

An RFC goes one level below those documents on purpose.  A roadmap row says
"shared memory, four numbers, one mechanism"; the RFC is where "two processes
naming one region" stops being a sentence and becomes an interface with a
failure behaviour.  The rule this tree keeps rediscovering is that a decision
recorded only as code is a decision a reader has to reverse-engineer, and the
first reader to get it wrong is the one who changes it.

---

## When one is required

Write one, before the code, when a change would:

- add or change an interface between subsystems that other code will build on,
  the shape a driver, a filesystem or a scheduler hands to its consumers;
- start a new subsystem, or a new machine under `arch/`;
- change a format that outlives a boot: on-disk, on-wire, or the syscall ABI
  beyond what [`docs/fmts/syscall-abi.md`](../fmts/syscall-abi.md) already
  fixes;
- change a policy a document states as settled, including a decision
  [`docs/status.md`](../status.md) records as deliberate, or one
  [`docs/roadmap.md`](../roadmap.md) calls a decision and not wiring;
- need more than one commit to land.

It is **not** required, and is usually a wasted document, for a bug fix, a new
driver that fits an interface that already exists, a test, a ratchet
re-record, or an edit to prose.  The whole of Level 7.5 is the counter-example
worth keeping: five kernel defects were found by a reader, fixed one commit each,
and every one of them was a defect **against** a decision already written down,
so none of them needed an RFC.  When in doubt, an issue is where an idea is
allowed to be unfinished, and an RFC is where it stops being.

## Lifecycle and status

Every RFC opens with a status line, and the status is the first thing a reader
looks at:

| Status | Means |
|--------|-------|
| **Draft** | Written and under discussion; not a decision |
| **Proposed** | Ready for a decision; the commit that carries it is open |
| **Accepted** | Decided.  Code that implements it refers back to it |
| **Implemented** | The code is in the tree; the document now records why |
| **Superseded** | Replaced by a later RFC, which is named in its header |
| **Rejected** | Considered and not taken, with the reason kept |

A merged RFC is a record, not a wiki page.  It gets edited for typos and for its
status moving as the code lands, but a change of decision is a new RFC that
supersedes the old one.  The old document stays: "we thought about this and chose
otherwise" is information, and deleting it would be the same mistake as deleting
a failing test.

## Numbering and layout

Files are `docs/rfcs/<four digits>-<short title>.md`, numbered in the order
they are accepted, starting at `0001`.  A number is never reused, not even after a
rejection.  [`0000-template.md`](0000-template.md) is not an RFC and is not
numbered.

`NNNN` is four **decimal** digits, zero-padded: `0009` is nine and `0010` is ten,
and no file ever carries a letter.  The padding is what makes the directory's
order (`ls`, `sort`, a diff) equal to the numeric order.  Numbers are global and
monotonic, so a skipped number stays skipped.

Two mechanical facts about this directory are checked by
[`scripts/check-rfcs.sh`](../../scripts/check-rfcs.sh), which the gate runs:
those numbers, and the statuses below.  It also **generates** the index from the
documents themselves, so a document's status and the table that lists it cannot
drift apart.  `--record` is how the table is written after a status moves, and a
hand-written row is a failure rather than an edit.

## Writing one

Copy the template and fill it in.  Its sections exist because a design that
cannot answer them is not finished; if one genuinely does not apply, delete it
and say why rather than leaving it empty.

Keep the document about the decision, not about the code that will implement it,
the diff is the diff.  Cite files by name so a reader can find the current shape,
and remember that [`scripts/check-docs.sh`](../../scripts/check-docs.sh) checks
this directory like any other document: a citation that names a file the tree
does not have is a failed build, not a typo.

An RFC that says "we will test it" has no section on how it is proven.  Name the
test, the boot line or the gate, and say what would fail; this tree's own record
is that a claim no gate exercises is "implemented", not "verified".

## Reviewing one

An RFC is reviewed like a commit, and the review is about the design: what the
options really are, which one the evidence supports, and what would show the
choice was wrong to make.  [`MAINTAINERS`](../../MAINTAINERS) names who answers
for the subsystems it touches.

Today the project has one core maintainer, so acceptance is theirs; the rule is
written for the shape the roadmap is working toward, and a second maintainer
changes who answers, not what the answer has to say.

Accepting a design and implementing it are separate acts.  An RFC that is
accepted and then never built is still a decision the next person can read, and
its status says which of the two happened.

## The documents

<!-- rfcs-table:start -->
| RFC | Status | Subject |
|-----|--------|---------|
| [0055](0055-put-administrative-and-filesystem-bypasses-under-identity.md) | Implemented | Put administrative and filesystem bypasses under the identity policy |
| [0054](0054-keep-shared-memory-from-being-write-and-execute.md) | Implemented | Keep shared memory from being writable and executable |
| [0053](0053-make-fork-and-copy-on-write-safe-on-a-shared-space.md) | Implemented | Make fork and copy-on-write safe on a shared address space |
| [0052](0052-make-signals-process-scoped-and-authorize-senders.md) | Implemented | Make signals process-scoped and authorize the sender |
| [0051](0051-guard-the-user-stack-with-an-unmapped-page.md) | Implemented | Guard the user stack with an unmapped page |
| [0050](0050-let-a-process-drop-its-identity.md) | Implemented | Let a process drop its identity and carry it into access checks |
| [0049](0049-make-process-state-and-wait-reasons-queryable.md) | Implemented | Make process state and wait reasons queryable |
| [0048](0048-let-a-program-wait-for-a-thread.md) | Implemented | Let a program wait for a thread and read its status |
| [0047](0047-split-ring-3-decoding-from-execution.md) | Implemented | Split ring-3 decoding from execution and dispatch every call once |
| [0046](0046-let-a-signal-terminate-a-process.md) | Implemented | Let a signal terminate a process and finish exits once |
| [0045](0045-bound-the-task-table-with-admission-control.md) | Implemented | Bound the task table with admission control |
| [0044](0044-scope-process-waits-to-children-and-reap-orphans.md) | Implemented | Scope process waits to children and reap orphans |
| [0043](0043-add-a-system-test-suite-with-per-case-verdicts.md) | Implemented | Add a system-test suite with per-case verdicts |
| [0042](0042-expose-file-timestamps.md) | Implemented | Expose file timestamps to programs |
| [0041](0041-make-the-quick-gate-the-daily-floor.md) | Implemented | Make the quick gate the daily floor |
| [0040](0040-quiet-a-programs-diagnostics.md) | Implemented | Quiet a program's own diagnostics |
| [0039](0039-port-the-old-shell-commands.md) | Implemented | Port the old shell's commands into a shell core |
| [0038](0038-write-a-terminal-directly.md) | Implemented | Write a terminal directly, not through the log |
| [0037](0037-attach-the-interactive-shell-to-the-serial-line.md) | Implemented | Attach the interactive shell to the serial line |
| [0036](0036-run-an-interactive-shell.md) | Implemented | Run an interactive shell |
| [0035](0035-pin-a-stable-toolchain-for-the-never-type.md) | Implemented | Pin a stable toolchain for the never type |
| [0034](0034-check-the-load-boot-cpu-count.md) | Implemented | Check the load boot's online CPU count |
| [0033](0033-allow-merges-in-the-history.md) | Implemented | Allow merges in the history |
| [0032](0032-give-each-boot-case-its-own-verdict-and-watchdog.md) | Implemented | Give each boot case its own verdict and watchdog |
| [0031](0031-run-a-bounded-multicore-load-in-the-gate.md) | Implemented | Run a bounded multicore load in the gate |
| [0030](0030-keep-the-native-abi-in-protofire.md) | Accepted | Keep the native ABI in Protofire |
| [0029](0029-close-the-boot-evidence-gaps.md) | Implemented | Close the boot-evidence gaps |
| [0028](0028-check-the-maintainer-map-in-p0.md) | Implemented | Check the maintainer map in p0 |
| [0027](0027-promote-prose-rules-into-p0-gates.md) | Implemented | Promote prose rules into p0 gates |
| [0026](0026-build-boot-programs-from-their-intent.md) | Implemented | Build the boot programs from their intent |
| [0025](0025-return-the-prose-to-cc-by-sa-4.0.md) | Implemented | Return the prose to CC BY-SA 4.0 |
| [0024](0024-let-the-author-of-a-new-area-maintain-it.md) | Implemented | Let the author of a new area maintain it |
| [0023](0023-let-a-directory-keep-its-own-ignore-list.md) | Implemented | Let a directory keep its own ignore list |
| [0022](0022-say-whose-number-a-descriptor-is.md) | Implemented | Say whose number a descriptor is |
| [0021](0021-persist-the-audit-ring-into-a-mounted-file.md) | Implemented | Persist the audit ring into a mounted file |
| [0020](0020-mount-a-volume-the-machine-found-after-it-booted.md) | Implemented | Mount a volume the machine found after it booted |
| [0019](0019-let-btrfs-grow-a-chunk-when-a-group-fills.md) | Implemented | Let Btrfs grow a chunk when a group fills |
| [0018](0018-let-a-process-have-a-second-thread.md) | Implemented | Let a process have a second thread |
| [0017](0017-let-the-volume-a-boot-builds-take-a-write.md) | Implemented | Let the volume a boot builds take a write |
| [0016](0016-let-btrfs-build-the-volume-it-boots.md) | Implemented | Let Btrfs build the volume it boots from |
| [0015](0015-let-a-btrfs-write-answer-through-write.md) | Implemented | Let a Btrfs write answer through `write` |
| [0014](0014-let-btrfs-allocate-a-metadata-block.md) | Implemented | Let Btrfs allocate a metadata block, and give one back |
| [0013](0013-let-btrfs-update-the-checksum-tree.md) | Implemented | Let Btrfs update the checksum tree a data write invalidates |
| [0012](0012-let-btrfs-write-into-an-uncompressed-extent.md) | Implemented | Let Btrfs write into a file's existing, uncompressed extent |
| [0011](0011-let-xfs-write-into-the-extents-a-file-already-has.md) | Implemented | Let XFS write into the extents a file already has |
| [0010](0010-let-squashfs-write-in-place-on-one-block-files.md) | Implemented | Let SquashFS write, in place, on the one-block files it reads |
| [0009](0009-let-erofs-write-on-the-volumes-it-can-read.md) | Implemented | Let EROFS write, on the volumes this driver can already read |
| [0008](0008-narrow-a-handle-before-it-is-given-away.md) | Implemented | Narrow a handle before it is given away |
| [0007](0007-give-the-kernel-a-log-ring-and-a-call-that-reads-it.md) | Implemented | Give the kernel a log ring, and a call that reads it |
| [0006](0006-put-a-device-behind-the-service-trait.md) | Implemented | Put a device behind the service trait |
| [0005](0005-let-a-program-give-a-handle-to-another-process.md) | Implemented | Let a program give a handle to another process |
| [0004](0004-fan-a-wake-out-to-registered-waiters.md) | Implemented | Fan a wake out to the instances that registered |
| [0003](0003-name-the-object-a-waiter-waits-on.md) | Implemented | Name the object a waiter waits on |
| [0002](0002-wake-the-waiters-a-futex-word-names.md) | Implemented | Wake the waiters a futex word names, not every blocked task |
| [0001](0001-name-a-memory-region-two-processes-both-map.md) | Implemented | Name a memory region two processes both map |
<!-- rfcs-table:end -->

The table is generated from the documents between the two markers above.  Each
document's own status line is the authority, and
[`scripts/check-rfcs.sh`](../../scripts/check-rfcs.sh) is what keeps the table
saying the same thing.
