//! libs/shell-core/src/lib.rs
//!
//! The shell's language, without the machine.
//!
//! ## What is here and what stays in `apps/shell`
//!
//! A line's syntax, its history, the language state (variables, aliases,
//! positional parameters, expansion, statement splitting and the continuation
//! block), the command catalog and glob matching are values over bytes.  They
//! compile on the host and are tested there without a boot.
//!
//! `apps/shell` keeps the line editor's byte source, the serial terminal, the
//! command handlers that make ring-3 calls, the heap and the read-eval-print
//! loop.  The crate boundary is the one the RFC drew: the core is what a host
//! can test, the binary is what a boot can run.

#![no_std]

#[cfg(test)]
extern crate std;

pub mod catalog;
pub mod glob;
pub mod history;
pub mod language;
pub mod line;
