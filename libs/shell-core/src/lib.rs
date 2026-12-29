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
//! The command table and its handlers, the evaluator that splits lines and
//! runs control flow, and the [`context::Context`] and [`sys::Sys`] boundary
//! between them and a machine.  The trait is what lets a host test drive a
//! command against a fake filesystem.
//!
//! `apps/shell` keeps the line editor's byte source, the serial and console
//! terminal, the `user_abi` implementation of [`sys::Sys`], the `brk` heap and
//! the read-eval-print loop.  The crate boundary separates the reusable core from the binary: the
//! core is what a host can test, the binary is what a boot can run.

#![no_std]

extern crate alloc;

#[cfg(test)]
extern crate std;

pub mod catalog;
pub mod commands;
pub mod context;
pub mod eval;
pub mod glob;
pub mod history;
pub mod language;
pub mod line;
pub mod records;
pub mod sys;

#[cfg(test)]
mod tests;
