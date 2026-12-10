//! 盲操启闭手势核：两枚音量键同时按住满 3 秒，触发一次切换（首次开机向导里盲启读屏）。
//!
//! 事件带调用方给的时间——按下、松开与报时；本模块不读时钟、不碰输入设备。
//!
//! 一段「双键同按」从两枚都按下的那一刻起算，到任一枚松开为止，每段至多触发一次：
//! 满 3 秒之后继续按着不再触发；松开一枚再按住是新的一段。判满 3 秒要有人报时——
//! 两枚都按着的时候，调用方在到期时刻送一个 [`Event::Tick`]。

/// 两枚音量键同按要满的时间：3 秒（纳秒）。
pub const HOLD_NS: u64 = 3_000_000_000;

const UP: u8 = 1 << 0;
const DOWN: u8 = 1 << 1;
const BOTH: u8 = UP | DOWN;

/// 一枚音量键。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// 音量加。
    Up,
    /// 音量减。
    Down,
}

impl Key {
    const fn bit(self) -> u8 {
        match self {
            Key::Up => UP,
            Key::Down => DOWN,
        }
    }
}

/// 送进识别器的事件。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// 按下一枚键。
    Down(Key),
    /// 松开一枚键。
    Up(Key),
    /// 报时：什么都没变，只是时间到了这一刻。
    Tick,
}

/// 识别器的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Gesture {
    /// 此刻按着的键。
    held: u8,
    /// 两枚都按着、还没满 3 秒也没触发过：这一段从哪一刻起算。
    window: Option<u64>,
}

impl Gesture {
    /// 新的识别器：两枚键都没按着。
    pub const fn new() -> Self {
        Gesture { held: 0, window: None }
    }

    /// 送一个在 `now_ns` 这一刻发生的事件，回这一下有没有让手势完成（要切换一次）。
    ///
    /// 时间应当只往前走。倒着走的时间不会让手势成，也不改识别器的状态。
    pub fn on_event(&mut self, now_ns: u64, event: Event) -> bool {
        // 先看时间：这一事件到来时两枚还都按着、已经满 3 秒，就算成——哪怕事件就是松手。
        if let Some(since) = self.window {
            if now_ns.saturating_sub(since) >= HOLD_NS {
                self.window = None;
                return true;
            }
        }
        match event {
            Event::Down(key) => {
                // 已经按着的键再来一次按下（输入管线的自动重复）不算：不重新起算。
                if self.held & key.bit() == 0 {
                    self.held |= key.bit();
                    if self.held == BOTH {
                        self.window = Some(now_ns);
                    }
                }
            }
            Event::Up(key) => {
                // 任一枚松开，这一段就作废。没按着的键松开是无事发生。
                self.held &= !key.bit();
                self.window = None;
            }
            Event::Tick => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 期望值写死秒与「3 秒」：不引用 HOLD_NS。
    const SECOND: u64 = 1_000_000_000;
    const HOLD: u64 = 3 * SECOND;

    // 两枚都按住：第一枚在 first 按下、第二枚在 second 按下。这两下都不该触发。
    fn hold_both(g: &mut Gesture, first: u64, second: u64) {
        assert!(!g.on_event(first, Event::Down(Key::Up)));
        assert!(!g.on_event(second, Event::Down(Key::Down)));
    }

    fn tick(g: &mut Gesture, at: u64) -> bool {
        g.on_event(at, Event::Tick)
    }

    #[test]
    fn holding_both_for_three_seconds_toggles_exactly_once() {
        let mut g = Gesture::new();
        hold_both(&mut g, 0, 400_000_000);
        assert!(!tick(&mut g, 2 * SECOND));
        assert!(!tick(&mut g, 400_000_000 + HOLD - 1));
        assert!(tick(&mut g, 400_000_000 + HOLD), "两枚都按着满 3 秒：从第二枚按下的那一刻起算");
        // 继续按着：再久也不再触发，重复的按下也不触发。
        assert!(!tick(&mut g, 400_000_000 + HOLD));
        assert!(!tick(&mut g, 2 * HOLD));
        assert!(!tick(&mut g, 1_000_000 * HOLD));
        assert!(!g.on_event(1_000_000 * HOLD, Event::Down(Key::Up)));
        assert!(!g.on_event(1_000_000 * HOLD, Event::Down(Key::Down)));
        assert!(!g.on_event(1_000_000 * HOLD + 5, Event::Up(Key::Up)));
        assert!(!g.on_event(1_000_000 * HOLD + 6, Event::Up(Key::Down)));
        assert!(!tick(&mut g, 1_000_000 * HOLD + 7));
    }

    #[test]
    fn one_nanosecond_short_is_not_enough() {
        let mut g = Gesture::new();
        hold_both(&mut g, 5 * SECOND, 5 * SECOND);
        assert!(!tick(&mut g, 5 * SECOND + HOLD - 1), "差 1 纳秒");
        assert!(tick(&mut g, 5 * SECOND + HOLD), "恰满 3 秒");
        assert!(!tick(&mut g, 5 * SECOND + HOLD + 1));
    }

    #[test]
    fn letting_go_of_either_key_before_three_seconds_cancels() {
        for key in [Key::Up, Key::Down] {
            let mut g = Gesture::new();
            hold_both(&mut g, 0, 0);
            assert!(!g.on_event(HOLD - 1, Event::Up(key)), "差 1 纳秒放开一枚：不成");
            assert!(!tick(&mut g, HOLD));
            assert!(!tick(&mut g, 100 * SECOND), "另一枚一直按着也不成");
            // 那一枚重新按住是新的一段，从头再数 3 秒。
            assert!(!g.on_event(100 * SECOND, Event::Down(key)));
            assert!(!tick(&mut g, 100 * SECOND + HOLD - 1));
            assert!(tick(&mut g, 100 * SECOND + HOLD));
        }
        // 松手这件事本身只看两枚是不是同时按着，与哪一枚先按无关。
        let mut g = Gesture::new();
        assert!(!g.on_event(0, Event::Down(Key::Down)));
        assert!(!g.on_event(SECOND, Event::Down(Key::Up)));
        assert!(!g.on_event(3 * SECOND, Event::Up(Key::Up)), "两枚同按只有 2 秒");
        assert!(!tick(&mut g, 100 * SECOND));
    }

    #[test]
    fn one_key_alone_never_toggles() {
        for key in [Key::Up, Key::Down] {
            let mut g = Gesture::new();
            assert!(!g.on_event(0, Event::Down(key)));
            assert!(!tick(&mut g, HOLD - 1));
            assert!(!tick(&mut g, HOLD));
            assert!(!tick(&mut g, 100 * SECOND));
            assert!(!g.on_event(100 * SECOND, Event::Up(key)));
            assert!(!tick(&mut g, 200 * SECOND));
        }
        // 两枚轮流按、从不同时：音量加在偶数秒的头半秒按着，音量减在奇数秒的头半秒按着。
        let mut g = Gesture::new();
        for second in 0..12u64 {
            let (key, other) = if second % 2 == 0 { (Key::Up, Key::Down) } else { (Key::Down, Key::Up) };
            assert!(!g.on_event(second * SECOND, Event::Down(key)));
            assert!(!tick(&mut g, second * SECOND));
            assert!(!g.on_event(second * SECOND + SECOND / 2, Event::Up(key)));
            assert!(!g.on_event(second * SECOND + SECOND / 2, Event::Up(other)), "没按着的那一枚放开");
            assert!(!tick(&mut g, second * SECOND + SECOND / 2));
        }
        assert!(!tick(&mut g, 12 * SECOND));
    }

    #[test]
    fn the_three_seconds_start_when_the_second_key_goes_down() {
        let mut g = Gesture::new();
        hold_both(&mut g, 0, 2 * SECOND);
        assert!(!tick(&mut g, HOLD), "第一枚按满 3 秒不够");
        assert!(tick(&mut g, 2 * SECOND + HOLD));
        // 反过来先按音量减也一样。
        let mut g = Gesture::new();
        assert!(!g.on_event(SECOND, Event::Down(Key::Down)));
        assert!(!g.on_event(4 * SECOND, Event::Down(Key::Up)));
        assert!(!tick(&mut g, 4 * SECOND + HOLD - 1));
        assert!(tick(&mut g, 4 * SECOND + HOLD));
    }

    #[test]
    fn a_repeated_press_does_not_restart_the_three_seconds() {
        let mut g = Gesture::new();
        hold_both(&mut g, 0, 0);
        // 输入管线的自动重复：两枚每秒各再来一次按下事件。
        for second in 1..3u64 {
            assert!(!g.on_event(second * SECOND, Event::Down(Key::Up)));
            assert!(!g.on_event(second * SECOND + 1, Event::Down(Key::Down)));
        }
        assert!(tick(&mut g, HOLD), "起算点没被重复的按下挪走");
    }

    #[test]
    fn a_new_hold_after_letting_go_toggles_again() {
        let mut g = Gesture::new();
        hold_both(&mut g, 0, 0);
        assert!(tick(&mut g, HOLD));
        // 松开一枚再按住：新的一段，再满 3 秒再切换一次。
        assert!(!g.on_event(4 * SECOND, Event::Up(Key::Down)));
        assert!(!g.on_event(5 * SECOND, Event::Down(Key::Down)));
        assert!(!tick(&mut g, 5 * SECOND + HOLD - 1));
        assert!(tick(&mut g, 5 * SECOND + HOLD));
        // 新的一段没满就松：不切换；再按住要重新数。
        assert!(!g.on_event(10 * SECOND, Event::Up(Key::Up)));
        assert!(!g.on_event(11 * SECOND, Event::Down(Key::Up)));
        assert!(!g.on_event(11 * SECOND + HOLD - 1, Event::Up(Key::Up)));
        assert!(!tick(&mut g, 100 * SECOND));
        assert!(!g.on_event(101 * SECOND, Event::Down(Key::Up)));
        assert!(!tick(&mut g, 101 * SECOND + HOLD - 1));
        assert!(tick(&mut g, 101 * SECOND + HOLD));
        // 两枚都松开重来也一样。
        assert!(!g.on_event(120 * SECOND, Event::Up(Key::Up)));
        assert!(!g.on_event(121 * SECOND, Event::Up(Key::Down)));
        hold_both(&mut g, 122 * SECOND, 122 * SECOND);
        assert!(tick(&mut g, 122 * SECOND + HOLD));
    }

    #[test]
    fn a_release_arriving_after_the_deadline_still_counts() {
        // 没人报时：松手的事件在满 3 秒之后才来——两枚按满了，这一下就是切换。
        let mut g = Gesture::new();
        hold_both(&mut g, 0, 0);
        assert!(g.on_event(5 * SECOND, Event::Up(Key::Down)));
        assert!(!g.on_event(5 * SECOND, Event::Up(Key::Up)));
        // 恰在满 3 秒的那一刻松手也算成。
        let mut g = Gesture::new();
        hold_both(&mut g, 0, 0);
        assert!(g.on_event(HOLD, Event::Up(Key::Up)));
        // 差 1 纳秒松手就不算，之后也不再补。
        let mut g = Gesture::new();
        hold_both(&mut g, 0, 0);
        assert!(!g.on_event(HOLD - 1, Event::Up(Key::Up)));
        assert!(!tick(&mut g, HOLD));
        assert!(!tick(&mut g, 100 * HOLD));
    }

    #[test]
    fn time_going_backwards_or_reaching_the_ends_never_breaks_it() {
        let mut g = Gesture::new();
        hold_both(&mut g, 10 * SECOND, 10 * SECOND);
        // 时间倒着走的事件：不触发，也不把这一段弄坏。
        assert!(!tick(&mut g, 0));
        assert!(!tick(&mut g, 10 * SECOND + HOLD - 1));
        assert!(!g.on_event(9 * SECOND, Event::Down(Key::Up)));
        assert!(!g.on_event(1, Event::Down(Key::Down)));
        assert!(tick(&mut g, 10 * SECOND + HOLD));
        // 时间的两头：从 0 起算、报到 u64 的尽头；贴着尽头起算的到不了 3 秒。
        let mut g = Gesture::new();
        hold_both(&mut g, 0, 0);
        assert!(tick(&mut g, u64::MAX));
        let mut g = Gesture::new();
        hold_both(&mut g, u64::MAX - SECOND, u64::MAX - SECOND);
        assert!(!tick(&mut g, u64::MAX));
        assert!(!g.on_event(u64::MAX, Event::Down(Key::Up)));
        assert!(!g.on_event(u64::MAX, Event::Up(Key::Down)));
    }

    #[test]
    fn events_for_a_key_that_is_not_down_change_nothing() {
        // 没按着的键松开：不碍后面的事。
        let mut g = Gesture::new();
        assert!(!g.on_event(0, Event::Down(Key::Up)));
        assert!(!g.on_event(SECOND, Event::Up(Key::Down)));
        assert!(!g.on_event(2 * SECOND, Event::Down(Key::Down)));
        assert!(!tick(&mut g, HOLD), "两枚同按是从 2 秒起算的");
        assert!(tick(&mut g, 2 * SECOND + HOLD));
        // 两枚都没按时怎么报时、怎么松开都不触发。
        let mut g = Gesture::new();
        assert!(!tick(&mut g, 0));
        assert!(!g.on_event(HOLD, Event::Up(Key::Up)));
        assert!(!tick(&mut g, 100 * HOLD));
        assert!(!g.on_event(100 * HOLD, Event::Up(Key::Down)));
        assert!(!tick(&mut g, 1_000 * HOLD));
    }

    #[test]
    fn every_schedule_on_a_one_second_grid_toggles_exactly_when_both_were_held_for_three_seconds() {
        // 音量加在 a 秒按下、r_up 秒松开；音量减在 b 秒按下、r_down 秒松开。每一秒里先按下、
        // 再松开、最后报时，共 10 秒。期望不看识别器：两枚同按的一段从 max(a, b) 起到先松的
        // 那一枚为止，这一段满 3 秒就切换恰一次，否则零次。
        let (mut schedules, mut toggles) = (0, 0);
        for a in 0..=6u64 {
            for b in 0..=6u64 {
                for r_up in a..=9 {
                    for r_down in b..=9 {
                        let mut g = Gesture::new();
                        let mut fired = 0;
                        for s in 0..=9u64 {
                            let at = s * SECOND;
                            if a == s {
                                g.on_event(at, Event::Down(Key::Up));
                            }
                            if b == s {
                                g.on_event(at, Event::Down(Key::Down));
                            }
                            if r_up == s {
                                fired += u32::from(g.on_event(at, Event::Up(Key::Up)));
                            }
                            if r_down == s {
                                fired += u32::from(g.on_event(at, Event::Up(Key::Down)));
                            }
                            fired += u32::from(tick(&mut g, at));
                        }
                        assert_eq!(fired, u32::from(a.max(b) + 3 <= r_up.min(r_down)), "a={a} b={b} r_up={r_up} r_down={r_down}");
                        schedules += 1;
                        toggles += fired;
                    }
                }
            }
        }
        // 尾数照那一句条件手数：两枚同按从第 m 秒起算的排法有 2m + 1 种（m = 0 是 1 种），每一种里
        // 两次松手都落在 m + 3 到 9 之间才成——(7 − m) 的平方种。
        assert_eq!((schedules, toggles), (49 * 49, 532));
    }
}
