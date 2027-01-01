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
//! boot DAIF 屏蔽窗内、IRQ 未开），读面发布序收口——注册新表时先撤销旧域
//! `EM_VALID`，再清理 DVFS 派生状态和写入表，最后 Release 发布有效位；读者
//! Acquire 载入真值后才见完整表。表已入册
//! `tools/writable_globals.txt`（scheduler 组）。
//!
//! W3-Q14：表形状（`EmPoint`/`EmDomain`/常量）与拒收判据/装配/极值律
//! 单源已迁 `berry-emface`（host 可测钉板）；本模块保留全局表存储 +
//! 发布序机械，判定面消费 emface 纯函数（零第二实现——`PI_MAX_HOPS`
//! 迁 `berry-piface` 同款纪律）。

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
    let old_mask = em_domain_summary_by_idx(domain).map_or(0, |row| row.0);
    EM_VALID[domain].store(false, Ordering::Release);
    core::sync::atomic::fence(Ordering::Release);
    // 旧域下线后清除按域频率和 DSU 派生缓存；频率帽与累计能耗账本保持不变。
    crate::dvfs::invalidate_em_domain(domain, old_mask | cpu_mask);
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

/// 按域**有效容量**（`min(EM 满频 cap, 首核 cpu_capacity)`，刀 e）推断能效层级（`ext.tier_explicit`
/// 为假时的物理算力回退启发式；刀 g 阈值对齐 MIDR 表）：`<= 460 -> Little(0)`（A35/A53/A55/A510），
/// `<= 700 -> Mid(1)`，`<= 920 -> Big(2)`（A72/A75/A73），其余 `Prime(3)`。
#[inline]
pub const fn tier_from_max_cap(max_cap: u32) -> u32 {
    berry_emface::tier_from_max_cap(max_cap) as u32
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
pub fn em_is_symmetric_online(_nr_cpus: usize) -> bool {
    em_is_symmetric_mask(crate::sched::online_cpu_mask())
}

/// 使用决策开始时的掩码；域中其它离线或排空 CPU 不参与。
pub(crate) fn em_is_symmetric_mask(online_mask: u32) -> bool {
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
/// 若 `ext.tier_explicit` 则 `tier_hint = ext.tier as u32`；否则按
/// `tier_from_max_cap(min(EM 满频 cap, 域内首核 cpu_capacity))`——K2 刀 e：与 EAS 对
/// EM cap / cpu cap 取 `min()` 同律（见 [`em_register_qemu_virt`] 头注）。未注册或越界返回 `None`。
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
    // 域分档：显式 ext 优先（`tier_explicit`——DT 给了层级的真机路径；刀 f：零元数据的显式 Little
    // 不再被当缺席）；否则取「EM 满频 cap × 首核 MIDR/DT 容量」的小者（K2 刀 e，第四次——前三次
    // 回滚见设计草案 §2.4c）：
    // - 占位 EM（满频 1024）在大小核板上不再把小核域抬成 Prime——首核真值 431/750 胜出；
    // - `test_dvfs_domain_state` 的「换表 = 换 tier」（d2[..1] 212 → Little）仍成立——EM 更小时 EM 胜出；
    // - ktest 显式 1024 对称前提 + QEMU 占位表 → 仍是 Prime（17 处 TIER_PRIME 帽断言不动）。
    // 首核 = mask 最低位：域内 OPP 同源 → 各核满频同质 → 一核代表全域；mask 非零由 em_shape_ok 保证。
    let tier_hint = if ext.tier_explicit {
        ext.tier as u32
    } else {
        let first_cpu = cpu_mask.trailing_zeros();
        let cpu_cap = hal::smp::cpu_capacity(first_cpu);
        tier_from_max_cap(max_cap.min(cpu_cap))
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

pub use berry_emface::pm::{Sample as PmSample, SAMPLE_BYTES as PM_SAMPLE_BYTES,
    SampleV2 as PmSampleV2, SAMPLE_V2_BYTES as PM_SAMPLE_V2_BYTES,
    SampleV3 as PmSampleV3, SAMPLE_V3_BYTES as PM_SAMPLE_V3_BYTES};

/// 低频控制面：在一份位图上采集 EM 和占空比。生命周期变化或表不完整时
/// 放弃整拍；下次 PM 轮询再取，不将未知的处理器误报成空闲。
pub fn pm_sample() -> Option<PmSample> {
    pm_sample_v2().map(|v| v.base)
}

/// v2 在同一组 epoch 复核内合并访存压力；排空或掉线的逻辑线程不向 PM 留票。
pub fn pm_sample_v2() -> Option<PmSampleV2> {
    let mut stall_q10 = 0;
    let online = crate::sched::schedulable_cpu_mask();
    let mut out = PmSample { online, ..PmSample::default() };
    let mut epochs = [0u64; berry_em::MAX_CPUS_V2];
    let mut bits = online;
    while bits != 0 {
        let cpu = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        epochs[cpu] = crate::sched::cpu_phase_epoch(cpu);
        stall_q10 = stall_q10.max(crate::dvfs::cpu_stall_q10(cpu));
        out.duty[cpu] = crate::util::cpu_util(cpu);
    }
    for (idx, slot) in out.domains.iter_mut().enumerate() {
        let Some((mask, max_khz, capacity, tier)) = em_domain_summary_by_idx(idx) else { continue };
        let mask = mask & online;
        if mask != 0 {
            let min_khz = em_domain(idx)?.points[0].freq_khz;
            *slot = berry_emface::pm::Domain { mask, tier, capacity, min_khz, max_khz };
        }
    }
    let mut bits = online;
    while bits != 0 {
        let cpu = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        if epochs[cpu] != crate::sched::cpu_phase_epoch(cpu) { return None; }
    }
    (online == crate::sched::schedulable_cpu_mask() && out.valid())
        .then_some(PmSampleV2 { base: out, stall_q10 })
}

/// 0x83/13：v2 + K3/K4 读面尾——最忙加速器 util、登记槽数、生效 cstate 表长、PSCI CPU_SUSPEND
/// 门、FreqDriver 在席。v2 为 None 时整体 None（加速器/cstate 信息不单独成立——它们是 PM
/// 快照的附属）。
pub fn pm_sample_v3() -> Option<PmSampleV3> {
    let v2 = pm_sample_v2()?;
    let accel = crate::accel::snapshot_telemetry();
    Some(PmSampleV3 {
        v2,
        accel_max_q12: accel.0,
        accel_n: accel.1 as u8,
        cstates_n: berry_tickface::active_cstates().len() as u8,
        cpu_suspend: hal::psci::cpu_suspend_ok() as u8,
        freq_driver: crate::dvfs::freq_driver_present() as u8,
    })
}

/// 同一决策只向每个活跃核采样一次。压力判断、EAS 评分及其回退复用同一份快照。
pub(crate) struct CpuLoads {
    pub(crate) khz: [u32; EM_DOMAINS_MAX],
    pub(crate) mask: u32,
    pub(crate) caps: [u32; berry_em::MAX_CPUS_V2],
    pub(crate) work: [u32; berry_em::MAX_CPUS_V2],
    pub(crate) duty: [u32; berry_em::MAX_CPUS_V2],
}

impl CpuLoads {
    pub(crate) fn sample(mask: u32) -> Self {
        let limits = crate::dvfs::PlacementLimits::sample(mask);
        Self::sample_with_limits(mask, &limits)
    }

    pub(crate) fn sample_with_limits(mask: u32, limits: &crate::dvfs::PlacementLimits) -> Self {
        let mut out = Self {
            khz: limits.khz,
            mask,
            caps: [0; berry_em::MAX_CPUS_V2],
            work: [0; berry_em::MAX_CPUS_V2],
            duty: [0; berry_em::MAX_CPUS_V2],
        };
        let mut bits = mask;
        while bits != 0 {
            let cpu = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let (orig, heat, freq) = crate::sched::cpu_perf_snapshot(cpu);
            let available = berry_balface::effective_capacity(orig, heat);
            out.caps[cpu] = limits.bound(cpu, orig, available);
            let scale = berry_peltface::run_scale_thermal_once(orig, freq);
            out.duty[cpu] = crate::util::cpu_util(cpu);
            out.work[cpu] = berry_peltface::invariant_cpu_util(out.duty[cpu], scale);
        }
        out
    }
}

const _: () = assert!(berry_em::MAX_CPUS_V2 == 32 && hal::smp::MAX_CPUS_V2 == 32);

/// Scheduler v2.0 内核侧 EAS v2 选核入口（零堆分配、全整数定点）：
///
/// 聚合已注册 EM 域与伴生 [`ClusterPowerExt`]，将 [`berry_peltface::MicroarchClass`]
/// 映射为 [`berry_em::MicroarchHint`]，从 [`crate::util::cpu_util`] 与
/// [`hal::smp::cpu_effective_capacity`] 填充 `utils`/`cap_eff` 快照，调用单源
/// [`berry_em::eas_pick_cpu_v2`]。候选域先按 [`crate::sched::schedulable_cpu_mask`]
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
    let loads = CpuLoads::sample(crate::sched::schedulable_cpu_mask());
    eas_pick_sampled(&loads, task_util, uclamp_min, uclamp_max, microarch,
                     latency_sensitive, epp_perf, prev_cpu, cpu_idle_mask)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn eas_pick_sampled(
    loads: &CpuLoads,
    task_util: u32,
    uclamp_min: u32,
    uclamp_max: u32,
    microarch: berry_peltface::MicroarchClass,
    latency_sensitive: bool,
    epp_perf: bool,
    prev_cpu: usize,
    cpu_idle_mask: u32,
) -> Option<usize> {
    let online_mask = loads.mask;
    let mut domains = [EmDomain::EMPTY; EM_DOMAINS_MAX];
    let mut ext = [ClusterPowerExt::ZERO; EM_DOMAINS_MAX];
    let mut ceilings = [u32::MAX; EM_DOMAINS_MAX];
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
            // 只把当前在线子域交给 EAS，防止离线位进入 valid_mask/能耗扫描。
            let mut live_dom = dom;
            live_dom.cpu_mask = live;
            ceilings[ndom] = loads.khz[d];
            domains[ndom] = live_dom;
            ext[ndom] = em_domain_ext(d).unwrap_or(ClusterPowerExt::ZERO);
            mask_union |= live;
            ndom += 1;
        }
    }
    if ndom == 0 || mask_union == 0 {
        return None;
    }

    let nr_cpus = (32 - mask_union.leading_zeros()) as usize;
    let hint = match microarch {
        berry_peltface::MicroarchClass::Unknown => berry_em::MicroarchHint::Unknown,
        berry_peltface::MicroarchClass::Balanced => berry_em::MicroarchHint::Balanced,
        berry_peltface::MicroarchClass::ComputeBound => berry_em::MicroarchHint::ComputeBound,
        berry_peltface::MicroarchClass::MemoryBound => berry_em::MicroarchHint::MemoryBound,
    };

    let ctx = berry_em::EasPickV2Ctx {
        domains: &domains[..ndom],
        ext: &ext[..ndom],
        utils: &loads.work[..nr_cpus],
        cap_eff: &loads.caps[..nr_cpus],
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
    berry_em::eas_pick_cpu_v2_limited(&ctx, reserved_mask, &ceilings[..ndom])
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

/// 清空启动自测试留下的所有域。设备描述不完整时允许保持无模型；
/// PM_SAMPLE 会返回 EAGAIN，不把 QEMU 占位数据写成物理设备的频率票。
///
/// # Safety
/// 仅在 boot IRQ 屏蔽、无并发读者且所有 ktest 都已退场时使用。
pub unsafe fn boot_clear() {
    for (d, valid) in EM_VALID.iter().enumerate() {
        let old_mask = em_domain_summary_by_idx(d).map_or(0, |row| row.0);
        valid.store(false, Ordering::Release);
        crate::dvfs::invalidate_em_domain(d, old_mask);
    }
}

/// 仅用于启动单域 virt 的默认表。其余域全部清空。
///
/// # Safety
/// 同 [`boot_clear`]。绝不热替换运行中的表。
pub unsafe fn boot_qemu_virt() {
    unsafe { boot_clear() };
    assert!(em_register_qemu_virt(), "EM：QEMU virt 默认表注册");
    assert!(em_is_symmetric());
    assert!(EM_VALID.iter().skip(1).all(|slot| !slot.load(Ordering::Acquire)));
}

/// 仅替换 QEMU 频率域 0（CPU0..31，250/500/1000 MHz）。其余域不动。
/// 这是用于验证机制的对称核占位表，不是实测性能或功耗数据。
/// QEMU virt 缺省 EM 表——满频容量**仍编 1024**：它是频点相对基准与 BPM1 `Domain.capacity` 的
/// 占位，不再是域分档的唯一依据。域 tier 走 `em_domain_summary_by_idx` 的
/// `tier_from_max_cap(min(EM cap, 首核 cpu_capacity))`（K2 刀 e）：ktest 显式 1024 对称前提下
/// 仍是 Prime（17 处 `TIER_PRIME` 帽断言不动）；真机 boot 的 A72 主核（MIDR 750）→ Big，不再假 Prime。
/// EAS 对 EM cap 与 cpu_cap 取 `min()`——MIDR 真值（刀 d）在 EAS/tier/classify/DVFS 档位路径全生效。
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
