//! 4 簇频点计划 —— Uncore DSU 频 + Jank 闭环 uclamp 同拍产出（纯面）。
//!
//! 优先使用受权 PM 时钟域快照（0x83/11），同一次采样获取在线位图、EM
//! 域与占空比。旧协议 0x40 只提供占空比。PM 写面有四个档位，不等于有四个
//! 物理域；同档多域先分开求频，再合并为该档的一个 PM 票。
//!
//! 数学零第二实现（W3-Q14 纪律）：
//! - 单簇目标频 = [`crate::util::schedutil_freq_khz_headroom`]（1.25x 裕度
//!   + `[fmin, fmax]` 钳位 + 防御边界全在 util 面）；
//! - Uncore DSU = [`crate::util::dsu_target_freq_khz`]（计算受限省电 /
//!   访存受限线性抬升）；
//! - Jank 闭环 = [`crate::util::jank_boost_uclamp`]（连续掉帧 0..4+ 档
//!   提 uclamp 下限）。
//!
//! 本面只做两件事：**分簇聚合**（cpu_mask → 簇内 max util）与**组装**
//! （帽聚合点取 min、四槽输出、DSU/Jank 同拍）。纯函数纪律：零分配、零
//! unsafe、零 panic 路径（空切片/坏拓扑一律宽容回退），`no_std`。
//!
//! ## 留窗（如实注，不做假接线）
//!
//! - **簇拓扑来源**：`plan_sample` 只使用内核已注册的频段和掩码。
//!   QEMU virt 的默认表仍为单域；没有平台 OPP 表时不从核号推测物理簇。
//! - **Jank 帧统计源**：快照不带帧信息，另从私有显示反馈收取连续超期数；
//!   未授端点或反馈过期均不增加提频。
//! - **Uncore 访存停顿率**：BPM2 按在线核报告 Q10 峰值。缺少设备计数或使用旧报文时
//!   不加速。DSU 是建议值，不表示物理时钟已经写入。

use crate::util::{dsu_target_freq_khz, jank_boost_uclamp, schedutil_freq_khz_headroom};

/// 簇槽数 = 4（Little/Mid/Big/Prime 四阶——berry-emface `EM_TIERS_MAX`/
/// `EM_DOMAINS_MAX` 同值；改这里 = 改频点计划表形）。
pub const CLUSTERS: usize = 4;

/// 最低档频（kHz）——QEMU virt EM 最低 OPP 同值（berry-em
/// `QEMU_VIRT_SINGLE` 首点 250MHz）。推断标注：真机随 OPP 表注入。
pub const CLUSTER_FMIN_KHZ: u32 = 250_000;

/// 单簇拓扑（静态表输入）：`cpu_mask == 0` = 该簇缺席（输出 0）。
///
/// 字段与 berry-emface `EmDomain` 的消费面同口径（`cpu_mask` +
/// 顶档 `capacity`），但不依赖该 crate——频点计划只需要这两项与频段
/// 边界（`fmin_khz`/`fmax_khz`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterSpec {
    /// 域内 CPU 掩码（bit i = CPU i 属此簇；0 = 缺席）。
    pub cpu_mask: u32,
    /// 簇顶容量（0..=1024 尺度，schedutil 分母；0 = 无据 → 缺席）。
    pub capacity: u32,
    /// 簇频下限（kHz——空闲簇也落此档）。
    pub fmin_khz: u32,
    /// 簇频上限（kHz）。
    pub fmax_khz: u32,
}

impl ClusterSpec {
    /// 缺席簇（掩码零/容量零：输出 0，不参与 DSU 取 max）。
    pub const ABSENT: Self =
        ClusterSpec { cpu_mask: 0, capacity: 0, fmin_khz: 0, fmax_khz: 0 };
}

/// Uncore DSU/L3 频段参数（[`dsu_target_freq_khz`] 的 `[min, max]` 注入面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DsuParams {
    pub min_khz: u32,
    pub max_khz: u32,
}

impl DsuParams {
    /// QEMU virt 期参数（推断标注：与簇 OPP 同段 250MHz..1GHz——虚拟基准
    /// 无独立 DSU 表；真机随 CP-18 DSU OPP 表落）。
    pub const QEMU_VIRT: Self = DsuParams { min_khz: CLUSTER_FMIN_KHZ, max_khz: 1_000_000 };
}

/// 一拍频点计划（主循环心跳与后续写面共消费）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreqPlan {
    /// 4 簇目标频（kHz；0 = 该簇缺席/无据——与「空闲落 fmin」可区分）。
    pub clusters_khz: [u32; CLUSTERS],
    /// Uncore DSU/L3 目标频（kHz）。
    pub dsu_khz: u32,
    /// Jank 闭环 uclamp 下限（0..=1024；0 = 无提频）。
    pub jank_uclamp: u32,
}

impl FreqPlan {
    /// 最大簇频（DSU 跟随基准；全缺席 → 0）。
    pub fn max_cluster_khz(&self) -> u32 {
        self.clusters_khz.iter().copied().max().unwrap_or(0)
    }
}

/// 在线 CPU 位图（`utils.len()` 内的核；≥32 核全 1——掩码只到 bit31）。
#[inline]
fn present_mask(n: usize) -> u32 {
    if n >= 32 {
        u32::MAX
    } else if n == 0 {
        0
    } else {
        (1u32 << n) - 1
    }
}

/// 簇内最大 util（cpu_mask 与在线集的交集；非成员/越界 CPU 不计）。
///
/// 读面宽容：`utils` 超 32 项只看前 32（掩码位宽），簇内无在线 CPU → 0。
pub fn cluster_max_util(utils: &[u32], cpu_mask: u32) -> u32 {
    if cpu_mask == 0 {
        return 0;
    }
    let mut max = 0u32;
    let n = utils.len().min(32);
    for (cpu, &u) in utils[..n].iter().enumerate() {
        if cpu_mask & (1u32 << cpu) != 0 && u > max {
            max = u;
        }
    }
    max
}

/// 旧版协议的兼容拓扑：全部 CPU 同一频率域，其余三簇缺席。
/// 收到 BPM1 时使用 [`plan_sample`] 的实际时钟域，无须调用此接口。
///
/// `capacity`/`fmax_khz` 由调用侧从 `PolicyParams` 注入（**单源**——拓扑
/// 不复制策略参数）；`fmin_khz` 取 [`CLUSTER_FMIN_KHZ`]（QEMU virt EM
/// 最低档同值）。CPU 掩码按 `berry-emface::UTIL_NR_CPU` 在线核算。
pub fn single_domain_topology(capacity: u32, fmax_khz: u32) -> [ClusterSpec; CLUSTERS] {
    let n = berry_emface::UTIL_NR_CPU;
    let mask = present_mask(n);
    let mut topo = [ClusterSpec::ABSENT; CLUSTERS];
    let tier = berry_emface::tier_from_max_cap(capacity) as usize;
    topo[tier] = ClusterSpec { cpu_mask: mask, capacity, fmin_khz: CLUSTER_FMIN_KHZ, fmax_khz };
    topo
}

/// 一拍频点计划（纯函数芯）：per-CPU util + 簇拓扑 + 帽 + DSU 参数 +
/// Jank 输入 → [`FreqPlan`]。
///
/// 逐簇（仅「掩码与在线集有交 且 capacity != 0」的簇参与）：
/// `util = cluster_max_util(utils, mask)` →
/// `f = schedutil_freq_khz_headroom(util, capacity, fmax, fmin)` →
/// 帽聚合点取 min（ADR #66 ②：帽是唯一合法频点书写面，硬帽可压过簇
/// 下限）。缺席簇输出 0。
///
/// Uncore DSU 跟随**已钳帽后**的最大簇频（写面口径 = 实际在跑的最高
/// 簇）；全缺席 → 0 → DSU 规整到 `dsu.min_khz`。Jank 面独立于 util
/// （帧统计输入，见模块留窗）。
#[allow(clippy::too_many_arguments)]
pub fn plan_freqs(
    utils: &[u32],
    topo: &[ClusterSpec; CLUSTERS],
    cap_khz: Option<u32>,
    dsu: DsuParams,
    mem_stall_q10: u32,
    jank_misses: u32,
    jank_base_uclamp: u32,
) -> FreqPlan {
    let present = present_mask(utils.len());
    let mut clusters_khz = [0u32; CLUSTERS];
    for (spec, out) in topo.iter().zip(clusters_khz.iter_mut()) {
        if spec.cpu_mask == 0 || spec.capacity == 0 || spec.cpu_mask & present == 0 {
            continue; // 缺席簇：0 输出（不落 fmin——「没有这个簇」≠「空载」）
        }
        let util = cluster_max_util(utils, spec.cpu_mask);
        let mut f = schedutil_freq_khz_headroom(util, spec.capacity, spec.fmax_khz, spec.fmin_khz);
        if let Some(cap) = cap_khz {
            f = f.min(cap); // 硬帽压顶（可低于簇下限——安全侧帽优先）
        }
        *out = f;
    }
    let max_cluster = clusters_khz.iter().copied().max().unwrap_or(0);
    let dsu_khz = dsu_target_freq_khz(max_cluster, mem_stall_q10, dsu.min_khz, dsu.max_khz);
    let jank_uclamp = jank_boost_uclamp(jank_misses, jank_base_uclamp);
    FreqPlan { clusters_khz, dsu_khz, jank_uclamp }
}

/// 真实时钟域按掩码分别取最大占空比，切勿按逻辑核号猜档位。
/// `duty` 以本核忙时间为分母（满载始终是 1024），小核不再除一次架构算力。
/// 同档多域最终共用 PM 绝对帽，必须取该档最高请求，域内仍由内核按独立
/// OPP、热帽和运行压力裁决。无效样本不出计划，也不意味着清零。
pub fn plan_sample(
    sample: &berry_emface::pm::Sample, cap_khz: Option<u32>, dsu: DsuParams,
    mem_stall_q10: u32, jank_misses: u32, jank_base_uclamp: u32,
) -> Option<FreqPlan> {
    if !sample.valid() { return None; }
    let topo = sample.domains.map(|d| ClusterSpec {
        cpu_mask: d.mask, capacity: 1024, fmin_khz: d.min_khz, fmax_khz: d.max_khz,
    });
    let mut result = plan_freqs(&sample.duty, &topo, cap_khz, dsu, mem_stall_q10, jank_misses, jank_base_uclamp);
    let by_domain = core::mem::take(&mut result.clusters_khz);
    for (d, requested) in sample.domains.iter().zip(by_domain) {
        let slot = &mut result.clusters_khz[d.tier as usize];
        *slot = (*slot).max(requested);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::{DSU_MEM_STALL_THRESH_Q10, UTIL_FULL};
    use crate::PolicyParams;

    /// 四簇同规格表（cap=1024、fmax=1GHz、fmin=0——期望值手算干净）：
    /// mask 两两一组 = 2+2+2+2 核四簇。
    const FOUR: [ClusterSpec; CLUSTERS] = [
        ClusterSpec { cpu_mask: 0b0000_0011, capacity: UTIL_FULL, fmin_khz: 0, fmax_khz: 1_000_000 },
        ClusterSpec { cpu_mask: 0b0000_1100, capacity: UTIL_FULL, fmin_khz: 0, fmax_khz: 1_000_000 },
        ClusterSpec { cpu_mask: 0b0011_0000, capacity: UTIL_FULL, fmin_khz: 0, fmax_khz: 1_000_000 },
        ClusterSpec { cpu_mask: 0b1100_0000, capacity: UTIL_FULL, fmin_khz: 0, fmax_khz: 1_000_000 },
    ];

    /// 单域按容量选择层级，不按域序号选择；其余三个槽缺席。
    #[test]
    fn single_domain_topology_matches_policy() {
        let p = PolicyParams::default_sim();
        assert_eq!(p.capacity, 1024);
        assert_eq!(berry_emface::UTIL_NR_CPU, 32);
        for (capacity, tier) in [(400, 0), (401, 1), (700, 1), (701, 2), (920, 2), (921, 3), (1024, 3)] {
            let topo = single_domain_topology(capacity, p.fmax_khz);
            for (i, s) in topo.iter().enumerate() {
                if i == tier {
                    assert_eq!(s.cpu_mask, u32::MAX);
                    assert_eq!(s.capacity, capacity);
                    assert_eq!(s.fmax_khz, p.fmax_khz);
                    assert_eq!(s.fmin_khz, CLUSTER_FMIN_KHZ);
                } else {
                    assert_eq!(*s, ClusterSpec::ABSENT);
                }
            }
        }
    }

    /// per-CPU util 按掩码分簇：每簇取**簇内 max**（同簇另一个核的更高值
    /// 抬整簇频），非成员核不进账。
    ///
    /// headroom 手算：`f = (util + util/4) × fmax / cap`（floor），钳
    /// `[fmin, fmax]`。四簇同规格 (cap=1024, fmax=1GHz, fmin=0)：
    /// 512→640→625_000；256→320→312_500；1024→1280→钳 1_000_000；
    /// 900→1125→1_098_632 钳 1_000_000。
    #[test]
    fn clusters_take_mask_max() {
        let utils = [512u32, 100, 256, 0, 1024, 0, 400, 900];
        let plan = plan_freqs(&utils, &FOUR, None, DsuParams::QEMU_VIRT, 0, 0, 0);
        assert_eq!(
            plan.clusters_khz,
            [625_000, 312_500, 1_000_000, 1_000_000],
            "cluster i = f(簇内 max util)"
        );
        // 簇 3 的次核放低（CPU7=0）→ max 只剩 CPU6=400 → 500→488_281。
        let mut u2 = utils;
        u2[7] = 0;
        let plan2 = plan_freqs(&u2, &FOUR, None, DsuParams::QEMU_VIRT, 0, 0, 0);
        assert_eq!(plan2.clusters_khz[3], 488_281, "簇内 max = 400 的手算档");
        // DSU 跟随最大簇（1GHz → 半频 500kHz；stall 0 = 计算受限）。
        assert_eq!(plan.dsu_khz, 500_000);
        assert_eq!(plan.max_cluster_khz(), 1_000_000);
    }

    /// 缺席簇（掩码不在线集/掩码零/capacity 零）输出 0，不落 fmin——
    /// 「没有这个簇」与「空载」可区分。
    #[test]
    fn absent_clusters_emit_zero() {
        // 在线 2 核：四簇表只有簇 0 有交 → 其余 0。
        let plan = plan_freqs(&[300, 100], &FOUR, None, DsuParams::QEMU_VIRT, 0, 0, 0);
        assert_eq!(plan.clusters_khz[0], 366_210, "300+75=375 → 375e6/1024 floor");
        assert_eq!(&plan.clusters_khz[1..], &[0, 0, 0]);
        // capacity 0 = 无据 → 缺席（即便掩码有位）。
        let mut topo = FOUR;
        topo[1].capacity = 0;
        let plan = plan_freqs(&[0; 8], &topo, None, DsuParams::QEMU_VIRT, 0, 0, 0);
        assert_eq!(plan.clusters_khz[1], 0);
        // 空快照 → 全 0 + DSU 规整到下限。
        let plan = plan_freqs(&[], &FOUR, None, DsuParams::QEMU_VIRT, 0, 0, 0);
        assert_eq!(plan.clusters_khz, [0, 0, 0, 0]);
        assert_eq!(plan.dsu_khz, DsuParams::QEMU_VIRT.min_khz);
    }

    /// 帽聚合点对每簇取 min（硬帽可压过簇 fmin）；无帽 = 原值。
    #[test]
    fn cap_clamps_every_cluster() {
        let utils = [512u32, 100, 256, 0, 1024, 0, 400, 0];
        let plan = plan_freqs(&utils, &FOUR, Some(100_000), DsuParams::QEMU_VIRT, 0, 0, 0);
        assert_eq!(plan.clusters_khz, [100_000, 100_000, 100_000, 100_000]);
        // 帽下 DSU 跟随已钳后的最大簇（100k/2 = 50k → 规整到 dsu_min）。
        assert_eq!(plan.dsu_khz, DsuParams::QEMU_VIRT.min_khz);
        // fmin 高于帽：帽仍赢（安全侧）。
        let mut topo = FOUR;
        for s in &mut topo {
            s.fmin_khz = 400_000;
        }
        let plan = plan_freqs(&[0; 8], &topo, Some(100_000), DsuParams::QEMU_VIRT, 0, 0, 0);
        assert_eq!(plan.clusters_khz, [100_000; CLUSTERS], "帽压过 fmin");
    }

    /// Uncore DSU：访存停顿超阈值时从半频线性抬到 dsu_max；簇频全 0 时
    /// 规整到 dsu_min（省电档）。
    #[test]
    fn dsu_tracks_max_cluster_and_stall() {
        let utils = [1024u32, 1024];
        let dsu = DsuParams { min_khz: 400_000, max_khz: 2_000_000 };
        let calc = plan_freqs(&utils, &FOUR, None, dsu, 0, 0, 0);
        assert_eq!(calc.clusters_khz[0], 1_000_000, "满 util 钳 fmax");
        assert_eq!(calc.dsu_khz, 500_000, "半频省电（计算受限）");
        let mem = plan_freqs(&utils, &FOUR, None, dsu, UTIL_FULL, 0, 0);
        assert_eq!(mem.dsu_khz, 2_000_000, "满停顿率抬到 dsu_max");
        // 恰在阈值上仍按计算受限（≤ 语义）。
        let at = plan_freqs(&utils, &FOUR, None, dsu, DSU_MEM_STALL_THRESH_Q10, 0, 0);
        assert_eq!(at.dsu_khz, 500_000);
    }

    /// Jank 闭环：0 掉帧回落基线，1..4+ 逐档 +128..+512，饱和钳 1024。
    #[test]
    fn jank_escalation_and_saturation() {
        let utils = [0u32; 8];
        for (misses, want) in [(0u32, 200u32), (1, 328), (2, 456), (3, 584), (4, 712), (9, 712)]
        {
            let p = plan_freqs(&utils, &FOUR, None, DsuParams::QEMU_VIRT, 0, misses, 200);
            assert_eq!(p.jank_uclamp, want, "misses={misses}");
        }
        let p = plan_freqs(&utils, &FOUR, None, DsuParams::QEMU_VIRT, 0, 4, 700);
        assert_eq!(p.jank_uclamp, UTIL_FULL, "饱和封顶 1024");
    }

    /// 单调性：任一核 util 升高，其簇目标频单调不减（计划不震荡）。
    #[test]
    fn cluster_freq_monotone_in_util() {
        let mut prev = [0u32; CLUSTERS];
        for u in (0..=UTIL_FULL).step_by(64) {
            let utils = [u, 0, 0, 0, 0, 0, 0, 0];
            let plan = plan_freqs(&utils, &FOUR, None, DsuParams::QEMU_VIRT, 0, 0, 0);
            assert!(plan.clusters_khz[0] >= prev[0], "util={u}");
            prev = plan.clusters_khz;
        }
    }
}
