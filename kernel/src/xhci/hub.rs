//! kernel/src/xhci/hub.rs
//!
//! Ports, hubs, and enumeration.
//!
//! One `impl XhciController` block of several: Rust lets a type's
//! inherent methods be spread across a module tree, and this file is the
//! slice a reader opens when that is what they came for.  It sees the
//! controller's private fields because a child module may reach its
//! parent's items, which is why the split changed no visibility.

use super::*;

impl XhciController {
    /// Act on a root port whose status changed.
    ///
    /// The event names only the port; the port's own register -- read by the
    /// caller -- says what happened to it, and the two cases are a device that
    /// arrived and a device that left.  An arriving device is enumerated where
    /// it stands; a departing one takes its whole subtree with it, because
    /// everything behind a hub is behind the hub's port.
    ///
    /// The change bits are cleared last, and that is not tidiness: the
    /// controller raises this event on the 0→1 transition of a change bit, so
    /// a port whose bits are left set says nothing the next time a device is
    /// plugged into or pulled from it.
    ///
    /// # Safety
    ///
    /// As [`Self::peek_event`] -- the port is one of this controller's root
    /// ports, and every request made for it goes through this controller's own
    /// rings.
    pub(super) unsafe fn handle_port_status_change(
        &mut self,
        port: u8,
        portsc: u32,
        latched_removal: bool,
    ) {
        // SAFETY: the port register belongs to this controller and `port` is
        // bounded against its own port count.
        unsafe {
            if port == 0 || port > self.max_ports {
                return;
            }
            let offset = XHCI_OP_PORTSC + (port as usize - 1) * 0x10;

            // A removal the tick sampled while the device was away.  By now
            // the register may show it back already, and then the change bit
            // alone reads as an arrival; this is the only place the departure
            // is still known.  Release what it took, and let the change bit
            // below decide whether what returned is enumerated.
            if latched_removal && self.slot_for_route(port, 0).is_some() {
                let released = self.release_subtree(port, 0);
                crate::usb_log!(
                    "[xhci  ] port {}: device removed ({} slot(s) released)",
                    port,
                    released
                );
            }

            if portsc & PORTSC_CSC != 0 {
                if portsc & PORTSC_CCS != 0 {
                    // Nothing may already answer for this port: a second
                    // enumeration of the same device would take a second slot
                    // for it.
                    if self.slot_for_route(port, 0).is_none() && self.enumerate_port(port) {
                        crate::usb_log!("[xhci  ] enumerated port {}", port);
                        // A mass-storage device that came back has endpoints
                        // and no geometry, so it needs the SCSI probe -- but it
                        // cannot run here.  This function is reached from
                        // `xhci_poll`, which holds the controller's lock, and
                        // every SCSI transfer the probe makes takes that same
                        // lock through `with_controller`.  `spin::Mutex` is not
                        // reentrant, so a call from here locks the CPU against
                        // itself; a build that did it stopped the boot inside
                        // `probe_geometry` with the log ending at the call.
                        //
                        // So the poll asks and `deferred::run` performs, the
                        // same shape the tick uses for the device polls.  The
                        // flag is swapped rather than cleared, so a request
                        // arriving while a probe runs is serviced next pass.
                        MSD_NEEDS_PROBE.store(true, Ordering::Release);
                    }
                } else if self.slot_for_route(port, 0).is_some() {
                    let released = self.release_subtree(port, 0);
                    crate::usb_log!(
                        "[xhci  ] port {}: device removed ({} slot(s) released)",
                        port,
                        released
                    );
                }
            }

            // W1C.  Writing the register's own value back with the change bits
            // set clears exactly those bits and leaves every other field as it
            // was read.
            reg_write32(self.op_base, offset, portsc | PORTSC_CHANGE_BITS);
        }
    }

    /// Clear every root port's change bits once the boot's scan has handled
    /// them.
    ///
    /// A device that was already plugged in when the controller started has
    /// its connect change bit set and no event posted for it (the controller
    /// does not post events before it is running), so those bits have to be
    /// cleared here or the *first* hotplug after the boot on that port would
    /// be a transition the controller never sees.
    ///
    /// # Safety
    ///
    /// As [`Self::handle_port_status_change`].
    pub(super) unsafe fn sync_root_port_changes(&mut self) {
        for port in 1..=self.max_ports {
            let offset = XHCI_OP_PORTSC + (port as usize - 1) * 0x10;
            // SAFETY: each of these registers belongs to this controller.
            unsafe {
                let portsc = reg_read32(self.op_base, offset);
                if portsc & PORTSC_CHANGE_BITS != 0 {
                    reg_write32(self.op_base, offset, portsc | PORTSC_CHANGE_BITS);
                }
            }
        }
    }

    /// Enumerate a device on a root hub port: wait for connection, enable
    /// a slot, address the device, and classify it (HID vs MSC).
    /// Returns true if a device was configured.
    pub(crate) unsafe fn enumerate_port(&mut self, port: u8) -> bool {
        // SAFETY: the port belongs to this controller's root hub (the loop that
        // calls this stays inside `max_ports`).
        unsafe {
            let portsc_offset = XHCI_OP_PORTSC + (port as usize - 1) * 0x10;

            // Wait briefly for the connection to stabilise (CCS set).
            let mut connected = false;
            for _ in 0..PORT_CONNECT_SETTLE_SPINS {
                if reg_read32(self.op_base, portsc_offset) & PORTSC_CCS != 0 {
                    connected = true;
                    break;
                }
            }
            if !connected {
                return false;
            }
            // Reset the port before addressing what is on it.  The
            // specification's order is reset *then* address, and the reset is
            // also what enables a USB 2 port -- a port whose device has never
            // been reset is connected but not enabled, and a controller may
            // refuse to address it.  A port the controller has already enabled
            // (a SuperSpeed device, which it enables itself) needs neither.
            let portsc = reg_read32(self.op_base, portsc_offset);
            if portsc & PORTSC_PED == 0 && !self.reset_root_port(port, portsc) {
                crate::usb_log!("[xhci  ] port {}: the reset did not finish", port);
                return false;
            }
            // A device at the root sits at route string 0: no hub is in the
            // path, which is what the descriptor's own route nibbles say.
            self.enumerate_device(port, 0)
        }
    }

    /// Reset a root port and wait for the controller to say the reset is done.
    ///
    /// Writing the port's reset bit and waiting for the *reset change* bit is
    /// the whole exchange: the controller clears the bit itself once the
    /// device has been reset, and raises the change bit, which the caller's
    /// scan clears afterwards with every other port change.  The single write
    /// carries the register's own value back so nothing else about the port
    /// moves.
    ///
    /// # Safety
    ///
    /// The port must be one of this controller's root ports and have a device
    /// on it, which is what the caller has just checked.
    unsafe fn reset_root_port(&mut self, port: u8, portsc: u32) -> bool {
        // SAFETY: the port register belongs to this controller.
        unsafe {
            let offset = XHCI_OP_PORTSC + (port as usize - 1) * 0x10;
            reg_write32(self.op_base, offset, portsc | PORTSC_PR);
            for _ in 0..PORT_RESET_SPINS {
                if reg_read32(self.op_base, offset) & PORTSC_PRC != 0 {
                    return true;
                }
                core::hint::spin_loop();
            }
            false
        }
    }

    /// Enable, address and classify the device that `route` names under
    /// `root_port`.
    ///
    /// The route string is the xHCI way of saying "behind which hub ports": one
    /// nibble per tier, the first tier in the low nibble.  A device plugged
    /// straight into a root port has an empty route; one behind a hub's port 1
    /// has `0x1`, and one behind a second hub at that hub's port 2 has `0x21`.
    /// The controller reads it out of the Slot Context to find which USB port
    /// the device is on, so a device whose route is wrong is never found -- the
    /// failure is `CC_TRB_ERROR` from Address Device, not a wrong device.
    pub(crate) unsafe fn enumerate_device(&mut self, root_port: u8, route: u32) -> bool {
        // SAFETY: as `enumerate_port` -- the slot this enables and addresses is
        // this controller's, and the route only says where in its own tree the
        // device hangs.
        unsafe {
            let slot_id = match self.enable_slot(root_port) {
                Ok(s) => s,
                Err(_) => {
                    crate::usb_log!("[xhci  ] enable_slot failed for route {:#x}", route);
                    return false;
                }
            };
            crate::usb_log!(
                "[xhci  ] enabled slot {} (root port {}, route {:#x})",
                slot_id,
                root_port,
                route
            );

            if self.alloc_slot_resources(slot_id).is_err() {
                crate::usb_log!("[xhci  ] failed to allocate slot resources");
                return false;
            }
            if self.address_device(slot_id, root_port, route).is_err() {
                crate::usb_log!(
                    "[xhci  ] address_device failed for slot {} (route {:#x})",
                    slot_id,
                    route
                );
                return false;
            }
            // Remember where this slot's device hangs: a hub reports its
            // ports, not its children's slot numbers, so the route is how a
            // device that left is found again to have its slot released.
            self.slot_routes[slot_id as usize - 1] = (root_port, route);
            crate::usb_log!("[xhci  ] device addressed at slot {}", slot_id);

            match self.get_device_descriptor(slot_id) {
                Ok(desc) => self.configure_slot_device(slot_id, desc, root_port, route),
                Err(e) => {
                    crate::usb_log!("[xhci  ] get_device_descriptor failed: {}", e.as_str());
                    false
                }
            }
        }
    }

    /// Read a hub's port count, watch its status-change endpoint, and bring up
    /// whatever its ports already hold.
    ///
    /// A hub needs one class request -- how many ports it has -- and then one
    /// pass per port: power it, see whether anything is connected, reset it,
    /// and address what appears behind it.  The addressing is the interesting
    /// part: that device is a *tier* deeper, so its route string gains this
    /// port's nibble, and the controller walks exactly those nibbles to find
    /// which USB port the device hangs off.  Nothing else about the child
    /// differs, so the work is the same [`Self::enumerate_device`] a root port
    /// runs, one tier down.
    ///
    /// The pass is only half of a hub.  The other half is its interrupt IN
    /// endpoint, which the hub asserts whenever one of its ports changes: a
    /// hub that is scanned once is a hub only for devices that were already
    /// plugged in.  That endpoint is configured here -- the same way a HID
    /// device's is, because it is the same kind of endpoint -- armed with the
    /// first read, and its reports are run by
    /// [`Self::handle_hub_status_change`], so a device plugged in later is
    /// enumerated then rather than at the next boot.
    ///
    /// # Safety
    ///
    /// `slot_id` must be an addressed hub on this controller, and `root_port`
    /// and `route` must be where that hub itself was found.
    unsafe fn configure_hub(&mut self, slot_id: u8, root_port: u8, route: u32) {
        // SAFETY: the hub is a device on a slot this controller addressed, and
        // every request goes out through this controller's own EP0 ring.
        unsafe {
            let mut descriptor = [0u8; 8];
            if self
                .control_transfer(
                    slot_id,
                    &SetupPacket::hub_descriptor(descriptor.len() as u16),
                    &mut descriptor,
                    true,
                )
                .is_err()
            {
                crate::usb_log!("[xhci  ] hub at slot {}: no hub descriptor", slot_id);
                return;
            }
            let Some(descriptor) = HubDescriptor::parse(&descriptor) else {
                crate::usb_log!(
                    "[xhci  ] hub at slot {}: no ports in its descriptor",
                    slot_id
                );
                return;
            };
            crate::usb_log!(
                "[xhci  ] hub at slot {}: {} downstream port(s), route {:#x}{}",
                slot_id,
                descriptor.ports,
                route,
                if descriptor.power_on_delay_units == 0 {
                    alloc::string::String::new()
                } else {
                    alloc::format!(
                        ", ports up {} ms after their power comes on",
                        descriptor.power_on_delay_ms()
                    )
                }
            );

            // The status-change endpoint comes first, so the changes this pass
            // produces already have somewhere to be reported.
            if let Some(state) = self.configure_hub_endpoint(slot_id, root_port, route, descriptor)
            {
                self.hubs.push(state);
            }

            self.scan_hub_ports(slot_id, root_port, route, descriptor);
        }
    }

    /// Configure and arm a hub's status-change endpoint.
    ///
    /// Returns the hub's watch state, or `None` when the hub has no interrupt
    /// IN endpoint to watch -- in which case the port pass below still runs and
    /// the hub is simply a hub that has to be rescanned at boot, as it was
    /// before this existed.
    ///
    /// # Safety
    ///
    /// As [`Self::configure_hub`].
    unsafe fn configure_hub_endpoint(
        &mut self,
        slot_id: u8,
        root_port: u8,
        route: u32,
        descriptor: HubDescriptor,
    ) -> Option<HubState> {
        use crate::usb_hid;

        // SAFETY: the hub is on a slot this controller addressed; the
        // configuration read and the endpoint configure both go out through
        // this controller's own rings.
        unsafe {
            let config = match self.read_config_descriptor(slot_id) {
                Ok(config) => config,
                Err(_) => {
                    crate::usb_log!(
                        "[xhci  ] hub at slot {}: no configuration descriptor",
                        slot_id
                    );
                    return None;
                }
            };
            let endpoint = usb_hid::interface_interrupt_in(&config, USB_CLASS_HUB)?;
            // The report is a bitmap, one bit per port plus the hub's own bit,
            // so its length is what the endpoint's max packet size covers.
            let report_len = (core::cmp::max(1, endpoint.max_packet_size) as usize).min(4096);
            let ep = HidEndpointInfo {
                endpoint_address: endpoint.endpoint_address,
                max_packet_size: endpoint.max_packet_size,
                interval: endpoint.interval,
                interface_number: endpoint.interface_number,
                report_len,
            };
            if self.configure_hid_endpoint(slot_id, ep).is_err() {
                crate::usb_log!(
                    "[xhci  ] hub at slot {}: status-change endpoint refused",
                    slot_id
                );
                return None;
            }
            // An endpoint only answers once its device is in the configured
            // state.
            let mut dummy = [];
            let _ = self.control_transfer(
                slot_id,
                &SetupPacket::set_configuration(config[5]),
                &mut dummy,
                false,
            );

            let report_buf = DmaBuffer::allocate(1)?;
            let state = HubState {
                slot_id,
                root_port,
                route,
                descriptor,
                ep,
                report_buf,
                pending: None,
            };
            self.arm_hid_read(
                slot_id,
                ep.dci(),
                ep.report_len,
                state.report_buf.phys_addr() as u64,
            )
            .ok()?;
            crate::usb_log!(
                "[xhci  ] hub at slot {}: status-change endpoint watching {} port(s)",
                slot_id,
                descriptor.ports
            );
            Some(state)
        }
    }

    /// Power and enumerate every port of a hub, at boot or on a rescan.
    ///
    /// # Safety
    ///
    /// As [`Self::configure_hub`].
    unsafe fn scan_hub_ports(
        &mut self,
        slot_id: u8,
        root_port: u8,
        route: u32,
        descriptor: HubDescriptor,
    ) {
        for port in 1..=descriptor.ports {
            // SAFETY: the hub is on a slot this controller addressed, and
            // every request for its port goes out through this controller's
            // own EP0 ring.
            unsafe {
                self.bring_up_hub_port(slot_id, root_port, route, port, descriptor);
            }
        }
    }

    /// Bring one hub port up: power it, and if a device is on it that is not
    /// already running, reset the port and address the device behind it.
    ///
    /// The "not already running" half is what makes this usable for a rescan
    /// as well as for the boot pass.  A port that carries a device the driver
    /// has already addressed is *enabled* by the hub, and resetting it again
    /// would address the same device a second time under a second slot.
    ///
    /// # Safety
    ///
    /// As [`Self::configure_hub`].
    unsafe fn bring_up_hub_port(
        &mut self,
        slot_id: u8,
        root_port: u8,
        route: u32,
        port: u8,
        descriptor: HubDescriptor,
    ) {
        // SAFETY: as `configure_hub` -- the hub's own port requests, through
        // this controller's own EP0 ring.
        unsafe {
            // Power first, where the hub switches power per port: a port that
            // is off reports nothing else, and a hub that switches all of its
            // ports together has already powered this one.
            if descriptor.per_port_power {
                let _ = self.control_transfer(
                    slot_id,
                    &SetupPacket::hub_set_port_feature(port, HUB_PORT_POWER),
                    &mut [],
                    false,
                );
            }
            // A hub that has just switched a port's power on does not report
            // the device for `bPwrOn2PwrGood`, and a port read before then says
            // "nothing here" -- which is how a device behind a real hub would
            // be skipped.  QEMU's hub answers zero for that field and comes up
            // at once, so the single read this used to do was right there and
            // wrong for a hub that is not QEMU's.
            let mut status = self.hub_port_status(slot_id, port);
            for _ in 0..descriptor.power_on_delay_units {
                let Some(value) = status else { break };
                if value & u32::from(HUB_PORT_STATUS_CONNECTION) != 0 {
                    break;
                }
                // One unit of the hub's own estimate, spent on the CPU rather
                // than on its control endpoint.
                for _ in 0..HUB_POWER_ON_SPIN_LOOPS_PER_UNIT {
                    core::hint::spin_loop();
                }
                status = self.hub_port_status(slot_id, port);
            }
            let Some(status) = status else {
                return;
            };
            if status & u32::from(HUB_PORT_STATUS_CONNECTION) == 0 {
                return;
            }
            if status & u32::from(HUB_PORT_STATUS_ENABLE) != 0 {
                // Already addressed; a second reset would enumerate it twice.
                return;
            }
            // Reset the port, then wait for the hub to *say* the reset
            // finished -- addressing a device whose port is still resetting is
            // answered with a TRB error.
            if self
                .control_transfer(
                    slot_id,
                    &SetupPacket::hub_set_port_feature(port, HUB_PORT_RESET),
                    &mut [],
                    false,
                )
                .is_err()
            {
                crate::usb_log!("[xhci  ] hub port {}: the reset was refused", port);
                return;
            }
            let mut reset_done = false;
            for _ in 0..HUB_PORT_RESET_SPINS {
                match self.hub_port_status(slot_id, port) {
                    Some(status) => {
                        if status & HUB_PORT_CHANGE_RESET != 0 {
                            reset_done = true;
                            break;
                        }
                    }
                    None => break,
                }
            }
            if !reset_done {
                crate::usb_log!("[xhci  ] hub port {} did not finish resetting", port);
                return;
            }
            if self
                .control_transfer(
                    slot_id,
                    &SetupPacket::hub_clear_port_feature(port, HUB_C_PORT_RESET),
                    &mut [],
                    false,
                )
                .is_err()
            {
                crate::usb_log!(
                    "[xhci  ] hub port {}: the reset change would not clear",
                    port
                );
                return;
            }

            // One tier deeper: this port's nibble is appended to the route the
            // hub itself was found at.
            let child_route = ((route << 4) | u32::from(port)) & 0x000F_FFFF;
            if self.enumerate_device(root_port, child_route) {
                crate::usb_log!(
                    "[xhci  ] hub port {} enumerated (route {:#x})",
                    port,
                    child_route
                );
            }
            // The connection this device arrived on has now been handled, and
            // a change bit that is not cleared is a status-change report the
            // hub will keep making.
            if self
                .control_transfer(
                    slot_id,
                    &SetupPacket::hub_clear_port_feature(port, HUB_C_PORT_CONNECTION),
                    &mut [],
                    false,
                )
                .is_err()
            {
                crate::usb_log!(
                    "[xhci  ] hub port {}: the connection change would not clear",
                    port
                );
            }
        }
    }

    /// Run a hub's status-change report: one bit per port whose state changed.
    ///
    /// The report is a *level*, not an event queue -- the hub keeps asserting a
    /// bit until the change behind it is cleared -- so this reads each named
    /// port, does what its change asks, clears the port's change bits, and
    /// only then arms the next read.  A report left half-handled re-arms onto
    /// itself; a change bit that cannot be cleared would re-arm onto itself
    /// forever, and that is why it ends the watch rather than the boot.
    ///
    /// # Safety
    ///
    /// The report must be the residual of the hub's own completed read, and
    /// the controller must still own that hub's rings.
    pub(super) unsafe fn handle_hub_status_change(&mut self, slot_id: u8, residual: u32) {
        // SAFETY: the report landed in the hub's own DMA buffer, written by a
        // transfer on this controller's interrupt ring.
        unsafe {
            // A hub's change bitmap is one bit per port plus the hub's own,
            // which the class specification caps at 32 bytes (255 ports); a
            // smaller hub fills less of it.
            let mut report = [0u8; MAX_HUB_REPORT_BYTES];
            let Some(index) = self.hub_index(slot_id) else {
                return;
            };
            let (root_port, route, ports, transferred) = {
                let hub = &self.hubs[index];
                let transferred = hub.ep.report_len.saturating_sub(residual as usize);
                let len = core::cmp::min(transferred, report.len());
                core::ptr::copy_nonoverlapping(hub.report_buf.as_ptr(), report.as_mut_ptr(), len);
                (hub.root_port, hub.route, hub.descriptor.ports, len)
            };

            for (byte, bits) in report.iter().enumerate().take(transferred) {
                for bit in 0..8u8 {
                    // Bit 0 is the hub's own status; the ports start at 1.
                    let port = (byte as u8).wrapping_mul(8).wrapping_add(bit);
                    if port == 0 || port > ports {
                        continue;
                    }
                    if *bits & (1 << bit) == 0 {
                        continue;
                    }
                    if !self.service_hub_port(slot_id, root_port, route, port) {
                        // A port whose change cannot be read or cleared would
                        // keep this report coming back for as long as the
                        // endpoint is armed, so stop watching rather than
                        // spin.
                        // Re-looked up: the work above may have released
                        // slots, and with them other watches.
                        if let Some(index) = self.hub_index(slot_id) {
                            self.hubs.remove(index);
                        }
                        crate::usb_log!(
                            "[xhci  ] hub at slot {}: port {} will not finish changing -- \
                             no longer watching its ports",
                            slot_id,
                            port
                        );
                        return;
                    }
                }
            }

            // Arm the next read only once this report is fully handled -- and
            // only if the hub is still there, which the look-up decides: a
            // slot released while its ports were being serviced is a hub whose
            // endpoint belongs to a device that is gone.
            let (slot, dci, len, phys) =
                match self.hub_index(slot_id).map(|index| &self.hubs[index]) {
                    Some(hub) => (
                        hub.slot_id,
                        hub.ep.dci(),
                        hub.ep.report_len,
                        hub.report_buf.phys_addr() as u64,
                    ),
                    None => return,
                };
            let _ = self.rearm_hid_read(slot, dci, len, phys);
        }
    }

    /// Do what one port's change asks for, and clear the change bits that
    /// produced the report.
    ///
    /// Returns false when a change bit could not be cleared.
    ///
    /// A change says only *that* the port's state changed; the port's own
    /// status word says which way.  A port with a connection that is not
    /// enabled has a device that just arrived -- power it, reset it, address
    /// the device behind it -- and a port with no connection has one that just
    /// left, whose slot has to be released or the next device on the same
    /// route meets a slot that is still in use.
    ///
    /// # Safety
    ///
    /// As [`Self::configure_hub`].
    unsafe fn service_hub_port(
        &mut self,
        slot_id: u8,
        root_port: u8,
        route: u32,
        port: u8,
    ) -> bool {
        // SAFETY: as `configure_hub` -- the hub's own port requests.
        unsafe {
            // A hub the watch list does not know: the port work below asks
            // only whether power is switched per port and how long a port may
            // take to come up, and "neither" is what the driver assumed before
            // it kept descriptors at all.
            let descriptor = self
                .hub_index(slot_id)
                .map(|index| self.hubs[index].descriptor)
                .unwrap_or(HubDescriptor {
                    ports: 0,
                    per_port_power: false,
                    power_on_delay_units: 0,
                    max_current_ma: 0,
                });
            let Some(status) = self.hub_port_status(slot_id, port) else {
                return false;
            };
            let change = (status >> 16) as u16;
            let state = (status & 0xFFFF) as u16;

            if change & (1 << (HUB_C_PORT_CONNECTION - 16)) != 0 {
                if state & HUB_PORT_STATUS_CONNECTION != 0 {
                    self.bring_up_hub_port(slot_id, root_port, route, port, descriptor);
                } else {
                    // Everything behind this port, not just the device on it:
                    // a hub that leaves takes its children's slots with it.
                    let child_route = ((route << 4) | u32::from(port)) & 0x000F_FFFF;
                    if self.slot_for_route(root_port, child_route).is_some() {
                        let released = self.release_subtree(root_port, child_route);
                        crate::usb_log!(
                            "[xhci  ] hub port {}: device removed (route {:#x}, {} slot(s) released)",
                            port,
                            child_route,
                            released
                        );
                    }
                }
            }

            // Clear what changed, then read the port back: the work above
            // raises changes of its own -- a reset enables the port, and a hub
            // says so -- so one pass over the report's own bits is not enough.
            // A change bit that survives is one this driver has no selector
            // for (a USB 3 hub's link-state and bandwidth changes are the ones
            // in sight), and that ends the watch: the report would otherwise
            // come back forever however often the driver re-armed it.
            for _ in 0..3 {
                let Some(status) = self.hub_port_status(slot_id, port) else {
                    return false;
                };
                let change = (status >> 16) as u16;
                if change == 0 {
                    return true;
                }
                let mut cleared_one = false;
                for feature in [
                    HUB_C_PORT_CONNECTION,
                    HUB_C_PORT_RESET,
                    HUB_C_PORT_ENABLE,
                    HUB_C_PORT_SUSPEND,
                    HUB_C_PORT_OVERCURRENT,
                ] {
                    if change & (1 << (feature - 16)) == 0 {
                        continue;
                    }
                    if self
                        .control_transfer(
                            slot_id,
                            &SetupPacket::hub_clear_port_feature(port, feature),
                            &mut [],
                            false,
                        )
                        .is_err()
                    {
                        return false;
                    }
                    cleared_one = true;
                }
                if !cleared_one {
                    crate::usb_log!(
                        "[xhci  ] hub port {}: change {:#06x} has no selector here",
                        port,
                        change
                    );
                    return false;
                }
            }
            false
        }
    }

    /// Where a hub's watch sits in the list, by the slot the hub is on.
    ///
    /// A hub is a device on a slot and a slot holds one device, so a slot
    /// names at most one watch.
    pub(super) fn hub_index(&self, slot_id: u8) -> Option<usize> {
        self.hubs.iter().position(|hub| hub.slot_id == slot_id)
    }

    /// One port's status word: `wPortStatus` in the low half, `wPortChange` in
    /// the high half, as the hub reports them.
    ///
    /// # Safety
    ///
    /// As [`Self::configure_hub`].
    unsafe fn hub_port_status(&mut self, slot_id: u8, port: u8) -> Option<u32> {
        let mut buffer = [0u8; 4];
        // SAFETY: the hub is on a slot this controller addressed, and the
        // request goes out through this controller's own EP0 ring.
        unsafe {
            self.control_transfer(
                slot_id,
                &SetupPacket::hub_port_status(port),
                &mut buffer,
                true,
            )
            .ok()?;
        }
        Some(u32::from_le_bytes(buffer))
    }

    /// Classify an addressed device by its device descriptor and wire it
    /// up: a hub's downstream ports, HID keyboard/mouse (real endpoint
    /// discovery + armed first read) or USB mass storage (bulk endpoints +
    /// MSC init).
    unsafe fn configure_slot_device(
        &mut self,
        slot_id: u8,
        desc: UsbDeviceDescriptor,
        root_port: u8,
        route: u32,
    ) -> bool {
        // SAFETY: the slot was enabled by this controller and its contexts are
        // its own DMA memory.
        unsafe {
            use crate::usb_hid::HidDeviceKind;
            use crate::usb_hid::{self};
            use crate::usb_msd;

            let dev_class = desc.device_class;
            let dev_subclass = desc.device_subclass;
            let dev_proto = desc.device_protocol;
            // Copy the 16-bit fields out of the packed descriptor before
            // formatting (taking a reference to a packed field is unaligned).
            let vendor_id = desc.vendor_id;
            let product_id = desc.product_id;
            crate::usb_log!(
                "[xhci  ] device descriptor: class={:#04x} sub={:#04x} proto={:#04x} vid={:04x} pid={:04x}",
                dev_class,
                dev_subclass,
                dev_proto,
                vendor_id,
                product_id
            );

            // Devices with bDeviceClass == 0 declare their class per
            // interface (typical of HID keyboards and bulk-only mass
            // storage), so read the configuration descriptor and dispatch on
            // the first interface's class.  The config is reused by the HID
            // endpoint walk below.
            let mut config: Option<alloc::vec::Vec<u8>> = None;
            let if_class = if dev_class == 0 {
                match self.read_config_descriptor(slot_id) {
                    Ok(c) => {
                        let cls = config_interface_class(&c).map(|x| x.0);
                        config = Some(c);
                        cls
                    }
                    Err(e) => {
                        crate::usb_log!("[xhci  ] read config descriptor failed: {}", e.as_str());
                        return false;
                    }
                }
            } else {
                None
            };
            let is_hid = if_class == Some(usb_hid::USB_CLASS_HID)
                || (dev_class == usb_hid::USB_CLASS_HID && if_class.is_none());
            let is_msc = if_class == Some(usb_msd::USB_CLASS_MSC)
                || (dev_class == usb_msd::USB_CLASS_MSC && if_class.is_none());
            // A hub declares 0x09 either on the device or, like the others, on
            // its interface.  QEMU's `usb-hub` declares it as the device class
            // and has no interface class to read, so both are checked.
            let is_hub = if_class == Some(USB_CLASS_HUB)
                || (dev_class == USB_CLASS_HUB && if_class.is_none());

            if is_hub {
                self.configure_hub(slot_id, root_port, route);
                return true;
            }

            if is_hid {
                // HID device: walk the configuration descriptor for its real
                // interrupt IN endpoint and classify it as keyboard or mouse.
                let config = match config {
                    Some(c) => c,
                    None => match self.read_config_descriptor(slot_id) {
                        Ok(c) => c,
                        Err(e) => {
                            crate::usb_log!(
                                "[xhci  ] read config descriptor failed: {}",
                                e.as_str()
                            );
                            return false;
                        }
                    },
                };
                let info = match usb_hid::classify_hid_device(&config, dev_proto) {
                    Some(i) => i,
                    None => {
                        crate::usb_log!(
                            "[xhci  ] no HID interrupt IN endpoint at slot {}",
                            slot_id
                        );
                        return false;
                    }
                };
                let ep_info = HidEndpointInfo {
                    endpoint_address: info.endpoint_address,
                    max_packet_size: info.max_packet_size,
                    interval: info.interval,
                    interface_number: info.interface_number,
                    report_len: info.report_len,
                };
                if self.configure_hid_endpoint(slot_id, ep_info).is_err() {
                    return false;
                }
                // Activate the configuration so the interrupt endpoint
                // responds.
                let setup_cfg = SetupPacket::set_configuration(config[5]); // bConfigurationValue
                let mut dummy = [];
                let _ = self.control_transfer(slot_id, &setup_cfg, &mut dummy, false);

                let dci = ep_info.dci();
                match info.kind {
                    HidDeviceKind::Keyboard => {
                        let buf = match DmaBuffer::allocate(1) {
                            Some(b) => b,
                            None => return false,
                        };
                        self.keyboard_report_buf = Some(buf);
                        self.keyboard_slot = slot_id;
                        self.keyboard_ep = Some(ep_info);
                        if let Some(b) = self.keyboard_report_buf.as_ref() {
                            let _ = self.arm_hid_read(
                                slot_id,
                                dci,
                                ep_info.report_len,
                                b.phys_addr() as u64,
                            );
                        }
                        crate::usb_log!("[xhci  ] HID keyboard ready at slot {}", slot_id);
                    }
                    HidDeviceKind::Mouse => {
                        let buf = match DmaBuffer::allocate(1) {
                            Some(b) => b,
                            None => return false,
                        };
                        self.mouse_report_buf = Some(buf);
                        self.mouse_slot = slot_id;
                        self.mouse_ep = Some(ep_info);
                        if let Some(b) = self.mouse_report_buf.as_ref() {
                            let _ = self.arm_hid_read(
                                slot_id,
                                dci,
                                ep_info.report_len,
                                b.phys_addr() as u64,
                            );
                        }
                        crate::usb_log!("[xhci  ] HID mouse ready at slot {}", slot_id);
                    }
                }
                true
            } else if is_msc {
                // USB Mass Storage device -- read config descriptor and init.
                crate::usb_log!("[xhci  ] mass storage device detected at slot {}", slot_id);
                if self.init_msd(slot_id).is_ok() {
                    crate::usb_log!("[xhci  ] mass storage initialised at slot {}", slot_id);
                    true
                } else {
                    false
                }
            } else {
                crate::usb_log!("[xhci  ] unsupported device class at slot {}", slot_id);
                false
            }
        }
    }
}
