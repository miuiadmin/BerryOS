//! 公平 FIFO Ticket 自旋锁与泛型 RAII 类型安全锁（#62 Lock-Model Wave 1）：
//! sched 侧结构锁族的底座原语。
//!
//! **零依赖纪律（义务⑦）**：不引 HAL、不引外部 crate、不经 `KLOCK_OPS`——纯
//! `core`，可 `const` 初始化（static / `Runqueue::new` 组合用）。
//!
//! **FIFO Ticket 升级（替代早期非公平 TTAS `AtomicBool`）**：
//! - **严格 FIFO 公平**：`next.fetch_add(1, Relaxed)` 分配递增票号，自旋者只读轮询
//!   `serving.load(Acquire)`，消除 Prime/Big/Mid/Little 异构核心下的慢核饥饿；
//! - **自旋零总线写流量**：等待循环仅共享态读加载 + `core::hint::spin_loop()`；
//! - **64B 缓存行独占**：`#[repr(C, align(64))]` 隔离 `SLEEPQ_LOCK`/`REAPQ_LOCK`/
//!   `Runqueue` 内嵌锁等相邻静态结构的伪共享；
//! - **wait-free `try_acquire`**：单次 CAS 仅在 `next == serving` 空闲态领票，保持
//!   `try_rq_lock` 在 tick 上下文永不阻塞、永不加入忙等环的安全语义。
//!
//! **调用方纪律**：①取放须在 IRQ 屏蔽窗内（既有 SLEEPQ/RQ 面契约——雷 2
//! 判例；否则同核 IRQ 重入再取 = 自死锁）；②不可重入（Ticket 锁非递归——
//! 重叠窗须用 `_locked` 内层分层，不长第二套序列）；③持窗内禁切换（终态
//! 立法——c-2a 起 `block_current` 在切点前释放）。

use core::cell::UnsafeCell;
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::{AtomicU32, Ordering};

// 探针族退役刀（2026-11-19）：S-6 ③b 自旋看门狗（SPIN_BARK 函数指针槽 +
// set_spin_bark 安装 + acquire 内层 2^23 计数 bark 分支）随 spin_bark 全族
// 退役——「spin!」行宿主零消费者。

/// 64B 缓存行对齐的公平 FIFO Ticket 自旋锁。
///
/// `next == serving` 表示空闲；`next.wrapping_sub(serving)` 表示当前持锁与排队总数。
#[repr(C, align(64))]
pub struct SpinLock {
    next: AtomicU32,
    serving: AtomicU32,
}

const _: () = assert!(core::mem::align_of::<SpinLock>() == 64);
const _: () = assert!(core::mem::size_of::<SpinLock>() == 64);

impl SpinLock {
    /// const 构造（static / `Runqueue::new` 组合用）。
    #[inline]
    pub const fn new() -> Self {
        SpinLock {
            next: AtomicU32::new(0),
            serving: AtomicU32::new(0),
        }
    }

    /// 公平 FIFO 取锁：`fetch_add(1, Relaxed)` 领取唯一票号，随后只读轮询
    /// `serving.load(Acquire)` 直至轮到本票——在异构核上严格按先来先得顺序入锁，
    /// 且自旋期零总线写流量。
    #[inline]
    pub fn acquire(&self) {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        while self.serving.load(Ordering::Acquire) != ticket {
            core::hint::spin_loop();
        }
    }

    /// 非阻塞取锁（F3——SMP-01 §3.3）：无等待单次 CAS，仅在 `next == serving`
    /// 空闲态原子领票成功返 `true`；若已有持锁者或排队者立即返 `false`——**不自旋
    /// 不等待**。消费面 = tick 上下文的 band 环扫 try 窗（`sched::try_rq_lock`）：
    /// tick 面取 RQ 锁有实测 wedge 判例（SVC 窗预持双 RQ 跨核忙等 + tick 抢锁成环
    /// ——sched.rs `Fair::tick` 调用点注沿革），自旋形态被禁；try 形**永不阻塞 ⇒
    /// 永不加入忙等环**，失败只让调用方迟一轮（skip 语义归调用侧）。
    #[inline]
    pub fn try_acquire(&self) -> bool {
        let cur = self.serving.load(Ordering::Acquire);
        self.next
            .compare_exchange(
                cur,
                cur.wrapping_add(1),
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .is_ok()
    }

    /// 放锁：推进 `serving`（`Release` 写回）唤醒下一顺位持票者。
    #[inline]
    pub fn release(&self) {
        let cur = self.serving.load(Ordering::Relaxed);
        self.serving.store(cur.wrapping_add(1), Ordering::Release);
    }
}

impl Default for SpinLock {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

/// 泛型 RAII 类型安全自旋锁（#62 Lock-Model Wave 1）：将 64B 缓存行对齐的公平
/// FIFO [`SpinLock`] 与受保护数据 [`UnsafeCell<T>`] 封装为一个类型单元。
///
/// - **缓存行隔离**：`lock` 独占首条 64B 缓存行，`data` 自下一缓存行起始，消除自旋
///   核轮询 `serving` 与持锁核改写受保护数据的伪共享；
/// - **零 `unsafe` 消费面**：调用方通过 [`Self::lock`] / [`Self::try_lock`] 获取
///   [`SpinLockGuard`]，经 `Deref`/`DerefMut` 安全访问并在作用域退出/早退时自动放锁。
///
/// **调用方纪律**：本类型不触 `DAIF`（保持 `sched/src/spin.rs` 零 HAL 依赖），调用方
/// 仍须在 IRQ 屏蔽窗内取放并禁止持锁切换；需自动保存/屏蔽/恢复 `DAIF` 与 `lockdep`
/// 锁秩执法时，请使用 `berry_hal_aarch64::kern_lock::IrqSpinLock<T, R>`。
#[repr(C)]
pub struct TypedSpinLock<T> {
    lock: SpinLock,
    data: UnsafeCell<T>,
}

// SAFETY: `TypedSpinLock<T>` 通过公平 FIFO Ticket 互斥锁保证同一时刻至多一个执行流持有
// `&mut T`；只要 `T: Send`，跨核/多线程共享 `&TypedSpinLock<T>` 并顺序访问/替换 `T` 安全。
unsafe impl<T: Send> Sync for TypedSpinLock<T> {}
// SAFETY: 移动 `TypedSpinLock<T>` 仅转移其内部 `T` 的所有权（`SpinLock` 为纯原子类型），
// 故 `T: Send` 即充分保证安全。
unsafe impl<T: Send> Send for TypedSpinLock<T> {}

impl<T> TypedSpinLock<T> {
    /// const 构造（static / 结构体内嵌组合用）。
    #[inline]
    pub const fn new(val: T) -> Self {
        TypedSpinLock {
            lock: SpinLock::new(),
            data: UnsafeCell::new(val),
        }
    }

    /// 阻塞取锁（公平 FIFO Ticket），返回自动放锁的 [`SpinLockGuard`]。
    #[inline]
    pub fn lock(&self) -> SpinLockGuard<'_, T> {
        self.lock.acquire();
        SpinLockGuard {
            lock: self,
            _not_send: PhantomData,
        }
    }

    /// 非阻塞单次 CAS 尝试取锁；空闲时返回 `Some(guard)`，否则立即返回 `None`。
    #[inline]
    pub fn try_lock(&self) -> Option<SpinLockGuard<'_, T>> {
        if self.lock.try_acquire() {
            Some(SpinLockGuard {
                lock: self,
                _not_send: PhantomData,
            })
        } else {
            None
        }
    }

    /// 持有 `&mut Self` 独占借用时免锁获取内部数据的可变引用。
    #[inline]
    pub fn get_mut(&mut self) -> &mut T {
        self.data.get_mut()
    }

    /// 消耗锁并取出内部受保护值。
    #[inline]
    pub fn into_inner(self) -> T {
        self.data.into_inner()
    }
}

impl<T: Default> Default for TypedSpinLock<T> {
    #[inline]
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// [`TypedSpinLock<T>`] 的 RAII 持锁守卫：提供安全的 [`Deref`]/[`DerefMut`] 访问，
/// 并在 [`Drop`] 时自动释放底层 Ticket 锁；内嵌 `PhantomData<*const ()>` 强制 `!Send`，
/// 防止持锁守卫跨核/跨线程移交。
pub struct SpinLockGuard<'a, T> {
    lock: &'a TypedSpinLock<T>,
    _not_send: PhantomData<*const ()>,
}

// SAFETY: 当 `T: Sync` 时，共享 `&SpinLockGuard<'a, T>` 仅允许通过 `Deref` 获得 `&T`；
// 守卫本身因 `_not_send: PhantomData<*const ()>` 维持 `!Send`，确保放锁恒在取锁本核完成。
unsafe impl<T: Sync> Sync for SpinLockGuard<'_, T> {}

impl<T> Deref for SpinLockGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: 守卫存活期间调用方独占持有 `self.lock.lock`，不存在其他可变或竞争访问。
        unsafe { &*self.lock.data.get() }
    }
}

impl<T> DerefMut for SpinLockGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: `&mut self` 与本核独占持锁共同保证对 `UnsafeCell<T>` 的唯一可变借用。
        unsafe { &mut *self.lock.data.get() }
    }
}

impl<T> Drop for SpinLockGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.lock.lock.release();
    }
}
