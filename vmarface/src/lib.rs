//! berry-vmarface —— 层级 `Vmar` 有序区间树、子区间切分与子空间回收纯状态机（F1-1）。
//!
//! 将整个 `AddressSpace` 的虚拟区间拓扑（根 `Vmar`、多层嵌套子 `Vmar`、`Mapped` 叶区间、
//! `Demand` 按需区间）收敛为 `no_std + alloc`、**零 `unsafe`** 的有序 `BTreeMap` 状态机：
//! 1. **O(log N) 重叠检测与缺页定位**：替代旧线性 `Vec<Region>` O(N) 扫描；`demand_hit(far)`
//!    跨根与任意深度子 `Vmar` 单次树探即中，彻底根除子 `Vmar` 按需映射 `OwnerConflict`。
//! 2. **精确与任意子区间 `unmap` / `protect` 自动切分**：支持对已映射段的前缀、中段、后缀或跨相邻
//!    多段执行 `unmap_range` / `protect_range`，经 [`SliceMeta::slice_at`] 自动推进右半段 VMO 字节偏移。
//! 3. **子 `Vmar` 确定性回收**：`destroy_vmar(id)` 递归摘除全部后代映射并从父 `Vmar` 移除 `SubVmar`
//!    预留占位，使父区间立即可重新映射；`drain_all()` 为 `F1-2` 进程退出整空间拆解提供一趟排水原语。

#![cfg_attr(not(test), no_std)]

extern crate alloc;

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

/// 页粒度（4 KiB）。
pub const PAGE_SIZE: usize = 0x1000;

/// 逻辑 `Vmar` 节点标识（同一 `AddressSpace` 内单调唯一）。
pub type VmarId = u64;

/// 根 `Vmar` 恒定 ID。
pub const ROOT_VMAR_ID: VmarId = 1;

/// 关联元数据切分契约：当区间 `[start, start + len)` 在 `start + byte_delta` 处被切分时，
/// 右半段元数据（如 `(vmo_ptr, vmo_off)`）据此前推偏移。
pub trait SliceMeta: Copy + Eq {
    fn slice_at(&self, byte_delta: usize) -> Self;
}

impl SliceMeta for () {
    #[inline]
    fn slice_at(&self, _byte_delta: usize) -> Self {}
}

impl SliceMeta for (usize, usize) {
    #[inline]
    fn slice_at(&self, byte_delta: usize) -> Self {
        (self.0, self.1 + byte_delta)
    }
}

/// 叶映射种类（`Mapped` 实页映射 vs `Demand` 按需缺页映射）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeafKind {
    Mapped,
    Demand,
}

/// 区间树错误码（严格保持 `Unaligned -> OutOfBounds -> Overlap` 判序优先级）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VmarTreeError {
    Unaligned,
    OutOfBounds,
    Overlap,
    NotMapped,
    InvalidVmar,
}

/// 单个 `Vmar` 作用域内的直接子区间项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScopeSpan<M: SliceMeta> {
    Leaf {
        len: usize,
        kind: LeafKind,
        perm: u8,
        meta: M,
    },
    SubVmar {
        len: usize,
        child_id: VmarId,
    },
}

impl<M: SliceMeta> ScopeSpan<M> {
    #[inline]
    fn len(&self) -> usize {
        match *self {
            ScopeSpan::Leaf { len, .. } | ScopeSpan::SubVmar { len, .. } => len,
        }
    }
}

/// 全地址空间扁平叶索引项（仅收录 `Mapped` 与 `Demand` 叶区间，两两严格不交）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveLeaf<M: SliceMeta> {
    pub owner: VmarId,
    pub start: usize,
    pub len: usize,
    pub kind: LeafKind,
    pub perm: u8,
    pub meta: M,
}

/// `unmap_range` / `destroy_vmar` / `drain_all` 返回的待清叶与退钉片段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedSpan<M: SliceMeta> {
    pub start: usize,
    pub len: usize,
    pub kind: LeafKind,
    pub perm: u8,
    pub meta: M,
}

/// `protect_range` 返回的已改权片段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtectedSpan<M: SliceMeta> {
    pub start: usize,
    pub len: usize,
    pub old_perm: u8,
    pub new_perm: u8,
    pub meta: M,
}

struct VmarScope<M: SliceMeta> {
    parent: Option<VmarId>,
    base: usize,
    len: usize,
    spans: BTreeMap<usize, ScopeSpan<M>>,
}

/// 单一 `AddressSpace` 内的完整层级 `Vmar` 区间树。
pub struct VmarTree<M: SliceMeta> {
    next_id: VmarId,
    scopes: BTreeMap<VmarId, VmarScope<M>>,
    active_leaves: BTreeMap<usize, ActiveLeaf<M>>,
}

#[inline]
pub const fn aligned_nonzero(vaddr: usize, len: usize) -> bool {
    vaddr % PAGE_SIZE == 0 && len % PAGE_SIZE == 0 && len != 0
}

#[inline]
pub const fn bounds_end(vaddr: usize, len: usize, base: usize, span: usize) -> Option<usize> {
    if !aligned_nonzero(vaddr, len) {
        return None;
    }
    let Some(end) = vaddr.checked_add(len) else {
        return None;
    };
    let Some(limit) = base.checked_add(span) else {
        return None;
    };
    if vaddr >= base && end <= limit {
        Some(end)
    } else {
        None
    }
}

impl<M: SliceMeta> VmarTree<M> {
    /// 创建以 `[base, base + len)` 为根作用域的区间树（根 ID = [`ROOT_VMAR_ID`]）。
    pub fn new_root(base: usize, len: usize) -> Self {
        let mut scopes = BTreeMap::new();
        scopes.insert(
            ROOT_VMAR_ID,
            VmarScope {
                parent: None,
                base,
                len,
                spans: BTreeMap::new(),
            },
        );
        Self {
            next_id: ROOT_VMAR_ID + 1,
            scopes,
            active_leaves: BTreeMap::new(),
        }
    }

    /// 查询指定 `vmar_id` 的管辖区间 `(base, len)`。
    pub fn scope_bounds(&self, vmar_id: VmarId) -> Option<(usize, usize)> {
        self.scopes.get(&vmar_id).map(|s| (s.base, s.len))
    }

    /// O(log N) 槽位三查：`Unaligned -> OutOfBounds -> Overlap`。
    pub fn check_slot(&self, vmar_id: VmarId, vaddr: usize, len: usize) -> Result<usize, VmarTreeError> {
        let scope = self.scopes.get(&vmar_id).ok_or(VmarTreeError::InvalidVmar)?;
        if !aligned_nonzero(vaddr, len) {
            return Err(VmarTreeError::Unaligned);
        }
        let end = bounds_end(vaddr, len, scope.base, scope.len).ok_or(VmarTreeError::OutOfBounds)?;
        // 因同作用域内区间严格不交，[vaddr, end) 与既有集相交当且仅当 start < end 的最后一个区间右端 > vaddr。
        if let Some((&s_start, s_span)) = scope.spans.range(..end).next_back() {
            if s_start + s_span.len() > vaddr {
                return Err(VmarTreeError::Overlap);
            }
        }
        Ok(end)
    }

    /// 在父 `Vmar` 下切分 `[vaddr, vaddr + len)` 子 `Vmar` 并登记 `SubVmar` 占位。
    pub fn allocate_child(
        &mut self,
        parent_id: VmarId,
        vaddr: usize,
        len: usize,
    ) -> Result<VmarId, VmarTreeError> {
        let _end = self.check_slot(parent_id, vaddr, len)?;
        let child_id = self.next_id;
        self.next_id += 1;
        self.scopes
            .get_mut(&parent_id)
            .expect("check_slot 已校验 parent")
            .spans
            .insert(vaddr, ScopeSpan::SubVmar { len, child_id });
        self.scopes.insert(
            child_id,
            VmarScope {
                parent: Some(parent_id),
                base: vaddr,
                len,
                spans: BTreeMap::new(),
            },
        );
        Ok(child_id)
    }

    /// 登记 `Mapped` 或 `Demand` 叶区间（调用前已完成物理帧/页表前置校验）。
    pub fn insert_leaf(
        &mut self,
        vmar_id: VmarId,
        vaddr: usize,
        len: usize,
        kind: LeafKind,
        perm: u8,
        meta: M,
    ) -> Result<(), VmarTreeError> {
        let _end = self.check_slot(vmar_id, vaddr, len)?;
        self.scopes
            .get_mut(&vmar_id)
            .expect("check_slot 已校验 vmar_id")
            .spans
            .insert(
                vaddr,
                ScopeSpan::Leaf {
                    len,
                    kind,
                    perm,
                    meta,
                },
            );
        self.active_leaves.insert(
            vaddr,
            ActiveLeaf {
                owner: vmar_id,
                start: vaddr,
                len,
                kind,
                perm,
                meta,
            },
        );
        Ok(())
    }

    /// O(log N) 全空间查找包含 `va` 的活跃叶区间（跨根与所有子 `Vmar`）。
    pub fn find_leaf_at(&self, va: usize) -> Option<ActiveLeaf<M>> {
        let (&start, leaf) = self.active_leaves.range(..=va).next_back()?;
        if va < start + leaf.len {
            Some(*leaf)
        } else {
            None
        }
    }

    /// O(log N) 缺页探针命中判定：`far` 落入任意 `Demand` 区间即返回其完整描述。
    pub fn demand_hit(&self, far: usize) -> Option<ActiveLeaf<M>> {
        let leaf = self.find_leaf_at(far)?;
        (leaf.kind == LeafKind::Demand).then_some(leaf)
    }

    /// 解除 `[vaddr, vaddr + len)` 映射（支持精确匹配与任意连续子区间/跨相邻多段切分）。
    ///
    /// 若请求区间未页对齐返 `Unaligned`；若越出 `vmar_id` 管辖界、含未映射空洞或触碰 `SubVmar`
    /// 返 `NotMapped`（先全段无副作用校验，通过后再原子切分更新，绝不留半截状态）。
    pub fn unmap_range(
        &mut self,
        vmar_id: VmarId,
        vaddr: usize,
        len: usize,
    ) -> Result<Vec<RemovedSpan<M>>, VmarTreeError> {
        let scope = self.scopes.get(&vmar_id).ok_or(VmarTreeError::InvalidVmar)?;
        if !aligned_nonzero(vaddr, len) {
            return Err(VmarTreeError::Unaligned);
        }
        let Some(end) = bounds_end(vaddr, len, scope.base, scope.len) else {
            return Err(VmarTreeError::NotMapped);
        };

        // 第一遍只读校验：确认 [vaddr, end) 被本 Vmar 的 Leaf 区间无缝全覆盖。
        let mut cursor = vaddr;
        let mut touched: Vec<(usize, LeafKind, usize, u8, M)> = Vec::new();
        if let Some((&p_start, p_span)) = scope.spans.range(..=vaddr).next_back() {
            if p_start + p_span.len() > vaddr {
                match *p_span {
                    ScopeSpan::Leaf {
                        len: s_len,
                        kind,
                        perm,
                        meta,
                    } => {
                        touched.push((p_start, kind, s_len, perm, meta));
                        cursor = (p_start + s_len).min(end);
                    }
                    ScopeSpan::SubVmar { .. } => return Err(VmarTreeError::NotMapped),
                }
            }
        }
        for (&s_start, s_span) in scope.spans.range(vaddr..end) {
            if s_start <= vaddr && !touched.is_empty() {
                continue;
            }
            if s_start != cursor {
                return Err(VmarTreeError::NotMapped);
            }
            match *s_span {
                ScopeSpan::Leaf {
                    len: s_len,
                    kind,
                    perm,
                    meta,
                } => {
                    touched.push((s_start, kind, s_len, perm, meta));
                    cursor = (s_start + s_len).min(end);
                }
                ScopeSpan::SubVmar { .. } => return Err(VmarTreeError::NotMapped),
            }
        }
        if cursor != end || touched.is_empty() {
            return Err(VmarTreeError::NotMapped);
        }

        // 第二遍执行切分更新（校验已全过，以下纯内存写入必成）。
        let scope_mut = self.scopes.get_mut(&vmar_id).unwrap();
        let mut removed = Vec::with_capacity(touched.len());
        for (s_start, kind, s_len, perm, meta) in touched {
            let s_end = s_start + s_len;
            scope_mut.spans.remove(&s_start);
            self.active_leaves.remove(&s_start);

            let cut_start = vaddr.max(s_start);
            let cut_end = end.min(s_end);
            let cut_meta = meta.slice_at(cut_start - s_start);
            removed.push(RemovedSpan {
                start: cut_start,
                len: cut_end - cut_start,
                kind,
                perm,
                meta: cut_meta,
            });

            // 保留左侧残余前缀 [s_start, vaddr)
            if s_start < vaddr {
                let left_len = vaddr - s_start;
                scope_mut.spans.insert(
                    s_start,
                    ScopeSpan::Leaf {
                        len: left_len,
                        kind,
                        perm,
                        meta,
                    },
                );
                self.active_leaves.insert(
                    s_start,
                    ActiveLeaf {
                        owner: vmar_id,
                        start: s_start,
                        len: left_len,
                        kind,
                        perm,
                        meta,
                    },
                );
            }
            // 保留右侧残余后缀 [end, s_end)
            if end < s_end {
                let right_len = s_end - end;
                let right_meta = meta.slice_at(end - s_start);
                scope_mut.spans.insert(
                    end,
                    ScopeSpan::Leaf {
                        len: right_len,
                        kind,
                        perm,
                        meta: right_meta,
                    },
                );
                self.active_leaves.insert(
                    end,
                    ActiveLeaf {
                        owner: vmar_id,
                        start: end,
                        len: right_len,
                        kind,
                        perm,
                        meta: right_meta,
                    },
                );
            }
        }
        Ok(removed)
    }

    /// 修改 `[vaddr, vaddr + len)` 权限（支持精确匹配与连续 `Mapped` 子区间切分；`Demand` / 空洞拒 `NotMapped`）。
    pub fn protect_range(
        &mut self,
        vmar_id: VmarId,
        vaddr: usize,
        len: usize,
        new_perm: u8,
    ) -> Result<Vec<ProtectedSpan<M>>, VmarTreeError> {
        let scope = self.scopes.get(&vmar_id).ok_or(VmarTreeError::InvalidVmar)?;
        if !aligned_nonzero(vaddr, len) {
            return Err(VmarTreeError::Unaligned);
        }
        let Some(end) = bounds_end(vaddr, len, scope.base, scope.len) else {
            return Err(VmarTreeError::NotMapped);
        };

        let mut cursor = vaddr;
        let mut touched: Vec<(usize, usize, u8, M)> = Vec::new();
        if let Some((&p_start, p_span)) = scope.spans.range(..=vaddr).next_back() {
            if p_start + p_span.len() > vaddr {
                match *p_span {
                    ScopeSpan::Leaf {
                        len: s_len,
                        kind: LeafKind::Mapped,
                        perm,
                        meta,
                    } => {
                        touched.push((p_start, s_len, perm, meta));
                        cursor = (p_start + s_len).min(end);
                    }
                    _ => return Err(VmarTreeError::NotMapped),
                }
            }
        }
        for (&s_start, s_span) in scope.spans.range(vaddr..end) {
            if s_start <= vaddr && !touched.is_empty() {
                continue;
            }
            if s_start != cursor {
                return Err(VmarTreeError::NotMapped);
            }
            match *s_span {
                ScopeSpan::Leaf {
                    len: s_len,
                    kind: LeafKind::Mapped,
                    perm,
                    meta,
                } => {
                    touched.push((s_start, s_len, perm, meta));
                    cursor = (s_start + s_len).min(end);
                }
                _ => return Err(VmarTreeError::NotMapped),
            }
        }
        if cursor != end || touched.is_empty() {
            return Err(VmarTreeError::NotMapped);
        }

        let scope_mut = self.scopes.get_mut(&vmar_id).unwrap();
        let mut out = Vec::with_capacity(touched.len());
        for (s_start, s_len, old_perm, meta) in touched {
            let s_end = s_start + s_len;
            scope_mut.spans.remove(&s_start);
            self.active_leaves.remove(&s_start);

            if s_start < vaddr {
                let left_len = vaddr - s_start;
                scope_mut.spans.insert(
                    s_start,
                    ScopeSpan::Leaf {
                        len: left_len,
                        kind: LeafKind::Mapped,
                        perm: old_perm,
                        meta,
                    },
                );
                self.active_leaves.insert(
                    s_start,
                    ActiveLeaf {
                        owner: vmar_id,
                        start: s_start,
                        len: left_len,
                        kind: LeafKind::Mapped,
                        perm: old_perm,
                        meta,
                    },
                );
            }

            let mid_start = vaddr.max(s_start);
            let mid_end = end.min(s_end);
            let mid_len = mid_end - mid_start;
            let mid_meta = meta.slice_at(mid_start - s_start);
            scope_mut.spans.insert(
                mid_start,
                ScopeSpan::Leaf {
                    len: mid_len,
                    kind: LeafKind::Mapped,
                    perm: new_perm,
                    meta: mid_meta,
                },
            );
            self.active_leaves.insert(
                mid_start,
                ActiveLeaf {
                    owner: vmar_id,
                    start: mid_start,
                    len: mid_len,
                    kind: LeafKind::Mapped,
                    perm: new_perm,
                    meta: mid_meta,
                },
            );
            out.push(ProtectedSpan {
                start: mid_start,
                len: mid_len,
                old_perm,
                new_perm,
                meta: mid_meta,
            });

            if end < s_end {
                let right_len = s_end - end;
                let right_meta = meta.slice_at(end - s_start);
                scope_mut.spans.insert(
                    end,
                    ScopeSpan::Leaf {
                        len: right_len,
                        kind: LeafKind::Mapped,
                        perm: old_perm,
                        meta: right_meta,
                    },
                );
                self.active_leaves.insert(
                    end,
                    ActiveLeaf {
                        owner: vmar_id,
                        start: end,
                        len: right_len,
                        kind: LeafKind::Mapped,
                        perm: old_perm,
                        meta: right_meta,
                    },
                );
            }
        }
        Ok(out)
    }

    /// 销毁指定 `vmar_id`（递归回收其后代子 `Vmar` 与全部叶映射，并从父 `Vmar` 移除 `SubVmar` 占位）。
    /// 对已销毁 ID 幂等返回空 `Vec`。
    pub fn destroy_vmar(&mut self, vmar_id: VmarId) -> Vec<RemovedSpan<M>> {
        let mut out = Vec::new();
        self.destroy_vmar_into(vmar_id, true, &mut out);
        out
    }

    fn destroy_vmar_into(&mut self, vmar_id: VmarId, unlink_parent: bool, out: &mut Vec<RemovedSpan<M>>) {
        let Some(scope) = self.scopes.remove(&vmar_id) else {
            return;
        };
        if unlink_parent {
            if let Some(pid) = scope.parent {
                if let Some(p_scope) = self.scopes.get_mut(&pid) {
                    if let Some(ScopeSpan::SubVmar { child_id, .. }) = p_scope.spans.get(&scope.base)
                    {
                        if *child_id == vmar_id {
                            p_scope.spans.remove(&scope.base);
                        }
                    }
                }
            }
        }
        for (start, span) in scope.spans {
            match span {
                ScopeSpan::Leaf {
                    len,
                    kind,
                    perm,
                    meta,
                } => {
                    self.active_leaves.remove(&start);
                    out.push(RemovedSpan {
                        start,
                        len,
                        kind,
                        perm,
                        meta,
                    });
                }
                ScopeSpan::SubVmar { child_id, .. } => {
                    self.destroy_vmar_into(child_id, false, out);
                }
            }
        }
    }

    /// 整空间一次性排空全部活跃映射（供 `F1-2` `AddressSpace::teardown()` 使用）。
    pub fn drain_all(&mut self) -> Vec<RemovedSpan<M>> {
        self.scopes.clear();
        let leaves = core::mem::take(&mut self.active_leaves);
        leaves
            .into_values()
            .map(|l| RemovedSpan {
                start: l.start,
                len: l.len,
                kind: l.kind,
                perm: l.perm,
                meta: l.meta,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: usize = 0x1000;
    const SPAN: usize = (1usize << 39) - BASE;

    #[test]
    fn precedence_unaligned_before_oob_before_overlap() {
        let mut t = VmarTree::<(usize, usize)>::new_root(BASE, SPAN);
        t.insert_leaf(ROOT_VMAR_ID, 0x10000, 0x2000, LeafKind::Mapped, 3, (1, 0))
            .unwrap();
        // 未对齐优先于界外与重叠
        assert_eq!(
            t.check_slot(ROOT_VMAR_ID, 0x10001, usize::MAX),
            Err(VmarTreeError::Unaligned)
        );
        assert_eq!(
            t.check_slot(ROOT_VMAR_ID, 0, 0x1000),
            Err(VmarTreeError::OutOfBounds)
        );
        assert_eq!(
            t.check_slot(ROOT_VMAR_ID, 0x11000, 0x1000),
            Err(VmarTreeError::Overlap)
        );
        assert_eq!(
            t.check_slot(ROOT_VMAR_ID, 0x0F000, 0x2000),
            Err(VmarTreeError::Overlap)
        );
        assert!(t.check_slot(ROOT_VMAR_ID, 0x12000, 0x1000).is_ok());
    }

    #[test]
    fn child_vmar_demand_hit_and_parent_reclaim_on_destroy() {
        let mut t = VmarTree::<(usize, usize)>::new_root(BASE, SPAN);
        let child = t.allocate_child(ROOT_VMAR_ID, 0x20_0000, 0x4000).unwrap();
        // 父撞子预留须拒 Overlap
        assert_eq!(
            t.insert_leaf(ROOT_VMAR_ID, 0x20_1000, 0x1000, LeafKind::Mapped, 3, (10, 0)),
            Err(VmarTreeError::Overlap)
        );
        // 子越界须拒 OutOfBounds
        assert_eq!(
            t.insert_leaf(child, 0x20_4000, 0x1000, LeafKind::Mapped, 3, (10, 0)),
            Err(VmarTreeError::OutOfBounds)
        );
        // 根与子同时登记 Demand 区间：零冲突且 O(log N) demand_hit 双命中
        t.insert_leaf(ROOT_VMAR_ID, 0x10_0000, 0x2000, LeafKind::Demand, 1, (100, 0))
            .unwrap();
        t.insert_leaf(child, 0x20_1000, 0x2000, LeafKind::Demand, 3, (200, 0x5000))
            .unwrap();
        let hit_root = t.demand_hit(0x10_1800).unwrap();
        assert_eq!((hit_root.start, hit_root.meta), (0x10_0000, (100, 0)));
        let hit_child = t.demand_hit(0x20_2FFF).unwrap();
        assert_eq!((hit_child.start, hit_child.meta), (0x20_1000, (200, 0x5000)));

        // 销毁子 Vmar：返回子内 Demand 区间，且父区间立即可重新映射！
        let removed = t.destroy_vmar(child);
        assert_eq!(removed.len(), 1);
        assert_eq!((removed[0].start, removed[0].len, removed[0].meta), (0x20_1000, 0x2000, (200, 0x5000)));
        assert!(t.demand_hit(0x20_1000).is_none());
        t.insert_leaf(ROOT_VMAR_ID, 0x20_0000, 0x4000, LeafKind::Mapped, 3, (300, 0))
            .expect("子 Vmar 销毁后父区间必须 100% 可重新映射");
    }

    #[test]
    fn subrange_unmap_and_protect_split_offsets_cleanly() {
        let mut t = VmarTree::<(usize, usize)>::new_root(BASE, SPAN);
        // 映射 4 页 [0x40000, 0x44000)，vmo=7, vmo_off=0x10000, perm=RW(3)
        t.insert_leaf(ROOT_VMAR_ID, 0x40000, 0x4000, LeafKind::Mapped, 3, (7, 0x10000))
            .unwrap();

        // 对中间两页 [0x41000, 0x43000) protect 为 RO(1) → 自动裂解为三段且偏移递增
        let prot = t.protect_range(ROOT_VMAR_ID, 0x41000, 0x2000, 1).unwrap();
        assert_eq!(prot.len(), 1);
        assert_eq!((prot[0].start, prot[0].len, prot[0].meta), (0x41000, 0x2000, (7, 0x11000)));

        assert_eq!(t.find_leaf_at(0x40000).unwrap().perm, 3);
        assert_eq!(t.find_leaf_at(0x41000).unwrap().perm, 1);
        assert_eq!(t.find_leaf_at(0x41000).unwrap().meta, (7, 0x11000));
        assert_eq!(t.find_leaf_at(0x43000).unwrap().perm, 3);
        assert_eq!(t.find_leaf_at(0x43000).unwrap().meta, (7, 0x13000));

        // 跨相邻切分段解除 [0x40000, 0x42000)（覆盖第一段整段 + 第二段前半）
        let unm = t.unmap_range(ROOT_VMAR_ID, 0x40000, 0x2000).unwrap();
        assert_eq!(unm.len(), 2);
        assert_eq!((unm[0].start, unm[0].len, unm[0].meta), (0x40000, 0x1000, (7, 0x10000)));
        assert_eq!((unm[1].start, unm[1].len, unm[1].meta), (0x41000, 0x1000, (7, 0x11000)));

        assert!(t.find_leaf_at(0x40000).is_none());
        assert!(t.find_leaf_at(0x41000).is_none());
        let rem_mid = t.find_leaf_at(0x42000).unwrap();
        assert_eq!((rem_mid.start, rem_mid.len, rem_mid.perm, rem_mid.meta), (0x42000, 0x1000, 1, (7, 0x12000)));
        let rem_tail = t.find_leaf_at(0x43000).unwrap();
        assert_eq!((rem_tail.start, rem_tail.len, rem_tail.perm, rem_tail.meta), (0x43000, 0x1000, 3, (7, 0x13000)));

        // 含空洞的 unmap 必须原子拒绝且不破坏剩余两页
        assert_eq!(
            t.unmap_range(ROOT_VMAR_ID, 0x41000, 0x2000),
            Err(VmarTreeError::NotMapped)
        );
        assert!(t.find_leaf_at(0x42000).is_some());
    }

    #[test]
    fn nested_grandchild_destroy_and_drain_all() {
        let mut t = VmarTree::<(usize, usize)>::new_root(BASE, SPAN);
        let c1 = t.allocate_child(ROOT_VMAR_ID, 0x100_0000, 0x10_0000).unwrap();
        let c2 = t.allocate_child(c1, 0x102_0000, 0x4000).unwrap();
        t.insert_leaf(c1, 0x100_0000, 0x2000, LeafKind::Mapped, 3, (1, 0)).unwrap();
        t.insert_leaf(c2, 0x102_0000, 0x2000, LeafKind::Demand, 1, (2, 0x1000)).unwrap();

        let rem = t.destroy_vmar(c1);
        assert_eq!(rem.len(), 2);
        assert!(t.find_leaf_at(0x100_0000).is_none());
        assert!(t.find_leaf_at(0x102_0000).is_none());

        // drain_all 一趟清空测试
        t.insert_leaf(ROOT_VMAR_ID, 0x50_0000, 0x3000, LeafKind::Mapped, 5, (9, 0)).unwrap();
        let all = t.drain_all();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].start, 0x50_0000);
    }

    // ———— 大页（2 MiB / 1 GiB）切分与子 Vmar 释放零泄漏：对抗属性 ————
    // AArch64 4 KiB 粒度下 L2 块是 2 MiB、L1 块是 1 GiB。一张大页要立得住，虚址、区间长度、
    // VMO 字节偏移三者都得按块大小对齐；区间树只认 4 KiB 页，这三样能不能穿过切分、改权限与
    // 回收而不漂移，由下面的用例钉住。期望值全部手算或出自独立的逐页 / 扁平表模型。

    /// 2 MiB：512 页。
    const MIB2: usize = 512 * PAGE_SIZE;
    /// 1 GiB：512 × 2 MiB。
    const GIB1: usize = 512 * MIB2;
    /// 大页用例的根作用域：16 GiB 起、8 GiB 宽（根起点按 1 GiB 对齐）。
    const HP_BASE: usize = 16 * GIB1;
    const HP_SPAN: usize = 8 * GIB1;
    /// 逐页模型里「已解除」的哨兵（权限只取 0..8）。
    const GONE: u8 = u8::MAX;

    type LeafTuple = (VmarId, usize, usize, LeafKind, u8, (usize, usize));
    type ScopeTuple = (VmarId, Option<VmarId>, usize, usize);
    type SubTuple = (VmarId, usize, usize, VmarId);

    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn align_down(x: usize, unit: usize) -> usize {
        x / unit * unit
    }

    /// 树内全部活跃叶按起点序的规范元组 `(owner, start, len, kind, perm, meta)`。
    fn leaves_sorted(t: &VmarTree<(usize, usize)>) -> Vec<LeafTuple> {
        t.active_leaves
            .values()
            .map(|l| (l.owner, l.start, l.len, l.kind, l.perm, l.meta))
            .collect()
    }

    /// 树内全部作用域 `(id, parent, base, len)`，按 ID 序。
    fn scopes_sorted(t: &VmarTree<(usize, usize)>) -> Vec<ScopeTuple> {
        t.scopes.iter().map(|(&id, s)| (id, s.parent, s.base, s.len)).collect()
    }

    /// 整棵树的规范快照：作用域、子占位、活跃叶三张表。
    fn snapshot(t: &VmarTree<(usize, usize)>) -> (Vec<ScopeTuple>, Vec<SubTuple>, Vec<LeafTuple>) {
        let subs = t
            .scopes
            .iter()
            .flat_map(|(&pid, s)| {
                s.spans.iter().filter_map(move |(&start, span)| match span {
                    ScopeSpan::SubVmar { len, child_id } => Some((pid, start, *len, *child_id)),
                    ScopeSpan::Leaf { .. } => None,
                })
            })
            .collect();
        (scopes_sorted(t), subs, leaves_sorted(t))
    }

    /// 内部不变量（零泄漏的数据结构面）：
    /// 1. 叶跨度 ↔ 扁平叶表双射：每张叶跨度在 `active_leaves` 里有同一条目，反之每条活跃叶在
    ///    它的 owner 作用域里有同一张叶跨度；
    /// 2. 子占位 ↔ 子作用域双射：每个 `SubVmar` 占位指着在册的子作用域（base / len 相符），
    ///    每个非根作用域在父里有自己的占位；
    /// 3. 各跨度落在自己作用域界内、同作用域内两两不交，全空间活跃叶两两不交；
    /// 4. 作用域表里有且只有根能当根；表空则叶表也空；在册 ID 都小于已发号。
    fn assert_invariants(t: &VmarTree<(usize, usize)>, at: &str) {
        for (&id, scope) in &t.scopes {
            assert!(id < t.next_id, "{at}：在册 ID {id} 不小于已发号 {}", t.next_id);
            let limit = scope.base + scope.len;
            match scope.parent {
                None => assert_eq!(id, ROOT_VMAR_ID, "{at}：无父的作用域 {id} 不是根"),
                Some(pid) => {
                    assert_ne!(pid, id, "{at}：作用域 {id} 自指为父");
                    let parent = t
                        .scopes
                        .get(&pid)
                        .unwrap_or_else(|| panic!("{at}：作用域 {id} 的父 {pid} 已不在册（悬空父指针）"));
                    match parent.spans.get(&scope.base) {
                        Some(ScopeSpan::SubVmar { len, child_id }) => assert_eq!(
                            (*len, *child_id),
                            (scope.len, id),
                            "{at}：父 {pid} 在 {:#x} 的占位与子 {id} 不符",
                            scope.base
                        ),
                        _ => panic!("{at}：子 {id} 在父 {pid} 里没有占位（孤儿作用域）"),
                    }
                }
            }
            let mut prev_end = scope.base;
            for (&start, span) in &scope.spans {
                assert!(start >= prev_end, "{at}：作用域 {id} 的跨度 {start:#x} 与前一段重叠");
                let end = start + span.len();
                assert!(
                    start >= scope.base && end <= limit,
                    "{at}：作用域 {id} 的跨度 [{start:#x}, {end:#x}) 越出 [{:#x}, {limit:#x})",
                    scope.base
                );
                prev_end = end;
                match *span {
                    ScopeSpan::Leaf { len, kind, perm, meta } => {
                        let want = ActiveLeaf { owner: id, start, len, kind, perm, meta };
                        assert_eq!(
                            t.active_leaves.get(&start),
                            Some(&want),
                            "{at}：叶跨度 {start:#x} 在扁平叶表里没有对等条目（泄漏或漂移）"
                        );
                    }
                    ScopeSpan::SubVmar { len, child_id } => {
                        let child = t
                            .scopes
                            .get(&child_id)
                            .unwrap_or_else(|| panic!("{at}：占位 {start:#x} 指向已不在册的子 {child_id}（悬空占位）"));
                        assert_eq!(
                            (child.parent, child.base, child.len),
                            (Some(id), start, len),
                            "{at}：占位与子 {child_id} 的作用域不符"
                        );
                    }
                }
            }
        }
        for (&start, leaf) in &t.active_leaves {
            assert_eq!(leaf.start, start, "{at}：活跃叶 {start:#x} 的 start 字段是 {:#x}", leaf.start);
            let owner = t
                .scopes
                .get(&leaf.owner)
                .unwrap_or_else(|| panic!("{at}：活跃叶 {start:#x} 的 owner {} 已不在册（孤儿叶）", leaf.owner));
            match owner.spans.get(&start) {
                Some(ScopeSpan::Leaf { len, kind, perm, meta }) => assert_eq!(
                    (*len, *kind, *perm, *meta),
                    (leaf.len, leaf.kind, leaf.perm, leaf.meta),
                    "{at}：活跃叶 {start:#x} 与 owner {} 里的叶跨度不符",
                    leaf.owner
                ),
                _ => panic!("{at}：活跃叶 {start:#x} 在 owner {} 里没有叶跨度", leaf.owner),
            }
        }
        for pair in leaves_sorted(t).windows(2) {
            assert!(
                pair[0].1 + pair[0].2 <= pair[1].1,
                "{at}：活跃叶 {:#x} 与 {:#x} 重叠",
                pair[0].1,
                pair[1].1
            );
        }
        if t.scopes.is_empty() {
            assert!(t.active_leaves.is_empty(), "{at}：作用域表已空，扁平叶表还剩 {} 条", t.active_leaves.len());
        }
        assert_eq!(
            t.scopes.contains_key(&ROOT_VMAR_ID),
            !t.scopes.is_empty(),
            "{at}：作用域表里只有根能当根"
        );
    }

    /// 整张大页的切分：被切的那张整张摘走，左右各留一整块，虚址 / 长度 / VMO 偏移都还按大页对齐。
    #[test]
    fn huge_aligned_cut_keeps_2m_and_1g_alignment() {
        for huge in [MIB2, GIB1] {
            let at = format!("huge={huge:#x}");
            let a = HP_BASE;
            let (vmo, off0) = (7usize, 3 * huge);
            let mut t = VmarTree::<(usize, usize)>::new_root(HP_BASE, HP_SPAN);
            // 四张大页连成一张叶：虚址与 VMO 偏移都按大页对齐。
            t.insert_leaf(ROOT_VMAR_ID, a, 4 * huge, LeafKind::Mapped, 3, (vmo, off0))
                .unwrap();
            let leaf = |idx: usize, pages: usize, perm: u8| {
                (ROOT_VMAR_ID, a + idx * huge, pages * huge, LeafKind::Mapped, perm, (vmo, off0 + idx * huge))
            };

            // 整张解除第二张大页：只回流这一张（偏移前推一张），左右各留一整块、不碎成小页。
            let removed = t.unmap_range(ROOT_VMAR_ID, a + huge, huge).unwrap();
            assert_eq!(removed.len(), 1, "{at}");
            assert_eq!(
                (removed[0].start, removed[0].len, removed[0].kind, removed[0].perm, removed[0].meta),
                (a + huge, huge, LeafKind::Mapped, 3, (vmo, 4 * huge))
            );
            assert_eq!(leaves_sorted(&t), vec![leaf(0, 1, 3), leaf(2, 2, 3)], "{at}");
            assert_invariants(&t, &at);

            // 整张改第四张大页的权限：返回一片、整张大页；第三张原封不动。
            let prot = t.protect_range(ROOT_VMAR_ID, a + 3 * huge, huge, 1).unwrap();
            assert_eq!(prot.len(), 1, "{at}");
            assert_eq!(
                (prot[0].start, prot[0].len, prot[0].old_perm, prot[0].new_perm, prot[0].meta),
                (a + 3 * huge, huge, 3, 1, (vmo, 6 * huge))
            );
            assert_eq!(leaves_sorted(&t), vec![leaf(0, 1, 3), leaf(2, 1, 3), leaf(3, 1, 1)], "{at}");

            // 相邻两张权限不同的大页整张解除：跨段回流两片、首尾相接铺满请求区间，各带自己的旧权限。
            let removed = t.unmap_range(ROOT_VMAR_ID, a + 2 * huge, 2 * huge).unwrap();
            assert_eq!(removed.len(), 2, "{at}");
            assert_eq!(
                (removed[0].start, removed[0].len, removed[0].perm, removed[0].meta),
                (a + 2 * huge, huge, 3, (vmo, 5 * huge))
            );
            assert_eq!(
                (removed[1].start, removed[1].len, removed[1].perm, removed[1].meta),
                (a + 3 * huge, huge, 1, (vmo, 6 * huge))
            );
            assert_eq!(leaves_sorted(&t), vec![leaf(0, 1, 3)], "{at}");
            assert!(t.find_leaf_at(a + 2 * huge).is_none() && t.find_leaf_at(a + 4 * huge - PAGE_SIZE).is_none(), "{at}");

            // 腾出来的三张按大页对齐重新登记成 Demand：空洞两头的页都探得到、空洞里探不到。
            t.insert_leaf(ROOT_VMAR_ID, a + huge, 3 * huge, LeafKind::Demand, 5, (8, 9 * huge))
                .unwrap();
            assert_eq!(
                leaves_sorted(&t),
                vec![leaf(0, 1, 3), (ROOT_VMAR_ID, a + huge, 3 * huge, LeafKind::Demand, 5, (8, 9 * huge))],
                "{at}"
            );
            assert!(t.demand_hit(a + huge).is_some() && t.demand_hit(a + 4 * huge - PAGE_SIZE).is_some(), "{at}");
            assert!(t.demand_hit(a).is_none(), "{at}：第一张是 Mapped，不该被当成 Demand 命中");
            for (_, start, len, _, perm, meta) in leaves_sorted(&t) {
                assert_eq!(
                    (start % huge, len % huge, meta.1 % huge),
                    (0, 0, 0),
                    "{at}：切分后仍有叶丢了 {huge:#x} 对齐：start={start:#x} len={len:#x} meta={meta:?} perm={perm}"
                );
            }
            assert_invariants(&t, &at);
        }
    }

    /// 大页内的小页切分：只降级被碰到的那张大页，其余部分仍是一张叶（不碎成逐页）、
    /// 每片的 VMO 偏移按虚址精确前推；贴着大页边界跨过去的切分同样如此。
    #[test]
    fn sub_huge_cut_demotes_only_the_touched_huge_page() {
        for huge in [MIB2, GIB1] {
            let at = format!("huge={huge:#x}");
            let a = HP_BASE;
            let (vmo, off0) = (7usize, 5 * huge);
            let mut t = VmarTree::<(usize, usize)>::new_root(HP_BASE, HP_SPAN);
            t.insert_leaf(ROOT_VMAR_ID, a, 3 * huge, LeafKind::Mapped, 3, (vmo, off0))
                .unwrap();
            // 期望叶：起点与长度照手算，偏移按 `off0 + (start - a)` 铺。
            let leaf = |start: usize, len: usize, perm: u8| {
                (ROOT_VMAR_ID, start, len, LeafKind::Mapped, perm, (vmo, off0 + (start - a)))
            };

            // 在第一张大页里挖掉一页：前缀一页、后缀「余下的两页大页 + 没碰的两张大页」连成一张叶。
            let removed = t.unmap_range(ROOT_VMAR_ID, a + PAGE_SIZE, PAGE_SIZE).unwrap();
            assert_eq!(removed.len(), 1, "{at}");
            assert_eq!(
                (removed[0].start, removed[0].len, removed[0].meta),
                (a + PAGE_SIZE, PAGE_SIZE, (vmo, off0 + PAGE_SIZE))
            );
            assert_eq!(
                leaves_sorted(&t),
                vec![
                    leaf(a, PAGE_SIZE, 3),
                    leaf(a + 2 * PAGE_SIZE, 3 * huge - 2 * PAGE_SIZE, 3),
                ],
                "{at}"
            );

            // 贴边跨界：解除 [第一张大页的末页, 第二张大页的首页)：只回流这两页，两边各留一整块。
            let removed = t.unmap_range(ROOT_VMAR_ID, a + huge - PAGE_SIZE, 2 * PAGE_SIZE).unwrap();
            assert_eq!(removed.len(), 1, "{at}");
            assert_eq!(
                (removed[0].start, removed[0].len, removed[0].meta),
                (a + huge - PAGE_SIZE, 2 * PAGE_SIZE, (vmo, off0 + huge - PAGE_SIZE))
            );
            assert_eq!(
                leaves_sorted(&t),
                vec![
                    leaf(a, PAGE_SIZE, 3),
                    leaf(a + 2 * PAGE_SIZE, huge - 3 * PAGE_SIZE, 3),
                    leaf(a + huge + PAGE_SIZE, 2 * huge - PAGE_SIZE, 3),
                ],
                "{at}"
            );

            // 同样的贴边跨界的改权限：只改这两页，第三张大页的后缀还是一张叶、权限不变。
            let prot = t.protect_range(ROOT_VMAR_ID, a + 2 * huge - PAGE_SIZE, 2 * PAGE_SIZE, 1).unwrap();
            assert_eq!(prot.len(), 1, "{at}");
            assert_eq!(
                (prot[0].start, prot[0].len, prot[0].old_perm, prot[0].new_perm, prot[0].meta),
                (a + 2 * huge - PAGE_SIZE, 2 * PAGE_SIZE, 3, 1, (vmo, off0 + 2 * huge - PAGE_SIZE))
            );
            assert_eq!(
                leaves_sorted(&t),
                vec![
                    leaf(a, PAGE_SIZE, 3),
                    leaf(a + 2 * PAGE_SIZE, huge - 3 * PAGE_SIZE, 3),
                    leaf(a + huge + PAGE_SIZE, huge - 2 * PAGE_SIZE, 3),
                    leaf(a + 2 * huge - PAGE_SIZE, 2 * PAGE_SIZE, 1),
                    leaf(a + 2 * huge + PAGE_SIZE, huge - PAGE_SIZE, 3),
                ],
                "{at}"
            );
            // 被改权限的页改回去之后，第三张大页的末页仍按原虚址对回同一个 VMO 偏移。
            let last = t.find_leaf_at(a + 3 * huge - PAGE_SIZE).unwrap();
            assert_eq!(
                (last.start, last.len, last.perm, last.meta),
                (a + 2 * huge + PAGE_SIZE, huge - PAGE_SIZE, 3, (vmo, off0 + 2 * huge + PAGE_SIZE)),
                "{at}"
            );
            assert_invariants(&t, &at);
        }
    }

    /// 该拒的切分一个字节都不动树：未对齐（半页、一字节、零长）先于越界与空洞；
    /// 越出根界、落在映射之外、长度溢出、碰到 `Demand` 的改权限，都原样拒绝且快照逐位不变。
    #[test]
    fn rejected_huge_cuts_leave_the_tree_bit_identical() {
        for huge in [MIB2, GIB1] {
            let a = HP_BASE;
            let end = a + 2 * huge;
            let mut t = VmarTree::<(usize, usize)>::new_root(HP_BASE, HP_SPAN);
            t.insert_leaf(ROOT_VMAR_ID, a, 2 * huge, LeafKind::Mapped, 3, (7, 0)).unwrap();
            t.insert_leaf(ROOT_VMAR_ID, a + 3 * huge, 2 * huge, LeafKind::Demand, 5, (8, 4 * huge))
                .unwrap();
            let before = snapshot(&t);
            // `(vaddr, len, 期望错误)`，解除与改权限两种操作都该这样拒。
            let bad: [(usize, usize, VmarTreeError); 12] = [
                (a + huge + PAGE_SIZE + 1, PAGE_SIZE, VmarTreeError::Unaligned),
                (a + huge, PAGE_SIZE / 2, VmarTreeError::Unaligned),
                (a + huge, huge + PAGE_SIZE / 2, VmarTreeError::Unaligned),
                (a + huge, 0, VmarTreeError::Unaligned),
                // 既越界又未对齐：未对齐优先
                (a - PAGE_SIZE + 1, PAGE_SIZE, VmarTreeError::Unaligned),
                (a - PAGE_SIZE, PAGE_SIZE, VmarTreeError::NotMapped),
                (end, PAGE_SIZE, VmarTreeError::NotMapped),
                (a, 3 * huge, VmarTreeError::NotMapped),
                // 长度差一字节到页对齐：未对齐优先于溢出；最大的页对齐长度：加起来溢出
                (a + huge, usize::MAX - PAGE_SIZE, VmarTreeError::Unaligned),
                (a + huge, usize::MAX - PAGE_SIZE + 1, VmarTreeError::NotMapped),
                (HP_BASE - PAGE_SIZE, PAGE_SIZE, VmarTreeError::NotMapped),
                (HP_BASE + HP_SPAN, PAGE_SIZE, VmarTreeError::NotMapped),
            ];
            for (vaddr, len, want) in bad {
                for protect in [false, true] {
                    let op = if protect { "protect_range" } else { "unmap_range" };
                    let got = if protect {
                        t.protect_range(ROOT_VMAR_ID, vaddr, len, 1).map(|_| ())
                    } else {
                        t.unmap_range(ROOT_VMAR_ID, vaddr, len).map(|_| ())
                    };
                    let span = span_text(vaddr, len);
                    assert_eq!(got, Err(want), "huge={huge:#x} {op}{span}");
                    assert_eq!(snapshot(&t), before, "huge={huge:#x} {op}{span} 被拒后树变了");
                }
            }
            // 改权限碰到 Demand 叶：拒 NotMapped（解除同一区间是合法的，不在此列）
            assert_eq!(
                t.protect_range(ROOT_VMAR_ID, a + 3 * huge, huge, 1).map(|_| ()),
                Err(VmarTreeError::NotMapped),
                "huge={huge:#x} protect_range 碰 Demand 叶"
            );
            assert_eq!(snapshot(&t), before, "huge={huge:#x} protect_range 碰 Demand 叶被拒后树变了");
            assert_invariants(&t, &format!("huge={huge:#x} 全部拒绝之后"));
        }
    }

    /// 逐页模型对区间操作的预判，判序照契约 `Unaligned -> NotMapped`：越出根界、落到映射之外、
    /// 或含任何一页已解除的，都是 `NotMapped`；通过则返回请求区间在映射里的页下标。
    fn oracle_range(oracle: &[u8], a: usize, vaddr: usize, len: usize) -> Result<core::ops::Range<usize>, VmarTreeError> {
        if vaddr % PAGE_SIZE != 0 || len % PAGE_SIZE != 0 || len == 0 {
            return Err(VmarTreeError::Unaligned);
        }
        let end = vaddr.checked_add(len).unwrap_or(usize::MAX);
        if vaddr < HP_BASE || end > HP_BASE + HP_SPAN || vaddr < a || end > a + oracle.len() * PAGE_SIZE {
            return Err(VmarTreeError::NotMapped);
        }
        let first = (vaddr - a) / PAGE_SIZE;
        let pages = first + len / PAGE_SIZE;
        if oracle[first..pages].iter().any(|&p| p == GONE) {
            return Err(VmarTreeError::NotMapped);
        }
        Ok(first..pages)
    }

    /// 树里的每张叶都落在映射内、偏移线性、整张叶一个权限且与模型逐页一致；
    /// 模型在册的每一页恰被一张叶盖住，模型已解除的页一张叶都不盖。
    fn assert_page_view(
        t: &VmarTree<(usize, usize)>,
        oracle: &[u8],
        cover: &mut [u32],
        a: usize,
        vmo: usize,
        off0: usize,
        at: &str,
    ) {
        for c in cover.iter_mut() {
            *c = 0;
        }
        for (owner, start, len, kind, perm, meta) in leaves_sorted(t) {
            assert_eq!(owner, ROOT_VMAR_ID, "{at}");
            assert_eq!(kind, LeafKind::Mapped, "{at}");
            assert!(
                start >= a && start % PAGE_SIZE == 0 && len % PAGE_SIZE == 0 && len > 0,
                "{at}：叶 [{start:#x}, {:#x}) 不是映射内的整页",
                start + len
            );
            assert_eq!(meta, (vmo, off0 + (start - a)), "{at}：叶 {start:#x} 的 VMO 偏移漂了");
            for p in (start - a) / PAGE_SIZE..(start + len - a) / PAGE_SIZE {
                assert_ne!(oracle[p], GONE, "{at}：树里还留着模型已解除的页 {:#x}", a + p * PAGE_SIZE);
                assert_eq!(oracle[p], perm, "{at}：页 {:#x} 模型权限 {}、树里 {}", a + p * PAGE_SIZE, oracle[p], perm);
                cover[p] += 1;
            }
        }
        for (p, (&want, &got)) in oracle.iter().zip(cover.iter()).enumerate() {
            assert_eq!(
                got,
                (want != GONE) as u32,
                "{at}：页 {:#x} 模型里{}，树里盖了 {got} 层",
                a + p * PAGE_SIZE,
                if want == GONE { "已解除" } else { "在册" }
            );
        }
    }

    /// 请求区间的文字形（长度溢出时写「溢出」，断言消息里不再做加法）。
    fn span_text(vaddr: usize, len: usize) -> String {
        match vaddr.checked_add(len) {
            Some(end) => format!("([{vaddr:#x}, {end:#x}))"),
            None => format!("([{vaddr:#x}, 溢出 {len:#x}))"),
        }
    }

    /// 随机切分对拍逐页模型：前五分之一的步一律按大页切（地址与长度都吸到大页边界，解除只占
    /// 八分之一），之后地址七成锚在大页边界 ±1 页（其中一半吸回边界上）、三成全随机（偶尔探到
    /// 映射外一页），长度在大页的分数与倍数附近取，各八分之一带半页或一字节偏移。
    /// 每一步核对返回值（首尾相接铺满请求区间、偏移线性、旧权限对得上）与整棵树。
    #[test]
    fn huge_maps_survive_random_cuts_against_page_oracle() {
        // (大页, 张数, 步数, 种子)
        const CASES: [(usize, usize, usize, u64); 3] = [
            (MIB2, 64, 700, 0x5eed_2000_0001),
            (MIB2, 300, 300, 0x5eed_2000_0002),
            (GIB1, 6, 240, 0x5eed_1000_0001),
        ];
        // 每组一行的覆盖读数 `[解除成功, 改权限成功, Unaligned, NotMapped, 按大页对齐的成功操作, 大页内小页切分的成功操作]`
        let mut meters: Vec<[usize; 6]> = Vec::new();
        for (huge, count, steps, seed) in CASES {
            let ctx = format!("huge={huge:#x} count={count}");
            let a = HP_BASE;
            let (vmo, off0) = (7usize, 3 * huge);
            let pages = count * huge / PAGE_SIZE;
            let mut t = VmarTree::<(usize, usize)>::new_root(HP_BASE, HP_SPAN);
            t.insert_leaf(ROOT_VMAR_ID, a, count * huge, LeafKind::Mapped, 3, (vmo, off0))
                .unwrap();
            let mut oracle = vec![3u8; pages];
            let mut cover = vec![0u32; pages];
            let mut rng = seed;
            // [解除成功, 改权限成功, Unaligned, NotMapped, 按大页对齐的成功操作, 大页内小页切分的成功操作]
            let mut m = [0usize; 6];
            for step in 0..steps {
                // 按大页切的那一段里解除只占八分之一（否则几张整页一上来就摘光，后面全是空洞）
                let unmap_die = if step * 5 < steps { 8 } else { 2 };
                let unmap = splitmix64(&mut rng) % unmap_die == 0;
                let new_perm = (splitmix64(&mut rng) % 8) as u8;
                let huge_pages = (huge / PAGE_SIZE) as i64;
                let roll = splitmix64(&mut rng) % 100;
                let page: i64 = if roll < 70 {
                    let edge = (splitmix64(&mut rng) % (count as u64 + 1)) as i64;
                    let drift = (splitmix64(&mut rng) % 3) as i64 - 1;
                    (edge * huge_pages + drift).clamp(0, pages as i64)
                } else {
                    (splitmix64(&mut rng) % (pages as u64 + 2)) as i64 - 1
                };
                let len_pages: i64 = match splitmix64(&mut rng) % 8 {
                    0 => 1,
                    1 => huge_pages / 2,
                    2 => huge_pages,
                    3 => huge_pages + 1,
                    4 => 2 * huge_pages,
                    5 => 0,
                    _ => (splitmix64(&mut rng) % (2 * huge_pages) as u64) as i64 + 1,
                };
                let mut vaddr = (a as i64 + page * PAGE_SIZE as i64) as usize;
                let mut len = (len_pages * PAGE_SIZE as i64) as usize;
                if roll < 35 || step * 5 < steps {
                    // 吸到大页边界（前五分之一的步一律吸，让完整的大页先按大页切）：地址向下、长度向下
                    // （长度吸成零的照样发，应拒 Unaligned）
                    vaddr = align_down(vaddr, huge);
                    len = align_down(len, huge);
                }
                // 各八分之一带半页或一字节的偏移：应拒 Unaligned
                let fault = splitmix64(&mut rng) % 8;
                if fault == 0 {
                    vaddr += PAGE_SIZE / 2;
                } else if fault == 1 {
                    len += 1;
                }
                let want = oracle_range(&oracle, a, vaddr, len);
                let op = if unmap { "unmap_range" } else { "protect_range" };
                let at = format!("{ctx} 第 {step} 步 {op}{} new_perm={new_perm}", span_text(vaddr, len));
                if unmap {
                    let got = t.unmap_range(ROOT_VMAR_ID, vaddr, len);
                    match (&want, &got) {
                        (Err(e), Err(g)) => assert_eq!(e, g, "{at}"),
                        (Ok(range), Ok(spans)) => {
                            let mut cursor = vaddr;
                            for s in spans {
                                assert_eq!(s.start, cursor, "{at}：回流片段首尾不接");
                                assert!(s.len >= PAGE_SIZE && s.len % PAGE_SIZE == 0, "{at}：回流片段不是整页");
                                assert_eq!(
                                    (s.kind, s.meta),
                                    (LeafKind::Mapped, (vmo, off0 + (s.start - a))),
                                    "{at}：回流片段的种类或 VMO 偏移"
                                );
                                let old = oracle[range.start + (s.start - vaddr) / PAGE_SIZE];
                                assert_eq!(s.perm, old, "{at}：回流片段带错了旧权限");
                                cursor += s.len;
                            }
                            assert_eq!(cursor, vaddr + len, "{at}：回流片段没铺满请求区间");
                            m[0] += 1;
                        }
                        _ => panic!("{at}：模型判 {want:?}，区间树判 {:?}", got.as_ref().map(|v| v.len())),
                    }
                    if let Ok(range) = &want {
                        for p in range.clone() {
                            oracle[p] = GONE;
                        }
                    }
                } else {
                    let got = t.protect_range(ROOT_VMAR_ID, vaddr, len, new_perm);
                    match (&want, &got) {
                        (Err(e), Err(g)) => assert_eq!(e, g, "{at}"),
                        (Ok(range), Ok(spans)) => {
                            let mut cursor = vaddr;
                            for s in spans {
                                assert_eq!(s.start, cursor, "{at}：改权限片段首尾不接");
                                assert!(s.len >= PAGE_SIZE && s.len % PAGE_SIZE == 0, "{at}：改权限片段不是整页");
                                let old = oracle[range.start + (s.start - vaddr) / PAGE_SIZE];
                                assert_eq!(
                                    (s.old_perm, s.new_perm, s.meta),
                                    (old, new_perm, (vmo, off0 + (s.start - a))),
                                    "{at}：改权限片段的旧权限、新权限或 VMO 偏移"
                                );
                                cursor += s.len;
                            }
                            assert_eq!(cursor, vaddr + len, "{at}：改权限片段没铺满请求区间");
                            m[1] += 1;
                        }
                        _ => panic!("{at}：模型判 {want:?}，区间树判 {:?}", got.as_ref().map(|v| v.len())),
                    }
                    if let Ok(range) = &want {
                        for p in range.clone() {
                            oracle[p] = new_perm;
                        }
                    }
                }
                match &want {
                    Ok(_) => {
                        let aligned = vaddr % huge == 0 && len % huge == 0;
                        m[4] += aligned as usize;
                        m[5] += (!aligned) as usize;
                    }
                    Err(VmarTreeError::Unaligned) => m[2] += 1,
                    Err(VmarTreeError::NotMapped) => m[3] += 1,
                    Err(e) => panic!("{at}：区间操作不该产出 {e:?}"),
                }
                assert_page_view(&t, &oracle, &mut cover, a, vmo, off0, &at);
                assert_invariants(&t, &at);
            }
            meters.push(m);
        }
        // 序列真的走遍了各条路径，才有对拍的意义。
        let mut report = String::new();
        let mut all_ok = true;
        for (i, &[unmap_ok, protect_ok, unaligned, not_mapped, huge_ok, sub_ok]) in meters.iter().enumerate() {
            let ok = unmap_ok > 3 && protect_ok > 7 && huge_ok > 5 && sub_ok > 4 && unaligned > 0 && not_mapped > 0;
            all_ok &= ok;
            report.push_str(&format!(
                " 第 {i} 组（{} 张，{:#x}）：成功的解除 {unmap_ok}、改权限 {protect_ok}、按大页对齐 {huge_ok}、大页内小页切分 {sub_ok}；拒绝 Unaligned {unaligned}、NotMapped {not_mapped}。",
                CASES[i].1, CASES[i].0
            ));
        }
        assert!(all_ok, "随机切分的路径没走全：{report}");
    }

    /// 嵌套用例的参考模型：活作用域与叶各一条扁平数组，判定靠逐条扫，不复用有序树的查询。
    #[derive(Default)]
    struct OTree {
        /// `(id, parent, base, len)`
        scopes: Vec<ScopeTuple>,
        leaves: Vec<LeafTuple>,
        next_id: VmarId,
    }

    impl OTree {
        fn new_root() -> Self {
            Self {
                scopes: vec![(ROOT_VMAR_ID, None, HP_BASE, HP_SPAN)],
                leaves: Vec::new(),
                next_id: ROOT_VMAR_ID + 1,
            }
        }
        fn scope(&self, id: VmarId) -> Option<(Option<VmarId>, usize, usize)> {
            self.scopes.iter().find(|s| s.0 == id).map(|s| (s.1, s.2, s.3))
        }
        fn slot(&self, id: VmarId, vaddr: usize, len: usize) -> Result<(), VmarTreeError> {
            let Some((_, base, span)) = self.scope(id) else {
                return Err(VmarTreeError::InvalidVmar);
            };
            if vaddr % PAGE_SIZE != 0 || len % PAGE_SIZE != 0 || len == 0 {
                return Err(VmarTreeError::Unaligned);
            }
            match (vaddr.checked_add(len), base.checked_add(span)) {
                (Some(end), Some(limit)) if vaddr >= base && end <= limit => {}
                _ => return Err(VmarTreeError::OutOfBounds),
            }
            let end = vaddr + len;
            let hits = |s: usize, l: usize| s < end && vaddr < s + l;
            let busy = self.leaves.iter().any(|l| l.0 == id && hits(l.1, l.2))
                || self.scopes.iter().any(|s| s.1 == Some(id) && hits(s.2, s.3));
            if busy {
                Err(VmarTreeError::Overlap)
            } else {
                Ok(())
            }
        }
        fn allocate_child(&mut self, parent: VmarId, vaddr: usize, len: usize) -> Result<VmarId, VmarTreeError> {
            self.slot(parent, vaddr, len)?;
            let child = self.next_id;
            self.next_id += 1;
            self.scopes.push((child, Some(parent), vaddr, len));
            Ok(child)
        }
        fn insert_leaf(
            &mut self,
            owner: VmarId,
            vaddr: usize,
            len: usize,
            kind: LeafKind,
            perm: u8,
            meta: (usize, usize),
        ) -> Result<(), VmarTreeError> {
            self.slot(owner, vaddr, len)?;
            self.leaves.push((owner, vaddr, len, kind, perm, meta));
            Ok(())
        }
        /// 从某叶的起点解除 `head` 字节：回流一片，余下的后缀偏移前推。
        fn unmap_head(&mut self, owner: VmarId, start: usize, head: usize) -> Option<Vec<(usize, usize, LeafKind, u8, (usize, usize))>> {
            let i = self.leaves.iter().position(|l| l.0 == owner && l.1 == start)?;
            let (_, _, len, kind, perm, meta) = self.leaves[i];
            if head > len {
                return None;
            }
            self.leaves.remove(i);
            if len > head {
                self.leaves.push((owner, start + head, len - head, kind, perm, (meta.0, meta.1 + head)));
            }
            Some(vec![(start, head, kind, perm, meta)])
        }
        fn in_subtree(&self, id: VmarId, top: VmarId) -> bool {
            let mut cur = Some(id);
            while let Some(c) = cur {
                if c == top {
                    return true;
                }
                cur = self.scope(c).and_then(|s| s.0);
            }
            false
        }
        /// 所在层数（根算 1）。
        fn depth(&self, id: VmarId) -> usize {
            let mut d = 1;
            let mut cur = self.scope(id).and_then(|s| s.0);
            while let Some(p) = cur {
                d += 1;
                cur = self.scope(p).and_then(|s| s.0);
            }
            d
        }
        /// 销毁：摘掉整棵子树，子树里的叶按起点序各回流一次；不在册的号回流空。
        fn destroy(&mut self, id: VmarId) -> Vec<(usize, usize, LeafKind, u8, (usize, usize))> {
            if self.scope(id).is_none() {
                return Vec::new();
            }
            let dead: Vec<VmarId> = self
                .scopes
                .iter()
                .filter(|s| self.in_subtree(s.0, id))
                .map(|s| s.0)
                .collect();
            self.scopes.retain(|s| !dead.contains(&s.0));
            let mut out = Vec::new();
            self.leaves.retain(|l| {
                if dead.contains(&l.0) {
                    out.push((l.1, l.2, l.3, l.4, l.5));
                    false
                } else {
                    true
                }
            });
            out.sort_by_key(|l| l.0);
            out
        }
    }

    /// 挑作用域：八成从在册的里面挑，两成随机（旧号或没发过的号）。
    fn pick_scope(o: &OTree, rng: &mut u64) -> VmarId {
        if splitmix64(rng) % 10 < 8 && !o.scopes.is_empty() {
            o.scopes[(splitmix64(rng) as usize) % o.scopes.len()].0
        } else {
            splitmix64(rng) % (o.next_id + 3)
        }
    }

    /// 在作用域里挑槽位：长度取自 `lens`；起点七成吸到对齐单位上（长度按 1 GiB 整除取 1 GiB、
    /// 按 2 MiB 整除取 2 MiB、作用域装不下或长度太碎就退到页），其余按页随机；
    /// 九分之一带半页偏移（应拒 `Unaligned`）。只管生成，成不成由两边各自判。
    fn pick_slot(o: &OTree, id: VmarId, rng: &mut u64, lens: &[usize]) -> (usize, usize) {
        let len = lens[(splitmix64(rng) as usize) % lens.len()];
        let Some((_, base, span)) = o.scope(id) else {
            return (HP_BASE, len);
        };
        let limit = base + span;
        let mut unit = if len % GIB1 == 0 {
            GIB1
        } else if len % MIB2 == 0 {
            MIB2
        } else if base % MIB2 == 0 {
            MIB2
        } else {
            PAGE_SIZE
        };
        let (mut lo, mut hi) = ((base + unit - 1) / unit * unit, limit / unit * unit);
        if lo >= hi || hi - lo < len {
            unit = PAGE_SIZE;
            lo = base;
            hi = limit;
        }
        let slots = (hi - lo) / unit;
        let vaddr = if slots == 0 {
            base
        } else if splitmix64(rng) % 10 < 7 {
            lo + (splitmix64(rng) as usize % slots) * unit
        } else {
            lo + (splitmix64(rng) as usize % ((hi - lo) / PAGE_SIZE + 1)) * PAGE_SIZE
        };
        let vaddr = if splitmix64(rng) % 9 == 0 { vaddr + PAGE_SIZE / 2 } else { vaddr };
        (vaddr, len)
    }

    /// 子 Vmar 释放零泄漏（脚本化、手算）：三层嵌套、子树里 Demand 与 Mapped 都有、
    /// 父里紧贴子区间左右都有叶。销毁中层：子树里的叶各回流一次、子树范围逐页探空、
    /// 父的叶一张不动、整块槽位立即可重新映射；旧号再来销毁是空操作，动不到父的新叶。
    #[test]
    fn destroy_child_vmar_returns_each_leaf_once_and_leaks_nothing() {
        let mut t = VmarTree::<(usize, usize)>::new_root(HP_BASE, HP_SPAN);
        let b = HP_BASE;
        let c1b = b + GIB1;
        let g1b = c1b + 128 * MIB2;
        let c2b = c1b + GIB1 / 2;
        // 根：左邻叶 [b, b+2M)；子 c1 = [b+1G, b+2G)；右邻叶 [b+2G, +2M)；再隔一页的叶 [b+3G, +2M)。
        t.insert_leaf(ROOT_VMAR_ID, b, MIB2, LeafKind::Mapped, 3, (1, 0)).unwrap();
        let c1 = t.allocate_child(ROOT_VMAR_ID, c1b, GIB1).unwrap();
        let g1 = t.allocate_child(c1, g1b, 4 * MIB2).unwrap();
        let c2 = t.allocate_child(c1, c2b, GIB1 / 2).unwrap();
        t.insert_leaf(ROOT_VMAR_ID, b + 2 * GIB1, MIB2, LeafKind::Mapped, 1, (5, MIB2)).unwrap();
        t.insert_leaf(ROOT_VMAR_ID, b + 3 * GIB1, MIB2, LeafKind::Mapped, 1, (5, 0)).unwrap();
        // c1 自己：开头 2 MiB 的 Demand；孙 g1：开头 2 MiB 的 Mapped，后面挂一个空孙 c3；c2：整 512 MiB 一张 Mapped。
        t.insert_leaf(c1, c1b, MIB2, LeafKind::Demand, 5, (2, MIB2)).unwrap();
        t.insert_leaf(g1, g1b, MIB2, LeafKind::Mapped, 7, (3, 0)).unwrap();
        let c3 = t.allocate_child(g1, g1b + 2 * MIB2, MIB2).unwrap();
        t.insert_leaf(c2, c2b, GIB1 / 2, LeafKind::Mapped, 3, (4, 3 * GIB1)).unwrap();
        assert_eq!(leaves_sorted(&t).len(), 6, "建树后");
        assert_eq!(scopes_sorted(&t).len(), 5, "建树后：根、c1、g1、c2、c3");
        assert_invariants(&t, "建树后");

        let removed = t.destroy_vmar(c1);
        let got: Vec<(usize, usize, LeafKind, u8, (usize, usize))> =
            removed.iter().map(|s| (s.start, s.len, s.kind, s.perm, s.meta)).collect();
        // 手算：c1 的 Demand 2 MiB、孙的 Mapped 2 MiB、c2 的 Mapped 512 MiB（= 256 × 2 MiB）；
        // 各出现一次、按起点序；空孙 c3 不回流任何东西；根里三张叶一张都不回流。
        assert_eq!(
            got,
            vec![
                (c1b, MIB2, LeafKind::Demand, 5, (2, MIB2)),
                (g1b, MIB2, LeafKind::Mapped, 7, (3, 0)),
                (c2b, GIB1 / 2, LeafKind::Mapped, 3, (4, 3 * GIB1)),
            ]
        );
        // 回流面积 = 子树在册叶面积：258 × 2 MiB = 132096 页（131072 + 512 + 512）
        let bytes: usize = removed.iter().map(|s| s.len).sum();
        let pages: usize = removed.iter().map(|s| s.len / PAGE_SIZE).sum();
        assert_eq!((bytes, pages), (258 * MIB2, 132_096));

        // 零泄漏：子树范围首尾页与每张回流叶的首尾页都探不到；根的三张叶逐位不变。
        for va in [c1b, c1b + GIB1 - PAGE_SIZE] {
            assert!(t.find_leaf_at(va).is_none(), "{va:#x} 还探得到叶");
        }
        for s in &removed {
            assert!(t.find_leaf_at(s.start).is_none() && t.find_leaf_at(s.start + s.len - PAGE_SIZE).is_none(), "{:#x} 还探得到叶", s.start);
        }
        let root_leaves = vec![
            (ROOT_VMAR_ID, b, MIB2, LeafKind::Mapped, 3, (1, 0)),
            (ROOT_VMAR_ID, b + 2 * GIB1, MIB2, LeafKind::Mapped, 1, (5, MIB2)),
            (ROOT_VMAR_ID, b + 3 * GIB1, MIB2, LeafKind::Mapped, 1, (5, 0)),
        ];
        assert_eq!(leaves_sorted(&t), root_leaves);
        assert_eq!(scopes_sorted(&t), vec![(ROOT_VMAR_ID, None, HP_BASE, HP_SPAN)]);
        for dead in [c1, g1, c2, c3] {
            assert_eq!(t.scope_bounds(dead), None, "{dead} 还在册");
            assert_eq!(t.check_slot(dead, c1b, PAGE_SIZE), Err(VmarTreeError::InvalidVmar), "{dead} 的号还没作废");
        }
        assert_invariants(&t, "销毁 c1 后");

        // 父区间整块立即可重新映射（占位没残留）；映射之后旧号再来销毁是空操作，动不到父的新叶。
        assert_eq!(t.check_slot(ROOT_VMAR_ID, c1b, GIB1), Ok(c1b + GIB1));
        t.insert_leaf(ROOT_VMAR_ID, c1b, GIB1, LeafKind::Mapped, 3, (9, 0)).unwrap();
        for stale in [c3, g1, c2, c1, ROOT_VMAR_ID + 50] {
            assert!(t.destroy_vmar(stale).is_empty(), "旧号 {stale} 的销毁回流了东西");
        }
        assert_eq!(t.find_leaf_at(c1b).unwrap().meta, (9, 0));
        assert_eq!(t.find_leaf_at(c1b + GIB1 - PAGE_SIZE).unwrap().len, GIB1);
        assert_eq!(leaves_sorted(&t).len(), 4);
        assert_invariants(&t, "重映射后旧号销毁");
        // 重复销毁幂等：整棵树原样，销毁根的旧号……根还活着，拆根见下。
        assert_eq!(t.destroy_vmar(c1).len(), 0);

        // 拆根：四张叶各回流一次、按起点序；两表皆空；此后排空返回空、根号也作废。
        let all = t.destroy_vmar(ROOT_VMAR_ID);
        let starts: Vec<usize> = all.iter().map(|s| s.start).collect();
        assert_eq!(starts, vec![b, c1b, b + 2 * GIB1, b + 3 * GIB1]);
        let lens: Vec<usize> = all.iter().map(|s| s.len).collect();
        assert_eq!(lens, vec![MIB2, GIB1, MIB2, MIB2]);
        assert!(t.active_leaves.is_empty() && t.scopes.is_empty(), "拆根后还有残留");
        assert!(t.drain_all().is_empty());
        assert!(t.find_leaf_at(b).is_none());
        assert_eq!(t.scope_bounds(ROOT_VMAR_ID), None);
        assert_eq!(t.check_slot(ROOT_VMAR_ID, b, PAGE_SIZE), Err(VmarTreeError::InvalidVmar));
        assert_eq!(t.destroy_vmar(ROOT_VMAR_ID).len(), 0);
        assert_invariants(&t, "拆根后");
    }

    /// 随机嵌套树上的释放对拍：子 Vmar 与叶都按大页尺寸生成，销毁八成落在在册的非根作用域上、
    /// 其余随机发号（旧号、没发过的号、根）。每一步核对返回值、作用域表、叶表与内部不变量，
    /// 并钉一条守恒账：登记进来的页 = 回流出去的页 + 还在册的页。
    #[test]
    fn child_vmar_release_conserves_every_page_over_random_nested_trees() {
        // [切子成功, 其中 1 GiB 对齐, 登记叶成功, 其中 2 MiB 整页, 其中 1 GiB 整页,
        //  非空销毁, 空销毁（旧号或没发过的号）, 销毁过的最深子树层数]
        let mut m = [0usize; 8];
        for seed in 1..=24u64 {
            let mut t = VmarTree::<(usize, usize)>::new_root(HP_BASE, HP_SPAN);
            let mut o = OTree::new_root();
            let mut rng = 0x5eed_c0de_0000 + seed;
            // 守恒账（页）
            let (mut inserted, mut returned) = (0usize, 0usize);
            // 每个种子的根里先登记一张 1 GiB 整页叶（虚址、长度、VMO 偏移都按 1 GiB 对齐），
            // 保证「大页尺寸的叶随子树一起回收」这条路径每个种子都走到。
            let (gig_at, gig_meta) = (HP_BASE + 5 * GIB1, (1usize, 2 * GIB1));
            t.insert_leaf(ROOT_VMAR_ID, gig_at, GIB1, LeafKind::Mapped, 3, gig_meta).unwrap();
            assert_eq!(o.insert_leaf(ROOT_VMAR_ID, gig_at, GIB1, LeafKind::Mapped, 3, gig_meta), Ok(()));
            inserted += GIB1 / PAGE_SIZE;
            m[2] += 1;
            m[4] += 1;
            for step in 0..220 {
                if o.scopes.is_empty() {
                    // 根被拆了：两边同时从新的根开始
                    t = VmarTree::new_root(HP_BASE, HP_SPAN);
                    o = OTree::new_root();
                }
                let at = format!("种子 {seed} 第 {step} 步");
                let roll = splitmix64(&mut rng) % 100;
                let id = pick_scope(&o, &mut rng);
                if roll < 34 {
                    let (vaddr, len) = pick_slot(&o, id, &mut rng, &[MIB2, 4 * MIB2, 64 * MIB2, 256 * MIB2, GIB1, 2 * GIB1]);
                    let want = o.allocate_child(id, vaddr, len);
                    let got = t.allocate_child(id, vaddr, len);
                    assert_eq!(got, want, "{at}：allocate_child({id}, {vaddr:#x}, {len:#x})");
                    if got.is_ok() {
                        m[0] += 1;
                        m[1] += (vaddr % GIB1 == 0 && len % GIB1 == 0) as usize;
                    }
                } else if roll < 72 {
                    let (vaddr, len) =
                        pick_slot(&o, id, &mut rng, &[PAGE_SIZE, 3 * PAGE_SIZE, MIB2, MIB2 + PAGE_SIZE, 3 * MIB2, GIB1 / 2, GIB1]);
                    let kind = if splitmix64(&mut rng) % 3 == 0 { LeafKind::Demand } else { LeafKind::Mapped };
                    let perm = (splitmix64(&mut rng) % 8) as u8;
                    let meta = ((splitmix64(&mut rng) % 4) as usize, (splitmix64(&mut rng) % 64) as usize * MIB2);
                    let want = o.insert_leaf(id, vaddr, len, kind, perm, meta);
                    let got = t.insert_leaf(id, vaddr, len, kind, perm, meta);
                    assert_eq!(got, want, "{at}：insert_leaf({id}, {vaddr:#x}, {len:#x})");
                    if got.is_ok() {
                        inserted += len / PAGE_SIZE;
                        m[2] += 1;
                        m[3] += (vaddr % MIB2 == 0 && len % MIB2 == 0 && meta.1 % MIB2 == 0) as usize;
                        m[4] += (vaddr % GIB1 == 0 && len % GIB1 == 0 && meta.1 % GIB1 == 0) as usize;
                    }
                } else if roll < 92 {
                    // 销毁：八成落在在册的非根作用域上，其余随机发号（旧号、没发过的号、根）。
                    let non_root: Vec<VmarId> = o.scopes.iter().map(|s| s.0).filter(|&x| x != ROOT_VMAR_ID).collect();
                    let target = if !non_root.is_empty() && splitmix64(&mut rng) % 10 < 8 {
                        non_root[(splitmix64(&mut rng) as usize) % non_root.len()]
                    } else {
                        splitmix64(&mut rng) % (o.next_id + 3)
                    };
                    let was = o.scope(target);
                    let depth = o.scopes.iter().filter(|s| o.in_subtree(s.0, target)).map(|s| o.depth(s.0)).max().unwrap_or(0);
                    let want = o.destroy(target);
                    let got = t.destroy_vmar(target);
                    let got: Vec<(usize, usize, LeafKind, u8, (usize, usize))> =
                        got.iter().map(|s| (s.start, s.len, s.kind, s.perm, s.meta)).collect();
                    assert_eq!(got, want, "{at}：destroy_vmar({target})");
                    // 回流出来的每一叶，首尾页都探不到（没有残留在扁平叶表里）。
                    for (start, len, ..) in &want {
                        assert!(
                            t.find_leaf_at(*start).is_none() && t.find_leaf_at(start + len - PAGE_SIZE).is_none(),
                            "{at}：destroy_vmar({target}) 回流了 {start:#x}，树里还探得到"
                        );
                    }
                    if want.is_empty() {
                        m[6] += 1;
                    } else {
                        m[5] += 1;
                        m[7] = m[7].max(depth);
                        returned += want.iter().map(|l| l.1 / PAGE_SIZE).sum::<usize>();
                    }
                    // 非根销毁后，整块槽位在父里立即可用（占位没残留）。
                    if let Some((parent @ Some(_), base, len)) = was {
                        assert_eq!(t.check_slot(parent.unwrap(), base, len), Ok(base + len), "{at}：{target} 销毁后槽位没腾干净");
                    }
                } else if let Some((owner, start, len, ..)) = o.leaves.get((splitmix64(&mut rng) as usize) % o.leaves.len().max(1)).copied() {
                    // 解除某张在册叶的整张或前半（大叶的前半取到 2 MiB 边界）
                    let head = if splitmix64(&mut rng) % 2 == 0 {
                        len
                    } else if len >= 2 * MIB2 {
                        align_down(len / 2, MIB2)
                    } else {
                        (len / 2 / PAGE_SIZE).max(1) * PAGE_SIZE
                    };
                    let want = o.unmap_head(owner, start, head);
                    let got = t.unmap_range(owner, start, head);
                    let got: Option<Vec<(usize, usize, LeafKind, u8, (usize, usize))>> =
                        got.ok().map(|v| v.iter().map(|s| (s.start, s.len, s.kind, s.perm, s.meta)).collect());
                    assert_eq!(got, want, "{at}：unmap_range({owner}, {start:#x}, {head:#x})");
                    assert_eq!(want.as_ref().map(|v| v.len()), Some(1), "{at}：单叶内切分应只回流一片");
                    returned += head / PAGE_SIZE;
                }
                let mut want_scopes = o.scopes.clone();
                want_scopes.sort_by_key(|s| s.0);
                assert_eq!(scopes_sorted(&t), want_scopes, "{at}：作用域表");
                let mut want_leaves = o.leaves.clone();
                want_leaves.sort_by_key(|l| l.1);
                assert_eq!(leaves_sorted(&t), want_leaves, "{at}：叶表");
                assert_invariants(&t, &at);
                let alive: usize = o.leaves.iter().map(|l| l.2 / PAGE_SIZE).sum();
                assert_eq!(inserted, returned + alive, "{at}：页守恒被破（登记 {inserted}、回流 {returned}、在册 {alive}）");
            }
        }
        // 整批跑完页守恒始终成立（上面的逐步断言），所以登记数就是对拍里流转过的总页数。
        assert!(m[2] > 0, "对拍里没登记过叶：{m:?}");
        // 序列真的走遍了各条路径，才有对拍的意义。
        let [child_ok, gig_child, leaf_ok, mib2_leaf, gig_leaf, destroy_full, destroy_empty, depth] = m;
        assert!(
            child_ok > 400 && gig_child > 20 && leaf_ok > 700 && mib2_leaf > 200 && gig_leaf >= 24,
            "切子 {child_ok}（1 GiB 对齐 {gig_child}）、登记叶 {leaf_ok}（2 MiB 整页 {mib2_leaf}、1 GiB 整页 {gig_leaf}）；{m:?}"
        );
        assert!(
            destroy_full > 120 && destroy_empty > 400 && depth >= 4,
            "非空销毁 {destroy_full}、空销毁 {destroy_empty}、最深子树层数 {depth}；{m:?}"
        );
    }
}
