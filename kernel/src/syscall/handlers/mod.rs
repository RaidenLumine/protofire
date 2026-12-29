//! kernel/src/syscall/handlers/mod.rs
//!
//! The calls this boot serves, one file per family of them.
//!
//! ## What a handler is not allowed to assume
//!
//! Every argument is a word from ring 3.  A descriptor is checked against the
//! table, a flag word against the set the ABI defines, an unused argument
//! against zero, and a path against the length a filesystem could accept, each
//! because the caller chose it and none because the kernel did.
//!
//! ## Why it is a directory
//!
//! This file said it served "three filesystem ones, and the three that make the
//! MAC policy configurable" long after it served a hundred and twenty-four
//! calls across eleven families.  A reader looking for how a socket is bound
//! had to find it in a list of every call the kernel answers.  Each file below
//! states what its family is and the arguments its calls share, and `mod.rs`
//! re-exports every handler so `syscall::open` and the rest did not move.
//!
//! A child sees this module's imports because a child module may reach its
//! parent's items, so the split needed no visibility change.

use alloc::sync::Arc;

use abi::Error;
use abi::Result;
use abi::fs as fs_abi;
use abi::memory as memory_abi;
use abi::network as network_abi;
use abi::system as system_abi;
use abi::time as time_abi;
use paging;
use security::mac;
use syscall::SyscallContext;
use syscall::validate_known_flags;
use syscall::validate_zeroed_args;

use super::table::Arguments;
use super::table::Descriptor;
use super::table::Dispatch;
use super::table::SyscallTable;

/// How many numbers the frozen range holds.
///
/// `0..=120` is 121 numbers, which is the range `docs/fmts/syscall-abi.md` says
/// may never be renumbered.  Spelled here rather than read from the ABI because
/// the ABI defines the rule and this is the build reporting it; a test pins the
/// two together.
pub(crate) const FROZEN_SYSCALL_COUNT: usize = 121;

/// Require root (`uid == 0`) for administrative handlers invoked through the
/// syscall table.
///
/// `caller_context` always populates `caller_uid` for running user tasks.
/// When `caller_uid` is `Some(uid)`, only `ROOT_USER_ID` is admitted; when
/// `None` (host unit tests and kernel-internal probes with no running task),
/// the call is admitted only when `identity` is unset or `MAC_TYPE_SYSTEM`.
pub(super) fn require_privileged(context: &SyscallContext) -> Result<()> {
    match context.caller_uid {
        Some(uid) if uid == security::token::ROOT_USER_ID => Ok(()),
        Some(_) => Err(Error::PermissionDenied),
        None => match context.identity {
            None | Some(mac::MAC_TYPE_SYSTEM) => Ok(()),
            Some(_) => Err(Error::PermissionDenied),
        },
    }
}

mod dccp;
mod filesystem;
mod filter;
mod ipsec;
mod memory;
mod mrt;
mod network;
mod policy;
mod system;
mod time;
mod tls;

pub use self::dccp::*;
pub use self::filesystem::*;
pub use self::filter::*;
pub use self::ipsec::*;
pub use self::memory::*;
pub use self::mrt::*;
pub use self::network::*;
pub use self::policy::*;
pub use self::system::*;
pub use self::time::*;
pub use self::tls::*;
