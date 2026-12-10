//! 看门狗降级决策核（契约二.3 降级语义的纯函数形态）。
//!
//! 契约钉值只有一条：单次算子批次耗时 > 100ms 即超时——所在加速阶硬复位，
//! 该批次透明改派下一可用阶（Tier 2 → Tier 1 → Tier 0）。Tier 0 是软件核，
//! 无硬件可复位、也无更低阶，所以只有加速阶批次带时限。
//!
//! 复位后的再信任（契约未钉，本核保守钉值——断路器形）：超时的阶先坐
//! 冷却凳 [`COOLDOWN_BASE_MS`]，期满放探测批次；按时即恢复信任，再超时则
//! 冷却翻倍（帽 [`COOLDOWN_MAX_MS`]）。时间由调用方给（单调毫秒）——本核
//! 不读时钟、不碰设备，复位与改派的执行归驱动刀。

/// 单批次时限（契约二.3 钉值：耗时严格大于此值即超时）。
pub const BATCH_BUDGET_MS: u64 = 100;
/// 首次超时后的冷却凳时长。
pub const COOLDOWN_BASE_MS: u64 = 1_000;
/// 冷却翻倍的帽。
pub const COOLDOWN_MAX_MS: u64 = 60_000;

/// 算力阶（契约二的三阶）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// 纯 Rust 软核——恒可用、无时限。
    T0,
    /// 半虚拟化宿主算力（在役与否见 [`Watchdog::set_tier1_up`]）。
    T1,
    /// 真机 NPU / Vulkan Compute。
    T2,
}

/// 派发计划：批次去哪个阶、时限到点（`None` = 软核无时限）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub tier: Tier,
    pub deadline_ms: Option<u64>,
}

/// 超时裁决：`tripped` 阶已硬复位并坐冷却凳；`batch` 已透明改派 `reroute`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trip {
    pub batch: u64,
    pub tripped: Tier,
    pub reroute: Plan,
}

/// [`Watchdog::submit`] 被拒的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submit {
    /// 前一批未了结（同一时刻只盯一批）——先 complete 或 poll 到超时。
    Busy,
}

/// [`Watchdog::complete`] 的裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Completion {
    /// 在飞批次按时完成（软核批次恒按时）。
    OnTime,
    /// 迟到：完成被观察到时已过时限——按超时处置。
    Late(Trip),
    /// 对不上在飞批次（重复完成或无在飞）——状态不动。
    Stale,
}

/// [`Watchdog::poll`] 的裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Poll {
    /// 无在飞批次。
    Idle,
    /// 在飞且未到时限。
    Flying,
    /// 超时。
    Tripped(Trip),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Inflight {
    batch: u64,
    tier: Tier,
    deadline: Option<u64>,
}

/// 看门狗降级决策核。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watchdog {
    tier1_up: bool,
    /// 加速阶断路器 `[T1, T2]`：`(坐凳到点, 下次超时所用的冷却时长)`——到点为 0 即受信。
    bench: [(u64, u64); 2],
    inflight: Option<Inflight>,
}

impl Watchdog {
    /// `tier1_up` = Tier 1 是否在役（设备 config caps 非零）。
    pub fn new(tier1_up: bool) -> Self {
        Self { tier1_up, bench: [(0, COOLDOWN_BASE_MS); 2], inflight: None }
    }

    /// Tier 1 在役态变更（设备缺席或 `Unsupported` 后可撤）。
    pub fn set_tier1_up(&mut self, up: bool) {
        self.tier1_up = up;
    }

    /// 最高可用阶：T2 → T1（在役时）→ T0。
    fn pick(&self, now_ms: u64) -> Tier {
        if now_ms >= self.bench[1].0 {
            Tier::T2
        } else if self.tier1_up && now_ms >= self.bench[0].0 {
            Tier::T1
        } else {
            Tier::T0
        }
    }

    fn plan(tier: Tier, now_ms: u64) -> Plan {
        let deadline_ms = match tier {
            Tier::T0 => None,
            Tier::T1 | Tier::T2 => Some(now_ms.saturating_add(BATCH_BUDGET_MS)),
        };
        Plan { tier, deadline_ms }
    }

    /// 派发一批：按最高可用阶给计划并上膛时限。
    pub fn submit(&mut self, now_ms: u64, batch: u64) -> Result<Plan, Submit> {
        if self.inflight.is_some() {
            return Err(Submit::Busy);
        }
        let tier = self.pick(now_ms);
        let plan = Self::plan(tier, now_ms);
        self.inflight = Some(Inflight { batch, tier, deadline: plan.deadline_ms });
        Ok(plan)
    }

    fn trip(&mut self, now_ms: u64, inf: Inflight) -> Trip {
        let idx = match inf.tier {
            Tier::T1 => 0,
            _ => 1,
        };
        let cooldown = self.bench[idx].1;
        self.bench[idx] = (now_ms.saturating_add(cooldown), (cooldown * 2).min(COOLDOWN_MAX_MS));
        let reroute = Self::plan(self.pick(now_ms), now_ms);
        self.inflight =
            Some(Inflight { batch: inf.batch, tier: reroute.tier, deadline: reroute.deadline_ms });
        Trip { batch: inf.batch, tripped: inf.tier, reroute }
    }

    /// 完成裁决。完成被观察到时已过时限即按超时处置——时限是真值，不看
    /// 完成与巡检谁先被观察到。
    pub fn complete(&mut self, now_ms: u64, batch: u64) -> Completion {
        let inf = match self.inflight {
            Some(inf) if inf.batch == batch => inf,
            _ => return Completion::Stale,
        };
        if inf.deadline.map_or(false, |d| now_ms > d) {
            return Completion::Late(self.trip(now_ms, inf));
        }
        match inf.tier {
            Tier::T0 => {}
            Tier::T1 => self.bench[0] = (0, COOLDOWN_BASE_MS),
            Tier::T2 => self.bench[1] = (0, COOLDOWN_BASE_MS),
        }
        self.inflight = None;
        Completion::OnTime
    }

    /// 时限巡检：在飞批次过时限即出超时裁决。
    pub fn poll(&mut self, now_ms: u64) -> Poll {
        let inf = match self.inflight {
            Some(inf) => inf,
            None => return Poll::Idle,
        };
        if inf.deadline.map_or(false, |d| now_ms > d) {
            return Poll::Tripped(self.trip(now_ms, inf));
        }
        Poll::Flying
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fly(w: &mut Watchdog, now: u64, batch: u64) -> Plan {
        w.submit(now, batch).ok().unwrap()
    }

    fn trip_of(p: Poll) -> Trip {
        match p {
            Poll::Tripped(t) => t,
            _ => unreachable!("期望超时裁决"),
        }
    }

    #[test]
    fn budget_law_is_strictly_over_100ms() {
        let mut w = Watchdog::new(true);
        let p = fly(&mut w, 1_000, 7);
        assert_eq!(p, Plan { tier: Tier::T2, deadline_ms: Some(1_100) });
        assert_eq!(w.poll(1_100), Poll::Flying); // 恰 100ms 未超
        assert_eq!(w.complete(1_100, 7), Completion::OnTime);
        assert_eq!(w.poll(1_100), Poll::Idle);
        // 软核批次无时限——多久都不超（T2 坐凳、Tier 1 不在役 → 恒 T0）。
        let mut w = Watchdog::new(false);
        fly(&mut w, 0, 1);
        trip_of(w.poll(101));
        w.complete(2 * BATCH_BUDGET_MS, 1); // 改派 T0 的那一批
        let p = fly(&mut w, 1_000, 2);
        assert_eq!(p, Plan { tier: Tier::T0, deadline_ms: None });
        assert_eq!(w.poll(u64::MAX), Poll::Flying);
        assert_eq!(w.complete(u64::MAX, 2), Completion::OnTime);
    }

    #[test]
    fn trip_resets_and_reroutes_to_t1() {
        let mut w = Watchdog::new(true);
        let p = fly(&mut w, 1_000, 9);
        assert_eq!(p.tier, Tier::T2);
        let t = trip_of(w.poll(1_101));
        assert_eq!(t.tripped, Tier::T2);
        assert_eq!(t.reroute, Plan { tier: Tier::T1, deadline_ms: Some(1_201) });
        // 改派后的那一批仍在盯——同批号，按时即清。
        assert_eq!(w.complete(1_201, 9), Completion::OnTime);
        assert_eq!(w.poll(1_201), Poll::Idle);
    }

    #[test]
    fn chain_falls_to_t0() {
        let mut w = Watchdog::new(true);
        fly(&mut w, 0, 5);
        assert_eq!(trip_of(w.poll(101)).reroute.tier, Tier::T1);
        let t = trip_of(w.poll(202));
        assert_eq!(t.tripped, Tier::T1);
        assert_eq!(t.reroute, Plan { tier: Tier::T0, deadline_ms: None });
        // 落到软核后不再超时，透明性收口：同批号完成。
        assert_eq!(w.poll(1_000_000), Poll::Flying);
        assert_eq!(w.complete(1_000_000, 5), Completion::OnTime);
    }

    #[test]
    fn t1_down_falls_straight_to_t0() {
        let mut w = Watchdog::new(false);
        fly(&mut w, 0, 3);
        assert_eq!(trip_of(w.poll(101)).reroute, Plan { tier: Tier::T0, deadline_ms: None });
        // Tier 1 不在役时恒不选它——即便 T2 坐凳、T1 从未超时。
        w.complete(2 * BATCH_BUDGET_MS, 3);
        assert_eq!(fly(&mut w, 200, 4).tier, Tier::T0);
        w.set_tier1_up(true);
        w.complete(201, 4);
        assert_eq!(fly(&mut w, 201, 5).tier, Tier::T1);
    }

    #[test]
    fn t1_trip_does_not_bench_t2() {
        let mut w = Watchdog::new(true);
        fly(&mut w, 0, 1);
        trip_of(w.poll(101)); // T2 坐凳到 1_101
        w.complete(201, 1);
        fly(&mut w, 300, 2);
        assert_eq!(trip_of(w.poll(402)).tripped, Tier::T1); // T1 坐凳到 1_402
        w.complete(2 * BATCH_BUDGET_MS, 2);
        // T1 后超时，T2 的凳期不被牵连：1_101 即复可用。
        assert_eq!(fly(&mut w, 1_101, 3).tier, Tier::T2);
    }

    #[test]
    fn benched_tier_holds_until_cooldown_then_probes() {
        let mut w = Watchdog::new(true);
        fly(&mut w, 0, 1);
        trip_of(w.poll(101)); // 坐凳到 1_101
        w.complete(201, 1);
        assert_eq!(fly(&mut w, 300, 2).tier, Tier::T1);
        w.complete(301, 2);
        assert_eq!(fly(&mut w, 1_100, 3).tier, Tier::T1); // 差 1ms 仍坐凳
        w.complete(1_101, 3);
        assert_eq!(fly(&mut w, 1_101, 4).tier, Tier::T2); // 期满放探测
    }

    #[test]
    fn probe_success_restores_trust_and_resets_backoff() {
        let mut w = Watchdog::new(true);
        fly(&mut w, 0, 1);
        trip_of(w.poll(101));
        w.complete(201, 1);
        fly(&mut w, 1_101, 2); // 探测
        assert_eq!(w.complete(1_150, 2), Completion::OnTime);
        // 信任已复、退避归零：下一次超时仍用首档冷却。
        fly(&mut w, 2_000, 3);
        trip_of(w.poll(2_101));
        w.complete(2_201, 3);
        assert_eq!(fly(&mut w, 3_100, 4).tier, Tier::T1);
        w.complete(3_101, 4);
        assert_eq!(fly(&mut w, 3_101, 5).tier, Tier::T2);
    }

    #[test]
    fn repeated_trips_back_off_and_cap() {
        let mut w = Watchdog::new(true);
        let expected = [1_000u64, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000];
        let mut now = 0u64;
        for cooldown in expected {
            assert_eq!(fly(&mut w, now, 1).tier, Tier::T2, "now={now} 应放探测");
            let tripped_at = now + BATCH_BUDGET_MS + 1;
            assert_eq!(trip_of(w.poll(tripped_at)).tripped, Tier::T2);
            w.complete(tripped_at + BATCH_BUDGET_MS, 1);
            let t = tripped_at + cooldown - 1;
            assert_eq!(fly(&mut w, t, 2).tier, Tier::T1, "冷却 {cooldown} 内仍坐凳");
            w.complete(t, 2);
            now = tripped_at + cooldown;
        }
    }

    #[test]
    fn late_completion_is_a_trip() {
        // 时限是真值：完成在 150ms 才被观察到——按超时处置，同巡检路径。
        let mut w = Watchdog::new(true);
        fly(&mut w, 1_000, 4);
        let mut v = w.clone();
        let t = trip_of(v.poll(1_150));
        assert_eq!(w.complete(1_150, 4), Completion::Late(t));
        assert_eq!(w, v);
    }

    #[test]
    fn stale_completion_changes_nothing() {
        let mut w = Watchdog::new(true);
        assert_eq!(w.complete(0, 1), Completion::Stale); // 无在飞
        fly(&mut w, 0, 1);
        let snapshot = w.clone();
        assert_eq!(w.complete(50, 99), Completion::Stale); // 批号对不上
        assert_eq!(w, snapshot);
        assert_eq!(w.complete(50, 1), Completion::OnTime);
        assert_eq!(w.complete(50, 1), Completion::Stale); // 重复完成
    }

    #[test]
    fn busy_rejects_second_submit_and_keeps_state() {
        let mut w = Watchdog::new(true);
        let p = fly(&mut w, 0, 1);
        let snapshot = w.clone();
        assert_eq!(w.submit(50, 2), Err(Submit::Busy));
        assert_eq!(w, snapshot);
        assert_eq!(w.complete(50, 1), Completion::OnTime);
        assert_eq!(fly(&mut w, 60, 2).tier, p.tier);
    }

    #[test]
    fn timestamps_saturate_without_panicking() {
        let mut w = Watchdog::new(true);
        let p = fly(&mut w, u64::MAX, 1);
        assert_eq!(p, Plan { tier: Tier::T2, deadline_ms: Some(u64::MAX) });
        assert_eq!(w.poll(u64::MAX), Poll::Flying);
        assert_eq!(w.complete(u64::MAX, 1), Completion::OnTime);
        // 帽处翻倍不溢出。
        let mut w = Watchdog::new(true);
        w.bench[1] = (0, COOLDOWN_MAX_MS);
        fly(&mut w, 0, 1);
        trip_of(w.poll(101));
        assert_eq!(w.bench[1], (101 + COOLDOWN_MAX_MS, COOLDOWN_MAX_MS));
    }
}
