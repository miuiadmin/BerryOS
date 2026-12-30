//! PS/2 translated Set 1 input; only bsh-input opts into interrupt wakeups.

use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

use super::{inb, outb};

#[path = "efi_set1.rs"]
mod set1;
pub(super) use set1::{PGDN_SENTINEL, PGUP_SENTINEL};

const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
const LIMIT: usize = 32768;
static MODS: AtomicU8 = AtomicU8::new(0);
static PREFIX: AtomicU8 = AtomicU8::new(0);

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

pub(super) fn start() -> bool { configure(false) }

#[cfg(feature = "bsh-input")]
pub(super) fn start_irq() -> bool { configure(true) }

#[cfg(feature = "bsh-input")]
pub(super) fn pending() -> bool {
    (unsafe { inb(STATUS) & 1 != 0 }) || super::usb_keyboard::pending()
}

#[cfg(feature = "bsh-input")]
pub(super) fn disable() -> bool {
    let usb_was_active = super::usb_keyboard::active();
    let ps2 = unsafe { write(STATUS, 0xad) };
    let usb = unsafe { super::usb_keyboard::stop() };
    ps2 || (usb_was_active && usb)
}

#[cfg(feature = "bsh-input")]
pub(super) fn usb_active() -> bool { super::usb_keyboard::active() }

fn configure(irq: bool) -> bool {
    let mut ps2 = true;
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
        }
    }
    #[cfg(feature = "bsh-input")]
    let usb = unsafe { super::usb_keyboard::start() };
    #[cfg(not(feature = "bsh-input"))]
    let usb = false;
    ps2 || usb
}

pub(super) fn poll() -> Option<u8> {
    let ps2 = unsafe {
        let status = inb(STATUS);
        if status & 1 == 0 {
            None
        } else {
            // The probe has one polling consumer with interrupts masked.
            let code = inb(DATA);
            let mut decoder = set1::Decoder {
                mods: MODS.load(Relaxed),
                prefix: PREFIX.load(Relaxed),
            };
            let byte = decoder.feed(status, code);
            MODS.store(decoder.mods, Relaxed);
            PREFIX.store(decoder.prefix, Relaxed);
            byte
        }
    };
    if ps2.is_some() {
        return ps2;
    }
    #[cfg(feature = "bsh-input")]
    { return super::usb_keyboard::poll(); }
    #[cfg(not(feature = "bsh-input"))]
    None
}
