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
//!   [`crate::sched::online_cpu_mask`] 为准，不把 HAL 的 16 槽上限当在线掩码。

use berry_hal_aarch64 as hal;
use berry_tierface::{RuntimePressure, POWER_MODE_AOD, THERMAL_CRITICAL, THERMAL_SEVERE};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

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

/// 单层级 4 来源频率帽槽（64B 对齐消除跨层级伪共享；`0` = 无限制）。
#[repr(C, align(64))]
struct TierCapSlot {
    sources: [AtomicU32; CAP_SOURCES_MAX],
}

impl TierCapSlot {
    const fn new() -> Self {
        Self {
            sources: [const { AtomicU32::new(0) }; CAP_SOURCES_MAX],
        }
    }
}

const _: () = assert!(core::mem::align_of::<TierCapSlot>() == 64);
const _: () = assert!(core::mem::size_of::<TierCapSlot>() == 64);

/// 内核唯一频率帽聚合器（4 层级 × 4 来源，纯原子，守护进程崩溃后保持最后一次有效帽值）。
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

/// 单层级 Uncore DSU 原子状态（64B 缓存行对齐）。
#[repr(C, align(64))]
struct TierDsuState {
    dsu_target_khz: AtomicU32,
}

impl TierDsuState {
    const fn new() -> Self {
        Self {
            dsu_target_khz: AtomicU32::new(0),
        }
    }
}

const _: () = assert!(core::mem::align_of::<TierDsuState>() == 64);
const _: () = assert!(core::mem::size_of::<TierDsuState>() == 64);

/// 每性能层级 Uncore DSU 目标频率表。
static TIER_DSU_STATE: [TierDsuState; DVFS_TIERS_MAX] =
    [const { TierDsuState::new() }; DVFS_TIERS_MAX];

/// Lock Model #62 Wave 2M：16 核 × 64B 缓存行隔离的每核物理能耗分片账本（4 层级 × 8B = 32B，
/// 独占 64B 行），彻底消除每拍 tick 与每次 `yield_now`/`block_current` 对全局 `TOTAL_ENERGY_UJ`
/// 与 `DOMAIN_STATE[domain]` 的跨核原子 RMW 缓存行乒乓。
#[repr(C, align(64))]
struct CpuEnergyShard {
    tier_uj: [AtomicU64; DVFS_TIERS_MAX],
}

impl CpuEnergyShard {
    const fn new() -> Self {
        Self {
            tier_uj: [const { AtomicU64::new(0) }; DVFS_TIERS_MAX],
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

/// 每逻辑 CPU 最近一次夹紧后不变算力需求（`0..=1024`，供共享时钟域跨兄弟核取最大）。
static CPU_DEMAND: [AlignedU32; hal::smp::MAX_CPUS_V2] =
    [const { AlignedU32(AtomicU32::new(0)) }; hal::smp::MAX_CPUS_V2];

// ---- 快照读出结构 ----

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

/// 扫描共享时钟域内全部在线兄弟 CPU 的最近夹紧需求并取最大值（聚合共享 OPP 域需求）。
#[inline]
fn cluster_max_demand_for_mask(online_bits: u32, self_demand: u32) -> u32 {
    let mut max_d = self_demand;
    let nr_online = crate::sched::nr_online_cpus();
    for c in 0..nr_online {
        if (online_bits & (1u32 << c)) != 0 {
            let d = CPU_DEMAND[c].0.load(Ordering::Acquire);
            if d > max_d {
                max_d = d;
            }
        }
    }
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
    FREQ_CAP_AGG[tier].sources[src].store(cap_khz, Ordering::Release);

    let eff_cap_khz = effective_freq_cap_khz(tier);
    let online_mask = crate::sched::online_cpu_mask();

    for d in 0..crate::em::EM_DOMAINS_MAX {
        let (cpu_mask, fmax, _max_cap, tier_hint) = match crate::em::em_domain_summary_by_idx(d) {
            Some(s) => s,
            None => continue,
        };
        if clamp_tier(tier_hint) != tier || fmax == 0 {
            continue;
        }
        let online_bits = cpu_mask & online_mask;
        if online_bits == 0 {
            continue;
        }

        if src == CAP_SRC_THERMAL {
            for cpu in 0..crate::sched::nr_online_cpus() {
                if (online_bits & (1u32 << cpu)) != 0 {
                    let cap_orig = hal::smp::cpu_capacity(cpu as u32);
                    let pressure = compute_thermal_pressure(cap_orig, cap_khz, fmax);
                    hal::smp::set_thermal_pressure(cpu as u32, pressure);
                }
            }
        }

        let nr_online = crate::sched::nr_online_cpus();
        let sym_online = crate::em::em_is_symmetric_online(nr_online);
        let new_applied = if sym_online && !hal::amu::is_present() {
            fmax.min(eff_cap_khz)
        } else {
            let cluster_max = cluster_max_demand_for_mask(online_bits, 0);
            let base = if cluster_max > 0 {
                crate::em::em_opp_for_domain(d, cluster_max).0
            } else {
                fmax
            };
            base.min(eff_cap_khz).min(fmax)
        };
        DOMAIN_STATE[d]
            .applied_freq_khz
            .store(new_applied, Ordering::Relaxed);

        let freq_scale = if new_applied >= fmax {
            1024
        } else {
            berry_peltface::freq_factor(new_applied, fmax).max(1)
        };
        for cpu in 0..crate::sched::nr_online_cpus() {
            if (online_bits & (1u32 << cpu)) != 0 {
                hal::smp::set_freq_scale(cpu as u32, freq_scale);
            }
        }
    }
}

/// 扫描全部已注册 EM 域，取指定 DVFS 层级的最大 `fmax`（kHz）。
/// 无该层级域（或全零频率）时返回 `0`——调用方按「无帽」处理。
fn tier_fmax_khz(tier: usize) -> u32 {
    let mut fmax = 0u32;
    for d in 0..crate::em::EM_DOMAINS_MAX {
        if let Some((_mask, f, _cap, hint)) = crate::em::em_domain_summary_by_idx(d) {
            if clamp_tier(hint) == tier && f > fmax {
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
pub fn runtime_pressure_factor(p: &RuntimePressure) -> u32 {
    if p.thermal_level >= THERMAL_CRITICAL || p.power_reserve {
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
/// - 逐 DVFS 层级（Little/Mid/Big/Prime）按该层级 `fmax` 折算频率帽
///   （`fmax × factor / 1024`，向下取整）；
/// - 走 [`CAP_SRC_POWER`] 槽（**功耗预算面**——`berry-power` / 电量与功率墙
///   同族；不碰 `CAP_SRC_THERMAL` 的 per-CPU 热压联动，避免与热控来源
///   双写竞争）；
/// - `factor == 1024`（nominal）或该层级无 EM 域（`fmax == 0`）时写 `0`
///   （解除本来源限频——**零漂移**）；
/// - 调用点 = `sched::tier::set_runtime_pressure` / `runtime_pressure_reset`
///   （整份换装 + 即时重投影——与 slack / EAS 门 / FairBand / 深睡同一窗）。
pub fn apply_runtime_pressure(p: &RuntimePressure) {
    let factor = runtime_pressure_factor(p);
    for tier in 0..DVFS_TIERS_MAX {
        let fmax = tier_fmax_khz(tier);
        let cap_khz = if factor >= 1024 || fmax == 0 {
            0
        } else {
            ((fmax as u64 * factor as u64) / 1024) as u32
        };
        set_freq_cap(tier, CAP_SRC_POWER, cap_khz);
    }
}

/// 查询指定层级经 4 路来源仲裁后的生效频率帽（kHz）：
/// 返回全部非零来源中的最小值；若 4 路皆为 `0`（或 `tier` 越界）返回 `u32::MAX`（无限制）。
pub fn effective_freq_cap_khz(tier: usize) -> u32 {
    if tier >= DVFS_TIERS_MAX {
        return u32::MAX;
    }
    let slot = &FREQ_CAP_AGG[tier];
    let mut min_cap = u32::MAX;
    for src in 0..CAP_SOURCES_MAX {
        let cap = slot.sources[src].load(Ordering::Acquire);
        if cap != 0 && cap < min_cap {
            min_cap = cap;
        }
    }
    min_cap
}

/// 内核快路径 Schedutil + Uncore DSU/L3 联合评估（IRQ/调度热路径安全，纯原子零分配零整表栈拷贝）：
///
/// 1. 经单源 [`berry_peltface::clamp_demand`] 对 `invariant_util` 施加 `[uclamp_min, uclamp_max]`，
///    写入 `CPU_DEMAND[cpu]` 并跨同频时钟域（`cpu_mask`）全部兄弟 CPU 取最大聚合需求
///    `cluster_max_demand`（防止轻载兄弟核把繁忙簇拉低至 `fmin`）；
/// 2. 查 [`crate::em::em_opp_for_domain`] 取 1.25x 裕量目标 OPP，再受 [`effective_freq_cap_khz`] 封顶；
/// 3. 更新本 EM 域 `target_freq_khz` 与 `applied_freq_khz`（Wave 2AH：同层多簇互不覆盖）；
/// 4. 汇总已注册活跃簇最大应用频率（各在线域读自身状态——Wave 2AH），按 OSPM 2026 策略计算
///    `dsu_target_khz`（计算密集 50%，`mem_stall_q10 > 384` 线性抬升至 100%）；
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
    let clamped_demand = berry_peltface::clamp_demand(invariant_util, uclamp_min, uclamp_max);
    CPU_DEMAND[cpu].0.store(clamped_demand, Ordering::Release);

    let online_mask = crate::sched::online_cpu_mask();
    let online_bits = cpu_mask & online_mask;
    let cluster_max_demand = cluster_max_demand_for_mask(online_bits, clamped_demand);

    let (opp_freq_khz, _power_mw, _opp_cap) =
        crate::em::em_opp_for_domain(domain_idx, cluster_max_demand);
    let cap_khz = effective_freq_cap_khz(tier);
    let target_khz = opp_freq_khz.min(cap_khz);

    // QEMU TCG 无真实硬件调频控制器：在线 CPU 对称拓扑（忽略 ktest::EM/OVERUTIL 死域）
    // 且无 AMUv1、未施加低于 fmax 的频率帽时，物理运行频率恒为 fmax（freq_scale == 1024），
    // 确保既有 QEMU ktest 100% 零漂移。
    let sym_online = crate::em::em_is_symmetric_online(crate::sched::nr_online_cpus());
    let qemu_default_uncapped = sym_online && cap_khz >= fmax && !hal::amu::is_present();
    let applied_khz = if qemu_default_uncapped {
        fmax
    } else {
        target_khz
    };

    // Wave 2M：先读后写脏行抑制——稳态 99.9% 频点与缩放未变化，保持共享读行免触发跨核 MESI 失效。
    // Wave 2AH：目标/应用频率按 EM 域落账——同层多簇不再互相覆盖。
    let domain_state = &DOMAIN_STATE[domain_idx];
    if domain_state.target_freq_khz.load(Ordering::Relaxed) != target_khz {
        domain_state.target_freq_khz.store(target_khz, Ordering::Relaxed);
    }
    if domain_state.applied_freq_khz.load(Ordering::Relaxed) != applied_khz {
        domain_state.applied_freq_khz.store(applied_khz, Ordering::Relaxed);
    }

    // Wave 2AH：DSU 汇总读**各在线域自身**的应用频率——不再经 tier 状态
    // 中转（同层多簇时后评估者不再覆盖前者的频率）。
    let mut max_cluster_khz = applied_khz;
    for d in 0..crate::em::EM_DOMAINS_MAX {
        if let Some((dmask, _dfmax, _dcap, _dtier)) = crate::em::em_domain_summary_by_idx(d) {
            if (dmask & online_mask) == 0 {
                continue;
            }
            let f = DOMAIN_STATE[d].applied_freq_khz.load(Ordering::Relaxed);
            if f > max_cluster_khz {
                max_cluster_khz = f;
            }
        }
    }
    let dsu_khz = dsu_target_khz_for_stall(max_cluster_khz, mem_stall_q10);
    let dsu_state = &TIER_DSU_STATE[tier];
    if dsu_state.dsu_target_khz.load(Ordering::Relaxed) != dsu_khz {
        dsu_state.dsu_target_khz.store(dsu_khz, Ordering::Relaxed);
    }

    let freq_scale = if applied_khz >= fmax {
        1024
    } else {
        berry_peltface::freq_factor(applied_khz, fmax).max(1)
    };
    for c in 0..crate::sched::nr_online_cpus() {
        if (online_bits & (1u32 << c)) != 0 && hal::smp::cpu_freq_scale(c as u32) != freq_scale {
            hal::smp::set_freq_scale(c as u32, freq_scale);
        }
    }
}

/// CPU 进入空闲/停泊态时清除本核残留需求 `CPU_DEMAND[cpu] = 0`，避免曾跑重任务的空闲兄弟核
/// 把同频共享时钟域（`cpu_mask`）永久钉死在 `fmax`；若同域仍有其他核在跑则按剩余需求重评。
pub fn dvfs_cpu_idle(cpu: usize) {
    if cpu >= hal::smp::MAX_CPUS_V2 {
        return;
    }
    if CPU_DEMAND[cpu].0.swap(0, Ordering::Release) == 0 {
        return; // 本核已为 0，零开销快路径
    }
    dvfs_evaluate_cpu(cpu, 0, 0, 1024, 0);
}

/// 每任务物理能耗记账（μJ，零整表栈拷贝）：
///
/// 依据 `cpu` 所在 EM 域服务 `invariant_util` 的 1.25x OPP 功率 `power_mw`；若当前域
/// `applied_freq_khz`（或生效频率帽）低于目标 OPP 频率，则改按实际限频频率对应的 OPP
/// 功率记账，确保限频态能耗账本反映真实物理功耗。以 `u128` 精确计算
/// `energy_uj = delta_cycles * power_mw * 1000 / cntfrq`（`cntfrq == 0` 或 `power_mw == 0`
/// 返回 `0`），原子累加至全系统 `TOTAL_ENERGY_UJ` 与所属层级账本，并返回本次增量（μJ）
/// 供调用方计入 `Task::energy_uj`。
pub fn account_energy_uj(cpu: usize, delta_cycles: u64, cntfrq: u64, invariant_util: u32) -> u64 {
    if cntfrq == 0 || delta_cycles == 0 {
        return 0;
    }
    let (domain_idx, _cpu_mask, _fmax, _max_cap, tier_hint) =
        match crate::em::em_domain_summary(cpu) {
            Some(s) => s,
            None => return 0,
        };
    let tier = clamp_tier(tier_hint);
    let (opp_freq_khz, opp_power_mw, _opp_cap) =
        crate::em::em_opp_for_domain(domain_idx, invariant_util);
    // Wave 2AH：能耗记账读本域应用频率——同层多簇不再互串功耗档。
    let applied_khz = DOMAIN_STATE[domain_idx]
        .applied_freq_khz
        .load(Ordering::Relaxed);
    let cap_khz = effective_freq_cap_khz(tier);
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
    let energy_uj = compute_energy_uj(delta_cycles, cntfrq, power_mw);
    if energy_uj == 0 {
        return 0;
    }
    let shard = cpu.min(hal::smp::MAX_CPUS_V2 - 1);
    CPU_ENERGY_SHARDS[shard].tier_uj[tier].fetch_add(energy_uj, Ordering::Relaxed);
    energy_uj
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
    let mut applied_khz = 0u32;
    for d in 0..crate::em::EM_DOMAINS_MAX {
        if let Some((dmask, _fmax, _cap, tier_hint)) = crate::em::em_domain_summary_by_idx(d) {
            if clamp_tier(tier_hint) != tier || (dmask & online_mask) == 0 {
                continue;
            }
            let t = DOMAIN_STATE[d].target_freq_khz.load(Ordering::Relaxed);
            if t > target_khz {
                target_khz = t;
            }
            let a = DOMAIN_STATE[d].applied_freq_khz.load(Ordering::Relaxed);
            if a > applied_khz {
                applied_khz = a;
            }
        }
    }
    let mut tier_energy = 0u64;
    for s in CPU_ENERGY_SHARDS.iter() {
        tier_energy = tier_energy.saturating_add(s.tier_uj[tier].load(Ordering::Relaxed));
    }
    DvfsSnapshot {
        target_khz,
        cap_khz: effective_freq_cap_khz(tier),
        dsu_khz: TIER_DSU_STATE[tier].dsu_target_khz.load(Ordering::Relaxed),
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

/// 读取全系统累计物理能耗总账（μJ，聚合 16 核 × 4 层级分片）。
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

    // 4. ClusterPowerExt::ZERO 缺省层级按 max_cap 启发式分档。
    assert!(crate::em::tier_from_max_cap(320) as usize == TIER_LITTLE);
    assert!(crate::em::tier_from_max_cap(400) as usize == TIER_LITTLE);
    assert!(crate::em::tier_from_max_cap(401) as usize == TIER_MID);
    assert!(crate::em::tier_from_max_cap(640) as usize == TIER_MID);
    assert!(crate::em::tier_from_max_cap(700) as usize == TIER_MID);
    assert!(crate::em::tier_from_max_cap(850) as usize == TIER_BIG);
    assert!(crate::em::tier_from_max_cap(920) as usize == TIER_BIG);
    assert!(crate::em::tier_from_max_cap(921) as usize == TIER_PRIME);
    assert!(crate::em::tier_from_max_cap(1024) as usize == TIER_PRIME);
};
