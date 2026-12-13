# RFC 0003: Name the object a waiter waits on

- **Status:** Implemented
- **Author(s):** Raiden Lumine <2557597107@qq.com>
- **Date:** 2026-11-18
- **Supersedes:** none

## Summary

Give every descriptor that can become readable or writable a **`WaitKey`**, and
change the wake that fires when it does from a broadcast to a wake that names it.
This is the mechanism the next sixteen syscall numbers need: `EventFd`,
`TimerFd`, `SignalFd`, `Epoll*` and `Mq*` are five features with one shape, an
object that changes state and a task that wants to be told.

This document decides the mechanism and nothing else.  Each family's own
surface, error set and record layout is a later RFC or a later commit; what is
settled here is the layer beneath them.

## Motivation

The tree has two ways for a task to wait, and neither fits what comes next.

**`block_unless` with `wake_blocked` is the first.**  It is correct and it is
used where it is used: a pipe's reader parks with a re-check inside the
scheduler's lock, and the writer wakes **every** blocked task afterwards.  It
works because the re-check filters a broadcast, and the re-check can be a
re-check because a pipe's condition is in the **kernel**: `available() > 0`
reads a ring this kernel owns.

**`Waiting { key }` with `wake_key` is the second, and it exists because the
first cannot be reused.**  A futex's condition is in user memory, so the kernel
may not re-read it to filter a broadcast; the wake has to name the waiter.
[`docs/rfcs/0002`](0002-wake-the-waiters-a-futex-word-names.md) is that
argument.

The sixteen numbers still unserved in this family need the second shape, not the
first.  `epoll_wait` waits on **many** descriptors at once and must wake when
**any** of them changes; a broadcast leaves it unable to tell which changed, and
a re-check of every interest it holds is a scan whose cost is the caller's
interest list rather than the event.  `TimerFd` and `EventFd` are worse: there
is no condition to re-check at all, only a counter that a wake has to announce.

[`docs/roadmap.md`](../roadmap.md) records the row and its count; this is the
document that turns the row into an interface.

## Current state

By file, because the decision has to fit what exists.

**The readiness question already exists.**  `kernel/src/syscall/table/mod.rs`
has `readiness_at(descriptor, caller) -> u16`, and it already answers "may this
descriptor be read or written **now**" for every kind the table knows: a file is
always both, a pipe is readable when bytes are waiting or the writers are gone,
a local socket and a TCP listener answer from their own queues.  That function
is the **question**; what is missing is the **notification**.

**The descriptor table is the natural home of a key.**  `Descriptor`'s variants
carry the object each one names (`File { node, .. }`, `Pipe { end, .. }`,
`TcpStream { .. }`), and the table hands out the numeric descriptor a program
uses.  A key derived from the descriptor's identity is therefore available
where readiness is already computed.

**`wake_blocked` is the only wake on this path.**  `kernel/src/process/io.rs`
calls it after a successful write, a close that drops a writer, and a local
connect.  Each of those is a pipe or a socket becoming readable, which is
exactly the event `epoll_wait` wants named.

**`Waiting` exists and is unused outside futex.**  `State::Waiting { key,
deadline }`, `FutexKey`, `wake_key` and `wait_on_unless` landed in
[RFC 0002](0002-wake-the-waiters-a-futex-word-names.md).  No
descriptor path uses any of them.

**The scheduler's idle decision asks `has_sleeping`.**  It answers "is anything
still owed a run", and `Waiting` is already in that list.  A third kind of
parked task therefore costs nothing there.

## Design

### The key

A `WaitKey` is a **number that names one object**, and it is the same type the
futex path already has, generalised: a futex is one kind of waitable object, and
a pipe is another.

```rust
/// What a wait is filed under.  One number per object, never reused while the
/// object lives.
pub struct WaitKey(u64);
```

Where it comes from is the design decision, and there are two candidates:

- **a per-object counter**, handed out when the object is made and held by the
  descriptor that names it;
- **the object's address**, which is unique while it lives but is reused after
  it is freed, and is a number a program could predict.

The counter wins, and the reason is the one that matters at run time: a freed
object's address can be the next object's address, so a key made from an address
could wake a waiter that parked on the object that used to be there.  A counter
that is never reissued avoids that by construction, and a `u64` of them is not a
resource this tree can exhaust.

It lives **in the object**, not in the descriptor table, and the last section
gives the reason from `fork`'s own behaviour: two processes share one pipe, so a
per-process counter would give them two keys.

The futex key stays as it is: a `(physical frame, offset)` pair, because a futex
word is named by where it **is** and not by an object the kernel made.  The two
key kinds therefore stay distinct types, and `State::Waiting` holds one or the
other.

### The registry

The scheduler grows a second selection, beside `Blocked`:

```rust
State::Waiting { key: WaitKey, deadline: Option<u64> }
```

`wake_key(key, count)` already releases up to `count` tasks on a key and already
refuses to touch `Blocked` or `Sleeping`.  Nothing about it changes; what
changes is that objects other than futex words start using it.

### Who wakes, and when

The three places that call `wake_blocked` today become the places that call
`wake_key` with the key of the object that changed:

| event | key |
| --- | --- |
| a write puts bytes in a pipe | the pipe's read end |
| a close drops the last writer | the pipe's read end |
| a byte arrives on a socket | the socket's descriptor |
| a local connection is queued | the listener's key |

`wake_blocked` keeps its meaning and keeps its callers **for now**.  The reason
is the one RFC 0002 gave for not converting every waiter: a broadcast is correct
where a re-check exists, and converting a correct path to a keyed one is a
change with no evidence behind it.  What this RFC adds is a **second** wake for
a **second** kind of waiter, and the pipe's existing path stays as the proof that
both can coexist.

That is deliberately not a tidy design.  It is the design this tree's evidence
supports, and the alternative below says what a tidy one would cost.

### Waiting on many: what epoll needs and what this RFC gives it

`epoll_wait` needs to park on **a set** of keys and wake when any one of them
fires.  This RFC does **not** decide epoll's interface; it decides what makes
one implementable.

Two shapes are possible on top of `wake_key`:

- **a task parks once per key**, which is one task in `Waiting` with a set of
  keys and a `wake_key` that matches any member;
- **the epoll instance is itself an object with one key**, and every descriptor
  added to it is registered so its wake also fires the instance's key.

The second is what this RFC recommends, and the reason is the one the whole
document is about: it keeps `wake_key` a function of **one** key and one task,
which is what the futex path already proves, and it puts the fan-in in the
object that wants it rather than in the scheduler every wait goes through.

What the second shape needs and this RFC states but does not build is a
**registration list**: an object may be waited on by more than one epoll
instance, and a wake has to reach all of them.  That list's ownership and its
reclamation are epoll's RFC, not this one.

## Alternatives

**Give every descriptor a key and convert `wake_blocked`'s callers.**  Tidier:
one wake, one kind of waiter, no coexistence.  It loses on evidence: the pipe's
re-check is correct today, and converting it changes a path nothing is currently
wrong with.  It also loses the argument RFC 0002 already made, that a waiter
whose condition is in the kernel does not need a name.  A later RFC can convert
it with the correctness argument in hand.

**Key on the descriptor number.**  Free, because the table already hands those
out.  Wrong: a descriptor number is per process, so two processes on the same
pipe would derive different keys and never wake each other, which is the same
defect RFC 0002 refused for addresses.

**Key on the object's address.**  Unique while it lives, and wrong at the
boundary: a freed object's address is the next allocation's address, and a
stale waiter would wake for a stranger.  A counter avoids it for the cost of one
field per object.

**One scheduler state per waitable object.**  `WaitingOnPipe`, `WaitingOnFd`,
`WaitingOnSocket`, and so on.  It multiplies the scheduler by the number of
things in the tree that can change state, and every one of them would need its
own wake.  `Waiting { key }` is one state for all of them, which is what the
next sixteen numbers need.

## Drawbacks

- `WaitKey` is a second key type beside `FutexKey`, and `State::Waiting` has to
  say which.  Two types for one field is the cost of two naming rules that
  genuinely differ: a futex is named by where its word is, an object by which
  object it is.
- `wake_blocked` and `wake_key` coexist, so a reader has two wakes to
  understand.  This document says which is which; it does not make them one.
- Every object that can be waited on grows a counter, and every descriptor that
  names one has to carry it.
- The epoll shape this RFC recommends needs a registration list, and this
  document does not build it.  Reading this RFC as "epoll is designed" would be
  reading it wrong.

## Compatibility and migration

Nothing in the ABI moves.  `WaitKey` is internal to `kernel`, `State` is
internal to `kernel`, and no syscall number changes meaning: the sixteen numbers
stay unserved until the commit that serves each one.

`Futex` keeps working exactly as it does: its key type, its wake and its boot
exercise are untouched.  The one visible change is `State::Waiting` gaining a
second key kind, which is a compile-time exhaustiveness break in the kernel and
nothing a program can see.

## How this is proven

- **A host test of the key**: two descriptors on one object produce one key, two
  objects produce two, and a key is never reissued after its object is freed.
  The last of those is the assertion the address alternative fails, so it is
  written first.
- **A host test of coexistence**: a task in `Blocked` beside a task `Waiting` on
  a key is still `Blocked` after `wake_key`, and a `Waiting` task is still
  `Waiting` after `wake_blocked`.  RFC 0002 already asserts this for the futex
  key; this asserts it for the object key, which is the one the descriptor paths
  will use.
- **A boot exercise**: a pipe whose write end is written by one process and
  whose read end is waited on by another through the new key, with the wake line
  required on all four machines.  The negative control is the same exercise with
  `wake_key` replaced by `wake_blocked`: it must still pass its own line, which
  is what says the two wakes agree where they overlap, and the exercise must
  assert a bound a broadcast cannot keep, which is a second waiter on an
  unrelated key still parked, for the change to be worth anything.

## The three questions this document had left open

These were listed as unresolved when the design was written and are answered
here, because each turned out to be settled by what the tree already does rather
than by a preference.

### Where the counter lives: in the object

**The object, and not the descriptor table.**  The evidence is in how `fork`
treats a descriptor: `kernel/src/syscall/table/mod.rs` clones the descriptor's
object (`Descriptor::Pipe { end, .. }` becomes `end.clone()`, a socket's `Arc`
is cloned with it), so two processes hold **one** pipe, one queue and one
socket.  A counter in the descriptor table would be per process, so two
processes on one pipe would derive two keys and never find each other, which is
exactly the defect this document refused for descriptor numbers.

`Pipe` already carries `readers` and `writers` as `AtomicUsize` for the same
reason: the object is shared, so its state has to live where the sharing is.  A
`WaitKey` counter beside them is the same shape as the two that are there.

The corollary is worth stating: an object that cannot be shared still gets its
counter from the object, because a rule that depended on which objects happen to
be shareable today is a rule that changes when one of them does.

### `readiness_at` stays the question; the wake stays beside the state change

**They are not merged, and the reason is who calls them.**  `readiness_at` has
one caller, `Poll`'s handler, and a poll that is not ready must **return**; a
waiter must **park**.  One function that did both would make the non-blocking
call participate in waking, which is a decision `Poll` does not make.

What does change is that both read one source of truth.  Today `readiness_at`
answers a pipe's readiness from `pipe.available()`, `pipe.has_readers()` and
`pipe.has_writers()`, and the blocking read path asks the same questions through
its own re-check.  Adding a third writer of those facts (the key) without
folding the readers together is how the three drift.

So the decision is a **named predicate** per object, one function that answers
"what is true of this object now", which `readiness_at` projects into poll bits
and a waiter projects into "should I still be parked".  This document names it
and does not build it: it is a refactor of three call sites, and it belongs in
the commit that first needs a key rather than in the document that proposes one.

### A freed object fires its key once, with the meaning "gone"

**The last reference dropping fires the key**, and that is not a new mechanism:
it is the event the object already reports.  `pipe::End`'s `Drop` calls
`close_reader` or `close_writer`, the counts fall, and `readiness_at` already
turns "no writers" into `POLL_HUP` for a reader.

So a waiter woken by a key whose object is gone is woken into a state it can
interpret: it asks the object what is true, sees the hang-up, and returns rather
than waiting again.  What the design must not do is let the waiter sleep through
the transition, and the counter does not prevent that on its own, which is why
the fire is part of the object's contract rather than of the scheduler's.

The remaining detail is the object's own: what a woken waiter should be told,
which is `Poll`'s vocabulary for a descriptor and each object's own for
anything that is not one.

## Unresolved questions

- **`epoll`'s registration list**, which the "Waiting on many" section says this
  document does not build: who owns it, when an interest is dropped, and what
  happens to an instance whose interest outlives the descriptor that named it.
- **`mq_notify`'s signal delivery**, which reuses the signal path rather than
  the key, and is not designed here.
- **Whether the named predicate above is enough for `epoll`**, which asks about
  many objects at once: one predicate per object answers per object, and the
  fan-in is the list's problem.
