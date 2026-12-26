//! BerryOS 内存管理子系统（架构无关核心）。
//!
//! Phase 1 Step 2 落地的是**纯 Rust buddy 页帧分配器核心**——刻意满足：
//! - **不持有全局状态**（架构综合纲领 §3 把「全局单例 + UPSafeCell」列为多核隐患）；
//! - **无 `unsafe`**；
//! - **不依赖 `alloc`**（后备由调用方借入的切片承载）。
//!
//! 因此核心算法可完全在 host 上 `cargo test` 覆盖，内核侧（Step 3）只做静态后备 +
//! 一次初始化的薄包装，无需重写算法。
//!
//! 内核 `#![no_std]`：本 crate 在非 test 构建下也是 `no_std`（见下方 cfg_attr）。

#![cfg_attr(not(test), no_std)]
#![allow(clippy::result_unit_err)]

pub mod asid;
pub mod buddy;
pub mod frame;
pub mod memmap;
pub mod ramtop;
pub mod va;

pub use berry_tierface::{MemPolicy, MemoryTier};
pub use buddy::{AllocError, BuddyAllocator, MAX_ORDER};
pub use frame::FrameAllocator;

/// 将字节容量保守下取整换算为 MiB，并饱和钳制到 `u32::MAX`（零溢出、零 panic）。
#[inline]
const fn bytes_to_mib_sat(ram_bytes: usize) -> u32 {
    let mib = (ram_bytes as u64) >> 20;
    if mib > u32::MAX as u64 {
        u32::MAX
    } else {
        mib as u32
    }
}

/// 按实测可用物理 DRAM 字节数推导静态内存能力分级（`M0`–`M4`，单源消费 `berry-tierface`）。
#[inline]
pub const fn memory_tier_for_bytes(ram_bytes: usize) -> MemoryTier {
    let mut caps = berry_tierface::HardwareCaps::zeroed();
    caps.ram_mib = bytes_to_mib_sat(ram_bytes);
    berry_tierface::classify(&caps).memory
}

/// Classify memory from the same cross-layer `HardwareCaps` snapshot consumed
/// by the scheduler and user space.  Keeping this adapter beside
/// [`memory_tier_for_bytes`] prevents `mm` from growing a second RAM-tier table.
#[inline]
pub const fn memory_tier_for_caps(caps: &berry_tierface::HardwareCaps) -> MemoryTier {
    berry_tierface::classify(caps).memory
}

/// 按实测可用物理 DRAM 字节数与运行期内存压力档位推导生效 [`MemPolicy`]（单源消费 `berry-tierface`）。
#[inline]
pub const fn mem_policy_for_bytes(ram_bytes: usize, mem_pressure: u8) -> MemPolicy {
    let mut caps = berry_tierface::HardwareCaps::zeroed();
    caps.ram_mib = bytes_to_mib_sat(ram_bytes);
    let base = berry_tierface::classify(&caps);
    let mut pressure = berry_tierface::RuntimePressure::nominal();
    pressure.mem_pressure = mem_pressure;
    berry_tierface::derive_policies(base, &pressure).mem
}

/// Derive the memory policy from the shared hardware snapshot and pressure
/// input.  This is the caps-shaped counterpart to [`mem_policy_for_bytes`].
#[inline]
pub const fn mem_policy_for_caps(
    caps: &berry_tierface::HardwareCaps,
    mem_pressure: u8,
) -> MemPolicy {
    let base = berry_tierface::classify(caps);
    let mut pressure = berry_tierface::RuntimePressure::nominal();
    pressure.mem_pressure = mem_pressure;
    berry_tierface::derive_policies(base, &pressure).mem
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;
    const GIB: usize = 1024 * MIB;

    #[test]
    fn memory_tier_for_bytes_covers_m0_to_m4() {
        assert_eq!(memory_tier_for_bytes(128 * MIB), MemoryTier::M0Constrained);
        assert_eq!(memory_tier_for_bytes(512 * MIB), MemoryTier::M1Compact);
        assert_eq!(memory_tier_for_bytes(4 * GIB), MemoryTier::M2Standard);
        assert_eq!(memory_tier_for_bytes(8 * GIB), MemoryTier::M3Large);
        assert_eq!(memory_tier_for_bytes(32 * GIB), MemoryTier::M4Massive);
    }

    #[test]
    fn memory_tier_for_bytes_boundaries_and_saturation() {
        assert_eq!(memory_tier_for_bytes(0), MemoryTier::M0Constrained);
        assert_eq!(memory_tier_for_bytes(255 * MIB), MemoryTier::M0Constrained);
        assert_eq!(memory_tier_for_bytes(256 * MIB), MemoryTier::M1Compact);
        assert_eq!(memory_tier_for_bytes(1024 * MIB), MemoryTier::M1Compact);
        assert_eq!(memory_tier_for_bytes(1025 * MIB), MemoryTier::M2Standard);
        assert_eq!(memory_tier_for_bytes(4096 * MIB), MemoryTier::M2Standard);
        assert_eq!(memory_tier_for_bytes(4097 * MIB), MemoryTier::M3Large);
        assert_eq!(memory_tier_for_bytes(16384 * MIB), MemoryTier::M3Large);
        assert_eq!(memory_tier_for_bytes(16385 * MIB), MemoryTier::M4Massive);
        assert_eq!(memory_tier_for_bytes(usize::MAX), MemoryTier::M4Massive);
    }

    #[test]
    fn caps_adapters_share_the_tierface_classifier() {
        let mut caps = berry_tierface::HardwareCaps::zeroed();
        caps.ram_mib = 8192;
        assert_eq!(memory_tier_for_caps(&caps), MemoryTier::M3Large);
        assert_eq!(mem_policy_for_caps(&caps, berry_tierface::MEM_PRESSURE_NONE).max_cached_apps, 24);
    }

    #[test]
    fn mem_policy_nominal_scales_across_all_tiers() {
        let p0 = mem_policy_for_bytes(128 * MIB, berry_tierface::MEM_PRESSURE_NONE);
        let p1 = mem_policy_for_bytes(512 * MIB, berry_tierface::MEM_PRESSURE_NONE);
        let p2 = mem_policy_for_bytes(4 * GIB, berry_tierface::MEM_PRESSURE_NONE);
        let p3 = mem_policy_for_bytes(8 * GIB, berry_tierface::MEM_PRESSURE_NONE);
        let p4 = mem_policy_for_bytes(32 * GIB, berry_tierface::MEM_PRESSURE_NONE);

        assert_eq!(p0.max_cached_apps, 2);
        assert_eq!(p1.max_cached_apps, 4);
        assert_eq!(p2.max_cached_apps, 8);
        assert_eq!(p3.max_cached_apps, 24);
        assert_eq!(p4.max_cached_apps, 48);

        assert_eq!(p0.max_tombstones, 8);
        assert_eq!(p1.max_tombstones, 12);
        assert_eq!(p2.max_tombstones, 24);
        assert_eq!(p3.max_tombstones, 48);
        assert_eq!(p4.max_tombstones, 64);

        assert!(p0.aggressive_discardable);
        assert!(!p1.aggressive_discardable);
        assert!(!p0.dynamic_multibank_meta);
        assert!(!p1.dynamic_multibank_meta);
        assert!(p2.dynamic_multibank_meta);
        assert!(p3.dynamic_multibank_meta);
        assert!(p4.dynamic_multibank_meta);
        assert_eq!(p2.amgrad_debounce_ms, berry_tierface::MEM_DEBOUNCE_NORMAL_MS);
    }

    #[test]
    fn mem_policy_high_pressure_downgrades_monotonically() {
        let nom = mem_policy_for_bytes(8 * GIB, berry_tierface::MEM_PRESSURE_NONE);
        let med = mem_policy_for_bytes(8 * GIB, berry_tierface::MEM_PRESSURE_MED);
        let hi = mem_policy_for_bytes(8 * GIB, berry_tierface::MEM_PRESSURE_HIGH);
        let hi_m4 = mem_policy_for_bytes(32 * GIB, berry_tierface::MEM_PRESSURE_HIGH);

        assert!(med.max_cached_apps <= nom.max_cached_apps);
        assert!(hi.max_cached_apps <= med.max_cached_apps);
        assert!(hi.max_cached_apps <= 1);
        assert_eq!(hi.max_tombstones, 8);
        assert_eq!(med.amgrad_debounce_ms, berry_tierface::MEM_DEBOUNCE_TIGHT_MS);
        assert_eq!(hi.amgrad_debounce_ms, berry_tierface::MEM_DEBOUNCE_TIGHT_MS);
        assert!(med.aggressive_discardable);
        assert!(hi.aggressive_discardable);
        assert!(!hi.dynamic_multibank_meta);
        assert!(!hi.prefer_qos_throttle_over_freeze);

        // 32 GiB (M4) 高压同样严格降档到受限保底策略
        assert!(hi_m4.max_cached_apps <= 1);
        assert_eq!(hi_m4.max_tombstones, 8);
        assert_eq!(hi_m4.amgrad_debounce_ms, berry_tierface::MEM_DEBOUNCE_TIGHT_MS);
        assert!(hi_m4.aggressive_discardable);
        assert!(!hi_m4.dynamic_multibank_meta);
    }

    #[test]
    fn const_eval_tier_and_policy() {
        const T_M2: MemoryTier = memory_tier_for_bytes(4 * GIB);
        const P_HI: MemPolicy = mem_policy_for_bytes(32 * GIB, berry_tierface::MEM_PRESSURE_HIGH);

        assert_eq!(T_M2, MemoryTier::M2Standard);
        assert_eq!(P_HI.amgrad_debounce_ms, berry_tierface::MEM_DEBOUNCE_TIGHT_MS);
        assert!(P_HI.aggressive_discardable);
    }

    // 饱和钳制要钉在「截断会改写读数」的那个点上：MiB 数恰为 2^32 时 `as u32` 截断回绕成 0；
    // 而 usize::MAX 那一点截断后恰是 u32::MAX——只测 usize::MAX 的话，去掉钳制的突变体照样活。
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn bytes_to_mib_sat_floors_and_saturates_at_the_wrap_point() {
        // 下取整：差一字节不到 1 MiB 就是 0
        assert_eq!(bytes_to_mib_sat(MIB - 1), 0);
        assert_eq!(bytes_to_mib_sat(MIB), 1);
        // 饱和点：RAM = 2^52 字节（4 PiB 整）时 MiB 数 = 2^32，恰越过 u32
        const WRAP: usize = 1usize << 52;
        assert_eq!(bytes_to_mib_sat(WRAP - 1), u32::MAX);
        assert_eq!(bytes_to_mib_sat(WRAP), u32::MAX);
        assert_eq!(bytes_to_mib_sat(usize::MAX), u32::MAX);
        // 同一点上分级不许被截断拉回最低档
        assert_eq!(memory_tier_for_bytes(WRAP), MemoryTier::M4Massive);
        assert_eq!(memory_tier_for_bytes(WRAP - 1), MemoryTier::M4Massive);
    }
}
