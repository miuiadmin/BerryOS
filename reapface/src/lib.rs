//! 回收排水面判定律（回收排水点饥饿刀 W3-KL4 的 host 钉板件，W3-Q141）。
//!
//! **动机**：`sched/src/sched.rs::reap_drain` + `kernel/src/process.rs::
//! ht_drain_flush` 是退出资源的两条异步回收链（REAPQ = Task Box + 16KiB
//! 内核栈；HT_DRAINQ = 已死进程句柄表 drain，每拍 ≤32 条分块）。两者的
//! 判定律（tick 入口排水的 CPU0 门、免锁空门与锁窗权威重读的双检形、
//! 分块 LIFO 弹出序、溢出同步回退与 loud ≤4 次防风暴）此前只活在
//! aarch64-only crate（sched 依赖 HAL global_asm，kernel 依赖 sched——host
//! 测均不可达），ktest 语境 v1 无 reap 覆盖不到。run24b/24d 实证：排水点
//! 只有 idle 环顶与 yield 尾时，RQ 恒非空的忙核上两链自 push 起零 flush
//! （`exited=52 dq=52` 恒等）→ PROCESS_LIVE 撞帽 64 → spawn -ENOMEM 级联。
//! 本 crate 把这些判定律按值域抽成纯函数 + 表驱动测试，`sched`/`kernel`
//! 侧消费同一函数（零第二实现——抽离即唯一事实源；balface/frzface 同款
//! 纪律）。
//!
//! 抽离面（与 sched/kernel 侧逐字对齐，改这里的语义 = 改内核行为）：
//! - [`tick_drain_due`]：tick 入口第三排水点的 CPU0 门（REAPQ 的 drain 点
//!   契约 = CPU0 idle/tick 消化，副核防御 yield 面不 drain）。
//! - [`reap_drain_kl_conflict`]：`reap_drain` 的 REAPQ 段让位判据（在身
//!   KERN_LOCK 而 REAPQ 位不在集——取 REAPQ 会逆七类全序，本拍跳过）。
//! - [`reap_drain_defer_all`]：`reap_drain` 的整拍让位判据（IRQ 流打断
//!   任务态打印窗——被断流在身 PRINT_LOCK，REAPQ 段与尾钩子都不进）。
//! - [`reap_gate`]：REAPQ 免锁空门 + 锁窗权威重读的双检裁决（Relaxed
//!   门读 == 0 短路免锁；非零 → 锁窗内 Acquire 重读定真值）。
//! - [`chunk_pop`]：分块 LIFO 弹出的条数律（`len > 0 ∧ n < CHUNK`——
//!   REAPQ 全排、HT_DRAINQ ≤32 条/拍）。
//! - [`bounded_push`]：定长队列 push 裁决（有空位入队 / 满队溢出）+
//!   loud 防风暴计数推进（≤4 次后静默）。
//!
//! 退出链的入口一侧另有三条（多核延杀，2026-12-05 起；见文末「多核延杀」
//! 段）：[`DeferKill`]（延杀标记的首标律与唯一消费点）、[`ckpt_can_fire`]
//! （当前任务延杀检查点只在零锁点开火）、[`terminate_residual`]（群杀空手
//! 而归的两态裁决）。本 crate 自此带一枚原子类型（`DeferKill` 内部一个
//! `AtomicU64`）——判定律仍是纯函数，标记本体是 `Task` 内嵌的数据面。
//!
//! 域界（物理臂留 sched/kernel）：REAPQ 槽数组/REAPQ_LEN 原子/REAPQ_LOCK、
//! HT_DRAINQ static mut/KL 门、`Box::from_raw` Drop 链、REAP_POST_HOOK 槽、
//! 打印发射——本面只钉「门怎么判、条数怎么定」的数定律。槽内容与锁
//! 活动以参数注入。

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

use core::sync::atomic::{AtomicU64, Ordering};

/// REAPQ 槽容量（`sched/src/sched.rs::REAPQ_CAP` 镜像——溢出即 Task Box
/// 泄漏，cap 256 = SMP churn 实测峰值 33-60 的 4-8× 余量）。
pub const REAPQ_CAP: usize = 256;

/// HT_DRAINQ 槽容量（`kernel/src/process.rs::HT_DRAINQ_CAP` 镜像——溢出
/// 退回同步 drain，语义零漂不泄漏）。
pub const HT_DRAINQ_CAP: usize = 256;

/// 单次 flush 的 drain 条数帽（`kernel/src/process.rs::HT_DRAINQ_CHUNK`
/// 镜像——摊平 KL 持有窗：churn 峰值 33-60 下 ≤2 拍清空）。
pub const HT_DRAINQ_CHUNK: usize = 32;

/// 溢出 loud 打印次数帽（REAPQ/HT_DRAINQ 两队列同值防风暴——超帽后
/// 静默，计数饱和不再上探）。
pub const OVERFLOW_LOUD_CAP: usize = 4;

/// tick 入口第三排水点的 CPU0 门（W3-KL4-b）：`cpu == 0` 才排水。
///
/// 契约依据：tick 入口的排水只挂 CPU0（中断语境取锁的论证按 CPU0 的被
/// 打断形态立论）；`reap_drain` 的尾钩子（HT_DRAINQ 的 flush）跟着
/// `reap_drain` 的调用面走，两核都到。回收排水刀起 REAPQ 每核
/// 一份：各核的 `yield_now` 尾、SVC 派发尾与 idle/park 环顶都排**本核
/// 槽**、不经本门；副核没有 tick 入口排水，忙核上由片燃尽拍的回收让点把
/// cur 逼回 park 环顶。tick 入口排在 `note_tick_entry` 之后、副核早退门
/// 之前：两核都记 tick、仅 CPU0 排水。
pub const fn tick_drain_due(cpu: usize) -> bool {
    cpu == 0
}

/// `reap_drain` 的 REAPQ 段让位判据（雷册 §A154）：`kl_held`（本核在身
/// KERN_LOCK）∧ `!reapq_bit_held`（REAPQ 持有位不在集）= REAPQ 段将物理取
/// REAPQ。
///
/// 锁序前提的全称：REAPQ 段物理取锁的时刻，在身锁里不得有 rank 高于 REAPQ
/// 的任何一把（七类全序 SQ>队列>REAPQ>表>分配器>ASID>打印）。现役可达的
/// 只有两把——KERN_LOCK 与 PRINT_LOCK（后者见 [`reap_drain_defer_all`]），
/// 本判据管前者：带着 KERN_LOCK 取 REAPQ 是逆序。位感知退化只在位在集时
/// 成立，入口类不含 REAPQ 位的执行流会落进这个形态：SVC 0x3F（锁类
/// RQ_TABLE）续行到 yield 切回尾，在身 RQ0、RQ1、KERN_LOCK；0x2E 类
/// send/recv 在解蔽拷贝窗里被 tick 打断，被断流在身 KERN_LOCK。冲突时
/// 跳过 REAPQ 段、尾钩子照跑。被跳过的排水没有硬上界：由下一个不在解蔽
/// 持锁窗内送达的 tick 或 idle 环顶承接（每拍一个时间片，连续落进窗里的
/// 概率按窗占比几何衰减）；忙核上以 tick 入口排水点在席为前提。
pub const fn reap_drain_kl_conflict(kl_held: bool, reapq_bit_held: bool) -> bool {
    kl_held && !reapq_bit_held
}

/// `reap_drain` 的整拍让位判据（雷册 §A154）：`preempt_disabled`（本核禁切
/// 计数大于零——被打断的执行流正处在「IRQ 解蔽持锁窗」内）∧ `!kl_held` =
/// 被断流在身 PRINT_LOCK（任务态打印包络：`with_print_lock` 只加禁切计数，
/// 不动中断屏蔽）。此时 REAPQ 段与尾钩子都不进：REAPQ 段在 PRINT_LOCK 下
/// 取 REAPQ 是逆序；尾钩子在 KERN_LOCK 不在身时会物理取 KERN_LOCK（空队
/// 也取），与对核「持 KERN_LOCK 等打印锁」成环。禁切计数大于零而
/// KERN_LOCK 在身的是 send/recv 拷贝窗，不归本判据——那一形态的 REAPQ 段
/// 由 [`reap_drain_kl_conflict`] 跳过，尾钩子在被断流的 KERN_LOCK 窗内
/// 退化跑（既有形）。任务态（yield 切回尾、idle 环顶）禁切计数恒零，本判据
/// 恒假。
pub const fn reap_drain_defer_all(kl_held: bool, preempt_disabled: bool) -> bool {
    preempt_disabled && !kl_held
}

/// REAPQ 排水双检裁决（`reap_drain` 体内）。
///
/// 判序（与 sched 侧逐字对齐）：
/// 1. 免锁空门：锁窗外 `gate_len`（Relaxed 读）`== 0` → [`ReapGate::Empty`]
///    短路（真空无竞争面——零假阳性：占用数的减点唯一 = 槽核自己的排水，
///    观察到的 0 必为真空或初值；唯一漏读形 = 对核压进来的杀链条目恰落门
///    后，一拍有界、下一排水点兜底）。
/// 2. 锁窗权威重读：门读非零 → 取 REAPQ 锁，窗内 `authoritative_len`
///    （Acquire 读）定真值——push/drain 两写者全持锁，窗内无并发写。
///    重读仍非零 → [`ReapGate::Drain`]（全排：`0..n` 逐槽 drop 后清零）；
///    重读归零 → [`ReapGate::Empty`]（门读为旧非零——他路已排空，零
///    drop 零写）。
///
/// 单核/未参与态下第 2 步的重读恒等于门读（无第二写者）。
pub fn reap_gate(gate_len: usize, authoritative_len: usize) -> ReapGate {
    if gate_len == 0 {
        ReapGate::Empty
    } else if authoritative_len == 0 {
        ReapGate::Empty
    } else {
        ReapGate::Drain(authoritative_len)
    }
}

/// [`reap_gate`] 裁决结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReapGate {
    /// 不排（真空或已被他路排空——零锁活动或零 drop）。
    Empty,
    /// 全排 `0..len` 槽（len = 锁窗权威读 ≥ 1）。
    Drain(usize),
}

/// 分块 LIFO 弹出的本次条数（`ht_drain_flush` 的 while 条件折叠）：队列
/// 非空时 `min(len, CHUNK)`，空队 0（免 KL 取放）。
///
/// REAPQ 侧全排（无分块帽——Task Box drop 零重活）走 [`ReapGate::Drain`]
/// 的权威 len；HT_DRAINQ 侧每拍 ≤[`HT_DRAINQ_CHUNK`] 条摊平 KL 窗。
/// `len` 域外值（> CAP，防御面）同样被 CHUNK 夹住——纯函数不 panic。
#[inline]
pub fn chunk_pop(len: usize) -> usize {
    if len == 0 {
        0
    } else {
        len.min(HT_DRAINQ_CHUNK)
    }
}

/// 定长队列 push 裁决（`reapq_push` / `defer_ht_drain` 共律）+ loud
/// 防风暴计数推进。
///
/// - `len < cap` → [`PushVerdict::Push`]：条目入 `len` 槽、len +1（先槽
///   后计数——窗内程序序 = 槽写先落、计数后涨，免锁门读到的非零所示
///   槽数必已写）。
/// - `len >= cap`（满队溢出）→ [`PushVerdict::Overflow`]：REAPQ 侧 =
///   Task Box 泄漏 + loud；HT_DRAINQ 侧 = 退回同步 drain（语义零漂）+
///   loud。loud 计数 `warned < OVERFLOW_LOUD_CAP` 才打（打后 +1），满帽
///   静默。
///
/// 返回 `(裁决, 新 warned 计数)`——sched/kernel 侧的 `REAPQ_WARNED`/
/// `HT_DRAINQ_WARNED` static 按此写回。
pub fn bounded_push(len: usize, cap: usize, warned: usize) -> (PushVerdict, usize) {
    if len < cap {
        return (PushVerdict::Push, warned);
    }
    let (loud, next) = if warned < OVERFLOW_LOUD_CAP {
        (true, warned + 1)
    } else {
        (false, warned)
    };
    (PushVerdict::Overflow { loud, sync_fallback: false }, next)
}

/// [`bounded_push`] 裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushVerdict {
    /// 有空位：条目写入 `len` 槽。
    Push,
    /// 满队溢出。`loud` = 本次打 loud 行（帽内）。`sync_fallback` 恒
    /// false（见下）。
    Overflow { loud: bool, sync_fallback: bool },
}

/// HT_DRAINQ 入队裁决（`defer_ht_drain`）：同 [`bounded_push`] 的容量律，
/// 溢出臂改判**同步回退**（钩子内 drain+release——旧路径原样，延迟尖峰
/// 但语义零漂，绝不泄漏钉住引用）。
pub fn bounded_push_ht(len: usize, cap: usize, warned: usize) -> (PushVerdict, usize) {
    match bounded_push(len, cap, warned) {
        (PushVerdict::Push, w) => (PushVerdict::Push, w),
        (PushVerdict::Overflow { loud, .. }, w) => {
            (PushVerdict::Overflow { loud, sync_fallback: true }, w)
        }
    }
}

// ---- 多核延杀（延杀刀，2026-12-05）----
//
// `process_terminate` / `process_exit` 的群杀原先只摘调用者本核环上的线程，
// 对核环上的 Ready/Running 线程够不着（进程杀不死）。延杀 = 调用者在**对核环
// 的锁窗里**给目标线程打一枚标记，由它所在的核在下一个调度点（系统调用
// 返回边界、tick、阻塞入口）或闲窗（idle 环顶、park 醒窗）就地收口——
// 不开第二退出面，对核环上只标记、绝不跨核摘环。
//
// 本面钉三条律（物理臂留 sched/kernel）：
// - [`DeferKill`]：标记本体（一个原子字：待办位加首因码）。首标律、唯一
//   消费点、首因码不被后到的 terminate 覆盖。
// - [`ckpt_can_fire`]：当前任务延杀检查点的开火律——只在零锁点开火。
// - [`terminate_residual`]：群杀空手而归时的裁决——两态，绝不落未 start
//   收口。

/// 结构锁四位（sched `HELD_SQ | HELD_RQ0 | HELD_RQ1 | HELD_REAPQ` 的位值
/// 镜像：bit1..=4）。`held_locks` 的 bit6/bit7 是冻结位与限流位，不算结构
/// 锁——[`ckpt_can_fire`] 只看这四位。
pub const STRUCT_LOCKS: u8 = 0x1E;

/// 当前任务延杀检查点能否开火：`held_locks` 的结构锁四位全零、KERN_LOCK
/// 不在身、禁切计数为零，三者同时成立。
///
/// 依据：检查点开火后要把当前任务的包络补到全谱再走标准自退链（退出钩子
/// 内的 `wake_matching` 取 SQ、Drop 链要 KERN_LOCK 在身）。零锁点上补包络
/// 是升序取锁；带着锁补（0x2E 类系统调用体内的段出口检查点在身 SQ、双
/// RQ、KL）要在 KL 在身时取 REAPQ——逆七类全序。所以体内那几处不开火，
/// 让到派发尾（零锁，微秒之后）；`preempt_count` 大于零是被打印窗打断，
/// 同理不开。阻塞入口（`block_current` 入口）是另一条路——那里带锁补齐
/// 由 sched 侧按位分步做（KL 先放、REAPQ 升序补、KL 再取），不走本律。
pub const fn ckpt_can_fire(held_locks: u8, kl_held: bool, preempt_count: u64) -> bool {
    held_locks & STRUCT_LOCKS == 0 && !kl_held && preempt_count == 0
}

/// 延杀标记（`Task` 内嵌一枚）。一个原子字：bit63 = 待办位，低 32 位 =
/// 首因码（terminate 的 `code`，任意 i32）。
///
/// 合同：
/// - [`DeferKill::mark`]：待办位已置返 `false`（不覆盖首因码、不重复
///   计数）；未置则把「待办位加本次码」一次写定并返 `true`。一次读改写
///   定形——两个标记者并发时恰有一个首标成功，码属于它。
/// - [`DeferKill::take`]：**唯一消费点**。清待办位并返首因码；未置返
///   `None`。标记与消费并发时恰有一方拿到码。
/// - 生产写点全在目标所在环的 RQ 锁窗内（标记者之间由锁串行）；消费点
///   在目标所在核。全局待办计数由调用方按两个方法的返回值增减。
pub struct DeferKill {
    state: AtomicU64,
}

impl DeferKill {
    /// 未标。
    pub const fn new() -> Self {
        Self { state: AtomicU64::new(0) }
    }

    /// 待办位（bit63）。
    const PENDING: u64 = 1 << 63;

    /// 打标记；返真 = 本次首标成功。
    pub fn mark(&self, code: i32) -> bool {
        let want = Self::PENDING | (code as u32 as u64);
        self.state
            .compare_exchange(0, want, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// 是否带标记（Acquire 读——其后的首因码读与标记写定同序）。
    #[inline]
    pub fn is_pending(&self) -> bool {
        self.state.load(Ordering::Acquire) & Self::PENDING != 0
    }

    /// 消费标记，返首因码；未标返 `None`。
    pub fn take(&self) -> Option<i32> {
        let prev = self.state.swap(0, Ordering::AcqRel);
        if prev & Self::PENDING != 0 {
            Some((prev as u32) as i32)
        } else {
            None
        }
    }
}

/// 群杀空手而归（两队列加对核环都没找到目标线程）而进程已 start 时的
/// 裁决：[`TerminateResidual::Done`] = 进程已退（对核被标者在调用返回前
/// 自己走完末钩子），返 0；[`TerminateResidual::Retry`] = 进程仍活（偷取
/// 迁移窗里目标线程不在任何环上），调用方可重试。
///
/// 两种都**绝不落未 start 收口**——那会把还在跑的进程标 Exited 并当场排空
/// 它的句柄表。把 `Retry` 报成「可重试的 AGAIN」还是「忙」由 kernel 侧定
/// （现行 = `-EBUSY`）。
pub const fn terminate_residual(exited: bool) -> TerminateResidual {
    if exited {
        TerminateResidual::Done
    } else {
        TerminateResidual::Retry
    }
}

/// [`terminate_residual`] 的裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminateResidual {
    /// 进程已退： terminate 返 0。
    Done,
    /// 进程仍活：调用方可重试。
    Retry,
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::AtomicUsize;

    // ---- tick_drain_due：tick 入口第三排水点 CPU0 门 ----

    #[test]
    fn tick_drain_cpu0_only() {
        assert!(tick_drain_due(0));
        assert!(!tick_drain_due(1));
        assert!(!tick_drain_due(2), "域外核号不排（K=2 硬件口径下不出现）");
        assert!(!tick_drain_due(usize::MAX));
    }

    #[test]
    fn tick_drain_is_const_fn() {
        // const 语境钉板（消费点 if 常量折叠——IRQ 入口零调用开销）。
        const C0: bool = tick_drain_due(0);
        const C1: bool = tick_drain_due(1);
        assert!(C0);
        assert!(!C1);
    }

    // ---- reap_gate：免锁空门 + 锁窗权威重读双检 ----

    #[test]
    fn reap_gate_gate_zero_short_circuits() {
        // 门读 0：短路免锁——权威读无论是何值不参与（消费侧不取锁，
        // 不会读到；纯面注入域外值仍判 Empty = 短路律优先）。
        assert_eq!(reap_gate(0, 0), ReapGate::Empty);
        assert_eq!(reap_gate(0, 1), ReapGate::Empty);
        assert_eq!(reap_gate(0, REAPQ_CAP), ReapGate::Empty);
    }

    #[test]
    fn reap_gate_gate_nonzero_authority_decides() {
        // 门读非零 → 权威读定真值。
        assert_eq!(reap_gate(1, 0), ReapGate::Empty, "门读为旧非零、他路已排空");
        assert_eq!(reap_gate(1, 1), ReapGate::Drain(1));
        assert_eq!(reap_gate(2, 3), ReapGate::Drain(3), "权威读可大于门读（窗内新 push）");
        assert_eq!(reap_gate(3, 2), ReapGate::Drain(2), "权威读可小于门读（不可达防御形，仍按权威值排）");
        assert_eq!(reap_gate(1, REAPQ_CAP), ReapGate::Drain(REAPQ_CAP));
    }

    #[test]
    fn reap_gate_full_small_matrix() {
        for g in 0usize..5 {
            for a in 0usize..5 {
                let want = if g == 0 || a == 0 {
                    ReapGate::Empty
                } else {
                    ReapGate::Drain(a)
                };
                assert_eq!(reap_gate(g, a), want, "gate={g} auth={a}");
            }
        }
    }

    #[test]
    fn reap_gate_drain_len_never_zero() {
        // Drain 形的 len 恒 ≥1（空队列永不进 drop 环——零空转）。
        for g in [1usize, 2, 64, REAPQ_CAP] {
            for a in [1usize, 2, 255, REAPQ_CAP] {
                match reap_gate(g, a) {
                    ReapGate::Drain(n) => assert!(n >= 1 && n <= REAPQ_CAP),
                    ReapGate::Empty => panic!("非零对必须 Drain"),
                }
            }
        }
    }

    // ---- chunk_pop：HT_DRAINQ 分块 LIFO 条数律 ----

    #[test]
    fn chunk_pop_zero_when_empty() {
        assert_eq!(chunk_pop(0), 0);
    }

    #[test]
    fn chunk_pop_below_chunk_takes_all() {
        for len in 1..HT_DRAINQ_CHUNK {
            assert_eq!(chunk_pop(len), len, "len={len}");
        }
        assert_eq!(chunk_pop(HT_DRAINQ_CHUNK), HT_DRAINQ_CHUNK);
    }

    #[test]
    fn chunk_pop_capped_at_chunk() {
        for len in HT_DRAINQ_CHUNK..=HT_DRAINQ_CAP {
            assert_eq!(chunk_pop(len), HT_DRAINQ_CHUNK, "len={len}");
        }
        // 域外防御：len > CAP 仍被 CHUNK 夹住不 panic。
        assert_eq!(chunk_pop(HT_DRAINQ_CAP + 1), HT_DRAINQ_CHUNK);
        assert_eq!(chunk_pop(usize::MAX), HT_DRAINQ_CHUNK);
    }

    #[test]
    fn chunk_pop_two_beats_clears_churn_peak() {
        // 设计账钉板：churn 峰值 33-60（process.rs 块头注）≤2 拍清空。
        for peak in [33usize, 40, 50, 60] {
            let mut len = peak;
            let mut beats = 0;
            while len > 0 {
                len -= chunk_pop(len);
                beats += 1;
            }
            assert_eq!(beats, 2, "peak={peak}：32 条/拍下 ≤2 拍清空");
        }
        // 恰 64 = 2 拍恰清；65 = 3 拍。
        let mut len = 64usize;
        let mut beats = 0;
        while len > 0 {
            len -= chunk_pop(len);
            beats += 1;
        }
        assert_eq!(beats, 2);
        let mut len = 65usize;
        let mut beats = 0;
        while len > 0 {
            len -= chunk_pop(len);
            beats += 1;
        }
        assert_eq!(beats, 3);
    }

    #[test]
    fn chunk_pop_lifo_order_model() {
        // LIFO 弹出序模型（栈数组）：flush 一次后队列深度 = len - pop，
        // 弹出的是尾段条目（后进先出——条目间无序依赖，各自独立 drain）。
        let mut q: Vec<usize> = (1..=40).collect();
        let pop = chunk_pop(q.len());
        assert_eq!(pop, 32);
        let mut popped: Vec<usize> = q.split_off(q.len() - pop);
        assert_eq!(q, (1..=8).collect::<Vec<_>>());
        popped.sort_unstable();
        assert_eq!(popped, (9..=40).collect::<Vec<_>>());
    }

    // ---- bounded_push：定长队列 push 裁决 + loud 防风暴 ----

    #[test]
    fn bounded_push_pushes_below_cap() {
        for len in [0usize, 1, 32, 255] {
            let (v, w) = bounded_push(len, REAPQ_CAP, 0);
            assert_eq!(v, PushVerdict::Push, "len={len}");
            assert_eq!(w, 0, "入队臂不动 warned");
        }
    }

    #[test]
    fn bounded_push_overflow_loud_then_silent() {
        // 满队：前 4 次溢出 loud（计数 0→4），之后静默且计数饱和。
        let mut warned = 0usize;
        for i in 0..12 {
            let (v, w) = bounded_push(REAPQ_CAP, REAPQ_CAP, warned);
            match v {
                PushVerdict::Overflow { loud, sync_fallback } => {
                    assert_eq!(loud, i < 4, "第 {i} 次溢出 loud 应 = {}", i < 4);
                    assert!(!sync_fallback, "REAPQ 侧溢出 = 泄漏非同步回退");
                }
                PushVerdict::Push => panic!("满队不得入队"),
            }
            warned = w;
        }
        assert_eq!(warned, OVERFLOW_LOUD_CAP, "计数饱和不上探");
    }

    #[test]
    fn bounded_push_overflow_warn_count_advances() {
        let (_, w1) = bounded_push(256, 256, 0);
        assert_eq!(w1, 1);
        let (_, w2) = bounded_push(256, 256, w1);
        assert_eq!(w2, 2);
        let (_, w3) = bounded_push(256, 256, 3);
        assert_eq!(w3, 4);
        let (_, w4) = bounded_push(256, 256, 4);
        assert_eq!(w4, 4, "满帽后不推进");
        let (_, w5) = bounded_push(256, 256, 9);
        assert_eq!(w5, 9, "域外计数不回卷不 panic");
    }

    #[test]
    fn bounded_push_cap_edge() {
        // 恰界：len == cap 即溢出；len == cap-1 仍入队。
        assert_eq!(bounded_push(REAPQ_CAP - 1, REAPQ_CAP, 0).0, PushVerdict::Push);
        assert_eq!(
            bounded_push(REAPQ_CAP, REAPQ_CAP, 0).0,
            PushVerdict::Overflow { loud: true, sync_fallback: false }
        );
        // 小 cap 泛化（纯函数不绑 256）。
        assert_eq!(bounded_push(0, 1, 0).0, PushVerdict::Push);
        assert_eq!(
            bounded_push(1, 1, 0).0,
            PushVerdict::Overflow { loud: true, sync_fallback: false }
        );
        // 域外：len > cap 按满队处理（不 panic 不回卷）。
        assert!(matches!(
            bounded_push(usize::MAX, REAPQ_CAP, 0).0,
            PushVerdict::Overflow { .. }
        ));
    }

    // ---- bounded_push_ht：HT_DRAINQ 溢出 = 同步回退 ----

    #[test]
    fn bounded_push_ht_overflow_is_sync_fallback() {
        let (v, w) = bounded_push_ht(HT_DRAINQ_CAP, HT_DRAINQ_CAP, 0);
        assert_eq!(
            v,
            PushVerdict::Overflow { loud: true, sync_fallback: true },
            "HT_DRAINQ 满队 = 钩子内同步 drain+release，绝不泄漏钉住引用"
        );
        assert_eq!(w, 1);
        // 未满 = 正常入队（与 REAPQ 侧同律）。
        assert_eq!(bounded_push_ht(0, HT_DRAINQ_CAP, 0).0, PushVerdict::Push);
        assert_eq!(bounded_push_ht(HT_DRAINQ_CAP - 1, HT_DRAINQ_CAP, 4).0, PushVerdict::Push);
    }

    #[test]
    fn bounded_push_ht_loud_cap_matches_reapq() {
        // 两队列 loud 帽同值（防风暴同律）。
        let mut warned = 0usize;
        let mut louds = 0;
        for _ in 0..10 {
            let (v, w) = bounded_push_ht(HT_DRAINQ_CAP, HT_DRAINQ_CAP, warned);
            if let PushVerdict::Overflow { loud: true, sync_fallback: true } = v {
                louds += 1;
            }
            warned = w;
        }
        assert_eq!(louds, OVERFLOW_LOUD_CAP);
        assert_eq!(warned, OVERFLOW_LOUD_CAP);
    }

    // ---- 常量冻结锚（与 sched/kernel 侧 const 逐值对齐——改值须双侧联动）----

    #[test]
    fn constants_frozen() {
        assert_eq!(REAPQ_CAP, 256);
        assert_eq!(HT_DRAINQ_CAP, 256);
        assert_eq!(HT_DRAINQ_CHUNK, 32);
        assert_eq!(OVERFLOW_LOUD_CAP, 4);
    }

    #[test]
    fn tick_drain_three_point_contract() {
        // 三排水点契约钉板（W3-KL4-b 后形态）：idle 环顶 / yield 切回尾 /
        // tick 入口——三点全走 CPU0 门。
        for cpu in 0..2 {
            assert_eq!(tick_drain_due(cpu), cpu == 0);
        }
    }

    // ---- reap_drain 的两条让位判据（雷册 §A154）----

    #[test]
    fn reap_drain_kl_conflict_truth_table() {
        // 期望值逐格写死，不抄函数体：只有「KERN_LOCK 在身、REAPQ 位不在集」是冲突。
        assert!(!reap_drain_kl_conflict(false, false), "KL 不在身、位不在集：照排");
        assert!(!reap_drain_kl_conflict(false, true), "KL 不在身、位在集：退化");
        assert!(reap_drain_kl_conflict(true, false), "KL 在身、位不在集：冲突");
        assert!(!reap_drain_kl_conflict(true, true), "KL 在身、位在集：退化");
    }

    #[test]
    fn reap_drain_kl_conflict_flows() {
        // 到达 reap_drain 且在身 KERN_LOCK 的现役形态：SVC 0x3F（锁类 RQ_TABLE）
        // 续行到 yield 切回尾、0x2E 拷贝窗里被 tick 打断——REAPQ 位不在集，冲突。
        assert!(reap_drain_kl_conflict(true, false));
        // idle 环顶、tick 打断 EL0：KERN_LOCK 不在身，照排。
        assert!(!reap_drain_kl_conflict(false, false));
    }

    #[test]
    fn reap_drain_defer_all_truth_table() {
        // 期望值逐格写死：只有「禁切计数大于零、KERN_LOCK 不在身」（打印窗）整拍让位。
        assert!(!reap_drain_defer_all(false, false), "打断 EL0、idle 环顶");
        assert!(reap_drain_defer_all(false, true), "打印包络窗里被打断");
        assert!(!reap_drain_defer_all(true, false), "yield 切回尾在身 KL（SVC 0x3F）");
        assert!(!reap_drain_defer_all(true, true), "send/recv 拷贝窗里被打断");
    }

    #[test]
    fn reap_drain_defer_all_flows() {
        // SVC 0x3F 续行尾：KL 在身、禁切计数为零——不整拍让位，尾钩子照跑。
        assert!(!reap_drain_defer_all(true, false));
        // idle 环顶：两样都不在。
        assert!(!reap_drain_defer_all(false, false));
        // tick 打断 console 任务的打印窗：KL 不在身、禁切计数大于零——整拍让位。
        assert!(reap_drain_defer_all(false, true));
        // tick 打断 0x2E 拷贝窗：KL 在身、禁切计数大于零——不整拍让位。
        assert!(!reap_drain_defer_all(true, true));
    }

    #[test]
    fn drain_laws_are_const_fn() {
        const CONFLICT: bool = reap_drain_kl_conflict(true, false);
        const DEFER: bool = reap_drain_defer_all(false, true);
        assert!(CONFLICT);
        assert!(DEFER);
    }

    // ---- 多核延杀：DeferKill 首标律 / 唯一消费点 / 首因码 ----

    #[test]
    fn defer_kill_mark_is_first_cause_only() {
        let k = DeferKill::new();
        assert!(!k.is_pending());
        assert_eq!(k.take(), None, "未标即取：None（不算一次消费）");
        assert!(k.mark(90), "首标成功");
        assert!(k.is_pending());
        // 后到的 terminate：不覆盖首因码。
        assert!(!k.mark(91), "已标再标：不算首标");
        assert!(!k.mark(90), "同码再标：同样不算首标");
        assert_eq!(k.take(), Some(90), "首因码归首次 terminate");
        assert!(!k.is_pending());
        assert_eq!(k.take(), None, "标记只能被消费一次");
    }

    #[test]
    fn defer_kill_zero_and_negative_codes_survive() {
        // 进程码 0（process_exit(0)）与负码（故障杀 -14）都是合法首因码：
        // 待办位与码分字段，码不能当「有没有标记」的判据。
        for code in [0i32, -14, -1, i32::MAX, i32::MIN] {
            let k = DeferKill::new();
            assert!(k.mark(code));
            assert_eq!(k.take(), Some(code), "码 {code} 往返失真");
            assert!(!k.is_pending(), "取后待办位须清（码 {code}）");
        }
    }

    #[test]
    fn defer_kill_remark_after_take_is_a_new_first_cause() {
        // 消费之后再标是一次新的首标（码可以不同）：生产里走不到——被标者
        // 一经消费就离环了——合同上仍须成立，否则「取后再标」会静默丢标记。
        let k = DeferKill::new();
        assert!(k.mark(7));
        assert_eq!(k.take(), Some(7));
        assert!(k.mark(9));
        assert_eq!(k.take(), Some(9));
    }

    #[test]
    fn defer_kill_concurrent_takes_single_winner() {
        // 标记与两个并发消费者：恰有一方拿到码，全局计数不丢不多。
        let k = DeferKill::new();
        assert!(k.mark(42));
        let (a, b) = std::thread::scope(|s| {
            let a = std::thread::Builder::new()
                .spawn_scoped(s, || k.take())
                .expect("spawn");
            let b = std::thread::Builder::new()
                .spawn_scoped(s, || k.take())
                .expect("spawn");
            (a.join().expect("join"), b.join().expect("join"))
        });
        let winners = [a, b].into_iter().flatten().collect::<Vec<_>>();
        assert_eq!(winners, vec![42], "恰一个消费者拿到首因码");
        assert!(!k.is_pending());
    }

    #[test]
    fn defer_kill_concurrent_markers_single_first_cause() {
        // N 个并发标记者：恰一个首标成功，码属于它；标记者不串行（合同外的
        // 形）也不产生「两位都以为首标成功」的计数漂移。
        const N: usize = 8;
        let k = DeferKill::new();
        let firsts = AtomicUsize::new(0);
        let (k, firsts) = (&k, &firsts);
        std::thread::scope(|s| {
            for i in 0..N {
                std::thread::Builder::new()
                    .spawn_scoped(s, move || {
                        if k.mark(100 + i as i32) {
                            firsts.fetch_add(1, Ordering::SeqCst);
                        }
                    })
                    .expect("spawn");
            }
        });
        let (k, firsts) = (&*k, &*firsts);
        assert_eq!(firsts.load(Ordering::SeqCst), 1, "恰一个首标成功");
        let code = k.take().expect("已标");
        assert!(
            (100..100 + N as i32).contains(&code),
            "首因码须是某一个标记者的码（实得 {code}）"
        );
    }

    // ---- 多核延杀：检查点开火律 ----

    #[test]
    fn ckpt_can_fire_truth_table() {
        // 期望值逐格写死：只有三项全成立才开火。
        assert!(ckpt_can_fire(0x00, false, 0), "零锁点：派发尾、tick、打断 EL0 的 RX 中断");
        assert!(!ckpt_can_fire(0x02, false, 0), "SQ 在身");
        assert!(!ckpt_can_fire(0x04, false, 0), "RQ0 在身");
        assert!(!ckpt_can_fire(0x08, false, 0), "RQ1 在身");
        assert!(!ckpt_can_fire(0x10, false, 0), "REAPQ 在身");
        assert!(!ckpt_can_fire(0x2E, false, 0), "0x2E 类体内（SQ+双 RQ+表位）");
        assert!(!ckpt_can_fire(0x3E, false, 0), "全谱类体内");
        assert!(!ckpt_can_fire(0x00, true, 0), "KL 在身而任务位全零（表位不在任务上的形态）");
        assert!(!ckpt_can_fire(0x00, false, 1), "打印窗里被打断（禁切计数大于零）");
        assert!(!ckpt_can_fire(0x3E, true, 2), "三者全不成立");
    }

    #[test]
    fn ckpt_can_fire_ignores_frozen_and_throttle_bits() {
        // bit6 冻结位、bit7 限流位住在同一个 held_locks 字节里：被冻结的
        // Running 线程正是要在检查点死掉的那一类，这两位不得挡开火。
        assert!(ckpt_can_fire(0x40, false, 0), "冻结位不挡");
        assert!(ckpt_can_fire(0x80, false, 0), "限流位不挡");
        assert!(ckpt_can_fire(0xC0, false, 0), "两位同在也不挡");
        assert!(!ckpt_can_fire(0xC2, false, 0), "叠加结构位照挡");
    }

    #[test]
    fn struct_locks_mask_matches_field_bits() {
        // 位值镜像钉板：bit1..=4 四位，别的位都不算结构锁。
        assert_eq!(STRUCT_LOCKS, 0x1E);
        assert_eq!(STRUCT_LOCKS.count_ones(), 4);
        assert_eq!(STRUCT_LOCKS & 0xC0, 0, "冻结位与限流位不在结构锁里");
    }

    // ---- 多核延杀：群杀空手而归的两态 ----

    #[test]
    fn terminate_residual_two_states() {
        assert_eq!(terminate_residual(true), TerminateResidual::Done, "已退：幂等成功");
        assert_eq!(terminate_residual(false), TerminateResidual::Retry, "仍活：可重试");
    }

    #[test]
    fn defer_kill_laws_are_const_fn() {
        const FIRE: bool = ckpt_can_fire(0x40, false, 0);
        const NO_FIRE: bool = ckpt_can_fire(0x0E, false, 0);
        const RES: TerminateResidual = terminate_residual(false);
        assert!(FIRE);
        assert!(!NO_FIRE);
        assert_eq!(RES, TerminateResidual::Retry);
    }
}
