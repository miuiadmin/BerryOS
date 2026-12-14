//! Narrow native storage admission on the high-MMIO EFI layout.
//! The EFI boot disk is port 0. Never reset the controller or start port 0.
use berry_hal_aarch64 as hal;

pub fn controller() -> Option<usize> {
    if !hal::high_mmio() {
        return None;
    }
    const BAR: usize = 0x8a81_0000;
    // Bus 0, device 16, function 0 relative to the validated MCFG base.
    let ecam = if hal::no_uart() {
        0xfedd_e000
    } else {
        0xfedd_d000
    };
    let pci = (hal::KERNEL_VA_BASE + ecam + (16 << 15)) as *const u32;
    // SAFETY: both ECAM and the fixed BAR are within the device-only blocks
    // already mapped for xHCI. Do not touch another layout or enable a device.
    unsafe {
        if pci.read_volatile() != 0x2829_8086
            || pci.add(2).read_volatile() >> 8 != 0x010601
            || pci.add(9).read_volatile() != BAR as u32
            || pci.add(1).read_volatile() & 6 != 6
        {
            return None;
        }
        let regs = (hal::KERNEL_VA_BASE + (BAR & 0x3fff_ffff)) as *const u32;
        let pi = regs.add(3).read_volatile();
        if pi & 3 != 3 || regs.add(0x1a8 / 4).read_volatile() & 15 != 3 {
            return None;
        }
    }
    Some(BAR)
}
