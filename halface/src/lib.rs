//! berry-halface —— HAL 架构分派壳（P7-x7）：`berry-sched` 的 `hal::` 路径按
//! 目标架构接到对应 HAL crate，消费方源码零 cfg。
//!
//! - aarch64 → `berry-hal-aarch64`（全量面）。
//! - x86_64 → `berry-hal-x86_64`（单核静态内核、生命周期、性能画像和中断路由接口；
//!   默认 PVH 引导仍只运行一个处理器，未启动硬件 AP）。
//!
//! 为什么不是「同名依赖按目标换包」：Cargo 要求同名依赖跨目标同一路径
//!（"Dependency 'hal' has different source paths depending on the build target"），
//! 分派只能在一个 crate 内用 cfg re-export 完成。两臂依赖名互异、各自只在
//! 本架构目标下编入图（aarch64 HAL 的 ARM global_asm 不会在 x86_64 构建里被碰到）。
//!
//! 本 crate 主要承担架构分派；另提供无架构条件的性能画像一次采样桥接，供共享调度器消费。

#![cfg_attr(not(test), no_std)]

#[cfg(target_arch = "aarch64")]
pub use berry_hal_aarch64::*;

#[cfg(target_arch = "x86_64")]
pub use berry_hal_x86_64::*;

use core::sync::atomic::AtomicU32;

/// 只有能按 ASID 保留 TLB 的架构才分配代际表。AArch64 每核独占写，
/// 32 × 65536 × 4 字节在 BSS；x86 单地址空间无对应表项，也不分配占位内存。
#[inline]
pub fn activation_generation(asid: u16) -> Option<&'static AtomicU32> {
    #[cfg(target_arch = "aarch64")]
    {
        static LAST_ACT_GEN: [[AtomicU32; 65536]; smp::MAX_CPUS_V2] =
            [const { [const { AtomicU32::new(0) }; 65536] }; smp::MAX_CPUS_V2];
        Some(&LAST_ACT_GEN[smp::cpu_id()][asid as usize])
    }
    #[cfg(target_arch = "x86_64")]
    {
        let _ = asid;
        None
    }
}

#[cfg(target_arch = "aarch64")]
pub fn cpu_perf_snapshot(cpu: u32) -> (u32, u32, u32) {
    smp::cpu_perf_snapshot(cpu)
}

/// 热控一次更新窄口；两架构都以单个 CAS 同步两字段。
#[inline]
pub fn set_thermal_and_freq(cpu: u32, heat: u32, scale: u32) {
    smp::set_thermal_and_freq(cpu, heat, scale);
}

#[cfg(target_arch = "x86_64")]
pub fn cpu_perf_snapshot(cpu: u32) -> (u32, u32, u32) {
    let p = smp::cpu_perf(cpu);
    (p.capacity, p.thermal_pressure, p.freq_scale)
}
