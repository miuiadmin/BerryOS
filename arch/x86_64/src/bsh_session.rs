//! Slice 4.17: the persistent desktop session is an explicit image variant
//! (kernel feature `bsh-desktop-session` + `X86_DESKTOP_SESSION=persistent`
//! rootfs marker) armed only behind the same fw_cfg gate as the crash and
//! hotplug fixtures, never together with them.  While armed the cohort has no
//! turn cap and the kernel owns the COM1 `desktop-stop` control line: it
//! latches the line into a control page it lends init for the session (the
//! handle rides init's once-only env).  The PS/2 and HID keyboard pair still
//! belongs to gui-inputd and the launcher alone.
//!
//! The kernel owns the slot until cohort teardown. Init may read the latch
//! but never transfer, duplicate, close or overwrite it.

#[path = "bsh_control.rs"]
mod control;
use super::super::{
    IpcVmoSlot, IPC_VMOS, IPC_VMO_BASE, IPC_VMO_BYTES, IPC_VMO_RIGHT_READ,
};
use crate::{inb, serial_puts, COM1};
pub(super) use control::Op;
use control::{Loan, Slot, MAGIC};

const _: () = assert!(IPC_VMO_RIGHT_READ == control::READ_ONLY);

/// Owned by boot, exclusively borrowed by the one IRQ-off cohort. No global
/// control name, env, line prefix or latch can survive the consuming release.
pub(super) struct Control {
    loan: Loan,
    prefix: usize,
    latched: bool,
    stop_read: bool,
}

fn view(slot: IpcVmoSlot) -> Slot {
    Slot {
        live: slot.live,
        owner: slot.owner,
        backing: slot.backing as usize,
        bytes: slot.size,
        mapped: slot.mapped,
        rights: slot.rights,
    }
}

unsafe fn reserve(owner: u8) -> Option<usize> {
    let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
    let Some(i) = slots.iter().enumerate().position(|(i, s)| {
        s.live == 0 && !slots.iter().any(|x| x.live != 0 && x.backing as usize == i)
    }) else {
        serial_puts(b"X86 desktop control loan=unavailable env=none\n");
        return None;
    };
    core::ptr::write_bytes(core::ptr::addr_of_mut!(IPC_VMO_BYTES[i]), 0, 1);
    slots[i] = IpcVmoSlot {
        live: 1,
        owner,
        size: MAGIC.len() as u16,
        mapped: 0,
        backing: i as u8,
        rights: IPC_VMO_RIGHT_READ,
        _pad: 0,
    };
    Some(i)
}

impl Control {
    pub(super) unsafe fn arm(owner: u8, crash: bool, hotplug: bool, marker: Option<&[u8]>) -> Self {
        let loan = Loan::arm(owner, crate::x86_trace::armed(), crash, hotplug, marker, || {
            reserve(owner)
        });
        Self { loan, prefix: 0, latched: false, stop_read: false }
    }

    pub(super) fn armed(&self) -> bool {
        self.loan.index.is_some()
    }

    /// After the first successful init receive the bootstrap state says
    /// whether a second message is actually queued. Never print its value.
    pub(super) fn bootstrap(&self, env_pending: bool) {
        if self.loan.gate_closed && !self.armed() && !env_pending {
            serial_puts(b"X86 desktop control loan=denied env=none\n");
        }
    }

    pub(super) unsafe fn deliver(&mut self, caller: u8, send: impl FnOnce(&[u8]) -> i32) -> i32 {
        let Some(i) = self.loan.index else { return -13 };
        let rc = self.loan.deliver(caller, view(IPC_VMOS[i]), IPC_VMO_BASE, send);
        if rc == 0 {
            serial_puts(b"X86 desktop control loan=granted owner=init bytes=8 rights=read env=once\n");
        }
        rc
    }

    pub(super) unsafe fn check(&self, index: usize, caller: u8, op: Op) -> Result<(), i32> {
        let slot = view(IPC_VMOS[index]);
        if self.loan.covers(index, slot) {
            self.loan.check(index, slot, caller, op)?;
        }
        Ok(())
    }

    /// Record an actual successful read, not just the kernel's COM1 write.
    /// Do not print anything between stop requested and stop accepted.
    pub(super) fn note_read(&mut self, index: usize, offset: u64, len: usize) {
        if self.latched && self.loan.index == Some(index) && offset == 0 && len == MAGIC.len() {
            self.stop_read = true;
        }
    }

    /// IRQs masked; at most one 16550 FIFO per turn. Stop consuming COM1
    /// immediately upon a match, even if more bytes are already pending.
    pub(super) unsafe fn poll(&mut self) {
        let Some(i) = self.loan.index else { return };
        for _ in 0..16 {
            if self.latched || inb(COM1 + 5) & 1 == 0 {
                break;
            }
            let (next, matched) = control::advance(self.prefix, inb(COM1));
            self.prefix = next;
            if matched {
                let page = &mut *core::ptr::addr_of_mut!(IPC_VMO_BYTES[i].0);
                page[..MAGIC.len()].copy_from_slice(&MAGIC);
                self.latched = true;
                serial_puts(b"X86 desktop stop requested\n");
                break;
            }
        }
    }

    /// Also run on a failed init. Never infer a wipe from a stop receipt or
    /// the 17 GUI names: retire the actual slot, read back the whole backing,
    /// and check the table for any live aliases before returning to bsh.
    pub(super) unsafe fn release_page(mut self, owner: u8) {
        let Some(i) = self.loan.index else {
            if self.loan.gate_closed && !self.latched && !self.stop_read {
                serial_puts(b"X86 desktop control release=none slot=none page=none\n");
            }
            return;
        };
        let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
        let page = &mut *core::ptr::addr_of_mut!(IPC_VMO_BYTES[i].0);
        let read = self.stop_read && page[..MAGIC.len()] == MAGIC && self.loan.check(
            i, view(slots[i]), owner, Op::Read { offset: 0, len: MAGIC.len() as u64 },
        ).is_ok();
        let zero = self.loan.revoke(&mut slots[i], IpcVmoSlot::EMPTY, page);
        let slot = core::ptr::read_volatile(&slots[i]);
        let empty = slot.live == 0 && slot.owner == 0 && slot.size == 0 && slot.rights == 0
            && slot.mapped == 0 && slot.backing == 0;
        let mut aliased = false;
        for other in slots.iter_mut().filter(|s| s.live != 0 && s.backing as usize == i) {
            *other = IpcVmoSlot::EMPTY;
            aliased = true;
        }
        if !zero || !empty || aliased {
            serial_puts(b"X86 desktop control release=failed\n");
        } else if read {
            serial_puts(b"X86 desktop control release=revoked stop=read slot=empty page=zero\n");
        } else {
            serial_puts(b"X86 desktop control release=revoked stop=unproven slot=empty page=zero\n");
        }
    }
}
