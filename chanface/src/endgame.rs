//! Lock Model #62 Wave 2A：无全局锁的通道双端终局原子仲裁协议（`EndgameCoord`）。
//!
//! **问题背景**：通道对 `(A, B)` 互钉保留各 1 枚内部引用（外部引用归零 ⟺ `refs == 1`）。
//! 在 BKL（`KERN_LOCK`）拆解后的多核并发态下，CPU 0 关闭 A 的最后一枚外部句柄（`A.refs: 2→1`）
//! 与 CPU 1 关闭 B 的最后一枚外部句柄（`B.refs: 2→1`）可能同时发生：
//! - 若两端各自读对方 `refs == 1` 后都进入 `endgame_pair` → **致命 double-free**；
//! - 若两核弱序互不可见对方降到 1 → **通道对永久泄漏**。
//!
//! **协议（Dekker `SeqCst` + 低址规范端 CAS 仲裁，零 `unsafe`）**：
//! 每端持有独立 `EndgameCoord(AtomicU8)`，三态单调迁移：
//! `LIVE(0) -> DEAD(1) -> CLAIMED(2)`。
//! 1. 本端外部引用归零时执行 `mark_dead()`（`compare_exchange(LIVE, DEAD, Release, Relaxed)`）
//!    并发出 `fence(SeqCst)` 全序栅栏；
//! 2. 读取对端 `peer.is_dead()`（`Acquire`）与对端 `peer_refs == 1`：
//!    - 若对端仍活或 `peer_refs != 1`，本核退出，由未来降到 1 的对端触发终局；
//!    - 若双端均已 `DEAD`（或对端 `refs == 1`），由地址较小的规范端（`winner = min(a_addr, b_addr)`）
//!      承担唯一 CAS 仲裁：`winner.claim()`（`compare_exchange(DEAD, CLAIMED, AcqRel, Acquire)`）。
//!    - **唯一胜者**返回 `true` 并执行 `endgame_pair`；败者返回 `false` 立即退出，不再触碰两指针。
//!
//! 由 `SeqCst` 栅栏保证两核不可能同时错过对方的 `DEAD` 标志（无泄漏）；由规范端单点
//! `DEAD → CLAIMED` CAS 保证至多一核胜出（无 double-free）。

use core::sync::atomic::{fence, AtomicU8, Ordering};

const STATE_LIVE: u8 = 0;
const STATE_DEAD: u8 = 1;
const STATE_CLAIMED: u8 = 2;

/// 单端点的无锁终局协调器（1 字节原子状态，支持并发双核关闭零 double-free、零泄漏）。
#[derive(Debug)]
pub struct EndgameCoord(AtomicU8);

impl EndgameCoord {
    #[inline]
    pub const fn new() -> Self {
        Self(AtomicU8::new(STATE_LIVE))
    }

    /// 本端外部引用是否已归零（`DEAD` 或 `CLAIMED` 均为真，单调永不清）。
    #[inline]
    pub fn is_dead(&self) -> bool {
        self.0.load(Ordering::Acquire) != STATE_LIVE
    }

    /// 标记本端进入 `DEAD` 态（幂等：`LIVE → DEAD`，已 `DEAD`/`CLAIMED` 不倒退）。
    #[inline]
    pub fn mark_dead(&self) {
        let _ = self.0.compare_exchange(
            STATE_LIVE,
            STATE_DEAD,
            Ordering::Release,
            Ordering::Relaxed,
        );
    }

    /// 尝试抢占本对终局销毁权（仅允许在规范端 `min(self_addr, peer_addr)` 上调用）。
    /// 返回 `true` ⟺ 本核为全系统唯一胜者，须负责排空双队列、拆环并双释放；
    /// 返回 `false` ⟺ 对核已胜出（或尚非终局），本核须立刻退出不再解引用两指针。
    #[inline]
    fn try_claim(&self) -> bool {
        self.0
            .compare_exchange(STATE_DEAD, STATE_CLAIMED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// 完整双端终局到达步：
    /// 1. 置本端 `DEAD` + `SeqCst` 全序栅栏；
    /// 2. 检验对端是否已无外部引用（`peer_refs == 1`）或已置 `DEAD`；
    /// 3. 若可终局，确保对端亦置 `DEAD`（覆盖经未被钩路径归零的角落），然后在规范端
    ///    （`self_addr <= peer_addr ? self : peer`）做单点 `DEAD → CLAIMED` CAS 仲裁。
    ///
    /// 返回 `true` 当且仅当本核赢得唯一销毁权。
    #[inline]
    pub fn arrive_and_try_claim(
        &self,
        self_addr: usize,
        peer: &Self,
        peer_addr: usize,
        peer_refs: usize,
    ) -> bool {
        self.mark_dead();
        // Dekker 全序栅栏：保证本端 `DEAD` 写对对核可见，先于下方读对端 `peer_refs`/`is_dead`。
        fence(Ordering::SeqCst);
        if peer_refs != 1 && !peer.is_dead() {
            return false;
        }
        // 对端可能经未被钩的归零角落到达 refs==1 尚未置 DEAD，先幂等置 DEAD 再由规范端 CAS。
        peer.mark_dead();
        let arbiter = if self_addr <= peer_addr { self } else { peer };
        arbiter.try_claim()
    }
}

impl Default for EndgameCoord {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequential_close_last_one_wins() {
        let a = EndgameCoord::new();
        let b = EndgameCoord::new();
        assert!(!a.is_dead());
        assert!(!b.is_dead());
        // A 先归零（B 仍有外部引用 peer_refs = 2）：A 只标 DEAD，不触发终局
        assert!(!a.arrive_and_try_claim(0x1000, &b, 0x2000, 2));
        assert!(a.is_dead());
        assert!(!b.is_dead());
        // B 后归零（A 仅剩互钉 peer_refs = 1）：B 赢得唯一终局权
        assert!(b.arrive_and_try_claim(0x2000, &a, 0x1000, 1));
        assert!(b.is_dead());
        // 重复到达幂等拒绝（绝不 double-free）
        assert!(!a.arrive_and_try_claim(0x1000, &b, 0x2000, 1));
        assert!(!b.arrive_and_try_claim(0x2000, &a, 0x1000, 1));
    }

    #[test]
    fn concurrent_dual_close_exactly_one_winner() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::{Arc, Barrier};
        use std::thread;

        struct Pair {
            a: EndgameCoord,
            b: EndgameCoord,
            a_refs: AtomicUsize,
            b_refs: AtomicUsize,
        }

        const ROUNDS: usize = 10_000;
        let bar = Arc::new(Barrier::new(2));
        for _ in 0..ROUNDS {
            let pair = Arc::new(Pair {
                a: EndgameCoord::new(),
                b: EndgameCoord::new(),
                a_refs: AtomicUsize::new(2),
                b_refs: AtomicUsize::new(2),
            });
            let wins = Arc::new(AtomicUsize::new(0));

            let p1 = Arc::clone(&pair);
            let w1 = Arc::clone(&wins);
            let b1 = Arc::clone(&bar);
            let t1 = thread::spawn(move || {
                b1.wait();
                p1.a_refs.fetch_sub(1, Ordering::Release);
                fence(Ordering::SeqCst);
                let peer_refs = p1.b_refs.load(Ordering::Acquire);
                let a_addr = (&p1.a as *const EndgameCoord) as usize;
                let b_addr = (&p1.b as *const EndgameCoord) as usize;
                if p1.a.arrive_and_try_claim(a_addr, &p1.b, b_addr, peer_refs) {
                    w1.fetch_add(1, Ordering::Relaxed);
                }
            });

            bar.wait();
            pair.b_refs.fetch_sub(1, Ordering::Release);
            fence(Ordering::SeqCst);
            let peer_refs = pair.a_refs.load(Ordering::Acquire);
            let a_addr = (&pair.a as *const EndgameCoord) as usize;
            let b_addr = (&pair.b as *const EndgameCoord) as usize;
            if pair.b.arrive_and_try_claim(b_addr, &pair.a, a_addr, peer_refs) {
                wins.fetch_add(1, Ordering::Relaxed);
            }

            t1.join().unwrap();
            assert_eq!(
                wins.load(Ordering::Acquire),
                1,
                "双核并发关闭通道对须恰有一核赢得终局权（0=泄漏、2=double-free）"
            );
        }
    }

    // 对端经未被钩的角落归零：refs 已是 1、却从未调过 arrive（仍是 LIVE）。这一核必须先把
    // 对端置 DEAD 再仲裁——规范端若恰是对端（低址），少这一步就没人能赢，通道对泄漏。
    #[test]
    fn unhooked_peer_zeroing_with_peer_as_arbiter_still_wins() {
        use core::sync::atomic::Ordering;
        let a = EndgameCoord::new(); // 低址端 = 规范仲裁端
        let b = EndgameCoord::new();
        assert!(!a.is_dead());
        assert!(
            b.arrive_and_try_claim(0x2000, &a, 0x1000, 1),
            "peer_refs == 1 而对端仍 LIVE 时须照样走到仲裁并胜出"
        );
        assert!(a.is_dead());
        // 白盒：仲裁落在低址的规范端上——CLAIMED 在 a，b 停在 DEAD。
        assert_eq!(a.0.load(Ordering::SeqCst), STATE_CLAIMED);
        assert_eq!(b.0.load(Ordering::SeqCst), STATE_DEAD);
        // 对端迟到：落败，两端状态都不动。
        assert!(!a.arrive_and_try_claim(0x1000, &b, 0x2000, 1));
        assert_eq!(a.0.load(Ordering::SeqCst), STATE_CLAIMED);
        assert_eq!(b.0.load(Ordering::SeqCst), STATE_DEAD);
    }

    // is_dead 对 DEAD 与 CLAIMED 都为真，且单调：已 CLAIMED 的端再 mark_dead 不倒退。
    #[test]
    fn is_dead_covers_claimed_and_state_never_regresses() {
        use core::sync::atomic::Ordering;
        let a = EndgameCoord::new();
        let b = EndgameCoord::new();
        assert!(!a.is_dead());
        a.mark_dead();
        assert!(a.is_dead(), "DEAD 算已死");
        assert!(b.arrive_and_try_claim(0x2000, &a, 0x1000, 1));
        assert_eq!(a.0.load(Ordering::SeqCst), STATE_CLAIMED);
        assert!(a.is_dead(), "CLAIMED 也算已死");
        a.mark_dead();
        assert_eq!(a.0.load(Ordering::SeqCst), STATE_CLAIMED, "mark_dead 不把 CLAIMED 拉回 DEAD");
        assert!(a.is_dead());
    }

    // peer_refs 的判据恰是「等于 1」：对端没置 DEAD 时，0 与 2 及以上都只标本端、不碰对端。
    #[test]
    fn peer_refs_predicate_is_exactly_one() {
        use core::sync::atomic::Ordering;
        for refs in [0usize, 2, 3, usize::MAX] {
            let a = EndgameCoord::new();
            let b = EndgameCoord::new();
            assert!(!b.arrive_and_try_claim(0x2000, &a, 0x1000, refs), "peer_refs={refs}");
            assert!(b.is_dead(), "peer_refs={refs}：本端照常置 DEAD");
            assert!(!a.is_dead(), "peer_refs={refs}：对端不动");
            assert_eq!(a.0.load(Ordering::SeqCst), STATE_LIVE, "peer_refs={refs}");
        }
    }
}
