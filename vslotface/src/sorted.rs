//! Lock Model #62 Wave 2E：有序 VMAR 区间表的 O(log N) 二分查找与对齐空洞分配器（零 `unsafe`）。
//!
//! **动机**：现役 `Vmar::regions` 线性扫描在进程拥有数百段动态映射/按需段时，每次
//! `vmar_map`、`vmar_unmap`、`vmar_protect` 与缺页探针均付 O(N) 代价。本模块基于
//! 「非重叠区间按 `start` 严格升序排列」不变量，提供与现有线性 `check_slot_at` /
//! `find_exact_at` / `find_mapped_at` / `demand_hit_at` 100% 逐位等价的 O(log N) 单源
//! 二分算子，外加支持对齐要求的首次适应空洞查找 `sorted_find_gap`。

use crate::{aligned_nonzero, bounds_end, overlaps, SlotError, SlotKind, SlotView, PAGE_SIZE};

/// 检验有序视图不变量：全部区间非空对齐、按 `start` 严格升序且两两互不重叠。
pub fn is_sorted_disjoint<V: SlotView + ?Sized>(view: &V) -> bool {
    let n = view.slot_len();
    let mut prev_end = 0usize;
    for i in 0..n {
        let r = view.slot_get(i);
        if r.len == 0 {
            return false;
        }
        let Some(end) = r.start.checked_add(r.len) else {
            return false;
        };
        if i > 0 && r.start < prev_end {
            return false;
        }
        prev_end = end;
    }
    true
}

/// 二分求第一个 `region.start >= key` 的下标（标准 `lower_bound`，O(log N)）。
#[inline]
pub fn lower_bound_start<V: SlotView + ?Sized>(view: &V, key: usize) -> usize {
    let mut lo = 0usize;
    let mut hi = view.slot_len();
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if view.slot_get(mid).start < key {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// O(log N) 重叠判定：在有序不重叠区间表中，`[start, end)` 只可能与 `idx = lower_bound(start)`
/// 及其直接前驱 `idx - 1` 重叠。
#[inline]
pub fn sorted_overlaps<V: SlotView + ?Sized>(view: &V, start: usize, end: usize) -> bool {
    let n = view.slot_len();
    let idx = lower_bound_start(view, start);
    if idx < n {
        let r = view.slot_get(idx);
        if overlaps(start, end, r.start, r.len) {
            return true;
        }
    }
    if idx > 0 {
        let prev = view.slot_get(idx - 1);
        if overlaps(start, end, prev.start, prev.len) {
            return true;
        }
    }
    false
}

/// O(log N) 槽位三查（严格保持 `Unaligned → OutOfBounds → Overlap` 错误优先级），
/// 通过时返回新区间应当插入的有序下标 `insert_idx`。
pub fn sorted_check_slot<V: SlotView + ?Sized>(
    view: &V,
    vaddr: usize,
    len: usize,
    base: usize,
    span: usize,
) -> Result<usize, SlotError> {
    if !aligned_nonzero(vaddr, len) {
        return Err(SlotError::Unaligned);
    }
    let end = bounds_end(vaddr, len, base, span).ok_or(SlotError::OutOfBounds)?;
    let idx = lower_bound_start(view, vaddr);
    let n = view.slot_len();
    if idx < n {
        let r = view.slot_get(idx);
        if overlaps(vaddr, end, r.start, r.len) {
            return Err(SlotError::Overlap);
        }
    }
    if idx > 0 {
        let prev = view.slot_get(idx - 1);
        if overlaps(vaddr, end, prev.start, prev.len) {
            return Err(SlotError::Overlap);
        }
    }
    Ok(idx)
}

/// O(log N) 精确匹配查找（`Mapped | Demand`），与线性 `find_exact_at` 逐位等价。
pub fn sorted_find_exact<V: SlotView + ?Sized>(
    view: &V,
    start: usize,
    len: usize,
) -> Option<usize> {
    let idx = lower_bound_start(view, start);
    if idx >= view.slot_len() {
        return None;
    }
    let r = view.slot_get(idx);
    if r.start == start && r.len == len && matches!(r.kind, SlotKind::Mapped | SlotKind::Demand) {
        Some(idx)
    } else {
        None
    }
}

/// O(log N) 已映射精确查找（`Mapped-only`），与线性 `find_mapped_at` 逐位等价。
pub fn sorted_find_mapped<V: SlotView + ?Sized>(
    view: &V,
    start: usize,
    len: usize,
) -> Option<usize> {
    let idx = lower_bound_start(view, start);
    if idx >= view.slot_len() {
        return None;
    }
    let r = view.slot_get(idx);
    if r.start == start && r.len == len && r.kind == SlotKind::Mapped {
        Some(idx)
    } else {
        None
    }
}

/// O(log N) 按需缺页探针命中查找：定位包含 `fault_va` 且 `kind == Demand` 的区间下标，
/// 与线性 `demand_hit_at` 逐位等价。
pub fn sorted_demand_hit<V: SlotView + ?Sized>(view: &V, fault_va: usize) -> Option<usize> {
    let n = view.slot_len();
    if n == 0 {
        return None;
    }
    // 找最后一个 `start <= fault_va` 的区间（= upper_bound(fault_va) - 1）
    let mut lo = 0usize;
    let mut hi = n;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if view.slot_get(mid).start <= fault_va {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == 0 {
        return None;
    }
    let idx = lo - 1;
    let r = view.slot_get(idx);
    if r.kind == SlotKind::Demand
        && fault_va >= r.start
        && (fault_va - r.start) < r.len
    {
        Some(idx)
    } else {
        None
    }
}

/// 在有序区间表 `[base, base + span)` 中寻找满足 `align`（2 的幂且 >= PAGE_SIZE）对齐的
/// 首个可容纳 `len` 字节的空闲空洞起点（用于动态 `vmar_allocate` / ASLR 偏移落点）。
pub fn sorted_find_gap<V: SlotView + ?Sized>(
    view: &V,
    base: usize,
    span: usize,
    len: usize,
    align: usize,
) -> Option<usize> {
    if !aligned_nonzero(0, len) || !align.is_power_of_two() || align < PAGE_SIZE {
        return None;
    }
    let limit = base.checked_add(span)?;
    let align_up = |x: usize| -> Option<usize> {
        let mask = align - 1;
        x.checked_add(mask).map(|v| v & !mask)
    };
    let mut cursor = align_up(base)?;
    let n = view.slot_len();
    for i in 0..n {
        let r = view.slot_get(i);
        let r_end = r.start.checked_add(r.len)?;
        if r_end <= cursor {
            continue;
        }
        if let Some(cand_end) = cursor.checked_add(len) {
            if cand_end <= r.start && cand_end <= limit {
                return Some(cursor);
            }
        } else {
            return None;
        }
        cursor = align_up(r_end)?;
        if cursor >= limit {
            return None;
        }
    }
    let cand_end = cursor.checked_add(len)?;
    if cand_end <= limit {
        Some(cursor)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::{check_slot_of, demand_hit_at, find_exact_at, find_mapped_at, SlotRegion};
    use std::vec::Vec;

    #[test]
    fn bounds_end_handles_high_half_near_usize_max_without_overflow() {
        let base = usize::MAX - 0xFFF; // 顶页起点（不页对齐仅为测试极值；换页对齐极值）
        let _ = base;
        let high_base = usize::MAX - (PAGE_SIZE * 4 - 1); // 0xFFFF_FFFF_FFFF_C000
        let span = PAGE_SIZE * 3;
        assert_eq!(bounds_end(high_base, PAGE_SIZE, high_base, span), Some(high_base + PAGE_SIZE));
        assert_eq!(bounds_end(high_base + PAGE_SIZE * 3, PAGE_SIZE, high_base, span), None);
        // 极端 span 使 base + span 溢过 usize::MAX 时不得 panic
        let near_top = usize::MAX - PAGE_SIZE + 1; // 0xFFFF_FFFF_FFFF_F000
        assert_eq!(bounds_end(near_top, PAGE_SIZE, near_top, PAGE_SIZE * 2), None);
    }

    #[test]
    fn differential_oracle_2000_ops_matches_linear_scan() {
        let base = 0x10_0000usize;
        let span = 0x4000_0000usize; // 1 GiB
        let mut regs: Vec<SlotRegion> = Vec::new();
        let mut rng: u64 = 0xCAFE_BABE_1234_5678u64;
        let mut next = || {
            rng ^= rng >> 12;
            rng ^= rng << 25;
            rng ^= rng >> 27;
            rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
        };
        let kinds = [SlotKind::Reserved, SlotKind::Mapped, SlotKind::Demand];

        for _ in 0..2000 {
            let pages = ((next() % 16) + 1) as usize;
            let len = pages * PAGE_SIZE;
            let vaddr = base + ((next() % 4096) as usize) * PAGE_SIZE;
            let lin_chk = check_slot_of(vaddr, len, base, span, regs.as_slice());
            let bin_chk = sorted_check_slot(regs.as_slice(), vaddr, len, base, span);
            assert_eq!(lin_chk.is_ok(), bin_chk.is_ok());
            if let (Err(le), Err(be)) = (lin_chk, bin_chk) {
                assert_eq!(le, be, "错误优先级必须逐位一致");
            }
            if let Ok(ins) = bin_chk {
                if regs.len() < 256 {
                    let kind = kinds[(next() % 3) as usize];
                    regs.insert(ins, SlotRegion { start: vaddr, len, kind });
                    assert!(is_sorted_disjoint(regs.as_slice()));
                }
            }
            // 对拍精确查与缺页探针
            assert_eq!(
                sorted_find_exact(regs.as_slice(), vaddr, len),
                find_exact_at(regs.as_slice(), vaddr, len).ok()
            );
            assert_eq!(
                sorted_find_mapped(regs.as_slice(), vaddr, len),
                find_mapped_at(regs.as_slice(), vaddr, len).ok()
            );
            let probe_va = vaddr + ((next() as usize) % PAGE_SIZE);
            assert_eq!(
                sorted_demand_hit(regs.as_slice(), probe_va),
                demand_hit_at(regs.as_slice(), probe_va)
            );
            // 偶尔随机删除一段
            if !regs.is_empty() && (next() % 5) == 0 {
                let rm = (next() as usize) % regs.len();
                regs.remove(rm);
            }
        }

        // 验证对齐空洞查找
        let gap = sorted_find_gap(regs.as_slice(), base, span, PAGE_SIZE * 4, PAGE_SIZE * 16)
            .expect("1GiB 空间内必有 64KiB 对齐 16KiB 空洞");
        assert_eq!(gap % (PAGE_SIZE * 16), 0);
        assert!(sorted_check_slot(regs.as_slice(), gap, PAGE_SIZE * 4, base, span).is_ok());
    }
}
