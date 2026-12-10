//! Scheduler v2.1：`FrameToken` 端到端截止期实时借用池 + LTPO 焦点帧组 PID。
//!
//! 判定律与无锁状态机单源在 `berry-sliceface`（`sliceface/src/lib.rs`，host 可测钉板，
//! `#![forbid(unsafe_code)]`）；本模块承担内核侧全局固定槽位实例（64 槽、默认 24ms
//! 并发图形实时预算上限）与焦点帧组 PID 全局原子状态包装。
//!
//! 并发与静态纪律：
//! - 零 `static mut`、零 `UnsafeCell`、零堆分配、零浮点——全部全局状态纯原子落地，
//!   `tools/writable_globals.py --check` 零新增条目；
//! - `FRAME_POOL` 全部热路径操作纯无锁 CAS；
//! - `report_frame_timing` 与 `reset_focus_pid` 以 `hal::irq_save() + hal::disable_irq()`
//!   加 [`crate::spin::SpinLock`] 保护原子字段快照读写，遵守 `SpinLock` IRQ 屏蔽窗契约。

use berry_hal_aarch64 as hal;
use core::sync::atomic::{AtomicI64, AtomicU32, AtomicU64, Ordering};

use crate::spin::SpinLock;

pub use berry_sliceface::{
    AccountResult, FRAME_TOKEN_NONE, FrameGroupPid, FrameTokenErr, FrameTokenPool, TokenState,
    pack_handle, unpack_handle,
};

/// 全局 `FrameToken` 预算池槽位数。
pub const FRAME_POOL_SLOTS: usize = 64;

/// 全局 `FrameToken` 并发实时预算总额上限（默认 24ms = `24_000_000` ns）。
pub const DEFAULT_POOL_BUDGET_CAP_NS: u64 = 24_000_000;

/// 全局图形实时 `FrameToken` 预算池（纯原子无锁实现，零 `static mut`）。
static FRAME_POOL: FrameTokenPool<FRAME_POOL_SLOTS> =
    FrameTokenPool::new(DEFAULT_POOL_BUDGET_CAP_NS);

/// Lock Model #62 Wave 2F：将焦点帧组热读输出 `(uclamp_min: u32, open_up: bool)` 打包进
/// 独立 64B 缓存行的单枚 `AtomicU64`（低 32 位 = `uclamp_min`，bit 32 = `open_up`）：
/// 1. 彻底消除跨核调度热路径同时读取 `uclamp_min` 与 `open_up` 的撕裂窗口；
/// 2. 将高频只读输出与写侧 `PID_LOCK` 隔离到不同 64B 缓存行，消除每次 VSync 上报引发的跨核失效。
#[repr(align(64))]
struct AlignedFocusOut(AtomicU64);

#[inline]
const fn pack_focus(uclamp_min: u32, open_up: bool) -> u64 {
    (uclamp_min as u64) | ((open_up as u64) << 32)
}

#[inline]
const fn unpack_focus(packed: u64) -> (u32, bool) {
    ((packed & 0xFFFF_FFFF) as u32, (packed >> 32) != 0)
}

static FOCUS_PACKED: AlignedFocusOut = AlignedFocusOut(AtomicU64::new(0));

/// 保护焦点 `FrameGroupPid` 多字段原子读-改-写的 IRQ 安全自旋锁（独立 64B 缓存行）。
#[repr(align(64))]
struct AlignedPidLock(SpinLock);

static PID_LOCK: AlignedPidLock = AlignedPidLock(SpinLock::new());
static PID_TARGET_PERIOD_NS: AtomicU64 = AtomicU64::new(0);
static PID_UCLAMP_MIN: AtomicU32 = AtomicU32::new(0);
static PID_INTEGRAL_ERR: AtomicI64 = AtomicI64::new(0);
static PID_PREV_ERR: AtomicI64 = AtomicI64::new(0);
static PID_MISS_STREAK: AtomicU32 = AtomicU32::new(0);
static PID_EASY_STREAK: AtomicU32 = AtomicU32::new(0);

/// 从全局图形实时预算池铸造一枚单拍 `FrameToken`，返回槽位号（`0..64`）。
#[inline]
pub fn mint(
    vsync_deadline_ns: u64,
    budget_ns: u64,
    cluster_mask: u32,
    now_ns: u64,
) -> Result<u16, FrameTokenErr> {
    FRAME_POOL.mint(vsync_deadline_ns, budget_ns, cluster_mask, now_ns)
}

/// 在受贷线程接收令牌句柄入表瞬间激活令牌并绑定 `target_tid`，返回 `vsync_deadline_ns`。
#[inline]
pub fn activate(slot: u16, target_tid: u64, now_ns: u64) -> Result<u64, FrameTokenErr> {
    FRAME_POOL.activate(slot, target_tid, now_ns)
}

/// 核销令牌（`Minted` 撤销或 `Active` 正常提交核销），单赢家返还预算一次并释放槽位。
#[inline]
pub fn redeem(slot: u16, now_ns: u64) -> Result<(), FrameTokenErr> {
    FRAME_POOL.redeem(slot, now_ns)
}

/// 调度器 tick 记账：若 `tid` 持有活跃 `FrameToken`，扣减 `delta_ns` 并检查预算耗尽或越期。
/// 返回 `true` 表示已触发自动剥离（`Active → Expired`，防恶意 UI 死循环霸占 EDF）。
#[inline]
pub fn account_running(tid: u64, delta_ns: u64, now_ns: u64) -> bool {
    let Some((slot, _deadline, _mask)) = FRAME_POOL.active_for_tid(tid) else {
        return false;
    };
    FRAME_POOL.account_and_check(slot, delta_ns, now_ns)
}

/// 按已知槽位号直接记账并检查自动剥离（调用方已缓存 `slot` 时免扫描）。
#[inline]
pub fn account_slot(slot: u16, delta_ns: u64, now_ns: u64) -> bool {
    FRAME_POOL.account_and_check(slot, delta_ns, now_ns)
}

/// 获取槽位当前 `Minted` 或 `Active` 令牌的跨代防 ABA 句柄（越界或终态返回 `None`）。
#[inline]
pub fn handle_of(slot: u16) -> Option<u64> {
    FRAME_POOL.handle_of(slot)
}

/// 按跨代句柄直接记账并检查自动剥离（严格 IRQ 安全、零自旋、免疫槽位复用 ABA）。
#[inline]
pub fn account_handle(handle: u64, delta_ns: u64, now_ns: u64) -> AccountResult {
    FRAME_POOL.account_handle(handle, delta_ns, now_ns)
}

/// 按跨代句柄撤销令牌（仅当 `state_gen` epoch 严格匹配时迁入 `Expired` 并退还预算，
/// 绝不触碰已被回收复用给其他任务的槽位）。
#[inline]
pub fn revoke_handle(handle: u64, now_ns: u64) -> bool {
    FRAME_POOL.revoke_handle(handle, now_ns)
}

/// 全池清扫已越过 `vsync_deadline_ns` 的未激活 `Minted` 与活跃 `Active` 令牌，
/// 返回本次清扫并返还预算的令牌数。
#[inline]
pub fn sweep_expired(now_ns: u64) -> u32 {
    FRAME_POOL.sweep_expired(now_ns)
}

/// 撤销指定任务当前持有的活跃 `FrameToken`（任务退出/冻结/顶替钩子用）。
#[inline]
pub fn supersede_for_task(tid: u64) {
    FRAME_POOL.supersede_for_tid(tid);
}

/// 查询任务 `tid` 当前持有的活跃令牌：`Some((slot, vsync_deadline_ns, cluster_mask))`。
#[inline]
pub fn active_for_task(tid: u64) -> Option<(u16, u64, u32)> {
    FRAME_POOL.active_for_tid(tid)
}

/// 查询全局预算池当前剩余可铸造预算（纳秒）。
#[inline]
pub fn pool_budget_rem_ns() -> u64 {
    FRAME_POOL.pool_budget_rem_ns()
}

/// 全局预算池并发预算上限（纳秒）。
#[inline]
pub const fn pool_budget_cap_ns() -> u64 {
    FRAME_POOL.pool_budget_cap_ns()
}

/// 查询槽位当前逻辑状态（诊断/ktest 面）。
#[inline]
pub fn slot_state(slot: u16) -> Option<TokenState> {
    FRAME_POOL.slot_state(slot)
}

/// 原子无撕裂读取当前焦点帧组 `(uclamp_min, open_up)` 快照（单次 64 位 Acquire 读）。
#[inline]
pub fn focus_snapshot() -> (u32, bool) {
    unpack_focus(FOCUS_PACKED.0.load(Ordering::Acquire))
}

/// 读取当前焦点帧组 PID 推荐的 `uclamp_min`（`0..=1024`，无锁热路径读）。
#[inline]
pub fn focus_uclamp_min() -> u32 {
    focus_snapshot().0
}

/// 读取当前焦点帧组是否处于大核簇放开（`OpenUp`）状态（无锁热路径读）。
#[inline]
pub fn focus_open_up() -> bool {
    focus_snapshot().1
}

/// 上报焦点帧组一拍实际耗时与目标周期（LTPO 1Hz–120Hz 纳秒），驱动纯整数 PID 更新
/// `FOCUS_PACKED`（单次 64 位 Release 发布，零撕裂），并返回 `(recommended_uclamp_min, open_up_clusters)`。
pub fn report_frame_timing(target_period_ns: u64, actual_frame_ns: u64) -> (u32, bool) {
    let daif = hal::irq_save();
    hal::disable_irq();
    PID_LOCK.0.acquire();

    let mut pid = FrameGroupPid {
        target_period_ns: PID_TARGET_PERIOD_NS.load(Ordering::Relaxed),
        uclamp_min: PID_UCLAMP_MIN.load(Ordering::Relaxed),
        integral_err: PID_INTEGRAL_ERR.load(Ordering::Relaxed),
        prev_err: PID_PREV_ERR.load(Ordering::Relaxed),
        miss_streak: PID_MISS_STREAK.load(Ordering::Relaxed),
        easy_streak: PID_EASY_STREAK.load(Ordering::Relaxed),
    };
    let (uclamp, open_up) = pid.update(target_period_ns, actual_frame_ns);
    PID_TARGET_PERIOD_NS.store(pid.target_period_ns, Ordering::Relaxed);
    PID_UCLAMP_MIN.store(pid.uclamp_min, Ordering::Relaxed);
    PID_INTEGRAL_ERR.store(pid.integral_err, Ordering::Relaxed);
    PID_PREV_ERR.store(pid.prev_err, Ordering::Relaxed);
    PID_MISS_STREAK.store(pid.miss_streak, Ordering::Relaxed);
    PID_EASY_STREAK.store(pid.easy_streak, Ordering::Relaxed);
    FOCUS_PACKED
        .0
        .store(pack_focus(uclamp, open_up), Ordering::Release);

    PID_LOCK.0.release();
    hal::irq_restore(daif);
    (uclamp, open_up)
}

/// 重置焦点帧组 PID 状态与输出信号（焦点切换或 ktest 清场用）。
pub fn reset_focus_pid() {
    let daif = hal::irq_save();
    hal::disable_irq();
    PID_LOCK.0.acquire();

    PID_TARGET_PERIOD_NS.store(0, Ordering::Relaxed);
    PID_UCLAMP_MIN.store(0, Ordering::Relaxed);
    PID_INTEGRAL_ERR.store(0, Ordering::Relaxed);
    PID_PREV_ERR.store(0, Ordering::Relaxed);
    PID_MISS_STREAK.store(0, Ordering::Relaxed);
    PID_EASY_STREAK.store(0, Ordering::Relaxed);
    FOCUS_PACKED.0.store(0, Ordering::Release);

    PID_LOCK.0.release();
    hal::irq_restore(daif);
}
