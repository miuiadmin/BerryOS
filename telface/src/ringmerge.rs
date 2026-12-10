//! telemetry 环读面纯函数（W3-Q81 自 kernel/src/telemetry.rs 迁此）。
//!
//! **动机**：per-CPU 双环（切换环/唤醒环）的「按新→旧序合并取第 i 条」
//! vct 归并循环在 `last()` 与 `wake_last()` 逐字重复两份（各 ~30 行游标
//! 机械），合并律——**vct 大者胜、平局取环 0**（`a.vct >= b.vct` → 0）、
//! 游标推进 `k[winner] += 1`、命中判 `k0+k1-1 == i`、流尽 `None`——至今
//! 无 host 钉板（ktest 只覆盖 boot 相单调样本，平局/流尽/越界分支不可
//! 达）。归并序错 = `check()` 单调断言假红/遥测时序面撕裂，且两份重复
//! 漂移即两环行为分叉。本模块把归并判定律抽成单源（泛型 `T` + `vct_of`
//! 访问器——切换环/唤醒环共用一具），kernel 侧 `last`/`wake_last` 委托
//! 消费（零第二实现——hdlface 同款纪律）。
//!
//! 有效条数帽律 `span_cap`（`min(total, RING_LEN)`——环形缓冲「写了 N 条
//! 只留最近 RING_LEN 条」的几何）同批单源：kernel 侧 `ring_span`/
//! `wake_ring_span` 全槽消费。
//!
//! **2026-12-10 全槽化（读侧跟上 `PERCPU_SLOTS = 32`）**：环数从 2 升到
//! N，归并按流数参数化。原两环形每出一条都要把各流按**位置**重读一遍
//! （单次查询 O(流数 × i) 次环读——32 槽满环时逐对自检是千万次量级），
//! 而且位置读在写方并发追加时是「移动靶」：同环在两条读之间落了一笔，
//! 读回来的就是已出过的旧位或被跨过去的新条。现在改成**按写序号跟链**
//! （[`RingStream`] 契约 + [`MergeWalk`] 游标）：环是只追加的日志，第 `n`
//! 笔写的身份不随追加变；一条流出过写序号 `n` 之后下一条恒取 `n - 1`，
//! 前一笔被顶掉就是断链。每步仍取各流当前头里 vct 最大者（平局取低号
//! 流——N = 2 时与旧律逐位相同，见 host 钉板的冻结旧式对拍），单次查询
//! O(i) 次环读。
//!
//! 域界（telface 内分模块）：lib.rs 钉「值怎么编码」（name_id/桶律/分位
//! 秩），本模块钉「多环值怎么归并」——环**写**机械（seqlock 协议、
//! per-CPU 静态、unsafe 解引用）留 kernel（有状态并发面不外迁）。

/// 环形缓冲有效条数帽律：写了 `total` 条、环容量 `len` → 环内现存
/// `min(total, len)` 条（wrap 丢头——最旧条目被顶掉）。
///
/// kernel 消费点：`ring_span`/`wake_ring_span`（全环合并 = 各环帽律之和）。
/// `total` 是 u64（每环累计写入数单调不减），返回 usize 截断安全
/// （`len: usize` 帽住上界）。
#[inline]
pub fn span_cap(total: u64, len: usize) -> usize {
    if total >= len as u64 {
        len
    } else {
        total as usize
    }
}

/// 快照读向旋转律（op=2 环快照读窗内定位整段旧→新起点）：环几何
/// （`total` 累计写入、`head` 下一写槽、容量 `len`）→
/// `(count, start)`——段内旧→新第 i 条 = `recs[(start + i) % len]`。
///
/// - `count = min(total, len)`（同 [`span_cap`] 帽律——wrap 丢头）；
/// - `total >= len`（已 wrap）：现存最旧条恰在 `head`（head 是下一写位 =
///   覆写最旧位）→ `start = head % len`；
/// - `total < len`（未 wrap）：条目按写入序占 `0..total` 槽 → `start = 0`。
///
/// kernel 消费点：`ring_snap_into`/`wake_ring_snap_into`（0x84 op=2 环
/// 快照——seqlock 单版本窗内整段旧→新拷贝的定位律）。与 [`span_cap`]
/// 邻位同域界（帽律 + 旋转律一具面；host 钉板四态：空/pre-wrap/wrap
/// 旋转/恰满）。
#[inline]
pub fn fill_span(total: u64, head: usize, len: usize) -> (usize, usize) {
    let count = span_cap(total, len);
    let start = if total >= len as u64 { head % len } else { 0 };
    (count, start)
}

/// 写序号定位律：环内累计写了 `total` 笔（写序号 `0..total`，`total - 1`
/// 最新），写序号 `write_no` 那一笔此刻排在「新→旧」第几位（0 = 最新）。
///
/// - 还在环内 → `Some(位)`，位 = `total - 1 - write_no`（与 [`fill_span`]
///   同一几何）；
/// - 已被顶掉（写序号 < `total - len`）、还没写（`write_no >= total`）、
///   空环、`len == 0` → `None`（一律走无符号回卷 + 帽律判存在）。
///
/// kernel 消费点：[`RingStream::read_at`] 的 seqlock 窗内定位——按写序号
/// 取条，不再按「倒数第 k 新」的位置取（位置在写方追加时会漂）。
#[inline]
pub fn pos_of_write(write_no: u64, total: u64, len: usize) -> Option<usize> {
    let pos = total.wrapping_sub(1).wrapping_sub(write_no);
    if pos < span_cap(total, len) as u64 {
        Some(pos as usize)
    } else {
        None
    }
}

/// 环读面的最小契约——一条流 = 一个单写者的追加日志环。
///
/// **写序号**是该环累计写入数的第几笔（0 起），只增不减；一笔写进环之后
/// 它的序号不再变，被更新的写顶掉之前一直读得到。各流的 vct 沿写入序
/// 单调不减（单核时序）——归并不破单调的前提。seqlock / per-CPU 静态 /
/// 并发面全在实现方（kernel）；本契约只要求两次读各自自洽。
pub trait RingStream<T> {
    /// 该流此刻最新一笔的写序号（空流 / 被清零 → `None`）。
    fn newest(&mut self, stream: usize) -> Option<u64>;
    /// 写序号 `write_no` 那一笔：还在环内 → 该条；已被顶掉 / 还没写 /
    /// 被清零 → `None`。
    fn read_at(&mut self, stream: usize, write_no: u64) -> Option<T>;
}

/// N 流 vct 归并游标（新→旧：每步取各流当前头里 vct 最大者，平局取
/// 低号流）。`CAP` = 游标槽容量（kernel 侧 = 环槽数），`streams <= CAP`。
///
/// 每条流维护一段「待出区间」`(floor, top]`：头 = 区间里最新的未出条。
/// 出过头（写序号 `n`）之后下一条恒取 `n - 1`——所以一条流出过的永远是
/// 连续的写序号，读面是移动靶也不会出重复条、不会倒序。
///
/// 两种形：
/// - **严格形**（`resync = false`，kernel `check` / `wake_check` /
///   `wake_reason_mask` 用）：各流从开走那一刻的最新一笔起跟链，前一笔
///   被顶掉即流尽，不追开走之后的新写。输出是全局真序的子序列——单调
///   断言无假红；到访条数可以少于 `span()`。
/// - **追新写形**（`resync = true`，单次查询 `merged_at` 用）：区间走完
///   或断链时，若该流来了比 `top` 更新的写，就对齐到最新、续上一段
///   `(top, newest]`；没有更新的写就流尽，流尽之后不再回头——那之后才落
///   到该环的新写不追。所以保证是计数式的（见 [`merged_at`]）：各流流尽
///   那一刻环上留着的都已出过、而在环条数只增不减，全程到访 ≥ 开走前读到
///   的跨度；不是「走完时在环的每一笔都出过」（读方追平写方的流会先流尽，
///   host 钉板 `storm_then_nonstop_writer_keeps_the_count_law`）。只用于
///   有界的单次查询。
pub struct MergeWalk<T, const CAP: usize> {
    /// 各流当前头（已读未出）与其写序号；`None` = 该流已尽。
    head: [Option<(T, u64)>; CAP],
    /// 各流当前待出区间的上界（最近一次对齐时看到的最新写序号）。
    top: [u64; CAP],
    /// 各流当前待出区间的下界（不含）：`Some(f)` = `f` 及更早的都已出过
    /// 或已被顶掉；`None` = 区间一直伸到该流第一笔。
    floor: [Option<u64>; CAP],
    streams: usize,
    resync: bool,
}

impl<T, const CAP: usize> MergeWalk<T, CAP> {
    /// 对齐到各流此刻的最新一笔。前 `streams` 条流参与归并（其余槽不读）。
    pub fn new<S: RingStream<T>>(streams: usize, resync: bool, src: &mut S) -> Self {
        assert!(streams <= CAP, "ringmerge：流数超游标槽容量 CAP");
        let mut walk = MergeWalk {
            head: core::array::from_fn(|_| None),
            top: [0; CAP],
            floor: core::array::from_fn(|_| None),
            streams,
            resync,
        };
        for r in 0..streams {
            if let Some(m) = src.newest(r) {
                walk.top[r] = m;
                walk.head[r] = src.read_at(r, m).map(|rec| (rec, m)).or_else(|| walk.realign(r, src));
            }
        }
        walk
    }

    /// 出下一条（新→旧序）；各流皆尽 → `None`。
    pub fn next<S: RingStream<T>, V: Fn(&T) -> u64>(&mut self, src: &mut S, vct_of: V) -> Option<T> {
        let w = self.winner(&vct_of)?;
        let (rec, n) = self.head[w].take().expect("ringmerge：胜者流的头必在");
        // 下一条 = 本区间内 n 的前一笔。前一笔就是下界（已出过）、n 是该流
        // 第一笔、或前一笔已被顶掉 → 本区间走完。
        let prev = n.checked_sub(1).filter(|m| Some(*m) != self.floor[w]);
        self.head[w] = match prev {
            Some(m) => src.read_at(w, m).map(|rec| (rec, m)).or_else(|| self.realign(w, src)),
            None => self.realign(w, src),
        };
        Some(rec)
    }

    /// 区间走完 / 断链之后的对齐：只有追新写形、且该流确实来了比上界更新
    /// 的写，才续上 `(top, newest]` 这一段；否则该流到此为止。对齐读落空
    /// （问到最新是第 m 笔、读它之前该环又落满一整环，第 m 笔刚被顶掉）
    /// 不算走完——环上还留着一整环没出过，再问最新、再读，读到为止（每落空
    /// 一次都要写方在两次读之间又落满一环；与 seqlock 读者「写方在窗内就
    /// 重试」同一性质）。
    fn realign<S: RingStream<T>>(&mut self, w: usize, src: &mut S) -> Option<(T, u64)> {
        if !self.resync {
            return None;
        }
        loop {
            let m = src.newest(w)?;
            if m <= self.top[w] {
                return None;
            }
            if let Some(rec) = src.read_at(w, m) {
                self.floor[w] = Some(self.top[w]);
                self.top[w] = m;
                return Some((rec, m));
            }
        }
    }

    /// 胜者流：各流当前头里 vct 最大者；严格大于才换——平局留在低号流。
    fn winner<V: Fn(&T) -> u64>(&self, vct_of: &V) -> Option<usize> {
        let mut best: Option<(usize, u64)> = None;
        for r in 0..self.streams {
            if let Some((rec, _)) = &self.head[r] {
                let v = vct_of(rec);
                match best {
                    Some((_, bv)) if bv >= v => {}
                    _ => best = Some((r, v)),
                }
            }
        }
        best.map(|(r, _)| r)
    }
}

/// 合并流第 `i` 条（0 = 最新；**新→旧序**——vct 大者先出，平局取低号流；
/// `i` 越界 / 各流皆尽 → `None`）。前 `streams` 条流参与归并，单遍走查到
/// 第 `i + 1` 条即止（O(i) 次环读）。
///
/// 写方并发追加时（追新写形，host 钉板）：
/// - 静止源上与旧两环律逐位相同（N = 2 的全部黄金向量 + 随机流对拍
///   冻结的旧式实现）；
/// - 出过的条不重复出；先于本次调用读到的 `span()` 之内恒 `Some`——
///   重载下某条环的旧条被顶掉时，游标对齐到该环更新的写接着走；读方
///   追平写方的环流尽之后，那之后才落到该环的新写不追（计数式保证：各
///   流流尽那一刻在环的都已出过）。所以第 `i` 条可能比「开走那一刻的
///   第 i 新」更新，条间不再严格新→旧（计数型消费方不受影响；要判单调
///   走单遍严格形走查）。
pub fn merged_at<T, S: RingStream<T>, V: Fn(&T) -> u64, const CAP: usize>(
    streams: usize,
    i: usize,
    src: &mut S,
    vct_of: V,
) -> Option<T> {
    let mut walk = MergeWalk::<T, CAP>::new(streams, true, src);
    let vct_of = &vct_of;
    (0..i).try_for_each(|_| walk.next(src, vct_of).map(|_| ()))?;
    walk.next(src, vct_of)
}

/// 合并流全量校验律：走查产出的全序列按新→旧 vct 单调不减
/// （每对相邻条 `prev.vct >= next.vct`）。
///
/// 定位：host 侧执法锚——与 kernel `check`/`wake_check` 的单调断言同律
/// 钉板（「CNTVCT 只前进——各环各单调（单写者），vct 归并不破单调」）。
/// kernel 侧是走查（[`MergeWalk`] 严格形）就地判的机械控制流（no_std
/// 无 slice 收集面），不复用本函数；本函数把该律升为 host 可测面（见
/// `merge_matches_sorted_reference` 全序列自洽断言）。items 为旧→新或
/// 新→旧均可断（相邻对双侧比较对称）。
pub fn monotonic_nondecr<T: Copy, V: Fn(&T) -> u64>(items: &[T], vct_of: V) -> bool {
    items.windows(2).all(|w| vct_of(&w[0]) <= vct_of(&w[1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试流：Vec 按「写入序」（index 0 最旧）存 vct——peek(k) = 倒数第
    /// k 新（k=0 最新），与 kernel 环语义同构（旧式位置读的源形）。
    struct Stream(Vec<u64>);
    impl Stream {
        fn peek(&self, k: usize) -> Option<u64> {
            let n = self.0.len();
            if k >= n {
                None
            } else {
                Some(self.0[n - 1 - k])
            }
        }
    }
    /// 两份测试流 → 双环模型（容量远大于条数：不 wrap）。
    fn pair(s0: &Stream, s1: &Stream) -> Model<u64> {
        Model {
            rings: vec![ring(&s0.0), ring(&s1.0)],
        }
    }
    fn merge_streams(i: usize, s0: &Stream, s1: &Stream) -> Option<u64> {
        merged_at::<_, _, _, 2>(2, i, &mut pair(s0, s1), |&v| v)
    }

    /// 旧式双流归并——2026-12-10 之前 `merged_at` 的逐字冻结副本（按位置
    /// 重读、游标推进 `k[winner] += 1`）。不进生产面，只作 N = 2 的对拍
    /// 真值：新跟链形在静止源上须与它逐位相同。
    fn legacy_merged_at<T, F0, F1, V>(i: usize, mut peek0: F0, mut peek1: F1, vct_of: V) -> Option<T>
    where
        F0: FnMut(usize) -> Option<T>,
        F1: FnMut(usize) -> Option<T>,
        V: Fn(&T) -> u64,
        T: Clone,
    {
        let mut k = [0usize; 2]; // 各流已取条数（游标）
        for _ in 0..=i {
            // 两流各取当前游标条，vct 大者（更新）胜出。
            let cands = [peek0(k[0]), peek1(k[1])];
            let winner = match (&cands[0], &cands[1]) {
                (Some(a), Some(b)) => {
                    if vct_of(a) >= vct_of(b) {
                        0
                    } else {
                        1
                    }
                }
                (Some(_), None) => 0,
                (None, Some(_)) => 1,
                (None, None) => return None, // 合并流尽
            };
            let picked = cands[winner].clone();
            k[winner] += 1;
            if k[0] + k[1] - 1 == i {
                return picked;
            }
        }
        None // 不可达（循环内必命中或流尽）；保守 None 与原实现同形
    }
    fn legacy_merge_streams(i: usize, s0: &Stream, s1: &Stream) -> Option<u64> {
        legacy_merged_at(i, |k| s0.peek(k), |k| s1.peek(k), |&v| v)
    }

    /// 环模型（[`RingStream`] 的测试源）：写序号 = `writes` 下标，容量
    /// `len`。`writes` 留全量写入日志，「还在不在环里」按容量独立判
    /// （`total - len <= n < total`，不经过被测的 [`pos_of_write`]）。
    struct Ring<T> {
        len: usize,
        writes: Vec<T>,
    }
    struct Model<T> {
        rings: Vec<Ring<T>>,
    }

    /// 载荷 = (vct, 流号, 写序号)：平局按流号验、同流同刻按写序号验。
    type Rec = (u64, usize, u64);

    impl<T: Copy> RingStream<T> for Model<T> {
        fn newest(&mut self, s: usize) -> Option<u64> {
            self.rings[s].writes.len().checked_sub(1).map(|n| n as u64)
        }
        fn read_at(&mut self, s: usize, n: u64) -> Option<T> {
            let r = &self.rings[s];
            let total = r.writes.len() as u64;
            // 环内现存 = 写序号 >= total - len 的那些；没写满时下界取 0。
            let oldest = total.saturating_sub(r.len as u64);
            if oldest <= n && n < total {
                Some(r.writes[n as usize])
            } else {
                None
            }
        }
    }

    fn ring<T: Copy>(writes: &[T]) -> Ring<T> {
        Ring {
            len: 1 << 16,
            writes: writes.to_vec(),
        }
    }

    fn xorshift(seed: u64) -> impl FnMut() -> u64 {
        let mut seed = seed;
        move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        }
    }

    /// N 环随机模型：各环条数 0..=30、vct 取 %60 且沿写入序不减（单核时序）。
    fn random(n: usize, len: usize, rnd: &mut impl FnMut() -> u64) -> Model<Rec> {
        Model {
            rings: (0..n)
                .map(|r| {
                    let count = (rnd() % 31) as usize;
                    let mut v: Vec<u64> = (0..count).map(|_| rnd() % 60).collect();
                    v.sort_unstable();
                    let writes: Vec<Rec> =
                        v.into_iter().enumerate().map(|(k, vct)| (vct, r, k as u64)).collect();
                    Ring { len, writes }
                })
                .collect(),
        }
    }

    /// N 流参考真值：全体 (vct, 流号, 写序号) 按 vct 降序、平局流号升序、
    /// 同流同刻写序号新→旧排序。
    fn reference(rings: &[Ring<Rec>]) -> Vec<Rec> {
        let mut all: Vec<Rec> = rings.iter().flat_map(|r| r.writes.iter().copied()).collect();
        all.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| b.2.cmp(&a.2))
        });
        all
    }

    fn walk_all<S: RingStream<Rec>>(streams: usize, resync: bool, src: &mut S) -> Vec<Rec> {
        let mut walk = MergeWalk::<Rec, 32>::new(streams, resync, src);
        drain(&mut walk, src)
    }

    /// 把游标走到自然流尽（不带条数上限——卡死即测试超时，不静默通过）。
    fn drain<S: RingStream<Rec>, const CAP: usize>(walk: &mut MergeWalk<Rec, CAP>, src: &mut S) -> Vec<Rec> {
        let mut out = Vec::new();
        while let Some(rec) = walk.next(src, |p| p.0) {
            out.push(rec);
        }
        out
    }

    /// 全序参考的子序列判定（保持相对次序、不要求连续）。
    fn is_subsequence(out: &[Rec], full: &[Rec]) -> bool {
        let mut rest = full;
        for rec in out {
            match rest.iter().position(|x| x == rec) {
                Some(k) => rest = &rest[k + 1..],
                None => return false,
            }
        }
        true
    }

    /// 读方不重复、不倒序：同一条流出的写序号连号递减（没有跨过一笔、没有
    /// 出过两遍），跨条流没有重复的 (流号, 写序号)。严格形（不追新写）的律。
    fn no_dup_no_gap(out: &[Rec]) -> bool {
        let mut last = [u64::MAX; 32];
        for &(_vct, r, n) in out {
            if r >= 32 || n >= 1 << 40 || (last[r] != u64::MAX && n + 1 != last[r]) {
                return false;
            }
            last[r] = n;
        }
        true
    }

    /// 追新写形的律：同一条流的输出是若干段「连号递减」，后一段整段高过
    /// 前一段的上界（对齐到更新的写接着走——不回头重出已出过的区间，所以
    /// 一笔至多出一次）。
    fn no_dup_segments_ok(out: &[Rec]) -> bool {
        let mut last = [u64::MAX; 32];
        let mut top = [0u64; 32];
        for &(_vct, r, n) in out {
            if r >= 32 || n >= 1 << 40 {
                return false;
            }
            if last[r] == u64::MAX {
                top[r] = n;
            } else if n + 1 == last[r] {
                // 段内连号递减
            } else if n > top[r] {
                top[r] = n;
            } else {
                return false;
            }
            last[r] = n;
        }
        true
    }

    /// 追新写形的第三条律（流尽之后不再回头）：走查走完之后，一条流没出过
    /// 的在环条目全是它流尽之后才来的新写——全比它出过的任何一笔都新
    /// （不会丢下一笔旧的去出一笔新的）。
    fn unoutput_live_are_newer_than_output(src: &Scripted, out: &[Rec]) -> bool {
        src.model.rings.iter().enumerate().all(|(r, ring)| {
            let total = ring.writes.len() as u64;
            let oldest = total.saturating_sub(ring.len as u64);
            let hit: Vec<u64> = out.iter().filter(|p| p.1 == r).map(|p| p.2).collect();
            (oldest..total)
                .filter(|n| !hit.contains(n))
                .all(|missed| hit.iter().all(|&n| n < missed))
        })
    }

    /// 只取各环此刻在环的条目的参考真值（整环顶替之后用——[`reference`]
    /// 取的是全量写入日志，被顶掉的旧条不在其内才算真值）。
    fn live_reference(src: &Scripted) -> Vec<Rec> {
        let rings: Vec<Ring<Rec>> = src
            .model
            .rings
            .iter()
            .map(|r| {
                let oldest = r.writes.len().saturating_sub(r.len);
                Ring { len: r.len, writes: r.writes[oldest..].to_vec() }
            })
            .collect();
        reference(&rings)
    }

    /// 带脚本的并发源：`live` 置位之后，每次 `read_at`（命中或顶掉都算）之后
    /// 往脚本指定的流追加一笔，直到预算用完——模拟读方走查途中，写方在别的
    /// 核上追加。追加条的 vct 取远高于初值的递增「现在」，一成为头就是最新。
    /// `storm` 是「整环顶替的一阵」的剩余次数：要读的恰是该环最新一笔时，
    /// 先往该环落满一整环再读——问到最新与读到最新之间写方又写了一整环。
    struct Scripted {
        model: Model<Rec>,
        now: u64,
        budget: u64,
        appends: Vec<usize>,
        live: bool,
        storm: usize,
        storms_fired: usize,
    }

    impl Scripted {
        fn append(&mut self, dst: usize) {
            let w = self.model.rings[dst].writes.len() as u64;
            self.model.rings[dst].writes.push(((1 << 20) + self.now, dst, w));
            self.now += 1;
        }
    }

    impl RingStream<Rec> for Scripted {
        fn newest(&mut self, s: usize) -> Option<u64> {
            self.model.newest(s)
        }
        fn read_at(&mut self, s: usize, n: u64) -> Option<Rec> {
            if self.live && self.storm > 0 && n + 1 == self.model.rings[s].writes.len() as u64 {
                self.storm -= 1;
                self.storms_fired += 1;
                for _ in 0..self.model.rings[s].len {
                    self.append(s);
                }
            }
            let rec = self.model.read_at(s, n);
            if self.live && self.budget > 0 {
                self.budget -= 1;
                let dst = self.appends[(self.now as usize) % self.appends.len()];
                self.append(dst);
            }
            rec
        }
    }

    /// 4 条写满的环（各 64 笔、容量 64 = 环环顶替），追加脚本在 0、3 号流
    /// 之间轮换。预算 `u64::MAX` = 走查全程每读一笔就来一笔新写。
    fn scripted(budget: u64) -> Scripted {
        let mut rnd = xorshift(0x5c21_b7ed);
        Scripted {
            model: Model {
                rings: (0..4)
                    .map(|r| {
                        let mut v: Vec<u64> = (0..64).map(|_| rnd() % 1000).collect();
                        v.sort_unstable();
                        let writes: Vec<Rec> =
                            v.into_iter().enumerate().map(|(k, vct)| (vct, r, k as u64)).collect();
                        Ring { len: 64, writes }
                    })
                    .collect(),
            },
            now: 0,
            budget,
            appends: vec![0, 3],
            live: false,
            storm: 0,
            storms_fired: 0,
        }
    }

    fn vct(p: &Rec) -> u64 {
        p.0
    }

    fn non_increasing(out: &[Rec]) -> bool {
        out.windows(2).all(|w| w[0].0 >= w[1].0)
    }

    #[test]
    fn span_cap_law() {
        assert_eq!(span_cap(0, 64), 0);
        assert_eq!(span_cap(63, 64), 63);
        assert_eq!(span_cap(64, 64), 64);
        assert_eq!(span_cap(65, 64), 64, "wrap 丢头——帽住容量");
        assert_eq!(span_cap(u64::MAX, 64), 64, "敌意巨值安全截断");
        assert_eq!(span_cap(5, 0), 0, "零容量环恒空");
    }

    /// fill_span 四态钉板（op=2 环快照读窗定位律——空/pre-wrap/wrap 旋转/
    /// 恰满；与 kernel ring_write 的 head 推进 `(head+1)%len` 语义对拍）。
    #[test]
    fn fill_span_four_states() {
        // 空：total=0 → (0, 0)。
        assert_eq!(fill_span(0, 0, 64), (0, 0));
        // pre-wrap：3 笔写 → 槽 0..3（旧→新 0,1,2）、head=3 → (3, 0)
        //——遍历 recs[0..3] 即旧→新。
        assert_eq!(fill_span(3, 3, 64), (3, 0));
        // 恰满：64 笔写 → 槽 0..64、head 归 0 → (64, 0)——最旧在槽 0
        //（下一写即将覆写位），旧→新 = recs[0..64]。
        assert_eq!(fill_span(64, 0, 64), (64, 0));
        // wrap 旋转：65 笔写 → 写 #64 覆写槽 0、head=1 → (64, 1)——最旧
        // 现存 = 写 #1（槽 1），遍历 recs[(1+i)%64] 至 recs[0] = 写 #64
        //（最新）；最旧（写 #0）被淘汰（count 仍 64）。
        assert_eq!(fill_span(65, 1, 64), (64, 1));
        // 旋转遍历完整性：start=1 的 64 步恰好不重复扫过全部槽。
        let mut seen = [false; 64];
        let (_, start) = fill_span(65, 1, 64);
        for i in 0..64 {
            seen[(start + i) % 64] = true;
        }
        assert!(seen.iter().all(|&s| s), "wrap 旋转遍历须覆盖全部槽恰一次");
        // 敌意 head 越界防御：head ≥ len 钳回域内（纯函数不信任调用方）。
        assert_eq!(fill_span(128, 130, 64), (64, 2));
    }

    /// fill_span 与写入序模拟对拍：顺序写 N 条（head 依 (head+1)%len 推进），
    /// 环内存量按 (count, start) 遍历 = 最近 min(N, len) 条写入序（旧→新）。
    #[test]
    fn fill_span_matches_write_simulation() {
        for n in [0usize, 1, 63, 64, 65, 100, 128, 200] {
            let len = 64;
            let mut recs = [0u64; 64]; // 槽值 = 写入序号
            let mut head = 0usize;
            for i in 0..n {
                recs[head] = i as u64;
                head = (head + 1) % len;
            }
            let (count, start) = fill_span(n as u64, head, len);
            assert_eq!(count, n.min(len), "count = min(total, len)（n={n}）");
            let mut got = Vec::with_capacity(count);
            for i in 0..count {
                got.push(recs[(start + i) % len]);
            }
            // 写入序的最近 count 条（旧→新）。
            let want: Vec<u64> =
                (n.saturating_sub(count)..n).map(|i| i as u64).collect();
            assert_eq!(got, want, "n={n}：旋转遍历须 = 最近 count 条写入序");
        }
    }

    /// 写序号定位律：对每个累计写入数，逐个写序号与写入模拟对拍（槽值 =
    /// 写入序号，`head` 依 `(head + 1) % len` 推进）；另钉空环 / 零容量 /
    /// 未写 / 已顶掉 / 敌意巨值。
    #[test]
    fn pos_of_write_law() {
        let len = 64;
        let mut recs = [0u64; 64];
        let mut head = 0usize;
        for total in 0..=200u64 {
            // 此刻环内是写序号 0..total（total = 0 时环空）。
            for n in 0..total + 2 {
                match pos_of_write(n, total, len) {
                    Some(pos) => {
                        let idx = (head + len - 1 - pos) % len;
                        assert_eq!(recs[idx], n, "total={total} 写序号={n}：定位须取回该笔");
                    }
                    None => assert!(
                        n + len as u64 <= total || n >= total,
                        "total={total} 写序号={n}：仍在环内却判 None"
                    ),
                }
            }
            recs[head] = total;
            head = (head + 1) % len;
        }
        assert_eq!(pos_of_write(0, 0, 64), None, "空环");
        assert_eq!(pos_of_write(u64::MAX, 5, 64), None, "敌意巨值不回卷成位");
        assert_eq!(pos_of_write(0, 5, 0), None, "零容量环恒空");
        assert_eq!(pos_of_write(0, 64, 64), Some(63), "恰满：最旧一笔在位 63");
        assert_eq!(pos_of_write(0, 65, 64), None, "刚 wrap：最旧一笔被顶掉");
    }

    /// N = 2 逐位对拍：新跟链形与冻结的旧式（按位置重读）在全部黄金向量与
    /// 随机双流上，对每个 i（含越界）返回值相同。
    #[test]
    fn two_stream_parity_with_legacy() {
        let mut cases: Vec<(Vec<u64>, Vec<u64>)> = vec![
            (vec![1, 3, 5], vec![2, 4]),
            (vec![7], vec![7]),
            (vec![6, 7], vec![5, 7]),
            (vec![10, 20], vec![]),
            (vec![], vec![]),
            (vec![5, 5, 5], vec![5]),
        ];
        let mut rnd = xorshift(0x5EED_2026);
        for _ in 0..300 {
            let (n0, n1) = ((rnd() % 41) as usize, (rnd() % 41) as usize);
            let mut v0: Vec<u64> = (0..n0).map(|_| rnd() % 50).collect();
            let mut v1: Vec<u64> = (0..n1).map(|_| rnd() % 50).collect();
            v0.sort_unstable();
            v1.sort_unstable();
            cases.push((v0, v1));
        }
        for (v0, v1) in &cases {
            let (s0, s1) = (Stream(v0.clone()), Stream(v1.clone()));
            let total = v0.len() + v1.len();
            for i in 0..total + 4 {
                assert_eq!(
                    merge_streams(i, &s0, &s1),
                    legacy_merge_streams(i, &s0, &s1),
                    "流0={v0:?} 流1={v1:?} i={i}"
                );
            }
        }
    }

    #[test]
    fn merge_interleaved_order() {
        // 交错流：环0 [1,3,5]、环1 [2,4]（旧→新）——合并新→旧 = 5,4,3,2,1。
        let s0 = Stream(vec![1, 3, 5]);
        let s1 = Stream(vec![2, 4]);
        let got: Vec<u64> = (0..5).map(|i| merge_streams(i, &s0, &s1).unwrap()).collect();
        assert_eq!(got, vec![5, 4, 3, 2, 1]);
        assert_eq!(merge_streams(5, &s0, &s1), None, "合并流尽");
        assert_eq!(merge_streams(999, &s0, &s1), None, "远越界同流尽");
    }

    #[test]
    fn merge_tie_prefers_stream0() {
        // 平局律：两流同 vct（boot 同刻戳形态）——平局轮恒取流 0。
        let s0 = Stream(vec![7]);
        let s1 = Stream(vec![7]);
        assert_eq!(merge_streams(0, &s0, &s1), Some(7));
        assert_eq!(merge_streams(1, &s0, &s1), Some(7));
        assert_eq!(merge_streams(2, &s0, &s1), None);
        // 交叉平局：环0 写入序 [6,7]、环1 写入序 [5,7]（各流 vct 单调）
        // → peek 序环0 [7,6]、环1 [7,5]，新→旧 = 7(环0),7(环1),6,5。
        let a = Stream(vec![6, 7]);
        let b = Stream(vec![5, 7]);
        let got: Vec<u64> = (0..4).map(|i| merge_streams(i, &a, &b).unwrap()).collect();
        assert_eq!(got, vec![7, 7, 6, 5]);
    }

    #[test]
    fn merge_single_stream_and_empty() {
        // 单流存活：另流空——直取（无比较面）。
        let s0 = Stream(vec![10, 20]);
        let empty = Stream(vec![]);
        let got: Vec<u64> = (0..2).map(|i| merge_streams(i, &s0, &empty).unwrap()).collect();
        assert_eq!(got, vec![20, 10]);
        // 双空：任意 i 恒 None。
        assert_eq!(merge_streams(0, &empty, &empty), None);
    }

    #[test]
    fn merge_dup_vct_within_stream() {
        // 环内重复 vct（同核同刻多笔——seqlock 语义合法）：稳定倒序。
        let s0 = Stream(vec![5, 5, 5]);
        let s1 = Stream(vec![5]);
        let got: Vec<u64> = (0..4).map(|i| merge_streams(i, &s0, &s1).unwrap()).collect();
        assert_eq!(got, vec![5, 5, 5, 5]);
        assert_eq!(merge_streams(4, &s0, &s1), None);
    }

    #[test]
    fn merge_matches_sorted_reference() {
        // 性质对拍：随机双流合并 = 全体值降序排序（稳定平局归并的参考真值
        // ——重复值按流序保位，降序多重集等价）。
        let mut seed = 0xC0FFEEu64;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _case in 0..50 {
            let n0 = (rnd() % 20) as usize;
            let n1 = (rnd() % 20) as usize;
            let mut v0: Vec<u64> = (0..n0).map(|_| rnd() % 100).collect();
            let mut v1: Vec<u64> = (0..n1).map(|_| rnd() % 100).collect();
            v0.sort_unstable();
            v1.sort_unstable();
            let s0 = Stream(v0.clone());
            let s1 = Stream(v1.clone());
            let mut all = v0;
            all.extend(v1);
            all.sort_unstable_by(|a, b| b.cmp(a)); // 新→旧降序
            for (i, want) in all.iter().enumerate() {
                assert_eq!(
                    merge_streams(i, &s0, &s1),
                    Some(*want),
                    "case 流0={n0} 流1={n1} i={i} 合并序须等于降序参考"
                );
            }
            assert_eq!(merge_streams(all.len(), &s0, &s1), None);
            // 全序列单调不减（旧→新读向）：check 断言律自洽。
            let asc: Vec<u64> = all.iter().rev().copied().collect();
            assert!(monotonic_nondecr(&asc, |&v| v));
        }
    }

    #[test]
    fn monotonic_law_edges() {
        assert!(monotonic_nondecr::<u64, _>(&[], |&v| v), "空序列恒过");
        assert!(monotonic_nondecr::<u64, _>(&[5], |&v| v), "单条恒过");
        assert!(monotonic_nondecr::<u64, _>(&[1, 2, 2, 9], |&v| v), "平值单调不减过");
        assert!(!monotonic_nondecr::<u64, _>(&[3, 2], |&v| v), "回退即拒");
    }

    /// N 流合并序：N ∈ {1, 3, 4, 8, 16, 32} × 随机流（含空流、平局、环内
    /// 同刻重复）——两种形的走查全序列 = 参考真值；`merged_at` 逐条同真值、
    /// 越界 None。
    #[test]
    fn n_stream_matches_sorted_reference() {
        let mut rnd = xorshift(0x2026_1210);
        for n in [1usize, 3, 4, 8, 16, 32] {
            for _ in 0..20 {
                let mut model = random(n, 1 << 16, &mut rnd);
                let want = reference(&model.rings);
                assert_eq!(walk_all(n, false, &mut model), want, "N={n} 严格形全序列");
                assert_eq!(walk_all(n, true, &mut model), want, "N={n} 追新写形（静止源）");
                for (i, rec) in want.iter().enumerate() {
                    assert_eq!(
                        merged_at::<_, _, _, 32>(n, i, &mut model, |p| p.0),
                        Some(*rec),
                        "N={n} i={i}"
                    );
                }
                assert_eq!(merged_at::<_, _, _, 32>(n, want.len(), &mut model, |p| p.0), None);
            }
        }
    }

    /// 平局取低号流（N 流推广）：32 条流同 vct 各一笔 → 输出序 = 流号升序；
    /// 0 号流空时平局落到 1 号。
    #[test]
    fn n_stream_ties_take_lowest_stream() {
        let model = |first: usize| -> Model<Rec> {
            Model {
                rings: (0..32)
                    .map(|r| {
                        if r >= first {
                            ring(&[(7u64, r, 0u64)])
                        } else {
                            ring::<Rec>(&[])
                        }
                    })
                    .collect(),
            }
        };
        let order = |out: &[Rec]| -> Vec<usize> { out.iter().map(|p| p.1).collect() };
        assert_eq!(order(&walk_all(32, false, &mut model(0))), (0..32).collect::<Vec<_>>());
        assert_eq!(order(&walk_all(32, false, &mut model(1))), (1..32).collect::<Vec<_>>());
    }

    /// 空环跳过：只有第 k 条流有货（k = 首 / 中 / 尾，其余 15 条全空）、
    /// 全空、空环夹在中间——合并序不受空环位影响，全空与远越界归 None。
    #[test]
    fn n_stream_empty_rings_are_skipped() {
        let only = |k: usize, writes: &[Rec]| -> Model<Rec> {
            Model {
                rings: (0..16)
                    .map(|r| if r == k { ring(writes) } else { ring::<Rec>(&[]) })
                    .collect(),
            }
        };
        let payload: Vec<Rec> = (0..5).map(|k| (10 + k as u64 * 3, k, 0)).collect();
        let want: Vec<Rec> = payload.iter().rev().copied().collect();
        for k in [0usize, 7, 15] {
            assert_eq!(walk_all(16, false, &mut only(k, &payload)), want, "只有 {k} 号流有货");
            assert_eq!(
                merged_at::<_, _, _, 16>(16, 0, &mut only(k, &payload), |p| p.0),
                Some(want[0])
            );
            assert_eq!(merged_at::<_, _, _, 16>(16, 5, &mut only(k, &payload), |p| p.0), None);
        }
        assert_eq!(walk_all(16, false, &mut only(3, &[])), Vec::<Rec>::new(), "全空");
        assert_eq!(merged_at::<_, _, _, 16>(16, 0, &mut only(3, &[]), |p| p.0), None);
        assert_eq!(merged_at::<_, _, _, 16>(16, 9999, &mut only(3, &[]), |p| p.0), None);
        let mut interleaved = Model {
            rings: (0..8)
                .map(|r| {
                    if r % 2 == 1 {
                        ring(&[(r as u64 * 10, r, 0)])
                    } else {
                        ring::<Rec>(&[])
                    }
                })
                .collect(),
        };
        let got: Vec<usize> = walk_all(8, false, &mut interleaved).iter().map(|p| p.1).collect();
        assert_eq!(got, vec![7, 5, 3, 1], "偶数号流全空，奇数号流按 vct 新→旧");
    }

    /// `streams` 实参只放行前 N 条流：4 环模型按 2 条流归并 = 只看 0、1 号；
    /// 零条流恒空；流数超游标槽容量即 panic。
    #[test]
    fn streams_argument_bounds_the_merge() {
        let mut rnd = xorshift(7);
        let mut model = random(4, 1 << 16, &mut rnd);
        let want = reference(&model.rings[..2]);
        assert_eq!(walk_all(2, false, &mut model), want);
        assert_eq!(walk_all(0, false, &mut model), Vec::<Rec>::new(), "零条流恒空");
    }

    #[test]
    #[should_panic(expected = "流数超游标槽容量")]
    fn cursor_capacity_is_enforced() {
        let mut model: Model<Rec> = Model { rings: Vec::new() };
        let _ = MergeWalk::<Rec, 2>::new(3, false, &mut model);
    }

    /// 严格形在写方并发追加下：到访的是全序的子序列——vct 新→旧不倒、
    /// 同流连号、没有重复条；到访之前就被顶掉的旧条不再追（到访数少于起始
    /// 跨度 256），对齐（开走）之后的新写也不读。追加脚本在对齐完成之后才
    /// 开闸（对齐读到的各流最新一笔本就算「开走时在环」）。
    #[test]
    fn strict_walk_under_concurrent_appends_is_exact_subsequence() {
        let mut src = scripted(60);
        let mut walk = MergeWalk::<Rec, 4>::new(4, false, &mut src);
        src.live = true;
        let out = drain(&mut walk, &mut src);
        assert!(out.len() < 256, "被顶掉的旧条不追：到访 {}", out.len());
        assert!(non_increasing(&out), "严格形恒新→旧");
        assert!(no_dup_no_gap(&out), "同流连号、没有重复条");
        assert!(out.iter().all(|p| p.0 < 1 << 20), "开走之后的新写不读");
        assert!(is_subsequence(&out, &reference(&src.model.rings)), "全序的子序列");
    }

    /// 追新写形在同样的脚本下（预算 60 笔追加用完写方即停手，四条环各有 64
    /// 笔积压、读方追不平）：走完时环上还留着的每一笔都出过——起始跨度之内
    /// 的条一条不少（被顶掉的旧条由新写补上），一笔至多出一遍（同流各段连
    /// 号递减、后段高于前段上界）；条间不保证新→旧（对齐到更新的写会接在
    /// 旧条后面，所以单调断言只走严格形）。
    #[test]
    fn resync_walk_under_concurrent_appends_keeps_every_live_entry() {
        let mut src = scripted(60);
        let mut walk = MergeWalk::<Rec, 4>::new(4, true, &mut src);
        src.live = true;
        let mut out = Vec::new();
        while let Some(rec) = walk.next(&mut src, &vct) {
            out.push(rec);
            assert!(out.len() < 4096, "预算用尽之后走查必须自然流尽");
        }
        assert!(out.len() >= 256, "起始跨度之内一条不少：到访 {}", out.len());
        assert!(no_dup_segments_ok(&out), "一笔至多出一遍（段内连号、后段更高）");
        assert!(!non_increasing(&out), "追新写形条间不保证新→旧");
        for r in &src.model.rings {
            let total = r.writes.len() as u64;
            for n in total - r.len as u64..total {
                assert!(out.contains(&r.writes[n as usize]), "{} 号环写序号 {n} 还在环上却没出过", r.writes[n as usize].1);
            }
        }
    }

    /// 对齐读落空的窄窗：追新写形问到某流「最新是第 m 笔」之后、读到它之前，
    /// 该环又落满一整环——第 m 笔刚被顶掉。对齐读落空不许就此判流走完
    /// （环上还留着一整环没出过）：再问最新、再读。风暴之后写方停手：全
    /// 序列 = 参考真值，0 号环那 64 笔风暴条新→旧各出一遍（单发对齐在这一
    /// 读上就把 0 号环流尽——只出 192 条，风暴条一笔不出）。
    #[test]
    fn resync_realign_survives_whole_ring_storm_before_the_read() {
        let mut src = scripted(0);
        src.live = true;
        src.storm = 1;
        let mut walk = MergeWalk::<Rec, 4>::new(4, true, &mut src);
        let out = drain(&mut walk, &mut src);
        assert_eq!(src.storms_fired, 1, "那一阵确实落在对齐读上");
        assert_eq!(out, live_reference(&src), "风暴之后是静止源：全序列 = 在环条目的参考真值");
        let storm: Vec<u64> = out.iter().filter(|p| p.1 == 0).map(|p| p.2).collect();
        let want: Vec<u64> = (64..128).rev().collect();
        assert_eq!(storm, want, "0 号环：整环风暴条新→旧各出一遍");
    }

    /// 风暴落在对齐读上、之后写方也不停手：对齐照样续上 0 号环（风暴条出
    /// 到过）；全程到访不少于起始跨度、一笔至多出一遍；流尽之后不再回头
    /// ——没出过的在环条目全是该流流尽之后才来的新写（计数式保证）。
    #[test]
    fn storm_then_nonstop_writer_keeps_the_count_law() {
        let mut src = scripted(1000);
        src.live = true;
        src.storm = 1;
        let mut walk = MergeWalk::<Rec, 4>::new(4, true, &mut src);
        let mut out = Vec::new();
        while let Some(rec) = walk.next(&mut src, &vct) {
            out.push(rec);
            assert!(out.len() < 8192, "预算用尽之后走查必须自然流尽");
        }
        assert_eq!(src.storms_fired, 1, "那一阵确实落在对齐读上");
        assert!(out.iter().any(|p| p.1 == 0 && (64..128).contains(&p.2)), "风暴条出到了");
        assert!(out.len() >= 256, "起始跨度之内一条不少：到访 {}", out.len());
        assert!(no_dup_segments_ok(&out), "一笔至多出一遍（段内连号、后段更高）");
        assert!(
            unoutput_live_are_newer_than_output(&src, &out),
            "没出过的在环条目全是该流流尽之后才来的新写"
        );
    }

    /// 单次查询：调用之前读到的 `span()` 之内恒 `Some`。预算不限（每读一笔
    /// 来一笔新写，0、3 号环整环顶替好几遍）时前 256 条逐条取得到；同一脚本
    /// 下严格形走不到第 256 条——它不追新写，被顶掉的旧条补不回来。对齐读
    /// 上再挨三阵整环顶替，前 256 条照样逐条取得到。
    #[test]
    fn single_query_stays_some_within_earlier_span() {
        for i in 0..256 {
            let mut src = scripted(u64::MAX);
            src.live = true;
            assert!(merged_at::<_, _, _, 4>(4, i, &mut src, vct).is_some(), "i={i}");
        }
        let mut src = scripted(u64::MAX);
        src.live = true;
        src.storm = 3;
        let mut stormed = 0;
        for i in 0..256 {
            let before = src.storms_fired;
            assert!(merged_at::<_, _, _, 4>(4, i, &mut src, vct).is_some(), "整环顶替 i={i}");
            stormed += src.storms_fired - before;
        }
        assert!(stormed >= 3, "三阵都挨过：{stormed}");
        let mut src = scripted(u64::MAX);
        let mut walk = MergeWalk::<Rec, 4>::new(4, false, &mut src);
        src.live = true;
        let strict = drain(&mut walk, &mut src);
        assert!(strict.len() < 256, "严格形到访 {}", strict.len());
    }

    /// 旧式按位置读的带触发源：读方头一回问 1 号环的位置 1（已取走位置 0
    /// 的 90 之后），1 号环先落一笔 95，再按位置回条。
    struct LateWake {
        r0: Stream,
        r1: Stream,
        armed: bool,
    }

    /// 跟链形的对应源：读方第二次问 1 号环「最新是哪笔」（取走它唯一的 90
    /// 之后回来续链）时，1 号环落同一笔 95。
    struct LateWakeChain {
        model: Model<u64>,
        asks: usize,
    }

    impl RingStream<u64> for LateWakeChain {
        fn newest(&mut self, s: usize) -> Option<u64> {
            if s == 1 {
                self.asks += 1;
                if self.asks == 2 {
                    self.model.rings[1].writes.push(95);
                }
            }
            self.model.newest(s)
        }
        fn read_at(&mut self, s: usize, n: u64) -> Option<u64> {
            self.model.read_at(s, n)
        }
    }

    /// 按位置读是移动靶（对拍钉板）：0 号环 [100]、1 号环 [90]。读方取走
    /// 100 之后 1 号环落了一笔 95。旧式逐次问「第 1 新 / 第 2 新」，游标
    /// 按位置走——两次回来的都是 90（同一条出了两遍，95 被跨过去，而 1 号
    /// 环明明已有两笔）；跟链形问到的是 90、95：出过写序号 0 之后下一条恒
    /// 取写序号 1，续链时对齐到更新的写。
    #[test]
    fn legacy_positional_cursor_skips_write_between_reads() {
        let mut src = LateWake {
            r0: Stream(vec![100]),
            r1: Stream(vec![90]),
            armed: true,
        };
        let mut ask = |i: usize| {
            legacy_merged_at(
                i,
                |k| src.r0.peek(k),
                |k| {
                    if src.armed && k == 1 {
                        src.armed = false;
                        src.r1.0.push(95);
                    }
                    src.r1.peek(k)
                },
                |&v| v,
            )
        };
        assert_eq!(ask(0), Some(100));
        assert_eq!(ask(1), Some(90));
        assert_eq!(ask(2), Some(90), "旧式：位置读在追加之后回到同一条，95 被跨过去");
        assert_eq!(src.r1.0.len(), 2, "1 号环此刻确有两笔");

        let fresh = || LateWakeChain {
            model: pair(&Stream(vec![100]), &Stream(vec![90])),
            asks: 0,
        };
        let got = (0..4)
            .map(|i| merged_at::<_, _, _, 2>(2, i, &mut fresh(), |&v| v))
            .collect::<Vec<_>>();
        assert_eq!(got, vec![Some(100), Some(90), Some(95), None]);
    }
}
