//! Per-CPU utilization EWMA——调度器给 PM 的**频率信号**（v1.3
//! `调点调度-v1.3.md` §6「簇 util 通路」最小件 / §7 预研建议④「频率归
//! PM」：调度器只出 util/placement hint，频率裁决单点归 PM 服务
//! berry-power——调度路径零频率写点，红线成文 §10）。
//!
//! 信号形状 = 「窗口内运行时间 / 窗口时长」的 EWMA（0..=1024，与
//! [`crate::runqueue::Topo::capacity`] / [`crate::em`] 的 capacity 同尺度、
//! 1024 = 满格）。PM 消费面 schedutil 同构：`f ≈ util × fmax / capacity`
//! （[`crate::em::em_max_capacity`] 即 capacity 侧基准）——频率选择权
//! **全归 PM**，本模块只记账 + 读出，零频率决策。
//!
//! 记账面（写者）：[`crate::class::Fair::tick`] 每 tick 把本核 CNTVCT 增量
//! 累进 [`util_accumulate`]（**非 idle 门**：`IDLE_TASK` 上的 tick 不计——
//! idle 时间是低 util 信号本身，不是运行时间）；窗口翻转检查同点
//! [`util_tick_window`]（idle tick 也翻窗——空窗折叠低 util 样本，EWMA 随
//! 空闲衰减）。tickless 深睡期无 tick = 无折叠，醒后首窗 elapsed 摊大、
//! busy 占比被 idle 稀释 → 自然落底（idle 路径无需专门翻窗）。
//!
//! 并发纪律：per-CPU 槽（Wave 2BF 起全域槽宽升 16——同 [`crate::runqueue::Topo::capacity`]
//! / `berry-balface::PERCPU_SLOTS` 定长数组口径；现役双核直索引零漂移），本核 IRQ 上下文单写者 + 跨核读者（PM/遥测）——纯原子
//! 静态（无 `static mut`，不入 `tools/writable_globals.txt` 册）；Relaxed
//! 全序（统计信号无序角色，同 `sched.rs::LB_TICKS` 先例——`IRQ_TICKS` 已于 2026-11-17 机会三退役）。
//!
//! W3-Q14：EWMA 常量与窗口折叠/翻窗判序/overutil 阈值判定律单源已迁
//! `berry-emface`（host 可测钉板）；本模块保留 per-CPU 原子槽机械，
//! 判定面消费 emface 纯函数（零第二实现）。

use berry_hal_aarch64 as hal;
use berry_emface::{ewma_fold_multi, overutil_judgment, window_state, WinState};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

// ---- EWMA 常量（单源 = berry-emface；此处 re-export 供 kernel/ktest
// 既有消费面零改动）----

pub use berry_emface::{EWMA_ALPHA_SHIFT, UTIL_NR_CPU, UTIL_WINDOW_HZ, UTIL_WINDOW_VCT_REF};

/// 每 CPU 独立 64B 缓存行对齐的 util 槽——消除跨核 `ewma`/`accum`/
/// `window_start` 伪共享（Wave 0 NEW-P0-3）。
#[repr(C, align(64))]
struct CpuUtilSlot {
    /// 当前 EWMA 值（0..=1024，PM 读面）。
    ewma: AtomicU32,
    /// 本窗口已累计运行 cycles（Fair::tick 的 CNTVCT 增量累加）。
    accum: AtomicU64,
    /// 窗口起点（VCT cycles；0 = 未开窗——首调翻窗即置位）。
    window_start: AtomicU64,
}

impl CpuUtilSlot {
    const fn new() -> Self {
        Self {
            ewma: AtomicU32::new(0),
            accum: AtomicU64::new(0),
            window_start: AtomicU64::new(0),
        }
    }
}

const _: () = assert!(core::mem::align_of::<CpuUtilSlot>() == 64);
const _: () = assert!(core::mem::size_of::<CpuUtilSlot>() == 64);

static CPU_UTIL: [CpuUtilSlot; UTIL_NR_CPU] = [const { CpuUtilSlot::new() }; UTIL_NR_CPU];

/// Lock Model #62 Wave 2G：缓存 `(cntfrq, cntfrq / UTIL_WINDOW_HZ)`，消除每次调度 tick 的 64 位整数除法 `UDIV`。
static UTIL_WIN_FREQ_CACHED: AtomicU64 = AtomicU64::new(0);
static UTIL_WIN_VCT_CACHED: AtomicU64 = AtomicU64::new(0);

/// 窗长（VCT cycles）= `CNTFRQ / UTIL_WINDOW_HZ`（稳态每次 tick 命中缓存零除法；ktest 改频自动失效重算）。
#[inline]
pub fn util_window_vct() -> u64 {
    let f = hal::timer::cntfrq();
    if f != 0 && UTIL_WIN_FREQ_CACHED.load(Ordering::Acquire) == f {
        return UTIL_WIN_VCT_CACHED.load(Ordering::Relaxed);
    }
    let w = f / UTIL_WINDOW_HZ;
    if f != 0 {
        UTIL_WIN_VCT_CACHED.store(w, Ordering::Relaxed);
        UTIL_WIN_FREQ_CACHED.store(f, Ordering::Release);
    }
    w
}

/// tick 面调用：累计本核运行时间（每 tick 的 CNTVCT delta cycles）。
/// 越界 cpu 静默拒（IRQ 热路径不 panic）；fetch_add 跨核读者不撕裂。
pub fn util_accumulate(cpu: usize, delta_cycles: u64) {
    if cpu >= UTIL_NR_CPU {
        return;
    }
    CPU_UTIL[cpu].accum.fetch_add(delta_cycles, Ordering::Relaxed);
}

/// 窗口到期检查（tick 内调用；设计上 idle 路径亦可调）：到期则按多窗口
/// 几何衰减折叠 EWMA 并翻窗，未到期零动作。
///
/// 判序/折叠数学单源 `berry_emface`（[`window_state`] 三态 +
/// [`ewma_fold_multi`]）：跨越多窗（tickless 深睡唤醒）时一步施加
/// `(7/8)^steps` 精确衰减；首调（start==0）开新窗并**丢弃既往 accum**；
/// `now < start`（计数器回绕防御，正常不可达）同路重开。
pub fn util_tick_window(cpu: usize, now: u64) {
    if cpu >= UTIL_NR_CPU {
        return;
    }
    let slot = &CPU_UTIL[cpu];
    let start = slot.window_start.load(Ordering::Relaxed);
    let window = util_window_vct();
    // 判序（start/now/窗长三输入即够——accum 只进 Fold 载荷，sched 侧
    // 真值以 swap(0) 原子取走为准，此处传 0 免热路径多一次原子读）。
    match window_state(start, now, window, 0) {
        WinState::NewWindow => {
            slot.accum.store(0, Ordering::Relaxed);
            slot.window_start.store(now, Ordering::Relaxed);
        }
        WinState::NotDue => {}
        WinState::Fold { elapsed, .. } => {
            // swap(0) 原子取走本窗账并清零（与旧实现逐字同款——判序值
            // 只定资格，真账以 swap 为准）；多窗折叠数学单源 emface。
            let accum = slot.accum.swap(0, Ordering::Relaxed);
            let ewma = slot.ewma.load(Ordering::Relaxed);
            let next = ewma_fold_multi(accum, elapsed, window, ewma);
            slot.ewma.store(next, Ordering::Relaxed);
            slot.window_start.store(now, Ordering::Relaxed);
        }
    }
}

/// PM 消费面：读当前 EWMA（0..=1024——与 `Topo::capacity` / EM capacity
/// 同尺度可直接除；未启/越界 → 0）。`f ≈ util × fmax / capacity` 的
/// util 侧唯一读出口（PM 环 v1.3 形态留 §11，本面先行）。
pub fn cpu_util(cpu: usize) -> u32 {
    if cpu >= UTIL_NR_CPU {
        return 0;
    }
    CPU_UTIL[cpu].ewma.load(Ordering::Relaxed)
}

// ---- overutilized 判定（v1.3 §7 预研建议⑤「overutilized 回退」）----
//
// Linux EAS 同名机制的 BerryOS 最小面：任一核 util 超域最高容量 80% →
// 整个调度域 EAS 失效退化纯负载均衡。EAS 永远是机会主义——饱和系统里
// 能量/放置比较失真（所有候选都「贵」），省电让位吞吐。
//
// 这里两个函数是**占空比直判**形。生产的门（`policy::placement_hint`）
// 自 Wave 2AJ 的补刀起改按不变利用率判——`policy::any_overutilized_invariant`
// （降频小核的占空比不再是满频不变量）；本面没有生产读者，只剩 ktest 的
// OU 族在对拍占空比口径。

/// overutilized 判定阈值（0..=1024 尺度——80%）。单源 = berry-emface。
pub use berry_emface::OVERUTIL_THRESHOLD;

/// 指定核是否 overutilized——占空比直判形（生产的门在
/// `policy::any_overutilized_invariant`，见上）。判据 =
/// `cpu_util > 本 CPU 所在域最高容量 × 80%`（严格大于
/// ——恰在阈值上不算，滞回带留 §7 裁决后续接）——比较律单源
/// `berry_emface::overutil_judgment`（EM 未注册钳 1 保守回退在彼处
/// 收口）。容量基准按**实际 CPU 所在域**取（[`crate::em::
/// em_max_capacity_of_cpu`]——CP-09 EAS M2 修域 0 硬编码：多域大小核
/// 拓扑下各域容量各异，小核 CPU 按域 0（大核）容量判会漏判 over；
/// 单域 QEMU 零漂移——CPU0/1 同在域 0）。
///
/// 越界 cpu → util 0 → 恒 false（同 [`cpu_util`] 口径）。
pub fn overutilized(cpu: usize) -> bool {
    overutil_judgment(cpu_util(cpu), crate::em::em_max_capacity_of_cpu(cpu))
}

/// 全域 overutilized（任一核超 → true）——占空比直判形。`policy::
/// placement_hint` 的门原先调它，自 Wave 2AJ 的补刀起改调
/// `policy::any_overutilized_invariant`；本函数从此没有生产读者。
pub fn any_overutilized() -> bool {
    (0..UTIL_NR_CPU).any(|i| overutilized(i))
}

/// 清零重开窗（ktest/boot 期清场专用——生产路径无重置消费面；单写者
/// 语境调用）。
pub fn util_reset(cpu: usize) {
    if cpu >= UTIL_NR_CPU {
        return;
    }
    let slot = &CPU_UTIL[cpu];
    slot.ewma.store(0, Ordering::Relaxed);
    slot.accum.store(0, Ordering::Relaxed);
    slot.window_start.store(0, Ordering::Relaxed);
}

/// park 入口按多窗口几何衰减折窗（SMP-01 + NEW-P0-3：parked 核 util 冻结
/// 喂跨核读者）。
///
/// 缺口（双核形态实测推演，代码面定谳）：深 park（mask CNTV）后本核
/// **无 tick** = [`util_tick_window`] 的折叠永不发生——EWMA 冻结在最后
/// 一次 tick 时的值。跨核读者面两处受害：
/// - [`crate::util::any_overutilized`]（EAS 全域回退门）：核忙至
///   util>819 后其任务全部退出/阻塞 → 深 park → 冻结值使全域恒判
///   overutil → `policy::placement_hint` 恒 0、`eas_place` 恒 None
///   ——EAS 选核整域死亡，直到该核再跑任务（结构性可能永不）；
/// - `crate::sched::eas_place` 的 utils 快照：冻结虚高/虚低都让对核
///   spawn 的能量选核失真。
///
/// 修法 = 本核 park 入口（[`crate::sched::park_recheck`] 门后 + CPU0
/// `idle_loop` SMP 分支皆空臂）无条件折窗：accum 取走真值（park 前
/// 片段若有运行账如实入 raw），elapsed = 距上次翻窗实差——数学面与
/// [`util_tick_window`] 的 Fold 分支同源（[`ewma_fold_multi`] 单源），
/// 跨多窗长眠时一步按 `(7/8)^steps` 衰减，单步空闲无量化死区，单调向 0 收敛；
/// 从未开窗（util 恒 0）零动作。
/// 调用契约：本核 IRQ 屏蔽窗内（park 环天然满足）；只触本核槽。
pub fn util_idle_fold(cpu: usize) {
    if cpu >= UTIL_NR_CPU {
        return;
    }
    let now = hal::timer::cntvct();
    let slot = &CPU_UTIL[cpu];
    let start = slot.window_start.load(Ordering::Relaxed);
    if start == 0 || now <= start {
        return; // 未开窗（util 恒 0 无冻结面）/ 计数回绕防御（window_state 同款）
    }
    let accum = slot.accum.swap(0, Ordering::Relaxed);
    let ewma = slot.ewma.load(Ordering::Relaxed);
    let next = ewma_fold_multi(accum, now - start, util_window_vct(), ewma);
    slot.ewma.store(next, Ordering::Relaxed);
    slot.window_start.store(now, Ordering::Relaxed);
}
