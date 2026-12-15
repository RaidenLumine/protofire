//! kernel/src/process/diag.rs
//!
//! A program's own per-call diagnostic lines, quieted on its request.
//!
//! ## What is quiet and what is not
//!
//! The console is the kernel's log, and the per-call lines (`opened`,
//! `created directory`, `wrote`, `renamed`, `removed`, `stat'd`, the pipe
//! lines) are the boot's evidence.  A program that is a person's terminal does
//! those calls for a person, and the same lines land between the prompt and
//! the answer; `SetDiagnosticQuiet` is the program's own bit (RFC 0040).
//!
//! The wrapper is per write, not per line: a line is several `write_str` and
//! `write_u32` calls, and every part checks the bit so a quiet program prints
//! nothing rather than a number with its sentence missing.  A program's own
//! `WriteDebug`/`WriteConsole` bytes do not come through here; those are the
//! program's output and its to keep.

/// Whether the running program asked the kernel to keep its lines quiet.
pub(crate) fn quiet() -> bool {
    crate::scheduler::diagnostics_quiet()
}

/// `arch::serial::write_str`, dropped when the running program is quiet.
pub(crate) fn write_str(text: &str) {
    if !quiet() {
        arch::serial::write_str(text);
    }
}

/// `arch::serial::write_u32`, dropped with its line.
pub(crate) fn write_u32(value: u32) {
    if !quiet() {
        arch::serial::write_u32(value);
    }
}

/// `arch::serial::write_hex`, dropped with its line.
pub(crate) fn write_hex(value: u64) {
    if !quiet() {
        arch::serial::write_hex(value);
    }
}
