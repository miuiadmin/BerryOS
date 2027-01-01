//! berry-psface——PSCI 版本门/FEATURES 侦察/能力判纯面（host 钉板）。
//!
//! W3-Q72：`arch/aarch64/src/psci.rs` 的判定段单源外迁：
//! - 探测路由门（EFI 门住 / 非 EL1 门住 / EL1 发探测）；
//! - PSCI_VERSION 编码域（major/minor 16+16 拆装）与最小有效值门
//!   （≥1.0 且非 0xFFFFFFFF——SMCCC -1 符号语义天然排除）；
//! - PSCI_FEATURES(SYSTEM_SUSPEND) 三档现实表（0 = 支持；-1/其它 = 不支持）；
//! - SYSTEM_OFF 能力判（conduit 活 = PSCI_VERSION 有效——0.2 起强制函数，
//!   不查 FEATURES）。
//!
//! 纯面纪律：无 HVC、无原子、无 unsafe——host 可测的路由/域/侦察判。
//! HVC 臂（`hvc_call` asm）、诊断行打印与原子缓存留壳在 HAL psci.rs。

#![cfg_attr(not(test), no_std)]

// ---- PSCI 1.0 fnid 钉板（32 位函数号走 HVC conduit）----
pub const PSCI_VERSION_FNID: u64 = 0x8400_0000;
pub const PSCI_FEATURES_FNID: u64 = 0x8400_000A;
/// PSCI 1.0 `SYSTEM_SUSPEND` = **0xC400_000E**（SMC64/HVC64 形；AArch32 调用者用 0x8400_000E）。
/// 此前写的 0x8400_000C 是 `CPU_DEFAULT_SUSPEND`（已废弃函数）——QEMU 对它回 NOT_SUPPORTED 所以
/// TCG 一直 susp=0 没露馅；真固件上等于永远探不到系统挂起。
pub const PSCI_SYSTEM_SUSPEND_FNID: u64 = 0xC400_000E;
/// PSCI SYSTEM_OFF（0.2 起强制函数——无 PSCI_FEATURES 查询面）。
pub const PSCI_SYSTEM_OFF_FNID: u64 = 0x8400_0008;
/// K3 刀 3-2：`CPU_SUSPEND(power_state, entry_address, context_id)`——per-CPU 空闲深睡。
/// 与 `SYSTEM_SUSPEND`（全系统）不同：这是单核进 retention/power-down，唤醒从 `entry` 续。
pub const PSCI_CPU_SUSPEND_FNID: u64 = 0x8400_0001;

/// K3 刀 3-2：`power_state` **原格式**（PSCI 0.2 §5.4.2 表；v1.0 的扩展格式要 `FEATURES(CPU_SUSPEND)`
/// 返 2 并由 OS 选择才可用——这里只用原格式，兼容面最宽）：`bits[1:0] = power_level`（0 核 / 1 簇 /
/// 2 系统）、`bit[30] = state_type`（0 standby / 1 power down）、`bits[15:2] = state_id`。
/// **此前写反了**（type 放 [1:0]、level 放 [4:2]）——QEMU 不看 power_state 所以一直绿；真固件会把
/// 合成值读成"簇级 standby"。DT 的 `arm,psci-suspend-param` 原值透传后按本格式分类，与此处对齐。
pub const fn power_state_original_format(power_level: u32, state_type: u32) -> u64 {
    ((state_type & 1) as u64) << 30 | (power_level as u64) & 0b11
}

/// 原格式 `power_state` 的 power_level（`bits[1:0]`）。
pub const fn power_state_level(power_state: u64) -> u32 {
    (power_state & 0b11) as u32
}

/// 簇级 power down 的准入律（刀 3-3 前置⑤·簇 refcount）：请求 `power_level ≥ 1`（簇）时，只有当
/// **本簇全部在线成员都已声明入睡**（含本核：`sleeping_after == members`）才允许簇级；否则**降级
/// 为核级**（`power_level 0`）——兄弟核还醒着，簇掉不了电，请求只会被固件拒或白付握手。
/// `members == 0` = 无簇信息 → 簇级一律不放行。纯律，原子计数在 HAL。
pub const fn cluster_level_allowed(requested_level: u32, sleeping_after: u32, members: u32) -> bool {
    if requested_level == 0 {
        return true;
    }
    // members == 0 = 无簇信息：不知道兄弟在哪，簇级一律不放行（不赌）。
    members != 0 && sleeping_after >= members
}

/// 把原格式 `power_state` 的 `power_level` 改成 0（降级到核级；state_type 不动）。
pub const fn demote_to_core_level(power_state: u64) -> u64 {
    power_state & !0b11
}

/// `power_state`（原格式）是否 **standby** 态（`bit[30] state_type == 0`）：PSCI 规定 standby 保上下文、
/// 唤醒后**返调用者**——不需要入口地址/上下文 ID；power down（`state_type == 1`）才从
/// `entry_point` 续。`idle_wait` 的分岔律单源：standby 态现在就能真调 `CPU_SUSPEND`，power down
/// 态等刀 3-3 的 entry stub。
pub const fn power_state_is_standby(power_state: u64) -> bool {
    power_state & (1 << 30) == 0
}

/// K3 刀 3-2：`FEATURES(CPU_SUSPEND)` 返值 → 是否可调。与 SYSTEM_SUSPEND 不同，这是**位掩码**
///（PSCI 1.0：bit0 32 位扩展格式 / bit1 64 位扩展格式 / bit2 OS-initiated 模式）——原格式只要函数在席
/// 就可用，所以任何 ≥ 0 的返值都是"可调"；-1 = 不支持。此前写 `== 0`：TF-A 常返 2（64 位扩展格式），
/// 真板上会被误判成"不支持"、整条 CPU_SUSPEND 空闲链静默关闭。
pub const fn cpu_suspend_supported(features_ret: i64) -> bool {
    features_ret >= 0
}

/// K3 刀 3-2：cstate 级 → `power_state`。表：
/// - depth 0（WFI）→ 不调 suspend（返 None）
/// - depth 1（Core Retention）→ level 0 core, state_type 0 retention
/// - depth 2（Core Off）→ level 0 core, state_type 1 power down
/// - depth ≥ 3（Cluster Off）→ level 1 cluster, state_type 1 power down
///
/// 返 None = 走 wfi。表长由 `CSTATES_MAX`（8）封顶——超过按 ≥3 处理。
pub const fn cstate_power_state(depth: usize) -> Option<u64> {
    match depth {
        0 => None,
        1 => Some(power_state_original_format(0, 0)),
        2 => Some(power_state_original_format(0, 1)),
        _ => Some(power_state_original_format(1, 1)),
    }
}

/// PSCI_VERSION 最小有效值（PSCI 1.0 = 0x00010000）。
pub const PSCI_VERSION_MIN: u32 = 0x0001_0000;

// ---- PSCI_VERSION 编码域（major/minor 16+16）----

/// 版本号 major 域（bits[31:16]）。
pub const fn version_major(ver: u32) -> u32 {
    // PSCI_VERSION：bits[30:16] = 主版本（15 位）、bits[15:0] = 次版本、bit31 保留 0——掩掉保留位。
    (ver >> 16) & 0x7FFF
}

/// 版本号 minor 域（bits[15:0]）。
pub const fn version_minor(ver: u32) -> u32 {
    ver & 0xFFFF
}

/// major/minor 拼装（编码往返）。
pub const fn version_encode(major: u32, minor: u32) -> u32 {
    // bits[30:16] 主版本（15 位）、bits[15:0] 次版本、bit31 保留 0——与 `version_major/minor` 互逆。
    ((major & 0x7FFF) << 16) | (minor & 0xFFFF)
}

/// PSCI_VERSION 有效判（conduit 活证）：
/// - `0xFFFFFFFF`（= -1，NOT_SUPPORTED 的 u32 截断形）一律无效；
/// - 其余 ≥ `PSCI_VERSION_MIN`（1.0）即有效。
///
/// 输入是 HVC 返回 i64 **先截 u32 位型**再判值（HAL 侧截断律：不赌
/// conduit 对 -1 做符号扩展还是零扩展）。
pub const fn version_valid(ver: u32) -> bool {
    ver != u32::MAX && ver >= PSCI_VERSION_MIN
}

// ---- 探测路由门 ----

/// 探测路由三形（HAL `probe` 的判定面）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeRoute {
    /// EFI handoff 路——conduit 归固件管，**不发 HVC**，恒降级
    /// （诊断行 `PSCI susp=0 (EFI handoff)`）。
    EfiGated,
    /// 入口非 EL1 路——HVC 分型未实测，**不发 HVC**，恒降级
    /// （诊断行 `PSCI susp=0 (EL<n>)`）。
    BootElGated(u64),
    /// EL1 路——发 PSCI_VERSION 正向对照。
    Probe,
}

/// 路由判（门住两形先于探测形；`boot_el` 为 boot asm 钉存入口 EL）。
/// 刀 3-4：conduit 进路由律——EL1 走 HVC（QEMU virt `-kernel`）、EL2 + DT 说 smc 走 SMC（真板
/// ATF@EL3）；EL2 + hvc 钉板仍是"分型未实测"门住。
pub const fn probe_route_with(efi_boot: bool, boot_el: u64, conduit_smc: bool) -> ProbeRoute {
    if efi_boot {
        ProbeRoute::EfiGated
    } else if boot_el == 1 || (boot_el == 2 && conduit_smc) {
        ProbeRoute::Probe
    } else {
        ProbeRoute::BootElGated(boot_el)
    }
}

pub const fn probe_route(efi_boot: bool, boot_el: u64) -> ProbeRoute {
    probe_route_with(efi_boot, boot_el, false)
}

// ---- FEATURES 侦察 ----

/// PSCI_FEATURES(SYSTEM_SUSPEND) 侦察判：SMCCC 语义 0 = 支持；
/// -1（NOT_SUPPORTED）或任何非零 = 不支持（TCG 无 FEATURES 实现实测返 -1）。
pub const fn features_suspend_supported(ret: i64) -> bool {
    ret == 0
}

/// SMCCC 有符号错误码（PSCI 0.2+ 实装通用域）。
pub const NOT_SUPPORTED: i64 = -1;
/// SYSTEM_SUSPEND 的 NULL re-entry 参数错（规范要求返 -3；实现行为不可假设）。
pub const INVALID_PARAMETERS: i64 = -3;

/// SYSTEM_OFF 能力判：conduit 活（= PSCI_VERSION 有效）即支持——0.2 起
/// 强制函数不查 FEATURES（比 SYSTEM_SUSPEND 的三档现实表宽：TCG 的
/// susp=0 但 SYSTEM_OFF 在）。
pub const fn off_supported_from(version_ret: u32) -> bool {
    version_valid(version_ret)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod standby_law_tests {
    use super::*;

    #[test]
    fn power_state_standby_law() {
        assert!(power_state_is_standby(power_state_original_format(0, 0)), "core retention = standby");
        assert!(power_state_is_standby(power_state_original_format(1, 0)), "cluster standby 仍是 standby");
        assert!(!power_state_is_standby(power_state_original_format(0, 1)), "core power down");
        assert!(!power_state_is_standby(power_state_original_format(1, 1)), "cluster power down");
        assert!(cstate_power_state(1).is_some_and(power_state_is_standby), "depth 1 走返调用者路径");
        assert_eq!(cstate_power_state(2).is_some_and(power_state_is_standby), false);
        assert_eq!(cstate_power_state(3).is_some_and(power_state_is_standby), false);
        // 真 DT 的 arm,psci-suspend-param 样本（透传后按 bit30 分类）：core-sleep 0x00100000 = standby
        //（返调用者路径，真调）；cluster-sleep 0x40000001 = power down（走入口续跑路径，门关时 wfi）。
        assert!(power_state_is_standby(0x0010_0000));
        assert!(!power_state_is_standby(0x4000_0001));
        assert!(!power_state_is_standby(0xC000_0000), "state-id 全 0 的 power down 仍是 power down");
        // 原格式编码对拍（PSCI 0.2 表）：level 在 [1:0]、type 在 bit30；此前写反的版本在此处红。
        assert_eq!(power_state_original_format(0, 0), 0);
        assert_eq!(power_state_original_format(0, 1), 0x4000_0000);
        assert_eq!(power_state_original_format(1, 1), 0x4000_0001);
        assert_eq!(power_state_level(0x4000_0001), 1);
        assert_eq!(power_state_level(0x4000_0000), 0);
        assert_eq!(demote_to_core_level(0x4000_0001), 0x4000_0000, "降级只清 level 位");
        assert_eq!(demote_to_core_level(0x4000_0001) >> 30, 1, "type 位不动");
    }

    #[test]
    fn probe_route_conduit_law() {
        use crate::{probe_route_with, ProbeRoute};
        assert_eq!(probe_route_with(false, 1, false), ProbeRoute::Probe, "EL1 + HVC（QEMU）");
        assert_eq!(probe_route_with(false, 1, true), ProbeRoute::Probe, "EL1 + SMC（hyp 模式固件）也探");
        assert_eq!(probe_route_with(false, 2, true), ProbeRoute::Probe, "EL2 + SMC（真板 ATF@EL3）");
        assert!(matches!(probe_route_with(false, 2, false), ProbeRoute::BootElGated(2)), "EL2 + HVC 钉板门住");
        assert!(matches!(probe_route_with(false, 3, true), ProbeRoute::BootElGated(3)), "EL3 门住");
        assert_eq!(probe_route_with(true, 1, true), ProbeRoute::EfiGated, "EFI 门优先");
    }

    #[test]
    fn cluster_level_law() {
        // 核级永远放行。
        assert!(cluster_level_allowed(0, 0, 8));
        // 簇级：全员入睡才放行；差一个就降级。
        assert!(cluster_level_allowed(1, 4, 4));
        assert!(!cluster_level_allowed(1, 3, 4));
        assert!(cluster_level_allowed(2, 1, 1));
        // 无簇信息（0）：不知道兄弟在哪——簇级一律不放行。
        assert!(!cluster_level_allowed(1, 1, 0));
        assert!(!cluster_level_allowed(2, 99, 0));
        // 降级只动 power_level 位（bits[4:2]），state_type 保留。
        assert_eq!(demote_to_core_level(power_state_original_format(1, 1)), power_state_original_format(0, 1));
        assert_eq!(demote_to_core_level(power_state_original_format(2, 0)), power_state_original_format(0, 0));
    }
}
