//! W1-4 第 1 刀 Oracle 对拍之三：CoW 引用计数配平与快照语义。
//!
//! 一个账池（至多 6 本账，各 64 页）加一个帧池，确定性伪随机序列发：提交、写
//! （按写路判决定原地写还是先复制）、建快照子账、归还、映射、解映射、标净、
//! 销毁。参照是一张**朴素引用表**（逐帧计数，随每笔操作加减，不从账上重数）
//! 加逐账逐页的线性表。每 16 步做一次全量对拍，逐帧核三件事：引用表的计数
//! 等于朴素表、帧的「在用/空闲」等于计数是否非零、分享律成立（被分享的页
//! 身上没有可写映射）。复制写每笔核一次快照语义：留在旧帧上的持有者内容
//! 不变。收尾清场后帧池一笔不欠、引用表零节点。

use berry_vmoledger::{
    FrameRefs, PageRefs, RadixPageLedger, Release, VmoError, PAGE_SIZE, REFS_MAX, cow_break,
    cow_snapshot, map_may_write, write_plan, CowError, WritePlan,
};
use std::collections::BTreeMap;

const STEPS: usize = 20_000;
const PAGES: usize = 64;
const MAX_LEDGERS: usize = 6;
const PFN_BASE: usize = 1;

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
struct Pm {
    /// 0 = 页不在册。
    pfn: usize,
    mapcnt: u16,
    wmapcnt: u8,
    clean: bool,
}

impl Pm {
    fn pa(&self) -> Option<usize> {
        (self.pfn != 0).then(|| self.pfn * PAGE_SIZE)
    }
}

struct World {
    ledgers: Vec<Option<RadixPageLedger>>,
    pages: Vec<Option<Vec<Pm>>>,
    refs: PageRefs,
    /// 朴素引用表：下标 = PFN，值 = 持有者个数。
    naive: Vec<u32>,
    /// 帧内容标签；0 = 帧空闲。
    content: Vec<u64>,
    free: Vec<usize>,
    next_pfn: usize,
    tag: u64,
}

impl World {
    fn new() -> Self {
        let mut w = Self {
            ledgers: Vec::new(),
            pages: Vec::new(),
            refs: PageRefs::new(),
            // 两表按 PFN 直接下标；PFN 0 是「未提交」哨兵，表头留哑元对齐。
            naive: vec![0; PFN_BASE],
            content: vec![0; PFN_BASE],
            free: Vec::new(),
            next_pfn: PFN_BASE,
            tag: 0,
        };
        w.spawn();
        w
    }

    fn spawn(&mut self) {
        self.spawn_with(vec![Pm::default(); PAGES], RadixPageLedger::new_anon(PAGES * PAGE_SIZE).unwrap());
    }

    /// 入池：先填空位，没有空位才追加。
    fn spawn_with(&mut self, pages: Vec<Pm>, led: RadixPageLedger) {
        for slot in 0..self.ledgers.len() {
            if self.ledgers[slot].is_none() {
                self.ledgers[slot] = Some(led);
                self.pages[slot] = Some(pages);
                return;
            }
        }
        self.ledgers.push(Some(led));
        self.pages.push(Some(pages));
    }

    fn alloc(&mut self) -> usize {
        let pfn = self.free.pop().unwrap_or_else(|| {
            let p = self.next_pfn;
            self.next_pfn += 1;
            self.naive.push(0);
            self.content.push(0);
            p
        });
        self.content[pfn] = 0;
        pfn
    }

    fn next_tag(&mut self) -> u64 {
        self.tag += 1;
        self.tag
    }

    /// 真表与朴素表同步 +1，计数当场对齐。
    fn hold(&mut self, pfn: usize) {
        let want = self.naive[pfn] + 1;
        assert_eq!(self.refs.retain(pfn), Ok(want), "retain({pfn})");
        self.naive[pfn] = want;
    }

    /// 真表与朴素表同步 −1；末次引用帧回池。
    fn drop_ref(&mut self, pfn: usize) {
        let was = self.naive[pfn];
        let want = if was == 1 { Release::Last } else { Release::Shared(was - 1) };
        assert_eq!(self.refs.release(pfn), want, "release({pfn}), was {was}");
        self.model_release(pfn);
    }

    /// 只动朴素表（真表已由被测函数自己动过）。
    fn model_release(&mut self, pfn: usize) {
        self.naive[pfn] -= 1;
        if self.naive[pfn] == 0 {
            self.free.push(pfn);
            self.content[pfn] = 0;
        }
    }
}

/// 销毁一本账：先解掉全部映射，再逐页放引，账离池。池空了就补一本。
fn destroy(w: &mut World, i: usize) {
    let pages = w.pages[i].as_ref().unwrap().clone();
    for (p, pm) in pages.iter().enumerate() {
        let led = w.ledgers[i].as_mut().unwrap();
        for _ in 0..pm.wmapcnt {
            led.untrack_map(p * PAGE_SIZE, PAGE_SIZE, true);
        }
        for _ in pm.wmapcnt as u32..pm.mapcnt as u32 {
            led.untrack_map(p * PAGE_SIZE, PAGE_SIZE, false);
        }
    }
    let pas: Vec<usize> = w.ledgers[i].as_ref().unwrap().droppable_pages().map(|(p, _)| p).collect();
    for p in pas {
        let pa = w.ledgers[i].as_mut().unwrap().mark_decommitted(p).unwrap();
        w.drop_ref(pa / PAGE_SIZE);
    }
    w.ledgers[i] = None;
    w.pages[i] = None;
    if w.ledgers.iter().all(Option::is_none) {
        w.spawn();
    }
}

fn full_check(w: &World, step: usize) {
    for (i, led) in w.ledgers.iter().enumerate() {
        let (Some(led), Some(model)) = (led.as_ref(), w.pages[i].as_ref()) else { continue };
        for (p, m) in model.iter().enumerate() {
            let v = led.page_view(p);
            assert_eq!((v.pa, v.mapcnt, v.wmapcnt, v.clean), (m.pa(), m.mapcnt, m.wmapcnt, m.clean), "ledger {i} page {p}, step {step}");
            // 分享律：被分享的页身上没有可写映射。
            assert!(m.pfn == 0 || m.wmapcnt == 0 || w.naive[m.pfn] <= 1, "sharing law, ledger {i} page {p}, step {step}");
        }
        assert_eq!(led.committed_count(), model.iter().filter(|m| m.pfn != 0).count(), "ledger {i}, step {step}");
    }
    for pfn in PFN_BASE..w.next_pfn {
        assert_eq!(w.refs.get(pfn), w.naive[pfn], "refcnt of pfn {pfn}, step {step}");
        assert_eq!(w.content[pfn] == 0, w.naive[pfn] == 0, "frame liveness of pfn {pfn}, step {step}");
    }
    assert_eq!(w.refs.frames(), w.naive.iter().filter(|c| **c > 0).count(), "frames(), step {step}");
}

#[derive(Debug, Default)]
struct Meter {
    commit: u32,
    inplace: u32,
    cow: u32,
    snap_ok: u32,
    snap_mapped: u32,
    snap_full: u32,
    decommit: u32,
    map: u32,
    ro_forced: u32,
    clean: u32,
    destroy: u32,
    max_shared: u32,
}

#[test]
fn cow_refs_and_snapshots_balance_over_20000_steps() {
    let mut rng = 0x5eed_0000_0000_0103u64;
    let mut w = World::new();
    let mut m = Meter::default();
    for step in 0..STEPS {
        let ids: Vec<usize> = (0..w.ledgers.len()).filter(|i| w.ledgers[*i].is_some()).collect();
        let i = ids[(splitmix64(&mut rng) as usize) % ids.len()];
        let model = w.pages[i].as_ref().unwrap();
        // 子账只有快照区间那么长：选页与区间钳位都按本账的实际页数，不按 PAGES。
        let npages = model.len();
        let present: Vec<usize> = model.iter().enumerate().filter(|(_, pm)| pm.pfn != 0).map(|(p, _)| p).collect();
        let p = if !present.is_empty() && splitmix64(&mut rng) % 10 < 6 {
            let k = present[(splitmix64(&mut rng) as usize) % present.len()];
            (k + usize::from(splitmix64(&mut rng) % 2 == 0)) % npages
        } else {
            (splitmix64(&mut rng) as usize) % npages
        };
        let pm = model[p];
        let roll = splitmix64(&mut rng) % 100;
        match roll {
            0..=19 => {
                // 提交：出帧、登记引用、落账。
                if pm.pfn == 0 {
                    let (pfn, tag) = (w.alloc(), w.next_tag());
                    w.hold(pfn);
                    w.ledgers[i].as_mut().unwrap().mark_committed(p, Some(pfn * PAGE_SIZE)).expect("page slot");
                    w.content[pfn] = tag;
                    w.pages[i].as_mut().unwrap()[p] = Pm { pfn, mapcnt: pm.mapcnt, wmapcnt: pm.wmapcnt, clean: false };
                    m.commit += 1;
                }
            },
            20..=39 => {
                // 写：写路判定决定原地写还是先复制。
                if pm.pfn != 0 {
                    let old_pa = pm.pfn * PAGE_SIZE;
                    let shared = w.naive[pm.pfn] > 1;
                    let new_pfn = if shared { w.alloc() } else { 0 };
                    let (tag, kept) = (w.next_tag(), w.content[pm.pfn]);
                    m.max_shared = m.max_shared.max(w.naive[pm.pfn]);
                    let led = w.ledgers[i].as_mut().unwrap();
                    let plan = write_plan(led, &w.refs, p);
                    match plan {
                        WritePlan::InPlace(pa) => {
                            assert_eq!(pa, old_pa, "in place keeps the frame, step {step}");
                            assert!(!shared, "in place only when exclusive, step {step}");
                            w.content[pm.pfn] = tag;
                            led.mark_dirty(p * PAGE_SIZE, PAGE_SIZE).unwrap();
                            // 原地写即标脏：模型同步。
                            w.pages[i].as_mut().unwrap()[p].clean = false;
                            m.inplace += 1;
                        },
                        WritePlan::Copy(pa) => {
                            assert_eq!(pa, old_pa, "copy starts from the shared frame, step {step}");
                            assert!(shared, "copy only when shared, step {step}");
                            assert_eq!(cow_break(led, &mut w.refs, p, new_pfn * PAGE_SIZE).unwrap(), old_pa, "cow_break, step {step}");
                            w.naive[new_pfn] += 1;
                            w.model_release(pm.pfn);
                            w.content[new_pfn] = tag;
                            let e = &mut w.pages[i].as_mut().unwrap()[p];
                            e.pfn = new_pfn;
                            e.clean = false;
                            // 快照语义：留在旧帧上的持有者内容不变。
                            assert_eq!(w.content[pm.pfn], kept, "old frame content preserved, step {step}");
                            m.cow += 1;
                        },
                        WritePlan::Absent => panic!("the model says page {p} is present, step {step}"),
                    }
                }
            },
            40..=52 => {
                // 建快照子账：可写映射着的页挡住它；在场的账到上限则作罢。
                let len = (1 + (splitmix64(&mut rng) as usize) % 8).min(npages - p);
                let blocked = (p..p + len).any(|q| model[q].pfn != 0 && model[q].wmapcnt > 0);
                if w.ledgers.iter().filter(|l| l.is_some()).count() >= MAX_LEDGERS {
                    m.snap_full += 1;
                } else {
                    let got = cow_snapshot(w.ledgers[i].as_ref().unwrap(), &mut w.refs, p * PAGE_SIZE, len * PAGE_SIZE);
                    if blocked {
                        assert_eq!(got.err(), Some(CowError::Mapped), "snapshot blocked by a writable mapping, step {step}");
                        m.snap_mapped += 1;
                    } else {
                        let child = got.unwrap();
                        let mut pages = vec![Pm::default(); len];
                        for (q, pm) in pages.iter_mut().enumerate() {
                            let src = model[p + q];
                            if src.pfn != 0 {
                                *pm = Pm { pfn: src.pfn, mapcnt: 0, wmapcnt: 0, clean: src.clean };
                                w.naive[src.pfn] += 1;
                            }
                        }
                        assert_eq!(child.committed_count(), pages.iter().filter(|pm| pm.pfn != 0).count());
                        w.spawn_with(pages, child);
                        m.snap_ok += 1;
                    }
                }
            },
            53..=66 => {
                // 归还一页：末次引用才还帧。
                let want = if pm.pfn == 0 {
                    Err(VmoError::NotCommitted)
                } else if pm.mapcnt > 0 {
                    Err(VmoError::Mapped)
                } else {
                    Ok(())
                };
                let led = w.ledgers[i].as_mut().unwrap();
                assert_eq!(led.decommit_check(p * PAGE_SIZE, PAGE_SIZE).map(|_| ()), want, "decommit_check, step {step}");
                if want.is_ok() {
                    assert_eq!(led.mark_decommitted(p), pm.pa(), "returned PA, step {step}");
                    w.drop_ref(pm.pfn);
                    let e = &mut w.pages[i].as_mut().unwrap()[p];
                    e.pfn = 0;
                    e.clean = false;
                    m.decommit += 1;
                }
            },
            67..=79 => {
                // 映射：要写权限时按分享律定——被分享的页只许只读。
                let want_write = splitmix64(&mut rng) % 2 == 0;
                let writable = map_may_write(&w.refs, pm.pa(), want_write);
                w.ledgers[i].as_mut().unwrap().track_map(p * PAGE_SIZE, PAGE_SIZE, writable).expect("single page");
                let e = &mut w.pages[i].as_mut().unwrap()[p];
                e.mapcnt = e.mapcnt.saturating_add(1);
                if writable {
                    e.wmapcnt = e.wmapcnt.saturating_add(1);
                    e.clean = false;
                } else if want_write {
                    m.ro_forced += 1;
                }
                m.map += 1;
            },
            80..=87 => {
                // 解映射：按当初登记的可写与否原样撤。
                if pm.mapcnt > 0 {
                    let writable = if u16::from(pm.wmapcnt) == pm.mapcnt {
                        true
                    } else if pm.wmapcnt == 0 {
                        false
                    } else {
                        splitmix64(&mut rng) % 2 == 0
                    };
                    w.ledgers[i].as_mut().unwrap().untrack_map(p * PAGE_SIZE, PAGE_SIZE, writable);
                    let e = &mut w.pages[i].as_mut().unwrap()[p];
                    e.mapcnt -= 1;
                    if writable {
                        e.wmapcnt -= 1;
                    }
                }
            },
            88..=93 => {
                // 标净：可写映射着的已提交页挡住整段。
                let want = if pm.pfn != 0 && pm.wmapcnt > 0 { Err(VmoError::Mapped) } else { Ok(()) };
                assert_eq!(w.ledgers[i].as_mut().unwrap().mark_clean(p * PAGE_SIZE, PAGE_SIZE), want, "mark_clean, step {step}");
                if want.is_ok() {
                    if pm.pfn != 0 {
                        w.pages[i].as_mut().unwrap()[p].clean = true;
                    }
                    m.clean += 1;
                }
            },
            _ => {
                destroy(&mut w, i);
                m.destroy += 1;
            },
        }
        // 每步轻核：刚碰过的帧计数对齐。全量对拍每 16 步一次（Miri 代价）。
        if pm.pfn != 0 {
            assert_eq!(w.refs.get(pm.pfn), w.naive[pm.pfn], "refcnt of pfn {}, step {step}", pm.pfn);
        }
        if step % 16 == 15 {
            full_check(&w, step);
        }
    }
    full_check(&w, STEPS);
    // 序列真的走遍了各条路径，才有对拍的意义（子账只有 1–8 页、易填满，提交臂
    // 的实测量级在 1e3；其余阈值按本种子实测留足余量）。
    let Meter { commit, inplace, cow, snap_ok, snap_mapped, snap_full: _, decommit, map, ro_forced, clean, destroy: destroyed, max_shared } = m;
    assert!(commit > 1_000 && inplace > 300 && cow > 150, "{m:?}");
    assert!(snap_ok > 200 && snap_mapped > 60 && decommit > 100, "{m:?}");
    assert!(map > 1_000 && ro_forced > 40 && clean > 100 && destroyed > 100, "{m:?}");
    assert!(max_shared >= 4, "at least four holders shared one frame ({m:?})");

    // 清场：账全部销毁 → 帧池一笔不欠、引用表零节点。
    for i in 0..w.ledgers.len() {
        if w.ledgers[i].is_some() {
            destroy(&mut w, i);
        }
    }
    assert!(w.naive.iter().all(|c| *c == 0) && w.content.iter().all(|c| *c == 0));
    assert_eq!((w.refs.frames(), w.refs.metadata_bytes()), (0, 0));
    assert_eq!(w.free.len(), w.next_pfn - PFN_BASE);
}

#[test]
fn cow_refusals_and_ref_table_edges() {
    let mut refs = PageRefs::new();
    let mut led = RadixPageLedger::new_anon(4 * PAGE_SIZE).unwrap();
    // 不在册的页：写路 Absent，断开报 NotCommitted。
    assert_eq!(write_plan(&led, &refs, 0), WritePlan::Absent);
    assert_eq!(cow_break(&mut led, &mut refs, 0, PAGE_SIZE).err(), Some(CowError::NotCommitted));
    // 提交但不登记引用：快照报 Unregistered，账与表一字未动。
    led.mark_committed(0, Some(5 * PAGE_SIZE)).unwrap();
    assert_eq!(cow_snapshot(&led, &mut refs, 0, PAGE_SIZE).err(), Some(CowError::Unregistered));
    assert_eq!(refs.frames(), 0);
    // 登记后独占：原地写；断开报 NotShared。
    assert_eq!(refs.retain(5), Ok(1));
    assert_eq!(write_plan(&led, &refs, 0), WritePlan::InPlace(5 * PAGE_SIZE));
    assert_eq!(cow_break(&mut led, &mut refs, 0, PAGE_SIZE * 6).err(), Some(CowError::NotShared));
    // 分享之后：写路 Copy；映射要写权限被降成只读。
    let mut child = cow_snapshot(&led, &mut refs, 0, 4 * PAGE_SIZE).unwrap();
    assert_eq!((child.size(), child.committed_count(), refs.get(5)), (4 * PAGE_SIZE, 1, 2));
    assert_eq!(write_plan(&child, &refs, 0), WritePlan::Copy(5 * PAGE_SIZE));
    assert_eq!((map_may_write(&refs, Some(5 * PAGE_SIZE), true), map_may_write(&refs, Some(5 * PAGE_SIZE), false)), (false, false));
    assert!(map_may_write(&refs, None, true), "an absent page carries no sharing constraint");
    // 子账上写映射再建快照：Mapped。
    child.track_map(0, PAGE_SIZE, true).unwrap();
    assert_eq!(cow_snapshot(&child, &mut refs, 0, PAGE_SIZE).err(), Some(CowError::Mapped));
    // 引用数到顶：不再接受分享（Saturated），调用方改走深拷贝。
    for _ in 2..REFS_MAX {
        assert!(refs.retain(5).is_ok());
    }
    assert_eq!(refs.retain(5), Err(berry_vmoledger::RefError::Saturated));
    assert_eq!(cow_snapshot(&led, &mut refs, 0, PAGE_SIZE).err(), Some(CowError::Saturated));
    assert_eq!(refs.get(5), REFS_MAX, "the cap never wraps");
    // 放引：表里没有的帧报 Unknown，绝不判成末次。
    assert_eq!(refs.release(9_999), Release::Unknown);
    let btree: BTreeMap<usize, u32> = refs.iter().collect();
    assert_eq!(btree.get(&5), Some(&REFS_MAX));
}
