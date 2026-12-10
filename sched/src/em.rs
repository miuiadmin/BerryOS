//! EM（Energy Model）能量模型表——**只落形状，不落算法**（v1.3
//! `调点调度-v1.3.md` §7 预研建议②：EM 表落形状不落算法；ADR #53
//! 「砍实现不砍协议位」纪律的调度面同款——形状在，算法可换可废）。
//!
//! 形状 = 每性能域（= 同频簇）一张 {freq, power, capacity} 升序点表
//! （Linux EM 同口径：freq kHz / power mW / capacity 与
//! [`crate::runqueue::Topo::capacity`] 同尺度、1024 = 域内最高频点满格）。
//! 算法（compute_energy/FEuC 选核公式）**不落仓库**——留 M2/真机
//! （§7 kill criteria 退路）。overutilized 阈值/簇 util 聚合是后续消费者，
//! 本模块只做数据结构 + 注册/查询。
//!
//! 数据源 v1.3 = boot/ktest 期手动注册（真机 DT/OPP 解析后由 boot 调
//! [`em_register`] 换注——填充路径今日即明日）；QEMU virt 默认表 =
//! [`em_register_qemu_virt`]（单域 CPU0-1 三点）。
//!
//! 并发纪律（同 [`crate::band::BANDS`]）：`static mut` 写面只经 `&raw
//! mut`/`&raw const` 裸指针（不立引用）；注册 = boot/ktest 期单写者
//! （boot DAIF 屏蔽窗内、IRQ 未开），读面发布序收口——先写表、后置
//! `EM_VALID`（Release），读者 Acquire 载入真值后才见表。表已入册
//! `tools/writable_globals.txt`（scheduler 组）。
//!
//! W3-Q14：表形状（`EmPoint`/`EmDomain`/常量）与拒收判据/装配/极值律
//! 单源已迁 `berry-emface`（host 可测钉板）；本模块保留全局表存储 +
//! 发布序机械，判定面消费 emface 纯函数（零第二实现——`PI_MAX_HOPS`
//! 迁 `berry-piface` 同款纪律）。

use berry_hal_aarch64 as hal;
use core::sync::atomic::{AtomicBool, AtomicU8, Ordering};

// ---- 形状数据结构 + 判定律（单源 = berry-emface；此处 re-export 供
// kernel/ktest 既有消费面零改动）----

pub use berry_emface::{
    em_domain_from, em_max_capacity_of, em_min_power_of, em_shape_ok, ClusterPowerExt,
    ClusterTier, EmDomain, EmPoint, EM_DOMAINS_MAX, EM_POINTS_MAX,
};

/// 全局 EM 注册表（域点表 + 伴生扩展物理功耗元数据合一，复用既有 `EM_TABLE`
/// 单一 `static mut` 符号，不新增 `writable_globals.txt` 条目，且同受
/// [`EM_VALID`] Release/Acquire 发布序保护）。
struct EmRegistry {
    domains: [EmDomain; EM_DOMAINS_MAX],
    ext: [ClusterPowerExt; EM_DOMAINS_MAX],
}

/// 全局 EM 表。G0 单核静态例外——同 `band.rs::BANDS` 纪律：写面只经
/// `&raw mut` 裸指针（不立引用），注册点在 boot DAIF 屏蔽/ktest 窗内
/// 单写者；表已入册 `tools/writable_globals.txt`（scheduler 组）。
static mut EM_TABLE: EmRegistry = EmRegistry {
    domains: [const { EmDomain::EMPTY }; EM_DOMAINS_MAX],
    ext: [const { ClusterPowerExt::ZERO }; EM_DOMAINS_MAX],
};

/// 域有效位（发布序：先写表后置 Release true——读者不见半表）。
static EM_VALID: [AtomicBool; EM_DOMAINS_MAX] = [const { AtomicBool::new(false) }; EM_DOMAINS_MAX];

/// 全局调度情景模式（`0=UltraSaver`, `1=Balanced`, `2=Performance`, `3=Gaming`；
/// 缺省 `1=Balanced`）。纯原子静态，无 `static mut` 增量。
static SCHED_MODE: AtomicU8 = AtomicU8::new(1);

/// 设置全局调度情景模式（`UltraSaver` / `Balanced` / `Performance` / `Gaming`）。
pub fn set_sched_mode(mode: berry_em::SchedProfileMode) {
    let raw = match mode {
        berry_em::SchedProfileMode::UltraSaver => 0,
        berry_em::SchedProfileMode::Balanced => 1,
        berry_em::SchedProfileMode::Performance => 2,
        berry_em::SchedProfileMode::Gaming => 3,
    };
    SCHED_MODE.store(raw, Ordering::Relaxed);
}

/// 读取全局调度情景模式（缺省 [`berry_em::SchedProfileMode::Balanced`]）。
pub fn sched_mode() -> berry_em::SchedProfileMode {
    match SCHED_MODE.load(Ordering::Relaxed) {
        0 => berry_em::SchedProfileMode::UltraSaver,
        2 => berry_em::SchedProfileMode::Performance,
        3 => berry_em::SchedProfileMode::Gaming,
        _ => berry_em::SchedProfileMode::Balanced,
    }
}

/// 注册/重注册某域 EM 表与伴生扩展物理功耗元数据（boot/ktest 期单写者）。
/// 形状护栏与 [`em_register`] 同源：拒收零写入；受理时先写域表与扩展表，
/// 再以 `EM_VALID[domain]` Release 发布。
pub fn em_register_with_ext(
    domain: usize,
    cpu_mask: u32,
    points: &[EmPoint],
    ext: ClusterPowerExt,
) -> bool {
    if !em_shape_ok(domain, cpu_mask, points) {
        return false; // 形状拒收：零写入（判据单源 berry-emface）
    }
    let d = match em_domain_from(cpu_mask, points) {
        Some(d) => d,
        None => return false, // 不可达（em_shape_ok 已含同判据）；防御收口
    };
    // Wave 2I 加固：重注册已有域前先 Release 下线 `EM_VALID[domain]` 并插入写栅栏，
    // 防止并发读者在表改写窗内见到半新半旧的 `EmDomain` / `ClusterPowerExt` 对。
    EM_VALID[domain].store(false, Ordering::Release);
    core::sync::atomic::fence(Ordering::Release);
    // SAFETY: boot/ktest 期 IRQ 屏蔽窗内单写者（同 BANDS 契约）；裸指针
    // 写不立引用。拒收路径已全 early-return，此处必为受理写。
    unsafe {
        let reg = &raw mut EM_TABLE;
        (*reg).domains[domain] = d;
        (*reg).ext[domain] = ext;
    }
    EM_VALID[domain].store(true, Ordering::Release); // 发布：表先于位可见
    true
}

/// 注册/重注册某域 EM 表（boot/ktest 期单写者；真机 DT 解析后调用——
/// v1.3 只手动注册）。形状护栏（非算法）：域号在册、点数 1..=上限、
/// cpu_mask 非零、频率严格升序（表不变量入口收口）——判据单源
/// `berry_emface::em_shape_ok`/`em_domain_from`。**拒收不动已注册
/// 内容**（失败路径零写入——已 valid 的域保持旧表）。重注册 = 整表
/// 覆盖（真机换占位表同通路）。返回是否受理。
pub fn em_register(domain: usize, cpu_mask: u32, points: &[EmPoint]) -> bool {
    em_register_with_ext(domain, cpu_mask, points, ClusterPowerExt::ZERO)
}

/// 域是否已注册有效 EM 表（Acquire 载入——true 保证表内容已同步可见）。
pub fn em_valid(domain: usize) -> bool {
    domain < EM_DOMAINS_MAX && EM_VALID[domain].load(Ordering::Acquire)
}

/// 拷出某域 EM 表快照（ktest/消费者观测面；未注册/越界 → None）。
pub fn em_domain(domain: usize) -> Option<EmDomain> {
    if !em_valid(domain) {
        return None;
    }
    // SAFETY: 只读拷出（Copy 整取）；valid Acquire 已同步注册写，且写者
    // 只在 boot 屏蔽窗内（读窗内无重注册踩踏——同 policy.rs SNAPS 读纪律）。
    Some(unsafe { (*(&raw const EM_TABLE)).domains[domain] })
}

/// 拷出某域伴生扩展物理功耗元数据快照（未注册/越界 → None）。
pub fn em_domain_ext(domain: usize) -> Option<ClusterPowerExt> {
    if !em_valid(domain) {
        return None;
    }
    // SAFETY: 同 [`em_domain`]：valid Acquire 已同步注册写，Copy 整取。
    Some(unsafe { (*(&raw const EM_TABLE)).ext[domain] })
}

/// 按域最高容量推断能效层级（`ClusterPowerExt::ZERO` 时的物理算力回退启发式）：
/// `<= 400 -> Little(0)`，`<= 700 -> Mid(1)`，`<= 920 -> Big(2)`，其余 `Prime(3)`。
#[inline]
pub const fn tier_from_max_cap(max_cap: u32) -> u32 {
    if max_cap <= 400 {
        ClusterTier::Little as u32
    } else if max_cap <= 700 {
        ClusterTier::Mid as u32
    } else if max_cap <= 920 {
        ClusterTier::Big as u32
    } else {
        ClusterTier::Prime as u32
    }
}

/// 判断已注册的性能域集合是否对称（Wave 2I 零栈拷贝优化，语义与
/// `berry_em::is_symmetric_domains` 逐位等价：未注册或全部有效域最高容量相等返回 `true`）。
pub fn em_is_symmetric() -> bool {
    let mut ref_cap: Option<u32> = None;
    for d in 0..EM_DOMAINS_MAX {
        if !em_valid(d) {
            continue;
        }
        // SAFETY: `em_valid(d)` Acquire 已同步注册写；仅经裸指针读标量字段，零整表栈拷贝。
        let (npoints, max_cap) = unsafe {
            let reg = &raw const EM_TABLE;
            let dom_ptr = &raw const (*reg).domains[d];
            let n = (&raw const (*dom_ptr).npoints).read().min(EM_POINTS_MAX);
            let cap = if n > 0 {
                (&raw const (*dom_ptr).points[n - 1].capacity).read()
            } else {
                0
            };
            (n, cap)
        };
        if npoints == 0 {
            continue;
        }
        match ref_cap {
            None => ref_cap = Some(max_cap),
            Some(c) if c != max_cap => return false,
            Some(_) => {}
        }
    }
    true
}

/// 仅针对在线 CPU 集合 `0..nr_cpus` 判断已注册性能域是否对称（零栈拷贝）：
///
/// 仅扫描 `cpu_mask` 与在线掩码（32 核全域 = `0xFFFF_FFFF`，更少核按位截取）
/// 相交的有效域，自动忽略 `ktest::EM`（`1 << 31`）与 `ktest::OVERUTIL`
/// （`0b100`）在双核 QEMU 上遗留的死掩码域，确保 `em_is_symmetric_online(2)`
/// 在双核 QEMU ktest 后恒保持 `true`。
pub fn em_is_symmetric_online(nr_cpus: usize) -> bool {
    let online_mask = if nr_cpus >= 32 {
        0xFFFF_FFFF
    } else {
        (1u32 << nr_cpus) - 1
    };
    let mut ref_cap: Option<u32> = None;
    for d in 0..EM_DOMAINS_MAX {
        if !em_valid(d) {
            continue;
        }
        // SAFETY: `em_valid(d)` Acquire 载入已同步注册写；仅经裸指针读标量字段，
        // 不立 `static mut` 引用，无整表栈拷贝。
        let (cpu_mask, npoints, max_cap) = unsafe {
            let reg = &raw const EM_TABLE;
            let dom_ptr = &raw const (*reg).domains[d];
            let cpu_mask = (&raw const (*dom_ptr).cpu_mask).read();
            let n = (&raw const (*dom_ptr).npoints).read().min(EM_POINTS_MAX);
            let cap = if n > 0 {
                (&raw const (*dom_ptr).points[n - 1].capacity).read()
            } else {
                0
            };
            (cpu_mask, n, cap)
        };
        if npoints == 0 || (cpu_mask & online_mask) == 0 {
            continue;
        }
        match ref_cap {
            None => ref_cap = Some(max_cap),
            Some(c) if c != max_cap => return false,
            Some(_) => {}
        }
    }
    true
}

/// 按域下标轻量级查询域摘要 `(cpu_mask, max_freq_khz, max_cap, tier_hint)`（零整表栈拷贝）。
/// 若注册了非零 [`ClusterPowerExt`] 则 `tier_hint = ext.tier as u32`；否则按 [`tier_from_max_cap`]
/// 物理算力启发式回退。未注册或越界返回 `None`。
pub fn em_domain_summary_by_idx(domain: usize) -> Option<(u32, u32, u32, u32)> {
    if !em_valid(domain) {
        return None;
    }
    // SAFETY: `em_valid(domain)` Acquire 载入已同步注册写；仅经裸指针读标量/元数据字段，
    // 不立 `static mut` 引用，无 `EmDomain` 整表栈拷贝。
    let (cpu_mask, max_freq_khz, max_cap, ext) = unsafe {
        let reg = &raw const EM_TABLE;
        let dom_ptr = &raw const (*reg).domains[domain];
        let cpu_mask = (&raw const (*dom_ptr).cpu_mask).read();
        let n = (&raw const (*dom_ptr).npoints).read().min(EM_POINTS_MAX);
        let (fmax, cmax) = if n > 0 {
            let pt = (&raw const (*dom_ptr).points[n - 1]).read();
            (pt.freq_khz, pt.capacity)
        } else {
            (0, 0)
        };
        let ext = (&raw const (*reg).ext[domain]).read();
        (cpu_mask, fmax, cmax, ext)
    };
    let tier_hint = if ext != ClusterPowerExt::ZERO {
        ext.tier as u32
    } else {
        tier_from_max_cap(max_cap)
    };
    Some((cpu_mask, max_freq_khz, max_cap, tier_hint))
}

/// 按逻辑 CPU 号轻量级查询所属 EM 域摘要 `(domain_idx, cpu_mask, max_freq_khz, max_cap, tier_hint)`：
/// 避免每 tick 在栈上拷贝 `EmDomain` 表。未注册 / 不在任何域 / `cpu >= 32` 返回 `None`。
pub fn em_domain_summary(cpu: usize) -> Option<(usize, u32, u32, u32, u32)> {
    if cpu >= 32 {
        return None;
    }
    let bit = 1u32 << cpu;
    for d in 0..EM_DOMAINS_MAX {
        if let Some((cpu_mask, max_freq_khz, max_cap, tier_hint)) = em_domain_summary_by_idx(d) {
            if (cpu_mask & bit) != 0 {
                return Some((d, cpu_mask, max_freq_khz, max_cap, tier_hint));
            }
        }
    }
    None
}

/// 按域下标查询服务 `invariant_util` 的 1.25x 裕量 OPP 三元组 `(freq_khz, power_mw, opp_cap)`
/// （零 `EmDomain` 栈拷贝，语义与 [`berry_em::eff_opp_index_headroom`] 逐位一致；未注册/空域返回 `(0, 0, 1024)`）。
pub fn em_opp_for_domain(domain: usize, invariant_util: u32) -> (u32, u32, u32) {
    if !em_valid(domain) {
        return (0, 0, 1024);
    }
    let boosted = invariant_util.saturating_add(invariant_util >> 2);
    // SAFETY: `em_valid(domain)` Acquire 载入已同步注册写；仅按点读取 12B `EmPoint`，
    // 不立 `static mut` 引用，无整表栈拷贝。
    unsafe {
        let reg = &raw const EM_TABLE;
        let dom_ptr = &raw const (*reg).domains[domain];
        let n = (&raw const (*dom_ptr).npoints).read().min(EM_POINTS_MAX);
        if n == 0 {
            return (0, 0, 1024);
        }
        for i in 0..n {
            let pt = (&raw const (*dom_ptr).points[i]).read();
            if pt.capacity >= boosted {
                return (pt.freq_khz, pt.power_mw, pt.capacity);
            }
        }
        let last = (&raw const (*dom_ptr).points[n - 1]).read();
        (last.freq_khz, last.power_mw, last.capacity)
    }
}

/// 按域下标与实际应用频率 `freq_khz` 查询对应 OPP 功率（mW，零栈拷贝）：
/// 选取满足 `pt.freq_khz <= freq_khz` 的最高频点（若 `freq_khz` 低于最低频点则钳至首点），
/// 供限频态物理能耗记账反映真实限频功耗；未注册或空域返回 `0`。
pub fn em_opp_power_for_freq(domain: usize, freq_khz: u32) -> u32 {
    if !em_valid(domain) {
        return 0;
    }
    // SAFETY: `em_valid(domain)` Acquire 载入已同步注册写；仅按点读取 12B `EmPoint`，
    // 不立 `static mut` 引用，无整表栈拷贝。
    unsafe {
        let reg = &raw const EM_TABLE;
        let dom_ptr = &raw const (*reg).domains[domain];
        let n = (&raw const (*dom_ptr).npoints).read().min(EM_POINTS_MAX);
        if n == 0 {
            return 0;
        }
        let mut selected = (&raw const (*dom_ptr).points[0].power_mw).read();
        for i in 0..n {
            let pt = (&raw const (*dom_ptr).points[i]).read();
            if pt.freq_khz <= freq_khz {
                selected = pt.power_mw;
            } else {
                break;
            }
        }
        selected
    }
}

/// Scheduler v2.0 内核侧 EAS v2 选核入口（零堆分配、全整数定点）：
///
/// 聚合已注册 EM 域与伴生 [`ClusterPowerExt`]，将 [`berry_peltface::MicroarchClass`]
/// 映射为 [`berry_em::MicroarchHint`]，从 [`crate::util::cpu_util`] 与
/// [`hal::smp::cpu_effective_capacity`] 填充 `utils`/`cap_eff` 快照，调用单源
/// [`berry_em::eas_pick_cpu_v2`]。候选域先按 [`crate::sched::online_cpu_mask`]
/// 裁剪——纯离线域不进评分集；无已注册在线域时返回 `None`。
#[allow(clippy::too_many_arguments)]
pub fn eas_pick_v2_kernel(
    task_util: u32,
    uclamp_min: u32,
    uclamp_max: u32,
    microarch: berry_peltface::MicroarchClass,
    latency_sensitive: bool,
    epp_perf: bool,
    prev_cpu: usize,
    cpu_idle_mask: u32,
) -> Option<usize> {
    let online_mask = crate::sched::online_cpu_mask();
    let mut domains = [EmDomain::EMPTY; EM_DOMAINS_MAX];
    let mut ext = [ClusterPowerExt::ZERO; EM_DOMAINS_MAX];
    let mut ndom = 0usize;
    let mut mask_union = 0u32;
    for d in 0..EM_DOMAINS_MAX {
        if let Some(dom) = em_domain(d) {
            // Wave 2AA：纯离线域不进候选集——HAL 对离线槽也预填容量 1024，
            // 不裁剪时它会先胜出再被唤醒侧双槽检查丢弃。
            let live = dom.cpu_mask & online_mask;
            if live == 0 {
                continue;
            }
            domains[ndom] = dom;
            ext[ndom] = em_domain_ext(d).unwrap_or(ClusterPowerExt::ZERO);
            mask_union |= live;
            ndom += 1;
        }
    }
    if ndom == 0 || mask_union == 0 {
        return None;
    }

    let nr_cpus = (32 - mask_union.leading_zeros() as usize).min(crate::sched::nr_online_cpus());
    let mut utils = [0u32; berry_em::MAX_CPUS_V2];
    let mut cap_eff = [0u32; berry_em::MAX_CPUS_V2];
    for c in 0..nr_cpus {
        let cap_orig = hal::smp::cpu_capacity(c as u32);
        let eff = hal::smp::cpu_effective_capacity(c as u32);
        // Wave 2AF：热压力由频率帽派生，运行尺度只折一次（cap_eff
        // 仍用于放置/适配判断）。
        let scale = berry_peltface::run_scale_thermal_once(
            cap_orig,
            hal::smp::cpu_freq_scale(c as u32),
        );
        // 将每核占空比 EWMA 折算为频/容不变利用率，与 cap_eff / task_util 同尺度对齐。
        utils[c] = berry_peltface::invariant_cpu_util(crate::util::cpu_util(c), scale);
        cap_eff[c] = eff;
    }

    let hint = match microarch {
        berry_peltface::MicroarchClass::Unknown => berry_em::MicroarchHint::Unknown,
        berry_peltface::MicroarchClass::Balanced => berry_em::MicroarchHint::Balanced,
        berry_peltface::MicroarchClass::ComputeBound => berry_em::MicroarchHint::ComputeBound,
        berry_peltface::MicroarchClass::MemoryBound => berry_em::MicroarchHint::MemoryBound,
    };

    let ctx = berry_em::EasPickV2Ctx {
        domains: &domains[..ndom],
        ext: &ext[..ndom],
        utils: &utils[..nr_cpus],
        cap_eff: &cap_eff[..nr_cpus],
        cpu_idle_mask,
        task_util,
        uclamp_min,
        uclamp_max,
        prev_cpu,
        microarch: hint,
        mode: sched_mode(),
        latency_sensitive,
        epp_perf,
    };
    // Wave 2DG（CP-19 EAS v2 保留核全绕行）：保留核不进候选集（与
    // place / LB / 偷取 / 唤醒迁核四路全绕行同律）；保留核仍计入
    // 域能耗底景（score_candidate 内不剔除——housekeeping 负载真实
    // 抬 OPP，只挡「把新任务放上去」这一件事）。
    let reserved_mask = crate::sched::topo_reserved_mask();
    berry_em::eas_pick_cpu_v2_reserved(&ctx, reserved_mask)
}

/// 最高频点容量（overutilized 阈值/选核的容量基准——升序不变量下尾点
/// 即最高频点；未注册/越界 → 0）。极值投影律单源 `berry_emface::
/// em_max_capacity_of`（本面只做存储读桥接）。
pub fn em_max_capacity(domain: usize) -> u32 {
    match em_domain(domain) {
        Some(d) => em_max_capacity_of(&d), // npoints≥1 注册面保证
        None => 0,
    }
}

/// 按逻辑 CPU 号查询其所属的已注册 EM 域快照（扫注册域取首个 `cpu_mask` 含该
/// CPU 位的域；未注册 / CPU 不在任何域 / 越界 `>= 32` → `None`）。
pub fn em_domain_for_cpu(cpu: usize) -> Option<EmDomain> {
    if cpu >= 32 {
        return None; // cpu_mask u32 口径上限（同 eas_pick_cpu domain_of 界）
    }
    for d in 0..EM_DOMAINS_MAX {
        if let Some(dom) = em_domain(d) {
            if dom.cpu_mask & (1u32 << cpu) != 0 {
                return Some(dom);
            }
        }
    }
    None
}

/// 查询服务指定 `invariant_util` 的 1.25x 裕量 OPP 三元组 `(freq_khz, power_mw, opp_cap)`：
///
/// 语义与 [`berry_em::eff_opp_index_headroom`] 逐位一致（`util + (util >> 2)` 向上匹配首个
/// `capacity >= boosted` 的频点，超顶钳顶档），内部走 [`em_domain_summary`] +
/// [`em_opp_for_domain`] 零整表栈拷贝；若 `cpu` 尚未注册 EM 域或域表为空，
/// 返回中性缺省 `(0, 0, 1024)`（零功耗 / 无调频基准，保证未注册窗零漂移）。
pub fn em_opp_power_mw(cpu: usize, invariant_util: u32) -> (u32, u32, u32) {
    match em_domain_summary(cpu) {
        Some((domain_idx, _, _, _, _)) => em_opp_for_domain(domain_idx, invariant_util),
        None => (0, 0, 1024),
    }
}

/// 查询 `cpu` 所属 EM 域的最高频点频率（kHz；升序不变量下尾点即最高频点；
/// 未注册 / 不在任何域 / 空域 → `0`）。
pub fn em_max_freq_khz(cpu: usize) -> u32 {
    match em_domain_summary(cpu) {
        Some((_, _, max_freq_khz, _, _)) => max_freq_khz,
        None => 0,
    }
}

/// **CPU 所在域**的最高频点容量（per-CPU 容量基准——扫注册域取首个
/// cpu_mask 含该 CPU 位的域；未注册/CPU 不在任何域/越界 ≥32 → 0）。
///
/// 消费点 = [`crate::util::overutilized`]：多域（大小核）拓扑下各域容量
/// 各异，「本核相对**本域**容量」才是 overutil 语义——CP-09 EAS M2 修
/// 域 0 硬编码（此前 `em_max_capacity(0)`——单域 QEMU 零漂移，多域语义
/// 错：小核域 CPU 按大核域容量判会漏判 over）。域归属扫描与
/// `berry_em::eas_pick_cpu` 的 `domain_of`/`eas_pick_place` 的候选域成员
/// 判同口径（首含位域）。cap 0 语义归 `overutil_judgment` 钳 1（无据
/// 保守回退——无 EM 的 CPU 本就该让 EAS 回退）。
pub fn em_max_capacity_of_cpu(cpu: usize) -> u32 {
    match em_domain_summary(cpu) {
        Some((_, _, _, max_cap, _)) => max_cap,
        None => 0,
    }
}

/// 最低频点功耗（域最低能耗/空闲基准——首点即最低频点；未注册/越界 → 0）。
pub fn em_min_power(domain: usize) -> u32 {
    match em_domain(domain) {
        Some(d) => em_min_power_of(&d),
        None => 0,
    }
}

/// QEMU virt 默认表：单域 CPU0-31、三点 250M/500M/1G（TCG 对称核建模
/// 不了大小核——§7「仿真不对称」的真机前占位形态：容量按频点缩放、
/// 功耗随频超线性，只验机制不验收益）。Wave 2CF 起掩码全域 32 位——
/// 离线核由消费面（`online_cpu_mask` / `nr_online_cpus`）裁剪，16 核
/// QEMU 上 CPU16..31 不进评分集。
pub fn em_register_qemu_virt() -> bool {
    em_register(
        0,
        0xFFFF_FFFF,
        &[
            EmPoint { freq_khz: 250_000, power_mw: 5, capacity: 400 },
            EmPoint { freq_khz: 500_000, power_mw: 15, capacity: 750 },
            EmPoint { freq_khz: 1_000_000, power_mw: 50, capacity: 1024 },
        ],
    )
}
