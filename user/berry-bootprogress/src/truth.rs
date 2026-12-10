//! 真值纯函数：事件序列 → 千分率真值（契约 §7、design-algo-v2 §2 的 R1 与 R5）。
//!
//! 真值只由事件改写（R1）：时间不是输入，投递者不自带数值，数值由剖面查表算出。四类事件里真值只认
//! 三类——里程碑（阶段完成）、真实量（段内 `done/total`）、终态；失败只管状态机，不进这里。
//!
//! 规则逐条（每条在测试里有一个反例）：
//! - **里程碑**：`truth = max(旧真值, cum[i])`，游标 `next = i + 1`；`i < next` 的是重放或迟到，
//!   幂等 no-op（R11），不计拒收；**末格（DESKTOP）以里程碑类别到达 → 拒收**——1000 只由终态置（R5）。
//! - **真实量**：只接受当前段（表序 == `next`）且 `total > 0`、`done ≤ total`；映射取线性
//!   `cum[i−1] + W_i × done / total`（design-algo-v2 §4.2：不在真值上化妆），不记整段完成——段的终点
//!   仍由里程碑钉住；`total == 0`、`done > total`、非当前段（重放的旧段、乱序的未来段）、末格
//!   一律拒收并计数。
//! - **终态**：只对 DESKTOP 有效，置 1000；别的阶段号带终态类别 → 拒收。终态之后到达的任何事件都是
//!   no-op（契约 §4.3 甲12：首帧之后迟到的里程碑只记账）。
//! - **越界阶段号**（含 0）→ 拒收并计数（与内核环的「丢弃并计数」是两道独立的门）。
//! - 真值永不回退；终态之前最大 999（末格之前的累计值由 [`crate::profile::Profile::validate`] 钉在
//!   ≤ 999）。
//!
//! 时刻 `t_ms` 随事件带着但不参与真值：内核把装载器五条转录在 KERNEL_ENTRY 之后，时刻倒着走，真值
//! 对它们是 no-op（`i < next`），不该因时刻倒退被计成拒收。时刻给整形者（dwell、慢段旗）用。

use crate::profile::{Profile, PERMILLE_MAX};
use crate::stage::{BootStage, DESKTOP, STAGE_COUNT};

/// 事件类别。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum EventKind {
    /// 里程碑：阶段完成（布尔）。
    Milestone,
    /// 真实量：段内 `done/total`（字节计数、已装字形数……）。
    Quantity { done: u64, total: u64 },
    /// 终态：桌面首帧已呈现；只对 [`DESKTOP`] 有效。
    Terminal,
}

/// 一条开机事件：阶段号、时刻（毫秒）、类别与实参。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BootEvent {
    /// 阶段号（词表的号，不是表序）。
    pub stage: u32,
    /// 时刻（毫秒；开机以来的单调钟）。
    pub t_ms: u64,
    /// 类别。
    pub kind: EventKind,
}

impl BootEvent {
    /// 里程碑事件的简写。
    #[inline]
    pub const fn milestone(stage: u32, t_ms: u64) -> Self {
        Self { stage, t_ms, kind: EventKind::Milestone }
    }

    /// 真实量事件的简写。
    #[inline]
    pub const fn quantity(stage: u32, t_ms: u64, done: u64, total: u64) -> Self {
        Self { stage, t_ms, kind: EventKind::Quantity { done, total } }
    }

    /// 终态事件的简写。
    #[inline]
    pub const fn terminal(t_ms: u64) -> Self {
        Self { stage: DESKTOP, t_ms, kind: EventKind::Terminal }
    }
}

/// 拒收理由（诊断面；真值层对拒收只做「不改真值、计数」）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reject {
    /// 阶段号不在词表里（含 0）。
    UnknownStage,
    /// 末格以里程碑类别到达（1000 只由终态置）。
    LastStageMilestone,
    /// 终态类别带了非 DESKTOP 的阶段号。
    TerminalForOtherStage,
    /// 真实量的 `total == 0`。
    ZeroTotal,
    /// 真实量的 `done > total`。
    DoneOverTotal,
    /// 真实量落在末格（末格没有真实量）。
    LastStageQuantity,
    /// 真实量不是当前段（重放的旧段或乱序的未来段）。
    NotCurrentStage,
}

/// 一条事件的裁决。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// 改写了真值或游标（含不改值的 `done == 0`）。
    Accepted,
    /// 幂等 no-op：重放/迟到的里程碑、终态之后到达的任何事件。不计拒收。
    NoOp,
    /// 拒收并计数。
    Rejected(Reject),
}

/// 真值跟踪器：持有剖面与游标，一条一条吃事件。零分配、`Copy`，可放在调用方的静态区或结构体里。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Truth<'p> {
    profile: &'p Profile,
    cum: [u16; STAGE_COUNT],
    value: u16,
    /// 当前段的表序（下一个待完成的阶段）；等于 `STAGE_COUNT` 表示末格里程碑已到（只差终态）。
    next: u8,
    /// 最近一次被接受的阶段（表序）；`STAGE_COUNT` 表示还没有。
    current: u8,
    rejected: u32,
    terminal: bool,
    last_t_ms: u64,
}

impl<'p> Truth<'p> {
    /// 冷启动：真值 0、游标在第 0 格、Running（design-algo-v2 §2：构造即 Running）。
    pub const fn new(profile: &'p Profile) -> Self {
        Self {
            profile,
            cum: profile.cumulative(),
            value: 0,
            next: 0,
            current: STAGE_COUNT as u8,
            rejected: 0,
            terminal: false,
            last_t_ms: 0,
        }
    }

    /// 当前真值（‰）。
    #[inline]
    pub const fn value(&self) -> u16 {
        self.value
    }

    /// 当前段（下一个待完成的阶段）；`None` = 末格里程碑已到，只差终态。
    #[inline]
    pub fn current_stage(&self) -> Option<BootStage> {
        BootStage::from_index(self.next as usize)
    }

    /// 最近一次被接受的阶段；`None` = 还没有。
    #[inline]
    pub fn last_accepted_stage(&self) -> Option<BootStage> {
        BootStage::from_index(self.current as usize)
    }

    /// 拒收计数（诊断行用）。
    #[inline]
    pub const fn rejected(&self) -> u32 {
        self.rejected
    }

    /// 终态已到（真值 1000）。
    #[inline]
    pub const fn is_terminal(&self) -> bool {
        self.terminal
    }

    /// 最近一条被接受事件的时刻。
    #[inline]
    pub const fn last_event_ms(&self) -> u64 {
        self.last_t_ms
    }

    /// 剖面。
    #[inline]
    pub const fn profile(&self) -> &'p Profile {
        self.profile
    }

    /// 吃一条事件。
    pub fn push(&mut self, ev: BootEvent) -> Verdict {
        // 终态之后到达的任何事件只记账（甲12）。
        if self.terminal {
            return Verdict::NoOp;
        }
        let Some(stage) = BootStage::from_id(ev.stage) else {
            self.rejected += 1;
            return Verdict::Rejected(Reject::UnknownStage);
        };
        let i = stage.index();
        match ev.kind {
            EventKind::Milestone => {
                if stage.is_terminal() {
                    self.rejected += 1;
                    return Verdict::Rejected(Reject::LastStageMilestone);
                }
                if i < self.next as usize {
                    return Verdict::NoOp;
                }
                // 带来新信息：真值只升不降，游标越过被跳过的格。
                let target = self.cum[i];
                if target > self.value {
                    self.value = target;
                }
                self.next = (i + 1) as u8;
                self.current = i as u8;
            }
            EventKind::Quantity { done, total } => {
                if total == 0 {
                    self.rejected += 1;
                    return Verdict::Rejected(Reject::ZeroTotal);
                }
                if done > total {
                    self.rejected += 1;
                    return Verdict::Rejected(Reject::DoneOverTotal);
                }
                if stage.is_terminal() {
                    self.rejected += 1;
                    return Verdict::Rejected(Reject::LastStageQuantity);
                }
                if i != self.next as usize {
                    self.rejected += 1;
                    return Verdict::Rejected(Reject::NotCurrentStage);
                }
                // 线性映射：段起点 + 段权重 × done / total；u128 乘法防 done 接近 u64 上限时溢出。
                let base = if i == 0 { 0u16 } else { self.cum[i - 1] };
                let weight = u128::from(self.profile.stages[i].weight);
                let add = (weight * u128::from(done) / u128::from(total)) as u16;
                let target = base.saturating_add(add).min(PERMILLE_MAX);
                if target > self.value {
                    self.value = target;
                }
                self.current = i as u8;
            }
            EventKind::Terminal => {
                if ev.stage != DESKTOP {
                    self.rejected += 1;
                    return Verdict::Rejected(Reject::TerminalForOtherStage);
                }
                self.value = PERMILLE_MAX;
                self.terminal = true;
                self.current = i as u8;
            }
        }
        self.last_t_ms = ev.t_ms;
        Verdict::Accepted
    }
}

/// 纯函数形：整段事件序列一次折成真值（‰）。增量消费用 [`Truth::push`]。
pub fn truth(profile: &Profile, events: &[BootEvent]) -> u16 {
    let mut t = Truth::new(profile);
    for ev in events {
        t.push(*ev);
    }
    t.value()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{PROFILE_KTEST_HVF, PROFILE_PROD_HVF};
    use crate::stage::{
        KERNEL_FB, KERNEL_MM, KERNEL_ROOTFS, LAUNCH_ROUTE, LOADER_DISPLAY, LOADER_INITRD, LOADER_KERNEL, LOADER_LOAD,
    };

    /// 全部非终态里程碑按表序走一遍（不含终态）。
    fn all_non_terminal_milestones(profile: &Profile) -> (Truth<'_>, u16) {
        let mut t = Truth::new(profile);
        for s in crate::stage::BOOT_STAGES {
            if !s.is_terminal() {
                assert_eq!(t.push(BootEvent::milestone(s.id(), s.index() as u64 * 10)), Verdict::Accepted);
            }
        }
        let v = t.value();
        (t, v)
    }

    #[test]
    fn truth_starts_at_zero_and_milestones_follow_the_table() {
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        assert_eq!(t.value(), 0);
        assert_eq!(t.rejected(), 0);
        assert!(!t.is_terminal());
        let cum = PROFILE_PROD_HVF.cumulative();
        for (i, s) in crate::stage::BOOT_STAGES.iter().enumerate() {
            if s.is_terminal() {
                break;
            }
            assert_eq!(t.push(BootEvent::milestone(s.id(), i as u64)), Verdict::Accepted, "{}", s.name());
            assert_eq!(t.value(), cum[i], "{}", s.name());
        }
        // 终态之前最大 999：末格之前的累计值 ≤ 999，而且从没到过 1000。
        assert!(t.value() <= 999);
        assert_eq!(t.value(), cum[STAGE_COUNT - 2]);
        assert_eq!(t.current_stage(), Some(BootStage::from_id(DESKTOP).unwrap()));
    }

    #[test]
    fn only_terminal_sets_1000() {
        for p in [&PROFILE_PROD_HVF, &PROFILE_KTEST_HVF] {
            let (mut t, before) = all_non_terminal_milestones(p);
            assert!(before <= 999, "{} 末格里程碑之前到不了 1000", p.name);
            assert_eq!(t.push(BootEvent::terminal(9999)), Verdict::Accepted);
            assert_eq!(t.value(), 1000);
            assert!(t.is_terminal());
            // 终态之后任何事件都是 no-op，真值钉在 1000，不计拒收。
            let r = t.rejected();
            assert_eq!(t.push(BootEvent::milestone(LOADER_KERNEL, 1)), Verdict::NoOp);
            assert_eq!(t.push(BootEvent::quantity(LOADER_KERNEL, 1, 1, 2)), Verdict::NoOp);
            assert_eq!(t.push(BootEvent::terminal(2)), Verdict::NoOp);
            assert_eq!(t.push(BootEvent { stage: 99, t_ms: 3, kind: EventKind::Milestone }), Verdict::NoOp);
            assert_eq!(t.value(), 1000);
            assert_eq!(t.rejected(), r);
        }
    }

    #[test]
    fn reject_milestone_for_last_stage() {
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        assert_eq!(t.push(BootEvent::milestone(DESKTOP, 1)), Verdict::Rejected(Reject::LastStageMilestone));
        assert_eq!(t.value(), 0);
        assert_eq!(t.rejected(), 1);
        // 先走到末格之前，再来一次末格里程碑：仍拒收，真值停在 LAUNCH_ROUTE 的累计值。
        let (_, before) = all_non_terminal_milestones(&PROFILE_PROD_HVF);
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        for s in crate::stage::BOOT_STAGES {
            if !s.is_terminal() {
                t.push(BootEvent::milestone(s.id(), 0));
            }
        }
        assert_eq!(t.push(BootEvent::milestone(DESKTOP, 1)), Verdict::Rejected(Reject::LastStageMilestone));
        assert_eq!(t.value(), before);
        assert!(before < 1000);
        assert!(!t.is_terminal());
    }

    #[test]
    fn reject_terminal_for_other_stage() {
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        assert_eq!(
            t.push(BootEvent { stage: LAUNCH_ROUTE, t_ms: 1, kind: EventKind::Terminal }),
            Verdict::Rejected(Reject::TerminalForOtherStage)
        );
        assert_eq!(
            t.push(BootEvent { stage: LOADER_DISPLAY, t_ms: 1, kind: EventKind::Terminal }),
            Verdict::Rejected(Reject::TerminalForOtherStage)
        );
        // 越界号带终态类别：先撞词表门（UnknownStage）。
        assert_eq!(
            t.push(BootEvent { stage: 29, t_ms: 1, kind: EventKind::Terminal }),
            Verdict::Rejected(Reject::UnknownStage)
        );
        assert_eq!(t.value(), 0);
        assert!(!t.is_terminal());
        assert_eq!(t.rejected(), 3);
    }

    #[test]
    fn reject_unknown_stage_including_zero() {
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        for bad in [0u32, 6, 9, 16, 19, 29, u32::MAX] {
            assert_eq!(t.push(BootEvent::milestone(bad, 1)), Verdict::Rejected(Reject::UnknownStage));
            assert_eq!(t.push(BootEvent::quantity(bad, 1, 1, 1)), Verdict::Rejected(Reject::UnknownStage));
            assert_eq!(t.push(BootEvent { stage: bad, t_ms: 1, kind: EventKind::Terminal }), Verdict::Rejected(Reject::UnknownStage));
        }
        assert_eq!(t.value(), 0);
        assert_eq!(t.rejected(), 21);
        assert_eq!(t.current_stage(), Some(BootStage::from_id(LOADER_DISPLAY).unwrap()));
    }

    #[test]
    fn reject_zero_total_and_done_over_total() {
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        assert_eq!(t.push(BootEvent::quantity(LOADER_DISPLAY, 1, 0, 0)), Verdict::Rejected(Reject::ZeroTotal));
        assert_eq!(t.push(BootEvent::quantity(LOADER_DISPLAY, 1, 5, 0)), Verdict::Rejected(Reject::ZeroTotal));
        assert_eq!(t.push(BootEvent::quantity(LOADER_DISPLAY, 1, 2, 1)), Verdict::Rejected(Reject::DoneOverTotal));
        assert_eq!(t.push(BootEvent::quantity(LOADER_DISPLAY, 1, u64::MAX, 1)), Verdict::Rejected(Reject::DoneOverTotal));
        assert_eq!(t.value(), 0);
        assert_eq!(t.rejected(), 4);
        assert_eq!(t.current_stage(), Some(BootStage::from_id(LOADER_DISPLAY).unwrap()));
    }

    #[test]
    fn reject_quantity_outside_current_stage() {
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        // 未来段（乱序）。
        assert_eq!(t.push(BootEvent::quantity(KERNEL_ROOTFS, 1, 1, 2)), Verdict::Rejected(Reject::NotCurrentStage));
        // 走过一段之后，重放的旧段。
        assert_eq!(t.push(BootEvent::milestone(LOADER_DISPLAY, 1)), Verdict::Accepted);
        assert_eq!(t.push(BootEvent::quantity(LOADER_DISPLAY, 2, 1, 2)), Verdict::Rejected(Reject::NotCurrentStage));
        // 末格没有真实量。
        for s in crate::stage::BOOT_STAGES {
            if !s.is_terminal() {
                t.push(BootEvent::milestone(s.id(), 3));
            }
        }
        let before = t.value();
        assert_eq!(t.push(BootEvent::quantity(DESKTOP, 4, 1, 2)), Verdict::Rejected(Reject::LastStageQuantity));
        assert_eq!(t.value(), before);
        assert_eq!(t.rejected(), 3);
    }

    #[test]
    fn quantity_maps_linearly_inside_the_current_segment_only() {
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        let cum = PROFILE_PROD_HVF.cumulative();
        // 第 0 段 LOADER_DISPLAY：done/total 线性，但到不了段终点以外的值（本条的四个样本恰为 0、满、满、不动）。
        assert_eq!(t.push(BootEvent::quantity(LOADER_DISPLAY, 1, 0, 4)), Verdict::Accepted);
        assert_eq!(t.value(), 0);
        assert_eq!(t.push(BootEvent::quantity(LOADER_DISPLAY, 2, 4, 4)), Verdict::Accepted);
        assert_eq!(t.value(), cum[0]);
        // 段终点不等于段完成：游标不动，重复的真实量不改值。
        assert_eq!(t.current_stage(), Some(BootStage::from_id(LOADER_DISPLAY).unwrap()));
        assert_eq!(t.push(BootEvent::quantity(LOADER_DISPLAY, 3, 4, 4)), Verdict::Accepted);
        assert_eq!(t.value(), cum[0]);
        // 第 3 段 LOADER_INITRD：半程 = cum[2] + 权重的一半。
        t.push(BootEvent::milestone(LOADER_DISPLAY, 4));
        t.push(BootEvent::milestone(2, 4));
        t.push(BootEvent::milestone(LOADER_KERNEL, 4));
        assert_eq!(t.current_stage(), Some(BootStage::from_id(LOADER_INITRD).unwrap()));
        let half = cum[2] + (PROFILE_PROD_HVF.stages[3].weight as u16) / 2;
        assert_eq!(t.push(BootEvent::quantity(LOADER_INITRD, 5, 5, 10)), Verdict::Accepted);
        assert_eq!(t.value(), half);
        // 真值不回退：更小的 done 不改值。
        assert_eq!(t.push(BootEvent::quantity(LOADER_INITRD, 6, 1, 10)), Verdict::Accepted);
        assert_eq!(t.value(), half);
        // 大数不溢出：done/total 接近 u64 上限（w × (N−1) 在 u64 里已溢出，u128 乘法算得 w−1）。
        let w = PROFILE_PROD_HVF.stages[3].weight;
        assert!(w >= 2, "本条断言依赖该格权重不小于 2");
        assert_eq!(t.push(BootEvent::quantity(LOADER_INITRD, 7, u64::MAX - 1, u64::MAX)), Verdict::Accepted);
        assert_eq!(t.value(), cum[2] + w - 1);
    }

    #[test]
    fn replayed_and_late_milestones_are_noops_not_rejections() {
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        assert_eq!(t.push(BootEvent::milestone(KERNEL_MM, 100)), Verdict::Accepted);
        let v = t.value();
        assert_eq!(v, PROFILE_PROD_HVF.cumulative()[6]);
        // 迟到/重放：表序小于游标的里程碑（含内核在 KERNEL_ENTRY 之后转录的五条装载器记录）。
        for id in [1u32, 2, 3, 4, 5, 10] {
            assert_eq!(t.push(BootEvent::milestone(id, 50)), Verdict::NoOp, "号 {id}");
        }
        assert_eq!(t.push(BootEvent::milestone(KERNEL_MM, 101)), Verdict::NoOp);
        assert_eq!(t.value(), v);
        assert_eq!(t.rejected(), 0);
        assert_eq!(t.current_stage(), Some(BootStage::from_id(KERNEL_FB).unwrap()));
        assert_eq!(t.last_event_ms(), 100, "no-op 不更新时刻");
    }

    #[test]
    fn truth_folds_a_sequence_and_matches_incremental() {
        let events = [
            BootEvent::quantity(LOADER_KERNEL, 1, 1, 2),
            BootEvent::milestone(1, 1),
            BootEvent::milestone(2, 2),
            BootEvent::milestone(LOADER_KERNEL, 3),
            BootEvent::quantity(LOADER_INITRD, 4, 3, 4),
            BootEvent::milestone(LOADER_INITRD, 5),
            BootEvent::milestone(LOADER_LOAD, 6),
            BootEvent::milestone(10, 7),
            BootEvent::milestone(1, 3),
            BootEvent::milestone(DESKTOP, 8),
            BootEvent::quantity(11, 9, 1, 0),
            BootEvent { stage: 99, t_ms: 10, kind: EventKind::Milestone },
            BootEvent::terminal(11),
        ];
        let mut t = Truth::new(&PROFILE_PROD_HVF);
        let mut max_seen = 0;
        for ev in events {
            t.push(ev);
            assert!(t.value() >= max_seen, "真值永不回退");
            max_seen = t.value();
        }
        assert_eq!(t.value(), 1000);
        assert_eq!(t.rejected(), 4);
        assert_eq!(truth(&PROFILE_PROD_HVF, &events), 1000);
        assert_eq!(truth(&PROFILE_PROD_HVF, &events[..events.len() - 1]), PROFILE_PROD_HVF.cumulative()[5]);
        assert_eq!(truth(&PROFILE_PROD_HVF, &[]), 0);
    }

    #[test]
    fn ktest_form_counts_the_selftest_slot_prod_form_does_not() {
        let ktest = BootStage::from_id(crate::stage::KTEST_SELFTEST).unwrap();
        let mut t = Truth::new(&PROFILE_KTEST_HVF);
        for s in &crate::stage::BOOT_STAGES[..ktest.index()] {
            t.push(BootEvent::milestone(s.id(), 0));
        }
        let before = t.value();
        t.push(BootEvent::milestone(ktest.id(), 1));
        assert!(t.value() > before, "自检形里自检格推进真值");
        let mut p = Truth::new(&PROFILE_PROD_HVF);
        for s in &crate::stage::BOOT_STAGES[..ktest.index()] {
            p.push(BootEvent::milestone(s.id(), 0));
        }
        let before_p = p.value();
        assert_eq!(p.push(BootEvent::milestone(ktest.id(), 1)), Verdict::Accepted);
        assert_eq!(p.value(), before_p, "生产形里自检格权重为零，真值不动、游标照走");
        assert_eq!(p.current_stage(), Some(BootStage::from_id(14).unwrap()));
    }
}
