//! Polling PS/2 input for the x86 EFI window probe, not a general input driver.

use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

use super::{inb, outb};

const DATA: u16 = 0x60;
const STATUS: u16 = 0x64;
const LIMIT: usize = 32768;
static MODS: AtomicU8 = AtomicU8::new(0);
static SKIP: AtomicU8 = AtomicU8::new(0);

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

pub(super) fn start() -> bool {
    // Boot services have exited. Interrupts stay masked; install a known
    // scan-code set rather than relying on the firmware's selected mode.
    unsafe {
        if !write(STATUS, 0xad) || !write(STATUS, 0xa7) {
            return false;
        }
        for _ in 0..32 {
            if inb(STATUS) & 1 == 0 {
                break;
            }
            let _ = inb(DATA);
        }
        if !write(STATUS, 0x20) {
            return false;
        }
        let Some(config) = reply() else { return false };
        if !write(STATUS, 0x60) || !write(DATA, (config | 0x40) & !3) || !write(STATUS, 0xae) {
            return false;
        }
        for byte in [0xf5, 0xf0, 0x02, 0xf4] {
            if !write(DATA, byte) || reply() != Some(0xfa) {
                return false;
            }
        }
    }
    true
}

pub(super) fn poll() -> Option<u8> {
    unsafe {
        let state = inb(STATUS);
        if state & 1 == 0 {
            return None;
        }
        let code = inb(DATA);
        // Ignore AUX bytes and parity/timeout errors.
        if state & 0xe0 != 0 {
            return None;
        }
        let skip = SKIP.load(Relaxed);
        if skip > 0 {
            SKIP.store(skip - 1, Relaxed);
            return None;
        }
        match code {
            0xe0 => SKIP.store(1, Relaxed),
            0xe1 => SKIP.store(5, Relaxed),
            0x2a | 0x36 | 0x1d | 0xaa | 0xb6 | 0x9d => {
                let mask = match code & 127 {
                    0x2a => 1,
                    0x36 => 2,
                    _ => 4,
                };
                if code < 128 {
                    MODS.fetch_or(mask, Relaxed);
                } else {
                    MODS.fetch_and(!mask, Relaxed);
                }
            }
            _ => return decode(code, MODS.load(Relaxed)),
        }
        None
    }
}

fn decode(code: u8, mods: u8) -> Option<u8> {
    let shifted = mods & 3 != 0;
    let (plain, upper) = match code {
        0x02..=0x0d => (b"1234567890-=".as_slice(), b"!@#$%^&*()_+".as_slice()),
        0x10..=0x1b => (b"qwertyuiop[]".as_slice(), b"QWERTYUIOP{}".as_slice()),
        0x1e..=0x29 => (b"asdfghjkl;'`".as_slice(), b"ASDFGHJKL:\"~".as_slice()),
        0x2b..=0x35 => (b"\\zxcvbnm,./".as_slice(), b"|ZXCVBNM<>?".as_slice()),
        0x0e => return Some(8),
        0x1c => return Some(b'\n'),
        0x39 => return Some(b' '),
        _ => return None,
    };
    let base = match code {
        2..=13 => 2,
        16..=27 => 16,
        30..=41 => 30,
        _ => 43,
    };
    let b = (if shifted { upper } else { plain })[(code - base) as usize];
    Some(if mods & 4 != 0 && b.is_ascii_alphabetic() {
        b & 31
    } else {
        b
    })
}
