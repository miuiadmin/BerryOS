//! Lock Model #62 Wave 2B：按需调页分桶锁与同页缺页合并状态机（零 `unsafe`）。
//!
//! **问题背景**：现役 `kernel/src/dpg.rs` 所有缺页请求与 pager 供给均串行于全局 `KERN_LOCK`。
//! 当多核同时缺不同 VMO/页时互相阻塞；而多核同时缺**同一页**时若缺少显式合并状态机，会重复
//! 向用户态 pager 投递冗余请求或因「供给与二次入睡竞态」造成丢失唤醒。
//!
//! **方案（单源分桶锁 + 世代合并槽状态机，零 `unsafe`）**：
//! - [`fault_bucket_of`]：按 `(vmo_id, page_idx)` SplitMix64 均匀映射至 64B 对齐条带锁
//!   [`FaultBucketLock`]，独立 VMO/页缺页完全并行；
//! - [`FaultCoalesceSlot`]：`IDLE → IN_FLIGHT → SUPPLIED/FAILED` 世代状态机，首缺页者成为
//!   唯一派发者（[`FaultEnter::DispatchPager`]），并发同页次缺页者自动合并为跟随者
//!   （[`FaultEnter::CoalesceWait`]），供给到达时原子推进世代并唤醒全部合并等待者（零丢唤醒）。

use core::marker::PhantomData;
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// 按 `(vmo_id, page_idx)` 计算分桶下标（`num_buckets` 须为 2 的幂）。
#[inline]
pub const fn fault_bucket_of(vmo_id: u64, page_idx: u64, num_buckets: usize) -> usize {
    debug_assert!(num_buckets > 0 && num_buckets.is_power_of_two());
    let mixed = vmo_id.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ page_idx.rotate_left(17);
    let mut z = mixed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^= z >> 31;
    (z as usize) & (num_buckets - 1)
}

/// 64B 缓存行对齐的按需调页分桶公平 FIFO Ticket 自旋锁（零 `unsafe`）。
#[repr(C, align(64))]
#[derive(Debug)]
pub struct FaultBucketLock {
    next: AtomicU32,
    serving: AtomicU32,
}

const _: () = assert!(core::mem::size_of::<FaultBucketLock>() == 64);
const _: () = assert!(core::mem::align_of::<FaultBucketLock>() == 64);

impl FaultBucketLock {
    #[inline]
    pub const fn new() -> Self {
        Self {
            next: AtomicU32::new(0),
            serving: AtomicU32::new(0),
        }
    }

    #[inline]
    pub fn lock(&self) -> FaultBucketGuard<'_> {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        while self.serving.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
        FaultBucketGuard {
            lock: self,
            _not_send: PhantomData,
        }
    }

    #[inline]
    pub fn is_locked(&self) -> bool {
        self.next.load(Ordering::Relaxed) != self.serving.load(Ordering::Relaxed)
    }
}

impl Default for FaultBucketLock {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// 分桶锁 RAII 守卫（`!Send`）。
#[must_use]
pub struct FaultBucketGuard<'a> {
    lock: &'a FaultBucketLock,
    _not_send: PhantomData<*const ()>,
}

impl Drop for FaultBucketGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        let next = self.lock.serving.load(Ordering::Relaxed).wrapping_add(1);
        self.lock.serving.store(next, Ordering::Release);
    }
}

/// 缺页槽位进入裁决结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultEnter {
    /// 本核是该页首缺页者，负责向 pager 投递一次供页请求并等待世代 `gen` 完成。
    DispatchPager { gen: u32 },
    /// 同页已有在途请求，本核作为合并等待者直接挂等世代 `gen`，无需重复投递 pager。
    CoalesceWait { gen: u32 },
}

/// 供给完成裁决结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FaultComplete {
    /// 本次供给完成的世代号。
    pub gen: u32,
    /// 需要被广播唤醒的合并等待者总数（含首缺页者与全部跟随者）。
    pub waiters_to_wake: u32,
    /// `true` = 正常供页成功；`false` = 失败终止（pager 死亡/越界）。
    pub ok: bool,
}

const SLOT_IDLE: u32 = 0;
const SLOT_IN_FLIGHT: u32 = 1;

/// 同页缺页合并槽（状态由所在分桶的 [`FaultBucketLock`] 保护，或跨核通过原子快照观测）。
#[derive(Debug)]
pub struct FaultCoalesceSlot {
    /// 当前占用键（高 32 位 / 混洗后 `(vmo_id, page_idx)` 标识；0 = 空闲）。
    key: AtomicU64,
    /// 状态：`SLOT_IDLE` / `SLOT_IN_FLIGHT`。
    state: AtomicU32,
    /// 单调世代号（每次完成 +1，防旧唤醒误醒新缺页）。
    gen: AtomicU32,
    /// 当前在途等待者计数。
    waiters: AtomicU32,
}

impl FaultCoalesceSlot {
    #[inline]
    pub const fn new() -> Self {
        Self {
            key: AtomicU64::new(0),
            state: AtomicU32::new(SLOT_IDLE),
            gen: AtomicU32::new(1),
            waiters: AtomicU32::new(0),
        }
    }

    /// 在持有对应 [`FaultBucketLock`] 的前提下登记一次缺页：
    /// - 槽空闲 → 占用并启动新在途请求（返回 [`FaultEnter::DispatchPager`]）；
    /// - 同键已在途 → 合并等待者计数 +1（返回 [`FaultEnter::CoalesceWait`]）；
    /// - 槽被异键占用 → 返回 `None`（调用方改选桶内他槽或等待槽释放）。
    pub fn enter(&self, fault_key: u64) -> Option<FaultEnter> {
        if fault_key == 0 {
            return None;
        }
        let st = self.state.load(Ordering::Relaxed);
        if st == SLOT_IDLE {
            let g = self.gen.load(Ordering::Relaxed);
            self.key.store(fault_key, Ordering::Relaxed);
            self.waiters.store(1, Ordering::Relaxed);
            self.state.store(SLOT_IN_FLIGHT, Ordering::Release);
            Some(FaultEnter::DispatchPager { gen: g })
        } else if self.key.load(Ordering::Relaxed) == fault_key {
            let g = self.gen.load(Ordering::Relaxed);
            self.waiters.fetch_add(1, Ordering::Relaxed);
            Some(FaultEnter::CoalesceWait { gen: g })
        } else {
            None
        }
    }

    /// 在持有对应 [`FaultBucketLock`] 的前提下完结该页供给（成功或失败），推进世代并释放槽位。
    pub fn complete(&self, fault_key: u64, ok: bool) -> Option<FaultComplete> {
        if self.state.load(Ordering::Relaxed) != SLOT_IN_FLIGHT
            || self.key.load(Ordering::Relaxed) != fault_key
        {
            return None;
        }
        let g = self.gen.load(Ordering::Relaxed);
        let w = self.waiters.swap(0, Ordering::Relaxed);
        self.key.store(0, Ordering::Relaxed);
        self.gen.store(g.wrapping_add(1), Ordering::Relaxed);
        self.state.store(SLOT_IDLE, Ordering::Release);
        Some(FaultComplete {
            gen: g,
            waiters_to_wake: w,
            ok,
        })
    }

    /// 供等待者醒来后无锁确认所等世代 `gen` 是否已经完成。
    #[inline]
    pub fn gen_completed(&self, wait_gen: u32) -> bool {
        self.gen.load(Ordering::Acquire) != wait_gen
    }
}

impl Default for FaultCoalesceSlot {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesce_same_page_dispatches_once_and_wakes_all() {
        let slot = FaultCoalesceSlot::new();
        let k = 0x1000_0001u64;
        let e1 = slot.enter(k).unwrap();
        assert_eq!(e1, FaultEnter::DispatchPager { gen: 1 });
        let e2 = slot.enter(k).unwrap();
        assert_eq!(e2, FaultEnter::CoalesceWait { gen: 1 });
        // 异键被拒，不覆写同页在途请求
        assert!(slot.enter(0x2000_0002).is_none());
        assert!(!slot.gen_completed(1));
        let done = slot.complete(k, true).unwrap();
        assert_eq!(done, FaultComplete { gen: 1, waiters_to_wake: 2, ok: true });
        assert!(slot.gen_completed(1));
        // 槽位清空后立即可被异键复用，世代递增至 2
        assert_eq!(slot.enter(0x2000_0002), Some(FaultEnter::DispatchPager { gen: 2 }));
    }

    #[test]
    fn eight_thread_concurrent_fault_coalescing_stress() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::{Arc, Barrier};
        use std::thread;

        let lock = Arc::new(FaultBucketLock::new());
        let slot = Arc::new(FaultCoalesceSlot::new());
        let dispatches = Arc::new(AtomicUsize::new(0));
        let coalesced = Arc::new(AtomicUsize::new(0));
        let bar = Arc::new(Barrier::new(8));

        for round in 0..500u64 {
            let key = 0x5000 + round;
            dispatches.store(0, Ordering::Relaxed);
            coalesced.store(0, Ordering::Relaxed);

            let mut ts = Vec::new();
            for _ in 0..7 {
                let lk = Arc::clone(&lock);
                let sl = Arc::clone(&slot);
                let d = Arc::clone(&dispatches);
                let c = Arc::clone(&coalesced);
                let b = Arc::clone(&bar);
                ts.push(thread::spawn(move || {
                    b.wait();
                    let _g = lk.lock();
                    match sl.enter(key).unwrap() {
                        FaultEnter::DispatchPager { .. } => {
                            d.fetch_add(1, Ordering::Relaxed);
                        }
                        FaultEnter::CoalesceWait { .. } => {
                            c.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }));
            }
            bar.wait();
            {
                let _g = lock.lock();
                match slot.enter(key).unwrap() {
                    FaultEnter::DispatchPager { .. } => {
                        dispatches.fetch_add(1, Ordering::Relaxed);
                    }
                    FaultEnter::CoalesceWait { .. } => {
                        coalesced.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            for t in ts {
                t.join().unwrap();
            }
            assert_eq!(dispatches.load(Ordering::Acquire), 1, "8 核同页缺页仅能向 pager 投递 1 次");
            assert_eq!(coalesced.load(Ordering::Acquire), 7, "其余 7 核须全部合并为跟随者");
            let done = {
                let _g = lock.lock();
                slot.complete(key, true).unwrap()
            };
            assert_eq!(done.waiters_to_wake, 8);
            assert!(slot.gen_completed(done.gen));
        }
    }
}
