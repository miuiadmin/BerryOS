//! Lock Model #62 Wave 2B：无锁每端点反向持者索引（`HolderIndex`）——彻底破除 `SQ → RQ → TABLE` PI 锁序倒挂。
//!
//! **问题背景**：现役 `kernel/src/pi.rs::recompute_locked` 持 `SQ(rank 1) → RQ(rank 2)` 时，
//! 为查「谁持有某 channel peer 端点的 `RIGHT_SEND`/`RIGHT_RECV`」，必须再取 `KERN_LOCK(rank 4)`
//! 遍历所有进程的 `HandleTable`。一旦 Wave 3 将 `KERN_LOCK` 拆分为每进程 `HandleTable::table_lock`
//! （`FineLockDomain::PerProcessHandleTable`），持 `HandleTable` 锁进入 `SQ` 的正常 syscall 将与
//! `SQ → RQ → HandleTable` 的 PI 重推构成经典 **AB-BA 锁序倒挂**。
//!
//! **方案（Seqlock 保护的 4 槽内联反向持者表，零 `unsafe`、零 `KERN_LOCK`、O(1) 查询）**：
//! - 每个 `ChannelEnd` 附带一个 [`HolderIndex`]，仅跟踪 PI 关心的两枚解锁权（`RIGHT_SEND` /
//!   `RIGHT_RECV`）的**逐进程精确别名引用计数** `(tag: u64, send_cnt: u16, recv_cnt: u16)`：
//!   - 进程内 `duplicate` 同端点多把句柄、关其中一把后仍保留剩余权限（无「关一丢全」误差）；
//!   - 跨进程迁移（`take` + `insert_ref`）拆成 `detach(old_tag)` + `attach(new_tag)`，精确收敛；
//!   - 超过 4 个不同进程同时持有同一端点时，单调置位 `overflow` 标志优雅回退慢路径。
//! - **读写解耦**：
//!   - 写者（句柄表变更点 `insert`/`duplicate`/`take`/`insert_ref`/`close`/`drain`）：持自身
//!     轻量 64B `writer_lock` + 推进 `seq`（奇写偶稳）更新槽位，**绝不取 `SQ`/`RQ` 锁**；
//!   - 读者（`pi::recompute` 持 `SQ → RQ` 热路径）：**完全无锁**通过 seqlock 读一致快照，
//!     返回 [`HolderQuery::Exact`]（O(1) 命中持者集合）或 [`HolderQuery::Overflow`]（回退），
//!     **永不触碰任何 `HandleTable` 或 `KERN_LOCK`**。

use crate::{RIGHT_RECV, RIGHT_SEND};
use core::sync::atomic::{fence, AtomicBool, AtomicU32, AtomicU64, Ordering};

/// 内联持者槽上限（4 槽覆盖 99.9%+ 点对点/三方/四方 IPC 通道；>4 进程共享走 `Overflow` 回退）。
pub const HOLDER_INLINE_SLOTS: usize = 4;

/// 读侧查询结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HolderQuery {
    /// 精确命中：前 `len` 个元素为持有 `need_rights` 中任一解锁权的进程 `tag`（去重）。
    Exact {
        tags: [u64; HOLDER_INLINE_SLOTS],
        len: usize,
    },
    /// 超过 4 个不同进程并发持有该端点（或读者重读超限）：调用方回退全表扫描。
    Overflow,
}

impl HolderQuery {
    /// 判断指定 `tag` 是否在精确结果集中。
    #[inline]
    pub fn contains(&self, tag: u64) -> bool {
        match self {
            Self::Exact { tags, len } => tags[..*len].contains(&tag),
            Self::Overflow => false,
        }
    }
}

/// 单个持者槽的原子载荷：`tag: AtomicU64` + 打包计数字 `counts: AtomicU32`
/// （低 16 位 = `send_cnt`，高 16 位 = `recv_cnt`）。
struct AtomicHolderSlot {
    tag: AtomicU64,
    counts: AtomicU32,
}

impl AtomicHolderSlot {
    const fn empty() -> Self {
        Self {
            tag: AtomicU64::new(0),
            counts: AtomicU32::new(0),
        }
    }

    #[inline]
    fn pack(send_cnt: u16, recv_cnt: u16) -> u32 {
        (send_cnt as u32) | ((recv_cnt as u32) << 16)
    }

    #[inline]
    fn unpack(v: u32) -> (u16, u16) {
        ((v & 0xFFFF) as u16, ((v >> 16) & 0xFFFF) as u16)
    }
}

/// 无锁每端点反向持者索引（Seqlock 读者免锁、写者 FIFO Ticket 互斥，零 `unsafe`）。
#[repr(C, align(64))]
pub struct HolderIndex {
    /// 写者 FIFO Ticket 锁（仅在同端点跨进程并发句柄变更时竞争，读者永不触碰）。
    w_next: AtomicU32,
    w_serving: AtomicU32,
    /// Seqlock 版本号：偶数 = 稳定可读，奇数 = 写者更新中。
    seq: AtomicU64,
    /// 溢出标志：一旦 >4 个不同进程同时持有解锁权，单调置 true 回退慢路径。
    overflow: AtomicBool,
    /// 4 个内联持者槽。
    slots: [AtomicHolderSlot; HOLDER_INLINE_SLOTS],
}

impl HolderIndex {
    #[inline]
    pub const fn new() -> Self {
        Self {
            w_next: AtomicU32::new(0),
            w_serving: AtomicU32::new(0),
            seq: AtomicU64::new(0),
            overflow: AtomicBool::new(false),
            slots: [
                AtomicHolderSlot::empty(),
                AtomicHolderSlot::empty(),
                AtomicHolderSlot::empty(),
                AtomicHolderSlot::empty(),
            ],
        }
    }

    #[inline]
    fn write_lock(&self) {
        let ticket = self.w_next.fetch_add(1, Ordering::Relaxed);
        while self.w_serving.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
    }

    #[inline]
    fn write_unlock(&self) {
        let next = self.w_serving.load(Ordering::Relaxed).wrapping_add(1);
        self.w_serving.store(next, Ordering::Release);
    }

    #[inline]
    fn seq_begin(&self) -> u64 {
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s.wrapping_add(1), Ordering::Release);
        fence(Ordering::Release);
        s
    }

    #[inline]
    fn seq_end(&self, old_s: u64) {
        self.seq.store(old_s.wrapping_add(2), Ordering::Release);
    }

    /// 登记一枚持者句柄（`insert`/`duplicate`/`insert_ref` 调用）。
    ///
    /// - `tag == 0`（内核共享表）或不含 `RIGHT_SEND | RIGHT_RECV` 时 O(1) 无操作；
    /// - 同 `tag` 多把别名句柄精确累加 `send_cnt` / `recv_cnt`；
    /// - 4 槽全被其他进程占满或单计数达 `u16::MAX` 时置 `overflow = true`。
    pub fn attach(&self, tag: u64, rights: u32) {
        let has_send = (rights as u64 & RIGHT_SEND) != 0;
        let has_recv = (rights as u64 & RIGHT_RECV) != 0;
        if tag == 0 || (!has_send && !has_recv) {
            return;
        }
        if self.overflow.load(Ordering::Relaxed) {
            return;
        }
        self.write_lock();
        if !self.overflow.load(Ordering::Relaxed) {
            let s = self.seq_begin();
            let mut free_idx: Option<usize> = None;
            let mut hit_idx: Option<usize> = None;
            for i in 0..HOLDER_INLINE_SLOTS {
                let t = self.slots[i].tag.load(Ordering::Relaxed);
                if t == tag {
                    hit_idx = Some(i);
                    break;
                }
                if t == 0 && free_idx.is_none() {
                    free_idx = Some(i);
                }
            }
            if let Some(i) = hit_idx {
                let (sc, rc) = AtomicHolderSlot::unpack(self.slots[i].counts.load(Ordering::Relaxed));
                let next_sc = if has_send { sc.checked_add(1) } else { Some(sc) };
                let next_rc = if has_recv { rc.checked_add(1) } else { Some(rc) };
                match (next_sc, next_rc) {
                    (Some(ns), Some(nr)) => {
                        self.slots[i].counts.store(AtomicHolderSlot::pack(ns, nr), Ordering::Relaxed);
                    }
                    _ => self.overflow.store(true, Ordering::Relaxed),
                }
            } else if let Some(i) = free_idx {
                let ns = if has_send { 1 } else { 0 };
                let nr = if has_recv { 1 } else { 0 };
                self.slots[i].tag.store(tag, Ordering::Relaxed);
                self.slots[i].counts.store(AtomicHolderSlot::pack(ns, nr), Ordering::Relaxed);
            } else {
                self.overflow.store(true, Ordering::Relaxed);
            }
            self.seq_end(s);
        }
        self.write_unlock();
    }

    /// 注销一枚持者句柄（`close`/`take`/`drain` 调用）。
    ///
    /// 与 [`Self::attach`] 严格配对：当某 `tag` 的 `send_cnt` 与 `recv_cnt` 均归零时
    /// 立即清槽释放复用空间。
    pub fn detach(&self, tag: u64, rights: u32) {
        let has_send = (rights as u64 & RIGHT_SEND) != 0;
        let has_recv = (rights as u64 & RIGHT_RECV) != 0;
        if tag == 0 || (!has_send && !has_recv) {
            return;
        }
        if self.overflow.load(Ordering::Relaxed) {
            return;
        }
        self.write_lock();
        if !self.overflow.load(Ordering::Relaxed) {
            let s = self.seq_begin();
            for i in 0..HOLDER_INLINE_SLOTS {
                if self.slots[i].tag.load(Ordering::Relaxed) == tag {
                    let (sc, rc) =
                        AtomicHolderSlot::unpack(self.slots[i].counts.load(Ordering::Relaxed));
                    let ns = if has_send { sc.saturating_sub(1) } else { sc };
                    let nr = if has_recv { rc.saturating_sub(1) } else { rc };
                    if ns == 0 && nr == 0 {
                        self.slots[i].counts.store(0, Ordering::Relaxed);
                        self.slots[i].tag.store(0, Ordering::Relaxed);
                    } else {
                        self.slots[i].counts.store(AtomicHolderSlot::pack(ns, nr), Ordering::Relaxed);
                    }
                    break;
                }
            }
            self.seq_end(s);
        }
        self.write_unlock();
    }

    /// **无锁**查询持有 `need_rights`（`RIGHT_SEND`/`RIGHT_RECV` 子集）中任一解锁权的持者 `tag` 集合。
    ///
    /// 供 `pi::recompute` 在持 `SQ → RQ` 锁窗内直接调用，**零锁、零分配、绝不触 `HandleTable` 或 `KERN_LOCK`**。
    /// 若写者持续高频争夺导致 8 轮 seqlock 均未读到稳定态，或表已溢出，安全返回 [`HolderQuery::Overflow`]。
    pub fn query_unlock_holders(&self, need_rights: u64) -> HolderQuery {
        let want_send = (need_rights & RIGHT_SEND) != 0;
        let want_recv = (need_rights & RIGHT_RECV) != 0;
        if !want_send && !want_recv {
            return HolderQuery::Exact {
                tags: [0; HOLDER_INLINE_SLOTS],
                len: 0,
            };
        }
        const MAX_RETRIES: usize = 8;
        for _ in 0..MAX_RETRIES {
            let s1 = self.seq.load(Ordering::Acquire);
            if s1 & 1 != 0 {
                core::hint::spin_loop();
                continue;
            }
            let ov = self.overflow.load(Ordering::Relaxed);
            let mut snap_tags = [0u64; HOLDER_INLINE_SLOTS];
            let mut snap_cnts = [0u32; HOLDER_INLINE_SLOTS];
            for i in 0..HOLDER_INLINE_SLOTS {
                snap_tags[i] = self.slots[i].tag.load(Ordering::Relaxed);
                snap_cnts[i] = self.slots[i].counts.load(Ordering::Relaxed);
            }
            fence(Ordering::Acquire);
            let s2 = self.seq.load(Ordering::Acquire);
            if s1 == s2 {
                if ov {
                    return HolderQuery::Overflow;
                }
                let mut out = [0u64; HOLDER_INLINE_SLOTS];
                let mut len = 0usize;
                for i in 0..HOLDER_INLINE_SLOTS {
                    let t = snap_tags[i];
                    if t == 0 {
                        continue;
                    }
                    let (sc, rc) = AtomicHolderSlot::unpack(snap_cnts[i]);
                    if (want_send && sc > 0) || (want_recv && rc > 0) {
                        out[len] = t;
                        len += 1;
                    }
                }
                return HolderQuery::Exact { tags: out, len };
            }
        }
        HolderQuery::Overflow
    }

    /// 诊断读口：是否已进入保守溢出回退态。
    #[inline]
    pub fn is_overflow(&self) -> bool {
        self.overflow.load(Ordering::Acquire)
    }
}

impl Default for HolderIndex {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn alias_close_preserves_remaining_rights() {
        let idx = HolderIndex::new();
        let p1 = 0x1001u64;
        // 进程 P1 持有两把句柄：h1(SEND|RECV) 与 h2(SEND)
        idx.attach(p1, (RIGHT_SEND | RIGHT_RECV) as u32);
        idx.attach(p1, RIGHT_SEND as u32);
        assert!(idx.query_unlock_holders(RIGHT_SEND).contains(p1));
        assert!(idx.query_unlock_holders(RIGHT_RECV).contains(p1));
        // 关 h1(SEND|RECV) 后：P1 仍持 h2(SEND)，但不再持 RECV
        idx.detach(p1, (RIGHT_SEND | RIGHT_RECV) as u32);
        assert!(idx.query_unlock_holders(RIGHT_SEND).contains(p1));
        assert!(!idx.query_unlock_holders(RIGHT_RECV).contains(p1));
        // 关 h2(SEND) 后：P1 彻底离槽
        idx.detach(p1, RIGHT_SEND as u32);
        assert!(!idx.query_unlock_holders(RIGHT_SEND).contains(p1));
        assert_eq!(
            idx.query_unlock_holders(RIGHT_SEND | RIGHT_RECV),
            HolderQuery::Exact { tags: [0; 4], len: 0 }
        );
    }

    #[test]
    fn slot_reuse_and_fifth_holder_triggers_overflow() {
        let idx = HolderIndex::new();
        for t in 1..=4u64 {
            idx.attach(t, RIGHT_RECV as u32);
        }
        assert!(!idx.is_overflow());
        // 释放 2 号后空槽可被 5 号复用，不溢出
        idx.detach(2, RIGHT_RECV as u32);
        idx.attach(5, RIGHT_RECV as u32);
        assert!(!idx.is_overflow());
        assert!(idx.query_unlock_holders(RIGHT_RECV).contains(5));
        assert!(!idx.query_unlock_holders(RIGHT_RECV).contains(2));
        // 第 5 个同时持有者（6 号）进入溢出保守回退态
        idx.attach(6, RIGHT_SEND as u32);
        assert!(idx.is_overflow());
        assert_eq!(idx.query_unlock_holders(RIGHT_SEND), HolderQuery::Overflow);
    }

    #[test]
    fn differential_oracle_5000_random_ops_exact_parity() {
        let idx = HolderIndex::new();
        // 4 个活跃进程（不触溢出上限），随机执行 insert/dup/transfer/close/drain 5000 步
        let mut oracle: Vec<(u64, u32)> = Vec::new();
        let mut rng: u64 = 0xDEAD_BEEF_CAFE_BABEu64;
        let mut next_u64 = || {
            rng ^= rng >> 12;
            rng ^= rng << 25;
            rng ^= rng >> 27;
            rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        let rights_pool = [
            0u32,
            RIGHT_SEND as u32,
            RIGHT_RECV as u32,
            (RIGHT_SEND | RIGHT_RECV) as u32,
        ];
        for _ in 0..5000 {
            let op = next_u64() % 4;
            if op < 2 || oracle.is_empty() {
                let tag = (next_u64() % 4) + 1;
                let r = rights_pool[(next_u64() % 4) as usize];
                idx.attach(tag, r);
                oracle.push((tag, r));
            } else if op == 2 {
                let pos = (next_u64() as usize) % oracle.len();
                let (tag, r) = oracle.swap_remove(pos);
                idx.detach(tag, r);
            } else {
                // 跨进程迁移：detach(old) + attach(new)
                let pos = (next_u64() as usize) % oracle.len();
                let (old_tag, r) = oracle[pos];
                let new_tag = (next_u64() % 4) + 1;
                idx.detach(old_tag, r);
                idx.attach(new_tag, r);
                oracle[pos] = (new_tag, r);
            }
            for &need in &[RIGHT_SEND, RIGHT_RECV, RIGHT_SEND | RIGHT_RECV] {
                let expected: BTreeSet<u64> = oracle
                    .iter()
                    .filter(|&&(_, r)| (r as u64 & need) != 0)
                    .map(|&(t, _)| t)
                    .collect();
                match idx.query_unlock_holders(need) {
                    HolderQuery::Exact { tags, len } => {
                        let got: BTreeSet<u64> = tags[..len].iter().copied().collect();
                        assert_eq!(got.len(), len, "精确结果集不得有重复 tag");
                        assert_eq!(got, expected, "HolderIndex 与权威句柄表模型必须逐位一致");
                    }
                    HolderQuery::Overflow => panic!("4 进程内不得溢出"),
                }
            }
        }
    }

    #[test]
    fn eight_thread_seqlock_concurrent_reads_never_tear() {
        use std::sync::atomic::AtomicBool as StdBool;
        use std::sync::{Arc, Barrier};
        use std::thread;

        let idx = Arc::new(HolderIndex::new());
        let done = Arc::new(StdBool::new(false));
        let bar = Arc::new(Barrier::new(8));

        // 7 个并发无锁读者：只允许观察到合法 tag（0xA001 或 0xA002）且绝不撕裂出非法 tag
        let mut readers = Vec::new();
        for _ in 0..7 {
            let idx_r = Arc::clone(&idx);
            let done_r = Arc::clone(&done);
            let b = Arc::clone(&bar);
            readers.push(thread::spawn(move || {
                b.wait();
                let mut reads = 0u64;
                while !done_r.load(Ordering::Relaxed) || reads < 500 {
                    if let HolderQuery::Exact { tags, len } =
                        idx_r.query_unlock_holders(RIGHT_SEND | RIGHT_RECV)
                    {
                        assert!(len <= 2);
                        for &t in &tags[..len] {
                            assert!(t == 0xA001 || t == 0xA002, "Seqlock 读出非法撕裂 tag: {t:#x}");
                        }
                    }
                    reads += 1;
                }
                assert!(reads >= 500);
            }));
        }

        // 1 个写者高频交替 attach/detach
        bar.wait();
        for _ in 0..5000 {
            idx.attach(0xA001, RIGHT_SEND as u32);
            idx.attach(0xA002, RIGHT_RECV as u32);
            idx.detach(0xA001, RIGHT_SEND as u32);
            idx.detach(0xA002, RIGHT_RECV as u32);
        }
        done.store(true, Ordering::Release);
        for r in readers {
            r.join().unwrap();
        }
        assert_eq!(
            idx.query_unlock_holders(RIGHT_SEND | RIGHT_RECV),
            HolderQuery::Exact { tags: [0; 4], len: 0 }
        );
    }
}
