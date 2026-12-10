//! P0 巡检钉板（Wave 3，URG-20261207-083605-21c1a9）：split-ring 纯函数面对越界配置与
//! 溢出点的全函数性。与 `layout.rs` 分文件（那边的几何与往返钉板不动）。期望值全部手算。

use berry_virtio::input::*;
use berry_virtio::*;

#[test]
fn layout_rejects_huge_power_of_two_before_the_arithmetic() {
    // 旧形只判「是 2 的幂」就做乘加：qsize ≥ 2^60 时 16 × qsize 越过 usize（debug panic）；
    // 2^63 时各项回卷成 0，一份三段都 @0 的假布局被放行。
    for shift in 60..64 {
        assert!(RingLayout::new(1usize << shift).is_none(), "qsize = 2^{shift}");
    }
    assert!(RingLayout::new(2048).is_none());
    // 恰界两档（手算）。qsize = 128：avail @ 16 × 128 = 2048；used @ (2048 + 4 + 256 + 2
    // = 2310，进到 256 的倍数 = 2560)；span = 2560 + 4 + 8 × 128 + 2 = 3590。
    let big = RingLayout::new(128).unwrap();
    assert_eq!((big.qsize, big.desc_off, big.avail_off, big.used_off, big.span()), (128, 0, 2048, 2560, 3590));
    // qsize = 1：avail @16；used @ (24 → 256)；span = 256 + 4 + 8 + 2 = 270。
    let one = RingLayout::new(1).unwrap();
    assert_eq!((one.avail_off, one.used_off, one.span()), (16, 256, 270));
}

#[test]
fn le_helpers_at_the_overflow_point_are_none() {
    let buf = [0x11u8; 16];
    for off in [usize::MAX - 7, usize::MAX - 3, usize::MAX - 1, usize::MAX] {
        assert_eq!(get_u16(&buf, off), None, "get_u16 off={off:#x}");
        assert_eq!(get_u32(&buf, off), None, "get_u32 off={off:#x}");
        assert_eq!(get_u64(&buf, off), None, "get_u64 off={off:#x}");
    }
    // 恰界：末窗读全，再退一格即 None。
    assert_eq!(get_u64(&buf, 8), Some(0x1111_1111_1111_1111));
    assert_eq!(get_u64(&buf, 9), None);
    assert_eq!(get_u32(&buf, 12), Some(0x1111_1111));
    assert_eq!(get_u32(&buf, 13), None);
    assert_eq!(get_u16(&buf, 14), Some(0x1111));
    assert_eq!(get_u16(&buf, 15), None);
}

#[test]
fn blk_header_and_input_event_at_the_overflow_point() {
    let mut m = [0x11u8; 16];
    assert!(put_blk_hdr(&mut m, usize::MAX, BLK_T_IN, 0).is_none());
    assert!(put_blk_hdr(&mut m, usize::MAX - 15, BLK_T_IN, 0).is_none());
    assert_eq!(m, [0x11u8; 16], "拒收不写缓冲");
    // 恰界：16B 缓冲放一个头；reserved 四字节显式清零（原 0x11 被盖）。
    assert!(put_blk_hdr(&mut m, 0, BLK_T_OUT, 7).is_some());
    assert_eq!(&m[0..4], &BLK_T_OUT.to_le_bytes());
    assert_eq!(&m[4..8], &[0; 4]);
    assert_eq!(&m[8..16], &7u64.to_le_bytes());
    assert!(put_blk_hdr(&mut m, 1, BLK_T_IN, 0).is_none());

    let ev = VirtioInputEvent { ev_type: EV_SYN, code: SYN_REPORT, value: 0 };
    let mut e = [0x22u8; 8];
    assert!(put_input_event(&mut e, usize::MAX, &ev).is_none());
    assert!(put_input_event(&mut e, usize::MAX - 3, &ev).is_none());
    assert_eq!(e, [0x22u8; 8]);
    assert!(get_input_event(&e, usize::MAX).is_none());
    assert!(get_input_event(&e, usize::MAX - 7).is_none());
    assert!(get_input_event(&e, 0).is_some());
}

#[test]
fn fabricated_layouts_are_rejected_not_panics() {
    let mut ring = [0u8; 4096];
    // qsize = 0：旧形 `old % 0` 除零 panic（所有构建面都炸）。
    let zero = RingLayout { qsize: 0, desc_off: 0, avail_off: 0, used_off: 0 };
    assert!(publish(&mut ring, &zero, 1).is_none());
    // 段偏移贴 usize 顶：旧形裸加 / 裸乘越界 panic。
    let tops = RingLayout { qsize: 8, desc_off: usize::MAX - 8, avail_off: usize::MAX, used_off: usize::MAX - 3 };
    assert!(publish(&mut ring, &tops, 1).is_none());
    assert!(seed_live(&mut ring, &tops, 5).is_none());
    assert!(used_idx(&ring, &tops).is_none());
    assert!(put_desc(&mut ring, &tops, 1, 0, 0, 0, 0).is_none());
    assert!(used_ent(&ring, &tops, 1).is_none());
    assert_eq!(tops.span(), usize::MAX, "总幅饱和、不回卷");
    assert!(ring.iter().all(|&b| b == 0), "拒收零写入");
    // 乘法回卷点：idx × 16 与 i × 8 越过 usize。
    let wide = RingLayout { qsize: usize::MAX, desc_off: 0, avail_off: 0, used_off: 0 };
    assert!(put_desc(&mut ring, &wide, 1 << 60, 0, 0, 0, 0).is_none());
    assert!(used_ent(&ring, &wide, 1 << 61).is_none());
    // 宽布局上的发布：槽号只受 avail.idx（u16）约束——65535 号槽落到 4 + 2 × 65535，越页 →
    // None，avail.idx 不动。
    assert!(seed_live(&mut ring, &wide, 0xFFFF).is_some());
    assert!(publish(&mut ring, &wide, 3).is_none());
    assert_eq!(get_u16(&ring, 2), Some(0xFFFF));
}

#[test]
fn ring_faces_wrap_and_boundaries() {
    // qsize = 16 手算几何：avail @256（idx @258、ring[0] @260）；used @512（idx @514）；
    // span = 512 + 4 + 8 × 16 + 2 = 646。
    let lay = RingLayout::new(16).unwrap();
    assert_eq!((lay.avail_off, lay.used_off, lay.span()), (256, 512, 646));
    let mut ring = [0u8; 4096];
    // avail.idx = 65535 时再发布：槽 = 65535 % 16 = 15（@260 + 30 = 290），idx 回卷成 0。
    assert!(seed_live(&mut ring, &lay, 0xFFFF).is_some());
    assert!(publish(&mut ring, &lay, 0xBEEF).is_some());
    assert_eq!(get_u16(&ring, 258), Some(0));
    assert_eq!(get_u16(&ring, 290), Some(0xBEEF));
    assert_eq!(get_u16(&ring, 260), Some(0), "别的槽不动");
    // desc：idx = 15 恰界可写、idx = 16 越界 None；写进再按字节偏移读回逐字段对账。
    assert!(put_desc(&mut ring, &lay, 15, 0x7000_0000, 512, DESC_F_NEXT, 3).is_some());
    assert!(put_desc(&mut ring, &lay, 16, 0, 0, 0, 0).is_none());
    assert_eq!(get_u64(&ring, 15 * 16), Some(0x7000_0000));
    assert_eq!(get_u32(&ring, 15 * 16 + 8), Some(512));
    assert_eq!(get_u16(&ring, 15 * 16 + 12), Some(DESC_F_NEXT));
    assert_eq!(get_u16(&ring, 15 * 16 + 14), Some(3));
    // used：i = 15 恰界可读、i = 16 越界 None。
    assert!(used_ent(&ring, &lay, 16).is_none());
    assert_eq!(used_ent(&ring, &lay, 15), Some((0, 0)));
}

#[test]
fn wait_step_table_boundaries() {
    assert_eq!(wait_step(0, 100, 10), WaitStep::Poll);
    assert_eq!(wait_step(9, 100, 10), WaitStep::Poll);
    assert_eq!(wait_step(10, 100, 10), WaitStep::Sleep);
    assert_eq!(wait_step(99, 100, 10), WaitStep::Sleep);
    assert_eq!(wait_step(100, 100, 10), WaitStep::GiveUp);
    assert_eq!(wait_step(u64::MAX, u64::MAX, 0), WaitStep::GiveUp);
    // 帽比自旋窗短：帽说了算。
    assert_eq!(wait_step(0, 5, 100), WaitStep::Poll);
    assert_eq!(wait_step(5, 5, 100), WaitStep::GiveUp);
    // 全零：直接放弃。
    assert_eq!(wait_step(0, 0, 0), WaitStep::GiveUp);
}
