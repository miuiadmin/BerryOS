//! PS/2 translated Set 1 input; only bsh-input opts into interrupt wakeups.

use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

use super::{inb, outb};
use super::efi_aux;

#[path = "efi_set1.rs"]
mod set1;
pub(super) use set1::{PGDN_SENTINEL, PGUP_SENTINEL};

const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
const LIMIT: usize = 32768;
static MODS: AtomicU8 = AtomicU8::new(0);
static PREFIX: AtomicU8 = AtomicU8::new(0);
static AUX_ACTIVE: AtomicU8 = AtomicU8::new(0);
static mut AUX_DECODER: efi_aux::Decoder = efi_aux::Decoder::new();

pub(super) enum PollEvent {
    Key(u8),
    Aux([u8; efi_aux::PACKET_LEN]),
}

unsafe fn write(port: u16, byte: u8) -> bool {
    for _ in 0..LIMIT {
        if inb(STATUS) & 2 == 0 {
            outb(port, byte);
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn reply() -> Option<u8> {
    for _ in 0..LIMIT {
        let status = inb(STATUS);
        if status & 1 != 0 {
            let byte = inb(DATA);
            if status & 0xe0 == 0 {
                return Some(byte);
            }
        }
        core::hint::spin_loop();
    }
    None
}

unsafe fn aux_reply() -> Option<u8> {
    for _ in 0..LIMIT {
        let status = inb(STATUS);
        if status & 1 != 0 {
            let byte = inb(DATA);
            if status & 0x20 != 0 && status & 0xc0 == 0 {
                return Some(byte);
            }
        }
        core::hint::spin_loop();
    }
    None
}

unsafe fn aux_command(byte: u8) -> bool {
    write(STATUS, 0xd4) && write(DATA, byte) && aux_reply() == Some(0xfa)
}

pub(super) fn start() -> bool { configure(false, false) }

#[cfg(feature = "bsh-input")]
pub(super) fn start_irq() -> bool { configure(true, false) }

/// Only the supervised GUI consumes AUX packets. In bsh an unhandled AUX
/// packet must not sit in the 8042 output buffer while IRQ12 is masked.
pub(super) fn start_desktop() -> bool { configure(cfg!(feature = "bsh-input"), true) }

#[cfg(feature = "bsh-input")]
pub(super) fn pending() -> bool {
    (unsafe { inb(STATUS) & 1 != 0 }) || super::usb_keyboard::pending()
}

#[cfg(feature = "bsh-input")]
pub(super) fn disable() -> bool {
    let usb_was_active = super::usb_keyboard::active();
    let ps2 = unsafe { write(STATUS, 0xad) };
    let aux_stopped = AUX_ACTIVE.swap(0, Relaxed) == 0 || unsafe { write(STATUS, 0xa7) };
    let usb = unsafe { super::usb_keyboard::stop() };
    aux_stopped && (ps2 || (usb_was_active && usb))
}

#[cfg(feature = "bsh-input")]
pub(super) fn usb_active() -> bool { super::usb_keyboard::active() }

fn configure(irq: bool, enable_aux: bool) -> bool {
    let mut ps2 = true;
    let mut aux = false;
    // Boot services have exited. Interrupts stay masked; install a known
    // scan-code set rather than relying on the firmware's selected mode.
    unsafe {
        if !write(STATUS, 0xad) || !write(STATUS, 0xa7) {
            ps2 = false;
        }
        if ps2 {
            for _ in 0..32 {
                if inb(STATUS) & 1 == 0 {
                    break;
                }
                let _ = inb(DATA);
            }
            MODS.store(0, Relaxed);
            PREFIX.store(0, Relaxed);
            if inb(STATUS) & 1 != 0 || !write(STATUS, 0x20) {
                ps2 = false;
            }
            if ps2 {
                if let Some(config) = reply() {
                    if !write(STATUS, 0x60)
                        // Keep IRQ12 masked: the supervisor polls AUX and the
                        // x86 IDT has no mouse interrupt consumer.
                        || !write(DATA, ((config | 0x40) & !3) | u8::from(irq))
                        || !write(STATUS, 0xae)
                    {
                        ps2 = false;
                    }
                } else {
                    ps2 = false;
                }
            }
            if ps2 {
                for byte in [0xf5, 0xf0, 0x02, 0xf4] {
                    if !write(DATA, byte) || reply() != Some(0xfa) {
                        ps2 = false;
                        break;
                    }
                }
            }
            if ps2 && enable_aux {
                // Enable and initialize the AUX stream after the keyboard
                // command stream is configured.  0xd4 routes the following
                // byte to the mouse rather than the keyboard.
                if write(STATUS, 0xa8) {
                    aux = aux_command(0xf5) && aux_command(0xf6) && aux_command(0xf4);
                }
                if !aux {
                    let _ = write(STATUS, 0xa7);
                }
            }
            (&mut *core::ptr::addr_of_mut!(AUX_DECODER)).reset();
        }
    }
    AUX_ACTIVE.store(u8::from(aux), Relaxed);
    #[cfg(feature = "bsh-input")]
    let usb = unsafe { super::usb_keyboard::start() };
    #[cfg(not(feature = "bsh-input"))]
    let usb = false;
    ps2 || usb
}

pub(super) fn poll() -> Option<u8> {
    match poll_event() {
        Some(PollEvent::Key(byte)) => Some(byte),
        Some(PollEvent::Aux(_)) | None => None,
    }
}

/// Both front ends use this single arbiter. Poll each source at most once;
/// never consume a HID byte when an i8042 event already owns this turn.
pub(super) fn poll_event() -> Option<PollEvent> {
    let event = poll_i8042();
    #[cfg(feature = "bsh-input")]
    let event = event.or_else(|| super::usb_keyboard::poll().map(PollEvent::Key));
    event
}

fn poll_i8042() -> Option<PollEvent> {
    unsafe {
        let status = inb(STATUS);
        if status & 1 == 0 {
            return None;
        }
        let code = inb(DATA);
        if status & 0x20 != 0 {
            if AUX_ACTIVE.load(Relaxed) == 0 {
                return None;
            }
            if status & 0xc0 != 0 {
                (&mut *core::ptr::addr_of_mut!(AUX_DECODER)).reset();
                return None;
            }
            return (&mut *core::ptr::addr_of_mut!(AUX_DECODER))
                .feed(code)
                .map(PollEvent::Aux);
        }
        // The probe has one polling consumer with interrupts masked.
        let mut decoder = set1::Decoder {
            mods: MODS.load(Relaxed),
            prefix: PREFIX.load(Relaxed),
        };
        let byte = decoder.feed(status, code);
        MODS.store(decoder.mods, Relaxed);
        PREFIX.store(decoder.prefix, Relaxed);
        byte.map(PollEvent::Key)
    }
}
