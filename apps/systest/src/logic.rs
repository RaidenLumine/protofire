//! apps/systest/src/logic.rs
//!
//! Case verdict lines and a monotonic work bound that do not need a kernel.
//!
//! The bare-metal program in `main.rs` makes the calls; this module decides
//! how a case reports and when it has run too long.  The line forms are fixed
//! by RFC 0032 and are the same words the load program speaks, so the host
//! matcher reads a system boot with no new vocabulary:
//!
//! ```text
//! protofire: case <name> begin
//! protofire: case <name> pass
//! protofire: case <name> fail <reason>
//! protofire: cases <ran> of <expected> passed
//! ```
//!
//! Each begin and terminal line is built in one buffer and written with one
//! debug call by the caller, so another task cannot interleave a verdict.

/// The reason tokens the gate quotes back without interpreting.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Reason {
    Timeout,
    Answer,
    Fault,
    Cleanup,
}

impl Reason {
    /// The single token written after `fail`.
    pub(crate) fn token(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Answer => "answer",
            Self::Fault => "fault",
            Self::Cleanup => "cleanup",
        }
    }
}

/// Copy a literal and one name into a line buffer, returning the bytes used.
fn compose(buffer: &mut [u8], prefix: &[u8], name: &str, suffix: &[u8]) -> usize {
    let mut at = 0;
    for part in [prefix, name.as_bytes(), suffix] {
        let end = at + part.len();
        buffer[at..end].copy_from_slice(part);
        at = end;
    }
    at
}

/// Build `protofire: case <name> begin`.
pub(crate) fn begin_line(buffer: &mut [u8], name: &str) -> usize {
    compose(buffer, b"protofire: case ", name, b" begin\n")
}

/// Build `protofire: case <name> pass`.
pub(crate) fn pass_line(buffer: &mut [u8], name: &str) -> usize {
    compose(buffer, b"protofire: case ", name, b" pass\n")
}

/// Build `protofire: case <name> fail <reason>`.
pub(crate) fn fail_line(buffer: &mut [u8], name: &str, reason: Reason) -> usize {
    let mut at = compose(buffer, b"protofire: case ", name, b" fail ");
    let token = reason.token().as_bytes();
    buffer[at..at + token.len()].copy_from_slice(token);
    at += token.len();
    buffer[at] = b'\n';
    at + 1
}

/// Write a decimal number into a buffer, returning the bytes used.
fn decimal(buffer: &mut [u8], mut value: usize) -> usize {
    let mut digits = [0u8; 20];
    let mut count = 0;
    if value == 0 {
        digits[0] = b'0';
        count = 1;
    }
    while value > 0 {
        digits[count] = b'0' + (value % 10) as u8;
        value /= 10;
        count += 1;
    }
    for index in 0..count {
        buffer[index] = digits[count - 1 - index];
    }
    count
}

/// Build `protofire: cases <ran> of <expected> passed`.
pub(crate) fn summary_line(buffer: &mut [u8], ran: usize, expected: usize) -> usize {
    let prefix = b"protofire: cases ";
    buffer[..prefix.len()].copy_from_slice(prefix);
    let mut at = prefix.len();
    at += decimal(&mut buffer[at..], ran);
    let middle = b" of ";
    buffer[at..at + middle.len()].copy_from_slice(middle);
    at += middle.len();
    at += decimal(&mut buffer[at..], expected);
    let suffix = b" passed\n";
    buffer[at..at + suffix.len()].copy_from_slice(suffix);
    at + suffix.len()
}

/// A monotonic clock reading, as two words from `CLOCK_MONOTONIC`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Time {
    pub(crate) seconds: usize,
    pub(crate) nanoseconds: usize,
}

impl Time {
    /// Whether `later` is at or past this reading.
    pub(crate) fn reached(self, later: Time) -> bool {
        (later.seconds, later.nanoseconds) >= (self.seconds, self.nanoseconds)
    }

    /// This reading plus `budget_ns` nanoseconds, carrying into seconds.
    pub(crate) fn plus_ns(self, budget_ns: u64) -> Time {
        let budget = budget_ns as usize;
        let seconds = self.seconds + budget / 1_000_000_000;
        let nanoseconds = self.nanoseconds + budget % 1_000_000_000;
        if nanoseconds >= 1_000_000_000 {
            Time {
                seconds: seconds + 1,
                nanoseconds: nanoseconds - 1_000_000_000,
            }
        } else {
            Time {
                seconds,
                nanoseconds,
            }
        }
    }
}

/// Why a case's bounded loop stopped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Stop {
    /// The iteration count was reached; the case now judges its answer.
    Done,
    /// The monotonic deadline passed before the count; the case timed out.
    Timeout,
}

/// A case's loop bound and monotonic deadline, decided before the case runs.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Budget {
    pub(crate) iterations: usize,
    deadline: Time,
}

impl Budget {
    pub(crate) fn new(start: Time, iterations: usize, budget_ns: u64) -> Self {
        Self {
            iterations,
            deadline: start.plus_ns(budget_ns),
        }
    }

    /// Why the loop should stop, or `None` while it may continue.
    pub(crate) fn stop(self, done: usize, now: Time) -> Option<Stop> {
        if done >= self.iterations {
            return Some(Stop::Done);
        }
        if self.deadline.reached(now) {
            return Some(Stop::Timeout);
        }
        None
    }

    /// Whether the monotonic deadline has passed, for a case that is one
    /// bounded step rather than a loop.
    pub(crate) fn expired(self, now: Time) -> bool {
        self.deadline.reached(now)
    }
}

#[cfg(test)]
mod tests {
    use super::Budget;
    use super::Reason;
    use super::Stop;
    use super::Time;
    use super::begin_line;
    use super::fail_line;
    use super::pass_line;
    use super::summary_line;

    fn text(bytes: &[u8]) -> &str {
        core::str::from_utf8(bytes).unwrap()
    }

    #[test]
    fn begin_and_pass_lines_are_exact() {
        let mut buffer = [0u8; 64];
        let n = begin_line(&mut buffer, "process-lifecycle");
        assert_eq!(
            text(&buffer[..n]),
            "protofire: case process-lifecycle begin\n"
        );
        let n = pass_line(&mut buffer, "process-lifecycle");
        assert_eq!(
            text(&buffer[..n]),
            "protofire: case process-lifecycle pass\n"
        );
    }

    #[test]
    fn every_fail_reason_renders_its_token() {
        for (reason, token) in [
            (Reason::Timeout, "timeout"),
            (Reason::Answer, "answer"),
            (Reason::Fault, "fault"),
            (Reason::Cleanup, "cleanup"),
        ] {
            let mut buffer = [0u8; 64];
            let n = fail_line(&mut buffer, "file-roundtrip", reason);
            assert_eq!(
                text(&buffer[..n]),
                format!("protofire: case file-roundtrip fail {token}\n")
            );
        }
    }

    #[test]
    fn summary_line_counts_the_cases() {
        let mut buffer = [0u8; 64];
        let n = summary_line(&mut buffer, 5, 6);
        assert_eq!(text(&buffer[..n]), "protofire: cases 5 of 6 passed\n");
    }

    #[test]
    fn the_count_ends_before_the_deadline_and_the_deadline_ends_a_loop() {
        let start = Time {
            seconds: 1,
            nanoseconds: 500_000_000,
        };
        let budget = Budget::new(start, 4, 1_000_000_000);
        let deadline = start.plus_ns(1_000_000_000);
        assert_eq!(budget.stop(4, start), Some(Stop::Done));
        assert_eq!(budget.stop(1, deadline), Some(Stop::Timeout));
        assert_eq!(budget.stop(1, start), None);
        assert!(budget.expired(deadline));
        assert!(!budget.expired(start));
    }
}
