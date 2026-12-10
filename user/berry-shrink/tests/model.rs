//! 对拍模型：定种子的随机日程配随机判定，逐个核「结果是原日程的子序列、仍触发、再删任何一条就不触发」，
//! 以及任意帽下调用次数不过帽、停下的日程仍触发。判定的写法独立于被测的缩减算法。
mod common;

use berry_shrink::{Status, is_subsequence, shrink};

use common::Rng;

fn count(s: &[u32], v: u32) -> usize {
    s.iter().filter(|x| **x == v).count()
}

/// 一族判定：族号与四个参数都是定种子抽的。判定是纯方法，可以反复调用。
#[derive(Clone, Copy, Debug)]
struct Pred {
    family: u64,
    params: [u64; 4],
}

impl Pred {
    fn draw(rng: &mut Rng) -> Self {
        Pred { family: rng.below(4), params: [rng.below(6), rng.below(6), rng.below(6), rng.below(6)] }
    }

    fn triggers(&self, s: &[u32]) -> bool {
        match self.family {
            // 这几个值一个不少才触发
            0 => {
                let k = 1 + self.params[0] % 3;
                let vals = [self.params[1] as u32, self.params[2] as u32, self.params[3] as u32];
                vals[..k as usize].iter().all(|v| s.contains(v))
            }
            // 某个值出现 lo 到 hi 次才触发（不单调）
            1 => {
                let v = (self.params[0] % 6) as u32;
                let (a, b) = (self.params[1] % 4, 1 + self.params[2] % 5);
                let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                (lo..=hi).contains(&(count(s, v) as u64))
            }
            // a 在 b 前面才触发
            2 => {
                let (a, b) = (self.params[0] as u32, self.params[1] as u32);
                let i = s.iter().position(|x| *x == a);
                let j = s.iter().rposition(|x| *x == b);
                matches!((i, j), (Some(i), Some(j)) if i < j)
            }
            // 偶数够多、奇数又不能太多（不单调）
            _ => {
                let (t, u) = (self.params[0] % 5, self.params[1] % 6);
                let even = s.iter().filter(|x| *x % 2 == 0).count();
                even >= t as usize && s.len() - even <= u as usize
            }
        }
    }
}

#[test]
fn random_schedules_shrink_to_a_1_minimal_subsequence() {
    const BUDGET: usize = 10_000;
    let (mut minimal, mut untouched, mut calls_max) = (0usize, 0usize, 0usize);
    for seed in 0..120u64 {
        let mut rng = Rng::new(seed.wrapping_mul(7919) + 1);
        let n = rng.below(26) as usize;
        let sched: Vec<u32> = (0..n).map(|_| rng.below(6) as u32).collect();
        let p = Pred::draw(&mut rng);
        let mut probe = |s: &[u32]| p.triggers(s);
        let r = shrink(&sched, BUDGET, &mut probe);
        assert!(r.calls <= BUDGET, "种子 {seed}");
        calls_max = calls_max.max(r.calls);
        assert!(is_subsequence(&r.schedule, &sched), "种子 {seed}（族 {}）：结果是原日程的子序列", p.family);
        assert_eq!(r.removed + r.schedule.len(), sched.len(), "种子 {seed}：删掉的加留下的等于原来的");
        match r.status {
            Status::NotTriggered => {
                untouched += 1;
                assert!(!p.triggers(&sched), "种子 {seed}：说不触发就得真不触发");
                assert_eq!((r.schedule.as_slice(), r.calls), (sched.as_slice(), 1));
            }
            Status::Minimal => {
                minimal += 1;
                assert!(p.triggers(&r.schedule), "种子 {seed}（族 {}）：{sched:?} 缩出来的 {:?} 仍触发", p.family, r.schedule);
                for i in 0..r.schedule.len() {
                    let mut less = r.schedule.clone();
                    less.remove(i);
                    assert!(!p.triggers(&less), "种子 {seed}（族 {}）：{:?} 再删下标 {i} 那一条 {:?} 不该触发", p.family, r.schedule, less);
                }
            }
            Status::Capped => panic!("种子 {seed}：帽给得足够大，不该到帽（调了 {} 次）", r.calls),
        }
        // 同样的输入必得同样的结果
        let mut again = |s: &[u32]| p.triggers(s);
        assert_eq!(shrink(&sched, BUDGET, &mut again), r, "种子 {seed}：再跑一遍结果相同");
    }
    assert!(minimal > 40 && untouched > 10, "两种结局都出现过才有代表性：缩了 {minimal}、没触发 {untouched}");
    assert!(calls_max < 400, "日程最长 25 条，缩完至多几百次判定：实测 {calls_max}");
}

#[test]
fn under_any_cap_the_search_stops_within_budget_with_a_failing_schedule() {
    let (mut checked, mut stopped_early) = (0usize, 0usize);
    for seed in 0..60u64 {
        let mut rng = Rng::new(seed.wrapping_mul(104_729) + 7);
        let n = 12 + rng.below(20) as usize;
        let sched: Vec<u32> = (0..n).map(|_| rng.below(4) as u32).collect();
        let p = Pred::draw(&mut rng);
        if !p.triggers(&sched) {
            continue;
        }
        let mut full_probe = |s: &[u32]| p.triggers(s);
        let full = shrink(&sched, 10_000, &mut full_probe);
        assert_eq!(full.status, Status::Minimal);
        for budget in 0..=full.calls {
            let mut probe = |s: &[u32]| p.triggers(s);
            let r = shrink(&sched, budget, &mut probe);
            checked += 1;
            assert!(r.calls <= budget, "种子 {seed} 帽 {budget}：调了 {}", r.calls);
            assert!(is_subsequence(&r.schedule, &sched));
            if r.calls > 0 {
                assert!(p.triggers(&r.schedule), "种子 {seed} 帽 {budget}：停下的 {:?} 仍触发", r.schedule);
            }
            if budget == full.calls {
                assert_eq!(r, full, "帽恰好够用：缩完");
            } else {
                stopped_early += 1;
                assert_eq!(r.status, Status::Capped, "种子 {seed} 帽 {budget}");
                assert!(r.schedule.len() >= full.schedule.len(), "帽越小停得越早、手里剩得越多");
            }
        }
    }
    assert!(checked > 100 && stopped_early > 100, "每个帽都核过：{checked} 次、其中提前停的 {stopped_early} 次");
}
