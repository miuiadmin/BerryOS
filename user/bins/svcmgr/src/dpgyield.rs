//! dpgyield —— 单窗阻塞收货「先到让位」的重收环（纯逻辑：收货、读钟、睡全部经闭包注入，本模块零系统调用）。
//!
//! 0x21 `pager_supply_pages` / 0x23 `pager_supply_mapped` 名义上是阻塞收货，内核却只在**请求池全空**时才睡下等：
//! 池里有别人的武装请求、还没有属于本窗的请求时，立刻返回 -EINVAL 让位（X-5 属主过滤取的裁决；内核侧不改——
//! dpgn ④ 的冒充负序靠它，`X6批供提速设计-v1.0.md` §3.2 也否决了「有他臂、无我臂也睡」的变体）。
//! 所以单窗供给者在「自己的子进程还没首触」的那一段会反复拿到 -EINVAL，必须重收；boot pager 的恒扫环本来就是这么做的。
//!
//! 来由（2026-12-01，多核存量红清偿刀第二轮）：dpg 族（dpgp、storm、negative、bench、foot、dpgf）的供给步都是单发，
//! 把这个让位当成了致命错——打 `eco: dpg sup` 之后直接放弃，子进程三十秒后被看门狗杀，`DPGP ok`、`DPGS ok n=4`、
//! `DPGN ok n=4` 缺席。「池里有他臂」在开机自检里很常见：预缺页自检的「pager 从不取」行占着一个请求槽整整三十秒，
//! 与这一族同时在场就撞得到（多核十相冒烟相 2 与 lockdep 相 2 的存量红；同一趟冒烟的裸相里带调度修法的内核
//! 39 靴 37 次放弃——裸相不断言这三行，所以很久没人看见）。
//!
//! 负序里「要的就是 -EINVAL」的那一步（dpgn ④ 冒充）不走本环。

/// 两次收货之间的小睡。与 boot pager 活跃轮之间的让步睡同值（`main.rs` 的 `PAGER_ACTIVE_YIELD_NS`）：
/// 不睡就是热转烧处理器，睡长了白添供给延迟。
pub const POLL_NS: u64 = 1_000_000;
/// 重收的总帽，只罩内核让位的那几拍；池子全空时内核自己睡下等请求，那一拍不计（与改前的单发同形）。帽与各供给步
/// 后面 join 的帽同值（`main.rs` 的 `DPG_CAP_NS`），比 faulter 的看门狗（首触后三十秒）长；内核入口就拒的 -EINVAL 在帽尽时照旧交出去，只是慢一个帽。
pub const CAP_NS: u64 = 60_000_000_000;
/// 内核让位的返回值（`berry_sys::BERRY_ERR_INVALID_ARG` 的同值镜像，供 host 测试与律面引用）。
pub const YIELD_RC: berry_sys::Status = berry_sys::BERRY_ERR_INVALID_ARG;

/// 一次收货返回之后怎么办。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// 定论：把这个返回值交出去（供上了页；或者不是让位的错；或者帽已尽）。
    Done(berry_sys::Status),
    /// 内核让位了（-EINVAL）而帽没尽：小睡一拍再收。
    Poll,
}

/// 重收律：只有「-EINVAL 且帽没尽」才重收，别的返回值原样交出去。
pub fn step(rc: berry_sys::Status, waited_ns: u64) -> Step {
    if rc == YIELD_RC && waited_ns < CAP_NS {
        Step::Poll
    } else {
        Step::Done(rc)
    }
}

/// 重收环本体。`collect`：一次收货；`now_ns`：读单调钟（`None` = 读不到）；`sleep_until`：睡到某个时刻。
/// 返回值 = 最后一次收货的返回值。钟读不到就不重收（单发收货原样交出去——不让一个坏钟把真错拖成一个帽）；
/// 环中途钟读不到，把手头这个返回值交出去。
pub fn run(
    mut collect: impl FnMut() -> berry_sys::Status,
    mut now_ns: impl FnMut() -> Option<u64>,
    mut sleep_until: impl FnMut(u64),
) -> berry_sys::Status {
    let Some(t0) = now_ns() else {
        return collect();
    };
    loop {
        let rc = collect();
        let Some(t) = now_ns() else {
            return rc;
        };
        match step(rc, t.saturating_sub(t0)) {
            Step::Done(rc) => return rc,
            Step::Poll => sleep_until(t.saturating_add(POLL_NS)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::{Cell, RefCell};

    /// 收货次数的硬上界：比帽内最多的拍数多十拍。越过就 panic——环要是被改坏成不终止（例如环中钟读不到被当成零），
    /// 测试要红在点名的断言上，不是挂死。
    const COLLECT_CEILING: usize = (CAP_NS / POLL_NS) as usize + 10;

    /// 桩：收货按剧本逐个出返回值（剧本尽了重复最后一个）；钟每读一次走一步 step_ns；睡只记下实参（要睡到的时刻）。
    struct Rig {
        script: Vec<berry_sys::Status>,
        collects: Cell<usize>,
        reads: Cell<usize>,
        /// 每一拍传给 sleep_until 的时刻，按序。
        untils: RefCell<Vec<u64>>,
        step_ns: u64,
        clock_ok: bool,
    }

    impl Rig {
        fn new(script: &[berry_sys::Status]) -> Self {
            Rig {
                script: script.to_vec(),
                collects: Cell::new(0),
                reads: Cell::new(0),
                untils: RefCell::new(Vec::new()),
                step_ns: POLL_NS,
                clock_ok: true,
            }
        }
        fn sleeps(&self) -> usize {
            self.untils.borrow().len()
        }
        fn go(&self) -> berry_sys::Status {
            run(
                || {
                    let i = self.collects.get();
                    assert!(
                        i < COLLECT_CEILING,
                        "环不终止：第 {i} 次，越过了上界 {COLLECT_CEILING}"
                    );
                    self.collects.set(i + 1);
                    self.script[i.min(self.script.len() - 1)]
                },
                || {
                    let r = self.reads.get();
                    self.reads.set(r + 1);
                    if self.clock_ok {
                        Some((r as u64) * self.step_ns)
                    } else {
                        None
                    }
                },
                |until| self.untils.borrow_mut().push(until),
            )
        }
    }

    /// 供上了页或别的错：第一发就定论，不睡。
    #[test]
    fn first_answer_goes_straight_out() {
        for rc in [0, 1, 4, -9, -13, -37, -95] {
            let rig = Rig::new(&[rc, 99]);
            assert_eq!(rig.go(), rc, "rc={rc}");
            assert_eq!(rig.collects.get(), 1, "rc={rc}：只收一发");
            assert_eq!(rig.sleeps(), 0, "rc={rc}：不睡");
        }
    }

    /// 内核连着让位、随后子进程首触：每让一次睡一拍再收，直到供上。每一拍睡到「这一拍读到的时刻加一拍」——
    /// 绝对时刻、从现在起算；从环起点起算的话每拍都睡在过去，等于不睡。
    #[test]
    fn yields_then_supplied() {
        let rig = Rig::new(&[YIELD_RC, YIELD_RC, YIELD_RC, YIELD_RC, YIELD_RC, 0]);
        assert_eq!(rig.go(), 0);
        assert_eq!(rig.collects.get(), 6);
        // 第 k 发收货（k 从 0 起）之后读到第 k+1 拍，睡到第 k+2 拍。
        let want: Vec<u64> = (2..=6).map(|k| k * POLL_NS).collect();
        assert_eq!(*rig.untils.borrow(), want, "每一拍睡到此刻加一拍");
    }

    /// 让位中间夹着别的错：那个错立刻交出去，不再睡。
    #[test]
    fn other_error_stops_the_loop() {
        let rig = Rig::new(&[YIELD_RC, YIELD_RC, berry_sys::BERRY_ERR_BAD_STATE]);
        assert_eq!(rig.go(), berry_sys::BERRY_ERR_BAD_STATE);
        assert_eq!(rig.collects.get(), 3);
        assert_eq!(rig.sleeps(), 2);
    }

    /// 子进程一直不来（参数真错的形）：重收到帽尽，把最后一次的 -EINVAL 交出去，收货与睡的次数都有界。
    /// 第 k 发收货之后读到的等待是 k 拍：k 小于 CAP_NS / POLL_NS 的每一发都让位睡一拍，第 CAP_NS / POLL_NS 发帽尽交出去。
    /// 帽按钟算、不按拍数算：钟一步走七拍时第 8572 发帽尽（第 8571 发之后读到 59997 拍还重收，第 8572 发读到 60004 拍），
    /// 不是第六万发。
    #[test]
    fn cap_bounds_the_loop() {
        let rig = Rig::new(&[YIELD_RC]); // 每读一次钟走一拍。
        assert_eq!(rig.go(), YIELD_RC);
        let rounds = (CAP_NS / POLL_NS) as usize;
        assert_eq!(rig.sleeps(), rounds - 1, "帽尽前每发睡一拍");
        assert_eq!(rig.collects.get(), rounds, "帽尽的那一发交出去");
        let mut slow = Rig::new(&[YIELD_RC]); // 每读一次钟走七拍。
        slow.step_ns = 7 * POLL_NS;
        assert_eq!(slow.go(), YIELD_RC);
        assert_eq!(slow.collects.get(), 8572, "钟一步七拍：第 8572 发读到的等待过了帽");
        assert_eq!(slow.sleeps(), 8571);
    }

    /// 环中途钟读不到：把手头这一发的返回值交出去，不再睡。
    #[test]
    fn clock_failing_midway_hands_out_the_current_answer() {
        let collects = Cell::new(0);
        let sleeps = Cell::new(0);
        let rc = run(
            || {
                let i = collects.get() + 1;
                assert!(i <= COLLECT_CEILING, "环不终止：钟读不到还在转");
                collects.set(i);
                YIELD_RC
            },
            || {
                let first = collects.get() == 0; // 只在取起点时读得到。
                if first {
                    Some(0)
                } else {
                    None
                }
            },
            |_| sleeps.set(sleeps.get() + 1),
        );
        assert_eq!(rc, YIELD_RC);
        assert_eq!((collects.get(), sleeps.get()), (1, 0));
    }

    /// 帽的边界：等了 CAP_NS 这一发就交出去，差一纳秒还重收。
    #[test]
    fn cap_boundary() {
        assert_eq!(step(YIELD_RC, CAP_NS - 1), Step::Poll);
        assert_eq!(step(YIELD_RC, CAP_NS), Step::Done(YIELD_RC));
        assert_eq!(step(YIELD_RC, u64::MAX), Step::Done(YIELD_RC));
        assert_eq!(step(0, 0), Step::Done(0));
        assert_eq!(step(0, u64::MAX), Step::Done(0));
    }

    /// 钟读不到：只收一发，返回值原样交出去（哪怕是 -EINVAL 也不拖成一个帽）。
    #[test]
    fn unreadable_clock_collects_once() {
        let mut rig = Rig::new(&[YIELD_RC]);
        rig.clock_ok = false;
        assert_eq!(rig.go(), YIELD_RC);
        assert_eq!(rig.collects.get(), 1);
        assert_eq!(rig.sleeps(), 0);
    }

    /// 帽比 faulter 的看门狗长。看门狗的秒数不凭记忆写在这里：读内核那份源码（`kernel/src/dpg.rs` 的
    /// `PAGER_WATCHDOG_SECS`），内核那边改了、常量挪了名，这里跟着红。小睡是正数且远小于帽。
    #[test]
    fn cap_outlasts_the_faulters_watchdog() {
        const KERNEL_DPG_RS: &str = include_str!("../../../../kernel/src/dpg.rs");
        const KEY: &str = "PAGER_WATCHDOG_SECS: u64 = ";
        let at = KERNEL_DPG_RS
            .find(KEY)
            .expect("kernel/src/dpg.rs 里找不到「PAGER_WATCHDOG_SECS: u64 = 」——常量改名或挪位了，同步这里");
        let digits: String = KERNEL_DPG_RS[at + KEY.len()..]
            .chars()
            .take_while(|c: &char| c.is_ascii_digit())
            .collect();
        let watchdog_secs: u64 = digits
            .parse()
            .expect("PAGER_WATCHDOG_SECS 的值不是十进制整数");
        assert!(
            CAP_NS > watchdog_secs * 1_000_000_000,
            "帽 {CAP_NS} 纳秒没有比看门狗 {watchdog_secs} 秒长"
        );
        assert!(POLL_NS > 0 && POLL_NS <= 1_000_000_000);
    }
}
