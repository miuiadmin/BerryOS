//! PVH v1 on QEMU PC. Firmware tables and the startup page must fit the
//! existing first-GiB identity map; EFI never enters this module.
use crate::sched_hal::apic::{madt, ApicMap};
use core::ptr;

pub const SIPI_PAGE: usize = 0x8000;
const LIMIT: usize = 1 << 30;

fn bytes(pa: usize, size: usize) -> Option<&'static [u8]> {
    if pa < 0x400 || pa.checked_add(size)? > LIMIT {
        return None;
    }
    // SAFETY: PVH firmware-owned records, read only during discovery, before
    // the AP bootstrap or any other writer can use the low-memory page.
    Some(unsafe { core::slice::from_raw_parts(pa as *const u8, size) })
}

fn checksum(data: &[u8]) -> bool {
    data.iter().fold(0u8, |a, b| a.wrapping_add(*b)) == 0
}

fn dword(data: &[u8]) -> usize {
    u32::from_le_bytes(data[..4].try_into().unwrap()) as usize
}

fn qword(data: &[u8]) -> usize {
    u64::from_le_bytes(data[..8].try_into().unwrap()) as usize
}

fn rsdp_at(pa: usize) -> Option<(usize, usize)> {
    let r = bytes(pa, 20)?;
    if &r[..8] != b"RSD PTR " || !checksum(r) {
        return None;
    }
    if r[15] >= 2 {
        let r = bytes(pa, 36)?;
        let len = dword(&r[20..]);
        if !(36..=4096).contains(&len) || !checksum(bytes(pa, len)?) {
            return None;
        }
        let xsdt = qword(&r[24..]);
        if xsdt != 0 {
            return Some((xsdt, 8));
        }
    }
    Some((dword(&r[16..]), 4))
}

fn root(si: &[u8]) -> Option<(usize, usize)> {
    let rsdp = qword(&si[32..]);
    if rsdp != 0 {
        return rsdp_at(rsdp);
    }
    // SeaBIOS PVH option ROM may leave rsdp_paddr zero. ACPI 1.0 search:
    // first KiB of the EBDA, then the 16-byte boundaries in the BIOS area.
    let ebda = unsafe { ptr::read_volatile(0x40e as *const u16) } as usize * 16;
    if (0x80000..=0x9fc00).contains(&ebda) {
        if let Some(r) = (ebda..ebda + 1024).step_by(16).find_map(rsdp_at) {
            return Some(r);
        }
    }
    (0xe0000..0x100000).step_by(16).find_map(rsdp_at)
}

fn table(pa: usize, signature: &[u8; 4]) -> Option<&'static [u8]> {
    let header = bytes(pa, 36)?;
    let len = dword(&header[4..]);
    if &header[..4] != signature || !(36..=65536).contains(&len) {
        return None;
    }
    bytes(pa, len)
}

/// 根表（XSDT/RSDT）与条目步长；校验和/尺寸不合格 → None。
fn root_table(start_info: usize) -> Option<(&'static [u8], usize)> {
    let si = bytes(start_info, 56)?;
    let (pa, stride) = root(si)?;
    let r = table(pa, if stride == 8 { b"XSDT" } else { b"RSDT" })?;
    if !checksum(r) || (r.len() - 36) % stride != 0 {
        return None;
    }
    Some((r, stride))
}
/// HPET 表（ACPI §5.2.24）：36 字节头 + 事件定时器块 16 字节——[0..4) Block ID，
/// [4] GAS 地址空间（0 = 系统内存，1 = 系统 I/O）、[8..16) 64 位地址。只接受内存型、
/// 4K 对齐、落在 < 4 GiB 的 MMIO 高区的基址（QEMU pc 与真机都是 0xFED00000）。
pub fn hpet_base(start_info: usize) -> Option<usize> {
    let (root, stride) = root_table(start_info)?;
    let hpet = root[36..].chunks_exact(stride).find_map(|entry| {
        let pa = if stride == 8 { qword(entry) } else { dword(entry) };
        table(pa, b"HPET")
    })?;
    if hpet.len() < 52 || hpet[40] != 0 {
        return None;
    }
    let addr = qword(&hpet[44..]);
    if addr & 0xFFF != 0 || !(0xF000_0000..0x1_0000_0000).contains(&addr) {
        return None;
    }
    Some(addr)
}
pub fn discover(start_info: usize, bsp: u32) -> Result<ApicMap, &'static str> {
    let (root, stride) = root_table(start_info).ok_or("no ACPI RSDP / bad root")?;
    let madt = root[36..]
        .chunks_exact(stride)
        .find_map(|entry| {
            let pa = if stride == 8 {
                qword(entry)
            } else {
                dword(entry)
            };
            table(pa, b"APIC")
        })
        .ok_or("no MADT")?;
    madt::xapic_map(madt, bsp)
}

/// The direct `-kernel` probe has no modules or command line payload. Refuse
/// to write the trampoline if PVH does not describe that full page as RAM.
pub fn check_page(start_info: usize) -> Result<(), &'static str> {
    let si = bytes(start_info, 56).ok_or("bad PVH start info")?;
    let count = dword(&si[48..]);
    let map = qword(&si[40..]);
    let end = SIPI_PAGE + 4096;
    let overlaps = |pa: usize, n: usize| pa < end && pa.saturating_add(n) > SIPI_PAGE;
    if count > 256
        || overlaps(start_info, 56)
        || overlaps(map, count * 24)
        || dword(&si[12..]) != 0
        || overlaps(qword(&si[24..]), 4096)
    {
        return Err("unsafe PVH startup page");
    }
    let records = bytes(map, count * 24).ok_or("bad PVH memory map")?;
    let mut usable = false;
    for entry in records.chunks_exact(24) {
        let start = qword(entry);
        let size = qword(&entry[8..]);
        if overlaps(start, size) {
            if dword(&entry[16..]) != 1 || start > SIPI_PAGE || start.saturating_add(size) < end {
                return Err("reserved PVH startup page");
            }
            usable = true;
        }
    }
    usable.then_some(()).ok_or("startup page outside PVH RAM")
}
