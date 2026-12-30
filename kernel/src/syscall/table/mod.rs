//! kernel/src/syscall/table/mod.rs
//!
//! The registry: a number in, a handler out, and the one descriptor table
//! the handlers and the pipes both work through.
//!
//! Every number the ABI defines has a slot.  A number this kernel does not
//! serve answers [`Error::NotImplemented`] rather than being absent: an absent
//! slot would have to be a panic or a silent zero, and both report a lie.
//! "This kernel does not serve that number" is a fact the caller can act on.
//!
//! A supervisor call arrives from a trap with no context to be handed anything,
//! so the table it needs has to be reachable without one.  The static is
//! written once by the boot, before any call can arrive, and read by every call
//! after.

use alloc::collections::BTreeMap;
use alloc::sync::Arc;
use alloc::vec::Vec;

use crate::pipe;
use security::mac;

use abi::Error;
use abi::Result;
use abi::fs as fs_abi;
use fs::ExtentKind;
use fs::MountTable;
use fs::VNode;
use syscall::SyscallContext;
use syscall::SyscallDispatch;
use syscall::SyscallNumber;

/// The highest number the table has room for.
pub(crate) const MAX_SYSCALLS: usize = syscall::PUBLIC_SYSCALL_COUNT as usize;

/// The most descriptors one boot's table holds.
///
/// A fixed number rather than a growable vector: the table is indexed by a
/// number a caller supplies, and one that could grow with the caller's requests
/// is one a caller can grow without bound.
pub const MAX_DESCRIPTORS: usize = 64;

/// The longest path a handler accepts.
///
/// A path is compared against a table of names, and a length no filesystem
/// accepts is a length the comparison never needs.  The bound is checked rather
/// than trusted because the path's size is the one argument a caller chooses.
pub const PATH_MAX: usize = 4096;

/// The offset value that means "where the descriptor is now".
///
/// A value no real offset uses, rather than a second syscall: a caller that has
/// been reading asks for the next bytes, and one that wants a position names
/// it.  `pread` and `read` are one handler because the difference is one
/// argument.
pub const READ_OFFSET_CURRENT: usize = usize::MAX;

/// The arguments of one call, after the address-shaped ones have been borrowed.
///
/// The registry's handlers take this rather than a bare [`SyscallContext`], and
/// the borrow is how the module keeps [`SyscallContext`]'s "an argument is a
/// word" rule while never turning a word into a pointer itself.
pub struct Arguments<'a> {
    pub context: &'a mut SyscallContext,
    /// The path `open` was given, when this is an `open`.
    pub path: Option<&'a str>,
    /// The second path of a call that names two, `rename`'s destination.
    ///
    /// A separate slot rather than a pair packed into [`Self::path`], because
    /// a call with one path and a call with two differ in more than arity:
    /// the reserved arguments sit in different slots, and a handler that
    /// reached into a list for its second path would be one that could not
    /// say from its signature whether it had one.
    pub second_path: Option<&'a str>,
    /// The buffer `read` was given, when this is a `read`.
    pub buffer: Option<&'a mut [u8]>,
    /// A read-only primary buffer for calls that only read user memory.
    ///
    /// Keeps callers that validated pages read-only from constructing `&mut [u8]`
    /// over memory they may not mutate.
    pub read_buffer: Option<&'a [u8]>,
    /// A second buffer, for the one call that names two of them.
    ///
    /// `SetXattr` takes a name and a value, and both are in the caller's
    /// memory.  A separate slot rather than a pair packed into
    /// [`Self::buffer`], for the reason [`Self::second_path`] is separate from
    /// [`Self::path`]: the call that needs two is one call, and a handler that
    /// reached into a list for its second slice could not say from its
    /// signature whether it had one.
    pub second_buffer: Option<&'a [u8]>,
}

impl<'a> Arguments<'a> {
    /// The arguments of a call that names no address.
    pub fn plain(context: &'a mut SyscallContext) -> Self {
        Self {
            context,
            path: None,
            second_path: None,
            buffer: None,
            read_buffer: None,
            second_buffer: None,
        }
    }

    /// The primary buffer for handlers that only read from it.
    pub fn read_slice(&self) -> Option<&[u8]> {
        self.read_buffer.or(self.buffer.as_deref())
    }
}

/// A handler that also needs the table it was reached through.
pub type KernelHandler = fn(&mut SyscallTable, &mut Arguments<'_>) -> Result<Dispatch>;

/// What a handler answered.
pub type Dispatch = SyscallDispatch;

/// What a slot in the registry does.
#[derive(Clone, Copy)]
pub enum Handler {
    /// A function that serves this number.
    Served(KernelHandler),
    /// A number the ABI defines and this build does not serve.
    Unimplemented,
}

/// What a descriptor number names.
///
/// One slot pool for the machine, and one numbering per process: a pipe end
/// and an open file are both "a thing a descriptor holds".  Two numberings
/// in one process would make a file's number 0 and a pipe's number 0 the same
/// word meaning two things, which is exactly the ambiguity a caller cannot
/// be asked to resolve.  A descriptor is a descriptor, and this is the one
/// pool that holds them.
pub(crate) enum Descriptor {
    /// An open node and the rights it was opened with.
    File {
        node: Arc<dyn VNode>,
        readable: bool,
        /// Whether the open asked to write.
        ///
        /// Recorded per descriptor, like `readable`: the right is the open's,
        /// not the node's, a node the filesystem would accept bytes for is
        /// still not writable *through a descriptor* that opened it for
        /// reading, which is the reading least privilege needs.
        writable: bool,
        /// The offset the next `read` starts at.
        ///
        /// Per descriptor rather than per node: two descriptors on one file are
        /// two positions, which is what a program that seeks one of them
        /// expects.
        offset: u64,
        /// The path the open resolved to, normalized.
        ///
        /// The `*At` calls' anchor: a relative path resolves against the
        /// directory the descriptor was opened from, and that directory is
        /// where the open happened, not a name the node carries, a node
        /// knows its own last component and nothing of the namespace above
        /// it, which is the namespace a relative path is relative *to*.
        path: alloc::string::String,
        /// The process that opened it, so its exit can release it.
        owner: u32,
    },
    /// One end of a pipe.  Dropping it closes that end, which is what turns a
    /// reader's "no bytes yet" into end-of-file when the last writer goes.
    Pipe {
        end: pipe::End,
        /// The process that holds it, so its exit can close it.
        owner: u32,
    },
    /// A bound datagram socket.  The socket lives behind an `Arc`, so a fork's
    /// copy shares the one bound port and queue the way two descriptors on
    /// one file share the node, and the port stops being routable when the
    /// last descriptor goes, which is what the port table's `Weak` reads.
    UdpSocket {
        socket: Arc<crate::net::UdpSocket>,
        /// The process that holds it, so its exit can close it.
        owner: u32,
    },
    /// A listening port, the thing an accept is called on.  The id is the
    /// kernel's own table's, which is why a fork's copy accepts from the
    /// same listener: the id is not the holder's, it is the port's.
    TcpListener {
        listener: usize,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// One end of a stream, readable and writable through the same `Read`
    /// and `Write` a file and a pipe are.  The id names the connection in
    /// the kernel's table; a stream whose close finished answers a read
    /// with end of file, which is what makes a reader's loop end.
    TcpStream {
        stream: usize,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// One end of a local-domain connection: the two pipe halves a program
    /// reads and writes through.
    ///
    /// Two halves and not one pipe, because a connection is two directions.
    /// The halves are the pipes' own counted handles, so the descriptor's drop
    /// is what closes the end, and a peer's read sees end-of-file when the
    /// last descriptor naming the other side goes, which is a contract this
    /// variant inherits rather than restates.
    Local {
        halves: crate::local::Halves,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// An event counter.
    ///
    /// Behind an `Arc` for the reason a socket is: `fork` clones the
    /// descriptor's object, so two processes must share one counter and one
    /// key, or a write in one would be invisible to a wait in the other.
    Event {
        event: Arc<crate::eventfd::EventFd>,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// A one-shot timer.
    ///
    /// Behind an `Arc` for the reason an event is: `fork` clones the
    /// descriptor's object, so two processes must share one deadline and one
    /// key, or a re-arm in one would be invisible to a wait in the other.
    Timer {
        timer: Arc<crate::timer::Timer>,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// A signalfd: a descriptor that reads a process's signals.
    ///
    /// The mask is the reader's selection and the state is the task's own
    /// ring, so there is no object to share behind an `Arc`: a fork copies
    /// the mask, and the child's reads take the child's own signals, which
    /// is what "this process's signals" means.
    Signal {
        /// The signals this descriptor takes, one bit per signal.
        mask: u32,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// An epoll instance: an interest list and a key its waits park on.
    ///
    /// Behind an `Arc` for the reason an event is: `fork` clones the
    /// descriptor, so two processes must share one list and one key, or an
    /// interest added in one would be invisible to a wait in the other.
    Epoll {
        epoll: Arc<crate::epoll::Epoll>,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// A message queue's end.
    ///
    /// Behind an `Arc` for the reason an event is: `fork` clones the
    /// descriptor, so two processes must share one queue and one key, or a
    /// send in one would be invisible to a wait in the other.  The queue
    /// outlives any one descriptor: its name is the table's, and the mark
    /// an `MqUnlink` leaves is taken by the last close.
    Mq {
        queue: Arc<crate::mq::Queue>,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// A DCCP port a connection is to be made from.
    ///
    /// The bound end of a connection, which is what `DccpBind` answers: a
    /// connection has two ports, and the call that names only the peer's would
    /// leave this machine with nothing to answer on.
    DccpBound {
        port: u16,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// A DCCP listening port, the thing an accept is called on.
    DccpListener {
        port: u16,
        /// The listener's id in the kernel's own table.
        listener: usize,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// One end of a DCCP connection: the id names it in the kernel's table.
    DccpConnection {
        connection: usize,
        /// The process that holds it, so its exit can close it.
        owner: u32,
    },
    /// A raw socket: one IP protocol number's packets, queued for its reader.
    ///
    /// Shares the `Arc` with the table in `crate::net`, so a fork's copy reads
    /// the same queue the way two descriptors on one datagram socket share a
    /// port.  The socket stops being routable when the last descriptor goes,
    /// which is what the table's `Weak` reads.
    Raw {
        socket: Arc<crate::net::RawSocket>,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
    /// A bound name, the thing an accept is called on.
    ///
    /// A listener holds no pipe: the connection's pipes are made by the
    /// connect that arrives, and a listener's own two ends would be handles on
    /// a pipe nothing carries bytes through.  The name is held because its
    /// owner's exit is what releases it, and a name whose listener died
    /// without that release could not be bound again until the boot ended.
    LocalListener {
        name: alloc::string::String,
        /// The process that holds it, so its exit can release the name.
        owner: u32,
    },
    /// A handle to a service the boot installed, named by the table.
    ///
    /// The `Shared` is the same `Arc` the table's lookup answered, so the
    /// handle does not need the table after the open: the table is frozen at
    /// boot and cannot lose an entry, and re-owning is one `Arc::clone` the
    /// way a pipe's end re-owns.  The name is the table's own `&'static str`,
    /// carried for the log a submit or a close prints.
    ///
    /// The submit is the route through [`async_io::Service`], and the kernel
    /// checks the holder and nothing else about what the service is asked.
    Service {
        service: crate::service::table::Shared,
        /// The name the open resolved, as the caller spelled it: the log a
        /// submit prints is the holder's own spelling and not the table's.
        name: alloc::string::String,
        /// The process that holds it, so its exit can release it.
        owner: u32,
    },
}

/// A descriptor copied into another process, with that process as its owner.
///
/// `fork`'s inheritance, written by hand rather than derived because the two
/// variants copy in two different ways, and one of them is not a plain copy.
/// A file descriptor is a node and an offset, both of which copy freely.  A
/// pipe **end** raises the pipe's count as it copies, which is what makes the
/// count mean "live handles" rather than "the two the pipe was made with": a
/// parent and a child holding the same write end are two handles, and
/// end-of-file arrives only after both have gone.
///
/// The clone is of the **handle**, not of the descriptor number: the child gets
/// its own slot, and closing one process's end leaves the other's alone.
impl Descriptor {
    /// What an epoll interest on this descriptor registers for: its wake key
    /// and, for pipes, which end of the pipe it watches.
    fn interest_target(
        &self,
    ) -> Result<(
        Option<crate::scheduler::task::WaitKey>,
        Option<crate::pipe::Kind>,
    )> {
        match self {
            Descriptor::File { .. } => Ok((None, None)),
            Descriptor::Pipe { end, .. } => Ok((Some(end.pipe().key()), Some(end.kind()))),
            Descriptor::Event { event, .. } => Ok((Some(event.key()), None)),
            Descriptor::Timer { timer, .. } => Ok((Some(timer.key()), None)),
            Descriptor::Mq { queue, .. } => Ok((Some(queue.key()), None)),
            _ => Err(Error::InvalidArgument),
        }
    }

    fn for_owner(&self, owner: u32) -> Descriptor {
        match self {
            Descriptor::File {
                node,
                readable,
                writable,
                offset,
                path,
                ..
            } => Descriptor::File {
                node: Arc::clone(node),
                readable: *readable,
                writable: *writable,
                // The offset is copied, not shared.  A shared file position
                // would move both processes' next read, which is what one open
                // file description means; this tree reads through explicit
                // offsets and no boot program shares a file across a fork, so
                // nothing observes the difference yet.
                offset: *offset,
                // The anchor moves with the handle: the child resolving a
                // relative path against the descriptor it inherited anchors
                // where the parent's open did.
                path: path.clone(),
                owner,
            },
            Descriptor::Pipe { end, .. } => Descriptor::Pipe {
                end: end.clone(),
                owner,
            },
            // The same `Arc`, not a copy of the counter: two processes on one
            // event share it and its key, which is what makes a write in one
            // visible to a wait in the other.
            Descriptor::Event { event, .. } => Descriptor::Event {
                event: Arc::clone(event),
                owner,
            },
            // The same `Arc`, not a copy of the deadline: two processes on one
            // timer share it and its key, which is what makes a re-arm in one
            // visible to a wait in the other.
            Descriptor::Timer { timer, .. } => Descriptor::Timer {
                timer: Arc::clone(timer),
                owner,
            },
            // The mask is copied, not shared: the ring it reads is the
            // holder's own, so a fork's copy reads the child's signals.
            Descriptor::Signal { mask, .. } => Descriptor::Signal { mask: *mask, owner },
            // The same `Arc`, not a copy of the list: two processes on one
            // instance share it and its key, which is what makes an interest
            // added in one visible to a wait in the other.
            Descriptor::Epoll { epoll, .. } => Descriptor::Epoll {
                epoll: Arc::clone(epoll),
                owner,
            },
            // The same `Arc`, not a copy of the messages: two processes on
            // one queue share it and its key, which is what makes a send in
            // one visible to a wait in the other.
            Descriptor::Mq { queue, .. } => Descriptor::Mq {
                queue: Arc::clone(queue),
                owner,
            },
            Descriptor::UdpSocket { socket, .. } => Descriptor::UdpSocket {
                socket: Arc::clone(socket),
                owner,
            },
            // A listener's and a stream's ids are the table's, not the
            // holder's: a copy names the same port or the same stream, which
            // is what makes two processes' halves of one exchange meet.
            Descriptor::TcpListener { listener, .. } => Descriptor::TcpListener {
                listener: *listener,
                owner,
            },
            Descriptor::TcpStream { stream, .. } => Descriptor::TcpStream {
                stream: *stream,
                owner,
            },
            // A local end copies as two **halves**, and each half's clone is a
            // new handle on its pipe, which is what makes a forked child's
            // copy keep the connection open until both processes are done.
            Descriptor::Local { halves, .. } => Descriptor::Local {
                halves: halves.clone(),
                owner,
            },
            Descriptor::Raw { socket, .. } => Descriptor::Raw {
                socket: Arc::clone(socket),
                owner,
            },
            // A DCCP handle is a number the kernel's table owns, so the copy is
            // the number: two descriptors naming one connection is what a fork
            // means, and the connection answers both.
            Descriptor::DccpBound { port, .. } => Descriptor::DccpBound { port: *port, owner },
            Descriptor::DccpListener { port, listener, .. } => Descriptor::DccpListener {
                port: *port,
                listener: *listener,
                owner,
            },
            Descriptor::DccpConnection { connection, .. } => Descriptor::DccpConnection {
                connection: *connection,
                owner,
            },
            Descriptor::LocalListener { name, .. } => Descriptor::LocalListener {
                name: name.clone(),
                owner,
            },
            // The same `Arc`, not a copy of the service: the table is frozen
            // and its entry is the one thing the handle names, so two
            // processes on one handle submit to the one service.
            Descriptor::Service { service, name, .. } => Descriptor::Service {
                service: Arc::clone(service),
                name: name.clone(),
                owner,
            },
        }
    }
}

/// The registry, and the descriptor table the handlers use.
pub struct SyscallTable {
    slots: [Handler; MAX_SYSCALLS],
    descriptors: [Option<Descriptor>; MAX_DESCRIPTORS],
    /// Each process's number-to-slot table, keyed by pid.
    ///
    /// A number is a process's, so the same word can name different slots in
    /// two processes.  The boot process (pid 0) has none: the kernel names its
    /// own slots directly, and a caller without a pid keeps that privilege.
    /// An entry is dropped when its process holds nothing, so an idle process
    /// costs nothing here.
    numbers: BTreeMap<u32, [Option<usize>; MAX_DESCRIPTORS]>,
    /// The per-descriptor flags, one byte beside each slot.
    ///
    /// A parallel array rather than a field on [`Descriptor`] because the flag
    /// is the **descriptor's** and not the handle's: a duplicate starts with
    /// the same handle and, in this build, the same flags, which is what a
    /// caller that duplicated a descriptor to hand it on expects.  Putting the
    /// byte in the enum would have meant touching eleven variants and every
    /// one of their eighty construction sites for a value none of them uses.
    ///
    /// A slot whose descriptor is `None` has nothing to read here, which is
    /// why the two are cleared together rather than separately.
    descriptor_flags: [u8; MAX_DESCRIPTORS],
    /// The rights each descriptor carries, one word beside each slot.
    ///
    /// A parallel array for the reason `descriptor_flags` gives, and the
    /// Same reason: a field on [`Descriptor`] would be repeated in
    /// nineteen variants and would say nothing about the one it sits on.  What
    /// the mask means per variant is [`default_rights`]'s to state, and it is
    /// narrowed only by a transfer -- a `Dup` and a fork copy it.
    descriptor_rights: [u32; MAX_DESCRIPTORS],
    close_effects: descriptors::CloseEffects,
    namespace: Option<Arc<MountTable>>,
}

impl Default for SyscallTable {
    fn default() -> Self {
        Self::new()
    }
}

/// The registry, once the boot has installed one.
///
/// The table was a local in `kernel_main`: the boot built it, served three
/// calls through it, and dropped it.  That is enough to prove the handlers work
/// and not enough to be a kernel, a table that exists only inside one function
/// is a table nothing else can ever reach, and "the syscall interface" would be
/// a claim about a variable.
///
/// A `SyncUnsafeCell` for the same reason the machine's trap sink uses one:
/// there is one table per boot, it is written once, and every later reader is a
/// call that arrived without a context to be handed one.
/// The syscall table, and the one lock whose order is stated.
///
/// **The registry's lock may be taken while the scheduler's is held, and this
/// lock may take the scheduler's -- but never the other way round.**  A
/// handler holding this lock that asks the scheduler who owns a descriptor,
/// what the current directory is or whether a signal is pending is the
/// allowed direction and stays; the forbidden one, this lock taken from
/// inside `with_scheduler`, is gone.  See the note on
/// `scheduler::with_scheduler` for the three calls that used to do it and how
/// they read now.
static REGISTRY: sync::Mutex<Option<SyscallTable>> = sync::Mutex::new(None);

/// Install the registry the boot built.
///
/// Called once.  A second call replaces the table, which is harmless and is not
/// reported: the table is rebuilt from the same boot code, so a second install
/// is a second boot in one address space, which this kernel does not have.
///
/// # Safety
///
/// Called once, after the namespace is set and the handlers are registered.
/// Nothing may serve a call concurrently with this write.
pub unsafe fn install(table: SyscallTable) {
    // SAFETY: the caller promises this is the only write and that no call is in
    // flight.  The write is a whole-table store under the lock, so a reader
    // either sees the old table or the new one and never a half-built one.
    *REGISTRY.lock() = Some(table);
}

/// Serve one call through the installed registry.
///
/// `None` when the boot has not installed one, which is the state before the
/// filesystem is mounted.
///
/// This is the path a trap will use when there is a process to take one from.
/// It exists now so the registry is reachable from outside the function that
/// built it, the thing that was missing, and so the boot can serve a call
/// through the same entry point a later trap will.
pub fn serve(arguments: &mut Arguments<'_>) -> Option<Result<Dispatch>> {
    // The borrow is exclusive for the length of the call, which is what the
    // table's methods require, and the lock is what makes it exclusive across
    // CPUs rather than across one CPU's calls.
    let report_close = arguments.context.number == SyscallNumber::Close as usize;
    let (result, effects) = {
        let mut guard = REGISTRY.lock();
        let table = guard.as_mut()?;
        let result = table.dispatch(arguments);
        let effects = table.take_close_effects();
        (result, effects)
    };
    if !effects.is_empty() {
        effects.notify(report_close);
    }
    Some(result)
}

/// Register one end of a stream with the installed registry, answering its
/// descriptor.
///
/// The accept path's way in: the stream the listener handed out becomes a
/// descriptor of the process that accepted it.  `None` when no registry is
/// installed, which is the state before the boot has mounted its namespace.
pub fn attach_local(halves: crate::local::Halves, owner: u32) -> Option<usize> {
    REGISTRY.lock().as_mut()?.insert_local(halves, owner).ok()
}

/// Register one end of a stream and answer its descriptor.
pub fn attach_tcp_stream(stream: usize, owner: u32) -> Option<usize> {
    REGISTRY
        .lock()
        .as_mut()?
        .insert_tcp_stream(stream, owner)
        .ok()
}

/// Register one end of a pipe with the installed registry, answering its
/// descriptor.
///
/// The pipe facade's way in.  `None` when no registry is installed, which is
/// the state before the boot has mounted its namespace.
pub fn attach_pipe(end: pipe::End, owner: u32) -> Option<usize> {
    REGISTRY.lock().as_mut()?.insert_pipe(end, owner).ok()
}

/// The event counter a descriptor names, if it names one.
///
/// A clone of the `Arc`, for the reason [`attach_pipe`] clones a pipe's: the
/// caller holds it across a wait, and the table's lock must not be.
pub fn event_at(descriptor: usize, caller: Option<u32>) -> Option<Arc<crate::eventfd::EventFd>> {
    let table = REGISTRY.lock();
    let table = table.as_ref()?;
    let descriptor = table.slot_of(descriptor, caller).ok()?;
    let slot = table.descriptors.get(descriptor)?.as_ref()?;
    match slot {
        Descriptor::Event { event, .. } => Some(Arc::clone(event)),
        _ => None,
    }
}

/// Register an event counter with the installed registry, answering its
/// descriptor.
///
/// The same facade as [`attach_pipe`], and `None` for the same reason.
pub fn attach_event(event: Arc<crate::eventfd::EventFd>, owner: u32) -> Option<usize> {
    REGISTRY
        .lock()
        .as_mut()?
        .insert(Descriptor::Event { event, owner })
        .ok()
}

/// The service a descriptor names, if it names one.
///
/// A clone of the `Shared`, for the reason [`event_at`] clones an event's: the
/// caller holds it across a submit, and the table's lock must not be.  The
/// owner check is the same one every descriptor call keeps, so a stale
/// descriptor number is not a handle to somebody else's service.
pub fn service_at(
    descriptor: usize,
    caller: Option<u32>,
) -> Option<(crate::service::table::Shared, alloc::string::String)> {
    let table = REGISTRY.lock();
    let table = table.as_ref()?;
    let descriptor = table.slot_of(descriptor, caller).ok()?;
    let slot = table.descriptors.get(descriptor)?.as_ref()?;
    match slot {
        Descriptor::Service { service, name, .. } => {
            if let Some(holder) = caller {
                let owned = match slot {
                    Descriptor::Service { owner, .. } => *owner == holder,
                    _ => false,
                };
                if !owned {
                    return None;
                }
            }
            Some((Arc::clone(service), name.clone()))
        }
        _ => None,
    }
}

/// Look up a service descriptor and verify `required_rights` atomically under
/// `REGISTRY.lock()` so a concurrent thread cannot swap the slot between check
/// and lookup.
#[cfg(target_os = "none")]
pub(crate) fn service_at_with_rights(
    descriptor: usize,
    caller: Option<u32>,
    required_rights: u32,
) -> Result<(crate::service::table::Shared, alloc::string::String)> {
    let table = REGISTRY.lock();
    let table = table.as_ref().ok_or(Error::InternalError)?;
    let slot_index = table.slot_of(descriptor, caller)?;
    let slot = table
        .descriptors
        .get(slot_index)
        .and_then(|cell| cell.as_ref())
        .ok_or(Error::InvalidArgument)?;
    let held = table.descriptor_rights[slot_index];
    if !allows(held, required_rights) {
        return Err(Error::PermissionDenied);
    }
    match slot {
        Descriptor::Service {
            service,
            name,
            owner,
        } => {
            if caller.is_some_and(|holder| *owner != holder) {
                return Err(Error::InvalidArgument);
            }
            Ok((Arc::clone(service), name.clone()))
        }
        _ => Err(Error::InvalidArgument),
    }
}

/// Atomically verify `granted` is a subset of the donor's rights and remove
/// the descriptor from the registry under one `REGISTRY.lock()`.
#[cfg(target_os = "none")]
pub(crate) fn take_handle_for_grant(
    descriptor: usize,
    caller: Option<u32>,
    granted: u32,
) -> Result<(Descriptor, u32)> {
    REGISTRY
        .lock()
        .as_mut()
        .ok_or(Error::InternalError)?
        .take_owned_for_grant(descriptor, caller, granted)
}

/// Install a descriptor with `owner` as its holder and `rights` as its mask.
///
/// `ReceiveHandle`'s install, and the difference from [`insert_unowned`] is
/// the whole point of handle rights: the recipient never opened the object, so the mask
/// the donor granted is what the handle carries rather than what the variant
/// would default to.
#[cfg(target_os = "none")]
pub(crate) fn insert_unowned_with_rights(
    descriptor: Descriptor,
    owner: u32,
    rights: u32,
) -> Option<usize> {
    let descriptor = descriptor.for_owner(owner);
    let mut fallback_effects = descriptors::CloseEffects::default();
    fallback_effects.record(&descriptor);
    let inserted = {
        let mut guard = REGISTRY.lock();
        guard
            .as_mut()
            .and_then(|table| table.insert_with_rights(descriptor, rights).ok())
    };
    if inserted.is_none() && !fallback_effects.is_empty() {
        fallback_effects.notify(false);
    }
    inserted
}

/// Register a handle to a boot-installed service, answering its descriptor.
///
/// The same facade as [`attach_event`], and `None` for the same reason.
pub fn attach_service(
    service: crate::service::table::Shared,
    name: alloc::string::String,
    owner: u32,
) -> Option<usize> {
    REGISTRY
        .lock()
        .as_mut()?
        .insert(Descriptor::Service {
            service,
            name,
            owner,
        })
        .ok()
}

/// The timer a descriptor names, if it names one.
///
/// A clone of the `Arc`, for the reason [`event_at`] clones an event's: the
/// caller holds it across a wait, and the table's lock must not be.
pub fn timer_at(descriptor: usize, caller: Option<u32>) -> Option<Arc<crate::timer::Timer>> {
    let table = REGISTRY.lock();
    let table = table.as_ref()?;
    let descriptor = table.slot_of(descriptor, caller).ok()?;
    let slot = table.descriptors.get(descriptor)?.as_ref()?;
    match slot {
        Descriptor::Timer { timer, .. } => Some(Arc::clone(timer)),
        _ => None,
    }
}

/// The timer referenced by an epoll interest, falling back to object key
/// matching when the original adder closed its descriptor after a fork.
pub fn timer_for_interest(
    descriptor: usize,
    object: Option<crate::scheduler::task::WaitKey>,
    interest_caller: Option<u32>,
    waiter: Option<u32>,
) -> Option<Arc<crate::timer::Timer>> {
    let table = REGISTRY.lock();
    let table = table.as_ref()?;
    table.timer_for_interest(descriptor, object, interest_caller, waiter)
}

/// Register a timer with the installed registry, answering its descriptor.
///
/// The same facade as [`attach_event`], and `None` for the same reason.
pub fn attach_timer(timer: Arc<crate::timer::Timer>, owner: u32) -> Option<usize> {
    REGISTRY
        .lock()
        .as_mut()?
        .insert(Descriptor::Timer { timer, owner })
        .ok()
}

/// The message queue a descriptor names, if it names one.
///
/// A clone of the `Arc`, for the reason [`epoll_at`] clones an instance's:
/// the caller holds it across a wait, and the table's lock must not be.
pub fn mq_at(descriptor: usize, caller: Option<u32>) -> Option<Arc<crate::mq::Queue>> {
    let table = REGISTRY.lock();
    let table = table.as_ref()?;
    let descriptor = table.slot_of(descriptor, caller).ok()?;
    let slot = table.descriptors.get(descriptor)?.as_ref()?;
    match slot {
        Descriptor::Mq { queue, .. } => Some(Arc::clone(queue)),
        _ => None,
    }
}

/// Look a path up through the namespace, answering whether anything names it.
///
/// The question `SetCurrentDir` asks before it moves a program somewhere: a
/// directory that resolves is one every later relative path can use.
pub fn lookup_path(path: &str) -> Option<()> {
    let registry = REGISTRY.lock();
    let namespace = registry.as_ref()?.namespace()?;
    namespace.lookup(path).ok().map(|_| ())
}

/// Read directory metadata for policy checks by resolving `path` through the
/// mount table and calling `FileSystem::stat`, falling back to `lookup` only
/// when `stat` answers `NotFound` on a mount root.
///
/// Resolving through the mount table ensures a mount root (`"/"` on the
/// mounted filesystem) is checked via `stat("/")` rather than being skipped
/// when `lookup` does not expose a root vnode.  Returns `Ok(None)` only when
/// no mount owns `path` or the target genuinely has no metadata (for example
/// a missing intermediate directory or a synthetic filesystem without a root
/// node).
pub(crate) fn stat_directory_for_policy(
    namespace: &MountTable,
    path: &str,
) -> Result<Option<fs::Metadata>> {
    let (filesystem, relative) = match namespace.resolve(path) {
        Ok(pair) => pair,
        Err(Error::NotFound) => return Ok(None),
        Err(error) => return Err(error),
    };
    match filesystem.stat(&relative) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(Error::NotFound) if relative == "/" => match filesystem.lookup("/") {
            Ok(node) => Ok(Some(node.metadata()?)),
            Err(Error::NotFound) => Ok(None),
            Err(error) => Err(error),
        },
        Err(Error::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Refuse traversal when any strict ancestor directory denies search (`x`).
///
/// Checks mount roots via [`stat_directory_for_policy`] so a mounted
/// filesystem's root directory cannot bypass ancestor search enforcement.
pub(crate) fn check_ancestor_search(
    namespace: &MountTable,
    path: &str,
    token: security::token::SecurityToken,
) -> Result<()> {
    if path == "/" || !path.starts_with('/') {
        return Ok(());
    }
    let check = |prefix: &str| -> Result<()> {
        let Some(metadata) = stat_directory_for_policy(namespace, prefix)? else {
            return Ok(());
        };
        if metadata.kind != fs::NodeKind::Directory {
            return Err(Error::InvalidArgument);
        }
        if !metadata
            .security
            .grants_access(fs_abi::ACCESS_EXECUTE_BIT, token)
        {
            return Err(Error::PermissionDenied);
        }
        Ok(())
    };
    check("/")?;
    for (index, _) in path.match_indices('/').skip(1) {
        if index > 1 {
            check(&path[..index])?;
        }
    }
    Ok(())
}

/// Whether `path` resolves to a directory node the caller may enter.
#[cfg(target_os = "none")]
pub fn lookup_directory_checked(path: &str, token: security::token::SecurityToken) -> Result<()> {
    let registry = REGISTRY.lock();
    let namespace = registry
        .as_ref()
        .and_then(|table| table.namespace())
        .ok_or(Error::NotFound)?;
    check_ancestor_search(namespace, path, token)?;
    let (filesystem, relative) = namespace.resolve(path)?;
    let metadata = filesystem.stat(&relative)?;
    if metadata.kind != fs::NodeKind::Directory {
        return Err(Error::InvalidArgument);
    }
    if !metadata
        .security
        .grants_access(fs_abi::ACCESS_EXECUTE_BIT, token)
    {
        return Err(Error::PermissionDenied);
    }
    Ok(())
}

/// Every mount in the namespace, as the listing answers them.
///
/// `None` when no registry is installed, which is the state before the boot
/// mounts its namespace.  A copy rather than a borrow, because the caller
/// writes the records into a program's buffer and the table's lock must not be
/// held across that.
/// The mount table the registry holds, cloned so a caller outside the
/// registry's lock can resolve against it.
///
/// `mount_listing` is the same call one level up -- it answers each mount as a
/// record -- and this answers the table itself, for a caller that needs to
/// *resolve* a path rather than print one.  The boot's `/service` read is that
/// caller: it asks the filesystem behind the mount, which needs the table and
/// not a list of its entries.
pub fn mounted_table() -> Option<alloc::sync::Arc<fs::MountTable>> {
    REGISTRY
        .lock()
        .as_ref()
        .and_then(|table| table.namespace().cloned())
}

pub fn mount_listing() -> Option<alloc::vec::Vec<fs::MountInfo>> {
    REGISTRY
        .lock()
        .as_ref()
        .and_then(|table| table.namespace().map(|namespace| namespace.mounts()))
}

/// Mount a fresh `tmpfs` at `target`, answering whether one was replaced.
///
/// The only type this build makes from a call, for the reason the mount
/// family's comment gives: it needs no device.  The namespace's own lock is
/// inside the table, so this takes `&self` and no reader has to give its
/// reference up.
#[cfg(target_os = "none")]
pub fn mount_tmpfs(target: &str) -> Option<bool> {
    let registry = REGISTRY.lock();
    let table = registry.as_ref()?;
    let scratch = fs::TmpFsVolume::new("syscall-tmpfs", 1 << 20);
    table
        .namespace()?
        .mount(target, "tmpfs", "memory", Arc::new(scratch))
        .ok()
}

/// A host has no namespace to mount in.
#[cfg(not(target_os = "none"))]
pub fn mount_tmpfs(_target: &str) -> Option<bool> {
    None
}

/// Take the mount at `target` out of the namespace.
pub fn unmount(target: &str) -> Result<()> {
    let registry = REGISTRY.lock();
    registry
        .as_ref()
        .ok_or(abi::Error::NotFound)?
        .namespace()
        .ok_or(abi::Error::NotFound)?
        .unmount(target)
}

/// Resolve a path for a caller that has no descriptor to anchor it, and hand
/// back the filesystem and the path inside it.
///
/// The namespace's own answer, taken from a table the trap path holds no
/// borrow of: a caller that already has the registry's lock cannot ask this,
/// which is why it takes the path and answers an owned pair.  `None` is no
/// namespace or a path the namespace refuses.
pub fn resolve_for_update(
    path: &str,
    caller: Option<u32>,
) -> Option<(Arc<dyn fs::FileSystem>, alloc::string::String)> {
    let _ = caller;
    let registry = REGISTRY.lock();
    let table = registry.as_ref()?;
    let namespace = table.namespace()?;
    let resolved = fs::path::normalize_path(path, "/").ok()?;
    let (filesystem, relative) = namespace.resolve(&resolved).ok()?;
    Some((filesystem, relative))
}

/// Register a message queue with the installed registry, answering its
/// descriptor.
///
/// The same facade as [`attach_event`], and `None` for the same reason.
pub fn attach_mq(queue: Arc<crate::mq::Queue>, owner: u32) -> Option<usize> {
    REGISTRY
        .lock()
        .as_mut()?
        .insert(Descriptor::Mq { queue, owner })
        .ok()
}

/// The mask a signalfd descriptor reads with, if the descriptor names one.
///
/// The caller's own selection, carried out of the table so the read branch
/// can hand it to the scheduler with the table's lock not held.
pub fn signalfd_mask_at(descriptor: usize, caller: Option<u32>) -> Option<u32> {
    let table = REGISTRY.lock();
    let table = table.as_ref()?;
    let descriptor = table.slot_of(descriptor, caller).ok()?;
    let slot = table.descriptors.get(descriptor)?.as_ref()?;
    match slot {
        Descriptor::Signal { mask, .. } => Some(*mask),
        _ => None,
    }
}

/// Register a signalfd with the installed registry, answering its descriptor.
///
/// The same facade as [`attach_timer`], and `None` for the same reason.
pub fn attach_signalfd(mask: u32, owner: u32) -> Option<usize> {
    REGISTRY
        .lock()
        .as_mut()?
        .insert(Descriptor::Signal { mask, owner })
        .ok()
}

/// The epoll instance a descriptor names, if it names one.
///
/// A clone of the `Arc`, for the reason [`timer_at`] clones a timer's: the
/// caller holds it across a wait, and the table's lock must not be.
pub fn epoll_at(descriptor: usize, caller: Option<u32>) -> Option<Arc<crate::epoll::Epoll>> {
    let table = REGISTRY.lock();
    let table = table.as_ref()?;
    let descriptor = table.slot_of(descriptor, caller).ok()?;
    let slot = table.descriptors.get(descriptor)?.as_ref()?;
    match slot {
        Descriptor::Epoll { epoll, .. } => Some(Arc::clone(epoll)),
        _ => None,
    }
}

/// Register an epoll instance with the installed registry, answering its
/// descriptor.
///
/// The same facade as [`attach_event`], and `None` for the same reason.
pub fn attach_epoll(epoll: Arc<crate::epoll::Epoll>, owner: u32) -> Option<usize> {
    REGISTRY
        .lock()
        .as_mut()?
        .insert(Descriptor::Epoll { epoll, owner })
        .ok()
}

/// What an interest entry on `descriptor` may register for: its wake key and,
/// for pipes, which end of the pipe it watches.
pub fn interest_target_at(
    descriptor: usize,
    caller: Option<u32>,
) -> Result<(
    Option<crate::scheduler::task::WaitKey>,
    Option<crate::pipe::Kind>,
)> {
    let table = REGISTRY.lock();
    let table = table.as_ref().ok_or(abi::Error::NotFound)?;
    let descriptor = table.slot_of(descriptor, caller)?;
    let slot = table
        .descriptors
        .get(descriptor)
        .and_then(|slot| slot.as_ref())
        .ok_or(abi::Error::InvalidArgument)?;
    slot.interest_target()
}

/// How ready the object behind an epoll interest is.
///
/// Checks `(descriptor, interest_caller)` first and falls back to matching any
/// live descriptor referencing the same `(object, pipe_end)` when the original
/// adder closed its descriptor or exited after a fork.
///
/// Asked with no lock held.  The registry's is taken here and a readiness
/// question may take the scheduler's inside it, which is the one order this
/// kernel keeps the two in.
pub fn readiness_of_interest(
    descriptor: usize,
    object: Option<crate::scheduler::task::WaitKey>,
    pipe_end: Option<crate::pipe::Kind>,
    interest_caller: Option<u32>,
    waiter: Option<u32>,
) -> Option<u16> {
    REGISTRY.lock().as_ref().and_then(|table| {
        table.readiness_of_interest(descriptor, object, pipe_end, interest_caller, waiter)
    })
}

/// Close a descriptor for the process that holds it.
///
/// `TimerDelete`'s way out: a POSIX timer ends by its holder's word, and the
/// close is the table's own accounting for that.  Refused on the same terms
/// the table's `close_for` states: a descriptor another process opened is not
/// this caller's to close.
/// Close a descriptor for the process that holds it, running its close side
/// effects outside the registry lock.
pub fn close_descriptor_for(descriptor: usize, caller: Option<u32>) -> Result<()> {
    let (result, effects) = {
        let mut guard = REGISTRY.lock();
        let table = guard.as_mut().ok_or(abi::Error::NotFound)?;
        let result = table.close_for(descriptor, caller);
        let effects = table.take_close_effects();
        (result, effects)
    };
    if !effects.is_empty() {
        effects.notify(false);
    }
    result
}

/// Close a descriptor only if it names an `Mq` handle, running close effects
/// outside the registry lock.
#[cfg(target_os = "none")]
pub fn close_mq_for(descriptor: usize, caller: Option<u32>) -> Result<()> {
    let (result, effects) = {
        let mut guard = REGISTRY.lock();
        let table = guard.as_mut().ok_or(abi::Error::NotFound)?;
        let slot = table.slot_of(descriptor, caller)?;
        if !matches!(table.descriptors[slot], Some(Descriptor::Mq { .. })) {
            return Err(abi::Error::InvalidArgument);
        }
        let result = table.close_for(descriptor, caller);
        let effects = table.take_close_effects();
        (result, effects)
    };
    if !effects.is_empty() {
        effects.notify(false);
    }
    result
}

/// Close a descriptor only if it names a `Timer` handle, running close effects
/// outside the registry lock.
#[cfg(target_os = "none")]
pub fn close_timer_for(descriptor: usize, caller: Option<u32>) -> Result<()> {
    let (result, effects) = {
        let mut guard = REGISTRY.lock();
        let table = guard.as_mut().ok_or(abi::Error::NotFound)?;
        let slot = table.slot_of(descriptor, caller)?;
        if !matches!(table.descriptors[slot], Some(Descriptor::Timer { .. })) {
            return Err(abi::Error::InvalidArgument);
        }
        let result = table.close_for(descriptor, caller);
        let effects = table.take_close_effects();
        (result, effects)
    };
    if !effects.is_empty() {
        effects.notify(false);
    }
    result
}

/// Copy every descriptor `parent` holds to `child`, answering how many.
///
/// `None` when no registry is installed, which is the state before the boot
/// mounts its namespace and before any program exists.
pub fn inherit(parent: u32, child: u32) -> Option<usize> {
    REGISTRY
        .lock()
        .as_mut()
        .map(|table| table.inherit(parent, child))
}

/// Release everything `owner` holds in the installed registry, answering how
/// many descriptors went back.
///
/// The exit path's release, and the same one a `Close` makes per call: the
/// slot goes and the descriptor's `Drop` runs, which for a pipe end is the
/// close a blocked reader has been waiting for.  `None` when no registry is
/// installed, which is the state before the boot mounts its namespace.
pub fn release_owned(owner: u32) -> Option<usize> {
    let (released, effects) = {
        let mut guard = REGISTRY.lock();
        let table = guard.as_mut()?;
        let released = table.release_owned(owner);
        let effects = table.take_close_effects();
        (released, effects)
    };
    if !effects.is_empty() {
        effects.notify(false);
    }
    Some(released)
}

/// Drop a batch of descriptors that are no longer in the table (such as a dead
/// process's handle mailbox) and run their close side effects.
#[cfg_attr(not(target_os = "none"), allow(dead_code))]
pub(crate) fn release_descriptors(descriptors: Vec<Descriptor>) -> usize {
    let mut effects = descriptors::CloseEffects::default();
    let count = descriptors.len();
    for descriptor in &descriptors {
        effects.record(descriptor);
    }
    drop(descriptors);
    if !effects.is_empty() {
        effects.notify(false);
    }
    count
}

/// The DCCP listening port a descriptor names, if it names one and the
/// registry is up.
///
/// The trap path's way in for the accept's re-check: the re-check runs under
/// the scheduler's lock, so it reads a value here rather than a handler, and
/// the value is the port a retry would ask the kernel's table again.
pub fn dccp_listener_port_for(descriptor: usize, caller: Option<u32>) -> Option<u16> {
    REGISTRY
        .lock()
        .as_ref()?
        .dccp_listener_port(descriptor, caller)
}

/// Make the descriptor for a DCCP connection the trap path's re-check took.
///
/// The accept's second half.  The first, taking the connection from the
/// kernel's table, runs under the scheduler's lock, and this one may not: it
/// takes the registry's, and the order is the registry's first everywhere.
pub fn attach_dccp(connection: usize, owner: u32) -> abi::Result<usize> {
    REGISTRY
        .lock()
        .as_mut()
        .ok_or(abi::Error::NotFound)?
        .insert_dccp_connection(connection, owner)
}

/// Close every close-on-exec descriptor `owner` holds, answering how many.
///
/// `exec`'s call into the registry.  It is a free function with the same shape
/// the crate's other registry entry points have, because `exec` runs in the
/// scheduler and the table is the syscall module's: the scheduler asks, the
/// registry answers, and neither names the other's type.
///
/// A boot with no registry answers zero, which is the honest number: no
/// descriptors existed for the flag to act on.
pub fn close_on_exec(owner: u32) -> usize {
    let (closed, effects) = {
        let mut guard = REGISTRY.lock();
        match guard.as_mut() {
            Some(table) => {
                let closed = table.close_on_exec(owner);
                (closed, table.take_close_effects())
            }
            None => (0, descriptors::CloseEffects::default()),
        }
    };
    if !effects.is_empty() {
        effects.notify(false);
    }
    closed
}

/// Atomically look up a descriptor by kind and verify `needed` rights under a
/// single `REGISTRY.lock()`.
///
/// Returns `Ok(value)` when the descriptor matches and carries `needed`,
/// `Err(Error::PermissionDenied)` when it matches but lacks `needed`, and
/// `Err(Error::NotFound)` when it does not match or does not exist.
#[cfg(target_os = "none")]
fn lookup_with_rights<T>(
    descriptor: usize,
    caller: Option<u32>,
    needed: u32,
    extract: impl FnOnce(&Descriptor) -> Option<T>,
) -> Result<T> {
    let guard = REGISTRY.lock();
    let table = guard.as_ref().ok_or(Error::NotFound)?;
    let slot = table
        .slot_of(descriptor, caller)
        .map_err(|_| Error::NotFound)?;
    let entry = table
        .descriptors
        .get(slot)
        .and_then(|cell| cell.as_ref())
        .ok_or(Error::NotFound)?;
    let value = extract(entry).ok_or(Error::NotFound)?;
    if !allows(table.descriptor_rights[slot], needed) {
        return Err(Error::PermissionDenied);
    }
    Ok(value)
}

/// The pipe end a descriptor names, verifying `needed` rights atomically.
#[cfg(target_os = "none")]
pub(crate) fn pipe_end_with_rights(
    descriptor: usize,
    caller: Option<u32>,
    needed: u32,
) -> Result<pipe::End> {
    lookup_with_rights(descriptor, caller, needed, |entry| match entry {
        Descriptor::Pipe { end, .. } => Some(end.clone()),
        _ => None,
    })
}

/// The local-socket halves a descriptor names, verifying `needed` rights
/// atomically.
#[cfg(target_os = "none")]
pub(crate) fn local_halves_with_rights(
    descriptor: usize,
    caller: Option<u32>,
    needed: u32,
) -> Result<crate::local::Halves> {
    lookup_with_rights(descriptor, caller, needed, |entry| match entry {
        Descriptor::Local { halves, .. } => Some(halves.clone()),
        _ => None,
    })
}

/// The eventfd a descriptor names, verifying `needed` rights atomically.
#[cfg(target_os = "none")]
pub(crate) fn event_at_with_rights(
    descriptor: usize,
    caller: Option<u32>,
    needed: u32,
) -> Result<Arc<crate::eventfd::EventFd>> {
    lookup_with_rights(descriptor, caller, needed, |entry| match entry {
        Descriptor::Event { event, .. } => Some(Arc::clone(event)),
        _ => None,
    })
}

/// The timer a descriptor names, verifying `needed` rights atomically.
#[cfg(target_os = "none")]
pub(crate) fn timer_at_with_rights(
    descriptor: usize,
    caller: Option<u32>,
    needed: u32,
) -> Result<Arc<crate::timer::Timer>> {
    lookup_with_rights(descriptor, caller, needed, |entry| match entry {
        Descriptor::Timer { timer, .. } => Some(Arc::clone(timer)),
        _ => None,
    })
}

/// The signalfd mask a descriptor names, verifying `needed` rights atomically.
#[cfg(target_os = "none")]
pub(crate) fn signalfd_mask_with_rights(
    descriptor: usize,
    caller: Option<u32>,
    needed: u32,
) -> Result<u32> {
    lookup_with_rights(descriptor, caller, needed, |entry| match entry {
        Descriptor::Signal { mask, .. } => Some(*mask),
        _ => None,
    })
}

/// The TCP stream a descriptor names, verifying `needed` rights atomically.
#[cfg(target_os = "none")]
pub(crate) fn tcp_stream_with_rights(
    descriptor: usize,
    caller: Option<u32>,
    needed: u32,
) -> Result<usize> {
    lookup_with_rights(descriptor, caller, needed, |entry| match entry {
        Descriptor::TcpStream { stream, .. } => Some(*stream),
        _ => None,
    })
}

/// The message queue a descriptor names, verifying `needed` rights atomically.
#[cfg(target_os = "none")]
pub(crate) fn mq_at_with_rights(
    descriptor: usize,
    caller: Option<u32>,
    needed: u32,
) -> Result<Arc<crate::mq::Queue>> {
    lookup_with_rights(descriptor, caller, needed, |entry| match entry {
        Descriptor::Mq { queue, .. } => Some(Arc::clone(queue)),
        _ => None,
    })
}

/// The pipe end a descriptor names, if it names one and the registry is up.
pub fn pipe_end(descriptor: usize) -> Option<pipe::End> {
    REGISTRY.lock().as_ref()?.pipe_end(descriptor, None)
}

/// The pipe end a descriptor names, for a caller that must own it.
///
/// The ring-3 way in: a program naming another process's descriptor gets
/// `None`, the same answer as a number that names nothing, so the error a
/// program sees does not tell it which slots exist.
pub fn pipe_end_for(descriptor: usize, caller: u32) -> Option<pipe::End> {
    REGISTRY.lock().as_ref()?.pipe_end(descriptor, Some(caller))
}

pub fn raw_socket_for(
    descriptor: usize,
    caller: Option<u32>,
) -> Option<Arc<crate::net::RawSocket>> {
    REGISTRY.lock().as_ref()?.raw_socket(descriptor, caller)
}

/// The two halves of the local end a descriptor names, for a caller that must
/// own it.
///
/// The ring-3 way in, the same shape [`pipe_end_for`] is.  A local end's read
/// and write are the two halves', and the caller gets both because a
/// connection is two directions: a lookup that answered one would be a socket
/// a program could only use half of.
pub fn local_halves_for(descriptor: usize, caller: Option<u32>) -> Option<crate::local::Halves> {
    REGISTRY.lock().as_ref()?.local_halves(descriptor, caller)
}

/// The name a listener's descriptor names, for the accept called on it.
pub fn local_name_for(descriptor: usize, caller: Option<u32>) -> Option<alloc::string::String> {
    REGISTRY.lock().as_ref()?.local_name(descriptor, caller)
}

/// The datagram socket a descriptor names, for a caller that must own it.
///
/// The ring-3 way in, the same shape [`pipe_end_for`] is: a program naming
/// another process's descriptor gets `None`, the same answer as a number
/// that names nothing.
pub fn udp_socket_for(
    descriptor: usize,
    caller: Option<u32>,
) -> Option<Arc<crate::net::UdpSocket>> {
    REGISTRY.lock().as_ref()?.udp_socket(descriptor, caller)
}

/// The listener a descriptor names, for a caller that must own it.
pub fn tcp_listener_for(descriptor: usize, caller: Option<u32>) -> Option<usize> {
    REGISTRY.lock().as_ref()?.tcp_listener(descriptor, caller)
}

/// The stream a descriptor names, for a caller that must own it.
pub fn tcp_stream_for(descriptor: usize, caller: Option<u32>) -> Option<usize> {
    REGISTRY.lock().as_ref()?.tcp_stream(descriptor, caller)
}

pub fn has_registry() -> bool {
    REGISTRY.lock().is_some()
}

/// Read a whole file from the installed registry's namespace, answering its
/// bytes.
///
/// The exec path's way in: the program names a file it wants to **become**,
/// and the bytes come back for the loader to map.  The MAC policy is asked
/// first, with the boot's own identity, exactly as `open` asks it, an exec
/// is a read of the file plus a jump, and the read half does not get to skip
/// the policy the open half is policed by.
///
/// `max_bytes` is the bound: a file a caller cannot load is one the caller
/// refuses before it allocates, and the error is the caller's to name.
pub fn read_file(path: &str, uid: u32, gid: u32, max_bytes: usize) -> Result<Vec<u8>> {
    let mut guard = REGISTRY.lock();
    let table = guard.as_mut().ok_or(Error::NotFound)?;
    let namespace = table.namespace().ok_or(Error::NotFound)?;

    // The same order the open handler uses: who is asking, before what they
    // asked for is resolved.  Normalize first so a path such as
    // `/data/../system/x` is judged as the file it names, then ask both the
    // MAC label and the file's mode bits under the caller's real identity.
    let resolved = fs::path::normalize_path(path, "/")?;
    let token = security::token::SecurityToken::for_caller(uid, gid);
    mac::check_file(
        token.mac_type(),
        &resolved,
        mac::MAC_CLASS_FILE,
        mac::MAC_PERM_READ,
        0,
    )?;

    let node = namespace.lookup(&resolved)?;
    let metadata = node.metadata()?;
    if !metadata
        .security
        .grants_access(abi::fs::ACCESS_READ_BIT, token)
    {
        return Err(Error::PermissionDenied);
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 512];
    let mut offset = 0u64;
    loop {
        let count = node.read(offset, &mut chunk)?;
        if count == 0 {
            return Ok(bytes);
        }
        if bytes.len() + count > max_bytes {
            return Err(Error::OutOfMemory);
        }
        bytes.extend_from_slice(&chunk[..count]);
        offset += count as u64;
    }
}

/// How many descriptors the installed table holds open.
pub fn open_descriptors() -> usize {
    REGISTRY
        .lock()
        .as_ref()
        .map_or(0, SyscallTable::open_descriptors)
}

/// How many numbers the installed table serves.
///
/// A served number is one with a handler rather than
/// [`Handler::Unimplemented`], and the count is what makes "the table is
/// installed" a claim with a number beside it.
pub fn served_numbers() -> usize {
    REGISTRY.lock().as_ref().map_or(0, SyscallTable::served)
}
// The table's own methods, split by what they do.  Each child adds one
// `impl SyscallTable` block, and a child sees this module's private fields
// because a child module may reach its parent's items.
mod descriptors;
mod file_ops;
mod flags;
mod insert;
mod lifecycle;
mod lookups;
mod ownership;
mod paths;
mod readiness;

#[cfg(test)]
mod tests;

/// The rights a descriptor of this shape starts with.
///
/// The one place the variant's meaning is stated.  A **file** takes its mask
/// from the booleans the open recorded, which is the reading `Descriptor::File`
/// argues for: the right is the open's, not the node's.  A **service** gets
/// `READ`, because a service handle can read and, until the volume's own
/// policy decides otherwise, not write.  Every other variant gets the full
/// set, which is what "the holder may do what it always could" means for a
/// shape that has no narrower meaning.
pub(crate) fn default_rights(descriptor: &Descriptor) -> u32 {
    match descriptor {
        Descriptor::File {
            readable, writable, ..
        } => {
            let mut mask = 0;
            if *readable {
                mask |= rights::HANDLE_RIGHT_READ;
            }
            if *writable {
                mask |= rights::HANDLE_RIGHT_WRITE;
            }
            mask
        }
        Descriptor::Service { .. } => rights::HANDLE_RIGHT_READ,
        _ => rights::HANDLE_RIGHT_READ | rights::HANDLE_RIGHT_WRITE,
    }
}

/// Whether `held` carries every right in `needed`.
///
/// `needed` of zero is always allowed: a call that needs no right is a call
/// whose right is the object's, and a handle granted nothing may still name
/// what it cannot touch.
pub(crate) fn allows(held: u32, needed: u32) -> bool {
    held & needed == needed
}
