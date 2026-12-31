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
    IpcVmoSlot, IPC_VMOS, IPC_VMO_BASE, IPC_VMO_BYTES, IPC_VMO_CAP, IPC_VMO_RIGHT_READ,
};
use crate::{inb, serial_puts, COM1};
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

static PERSISTENT_SESSION: AtomicBool = AtomicBool::new(false);
static SESSION_STOP: AtomicBool = AtomicBool::new(false);
static SESSION_CTRL_SLOT: AtomicUsize = AtomicUsize::new(usize::MAX);
const PREFIX: &[u8] = b"BERRY_X86_DESKTOP_PERSISTENT=";
const SESSION_ENV_CAP: usize = PREFIX.len() + 10 + 1;
static SESSION_LINE_LEN: AtomicUsize = AtomicUsize::new(0);
/// Control-page word the kernel sets once the stop line latched; init
/// re-reads it with the existing IPC_VMO_READ right it holds for the page.
const SESSION_STOP_OFFSET: usize = 0;
const SESSION_STOP_MAGIC: u64 = u64::from_le_bytes(*b"DTOPSTOP");

#[inline]
pub(super) fn armed() -> bool {
    PERSISTENT_SESSION.load(Ordering::Acquire)
}

pub(super) fn reserved(index: usize) -> bool {
    armed() && SESSION_CTRL_SLOT.load(Ordering::Relaxed) == index
}

/// Publish `BERRY_X86_DESKTOP_PERSISTENT=<handle>\0` for init's once-only env.
pub(super) fn env_bytes() -> ([u8; SESSION_ENV_CAP], usize) {
    let mut buf = [0u8; SESSION_ENV_CAP];
    let i = SESSION_CTRL_SLOT.load(Ordering::Relaxed);
    if i >= IPC_VMO_CAP {
        return (buf, 0);
    }
    let mut value = IPC_VMO_BASE + i as u32;
    buf[..PREFIX.len()].copy_from_slice(PREFIX);
    let mut pos = PREFIX.len();
    loop {
        buf[pos] = b'0' + (value % 10) as u8;
        pos += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    buf[PREFIX.len()..pos].reverse();
    (buf, pos + 1)
}

/// Arm the variant behind the fw_cfg gate and its marker, never with the
/// crash or hotplug fixtures, and lend init a read-only control page.  Without
/// a free VMO slot there is no session to stop, so disarm instead of
/// promising one.
pub(super) unsafe fn arm(owner: u8, crash_debug: bool, hotplug_debug: bool, marker: Option<&[u8]>) {
    if !control::enabled(
        crate::x86_trace::armed(),
        crash_debug,
        hotplug_debug,
        marker,
    ) {
        return;
    }
    let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
    let Some(i) = slots.iter().enumerate().position(|(i, s)| {
        s.live == 0 && !slots.iter().any(|x| x.live != 0 && x.backing as usize == i)
    }) else {
        serial_puts(b"X86 desktop session unarmed: no control page\n");
        return;
    };
    // Nobody else ever holds this page's name, so init's IPC_VMO_READ stays
    // valid for the whole cohort (unlike the fbinfo page, whose ownership
    // moves to guifbd at spawn).
    core::ptr::write_bytes(core::ptr::addr_of_mut!(IPC_VMO_BYTES[i]), 0, 1);
    slots[i] = IpcVmoSlot {
        live: 1,
        owner,
        size: core::mem::size_of::<u64>() as u16,
        mapped: 0,
        backing: i as u8,
        rights: IPC_VMO_RIGHT_READ,
        _pad: 0,
    };
    SESSION_CTRL_SLOT.store(i, Ordering::Relaxed);
    PERSISTENT_SESSION.store(true, Ordering::Release);
}

/// The control page leaves with the cohort so bsh inherits the same VMO
/// table it would have had without the persistent variant.
pub(super) unsafe fn release_page() {
    PERSISTENT_SESSION.store(false, Ordering::Release);
    SESSION_LINE_LEN.store(0, Ordering::Relaxed);
    SESSION_STOP.store(false, Ordering::Relaxed);
    let i = SESSION_CTRL_SLOT.swap(usize::MAX, Ordering::Relaxed);
    if i < IPC_VMO_CAP {
        IPC_VMOS[i] = IpcVmoSlot::EMPTY;
        core::ptr::write_bytes(core::ptr::addr_of_mut!(IPC_VMO_BYTES[i]), 0, 1);
    }
}

/// One control byte from COM1 (the keyboard pair is not involved).  Only the
/// exact `desktop-stop` line latches; any other printable run, an overlong
/// line or a control byte resets the match until the next line break.
fn feed(byte: u8) {
    let (next, matched) = control::advance(SESSION_LINE_LEN.load(Ordering::Relaxed), byte);
    SESSION_LINE_LEN.store(next, Ordering::Relaxed);
    if !matched || SESSION_STOP.swap(true, Ordering::AcqRel) {
        return;
    }
    // IRQs are masked for the whole turn. The reserved slot is never reused
    // by the ordinary VMO grant or close paths while this latch is armed.
    let i = SESSION_CTRL_SLOT.load(Ordering::Relaxed);
    if i < IPC_VMO_CAP {
        unsafe {
            let page = core::ptr::addr_of_mut!(IPC_VMO_BYTES[i].0).cast::<u8>();
            core::ptr::copy_nonoverlapping(
                SESSION_STOP_MAGIC.to_le_bytes().as_ptr(),
                page.add(SESSION_STOP_OFFSET),
                8,
            );
        }
        serial_puts(b"X86 desktop stop requested\n");
    }
}

/// Drain the 16550 receive FIFO once per cohort turn.  The UART receive
/// interrupt stays masked on GOP products (IER=0 since boot), so nothing else
/// consumes these bytes and bsh's keyboard path is untouched after teardown.
pub(super) fn poll() {
    if !armed() || SESSION_STOP.load(Ordering::Acquire) {
        return;
    }
    unsafe {
        // One FIFO per turn, even if the sender writes continuously.
        for _ in 0..16 {
            if inb(COM1 + 5) & 1 == 0 || SESSION_STOP.load(Ordering::Relaxed) {
                break;
            }
            feed(inb(COM1));
        }
    }
}
