//! berry-shrink——确定性缩减的纯函数核（verif 总体设计 §三 条款 2「一键最小化复现」：
//! `.agents/plans/verif/design.md`）。靶场猎获一个故障之后，要把触发的随机种子与日程缩到最小，才能当
//! 回归用例固化下来。这一刀立缩的那一半：拿一份日程与「这份日程复不复现」的判定，交出仍触发的最小
//! 子日程。
//!
//! 对日程条目类型泛型（`T: Clone`），不预设事件格式——四路破坏流的事件词表归等 owner 的那一条。
//! 判定由调用方注入：它只做判定、不碰设备；调用次数有帽，到帽就停、如实报「没缩完」。
//!
//! 「最小」是一阶最小：结果仍触发故障，再删掉其中任何一条就不再触发。判定可以不单调（多一条事件
//! 反而不触发），这里不假设单调性。
//!
//! 家族形态照 berry-crdt：`no_std` 放开 `alloc`，零 unsafe、零依赖、零 IO。host 测试经 justfile
//! test-host 显式行跑。
//!
//! ## 怎么缩
//!
//! - 先问一次原日程触不触发；不触发就原样退回，只调了这一次。
//! - 触发就从宽度为日程长度一半的窗口起，自左向右一段一段试着删（段与段不重叠）：删了还触发就留下
//!   删后的，从同一处接着试；不触发就挪到下一段。一整轮试完把宽度减半，直到宽度是一。
//! - 宽度是一之后再试，直到有一整轮一条都没删掉——那一轮里每一条都刚被单独试过「删了就不触发」，
//!   结果才是一阶最小。判定不单调时这一步省不得。
//! - 每一步留着的日程都是原日程的子序列、都触发故障；调用到帽就带着它停。
//!
//! 同样的输入必得同样的结果、同样的调用序列。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

extern crate alloc;

use alloc::vec::Vec;

/// 缩减停在哪一步。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// 结果是一份最小子日程：它仍触发故障，再删掉任何一条就不再触发。
    Minimal,
    /// 原日程本身就不触发故障：原样退回，判定只调了一次。
    NotTriggered,
    /// 判定的调用次数到了帽，停在半路。退回的日程仍然触发故障，但不保证最小。
    Capped,
}

/// 缩减的结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report<T> {
    /// 缩出来的子日程（原日程不触发时是原样；到帽时是停下的那一份）。
    pub schedule: Vec<T>,
    /// 停在哪一步。
    pub status: Status,
    /// 判定一共调了几次，至多等于帽。
    pub calls: usize,
    /// 一共删掉了几条。
    pub removed: usize,
}

impl<T> Report<T> {
    /// 结果里还剩几条。
    pub fn len(&self) -> usize {
        self.schedule.len()
    }

    /// 结果里一条也没有。
    pub fn is_empty(&self) -> bool {
        self.schedule.is_empty()
    }
}

/// `part` 是不是 `whole` 的子序列：只看相对次序，不要求连续。
pub fn is_subsequence<T: PartialEq>(part: &[T], whole: &[T]) -> bool {
    let mut rest = whole;
    for item in part {
        match rest.iter().position(|x| x == item) {
            Some(i) => rest = &rest[i + 1..],
            None => return false,
        }
    }
    true
}

enum Verdict {
    Fails,
    Passes,
    OutOfBudget,
}

/// 问判定的人：攒候选日程、数调用次数、到帽就不问。
struct Asker<'a, T> {
    fails: &'a mut dyn FnMut(&[T]) -> bool,
    budget: usize,
    calls: usize,
    scratch: Vec<T>,
}

impl<'a, T: Clone> Asker<'a, T> {
    /// `cur` 删掉 `[start, start + width)` 之后还触不触发。
    fn without(&mut self, cur: &[T], start: usize, width: usize) -> Verdict {
        if self.calls >= self.budget {
            return Verdict::OutOfBudget;
        }
        let Self { fails, scratch, .. } = self;
        scratch.clear();
        scratch.extend_from_slice(&cur[..start]);
        scratch.extend_from_slice(&cur[start + width..]);
        self.calls += 1;
        if fails(scratch) {
            Verdict::Fails
        } else {
            Verdict::Passes
        }
    }
}

/// 把 `schedule` 缩到仍触发的最小子日程。`fails` 是调用方注入的复现判定（`true` 是触发）；`budget`
/// 是它至多被调几次。过程是确定的：同样的输入必得同样的结果、同样的调用序列。
pub fn shrink<T: Clone>(schedule: &[T], budget: usize, fails: &mut dyn FnMut(&[T]) -> bool) -> Report<T> {
    if budget == 0 {
        return Report { schedule: schedule.to_vec(), status: Status::Capped, calls: 0, removed: 0 };
    }
    let mut asker = Asker { fails, budget, calls: 0, scratch: Vec::new() };
    // 先问原日程
    asker.scratch.extend_from_slice(schedule);
    asker.calls += 1;
    let Asker { fails, scratch, .. } = &mut asker;
    let triggered = fails(scratch);
    if !triggered {
        return Report { schedule: schedule.to_vec(), status: Status::NotTriggered, calls: asker.calls, removed: 0 };
    }
    let mut cur = schedule.to_vec();
    let mut removed = 0usize;
    let mut width = (cur.len() / 2).max(1);
    loop {
        let mut start = 0usize;
        let mut deleted = 0usize;
        while start + width <= cur.len() {
            match asker.without(&cur, start, width) {
                Verdict::OutOfBudget => {
                    return Report { schedule: cur, status: Status::Capped, calls: asker.calls, removed };
                }
                Verdict::Fails => {
                    cur.drain(start..start + width);
                    removed += width;
                    deleted += width;
                }
                Verdict::Passes => start += width,
            }
        }
        if width == 1 {
            if deleted == 0 {
                break;
            }
        } else {
            width = (width / 2).max(1);
        }
    }
    Report { schedule: cur, status: Status::Minimal, calls: asker.calls, removed }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::format;
    use std::vec;
    use std::vec::Vec;

    /// 跑一遍缩减，顺便记下判定见过的每一份候选日程。
    fn run(s: &[u32], budget: usize, mut f: impl FnMut(&[u32]) -> bool) -> (Report<u32>, Vec<Vec<u32>>) {
        let mut seen = Vec::new();
        let mut probe = |x: &[u32]| {
            seen.push(x.to_vec());
            f(x)
        };
        (shrink(s, budget, &mut probe), seen)
    }

    /// 「这几条一条不少才触发」的判定。
    fn needs(all: &'static [u32]) -> impl FnMut(&[u32]) -> bool + Copy {
        move |s: &[u32]| all.iter().all(|a| s.contains(a))
    }

    fn count_is(s: &[u32], item: u32) -> usize {
        s.iter().filter(|x| **x == item).count()
    }

    /// 一阶最小：结果触发，再删任何一条就不触发。
    fn assert_minimal(r: &Report<u32>, f: &mut impl FnMut(&[u32]) -> bool) {
        assert_eq!(r.status, Status::Minimal, "{r:?}");
        assert!(f(&r.schedule), "结果仍触发：{:?}", r.schedule);
        for i in 0..r.schedule.len() {
            let mut less = r.schedule.clone();
            less.remove(i);
            assert!(!f(&less), "再删下标 {i} 那一条就不该触发：{:?} → {less:?}", r.schedule);
        }
    }

    #[test]
    fn a_schedule_that_never_triggers_comes_back_untouched() {
        let (r, seen) = run(&[1, 2, 3], 100, |_| false);
        assert_eq!(r, Report { schedule: vec![1, 2, 3], status: Status::NotTriggered, calls: 1, removed: 0 });
        assert_eq!(seen, vec![vec![1, 2, 3]], "只问了原日程一次");
        assert_eq!((r.len(), r.is_empty()), (3, false));
    }

    #[test]
    fn the_only_needed_event_survives() {
        let (r, seen) = run(&[10, 20, 30, 40], 100, needs(&[30]));
        assert_eq!(r, Report { schedule: vec![30], status: Status::Minimal, calls: 6, removed: 3 });
        // 候选的次序是定的：原日程、删前半、删后半、宽度一：删 30、删 40、不动点那一轮再删 30
        assert_eq!(seen, vec![vec![10, 20, 30, 40], vec![30, 40], vec![], vec![40], vec![30], vec![]]);
        assert!(is_subsequence(&r.schedule, &[10, 20, 30, 40]));
    }

    #[test]
    fn windows_do_not_overlap_and_their_width_halves_each_round() {
        // 八条里只有 4 要留。宽度四：删前半不触发删除；删后半仍触发，留下 [1, 2, 3, 4]，从同一处再问已到尾。
        // 宽度二：删 [1, 2] 仍触发，留下 [3, 4]；同一处再问删 [3, 4] 不触发。宽度一：删 3 仍触发，留下 [4]；
        // 再跑一轮：删 4 不触发——不动点。段与段不重叠、宽度逐轮减半、删过之后从同一处接着问，都在这份序列里
        let (r, seen) = run(&[1, 2, 3, 4, 5, 6, 7, 8], 100, needs(&[4]));
        assert_eq!(r, Report { schedule: vec![4], status: Status::Minimal, calls: 8, removed: 7 });
        assert_eq!(
            seen,
            vec![
                vec![1, 2, 3, 4, 5, 6, 7, 8],
                vec![5, 6, 7, 8],
                vec![1, 2, 3, 4],
                vec![3, 4],
                vec![],
                vec![4],
                vec![],
                vec![],
            ]
        );
    }

    #[test]
    fn several_needed_events_survive_in_their_original_order() {
        let (r, _) = run(&[0, 1, 2, 3, 4, 5, 6, 7, 8], 500, needs(&[1, 3]));
        assert_eq!(r.schedule, vec![1, 3]);
        assert_eq!((r.status, r.removed), (Status::Minimal, 7));
        assert!(is_subsequence(&r.schedule, &[0, 1, 2, 3, 4, 5, 6, 7, 8]));
        // 同一条要出现两次：重复的条目也留得下
        let (r, _) = run(&[7, 1, 7, 2, 7, 3], 500, |s| count_is(s, 7) >= 2);
        assert_eq!(r.schedule, vec![7, 7]);
        assert_minimal(&r, &mut |s| count_is(s, 7) >= 2);
        // 次序也算：a 在 b 前面才触发
        let (r, _) = run(&[3, 9, 4, 8, 9, 2, 4], 500, |s| {
            let a = s.iter().position(|x| *x == 9);
            let b = s.iter().rposition(|x| *x == 4);
            matches!((a, b), (Some(a), Some(b)) if a < b)
        });
        assert_eq!(r.schedule, vec![9, 4]);
        assert_minimal(&r, &mut |s| {
            let a = s.iter().position(|x| *x == 9);
            let b = s.iter().rposition(|x| *x == 4);
            matches!((a, b), (Some(a), Some(b)) if a < b)
        });
    }

    #[test]
    fn a_non_monotone_predicate_still_ends_up_minimal() {
        // 三条恰好触发，两条不触发、四条也不触发
        // 三条 1 加两条 0：0 删得掉，1 删不掉
        let f = |s: &[u32]| count_is(s, 1) == 3;
        let (r, _) = run(&[1, 1, 1, 0, 0], 500, f);
        assert_eq!(r.schedule, vec![1, 1, 1]);
        assert_minimal(&r, &mut |s| count_is(s, 1) == 3);
        // 两条或三条触发，一条不触发、四条也不触发：留两条
        // 三条 1 触发：再删一条 1 变两条还是触发，所以 1 只留两条
        let f = |s: &[u32]| matches!(count_is(s, 1), 2 | 3);
        let (r, _) = run(&[0, 1, 0, 1, 1, 0], 500, f);
        assert_eq!(r.schedule, vec![1, 1]);
        assert_minimal(&r, &mut |s| matches!(count_is(s, 1), 2 | 3));
    }

    #[test]
    fn empty_and_single_event_schedules_do_not_misreport() {
        let (r, seen) = run(&[], 100, |_| false);
        assert_eq!((r.status, r.calls, r.schedule.as_slice()), (Status::NotTriggered, 1, &[][..]));
        assert_eq!(seen, vec![vec![]]);
        let (r, _) = run(&[], 100, |_| true);
        assert_eq!((r.status, r.calls, r.is_empty()), (Status::Minimal, 1, true), "空日程自己就触发：最小就是空");
        // 只有一条、删了就不触发：那一条就是最小
        let (r, seen) = run(&[5], 100, |s| !s.is_empty());
        assert_eq!(r, Report { schedule: vec![5], status: Status::Minimal, calls: 2, removed: 0 });
        assert_eq!(seen, vec![vec![5], vec![]]);
        // 只有一条、删了还触发（判定在空日程上也触发）：留不下东西
        let (r, _) = run(&[5], 100, |_| true);
        assert_eq!(r, Report { schedule: vec![], status: Status::Minimal, calls: 2, removed: 1 });
    }

    #[test]
    fn the_call_cap_stops_the_search_and_keeps_a_failing_schedule() {
        let orig = [10u32, 20, 30, 40];
        let f = needs(&[30]);
        // 帽是零：一次都不问，原样退回
        let (r, seen) = run(&orig, 0, f);
        assert_eq!(r, Report { schedule: orig.to_vec(), status: Status::Capped, calls: 0, removed: 0 });
        assert!(seen.is_empty());
        // 帽是一：只问了原日程
        let (r, _) = run(&orig, 1, f);
        assert_eq!(r, Report { schedule: orig.to_vec(), status: Status::Capped, calls: 1, removed: 0 });
        // 帽是三：问到「删后半不触发」就停，手里是仍触发的 [30, 40]
        let (r, _) = run(&orig, 3, f);
        assert_eq!(r, Report { schedule: vec![30, 40], status: Status::Capped, calls: 3, removed: 2 });
        // 帽是五：刚删掉 40、还没跑到不动点那一轮——手里的 [30] 已经最小，但没确认，照实报没缩完
        let (r, _) = run(&orig, 5, f);
        assert_eq!(r, Report { schedule: vec![30], status: Status::Capped, calls: 5, removed: 3 });
        let (r, _) = run(&orig, 6, f);
        assert_eq!(r, Report { schedule: vec![30], status: Status::Minimal, calls: 6, removed: 3 });
        // 任意帽下：调用次数不过帽，停下的日程仍然触发
        let long: Vec<u32> = (0..64).collect();
        let g = |s: &[u32]| s.len() >= 5;
        let (full, _) = run(&long, 10_000, g);
        assert_eq!((full.schedule.len(), full.status), (5, Status::Minimal));
        let mut confirmed = 0;
        for budget in 0..=full.calls {
            let (r, _) = run(&long, budget, g);
            assert!(r.calls <= budget, "帽 {budget}：调了 {}", r.calls);
            assert!(is_subsequence(&r.schedule, &long));
            assert!(g(&r.schedule), "帽 {budget}：停下的日程仍触发");
            assert!(r.schedule.len() >= 5, "帽 {budget}：缩过头就不再触发了");
            // 帽恰好够用才确认最小；差一次就不确认——手里哪怕只剩五条，没跑完不动点那一轮就不算
            if budget == full.calls {
                assert_eq!(r, full);
                confirmed += 1;
            } else {
                assert_eq!(r.status, Status::Capped, "帽 {budget}：{r:?}");
            }
        }
        assert_eq!(confirmed, 1);
        // 帽很大也不会多问：调用次数以缩完那一次为限
        let (r, _) = run(&long, 10_000, g);
        assert_eq!(r.calls, full.calls);
    }

    #[test]
    fn the_search_is_deterministic() {
        let long: Vec<u32> = (0..40).map(|i| i % 7).collect();
        let f = |s: &[u32]| count_is(s, 3) >= 2 && s.contains(&5);
        let (a, seen_a) = run(&long, 10_000, f);
        let (b, seen_b) = run(&long, 10_000, f);
        assert_eq!(a, b);
        assert_eq!(seen_a, seen_b, "两次的调用序列逐份相同");
        assert_minimal(&a, &mut |s| count_is(s, 3) >= 2 && s.contains(&5));
        // 对条目类型泛型：字符串也缩得
        let words = ["tap", "rotate", "tap", "kill", "swipe", "kill", "tap", "balloon"];
        let g = |s: &[&str]| s.iter().filter(|w| **w == "kill").count() >= 1 && s.contains(&"balloon");
        let mut probe = |s: &[&str]| g(s);
        let r = shrink(&words, 1000, &mut probe);
        assert_eq!(r.schedule, vec!["kill", "balloon"]);
        assert_eq!(r.status, Status::Minimal);
        let unit: [(); 3] = [(); 3];
        let mut always = |_: &[()]| true;
        assert_eq!(shrink(&unit, 100, &mut always).schedule, vec![]);
    }

    #[test]
    fn a_subsequence_keeps_the_order_but_need_not_be_contiguous() {
        assert!(is_subsequence::<u32>(&[], &[]));
        assert!(is_subsequence(&[], &[1]));
        assert!(is_subsequence(&[1, 2, 3], &[1, 2, 3]));
        assert!(is_subsequence(&[1, 3], &[1, 2, 3]));
        assert!(is_subsequence(&[3], &[1, 2, 3]));
        assert!(!is_subsequence(&[1, 2, 3], &[1, 3]));
        assert!(!is_subsequence(&[3, 1], &[1, 2, 3]), "次序反了不算");
        assert!(!is_subsequence(&[1, 1], &[1]));
        assert!(is_subsequence(&[1, 1], &[1, 1, 2]));
        assert!(!is_subsequence(&[1, 1], &[2, 1]));
        let _ = format!("{:?}", Status::Minimal);
        let r = Report { schedule: vec![1u32], status: Status::Capped, calls: 3, removed: 0 };
        assert_eq!((r.len(), r.is_empty()), (1, false));
    }
}
