//! kernel/src/xhci/hid.rs
//!
//! The interrupt path and the reports it delivers.
//!
//! One `impl XhciController` block of several: Rust lets a type's
//! inherent methods be spread across a module tree, and this file is the
//! slice a reader opens when that is what they came for.  It sees the
//! controller's private fields because a child module may reach its
//! parent's items, which is why the split changed no visibility.

use super::*;

impl XhciController {
    /// Configure a HID interrupt IN endpoint for a slot.
    /// We need the device to be addressed first.
    /// `ep_info` describes the HID interrupt IN endpoint.
    ///
    /// # Safety
    ///
    /// As [`Self::address_device`] -- the slot must be addressed, and `ep_info`
    /// must describe an endpoint of that device.
    pub unsafe fn configure_hid_endpoint(
        &mut self,
        slot_id: u8,
        ep_info: HidEndpointInfo,
    ) -> Result<()> {
        // SAFETY: as above -- the control transfer uses the same rings and
        // slots.
        unsafe {
            if slot_id == 0 {
                return Err(abi::Error::InvalidArgument);
            }
            let idx = slot_id as usize - 1;
            let dev_ctx = self.device_contexts[idx]
                .as_ref()
                .ok_or(abi::Error::InvalidArgument)?;
            let ctx_size = self.context_size as usize;
            let ep_num = (ep_info.endpoint_address & 0x0F) as usize;
            if ep_num == 0 || ep_info.max_packet_size == 0 {
                return Err(abi::Error::InvalidArgument);
            }

            // The doorbell Device Context Index for an IN endpoint N is 2*N+1.
            let dci = 2u32 * ep_num as u32 + 1;
            let ctx_index = dci as usize;

            // Allocate interrupt transfer ring.
            let int_ring = TransferRing::allocate().ok_or(abi::Error::OutOfMemory)?;
            let int_ring_phys = int_ring.phys_addr();

            // Build an Input Context whose endpoint contexts cover the DCI of
            // the interrupt IN endpoint, mirroring configure_bulk_endpoint:
            // copy the slot + EP0 contexts out of the output context, flag
            // every context index 0..=ctx_index as "add", and program the
            // interrupt endpoint context at its DCI offset.
            let n_contexts = (ctx_index + 1).max(2);
            let total_input = (n_contexts + 1) * ctx_size;
            let nframes = total_input.div_ceil(4096);
            let mut ict = DmaBuffer::allocate(nframes).ok_or(abi::Error::OutOfMemory)?;
            ict.as_mut_slice().fill(0);
            let ict_base = ict.as_ptr();

            // ICC: Drop flags = 0 (nothing dropped), Add flags = the slot
            // context (bit 0) plus this endpoint (bit ctx_index).  QEMU's
            // xhci_configure_slot validates `ictl_ctx[0] & 0x3 == 0` and
            // `ictl_ctx[1] & 0x3 == 0x1`, so the add word must set bit 0 and
            // must NOT set bit 1 (EP0).
            {
                let icc = ict_base as *mut u32;
                write_volatile(icc, 0);
                write_volatile(icc.add(1), 0x1 | (1 << ctx_index));
            }

            // Copy slot + EP0 contexts from the output device context.
            let out_ctx_base = dev_ctx.as_ptr();
            {
                core::ptr::copy_nonoverlapping(out_ctx_base, ict_base.add(ctx_size), ctx_size * 2);
            }

            // Interrupt IN endpoint context at the DCI offset.
            let ep_offset = (ctx_index + 1) * ctx_size;
            {
                let ep_ctx = ict_base.add(ep_offset) as *mut u32;
                // Interval at bits 23:16 (QEMU: interval = 1 << (ctx[0]>>16 &
                // 0xff)), encoded from the descriptor's own period rather
                // than copied from it; EP state stays 0 (disabled) until the
                // command runs.
                write_volatile(ep_ctx, endpoint_interval_field(ep_info.interval) << 16);
                // EP type at bits 5:3 (7 = interrupt IN), Max Packet Size at
                // bits 23:16 of DWORD 1.
                let ep_ctrl: u32 = (7 << 3) | ((ep_info.max_packet_size as u32 & 0xFFFF) << 16);
                write_volatile(ep_ctx.add(1), ep_ctrl);

                // TR Dequeue Pointer.
                let tr_dq = int_ring_phys | 1; // DCS=1
                write_volatile(ep_ctx.add(2), tr_dq as u32);
                write_volatile(ep_ctx.add(3), (tr_dq >> 32) as u32);

                // Average TRB Length = the boot-protocol report size.
                write_volatile(ep_ctx.add(4), ep_info.report_len as u32);
            }

            let ict_phys = ict.phys_addr() as u64;
            let trb = Trb::configure_endpoint(ict_phys, slot_id, 0);
            let evt = self.send_command(trb)?;
            let cc = evt.completion_code();
            if cc != cc::SUCCESS {
                crate::usb_log!(
                    "[xhci  ] configure_endpoint failed for slot {}: cc={}",
                    slot_id,
                    cc
                );
                return Err(abi::Error::InvalidArgument);
            }

            self.int_transfer_rings[idx] = Some(int_ring);
            crate::usb_log!(
                "[xhci  ] HID interrupt endpoint configured: slot={} ep_addr={:#04x} mps={} dci={}",
                slot_id,
                ep_info.endpoint_address,
                ep_info.max_packet_size,
                dci
            );
            Ok(())
        }
    }

    /// Arm a non-blocking interrupt-IN read on a HID endpoint.
    ///
    /// Posts a Normal TRB on the slot's interrupt transfer ring and rings
    /// the doorbell, then returns immediately.  The completed report is
    /// drained from the per-device DMA buffer by
    /// [`dispatch_interrupt_transfer_event`] when its Transfer Event
    /// shows up on the event ring.
    pub(super) unsafe fn arm_hid_read(
        &mut self,
        slot_id: u8,
        dci: u32,
        report_len: usize,
        data_phys: u64,
    ) -> Result<()> {
        if slot_id == 0 || report_len == 0 || report_len > 4096 {
            return Err(abi::Error::InvalidArgument);
        }
        // SAFETY: as above.
        unsafe {
            let idx = slot_id as usize - 1;
            let int_ring = self.int_transfer_rings[idx]
                .as_mut()
                .ok_or(abi::Error::InvalidArgument)?;

            // Append the Normal TRB at the ring's next position.  The interrupt
            // ring is persistent and re-armed after every completed report, so
            // rebuilding at slot 0 would strand each re-arm behind the
            // controller's dequeue pointer (which advances past the consumed
            // one-TRB TD).  The position carries the cycle state across a wrap.
            let normal_trb = Trb {
                parameter: data_phys,
                status: (report_len as u32) & TRB_TL_MASK,
                control: trb_control(trb_type::NORMAL, 0) | TRB_IOC,
            };
            // The ring owns its segment, and the position keeps the write
            // inside it.  A ring with no room is a ring whose earlier reads
            // have not completed, which the caller hears as `Busy`.
            int_ring.push(normal_trb)?;

            // Ring the doorbell for the endpoint's DCI.
            // Ring doorbell: doorbell array slot `slot_id`, value = target
            // endpoint DCI.
            write_volatile(self.doorbell_base.add(slot_id as usize), dci);
            Ok(())
        }
    }

    /// Re-arm an interrupt endpoint after a report, giving the report's TRB
    /// back to its ring's room first.
    ///
    /// # Safety
    ///
    /// As [`Self::arm_hid_read`] -- the endpoint is one this controller
    /// configured, and a read of its just completed.
    pub(super) unsafe fn rearm_hid_read(
        &mut self,
        slot_id: u8,
        dci: u32,
        report_len: usize,
        data_phys: u64,
    ) -> Result<()> {
        // SAFETY: the ring belongs to the slot this controller addressed.
        unsafe {
            if slot_id == 0 {
                return Err(abi::Error::InvalidArgument);
            }
            let idx = slot_id as usize - 1;
            if let Some(ring) = self.int_transfer_rings[idx].as_mut() {
                ring.release(1);
            }
            self.arm_hid_read(slot_id, dci, report_len, data_phys)
        }
    }

    /// Deliver a completed keyboard report and re-arm the next read.
    pub(super) unsafe fn deliver_keyboard_report(&mut self, residual: u32) {
        // SAFETY: the report came from this controller's event ring and is
        // delivered to the arch-neutral keyboard layer.
        unsafe {
            if let Some(ep) = self.keyboard_ep {
                if let Some(buf) = self.keyboard_report_buf.as_ref() {
                    let transferred = ep.report_len.saturating_sub(residual as usize);
                    let mut report = [0u8; 8];
                    let len = core::cmp::min(transferred, 8);
                    core::ptr::copy_nonoverlapping(buf.as_ptr(), report.as_mut_ptr(), len);
                    crate::usb_hid::handle_keyboard_report(&report);
                }
                if let Some(buf) = self.keyboard_report_buf.as_ref() {
                    let _ = self.rearm_hid_read(
                        self.keyboard_slot,
                        ep.dci(),
                        ep.report_len,
                        buf.phys_addr() as u64,
                    );
                }
            }
        }
    }

    /// Deliver a completed mouse report and re-arm the next read.
    pub(super) unsafe fn deliver_mouse_report(&mut self, residual: u32) {
        // SAFETY: as above, for the mouse.
        unsafe {
            if let Some(ep) = self.mouse_ep {
                if let Some(buf) = self.mouse_report_buf.as_ref() {
                    let transferred = ep.report_len.saturating_sub(residual as usize);
                    let mut report = [0u8; crate::usb_mouse::MOUSE_REPORT_LEN];
                    let len = core::cmp::min(transferred, report.len());
                    core::ptr::copy_nonoverlapping(buf.as_ptr(), report.as_mut_ptr(), len);
                    crate::usb_hid::handle_mouse_report(&report[..len]);
                }
                if let Some(buf) = self.mouse_report_buf.as_ref() {
                    let _ = self.rearm_hid_read(
                        self.mouse_slot,
                        ep.dci(),
                        ep.report_len,
                        buf.phys_addr() as u64,
                    );
                }
            }
        }
    }
}
