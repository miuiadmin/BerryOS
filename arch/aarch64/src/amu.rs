//! ARMv8.4-AMUv1（Activity Monitors Unit v1）免陷入微架构与频率不变性驱动。
//!
//! 硬件背景：
//! - ARMv8.4-AMUv1 提供 4 个架构化 Group-0 自由运行 64 位只读计数器（EL3 固件启用，
//!   EL1/EL0 零陷入直读，无 PMU 计数器争抢与中断开销）：
//!   * `AMEVCNTR00_EL0`（`S3_3_C13_C4_0`）：核心周期计数（core cycles，随 DVFS 变化）
//!   * `AMEVCNTR01_EL0`（`S3_3_C13_C4_1`）：恒定参考周期计数（const cycles，恒频）
//!   * `AMEVCNTR02_EL0`（`S3_3_C13_C4_2`）：退休指令数（instructions retired）
//!   * `AMEVCNTR03_EL0`（`S3_3_C13_C4_3`）：访存停顿周期数（memory stall cycles）
//! - 探测门控：[`probe_and_init`] 读取 `ID_AA64PFR0_EL1[47:44]`（AMU 扩展版本字段），
//!   仅当字段值 `>= 1` 时置位 `AMU_PRESENT`。QEMU Cortex-A72（ARMv8.0-A，AMU=0）上
//!   `AMU_PRESENT` 保持 `false`，[`read_sample`] 直接返回 `None`，绝不执行任何 AMU
//!   系统寄存器指令（100% 免疫 UNDEFINED trap）。
//! - 汇编兼容：使用数字系统寄存器编码 `S3_3_C13_C4_0..3`，在默认 `armv8-a` 目标下无需
//!   `+amu` 特性即可汇编通过。
//! - 频率不变性：[`freq_scale_q10`] 以纯整数 `u128` 定点算术将 `(Δcore, Δconst)` 换算为
//!   Q10 频率缩放因子（`1..=1024`，零浮点、零溢出、零 panic）。

use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

/// AMUv1 Group-0 四路架构化自由运行计数器快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AmuSample {
    /// 核心时钟周期计数（`AMEVCNTR00_EL0` / `S3_3_C13_C4_0`）。
    pub core_cycles: u64,
    /// 恒定参考时钟周期计数（`AMEVCNTR01_EL0` / `S3_3_C13_C4_1`）。
    pub const_cycles: u64,
    /// 退休指令计数（`AMEVCNTR02_EL0` / `S3_3_C13_C4_2`）。
    pub inst_retired: u64,
    /// 访存停顿周期计数（`AMEVCNTR03_EL0` / `S3_3_C13_C4_3`）。
    pub mem_stall_cycles: u64,
}

/// 硬件 AMUv1 在席标志（由 [`probe_and_init`] 在启动探测窗单次置位）。
static AMU_PRESENT: AtomicBool = AtomicBool::new(false);

/// 探测当前处理器是否实现 ARMv8.4-AMUv1 并更新在席状态。
///
/// 安全读取 `ID_AA64PFR0_EL1` bits `[47:44]`（ARMv8.0-A 起架构常驻）：
/// - 若 `>= 1`，置位 `AMU_PRESENT = true` 并返回 `true`；
/// - 否则保持 `false` 并返回 `false`（QEMU Cortex-A72 AMU=0 路径安全无陷入）。
pub fn probe_and_init() -> bool {
    let pfr0: u64;
    // SAFETY: ID_AA64PFR0_EL1 为 ARMv8.0-A 起所有 EL1 处理器必配的只读标识寄存器。
    unsafe {
        asm!(
            "mrs {}, id_aa64pfr0_el1",
            out(reg) pfr0,
            options(nostack, preserves_flags),
        );
    }
    let amu_ver = (pfr0 >> 44) & 0xF;
    if amu_ver >= 1 {
        AMU_PRESENT.store(true, Ordering::Release);
        true
    } else {
        false
    }
}

/// 返回硬件 AMUv1 是否已探测在席。
#[inline]
pub fn is_present() -> bool {
    AMU_PRESENT.load(Ordering::Acquire)
}

/// 采样 4 个 AMUv1 Group-0 架构计数器。
///
/// 若 `!is_present()` 直接返回 `None`（绝不触碰任何 AMU 系统寄存器）；
/// 在席时以原始数字 sysreg 编码背靠背采样 `S3_3_C13_C4_0..3`，最小化
/// `core_cycles` 与 `const_cycles` 之间的采样偏斜。
pub fn read_sample() -> Option<AmuSample> {
    if !is_present() {
        return None;
    }
    let core_cycles: u64;
    let const_cycles: u64;
    let inst_retired: u64;
    let mem_stall_cycles: u64;
    // SAFETY: 由上方 `is_present()`（ID_AA64PFR0_EL1[47:44] >= 1）门控；
    // 四条数字编码对应架构化只读 Group-0 计数器（AMEVCNTR00..03_EL0），
    // 在基线 `armv8-a` 目标下无需 `+amu` 即可正确编码。
    unsafe {
        asm!(
            "mrs {0}, S3_3_C13_C4_0",
            "mrs {1}, S3_3_C13_C4_1",
            "mrs {2}, S3_3_C13_C4_2",
            "mrs {3}, S3_3_C13_C4_3",
            out(reg) core_cycles,
            out(reg) const_cycles,
            out(reg) inst_retired,
            out(reg) mem_stall_cycles,
            options(nostack, preserves_flags),
        );
    }
    Some(AmuSample {
        core_cycles,
        const_cycles,
        inst_retired,
        mem_stall_cycles,
    })
}

/// 纯整数硬件频率不变性缩放因子（Q10 定点，`1..=1024`）。
///
/// 计算：
/// `scale = (delta_core * const_freq_khz * 1024) / (delta_const * max_freq_khz)`，
/// 并钳位到 `1..=1024`（`1024` 表示 100% 满频）。
///
/// - 计数器差值使用 `wrapping_sub`，64 位自然回绕安全；
/// - 中间乘积使用 `u128`（分子最大 `< 2^106`、分母最大 `< 2^96`），全域无溢出；
/// - 当 `delta_const == 0 || max_freq_khz == 0 || const_freq_khz == 0`（无有效时间窗或
///   未配置频率）时返回中性标称值 `1024`，避免除零并保持上层 PELT 记账安全。
pub const fn freq_scale_q10(
    prev: AmuSample,
    cur: AmuSample,
    max_freq_khz: u32,
    const_freq_khz: u32,
) -> u32 {
    let delta_const = cur.const_cycles.wrapping_sub(prev.const_cycles);
    if delta_const == 0 || max_freq_khz == 0 || const_freq_khz == 0 {
        return 1024;
    }
    let delta_core = cur.core_cycles.wrapping_sub(prev.core_cycles);
    let num = (delta_core as u128) * (const_freq_khz as u128) * 1024u128;
    let den = (delta_const as u128) * (max_freq_khz as u128);
    let raw = num / den;
    if raw < 1 {
        1
    } else if raw > 1024 {
        1024
    } else {
        raw as u32
    }
}

// ---- 编译期钉板（const 求值，零运行时成本）----
const _: () = {
    let base = AmuSample {
        core_cycles: 1_000,
        const_cycles: 2_000,
        inst_retired: 0,
        mem_stall_cycles: 0,
    };
    // 满频：max=2GHz, const=1GHz, delta_core=2M, delta_const=1M => 1024
    let full = AmuSample {
        core_cycles: 1_000 + 2_000_000,
        const_cycles: 2_000 + 1_000_000,
        inst_retired: 0,
        mem_stall_cycles: 0,
    };
    assert!(freq_scale_q10(base, full, 2_000_000, 1_000_000) == 1024);

    // 半频：1GHz / 2GHz => 512
    let half = AmuSample {
        core_cycles: 1_000 + 1_000_000,
        const_cycles: 2_000 + 1_000_000,
        inst_retired: 0,
        mem_stall_cycles: 0,
    };
    assert!(freq_scale_q10(base, half, 2_000_000, 1_000_000) == 512);

    // 超频（Turbo 2.4GHz）钳位到 1024
    let turbo = AmuSample {
        core_cycles: 1_000 + 2_400_000,
        const_cycles: 2_000 + 1_000_000,
        inst_retired: 0,
        mem_stall_cycles: 0,
    };
    assert!(freq_scale_q10(base, turbo, 2_000_000, 1_000_000) == 1024);

    // 极低核心周期（delta_core=0, delta_const>0）钳位到 1
    let stalled = AmuSample {
        core_cycles: 1_000,
        const_cycles: 2_000 + 1_000_000,
        inst_retired: 0,
        mem_stall_cycles: 0,
    };
    assert!(freq_scale_q10(base, stalled, 2_000_000, 1_000_000) == 1);

    // 零分母防御（delta_const=0 / max_freq=0 / const_freq=0）返回 1024
    assert!(freq_scale_q10(base, base, 2_000_000, 1_000_000) == 1024);
    assert!(freq_scale_q10(base, half, 0, 1_000_000) == 1024);
    assert!(freq_scale_q10(base, half, 2_000_000, 0) == 1024);

    // 64 位回绕安全：prev 贴近 u64::MAX，cur 跨越回绕点
    let wrap_prev = AmuSample {
        core_cycles: u64::MAX - 999,
        const_cycles: u64::MAX - 999,
        inst_retired: 0,
        mem_stall_cycles: 0,
    };
    let wrap_cur = AmuSample {
        core_cycles: 1_000, // delta = 2000
        const_cycles: 1_000, // delta = 2000
        inst_retired: 0,
        mem_stall_cycles: 0,
    };
    assert!(freq_scale_q10(wrap_prev, wrap_cur, 2_000_000, 1_000_000) == 512);
};
