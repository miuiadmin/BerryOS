//! berry-emface —— EM 表形状执法 + util EWMA 窗口数学纯函数面（W3-Q14）。
//!
//! **动机**：调点调度 v1.3 的 EM（Energy Model）表形状执法（`调点调度-v1.3.md`
//! §7 预研建议②「EM 表落形状不落算法」）与 per-CPU utilization EWMA 窗口
//! 数学（§6「簇 util 通路」/§7 建议④「频率归 PM」）此前只活在
//! `sched/src/em.rs` 与 `sched/src/util.rs`——sched 依赖 HAL global_asm，
//! 只 aarch64-unknown-none 可编，host 测不可达，ktest 只覆盖 boot 相。
//! EM 拒收判据（严格升序/容量上限/掩码门）与 EWMA 折叠律（α=1/8 移位、
//! elapsed 分母、饱和钳位）的回归面需要一张 host 可测的**钉板**：本 crate
//! 把这些数学按值域抽成纯函数 + 表驱动测试，`sched` 侧消费同一函数（零第
//! 二实现——抽离即唯一事实源，非镜像；wqmatch/sliceface 同款纪律）。
//!
//! 抽离面（与 sched 侧逐字对齐，改这里的语义 = 改 sched 行为）：
//! - [`EmPoint`]/[`EmDomain`]/[`EM_POINTS_MAX`]/[`EM_DOMAINS_MAX`]：EM 表
//!   形状数据结构单源（自 sched/src/em.rs 迁此，sched `pub use` re-export）。
//! - [`em_shape_ok`]:注册形状执法——域号在册、点数 1..=上限、cpu_mask
//!   非零、频率**严格升序**（等频/降序同罪拒收）。拒收 = 零写入语义在
//!   调用侧（宿主表不动），本函数只判。
//! - [`em_domain_from`]:点表 → [`EmDomain`] 装配（拒收输入 → None——
//!   `npoints`/尾槽零填充不变量入口收口）。
//! - [`em_max_capacity_of`]/[`em_min_power_of`]:域快照的极值读面（升序
//!   不变量下尾点 = 最高容量/首点 = 最低功耗；空域 → 0）。
//! - [`EWMA_ALPHA_SHIFT`]/[`UTIL_WINDOW_HZ`]/[`UTIL_NR_CPU`]:EWMA 常量
//!   单源（自 sched/src/util.rs 迁此）。
//! - [`window_state`]:翻窗资格三态判——首调/回绕开新窗、未到期零动作、
//!   到期折叠（elapsed 分母 = 实际跨度非名义窗长——判序单源）。
//! - [`ewma_fold`]:窗口折叠一步——`util_raw = min(accum×1024/elapsed,
//!   1024)` + `ewma ± diff>>3`（α=1/8 移位零除法，差 <8 量化死区）。
//! - [`OVERUTIL_THRESHOLD`]/[`overutil_judgment`]:overutilized 阈值律——
//!   `util > cap×819/1024`（严格 >，EM 缺席钳 1 → 保守回退）。
//!
//! 与冻结面的关系：EM 全局表（`static mut EM_TABLE` + 原子发布序）与
//! per-CPU EWMA 槽是**裸并发机械**，留 sched（`&raw mut`/Relaxed 原子纪律
//! 不变）——本面只钉「形状怎么判/窗口怎么折」的数定律，不钉存储机械。
//! HAL 时基（`cntfrq`）以参数注入——纯面无时基依赖。

#![cfg_attr(not(test), no_std)]
#![allow(clippy::result_unit_err)]

pub mod pm;

// ---------------------------------------------------------------------------
// EM 表形状（自 sched/src/em.rs 单源迁此——sched 侧 re-export 后零第二实现）
// ---------------------------------------------------------------------------

/// 每性能域（= 同频簇）的能量模型条目。Day-one：只落形状（每簇 2-3 个
/// {freq, power} 点）——算法（compute_energy/FEuC）留 M2/真机。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmPoint {
    /// 频率（kHz——与 Linux EM 同口径）。
    pub freq_khz: u32,
    /// 功率（mW——该频点稳态功耗）。
    pub power_mw: u32,
    /// 容量（该频点的算力基准——DMIPS/MHz × freq / 1024 缩放；与
    /// `Topo::capacity` 字段同口径，1024 = 域内最高频点满格）。
    pub capacity: u32,
}

impl EmPoint {
    /// 零点（表尾无效槽填充位）。
    pub const ZERO: EmPoint = EmPoint { freq_khz: 0, power_mw: 0, capacity: 0 };
}

/// 每性能域的 EM 表频点数上限。取 16：主流手机片上系统一个簇的工作频点十来个，原值 4 连一张真机
/// 的表都装不下。上限放大不改既有行为——有效点数另记，尾槽照旧零填充，原测试与内核自检的
/// 「越界拒收」判据全部按常量走。
/// 十六是零余量：上游设备树里一个簇最多的恰好十六个频点（mt8186）。超出的频点表由装载面
/// 合并相邻点后再注册，归实施计划步骤 2。
pub const EM_POINTS_MAX: usize = 16;

/// 每性能域的 EM 表（点表按频率**严格升序**——入口 [`em_shape_ok`] 收口，
/// 尾点即最高频点、首点即最低频点）。PartialEq = ktest 形状逐位对拍面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmDomain {
    /// 域内 CPU 掩码（bit i = CPU i 属于此域）。
    pub cpu_mask: u32,
    /// EM 点表（按频率升序；有效前缀 = `[0..npoints]`，尾槽恒零填充）。
    pub points: [EmPoint; EM_POINTS_MAX],
    /// 有效点数（1..=EM_POINTS_MAX）。
    pub npoints: usize,
}

impl EmDomain {
    /// 按真实点造一个域表：尾槽自动补零、`npoints` 自动数。给常量表用——在常量上下文里形状不合格
    /// 就编译不过；运行期调用过的是同一道判据，不合格就 panic（常量上下文里没法返回 `None`）。
    /// 判据与 [`em_domain_from`] 共用同一个私有函数，不分叉。上限放大后常量表不用手数零填充。
    pub const fn from_points(cpu_mask: u32, pts: &[EmPoint]) -> EmDomain {
        assert!(cpu_mask != 0, "EmDomain::from_points：cpu_mask 须非零");
        assert!(points_ok(pts), "EmDomain::from_points：点数须在 1 到上限之间、频率须严格升序");
        let mut points = [EmPoint::ZERO; EM_POINTS_MAX];
        let mut i = 0;
        while i < pts.len() {
            points[i] = pts[i];
            i += 1;
        }
        EmDomain { cpu_mask, points, npoints: pts.len() }
    }

    /// 空域（表初值；拒收路径不动已注册内容，无需「空化」写面）。
    pub const EMPTY: EmDomain = EmDomain {
        cpu_mask: 0,
        points: [EmPoint::ZERO; EM_POINTS_MAX],
        npoints: 0,
    };
}

/// 全局 EM 表域数上限（每域一条）。取 4：大小核 2 域、大中小核 3 域、四簇（大中小加大核）
/// 4 域；再多的簇罕见，且域数越大选核每回要比的候选越多。原值 2 的注释写的是「真机大小核 =
/// 2 域即满配」——那是只打算支持大小核时的上限。多核基建与异构核调度实施计划步骤 1。
pub const EM_DOMAINS_MAX: usize = 4;

/// Scheduler v2.0 支持的最大逻辑 CPU 数（覆盖 1+1+2+4 / 1+3+4 / 16 核桌面拓扑）。
pub const MAX_CPUS_V2: usize = 32;

/// 异构性能层级上限（Little / Mid / Big / Prime 四阶）。
pub const EM_TIERS_MAX: usize = 4;

/// 性能簇微架构能效层级（升序对应算力与峰值功耗递增）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClusterTier {
    Little = 0,
    Mid = 1,
    Big = 2,
    Prime = 3,
}

/// 缺少显式 ClusterPowerExt 时按域**有效容量**选择 DVFS 槽（调用方 `em_domain_summary_by_idx`
/// 取 `min(EM 满频 cap, 域内首核 cpu_capacity)`——K2 刀 e 取小律；本函数只是阈值映射）。
/// 频域序号不是层级；例如默认单域容量 1024 映射到 Prime。
/// 阈值（刀 g，对齐 MIDR 容量表）：`<= 460 -> Little`（A35 380 / A53 431 / A55·A510 442 都是小核——
/// 此前 400 把 A5x 切进 Mid 槽，双簇手机的 `TIER_LITTLE` 帽落空），`<= 700 -> Mid`，`<= 920 -> Big`
/// （A72 750 / A75 850 / A73 900），其余 `Prime`（A76+ 1024）。
pub const fn tier_from_max_cap(capacity: u32) -> ClusterTier {
    match capacity {
        0..=460 => ClusterTier::Little,
        461..=700 => ClusterTier::Mid,
        701..=920 => ClusterTier::Big,
        _ => ClusterTier::Prime,
    }
}

/// 簇级扩展物理功耗元数据（与 [`EmDomain`] 并行存放，保持 `EmDomain` 布局 100% 兼容）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterPowerExt {
    /// 簇能效层级（Little / Mid / Big / Prime）——仅当 [`Self::tier_explicit`] 为真时被域分档采信。
    pub tier: ClusterTier,
    /// `tier` 是否为描述（DT/固件/测试）显式给出的层级。`ZERO` 为 false = "缺席，走容量启发式"；
    /// 为 true 时即便 `tier == Little` 且其余元数据全零也按显式 Little 分档——此前"缺席"与
    /// "显式 Little"都等于 `ZERO` 不可分（K2 刀 f），零元数据的 Little 簇会被启发式抬档。
    pub tier_explicit: bool,
    /// 共享缓存域（L2/簇缓存）编号。
    pub cache_domain: u8,
    /// 共享调频调压 OPP 域编号。
    pub opp_domain: u8,
    /// 每在线/唤醒 CPU 的活跃静态漏电功率（mW）。
    pub static_mw_per_cpu: u32,
    /// 单核 C-state 唤醒能耗惩罚（μJ）。
    pub idle_wake_uj: u32,
    /// 整簇全闲电源轨（共享簇/L2 rail）唤醒能耗惩罚（μJ）。
    pub cluster_rail_wake_uj: u32,
    /// 共享 L3/DSU 互联随 OPP 档位抬升的边际功率步长（mW）。
    pub dsu_mw_step: u32,
}

impl ClusterPowerExt {
    /// 零值缺省元数据（未提供扩展表或对称退化路径的保守回退）：`tier_explicit = false`，
    /// 域分档不采信 `tier` 字段。
    pub const ZERO: Self = Self {
        tier: ClusterTier::Little,
        tier_explicit: false,
        cache_domain: 0,
        opp_domain: 0,
        static_mw_per_cpu: 0,
        idle_wake_uj: 0,
        cluster_rail_wake_uj: 0,
        dsu_mw_step: 0,
    };

    /// 只声明层级的扩展元数据（其余功耗项零）：`tier` 被域分档采信（K2 刀 f）。
    pub const fn with_tier(tier: ClusterTier) -> Self {
        Self { tier, tier_explicit: true, ..Self::ZERO }
    }
}

/// 表体形状判（私有芯——`em_shape_ok`/`em_domain_from`/`EmDomain::from_points` 共用，判据
/// 单源）：点数 1..=上限 + 频率严格升序（相邻两点前高后低或等频即拒）。写成 `const fn` 是为了
/// 让常量表在编译期也过同一道判。
const fn points_ok(points: &[EmPoint]) -> bool {
    if points.is_empty() || points.len() > EM_POINTS_MAX {
        return false;
    }
    let mut i = 1;
    while i < points.len() {
        if points[i - 1].freq_khz >= points[i].freq_khz {
            return false; // 非严格升序拒收（等频/降序同罪）
        }
        i += 1;
    }
    true
}

/// 注册形状执法（`em_register` 拒收判据单源）：域号在册（`domain <
/// EM_DOMAINS_MAX`）、点数 1..=上限、cpu_mask 非零、频率**严格升序**。
///
/// 拒收 = 零写入的语义在调用侧（宿主表不动）；本函数纯判零副作用。
#[inline]
pub fn em_shape_ok(domain: usize, cpu_mask: u32, points: &[EmPoint]) -> bool {
    domain < EM_DOMAINS_MAX && cpu_mask != 0 && points_ok(points)
}

/// 点表 → 域表装配（`em_register` 受理路径单源）：形状合格才装配——
/// 拷贝有效前缀 + 尾槽保持零填充 + `npoints` 记数。拒收输入（掩码零/
/// 表体形状坏）→ None（调用侧零写入）。域号界门不在本函数（装配无域号
/// ——入座在调用侧的 `domain < EM_DOMAINS_MAX` 门后）。
#[inline]
pub fn em_domain_from(cpu_mask: u32, points: &[EmPoint]) -> Option<EmDomain> {
    if cpu_mask == 0 || !points_ok(points) {
        return None;
    }
    let mut d = EmDomain::EMPTY;
    d.cpu_mask = cpu_mask;
    d.points[..points.len()].copy_from_slice(points);
    d.npoints = points.len();
    Some(d)
}

/// 域快照最高频点容量（overutilized 阈值/选核的容量基准——升序不变量下
/// 尾点即最高频点；空域/未注册 → 0）。
#[inline]
pub fn em_max_capacity_of(d: &EmDomain) -> u32 {
    if d.npoints == 0 {
        return 0;
    }
    d.points[d.npoints - 1].capacity // npoints≥1 注册面保证
}

/// 域快照最低频点功耗（域最低能耗/空闲基准——首点即最低频点；空域/
/// 未注册 → 0）。
#[inline]
pub fn em_min_power_of(d: &EmDomain) -> u32 {
    if d.npoints == 0 {
        return 0;
    }
    d.points[0].power_mw
}

/// AI 放置 hint（动作空间①）→ EAS `prev_cpu` 的域档映射（`sched.rs::
/// eas_pick_place` 消费）：hint 1 取**最低域顶容量**域、hint 2 取**最高
/// 域顶容量**域，各自映射到该域掩码在 `0..online_cpus` 内的最低置位核。
///
/// - 词汇执法：`hint == 0` 或 `hint > 2` → `None`（无意见/越域——消费面
///   不进 EAS 面）。
/// - 域裁剪：空域（`npoints == 0`）与在线掩码交集为零的域不参与。
/// - 回退：无任何有效域或全部有效域同容量（含单域对称/EM 无据）时退回
///   `{1→0, 2→1}`（QEMU 零漂移）；异构域才按容量档取核。
#[inline]
pub fn hint_prev_cpu(domains: &[EmDomain], online_cpus: usize, hint: u8) -> Option<usize> {
    if hint == 0 || hint > 2 {
        return None;
    }
    let want_max = hint == 2;
    let online_mask = if online_cpus >= 32 {
        u32::MAX
    } else {
        (1u32 << online_cpus) - 1
    };
    let mut valid = 0usize;
    let mut min_cap = u32::MAX;
    let mut max_cap = 0u32;
    let mut min_cpu = 0usize;
    let mut max_cpu = 0usize;
    for d in domains.iter().filter(|d| d.npoints > 0) {
        let mask = d.cpu_mask & online_mask;
        if mask == 0 {
            continue;
        }
        let cpu = mask.trailing_zeros() as usize;
        let cap = em_max_capacity_of(d);
        valid += 1;
        if valid == 1 || cap < min_cap {
            min_cap = cap;
            min_cpu = cpu;
        }
        if valid == 1 || cap > max_cap {
            max_cap = cap;
            max_cpu = cpu;
        }
    }
    // 对称/无域回退：全部有效域同容量（含单域）时保持旧 {1→0, 2→1}
    // 映射（QEMU 单域对称零漂移）；异构域才按容量档取核。
    if valid == 0 || min_cap == max_cap {
        return Some(if hint == 1 { 0 } else { 1 });
    }
    Some(if want_max { max_cpu } else { min_cpu })
}

/// 剪除低效 OPP（Linux 6.12 `em_compute_costs` 剪枝律）：从最高 OPP 向下扫描，
/// 始终保留顶档 OPP；若任一较低档位的能效代价 `cost = power_mw * 1024 / capacity.max(1)`
/// 大于等于已保留更高档位的最小代价 `min_higher_cost`，说明更高算力档位反而更省电或等耗，
/// 严格支配该低档，遂将其剔除。返回的新 [`EmDomain`] 保持严格升序与尾槽零填充不变量。
pub fn prune_inefficient_opps(d: &EmDomain) -> EmDomain {
    let n = d.npoints.min(EM_POINTS_MAX);
    if n <= 1 {
        let mut out = EmDomain::EMPTY;
        out.cpu_mask = d.cpu_mask;
        if n == 1 {
            out.points[0] = d.points[0];
            out.npoints = 1;
        }
        return out;
    }

    let mut keep = [false; EM_POINTS_MAX];
    keep[n - 1] = true;
    let mut best_power = d.points[n - 1].power_mw as u64;
    let mut best_cap = d.points[n - 1].capacity.max(1) as u64;

    let mut i = n - 1;
    while i > 0 {
        i -= 1;
        let p = d.points[i].power_mw as u64;
        let c = d.points[i].capacity.max(1) as u64;
        // 精确有理交叉相乘 p/c < best_power/best_cap（无除法截断别名误差）。
        if (p as u128) * (best_cap as u128) < (best_power as u128) * (c as u128) {
            keep[i] = true;
            best_power = p;
            best_cap = c;
        }
    }

    let mut out = EmDomain::EMPTY;
    out.cpu_mask = d.cpu_mask;
    let mut out_idx = 0usize;
    let mut j = 0usize;
    while j < n {
        if keep[j] {
            out.points[out_idx] = d.points[j];
            out_idx += 1;
        }
        j += 1;
    }
    out.npoints = out_idx;
    out
}

/// 判断性能域集合是否对称：当且仅当所有非空域共享完全相同的 [`em_max_capacity_of`] 时返回 `true`。
#[inline]
pub fn is_symmetric_domains(domains: &[EmDomain]) -> bool {
    let mut ref_cap: Option<u32> = None;
    for d in domains {
        if d.npoints == 0 {
            continue;
        }
        let cap = em_max_capacity_of(d);
        match ref_cap {
            None => ref_cap = Some(cap),
            Some(c) if c != cap => return false,
            Some(_) => {}
        }
    }
    true
}

// ---------------------------------------------------------------------------
// util EWMA 窗口数学（自 sched/src/util.rs 单源迁此）
// ---------------------------------------------------------------------------

/// EWMA 平滑系数 α = 1/8（`>>`[`EWMA_ALPHA_SHIFT`] 移位实现——no_std 零
/// 浮点零除法；半衰期 ≈ 5.2 窗）。α 越大跟得越紧、噪声越大。
pub const EWMA_ALPHA_SHIFT: u32 = 3;

/// util 采样窗口频率（100Hz → ~10ms）。窗长 = 名义翻窗**下限**（防密集
/// tick——SLEEPQ deadline 醒等早 tick——过折叠）；实际采样跨度见
/// [`window_state`] 的 elapsed 分母注。
pub const UTIL_WINDOW_HZ: u64 = 100;

/// 窗长参考锚（QEMU virt 62.5MHz × 10ms = 625_000 VCT cycles）——仅文档
/// 值，频率**不硬编码**（`timer.rs` 头注纪律）：真窗长运行时按 CNTFRQ
/// 换算（`cntfrq / UTIL_WINDOW_HZ`——sched 侧 `util_window_vct`）。
pub const UTIL_WINDOW_VCT_REF: u64 = 625_000;

/// per-CPU 槽数（Wave 2BF 起升 16——同 `Topo::capacity` / `PER_CPU_RQ`
/// / `berry-balface::PERCPU_SLOTS` 定长口径；现役双核直索引零漂移）。
pub const UTIL_NR_CPU: usize = 32;

/// 翻窗资格三态（`util_tick_window` 判序单源）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinState {
    /// 首调/回绕：重开窗并**丢弃既往 accum**（半窗账无窗长可比——记进
    /// 首个整窗会虚高首样）。
    NewWindow,
    /// 未到期：零动作（窗长常量只做最短翻窗间隔——防密集 tick 过折叠）。
    NotDue,
    /// 到期折叠：`(本窗累计 cycles, 实际跨度 cycles)`——elapsed 分母用
    /// **实际 elapsed**（自上次翻窗）非名义窗长：tick 间隔 > 窗长
    /// （SLICE 100ms > 窗 10ms）时采样跨度 = 上次翻窗至今，占空比诚实；
    /// 深睡长 gap 后首窗 elapsed 摊大 → idle 自动稀释为低 util 样本。
    Fold { accum: u64, elapsed: u64 },
}

/// 翻窗资格判（见 [`WinState`]）。`start == 0` = 未开窗哨兵；`window`
/// = 名义窗长（`cntfrq / UTIL_WINDOW_HZ`，注入纯面——无时基依赖）。
///
/// 判序：`start == 0 || now < start`（首调/计数器回绕防御，正常不可达）
/// → `NewWindow` 优先于到期判——回绕窗不折叠（重开）。
#[inline]
pub fn window_state(start: u64, now: u64, window: u64, accum: u64) -> WinState {
    if start == 0 || now < start {
        return WinState::NewWindow;
    }
    let elapsed = now - start;
    if elapsed < window {
        return WinState::NotDue;
    }
    WinState::Fold { accum, elapsed }
}

/// 窗口折叠一步（`util_tick_window` 折叠数学单源）：返回新 EWMA。
///
/// - `util_raw = min(accum × 1024 / elapsed, 1024)`（u128 分子零溢出；
///   饱和钳位 1024 = 满格——超载账不破界）；
/// - `ewma' = ewma ± |util_raw - ewma| >> 3`（α = 1/8 移位零除法；差 <8
///   折叠 0——量化死区 ≤ 7/1024 ≈ 0.7%，对频率信号无害）。
///
/// 前置：`elapsed ≥ 1`（[`window_state`] 的 `Fold` 门保证 elapsed ≥
/// window ≥ 1——直传 0 = 除零 panic，调用序契约）。
#[inline]
pub fn ewma_fold(accum: u64, elapsed: u64, ewma: u32) -> u32 {
    let util_raw = ((accum as u128 * 1024) / (elapsed as u128)).min(1024) as u32;
    if util_raw >= ewma {
        ewma + ((util_raw - ewma) >> EWMA_ALPHA_SHIFT)
    } else {
        ewma - ((ewma - util_raw) >> EWMA_ALPHA_SHIFT)
    }
}

/// Q10 定点衰减表：`DECAY_7_8_Q10[k] = round(1024 * (7/8)^k)`（`k ∈ 0..64`）。
///
/// `k >= 64` 时 `(7/8)^64 ≈ 0.000194 < 1/1024`，定点残留为 0；表内纯整数常量，
/// no_std 零浮点、零循环查表即得。
pub const DECAY_7_8_Q10: [u32; 64] = [
    1024, 896, 784, 686, 600, 525, 460, 402,
     352, 308, 269, 236, 206, 180, 158, 138,
     121, 106,  93,  81,  71,  62,  54,  47,
      42,  36,  32,  28,  24,  21,  19,  16,
      14,  12,  11,  10,   8,   7,   6,   6,
       5,   4,   4,   3,   3,   3,   2,   2,
       2,   1,   1,   1,   1,   1,   1,   1,
       1,   1,   0,   0,   0,   0,   0,   0,
];

/// Tickless 多窗口几何衰减折叠（NEW-P0-3）：单次调用等价连续跨越
/// `steps = max(elapsed / window, 1)` 个采样窗的 `(7/8)^steps` 指数衰减，
/// 彻底闭合 tickless 深睡唤醒后仅折 1 步导致 EWMA 冻结在 `> 819`（EAS 失效）的缺口。
///
/// - `util_raw = min(accum * 1024 / max(elapsed, 1), 1024)`；
/// - `rem_q10 = if steps >= 64 { 0 } else { DECAY_7_8_Q10[steps] }`；
/// - `new_ewma = (ewma * rem_q10 + util_raw * (1024 - rem_q10)) / 1024`；
/// - 单步空闲（`steps == 1 && util_raw == 0 && 0 < ewma < 8`）至少衰减 1，
///   消除旧 `>> 3` 在 1..=7 处的永久量化死区。
#[inline]
pub fn ewma_fold_multi(accum: u64, elapsed: u64, window: u64, ewma: u32) -> u32 {
    let util_raw = ((accum as u128 * 1024) / (elapsed.max(1) as u128)).min(1024) as u32;
    let steps = if window == 0 {
        1
    } else {
        (elapsed / window).max(1)
    };
    let rem_q10 = if steps >= 64 {
        0
    } else {
        DECAY_7_8_Q10[steps as usize]
    };
    let mut new_ewma = (((ewma as u64) * (rem_q10 as u64))
        + ((util_raw as u64) * ((1024 - rem_q10) as u64)))
        / 1024;
    if steps == 1 && util_raw == 0 && ewma > 0 && ewma < 8 {
        new_ewma = new_ewma.min((ewma - 1) as u64);
    }
    new_ewma as u32
}

// ---------------------------------------------------------------------------
// overutilized 阈值律（§7 预研建议⑤「overutilized 回退」——Linux EAS 同名
// 机制的 BerryOS 最小面：任一核 util 超域最高容量 80% → 整个调度域 EAS
// 失效退化纯负载均衡。判据纯函数单源，sched 侧 overutilized() 消费。）
// ---------------------------------------------------------------------------

/// overutilized 判定阈值（0..=1024 尺度——80%）：1024 × 0.8 = 819.2 →
/// 819（整数截断；Linux `sched_capacity_margin` 的 80% 同款口径）。
pub const OVERUTIL_THRESHOLD: u32 = 819;

/// overutilized 判据（`overutilized` 核心比较单源）：`util > cap × 819 /
/// 1024`（严格大于——恰在阈值上不算，滞回带留 §7 裁决后续接）。
///
/// `cap` 传 `em_max_capacity(domain).max(1)`（EM 未注册 → capacity 0 钳
/// 1 → 阈值 0）时任何非零 util 即 over——保守侧正确：无能量模型则 EAS
/// 无据可依，本就该回退普通均衡。本函数收口 `max(1)` 钳位（调用侧直传
/// 原容量亦可——钳位单源在此）。
#[inline]
pub fn overutil_judgment(util: u32, cap: u32) -> bool {
    // u64 中间积：cap 域可达 u32::MAX（EM capacity 是 u32），u32 直乘
    // 819 会溢出 panic；cap ≤ 1024 的现役域与旧式 `cap*819/1024` 逐位
    // 一致（u64 域内同商）。
    (util as u64) > (cap.max(1) as u64 * OVERUTIL_THRESHOLD as u64) / 1024
}

// ---------------------------------------------------------------------------
// 表驱动钉板（host 测——sched 侧同款判据此前 host 不可达）
// ---------------------------------------------------------------------------

/// 同档可能挂载多个 fmax 不同的时钟域，层级绝对帽不足以表达按比例降频。
/// `absolute` 是非零来源取最小值的结果（无限制用 u32::MAX）。已注册的非零
/// 域至少保留 1 kHz，防止向下取整的 0 被解读成取消限频。
#[inline]
pub fn domain_ceiling_khz(fmax: u32, absolute: u32, factor_q10: u32) -> u32 {
    if fmax == 0 { return 0; }
    let scaled = ((u64::from(fmax) * u64::from(factor_q10.min(1024))) >> 10) as u32;
    scaled.max(1).min(absolute)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_ceiling_intersects_own_ratio_and_absolute_votes() {
        for (max, pressure, expected) in [
            (1_000_000, 512, 500_000), (2_000_000, 512, 1_000_000),
            (3_200_000, 768, 2_400_000), (0, 768, 0), (1, 256, 1),
            (u32::MAX, u32::MAX, u32::MAX), (u32::MAX, 512, 0x7fff_ffff),
        ] {
            for vote in [1, 400_000, 1_000_000, u32::MAX] {
                assert_eq!(domain_ceiling_khz(max, vote, pressure), expected.min(vote));
            }
        }
    }

    fn pt(freq: u32, power: u32, cap: u32) -> EmPoint {
        EmPoint { freq_khz: freq, power_mw: power, capacity: cap }
    }

    /// 严格升序的 `n` 点表（频率 100 MHz 起每点加 100 MHz，功耗与算力同步抬）：上限放大后
    /// 「恰满」「多一」两类样本按常量生成，不手数元素——上限再变测试不动。
    fn rising(n: usize) -> Vec<EmPoint> {
        (0..n).map(|i| pt(100_000 * (i as u32 + 1), (i as u32 + 1) * (i as u32 + 1), 100 * (i as u32 + 1))).collect()
    }

    /// 编译期构造器：真实点照抄、尾槽补零、点数自动数；与运行期装配对同一份点逐位相同
    ///（常量表与装配面不分叉）。
    #[test]
    fn em_from_points_pads_and_counts() {
        let three = [pt(250_000, 5, 400), pt(500_000, 15, 750), pt(1_000_000, 50, 1024)];
        let c = EmDomain::from_points(0b11, &three);
        assert_eq!(c.cpu_mask, 0b11);
        assert_eq!(c.npoints, 3);
        assert_eq!(&c.points[..3], &three);
        for (i, p) in c.points.iter().enumerate().skip(3) {
            assert_eq!(*p, EmPoint::ZERO, "尾槽 {i} 须零填充");
        }
        assert_eq!(c, em_domain_from(0b11, &three).expect("运行期装配须 Some"), "编译期与运行期装配须逐位相同");
        // 恰满上限：无尾槽。
        let full = rising(EM_POINTS_MAX);
        let cf = EmDomain::from_points(0b1, &full);
        assert_eq!(cf.npoints, EM_POINTS_MAX);
        assert_eq!(cf, em_domain_from(0b1, &full).expect("恰满须 Some"));
    }

    /// `from_points` 在运行期被调用时同样执法——与 `em_domain_from` 同一个判据。
    #[test]
    #[should_panic(expected = "频率须严格升序")]
    fn em_from_points_enforces_order_at_runtime() {
        let _ = EmDomain::from_points(0b11, &[pt(9, 1, 1), pt(5, 1, 1)]);
    }

    #[test]
    #[should_panic(expected = "点数须")]
    fn em_from_points_enforces_count_at_runtime() {
        let _ = EmDomain::from_points(0b11, &[]);
    }

    #[test]
    #[should_panic(expected = "cpu_mask 须非零")]
    fn em_from_points_enforces_mask_at_runtime() {
        let _ = EmDomain::from_points(0, &[pt(1, 1, 1)]);
    }

    /// EM 形状执法全表：受理面 × 拒收面（ktest EM-2 同款判据的 host 钉板）。
    #[test]
    fn em_shape_table() {
        let asc = [pt(300_000, 8, 500), pt(800_000, 30, 850)];
        let full = rising(EM_POINTS_MAX);
        let over = rising(EM_POINTS_MAX + 1);
        // 受理面：在册域 × 非零掩码 × 1..=上限点 × 严格升序。
        assert!(em_shape_ok(0, 0b11, &asc));
        assert!(em_shape_ok(1, 0b100, &asc));
        assert!(em_shape_ok(0, 1, &[pt(100_000, 1, 100)])); // 单点表
        assert!(em_shape_ok(EM_DOMAINS_MAX - 1, 0b11, &full)); // 恰满上限点（末域也受理——四簇各一域）
        // 每个在册域都受理（域数上限放大到 4 的正腿：大中小加大核四域全在册）。
        for d in 0..EM_DOMAINS_MAX {
            assert!(em_shape_ok(d, 0b11, &asc), "域 {d} 须在册");
        }
        assert_eq!(EM_DOMAINS_MAX, 4, "域数上限：大小核 2、大中小 3、四簇 4");
        assert!(EM_POINTS_MAX >= 16, "每域频点下限：上游设备树里一个簇最多的恰好十六个频点");
        // 拒收面：越界域（== 上限即越界）。
        assert!(!em_shape_ok(EM_DOMAINS_MAX, 0b11, &asc));
        assert!(!em_shape_ok(usize::MAX, 0b11, &asc));
        // 空点表 / 超上限。
        assert!(!em_shape_ok(0, 0b11, &[]));
        assert!(!em_shape_ok(0, 0b11, &over));
        // 零掩码。
        assert!(!em_shape_ok(0, 0, &asc));
        // 非严格升序：降序 / 等频。
        assert!(!em_shape_ok(0, 0b11, &[asc[1], asc[0]]));
        assert!(!em_shape_ok(0, 0b11, &[asc[0], asc[0]]));
    }

    /// 域装配：有效前缀 + 尾槽零填充 + npoints 不变量 + 与形状判据一致。
    #[test]
    fn em_assemble() {
        let asc = [pt(300_000, 8, 500), pt(800_000, 30, 850)];
        let d = em_domain_from(0b100, &asc).expect("两点升序表装配须 Some");
        assert_eq!(d.cpu_mask, 0b100);
        assert_eq!(d.npoints, 2);
        assert_eq!(&d.points[..2], &asc);
        assert_eq!(d.points[2], EmPoint::ZERO, "尾槽须零填充");
        assert_eq!(d.points[3], EmPoint::ZERO, "尾槽须零填充");
        // 恰满表：无尾槽（npoints == EM_POINTS_MAX）。
        let full = rising(EM_POINTS_MAX);
        let d4 = em_domain_from(0b1, &full).expect("恰满上限点须 Some");
        assert_eq!(d4.npoints, EM_POINTS_MAX);
        // 不满的表尾槽全零（上限放大后尾槽更多——逐槽核到末）。
        for (i, p) in d.points.iter().enumerate().skip(d.npoints) {
            assert_eq!(*p, EmPoint::ZERO, "尾槽 {i} 须零填充");
        }
        // 拒收 → None（零装配）：空表 / 超长 / 非升序 / 零掩码。
        assert!(em_domain_from(0b11, &[]).is_none());
        let over = rising(EM_POINTS_MAX + 1);
        assert!(em_domain_from(0b11, &over).is_none());
        assert!(em_domain_from(0b11, &[pt(5, 1, 1), pt(5, 1, 1)]).is_none());
        assert!(em_domain_from(0b11, &[pt(9, 1, 1), pt(5, 1, 1)]).is_none());
        assert!(em_domain_from(0, &asc).is_none());
        // 形状执法与装配判据一致性：在册域 + 非零掩码下两判据同真同假
        //（表体判据单源的对拍面——points_ok 芯共用，此测防未来分叉）。
        let tables: [&[EmPoint]; 6] = [
            &[],
            &asc,
            &over,
            &[asc[1], asc[0]],
            &[asc[0], asc[0]],
            &full,
        ];
        for t in tables {
            assert_eq!(
                em_shape_ok(0, 0b11, t),
                em_domain_from(0b11, t).is_some(),
                "形状判据与装配判据须一致（表 {t:?}）"
            );
        }
    }

    /// AI 放置 hint → 域档 prev_cpu 映射：little/big 语义按域容量序，
    /// 不再钉死 CPU0/CPU1。
    #[test]
    fn hint_prev_cpu_domain_tier_mapping() {
        let little = EmDomain::from_points(0b0011, &[pt(250_000, 5, 462)]);
        let big = EmDomain::from_points(0b1100, &[pt(1_000_000, 50, 1024)]);
        // little 域最低在线成员 = CPU0；big 域最低在线成员 = CPU2。
        assert_eq!(hint_prev_cpu(&[little, big], 4, 1), Some(0));
        assert_eq!(hint_prev_cpu(&[little, big], 4, 2), Some(2));
        // 顺序无关：域表倒排仍按容量判档。
        assert_eq!(hint_prev_cpu(&[big, little], 4, 1), Some(0));
        assert_eq!(hint_prev_cpu(&[big, little], 4, 2), Some(2));
        // 单域对称回退：hint=1 → 0、hint=2 → 1（旧值零漂移）。
        assert_eq!(hint_prev_cpu(&[little], 2, 1), Some(0));
        assert_eq!(hint_prev_cpu(&[little], 2, 2), Some(1));
        // 无域数据回退：同旧值。
        assert_eq!(hint_prev_cpu(&[], 2, 1), Some(0));
        assert_eq!(hint_prev_cpu(&[], 2, 2), Some(1));
        // 词汇执法：0 / 越域值 → None。
        assert_eq!(hint_prev_cpu(&[little, big], 4, 0), None);
        assert_eq!(hint_prev_cpu(&[little, big], 4, 3), None);
        // 纯离线域（在线掩码交集为零）不参与；全离线时回退旧值。
        let offline = EmDomain::from_points(0b1000, &[pt(1_000_000, 50, 1024)]);
        assert_eq!(hint_prev_cpu(&[offline], 2, 2), Some(1));
    }

    /// 极值读面：升序不变量下的首尾投影 + 空域防御 + 容量/功耗可倒挂。
    #[test]
    fn em_extremes() {
        // QEMU virt 默认表形状（ktest EM-1 同款锚）。
        let qemu = em_domain_from(
            0b11,
            &[
                pt(250_000, 5, 400),
                pt(500_000, 15, 750),
                pt(1_000_000, 50, 1024),
            ],
        )
        .unwrap();
        assert_eq!(em_max_capacity_of(&qemu), 1024);
        assert_eq!(em_min_power_of(&qemu), 5);
        // 容量/功耗不要求单调——只有频率单调是形状不变量（构造倒挂表：
        // 最低频点反而容量高/功耗高——读面仍按首尾投影，不重排）。
        let mixed = em_domain_from(0b1, &[pt(100_000, 50, 850), pt(1_000_000, 5, 400)])
            .unwrap();
        assert_eq!(em_max_capacity_of(&mixed), 400, "尾点（最高频）容量");
        assert_eq!(em_min_power_of(&mixed), 50, "首点（最低频）功耗");
        // 空域 → 0（未注册读面防御）。
        assert_eq!(em_max_capacity_of(&EmDomain::EMPTY), 0);
        assert_eq!(em_min_power_of(&EmDomain::EMPTY), 0);
    }

    /// 翻窗资格三态：首调开窗 / 回绕防御 / 未到期 / 到期折叠（ktest
    /// UTIL-1 判序的 host 钉板）。
    #[test]
    fn window_states() {
        let w = UTIL_WINDOW_VCT_REF; // 625_000
        // 未开窗（start==0 哨兵）→ 新窗（丢既往 accum）。
        assert_eq!(window_state(0, 1_000, w, 999), WinState::NewWindow);
        assert_eq!(window_state(0, 0, w, 0), WinState::NewWindow);
        // 回绕防御（now < start，正常不可达）→ 重开。
        assert_eq!(window_state(1_000, 999, w, 5), WinState::NewWindow);
        assert_eq!(window_state(1_000, 0, w, 5), WinState::NewWindow);
        assert_eq!(window_state(5_000, 4_999, w, 100), WinState::NewWindow);
        // 未到期：elapsed < w（半窗 / 恰差一）。
        assert_eq!(window_state(1_000, 1_000 + w - 1, w, 7), WinState::NotDue);
        assert_eq!(window_state(1_000, 1_000 + w / 2, w, w / 2), WinState::NotDue);
        // 到期边界：elapsed == w 恰折叠（≥ 含等）。
        assert_eq!(
            window_state(1_000, 1_000 + w, w, w / 2),
            WinState::Fold { accum: w / 2, elapsed: w }
        );
        // 超窗（tick 间隔 > 窗长——SLICE 100ms > 窗 10ms 常态）：elapsed
        // = 实际跨度 10w（占空比诚实——分母非名义窗长）。
        assert_eq!(
            window_state(1_000, 1_000 + 10 * w, w, w),
            WinState::Fold { accum: w, elapsed: 10 * w }
        );
    }

    /// EWMA 折叠律：首折/收敛/衰减/死区/饱和钳位（ktest UTIL-2..6 同款
    /// 数值对拍——sched 侧判据的 host 钉板）。
    #[test]
    fn ewma_folding() {
        let w = UTIL_WINDOW_VCT_REF;
        // 满载首折：accum=elapsed → raw=1024 → 0 + 1024>>3 = 128。
        assert_eq!(ewma_fold(w, w, 0), 128);
        // 半载首折：raw=512 → 512>>3 = 64。
        assert_eq!(ewma_fold(w / 2, w, 0), 64);
        // idle 空窗：raw=0 → 64 - 64>>3 = 56（负差分支减法同式）。
        assert_eq!(ewma_fold(0, w, 64), 56);
        // 饱和钳位：巨量 accum 不破 1024（钳后同满载首折）。
        assert_eq!(ewma_fold(w.saturating_mul(1 << 40), w, 0), 128);
        // 满载收敛链：ewma_{n+1} = ewma_n + (1024-ewma_n)>>3 逐位精确
        //（ktest UTIL-3 8 窗 + OU 前置 12 折至 815 同款锚）。
        let mut e = 0u32;
        for i in 1..=12u32 {
            e = ewma_fold(w, w, e);
            assert!(e < 1024, "满载收敛链恒 <1024（第 {i} 折 {e}）");
        }
        assert_eq!(e, 815, "12 折满载须至 815（< 819.2 = 80%）");
        // 量化死区（差 <8 折 0）：elapsed=1024 纯数学面（raw = accum
        // 恰整除）——823-820=3>>3=0 不动；828-820=8>>3=1 前进；
        // 817-820=负差 3>>3=0 不动。
        assert_eq!(ewma_fold(823, 1024, 820), 820);
        assert_eq!(ewma_fold(828, 1024, 820), 821);
        assert_eq!(ewma_fold(817, 1024, 820), 820);
        // u128 分子防御：accum=u64::MAX 不 panic（积 2^74 域内）。
        assert_eq!(ewma_fold(u64::MAX, 1, 0), 128); // 钳位后同满载
        // ewma 恰 1024 满格：raw=1024 → 差 0 → 不动（顶稳定）。
        assert_eq!(ewma_fold(w, w, 1024), 1024);
    }

    /// overutilized 阈值律：80% 边界两侧 + EM 缺席回退 + 域容量缩放
    ///（ktest OU-1/OU-2 同款锚的 host 钉板）。
    #[test]
    fn overutil_law() {
        // 域最高容量 1024（QEMU 默认）→ 阈值 819：819 不判 / 820 判。
        assert!(!overutil_judgment(0, 1024));
        assert!(!overutil_judgment(819, 1024), "== 阈值不判（严格 >）");
        assert!(overutil_judgment(820, 1024), "820 > 819 首越阈");
        assert!(overutil_judgment(1024, 1024), "满格必判");
        // EM 缺席（cap=0 → 钳 1 → 阈值 0）：任何非零 util 即 over——保守
        // 回退正确（无 EM 则 EAS 无据可依，本就该回退普通均衡）。
        assert!(!overutil_judgment(0, 0));
        assert!(overutil_judgment(1, 0));
        // 域容量缩放：cap=850 → 阈值 850×819/1024 = 679（整除截断）。
        assert!(!overutil_judgment(679, 850), "== 缩放阈值不判");
        assert!(overutil_judgment(680, 850), "> 缩放阈值判");
        // cap 极值：u32::MAX 乘法不溢出（u32 域内 819×u32::MAX/1024）。
        assert!(!overutil_judgment(u32::MAX / 2, u32::MAX));
        // 严格 > 语义全域抽查：judgment(u, 1024) == (u > 819)。
        for u in [0u32, 1, 100, 511, 512, 700, 818, 819, 820, 1000, 1023, 1024] {
            assert_eq!(overutil_judgment(u, 1024), u > 819, "u={u}");
        }
    }

    /// Q10 衰减表不变式：边界锚点 + 单调非递增 + 精确对齐 round(1024*(7/8)^k)。
    #[test]
    fn decay_table_invariants() {
        assert_eq!(DECAY_7_8_Q10[0], 1024);
        assert_eq!(DECAY_7_8_Q10[1], 896);
        assert_eq!(DECAY_7_8_Q10[2], 784);
        assert_eq!(DECAY_7_8_Q10[3], 686);
        assert_eq!(DECAY_7_8_Q10[10], 269);
        assert_eq!(DECAY_7_8_Q10[63], 0);
        for k in 1..64 {
            assert!(
                DECAY_7_8_Q10[k] <= DECAY_7_8_Q10[k - 1],
                "衰减表须单调非递增（k={k}）"
            );
        }
    }

    /// NEW-P0-3：ewma_fold_multi 单步一致性 + 零量化死区 + 10 窗睡眠衰减 +
    /// 64+ 窗深睡归零 + 100% 满载收敛至 1024。
    #[test]
    fn ewma_fold_multi_law() {
        let w = UTIL_WINDOW_VCT_REF; // 625_000

        // 1. 单步一致性（满载 12 折收敛链、半载、整除空闲、超载钳位、819/820 边界）。
        assert_eq!(ewma_fold_multi(w, w, w, 0), ewma_fold(w, w, 0));
        assert_eq!(ewma_fold_multi(w / 2, w, w, 0), ewma_fold(w / 2, w, 0));
        assert_eq!(ewma_fold_multi(0, w, w, 64), ewma_fold(0, w, 64));
        assert_eq!(
            ewma_fold_multi(w.saturating_mul(1 << 40), w, w, 0),
            ewma_fold(w.saturating_mul(1 << 40), w, 0)
        );
        let mut e_single = 0u32;
        let mut e_multi = 0u32;
        for i in 1..=12u32 {
            e_single = ewma_fold(w, w, e_single);
            e_multi = ewma_fold_multi(w, w, w, e_multi);
            assert_eq!(e_multi, e_single, "单步满载第 {i} 折须与 ewma_fold 一致");
        }
        assert_eq!(e_multi, 815);
        // 815 -> 819 -> 820 精调一致性（ktest OU 边界锚）。
        assert_eq!(ewma_fold_multi(847, 1024, 1024, 815), 819);
        assert_eq!(ewma_fold_multi(827, 1024, 1024, 819), 820);
        // 防御边界：window == 0 按单步；elapsed == 0 钳 1 不除零。
        assert_eq!(ewma_fold_multi(w, w, 0, 0), 128);
        assert_eq!(ewma_fold_multi(0, 0, w, 64), 56);
        assert_eq!(ewma_fold_multi(u64::MAX, 1, w, 0), 128);

        // 2. 单步空闲零死区：1..=7 逐次严格减 1 至 0（不再卡死在 7）。
        let mut d = 7u32;
        for expected in (0..7u32).rev() {
            d = ewma_fold_multi(0, w, w, d);
            assert_eq!(d, expected, "单步空闲须无死区递减至 {expected}");
        }
        assert_eq!(ewma_fold_multi(0, w, w, 0), 0);

        // 3. 10 窗睡眠（accum=0, elapsed=10w）：从 1024 一步衰减至 269，远低于
        //    OVERUTIL_THRESHOLD (819)，EAS 绝不永久停摆。
        let after_10w = ewma_fold_multi(0, 10 * w, w, 1024);
        assert_eq!(after_10w, 269);
        assert!(
            after_10w < OVERUTIL_THRESHOLD / 2,
            "10 窗睡眠须远低于 overutil 阈值（实得 {after_10w} vs 819）"
        );
        assert!(!overutil_judgment(after_10w, 1024));

        // 4. 64+ 窗深睡（accum=0）：从 1024 一步精确归 0。
        assert_eq!(ewma_fold_multi(0, 64 * w, w, 1024), 0);
        assert_eq!(ewma_fold_multi(0, 1000 * w, w, 1024), 0);
        assert_eq!(ewma_fold_multi(0, u64::MAX, w, 1024), 0);

        // 5. 100% 满载收敛至 1024：64+ 窗满载直达 1024；多窗连续满载单调趋近；
        //    1024 为不动点。
        assert_eq!(ewma_fold_multi(64 * w, 64 * w, w, 0), 1024);
        assert_eq!(ewma_fold_multi(128 * w, 128 * w, w, 0), 1024);
        let mut busy = 0u32;
        for _ in 0..8 {
            let next = ewma_fold_multi(10 * w, 10 * w, w, busy);
            assert!(next >= busy);
            busy = next;
        }
        assert!(busy >= 1023, "多窗满载须快速收敛至顶（实得 {busy}）");
        for k in [1u64, 2, 10, 64, 100] {
            assert_eq!(
                ewma_fold_multi(k * w, k * w, w, 1024),
                1024,
                "1024 满载须为不动点（k={k}）"
            );
        }

        // 6. 半载多窗：10 窗 50% 占空比从 0 升至 (512 * (1024 - 269)) / 1024 = 377。
        assert_eq!(ewma_fold_multi(5 * w, 10 * w, w, 0), 377);
    }

    /// v2.0 常量、层级序与扩展功耗元数据不变量。
    #[test]
    fn v2_tier_and_power_ext_invariants() {
        assert_eq!(MAX_CPUS_V2, 32);
        assert_eq!(EM_TIERS_MAX, 4);
        assert!(ClusterTier::Little < ClusterTier::Mid);
        assert!(ClusterTier::Mid < ClusterTier::Big);
        assert!(ClusterTier::Big < ClusterTier::Prime);
        assert_eq!(ClusterTier::Little as u8, 0);
        assert_eq!(ClusterTier::Prime as u8, 3);
        let z = ClusterPowerExt::ZERO;
        assert_eq!(z.tier, ClusterTier::Little);
        assert_eq!(z.cache_domain, 0);
        assert_eq!(z.opp_domain, 0);
        assert_eq!(z.static_mw_per_cpu, 0);
        assert_eq!(z.idle_wake_uj, 0);
        assert_eq!(z.cluster_rail_wake_uj, 0);
        assert_eq!(z.dsu_mw_step, 0);
        // K2 刀 f：缺席（ZERO）与显式 Little 由 tier_explicit 区分；with_tier 只置层级位。
        assert!(!z.tier_explicit, "ZERO 须是缺席态（tier 不被采信）");
        let little = ClusterPowerExt::with_tier(ClusterTier::Little);
        assert!(little.tier_explicit && little.tier == ClusterTier::Little);
        assert_eq!(little.static_mw_per_cpu, 0);
        assert_ne!(little, ClusterPowerExt::ZERO, "显式 Little 不得再等于缺席");
        assert!(ClusterPowerExt::with_tier(ClusterTier::Prime).tier_explicit);
    }

    /// Linux 6.12 `em_compute_costs` 低效 OPP 剪枝：剔除被高档支配的低效/等耗档，
    /// 始终保留顶档，且能效严格递升的良性表原样保留。
    #[test]
    fn prune_inefficient_opps_law() {
        // 1. 良性递升表（cost: 12 < 20 < 50）：剪枝后完全不变。
        let efficient = em_domain_from(
            0b11,
            &[
                pt(250_000, 5, 400),
                pt(500_000, 15, 750),
                pt(1_000_000, 50, 1024),
            ],
        )
        .unwrap();
        assert_eq!(prune_inefficient_opps(&efficient), efficient);

        // 2. 含低效低频档与低效中频档的表：
        //    pt0: cost = 100*1024/100 = 1024 (>= 614 → 剪)
        //    pt1: cost = 120*1024/200 = 614  (< 819  → 留)
        //    pt2: cost = 300*1024/300 = 1024 (>= 819 → 剪)
        //    pt3: cost = 320*1024/400 = 819  (< 1228 → 留)
        //    pt4: cost = 600*1024/500 = 1228 (顶档   → 必留)
        let noisy = em_domain_from(
            0b1111,
            &[
                pt(200_000, 100, 100),
                pt(400_000, 120, 200),
                pt(600_000, 300, 300),
                pt(800_000, 320, 400),
                pt(1_000_000, 600, 500),
            ],
        )
        .unwrap();
        let pruned = prune_inefficient_opps(&noisy);
        assert_eq!(pruned.cpu_mask, 0b1111);
        assert_eq!(pruned.npoints, 3);
        assert_eq!(
            &pruned.points[..3],
            &[pt(400_000, 120, 200), pt(800_000, 320, 400), pt(1_000_000, 600, 500)]
        );
        for i in pruned.npoints..EM_POINTS_MAX {
            assert_eq!(pruned.points[i], EmPoint::ZERO, "尾槽 {i} 须保持零填充");
        }
        // 幂等性：再次剪枝结果不变。
        assert_eq!(prune_inefficient_opps(&pruned), pruned);

        // 3. 等 cost 低档也须被剪（>= 语义），顶档即使 cost 更低亦必须保留。
        let eq_cost = em_domain_from(
            0b1,
            &[
                pt(300_000, 100, 200), // cost 512 == pt1 → 剪
                pt(600_000, 200, 400), // cost 512 >= 409 → 剪
                pt(900_000, 320, 800), // cost 409 (顶档) → 必留
            ],
        )
        .unwrap();
        let pruned_eq = prune_inefficient_opps(&eq_cost);
        assert_eq!(pruned_eq.npoints, 1);
        assert_eq!(pruned_eq.points[0], pt(900_000, 320, 800));
        assert_eq!(em_max_capacity_of(&pruned_eq), 800);

        // 4. 空域与单点域边界防御。
        assert_eq!(prune_inefficient_opps(&EmDomain::EMPTY), EmDomain::EMPTY);
        let single = em_domain_from(0b10, &[pt(500_000, 25, 512)]).unwrap();
        assert_eq!(prune_inefficient_opps(&single), single);
    }

    /// 对称域判定：全非空域最高容量相同为真，任一不同为假，忽略空域。
    #[test]
    fn is_symmetric_domains_law() {
        let d_1024_a = em_domain_from(0b0011, &[pt(500_000, 15, 512), pt(1_000_000, 50, 1024)]).unwrap();
        let d_1024_b = em_domain_from(0b1100, &[pt(600_000, 20, 600), pt(1_200_000, 60, 1024)]).unwrap();
        let d_512 = em_domain_from(0b0011, &[pt(300_000, 5, 256), pt(800_000, 20, 512)]).unwrap();

        assert!(is_symmetric_domains(&[]));
        assert!(is_symmetric_domains(&[EmDomain::EMPTY, EmDomain::EMPTY]));
        assert!(is_symmetric_domains(&[d_1024_a]));
        assert!(is_symmetric_domains(&[d_1024_a, d_1024_b]));
        assert!(is_symmetric_domains(&[d_1024_a, EmDomain::EMPTY, d_1024_b]));
        assert!(!is_symmetric_domains(&[d_512, d_1024_b]));
        assert!(!is_symmetric_domains(&[EmDomain::EMPTY, d_512, d_1024_a]));
    }
}
