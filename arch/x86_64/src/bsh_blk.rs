//! virtio-blk data disk for the shell (`bsh-blk`): a modern (virtio 1.0) PCI
//! device — the Linux/KVM standard paravirtual block device — found by a bus-0
//! scan for 1af4:1042, configured through its PCI vendor capabilities (common,
//! notify, ISR and device configuration), polled with one split virtqueue, one
//! 512-byte sector per request. Every DMA target is an identity-mapped address
//! (the rings and the request scratch live in .bss below 1 GiB; the data buffer
//! is the parent's window page).
use super::*;
use core::sync::atomic::{AtomicU64, Ordering::Relaxed};

const SECTOR: usize = 512;
const QSZ: usize = 256;
const VIRTIO_VENDOR: u16 = 0x1af4;
const VIRTIO_BLK_MODERN: u16 = 0x1042;
const VIRTIO_PCI_CAP_VENDOR: u8 = 0x09;
const VIRTIO_F_VERSION_1: u32 = 1; // driver feature bit 0 of select 1 (bit 32)
const VIRTIO_BLK_T_IN: u32 = 0;
const VIRTIO_BLK_T_OUT: u32 = 1;

// Common configuration layout (virtio 1.0 §4.1.4.3).
const C_DRIVER_FEATURE_SELECT: usize = 0x08;
const C_DRIVER_FEATURE: usize = 0x0c;
const C_DEVICE_STATUS: usize = 0x14;
const C_QUEUE_SELECT: usize = 0x16;
const C_QUEUE_SIZE: usize = 0x18;
const C_QUEUE_ENABLE: usize = 0x1c;
const C_QUEUE_NOTIFY_OFF: usize = 0x1e; // u16
const C_QUEUE_DESC: usize = 0x20;
const C_QUEUE_AVAIL: usize = 0x28;
const C_QUEUE_USED: usize = 0x30;

#[repr(C, align(4096))]
struct Ring([u8; RING_BYTES]);
#[repr(C, align(16))]
struct Scratch([u8; 16]);
#[repr(C)]
struct Status(u8);
static mut RING: Ring = Ring([0; RING_BYTES]);
static mut REQ_HEADER: Scratch = Scratch([0; 16]);
static mut REQ_STATUS: Status = Status(0xff);

const DESC_OFF: usize = 0;
const AVAIL_OFF: usize = DESC_OFF + 16 * QSZ; // 4096
const AVAIL_BYTES: usize = 4 + 2 * QSZ + 2; // flags, idx, ring, used_event
const USED_OFF: usize = AVAIL_OFF + (AVAIL_BYTES + 3) & !3; // 4608
const RING_BYTES: usize = USED_OFF + 4 + 8 * QSZ + 2; // used ring + avail_event

static CFG: AtomicU64 = AtomicU64::new(0);
static NOTIFY: AtomicU64 = AtomicU64::new(0);
static NOTIFY_MULT: AtomicU64 = AtomicU64::new(0);
static DEVCFG: AtomicU64 = AtomicU64::new(0);
static SECTORS: AtomicU64 = AtomicU64::new(0);
static AVAIL_IDX: AtomicU64 = AtomicU64::new(0);
/// Bring-up diagnostic word for `blkinfo` on failure: capabilities missing →
/// `hits << 8 | cap_ptr`; BAR/mapping failure → `base` with the bar indexes
/// above bit 40; ring read-back mismatch → `used ^ avail ^ desc`; zero
/// capacity → `status << 8 | queue_enable`.
pub(super) static DIAG: AtomicU64 = AtomicU64::new(0);
/// How far the bring-up got (diagnostics for `blkinfo`): 1 device found,
/// 2 BAR mapped, 3 capabilities parsed, 4 features negotiated, 5 queue ready,
/// 6 DRIVER_OK, 7 capacity read.
pub(super) static STAGE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// One mechanism-#1 access: address latch at 0xcf8, then the 32-bit data port.
unsafe fn config_once(addr: u32, write: Option<u32>) -> u32 {
    unsafe {
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") addr & !3, options(nostack));
        if let Some(value) = write {
            asm!("out dx, eax", in("dx") 0xcfcu16, in("eax") value, options(nostack));
        }
        let value: u32;
        asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value, options(nostack));
        value
    }
}

/// PCI config space via mechanism #1 (0xcf8/0xcfc) for `addr` (0x80000000 |
/// b:d:f | reg). Under QEMU's q35 MCH a data access right after an address
/// change answers for the address before it, so every access is performed
/// twice and the second answer is returned (writes are issued twice as well
/// and the read-back is returned). The prior address register is restored.
unsafe fn config_at(addr: u32, write: Option<u32>) -> u32 {
    unsafe {
        let prior: u32;
        asm!("in eax, dx", in("dx") 0xcf8u16, out("eax") prior, options(nostack));
        let _ = config_once(addr, write);
        let value = config_once(addr, write);
        asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") prior, options(nostack));
        value
    }
}

/// Byte-wide config read (capability headers are not 4-byte aligned).
unsafe fn config_u8(addr: u32, reg: u32) -> u8 {
    unsafe { (config_at(addr + reg, None) >> ((reg & 3) * 8)) as u8 }
}

/// 32-bit config read of a 4-byte aligned field.
unsafe fn config_u32(addr: u32, reg: u32) -> u32 {
    debug_assert_eq!(reg & 3, 0);
    unsafe { config_at(addr + reg, None) }
}

unsafe fn rd8(base: u64, off: usize) -> u8 {
    unsafe { ((base as usize + off) as *const u8).read_volatile() }
}
unsafe fn rd16(base: u64, off: usize) -> u16 {
    unsafe { ((base as usize + off) as *const u16).read_volatile() }
}
unsafe fn rd64(base: u64, off: usize) -> u64 {
    unsafe { ((base as usize + off) as *const u64).read_volatile() }
}
unsafe fn wr8(base: u64, off: usize, v: u8) {
    unsafe { ((base as usize + off) as *mut u8).write_volatile(v) }
}
unsafe fn wr16(base: u64, off: usize, v: u16) {
    unsafe { ((base as usize + off) as *mut u16).write_volatile(v) }
}
unsafe fn wr32(base: u64, off: usize, v: u32) {
    unsafe { ((base as usize + off) as *mut u32).write_volatile(v) }
}
unsafe fn wr64(base: u64, off: usize, v: u64) {
    unsafe { ((base as usize + off) as *mut u64).write_volatile(v) }
}

/// Bring the data disk up: find the device, map its BAR, parse capabilities,
/// negotiate virtio 1.0, build queue 0 and read the capacity.
pub(super) unsafe fn init() -> bool {
    unsafe {
        let mut found = None;
        for dev in 0..32u32 {
            let addr = 0x8000_0000 | (dev << 11); // mechanism #1: bus 0, function 0
            let id = config_at(addr, None);
            if (id & 0xffff) == u32::from(VIRTIO_VENDOR) && (id >> 16) == u32::from(VIRTIO_BLK_MODERN) {
                found = Some(addr);
                break;
            }
        }
        let Some(addr) = found else { return false };
        STAGE.store(1, Relaxed);
        let command = config_at(addr + 0x04, None);
        config_at(addr + 0x04, Some(command | 0x6)); // memory space + bus master
        // Locate the virtio vendor capabilities (virtio 1.0 PCI, blocks of 16 or
        // 20 bytes, 4-byte aligned) by probing every 4-byte slot of the extended
        // config space: a slot is a virtio block when its vendor id is 0x09,
        // its length is 16 or 20, its type is 1..=5 and it names a sane BAR.
        // Whole dwords are read per field group, so each value costs one access.
        let (mut common, mut notify, mut isr, mut device) = (None, None, None, None);
        let mut hits = 0u8;
        for pos in (0x40u32..0x100).step_by(4) {
            let head = config_at(addr + pos, None);
            let (vndr, next, len, cfg_type) = (head as u8, (head >> 8) as u8, (head >> 16) as u8, (head >> 24) as u8);
            if vndr != VIRTIO_PCI_CAP_VENDOR || !(len == 16 || len == 20) || !(1..=5).contains(&cfg_type) || next > 0xf0 {
                continue;
            }
            let bar = u64::from(config_u8(addr, pos + 4) & 0x1f);
            let offset = u64::from(config_u32(addr, pos + 8));
            if bar > 5 || offset > 0x1_0000 {
                continue;
            }
            hits += 1;
            let block = (bar, offset);
            match cfg_type {
                1 => common = Some(block),
                2 => {
                    notify = Some(block);
                    NOTIFY_MULT.store(u64::from(config_u32(addr, pos + 16)), Relaxed);
                }
                3 => isr = Some(block),
                4 => device = Some(block),
                _ => {}
            }
        }
        let (Some((cb, _)), Some((nb, _)), Some((ib, _)), Some((db, _))) = (common, notify, isr, device) else {
            DIAG.store((u64::from(hits) << 8) | u64::from(config_at(addr + 0x34, None) & 0xff), Relaxed);
            return false; // virtio blocks missing from the extended config space
        };
        // The BAR each block names: index → memory base (64-bit when bit 2 is set).
        let bar = |index: u8| -> u64 {
            let reg = 0x10 + u32::from(index) * 4;
            let lo = config_at(addr + reg, None);
            let hi = if lo & 0x6 == 0x4 { config_at(addr + reg + 4, None) } else { 0u32 }; // type bits 2:1
            (u64::from(lo) & 0xffff_fff0) | u64::from(hi) << 32
        };
        let base = bar(cb as u8);
        let mapped = crate::map_mmio_2m(base);
        if base == 0 || cb != nb || cb != ib || cb != db || !mapped {
            DIAG.store((base & 0x0000_00ff_ffff_ffff) | (u64::from(mapped) << 63) | (cb << 40) | (nb << 44) | (ib << 48) | (db << 52), Relaxed);
            return false; // all four blocks must live in one mapped memory BAR
        }
        STAGE.store(2, Relaxed);
        let offset_of = |b: Option<(u64, u64)>| b.map(|(_, off)| off).unwrap_or(0);
        let (c, n, d) = (base + offset_of(common), base + offset_of(notify), base + offset_of(device));
        CFG.store(c, Relaxed);
        NOTIFY.store(n, Relaxed);
        DEVCFG.store(d, Relaxed);
        STAGE.store(3, Relaxed);
        // virtio 1.0 negotiation: VERSION_1 only.
        wr8(c, C_DEVICE_STATUS, 0); // reset
        wr8(c, C_DEVICE_STATUS, 1); // ACKNOWLEDGE
        wr8(c, C_DEVICE_STATUS, 1 | 2); // DRIVER
        wr32(c, C_DRIVER_FEATURE_SELECT, 1); // driver_feature bits 32..63
        wr32(c, C_DRIVER_FEATURE, VIRTIO_F_VERSION_1);
        wr8(c, C_DEVICE_STATUS, 1 | 2 | 8); // FEATURES_OK
        if rd8(c, C_DEVICE_STATUS) & 8 == 0 {
            return false;
        }
        STAGE.store(4, Relaxed);
        wr16(c, C_QUEUE_SELECT, 0);
        if rd16(c, C_QUEUE_SIZE) as usize != QSZ {
            return false;
        }
        let ring = core::ptr::addr_of!(RING) as u64;
        core::ptr::write_bytes(ring as *mut u8, 0, RING_BYTES);
        // Ring addresses (64-bit writes, split by the device), then QUEUE_ENABLE;
        // every address is read back before the queue is used.
        wr64(c, C_QUEUE_DESC, ring + DESC_OFF as u64);
        wr64(c, C_QUEUE_AVAIL, ring + AVAIL_OFF as u64);
        wr64(c, C_QUEUE_USED, ring + USED_OFF as u64);
        wr16(c, C_QUEUE_ENABLE, 1);
        let (d_back, a_back, u_back) = (rd64(c, C_QUEUE_DESC), rd64(c, C_QUEUE_AVAIL), rd64(c, C_QUEUE_USED));
        if d_back != ring + DESC_OFF as u64 || a_back != ring + AVAIL_OFF as u64 || u_back != ring + USED_OFF as u64 {
            DIAG.store(u_back ^ a_back ^ d_back, Relaxed);
            return false;
        }
        STAGE.store(5, Relaxed);
        wr8(c, C_DEVICE_STATUS, 1 | 2 | 8 | 4); // DRIVER_OK
        STAGE.store(6, Relaxed);
        let capacity = rd64(d, 0);
        if capacity == 0 {
            DIAG.store((u64::from(rd8(c, C_DEVICE_STATUS)) << 8) | u64::from(rd16(c, C_QUEUE_ENABLE)), Relaxed);
            return false;
        }
        SECTORS.store(capacity, Relaxed);
        AVAIL_IDX.store(0, Relaxed);
        STAGE.store(7, Relaxed);
        true
    }
}

pub(super) fn diag() -> u64 {
    DIAG.load(Relaxed)
}

pub(super) fn sectors() -> Option<u64> {
    let n = SECTORS.load(Relaxed);
    (n != 0).then_some(n)
}

/// One sector in or out through queue 0: header + data + status chain, avail
/// ring published, notifier kicked, used ring polled. `buf` must be an
/// identity-mapped 512-byte region.
unsafe fn transfer(lba: u64, out: bool, buf: *mut u8) -> bool {
    unsafe {
        let ring = core::ptr::addr_of!(RING) as *mut u8;
        let desc = ring.add(DESC_OFF) as *mut u64;
        let avail = ring.add(AVAIL_OFF);
        let used = ring.add(USED_OFF);
        let header: &mut [u8] = core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(REQ_HEADER).cast::<u8>(), 16);
        header.fill(0);
        header[..4].copy_from_slice(&(if out { VIRTIO_BLK_T_OUT } else { VIRTIO_BLK_T_IN }).to_le_bytes());
        header[8..16].copy_from_slice(&lba.to_le_bytes());
        let header = header.as_mut_ptr();
        let status = core::ptr::addr_of_mut!(REQ_STATUS).cast::<u8>();
        status.write_volatile(0xff);
        // virtq_desc: addr, len, flags (NEXT = 1, WRITE = 2), next (chain index).
        let put = |i: usize, addr: u64, len: u32, flags: u32, next: u16| {
            desc.add(i * 2).write_volatile(addr);
            desc.add(i * 2 + 1).write_volatile(u64::from(len) | u64::from(flags) << 32 | u64::from(next) << 48);
        };
        put(0, header as u64, 16, 1, 1); // NEXT → data
        put(1, buf as u64, SECTOR as u32, if out { 1 } else { 1 | 2 }, 2); // NEXT; WRITE only for IN (device-writable)
        put(2, status as u64, 1, 2, 0); // WRITE (status byte)
        let aidx = AVAIL_IDX.load(Relaxed);
        avail.add(4 + 2 * (aidx % QSZ as u64) as usize).cast::<u16>().write_volatile(0); // chain head = desc 0
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        avail.add(2).cast::<u16>().write_volatile((aidx.wrapping_add(1) & 0xffff) as u16);
        AVAIL_IDX.store(aidx + 1, Relaxed);
        core::sync::atomic::fence(core::sync::atomic::Ordering::SeqCst);
        let c = CFG.load(Relaxed);
        let notify_at = NOTIFY.load(Relaxed) + u64::from(rd16(c, C_QUEUE_NOTIFY_OFF)) * NOTIFY_MULT.load(Relaxed);
        (notify_at as *mut u32).write_volatile(0);
        let want = (aidx.wrapping_add(1) & 0xffff) as u16;
        let mut done = false;
        for _ in 0..50_000_000 {
            if used.add(2).cast::<u16>().read_volatile() == want {
                done = true;
                break;
            }
            core::hint::spin_loop();
        }
        done && status.read_volatile() == 0
    }
}

pub(super) unsafe fn read(lba: u64, dst: *mut u8) -> bool {
    unsafe { transfer(lba, false, dst) }
}

pub(super) unsafe fn write(lba: u64, src: *const u8) -> bool {
    unsafe { transfer(lba, true, src as *mut u8) }
}
