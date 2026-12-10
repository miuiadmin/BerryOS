//! `berry-asidface` 宿主机完备性测试钉板（F0-2）。

use berry_asidface::{
    contextidr_decode, contextidr_encode, tcr_as_config, AsidState, ASID_SHIFT,
    CONTEXTIDR_PROCID_MASK, TCR_AS_BIT,
};

#[test]
fn contextidr_round_trip_survives_armv8_0_procid_width() {
    // 全部 65536 个号：按 ARMv8.0 的 PROCID 位宽（高 8 位读不回）读回后仍是原号。
    for asid in 0..=u16::MAX {
        let read_back = contextidr_encode(asid) & CONTEXTIDR_PROCID_MASK;
        assert_eq!(contextidr_decode(read_back), asid, "CONTEXTIDR 环回须对 16 位号全成立");
    }
}

#[test]
fn contextidr_old_shift_encoding_loses_high_bits() {
    // 判例钉：早先的 `asid << 13` 编码在 16 位号上回不来（高 5 位落进 RES0 域）——
    // 编码律一旦退回移位形，这条与上一条同时红。
    for asid in [0x0800u16, 0x0801, 0xF321, u16::MAX] {
        let old = ((asid as u64) << 13) & CONTEXTIDR_PROCID_MASK;
        assert_ne!((old >> 13) as u16, asid, "旧移位编码在号 {asid} 上必然丢高位");
    }
    // 8 位号两种编码等价——旧编码当初只按 8 位号论证过。
    for asid in 0..=0x00FFu16 {
        let old = ((asid as u64) << 13) & CONTEXTIDR_PROCID_MASK;
        assert_eq!((old >> 13) as u16, contextidr_decode(contextidr_encode(asid)));
    }
}

#[test]
fn tcr_as_and_shift_law() {
    // 8 位与 16 位 ASID 在 TTBR0_EL1 / TLBI ASIDE1 中起始位均为 48（严禁 8 位移 56）。
    assert_eq!(ASID_SHIFT, 48);
    // ID_AA64MMFR0_EL1.ASIDBits = 0 → 8 位，TCR.AS = 0。
    assert_eq!(tcr_as_config(0x00), (8, 0));
    // ID_AA64MMFR0_EL1.ASIDBits = 2 → 16 位，TCR.AS = 1<<36。
    assert_eq!(tcr_as_config(0x20), (16, TCR_AS_BIT));
    // 保留值保守退化 8 位。
    assert_eq!(tcr_as_config(0x10), (8, 0));
    assert_eq!(tcr_as_config(0xF0), (8, 0));
}

#[test]
fn rejects_invalid_width() {
    assert!(AsidState::new(0).is_none());
    assert!(AsidState::new(13).is_none());
    assert!(AsidState::new(32).is_none());
}

#[test]
fn width8_never_collides_with_live_or_pinned_across_1000_rolls() {
    let mut s = AsidState::new(8).unwrap();
    // 常驻进程（如 svcmgr=1、fsmgr=2、vnet=3）永久存活不释放。
    assert_eq!(s.alloc(&[]), Some((1, false)));
    assert_eq!(s.alloc(&[]), Some((2, false)));
    assert_eq!(s.alloc(&[]), Some((3, false)));

    // 额外在双核上钉死 ASID 42 与 200（模拟核上延迟切换残影）。
    let pinned = [42u16, 200u16];

    let mut rolls = 0usize;
    let mut gen_prev = s.generation();
    while rolls < 1000 {
        let (id, rolled) = s.alloc(&pinned).expect("每次单短命进程必可分配");
        assert_ne!(id, 0, "永不发保留号 0");
        assert!(id > 3, "永不撞常驻存活号 1..=3，got {id}");
        assert_ne!(id, 42, "永不发核0钉死号 42");
        assert_ne!(id, 200, "永不发核1钉死号 200");
        if rolled {
            rolls += 1;
            assert!(s.generation() > gen_prev);
            gen_prev = s.generation();
        }
        // 短命子进程退出释放。
        s.free(id);
    }
    assert_eq!(s.active_count(), 3);
}

#[test]
fn width8_exhaustion_returns_none_and_recovers_on_free() {
    let mut s = AsidState::new(8).unwrap();
    for expected in 1u16..=254 {
        assert_eq!(s.alloc(&[]), Some((expected, false)));
    }
    assert_eq!(s.alloc(&[]), Some((255, true)));
    assert_eq!(s.active_count(), 255);
    // 全部 255 个可用号在用：第 256 次必须诚实返 None，绝不撞号！
    assert_eq!(s.alloc(&[]), None);

    // 释放 100 号，但它当前仍在 CPU1 钉死 → 仍不可分配（返 None）。
    s.free(100);
    assert_eq!(s.active_count(), 254);
    assert_eq!(s.alloc(&[100]), None);

    // CPU1 切走解除钉死后，100 号即可安全分配。
    let (reused, _) = s.alloc(&[]).expect("解除钉死后应可分配 100");
    assert_eq!(reused, 100);
    assert_eq!(s.active_count(), 255);
}

#[test]
fn width16_full_sweep_and_force_near_roll() {
    let mut s = AsidState::new(16).unwrap();
    assert_eq!(s.alloc(&[]), Some((1, false)));
    s.force_near_roll();
    // 65535 空闲时，force_near_roll 后首调发 65535 且 rolled=true。
    assert_eq!(s.alloc(&[]), Some((0xFFFF, true)));
    // 紧接着下一次回绕跳过存活的 1 号，精准发 2 号！
    assert_eq!(s.alloc(&[]), Some((2, false)));

    // 若 65535 已被占用，force_near_roll 后首调仍跨回卷发 3 号且 rolled=true！
    s.force_near_roll();
    assert_eq!(s.alloc(&[]), Some((3, true)));

    // 释放 0 号或重复释放均为安全无害空操作。
    s.free(0);
    assert!(s.is_allocated(0));
    s.free(2);
    s.free(2);
    assert_eq!(s.active_count(), 3); // 1, 65535, 3
}

// ---- TCR_EL1.AS 接线三件（mm 总体设计第二节第 1 项）——TCG 上只有读回断言与
// ---- 本逻辑钉板有牙：跨 255 边界的行为样本在 TCG 上无行为差异（其 TLB 不带
// ---- ASID 标签），故这里钉的是「位宽 16 必须配 AS 位」这条接线本身。----

/// 硬件 TLB 标签模型（架构语义的转述）：`TCR_EL1.AS` 为假时硬件只取 ASID 的
/// 低 8 位作标签，为真时取 16 位。
fn hw_tag(asid: u16, as_set: bool) -> u16 {
    if as_set {
        asid
    } else {
        asid & 0x00FF
    }
}

#[test]
fn tcr_as_second_element_nonzero_only_for_16bit() {
    // 16 位机（ASIDBits=2）：第二元 = TCR_EL1.AS 位，非零。
    let (width, tcr_as) = tcr_as_config(0x20);
    assert_eq!(width, 16);
    assert_ne!(tcr_as, 0, "16 位机的 TCR_EL1.AS 取值须非零");
    assert_eq!(tcr_as, TCR_AS_BIT);
    // 或进 TCR_EL1 时只许动 bit 36——不得带进别的字段。
    assert_eq!(tcr_as & !TCR_AS_BIT, 0);
    // 8 位机（ASIDBits=0）与保留值：第二元为零（AS 位清）。
    for mmfr0 in [0x00u64, 0x10, 0xF0] {
        let (width, tcr_as) = tcr_as_config(mmfr0);
        assert_eq!(width, 8);
        assert_eq!(tcr_as, 0, "8 位机的 TCR_EL1.AS 取值须为零（mmfr0={mmfr0:#x}）");
    }
}

#[test]
fn width16_alloc_257_without_free_yields_1_and_257() {
    // 16 位分配器无释放连取 257 次：第 1 次得 1、第 257 次得 257（首次越过
    // 255 边界），全程不回卷。
    let mut s = AsidState::new(16).unwrap();
    let mut first = None;
    let mut at_257 = None;
    for n in 1..=257u32 {
        let (id, rolled) = s.alloc(&[]).expect("16 位机 257 次无释放必可分配");
        assert!(!rolled, "第 {n} 次取号不得回卷");
        if n == 1 {
            first = Some(id);
        }
        if n == 257 {
            at_257 = Some(id);
        }
    }
    assert_eq!(first, Some(1), "16 位机首次取号须得 1");
    assert_eq!(at_257, Some(257), "16 位机第 257 次取号须得 257");
    assert_eq!(s.active_count(), 257);
}

#[test]
fn hw_tag_collides_low8_only_when_as_clear() {
    // 第 1 号与第 257 号：`as` 为假时硬件标签只取低 8 位——相撞；`as` 为真
    // 时取 16 位——不撞。
    let (_, as_16bit_machine) = tcr_as_config(0x20);
    let (_, as_8bit_machine) = tcr_as_config(0x00);
    let as_set = as_16bit_machine != 0;
    let as_clear = as_8bit_machine != 0;
    assert!(as_set && !as_clear, "前提：16 位机 AS 位置位、8 位机 AS 位清零");
    assert_ne!(hw_tag(1, as_set), hw_tag(257, as_set), "16 位标签下 1 与 257 须不撞");
    assert_eq!(hw_tag(1, as_clear), hw_tag(257, as_clear), "8 位标签下 1 与 257 须相撞");
    // 同族：256 号的低 8 位是 0——与内核空表（ASID 0）同标签。
    assert_eq!(hw_tag(256, as_clear), hw_tag(0, as_clear));
    assert_ne!(hw_tag(256, as_set), hw_tag(0, as_set));
}
