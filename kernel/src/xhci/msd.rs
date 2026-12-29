//! kernel/src/xhci/msd.rs
//!
//! Bulk-Only Transport for mass storage.
//!
//! One `impl XhciController` block of several: Rust lets a type's
//! inherent methods be spread across a module tree, and this file is the
//! slice a reader opens when that is what they came for.  It sees the
//! controller's private fields because a child module may reach its
//! parent's items, which is why the split changed no visibility.

use super::*;

impl XhciController {
    /// Probe a mass storage device at the given slot: read config
    /// descriptor, find bulk endpoints, configure them, and
    /// initialise the MSC driver.
    ///
    /// # Safety
    ///
    /// As above -- the controller is the one whose slot was just addressed, and
    /// it registers the endpoints it finds with the global MSD registry.
    pub unsafe fn init_msd(&mut self, slot_id: u8) -> abi::Result<()> {
        // SAFETY: the MSD initialisation talks to the same controller whose
        // slot was just addressed.
        unsafe {
            use crate::usb_msd::MsdBulkEndpoints;
            use crate::usb_msd::USB_CLASS_MSC;
            use crate::usb_msd::USB_PROTOCOL_BOT;
            use crate::usb_msd::USB_SUBCLASS_SCSI;
            use crate::usb_msd::{self};

            let config_buf = self.read_config_descriptor(slot_id)?;

            // Parse configuration descriptor to find MSD interface bulk
            // endpoints. USB descriptor types: 2=CONFIGURATION, 4=INTERFACE,
            // 5=ENDPOINT
            let mut ep_in_addr = 0u8;
            let mut ep_out_addr = 0u8;
            let mut mps = 512u16;
            let mut config_val = 0u8;
            let mut found = false;

            let mut i = 0usize;
            while i + 1 < config_buf.len() {
                let dlen = config_buf[i] as usize;
                if dlen < 2 {
                    break;
                }
                let dtype = config_buf[i + 1];
                if dtype == 2 && i + 3 < config_buf.len() {
                    // CONFIGURATION descriptor: bConfigurationValue at offset 3
                    config_val = config_buf[i + 3];
                } else if dtype == 4 && i + 7 < config_buf.len() {
                    // INTERFACE descriptor
                    let if_class = config_buf[i + 5];
                    let if_sub = config_buf[i + 6];
                    let if_proto = config_buf[i + 7];
                    let num_eps = config_buf[i + 4];
                    if (if_class == USB_CLASS_MSC
                        && if_sub == USB_SUBCLASS_SCSI
                        && if_proto == USB_PROTOCOL_BOT)
                        || (if_class == USB_CLASS_MSC && num_eps >= 2)
                    {
                        // Scan this interface's endpoints.  Walk forward past
                        // interleaved non-endpoint descriptors (QEMU's
                        // usb-storage places a vendor 0x30 descriptor between
                        // the bulk IN and OUT endpoints), stopping after
                        // `num_eps` endpoints or at the next interface/config
                        // boundary.
                        let mut pos = i + dlen;
                        let mut eps_seen = 0usize;
                        while eps_seen < num_eps as usize && pos + 6 < config_buf.len() {
                            let dlen = config_buf[pos] as usize;
                            if dlen < 2 || pos + dlen > config_buf.len() {
                                break;
                            }
                            let dtype = config_buf[pos + 1];
                            if dtype == 5 {
                                // ENDPOINT descriptor
                                let ea = config_buf[pos + 2];
                                let attr = config_buf[pos + 3];
                                let psz =
                                    u16::from_le_bytes([config_buf[pos + 4], config_buf[pos + 5]]);
                                if attr & 3 == 2 {
                                    // bulk transfer
                                    if (ea & 0x80) != 0 {
                                        ep_in_addr = ea;
                                    } else {
                                        ep_out_addr = ea;
                                    }
                                    mps = psz;
                                }
                                eps_seen += 1;
                            } else if dtype == 4 || dtype == 2 {
                                // Next interface/configuration descriptor.
                                break;
                            }
                            pos += dlen;
                        }
                        if ep_in_addr != 0 && ep_out_addr != 0 && mps > 0 {
                            found = true;
                        }
                        break;
                    }
                }
                i += dlen;
            }

            if !found {
                crate::usb_log!("[xhci  ] msd: no bulk endpoints at slot {}", slot_id);
                return Err(abi::Error::NotFound);
            }

            // Configure bulk endpoints.
            self.configure_bulk_endpoint(slot_id, ep_out_addr, mps, false)?;
            self.configure_bulk_endpoint(slot_id, ep_in_addr, mps, true)?;

            // Set configuration.
            let setup_cfg = SetupPacket::set_configuration(config_val);
            let mut dummy = [];
            self.control_transfer(slot_id, &setup_cfg, &mut dummy, false)?;

            // Register with the MSD driver.
            let endpoints = MsdBulkEndpoints {
                slot_id,
                ep_out_addr,
                ep_in_addr,
                max_packet_size: mps,
            };
            // Registration only: the SCSI geometry probe is deferred until
            // the controller is published to the global registry, because
            // bot_transfer reaches it through `with_controller`.
            usb_msd::register_msd(endpoints);
            Ok(())
        }
    }

    /// Configure a bulk endpoint for a USB device (second part).
    /// `direction_in`: true for IN, false for OUT.
    ///
    /// # Safety
    ///
    /// As above -- the endpoint belongs to a slot this controller configured.
    pub unsafe fn configure_bulk_endpoint(
        &mut self,
        slot_id: u8,
        ep_addr: u8,
        max_packet_size: u16,
        direction_in: bool,
    ) -> Result<()> {
        // SAFETY: as above -- the transfer targets an endpoint of a slot this
        // controller configured.
        unsafe {
            if slot_id == 0 {
                return Err(abi::Error::InvalidArgument);
            }
            let idx = slot_id as usize - 1;
            let dev_ctx = self.device_contexts[idx]
                .as_ref()
                .ok_or(abi::Error::InvalidArgument)?;
            let ctx_size = self.context_size as usize;
            let ep_num = (ep_addr & 0x0F) as usize;
            if ep_num == 0 || max_packet_size == 0 {
                return Err(abi::Error::InvalidArgument);
            }

            let bulk_ring = TransferRing::allocate().ok_or(abi::Error::OutOfMemory)?;
            let bulk_ring_phys = bulk_ring.phys_addr();

            let dci = if direction_in {
                2u32 * ep_num as u32 + 1
            } else {
                2u32 * ep_num as u32
            };
            let ctx_index = dci as usize;
            let n_contexts = (ctx_index + 1).max(2);
            let total_input = (n_contexts + 1) * ctx_size;
            let nframes = total_input.div_ceil(4096);
            let mut ict = DmaBuffer::allocate(nframes).ok_or(abi::Error::OutOfMemory)?;
            ict.as_mut_slice().fill(0);
            let ict_base = ict.as_ptr();

            // ICC: Drop flags = 0 (nothing dropped), Add flags = the slot
            // context (bit 0) plus this endpoint (bit ctx_index).  Same
            // QEMU validation as configure_hid_endpoint.
            {
                let icc = ict_base as *mut u32;
                write_volatile(icc, 0);
                write_volatile(icc.add(1), 0x1 | (1 << ctx_index));
            }

            // Copy slot + EP0 contexts from output.
            let out_ctx_base = dev_ctx.as_ptr();
            {
                core::ptr::copy_nonoverlapping(out_ctx_base, ict_base.add(ctx_size), ctx_size * 2);
            }

            // Set up the bulk endpoint context at the correct DCI offset.
            let ep_offset = (ctx_index + 1) * ctx_size;
            {
                let ep_ctx = ict_base.add(ep_offset) as *mut u32;
                write_volatile(ep_ctx, 0);
                // EP type at bits 5:3 (6 = bulk IN, 2 = bulk OUT), Max Packet
                // Size at bits 23:16 of DWORD 1.
                let ep_type: u32 = if direction_in { 6 } else { 2 };
                let ep_ctrl: u32 = (ep_type << 3) | ((max_packet_size as u32 & 0xFFFF) << 16);
                write_volatile(ep_ctx.add(1), ep_ctrl);
                let tr_dq = bulk_ring_phys | 1; // DCS=1
                write_volatile(ep_ctx.add(2), tr_dq as u32);
                write_volatile(ep_ctx.add(3), (tr_dq >> 32) as u32);
                write_volatile(ep_ctx.add(4), max_packet_size as u32);
            }

            let ict_phys = ict.phys_addr() as u64;
            let trb = Trb::configure_endpoint(ict_phys, slot_id, 0);
            let evt = self.send_command(trb)?;
            let cc = evt.completion_code();
            if cc != cc::SUCCESS {
                crate::usb_log!(
                    "[xhci  ] configure_bulk_endpoint failed slot={} ep={:#04x} cc={}",
                    slot_id,
                    ep_addr,
                    cc
                );
                return Err(abi::Error::InvalidArgument);
            }

            if direction_in {
                self.bulk_in_rings[idx] = Some(bulk_ring);
            } else {
                self.bulk_out_rings[idx] = Some(bulk_ring);
            }
            crate::usb_log!(
                "[xhci  ] bulk {} endpoint configured: slot={} ep={:#04x} mps={}",
                if direction_in { "IN" } else { "OUT" },
                slot_id,
                ep_addr,
                max_packet_size
            );
            Ok(())
        }
    }

    /// Submit a Normal TRB on a bulk ring and wait for completion.
    unsafe fn submit_bulk_trb(
        &mut self,
        slot_id: u8,
        ep_addr: u8,
        data_phys: u64,
        length: u32,
        direction_in: bool,
    ) -> Result<()> {
        // SAFETY: as above.
        unsafe {
            if slot_id == 0 || length == 0 || length > TRB_TL_MASK {
                return Err(abi::Error::InvalidArgument);
            }
            let idx = slot_id as usize - 1;
            let ep_num = (ep_addr & 0x0F) as usize;
            if ep_num == 0 {
                return Err(abi::Error::InvalidArgument);
            }
            let dci = if direction_in {
                2u32 * ep_num as u32 + 1
            } else {
                2u32 * ep_num as u32
            };

            // Pick the ring and its producer index for this direction.  Like
            // EP0, each bulk ring is persistent: QEMU's dequeue advances past
            // every consumed NORMAL TRB (a one-TRB TD, terminated at the IOC
            // TRB), so we append at the next position rather than rebuilding
            // at slot 0 -- otherwise the second transfer on the same ring is
            // stranded behind a dequeue pointer that has already moved on.
            let ring = if direction_in {
                self.bulk_in_rings[idx]
                    .as_mut()
                    .ok_or(abi::Error::InvalidArgument)?
            } else {
                self.bulk_out_rings[idx]
                    .as_mut()
                    .ok_or(abi::Error::InvalidArgument)?
            };

            let trb_flags = if direction_in { TRB_DIR_IN } else { 0 };
            let normal_trb = Trb {
                parameter: data_phys,
                status: length & TRB_TL_MASK,
                control: trb_control(trb_type::NORMAL, 0) | TRB_IOC | trb_flags,
            };
            // The ring owns its segment, and the position keeps the write
            // inside it.
            ring.push(normal_trb)?;
            // The event names the TRB that carries Interrupt On Completion,
            // which is the one just placed -- *after* any wrap, so its address
            // is read from the position the push left behind.
            let trb_phys = ring.phys_addr() + (ring.pos.index - 1) as u64 * TRB_SIZE as u64;

            // Ring doorbell: doorbell array slot `slot_id`, value = target
            // endpoint DCI.
            write_volatile(self.doorbell_base.add(slot_id as usize), dci);

            // Poll for transfer event, and hand the TRB back either way: a TD
            // that timed out has no completion left to key the release on.
            let outcome = self.poll_transfer_event(slot_id, dci, trb_phys);
            if let Some(ring) = using_in_ring(self, idx, direction_in) {
                ring.release(1);
            }
            outcome?;
            Ok(())
        }
    }

    /// Send data on a bulk OUT endpoint.
    ///
    /// # Safety
    ///
    /// The controller must have a mass-storage slot configured, and `ep_addr`
    /// must name one of its bulk OUT endpoints; `data` is copied into the
    /// controller's own transfer buffer and not retained.
    pub unsafe fn bulk_send(&mut self, slot_id: u8, ep_addr: u8, data: &[u8]) -> Result<()> {
        // SAFETY: the bulk endpoint belongs to a slot this controller
        // configured, and the data is a caller slice it does not retain.
        unsafe {
            if slot_id == 0 || data.is_empty() || data.len() > TRB_TL_MASK as usize {
                return Err(abi::Error::InvalidArgument);
            }
            let nframes = data.len().div_ceil(4096);
            let buf = DmaBuffer::allocate(nframes).ok_or(abi::Error::OutOfMemory)?;
            let phys = buf.phys_addr() as u64;
            {
                core::ptr::copy_nonoverlapping(data.as_ptr(), buf.as_ptr(), data.len());
            }
            if let Err(err) = self.submit_bulk_trb(slot_id, ep_addr, phys, data.len() as u32, false)
            {
                // The controller may still read `buf` after a timeout; avoid
                // freeing the DMA pages out from under it.
                core::mem::forget(buf);
                return Err(err);
            }
            Ok(())
        }
    }

    /// Receive data on a bulk IN endpoint.
    ///
    /// # Safety
    ///
    /// As [`Self::bulk_send`] -- the endpoint belongs to a slot this controller
    /// configured, and `buffer` is the caller's own staging space, which the
    /// device writes into.
    pub unsafe fn bulk_recv(&mut self, slot_id: u8, ep_addr: u8, buffer: &mut [u8]) -> Result<()> {
        // SAFETY: as `bulk_send` -- the receive buffer is the caller's and
        // outlives the transfer.
        unsafe {
            if slot_id == 0 || buffer.is_empty() || buffer.len() > TRB_TL_MASK as usize {
                return Err(abi::Error::InvalidArgument);
            }
            let nframes = buffer.len().div_ceil(4096);
            let buf = DmaBuffer::allocate(nframes).ok_or(abi::Error::OutOfMemory)?;
            let phys = buf.phys_addr() as u64;
            if let Err(err) =
                self.submit_bulk_trb(slot_id, ep_addr, phys, buffer.len() as u32, true)
            {
                // The controller may still DMA into `buf` after a timeout;
                // avoid freeing those pages out from under it.
                core::mem::forget(buf);
                return Err(err);
            }
            {
                core::ptr::copy_nonoverlapping(buf.as_ptr(), buffer.as_mut_ptr(), buffer.len());
            }
            Ok(())
        }
    }
}
