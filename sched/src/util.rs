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
//! 空闲衰减）。无 tick 的 WFI 期间，跨核读面从冻结的入睡快照投影；
//! 唤醒后本核按同一公式结算，读取者不改写账本，也不增加唤醒源。
//!
//! 并发纪律：每核一个缓存行，本核关 IRQ 单写、PM/遥测与选核跨核读。
//! 普通统计用 Relaxed，WFI 快照与退出结算经 Release/Acquire 发布。
//!
//! W3-Q14：EWMA 常量与窗口折叠/翻窗判序/overutil 阈值判定律单源已迁
//! `berry-emface`（host 可测钉板）；本模块保留 per-CPU 原子槽机械，
//! 判定面消费 emface 纯函数（零第二实现）。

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
    // 与忙态账本分离。idle_start 非零仅在 owner 屏蔽 IRQ 等待期间有效。
    idle_start: AtomicU64,
    idle_base: AtomicU32,
}

impl CpuUtilSlot {
    const fn new() -> Self {
        Self {
            ewma: AtomicU32::new(0),
            accum: AtomicU64::new(0),
            window_start: AtomicU64::new(0),
            idle_start: AtomicU64::new(0),
            idle_base: AtomicU32::new(0),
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

/// 活跃核不读时钟。停表者从最后一次已结算的窗口起点投影，重复查询不会复利衰减。
#[inline]
pub fn cpu_util(cpu: usize) -> u32 {
    CPU_UTIL.get(cpu).map_or(0, |slot| slot.read_at(hal::timer::cntvct))
}

impl CpuUtilSlot {
    fn begin_wait(&self) {
        let base = self.ewma.load(Ordering::Relaxed);
        let start = self.window_start.load(Ordering::Relaxed);
        // 入睡前的 prepare_wait 已将实际运行账结清；否则不把未结账时间当空闲。
        if base == 0 || start == 0 || self.accum.load(Ordering::Relaxed) != 0 { return; }
        self.idle_base.store(base, Ordering::Release);
        self.idle_start.store(start, Ordering::Release);
    }

    #[inline]
    fn read_at(&self, clock: impl FnOnce() -> u64) -> u32 {
        let start = self.idle_start.load(Ordering::Acquire);
        if start == 0 { return self.ewma.load(Ordering::Relaxed); }
        let base = self.idle_base.load(Ordering::Acquire);
        let elapsed = clock().saturating_sub(start);
        let window = util_window_vct();
        let estimate = if window == 0 || elapsed < window { base }
            else { ewma_fold_multi(0, elapsed, window, base) };
        // 采样间隙可能已经醒来甚至再次入睡。不给远核写入，不循环等待。
        if self.idle_start.load(Ordering::Acquire) == start { estimate }
        else { self.ewma.load(Ordering::Relaxed) }
    }
}

/// 有运行账才提前结清短片段；纯空闲重查保留窗口，避免每次 IRQ 都扣一窗。
#[inline]
pub(crate) fn prepare_wait(cpu: usize) {
    prepare_wait_at(cpu, hal::timer::cntvct());
}

fn prepare_wait_at(cpu: usize, now: u64) {
    let Some(slot) = CPU_UTIL.get(cpu) else { return };
    if slot.accum.load(Ordering::Relaxed) == 0 {
        util_tick_window(cpu, now);
    } else {
        fold_at(slot, now);
    }
}

/// 单次 masked-WFI。只在真实等待期间开放跨核投影，唤醒先结账、后开放 IRQ。
/// # Safety
/// 已初始化本核槽，IRQ 屏蔽，当前为 idle 或副核 park，且本核是唯一写者。
/// K3 刀 3-2：`depth` = TEO 选的 cstate 级。0 = wfi；≥1 且 PSCI `CPU_SUSPEND` 可用时
/// 走 `psci::cpu_suspend_hvc(power_state, entry_pa)`（真机深睡）。**刀 3-2b 分岔**：standby 态
///（depth 1 retention，state_type 0）按 PSCI 返调用者——不需要 entry stub，真调；power down 态
///（depth ≥ 2）要从 `entry_pa`（PA、MMU 关）续——刀 3-3 的 entry stub 未装（`entry_pa == 0`）
/// 时退化 wfi。TCG 下 `cpu_suspend_ok()` 实测 true：standby 调用的 QEMU 语义由 ktest
/// `test_idle_wait_psci_gate` 钉（返 0 = 当 WFI 处理、续到调用者）。
#[inline]
pub unsafe fn idle_wait(depth: usize) -> u64 {
    let cpu = hal::smp::cpu_id();
    let slot = &CPU_UTIL[cpu];
    slot.begin_wait();
    let suspended = if depth > 0 && hal::psci::cpu_suspend_ok() {
        // power_state 来源：本核簇表里该档的 `psci_param`（DT 的 arm,psci-suspend-param 原值——固件认它），
        // 表没给（0/越界）才按深度合成（缺省 ARM 阶梯的合成值与此同值——零漂移）。
        let table = berry_tickface::active_cstates_for(cpu);
        let dt_ps = table.get(depth).filter(|s| s.psci_param != 0).map(|s| u64::from(s.psci_param));
        match dt_ps.or_else(|| hal::psci::cstate_power_state(depth)) {
            // K3 刀 3-2b：standby 态（state_type 0）按 PSCI 保上下文、唤醒后**返调用者**——不需要
            // 入口 stub，现在就真调（depth 1 retention）。rc != 0（固件拒/不支持）在这里续、下面照旧 wfi。
            Some(ps) if hal::psci::power_state_is_standby(ps) => hal::psci::cpu_suspend_hvc(ps, 0) == 0,
            // power down 态要从 entry（PA、MMU 关）续——走刀 3-3 的完整序列（GICR 存/握手/簇清点 →
            // 带上下文的 CPU_SUSPEND → 握回/恢复）；entry 未装（pa == 0，门关）时退化 wfi。
            Some(ps) => {
                let pa = hal::psci::suspend_entry_pa();
                pa != 0 && hal::psci::cpu_suspend_pd(ps, pa) == 0
            }
            None => false,
        }
    } else {
        false
    };
    // PSCI CPU_SUSPEND 成功返回就代表本次等待已经完成（standby 保上下文，
    // power-down 从 entry 恢复）；只有能力缺席或固件拒绝时才退回 WFI。
    // 旧代码无条件再 WFI，会把已经完成的唤醒变成第二次睡眠。
    if !suspended {
        // 回落按深度：x86 真机门开 → MONITOR/MWAIT hint 态（C2/C3）；否则（aarch64 全部 / x86
        // VM）→ wfi 钩子。深度 0/1 在两架构都等于无深度的 wfi。
        hal::wfi_depth(depth);
    }
    let now = hal::timer::cntvct();
    if slot.idle_start.load(Ordering::Relaxed) != 0 {
        util_tick_window(cpu, now);
        slot.idle_start.store(0, Ordering::Release);
    }
    now
}

/// 启动单写窗内以确定时间戳模拟远端读与唤醒交错，测试后恢复空槽。
pub fn idle_projection_kt() {
    assert!(!hal::smp::par_enabled());
    let cpu = UTIL_NR_CPU - 1;
    let slot = &CPU_UTIL[cpu];
    let w = util_window_vct();
    let start = 1 + 32 * w;
    util_reset(cpu);
    util_tick_window(cpu, 1);
    for n in 1..=32 { util_accumulate(cpu, w); util_tick_window(cpu, 1 + n * w); }
    let base = cpu_util(cpu);
    assert!(base > 900);
    assert_eq!(slot.read_at(|| panic!("busy clock read")), base);
    slot.begin_wait();
    assert_eq!(slot.read_at(|| start - 1), base);
    assert_eq!(slot.read_at(|| start + w - 1), base);
    for n in [1, 8, 8, 64] {
        assert_eq!(slot.read_at(|| start + n*w), ewma_fold_multi(0, n*w, w, base));
        assert_eq!(slot.ewma.load(Ordering::Relaxed), base);
    }
    let wake = start + 8*w;
    let expected = slot.read_at(|| wake);
    assert!(expected < 400);
    let raced = slot.read_at(|| {
        util_tick_window(cpu, wake);
        slot.idle_start.store(0, Ordering::Release);
        start + 64*w
    });
    assert_eq!((raced, cpu_util(cpu)), (expected, expected));
    // 密集的空闲重查不代表 63 个采样窗口，更不能在 WFI 返回后重复衰减。
    for part in 1..64 {
        prepare_wait_at(cpu, wake + w * part / 64);
        assert_eq!(cpu_util(cpu), expected);
    }
    prepare_wait_at(cpu, wake + w);
    let after = ewma_fold_multi(0, w, w, expected);
    assert_eq!(cpu_util(cpu), after);
    let wake = wake + w;
    let expected = after;
    util_accumulate(cpu, w);
    util_tick_window(cpu, wake + w);
    assert!(cpu_util(cpu) > expected);
    util_reset(cpu);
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
    slot.idle_start.store(0, Ordering::Release);
    slot.ewma.store(0, Ordering::Relaxed);
    slot.accum.store(0, Ordering::Relaxed);
    slot.window_start.store(0, Ordering::Relaxed);
}

/// 显式强制结清一个片段（包括不足一窗的纯空闲片段）。仅供单写者与启动自测；
/// 实际等待环用 prepare_wait，避免空闲中断频率成为 EWMA 的时基。
pub fn util_idle_fold(cpu: usize) {
    if let Some(slot) = CPU_UTIL.get(cpu) { fold_at(slot, hal::timer::cntvct()); }
}

fn fold_at(slot: &CpuUtilSlot, now: u64) {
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
