//! berry-pkgstage —— 预装切代状态机纯核 crate（pkgmgr 总体设计契约二条款 2
//! 「运行态无感预装（Stage-While-Running）」的算法面：`.agents/plans/pkgmgr/design.md` §二）。
//!
//! 家族形态照 berry-aiproto：零 unsafe、零依赖、零 IO、零堆分配；
//! `cfg_attr(not(test), no_std)`——库本体 no_std（workspace none-target 全量构建可编），
//! test 构建放开 std 仅为测试挂具。时间与事件全由调用方给：本 crate 不读时钟、
//! 不碰进程，只出**动作意图**（[`Action`]）；原子切换符号根、回收孤儿块、Wasm
//! 与元数据索引预热的落地归 appd 与 BerryFS 版本视图面（内核 lane），不在本 crate。
//!
//! ## 钉值（v1）
//!
//! - 「启动在 3 秒内崩溃」= 这次运行时长**严格小于** [`CRASH_WINDOW_MS`] = 3000
//!   毫秒；恰 3 秒不计连败。
//! - 连败上限 [`CRASH_STREAK_MAX`] = 2：连续两次即降级；单次运行满 3 秒把连败清零。
//! - 保留窗 [`RETENTION_MS`] = 24 小时：一个版本自它**不再现役**那一刻起算（被新版本
//!   顶替，或连败后被降级离开现役），窗满才可回收。
//! - 退役队列 [`RETIRED_CAP`] = 8：不在现役、也不再看管的版本排在这里等窗满；
//!   一个应用的版本号是递增的，24 小时内被顶替 8 次以上才会挤掉最早的一条（挤掉的那份
//!   从此没人记得——[`Stage::evicted_retirements`] 计数，调用方拿它对账）。
//!
//! ## 状态机（v1）
//!
//! ```text
//!   Idle ──staged(old, new)──▶ PendingSwitch ──old_went_background / next_launch──▶ OnNew
//!    ▲                            │ 旧版本仍在前台：old_foreground 只回 None                 │
//!    │                            └──── 不切、不杀（动作面里结构上没有杀退动作）──────────┐ │
//!    │                                                                                 │ │
//!    └── staged(现役版本, 另一个新版本) ◀── RolledBack ◀── new_exited(< 3 秒) 连续两次 ───┘ │
//!                                                                                       │ new_exited(≥ 3 秒) 连败清零
//!                                              reclaim_old：窗内 Err(Retained)，窗满 Ok(Reclaim(…))
//! ```
//!
//! **不在现役的版本都记得**（2026-12-09）：`OnNew` 里的旧版本（回退目标）之外，被下一次
//! 切换顶替的旧版本、连败后被降级离开现役的新版本，都进退役队列，各按自己不再现役的
//! 时刻起算保留窗；`reclaim_old` 在任何阶段都先收退役队列里窗满的（窗起点小的先收），
//! 再收现役的回退目标。此前只有一个旧版本槽：24 小时内连升两次，前一个旧版本被顶替后
//! 就再没人记得；连败降级后那个失败的新版本也永远收不回——两处都是孤儿块泄漏。
//!
//! 降级时旧版本已被回收 = [`Error::RollbackTargetGone`]（loud）；降级之后可以再整备
//! 别的版本（`staged` 以现役版本为旧版本重新进 PendingSwitch）。时间戳由调用方给且
//! 须单调：倒退即 [`Error::TimeWentBackwards`]。**任何报错都不动状态**——带时间的
//! 入口先查时间再查阶段，`now` 只在成功路径上推进。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// 「启动在 3 秒内崩溃」的窗口（毫秒）：运行时长严格小于它才算一次连败。
pub const CRASH_WINDOW_MS: u64 = 3_000;

/// 连败几次即降级：契约写「连续两次」。
pub const CRASH_STREAK_MAX: u32 = 2;

/// 保留窗（毫秒）：24 小时，自一个版本不再现役那一刻起算，窗满才可回收。
pub const RETENTION_MS: u64 = 24 * 60 * 60 * 1000;

/// 退役队列的条数帽：同时等着窗满回收的非现役版本至多这么多。
pub const RETIRED_CAP: usize = 8;

/// 状态机发出的动作意图。只有两种——切代与回收；没有杀退动作（「绝不强杀
/// 前台窗口」在类型面上成立）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// 原子切换符号根到这个版本。
    SwitchTo(u32),
    /// 回收这个版本的孤儿块。
    Reclaim(u32),
}

/// 调用方给错事件或时间时的错。都是 loud：状态不动。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// 这个事件与当前阶段不相干（没有在途预装、已有在途预装、旧版本号不是现役版本……）。
    WrongPhase,
    /// 要降级，但旧版本已经被回收——没有可切回的目标。
    RollbackTargetGone,
    /// 还有版本在册，但保留窗没满，此刻不可回收。
    Retained,
    /// 现役版本的旧版本（回退目标）已经回收过了，退役队列也是空的。
    OldAlreadyReclaimed,
    /// 新旧版本是同一个，没有可切的东西。
    SameVersion,
    /// 调用方给的时间比上一次早。
    TimeWentBackwards,
}

/// 所处的阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// 没有在途的预装。
    Idle,
    /// 新版本整备并预热完成，等旧版本退后台或下次拉起。
    PendingSwitch,
    /// 已切到新版本；旧版本在保留窗内留着可回退。
    OnNew,
    /// 新版本连败后已降级回旧版本。
    RolledBack,
}

/// 一个应用的预装切代状态机。版本号是不透明的 `u32`（`@<ver>` 的句柄由调用方映射）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stage {
    phase: Phase,
    active: Option<u32>,
    staged_new: u32,
    /// `OnNew` 里的回退目标（上一次切换的 `old` 实参）。
    old: u32,
    /// 在途预装的 `old` 实参——切换那一刻才成为 [`Self::old`]。
    staged_old: u32,
    /// 这次切换会顶替掉的回退目标与它的窗起点（没有可顶替的 = `None`）。
    pending_retire: Option<(u32, u64)>,
    /// 退役队列：(版本, 窗起点)，按入队次序。
    retired: [(u32, u64); RETIRED_CAP],
    retired_len: u8,
    /// 队满时被挤掉的条数（那些版本从此没人记得）。
    evicted: u32,
    streak: u32,
    switched_at: u64,
    old_gone: bool,
    now: u64,
}

impl Stage {
    /// 空闲（没有在途预装，也没有现役版本记录）。
    pub fn new() -> Self {
        Stage {
            phase: Phase::Idle,
            active: None,
            staged_new: 0,
            old: 0,
            staged_old: 0,
            pending_retire: None,
            retired: [(0, 0); RETIRED_CAP],
            retired_len: 0,
            evicted: 0,
            streak: 0,
            switched_at: 0,
            old_gone: false,
            now: 0,
        }
    }

    /// 此刻的阶段。
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// 现役版本（还没整备过任何版本时是 `None`）。
    pub fn active(&self) -> Option<u32> {
        self.active
    }

    /// 新版本当前的连败次数（`OnNew` 之外恒为 0）。
    pub fn crash_streak(&self) -> u32 {
        self.streak
    }

    /// 退役队列里在册的版本数（等着窗满回收的非现役版本）。
    pub fn retirements_pending(&self) -> usize {
        self.retired_len as usize
    }

    /// 退役队满时被挤掉的版本数——这些版本不会再有回收动作，调用方拿它对账。
    pub fn evicted_retirements(&self) -> u32 {
        self.evicted
    }

    /// 时间戳须单调。只查不改：每条带时间的入口都先过它，**出错时整个状态一字不动**
    /// （`now` 也只在成功路径上推进）。
    fn check_time(&self, now_ms: u64) -> Result<(), Error> {
        if now_ms < self.now {
            Err(Error::TimeWentBackwards)
        } else {
            Ok(())
        }
    }

    /// 新版本 `new` 整备并预热完成：进入 [`Phase::PendingSwitch`]。`old` 须是现役
    /// 版本；已经有在途预装时拒（一次只整备一个）。`OnNew` 里整备时，眼下的回退目标
    /// 将在切换那一刻被顶替——记下它与它的窗起点，到时进退役队列。
    pub fn staged(&mut self, old: u32, new: u32, now_ms: u64) -> Result<(), Error> {
        self.check_time(now_ms)?;
        if old == new {
            return Err(Error::SameVersion);
        }
        if let Some(a) = self.active {
            if a != old {
                return Err(Error::WrongPhase);
            }
        }
        if self.phase == Phase::PendingSwitch {
            return Err(Error::WrongPhase);
        }
        self.pending_retire =
            if self.phase == Phase::OnNew && !self.old_gone { Some((self.old, self.switched_at)) } else { None };
        self.active = Some(old);
        self.staged_old = old;
        self.staged_new = new;
        self.streak = 0;
        self.now = now_ms;
        self.phase = Phase::PendingSwitch;
        Ok(())
    }

    /// 旧版本仍在前台：不发任何动作，停在 [`Phase::PendingSwitch`]。
    pub fn old_foreground(&mut self) -> Result<Option<Action>, Error> {
        if self.phase != Phase::PendingSwitch {
            return Err(Error::WrongPhase);
        }
        Ok(None)
    }

    /// 旧版本退后台自然静默：发原子切换到新版本，进入 [`Phase::OnNew`]；旧版本
    /// 保留窗从这一刻起算。被这次切换顶替的前一个回退目标此刻进退役队列（它的窗
    /// 仍按它自己不再现役的时刻算）。
    pub fn old_went_background(&mut self, now_ms: u64) -> Result<Action, Error> {
        self.check_time(now_ms)?;
        if self.phase != Phase::PendingSwitch {
            return Err(Error::WrongPhase);
        }
        if let Some((ver, since)) = self.pending_retire.take() {
            self.retire(ver, since);
        }
        self.phase = Phase::OnNew;
        self.active = Some(self.staged_new);
        self.old = self.staged_old;
        self.switched_at = now_ms;
        self.streak = 0;
        self.old_gone = false;
        self.now = now_ms;
        Ok(Action::SwitchTo(self.staged_new))
    }

    /// 下次拉起（旧版本此刻不在运行）：与退后台同一条转移。
    pub fn next_launch(&mut self, now_ms: u64) -> Result<Action, Error> {
        self.old_went_background(now_ms)
    }

    /// 新版本的一次运行结束，这次活了 `ran_ms` 毫秒。不足 3 秒记一次连败，连续
    /// 两次即降级回旧版本（[`Action::SwitchTo`] 带旧版本号）；满 3 秒把连败清零。
    /// 降级时旧版本已被回收 = [`Error::RollbackTargetGone`]。
    pub fn new_exited(&mut self, ran_ms: u64, now_ms: u64) -> Result<Option<Action>, Error> {
        self.check_time(now_ms)?;
        if self.phase != Phase::OnNew {
            return Err(Error::WrongPhase);
        }
        if ran_ms >= CRASH_WINDOW_MS {
            self.streak = 0;
            self.now = now_ms;
            return Ok(None);
        }
        let streak = self.streak + 1;
        if streak < CRASH_STREAK_MAX {
            self.streak = streak;
            self.now = now_ms;
            return Ok(None);
        }
        if self.old_gone {
            return Err(Error::RollbackTargetGone);
        }
        // 连败的新版本就此不再现役：窗按它离开现役的这一刻起算，进退役队列。
        self.retire(self.staged_new, now_ms);
        self.phase = Phase::RolledBack;
        self.active = Some(self.old);
        self.streak = 0;
        self.now = now_ms;
        Ok(Some(Action::SwitchTo(self.old)))
    }

    /// 回收一个此刻可回收的非现役版本：[`Action::Reclaim`] 带版本号。任何阶段都先看
    /// 退役队列——窗已满的里头窗起点小的先收；队列里没有窗满的，再看 `OnNew` 里的回退
    /// 目标（窗满才放行）。还有在册而窗没满的回 [`Error::Retained`]；一个在册的都没有，
    /// `OnNew` 里回 [`Error::OldAlreadyReclaimed`]（回退目标早收过了），别的阶段回
    /// [`Error::WrongPhase`]。
    pub fn reclaim_old(&mut self, now_ms: u64) -> Result<Action, Error> {
        self.check_time(now_ms)?;
        let mut due: Option<(usize, u64)> = None;
        for i in 0..self.retired_len as usize {
            let (_, since) = self.retired[i];
            if now_ms.saturating_sub(since) >= RETENTION_MS
                && due.is_none_or(|(_, earliest)| since < earliest)
            {
                due = Some((i, since));
            }
        }
        if let Some((i, _)) = due {
            let (ver, _) = self.retired[i];
            self.retired_remove(i);
            self.now = now_ms;
            return Ok(Action::Reclaim(ver));
        }
        if self.phase == Phase::OnNew && !self.old_gone {
            if now_ms.saturating_sub(self.switched_at) < RETENTION_MS {
                return Err(Error::Retained);
            }
            self.old_gone = true;
            self.now = now_ms;
            return Ok(Action::Reclaim(self.old));
        }
        Err(if self.retired_len > 0 {
            Error::Retained
        } else if self.phase == Phase::OnNew {
            Error::OldAlreadyReclaimed
        } else {
            Error::WrongPhase
        })
    }

    /// 一个版本进退役队列。队满时挤掉窗起点最早的那条并计数。
    fn retire(&mut self, ver: u32, since: u64) {
        if self.retired_len as usize == RETIRED_CAP {
            let mut oldest = 0usize;
            for i in 1..RETIRED_CAP {
                if self.retired[i].1 < self.retired[oldest].1 {
                    oldest = i;
                }
            }
            self.retired_remove(oldest);
            self.evicted = self.evicted.saturating_add(1);
        }
        self.retired[self.retired_len as usize] = (ver, since);
        self.retired_len += 1;
    }

    /// 摘掉退役队列的第 `i` 条（后面的往前挪）。
    fn retired_remove(&mut self, i: usize) {
        let len = self.retired_len as usize;
        for k in i + 1..len {
            self.retired[k - 1] = self.retired[k];
        }
        self.retired[len - 1] = (0, 0);
        self.retired_len -= 1;
    }
}

impl Default for Stage {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: u64 = 60 * 60 * 1000;
    const T0: u64 = 1_000_000;

    /// 走到 OnNew：v1 现役、v2 整备完成、旧版本在 T0 退后台。
    fn on_new() -> Stage {
        let mut s = Stage::new();
        s.staged(1, 2, T0 - 10).unwrap();
        assert_eq!(s.old_went_background(T0), Ok(Action::SwitchTo(2)));
        s
    }

    #[test]
    fn foreground_stays_pending_and_emits_nothing() {
        let mut s = Stage::new();
        assert_eq!((s.phase(), s.active(), s.crash_streak()), (Phase::Idle, None, 0));
        s.staged(1, 2, T0).unwrap();
        assert_eq!((s.phase(), s.active()), (Phase::PendingSwitch, Some(1)));
        // 旧版本一直在前台：问多少次都没有动作，现役版本不变。
        for _ in 0..1000 {
            assert_eq!(s.old_foreground(), Ok(None));
        }
        assert_eq!((s.phase(), s.active()), (Phase::PendingSwitch, Some(1)));
    }

    #[test]
    fn leaving_foreground_or_next_launch_switches_once() {
        let mut s = Stage::new();
        s.staged(1, 2, T0).unwrap();
        assert_eq!(s.old_went_background(T0 + 5), Ok(Action::SwitchTo(2)));
        assert_eq!((s.phase(), s.active()), (Phase::OnNew, Some(2)));
        // 切过之后再报退后台/前台/整备同一套，都是阶段错，状态不动。
        assert_eq!(s.old_went_background(T0 + 6), Err(Error::WrongPhase));
        assert_eq!(s.old_foreground(), Err(Error::WrongPhase));
        assert_eq!(s.staged(1, 2, T0 + 7), Err(Error::WrongPhase), "旧版本号不再是现役版本");
        assert_eq!((s.phase(), s.active()), (Phase::OnNew, Some(2)));
        // 「下次拉起」是同一条转移。
        let mut n = Stage::new();
        n.staged(7, 8, T0).unwrap();
        assert_eq!(n.next_launch(T0), Ok(Action::SwitchTo(8)));
        assert_eq!(n.phase(), Phase::OnNew);
    }

    #[test]
    fn exactly_three_seconds_is_not_a_crash_streak() {
        let mut s = on_new();
        for _ in 0..10 {
            assert_eq!(s.new_exited(CRASH_WINDOW_MS, T0 + 1), Ok(None), "恰 3 秒不计连败");
            assert_eq!(s.crash_streak(), 0);
        }
        assert_eq!(s.new_exited(CRASH_WINDOW_MS + 1, T0 + 2), Ok(None));
        assert_eq!(s.phase(), Phase::OnNew);
    }

    #[test]
    fn two_fast_crashes_in_a_row_roll_back_but_a_survival_resets() {
        // 两次连败（都严格小于 3 秒）→ 降级回旧版本。
        let mut s = on_new();
        assert_eq!(s.new_exited(CRASH_WINDOW_MS - 1, T0 + 1), Ok(None));
        assert_eq!(s.crash_streak(), 1);
        assert_eq!(s.new_exited(0, T0 + 2), Ok(Some(Action::SwitchTo(1))));
        assert_eq!((s.phase(), s.active(), s.crash_streak()), (Phase::RolledBack, Some(1), 0));
        // 降级之后可以再整备别的版本（以现役的旧版本为 old）。
        assert_eq!(s.staged(2, 3, T0 + 3), Err(Error::WrongPhase));
        s.staged(1, 3, T0 + 3).unwrap();
        assert_eq!(s.phase(), Phase::PendingSwitch);
        assert_eq!(s.old_went_background(T0 + 4), Ok(Action::SwitchTo(3)));
        // 一次满 3 秒把连败清零：败、活、败 不降级。
        assert_eq!(s.new_exited(1, T0 + 5), Ok(None));
        assert_eq!(s.new_exited(CRASH_WINDOW_MS, T0 + 6), Ok(None));
        assert_eq!(s.crash_streak(), 0);
        assert_eq!(s.new_exited(1, T0 + 7), Ok(None));
        assert_eq!((s.crash_streak(), s.phase()), (1, Phase::OnNew));
        assert_eq!(s.new_exited(1, T0 + 8), Ok(Some(Action::SwitchTo(1))));
        assert_eq!(s.phase(), Phase::RolledBack);
    }

    #[test]
    fn old_version_cannot_be_reclaimed_inside_the_24_hour_window() {
        let mut s = on_new();
        assert_eq!(s.reclaim_old(T0), Err(Error::Retained), "刚切代");
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS - 1), Err(Error::Retained), "差 1 毫秒窗满");
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS), Ok(Action::Reclaim(1)), "窗满才可回收");
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS + 1), Err(Error::OldAlreadyReclaimed));
        // 保留窗内新版本连败照样降得回去。
        let mut s = on_new();
        let _ = s.reclaim_old(T0 + H).unwrap_err();
        assert_eq!(s.new_exited(0, T0 + H), Ok(None));
        assert_eq!(s.new_exited(0, T0 + H + 1), Ok(Some(Action::SwitchTo(1))));
    }

    #[test]
    fn rolling_back_onto_a_reclaimed_old_version_is_a_loud_error() {
        let mut s = on_new();
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS), Ok(Action::Reclaim(1)));
        assert_eq!(s.new_exited(0, T0 + RETENTION_MS + 1), Ok(None));
        let before = s;
        assert_eq!(s.new_exited(0, T0 + RETENTION_MS + 2), Err(Error::RollbackTargetGone));
        assert_eq!(s, before, "报错不动状态：仍是新版本现役，连败仍是 1（再崩一次还报同一个错）");
        assert_eq!((s.phase(), s.active()), (Phase::OnNew, Some(2)));
    }

    #[test]
    fn stale_events_bad_versions_and_time_going_backwards_are_refused() {
        let mut s = Stage::new();
        assert_eq!(s.old_went_background(T0), Err(Error::WrongPhase));
        assert_eq!(s.next_launch(T0), Err(Error::WrongPhase));
        assert_eq!(s.new_exited(0, T0), Err(Error::WrongPhase));
        assert_eq!(s.reclaim_old(T0), Err(Error::WrongPhase));
        assert_eq!(s.old_foreground(), Err(Error::WrongPhase));
        assert_eq!(s.staged(1, 1, T0), Err(Error::SameVersion));
        // 已有在途预装：再整备一个拒。
        s.staged(1, 2, T0).unwrap();
        let before = s;
        assert_eq!(s.staged(1, 3, T0 + 1), Err(Error::WrongPhase));
        assert_eq!(s, before);
        // 时间倒退：每条带时间的入口都拒，状态不动。
        assert_eq!(s.old_went_background(T0 - 1), Err(Error::TimeWentBackwards));
        assert_eq!(s, before);
        s.old_went_background(T0 + 10).unwrap();
        let before = s;
        assert_eq!(s.new_exited(1, T0 + 9), Err(Error::TimeWentBackwards));
        assert_eq!(s.reclaim_old(T0), Err(Error::TimeWentBackwards));
        assert_eq!(s, before);
        assert_eq!(s.crash_streak(), 0, "时间倒退的那次崩溃没记进连败");
        assert_eq!(Stage::new(), Stage::default());
    }

    #[test]
    fn pinned_values_and_the_action_face() {
        assert_eq!((CRASH_WINDOW_MS, CRASH_STREAK_MAX, RETENTION_MS), (3_000, 2, 86_400_000));
        // 动作面只有切代与回收：穷举 match 没有「杀退」臂——前台窗口在结构上杀不到。
        for a in [Action::SwitchTo(0), Action::Reclaim(u32::MAX)] {
            let name = match a {
                Action::SwitchTo(v) => {
                    let _ = v;
                    "switch"
                }
                Action::Reclaim(v) => {
                    let _ = v;
                    "reclaim"
                }
            };
            assert!(name == "switch" || name == "reclaim");
        }
    }

    #[test]
    fn random_event_sequences_match_reference_model() {
        // 独立参考模型：只按头注契约重算每一转移（含退役队列），且任何报错都必须保持 Stage 逐字段不变。
        let mut rng: u64 = 0x57A6_E202_6120_9001;
        let mut next = || -> u64 {
            rng = rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = rng;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        };
        const CAP: usize = 8;

        let mut hit_switch = 0usize;
        let mut hit_rollback = 0usize;
        let mut hit_reclaim = 0usize;
        let mut hit_retired_reclaim = 0usize;
        let mut hit_gone = 0usize;

        for _seed in 0..40u32 {
            let mut s = Stage::new();
            let mut phase = Phase::Idle;
            let mut active: Option<u32> = None;
            // OnNew 里的回退目标、在途预装的 old 实参、在途 / 现役的新版本。
            let mut old_v = 0u32;
            let mut staged_old_v = 0u32;
            let mut new_v = 0u32;
            let mut pending_retire: Option<(u32, u64)> = None;
            let mut retired: Vec<(u32, u64)> = Vec::new();
            let mut evicted = 0u32;
            let mut streak = 0u32;
            let mut switched_at = 0u64;
            let mut old_gone = false;
            let mut now = 0u64;
            // 版本号只增不减（真应用如此）——偶尔拿同一个号撞出 SameVersion。
            let mut next_ver = 10u32;

            fn retire(retired: &mut Vec<(u32, u64)>, evicted: &mut u32, v: u32, since: u64) {
                if retired.len() == CAP {
                    let oldest = (0..CAP).min_by_key(|&i| retired[i].1).expect("队非空");
                    retired.remove(oldest);
                    *evicted += 1;
                }
                retired.push((v, since));
            }

            for _step in 0..300usize {
                let before = s;
                let t = match next() % 7 {
                    0 => now.saturating_sub(1 + next() % 10), // 故意时间倒退
                    1 => now,
                    2 => now + RETENTION_MS - 1,
                    3 => now + RETENTION_MS,
                    _ => now + 1 + next() % 5_000,
                };
                match next() % 6 {
                    0 => {
                        let o = if next() % 3 != 0 { active.unwrap_or(1) } else { (next() % 5) as u32 };
                        next_ver += 1;
                        let n = if next() % 8 == 0 { o } else { next_ver };
                        let got = s.staged(o, n, t);
                        let want = if t < now {
                            Err(Error::TimeWentBackwards)
                        } else if o == n {
                            Err(Error::SameVersion)
                        } else if active.is_some_and(|a| a != o) || phase == Phase::PendingSwitch {
                            Err(Error::WrongPhase)
                        } else {
                            pending_retire =
                                if phase == Phase::OnNew && !old_gone { Some((old_v, switched_at)) } else { None };
                            active = Some(o);
                            staged_old_v = o;
                            new_v = n;
                            streak = 0;
                            now = t;
                            phase = Phase::PendingSwitch;
                            Ok(())
                        };
                        assert_eq!(got, want);
                        if want.is_err() {
                            assert_eq!(s, before, "staged 报错不得改状态");
                        }
                    }
                    1 => {
                        let got = s.old_foreground();
                        let want = if phase == Phase::PendingSwitch { Ok(None) } else { Err(Error::WrongPhase) };
                        assert_eq!(got, want);
                        assert_eq!(s, before, "old_foreground 绝不改状态");
                    }
                    2 | 3 => {
                        let got = if next() % 2 == 0 { s.old_went_background(t) } else { s.next_launch(t) };
                        let want = if t < now {
                            Err(Error::TimeWentBackwards)
                        } else if phase != Phase::PendingSwitch {
                            Err(Error::WrongPhase)
                        } else {
                            if let Some((v, since)) = pending_retire.take() {
                                retire(&mut retired, &mut evicted, v, since);
                            }
                            phase = Phase::OnNew;
                            active = Some(new_v);
                            old_v = staged_old_v;
                            switched_at = t;
                            streak = 0;
                            old_gone = false;
                            now = t;
                            hit_switch += 1;
                            Ok(Action::SwitchTo(new_v))
                        };
                        assert_eq!(got, want);
                        if want.is_err() {
                            assert_eq!(s, before, "切换报错不得改状态");
                        }
                    }
                    4 => {
                        let ran = match next() % 5 {
                            0 => 0,
                            1 => CRASH_WINDOW_MS - 1,
                            2 => CRASH_WINDOW_MS,
                            3 => CRASH_WINDOW_MS + 1,
                            _ => 10_000,
                        };
                        let got = s.new_exited(ran, t);
                        let want = if t < now {
                            Err(Error::TimeWentBackwards)
                        } else if phase != Phase::OnNew {
                            Err(Error::WrongPhase)
                        } else if ran >= CRASH_WINDOW_MS {
                            streak = 0;
                            now = t;
                            Ok(None)
                        } else if streak + 1 < CRASH_STREAK_MAX {
                            streak += 1;
                            now = t;
                            Ok(None)
                        } else if old_gone {
                            hit_gone += 1;
                            Err(Error::RollbackTargetGone)
                        } else {
                            retire(&mut retired, &mut evicted, new_v, t);
                            phase = Phase::RolledBack;
                            active = Some(old_v);
                            streak = 0;
                            now = t;
                            hit_rollback += 1;
                            Ok(Some(Action::SwitchTo(old_v)))
                        };
                        assert_eq!(got, want);
                        if want.is_err() {
                            assert_eq!(s, before, "new_exited 报错不得改状态");
                        }
                    }
                    _ => {
                        let got = s.reclaim_old(t);
                        let want = if t < now {
                            Err(Error::TimeWentBackwards)
                        } else {
                            let due = retired
                                .iter()
                                .enumerate()
                                .filter(|(_, (_, since))| t - since >= RETENTION_MS)
                                .min_by_key(|(_, (_, since))| *since)
                                .map(|(i, _)| i);
                            if let Some(i) = due {
                                let (v, _) = retired.remove(i);
                                now = t;
                                hit_retired_reclaim += 1;
                                Ok(Action::Reclaim(v))
                            } else if phase == Phase::OnNew && !old_gone {
                                if t - switched_at < RETENTION_MS {
                                    Err(Error::Retained)
                                } else {
                                    old_gone = true;
                                    now = t;
                                    hit_reclaim += 1;
                                    Ok(Action::Reclaim(old_v))
                                }
                            } else if !retired.is_empty() {
                                Err(Error::Retained)
                            } else if phase == Phase::OnNew {
                                Err(Error::OldAlreadyReclaimed)
                            } else {
                                Err(Error::WrongPhase)
                            }
                        };
                        assert_eq!(got, want);
                        if want.is_err() {
                            assert_eq!(s, before, "reclaim_old 报错不得改状态");
                        }
                    }
                }
                assert_eq!((s.phase(), s.active(), s.crash_streak()), (phase, active, streak));
                assert_eq!(
                    (s.retirements_pending(), s.evicted_retirements()),
                    (retired.len(), evicted),
                    "退役队列与模型不符"
                );
            }
        }
        assert!(hit_switch > 40 && hit_rollback > 5 && hit_reclaim > 5 && hit_retired_reclaim > 5 && hit_gone > 0);
    }

    /// 24 小时内连升十次：退役队列（8 条）装不下，窗起点最早的被挤掉并计数；之后按窗序
    /// 回收剩下的，最后一条都收完队列清空。
    #[test]
    fn a_full_retired_queue_evicts_the_earliest_window_and_counts_it() {
        assert_eq!(RETIRED_CAP, 8);
        let mut s = Stage::new();
        let mut t = T0;
        s.staged(1, 2, t).unwrap();
        assert_eq!(s.old_went_background(t).unwrap(), Action::SwitchTo(2));
        for old in 2..=10u32 {
            t += H;
            s.staged(old, old + 1, t).unwrap();
            assert_eq!(s.old_went_background(t).unwrap(), Action::SwitchTo(old + 1));
            // 循环里逐个顶替 v1..=v9：顶替到 v8 时队列满 8 条，再顶替 v9 时 v1（窗自 T0）被挤掉。
            assert_eq!(s.evicted_retirements(), u32::from(old.saturating_sub(9)));
        }
        assert_eq!((s.retirements_pending(), s.evicted_retirements()), (8, 1));
        assert_eq!(s.active(), Some(11));
        // 全部窗满：v2..=v9（窗自 T0+1H..T0+8H）按窗序回收，再收现役的回退目标 v10（窗自 T0+9H）。
        assert_eq!(s.reclaim_old(T0 + 9 * H + RETENTION_MS), Ok(Action::Reclaim(2)));
        let mut got = vec![2];
        while let Ok(Action::Reclaim(v)) = s.reclaim_old(T0 + 9 * H + RETENTION_MS) {
            got.push(v);
        }
        assert_eq!(got, (2..=10).collect::<Vec<u32>>(), "v1 已被挤掉，不再出现");
        assert_eq!(s.reclaim_old(T0 + 9 * H + RETENTION_MS), Err(Error::OldAlreadyReclaimed));
        assert_eq!(s.retirements_pending(), 0);
    }

    /// 24 小时内连升两次：v1 在 v3 上位那一刻起无引用，它自己的保留窗（自它不再
    /// 现役的 T0 起算）满了就必须回收得到——此前它被 v2 顶掉之后就再没人记得，
    /// 孤儿块永远收不回。
    #[test]
    fn a_version_displaced_by_two_quick_upgrades_is_reclaimed_when_its_own_window_ends() {
        let mut s = Stage::new();
        s.staged(1, 2, 0).unwrap();
        assert_eq!(s.old_went_background(T0), Ok(Action::SwitchTo(2)));
        // 2 小时后又整备 v3：v1 仍是 v2 的回退目标（切换那一刻才被顶替），窗从 T0 起算、没满；
        // 在途预装期间没有可回收的对象——阶段错（与整备前一样不许收）。
        s.staged(2, 3, T0 + 2 * H).unwrap();
        assert_eq!(s.reclaim_old(T0 + 2 * H), Err(Error::WrongPhase));
        assert_eq!(s.old_went_background(T0 + 3 * H), Ok(Action::SwitchTo(3)));
        // v3 上位：回退目标换成 v2（窗从 T0+3H 起算）；v1 被顶替成无引用，
        // 它的窗仍按它自己不再现役的时刻（T0）算——不因被顶替而延长或作废。
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS - 1), Err(Error::Retained));
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS), Ok(Action::Reclaim(1)));
        assert_eq!(
            s.reclaim_old(T0 + RETENTION_MS),
            Err(Error::Retained),
            "v2 的窗到 T0+3H+24h 才满"
        );
        assert_eq!(s.reclaim_old(T0 + 3 * H + RETENTION_MS), Ok(Action::Reclaim(2)));
        assert_eq!(s.reclaim_old(T0 + 3 * H + RETENTION_MS), Err(Error::OldAlreadyReclaimed));
        assert_eq!((s.phase(), s.active()), (Phase::OnNew, Some(3)), "回收不改现役与阶段");
    }

    /// 新版本连败降级之后同样无引用：窗按它不再现役的时刻（降级那一刻）起算，
    /// 窗满回收得到；此前 `RolledBack` 阶段的 `reclaim_old` 一律回阶段错。
    #[test]
    fn a_failed_new_version_is_reclaimed_after_its_window_following_rollback() {
        let mut s = Stage::new();
        s.staged(1, 2, 0).unwrap();
        assert_eq!(s.old_went_background(T0), Ok(Action::SwitchTo(2)));
        assert_eq!(s.new_exited(0, T0 + 1), Ok(None));
        assert_eq!(s.new_exited(0, T0 + 2), Ok(Some(Action::SwitchTo(1))));
        assert_eq!(s.phase(), Phase::RolledBack);
        assert_eq!(s.reclaim_old(T0 + 2 + RETENTION_MS - 1), Err(Error::Retained));
        assert_eq!(s.reclaim_old(T0 + 2 + RETENTION_MS), Ok(Action::Reclaim(2)));
        assert_eq!(s.reclaim_old(T0 + 30 * H), Err(Error::WrongPhase), "没有别的可回收的了");
        assert_eq!((s.phase(), s.active()), (Phase::RolledBack, Some(1)));
    }

    /// 连环快升（几小时一版）：每个被顶替的版本各按自己的窗先后回收，窗最小的先收。
    #[test]
    fn a_chain_of_quick_upgrades_reclaims_each_displaced_version_in_window_order() {
        let mut s = Stage::new();
        let mut t = T0;
        s.staged(1, 2, t).unwrap();
        assert_eq!(s.old_went_background(t).unwrap(), Action::SwitchTo(2));
        for (old, new) in [(2, 3), (3, 4), (4, 5)] {
            t += 2 * H;
            s.staged(old, new, t).unwrap();
            assert_eq!(s.old_went_background(t).unwrap(), Action::SwitchTo(new));
        }
        // 现役 v5；回退目标 v4（窗自 T0+6H）；被顶替的 v1 / v2 / v3（窗分别自 T0 / T0+2H / T0+4H）。
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS - 1), Err(Error::Retained));
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS), Ok(Action::Reclaim(1)));
        assert_eq!(s.reclaim_old(T0 + RETENTION_MS), Err(Error::Retained));
        assert_eq!(s.reclaim_old(T0 + 2 * H + RETENTION_MS), Ok(Action::Reclaim(2)));
        assert_eq!(s.reclaim_old(T0 + 4 * H + RETENTION_MS), Ok(Action::Reclaim(3)));
        assert_eq!(s.reclaim_old(T0 + 6 * H + RETENTION_MS), Ok(Action::Reclaim(4)));
        assert_eq!(s.reclaim_old(T0 + 7 * H + RETENTION_MS), Err(Error::OldAlreadyReclaimed));
        assert_eq!(s.evicted_retirements(), 0);
    }
}
