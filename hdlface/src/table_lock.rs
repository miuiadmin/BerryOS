//! Lock Model #62 Wave 2A：每进程 `HandleTable` 64B 公平队列锁与跨表规范序双锁协议（零 `unsafe`）。
//!
//! **问题背景**：按 Wave 2 在 `berry-svcface` 确立的 `FineLockDomain::PerProcessHandleTable`
//! 拆锁计划，Wave 3 将把 46/54 号系统调用迁离全局 `KERN_LOCK`。跨进程句柄迁移（如
//! `channel_send` 随行句柄迁移、`process_start` bootstrap 移交）可能同时操作两张进程
//! `HandleTable`：
//! - 若 CPU 0 按 `(T1 → T2)` 取双表锁而 CPU 1 同时按 `(T2 → T1)` 取双表锁 → **经典 AB-BA 死锁**；
//! - 若调用方对同一张表调用双锁（同进程自发通道迁移 `T1 == T1`）未去重 → **同核自死锁**。
//!
//! **方案（单源规范地址升序 + 去重 + 严格 LIFO 逆序放锁）**：
//! - [`TableTicketLock`]：`#[repr(C, align(64))]` 公平 FIFO Ticket 自旋锁（与 Wave 1/2 全核
//!   公平锁语义一致，编译期断言 64 字节对齐消除跨进程伪共享）；
//! - [`dual_table_order`]：按指针地址严格升序排序并在 `a == b` 时折叠为单锁（[`DualTableOrder::Same`]）；
//! - [`lock_table_pair`]：返回 RAII [`DualTableGuard`]，按升序取锁、析构按严格逆序放锁，
//!   在任意核数并发交叉迁移下数学杜绝 AB-BA 死锁与同表自死锁。

use core::marker::PhantomData;
use core::sync::atomic::{AtomicU32, Ordering};

/// 64B 缓存行对齐的每进程 `HandleTable` 公平 FIFO Ticket 自旋锁（零 `unsafe`）。
#[repr(C, align(64))]
#[derive(Debug)]
pub struct TableTicketLock {
    next: AtomicU32,
    serving: AtomicU32,
}

const _: () = assert!(core::mem::size_of::<TableTicketLock>() == 64);
const _: () = assert!(core::mem::align_of::<TableTicketLock>() == 64);

impl TableTicketLock {
    #[inline]
    pub const fn new() -> Self {
        Self {
            next: AtomicU32::new(0),
            serving: AtomicU32::new(0),
        }
    }

    /// 公平 FIFO 排队取锁，返回 `!Send` RAII 守卫。
    #[inline]
    pub fn lock(&self) -> TableLockGuard<'_> {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        while self.serving.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
        TableLockGuard {
            lock: self,
            _not_send: PhantomData,
        }
    }

    /// 非阻塞单 CAS 试取锁（仅在当前队空时成功）。
    #[inline]
    pub fn try_lock(&self) -> Option<TableLockGuard<'_>> {
        let cur = self.serving.load(Ordering::Relaxed);
        if self
            .next
            .compare_exchange(cur, cur.wrapping_add(1), Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            Some(TableLockGuard {
                lock: self,
                _not_send: PhantomData,
            })
        } else {
            None
        }
    }

    /// 诊断只读：当前是否有核持锁或排队。
    #[inline]
    pub fn is_locked(&self) -> bool {
        self.next.load(Ordering::Relaxed) != self.serving.load(Ordering::Relaxed)
    }

    #[inline]
    fn unlock_raw(&self) {
        let next_serving = self.serving.load(Ordering::Relaxed).wrapping_add(1);
        self.serving.store(next_serving, Ordering::Release);
    }
}

impl Default for TableTicketLock {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// 单表 RAII 守卫（强制 `!Send`，防跨核异线程放锁）。
#[must_use]
pub struct TableLockGuard<'a> {
    lock: &'a TableTicketLock,
    _not_send: PhantomData<*const ()>,
}

impl Drop for TableLockGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.lock.unlock_raw();
    }
}

/// 双表规范锁序结果（纯值域投影，供单源验证与测试）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DualTableOrder {
    /// 两端指向同一张表：仅取单锁，防同核自死锁。
    Same(usize),
    /// 两张不同表：先取低址 `first`，再取高址 `second`（`first < second`）。
    Ordered { first: usize, second: usize },
}

/// 计算两张句柄表地址的全局唯一规范取锁序（严格升序 + 同址去重）。
#[inline]
pub const fn dual_table_order(a: usize, b: usize) -> DualTableOrder {
    if a == b {
        DualTableOrder::Same(a)
    } else if a < b {
        DualTableOrder::Ordered { first: a, second: b }
    } else {
        DualTableOrder::Ordered { first: b, second: a }
    }
}

/// 双表 RAII 守卫：按规范升序持有 1 或 2 把 `TableTicketLock`，析构时按严格 LIFO 逆序释放。
#[must_use]
pub struct DualTableGuard<'a> {
    first: &'a TableTicketLock,
    second: Option<&'a TableTicketLock>,
    _not_send: PhantomData<*const ()>,
}

impl Drop for DualTableGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        // 严格 LIFO 逆序释放：先放高址 `second`，再放低址 `first`。
        if let Some(s) = self.second {
            s.unlock_raw();
        }
        self.first.unlock_raw();
    }
}

/// 按全局规范地址升序同时锁定两张 `HandleTable`（同表自动去重防自死锁）。
#[inline]
pub fn lock_table_pair<'a>(
    a: &'a TableTicketLock,
    b: &'a TableTicketLock,
) -> DualTableGuard<'a> {
    let addr_a = (a as *const TableTicketLock) as usize;
    let addr_b = (b as *const TableTicketLock) as usize;
    match dual_table_order(addr_a, addr_b) {
        DualTableOrder::Same(_) => {
            core::mem::forget(a.lock());
            DualTableGuard {
                first: a,
                second: None,
                _not_send: PhantomData,
            }
        }
        DualTableOrder::Ordered { first, .. } => {
            let (lo, hi) = if first == addr_a { (a, b) } else { (b, a) };
            core::mem::forget(lo.lock());
            core::mem::forget(hi.lock());
            DualTableGuard {
                first: lo,
                second: Some(hi),
                _not_send: PhantomData,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 锁用例的看门狗时长。锁机械坏掉时的失败形是「自旋不退」而不是断言失败——没有
    /// 看门狗，整份测试二进制挂死到外部超时，报不出是哪条锁律坏了。整份单测正常
    /// 10 毫秒量级跑完；取 30 秒是留给宿主高载（合龙火车、CI 排队）的余量，不该误报。
    const WATCHDOG: core::time::Duration = core::time::Duration::from_secs(30);

    fn watchdog_timeout(what: &str) -> ! {
        panic!("table_lock 看门狗 {WATCHDOG:?} 超时：{what}——锁不放或自死锁（挂死形）")
    }

    /// 把 `f` 放到独立线程里跑并等它回话：超时、断言失败都在调用线程报红（断言的
    /// 原文照带）。真挂死的被看护线程不 join，随测试进程退出一起结束。
    fn under_watchdog<T: Send + 'static>(
        what: &'static str,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> T {
        use std::panic::{catch_unwind, AssertUnwindSafe};
        use std::sync::mpsc;

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(catch_unwind(AssertUnwindSafe(f)));
        });
        match rx.recv_timeout(WATCHDOG) {
            Ok(Ok(v)) => v,
            Ok(Err(payload)) => {
                let msg = payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "（非字符串 panic 载荷）".to_string());
                panic!("{what}：{msg}")
            }
            Err(mpsc::RecvTimeoutError::Timeout) => watchdog_timeout(what),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                panic!("table_lock 看门狗：被看护的线程没回话就退出了——{what}")
            }
        }
    }

    #[test]
    fn dual_order_canonical_and_dedup() {
        assert_eq!(dual_table_order(0x1000, 0x1000), DualTableOrder::Same(0x1000));
        assert_eq!(
            dual_table_order(0x1000, 0x2000),
            DualTableOrder::Ordered { first: 0x1000, second: 0x2000 }
        );
        assert_eq!(
            dual_table_order(0x2000, 0x1000),
            DualTableOrder::Ordered { first: 0x1000, second: 0x2000 }
        );
    }

    #[test]
    fn single_try_lock_and_same_pair_no_self_deadlock() {
        use std::sync::Arc;

        let lk = Arc::new(TableTicketLock::new());
        assert!(!lk.is_locked());
        {
            let g = lk.try_lock().expect("空锁 try_lock 必成");
            assert!(lk.is_locked());
            assert!(lk.try_lock().is_none(), "持锁态 try_lock 必拒");
            drop(g);
        }
        assert!(!lk.is_locked());
        // 同表双锁自动去重，绝不自死锁
        under_watchdog("同表双锁（lock_table_pair 去重）", {
            let lk = Arc::clone(&lk);
            move || {
                let _dg = lock_table_pair(&lk, &lk);
                assert!(lk.is_locked());
            }
        });
        assert!(!lk.is_locked());
    }

    #[test]
    fn eight_thread_cross_transfer_no_deadlock_no_tear() {
        use std::cell::UnsafeCell;
        use std::sync::{Arc, Barrier, mpsc};
        use std::thread;
        use std::time::Instant;

        struct BankTable {
            lock: TableTicketLock,
            balance: UnsafeCell<i64>,
        }
        // SAFETY: `balance` 仅在持有 `self.lock`（或 `lock_table_pair`）期间读写。
        unsafe impl Sync for BankTable {}

        let tables: Arc<[BankTable; 4]> = Arc::new(core::array::from_fn(|_| BankTable {
            lock: TableTicketLock::new(),
            balance: UnsafeCell::new(100_000),
        }));
        let bar = Arc::new(Barrier::new(8));
        let (done_tx, done_rx) = mpsc::channel::<()>();
        for tid in 0..8usize {
            let tbls = Arc::clone(&tables);
            let b = Arc::clone(&bar);
            let done = done_tx.clone();
            thread::spawn(move || {
                b.wait();
                for step in 0..2500usize {
                    // 故意构造反序交叉：(i, j) 与 (j, i) 及同表 (i, i) 高频碰撞
                    let i = (tid + step) & 3;
                    let j = (tid ^ (step >> 1)) & 3;
                    let _g = lock_table_pair(&tbls[i].lock, &tbls[j].lock);
                    if i != j {
                        // SAFETY: 已按规范升序同时独占持有两表锁。
                        unsafe {
                            *tbls[i].balance.get() -= 1;
                            *tbls[j].balance.get() += 1;
                        }
                    } else {
                        // 同表去重验证：读-改-写总和不变
                        unsafe {
                            let v = *tbls[i].balance.get();
                            *tbls[i].balance.get() = v;
                        }
                    }
                }
                let _ = done.send(());
            });
        }
        drop(done_tx);
        // 不 join：工作线程若卡在锁里，看门狗到点报红而不是整份测试二进制挂死。
        let deadline = Instant::now() + WATCHDOG;
        let mut finished = 0usize;
        while finished < 8 {
            match done_rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(()) => finished += 1,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    watchdog_timeout(&format!("8 线程交叉双锁只有 {finished}/8 个线程跑完"))
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => panic!(
                    "8 线程交叉双锁：只有 {finished}/8 个线程回话，其余提前退出"
                ),
            }
        }
        let mut total = 0i64;
        for t in tables.iter() {
            assert!(!t.lock.is_locked());
            total += unsafe { *t.balance.get() };
        }
        assert_eq!(total, 400_000, "8 线程 20000 次交叉双锁转账总额须严格守恒");
    }

    // 确定性钉板（用例体整个在看门狗线程里跑）：u32::MAX 票号回绕后 lock / try_lock /
    // is_locked 照常收敛；异表双锁只锁目标两把表、析构后放净；同表双锁析构后恰放一次。
    #[test]
    fn ticket_wrap_and_pair_lock_complete_under_watchdog() {
        under_watchdog("票号回绕与双锁集合", || {
            // 1. 票号跨越 u32::MAX -> 0 回绕。
            let lk = TableTicketLock {
                next: AtomicU32::new(u32::MAX),
                serving: AtomicU32::new(u32::MAX),
            };
            assert!(!lk.is_locked());
            {
                let _g = lk.lock();
                assert!(lk.is_locked());
                assert!(lk.try_lock().is_none());
            }
            assert!(!lk.is_locked());
            assert_eq!(lk.next.load(Ordering::Relaxed), 0);
            assert_eq!(lk.serving.load(Ordering::Relaxed), 0);
            {
                let _g = lk.try_lock().expect("回绕到 0 后 try_lock 须成功");
                assert!(lk.is_locked());
            }
            assert!(!lk.is_locked());

            // 2. 异表双锁（正反两序）：只锁两把目标表、不动第三表，析构后双表均放净。
            let a = TableTicketLock::new();
            let b = TableTicketLock::new();
            let c = TableTicketLock::new();
            for (x, y) in [(&a, &b), (&b, &a)] {
                let g = lock_table_pair(x, y);
                assert!(a.is_locked() && b.is_locked() && !c.is_locked());
                assert!(a.try_lock().is_none() && b.try_lock().is_none());
                drop(g);
                assert!(!a.is_locked() && !b.is_locked());
            }
            // 同表双锁：析构后可立即再次 try_lock（无双放错位、无自死锁）。
            {
                let _g = lock_table_pair(&a, &a);
                assert!(a.is_locked());
            }
            assert!(a.try_lock().is_some());
        });
    }
}
