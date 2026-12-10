//! W1-4 第 1 刀 Oracle 对拍之四：DISCARDABLE 干净页逐出状态机。
//!
//! 一本丢弃型账（32 页），确定性伪随机序列发：提交、映射、解映射、标净、
//! 标脏、取锁、解锁、逐出、归还。参照是逐页线性表加两个标量（锁计数、「上次
//! 解锁后丢过页」）。**逐出由被测账的判定驱动**——`evict_check` 说行就逐，
//! 再与参照的预期当场比：账若把脏页、带映射的页、锁着时的页放过去，这里
//! 当步即红。每 16 步全量对拍一次：逐页视图、可丢弃判定、全部可逐页序列。

use berry_vmoledger::{EvictError, LockError, RadixPageLedger, VmoError, PAGE_SIZE};

const STEPS: usize = 20_000;
const PAGES: usize = 32;

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Pm {
    pfn: usize,
    mapcnt: u16,
    wmapcnt: u8,
    clean: bool,
}

struct World {
    led: RadixPageLedger,
    pages: Vec<Pm>,
    locks: u32,
    since: bool,
    next_pfn: usize,
}

impl World {
    fn discardable_now(&self) -> bool {
        self.locks == 0 || self.pages.iter().all(|pm| pm.pfn == 0)
    }

    /// 参照的逐出预期：可丢弃 ∧ 在册 ∧ 干净 ∧ 无映射。
    fn expect_evict(&self, p: usize) -> Result<usize, EvictError> {
        let m = self.pages[p];
        if !self.discardable_now() {
            return Err(EvictError::Locked);
        }
        if m.pfn == 0 {
            return Err(EvictError::NotCommitted);
        }
        if !m.clean {
            return Err(EvictError::Dirty);
        }
        if m.mapcnt != 0 {
            return Err(EvictError::Mapped);
        }
        Ok(m.pfn * PAGE_SIZE)
    }

    fn check(&self, step: usize) {
        assert_eq!(self.led.lock_count(), self.locks, "lock_count, step {step}");
        assert_eq!(self.led.is_discardable(), self.discardable_now(), "is_discardable, step {step}");
        assert!(self.led.is_discardable_vmo());
        let present = self.pages.iter().filter(|pm| pm.pfn != 0).count();
        assert_eq!(self.led.committed_count(), present, "committed_count, step {step}");
        assert_eq!(self.led.mapped_count(), self.pages.iter().filter(|pm| pm.mapcnt > 0).count(), "step {step}");
        for (p, m) in self.pages.iter().enumerate() {
            let v = self.led.page_view(p);
            assert_eq!(
                (v.pa, v.mapcnt, v.wmapcnt, v.clean),
                ((m.pfn != 0).then(|| m.pfn * PAGE_SIZE), m.mapcnt, m.wmapcnt, m.clean),
                "page {p}, step {step}"
            );
            assert_eq!(self.led.evict_check(p), self.expect_evict(p), "evict_check({p}), step {step}");
        }
        let open = self.discardable_now();
        let want: Vec<(usize, usize)> = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, m)| open && m.pfn != 0 && m.clean && m.mapcnt == 0)
            .map(|(p, m)| (p, m.pfn * PAGE_SIZE))
            .collect();
        assert_eq!(self.led.evictable_pages().collect::<Vec<_>>(), want, "evictable_pages, step {step}");
    }
}

#[derive(Debug, Default)]
struct Meter {
    commit: u32,
    evicted: u32,
    /// `[Locked, NotCommitted, Dirty, Mapped]`
    evict_err: [u32; 4],
    lock_discarded: u32,
    max_locks: u32,
    clean_ok: u32,
    clean_refused: u32,
}

#[test]
fn discardable_eviction_state_machine_over_20000_steps() {
    let mut rng = 0x5eed_0000_0000_0104u64;
    let mut w = World {
        led: RadixPageLedger::new_anon_discardable(PAGES * PAGE_SIZE).unwrap(),
        pages: vec![Pm::default(); PAGES],
        locks: 0,
        since: false,
        next_pfn: 1,
    };
    let mut m = Meter::default();
    for step in 0..STEPS {
        let p = (splitmix64(&mut rng) as usize) % PAGES;
        let pm = w.pages[p];
        match splitmix64(&mut rng) % 100 {
            0..=24 => {
                if pm.pfn == 0 {
                    let pfn = w.next_pfn;
                    w.next_pfn += 1;
                    w.led.mark_committed(p, Some(pfn * PAGE_SIZE)).expect("page slot");
                    w.pages[p] = Pm { pfn, mapcnt: pm.mapcnt, wmapcnt: pm.wmapcnt, clean: false };
                    m.commit += 1;
                }
            },
            25..=44 => {
                // 映射/解映射同臂、按状态均值回归：有映射就偏向解映射（2/3）。
                // 分成两臂等概率的话 mapcnt 随机游走只升不降，归还与逐出臂
                // 永远撞 Mapped，路径就走不到。
                if pm.mapcnt > 0 && splitmix64(&mut rng) % 3 != 0 {
                    let writable = if u16::from(pm.wmapcnt) == pm.mapcnt {
                        true
                    } else if pm.wmapcnt == 0 {
                        false
                    } else {
                        splitmix64(&mut rng) % 2 == 0
                    };
                    w.led.untrack_map(p * PAGE_SIZE, PAGE_SIZE, writable);
                    let e = &mut w.pages[p];
                    e.mapcnt -= 1;
                    if writable {
                        e.wmapcnt -= 1;
                    }
                } else {
                    let writable = splitmix64(&mut rng) % 2 == 0;
                    w.led.track_map(p * PAGE_SIZE, PAGE_SIZE, writable).expect("single page");
                    let e = &mut w.pages[p];
                    e.mapcnt = e.mapcnt.saturating_add(1);
                    if writable {
                        e.wmapcnt = e.wmapcnt.saturating_add(1);
                        e.clean = false;
                    }
                }
            },
            45..=54 => {
                let want = if pm.pfn != 0 && pm.wmapcnt > 0 { Err(VmoError::Mapped) } else { Ok(()) };
                assert_eq!(w.led.mark_clean(p * PAGE_SIZE, PAGE_SIZE), want, "mark_clean, step {step}");
                if want.is_ok() {
                    if pm.pfn != 0 {
                        w.pages[p].clean = true;
                    }
                    m.clean_ok += 1;
                } else {
                    m.clean_refused += 1;
                }
            },
            55..=59 => {
                w.led.mark_dirty(p * PAGE_SIZE, PAGE_SIZE).unwrap();
                if pm.pfn != 0 {
                    w.pages[p].clean = false;
                }
            },
            60..=64 => {
                // 取锁/解锁同臂、按状态均值回归：锁着 3/4 解锁、1/4 再取一层
                // （嵌套锁）；未锁 1/4 取锁。分成两臂等概率（或零锁态必取锁）
                // 的话锁计数随机游走只升不降，逐出臂永远撞 Locked（实测 3724 次、
                // 放行 1 次）。未锁去解的 BadState 由定向用例
                // `lock_reports_pages_discarded_since_last_unlock` 钉。
                let r = splitmix64(&mut rng) % 4;
                if w.locks > 0 && r != 0 {
                    assert_eq!(w.led.unlock(), Ok(()), "unlock, step {step}");
                    w.locks -= 1;
                    w.since = false;
                } else if r == 0 {
                    let want = if w.since { Err(LockError::Discarded) } else { Ok(()) };
                    assert_eq!(w.led.lock(), want, "lock, step {step}");
                    w.locks += 1;
                    w.since = false;
                    if want.is_err() {
                        m.lock_discarded += 1;
                    }
                    m.max_locks = m.max_locks.max(w.locks);
                }
            },
            65..=94 => {
                // 逐出由被测账的判定驱动，再与参照当场比。
                let got = w.led.evict_check(p);
                assert_eq!(got, w.expect_evict(p), "evict_check({p}), step {step}");
                match got {
                    Ok(pa) => {
                        // 内容不丢律：放行的页在参照里必是干净且无映射的在册页。
                        assert!(pm.pfn != 0 && pm.clean && pm.mapcnt == 0, "a valuable page was released, step {step}");
                        assert_eq!(pa, pm.pfn * PAGE_SIZE);
                        assert_eq!(w.led.mark_evicted(p), Some(pa), "mark_evicted, step {step}");
                        let e = &mut w.pages[p];
                        e.pfn = 0;
                        e.clean = false;
                        w.since = true;
                        m.evicted += 1;
                    },
                    Err(e) => {
                        m.evict_err[match e {
                            EvictError::Locked => 0,
                            EvictError::NotCommitted => 1,
                            EvictError::Dirty => 2,
                            EvictError::Mapped => 3,
                            EvictError::NotDiscardable => unreachable!("this ledger is discardable"),
                        }] += 1;
                    },
                }
            },
            _ => {
                // 归还一页（对象未锁且页无映射时可还）。
                let want = if pm.pfn == 0 {
                    Err(VmoError::NotCommitted)
                } else if pm.mapcnt > 0 {
                    Err(VmoError::Mapped)
                } else {
                    Ok(())
                };
                assert_eq!(w.led.decommit_check(p * PAGE_SIZE, PAGE_SIZE).map(|_| ()), want, "decommit_check, step {step}");
                if want.is_ok() {
                    assert_eq!(w.led.mark_decommitted(p), Some(pm.pfn * PAGE_SIZE));
                    let e = &mut w.pages[p];
                    e.pfn = 0;
                    e.clean = false;
                }
            },
        }
        assert_eq!(w.led.is_discardable(), w.discardable_now(), "is_discardable, step {step}");
        if step % 16 == 15 {
            w.check(step);
        }
    }
    w.check(STEPS);
    // 序列真的走遍了各条路径，才有对拍的意义。阈值按本种子实测的六成左右
    // 校准（提交/逐出受页周转限制：初填 32 + 逐出 + 归还；页多为脏是状态机
    // 本性）；「四种拒因都出现过」是结构性断言，不随校准放松。
    let Meter { commit, evicted, evict_err, lock_discarded, max_locks, clean_ok, clean_refused } = m;
    assert!(commit > 250 && evicted > 120, "{m:?}");
    assert!(evict_err.iter().all(|e| *e > 100), "all four refusals seen: {m:?}");
    assert!(lock_discarded > 50 && max_locks >= 3, "{m:?}");
    assert!(clean_ok > 600 && clean_refused > 400, "{m:?}");
}

#[test]
fn lock_reports_pages_discarded_since_last_unlock() {
    let mut led = RadixPageLedger::new_anon_discardable(2 * PAGE_SIZE).unwrap();
    assert!(led.is_discardable() && led.is_discardable_vmo());
    assert_eq!(led.unlock(), Err(LockError::BadState), "nothing to unlock");
    for p in 0..2 {
        led.mark_committed(p, Some((0x10 + p) * PAGE_SIZE)).unwrap();
    }
    // 提交起是脏页：不可逐。
    assert_eq!(led.evict_check(0), Err(EvictError::Dirty));
    led.mark_clean(0, PAGE_SIZE).unwrap();
    assert_eq!(led.evict_check(0), Ok(0x10 * PAGE_SIZE));
    assert_eq!(led.mark_evicted(0), Some(0x10 * PAGE_SIZE));
    assert_eq!((led.committed_count(), led.page_pa(0)), (1, None));
    // 逐出过页：下一次取锁如实报告，且锁照样取上。
    assert_eq!(led.lock(), Err(LockError::Discarded));
    assert_eq!(led.lock_count(), 1);
    assert_eq!(led.lock(), Ok(()), "the flag is reported once");
    assert_eq!(led.lock_count(), 2);
    assert!(!led.is_discardable());
    assert_eq!(led.evict_check(1), Err(EvictError::Locked));
    assert_eq!(led.unlock(), Ok(()));
    assert_eq!(led.evict_check(1), Err(EvictError::Locked), "still locked once");
    assert_eq!(led.unlock(), Ok(()));
    assert!(led.is_discardable());
    assert_eq!(led.lock(), Ok(()), "nothing was discarded since the last unlock");
    led.unlock().unwrap();
    // 锁着的时候账是空的 → 仍算可丢弃；一提交就不可。空账走正门
    // `mark_decommitted`（回传 PA）；`mark_committed(_, None)` 压在在册帧上
    // 会被库的防漏帧断言拦下——那条路本就不许走。
    assert_eq!(led.mark_decommitted(1), Some(0x11 * PAGE_SIZE));
    assert_eq!(led.committed_count(), 0);
    led.lock().unwrap();
    assert!(led.is_discardable(), "an empty discardable ledger stays discardable while locked");
    led.mark_committed(1, Some(0x11 * PAGE_SIZE)).unwrap();
    assert!(!led.is_discardable());
    led.unlock().unwrap();

    // 非丢弃型账：锁不了、逐不了。
    let mut plain = RadixPageLedger::new_anon(PAGE_SIZE).unwrap();
    assert!(!plain.is_discardable() && !plain.is_discardable_vmo());
    plain.mark_committed(0, Some(0x20 * PAGE_SIZE)).unwrap();
    plain.mark_clean(0, PAGE_SIZE).unwrap();
    assert_eq!(plain.evict_check(0), Err(EvictError::NotDiscardable));
    assert_eq!(plain.evictable_pages().count(), 0);
    assert_eq!(plain.lock(), Err(LockError::NotDiscardable));
    assert_eq!(plain.unlock(), Err(LockError::NotDiscardable));
}
