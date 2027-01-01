//! psface host 钉板（W3-Q72）——PSCI 版本门/路由门/FEATURES 侦察全表。

use crate::*;

// ---- 版本编码域：major/minor 拆装往返 ----

#[test]
fn version_encode_decode_roundtrip() {
    // PSCI 规范实锚：1.0 = 0x00010000；0.2 = 0x00000002（SYSTEM_OFF 强制线）。
    assert_eq!(version_encode(1, 0), 0x0001_0000);
    assert_eq!(version_encode(0, 2), 0x0000_0002);
    assert_eq!(version_encode(1, 1), 0x0001_0001);
    // 主版本 15 位（bits[30:16]，bit31 保留 0）——超界在编码侧钳掉，拆装往返在 15 位内逐点成立。
    assert_eq!(version_encode(0x8000, 1), 0x0000_0001, "主版本超 15 位钳掉");
    assert_eq!(version_encode(0xFFFF, 0xFFFF), 0x7FFF_FFFF);
    // 边角采样拆装往返（全域笛卡尔过大，取边角 + 步进扫描）。
    for major in [0u32, 1, 2, 0x7FFE, 0x7FFF] {
        for minor in [0u32, 1, 2, 0x7FFF, 0x8000, 0xFFFE, 0xFFFF] {
            let ver = version_encode(major, minor);
            assert_eq!(version_major(ver), major);
            assert_eq!(version_minor(ver), minor);
        }
    }
    // 步进扫描：连续 65536 值拆装恒等 + 拼装幂等。
    for v in 0u32..=0xFFFF {
        let m = version_major(v);
        let n = version_minor(v);
        assert!(m <= 0xFFFF && n <= 0xFFFF);
        assert_eq!(version_encode(m, n), v);
    }
}

#[test]
fn version_encode_masks_overflow_fields() {
    // 敌意超宽入参：域外位被掩掉（拼装不回卷不进位）；主版本 15 位（bit31 保留）。
    assert_eq!(version_encode(0x1_0001, 0x2_0003), 0x0001_0003);
    assert_eq!(version_encode(0x8000, 0), 0, "主版本 bit15 是保留位 31 的来源——掩掉");
    assert_eq!(version_encode(u32::MAX, u32::MAX), 0x7FFF_FFFF);
}

// ---- 版本有效门 ----

#[test]
fn version_valid_gate() {
    // 三锚：1.0 恰过、0xFFFF（0.FFFF）恰拒、-1 截断形一律拒。
    assert!(version_valid(0x0001_0000));
    assert!(!version_valid(0x0000_FFFF));
    assert!(!version_valid(0xFFFF_FFFF));
    // 边角：0 拒（无 conduit 假返回）、0x00010001 过、u32::MAX 拒。
    assert!(!version_valid(0));
    assert!(version_valid(0x0001_0001));
    assert!(!version_valid(u32::MAX));
    // 全域扫描钉死单调分界：[0, 0xFFFF] 拒 / [0x10000, 0xFFFFFFFE] 过 / MAX 拒。
    for v in 0u32..=0xFFFF {
        assert!(!version_valid(v), "v={v:#x} 应拒");
    }
    for v in 0x0001_0000..=0xFFFF_FFFE {
        if v % 0x0100_0000 == 0 || v == 0x0001_0000 || v == 0xFFFF_FFFE {
            assert!(version_valid(v), "v={v:#x} 应过");
        }
    }
}

#[test]
fn version_valid_sign_semantics() {
    // SMCCC -1 的两种截断面：i64 -1 as u32 = 0xFFFFFFFF；零扩展 0x00000000FFFFFFFF
    // 同值——「先截 u32 再判」律下无歧义。i64 正值高位垃圾同理被截断律吸收。
    let ret: i64 = -1;
    assert_eq!(ret as u32, 0xFFFF_FFFF);
    assert!(!version_valid(ret as u32));
    // 高 32 位非零但低位域有效：截断后应过（不赌 conduit 位扩展行为）。
    let garbage_high: i64 = 0x1_0000_0001;
    assert_eq!(garbage_high as u32, 0x0000_0001);
    assert!(!version_valid(garbage_high as u32)); // 1 < 1.0 仍拒
    let garbage_high_valid: i64 = 0x1_0001_0000;
    assert_eq!(garbage_high_valid as u32, 0x0001_0000);
    assert!(version_valid(garbage_high_valid as u32)); // 截断后 = 1.0 恰过
}

// ---- 探测路由门 ----

#[test]
fn probe_route_gate_order() {
    // 门住两形先于探测形：EFI 门优先级最高（efi_boot ∧ boot_el==1 仍 EFI 门）。
    assert_eq!(probe_route(true, 1), ProbeRoute::EfiGated);
    assert_eq!(probe_route(true, 2), ProbeRoute::EfiGated);
    assert_eq!(probe_route(true, 0), ProbeRoute::EfiGated);
    // 非 EL1 门：EL2/EL0/EL3 各形。
    assert_eq!(probe_route(false, 2), ProbeRoute::BootElGated(2));
    assert_eq!(probe_route(false, 0), ProbeRoute::BootElGated(0));
    assert_eq!(probe_route(false, 3), ProbeRoute::BootElGated(3));
    // EL1 唯一探测形。
    assert_eq!(probe_route(false, 1), ProbeRoute::Probe);
}

#[test]
fn probe_route_gate_implies_no_hvc() {
    // 门住形 = 零 HVC 零副作用（类型层面只携带 EL，无探测参数）。
    for (efi, el) in [(true, 1u64), (true, 2), (false, 2), (false, 0), (false, 3)] {
        match probe_route(efi, el) {
            ProbeRoute::EfiGated => assert!(efi),
            ProbeRoute::BootElGated(e) => {
                assert!(!efi);
                assert_ne!(e, 1);
            }
            ProbeRoute::Probe => {
                assert!(!efi);
                assert_eq!(el, 1);
            }
        }
    }
}

// ---- FEATURES 侦察 ----

#[test]
fn features_scout_table() {
    // 三档现实表：0 = 支持；-1 = TCG 实测拒；其它非零 = 不支持。
    assert!(features_suspend_supported(0));
    assert!(!features_suspend_supported(-1));
    assert!(!features_suspend_supported(1));
    assert!(!features_suspend_supported(-3));
    assert!(!features_suspend_supported(i64::MIN));
    assert!(!features_suspend_supported(i64::MAX));
}

// ---- SYSTEM_OFF 能力判 ----

#[test]
fn off_supported_conduit_alive_semantics() {
    // conduit 活 = PSCI_VERSION 有效（0.2 起强制函数不查 FEATURES）——
    // 比 susp 三档表宽：TCG version 有效但 FEATURES -1 → off=1 susp=0。
    // PSCI_VERSION 布局：主版本在 bits[30:16]（15 位），保留位 31 不计入。
    assert_eq!(crate::version_major(0x0001_0001), 1);
    assert_eq!(crate::version_major(0x0001_0001), 1);
    assert_eq!(crate::version_major(0x0000_0002), 0, "0.2");
    assert_eq!(crate::version_major(0x8001_0000), 1, "保留位 31 掩掉");
    assert_eq!(crate::version_minor(0x0001_0001), 1);
    assert_eq!(crate::version_major(0x7FFF_FFFF), 0x7FFF, "15 位满");
    assert!(off_supported_from(0x0001_0000));
    assert!(!off_supported_from(0xFFFF_FFFF));
    assert!(!off_supported_from(0x0000_FFFF));
    // 与 susp 判的独立性：version 有效 + FEATURES 拒 → off 过 susp 拒。
    let ver = 0x0001_0000u32;
    assert!(off_supported_from(ver));
    assert!(!features_suspend_supported(-1));
}

// ---- 常量冻结锚 ----

#[test]
fn frozen_constants() {
    // PSCI 1.0 fnid（32 位函数号域 0x84000000+）+ SMCCC 错码锚。
    assert_eq!(PSCI_VERSION_FNID, 0x8400_0000);
    assert_eq!(PSCI_FEATURES_FNID, 0x8400_000A);
    // PSCI 1.0 表：SYSTEM_SUSPEND = 0xC400_000E（此前 0x8400_000C 是 CPU_DEFAULT_SUSPEND）。
    assert_eq!(PSCI_SYSTEM_SUSPEND_FNID, 0xC400_000E);
    assert_eq!(PSCI_SYSTEM_OFF_FNID, 0x8400_0008);
    assert_eq!(PSCI_VERSION_MIN, 0x0001_0000);
    assert_eq!(NOT_SUPPORTED, -1);
    assert_eq!(INVALID_PARAMETERS, -3);
}

// ── K3 刀 3-2：CPU_SUSPEND 的 power_state 映射与门 ────────────────────────────

#[test]
fn cstate_power_state_three_tiers_and_wfi_none() {
    use crate::{cstate_power_state};
    assert_eq!(cstate_power_state(0), None, "depth 0 = wfi，不调 suspend");
    // PSCI 0.2 原格式：level 在 bits[1:0]、state_type 在 bit30（此前写反——QEMU 不看 power_state 所以绿）。
    assert_eq!(cstate_power_state(1), Some(0), "C1 retention: level0/standby");
    assert_eq!(cstate_power_state(2), Some(0x4000_0000), "C2 core off: level0/power down");
    assert_eq!(cstate_power_state(3), Some(0x4000_0001), "C3 cluster off: level1/power down");
    assert_eq!(cstate_power_state(7), Some(0x4000_0001), "超表按 cluster off");
}

#[test]
fn power_state_original_format_encoding() {
    use crate::power_state_original_format as f;
    // PSCI 0.2 原格式表：bits[1:0] = power_level，bit[30] = state_type（0 standby / 1 power down）。
    assert_eq!(f(0, 0), 0);
    assert_eq!(f(0, 1), 0x4000_0000, "core power down");
    assert_eq!(f(1, 0), 1, "cluster standby");
    assert_eq!(f(1, 1), 0x4000_0001, "cluster power down");
    assert_eq!(f(2, 1), 0x4000_0002, "level 2 系统 power down");
    assert_eq!(f(3, 1), 0x4000_0003, "level 3（系统级）");
    assert_eq!(f(8, 4), 0, "超界：level 钳到 [1:0]（8 → 0）、type 取 bit0（4 → 0）");
}

#[test]
fn cpu_suspend_gate_same_law_as_system_suspend() {
    use crate::{cpu_suspend_supported, PSCI_CPU_SUSPEND_FNID};
    // FEATURES(CPU_SUSPEND) 是位掩码（bit0 32 位扩展 / bit1 64 位扩展 / bit2 OSI）：原格式只要函数
    // 在席就可用——任何 ≥ 0 都可调；负数是 SMCCC 错误码。此前钉 `== 0` 会把 TF-A 常见的 2 误判成不支持。
    assert!(cpu_suspend_supported(0), "原格式");
    assert!(cpu_suspend_supported(1), "32 位扩展格式位");
    assert!(cpu_suspend_supported(2), "64 位扩展格式位（TF-A 常见）");
    assert!(cpu_suspend_supported(7), "三位全置");
    assert!(!cpu_suspend_supported(-1), "-1 NOT_SUPPORTED");
    assert!(!cpu_suspend_supported(-3), "-3 DENIED");
    assert_eq!(PSCI_CPU_SUSPEND_FNID, 0x8400_0001, "SVC32 调用约定 0x84 + CPU_SUSPEND 号 1");
}
