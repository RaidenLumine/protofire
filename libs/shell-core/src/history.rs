//! libs/shell-core/src/history.rs
//!
//! The lines a shell has run, and the two keys that walk them.
//!
//! ## Why this is a module
//!
//! The walk is arithmetic over an array, and arithmetic is testable without a
//! boot: which line `up` names after two submits and one recall is a fact about
//! the indices and not about a keyboard.  The machine work -- which scancode is
//! which arrow -- stays beside the layout table, where every other key's
//! meaning lives.
//!
//! ## The shape
//!
//! The lines sit in a fixed array, oldest first, and a full array drops its
//! oldest by copying the rest down.  Eight lines of 96 bytes is 768, which is
//! why there is no ring and no wrap: a ring's cursor arithmetic buys nothing at
//! eight entries and costs the walk a second index to get wrong.  A submit
//! records the line unless it is the same bytes as the newest one, because a
//! recall-and-resubmit would otherwise queue one line twice and make `up` name
//! it twice for one typing.
//!
//! ## What editing is here
//!
//! A recall puts the line's bytes in the buffer and the walk's position at it;
//! what happens next is the line editor's, which is backspace, more typing, and
//! the kill.  There is no cursor and no insert, because the console is an
//! append-only log: a character placed mid-line would have to redraw the rest
//! of it, and a log cannot redraw.  `up` and `down` are the editing this
//! console can show.

/// How many bytes one remembered line may hold, which is the line buffer's own
/// bound.
pub const LINE_BYTES: usize = 96;

/// How many lines the history holds.
pub const LINES_MAX: usize = 8;

/// The lines this shell has submitted, oldest first.
pub struct History {
    lines: [[u8; LINE_BYTES]; LINES_MAX],
    lengths: [usize; LINES_MAX],
    count: usize,
    /// Where a walk is: `count` when nothing is recalled, and the index of the
    /// line on screen once `up` has named one.
    at: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            lines: [[0; LINE_BYTES]; LINES_MAX],
            lengths: [0; LINES_MAX],
            count: 0,
            at: 0,
        }
    }
}

impl History {
    /// An empty history, at the prompt.
    pub fn new() -> Self {
        Self::default()
    }

    /// Record a submitted line, and put the walk back at the prompt.
    ///
    /// An empty line is not a line anybody ran, and the newest line recorded
    /// again is one recall away already: both are ignored, which is what keeps
    /// `up` naming one line for one typing.
    pub fn remember(&mut self, line: &[u8]) {
        if line.is_empty() {
            return;
        }
        if self.count > 0 {
            let newest = self.lengths[self.count - 1];
            if newest == line.len() && &self.lines[self.count - 1][..newest] == line {
                self.at = self.count;
                return;
            }
        }
        if self.count == LINES_MAX {
            // The oldest goes, and the rest shift down: a copy of at most
            // seven lines of 96 bytes, and no cursor to keep honest.
            self.lines.copy_within(1.., 0);
            self.lengths.copy_within(1.., 0);
            self.count -= 1;
        }
        self.lines[self.count][..line.len()].copy_from_slice(line);
        self.lengths[self.count] = line.len();
        self.count += 1;
        self.at = self.count;
    }

    /// The line before the one on screen, copied into `line`, answering its
    /// length.
    ///
    /// At the prompt this is the newest line; in a walk it is the one above.
    /// An empty history has nothing to name, and the walk does not move.
    pub fn older(&mut self, line: &mut [u8]) -> usize {
        if self.count == 0 {
            return 0;
        }
        if self.at > 0 {
            self.at -= 1;
        }
        self.recall(line)
    }

    /// The line after the one on screen, copied into `line`, answering its
    /// length.
    ///
    /// Past the newest line the answer is zero and the walk stays there: `down`
    /// at the prompt is the prompt's own emptiness, which is what a shell that
    /// walked off the end of its history shows.
    pub fn newer(&mut self, line: &mut [u8]) -> usize {
        if self.at >= self.count {
            return 0;
        }
        self.at += 1;
        if self.at == self.count {
            return 0;
        }
        self.recall(line)
    }

    /// How many lines the history holds.
    pub fn count(&self) -> usize {
        self.count
    }

    /// The line at `index`, oldest first.
    pub fn line(&self, index: usize) -> Option<&[u8]> {
        if index < self.count {
            Some(&self.lines[index][..self.lengths[index]])
        } else {
            None
        }
    }

    /// Copy the line the walk is at into `line`, answering its length.
    fn recall(&self, line: &mut [u8]) -> usize {
        let length = self.lengths[self.at];
        line[..length].copy_from_slice(&self.lines[self.at][..length]);
        length
    }
}

#[cfg(test)]
mod tests {
    use std::prelude::v1::*;

    use super::History;
    use super::LINE_BYTES;
    use super::LINES_MAX;

    /// A fresh history and a buffer for its answers.
    fn pair() -> (History, [u8; LINE_BYTES]) {
        (History::new(), [0u8; LINE_BYTES])
    }

    /// The bytes `up` put in the buffer, as text.
    fn older_of(history: &mut History, buffer: &mut [u8; LINE_BYTES]) -> String {
        let length = history.older(buffer);
        String::from_utf8(buffer[..length].to_vec()).expect("ascii in, ascii out")
    }

    /// The bytes `down` put in the buffer, as text.
    fn newer_of(history: &mut History, buffer: &mut [u8; LINE_BYTES]) -> String {
        let length = history.newer(buffer);
        String::from_utf8(buffer[..length].to_vec()).expect("ascii in, ascii out")
    }

    /// `up` names the last line submitted, and `down` comes back to nothing.
    #[test]
    fn up_names_the_last_line_and_down_returns_to_the_prompt() {
        let (mut history, mut buffer) = pair();
        history.remember(b"echo one");
        history.remember(b"pwd");
        assert_eq!(older_of(&mut history, &mut buffer), "pwd");
        assert_eq!(older_of(&mut history, &mut buffer), "echo one");
        // Past the oldest line the walk stays: there is nothing above it.
        assert_eq!(older_of(&mut history, &mut buffer), "echo one");
        assert_eq!(newer_of(&mut history, &mut buffer), "pwd");
        // And past the newest, the prompt's own emptiness.
        assert_eq!(newer_of(&mut history, &mut buffer), "");
    }

    /// A submit puts the walk back at the prompt, so a recall after one names
    /// the line just submitted and not the one a walk had left off at.
    #[test]
    fn a_submit_puts_the_walk_back_at_the_prompt() {
        let (mut history, mut buffer) = pair();
        history.remember(b"echo one");
        history.remember(b"pwd");
        assert_eq!(older_of(&mut history, &mut buffer), "pwd");
        // Submit something else, as `ret` would.
        history.remember(b"ls /tmp");
        assert_eq!(older_of(&mut history, &mut buffer), "ls /tmp");
    }

    /// The newest line submitted again is not recorded twice.
    ///
    /// Recall and resubmit is the ordinary way history is used, and a history
    /// that queued the same bytes twice would make `up` name one line for one
    /// typing.
    #[test]
    fn the_newest_line_submitted_again_is_not_recorded_twice() {
        let (mut history, mut buffer) = pair();
        history.remember(b"echo one");
        history.remember(b"echo one");
        assert_eq!(older_of(&mut history, &mut buffer), "echo one");
        assert_eq!(older_of(&mut history, &mut buffer), "echo one");
    }

    /// An empty line is not a line anybody ran.
    #[test]
    fn an_empty_line_is_not_recorded() {
        let (mut history, mut buffer) = pair();
        history.remember(b"");
        assert_eq!(older_of(&mut history, &mut buffer), "");
    }

    /// A full history drops its oldest, and the walk follows the lines it
    /// still has.
    #[test]
    fn a_full_history_drops_its_oldest() {
        let (mut history, mut buffer) = pair();
        for number in 0..LINES_MAX + 1 {
            history.remember(format!("line {number}").as_bytes());
        }
        // `line 0` went; the newest is `line 8`, and walking to the oldest
        // names `line 1`.
        assert_eq!(older_of(&mut history, &mut buffer), "line 8");
        let mut last = String::new();
        loop {
            let this = older_of(&mut history, &mut buffer);
            if this == last {
                break;
            }
            last = this;
        }
        assert_eq!(last, "line 1");
    }

    /// A recall puts the line's bytes in the buffer, where the editor's own
    /// backspace and typing reach them.
    #[test]
    fn a_recall_puts_its_bytes_where_the_editor_works() {
        let (mut history, mut buffer) = pair();
        history.remember(b"echo one");
        let length = history.older(&mut buffer);
        // The editor truncates, as backspace does: three bytes off leaves the
        // command and its space, which is a line a ret would run.
        let edited = &buffer[..length - 3];
        // And the submit records the edited line, which is what makes the
        // history the lines that ran and not the lines that were typed once.
        history.remember(edited);
        assert_eq!(older_of(&mut history, &mut buffer), "echo ");
    }
}
