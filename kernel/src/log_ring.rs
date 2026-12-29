//! kernel/src/log_ring.rs
//!
//! The kernel's log, kept in memory, and the call that reads it back.
//!
//! ## Why a ring of bytes and not a ring of records
//!
//! The log is text and its reader wants text: the call's answer is a byte
//! count and a window into it, so bytes are what the ring holds.  `libs/audit`
//! already has a ring, and it is the wrong shape here rather than a
//! near-miss: its entries are `AuditRecord` values and its consumer drains
//! them, where this reader is positional.  A second record type on one ring
//! would be the coupling refused between the handle mailbox and the
//! signal ring, so the two rings stay apart.
//!
//! ## Why the writer is a sink
//!
//! `arch`'s console is where every line the kernel prints goes, and `arch` is
//! below this crate -- so the machine is handed the function rather than
//! naming it, the same injection the trap sinks and the screen mirror use.
//!
//! The sink is called **once per completed line**, from inside the console's
//! own device write, which means it runs with the console lock held and
//! interrupts masked.  Two consequences, both load-bearing: the ring's lock is
//! narrower than the console's and is taken inside it, never the other way
//! round; and the sink must not print, allocate, or block, because the line it
//! is recording is a line the device has not finished writing.
//!
//! ## Why the ring overwrites
//!
//! A log that stops recording when it is full stops exactly when there is most
//! to record.  The ring overwrites its oldest bytes instead, and the first
//! overwrite of a boot prints one line through the console saying the ring
//! wrapped: a reader that starts at zero after a wrap is reading the middle of
//! a line, and the one line is what turns that into a fact instead of a
//! puzzle.

use sync::Mutex;

/// How many bytes of log the ring keeps.
///
/// **A boot's log is larger than this**, measured: the x86_64 gate's own run
/// writes 76 to 81 kilobytes through the console, so the ring wraps on every
/// boot and the wrap line is the common case rather than the unusual one.  That
/// is not a defect to tune away: the ring is a window on the most recent log, a
/// reader that keeps the size it last read never has to guess, and a bound
/// large enough never to wrap would be a bound chosen to make one line rare
/// rather than to make the window useful.
///
/// A power of two because the wrap arithmetic is then a mask rather than a
/// division, and `RING_BYTES` is the bound the call refuses a longer read
/// against.
pub const RING_BYTES: usize = 64 * 1024;

/// Where a ring's bytes are and how many of them are live.
///
/// A value with methods and one `static` instance of it, the shape
/// [`crate::service::table`] argues for: a boot wants one ring, and a test
/// wants as many rings as it has cases.
pub struct Ring {
    bytes: [u8; RING_BYTES],
    /// Where the next byte goes.
    ///
    /// Once the ring has wrapped this is also the position of the **oldest**
    /// byte, which is what makes the read's start a computation rather than a
    /// stored second index.
    write: usize,
    /// How many bytes are live: the ring's size once it has wrapped.
    length: usize,
    /// Whether the wrap has been announced, so the line prints once.
    announced: bool,
}

impl Default for Ring {
    fn default() -> Self {
        Self::new()
    }
}

impl Ring {
    /// An empty ring.
    pub const fn new() -> Self {
        Self {
            bytes: [0; RING_BYTES],
            write: 0,
            length: 0,
            announced: false,
        }
    }

    /// How many bytes are live.
    pub const fn length(&self) -> usize {
        self.length
    }

    /// Whether this ring has wrapped, which is the fact the announce line
    /// carries.
    pub const fn wrapped(&self) -> bool {
        self.length == RING_BYTES
    }

    /// Whether the wrap has been announced already.
    pub const fn announced(&self) -> bool {
        self.announced
    }

    /// Record the announce, answering whether this call is the one that owes
    /// the line.
    ///
    /// `true` exactly once per ring: the caller prints when it sees `true`,
    /// and a ring that announced on every wrap would fill the log with the
    /// announcement of a log filling up.
    pub fn take_announcement(&mut self) -> bool {
        // A ring that has not wrapped owes no announcement: the flag is the
        // first wrap's, and a caller that asked early would spend it on a
        // ring with nothing to warn about.
        if self.announced || !self.wrapped() {
            return false;
        }
        self.announced = true;
        true
    }

    /// Add one byte, overwriting the oldest when the ring is full.
    pub fn push(&mut self, byte: u8) {
        self.bytes[self.write] = byte;
        self.write = (self.write + 1) & (RING_BYTES - 1);
        if self.length < RING_BYTES {
            self.length += 1;
        }
    }

    /// Add a line's bytes, the sink's whole body.
    pub fn push_line(&mut self, line: &[u8]) {
        for byte in line {
            self.push(*byte);
        }
    }

    /// The live bytes, oldest first.
    ///
    /// Once wrapped the oldest byte sits at `write`, which is where the next
    /// write lands: two runs, and a fresh ring's first run is empty.
    fn as_slices(&self) -> (&[u8], &[u8]) {
        if self.wrapped() {
            let (newest, oldest) = self.bytes.split_at(self.write);
            (oldest, newest)
        } else {
            (&self.bytes[..self.length], &[])
        }
    }

    /// Copy up to `into.len()` live bytes starting at `offset` into `into`,
    /// answering how many were copied.
    ///
    /// An offset at or past the end copies nothing, which is the true answer
    /// for a reader that has read everything rather than an error: the caller
    /// that polls with the size it last read depends on exactly that.
    pub fn read(&self, offset: usize, into: &mut [u8]) -> usize {
        if offset >= self.length {
            return 0;
        }
        let available = self.length - offset;
        let wanted = available.min(into.len());
        let (first, second) = self.as_slices();
        let mut copied = 0usize;
        for (slice, start) in [(first, 0usize), (second, first.len())] {
            if copied == wanted {
                break;
            }
            let from = offset.saturating_sub(start);
            if from >= slice.len() {
                continue;
            }
            let take = (slice.len() - from).min(wanted - copied);
            into[copied..copied + take].copy_from_slice(&slice[from..from + take]);
            copied += take;
        }
        copied
    }
}

/// The one ring this boot has.
static LOG: Mutex<Ring> = Mutex::new(Ring::new());

/// The sink `arch`'s console calls once per completed line.
///
/// Target only, because it is installed into a machine's console and a host
/// build has no console to install it into.  It takes the ring's lock, which
/// the console's own lock already encloses: the two are never taken in the
/// other order, and this one is never held across a print.
#[cfg(target_os = "none")]
pub fn sink(line: &[u8]) {
    // The lock is taken for the push and released **before** the announcement
    // is printed.  Printing inside it would re-enter this sink with the lock
    // already held: the announcement is a console line like any other, the
    // console calls this sink for it, and the second acquisition is on one
    // CPU.  Measured as a boot that stopped mid-log with the ring's lock held.
    let owed = {
        let mut ring = LOG.lock();
        ring.push_line(line);
        ring.take_announcement()
    };
    if owed {
        // Nothing calls `record` for this line: the announcement is about the
        // ring rather than part of the log a reader is reading, and recording
        // it would say the ring had room for one more line than it has.
        arch::serial::write_str("protofire: the kernel log ring wrapped\n");
    }
}

/// The ring's current size, which the call's probe answers.
pub fn length() -> usize {
    LOG.lock().length()
}

/// Copy `into.len()` bytes starting at `offset`, answering how many.
pub fn read(offset: usize, into: &mut [u8]) -> usize {
    LOG.lock().read(offset, into)
}

/// Record a line, for a host test and for the kernel's own self-check.
///
/// The boot's ring is filled by the sink; this is the door a caller with bytes
/// in hand uses, and it is the same push the sink performs.
pub fn record(line: &[u8]) {
    LOG.lock().push_line(line);
}

#[cfg(test)]
mod tests {
    //! The ring's arithmetic, on a host: a size, a positional read, the end of
    //! the log, and the wrap that keeps the newest bytes.

    use super::RING_BYTES;
    use super::Ring;

    /// A line recorded is a line read back at the offset it starts at.
    #[test]
    fn a_line_lands_where_its_offset_says() {
        let mut ring = Ring::new();
        assert_eq!(ring.length(), 0);
        ring.push_line(b"protofire: one\n");
        ring.push_line(b"protofire: two\n");
        assert_eq!(ring.length(), 30);
        let mut first = [0u8; 15];
        assert_eq!(ring.read(0, &mut first), 15);
        assert_eq!(&first, b"protofire: one\n");
        let mut second = [0u8; 15];
        assert_eq!(ring.read(15, &mut second), 15);
        assert_eq!(&second, b"protofire: two\n");
    }

    /// A read past the end copies nothing, and says so with its answer rather
    /// than with an error.
    #[test]
    fn a_read_past_the_end_answers_zero() {
        let mut ring = Ring::new();
        ring.push_line(b"one\n");
        let mut buffer = [0u8; 8];
        assert_eq!(ring.read(4, &mut buffer), 0);
        assert_eq!(ring.read(99, &mut buffer), 0);
    }

    /// A read shorter than what is left copies the window it was given and no
    /// more.
    #[test]
    fn a_short_read_copies_the_window() {
        let mut ring = Ring::new();
        ring.push_line(b"abcdef\n");
        let mut buffer = [0u8; 3];
        assert_eq!(ring.read(1, &mut buffer), 3);
        assert_eq!(&buffer, b"bcd");
    }

    /// The ring wraps, keeps the newest bytes, and still reads them in order
    /// across the seam.
    #[test]
    fn a_full_ring_keeps_the_newest_bytes() {
        let mut ring = Ring::new();
        let filler = alloc::vec![b'x'; RING_BYTES];
        ring.push_line(&filler);
        assert!(ring.wrapped());
        assert_eq!(ring.length(), RING_BYTES);
        // Two lines after the wrap: the oldest bytes are the filler's tail,
        // and the newest are these.
        ring.push_line(b"newest\n");
        assert_eq!(ring.length(), RING_BYTES);
        let mut tail = [0u8; 7];
        let at = ring.length() - 7;
        assert_eq!(ring.read(at, &mut tail), 7);
        assert_eq!(&tail, b"newest\n");
        // Nothing of the first bytes survives: the ring was full before they
        // could be read.
        let mut head = [0u8; 7];
        assert_eq!(ring.read(0, &mut head), 7);
        assert_eq!(&head, b"xxxxxxx");
    }

    /// The announce is owed once, and a ring that never wrapped owes none.
    #[test]
    fn the_wrap_is_announced_once() {
        let mut ring = Ring::new();
        assert!(!ring.wrapped());
        assert!(!ring.take_announcement(), "nothing has wrapped");
        let filler = alloc::vec![b'x'; RING_BYTES];
        ring.push_line(&filler);
        assert!(ring.wrapped());
        assert!(ring.take_announcement(), "the first wrap owes the line");
        assert!(!ring.take_announcement(), "and only the first");
    }

    /// A wrapped ring's read crosses the seam without losing or repeating a
    /// byte: the oldest live byte is at the write position.
    #[test]
    fn a_read_crosses_the_seam() {
        let mut ring = Ring::new();
        // Fill it exactly, then push three bytes so the seam falls inside what
        // is live.
        let filler = alloc::vec![b'a'; RING_BYTES];
        ring.push_line(&filler);
        ring.push_line(b"XYZ");
        // The live window is the last RING_BYTES bytes: ... a a X Y Z.
        let mut window = [0u8; 4];
        let at = ring.length() - 4;
        assert_eq!(ring.read(at, &mut window), 4);
        assert_eq!(&window, b"aXYZ");
        // A read that starts before the seam and ends after it.
        let mut spanning = alloc::vec![0u8; 8];
        let start = ring.length() - 6;
        assert_eq!(ring.read(start, &mut spanning), 6);
        assert_eq!(&spanning[..6], b"aaaXYZ");
    }
}
