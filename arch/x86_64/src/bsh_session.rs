//! Slice 4.17: the persistent desktop session is an explicit image variant
//! (kernel feature `bsh-desktop-session` + `X86_DESKTOP_SESSION=persistent`
//! rootfs marker) armed only behind the same fw_cfg gate as the crash and
//! hotplug fixtures, never together with them.  While armed the cohort has no
//! turn cap and the kernel owns the COM1 `desktop-stop` control line: it
//! latches the line into a control page it lends init for the session (the
//! handle rides init's once-only env).  The PS/2 and HID keyboard pair still
//! belongs to gui-inputd and the launcher alone.
//!
//! Everything here lives in its own file so the default kernels keep their
//! source text (and therefore their embedded panic locations, hence bytes)
//! unchanged; the hooks in the shared files are cfg-gated one-liners.

use super::super::{IpcVmoSlot, IPC_PAGE, IPC_VMO_BASE, IPC_VMO_CAP, IPC_VMO_BYTES, IPC_VMOS,
                   IPC_VMO_RIGHT_READ, IPC_VMO_RIGHT_TRANSFER};
use crate::{inb, serial_puts, COM1};
use core::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

static PERSISTENT_SESSION: AtomicBool = AtomicBool::new(false);
static SESSION_STOP: AtomicBool = AtomicBool::new(false);
static SESSION_CTRL_SLOT: AtomicUsize = AtomicUsize::new(usize::MAX);
const SESSION_ENV_CAP: usize = 48;
static SESSION_ENV: [AtomicU8; SESSION_ENV_CAP] = [const { AtomicU8::new(0) }; SESSION_ENV_CAP];
static SESSION_ENV_LEN: AtomicUsize = AtomicUsize::new(0);
const SESSION_STOP_LINE: &[u8] = b"desktop-stop";
const SESSION_LINE_CAP: usize = SESSION_STOP_LINE.len();
static SESSION_LINE: [AtomicU8; SESSION_LINE_CAP] = [const { AtomicU8::new(0) }; SESSION_LINE_CAP];
static SESSION_LINE_LEN: AtomicUsize = AtomicUsize::new(0);
/// Control-page word the kernel sets once the stop line latched; init
/// re-reads it with the existing IPC_VMO_READ right it holds for the page.
const SESSION_STOP_OFFSET: usize = 0;
const SESSION_STOP_MAGIC: u64 = u64::from_le_bytes(*b"DTOPSTOP");

#[inline]
pub(super) fn armed() -> bool {
    PERSISTENT_SESSION.load(Ordering::Acquire)
}

/// Publish `BERRY_X86_DESKTOP_PERSISTENT=<handle>\0` for init's once-only env.
fn env_store(handle: u32) {
    const PREFIX: &[u8] = b"BERRY_X86_DESKTOP_PERSISTENT=";
    let mut buf = [0u8; SESSION_ENV_CAP];
    let mut digits = [0u8; 10];
    let mut count = 0;
    let mut value = handle;
    loop {
        digits[count] = b'0' + (value % 10) as u8;
        count += 1;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    let len = PREFIX.len() + count + 1;
    if let Some(head) = buf.get_mut(..PREFIX.len()) {
        head.copy_from_slice(PREFIX);
    }
    if let Some(mid) = buf.get_mut(PREFIX.len()..PREFIX.len() + count) {
        for (dst, &digit) in mid.iter_mut().zip(digits[..count].iter().rev()) {
            *dst = digit;
        }
    }
    if let Some(last) = buf.get_mut(PREFIX.len() + count) {
        *last = 0;
    }
    for (slot, &byte) in SESSION_ENV.iter().zip(buf.iter()).take(len.min(SESSION_ENV_CAP)) {
        slot.store(byte, Ordering::Relaxed);
    }
    SESSION_ENV_LEN.store(len.min(SESSION_ENV_CAP), Ordering::Relaxed);
}

pub(super) fn env_bytes() -> ([u8; SESSION_ENV_CAP], usize) {
    let len = SESSION_ENV_LEN.load(Ordering::Relaxed);
    let mut buf = [0u8; SESSION_ENV_CAP];
    for (dst, src) in buf.iter_mut().zip(SESSION_ENV.iter()).take(len) {
        *dst = src.load(Ordering::Relaxed);
    }
    (buf, len)
}

/// Arm the variant behind the fw_cfg gate and its marker, never with the
/// crash or hotplug fixtures, and lend init a read-only control page.  Without
/// a free VMO slot there is no session to stop, so disarm instead of
/// promising one.
pub(super) unsafe fn arm(owner: u8, crash_debug: bool, hotplug_debug: bool, marker: bool) -> bool {
    let persistent = crate::x86_trace::armed() && !crash_debug && !hotplug_debug && marker;
    PERSISTENT_SESSION.store(persistent, Ordering::Release);
    if !persistent {
        return false;
    }
    let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
    let Some(i) = slots.iter().position(|s| s.live == 0) else {
        PERSISTENT_SESSION.store(false, Ordering::Release);
        serial_puts(b"X86 desktop session unarmed: no control page\n");
        return false;
    };
    // Nobody else ever holds this page's name, so init's IPC_VMO_READ stays
    // valid for the whole cohort (unlike the fbinfo page, whose ownership
    // moves to guifbd at spawn).
    core::ptr::write_bytes(core::ptr::addr_of_mut!(IPC_VMO_BYTES[i]), 0, 1);
    slots[i] = IpcVmoSlot {
        live: 1,
        owner,
        size: IPC_PAGE as u16,
        mapped: 0,
        backing: i as u8,
        rights: IPC_VMO_RIGHT_READ | IPC_VMO_RIGHT_TRANSFER,
        _pad: 0,
    };
    SESSION_CTRL_SLOT.store(i, Ordering::Relaxed);
    env_store(IPC_VMO_BASE + i as u32);
    true
}

/// The control page leaves with the cohort so bsh inherits the same VMO
/// table it would have had without the persistent variant.
pub(super) unsafe fn release_page() {
    let i = SESSION_CTRL_SLOT.load(Ordering::Relaxed);
    if i < IPC_VMO_CAP {
        IPC_VMOS[i] = IpcVmoSlot::EMPTY;
        core::ptr::write_bytes(core::ptr::addr_of_mut!(IPC_VMO_BYTES[i]), 0, 1);
    }
}

/// One control byte from COM1 (the keyboard pair is not involved).  Only the
/// exact `desktop-stop` line latches; any other printable run, an overlong
/// line or a control byte resets the match until the next line break.
fn feed(byte: u8) {
    let len = SESSION_LINE_LEN.load(Ordering::Relaxed);
    match byte {
        b'\r' | b'\n' => {
            let matched = len == SESSION_STOP_LINE.len()
                && SESSION_STOP_LINE
                    .iter()
                    .enumerate()
                    .all(|(i, &b)| SESSION_LINE[i].load(Ordering::Relaxed) == b);
            SESSION_LINE_LEN.store(0, Ordering::Relaxed);
            if !matched || SESSION_STOP.swap(true, Ordering::AcqRel) {
                return;
            }
            // IRQs are masked for the whole turn; this is the kernel's own
            // control page, written once before init observes it.
            unsafe {
                let i = SESSION_CTRL_SLOT.load(Ordering::Relaxed);
                if i < IPC_VMO_CAP {
                    let page = core::ptr::addr_of_mut!(IPC_VMO_BYTES[i].0).cast::<u8>();
                    core::ptr::copy_nonoverlapping(
                        SESSION_STOP_MAGIC.to_le_bytes().as_ptr(),
                        page.add(SESSION_STOP_OFFSET),
                        8,
                    );
                }
            }
            serial_puts(b"X86 desktop stop requested\n");
        }
        0x20..=0x7e => {
            if len < SESSION_LINE_CAP {
                SESSION_LINE[len].store(byte, Ordering::Relaxed);
                SESSION_LINE_LEN.store(len + 1, Ordering::Relaxed);
            } else {
                SESSION_LINE_LEN.store(usize::MAX, Ordering::Relaxed);
            }
        }
        _ => SESSION_LINE_LEN.store(usize::MAX, Ordering::Relaxed),
    }
}

/// Drain the 16550 receive FIFO once per cohort turn.  The UART receive
/// interrupt stays masked on GOP products (IER=0 since boot), so nothing else
/// consumes these bytes and bsh's keyboard path is untouched after teardown.
pub(super) fn poll() {
    if SESSION_STOP.load(Ordering::Acquire) {
        return;
    }
    unsafe {
        while inb(COM1 + 5) & 1 != 0 {
            feed(inb(COM1));
        }
    }
}
