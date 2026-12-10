//! berry-bandface —— band 预算包络数学纯函数面（W3-Q19）。
//!
//! **动机**：v1.2 `调点调度-v1.2.md` §7 / ADR #42 第二段的带级预算
//! 包络（band）此前只活在 `sched/src/band.rs`——sched 依赖 HAL
//! global_asm，只 aarch64-unknown-none 可编，host 测不可达，ktest 只覆盖
//! boot 相。首越线单赢家律（`prev < quota ≤ prev + cycles`）、翻期追赶
//! （长停拍后常数步计算、饱和防溢出）、CAS 防双翻判序、配置三态的回归面需要一张 host
//! 可测的**钉板**：本 crate 把这些数学按值域抽成纯函数 + 表驱动测试，
//! `sched` 侧消费同一函数（零第二实现——抽离即唯一事实源，非镜像；
//! wqmatch/emface/dtbface 同款纪律）。
//!
//! 抽离面（与 sched 侧逐字对齐，改这里的语义 = 改 sched 行为）：
//! - [`BAND_SLOTS`]/[`BandBudget`]/[`BandBudget::OFF`]：槽形与关态槽
//!   单源（自 sched/src/band.rs 迁此，sched `pub use` re-export）。
//! - [`slot_ok`]:带号界门（`band < BAND_SLOTS`）。
//! - [`armed`]：执法门——quota/period **均正**才武装（任一 0 = 关）。
//! - [`configure_slot`]:配置三态判——越界拒 / OFF 态（清账 + 哨兵
//!   deadline 0）/ 武装态（首期 deadline = `now + period` 饱和加）。
//! - [`consumed_crossed`]:微记账首越线单赢家律——`prev < quota ≤
//!   prev + cycles` 恰一次 true（已在线上再记不重报；多核同挤也恰一
//!   个 true——fetch_add 返回值单赢家语义的纯面投影）。
//! - [`deadline_next`]：翻期到首个未来截止，保持原预算期相位，越出值域饱和到 `u64::MAX`。
//! - [`period_due`]：翻期资格判——`now < cur` 未到期 false / 到期才
//!   进 CAS 环。
//! - [`band_member`]：带成员豁免判——intent 即带键（§11）且 fair 任务
//!   （`prio_effective < PRIO_DEADLINE`——deadline 任务豁免，RT/deadline
//!   屏蔽不变量 §10）。
//! - [`BandAccount`]：Wave 2AS 起**热账本体**也迁入本面——每带 64B 对齐
//!   槽内合置公平票锁 + `consumed`/`deadline`/`throttled`。消费与翻期
//!   在同一把票锁内成对原子（翻期先清账后发布新 deadline），根治
//!   `sched/src/band.rs` 旧「CAS 后清账」窗里他核 fetch_add 被清零吞掉的
//!   多核丢账竞态；host 可直接并发线程钉板。
//! - [`BandAccount::consume_in_period`]：带 CBS 期内律的记账——**期界判断与
//!   记账在同一次票锁临界区内完成**（2026-12-10）。剪辑所依的期界与落账的
//!   期恒为同一期：对核翻期插在「读期界」与「记账」之间时，旧期的周期不再
//!   落进新期账、新期不再一开就误限流。原 `sched/src/class.rs`「锁外读
//!   快照剪辑 → 锁内记账」的两步形退役；无 `now` 的裸记账仍是 `consume`。
//!
//! 与冻结面的关系：`BANDS` static mut 槽镜像 + `CONSUMED`/`DEADLINES`
//! 原子账 + throttle/unthrottle 环扫（`&raw mut`/fetch_add/CAS 裸并发
//! 机械）留 sched（纪律不变）——本面只钉「预算怎么判/翻期怎么追」的
//! 数定律，不钉存储机械。时基（CNTVCT）以参数注入——纯面无时基依赖。
//!
//! PRIO_DEADLINE 单源在 `berry-sliceface`（W3-Q11 同款：sched
//! `class.rs` re-export 消费链不变）——本面自带一份常量供判据用，
//! 值同 `class::PRIO_DEADLINE`（1000）。

#![cfg_attr(not(test), no_std)]

use core::hint::spin_loop;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// 槽形与常量（自 sched/src/band.rs 单源迁此——sched 侧 re-export 后零第二实现）
// ---------------------------------------------------------------------------

/// band 静态表槽数。带词汇 0x00–0x05（intent 冻结编码，#58）+ 余量：
/// v1.2 §7 现役 = 0x01–0x04 ×4 带实例（0x05 MAINTENANCE 冻结不启用），
/// 0x00 = UNSPECIFIED 默认带（不设包络）。
pub const BAND_SLOTS: usize = 8;

/// deadline 任务优先级带序下界（`prio_effective ≥ PRIO_DEADLINE` =
/// deadline 任务——band 环扫豁免面）。值单源同 `berry-sliceface::
/// PRIO_DEADLINE`（sched `class.rs` re-export 链不变）。
pub const PRIO_DEADLINE: i32 = 1000;

/// 每带预算槽（CBS 同形语义，同 S5-c：每期至多 quota CPU 时长，超了等
/// 下期——整数周期数记账）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BandBudget {
    /// 每期预算（CNTVCT 周期数；0 = 该带不设包络）。
    pub quota: u64,
    /// 周期长度（CNTVCT 周期数；0 = 该带不设包络）。
    pub period: u64,
    /// 本期已耗（整数微记账；快照镜像——真账在 sched 侧 CONSUMED 原子
    /// 数组，state 合并点回填）。
    pub consumed: u64,
    /// 本期截止时刻（CNTVCT 周期数；事件驱动——无周期 tick。快照镜像
    /// ——真账在 sched 侧 DEADLINES 原子数组，翻期 CAS 面）。
    pub deadline: u64,
    /// 本期预算是否已耗尽（consume 首越线置位；period_check 翻期清）。
    pub throttled: bool,
}

impl BandBudget {
    /// 关闭态槽（quota/period 0 = 不设包络——表初值）。
    pub const OFF: BandBudget = BandBudget {
        quota: 0,
        period: 0,
        consumed: 0,
        deadline: 0,
        throttled: false,
    };
}

/// 带号界门（`slot(band)` 的 Option 面）：`band < BAND_SLOTS` 才在表内。
#[inline]
pub fn slot_ok(band: u8) -> bool {
    (band as usize) < BAND_SLOTS
}

/// 该带是否武装（`band_on` 判据单源）：quota/period 均正且带在表内。
/// 槽形参入（纯面无存储）——sched 侧传 `&BANDS[i]` 快照。
#[inline]
pub fn armed(b: &BandBudget) -> bool {
    b.quota != 0 && b.period != 0
}

/// 带级预算的 admission 利用率（Q12 定点——1.0 = 4096）：
/// `quota × 4096 / period`（向下取整；quota/period 同为 CNTVCT 周期，
/// 比值无量纲——与 `berry-safeck::dl_util_q12` 同律）。未武装（任一 0
/// 或越界读 OFF 槽）→ 0（不占 admission 头寸）。
#[inline]
pub const fn band_util_q12(b: &BandBudget) -> u64 {
    if b.quota == 0 || b.period == 0 {
        return 0;
    }
    (b.quota * 4096) / b.period
}

// ---------------------------------------------------------------------------
// 配置三态（configure 判序单源）
// ---------------------------------------------------------------------------

/// [`configure_slot`] 的三态出参（configure 语义钉板）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigOut {
    /// 带越界 / quota/period 任一 0 → 关态：槽 = OFF、原子账清零、
    /// deadline 哨兵 0。`deadline` 字段 = 须写回 DEADLINES 的值（0）。
    Off,
    /// 武装：首期 deadline = `now + period`（饱和加），清账开新期。
    Armed { deadline: u64 },
}

/// 配置某带包络的判定芯（`configure` 判序单源）：越界 → [`ConfigOut::Off`]
/// （sched 侧 early-return false 不写面——这里显式分态）；quota/period
/// 任一 0 → Off（清账翻期义）；均正 → Armed（首期 deadline = now +
/// period 饱和加）。
///
/// 注意：越界（None）与关态（Off）在 sched 侧返回值同为 false——差异在
/// 写入面：越界零写入（不碰表/原子账），关态写 OFF + 清账。返回 bool 由
/// Armed 判（sched 壳 `matches!(out, ConfigOut::Armed { .. })`）。
#[inline]
pub fn configure_slot(band: u8, quota: u64, period: u64, now: u64) -> Option<ConfigOut> {
    if !slot_ok(band) {
        return None; // 越界：sched 侧零写入 false（与 Off 区分——不碰表）
    }
    if quota == 0 || period == 0 {
        return Some(ConfigOut::Off);
    }
    Some(ConfigOut::Armed { deadline: now.saturating_add(period) })
}

// ---------------------------------------------------------------------------
// 微记账首越线（consume 判定律单源）
// ---------------------------------------------------------------------------

/// 微记账一步的判定芯（`consume` 单赢家律单源）：返回 `Some(crossed)`
/// = 已记账后判定（crossed = 首越线）；`None` = 不记账（带越界 / 包络
/// 关——sched 侧 early-return false）。
///
/// 首越线律：`now >= quota && prev < quota`——prev 是 fetch_add 返回的
/// 旧值，now = prev + cycles 饱和加。已在线上（prev ≥ quota）再记不重
/// 报（一次性信号）；多核同挤越线 fetch_add 返回值全局恰一次落在
/// `prev < quota` 侧——单赢家。u64 环绕 = 单期累计 2^64 CNTVCT 周期
/// （@1GHz ≈ 584 年）——不可达，不设防。
#[inline]
pub fn consumed_crossed(band: u8, b: &BandBudget, cycles: u64, prev: u64) -> Option<bool> {
    if !slot_ok(band) || !armed(b) {
        return None;
    }
    let now = prev.saturating_add(cycles);
    Some(now >= b.quota && prev < b.quota)
}

// ---------------------------------------------------------------------------
// 翻期数学（period_check 判序单源）
// ---------------------------------------------------------------------------

/// 从 `cur` 的预算期相位计算严格晚于 `now` 的第一个截止；越界饱和到 `u64::MAX`。
/// 未到期或 `period == 0` 时返回 `cur`。仅跨多期才求余，不逐期追赶。
#[inline]
pub fn deadline_next(cur: u64, period: u64, now: u64) -> u64 {
    if now < cur || period == 0 {
        return cur;
    }
    let elapsed = now - cur;
    if elapsed < period {
        return cur.saturating_add(period);
    }
    // 自最近期界已走过 elapsed % period；即使恰好落在期界，也要翻到下一期。
    now.saturating_add(period - elapsed % period)
}

/// 翻期资格判（period_check CAS 环的入环门单源）：`now < cur` 未到期
/// false（含他核刚翻过的未来期）；到期（now ≥ cur）才算新截止并争夺 CAS。
/// 越界 / 包络关 → None（sched 侧 early-return false）。
#[inline]
pub fn period_due(band: u8, b: &BandBudget, cur: u64, now: u64) -> Option<bool> {
    if !slot_ok(band) || !armed(b) {
        return None;
    }
    Some(now >= cur)
}

// ---------------------------------------------------------------------------
// 带成员豁免判（band_member 单源——throttle/unthrottle 环扫共享）
// ---------------------------------------------------------------------------

/// 带成员判定（`band_member` 单源）：intent 即带键（§11，读 effective
/// ——§3.6 一律看 effective）；deadline 任务豁免（RT/deadline 屏蔽不变
/// 量 §10——其 THROTTLE 位归 S5-c 逐任务执法独占）。
#[inline]
pub fn band_member(intent_effective: u8, prio_effective: i32, band: u8) -> bool {
    intent_effective == band && prio_effective < PRIO_DEADLINE
}

// ---------------------------------------------------------------------------
// 热账本体（Wave 2AS：BandAccount——消费/翻期同锁成对原子）
// ---------------------------------------------------------------------------

/// 每带热账的**公平票锁**（FIFO——两枚 `AtomicU32`，共 8B）。
///
/// 只护 `BandAccount` 内三热字的**写-写**配对（consume vs period_check /
/// configure）；读者（snapshot / throttled / deadline）不取锁，走原子
/// Acquire/Relaxed 语义。临界窗只有几条访存指令——票锁等待面极短。
#[repr(C)]
struct TicketLock {
    next: AtomicU32,
    serving: AtomicU32,
}

impl TicketLock {
    const fn new() -> Self {
        Self { next: AtomicU32::new(0), serving: AtomicU32::new(0) }
    }

    /// 取号入队；本核自旋直到叫号。FIFO 保证无饿死。
    #[inline]
    fn acquire(&self) {
        let ticket = self.next.fetch_add(1, Ordering::Relaxed);
        while self.serving.load(Ordering::Acquire) != ticket {
            spin_loop();
        }
    }

    /// 叫下一个号（Release——锁内写面在此对读者发布）。
    #[inline]
    fn release(&self) {
        self.serving.fetch_add(1, Ordering::Release);
    }
}

/// 每带 64B 对齐热账槽：票锁 + `consumed` + `deadline` + `throttled`。
///
/// **Wave 2AS 修的竞态**：旧 `sched/src/band.rs` 翻期形是「deadline CAS
/// 赢家 → 再清 consumed/throttled」。CAS 与清账之间他核 `consume` 的
/// fetch_add 落在旧账上，随后被清零——新周期第一笔消费被吞。本类型把
/// 消费与翻期放进同一把票锁：
///
/// - `consume`：锁内 fetch_add + 首越线判 + throttled 置位；
/// - `consume_in_period`：锁内读期界 → 期内律剪辑 → 同一把锁内记账
///   （2026-12-10——剪辑与翻期也成对原子，见该方法注）；
/// - `period_check`：锁内清账 → 清限流 → **最后 Release 发布新 deadline**；
/// - 读者见新 deadline（Acquire）即见清零后的账（发布序）。
///
/// 锁与数据同槽（64B 行内合置）：不跨带伪共享，也不额外占行。
#[repr(C, align(64))]
pub struct BandAccount {
    lock: TicketLock,
    consumed: AtomicU64,
    deadline: AtomicU64,
    throttled: AtomicBool,
}

const _: () = assert!(core::mem::align_of::<BandAccount>() == 64);
const _: () = assert!(core::mem::size_of::<BandAccount>() == 64);

impl BandAccount {
    /// 关态初值（deadline 0 = 永未到期；consumed 0；不限流）。
    pub const fn new() -> Self {
        Self {
            lock: TicketLock::new(),
            consumed: AtomicU64::new(0),
            deadline: AtomicU64::new(0),
            throttled: AtomicBool::new(false),
        }
    }

    /// 配置/重配面：清账 + 解限 + 发布首期 deadline（configure 单写者窗）。
    #[inline]
    pub fn configure(&self, deadline: u64) {
        self.lock.acquire();
        self.consumed.store(0, Ordering::Relaxed);
        self.throttled.store(false, Ordering::Release);
        self.deadline.store(deadline, Ordering::Release);
        self.lock.release();
    }

    /// 微记账一步：`cycles` 记入本期账，返回**首越线**（单赢家——锁内
    /// prev/now 判定全局恰一次 true）。quota=0（包络关）不记账返 false。
    #[inline]
    pub fn consume(&self, quota: u64, cycles: u64) -> bool {
        if quota == 0 {
            return false;
        }
        self.lock.acquire();
        let crossed = self.account_locked(quota, cycles);
        self.lock.release();
        crossed
    }

    /// 锁内记账核（调用方持票锁）：fetch_add + 首越线单赢家判 + 置限流
    /// 镜像。`consume` / [`Self::consume_in_period`] 共用——两条记账入口的
    /// 越线阈值逐位同源。
    #[inline]
    fn account_locked(&self, quota: u64, cycles: u64) -> bool {
        let prev = self.consumed.fetch_add(cycles, Ordering::Relaxed);
        let now = prev.saturating_add(cycles);
        let crossed = now >= quota && prev < quota;
        if crossed {
            self.throttled.store(true, Ordering::Release);
        }
        crossed
    }

    /// 带 CBS 期内律的记账一步：`delta` 周期数里**落在本期之内**的那一段记
    /// 入本期账，返回**首越线**（单赢家，同 [`Self::consume`]）。quota=0
    /// （包络关）不记账返 false。
    ///
    /// 期内律：本期起点 = `deadline − period`，记入量 = `min(delta, now −
    /// 起点)`（窗口端点 = delta 端点）。`now` 已过期界面账未翻时
    /// `now − 起点 ≥ period`，整段 `delta` 记给这一期——与原锁外剪辑同式。
    /// period=0 = 不剪辑（整段记本期）。
    ///
    /// **期界读、剪辑、记账在同一次票锁临界区内**（2026-12-10）：剪辑所依
    /// 的 `deadline` 与落账的期恒为同一期。原 `sched/src/class.rs` 形是
    /// 「锁外 `snapshot()` 读期界 → 剪辑 → 锁内 `consume`」，对核的
    /// [`Self::period_check`] 插在后两步之间时，按旧期界剪出来的量落进新期
    /// 账——旧期的周期让新期一开就误限流。本入口下翻期与记账任意次序，新期
    /// 账只含新期周期：翻期在前则剪辑按新期起点重算（旧期那一段不记，
    /// 同「记账在前、翻期随后清账」的结局）；记账在前则随后的翻期清账。
    /// 期界在锁内读（Relaxed——锁的 Release / Acquire 已把它带到本核前），
    /// 与 `period_check` 读法一致。
    #[inline]
    pub fn consume_in_period(&self, quota: u64, period: u64, delta: u64, now: u64) -> bool {
        if quota == 0 {
            return false;
        }
        self.lock.acquire();
        let start = self.deadline.load(Ordering::Relaxed).saturating_sub(period);
        let credited = if period == 0 { delta } else { delta.min(now.saturating_sub(start)) };
        let crossed = self.account_locked(quota, credited);
        self.lock.release();
        crossed
    }

    /// 事件驱动翻期：到期即清账 + 解限 + 发布下一期 deadline。period=0
    /// （包络关）或未到期返 false；翻期成功返 true。
    ///
    /// 锁内无 CAS——票锁已保证唯一翻期者；后进者取锁后重读 deadline，
    /// 见未来期即 false。
    #[inline]
    pub fn period_check(&self, period: u64, now: u64) -> bool {
        if period == 0 {
            return false;
        }
        self.lock.acquire();
        let cur = self.deadline.load(Ordering::Relaxed);
        if now < cur {
            self.lock.release();
            return false;
        }
        let next = deadline_next(cur, period, now);
        self.consumed.store(0, Ordering::Relaxed);
        self.throttled.store(false, Ordering::Release);
        self.deadline.store(next, Ordering::Release);
        self.lock.release();
        true
    }

    /// 热字快照（观测面）：`(consumed, deadline, throttled)`。
    /// 不取锁——Acquire deadline 先行、Relaxed consumed 后随，见新期
    /// deadline 必见清零后的账（翻期发布序）。
    #[inline]
    pub fn snapshot(&self) -> (u64, u64, bool) {
        let deadline = self.deadline.load(Ordering::Acquire);
        let consumed = self.consumed.load(Ordering::Relaxed);
        let throttled = self.throttled.load(Ordering::Acquire);
        (consumed, deadline, throttled)
    }

    /// 限流镜像单读（pick 扫描/lazy 执法热路径——零锁）。
    #[inline]
    pub fn throttled(&self) -> bool {
        self.throttled.load(Ordering::Acquire)
    }

    /// 当前期截止单读（醒源面——零锁）。
    #[inline]
    pub fn deadline(&self) -> u64 {
        self.deadline.load(Ordering::Acquire)
    }

    /// 测试专用：翻期并在**仍持锁**时回调 `f`（闭包内可起消费线程——
    /// 其必阻塞在票锁上，锁释放后才落账新期）。
    ///
    /// 生产 `period_check` 的清账/发布序与此逐位一致；本面只多一个
    /// 「发布后、放锁前」的观察窗，用来钉死旧竞态已闭合。
    #[cfg(test)]
    pub fn period_check_with_pause<F>(&self, period: u64, now: u64, f: F) -> bool
    where
        F: FnOnce(&Self),
    {
        if period == 0 {
            return false;
        }
        self.lock.acquire();
        let cur = self.deadline.load(Ordering::Relaxed);
        if now < cur {
            self.lock.release();
            return false;
        }
        let next = deadline_next(cur, period, now);
        self.consumed.store(0, Ordering::Relaxed);
        self.throttled.store(false, Ordering::Release);
        self.deadline.store(next, Ordering::Release);
        f(self);
        self.lock.release();
        true
    }
}

// ---------------------------------------------------------------------------
// 表驱动钉板（host 测——sched 侧同款判据此前 host 不可达）
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// 配置三态全表：越界 / 关态 / 武装 + 首期 deadline 饱和加（ktest
    /// BD0 判序的 host 钉板）。
    #[test]
    fn configure_three_states() {
        // 越界：恰上限即越界（8 槽表 0..7 在册）。
        assert_eq!(configure_slot(BAND_SLOTS as u8, 1000, 10_000, 100_000), None);
        assert_eq!(configure_slot(u8::MAX, 1, 1, 0), None);
        // 在册界内 + 均正 → 武装（首期 deadline = now + period）。
        assert_eq!(
            configure_slot(1, 1000, 10_000, 100_000),
            Some(ConfigOut::Armed { deadline: 110_000 })
        );
        // 槽 0（UNSPECIFIED 默认带）界内在册——值域上可配（v1.2 现役
        // 0x01–0x04，但槽形不拒 0——sched 侧同款界门纯值域判）。
        assert_eq!(
            configure_slot(0, 1, 1, 0),
            Some(ConfigOut::Armed { deadline: 1 })
        );
        // 槽 7（末槽）在册。
        assert_eq!(
            configure_slot(7, 5, 7, 10),
            Some(ConfigOut::Armed { deadline: 17 })
        );
        // 关态：quota=0 / period=0 / 均 0。
        assert_eq!(configure_slot(1, 0, 10_000, 100_000), Some(ConfigOut::Off));
        assert_eq!(configure_slot(1, 1000, 0, 100_000), Some(ConfigOut::Off));
        assert_eq!(configure_slot(1, 0, 0, 0), Some(ConfigOut::Off));
        // 首期 deadline 饱和加：now + period 溢出钳 u64::MAX。
        assert_eq!(
            configure_slot(1, 1, 10, u64::MAX),
            Some(ConfigOut::Armed { deadline: u64::MAX })
        );
        assert_eq!(
            configure_slot(1, 1, u64::MAX, 1),
            Some(ConfigOut::Armed { deadline: u64::MAX })
        );
    }

    /// 执法门（band_on 判据）：quota/period 均正才武装。
    #[test]
    fn armed_gate() {
        assert!(!armed(&BandBudget::OFF));
        assert!(!armed(&BandBudget { quota: 1, period: 0, ..BandBudget::OFF }));
        assert!(!armed(&BandBudget { quota: 0, period: 1, ..BandBudget::OFF }));
        assert!(armed(&BandBudget { quota: 1, period: 1, ..BandBudget::OFF }));
        // 槽形带账面字段（consumed/deadline/throttled）不参与执法门。
        assert!(armed(&BandBudget {
            quota: 1000,
            period: 10_000,
            consumed: 9999,
            deadline: 7,
            throttled: true,
        }));
    }

    /// admission 利用率换算（Q12）：quota/period 比值 + 未武装零头寸。
    #[test]
    fn band_util_q12_conversion() {
        assert_eq!(band_util_q12(&BandBudget::OFF), 0, "未武装不占头寸");
        assert_eq!(
            band_util_q12(&BandBudget { quota: 1, period: 0, ..BandBudget::OFF }),
            0,
            "period=0 关态不占头寸"
        );
        assert_eq!(
            band_util_q12(&BandBudget { quota: 0, period: 1, ..BandBudget::OFF }),
            0,
            "quota=0 关态不占头寸"
        );
        // 10% = 409（0.1 × 4096 = 409.6 → 向下取整 409）。
        assert_eq!(
            band_util_q12(&BandBudget { quota: 1_000, period: 10_000, ..BandBudget::OFF }),
            409,
            "10% 带 → 409/4096"
        );
        // 满载 = 4096（1.0）。
        assert_eq!(
            band_util_q12(&BandBudget { quota: 10_000, period: 10_000, ..BandBudget::OFF }),
            4096,
            "100% 带 → 4096/4096"
        );
        // >100%（超额带——admission 判面只会更紧）。
        assert!(
            band_util_q12(&BandBudget { quota: 20_000, period: 10_000, ..BandBudget::OFF })
                > 4096,
            "200% 带 → > 4096"
        );
    }

    /// 首越线单赢家律全表（ktest BD1/BD2 数值的纯面投影 + 边界）：
    /// prev < quota ≤ prev+cycles 恰一次 true。
    #[test]
    fn consume_single_winner() {
        let b = BandBudget { quota: 1000, period: 10_000, ..BandBudget::OFF };
        // 未越线：累计不足。
        assert_eq!(consumed_crossed(1, &b, 400, 0), Some(false));
        assert_eq!(consumed_crossed(1, &b, 500, 400), Some(false)); // 900/1000
        // 首越线：prev=900 + 200 ≥ 1000 且 prev < 1000 → true。
        assert_eq!(consumed_crossed(1, &b, 200, 900), Some(true));
        // 已在线上再记不重报（一次性信号）。
        assert_eq!(consumed_crossed(1, &b, 5, 1100), Some(false));
        assert_eq!(consumed_crossed(1, &b, 1, u64::MAX), Some(false));
        // 恰在线上（== quota）= 已越（≥ 含等）：prev=999 +1。
        assert_eq!(consumed_crossed(1, &b, 1, 999), Some(true));
        // prev 恰 quota（已在线）不报——严格 prev < quota。
        assert_eq!(consumed_crossed(1, &b, 1, 1000), Some(false));
        // 一步跨双倍线：prev=0 + 2000 → 首越（不因超卖重报）。
        assert_eq!(consumed_crossed(1, &b, 2000, 0), Some(true));
        // 零增量不越线（prev < quota 时 now==prev 仍 < quota；已在线不动）。
        assert_eq!(consumed_crossed(1, &b, 0, 500), Some(false));
        // 饱和加边界：prev=u64::MAX-5 + 10 → 钳 MAX（已在线，不报）。
        assert_eq!(consumed_crossed(1, &b, 10, u64::MAX - 5), Some(false));
        // quota=1 极小包络：prev=0 + 1 即首越。
        let tiny = BandBudget { quota: 1, period: 1, ..BandBudget::OFF };
        assert_eq!(consumed_crossed(1, &tiny, 1, 0), Some(true));
        assert_eq!(consumed_crossed(1, &tiny, 0, 0), Some(false));
        // 关态/越界 → None 不记账。
        assert_eq!(consumed_crossed(BAND_SLOTS as u8, &b, 1, 0), None);
        assert_eq!(consumed_crossed(1, &BandBudget::OFF, 999, 0), None);
        assert_eq!(consumed_crossed(u8::MAX, &BandBudget::OFF, 1, 0), None);
        // 严格性全域抽查：crossed(q,c,prev) == (prev < q ≤ prev+c)。
        for prev in [0u64, 1, 499, 500, 999, 1000, 1001, 1999, 2000] {
            for cycles in [0u64, 1, 500, 1000, 1001, 5000] {
                let want = prev < 1000 && prev.saturating_add(cycles) >= 1000;
                assert_eq!(
                    consumed_crossed(1, &b, cycles, prev),
                    Some(want),
                    "prev={prev} cycles={cycles}"
                );
            }
        }
    }

    /// 翻期一般边界：一步跨多期 / 恰到期 / 未到期 / 饱和钉 MAX。
    #[test]
    fn deadline_catchup() {
        assert_eq!(deadline_next(110_000, 10_000, 109_999), 110_000);
        assert_eq!(deadline_next(110_000, 10_000, 0), 110_000);
        assert_eq!(deadline_next(110_000, 10_000, 110_000), 120_000);
        assert_eq!(deadline_next(110_000, 10_000, 130_500), 140_000);
        assert_eq!(deadline_next(110_000, 10_000, 160_000), 170_000);
        assert_eq!(deadline_next(u64::MAX - 5, 10, u64::MAX - 1), u64::MAX);
        assert_eq!(deadline_next(u64::MAX, 10_000, u64::MAX), u64::MAX);
        assert_eq!(deadline_next(1000, 1, 1999), 2000);
    }

    #[test]
    fn deadline_catchup_matches_saturating_steps() {
        // 旧逐期算法仅作为有界对照；同时扫常规窗与无符号顶界，含零周期。
        for base in [0, u64::MAX - 32] {
            for cur in base..=base + 32 {
                for now in base..=base + 32 {
                    for period in 0..=16 {
                        let mut expected = cur;
                        while expected <= now {
                            let next = expected.saturating_add(period);
                            if next == expected {
                                break;
                            }
                            expected = next;
                        }
                        assert_eq!(
                            deadline_next(cur, period, now),
                            expected,
                            "cur={cur} period={period} now={now}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn deadline_catchup_keeps_phase_after_long_pause() {
        let cur = 123;
        let period = 500_000; // 62.5 MHz 时为 8 ms。
        let boundary = cur + 3_600_000 * period; // 八小时后恰为期界。
        assert_eq!(deadline_next(cur, period, boundary - 1), boundary);
        assert_eq!(deadline_next(cur, period, boundary), boundary + period);
        assert_eq!(deadline_next(cur, period, boundary + 1), boundary + period);
        // 进入求余分支，且按相位得出的下个截止已经超出 u64。
        assert_eq!(deadline_next(u64::MAX - 21, 8, u64::MAX - 2), u64::MAX);
    }

    /// 翻期资格门：now < cur 未到期 / now ≥ cur 到期 / 越界关态 None。
    #[test]
    fn period_due_gate() {
        let b = BandBudget { quota: 1000, period: 10_000, ..BandBudget::OFF };
        assert_eq!(period_due(1, &b, 110_000, 109_999), Some(false));
        assert_eq!(period_due(1, &b, 110_000, 110_000), Some(true)); // ≥ 含等
        assert_eq!(period_due(1, &b, 110_000, u64::MAX), Some(true));
        assert_eq!(period_due(1, &b, 0, 0), Some(true));
        assert_eq!(period_due(BAND_SLOTS as u8, &b, 0, u64::MAX), None);
        assert_eq!(period_due(1, &BandBudget::OFF, 0, u64::MAX), None);
    }

    /// 带成员豁免判：intent 匹配 + fair 任务；deadline/异带全拒。
    #[test]
    fn membership_exempt() {
        const PRIO_FAIR: i32 = 0;
        const PRIO_DEADLINE_TASK: i32 = PRIO_DEADLINE;
        const PRIO_RT_ABOVE: i32 = PRIO_DEADLINE + 1;
        // 同带 fair：受理。
        assert!(band_member(0x02, PRIO_FAIR, 0x02));
        assert!(band_member(0x04, 500, 0x04)); // 带内高序 fair（< 1000）
        assert!(band_member(0x02, PRIO_DEADLINE - 1, 0x02)); // 恰界下 fair
        // deadline 任务豁免（≥ PRIO_DEADLINE）。
        assert!(!band_member(0x02, PRIO_DEADLINE_TASK, 0x02));
        assert!(!band_member(0x02, PRIO_RT_ABOVE, 0x02));
        // 异带全拒（intent 即带键）。
        assert!(!band_member(0x01, PRIO_FAIR, 0x02));
        assert!(!band_member(0x00, PRIO_FAIR, 0x02));
        // 意图编码域（#58 冻结六档 0x00–0x05）内全档抽查：异带拒。
        for i in [0u8, 1, 2, 3, 4, 5] {
            assert!(band_member(i, PRIO_FAIR, i), "同带 fair 须受理 i={i}");
            assert!(!band_member(i, PRIO_FAIR, (i + 1) % 6), "异带拒 i={i}");
            assert!(!band_member(i, PRIO_DEADLINE, i), "deadline 豁免 i={i}");
        }
    }

    /// Wave 2AS：BandAccount 顺序语义（配账/越线/翻期清零）钉板。
    #[test]
    fn band_account_sequential_semantics() {
        let acc = BandAccount::new();
        acc.configure(100);
        assert_eq!(acc.deadline(), 100, "首期 deadline = now + period");
        assert!(!acc.consume(1000, 400), "未越线");
        assert_eq!(acc.snapshot().0, 400, "记账 400");
        assert!(!acc.throttled(), "未越线不限流");
        assert!(acc.consume(1000, 600), "首越线（400 + 600 ≥ 1000）");
        assert_eq!(acc.snapshot().0, 1000, "记账至 1000");
        assert!(acc.throttled(), "首越线置限流");
        assert!(acc.period_check(100, 200), "到期翻期");
        let (consumed, deadline, throttled) = acc.snapshot();
        assert_eq!(consumed, 0, "翻期清账");
        assert_eq!(deadline, 300, "下期 deadline = 200 + 100");
        assert!(!throttled, "翻期解限");
    }

    /// Wave 2AS 竞态钉板：翻期持锁窗内起的消费线程必阻塞在票锁上，
    /// 锁释放后落账**新期**——不被清零吞掉（旧「CAS 后清账」形态会丢）。
    #[test]
    fn band_account_concurrent_consume_during_flip_not_lost() {
        let acc = std::sync::Arc::new(BandAccount::new());
        acc.configure(100);
        let acc_for_thread = acc.clone();
        let mut handle: Option<std::thread::JoinHandle<bool>> = None;
        let flipped = acc.period_check_with_pause(100, 200, |_| {
            handle = Some(std::thread::spawn(move || {
                acc_for_thread.consume(1000, 100)
            }));
        });
        assert!(flipped, "翻期须成功");
        let handle = handle.expect("消费线程须已在持锁窗内起出");
        let crossed = handle.join().expect("消费线程须完成");
        assert!(!crossed, "100 < 1000 未越线");
        let (consumed, deadline, throttled) = acc.snapshot();
        assert_eq!(consumed, 100, "翻期窗内的消费不得被清零吞掉");
        assert_eq!(deadline, 300, "新期 deadline = 200 + 100");
        assert!(!throttled, "新期未越线不限流");
    }

    // ---- consume_in_period（2026-12-10：期界判断与记账同一次临界区）----

    /// 旧式三步形的逐字转写（「旧式真码」，只住 host 测试）：2026-12-10 之前
    /// `sched/src/class.rs::FairBand::consume` 的锁外两步——`band::state()`
    /// 读快照（即 `snapshot()`）→ CBS 期内律剪辑——加 `band::consume()` 的
    /// 锁内记账。`between` 是注入点：对核翻期落在②剪辑与③记账之间。
    fn legacy_two_step<F>(
        acc: &BandAccount,
        quota: u64,
        period: u64,
        delta: u64,
        now: u64,
        between: F,
    ) -> bool
    where
        F: FnOnce(&BandAccount),
    {
        let credited = match acc.snapshot() {
            (_, deadline, _) if period > 0 => {
                let in_period = now.saturating_sub(deadline.saturating_sub(period));
                delta.min(in_period)
            }
            _ => delta,
        };
        between(acc);
        acc.consume(quota, credited)
    }

    /// 真码复现转确定性单测（2026-12-09 提案的原数值）：后台带缺省
    /// 40 ms / 250 ms；CPU A 的带任务在旧期里跑了 60 ms 没记账，此刻离期界
    /// 1 ms。对核翻期落在旧式的②（剪辑）与③（记账）之间——旧式把该记给
    /// 旧期的 60 ms 落进新期账、新期一开就误限流；新式在同一交错下新期账
    /// 只含新期周期。对照（记账先于翻期）两式结局相同。
    #[test]
    fn flip_between_clip_and_account_legacy_form_throttles_the_new_period() {
        const QUOTA: u64 = 40_000_000;
        const PERIOD: u64 = 250_000_000;
        const DEADLINE: u64 = 1_250_000_000; // 旧期界；旧期起点 1_000_000_000
        const NOW: u64 = DEADLINE - 1_000_000;
        const DELTA: u64 = 60_000_000; // 应整段记给旧期 [1_000_000_000, 1_250_000_000)

        // 旧式：① 旧期快照 → ② 剪辑 →（对核翻期）→ ③ 落账。
        let legacy = BandAccount::new();
        legacy.configure(DEADLINE);
        assert_eq!(legacy.snapshot(), (0, DEADLINE, false), "① 旧期快照");
        let flipped = std::cell::Cell::new(false);
        let crossed = legacy_two_step(&legacy, QUOTA, PERIOD, DELTA, NOW, |acc| {
            flipped.set(acc.period_check(PERIOD, DEADLINE));
        });
        assert!(flipped.get(), "对核翻期须成功");
        assert!(crossed, "旧式：翻期之后落账，返首越线 = true（新期一开就误限流）");
        assert_eq!(
            legacy.snapshot(),
            (DELTA, DEADLINE + PERIOD, true),
            "③ 旧式：旧期的 60 ms 落进新期账"
        );

        // 新式：同一交错——翻期先于取锁，剪辑在锁内按新期界重算。
        let new = BandAccount::new();
        new.configure(DEADLINE);
        assert!(new.period_check(PERIOD, DEADLINE), "对核翻期");
        assert!(!new.consume_in_period(QUOTA, PERIOD, DELTA, NOW), "新式：now 在新期起点之前 → 记 0，不越线");
        assert_eq!(new.snapshot(), (0, DEADLINE + PERIOD, false), "新式：新期账只含新期周期");
        assert_ne!(legacy.snapshot(), new.snapshot(), "同一交错下两式分叉：旧式新期账 60 ms 且误限流，新式 0 且不限流");

        // 对照（记账先于翻期）：两式同数——旧期首越线，翻期清账解限。
        let legacy = BandAccount::new();
        legacy.configure(DEADLINE);
        assert!(legacy_two_step(&legacy, QUOTA, PERIOD, DELTA, NOW, |_| {}), "旧式：旧期首越线");
        assert_eq!(legacy.snapshot(), (DELTA, DEADLINE, true));
        assert!(legacy.period_check(PERIOD, DEADLINE));
        assert_eq!(legacy.snapshot(), (0, DEADLINE + PERIOD, false), "对照：新期干净");
        let new = BandAccount::new();
        new.configure(DEADLINE);
        assert!(new.consume_in_period(QUOTA, PERIOD, DELTA, NOW), "新式：旧期首越线（与旧式同数）");
        assert_eq!(new.snapshot(), (DELTA, DEADLINE, true));
        assert!(new.period_check(PERIOD, DEADLINE));
        assert_eq!(new.snapshot(), (0, DEADLINE + PERIOD, false));
    }

    /// delta 跨期界（窗口尾在新期里 30 ms）：同一交错（旧式剪辑在对核翻期
    /// 之前）下，旧式把整段 60 ms 记给新期——配额 40 ms 的带误越线；新式只
    /// 把落在新期里的 30 ms 记给新期。账未翻时两式同数（整段记这一期）。
    #[test]
    fn straddling_delta_credits_only_the_new_period_under_the_same_interleaving() {
        const QUOTA: u64 = 40_000_000;
        const PERIOD: u64 = 250_000_000;
        const DEADLINE: u64 = 1_250_000_000;
        const NOW: u64 = DEADLINE + 30_000_000; // 窗口 [DEADLINE − 30 ms, DEADLINE + 30 ms)
        const DELTA: u64 = 60_000_000;
        const IN_NEW: u64 = 30_000_000;

        // 账未翻（过期 30 ms 没人翻）：两式同数——整段记给这一期。
        let legacy = BandAccount::new();
        legacy.configure(DEADLINE);
        assert!(legacy_two_step(&legacy, QUOTA, PERIOD, DELTA, NOW, |_| {}));
        let new = BandAccount::new();
        new.configure(DEADLINE);
        assert!(new.consume_in_period(QUOTA, PERIOD, DELTA, NOW));
        assert_eq!(new.snapshot(), legacy.snapshot());
        assert_eq!(new.snapshot(), (DELTA, DEADLINE, true), "账未翻：整段记这一期");

        // 对核翻期插在旧式的②与③之间。
        let legacy = BandAccount::new();
        legacy.configure(DEADLINE);
        assert!(legacy_two_step(&legacy, QUOTA, PERIOD, DELTA, NOW, |acc| {
            assert!(acc.period_check(PERIOD, DEADLINE));
        }));
        assert_eq!(legacy.snapshot(), (DELTA, DEADLINE + PERIOD, true), "旧式：整段 60 ms 记给新期，误越线");
        let new = BandAccount::new();
        new.configure(DEADLINE);
        assert!(new.period_check(PERIOD, DEADLINE));
        assert!(!new.consume_in_period(QUOTA, PERIOD, DELTA, NOW), "新式：新期只记 30 ms，不越线");
        assert_eq!(new.snapshot(), (IN_NEW, DEADLINE + PERIOD, false), "新式：新期账只含新期周期");
    }

    fn xorshift(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        *state = x;
        x
    }

    /// 预算守恒与限流阈值逐位不变：对核翻期不落在剪辑与记账之间时（单线
    /// 脚本——翻期只在两步之间），新式每一步的返回值与热字快照同旧式全等。
    /// 独立账本对拍：本期账 == Σ期内律记入量；首越线恰在累计跨过 quota 的
    /// 那一步报一次，限流镜像随之。
    #[test]
    fn consume_in_period_matches_the_legacy_form_bit_for_bit() {
        const Q: u64 = 40_000_000;
        const P: u64 = 250_000_000;
        let mut rng = 0x0123_4567_89AB_CDEFu64;
        let (mut consume_steps, mut flip_steps, mut overdue_unflipped) = (0u32, 0u32, 0u32);
        for case in 0..64u32 {
            let (legacy, new) = (BandAccount::new(), BandAccount::new());
            let deadline0 = 1_250_000_000 + xorshift(&mut rng) % P;
            legacy.configure(deadline0);
            new.configure(deadline0);
            let mut now = deadline0 / 2; // 首期中段起走
            // 独立账本：本期已记（只在翻期时归零）。
            let (mut ledger, mut ledger_crossed) = (0u64, false);
            for step in 0..200u32 {
                // 时间只向前走：每拍 + [0, P/4)。
                now += xorshift(&mut rng) % (P / 4);
                let at = format!("case {case} step {step} now {now}");
                // 对核翻期（到期才成）：只在两步之间。
                if xorshift(&mut rng) % 4 == 0 {
                    let a = legacy.period_check(P, now);
                    assert_eq!(a, new.period_check(P, now), "翻期返回值 {at}");
                    if a {
                        (ledger, ledger_crossed) = (0, false);
                        flip_steps += 1;
                    }
                    assert_eq!(legacy.snapshot(), new.snapshot(), "翻期后快照 {at}");
                }
                let delta = xorshift(&mut rng) % (P / 2);
                overdue_unflipped += u32::from(now >= new.snapshot().1);
                let a = legacy_two_step(&legacy, Q, P, delta, now, |_| {});
                let b = new.consume_in_period(Q, P, delta, now);
                assert_eq!(a, b, "返回值 {at}");
                assert_eq!(legacy.snapshot(), new.snapshot(), "快照 {at}");
                // 账本：期内律记入量（窗口端点 = delta 端点）。
                let (consumed, deadline, throttled) = new.snapshot();
                let credited = delta.min(now.saturating_sub(deadline.saturating_sub(P)));
                assert_eq!(consumed, ledger.saturating_add(credited), "本期账 == Σ记入量 {at}");
                let expect_crossed = ledger < Q && ledger.saturating_add(credited) >= Q;
                assert_eq!(b, expect_crossed && !ledger_crossed, "首越线恰一次 {at}");
                ledger = ledger.saturating_add(credited);
                ledger_crossed |= expect_crossed;
                assert_eq!(throttled, ledger_crossed, "限流镜像 {at}");
                consume_steps += 1;
            }
        }
        // 脚本自检：三种交错都真走到过。
        assert_eq!(consume_steps, 64 * 200);
        assert!(flip_steps > 100, "翻期 {flip_steps} 次");
        assert!(overdue_unflipped > 100, "过期未翻时记账 {overdue_unflipped} 次");
    }

    /// 真并发：对核翻期持锁窗内起的记账线程阻塞在票锁上，取锁后按**新期界**
    /// 剪辑——它的 `now` 是翻期之前读的（离旧期界 1 ms），旧期那一段不落
    /// 新期账。
    #[test]
    fn consume_in_period_waiting_behind_a_flip_accounts_the_new_period() {
        const QUOTA: u64 = 40_000_000;
        const PERIOD: u64 = 250_000_000;
        const DEADLINE: u64 = 1_250_000_000;
        const NOW: u64 = DEADLINE - 1_000_000;
        const DELTA: u64 = 60_000_000;
        let acc = std::sync::Arc::new(BandAccount::new());
        acc.configure(DEADLINE);
        let acc_for_thread = acc.clone();
        let mut handle: Option<std::thread::JoinHandle<bool>> = None;
        let flipped = acc.period_check_with_pause(PERIOD, DEADLINE, |_| {
            handle = Some(std::thread::spawn(move || {
                acc_for_thread.consume_in_period(QUOTA, PERIOD, DELTA, NOW)
            }));
        });
        assert!(flipped, "翻期须成功");
        let crossed = handle.expect("记账线程须已在持锁窗内起出").join().expect("记账线程须完成");
        assert!(!crossed, "新期账只含新期周期：now 在新期起点之前 → 记 0，不越线");
        assert_eq!(acc.snapshot(), (0, DEADLINE + PERIOD, false), "新期干净");
    }

    /// 记账线程跑 `step`、停在票锁上之后，本线程在锁内手走一遍翻期临界区
    /// （= `period_check` 的锁内三步：清账 → 解限 → 发布新期界 `new_deadline`）
    /// 再放锁。票锁发号器 `next` 走一格 = 记账线程已取票、停在锁上——停锁点
    /// 不靠线程调度。返回（`step` 返回值，终态快照）。
    fn parked_behind_a_manual_flip<F>(
        old_deadline: u64,
        new_deadline: u64,
        step: F,
    ) -> (bool, (u64, u64, bool))
    where
        F: FnOnce(&BandAccount) -> bool + Send + 'static,
    {
        let acc = std::sync::Arc::new(BandAccount::new());
        acc.configure(old_deadline);
        acc.lock.acquire();
        let next0 = acc.lock.next.load(Ordering::Relaxed);
        let acc_for_thread = acc.clone();
        let handle = std::thread::spawn(move || step(&acc_for_thread));
        while acc.lock.next.load(Ordering::Relaxed) == next0 {
            std::hint::spin_loop();
        }
        acc.consumed.store(0, Ordering::Relaxed);
        acc.throttled.store(false, Ordering::Release);
        acc.deadline.store(new_deadline, Ordering::Release);
        acc.lock.release();
        let crossed = handle.join().expect("记账线程须完成");
        (crossed, acc.snapshot())
    }

    /// 机械钉板（确定性，真线程真锁）：记账线程停在票锁上时对核翻期。
    ///
    /// - **旧式真流程**（① 快照 → ② 剪辑 → ③ 锁内记账）停在③的锁上：①②
    ///   读的是旧期界，放锁后旧期的 60 ms 落进刚清零的新期账、误越线——
    ///   旧式红。
    /// - **新式**停在同一把锁上：期界在**取票之后**才读，读到的是新期界
    ///   → 旧期那一段不记——新式绿。「锁外先读期界再取锁」的实现在停锁前
    ///   读到旧期界，放锁后同样记 60 ms 并误越线，被本钉板杀掉。
    #[test]
    fn boundary_is_read_under_the_ticket_not_before_it() {
        const QUOTA: u64 = 40_000_000;
        const PERIOD: u64 = 250_000_000;
        const DEADLINE: u64 = 1_250_000_000;
        const NOW: u64 = DEADLINE - 1_000_000;
        const DELTA: u64 = 60_000_000;

        let (crossed, snap) =
            parked_behind_a_manual_flip(DEADLINE, DEADLINE + PERIOD, |acc| {
                legacy_two_step(acc, QUOTA, PERIOD, DELTA, NOW, |_| {})
            });
        assert!(crossed, "旧式：旧期的 60 ms 落进新期账 → 首越线 = true（误限流）");
        assert_eq!(snap, (DELTA, DEADLINE + PERIOD, true), "旧式：新期账里有旧期周期");

        let (crossed, snap) =
            parked_behind_a_manual_flip(DEADLINE, DEADLINE + PERIOD, |acc| {
                acc.consume_in_period(QUOTA, PERIOD, DELTA, NOW)
            });
        assert!(!crossed, "新式：期界在取票之后读 → now 在新期起点之前，记 0，不越线");
        assert_eq!(snap, (0, DEADLINE + PERIOD, false), "新式：新期账只含新期周期");
    }

    /// 期内律剪辑表：期内深处的整段 / now 在本期起点之前记 0 / 只记落进本期的
    /// 一段 / 过期未翻整段记这一期 / period=0 不剪辑 / quota=0 关态不记账 /
    /// 起点饱和。
    #[test]
    fn consume_in_period_clip_table() {
        const Q: u64 = 1_000;
        const P: u64 = 10_000;
        let acc = BandAccount::new();
        // deadline = 20_000，本期起点 10_000。
        acc.configure(20_000);
        // 关态：quota=0 不记账。
        assert!(!acc.consume_in_period(0, P, 500, 15_000));
        assert_eq!(acc.snapshot().0, 0, "关态不记账");
        // 期内深处的整段。
        assert!(!acc.consume_in_period(Q, P, 500, 18_000));
        assert_eq!(acc.snapshot().0, 500, "期内整段记");
        // now 在本期起点之前 → 记 0。
        assert!(!acc.consume_in_period(Q, P, 300, 9_000));
        assert_eq!(acc.snapshot().0, 500, "now 在本期起点之前：记 0");
        // 窗口跨进本期：now = 起点 + 200，delta 300 → 只记 200。
        assert!(!acc.consume_in_period(Q, P, 300, 10_200));
        assert_eq!(acc.snapshot().0, 700, "只记落进本期的一段");
        // 过期未翻：now = 界 + 3_000 → 整段记这一期。
        assert!(!acc.consume_in_period(Q, P, 200, 23_000));
        assert_eq!(acc.snapshot().0, 900, "过期未翻：整段记这一期");
        // 首越线（与 consume 同一阈值：prev < quota ≤ prev + 记入量）。
        assert!(acc.consume_in_period(Q, P, 200, 19_000));
        assert_eq!(acc.snapshot(), (1_100, 20_000, true));
        // 已在线上再记不重报。
        assert!(!acc.consume_in_period(Q, P, 50, 19_000));
        // period=0：不剪辑，整段记本期。
        let bare = BandAccount::new();
        bare.configure(0);
        assert!(!bare.consume_in_period(Q, 0, 400, 0));
        assert_eq!(bare.snapshot().0, 400);
        assert!(bare.consume_in_period(Q, 0, 600, 0));
        assert_eq!(bare.snapshot(), (1_000, 0, true));
        // 起点饱和：deadline < period → 起点 0；now=100、delta 300 → 记 100。
        let sat = BandAccount::new();
        sat.configure(5_000);
        assert!(!sat.consume_in_period(Q, P, 300, 100));
        assert_eq!(sat.snapshot().0, 100, "起点饱和到 0");
    }
}
