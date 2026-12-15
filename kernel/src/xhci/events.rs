//! kernel/src/xhci/events.rs
//!
//! The drain the tick calls.
//!
//! One `impl XhciController` block of several: Rust lets a type's
//! inherent methods be spread across a module tree, and this file is the
//! slice a reader opens when that is what they came for.  It sees the
//! controller's private fields because a child module may reach its
//! parent's items, which is why the split changed no visibility.

use super::*;

impl XhciController {
    /// Dispatch one event from the event ring to what it belongs to.
    ///
    /// Called from the drain ([`poll_events`]) and from
    /// [`poll_transfer_event`] for events that are not the one being awaited,
    /// so an event arriving under a transfer's own wait is not lost.
    ///
    /// What it does *not* do is the work: a hub's report and a root port's
    /// change both lead to further requests, and those go out on the same
    /// rings as the transfer that just completed -- one ring, one TD in
    /// flight, which a nested submission would break.  So both are recorded,
    /// and [`Self::service_pending`] runs them once the drain has the
    /// controller to itself.  Delivering a HID report *is* done here, because
    /// it only reads its own buffer and re-arms its own endpoint's ring.
    ///
    /// # Safety
    ///
    /// As [`Self::peek_event`] -- the event is one this controller's event ring
    /// produced.
    pub(super) unsafe fn dispatch_event(&mut self, evt: &Trb) {
        // SAFETY: the event is one this controller's event ring produced, and
        // what it is dispatched to belongs to this controller.
        unsafe {
            match evt.trb_type() {
                trb_type::TRANSFER_EVENT => self.dispatch_interrupt_transfer_event(evt),
                trb_type::PORT_STATUS_CHANGE_EVENT => self.port_change_pending = true,
                _ => {}
            }
        }
    }

    /// Do the work the drained events asked for, with the controller to
    /// itself.
    ///
    /// Called from [`poll_events`] once the event ring is empty.  Nothing is
    /// in flight here -- every transfer path waits for its completion, and the
    /// drain holds the controller's lock -- so this is the only place a report
    /// may be answered with requests of its own.
    ///
    /// # Safety
    ///
    /// The controller must own its rings, and this must not be called from
    /// under a transfer's wait.
    unsafe fn service_pending(&mut self) {
        // SAFETY: this runs from the drain, which holds the controller's lock
        // and has no transfer outstanding.
        unsafe {
            // Servicing a report can release a slot -- a device that left a
            // hub's port, or a hub of its own that went with it -- and a
            // released slot takes its watch out of the list, so the walk
            // re-reads the entry at each index instead of running to a
            // length that was taken before the work started.
            let mut index = 0;
            while index < self.hubs.len() {
                let slot_id = self.hubs[index].slot_id;
                let Some(residual) = self.hubs[index].pending.take() else {
                    index += 1;
                    continue;
                };
                self.handle_hub_status_change(slot_id, residual);
                if self
                    .hubs
                    .get(index)
                    .is_some_and(|hub| hub.slot_id == slot_id)
                {
                    index += 1;
                }
            }
            if self.port_change_pending {
                self.port_change_pending = false;
                self.service_root_port_changes();
            }
        }
    }

    /// Read every root port's status and act on the ones that changed.
    ///
    /// The event names one port, but the ports are re-read as a set: a port
    /// whose change bit is set is a port whose device arrived or left, and
    /// looking at all of them is what makes an event that was missed or
    /// coalesced harmless.
    ///
    /// A port whose departure the tick sampled, and which is back by the time
    /// of this read, has the change bit set and the connect bit set -- the
    /// removal is no longer in the register.  That bit is the other input
    /// here, and it is why the tick latches it.
    ///
    /// # Safety
    ///
    /// As [`Self::handle_port_status_change`].
    unsafe fn service_root_port_changes(&mut self) {
        let removed = crate::xhci::XHCI_ROOT_PORT_REMOVED.swap(0, Ordering::AcqRel);
        for port in 1..=self.max_ports {
            // SAFETY: each port register belongs to this controller.
            unsafe {
                let offset = XHCI_OP_PORTSC + (port as usize - 1) * 0x10;
                let portsc = reg_read32(self.op_base, offset);
                let latched = port < 64 && removed & (1u64 << (port - 1)) != 0;
                if portsc & PORTSC_CHANGE_BITS == 0 && !latched {
                    continue;
                }
                self.handle_port_status_change(port, portsc, latched);
            }
        }
    }

    /// Dispatch an interrupt Transfer Event to the device it belongs to: a HID
    /// keyboard or mouse, or a hub reporting a port change.
    ///
    /// The event is identified by (slot ID, DCI); unknown slots are
    /// ignored.
    unsafe fn dispatch_interrupt_transfer_event(&mut self, evt: &Trb) {
        // SAFETY: the event is one this controller's event ring produced; the
        // dispatch only reads it.
        unsafe {
            let slot = evt.slot_id();
            let dci = evt.endpoint_id();
            let residual = evt.status & TRB_TL_MASK;
            if slot != 0
                && let Some(index) = self.hub_index(slot)
                && u32::from(dci) == self.hubs[index].ep.dci()
            {
                // Recorded, not run: a report is answered with requests.
                self.hubs[index].pending = Some(residual);
                return;
            }
            if slot == self.keyboard_slot
                && let Some(ep) = self.keyboard_ep
                && u32::from(dci) == ep.dci()
            {
                self.deliver_keyboard_report(residual);
                return;
            }
            if slot == self.mouse_slot
                && let Some(ep) = self.mouse_ep
                && u32::from(dci) == ep.dci()
            {
                self.deliver_mouse_report(residual);
            }
        }
    }

    /// Poll the event ring for any pending events.
    /// Called from the timer tick to check for HID reports and hub port
    /// changes.
    /// Returns true if a transfer event was processed.
    ///
    /// # Safety
    ///
    /// The controller must be the one `new` returned with its BAR still mapped;
    /// the poll touches that controller's own event ring and doorbells.
    pub unsafe fn poll_events(&mut self) -> bool {
        // SAFETY: polling touches this controller's own event ring and
        // doorbells.
        unsafe {
            // Drain what the controller has posted.  `peek_event` reads the
            // consumer's own slot, and every consumed event moves the consumer
            // on, so the loop ends when that slot belongs to the previous lap
            // again.  The drain is unconditional: a root port's status change
            // is an event a machine with no device at all still has to see.
            let mut processed = false;
            while let Some(evt) = self.peek_event() {
                self.advance_event_ring();
                if evt.trb_type() == trb_type::TRANSFER_EVENT
                    || evt.trb_type() == trb_type::PORT_STATUS_CHANGE_EVENT
                {
                    processed = true;
                    self.dispatch_event(&evt);
                }
            }

            // Now that nothing is in flight, do what the events asked for.
            self.service_pending();

            // Acknowledge the interrupter once the ring is drained, so the next
            // event is again a 0→1 transition the controller will raise a
            // message for.  The handler does this too, for the case where it
            // could not take the rings; doing it here as well is what keeps the
            // messages coming when the drain happens on the tick.
            self.acknowledge_interrupt();

            processed
        }
    }

    /// Clear the interrupter's pending bit, leaving it enabled.
    fn acknowledge_interrupt(&self) {
        // SAFETY: the runtime window belongs to this controller, and the
        // interrupter's management register is one of its own.
        unsafe {
            let iman = reg_read32(self.runtime_base, XHCI_RT_IR_BASE + XHCI_RT_IMAN);
            reg_write32(
                self.runtime_base,
                XHCI_RT_IR_BASE + XHCI_RT_IMAN,
                iman | IMAN_IE | IMAN_IP,
            );
        }
    }
}
