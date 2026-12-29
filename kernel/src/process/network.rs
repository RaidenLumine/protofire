//! kernel/src/process/network.rs
//!
//! The network calls: sockets, the filters, multicast forwarding, IPsec, DCCP,
//! TLS, and the trust anchors.
//!
//! One family of `serve`'s branches, moved out so the dispatcher reads as a
//! list of families.  `None` means this family does not serve `number` and
//! `serve` tries the next one; `Some(outcome)` is the call's answer and ends
//! the dispatch.

use super::BOUNCE_MAX;
use super::NAME_MAX;
use super::bounce_buffer;
use super::copy_to_user;
use super::copy_user_name;
use super::receive_datagram_answer;
use super::through_registry;
use super::through_registry_read;
use super::write_ipv4_word;

mod info;
mod names;
mod options;
mod protocols;
mod sockets;

/// Dispatch one network call, trying each family in the order the ABI gives
/// them.  A family answers with `Some`; `None` hands the number to the next.
pub(crate) fn serve_network(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    let _ = (&call, &*frame, number, caller);
    if let Some(outcome) = options::serve_options(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = names::serve_names(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = protocols::serve_protocols(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = info::serve_info(call, frame, number, caller) {
        return Some(outcome);
    }
    if let Some(outcome) = sockets::serve_sockets(call, frame, number, caller) {
        return Some(outcome);
    }
    None
}
