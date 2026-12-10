//! W1-4 第 1 刀 Oracle 对拍之一：稀疏页账的公共面与现役稠密账逐项同律。
//!
//! 确定性伪随机操作序列（splitmix64，无环境熵）同时驱动 `PageLedger`（内核
//! 现役的稠密账，这里当参照）与 `RadixPageLedger`，另备一张朴素数组记逐页映射
//! 计数（稠密账不公开这一项）。每一步之后核对：逐页后备 PA、映射计数、
//! `any_mapped`、在册页数、销毁可还页序列、整幅提交性查询；写操作的返回值
//! 逐步当场比对。覆盖要求：提交、归还、映射、解映射、四类错误码都真的出现过。

use berry_vmoledger::{
    copy_gate, walk_copy, PageLedger, PageRefs, RadixPageLedger, VmoError, PAGE_SIZE,
};

const STEPS: usize = 20_000;
/// 账的最大页数：小账走密集路径，逐页对拍才有意义。
const MAX_PAGES: usize = 96;
/// 模型数组的页数：比最大账多几页，越界探针也落得进来。
const PROBE: usize = MAX_PAGES + 4;
const PA_BASE: usize = 0x4000_0000;

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// 模拟 kernel 臂的提交：资格判两边当场比，再只给未提交页落账。
fn commit(dense: &mut PageLedger, sparse: &mut RadixPageLedger, off: usize, len: usize, pa_base: usize) {
    assert_eq!(
        dense.commit_pages(off, len),
        sparse.commit_pages(off, len),
        "commit_pages({off:#x}, {len:#x})"
    );
    if let Ok(range) = dense.commit_pages(off, len) {
        for p in range.iter() {
            if dense.page_pa(p).is_none() {
                let pa = pa_base + p * PAGE_SIZE;
                dense.mark_committed(p, Some(pa));
                sparse.mark_committed(p, Some(pa)).expect("host allocation never fails");
            }
        }
    }
}

/// 模拟 kernel 臂的归还：稠密账两个入口互相对齐，再与稀疏账比。
fn decommit(dense: &mut PageLedger, sparse: &mut RadixPageLedger, off: usize, len: usize) {
    let want = dense.decommit_pages(off, len);
    assert_eq!(
        dense.decommit_check(off, len).map(|_| ()),
        want.as_ref().map(|_| ()).map_err(|e| *e),
        "dense decommit_pages vs decommit_check ({off:#x}, {len:#x})"
    );
    match want {
        Ok((range, pas)) => {
            let got = sparse.decommit_check(off, len).expect("sparse agrees with dense");
            assert_eq!((got.first(), got.last()), (range.first(), range.last()));
            for (p, pa) in pas {
                assert_eq!(sparse.mark_decommitted(p), Some(pa), "returned PA, page {p}");
                assert_eq!(dense.mark_decommitted(p), Some(pa));
            }
        },
        Err(e) => assert_eq!(sparse.decommit_check(off, len), Err(e), "decommit error ({off:#x}, {len:#x})"),
    }
}

/// 每步之后的全量对拍。
fn check(dense: &PageLedger, sparse: &RadixPageLedger, mapcnt: &[u16], step: usize) {
    for p in 0..PROBE {
        assert_eq!(sparse.page_pa(p), dense.page_pa(p), "page_pa({p}), step {step}");
        assert_eq!(sparse.page_view(p).mapcnt, mapcnt[p], "mapcnt({p}), step {step}");
    }
    assert_eq!(sparse.size(), dense.size());
    assert_eq!(sparse.npages(), dense.npages());
    assert_eq!(sparse.any_mapped(), dense.any_mapped(), "any_mapped, step {step}");
    assert_eq!(
        sparse.committed_count(),
        (0..PROBE).filter(|p| dense.page_pa(*p).is_some()).count(),
        "committed_count, step {step}"
    );
    let d: Vec<(usize, usize)> = dense.droppable_pages().collect();
    let s: Vec<(usize, usize)> = sparse.droppable_pages().collect();
    assert_eq!(s, d, "droppable_pages, step {step}");
    assert_eq!(
        sparse.ensure_committed(0, sparse.size()),
        dense.ensure_committed(0, dense.size()),
        "ensure_committed(whole), step {step}"
    );
}

#[derive(Debug, Default)]
struct Meter {
    commit_ok: u32,
    decommit_ok: u32,
    map_ok: u32,
    /// `[OutOfRange, Unaligned, NotCommitted, Mapped]`
    commit_err: [u32; 4],
    decommit_err: [u32; 4],
    max_committed: usize,
}

fn err_index(e: VmoError) -> usize {
    match e {
        VmoError::OutOfRange => 0,
        VmoError::Unaligned => 1,
        VmoError::NotCommitted => 2,
        VmoError::Mapped => 3,
        _ => unreachable!("no other error on an anonymous ledger"),
    }
}

#[test]
fn sparse_matches_dense_ledger_over_20000_steps() {
    let mut rng = 0x5eed_0000_0000_0101u64;
    let mut meter = Meter::default();
    let pages = 1 + (splitmix64(&mut rng) as usize % MAX_PAGES);
    // 故意带零头：建账取整律两边同。
    let mut dense = PageLedger::new_anon(pages * PAGE_SIZE + 0x123).unwrap();
    let mut sparse = RadixPageLedger::new_anon(pages * PAGE_SIZE + 0x123).unwrap();
    let mut mapcnt = vec![0u16; PROBE];
    for step in 0..STEPS {
        if step % 500 == 499 {
            // 换一本账：页数与零头都重新抽。
            let pages = 1 + (splitmix64(&mut rng) as usize % MAX_PAGES);
            let odd = (splitmix64(&mut rng) as usize % 3) * 0x345;
            dense = PageLedger::new_anon(pages * PAGE_SIZE + odd).unwrap();
            sparse = RadixPageLedger::new_anon(pages * PAGE_SIZE + odd).unwrap();
            mapcnt.iter_mut().for_each(|c| *c = 0);
            check(&dense, &sparse, &mapcnt, step);
        }
        let npages = dense.npages();
        let roll = splitmix64(&mut rng) % 100;
        // 页偏移：一成越界一两页，其余界内；八分之一带半页零头（走 Unaligned）。
        let page = if splitmix64(&mut rng) % 10 == 9 {
            npages + (splitmix64(&mut rng) as usize % 2)
        } else {
            splitmix64(&mut rng) as usize % npages
        };
        let off = page * PAGE_SIZE + usize::from(splitmix64(&mut rng) % 8 == 0) * (PAGE_SIZE / 2);
        let len = (1 + splitmix64(&mut rng) as usize % 5) * PAGE_SIZE;
        let pa_base = PA_BASE + (step % 7) * 0x10_0000;
        if roll < 30 {
            commit(&mut dense, &mut sparse, off, len, pa_base);
            match sparse.commit_pages(off, len) {
                Ok(_) => meter.commit_ok += 1,
                Err(e) => meter.commit_err[err_index(e)] += 1,
            }
        } else if roll < 55 {
            // 先计资格再归还：归还不是幂等的，事后复查只会得到 NotCommitted。
            match sparse.decommit_check(off, len) {
                Ok(_) => meter.decommit_ok += 1,
                Err(e) => meter.decommit_err[err_index(e)] += 1,
            }
            decommit(&mut dense, &mut sparse, off, len);
        } else if roll < 95 {
            // 映射与解映射只发界内区间（kernel 两条路径的前置），同臂、按状态
            // 均值回归：区间里有映射就偏向解映射（2/3）。分成两臂等概率的话
            // mapcnt 随机游走只升不降，归还臂永远撞 Mapped、一次都不成。
            let first = splitmix64(&mut rng) as usize % npages;
            let n = (1 + splitmix64(&mut rng) as usize % 4).min(npages - first);
            let (off, len) = (first * PAGE_SIZE, n * PAGE_SIZE);
            let mapped = mapcnt[first..first + n].iter().any(|c| *c > 0);
            if mapped && splitmix64(&mut rng) % 3 != 0 {
                dense.untrack_map(off, len);
                sparse.untrack_map(off, len, false);
                for c in &mut mapcnt[first..first + n] {
                    *c = c.saturating_sub(1);
                }
            } else {
                dense.track_map(off, len);
                sparse.track_map(off, len, false).expect("pages reserved or present");
                for c in &mut mapcnt[first..first + n] {
                    *c = c.saturating_add(1);
                }
                meter.map_ok += 1;
            }
        } else {
            // 读写三道门与分段推进：判序和推进律只有一份，两边逐段相同。
            let got = copy_gate(&sparse, off, len);
            assert_eq!(got, copy_gate(&dense, off, len), "copy_gate ({off:#x}, {len:#x}), step {step}");
            if got.is_ok() {
                let (mut a, mut b) = (Vec::new(), Vec::new());
                walk_copy(&dense, off, len, |pa, o, n| a.push((pa, o, n)));
                walk_copy(&sparse, off, len, |pa, o, n| b.push((pa, o, n)));
                assert_eq!(a, b, "walk_copy segments, step {step}");
            }
        }
        check(&dense, &sparse, &mapcnt, step);
        meter.max_committed = meter.max_committed.max(sparse.committed_count());
    }
    // 序列真的走遍了各条路径，才有对拍的意义。
    let m = &meter;
    assert!(m.commit_ok > 1_000 && m.decommit_ok > 300 && m.map_ok > 1_000, "{m:?}");
    // commit 是幂等资格判：匿名账上可达的错误只有越界与未对齐（NotCommitted/
    // Mapped 不在它的域里），只钉这两样。
    assert!(m.commit_err[..2].iter().all(|e| *e > 0), "commit errors {m:?}");
    assert!(m.decommit_err.iter().all(|e| *e > 0), "decommit errors {m:?}");
    assert!(m.max_committed >= 24, "dense fill reached {m:?}");
    // 收尾清账：先解掉全部映射（带映射的页不可归还；映射未提交页也会落槽记
    // 计数），再把在册页全部归还——稀疏账一个节点不剩。
    for (p, c) in mapcnt.iter().enumerate() {
        for _ in 0..*c {
            sparse.untrack_map(p * PAGE_SIZE, PAGE_SIZE, false);
        }
    }
    assert!(!sparse.any_mapped());
    let pas: Vec<usize> = sparse.droppable_pages().map(|(p, _)| p).collect();
    for p in pas {
        sparse.mark_decommitted(p);
    }
    assert_eq!(sparse.committed_count(), 0);
    assert_eq!(sparse.stats(), Default::default(), "no metadata retained");
}

#[test]
fn mmio_contiguous_and_pinned_match_dense() {
    // MMIO 窗口：双侧对齐执法、设备 PA 不进页账、映射计数照建。
    assert_eq!(RadixPageLedger::new_mmio(0x0900_0100, 0x200).err(), Some(VmoError::Unaligned));
    assert_eq!(RadixPageLedger::new_mmio(0x0900_0000, 0x2200).err(), Some(VmoError::Unaligned));
    assert_eq!(RadixPageLedger::new_mmio(0x0900_0000, 0).err(), Some(VmoError::OutOfRange));
    let mut dense = PageLedger::new_mmio(0x0900_0000, 4 * PAGE_SIZE).unwrap();
    let mut sparse = RadixPageLedger::new_mmio(0x0900_0000, 4 * PAGE_SIZE).unwrap();
    assert!(sparse.is_mmio() && sparse.is_mmio() == dense.is_mmio());
    assert_eq!(sparse.mmio_pa_range(), dense.mmio_pa_range());
    for p in 0..6 {
        assert_eq!(sparse.page_pa(p), dense.page_pa(p), "mmio page {p}");
    }
    assert_eq!(sparse.commit_pages(0, PAGE_SIZE), dense.commit_pages(0, PAGE_SIZE));
    assert_eq!(sparse.decommit_check(0, PAGE_SIZE), Err(VmoError::NotSupported));
    assert_eq!(sparse.mark_committed(0, Some(PAGE_SIZE)), Err(VmoError::NotSupported));
    assert_eq!(sparse.mark_decommitted(0), None);
    sparse.track_map(0, 3 * PAGE_SIZE, false).unwrap();
    dense.track_map(0, 3 * PAGE_SIZE);
    assert!(sparse.any_mapped());
    assert_eq!(sparse.any_mapped(), dense.any_mapped());
    assert_eq!((sparse.page_view(2).mapcnt, sparse.page_view(3).mapcnt), (1, 0));
    sparse.untrack_map(0, 3 * PAGE_SIZE, false);
    assert!(!sparse.any_mapped());
    assert_eq!(sparse.droppable_pages().count(), 0);
    assert_eq!(sparse.stats(), Default::default(), "map counts on a device window leave no node behind");

    // 连续阶块：创建即全量登记、钉死、映射中不整阶归还。
    assert_eq!(RadixPageLedger::new_contiguous(5 * PAGE_SIZE, 0x4200_0000, 2).err(), Some(VmoError::OutOfRange));
    let mut contig = RadixPageLedger::new_contiguous(3 * PAGE_SIZE, 0x4200_0000, 2).unwrap();
    let dense = PageLedger::new_contiguous(3 * PAGE_SIZE, 0x4200_0000, 2).unwrap();
    assert!(contig.is_contiguous() && contig.is_pinned());
    assert_eq!((contig.npages(), contig.committed_count()), (dense.npages(), 3));
    for p in 0..4 {
        assert_eq!(contig.page_pa(p), dense.page_pa(p), "contig page {p}");
    }
    assert_eq!(contig.decommit_check(0, PAGE_SIZE), Err(VmoError::NotSupported));
    assert_eq!(
        berry_vmoledger::cow_snapshot(&contig, &mut PageRefs::new(), 0, PAGE_SIZE).err(),
        Some(berry_vmoledger::CowError::NotSupported)
    );
    contig.track_map(0, PAGE_SIZE, true).unwrap();
    assert_eq!(contig.contig_drop_block(), None);
    contig.untrack_map(0, PAGE_SIZE, true);
    assert_eq!(contig.contig_drop_block(), Some((0x4200_0000, 2)));

    // 钉死的普通匿名账与零长度、越域两条稀疏账收紧面。
    let mut pinned = RadixPageLedger::new_anon(2 * PAGE_SIZE).unwrap();
    pinned.set_pinned();
    assert_eq!(pinned.decommit_check(0, PAGE_SIZE), Err(VmoError::NotSupported));
    let mut led = RadixPageLedger::new_anon(PAGE_SIZE).unwrap();
    assert_eq!(led.commit_pages(0, 0), Err(VmoError::OutOfRange));
    assert_eq!(led.decommit_check(0, 0), Err(VmoError::OutOfRange));
    assert_eq!(led.mark_committed(0, Some(1 << 40)), Err(VmoError::OutOfRange));
    assert_eq!(led.page_pa(0), None, "out-of-domain PA leaves no trace");
    assert_eq!(led.mark_committed(0, Some(0)), Err(VmoError::OutOfRange));
}
