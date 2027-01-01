//! 内核快路径 DVFS / 频率帽聚合器 / Uncore DSU 调频 / 物理能耗记账（Scheduler v2.1）。
//!
//! 设计纪律：
//! - **严格 `#![no_std]`、纯整数、零浮点、零堆分配**：全函数可在 IRQ/调度热路径安全调用；
//! - **零 `static mut` / 零 `UnsafeCell`**：所有全局状态均为 64 B 缓存行对齐的纯原子静态
//!   （`tools/writable_globals.py --check` 零新增条目），彻底消除跨核伪共享；
//! - **单源频率帽仲裁（[`FREQ_CAP_AGG`]）**：4 个异构层级（Little/Mid/Big/Prime）× 5 路
//!   来源（热控/功耗/用户态/调度器/PM governor 服务），以原子最后写者保持（last-writer hold）抗用户态守护
//!   进程崩溃，仲裁取非零最小值；热控帽写入时立即同步 [`hal::smp::set_thermal_pressure`]；
//! - **Wave 2AH：目标/应用频率按 EM 域落账（[`DOMAIN_STATE`]）**——同一层级的多个独立簇
//!   （如两个 Big 域分别 1GHz/2GHz）互不覆盖；DSU 汇总读各在线域自身状态，tier 查询面
//!   聚合同档在线域最大值；
//! - **QEMU 缺省零漂移**：未注册 EM 域或 QEMU virt 对称无帽缺省态下（`applied_freq == fmax`
//!   且无频率帽生效），`hal::smp::cpu_freq_scale` 恒保 `1024`，既有 QEMU ktest 100% 零漂移；
//! - **在线核集合单源**：域裁剪、兄弟核需求聚合、DSU 域扫描与频率/热压更新全部以
//!   [`crate::sched::online_cpu_mask`] 为准，不把 HAL 的槽数上限当在线掩码。

use berry_tierface::{RuntimePressure, POWER_MODE_AOD, THERMAL_CRITICAL, THERMAL_SEVERE};
use core::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

// ---- 层级与频率帽来源常量 ----

/// 性能层级：Little（0）。
pub const TIER_LITTLE: usize = 0;
/// 性能层级：Mid（1）。
pub const TIER_MID: usize = 1;
/// 性能层级：Big（2）。
pub const TIER_BIG: usize = 2;
/// 性能层级：Prime（3）。
pub const TIER_PRIME: usize = 3;
/// 最大性能层级数（与 `berry_emface::EM_TIERS_MAX` 同口径）。
pub const DVFS_TIERS_MAX: usize = 4;

/// 频率帽来源：热控（`berry-thermal` / 内核热保护；写入联动 `set_thermal_pressure`）。
pub const CAP_SRC_THERMAL: usize = 0;
/// 频率帽来源：功耗预算（`berry-power` / 电量与功率墙）。
pub const CAP_SRC_POWER: usize = 1;
/// 频率帽来源：用户/系统设置（省电模式/性能开关）。
pub const CAP_SRC_USER: usize = 2;
/// 频率帽来源：调度器内部约束（过载/隔离/策略限频）。
pub const CAP_SRC_SCHED: usize = 3;
/// 频率帽来源：PM governor 服务（`berry-power` 常驻服务聚合后的最终帽——
/// 与 `CAP_SRC_POWER` 分席：runtime pressure 内核自适应与用户态服务终裁
/// 互不覆盖，聚合面取非零最小值）。
pub const CAP_SRC_PM: usize = 4;
/// 频率帽来源总数。
pub const CAP_SOURCES_MAX: usize = 5;

/// OSPM 2026 Uncore DSU/L3 访存停顿率提频阈值（Q10 定点：`384 / 1024 = 37.5%`）。
/// `<= 384` 为计算密集型（DSU 跟随最大簇频 50% 省电）；`> 384` 线性抬升至 100%。
pub const DSU_MEM_STALL_THRESH_Q10: u32 = 384;

// ---- 64B 缓存行对齐纯原子全局状态（零 static mut）----

/// 单层级 5 来源频率帽槽（64B 对齐消除跨层级伪共享；`0` = 无限制）。
#[repr(C, align(64))]
struct TierCapSlot {
    sources: [AtomicU32; CAP_SOURCES_MAX],
    // 单字读出低 32 位绝对帽和高 32 位压力因子。一次 tick 无需扫描五路票，
    // 也不会拼到不同提交的值。保留投票原值以便单来源撤回。
    combined: AtomicU64,
}

impl TierCapSlot {
    const fn new() -> Self {
        Self {
            sources: [const { AtomicU32::new(0) }; CAP_SOURCES_MAX],
            combined: AtomicU64::new((1024u64 << 32) | u32::MAX as u64),
        }
    }
}

const _: () = assert!(core::mem::align_of::<TierCapSlot>() == 64);
const _: () = assert!(core::mem::size_of::<TierCapSlot>() == 64);

/// 内核唯一频率帽聚合器（4 层级 × 5 来源，纯原子，守护进程崩溃后保持最后一次有效帽值）。
static FREQ_CAP_AGG: [TierCapSlot; DVFS_TIERS_MAX] = [const { TierCapSlot::new() }; DVFS_TIERS_MAX];

/// 单 EM 域 DVFS 原子状态（64B 缓存行对齐）。
///
/// Wave 2AH：目标频率与应用频率按 **EM 域** 索引——同一性能层级的
/// 两个独立簇（如两个 Big 域分别工作在 1GHz 与 2GHz）不再互相覆盖；
/// per-tier 只保留频率帽与能耗分账。
#[repr(C, align(64))]
struct DomainDvfsState {
    target_freq_khz: AtomicU32,
    applied_freq_khz: AtomicU32,
}

impl DomainDvfsState {
    const fn new() -> Self {
        Self {
            target_freq_khz: AtomicU32::new(0),
            applied_freq_khz: AtomicU32::new(0),
        }
    }
}

const _: () = assert!(core::mem::align_of::<DomainDvfsState>() == 64);
const _: () = assert!(core::mem::size_of::<DomainDvfsState>() == 64);

/// 每 EM 域快路径 DVFS 状态表（目标/应用频率）。
static DOMAIN_STATE: [DomainDvfsState; crate::em::EM_DOMAINS_MAX] =
    [const { DomainDvfsState::new() }; crate::em::EM_DOMAINS_MAX];

/// Lock Model #62 Wave 2M：32 核 × 64B 缓存行隔离的每核物理能耗分片账本（4 层级 × (整数 + 余数) = 64B，
/// 独占 64B 行），彻底消除每拍 tick 与每次 `yield_now`/`block_current` 对全局 `TOTAL_ENERGY_UJ`
/// 与 `DOMAIN_STATE[domain]` 的跨核原子 RMW 缓存行乒乓。
#[repr(C, align(64))]
struct CpuEnergyShard {
    tier_uj: [AtomicU64; DVFS_TIERS_MAX],
    remainder: [AtomicU64; DVFS_TIERS_MAX],
}

impl CpuEnergyShard {
    const fn new() -> Self {
        Self {
            tier_uj: [const { AtomicU64::new(0) }; DVFS_TIERS_MAX],
            remainder: [const { AtomicU64::new(0) }; DVFS_TIERS_MAX],
        }
    }
}

const _: () = assert!(core::mem::align_of::<CpuEnergyShard>() == 64);
const _: () = assert!(core::mem::size_of::<CpuEnergyShard>() == 64);

static CPU_ENERGY_SHARDS: [CpuEnergyShard; hal::smp::MAX_CPUS_V2] =
    [const { CpuEnergyShard::new() }; hal::smp::MAX_CPUS_V2];

/// 64B 缓存行对齐的单核需求槽（纯原子，零 `static mut`，消除跨核伪共享）。
#[repr(C, align(64))]
struct AlignedU32(AtomicU32);

const _: () = assert!(core::mem::align_of::<AlignedU32>() == 64);
const _: () = assert!(core::mem::size_of::<AlignedU32>() == 64);

/// 最内层发布门。所有慢速控制写者串行；Tick 只在频点需要更新时试取一次，
/// 不等待持票人。持门时不回调调度、不取 RQ/全局锁；跨档互不阻塞。
// ── K3 刀 1：FreqDriver——把 DVFS 的目标频率交给真实调频驱动 ──────────────────────
// `dvfs_evaluate_cpu` 算出 `target_khz` 后只调 `hal::smp::set_freq_scale`（AMPERE 比例寄存器
// ——调度器的"视在频率"），**没人把 target_khz 交给实际调频机构**：QEMU 下不需要（频率恒定），
// 真机要经 SCMI/固件（刀 2）。刀 1 只做接缝：fn 指针表 + 注册表 + 一个调用点。
//
// 为什么是 fn 表不是 `&'static dyn FreqDriver`：模块头约束**零 `static mut` / 零 `UnsafeCell`**，
// 全局只能原子——`AtomicPtr<T>` 要 `T: Sized`，`dyn` 胖指针塞不进；stable 1.97 没暴露
// `metadata()`，拆不了。fn 表是 no_std 内核的标准答案（Linux `struct freq_table`、
// `cpufreq_driver` 同形）。驱动实现是 ZST（`NullDriver`、刀 2 的 `ScmiDriver`），状态走它
// 自己的原子 static——trait 的 `&self` 在这里没有意义。
pub trait FreqDriver: Sync {
    /// 域 `domain`（EM 域号）目标频率 `khz`。驱动**可以**拒（返 false）——DVFS 不重试，
    /// 下次评估再给；`applied_freq_khz` 只记驱动接受的值。在 `PROGRAM[tier]` 锁内、关中断下
    /// 调——实现不得再拿调度器锁、不得睡（SCMI 真机版刀 2 会用轮询邮箱）。
    fn set_target(domain: usize, khz: u32) -> bool;
    /// 驱动当前实际频率（用于 `applied` 对账；QEMU NullDriver 返 0 = 未知）。
    fn current_khz(domain: usize) -> u32;
    /// 切换延迟（ns）——进 `PlacementLimits::switch_latency_ns`（刀 2）；刀 1 返 0。
    fn switch_latency_ns() -> u64 {
        0
    }
}

/// fn 指针表——驱动的 `'static` 形态。由 [`FreqErased::new`] 从 `FreqDriver` 实现**编译期**生成，
/// 没有运行期分配。注册存它的地址。
#[derive(Clone, Copy)]
pub struct FreqErased {
    pub set_target: fn(usize, u32) -> bool,
    pub current_khz: fn(usize) -> u32,
    pub switch_latency_ns: fn() -> u64,
}

impl FreqErased {
    pub const fn new<D: FreqDriver>() -> Self {
        FreqErased {
            set_target: D::set_target,
            current_khz: D::current_khz,
            switch_latency_ns: D::switch_latency_ns,
        }
    }
}

/// 空驱动：接受一切、什么都不做——QEMU/模拟器下的缺省（频率恒定，`set_freq_scale` 够）。
pub struct NullDriver;
impl FreqDriver for NullDriver {
    fn set_target(_domain: usize, _khz: u32) -> bool {
        true
    }
    fn current_khz(_domain: usize) -> u32 {
        0
    }
}

/// 注册进来的 fn 表——调用方给 `&'static FreqErased`（通常 `const` static）。`null` = 无驱动。
static FREQ_DRIVER: AtomicPtr<FreqErased> = AtomicPtr::new(core::ptr::null_mut());

/// 注册频率驱动（启动期、单核上下文、恰好一次）。`None` = 注销（回 QEMU 行为——
/// `set_freq_scale` 仍调，只是没人接收 target_khz）。返 `false` = 已有驱动、拒绝覆盖。
///
/// ```
/// // 典型：
/// static NULL: berry_sched::dvfs::FreqErased = berry_sched::dvfs::FreqErased::new::<NullDriver>();
/// berry_sched::dvfs::register_freq_driver(Some(&NULL));
/// ```
pub fn register_freq_driver(driver: Option<&'static FreqErased>) -> bool {
    let new = driver.map_or(core::ptr::null_mut(), |d| d as *const FreqErased as *mut FreqErased);
    if new.is_null() {
        FREQ_DRIVER.store(new, Ordering::Release);
        return true;
    }
    FREQ_DRIVER
        .compare_exchange(core::ptr::null_mut(), new, Ordering::Release, Ordering::Relaxed)
        .is_ok()
}

/// 遥测：FreqDriver 是否已注册（`pm_sample_v3` 用）。
pub fn freq_driver_present() -> bool {
    !FREQ_DRIVER.load(Ordering::Acquire).is_null()
}

fn freq_driver() -> Option<&'static FreqErased> {
    let p = FREQ_DRIVER.load(Ordering::Acquire);
    // 安全性：只由 register_freq_driver 写入 &'static FreqErased 的地址；运行期不释放。
    (!p.is_null()).then(|| unsafe { &*p })
}

static PROGRAM: [crate::spin::SpinLock; DVFS_TIERS_MAX] =
    [const { crate::spin::SpinLock::new() }; DVFS_TIERS_MAX];

const NEEDS_EVAL: u32 = 1 << 15;
const WORK_MASK: u32 = NEEDS_EVAL - 1;

/// 低 11 位为算力需求，第 15 位是待重评标识，高 16 位为同一份样本的访存停顿率。
/// 两项一次发布；空闲、离线均按一个字清除。频率决策只比较低位。
fn demand_sample(work: u32, stall: u32) -> u32 {
    if work == 0 { return 0; }
    work.min(1024) | (stall.min(1024) << 16)
}

static CPU_DEMAND: [AlignedU32; hal::smp::MAX_CPUS_V2] =
    [const { AlignedU32(AtomicU32::new(0)) }; hal::smp::MAX_CPUS_V2];

/// 仅供受权 PM 快照聚合；读取单个原子字，不引入新锁或第二次微架构采样。
/// ktest 面：读 per-CPU stall（`cpu_stall_q10` 是 crate 私有）。
pub fn cpu_stall_q10_for_ktest(cpu: usize) -> u32 {
    cpu_stall_q10(cpu)
}

pub(crate) fn cpu_stall_q10(cpu: usize) -> u32 {
    CPU_DEMAND.get(cpu).map_or(0, |cell| cell.0.load(Ordering::Acquire) >> 16)
}

/// CPU 离线完成后丢弃旧需求；重新发布前仍须应用当前的控制帽。
pub(crate) fn clear_cpu_demand(cpu: usize) {
    if let Some(slot) = CPU_DEMAND.get(cpu) { slot.0.store(0, Ordering::Release); }
    clear_wake_boost(cpu);
}

/// 失效一个被重注册或注销的 EM 域的派生 DVFS 状态。
/// 频率帽来源与累计能耗账本保留；目标/应用频率和 DSU 需等待新域评估重新建立。
pub(crate) fn invalidate_em_domain(domain: usize, affected: u32) {
    if domain >= crate::em::EM_DOMAINS_MAX {
        return;
    }
    DOMAIN_STATE[domain].target_freq_khz.store(0, Ordering::Release);
    DOMAIN_STATE[domain].applied_freq_khz.store(0, Ordering::Release);
    // 保留独立的待重评标记，防止换表之后第一次 idle 误走零需求快退。
    for_each_cpu(affected, |cpu| CPU_DEMAND[cpu].0.store(NEEDS_EVAL, Ordering::Release));
}


/// 单层级 DVFS 观测快照（遥测 / ktest / 用户态读面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DvfsSnapshot {
    pub target_khz: u32,
    pub cap_khz: u32,
    pub dsu_khz: u32,
    pub total_energy_uj: u64,
}

// ---- 纯整数辅助计算（const fn，编译期自证）----

/// 由原始算力 `cap_orig`、热限频帽 `cap_khz` 与域最高频 `fmax_khz` 计算热压力（Q10，`0..=1024`）。
/// `cap_khz == 0`（解除限频）、`fmax_khz == 0` 或 `cap_khz >= fmax_khz` 返回 `0`。
#[inline]
pub const fn compute_thermal_pressure(cap_orig: u32, cap_khz: u32, fmax_khz: u32) -> u32 {
    if cap_khz == 0 || fmax_khz == 0 || cap_khz >= fmax_khz {
        return 0;
    }
    let cap = if cap_orig > 1024 { 1024 } else { cap_orig };
    let lost = ((cap as u64) * ((fmax_khz - cap_khz) as u64) / (fmax_khz as u64)) as u32;
    if lost > 1024 {
        1024
    } else {
        lost
    }
}

/// OSPM 2026 Uncore DSU/L3 目标频率（kHz）：
/// - `mem_stall_q10 <= 384`（计算密集型）：取 `max_cluster_khz / 2`（50%）；
/// - `mem_stall_q10 > 384`（访存密集型）：在 `(384, 1024]` 区间从 50% 线性抬升至 100%。
#[inline]
pub const fn dsu_target_khz_for_stall(max_cluster_khz: u32, mem_stall_q10: u32) -> u32 {
    let base = max_cluster_khz / 2;
    if mem_stall_q10 <= DSU_MEM_STALL_THRESH_Q10 {
        return base;
    }
    let stall = if mem_stall_q10 > 1024 { 1024 } else { mem_stall_q10 };
    let excess = (stall - DSU_MEM_STALL_THRESH_Q10) as u64;
    let span = (1024 - DSU_MEM_STALL_THRESH_Q10) as u64;
    let headroom = (max_cluster_khz - base) as u64;
    let boost = (headroom * excess / span) as u32;
    let sum = base.saturating_add(boost);
    if sum > max_cluster_khz {
        max_cluster_khz
    } else {
        sum
    }
}

/// 物理能耗微焦耳换算：`delta_cycles * power_mw * 1000 / cntfrq`（`u128` 中间积零溢出；
/// `cntfrq == 0 || power_mw == 0 || delta_cycles == 0` 返回 `0`；超界饱和钳至 `u64::MAX`）。
#[inline]
pub const fn compute_energy_uj(delta_cycles: u64, cntfrq: u64, power_mw: u32) -> u64 {
    if cntfrq == 0 || power_mw == 0 || delta_cycles == 0 {
        return 0;
    }
    let num = (delta_cycles as u128) * (power_mw as u128) * 1000u128;
    let uj = num / (cntfrq as u128);
    if uj > u64::MAX as u128 {
        u64::MAX
    } else {
        uj as u64
    }
}

// ---- EM 域 ↔ 性能层级映射 ----

/// 将域摘要返回的 `tier_hint` 收敛为有效 DVFS 层级下标 `0..DVFS_TIERS_MAX`。
/// `tier_hint` 由 [`crate::em::em_domain_summary_by_idx`] 给出：非零 [`crate::em::ClusterPowerExt`]
/// 取 `ext.tier`，零元数据回退至 [`crate::em::tier_from_max_cap`]（`<=400 -> Little`,
/// `<=700 -> Mid`, `<=920 -> Big`, 其余 `Prime`）。
#[inline]
const fn clamp_tier(tier_hint: u32) -> usize {
    let t = tier_hint as usize;
    if t >= DVFS_TIERS_MAX {
        DVFS_TIERS_MAX - 1
    } else {
        t
    }
}

#[inline]
fn for_each_cpu(mut mask: u32, mut f: impl FnMut(usize)) {
    while mask != 0 {
        let cpu = mask.trailing_zeros() as usize;
        if cpu < hal::smp::MAX_CPUS_V2 {
            f(cpu);
        }
        mask &= mask - 1;
    }
}

#[inline]
fn cluster_max_demand_for_mask(online_bits: u32, self_demand: u32) -> u32 {
    let mut max_d = self_demand;
    for_each_cpu(online_bits, |c| {
        max_d = max_d.max(CPU_DEMAND[c].0.load(Ordering::Acquire) & WORK_MASK);
    });
    max_d
}

// ---- 公共 API ----

/// 设置指定层级、指定来源的频率上限（kHz，`0` = 解除该来源限频）。
///
/// - 原子写盘保持最后写者（last-writer hold），用户态守护进程异常退出后限频帽依然生效；
/// - 当 `src == CAP_SRC_THERMAL` 时，立即遍历该层级内所有已注册 EM 域的在线 CPU，
///   按 `cap_orig * (fmax - cap_khz) / fmax` 同步刷新 [`hal::smp::set_thermal_pressure`]；
/// - 无论哪一路来源写入或解除频率帽，均立即重算生效帽值并刷新该层级**每个在线 EM 域**
///   的 `applied_freq_khz` 与 [`hal::smp::set_freq_scale`]（不等下一 tick；Wave 2AH：同层多簇
///   各自落账，互不覆盖）；
/// - 越界 `tier` 或 `src` 静默返回（IRQ/调度热路径零 panic）。
pub fn set_freq_cap(tier: usize, src: usize, cap_khz: u32) {
    if tier >= DVFS_TIERS_MAX || src >= CAP_SOURCES_MAX {
        return;
    }
    commit_cap(tier, src, cap_khz, None, None);
}

fn commit_cap(tier: usize, src: usize, khz: u32, pressure: Option<u32>, restore: Option<usize>) {
    let saved = hal::irq_save();
    hal::disable_irq();
    PROGRAM[tier].acquire();
    let votes = &FREQ_CAP_AGG[tier];
    let factor = pressure.unwrap_or_else(|| (votes.combined.load(Ordering::Relaxed) >> 32) as u32);
    // 五个绝对来源与按域生效的压力比例独立。压力刷新和重新上线不撤销功率墙。
    if pressure.is_none() {
        votes.sources[src].store(khz, Ordering::Relaxed);
    }
    let mut absolute = u32::MAX;
    for source in &votes.sources {
        let v = source.load(Ordering::Relaxed);
        if v != 0 { absolute = absolute.min(v); }
    }
    let combined = (u64::from(factor) << 32) | u64::from(absolute);
    votes.combined.store(combined, Ordering::Release);
    project_locked(tier, src == CAP_SRC_THERMAL, restore, None);
    PROGRAM[tier].release();
    hal::irq_restore(saved);
}

/// 必须在 RQ/REAPQ 解锁之后调用。只撤离线成员的影响，不重写任何来源的票。
pub(crate) fn refresh_after_offline(cpu: usize) {
    let Some((domain, _, _, _, hint)) = crate::em::em_domain_summary(cpu) else { return };
    let tier = clamp_tier(hint);
    let saved = hal::irq_save();
    hal::disable_irq();
    PROGRAM[tier].acquire();
    // 若此时 CPU 已重新上线，交由上线恢复路径按当前压力重算。
    if crate::sched::online_cpu_mask() & (1 << cpu) == 0 {
        project_locked(tier, false, None, Some(domain));
    }
    PROGRAM[tier].release();
    hal::irq_restore(saved);
}

/// 调用方持本层 PROGRAM 门。热插拔只刷新受影响域，控制票更新刷新全层。
fn project_locked(tier: usize, thermal_changed: bool, restore: Option<usize>, departed: Option<usize>) {
    let limits = FREQ_CAP_AGG[tier].combined.load(Ordering::Acquire);
    let (absolute, factor) = (limits as u32, (limits >> 32) as u32);
    let thermal = FREQ_CAP_AGG[tier].sources[CAP_SRC_THERMAL].load(Ordering::Relaxed);
    let online_mask = crate::sched::online_cpu_mask();
    let sym_online = crate::em::em_is_symmetric_mask(online_mask);

    for d in 0..crate::em::EM_DOMAINS_MAX {
        let (cpu_mask, fmax, _max_cap, tier_hint) = match crate::em::em_domain_summary_by_idx(d) {
            Some(s) => s,
            None => continue,
        };
        if clamp_tier(tier_hint) != tier || fmax == 0 {
            continue;
        }
        let retiring = departed == Some(d);
        if departed.is_some() && !retiring { continue; }
        let online_bits = cpu_mask & online_mask;
        if retiring && online_bits == 0 {
            // 全域离线，禁止日后带回旧目标；能耗账与控制票独立保留。
            DOMAIN_STATE[d].target_freq_khz.store(0, Ordering::Release);
            DOMAIN_STATE[d].applied_freq_khz.store(0, Ordering::Release);
        }
        if online_bits == 0 {
            continue;
        }

        let domain_cap = berry_emface::domain_ceiling_khz(fmax, absolute, factor);
        // 当前票而非已经裁过的旧目标决定恢复幅度。每个物理域只采样一次，
        // 不拿同档其它簇的需求或 fmax 代替；空闲域撤帽不产生新请求。
        let cluster_max = cluster_max_demand_for_mask(online_bits, 0);
        let previous = DOMAIN_STATE[d].target_freq_khz.load(Ordering::Relaxed);
        let target = if cluster_max == 0 && !retiring {
            previous.min(domain_cap)
        } else {
            crate::em::em_opp_for_domain(d, cluster_max).0.min(domain_cap).min(fmax)
        };
        if target != previous {
            DOMAIN_STATE[d].target_freq_khz.store(target, Ordering::Relaxed);
        }
        // 对称、无硬件计数器时保留模拟平台的应用频率口径，不能据此虚构算力票。
        let new_applied = if (sym_online && !hal::amu::is_present() && (!retiring || domain_cap >= fmax))
            || (cluster_max == 0 && !retiring) {
            fmax.min(domain_cap)
        } else {
            target
        };
        DOMAIN_STATE[d]
            .applied_freq_khz
            .store(new_applied, Ordering::Relaxed);

        let freq_scale = if new_applied >= fmax {
            1024
        } else {
            berry_peltface::freq_factor(new_applied, fmax).max(1)
        };
        for_each_cpu(online_bits, |cpu| {
            if thermal_changed || restore == Some(cpu) {
                let cap_orig = hal::smp::cpu_capacity(cpu as u32);
                let heat = compute_thermal_pressure(cap_orig, thermal, fmax);
                hal::set_thermal_and_freq(cpu as u32, heat, freq_scale);
            } else {
                hal::smp::set_freq_scale(cpu as u32, freq_scale);
            }
        });
    }
}

/// 扫描全部已注册 EM 域，取指定 DVFS 层级的最大 `fmax`（kHz）。
/// 无该层级域（或全零频率）时返回 `0`——调用方按「无帽」处理。
fn tier_fmax_khz(tier: usize) -> u32 {
    let online = crate::sched::online_cpu_mask();
    let mut fmax = 0u32;
    for d in 0..crate::em::EM_DOMAINS_MAX {
        if let Some((mask, f, _cap, hint)) = crate::em::em_domain_summary_by_idx(d) {
            if clamp_tier(hint) == tier && f > fmax && (mask & online) != 0 {
                fmax = f;
            }
        }
    }
    fmax
}

/// **运行期设备情况 → DVFS 频率帽缩放因子**（Q10 定点，1024 = 不限）。
///
/// 判序（取最严重档）：
/// 1. `thermal_level >= THERMAL_CRITICAL` 或 `power_reserve` → **256**（25%——热临界/纯表盘保底）；
/// 2. `thermal_level >= THERMAL_SEVERE` 或 `power_mode >= POWER_MODE_AOD` → **512**（50%——热严重/熄屏 AOD）；
/// 3. `wake_flood_active` 或 `mem_pressure >= 2` → **768**（75%——唤醒洪泛冷却/内存压力中重度）；
/// 4. 其余（nominal）→ **1024**（不限——「该爆发时爆发」的缺省态）。
///
/// 纯函数面（ktest 可直测）；消费点 = [`apply_runtime_pressure`]。
/// 当前投影电源身份下的因子（ktest 钉板面；`P0` 时与派生前逐位同值——只有电池态才多
/// 一个 256 档）。
pub fn runtime_pressure_factor(p: &RuntimePressure) -> u32 {
    runtime_pressure_factor_for(crate::tier::current_power_kind(), p)
}

/// 带电源身份的因子（派生储备——手机/平板电量进频帽）。
pub fn runtime_pressure_factor_for(power: berry_tierface::PowerTier, p: &RuntimePressure) -> u32 {
    if p.thermal_level >= THERMAL_CRITICAL || berry_tierface::derive_power_reserve(power, p) {
        256
    } else if p.thermal_level >= THERMAL_SEVERE || p.power_mode >= POWER_MODE_AOD {
        512
    } else if p.wake_flood_active || p.mem_pressure >= 2 {
        768
    } else {
        1024
    }
}

/// **运行期设备情况 → DVFS 频率帽落账**（Wave 2CK——「该省电时省电、该爆发
/// 时爆发」的内核侧自适应面）。
///
/// - 缩放因子来自 [`runtime_pressure_factor`]（纯函数，判序单源）；
/// - 只改 combined 高半的比例，不写五路绝对帽；1024 只解除压力比例。
/// - 每域应用自己的 fmax，层级遥测按当前在线域的最大 fmax 投影。
/// - 调用点 = `sched::tier::set_runtime_pressure` / `runtime_pressure_reset`
///   （整份换装 + 即时重投影——与 slack / EAS 门 / FairBand / 深睡同一窗）。
pub fn apply_runtime_pressure(p: &RuntimePressure) {
    let factor = runtime_pressure_factor(p);
    for tier in 0..DVFS_TIERS_MAX {
        commit_cap(tier, CAP_SRC_POWER, 0, Some(factor), None);
    }
}

pub(crate) fn restore_online_cpu(cpu: usize, p: &RuntimePressure) {
    let Some((_, _, _, _, hint)) = crate::em::em_domain_summary(cpu) else { return };
    commit_cap(clamp_tier(hint), CAP_SRC_POWER, 0, Some(runtime_pressure_factor(p)), Some(cpu));
}

/// 读取一次完整约束。不同 fmax 的物理域仍要以各自 fmax 计算压力帽。
#[inline]
fn domain_cap_khz(tier: usize, fmax: u32) -> u32 {
    let limits = FREQ_CAP_AGG[tier].combined.load(Ordering::Acquire);
    berry_emface::domain_ceiling_khz(fmax, limits as u32, (limits >> 32) as u32)
}

/// 只在批次规划时读一次各层的约束，不用当前空闲低频冒充升频上限。
/// 未注册 EM 的 CPU 保留平台容量。每个同档物理域用自己的 fmax 计算比例。
pub(crate) struct PlacementLimits {
    scales: [u16; hal::smp::MAX_CPUS_V2],
    pub(crate) khz: [u32; crate::em::EM_DOMAINS_MAX],
}

impl PlacementLimits {
    pub(crate) fn sample(mut candidates: u32) -> Self {
        let mut scales = [1024; hal::smp::MAX_CPUS_V2];
        let mut khz = [u32::MAX; crate::em::EM_DOMAINS_MAX];
        let limits: [u64; DVFS_TIERS_MAX] = core::array::from_fn(|i| {
            FREQ_CAP_AGG[i].combined.load(Ordering::Acquire)
        });
        if limits.iter().all(|&v| v == (1024u64 << 32) | u64::from(u32::MAX)) {
            return Self { scales, khz };
        }
        for d in 0..crate::em::EM_DOMAINS_MAX {
            if candidates == 0 { break; }
            let Some((mask, fmax, _, hint)) = crate::em::em_domain_summary_by_idx(d) else { continue };
            let bits = candidates & mask;
            if bits == 0 || fmax == 0 { continue; }
            candidates &= !bits;
            let v = limits[clamp_tier(hint)];
            let ceiling = berry_emface::domain_ceiling_khz(fmax, v as u32, (v >> 32) as u32);
            if ceiling < fmax {
                khz[d] = ceiling;
                let scale = berry_peltface::freq_factor(ceiling, fmax).max(1) as u16;
                for_each_cpu(bits, |c| scales[c] = scale);
            }
        }
        Self { scales, khz }
    }

    #[inline]
    pub(crate) fn bound(&self, cpu: usize, original: u32, available: u32) -> u32 {
        Self::bound_scale(u32::from(self.scales[cpu]), original, available)
    }

    /// 单核运行期只查本域，不在 Tick 构建全核列表。瞬时低频仍只用于运行记账。
    pub(crate) fn running(cpu: usize, original: u32, available: u32) -> u32 {
        let Some((_, _, fmax, _, hint)) = crate::em::em_domain_summary(cpu) else { return available };
        let ceiling = domain_cap_khz(clamp_tier(hint), fmax);
        if ceiling >= fmax { return available; }
        Self::bound_scale(berry_peltface::freq_factor(ceiling, fmax).max(1), original, available)
    }

    #[inline]
    fn bound_scale(scale: u32, original: u32, available: u32) -> u32 {
        if scale == 1024 { return available; }
        // 同一个热帽也可能已在 available 里体现；两种上限取小，不相乘。
        available.min(berry_peltface::run_scale_thermal_once(original, scale).max(1))
    }
}

/// 层级读数：绝对票与在线最高域的压力上限取小，无比例限制时保留绝对票原值。
fn tier_ceiling(limits: u64, fmax: u32) -> u32 {
    let absolute = limits as u32;
    let factor = (limits >> 32) as u32;
    if factor >= 1024 || fmax == 0 { absolute }
    else { berry_emface::domain_ceiling_khz(fmax, absolute, factor) }
}

pub fn effective_freq_cap_khz(tier: usize) -> u32 {
    let Some(slot) = FREQ_CAP_AGG.get(tier) else { return u32::MAX };
    let limits = slot.combined.load(Ordering::Acquire);
    if limits >> 32 >= 1024 { return limits as u32; }
    tier_ceiling(limits, tier_fmax_khz(tier))
}

/// 内核快路径 Schedutil + Uncore DSU/L3 联合评估（IRQ/调度热路径安全，纯原子零分配零整表栈拷贝）：
///
/// 1. 经单源 [`berry_peltface::clamp_demand`] 对 `invariant_util` 施加 `[uclamp_min, uclamp_max]`，
///    写入 `CPU_DEMAND[cpu]` 并跨同频时钟域（`cpu_mask`）全部兄弟 CPU 取最大聚合需求
///    `cluster_max_demand`（防止轻载兄弟核把繁忙簇拉低至 `fmin`）；
/// 2. 查 [`crate::em::em_opp_for_domain`] 取 1.25x 裕量目标 OPP，再受 [`effective_freq_cap_khz`] 封顶；
/// 3. 更新本 EM 域 `target_freq_khz` 与 `applied_freq_khz`（Wave 2AH：同层多簇互不覆盖）；
/// 4. 访存需求已随本核样本发布，DSU 由 `dvfs_snapshot` 按全部活跃域求值，
///    不在每次切换时全域扫描或争写共享结果；
/// 5. 刷新同频域全部兄弟 CPU 的 [`hal::smp::set_freq_scale`]：
///    QEMU virt 在线对称无帽缺省态下（`em_is_symmetric_online && cap >= fmax && !amu::is_present()`，
///    自动免疫 `ktest::EM`/`OVERUTIL` 遗留死域），`applied_freq_khz` 保持 `fmax`、`freq_scale`
///    恒保 `1024`，确保既有 QEMU ktest 100% 零漂移；异构或限频态则将同一 `freq_scale` 同步
///    写入 `cpu_mask` 内全部兄弟核。
pub fn dvfs_evaluate_cpu(
    cpu: usize,
    invariant_util: u32,
    uclamp_min: u32,
    uclamp_max: u32,
    mem_stall_q10: u32,
) {
    if cpu >= hal::smp::MAX_CPUS_V2 {
        return;
    }
    let (domain_idx, cpu_mask, fmax, _max_cap, tier_hint) =
        match crate::em::em_domain_summary(cpu) {
            Some(s) => s,
            None => return,
        };
    if fmax == 0 {
        return;
    }

    let tier = clamp_tier(tier_hint);
    let online_mask = crate::sched::online_cpu_mask();
    if (online_mask & (1u32 << cpu)) == 0 {
        return;
    }
    let clamped_demand =
        berry_peltface::clamp_demand(invariant_util, uclamp_min.max(wake_boost_floor(cpu)), uclamp_max);
    CPU_DEMAND[cpu].0.store(demand_sample(clamped_demand, mem_stall_q10), Ordering::Release);

    let online_bits = cpu_mask & online_mask;
    let cluster_max_demand = cluster_max_demand_for_mask(online_bits, clamped_demand);

    let (opp_freq_khz, _power_mw, _opp_cap) =
        crate::em::em_opp_for_domain(domain_idx, cluster_max_demand);
    let cap_khz = domain_cap_khz(tier, fmax);
    let target_khz = opp_freq_khz.min(cap_khz);

    // QEMU TCG 无真实硬件调频控制器：在线 CPU 对称拓扑（忽略 ktest::EM/OVERUTIL 死域）
    // 且无 AMUv1、未施加低于 fmax 的频率帽时，物理运行频率恒为 fmax（freq_scale == 1024），
    // 确保既有 QEMU ktest 100% 零漂移。
    let sym_online = crate::em::em_is_symmetric_mask(online_mask);
    let qemu_default_uncapped = sym_online && cap_khz >= fmax && !hal::amu::is_present();
    let applied_khz = if qemu_default_uncapped {
        fmax
    } else {
        target_khz
    };

    let domain_state = &DOMAIN_STATE[domain_idx];
    let freq_scale = berry_peltface::freq_factor(applied_khz, fmax).max(1);
    if domain_state.target_freq_khz.load(Ordering::Relaxed) != target_khz
        || domain_state.applied_freq_khz.load(Ordering::Relaxed) != applied_khz
        || hal::smp::cpu_freq_scale(cpu as u32) != freq_scale
    {
        let saved = hal::irq_save();
        hal::disable_irq();
        // 无锁预测后控制面可能刚施加了更紧的帽，旧评估不得覆盖新状态。
        // 非零需求在下次 tick 或 idle 都会重评。零需求若竞争失败则需显式
        // 保留待重评位，否则后续 idle 会永远走零票快退。不得覆盖更新的忙票。
        let defer_idle = || {
            if clamped_demand == 0 {
                let _ = CPU_DEMAND[cpu].0.compare_exchange(
                    0, NEEDS_EVAL, Ordering::Release, Ordering::Relaxed,
                );
            }
        };
        if !PROGRAM[tier].try_acquire() {
            defer_idle();
            hal::irq_restore(saved);
            return;
        }
        // 同一时钟域中另一颗核也可能在预测和取门之间切换负载。频率票和
        // 在线集都没变仍可能是过期预测；仅在真正准备编程时再读一次需求。
        if domain_cap_khz(tier, fmax) != cap_khz || crate::sched::online_cpu_mask() != online_mask
            || (online_bits.count_ones() > 1
                && cluster_max_demand_for_mask(online_bits, 0) != cluster_max_demand)
        {
            defer_idle();
            PROGRAM[tier].release();
            hal::irq_restore(saved);
            return;
        }
        domain_state.target_freq_khz.store(target_khz, Ordering::Relaxed);
        if domain_state.applied_freq_khz.load(Ordering::Relaxed) != applied_khz
            || hal::smp::cpu_freq_scale(cpu as u32) != freq_scale
        {
            domain_state.applied_freq_khz.store(applied_khz, Ordering::Relaxed);
            for_each_cpu(online_bits, |c| {
                if hal::smp::cpu_freq_scale(c as u32) != freq_scale {
                    hal::smp::set_freq_scale(c as u32, freq_scale);
                }
            });
        }
        // K3 刀 1：有驱动就把 target_khz 交给它。驱动拒 → applied 回落到驱动当前值
        //（可能是 0 = 未知——下次评估按新 demand 重给）。无驱动 = QEMU 行为，不动。
        if let Some(drv) = freq_driver() {
            if (drv.set_target)(domain_idx, target_khz) {
                domain_state.applied_freq_khz.store(target_khz, Ordering::Relaxed);
            } else {
                let cur = (drv.current_khz)(domain_idx);
                if cur != 0 {
                    domain_state.applied_freq_khz.store(cur, Ordering::Relaxed);
                }
            }
        }
        PROGRAM[tier].release();
        hal::irq_restore(saved);
    }
}

/// 仅在引导自测的双域、IRQ 屏蔽窗调用。占住编程门模拟同级另一域正更新，
/// 验证失败的空闲降档既不保留有效票，也不会被零需求快路径永久跳过。
// ── 唤醒 boost（"该爆发时爆发"）────────────────────────────────────────────
// 交互带任务唤醒落到某 CPU 时，把该 CPU 的 DVFS **需求地板**抬到 WAKE_BOOST_UTIL 持续
// WAKE_BOOST_NS：`dvfs_evaluate_cpu` 取 max(uclamp_min, 地板) → 域 OPP 在下一次
// 记账评估即上拉，窗口过期后随评估自然回落（无定时器、无额外唤醒——与副核空闲
// 退避的"少醒"纪律一致）。只抬需求不改 cap：热/功率上限（domain_cap_khz）仍生效。
// 重复 boost 取更晚截止；CPU 下线随 clear_cpu_demand 清零。
pub const WAKE_BOOST_UTIL: u32 = 800; // 0..1024 容量标度：约 78% fmax
pub const WAKE_BOOST_NS: u64 = 60_000_000; // 60 ms：一次触摸→帧提交的典型跨度
/// 窗口自适应的钳域：下限保证一次完整的"唤醒→首帧提交"链（即便在慢设备上也够跑完
/// 合成），上限防止慢显示把一次触摸的 boost 拖成持续抬频（功耗侧）。
pub const WAKE_BOOST_NS_MIN: u64 = 16_000_000;
pub const WAKE_BOOST_NS_MAX: u64 = 120_000_000;
const WAKE_BOOST_UNTIL_MAX: u64 = 1 << 62;

#[repr(C, align(64))]
struct AlignedU64(AtomicU64);
const _: () = assert!(core::mem::align_of::<AlignedU64>() == 64);
const _: () = assert!(core::mem::size_of::<AlignedU64>() == 64);

static WAKE_BOOST_UNTIL: [AlignedU64; hal::smp::MAX_CPUS_V2] =
    [const { AlignedU64(AtomicU64::new(0)) }; hal::smp::MAX_CPUS_V2];

/// 单调时钟（ns；两 HAL 同源 cntvct→ticks_to_ns）。
pub fn now_ns() -> u64 {
    hal::timer::ticks_to_ns(hal::timer::cntvct())
}

/// 平台按**显示帧周期**自适配 boost 窗口（切片 14 续：60 ms 固定常量在 120 Hz 面板上跨
/// 7 帧〔过头，多耗电〕，在慢面板/慢设备上又可能不够跑完首帧合成）。规则：窗口 =
/// `frame_ns × WAKE_BOOST_FRAMES` 夹到 [`WAKE_BOOST_NS_MIN`]..=[`WAKE_BOOST_NS_MAX`]；
/// `frame_ns == 0`（未知/无显示）回到 [`WAKE_BOOST_NS`] 默认。热路径只读一次 Relaxed
/// （与 `WAKE_BOOST_UNTIL` 同族），平台在显示初始化后写一次；写同值不重投影。
pub const WAKE_BOOST_FRAMES: u64 = 4;
static WAKE_BOOST_WINDOW_NS: AtomicU64 = AtomicU64::new(WAKE_BOOST_NS);

/// 返回当前生效的 boost 窗口（ns）。
pub fn wake_boost_window_ns() -> u64 {
    WAKE_BOOST_WINDOW_NS.load(Ordering::Relaxed)
}

/// 由显示/平台初始化按帧周期写入：`frame_ns == 0` → 默认 60 ms；否则
/// `frame_ns × 4` 夹到 [16 ms, 120 ms]（60 Hz → 66.7→夹 66.7 不变；90 Hz → 44 ms；
/// 120 Hz → 33 ms；30 Hz 慢面板 → 120 ms 帽）。返回生效值（供启动遥测打印）。
pub fn set_wake_boost_frame_ns(frame_ns: u64) -> u64 {
    let w = wake_boost_window_for(frame_ns);
    WAKE_BOOST_WINDOW_NS.store(w, Ordering::Relaxed);
    w
}

/// [`set_wake_boost_frame_ns`] 的纯计算半（不写旋钮）：`frame_ns × 4` 夹 [16,120] ms，0 → 默认。
/// 消费侧（如 fbinfo 一致性断言）用它对账而不触碰旋钮。
pub const fn wake_boost_window_for(frame_ns: u64) -> u64 {
    if frame_ns == 0 {
        WAKE_BOOST_NS
    } else {
        let w = frame_ns.saturating_mul(WAKE_BOOST_FRAMES);
        if w < WAKE_BOOST_NS_MIN { WAKE_BOOST_NS_MIN } else if w > WAKE_BOOST_NS_MAX { WAKE_BOOST_NS_MAX } else { w }
    }
}

/// 登记一次唤醒 boost：`cpu` 的需求地板抬到 [`WAKE_BOOST_UTIL`]，到 `now_ns + WAKE_BOOST_NS`。
pub fn dvfs_wake_boost(cpu: usize, now_ns: u64) {
    if cpu >= hal::smp::MAX_CPUS_V2 {
        return;
    }
    let until = now_ns.saturating_add(wake_boost_window_ns()).min(WAKE_BOOST_UNTIL_MAX);
    let slot = &WAKE_BOOST_UNTIL[cpu].0;
    let mut cur = slot.load(Ordering::Relaxed);
    while until > cur {
        match slot.compare_exchange_weak(cur, until, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(c) => cur = c,
        }
    }
}

/// 直接按绝对 ns 设窗口（夹到 [`WAKE_BOOST_NS_MIN`, `WAKE_BOOST_NS_MAX`]）——探针/测试期
/// 临时放宽用（TCG 下任务醒来→读到窗口的派发延迟可超 33 ms 窗口；探针开头存 `wake_boost_window_ns()`
/// 原值、结束用本函数写回）。生产按帧周期走 [`set_wake_boost_frame_ns`]。
pub fn set_wake_boost_window_ns_direct(ns: u64) -> u64 {
    let w = ns.clamp(WAKE_BOOST_NS_MIN, WAKE_BOOST_NS_MAX);
    WAKE_BOOST_WINDOW_NS.store(w, Ordering::Relaxed);
    w
}

/// 该 CPU 在 `now_ns` 时刻是否处于 boost 窗口内。
pub fn wake_boost_active(cpu: usize, now_ns: u64) -> bool {
    cpu < hal::smp::MAX_CPUS_V2 && WAKE_BOOST_UNTIL[cpu].0.load(Ordering::Relaxed) > now_ns
}

/// ktest 写面：直接写槽（模拟"槽已过期"而不真实等待）。
pub fn set_wake_boost_until_for_ktest(cpu: usize, until: u64) {
    if cpu < hal::smp::MAX_CPUS_V2 {
        WAKE_BOOST_UNTIL[cpu].0.store(until, Ordering::Relaxed);
    }
}

/// ktest 读面：槽原值（验"过期 evaluate 清槽"——`wake_boost_active` 只给谓词）。
pub fn wake_boost_until_for_ktest(cpu: usize) -> u64 {
    if cpu < hal::smp::MAX_CPUS_V2 { WAKE_BOOST_UNTIL[cpu].0.load(Ordering::Relaxed) } else { 0 }
}

/// 清除 boost 窗口（CPU 下线/重登；测试用）。
pub fn wake_boost_clear(cpu: usize) {
    clear_wake_boost(cpu);
}

pub(crate) fn clear_wake_boost(cpu: usize) {
    if cpu < hal::smp::MAX_CPUS_V2 {
        WAKE_BOOST_UNTIL[cpu].0.store(0, Ordering::Relaxed);
    }
}

fn wake_boost_floor(cpu: usize) -> u32 {
    if cpu >= hal::smp::MAX_CPUS_V2 {
        return 0;
    }
    let until = WAKE_BOOST_UNTIL[cpu].0.load(Ordering::Relaxed);
    if until == 0 {
        return 0;
    }
    if until > now_ns() {
        return WAKE_BOOST_UTIL;
    }
    // 过期即清（切片 14 续）：此前槽过期后不清——`wake_boost_clear` 零生产调用者——交互发生过
    // 一次之后，每次 `dvfs_evaluate_cpu`（每 tick + 每 switch-in）都多一次时钟读（HPET = MMIO），
    // 永久热路径开销。写者是**他核**（唤醒者登记目标核），不能裸 store(0) 覆盖它刚写的新窗口：
    // CAS 只在槽仍是我读到的旧 `until` 时清，他核新写落空则本次当未清（下轮再清）。
    let _ = WAKE_BOOST_UNTIL[cpu].0.compare_exchange_weak(until, 0, Ordering::Relaxed, Ordering::Relaxed);
    0
}

pub fn idle_retry_kt(cpu: usize, tier: usize, low_khz: u32) {
    let domain = crate::em::em_domain_summary(cpu).unwrap().0;
    let target = || DOMAIN_STATE[domain].target_freq_khz.load(Ordering::Acquire);
    let high = target();
    assert!(high > low_khz);
    assert!(PROGRAM[tier].try_acquire());
    dvfs_cpu_idle(cpu);
    PROGRAM[tier].release();
    assert_eq!(target(), high);
    assert_eq!(CPU_DEMAND[cpu].0.load(Ordering::Acquire) & WORK_MASK, 0);
    assert_eq!(cpu_stall_q10(cpu), 0);
    assert_eq!(CPU_DEMAND[cpu].0.load(Ordering::Acquire), NEEDS_EVAL);
    // 连续争用也不能把标记算成访存压力。忙任务回归时，实时票替代旧降档。
    assert!(PROGRAM[tier].try_acquire());
    dvfs_cpu_idle(cpu);
    PROGRAM[tier].release();
    assert_eq!(CPU_DEMAND[cpu].0.load(Ordering::Acquire), NEEDS_EVAL);
    dvfs_evaluate_cpu(cpu, 1024, 0, 1024, 704);
    assert_eq!(target(), high);
    assert_eq!(CPU_DEMAND[cpu].0.load(Ordering::Acquire), demand_sample(1024, 704));
    assert!(PROGRAM[tier].try_acquire());
    dvfs_cpu_idle(cpu);
    PROGRAM[tier].release();
    assert_eq!(cpu_stall_q10(cpu), 0);
    dvfs_cpu_idle(cpu);
    assert_eq!(target(), low_khz, "idle retry lost after PROGRAM contention");
    assert_eq!(CPU_DEMAND[cpu].0.load(Ordering::Acquire), 0);
}

/// CPU 进入空闲/停泊态时清除本核残留需求 `CPU_DEMAND[cpu] = 0`，避免曾跑重任务的空闲兄弟核
/// 把同频共享时钟域（`cpu_mask`）永久钉死在 `fmax`；若同域仍有其他核在跑则按剩余需求重评。
pub fn dvfs_cpu_idle(cpu: usize) {
    if cpu >= hal::smp::MAX_CPUS_V2 {
        return;
    }
    if (crate::sched::online_cpu_mask() & (1u32 << cpu)) == 0 {
        CPU_DEMAND[cpu].0.store(0, Ordering::Release);
        return;
    }
    // 常驻空闲只读；换表后的首拍即便没有需求也必须重投影 HAL 比例。
    if CPU_DEMAND[cpu].0.load(Ordering::Acquire) == 0 { return; }
    dvfs_evaluate_cpu(cpu, 0, 0, 1024, 0);
}

// 每个时间片只做一次除法。分母是全系统固定的计数器频率，不是 DVFS 当前频率。
// 分子上界 2^106。分开累计任务和 CPU/档位，不能把上一任务的余数送给下一任务。
#[derive(Clone, Copy)]
struct EnergySlice {
    whole: u64,
    rem: u64,
    hz: u64,
}

impl EnergySlice {
    fn new(delta: u64, hz: u64, mw: u32) -> Self {
        debug_assert!(hz != 0);
        let num = u128::from(delta) * u128::from(mw) * 1000;
        let q = num / u128::from(hz);
        Self {
            whole: q.min(u128::from(u64::MAX)) as u64,
            rem: (num - q * u128::from(hz)) as u64,
            hz,
        }
    }

    #[inline]
    fn add(self, previous: u64) -> (u64, u64) {
        let room = self.hz - self.rem;
        if previous >= room {
            (self.whole.saturating_add(1), previous - room)
        } else {
            (self.whole, previous + self.rem)
        }
    }
}

#[inline]
fn add_total(total: &AtomicU64, amount: u64) {
    if amount != 0 {
        let _ = total.fetch_update(Ordering::Relaxed, Ordering::Relaxed,
            |v| Some(v.saturating_add(amount)));
    }
}

impl CpuEnergyShard {
    // 与 IRQ 记账同一单写者；遥测只读 tier_uj，不读分数。
    fn charge(&self, tier: usize, part: EnergySlice) {
        let rem = &self.remainder[tier];
        let (amount, next) = part.add(rem.load(Ordering::Relaxed));
        rem.store(next, Ordering::Relaxed);
        add_total(&self.tier_uj[tier], amount);
    }
}

/// 调度器的持续记账路径。仅由运行核在关 IRQ、独占任务时调用。
pub(crate) fn charge_running(t: &mut crate::Task, cpu: usize, delta: u64, demand: u32) {
    let hz = hal::timer::cntfrq();
    let Some((tier, part)) = estimate(cpu, delta, hz, demand) else { return };
    CPU_ENERGY_SHARDS[cpu].charge(tier, part);
    let (amount, next) = part.add(t.energy_remainder);
    t.energy_remainder = next;
    add_total(&t.energy_uj, amount);
}

/// 只读单段估计，保持向下取整的既有口径。
pub fn estimate_energy_uj(cpu: usize, delta: u64, freq: u64, util: u32) -> u64 {
    estimate(cpu, delta, freq, util).map_or(0, |(_, part)| part.whole)
}

/// 在 ktest 的双 OPP 模型中重放微秒任务，使用私有分片，不污染系统统计。
pub fn energy_shards_kt() {
    let a = CpuEnergyShard::new();
    let b = CpuEnergyShard::new();
    let (tier, small) = estimate(0, 1, 1_000_000, 1024).unwrap();
    let (other, large) = estimate(1, 1, 1_000_000, 1024).unwrap();
    assert_eq!(tier, other);
    assert_eq!((small.whole, large.whole), (0, 0));
    let mut tasks = [(0u64, 0u64); 2];
    for i in 0..1000 {
        for (j, (shard, part)) in [(&a, small), (&b, large)].into_iter().enumerate() {
            shard.charge(tier, part);
            let t = &mut tasks[(i + j) % 2];
            let (inc, rem) = part.add(t.1);
            *t = (t.0 + inc, rem);
        }
    }
    assert_eq!(tasks, [(45, 0); 2]);
    assert_eq!(a.tier_uj[tier].load(Ordering::Relaxed), 30);
    assert_eq!(b.tier_uj[tier].load(Ordering::Relaxed), 60);
    let max = EnergySlice::new(u64::MAX, 1, u32::MAX);
    a.charge(tier, max);
    assert_eq!(a.tier_uj[tier].load(Ordering::Relaxed), u64::MAX);
    assert_eq!(EnergySlice { whole: 0, rem: u64::MAX-1, hz: u64::MAX }.add(u64::MAX-1), (1, u64::MAX-2));
}

fn estimate(cpu: usize, delta_cycles: u64, cntfrq: u64, invariant_util: u32) -> Option<(usize, EnergySlice)> {
    if cpu >= hal::smp::MAX_CPUS_V2 {
        return None;
    }
    if cntfrq == 0 || delta_cycles == 0 || (crate::sched::online_cpu_mask() & (1u32 << cpu)) == 0 {
        return None;
    }
    let (domain_idx, _cpu_mask, fmax, _max_cap, tier_hint) =
        match crate::em::em_domain_summary(cpu) {
            Some(s) => s,
            None => return None,
        };
    let tier = clamp_tier(tier_hint);
    let (opp_freq_khz, opp_power_mw, _opp_cap) =
        crate::em::em_opp_for_domain(domain_idx, invariant_util);
    // Wave 2AH：能耗记账读本域应用频率——同层多簇不再互串功耗档。
    let applied_khz = DOMAIN_STATE[domain_idx]
        .applied_freq_khz
        .load(Ordering::Relaxed);
    let cap_khz = domain_cap_khz(tier, fmax);
    let effective_ceiling = if applied_khz != 0 {
        applied_khz.min(cap_khz)
    } else {
        cap_khz
    };
    let power_mw = if effective_ceiling < opp_freq_khz {
        crate::em::em_opp_power_for_freq(domain_idx, effective_ceiling)
    } else {
        opp_power_mw
    };
    Some((tier, EnergySlice::new(delta_cycles, cntfrq, power_mw)))
}

/// 读取指定层级的 DVFS 快照（越界层级返回 `cap_khz = u32::MAX` 的全零安全快照）。
///
/// Wave 2AH：目标/应用频率按**同档在线域最大值**聚合——同层多簇互不覆盖，
/// 单域形态与旧 tier 状态逐位等价（唯一域即唯一最大值）。
pub fn dvfs_snapshot(tier: usize) -> DvfsSnapshot {
    if tier >= DVFS_TIERS_MAX {
        return DvfsSnapshot {
            target_khz: 0,
            cap_khz: u32::MAX,
            dsu_khz: 0,
            total_energy_uj: 0,
        };
    }
    let online_mask = crate::sched::online_cpu_mask();
    let mut target_khz = 0u32;
    let mut tier_fmax = 0u32;
    let mut tier_active = false;
    let mut max_khz = 0;
    let mut max_stall = 0;
    // 共享 DSU：在读侧以一个在线位图汇总。只有有实际算力票的域参与，
    // 休眠的高速域即使硬件回读仍为 fmax，也不抬高其它域的互连需求。
    for d in 0..crate::em::EM_DOMAINS_MAX {
        let Some((mask, fmax, _, hint)) = crate::em::em_domain_summary_by_idx(d) else { continue };
        let bits = mask & online_mask;
        if bits == 0 { continue; }
        let matches = clamp_tier(hint) == tier;
        if matches {
            tier_fmax = tier_fmax.max(fmax);
            target_khz = target_khz.max(DOMAIN_STATE[d].target_freq_khz.load(Ordering::Relaxed));
        }
        let applied = DOMAIN_STATE[d].applied_freq_khz.load(Ordering::Acquire);
        if applied == 0 { continue; }
        let mut active = false;
        for_each_cpu(bits, |cpu| {
            let sample = CPU_DEMAND[cpu].0.load(Ordering::Acquire);
            if sample & WORK_MASK != 0 {
                active = true;
                max_stall = max_stall.max(sample >> 16);
            }
        });
        if active {
            tier_active |= matches;
            max_khz = max_khz.max(applied);
        }
    }
    let mut tier_energy = 0u64;
    for s in CPU_ENERGY_SHARDS.iter() {
        tier_energy = tier_energy.saturating_add(s.tier_uj[tier].load(Ordering::Relaxed));
    }
    let dsu_khz = if tier_active { dsu_target_khz_for_stall(max_khz, max_stall) } else { 0 };
    DvfsSnapshot {
        target_khz,
        cap_khz: if tier_fmax == 0 { u32::MAX } else {
            tier_ceiling(FREQ_CAP_AGG[tier].combined.load(Ordering::Acquire), tier_fmax)
        },
        dsu_khz,
        total_energy_uj: tier_energy,
    }
}

/// 读取指定层级当前已应用频率（kHz；越界返回 `0`）。
///
/// Wave 2AH：同档在线域取最大值（单域形态与旧 tier 状态逐位等价）。
pub fn applied_freq_khz(tier: usize) -> u32 {
    if tier >= DVFS_TIERS_MAX {
        return 0;
    }
    let online_mask = crate::sched::online_cpu_mask();
    let mut max_khz = 0u32;
    for d in 0..crate::em::EM_DOMAINS_MAX {
        if let Some((dmask, _fmax, _cap, tier_hint)) = crate::em::em_domain_summary_by_idx(d) {
            if clamp_tier(tier_hint) != tier || (dmask & online_mask) == 0 {
                continue;
            }
            let f = DOMAIN_STATE[d].applied_freq_khz.load(Ordering::Relaxed);
            if f > max_khz {
                max_khz = f;
            }
        }
    }
    max_khz
}

/// 读取全系统累计物理能耗总账（μJ，聚合 32 核 × 4 层级分片）。
pub fn total_energy_uj() -> u64 {
    let mut sum = 0u64;
    for s in CPU_ENERGY_SHARDS.iter() {
        for t in 0..DVFS_TIERS_MAX {
            sum = sum.saturating_add(s.tier_uj[t].load(Ordering::Relaxed));
        }
    }
    sum
}

// ---- 编译期钉板（const 求值，零运行时成本）----

const _: () = {
    // 1. Uncore DSU 调频律：计算密集 50%，停顿率 > 384 线性抬升至 100%。
    assert!(dsu_target_khz_for_stall(1_000_000, 0) == 500_000);
    assert!(dsu_target_khz_for_stall(1_000_000, 384) == 500_000);
    assert!(dsu_target_khz_for_stall(1_000_000, 704) == 750_000);
    assert!(dsu_target_khz_for_stall(1_000_000, 1024) == 1_000_000);
    assert!(dsu_target_khz_for_stall(1_000_000, 5000) == 1_000_000);
    assert!(dsu_target_khz_for_stall(3_200_000, 384) == 1_600_000);
    assert!(dsu_target_khz_for_stall(3_200_000, 1024) == 3_200_000);
    assert!(dsu_target_khz_for_stall(0, 1024) == 0);

    // 2. 物理能耗 u128 精确换算与零溢出防御。
    assert!(compute_energy_uj(62_500_000, 62_500_000, 50) == 50_000);
    assert!(compute_energy_uj(625_000, 62_500_000, 50) == 500);
    assert!(compute_energy_uj(100, 0, 50) == 0);
    assert!(compute_energy_uj(100, 62_500_000, 0) == 0);
    assert!(compute_energy_uj(0, 62_500_000, 50) == 0);
    assert!(compute_energy_uj(u64::MAX, 1, u32::MAX) == u64::MAX);

    // 3. 热压力计算：无帽/达顶返 0，半频返 512，越界安全。
    assert!(compute_thermal_pressure(1024, 0, 1_000_000) == 0);
    assert!(compute_thermal_pressure(1024, 1_000_000, 1_000_000) == 0);
    assert!(compute_thermal_pressure(1024, 1_500_000, 1_000_000) == 0);
    assert!(compute_thermal_pressure(1024, 500_000, 1_000_000) == 512);
    assert!(compute_thermal_pressure(1024, 1_200_000, 3_200_000) == 640);
    assert!(compute_thermal_pressure(850, 1_400_000, 2_800_000) == 425);
    assert!(compute_thermal_pressure(1024, 500_000, 0) == 0);

    // 4. ClusterPowerExt 缺省层级按有效容量启发式分档（刀 g：Little 上界 460——A5x 431/442 落 Little）。
    assert!(crate::em::tier_from_max_cap(320) as usize == TIER_LITTLE);
    assert!(crate::em::tier_from_max_cap(400) as usize == TIER_LITTLE);
    assert!(crate::em::tier_from_max_cap(431) as usize == TIER_LITTLE);
    assert!(crate::em::tier_from_max_cap(442) as usize == TIER_LITTLE);
    assert!(crate::em::tier_from_max_cap(460) as usize == TIER_LITTLE);
    assert!(crate::em::tier_from_max_cap(461) as usize == TIER_MID);
    assert!(crate::em::tier_from_max_cap(640) as usize == TIER_MID);
    assert!(crate::em::tier_from_max_cap(700) as usize == TIER_MID);
    assert!(crate::em::tier_from_max_cap(750) as usize == TIER_BIG);
    assert!(crate::em::tier_from_max_cap(850) as usize == TIER_BIG);
    assert!(crate::em::tier_from_max_cap(920) as usize == TIER_BIG);
    assert!(crate::em::tier_from_max_cap(921) as usize == TIER_PRIME);
    assert!(crate::em::tier_from_max_cap(1024) as usize == TIER_PRIME);
};
