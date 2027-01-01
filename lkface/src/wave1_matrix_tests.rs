//! berry-lkface 16/64 核锁序 v2 与 `HeldLockMask` 的跨核嵌套矩阵 + 边界不变量
//! （sched-lock 车道，急单 URG-20261207-035543-b6c3f5）。
//!
//! `wave1_tests`（lib.rs）是 Wave 1 的例证式单点测试；这里补它没盖到的两面：
//!
//! - **穷举矩阵**：期望值手写——立法全序 `SQ < RQ < REAPQ < TABLE | PT < ALLOC <
//!   ASID < PRINT` 加「RQ 双持一律核号升序」逐格展开，不从被测检查面推导；
//! - **边界**：核号域（63 / 64）、掩码 RQ 上限（59 / 60）、链深帽（79 / 80）、
//!   切片短于帽、地板高于深度、放锁三臂的先后。
//!
//! 唯一一处拿第二实现当 oracle 的是 v1 ↔ v2 桥接对拍：两边各自独立成文，
//! AArch64 HAL 运行时使用 v2，v1 仍保留兼容性对照。

use core::cmp::Ordering;
use core::marker::PhantomData;

use crate::*;

/// 七个非 RQ 类，按立法 rank 升序（`Rq` 另算）。
const NON_RQ: [LockClassV2; 7] = [
    LockClassV2::Sq,
    LockClassV2::Reapq,
    LockClassV2::Table,
    LockClassV2::Pt,
    LockClassV2::Alloc,
    LockClassV2::Asid,
    LockClassV2::Print,
];

/// 手写八类表的行列顺序（RQ 在第二位）。
const TIERS: [LockClassV2; 8] = [
    LockClassV2::Sq,
    LockClassV2::Rq(0),
    LockClassV2::Reapq,
    LockClassV2::Table,
    LockClassV2::Pt,
    LockClassV2::Alloc,
    LockClassV2::Asid,
    LockClassV2::Print,
];

fn rq(cpu: u16) -> LockClassV2 {
    LockClassV2::Rq(cpu)
}

/// 把一段持有链铺进带余量的链槽——v2 检查面把 `depth >= chain.len()` 也算
/// 溢出，所以对拍用的切片必须长于深度。
fn padded(chain: &[LockClassV2]) -> [LockClassV2; DEPTH_MAX_V2] {
    let mut buf = [LockClassV2::Sq; DEPTH_MAX_V2];
    buf[..chain.len()].copy_from_slice(chain);
    buf
}

fn mask_clear(m: &mut HeldLockMask, class: LockClassV2) {
    match class {
        LockClassV2::Sq => m.clear_sq(),
        LockClassV2::Reapq => m.clear_reapq(),
        LockClassV2::Table => m.clear_table(),
        LockClassV2::Pt => m.clear_pt(),
        LockClassV2::Rq(cpu) => m.clear_rq(cpu as usize),
        // ALLOC / ASID / PRINT 不进掩码（HeldLockMask 只盖线程局部结构锁）。
        other => unreachable!("{other:?} 不在 HeldLockMask 里"),
    }
}

// ---------------------------------------------------------------------------
// 跨核嵌套矩阵——检查面
// ---------------------------------------------------------------------------

/// 64×64 RQ 对：持 `Rq(a)` 取 `Rq(b)`。立法句「双持一律核号升序」的逐格展开：
/// `b < a` 降序、`b == a` 同锁重入、`b > a` 合法——三区各 2016 / 64 / 2016 格，
/// 没有第四种结果。
#[test]
fn rq_pair_matrix_64x64_is_ascending_by_core_number() {
    let (mut descend, mut reentry, mut legal) = (0usize, 0usize, 0usize);
    for a in 0..MAX_CPUS_V2 as u16 {
        let chain = padded(&[rq(a)]); // 链槽须长于深度：depth == chain.len() 算溢出
        for b in 0..MAX_CPUS_V2 as u16 {
            let got = check_acquire_v2(&chain, 1, 0, rq(b));
            let want = match b.cmp(&a) {
                Ordering::Less => Some(Violation::RqDescend),
                Ordering::Equal => Some(Violation::Reentry),
                Ordering::Greater => None,
            };
            assert_eq!(got, want, "持 Rq({a}) 取 Rq({b})");
            match got {
                Some(Violation::RqDescend) => descend += 1,
                Some(Violation::Reentry) => reentry += 1,
                None => legal += 1,
                other => panic!("矩阵外的结果 {other:?}"),
            }
        }
    }
    assert_eq!((descend, reentry, legal), (2016, 64, 2016));
}

/// RQ × 七个非 RQ 类，两个方向各 64×7 格：持 RQ 只挡 SQ（rank 1 < 2）；反过来
/// 只有持 SQ 时取 RQ 合法。
#[test]
fn rq_by_tier_matrix_agrees_in_both_directions() {
    for a in 0..MAX_CPUS_V2 as u16 {
        let held_rq = padded(&[rq(a)]);
        for &c in &NON_RQ {
            let want = match c {
                LockClassV2::Sq => Some(Violation::Order),
                _ => None,
            };
            assert_eq!(
                check_acquire_v2(&held_rq, 1, 0, c),
                want,
                "持 Rq({a}) 取 {c:?}"
            );
            let want_back = match c {
                LockClassV2::Sq => None,
                _ => Some(Violation::Order),
            };
            assert_eq!(
                check_acquire_v2(&padded(&[c]), 1, 0, rq(a)),
                want_back,
                "持 {c:?} 取 Rq({a})"
            );
        }
    }
}

/// 八类嵌套矩阵（手写表）：行 = 已持（外），列 = 再取（内）。RQ 那一格用
/// `Rq(0)` 持、`Rq(1)` 取（升序格；降序与重入见上面的 64×64）。`R` = 同类
/// 重入，`O` = 先验序违约，`N` = 合法。
///
/// 合法格 30 个 = 编译期 `CanAcquireAfter` 的 29 组合法嵌套
/// （`wave1_tests::compile_time_can_acquire_after_all_legal_pairs`）+ RQ 升序那一格：
/// `RankRq → RankRq` 有意不进编译期矩阵，升降序归核号规则管。
#[test]
fn tier_pair_matrix_matches_hand_written_table() {
    const R: Option<Violation> = Some(Violation::Reentry);
    const O: Option<Violation> = Some(Violation::Order);
    const N: Option<Violation> = None;
    let want: [[Option<Violation>; 8]; 8] = [
        //  acq:   Sq  Rq  Reapq Table  Pt Alloc Asid Print
        /* Sq     */ [R, N, N, N, N, N, N, N],
        /* Rq(0)  */ [O, N, N, N, N, N, N, N],
        /* Reapq  */ [O, O, R, N, N, N, N, N],
        /* Table  */ [O, O, O, R, N, N, N, N],
        /* Pt     */ [O, O, O, N, R, N, N, N],
        /* Alloc  */ [O, O, O, O, O, R, N, N],
        /* Asid   */ [O, O, O, O, O, O, R, N],
        /* Print  */ [O, O, O, O, O, O, O, R],
    ];
    let mut cols = TIERS;
    cols[1] = rq(1); // 取锁那一侧的 RQ 格取高一号：升序才合法
    let (mut legal, mut cells) = (0usize, 0usize);
    for (o, &outer) in TIERS.iter().enumerate() {
        for (i, &inner) in cols.iter().enumerate() {
            assert_eq!(
                check_acquire_v2(&padded(&[outer]), 1, 0, inner),
                want[o][i],
                "持 {outer:?} 取 {inner:?}"
            );
            cells += 1;
            legal += usize::from(want[o][i].is_none());
        }
    }
    assert_eq!(cells, 64);
    assert_eq!(legal, 29 + 1);
}

/// v1 ↔ v2 桥接对拍：九类旧类集上，v2 检查面必须与 HAL 现役的 v1 逐格同判。
/// 穷举长度 ≤3 的全部链（每条长度 9 的幂条，共 729 个三元组的前缀）× 全部
/// 地板 × 全部类号（含域外的 0 与 10）；放锁侧同一批链 × 九个类号。
#[test]
fn v1_v2_bridge_agrees_on_every_legacy_chain_up_to_depth_three() {
    const LEGACY: [u8; 9] = [
        CLASS_SQ,
        CLASS_RQ0,
        CLASS_RQ1,
        CLASS_REAPQ,
        CLASS_TABLE,
        CLASS_PT,
        CLASS_ALLOC,
        CLASS_ASID,
        CLASS_PRINT,
    ];
    // from_v1 全域：恰九个类号在册，且桥过来的 rank 与 v1 rank 表一致。
    let registered = (0..=u8::MAX)
        .filter(|c| LockClassV2::from_v1(*c).is_some())
        .count();
    assert_eq!(registered, LEGACY.len());
    for c in LEGACY {
        assert_eq!(LockClassV2::from_v1(c).map(|v| v.rank()), Some(rank(c)));
    }

    let (mut acquires, mut releases) = (0usize, 0usize);
    for n in 0..9 * 9 * 9 {
        let digits = [
            LEGACY[n / 81],
            LEGACY[(n / 9) % 9],
            LEGACY[n % 9],
        ];
        for len in 0..=3usize {
            let legacy = &digits[..len];
            let modern: Vec<LockClassV2> = legacy
                .iter()
                .map(|&c| LockClassV2::from_v1(c).unwrap())
                .collect();
            let modern = padded(&modern);
            for floor in 0..=len {
                for req in 0..=CLASS_MAX + 1 {
                    let v1 = check_acquire(legacy, len as u8, floor as u8, req);
                    match LockClassV2::from_v1(req) {
                        Some(class) => assert_eq!(
                            check_acquire_v2(&modern, len, floor, class),
                            v1,
                            "链 {legacy:?} 深度 {len} 地板 {floor} 取 {class:?}"
                        ),
                        None => assert_eq!(v1, Some(Violation::UnknownClass)),
                    }
                    acquires += 1;
                }
                for req in LEGACY {
                    let v1 = check_release(legacy, len as u8, floor as u8, req);
                    let v2 = check_release_v2(
                        &modern,
                        len,
                        floor,
                        LockClassV2::from_v1(req).unwrap(),
                    );
                    assert_eq!(
                        v2, v1,
                        "链 {legacy:?} 深度 {len} 地板 {floor} 放 {req}"
                    );
                    releases += 1;
                }
            }
        }
    }
    assert_eq!(acquires, 729 * 10 * 11);
    assert_eq!(releases, 729 * 10 * 9);
}

// ---------------------------------------------------------------------------
// 边界不变量——检查面
// ---------------------------------------------------------------------------

/// 链深帽与切片护栏：帽是 `DEPTH_MAX_V2` 与 `chain.len()` 的小者；帽先于核号
/// 域检（与 v1「链深帽先行」同序）。两道护栏分开量——链槽长于帽时只量帽
/// （差一的帽在这里露头），链槽短于帽时只量切片护栏。
#[test]
fn depth_cap_boundary_and_short_slice_guard() {
    let cap = DEPTH_MAX_V2;
    let roomy = [LockClassV2::Sq; DEPTH_MAX_V2 + 4];
    assert_eq!(
        check_acquire_v2(&roomy, cap - 1, 0, LockClassV2::Print),
        None,
        "帽下一格放得下"
    );
    for depth in [cap, cap + 1, usize::MAX] {
        assert_eq!(
            check_acquire_v2(&roomy, depth, 0, LockClassV2::Print),
            Some(Violation::ChainOverflow),
            "depth={depth}"
        );
    }
    assert_eq!(
        check_acquire_v2(&roomy, cap, 0, rq(MAX_CPUS_V2 as u16)),
        Some(Violation::ChainOverflow),
        "链深帽先于核号域检"
    );
    // 链槽恰等于帽：两道护栏落在同一点。
    let full = [LockClassV2::Sq; DEPTH_MAX_V2];
    assert_eq!(check_acquire_v2(&full, cap - 1, 0, LockClassV2::Print), None);
    assert_eq!(
        check_acquire_v2(&full, cap, 0, LockClassV2::Print),
        Some(Violation::ChainOverflow)
    );
    // 切片短于帽：depth 追平 chain.len() 即溢出。
    let short = [LockClassV2::Sq; 4];
    assert_eq!(check_acquire_v2(&short, 3, 0, LockClassV2::Print), None);
    assert_eq!(
        check_acquire_v2(&short, 4, 0, LockClassV2::Print),
        Some(Violation::ChainOverflow)
    );
    let empty: [LockClassV2; 0] = [];
    assert_eq!(
        check_acquire_v2(&empty, 0, 0, LockClassV2::Print),
        Some(Violation::ChainOverflow)
    );
}

/// 64 核满链：SQ + Rq(0..64) + REAPQ/TABLE/PT/ALLOC/ASID/PRINT = 71 深，帽 80
/// 放得下，取放全程过检、深度归零。帽的余量 9 就是「IRQ floor headroom」：
/// 被断流占满 71 深后，handler 在自己窗里还能取 9 把，第 80 深即溢出——帽按
/// 整条链计，不按窗计。
#[test]
fn full_64_core_chain_fits_and_cap_headroom_is_nine() {
    let mut seq = vec![LockClassV2::Sq];
    seq.extend((0..MAX_CPUS_V2 as u16).map(LockClassV2::Rq));
    seq.extend_from_slice(&NON_RQ[1..]); // REAPQ TABLE PT ALLOC ASID PRINT
    let full_depth = seq.len();
    assert_eq!(full_depth, MAX_CPUS_V2 + NON_RQ.len());
    assert_eq!(DEPTH_MAX_V2 - full_depth, 9);

    let mut chain = [LockClassV2::Sq; DEPTH_MAX_V2];
    let mut depth = 0usize;
    for &c in &seq {
        assert_eq!(
            check_acquire_v2(&chain, depth, 0, c),
            None,
            "第 {depth} 深取 {c:?}"
        );
        chain[depth] = c;
        depth += 1;
    }
    assert_eq!(depth, full_depth);
    for &c in seq.iter().rev() {
        assert_eq!(
            check_release_v2(&chain, depth, 0, c),
            None,
            "第 {depth} 深放 {c:?}"
        );
        depth -= 1;
    }
    assert_eq!(depth, 0);

    let floor = full_depth;
    depth = floor; // 被断流的 71 把仍在链上，handler 的窗从地板起
    for &c in &seq[..DEPTH_MAX_V2 - full_depth] {
        assert_eq!(check_acquire_v2(&chain, depth, floor, c), None);
        chain[depth] = c;
        depth += 1;
    }
    assert_eq!(depth, DEPTH_MAX_V2);
    assert_eq!(
        check_acquire_v2(&chain, depth, floor, LockClassV2::Sq),
        Some(Violation::ChainOverflow)
    );
}

/// 核号域边界：`Rq(63)` 是最后一个在册的 RQ 类，`Rq(64)` 起报 `UnknownClass`
/// （v1 F5 前置校验的 v2 同款）；域检在帽之后、环扫之前——域外核号不会被当成
/// 「更低的核号」报降序。
#[test]
fn rq_class_domain_boundary_fails_loud() {
    let chain = [LockClassV2::Sq; DEPTH_MAX_V2];
    assert_eq!(
        check_acquire_v2(&chain, 0, 0, rq(MAX_CPUS_V2 as u16 - 1)),
        None
    );
    for cpu in [
        MAX_CPUS_V2 as u16,
        MAX_CPUS_V2 as u16 + 1,
        1000,
        u16::MAX,
    ] {
        assert_eq!(
            check_acquire_v2(&chain, 0, 0, rq(cpu)),
            Some(Violation::UnknownClass),
            "Rq({cpu})"
        );
    }
    let mut held = chain;
    held[0] = LockClassV2::Sq;
    held[1] = rq(5);
    assert_eq!(
        check_acquire_v2(&held, 2, 0, rq(MAX_CPUS_V2 as u16)),
        Some(Violation::UnknownClass)
    );
    // 同一条链上的界内三格对照。
    assert_eq!(check_acquire_v2(&held, 2, 0, rq(63)), None);
    assert_eq!(check_acquire_v2(&held, 2, 0, rq(5)), Some(Violation::Reentry));
    assert_eq!(
        check_acquire_v2(&held, 2, 0, rq(4)),
        Some(Violation::RqDescend)
    );
}

/// 放锁三臂的先后与边界：下溢（空窗 / 深度恰在地板 / 地板高于深度）先于越界
/// （深度越出切片）；错对看栈顶；跨核持多把 RQ 必须从高核号放起；放锁不吃
/// 链深帽。
#[test]
fn release_arms_order_and_boundaries() {
    let chain = [
        LockClassV2::Sq,
        rq(3),
        LockClassV2::Table,
        LockClassV2::Sq,
    ];
    // 下溢臂（含病态窗：地板高于深度——不索引、不 panic）。
    for (depth, floor) in [(0usize, 0usize), (2, 2), (1, 3), (5, 5)] {
        assert_eq!(
            check_release_v2(&chain, depth, floor, rq(3)),
            Some(Violation::ReleaseUnderflow),
            "depth={depth} floor={floor}"
        );
    }
    // 越界臂：深度越出切片且高于地板才报；与下溢并存时下溢先。
    for depth in [5usize, usize::MAX] {
        assert_eq!(
            check_release_v2(&chain, depth, 0, rq(3)),
            Some(Violation::ChainOverflow),
            "depth={depth}"
        );
    }
    // 错对臂：栈顶是 Table。
    assert_eq!(
        check_release_v2(&chain, 3, 0, LockClassV2::Sq),
        Some(Violation::ReleaseUnpair)
    );
    assert_eq!(
        check_release_v2(&chain, 3, 0, rq(3)),
        Some(Violation::ReleaseUnpair)
    );
    assert_eq!(check_release_v2(&chain, 3, 0, LockClassV2::Table), None);
    assert_eq!(check_release_v2(&chain, 3, 1, LockClassV2::Table), None);
    // RQ 严格 LIFO：持 Rq(1) Rq(5) Rq(9)。
    let rqs = [rq(1), rq(5), rq(9)];
    assert_eq!(
        check_release_v2(&rqs, 3, 0, rq(5)),
        Some(Violation::ReleaseUnpair)
    );
    assert_eq!(
        check_release_v2(&rqs, 3, 0, rq(1)),
        Some(Violation::ReleaseUnpair)
    );
    assert_eq!(check_release_v2(&rqs, 3, 0, rq(9)), None);
    assert_eq!(check_release_v2(&rqs, 2, 0, rq(5)), None);
    assert_eq!(check_release_v2(&rqs, 1, 0, rq(1)), None);
    // 放锁不吃链深帽：满帽深度照样放。
    let full = [LockClassV2::Print; DEPTH_MAX_V2];
    assert_eq!(
        check_release_v2(&full, DEPTH_MAX_V2, 0, LockClassV2::Print),
        None
    );
}

/// IRQ 地板对跨核 RQ 一视同仁：被断流持 `Rq(7)`（含更外层的 SQ）沉到地板下，
/// handler 取同号、更低核号、SQ 都不参与序检；地板上 handler 自己的词条照常
/// 受检；出口配平律不变。
///
/// 注：这是分层律本来的盲区，不是漏检——被断流的流持有的是真锁，handler 若
/// 真去取同一把会自旋在锁上而不是在检查面上。它成立的前提是 RQ 取放点恒在
/// IRQ 屏蔽窗（`arch/aarch64/src/lockdep.rs` 模块头注的雷 2 纪律）。
#[test]
fn irq_floor_isolates_cross_core_rq() {
    let mut chain = [LockClassV2::Sq; DEPTH_MAX_V2];
    chain[0] = LockClassV2::Sq;
    chain[1] = rq(7);
    let (depth, floor) = (2usize, 2usize);
    for class in [rq(7), rq(3), LockClassV2::Sq] {
        assert_eq!(check_acquire_v2(&chain, depth, floor, class), None);
    }
    chain[2] = rq(3);
    assert_eq!(
        check_acquire_v2(&chain, 3, floor, rq(3)),
        Some(Violation::Reentry)
    );
    assert_eq!(
        check_acquire_v2(&chain, 3, floor, rq(1)),
        Some(Violation::RqDescend)
    );
    assert_eq!(check_acquire_v2(&chain, 3, floor, rq(4)), None);
    assert_eq!(
        check_acquire_v2(&chain, 3, floor, LockClassV2::Sq),
        Some(Violation::Order)
    );
    assert_eq!(check_irq_exit(3, floor as u8), Some(Violation::IrqUnbalanced));
    assert_eq!(check_irq_exit(2, floor as u8), None);
    // 病态窗（地板高于深度）：不索引、不 panic。
    assert_eq!(check_acquire_v2(&chain, 1, 5, rq(7)), None);
    assert_eq!(
        check_release_v2(&chain, 1, 5, rq(7)),
        Some(Violation::ReleaseUnderflow)
    );
}

/// 敌意快照 fuzz（确定性 LCG，与 v1 的 `hostile_snapshots_never_panic` 同款）：
/// 任意（链、深度、地板、类）组合零 panic——含域外核号、越帽深度、地板高于
/// 深度、切片短于深度。
#[test]
fn v2_hostile_snapshots_never_panic() {
    let mut s: u64 = 0x5eed_cafe_f00d_0002;
    let mut next = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    let mut picks = TIERS;
    for _ in 0..4000 {
        picks[..7].copy_from_slice(&NON_RQ);
        picks[7] = rq((next() % 70) as u16); // 含域外核号 64..=69
        let len = (next() % 7) as usize;
        let mut chain = [LockClassV2::Sq; 8];
        for slot in &mut chain[..len] {
            *slot = picks[(next() % 8) as usize];
        }
        let view = &chain[..len];
        let depth = (next() % (DEPTH_MAX_V2 as u64 + 3)) as usize; // 含越帽值
        let floor = (next() % (DEPTH_MAX_V2 as u64 + 3)) as usize;
        let class = if next() & 1 == 0 {
            picks[(next() % 8) as usize]
        } else {
            rq(next() as u16)
        };
        let _ = check_acquire_v2(view, depth, floor, class);
        let _ = check_release_v2(view, depth, floor, class);
        let _ = check_irq_exit(depth as u8, floor as u8);
    }
}

// ---------------------------------------------------------------------------
// 跨核嵌套矩阵——HeldLockMask
// ---------------------------------------------------------------------------

/// 掩码布局钉板：四个结构位 + 60 个 RQ 位把 u64 占满——60 核上限是布局定的，
/// 不是漏写；逐核置位落在 `bit(4 + cpu)` 且不碰别的位，60 起静默丢弃；极端
/// 下标不 panic、不溢出移位。
#[test]
fn held_lock_mask_layout_is_pinned() {
    assert_eq!(HeldLockMask::BIT_SQ, 0);
    assert_eq!(HeldLockMask::BIT_REAPQ, 1);
    assert_eq!(HeldLockMask::BIT_TABLE, 2);
    assert_eq!(HeldLockMask::BIT_PT, 3);
    assert_eq!(HeldLockMask::BIT_RQ_BASE, 4);
    assert_eq!(HeldLockMask::MAX_RQ_CPUS, 60);
    assert_eq!(
        HeldLockMask::BIT_RQ_BASE as usize + HeldLockMask::MAX_RQ_CPUS,
        64
    );
    // 16 核内核配置（hal::smp / emface 的同名常量 = 16）落在域内与上限内；
    // 检查面的 64 与掩码的 60 并不相等——见类型文档的 RQ ceiling。
    assert!(MAX_CPUS_V2 >= 16);
    assert!(HeldLockMask::MAX_RQ_CPUS >= 16);
    assert!(MAX_CPUS_V2 > HeldLockMask::MAX_RQ_CPUS);

    let base = 1u64 << HeldLockMask::BIT_SQ;
    let mut set_bits = [false; 64];
    for cpu in 0..=65usize {
        let mut m = HeldLockMask::from_raw(base);
        m.set_rq(cpu);
        if cpu < HeldLockMask::MAX_RQ_CPUS {
            let bit = HeldLockMask::BIT_RQ_BASE as usize + cpu;
            assert!(m.has_rq(cpu), "cpu {cpu}");
            assert_eq!(m.raw(), base | (1u64 << bit));
            assert_eq!(m.count(), 2);
            set_bits[bit] = true;
        } else {
            assert!(!m.has_rq(cpu), "cpu {cpu}");
            assert_eq!(m.raw(), base, "cpu {cpu} 不得动任何位");
            assert_eq!(m.count(), 1);
        }
        m.clear_rq(cpu);
        assert_eq!(m, HeldLockMask::from_raw(base));
    }
    // 核 0..60 恰好铺满 bit 4..=63：一位不多、一位不少。
    assert!(set_bits[..4].iter().all(|&b| !b));
    assert!(set_bits[4..].iter().all(|&b| b));
    // 置位与清位只动自己那一位。
    for (a, b) in [(0usize, 59usize), (59, 0), (30, 31), (31, 30)] {
        let mut m = HeldLockMask::EMPTY;
        m.set_rq(a);
        m.set_rq(b);
        assert!(m.has_rq(a) && m.has_rq(b));
        m.clear_rq(a);
        assert!(!m.has_rq(a) && m.has_rq(b));
    }
    let mut m = HeldLockMask::from_raw(u64::MAX);
    m.set_rq(usize::MAX);
    m.clear_rq(usize::MAX);
    assert_eq!(m.raw(), u64::MAX);
    assert!(!m.has_rq(usize::MAX));
    // 原值往返与计数。
    for bit in 0..64u32 {
        let m = HeldLockMask::from_raw(1u64 << bit);
        assert_eq!(m.count(), 1);
        assert_eq!(m.raw(), 1u64 << bit);
    }
    assert!(HeldLockMask::from_raw(0).is_empty());
    assert_eq!(HeldLockMask::from_raw(u64::MAX).count(), 64);
    assert_eq!(HeldLockMask::default(), HeldLockMask::EMPTY);
}

/// 任意持有集：`for_each_acquire_order` 给出的规范序逐步取都过检、
/// `for_each_release_order` 逐步放都配平，两个序互为镜像；而且每放一把之后，
/// 掩码剩下的释放序与真实链的地板窗逆序逐项相同（掩码与链在整条放锁前缀上
/// 同步）。期望序由子集定义直接拼出，不走被测迭代器。
///
/// 穷举 4 个结构位的全部 16 种组合 × 边界核集 {59,0,31,1,58,30,2,57} 的全部
/// 256 个子集 = 4096 个掩码。
#[test]
fn held_lock_mask_canonical_order_is_a_legal_chain_for_every_subset() {
    const CPUS: [u16; 8] = [59, 0, 31, 1, 58, 30, 2, 57];
    let mut cases = 0usize;
    for structural in 0..16u32 {
        for rq_set in 0..256u32 {
            let (sq, reapq, table, pt) = (
                structural & 1 != 0,
                structural & 2 != 0,
                structural & 4 != 0,
                structural & 8 != 0,
            );
            let mut held_rqs: Vec<u16> = CPUS
                .iter()
                .enumerate()
                .filter(|(i, _)| rq_set & (1 << i) != 0)
                .map(|(_, &c)| c)
                .collect();
            held_rqs.sort_unstable();

            // 乱序置位：结论不许依赖置位次序。
            let mut m = HeldLockMask::EMPTY;
            if pt {
                m.set_pt();
            }
            for &c in &held_rqs {
                m.set_rq(c as usize);
            }
            if sq {
                m.set_sq();
            }
            if table {
                m.set_table();
            }
            if reapq {
                m.set_reapq();
            }
            for c in held_rqs.iter().rev() {
                m.set_rq(*c as usize);
            }

            let mut want = Vec::new();
            if sq {
                want.push(LockClassV2::Sq);
            }
            for &c in &held_rqs {
                want.push(rq(c));
            }
            if reapq {
                want.push(LockClassV2::Reapq);
            }
            if table {
                want.push(LockClassV2::Table);
            }
            if pt {
                want.push(LockClassV2::Pt);
            }
            assert_eq!(m.count() as usize, want.len());

            let mut acq = Vec::new();
            m.for_each_acquire_order(|c| acq.push(c));
            assert_eq!(acq, want, "structural={structural:04b} rq_set={rq_set:08b}");
            let mut rel = Vec::new();
            m.for_each_release_order(|c| rel.push(c));
            let mut mirrored = acq.clone();
            mirrored.reverse();
            assert_eq!(rel, mirrored);

            let mut chain = [LockClassV2::Sq; DEPTH_MAX_V2];
            for (d, &c) in acq.iter().enumerate() {
                assert_eq!(check_acquire_v2(&chain, d, 0, c), None, "取锁序 {acq:?}");
                chain[d] = c;
            }
            let mut depth = acq.len();
            for (k, &c) in rel.iter().enumerate() {
                assert_eq!(check_release_v2(&chain, depth, 0, c), None, "放锁序 {rel:?}");
                depth -= 1;
                mask_clear(&mut m, c);
                let mut left = Vec::new();
                m.for_each_release_order(|x| left.push(x));
                assert_eq!(left, rel[k + 1..], "放掉 {c:?} 之后掩码剩余释放序");
                let chain_rev: Vec<LockClassV2> = chain[..depth].iter().rev().copied().collect();
                assert_eq!(chain_rev, rel[k + 1..], "放掉 {c:?} 之后链窗逆序");
            }
            assert_eq!(depth, 0);
            assert!(m.is_empty());
            cases += 1;
        }
    }
    assert_eq!(cases, 4096);
}

/// TABLE ↔ PT 的取锁序掩码记不住：两种取法检查面都放行、掩码相同，而规范释放
/// 序只对「先 TABLE 后 PT」配平——先 PT 后 TABLE 的流按规范序放第一把就被判
/// 错对，得按真实链的逆序放。
#[test]
fn held_lock_mask_table_pt_canonical_release_requires_table_first() {
    // 规范取法：TABLE → PT。
    let mut chain = [LockClassV2::Sq; DEPTH_MAX_V2];
    assert_eq!(check_acquire_v2(&chain, 0, 0, LockClassV2::Table), None);
    chain[0] = LockClassV2::Table;
    assert_eq!(check_acquire_v2(&chain, 1, 0, LockClassV2::Pt), None);
    chain[1] = LockClassV2::Pt;
    let mut canonical = HeldLockMask::EMPTY;
    canonical.set_table();
    canonical.set_pt();
    let mut rel = Vec::new();
    canonical.for_each_release_order(|c| rel.push(c));
    assert_eq!(rel, [LockClassV2::Pt, LockClassV2::Table]);
    assert_eq!(check_release_v2(&chain, 2, 0, rel[0]), None);
    assert_eq!(check_release_v2(&chain, 1, 0, rel[1]), None);

    // 另一种同样合法的取法：PT → TABLE。
    let mut swapped_chain = [LockClassV2::Sq; DEPTH_MAX_V2];
    assert_eq!(check_acquire_v2(&swapped_chain, 0, 0, LockClassV2::Pt), None);
    swapped_chain[0] = LockClassV2::Pt;
    assert_eq!(
        check_acquire_v2(&swapped_chain, 1, 0, LockClassV2::Table),
        None
    );
    swapped_chain[1] = LockClassV2::Table;
    let mut swapped = HeldLockMask::EMPTY;
    swapped.set_pt();
    swapped.set_table();
    assert_eq!(swapped, canonical); // 掩码是集合：分不出两种取法
    assert_eq!(
        check_release_v2(&swapped_chain, 2, 0, rel[0]),
        Some(Violation::ReleaseUnpair)
    );
    assert_eq!(
        check_release_v2(&swapped_chain, 2, 0, LockClassV2::Table),
        None
    );
    assert_eq!(
        check_release_v2(&swapped_chain, 1, 0, LockClassV2::Pt),
        None
    );
}

/// 掩码单核 64×64：持有集只经掩码表示（置位 → 规范序 → 链），再逐格问检查面。
/// 核号 < 60 时与检查面矩阵逐格同判；核号 ≥ 60 时掩码丢位、导出的链是空的——
/// 连「取自己那把」都报合法（掩码在此盲；接线前须换布局或把核数封在 60 以内）。
#[test]
fn held_lock_mask_single_rq_matrix_matches_checker_until_ceiling() {
    let ceiling = HeldLockMask::MAX_RQ_CPUS as u16;
    let (mut below, mut above) = (0usize, 0usize);
    for a in 0..MAX_CPUS_V2 as u16 {
        let mut m = HeldLockMask::EMPTY;
        m.set_rq(a as usize);
        let mut held = Vec::new();
        m.for_each_acquire_order(|c| held.push(c));
        let chain = padded(&held);
        for b in 0..MAX_CPUS_V2 as u16 {
            let got = check_acquire_v2(&chain, held.len(), 0, rq(b));
            if a >= ceiling {
                assert_eq!(held, Vec::new(), "Rq({a}) 被掩码丢弃");
                assert_eq!(got, None, "掩码持 Rq({a}) 取 Rq({b})：盲区");
                above += 1;
                continue;
            }
            let want = match b.cmp(&a) {
                Ordering::Less => Some(Violation::RqDescend),
                Ordering::Equal => Some(Violation::Reentry),
                Ordering::Greater => None,
            };
            assert_eq!(got, want, "掩码持 Rq({a}) 取 Rq({b})");
            below += 1;
        }
    }
    assert_eq!(below, 60 * 64);
    assert_eq!(above, 4 * 64);
}

/// 掩码双核：持 `Rq(a)` + `Rq(b)`（a < b < 60，乱序置位），取 `Rq(c)` 的判格只看
/// c 落在 a、b 的哪一侧：命中任一是重入，低于 b 是降序，高于 b 才合法——
/// 「最低的那把」不决定结果，「最高的那把」才决定。全部 1770 对 × 64 格。
#[test]
fn held_lock_mask_two_rq_nesting_matrix() {
    let mut cells = 0usize;
    for a in 0..HeldLockMask::MAX_RQ_CPUS as u16 - 1 {
        for b in a + 1..HeldLockMask::MAX_RQ_CPUS as u16 {
            let mut m = HeldLockMask::EMPTY;
            m.set_rq(b as usize);
            m.set_rq(a as usize);
            let mut held = Vec::new();
            m.for_each_acquire_order(|c| held.push(c));
            assert_eq!(held, [rq(a), rq(b)]);
            let chain = padded(&held);
            for c in 0..MAX_CPUS_V2 as u16 {
                let want = if c == a || c == b {
                    Some(Violation::Reentry)
                } else if c < b {
                    Some(Violation::RqDescend)
                } else {
                    None
                };
                assert_eq!(
                    check_acquire_v2(&chain, 2, 0, rq(c)),
                    want,
                    "持 Rq({a}) Rq({b}) 取 Rq({c})"
                );
                cells += 1;
            }
        }
    }
    assert_eq!(cells, 1770 * 64);
}

/// 满字与空字两个端点：`u64::MAX` 枚举出全部 64 把（SQ + 60 个 RQ + REAPQ +
/// TABLE + PT——ALLOC/ASID/PRINT 不进掩码），规范取锁序 64 深全程过检；
/// 空掩码一次都不回调。
#[test]
fn held_lock_mask_full_word_and_empty() {
    let full = HeldLockMask::from_raw(u64::MAX);
    assert_eq!(full.count(), 64);
    let mut acq = Vec::new();
    full.for_each_acquire_order(|c| acq.push(c));
    let mut want = vec![LockClassV2::Sq];
    for cpu in 0..HeldLockMask::MAX_RQ_CPUS as u16 {
        want.push(rq(cpu));
    }
    want.extend_from_slice(&NON_RQ[1..4]); // REAPQ TABLE PT
    assert_eq!(acq, want);
    assert_eq!(want.len(), 64);
    let mut chain = [LockClassV2::Sq; DEPTH_MAX_V2];
    for (d, &c) in acq.iter().enumerate() {
        assert_eq!(check_acquire_v2(&chain, d, 0, c), None);
        chain[d] = c;
    }

    let mut hits = 0usize;
    HeldLockMask::EMPTY.for_each_acquire_order(|_| hits += 1);
    HeldLockMask::EMPTY.for_each_release_order(|_| hits += 1);
    assert_eq!(hits, 0);
}

// ---------------------------------------------------------------------------
// 编译期矩阵的负半——`CanAcquireAfter` 的 35 组非法嵌套必须编译失败
// ---------------------------------------------------------------------------

/// 阳性读数：被探针的 `Inner` 实现了 `CanAcquireAfter<Outer>`。
struct Yes;
/// 阴性读数：没实现。
struct No;
/// 探针载体。调用点写 `(&Probe::<Inner, Outer>(…)).probes()`：接收者类型是 `&Probe`，
/// 方法解析在同一级里先试不自动取引用的候选——`ViaBound`（`Self = Probe`，接收者
/// `&Probe`，仅当界成立）——不行才试自动取引用的候选 `ViaFallback`（`Self = &Probe`，
/// 接收者 `&&Probe`）。这就是 autoref 特化，stable、零依赖。接收者必须是引用：按值的
/// `Probe` 表达式只解析得到 `&Probe` 这一层，到不了 `&&Probe`。
struct Probe<Inner, Outer>(PhantomData<(Inner, Outer)>);

trait ViaBound {
    fn probes(&self) -> Yes;
}
trait ViaFallback {
    fn probes(&self) -> No;
}

impl<Inner: CanAcquireAfter<Outer>, Outer: LockRank> ViaBound for Probe<Inner, Outer> {
    fn probes(&self) -> Yes {
        Yes
    }
}
impl<Inner, Outer> ViaFallback for &Probe<Inner, Outer> {
    fn probes(&self) -> No {
        No
    }
}

/// `Inner` 实现了 `CanAcquireAfter<Outer>` 才编得过。
macro_rules! can_acquire_after {
    ($counter:ident: $outer:ty => $($inner:ty),+ $(,)?) => {$(
        let _assertion: Yes = (&Probe::<$inner, $outer>(PhantomData)).probes();
        $counter += 1;
    )+};
}

/// `Inner` **没**实现 `CanAcquireAfter<Outer>` 才编得过——误加一条 `impl`，这个测试
/// 的构建就红。
macro_rules! cannot_acquire_after {
    ($counter:ident: $outer:ty => $($inner:ty),+ $(,)?) => {$(
        let _assertion: No = (&Probe::<$inner, $outer>(PhantomData)).probes();
        $counter += 1;
    )+};
}

/// 编译期矩阵的两半一起验：同一套探针在 29 组合法嵌套上必须读到 `Yes`（否则下面
/// 的 `No` 读数什么也证明不了），在 35 组非法嵌套上必须读到 `No`。断言本身在
/// 编译期生效，函数体跑的时候只核两张清单的格数：29 + 35 = 8 × 8。
///
/// 35 = 同类重入 8（含 `RankRq → RankRq`：RQ 之间的升降序有意不进编译期矩阵、归
/// 核号规则管）+ 27 组逆序（`TABLE ↔ PT` 双向合法，不在其中）。
#[test]
fn compile_time_matrix_negative_half_all_35_illegal_pairs() {
    let mut legal = 0usize;
    can_acquire_after!(legal: RankSq => RankRq, RankReapq, RankTable, RankPt, RankAlloc, RankAsid, RankPrint);
    can_acquire_after!(legal: RankRq => RankReapq, RankTable, RankPt, RankAlloc, RankAsid, RankPrint);
    can_acquire_after!(legal: RankReapq => RankTable, RankPt, RankAlloc, RankAsid, RankPrint);
    can_acquire_after!(legal: RankTable => RankPt, RankAlloc, RankAsid, RankPrint);
    can_acquire_after!(legal: RankPt => RankTable, RankAlloc, RankAsid, RankPrint);
    can_acquire_after!(legal: RankAlloc => RankAsid, RankPrint);
    can_acquire_after!(legal: RankAsid => RankPrint);

    let mut illegal = 0usize;
    cannot_acquire_after!(illegal: RankSq => RankSq);
    cannot_acquire_after!(illegal: RankRq => RankSq, RankRq);
    cannot_acquire_after!(illegal: RankReapq => RankSq, RankRq, RankReapq);
    cannot_acquire_after!(illegal: RankTable => RankSq, RankRq, RankReapq, RankTable);
    cannot_acquire_after!(illegal: RankPt => RankSq, RankRq, RankReapq, RankPt);
    cannot_acquire_after!(illegal: RankAlloc => RankSq, RankRq, RankReapq, RankTable, RankPt, RankAlloc);
    cannot_acquire_after!(illegal: RankAsid => RankSq, RankRq, RankReapq, RankTable, RankPt, RankAlloc, RankAsid);
    cannot_acquire_after!(illegal: RankPrint => RankSq, RankRq, RankReapq, RankTable, RankPt, RankAlloc, RankAsid, RankPrint);

    assert_eq!(legal, 29);
    assert_eq!(illegal, 35);
    assert_eq!(legal + illegal, TIERS.len() * TIERS.len());
}

// ---------------------------------------------------------------------------
// TlbShootdownState 的边界——世代计数回绕、放行条件
// ---------------------------------------------------------------------------

/// ASID 世代计数回绕：`roll_gen_bump` 在 `u32::MAX` 之后绕回 0，`needs_quiesce` 与
/// `quiesce_advance` 必须照样按「模 2^32 的先后」工作。原先 `needs_quiesce` 用 `<`、
/// `quiesce_advance` 用 `fetch_max`：回绕后新世代被判成「已静默」，而旧的高值把
/// `quiesced_gen` 永远卡死。
#[test]
fn tlb_roll_gen_quiesce_survive_u32_wraparound() {
    use core::sync::atomic::Ordering::Relaxed;
    let st = TlbShootdownState::<4>::new(false);
    assert!(!st.needs_quiesce());
    // 摆到回绕前两格。
    st.roll_gen.store(u32::MAX - 1, Relaxed);
    st.quiesced_gen.store(u32::MAX - 1, Relaxed);
    assert!(!st.needs_quiesce());

    assert_eq!(st.roll_gen_bump(), u32::MAX);
    assert!(st.needs_quiesce(), "新世代未静默");
    st.quiesce_advance(u32::MAX - 5); // 乱序的旧值：不回退
    assert_eq!(st.quiesced_gen(), u32::MAX - 1);
    assert!(st.needs_quiesce());
    st.quiesce_advance(u32::MAX);
    assert_eq!(st.quiesced_gen(), u32::MAX);
    assert!(!st.needs_quiesce());

    // 回绕：新世代是 0，已静默的是 u32::MAX。
    assert_eq!(st.roll_gen_bump(), 0);
    assert!(st.needs_quiesce(), "回绕后的新世代仍是新世代");
    st.quiesce_advance(0);
    assert_eq!(st.quiesced_gen(), 0);
    assert!(!st.needs_quiesce(), "回绕后 fetch_max 会卡在 u32::MAX");

    // 再走一格，并确认回绕前的旧世代（u32::MAX）现在是「旧值」，不回退。
    assert_eq!(st.roll_gen_bump(), 1);
    assert!(st.needs_quiesce());
    st.quiesce_advance(u32::MAX);
    assert_eq!(st.quiesced_gen(), 0, "回绕前的旧世代不得把 quiesced_gen 拉回去");
    assert!(st.needs_quiesce());
    st.quiesce_advance(1);
    assert!(!st.needs_quiesce());
}

/// 在 A 的失效与回执之间发布 B；A 可立即放行，B 须等到下一次真实失效。
#[test]
fn tlb_release_requires_a_flush_after_publish() {
    let st = TlbShootdownState::<3>::new(false);
    let mut flushes = 0;
    let a = st.begin_broadcast(1, 0b001);
    let mut b = None;
    assert!(st.mailboxes[0].service(|| {
        flushes += 1;
        b = Some(st.begin_broadcast(2, 0b001));
    }));
    let (tickets, mask) = b.unwrap();
    assert_eq!(flushes, 1);
    assert!(st.poll_wait_step(1, &a.0, a.1).0);
    assert!(st.is_req_pending(0));
    assert!(!st.poll_wait_step(2, &tickets, mask).0, "旧回执不得释放 B");
    assert!(st.mailboxes[0].service(|| flushes += 1));
    assert_eq!(flushes, 2);
    assert!(st.poll_wait_step(2, &tickets, mask).0);
    assert!(!st.is_req_pending(0));
    st.irq_ack(0);
    assert_eq!(st.ack_count(0), 2, "旧中断不产生新回执");
}

#[test]
fn tlb_ticket_wrap_and_batched_cover() {
    let mailbox = TlbMailbox::new();
    use core::sync::atomic::Ordering::Relaxed;
    mailbox.issued.store(u32::MAX - 1, Relaxed);
    mailbox.complete.store(u32::MAX - 1, Relaxed);
    let first = mailbox.publish();
    let second = mailbox.publish();
    assert_eq!((first, second), (u32::MAX, 0));
    assert!(!mailbox.covered(first) && !mailbox.covered(second));
    assert!(mailbox.service(|| {}));
    assert!(mailbox.covered(first) && mailbox.covered(second));
    assert_eq!(mailbox.ack_count(), 1, "一次全量失效覆盖已发布的两票");
    assert!(!mailbox.covered(mailbox.publish()));
}

// ---------------------------------------------------------------------------
// TlbShootdownState 的值域边界（sched-lock 车道 2026-12-08 算子级突变对拍补的钉）
// ---------------------------------------------------------------------------

/// 掩码位宽的上界：`valid_cpu_mask` 对「核数 ≥ 64」取全 1。恰 64 核这一格原先没有测试
/// 踩——断言写成 `> 64` 时 64 核的掩码会算成 0（`wrapping_shl(64)` 等于不移位）。
#[test]
fn tlb_valid_cpu_mask_boundaries() {
    assert_eq!(valid_cpu_mask::<0>(), 0);
    assert_eq!(valid_cpu_mask::<1>(), 1);
    assert_eq!(valid_cpu_mask::<2>(), 0b11);
    assert_eq!(valid_cpu_mask::<63>(), (1u64 << 63) - 1);
    assert_eq!(valid_cpu_mask::<64>(), u64::MAX);
}

/// 核号越界时的防御：`begin_broadcast` / `poll_wait_step` 对核号 64（u64 掩码的位宽上界）
/// 不做移位越界；`poll_wait_step` / `irq_ack` / `ack_count` / `is_req_pending` 对核号 ≥ 核数
/// 不下标越界，读口按文档返回 `0` / `false`，状态不动。原先这些边界没有测试踩，
/// `>=` 写成 `>`、`<` 写成 `<=`、`false` 写成 `true` 都照样绿。
#[test]
fn tlb_out_of_range_cpu_indices_are_tolerated() {
    const N: usize = 4;
    let st = TlbShootdownState::<N>::new(false);
    let (snaps, mask) = st.begin_broadcast(0, 0xF);
    assert_eq!(mask, 0b1110);
    assert!(st.is_req_pending(1));

    // 核数这一格：不 panic。
    assert_eq!(st.poll_wait_step(N, &snaps, 0), (true, false));
    st.irq_ack(N);
    assert_eq!(st.ack_count(N), 0);
    assert_eq!(st.ack_count(N + 7), 0);
    assert!(!st.is_req_pending(N));
    assert!(!st.is_req_pending(usize::MAX));
    // 状态没被动：核 1 的待处理位还在，应答计数仍是 0。
    assert!(st.is_req_pending(1));
    assert_eq!(st.ack_count(1), 0);

    // 64 这一格：不 panic；越界的发送者不在掩码里，也就不用被排除。
    let (snaps64, mask64) = st.begin_broadcast(64, 0xF);
    assert_eq!(mask64, 0xF);
    assert_eq!(st.poll_wait_step(64, &snaps64, 0), (true, false));
}

/// 先建立不同的发布基线；所有目标都完成本轮的票才可放行。
#[test]
fn tlb_broadcast_takes_per_target_tickets() {
    let st = TlbShootdownState::<4>::new(false);
    st.begin_broadcast(0, 0b1110);
    st.irq_ack(1);
    st.begin_broadcast(0, 0b0010);
    st.irq_ack(1);
    st.irq_ack(2);
    st.irq_ack(3);
    let (snaps, mask) = st.begin_broadcast(0, 0xF);
    assert_eq!(mask, 0b1110);
    assert_eq!(snaps, [0, 3, 2, 2], "每个目标独立发号，不共用发送者代数");
    assert_eq!(
        st.poll_wait_step(0, &snaps, mask),
        (false, false),
        "新请求还没人应答，不许放行"
    );
    st.irq_ack(1);
    assert_eq!(st.poll_wait_step(0, &snaps, mask), (false, false));
    st.irq_ack(2);
    assert_eq!(st.poll_wait_step(0, &snaps, mask), (false, false));
    st.irq_ack(3);
    assert_eq!(
        st.poll_wait_step(0, &snaps, mask),
        (true, false),
        "各目标都应答过这一次才放行"
    );
}

/// 世代先后在半周期这一格：`is_newer` 的「领先」是相差 1 到 2^31 − 1；恰差 2^31
/// （半个周期，先后无从判定）按「不领先」算。原先只测过相差 1 与回绕两侧，`<` 写成
/// `<=` 照样绿。
#[test]
fn tlb_is_newer_halfway_point_is_not_newer() {
    for base in [
        0u32,
        1,
        0x4000_0000,
        0x7FFF_FFFF,
        0x8000_0000,
        u32::MAX - 1,
        u32::MAX,
    ] {
        assert!(!is_newer(base, base), "相等不算领先");
        assert!(is_newer(base.wrapping_add(1), base));
        assert!(
            is_newer(base.wrapping_add(0x7FFF_FFFF), base),
            "差 2^31 − 1 仍算领先"
        );
        assert!(
            !is_newer(base.wrapping_add(0x8000_0000), base),
            "恰差 2^31 不算领先"
        );
        assert!(!is_newer(base.wrapping_add(0x8000_0001), base));
        assert!(!is_newer(base.wrapping_sub(1), base), "落后一格是旧值");
    }
}
