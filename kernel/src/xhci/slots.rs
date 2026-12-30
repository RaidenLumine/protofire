//! kernel/src/xhci/slots.rs
//!
//! Slots, addressing, and releasing one.
//!
//! One `impl XhciController` block of several: Rust lets a type's
//! inherent methods be spread across a module tree, and this file is the
//! slice a reader opens when that is what they came for.  It sees the
//! controller's private fields because a child module may reach its
//! parent's items, which is why the split changed no visibility.

use super::*;

impl XhciController {
    /// Enable a device slot on a root hub port. Returns the slot ID
    /// (1-based).
    ///
    /// # Safety
    ///
    /// The controller must be one [`Self::new`] returned and still have its BAR
    /// mapped: the command is posted to that controller's own rings.
    pub unsafe fn enable_slot(&mut self, root_port: u8) -> Result<u8> {
        // SAFETY: as `send_command` -- the enable-slot command is posted to the
        // same rings.
        unsafe {
            // The cycle bit is applied when the ring places the TRB.
            let trb = Trb::enable_slot(0, root_port);
            let evt = self.send_command(trb)?;
            let cc = evt.completion_code();
            if cc != cc::SUCCESS {
                crate::usb_log!("[xhci  ] enable_slot failed: cc={}", cc);
                return Err(abi::Error::InvalidArgument);
            }
            let slot_id = evt.slot_id();
            if slot_id == 0 || slot_id as usize > MAX_SLOTS {
                return Err(abi::Error::InvalidArgument);
            }
            Ok(slot_id)
        }
    }

    /// Allocate device context and EP0 transfer ring for a slot.
    ///
    /// # Safety
    ///
    /// `slot_id` must name a slot this controller enabled, and the controller
    /// must still own its rings and doorbells.
    pub unsafe fn alloc_slot_resources(&mut self, slot_id: u8) -> Result<()> {
        // SAFETY: as above -- the slot's contexts are written through this
        // controller's rings and doorbells.
        unsafe {
            let idx = slot_id as usize - 1;

            // Device context: (1 + 2) * context_size = 3 contexts (Slot + EP0 +
            // EP1). Actually: Slot Context + EP0 Control Context + EP1 IN
            // Context.
            let num_contexts = 3usize;
            let total_size = num_contexts * self.context_size as usize;
            let nframes = total_size.div_ceil(4096);
            let mut dev_ctx = DmaBuffer::allocate(nframes).ok_or(abi::Error::OutOfMemory)?;
            dev_ctx.as_mut_slice().fill(0);

            // Store device context pointer in DCBAAP.
            let dcbaa_slice: &mut [u64] = core::slice::from_raw_parts_mut(
                self.dcbaa.as_ptr() as *mut u64,
                self.max_slots as usize + 1,
            );
            dcbaa_slice[slot_id as usize] = dev_ctx.phys_addr() as u64;

            // EP0 transfer ring (Default Control Endpoint).
            let ep0_ring = TransferRing::allocate().ok_or(abi::Error::OutOfMemory)?;

            self.device_contexts[idx] = Some(dev_ctx);
            self.ep0_transfer_rings[idx] = Some(ep0_ring);
            Ok(())
        }
    }

    /// Build an input context for Address Device command.
    ///
    /// The layout follows QEMU 8.2.2's `xhci_address_slot` (which reads the
    /// Slot Context at `ictx + 32` and the EP0 Context at `ictx + 64`, i.e.
    /// a 32-byte Input Control Context):
    /// - ICC DWORD 0 = Drop Context flags, must be 0.
    /// - ICC DWORD 1 = Add Context flags, must be 0x3 (add Slot + EP0); any
    ///   other combination is rejected with CC_TRB_ERROR.
    /// - Slot Context: Context Entries at bits 31:27
    ///   (`SLOT_CONTEXT_ENTRIES_SHIFT`), Root Hub Port Number at DWORD 1 bits
    ///   23:16 (`(slot_ctx[1] >> 16) & 0xFF`).  Bits 19:0 of DWORD 0 must stay
    ///   0 so `xhci_lookup_uport` sees no hub route path.
    /// - EP0 Control Context: EP type at bits 5:3 (`EP_TYPE_SHIFT`), Max Packet
    ///   Size at bits 23:16 (`ctx[1] >> 16`), TR Dequeue Pointer in DWORDs 2-3.
    unsafe fn build_address_device_input(
        &self,
        _slot_id: u8,
        ep0_ring: &TransferRing,
        root_port: u8,
        route: u32,
    ) -> Result<DmaBuffer> {
        let ctx_size = self.context_size as usize;
        // Input context: ICC + Slot + EP0 + EP1 IN = 4 * ctx_size.
        let total = 4 * ctx_size;
        let nframes = total.div_ceil(4096);
        let mut buf = DmaBuffer::allocate(nframes).ok_or(abi::Error::OutOfMemory)?;
        buf.as_mut_slice().fill(0);

        let base = buf.as_ptr();

        // Input Control Context (ICC) at offset 0.
        // SAFETY: the input context sits inside this controller's context DMA
        // buffer, at the offset the buffer layout fixes.
        unsafe {
            let icc = base as *mut u32;
            write_volatile(icc, 0x0); // drop flags: nothing dropped
            write_volatile(icc.add(1), 0x3); // add flags: slot + EP0
        }

        // Slot Context at offset ctx_size.
        // SAFETY: the slot context is in the same buffer, one context size on.
        unsafe {
            let sc_base = base.add(ctx_size) as *mut u32;
            // Context Entries = 1, and the route string in bits 19:0: the path
            // of hub ports from the root to this device, one nibble per tier.
            // A device on a root port has an empty route, which is why this
            // field used to be written as zero outright.
            write_volatile(sc_base, (1 << 27) | (route & 0x000F_FFFF));
            write_volatile(sc_base.add(1), (root_port as u32) << 16);
            // DWORD 2 (interrupter target) and DWORD 3 left 0.
        }

        // Endpoint 0 Control Context at offset 2*ctx_size.
        // SAFETY: the endpoint-0 context is in the same buffer, two context
        // sizes on.
        unsafe {
            let ep0_ctrl = base.add(2 * ctx_size) as *mut u32;
            // TR Dequeue Pointer: physical address of EP0 ring | DCS=1
            let tr_dq = ep0_ring.phys_addr() | 1; // DCS=1
            write_volatile(ep0_ctrl.add(2), tr_dq as u32);
            write_volatile(ep0_ctrl.add(3), (tr_dq >> 32) as u32);
            // EP type: Control (4), Max Packet Size: 8 (initial MPS).
            let ep_type_val: u32 = 4; // Control
            let mps_val: u32 = 8;
            write_volatile(ep0_ctrl.add(1), (ep_type_val << 3) | (mps_val << 16));
            write_volatile(ep0_ctrl.add(4), 8); // Average TRB Length
        }

        Ok(buf)
    }

    /// Send Address Device command (BSR=0, issues SET_ADDRESS).
    /// After this, the device is at the assigned address and EP0 is ready.
    /// Uses the EP0 ring stored in self.ep0_transfer_rings.
    ///
    /// # Safety
    ///
    /// As [`Self::alloc_slot_resources`]: the slot must be one this controller
    /// enabled, and its resources allocated.
    pub unsafe fn address_device(&mut self, slot_id: u8, root_port: u8, route: u32) -> Result<()> {
        if slot_id == 0 {
            return Err(abi::Error::InvalidArgument);
        }
        let idx = slot_id as usize - 1;
        // SAFETY: the address-device command goes through this controller's
        // command ring, with the input context above as its payload.
        unsafe {
            let ep0_ring = self
                .ep0_transfer_rings
                .get(idx)
                .and_then(Option::as_ref)
                .ok_or(abi::Error::InvalidArgument)?;
            let ict = self.build_address_device_input(slot_id, ep0_ring, root_port, route)?;
            let ict_phys = ict.phys_addr() as u64;
            let trb = Trb::address_device(ict_phys, slot_id, false, 0);
            let evt = self.send_command(trb)?;
            let cc = evt.completion_code();
            if cc != cc::SUCCESS {
                crate::usb_log!(
                    "[xhci  ] address_device failed for slot {}: cc={}",
                    slot_id,
                    cc
                );
                return Err(abi::Error::InvalidArgument);
            }
            Ok(())
        }
    }

    /// Disable a slot and forget everything this driver holds for it.
    ///
    /// A device that leaves the bus does not take its slot with it: the
    /// controller keeps the slot's contexts until the host disables it, and
    /// the driver keeps the rings built on them.  Both halves are what the
    /// next device on that port needs to be able to take the slot.
    ///
    /// # Safety
    ///
    /// `slot_id` must name a slot this controller enabled, and nothing on
    /// that slot may be in flight.
    unsafe fn release_slot(&mut self, slot_id: u8) -> Result<()> {
        // SAFETY: the disable-slot command goes out through this controller's
        // own command ring.
        unsafe {
            let evt = self.send_command(Trb::disable_slot(slot_id, 0))?;
            let cc = evt.completion_code();
            if cc != cc::SUCCESS {
                crate::usb_log!(
                    "[xhci  ] disable_slot failed for slot {}: cc={}",
                    slot_id,
                    cc
                );
                return Err(abi::Error::InvalidArgument);
            }

            let idx = slot_id as usize - 1;
            self.device_contexts[idx] = None;
            self.ep0_transfer_rings[idx] = None;
            self.int_transfer_rings[idx] = None;
            self.bulk_in_rings[idx] = None;
            self.bulk_out_rings[idx] = None;
            self.slot_routes[idx] = (0, 0);
            // The device context address goes with them: the controller reads
            // it out of the DCBAAP for the next command that names this slot.
            let dcbaa_slice: &mut [u64] = core::slice::from_raw_parts_mut(
                self.dcbaa.as_ptr() as *mut u64,
                self.max_slots as usize + 1,
            );
            dcbaa_slice[slot_id as usize] = 0;

            if self.keyboard_slot == slot_id {
                self.keyboard_slot = 0;
                self.keyboard_ep = None;
                self.keyboard_report_buf = None;
            }
            if self.mouse_slot == slot_id {
                self.mouse_slot = 0;
                self.mouse_ep = None;
                self.mouse_report_buf = None;
            }
            // The registry is what decides, not a controller field: the
            // driver holds a record per slot now, so "is this slot a mass
            // storage device" is a question the registry answers and a
            // single `msd_slot` field could not once there were two.
            if crate::usb_msd::has_msd(slot_id) {
                // The mount goes **first**, and the order is the whole point.
                //
                // Between here and the row's removal there is a window in which
                // a path still resolves to a mount whose device has no ring
                // behind it, so a read through it reaches a driver that cannot
                // answer.  Taking the mount out of the table first turns that
                // path into `NotFound`, which is the truth, instead of a
                // transfer to a freed endpoint.
                if let Some(path) = crate::usb_msd::unmount_what_left(slot_id) {
                    crate::usb_log!("[usbmsd] the mount at {} went with the slot", path.as_str());
                }
                // The row in the list a program asks for goes with the slot.
                //
                // A stick pulled out of a port has no device behind it, and a
                // list that kept its row would answer `ListBlockDevices` for a
                // disk that is not there -- and fill one of the four entries,
                // so a later insertion would be refused.  `remove` also
                // compacts, which keeps a program's index meaning the same
                // thing across a removal.
                if crate::block_devices::remove(crate::usb_msd::device_name(slot_id)) {
                    crate::usb_log!("[usbmsd] its block device row went with the slot");
                }
                // The registry record goes too, and **after** the mount and the
                // row: a record that outlived its endpoints would answer
                // `block_count` and then fail every transfer, which is a disk
                // the machine lists and cannot use.
                if crate::usb_msd::release_msd(slot_id) {
                    crate::usb_log!("[usbmsd] its device record went with the slot");
                }
            }
            // The watch belongs to the slot: releasing the slot releases it.
            if let Some(index) = self.hub_index(slot_id) {
                self.hubs.remove(index);
            }
            Ok(())
        }
    }

    /// Release the slot a route names and every slot behind it.
    ///
    /// A device's route string is the path of hub ports from the root to it,
    /// one nibble per tier with the first tier in the lowest nibble, so the
    /// devices *behind* one are exactly those whose route keeps its low
    /// nibbles -- a hub that leaves the bus takes its children with it, and a
    /// device that leaves a root port takes the hub behind that port and its
    /// children too (a route of zero is a prefix of every route on the port).
    ///
    /// Returns how many slots were released.
    ///
    /// # Safety
    ///
    /// As [`Self::release_slot`] -- the slots released belong to this
    /// controller, and nothing on them may be in flight.
    pub(super) unsafe fn release_subtree(&mut self, root_port: u8, route: u32) -> usize {
        let mask = route_prefix_mask(route_tiers(route));
        let mut released = 0;
        for idx in 0..MAX_SLOTS {
            let (slot_root, slot_route) = self.slot_routes[idx];
            if slot_root != root_port || (slot_route & mask) != route {
                continue;
            }
            // SAFETY: the slot is one this controller addressed, and releasing
            // it disables it before anything else can use it.
            unsafe {
                if self.release_slot(idx as u8 + 1).is_ok() {
                    released += 1;
                }
            }
        }
        released
    }

    /// The slot a device hangs from, named the way a hub names it: the root
    /// port its tree starts at, and the route string down to it.
    pub(super) fn slot_for_route(&self, root_port: u8, route: u32) -> Option<u8> {
        self.slot_routes
            .iter()
            .position(|&(slot_root, slot_route)| slot_root == root_port && slot_route == route)
            .map(|idx| idx as u8 + 1)
    }
}
