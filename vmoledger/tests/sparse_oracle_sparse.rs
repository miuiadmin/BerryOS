//! W1-4 第 1 刀 Oracle 对拍之二：大稀疏 VMO 的元数据只跟在册页走。
//!
//! 一本 128 TiB 的账（2^35 − 1 页；稠密账在这本账上要 256 GiB 元数据），确定
//! 性伪随机序列在全域撒页：低页号、顶页号、全域各占一份，一半锚在已在册的
//! 页旁边。朴素参照是一张 `BTreeMap<页号, 账>` 加一个帧池。每 32 步做一次
//! 全量对拍，其中钉死一条结构律：**基数树的节点数恰等于在册页的各级前缀
//! 去重数之和**——叶块数 = 页号 >> 6 的去重数，枝数 = 根一个加 2 到 `h−1`
//! 层各层 `页号 >> 6L` 的去重数。元数据因此只正比于在册页，与容量无关，
//! 页清光后一个节点不剩。

use berry_vmoledger::{radix::height_for, RadixPageLedger, TreeStats, VmoError, PAGE_SIZE};
use std::collections::{BTreeMap, BTreeSet};

const STEPS: usize = 20_000;
/// 128 TiB − 4 KiB：2^35 − 1 页。
const SIZE: usize = (1usize << 47) - PAGE_SIZE;
const NPAGES: usize = SIZE / PAGE_SIZE;
const PA_BASE: usize = 0x4000_0000;

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pm {
    pa: Option<usize>,
    mapcnt: u16,
    wmapcnt: u8,
    clean: bool,
}

impl Pm {
    const EMPTY: Self = Self { pa: None, mapcnt: 0, wmapcnt: 0, clean: false };

    fn live(&self) -> bool {
        self.pa.is_some() || self.mapcnt > 0
    }
}

/// 参照：逐页线性表 + 帧池。
struct World {
    led: RadixPageLedger,
    pages: BTreeMap<usize, Pm>,
    free: Vec<usize>,
    next_pfn: usize,
}

impl World {
    fn new() -> Self {
        Self { led: RadixPageLedger::new_anon(SIZE).unwrap(), pages: BTreeMap::new(), free: Vec::new(), next_pfn: PA_BASE / PAGE_SIZE }
    }

    fn alloc(&mut self) -> usize {
        let pfn = self.free.pop().unwrap_or_else(|| {
            let p = self.next_pfn;
            self.next_pfn += 1;
            p
        });
        pfn * PAGE_SIZE
    }

    fn release(&mut self, pa: usize) {
        self.free.push(pa / PAGE_SIZE);
    }
}

fn expect_decommit(pages: &BTreeMap<usize, Pm>, first: usize, n: usize) -> Result<(), VmoError> {
    if first + n > NPAGES {
        return Err(VmoError::OutOfRange);
    }
    for p in first..first + n {
        match pages.get(&p) {
            None | Some(Pm { pa: None, .. }) => return Err(VmoError::NotCommitted),
            Some(m) if m.mapcnt > 0 => return Err(VmoError::Mapped),
            _ => {},
        }
    }
    Ok(())
}

/// 结构律：节点数 = 在册页的各级前缀去重数之和。
fn expect_stats(pages: &BTreeMap<usize, Pm>) -> TreeStats {
    let keys: Vec<usize> = pages.keys().copied().collect();
    let height = keys.last().map_or(0, |k| height_for(*k));
    let leaves = keys.iter().map(|k| k >> 6).collect::<BTreeSet<_>>().len();
    let mut branches = usize::from(height >= 2);
    for level in 2..height {
        branches += keys.iter().map(|k| k >> (6 * level)).collect::<BTreeSet<_>>().len();
    }
    TreeStats { leaves, branches }
}

fn check(w: &World, rng: &mut u64) {
    let led = &w.led;
    assert_eq!((led.size(), led.npages()), (SIZE, NPAGES));
    assert_eq!(led.committed_count(), w.pages.values().filter(|m| m.pa.is_some()).count(), "committed_count");
    assert_eq!(led.mapped_count(), w.pages.values().filter(|m| m.mapcnt > 0).count(), "mapped_count");
    assert_eq!(led.any_mapped(), w.pages.values().any(|m| m.mapcnt > 0), "any_mapped");
    for (p, m) in &w.pages {
        let v = led.page_view(*p);
        assert_eq!((v.pa, v.mapcnt, v.wmapcnt, v.clean), (m.pa, m.mapcnt, m.wmapcnt, m.clean), "page {p}");
    }
    let want: Vec<(usize, usize)> =
        w.pages.iter().filter(|(_, m)| m.pa.is_some() && m.mapcnt == 0).map(|(p, m)| (*p, m.pa.unwrap())).collect();
    assert_eq!(led.droppable_pages().collect::<Vec<_>>(), want, "droppable_pages");
    // 不在册的页：全零视图。模型为空时等价于「整本账查什么都是空」。
    if w.pages.is_empty() {
        assert_eq!(led.stats(), TreeStats::default(), "an empty ledger keeps no node");
    }
    for _ in 0..48 {
        let p = splitmix64(rng) as usize % NPAGES;
        if !w.pages.contains_key(&p) {
            let v = led.page_view(p);
            assert_eq!((v.pa, v.mapcnt, v.wmapcnt, v.clean), (None, 0, 0, false), "absent page {p}");
        }
    }
    let stats = led.stats();
    assert_eq!(stats, expect_stats(&w.pages), "nodes track the prefixes of live pages only");
    assert_eq!(led.metadata_bytes(), stats.leaves * 512 + stats.branches * 1024);
}

#[derive(Debug, Default)]
struct Meter {
    commit_ok: u32,
    decommit_ok: u32,
    map_ok: u32,
    unmap_ok: u32,
    /// `[OutOfRange, NotCommitted, Mapped]`
    decommit_err: [u32; 4],
    clean_refused: u32,
    clean_ok: u32,
    max_live: usize,
    max_height: u8,
}

#[test]
fn huge_sparse_vmo_metadata_tracks_live_pages_over_20000_steps() {
    let mut rng = 0x5eed_0000_0000_0102u64;
    let mut w = World::new();
    let mut m = Meter::default();
    for step in 0..STEPS {
        let live: Vec<usize> = w.pages.keys().copied().collect();
        let page = if !live.is_empty() && splitmix64(&mut rng) % 10 < 5 {
            let k = live[(splitmix64(&mut rng) as usize) % live.len()];
            let drift = (splitmix64(&mut rng) % 3) as isize - 1;
            (k as isize + drift).clamp(0, NPAGES as isize) as usize
        } else {
            match splitmix64(&mut rng) % 4 {
                0 => (splitmix64(&mut rng) as usize) % 4_096,
                1 => NPAGES - 1 - (splitmix64(&mut rng) as usize) % 4_096,
                _ => (splitmix64(&mut rng) as usize) % NPAGES,
            }
        };
        let n = 1 + (splitmix64(&mut rng) as usize) % 4;
        let (off, len) = (page * PAGE_SIZE, n * PAGE_SIZE);
        // 区间越出账顶：带界检的入口一律 OutOfRange。
        let over = page + n > NPAGES;
        let roll = splitmix64(&mut rng) % 100;
        let writable = splitmix64(&mut rng) % 2 == 0;
        match roll {
            0..=29 => {
                let want = if page + n > NPAGES { Err(VmoError::OutOfRange) } else { Ok(()) };
                assert_eq!(w.led.reserve(off, len).map(|_| ()), want, "reserve, step {step}");
                if want.is_ok() {
                    for p in page..page + n {
                        if w.led.page_pa(p).is_none() {
                            let pa = w.alloc();
                            w.led.mark_committed(p, Some(pa)).expect("reserved page");
                            let e = w.pages.entry(p).or_insert(Pm::EMPTY);
                            e.pa = Some(pa);
                            e.clean = false;
                        }
                    }
                    m.commit_ok += 1;
                }
            },
            30..=49 => {
                let want = expect_decommit(&w.pages, page, n);
                assert_eq!(w.led.decommit_check(off, len).map(|_| ()), want, "decommit_check, step {step}");
                match want {
                    Ok(()) => {
                        for p in page..page + n {
                            let got = w.led.mark_decommitted(p);
                            let was = w.pages.get_mut(&p).unwrap().pa.take();
                            assert_eq!(got, was, "returned PA, page {p}");
                            w.release(got.unwrap());
                        }
                        w.pages.retain(|_, pm| pm.live());
                        m.decommit_ok += 1;
                    },
                    Err(e) => m.decommit_err[match e {
                        VmoError::OutOfRange => 0,
                        VmoError::NotCommitted => 1,
                        VmoError::Mapped => 2,
                        _ => 3,
                    }] += 1,
                }
            },
            50..=69 => {
                if over {
                    assert_eq!(w.led.track_map(off, len, writable), Err(VmoError::OutOfRange), "track_map past the top, step {step}");
                } else {
                    w.led.track_map(off, len, writable).expect("small range");
                    for p in page..page + n {
                        let e = w.pages.entry(p).or_insert(Pm::EMPTY);
                        e.mapcnt = e.mapcnt.saturating_add(1);
                        if writable {
                            e.wmapcnt = e.wmapcnt.saturating_add(1);
                            e.clean = false;
                        }
                    }
                    m.map_ok += 1;
                }
            },
            70..=84 => {
                w.led.untrack_map(off, len, writable);
                for p in page..(page + n).min(NPAGES) {
                    if let Some(e) = w.pages.get_mut(&p) {
                        e.mapcnt = e.mapcnt.saturating_sub(1);
                        if writable {
                            e.wmapcnt = e.wmapcnt.saturating_sub(1);
                        }
                        // 镜像库的防御钳位：撤销的 writable 与登记不一致时，可写
                        // 计数不得高于映射计数（本臂的 writable 是随机抽的，专为
                        // 踩这条）。按 u16 比，mapcnt ≥ 256 时 `as u8` 不回绕。
                        if u16::from(e.wmapcnt) > e.mapcnt {
                            e.wmapcnt = e.mapcnt as u8;
                        }
                    }
                }
                w.pages.retain(|_, pm| pm.live());
                m.unmap_ok += 1;
            },
            85..=89 => {
                let blocked = (page..(page + n).min(NPAGES))
                    .any(|p| w.pages.get(&p).is_some_and(|pm| pm.pa.is_some() && pm.wmapcnt > 0));
                let want = if over {
                    Err(VmoError::OutOfRange)
                } else if blocked {
                    Err(VmoError::Mapped)
                } else {
                    Ok(())
                };
                assert_eq!(w.led.mark_clean(off, len), want, "mark_clean, step {step}");
                if want.is_ok() {
                    for p in page..page + n {
                        if let Some(e) = w.pages.get_mut(&p) {
                            if e.pa.is_some() {
                                e.clean = true;
                            }
                        }
                    }
                    m.clean_ok += 1;
                } else if blocked && !over {
                    m.clean_refused += 1;
                }
            },
            _ => {
                assert_eq!(
                    w.led.mark_dirty(off, len).map(|_| ()),
                    if over { Err(VmoError::OutOfRange) } else { Ok(()) },
                    "mark_dirty, step {step}"
                );
                for p in page..(page + n).min(NPAGES) {
                    if let Some(e) = w.pages.get_mut(&p) {
                        e.clean = false;
                    }
                }
            },
        }
        m.max_live = m.max_live.max(w.pages.len());
        m.max_height = m.max_height.max(w.led.tree_height());
        if step % 32 == 31 {
            check(&w, &mut rng);
        }
    }
    check(&w, &mut rng);
    // 序列真的走遍了各条路径，才有对拍的意义。
    assert!(m.commit_ok > 1_000 && m.decommit_ok > 200 && m.map_ok > 500, "{m:?}");
    // 随机游走可达的两种归还拒因都要出现过；越顶（OutOfRange）按页选设计期望
    // 不到 1 次，改由下面的定向探针钉。
    assert!(m.decommit_err[1..3].iter().all(|e| *e > 0), "{m:?}");
    assert_eq!(w.led.decommit_check((NPAGES - 1) * PAGE_SIZE, 2 * PAGE_SIZE), Err(VmoError::OutOfRange), "range past the top");
    assert_eq!(w.led.reserve(NPAGES * PAGE_SIZE, PAGE_SIZE), Err(VmoError::OutOfRange), "reserve past the top");
    assert_eq!(w.led.track_map((NPAGES - 1) * PAGE_SIZE, 2 * PAGE_SIZE, false), Err(VmoError::OutOfRange), "map past the top");
    assert!(m.clean_ok > 100 && m.clean_refused > 50, "{m:?}");
    assert!(m.max_live >= 120, "live pages peaked at {} ({m:?})", m.max_live);
    // 顶页号（2^35 − 1）在册过：树高到过 6 层；128 TiB 的账最矮时一层都不占。
    assert_eq!(m.max_height, 6, "{m:?}");
    assert!(core::mem::size_of::<RadixPageLedger>() <= 160, "ledger header is a constant-size struct");

    // 清场：解掉全部映射、归还全部页 → 零节点，帧池回到起手的张数。
    let mapped: Vec<usize> = w.pages.iter().filter(|(_, pm)| pm.mapcnt > 0).map(|(p, _)| *p).collect();
    for p in mapped {
        let (cnt, wm) = (w.pages[&p].mapcnt as u32, w.pages[&p].wmapcnt as u32);
        for _ in 0..wm {
            w.led.untrack_map(p * PAGE_SIZE, PAGE_SIZE, true);
        }
        for _ in wm..cnt {
            w.led.untrack_map(p * PAGE_SIZE, PAGE_SIZE, false);
        }
    }
    assert!(!w.led.any_mapped() && w.led.mapped_count() == 0);
    let pas: Vec<usize> = w.led.droppable_pages().map(|(p, _)| p).collect();
    for p in pas {
        w.led.mark_decommitted(p);
    }
    assert_eq!(w.led.committed_count(), 0);
    assert_eq!(w.led.stats(), TreeStats::default(), "nothing retained on a 128 TiB ledger");
}
