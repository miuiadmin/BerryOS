//! berry-sliceface —— 时间片预算数学纯函数面（W3-Q11）。
//!
//! **动机**：调点调度 1.1 的时间片预算数学（`调度器设计-v1.1.md` §3 /
//! `调点调度-v1.1.md` 记账/预算准入）此前只活在 `sched/src/class.rs`——
//! sched 依赖 HAL global_asm，只 aarch64-unknown-none 可编，host 测不可
//! 达，ktest 只覆盖 boot 相。片预算语义的回归面（饱和递减律、耗尽判、
//! 权重换算帽、deadline 周期到判与 replenish、VD 重臂条件）需要一张
//! host 可测的**钉板**：本 crate 把预算数学按值域抽成纯函数 + 表驱动
//! 测试，`sched` 侧消费同一函数（零第二实现——抽离即唯一事实源，非
//! 镜像；wqmatch/chanface 同款纪律）。
//!
//! 抽离面（与 sched 侧逐字对齐，改这里的语义 = 改 sched 行为）：
//! - [`SCALE`]/[`WEIGHT_BOOST_UNIT`]/[`WEIGHT_CAP`]：权重刻度常量单源
//!   （自 class.rs 迁此，sched `pub use` re-export）。
//! - [`weight_of`]/[`slice_virtual`]:EEVDF 权重与虚拟片换算——基线
//!   1024、每级 boost +64、封顶 1<<20（防 u64 溢出）；虚拟片 =
//!   grant×SCALE/weight，下限 1（整除取整永不归零）。
//! - [`tick_account`]:tick 记账一步——slice 饱和递减（`slice_delta`——
//!   deadline 预算按原始 CNTVCT 周期扣）+ vruntime 饱和累加 vdelta
//!   （`vruntime_delta`——fair/vruntime 按不变算力缩放口径扣；grant 域内
//!   delta 的像恒 < 2^63，saturating_add 防御路径保留）。
//! - [`slice_exhausted`]:片耗尽判（==0 即耗尽——饱和递减保证只减不增
//!   负片）。
//! - [`fair_rearm_vd`]:fair 任务片耗尽后的 VD 重臂资格（非 deadline
//!   才重臂——deadline 任务的手动绝对截止期不碰，1.1/S5）。
//! - [`DeadlineState`]/[`period_due`]/[`replenish`]:deadline 周期面——
//!   周期到判（now ≥ vdeadline 且 period>0）+ 重臂（vdeadline += period
//!   饱和）+ 新预算（budget>0 才授予，0 保持现值——「无预算面」任务
//!   不被 0 预算踩死）。
//! - [`throttle_admissible`]:S5-c 预算执法准入——deadline + 预算已设
//!   （preempt_threshold>0）+ 未在限流（HELD_THROTTLE 位清）三与门。
//! - [`dl_grant`]:预算授片分派律（预算授片分派刀 2026-11-19）——带预算
//!   deadline 任务授 budget 尺寸片；budget<=0 / 非 deadline 回 `None`
//!   （消费侧回落 class 面——前置与 [`throttle_admissible`] 前两合取
//!   一致：受预算执法任务集 == 受预算授片任务集）。
//!
//! 与冻结面的关系：`SchedClass` trait 冻结签名零触碰；SLEEPQ/RQ 物理
//! 结构不在此 crate（裸指针机械留 sched——本面只钉「预算怎么算」的
//! 数定律，不钉「环怎么转」的机械）。HAL 时基（`slice_cycles`/`cntvct`）
//! 以参数注入——纯面无时基依赖。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![allow(clippy::result_unit_err)]

use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering, fence};

/// 虚拟时间刻度（权重基准）。自 class.rs 单源迁此。
pub const SCALE: u64 = 1024;

/// 权重 boost 步进（PI/策略每级 +64）。自 class.rs 字面迁此。
pub const WEIGHT_BOOST_UNIT: u64 = 64;

/// 权重封顶（1<<20——防 u128 中间积溢出）。自 class.rs 字面迁此。
pub const WEIGHT_CAP: u64 = 1 << 20;

/// EEVDF 权重：基线 1024；boost 每级 +64，封顶 1<<20。
///
/// `prio_effective < 0`（理论上 PI 深链可达负值）取 0 → 纯基线；
/// 与 class.rs 旧式 `t.prio_effective.max(0) as u64` 逐位一致。
#[inline]
pub fn weight_of_prio(prio_effective: i32) -> u64 {
    let boost = prio_effective.max(0) as u64;
    (SCALE + boost.saturating_mul(WEIGHT_BOOST_UNIT)).min(WEIGHT_CAP)
}

/// 虚拟片（EEVDF 的 V 尺度片长）= `grant × SCALE / weight`，下限 1。
///
/// 整除取整：grant=1/weight=WEIGHT_CAP 时商 0 → 抬 1（VD 至少前进一个
/// 虚拟刻度，防 0 宽片恒 eligible）；u128 中间积：grant ≤ u64 域时
/// 积 < 2^127 无溢出（WEIGHT_CAP 封顶保证除数 ≥ 1024）。
#[inline]
pub fn slice_virtual(grant: u64, prio_effective: i32) -> u64 {
    let s = grant as u128 * SCALE as u128 / weight_of_prio(prio_effective) as u128;
    (s as u64).max(1)
}

/// tick 记账一步（纯值域形）：返回 `(slice_left', vruntime', vdelta)`。
///
/// - slice：**饱和递减**（`saturating_sub`）——`slice_delta` 超剩余即归 0，
///   永不出负片（u64 域无负，饱和 = 耗尽的唯一表达）。deadline 预算任务的
///   调用方传原始 CNTVCT 周期；fair 片长传不变算力缩放后的周期。
/// - vruntime：**饱和累加** vdelta = `vruntime_delta × SCALE / weight`——
///   grant 域内 delta 的像恒小，saturating 防御路径保留（vruntime
///   逼近 u64::MAX 的假想态防御，与 class.rs 逐字同款）。
/// - vdelta 同时返回（Σvruntime 账本随迁的消费值——避免调用侧二次
///   换算漂移）。
#[inline]
pub fn tick_account(
    slice_left: u64,
    vruntime: u64,
    slice_delta: u64,
    vruntime_delta: u64,
    prio_effective: i32,
) -> (u64, u64, u64) {
    let slice = slice_left.saturating_sub(slice_delta);
    let vdelta =
        (vruntime_delta as u128 * SCALE as u128 / weight_of_prio(prio_effective) as u128) as u64;
    let vrt = vruntime.saturating_add(vdelta);
    (slice, vrt, vdelta)
}

/// 片耗尽判：==0 即耗尽。饱和递减保证 slice_left 单调不增（只减不增
/// 负片），==0 = 本片/本期预算用完。
#[inline]
pub fn slice_exhausted(slice_left: u64) -> bool {
    slice_left == 0
}

/// fair 任务片耗尽后的 VD 重臂资格：非 deadline（prio < PRIO_DEADLINE）
/// 才重臂。deadline 任务的手动绝对截止期（1.1/S5）不碰。
#[inline]
pub fn fair_rearm_vd(prio_effective: i32, is_deadline: bool) -> bool {
    !is_deadline && prio_effective < PRIO_DEADLINE
}

/// deadline 带优先级（≥ 此值 = deadline 任务）。与 sched 侧
/// `class::PRIO_DEADLINE` 同值单源（本面自带一份供判据用；sched 侧
/// 常量 re-export 本面后即零第二实现）。
pub const PRIO_DEADLINE: i32 = 1000;

/// deadline 运行时预算状态（值域快照——`Task` 相关字段的纯投影）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeadlineState {
    /// 绝对截止期（CNTVCT cycles）。
    pub vdeadline: u64,
    /// 剩余预算（cycles）。
    pub slice_left: u64,
    /// 周期（duration_hint_ns 存的 period_cycles）。
    pub period: u64,
    /// 预算尺寸（preempt_threshold——0 = 未设预算面）。
    pub budget: i32,
}

/// 周期到判：`now ≥ vdeadline` 且 `period > 0`（0 周期 = 无重臂面，
/// 永不周期到——lazy_unthrottle 的 duration_hint_ns > 0 门同款）。
#[inline]
pub fn period_due(now: u64, st: &DeadlineState) -> bool {
    now >= st.vdeadline && st.period > 0
}

/// 重臂 + replenish 一步：返回新 `(vdeadline, slice_left)`。
///
/// - vdeadline += period（饱和——u64 顶饱和即停，防 wrap 回远古：
///   wrap 后 now ≥ vdeadline 恒真 = 假周期到死循环）。
/// - slice_left = budget（budget ≤ 0 时保持现值——「未设预算面」的
///   deadline 任务不被 0 预算踩死，lazy_unthrottle 的 `if b > 0` 门
///   同款）。
#[inline]
pub fn replenish(now: u64, st: &DeadlineState) -> (u64, u64) {
    let _ = now;
    let vd = st.vdeadline.saturating_add(st.period);
    let sl = if st.budget > 0 {
        st.budget as u64
    } else {
        st.slice_left
    };
    (vd, sl)
}

/// CBS 延期重臂（Scheduler v2.0 Wave 0）：返回新 `vdeadline`。
///
/// - `period == 0`：无重臂面，原样返回 `vdeadline`。
/// - 常规（`now < vdeadline + period`）：返回 `vdeadline.saturating_add(period)`。
/// - 逾期 ≥ 1 整期（`now >= vdeadline + period`，如长睡或冻结后醒来）：按标准 CBS
///   postponement 律重锚为 `now.saturating_add(period)`，防止滞后 deadline 任务
///   连续突发多期背靠背预算。
#[inline]
pub fn replenish_cbs(now: u64, vdeadline: u64, period: u64) -> u64 {
    if period == 0 {
        return vdeadline;
    }
    let next = vdeadline.saturating_add(period);
    if now >= next {
        now.saturating_add(period)
    } else {
        next
    }
}

/// S5-c 预算执法准入（throttle 置位三与门）：
/// deadline + 预算已设（preempt_threshold>0）+ 片耗尽 + 未在限流
/// （throttled 位清）。任一不满足 = 不准入。
#[inline]
pub fn throttle_admissible(
    prio_effective: i32,
    preempt_threshold: i32,
    slice_left: u64,
    throttled: bool,
) -> bool {
    prio_effective >= PRIO_DEADLINE
        && preempt_threshold > 0
        && slice_exhausted(slice_left)
        && !throttled
}

/// 预算授片分派律（预算授片分派刀 2026-11-19）：带预算 deadline 任务
/// （`prio_effective >= PRIO_DEADLINE` 且 preempt_threshold>0）的授片
/// 尺寸 = budget（`Some`），其余 `None`——消费侧回落 class 面。前置两
/// 合取与 [`throttle_admissible`] 的前两门一致（协调律）：受预算执法的
/// 任务集恰是拿预算尺寸授片的任务集，免执法者免预算片。budget<=0 回
/// `None` 而非授 0——ktest 手造与生产 budget_ns=0（sched_setattr 合法
/// 回退态）的无预算 deadline 任务不被踩死（[`replenish`] 的「budget<=0
/// 保持现值」回落律同款）；授 0 会造 slice_left 恒 0 的语义僵尸
/// （eligibility 不看 slice，永不出限流面）。
#[inline]
pub fn dl_grant(prio_effective: i32, preempt_threshold: i32) -> Option<u64> {
    (prio_effective >= PRIO_DEADLINE && preempt_threshold > 0).then_some(preempt_threshold as u64)
}

// ============================================================================
// Scheduler v2.1: FrameToken 端到端截止期实时借用池 + LTPO ADPF 帧组 PID
// （规格单源：`.agents/plans/sched-rt-gfx/design.md` §2/§3）
// ============================================================================

/// `FrameToken` 状态机错误码（与内核 POSIX/BerryOS errno 面一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameTokenErr {
    /// 槽位越界或未曾铸造（`-EBADF`）。
    BadHandle,
    /// 无权铸造/核销（`-EACCES`）。
    AccessDenied,
    /// 非法状态迁移，如重放已 `Redeemed` 令牌或二次激活 `Active` 令牌（`-EBADSTATE`）。
    BadState,
    /// 令牌已超过 `vsync_deadline_ns` 或预算耗尽进入 `Expired`（`-ETIMEDOUT`）。
    TimedOut,
    /// 图形实时预算池余额不足或定长槽位耗尽（`-ENOMEM`）。
    PoolExhausted,
    /// 非法参数（如 `budget_ns == 0` 或 `vsync_deadline_ns <= now_ns`）（`-EINVAL`）。
    InvalidArg,
}

/// `FrameToken` 单向生命周期状态字。
///
/// 合法迁移：`Free → Minted → Active → Redeemed | Expired`，
/// 另许未激活即撤销/过期：`Minted → Redeemed | Expired`。
/// 终态为 `Redeemed` 与 `Expired`（可被后续 `mint` 回收重用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TokenState {
    Free = 0,
    Minted = 1,
    Active = 2,
    Redeemed = 3,
    Expired = 4,
}

/// 空/无效 `FrameToken` 句柄哨兵（与任意合法 `(epoch48, slot16)` 句柄绝不冲突）。
pub const FRAME_TOKEN_NONE: u64 = u64::MAX;

/// 带 epoch 句柄的记账结果（供调度器 tick 热路径区分正常活跃、本次触发剥离与句柄过期失配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountResult {
    /// 令牌仍有效且未耗尽（或瞬态 `STATE_ACTIVATING` 非阻塞放行）。
    Active,
    /// 本次记账触发预算耗尽或截止期逾期，并由本次调用完成单赢家剥离（`Active → Expired`）。
    Revoked,
    /// 句柄无效、槽位已被回收至新 epoch 或令牌早已离场（调用方应清空缓存句柄，绝不误伤新主）。
    Stale,
}

/// 将 `(slot, epoch)` 打包为 64 位跨代防 ABA 句柄：`[epoch_low48: 48b | slot: 16b]`。
#[inline]
pub const fn pack_handle(slot: u16, epoch: u64) -> u64 {
    ((epoch & 0x0000_FFFF_FFFF_FFFF) << 16) | (slot as u64)
}

/// 从 64 位跨代句柄解包 `(slot, epoch_low48)`。
#[inline]
pub const fn unpack_handle(h: u64) -> (u16, u64) {
    ((h & 0xFFFF) as u16, h >> 16)
}

const STATE_FREE: u8 = TokenState::Free as u8;
const STATE_MINTED: u8 = TokenState::Minted as u8;
const STATE_ACTIVE: u8 = TokenState::Active as u8;
const STATE_REDEEMED: u8 = TokenState::Redeemed as u8;
const STATE_EXPIRED: u8 = TokenState::Expired as u8;
/// 内部瞬态：`mint()` 独占槽位写入元数据中（绝不对外暴露）。
const STATE_CLAIMING: u8 = 5;
/// 内部瞬态：`activate()` 独占槽位绑定 `owner_tid` 中（绝不对外暴露）。
const STATE_ACTIVATING: u8 = 6;
/// 内部瞬态：`try_settle()` 独占槽位清除 `live_mask` 位并落终态中（阻断并发 `mint` 复用，防位图竞态）。
const STATE_SETTLING: u8 = 7;

/// `state_gen` 与 `pack_handle` 共享的 48 位 epoch 掩码（保留 `0` 与全 `1` 不分配，永不撞 `FRAME_TOKEN_NONE`）。
const EPOCH_MASK: u64 = 0x0000_FFFF_FFFF_FFFF;

/// `budget_left_ns` 低 40 位存剩余预算（上限 `~1,099.5` 秒 >> 任意帧预算），高 24 位存 `epoch_low24`。
const BUDGET_BITS: u32 = 40;
const BUDGET_MASK: u64 = (1u64 << BUDGET_BITS) - 1;
const BUDGET_EPOCH_MASK: u64 = 0x00FF_FFFF;

#[inline]
const fn pack_state_epoch(epoch: u64, state: u8) -> u64 {
    ((epoch & EPOCH_MASK) << 8) | (state as u64)
}

#[inline]
const fn unpack_state(sg: u64) -> u8 {
    (sg & 0xFF) as u8
}

#[inline]
const fn unpack_epoch(sg: u64) -> u64 {
    (sg >> 8) & EPOCH_MASK
}

#[inline]
const fn pack_budget_epoch(epoch: u64, budget_ns: u64) -> u64 {
    let clamped = if budget_ns > BUDGET_MASK {
        BUDGET_MASK
    } else {
        budget_ns
    };
    ((epoch & BUDGET_EPOCH_MASK) << BUDGET_BITS) | clamped
}

#[inline]
const fn unpack_budget(packed: u64) -> u64 {
    packed & BUDGET_MASK
}

#[inline]
const fn unpack_budget_epoch(packed: u64) -> u64 {
    packed >> BUDGET_BITS
}

/// 单个 `FrameToken` 纯原子槽（零堆分配、零 `unsafe`、ABA 免疫）。
struct TokenSlot {
    /// 打包 `(epoch: u48, state: u8)`——每次 `mint()` 分配全局单调新 `epoch`，
    /// 五个核销入口的 CAS 均锁定精确 `(epoch, state)`，彻底消除槽位复用 ABA。
    state_gen: AtomicU64,
    vsync_deadline_ns: AtomicU64,
    reserved_budget_ns: AtomicU64,
    /// 打包 `(epoch_low24: 24b << 40) | budget_left_ns: 40b`，令旧代线程的
    /// `compare_exchange` 在槽位复用后于硬件层面不可能成功。
    budget_left_ns: AtomicU64,
    owner_tid: AtomicU64,
    /// 全局单调激活序号：用于 `supersede_other_for_tid` 严格全序决胜，杜绝并发同 TID 激活互相错杀或双活。
    act_seq: AtomicU64,
    cluster_mask: AtomicU32,
}

impl TokenSlot {
    const fn new() -> Self {
        Self {
            state_gen: AtomicU64::new(pack_state_epoch(0, STATE_FREE)),
            vsync_deadline_ns: AtomicU64::new(0),
            reserved_budget_ns: AtomicU64::new(0),
            budget_left_ns: AtomicU64::new(0),
            owner_tid: AtomicU64::new(0),
            act_seq: AtomicU64::new(0),
            cluster_mask: AtomicU32::new(0),
        }
    }
}

/// 零堆分配固定槽位 `FrameToken` 预算池。
///
/// 预算守恒不变量：
/// - 每次 `mint()` 在预扣 `budget_ns` 后仅占 1 槽；若占槽失败则立刻回退预扣。
/// - 全部五个核销/过期入口（显式 `redeem`、`activate` 逾期、`account_and_check` /
///   `account_handle` 耗尽/逾期、`supersede_for_tid` / `revoke_handle` 顶替/退出/冻结、
///   `sweep_expired` 清扫）均收敛到唯一的 `try_settle` 单赢家 CAS：`Minted|Active → Redeemed|Expired`。
/// - 仅唯一 CAS 赢家归还 `reserved_budget_ns` 一次；静默期（无在途非终态令牌）恒有
///   `pool_budget_rem_ns() == pool_budget_cap_ns()`。
pub struct FrameTokenPool<const N: usize> {
    slots: [TokenSlot; N],
    pool_budget_rem_ns: AtomicU64,
    pool_budget_cap_ns: u64,
    next_hint: AtomicUsize,
    next_epoch: AtomicU64,
    next_act_seq: AtomicU64,
    /// Lock Model #62 Wave 2F：无锁在途位图（对 `N <= 64`，bit i = 槽 i 处于 `Minted|Active`），
    /// 由 `STATE_CLAIMING` 置位、`STATE_SETTLING` 独占清位（数学杜绝并发 `mint` 位图覆盖竞态），
    /// 将 `active_for_tid` / `sweep_expired` 从每拍 O(64) 全槽扫描降至 O(popcount)（常仅 1–2 槽）。
    live_mask: AtomicU64,
}

impl<const N: usize> FrameTokenPool<N> {
    /// `const` 构造固定容量预算池（可直接置于全局 `static`，零 `static mut`）。
    pub const fn new(pool_budget_cap_ns: u64) -> Self {
        Self {
            slots: [const { TokenSlot::new() }; N],
            pool_budget_rem_ns: AtomicU64::new(pool_budget_cap_ns),
            pool_budget_cap_ns,
            next_hint: AtomicUsize::new(0),
            next_epoch: AtomicU64::new(1),
            next_act_seq: AtomicU64::new(1),
            live_mask: AtomicU64::new(0),
        }
    }

    /// 分配全局单调且非零、非 `EPOCH_MASK` 的 48 位 epoch（保证任意有效句柄绝不等于 `FRAME_TOKEN_NONE`）。
    #[inline]
    fn alloc_epoch(&self) -> u64 {
        loop {
            let raw = self.next_epoch.fetch_add(1, Ordering::Relaxed) & EPOCH_MASK;
            if raw != 0 && raw != EPOCH_MASK {
                return raw;
            }
        }
    }

    /// 预算池总槽位数 `N`。
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// 预算池并发总额上限（纳秒）。
    #[inline]
    pub const fn pool_budget_cap_ns(&self) -> u64 {
        self.pool_budget_cap_ns
    }

    /// 当前预算池剩余可铸造预算（纳秒）。
    #[inline]
    pub fn pool_budget_rem_ns(&self) -> u64 {
        self.pool_budget_rem_ns.load(Ordering::Acquire)
    }

    /// 查询槽位当前逻辑状态（越界返回 `None`；零自旋，IRQ 安全）。
    pub fn slot_state(&self, slot: u16) -> Option<TokenState> {
        let idx = slot as usize;
        if idx >= N {
            return None;
        }
        match unpack_state(self.slots[idx].state_gen.load(Ordering::Acquire)) {
            STATE_FREE | STATE_CLAIMING => Some(TokenState::Free),
            STATE_MINTED | STATE_ACTIVATING => Some(TokenState::Minted),
            STATE_ACTIVE => Some(TokenState::Active),
            STATE_REDEEMED => Some(TokenState::Redeemed),
            STATE_EXPIRED | STATE_SETTLING => Some(TokenState::Expired),
            _ => None,
        }
    }

    /// 获取槽位当前 `Minted` 或 `Active` 令牌的跨代句柄；越界或非活跃态返回 `None`（零自旋）。
    #[inline]
    pub fn handle_of(&self, slot: u16) -> Option<u64> {
        let idx = slot as usize;
        if idx >= N {
            return None;
        }
        let sg = self.slots[idx].state_gen.load(Ordering::Acquire);
        let st = unpack_state(sg);
        if st == STATE_MINTED || st == STATE_ACTIVE {
            Some(pack_handle(slot, unpack_epoch(sg)))
        } else {
            None
        }
    }

    /// 原子预扣池预算；余额不足返回 `false`。
    fn try_reserve_budget(&self, budget_ns: u64) -> bool {
        let mut rem = self.pool_budget_rem_ns.load(Ordering::Acquire);
        loop {
            if rem < budget_ns {
                return false;
            }
            match self.pool_budget_rem_ns.compare_exchange_weak(
                rem,
                rem - budget_ns,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => rem = actual,
            }
        }
    }

    /// 单点归还预扣预算（仅允许由 `try_settle` CAS 赢家或 `mint` 占槽失败回滚调用）。
    #[inline]
    fn refund_budget(&self, budget_ns: u64) {
        self.pool_budget_rem_ns
            .fetch_add(budget_ns, Ordering::Release);
    }

    /// 五入口唯一收敛点：以精确 `(epoch, Minted|Active)` CAS 迁入独占瞬态 `STATE_SETTLING`，
    /// 清除 `live_mask` 对应位后再发布终态 `Redeemed|Expired` 并归还预扣预算一次。
    fn try_settle(&self, idx: usize, expected_sg: u64, target_state: u8) -> Result<(), u64> {
        debug_assert!(
            unpack_state(expected_sg) == STATE_MINTED || unpack_state(expected_sg) == STATE_ACTIVE
        );
        debug_assert!(target_state == STATE_REDEEMED || target_state == STATE_EXPIRED);
        let slot = &self.slots[idx];
        let epoch = unpack_epoch(expected_sg);
        let budget = slot.reserved_budget_ns.load(Ordering::Relaxed);
        let settling_sg = pack_state_epoch(epoch, STATE_SETTLING);
        slot.state_gen.compare_exchange(
            expected_sg,
            settling_sg,
            Ordering::AcqRel,
            Ordering::Acquire,
        )?;
        // 处于独占 `STATE_SETTLING` 期间，`mint` 无法回收该槽位，清位数学零竞态。
        if N <= 64 {
            self.live_mask.fetch_and(!(1u64 << idx), Ordering::Release);
        }
        slot.state_gen
            .store(pack_state_epoch(epoch, target_state), Ordering::Release);
        self.refund_budget(budget);
        Ok(())
    }

    /// 铸造一枚单拍 `FrameToken`：
    /// 1. 入口先按 `now_ns` 清扫已过期的 `Minted`/`Active` 令牌；
    /// 2. 原子预扣 `budget_ns`（不足返回 `Err(PoolExhausted)`）；
    /// 3. 轮转查找空闲槽（优先 `Free`，次选已终态 `Redeemed|Expired`），CAS 占槽并发布 `Minted`；
    /// 4. 若全部槽位被占满，立刻回滚预扣预算并返回 `Err(PoolExhausted)`。
    pub fn mint(
        &self,
        vsync_deadline_ns: u64,
        budget_ns: u64,
        cluster_mask: u32,
        now_ns: u64,
    ) -> Result<u16, FrameTokenErr> {
        if budget_ns == 0 || vsync_deadline_ns <= now_ns {
            return Err(FrameTokenErr::InvalidArg);
        }
        if N == 0 || N > (u16::MAX as usize) + 1 {
            return Err(FrameTokenErr::PoolExhausted);
        }

        // 入口过期清扫（design.md §2.3 第五核销入口）：归还滞留队列的过期令牌预算。
        self.sweep_expired(now_ns);

        if !self.try_reserve_budget(budget_ns) {
            return Err(FrameTokenErr::PoolExhausted);
        }

        let start = self.next_hint.fetch_add(1, Ordering::Relaxed) % N;
        let new_epoch = self.alloc_epoch();

        // Pass 1：优先分配从未用过的 Free 槽，最大程度保留近期 Redeemed/Expired 状态供重放诊断。
        let mut claimed: Option<usize> = None;
        for i in 0..N {
            let idx = (start + i) % N;
            let s = &self.slots[idx];
            let sg = s.state_gen.load(Ordering::Acquire);
            if unpack_state(sg) == STATE_FREE
                && s.state_gen
                    .compare_exchange(
                        sg,
                        pack_state_epoch(new_epoch, STATE_CLAIMING),
                        Ordering::AcqRel,
                        Ordering::Relaxed,
                    )
                    .is_ok()
            {
                claimed = Some(idx);
                break;
            }
        }

        // Pass 2：无 Free 槽时回收已达终态（Redeemed / Expired）或刚释放的槽位。
        if claimed.is_none() {
            for i in 0..N {
                let idx = (start + i) % N;
                let s = &self.slots[idx];
                let sg = s.state_gen.load(Ordering::Acquire);
                let st = unpack_state(sg);
                if (st == STATE_FREE || st == STATE_REDEEMED || st == STATE_EXPIRED)
                    && s.state_gen
                        .compare_exchange(
                            sg,
                            pack_state_epoch(new_epoch, STATE_CLAIMING),
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                        )
                        .is_ok()
                {
                    claimed = Some(idx);
                    break;
                }
            }
        }

        let Some(idx) = claimed else {
            self.refund_budget(budget_ns);
            return Err(FrameTokenErr::PoolExhausted);
        };

        let s = &self.slots[idx];
        s.vsync_deadline_ns
            .store(vsync_deadline_ns, Ordering::Relaxed);
        s.reserved_budget_ns.store(budget_ns, Ordering::Relaxed);
        s.budget_left_ns
            .store(pack_budget_epoch(new_epoch, budget_ns), Ordering::Release);
        s.cluster_mask.store(cluster_mask, Ordering::Relaxed);
        s.owner_tid.store(0, Ordering::Relaxed);
        // 在独占 STATE_CLAIMING 期间先置 live_mask，再 Release 发布 Minted，确保读者绝不漏扫。
        if N <= 64 {
            self.live_mask.fetch_or(1u64 << idx, Ordering::Release);
        }
        // Release 发布 Minted，保证所有元数据字段对 Acquire 读者完整可见。
        s.state_gen
            .store(pack_state_epoch(new_epoch, STATE_MINTED), Ordering::Release);

        Ok(idx as u16)
    }

    /// 激活令牌并绑定受贷线程 `target_tid`：
    /// - 若到达激活点时 `now_ns >= vsync_deadline_ns`，以单赢家 CAS 迁入 `Expired`
    ///   并归还预算一次，返回 `Err(TimedOut)`；
    /// - 否则原子迁入 `Active`（先清理旧 `Active` 令牌，发布后再以 Dekker `SeqCst` 栅栏执行
    ///   `supersede_other_for_tid`，确保即便双核并发激活同一 `target_tid` 也至多残存一枚活跃令牌），
    ///   返回 `Ok(vsync_deadline_ns)`。
    pub fn activate(
        &self,
        slot: u16,
        target_tid: u64,
        now_ns: u64,
    ) -> Result<u64, FrameTokenErr> {
        let idx = slot as usize;
        if idx >= N {
            return Err(FrameTokenErr::BadHandle);
        }
        let s = &self.slots[idx];
        loop {
            let sg = s.state_gen.load(Ordering::Acquire);
            match unpack_state(sg) {
                STATE_FREE => return Err(FrameTokenErr::BadHandle),
                STATE_REDEEMED | STATE_ACTIVE => return Err(FrameTokenErr::BadState),
                STATE_EXPIRED => return Err(FrameTokenErr::TimedOut),
                STATE_CLAIMING | STATE_ACTIVATING | STATE_SETTLING => {
                    core::hint::spin_loop();
                    continue;
                }
                STATE_MINTED => {
                    let epoch = unpack_epoch(sg);
                    let deadline = s.vsync_deadline_ns.load(Ordering::Relaxed);
                    if now_ns >= deadline {
                        match self.try_settle(idx, sg, STATE_EXPIRED) {
                            Ok(()) => return Err(FrameTokenErr::TimedOut),
                            Err(_) => continue,
                        }
                    }
                    // 单赢家抢占 Minted → Activating，防止并发激活写乱 owner_tid 或误顶替既有令牌。
                    if s.state_gen
                        .compare_exchange(
                            sg,
                            pack_state_epoch(epoch, STATE_ACTIVATING),
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_err()
                    {
                        continue;
                    }
                    // 极短 STATE_ACTIVATING 窗口（仅 3 条原子写）：写入绑定元信息后立刻发布 STATE_ACTIVE，
                    // 再运行 supersede_other_for_tid 以全局单调 act_seq + Dekker SeqCst 栅栏收敛同 TID 竞争。
                    let act_seq = self.next_act_seq.fetch_add(1, Ordering::Relaxed);
                    s.owner_tid.store(target_tid, Ordering::Relaxed);
                    s.act_seq.store(act_seq, Ordering::Relaxed);
                    s.state_gen
                        .store(pack_state_epoch(epoch, STATE_ACTIVE), Ordering::Release);
                    self.supersede_other_for_tid(target_tid, slot, now_ns);
                    return Ok(deadline);
                }
                _ => return Err(FrameTokenErr::BadState),
            }
        }
    }

    /// 内部公共记账核心：在已知 `sg == (epoch, STATE_ACTIVE)` 快照下执行硬件 ABA 免疫扣减与单赢家剥离。
    /// 全程零自旋，IRQ 安全。
    fn account_active_slot(
        &self,
        idx: usize,
        sg: u64,
        delta_ns: u64,
        now_ns: u64,
    ) -> AccountResult {
        let s = &self.slots[idx];
        let expected_epoch = unpack_epoch(sg);
        let deadline = s.vsync_deadline_ns.load(Ordering::Relaxed);
        if now_ns >= deadline {
            return if self.try_settle(idx, sg, STATE_EXPIRED).is_ok() {
                AccountResult::Revoked
            } else {
                AccountResult::Stale
            };
        }
        // budget_left_ns 打包 (epoch_low24 << 40) | budget_ns：槽位回收到新 epoch 后，
        // 旧代线程的 compare_exchange 在硬件层面必然失配失败，彻底杜绝跨代预算盗扣 ABA。
        let expected_tag = expected_epoch & BUDGET_EPOCH_MASK;
        let mut cur = s.budget_left_ns.load(Ordering::Acquire);
        let next_left = loop {
            if unpack_budget_epoch(cur) != expected_tag {
                break None;
            }
            let rem = unpack_budget(cur);
            if rem == 0 {
                break Some(0);
            }
            if delta_ns == 0 {
                break Some(rem);
            }
            let next = rem.saturating_sub(delta_ns);
            let next_packed = pack_budget_epoch(expected_epoch, next);
            match s.budget_left_ns.compare_exchange_weak(
                cur,
                next_packed,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break Some(next),
                Err(actual) => cur = actual,
            }
        };
        let Some(rem_budget) = next_left else {
            return AccountResult::Stale;
        };
        if rem_budget == 0 {
            return if self.try_settle(idx, sg, STATE_EXPIRED).is_ok() {
                AccountResult::Revoked
            } else {
                AccountResult::Stale
            };
        }
        AccountResult::Active
    }

    /// 按跨代句柄记账并检查自动剥离（严格 IRQ 安全、零自旋、硬件级 ABA 免疫）：
    /// - 句柄无效、槽位已换代或已非活跃态 → 返回 `AccountResult::Stale`（绝不误伤新主）；
    /// - 槽位瞬态 `STATE_ACTIVATING` → 非阻塞返回 `AccountResult::Active`（杜绝 IRQ 自旋死锁）；
    /// - 预算耗尽或 `now_ns >= vsync_deadline_ns` → 单赢家 CAS 迁入 `Expired` 并返还预算一次，
    ///   赢家返回 `AccountResult::Revoked`（竞态失利则令牌已离场，返回 `AccountResult::Stale`）。
    pub fn account_handle(&self, handle: u64, delta_ns: u64, now_ns: u64) -> AccountResult {
        if handle == FRAME_TOKEN_NONE {
            return AccountResult::Stale;
        }
        let (slot, expected_epoch) = unpack_handle(handle);
        let idx = slot as usize;
        if idx >= N {
            return AccountResult::Stale;
        }
        let s = &self.slots[idx];
        let sg = s.state_gen.load(Ordering::Acquire);
        if unpack_epoch(sg) != expected_epoch {
            return AccountResult::Stale;
        }
        match unpack_state(sg) {
            STATE_ACTIVATING => AccountResult::Active,
            STATE_ACTIVE => self.account_active_slot(idx, sg, delta_ns, now_ns),
            _ => AccountResult::Stale,
        }
    }

    /// 按跨代句柄撤销令牌（任务退出/异常中止安全路径，零自旋）：
    /// - 仅当 `state_gen` 的 epoch 与 `handle` 严格一致且处于 `Minted`/`Active` 时，
    ///   以单赢家 CAS 迁入 `Expired` 并返还预扣预算一次，返回 `true`；
    /// - 若句柄无效、已终态、瞬态 `STATE_ACTIVATING` 或槽位已被回收至新 epoch，
    ///   绝不触碰该槽位并返回 `false`。
    pub fn revoke_handle(&self, handle: u64, now_ns: u64) -> bool {
        let _ = now_ns;
        if handle == FRAME_TOKEN_NONE {
            return false;
        }
        let (slot, expected_epoch) = unpack_handle(handle);
        let idx = slot as usize;
        if idx >= N {
            return false;
        }
        let s = &self.slots[idx];
        loop {
            let sg = s.state_gen.load(Ordering::Acquire);
            if unpack_epoch(sg) != expected_epoch {
                return false;
            }
            match unpack_state(sg) {
                STATE_MINTED | STATE_ACTIVE => match self.try_settle(idx, sg, STATE_EXPIRED) {
                    Ok(()) => return true,
                    Err(_) => continue,
                },
                _ => return false,
            }
        }
    }

    /// 调度器运行记账与防死循环自动剥离（槽位号兼容入口；严格 IRQ 安全、零自旋）：
    /// - 仅对 `Active` 令牌生效；若槽位瞬态处于 `STATE_ACTIVATING`，非阻塞返回 `false`；
    /// - 从带 epoch 打包的 `budget_left_ns` 饱和扣减 `delta_ns`；
    /// - 若 `budget_left_ns == 0 || now_ns >= vsync_deadline_ns`，以单赢家 CAS
    ///   迁入 `Expired`、归还预扣预算一次，并返回 `true`（立即剥离 EDF 身份）。
    pub fn account_and_check(&self, slot: u16, delta_ns: u64, now_ns: u64) -> bool {
        let idx = slot as usize;
        if idx >= N {
            return false;
        }
        let s = &self.slots[idx];
        let sg = s.state_gen.load(Ordering::Acquire);
        if unpack_state(sg) != STATE_ACTIVE {
            return false;
        }
        self.account_active_slot(idx, sg, delta_ns, now_ns) == AccountResult::Revoked
    }

    /// 显式核销令牌（支持 `Minted` 撤销与 `Active` 正常提交核销）：
    /// - 已 `Redeemed`（重放）→ `Err(BadState)`；
    /// - 已 `Expired` 或 `now_ns >= vsync_deadline_ns` → 结算 `Expired`（若尚未终态）并返回 `Err(TimedOut)`；
    /// - 正常核销 → 单赢家 CAS 迁入 `Redeemed`、归还预算一次，槽位可被后续 `mint` 回收复用。
    pub fn redeem(&self, slot: u16, now_ns: u64) -> Result<(), FrameTokenErr> {
        let idx = slot as usize;
        if idx >= N {
            return Err(FrameTokenErr::BadHandle);
        }
        let s = &self.slots[idx];
        loop {
            let sg = s.state_gen.load(Ordering::Acquire);
            match unpack_state(sg) {
                STATE_FREE => return Err(FrameTokenErr::BadHandle),
                STATE_REDEEMED => return Err(FrameTokenErr::BadState),
                STATE_EXPIRED => return Err(FrameTokenErr::TimedOut),
                STATE_CLAIMING | STATE_ACTIVATING | STATE_SETTLING => {
                    core::hint::spin_loop();
                    continue;
                }
                STATE_MINTED | STATE_ACTIVE => {
                    let deadline = s.vsync_deadline_ns.load(Ordering::Relaxed);
                    if now_ns >= deadline {
                        match self.try_settle(idx, sg, STATE_EXPIRED) {
                            Ok(()) => return Err(FrameTokenErr::TimedOut),
                            Err(_) => continue,
                        }
                    }
                    match self.try_settle(idx, sg, STATE_REDEEMED) {
                        Ok(()) => return Ok(()),
                        Err(_) => continue,
                    }
                }
                _ => return Err(FrameTokenErr::BadState),
            }
        }
    }

    /// 顶替/撤销指定线程当前持有的全部 `Active` 令牌（新令牌激活、进程退出或冻结钩子用），
    /// 每枚令牌仅归还预算一次。
    pub fn supersede_for_tid(&self, target_tid: u64) {
        if self.pool_budget_rem_ns.load(Ordering::Acquire) == self.pool_budget_cap_ns {
            return;
        }
        for (idx, s) in self.slots.iter().enumerate() {
            loop {
                let sg = s.state_gen.load(Ordering::Acquire);
                if unpack_state(sg) != STATE_ACTIVE {
                    break;
                }
                let owner = s.owner_tid.load(Ordering::Acquire);
                if s.state_gen.load(Ordering::Acquire) != sg {
                    continue;
                }
                if owner != target_tid {
                    break;
                }
                match self.try_settle(idx, sg, STATE_EXPIRED) {
                    Ok(()) => break,
                    Err(_) => continue,
                }
            }
        }
    }

    /// 并发同 TID `activate()` 收敛器：在发布 `keep_slot = STATE_ACTIVE` 后以 `SeqCst` 栅栏
    /// 扫描其余槽位，若观测到另一枚绑定相同 `target_tid` 的 `STATE_ACTIVE` 令牌，按全局单调
    /// `act_seq` 严格全序保留最新激活者、单赢家核销较旧者，保证任意多核并发下每线程至多一枚
    /// 活跃令牌且绝不发生互相错杀。
    fn supersede_other_for_tid(&self, target_tid: u64, keep_slot: u16, now_ns: u64) {
        let _ = now_ns;
        let keep_idx = keep_slot as usize;
        if keep_idx >= N {
            return;
        }
        fence(Ordering::SeqCst);

        let keep_slot_ref = &self.slots[keep_idx];
        let keep_sg = keep_slot_ref.state_gen.load(Ordering::Acquire);
        if unpack_state(keep_sg) != STATE_ACTIVE {
            return;
        }
        let keep_owner = keep_slot_ref.owner_tid.load(Ordering::Acquire);
        let keep_seq = keep_slot_ref.act_seq.load(Ordering::Acquire);
        if keep_slot_ref.state_gen.load(Ordering::Acquire) != keep_sg || keep_owner != target_tid {
            return;
        }

        for (idx, s) in self.slots.iter().enumerate() {
            if idx == keep_idx {
                continue;
            }
            loop {
                let sg = s.state_gen.load(Ordering::Acquire);
                if unpack_state(sg) != STATE_ACTIVE {
                    break;
                }
                let owner = s.owner_tid.load(Ordering::Acquire);
                let other_seq = s.act_seq.load(Ordering::Acquire);
                if s.state_gen.load(Ordering::Acquire) != sg {
                    continue;
                }
                if owner != target_tid {
                    break;
                }
                if keep_seq > other_seq {
                    match self.try_settle(idx, sg, STATE_EXPIRED) {
                        Ok(()) => break,
                        Err(_) => continue,
                    }
                } else {
                    let _ = self.try_settle(keep_idx, keep_sg, STATE_EXPIRED);
                    return;
                }
            }
        }
    }

    /// 全池清扫所有已过期（`now_ns >= vsync_deadline_ns`）的 `Minted` 与 `Active` 令牌；
    /// 对 `N <= 64` 走 `live_mask` `trailing_zeros()` O(popcount) 快路径，仅触碰真正在途槽位。
    pub fn sweep_expired(&self, now_ns: u64) -> u32 {
        if self.pool_budget_rem_ns.load(Ordering::Acquire) == self.pool_budget_cap_ns {
            return 0;
        }
        let mut swept = 0u32;
        if N <= 64 {
            let mut m = self.live_mask.load(Ordering::Acquire);
            while m != 0 {
                let idx = m.trailing_zeros() as usize;
                m &= m - 1;
                if idx >= N {
                    break;
                }
                let s = &self.slots[idx];
                loop {
                    let sg = s.state_gen.load(Ordering::Acquire);
                    let st = unpack_state(sg);
                    if st != STATE_MINTED && st != STATE_ACTIVE {
                        break;
                    }
                    let deadline = s.vsync_deadline_ns.load(Ordering::Acquire);
                    if now_ns < deadline {
                        break;
                    }
                    match self.try_settle(idx, sg, STATE_EXPIRED) {
                        Ok(()) => {
                            swept += 1;
                            break;
                        }
                        Err(_) => continue,
                    }
                }
            }
            return swept;
        }
        for (idx, s) in self.slots.iter().enumerate() {
            loop {
                let sg = s.state_gen.load(Ordering::Acquire);
                let st = unpack_state(sg);
                if st != STATE_MINTED && st != STATE_ACTIVE {
                    break;
                }
                let deadline = s.vsync_deadline_ns.load(Ordering::Acquire);
                if now_ns < deadline {
                    break;
                }
                match self.try_settle(idx, sg, STATE_EXPIRED) {
                    Ok(()) => {
                        swept += 1;
                        break;
                    }
                    Err(_) => continue,
                }
            }
        }
        swept
    }

    /// 查询线程 `tid` 当前持有的活跃令牌；对 `N <= 64` 走 `live_mask` O(popcount) 快路径，
    /// 并补齐 ARM64 `fence(Acquire)` 消除 `owner`/`deadline`/`mask` 重排撕裂窗口。
    pub fn active_for_tid(&self, tid: u64) -> Option<(u16, u64, u32)> {
        if self.pool_budget_rem_ns.load(Ordering::Acquire) == self.pool_budget_cap_ns {
            return None;
        }
        if N <= 64 {
            let mut m = self.live_mask.load(Ordering::Acquire);
            while m != 0 {
                let idx = m.trailing_zeros() as usize;
                m &= m - 1;
                if idx >= N {
                    break;
                }
                let s = &self.slots[idx];
                loop {
                    let sg = s.state_gen.load(Ordering::Acquire);
                    if unpack_state(sg) != STATE_ACTIVE {
                        break;
                    }
                    let owner = s.owner_tid.load(Ordering::Relaxed);
                    let deadline = s.vsync_deadline_ns.load(Ordering::Relaxed);
                    let mask = s.cluster_mask.load(Ordering::Relaxed);
                    fence(Ordering::Acquire);
                    if s.state_gen.load(Ordering::Acquire) != sg {
                        continue;
                    }
                    if owner == tid {
                        return Some((idx as u16, deadline, mask));
                    }
                    break;
                }
            }
            return None;
        }
        for (idx, s) in self.slots.iter().enumerate() {
            loop {
                let sg = s.state_gen.load(Ordering::Acquire);
                if unpack_state(sg) != STATE_ACTIVE {
                    break;
                }
                let owner = s.owner_tid.load(Ordering::Relaxed);
                let deadline = s.vsync_deadline_ns.load(Ordering::Relaxed);
                let mask = s.cluster_mask.load(Ordering::Relaxed);
                fence(Ordering::Acquire);
                if s.state_gen.load(Ordering::Acquire) != sg {
                    continue;
                }
                if owner == tid {
                    return Some((idx as u16, deadline, mask));
                }
                break;
            }
        }
        None
    }
}

/// LTPO 1Hz–120Hz ADPF 风格纯整数帧组 PID 控制器（零浮点、`#![no_std]`）。
///
/// 以 `target_period_ns` 归一化帧耗时到 `0..=1024`（同调度器 `uclamp` / capacity 尺度），
/// 跨 1Hz (1000ms) / 10Hz (100ms) / 60Hz (16.67ms) / 120Hz (8.33ms) 自动量纲一致：
/// - **高载/掉帧预警区（`actual > target * 85 / 100`）**：PID 叠加连错加速快速拉升
///   `uclamp_min`（封顶 1024）并置 `open_up = true`（放开大核/超大核簇）；
/// - **舒适死区（`55% <= actual <= 85%`）**：保持 `uclamp_min` 稳定且 `open_up = false`，零抖动；
/// - **低载省电区（连续 `< 55%`）**：平滑阶梯下调 `uclamp_min` 至 0，释放静帧/轻滑动功耗。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameGroupPid {
    pub target_period_ns: u64,
    pub uclamp_min: u32,
    pub integral_err: i64,
    pub prev_err: i64,
    pub miss_streak: u32,
    pub easy_streak: u32,
}

impl Default for FrameGroupPid {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameGroupPid {
    /// 控制器 `uclamp_min` 上限（同调度器 `SCALE = 1024` 满格尺度）。
    pub const UCLAMP_MAX: u32 = 1024;
    /// 期望帧耗时归一化目标点（75% = 768/1024）。
    const SETPOINT_1024: i64 = 768;
    /// 55% 省电门限对应的 1024 尺度值（`55 * 1024 / 100 = 563`）。
    const EASY_THRESH_1024: i64 = 563;
    /// 积分项抗饱和钳制上下界。
    const INTEGRAL_MIN: i64 = -1024;
    const INTEGRAL_MAX: i64 = 2048;

    /// `const` 构造初始零态控制器。
    pub const fn new() -> Self {
        Self {
            target_period_ns: 0,
            uclamp_min: 0,
            integral_err: 0,
            prev_err: 0,
            miss_streak: 0,
            easy_streak: 0,
        }
    }

    /// 重置全部状态至初始态。
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// 喂入本拍目标周期与实际耗时（纳秒），返回 `(recommended_uclamp_min, open_up_clusters)`。
    pub fn update(&mut self, target_period_ns: u64, actual_frame_ns: u64) -> (u32, bool) {
        if target_period_ns == 0 {
            return (self.uclamp_min, false);
        }

        // LTPO 刷新率切档无扰动切换：重置微分历史并减半积分残留，防切档毛刺。
        if self.target_period_ns != 0 && self.target_period_ns != target_period_ns {
            self.prev_err = 0;
            self.integral_err /= 2;
        }
        self.target_period_ns = target_period_ns;

        let actual_128 = actual_frame_ns as u128;
        let target_128 = target_period_ns as u128;
        // 归一化至 1024 尺度并封顶 4096（400% 周期），彻底免溢出。
        let ratio_1024 = (actual_128.saturating_mul(1024) / target_128).min(4096) as i64;
        let err = ratio_1024 - Self::SETPOINT_1024;

        let actual_x100 = actual_128.saturating_mul(100);
        if actual_x100 > target_128.saturating_mul(85) {
            // 高载/掉帧预警区（> 85%）：快速拉升 uclamp_min + 放开大核簇。
            self.miss_streak = self.miss_streak.saturating_add(1);
            self.easy_streak = 0;
            self.integral_err = (self.integral_err + err).clamp(Self::INTEGRAL_MIN, Self::INTEGRAL_MAX);
            let d_err = (err - self.prev_err).max(0);
            self.prev_err = err;

            let p_term = (err * 5) / 8;
            let i_term = (self.integral_err / 8).max(0);
            let d_term = d_err / 4;
            let streak_boost = if self.miss_streak >= 2 {
                (self.miss_streak.min(4) as i64) * 32
            } else {
                0
            };
            let delta = (p_term + i_term + d_term + streak_boost).max(64);
            let next = (self.uclamp_min as i64 + delta).clamp(0, Self::UCLAMP_MAX as i64) as u32;
            self.uclamp_min = next;
            (self.uclamp_min, true)
        } else if actual_x100 < target_128.saturating_mul(55) {
            // 低载省电区（< 55%）：连续轻帧平滑下调 uclamp_min，单帧抖动滞回不误降。
            self.miss_streak = 0;
            self.easy_streak = self.easy_streak.saturating_add(1);
            self.integral_err /= 2;
            self.prev_err = err;

            if self.easy_streak >= 2 && self.uclamp_min > 0 {
                let headroom = (Self::EASY_THRESH_1024 - ratio_1024).clamp(0, Self::EASY_THRESH_1024);
                let step = (16 + headroom / 8).clamp(16, 96) as u32;
                self.uclamp_min = self.uclamp_min.saturating_sub(step);
            }
            (self.uclamp_min, false)
        } else {
            // 舒适死区（55% ..= 85%）：保持当前 uclamp_min 稳定、温和泄放积分。
            self.miss_streak = 0;
            self.easy_streak = 0;
            self.integral_err = (self.integral_err * 3) / 4;
            self.prev_err = err;
            (self.uclamp_min, false)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 表驱动钉板：weight_of_prio 全域。
    #[test]
    fn weight_domain() {
        // 基线：负值（PI 深链假想态）与 0 都取纯基线 1024。
        assert_eq!(weight_of_prio(i32::MIN), SCALE);
        assert_eq!(weight_of_prio(-1), SCALE);
        assert_eq!(weight_of_prio(0), SCALE);
        // 每级 +64。
        assert_eq!(weight_of_prio(1), SCALE + 64);
        assert_eq!(weight_of_prio(16), SCALE + 1024);
        // 封顶：boost ≥ (1<<20 - 1024)/64 = 16368 级起恒 1<<20。
        let cap_prio = ((WEIGHT_CAP - SCALE) / WEIGHT_BOOST_UNIT) as i32;
        assert_eq!(weight_of_prio(cap_prio), WEIGHT_CAP);
        assert_eq!(weight_of_prio(cap_prio + 1), WEIGHT_CAP);
        assert_eq!(weight_of_prio(i32::MAX), WEIGHT_CAP);
        // 单调不降全域抽查。
        let mut p = i32::MIN;
        while p < i32::MAX - 100 {
            assert!(weight_of_prio(p) <= weight_of_prio(p + 100));
            p += 101;
        }
    }

    /// 表驱动钉板：slice_virtual 换算律。
    #[test]
    fn slice_virtual_law() {
        // 基线等权：grant 原样过（weight=SCALE 时商 = grant）。
        assert_eq!(slice_virtual(1_000_000, 0), 1_000_000);
        // boost 16 级 = 权重 2048 = 恰半：虚拟片减半。
        assert_eq!(slice_virtual(1_000_000, 16), 500_000);
        // 下限 1：小 grant + 顶权重整除归 0 → 抬 1。
        assert_eq!(slice_virtual(1, i32::MAX), 1);
        assert_eq!(slice_virtual(0, 0), 1); // 零宽片也抬 1
        assert_eq!(slice_virtual(1023, i32::MAX), 1); // 1023*1024/2^20 = 0.999 → 1
        // grant = u64::MAX 极端防御：u128 积 2^74 不溢出。
        assert_eq!(
            slice_virtual(u64::MAX, 0),
            u64::MAX
        );
        // 单调：同 grant 下 boost 越高虚拟片越短（不增）。
        let mut prev = slice_virtual(10_000_000, 0);
        for p in [1, 2, 4, 8, 16, 100, 1000, 20_000, i32::MAX] {
            let cur = slice_virtual(10_000_000, p);
            assert!(cur <= prev);
            prev = cur;
        }
    }

    /// tick 记账：饱和递减 + vruntime 累加对拍。
    #[test]
    fn tick_account_law() {
        // 常规递减（同值双 delta = 旧单 delta 语义）。
        assert_eq!(tick_account(1000, 5000, 300, 300, 0), (700, 5300, 300));
        // 恰耗尽边界。
        assert_eq!(tick_account(300, 5000, 300, 300, 0), (0, 5300, 300));
        // 超耗尽 → 饱和 0（不出负片）。
        assert_eq!(
            tick_account(100, 5000, u64::MAX, u64::MAX, 0),
            (0, _huge_vdelta(), _huge_vdelta())
        );
        // boost 任务 vdelta 缩权：16 级 = 半权。
        assert_eq!(tick_account(1000, 0, 1000, 1000, 16), (0, 500, 500));
        // vruntime 顶饱和防御。
        assert_eq!(
            tick_account(10, u64::MAX, 10, 10, 0),
            (0, u64::MAX, 10)
        );
        // delta=0 零推进（idle tick 防御面）。
        assert_eq!(tick_account(1000, 5000, 0, 0, 0), (1000, 5000, 0));
    }

    /// deadline 预算片与 fair vruntime 的双 delta 律：slice 走原始周期，
    /// vruntime 走不变算力缩放周期——小核/DVFS 半算力下预算仍按墙钟扣。
    #[test]
    fn tick_account_split_delta_law() {
        // 半算力：raw=1000 → slice 恰耗尽；scaled=500 → vruntime 只前进 500。
        assert_eq!(tick_account(1000, 5000, 1000, 500, 0), (0, 5500, 500));
        // 同值退化为旧语义（对称满频零漂移）。
        assert_eq!(tick_account(1000, 5000, 500, 500, 0), (500, 5500, 500));
        // boost 权重只作用于 vruntime，不改变 slice 的原始周期扣减。
        assert_eq!(tick_account(1000, 0, 1000, 500, 16), (0, 250, 250));
    }

    fn _huge_vdelta() -> u64 {
        (u64::MAX as u128 * SCALE as u128 / weight_of_prio(0) as u128) as u64
    }

    /// 耗尽判。
    #[test]
    fn exhausted() {
        assert!(slice_exhausted(0));
        assert!(!slice_exhausted(1));
        assert!(!slice_exhausted(u64::MAX));
    }

    /// fair VD 重臂资格。
    #[test]
    fn fair_rearm_gate() {
        assert!(fair_rearm_vd(0, false)); // 常态 fair
        assert!(fair_rearm_vd(999, false)); // 恰低于 deadline 带
        assert!(!fair_rearm_vd(1000, true)); // deadline 不重臂
        assert!(!fair_rearm_vd(1001, true));
        // 判据以 prio 为准：两参矛盾时仍按带序判。
        assert!(!fair_rearm_vd(0, true)); // prio fair 但标 deadline → 拒
        assert!(!fair_rearm_vd(1000, false)); // prio 带内未标 → 仍拒
    }

    /// deadline 周期面：period_due × replenish 状态机。
    #[test]
    fn deadline_period_cycle() {
        let st = |vd: u64, sl: u64, p: u64, b: i32| DeadlineState {
            vdeadline: vd,
            slice_left: sl,
            period: p,
            budget: b,
        };
        // 周期未到。
        assert!(!period_due(99, &st(100, 0, 10, 5)));
        // 恰到边界（≥ 含等）。
        assert!(period_due(100, &st(100, 0, 10, 5)));
        assert!(period_due(101, &st(100, 0, 10, 5)));
        // 0 周期 = 无重臂面，永不周期到。
        assert!(!period_due(u64::MAX, &st(0, 0, 0, 5)));
        // replenish：vd += period + 新预算。
        let (vd, sl) = replenish(100, &st(100, 0, 1000, 500));
        assert_eq!((vd, sl), (1100, 500));
        // budget=0：保持现值（不踩死）。
        let (vd, sl) = replenish(100, &st(100, 77, 1000, 0));
        assert_eq!((vd, sl), (1100, 77));
        // budget<0：同 0 形。
        let (vd, sl) = replenish(100, &st(100, 77, 1000, -3));
        assert_eq!((vd, sl), (1100, 77));
        // vd 顶饱和防御：不 wrap 回远古。
        let (vd, sl) = replenish(u64::MAX, &st(u64::MAX, 0, 10, 5));
        assert_eq!((vd, sl), (u64::MAX, 5));
        // 周期链：连续 replenish 3 期无漂移。
        let mut s = st(100, 500, 100, 500);
        for k in 1..=3u64 {
            let (vd, sl) = replenish(0, &s);
            s = st(vd, sl, s.period, s.budget);
            assert_eq!((s.vdeadline, s.slice_left), (100 + 100 * k, 500));
        }
    }

    /// S5-c throttle 准入三与门。
    #[test]
    fn throttle_gate() {
        // 全满足 → 准入。
        assert!(throttle_admissible(1000, 100, 0, false));
        // 非 deadline → 拒。
        assert!(!throttle_admissible(999, 100, 0, false));
        // 预算未设 → 拒。
        assert!(!throttle_admissible(1000, 0, 0, false));
        assert!(!throttle_admissible(1000, -1, 0, false));
        // 片未耗尽 → 拒。
        assert!(!throttle_admissible(1000, 100, 1, false));
        // 已限流 → 拒（幂等防重复置位）。
        assert!(!throttle_admissible(1000, 100, 0, true));
    }

    /// 预算授片分派律：三态 + 边界。
    #[test]
    fn dl_grant_law() {
        // deadline + budget>0 → Some(budget)。
        assert_eq!(dl_grant(PRIO_DEADLINE, 100), Some(100));
        assert_eq!(dl_grant(i32::MAX, 1), Some(1));
        // budget=0 / 负 → None（无预算面回落 class 面，不被踩死）。
        assert_eq!(dl_grant(PRIO_DEADLINE, 0), None);
        assert_eq!(dl_grant(PRIO_DEADLINE, -1), None);
        // 非 deadline → None（threshold>0 也拒——两门独立合取）。
        assert_eq!(dl_grant(PRIO_DEADLINE - 1, 100), None);
        assert_eq!(dl_grant(0, 100), None);
        assert_eq!(dl_grant(i32::MIN, 100), None);
        // i32::MAX 不溢出：as u64 零符号扩展（spawn 面 min i32::MAX 截断
        // 语义既存，非本律引入）。
        assert_eq!(dl_grant(PRIO_DEADLINE, i32::MAX), Some(i32::MAX as u64));
    }

    /// CBS 延期重臂律（Scheduler v2.0 Wave 0）：常规推进 + 逾期重锚 + 零周期 + 饱和。
    #[test]
    fn replenish_cbs_law() {
        // period == 0：原样返回 vdeadline。
        assert_eq!(replenish_cbs(5000, 100, 0), 100);
        assert_eq!(replenish_cbs(0, u64::MAX, 0), u64::MAX);
        // 常规周期到（now < vdeadline + period）：vdeadline + period，不漂移相位。
        assert_eq!(replenish_cbs(100, 100, 1000), 1100);
        assert_eq!(replenish_cbs(1099, 100, 1000), 1100);
        // 恰逾期 1 整期（now == vdeadline + period）：CBS postponement → now + period。
        assert_eq!(replenish_cbs(1100, 100, 1000), 2100);
        // 长睡/冻结后逾期多期：一次重锚到 now + period（杜绝多期背靠背突发）。
        assert_eq!(replenish_cbs(50_000, 100, 1000), 51_000);
        // u64::MAX 饱和防御：不回绕。
        assert_eq!(replenish_cbs(u64::MAX - 5, 100, 1000), u64::MAX);
        assert_eq!(replenish_cbs(100, u64::MAX - 5, 1000), u64::MAX);
        assert_eq!(replenish_cbs(u64::MAX, u64::MAX, 10), u64::MAX);
    }

    // ---- Scheduler v2.1: FrameTokenPool & FrameGroupPid 单测 ----

    /// 基础全生命周期（Mint → Active → Account → Redeem）与预算守恒。
    #[test]
    fn frame_token_basic_lifecycle_and_budget_conservation() {
        const CAP: u64 = 24_000_000;
        let pool: FrameTokenPool<16> = FrameTokenPool::new(CAP);
        assert_eq!(pool.capacity(), 16);
        assert_eq!(pool.pool_budget_cap_ns(), CAP);
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        let slot = pool.mint(10_000_000, 6_000_000, 0xF0, 1_000_000).unwrap();
        assert_eq!(pool.pool_budget_rem_ns(), CAP - 6_000_000);
        assert_eq!(pool.slot_state(slot), Some(TokenState::Minted));
        assert_eq!(pool.active_for_tid(42), None);

        let dl = pool.activate(slot, 42, 1_500_000).unwrap();
        assert_eq!(dl, 10_000_000);
        assert_eq!(pool.slot_state(slot), Some(TokenState::Active));
        assert_eq!(pool.active_for_tid(42), Some((slot, 10_000_000, 0xF0)));

        // 部分记账：未耗尽且未逾期，保持 Active。
        assert!(!pool.account_and_check(slot, 2_000_000, 3_500_000));
        assert_eq!(pool.slot_state(slot), Some(TokenState::Active));

        // 按期核销：返还预算一次并解除活跃绑定。
        assert_eq!(pool.redeem(slot, 4_000_000), Ok(()));
        assert_eq!(pool.slot_state(slot), Some(TokenState::Redeemed));
        assert_eq!(pool.active_for_tid(42), None);
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
    }

    /// 重放保护：已核销令牌再核销/再激活、已激活令牌二次激活均返 BadState（-EBADSTATE）。
    #[test]
    fn frame_token_replay_returns_bad_state() {
        const CAP: u64 = 24_000_000;
        let pool: FrameTokenPool<8> = FrameTokenPool::new(CAP);

        let s1 = pool.mint(10_000_000, 6_000_000, 0xF0, 1_000_000).unwrap();
        assert_eq!(pool.activate(s1, 10, 1_500_000), Ok(10_000_000));
        // Active 不可二次激活。
        assert_eq!(pool.activate(s1, 11, 2_000_000), Err(FrameTokenErr::BadState));
        assert_eq!(pool.active_for_tid(10), Some((s1, 10_000_000, 0xF0)));
        assert_eq!(pool.active_for_tid(11), None);

        // 首次核销成功，重放均返 BadState 且绝不双退预算。
        assert_eq!(pool.redeem(s1, 3_000_000), Ok(()));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
        assert_eq!(pool.redeem(s1, 3_500_000), Err(FrameTokenErr::BadState));
        assert_eq!(pool.activate(s1, 10, 3_500_000), Err(FrameTokenErr::BadState));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        // 未激活 Minted 令牌显式核销 = 撤销铸造，重放同样返 BadState。
        let s2 = pool.mint(10_000_000, 5_000_000, 0x0F, 4_000_000).unwrap();
        assert_eq!(pool.redeem(s2, 4_500_000), Ok(()));
        assert_eq!(pool.redeem(s2, 4_600_000), Err(FrameTokenErr::BadState));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
    }

    /// 过期保护：逾期激活/逾期核销/过期清扫均迁入 Expired 并返 TimedOut（-ETIMEDOUT），预算只退一次。
    #[test]
    fn frame_token_expired_returns_timed_out() {
        const CAP: u64 = 24_000_000;
        let pool: FrameTokenPool<8> = FrameTokenPool::new(CAP);

        // 1) 激活入口发现逾期（now >= deadline）。
        let s1 = pool.mint(5_000, 4_000_000, 0x0F, 1_000).unwrap();
        assert_eq!(pool.activate(s1, 1, 5_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.slot_state(s1), Some(TokenState::Expired));
        assert_eq!(pool.redeem(s1, 5_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        // 2) Minted 态逾期核销。
        let s2 = pool.mint(8_000, 4_000_000, 0x0F, 5_000).unwrap();
        assert_eq!(pool.redeem(s2, 8_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.redeem(s2, 9_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        // 3) Active 态逾期核销。
        let s3 = pool.mint(12_000, 4_000_000, 0x0F, 9_000).unwrap();
        assert_eq!(pool.activate(s3, 2, 10_000), Ok(12_000));
        assert_eq!(pool.redeem(s3, 12_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.active_for_tid(2), None);
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        // 4) sweep_expired 同时清扫过期 Minted 与过期 Active。
        let s4 = pool.mint(20_000, 3_000_000, 0x01, 15_000).unwrap();
        let s5 = pool.mint(20_000, 3_000_000, 0x02, 15_000).unwrap();
        assert_eq!(pool.activate(s5, 3, 16_000), Ok(20_000));
        assert_eq!(pool.sweep_expired(19_999), 0);
        assert_eq!(pool.sweep_expired(20_000), 2);
        assert_eq!(pool.sweep_expired(25_000), 0);
        assert_eq!(pool.redeem(s4, 20_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.redeem(s5, 20_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
    }

    /// 池耗尽（-ENOMEM，预算耗尽 + 槽位耗尽回滚预算）、非法参数（-EINVAL）与坏句柄（-EBADF）。
    #[test]
    fn frame_token_pool_exhaustion_budget_and_slots() {
        // 预算池耗尽 + mint 入口自动过期清扫解围。
        let pool: FrameTokenPool<8> = FrameTokenPool::new(12_000_000);
        let a = pool.mint(10_000, 6_000_000, 0xF0, 1_000).unwrap();
        let b = pool.mint(10_000, 6_000_000, 0xF0, 1_000).unwrap();
        assert_eq!(pool.pool_budget_rem_ns(), 0);
        assert_eq!(
            pool.mint(10_000, 1, 0xF0, 5_000),
            Err(FrameTokenErr::PoolExhausted)
        );
        // 越过 a/b 截止期后铸造自动清扫，立刻拿回 12ms 预算。
        let d = pool.mint(20_000, 12_000_000, 0xF0, 10_000).unwrap();
        assert_eq!(pool.slot_state(a), Some(TokenState::Expired));
        assert_eq!(pool.slot_state(b), Some(TokenState::Expired));
        assert_eq!(pool.redeem(d, 15_000), Ok(()));
        assert_eq!(pool.pool_budget_rem_ns(), 12_000_000);

        // 槽位耗尽时绝不泄漏预扣预算，释放后可正确回收槽位。
        let small: FrameTokenPool<2> = FrameTokenPool::new(100_000_000);
        let x = small.mint(10_000, 1_000_000, 1, 1_000).unwrap();
        let y = small.mint(10_000, 1_000_000, 1, 1_000).unwrap();
        assert_eq!(small.pool_budget_rem_ns(), 98_000_000);
        assert_eq!(
            small.mint(10_000, 1_000_000, 1, 2_000),
            Err(FrameTokenErr::PoolExhausted)
        );
        assert_eq!(small.pool_budget_rem_ns(), 98_000_000);
        assert_eq!(small.redeem(x, 3_000), Ok(()));
        let z = small.mint(10_000, 2_000_000, 1, 3_000).unwrap();
        assert_eq!(small.redeem(y, 4_000), Ok(()));
        assert_eq!(small.redeem(z, 4_000), Ok(()));
        assert_eq!(small.pool_budget_rem_ns(), 100_000_000);

        // 非法参数与坏句柄。
        assert_eq!(
            pool.mint(1000, 0, 1, 500),
            Err(FrameTokenErr::InvalidArg)
        );
        assert_eq!(
            pool.mint(500, 1000, 1, 500),
            Err(FrameTokenErr::InvalidArg)
        );
        assert_eq!(
            pool.mint(400, 1000, 1, 500),
            Err(FrameTokenErr::InvalidArg)
        );
        assert_eq!(pool.activate(99, 1, 0), Err(FrameTokenErr::BadHandle));
        assert_eq!(pool.redeem(99, 0), Err(FrameTokenErr::BadHandle));
        let fresh: FrameTokenPool<4> = FrameTokenPool::new(10_000);
        assert_eq!(fresh.activate(0, 1, 0), Err(FrameTokenErr::BadHandle));
        assert_eq!(fresh.redeem(0, 0), Err(FrameTokenErr::BadHandle));
    }

    /// 恶意应用死循环防护：`account_and_check` 预算归零或越过截止期即原子剥离 EDF 并返还预算一次。
    #[test]
    fn frame_token_anti_infinite_loop_auto_revocation() {
        const CAP: u64 = 24_000_000;
        let pool: FrameTokenPool<8> = FrameTokenPool::new(CAP);

        let slot = pool.mint(16_000_000, 6_000_000, 0xF0, 1_000_000).unwrap();
        assert_eq!(pool.activate(slot, 99, 1_100_000), Ok(16_000_000));

        // 连续 5 次 1ms tick 未耗尽。
        for tick in 1..=5u64 {
            assert!(!pool.account_and_check(slot, 1_000_000, 1_100_000 + tick * 1_000_000));
            assert!(pool.active_for_tid(99).is_some());
        }
        // 第 6 次 tick 预算归零：立即触发自动剥离并返回 true。
        assert!(pool.account_and_check(slot, 1_000_000, 7_100_000));
        assert_eq!(pool.active_for_tid(99), None);
        assert_eq!(pool.slot_state(slot), Some(TokenState::Expired));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        // 重复记账与迟来核销均不二次退预算。
        assert!(!pool.account_and_check(slot, 1_000_000, 8_100_000));
        assert_eq!(pool.redeem(slot, 8_200_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        // 预算未耗尽但物理时间越过 vsync_deadline_ns 同样立刻剥离。
        let s2 = pool.mint(20_000_000, 6_000_000, 0xF0, 10_000_000).unwrap();
        assert_eq!(pool.activate(s2, 100, 10_500_000), Ok(20_000_000));
        assert!(pool.account_and_check(s2, 100, 20_000_000));
        assert_eq!(pool.active_for_tid(100), None);
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
    }

    /// 每线程至多一枚 Active 令牌：第二枚激活自动顶替第一枚；失败的激活不误伤既有活跃令牌。
    #[test]
    fn frame_token_supersede_single_active_per_tid() {
        const CAP: u64 = 24_000_000;
        let pool: FrameTokenPool<8> = FrameTokenPool::new(CAP);

        let t1 = pool.mint(10_000_000, 5_000_000, 0x0F, 1_000_000).unwrap();
        let t2 = pool.mint(20_000_000, 5_000_000, 0xF0, 1_000_000).unwrap();
        let t3 = pool.mint(20_000_000, 5_000_000, 0x33, 1_000_000).unwrap();

        assert_eq!(pool.activate(t1, 7, 1_500_000), Ok(10_000_000));
        assert_eq!(pool.activate(t3, 8, 1_500_000), Ok(20_000_000));
        assert_eq!(pool.pool_budget_rem_ns(), CAP - 15_000_000);

        // 线程 7 激活 t2 自动顶替 t1 并立即退还 t1 的 5ms 预算。
        assert_eq!(pool.activate(t2, 7, 2_000_000), Ok(20_000_000));
        assert_eq!(pool.slot_state(t1), Some(TokenState::Expired));
        assert_eq!(pool.redeem(t1, 2_000_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.active_for_tid(7), Some((t2, 20_000_000, 0xF0)));
        assert_eq!(pool.pool_budget_rem_ns(), CAP - 10_000_000);

        // 逾期令牌激活失败绝不误伤线程 8 正在持有的 t3。
        let t_exp = pool.mint(3_000_000, 2_000_000, 0xFF, 2_000_000).unwrap();
        assert_eq!(pool.activate(t_exp, 8, 3_500_000), Err(FrameTokenErr::TimedOut));
        assert_eq!(pool.active_for_tid(8), Some((t3, 20_000_000, 0x33)));

        // 显式 supersede_for_tid 只清理目标线程，不动其他线程。
        pool.supersede_for_tid(7);
        assert_eq!(pool.active_for_tid(7), None);
        assert_eq!(pool.active_for_tid(8), Some((t3, 20_000_000, 0x33)));
        assert_eq!(pool.redeem(t3, 4_000_000), Ok(()));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
    }

    /// 10,000 次随机五入口混合操作：全程预算有界，静默期严格精确守恒（`rem == cap`）。
    #[test]
    fn frame_token_five_entry_single_winner_conservation_10k_random() {
        const CAP: u64 = 24_000_000;
        let pool: FrameTokenPool<16> = FrameTokenPool::new(CAP);

        let mut rng: u64 = 0xD1B5_4A32_D192_ED03;
        let mut next = || -> u64 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        let mut now_ns: u64 = 1_000_000;
        let mut mints = 0u32;
        let mut activates = 0u32;
        let mut redeems = 0u32;
        let mut revokes = 0u32;
        let mut sweeps = 0u32;

        for _ in 0..10_000 {
            now_ns += (next() % 250_000) + 1;
            let op = next() % 13;
            match op {
                0..=2 => {
                    let budget = ((next() % 6) + 1) * 500_000; // 0.5ms .. 3.0ms
                    let horizon = ((next() % 10) + 2) * 500_000; // 1.0ms .. 5.5ms
                    let mask = (next() as u32) & 0xFF;
                    if pool.mint(now_ns + horizon, budget, mask, now_ns).is_ok() {
                        mints += 1;
                    }
                }
                3..=5 => {
                    let slot = (next() % 16) as u16;
                    let tid = (next() % 8) + 1;
                    if pool.activate(slot, tid, now_ns).is_ok() {
                        activates += 1;
                    }
                }
                6..=8 => {
                    let slot = (next() % 16) as u16;
                    let delta = ((next() % 6) + 1) * 500_000;
                    if pool.account_and_check(slot, delta, now_ns) {
                        revokes += 1;
                    }
                }
                9 => {
                    let slot = (next() % 16) as u16;
                    if pool.redeem(slot, now_ns).is_ok() {
                        redeems += 1;
                    }
                }
                10 => {
                    let tid = (next() % 8) + 1;
                    pool.supersede_for_tid(tid);
                }
                _ => {
                    sweeps += pool.sweep_expired(now_ns);
                }
            }
            assert!(pool.pool_budget_rem_ns() <= CAP);
        }

        // 静默期清扫全部未到期在途令牌后，池余额必须分毫不差等于上限。
        pool.sweep_expired(u64::MAX);
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
        for tid in 1..=8u64 {
            assert_eq!(pool.active_for_tid(tid), None);
        }
        assert!(mints > 500 && activates > 100 && redeems > 50 && revokes > 20 && sweeps > 20);
    }

    /// 跨代防 ABA 句柄：旧句柄在槽位被回收复用到新任务后必须返 `AccountResult::Stale`，
    /// 且 `revoke_handle` 必须返 `false`、绝不盗扣或错杀新任务的预算与活跃态。
    #[test]
    fn frame_token_stale_handle_cannot_steal_recycled_slot() {
        const CAP: u64 = 24_000_000;
        let pool: FrameTokenPool<1> = FrameTokenPool::new(CAP);

        // 任务 A 铸造并激活唯一槽位 0，取得旧代句柄 old_handle。
        let slot_a = pool.mint(10_000_000, 6_000_000, 0x0F, 1_000_000).unwrap();
        assert_eq!(slot_a, 0);
        let minted_handle = pool.handle_of(slot_a).unwrap();
        assert_ne!(minted_handle, FRAME_TOKEN_NONE);
        assert_eq!(pool.activate(slot_a, 10, 1_500_000), Ok(10_000_000));
        let old_handle = pool.handle_of(slot_a).unwrap();
        assert_eq!(old_handle, minted_handle);
        assert_eq!(unpack_handle(old_handle).0, slot_a);
        assert_eq!(
            pool.account_handle(old_handle, 1_000_000, 2_000_000),
            AccountResult::Active
        );

        // 任务 A 正常核销后，old_handle 立刻失效（Stale / revoke=false）。
        assert_eq!(pool.redeem(slot_a, 3_000_000), Ok(()));
        assert_eq!(pool.handle_of(slot_a), None);
        assert_eq!(
            pool.account_handle(old_handle, 1_000_000, 3_500_000),
            AccountResult::Stale
        );
        assert!(!pool.revoke_handle(old_handle, 3_500_000));
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        // 任务 B 复用同一槽位 0，获得新 epoch 的 new_handle。
        let slot_b = pool.mint(20_000_000, 6_000_000, 0xF0, 4_000_000).unwrap();
        assert_eq!(slot_b, slot_a);
        assert_eq!(pool.activate(slot_b, 20, 4_500_000), Ok(20_000_000));
        let new_handle = pool.handle_of(slot_b).unwrap();
        assert_ne!(new_handle, old_handle);
        assert_eq!(unpack_handle(new_handle).0, slot_b);
        assert_ne!(unpack_handle(new_handle).1, unpack_handle(old_handle).1);

        // 任务 A 的过期句柄与哨兵句柄均无法盗扣或撤销任务 B 的复用槽位。
        assert_eq!(
            pool.account_handle(old_handle, 6_000_000, 5_000_000),
            AccountResult::Stale
        );
        assert!(!pool.revoke_handle(old_handle, 5_000_000));
        assert_eq!(
            pool.account_handle(FRAME_TOKEN_NONE, 6_000_000, 5_000_000),
            AccountResult::Stale
        );
        assert!(!pool.revoke_handle(FRAME_TOKEN_NONE, 5_000_000));

        // 校验任务 B 的 6ms 预算毫发无损：扣 5ms 仍 Active，再扣 1ms 才触发 Revoked。
        assert_eq!(pool.slot_state(slot_b), Some(TokenState::Active));
        assert_eq!(pool.active_for_tid(20), Some((slot_b, 20_000_000, 0xF0)));
        assert_eq!(pool.pool_budget_rem_ns(), CAP - 6_000_000);
        assert_eq!(
            pool.account_handle(new_handle, 5_000_000, 6_000_000),
            AccountResult::Active
        );
        assert_eq!(
            pool.account_handle(new_handle, 1_000_000, 7_000_000),
            AccountResult::Revoked
        );
        assert_eq!(pool.slot_state(slot_b), Some(TokenState::Expired));
        assert_eq!(pool.active_for_tid(20), None);
        assert_eq!(pool.pool_budget_rem_ns(), CAP);

        // 合法活跃句柄的 revoke_handle（任务退出撤销）：单赢家结算并退预算一次，重复调用幂等返 false。
        let slot_c = pool.mint(30_000_000, 5_000_000, 0x33, 8_000_000).unwrap();
        assert_eq!(pool.activate(slot_c, 30, 8_500_000), Ok(30_000_000));
        let h_c = pool.handle_of(slot_c).unwrap();
        assert!(pool.revoke_handle(h_c, 9_000_000));
        assert!(!pool.revoke_handle(h_c, 9_000_000));
        assert_eq!(pool.slot_state(slot_c), Some(TokenState::Expired));
        assert_eq!(pool.active_for_tid(30), None);
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
    }

    /// 并发同 TID `activate()` 竞态：4 线程同步激活同一 TID 的 4 枚令牌，
    /// 经 `supersede_other_for_tid` 收敛后每轮恒有且仅有 1 枚活跃令牌且预算精确守恒。
    #[test]
    fn frame_token_concurrent_same_tid_activate_keeps_at_most_one() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        const CAP: u64 = 24_000_000;
        const TID: u64 = 77;
        let pool = Arc::new(FrameTokenPool::<8>::new(CAP));

        for round in 0..100u64 {
            let now = 1_000_000 + round * 100_000;
            let deadline = now + 50_000;
            let slots: [u16; 4] = [
                pool.mint(deadline, 2_000_000, 0x01, now).unwrap(),
                pool.mint(deadline, 2_000_000, 0x02, now).unwrap(),
                pool.mint(deadline, 2_000_000, 0x04, now).unwrap(),
                pool.mint(deadline, 2_000_000, 0x08, now).unwrap(),
            ];
            let barrier = Arc::new(Barrier::new(4));
            let mut workers = Vec::with_capacity(4);
            for slot in slots {
                let p = Arc::clone(&pool);
                let b = Arc::clone(&barrier);
                workers.push(thread::spawn(move || {
                    b.wait();
                    let _ = p.activate(slot, TID, now + 10);
                }));
            }
            for w in workers {
                w.join().unwrap();
            }

            let active_count = (0..8u16)
                .filter(|&s| pool.slot_state(s) == Some(TokenState::Active))
                .count();
            assert_eq!(active_count, 1, "round {round}: must converge to exactly 1 active token");
            assert!(pool.active_for_tid(TID).is_some());

            pool.supersede_for_tid(TID);
            assert_eq!(pool.active_for_tid(TID), None);
            assert_eq!(pool.pool_budget_rem_ns(), CAP);
        }
    }

    /// 真实多线程 SMP 竞态：4 线程并发冲刷五入口，校验零 ABA 错杀与严格预算守恒。
    #[test]
    fn frame_token_multithreaded_five_entry_race_conservation() {
        use std::sync::Arc;
        use std::thread;

        const CAP: u64 = 24_000_000;
        let pool = Arc::new(FrameTokenPool::<16>::new(CAP));
        let mut handles = Vec::new();

        for worker in 0..4u64 {
            let p = Arc::clone(&pool);
            handles.push(thread::spawn(move || {
                let mut rng = 0x9E37_79B9_7F4A_7C15u64 ^ (worker.wrapping_mul(0xBF58_476D_1CE4_E5B9));
                let mut next = || -> u64 {
                    rng ^= rng << 13;
                    rng ^= rng >> 7;
                    rng ^= rng << 17;
                    rng
                };
                let mut now_ns = 1_000_000u64 + worker * 13_337;
                for _ in 0..2_500 {
                    now_ns += (next() % 200_000) + 1;
                    let slot = (next() % 16) as u16;
                    let tid = (next() % 6) + 1;
                    match next() % 7 {
                        0 => {
                            let budget = ((next() % 8) + 1) * 500_000;
                            let _ = p.mint(now_ns + 1_500_000, budget, 0xF0, now_ns);
                        }
                        1 => {
                            let _ = p.activate(slot, tid, now_ns);
                        }
                        2 => {
                            let _ = p.account_and_check(slot, 1_500_000, now_ns);
                        }
                        3 => {
                            let _ = p.redeem(slot, now_ns);
                        }
                        4 => {
                            p.supersede_for_tid(tid);
                        }
                        5 => {
                            let _ = p.sweep_expired(now_ns);
                        }
                        _ => {
                            let _ = p.active_for_tid(tid);
                        }
                    }
                    assert!(p.pool_budget_rem_ns() <= CAP);
                }
            }));
        }

        for h in handles {
            h.join().unwrap();
        }
        pool.sweep_expired(u64::MAX);
        assert_eq!(pool.pool_budget_rem_ns(), CAP);
    }

    /// LTPO 120Hz 掉帧预警：>85% 耗时立刻置 open_up=true 并快速拉升 uclamp_min 至满格。
    #[test]
    fn frame_group_pid_120hz_jank_swift_ramp_and_open_up() {
        const P120: u64 = 8_333_333;
        let mut pid = FrameGroupPid::new();
        let mut prev = 0u32;

        for frame in 1..=6u32 {
            let (uclamp, open_up) = pid.update(P120, 7_600_000); // 91.2% > 85%
            assert!(open_up, "frame {frame} > 85% must set open_up=true");
            assert!(uclamp >= prev && uclamp <= FrameGroupPid::UCLAMP_MAX);
            assert_eq!(pid.miss_streak, frame);
            prev = uclamp;
        }
        assert_eq!(prev, FrameGroupPid::UCLAMP_MAX);
    }

    /// 120Hz 轻滑降频省电：连续 <55% 耗时经单帧滞回后平滑阶梯回落至 0。
    #[test]
    fn frame_group_pid_120hz_light_scroll_smooth_step_down() {
        const P120: u64 = 8_333_333;
        let mut pid = FrameGroupPid::new();
        for _ in 0..3 {
            let (_, open_up) = pid.update(P120, 9_000_000);
            assert!(open_up);
        }
        let peak = pid.uclamp_min;
        assert!(peak >= 512);

        // 第 1 帧轻帧滞回不骤降，防止单帧波动误撤大核。
        let (u1, open1) = pid.update(P120, 3_000_000); // 36% < 55%
        assert!(!open1);
        assert_eq!(u1, peak);

        // 连续轻帧平滑单调阶梯下降直至 0，单步降幅有界（<= 96）。
        let mut prev = u1;
        for _ in 0..30 {
            let (u, open) = pid.update(P120, 3_000_000);
            assert!(!open);
            assert!(u <= prev);
            assert!(prev - u <= 96);
            prev = u;
        }
        assert_eq!(prev, 0);
    }

    /// 60Hz 舒适死区（55%..=85%）：保持 uclamp_min 恒定零抖动、不开启 open_up。
    #[test]
    fn frame_group_pid_60hz_deadband_stability() {
        const P60: u64 = 16_666_666;
        let mut pid = FrameGroupPid::new();
        pid.update(P60, 15_000_000); // 90%
        pid.update(P60, 15_000_000);
        let steady = pid.uclamp_min;
        assert!(steady > 0 && steady < FrameGroupPid::UCLAMP_MAX);

        for _ in 0..20 {
            let (u, open) = pid.update(P60, 11_500_000); // 69% ∈ [55%, 85%]
            assert!(!open);
            assert_eq!(u, steady);
        }
    }

    /// LTPO 120Hz → 10Hz → 60Hz → 1Hz 切档收敛：静帧低刷平滑收敛至 uclamp_min=0 省电。
    #[test]
    fn frame_group_pid_ltpo_10hz_and_1hz_power_saving_convergence() {
        const P120: u64 = 8_333_333;
        const P60: u64 = 16_666_666;
        const P10: u64 = 100_000_000;
        const P1: u64 = 1_000_000_000;

        let mut pid = FrameGroupPid::new();
        // 120Hz 高载拉起。
        for _ in 0..3 {
            pid.update(P120, 9_500_000);
        }
        assert!(pid.uclamp_min >= 700);

        // 切至 LTPO 10Hz 静态（2ms / 100ms = 2%）：平滑收敛至 0。
        for _ in 0..20 {
            let (_, open) = pid.update(P10, 2_000_000);
            assert!(!open);
        }
        assert_eq!(pid.uclamp_min, 0);

        // 60Hz 高载再拉起。
        for _ in 0..3 {
            pid.update(P60, 18_000_000);
        }
        assert!(pid.uclamp_min >= 700);

        // 切至 LTPO 1Hz 静态（2ms / 1000ms = 0.2%）：零溢出平滑收敛至 0。
        for _ in 0..20 {
            let (_, open) = pid.update(P1, 2_000_000);
            assert!(!open);
        }
        assert_eq!(pid.uclamp_min, 0);
    }

    /// PID 边界护栏：0 周期防除零、精确 55%/85% 边界、u64::MAX 防溢出。
    #[test]
    fn frame_group_pid_extreme_inputs_and_exact_boundaries() {
        let mut pid = FrameGroupPid::new();
        // target_period_ns == 0 绝不除零 panic。
        assert_eq!(pid.update(0, 5_000_000), (0, false));

        // 精确 85% 归死区，85%+1 触发拉升与 open_up。
        assert_eq!(pid.update(10_000, 8_500), (0, false));
        let (u_hi, open_hi) = pid.update(10_000, 8_501);
        assert!(open_hi && u_hi >= 64);

        // 精确 55% 归死区不降；55%-1 连续两帧触发下调。
        let (u_55, open_55) = pid.update(10_000, 5_500);
        assert!(!open_55 && u_55 == u_hi);
        assert_eq!(pid.easy_streak, 0);
        let (u_e1, open_e1) = pid.update(10_000, 5_499);
        assert!(!open_e1 && u_e1 == u_hi);
        let (u_e2, open_e2) = pid.update(10_000, 5_499);
        assert!(!open_e2 && u_e2 < u_hi);

        // u64::MAX 极端值不溢出且 uclamp_min 严格封顶 1024。
        let (u_max, open_max) = pid.update(1, u64::MAX);
        assert!(open_max && u_max <= FrameGroupPid::UCLAMP_MAX);
        let (u_eq, open_eq) = pid.update(u64::MAX, u64::MAX);
        assert!(open_eq && u_eq <= FrameGroupPid::UCLAMP_MAX);

        pid.reset();
        assert_eq!(pid, FrameGroupPid::new());
    }
}
