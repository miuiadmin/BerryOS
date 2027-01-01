//! berry-balface —— sched SMP 门/偷取过滤/金丝雀节流纯函数面（W3-Q82）。
//!
//! **动机**：`sched/src/sched.rs` 的 `on_irq_tick` slice 燃尽支内嵌定时
//! 拉取门 + `try_steal_one` 的 victim 双过滤 + `bump_switches` 的金丝雀
//! 时间节流门，判定律只活在 aarch64-only crate——sched 依赖 HAL
//! global_asm，host 测不可达，ktest 只覆盖 boot 相。这些门的回归语义
//! （失衡 K=2 与「近空闲」联合门、偷取过滤的三值合取、金丝雀节流的
//! 饱和减边界）需要一张 host 可测的**钉板**：本 crate 把它们按值域抽成
//! 纯函数 + 表驱动测试，`sched` 侧消费同一函数（零第二实现——抽离即
//! 唯一事实源，非镜像；wqmatch/sliceface 同款纪律）。
//!
//! 抽离面（与 sched 侧逐字对齐，改这里的语义 = 改 sched 行为）：
//! - [`PULL_K`]：定时拉取失衡阈值（theirs ≥ mine + 2——「对核显著更重」）。
//! - [`pull_due`]：定时拉取门——`mine <= 1 && theirs >= mine + PULL_K`
//!   联合（近空闲补偿：本核只剩 monopolist 时才向对核拉一任务；两核各
//!   有可轮转负载时持续拉取 = 反复迁移，run6 实录 20 万+ 切换）。
//! - [`MISFIT_PULL_EVERY`]/[`misfit_pull_due`]：Wave 2AE 忙态失配拉取
//!   门——对核环有 `misfit_up` 候选 ∧ 本核算力严格更高 ∧ tick 命中
//!   mod-8 限速窗（对称拓扑恒 false 零漂移）。
//! - [`cross_cpu_eligible`]：可跨核资格（可铺核 ∧ 有地址空间）——偷取滤网、
//!   唤醒迁核（[`wake_migrate_eligible`]）与入环资格律（[`ring_insert_ok`]）
//!   共用的前两值；[`ring_insert_ok`]：不可跨核的任务只进 CPU0 的环。
//! - [`steal_filter`]：偷取 victim 过滤——可跨核资格 ∧ `eligible`（F-E2
//!   双过滤 + eligible 滤跳过——参数注入判据，纯面不读 Task 结构；sched
//!   侧以字段值调用）。
//! - [`wake_migrate_gate`]：唤醒迁核双门；[`wake_migrate_multi`]：Wave 2BN
//!   起唤醒迁核的全域目标核选择（多核推广——双核形与旧
//!   [`wake_migrate_eligible`] 逐位等价）；[`place_route_other`]：放置的
//!   深度失衡判据（`sched.rs::place`）；[`place_path`]：放置判序；
//!   [`fleet_target_of`]：舰队放置目标的读法。
//! - [`CANARY_PERIOD`]/[`canary_due`]：金丝雀打印时间节流（专段见下）。
//! - [`reap_yield_due`]：回收让点门——本核回收待办（REAPQ 非空或句柄排水
//!   队列待办）∧ 当前非 idle 任务才让点（回收排水刀先行形）。
//! - [`REAPQ_LEN_BITS`]/[`reapq_len_of`]/[`reapq_reaped_of`]/[`reapq_drain_bump`]：
//!   REAPQ 每槽计数字（占用数与累计排水数同一个原子字）的位域与排水增量——
//!   回收排水刀第二轮评审清偿起算术单源在这里，sched 侧只做原子读改写。
//!
//! 域界（物理臂留 sched）：per-CPU 原子槽（SWITCHES 全域 `PERCPU_SLOTS`
//! 槽）、金丝雀 CANARY_LAST 单 static、TTAS 锁窗、`try_steal_one` 环扫描
//! /unlink/home 随迁、打印发射——本面只钉「门怎么判」的数定律。HAL 度
//! （CNTVCT 直读/rq len）以参数注入。

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod parallel;


pub mod cpumask;
pub use cpumask::CpuMask;
/// 定时拉取失衡阈值（K=2，place() ⑤ 同 K）：`theirs >= mine + 2`。
pub const PULL_K: u64 = 2;

/// 定时拉取门（S-6 ②）：近空闲补偿联合判——本核环只剩 monopolist
/// （`mine <= 1`）且对核显著更重（`theirs >= mine + PULL_K`）才放行
/// 拉取。两核各有可轮转负载（mine >= 2）时恒 false（反复迁移防线，
/// run6 实录 20 万+ 切换与 KL 争用）。域 = usize（Runqueue::len 的
/// 原生域——消费点零转换）。
#[inline]
pub fn pull_due(mine: usize, theirs: usize) -> bool {
    mine <= 1 && theirs >= mine.saturating_add(PULL_K as usize)
}

/// Wave 2AE：忙态 misfit 拉取门（`sched.rs::on_irq_tick` 的 slice 燃尽
/// 支消费）——`pull_due` 的失配补充臂：对核环上有 `misfit_up` 候选、
/// 本核算力严格高于对核、且本核 tick 序号命中 mod-8 限速窗时，即使
/// 本核环深 ≥ 2 也放行一次拉取。
///
/// - `peer_misfit`：对核环 `misfit_count > 0` 的快照。
/// - `my_cap`/`other_cap`：两核有效算力（Q10；严格大于才救——对称
///   拓扑恒 false 零漂移）。
/// - `tick`：本核 LB tick 序号（`LB_TICKS[me]`）；`% 8 == 0` 限速防
///   run6 式高频迁移风暴。
#[inline]
pub fn misfit_pull_due(peer_misfit: bool, my_cap: u32, other_cap: u32, tick: u64) -> bool {
    peer_misfit && my_cap > other_cap && tick % MISFIT_PULL_EVERY == 0
}

/// Wave 2AE：忙态 misfit 拉取的 tick 限速周期（8 tick = 0.8s @10Hz）。
pub const MISFIT_PULL_EVERY: u64 = 8;

/// CP-19 reserved 位的单点读法（Wave 2CW「保留核不进候选集，LB/偷取/放置/
/// 唤醒全绕行」）：`reserved_mask` 的 bit i = CPU i 保留给 housekeeping /
/// advisor。掩码是 `u32`——`cpu >= 32` 恒 `false`（容量之外无保留位）；
/// 右移不左移，核号再大也不是移位溢出点（升宽检查单②）。
#[inline]
pub fn reserved_bit(reserved_mask: u32, cpu: usize) -> bool {
    cpu < 64 && (reserved_mask as u64 >> cpu) & 1 != 0
}

/// 将旧切片长度转换为连续低位在线掩码，供兼容包装使用。
#[inline]
fn dense_online_mask(len: usize) -> u32 {
    if len >= 32 {
        u32::MAX
    } else {
        (1u32 << len).wrapping_sub(1)
    }
}

/// 在线核位判定；掩码位宽与 `PERCPU_SLOTS` 均为 32。
#[inline]
fn online_bit(online_mask: u32, cpu: usize) -> bool {
    cpu < PERCPU_SLOTS && cpu < 32 && (online_mask & (1u32 << cpu)) != 0
}

/// Normalize a task's remembered home CPU against the current schedulable set.
/// Hotplug can retire a CPU while a task is asleep; callers should use this
/// before sampling that CPU's capacity/utilization. `None` means the platform
/// published no schedulable CPU at all.
#[inline]
pub fn normalize_home_cpu(home: usize, online_mask: u32) -> Option<usize> {
    if online_mask == 0 {
        None
    } else if online_bit(online_mask, home) {
        Some(home)
    } else {
        Some(online_mask.trailing_zeros() as usize)
    }
}

/// 拉取和偷取都会把任务直接插入本核 RQ；本核必须在线且被同轮负载快照覆盖。
/// 缺失的槽不是空闲核；按 `len = 0` 参与判定会误触发拉取。
#[inline]
fn pull_destination_online(me: usize, lens: &[usize], online_mask: u32) -> bool {
    me < lens.len() && online_bit(online_mask, me)
}

/// 入队目标选择的纯判定面（`sched::enqueue_with_kick` 消费）。
///
/// 先执行可跨核资格门；不可跨核任务始终回落 CPU0，保持 `ring_insert_ok`
/// 的旧语义。可跨核任务接受在线且非 reserved 的请求核；请求核离线或保留
/// 时回落到在线非保留集合的最低真实 CPU 号。
#[inline]
pub fn enqueue_target_cpu(
    requested_cpu: usize,
    online_mask: u32,
    reserved_mask: u32,
    spread: bool,
    ttbr0: usize,
) -> usize {
    enqueue_target_cpu_aff(requested_cpu, online_mask, reserved_mask, spread, ttbr0, 0)
}

/// [`enqueue_target_cpu`] 的亲和形：可跨核任务且 `affinity ≠ 0` 时候选集收窄为 online ∩ affinity
/// （交集空回退全集——亲和失效不饿死）；其余任务与原函数逐位等价。`requested_cpu` 在收窄集内
/// 直接采纳（超时唤醒的 `timeout_target` 不知道亲和——这里是它的硬约束落点）。
pub fn enqueue_target_cpu_aff(
    requested_cpu: usize,
    online_mask: u32,
    reserved_mask: u32,
    spread: bool,
    ttbr0: usize,
    affinity: u32,
) -> usize {
    if !cross_cpu_eligible(spread, ttbr0) {
        return 0;
    }
    let online_mask = if affinity != 0 {
        let a = online_mask & affinity;
        if a != 0 { a } else { online_mask }
    } else {
        online_mask
    };
    if online_bit(online_mask, requested_cpu) && !reserved_bit(reserved_mask, requested_cpu) {
        return requested_cpu;
    }
    let allowed = online_mask & !reserved_mask;
    if allowed != 0 {
        return allowed.trailing_zeros() as usize;
    }
    0
}

/// 排空迁移没有常规放置的「留在源核」选项。`candidates` 已剔除源核、保留核、
/// 忙于其他迁移的目标及任务不可达核。容量缺口优先，其次按容量归一化的现有积压；
/// 平局时，短时延任务留更多余量，其他任务用能容纳它的最小档，再优先同 LLC。
/// 仅用真实逻辑核号索引；不把缺失快照、容量零或掩码空洞当空闲目标。
pub fn drain_target_cpu(
    mut candidates: u32,
    lens: &[usize],
    caps: &[u32],
    min_capacity: u32,
    latency_sensitive: bool,
    llc_mask: u32,
) -> Option<usize> {
    let mut best = None;
    while candidates != 0 {
        let cpu = candidates.trailing_zeros() as usize;
        candidates &= candidates - 1;
        let (Some(&len), Some(&cap)) = (lens.get(cpu), caps.get(cpu)) else { continue };
        if cap == 0 { continue; }
        let key = (
            min_capacity.saturating_sub(cap),
            load_equiv(len, cap),
            if latency_sensitive { u32::MAX - cap } else { cap },
            !online_bit(llc_mask, cpu),
            cpu,
        );
        if best.is_none_or(|old| key < old) {
            best = Some(key);
        }
    }
    best.map(|key| key.4)
}

/// Wave 2AX：多核拉取/偷取的**源核选择**（`on_irq_tick` 定时拉取与
/// `try_steal_one` 共用的纯面）。
///
/// 输入按核号索引：
/// - `lens`：各核 RQ 环长快照；
/// - `caps`：各核有效算力（Q10；本核取 `caps[me]`）；
/// - `misfits`：各核 `misfit_count > 0` 快照；
/// - `tick`：本核 LB tick 序号（misfit 臂的 mod-8 限速窗）。
///
/// 选择律（确定性，host 钉板）：
/// 1. **misfit 优先**：任一非本核满足 [`misfit_pull_due`]（有 misfit 候选
///    ∧ 本核算力严格更高 ∧ tick 命中限速窗）→ 取其中**最小核号**；
/// 2. 否则**负载优先**：任一非本核满足 [`pull_due`]（本核近空闲 ∧ 对方
///    显著更重）→ 取其中**最大环长**者，同长取最小核号；
/// 3. 都不满足 → `None`（不拉）。
///
/// 双核形（只有一个非本核）与旧「单对核判据」逐位等价：该核满足任一臂
/// 即返它。多核形把「对核」推广为「全域最优源核」，misfit 救援优先于
/// 深度失衡（性能瓶颈先于吞吐均衡）。
#[inline]
pub fn pull_peer_multi(
    me: usize,
    lens: &[usize],
    caps: &[u32],
    misfits: &[bool],
    tick: u64,
) -> Option<usize> {
    let Some(&mine) = lens.get(me) else {
        return None;
    };
    let my_cap = caps.get(me).copied().unwrap_or(0);
    let mut best_misfit: Option<usize> = None;
    let mut best_pull: Option<(usize, usize)> = None; // (cpu, len)
    for (cpu, &len) in lens.iter().enumerate() {
        if cpu == me {
            continue;
        }
        let cap = caps.get(cpu).copied().unwrap_or(0);
        let misfit = misfits.get(cpu).copied().unwrap_or(false);
        if misfit_pull_due(misfit, my_cap, cap, tick) {
            if best_misfit.is_none() {
                best_misfit = Some(cpu);
            }
        } else if pull_due(mine, len) {
            match best_pull {
                None => best_pull = Some((cpu, len)),
                Some((_, blen)) if len > blen => best_pull = Some((cpu, len)),
                _ => {}
            }
        }
    }
    if let Some(cpu) = best_misfit {
        return Some(cpu);
    }
    best_pull.map(|(cpu, _)| cpu)
}

/// 空闲核偷取（`idle_loop` / `park_recheck` 的 `try_steal_one`）的候选源核排序
/// （Wave 2AX 补修，2026-12-08 smp-sched 道巡检；零分配纯面）。
///
/// 与忙核定时拉取（[`pull_peer_multi`]）分道：空闲核本环已出选 `None`（无任何
/// 可运行任务），**不得**受 `pull_due(mine, theirs)` 门限或忙态 mod-8 限速阻挡
/// ——否则本环仅存 1 枚冻结/限流任务（`mine == 1`）而对核有 2 枚任务（`theirs == 2`）、
/// 本环存 ≥ 2 枚冻结/限流任务（`mine >= 2`）而对核满载、或对核恰有 1 枚可偷任务
/// （`theirs == 1`）时，空闲核会拒偷并停泊；多核下还须按优先级逐核尝试（首候选环上
/// 可能全是 `ttbr0 == 0` 不可偷的内核任务，须续试次候选）。
///
/// 排序律（确定性，仅收非本核且 `lens[cpu] > 0` 的核；按核号升序入列，
/// 严格更优才前移——同组同长保持入列的核号升序）：
/// 1. 失配救援优先：`misfits[cpu] && caps[me] > caps[cpu]`；
/// 2. 同组内环长更大者在前（先偷最忙核）。
///
/// 按序写入 `out`（至多 `out.len()` 项，超出容量的末位候选被丢弃），返回写入个数。
///
/// **CP-19 reserved 位（Wave 2CW；2026-12-10 并流补口）**：`reserved_mask` 的
/// bit i = CPU i 保留给 housekeeping / advisor——**保留核不进候选集**。并入
/// 调度流（[`pull_peer_multi_llc`] 已带保留核过滤）之后，本函数是多出来的
/// 那条偷取路：不吃掩码，空闲核就会把保留核上的任务偷走。
/// `reserved_mask == 0`（缺省）与并流前逐位等价（零漂移）。本函数只排
/// **源核**；偷取方自己是不是保留核由调用侧判（[`reserved_bit`]）。
pub fn idle_steal_order(
    me: usize,
    lens: &[usize],
    caps: &[u32],
    misfits: &[bool],
    reserved_mask: u32,
    out: &mut [usize],
) -> usize {
    idle_steal_order_online(
        me,
        lens,
        caps,
        misfits,
        reserved_mask,
        out,
        dense_online_mask(lens.len()),
    )
}

/// [`idle_steal_order`] 的稀疏在线核形；`online_mask` 的位号就是返回的真实
/// CPU 号，离线槽即使环长快照为零也不会进入候选序。
#[inline]
pub fn idle_steal_order_online(
    me: usize,
    lens: &[usize],
    caps: &[u32],
    misfits: &[bool],
    reserved_mask: u32,
    out: &mut [usize],
    online_mask: u32,
) -> usize {
    if !pull_destination_online(me, lens, online_mask) {
        return 0;
    }
    let my_cap = caps.get(me).copied().unwrap_or(0);
    let rescues = |cpu: usize| {
        misfits.get(cpu).copied().unwrap_or(false)
            && my_cap > caps.get(cpu).copied().unwrap_or(0)
    };
    let mut n = 0usize;
    for (cpu, &len) in lens.iter().enumerate() {
        if !online_bit(online_mask, cpu)
            || cpu == me
            || len == 0
            || reserved_bit(reserved_mask, cpu)
        {
            continue;
        }
        let mut pos = n;
        while pos > 0 {
            let prev = out[pos - 1];
            let ahead = (rescues(cpu) && !rescues(prev))
                || (rescues(cpu) == rescues(prev) && len > lens[prev]);
            if !ahead {
                break;
            }
            if pos < out.len() {
                out[pos] = prev;
            }
            pos -= 1;
        }
        if pos < out.len() {
            out[pos] = cpu;
            if n < out.len() {
                n += 1;
            }
        }
    }
    n
}

/// **Wave 2CV（CP-19 llc_mask 消费面·LB/偷取）**：同 LLC 优先的拉取/偷取
/// 源核选择。
///
/// 语义与 [`pull_peer_multi`] 同构，唯一差异在**负载臂同环长平局**：
/// - `llc_mask` 的 bit i = CPU i 与 me 共享 LLC；
/// - 平局时**同 LLC 者胜**（跨 LLC 只在严格更重〔更大环长〕时才赢——
///   负载优先，locality 只做 tie-breaker，不做硬过滤）；
/// - **misfit 救援臂不动**（性能瓶颈优先于吞吐均衡——救援语义不改）；
/// - `llc_mask == 0`（无拓扑数据）或全 1（单 LLC 域——QEMU 形）时与旧
///   函数逐位等价（host 全表对拍钉板）。
///
/// **CP-19 reserved 位（Wave 2CW）**：`reserved_mask` 的 bit i = CPU i 保留
/// 给 housekeeping / advisor——**保留核不进候选集**（LB/偷取/放置全绕行）。
///
/// 生产消费点 = `sched::select_pull_peer`（`on_irq_tick` 定时拉取的调度侧
/// 入口）。空闲核偷取（`try_steal_one`）2026-12-10 并流后走
/// [`idle_steal_order`]（同吃 `reserved_mask`），不再经过本函数。
#[inline]
pub fn pull_peer_multi_llc(
    me: usize,
    lens: &[usize],
    caps: &[u32],
    misfits: &[bool],
    tick: u64,
    llc_mask: u32,
    reserved_mask: u32,
) -> Option<usize> {
    pull_peer_multi_llc_online(
        me,
        lens,
        caps,
        misfits,
        tick,
        llc_mask,
        reserved_mask,
        dense_online_mask(lens.len()),
    )
}

/// [`pull_peer_multi_llc`] 的稀疏在线核形；返回值仍是原始 CPU 号。
#[inline]
pub fn pull_peer_multi_llc_online(
    me: usize,
    lens: &[usize],
    caps: &[u32],
    misfits: &[bool],
    tick: u64,
    llc_mask: u32,
    reserved_mask: u32,
    online_mask: u32,
) -> Option<usize> {
    if !pull_destination_online(me, lens, online_mask) {
        return None;
    }
    let mine = lens[me];
    let my_cap = caps.get(me).copied().unwrap_or(0);
    let mut best_misfit: Option<usize> = None;
    let mut best_pull: Option<(usize, usize)> = None; // (cpu, len)
    for (cpu, &len) in lens.iter().enumerate() {
        if !online_bit(online_mask, cpu)
            || cpu == me
            || reserved_bit(reserved_mask, cpu)
        {
            continue;
        }
        let cap = caps.get(cpu).copied().unwrap_or(0);
        let misfit = misfits.get(cpu).copied().unwrap_or(false);
        if misfit_pull_due(misfit, my_cap, cap, tick) {
            if best_misfit.is_none() {
                best_misfit = Some(cpu);
            }
        } else if pull_due(mine, len) {
            let cpu_same_llc = online_bit(llc_mask, cpu);
            match best_pull {
                None => best_pull = Some((cpu, len)),
                Some((bcpu, blen)) => {
                    let best_same_llc = online_bit(llc_mask, bcpu);
                    if len > blen || (len == blen && cpu_same_llc && !best_same_llc) {
                        best_pull = Some((cpu, len));
                    }
                }
            }
        }
    }
    if let Some(cpu) = best_misfit {
        return Some(cpu);
    }
    best_pull.map(|(cpu, _)| cpu)
}

/// **Wave 2DD（CP-19 容量感知 LB 首刀）**：容量归一化负载
/// `len × 1024 / cap`（**任务等价量**——`cap == 1024` 时 `load == len`；
/// `cap == 512` 时 `load == 2 × len`）。
///
/// 对称拓扑（`cap == 1024`）下与旧环长语义逐位等价；异构拓扑下同一
/// 环长在小核上折算出更高负载（`cap=512`、`len=1` → 2；`cap=1024`、
/// `len=1` → 1），负载臂据此看见真实失衡。
#[inline]
fn load_equiv(len: usize, cap: u32) -> u64 {
    q10_ratio(len as u64, cap)
}

/// **Wave 2DE（CP-19 容量感知唤醒迁核首刀）**：容量归一化压力
/// `util × 1024 / cap`（Q10 定点——`cap == 1024` 时 `pressure == util`；
/// `cap == 512` 时 `pressure == 2 × util`）。
///
/// 对称拓扑下与旧 util 语义逐位等价；异构拓扑下同一 util 在小核上
/// 折算出更高压力（`cap=512`、`util=400` → 800；`cap=1024`、
/// `util=400` → 400），唤醒迁核据此看见「小核已忙 / 大核仍有余量」。
#[inline]
fn util_pressure(util: u32, cap: u32) -> u64 {
    q10_ratio(util as u64, cap)
}

/// Q10 定点单源：`value × 1024 / cap`（`cap == 0` 钳 1 防除零）。
#[inline]
fn q10_ratio(value: u64, cap: u32) -> u64 {
    value.wrapping_mul(1024) / cap.max(1) as u64
}

/// **Wave 2DD**：容量感知拉取门（[`pull_due`] 的异构形）。
///
/// 与 [`pull_due`] 的两点差：
/// - **近空闲判据不动**（`mine <= 1`——语义是「本核环上只剩 monopolist」，
///   不是容量占用率；对称形逐位等价的地锚）；
/// - **失衡阈值容量归一化**：`peer_load ≥ my_load + PULL_K`（PULL_K=2
///   任务等价量）——小核上的同样环长折算更高负载，不会因为计数相等
///   就误判均衡。
///
/// 对称形（全核 `cap == 1024`）与 [`pull_due`] 逐位等价：
/// `load == len`，阈值退化为 `theirs ≥ mine + 2`。
#[inline]
fn pull_due_cap(mine_len: usize, my_load: u64, peer_load: u64) -> bool {
    mine_len <= 1 && peer_load >= my_load.saturating_add(PULL_K as u64)
}

/// **Wave 2DD（CP-19 真机大小核 LB/placement 对拍·LB 臂首刀）**：
/// [`pull_peer_multi_llc`] 的容量感知形。
///
/// - `asym == false`（对称拓扑 / EM 域对称 / 热降频未生效）→ 与
///   [`pull_peer_multi_llc`] 逐位等价（现役 QEMU 对称形态零漂移）；
/// - `asym == true`（在线核有效算力或 EM 域顶容量真实相异）→
///   负载臂改用 [`load_equiv`] 容量归一化负载（任务等价量：环长 × 1024 / 有效算力），
///   peer 选择按**最大归一化负载**（同载平局时同 LLC 者胜——locality
///   仍只做 tie-breaker，严格更重者仍胜）；misfit 救援臂不动（性能
///   瓶颈优先于吞吐均衡——救援语义与容量归一化正交）。
///
/// 生产消费点 = `sched::select_pull_peer`（`active_topology_asymmetric`
/// 门控——对称拓扑零漂移，异构拓扑真看见小核过载）。
#[inline]
pub fn pull_peer_multi_llc_cap(
    me: usize,
    lens: &[usize],
    caps: &[u32],
    misfits: &[bool],
    tick: u64,
    llc_mask: u32,
    reserved_mask: u32,
    asym: bool,
) -> Option<usize> {
    pull_peer_multi_llc_cap_online(
        me,
        lens,
        caps,
        misfits,
        tick,
        llc_mask,
        reserved_mask,
        asym,
        dense_online_mask(lens.len()),
    )
}

/// [`pull_peer_multi_llc_cap`] 的稀疏在线核形；离线零槽不参与负载比较。
#[inline]
pub fn pull_peer_multi_llc_cap_online(
    me: usize,
    lens: &[usize],
    caps: &[u32],
    misfits: &[bool],
    tick: u64,
    llc_mask: u32,
    reserved_mask: u32,
    asym: bool,
    online_mask: u32,
) -> Option<usize> {
    if !asym {
        return pull_peer_multi_llc_online(
            me,
            lens,
            caps,
            misfits,
            tick,
            llc_mask,
            reserved_mask,
            online_mask,
        );
    }
    if !pull_destination_online(me, lens, online_mask) {
        return None;
    }
    let my_cap = caps.get(me).copied().unwrap_or(0);
    let my_len = lens[me];
    let my_load = load_equiv(my_len, my_cap);
    let mut best_misfit: Option<usize> = None;
    let mut best_pull: Option<(usize, u64)> = None; // (cpu, load)
    for (cpu, &len) in lens.iter().enumerate() {
        if !online_bit(online_mask, cpu)
            || cpu == me
            || reserved_bit(reserved_mask, cpu)
        {
            continue;
        }
        let cap = caps.get(cpu).copied().unwrap_or(0);
        let misfit = misfits.get(cpu).copied().unwrap_or(false);
        if misfit_pull_due(misfit, my_cap, cap, tick) {
            if best_misfit.is_none() {
                best_misfit = Some(cpu);
            }
        } else {
            let peer_load = load_equiv(len, cap);
            if pull_due_cap(my_len, my_load, peer_load) {
                let cpu_same_llc = online_bit(llc_mask, cpu);
                match best_pull {
                    None => best_pull = Some((cpu, peer_load)),
                    Some((bcpu, bload)) => {
                        let best_same_llc = online_bit(llc_mask, bcpu);
                        if peer_load > bload
                            || (peer_load == bload && cpu_same_llc && !best_same_llc)
                        {
                            best_pull = Some((cpu, peer_load));
                        }
                    }
                }
            }
        }
    }
    if let Some(cpu) = best_misfit {
        return Some(cpu);
    }
    best_pull.map(|(cpu, _)| cpu)
}

/// 放置的深度失衡判据（`sched.rs::place` 律⑤，与定时拉取同 K）：本核环长
/// 不少于对核加 K → 改道对核；否则本核优先（Wave 2K：饱和加防 `usize::MAX` 溢出）。
#[inline]
pub fn place_route_other(mine: usize, theirs: usize) -> bool {
    theirs <= usize::MAX - PULL_K as usize && mine >= theirs + PULL_K as usize
}

/// Wave 2AW：多核放置的深度失衡判据（`place_route_other` 的全域槽推广）。
///
/// `me` 是发起放置的**本核核号**，`lens` 的下标 = 核号（生产面长度 ≤
/// [`PERCPU_SLOTS`]；`me >= lens.len()` 返 `None`）。在「非本核」里取**最小环长**
/// 者（同长取最小核号——遍历序确定性），按 [`place_route_other`] 判
/// `lens[me] ≥ min + K`（防 `usize::MAX` 饱和相等误判）→ 返 `Some(该核)`，否则
/// `None`（本核优先）。双核形下对 `me = 0 / 1` 与 [`place_route_other`] 全域
/// 逐位等价（2026-12-08 smp-sched 道修补：原实现把形参 `mine` 同时当核号跳过
/// 与当本核环长比 `blen + K`，调用方传 `me = 0/1` 时 `0/1 >= blen + 2` 恒假，
/// 双核深度失衡放置完全失灵，多核 `me >= 2` 则拿核号当环长乱改道）。
#[inline]
pub fn place_route_multi(me: usize, lens: &[usize]) -> Option<usize> {
    let Some(&mine) = lens.get(me) else {
        return None;
    };
    let mut best: Option<(usize, usize)> = None; // (cpu, len)
    for (cpu, &len) in lens.iter().enumerate() {
        if cpu == me {
            continue;
        }
        match best {
            None => best = Some((cpu, len)),
            Some((_, blen)) if len < blen => best = Some((cpu, len)),
            _ => {}
        }
    }
    match best {
        Some((cpu, blen)) if place_route_other(mine, blen) => Some(cpu),
        _ => None,
    }
}

/// **Wave 2CU（CP-19 llc_mask 消费面·放置）**：同 LLC 优先的放置深度失衡
/// 目标核选择。
///
/// 语义与 [`place_route_multi`] 同构，唯一差异在**同环长平局**：
/// - `llc_mask` 的 bit i = CPU i 与 mine 共享 LLC；
/// - 平局时**同 LLC 者胜**（跨 LLC 只在严格更空〔更小环长〕时才赢——
///   负载优先，locality 只做 tie-breaker，不做硬过滤）；
/// - `llc_mask == 0`（无拓扑数据）或全 1（单 LLC 域——QEMU 形）时与
///   [`place_route_multi`] **逐位等价**（含 `usize::MAX` 饱和边界——末判直调
///   [`place_route_other`]。2026-12-10 并流补齐：原实现末判用
///   `saturating_add`，本核与最空对核同为 `usize::MAX` 时会误改道；
///   `place_route_multi` 的核号/环长形参混淆已随 #866 修补，首参即本核核号）。
///
/// **CP-19 reserved 位（Wave 2CW）**：`reserved_mask` 的 bit i = CPU i 保留
/// 给 housekeeping / advisor——**保留核不进候选集**（LB/偷取/放置全绕行）。
///
/// 生产消费点 = `sched::place`（律⑤深度失衡路径）。
#[inline]
pub fn place_route_multi_llc(
    mine: usize,
    lens: &[usize],
    llc_mask: u32,
    reserved_mask: u32,
) -> Option<usize> {
    place_route_multi_llc_online(
        mine,
        lens,
        llc_mask,
        reserved_mask,
        dense_online_mask(lens.len()),
    )
}

/// [`place_route_multi_llc`] 的稀疏在线核形；返回真实 CPU 号。
#[inline]
pub fn place_route_multi_llc_online(
    mine: usize,
    lens: &[usize],
    llc_mask: u32,
    reserved_mask: u32,
    online_mask: u32,
) -> Option<usize> {
    let my_len = lens.get(mine).copied().unwrap_or(0);
    let mut best: Option<(usize, usize)> = None; // (cpu, len)
    for (cpu, &len) in lens.iter().enumerate() {
        if !online_bit(online_mask, cpu)
            || cpu == mine
            || reserved_bit(reserved_mask, cpu)
        {
            continue;
        }
        let cpu_same_llc = online_bit(llc_mask, cpu);
        match best {
            None => best = Some((cpu, len)),
            Some((bcpu, blen)) => {
                let best_same_llc = online_bit(llc_mask, bcpu);
                if len < blen || (len == blen && cpu_same_llc && !best_same_llc) {
                    best = Some((cpu, len));
                }
            }
        }
    }
    match best {
        Some((cpu, blen)) if place_route_other(my_len, blen) => Some(cpu),
        _ => None,
    }
}

/// **Wave 2DD（CP-19 容量感知放置首刀）**：
/// [`place_route_multi_llc`] 的容量感知形。
///
/// - `asym == false` → 与 [`place_route_multi_llc`] 逐位等价（对称拓扑
///   零漂移）；
/// - `asym == true` → 深度失衡判据改用 [`load_equiv`] 容量归一化负载
///   （任务等价量：环长 × 1024 / 有效算力）：非本核里取**最小归一化
///   负载**者（同载平局时同 LLC 者胜——locality 仍只做 tie-breaker，
///   严格更空者仍胜）；`my_load ≥ min_load + PULL_K` 才改道，否则本核
///   优先。对称形（全核 `cap == 1024`）下 `load == len`，与旧函数
///   逐位等价。
///
/// 生产消费点 = `sched::place`（`active_topology_asymmetric` 门控）。
#[inline]
pub fn place_route_multi_llc_cap(
    mine: usize,
    lens: &[usize],
    caps: &[u32],
    llc_mask: u32,
    reserved_mask: u32,
    asym: bool,
) -> Option<usize> {
    place_route_multi_llc_cap_online(
        mine,
        lens,
        caps,
        llc_mask,
        reserved_mask,
        asym,
        dense_online_mask(lens.len()),
    )
}

// K4 刀 3：加速器表——NPU/GPU/DSP 的 util 进负载快照，驱动接缝在 sched::accel
// 维护。这里仍只做**纯值**：定长表 `(kind, util_q12)`，驱动/模拟器登记 util（0..4096 q12），
// 调度器聚合读；submit/cancel/completion 的 fn-table 和 IRQ-safe ring 属于 sched 层，避免
// balface 引入 HAL/IRQ 依赖。
//
// kind 域（add-only）：0 = 保留（空槽）、1 = GPU、2 = NPU、3 = DSP、4 = ISP。

/// 加速器槽上限——per-CPU 32 槽同量级（真机不会超过个位数）。
pub const ACCEL_SLOTS: usize = 8;
pub const ACCEL_KIND_NONE: u8 = 0;
pub const ACCEL_KIND_GPU: u8 = 1;
pub const ACCEL_KIND_NPU: u8 = 2;
pub const ACCEL_KIND_DSP: u8 = 3;
pub const ACCEL_KIND_ISP: u8 = 4;

/// 一张加速器表——纯值语义，调用方（sched）用原子或锁包。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccelTable {
    pub kinds: [u8; ACCEL_SLOTS],
    pub utils: [u32; ACCEL_SLOTS], // q12：0..=4096 = 0..100%
    pub n: usize,
}

impl AccelTable {
    pub const EMPTY: AccelTable = AccelTable { kinds: [ACCEL_KIND_NONE; ACCEL_SLOTS], utils: [0; ACCEL_SLOTS], n: 0 };

    /// 登记一槽（同 kind 已存在 → 更新 util；满 → 返 false 不改）。
    pub fn upsert(&mut self, kind: u8, util_q12: u32) -> bool {
        if kind == ACCEL_KIND_NONE || util_q12 > 4096 {
            return false;
        }
        if let Some(i) = (0..self.n).find(|&i| self.kinds[i] == kind) {
            self.utils[i] = util_q12;
            return true;
        }
        if self.n >= ACCEL_SLOTS {
            return false;
        }
        self.kinds[self.n] = kind;
        self.utils[self.n] = util_q12;
        self.n += 1;
        true
    }

    /// 某 kind 的 util（不存在 → 0）。
    pub fn util_of(&self, kind: u8) -> u32 {
        (0..self.n).find(|&i| self.kinds[i] == kind).map_or(0, |i| self.utils[i])
    }

    /// 全部加速器的**最大** util——调度器最关心的"最忙的那块"（不是平均：一块 NPU 满载时
    /// 平均值会被三块空闲的 GPU 稀释）。
    pub fn max_util(&self) -> u32 {
        self.utils[..self.n].iter().copied().max().unwrap_or(0)
    }

    /// 全部加速器 util 之和（q12，饱和到 u32）——带宽/功耗视角。
    pub fn sum_util(&self) -> u32 {
        self.utils[..self.n].iter().fold(0u32, |a, b| a.saturating_add(*b))
    }
}

/// K4 刀 3c：Compute 任务的"本地跑 vs 卸载到加速器"建议——纯决策。
///
/// 输入：CPU 总 util（q12，`berry_sched::total_util_q12`）、最忙加速器 util（q12，
/// `accel::max_util`）、加速器是否在席（`has_accel = slots > 0`）。
/// 律（偏保守——卸载有提交/回传开销，错卸比不错卸贵）：
/// - 无加速器 → `Local`；
/// - CPU 不忙（≤ `CPU_RELAXED_Q10` 50%）→ `Local`——本地跑最省（省了提交开销）；
/// - CPU 忙且加速器松（≤ `ACCEL_RELAXED_Q10` 25%）→ `Offload`——CPU 让出来，加速器接；
/// - CPU 忙且加速器也忙（> 75%）→ `Local`——排队的加速器比忙 CPU 更慢；
/// - CPU 忙、加速器中载（25%–75%）→ `Contended`——两边都紧，框架自己定（默认本地）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offload {
    Local,
    Offload,
    Contended,
}

pub const CPU_RELAXED_Q12: u32 = 2048; // 50%
pub const ACCEL_RELAXED_Q12: u32 = 1024; // 25%
pub const ACCEL_BUSY_Q12: u32 = 3072; // 75%

pub const fn offload_decision(cpu_util_q12: u32, accel_max_q12: u32, has_accel: bool) -> Offload {
    if !has_accel {
        return Offload::Local;
    }
    let cpu_busy = cpu_util_q12 > CPU_RELAXED_Q12;
    match (cpu_busy, accel_max_q12) {
        (false, _) => Offload::Local,
        (true, a) if a <= ACCEL_RELAXED_Q12 => Offload::Offload,
        (true, a) if a > ACCEL_BUSY_Q12 => Offload::Local,
        (true, _) => Offload::Contended,
    }
}

/// K4 刀 2：带宽感知后选——访存密集（MemoryBound）任务的 `place()` 第二级。
///
/// `routed` = 几何/容量 route 选出的核；`in_llc` = 目标 LLC 的候选掩码（已减 reserved/离线）。
/// 律：
/// - `in_llc == 0` → `routed`（没得选）；
/// - `routed ∈ in_llc` 且 `stall[routed] <= relaxed` → `routed`（route 够好——不换）；
/// - 否则在 `in_llc` 里找 `stall <= relaxed` 的核，多核同松取 `lens` 最小；找到返回它；
/// - 全紧 → `routed`（route 结果兜底——不因为"都紧"就乱选）。
///
/// **route 选到 `in_llc` 外时不尊重**——MemoryBound 的 LLC 是反亲和选定的，LLC 外 = 和别人
/// 抢缓存；宁要 LLC 内的松核。`stall_of`/`len_of` 是读函数（调用方闭包）——纯面不碰原子。
pub fn bandwidth_pick(
    routed: usize,
    in_llc: u32,
    relaxed_q10: u32,
    stall_of: impl Fn(usize) -> u32,
    len_of: impl Fn(usize) -> usize,
) -> usize {
    if in_llc == 0 {
        return routed;
    }
    if in_llc & (1 << routed) != 0 && stall_of(routed) <= relaxed_q10 {
        return routed;
    }
    let mut best: Option<(usize, usize)> = None;
    let mut m = in_llc;
    while m != 0 {
        let c = m.trailing_zeros() as usize;
        m &= m - 1;
        if stall_of(c) <= relaxed_q10 {
            let l = len_of(c);
            if best.map_or(true, |(bl, _)| l < bl) {
                best = Some((l, c));
            }
        }
    }
    best.map_or(routed, |(_, c)| c)
}

/// [`place_route_multi_llc_cap`] 的稀疏在线核形；离线零槽不参与最空核选择。
#[inline]
pub fn place_route_multi_llc_cap_online(
    mine: usize,
    lens: &[usize],
    caps: &[u32],
    llc_mask: u32,
    reserved_mask: u32,
    asym: bool,
    online_mask: u32,
) -> Option<usize> {
    if !asym {
        return place_route_multi_llc_online(mine, lens, llc_mask, reserved_mask, online_mask);
    }
    let my_cap = caps.get(mine).copied().unwrap_or(0);
    let my_len = lens.get(mine).copied().unwrap_or(0);
    let my_load = load_equiv(my_len, my_cap);
    let mut best: Option<(usize, u64)> = None; // (cpu, load)
    for (cpu, &len) in lens.iter().enumerate() {
        if !online_bit(online_mask, cpu)
            || cpu == mine
            || reserved_bit(reserved_mask, cpu)
        {
            continue;
        }
        let cap = caps.get(cpu).copied().unwrap_or(0);
        let load = load_equiv(len, cap);
        let cpu_same_llc = online_bit(llc_mask, cpu);
        match best {
            None => best = Some((cpu, load)),
            Some((bcpu, bload)) => {
                let best_same_llc = online_bit(llc_mask, bcpu);
                if load < bload || (load == bload && cpu_same_llc && !best_same_llc) {
                    best = Some((cpu, load));
                }
            }
        }
    }
    match best {
        Some((cpu, bload)) if my_load >= bload.saturating_add(PULL_K as u64) => Some(cpu),
        _ => None,
    }
}

/// 放置判序的结果（[`place_path`]）：落哪个核，走的是哪条律。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacePath {
    /// 舰队放置目标被采纳，落该核。
    Fleet(usize),
    /// EAS 选核，落该核。
    Eas(usize),
    /// 深度失衡：改道对核。
    RouteOther,
    /// 本核优先。
    RouteHome,
}

/// 放置判序（`sched.rs::place` 消费，host 钉板）：舰队放置目标在席 → 恒落
/// 目标核，EAS 与深度失衡判据都不再看；否则 EAS 有意见 → 落它选的核；
/// 否则深度失衡判据（[`place_route_other`]）。调用方先把放置律①到④的
/// 任务早退回家核，本面只判可铺核且有地址空间的任务。
#[inline]
pub fn place_path(fleet: Option<usize>, eas: Option<usize>, mine: usize, theirs: usize) -> PlacePath {
    if let Some(cpu) = fleet {
        return PlacePath::Fleet(cpu);
    }
    if let Some(cpu) = eas {
        return PlacePath::Eas(cpu);
    }
    if place_route_other(mine, theirs) {
        PlacePath::RouteOther
    } else {
        PlacePath::RouteHome
    }
}

/// 舰队放置目标的读法（`sched.rs::place` 消费）：`raw` 是目标核号时给出它；
/// 其余值（含「不在席」的哨兵 `usize::MAX`）都是不在席。核域 =
/// [`PERCPU_SLOTS`]。
#[inline]
pub fn fleet_target_of(raw: usize) -> Option<usize> {
    if raw < PERCPU_SLOTS { Some(raw) } else { None }
}

/// 可跨核资格（跨核路径共用的前两值）：`spread`（可铺核——放置律④，
/// process 根等不可铺核任务恒家核）∧ `ttbr0 != 0`（有地址空间——放置律①，
/// 无表内核任务恒 CPU0，内核串行纪元不变量）。偷取滤网、定时拉取（复用
/// 偷取）与唤醒迁核都从这一对判据出发。判例见雷册 §A176。
#[inline]
pub fn cross_cpu_eligible(spread: bool, ttbr0: usize) -> bool {
    spread && ttbr0 != 0
}

/// 入环资格律（`sched.rs::enqueue_with_kick` 的结构断言消费）：不可跨核的
/// 任务只进 CPU0 的环。无表内核任务恒 CPU0——其中的关中断包络只排除本核
/// 中断，换核即与中断侧生产者并发；不可铺核任务的家核恒是 CPU0（放置
/// 律①④，place 的早退）。按目标环判、不读 `home_cpu`：迁核路径先改写
/// home 再入环，按 home 判会被改写绕过。判例见雷册 §A176。
#[inline]
pub fn ring_insert_ok(spread: bool, ttbr0: usize, cpu: usize) -> bool {
    cpu == 0 || cross_cpu_eligible(spread, ttbr0)
}

/// 偷取 victim 过滤（F-E2 双过滤 + eligible 滤跳过）：可跨核资格
/// （[`cross_cpu_eligible`]：可铺核的 EL0 用户进程与显式可迁移的带表
/// 内核任务）∧ `eligible`（出选资格，sched class 判据注入）。任一 false
/// 即跳过该候选（扫描继续）。ttbr0 域 = usize（Task 字段原生域）。
#[inline]
pub fn steal_filter(spread: bool, ttbr0: usize, eligible: bool) -> bool {
    cross_cpu_eligible(spread, ttbr0) && eligible
}

/// CPU 亲和（硬约束）对某核的放行：mask 0 = 无约束（恒放行）；否则 bit `cpu` 须置位。
/// `place()` 候选收窄 / 唤醒选核 / 偷取 victim 扫描三处共用（sched 内联同律，这里给 host 钉板）。
#[inline]
pub const fn affinity_allows(affinity: u32, cpu: usize) -> bool {
    // cpu ≥ 32（域外）：按"不在 mask 内"处理——Rust 的 `>>` 对溢出移位是 panic（debug）/
    // 掩码（release），不依赖它；三处调用者的 cpu 都 ≤31，这里是纯函数面的防御。
    affinity == 0 || (cpu < 32 && (affinity >> cpu) & 1 != 0)
}

// ---- F4 wake 迁移门（SMP-01 §3.4 遗留修的判定律单源，W3-Q87）----
//
// [`sched.rs::eas_wake_pick`]（2026-11-16 owner 跨根合流笔 c1f695be9 落
// base）双门的判定律——负载动机迁移（非能量判据）：
// - 触发门：home 核 util > 80%（1024 归一 → > 819）——home 不忙不迁
//   （防乒乓第一门，`crate::policy::placement_hint_ungated` 头注自述
//   「防乒乓第一门 = overutil_judgment 同尺」——emface 80% 常量族）；
// - 容量门：对核 util < 75%（spare > 25% → util < 768）——对核不闲
//   无处可去；
// - 不吃 overutil 让位（wake 面的触发条件恰是 home 过载——若沿用
//   overutil 门控则迁移结构性死火；Linux 平行律：overutil 时 EAS
//   退场，但 wake 路负载均衡照常工作）；
// - 防乒乓：迁移后改写 `home_cpu`（下次 wake 从新 home 出发）——物理
//   臂留 sched（Task 指针写不在纯面）；
// - 单核零改：`par_enabled == false` 恒 home——**此短路在 sched 壳**
//   （HAL 调用不入纯面），纯面只钉双门数学。
//
// 域界：util 读（`crate::util::cpu_util`）与 home_cpu 改写留 sched
// （原子/指针物理臂）；本面只钉「两门怎么判」的数定律。

/// wake 迁移触发门阈值（80%，1024 归一）：home util **严格大于** 819
/// 才开迁移评估（819 = 80% × 1024 / 1000 = 819.2 → 819——与内核内联
/// 魔数 819 逐字对齐）。与 emface `overutil` 80% 常量族同尺（EAS 让位
/// 律的唤醒路镜像——wake 面不吃让位但同尺触发）。
pub const WAKE_MIGRATE_UTIL: u32 = 819;

/// wake 迁移容量门阈值（75%，1024 归一）：对核 util **严格小于** 768
/// 才有 spare（768 = 75% × 1024 / 1000 = 768 恰值——spare > 25%）。对核
/// util ≥ 768 = 无余量，无处可去。
pub const WAKE_SPARE_UTIL: u32 = 768;

/// F4 wake 迁移双门（纯判定律——`sched.rs::eas_wake_pick` 消费）：
/// `home_util > 819`（触发门：home 忙）∧ `other_util < 768`（容量门：
/// 对核有 spare）→ 迁移。任一门不过 → 留 home。恰界值钉板（819 拒 /
/// 820 过 / 767 过 / 768 拒）见测试；判序 = 触发门先（home 不忙的常见
/// 态在第一门即返）。消费侧把两核 util 作急切实参传入，这一判序在纯面内
/// 省的是一次比较，不是一次读。域 = u32（`util::cpu_util` 的 1024 归一
/// 原生域——消费点零转换）。
///
/// 单核短路（`par_enabled()==false` 恒 home）与防乒乓改写（迁移后
/// `home_cpu = other`）是 sched 壳的物理臂，不在此面——纯面输入已是
/// 两核 util 快照，无 HAL 依赖。
#[inline]
pub fn wake_migrate_gate(home_util: u32, other_util: u32) -> bool {
    home_util > WAKE_MIGRATE_UTIL && other_util < WAKE_SPARE_UTIL
}

/// 唤醒迁核的资格律（纯判定——`sched.rs::eas_wake_pick` 消费）：可跨核
/// （[`cross_cpu_eligible`]，与偷取滤网同一对判据）∧ 双门
/// （[`wake_migrate_gate`]）。纯面判序是资格门在前：无资格者不进双门。
#[inline]
pub fn wake_migrate_eligible(spread: bool, ttbr0: usize, home_util: u32, other_util: u32) -> bool {
    cross_cpu_eligible(spread, ttbr0) && wake_migrate_gate(home_util, other_util)
}

/// Wave 2BN：唤醒迁核的全域目标核选择（[`wake_migrate_eligible`] 的多核推广）。
///
/// `utils` 的下标 = 核号（生产面长度 ≤ [`PERCPU_SLOTS`]；本面只做纯算术，
/// 不执法域界），`home` 是当前家核。选择律（确定性，host 钉板）：
/// 1. **资格门**：不可跨核（`spread == false` 或 `ttbr0 == 0`）→ `None`；
/// 2. 否则在「非 home」里取**最小 util**者（同 util 取最小核号——遍历序
///    确定性）；
/// 3. 双门（[`wake_migrate_gate`]）：home util > 819 ∧ 最小 util < 768
///    → `Some(该核)`；否则 `None`（留 home）。
///
/// 双核形下与 [`wake_migrate_eligible`] 逐位等价（host 全表对拍钉板）。
/// 多核形把「对核」推广为「全域最闲核」——对称拓扑下唤醒迁移不再被
/// `1 - home` 钉死在 1 号核。
#[inline]
pub fn wake_migrate_multi(
    spread: bool,
    ttbr0: usize,
    home: usize,
    utils: &[u32],
) -> Option<usize> {
    if !cross_cpu_eligible(spread, ttbr0) {
        return None;
    }
    let home_util = *utils.get(home)?;
    let mut best: Option<(usize, u32)> = None; // (cpu, util)
    for (cpu, &util) in utils.iter().enumerate() {
        if cpu == home {
            continue;
        }
        match best {
            None => best = Some((cpu, util)),
            Some((_, bu)) if util < bu => best = Some((cpu, util)),
            _ => {}
        }
    }
    let (cpu, util) = best?;
    if wake_migrate_gate(home_util, util) {
        Some(cpu)
    } else {
        None
    }
}

/// **Wave 2CT（CP-19 llc_mask 消费面首刀）**：同 LLC 优先的唤醒迁核目标选择。
///
/// 语义与 [`wake_migrate_multi`] 完全同构，唯一差异在**同 util 平局**：
/// - `llc_mask` 的 bit i = CPU i 与 home 共享 LLC；
/// - 平局时**同 LLC 者胜**（跨 LLC 只在严格更闲时才赢——负载优先，locality
///   只做 tie-breaker，不做硬过滤）；
/// - `llc_mask == 0`（无拓扑数据）或全 1（单 LLC 域）时与旧函数逐位等价
///   （QEMU 单域零漂移）。
///
/// **CP-19 reserved 位（Wave 2CW）**：`reserved_mask` 的 bit i = CPU i 保留
/// 给 housekeeping / advisor——**保留核不进候选集**（LB/偷取/放置全绕行）。
///
/// 生产消费点 = `sched::eas_wake_pick`（F4 双门路径）。
#[inline]
pub fn wake_migrate_multi_llc(
    spread: bool,
    ttbr0: usize,
    home: usize,
    utils: &[u32],
    llc_mask: u32,
    reserved_mask: u32,
) -> Option<usize> {
    wake_migrate_multi_llc_online(
        spread,
        ttbr0,
        home,
        utils,
        llc_mask,
        reserved_mask,
        dense_online_mask(utils.len()),
    )
}

/// [`wake_migrate_multi_llc`] 的稀疏在线核形；返回值保持真实 CPU 号。
#[inline]
pub fn wake_migrate_multi_llc_online(
    spread: bool,
    ttbr0: usize,
    home: usize,
    utils: &[u32],
    llc_mask: u32,
    reserved_mask: u32,
    online_mask: u32,
) -> Option<usize> {
    if !cross_cpu_eligible(spread, ttbr0) {
        return None;
    }
    let home_util = *utils.get(home)?;
    let mut best: Option<(usize, u32)> = None; // (cpu, util)
    for (cpu, &util) in utils.iter().enumerate() {
        if !online_bit(online_mask, cpu)
            || cpu == home
            || reserved_bit(reserved_mask, cpu)
        {
            continue;
        }
        let cpu_same_llc = online_bit(llc_mask, cpu);
        match best {
            None => best = Some((cpu, util)),
            Some((bcpu, bu)) => {
                let best_same_llc = online_bit(llc_mask, bcpu);
                if util < bu || (util == bu && cpu_same_llc && !best_same_llc) {
                    best = Some((cpu, util));
                }
            }
        }
    }
    let (cpu, util) = best?;
    if wake_migrate_gate(home_util, util) {
        Some(cpu)
    } else {
        None
    }
}

/// **Wave 2DE**：容量感知唤醒迁核双门（[`wake_migrate_gate`] 的异构形）。
///
/// 与 [`wake_migrate_gate`] 的唯一差：两门输入从 **util** 换成
/// **容量归一化压力**（[`util_pressure`]——`util × 1024 / cap`）；
/// 阈值不变（`> 819` / `< 768`——对称 `cap == 1024` 下压力 == util，
/// 与旧函数逐位等价）。异构拓扑下小核的同一 util 折算更高压力，
/// 「home 忙」与「对核有 spare」两门都真看见容量差。
#[inline]
fn wake_migrate_gate_cap(home_pressure: u64, other_pressure: u64) -> bool {
    home_pressure > WAKE_MIGRATE_UTIL as u64 && other_pressure < WAKE_SPARE_UTIL as u64
}

/// **Wave 2DE（CP-19 真机大小核唤醒迁核对拍·F4 回退臂首刀）**：
/// [`wake_migrate_multi_llc`] 的容量感知形。
///
/// - `asym == false`（对称拓扑 / EM 域对称 / 热降频未生效）→ 与
///   [`wake_migrate_multi_llc`] 逐位等价（现役 QEMU 对称形态零漂移）；
/// - `asym == true`（在线核有效算力或 EM 域顶容量真实相异）→
///   双门与目标核选择都改用 [`util_pressure`] 容量归一化压力：
///   非 home 里取**最小压力**者（同压平局时同 LLC 者胜——locality
///   仍只做 tie-breaker，严格更闲者仍胜）；`home_pressure > 819 ∧
///   min_pressure < 768` 才迁，否则留 home。对称形（全核
///   `cap == 1024`）下 `pressure == util`，与旧函数逐位等价。
///
/// 生产消费点 = `sched::eas_wake_pick`（EAS v2 拒绝后的 F4 回退路径，
/// `active_topology_asymmetric` 门控）。
#[inline]
pub fn wake_migrate_multi_llc_cap(
    spread: bool,
    ttbr0: usize,
    home: usize,
    utils: &[u32],
    caps: &[u32],
    llc_mask: u32,
    reserved_mask: u32,
    asym: bool,
) -> Option<usize> {
    wake_migrate_multi_llc_cap_online(
        spread,
        ttbr0,
        home,
        utils,
        caps,
        llc_mask,
        reserved_mask,
        asym,
        dense_online_mask(utils.len()),
    )
}

/// [`wake_migrate_multi_llc_cap`] 的稀疏在线核形；离线 util 零槽不参与
/// 最小压力比较。
#[inline]
pub fn wake_migrate_multi_llc_cap_online(
    spread: bool,
    ttbr0: usize,
    home: usize,
    utils: &[u32],
    caps: &[u32],
    llc_mask: u32,
    reserved_mask: u32,
    asym: bool,
    online_mask: u32,
) -> Option<usize> {
    if !asym {
        return wake_migrate_multi_llc_online(
            spread,
            ttbr0,
            home,
            utils,
            llc_mask,
            reserved_mask,
            online_mask,
        );
    }
    if !cross_cpu_eligible(spread, ttbr0) {
        return None;
    }
    let home_cap = caps.get(home).copied().unwrap_or(0);
    let home_util = *utils.get(home)?;
    let home_pressure = util_pressure(home_util, home_cap);
    let mut best: Option<(usize, u64)> = None; // (cpu, pressure)
    for (cpu, &util) in utils.iter().enumerate() {
        if !online_bit(online_mask, cpu)
            || cpu == home
            || reserved_bit(reserved_mask, cpu)
        {
            continue;
        }
        let cap = caps.get(cpu).copied().unwrap_or(0);
        let pressure = util_pressure(util, cap);
        let cpu_same_llc = online_bit(llc_mask, cpu);
        match best {
            None => best = Some((cpu, pressure)),
            Some((bcpu, bpressure)) => {
                let best_same_llc = online_bit(llc_mask, bcpu);
                if pressure < bpressure
                    || (pressure == bpressure && cpu_same_llc && !best_same_llc)
                {
                    best = Some((cpu, pressure));
                }
            }
        }
    }
    let (cpu, pressure) = best?;
    if wake_migrate_gate_cap(home_pressure, pressure) {
        Some(cpu)
    } else {
        None
    }
}

/// 判定**在线核集合**是否存在真实异构容量差异（`sched.rs::
/// active_topology_asymmetric` 的纯判定律投影）：
/// - `eff_caps`：在线核的有效算力快照（HAL `cpu_effective_capacity`）。
/// - `em_caps`：在线核所在 EM 域的域顶容量快照（`em_max_capacity_of_cpu`）。
/// - `em_symmetric`：全局 EM 域对称位（`em_is_symmetric`——含死掩码域豁免）。
///
/// 判序：有效算力任一核异于首核 → true（热降频/微架构差）；否则全局 EM
/// 对称 → false（死掩码域不误触发）；否则 EM 域顶容量任一核异于首核 →
/// true。`eff_caps`/`em_caps` 须同长且按 CPU 号排列；空序列恒 false。
#[inline]
pub fn active_topology_asymmetric(eff_caps: &[u32], em_caps: &[u32], em_symmetric: bool) -> bool {
    let caps_differ = |caps: &[u32]| -> bool {
        match caps.first() {
            Some(&first) => caps.iter().any(|&c| c != first),
            None => false,
        }
    };
    if caps_differ(eff_caps) {
        return true;
    }
    if em_symmetric {
        return false;
    }
    caps_differ(em_caps)
}

// ---- per-CPU 计数器路由/求和判定律（04 号调度审计机会三，W3-Q96）----
//
// [`sched.rs`] 四个最高频计数器（IRQ_TICKS/SWITCHES/SWITCHES_TT/
// PREEMPT_CKPT_HITS）原为单 `static AtomicU64`——SMP 参与态下双核对同一
// cache line 做 Relaxed RMW，忙对稳态（现役双核各跑一个分时任务）每 tick +
// 每 switch + 每 syscall 至少四次跨核行乒乓（04 号审计「SMP 经典反模式」
// 判词）。per-CPU 化 = 写侧按 `cpu_id()` 写本核槽（LB_TICKS `[AtomicU64; PERCPU_SLOTS]`
// 判例同款，sched.rs）、读侧求和。本面钉「槽怎么路由、和怎么读」的
// 数定律；原子槽物理臂留 sched（同域界纪律）。
//
// 语义保持律（读侧全为快照/增长型断言，无等值比较依赖——审计原文
// 机会三「风险与守卫」节论证）：
// - watchdog `switches > last`（增长型）与 soakmon 周期采样：求和快照安全
//   （全域槽和有 ns 级非原子窗，增长型断言不受影响）；
// - G1.5 `tel >= switches_tt`：求和快照仍是全域槽和，但分槽之后对核的切换不经 KL——「klock 窗内同窗」
//   这一句不再成立；断言面靠遥测环分子先行律立住（写点先写环后计分母、读点先读分母后读环，
//   Acquire/Release 配对；2026-12-06，笔记〔遥测环分子先行——任务切换计数后于环写〕）。

/// per-CPU 槽数（Wave 2BF 起升 16——现役双核硬件 0/1 直索引不变，域外
/// 核号防御性折到 0..=15；调度侧全部 per-CPU 定长数组/循环节点已随
/// `PERCPU_SLOTS` 泛化，为 4/6/8/16/32 核拓扑铺路）。
pub const PERCPU_SLOTS: usize = 32;

/// 槽路由：核号 → 本核槽下标。K=16 下 `cpu & 15`（防御域外核号——
/// 硬件口径下 cpu_id 只产 0/1，`& 15` 与直索引逐位一致；域外值（如
/// 测试注灾 17）钉到低位槽而非 panic——IRQ 上下文不 panic 纪律）。
#[inline]
pub fn slot_of(cpu: usize) -> usize {
    cpu & (PERCPU_SLOTS - 1)
}

/// 读侧求和：per-CPU 槽快照求和（读者面 = watchdog/G1.5/soakmon/fa，
/// 全为增长型/下界断言——快照语义，全域槽非原子窗安全）。
/// `add` 注入读函数（物理臂留 sched：`|s| s.load(Relaxed)`）。
#[inline]
pub fn slots_sum<F: Fn(usize) -> u64>(read: F) -> u64 {
    let mut sum: u64 = 0;
    for i in 0..PERCPU_SLOTS {
        sum = sum.wrapping_add(read(i));
    }
    sum
}

// ---- 金丝雀打印时间节流判定律（金丝雀时间节流刀，2026-11-19）----
//
// `switches=` 行是宿主三件（smoke-smp canary_check 硬门、smoke-image
// 阶段 4/6 硬门、bcts-parkprobe churn 判据）唯一可 grep 的活性载体——
// 宿主读不到内核内存，打印节律即门的死活。旧判定 soak_crossed（计数
// % SOAK_PRINT_EVERY 恰跨点，sched 侧实喂本核槽值）把行频钉在切换率上：
// TCG 相窗双核各 ~500 切换永不满 10000 跨点 ⇒ 结构性零行、门必红
// （0ea3d11ad 既账）——被测对象越慢（最需要活性证据时）行越少，按
// 事件数定节奏是自拆台。
//
// 定案论据——活性证据与切换率解耦：判定改 CNTVCT 差值 ≥ 周期的时间
// 节流，快机更稀（≤1 行/15s，保 0ea3d11ad 降频收益且改善）、慢机必在
// （400s 金丝雀窗内快慢机型都稳定出 ≥3 行）；打印值仍为锁内全域槽和
// 快照——打印者自身增量必含于其和读，结构性严格递增（顺带消灭旧
// 取模形态相邻行可逐位相等的理论红面）。宿主三件零改动自动复活。
//
// 退役史：soak_crossed/SOAK_PRINT_EVERY（W3-Q96 事件计数跨点判定）随
// 本刀退役；心跳/卡扫折叠门族随探针族退役刀（2026-11-19）同线退役。
// 物理臂留 sched `bump_switches`：全局单 CANARY_LAST static（vct 快照）
// + CNTVCT 直读 + CAS 取档防双打（输者跳过打印，计数照记）——本面只
// 钉「周期怎么判」的数定律。

/// 金丝雀时间节流周期（vct 域）：15 秒 × 62.5MHz（QEMU virt 实测
/// CNTFRQ——timer.rs「不硬编码」口径的运行值）= 9.375e8 周期。存 vct
/// 不存秒：`canary_due` 两参签名无 freq 位，调用侧（切换热路径）传
/// CNTVCT 直读值零折算零除法——与旧 stuck 族「秒常量+freq 参数注入
/// 折算」先例的分流由签名形定谳。起步值待 TCG 实跑定标（行体积过大/
/// 过小改此一处，常量单源）；异频机型墙钟周期随频线性缩放（半率
/// 31.25MHz → 30s 墙钟，smoke-image 120s 帽 1.3× 裕量在案）。
pub const CANARY_PERIOD: u64 = 15 * 62_500_000;

/// 金丝雀时间节流门：距上次打行是否已满一个周期（`now`/`last` 均为
/// CNTVCT 直读值——sched 侧 last 为全局单 CANARY_LAST static 的快照，
/// 初值 0 ⇒ 首行落在计数原点起满一周期时（QEMU 复位起 ~15s），无
/// last==0 哨兵特例——纯函数形定谳）。饱和减防回绕/回退窗（now < last
/// 恒 false 不 panic——IRQ 上下文不 panic 纪律）；恰满一周期 = due
/// （≥ 含恰值）。
#[inline]
pub fn canary_due(now: u64, last: u64) -> bool {
    now.saturating_sub(last) >= CANARY_PERIOD
}

// ---- 卡住看得见（stuck 面）判定律 ----
//
// 现象：生产形启动偶尔停在 svcmgr 启动链两枚标记之间（`EXIT ok` 之后
// `U1 ok` 不出，等三分钟不动），串口只剩调度统计行在爬——「谁在等谁」
// 从外面看不见。
// 本面把两类「卡住」判成可点的名：
// - **高龄等待者**：睡在某个对象上的任务（`wait_obj != 0`）连续入睡满
//   [`STUCK_AGE_SECS`] 秒还没被唤醒——截止已过仍睡着的按「任务 + 本段入睡
//   时刻」每段只点一次名（每段过期未醒都是新异常）；截止未到或无截止的按
//   「任务 + 等待对象」每靴只点一次名（常驻服务在同一对象上醒来再睡是常态
//   空闲，不因再睡把报告帽耗尽；[`stuck_dedup_key`]）。
// - **全系统静默**：任务↔任务切换数连续 [`STUCK_QUIET_SECS`] 秒不变，而
//   本核环上仍有就绪任务（有人该跑却没人被换上来）。
// 判定律全部按值域抽成纯函数（HAL 度以参数注入——vct 与 freq 分开传，
// freq 为 0 时一律不判，与 boot 早期 timer 未起的窗兼容）；物理臂留
// `sched/src/stuck.rs`（SLEEPQ 走查、环就绪计数、打印）。前例 = 探针族
// 退役刀（2026-11-19）前的 stuck 扫描段（同 crate 的 `stuck_aged` 族）——
// 本面是它的常驻化：有帽、可关、不刷屏。

/// 轮询周期（秒）。与 SCHED 行同量级：十秒一探，点名的最坏延迟 =
/// 高龄门 + 一个周期。
pub const STUCK_POLL_SECS: u64 = 10;

/// 高龄门（秒）：对象等待者入睡满此秒数即点名。取 30：健康靴里启动链
/// 每一步都在亚秒级（U1 的 EOF 帽 60 秒是失败路径，正常靴碰不到），而
/// 常驻服务收到消息即醒再睡，一段等待通常活不到 30 秒。
pub const STUCK_AGE_SECS: u64 = 30;

/// 全系统静默门（秒）：任务↔任务切换数连续此秒数不变且有就绪任务。
pub const STUCK_QUIET_SECS: u64 = 30;

/// 单次报告点名帽（超过的任务本轮不点，报文头带总数）。
pub const STUCK_MAX: usize = 12;

/// 去重环容量：同时跟踪的「任务 + 入睡时刻」段数（环满后最旧的被挤掉
/// ——被挤掉的段若仍在睡会在下一轮再被点一次名，可接受）。
pub const STUCK_SEEN: usize = 32;

/// 每靴报告帽：打满后只再打一行 `STUCK muted` 即永久静默（防刷屏的硬底）。截止未到的等待按「任务 + 等待对象」每靴只点一次名（[`stuck_dedup_key`]），常驻空闲服务耗不到这个帽；只有逐段过期的异常等待与全系统静默会一份份用掉它。
pub const STUCK_REPORT_CAP: u32 = 32;

/// 每次轮询最多写的串口行数（含头行）。一份十二行的报告分三拍打完，余下
/// 的留到下一拍续——打印窗开在 IRQ 屏蔽的 tick 里、经 `uart_putc` 逐字节
/// 查 TXFF 自旋，真机 115200 波特下一行约百字节即约十毫秒关中断窗，先例
/// `sched_line_poll` 每拍一行；四行把窗钉在四十毫秒内。
pub const STUCK_LINES_PER_POLL: usize = 4;

/// 轮询门：距上次轮询是否已满一个周期（`now`/`last` 为 CNTVCT 直读值，
/// `freq` 为 CNTFRQ）。`freq == 0` 恒 false（timer 未起不探）；饱和减防
/// 回退窗；恰满一周期即 due。
#[inline]
pub fn stuck_poll_due(now: u64, last: u64, freq: u64) -> bool {
    freq != 0 && now.saturating_sub(last) >= STUCK_POLL_SECS.saturating_mul(freq)
}

/// 高龄门：一段等待的年龄（vct 周期数）是否已满 [`STUCK_AGE_SECS`] 秒。
/// `freq == 0` 恒 false。
#[inline]
pub fn stuck_aged(age_vct: u64, freq: u64) -> bool {
    freq != 0 && age_vct >= STUCK_AGE_SECS.saturating_mul(freq)
}

/// 全系统静默门。`tt_now`/`tt_last` = 任务↔任务切换数的本拍与上拍读数，
/// `since` = 切换数上次变化时的 vct，`ready` = 本核环上就绪（非运行）任务
/// 数，`freq` = CNTFRQ。切换数变了（`tt_now != tt_last`）即不静默；没变、
/// 且自上次变化起已满 [`STUCK_QUIET_SECS`] 秒、且有人就绪 → 静默。
/// `freq == 0` 或 `ready == 0` 恒 false。
#[inline]
pub fn stuck_quiet(tt_now: u64, tt_last: u64, since: u64, now: u64, ready: usize, freq: u64) -> bool {
    tt_now == tt_last
        && ready != 0
        && freq != 0
        && now.saturating_sub(since) >= STUCK_QUIET_SECS.saturating_mul(freq)
}

/// 高龄等待者去重环：记「任务地址 + 本段入睡时刻」（同一任务醒来再睡时
/// 入睡时刻必变，天然区分段）。纯数据结构，无 HAL 依赖。
pub struct StuckSeen {
    ring: [(usize, u64); STUCK_SEEN],
    next: usize,
}

impl StuckSeen {
    pub const fn new() -> Self {
        Self { ring: [(0, 0); STUCK_SEEN], next: 0 }
    }

    /// 本段是否从未点过名；未点过则记入并返 true，点过返 false。
    pub fn fresh(&mut self, key: (usize, u64)) -> bool {
        if self.contains(key) {
            return false;
        }
        self.ring[self.next] = key;
        self.next = (self.next + 1) % STUCK_SEEN;
        true
    }

    /// 环里是否已有该段（只读查询，不记）。
    pub fn contains(&self, key: (usize, u64)) -> bool {
        self.ring.iter().any(|k| *k == key)
    }

    /// 环里已记的段数（ktest 读面；空槽 `(0, 0)` 不算——任务地址 0 不是任务）。
    pub fn count(&self) -> usize {
        self.ring.iter().filter(|k| **k != (0, 0)).count()
    }
}

/// 报告帽：已打 [`STUCK_REPORT_CAP`] 份后不再打。
#[inline]
pub fn stuck_report_allowed(reports: u32) -> bool {
    reports < STUCK_REPORT_CAP
}

/// 高龄等待者的去重键。截止已过仍睡着的段按「任务 + 本段入睡时刻」逐段记——每一段过期未醒都是一次新的异常，每段都要点名；截止未到或无截止的等待按「任务 + 等待对象」记——常驻服务在同一个对象（或纯睡）上醒来再睡是常态空闲，每靴只点一次名，不因一遍遍再睡把每靴的报告帽耗尽后永久静默。
#[inline]
pub const fn stuck_dedup_key(task: usize, wait_obj: usize, wait_since: u64, expired: bool) -> (usize, u64) {
    if expired {
        (task, wait_since)
    } else {
        (task, wait_obj as u64)
    }
}

/// 等待键的命名前置门：`Task.wait_obj` 可不可以当内核对象地址解引用。
/// 条件：非 0（纯睡）、非 `wait_any` 哨兵、8 对齐（ObjRef 装箱地址必对齐），
/// 且 `signals` 含 `derived_mask` 的某一位（READABLE/WRITABLE 两个 channel
/// 派生位——位值由调用方注入，本 crate 不依赖 evface）。只等内核私有位的
/// 睡眠者（分页供给键、缺页键、done 键、只等用户位的事件等待）的键可以是
/// 任意 `u8` 静态地址，不是 ObjRef——带地址空间的任务同样会睡在这种裸键上
/// （dpg_flt、EL0 分页线程），所以「有无地址空间」不能当门。前例 =
/// `kernel/src/pi.rs` 派生位门（QEMU smoke RX 相 misaligned panic 判例）。
#[inline]
pub const fn stuck_key_is_obj(wait_obj: usize, wait_any: usize, signals: u64, derived_mask: u64) -> bool {
    wait_obj != 0 && wait_obj != wait_any && wait_obj & 0x7 == 0 && signals & derived_mask != 0
}

/// 本拍行数预算：待打行数为 0 即 0，否则至多 [`STUCK_LINES_PER_POLL`]。
#[inline]
pub const fn stuck_lines_this_poll(pending: usize) -> usize {
    if pending == 0 {
        0
    } else if pending > STUCK_LINES_PER_POLL {
        STUCK_LINES_PER_POLL
    } else {
        pending
    }
}

// ---- 回收让点门（回收排水刀先行形，2026-11-24）----
//
// 退出回收的推进点原来只有 CPU0 的 idle 环顶与 yield 尾——常驻忙任务下两处
// 都到不了，已退任务的盒与内核栈在 REAPQ 里滞留，已退进程的运行钉住引用
// 在 HT_DRAINQ 里滞留（EFI 镜像靴实测撞 64 的进程帽，spawn 拿 -12）。先行
// 形给 `on_irq_tick` 片燃尽支的强制让点判据加一项「本核回收待办」：命中就
// 走现成的 F5 强制让点舞，把本核逼去 idle 或 park 转一圈——排水仍在任务
// 语境做，中断语境不取锁、不碰分配器。
//
// 域界（物理臂留 sched）：本核 REAPQ 长度（原子读）、句柄排水队列是否待
// 办（经钩子问内核）、`cur` 是否 idle 任务（与 `IDLE_TASK` 的地址比较）三
// 件以值注入；本面只钉「三值怎么合取」的数定律。

/// 回收让点门：本核有回收待办（`reapq_len != 0` 或 `ht_pending`）且当前
/// 不是 idle 任务才让点。`cur_is_idle` 恒压过待办——idle 上再让点就是
/// idle 切 idle，坏切换原语的「prev/next 不别名」合同；idle 环顶自己排
/// 水，不需要 tick 催。无待办恒 false（忙任务照跑，行为零漂移面）。
#[inline]
pub fn reap_yield_due(reapq_len: usize, ht_pending: bool, cur_is_idle: bool) -> bool {
    !cur_is_idle && (reapq_len != 0 || ht_pending)
}

// ---- REAPQ 每槽计数字的位域（回收排水刀第二轮评审清偿；第三轮评审 T-4 起单源
// 在这里）----
//
// `REAPQ_LEN` 每核一个原子字，两段：低 REAPQ_LEN_BITS 位是占用数（帽 256，不向
// 高位进位），其余位是累计排水数。排水的增量与读口的解码都在这里，sched 侧只做
// 原子读改写——算术此前内联在 sched.rs、零宿主机测试，「左移位数写错、只错高
// 位段」的变异在入库面上不红。

/// 占用数那一段的位宽。
pub const REAPQ_LEN_BITS: u32 = 16;

/// 取一个读数里的占用数。
#[inline]
pub fn reapq_len_of(word: u64) -> usize {
    (word & ((1u64 << REAPQ_LEN_BITS) - 1)) as usize
}

/// 取一个读数里的累计排水数。
#[inline]
pub fn reapq_reaped_of(word: u64) -> usize {
    (word >> REAPQ_LEN_BITS) as usize
}

/// 排水 `n` 枚（`1 <= n <= 256`）给计数字加的数：占用数那一段从 `n` 加到
/// `1 << REAPQ_LEN_BITS` 即归零并进位，进位连同 `n - 1` 落在累计排水那一段
/// 上恰是加 `n`。`n = 0` 进不了排水的锁窗（sched 侧按非零门进），不在此域内。
#[inline]
pub const fn reapq_drain_bump(n: u64) -> u64 {
    (n << REAPQ_LEN_BITS).wrapping_sub(n)
}

// ---- CPU 生命周期代际 token 的统一律（纯函数单源，host 钉板）——迁核在途
// （STEAL_TRANSIT_EPOCH）、REAPQ 槽（REAPQ_EPOCH）、owner ACK 的 transit 门
// 三处同引，杜绝各处手写 `+1` 漂移。----

/// 期望 token = 写入时目标 phase epoch + 1。u64::MAX 的 +1 取哨兵 u64::MAX
/// 「永禁」而非回绕 0——epoch 每次生命周期转换 +1，该角结构上不可达，钉死
/// 只为 push / drain / kick / ACK 四处对 token 的解释在任何取值下恒一致。
#[inline]
pub const fn cpu_epoch_token_expected(phase_epoch: u64) -> u64 {
    if phase_epoch == u64::MAX { u64::MAX } else { phase_epoch + 1 }
}

/// token 与目标当前代际是否兼容：0 = 无 reservation（空槽 / 初始槽）恒兼容；
/// 非 0 须恰等于 [`cpu_epoch_token_expected`]——否则来自旧生命周期，须拒绝
///（排水 / 踢核 / ACK 一律不放行）。
#[inline]
pub const fn cpu_epoch_token_compatible(token: u64, phase_epoch: u64) -> bool {
    token == 0 || token == cpu_epoch_token_expected(phase_epoch)
}

/// 有效算力（HAL `cpu_effective_capacity` 的算式单源，host 钉板）：
/// `cap_orig == 0` → 0（未上线/越界核的哨兵，不参与放置比较）；否则
/// `max(cap_orig − pressure, floor)`，`floor = min(cap_orig, 64)`——保底 64
/// 防热压把核完全饿死，而 `cap_orig < 64` 的小核保底取自身（floor 不得
/// 抬过原始算力）。压力饱和减（pressure > cap_orig 不下穿）。
#[inline]
pub const fn effective_capacity(cap_orig: u32, pressure: u32) -> u32 {
    if cap_orig == 0 {
        return 0;
    }
    let floor = if cap_orig < 64 { cap_orig } else { 64 };
    let reduced = cap_orig.saturating_sub(pressure);
    // `Ord::max` 在 const fn 未稳定（none 目标工具链拒）——手写同义分支。
    if reduced > floor { reduced } else { floor }
}

#[cfg(test)]
mod tests {

    #[test]
    fn normalize_home_cpu_handles_hotplug_and_empty_masks() {
        use super::normalize_home_cpu;
        assert_eq!(normalize_home_cpu(3, 0b1011), Some(3));
        assert_eq!(normalize_home_cpu(1, 0b1001), Some(0), "offline home falls to lowest online");
        assert_eq!(normalize_home_cpu(40, 0b1001), Some(0), "out-of-range home is defensive");
        assert_eq!(normalize_home_cpu(2, 0), None);
    }

    // ── K4 刀 3c：offload_decision 五律 ──────────────────────────────────────────
    #[test]
    fn offload_decision_five_rules() {
        use super::{offload_decision, Offload, CPU_RELAXED_Q12, ACCEL_RELAXED_Q12, ACCEL_BUSY_Q12};
        // 无加速器 → Local（不管 util）
        assert_eq!(offload_decision(4096, 0, false), Offload::Local);
        // CPU 不忙 → Local（加速器再松也不卸——省提交开销）
        assert_eq!(offload_decision(CPU_RELAXED_Q12, 0, true), Offload::Local, "CPU 50% 边界算不忙");
        assert_eq!(offload_decision(0, 0, true), Offload::Local);
        // CPU 忙 + 加速器松 → Offload
        assert_eq!(offload_decision(CPU_RELAXED_Q12 + 1, ACCEL_RELAXED_Q12, true), Offload::Offload, "CPU 50%+1 算忙、加速器 25% 算松");
        assert_eq!(offload_decision(4096, 0, true), Offload::Offload);
        // CPU 忙 + 加速器中载 → Contended
        assert_eq!(offload_decision(4096, ACCEL_RELAXED_Q12 + 1, true), Offload::Contended, "25%+1 进中载");
        assert_eq!(offload_decision(4096, ACCEL_BUSY_Q12, true), Offload::Contended, "75% 边界仍中载");
        // CPU 忙 + 加速器忙 → Local（排队的加速器比忙 CPU 更慢）
        assert_eq!(offload_decision(4096, ACCEL_BUSY_Q12 + 1, true), Offload::Local, "75%+1 算忙");
        assert_eq!(offload_decision(4096, 4096, true), Offload::Local);
    }


    // ── K4 刀 3：AccelTable ──────────────────────────────────────────────────────
    #[test]
    fn accel_table_upsert_read_aggregate() {
        let mut t = AccelTable::EMPTY;
        assert_eq!(t.n, 0);
        assert_eq!(t.max_util(), 0, "空表 max=0");
        assert_eq!(t.sum_util(), 0);
        assert!(t.upsert(ACCEL_KIND_GPU, 2048), "GPU 登记 50%");
        assert!(t.upsert(ACCEL_KIND_NPU, 4096), "NPU 登记 100%");
        assert_eq!(t.n, 2);
        assert_eq!(t.util_of(ACCEL_KIND_GPU), 2048);
        assert_eq!(t.util_of(ACCEL_KIND_NPU), 4096);
        assert_eq!(t.util_of(ACCEL_KIND_DSP), 0, "不存在 → 0");
        // 同 kind 更新不增槽
        assert!(t.upsert(ACCEL_KIND_GPU, 1024), "GPU 更新 25%");
        assert_eq!(t.n, 2, "同 kind 更新不增槽");
        assert_eq!(t.util_of(ACCEL_KIND_GPU), 1024);
        // 聚合：max = 4096（NPU 满），sum = 5120
        assert_eq!(t.max_util(), 4096, "max 取最忙的——不被空闲稀释");
        assert_eq!(t.sum_util(), 5120);
        // 非法：kind NONE / util 超 4096
        assert!(!t.upsert(ACCEL_KIND_NONE, 100), "NONE 不可登记");
        assert!(!t.upsert(ACCEL_KIND_DSP, 4097), "util 超 q12 拒");
        assert_eq!(t.n, 2, "非法不改表");
        // 满表
        let mut full = AccelTable::EMPTY;
        for k in 1..=8u8 {
            assert!(full.upsert(k, 1), "填到 8 槽：k={k}");
        }
        assert!(!full.upsert(9, 1), "第 9 槽拒");
        assert_eq!(full.n, ACCEL_SLOTS);
    }


    // ── K4 刀 2：bandwidth_pick 四律 ────────────────────────────────────────────
    #[test]
    fn bandwidth_pick_four_rules() {
        // 按值捕获定长数组——避免闭包借用生命周期
        let mk = |st: [u32; 8], ln: [usize; 8]| move |c: usize| (st[c], ln[c]);
        let run = |routed: usize, in_llc: u32, relaxed: u32, st: [u32; 8], ln: [usize; 8]| {
            let f = mk(st, ln);
            bandwidth_pick(routed, in_llc, relaxed, |c| f(c).0, |c| f(c).1)
        };
        // 律 1：in_llc 空 → routed
        assert_eq!(run(0, 0, 384, [900, 0, 0, 0, 0, 0, 0, 0], [5, 1, 0, 0, 0, 0, 0, 0]), 0);
        // 律 2：routed 在 LLC 内且松 → routed
        assert_eq!(run(1, 0b11, 384, [900, 100, 0, 0, 0, 0, 0, 0], [1, 5, 0, 0, 0, 0, 0, 0]), 1);
        // 律 3a：routed 紧、LLC 内有松核 → 选松核
        assert_eq!(run(0, 0b11, 384, [900, 100, 0, 0, 0, 0, 0, 0], [1, 5, 0, 0, 0, 0, 0, 0]), 1);
        // 律 3b：多核同松 → lens 最小（cpu1 lens=5, cpu2 lens=2 → 选 2）
        assert_eq!(run(0, 0b111, 384, [900, 100, 200, 0, 0, 0, 0, 0], [1, 5, 2, 0, 0, 0, 0, 0]), 2);
        // 律 3c：lens 相同 → trailing_zeros 先到（低号）——确定性
        assert_eq!(run(0, 0b111, 384, [900, 100, 200, 0, 0, 0, 0, 0], [1, 3, 3, 0, 0, 0, 0, 0]), 1);
        // 律 4：LLC 内全紧 → routed 兜底
        assert_eq!(run(0, 0b11, 384, [900, 800, 0, 0, 0, 0, 0, 0], [1, 1, 0, 0, 0, 0, 0, 0]), 0);
        // 律 5（不尊重 LLC 外）：routed=5 在 in_llc=0b11 外、LLC 内有松核 → 选 LLC 内
        assert_eq!(run(5, 0b11, 384, [900, 100, 0, 0, 0, 0, 0, 0], [1, 5, 0, 0, 0, 0, 0, 0]), 1);
        // 律 5'：routed 在 LLC 外且 LLC 内全紧 → 仍返 routed（不乱选）
        assert_eq!(run(5, 0b11, 384, [900, 800, 0, 0, 0, 0, 0, 0], [1, 1, 0, 0, 0, 0, 0, 0]), 5);
        // 边界：relaxed=0 时 stall 0 算松（≤）
        assert_eq!(run(0, 0b11, 0, [1, 0, 0, 0, 0, 0, 0, 0], [1, 1, 0, 0, 0, 0, 0, 0]), 1);
    }

    use super::*;

    /// 有效算力算式钉板：0 哨兵、保底 64、小核保底取自身、饱和减、恰好边界。
    #[test]
    fn drain_prefers_right_sized_core_and_tracks_pressure() {
        let mut caps = [0; 32];
        let mut lens = [0; 32];
        caps[0] = 1024;
        caps[6] = 384;
        caps[21] = 704;
        caps[31] = 1024;
        let online = (1 << 31) | (1 << 21) | (1 << 6) | 1;
        let llc = 1 << 31;
        assert_eq!(drain_target_cpu(online, &lens, &caps, 128, false, llc), Some(6));
        assert_eq!(drain_target_cpu(online, &lens, &caps, 512, false, llc), Some(21));
        assert_eq!(drain_target_cpu(online, &lens, &caps, 128, true, llc), Some(31));
        assert_eq!(drain_target_cpu(online & !llc, &lens, &caps, 1200, true, llc), Some(0));
        caps[31] = effective_capacity(caps[31], 800);
        assert_eq!(drain_target_cpu(online, &lens, &caps, 800, true, llc), Some(0));
        lens[6] = 1;
        assert_eq!(drain_target_cpu(online, &lens, &caps, 320, false, llc), Some(21));
        lens[21] = 1;
        assert_eq!(drain_target_cpu(online, &lens, &caps, 320, false, llc), Some(0));
    }

    #[test]
    fn drain_never_populates_missing_or_zero_capacity_cpus() {
        assert_eq!(drain_target_cpu(0, &[0], &[512], 1, false, 0), None);
        assert_eq!(drain_target_cpu(1, &[0], &[512], 700, false, 0), Some(0));
        assert_eq!(drain_target_cpu(3, &[0], &[0, 1024], 0, true, 0), None);
        assert_eq!(drain_target_cpu(3, &[0, 0], &[0], 0, false, 0), None);
        for cpu in 0..32 {
            let bit = 1u32 << cpu;
            assert_eq!(drain_target_cpu(bit, &[usize::MAX; 32], &[1024; 32], 0, false, 0), Some(cpu));
        }
    }

    #[test]
    fn effective_capacity_law_pinned() {
        assert_eq!(effective_capacity(0, 0), 0, "未上线/越界核哨兵恒 0");
        assert_eq!(effective_capacity(0, 1000), 0, "哨兵不被压力改写");
        assert_eq!(effective_capacity(1024, 0), 1024, "零压力恒原始算力");
        assert_eq!(effective_capacity(1024, 300), 724, "线性扣减");
        assert_eq!(effective_capacity(1024, 1024), 64, "压力恰等算力 → 保底 64");
        assert_eq!(effective_capacity(1024, u32::MAX), 64, "压力饱和不穿底");
        assert_eq!(effective_capacity(64, 0), 64);
        assert_eq!(effective_capacity(64, 1), 64, "cap==64 保底即自身");
        assert_eq!(effective_capacity(63, 1), 63, "小核保底取自身（floor 不抬过原始算力）");
        assert_eq!(effective_capacity(63, u32::MAX), 63);
        assert_eq!(effective_capacity(65, 1), 64, "cap=65 扣 1 恰落保底");
        assert_eq!(effective_capacity(65, 2), 64, "cap=65 扣 2 被保底托住");
        // 单调性：压力递增，有效算力单调不增且不低于 floor。
        let mut prev = u32::MAX;
        for p in [0u32, 1, 10, 64, 100, 500, 1024, 5000] {
            let e = effective_capacity(1024, p);
            assert!(e <= prev && e >= 64, "单调不增且不穿底（p={p} e={e}）");
            prev = e;
        }
    }

    /// 代际 token 律钉板：期望 = epoch+1；u64::MAX 取哨兵不回绕；0 恒兼容；
    /// 旧代际（差 1 / 差任意）与新代际（+1）的判定在全域取值上一致。
    #[test]
    fn cpu_epoch_token_law_pinned() {
        assert_eq!(cpu_epoch_token_expected(0), 1);
        assert_eq!(cpu_epoch_token_expected(7), 8);
        assert_eq!(cpu_epoch_token_expected(u64::MAX - 1), u64::MAX);
        assert_eq!(cpu_epoch_token_expected(u64::MAX), u64::MAX, "哨兵角不得回绕成 0");
        for e in [0u64, 1, 41, u64::MAX - 1, u64::MAX] {
            assert!(cpu_epoch_token_compatible(0, e), "无 reservation 恒兼容（epoch={e}）");
            let t = cpu_epoch_token_expected(e);
            assert_ne!(t, 0, "期望 token 永不为 0（0 留给无 reservation）（epoch={e}）");
            assert!(cpu_epoch_token_compatible(t, e), "本代际 token 须兼容（epoch={e}）");
            let next = t.wrapping_add(1);
            if next != 0 {
                assert!(!cpu_epoch_token_compatible(next, e), "下一代际 token 须拒（epoch={e}）");
            }
            // 旧代际：取 t-2 再置奇数位——保证非 0 且 ≠ t（偶 t 得 t-1，奇 t 得 t-2）。
            let old = t.wrapping_sub(2) | 1;
            assert_ne!(old, t, "旧代际构造须异于本代际（epoch={e}）");
            assert_ne!(old, 0, "旧代际构造须非 0（epoch={e}）");
            assert!(!cpu_epoch_token_compatible(old, e), "旧代际 token 须拒（epoch={e}）");
            if e < u64::MAX - 2 {
                assert!(!cpu_epoch_token_compatible(t + 2, e), "跨两代 token 须拒（epoch={e}）");
            }
        }
        // 哨兵角：u64::MAX 只与 epoch==u64::MAX 兼容，与其他任何 epoch 都不兼容。
        assert!(cpu_epoch_token_compatible(u64::MAX, u64::MAX));
        assert!(!cpu_epoch_token_compatible(u64::MAX, 5));
        // 回绕角对照：epoch=u64::MAX-1 的期望是 u64::MAX，与 0 不等——旧写法
        //（wrapping_add）在此处与 sentinel 写法分叉，钉死现值。
        assert_ne!(cpu_epoch_token_expected(u64::MAX - 1), 0);
    }

    #[test]
    fn place_route_other_table() {
        // 空环上的四连发：只有第三个改道对核（第 4 个时本核 2、对核 1）。
        assert!(!place_route_other(0, 0));
        assert!(!place_route_other(1, 0));
        assert!(place_route_other(2, 0));
        assert!(!place_route_other(2, 1));
        // 对核有一个时本核要到三个才改道。
        assert!(place_route_other(3, 1));
        assert!(!place_route_other(3, 2));
        assert!(!place_route_other(3, 3));
        // 两环倒挂时整批落本核——这就是舰队要钉目标核的原因。
        assert!(!place_route_other(3, 10));
        assert!(!place_route_other(5, 7));
        assert!(place_route_other(12, 2));
    }

    #[test]
    fn place_path_precedence_table() {
        // 舰队目标先于 EAS 与深度失衡：EAS 有意见、两环也该改道时仍落目标核。
        assert_eq!(place_path(Some(0), Some(1), 0, 9), PlacePath::Fleet(0));
        assert_eq!(place_path(Some(1), Some(0), 9, 0), PlacePath::Fleet(1));
        // EAS 先于深度失衡：有意见时落 EAS 选的核，不看两环。
        assert_eq!(place_path(None, Some(1), 0, 9), PlacePath::Eas(1));
        assert_eq!(place_path(None, Some(0), 9, 0), PlacePath::Eas(0));
        // 都不在席：深度失衡判据（K=2）。
        assert_eq!(place_path(None, None, 12, 2), PlacePath::RouteOther);
        assert_eq!(place_path(None, None, 3, 10), PlacePath::RouteHome);
        assert_eq!(place_path(None, None, 7, 6), PlacePath::RouteHome);
        assert_eq!(place_path(None, None, 8, 6), PlacePath::RouteOther);
    }

    #[test]
    fn place_route_multi_dual_core_equivalence() {
        // 双核全表对拍：`place_route_multi(me, &lens)` 对 me=0/1 均与
        // `place_route_other(mine, theirs)` 逐位等价。
        for me in 0usize..2 {
            for mine in 0usize..9 {
                for theirs in 0usize..9 {
                    let lens = if me == 0 { [mine, theirs] } else { [theirs, mine] };
                    let got = place_route_multi(me, &lens);
                    let want = if place_route_other(mine, theirs) {
                        Some(1 - me)
                    } else {
                        None
                    };
                    assert_eq!(got, want, "me={me} mine={mine} theirs={theirs}");
                }
            }
        }
        // 回归钉（Wave 2AW 原实现把 me 当环长，CPU0/CPU1 恒返 None）：
        assert_eq!(place_route_multi(0, &[5, 0]), Some(1));
        assert_eq!(place_route_multi(1, &[0, 5]), Some(0));
        // 溢出窗：mine=usize::MAX、对核 0 → 改道；两核同为 usize::MAX 或对核 usize::MAX → 本核。
        assert_eq!(place_route_multi(1, &[0, usize::MAX]), Some(0));
        assert_eq!(place_route_multi(0, &[usize::MAX, 0]), Some(1));
        assert_eq!(place_route_multi(0, &[usize::MAX, usize::MAX]), None);
        assert_eq!(place_route_multi(0, &[0, usize::MAX]), None);
    }

    #[test]
    fn place_route_multi_multi_core_table() {
        // 三核：本核 me=1 环长 5、其余 3/1 → 最小 1 且 5 ≥ 1+2 → 改道核 2。
        assert_eq!(place_route_multi(1, &[3, 5, 1]), Some(2));
        // 三核：本核 me=1 环长 2、其余 3/1 → 2 ≥ 1+2 不成立 → 本核优先。
        assert_eq!(place_route_multi(1, &[3, 2, 1]), None);
        // 四核同长 2、本核 me=1 环长 5 → 5 ≥ 2+2 成立；同长取最小核号（跳过本核 1）→ 核 0。
        assert_eq!(place_route_multi(1, &[2, 5, 2, 2]), Some(0));
        // 四核：本核 me=1 环长 5、其余 2/2/1 → 最小 1 → 核 3。
        assert_eq!(place_route_multi(1, &[2, 5, 2, 1]), Some(3));
        // 回归钉（Wave 2AW 原实现用核号当环长，高核号空环也会乱改道）：核 7 空环必不改道。
        assert_eq!(place_route_multi(7, &[0, 0, 0, 0, 0, 0, 0, 0]), None);
        assert_eq!(place_route_multi(7, &[1, 1, 1, 1, 1, 1, 1, 0]), None);
        // 单核（只有本核）与越界 me → None。
        assert_eq!(place_route_multi(0, &[5]), None);
        assert_eq!(place_route_multi(1, &[5]), None);
        assert_eq!(place_route_multi(0, &[]), None);
    }

    // ---- place_route_multi_llc：同 LLC 优先（Wave 2CU，CP-19 消费面·放置）----

    #[test]
    fn place_route_multi_llc_same_len_prefers_same_llc() {
        // mine=0（LLC 域 {0,1}）：1/2 同环长 2 → 同 LLC 的 1 胜。
        assert_eq!(place_route_multi_llc(0, &[5, 2, 2, 3], 0b0011, 0), Some(1));
        // mine=0（LLC 域 {0,2}）：1/2 同环长 2 → 同 LLC 的 2 胜。
        assert_eq!(place_route_multi_llc(0, &[5, 2, 2, 3], 0b0101, 0), Some(2));
        // mine=1（LLC 域 {1,3}）：0/2/3 同环长 2 → 同 LLC 的 3 胜。
        assert_eq!(place_route_multi_llc(1, &[2, 5, 2, 2], 0b1010, 0), Some(3));
    }

    #[test]
    fn place_route_multi_llc_shorter_len_beats_same_llc() {
        // mine=0（LLC 域 {0,1}）：同 LLC 1 环长 3，跨 LLC 2 环长 1
        // → 跨 LLC 严格更空者胜（locality 只做平局 tie-breaker）。
        assert_eq!(place_route_multi_llc(0, &[5, 3, 1, 2], 0b0011, 0), Some(2));
        // 深度失衡门仍然执法：本核 2、最小 1 → 2 ≥ 1+2 不成立 → 本核优先。
        assert_eq!(place_route_multi_llc(0, &[2, 3, 1, 2], 0b0011, 0), None);
    }

    #[test]
    fn place_route_multi_llc_zero_and_full_masks_match_legacy() {
        // llc_mask = 0（无拓扑数据）或全 1（单 LLC 域——QEMU 形）→ 平局
        // tie-breaker 不起作用 → 与 `place_route_multi` 逐位等价。
        //
        // 对拍基准是**修补后的** `place_route_multi`（首参 = 本核核号，#866）。
        // 来流原钉板按修补前的形参误用写 `place_route_multi(my_len, &lens)`
        // （拿环长当核号下标：`lens` 只有 3 枚时恒越界返 `None`），并入 #866
        // 后即红——文本无冲突的语义冲突，2026-12-10 并流改基准并升成全表。
        for me in 0usize..4 {
            for a in 0usize..5 {
                for b in 0usize..5 {
                    for c in 0usize..5 {
                        for d in 0usize..5 {
                            let lens = [a, b, c, d];
                            let want = place_route_multi(me, &lens);
                            for llc_mask in [0u32, 0xFFFF_FFFF] {
                                assert_eq!(
                                    place_route_multi_llc(me, &lens, llc_mask, 0),
                                    want,
                                    "me={me} lens={lens:?} llc_mask={llc_mask:#x}"
                                );
                            }
                        }
                    }
                }
            }
        }
        // 饱和边界：本核与最空对核同为 usize::MAX → 两边同判本核优先
        // （溢出护栏齐——原 saturating_add 形会误改道核 1）。
        let lens = [usize::MAX, usize::MAX, usize::MAX];
        assert_eq!(place_route_multi_llc(0, &lens, 0, 0), None);
        assert_eq!(place_route_multi_llc(0, &lens, 0, 0), place_route_multi(0, &lens));
        // 越界 me：两边同返 None。
        assert_eq!(place_route_multi_llc(4, &[3, 5, 1], 0, 0), None);
    }

    #[test]
    fn place_route_multi_llc_reserved_core_is_excluded() {
        // reserved_mask = {1}：1 号核即便最空也不进候选——改选次空的 2 号。
        assert_eq!(place_route_multi_llc(0, &[5, 1, 2, 3], 0b0011, 0b0010), Some(2));
        // reserved_mask = {2}：2 号核被排除，1/3 平局 → 同 LLC 的 1 胜。
        assert_eq!(place_route_multi_llc(0, &[5, 2, 1, 2], 0b0011, 0b0100), Some(1));
        // 全部候选皆保留 → 无处可放 → None。
        assert_eq!(place_route_multi_llc(0, &[5, 1, 2, 3], 0b0011, 0b1110), None);
    }

    // ---- place_route_multi_llc_cap：容量感知放置（Wave 2DD，CP-19 首刀）----

    #[test]
    fn place_route_multi_llc_cap_symmetric_matches_legacy() {
        // 对称拓扑（全核 cap=1024）下 load == len——asym true/false 两形
        // 都与旧 place_route_multi_llc 逐位等价（零漂移钉板）。
        let lens = [5usize, 2, 2, 3];
        let caps = [1024; 4];
        let want = place_route_multi_llc(0, &lens, 0b0011, 0);
        assert_eq!(place_route_multi_llc_cap(0, &lens, &caps, 0b0011, 0, false), want);
        assert_eq!(place_route_multi_llc_cap(0, &lens, &caps, 0b0011, 0, true), want);
        // 另一形：me=1、跨 LLC 更空。
        let lens = [2usize, 5, 1, 2];
        let want = place_route_multi_llc(1, &lens, 0b1010, 0);
        assert_eq!(place_route_multi_llc_cap(1, &lens, &caps, 0b1010, 0, true), want);
    }

    #[test]
    fn place_route_multi_llc_cap_asym_small_core_overloaded() {
        // me=0（big 1024，4 任务）→ load=4；peer=1（little 512，1 任务）
        // → load=2，4 ≥ 2+2 → 改道核 1（小核更空——容量归一化看见
        // 小核一任务已折算 2）。
        let lens = [4usize, 1];
        let caps = [1024, 512];
        assert_eq!(place_route_multi_llc_cap(0, &lens, &caps, 0b11, 0, true), Some(1));
        // 反向：me=1（little 512，1 任务）→ load=2；peer=0（big 1024，
        // 3 任务）→ load=3，2 < 3+2 → 本核优先（差一任务不算深度失衡）。
        let lens = [3usize, 1];
        assert_eq!(place_route_multi_llc_cap(1, &lens, &caps, 0b11, 0, true), None);
    }

    #[test]
    fn place_route_multi_llc_cap_asym_llc_tie_and_strictly_emptier() {
        // 同载平局（cpu1/cpu2 都 load=4）→ 同 LLC 的 1 胜。
        let lens = [8usize, 2, 2];
        let caps = [1024, 512, 512];
        assert_eq!(place_route_multi_llc_cap(0, &lens, &caps, 0b011, 0, true), Some(1));
        // 严格更空（cpu2 load=2 < cpu1 4）→ 跨 LLC 的 2 胜
        //（locality 只做平局 tie-breaker）。
        let lens = [8usize, 2, 1];
        assert_eq!(place_route_multi_llc_cap(0, &lens, &caps, 0b011, 0, true), Some(2));
    }

    #[test]
    fn pull_peer_multi_dual_core_equivalence() {
        // 双核全表对拍（纯负载臂，misfit 恒 false、cap 对称）：与
        // `pull_due(mine, theirs)` 逐位等价——Some(对核)/None。
        // lens 按“下标=核号”排：me=0 → [mine, theirs]；me=1 → [theirs, mine]。
        for me in 0usize..2 {
            for mine in 0usize..9 {
                for theirs in 0usize..9 {
                    let lens = if me == 0 { [mine, theirs] } else { [theirs, mine] };
                    let caps = [1024, 1024];
                    let misfits = [false, false];
                    let got = pull_peer_multi(me, &lens, &caps, &misfits, 0);
                    let want = if pull_due(mine, theirs) { Some(1 - me) } else { None };
                    assert_eq!(got, want, "me={me} mine={mine} theirs={theirs}");
                }
            }
        }
        // 双核 misfit 臂：本核算力高 + 对核有 misfit + tick 命中 → Some(0)。
        let lens = [3, 1];
        let caps = [512, 1024];
        let misfits = [true, false];
        assert_eq!(pull_peer_multi(1, &lens, &caps, &misfits, 0), Some(0));
        // tick 未命中（mod-8 限速）且本核非近空闲（mine=2）→ 两臂都不满足 → None。
        let lens = [3, 2];
        assert_eq!(pull_peer_multi(1, &lens, &caps, &misfits, 1), None);
        // 越界 me → None（即使对核很忙也不假冒 mine=0）。
        assert_eq!(pull_peer_multi(2, &[9, 9], &[1024, 1024], &[false, false], 0), None);
    }

    #[test]
    fn idle_steal_order_covers_frozen_local_and_multicore_fallback() {
        let mut out = [0usize; 8];
        // 双核回归①：本核有 1 枚冻结/限流任务（pick=None 但 len=1），对核有 2 枚任务——
        // pull_due(1, 2) 为假，但空闲核必须仍去偷对核。
        // reserved_mask 恒 0（缺省）：下列断言全是并流前的原值——零漂移钉板。
        let n = idle_steal_order(1, &[2, 1], &[1024, 1024], &[false, false], 0, &mut out);
        assert_eq!(&out[..n], &[0]);
        // 双核回归②：本核有 3 枚冻结/限流任务（len=3 > 1），对核有 10 枚任务——必须仍偷对核。
        let n = idle_steal_order(1, &[10, 3], &[1024, 1024], &[false, false], 0, &mut out);
        assert_eq!(&out[..n], &[0]);
        // 双核回归③：本核空，对核恰有 1 枚任务（pull_due(0, 1) 为假）——必须仍试偷。
        let n = idle_steal_order(1, &[1, 0], &[1024, 1024], &[false, false], 0, &mut out);
        assert_eq!(&out[..n], &[0]);
        // 对核全空 → 0 候选。
        let n = idle_steal_order(1, &[0, 2], &[1024, 1024], &[false, false], 0, &mut out);
        assert_eq!(n, 0);
        // 四核排序：核 1 空闲（大核 1024），核 0 环长 5 无 misfit，核 2 环长 2 有 misfit（小核 512），
        // 核 3 环长 4 有 misfit（小核 512）→ misfit 组按环长降序 [3, 2]，其后常规组 [0]；
        // 若核 3/2 环上全不可偷，调用方仍能落到核 0。
        let n = idle_steal_order(
            1,
            &[5, 0, 2, 4],
            &[1024, 1024, 512, 512],
            &[false, true, true, true],
            0,
            &mut out,
        );
        assert_eq!(&out[..n], &[3, 2, 0]);
        // 同组同长按核号升序；算力不高于对方不算 misfit 救援。
        let n = idle_steal_order(
            0,
            &[0, 3, 3, 0, 3],
            &[512, 512, 1024, 512, 512],
            &[false, true, true, true, false],
            0,
            &mut out,
        );
        assert_eq!(&out[..n], &[1, 2, 4]);
        // out 截断保 top-K（精确取最优前 2 项）与空 out 零 panic。
        let mut small = [0usize; 2];
        let n = idle_steal_order(
            1,
            &[5, 0, 2, 4],
            &[1024, 1024, 512, 512],
            &[false, false, true, true],
            0,
            &mut small,
        );
        assert_eq!(&small[..n], &[3, 2]);
        let mut empty = [];
        assert_eq!(idle_steal_order(1, &[5, 0], &[1024, 1024], &[false, false], 0, &mut empty), 0);
    }

    // ---- idle_steal_order × CP-19 reserved 位（2026-12-10 并流裁①）----

    #[test]
    fn reserved_bit_table() {
        // 缺省掩码无保留位；位 i 只对核 i 成立。
        assert!(!reserved_bit(0, 0) && !reserved_bit(0, 31));
        let m = 0b1010u32;
        assert!(!reserved_bit(m, 0) && reserved_bit(m, 1) && !reserved_bit(m, 2) && reserved_bit(m, 3));
        // 掩码容量的两端：bit 31 可保留；cpu 32 起恒 false（全 1 掩码也不假保留），
        // 核号野值不 panic（右移不左移）。
        assert!(reserved_bit(1 << 31, 31));
        assert!(!reserved_bit(u32::MAX, 32) && !reserved_bit(u32::MAX, 63));
        assert!(!reserved_bit(u32::MAX, 64) && !reserved_bit(u32::MAX, usize::MAX));
    }

    #[test]
    fn idle_steal_order_reserved_core_is_excluded() {
        let mut out = [0usize; 8];
        // 保留核 3 即便最重（环长 9）且有 misfit 也不进候选——救援组只剩核 2，
        // 其余候选的组序 / 同长核号升序不变。
        let n = idle_steal_order(
            1,
            &[5, 0, 2, 9],
            &[1024, 1024, 512, 512],
            &[false, true, true, true],
            0b1000,
            &mut out,
        );
        assert_eq!(&out[..n], &[2, 0]);
        // 常规组里的保留核同理：最重的核 0 被排除 → 只剩核 2。
        let n = idle_steal_order(
            1,
            &[5, 0, 2, 0],
            &[1024; 4],
            &[false; 4],
            0b0001,
            &mut out,
        );
        assert_eq!(&out[..n], &[2]);
        // 全部非本核候选皆保留 → 0 候选（调用侧零偷取探测）。
        let n = idle_steal_order(1, &[5, 0, 2, 9], &[1024; 4], &[false; 4], 0b1101, &mut out);
        assert_eq!(n, 0);
        // 截断面：保留核不占 out 的坑（top-2 仍是 [2, 0]，不是被挤掉的 [3, …]）。
        let mut small = [0usize; 2];
        let n = idle_steal_order(
            1,
            &[5, 0, 2, 9],
            &[1024, 1024, 512, 512],
            &[false, true, true, true],
            0b1000,
            &mut small,
        );
        assert_eq!(&small[..n], &[2, 0]);
    }

    #[test]
    fn idle_steal_order_reserved_outside_online_range_is_zero_drift() {
        // 派生等价（期望从掩码语义派生，不另钉常数）：保留位只看 `0..nr` 之内的核
        // ——掩码落在 nr 之外、或落在本核那一位，与 0 掩码逐位同序。
        for me in 0..4usize {
            for bits in 0..64u32 {
                let lens = [
                    ((bits >> 0) & 1) as usize * 5,
                    ((bits >> 1) & 1) as usize * 3,
                    ((bits >> 2) & 1) as usize * 4,
                    ((bits >> 3) & 1) as usize * 3,
                ];
                let caps = [1024u32, 1024, 512, 512];
                let misfits = [false, (bits & 1) != 0, true, (bits & 2) != 0];
                let (mut a, mut b) = ([0usize; 4], [0usize; 4]);
                let n0 = idle_steal_order(me, &lens, &caps, &misfits, 0, &mut a);
                let outside = !0u32 ^ ((1u32 << 4) - 1) | (1u32 << me);
                let n1 = idle_steal_order(me, &lens, &caps, &misfits, outside, &mut b);
                assert_eq!(n0, n1, "me={me} bits={bits}");
                assert_eq!(a[..n0], b[..n1], "me={me} bits={bits}");
            }
        }
    }

    #[test]
    fn pull_peer_multi_multi_core_table() {
        // 四核负载臂：本核 1、其余 0/4/2 → 取最大环长核 1。
        let lens = [0, 4, 2, 1];
        let caps = [1024; 4];
        let misfits = [false; 4];
        assert_eq!(pull_peer_multi(3, &lens, &caps, &misfits, 7), Some(1));
        // 同长 3/3（核 0 与 2）→ 取最小核号 0（本核 1 跳过）。
        let lens = [3, 1, 3, 1];
        assert_eq!(pull_peer_multi(1, &lens, &caps, &misfits, 7), Some(0));
        // misfit 优先于负载：核 2 有 misfit（本核算力更高、tick 命中），
        // 即使核 0 环更长也取核 2。
        let lens = [9, 1, 3, 1];
        let caps = [1024, 1024, 512, 1024];
        let misfits = [false, false, true, false];
        assert_eq!(pull_peer_multi(1, &lens, &caps, &misfits, 8), Some(2));
        // 多个 misfit 核（0 与 2，两核算力都低于本核）→ 取最小核号 0。
        let caps = [512, 1024, 512, 1024];
        let misfits = [true, false, true, false];
        assert_eq!(pull_peer_multi(1, &lens, &caps, &misfits, 8), Some(0));
        // 本核 misfit 不参与（跳过本核）。
        let misfits = [false, true, false, false];
        assert_eq!(pull_peer_multi(1, &lens, &caps, &misfits, 8), Some(0));
        // 全空（只有本核）→ None。
        assert_eq!(pull_peer_multi(1, &[1], &[1024], &[false], 0), None);
        assert_eq!(pull_peer_multi(1, &[], &[], &[], 0), None);
    }

    // ---- pull_peer_multi_llc：同 LLC 优先（Wave 2CV，CP-19 消费面·LB/偷取）----

    #[test]
    fn pull_peer_multi_llc_same_len_prefers_same_llc() {
        // me=0（LLC 域 {0,1}）：1/2 同环长 3 → 同 LLC 的 1 胜。
        let lens = [0usize, 3, 3, 1];
        let caps = [1024; 4];
        let misfits = [false; 4];
        assert_eq!(pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0b0011, 0), Some(1));
        // me=0（LLC 域 {0,2}）：1/2 同环长 3 → 同 LLC 的 2 胜。
        assert_eq!(pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0b0101, 0), Some(2));
        // me=1（LLC 域 {1,3}）：0/2/3 同环长 3 → 同 LLC 的 3 胜。
        let lens = [3usize, 1, 3, 3];
        assert_eq!(pull_peer_multi_llc(1, &lens, &caps, &misfits, 7, 0b1010, 0), Some(3));
    }

    #[test]
    fn pull_peer_multi_llc_longer_len_beats_same_llc() {
        // me=0（LLC 域 {0,1}）：同 LLC 1 环长 3，跨 LLC 2 环长 4
        // → 跨 LLC 严格更重者胜（locality 只做平局 tie-breaker）。
        let lens = [0usize, 3, 4, 1];
        let caps = [1024; 4];
        let misfits = [false; 4];
        assert_eq!(pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0b0011, 0), Some(2));
        // misfit 救援臂不受 llc_mask 影响：核 2 有 misfit（本核算力更高、
        // tick 命中）→ 恒取核 2，即使同 LLC 1 也更重。
        let lens = [0usize, 4, 3, 1];
        let caps = [1024, 1024, 512, 1024];
        let misfits = [false, false, true, false];
        assert_eq!(pull_peer_multi_llc(0, &lens, &caps, &misfits, 8, 0b0011, 0), Some(2));
    }

    #[test]
    fn pull_peer_multi_llc_zero_and_full_masks_match_legacy() {
        // llc_mask = 0（无拓扑数据）→ 与旧 pull_peer_multi 逐位等价。
        let lens = [0usize, 3, 3, 1];
        let caps = [1024; 4];
        let misfits = [false; 4];
        assert_eq!(
            pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0, 0),
            pull_peer_multi(0, &lens, &caps, &misfits, 7)
        );
        // llc_mask = 全 1（单 LLC 域——QEMU 形）→ 与旧函数逐位等价。
        assert_eq!(
            pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0xFFFF_FFFF, 0),
            pull_peer_multi(0, &lens, &caps, &misfits, 7)
        );
    }

    #[test]
    fn pull_peer_multi_llc_reserved_core_is_excluded() {
        // reserved_mask = {1}：1 号核即便最重也不进候选——改选次重的 2 号。
        let lens = [0usize, 4, 3, 1];
        let caps = [1024; 4];
        let misfits = [false; 4];
        assert_eq!(pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0b0011, 0b0010), Some(2));
        // reserved_mask = {2}：2 号核被排除，1/3 平局 → 同 LLC 的 1 胜。
        let lens = [0usize, 3, 4, 3];
        assert_eq!(pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0b0011, 0b0100), Some(1));
        // 全部候选皆保留 → 无源核可拉 → None。
        let lens = [0usize, 4, 3, 1];
        assert_eq!(pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0b0011, 0b1110), None);
    }

    // ---- pull_peer_multi_llc_cap：容量感知 LB（Wave 2DD，CP-19 首刀）----

    #[test]
    fn pull_peer_multi_llc_cap_symmetric_matches_legacy() {
        // 对称拓扑（全核 cap=1024）下 load == len——asym true/false 两形
        // 都与旧 pull_peer_multi_llc 逐位等价（零漂移钉板）。
        let lens = [0usize, 3, 3, 1];
        let caps = [1024; 4];
        let misfits = [false; 4];
        let want = pull_peer_multi_llc(0, &lens, &caps, &misfits, 7, 0b0011, 0);
        assert_eq!(
            pull_peer_multi_llc_cap(0, &lens, &caps, &misfits, 7, 0b0011, 0, false),
            want
        );
        assert_eq!(
            pull_peer_multi_llc_cap(0, &lens, &caps, &misfits, 7, 0b0011, 0, true),
            want
        );
        // 另一形：me=1、跨 LLC 更重。
        let lens = [3usize, 1, 4, 1];
        let want = pull_peer_multi_llc(1, &lens, &caps, &misfits, 7, 0b1010, 0);
        assert_eq!(
            pull_peer_multi_llc_cap(1, &lens, &caps, &misfits, 7, 0b1010, 0, true),
            want
        );
    }

    #[test]
    fn pull_peer_multi_llc_cap_asym_small_core_overloaded() {
        // me=0（big 1024，1 任务）→ load=1；peer=1（little 512，3 任务）
        // → load=6 ≥ 1+2 → 拉取核 1（小核真过载）。
        let lens = [1usize, 3];
        let caps = [1024, 512];
        let misfits = [false, false];
        assert_eq!(pull_peer_multi_llc_cap(0, &lens, &caps, &misfits, 7, 0b11, 0, true), Some(1));
        // 反向：me=1（little 512，1 任务）→ load=2；peer=0（big 1024，
        // 3 任务）→ load=3 < 2+2 → 不拉（小核一任务已半载，容量归一化
        // 不把「计数相等」误判为均衡，也不把「差一任务」误判为显著失衡）。
        assert_eq!(pull_peer_multi_llc_cap(1, &lens, &caps, &misfits, 7, 0b11, 0, true), None);
    }

    #[test]
    fn pull_peer_multi_llc_cap_asym_near_idle_gate_unchanged() {
        // 近空闲判据仍是 mine<=1（环长，不是容量占用率）：
        // me=0 环长 3（非近空闲）→ 即便对核显著更重也不拉。
        let lens = [3usize, 8];
        let caps = [1024, 512];
        let misfits = [false, false];
        assert_eq!(pull_peer_multi_llc_cap(0, &lens, &caps, &misfits, 7, 0b11, 0, true), None);
        // me=0 环长 1（近空闲）→ 对核 5 任务（load=10 ≥ 1+2）→ 拉。
        let lens = [1usize, 5];
        assert_eq!(pull_peer_multi_llc_cap(0, &lens, &caps, &misfits, 7, 0b11, 0, true), Some(1));
    }

    #[test]
    fn pull_peer_multi_llc_cap_asym_llc_tie_and_strictly_heavier() {
        // 同载平局（cpu1/cpu2 都 load=4）→ 同 LLC 的 1 胜。
        let lens = [1usize, 2, 2];
        let caps = [1024, 512, 512];
        let misfits = [false; 3];
        assert_eq!(pull_peer_multi_llc_cap(0, &lens, &caps, &misfits, 7, 0b011, 0, true), Some(1));
        // 严格更重（cpu2 load=6 > cpu1 4）→ 跨 LLC 的 2 胜
        //（locality 只做平局 tie-breaker）。
        let lens = [1usize, 2, 3];
        assert_eq!(pull_peer_multi_llc_cap(0, &lens, &caps, &misfits, 7, 0b011, 0, true), Some(2));
    }

    #[test]
    fn pull_peer_multi_llc_cap_asym_misfit_arm_unchanged() {
        // misfit 救援臂不吃容量归一化 / LLC 偏好：核 2 有 misfit（本核算力
        // 更高、tick 命中）→ 恒取核 2，即使同 LLC 1 负载更重。
        let lens = [1usize, 4, 3];
        let caps = [1024, 512, 512];
        let misfits = [false, false, true];
        assert_eq!(pull_peer_multi_llc_cap(0, &lens, &caps, &misfits, 8, 0b011, 0, true), Some(2));
    }

    #[test]
    fn fleet_target_of_table() {
        assert_eq!(fleet_target_of(0), Some(0));
        assert_eq!(fleet_target_of(1), Some(1));
        assert_eq!(fleet_target_of(PERCPU_SLOTS), None);
        assert_eq!(fleet_target_of(1 << 40), None);
        assert_eq!(fleet_target_of(usize::MAX), None);
    }

    // ---- pull_due：近空闲补偿联合门 ----

    #[test]
    fn pull_gate_truth_table() {
        // mine<=1 ∧ theirs>=mine+2 全表（小域枚举钉板）。
        for mine in 0usize..4 {
            for theirs in 0usize..7 {
                let want = mine <= 1 && theirs >= mine + 2;
                assert_eq!(pull_due(mine, theirs), want, "mine={mine} theirs={theirs}");
            }
        }
        // 常量冻结锚：K=2（place() ⑤ 同 K；旧锚随 stuck 族冻结测退役，
        // 移此续锚——表内 want 字面 +2 与常量改值必联动红）。
        assert_eq!(PULL_K, 2);
    }

    #[test]
    fn pull_gate_monopolist_forms() {
        // 近空闲态（monopolist 独占）：mine=0/1 两形。
        assert!(pull_due(0, 2)); // 空环 + 对核 2
        assert!(pull_due(1, 3)); // monopolist + 对核 3
        assert!(!pull_due(1, 2)); // theirs 恰 mine+1 = 不显著
        assert!(!pull_due(0, 1));
        assert!(!pull_due(0, 0));
        // 两核各有可轮转负载（mine>=2）：恒 false（反复迁移防线）。
        assert!(!pull_due(2, 10));
        assert!(!pull_due(5, 100));
        assert!(!pull_due(usize::MAX, usize::MAX)); // 饱和窗
    }

    #[test]
    fn pull_gate_extreme_no_overflow() {
        // mine=1, theirs=u64::MAX：mine+2 不在表达式域溢出（u64 加法在
        // theirs 域饱和前先判 mine<=1——编译期常量折叠域，运行时无溢出）。
        assert!(pull_due(1, usize::MAX));
        assert!(pull_due(0, usize::MAX));
    }

    // ---- misfit_pull_due：忙态失配拉取门（Wave 2AE）----

    #[test]
    fn misfit_pull_gate_truth_table() {
        // 四值合取全表：peer_misfit ∧ my_cap>other_cap ∧ tick%8==0。
        for peer in [false, true] {
            for (my, other) in [(462u32, 1024u32), (1024, 462), (1024, 1024)] {
                for tick in [0u64, 1, 7, 8, 9, 15, 16] {
                    let want = peer && my > other && tick % MISFIT_PULL_EVERY == 0;
                    assert_eq!(
                        misfit_pull_due(peer, my, other, tick),
                        want,
                        "peer={peer} my={my} other={other} tick={tick}"
                    );
                }
            }
        }
        // 常量冻结锚：8 tick = 0.8s @10Hz。
        assert_eq!(MISFIT_PULL_EVERY, 8);
    }

    #[test]
    fn misfit_pull_gate_symmetric_zero_drift() {
        // 对称拓扑（容量相等）恒 false——QEMU 双核零漂移。
        for tick in 0..32u64 {
            assert!(!misfit_pull_due(true, 1024, 1024, tick));
        }
        // 对核无失配候选（peer_misfit=false）恒 false。
        for tick in 0..32u64 {
            assert!(!misfit_pull_due(false, 1024, 462, tick));
        }
    }

    // ---- steal_filter：victim 三值合取 ----

    /// 入环目标选择的亲和形：requested 在 mask 内直接采纳；在 mask 外 → mask 内最小号；
    /// mask ∩ online 空 → 回退全集；内核任务 / spread=false 恒 0 不受亲和影响。
    #[test]
    fn enqueue_target_aff_laws() {
        use super::{enqueue_target_cpu, enqueue_target_cpu_aff};
        let online = 0b1011u32; // cpu 0,1,3
        // requested 在 mask 外 → mask 内最小号。
        assert_eq!(enqueue_target_cpu_aff(3, online, 0, true, 1, 0b0010), 1, "requested 3 不在 mask 内 → mask 内最小 1");
        assert_eq!(enqueue_target_cpu_aff(1, online, 0, true, 1, 0b1000), 3, "requested 1 不在 mask 内 → mask 内最小 3");
        // requested 在 mask 内 → 采纳。
        assert_eq!(enqueue_target_cpu_aff(3, online, 0, true, 1, 0b1000), 3);
        // mask ∩ online 空 → 回退全集（requested 在线则采纳）。
        assert_eq!(enqueue_target_cpu_aff(1, online, 0, true, 1, 0b0100), 1, "mask 2 不在线 → 回退全集");
        // 内核任务 / spread=false：恒 0，亲和不生效。
        assert_eq!(enqueue_target_cpu_aff(3, online, 0, true, 0, 0b1000), 0, "内核任务恒 0");
        assert_eq!(enqueue_target_cpu_aff(3, online, 0, false, 1, 0b1000), 0, "spread=false 恒 0");
        // affinity=0 与原函数逐位等价。
        for req in [0usize, 1, 2, 3, 5] {
            for &rsv in &[0u32, 0b0001] {
                assert_eq!(enqueue_target_cpu(req, online, rsv, true, 1), enqueue_target_cpu_aff(req, online, rsv, true, 1, 0));
            }
        }
        // reserved 在 mask 内仍被剔。
        assert_eq!(enqueue_target_cpu_aff(1, online, 0b0010, true, 1, 0b0011), 0, "mask 0,1 剔 reserved 1 → 0");
    }

    /// 亲和放行纯函数：mask 0 恒放行；bit 置位放行；cpu ≥ 32 域外按不在 mask 内（不 panic）。
    #[test]
    fn affinity_allows_laws() {
        use super::affinity_allows;
        assert!(affinity_allows(0, 0) && affinity_allows(0, 7) && affinity_allows(0, 31), "mask 0 = 无约束");
        assert!(affinity_allows(0b1010, 1) && affinity_allows(0b1010, 3));
        assert!(!affinity_allows(0b1010, 0) && !affinity_allows(0b1010, 2));
        assert!(!affinity_allows(0b1010, 32) && !affinity_allows(u32::MAX, 40), "域外 cpu 不放行、不 panic");
        assert!(affinity_allows(0, 32), "mask 0 对域外也放行（无约束优先）");
    }

    #[test]
    fn steal_filter_truth_cube() {
        // 2^3 全笛卡尔：仅 (true, ttbr0!=0, true) 通过。
        for spread in [false, true] {
            for ttbr0 in [0usize, 1, 0x1000] {
                for eligible in [false, true] {
                    let want = spread && ttbr0 != 0 && eligible;
                    assert_eq!(
                        steal_filter(spread, ttbr0, eligible),
                        want,
                        "spread={spread} ttbr0={ttbr0:#x} elig={eligible}"
                    );
                }
            }
        }
    }

    #[test]
    fn steal_filter_ttbr0_domain() {
        // ttbr0 值域：非零即过（任何合法表基址——含对齐弱形 1）。
        assert!(steal_filter(true, 1, true));
        assert!(steal_filter(true, 0x4000, true));
        assert!(steal_filter(true, usize::MAX, true));
        // 内核任务（ttbr0==0）不可偷——EL1 裸跑者留原核。
        assert!(!steal_filter(true, 0, true));
        // 不可铺核（spread=false）跳过。
        assert!(!steal_filter(false, 0x4000, true));
        // 出选资格否（eligible=false——cur-in-ring 常态对核 pick 滤跳过）。
        assert!(!steal_filter(true, 0x4000, false));
    }

    // ---- wake_migrate_gate：F4 wake 迁移双门（W3-Q87）----

    #[test]
    fn wake_gate_both_pass_migrates() {
        // 双门全过：home 忙（>819）∧ 对核有 spare（<768）→ 迁移。
        assert!(wake_migrate_gate(820, 767));
        assert!(wake_migrate_gate(819 + 1, 768 - 1));
        assert!(wake_migrate_gate(1024, 0)); // 满载 home + 全空闲对核
        assert!(wake_migrate_gate(u32::MAX, 0)); // 敌意巨值（乘加无——纯比较恒安全）
    }

    #[test]
    fn wake_gate_home_trigger_boundary() {
        // 触发门恰界：819 = 80% 恰值 → 严格大于律拒（home「不忙」）。
        assert!(!wake_migrate_gate(819, 0));
        // 820 = 过（最小过值）。
        assert!(wake_migrate_gate(820, 0));
        // home 闲（0 / 常态 400）：无论对核多空都不迁（防乒乓第一门）。
        assert!(!wake_migrate_gate(0, 0));
        assert!(!wake_migrate_gate(400, 0));
        assert!(!wake_migrate_gate(818, 767)); // 触发门差一拒
    }

    #[test]
    fn wake_gate_other_spare_boundary() {
        // 容量门恰界：768 = 75% 恰值 → 严格小于律拒（spare 不 >25%）。
        assert!(!wake_migrate_gate(1024, 768));
        // 767 = 过（最小 spare 过值）。
        assert!(wake_migrate_gate(1024, 767));
        // 对核也忙（1024/900）：home 再忙也无处可去。
        assert!(!wake_migrate_gate(1024, 1024));
        assert!(!wake_migrate_gate(u32::MAX, 900));
    }

    // ---- active_topology_asymmetric：在线核容量异构判 ----

    #[test]
    fn active_topology_asymmetric_table() {
        // 4 核 little×3 + prime：有效算力与 EM 域顶容量都异构。
        assert!(active_topology_asymmetric(
            &[462, 462, 462, 1024],
            &[462, 462, 462, 1024],
            false
        ));
        // 有效算力异构（热降频/微架构差）优先于 EM 对称。
        assert!(active_topology_asymmetric(&[462, 1024], &[1024, 1024], true));
        // 全局 EM 对称 + 有效算力对称：对称拓扑零漂移。
        assert!(!active_topology_asymmetric(&[1024, 1024], &[1024, 1024], true));
        // EM 域顶容量异构但有效算力对称：异构。
        assert!(active_topology_asymmetric(&[1024, 1024], &[462, 1024], false));
        // 空序列（防御域）：恒 false。
        assert!(!active_topology_asymmetric(&[], &[], true));
    }

    #[test]
    fn active_topology_asymmetric_4_core_blindspot() {
        // 修复目标形状：前两核同构、后两核异构——旧实现只扫前 2 槽会漏判。
        let caps = [462, 462, 700, 1024];
        assert!(active_topology_asymmetric(&caps, &caps, false));
        // 对称双核（QEMU virt）：零漂移。
        assert!(!active_topology_asymmetric(&[1024, 1024], &[1024, 1024], true));
    }

    #[test]
    fn cross_cpu_eligible_truth_table() {
        // 可铺核 ∧ 有地址空间：四格逐一写死。
        assert!(cross_cpu_eligible(true, 0x4000_0000));
        assert!(!cross_cpu_eligible(true, 0));
        assert!(!cross_cpu_eligible(false, 0x4000_0000));
        assert!(!cross_cpu_eligible(false, 0));
    }

    #[test]
    fn ring_insert_ok_by_task_kind() {
        // 无表内核任务（spread=false, ttbr0=0）：只进 CPU0 的环。
        assert!(ring_insert_ok(false, 0, 0));
        assert!(!ring_insert_ok(false, 0, 1));
        // process 根（不可铺核，有地址空间）：只进 CPU0 的环。
        assert!(ring_insert_ok(false, 0x4000_0000, 0));
        assert!(!ring_insert_ok(false, 0x4000_0000, 1));
        // 可铺核线程：两个环都进得。
        assert!(ring_insert_ok(true, 0x4000_0000, 0));
        assert!(ring_insert_ok(true, 0x4000_0000, 1));
        // 可铺核而无地址空间：地址空间这一半判据单独钉（现在没有这类任务，律不因此放宽）。
        assert!(ring_insert_ok(true, 0, 0));
        assert!(!ring_insert_ok(true, 0, 1));
    }

    #[test]
    fn wake_eligible_requires_cross_cpu_first() {
        // 无资格者双门怎么过都不迁：无表内核任务与 process 根（不可铺核）。
        for home in [0u32, 819, 820, 900, 1024, u32::MAX] {
            for other in [0u32, 100, 767, 768, 1024] {
                assert!(
                    !wake_migrate_eligible(true, 0, home, other),
                    "kernel task home={home} other={other}"
                );
                assert!(
                    !wake_migrate_eligible(false, 0x4000_0000, home, other),
                    "process root home={home} other={other}"
                );
            }
        }
    }

    #[test]
    fn wake_eligible_qualified_follows_gate() {
        // 有资格（可铺核 ∧ 有地址空间）：判据就是双门——两道门的边界两侧逐格写死。
        for (home, other, want) in [
            (0u32, 0u32, false),
            (819, 0, false), // 触发门恰界不过
            (820, 0, true),
            (820, 767, true),
            (820, 768, false), // 容量门恰界不过
            (1024, 0, true),
            (1024, 1024, false),
        ] {
            assert_eq!(
                wake_migrate_eligible(true, 0x4000_0000, home, other),
                want,
                "home={home} other={other}"
            );
        }
    }

    #[test]
    fn wake_gate_quadrant_full_scan() {
        // 双门四象限全域（步进 1 过界点）：门序独立、无交叠副作用。
        for home in [0u32, 818, 819, 820, 900, 1024] {
            for other in [0u32, 100, 500, 767, 768, 900, 1024] {
                let want = home > 819 && other < 768;
                assert_eq!(
                    wake_migrate_gate(home, other),
                    want,
                    "home={home} other={other}"
                );
            }
        }
    }

    #[test]
    fn wake_gate_constants_norm_alignment() {
        // 常量与归一化尺对齐钉板：819 = 80%·1024/1000 下取整 + 严格大于
        // （即「>80%」与「>=820」等价）；768 = 75% 恰值 + 严格小于
        // （即「<75%」与「<=767」等价）。改阈值必红此测（防漂移钉）。
        assert_eq!(WAKE_MIGRATE_UTIL, 819);
        assert_eq!(WAKE_SPARE_UTIL, 768);
        // 与旧内联魔数（sched.rs eas_wake_pick 源）逐字一致执法：
        // > 819 / < 768 的旧字面在新常量下逐位重现。
        for v in 0u32..=1024 {
            assert_eq!(v > WAKE_MIGRATE_UTIL, v > 819, "trigger @ {v}");
            assert_eq!(v < WAKE_SPARE_UTIL, v < 768, "spare @ {v}");
        }
    }

    // ---- wake_migrate_multi：全域唤醒目标核选择（Wave 2BN）----

    #[test]
    fn wake_multi_dual_core_equivalence() {
        // 双核全表对拍：`wake_migrate_multi` 与旧 `wake_migrate_eligible`
        // 逐位等价（home=0 → 对核 1；home=1 → 对核 0）。
        for home in [0u32, 819, 820, 900, 1024, u32::MAX] {
            for other in [0u32, 100, 500, 767, 768, 900, 1024] {
                for (spread, ttbr0) in
                    [(true, 0x4000_0000usize), (true, 0), (false, 0x4000_0000)]
                {
                    let want = if wake_migrate_eligible(spread, ttbr0, home, other) {
                        Some(1usize)
                    } else {
                        None
                    };
                    assert_eq!(
                        wake_migrate_multi(spread, ttbr0, 0, &[home, other]),
                        want,
                        "home={home} other={other} spread={spread} ttbr0={ttbr0:#x}"
                    );
                    let want = if wake_migrate_eligible(spread, ttbr0, home, other) {
                        Some(0usize)
                    } else {
                        None
                    };
                    assert_eq!(
                        wake_migrate_multi(spread, ttbr0, 1, &[other, home]),
                        want,
                        "home={other} other={home} spread={spread} ttbr0={ttbr0:#x}"
                    );
                }
            }
        }
    }

    #[test]
    fn wake_multi_multi_core_table() {
        // home=0：最闲核 1（100）→ 迁 1。
        assert_eq!(
            wake_migrate_multi(true, 0x4000_0000, 0, &[900, 100, 200, 300]),
            Some(1)
        );
        // home=2：最闲核 0（100）→ 迁 0（不是 1-home 形的 3）。
        assert_eq!(
            wake_migrate_multi(true, 0x4000_0000, 2, &[100, 200, 900, 300]),
            Some(0)
        );
        // 平局取最小核号：0/2/3 同 util 100 → 取 0。
        assert_eq!(
            wake_migrate_multi(true, 0x4000_0000, 1, &[100, 900, 100, 100]),
            Some(0)
        );
        // 双门拒：最闲核 util 800 ≥ 768 → 留 home。
        assert_eq!(
            wake_migrate_multi(true, 0x4000_0000, 0, &[900, 800, 800]),
            None
        );
        // 触发门恰界拒：home 819 不 > 819 → 留 home。
        assert_eq!(
            wake_migrate_multi(true, 0x4000_0000, 3, &[100, 200, 300, 819]),
            None
        );
        // 单核（无其它核）→ None。
        assert_eq!(wake_migrate_multi(true, 0x4000_0000, 0, &[900]), None);
        // home 越界 → None。
        assert_eq!(
            wake_migrate_multi(true, 0x4000_0000, 5, &[900, 100]),
            None
        );
        // 无资格（内核任务 / process 根）→ None。
        assert_eq!(
            wake_migrate_multi(true, 0, 0, &[900, 100, 200, 300]),
            None
        );
        assert_eq!(
            wake_migrate_multi(false, 0x4000_0000, 0, &[900, 100, 200, 300]),
            None
        );
    }

    #[test]
    fn wake_multi_16_core_full_span() {
        // 16 核全域：home=15 忙、其余全闲 → 取最小核号 0（不再钉死 1）。
        let mut utils = [100u32; PERCPU_SLOTS];
        utils[15] = 900;
        assert_eq!(
            wake_migrate_multi(true, 0x4000_0000, 15, &utils),
            Some(0)
        );
        // 16 核全域：home=0 忙、其余从 1 到 15 全忙（≥768）→ None。
        let mut utils = [800u32; PERCPU_SLOTS];
        utils[0] = 900;
        assert_eq!(
            wake_migrate_multi(true, 0x4000_0000, 0, &utils),
            None
        );
    }

    // ---- wake_migrate_multi_llc：同 LLC 优先（Wave 2CT，CP-19 消费面首刀）----

    #[test]
    fn wake_multi_llc_same_util_prefers_same_llc() {
        // home=0（LLC 域 {0,1}）：1/2 同 util 100 → 同 LLC 的 1 胜。
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &[900, 100, 100, 200], 0b0011, 0),
            Some(1)
        );
        // home=0（LLC 域 {0,2}）：1/2 同 util 100 → 同 LLC 的 2 胜。
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &[900, 100, 100, 200], 0b0101, 0),
            Some(2)
        );
        // home=1（LLC 域 {1,3}）：0/2 同 util 100 → 同 LLC 的 3 胜。
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 1, &[100, 900, 100, 100], 0b1010, 0),
            Some(3)
        );
    }

    #[test]
    fn wake_multi_llc_lower_util_beats_same_llc() {
        // home=0（LLC 域 {0,1}）：同 LLC 1 util 700，跨 LLC 2 util 100
        // → 跨 LLC 严格更闲者胜（locality 只做平局 tie-breaker）。
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &[900, 700, 100, 200], 0b0011, 0),
            Some(2)
        );
        // 双门仍然执法：最闲核 util 800 ≥ 768 → None。
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &[900, 800, 800, 800], 0b0011, 0),
            None
        );
    }

    #[test]
    fn wake_multi_llc_zero_and_full_masks_match_legacy() {
        // llc_mask = 0（无拓扑数据）→ 与旧 wake_migrate_multi 逐位等价。
        let utils = [900u32, 100, 200, 300];
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &utils, 0, 0),
            wake_migrate_multi(true, 0x4000_0000, 0, &utils)
        );
        // llc_mask = 全 1（单 LLC 域——QEMU 形）→ 与旧函数逐位等价。
        let utils = [900u32, 100, 200, 300];
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &utils, 0xFFFF_FFFF, 0),
            wake_migrate_multi(true, 0x4000_0000, 0, &utils)
        );
    }

    #[test]
    fn wake_multi_llc_reserved_core_is_excluded() {
        // reserved_mask = {1}：1 号核即便最闲也不进候选——改选次闲的 2 号。
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &[900, 100, 200, 300], 0b0011, 0b0010),
            Some(2)
        );
        // reserved_mask = {2}：2 号核被排除，1/3 平局 → 同 LLC 的 1 胜。
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &[900, 200, 100, 200], 0b0011, 0b0100),
            Some(1)
        );
        // 全部候选皆保留 → 无处可迁 → None。
        assert_eq!(
            wake_migrate_multi_llc(true, 0x4000_0000, 0, &[900, 100, 200, 300], 0b0011, 0b1110),
            None
        );
    }

    // ---- wake_migrate_multi_llc_cap：容量感知唤醒迁核（Wave 2DE，CP-19 首刀）----

    #[test]
    fn wake_multi_llc_cap_symmetric_matches_legacy() {
        // 对称拓扑（全核 cap=1024）下 pressure == util——asym true/false
        // 两形都与旧 wake_migrate_multi_llc 逐位等价（零漂移钉板）。
        let utils = [900u32, 100, 200, 300];
        let caps = [1024u32; 4];
        let want = wake_migrate_multi_llc(true, 0x4000_0000, 0, &utils, 0b0011, 0);
        assert_eq!(
            wake_migrate_multi_llc_cap(true, 0x4000_0000, 0, &utils, &caps, 0b0011, 0, false),
            want
        );
        assert_eq!(
            wake_migrate_multi_llc_cap(true, 0x4000_0000, 0, &utils, &caps, 0b0011, 0, true),
            want
        );
        // 另一形：home=1、跨 LLC 更闲。
        let utils = [100u32, 900, 100, 100];
        let want = wake_migrate_multi_llc(true, 0x4000_0000, 1, &utils, 0b1010, 0);
        assert_eq!(
            wake_migrate_multi_llc_cap(true, 0x4000_0000, 1, &utils, &caps, 0b1010, 0, true),
            want
        );
    }

    #[test]
    fn wake_multi_llc_cap_asym_small_core_busy() {
        // home=0（big 1024，util 450）→ pressure=450（不忙）；peer=1
        //（little 512，util 380）→ pressure=760（≥768 拒 spare 门）→ 不迁。
        let utils = [450u32, 380];
        let caps = [1024, 512];
        assert_eq!(
            wake_migrate_multi_llc_cap(true, 0x4000_0000, 0, &utils, &caps, 0b11, 0, true),
            None
        );
        // home=0（big 1024，util 450）→ pressure=450；peer=1（little 512，
        // util 350）→ pressure=700 <768 且 home 不忙 → 留 home。
        let utils = [450u32, 350];
        assert_eq!(
            wake_migrate_multi_llc_cap(true, 0x4000_0000, 0, &utils, &caps, 0b11, 0, true),
            None
        );
        // home=1（little 512，util 450）→ pressure=900 >819（真忙）；
        // peer=0（big 1024，util 500）→ pressure=500 <768 → 迁 big。
        let utils = [500u32, 450];
        assert_eq!(
            wake_migrate_multi_llc_cap(true, 0x4000_0000, 1, &utils, &caps, 0b11, 0, true),
            Some(0)
        );
    }

    #[test]
    fn wake_multi_llc_cap_asym_llc_tie_and_strictly_emptier() {
        // 同压平局（cpu1/cpu2 都 pressure=700）→ 同 LLC 的 1 胜。
        let utils = [900u32, 350, 350];
        let caps = [1024, 512, 512];
        assert_eq!(
            wake_migrate_multi_llc_cap(true, 0x4000_0000, 0, &utils, &caps, 0b011, 0, true),
            Some(1)
        );
        // 严格更空（cpu2 pressure=500 < cpu1 700）→ 跨 LLC 的 2 胜
        //（locality 只做平局 tie-breaker）。
        let utils = [900u32, 350, 250];
        assert_eq!(
            wake_migrate_multi_llc_cap(true, 0x4000_0000, 0, &utils, &caps, 0b011, 0, true),
            Some(2)
        );
    }

    // ---- per-CPU 计数器路由/求和判定律（W3-Q96）----

    #[test]
    fn percpu_slot_routes_all_cpu_ids() {
        // 现役硬件域：cpu_id 只产 0/1，直索引逐位一致。
        assert_eq!(slot_of(0), 0);
        assert_eq!(slot_of(1), 1);
        // 域外防御：钉到低位槽而非 panic（IRQ 上下文不 panic 纪律）。
        assert_eq!(slot_of(2), 2);
        assert_eq!(slot_of(7), 7);
        assert_eq!(slot_of(8), 8);
        assert_eq!(slot_of(15), 15);
        // 类机制（三连钉板滞后 2AU→2BF→2CC 后立）：路由期望**派生自
        // PERCPU_SLOTS**（宽度本体由下方 PERCPU_SLOTS 钉板直守——路由
        // 断言只验证模语义）。升宽波次不再需要动本段（机制化收口）。
        assert_eq!(slot_of(PERCPU_SLOTS), 0);
        assert_eq!(slot_of(PERCPU_SLOTS + 1), 1);
        assert_eq!(slot_of(PERCPU_SLOTS + 16), 16);
        assert_eq!(slot_of(usize::MAX), usize::MAX % PERCPU_SLOTS);
        assert_eq!(PERCPU_SLOTS, 32);
    }

    #[test]
    fn percpu_sum_folds_all_slots() {
        // 全零态求和 = 0；单槽贡献独立；全域叠加；空读面恒 0。
        assert_eq!(slots_sum(|_| 0), 0);
        assert_eq!(slots_sum(|s| if s == 0 { 41 } else { 0 }), 41);
        assert_eq!(slots_sum(|s| if s == 1 { 7 } else { 0 }), 7);
        assert_eq!(slots_sum(|s| if s == 7 { 3 } else { 0 }), 3);
        assert_eq!(slots_sum(|_| 41), 41 * PERCPU_SLOTS as u64);
        // 大值不溢出常态域（u64 全槽和）；回绕防御形（wrapping——与
        // 旧单计数器 u64 语义同宽，溢出面非本刀语义变化）。
        assert_eq!(
            slots_sum(|_| u64::MAX / (PERCPU_SLOTS as u64)),
            (u64::MAX / (PERCPU_SLOTS as u64)) * (PERCPU_SLOTS as u64)
        );
    }

    // ---- canary_due：金丝雀时间节流门（金丝雀时间节流刀，2026-11-19）----

    #[test]
    fn canary_first_shot_from_zero_last() {
        // 首拍（last=0——CANARY_LAST 初值/boot 前快照）：计数原点起满一
        // 周期即 due；期内（vct < 周期）恒 false ⇒ 首行落在复位起 ~15s。
        assert!(!canary_due(0, 0));
        assert!(!canary_due(CANARY_PERIOD - 1, 0));
        assert!(canary_due(CANARY_PERIOD, 0));
        assert!(canary_due(u64::MAX, 0));
        // 常量冻结锚：15s × 62.5MHz（QEMU virt 实测 CNTFRQ）= 9.375e8。
        assert_eq!(CANARY_PERIOD, 937_500_000);
    }

    #[test]
    fn canary_within_period_false() {
        // 期内恒 false：距上次打行不足一周期（恰差 1 也不 due）。
        let last = 7 * CANARY_PERIOD; // 任意历史拍（非零）。
        assert!(!canary_due(last, last));
        assert!(!canary_due(last + 1, last));
        assert!(!canary_due(last + CANARY_PERIOD - 1, last));
        // 回退/回绕防御窗（now < last）：saturating_sub 归 0 恒 false。
        assert!(!canary_due(last - 1, last));
        assert!(!canary_due(0, u64::MAX));
    }

    #[test]
    fn canary_across_period_true() {
        // 跨期 true：恰满一周期（≥ 含恰值）与超期均 due。
        let last = 3 * CANARY_PERIOD;
        assert!(canary_due(last + CANARY_PERIOD, last));
        assert!(canary_due(last + CANARY_PERIOD + 1, last));
        assert!(canary_due(u64::MAX, 42));
    }

    // ---- stuck 面：卡住看得见判定律 ----

    const FREQ: u64 = 62_500_000; // QEMU virt 实测 CNTFRQ（CANARY_PERIOD 同尺）

    #[test]
    fn stuck_poll_gate_boundary_and_zero_freq() {
        // 恰满一周期即 due；差一拍不 due；回退窗不 due；freq=0 恒不探。
        let last = 7 * FREQ;
        assert!(!stuck_poll_due(last + STUCK_POLL_SECS * FREQ - 1, last, FREQ));
        assert!(stuck_poll_due(last + STUCK_POLL_SECS * FREQ, last, FREQ));
        assert!(stuck_poll_due(last + STUCK_POLL_SECS * FREQ + 1, last, FREQ));
        assert!(!stuck_poll_due(last - 1, last, FREQ));
        assert!(!stuck_poll_due(u64::MAX, 0, 0));
        // 首拍（last=0）：从计数原点起满一周期即探。
        assert!(!stuck_poll_due(STUCK_POLL_SECS * FREQ - 1, 0, FREQ));
        assert!(stuck_poll_due(STUCK_POLL_SECS * FREQ, 0, FREQ));
        assert_eq!(STUCK_POLL_SECS, 10);
    }

    #[test]
    fn stuck_aged_boundary_and_zero_freq() {
        // 恰满高龄门即点名；差一拍不点；freq=0 恒不点。
        assert!(!stuck_aged(STUCK_AGE_SECS * FREQ - 1, FREQ));
        assert!(stuck_aged(STUCK_AGE_SECS * FREQ, FREQ));
        assert!(stuck_aged(u64::MAX, FREQ));
        assert!(!stuck_aged(u64::MAX, 0));
        assert!(!stuck_aged(0, FREQ));
        assert_eq!(STUCK_AGE_SECS, 30);
    }

    #[test]
    fn stuck_quiet_requires_frozen_switches_ready_tasks_and_full_window() {
        let since = 10 * FREQ;
        // 三条件全在 → 静默。
        assert!(stuck_quiet(500, 500, since, since + STUCK_QUIET_SECS * FREQ, 1, FREQ));
        assert!(stuck_quiet(500, 500, since, since + STUCK_QUIET_SECS * FREQ + 1, 3, FREQ));
        // 切换数变了 → 不静默（哪怕窗口早满）。
        assert!(!stuck_quiet(501, 500, since, since + STUCK_QUIET_SECS * FREQ, 1, FREQ));
        // 没人就绪 → 不静默（全员在睡 = 正常空闲）。
        assert!(!stuck_quiet(500, 500, since, since + STUCK_QUIET_SECS * FREQ, 0, FREQ));
        // 窗口未满 → 不静默（差一拍也不点）。
        assert!(!stuck_quiet(500, 500, since, since + STUCK_QUIET_SECS * FREQ - 1, 1, FREQ));
        // freq=0 恒不判；回退窗（now < since）不判。
        assert!(!stuck_quiet(500, 500, since, since + STUCK_QUIET_SECS * FREQ, 1, 0));
        assert!(!stuck_quiet(500, 500, since, since - 1, 1, FREQ));
        assert_eq!(STUCK_QUIET_SECS, 30);
    }

    #[test]
    fn stuck_dedup_key_splits_expired_from_idle() {
        // 截止未到 / 无截止：键 = 任务 + 等待对象——同一服务在同一对象上再睡（入睡时刻变）键不变。
        assert_eq!(stuck_dedup_key(0x1000, 0x2000, 10, false), (0x1000, 0x2000));
        assert_eq!(stuck_dedup_key(0x1000, 0x2000, 99, false), (0x1000, 0x2000));
        // 纯睡（wait_obj = 0）同理按任务记。
        assert_eq!(stuck_dedup_key(0x1000, 0, 10, false), (0x1000, 0));
        assert_eq!(stuck_dedup_key(0x1000, 0, 99, false), (0x1000, 0));
        // 换了对象就是新键。
        assert_ne!(stuck_dedup_key(0x1000, 0x2000, 10, false), stuck_dedup_key(0x1000, 0x2008, 10, false));
        // 截止已过仍睡着：键 = 任务 + 本段入睡时刻——每一段都是新键（逐段点名）。
        assert_eq!(stuck_dedup_key(0x1000, 0x2000, 10, true), (0x1000, 10));
        assert_ne!(stuck_dedup_key(0x1000, 0x2000, 10, true), stuck_dedup_key(0x1000, 0x2000, 99, true));
        // 同一段稳定：同任务同对象同时刻不随 expired 以外的输入变。
        assert_eq!(stuck_dedup_key(0x1000, 0x2000, 10, true), stuck_dedup_key(0x1000, 0x9999, 10, true));
    }

    #[test]
    fn stuck_seen_dedupes_per_episode() {
        // 同段（任务 0x1000，入睡时刻 42）第一次 fresh、第二次不 fresh；
        // 醒来再睡（入睡时刻变）= 新段，再 fresh。
        let mut s = StuckSeen::new();
        assert!(s.fresh((0x1000, 42)));
        assert!(!s.fresh((0x1000, 42)));
        assert!(!s.fresh((0x1000, 42)));
        assert!(s.fresh((0x1000, 43)));
        assert!(s.fresh((0x2000, 42)));
        assert!(!s.fresh((0x2000, 42)));
        // 只读查询不记：在环的真、不在环的假且不改变环（下一次 fresh 照常）。
        assert!(s.contains((0x1000, 43)));
        assert!(!s.contains((0x3000, 1)));
        assert!(!s.contains((0x3000, 1)));
        assert!(s.fresh((0x3000, 1)));
        assert!(s.contains((0x3000, 1)));
        // 计数只算记过的段；重段不重复计。
        assert_eq!(s.count(), 4);
        assert!(!s.fresh((0x1000, 43)));
        assert_eq!(s.count(), 4);
        assert_eq!(StuckSeen::new().count(), 0);
    }

    #[test]
    fn stuck_seen_ring_wraps_and_evicts_oldest() {
        // 灌满一圈后最旧的段被挤掉：它再次出现算新段（可再点一次名），
        // 较新的段仍被记住。
        let mut s = StuckSeen::new();
        for i in 0..STUCK_SEEN as u64 {
            assert!(s.fresh((0x1000, i)));
        }
        assert_eq!(s.next, 0, "写指针回卷到 0");
        // 灌满后旧段仍在环里（挤掉发生在下一次写入时）。
        assert!(!s.fresh((0x1000, 0)));
        // 再插一段新段 = 挤掉最旧的（0x1000, 0）：它再次出现算新段（这一
        // 次写入又挤掉次旧的 (0x1000, 1)），第三新的段仍被记住。
        assert!(s.fresh((0x3000, 7)));
        assert!(s.fresh((0x1000, 0)), "最旧的段已被挤掉");
        assert!(!s.fresh((0x1000, STUCK_SEEN as u64 - 1)), "最新的段仍记住");
        assert!(!s.fresh((0x1000, 2)), "第三新的段仍记住");
    }

    #[test]
    fn stuck_report_cap_is_inclusive_boundary() {
        assert!(stuck_report_allowed(0));
        assert!(stuck_report_allowed(STUCK_REPORT_CAP - 1));
        assert!(!stuck_report_allowed(STUCK_REPORT_CAP));
        assert!(!stuck_report_allowed(u32::MAX));
        assert_eq!(STUCK_REPORT_CAP, 32);
        assert_eq!(STUCK_MAX, 12);
    }

    #[test]
    fn stuck_key_is_obj_requires_derived_bit_alignment_and_non_sentinel() {
        const DERIVED: u64 = 0b11; // READABLE | WRITABLE
        const ANY: usize = usize::MAX;
        // 派生位在、8 对齐、非哨兵 → 是对象。
        assert!(stuck_key_is_obj(0xffffff80_0112_7700, ANY, 0b01, DERIVED));
        assert!(stuck_key_is_obj(0x4000, ANY, 0b10, DERIVED));
        // 只等内核私有位（分页供给键 DPG_WAKE_BIT 形）→ 裸键，8 对齐也不放行。
        assert!(!stuck_key_is_obj(0xffffff80_0111_22e0, ANY, 1 << 51, DERIVED));
        // 只等用户位（事件等待 1<<33 形）→ 不放行（键多半是对象，但不保证）。
        assert!(!stuck_key_is_obj(0x4000, ANY, 1 << 33, DERIVED));
        // 零信号位、纯睡、哨兵、不对齐 → 都不放行。
        assert!(!stuck_key_is_obj(0x4000, ANY, 0, DERIVED));
        assert!(!stuck_key_is_obj(0, ANY, DERIVED, DERIVED));
        assert!(!stuck_key_is_obj(ANY, ANY, DERIVED, DERIVED));
        assert!(!stuck_key_is_obj(0x4002, ANY, DERIVED, DERIVED));
        assert!(!stuck_key_is_obj(0x4004, ANY, DERIVED, DERIVED));
        assert!(!stuck_key_is_obj(0x4006, ANY, DERIVED, DERIVED));
        // 掩码为 0（调用方没注入派生位）→ 一律不放行（fail-closed）。
        assert!(!stuck_key_is_obj(0x4000, ANY, u64::MAX, 0));
    }

    #[test]
    fn stuck_lines_per_poll_caps_pending() {
        assert_eq!(STUCK_LINES_PER_POLL, 4);
        assert_eq!(stuck_lines_this_poll(0), 0, "没有待打行即零预算");
        assert_eq!(stuck_lines_this_poll(1), 1);
        assert_eq!(stuck_lines_this_poll(3), 3);
        assert_eq!(stuck_lines_this_poll(4), 4, "恰帽照打");
        assert_eq!(stuck_lines_this_poll(5), 4, "超帽截到帽");
        assert_eq!(stuck_lines_this_poll(13), 4, "头行加十二行也是四");
        assert_eq!(stuck_lines_this_poll(usize::MAX), 4);
        assert!(STUCK_LINES_PER_POLL >= 2, "至少容得下头行加一行");
        assert!(STUCK_LINES_PER_POLL < 1 + STUCK_MAX, "帽必须小于整份报告，否则分拍无意义");
    }

    // ---- reap_yield_due：回收让点门（回收排水刀先行形）----

    #[test]
    fn reap_yield_truth_cube() {
        // 长度域（零/一/帽内/帽值/饱和值）× 待办位 × idle 位全表：仅「有待
        // 办且非 idle」通过。
        for len in [0usize, 1, 63, 64, 256, usize::MAX] {
            for ht in [false, true] {
                for idle in [false, true] {
                    let want = !idle && (len != 0 || ht);
                    assert_eq!(
                        reap_yield_due(len, ht, idle),
                        want,
                        "len={len} ht={ht} idle={idle}"
                    );
                }
            }
        }
    }

    #[test]
    fn reap_yield_requires_work() {
        // 无待办不让点：忙任务独占核且两队列皆空 = 现行行为原样（零漂移面）。
        assert!(!reap_yield_due(0, false, false));
        // 仅本核 REAPQ 非空（一条已退任务即催收）。
        assert!(reap_yield_due(1, false, false));
        // 仅句柄排水队列待办（REAPQ 已空但 HT_DRAINQ 压着 Process 钉住引用）。
        assert!(reap_yield_due(0, true, false));
        // 两者皆备。
        assert!(reap_yield_due(1, true, false));
    }

    #[test]
    fn reap_yield_never_on_idle() {
        // idle 上恒不让点（idle 切 idle 会坏）：待办在身也让 idle 环顶自排。
        assert!(!reap_yield_due(0, false, true));
        assert!(!reap_yield_due(1, false, true));
        assert!(!reap_yield_due(0, true, true));
        assert!(!reap_yield_due(256, true, true));
    }

    // ---- REAPQ 每槽计数字的位域（回收排水刀第二轮评审清偿）----

    #[test]
    fn reapq_drain_bump_keeps_segments_apart() {
        // 基数取累计段非零的字（钉住不串段）：排水只让占用段归零、累计段加 n。
        // n 取遍 1 到帽 256——帽值那一枚是进位边界。
        for reaped0 in [0u64, 1, 0x1234] {
            for n in 1u64..=256 {
                let w0 = (reaped0 << REAPQ_LEN_BITS) | n;
                let w1 = w0.wrapping_add(reapq_drain_bump(n));
                assert_eq!(reapq_len_of(w1), 0, "reaped0={reaped0} n={n}");
                assert_eq!(reapq_reaped_of(w1) as u64, reaped0 + n, "reaped0={reaped0} n={n}");
            }
        }
        // 排水之后再压三枚：占用段从零起算，累计段保留。
        let w = 5u64.wrapping_add(reapq_drain_bump(5)) + 3;
        assert_eq!((reapq_len_of(w), reapq_reaped_of(w)), (3, 5));
    }

    #[test]
    fn reapq_drain_bump_exact_values() {
        // 字面锚：位数写错（15 或 17）、增量写成只动一段，都在这里红。
        assert_eq!(reapq_drain_bump(1), 65_535);
        assert_eq!(reapq_drain_bump(8), 524_280);
        assert_eq!(reapq_drain_bump(255), 16_711_425);
        assert_eq!(reapq_drain_bump(256), 16_776_960);
    }

    #[test]
    fn sparse_online_candidates_skip_cpu1_and_keep_real_cpu31() {
        let online = (1u32 << 0) | (1u32 << 31);
        let mut lens = [0usize; PERCPU_SLOTS];
        let caps = [1024u32; PERCPU_SLOTS];
        let misfits = [false; PERCPU_SLOTS];
        lens[0] = 5;
        lens[1] = 0; // 离线零槽：不能被当成在线空核
        lens[31] = 1;

        assert_eq!(
            place_route_multi_llc_online(0, &lens, online, 0, online),
            Some(31)
        );
        assert_eq!(
            place_route_multi_llc_cap_online(0, &lens, &caps, online, 0, true, online),
            Some(31)
        );

        let mut pull_lens = [0usize; PERCPU_SLOTS];
        pull_lens[0] = 0;
        pull_lens[1] = 9; // 离线槽即使更重也不能入选
        pull_lens[31] = 3;
        assert_eq!(
            pull_peer_multi_llc_online(0, &pull_lens, &caps, &misfits, 0, online, 0, online),
            Some(31)
        );
        assert_eq!(
            pull_peer_multi_llc_cap_online(
                0,
                &pull_lens,
                &caps,
                &misfits,
                0,
                online,
                0,
                true,
                online,
            ),
            Some(31)
        );

        let mut out = [0usize; 4];
        let n = idle_steal_order_online(
            0,
            &pull_lens,
            &caps,
            &misfits,
            0,
            &mut out,
            online,
        );
        assert_eq!(&out[..n], &[31]);

        let mut utils = [0u32; PERCPU_SLOTS];
        utils[0] = 900;
        utils[1] = 0; // 离线槽的零 util 不能抢走迁移目标
        utils[31] = 100;
        assert_eq!(
            wake_migrate_multi_llc_online(
                true,
                0x4000_0000,
                0,
                &utils,
                online,
                0,
                online,
            ),
            Some(31)
        );
        assert_eq!(
            wake_migrate_multi_llc_cap_online(
                true,
                0x4000_0000,
                0,
                &utils,
                &caps,
                online,
                0,
                true,
                online,
            ),
            Some(31)
        );
    }

    #[test]
    fn sparse_pull_and_steal_require_online_destination() {
        let online = 1 | (1u32 << 31);
        let mut lens = [0usize; PERCPU_SLOTS];
        lens[0] = 5;
        let mut caps = [1024; PERCPU_SLOTS];
        caps[0] = 512;
        let mut misfits = [false; PERCPU_SLOTS];
        misfits[0] = true;

        // CPU1 是掩码空洞；CPU31 即便在线，快照截短时也缺少本核槽。
        for (me, loads) in [(1, &lens[..]), (31, &lens[..1]), (usize::MAX, &lens[..])] {
            let mut out = [usize::MAX];
            assert_eq!(
                idle_steal_order_online(me, loads, &caps, &misfits, 0, &mut out, online),
                0
            );
            assert_eq!(out, [usize::MAX]);
            // 普通负载与 misfit 救援两臂。
            for tick in [MISFIT_PULL_EVERY - 1, MISFIT_PULL_EVERY] {
                for asym in [false, true] {
                    assert_eq!(
                        pull_peer_multi_llc_cap_online(
                            me, loads, &caps, &misfits, tick, online, 0, asym, online,
                        ),
                        None,
                        "me={me} tick={tick} asym={asym}"
                    );
                }
            }
        }

        // 完整快照的高位在线核仍可接收任务。
        let mut out = [usize::MAX];
        assert_eq!(
            idle_steal_order_online(31, &lens, &caps, &misfits, 0, &mut out, online),
            1
        );
        assert_eq!(out, [0]);
        for asym in [false, true] {
            assert_eq!(
                pull_peer_multi_llc_cap_online(
                    31, &lens, &caps, &misfits, MISFIT_PULL_EVERY, online, 0, asym, online,
                ),
                Some(0)
            );
        }
    }

    #[test]
    fn enqueue_target_rejects_reserved_requested_cpu() {
        let online = (1u32 << 0) | (1u32 << 31);
        // 请求在线但保留的 CPU31：可跨核任务回落到最低在线非保留 CPU0。
        assert_eq!(enqueue_target_cpu(31, online, 1u32 << 31, true, 0x4000), 0);
        // 请求离线 CPU1：同样不能把离线槽当目标，回落 CPU0。
        assert_eq!(enqueue_target_cpu(1, online, 0, true, 0x4000), 0);
        // 不可跨核任务始终 CPU0，即便 CPU0 在 reserved 掩码中也保持旧 fallback。
        assert_eq!(enqueue_target_cpu(31, online, 1, false, 0), 0);
    }
}
