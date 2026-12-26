//! Early AArch64 FDT hand-off.
//!
//! The non-QEMU Linux/Android Image entry passes the runtime DTB physical
//! address in x0.  The address is carried unchanged through the low-half entry,
//! then parsed at the first high-half Rust point into one bounded immutable
//! topology snapshot.  It deliberately contains no SoC or board address
//! constants; those are selected from DT compatible/reg properties.

pub use berry_dtbface::{
    parse_early_plan, parse_early_platform_plan, EarlyPlatformPlan, EarlyPsci,
    EarlyPsciMethod, EarlyUartKind, MemRegion, RegRegion, EARLY_MAX_DRAM_BANKS,
    EARLY_MAX_NOMAP_HOLES, EARLY_MAX_PATH, EARLY_MAX_USABLE_BANKS,
};

const DTB_MAX: usize = 64 * 1024;
const FDT_MAGIC: u32 = 0xD00D_FEED;

/// Parse and retain a runtime DTB at the first high-half Rust point.  A
/// malformed/truncated tree returns `false`; callers keep the QEMU path
/// unchanged and the consumer emits the loud degradation.
///
/// # Safety
/// `dtb_pa` must point at readable boot memory; called once by the single-core
/// boot path before allocator initialization.
pub unsafe fn capture_from_pa(dtb_pa: usize) -> bool {
    parse_from_pa(dtb_pa).is_some()
}

/// Parse a DTB physical pointer into a bounded plan without retaining any
/// global storage.  The caller owns the short-lived plan and may install only
/// the runtime MMIO fields it needs; this keeps QEMU's established BSS geometry
/// byte-stable.
pub unsafe fn parse_from_pa(dtb_pa: usize) -> Option<EarlyPlatformPlan> {
    if dtb_pa == 0 {
        return None;
    }
    // The first eight bytes are enough to validate the magic and obtain the
    // bounded totalsize before constructing the complete byte slice.
    let head = unsafe { core::slice::from_raw_parts(dtb_pa as *const u8, 8) };
    if berry_dtbface::rd32(head, 0) != Some(FDT_MAGIC) {
        return None;
    }
    let total = match berry_dtbface::rd32(head, 4) {
        Some(n) if (40..=DTB_MAX as u32).contains(&n) => n as usize,
        _ => return None,
    };
    let bytes = unsafe { core::slice::from_raw_parts(dtb_pa as *const u8, total) };
    parse_early_platform_plan(bytes)
}
