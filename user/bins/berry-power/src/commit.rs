//! 常驻 PM 写回：只合并同一授权下、同一槽上已受理的同值写入。
//!
//! `CAP_SRC_PM` 与 `UCLAMP_FLOOR` 都保持最后写值，无续租要求。但内核只验
//! Process MANAGE，不保证独占，也没有按槽回读。若另一持权者改写，最多
//! 复用 5 秒的回执，之后借下一次正常采样重申。这个窗口不参与唤醒调度。

use crate::{FreqPlan, CLUSTERS};
use berry_sys::{Handle, Status};

const REASSERT_NS: u64 = 5_000_000_000;

/// Freshness of a complete 0x40 sample, independent of per-slot write times.
#[derive(Default)]
pub struct SampleWindow {
    last_ns: Option<u64>,
    expired: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleState {
    Fresh,
    Hold,
    Expired,
}

impl SampleWindow {
    pub fn observe(&mut self, complete: bool, now_ns: u64) -> SampleState {
        if complete {
            self.last_ns = Some(now_ns);
            self.expired = false;
            SampleState::Fresh
        } else if self.expired || self.last_ns.is_some_and(|t| now_ns < t || now_ns - t >= REASSERT_NS) {
            self.expired = true;
            SampleState::Expired
        } else {
            SampleState::Hold
        }
    }
}

#[derive(Clone, Copy)]
struct Accepted {
    value: u32,
    at_ns: u64,
}

/// 进程内回执，冷启动全空。`Some(0)` 对应已受理的撤帽/撤提频，不是未写。
#[derive(Default)]
pub struct PowerCommits {
    auth: Handle,
    caps: [Option<Accepted>; CLUSTERS],
    floor: Option<Accepted>,
    // A failed replacement invalidates the cache but does not release the
    // last successful nonzero vote. Track that obligation independently.
    outstanding: [bool; CLUSTERS],
    boosted: bool,
}

/// 本拍真实系统调用结果。`None` = 未发，不能计为成功。
#[derive(Default, Debug, PartialEq, Eq)]
pub struct CommitReport {
    pub caps: [Option<Status>; CLUSTERS],
    pub floor: Option<Status>,
}

fn commit_one(
    slot: &mut Option<Accepted>,
    value: u32,
    now_ns: u64,
    write: impl FnOnce() -> Status,
) -> Option<Status> {
    if let Some(last) = slot {
        if last.value == value && now_ns.wrapping_sub(last.at_ns) < REASSERT_NS {
            return None;
        }
    }
    let status = write();
    // 失败只失效本槽；下拍按最新计划重试，即使目标已恢复到更早的成功值。
    *slot = (status == 0).then_some(Accepted { value, at_ns: now_ns });
    Some(status)
}

impl PowerCommits {
    /// Missing samples neither renew stale votes nor synthesize idle load.
    /// Withdraw only successful nonzero writes for this unchanged authority.
    pub fn tick(
        &mut self,
        auth: Handle,
        state: SampleState,
        plan: &FreqPlan,
        now_ns: u64,
        mut write_cap: impl FnMut(Handle, u8, u32) -> Status,
        write_floor: impl FnOnce(Handle, u32) -> Status,
    ) -> CommitReport {
        if auth == 0 {
            return CommitReport::default();
        }
        if state == SampleState::Fresh {
            return self.submit(auth, plan, now_ns, write_cap, write_floor);
        }
        let mut report = CommitReport::default();
        if self.auth != auth {
            return report;
        }
        for tier in 0..CLUSTERS {
            if state == SampleState::Expired && self.outstanding[tier] {
                let status = write_cap(auth, tier as u8, 0);
                self.caps[tier] = None;
                self.outstanding[tier] = status != 0;
                report.caps[tier] = Some(status);
            }
        }
        // A frame boost has its own shorter lease. Even on Hold we may
        // withdraw a stale boost, never renew or increase it.
        if self.boosted && (state == SampleState::Expired || plan.jank_uclamp == 0) {
            let status = write_floor(auth, 0);
            self.floor = None;
            self.boosted = status != 0;
            report.floor = Some(status);
        }
        report
    }

    /// 每槽每拍至多写一次。`dsu_khz` 仅供遥测，不是这两个写口的输入。
    pub fn submit(
        &mut self,
        auth: Handle,
        plan: &FreqPlan,
        now_ns: u64,
        mut write_cap: impl FnMut(Handle, u8, u32) -> Status,
        write_floor: impl FnOnce(Handle, u32) -> Status,
    ) -> CommitReport {
        let mut report = CommitReport::default();
        if self.auth != auth {
            *self = Self { auth, ..Self::default() };
        }
        if auth == 0 {
            return report;
        }
        for (tier, slot) in self.caps.iter_mut().enumerate() {
            let khz = plan.clusters_khz[tier];
            report.caps[tier] = commit_one(slot, khz, now_ns, || write_cap(auth, tier as u8, khz));
            if report.caps[tier] == Some(0) {
                self.outstanding[tier] = khz != 0;
            }
        }
        report.floor = commit_one(&mut self.floor, plan.jank_uclamp, now_ns, || {
            write_floor(auth, plan.jank_uclamp)
        });
        if report.floor == Some(0) {
            self.boosted = plan.jank_uclamp != 0;
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PolicyParams, PowerCore, POLL_ACTIVE_NS};
    use berry_sys::{BERRY_ERR_AGAIN, BERRY_ERR_BUSY};

    const CLEAR: FreqPlan = FreqPlan { clusters_khz: [0; CLUSTERS], dsu_khz: 0, jank_uclamp: 0 };
    const ALL_OK: CommitReport = CommitReport { caps: [Some(0); CLUSTERS], floor: Some(0) };

    // 记录实际调用而非只检查内部缓存：句柄、层号、值和回执必须一一对应。
    fn accept(pm: &mut PowerCommits, h: Handle, p: &FreqPlan, ns: u64) -> CommitReport {
        let mut seen = CommitReport::default();
        let report = pm.submit(
            h,
            p,
            ns,
            |auth, tier, khz| {
                assert_ne!(auth, 0);
                assert_eq!((auth, khz), (h, p.clusters_khz[tier as usize]));
                assert_eq!(seen.caps[tier as usize].replace(0), None);
                0
            },
            |auth, floor| {
                assert_ne!(auth, 0);
                assert_eq!((auth, floor), (h, p.jank_uclamp));
                seen.floor = Some(0);
                0
            },
        );
        assert_eq!(report, seen);
        report
    }

    #[test]
    fn frame_wire_to_actual_policy_and_expiry_during_util_loss() {
        use berry_pwproto::frame::{Producer, Receiver};
        let mut tx = Producer::default();
        let mut rx = Receiver::default();
        let mut pm = PowerCommits::default();
        let mut core = PowerCore::new(PolicyParams::default_sim());
        core.ingest_util_snapshot_direct(&[512, 128]);
        for i in 1..=6 {
            let target = i * 16_000_000;
            let done = target + 9_000_000;
            tx.observe(target, 16_000_000, done, |msg| rx.accept(msg, done));
            core.jank_misses = rx.misses(done);
            let plan = core.freq_plan();
            assert_eq!(plan.jank_uclamp, (i as u32 * 128).min(512));
            let report = accept(&mut pm, 7, &plan, done);
            assert_eq!(report.floor, (i <= 4).then_some(0));
        }
        core.jank_misses = rx.misses(400_000_000);
        let plan = core.freq_plan();
        assert_eq!(plan.jank_uclamp, 0);
        for (status, expected) in [(BERRY_ERR_BUSY, Some(BERRY_ERR_BUSY)), (0, Some(0)), (0, None)] {
            let report = pm.tick(7, SampleState::Hold, &plan, 400_000_000,
                |_, _, _| panic!("util cap still held"),
                |h, floor| { assert_eq!((h, floor), (7, 0)); status });
            assert_eq!(report.floor, expected);
        }
    }

    #[test]
    fn complete_sample_only_renews_freshness() {
        use SampleState::*;
        let mut window = SampleWindow::default();
        assert_eq!(window.observe(false, u64::MAX), Hold);
        assert_eq!(window.observe(true, 3), Fresh);
        assert_eq!(window.observe(false, REASSERT_NS + 2), Hold);
        assert_eq!(window.observe(false, REASSERT_NS + 3), Expired);
        assert_eq!(window.observe(true, 90), Fresh);
        assert_eq!(window.observe(false, 89), Expired);
        assert_eq!(window.observe(false, 91), Expired);
        assert_eq!(window.observe(true, 92), Fresh);
    }

    #[test]
    fn missing_samples_release_only_live_votes_and_retry_only_failures() {
        use SampleState::*;
        let mut pm = PowerCommits::default();
        let p = FreqPlan { clusters_khz: [0, 0, 0, 250_000], jank_uclamp: 64, ..CLEAR };
        assert_eq!(accept(&mut pm, 7, &p, 0), ALL_OK);
        // Failed replacement must not forget the previous obligation.
        pm.submit(7, &CLEAR, 1, |_, _, _| BERRY_ERR_BUSY, |_, _| BERRY_ERR_BUSY);
        for (h, state) in [(7, Hold), (0, Expired), (8, Expired)] {
            assert_eq!(pm.tick(h, state, &p, REASSERT_NS, |_,_,_| panic!(), |_,_| unreachable!()), CommitReport::default());
        }
        let first = pm.tick(7, Expired, &p, REASSERT_NS, |h, tier, value| {
            assert_eq!((h, tier, value), (7, 3, 0));
            BERRY_ERR_AGAIN
        }, |h, value| { assert_eq!((h, value), (7, 0)); 0 });
        assert_eq!(first.caps, [None, None, None, Some(BERRY_ERR_AGAIN)]);
        assert_eq!(first.floor, Some(0));
        let retry = pm.tick(7, Expired, &p, REASSERT_NS+1, |_,tier,v| {
            assert_eq!((tier,v),(3,0)); 0
        }, |_,_| panic!());
        assert_eq!(retry.caps, [None, None, None, Some(0)]);
        assert_eq!(pm.tick(7, Expired, &p, 3*REASSERT_NS, |_,_,_| panic!(), |_,_| panic!()), CommitReport::default());
        assert_eq!(pm.tick(7, Fresh, &p, 3*REASSERT_NS+1, |_,_,_| 0, |_,_| 0), ALL_OK);
    }

    #[test]
    fn missing_auth_is_silent_and_cold_start_includes_zeroes() {
        let mut pm = PowerCommits::default();
        assert_eq!(accept(&mut pm, 0, &CLEAR, 0), CommitReport::default());
        assert_eq!(accept(&mut pm, 7, &CLEAR, 1), ALL_OK);
        assert_eq!(accept(&mut pm, 7, &CLEAR, 2), CommitReport::default());
        assert_eq!(accept(&mut pm, 0, &CLEAR, 3), CommitReport::default());
        assert_eq!(accept(&mut pm, 7, &CLEAR, 4), ALL_OK);
        assert_eq!(accept(&mut pm, 8, &CLEAR, 5), ALL_OK);
        assert_eq!(accept(&mut PowerCommits::default(), 8, &CLEAR, 6), ALL_OK);
    }

    #[test]
    fn live_plan_only_writes_changed_slots_and_releases() {
        let mut pm = PowerCommits::default();
        let mut core = PowerCore::new(PolicyParams::default_sim());
        core.ingest_util_snapshot_direct(&[512, 128]);
        let base = core.freq_plan();
        let mut written = [u32::MAX; CLUSTERS];
        let result = pm.submit(7, &base, 0, |_, tier, khz| {
            written[tier as usize] = khz;
            0
        }, |_, _| 0);
        assert_eq!(result, ALL_OK);
        assert_eq!(written, [0, 0, 0, 625_000]);
        assert_eq!(written[berry_emface::ClusterTier::Prime as usize], 625_000);
        core.mem_stall_q10 = 1024;
        assert_ne!(core.freq_plan().dsu_khz, base.dsu_khz);
        assert_eq!(accept(&mut pm, 7, &core.freq_plan(), 1), CommitReport::default());

        core.ingest_util_snapshot_direct(&[1024, 0]);
        let cap_only = CommitReport { caps: [None, None, None, Some(0)], floor: None };
        assert_eq!(accept(&mut pm, 7, &core.freq_plan(), 2), cap_only);
        core.jank_misses = 2;
        let floor_only = CommitReport { caps: [None; CLUSTERS], floor: Some(0) };
        assert_eq!(accept(&mut pm, 7, &core.freq_plan(), 3), floor_only);
        core.jank_misses = 0;
        assert_eq!(accept(&mut pm, 7, &core.freq_plan(), 4), floor_only);
        assert_eq!(accept(&mut pm, 7, &base, 5), cap_only);
        assert_eq!(accept(&mut pm, 7, &CLEAR, 6), cap_only);
    }

    #[test]
    fn partial_failure_retries_only_failed_slots_with_latest_values() {
        let mut pm = PowerCommits::default();
        assert_eq!(accept(&mut pm, 7, &CLEAR, 0), ALL_OK);
        let plan = FreqPlan { clusters_khz: [1, 2, 3, 4], jank_uclamp: 256, ..CLEAR };
        let failed = pm.submit(
            7,
            &plan,
            1,
            |_, tier, _| if tier == 1 { BERRY_ERR_AGAIN } else { 0 },
            |_, _| BERRY_ERR_BUSY,
        );
        assert_eq!(failed.caps, [Some(0), Some(BERRY_ERR_AGAIN), Some(0), Some(0)]);
        assert_eq!(failed.floor, Some(BERRY_ERR_BUSY));
        // tier 1 同值重试；Jank 恢复到此前成功值 0，也要确认撤提频，不能重放 256。
        let latest = FreqPlan { jank_uclamp: 0, ..plan };
        let retry = accept(&mut pm, 7, &latest, 2);
        assert_eq!(retry.caps, [None, Some(0), None, None]);
        assert_eq!(retry.floor, Some(0));
        assert_eq!(accept(&mut pm, 7, &latest, 3), CommitReport::default());
    }

    #[test]
    fn failed_releases_are_not_cached_or_retried_in_a_loop() {
        let mut pm = PowerCommits::default();
        let boosted = FreqPlan { clusters_khz: [0, 0, 400_000, 0], jank_uclamp: 128, ..CLEAR };
        assert_eq!(accept(&mut pm, 7, &boosted, 0), ALL_OK);
        for now in [1, 2] {
            let mut attempts = 0;
            let report = pm.submit(
                7,
                &CLEAR,
                now,
                |_, tier, khz| {
                    assert_eq!((tier, khz), (2, 0));
                    attempts += 1;
                    BERRY_ERR_BUSY
                },
                |_, floor| {
                    assert_eq!(floor, 0);
                    BERRY_ERR_AGAIN
                },
            );
            assert_eq!(attempts, 1);
            assert_eq!(report.floor, Some(BERRY_ERR_AGAIN));
        }
        let cleared = accept(&mut pm, 7, &CLEAR, 3);
        assert_eq!(cleared.caps, [None, None, Some(0), None]);
        assert_eq!(cleared.floor, Some(0));
        assert_eq!(accept(&mut pm, 7, &CLEAR, 4), CommitReport::default());
    }

    #[test]
    fn steady_ticks_coalesce_but_cannot_mask_external_changes_forever() {
        let mut pm = PowerCommits::default();
        let mut plan = CLEAR;
        assert_eq!(accept(&mut pm, 7, &plan, 0), ALL_OK);
        for tick in 1..100 {
            assert_eq!(accept(&mut pm, 7, &plan, tick * POLL_ACTIVE_NS), CommitReport::default());
        }
        // 其他槽不因一槽频繁变化而迟迟得不到重申，刚成功的槽也不跟写。
        plan.clusters_khz[3] = 500_000;
        assert_eq!(accept(&mut pm, 7, &plan, REASSERT_NS - 1).caps, [None, None, None, Some(0)]);
        let refresh = accept(&mut pm, 7, &plan, REASSERT_NS);
        assert_eq!(refresh.caps, [Some(0), Some(0), Some(0), None]);
        assert_eq!(refresh.floor, Some(0));
        assert_eq!(accept(&mut pm, 7, &plan, 10 * REASSERT_NS), ALL_OK);
        assert_eq!(accept(&mut pm, 7, &plan, 1), ALL_OK); // 时间基线重置
    }
}
