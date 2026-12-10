//! oneshot 收紧律 host 钉板（忙核 arm-to-nearest-deadline）。
//!
//! 另钉授片后条件复收紧的序列律（arm_slice 收紧刀补审 2026-11-24，r1 到
//! r4）：把「入口重臂 → 入口收紧 → 授片臂夹取 → 写过才复收紧」建成纯值
//! 模型，小整数穷举。夹取律单源 = `tickface/src/lib.rs`，同样经 `#[path]`
//! 挂入（其自带测试随之并入本面板）。改 `retighten_wake_src`、
//! `arm_after_grant_rt` 或夹取律时必跑。
//!
//! 律单源 = `sched/src/oneshot.rs`（sched crate 本体 no_std + HAL 依赖不编
//! host——本面板经 `#[path]` mod 同源编译，一事实一归属；镜像 W3-Q2 起
//! 「face crate 单源」纪律的窗内变体：本刀律小、不立新 crate）。
//!
//! 跑法（justfile 配方 `test-oneshot` 同源）：
//!
//! ```sh
//! rustc --test sched/host/oneshot_law_test.rs -o target-cargo/oneshot_law_test \
//!   && target-cargo/oneshot_law_test
//! ```
// 律单源 = ../src/oneshot.rs：以 #[path] mod 挂入（include! 会把模块级 `//!`
// 内文档注释错置到非 crate 根——E0753；mod 形态下内文档注释合法保留）。
#[path = "../src/oneshot.rs"]
mod oneshot;

use oneshot::tighten_deadline;

/// 无到期 → 不收紧：现臂保持 = 周期 tick 兜底（忙核每 ≤1 slice 必有 tick）。
#[test]
fn t1_no_deadline_keep_periodic() {
    assert_eq!(tighten_deadline(None, 1_000), None);
    assert_eq!(tighten_deadline(None, u64::MAX), None);
}

/// 最近到期早于现臂 → 收紧到该截止（oneshot 精确唤醒的本体）。
#[test]
fn t2_earlier_deadline_tightens() {
    assert_eq!(tighten_deadline(Some(500), 1_000), Some(500));
    // 只差 1 拍也收（严格早即收——唤醒粒度塌缩靠的就是不取整）。
    assert_eq!(tighten_deadline(Some(999), 1_000), Some(999));
}

/// 同值幂等：恰等于现臂不重臂（省一次系统寄存器写，语义不变）。
#[test]
fn t3_equal_keeps() {
    assert_eq!(tighten_deadline(Some(1_000), 1_000), None);
    assert_eq!(tighten_deadline(Some(u64::MAX), u64::MAX), None);
}

/// 永不推迟（S-6 单调律同向）：晚于现臂的截止不触发重编——片终点/更早
/// 遗留截止仍是醒点，slice 硬底不丢（「deadline 跑步机饿死 tick」防线）。
#[test]
fn t4_later_never_pushes() {
    assert_eq!(tighten_deadline(Some(1_001), 1_000), None);
    assert_eq!(tighten_deadline(Some(u64::MAX), 1_000), None);
}

/// 过期头合法（park 先例语义）：d ≤ now < armed 时收紧到过期值——
/// arm_at compare 立即成立即醒、回环 expire_timeouts 承接；block 臂上
/// 「睡一个已过去的时间」即时醒（与 idle/park 路径同口径）。
#[test]
fn t5_expired_head_tightens_immediately() {
    let now = 5_000u64;
    let armed = now + 6_250_000; // 满片终点 @62.5MHz 口径
    assert_eq!(tighten_deadline(Some(now), armed), Some(now));
    assert_eq!(tighten_deadline(Some(0), armed), Some(0));
}

/// 极值域：armed = u64::MAX（深 park mask 残留等防御面）时除 MAX 外全收；
/// armed = 0（复位态）时无可收紧者——恒 None。
#[test]
fn t6_extremes() {
    assert_eq!(tighten_deadline(Some(u64::MAX - 1), u64::MAX), Some(u64::MAX - 1));
    assert_eq!(tighten_deadline(Some(0), u64::MAX), Some(0));
    assert_eq!(tighten_deadline(Some(0), 0), None);
    assert_eq!(tighten_deadline(None, 0), None);
}

/// 单调律全域抽查（确定性伪随机——同 seed 可复现）：Some 结果必严格小于
/// 现臂（只在更早方向移动），None 时最近截止必 ≥ 现臂——两分支合取即律
/// 的完备刻画。
#[test]
fn t7_monotonic_never_at_or_after_armed() {
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15; // 黄金比例常数起手（repo 散列先例）
    let mut next = || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    for _ in 0..10_000 {
        let armed = next();
        let nearest = next() % 8; // 混入 None 与重值域
        let n = if nearest == 7 { None } else { Some(next()) };
        match tighten_deadline(n, armed) {
            Some(d) => assert!(d < armed, "收紧结果必须严格早于现臂"),
            None => {
                if let Some(d) = n {
                    assert!(d >= armed, "不收紧时最近截止必须不早于现臂");
                }
            }
        }
    }
}

// ---- 授片后条件复收紧的序列律（arm_slice 收紧刀补审 2026-11-24）----
// 夹取律单源 = tickface（零依赖纯值域，同样以 #[path] mod 挂入）。
#[path = "../../tickface/src/lib.rs"]
mod tickface;

use tickface::{arm_slice_clamp, slice_cap};

/// 一步 tick 内 CVAL 的纯值序列模型（无寄存器）：
/// 1. 入口重臂满片 `now0 + slice`；
/// 2. 入口收紧（on_irq_tick 件一本体）：队列最近截止 `d_entry` 更早就收到它；
/// 3. 授片臂（`arm_after_grant` → `arm_slice` / `arm_slice_cap`，夹取律）；
/// 4. 条件复收紧：授片臂写过 CVAL 才把「此刻的队列最近截止 `d_rt`」与现臂
///    比较收紧。
/// `d_entry` 与 `d_rt` 分开取值——入口件一到授片臂之间睡者可能被 expire
/// 摘走，也可能有新睡者入队。
struct Seq {
    /// 入口收紧之后、授片臂之前的现臂。
    after_entry: u64,
    /// 授片臂是否写过 CVAL。
    wrote: bool,
    /// 授片臂之后、未做任何复收紧的现臂。
    after_grant: u64,
    /// 条件复收紧之后的现臂（现行行为）。
    cond: u64,
    /// 无条件复收紧之后的现臂（a4d09847 在片燃尽臂上的形态，对照用）。
    always: u64,
}

fn run_seq(now0: u64, d_entry: Option<u64>, now_a: u64, cap: u64, slice: u64, d_rt: Option<u64>) -> Seq {
    let after_entry = match d_entry {
        Some(d) => tighten_deadline(Some(d), now0 + slice).unwrap_or(now0 + slice),
        None => now0 + slice,
    };
    let want = now_a + slice_cap(cap, slice);
    let (after_grant, wrote) = match arm_slice_clamp(now_a, after_entry, want) {
        Some(w) => (w, true),
        None => (after_entry, false),
    };
    let cond = if wrote {
        tighten_deadline(d_rt, after_grant).unwrap_or(after_grant)
    } else {
        after_grant
    };
    let always = tighten_deadline(d_rt, after_grant).unwrap_or(after_grant);
    Seq { after_entry, wrote, after_grant, cond, always }
}

/// 穷举空间（小整数，确定性）：入口读钟 now0 固定；授片臂读钟 now_a 覆盖
/// 入口后 0 到 40；帽覆盖 0、开区间内各档、恰等于片长与超过片长；两个最近
/// 截止各取 88 到 151 与 None。约 120 万个序列。
fn seq_space() -> Vec<(u64, Option<u64>, u64, u64, Option<u64>)> {
    let now0 = 100u64;
    let mut ds: Vec<Option<u64>> = (88u64..152).map(Some).collect();
    ds.push(None);
    let mut v = Vec::new();
    for da in 0u64..41 {
        for cap in [0u64, 5, 50, 200, 999, 1_000, 2_000] {
            for &d_entry in &ds {
                for &d_rt in &ds {
                    v.push((now0, d_entry, now0 + da, cap, d_rt));
                }
            }
        }
    }
    v
}

/// 授片臂没写过 CVAL 时，它就没有改过现臂——入口收紧到的截止原样保留。
#[test]
fn r1_unwritten_leaves_entry_tightening_intact() {
    for (now0, d_entry, now_a, cap, _) in seq_space() {
        let s = run_seq(now0, d_entry, now_a, cap, 1_000, None);
        if !s.wrote {
            assert_eq!(s.after_grant, s.after_entry, "未写则现臂不动");
        }
    }
}

/// 写过时，条件复收紧把「此刻」的队列最近截止恢复到现臂处或之前——授片臂
/// 不会把一个仍在队的醒源截止推迟到它之后。
#[test]
fn r2_written_restores_current_nearest() {
    for (now0, d_entry, now_a, cap, d_rt) in seq_space() {
        let s = run_seq(now0, d_entry, now_a, cap, 1_000, d_rt);
        if s.wrote {
            let expect = match d_rt {
                Some(d) => d.min(s.after_grant),
                None => s.after_grant,
            };
            assert_eq!(s.cond, expect, "写过则复收紧到 min(授片后现臂, 此刻最近截止)");
        }
    }
}

/// 负控：缺口是真的。存在这样的序列——入口收紧到的截止在授片臂读钟之前
/// 流逝，授片臂把它改写成更晚的时刻；不做复收紧该截止被推迟，做了就恢复。
#[test]
fn r3_gap_is_real_without_retighten() {
    let mut hit = 0u64;
    let mut restored = 0u64;
    for (now0, d_entry, now_a, cap, d_rt) in seq_space() {
        let s = run_seq(now0, d_entry, now_a, cap, 1_000, d_rt);
        // 入口收紧到了一个截止，它在授片臂读钟时已流逝，且授片臂写过。
        if let Some(d) = d_entry {
            if s.after_entry == d && d <= now_a && s.wrote {
                hit += 1;
                assert!(s.after_grant > d, "缺口形态下授片臂把现臂推到该截止之后");
                if d_rt == Some(d) {
                    restored += 1;
                    assert_eq!(s.cond, d, "复收紧恢复到已流逝的截止（eret 后立即重入）");
                }
            }
        }
    }
    assert!(hit > 0, "穷举空间里必须找得到缺口形态，否则负控空转");
    assert!(restored > 0, "必须找得到带复收紧能恢复的点");
}

/// 条件化不丢东西：授片臂写过的全部序列上，条件复收紧与无条件复收紧终态
/// 逐一相同（未写的序列上无条件形对入口截止也是空操作——见 r1）。
#[test]
fn r4_conditional_equals_unconditional_when_written() {
    let mut written = 0u64;
    for (now0, d_entry, now_a, cap, d_rt) in seq_space() {
        let s = run_seq(now0, d_entry, now_a, cap, 1_000, d_rt);
        if s.wrote {
            written += 1;
            assert_eq!(s.cond, s.always, "写过时两种复收紧等价");
        } else {
            // 未写时无条件形可能收紧到一个新入队的更早截止（条件形留给
            // 下一拍入口件一）——那是条件化唯一的已知差异，这里只断言
            // 它不会晚于条件形。
            assert!(s.always <= s.cond, "无条件形只会更早或相同");
        }
    }
    assert!(written > 0, "穷举空间里必须找得到授片臂写过的序列");
}
