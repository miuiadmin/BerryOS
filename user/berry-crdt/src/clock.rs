//! Lamport 逻辑时钟。

/// Lamport 逻辑时钟：库不读钟，但时间戳要满足因果——一笔操作的时间戳大于发起副本
/// 当时见过的所有时间戳。本地每发一笔操作先取一枚（[`Self::tick`]）；本地操作落库、
/// 收到别处的操作或状态之后并入见过的戳（[`Self::see`]）。
///
/// 各副本照这个规矩取的戳，在同一副本内严格递增，可以直接当「每副本已见序号」用。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Clock {
    now: u64,
}

impl Clock {
    /// 从 0 起。
    pub fn new() -> Self {
        Self { now: 0 }
    }

    /// 取下一枚时间戳：见过的最大戳加一。
    pub fn tick(&mut self) -> u64 {
        self.now += 1;
        self.now
    }

    /// 并入一枚见过或收到的戳（只增不减）。
    pub fn see(&mut self, ts: u64) {
        self.now = self.now.max(ts);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_start_at_one_and_increase() {
        let mut c = Clock::new();
        assert_eq!((c.tick(), c.tick(), c.tick()), (1, 2, 3));
    }

    #[test]
    fn see_only_raises() {
        let mut c = Clock::new();
        c.see(7);
        assert_eq!(c.tick(), 8, "见过的最大戳加一");
        c.see(3);
        assert_eq!(c.tick(), 9, "并进更小的戳不回落");
    }

    #[test]
    fn two_clocks_agree_after_exchange() {
        let mut a = Clock::new();
        let mut b = Clock::new();
        let x = a.tick();
        let y = b.tick();
        assert_eq!((x, y), (1, 1), "没交换过：两边的第一笔戳相同");
        b.see(x);
        let z = b.tick();
        assert!(z > x, "见过对方之后的戳大于对方的");
        a.see(z);
        assert!(a.tick() > z);
    }
}
