//! berry-em —— EM 表第一张 + EAS 能量比较律最简形（CP-09 前置·host 纯面）。
//!
//! **任务锚**：调度彻底计划 CP-09（docs/调度彻底计划-v1.2.md:105——「EAS
//! 选核算法 compute_energy/FEuC …能量比较单源 host 钉板」；:70 裁四「判定
//! 律先 host 钉板后进内核」）。现状两源：EM **形状**已单源 berry-emface
//! （W3-Q14——emface/src/lib.rs:1-35，sched/src/em.rs:32 re-export 消费），
//! 而**能量算法**「留 M2/真机」（docs/调度器设计-v1.2.md:357「零算法」；
//! :356 QEMU virt 默认表）；01 号实测 EM「有产无消」（research/调度彻底
//! 计划/01-调度现状全景与在途线收编.md:144「util EWMA（产）/placement
//! hint（产）/EM 表（数据面）三件全部有产无消」）。本 crate 补**消**侧
//! 第一块纯面：容量查询 + 选核打分（EAS 式 energy_diff 最简形）+ QEMU
//! virt 第一张假想表。**首个内核消费面已接**（06 号评估终判「水通管道」
//! ②·2026-11-16）：sched `place()` → `eas_place` 消费 `eas_pick_cpu`
//! （placement hint 经 prev 入座；root workspace exclude 收编本件为
//! sched path 依赖——形态从「独立小工作区零消费」升「独立根 + 被依赖」，
//! 版本治理字面值不变）；选核决策遥测/overutil 回退执法余面归 CP-09。
//!
//! **形状单源声明**：EmPoint/EmDomain/EM_POINTS_MAX/EM_DOMAINS_MAX/
//! em_shape_ok/em_domain_from/em_max_capacity_of/em_min_power_of/
//! OVERUTIL_THRESHOLD/overutil_judgment 单源 = berry-emface
//! （emface/src/lib.rs:44-147/:229-244），本 crate 经 path 依赖单源消费
//! （零第二实现——berry-power 消费 emface 同例，user/bins/berry-power/
//! Cargo.toml [dependencies]）。不走 slackface 零依赖镜像路线：path 依赖
//! 可通时镜像 = 自造第二事实源。下方 re-export 仅为消费便利
//! （sched/src/em.rs:32 同例）。
//!
//! **Linux 对照**（外部事实，2026-11 web_fetch 取证
//! docs.kernel.org/power/energy-model.html 与
//! docs.kernel.org/scheduler/sched-energy.html）：
//! ① struct em_perf_state{performance, frequency, power, cost, flags}——
//! performance = 该频点 CPU 容量、frequency = kHz（与 CPUFreq 一致）、
//! power = 该级功耗（单 CPU 或设备口径，可含静态）；BerryOS
//! EmPoint{capacity, freq_khz, power_mw} 三件同构；cost = power×1024/
//! capacity 的效率系数（Linux 同名域同构）——**派生列不落形状**（CP-09
//! EAS M2 落 [`em_cost_of`] 派生读面，EmPoint 三字段形状不动——berry-emface
//! 单源零扩）。
//! ② compute_energy 语义（sched-energy.rst §4 Example 2 逐数可复算）：
//! **域级 OPP 由域内 max_util 定**（em_pd_get_efficient_state——最低够用
//! 档，capacity ≥ max_util 即止），域能耗 = Σ 域内 CPU util/OPP 容量 ×
//! OPP 功率 = sum_util × power/capacity（「单域一频、按 util 线性摊能」；
//! em_cpu_energy(pd, max_util, sum_util) 同参数面）。
//! ③ 选核两段（find_energy_efficient_cpu）：每性能域取最高 spare
//! capacity 候选，再与 prev_cpu 比能量，**只在严格更省时迁移**。
//! ④ over-utilization 80% 门槛（sched-energy.rst §5；emface
//! OVERUTIL_THRESHOLD=819 同值同律——本面只引用不重复实现）。
//! ⑤ EAS 对 mW 与 abstract scale 等价（sched-energy.rst §6.2）——QEMU
//! 假想表 mW 口径合法。
//! ⑥ Linux EAS 不支持对称拓扑（sched-energy.rst §1/§6.1）——QEMU 对称
//! 双核表只验机制不验收益（sched/src/em.rs:99-101「TCG 对称核建模不了
//! 大小核」同口径）；kill criteria（调度彻底计划 K3「EAS placement 打
//! 不过零假设即撤」）压力真实在册。
//!
//! **底景观口径**（与 Linux 唤醒放置同构）：`utils` = **任务外底景**——
//! 被放置任务的 util 不在任何 CPU 账上（唤醒面任务不在任何 runqueue；
//! 其在 prev 的 PELT 残留由调用侧衰减口径处理，本面不双记账）。文档
//! Example 2 的底景含 P 于 CPU0（CPU0 400 含 P 的 200）——本面取
//! little 底景 [200,100]（= 400 − P），放置候选即得文档三案例分量，
//! 逐数对拍见测试 linux_example2_anchor。
//!
//! **QEMU virt 第一张假想表**（数值推断标注——TCG 无功耗计，机制验证用
//! 发明值非测量值；真机 EM = CP-18）：
//! - [`QEMU_VIRT_DUAL`]：双核对称（mask 0b11）——**镜像现役表**
//!   sched/src/em.rs:102-111（250MHz/5mW/容量 400 · 500MHz/15mW/容量
//!   750 · 1GHz/50mW/容量 1024）。同步义务：sched 侧改表须同步本 const
//!   （测试 qemu_values_pinned 逐位钉值，漂移即咬）。
//! - [`QEMU_VIRT_SINGLE`]：单核（mask 0b1）同三点——**假想**（推断：同
//!   A72 核，域容量与核数无关；power 单 CPU 口径——Linux em_perf_state
//!   power「by 1 CPU」同构，单双核同值合法；现役无单核注册面，随双核表
//!   同批镜像）。
//! - Linux Example 2 little/big 对照表：cfg(test) fixture（见测试模块）——
//!   容量/功耗取自 sched-energy.rst Example 2 原表（little 170/50 ·
//!   341/150 · 512/300，big 512/400 · 768/800 · 1024/1700），freq 列原表
//!   没有——**推断填充**（能量律只用容量/功耗，freq 仅为形状合格填充，
//!   数值无物理含义）。
//!
//! **能量律最简形**（本 crate 新增单源，全部纯函数、零分配、整数算术）：
//! - [`eff_opp_index`]：最低够用档（capacity ≥ util 即止；util 超顶钳顶
//!   档；空域 None）。
//! - [`capacity_for_util`]/[`spare_capacity`]：容量查询面（OPP 容量投影/
//!   1024 尺度余量——CP-09 选核与 CP-08 schedutil 同消费）。
//! - [`domain_energy_uw`]：域能耗 μW 整数（「单域一频、按 util 线性摊
//!   能」；u128 中间量饱和回 u64——零浮点）。
//! - [`energy_diff_uw`]：放置边际（候选 CPU 加任务前后域能耗差——EAS
//!   energy_diff 最简形；CP-09 选核打分即此）。
//! - [`eas_pick_cpu`]：两段选核最简形（每域最高 spare capacity 候选 ∪
//!   prev_cpu，最小边际能耗胜出，平局 prev 胜——「只在严格更省时迁移」；
//!   放不下的域不候选；全域无据 → None 回退负载均衡）。
//!
//! **口径纪律**：util 输入 0..=1024（与 EM capacity/Topo.capacity 同尺度
//! ——调用侧 EWMA 饱和钳 1024 后传入，emface ewma_fold 同源）；能耗 μW
//! 整数 floor（Linux 文档展示值为显示截断，本面逐位确定）；能量律单调的
//! 前提 = 点表功耗/容量随频升序（现役表全满足；emface 形状律只执法频升序
//! ——容量/功耗倒挂表的能量语义未裁，留 CP-09）；本面无 idle 能耗态
//! （Linux EM 亦只含活跃功耗，idle 归 cpuidle 另册——空载域按最低档活跃
//! 功耗记账，过度记账如实注）。

#![cfg_attr(not(test), no_std)]

// ---- 形状单源 re-export（berry-emface——消费便利，sched/src/em.rs:32 同例）----

pub use berry_emface::{
    em_domain_from, em_max_capacity_of, em_min_power_of, em_shape_ok, is_symmetric_domains,
    overutil_judgment, prune_inefficient_opps, ClusterPowerExt, ClusterTier, EmDomain, EmPoint,
    EM_DOMAINS_MAX, EM_POINTS_MAX, EM_TIERS_MAX, MAX_CPUS_V2, OVERUTIL_THRESHOLD,
};

// ---- QEMU virt 第一张假想表（数值推断标注——头注节）----

/// QEMU virt 双核对称表（mask 0b11，CPU0-1 同域）——**镜像现役表**
/// sched/src/em.rs:102-111（`em_register_qemu_virt` 注册同值；docs/调度器
/// 设计-v1.1.md:345 同锚）。同步义务：sched 侧改表须同步本 const。数值
/// 推断标注：三点为发明值——容量 400/750 非线性缩放（250M/500M/1G），
/// 功耗 5/15/50mW 超线性（P∝V²f 量级感），只验机制不验收益。
pub const QEMU_VIRT_DUAL: EmDomain = EmDomain::from_points(
    0b11,
    &[
        EmPoint { freq_khz: 250_000, power_mw: 5, capacity: 400 },
        EmPoint { freq_khz: 500_000, power_mw: 15, capacity: 750 },
        EmPoint { freq_khz: 1_000_000, power_mw: 50, capacity: 1024 },
    ],
);

/// QEMU virt 单核表（mask 0b1，CPU0 单域）——**假想表**（推断标注：同
/// A72 核同 OPP 三点，域容量与核数无关；power 单 CPU 口径——Linux
/// em_perf_state.power「by 1 CPU」同构，与双核域同值合法；现役无单核
/// 注册面，数值随 [`QEMU_VIRT_DUAL`] 同批镜像，同步义务同挂）。
pub const QEMU_VIRT_SINGLE: EmDomain = EmDomain::from_points(
    0b1,
    &[
        EmPoint { freq_khz: 250_000, power_mw: 5, capacity: 400 },
        EmPoint { freq_khz: 500_000, power_mw: 15, capacity: 750 },
        EmPoint { freq_khz: 1_000_000, power_mw: 50, capacity: 1024 },
    ],
);

// ---- 容量查询面（选核/schedutil 共消费）----

/// 最低够用档（Linux `em_pd_get_efficient_state` 最简形）：返回首个
/// capacity ≥ util 的档位下标——OPP 跟 util 走（schedutil 假设，sched-
/// energy.rst §6.4）；util 超顶档容量 → 顶档（钳位——超载账不静默破界，
/// 恰是 overutil 回退的动机）；空域 → None（EM 无据）。
#[inline]
pub fn eff_opp_index(d: &EmDomain, util: u32) -> Option<usize> {
    if d.npoints == 0 {
        return None;
    }
    for i in 0..d.npoints {
        if d.points[i].capacity >= util {
            return Some(i);
        }
    }
    Some(d.npoints - 1)
}

/// 容量查询：util 会被哪档容量服务（[`eff_opp_index`] 的容量投影——
/// CP-08 schedutil「f ≈ util×fmax/capacity」与 CP-09 选核共消费）；
/// 空域 → 0（无据，同 emface 极值读面口径）。
#[inline]
pub fn capacity_for_util(d: &EmDomain, util: u32) -> u32 {
    match eff_opp_index(d, util) {
        Some(i) => d.points[i].capacity,
        None => 0,
    }
}

/// 1024 尺度余量（域顶容量 − util，饱和下界 0）——Linux「highest spare
/// capacity」候选律的查询面（选核/负载均衡共口径；util 与容量同 1024 尺度）。
#[inline]
pub fn spare_capacity(domain_max_cap: u32, util: u32) -> u32 {
    domain_max_cap.saturating_sub(util)
}

/// **cost 派生列**（CP-09 EAS M2——EAS 决策的效率指标；Linux
/// `em_perf_state.cost` 同构：功耗按容量归一的系数化）：`cost =
/// power_mw × 1024 / capacity`（u64 中间积零溢出，整数 floor）。
///
/// 语义 = 该频点每单位（1/1024 满格）util 的功耗系数——cost 越低 = 该
/// OPP 越能效（同等产出更省电）；Linux EAS 用 cost 做 overutil 判定基准
/// 与选核效率比较（本面消费面 = CP-09 后续接线，读面先钉板）。与域能耗律
/// 的关系：`domain_energy_uw` 的被档系数 = sum_util × power×1000/capacity
/// = sum_util × cost × 1000/1024——cost 即 [`energy_of`] 幂系数的 1024
/// 尺度提取（floor 各自独立，数值不互推）。capacity 0 档钳 1 防除零
/// （同 [`energy_of`] 纪律——零容量档能量记账无意义；[`EmPoint::ZERO`]
/// cost = 0）。**派生列不落形状**：EmPoint 三字段（berry-emface 单源）
/// 不动——存储零扩、读面恒一致（power/capacity 同源无第二事实）。
#[inline]
pub fn em_cost_of(p: &EmPoint) -> u64 {
    (p.power_mw as u64 * 1024) / p.capacity.max(1) as u64
}

// ---- 能量律（EAS compute_energy 最简形）----

/// 域能耗芯（max/sum 代数单源）：OPP 由 max_util 定（最低够用档），能耗
/// = sum_util × OPP.power_mw × 1000 / OPP.capacity（μW 整数 floor；u128
/// 中间量饱和回 u64——util×mW×千换算零浮点）。容量 0 档钳 1 防除零
/// （形状律不执法容量 > 0——该档能量记账无意义，语义留 CP-09 裁）。
#[inline]
fn energy_of(d: &EmDomain, max_util: u32, sum_util: u128) -> Option<u64> {
    let opp = &d.points[eff_opp_index(d, max_util)?];
    Some(
        ((sum_util * opp.power_mw as u128 * 1000) / opp.capacity.max(1) as u128)
            .min(u64::MAX as u128) as u64,
    )
}

/// 域能耗（μW 整数）——compute_energy 最简形的单域面：域级 OPP 由域内
/// **max util** 定，域能耗 = **sum util** × OPP 功率/OPP 容量（「单域一
/// 频、按 util 线性摊能」——sched-energy.rst §4 Example 2 逐数可复算，
/// 测试 linux_example2_anchor 同锚）。utils = **系统 per-CPU util 底景**
/// （索引 = CPU 号，任务外、0..=1024 口径——调用侧 EWMA 钳位后传入）；
/// **域只计 cpu_mask 内成员**（拓扑过滤单源——len 外/非成员 CPU 不入本
/// 域账；越界 util 原样记账——顶档线性外推，超载能耗单调升恰是 overutil
/// 回退的动机）。空域 → 0（无据）。
pub fn domain_energy_uw(d: &EmDomain, utils: &[u32]) -> u64 {
    if d.npoints == 0 {
        return 0;
    }
    let mut max_util = 0u32;
    let mut sum_util = 0u128;
    for (cpu, &u) in utils.iter().enumerate() {
        if cpu >= 32 || d.cpu_mask & (1u32 << cpu) == 0 {
            continue; // 非本域成员不计账
        }
        if u > max_util {
            max_util = u;
        }
        sum_util += u as u128;
    }
    energy_of(d, max_util, sum_util).unwrap_or(0)
}

/// 放置边际（EAS **energy_diff 最简形**）：把 task_util 加到 utils[cpu]
/// 后的域能耗 − 现域能耗——候选打分，越小越省。utils = **任务外底景**
/// （头注「底景观口径」节——唤醒面任务不在账上，prev 的 PELT 残留归
/// 调用侧）；cpu 必须在 utils 索引内**且**在 d.cpu_mask 中（非本域 CPU
/// → None——放错域）；放置后该 CPU util 饱和钳 1024（util 尺度上界）；
/// 空域 → None。域能耗只依赖 (max, sum)——放置边际无需物化「加任务
/// 后」数组（no_std 零分配，一遍扫描算 before/after 两组极值）。
pub fn energy_diff_uw(d: &EmDomain, utils: &[u32], task_util: u32, cpu: usize) -> Option<i64> {
    if d.npoints == 0 || cpu >= utils.len() || cpu >= 32 || d.cpu_mask & (1u32 << cpu) == 0 {
        return None;
    }
    let mut max_b = 0u32;
    let mut sum_b = 0u128;
    let mut max_a = 0u32;
    let mut sum_a = 0u128;
    for (i, &u) in utils.iter().enumerate() {
        if i >= 32 || d.cpu_mask & (1u32 << i) == 0 {
            continue; // 非本域成员不计账
        }
        let v = if i == cpu { u.saturating_add(task_util).min(1024) } else { u };
        if u > max_b {
            max_b = u;
        }
        sum_b += u as u128;
        if v > max_a {
            max_a = v;
        }
        sum_a += v as u128;
    }
    let after = energy_of(d, max_a, sum_a)?;
    let before = energy_of(d, max_b, sum_b)?;
    Some(after as i64 - before as i64)
}

/// 入座律（两段选核共用的平局保护）：后来者须**严格更省**才替换——
/// prev 先入座即得「只在严格更省时迁移」语义（sched-energy.rst §4）。
fn consider(best: &mut Option<(usize, i64)>, cpu: usize, score: i64) {
    if best.map_or(true, |(_, bs)| score < bs) {
        *best = Some((cpu, score));
    }
}

/// 两段选核最简形（Linux `find_energy_efficient_cpu` 同构）：
/// ①每域候选 = 域内 spare capacity（域顶容量 − CPU util）最大者（平局取
/// 最小编号——prev_cpu 已单独入候选集，域内平局无需再偏好）；
/// ②候选集 = 各域候选 ∪ {prev_cpu}，按 [`energy_diff_uw`] 打分（utils =
/// 任务外底景——头注「底景观口径」节），最小者胜；prev 先入座、后来者
/// 须严格更小才替换——平局 prev 胜（「只在严格更省时迁移」）；prev 不
/// 可用时平局取域序最小编号。
/// 除名律：域表空（EM 无据）、task_util > 域顶容量（放不下——Linux
/// capacity fit 门同构）的候选除名；候选空 → None（EAS 回退普通负载
/// 均衡——overutil/无 EM 同构退路）。
///
/// utils 按 CPU 编号索引（与 EmDomain.cpu_mask 同轴）；不属于任何域的
/// CPU 不候选（其 util 也不入任何域能耗账）。overutil **系统级门控在
/// 调用侧**（`berry_emface::overutil_judgment`——任一核超阈即整域让位
/// 负载均衡，sched-energy.rst §5；本函数不做系统级判断）。
pub fn eas_pick_cpu(
    domains: &[EmDomain],
    utils: &[u32],
    task_util: u32,
    prev_cpu: usize,
) -> Option<usize> {
    eas_pick_cpu_llc(domains, utils, task_util, prev_cpu, 0, 0)
}

/// **CP-19 EAS 域内同 LLC 优先（Wave 2CX）**：[`eas_pick_cpu`] 的 LLC 感知形。
///
/// 语义与 [`eas_pick_cpu`] 同构，唯一差异在**域内候选平局**：
/// - `llc_mask` 的 bit i = CPU i 与 prev 共享 LLC；
/// - 域内 spare capacity 平局时**同 LLC 者胜**（跨 LLC 只在严格更大 spare
///   capacity 时才赢——负载优先，locality 只做 tie-breaker，不做硬过滤）；
/// - `llc_mask == 0`（无拓扑数据）或全 1（单 LLC 域——QEMU 形）时与旧函数
///   逐位等价（host 全表对拍钉板）。
///
/// **CP-19 reserved 位（Wave 2CY）**：`reserved_mask` 的 bit i = CPU i 保留
/// 给 housekeeping / advisor——**保留核不进候选集**（EAS 放置全绕行）。
///
/// 生产消费点 = `sched::eas_pick_place`（EAS 放置决策面）。
pub fn eas_pick_cpu_llc(
    domains: &[EmDomain],
    utils: &[u32],
    task_util: u32,
    prev_cpu: usize,
    llc_mask: u32,
    reserved_mask: u32,
) -> Option<usize> {
    eas_pick_cpu_llc_bounded(domains, utils, task_util, prev_cpu, llc_mask, reserved_mask, None)
}

/// 有实时容量时，旧归属和新候选都必须放得下新增工作；不改写 OPP 表或原有域负载。
/// None 保留旧静态接口的任务单体容量语义。容量切片缺项不能成为候选。
pub fn eas_pick_cpu_llc_bounded(
    domains: &[EmDomain], utils: &[u32], task_util: u32, prev_cpu: usize,
    llc_mask: u32, reserved_mask: u32, capacities: Option<&[u32]>,
) -> Option<usize> {
    eas_pick_cpu_llc_limited(domains, utils, task_util, prev_cpu, llc_mask, reserved_mask, capacities, &[], None)
}

// 频率上限落在两个点之间时，采用不超过上限的最高功耗点；低于首点沿用
// 记账模型的最低点。只影响能耗及 DSU 档差，不用离散档位替换连续容量判断。
fn scoring_top(d: &EmDomain, ceiling: u32) -> usize {
    let last = d.npoints.saturating_sub(1);
    if ceiling == u32::MAX { return last; }
    d.points[..d.npoints].partition_point(|pt| pt.freq_khz <= ceiling).saturating_sub(1)
}

/// 物理频域与 ceilings_khz 按相同次序压紧，未指定上限的域按原始表评分。
#[allow(clippy::too_many_arguments)]
pub fn eas_pick_cpu_llc_limited(
    domains: &[EmDomain], utils: &[u32], task_util: u32, prev_cpu: usize,
    llc_mask: u32, reserved_mask: u32, capacities: Option<&[u32]>, ceilings_khz: &[u32],
    own_utils: Option<&[u32]>,
) -> Option<usize> {
    let available = |d: &EmDomain, cpu: usize| -> Option<u32> {
        if reserved_mask & (1 << cpu) != 0 { return None; }
        let peak = em_max_capacity_of(d);
        let cap = match capacities {
            Some(caps) => peak.min(*caps.get(cpu)?),
            None => peak,
        };
        let spare = spare_capacity(cap, utils[cpu]);
        // 设计律（pick_cpu_laws 钉板，Linux Example 2）：域顶容量门控、余量只排序——无 capacities 时
        // 允许 task > spare 落域（600 的任务可落余量 524 的 CPU3）；只有传了 capacities（限频/限额）
        // 才按 spare 门控。2026-11 曾改成无条件余量门，被钉板夹具否决——不是疏漏，是律。
        if cap == 0 || task_util > cap || (capacities.is_some() && task_util > spare) { return None; }
        Some(spare)
    };
    // 域归属：首个含该位且表非空的域；cpu ≥ utils.len() 或 ≥ 32 或无域
    // → None（cpu_mask u32 口径上限——v1 NR_CPU=2，泛化留 CP-19 拓扑演进）。
    let domain_of = |cpu: usize| -> Option<usize> {
        if cpu >= utils.len() || cpu >= 32 {
            return None;
        }
        domains
            .iter()
            .position(|d| d.npoints > 0 && d.cpu_mask & (1u32 << cpu) != 0)
    };
    // 候选资格 = 有域且放得下（task_util ≤ 域顶容量）。
    let eligible = |cpu: usize| -> Option<usize> {
        let di = domain_of(cpu)?;
        available(&domains[di], cpu)?;
        Some(di)
    };
    let score = |di: usize, cpu: usize| -> i64 {
        let domain = &domains[di];
        let ceiling = ceilings_khz.get(di).copied().unwrap_or(u32::MAX);
        let mut capped;
        let table = if ceiling == u32::MAX { domain } else {
            capped = *domain;
            capped.npoints = scoring_top(domain, ceiling) + 1;
            &capped
        };
        energy_diff_uw(table, utils, task_util, cpu).expect("资格门内 diff 必 Some")
    };
    // prev 先入座（平局保护——后来者须严格更省才替换）。
    let mut best: Option<(usize, i64)> = None;
    if let Some(di) = eligible(prev_cpu) {
        best = Some((prev_cpu, score(di, prev_cpu)));
    }
    for (di, d) in domains.iter().enumerate() {
        if d.npoints == 0 || task_util > em_max_capacity_of(d) {
            continue; // 无据/放不下：本域不候选
        }
        // 域内候选：spare capacity 最大者（平局最小编号）。
        let mut cand: Option<(usize, u32)> = None;
        for cpu in 0..utils.len().min(32) {
            if d.cpu_mask & (1u32 << cpu) == 0 {
                continue;
            }
            let Some(sp) = available(d, cpu) else { continue };
            let cpu_same_llc = llc_mask & (1u32 << cpu) != 0;
            // 平局按自身 util 取更空的线程：SMT 下同胞忙会让两个线程的（有效）余量相同，若此时往
            // 忙线程上叠任务而同胞线程空着，就是两个任务分时一个超线程、另一个闲着——严格更差。
            let own = |c: usize| own_utils.map_or(utils[c], |o| o[c]);
            match cand {
                None => cand = Some((cpu, sp)),
                Some((bcpu, best_sp)) => {
                    let best_same_llc = llc_mask & (1u32 << bcpu) != 0;
                    if sp > best_sp
                        || (sp == best_sp && own(cpu) < own(bcpu))
                        || (sp == best_sp && own(cpu) == own(bcpu) && cpu_same_llc && !best_same_llc)
                    {
                        cand = Some((cpu, sp));
                    }
                }
            }
        }
        if let Some((cpu, _)) = cand {
            consider(&mut best, cpu, score(di, cpu));
        }
    }
    best.map(|(cpu, _)| cpu)
}

// ---- Scheduler v2.0 4 阶异构物理能量模型与 EAS v2 引擎 ----

/// 旗舰移动 SoC 4 阶异构参考表（1 Prime + 1 Big + 2 Mid + 4 Little，共 8 核 4 域）：
/// - Domain 0（Little，CPU0..3，cap 320）
/// - Domain 1（Mid，   CPU4..5，cap 640）
/// - Domain 2（Big，   CPU6，   cap 850）
/// - Domain 3（Prime， CPU7，   cap 1024）
///
/// 每域 4 个严格升序且能效代价严格递升的 OPP（经 [`prune_inefficient_opps`] 验证零低效档）。
pub const FLAGSHIP_1_3_4_DOMAINS: [EmDomain; 4] = [
    EmDomain::from_points(
        0b0000_1111,
        &[
            EmPoint { freq_khz: 600_000, power_mw: 18, capacity: 100 },
            EmPoint { freq_khz: 1_000_000, power_mw: 42, capacity: 170 },
            EmPoint { freq_khz: 1_400_000, power_mw: 80, capacity: 240 },
            EmPoint { freq_khz: 1_800_000, power_mw: 150, capacity: 320 },
        ],
    ),
    EmDomain::from_points(
        0b0011_0000,
        &[
            EmPoint { freq_khz: 800_000, power_mw: 75, capacity: 220 },
            EmPoint { freq_khz: 1_400_000, power_mw: 185, capacity: 380 },
            EmPoint { freq_khz: 2_000_000, power_mw: 380, capacity: 520 },
            EmPoint { freq_khz: 2_400_000, power_mw: 650, capacity: 640 },
        ],
    ),
    EmDomain::from_points(
        0b0100_0000,
        &[
            EmPoint { freq_khz: 1_000_000, power_mw: 180, capacity: 340 },
            EmPoint { freq_khz: 1_700_000, power_mw: 420, capacity: 540 },
            EmPoint { freq_khz: 2_300_000, power_mw: 820, capacity: 710 },
            EmPoint { freq_khz: 2_800_000, power_mw: 1350, capacity: 850 },
        ],
    ),
    EmDomain::from_points(
        0b1000_0000,
        &[
            EmPoint { freq_khz: 1_200_000, power_mw: 350, capacity: 450 },
            EmPoint { freq_khz: 2_000_000, power_mw: 850, capacity: 680 },
            EmPoint { freq_khz: 2_700_000, power_mw: 1650, capacity: 860 },
            EmPoint { freq_khz: 3_200_000, power_mw: 2800, capacity: 1024 },
        ],
    ),
];

/// 与 [`FLAGSHIP_1_3_4_DOMAINS`] 并行的 4 阶簇扩展物理功耗元数据（静态漏电 / 唤醒 / 电源轨 / DSU）。
pub const FLAGSHIP_1_3_4_EXT: [ClusterPowerExt; 4] = [
    ClusterPowerExt {
        tier: ClusterTier::Little,
        tier_explicit: true,
        cache_domain: 0,
        opp_domain: 0,
        static_mw_per_cpu: 5,
        idle_wake_uj: 5_000,
        cluster_rail_wake_uj: 25_000,
        dsu_mw_step: 4,
    },
    ClusterPowerExt {
        tier: ClusterTier::Mid,
        tier_explicit: true,
        cache_domain: 1,
        opp_domain: 1,
        static_mw_per_cpu: 20,
        idle_wake_uj: 15_000,
        cluster_rail_wake_uj: 80_000,
        dsu_mw_step: 12,
    },
    ClusterPowerExt {
        tier: ClusterTier::Big,
        tier_explicit: true,
        cache_domain: 2,
        opp_domain: 2,
        static_mw_per_cpu: 45,
        idle_wake_uj: 35_000,
        cluster_rail_wake_uj: 180_000,
        dsu_mw_step: 25,
    },
    ClusterPowerExt {
        tier: ClusterTier::Prime,
        tier_explicit: true,
        cache_domain: 3,
        opp_domain: 3,
        static_mw_per_cpu: 90,
        idle_wake_uj: 60_000,
        cluster_rail_wake_uj: 320_000,
        dsu_mw_step: 45,
    },
];

/// 对称 8 核 PC/桌面单域参考表（CPU0..7 共享同质 1024 满格算力，触发 EAS v2 对称快路径）。
pub const SYMMETRIC_8C_DOMAINS: [EmDomain; 1] = [EmDomain::from_points(
    0x00FF,
    &[
        EmPoint { freq_khz: 1_200_000, power_mw: 180, capacity: 320 },
        EmPoint { freq_khz: 2_000_000, power_mw: 420, capacity: 560 },
        EmPoint { freq_khz: 3_000_000, power_mw: 950, capacity: 800 },
        EmPoint { freq_khz: 4_000_000, power_mw: 1800, capacity: 1024 },
    ],
)];

/// 任务微架构特征提示（PMU IPC / LLC miss 画像或显式标注）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicroarchHint {
    Unknown,
    Balanced,
    ComputeBound,
    MemoryBound,
}

/// 全局调度能效/性能情景模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedProfileMode {
    UltraSaver,
    Balanced,
    Performance,
    Gaming,
}

/// EAS v2 选核上下文（零堆分配借用视图，全整数定点语义）。
#[derive(Debug, Clone, Copy)]
pub struct EasPickV2Ctx<'a> {
    /// 各性能域能量模型。
    pub domains: &'a [EmDomain],
    /// 与 `domains` 并行的簇扩展功耗参数；较短或为空时缺失项回退 [`ClusterPowerExt::ZERO`]。
    pub ext: &'a [ClusterPowerExt],
    /// per-CPU 任务外底景不变利用率（0..=1024，最多 [`MAX_CPUS_V2`] 核）。
    pub utils: &'a [u32],
    /// per-CPU 有效容量（已扣除热节流压力与 RT/IRQ 占用）。
    pub cap_eff: &'a [u32],
    /// 当前空闲 CPU 位图（bit i = 1 表示 CPU i 处于 idle 状态）。
    pub cpu_idle_mask: u32,
    /// 待放置任务的利用率（0..=1024）。
    pub task_util: u32,
    /// UClamp 下限（0..=1024）。
    pub uclamp_min: u32,
    /// UClamp 上限（0..=1024）。
    pub uclamp_max: u32,
    /// 任务上次运行的 CPU 编号。
    pub prev_cpu: usize,
    /// 微架构画像提示。
    pub microarch: MicroarchHint,
    /// 调度情景模式。
    pub mode: SchedProfileMode,
    /// 延迟敏感标记（LC / FrameToken / 交互唤醒 → OpenUp 模式）。
    pub latency_sensitive: bool,
    /// Wave 2BO：任务 EPP 性能位（`EppHint::Perf` → OpenUp 软偏置；
    /// `Efficiency` 缺省 false = 零漂移）。与 `latency_sensitive` 语义正交：
    /// 前者是「能量/性能倾向」，后者是「唤醒时机敏感」；两者都只做
    /// OpenUp 的触发条件，不改 uclamp / microarch / 过载回退的既有判序。
    pub epp_perf: bool,
}

/// 含 1.25x schedutil 裕量（`util + (util >> 2)`）的最低够用 OPP 下标查询。
#[inline]
pub fn eff_opp_index_headroom(d: &EmDomain, util: u32) -> Option<usize> {
    let boosted = util.saturating_add(util >> 2);
    eff_opp_index(d, boosted)
}

/// EAS v2 物理能量感知选核引擎：
/// - 对称 PC 拓扑零能耗积分快路径（`prev_cpu` 空闲直选，否则最低 util 且平局留 `prev_cpu`）；
/// - 异构 2/3/4 阶拓扑融合 UClamp、热容量倒挂（`cap_eff`）、无 1024 截断失真的加和容纳判据、
///   `MemoryBound` 超大核守卫、1.25x headroom 动态 $C V^2 f$（含同域兄弟乘客税）、活跃静态漏电、
///   Compact/OpenUp 电源轨门控与共享 L3/DSU 互联边际功耗；
/// - 过载（无核严格 fit）时按最大有效余量 `cap_eff[cpu] - utils[cpu]` 回退，并在 Big/Mid
///   仍有余量时继续尊重 `MemoryBound` 避让超大核约束。
pub fn eas_pick_cpu_v2(ctx: &EasPickV2Ctx<'_>) -> Option<usize> {
    eas_pick_cpu_v2_limited(ctx, 0, &[])
}

/// **Wave 2DG（CP-19 EAS v2 保留核全绕行）**：[`eas_pick_cpu_v2`] 的保留核
/// 感知形——`reserved_mask` 的 bit i = CPU i 保留给 housekeeping / advisor，
/// **保留核不进候选集**（对称快路径 / 严格 fit / 过载回退三段全绕行；
/// 全候选皆保留 → `None` 回退负载均衡，与 place / LB / 偷取 / 唤醒迁核
/// 四路全绕行同律）。**保留核仍计入域能耗底景**（`score_candidate` 内的
/// 域内最大/加和负载不剔除——保留核上的 housekeeping 负载真实抬 OPP，
/// 剔除会让能量比较失真；只挡「把新任务放上去」这一件事）。
pub fn eas_pick_cpu_v2_reserved(
    ctx: &EasPickV2Ctx<'_>,
    reserved_mask: u32,
) -> Option<usize> {
    eas_pick_cpu_v2_limited(ctx, reserved_mask, &[])
}

/// v2 域级功耗评分上限，按 ctx.domains 顺序给定；空切片保留未限频评分。
pub fn eas_pick_cpu_v2_limited(ctx: &EasPickV2Ctx<'_>, reserved_mask: u32, ceilings_khz: &[u32]) -> Option<usize> {
    let nr_cpus = ctx.utils.len().min(MAX_CPUS_V2);
    if nr_cpus == 0 || ctx.domains.is_empty() {
        return None;
    }

    let cpu_range_mask: u32 = if nr_cpus >= 32 {
        u32::MAX
    } else {
        (1u32 << nr_cpus) - 1
    };
    let mut valid_mask: u32 = 0;
    for d in ctx.domains {
        if d.npoints > 0 {
            valid_mask |= d.cpu_mask & cpu_range_mask;
        }
    }
    if valid_mask == 0 {
        return None;
    }
    // Wave 2DG（CP-19 EAS v2 保留核全绕行）：候选集 = 在线域并集 − 保留核。
    // 全候选皆保留 → None（回退负载均衡，与 place / LB / 偷取 / 唤醒迁核
    // 四路全绕行同律）。保留核仍计入域能耗底景（score_candidate 内的
    // 域内最大/加和负载不剔除——保留核上的 housekeeping 负载真实抬 OPP）。
    let candidate_mask = valid_mask & !reserved_mask;
    if candidate_mask == 0 {
        return None;
    }

    // 1. 对称 PC 快路径：零能量积分开销（仅当静态域对称且在线核有效算力一致时启用；跳过 cap_eff==0 离线核）。
    // 一次遍历候选位，同时检查动态对称性并记录最低负载。即使旧归属空闲，
    // 也必须先验证所有有效核等容；遇到差异立刻放弃临时结果，走异构评分。
    if is_symmetric_domains(ctx.domains) {
        let mut bits = candidate_mask;
        let mut common = 0;
        let mut best = None;
        let mut symmetric = true;
        while bits != 0 {
            let cpu = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let cap = ctx.cap_eff.get(cpu).copied().unwrap_or(1024);
            if cap == 0 { continue; }
            if common != 0 && common != cap {
                symmetric = false;
                break;
            }
            common = cap;
            let home = cpu == ctx.prev_cpu;
            let idle = ctx.cpu_idle_mask & (1 << cpu) != 0;
            // 空闲原核优先；否则先看负载，同载依次偏好原核、空闲、低编号。
            let key = (!(home && idle), ctx.utils[cpu], !home, !idle, cpu);
            if best.is_none_or(|prior| key < prior) { best = Some(key); }
        }
        if symmetric { return best.map(|key| key.4); }
    }

    // 2. UClamp 有效需求与加和负载。
    let umax = ctx.uclamp_max.min(1024);
    let umin = ctx.uclamp_min.min(umax);
    let eff_demand = ctx.task_util.min(umax).max(umin);
    let add_util = if ctx.uclamp_max < 1024 {
        ctx.task_util.min(umax)
    } else {
        ctx.task_util
    };

    let ext_of = |di: usize| -> ClusterPowerExt {
        ctx.ext.get(di).copied().unwrap_or(ClusterPowerExt::ZERO)
    };
    let cap_of = |d: &EmDomain, cpu: usize| -> u32 {
        ctx.cap_eff
            .get(cpu)
            .copied()
            .unwrap_or_else(|| em_max_capacity_of(d))
    };
    let cpu_fits = |d: &EmDomain, cpu: usize| -> bool {
        // Wave 2DG（CP-19 EAS v2 保留核全绕行）：保留核不做宿主候选。
        if (reserved_mask & (1u32 << cpu)) != 0 {
            return false;
        }
        let cap = cap_of(d, cpu);
        cap > 0
            && (eff_demand as u64) * 1024 <= (cap as u64) * (OVERUTIL_THRESHOLD as u64)
            && ctx.utils[cpu].saturating_add(add_util) <= cap
    };

    // 3. Microarch Prime Guard：MemoryBound 且存在非 Prime 域严格 fit 时，完全跳过 Prime 域。
    let mut non_prime_can_fit = false;
    if ctx.microarch == MicroarchHint::MemoryBound {
        'scan_non_prime: for (di, d) in ctx.domains.iter().enumerate() {
            if d.npoints == 0 || ext_of(di).tier == ClusterTier::Prime {
                continue;
            }
            let mut bits = d.cpu_mask & candidate_mask;
            while bits != 0 {
                let cpu = bits.trailing_zeros() as usize;
                bits &= bits - 1;
                if cpu_fits(d, cpu) {
                    non_prime_can_fit = true;
                    break 'scan_non_prime;
                }
            }
        }
    }
    let skip_prime_strict = ctx.microarch == MicroarchHint::MemoryBound && non_prime_can_fit;

    let open_up = ctx.latency_sensitive
        || ctx.epp_perf
        || matches!(
            ctx.mode,
            SchedProfileMode::Performance | SchedProfileMode::Gaming
        );

    // 同一频域的候选共享放置前 OPP、背景能耗和电源轨状态。每次决策局部计算，
    // 不跨快照缓存；保留核仍计入背景，只有候选集合排除它们。
    struct Baseline {
        peak: u32,
        sum: u128,
        opp: usize,
        top: usize,
        dynamic: i128,
        all_idle: bool,
    }
    let baseline = |d: &EmDomain, di: usize| -> Option<Baseline> {
        let mut bits = d.cpu_mask & cpu_range_mask;
        let mut peak = 0;
        let mut sum = 0u128;
        let mut all_idle = true;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            peak = peak.max(ctx.utils[i]);
            sum += u128::from(ctx.utils[i]);
            if !open_up && ctx.cpu_idle_mask & (1 << i) == 0 && cap_of(d, i) > 0 {
                all_idle = false;
            }
        }
        let top = scoring_top(d, ceilings_khz.get(di).copied().unwrap_or(u32::MAX));
        let opp = eff_opp_index_headroom(d, peak)?.min(top);
        let point = &d.points[opp];
        let dynamic = ((sum * u128::from(point.power_mw) * 1000) / u128::from(point.capacity.max(1)))
            .min(i64::MAX as u128) as i128;
        Some(Baseline { peak, sum, opp, top, dynamic, all_idle })
    };
    let score_candidate = |di: usize, cpu: usize, base: &Baseline| -> Option<i64> {
        let d = &ctx.domains[di];
        let ext = ext_of(di);
        // 新增负载只能非减，故无需重新搜索次大值。保留 u32 饱和加的原语义。
        let prior = ctx.utils[cpu];
        let added = prior.saturating_add(add_util);
        let max_a = base.peak.max(added.max(eff_demand));
        let sum_a = base.sum + u128::from(added - prior);
        let opp_b_idx = base.opp;
        let opp_a_idx = eff_opp_index_headroom(d, max_a)?.min(base.top);
        let opp_a = &d.points[opp_a_idx];
        let dyn_b = base.dynamic;
        let dyn_a = ((sum_a * (opp_a.power_mw as u128) * 1000) / (opp_a.capacity.max(1) as u128))
            .min(i64::MAX as u128) as i128;
        let dyn_delta = dyn_a - dyn_b;

        let cpu_is_idle = (ctx.cpu_idle_mask & (1u32 << cpu)) != 0;

        // (b) 活跃静态漏电（唤醒空闲 CPU 时支付）。
        let static_delta: i128 = if cpu_is_idle {
            (ext.static_mw_per_cpu as i128) * 1000
        } else {
            0
        };

        // (d) 共享 L3/DSU 互联边际功耗增量（域 OPP 抬升时支付）。
        let dsu_delta: i128 = if opp_a_idx > opp_b_idx {
            (ext.dsu_mw_step as i128) * ((opp_a_idx - opp_b_idx) as i128) * 1000
        } else {
            0
        };

        // (c) Compact 电源轨门控惩罚 vs OpenUp 空闲高算力低延迟偏好。
        let mode_adj: i128 = if !open_up {
            let wake_pen = if cpu_is_idle {
                ext.idle_wake_uj as i128
            } else {
                0
            };
            let rail_pen = if base.all_idle {
                let scale: i128 = if ctx.mode == SchedProfileMode::UltraSaver {
                    2
                } else {
                    1
                };
                (ext.cluster_rail_wake_uj as i128) * scale
            } else {
                0
            };
            wake_pen + rail_pen
        } else {
            let spare_eff = cap_of(d, cpu).saturating_sub(ctx.utils[cpu]) as i128;
            let idle_bonus: i128 = if cpu_is_idle { 250_000 } else { 0 };
            -(spare_eff * 2000 + idle_bonus)
        };

        let total = (dyn_delta + static_delta + dsu_delta + mode_adj)
            .clamp(i64::MIN as i128, i64::MAX as i128) as i64;
        Some(total)
    };

    let domain_of = |cpu: usize| -> Option<usize> {
        if cpu >= nr_cpus {
            return None;
        }
        ctx.domains
            .iter()
            .position(|d| d.npoints > 0 && (d.cpu_mask & (1u32 << cpu)) != 0)
    };

    // 先筛严格 fit，再按域评分。无可行候选的域不查 OPP。prev 原先先入座，
    // 现在同分时显式优先其首个归属域，避免把它的整域能耗再算一遍。
    let prev_domain = domain_of(ctx.prev_cpu);
    let mut best: Option<(usize, i64)> = None;
    for (di, d) in ctx.domains.iter().enumerate() {
        if d.npoints == 0 || (skip_prime_strict && ext_of(di).tier == ClusterTier::Prime) {
            continue;
        }
        let mut bits = d.cpu_mask & candidate_mask;
        let mut base = None;
        while bits != 0 {
            let cpu = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if !cpu_fits(d, cpu) { continue; }
            if base.is_none() {
                base = baseline(d, di);
            }
            let Some(ref stats) = base else { break };
            if let Some(sc) = score_candidate(di, cpu, stats) {
                if cpu == ctx.prev_cpu && prev_domain == Some(di) && best.is_some_and(|(_, v)| v == sc) {
                    best = Some((cpu, sc));
                } else {
                    consider(&mut best, cpu, sc);
                }
            }
        }
    }

    if let Some((cpu, _)) = best {
        return Some(cpu);
    }

    // 5. 过载回退阶段：按最大有效余量 `cap_eff[cpu] - utils[cpu]` 选核；
    //    MemoryBound 且存在 Big/Mid 有余量时避让 Prime。
    // 只走在场候选位。并行维护全域和非 Prime 最佳项，避免为 MemoryBound
    // 先扫一次全表再从头重选。严格大于才替换，保留域序及同域低编号平局律。
    let memory = ctx.microarch == MicroarchHint::MemoryBound;
    let mut avoid_prime = false;
    let mut best_all = None;
    let mut best_other = None;
    let rank = |best: &mut Option<(usize, (u32, bool, u32))>, cpu, key| {
        if best.is_none_or(|(_, prior)| key > prior) { *best = Some((cpu, key)); }
    };
    for (di, d) in ctx.domains.iter().enumerate() {
        if d.npoints == 0 { continue; }
        let tier = ext_of(di).tier;
        let mut bits = d.cpu_mask & candidate_mask;
        while bits != 0 {
            let cpu = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let cap = cap_of(d, cpu);
            if cap == 0 { continue; }
            let spare = cap.saturating_sub(ctx.utils[cpu]);
            let key = (spare, cpu == ctx.prev_cpu && prev_domain == Some(di), cap);
            rank(&mut best_all, cpu, key);
            if memory && tier != ClusterTier::Prime {
                avoid_prime |= spare != 0 && matches!(tier, ClusterTier::Mid | ClusterTier::Big);
                rank(&mut best_other, cpu, key);
            }
        }
    }
    (if avoid_prime { best_other } else { best_all }).map(|(cpu, _)| cpu)
}

/// 乘客效应（Passenger-Effect）拆分疏散检测：
/// 当共享 OPP 域内同时存在重载核（`max_u`）与轻载活跃兄弟核（`min_u > 0` 且
/// `max_u >= 2 * min_u`，同时域 OPP 相对 `min_u` 自身 OPP 跳升 `>= 2` 档），且另一更低
/// 能效代价（更低 OPP）域内存在核可在不抬升目标域 OPP 且满足 `cap_eff` 容纳门的前提下
/// 承接 `min_u` 时，返回 `Some((passenger_cpu, target_cpu))`。
pub fn detect_passenger_split(
    domains: &[EmDomain],
    utils: &[u32],
    cap_eff: &[u32],
) -> Option<(usize, usize)> {
    let nr_cpus = utils.len().min(MAX_CPUS_V2);
    if nr_cpus == 0 || domains.len() < 2 {
        return None;
    }

    let cap_of = |d: &EmDomain, cpu: usize| -> u32 {
        cap_eff
            .get(cpu)
            .copied()
            .unwrap_or_else(|| em_max_capacity_of(d))
    };

    for (src_di, src_d) in domains.iter().enumerate() {
        if src_d.npoints == 0 {
            continue;
        }
        let mut max_u = 0u32;
        let mut passenger: Option<(usize, u32)> = None;
        for cpu in 0..nr_cpus {
            if (src_d.cpu_mask & (1u32 << cpu)) == 0 {
                continue;
            }
            let u = utils[cpu];
            if u > max_u {
                max_u = u;
            }
            if u > 0 && passenger.map_or(true, |(_, pu)| u < pu) {
                passenger = Some((cpu, u));
            }
        }

        let (passenger_cpu, min_u) = match passenger {
            Some(p) => p,
            None => continue,
        };
        if max_u < min_u.saturating_mul(2) {
            continue;
        }

        let src_opp_idx = match eff_opp_index_headroom(src_d, max_u) {
            Some(idx) => idx,
            None => continue,
        };
        let own_opp_idx = match eff_opp_index_headroom(src_d, min_u) {
            Some(idx) => idx,
            None => continue,
        };
        if src_opp_idx < own_opp_idx.saturating_add(2) {
            continue;
        }
        let src_opp_cost = em_cost_of(&src_d.points[src_opp_idx]);

        let mut best_target: Option<(usize, u64, u32)> = None;
        for (dst_di, dst_d) in domains.iter().enumerate() {
            if dst_di == src_di || dst_d.npoints == 0 {
                continue;
            }
            let mut dst_max_b = 0u32;
            for cpu in 0..nr_cpus {
                if (dst_d.cpu_mask & (1u32 << cpu)) != 0 && utils[cpu] > dst_max_b {
                    dst_max_b = utils[cpu];
                }
            }
            let dst_opp_b = match eff_opp_index_headroom(dst_d, dst_max_b) {
                Some(idx) => idx,
                None => continue,
            };
            let dst_opp_cost = em_cost_of(&dst_d.points[dst_opp_b]);
            if dst_opp_cost >= src_opp_cost {
                continue;
            }

            for target_cpu in 0..nr_cpus {
                if (dst_d.cpu_mask & (1u32 << target_cpu)) == 0 {
                    continue;
                }
                let cap_t = cap_of(dst_d, target_cpu);
                if cap_t == 0 {
                    continue;
                }
                if (min_u as u64) * 1024 > (cap_t as u64) * (OVERUTIL_THRESHOLD as u64) {
                    continue;
                }
                let u_after = utils[target_cpu].saturating_add(min_u);
                if u_after > cap_t {
                    continue;
                }
                let dst_max_a = dst_max_b.max(u_after);
                let dst_opp_a = match eff_opp_index_headroom(dst_d, dst_max_a) {
                    Some(idx) => idx,
                    None => continue,
                };
                if dst_opp_a != dst_opp_b {
                    continue;
                }
                let spare = cap_t.saturating_sub(utils[target_cpu]);
                match best_target {
                    None => best_target = Some((target_cpu, dst_opp_cost, spare)),
                    Some((_, b_cost, b_spare)) => {
                        if dst_opp_cost < b_cost || (dst_opp_cost == b_cost && spare > b_spare) {
                            best_target = Some((target_cpu, dst_opp_cost, spare));
                        }
                    }
                }
            }
        }

        if let Some((target_cpu, _, _)) = best_target {
            return Some((passenger_cpu, target_cpu));
        }
    }

    None
}

// ---- 表驱动钉板（host 测——任务书三面：表完整性/归一/打分单调）----

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(freq: u32, power: u32, cap: u32) -> EmPoint {
        EmPoint { freq_khz: freq, power_mw: power, capacity: cap }
    }

    /// Linux sched-energy.rst Example 2 对照表（cfg(test) fixture——容量/
    /// 功耗取文档原表，freq 推断填充（能量律只用容量/功耗，数值无物理
    /// 含义）；little 域 CPU0-1、big 域 CPU2-3）。
    fn linux_example_tables() -> (EmDomain, EmDomain) {
        let little = em_domain_from(
            0b0011,
            &[
                pt(250_000, 50, 170),
                pt(500_000, 150, 341),
                pt(1_000_000, 300, 512),
            ],
        )
        .expect("little 三点升序表装配须 Some");
        let big = em_domain_from(
            0b1100,
            &[
                pt(500_000, 400, 512),
                pt(750_000, 800, 768),
                pt(1_000_000, 1700, 1024),
            ],
        )
        .expect("big 三点升序表装配须 Some");
        (little, big)
    }

    /// 表完整性：QEMU 两表 + Linux 对照表全过形状执法（emface 单源），
    /// 且频率/容量/功耗三列各自严格升序、容量 ≤ 1024（能量律单调前提）。
    #[test]
    fn table_shape_complete() {
        let (little, big) = linux_example_tables();
        let tables = [(&QEMU_VIRT_SINGLE, 0usize), (&QEMU_VIRT_DUAL, 0), (&little, 0), (&big, 1)];
        for (d, idx) in tables {
            let pts = &d.points[..d.npoints];
            assert!(em_shape_ok(idx, d.cpu_mask, pts), "mask {:#b} 须过形状执法", d.cpu_mask);
            assert!(!pts.is_empty());
            for w in pts.windows(2) {
                assert!(w[0].freq_khz < w[1].freq_khz, "频率须严格升序");
                assert!(w[0].capacity < w[1].capacity, "容量须严格升序（能量律前提）");
                assert!(w[0].power_mw < w[1].power_mw, "功耗须严格升序（能量律前提）");
            }
            for p in pts {
                assert!(p.capacity <= 1024, "容量 1024 归一上界");
                assert!(p.freq_khz > 0 && p.power_mw > 0);
            }
            // 尾槽零填充不变量（em_domain_from 装配面——QEMU 常量表同核）。
            for i in d.npoints..EM_POINTS_MAX {
                assert_eq!(d.points[i], EmPoint::ZERO, "尾槽须零填充");
            }
        }
    }

    /// 容量 1024 归一：最高频点容量 = 满格（QEMU 单/双核同 1024；Linux
    /// 对照 big=1024、little=512 恰半格——「1024 = 系统最强核满格」的
    /// 相对尺度，sched-energy.rst §3 同口径）。
    #[test]
    fn capacity_1024_normalization() {
        let (little, big) = linux_example_tables();
        assert_eq!(em_max_capacity_of(&QEMU_VIRT_DUAL), 1024);
        assert_eq!(em_max_capacity_of(&QEMU_VIRT_SINGLE), 1024);
        assert_eq!(em_max_capacity_of(&big), 1024);
        assert_eq!(em_max_capacity_of(&little), 512, "小核顶 = 大核一半（文档原值）");
        // 极值读面（emface 单源）与容量投影一致性。
        assert_eq!(capacity_for_util(&QEMU_VIRT_DUAL, 0), 400);
        assert_eq!(capacity_for_util(&QEMU_VIRT_DUAL, 401), 750);
        assert_eq!(capacity_for_util(&QEMU_VIRT_DUAL, 5000), 1024, "超顶钳顶档");
        assert_eq!(capacity_for_util(&EmDomain::EMPTY, 100), 0, "空域无据");
    }

    /// QEMU 表逐位钉值——同步义务守卫（sched/src/em.rs:102-111 现役表
    /// 镜像；sched 侧改表不同步此处即咬）。
    #[test]
    fn qemu_values_pinned() {
        let pts = [
            pt(250_000, 5, 400),
            pt(500_000, 15, 750),
            pt(1_000_000, 50, 1024),
        ];
        assert_eq!(QEMU_VIRT_DUAL.cpu_mask, 0b11);
        assert_eq!(QEMU_VIRT_DUAL.npoints, 3);
        assert_eq!(&QEMU_VIRT_DUAL.points[..3], &pts);
        assert_eq!(QEMU_VIRT_SINGLE.cpu_mask, 0b1);
        assert_eq!(QEMU_VIRT_SINGLE.npoints, 3);
        assert_eq!(&QEMU_VIRT_SINGLE.points[..3], &pts);
    }

    /// 最低够用档边界：0 → 首档；恰在档容量上 → 本档（非次档）；超一 →
    /// 次档；超顶 → 顶档钳位；空域 → None；余量查询饱和下界。
    #[test]
    fn eff_opp_boundaries() {
        let d = &QEMU_VIRT_DUAL;
        assert_eq!(eff_opp_index(d, 0), Some(0));
        assert_eq!(eff_opp_index(d, 400), Some(0), "恰在容量 400 上 → 首档");
        assert_eq!(eff_opp_index(d, 401), Some(1));
        assert_eq!(eff_opp_index(d, 750), Some(1));
        assert_eq!(eff_opp_index(d, 751), Some(2));
        assert_eq!(eff_opp_index(d, 1024), Some(2));
        assert_eq!(eff_opp_index(d, u32::MAX), Some(2), "超顶钳顶档");
        assert_eq!(eff_opp_index(&EmDomain::EMPTY, 1), None);
        assert_eq!(spare_capacity(1024, 300), 724);
        assert_eq!(spare_capacity(1024, 2000), 0, "余量饱和下界 0");
        assert_eq!(spare_capacity(512, 512), 0);
    }

    /// cost 派生列（CP-09 EAS M2）：QEMU 表逐位钉值（5×1024/400=12.8 →
    /// 12 等）+ Linux 对照表 + 零容量钳 1 防御 + u32 顶值不溢出 + 派生
    /// 一致性（cost 与 power/capacity 比值弱同序——floor 单调）。
    #[test]
    fn cost_derived_column() {
        // QEMU 表（单/双核同点）：三档 cost 12/20/50。
        for d in [&QEMU_VIRT_DUAL, &QEMU_VIRT_SINGLE] {
            let costs: [u64; 3] = core::array::from_fn(|i| em_cost_of(&d.points[i]));
            assert_eq!(costs, [12, 20, 50], "QEMU 三点 cost（5120/400·15360/750·51200/1024 floor）");
        }
        // Linux Example 2 对照表：little 301/450/600、big 800/1066/1700。
        let (little, big) = linux_example_tables();
        let lc: [u64; 3] = core::array::from_fn(|i| em_cost_of(&little.points[i]));
        let bc: [u64; 3] = core::array::from_fn(|i| em_cost_of(&big.points[i]));
        assert_eq!(lc, [301, 450, 600], "little cost（50·150·300 ×1024/170·341·512）");
        assert_eq!(bc, [800, 1066, 1700], "big cost（400·800·1700 ×1024/512·768·1024）");
        // 零容量钳 1：ZERO 点 cost 0（power 0）；零容量正功耗点钳 1 分母
        // （能量记账无意义档的防御面——同 energy_of 纪律）。
        assert_eq!(em_cost_of(&EmPoint::ZERO), 0);
        assert_eq!(em_cost_of(&pt(100_000, 5, 0)), 5 * 1024, "capacity 0 钳 1");
        // u32 顶值不溢出（u64 中间积）：power=u32::MAX、capacity=1 → 顶值。
        assert_eq!(em_cost_of(&pt(1_000_000, u32::MAX, 1)), u32::MAX as u64 * 1024);
        // 派生一致性：cost 与 power/capacity 比值弱同序（floor 单调——
        // 比值小者 cost 不大；等比值可等 cost）。
        let pts = [
            QEMU_VIRT_DUAL.points[0],
            QEMU_VIRT_DUAL.points[1],
            QEMU_VIRT_DUAL.points[2],
            little.points[1],
            big.points[0],
        ];
        for w in pts.windows(2) {
            let (a, b) = (w[0], w[1]);
            let le = (a.power_mw as u64) * b.capacity as u64 <= (b.power_mw as u64) * a.capacity as u64;
            if le {
                assert!(em_cost_of(&a) <= em_cost_of(&b), "比值序 {a:?} ≤ {b:?} 须 cost 弱同序");
            }
        }
        // 能效语义锚：QEMU 表内低频点最能效（每单位产出功耗最低）——
        // cost 随频点单调升（功耗超线性 > 容量亚线性）。
        assert!(em_cost_of(&QEMU_VIRT_DUAL.points[0]) < em_cost_of(&QEMU_VIRT_DUAL.points[1]));
        assert!(em_cost_of(&QEMU_VIRT_DUAL.points[1]) < em_cost_of(&QEMU_VIRT_DUAL.points[2]));
    }

    /// Linux Example 2 数值锚（sched-energy.rst §4 三案例逐数复算）：任务
    /// P util=200、prev=CPU0。本面 utils = 任务外底景——little [200,100]
    /// （文档 CPU0 400 − P 200）、big [600,500] 不变；三案例总量 = 文档
    /// 1364/1437/1485（显示截断）的本面 floor 逐位值 1_365_774/1_438_801/
    /// 1_486_130 μW——同序且最小案例一致（Case 1 胜 = 放 CPU1）。
    #[test]
    fn linux_example2_anchor() {
        let (little, big) = linux_example_tables();
        // utils = 任务外系统底景（little CPU0-1、big CPU2-3；域账只计
        // mask 成员——头注口径）。
        let base = [200u32, 100, 600, 500];
        // 域级 OPP 选择锚：max_util 定档、sum_util 摊能（公式分量逐位）。
        assert_eq!(domain_energy_uw(&little, &base), 131_964); // opp(341,150): 300×150_000/341
        assert_eq!(domain_energy_uw(&big, &base), 1_145_833); // opp(768,800): 1100×800_000/768
        let mut c1u = base;
        c1u[1] += 200; // P 放 CPU1：little [200,300]
        assert_eq!(domain_energy_uw(&little, &c1u), 219_941); // opp(341,150): 500×150_000/341
        let mut c3u = base;
        c3u[0] += 200; // P 留 CPU0：little [400,100]
        assert_eq!(domain_energy_uw(&little, &c3u), 292_968); // opp(512,300): 500×300_000/512
        let mut c2u = base;
        c2u[3] += 200; // P 放 CPU3：big [600,700]
        assert_eq!(domain_energy_uw(&big, &c2u), 1_354_166); // opp(768,800): 1300×800_000/768
        // 三案例总量（文档 Case 1/3/2——放置 CPU1/留 CPU0/放 CPU3）。
        let c1 = 219_941 + 1_145_833;
        let c3 = 292_968 + 1_145_833;
        let c2 = 131_964 + 1_354_166;
        assert_eq!(c1, 1_365_774);
        assert_eq!(c3, 1_438_801);
        assert_eq!(c2, 1_486_130);
        assert!(c1 < c3 && c3 < c2, "三案例全序 c1 < c3 < c2（文档 1364<1437<1485 同序）");
        // 放置边际 = 案例差（任务外底景 + 候选放置——文档判据同构）。
        assert_eq!(energy_diff_uw(&little, &base, 200, 1), Some(87_977), "放 CPU1 增量最小");
        assert_eq!(energy_diff_uw(&little, &base, 200, 0), Some(161_004), "留 CPU0（prev）增量次之");
        assert_eq!(energy_diff_uw(&big, &base, 200, 3), Some(208_333), "放 CPU3 增量最大");
    }

    /// 打分单调：域能耗对单 CPU util 单调不减（OPP 内线性、跨档跳升——
    /// 功耗升序前提）；放置边际对 task_util 单调不减（1024 钳位后饱和
    /// 平坦合法）；跨档跳升显式锚。
    #[test]
    fn energy_scoring_monotonic() {
        let (little, big) = linux_example_tables();
        fn assert_monotone(d: &EmDomain, mk: impl Fn(u32) -> [u32; 4]) {
            let mut prev = None;
            for u in 0..=1024u32 {
                let utils = mk(u);
                let e = domain_energy_uw(d, &utils);
                if let Some(p) = prev {
                    assert!(e >= p, "util 升域能耗不减（mask {:#b} u={u}）", d.cpu_mask);
                }
                prev = Some(e);
            }
        }
        // 每表取本域成员变化的底景（域账只计 mask 成员）。
        assert_monotone(&QEMU_VIRT_DUAL, |u| [100, u, 0, 0]);
        assert_monotone(&QEMU_VIRT_SINGLE, |u| [u, 0, 0, 0]);
        assert_monotone(&little, |u| [100, u, 0, 0]);
        assert_monotone(&big, |u| [0, 0, 100, u]);
        // 放置边际单调（task_util 扫描）。
        let mut prev = None;
        for t in (0..=1024u32).step_by(7) {
            let diff = energy_diff_uw(&QEMU_VIRT_DUAL, &[100, 500], t, 0).unwrap();
            if let Some(p) = prev {
                assert!(diff >= p, "task_util 升边际不减（t={t}）");
            }
            prev = Some(diff);
        }
        // 跨档跳升锚：QEMU 单 CPU 400（首档顶）→ 401（次档）能耗跳升。
        let e400 = domain_energy_uw(&QEMU_VIRT_DUAL, &[400, 0]); // opp0: 400×5000/400
        let e401 = domain_energy_uw(&QEMU_VIRT_DUAL, &[401, 0]); // opp1: 401×15000/750
        assert_eq!(e400, 5_000);
        assert_eq!(e401, 8_020);
        assert!(e401 > e400, "跨档跳升（功耗升序前提）");
    }

    /// 选核两段律：Linux Example 2 全景（胜者 CPU1）+ 放不下让域（超小核
    /// 顶 → 大核）+ 全放不下 → None 回退；对称域平局留 prev；打包效应
    /// （装轻核保低档）与域内 OPP 档界锚。
    #[test]
    fn pick_cpu_laws() {
        let (little, big) = linux_example_tables();
        let doms = [little, big];
        // Linux Example 2：P=200 prev=0 → CPU1（Case 1 胜；边际 87_977 <
        // prev 161_004 < CPU3 208_333）。
        assert_eq!(eas_pick_cpu(&doms, &[200, 100, 600, 500], 200, 0), Some(1));
        // 放不下小核（600 > little 顶 512）：小核域/prev(CPU0) 除名 → big
        // 域候选 CPU3（spare 524 > CPU2 424）。
        assert_eq!(eas_pick_cpu(&doms, &[200, 100, 600, 500], 600, 0), Some(3));
        // 全放不下（2000 > 任何域顶）→ None（回退负载均衡）。
        assert_eq!(eas_pick_cpu(&doms, &[200, 100, 600, 500], 2000, 0), None);
        // 对称双核平局留 prev：两候选边际同（+1000）→ prev=1。
        assert_eq!(eas_pick_cpu(&[QEMU_VIRT_DUAL], &[100, 500], 50, 1), Some(1));
        // 打包效应：加到轻核（CPU0）保域低档——边际 1250 < 加重核 5750。
        assert_eq!(eas_pick_cpu(&[QEMU_VIRT_DUAL], &[100, 400], 100, 1), Some(0));
        // 域内 OPP 档界效应：重载 CPU1 恰在档界（750）上，任务加 1 到轻核
        // CPU0 不破档（+20），加到 CPU1 跨顶档（+24_552）→ CPU0。
        assert_eq!(eas_pick_cpu(&[QEMU_VIRT_DUAL], &[100, 750], 1, 1), Some(0));
        // 单核拓扑：唯一 CPU 必胜。
        assert_eq!(eas_pick_cpu(&[QEMU_VIRT_SINGLE], &[300], 200, 0), Some(0));
        // 数值锚（上列判据本体）。
        assert_eq!(energy_diff_uw(&QEMU_VIRT_DUAL, &[100, 400], 100, 0), Some(1_250));
        assert_eq!(energy_diff_uw(&QEMU_VIRT_DUAL, &[100, 400], 100, 1), Some(5_750));
        assert_eq!(energy_diff_uw(&QEMU_VIRT_DUAL, &[100, 500], 50, 0), Some(1_000));
        assert_eq!(energy_diff_uw(&QEMU_VIRT_DUAL, &[100, 500], 50, 1), Some(1_000));
        // 档界锚：底景 [100,750] opp1(750,15mW)；+1@cpu0 仍在 opp1（+20），
        // +1@cpu1 跨 opp2(1024,50mW)（+24_552）。
        assert_eq!(domain_energy_uw(&QEMU_VIRT_DUAL, &[100, 750]), 17_000);
        assert_eq!(energy_diff_uw(&QEMU_VIRT_DUAL, &[100, 750], 1, 0), Some(20));
        assert_eq!(energy_diff_uw(&QEMU_VIRT_DUAL, &[100, 750], 1, 1), Some(24_552));
    }

    /// CP-19 EAS 域内同 LLC 优先（Wave 2CX）：spare capacity 平局时，
    /// 同 LLC 者胜（locality 只做 tie-breaker，严格更大 spare 者仍胜）。
    #[test]
    fn pick_cpu_llc_same_llc_prefers_same_llc() {
        // 域内 CPU0/CPU3，prev=2（不在本域——域候选面独立于 prev）。
        let dom = em_domain_from(
            0b1001,
            &[
                pt(500_000, 100, 512),
                pt(1_000_000, 200, 1024),
            ],
        )
        .expect("双 CPU 域装配须 Some");
        let utils = [100u32, 0, 0, 100];
        // llc_mask=0：无拓扑数据 → 平局取最小编号 CPU0（旧函数零漂移）。
        assert_eq!(eas_pick_cpu(&[dom], &utils, 100, 2), Some(0));
        // llc_mask={3}：CPU3 与 prev 同 LLC → 平局 CPU3 胜。
        assert_eq!(eas_pick_cpu_llc(&[dom], &utils, 100, 2, 0b1000, 0), Some(3));
        // llc_mask={0,3}：两者同 LLC → 平局仍取最小编号 CPU0。
        assert_eq!(eas_pick_cpu_llc(&[dom], &utils, 100, 2, 0b1001, 0), Some(0));
    }

    /// CP-19 reserved 位（Wave 2CY）：EAS 放置全绕行保留核。
    #[test]
    fn pick_cpu_llc_reserved_core_is_excluded() {
        // 域内 CPU0/CPU3，prev=2（不在本域——域候选面独立于 prev）。
        let dom = em_domain_from(
            0b1001,
            &[
                pt(500_000, 100, 512),
                pt(1_000_000, 200, 1024),
            ],
        )
        .expect("双 CPU 域装配须 Some");
        let utils = [100u32, 0, 0, 100];
        // reserved_mask={0}：CPU0 被排除 → 只剩 CPU3。
        assert_eq!(eas_pick_cpu_llc(&[dom], &utils, 100, 2, 0, 0b0001), Some(3));
        // reserved_mask={3}：CPU3 被排除 → 只剩 CPU0。
        assert_eq!(eas_pick_cpu_llc(&[dom], &utils, 100, 2, 0, 0b1000), Some(0));
        // reserved_mask={0,3}：两候选皆保留 → None（EAS 回退负载均衡）。
        assert_eq!(eas_pick_cpu_llc(&[dom], &utils, 100, 2, 0, 0b1001), None);
        assert_eq!(eas_pick_cpu_llc(&[dom], &utils, 100, 0, 1, 1), Some(3));
        let pick = |caps: &[u32], reserved| {
            eas_pick_cpu_llc_bounded(&[dom], &utils, 100, 0, 1, reserved, Some(caps))
        };
        assert_eq!(pick(&[199, 0, 0, 200], 0), Some(3));
        assert_eq!(pick(&[200, 0, 0, 200], 0), Some(0));
        assert_eq!(pick(&[199, 0, 0, 200], 8), None);
        assert_eq!(pick(&[199], 0), None);
    }

    /// 四簇拓扑（大中小加大核）：小核 CPU0-1、中核 CPU2-3、大核 CPU4-5、超大核 CPU6-7，共 8 核
    /// 4 域。域数上限放大到 4 之后才装得下——这条测试钉的是「四域表能装、每域两核各有候选、
    /// 跨四域比能耗」这条路真通（多核基建与异构核调度实施计划步骤 1）。数值是合成的：各域顶容量
    /// 256 / 512 / 870 / 1024，功耗按「越快的域越贵」递增。
    fn four_cluster_tables() -> [EmDomain; 4] {
        let mk = |mask: u32, cap_top: u32, mw_top: u32| {
            em_domain_from(
                mask,
                &[
                    pt(300_000, mw_top / 16, cap_top / 4),
                    pt(600_000, mw_top / 4, cap_top / 2),
                    pt(1_000_000, mw_top, cap_top),
                ],
            )
            .expect("三点升序表装配须 Some")
        };
        [mk(0b0000_0011, 256, 40), mk(0b0000_1100, 512, 160), mk(0b0011_0000, 870, 900), mk(0b1100_0000, 1024, 2400)]
    }

    /// 大中小加大核选核：四域全在册；轻任务落小核（省电）、放不下小中核的落大核、只有超大核
    /// 放得下的落超大核；域内取剩余容量最大的核；全域放不下回退。
    #[test]
    fn four_cluster_pick() {
        let doms = four_cluster_tables();
        assert_eq!(EM_DOMAINS_MAX, 4);
        for (i, d) in doms.iter().enumerate() {
            let pts = &d.points[..d.npoints];
            assert!(em_shape_ok(i, d.cpu_mask, pts), "第 {i} 域须过形状执法（四域全在册）");
        }
        let idle = [0u32; 8];
        // 空载下的轻任务（60：小核域走首档，容量 64、功耗 2 mW）：四域都放得下，小核域严格最省，
        // prev 放在超大核上也迁过来。
        assert_eq!(eas_pick_cpu(&doms, &idle, 60, 6), Some(0), "轻任务落小核域");
        // 120：小核域要走第二档（128、10 mW），中核域的首档就是（128、10 mW），两域边际持平。这两条
        // 钉的是平局律（prev 先入座、后来者须严格更省才换），不是「小核最省」。
        assert_eq!(eas_pick_cpu(&doms, &idle, 120, 0), Some(0), "边际持平时不换核");
        assert_eq!(eas_pick_cpu(&doms, &idle, 120, 2), Some(2), "边际持平时 prev 在中核就留中核");
        // 放不下小核（400 > 256）、放得下中核（512）：中核域更省 → CPU2。
        assert_eq!(eas_pick_cpu(&doms, &idle, 400, 0), Some(2), "放不下小核落中核");
        // 放不下小中核（700 > 512）：大核域 → CPU4。
        assert_eq!(eas_pick_cpu(&doms, &idle, 700, 0), Some(4), "放不下小中核落大核");
        // 只有超大核放得下（1000 > 870）→ CPU6；prev=0 属小核域（放不下）除名。
        assert_eq!(eas_pick_cpu(&doms, &idle, 1000, 0), Some(6), "只有超大核放得下");
        // 全域放不下 → None 回退负载均衡。
        assert_eq!(eas_pick_cpu(&doms, &idle, 2000, 0), None);
        // 域内取剩余容量最大者：小核域两核一忙一闲，轻任务落闲的那根（CPU1）。小核 CPU0 已 240，
        // 加上去逼近顶档——所以这里把中核以上的域也摆上负载，让小核域仍是最省的，才看得出域内的选择。
        let mut u = idle;
        u[0] = 240;
        u[2] = 500;
        u[3] = 500;
        u[4] = 860;
        u[5] = 860;
        u[6] = 1010;
        u[7] = 1010;
        assert_eq!(eas_pick_cpu(&doms, &u, 10, 1), Some(1), "域内取剩余容量最大者（CPU0 忙、CPU1 闲）");
        // 打包效应（与 pick_cpu_laws 同律）：小核 CPU0 忙到 240 时，10 的任务加到 CPU0 把小核域推到
        // 顶档，反不如落到全闲的中核域省——能量比较跨四域，不偏袒原核所在的域。
        let mut v = idle;
        v[0] = 240;
        assert_eq!(eas_pick_cpu(&doms, &v, 10, 0), Some(2), "小核一根将满时轻任务宁可去全闲的中核");
        // 能量比较自带的疏散（写计划时实测抓到）：小核两根都忙到 240 时，10 的任务加到任一根都把域推到
        // 顶档附近，能量上反不如全闲的中核域——选核自己就把它送去了 CPU2。这与上层显式的过载门
        //（算力用到 819/1024 即让位负载均衡）是两套信号：这里没有一根核过 80%，疏散纯由能量差驱动。
        // 步骤 2 要理清两者的关系；这条测试钉住现状，改选核律时它会红。
        let mut u2 = idle;
        u2[0] = 240;
        u2[1] = 240;
        assert_eq!(eas_pick_cpu(&doms, &u2, 10, 0), Some(2), "小核域将满时能量比较自己把轻任务送去中核");
    }

    /// 无据防御：空域能耗 0 / 边际 None / 选核 None / 放错域 None；overutil
    /// 阈值律（emface 单源引用在位提醒——819 边界与 emface overutil_law 同锚）。
    #[test]
    fn empty_domain_defensive() {
        assert_eq!(domain_energy_uw(&EmDomain::EMPTY, &[100, 200]), 0);
        assert_eq!(energy_diff_uw(&EmDomain::EMPTY, &[100], 50, 0), None);
        assert_eq!(energy_diff_uw(&QEMU_VIRT_DUAL, &[100], 50, 5), None, "cpu 越界");
        assert_eq!(energy_diff_uw(&QEMU_VIRT_SINGLE, &[100, 100], 50, 1), None, "非本域 CPU（mask 外）");
        assert_eq!(
            eas_pick_cpu(&[EmDomain::EMPTY, EmDomain::EMPTY], &[100, 100], 50, 0),
            None,
            "全域无据 → 回退负载均衡"
        );
        assert!(overutil_judgment(820, 1024));
        assert!(!overutil_judgment(819, 1024), "== 阈值不判（严格 >，emface 单源）");
    }

    // ---- Scheduler v2.0 EAS v2 物理模型与选核钉板测试 ----

    fn flagship_cap_eff() -> [u32; 8] {
        [320, 320, 320, 320, 640, 640, 850, 1024]
    }

    fn flagship_ctx<'a>(
        utils: &'a [u32],
        cap_eff: &'a [u32],
        cpu_idle_mask: u32,
        task_util: u32,
        prev_cpu: usize,
    ) -> EasPickV2Ctx<'a> {
        EasPickV2Ctx {
            domains: &FLAGSHIP_1_3_4_DOMAINS,
            ext: &FLAGSHIP_1_3_4_EXT,
            utils,
            cap_eff,
            cpu_idle_mask,
            task_util,
            uclamp_min: 0,
            uclamp_max: 1024,
            prev_cpu,
            microarch: MicroarchHint::Balanced,
            mode: SchedProfileMode::Balanced,
            latency_sensitive: false,
            epp_perf: false,
        }
    }

    /// 1. 旗舰 4 阶表与对称 8 核表形状、层级、能效单调与剪枝不变性。
    #[test]
    fn v2_flagship_and_symmetric_table_integrity() {
        // 2CC 宽升第五连坐收口（emface 16→32 时本钉未随——净构建即翻，
        // 陈缓存假绿）。宽本体钉板——升宽必同枝改（检查单三查①）。
        assert_eq!(MAX_CPUS_V2, 32);
        assert_eq!(EM_TIERS_MAX, 4);
        assert!(!is_symmetric_domains(&FLAGSHIP_1_3_4_DOMAINS));
        assert!(is_symmetric_domains(&SYMMETRIC_8C_DOMAINS));

        let expected_caps = [320u32, 640, 850, 1024];
        let expected_tiers = [
            ClusterTier::Little,
            ClusterTier::Mid,
            ClusterTier::Big,
            ClusterTier::Prime,
        ];
        let mut union_mask = 0u32;
        for (i, d) in FLAGSHIP_1_3_4_DOMAINS.iter().enumerate() {
            let pts = &d.points[..d.npoints];
            assert!(em_shape_ok(i, d.cpu_mask, pts));
            assert_eq!(em_max_capacity_of(d), expected_caps[i]);
            assert_eq!(FLAGSHIP_1_3_4_EXT[i].tier, expected_tiers[i]);
            assert_eq!(union_mask & d.cpu_mask, 0, "域掩码须互斥");
            union_mask |= d.cpu_mask;
            assert_eq!(prune_inefficient_opps(d), *d, "旗舰表须全为高效 OPP");
            for w in pts.windows(2) {
                assert!(w[0].freq_khz < w[1].freq_khz);
                assert!(w[0].capacity < w[1].capacity);
                assert!(w[0].power_mw < w[1].power_mw);
                assert!(em_cost_of(&w[0]) < em_cost_of(&w[1]));
            }
        }
        assert_eq!(union_mask, 0x00FF);

        let sym = &SYMMETRIC_8C_DOMAINS[0];
        assert!(em_shape_ok(0, sym.cpu_mask, &sym.points[..sym.npoints]));
        assert_eq!(sym.cpu_mask, 0x00FF);
        assert_eq!(em_max_capacity_of(sym), 1024);
        assert_eq!(prune_inefficient_opps(sym), *sym);
    }

    /// 2. 4 阶异构路由：轻载→Little、中载→Mid、大载→Big、重算力→Prime。
    #[test]
    fn v2_four_tier_routing() {
        let idle = [0u32; 8];
        let cap = flagship_cap_eff();

        let light = flagship_ctx(&idle, &cap, 0xFF, 80, 0);
        assert_eq!(eas_pick_cpu_v2(&light), Some(0), "轻任务须路由至 Little");

        let mid = flagship_ctx(&idle, &cap, 0xFF, 350, 0);
        assert_eq!(eas_pick_cpu_v2(&mid), Some(4), "中任务须路由至 Mid");

        let big = flagship_ctx(&idle, &cap, 0xFF, 550, 0);
        assert_eq!(eas_pick_cpu_v2(&big), Some(6), "大任务须路由至 Big");

        let mut prime = flagship_ctx(&idle, &cap, 0xFF, 750, 0);
        prime.microarch = MicroarchHint::ComputeBound;
        assert_eq!(eas_pick_cpu_v2(&prime), Some(7), "重算力任务须路由至 Prime");
    }

    /// 3. Microarch Prime Guard：MemoryBound 拒绝超大核并落至 Mid（含 OpenUp 与过载回退）。
    #[test]
    fn v2_memory_bound_refuses_prime_and_picks_mid() {
        let cap = flagship_cap_eff();

        // A. Performance + OpenUp，Big 忙(600)，Mid 空闲，Prime 空闲且为 prev_cpu=7：
        //    ComputeBound 选 Prime(7)；MemoryBound 拒 Prime 并选 Mid(4)。
        let utils_big_busy = [0u32, 0, 0, 0, 0, 0, 600, 0];
        let mut ctx = flagship_ctx(&utils_big_busy, &cap, 0b1011_1111, 450, 7);
        ctx.mode = SchedProfileMode::Performance;
        ctx.latency_sensitive = true;
        ctx.microarch = MicroarchHint::ComputeBound;
        assert_eq!(eas_pick_cpu_v2(&ctx), Some(7), "ComputeBound OpenUp 须选 Prime");

        ctx.microarch = MicroarchHint::MemoryBound;
        assert_eq!(eas_pick_cpu_v2(&ctx), Some(4), "MemoryBound 须跳过 Prime 选 Mid");

        // B. Balanced Compact 下 prev=Prime，MemoryBound 仍选 Mid。
        let idle = [0u32; 8];
        let mut ctx_bal = flagship_ctx(&idle, &cap, 0xFF, 450, 7);
        ctx_bal.microarch = MicroarchHint::MemoryBound;
        assert_eq!(eas_pick_cpu_v2(&ctx_bal), Some(4));

        // C. 过载回退（task_util=900 无人严格 fit）：Big 满载、Mid(CPU5) 有余量 640、Prime 余量 1024：
        //    ComputeBound 回退 Prime(7)；MemoryBound 尊重避让规则回退 Mid(5)。
        let utils_ov = [0u32, 0, 0, 0, 100, 0, 850, 0];
        let mut ov = flagship_ctx(&utils_ov, &cap, 0b1010_1111, 900, 7);
        ov.microarch = MicroarchHint::ComputeBound;
        assert_eq!(eas_pick_cpu_v2(&ov), Some(7));
        ov.microarch = MicroarchHint::MemoryBound;
        assert_eq!(eas_pick_cpu_v2(&ov), Some(5), "过载回退下 MemoryBound 须避让 Prime 选 Mid");

        // D. 仅 Prime 严格 fit 时（task_util=750），MemoryBound 允许兜底使用 Prime。
        let mut only_prime = flagship_ctx(&idle, &cap, 0xFF, 750, 0);
        only_prime.microarch = MicroarchHint::MemoryBound;
        assert_eq!(eas_pick_cpu_v2(&only_prime), Some(7));
    }

    /// 4. 热容量倒挂（Thermal Capacity Inversion）：Prime `cap_eff` 降频至 400 < Mid 640 → 选 Mid。
    #[test]
    fn v2_thermal_capacity_inversion() {
        let idle = [0u32; 8];
        let throttled_cap = [320u32, 320, 320, 320, 640, 640, 400, 400];

        // 静态表 Prime=1024，但有效容量 cap_eff=400（80% 门 319）放不下 450 → 必须落 Mid(4)。
        let mut ctx = flagship_ctx(&idle, &throttled_cap, 0xFF, 450, 7);
        ctx.latency_sensitive = true;
        assert_eq!(eas_pick_cpu_v2(&ctx), Some(4), "热节流倒挂时 Prime 不可选，须落 Mid");

        // 过载回退（700 全员不严格 fit）：Mid 有效余量 640 > Prime/Big 400 → 仍选 Mid(4)。
        let ov = flagship_ctx(&idle, &throttled_cap, 0xFF, 700, 7);
        assert_eq!(eas_pick_cpu_v2(&ov), Some(4), "过载热倒挂回退须选有效余量最高的 Mid");

        // 即使小任务 200 全员 fit，OpenUp 按 cap_eff 排序也须选未节流的 Mid(640) 而非节流 Prime(400)。
        let mut open_small = flagship_ctx(&idle, &throttled_cap, 0xFF, 200, 7);
        open_small.latency_sensitive = true;
        assert_eq!(eas_pick_cpu_v2(&open_small), Some(4));
    }

    /// 5. Compact 电源轨门控 vs OpenUp 延迟敏感唤醒（FrameToken / Performance / Gaming）。
    #[test]
    fn v2_compact_vs_openup_rail_gating() {
        // Little CPU0 已醒(60)，Little CPU1-3 空闲；Mid/Big/Prime 全闲（电源轨休眠）。
        let utils = [60u32, 0, 0, 0, 0, 0, 0, 0];
        let cap = flagship_cap_eff();
        let idle_mask = 0b1111_1110;

        // Compact Balanced：打包到已醒 Little 簇，保持休眠的 Mid/Big/Prime 电源轨关闭。
        let compact_bal = flagship_ctx(&utils, &cap, idle_mask, 180, 0);
        assert_eq!(eas_pick_cpu_v2(&compact_bal), Some(1), "Compact 须留在已醒 Little 簇");

        // Compact UltraSaver（2x 电源轨惩罚）：同样留在 Little 簇。
        let mut compact_ultra = compact_bal;
        compact_ultra.mode = SchedProfileMode::UltraSaver;
        assert_eq!(eas_pick_cpu_v2(&compact_ultra), Some(1));

        // OpenUp（latency_sensitive FrameToken）：跳过轨惩罚，立即唤醒高算力 Prime(7)。
        let mut frame_token = compact_bal;
        frame_token.latency_sensitive = true;
        assert_eq!(eas_pick_cpu_v2(&frame_token), Some(7), "OpenUp FrameToken 须唤醒 Prime");

        // Performance / Gaming 情景同样走 OpenUp 唤醒高算力核心。
        let mut perf = compact_bal;
        perf.mode = SchedProfileMode::Performance;
        assert_eq!(eas_pick_cpu_v2(&perf), Some(7));

        let mut gaming = compact_bal;
        gaming.mode = SchedProfileMode::Gaming;
        assert_eq!(eas_pick_cpu_v2(&gaming), Some(7));

        // 若 Prime 已忙(500)，FrameToken OpenUp 优先唤醒空闲 Big(6)。
        let utils_prime_busy = [60u32, 0, 0, 0, 0, 0, 0, 500];
        let mut ft_big = flagship_ctx(&utils_prime_busy, &cap, 0b0111_1110, 180, 0);
        ft_big.latency_sensitive = true;
        assert_eq!(eas_pick_cpu_v2(&ft_big), Some(6), "Prime 忙时 OpenUp 须唤醒空闲 Big");
    }

    /// 5b. Wave 2BO：EPP Perf 位独立触发 OpenUp（不等 latency_sensitive / Performance）。
    #[test]
    fn v2_epp_perf_triggers_openup() {
        // 同一 Compact Balanced 场景：Little CPU0 已醒、Mid/Big/Prime 全闲。
        let utils = [60u32, 0, 0, 0, 0, 0, 0, 0];
        let cap = flagship_cap_eff();
        let idle_mask = 0b1111_1110;

        // EPP Efficiency（缺省 false）：Compact 留在已醒 Little 簇。
        let compact = flagship_ctx(&utils, &cap, idle_mask, 180, 0);
        assert_eq!(
            eas_pick_cpu_v2(&compact),
            Some(1),
            "EPP Efficiency 须保持 Compact 留在已醒 Little 簇"
        );

        // EPP Perf（epp_perf=true）：独立触发 OpenUp，唤醒高算力 Prime(7)。
        let mut perf_hint = compact;
        perf_hint.epp_perf = true;
        assert_eq!(
            eas_pick_cpu_v2(&perf_hint),
            Some(7),
            "EPP Perf 须独立触发 OpenUp 唤醒 Prime"
        );

        // EPP Perf 与 latency_sensitive 同真：仍走 OpenUp（不叠加、不冲突）。
        let mut both = perf_hint;
        both.latency_sensitive = true;
        assert_eq!(eas_pick_cpu_v2(&both), Some(7));

        // EPP Perf 不改过载回退：Prime 满 700 时仍拒收并选空闲 Big(6)。
        let utils_prime_busy = [0u32, 0, 0, 0, 0, 0, 0, 700];
        let mut overload = flagship_ctx(&utils_prime_busy, &cap, 0b0111_1111, 400, 7);
        overload.epp_perf = true;
        assert_eq!(
            eas_pick_cpu_v2(&overload),
            Some(6),
            "EPP Perf 不得越过加和容纳判据"
        );
    }

    /// 6. 乘客效应（Passenger-Effect）拆分疏散检测。
    #[test]
    fn v2_passenger_split_evacuation() {
        let cap = flagship_cap_eff();

        // Mid 共享 OPP 域：CPU4 重载 550（OPP 3）+ CPU5 轻载乘客 75（自身 OPP 0，跳升 3 >= 2，550 >= 150），
        // Little 全闲（OPP 0，cap 100）：75*1.25=93 <= 100 不抬升 Little OPP → 疏散 (5, 0)。
        let u_split = [0u32, 0, 0, 0, 550, 75, 0, 0];
        assert_eq!(
            detect_passenger_split(&FLAGSHIP_1_3_4_DOMAINS, &u_split, &cap),
            Some((5, 0)),
            "Mid 轻载乘客 CPU5 须疏散至 Little CPU0"
        );

        // Little CPU0 已在 120（OPP 1，cap 170）、CPU1 空闲：乘客 100 放 CPU0 会顶升 OPP，
        // 放 CPU1 不顶升 OPP（max 仍 120）→ 疏散 (5, 1)。
        let u_split_sib = [120u32, 0, 0, 0, 550, 100, 0, 0];
        assert_eq!(
            detect_passenger_split(&FLAGSHIP_1_3_4_DOMAINS, &u_split_sib, &cap),
            Some((5, 1)),
            "须挑不抬升目标域 OPP 的空闲兄弟核 CPU1"
        );

        // 负例 1：max_u < 2 * min_u（550 < 600）→ 不拆分。
        let u_no_ratio = [0u32, 0, 0, 0, 550, 300, 0, 0];
        assert_eq!(detect_passenger_split(&FLAGSHIP_1_3_4_DOMAINS, &u_no_ratio, &cap), None);

        // 负例 2：OPP 跳升仅 1 档（260*1.25=325 → OPP 1 vs 100*1.25=125 → OPP 0）→ 不拆分。
        let u_small_jump = [0u32, 0, 0, 0, 260, 100, 0, 0];
        assert_eq!(detect_passenger_split(&FLAGSHIP_1_3_4_DOMAINS, &u_small_jump, &cap), None);

        // 负例 3（仅 [Little, Mid] 两域）：乘客 150 迁入全闲 Little 会把 Little 从 OPP 0 顶到 OPP 2 → 不拆分。
        let u_bump = [0u32, 0, 0, 0, 550, 150];
        assert_eq!(
            detect_passenger_split(&FLAGSHIP_1_3_4_DOMAINS[..2], &u_bump, &cap[..6]),
            None
        );

        // 负例 4：目标 Little 热节流到 cap_eff=50 放不下 75 → 不拆分。
        let cap_throttled = [50u32, 50, 50, 50, 640, 640];
        assert_eq!(
            detect_passenger_split(&FLAGSHIP_1_3_4_DOMAINS[..2], &u_split[..6], &cap_throttled),
            None
        );
    }

    /// 7. UClamp 下限提频至 Big 与上限钉死至 Little。
    #[test]
    fn v2_uclamp_min_boost_and_max_pin() {
        let idle = [0u32; 8];
        let cap = flagship_cap_eff();

        // 轻任务 60 + uclamp_min=600 → Little(255)/Mid(511) 均放不下 → 提升至 Big(6)。
        let mut boost = flagship_ctx(&idle, &cap, 0xFF, 60, 0);
        boost.uclamp_min = 600;
        assert_eq!(eas_pick_cpu_v2(&boost), Some(6), "uclamp_min=600 须将轻任务提升至 Big");

        // 重任务 500 + uclamp_max=200 → 有效需求钳为 200 → 钉死在 Little(0)。
        let mut pin = flagship_ctx(&idle, &cap, 0xFF, 500, 6);
        pin.uclamp_max = 200;
        assert_eq!(eas_pick_cpu_v2(&pin), Some(0), "uclamp_max=200 须将重任务钉死在 Little");

        // uclamp_min > uclamp_max 时 uclamp_max 优先（eff_demand=200）→ 仍安全落 Little(0)。
        let mut cross = flagship_ctx(&idle, &cap, 0xFF, 500, 7);
        cross.uclamp_min = 700;
        cross.uclamp_max = 200;
        assert_eq!(eas_pick_cpu_v2(&cross), Some(0));
    }

    /// 8. 对称 PC 8 核快路径：零能量积分，空闲 prev 直选 / 否则最低 util（平局留 prev）。
    #[test]
    fn v2_symmetric_pc_fast_path() {
        let cap = [1024u32; 8];
        let utils = [200u32, 50, 300, 100, 0, 400, 50, 150];

        // A. prev_cpu=4 空闲 → 直接返回 CPU4。
        let ctx_idle_prev = EasPickV2Ctx {
            domains: &SYMMETRIC_8C_DOMAINS,
            ext: &[],
            utils: &utils,
            cap_eff: &cap,
            cpu_idle_mask: 1u32 << 4,
            task_util: 150,
            uclamp_min: 0,
            uclamp_max: 1024,
            prev_cpu: 4,
            microarch: MicroarchHint::Unknown,
            mode: SchedProfileMode::Balanced,
            latency_sensitive: false,
            epp_perf: false,
        };
        assert_eq!(eas_pick_cpu_v2(&ctx_idle_prev), Some(4));

        // B. prev_cpu=2 忙碌 → 选最低 util 的 CPU4（util=0）。
        let mut ctx_busy_prev = ctx_idle_prev;
        ctx_busy_prev.prev_cpu = 2;
        assert_eq!(eas_pick_cpu_v2(&ctx_busy_prev), Some(4));

        // C. 最低 util 平局（CPU0/CPU1/CPU3 均 100，全忙）→ 平局优先留 prev_cpu=3。
        let tied = [100u32, 100, 200, 100, 300, 400, 500, 600];
        let ctx_tie = EasPickV2Ctx {
            utils: &tied,
            cpu_idle_mask: 0,
            prev_cpu: 3,
            ..ctx_idle_prev
        };
        assert_eq!(eas_pick_cpu_v2(&ctx_tie), Some(3), "对称快路径最低 util 平局须留 prev_cpu");
    }

    /// 8b. **Wave 2DG（CP-19 EAS v2 保留核全绕行）**：保留核不进候选集。
    #[test]
    fn v2_reserved_core_is_excluded() {
        let cap = [1024u32; 8];
        let utils = [100u32; 8];

        let ctx = EasPickV2Ctx {
            domains: &SYMMETRIC_8C_DOMAINS,
            ext: &[],
            utils: &utils,
            cap_eff: &cap,
            cpu_idle_mask: 0,
            task_util: 100,
            uclamp_min: 0,
            uclamp_max: 1024,
            prev_cpu: 0,
            microarch: MicroarchHint::Unknown,
            mode: SchedProfileMode::Balanced,
            latency_sensitive: false,
            epp_perf: false,
        };
        // 保留 CPU0 → 不再选 0，改选次低同 util 的 CPU1。
        assert_eq!(
            eas_pick_cpu_v2_reserved(&ctx, 1u32 << 0),
            Some(1),
            "保留核不得成为候选（prev=0 被绕行）"
        );
        // prev 空闲但保留 → 仍不得直选，改选次低同 util 的 CPU1。
        let mut idle_prev = ctx;
        idle_prev.cpu_idle_mask = 1u32 << 0;
        assert_eq!(
            eas_pick_cpu_v2_reserved(&idle_prev, 1u32 << 0),
            Some(1),
            "保留核即使空闲也不得直选（prev 快路径被绕行）"
        );
        // 全部候选皆保留 → None（回退负载均衡）。
        assert_eq!(
            eas_pick_cpu_v2_reserved(&ctx, 0xFF),
            None,
            "全候选皆保留 → 须回退负载均衡"
        );
    }

    /// 9. 低效 OPP 剪枝 re-export 与 EAS v2 联动验证。
    #[test]
    fn v2_inefficient_opp_pruning_integration() {
        let noisy_little = em_domain_from(
            0b0000_1111,
            &[
                pt(400_000, 50, 80),    // cost 640 → 低效剪除
                pt(600_000, 18, 100),   // cost 184 → 保留
                pt(900_000, 90, 140),   // cost 658 → 低效剪除
                pt(1_400_000, 80, 240), // cost 341 → 保留
                pt(1_800_000, 150, 320),// cost 480 → 顶档保留
            ],
        )
        .unwrap();
        let pruned = prune_inefficient_opps(&noisy_little);
        assert_eq!(pruned.npoints, 3);
        assert_eq!(pruned.points[0].freq_khz, 600_000);
        assert_eq!(pruned.points[1].freq_khz, 1_400_000);
        assert_eq!(pruned.points[2].freq_khz, 1_800_000);

        let domains = [pruned, FLAGSHIP_1_3_4_DOMAINS[1]];
        let utils = [0u32; 6];
        let cap = [320u32, 320, 320, 320, 640, 640];
        let ctx = EasPickV2Ctx {
            domains: &domains,
            ext: &FLAGSHIP_1_3_4_EXT[..2],
            utils: &utils,
            cap_eff: &cap,
            cpu_idle_mask: 0x3F,
            task_util: 70,
            uclamp_min: 0,
            uclamp_max: 1024,
            prev_cpu: 4,
            microarch: MicroarchHint::Balanced,
            mode: SchedProfileMode::Balanced,
            latency_sensitive: false,
            epp_perf: false,
        };
        assert_eq!(eas_pick_cpu_v2(&ctx), Some(0));
    }

    /// 10. 1.25x headroom OPP 边界 + 无 1024 截断失真的加和容纳判据。
    #[test]
    fn v2_headroom_and_additive_fit_no_clipping() {
        // 1.25x headroom 精确边界（QEMU 档界 400 / 750 / 1024）：
        assert_eq!(eff_opp_index_headroom(&QEMU_VIRT_DUAL, 320), Some(0)); // 320+80=400
        assert_eq!(eff_opp_index_headroom(&QEMU_VIRT_DUAL, 321), Some(1)); // 321+80=401
        assert_eq!(eff_opp_index_headroom(&QEMU_VIRT_DUAL, 600), Some(1)); // 600+150=750
        assert_eq!(eff_opp_index_headroom(&QEMU_VIRT_DUAL, 601), Some(2)); // 601+150=751
        assert_eq!(eff_opp_index_headroom(&QEMU_VIRT_DUAL, u32::MAX), Some(2));
        assert_eq!(eff_opp_index_headroom(&EmDomain::EMPTY, 100), None);

        // 无 1024 截断失真：Prime CPU7 已有 util=700，新任务 task_util=400（700+400=1100 > 1024），
        // 即使 OpenUp + prev_cpu=7 也须拒收 Prime 并转选空闲 Big(6)。
        let utils = [0u32, 0, 0, 0, 0, 0, 0, 700];
        let cap = flagship_cap_eff();
        let mut ctx = flagship_ctx(&utils, &cap, 0b0111_1111, 400, 7);
        ctx.latency_sensitive = true;
        assert_eq!(eas_pick_cpu_v2(&ctx), Some(6), "700+400>1024 须拒绝 Prime 防止过载");
    }

    /// 11. 活跃静态漏电打包 vs 同域兄弟 OPP 乘客税与 DSU 步长规避。
    #[test]
    fn v2_static_packing_and_passenger_tax_dsu() {
        let cap = flagship_cap_eff();
        let idle_mask = 0b1111_1110; // 仅 CPU0 已醒，其余核空闲

        // A. 不跨 OPP 时（20+30=50，headroom 62 <= 100 留 OPP 0）：打包进已醒 CPU0 省下静态漏电与唤醒耗能。
        let u_pack = [20u32, 0, 0, 0, 0, 0, 0, 0];
        let ctx_pack = flagship_ctx(&u_pack, &cap, idle_mask, 30, 1);
        assert_eq!(eas_pick_cpu_v2(&ctx_pack), Some(0), "不升档时须打包至已醒 CPU0 省静态漏电");

        // B. 叠加会顶升 OPP 与 DSU 时（180+40=220，headroom 275 → OPP 3 + DSU 步长）：
        //    转醒同域空闲兄弟 CPU1 保 OPP 2（同时保持 Mid/Big/Prime 电源轨关闭）。
        let u_bump = [180u32, 0, 0, 0, 0, 0, 0, 0];
        let ctx_spread = flagship_ctx(&u_bump, &cap, idle_mask, 40, 0);
        assert_eq!(eas_pick_cpu_v2(&ctx_spread), Some(1), "须避开 OPP 顶升乘客税与 DSU 步长");
    }

    /// 12. 边界与防御性输入：空域 / 空 util / 缺失 ext 与 cap_eff / 全零 cap_eff / 极大值无 panic。
    #[test]
    fn v2_defensive_edge_cases() {
        let cap = flagship_cap_eff();
        let idle = [0u32; 8];

        // 空域 / 全 EMPTY / 空 utils → None。
        let empty_dom = EasPickV2Ctx {
            domains: &[],
            ext: &[],
            utils: &idle,
            cap_eff: &cap,
            cpu_idle_mask: 0xFF,
            task_util: 100,
            uclamp_min: 0,
            uclamp_max: 1024,
            prev_cpu: 0,
            microarch: MicroarchHint::Unknown,
            mode: SchedProfileMode::Balanced,
            latency_sensitive: false,
            epp_perf: false,
        };
        assert_eq!(eas_pick_cpu_v2(&empty_dom), None);
        let all_empty = EasPickV2Ctx {
            domains: &[EmDomain::EMPTY, EmDomain::EMPTY],
            ..empty_dom
        };
        assert_eq!(eas_pick_cpu_v2(&all_empty), None);
        let empty_utils = EasPickV2Ctx {
            domains: &FLAGSHIP_1_3_4_DOMAINS,
            utils: &[],
            ..empty_dom
        };
        assert_eq!(eas_pick_cpu_v2(&empty_utils), None);

        // ext 与 cap_eff 为空时自动回退 ZERO / em_max_capacity_of，正常选核。
        let fallback_meta = EasPickV2Ctx {
            domains: &FLAGSHIP_1_3_4_DOMAINS,
            ext: &[],
            utils: &idle,
            cap_eff: &[],
            cpu_idle_mask: 0xFF,
            task_util: 80,
            uclamp_min: 0,
            uclamp_max: 1024,
            prev_cpu: usize::MAX,
            microarch: MicroarchHint::Unknown,
            mode: SchedProfileMode::Balanced,
            latency_sensitive: false,
            epp_perf: false,
        };
        assert_eq!(eas_pick_cpu_v2(&fallback_meta), Some(0));

        // 全零 cap_eff（全核离线/100% RT 占满）→ None。
        let zero_cap = [0u32; 8];
        let offline = flagship_ctx(&idle, &zero_cap, 0xFF, 50, 0);
        assert_eq!(eas_pick_cpu_v2(&offline), None);

        // u32::MAX 极值不溢出不 panic，走过载回退选最大余量 Prime(7)。
        let extreme = flagship_ctx(&idle, &cap, 0xFF, u32::MAX, usize::MAX);
        assert_eq!(eas_pick_cpu_v2(&extreme), Some(7));

        // detect_passenger_split 防御性边界。
        assert_eq!(detect_passenger_split(&[], &idle, &cap), None);
        assert_eq!(detect_passenger_split(&SYMMETRIC_8C_DOMAINS, &idle, &cap), None);
        assert_eq!(detect_passenger_split(&FLAGSHIP_1_3_4_DOMAINS, &[], &cap), None);
    }

    // ---- 四级异构（Prime/Big/Mid/Little）Compact/OpenUp 与热降频边界 ----
    //
    // 本节的期望值全部手算写死（算式写在各自的文档注释里），不从选核函数反推；每条钉的都是
    // 「翻转点两侧各一格」——判据里的某个数挪一格，这里就该红。

    /// CPU 编号 → 所在阶：0=Little（CPU0-3）、1=Mid（CPU4-5）、2=Big（CPU6）、3=Prime（CPU7）。
    fn tier_of(cpu: usize) -> usize {
        match cpu {
            0..=3 => 0,
            4 | 5 => 1,
            6 => 2,
            _ => 3,
        }
    }

    /// Compact（Balanced、不延迟敏感）选核所在阶：四级标称容量、给定底载与空闲位图。
    fn compact_tier(utils: &[u32; 8], idle_mask: u32, task: u32, prev_cpu: usize) -> usize {
        let cap = flagship_cap_eff();
        let got = eas_pick_cpu_v2(&flagship_ctx(utils, &cap, idle_mask, task, prev_cpu))
            .expect("四级全在线必有选核");
        tier_of(got)
    }

    /// OpenUp（延迟敏感唤醒）选核：四级标称容量、Balanced 情景。
    fn open_up_pick(
        utils: &[u32; 8],
        cap: &[u32; 8],
        idle_mask: u32,
        task: u32,
        prev_cpu: usize,
    ) -> Option<usize> {
        let mut ctx = flagship_ctx(utils, cap, idle_mask, task, prev_cpu);
        ctx.latency_sensitive = true;
        eas_pick_cpu_v2(&ctx)
    }

    /// fit 门在四阶标称容量上的逐位边界：严格容纳判据 `task×1024 ≤ cap_eff×819` 的等号算
    /// 放得下，各阶放得下的最大任务 = 顶容量×819/1024 取整 = 255 / 511 / 679 / 819，加 1
    /// 即让给上一阶（Compact 空载下低阶更省，翻转直接落在选核上）：
    /// Little 255×1024 = 261_120 ≤ 320×819 = 262_080，256×1024 = 262_144 越线；
    /// Mid 523_264 ≤ 640×819 = 524_160，524_288 越线；
    /// Big 695_296 ≤ 850×819 = 696_150，696_320 越线。
    /// Prime 的 819|820 要借底载才看得出：Prime 已载 200 时，819 是全域唯一的严格 fit
    /// （200+819 = 1019 ≤ 1024，819×1024 = 1024×819 恰在等号上）；820 全域不 fit，走过载
    /// 回退按有效余量选核（Big 850 > Prime 824）——Compact 与 OpenUp 同判，prev 不偏袒。
    #[test]
    fn v2_tier_gate_boundaries_at_eighty_percent() {
        let idle = [0u32; 8];
        for (task, want_tier) in [(255, 0), (256, 1), (511, 1), (512, 2), (679, 2), (680, 3)] {
            assert_eq!(compact_tier(&idle, 0xFF, task, 0), want_tier, "task {task} 的 fit 门翻转点");
        }
        let cap = flagship_cap_eff();
        let prime_loaded = [0u32, 0, 0, 0, 0, 0, 0, 200];
        for latency_sensitive in [false, true] {
            for prev_cpu in [0, 7] {
                let mut at_edge = flagship_ctx(&prime_loaded, &cap, 0x7F, 819, prev_cpu);
                let mut over_edge = flagship_ctx(&prime_loaded, &cap, 0x7F, 820, prev_cpu);
                at_edge.latency_sensitive = latency_sensitive;
                over_edge.latency_sensitive = latency_sensitive;
                assert_eq!(
                    eas_pick_cpu_v2(&at_edge),
                    Some(7),
                    "819 恰在 Prime 的等号门上（latency_sensitive={latency_sensitive} prev={prev_cpu}）"
                );
                assert_eq!(
                    eas_pick_cpu_v2(&over_edge),
                    Some(6),
                    "820 全域不 fit，回退到余量最大的 Big（latency_sensitive={latency_sensitive} prev={prev_cpu}）"
                );
            }
        }
    }

    /// OpenUp 判据穷举：`latency_sensitive || mode ∈ {Performance, Gaming}`——四种情景模式
    /// × 延迟敏感两位，八格全走一遍（OpenUp 六格；Compact 只有 UltraSaver/Balanced 且不延迟
    /// 敏感的两格）。底景：Little CPU0 已醒（60），其余核全闲、Mid/Big/Prime 电源轨全关。
    /// Compact 两格把任务打包进已醒的 Little 簇（CPU1）；OpenUp 六格直接唤醒 Prime
    /// （余量偏好 1024×2000 + 空闲加成 250_000）。
    #[test]
    fn v2_open_up_predicate_exhaustive_modes() {
        let utils = [60u32, 0, 0, 0, 0, 0, 0, 0];
        let cap = flagship_cap_eff();
        let modes = [
            (SchedProfileMode::UltraSaver, false),
            (SchedProfileMode::Balanced, false),
            (SchedProfileMode::Performance, true),
            (SchedProfileMode::Gaming, true),
        ];
        let mut seen_open_up = 0;
        for (mode, open_up_by_mode) in modes {
            for latency_sensitive in [false, true] {
                let mut ctx = flagship_ctx(&utils, &cap, 0b1111_1110, 180, 0);
                ctx.mode = mode;
                ctx.latency_sensitive = latency_sensitive;
                let open_up = latency_sensitive || open_up_by_mode;
                seen_open_up += usize::from(open_up);
                let want = if open_up { 7 } else { 1 };
                assert_eq!(
                    eas_pick_cpu_v2(&ctx),
                    Some(want),
                    "mode {mode:?} latency_sensitive={latency_sensitive}"
                );
            }
        }
        assert_eq!(seen_open_up, 6, "八格里 OpenUp 六格、Compact 两格");
    }

    /// Compact 打包与下卸的翻转点，四级各一枚。底景：只有本阶醒着（首核底载 60、同阶其余核
    /// 空闲、更高的阶电源轨全关），`task_util` 从 0 扫到翻转点。
    /// - Little 醒：能量上从不外送，一直打包到 fit 门（0..=255 全在 Little，256 让 Mid）。
    /// - Mid 醒：Balanced 在 116|117 下卸到 Little。CPU4 加上任务后的 headroom
    ///   1.25×(60+T) 在 T=117 越过 OPP0 容量 220（176+44=220 留，177+44=221 越档）：边际从
    ///   60_000−20_454 = 39_546 跳到 86_171−20_454 = 65_717，再加 DSU 步长 12_000 = 77_717；
    ///   同阶空闲兄弟 CPU5 是 60_340−20_454 = 39_886，加静态漏电 20_000 与唤醒 15_000 =
    ///   74_886；Little 空闲核 117×42_000/170 = 28_905，加静态 5_000、DSU 4_000、
    ///   轨唤醒 25_000 与核唤醒 5_000 = 67_905 最省。UltraSaver 轨罚翻倍（共 55_000）→
    ///   92_905，任务留在 CPU5，并且 0..=511 全留在 Mid，过了 fit 门才让 Big。
    /// - Big 醒：212|213 下卸到 Little（272+68=340 留，273+68=341 越 OPP0 容量 340；边际
    ///   144_000−31_764 = 112_236 跳到 212_333−31_764 = 180_569，加 DSU 25_000 = 205_569；
    ///   Little 213×150_000/320 = 99_843，加 5_000 + 12_000 + 30_000 = 146_843）。
    ///   UltraSaver 下 Little 是 171_843，仍低于 205_569，翻转点不变。
    /// - Prime 醒：58|59 下卸到 Little——这枚没有 OPP 跳变，是纯线性代价的交叉：Prime 边际
    ///   118×350_000/450 − 60×350_000/450 = 91_777−46_666 = 45_111 对 Little
    ///   58×18_000/100 + 35_000 = 45_440（Prime 留），T=59 是 45_889 对 45_620（Little 胜）。
    ///   UltraSaver 把交叉点推到 120|121（Little 走到 OPP1：120×42_000/170 = 29_647，
    ///   加 5_000 + 4_000 + 55_000 = 93_647 对 Prime 140_000−46_666 = 93_334）。
    #[test]
    fn v2_compact_pack_and_shed_flip_points_per_tier() {
        let cap = flagship_cap_eff();
        let mut utils = [0u32; 8];

        // Little 醒（CPU0=60，CPU1-3 空闲）。
        utils[0] = 60;
        for task in 0..=255 {
            assert_eq!(compact_tier(&utils, 0xFE, task, 0), 0, "task {task} 须打包进已醒的 Little 簇");
        }
        assert_eq!(compact_tier(&utils, 0xFE, 256, 0), 1, "过了 fit 门才让 Mid");

        // Mid 醒（CPU4=60，CPU5 空闲）。
        utils[0] = 0;
        utils[4] = 60;
        for task in 0..=116 {
            assert_eq!(compact_tier(&utils, 0xEF, task, 4), 1, "Balanced：task {task} 须留在已醒的 Mid");
        }
        assert_eq!(compact_tier(&utils, 0xEF, 117, 4), 0, "Balanced：117 越 OPP0 档，下卸到 Little");
        let mut ultra = flagship_ctx(&utils, &cap, 0xEF, 117, 4);
        ultra.mode = SchedProfileMode::UltraSaver;
        assert_eq!(eas_pick_cpu_v2(&ultra), Some(5), "UltraSaver：轨道代价翻倍，117 留给同阶空闲兄弟 CPU5");
        for task in 0..=511 {
            ultra.task_util = task;
            assert_eq!(tier_of(eas_pick_cpu_v2(&ultra).unwrap()), 1, "UltraSaver：task {task} 须留在 Mid");
        }
        ultra.task_util = 512;
        assert_eq!(eas_pick_cpu_v2(&ultra), Some(6), "UltraSaver：过了 fit 门才让 Big");

        // Big 醒（CPU6=60）。
        utils[4] = 0;
        utils[6] = 60;
        let mut big = flagship_ctx(&utils, &cap, 0xBF, 0, 6);
        for mode in [SchedProfileMode::Balanced, SchedProfileMode::UltraSaver] {
            big.mode = mode;
            for task in 0..=212 {
                big.task_util = task;
                assert_eq!(eas_pick_cpu_v2(&big), Some(6), "{mode:?}：task {task} 须留在已醒的 Big");
            }
            big.task_util = 213;
            assert_eq!(eas_pick_cpu_v2(&big), Some(0), "{mode:?}：213 越 OPP0 档，下卸到 Little");
        }

        // Prime 醒（CPU7=60）。
        utils[6] = 0;
        utils[7] = 60;
        let mut prime = flagship_ctx(&utils, &cap, 0x7F, 0, 7);
        for (mode, last_stay) in
            [(SchedProfileMode::Balanced, 58u32), (SchedProfileMode::UltraSaver, 120u32)]
        {
            prime.mode = mode;
            for task in 0..=last_stay {
                prime.task_util = task;
                assert_eq!(eas_pick_cpu_v2(&prime), Some(7), "{mode:?}：task {task} 须留在已醒的 Prime");
            }
            prime.task_util = last_stay + 1;
            assert_eq!(eas_pick_cpu_v2(&prime), Some(0), "{mode:?}：{} 起下卸到 Little", last_stay + 1);
        }
    }

    /// OpenUp 级联的翻转点，三级各一枚（任务 100、prev=CPU0）。高阶醒着但已有负载 u：u 低于
    /// 翻转点时 OpenUp 仍选它（余量偏好随 u 线性变小），到翻转点就让给下一阶的空闲核。
    /// - Prime 载 u、Big 空闲：Prime 是 100×350_000/450 − (1024−u)×2000 = 77_777 − (1024−u)×2000，
    ///   Big 是 100×180_000/340 + 静态 45_000 − 850×2000 − 250_000 = −1_852_059；
    ///   u=59 时 Prime −1_852_222 低 163，u=60 时 −1_850_222 高 1_837。
    /// - Prime 载 900 不再 fit（900+100 > 819 门），Big 载 u、Mid 空闲：Big 是
    ///   97_941−45_000 = 52_941 − (850−u)×2000，Mid 是 100×75_000/220 + 20_000 − 640×2000 −
    ///   250_000 = −1_475_910；u=85 时 Big −1_477_059，u=86 时 −1_475_059。
    /// - Big 载 800 不再 fit，Mid 两根都载 u、Little 空闲：Mid 是 202_526−107_727 = 94_799
    ///   加 DSU 12_000 减 (640−u)×2000；Little 是 100×42_000/170 + 5_000 + 4_000 − 890_000 =
    ///   −856_295；u=158 时 Mid −857_201 低 906，u=159 时 −854_909 高 1_386。
    #[test]
    fn v2_open_up_cascade_flip_points_per_tier() {
        let cap = flagship_cap_eff();
        let mut utils = [0u32; 8];
        for (u7, want) in [(59, 7), (60, 6)] {
            utils[7] = u7;
            assert_eq!(open_up_pick(&utils, &cap, 0x7F, 100, 0), Some(want), "Prime 载 {u7}");
        }
        utils[7] = 900;
        for (u6, want) in [(85, 6), (86, 4)] {
            utils[6] = u6;
            assert_eq!(open_up_pick(&utils, &cap, 0x3F, 100, 0), Some(want), "Big 载 {u6}");
        }
        utils[6] = 800;
        for (u, want) in [(158, 4), (159, 0)] {
            utils[4] = u;
            utils[5] = u;
            assert_eq!(open_up_pick(&utils, &cap, 0x0F, 100, 0), Some(want), "Mid 两根都载 {u}");
        }
    }

    /// 热降频挪 fit 门：一阶的 cap_eff 被压低后，它放得下的最小容量是 task×1024/819 向上取整
    /// （等号算放得下），再低一格任务就让给上一阶。三个低阶各钉「最小容量 −1 | 最小容量」：
    /// Little 任务 255 → 319（318×819 = 260_442 < 261_120 ≤ 319×819 = 261_261），
    /// Mid 任务 511 → 639（522_522 < 523_264 ≤ 523_341），
    /// Big 任务 679 → 849（694_512 < 695_296 ≤ 695_731）。
    /// Prime 的门恰是满容量 1024（819×1024 = 1024×819）：节流一格就放不下——Prime 已载 200
    /// 时严格 fit 阶只剩它一个候选，cap_eff=1023 落到过载回退、让给余量 850 > 823 的 Big。
    /// 整阶热下线（cap_eff=0）等同于放不下：任务让给仍在的一阶。
    #[test]
    fn v2_thermal_throttle_moves_fit_gate_per_tier() {
        let idle = [0u32; 8];
        let cases: &[(&[usize], u32, u32, usize)] = &[
            (&[0usize, 1, 2, 3][..], 255, 319, 1),
            (&[4usize, 5][..], 511, 639, 2),
            (&[6usize][..], 679, 849, 3),
        ];
        for &(cpus, task, min_cap, falls_to) in cases {
            let home = tier_of(cpus[0]);
            let mut cap = flagship_cap_eff();
            for &c in cpus {
                cap[c] = min_cap - 1;
            }
            let got = eas_pick_cpu_v2(&flagship_ctx(&idle, &cap, 0xFF, task, cpus[0])).unwrap();
            assert_eq!(tier_of(got), falls_to, "阶 {home} 压到 cap_eff={} 须让出任务 {task}", min_cap - 1);
            for &c in cpus {
                cap[c] = min_cap;
            }
            let got = eas_pick_cpu_v2(&flagship_ctx(&idle, &cap, 0xFF, task, cpus[0])).unwrap();
            assert_eq!(tier_of(got), home, "阶 {home} 压到 cap_eff={min_cap} 仍放得下任务 {task}");
        }

        let prime_loaded = [0u32, 0, 0, 0, 0, 0, 0, 200];
        for (cap7, want) in [(1023, 6), (1024, 7)] {
            let mut cap = flagship_cap_eff();
            cap[7] = cap7;
            assert_eq!(
                eas_pick_cpu_v2(&flagship_ctx(&prime_loaded, &cap, 0x7F, 819, 7)),
                Some(want),
                "Prime cap_eff={cap7}"
            );
        }

        let offline: &[(&[usize], usize)] =
            &[(&[0usize, 1, 2, 3][..], 4), (&[4usize, 5][..], 0), (&[6usize][..], 0), (&[7usize][..], 0)];
        for &(cpus, want) in offline {
            let mut cap = flagship_cap_eff();
            for &c in cpus {
                cap[c] = 0;
            }
            assert_eq!(
                eas_pick_cpu_v2(&flagship_ctx(&idle, &cap, 0xFF, 100, 0)),
                Some(want),
                "阶 {} 整阶热下线",
                tier_of(cpus[0])
            );
        }
    }

    /// 热降频下 OpenUp 的偏好翻转：Prime 的 cap_eff 被压低时余量偏好跟着变小，压到翻转点
    /// 以下就让给未节流的 Big（其余候选的分数与 Prime 的 cap_eff 无关，所以整条扫线只翻一次）。
    /// - 任务 200：897|898。Big 是 200×180_000/340 + 45_000 − 850×2000 − 250_000 = −1_799_118；
    ///   Prime 是 200×350_000/450 + 90_000 − 250_000 − 2000c = −4_445 − 2000c，
    ///   c=897 时 −1_798_445（高 673），c=898 时 −1_800_445（低 1_327）。
    /// - 任务 100：884|885。Big −1_852_059；Prime 77_777 + 90_000 − 250_000 − 2000c，
    ///   c=884 时 −1_850_223，c=885 时 −1_852_223。
    /// Compact 没有余量偏好项，cap_eff 只经 fit 门起作用：同一个 897|898 上都落 Little。
    #[test]
    fn v2_thermal_throttle_open_up_preference_flip() {
        let idle = [0u32; 8];
        let mut cap = flagship_cap_eff();
        for cap7 in 0..=1024u32 {
            cap[7] = cap7;
            let want = if cap7 <= 897 { 6 } else { 7 };
            assert_eq!(open_up_pick(&idle, &cap, 0xFF, 200, 0), Some(want), "任务 200、Prime cap_eff={cap7}");
        }
        for (cap7, want) in [(884, 6), (885, 7)] {
            cap[7] = cap7;
            assert_eq!(open_up_pick(&idle, &cap, 0xFF, 100, 0), Some(want), "任务 100、Prime cap_eff={cap7}");
        }
        for cap7 in [897, 898] {
            cap[7] = cap7;
            assert_eq!(compact_tier(&idle, 0xFF, 200, 0), 0, "Compact 不看余量偏好（Prime cap_eff={cap7}）");
        }
    }

    #[test]
    fn symmetric_sparse_matches_idle_and_locality_order() {
        let ids = [0usize, 3, 17, 31];
        let mut dom = SYMMETRIC_8C_DOMAINS[0];
        dom.cpu_mask = ids.iter().fold(0, |mask, &c| mask | (1u32 << c));
        for pattern in 0..256 {
            let mut caps = [0u32; 32];
            let mut utils = [0u32; 32];
            for (j, &c) in ids.iter().enumerate() {
                (caps[c], utils[c]) = [(0,0), (768,0), (768,400), (768,768)][(pattern >> (j*2)) & 3];
            }
            for prev in [0, 3, 17, 31, 32] {
                for idle in [0, 1, 1<<17, 1<<31, u32::MAX] {
                    for reserved in [0, 1, 1<<31, u32::MAX] {
                        let mut ctx = flagship_ctx(&utils, &caps, idle, 400, prev);
                        ctx.domains = core::slice::from_ref(&dom);
                        let expected = ids.iter().copied()
                            .filter(|&c| caps[c] != 0 && reserved & (1<<c) == 0)
                            .min_by_key(|&c| {
                                let free = idle & (1 << c) != 0;
                                (!(free && c == prev), utils[c], c != prev, !free, c)
                            });
                        assert_eq!(eas_pick_cpu_v2_reserved(&ctx, reserved), expected);
                    }
                }
            }
        }
    }

    #[test]
    fn overload_sparse_matches_independent_ranking() {
        // 故意将 Prime 放在域表首位，CPU31 与 CPU0 跨位图两端。
        let mut domains = FLAGSHIP_1_3_4_DOMAINS;
        let mut ext = FLAGSHIP_1_3_4_EXT;
        domains.reverse();
        ext.reverse();
        let cpus = [31usize, 3, 17, 0];
        for (d, &cpu) in domains.iter_mut().zip(&cpus) { d.cpu_mask = 1 << cpu; }
        for pattern in 0..256usize {
            let mut caps = [0; 32];
            let mut utils = [0; 32];
            for (i, &cpu) in cpus.iter().enumerate() {
                let (cap, used) = [(0, 0), (200, 200), (300, 200), (500, 400)][(pattern >> (2*i)) & 3];
                caps[cpu] = cap;
                utils[cpu] = used;
            }
            for reserved in [0, 1 << 3, 1 << 31, (1 << 3) | (1 << 17), u32::MAX] {
                for prev in [0, 3, 17, 31, 32] {
                    for memory in [false, true] {
                        let mut ctx = flagship_ctx(&utils, &caps, 0, 1024, prev);
                        ctx.domains = &domains;
                        ctx.ext = &ext;
                        if memory { ctx.microarch = MicroarchHint::MemoryBound; }
                        let live = |c: usize| caps[c] != 0 && reserved & (1 << c) == 0;
                        let avoid = memory && [3, 17].iter().any(|&c| live(c) && caps[c] > utils[c]);
                        let expected = cpus.iter().enumerate().filter(|&(_, &c)| live(c) && !(avoid && c == 31))
                            .max_by_key(|&(i, &c)| (caps[c] - utils[c], c == prev, caps[c], 4-i))
                            .map(|(_, &c)| c);
                        assert_eq!(eas_pick_cpu_v2_reserved(&ctx, reserved), expected,
                                   "pattern={pattern} reserved={reserved} prev={prev} memory={memory}");
                    }
                }
            }
        }
    }

    /// 热降频压到过载回退时的平局律（任务 700：Prime 的 cap_eff 压到 875 以下就全域不严格
    /// fit，回退按 cap_eff − util 的余量选核）。回退候选序是 prev 先入座、再按域序，平局只有
    /// 「余量相等、不是 prev、容量更大」才换人：
    /// - Prime cap 850、载 0：余量 850 与 Big 持平、容量也持平 → 不换，Big；prev=Prime 时 prev
    ///   先入座 → Prime。cap 851 余量严格更大 → Prime（prev 是谁都一样）。
    /// - Prime cap 870、载 20：余量 850 持平、容量 870 > 850 → 换成 Prime；prev=Big 时不换；
    ///   cap 869 余量 849 更小 → Big。
    #[test]
    fn v2_thermal_overload_fallback_tie_breaks() {
        let cases: &[(u32, u32, u32, [usize; 3])] = &[
            (0, 850, 0xFF, [6, 6, 7]),
            (0, 851, 0xFF, [7, 7, 7]),
            (20, 870, 0x7F, [7, 6, 7]),
            (20, 869, 0x7F, [6, 6, 6]),
        ];
        for &(u7, cap7, idle_mask, want_by_prev) in cases {
            let utils = [0u32, 0, 0, 0, 0, 0, 0, u7];
            let mut cap = flagship_cap_eff();
            cap[7] = cap7;
            // prev 依次是 CPU0、Big、Prime。
            for (prev_cpu, want) in [0, 6, 7].iter().zip(want_by_prev.iter()) {
                let got = eas_pick_cpu_v2(&flagship_ctx(&utils, &cap, idle_mask, 700, *prev_cpu));
                assert_eq!(got, Some(*want), "Prime cap_eff={cap7} 载 {u7} prev={prev_cpu}");
            }
        }
    }

    /// splitmix64——压测的确定性伪随机源（种子写死，红了可复现）。
    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 热降频压测：三段扫线与一组伪随机上下文，钉两条不变量——不 panic；选中的核必在线
    /// （cap_eff > 0），全域掉线才回 None。
    /// 1. 全域同步降频（cap_eff = min(c, 标称容量)，c 从满格扫到 0）× 任务 × 四种情景 ×
    ///    延迟敏感两位。
    /// 2. 单核降频扫 cap_eff 0..=1024（OpenUp）：只有被扫的那根核的分数随 cap_eff 变，所以
    ///    选核至多翻一次、且翻向它。
    /// 3. 两万组伪随机上下文（util、cap_eff、空闲位图、任务、uclamp、情景、画像、prev 全随机，
    ///    掺 u32::MAX 与越界 prev）。
    #[test]
    fn v2_thermal_stress_sweeps_no_panic() {
        let idle = [0u32; 8];
        let top = flagship_cap_eff();
        let modes = [
            SchedProfileMode::UltraSaver,
            SchedProfileMode::Balanced,
            SchedProfileMode::Performance,
            SchedProfileMode::Gaming,
        ];

        for throttle in 0..=1024u32 {
            let cap: [u32; 8] = core::array::from_fn(|i| throttle.min(top[i]));
            for task in (0..=1024u32).step_by(97) {
                for mode in modes {
                    for latency_sensitive in [false, true] {
                        let mut ctx = flagship_ctx(&idle, &cap, 0xFF, task, 0);
                        ctx.mode = mode;
                        ctx.latency_sensitive = latency_sensitive;
                        let got = eas_pick_cpu_v2(&ctx);
                        assert_eq!(got.is_none(), throttle == 0, "同步降频到 {throttle}（任务 {task}）");
                        if let Some(cpu) = got {
                            assert!(cap[cpu] > 0, "同步降频到 {throttle}：选中的核必须在线");
                        }
                    }
                }
            }
        }

        for cpu in 0..8usize {
            for task in (0..=1024u32).step_by(25) {
                let mut cap = flagship_cap_eff();
                let mut last: Option<Option<usize>> = None;
                for cap_cpu in 0..=1024u32 {
                    cap[cpu] = cap_cpu;
                    let got = open_up_pick(&idle, &cap, 0xFF, task, 0);
                    if let Some(prev) = last {
                        if got != prev {
                            assert_ne!(prev, Some(cpu), "CPU{cpu} 任务 {task}：降频扫线翻回去了（不单调）");
                            assert_eq!(got, Some(cpu), "CPU{cpu} 任务 {task}：cap_eff={cap_cpu} 这一翻须翻向被扫的核");
                        }
                    }
                    last = Some(got);
                }
            }
        }

        let micro = [
            MicroarchHint::Unknown,
            MicroarchHint::Balanced,
            MicroarchHint::ComputeBound,
            MicroarchHint::MemoryBound,
        ];
        let mut state = 0x5EED_CAFE_F00D_2026u64;
        for _ in 0..20_000 {
            // util：八成落在 0..=1024 口径内，其余是 u32::MAX 极值。
            let utils: [u32; 8] = core::array::from_fn(|_| {
                let v = (splitmix64(&mut state) % 1200) as u32;
                if v > 1024 {
                    u32::MAX
                } else {
                    v
                }
            });
            let cap: [u32; 8] = core::array::from_fn(|_| {
                let v = (splitmix64(&mut state) % 1100) as u32;
                if v > 1024 {
                    0
                } else {
                    v
                }
            });
            let idle_mask = (splitmix64(&mut state) & 0xFF) as u32;
            let task = {
                let v = (splitmix64(&mut state) % 1200) as u32;
                if v > 1024 {
                    u32::MAX
                } else {
                    v
                }
            };
            let prev_cpu = (splitmix64(&mut state) % 10) as usize;
            let mut ctx = flagship_ctx(&utils, &cap, idle_mask, task, prev_cpu);
            ctx.uclamp_min = (splitmix64(&mut state) % 1100) as u32;
            ctx.uclamp_max = (splitmix64(&mut state) % 1100) as u32;
            ctx.mode = modes[(splitmix64(&mut state) % 4) as usize];
            ctx.latency_sensitive = splitmix64(&mut state) & 1 == 1;
            ctx.microarch = micro[(splitmix64(&mut state) % 4) as usize];
            match eas_pick_cpu_v2(&ctx) {
                None => assert!(cap.iter().all(|&c| c == 0), "还有在线核却回 None：{ctx:?}"),
                Some(cpu) => {
                    assert!(cpu < 8, "选核越界：{ctx:?}");
                    assert!(cap[cpu] > 0, "选中了掉线核：{ctx:?}");
                }
            }
        }
    }

    /// 打分系数的逐位边界：三个系数各挪一格，选核就翻——余量偏好的权重 2000、空闲核的
    /// 静态漏电、DSU 按越档数计步。
    /// - 余量权重 2000（OpenUp、空载、任务 T、只扫 Prime 的 cap_eff=c）：Prime 比 Big 多付
    ///   动态能耗 floor(T×350_000/450) − floor(T×180_000/340)，少付静态 45_000，换得余量
    ///   (c−850)×2000 的偏好——Prime 胜 iff (c−850)×2000 > 动态差 + 45_000。
    ///   T=133：动态差 = 103_444 − 70_411 = 33_033，门槛 78_033；c=889 时 39×2000 = 78_000
    ///   不够（只差 33，权重记成 2001 就够），c=890 时 40×2000 = 80_000 够。
    ///   T=157：动态差 = 122_111 − 83_117 = 38_994，门槛 83_994；c=891 时 41×2000 = 82_000
    ///   不够，c=892 时 42×2000 = 84_000 够（只多 6，权重记成 1999 就不够）。
    /// - 静态漏电（OpenUp 级联第一级、任务 20）：Prime 载 69 时边际 69_222 − 53_666 = 15_556，
    ///   余量偏好 −(1024−69)×2000 = −1_910_000，合 −1_894_444；空闲 Big 是 10_588 + 45_000 −
    ///   850×2000 − 250_000 = −1_894_412——Prime 只低 32，Big 的静态漏电少记一格就反超。
    ///   载 70 时 Prime 是 −1_892_444，让给 Big。
    /// - DSU 步数按越档数计（Compact、只有 Mid 的 CPU4 醒着载 20、任务 177）：CPU4 越
    ///   OPP0→OPP1 一步，边际 95_907 − 6_818 = 89_089，加 12_000 = 101_089；Little 从 OPP0
    ///   越到 OPP2 两步，边际 59_000、DSU 2×4_000 = 8_000，加静态 5_000、核唤醒 5_000、
    ///   轨唤醒 25_000 = 102_000——只差 911，步数记成一步就是 Little 胜。
    #[test]
    fn v2_scoring_coefficient_boundaries() {
        let idle = [0u32; 8];
        let mut cap = flagship_cap_eff();
        for (task, below, above) in [(133, 889, 890), (157, 891, 892)] {
            cap[7] = below;
            assert_eq!(open_up_pick(&idle, &cap, 0xFF, task, 0), Some(6), "任务 {task}：Prime cap_eff={below} 余量偏好还差一点");
            cap[7] = above;
            assert_eq!(open_up_pick(&idle, &cap, 0xFF, task, 0), Some(7), "任务 {task}：Prime cap_eff={above} 余量偏好刚够");
        }

        let cap = flagship_cap_eff();
        let mut utils = [0u32; 8];
        for (u7, want) in [(69, 7), (70, 6)] {
            utils[7] = u7;
            assert_eq!(open_up_pick(&utils, &cap, 0x7F, 20, 0), Some(want), "任务 20：Prime 载 {u7}");
        }

        utils[7] = 0;
        utils[4] = 20;
        assert_eq!(
            eas_pick_cpu_v2(&flagship_ctx(&utils, &cap, 0xEF, 177, 4)),
            Some(4),
            "Little 越两档的 DSU 让 Mid 保住任务 177"
        );
    }

    /// 容纳判据的两处等号与需求口径：
    /// - 加和容纳 `util + task ≤ cap_eff` 的等号算放得下：Prime 载 224、任务 800，224+800 =
    ///   1024 恰满。800 过不了 Big 的 80% 门（800×1024 = 819_200 > 850×819 = 696_150），严格
    ///   fit 阶只有 Prime；载 225（或任务 801）就不 fit，走过载回退让给余量 850 > 224 的 Big。
    ///   Compact 与 OpenUp 同判、prev 不偏袒。
    /// - OPP 按有效需求抬：uclamp_min 高于任务自身 util 时，1.25× 余量算在 uclamp_min 上。
    ///   Mid CPU4 与 Big CPU6 都醒着各载 10，任务 60：uclamp_min=416 → headroom 520，Mid 落
    ///   OPP2（边际 51_153 − 3_409 = 47_744，加 DSU 24_000 = 71_744）胜过 Big 的 OPP1
    ///   （54_444 − 5_294 = 49_150，加 25_000 = 74_150）；uclamp_min=417 → headroom 521，Mid
    ///   越到 OPP3（71_093 − 3_409 = 67_684，加 36_000 = 103_684），让给 Big。不带 uclamp
    ///   时两域都按 60+10 算（headroom 87，都留 OPP0），Mid 更省。
    #[test]
    fn v2_additive_fit_and_uclamp_demand_boundaries() {
        let cap = flagship_cap_eff();
        let mut utils = [0u32; 8];
        for (u7, task, want) in [(224, 800, 7), (225, 800, 6), (224, 801, 6)] {
            utils[7] = u7;
            for latency_sensitive in [false, true] {
                for prev_cpu in [0, 7] {
                    let mut ctx = flagship_ctx(&utils, &cap, 0x7F, task, prev_cpu);
                    ctx.latency_sensitive = latency_sensitive;
                    assert_eq!(
                        eas_pick_cpu_v2(&ctx),
                        Some(want),
                        "Prime 载 {u7} 任务 {task}（latency_sensitive={latency_sensitive} prev={prev_cpu}）"
                    );
                }
            }
        }

        utils[7] = 0;
        utils[4] = 10;
        utils[6] = 10;
        for (uclamp_min, want) in [(416, 4), (417, 6)] {
            let mut ctx = flagship_ctx(&utils, &cap, 0b1010_1111, 60, 4);
            ctx.uclamp_min = uclamp_min;
            assert_eq!(eas_pick_cpu_v2(&ctx), Some(want), "任务 60、uclamp_min={uclamp_min}");
        }
        assert_eq!(
            eas_pick_cpu_v2(&flagship_ctx(&utils, &cap, 0b1010_1111, 60, 4)),
            Some(4),
            "不带 uclamp 时按任务自身 util 抬 OPP，Mid 更省"
        );
    }

    /// 掉线核（cap_eff=0）在两处判据里的边界——热下线要真的等于「不在线」：
    /// - 轨唤醒只看在线核：Mid 只有 CPU4 醒着（载 60）却被热下线，空闲的 CPU5 接任务 150 时
    ///   域内在线核全闲，照付轨唤醒 80_000：51_136 + 20_000 + 15_000 + 80_000 = 166_136，让给
    ///   Little（50_000 + 8_000 + 5_000 + 5_000 + 25_000 = 93_000）。CPU4 在线（cap_eff=1）时
    ///   域不算全闲，CPU5 不付轨罚（86_136），留在 Mid。
    /// - 对称快路径的在线判据：对称 8 核表里 CPU2 被热下线、位图上却标着空闲、prev=CPU2——
    ///   快路径不许直选掉线核，改选在线核里 util 最低的 CPU4；CPU2 在线时 prev 空闲直选。
    #[test]
    fn v2_offline_cpus_in_rail_gating_and_fast_path() {
        let mut utils = [0u32; 8];
        utils[4] = 60;
        let mut cap = flagship_cap_eff();
        cap[4] = 0;
        assert_eq!(
            eas_pick_cpu_v2(&flagship_ctx(&utils, &cap, 0xEF, 150, 5)),
            Some(0),
            "CPU4 热下线：Mid 算全闲，CPU5 要付轨唤醒，让给 Little"
        );
        cap[4] = 1;
        assert_eq!(
            eas_pick_cpu_v2(&flagship_ctx(&utils, &cap, 0xEF, 150, 5)),
            Some(5),
            "CPU4 在线：Mid 不算全闲，CPU5 不付轨道代价"
        );

        let utils = [200u32, 50, 0, 100, 0, 400, 50, 150];
        let mut cap = [1024u32; 8];
        cap[2] = 0;
        let pick = |cap_eff: &[u32; 8]| {
            eas_pick_cpu_v2(&EasPickV2Ctx {
                domains: &SYMMETRIC_8C_DOMAINS,
                ext: &[],
                utils: &utils,
                cap_eff,
                cpu_idle_mask: 1 << 2,
                task_util: 150,
                uclamp_min: 0,
                uclamp_max: 1024,
                prev_cpu: 2,
                microarch: MicroarchHint::Unknown,
                mode: SchedProfileMode::Balanced,
                latency_sensitive: false,
                epp_perf: false,
            })
        };
        assert_eq!(pick(&cap), Some(4), "对称快路径不许直选掉线的 prev");
        cap[2] = 1024;
        assert_eq!(pick(&cap), Some(2), "prev 在线且空闲时直选");
    }

    #[test]
    fn spawn_cost_uses_reachable_opp_but_keeps_continuous_fit() {
        let a = em_domain_from(1, &[pt(500_000, 30, 400), pt(1_000_000, 160, 800)]).unwrap();
        let b = em_domain_from(8, &[pt(500_000, 10, 200), pt(1_000_000, 40, 400),
                                    pt(2_000_000, 200, 800)]).unwrap();
        for (hz, index) in [(1, 0), (999_999, 0), (1_000_000, 1), (1_999_999, 1),
                            (2_000_000, 2), (u32::MAX, 2)] {
            assert_eq!(scoring_top(&b, hz), index);
        }
        let pick = |cap, ceiling, reserved| eas_pick_cpu_llc_limited(&[a,b], &[0;4], 500, 0,
            0, reserved, Some(&[800,0,0,cap]), &[u32::MAX,ceiling], None);
        assert_eq!(pick(800, u32::MAX, 0), Some(0));
        assert_eq!(pick(600, 1_500_000, 0), Some(3));
        assert_eq!(pick(499, 1_500_000, 0), Some(0));
        assert_eq!(pick(600, 1_500_000, 8), Some(0));
    }

    // 固定样本覆盖稀疏位、跨域平局、保留核、热限频和双重 UClamp。
    #[test]
    fn domain_scan_preserves_selection() {
        let mut seed = 0x42a67135u32;
        let mut next = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let mut digest = 0u64;
        for i in 0..16384 {
            let mut domains = FLAGSHIP_1_3_4_DOMAINS;
            let mut caps = [0; 32];
            let mut utils = [0; 32];
            let mut mask = next() | 1;
            for (j, d) in domains.iter_mut().enumerate() {
                d.cpu_mask = if j == 3 { mask } else { mask & next() };
                mask &= !d.cpu_mask;
                for cpu in 0..32 {
                    if d.cpu_mask & (1 << cpu) != 0 {
                        let cap = em_max_capacity_of(d);
                        caps[cpu] = cap - next() % (cap / 2);
                        utils[cpu] = next() % cap;
                    }
                }
            }
            let mut ctx = flagship_ctx(&utils, &caps, next(), next() % 800, (next() % 33) as usize);
            ctx.domains = &domains;
            ctx.uclamp_min = next() % 256;
            ctx.uclamp_max = 512 + next() % 513;
            ctx.epp_perf = i % 3 == 0;
            if i % 2 == 0 { ctx.microarch = MicroarchHint::MemoryBound; }
            if i % 5 == 0 { ctx.mode = SchedProfileMode::UltraSaver; }
            let pick = eas_pick_cpu_v2_reserved(&ctx, next() & next()).unwrap_or(32);
            digest = digest.wrapping_mul(131).wrapping_add(pick as u64 + 1);
        }
        assert_eq!(digest, 16_096_276_814_443_002_501, "original selection fingerprint");
    }

    /// 严格 fit 阶段的平局律（过载回退阶段的同一条律已在上面钉过，这里是前一半）：
    /// 四级全闲、Compact、任务 100——Little 四根核同分（24_705 + 5_000 + 4_000 +
    /// 30_000 = 63_705），prev 先入座、后来者须严格更省才替换，应得 prev 所在的那根核；
    /// 把「prev 先入座」整段关掉则落 CPU0。
    #[test]
    fn v2_strict_fit_keeps_prev_on_tie() {
        let idle = [0u32; 8];
        let cap = flagship_cap_eff();
        for prev in 0..4usize {
            assert_eq!(
                eas_pick_cpu_v2(&flagship_ctx(&idle, &cap, 0xFF, 100, prev)),
                Some(prev),
                "Little 四核同分：prev={prev} 须留 prev"
            );
        }
    }
}
