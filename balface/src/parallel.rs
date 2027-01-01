//! 有界数据并行分片，适合图像行、张量行等互相独立的连续工作单元。
//! 只计算分配，不保留 CPU 所有权；提交者仍须按当前生命周期和权限复核。
pub use super::cpumask::CpuMask;
use super::PERCPU_SLOTS;
use core::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// 先填物理核，有更多工作时再给 SMT 同胞分片。
    Burst,
    /// 每物理核最多一个线程，不为少量剩余算力唤起额外工作者。
    Balanced,
    /// 尽量用一个轻载低容量核，不为本次批处理唤醒整个簇。
    Saver,
}

/// K2 刀 2a：`mask` 从裸 `u32` 换成 `CpuMask`（容量 `PERCPU_SLOTS`——刀 3 再从拓扑数）。
/// `plan()` 签名暂留 `u32`（内部转），让 21 项测试经 `mask_u32()` 零改动过——
/// 先验"`Plan` 换类型后 `range()` 语义不变"，再在 2b 换签名。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Plan {
    pub mask: CpuMask,
    ends: [u32; PERCPU_SLOTS],
}

impl Plan {
    /// 不在本批内、超出逻辑编号范围均返回空区间，避免移位及槽索引越界。
    pub fn range(&self, cpu: usize) -> Range<u32> {
        if cpu >= PERCPU_SLOTS || !self.mask.test(cpu) {
            return 0..0;
        }
        let start = if cpu == 0 { 0 } else { self.ends[cpu - 1] };
        start..self.ends[cpu]
    }

    /// 迁移期比对辅助——测试用；刀 3 后 `Plan.mask` 容量可超 32 时返 `None`。
    pub fn mask_u32(&self) -> u32 {
        self.mask.to_u32().expect("Plan.mask 容量 ≤ 32 且高位无置位——刀 3 前恒真")
    }

    fn empty() -> Self {
        Plan { mask: CpuMask::new(PERCPU_SLOTS), ends: [0; PERCPU_SLOTS] }
    }
}

/// 给候选核估计 SMT 争用成本。`duty` 为各线程的占空比，而不是已折过频率的工作量。
/// 一条满载同胞按共享一半吞吐估计，三条满载同胞按四分之一估计。只折减剩余部分，
/// 不重算本线程已有工作，也不改真实利用率。调用方只传物理仍在执行的同胞位。
pub fn with_peer_pressure(
    cpu: usize,
    capacity: u32,
    busy: u32,
    mut peers: u32,
    duty: &[u32],
) -> u32 {
    if cpu >= PERCPU_SLOTS || busy >= capacity || peers == 0 {
        return busy;
    }
    peers &= !(1u32 << cpu);
    let mut pressure = 0u32;
    while peers != 0 {
        let peer = peers.trailing_zeros() as usize;
        peers &= peers - 1;
        pressure += duty.get(peer).copied().unwrap_or(0).min(1024);
    }
    if pressure == 0 {
        return busy;
    }
    let free = u64::from(capacity - busy);
    let shared = (free * 1024 / u64::from(1024 + pressure)).max(1);
    capacity - shared as u32
}

/// 非空等权集合：保留低编号优先和 Balanced 最短尾部律。
/// 第 k 个边界 = k * 商 + floor(k * 余数 / keep)。余数逐片进位，
/// 故无需在槽循环中作除法或乘法，且累计终点始终不超过 work。
fn equal_plan(candidates: u32, work: u32, limit: usize, mode: Mode) -> Plan {
    let count = candidates.count_ones().min(limit as u32);
    let keep = match mode {
        Mode::Saver => 1,
        Mode::Burst => count,
        Mode::Balanced => work.div_ceil(work.div_ceil(count)),
    };
    let mut out = Plan::empty();
    let (width, rem) = (work / keep, work % keep);
    let (mut edge, mut carry) = (0, 0);
    for (cpu, end) in out.ends.iter_mut().enumerate() {
        let bit = 1u32 << cpu;
        if edge < work && candidates & bit != 0 {
            out.mask.set(cpu);
            edge += width;
            carry += rem;
            if carry >= keep {
                carry -= keep;
                edge += 1;
            }
        }
        *end = edge;
    }
    out
}

/// `allowed` 已裁去离线、排空、保留和亲和性排除的逻辑 CPU。`capacity` 为
/// 热压后的容量，`busy` 为同一尺度的已有工作量（不是原始占空比），均为 Q10。
/// `siblings[i]` 是已知共享执行资源的 SMT 同胞掩码，缺席=未知；不是 LLC 位图。
/// `grain` 是每片最少单元数（全批小于它时只分一片），`max_workers=0` 禁止派发。
/// O(32²) 上界，无分配；丢失容量样本的核不参与，缺负载的核按已满处理。
#[allow(clippy::too_many_arguments)]
pub fn plan(
    allowed: &CpuMask,
    capacity: &[u32],
    busy: &[u32],
    siblings: &[u32],
    work: u32,
    grain: u32,
    max_workers: usize,
    mode: Mode,
) -> Plan {
    // 刀 2b 教训：内部位集保持 u32——`CpuMask` 是 36 字节 Copy 值，按值传 7 个中间位集
    // 比 u32 慢 ~1000 倍（8192×3 fuzz 实证，快速路径救不了 Copy 体积）。`PERCPU_SLOTS==32`
    // 下 `to_u32` 恒成功；刀 3 扩容后此处是真正的边界——届时内部再换。
    let allowed = match allowed.to_u32() {
        Some(a) => a,
        None => return Plan::empty(),
    };
    let mut out = Plan::empty();
    if work == 0 || max_workers == 0 || allowed == 0 {
        return out;
    }
    let grain = grain.clamp(1, work);
    let limit = max_workers.min((work / grain) as usize).min(PERCPU_SLOTS);
    let mut spare = [0u32; PERCPU_SLOTS];
    let mut candidates = 0u32;
    let mut peak = 0;
    let mut common_cap = 0;
    let mut equal = true;
    let mut peer_bits = 0u32;
    let mut bits = allowed;
    while bits != 0 {
        let i = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        let cap = capacity.get(i).copied().unwrap_or(0).min(1024);
        if cap != 0 {
            candidates |= 1 << i;
            spare[i] = cap.saturating_sub(busy.get(i).copied().unwrap_or(cap));
            if common_cap == 0 { common_cap = cap; }
            else if common_cap != cap || spare[i] != peak { equal = false; }
            peer_bits |= siblings.get(i).copied().unwrap_or(0) & !(1 << i);
            peak = peak.max(spare[i]);
        }
    }
    let mut shared = 0u32;
    let mut weights = [0u32; PERCPU_SLOTS];
    let mut sum = 0u64;
    let mut picked = 0u32;
    if equal && peak != 0 {
        if mode == Mode::Saver || limit == 1 || peer_bits & candidates == 0 {
            return equal_plan(candidates, work, limit, mode);
        }
        // 等权候选按编号选独立核。与已选核冲突的位以后也不会变独立，
        // 因此只需走一遍；双向检查也覆盖单向或不传递的补充拓扑。
        let mut pending = candidates;
        while pending != 0 && (picked.count_ones() as usize) < limit {
            let i = pending.trailing_zeros() as usize;
            pending &= pending - 1;
            let row = siblings.get(i).copied().unwrap_or(0);
            if shared & (1 << i) != 0 || row & picked != 0 { continue; }
            shared |= row;
            picked |= 1 << i;
        }
        if mode == Mode::Balanced || picked.count_ones() as usize == limit || picked == candidates {
            return equal_plan(picked, work, limit, mode);
        }
        // Burst 用剩余同胞补足名额；保留折半、最小一单位和后续最小粒度裁剪。
        let independent = picked;
        let mut extra = candidates & !independent;
        while extra != 0 && (picked.count_ones() as usize) < limit {
            picked |= 1 << extra.trailing_zeros();
            extra &= extra - 1;
        }
        let mut chosen = picked;
        while chosen != 0 {
            let i = chosen.trailing_zeros() as usize;
            chosen &= chosen - 1;
            weights[i] = if independent & (1 << i) != 0 { peak } else { (peak / 2).max(1) };
            sum += u64::from(weights[i]);
        }
        candidates = 0;
    } else if peak != 0 && mode != Mode::Saver && limit >= 8 && candidates.count_ones() >= 8 {
        // 大批次异构：余量、容量、编号在本批中不变。独立候选只会因同胞
        // 被选而降级，不能再升级。按静态优先级扫一遍，冲突项留给 Burst。
        let mut order = [0u8; PERCPU_SLOTS];
        let mut n = 0;
        while candidates != 0 {
            let i = candidates.trailing_zeros() as usize;
            candidates &= candidates - 1;
            if spare[i] == 0 || (mode == Mode::Balanced && spare[i] * 4 < peak) { continue; }
            order[n] = i as u8;
            n += 1;
        }
        order[..n].sort_unstable_by_key(|&id| {
            let i = id as usize;
            (1024 - spare[i], 1024 - capacity[i].min(1024), id)
        });
        let mut deferred = 0usize;
        let mut count = 0usize;
        for k in 0..n {
            let i = order[k] as usize;
            let row = siblings.get(i).copied().unwrap_or(0);
            if shared & (1 << i) != 0 || row & picked != 0 {
                // 写回游标不超过当前读游标，保持原有优先级。
                order[deferred] = i as u8;
                deferred += 1;
                continue;
            }
            picked |= 1 << i;
            shared |= row;
            weights[i] = spare[i];
            sum += u64::from(spare[i]);
            count += 1;
            if count == limit { break; }
        }
        if mode == Mode::Burst {
            for &id in order[..deferred].iter().take(limit - count) {
                let i = id as usize;
                picked |= 1 << i;
                weights[i] = (spare[i] / 2).max(1);
                sum += u64::from(weights[i]);
            }
        }
    }
    while candidates != 0 && (picked.count_ones() as usize) < limit {
        let mut best = None;
        let mut bits = candidates;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            let cap = capacity[i].min(1024);
            let sibling =
                shared & (1 << i) != 0 || siblings.get(i).copied().unwrap_or(0) & picked != 0;
            if mode == Mode::Balanced && (sibling || spare[i] * 4 < peak) {
                continue;
            }
            // 容量全部占满时也要给出一个可进展的目标，但不向一组满载核广播。
            if (peak != 0 || picked != 0) && spare[i] == 0 {
                continue;
            }
            let rank = match mode {
                // 省电始终单发。轻载优先小核；全员拥挤时，以最大剩余量
                // 缩短排队，等余量才选小核。无余量时已知负载优先于缺测。
                Mode::Saver if peak == 0 => (i < busy.len(), cap, 0),
                Mode::Saver if spare[i] * 2 >= cap => (true, 1024 - cap, spare[i]),
                Mode::Saver => (false, spare[i], 1024 - cap),
                _ => (!sibling, spare[i], cap),
            };
            if best.is_none_or(|(key, _)| rank > key) {
                best = Some((rank, i));
            }
        }
        let Some(((independent, _, _), i)) = best else {
            break;
        };
        let bit = 1u32 << i;
        candidates &= !bit;
        picked |= bit;
        shared |= siblings.get(i).copied().unwrap_or(0);
        // SMT 折半为保守默认权重，并非将逻辑核数量当成物理吞吐倍数。
        let weight = if independent || mode == Mode::Saver {
            spare[i]
        } else {
            spare[i] / 2
        };
        weights[i] = weight.max(1);
        sum += u64::from(weights[i]);
        if mode == Mode::Saver {
            break;
        }
    }
    if sum == 0 {
        return out;
    }
    out.mask = CpuMask::from_u32(picked);
    // 异构候选经筛选或 SMT 折扣后也可能等权，复用同一边界算法。
    let first = weights[picked.trailing_zeros() as usize];
    if weights.iter().all(|&w| w == 0 || w == first) {
        return equal_plan(picked, work, limit, mode);
    }
    partition(&mut out, &weights, work, grain, sum);
    if mode == Mode::Balanced && out.mask.count() > 1 {
        compact_tail(&mut out, &weights, work, grain);
    }
    out
}

/// 以初次分片的最晚完成时间为硬上限。每个已选核在此时至少能做 grain 行，
/// 因此只要剩余总容量够，就能删去最慢者而不拉长尾部。等速保留低编号核。
fn compact_tail(out: &mut Plan, weights: &[u32; PERCPU_SLOTS], work: u32, grain: u32) {
    let mut bits = out.mask_u32();
    let (mut rows, mut speed) = (0u64, 1u64);
    let (mut total, mut smallest) = (0u64, u64::MAX);
    let mut order = [0u8; PERCPU_SLOTS];
    let mut n = 0;
    while bits != 0 {
        let i = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        let len = out.range(i).len() as u64;
        let w = u64::from(weights[i]);
        if len * speed > rows * w { rows = len; speed = w; }
        total += w;
        smallest = smallest.min(w);
        order[n] = i as u8;
        n += 1;
    }
    // 只排序已选核，不按总工作量循环。计算上界 32 × u32::MAX × 1024。
    // 去掉最慢核得到任意少一核集合的算力上界。连续行都不够时，逐核
    // 向下取整只会更少。相等时仍可能恰好装下，必须走完整整数检查。
    if rows * (total - smallest) < u64::from(work) * speed { return; }
    order[..n].sort_unstable_by_key(|&i| (core::cmp::Reverse(weights[i as usize]), i));
    let (mut mask, mut capacity, mut sum) = (0u32, 0u64, 0u64);
    for &id in &order[..n] {
        let i = id as usize;
        let w = u64::from(weights[i]);
        mask |= 1 << i;
        sum += w;
        capacity += rows * w / speed;
        if capacity >= u64::from(work) { break; }
    }
    if Some(mask) != out.mask.to_u32() {
        out.mask = CpuMask::from_u32(mask);
        out.ends.fill(0);
        partition(out, weights, work, grain, sum);
    }
}

/// 在已选核的静态余量模型下最小化最晚完成时间。行是不可分的，
/// 用交叉乘法精确比较“行数 / 权重”，不在 no_std 中引入浮点。
fn partition(out: &mut Plan, weights: &[u32; PERCPU_SLOTS], work: u32, grain: u32, mut sum: u64) {
    let mut left = u64::from(work);
    let g = u64::from(grain);
    let mut live = out.mask_u32();
    // 如果其它核在最慢核跑完最小片前就能完成整批，该慢核只会增加唤醒。
    // 移除它后重新比较；即使工作量接近 u32::MAX，乘积也不超过 2^42。
    while live.count_ones() > 1 {
        let slow = (0..PERCPU_SLOTS)
            .filter(|&i| live & (1 << i) != 0)
            .min_by_key(|&i| weights[i])
            .unwrap();
        let speed = u64::from(weights[slow]);
        if g * sum <= left * speed {
            break;
        }
        let others = live & !(1 << slow);
        let mut done = 0u64;
        let mut bits = others;
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            done += g * u64::from(weights[i]) / speed;
        }
        if done < left {
            break;
        }
        live = others;
        sum -= speed;
    }
    out.mask = CpuMask::from_u32(live);
    // 仅把比例份额不足的核固定在 grain，而非给每个核先加相同的偏置。
    // 固定慢核后剩余的单位算力可分配行数只会减少。
    // 按权重升序处理，份额不足的最慢核一定先遇到；每次固定后其余份额
    // 只会更不足，无需每轮重新搜索最小核。权重相同时低编号先出，与旧判序一致。
    let mut order = [0u8; PERCPU_SLOTS];
    let mut n = 0;
    let mut bits = live;
    while bits != 0 {
        order[n] = bits.trailing_zeros() as u8;
        n += 1;
        bits &= bits - 1;
    }
    order[..n].sort_unstable_by_key(|&i| weights[i as usize]);
    let mut active = live;
    for &id in &order[..n] {
        if active.count_ones() <= 1 { break; }
        let i = id as usize;
        let speed = u64::from(weights[i]);
        if left * speed >= g * sum { break; }
        out.ends[i] = grain;
        left -= g;
        sum -= speed;
        active &= !(1 << i);
    }
    let mut remainder = left;
    let mut bits = active;
    while bits != 0 {
        let i = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        let rows = left * u64::from(weights[i]) / sum;
        out.ends[i] = rows as u32;
        remainder -= rows;
    }
    // 向下取整只剩不到一个核数的余量。每次选择下一行完成最早的核。
    // 余量 ≤ 活跃核数 - 1，每行线性扫描，总比较次数上界 32×31；对 no_std
    // 内核这是可接受的常数，不值得为此引入堆或排序。
    debug_assert!(active != 0, "partition must keep at least one active cpu");
    for _ in 0..remainder {
        let mut best = active.trailing_zeros() as usize;
        let mut bits = active & (active - 1);
        while bits != 0 {
            let i = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            if (u64::from(out.ends[i]) + 1) * u64::from(weights[best])
                < (u64::from(out.ends[best]) + 1) * u64::from(weights[i])
            {
                best = i;
            }
        }
        out.ends[best] += 1;
    }
    let mut prefix = 0;
    for end in &mut out.ends {
        prefix += *end;
        *end = prefix;
    }
    debug_assert_eq!(prefix, work);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peer_pressure_stays_between_busy_and_capacity_minus_one() {
        // 契约：peer 有压力时，返回值 ≥ busy（只会更忙，不会凭空变闲）且
        // ≤ capacity-1（至少扣 1 单位，保证 plan() 不会把它当满余量核）。
        // peer 无压力或 busy ≥ capacity 时原样返回。穷举 cap/busy/peer duty。
        for cap in [1u32, 2, 7, 256, 1024] {
            for busy in 0..=cap {
                for peer_duty in 0..=1024u32 {
                    let duty = [peer_duty; 32];
                    let got = with_peer_pressure(0, cap, busy, 1 << 5, &duty);
                    if busy >= cap || peer_duty == 0 {
                        assert_eq!(got, busy, "cap={cap} busy={busy} duty={peer_duty}: must be identity");
                    } else {
                        assert!(got >= busy && got < cap,
                            "cap={cap} busy={busy} duty={peer_duty}: got {got} outside [busy, cap)");
                    }
                }
            }
        }
        // 自身位不算 peer；peers 为空或只含自身时原样返回。
        for cap in [1u32, 64, 1024] {
            for busy in 0..cap {
                let duty = [1024; 32];
                assert_eq!(with_peer_pressure(3, cap, busy, 0, &duty), busy);
                assert_eq!(with_peer_pressure(3, cap, busy, 1 << 3, &duty), busy);
            }
        }
    }

    #[test]
    fn contention_charges_only_remaining_capacity_and_ignores_self() {
        let mut duty = [0; 32];
        duty[31] = 1024;
        assert_eq!(with_peer_pressure(31, 1024, 128, u32::MAX, &duty), 128);
        assert_eq!(with_peer_pressure(0, 1024, 128, 1 << 31, &duty), 576);
        duty[1] = 1024;
        duty[2] = u32::MAX;
        assert_eq!(with_peer_pressure(0, 1024, 128, u32::MAX, &duty), 800);
        assert_eq!(with_peer_pressure(0, 512, 511, u32::MAX, &duty), 511);
        assert_eq!(with_peer_pressure(0, 256, 300, u32::MAX, &duty), 300);
        assert_eq!(with_peer_pressure(0, 256, 0, u32::MAX, &[]), 0);
        assert_eq!(with_peer_pressure(32, 256, 1, u32::MAX, &duty), 1);
        for cap in [1, 64, 300, 1024, u32::MAX] {
            let mut previous = 0;
            for peer in 0..=1024 {
                let charge = with_peer_pressure(0, cap, 0, 2, &[0, peer]);
                assert!(charge >= previous && charge < cap);
                previous = charge;
            }
        }
    }

    #[test]
    fn a_minimum_shard_must_not_make_a_batch_slower_than_one_worker() {
        for mode in [Mode::Balanced, Mode::Burst] {
            let p = plan(&CpuMask::from_u32(3), &[256, 1024], &[0; 2], &[], 24, 8, 2, mode);
            assert_eq!(p.mask_u32(), 2, "8/256 > 24/1024: slow worker must remain asleep");
            assert_eq!(p.range(1), 0..24);
            let p = plan(&CpuMask::from_u32(3), &[256, 1024], &[0; 2], &[], 100, 8, 2, mode);
            assert_eq!(p.range(0), 0..20);
            assert_eq!(p.range(1), 20..100);
        }
    }

    #[test]
    fn minimum_shard_cut_obeys_original_sparse_rule() {
        let ids = [0usize, 1, 9, 17, 31];
        for pattern in 0..1024u32 {
            let mut mask = 0;
            let mut speeds = [0u32; 32];
            for (j, &i) in ids.iter().enumerate() {
                let speed: u32 = [0, 1, 2, 4][((pattern >> (j * 2)) & 3) as usize];
                speeds[i] = speed;
                mask |= u32::from(speed != 0) << i;
            }
            // plan() 对空候选集早已短路；partition 只在非空集合下被调用。
            if mask == 0 { continue; }
            for grain in [1u32, 3, 64] {
                for rows in [1u32, 5, 31, 1000] {
                    // 调用方保证 grain ≤ work；越界输入不在 partition 契约内。
                    if grain > rows { continue; }
                    // 参考模型完整复现旧的两阶段判序（均为低编号优先）。
                    let mut plan = Plan { mask: CpuMask::from_u32(mask), ends: [0; 32] };
                    let mut full_sum: u64 = 0;
                    for &i in &ids { if mask & (1<<i) != 0 { full_sum += u64::from(speeds[i]); } }
                    let mut sum = full_sum;
                    let mut left: u64 = u64::from(rows);
                    let g = u64::from(grain);
                    let mut active = mask;
                    // 第一阶段：剔除在最慢核跑完最小片前就能收工的累赘核。
                    let mut live = mask;
                    while live.count_ones() > 1 {
                        let slow = ids.iter().copied().filter(|&i| live & (1<<i) != 0)
                            .min_by_key(|&i| speeds[i]).unwrap();
                        let speed = u64::from(speeds[slow]);
                        if g * sum <= left * speed { break; }
                        let others = live & !(1 << slow);
                        let mut done: u64 = 0;
                        for &i in &ids { if others & (1<<i) != 0 { done += g * u64::from(speeds[i]) / speed; } }
                        if done < left { break; }
                        live = others;
                        sum -= speed;
                    }
                    // 第二阶段：把比例份额不足 grain 的核固定在 grain。
                    let mut active = live;
                    let mut pinned = [false; 32];
                    let mut pinned_sum: u64 = 0;
                    while active.count_ones() > 1 {
                        let slow = ids.iter().copied().filter(|&i| active & (1<<i) != 0)
                            .min_by_key(|&i| speeds[i]).unwrap();
                        if left * u64::from(speeds[slow]) >= g * sum { break; }
                        pinned[slow] = true;
                        pinned_sum += g;
                        left -= g;
                        sum -= u64::from(speeds[slow]);
                        active &= !(1 << slow);
                    }
                    partition(&mut plan, &speeds, rows, grain, full_sum);
                    assert_eq!(plan.mask_u32(), live, "phase-1 mask: pattern={pattern} grain={grain} rows={rows}");
                    let mut total: u64 = 0;
                    let mut previous: u32 = 0;
                    for &i in &ids {
                        let end = plan.ends[i];
                        assert!(end >= previous, "ends must be monotonic: pattern={pattern} grain={grain} rows={rows}");
                        previous = end;
                        let shard = end - total as u32;
                        if live & (1<<i) == 0 {
                            assert_eq!(shard, 0, "dropped cpu must get no shard: pattern={pattern} grain={grain} rows={rows} cpu={i}");
                        } else if pinned[i] {
                            assert_eq!(shard, grain, "pinned shard: pattern={pattern} grain={grain} rows={rows} cpu={i}");
                        } else {
                            assert!(shard > 0, "unpinned shard must be non-empty: pattern={pattern} grain={grain} rows={rows} cpu={i}");
                        }
                        total += u64::from(shard);
                    }
                    assert_eq!(total, u64::from(rows), "shards must cover work exactly");
                    assert_eq!(pinned_sum, u64::from(rows) - left);
                }
            }
        }
    }

    #[test]
    fn saver_on_equal_weight_picks_lowest_id_via_fast_path() {
        // 等权（cap 与 spare 都相同）走 equal_plan 快速路径，Saver keep=1。
        // 所有核等价，契约是选最低编号。随机稀疏掩码覆盖 CPU31 最高位。
        let mut seed = 0x5A5A_5A5Au32;
        let mut next = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for case in 0..1024 {
            let mask = (next() | 1) | if case % 4 == 0 { 1 << 31 } else { 0 };
            for cap in [256u32, 1024] {
                for busy_v in [0u32, cap / 3] {
                    let caps = [cap; 32];
                    let busy = [busy_v; 32];
                    for work in [1u32, 100, u32::MAX] {
                        let p = plan(&CpuMask::from_u32(mask), &caps, &busy, &[], work, 1, 32, Mode::Saver);
                        let lowest = mask.trailing_zeros();
                        assert_eq!(p.mask_u32(), 1 << lowest,
                            "case={case} cap={cap} busy={busy_v} work={work}: equal saver must pick lowest id");
                        assert_eq!(p.range(lowest as usize), 0..work);
                    }
                }
            }
        }
    }

    #[test]
    fn saver_follows_documented_three_tier_rule() {
        // 把文档的三级规则直接翻译成代码，与实现独立：
        //   全忙(peak==0)：有负载数据优先，同则高容量；
        //   轻载(spare≥cap/2)：小容量优先，同则大余量；
        //   拥挤(spare<cap/2)：大余量优先，同则小容量。
        // Saver 恒单工作者；输出必为规则选出的那个核。
        let ids = [0usize, 3, 11, 19, 27, 31];
        let mut seed = 0xC0FF_EEu32;
        let mut next = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        for case in 0..2048 {
            let mut mask = 0u32;
            let mut caps = [0u32; 32];
            let mut busy = [0u32; 32];
            for (k, &i) in ids.iter().enumerate() {
                if case & (1 << k) != 0 {
                    mask |= 1 << i;
                    caps[i] = [128, 256, 512, 1024][(next() % 4) as usize];
                    busy[i] = next() % (caps[i] + 1);
                }
            }
            if mask == 0 { continue; }
            for work in [1u32, 7, 100, u32::MAX] {
                let p = plan(&CpuMask::from_u32(mask), &caps, &busy, &[], work, 1, 32, Mode::Saver);
                // 候选：cap>0 且 spare 可算
                let cands: Vec<usize> = ids.iter().copied()
                    .filter(|&i| mask & (1 << i) != 0 && caps[i] > 0).collect();
                let spare = |i: usize| caps[i].saturating_sub(busy[i]);
                let peak = cands.iter().map(|&i| spare(i)).max().unwrap_or(0);
                // 独立按文档规则排序
                let mut ranked: Vec<(usize, (bool, u32, u32))> = cands.iter().map(|&i| {
                    let sp = spare(i);
                    let key = if peak == 0 {
                        (i < busy.len(), caps[i], 0)
                    } else if sp * 2 >= caps[i] {
                        (true, 1024 - caps[i], sp)
                    } else {
                        (false, sp, 1024 - caps[i])
                    };
                    (i, key)
                }).collect();
                ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                let want = ranked[0].0;
                assert_eq!(p.mask_u32(), 1 << want,
                    "case={case} work={work}: saver picked {:032b}, rule says cpu {want}", p.mask_u32());
                assert_eq!(p.range(want), 0..work, "saver must give all work to the one worker");
                // 其余核分片为 0
                for &i in &ids {
                    if i != want { assert_eq!(p.range(i), 0..0); }
                }
            }
        }
    }

    #[test]
    fn burst_dominates_balanced_in_workers_and_finish_time() {
        // 不依赖 Burst 内部判序：只用 plan() 对不同 mode 的独立调用。
        // ① Burst 核集 ⊇ Balanced 核集（无尾部裁剪，至少选 Balanced 选的）；
        // ② Burst 完成时间 ≤ Balanced（多核不会更慢）。
        // 含 SMT 拓扑：同胞关系由 siblings 传入，Burst 允许补同胞。
        let ids = [0usize, 5, 17, 23, 31];
        let mut seed = 0xBEEF_1234u32;
        let mut next = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let finish = |p: &Plan, caps: &[u32; 32], busy: &[u32; 32]| -> (u64, u64) {
            let mut worst = (0u64, 1u64);
            for &i in &ids {
                if p.mask_u32() & (1 << i) == 0 { continue; }
                let len = p.range(i).len() as u64;
                let w = u64::from(caps[i].saturating_sub(busy[i]).max(1));
                if len * worst.1 > worst.0 * w { worst = (len, w); }
            }
            worst
        };
        for case in 0..1024 {
            let mut mask = 0u32;
            let mut caps = [0u32; 32];
            let mut busy = [0u32; 32];
            let mut peers = [0u32; 32];
            for (k, &i) in ids.iter().enumerate() {
                if case & (1 << k) != 0 {
                    mask |= 1 << i;
                    caps[i] = [256, 512, 1024][(next() % 3) as usize];
                    busy[i] = next() % (caps[i] + 1);
                }
            }
            if mask == 0 { continue; }
            // 随机单向同胞边（plan 内部按双向处理）
            for &a in &ids {
                for &b in &ids {
                    if a != b && mask & (1 << a) != 0 && mask & (1 << b) != 0 && next() % 3 == 0 {
                        peers[a] |= 1 << b;
                    }
                }
            }
            for work in [1u32, 33, 1000] {
                for limit in [1usize, 2, 32] {
                    let bal = plan(&CpuMask::from_u32(mask), &caps, &busy, &peers, work, 1, limit, Mode::Balanced);
                    let bur = plan(&CpuMask::from_u32(mask), &caps, &busy, &peers, work, 1, limit, Mode::Burst);
                    assert_eq!(bal.mask_u32() & !bur.mask_u32(), 0,
                        "case={case} work={work} limit={limit}: Balanced {:032b} not subset of Burst {:032b}",
                        bal.mask_u32(), bur.mask_u32());
                    let (tb, tu) = (finish(&bal, &caps, &busy), finish(&bur, &caps, &busy));
                    assert!(tu.0 * tb.1 <= tb.0 * tu.1,
                        "case={case} work={work} limit={limit}: Burst finish {} slower than Balanced {}",
                        tu.0 * tb.1, tb.0 * tu.1);
                }
            }
        }
    }

    #[test]
    fn balanced_plan_is_minimal_worker_optimal_by_exhaustive_search() {
        // 自洽性检查：Balanced 输出的核集，去掉任意一个核后重新 plan，最长分片
        // 不会变短；再加上任意一个被排除的核，最长分片不会变短但核数增加。
        // 不依赖"最长分片怎么算"的外部公式，只用 plan() 对不同 allowed 的独立调用。
        let ids = [0usize, 7, 19, 31];
        let mut seed = 0xDEAD_BEEFu32;
        let mut next = move || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        // "最晚完成"按时间 len/weight 比较，不是按行数。行数相同时高权重核
        // 完成得更快；用行数代替时间会得出相反结论。
        let finish_time = |p: &Plan, caps: &[u32; 32], busy: &[u32; 32]| -> (u64, u64) {
            let mut worst = (0u64, 1u64);
            for &i in &ids {
                if p.mask_u32() & (1 << i) == 0 { continue; }
                let len = p.range(i).len() as u64;
                let w = u64::from(caps[i].saturating_sub(busy[i]).max(1));
                // len/w > worst.0/worst.1  ⟺  len*worst.1 > worst.0*w
                if len * worst.1 > worst.0 * w { worst = (len, w); }
            }
            worst
        };
        let slower = |a: (u64, u64), b: (u64, u64)| -> bool { a.0 * b.1 > b.0 * a.1 };
        let faster = |a: (u64, u64), b: (u64, u64)| -> bool { a.0 * b.1 < b.0 * a.1 };
        for case in 0..512 {
            let mut present = [false; 4];
            let mut caps = [0u32; 32];
            let mut busy = [0u32; 32];
            for (k, &i) in ids.iter().enumerate() {
                if case & (1 << k) != 0 {
                    present[k] = true;
                    caps[i] = [256, 512, 768, 1024][(next() % 4) as usize];
                    busy[i] = next() % caps[i].max(1);
                }
            }
            let allowed = ids.iter().zip(present).filter(|(_, p)| *p).fold(0u32, |m, (&i, _)| m | (1 << i));
            if allowed == 0 { continue; }
            for work in [3u32, 17, 100, 1000] {
                let full = plan(&CpuMask::from_u32(allowed), &caps, &busy, &[], work, 1, 32, Mode::Balanced);
                let base = finish_time(&full, &caps, &busy);
                let n = full.mask_u32().count_ones();
                // 去掉任意一个已选核：最长分片不变短（允许相等，因为 grain/取整可能让
                // 少一核恰好同时间——但那时 n 应该已经更少，所以要求严格变长或核数已为 1）。
                let mut dropped = full.mask_u32();
                while dropped != 0 {
                    let i = dropped.trailing_zeros() as usize;
                    dropped &= dropped - 1;
                    let sub = plan(&CpuMask::from_u32(full.mask_u32() & !(1 << i)), &caps, &busy, &[], work, 1, 32, Mode::Balanced);
                    if n > 1 {
                        let t = finish_time(&sub, &caps, &busy);
                        assert!(!faster(t, base),
                            "case={case} work={work}: dropping cpu {i} shortened finish time");
                    }
                }
                // 加回任意一个被排除的候选核：最长分片不变长（否则说明 plan 漏选了）。
                let mut missing = allowed & !full.mask_u32();
                while missing != 0 {
                    let i = missing.trailing_zeros() as usize;
                    missing &= missing - 1;
                    if caps[i].saturating_sub(busy[i]) == 0 { continue; }
                    let sup = plan(&CpuMask::from_u32(full.mask_u32() | (1 << i)), &caps, &busy, &[], work, 1, 32, Mode::Balanced);
                    let t = finish_time(&sup, &caps, &busy);
                    assert!(!slower(t, base),
                        "case={case} work={work}: adding cpu {i} lengthened finish time");
                }
                // 核数契约：Balanced 在所有"最长分片 == base"的子集中取最少核。
                // 枚举全部子集，找最长分片 < base 的——不存在；找 == base 且核数更少的——不存在。
                if n > 1 {
                    for sub_mask in 1u32..(1u32 << 4) {
                        let m = ids.iter().enumerate().fold(0u32, |a, (k, &i)|
                            if sub_mask & (1 << k) != 0 && allowed & (1 << i) != 0 { a | (1 << i) } else { a });
                        if m == 0 || m == full.mask_u32() { continue; }
                        let q = plan(&CpuMask::from_u32(m), &caps, &busy, &[], work, 1, 32, Mode::Balanced);
                        let (t, c) = (finish_time(&q, &caps, &busy), q.mask_u32().count_ones());
                        assert!(!(!slower(t, base) && c < n),
                            "case={case} work={work}: subset {:032b} (n={c}) matches finish time with fewer workers (plan n={n})",
                            m);
                    }
                }
            }
        }
    }

    #[test]
    fn partition_satisfies_contract_invariants() {
        // 不依赖参考模型：只检查 partition 的契约性质。随机输入覆盖稀疏位、
        // 等权、极端权重比、grain 接近 work、u32::MAX 边界。
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            seed ^= seed << 13; seed ^= seed >> 7; seed ^= seed << 17; seed
        };
        for case in 0..4096 {
            let mask = if case % 8 == 0 { u32::MAX } else { (next() as u32) | 1 };
            // 权重是 spare capacity，契约上 ≤ 1024；u32::MAX 会让 g*sum 溢 u64，
            // 那是生产路径不会构造的输入。
            let weights: [u32; 32] = core::array::from_fn(|i| {
                if mask & (1 << i) == 0 { 0 } else { [1, 1, 2, 7, 256, 1024][(next() % 6) as usize] }
            });
            let work = [1u32, 2, 33, 1000, 1 << 20, u32::MAX][(next() % 6) as usize];
            let grain = [1u32, 3, work / 2, work][(next() % 4) as usize].clamp(1, work);
            let sum: u64 = weights.iter().map(|&w| u64::from(w)).sum();
            let mut p = Plan { mask: CpuMask::from_u32(mask), ends: [0; 32] };
            partition(&mut p, &weights, work, grain, sum);

            // ① 子集 + ② 非空
            assert!(p.mask_u32() & !mask == 0, "case={case}: output must be a subset of input");
            assert!(p.mask_u32() != 0, "case={case}: must keep at least one cpu");

            // ③ 单调 + ④ 非负分片
            let mut prev = 0u32;
            let mut total: u64 = 0;
            let mut shards = [0u32; 32];
            for i in 0..32 {
                assert!(p.ends[i] >= prev, "case={case}: ends must be monotonic at cpu={i}");
                shards[i] = p.ends[i] - prev;
                prev = p.ends[i];
                total += u64::from(shards[i]);
                if p.mask_u32() & (1 << i) == 0 {
                    assert_eq!(shards[i], 0, "case={case}: dropped cpu {i} must have zero shard");
                }
            }
            // ⑤ 覆盖
            assert_eq!(total, u64::from(work), "case={case}: shards must cover work exactly");

            // ⑥ 活跃核至少一行；grain 不超过 work 时活跃核至少 grain
            //    （唯一例外：partition 第一阶段可能剔除核，但留下的核仍须满足）
            let live = p.mask_u32().count_ones();
            for i in 0..32 {
                if p.mask_u32() & (1 << i) != 0 {
                    assert!(shards[i] >= 1, "case={case}: active cpu {i} must have at least one row");
                    if live > 1 {
                        assert!(shards[i] >= grain || u64::from(grain) * u64::from(live) > u64::from(work),
                            "case={case}: active cpu {i} shard {} < grain {grain}", shards[i]);
                    }
                }
            }

            // ⑦ 比例误差：固定在 grain 的慢核会让剩余核多承担工作，总偏差
            //    上界为 grain×live。这是宽松但可证明的契约级约束，不依赖
            //    哪些核被固定。
            if live > 1 && u64::from(grain) * u64::from(live) <= u64::from(work) {
                let tolerance = u64::from(grain) * u64::from(live) + u64::from(live);
                for i in 0..32 {
                    if p.mask_u32() & (1 << i) == 0 { continue; }
                    let ideal = u64::from(work) * u64::from(weights[i]) / sum;
                    let got = u64::from(shards[i]);
                    let drift = ideal.abs_diff(got);
                    assert!(drift <= tolerance,
                        "case={case}: cpu {i} shard {got} drifts {drift} from ideal {ideal} (tol {tolerance})");
                }
            }
        }
    }

    #[test]
    fn remainder_round_robin_obeys_earliest_finish_order() {
        // 直接构造已过两阶段裁剪的状态，专测余量行的分配判序。
        let ids = [0usize, 5, 9, 22, 31];
        for pattern in 0..1024u32 {
            let mut mask = 0;
            let mut speeds = [0u32; 32];
            for (j, &i) in ids.iter().enumerate() {
                let speed: u32 = [0, 1, 3, 7][((pattern >> (j * 2)) & 3) as usize];
                speeds[i] = speed;
                mask |= u32::from(speed != 0) << i;
            }
            if mask == 0 || mask.count_ones() < 2 { continue; }
            for rows in [2u32, 7, 50, 1000] {
                let full: u64 = ids.iter().filter(|&&i| mask & (1<<i) != 0).map(|&i| u64::from(speeds[i])).sum();
                let mut plan = Plan { mask: CpuMask::from_u32(mask), ends: [0; 32] };
                partition(&mut plan, &speeds, rows, 1, full);
                // 参考模型第一阶段：grain=1 下仍可能剔除"其他核做完之前它一行都跑不完"的累赘核。
                let (mut live, mut sum, mut left) = (mask, full, u64::from(rows));
                while live.count_ones() > 1 {
                    let slow = ids.iter().copied().filter(|&i| live & (1<<i) != 0).min_by_key(|&i| speeds[i]).unwrap();
                    let speed = u64::from(speeds[slow]);
                    if sum <= left * speed { break; }
                    let others = live & !(1 << slow);
                    let done: u64 = ids.iter().filter(|&&i| others & (1<<i) != 0).map(|&i| u64::from(speeds[i]) / speed).sum();
                    if done < left { break; }
                    live = others;
                    sum -= speed;
                }
                assert_eq!(plan.mask_u32(), live, "phase-1 mask: pattern={pattern} rows={rows}");
                // 参考模型第二阶段（grain=1 时比例为 0 的核不存在，不会固定）+ 余量轮转：
                // 每次选"下一行完成最早"的核，平局低编号。
                let mut got = [0u32; 32];
                for &i in &ids { if live & (1<<i) != 0 { got[i] = (u64::from(rows) * u64::from(speeds[i]) / sum) as u32; } }
                let mut placed: u64 = got.iter().map(|&v| u64::from(v)).sum();
                while placed < u64::from(rows) {
                    let mut best = ids.iter().copied().filter(|&i| live & (1<<i) != 0).next().unwrap();
                    for &i in &ids {
                        if live & (1<<i) == 0 { continue; }
                        if (u64::from(got[i]) + 1) * u64::from(speeds[best])
                            < (u64::from(got[best]) + 1) * u64::from(speeds[i]) { best = i; }
                    }
                    got[best] += 1;
                    placed += 1;
                }
                let mut prefix = 0u32;
                for &i in &ids {
                    if live & (1<<i) == 0 { assert_eq!(plan.ends[i], prefix); continue; }
                    prefix += got[i];
                    assert_eq!(plan.ends[i], prefix, "pattern={pattern} rows={rows} cpu={i}");
                }
                assert_eq!(prefix, rows);
            }
        }
    }

    #[test]
    fn tail_bound_keeps_exact_integer_cut_and_sparse_extremes() {
        let mut speeds = [0; 32];
        speeds[0] = 1;
        speeds[17] = 2;
        speeds[31] = 3;
        let all = 1 | (1 << 17) | (1 << 31);
        let run = |rows| plan(&CpuMask::from_u32(all), &speeds, &[0;32], &[], rows, 1, 32, Mode::Balanced);
        // 各核按 1:2:3 分配。五行只需后两核，六行一个也不能少。
        // 直接构造 1+1+3 的初始分片，绕过 partition 的提前剪枝，
        // 确认上界等于 5 时 compact_tail 确实会继续缩减。
        let mut exact = Plan { mask: CpuMask::from_u32(all), ends: [1; 32] };
        exact.ends[17..31].fill(2);
        exact.ends[31] = 5;
        compact_tail(&mut exact, &speeds, 5, 1);
        assert_eq!(exact.mask_u32(), all & !1);
        assert_eq!(exact.range(17), 0..2);
        assert_eq!(exact.range(31), 2..5);
        assert_eq!(run(5).mask_u32(), all & !1);
        assert_eq!(run(6).mask_u32(), all);
        let p = run(u32::MAX);
        assert_eq!(p.mask_u32(), all);
        assert_eq!(p.range(31).end, u32::MAX);
        assert_eq!(p.range(0).end, p.range(17).start);
        assert_eq!(p.range(17).end, p.range(31).start);
    }

    #[test]
    fn weighted_dispatch_matches_original_greedy_ranges() {
        let mut seed = 0x1234abcdu32;
        let mut next = || { seed ^= seed << 13; seed ^= seed >> 17; seed ^= seed << 5; seed };
        let mut fingerprint = 0u64;
        for n in 0..8192 {
            let mask = if n % 4 == 0 { u32::MAX } else { next() };
            let caps: [u32; 32] = core::array::from_fn(|_| [0, 256, 512, 768, 1024][next() as usize % 5]);
            let busy: [u32; 32] = core::array::from_fn(|_| next() % 960);
            let peers: [u32; 32] = core::array::from_fn(|_| if n % 2 == 0 { 0 } else { next() & next() });
            let limit = (next() % 32 + 1) as usize;
            let work = if n % 5 == 0 { u32::MAX } else { next() % 4096 + 1 };
            let grain = next() % 128;
            for mode in [Mode::Saver, Mode::Balanced, Mode::Burst] {
                let p = plan(&CpuMask::from_u32(mask), &caps, &busy, &peers, work, grain, limit, mode);
                for v in core::iter::once(p.mask_u32()).chain(p.ends) {
                    fingerprint = fingerprint.wrapping_mul(65599).wrapping_add(u64::from(v));
                }
            }
        }
        assert_eq!(fingerprint, 9_024_818_388_916_265_727, "greedy plan baseline");
    }

    #[test]
    fn equal_smt_matches_greedy_selection_and_partitions() {
        // 任意方向描述的边、非传递拓扑、稀疏极值槽，保留原逐轮选核为独立对照。
        let ids = [0usize, 5, 17, 31];
        let allowed = ids.iter().fold(0, |m, &i| m | (1 << i));
        for graph in 0..4096u32 {
            let mut peers = [0u32; 32];
            let mut bit = 0;
            for &i in &ids {
                for &j in &ids {
                    if i == j { continue; }
                    if graph & (1 << bit) != 0 { peers[i] |= 1 << j; }
                    bit += 1;
                }
            }
            for mode in [Mode::Burst, Mode::Balanced, Mode::Saver] {
                for limit in 1..=4 {
                    let mut selected = 0u32;
                    let mut weights = [0u32; 32];
                    for _ in 0..limit {
                        let free = |i: usize| ids.iter().all(|&j| selected & (1 << j) == 0
                            || (peers[i] & (1 << j) == 0 && peers[j] & (1 << i) == 0));
                        let mut rest = ids.iter().copied().filter(|&i| selected & (1 << i) == 0);
                        let independent = rest.clone().find(|&i| free(i));
                        let Some(i) = independent.or_else(|| if mode == Mode::Burst { rest.next() } else { None }) else { break };
                        weights[i] = if independent.is_some() { 2 } else { 1 };
                        selected |= 1 << i;
                        if mode == Mode::Saver { break; }
                    }
                    let got = plan(&CpuMask::from_u32(allowed), &[768;32], &[128;32], &peers, 840, 1, limit, mode);
                    assert_eq!(got.mask_u32(), selected, "graph={graph} mode={mode:?} limit={limit}");
                    let sum: u32 = weights.iter().sum();
                    for &i in &ids { assert_eq!(got.range(i).len(), (840 * weights[i] / sum) as usize); }
                }
            }
        }
    }

    #[test]
    fn sparse_equal_workers_match_integer_schedule() {
        let ids = [0usize, 2, 8, 17, 24, 31];
        for subset in 1..64 {
            let mask = ids.iter().enumerate().fold(0u32, |m, (i, &c)|
                if subset & (1 << i) == 0 { m } else { m | (1 << c) });
            for mode in [Mode::Burst, Mode::Balanced, Mode::Saver] {
                for work in [1, 5, 17, 257, u32::MAX] {
                    for grain in [0, 1, 8, 512] {
                        for limit in [1, 3, 32] {
                            let p = plan(&CpuMask::from_u32(mask), &[768; 32], &[128; 32], &[0; 32], work, grain, limit, mode);
                            let n = mask.count_ones().min(limit as u32).min(work / grain.clamp(1, work));
                            let n = match mode {
                                Mode::Burst => n,
                                Mode::Saver => 1,
                                Mode::Balanced => work.div_ceil(work.div_ceil(n)),
                            };
                            let mut next = 0;
                            for &cpu in &ids {
                                if mask & (1 << cpu) != 0 && next < n {
                                    let boundary = |k| (u64::from(work) * u64::from(k) / u64::from(n)) as u32;
                                    assert_eq!(p.range(cpu), boundary(next)..boundary(next+1));
                                    next += 1;
                                }
                            }
                            assert_eq!(p.mask_u32().count_ones(), n);
                        }
                    }
                }
            }
        }
        // 同余量不同峰值仍需按原判序，单向 SMT 信息也不能忽略。
        assert_eq!(plan(&CpuMask::from_u32(3), &[512,1024], &[0,512], &[], 32, 1, 1, Mode::Burst).mask_u32(), 2);
        assert_eq!(plan(&CpuMask::from_u32(7), &[512;3], &[0;3], &[0,1], 32, 1, 2, Mode::Balanced).mask_u32(), 5);
    }

    #[test]
    fn balanced_skips_workers_that_cannot_improve_the_integer_tail() {
        let mask = 0x8000_0043;
        let run = |mode| plan(&CpuMask::from_u32(mask), &[1024; 32], &[0; 32], &[], 5, 1, 4, mode);
        assert_eq!(run(Mode::Burst).mask_u32(), mask);
        assert_eq!(run(Mode::Balanced).mask_u32(), 0x43);
        assert_eq!(run(Mode::Saver).mask_u32(), 1);
        let p = plan(&CpuMask::from_u32(u32::MAX), &[1024; 32], &[0; 32], &[], 33, 1, 32, Mode::Balanced);
        assert_eq!(p.mask_u32().count_ones(), 17);
        assert_eq!(p.range(16).end, 33);
    }

    #[test]
    fn balanced_minimum_workers_matches_independent_search() {
        for speeds in [[1,1,1], [1,2,4], [2,3,4], [3,1,3], [4,4,3]] {
            for work in 1..=32u32 {
                for grain in 1..=work.min(8) {
                    let cost = |rows: [u32; 3]| {
                        let time = (0..3).map(|i| rows[i] * 12 / speeds[i]).max().unwrap();
                        (time, rows.iter().filter(|&&r| r != 0).count())
                    };
                    let mut best = (u32::MAX, usize::MAX);
                    for a in 0..=work {
                        for b in 0..=work-a {
                            let r = [a,b,work-a-b];
                            if r.iter().all(|&v| v == 0 || v >= grain) { best = best.min(cost(r)); }
                        }
                    }
                    let p = plan(&CpuMask::from_u32(7), &speeds, &[0;3], &[], work, grain, 3, Mode::Balanced);
                    let rows = core::array::from_fn(|i| p.range(i).len() as u32);
                    assert_eq!(rows.iter().sum::<u32>(), work);
                    assert!(rows.iter().all(|&v| v == 0 || v >= grain));
                    assert_eq!(cost(rows), best, "{speeds:?} {work} {grain} {rows:?}");
                }
            }
        }
    }

    #[test]
    fn asymmetric_tail_matches_exhaustive_integer_partitions() {
        // 这些权重均整除 120，参考时间按精确整数比较，不复用生产算法。
        for speeds in [[1, 2, 8], [5, 1, 3], [10, 10, 1], [6, 4, 5], [1, 1, 2]] {
            for work in 1..=36u32 {
                for grain in 1..=work.min(9) {
                    let elapsed =
                        |r: [u32; 3]| (0..3).map(|i| r[i] * 120 / speeds[i]).max().unwrap();
                    let mut best = u32::MAX;
                    for a in 0..=work {
                        for b in 0..=work - a {
                            let r = [a, b, work - a - b];
                            if r.iter().all(|&n| n == 0 || n >= grain) {
                                best = best.min(elapsed(r));
                            }
                        }
                    }
                    let p = plan(&CpuMask::from_u32(7), &speeds, &[0; 3], &[], work, grain, 3, Mode::Burst);
                    let rows = core::array::from_fn(|i| p.range(i).len() as u32);
                    assert_eq!(rows.iter().sum::<u32>(), work);
                    assert!(rows.iter().all(|&n| n == 0 || n >= grain));
                    assert_eq!(elapsed(rows), best, "{speeds:?} {work} {grain} {rows:?}");
                }
            }
        }
    }

    #[test]
    fn weighted_prime_big_mid_little_and_smt() {
        let mut caps = [0; 32];
        let mut peers = [0; 32];
        for (i, c) in [(0, 256), (6, 512), (10, 768), (11, 768), (31, 1024)] {
            caps[i] = c;
        }
        peers[10] = 1 << 11; // 单向描述也不能重复算成两个独占物理核
        let all = (1 << 31) | (3 << 10) | (1 << 6) | 1;
        let mut busy = [0; 32];
        let slice = |loads: &[u32], mode| plan(&CpuMask::from_u32(all), &caps, loads, &peers, 2_949, 1, 32, mode);
        let p = slice(&busy, Mode::Burst);
        assert_eq!(p.mask_u32(), all);
        for (i, n) in [(0, 256), (6, 513), (10, 770), (11, 384), (31, 1026)] {
            assert_eq!(p.range(i).len(), n);
        }
        assert_eq!(slice(&busy, Mode::Balanced).mask_u32(), all & !(1 << 11));
        assert_eq!(slice(&busy, Mode::Saver).mask_u32(), 1);
        busy[0] = 255;
        busy[10] = 768;
        assert_eq!(slice(&busy, Mode::Saver).mask_u32(), 1 << 6);
        assert_eq!(
            slice(&busy, Mode::Balanced).mask_u32(),
            (1 << 31) | (1 << 11) | (1 << 6)
        );
        assert_eq!(
            plan(&CpuMask::from_u32(all), &caps, &busy, &peers, 12, 7, 8, Mode::Burst).mask_u32(),
            1 << 31
        );
    }

    #[test]
    fn exact_coverage_and_no_overflow_even_for_full_width() {
        for mask in [0u32, 1, 1 << 31, 0x8010_0041, 0x5555_5555, u32::MAX] {
            for work in [0, 1, 257, u32::MAX] {
                for grain in [0, 1, 16, u32::MAX] {
                    for limit in [0, 1, 7, usize::MAX] {
                        let p = plan(&CpuMask::from_u32(
                            mask),
                            &[1024; 32],
                            &[0; 32],
                            &[],
                            work,
                            grain,
                            limit,
                            Mode::Burst,
                        );
                        let n = limit.min(mask.count_ones() as usize).min(if work == 0 {
                            0
                        } else {
                            (work / grain.clamp(1, work)) as usize
                        });
                        assert_eq!(p.mask_u32() & !mask, 0);
                        assert_eq!(p.mask_u32().count_ones() as usize, n);
                        let mut cursor = 0;
                        for i in 0..32 {
                            let r = p.range(i);
                            if p.mask_u32() & (1 << i) == 0 {
                                assert_eq!(r, 0..0);
                                continue;
                            }
                            assert_eq!(r.start, cursor);
                            assert!(r.len() >= grain.clamp(1, work) as usize);
                            cursor = r.end;
                        }
                        assert_eq!(cursor, if n == 0 { 0 } else { work });
                        assert_eq!(p.range(usize::MAX), 0..0);
                    }
                }
            }
        }
    }

    #[test]
    fn saver_under_pressure_uses_headroom_without_fanout() {
        let caps = [256, 512, 1024];
        let pick = |busy: &[u32]| plan(&CpuMask::from_u32(7), &caps, busy, &[], 257, 1, 32, Mode::Saver).mask_u32();
        assert_eq!(pick(&[255, 500, 600]), 4, "one spare unit must not beat 424");
        assert_eq!(pick(&[128, 0, 0]), 1);
        assert_eq!(pick(&[129, 256, 0]), 2);
        assert_eq!(pick(&[200, 456, 968]), 1, "equal spare prefers smaller core");
        assert_eq!(pick(&[256, 512, 1024]), 4, "fully busy: progress on strongest core");
        assert_eq!(pick(&[256]), 1, "unknown load is not evidence of availability");
        let mut caps = [0; 32];
        caps[0] = 128;
        caps[31] = 1024;
        let mut busy = [0; 32];
        busy[0] = 127;
        busy[31] = 640;
        let p = plan(&CpuMask::from_u32(0x8000_0001), &caps, &busy, &[], u32::MAX, 8, 32, Mode::Saver);
        assert_eq!(p.mask_u32(), 1 << 31);
        assert_eq!(p.range(31), 0..u32::MAX);
    }

    #[test]
    fn missing_data_offline_and_fully_busy_cpu_sets() {
        assert_eq!(plan(&CpuMask::from_u32(2), &[800], &[], &[], 32, 0, 4, Mode::Burst).mask_u32(), 0);
        assert_eq!(plan(&CpuMask::from_u32(3), &[0, 0], &[], &[], 32, 0, 4, Mode::Burst).mask_u32(), 0);
        let p = plan(&CpuMask::from_u32(7), &[100, 300, 200], &[500], &[], 32, 0, 4, Mode::Burst);
        assert_eq!(p.mask_u32(), 2);
        assert_eq!(p.range(1), 0..32);
    }
}
