//! kernel/src/xhci/mod.rs
//!
//! The xHCI host controller, on the machines that have one: finding the
//! function on the bus, bringing the controller up, enumerating what is on
//! its ports, and moving the transfers its devices ask for.
//!
//! ## Why the controller is here and the wire format is not
//!
//! `xhci` holds the register maps, the TRB and its types, the event ring's
//! table entry and the USB structures a device is spoken to through, and it
//! names nothing of this tree: a host test holds every offset and every
//! structure size.  What it cannot do is reach a device, and that needs a
//! BAR, page-aligned DMA memory and a doorbell, which are the machine's.  It
//! is the same split `nvme.rs` and `ahci.rs` make against their crates.
//!
//! This file is a relocation of the previous tree's 3,451-line controller
//! driver, whose siblings -- the HID report parser, the mass-storage driver
//! and the mouse core -- moved with it, because the four were one body of
//! work: the controller enumerates a device, the HID file reads what a
//! keyboard sends, and the paths between them are this boot's own names.
//!
//! ## How the boot hears a keyboard
//!
//! There is no PS/2 keyboard core in this tree to inject scancodes into, so
//! `usb_hid` puts the reports a keyboard sends into a queue of scancodes
//! and `ReadConsole` drains it: a program that asks the console for bytes
//! receives what was typed, and a queue that nothing typed into answers
//! zero, which is what the call answered before there was a keyboard at all.
//! The queue is the whole of the keyboard's state, and it is drained by the
//! same call a program already makes.

use abi::Result;
use core::fmt::Write;
use core::ptr::read_volatile;
use core::ptr::write_volatile;
use core::sync::atomic::AtomicU64;
use xhci::*;

use crate::scheduler::task::WaitKey;

// The controller's own methods, split by what they do.  Each child adds one
// `impl XhciController` block, and a child sees this module's private fields
// because a child module may reach its parent's items -- which is why the
// split needed no visibility change, the same reason `fs/src/ntfs/volume`
// gives.
mod control;
mod events;
mod hid;
mod hub;
mod msd;
mod rings;
mod setup;
mod slots;

/// The DMA buffer a USB transfer rides through: page-aligned frames, zeroed,
/// freed when dropped.
///
/// The controller reads its rings and its device contexts from physical
/// memory, and the boot runs identity-mapped, so a pointer's value is the
/// address the device sees.  Every allocation is page-aligned, which is
/// inside every alignment the xHCI specification asks of the structures it
/// points a controller at: the device-context base array on a page, the
/// event ring's segments on a page, a ring segment on 64 bytes.
///
/// This is the same type `nvme.rs` and `ahci.rs` define, for the same
/// reason; the three files do not share it because a shared DMA allocator is
/// a design decision no second driver has forced yet.
struct DmaBuffer {
    pointer: *mut u8,
    layout: alloc::alloc::Layout,
}

impl DmaBuffer {
    /// Allocate `frame_count` frames, zeroed, at page alignment.
    fn allocate(frame_count: usize) -> Option<Self> {
        Self::allocate_bytes(frame_count * 4096)
    }

    /// Allocate enough frames to hold `bytes` whole bytes, zeroed.
    ///
    /// A device that states a size in bytes -- a controller's page size, a
    /// ring's segment -- is a device whose driver knows a byte count and not
    /// a frame count, so rounding up lives here and the callers ask for the
    /// bytes their device described.
    fn allocate_bytes(bytes: usize) -> Option<Self> {
        let layout = alloc::alloc::Layout::from_size_align(bytes.max(1), 4096).ok()?;
        // SAFETY: `layout` has a non-zero size, which is the one requirement
        // `alloc_zeroed`'s contract places on the caller, and the allocation
        // handed back is freed by the `Drop` below with the same layout.
        let pointer = unsafe { alloc::alloc::alloc_zeroed(layout) };
        if pointer.is_null() {
            return None;
        }
        Some(Self { pointer, layout })
    }

    /// The address the controller reads from.
    ///
    /// The boot runs identity-mapped, so the pointer is the physical address;
    /// [`crate::devices::physical_address`] is where that becomes a claim.
    fn phys_addr(&self) -> usize {
        crate::devices::physical_address(self.pointer as u64)
    }

    fn as_ptr(&self) -> *mut u8 {
        self.pointer
    }

    fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: the region is `layout.size()` bytes this type owns, and
        // `&mut self` makes the borrow exclusive.
        unsafe { core::slice::from_raw_parts_mut(self.pointer, self.layout.size()) }
    }
}

impl Drop for DmaBuffer {
    fn drop(&mut self) {
        // SAFETY: `pointer` came from `alloc_zeroed` with exactly this layout,
        // and `Drop` runs once.
        unsafe { alloc::alloc::dealloc(self.pointer, self.layout) };
    }
}

// SAFETY: the type owns its allocation exclusively -- the pointer came from
// `alloc_zeroed`, every access goes through `&self` or `&mut self` of the
// owner, and `Drop` frees it exactly once with the layout it was given.
unsafe impl Send for DmaBuffer {}

/// The console, as `core::fmt::Write`, for the one macro the USB files log
/// through.
pub struct ConsoleWriter;

impl Write for ConsoleWriter {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        arch::serial::write_str(text);
        Ok(())
    }
}

/// Log a line the way the USB files' `println!` did: formatted, to the serial
/// console, with no allocator in the path.
///
/// The old files had sixty-seven of these, and rewriting each into a pile of
/// `write_str` calls would have been a change to every line of evidence the
/// driver prints; one macro over a `fmt::Write` adapter is the change that
/// keeps them.
#[macro_export]
macro_rules! usb_log {
    ($($argument:tt)*) => {
        {
            use core::fmt::Write;
            let mut console = $crate::xhci::ConsoleWriter;
            // The old tree's `println!` ended its lines, and every log a gate
            // reads is a line; a fragment glued to the next log is a line the
            // gate cannot find.
            let _ = core::writeln!(console, $($argument)*);
        }
    };
}

/// The keyboard's queue: the scancodes a USB keyboard's reports turned into,
/// waiting for the `ReadConsole` call that drains them.
///
/// A ring of bytes, no allocation, behind a lock -- the same shape the pipe
/// and the mouse core use, because the question is the same: a producer the
/// device runs and a consumer a program runs, meeting in a fixed-size ring.
///
/// ## Why it has a `WaitKey`
///
/// `ReadConsole` parks when the ring is empty, because a program that loops on
/// an immediately-answered call is a program spinning a core.  A park needs a
/// name to be filed under, and the name belongs to **the queue** rather than to
/// a caller: every program that reads the console is waiting for the same
/// bytes, so a key per caller would make one keypress wake one of them at
/// random.  The queue is one object and the key is its.
pub struct KeyboardQueue {
    bytes: [u8; KEYBOARD_QUEUE_BYTES],
    read_at: usize,
    write_at: usize,
    filled: usize,
}

/// The key a `ReadConsole` parked on an empty console queue is filed under.
///
/// Issued lazily and stored, because [`WaitKey::issue`] is not `const` and the
/// queue is built in a `const` initialiser.  One key for the console and not
/// one per caller: every program reading the console waits for the same bytes,
/// so a key per caller would make one keypress wake one of them at random.
static CONSOLE_KEY: AtomicU64 = AtomicU64::new(0);

/// How many scancodes the queue holds.
///
/// Sixty-four is more than a program reads in one call and far below what an
/// allocation would cost; a queue that fills is a queue whose producer drops,
/// which is the honest answer for a keyboard nobody is reading.
const KEYBOARD_QUEUE_BYTES: usize = 64;

static KEYBOARD_QUEUE: spin::Mutex<KeyboardQueue> = spin::Mutex::new(KeyboardQueue {
    bytes: [0; KEYBOARD_QUEUE_BYTES],
    read_at: 0,
    write_at: 0,
    filled: 0,
});

impl KeyboardQueue {
    /// The key a `ReadConsole` parked on an empty queue is filed under.
    ///
    /// Issued on first use and never issued twice, so every caller and every
    /// wake names one object.  A `compare_exchange` rather than a
    /// load-then-store because two CPUs can reach a first `ReadConsole` at
    /// once, and two keys for one queue is a wake that lands on somebody else's
    /// park.
    pub fn key() -> WaitKey {
        let existing = CONSOLE_KEY.load(Ordering::Acquire);
        if existing != 0 {
            return WaitKey::from_counter(existing);
        }
        let issued = WaitKey::issue().value();
        // A zero value would read back as "not issued yet", and
        // `WaitKey::issue` starts at one, so the constant is only the sentinel
        // here.
        match CONSOLE_KEY.compare_exchange(0, issued, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => WaitKey::from_counter(issued),
            Err(other) => WaitKey::from_counter(other),
        }
    }

    /// Whether this machine has a keyboard at all.
    ///
    /// The difference between "no keyboard" and "a keyboard nobody has typed
    /// on" is the difference between a read that must return at once and one
    /// that may wait, and only the machine can answer it.  `ReadConsole` asks
    /// before it parks: a caller on a machine with no keyboard gets zero, which
    /// is what such a machine has to offer, rather than a deadline it would
    /// have to choose against a schedule it knows nothing about.
    ///
    /// Both keyboards count, because either can put a byte in the queue this
    /// drains: the USB one through its report parser and the virtio one through
    /// its event queue.
    pub fn present() -> bool {
        let usb = {
            let controller = XHCI_CONTROLLER.lock();
            controller
                .as_deref()
                .is_some_and(|controller| controller.keyboard_ep.is_some())
        };
        usb || crate::virtio_input::present()
    }

    /// Put one scancode in, or drop it when the queue is full.
    ///
    /// Wakes a parked reader **after** the lock is down, for the reason every
    /// other wake in this kernel is outside its producer's lock: the woken task
    /// re-enters `ReadConsole`, which takes this queue's lock to get its byte,
    /// and a wake inside the guard would have it spin on a lock this frame
    /// holds.
    ///
    /// ## This wake is redundant today, and that is measured
    ///
    /// Every caller runs inside the timer tick's poll: `xhci::poll` and
    /// `virtio_input::poll` are the tick handler's, and the tick wakes what it
    /// finds runnable on its own way out (`wake_expired` and the IPI beside
    /// it). So removing this call changes nothing on any boot, measured:
    /// deleting it left a boot reading its key exactly as before.
    ///
    /// It stays because `inject` is the queue's public way in and the
    /// redundancy is a property of *today's* callers, not of the queue.  A
    /// driver that posted a report from a message handler, or a future caller
    /// outside a tick, would need this and would have no way to know it was
    /// missing.  The line that proves a key reaches a program is the gate's
    /// `shell read console byte 1e`, and it proves the whole path including
    /// whichever wake did the work rather than this one alone.
    pub fn inject(scancode: u8) {
        let stored = {
            let mut queue = KEYBOARD_QUEUE.lock();
            if queue.filled == KEYBOARD_QUEUE_BYTES {
                false
            } else {
                let at = queue.write_at;
                queue.bytes[at] = scancode;
                queue.write_at = (at + 1) % KEYBOARD_QUEUE_BYTES;
                queue.filled += 1;
                true
            }
        };
        if stored {
            crate::scheduler::wake_object(Self::key(), usize::MAX);
        }
    }

    /// Empty the queue, for a test that starts from a known-clean state.
    pub fn clear() {
        let mut queue = KEYBOARD_QUEUE.lock();
        queue.read_at = 0;
        queue.write_at = 0;
        queue.filled = 0;
    }

    /// Take one scancode out, or `None` when nothing was typed.
    pub fn take() -> Option<u8> {
        let mut queue = KEYBOARD_QUEUE.lock();
        if queue.filled == 0 {
            return None;
        }
        let at = queue.read_at;
        let byte = queue.bytes[at];
        queue.read_at = (at + 1) % KEYBOARD_QUEUE_BYTES;
        queue.filled -= 1;
        Some(byte)
    }
}

/// The most device slots this controller's structures carry.
///
/// `pub(crate)` because it is also the ceiling on a slot number, and
/// `usb_msd`'s per-slot name table is sized from it: a table shorter than this
/// would answer the same name for two slots, and a removal matches by name.
pub(crate) const MAX_SLOTS: usize = 64;

/// How many PORTSC reads to wait for a port's connection to stabilise.
const PORT_CONNECT_SETTLE_SPINS: usize = 100_000;

/// How many times to ask a hub whether a port's reset has finished.
const HUB_PORT_RESET_SPINS: usize = 100_000;

/// How many port reads a hub gets per unit of `bPwrOn2PwrGood` -- one unit is
/// 2 ms -- while a port it has just powered comes up.
///
/// A **budget, not a measurement**: each read is a control transfer on the
/// hub's own EP0, so the wait is spun out on the CPU and the hub is asked
/// **once per unit** rather than thousands of times: a real hub that takes
/// 100 ms to bring a port up costs one read per 2 ms, and a port with nothing
/// on it costs the same wait and the same reads.  A **budget, not a
/// measurement** -- a timer-based wait is what would replace it -- but a
/// generous one, because waiting is a slower boot and not waiting is a device
/// that is never seen.
const HUB_POWER_ON_SPIN_LOOPS_PER_UNIT: usize = 200_000;

/// How many times to ask the controller whether a root port's reset has
/// finished.
const PORT_RESET_SPINS: usize = 100_000;

/// The bytes a hub's status-change report can be: one bit per downstream port
/// plus the hub's own bit, which the class specification caps at 255 ports and
/// therefore at 32 bytes.  A hub with fewer ports fills fewer of them.
const MAX_HUB_REPORT_BYTES: usize = 32;

/// A hub whose status-change endpoint is watched.
///
/// The endpoint's reports are a bitmap: bit *n* names downstream port *n*, and
/// the hub keeps asserting a bit until the change behind it has been cleared.
/// Watching it is what turns "a hub is scanned at boot" into "a hub is a hub".
struct HubState {
    /// The hub's slot, for the requests that read and clear its ports.
    slot_id: u8,
    /// The root port the hub itself hangs off.
    root_port: u8,
    /// The route string the hub itself was found at.
    route: u32,
    /// What the hub described about itself: its ports, whether it switches
    /// power per port, and how long a port may take to come up.
    descriptor: HubDescriptor,
    /// The status-change interrupt IN endpoint, as the HID devices configure
    /// theirs -- the reports differ, the ring does not.
    ep: HidEndpointInfo,
    /// The DMA buffer its reports land in.
    report_buf: DmaBuffer,
    /// Whether the hub switches port power one port at a time.
    ///
    /// `wHubCharacteristics`' low two bits say how it does it, and a hub that
    /// switches all of its ports together -- or none -- is not asked to power
    /// A completed report that has not been run yet.
    ///
    /// A report leads to *requests* -- a port status read, a reset, an
    /// enumeration -- and those use the same rings the transfer that completed
    /// was in flight on, so running one where its event is found would push a
    /// second TD onto a ring whose first is still outstanding.  The residual
    /// is recorded here and the work is done by
    /// [`XhciController::service_pending`], from the outermost drain.
    pending: Option<u32>,
}

/// The xHCI host controller.
pub struct XhciController {
    /// Operational register base (mmio_base + caplength).
    op_base: *mut u32,
    /// Runtime register base (mmio_base + rtsoff).
    runtime_base: *mut u32,
    /// Doorbell array base (mmio_base + dboff).
    doorbell_base: *mut u32,
    /// Maximum device slots (from HCSPARAMS1).
    max_slots: u8,
    /// Maximum root hub ports (from HCSPARAMS1).
    pub(crate) max_ports: u8,
    /// Device context size in bytes (32 or 64).
    context_size: u8,
    /// Page size mask (from PAGESIZE register).
    #[allow(dead_code)]
    page_size: u32,
    /// Command ring and its producer position.
    cmd_ring: TransferRing,
    /// Event ring DMA buffer.
    event_ring: DmaBuffer,
    /// ERST DMA buffer (one segment table entry).
    erst_buf: DmaBuffer,
    /// Event ring dequeue index.
    evt_dequeue: u32,
    /// Event ring consumer cycle state.
    evt_ccs: bool,
    /// DCBAAP DMA buffer.
    dcbaa: DmaBuffer,
    /// The scratchpad buffer array, when the controller declares scratchpad
    /// buffers (HCSPARAMS2).  DCBAA[0] points at it instead of a device slot:
    /// the array holds one physical address per scratchpad buffer, and the
    /// controller reads and writes those buffers itself.  `None` when the
    /// count is zero -- QEMU's `qemu-xhci` declares none, which is why a
    /// driver that never provided them still started on every machine this
    /// tree boots.
    scratchpad_array: Option<DmaBuffer>,
    /// The scratchpad buffers themselves, one controller page each, in array
    /// order.  Held here so they outlive the controller's use of them;
    /// nothing else reads or writes them.
    scratchpad_buffers: alloc::vec::Vec<DmaBuffer>,
    /// Per-slot device context DMA buffers.
    device_contexts: [Option<DmaBuffer>; MAX_SLOTS],
    /// Per-slot transfer ring for EP0.
    ep0_transfer_rings: [Option<TransferRing>; MAX_SLOTS],
    /// Per-slot interrupt transfer ring.
    int_transfer_rings: [Option<TransferRing>; MAX_SLOTS],
    /// Enumerated slot for HID keyboard (0 = none).
    pub keyboard_slot: u8,
    /// HID keyboard endpoint info.
    pub keyboard_ep: Option<HidEndpointInfo>,
    /// Pre-allocated DMA buffer for HID keyboard report reception (reused
    /// across re-armed reads).
    keyboard_report_buf: Option<DmaBuffer>,
    /// Enumerated slot for HID mouse (0 = none).
    pub mouse_slot: u8,
    /// HID mouse endpoint info.
    pub mouse_ep: Option<HidEndpointInfo>,
    /// Pre-allocated DMA buffer for HID mouse report reception (reused
    /// across re-armed reads).
    mouse_report_buf: Option<DmaBuffer>,
    /// Per-slot bulk OUT transfer rings.
    bulk_out_rings: [Option<TransferRing>; MAX_SLOTS],
    /// Per-slot bulk IN transfer rings.
    bulk_in_rings: [Option<TransferRing>; MAX_SLOTS],
    /// The hubs whose status-change endpoints are watched: one watch each, one
    /// entry per hub found, and no count the machine can outrun.
    ///
    /// A hub is watched through its own interrupt endpoint, and every hub has
    /// one, so the number of watches is the number of hubs -- which is why this
    /// is a list rather than a fixed table.  It is also the one part of the
    /// controller's state that grows with the machine rather than with the
    /// slot count, which is why it is a list and not a table: the per-slot
    /// tables are a fixed cost, and this one is not.
    hubs: alloc::vec::Vec<HubState>,
    /// Whether a root port changed since the last drain.  The port is not
    /// kept: the ports are re-read, which is what makes one missed event
    /// harmless.
    port_change_pending: bool,
    /// Where each addressed slot's device hangs: its root port and its route
    /// string.  A device behind a hub is found again by its route when the hub
    /// reports the port it was on as gone, which is how its slot is released.
    slot_routes: [(u8, u32); MAX_SLOTS],
}

// SAFETY: XhciController owns its MMIO mapping and DMA buffers exclusively.
unsafe impl Send for XhciController {}

// MMIO helpers

unsafe fn reg_read32(base: *const u32, offset: usize) -> u32 {
    // SAFETY: the caller passes the controller's own register base and an
    // offset the controller defines; the read is volatile so it is not
    // reordered or elided.
    unsafe { read_volatile(base.add(offset / 4)) }
}

unsafe fn reg_write32(base: *mut u32, offset: usize, value: u32) {
    // SAFETY: as `reg_read32` -- the register block belongs to this controller
    // and the offset is one it defines.
    unsafe {
        write_volatile(base.add(offset / 4), value);
    }
}

unsafe fn reg_write64_lo_hi(base: *mut u32, lo_off: usize, hi_off: usize, value: u64) {
    // SAFETY: as `reg_read32` -- two writes into the same register block, the
    // low and high halves of one 64-bit register.
    unsafe {
        write_volatile(base.add(lo_off / 4), value as u32);
        write_volatile(base.add(hi_off / 4), (value >> 32) as u32);
    }
}

// TRB ring helpers

/// Get a pointer to the n-th TRB in a ring buffer.
unsafe fn ring_trb_ptr(ring: &DmaBuffer, index: u32) -> *mut Trb {
    // SAFETY: the ring is this controller's DMA buffer and `index` is bounded
    // by its entry count before every call site.
    unsafe {
        let base = ring.as_ptr() as *mut Trb;
        base.add(index as usize)
    }
}

/// The usable TRBs of one ring segment: the last entry holds the Link TRB,
/// which is also the most a ring can hold unconsumed -- the same number
/// [`RING_ROOM_TRBS`] counts against, so it is written down once.
const RING_USABLE_TRBS: u32 = RING_ROOM_TRBS;

/// Where a producer ring writes next, and the cycle state its lap carries.
///
/// The cycle bit is the whole handshake.  A slot written *this* lap carries
/// `pcs`; a slot still holding the previous lap's TRB carries the opposite,
/// so a consumer walking the segment stops at the first slot the producer
/// has not rewritten this lap.  With a cycle bit that never changes, every
/// slot ever written looks like work, and the ring is usable exactly once --
/// which is the defect the event ring's dropped completions and the mass
/// storage mount's timeout were both made of.
///
/// The Link TRB is the other half of the handshake, and it goes where the lap
/// *ends* rather than at a fixed slot: it points back at the segment's base
/// and carries the lap's own cycle state, so a consumer that has consumed
/// everything the producer wrote follows it, flips, and reads the next lap
/// from the base.  A link pinned at the segment's last slot, with the lap
/// wrapping past the slots the last TD did not fill, leaves those slots
/// carrying the *previous* lap's state -- and a consumer stops at the first
/// TRB it does not own, so it would stop before the link, never learn to
/// wrap, and never see another TRB.
#[derive(Clone, Copy)]
struct RingPos {
    /// Slot the next TRB goes into, in `0..=RING_USABLE_TRBS`; a position at
    /// the end is the next TD's cue that the lap ends here.
    index: u32,
    /// True while the lap being written carries cycle 1.
    pcs: bool,
}

impl RingPos {
    const NEW: Self = Self {
        index: 0,
        pcs: true,
    };

    /// The cycle bit a TRB written at the current position carries.
    fn cycle(&self) -> u32 {
        if self.pcs { TRB_CYCLE_BIT } else { 0 }
    }

    /// Write a Link TRB at `index`: it points back at the segment's base,
    /// carries `cycle` so the consumer follows it, and sets Toggle Cycle so
    /// the consumer's own cycle state flips with the lap.
    ///
    /// # Safety
    ///
    /// `ring` must be a ring segment of `RING_SEGMENT_TRBS` TRBs owned by the
    /// caller, and it must outlive every access the controller makes to it.
    unsafe fn write_link_at(&self, ring: &DmaBuffer, index: u32, cycle: u32) {
        // SAFETY: the caller owns the segment, and `index` is inside it.
        unsafe {
            let link = ring_trb_ptr(ring, index);
            write_volatile(link, Trb::link(ring.phys_addr() as u64, cycle));
        }
    }

    /// Write the segment's Link TRB for an untouched lap.
    ///
    /// A ring that has never wrapped ends its first lap at the segment's last
    /// slot, because that is the only slot a lap can reach without being told
    /// where to end; the link carries the lap's cycle state so the consumer
    /// may follow it there.
    ///
    /// # Safety
    ///
    /// As [`Self::write_link_at`].
    unsafe fn write_link(&self, ring: &DmaBuffer) {
        // SAFETY: the caller owns the ring segment.
        unsafe {
            self.write_link_at(ring, RING_USABLE_TRBS, self.cycle());
        }
    }

    /// Reserve room for `trbs` TRBs in the lap being written, ending the lap
    /// with a Link TRB first when they would not fit before the segment's
    /// end.
    ///
    /// The lap ends where the work ends, so there is never a slot between the
    /// last TRB written and the Link TRB: a TD must not straddle the link
    /// (its TRBs would carry two different cycle states and the controller
    /// would stop between them), and the slots it would have straddled are
    /// exactly the ones a consumer must not be stopped by.
    ///
    /// # Safety
    ///
    /// As [`Self::write_link`].
    unsafe fn reserve(&mut self, ring: &DmaBuffer, trbs: u32) {
        debug_assert!(trbs <= RING_USABLE_TRBS);
        if self.index + trbs > RING_USABLE_TRBS {
            // SAFETY: the caller owns the ring, which `end_lap` requires.
            unsafe { self.end_lap(ring) };
        }
    }

    /// Hand the consumer a Link TRB at the current position and start the
    /// next lap at the segment's base with the opposite cycle state.
    ///
    /// # Safety
    ///
    /// As [`Self::write_link_at`].
    unsafe fn end_lap(&mut self, ring: &DmaBuffer) {
        // SAFETY: the position is inside the segment the caller owns.
        unsafe {
            self.write_link_at(ring, self.index, self.cycle());
        }
        self.pcs = !self.pcs;
        self.index = 0;
    }

    /// Place one TRB at the current position and advance.
    ///
    /// # Safety
    ///
    /// As [`Self::write_link`], and the caller must have reserved room for
    /// this TRB with [`Self::reserve`].
    unsafe fn place(&mut self, ring: &DmaBuffer, mut trb: Trb) {
        // SAFETY: the position is inside the segment the caller owns; the
        // controller reads the TRB this writes.
        unsafe {
            trb.control |= self.cycle();
            write_volatile(ring_trb_ptr(ring, self.index), trb);
        }
        self.index += 1;
    }
}

/// A transfer ring segment and where its producer will write next.
///
/// The controller consumes these rings (they are the *producer* side of the
/// command ring and of each endpoint's transfer ring), so the position and
/// the segment travel together: a ring without a position, or a position
/// without its ring, is a state that cannot be expressed.
struct TransferRing {
    buf: DmaBuffer,
    pos: RingPos,
    /// How much of the ring is submitted and not yet completed.
    ///
    /// The ring cannot be asked how full it is -- the controller writes its
    /// dequeue pointer back into an endpoint's context only when the endpoint
    /// stops or faults -- so what the producer has not seen complete is the
    /// measure, and it is what bounds a caller that submits without waiting.
    room: RingRoom,
}

impl TransferRing {
    /// Allocate a ring segment and program its Link TRB for a first lap.
    fn allocate() -> Option<Self> {
        let ring = Self {
            buf: DmaBuffer::allocate(1)?,
            pos: RingPos::NEW,
            room: RingRoom::new(),
        };
        // SAFETY: the ring owns its segment, which stays alive with it.
        unsafe { ring.pos.write_link(&ring.buf) };
        Some(ring)
    }

    /// Physical address of the segment, for a register or a context.
    fn phys_addr(&self) -> u64 {
        self.buf.phys_addr() as u64
    }

    /// Take room for a TD of `trbs` TRBs, and end the lap first if they do not
    /// fit in it.
    ///
    /// Every submission goes through here, which is what keeps the ring's
    /// occupancy honest: a caller that waits for each completion is never
    /// refused, and one that pipelines is told when it has to stop instead of
    /// writing over a TRB the controller has not read.
    ///
    /// # Safety
    ///
    /// As [`RingPos::write_link`].
    unsafe fn reserve(&mut self, trbs: u32) -> Result<()> {
        if self.room.reserve(trbs).is_none() {
            // The ring cannot hold another TD: the producer's next lap would
            // cover a TRB the controller has not read, and the completion that
            // names it would never arrive.  Counted and named once, because a
            // refusal is what a lost release turns into and nothing else would
            // say so.
            let busy = XHCI_RING_BUSY.fetch_add(1, Ordering::Relaxed) + 1;
            if busy == 1 {
                crate::usb_log!(
                    "[xhci  ] ring has no room for {} TRB(s) ({} outstanding); refusing",
                    trbs,
                    self.room.outstanding()
                );
            }
            return Err(abi::Error::Busy);
        }
        // SAFETY: the ring owns its segment and stays alive with it.
        unsafe {
            self.pos.reserve(&self.buf, trbs);
        }
        Ok(())
    }

    /// Place one TRB at the position the last [`Self::reserve`] took room for.
    ///
    /// # Safety
    ///
    /// As [`RingPos::place`], and the caller must have reserved room with
    /// [`Self::reserve`].
    unsafe fn place(&mut self, trb: Trb) {
        // SAFETY: the position is inside the segment this ring owns.
        unsafe {
            self.pos.place(&self.buf, trb);
        }
    }

    /// Give back the room a TD used, once its completion has been seen.
    ///
    /// Under `xhci_ring_room_leak` the room is **not** handed back, which is
    /// the bookkeeping defect this exists to catch: occupancy climbs by one
    /// TRB per submit until `reserve` refuses with `Busy`.  A release that is
    /// silently dropped is the one defect at depth one that nothing else would
    /// notice, which is why a gate drops it and requires the refusal.
    fn release(&mut self, trbs: u32) {
        #[cfg(not(feature = "xhci_ring_room_leak"))]
        self.room.release(trbs);
        #[cfg(feature = "xhci_ring_room_leak")]
        let _ = trbs;
    }

    /// Reserve room and place one TRB.
    ///
    /// # Safety
    ///
    /// As [`Self::reserve`].
    unsafe fn push(&mut self, trb: Trb) -> Result<()> {
        // SAFETY: the ring owns its segment and stays alive with it.
        unsafe {
            self.reserve(1)?;
            self.place(trb);
        }
        Ok(())
    }
}

/// Walk a configuration descriptor and return the first interface
/// descriptor's (class, subclass, protocol).
///
/// Devices that report bDeviceClass == 0 declare their class per
/// interface, so the effective class has to come from the interface
/// descriptor (e.g. HID keyboards and bulk-only mass storage).
fn config_interface_class(config: &[u8]) -> Option<(u8, u8, u8)> {
    let mut i = 0usize;
    while i + 1 < config.len() {
        let dlen = config[i] as usize;
        if dlen < 2 {
            break;
        }
        // INTERFACE descriptor: bInterfaceClass at +5, subclass +6,
        // protocol +7.
        if config[i + 1] == 4 && i + 7 < config.len() {
            return Some((config[i + 5], config[i + 6], config[i + 7]));
        }
        i += dlen;
    }
    None
}

/// The bulk ring a submit used, for handing its TRB back after the wait.
fn using_in_ring(
    ctrl: &mut XhciController,
    idx: usize,
    direction_in: bool,
) -> Option<&mut TransferRing> {
    if direction_in {
        ctrl.bulk_in_rings[idx].as_mut()
    } else {
        ctrl.bulk_out_rings[idx].as_mut()
    }
}

/// Place a command TRB at the command ring's position (wrapping first if it
/// would cross the Link TRB) and ring the doorbell.
unsafe fn post_cmd_trb(ctrl: &mut XhciController, trb: Trb) -> Result<()> {
    // SAFETY: `ctrl` owns the command ring and its doorbell; the enqueue index
    // is kept inside the ring by the ring's own position.
    unsafe {
        ctrl.cmd_ring.push(trb)?;
        // Ring doorbell for the command ring (doorbell 0).
        write_volatile(ctrl.doorbell_base, 0u32);
    }
    Ok(())
}

/// Wait for a command completion event on the event ring.
/// Returns the Command Completion Event TRB.
unsafe fn await_cmd_completion(ctrl: &mut XhciController) -> Result<Trb> {
    // SAFETY: as `post_cmd_trb` -- the event ring and its consumer position are
    // the controller's own.
    unsafe {
        for _ in 0..10_000_000 {
            let Some(evt) = ctrl.peek_event() else {
                continue;
            };
            ctrl.advance_event_ring();
            if evt.trb_type() == trb_type::COMMAND_COMPLETION_EVENT {
                return Ok(evt);
            }
        }
        Err(abi::Error::TimedOut)
    }
}

// Controller lifecycle

impl XhciController {
    // Command helpers

    // Device enumeration
}

use spin::Mutex;

// Global xHCI controller instance (bare-metal only)

static XHCI_CONTROLLER: Mutex<Option<alloc::boxed::Box<XhciController>>> = Mutex::new(None);

/// Submits the ring's room refused, by `Busy`.
///
/// The accounting is depth-one: every submit path waits for its completion and
/// hands the TRBs back in the same call, so at most one TD is outstanding and
/// the refusal is not reached on an honest boot.  That makes a *dropped*
/// release invisible -- occupancy would climb and some later submit would be
/// refused for no visible reason -- so the refusal is counted and named, and
/// `make check-x8664-usb-room-budget` boots with every release dropped and
/// requires this to fire.  Zero on a normal boot.
static XHCI_RING_BUSY: AtomicUsize = AtomicUsize::new(0);

// The MSI wiring this file was relocated with has no counterpart here yet:
// the previous tree claimed the controller's vector through its platform's
// interrupt registry, and this tree's device-message machinery is the virtio
// transports' own.  Until that exists the tick is the only drainer, and the
// handler below -- which acknowledges the interrupter and drains with
// `try_lock` -- runs only under the contention feature, where it stands in
// for the case the interrupt exists for: a report posted while the rings are
// held.
#[cfg(feature = "xhci_contention")]
static XHCI_RUNTIME_BASE: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "xhci_contention")]
static XHCI_IRQ_COUNT: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "xhci_contention")]
static XHCI_IRQ_DRAIN_MISSED: AtomicUsize = AtomicUsize::new(0);

/// What the controller's MSI-X vector runs.
///
/// Two jobs, in this order.  **Acknowledge**: the controller raises a message
/// per 0→1 transition of its pending bit, so a message that is never cleared
/// silences every one after it.  **Drain**, when nobody else holds the rings.
#[cfg(feature = "xhci_contention")]
fn xhci_msi_handler(irq: u32) {
    let base = XHCI_RUNTIME_BASE.load(Ordering::Acquire) as *mut u32;
    if !base.is_null() {
        // SAFETY: the address is the runtime window of the controller this
        // driver probed, captured before any of its interrupts could arrive.
        // Writing the read value back with the pending bit set clears it
        // (write-1-to-clear) and re-states the enable bit.
        unsafe {
            let iman = reg_read32(base, XHCI_RT_IR_BASE + XHCI_RT_IMAN);
            reg_write32(
                base,
                XHCI_RT_IR_BASE + XHCI_RT_IMAN,
                iman | IMAN_IE | IMAN_IP,
            );
        }
    }

    let seen = XHCI_IRQ_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    if seen <= 2 {
        crate::usb_log!("[xhci  ] event ring MSI (irq {})", irq);
    }

    match XHCI_CONTROLLER.try_lock() {
        Some(mut guard) => {
            if let Some(controller) = guard.as_mut() {
                // SAFETY: the controller is the one this driver probed, and the
                // lock is held for the duration of the drain.
                unsafe {
                    controller.poll_events();
                }
            }
        }
        None => {
            // The rings are held: a transfer (or the tick's own drain) owns
            // them.  The interrupter was acknowledged above, so this event will
            // not raise another message; the **tick** is what drains it.
            let missed = XHCI_IRQ_DRAIN_MISSED.fetch_add(1, Ordering::Relaxed) + 1;
            let _ = missed;
        }
    }
}

/// Try to take a lock on the global XHCI controller and run a closure.
pub fn with_controller<F, R>(f: F) -> Option<R>
where
    F: FnOnce(&mut XhciController) -> R,
{
    let mut guard = XHCI_CONTROLLER.lock();
    guard.as_deref_mut().map(f)
}

/// Poll the xHCI event ring (called from timer tick).
/// Returns true if keyboard input was processed.
pub fn xhci_poll() -> bool {
    let mut lock = XHCI_CONTROLLER.lock();
    if let Some(guard) = lock.as_deref_mut() {
        // The interrupt arriving while the rings are held is the case this
        // drain exists for (RFC 0021): the handler acknowledges the
        // interrupter, cannot take the lock, and leaves the events to here.
        // No boot forces that by itself -- it needs a transfer in flight at the
        // moment a report is posted -- so a `xhci_contention` build stands in
        // for it: the handler is called from inside the lock, and its
        // `try_lock` fails for real.  Everything after the call is the
        // production path, unchanged.
        #[cfg(feature = "xhci_contention")]
        xhci_msi_handler(0);

        // SAFETY: the global controller is published only after a successful
        // probe, and the polling path is the only reader of its rings.
        unsafe {
            return guard.poll_events();
        }
    }
    false
}

// The boot's entry, and the one state the controller lives in.

use core::sync::atomic::AtomicBool;
use core::sync::atomic::AtomicUsize;
use core::sync::atomic::Ordering;

static XHCI_PROBED: AtomicBool = AtomicBool::new(false);

/// A mass-storage device arrived and has not been probed for geometry.
static MSD_NEEDS_PROBE: AtomicBool = AtomicBool::new(false);

/// Take the flag a hotplug set, answering whether one is waiting.
pub fn take_msd_probe_request() -> bool {
    MSD_NEEDS_PROBE.swap(false, Ordering::AcqRel)
}

/// The controller's operational window, published after the probe so the tick
/// can sample `PORTSC` without the controller's lock.  Zero before a probe.
static XHCI_OP_BASE: AtomicUsize = AtomicUsize::new(0);

/// How many root hub ports that window has.
static XHCI_ROOT_PORT_COUNT: AtomicUsize = AtomicUsize::new(0);

/// Root ports whose change bit was sampled with the connect bit clear, which
/// is a removal the register no longer shows once the device returns.  Bit
/// `port - 1`; a port past 64 is not latched.
static XHCI_ROOT_PORT_REMOVED: AtomicU64 = AtomicU64::new(0);

/// Whether a `PORTSC` sample reads as a removal: the change bit is set and
/// the connect bit is clear.  Both conditions matter: a device already back
/// still has its change bit set, and only the connect bit says the sample is
/// an arrival rather than the removal that came before it.
pub(crate) const fn port_reads_removed(portsc: u32) -> bool {
    portsc & PORTSC_CSC != 0 && portsc & PORTSC_CCS == 0
}

/// Latch every root port whose sample reads as a removal.
///
/// A pull and a return inside one drain window leave `PORTSC` with the
/// connect bit set again, and the drain then reads a device that "never
/// left": the transition is visible only while it holds, so the timer
/// interrupt records it here and the drain's `service_root_port_changes`
/// acts on the bit.  Lock-free on purpose: this runs in the interrupt, and
/// the drain holds the controller's lock.
pub fn latch_root_port_removals() {
    let base = XHCI_OP_BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let ports = XHCI_ROOT_PORT_COUNT.load(Ordering::Acquire);
    let mut removed = 0u64;
    for port in 1..=ports.min(64) {
        // SAFETY: the window is the one the probe published and its mapping
        // outlives it; a `PORTSC` read has no side effect.
        let portsc = unsafe { reg_read32(base as *const u32, XHCI_OP_PORTSC + (port - 1) * 0x10) };
        if port_reads_removed(portsc) {
            removed |= 1u64 << (port - 1);
        }
    }
    if removed != 0 {
        XHCI_ROOT_PORT_REMOVED.fetch_or(removed, Ordering::AcqRel);
    }
}

/// Find xHCI USB controllers and enumerate every connected root hub port
/// (multiple HID + storage devices may share the bus).
pub fn bring_up() -> bool {
    if XHCI_PROBED.swap(true, Ordering::Acquire) {
        return with_controller(|_| true).unwrap_or(false);
    }
    let Some(found) = crate::devices::find_xhci() else {
        return false;
    };

    crate::usb_log!(
        "[xhci  ] controller at {:02x}:{:02x}.{:x}, vendor={:04x} device={:04x}",
        found.bus,
        found.device,
        found.function,
        found.vendor,
        found.device_id
    );

    // Initialise the controller.
    // SAFETY: `XhciController::new` takes the BAR address and size the bus
    // scan produced, already mapped; the mapping is what makes the
    // controller usable.
    let mut ctrl = match unsafe { XhciController::new(found.bar0 as u64, found.bar0_length) } {
        Some(c) => c,
        None => {
            crate::usb_log!("[xhci  ] controller initialisation failed -- skipping");
            return false;
        }
    };

    // Scan every root hub port for a connected device.
    for port in 1..=ctrl.max_ports {
        // SAFETY: `enumerate_port` operates on the controller just constructed
        // above, for a port inside its own count.
        if unsafe { ctrl.enumerate_port(port) } {
            crate::usb_log!("[xhci  ] enumerated port {}", port);
        }
    }
    // SAFETY: the controller was just constructed, and the sync only
    // clears its own ports' change bits.
    unsafe { ctrl.sync_root_port_changes() };

    // Publish the window and its port count for the tick's latch.  After the
    // sync above, so the boot's own attach change bits cannot be latched as
    // removals, and the count first, so a tick that sees the window sees a
    // count that belongs to it.
    XHCI_ROOT_PORT_COUNT.store(usize::from(ctrl.max_ports), Ordering::Release);
    XHCI_ROOT_PORT_REMOVED.store(0, Ordering::Release);
    XHCI_OP_BASE.store(ctrl.op_base as usize, Ordering::Release);

    // Store the controller.
    *XHCI_CONTROLLER.lock() = Some(ctrl);
    #[cfg(feature = "xhci_contention")]
    if let Some(controller) = XHCI_CONTROLLER.lock().as_deref() {
        XHCI_RUNTIME_BASE.store(controller.runtime_base as usize, Ordering::Release);
    }

    // The MSD SCSI geometry probe was deferred out of device
    // enumeration (bot_transfer reaches the controller through
    // `with_controller`, which needs the global to be populated).
    // Run it now that the controller is published.
    crate::usb_msd::probe_geometry();
    true
}

/// The controller this boot brought up, for a caller that wants to drain its
/// event ring.
///
/// The rings are drained from the tick while there is no device-message
/// wiring for this controller: the old tree claimed its MSI vector and the
/// tick was the fallback, and until the wiring exists the tick is the only
/// reader.  A keyboard whose report arrives between ticks waits for the next
/// one, which is the same wait every polling driver here asks of its device.
pub fn poll() -> bool {
    xhci_poll()
}

#[cfg(test)]
mod tests {
    //! What a host can check of the machine's half: the keyboard queue's
    //! ring, which is the whole of the state a `ReadConsole` call reads.

    use super::KeyboardQueue;
    use super::config_interface_class;
    use xhci::PORTSC_CCS;
    use xhci::PORTSC_CSC;

    /// A removal sample is a change bit with no device on the port.  The
    /// three other combinations are the attach the latch already saw, the
    /// device sitting there with no change, and a quiet port; reading any of
    /// them as a removal would release a slot whose device never left.
    #[test]
    fn a_removal_sample_needs_the_change_bit_and_no_connect() {
        assert!(super::port_reads_removed(PORTSC_CSC));
        assert!(!super::port_reads_removed(PORTSC_CSC | PORTSC_CCS));
        assert!(!super::port_reads_removed(PORTSC_CCS));
        assert!(!super::port_reads_removed(0));
    }

    /// The lock the three tests take, because they share one `static`.
    ///
    /// `KeyboardQueue` is the kernel's own queue and not a fixture, so all
    /// three tests clear, inject into and drain the same bytes.  Measured, a
    /// boot's test run failed `a_full_queue_drops` with 19 bytes instead of 64:
    /// the other two tests had drained what this one filled.  The lock is what
    /// makes each test see the queue it built.
    static QUEUE: spin::Mutex<()> = spin::Mutex::new(());

    /// A queue injected into answers what was put in, in order.
    #[test]
    fn the_queue_answers_what_was_injected() {
        let _queue = QUEUE.lock();
        KeyboardQueue::clear();
        KeyboardQueue::inject(0x1E);
        KeyboardQueue::inject(0x9E);
        assert_eq!(KeyboardQueue::take(), Some(0x1E));
        assert_eq!(KeyboardQueue::take(), Some(0x9E));
        assert_eq!(KeyboardQueue::take(), None);
    }

    /// A queue that nothing typed into answers nothing: the same zero a
    /// `ReadConsole` gave before there was a keyboard at all.
    #[test]
    fn an_empty_queue_answers_nothing() {
        let _queue = QUEUE.lock();
        KeyboardQueue::clear();
        assert_eq!(KeyboardQueue::take(), None);
    }

    /// A full queue drops rather than wraps: a producer ahead of its reader
    /// loses the newest scancodes, which is the honest answer for a keyboard
    /// nobody is reading, and one an unbounded queue would answer with
    /// exhaustion instead.
    #[test]
    fn a_full_queue_drops() {
        let _queue = QUEUE.lock();
        KeyboardQueue::clear();
        // Sixty-four bytes hold; the sixty-fifth is dropped, and the reads
        // still answer the sixty-four that were kept, in order.
        for _ in 0..64 {
            KeyboardQueue::inject(0x1E);
        }
        KeyboardQueue::inject(0x9E);
        let mut read = 0;
        while KeyboardQueue::take().is_some() {
            read += 1;
        }
        assert_eq!(read, 64);
    }

    // The class an interface-declares device is dispatched by.  Like the HID
    // walk, this runs only on x86_64, where QEMU gives one interface per
    // device, so the boot exercises exactly one shape.  These hold the walk
    // on the layouts the USB specification allows.

    /// A configuration whose descriptors are `body`, prefixed by the 9-byte
    /// configuration descriptor.  bLength of each descriptor is its own.
    fn configuration(body: &[u8]) -> alloc::vec::Vec<u8> {
        let mut v = alloc::vec::Vec::new();
        // bLength=9, bDescriptorType=2, wTotalLength, bNumInterfaces,
        // bConfigurationValue, iConfiguration, bmAttributes, bMaxPower.
        v.extend_from_slice(&[9, 2, 0, 0, 1, 1, 0, 0x80, 0]);
        v.extend_from_slice(body);
        let total = v.len() as u16;
        v[2] = total as u8;
        v[3] = (total >> 8) as u8;
        v
    }

    /// An interface descriptor: bLength=9, type=4, number, alternate,
    /// endpoint count, class, subclass, protocol, iInterface.
    fn interface(number: u8, class: u8, subclass: u8, proto: u8) -> [u8; 9] {
        [9, 4, number, 0, 1, class, subclass, proto, 0]
    }

    #[test]
    fn the_first_interface_names_the_device_class() {
        // A boot keyboard declares class 0 at device level and class 3,
        // subclass 1, protocol 1 at its interface.  The configuration
        // descriptor comes before the interface; a walk that read the first
        // bLength-typed block would mistake it for the interface.
        let config = configuration(&interface(0, 3, 1, 1));
        assert_eq!(config_interface_class(&config), Some((3, 1, 1)));
    }

    #[test]
    fn an_interface_after_a_hid_descriptor_is_still_found() {
        // The HID descriptor has a different type (0x21) and its own length;
        // the walk must step by bLength and not by a fixed stride.
        let hid = [9, 0x21, 0x11, 0x01, 0, 1, 0x22, 0x3F, 0];
        let mut body = alloc::vec::Vec::new();
        body.extend_from_slice(&hid);
        body.extend_from_slice(&interface(0, 3, 1, 2));
        let config = configuration(&body);
        assert_eq!(config_interface_class(&config), Some((3, 1, 2)));
    }

    #[test]
    fn a_second_interface_does_not_replace_the_first() {
        // A composite device's first interface is the one dispatch uses, by
        // this function's own contract.  Hold that against a change that
        // would pick the last or an arbitrary interface instead.
        let mut body = alloc::vec::Vec::new();
        body.extend_from_slice(&interface(0, 3, 1, 1));
        body.extend_from_slice(&interface(1, 8, 6, 0x50));
        let config = configuration(&body);
        assert_eq!(config_interface_class(&config), Some((3, 1, 1)));
    }

    #[test]
    fn no_interface_answers_none() {
        // A configuration with only its own descriptor has no class to
        // dispatch on; the caller then falls back to the device class.
        let config = configuration(&[]);
        assert_eq!(config_interface_class(&config), None);
        assert_eq!(config_interface_class(&[]), None);
    }

    #[test]
    fn a_truncated_interface_cannot_be_read_past() {
        // The interface needs bInterfaceProtocol at offset 7.  A buffer that
        // ends before it must answer None rather than read past the slice.
        // The leading configuration descriptor is 9 bytes, so an interface
        // body of seven bytes leaves offset 7 (bInterfaceProtocol) absent.
        let config = configuration(&[9, 4, 0, 0, 1, 3, 1]);
        assert_eq!(config_interface_class(&config), None);
    }
}
