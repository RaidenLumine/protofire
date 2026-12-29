//! kernel/src/process/gpu.rs
//!
//! The GPU calls: what the display device is, and the 3D work this build
//! cannot do.
//!
//! ## What this family serves
//!
//! Two of nine.  `GpuDeviceInfo` answers the display the device gave: its
//! width, its height and whether it is on, which is the mode the scanout is
//! already using.  `GpuSetScanout` puts the display back in place, which is the
//! driver's own `present`.  Both are real because the virtio-gpu driver is
//! real: the boot brings it up and paints through it.
//!
//! ## What is refused, and why
//!
//! The other seven are 3D: a VIRGL context, a resource, a transfer, a submit.
//! This kernel's display driver speaks **2D** commands only, and a
//! `GpuCtxCreate` that answered a context id would be a caller holding a number
//! for a context nothing created.  Each refusal is by name so a caller that
//! wanted 3D learns that this build has none rather than receiving a success it
//! cannot use.
//!
//! ## Why the info record is four words
//!
//! Width, height, the scanout's enabled bit, and the format, which is the one
//! the driver paints in.  A record that carried a driver name would be a string
//! a caller could not size; the four numbers are what a caller branches on.

use abi::Error;
use syscall::SyscallNumber;

use arch::CallOutcome;

/// The info record's four words.
const GPU_INFO_WORDS: usize = 4;

/// Serve the GPU family, or answer `None` for another number.
pub(crate) fn serve_gpu(
    call: arch::CallFrame,
    frame: &mut arch::Context,
    number: usize,
    caller: Option<u32>,
) -> Option<CallOutcome> {
    let _ = frame;
    let _ = caller;
    if number == SyscallNumber::GpuDeviceInfo as usize {
        return Some(device_info(call));
    }
    if number == SyscallNumber::GpuSetScanout as usize {
        return Some(set_scanout());
    }
    if number == SyscallNumber::GpuCtxCreate as usize
        || number == SyscallNumber::GpuCtxDestroy as usize
        || number == SyscallNumber::GpuResCreate3d as usize
        || number == SyscallNumber::GpuResUnref as usize
        || number == SyscallNumber::GpuSubmit3d as usize
        || number == SyscallNumber::GpuTransferToHost3d as usize
        || number == SyscallNumber::GpuTransferFromHost3d as usize
    {
        // The driver speaks 2D commands.  A context id or a resource id
        // answered here would be a number for something nothing made.
        return Some(CallOutcome::Return(abi::syscall::encode_error(
            Error::NotImplemented,
        )));
    }
    None
}

/// Serve `GpuDeviceInfo(record, length)`: the display's size and state.
///
/// A machine with no display device answers `NotFound`, which is the honest
/// answer for "there is no GPU here" and different from an error inside one.
fn device_info(call: arch::CallFrame) -> CallOutcome {
    let buffer = call.arguments[0];
    let length = call.arguments[1];
    let needed = GPU_INFO_WORDS * core::mem::size_of::<usize>();
    if length < needed {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    if !crate::process::prepare_user_write(buffer, needed) {
        return CallOutcome::Return(abi::syscall::encode_error(Error::InvalidArgument));
    }
    let Some(device) = crate::virtio_gpu::device() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotFound));
    };
    let mode = device.mode();
    let words: [usize; GPU_INFO_WORDS] = [
        mode.width as usize,
        mode.height as usize,
        usize::from(mode.enabled),
        // The format the driver paints in, which is the one its 2D path
        // writes and the one a caller reading pixels needs.
        1,
    ];
    // SAFETY: the range was admitted writable above for `needed` bytes, which
    // is exactly these four words.
    let destination = unsafe { core::slice::from_raw_parts_mut(buffer as *mut u8, needed) };
    for (index, word) in words.iter().enumerate() {
        let at = index * core::mem::size_of::<usize>();
        destination[at..at + core::mem::size_of::<usize>()].copy_from_slice(&word.to_le_bytes());
    }
    arch::serial::write_str("protofire: answered the display mode\n");
    CallOutcome::Return(0)
}

/// Serve `GpuSetScanout()`: put the display back on the device.
///
/// The driver's own present, which is the same call the boot's paint path
/// makes.  A machine with no device answers `NotFound` for the reason
/// `GpuDeviceInfo` gives.
fn set_scanout() -> CallOutcome {
    if !crate::process::privileged() {
        return CallOutcome::Return(abi::syscall::encode_error(Error::PermissionDenied));
    }
    let Some(device) = crate::virtio_gpu::device() else {
        return CallOutcome::Return(abi::syscall::encode_error(Error::NotFound));
    };
    device.paint();
    match device.present() {
        Ok(()) => {
            arch::serial::write_str("protofire: presented the scanout\n");
            CallOutcome::Return(0)
        }
        Err(_) => CallOutcome::Return(abi::syscall::encode_error(Error::DeviceError)),
    }
}
