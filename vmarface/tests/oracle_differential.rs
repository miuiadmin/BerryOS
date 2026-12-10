//! 条款 1 Oracle 对拍首刀（`berry-vmarface`）：确定性伪随机操作序列 × 朴素参考模型逐拍对拍。
//!
//! 随机源是 splitmix64（与 `user/berry-hnsw` 同形，无环境熵）。参考模型是一张线性区间表：
//! 活着的 `Vmar`、全空间扁平的叶表、父作用域里的占位表，各是普通数组，判定靠逐条扫描，
//! 不复用有序树的区间查询。每一步之后核对公开查询（`scope_bounds`、`check_slot`、
//! `find_leaf_at`、`demand_hit`）与各写操作的返回值；全程钉一条不变量：活区间零重叠。

use berry_vmarface::{
    LeafKind, PAGE_SIZE, ProtectedSpan, RemovedSpan, ROOT_VMAR_ID, VmarId, VmarTree, VmarTreeError,
};

/// 根作用域上下各留 8 页探针余量：越界与对齐两类错误都走得出来。
const BASE: usize = 0x20_0000;
const ROOT_PAGES: usize = 64;
const PROBE_PAGES: usize = ROOT_PAGES + 16;

type Meta = (usize, usize);

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Leaf {
    owner: VmarId,
    start: usize,
    len: usize,
    kind: LeafKind,
    perm: u8,
    meta: Meta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sub {
    parent: VmarId,
    start: usize,
    len: usize,
    child: VmarId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scope {
    parent: Option<VmarId>,
    base: usize,
    len: usize,
}

/// 朴素参考模型：三张线性表。
struct Naive {
    scopes: Vec<(VmarId, Scope)>,
    leaves: Vec<Leaf>,
    subs: Vec<Sub>,
    next_id: VmarId,
    /// `[unmap, protect]`：留下残余前缀或后缀的切分次数。
    partial: [u32; 2],
}

fn aligned(vaddr: usize, len: usize) -> bool {
    vaddr % PAGE_SIZE == 0 && len % PAGE_SIZE == 0 && len != 0
}

fn shifted(meta: Meta, delta: usize) -> Meta {
    (meta.0, meta.1 + delta)
}

/// 判序 `InvalidVmar -> Unaligned -> OutOfBounds -> Overlap`。
fn precheck(scope: Option<Scope>, vaddr: usize, len: usize) -> Result<usize, VmarTreeError> {
    let Some(s) = scope else { return Err(VmarTreeError::InvalidVmar) };
    if !aligned(vaddr, len) {
        return Err(VmarTreeError::Unaligned);
    }
    let (Some(end), Some(limit)) = (vaddr.checked_add(len), s.base.checked_add(s.len)) else {
        return Err(VmarTreeError::OutOfBounds);
    };
    if vaddr < s.base || end > limit {
        return Err(VmarTreeError::OutOfBounds);
    }
    Ok(end)
}

impl Naive {
    fn new_root(base: usize, len: usize) -> Self {
        Self {
            scopes: vec![(ROOT_VMAR_ID, Scope { parent: None, base, len })],
            leaves: Vec::new(),
            subs: Vec::new(),
            next_id: ROOT_VMAR_ID + 1,
            partial: [0; 2],
        }
    }
    fn scope(&self, id: VmarId) -> Option<Scope> {
        self.scopes.iter().find(|(sid, _)| *sid == id).map(|(_, s)| *s)
    }
    /// 槽位判定：重叠靠逐条扫叶表与占位表。
    fn slot(&self, id: VmarId, vaddr: usize, len: usize) -> Result<usize, VmarTreeError> {
        let end = precheck(self.scope(id), vaddr, len)?;
        let hits = |start: usize, slen: usize| start < end && vaddr < start + slen;
        if self.leaves.iter().any(|l| l.owner == id && hits(l.start, l.len))
            || self.subs.iter().any(|u| u.parent == id && hits(u.start, u.len))
        {
            return Err(VmarTreeError::Overlap);
        }
        Ok(end)
    }
    fn allocate_child(&mut self, parent: VmarId, vaddr: usize, len: usize) -> Result<VmarId, VmarTreeError> {
        self.slot(parent, vaddr, len)?;
        let child = self.next_id;
        self.next_id += 1;
        self.subs.push(Sub { parent, start: vaddr, len, child });
        self.scopes.push((child, Scope { parent: Some(parent), base: vaddr, len }));
        Ok(child)
    }
    fn insert_leaf(
        &mut self,
        owner: VmarId,
        vaddr: usize,
        len: usize,
        kind: LeafKind,
        perm: u8,
        meta: Meta,
    ) -> Result<(), VmarTreeError> {
        self.slot(owner, vaddr, len)?;
        self.leaves.push(Leaf { owner, start: vaddr, len, kind, perm, meta });
        Ok(())
    }
    /// 把本作用域的直接跨度按起点排开，要求从 `vaddr` 起无缝铺到 `end` 且全是叶
    /// （`mapped_only` 时还都得是 `Mapped`）。返回被触及的叶在 `leaves` 里的下标。
    fn cover(&self, id: VmarId, vaddr: usize, len: usize, mapped_only: bool) -> Result<Vec<usize>, VmarTreeError> {
        let scope = self.scope(id);
        let end = match precheck(scope, vaddr, len) {
            Ok(end) => end,
            Err(VmarTreeError::InvalidVmar) => return Err(VmarTreeError::InvalidVmar),
            Err(VmarTreeError::Unaligned) => return Err(VmarTreeError::Unaligned),
            Err(_) => return Err(VmarTreeError::NotMapped),
        };
        let mut spans: Vec<(usize, usize, Option<usize>)> = Vec::new();
        for (i, l) in self.leaves.iter().enumerate() {
            if l.owner == id {
                spans.push((l.start, l.len, Some(i)));
            }
        }
        for u in &self.subs {
            if u.parent == id {
                spans.push((u.start, u.len, None));
            }
        }
        spans.sort_by_key(|t| t.0);
        let mut cursor = vaddr;
        let mut touched = Vec::new();
        for (start, slen, leaf) in spans {
            if start + slen <= vaddr {
                continue;
            }
            if start >= end {
                break;
            }
            if start > cursor {
                return Err(VmarTreeError::NotMapped);
            }
            let Some(i) = leaf else { return Err(VmarTreeError::NotMapped) };
            if mapped_only && self.leaves[i].kind != LeafKind::Mapped {
                return Err(VmarTreeError::NotMapped);
            }
            touched.push(i);
            cursor = (start + slen).min(end);
        }
        if touched.is_empty() || cursor != end {
            return Err(VmarTreeError::NotMapped);
        }
        Ok(touched)
    }
    fn take_pieces(&mut self, id: VmarId, touched: &[usize]) -> Vec<Leaf> {
        let pieces: Vec<Leaf> = touched.iter().map(|i| self.leaves[*i]).collect();
        self.leaves.retain(|l| !(l.owner == id && pieces.iter().any(|p| p.start == l.start)));
        pieces
    }
    fn unmap(&mut self, id: VmarId, vaddr: usize, len: usize) -> Result<Vec<RemovedSpan<Meta>>, VmarTreeError> {
        let touched = self.cover(id, vaddr, len, false)?;
        let end = vaddr + len;
        let mut out = Vec::new();
        for p in self.take_pieces(id, &touched) {
            let p_end = p.start + p.len;
            let cut_start = vaddr.max(p.start);
            let cut_end = end.min(p_end);
            self.partial[0] += u32::from(p.start < vaddr || end < p_end);
            if p.start < vaddr {
                self.leaves.push(Leaf { len: vaddr - p.start, ..p });
            }
            if end < p_end {
                self.leaves.push(Leaf { start: end, len: p_end - end, meta: shifted(p.meta, end - p.start), ..p });
            }
            out.push(RemovedSpan {
                start: cut_start,
                len: cut_end - cut_start,
                kind: p.kind,
                perm: p.perm,
                meta: shifted(p.meta, cut_start - p.start),
            });
        }
        Ok(out)
    }
    fn protect(
        &mut self,
        id: VmarId,
        vaddr: usize,
        len: usize,
        new_perm: u8,
    ) -> Result<Vec<ProtectedSpan<Meta>>, VmarTreeError> {
        let touched = self.cover(id, vaddr, len, true)?;
        let end = vaddr + len;
        let mut out = Vec::new();
        for p in self.take_pieces(id, &touched) {
            let p_end = p.start + p.len;
            let mid_start = vaddr.max(p.start);
            let mid_end = end.min(p_end);
            self.partial[1] += u32::from(p.start < vaddr || end < p_end);
            if p.start < vaddr {
                self.leaves.push(Leaf { len: vaddr - p.start, ..p });
            }
            let mid_meta = shifted(p.meta, mid_start - p.start);
            self.leaves.push(Leaf { start: mid_start, len: mid_end - mid_start, perm: new_perm, meta: mid_meta, ..p });
            if end < p_end {
                self.leaves.push(Leaf { start: end, len: p_end - end, meta: shifted(p.meta, end - p.start), ..p });
            }
            out.push(ProtectedSpan {
                start: mid_start,
                len: mid_end - mid_start,
                old_perm: p.perm,
                new_perm,
                meta: mid_meta,
            });
        }
        Ok(out)
    }
    fn destroy(&mut self, id: VmarId) -> Vec<RemovedSpan<Meta>> {
        let mut out = Vec::new();
        self.destroy_into(id, &mut out);
        out
    }
    fn destroy_into(&mut self, id: VmarId, out: &mut Vec<RemovedSpan<Meta>>) {
        let Some(i) = self.scopes.iter().position(|(sid, _)| *sid == id) else { return };
        let (_, scope) = self.scopes.remove(i);
        if let Some(pid) = scope.parent {
            self.subs.retain(|u| !(u.parent == pid && u.child == id));
        }
        // 直接跨度按起点序走一遍：叶整段摘除，占位递归（父作用域已摘，不再摘占位）。
        let mut spans: Vec<(usize, Option<Leaf>, Option<VmarId>)> = Vec::new();
        for l in &self.leaves {
            if l.owner == id {
                spans.push((l.start, Some(*l), None));
            }
        }
        for u in &self.subs {
            if u.parent == id {
                spans.push((u.start, None, Some(u.child)));
            }
        }
        spans.sort_by_key(|t| t.0);
        for (_, leaf, child) in spans {
            if let Some(l) = leaf {
                self.leaves.retain(|x| !(x.owner == id && x.start == l.start));
                out.push(RemovedSpan { start: l.start, len: l.len, kind: l.kind, perm: l.perm, meta: l.meta });
            }
            if let Some(c) = child {
                self.destroy_into(c, out);
            }
        }
    }
    fn drain_all(&mut self) -> Vec<RemovedSpan<Meta>> {
        self.scopes.clear();
        self.subs.clear();
        let mut leaves = core::mem::take(&mut self.leaves);
        leaves.sort_by_key(|l| l.start);
        leaves
            .iter()
            .map(|l| RemovedSpan { start: l.start, len: l.len, kind: l.kind, perm: l.perm, meta: l.meta })
            .collect()
    }
    fn find_leaf_at(&self, va: usize) -> Option<Leaf> {
        self.leaves.iter().copied().find(|l| l.start <= va && va < l.start + l.len)
    }
    /// 最深的 `Vmar` 嵌套层数（根算 1）。
    fn max_depth(&self) -> usize {
        self.scopes
            .iter()
            .map(|(id, _)| {
                let mut depth = 1;
                let mut cur = self.scope(*id).and_then(|s| s.parent);
                while let Some(p) = cur {
                    depth += 1;
                    cur = self.scope(p).and_then(|s| s.parent);
                }
                depth
            })
            .max()
            .unwrap_or(0)
    }
}

/// 不变量：活区间两两不交，且没有同起点的两张叶。
fn assert_disjoint(model: &Naive, step: usize) {
    let mut sorted: Vec<Leaf> = model.leaves.clone();
    sorted.sort_by_key(|l| l.start);
    for pair in sorted.windows(2) {
        assert!(
            pair[0].start + pair[0].len <= pair[1].start,
            "活区间重叠，第 {step} 步：{:?} 与 {:?}",
            pair[0],
            pair[1]
        );
    }
}

#[derive(Debug, Default)]
struct Meter {
    child_ok: u32,
    leaf_ok: u32,
    unmap_ok: u32,
    unmap_split: u32,
    protect_ok: u32,
    protect_split: u32,
    unmap_partial: u32,
    protect_partial: u32,
    destroy_nonempty: u32,
    destroy_empty: u32,
    drain_calls: u32,
    /// `[Unaligned, OutOfBounds, Overlap, NotMapped, InvalidVmar]`
    slot_err: [u32; 5],
    range_err: [u32; 5],
    max_depth: usize,
    max_leaves: usize,
}

fn err_index(e: VmarTreeError) -> usize {
    match e {
        VmarTreeError::Unaligned => 0,
        VmarTreeError::OutOfBounds => 1,
        VmarTreeError::Overlap => 2,
        VmarTreeError::NotMapped => 3,
        VmarTreeError::InvalidVmar => 4,
    }
}

/// 根作用域上下各 8 页里的某个页起点；八分之一带半页偏移（走 `Unaligned`）。
fn addr(rng: &mut u64) -> usize {
    let page = (splitmix64(rng) % PROBE_PAGES as u64) as i64 - 8;
    let a = (BASE as i64 + page * PAGE_SIZE as i64) as usize;
    if splitmix64(rng) % 8 == 0 {
        a + PAGE_SIZE / 2
    } else {
        a
    }
}

fn length(rng: &mut u64) -> usize {
    const LENS: [usize; 5] = [1, 2, 3, 5, 8];
    let pages = LENS[(splitmix64(rng) % LENS.len() as u64) as usize];
    match splitmix64(rng) % 16 {
        0 => 0,
        1 => pages * PAGE_SIZE + PAGE_SIZE / 2,
        _ => pages * PAGE_SIZE,
    }
}

/// 挑作用域：八成从活着的里面挑，两成随机（可能是已销毁的或没发过的号）。
fn pick_scope(model: &Naive, rng: &mut u64) -> VmarId {
    if !model.scopes.is_empty() && splitmix64(rng) % 10 < 8 {
        let i = (splitmix64(rng) as usize) % model.scopes.len();
        model.scopes[i].0
    } else {
        splitmix64(rng) % (model.next_id + 3)
    }
}

/// 六成锚在一张现存的叶上（前一页、本页或后一页，容易走出切分），四成全随机。
fn pick_range(model: &Naive, rng: &mut u64) -> (VmarId, usize) {
    if !model.leaves.is_empty() && splitmix64(rng) % 10 < 6 {
        let l = model.leaves[(splitmix64(rng) as usize) % model.leaves.len()];
        let drift = (splitmix64(rng) % 3) as i64 - 1;
        return (l.owner, (l.start as i64 + drift * PAGE_SIZE as i64) as usize);
    }
    (pick_scope(model, rng), addr(rng))
}

fn check_queries(real: &VmarTree<Meta>, model: &Naive, rng: &mut u64, step: usize, meter: &mut Meter) {
    for (id, s) in &model.scopes {
        assert_eq!(real.scope_bounds(*id), Some((s.base, s.len)), "scope_bounds({id})，第 {step} 步");
    }
    for _ in 0..3 {
        let id = splitmix64(rng) % (model.next_id + 3);
        assert_eq!(real.scope_bounds(id), model.scope(id).map(|s| (s.base, s.len)), "scope_bounds({id})，第 {step} 步");
    }
    for _ in 0..6 {
        let (id, vaddr, len) = (pick_scope(model, rng), addr(rng), length(rng));
        let want = model.slot(id, vaddr, len);
        assert_eq!(real.check_slot(id, vaddr, len), want, "check_slot({id}, {vaddr:#x}, {len:#x})，第 {step} 步");
        if let Err(e) = want {
            meter.slot_err[err_index(e)] += 1;
        }
    }
    // 全空间逐页探针：叶都是整页的，逐页探一遍等于比对整张叶表。
    let as_tuple = |l: Option<berry_vmarface::ActiveLeaf<Meta>>| l.map(|l| (l.owner, l.start, l.len, l.kind, l.perm, l.meta));
    for page in -(8i64)..(PROBE_PAGES as i64 - 8) {
        let va = (BASE as i64 + page * PAGE_SIZE as i64) as usize;
        let leaf = model.find_leaf_at(va);
        let want = as_tuple(leaf.map(|l| berry_vmarface::ActiveLeaf {
            owner: l.owner,
            start: l.start,
            len: l.len,
            kind: l.kind,
            perm: l.perm,
            meta: l.meta,
        }));
        assert_eq!(as_tuple(real.find_leaf_at(va)), want, "find_leaf_at({va:#x})，第 {step} 步");
        let want_demand = if leaf.is_some_and(|l| l.kind == LeafKind::Demand) { want } else { None };
        assert_eq!(as_tuple(real.demand_hit(va)), want_demand, "demand_hit({va:#x})，第 {step} 步");
    }
    assert_disjoint(model, step);
    meter.max_depth = meter.max_depth.max(model.max_depth());
    meter.max_leaves = meter.max_leaves.max(model.leaves.len());
}

#[test]
fn vmar_tree_matches_naive_model_over_10000_steps() {
    const STEPS: usize = 10_000;
    let mut real = VmarTree::<Meta>::new_root(BASE, ROOT_PAGES * PAGE_SIZE);
    let mut model = Naive::new_root(BASE, ROOT_PAGES * PAGE_SIZE);
    let mut rng = 0x5eed_0000_0000_0001u64;
    let mut meter = Meter::default();
    for step in 0..STEPS {
        if model.scopes.is_empty() {
            // 整棵树被销毁或排空之后，两边同时从新的根开始；模型的切分计数先累进账。
            meter.unmap_partial += model.partial[0];
            meter.protect_partial += model.partial[1];
            real = VmarTree::new_root(BASE, ROOT_PAGES * PAGE_SIZE);
            model = Naive::new_root(BASE, ROOT_PAGES * PAGE_SIZE);
        }
        let roll = splitmix64(&mut rng) % 100;
        if roll < 20 {
            let (id, vaddr, len) = (pick_scope(&model, &mut rng), addr(&mut rng), length(&mut rng));
            let got = real.allocate_child(id, vaddr, len);
            assert_eq!(got, model.allocate_child(id, vaddr, len), "allocate_child({id}, {vaddr:#x}, {len:#x})，第 {step} 步");
            meter.child_ok += u32::from(got.is_ok());
        } else if roll < 56 {
            // 登记叶不锚在现存的叶上（锚上去必然重叠）：一半紧贴某张叶的右端（攒出相邻叶，
            // 解除与改权限才有跨段可切），一半随机；短区间为主。
            let (id, vaddr) = if !model.leaves.is_empty() && splitmix64(&mut rng) % 2 == 0 {
                let l = model.leaves[(splitmix64(&mut rng) % model.leaves.len() as u64) as usize];
                (l.owner, l.start + l.len)
            } else {
                (pick_scope(&model, &mut rng), addr(&mut rng))
            };
            let len = if splitmix64(&mut rng) % 4 == 0 { length(&mut rng) } else { (1 + splitmix64(&mut rng) % 3) as usize * PAGE_SIZE };
            let kind = if splitmix64(&mut rng) % 10 < 6 { LeafKind::Mapped } else { LeafKind::Demand };
            let perm = (splitmix64(&mut rng) % 8) as u8;
            let meta = ((splitmix64(&mut rng) % 4) as usize, (splitmix64(&mut rng) % 32) as usize * PAGE_SIZE);
            let got = real.insert_leaf(id, vaddr, len, kind, perm, meta);
            assert_eq!(got, model.insert_leaf(id, vaddr, len, kind, perm, meta), "insert_leaf({id}, {vaddr:#x}, {len:#x})，第 {step} 步");
            meter.leaf_ok += u32::from(got.is_ok());
        } else if roll < 72 {
            let (id, vaddr) = pick_range(&model, &mut rng);
            let len = length(&mut rng);
            let want = model.unmap(id, vaddr, len);
            assert_eq!(real.unmap_range(id, vaddr, len), want, "unmap_range({id}, {vaddr:#x}, {len:#x})，第 {step} 步");
            match &want {
                Ok(v) => {
                    meter.unmap_ok += 1;
                    meter.unmap_split += u32::from(v.len() >= 2);
                }
                Err(e) => meter.range_err[err_index(*e)] += 1,
            }
        } else if roll < 86 {
            let (id, vaddr) = pick_range(&model, &mut rng);
            let len = length(&mut rng);
            let new_perm = (splitmix64(&mut rng) % 8) as u8;
            let want = model.protect(id, vaddr, len, new_perm);
            assert_eq!(real.protect_range(id, vaddr, len, new_perm), want, "protect_range({id}, {vaddr:#x}, {len:#x})，第 {step} 步");
            match &want {
                Ok(v) => {
                    meter.protect_ok += 1;
                    meter.protect_split += u32::from(v.len() >= 2);
                }
                Err(e) => meter.range_err[err_index(*e)] += 1,
            }
        } else if roll < 90 {
            // 销毁：优先挑根以外的活作用域（毁根等于清场），偶尔随机号（已销毁的或没发过的）。
            let non_root: Vec<VmarId> = model.scopes.iter().map(|(id, _)| *id).filter(|id| *id != ROOT_VMAR_ID).collect();
            let id = if !non_root.is_empty() && splitmix64(&mut rng) % 10 < 8 {
                non_root[(splitmix64(&mut rng) as usize) % non_root.len()]
            } else {
                splitmix64(&mut rng) % (model.next_id + 3)
            };
            let want = model.destroy(id);
            assert_eq!(real.destroy_vmar(id), want, "destroy_vmar({id})，第 {step} 步");
            if want.is_empty() {
                meter.destroy_empty += 1;
            } else {
                meter.destroy_nonempty += 1;
            }
        } else if roll < 91 {
            let want = model.drain_all();
            assert_eq!(real.drain_all(), want, "drain_all，第 {step} 步");
            meter.drain_calls += 1;
        }
        check_queries(&real, &model, &mut rng, step, &mut meter);
    }
    let Meter {
        child_ok,
        leaf_ok,
        unmap_ok,
        unmap_split,
        protect_ok,
        protect_split,
        unmap_partial,
        protect_partial,
        destroy_nonempty,
        destroy_empty: _,
        drain_calls,
        slot_err,
        range_err,
        max_depth,
        max_leaves,
    } = meter;
    // 序列真的走遍了各条路径，才有对拍的意义。
    meter.unmap_partial += model.partial[0];
    meter.protect_partial += model.partial[1];
    // 序列真的走遍了各条路径，才有对拍的意义。
    assert!(child_ok > 300, "子 Vmar 切分成功 {child_ok}；{meter:?}");
    assert!(leaf_ok > 800, "叶登记成功 {leaf_ok}");
    assert!(unmap_ok > 100 && unmap_split > 10 && unmap_partial > 30, "解除映射 {unmap_ok}，跨段 {unmap_split}，留残余 {unmap_partial}；{meter:?}");
    assert!(protect_ok > 50 && protect_split > 5 && protect_partial > 10, "改权限 {protect_ok}，跨段 {protect_split}，留残余 {protect_partial}；{meter:?}");
    assert!(destroy_nonempty > 20, "非空销毁 {destroy_nonempty}");
    assert!(drain_calls > 0, "排空次数 {drain_calls}");
    assert!(slot_err[0] > 0 && slot_err[1] > 0 && slot_err[2] > 0 && slot_err[4] > 0, "槽位判定四种错误都应出现：{slot_err:?}");
    assert_eq!(slot_err[3], 0, "check_slot 不产出 NotMapped：{slot_err:?}");
    assert!(range_err[0] > 0 && range_err[3] > 0 && range_err[4] > 0, "区间操作应见过 Unaligned、NotMapped、InvalidVmar：{range_err:?}");
    assert_eq!((range_err[1], range_err[2]), (0, 0), "区间操作不产出 OutOfBounds 与 Overlap：{range_err:?}");
    assert!(max_depth >= 3, "嵌套深度 {max_depth}");
    assert!(max_leaves >= 24, "同时在场的叶 {max_leaves}；{meter:?}");
}

#[test]
fn destroy_reports_leaves_in_start_order_and_recurses_preorder() {
    // 脚本化的小树：根下左叶、中子（内含一叶一孙）、右叶；销毁中子时输出次序钉死。
    let mut real = VmarTree::<Meta>::new_root(BASE, ROOT_PAGES * PAGE_SIZE);
    let mut model = Naive::new_root(BASE, ROOT_PAGES * PAGE_SIZE);
    let leaf = |real: &mut VmarTree<Meta>, model: &mut Naive, owner: VmarId, page: usize, pages: usize, off: usize| {
        let meta = (7, off * PAGE_SIZE);
        real.insert_leaf(owner, BASE + page * PAGE_SIZE, pages * PAGE_SIZE, LeafKind::Mapped, 5, meta).unwrap();
        model.insert_leaf(owner, BASE + page * PAGE_SIZE, pages * PAGE_SIZE, LeafKind::Mapped, 5, meta).unwrap();
    };
    leaf(&mut real, &mut model, ROOT_VMAR_ID, 0, 2, 0);
    let mid = real.allocate_child(ROOT_VMAR_ID, BASE + 4 * PAGE_SIZE, 8 * PAGE_SIZE).unwrap();
    assert_eq!(model.allocate_child(ROOT_VMAR_ID, BASE + 4 * PAGE_SIZE, 8 * PAGE_SIZE), Ok(mid));
    leaf(&mut real, &mut model, ROOT_VMAR_ID, 20, 1, 0);
    leaf(&mut real, &mut model, mid, 6, 2, 3);
    let grand = real.allocate_child(mid, BASE + 4 * PAGE_SIZE, 2 * PAGE_SIZE).unwrap();
    assert_eq!(model.allocate_child(mid, BASE + 4 * PAGE_SIZE, 2 * PAGE_SIZE), Ok(grand));
    leaf(&mut real, &mut model, grand, 4, 1, 9);
    check_queries(&real, &model, &mut 0, 0, &mut Meter::default());
    let got = real.destroy_vmar(mid);
    assert_eq!(got, model.destroy(mid));
    let starts: Vec<usize> = got.iter().map(|s| s.start - BASE).collect();
    assert_eq!(starts, vec![4 * PAGE_SIZE, 6 * PAGE_SIZE], "先孙的叶、再子的叶，各按起点序");
    assert_eq!(got[1].meta, (7, 3 * PAGE_SIZE));
    check_queries(&real, &model, &mut 0, 1, &mut Meter::default());
    // 销毁后子区间立即可重新映射；重复销毁幂等返回空。
    assert_eq!(real.destroy_vmar(mid), Vec::new());
    leaf(&mut real, &mut model, ROOT_VMAR_ID, 4, 1, 0);
    check_queries(&real, &model, &mut 0, 2, &mut Meter::default());
    assert_eq!(real.drain_all(), model.drain_all());
    assert_eq!(real.scope_bounds(ROOT_VMAR_ID), None);
    check_queries(&real, &model, &mut 0, 3, &mut Meter::default());
}
