//! Optional QEMU PIIX primary-slave PIO disk. Never touch primary master data.
//! No discovery by writing random disks: require PIIX, explicit serial, capacity
//! and exact format header before accepting the device. No hotplug or DMA.
use super::{inb, outb};
use core::arch::asm;

const BASE: u16 = 0x1f0;
const STATUS: u16 = BASE + 7;
const CONTROL: u16 = 0x3f6;
const SERIAL: &[u8] = b"BERRYDATA1";
const HEADER: &[u8] = b"BerryOS mini data v1\n";

unsafe fn piix() -> bool {
    let prior: u32;
    asm!("in eax, dx", in("dx") 0xcf8u16, out("eax") prior, options(nostack));
    let config = |reg: u32| {
        let value: u32;
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") 0x80000900u32 | reg, options(nostack));
        asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value, options(nostack));
        value
    };
    let ok = config(0) == 0x70108086 && config(4) & 1 != 0 && config(8) >> 16 == 0x0101;
    asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") prior, options(nostack));
    ok
}

// Write/flush can block on the host backing store well beyond an ordinary
// PIO handshake. Keep the normal fast path; never replay an issued command.
// TSC is a tick budget, not a calibrated clock. The independent sample cap
// also bounds a stalled counter. Errors remain terminal even on a slow disk.
unsafe fn wait_phase(drq: bool, committing: bool) -> Option<()> {
    const HANDSHAKE: u32 = 200_000;
    const COMMIT_LIMIT: u32 = 8_000_000;
    const TICKS: u64 = 5_000_000_000;
    let start = if committing {
        core::arch::x86_64::_rdtsc()
    } else {
        0
    };
    let limit = if committing { COMMIT_LIMIT } else { HANDSHAKE };
    for poll in 0..limit {
        let st = inb(STATUS);
        if matches!(st, 0 | 255) {
            return None;
        }
        if st & 0x80 == 0 {
            if st & 0x21 != 0 {
                return None;
            }
            if (st & 8 != 0) == drq {
                return Some(());
            }
        }
        if poll >= HANDSHAKE
            && poll & 63 == 0
            && core::arch::x86_64::_rdtsc().wrapping_sub(start) >= TICKS
        {
            return None;
        }
        core::hint::spin_loop();
    }
    None
}
unsafe fn issue(lba: u8, cmd: u8) -> Option<()> {
    outb(BASE + 6, 0xf0);
    for _ in 0..4 {
        let _ = inb(CONTROL);
    }
    wait_phase(false, false)?;
    if inb(BASE + 6) & 0x10 == 0 {
        return None;
    }
    outb(BASE + 2, u8::from(cmd != 0xec));
    outb(BASE + 3, lba);
    outb(BASE + 4, 0);
    outb(BASE + 5, 0);
    outb(STATUS, cmd);
    for _ in 0..4 {
        let _ = inb(CONTROL);
    }
    wait_phase(true, false)
}
unsafe fn input(lba: u8, cmd: u8) -> Option<[u8; 512]> {
    issue(lba, cmd)?;
    let mut data = [0; 512];
    for chunk in data.chunks_exact_mut(2) {
        let v: u16;
        asm!("in ax, dx",in("dx") BASE,out("ax") v, options(nostack));
        chunk.copy_from_slice(&v.to_le_bytes());
    }
    wait_phase(false, false)?;
    Some(data)
}

pub struct Disk(());
impl Disk {
    pub fn open() -> Option<Self> {
        unsafe {
            if !piix() {
                return None;
            }
            let id = input(0, 0xec)?;
            let mut serial = [0; 20];
            for (i, b) in serial.iter_mut().enumerate() {
                *b = id[20 + (i ^ 1)];
            }
            if serial[..SERIAL.len()] != *SERIAL
                || !serial[SERIAL.len()..].iter().all(|&b| b == 32 || b == 0)
                || id[120..124] != 2048u32.to_le_bytes()
                || id[99] & 2 == 0
            {
                return None;
            }
            let head = input(0, 0x20)?;
            if !head.starts_with(HEADER) || head[HEADER.len()..].iter().any(|&b| b != 0) {
                return None;
            }
            Some(Self(()))
        }
    }
    pub fn read(&self, lba: u8) -> Option<[u8; 512]> {
        if !(1..=16).contains(&lba) {
            return None;
        }
        unsafe { input(lba, 0x20) }
    }
    pub fn write(&self, lba: u8, bytes: &[u8; 512]) -> Option<()> {
        if !(1..=16).contains(&lba) {
            return None;
        }
        unsafe {
            // Recheck identity and header before each commit, not just at boot.
            Self::open()?;
            issue(lba, 0x30)?;
            for chunk in bytes.chunks_exact(2) {
                let v = u16::from_le_bytes([chunk[0], chunk[1]]);
                asm!("out dx, ax", in("dx") BASE, in("ax") v, options(nostack));
            }
            wait_phase(false, true)?;
            outb(STATUS, 0xe7);
            for _ in 0..4 {
                let _ = inb(CONTROL);
            }
            wait_phase(false, true)?;
            (self.read(lba)? == *bytes).then_some(())
        }
    }
}
