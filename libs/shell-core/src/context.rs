//! libs/shell-core/src/context.rs
//!
//! What one command is handed: the machine, its input, its output and the
//! history it may read.
//!
//! ## Why the context carries no working directory
//!
//! A shell in this tree does not keep its own `cwd`.  `cd` calls
//! `SetCurrentDir` and the kernel resolves every relative path against the
//! task's directory, so a command that called `GetCurrentDir` would be asking
//! the one place that already owns the answer.  The same holds for the
//! process environment: `env` asks the kernel, `export` writes the language
//! state this crate owns.
//!
//! ## Why one mutable history
//!
//! `history` prints the lines the shell ran, and `source` runs lines that are
//! recorded like typed ones.  One borrow of the history into the top-level
//! context reaches every nested command; a child context reborrows it rather
//! than copying it.

use crate::history::History;
use crate::records::RecordBus;
use crate::sys::Output;
use crate::sys::Sys;

/// What a command may touch.
pub struct Context<'a> {
    /// The machine behind `user_abi` or a host test's fake.
    pub sys: &'a dyn Sys,
    /// The lines the shell has run.
    pub history: &'a mut History,
    /// The line's open input descriptor, when it named `<` or a pipe.
    pub input: Option<usize>,
    /// Where this command's bytes go.
    pub output: Output,
    /// The structured channel a pipe carries beside its bytes.
    pub records: &'a mut RecordBus,
}

impl<'a> Context<'a> {
    /// Write bytes to this context's output.
    pub fn out(&self, bytes: &[u8]) {
        self.sys.write(self.output, bytes);
    }

    /// Write a number as decimal to this context's output.
    pub fn write_u32(&self, value: u32) {
        let mut digits = [0u8; 10];
        let mut at = digits.len();
        let mut value = value;
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.out(&digits[at..]);
    }

    /// Write a 64-bit number as decimal, for values like epoch seconds that
    /// do not fit a `u32`.
    pub fn write_u64(&self, value: u64) {
        let mut digits = [0u8; 20];
        let mut at = digits.len();
        let mut value = value;
        loop {
            at -= 1;
            digits[at] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.out(&digits[at..]);
    }

    /// A child context for one command of a line: the same machine and
    /// history, a different input and output.
    pub fn child<'b>(&'b mut self, input: Option<usize>, output: Output) -> Context<'b> {
        Context {
            sys: self.sys,
            history: &mut *self.history,
            input,
            output,
            records: &mut *self.records,
        }
    }
}
