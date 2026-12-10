//! berry-wakeflood —— 唤醒风暴熔断核（am 总体设计契约二.2 首刀：
//! `.agents/plans/am/design.md`「唤醒即解冻与风暴熔断——若某异常
//! 客户端每分钟触发被动解冻超 12 次（Wake-Flood），`appd` 自动切入
//! 节流退避并记入 power-thermal 异常耗电台账」）。本 crate 钉**判定
//! 面**：每客户端定容零分配计数 + 熔断/释放两态机；
//! 计时器驱动、退避投递与台账登记归 appd 服务刀。
//!
//! 语义律：
//! - 纳秒入口用精确窗口 `(now - 60s, now]` 判定：只需保留最近第 13 次
//!   唤醒及其后的时间戳，跨分钟也在窗口内第 13 次触发。两桶加权值
//!   仅保留为兼容遥测估算，不参与判定。
//! - 旧分钟粒度入口 `on_tick(minute)` 按整分钟不重叠落桶。调用方应固定
//!   选用一种时间推进接口，不混用两种时基。
//! - 纳秒入口冷却期满且精确窗口恢复健康才释放；旧分钟接口保留按分钟
//!   到期释放、超阈再熔断的行为。
//! - 阈值 [`THRESHOLD_PER_MIN`] = 12 与冷却窗 [`COOLDOWN_MIN`] = 5
//!   是本刀钉值（表文只钉 12 次/分钟；冷却窗是工程默认，注记归
//!   appd 配置刀）。

#![cfg_attr(not(test), no_std)]

/// 每分钟被动解冻计数阈（契约钉值：超 12 次/分钟 = Wake-Flood）。
pub const THRESHOLD_PER_MIN: u32 = 12;
/// 熔断冷却窗（分钟）——工程默认（表未钉；真值归 appd 配置刀）。
pub const COOLDOWN_MIN: u64 = 5;
/// 滑动窗口长度（纳秒，60 秒）。
pub const WINDOW_NS: u64 = 60_000_000_000;
/// 熔断冷却窗（纳秒，等于 `COOLDOWN_MIN * WINDOW_NS`）。
pub const COOLDOWN_NS: u64 = COOLDOWN_MIN * WINDOW_NS;

const RECENT_CAP: usize = THRESHOLD_PER_MIN as usize + 1;

/// 每客户端熔断器（定容，零分配）。
#[derive(Debug, Clone, Copy)]
pub struct FloodBreaker {
    minute: u64,
    cur: u32,
    prev: u32,
    elapsed_ns: u64,
    tripped: bool,
    trip_minute: u64,
    trip_ns: u64,
    recent: [u64; RECENT_CAP],
    next: usize,
    recent_full: bool,
}

impl Default for FloodBreaker {
    fn default() -> Self {
        Self::new()
    }
}

impl FloodBreaker {
    pub const fn new() -> Self {
        Self {
            minute: 0,
            cur: 0,
            prev: 0,
            elapsed_ns: 0,
            tripped: false,
            trip_minute: 0,
            trip_ns: 0,
            recent: [0; RECENT_CAP],
            next: 0,
            recent_full: false,
        }
    }

    /// 分钟级时间推进（向后兼容接口：当前分钟号单调增；跳 1 分钟 `prev = cur`，
    /// 跳 ≥2 分钟 `prev = 0`；无亚分钟时钟，按整分钟不重叠落桶）。
    pub fn on_tick(&mut self, minute: u64) {
        if minute <= self.minute {
            return;
        }
        let delta = minute - self.minute;
        self.prev = if delta == 1 { self.cur } else { 0 };
        self.cur = 0;
        self.minute = minute;
        self.elapsed_ns = WINDOW_NS;
        self.next = 0;
        self.recent_full = false;
        // 释放纯时间驱动（冷却期满即释）——释放后速率仍异常由 on_wake
        // 的立即再熔断环守（时钟是释放唯一驱动，唤醒计数不驱动释放）。
        if self.tripped && minute >= self.trip_minute.saturating_add(COOLDOWN_MIN) {
            self.tripped = false;
        }
    }

    /// 纳秒级时间推进（单调守卫，回拨忽略）。冷却期满且窗口健康才释放。
    pub fn on_tick_ns(&mut self, now_ns: u64) {
        let minute = now_ns / WINDOW_NS;
        let elapsed = now_ns % WINDOW_NS;
        if minute < self.minute || (minute == self.minute && elapsed < self.elapsed_ns) {
            return;
        }
        if minute > self.minute {
            let delta = minute - self.minute;
            self.prev = if delta == 1 { self.cur } else { 0 };
            self.cur = 0;
            self.minute = minute;
        }
        self.elapsed_ns = elapsed;
        if self.tripped
            && now_ns.saturating_sub(self.trip_ns) >= COOLDOWN_NS
            && !self.over_limit(now_ns)
        {
            self.tripped = false;
        }
    }

    fn over_limit(&self, now_ns: u64) -> bool {
        // 填满后 next 始终指向最近第 13 次唤醒；等于 60 秒则已出窗。
        self.recent_full && now_ns.saturating_sub(self.recent[self.next]) < WINDOW_NS
    }

    /// 以当前时钟位置记一次被动解冻；熔断态下仍记录。
    pub fn on_wake(&mut self) {
        self.cur = self.cur.saturating_add(1);
        // WINDOW_NS 是分钟推进接口的哨兵；纳秒偏移永远严格小于 WINDOW_NS。
        let minute_only = self.elapsed_ns == WINDOW_NS;
        let now_ns = self
            .minute
            .saturating_mul(WINDOW_NS)
            .saturating_add(if minute_only { 0 } else { self.elapsed_ns });
        let over_limit = if minute_only {
            self.cur > THRESHOLD_PER_MIN
        } else {
            self.recent[self.next] = now_ns;
            self.next = (self.next + 1) % RECENT_CAP;
            self.recent_full |= self.next == 0;
            self.over_limit(now_ns)
        };
        if !self.tripped && over_limit {
            self.tripped = true;
            self.trip_minute = self.minute;
            self.trip_ns = now_ns;
        }
    }

    /// 推进纳秒时钟并记一次解冻；回拨时按最后已知时刻计入，不丢事件。
    pub fn on_wake_at(&mut self, now_ns: u64) {
        self.on_tick_ns(now_ns);
        self.on_wake();
    }

    /// 兼容遥测：两桶加权估算，不用于纳秒入口的熔断与释放判定。
    pub fn effective_count(&self) -> u32 {
        let rem = WINDOW_NS.saturating_sub(self.elapsed_ns);
        let prev_weighted = ((self.prev as u128) * (rem as u128) / (WINDOW_NS as u128)) as u32;
        self.cur.saturating_add(prev_weighted)
    }

    /// 在指定纳秒时刻 `now_ns` 的只读滑动窗口估算（不修改内部状态）。
    pub fn effective_count_at(&self, now_ns: u64) -> u32 {
        let minute = now_ns / WINDOW_NS;
        let elapsed = now_ns % WINDOW_NS;
        if minute < self.minute {
            return self.effective_count();
        }
        if minute == self.minute {
            let eff_elapsed = self.elapsed_ns.max(elapsed);
            let rem = WINDOW_NS.saturating_sub(eff_elapsed);
            let prev_weighted = ((self.prev as u128) * (rem as u128) / (WINDOW_NS as u128)) as u32;
            self.cur.saturating_add(prev_weighted)
        } else if minute.checked_sub(self.minute) == Some(1) {
            let rem = WINDOW_NS.saturating_sub(elapsed);
            ((self.cur as u128) * (rem as u128) / (WINDOW_NS as u128)) as u32
        } else {
            0
        }
    }

    /// 当前分钟桶计数。
    pub fn count(&self) -> u32 {
        self.cur
    }

    /// 上一分钟桶计数。
    pub fn prev_count(&self) -> u32 {
        self.prev
    }

    /// 是否处于熔断退避（节流投递面）。
    pub fn should_throttle(&self) -> bool {
        self.tripped
    }

    /// 熔断发生分钟（未熔断 None——台账面对账用）。
    pub fn trip_minute(&self) -> Option<u64> {
        if self.tripped {
            Some(self.trip_minute)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn healthy_under_threshold() {
        let mut b = FloodBreaker::new();
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake();
        }
        assert!(!b.should_throttle());
        assert_eq!(b.trip_minute(), None);
    }

    #[test]
    fn trips_over_threshold_same_minute() {
        let mut b = FloodBreaker::new();
        for _ in 0..(THRESHOLD_PER_MIN + 1) {
            b.on_wake();
        }
        assert!(b.should_throttle());
        assert_eq!(b.trip_minute(), Some(0));
        assert_eq!(b.count(), THRESHOLD_PER_MIN + 1);
    }

    #[test]
    fn minute_rollover_resets_count() {
        let mut b = FloodBreaker::new();
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake();
        }
        b.on_tick(1); // 换分钟：计数归零
        assert_eq!(b.count(), 0);
        assert!(!b.should_throttle());
        b.on_wake();
        assert!(!b.should_throttle());
    }

    #[test]
    fn cross_minute_no_accumulation() {
        // 「每分钟超 12」按单分钟桶——两分钟各 12 次不熔断。
        let mut b = FloodBreaker::new();
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake();
        }
        b.on_tick(1);
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake();
        }
        assert!(!b.should_throttle());
    }

    #[test]
    fn cooldown_release_and_retrip() {
        let mut b = FloodBreaker::new();
        for _ in 0..(THRESHOLD_PER_MIN + 3) {
            b.on_wake();
        }
        assert!(b.should_throttle());
        // 冷却未满：仍熔断（tick 不释放）。
        b.on_tick(COOLDOWN_MIN - 1);
        assert!(b.should_throttle());
        // 冷却期满 → 释放（时间驱动；换桶后 cur=0）。
        b.on_tick(COOLDOWN_MIN);
        assert!(!b.should_throttle());
        // 释放后速率仍异常 → 立即再熔断（抖动环防护）。
        for _ in 0..(THRESHOLD_PER_MIN + 1) {
            b.on_wake();
        }
        assert!(b.should_throttle());
        assert_eq!(b.trip_minute(), Some(COOLDOWN_MIN));
    }

    #[test]
    fn stuck_minute_no_release_while_flood_continues() {
        // 冷却期满但同分钟内又洪水：on_tick 释放判据在换桶时 cur 已
        // 清零——释放后 on_wake 立即再熔断（同一分钟第 13 次唤醒即跳）。
        let mut b = FloodBreaker::new();
        for _ in 0..(THRESHOLD_PER_MIN + 1) {
            b.on_wake();
        }
        b.on_tick(COOLDOWN_MIN); // 释放
        for _ in 0..(THRESHOLD_PER_MIN + 1) {
            b.on_wake();
        }
        assert!(b.should_throttle());
    }

    #[test]
    fn tick_monotonic_guard() {
        let mut b = FloodBreaker::new();
        b.on_wake();
        b.on_tick(5);
        b.on_tick(3); // 回拨忽略
        assert_eq!(b.count(), 0);
        assert_eq!(b.minute, 5);
    }

    #[test]
    fn sliding_window_blocks_boundary_double_burst() {
        let mut b = FloodBreaker::new();
        let sec = 1_000_000_000u64;
        // 攻击者在 t=59s 打满 12 次唤醒（恰在阈内）。
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(59 * sec);
        }
        assert!(!b.should_throttle(), "t=59s 恰 12 次尚在健康阈内");
        assert_eq!(b.count(), 12);
        assert_eq!(b.effective_count(), 12);

        // 仅隔 2 秒（t=61s，跨越整分钟边界）：若只看当前桶，攻击者可再打 12 次（2s 共 24 次）。
        // 两桶估算仍只计入 11 次旧唤醒；精确判定不受估算截尾影响。
        let mut tripped_at = None;
        for i in 1..=THRESHOLD_PER_MIN {
            b.on_wake_at(61 * sec);
            if b.should_throttle() && tripped_at.is_none() {
                tripped_at = Some(i);
            }
        }
        assert!(b.should_throttle(), "跨分钟边界双脉冲必须立即熔断");
        assert_eq!(tripped_at, Some(1), "窗口内第 13 次唤醒必须触发熔断");
        assert_eq!(b.prev_count(), 12);
        assert_eq!(b.trip_minute(), Some(1));
    }

    #[test]
    fn sliding_window_allows_spaced_bursts_and_decays() {
        let mut b = FloodBreaker::new();
        let sec = 1_000_000_000u64;
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(59 * sec);
        }
        assert!(!b.should_throttle());
        // 只读投影：t=90s（elapsed=30s）权重 1/2 → prev 贡献 6；t=120s（跨 2 桶）→ 0。
        assert_eq!(b.effective_count_at(90 * sec), 6);
        assert_eq!(b.effective_count_at(120 * sec), 0);

        // 真实等待 60 秒至 t=119s（elapsed=59s，rem=1s，prev_weighted=12*1/60=0）：再打 12 次合法。
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(119 * sec);
        }
        assert!(!b.should_throttle());
        assert_eq!(b.effective_count(), 12);

        // 跨越 ≥2 分钟直接清空 prev，新窗可正常打 12 次。
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(300 * sec);
        }
        assert!(!b.should_throttle());
        assert_eq!(b.prev_count(), 0);
    }

    #[test]
    fn sliding_window_cooldown_and_monotonic_ns() {
        let mut b = FloodBreaker::new();
        let sec = 1_000_000_000u64;
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(59 * sec);
        }
        // t=61s 的第 1 次唤醒触发熔断；冷却截止 t=361s。
        b.on_wake_at(61 * sec);
        assert!(b.should_throttle());
        // 时钟回拨忽略。
        b.on_tick_ns(10 * sec);
        assert!(b.should_throttle());
        assert_eq!(b.minute, 1);
        // 冷却未满（t=360s，仅过 299s）→ 仍熔断。
        b.on_tick_ns(360 * sec);
        assert!(b.should_throttle());
        // 冷却满（t=361s，满 300s = COOLDOWN_NS）→ 释放。
        b.on_tick_ns(361 * sec);
        assert!(!b.should_throttle());
    }

    #[test]
    fn exact_window_rejects_recent_burst_but_not_expired_events() {
        let mut exact = FloodBreaker::new();
        let mut expired = FloodBreaker::new();
        for _ in 0..THRESHOLD_PER_MIN {
            exact.on_wake_at(WINDOW_NS - 1);
            expired.on_wake_at(0);
        }
        let now = 2 * WINDOW_NS - 2;
        exact.on_wake_at(now);
        assert_eq!(exact.effective_count(), 1); // 两桶估算几乎完全漏记旧突发。
        assert!(exact.should_throttle());
        for _ in 0..THRESHOLD_PER_MIN {
            expired.on_wake_at(WINDOW_NS); // 恰好 60 秒，旧事件全数过期。
        }
        assert_eq!(expired.effective_count(), 2 * THRESHOLD_PER_MIN);
        assert!(!expired.should_throttle());
    }

    #[test]
    fn cooldown_stays_tripped_until_thirteenth_latest_wake_expires() {
        let mut b = FloodBreaker::new();
        for _ in 0..RECENT_CAP {
            b.on_wake_at(0);
        }
        // 冷却期内继续来流量；写过一整圈并多写一次以验证覆盖次序。
        let burst = COOLDOWN_NS - 2;
        for _ in 0..RECENT_CAP {
            b.on_wake_at(burst);
        }
        b.on_wake_at(burst + 1);
        b.on_tick_ns(COOLDOWN_NS);
        assert!(b.should_throttle());
        assert_eq!(b.trip_minute(), Some(0));
        b.on_tick_ns(burst + WINDOW_NS - 1);
        assert!(b.should_throttle());
        b.on_tick_ns(burst + WINDOW_NS);
        assert!(!b.should_throttle());
    }

    #[test]
    fn cooldown_does_not_release_early_at_timestamp_limit() {
        let mut b = FloodBreaker::new();
        for _ in 0..RECENT_CAP {
            b.on_wake_at(u64::MAX - WINDOW_NS);
        }
        b.on_tick_ns(u64::MAX);
        assert!(b.should_throttle());
    }

    // ---- 时钟回卷与容量上限的对抗边界（基线改精确滑窗后对表：最近 13 次唤醒的时间戳环）----

    /// 分钟内回拨拿不到任何余量：回拨不改 elapsed、不降计数——回拨时刻的第 13 次唤醒照样熔断。
    #[test]
    fn rollback_within_minute_earns_no_headroom() {
        let mut b = FloodBreaker::new();
        let sec = 1_000_000_000u64;
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(50 * sec);
        }
        assert!(!b.should_throttle());
        assert_eq!(b.effective_count(), 12);
        // 回拨到 10s：同分钟、elapsed 变小 → 整拍忽略，窗口偏移停在 50s。
        b.on_tick_ns(10 * sec);
        assert_eq!(b.minute, 0);
        assert_eq!(b.elapsed_ns, 50 * sec);
        assert_eq!(b.effective_count(), 12);
        assert_eq!(b.effective_count_at(10 * sec), 12, "只读投影也不认回拨后的更早时刻");
        // 回拨时刻的唤醒照记（时间戳落在最后已知时刻 50s），第 13 次即熔断。
        b.on_wake_at(11 * sec);
        assert_eq!(b.count(), 13);
        assert!(b.should_throttle());
    }

    /// 跨分钟回拨绕不过边界双脉冲防护：t=59s 打满 12 次，推进到 61s（prev 权重
    /// 12×59/60 = 11），回拨到 59.5s 被忽略、环不倒回——回拨时刻的第 1 次唤醒就是 60 秒内
    /// 的第 13 次，立即熔断。
    #[test]
    fn rollback_across_minute_cannot_bypass_boundary_double_burst() {
        let mut b = FloodBreaker::new();
        let sec = 1_000_000_000u64;
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(59 * sec);
        }
        b.on_tick_ns(61 * sec);
        assert_eq!(b.minute, 1);
        assert_eq!(b.prev_count(), 12);
        // 回拨到上一分钟：整拍忽略。
        b.on_tick_ns(59 * sec + 500_000_000);
        assert_eq!(b.minute, 1);
        assert_eq!(b.effective_count_at(59 * sec + 500_000_000), 11, "回拨时刻的投影按现态算");
        b.on_wake_at(59 * sec + 500_000_000);
        assert_eq!(b.count(), 1, "回拨时刻的唤醒记在现态桶里");
        assert!(b.should_throttle(), "60 秒内的第 13 次：回拨也挡不住熔断");
        assert_eq!(b.trip_minute(), Some(1));
    }

    /// 冷却期内的回拨不释放：熔断后回拨到更早时刻、再走回冷却期满之前都仍熔断——释放
    /// 时刻仍是 trip_ns + COOLDOWN_NS（61s + 300s = 361s），回拨不缩短冷却；释放后回拨
    /// 也不会把熔断态找回来。
    #[test]
    fn rollback_during_cooldown_never_releases_early() {
        let mut b = FloodBreaker::new();
        let sec = 1_000_000_000u64;
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(59 * sec);
        }
        b.on_wake_at(61 * sec);
        assert!(b.should_throttle());
        assert_eq!(b.trip_ns, 61 * sec);
        for t in [10u64, 61, 120, 200, 300, 360] {
            b.on_tick_ns(t * sec);
            assert!(b.should_throttle(), "t={t}s 不得释放");
        }
        b.on_tick_ns(361 * sec);
        assert!(!b.should_throttle(), "t=361s 冷却满才释放");
        b.on_tick_ns(100 * sec);
        assert!(!b.should_throttle());
        assert_eq!(b.effective_count_at(100 * sec), 0);
    }

    /// 前跳后回卷（时钟被拨快又拨回）：现态停在未来的分钟上，真实时刻的推进全被忽略，
    /// 唤醒照记（时间戳落在最后已知时刻）——计数不清零、冷却不提前释放（保守方向：只会
    /// 更严，不会更松）。
    #[test]
    fn forward_jump_then_rollback_stays_conservative() {
        let mut b = FloodBreaker::new();
        let sec = 1_000_000_000u64;
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(59 * sec);
        }
        // 前跳 10 分钟：跨 ≥2 分钟，prev 清零。
        b.on_tick_ns(600 * sec);
        assert_eq!((b.count(), b.prev_count()), (0, 0));
        // 回卷到 60s：被忽略，现态仍停在第 10 分钟。
        b.on_tick_ns(60 * sec);
        assert_eq!(b.minute, 10);
        // 此后真实时刻的推进与唤醒：全记在第 10 分钟的桶里，满 13 次即熔断。
        for i in 1..=(THRESHOLD_PER_MIN + 1) {
            b.on_wake_at(60 * sec + i as u64 * 1_000_000);
        }
        assert!(b.should_throttle());
        assert_eq!(b.minute, 10);
        assert_eq!(b.trip_ns, 600 * sec, "熔断时刻取最后已知时刻");
        // 冷却起点在第 10 分钟里：真实时刻走不到它 + 300s 之前不释放。
        for t in [61u64, 120, 300, 600] {
            b.on_tick_ns(t * sec);
            assert!(b.should_throttle(), "t={t}s 不得释放");
        }
        assert_eq!(b.count(), 13, "冻结的桶不清零");
    }

    /// 冷却释放的纳秒边界：trip_ns = 61.5s（60 秒内的第 13 次唤醒），释放时刻 361.5s——
    /// 差 1ns 不释放，恰到即释放。
    #[test]
    fn cooldown_release_is_exact_to_the_nanosecond() {
        let mut b = FloodBreaker::new();
        let sec = 1_000_000_000u64;
        for _ in 0..THRESHOLD_PER_MIN {
            b.on_wake_at(59 * sec);
        }
        let trip = 61 * sec + sec / 2;
        b.on_wake_at(trip);
        assert!(b.should_throttle(), "60 秒内的第 13 次唤醒即熔断");
        assert_eq!(b.trip_ns, trip);
        let release = trip + COOLDOWN_NS;
        b.on_tick_ns(release - 1);
        assert!(b.should_throttle());
        b.on_tick_ns(release);
        assert!(!b.should_throttle());
    }

    /// 容量上限：分钟接口的桶计数饱和不回绕——回绕会把洪水计数清零、让熔断器失忆；满格
    /// prev 的加权走 u128 中间量不溢出（4_294_967_295 × 59 / 60 = 4_223_384_506）。
    #[test]
    fn counter_saturates_without_wraparound() {
        let mut b = FloodBreaker::new();
        b.on_tick(1); // 分钟接口：整分钟哨兵，桶计数口径
        b.cur = u32::MAX - 1;
        b.on_wake();
        b.on_wake();
        assert_eq!(b.count(), u32::MAX);
        assert_eq!(b.effective_count(), u32::MAX);
        assert!(b.should_throttle(), "分钟口径下桶计数过阈即熔断");

        let mut w = FloodBreaker::new();
        w.prev = u32::MAX;
        w.elapsed_ns = 1_000_000_000;
        assert_eq!(w.effective_count(), 4_223_384_506);
        assert_eq!(w.effective_count_at(61_000_000_000), 0, "跨到下一分钟的投影为 0");
        w.cur = 1;
        assert_eq!(w.effective_count(), 4_223_384_507);
    }
}
