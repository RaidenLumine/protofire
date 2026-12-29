//! kernel/src/process/io/stream_reads.rs
//!
//! The last stream read, tried only after every other read family has declined
//! the number.
//!
//! One slice of `serve_io`: `None` means this family does not serve the
//! number and the dispatcher tries the next one.

use super::BOUNCE_MAX;
use super::bounce_buffer;
use super::copy_to_user;

pub(super) fn serve_stream_reads(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<arch::CallOutcome> {
    use arch::CallOutcome;
    use syscall::SyscallNumber;
    let _ = (&call, &*frame, number, caller);
    // A read from a stream: the bytes the peer sent that this side has not
    // taken, or a park until some arrive.  The park is the pipe reader's
    // and the datagram receiver's shape, with the same re-check under the
    // scheduler's lock; the card's ring is drained first, so a frame the
    // card is holding is bytes in the stream's inbox rather than a wait
    // that answers nothing.
    //
    // End of file is the read that answers zero, and it comes from a stream
    // whose connection is gone, which an orderly close's last
    // acknowledgement leaves behind.  A read that never answered zero would
    // be a reader parked on a writer that said it was done.
    if number == SyscallNumber::Read as usize
        && crate::syscall::tcp_stream_for(call.arguments[0], caller).is_some()
    {
        // The slots a file read takes, because a stream is a descriptor the
        // same wrapper packs the same way: `a1` the offset, `a2` the buffer,
        // `a3` its length.  A stream has no position to seek, so the offset
        // slot is refused unless it is the read-from-here sentinel, an
        // explicit offset on a stream would be a position neither side
        // tracks.
        let descriptor = call.arguments[0];
        let offset = call.arguments[1];
        let buffer = call.arguments[2];
        let length = call.arguments[3];
        if offset != crate::syscall::READ_OFFSET_CURRENT
            || !crate::process::prepare_user_write(buffer, length)
        {
            return Some(CallOutcome::Return(abi::syscall::encode_error(
                abi::Error::InvalidArgument,
            )));
        }
        let stream = match crate::syscall::table::tcp_stream_with_rights(
            descriptor,
            caller,
            rights::HANDLE_RIGHT_READ,
        ) {
            Ok(stream) => stream,
            Err(abi::Error::PermissionDenied) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::PermissionDenied,
                )));
            }
            Err(_) => {
                return Some(CallOutcome::Return(abi::syscall::encode_error(
                    abi::Error::InvalidArgument,
                )));
            }
        };
        let mut bytes = match bounce_buffer(length, BOUNCE_MAX) {
            Ok(bytes) => bytes,
            Err(error) => return Some(CallOutcome::Return(abi::syscall::encode_error(error))),
        };

        crate::net::pump();
        let mut answer = crate::net::tcp_read(stream, &mut bytes);
        if answer == Ok(None) {
            match crate::scheduler::block_unless(frame, || {
                match crate::net::tcp_read(stream, &mut bytes) {
                    Ok(None) => None,
                    other => Some(other),
                }
            }) {
                Some(retried) => answer = retried,
                None => {
                    crate::process::diag::write_str("protofire: a program blocks on a stream\n");
                    if !crate::scheduler::has_selectable() {
                        crate::scheduler::idle_until_woken();
                    }
                    return Some(crate::scheduler::switch_without_saving(frame));
                }
            }
        }
        return Some(match answer {
            Ok(Some(count)) => {
                copy_to_user(buffer, &bytes[..count]);
                crate::process::diag::write_str("protofire: process ");
                crate::process::diag::write_u32(crate::scheduler::current_pid().unwrap_or(0));
                crate::process::diag::write_str(" read ");
                crate::process::diag::write_u32(count as u32);
                crate::process::diag::write_str(" byte(s) from a stream\n");
                CallOutcome::Return(count)
            }
            Ok(None) => CallOutcome::Return(0),
            Err(error) => CallOutcome::Return(abi::syscall::encode_error(error)),
        });
    }

    None
}
