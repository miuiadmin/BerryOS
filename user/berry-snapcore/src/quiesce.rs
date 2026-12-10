//! 静默握手状态机（backup-sync 契约一条款 1 首刀）——`backupd` 打快照前的
//! 协作序。
//!
//! 协作序（时间与事件由调用方给，库不读钟、不碰 BerryFS 与 am 的冻结机制）：
//!
//! 1. **静止前置**：后台已冻结应用保持静止是 am 侧给的前置事实。事实不
//!    成立 → [`Reject::BackgroundNotQuiescent`]：不发通知、不打点（一致性
//!    快照的前提都不在，保守拒）。
//! 2. **前台面**：恰一个前台应用 → 下发检查点通知，限时
//!    [`CHECKPOINT_LIMIT_NS`]（50ms）等刷空确认；没有前台应用 → 跳过通知
//!    直接打点；多于一个 → 违反「唯一前台」，[`Reject::MultipleForeground`]
//!    loud 拒。
//! 3. **限时之内**：确认**到达**或**到时**之后才发 `CREATE_RO_SNAPSHOT(gen_id)`
//!    意图并转入后台遍历。恰 50ms 仍在限内，再多 1 纳秒即超时。
//! 4. **超时**：到时未确认只如实暴露超时（[`Phase::TimedOut`]），**不打点**——
//!    「超时后要不要照样打点」的取舍契约未写，状态机不替调用方定；调用方
//!    若决定照样打点，由它自己发那个意图。
//!
//! 状态形契约（本刀定，落决策行）：推进式状态机——一个握手里的事件按序喂
//! `Handshake::on`，每步至多出一个事件（[`Ev`]），输入时间倒退是
//! [`InputError::TimeWentBackwards`]（loud，状态不动）。终态（已打点 / 已
//! 超时）之后的事件一律空操作：迟到的确认不会把超时翻回去。

/// 检查点限时（纳秒）：条款 1 的「限时 50ms 刷空应用层缓冲」。
pub const CHECKPOINT_LIMIT_NS: u64 = 50_000_000;

/// 前台面（调用方给的事实快照）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Foreground<'a> {
    /// 没有前台应用：跳过通知直接打点。
    None,
    /// 恰一个前台应用——检查点通知的收件人（调用方的不透明句柄）。
    One(&'a str),
    /// 多于一个前台应用（含个数）：违反「唯一前台」。
    Many(usize),
}

/// 发起即拒的理由（两个前置事实都不成立时静止前置先报——它排在协作序
/// 第一步）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    /// 静止前置不成立：后台已冻结应用并非保持静止。不发通知、不打点。
    BackgroundNotQuiescent,
    /// 前台多于一个：违反「唯一前台」。
    MultipleForeground(usize),
    /// 起始时刻加不上限时（`now_ns + CHECKPOINT_LIMIT_NS` 出 u64）：期限
    /// 无法表示，不拿回绕值当期限。
    DeadlineUnrepresentable,
}

/// 握手出事件（每步至多一个）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ev<'a> {
    /// 本步无出事件。
    None,
    /// 向唯一前台应用下发检查点通知（限时刷空）。
    CheckpointRequest { app: &'a str },
    /// 打点意图：`CREATE_RO_SNAPSHOT(gen_id)`——此后转入后台遍历。
    Snapshot { gen: u64 },
}

/// 握手入事件（时刻 = 该事件发生的那一刻，由调用方给）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// 时间推进到 `now_ns`（没有确认到达）。
    Tick { now_ns: u64 },
    /// 刷空确认在 `now_ns` 到达。
    FlushAck { now_ns: u64 },
}

/// 入事件被拒的理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// 事件时刻早于握手已见过的时刻：时间倒退不是任何时刻序列，状态不动。
    TimeWentBackwards,
}

/// 握手相位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 已下发检查点通知，等刷空确认（限内）。
    AwaitingFlush,
    /// 已发打点意图，转入后台遍历（终态）。
    Traversing,
    /// 限内没等到确认（终态）——只暴露，不打点。
    TimedOut,
}

/// 一次握手的推进式状态机。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handshake<'a> {
    phase: Phase,
    app: Option<&'a str>,
    gen: u64,
    started_ns: u64,
    deadline_ns: u64,
    last_ns: u64,
    /// 相位离开 AwaitingFlush 的时刻（打点或判超时）。
    settled_ns: Option<u64>,
}

impl<'a> Handshake<'a> {
    /// 发起握手：核两个前置事实，按前台面走第一步。无前台应用时直接出
    /// 打点意图；恰一个前台时出检查点通知并进入限时等待。
    pub fn begin(
        fg: Foreground<'a>,
        background_quiescent: bool,
        gen: u64,
        now_ns: u64,
    ) -> Result<(Self, Ev<'a>), Reject> {
        if !background_quiescent {
            return Err(Reject::BackgroundNotQuiescent);
        }
        let mut hs = Handshake {
            phase: Phase::AwaitingFlush,
            app: None,
            gen,
            started_ns: now_ns,
            deadline_ns: now_ns,
            last_ns: now_ns,
            settled_ns: None,
        };
        match fg {
            Foreground::Many(n) => return Err(Reject::MultipleForeground(n)),
            Foreground::One(app) => {
                let deadline_ns = now_ns
                    .checked_add(CHECKPOINT_LIMIT_NS)
                    .ok_or(Reject::DeadlineUnrepresentable)?;
                hs.deadline_ns = deadline_ns;
                hs.app = Some(app);
                Ok((hs, Ev::CheckpointRequest { app }))
            }
            Foreground::None => {
                hs.phase = Phase::Traversing;
                hs.settled_ns = Some(now_ns);
                Ok((hs, Ev::Snapshot { gen }))
            }
        }
    }

    /// 喂一个入事件。限内的确认 → 打点意图并转后台遍历；越过期限的任何
    /// 事件 → 判超时（不出事件）；终态之后一律空操作。
    pub fn on(&mut self, ev: Event) -> Result<Ev<'a>, InputError> {
        let now_ns = match ev {
            Event::Tick { now_ns } | Event::FlushAck { now_ns } => now_ns,
        };
        if now_ns < self.last_ns {
            return Err(InputError::TimeWentBackwards);
        }
        self.last_ns = now_ns;
        if self.phase != Phase::AwaitingFlush {
            return Ok(Ev::None); // 终态：迟到的确认不翻案
        }
        // 恰在期限上仍在限内；期限之后（哪怕只多 1 纳秒）即超时。
        if now_ns > self.deadline_ns {
            self.phase = Phase::TimedOut;
            self.settled_ns = Some(now_ns);
            return Ok(Ev::None);
        }
        if let Event::FlushAck { .. } = ev {
            self.phase = Phase::Traversing;
            self.settled_ns = Some(now_ns);
            return Ok(Ev::Snapshot { gen: self.gen });
        }
        Ok(Ev::None)
    }

    /// 当前相位。
    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// 是否已离开限时等待（已打点或已超时）。
    pub fn is_settled(&self) -> bool {
        self.settled_ns.is_some()
    }

    /// 离开限时等待的时刻（未离开时 None）。
    pub fn settled_at_ns(&self) -> Option<u64> {
        self.settled_ns
    }

    /// 检查点通知的收件人（无前台应用或未进入等待时 None）。
    pub fn app(&self) -> Option<&'a str> {
        self.app
    }

    /// 发起时刻。
    pub fn started_at_ns(&self) -> u64 {
        self.started_ns
    }

    /// 确认的期限（含）：`started_at_ns + CHECKPOINT_LIMIT_NS`。无前台
    /// 应用时等于发起时刻（没有等待）。
    pub fn deadline_ns(&self) -> u64 {
        self.deadline_ns
    }

    /// 这一次握手的快照代际。
    pub fn gen(&self) -> u64 {
        self.gen
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_000_000_000;
    const D: u64 = T0 + CHECKPOINT_LIMIT_NS; // 期限（含）

    fn one(bg: bool, now: u64) -> Result<(Handshake<'static>, Ev<'static>), Reject> {
        Handshake::begin(Foreground::One("APPDEMO"), bg, 42, now)
    }

    #[test]
    fn ack_within_limit_snapshots() {
        for dt in [0u64, 1, 1_000_000, CHECKPOINT_LIMIT_NS - 1] {
            let (mut hs, out) = one(true, T0).unwrap();
            assert_eq!(out, Ev::CheckpointRequest { app: "APPDEMO" });
            assert_eq!(hs.phase(), Phase::AwaitingFlush);
            // 限内的时间推进不出事件、不改相位。
            assert_eq!(hs.on(Event::Tick { now_ns: T0 + dt / 2 }).unwrap(), Ev::None);
            assert_eq!(hs.phase(), Phase::AwaitingFlush);
            assert_eq!(hs.on(Event::FlushAck { now_ns: T0 + dt }).unwrap(), Ev::Snapshot { gen: 42 });
            assert_eq!(hs.phase(), Phase::Traversing);
            assert_eq!(hs.settled_at_ns(), Some(T0 + dt));
            assert_eq!(hs.deadline_ns(), D);
            assert_eq!((hs.started_at_ns(), hs.gen(), hs.app()), (T0, 42, Some("APPDEMO")));
        }
    }

    #[test]
    fn exactly_50ms_is_in_limit_one_more_nanosecond_is_timeout() {
        // 恰 50ms 的确认：在限内 → 打点。
        let (mut hs, _) = one(true, T0).unwrap();
        assert_eq!(hs.on(Event::FlushAck { now_ns: D }).unwrap(), Ev::Snapshot { gen: 42 });
        assert_eq!(hs.phase(), Phase::Traversing);
        // 恰 50ms 的 tick：仍在限内，继续等。
        let (mut hs, _) = one(true, T0).unwrap();
        assert_eq!(hs.on(Event::Tick { now_ns: D }).unwrap(), Ev::None);
        assert_eq!(hs.phase(), Phase::AwaitingFlush);
        assert!(!hs.is_settled());
        // 再多 1 纳秒的确认：超时，不打点。
        let (mut hs, _) = one(true, T0).unwrap();
        assert_eq!(hs.on(Event::FlushAck { now_ns: D + 1 }).unwrap(), Ev::None);
        assert_eq!(hs.phase(), Phase::TimedOut);
        assert_eq!(hs.settled_at_ns(), Some(D + 1));
        // 再多 1 纳秒的 tick：超时。
        let (mut hs, _) = one(true, T0).unwrap();
        assert_eq!(hs.on(Event::Tick { now_ns: D + 1 }).unwrap(), Ev::None);
        assert_eq!(hs.phase(), Phase::TimedOut);
        // 恰 50ms 的 tick 之后再来的确认必然越过期限：超时。
        let (mut hs, _) = one(true, T0).unwrap();
        hs.on(Event::Tick { now_ns: D }).unwrap();
        assert_eq!(hs.on(Event::FlushAck { now_ns: D + 1 }).unwrap(), Ev::None);
        assert_eq!(hs.phase(), Phase::TimedOut);
    }

    #[test]
    fn no_foreground_snapshots_directly() {
        let (mut hs, out) = Handshake::begin(Foreground::None, true, 7, T0).unwrap();
        assert_eq!(out, Ev::Snapshot { gen: 7 });
        assert_eq!(hs.phase(), Phase::Traversing);
        assert_eq!(hs.app(), None);
        assert_eq!(hs.deadline_ns(), T0);
        // 已打点是终态：之后的事件空操作。
        assert_eq!(hs.on(Event::Tick { now_ns: T0 + 1 }).unwrap(), Ev::None);
        assert_eq!(hs.on(Event::FlushAck { now_ns: T0 + 2 }).unwrap(), Ev::None);
        assert_eq!(hs.phase(), Phase::Traversing);
    }

    #[test]
    fn multiple_foreground_is_rejected_loudly() {
        for n in [2usize, 3, 37] {
            assert_eq!(Handshake::begin(Foreground::Many(n), true, 1, T0), Err(Reject::MultipleForeground(n)));
        }
    }

    #[test]
    fn quiescent_precondition_not_held_sends_nothing() {
        // 静止前置不成立：三种前台面都不发通知、不打点。
        assert_eq!(Handshake::begin(Foreground::One("APPDEMO"), false, 1, T0), Err(Reject::BackgroundNotQuiescent));
        assert_eq!(Handshake::begin(Foreground::None, false, 1, T0), Err(Reject::BackgroundNotQuiescent));
        // 两个前置都不成立时静止前置先报（协作序第一步）。
        assert_eq!(
            Handshake::begin(Foreground::Many(2), false, 1, T0),
            Err(Reject::BackgroundNotQuiescent)
        );
    }

    #[test]
    fn late_ack_after_timeout_does_not_resurrect() {
        let (mut hs, _) = one(true, T0).unwrap();
        assert_eq!(hs.on(Event::Tick { now_ns: D + 1 }).unwrap(), Ev::None);
        assert_eq!(hs.phase(), Phase::TimedOut);
        // 超时之后再来的「确认」（时刻只会更晚）是空操作。
        for now in [D + 1, D + 2, D + 60_000_000] {
            assert_eq!(hs.on(Event::FlushAck { now_ns: now }).unwrap(), Ev::None);
            assert_eq!(hs.phase(), Phase::TimedOut);
        }
        assert_eq!(hs.settled_at_ns(), Some(D + 1));
    }

    #[test]
    fn time_going_backwards_is_refused_without_state_change() {
        let (mut hs, _) = one(true, T0).unwrap();
        let before = hs;
        assert_eq!(hs.on(Event::Tick { now_ns: T0 - 1 }), Err(InputError::TimeWentBackwards));
        assert_eq!(hs.on(Event::FlushAck { now_ns: T0 - 1 }), Err(InputError::TimeWentBackwards));
        assert_eq!(hs, before);
        // 同一时刻的连续事件合法（时刻不倒退）。
        assert_eq!(hs.on(Event::Tick { now_ns: T0 }).unwrap(), Ev::None);
        assert_eq!(hs.on(Event::FlushAck { now_ns: T0 }).unwrap(), Ev::Snapshot { gen: 42 });
        // 终态上的时间倒退照样拒。
        assert_eq!(hs.on(Event::Tick { now_ns: T0 - 1 }), Err(InputError::TimeWentBackwards));
    }

    #[test]
    fn deadline_arithmetic_never_wraps() {
        // 起始时刻贴顶：加不上限时 → 拒，不拿回绕值当期限。
        let top = u64::MAX - CHECKPOINT_LIMIT_NS + 1;
        assert_eq!(one(true, top).unwrap_err(), Reject::DeadlineUnrepresentable);
        for now in [top, u64::MAX - 1, u64::MAX] {
            assert_eq!(Handshake::begin(Foreground::One("APPDEMO"), true, 1, now), Err(Reject::DeadlineUnrepresentable));
        }
        // 恰好还加得上的那一档：期限 = u64::MAX，贴顶的确认在限内、再往上没有时刻。
        let edge = top - 1;
        let (mut hs, out) = one(true, edge).unwrap();
        assert_eq!(out, Ev::CheckpointRequest { app: "APPDEMO" });
        assert_eq!(hs.deadline_ns(), u64::MAX);
        assert_eq!(hs.on(Event::FlushAck { now_ns: u64::MAX }).unwrap(), Ev::Snapshot { gen: 42 });
        // 无前台应用不需要期限：任何时刻都能直接打点。
        let (_, out) = Handshake::begin(Foreground::None, true, 1, u64::MAX).unwrap();
        assert_eq!(out, Ev::Snapshot { gen: 1 });
    }

    /// 经公开读面能看到的全部状态。
    fn obs<'a>(h: &Handshake<'a>) -> (Phase, bool, Option<u64>, Option<&'a str>, u64, u64, u64) {
        (
            h.phase(),
            h.is_settled(),
            h.settled_at_ns(),
            h.app(),
            h.started_at_ns(),
            h.deadline_ns(),
            h.gen(),
        )
    }

    /// 小空间穷举：事件序列（两种事件 × 五个期限两侧的时刻）枚举到长 5，
    /// 核不变量——打点至多一次且只经「限内的确认」产生；超时之后不出事件；
    /// 时间倒退只拒不改状态；终态的公开读面不再变。
    #[test]
    fn exhaustive_event_sequences_hold_invariants() {
        // 时刻字母表：相对发起时刻的偏移。
        const OFFS: [u64; 5] = [0, 1, CHECKPOINT_LIMIT_NS - 1, CHECKPOINT_LIMIT_NS, CHECKPOINT_LIMIT_NS + 1];
        const N: usize = 2 * OFFS.len(); // 每个时刻配 Tick 与 Ack 两种事件
        let sym = |d: usize| -> (Event, bool) {
            let now_ns = T0 + OFFS[d / 2];
            if d % 2 == 0 {
                (Event::Tick { now_ns }, false)
            } else {
                (Event::FlushAck { now_ns }, true)
            }
        };
        let ev_now = |ev: Event| match ev {
            Event::Tick { now_ns } | Event::FlushAck { now_ns } => now_ns,
        };
        let mut checked = 0usize;
        let mut snapshot_runs = 0usize;
        let mut timeout_runs = 0usize;
        let mut refused_steps = 0usize;
        for len in 0..=5usize {
            for code in 0..N.pow(len as u32) {
                let (mut hs, out) = one(true, T0).unwrap();
                assert_eq!(out, Ev::CheckpointRequest { app: "APPDEMO" });
                let mut snapshots = 0usize;
                let mut last_accepted = T0;
                let mut code = code;
                for _ in 0..len {
                    let (ev, is_ack) = sym(code % N);
                    code /= N;
                    let before = hs;
                    match hs.on(ev) {
                        Err(e) => {
                            // 只有时间倒退会拒，且状态不动。
                            assert_eq!(e, InputError::TimeWentBackwards);
                            assert!(ev_now(ev) < last_accepted);
                            assert_eq!(hs, before);
                            refused_steps += 1;
                        }
                        Ok(out) => {
                            // 收下的事件时刻不倒退（状态机记着见过的最晚时刻）。
                            assert!(ev_now(ev) >= last_accepted);
                            last_accepted = ev_now(ev);
                            if before.phase() == Phase::AwaitingFlush && hs.phase() == Phase::Traversing {
                                // 打点只经「限内的确认」一步产生。
                                assert!(is_ack);
                                assert_eq!(out, Ev::Snapshot { gen: 42 });
                                assert!(ev_now(ev) <= D);
                                snapshots += 1;
                            } else {
                                assert_eq!(out, Ev::None);
                            }
                            // 终态的公开读面不再变。
                            if before.phase() != Phase::AwaitingFlush {
                                assert_eq!(obs(&hs), obs(&before));
                            }
                            // 超时只在越过期限时发生。
                            if hs.phase() == Phase::TimedOut {
                                assert!(hs.settled_at_ns().unwrap() > D);
                            }
                        }
                    }
                }
                assert!(snapshots <= 1);
                match hs.phase() {
                    Phase::Traversing => {
                        assert_eq!(snapshots, 1);
                        snapshot_runs += 1;
                    }
                    Phase::TimedOut => {
                        assert_eq!(snapshots, 0);
                        timeout_runs += 1;
                    }
                    Phase::AwaitingFlush => assert_eq!(snapshots, 0),
                }
                checked += 1;
            }
        }
        assert_eq!(checked, 111_111);
        // 枚举不是空转：三种结局与拒步都走到了。
        assert!(snapshot_runs > 10_000 && timeout_runs > 10_000 && refused_steps > 10_000);
    }

    /// 随机风暴：宽域时刻 + 随机事件，不变量同上。
    #[test]
    fn storm_wide_times_holds_invariants() {
        let mut r = 0x51A9_0001u64;
        let mut next = || {
            r ^= r << 13;
            r ^= r >> 7;
            r ^= r << 17;
            r
        };
        let mut snap_n = 0usize;
        let mut timeout_n = 0usize;
        // 起始时刻留足 2 秒头寸：24 步、每步至多 40ms，时刻不会贴顶回绕。
        for _ in 0..20_000 {
            let now = next() % (u64::MAX - 2_000_000_000);
            let (mut hs, out) = Handshake::begin(Foreground::One("APPDEMO"), true, next(), now).unwrap();
            assert_eq!(out, Ev::CheckpointRequest { app: "APPDEMO" });
            assert_eq!(hs.deadline_ns(), now + CHECKPOINT_LIMIT_NS);
            let mut last = now;
            let mut snapshots = 0usize;
            for _ in 0..24 {
                last += next() % 40_000_000;
                let ev = if next() % 2 == 0 { Event::Tick { now_ns: last } } else { Event::FlushAck { now_ns: last } };
                let before = hs;
                let out = hs.on(ev).unwrap();
                if before.phase() == Phase::AwaitingFlush && hs.phase() == Phase::Traversing {
                    assert!(matches!(ev, Event::FlushAck { now_ns } if now_ns <= hs.deadline_ns()));
                    assert!(matches!(out, Ev::Snapshot { .. }));
                    snapshots += 1;
                } else {
                    assert_eq!(out, Ev::None);
                }
                if before.phase() != Phase::AwaitingFlush {
                    assert_eq!(obs(&hs), obs(&before));
                }
            }
            assert!(snapshots <= 1);
            if hs.phase() == Phase::Traversing {
                assert_eq!(snapshots, 1);
                snap_n += 1;
            }
            if hs.phase() == Phase::TimedOut {
                assert_eq!(snapshots, 0);
                timeout_n += 1;
            }
        }
        // 风暴不是空转：两种终态都成规模。
        assert!(snap_n > 1_000 && timeout_n > 1_000, "打点 {snap_n} 超时 {timeout_n}");
    }
}
