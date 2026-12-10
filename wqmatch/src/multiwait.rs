//! Lock Model #62 Wave 2B：每对象条带等待桶锁与多对象原子认领唤醒协议（零 `unsafe`）。
//!
//! **问题背景**：现役 `object_wait_many` 挂靠全局 `WAIT_ANY` 哨兵（`WAIT_ANY_WAITERS > 0`），
//! 导致桌面常驻 `appshell` 使全系统 `channel_send` fastpath 命中率跌至 0%，且把所有对象唤醒
//! 串行于单一全局 `SLEEPQ_LOCK`。迈向 `FineLockDomain::PerObjectWait`（Wave 3）必须解决两大
//! 并发难题：
//! 1. **多桶同时加锁防 AB-BA 死锁**：任务一次 `wait_many(k 个对象)` 需将 `k` 个栈上等待节点同时
//!    挂入对应对象桶——若 CPU 0 按 `(桶 3 → 桶 7)` 而 CPU 1 按 `(桶 7 → 桶 3)` 加锁即死锁；
//! 2. **多源并发唤醒单胜者仲裁**：当任务挂在 `k` 个独立等待桶 + 定时器上时，对象 A 置位、对象 B
//!    置位与超时到期可能在同一纳秒于三颗核上并发触发——必须保证**恰有一核**赢得任务唤醒与入队权，
//!    绝不重复入队（double-enqueue）、绝不丢失唤醒。
//!
//! **方案（单源纯面 + 多线程并发压测钉板）**：
//! - [`MultiWaitPlan`]：对 `wait_many` 输入去重并按位合并重复句柄的信号掩码；
//! - [`wait_bucket_of`] + [`CanonicalBuckets`]：SplitMix64 哈希映射到 64B 对齐条带桶，并按严格
//!   升序去重排列，[`lock_bucket_set`] 按升序排队取锁、析构按严格 LIFO 逆序释放；
//! - [`WaitClaim`]：无锁原子三态单胜者认领原语（`UNCLAIMED(0) → CLAIMING(1) → CLAIMED(2)`），
//!   胜者写入 `(reason, obj_key, observed_signals)` 后 `Release` 发布至 `CLAIMED`。

use core::marker::PhantomData;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicU8, Ordering};

/// 单次 `wait_many` 允许的最大等待条目数（对齐 ABI `WAIT_MANY_MAX = 16`）。
pub const MULTI_WAIT_MAX: usize = 16;

/// 唤醒原因编码（纯值域，与调度器 `WakeReason` 逐项映射）。
pub const CLAIM_REASON_SIGNAL: u8 = 1;
pub const CLAIM_REASON_TIMEOUT: u8 = 2;
pub const CLAIM_REASON_KILLED: u8 = 3;

/// 去重合并后的多对象等待条目。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaitEntry {
    pub obj_key: usize,
    pub signals: u64,
}

/// 去重合并后的多对象等待计划（最多 `MULTI_WAIT_MAX` 条，零堆分配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MultiWaitPlan {
    pub entries: [WaitEntry; MULTI_WAIT_MAX],
    pub len: usize,
}

impl MultiWaitPlan {
    /// 构建去重合并计划：
    /// - 拒绝空切片、超 `MULTI_WAIT_MAX`、含 `obj_key == 0` 或 `signals == 0` 的非法项；
    /// - 同一 `obj_key` 出现多次时合并其信号掩码（`sig_a | sig_b`），保持首次出现顺序。
    pub fn build(raw: &[(usize, u64)]) -> Option<Self> {
        if raw.is_empty() || raw.len() > MULTI_WAIT_MAX {
            return None;
        }
        let mut entries = [WaitEntry { obj_key: 0, signals: 0 }; MULTI_WAIT_MAX];
        let mut len = 0usize;
        for &(obj_key, signals) in raw {
            if obj_key == 0 || signals == 0 {
                return None;
            }
            if let Some(pos) = entries[..len].iter().position(|e| e.obj_key == obj_key) {
                entries[pos].signals |= signals;
            } else {
                entries[len] = WaitEntry { obj_key, signals };
                len += 1;
            }
        }
        Some(Self { entries, len })
    }

    #[inline]
    pub fn as_slice(&self) -> &[WaitEntry] {
        &self.entries[..self.len]
    }
}

/// SplitMix64 混洗哈希，将对象指针均匀映射至 `[0, num_buckets)`（`num_buckets` 须为 2 的幂）。
#[inline]
pub const fn wait_bucket_of(obj_key: usize, num_buckets: usize) -> usize {
    debug_assert!(num_buckets > 0 && num_buckets.is_power_of_two());
    let mut z = (obj_key as u64).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z as usize) & (num_buckets - 1)
}

/// 严格升序去重后的规范锁桶序列（数学杜绝多桶 AB-BA 死锁与同桶重入自死锁）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanonicalBuckets {
    pub indices: [usize; MULTI_WAIT_MAX],
    pub len: usize,
}

impl CanonicalBuckets {
    /// 由 [`MultiWaitPlan`] 导出严格升序去重的桶下标序列。
    pub fn from_plan(plan: &MultiWaitPlan, num_buckets: usize) -> Self {
        let mut indices = [0usize; MULTI_WAIT_MAX];
        let mut len = 0usize;
        for e in plan.as_slice() {
            let b = wait_bucket_of(e.obj_key, num_buckets);
            // 插入排序 + 去重（k <= 16，零分配且比通用排序更快）
            let mut pos = 0usize;
            while pos < len && indices[pos] < b {
                pos += 1;
            }
            if pos < len && indices[pos] == b {
                continue; // 同桶去重
            }
            let mut j = len;
            while j > pos {
                indices[j] = indices[j - 1];
                j -= 1;
            }
            indices[pos] = b;
            len += 1;
        }
        Self { indices, len }
    }

    #[inline]
    pub fn as_slice(&self) -> &[usize] {
        &self.indices[..self.len]
    }
}

/// 64B 缓存行对齐的每等待桶公平 FIFO Ticket 自旋锁（零 `unsafe`）。
#[repr(C, align(64))]
#[derive(Debug)]
pub struct WaitBucketLock {
    next: AtomicU32,
    serving: AtomicU32,
}

const _: () = assert!(core::mem::size_of::<WaitBucketLock>() == 64);
const _: () = assert!(core::mem::align_of::<WaitBucketLock>() == 64);

impl WaitBucketLock {
    #[inline]
    pub const fn new() -> Self {
        Self {
            next: AtomicU32::new(0),
            serving: AtomicU32::new(0),
        }
    }

    #[inline]
    pub fn lock_raw(&self) {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        while self.serving.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
    }

    #[inline]
    pub fn unlock_raw(&self) {
        let next_serving = self.serving.load(Ordering::Relaxed).wrapping_add(1);
        self.serving.store(next_serving, Ordering::Release);
    }

    #[inline]
    pub fn is_locked(&self) -> bool {
        self.next.load(Ordering::Relaxed) != self.serving.load(Ordering::Relaxed)
    }
}

impl Default for WaitBucketLock {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// 多桶 RAII 守卫：按 [`CanonicalBuckets`] 严格升序加锁，析构时按严格 LIFO 逆序放锁。
#[must_use]
pub struct BucketSetGuard<'a> {
    buckets: &'a [WaitBucketLock],
    order: CanonicalBuckets,
    _not_send: PhantomData<*const ()>,
}

impl Drop for BucketSetGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        let s = self.order.as_slice();
        let mut i = s.len();
        while i > 0 {
            i -= 1;
            self.buckets[s[i]].unlock_raw();
        }
    }
}

/// 按规范升序一次锁定多枚等待桶（数学保证无 AB-BA 死锁与同桶重入）。
#[inline]
pub fn lock_bucket_set<'a>(
    buckets: &'a [WaitBucketLock],
    order: CanonicalBuckets,
) -> BucketSetGuard<'a> {
    for &idx in order.as_slice() {
        buckets[idx].lock_raw();
    }
    BucketSetGuard {
        buckets,
        order,
        _not_send: PhantomData,
    }
}

const CLAIM_UNCLAIMED: u8 = 0;
const CLAIM_CLAIMING: u8 = 1;
const CLAIM_CLAIMED: u8 = 2;

/// 获胜唤醒事件载荷。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClaimedWake {
    pub reason: u8,
    pub obj_key: u64,
    pub observed_signals: u64,
}

/// 多对象等待单胜者原子认领器（零 `unsafe`、无锁）：
/// 当一个任务同时挂在多个独立等待桶与定时器上时，任一核的信号/超时/强杀均须先调用
/// [`Self::try_claim`]；全系统**恰有一核**返回 `true` 负责将任务入队，其余并发竞争者
/// 返回 `false` 立即退让（绝不 double-enqueue、绝不撕裂获胜载荷）。
#[repr(C, align(64))]
#[derive(Debug)]
pub struct WaitClaim {
    state: AtomicU8,
    reason: AtomicU8,
    obj_key: AtomicU64,
    observed: AtomicU64,
}

impl WaitClaim {
    #[inline]
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(CLAIM_UNCLAIMED),
            reason: AtomicU8::new(0),
            obj_key: AtomicU64::new(0),
            observed: AtomicU64::new(0),
        }
    }

    /// 重置认领器（仅在任务被唤醒、全部节点已摘净后由任务自身复用前调用）。
    #[inline]
    pub fn reset(&self) {
        self.reason.store(0, Ordering::Relaxed);
        self.obj_key.store(0, Ordering::Relaxed);
        self.observed.store(0, Ordering::Relaxed);
        self.state.store(CLAIM_UNCLAIMED, Ordering::Release);
    }

    /// 尝试抢占本任务的唯一唤醒权。返回 `true` 当且仅当本核是全系统唯一胜者。
    #[inline]
    pub fn try_claim(&self, reason: u8, obj_key: u64, observed_signals: u64) -> bool {
        if self
            .state
            .compare_exchange(
                CLAIM_UNCLAIMED,
                CLAIM_CLAIMING,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_err()
        {
            return false;
        }
        self.reason.store(reason, Ordering::Relaxed);
        self.obj_key.store(obj_key, Ordering::Relaxed);
        self.observed.store(observed_signals, Ordering::Relaxed);
        self.state.store(CLAIM_CLAIMED, Ordering::Release);
        true
    }

    /// 任务醒来后读取获胜载荷（等待胜者完成发布，保证零撕裂）。
    #[inline]
    pub fn read_claimed(&self) -> Option<ClaimedWake> {
        let mut st = self.state.load(Ordering::Acquire);
        if st == CLAIM_UNCLAIMED {
            return None;
        }
        while st == CLAIM_CLAIMING {
            core::hint::spin_loop();
            st = self.state.load(Ordering::Acquire);
        }
        Some(ClaimedWake {
            reason: self.reason.load(Ordering::Relaxed),
            obj_key: self.obj_key.load(Ordering::Relaxed),
            observed_signals: self.observed.load(Ordering::Relaxed),
        })
    }
}

impl Default for WaitClaim {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_dedups_and_merges_masks_preserving_order() {
        assert!(MultiWaitPlan::build(&[]).is_none());
        assert!(MultiWaitPlan::build(&[(0, 1)]).is_none());
        assert!(MultiWaitPlan::build(&[(0x1000, 0)]).is_none());
        let p = MultiWaitPlan::build(&[(0x2000, 0x1), (0x1000, 0x2), (0x2000, 0x4)]).unwrap();
        assert_eq!(
            p.as_slice(),
            &[
                WaitEntry { obj_key: 0x2000, signals: 0x5 },
                WaitEntry { obj_key: 0x1000, signals: 0x2 },
            ]
        );
        let b = CanonicalBuckets::from_plan(&p, 64);
        assert!(b.as_slice().windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn eight_thread_simultaneous_multi_wake_and_timeout_exactly_one_winner() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::{Arc, Barrier};
        use std::thread;

        const ROUNDS: usize = 5000;
        let bar = Arc::new(Barrier::new(8));
        let claim = Arc::new(WaitClaim::new());
        let winners = Arc::new(AtomicUsize::new(0));

        for round in 0..ROUNDS {
            claim.reset();
            winners.store(0, Ordering::Relaxed);
            let mut ts = Vec::new();
            for tid in 0..7usize {
                let b = Arc::clone(&bar);
                let c = Arc::clone(&claim);
                let w = Arc::clone(&winners);
                ts.push(thread::spawn(move || {
                    b.wait();
                    let reason = if tid == 6 { CLAIM_REASON_TIMEOUT } else { CLAIM_REASON_SIGNAL };
                    let key = 0x1000 + tid as u64 * 0x40;
                    let sig = 1u64 << (tid + 1);
                    if c.try_claim(reason, key, sig) {
                        w.fetch_add(1, Ordering::Relaxed);
                    }
                }));
            }
            bar.wait();
            if claim.try_claim(CLAIM_REASON_KILLED, 0x9999, 0xFF) {
                winners.fetch_add(1, Ordering::Relaxed);
            }
            for t in ts {
                t.join().unwrap();
            }
            assert_eq!(winners.load(Ordering::Acquire), 1, "round {round}: 须恰有一核获胜");
            let got = claim.read_claimed().expect("胜者载荷须完整发布");
            assert!(
                got.reason == CLAIM_REASON_SIGNAL
                    || got.reason == CLAIM_REASON_TIMEOUT
                    || got.reason == CLAIM_REASON_KILLED
            );
            assert_ne!(got.obj_key, 0);
        }
    }

    #[test]
    fn eight_thread_canonical_bucket_locking_deadlock_free() {
        use std::cell::UnsafeCell;
        use std::sync::{Arc, Barrier};
        use std::thread;

        struct BucketsState {
            locks: [WaitBucketLock; 8],
            counters: [UnsafeCell<u64>; 8],
        }
        // SAFETY: `counters[i]` 仅在持有 `locks[i]` 期间修改。
        unsafe impl Sync for BucketsState {}

        let st = Arc::new(BucketsState {
            locks: core::array::from_fn(|_| WaitBucketLock::new()),
            counters: core::array::from_fn(|_| UnsafeCell::new(0)),
        });
        let bar = Arc::new(Barrier::new(8));
        let mut ts = Vec::new();
        for tid in 0..8usize {
            let s = Arc::clone(&st);
            let b = Arc::clone(&bar);
            ts.push(thread::spawn(move || {
                b.wait();
                for step in 0..2000usize {
                    // 故意以正序/逆序混合构造多对象计划，验证 CanonicalBuckets 彻底消死锁
                    let k1 = 0x10000 + ((tid + step) & 7) * 0x100;
                    let k2 = 0x10000 + ((tid * 3 + step + 5) & 7) * 0x100;
                    let k3 = 0x10000 + ((7 - ((tid + step) & 7))) * 0x100;
                    let plan = MultiWaitPlan::build(&[(k1, 1), (k2, 2), (k3, 4)]).unwrap();
                    let order = CanonicalBuckets::from_plan(&plan, 8);
                    let _g = lock_bucket_set(&s.locks, order);
                    for &idx in order.as_slice() {
                        // SAFETY: 已独占持有 `locks[idx]`。
                        unsafe { *s.counters[idx].get() += 1 };
                    }
                }
            }));
        }
        for t in ts {
            t.join().unwrap();
        }
        for lk in &st.locks {
            assert!(!lk.is_locked());
        }
    }
    // ---- 对抗面（2026-12-07 Wave 3 巡检）：纯值域三件、锁、认领器的单线程律 ----
    // 这一组全部是确定性用例：不起会互相等死的并发，读端等待一律有界——突变对拍里
    // 死锁形突变体靠这里的纯值域断言咬红，不靠并发压测挂死。

    /// 确定性伪随机源（与测试无关的第三种混洗——只用来铺输入，不参与任何期望值）。
    fn lcg(state: &mut u64) -> u64 {
        *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        *state
    }

    // 桶号对拍独立参考：期望值由 Python 另写的一份 SplitMix64 算出（不取自被测函数）。
    #[test]
    fn wait_bucket_of_matches_independent_reference() {
        // (键, [1 桶, 2 桶, 8 桶, 64 桶])
        let table: &[(usize, [usize; 4])] = &[
            (0, [0, 1, 7, 47]),
            (1, [0, 1, 1, 1]),
            (0x1000, [0, 1, 7, 7]),
            (0x1001, [0, 1, 5, 21]),
            (0x2000, [0, 1, 3, 43]),
            (0x10000, [0, 1, 3, 51]),
            (0x10100, [0, 0, 2, 18]),
            (usize::MAX, [0, 0, 0, 32]),
        ];
        for (key, want) in table {
            for (i, n) in [1usize, 2, 8, 64].into_iter().enumerate() {
                assert_eq!(wait_bucket_of(*key, n), want[i], "key={key:#x} num_buckets={n}");
            }
        }
        // 掩码律：桶号 = 混洗结果的低位——小桶的桶号是大桶桶号的低位；单桶恒 0。
        for key in [0usize, 7, 0x1234_5678_9ABC_DEF0, usize::MAX] {
            let b64 = wait_bucket_of(key, 64);
            assert_eq!(wait_bucket_of(key, 8), b64 & 7, "key={key:#x}");
            assert_eq!(wait_bucket_of(key, 1), 0);
        }
        // 值域与铺散：65536 个键在 64 桶上每桶都落得到，且每个桶号都在界内。
        let mut s = 0x5EED_0001u64;
        let mut hits = [0usize; 64];
        for _ in 0..65536 {
            let key = lcg(&mut s) as usize;
            let b = wait_bucket_of(key, 64);
            assert!(b < 64);
            hits[b] += 1;
            assert!(wait_bucket_of(key, 1024) < 1024);
            assert!(wait_bucket_of(key, 2) < 2);
        }
        assert_eq!(hits.iter().sum::<usize>(), 65536);
        assert!(hits.iter().all(|&h| h > 0), "64 桶 65536 键有空桶：{hits:?}");
    }

    // 计划的界与拒面：恰 16 条收、第 17 条拒（哪怕去重后本可只占一条）；16 条同键并成一条、
    // 掩码全并；未用槽位保持零；非法项出现在任意位置都拒；合并保持首现序。
    #[test]
    fn plan_bounds_and_rejections_are_adversarial() {
        let sixteen: Vec<(usize, u64)> = (1..=MULTI_WAIT_MAX).map(|i| (i * 0x40, 1u64 << i)).collect();
        let p = MultiWaitPlan::build(&sixteen).unwrap();
        assert_eq!(p.len, MULTI_WAIT_MAX);
        assert_eq!(
            p.as_slice().iter().map(|e| (e.obj_key, e.signals)).collect::<Vec<_>>(),
            sixteen
        );
        let mut seventeen = sixteen.clone();
        seventeen.push((0x40, 1)); // 与首条同键——去重后只占 16 条，照样拒
        assert!(MultiWaitPlan::build(&seventeen).is_none());

        // 16 条同键：位 0/4/8/…/60 各一条，并成 0x1111_1111_1111_1111
        let same: Vec<(usize, u64)> = (0..MULTI_WAIT_MAX).map(|i| (0x4000, 1u64 << (i * 4))).collect();
        let p = MultiWaitPlan::build(&same).unwrap();
        assert_eq!(p.len, 1);
        assert_eq!(p.as_slice(), &[WaitEntry { obj_key: 0x4000, signals: 0x1111_1111_1111_1111 }]);
        assert!(p.entries[p.len..].iter().all(|e| *e == WaitEntry { obj_key: 0, signals: 0 }));

        // 非法项在任意位置都拒：零键（哪怕掩码全开）或零掩码（哪怕键合法）。
        for bad_at in 0..6usize {
            let mut raw: Vec<(usize, u64)> = (0..6).map(|i| (0x1000 + i * 0x100, 1u64 << i)).collect();
            raw[bad_at] = (0, u64::MAX);
            assert!(MultiWaitPlan::build(&raw).is_none(), "零键在第 {bad_at} 条");
            raw[bad_at] = (0xDEAD_0000, 0);
            assert!(MultiWaitPlan::build(&raw).is_none(), "零掩码在第 {bad_at} 条");
        }
        // 全位掩码与极值键都合法；合并保持首现序（后出现的键并进先出现的位置）
        let p = MultiWaitPlan::build(&[(usize::MAX, u64::MAX), (7, 1), (8, 2), (7, 4), (9, 8), (8, 16), (7, 32)]).unwrap();
        let got: Vec<(usize, u64)> = p.as_slice().iter().map(|e| (e.obj_key, e.signals)).collect();
        assert_eq!(
            got,
            vec![(usize::MAX, u64::MAX), (7, 37), (8, 18), (9, 8)]
        );
    }

    // 规范桶序列 = 计划各条目桶号的集合：严格升序、去重、都在界内、尾部零；与 BTreeSet 对拍。
    #[test]
    fn canonical_buckets_equal_sorted_distinct_set() {
        let mut s = 0xABCD_0001u64;
        let (mut merged, mut distinct) = (0usize, 0usize);
        for step in 0..400 {
            let n = 1usize << (step % 7); // 1..=64 桶
            let k = 1 + (lcg(&mut s) as usize % MULTI_WAIT_MAX);
            let raw: Vec<(usize, u64)> = (0..k)
                .map(|i| ((((lcg(&mut s) >> 4) as usize) & 0xFFFF_FFF0) + 0x10, 1u64 << (i % 63)))
                .collect();
            let plan = MultiWaitPlan::build(&raw).unwrap();
            let order = CanonicalBuckets::from_plan(&plan, n);
            let want: Vec<usize> = plan
                .as_slice()
                .iter()
                .map(|e| wait_bucket_of(e.obj_key, n))
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect();
            assert_eq!(order.as_slice(), want.as_slice(), "step={step} n={n} k={k}");
            assert!(order.as_slice().windows(2).all(|w| w[0] < w[1]));
            assert!(order.as_slice().iter().all(|&b| b < n));
            assert!(order.indices[order.len..].iter().all(|&x| x == 0));
            merged += usize::from(order.len < plan.len);
            distinct += usize::from(order.len == plan.len);
        }
        assert!(merged > 300 && distinct >= 5, "同桶归并 {merged} 次、全异桶 {distinct} 次");
        // 单桶：再多键也只有一枚桶
        let many: Vec<(usize, u64)> = (0..MULTI_WAIT_MAX).map(|i| (0x1000 + i * 0x1000, 1)).collect();
        assert_eq!(CanonicalBuckets::from_plan(&MultiWaitPlan::build(&many).unwrap(), 1).as_slice(), &[0]);
        // 十六条落在十六枚互异桶：序列满长、不越界、恰为升序集合（现搜 16 个互异桶的键）
        let (mut keys, mut used) = (Vec::new(), std::collections::BTreeSet::new());
        for cand in 1usize.. {
            let b = wait_bucket_of(cand * 0x40, 64);
            if used.insert(b) {
                keys.push(cand * 0x40);
                if keys.len() == MULTI_WAIT_MAX {
                    break;
                }
            }
        }
        let plan = MultiWaitPlan::build(&keys.iter().map(|&k| (k, 1)).collect::<Vec<_>>()).unwrap();
        let order = CanonicalBuckets::from_plan(&plan, 64);
        assert_eq!(order.len, MULTI_WAIT_MAX);
        assert_eq!(order.as_slice(), used.into_iter().collect::<Vec<_>>());
    }

    // 锁的单线程律与票号回绕：持锁期间 is_locked 为真、放锁后为假；票号绕过 u32::MAX
    // 不 panic，绕过之后照样锁得上、放得开。
    #[test]
    fn bucket_lock_reports_locked_state_and_survives_ticket_wrap() {
        let lk = WaitBucketLock::new();
        assert!(!lk.is_locked());
        lk.lock_raw();
        assert!(lk.is_locked(), "持锁期间必须报锁着");
        lk.unlock_raw();
        assert!(!lk.is_locked(), "放锁后必须报没锁");
        // 把下一张票拨到 u32::MAX − 1，连取 4 次（跨过回绕点）
        lk.next.store(u32::MAX - 1, Ordering::Relaxed);
        lk.serving.store(u32::MAX - 1, Ordering::Relaxed);
        for i in 0..4 {
            lk.lock_raw();
            assert!(lk.is_locked(), "第 {i} 次持锁");
            lk.unlock_raw();
            assert!(!lk.is_locked(), "第 {i} 次放锁后");
        }
        assert_eq!((lk.next.load(Ordering::Relaxed), lk.serving.load(Ordering::Relaxed)), (2, 2));
    }

    // 守卫的单线程律：持守卫期间序列里的桶都锁着、序列外的都没锁；析构后全部回未锁；
    // 两套不重叠的守卫可以嵌套持有。
    #[test]
    fn bucket_set_guard_holds_exactly_the_canonical_set() {
        let locks: Vec<WaitBucketLock> = (0..16).map(|_| WaitBucketLock::new()).collect();
        // 0x1000 / 0x2000 / 0x1001 在 16 桶下分别落 7 或 15、3 或 11、5 或 13——互异
        let plan = MultiWaitPlan::build(&[(0x1000, 1), (0x2000, 2), (0x1001, 4)]).unwrap();
        let order = CanonicalBuckets::from_plan(&plan, 16);
        assert_eq!(order.len, 3);
        {
            let _g = lock_bucket_set(&locks, order);
            for (i, lk) in locks.iter().enumerate() {
                assert_eq!(lk.is_locked(), order.as_slice().contains(&i), "桶 {i}");
            }
        }
        assert!(locks.iter().all(|lk| !lk.is_locked()), "守卫析构后必须全部回未锁");
        // 嵌套：先持 {0x1000 所在桶}，再持 {0x2000 所在桶}——两套不重叠
        let a = CanonicalBuckets::from_plan(&MultiWaitPlan::build(&[(0x1000, 1)]).unwrap(), 16);
        let b = CanonicalBuckets::from_plan(&MultiWaitPlan::build(&[(0x2000, 1)]).unwrap(), 16);
        assert_ne!(a.as_slice(), b.as_slice());
        let ga = lock_bucket_set(&locks, a);
        {
            let _gb = lock_bucket_set(&locks, b);
            assert!(locks[a.as_slice()[0]].is_locked() && locks[b.as_slice()[0]].is_locked());
        }
        assert!(locks[a.as_slice()[0]].is_locked() && !locks[b.as_slice()[0]].is_locked());
        drop(ga);
        assert!(locks.iter().all(|lk| !lk.is_locked()));
    }

    // 认领器的单线程律：未认领读空；首抢必赢且载荷逐位准确（零值载荷、极值载荷都算数）；
    // 认领后其余抢占全输、载荷不被改写；reset 后读空、可再抢。
    #[test]
    fn claim_payload_is_exact_and_single_winner_until_reset() {
        let c = WaitClaim::new();
        assert_eq!(c.read_claimed(), None, "未认领必须读空");
        assert!(c.try_claim(0, 0, 0), "零值载荷也是一次合法认领");
        let zero = Some(ClaimedWake { reason: 0, obj_key: 0, observed_signals: 0 });
        assert_eq!(c.read_claimed(), zero);
        assert!(!c.try_claim(CLAIM_REASON_KILLED, 1, 1));
        assert_eq!(c.read_claimed(), zero, "输家不得改写载荷");
        c.reset();
        assert_eq!(c.read_claimed(), None, "reset 之后必须读空");
        assert!(c.try_claim(CLAIM_REASON_TIMEOUT, u64::MAX, 0x5555_AAAA_5555_AAAA));
        let full = Some(ClaimedWake {
            reason: CLAIM_REASON_TIMEOUT,
            obj_key: u64::MAX,
            observed_signals: 0x5555_AAAA_5555_AAAA,
        });
        assert_eq!(c.read_claimed(), full);
        assert!(!c.try_claim(CLAIM_REASON_SIGNAL, 7, 9));
        assert_eq!(c.read_claimed(), full, "输家不得改写载荷");
    }

    // 发布未完成时读端必须等（CLAIMING 态不放行）：手工摆出「已抢到、载荷未写完」的中间态，
    // 读端线程在发布前不得返回；发布后读到的恰是发布的三元组。
    #[test]
    fn read_claimed_waits_for_full_publication() {
        use std::sync::Arc;
        let c = Arc::new(WaitClaim::new());
        c.state.store(CLAIM_CLAIMING, Ordering::Release);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let reader = {
            let c = Arc::clone(&c);
            std::thread::spawn(move || {
                tx.send(()).unwrap();
                c.read_claimed()
            })
        };
        rx.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(40));
        let returned_before_publish = reader.is_finished();
        // 先发布再断言：断言失败也不会留下空转的读端
        c.reason.store(CLAIM_REASON_KILLED, Ordering::Relaxed);
        c.obj_key.store(0x9999, Ordering::Relaxed);
        c.observed.store(0xFF, Ordering::Relaxed);
        c.state.store(CLAIM_CLAIMED, Ordering::Release);
        let got = reader.join().unwrap();
        assert_eq!(
            got,
            Some(ClaimedWake { reason: CLAIM_REASON_KILLED, obj_key: 0x9999, observed_signals: 0xFF })
        );
        assert!(!returned_before_publish, "读端在发布完成前放行了");
    }

    // 跨线程零撕裂：写者连认领 2000 个认领器（载荷三字段带校验关系），读者按同序读，
    // 每一份都必须是同一次写入的完整三元组。读者常跑在写者前面——尚未认领时
    // `read_claimed` 返回 None 是对的（它只等发布、不等认领），那是「还没写」不是撕裂：
    // 读端对 None 自旋等到发布再判（2026-12-08 急单 URG-20261207-220147-060b36 修——
    // 此前把 None 记成撕裂，自己枝 300 跑红 13 次，写者每步让出时 200 跑红 200 次，
    // 读数全是 2000 = 整批「读空」而不是撕裂）。等发布有 60 秒上限，写者若中途死了
    // 记一笔撕裂而不是挂死。
    #[test]
    fn claimed_payload_is_never_torn_across_threads() {
        use std::sync::Arc;
        const N: u64 = 2000;
        let claims: Vec<WaitClaim> = (0..N).map(|_| WaitClaim::new()).collect();
        let claims = Arc::new(claims);
        let writer = {
            let c = Arc::clone(&claims);
            std::thread::spawn(move || {
                let mut won = 0;
                for (i, c) in c.iter().enumerate() {
                    won += usize::from(c.try_claim(CLAIM_REASON_SIGNAL, i as u64, (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)));
                }
                won
            })
        };
        let reader = {
            let c = Arc::clone(&claims);
            std::thread::spawn(move || {
                let mut torn = 0;
                for (i, c) in c.iter().enumerate() {
                    let i = i as u64;
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                    let g = loop {
                        match c.read_claimed() {
                            Some(g) => break g,
                            None if std::time::Instant::now() < deadline => core::hint::spin_loop(),
                            None => {
                                break ClaimedWake { reason: u8::MAX, obj_key: u64::MAX, observed_signals: u64::MAX };
                            }
                        }
                    };
                    torn += usize::from(
                        (g.reason, g.obj_key, g.observed_signals)
                            != (CLAIM_REASON_SIGNAL, i, i.wrapping_mul(0x9E37_79B9_7F4A_7C15)),
                    );
                }
                torn
            })
        };
        assert_eq!(writer.join().unwrap() as u64, N, "每个认领器恰有一个胜者");
        assert_eq!(reader.join().unwrap(), 0, "有载荷被撕裂或读空");
    }
}
