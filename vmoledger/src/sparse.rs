//! 稀疏页账：大稀疏 VMO 的页面生命周期簿记（W1-4 第 1 刀）。
//!
//! [`RadixPageLedger`] 与稠密 [`crate::PageLedger`] 是同一套页面状态机的两种
//! 存储：提交/归还资格、映射计数悬空 PTE 防线、MMIO 窗口恒空记账、连续
//! 阶块整借整还——公共面逐项同律，由随机对拍钉住（`tests/sparse_oracle_dense.rs`）。
//! 差别只在「元数据正比于什么」：稠密账建账即按页数整段分配，稀疏账把页槽
//! 放进 [`Radix`]，正比于在册的页。本刀只落纯面，内核仍消费稠密账；接线
//! 与稠密账降为对拍参照是第 5 刀的事。
//!
//! 在公共面之外，稀疏账多出三样（稠密账的 26 位高位空闲域此前一直空着）：
//!
//! - **可写映射计数** `wmapcnt`：内核看不见用户经映射写的页，所以「可写
//!   映射着的页」一律当脏页处理。两条结构性律由此成立：
//!   - [`RadixPageLedger::track_map`] 带 `writable` 即把页标脏（净位粘滞清除）；
//!   - [`RadixPageLedger::mark_clean`] 整段先验「无可写映射」才标净——干净页
//!     永远不同时是可写映射页。
//! - **`DISCARDABLE` 干净页逐出**（Zircon `ZX_VMO_DISCARDABLE` 同款状态机，
//!   收紧为只逐干净页）：对象级锁计数 + 「上次解锁后丢过页」标志。
//!   逐出资格 = 对象可丢弃 ∧ 页在册 ∧ 干净 ∧ 无映射；逐出即记标志，下次
//!   [`RadixPageLedger::lock`] 报 [`LockError::Discarded`]（锁照样取上）。带映射
//!   的页不许逐——悬空 PTE 防线对逐出同样成立，要逐先解映射。
//! - **CoW 引用计数**：帧的引用数住全局一张稀疏表 [`PageRefs`]（键 = PFN，
//!   不占稠密的逐帧元数据）。[`cow_snapshot`] 建快照子账（在册页共用帧、
//!   引用 +1，可写映射着的页不许分享）；[`write_plan`] 判写路（独占原地写、
//!   被分享先复制）；[`cow_break`] 换私页。帧是否「末次引用」只由
//!   [`PageRefs::release`] 判——还帧前必过它。
//!
//! 失败面：会分配的入口只有 [`RadixPageLedger::reserve`]（区间预留）、
//! [`RadixPageLedger::track_map`]（给未占位的页落映射计数）和 [`PageRefs::retain`]
//! （帧首次登记），都**失败零副作用**。[`RadixPageLedger::mark_committed`] 在页
//! 已预留或已占位时不分配；未预留时它自己长叶，长不出来返 `NoMem`——调用方
//! 把刚出的页还回去即可，账上一字未动。kernel 臂的推荐次序：资格判 → 预留
//! → 出页 → 落账。

use crate::radix::{Radix, TreeStats};
use crate::{check_bounds, PageRange, VmoError, PAGE_SHIFT, PAGE_SIZE};

/// PFN 域位宽 = `PA_BITS − PAGE_SHIFT` = 22（与稠密打包槽同域）。
const PFN_BITS: u32 = crate::PA_BITS - PAGE_SHIFT as u32;
/// PFN 域上限：页号必须小于它，越域的 PA 在落账入口即拒。
const PFN_LIMIT: usize = 1 << PFN_BITS;
/// 净位：页内容相对后备可再生，丢了不丢数据。提交起为脏，只有
/// [`RadixPageLedger::mark_clean`] 置位。
const CLEAN: u8 = 1;

/// 一页的账：物理页号 + 映射计数 + 可写映射计数 + 净位，恰 8 字节。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageSlot {
    /// 物理页号（0 = 未提交；全零槽 = 空项）。
    pub pfn: u32,
    /// 映射计数（u16 饱和，悬空 PTE 防线）。
    pub mapcnt: u16,
    /// 其中可写映射的条数（u8 饱和）。
    pub wmapcnt: u8,
    /// 标志位，目前只用 [`CLEAN`]。
    pub flags: u8,
}
const _: () = assert!(core::mem::size_of::<PageSlot>() == 8);

impl PageSlot {
    #[inline]
    fn pa(&self) -> Option<usize> {
        (self.pfn != 0).then(|| self.pfn as usize * PAGE_SIZE)
    }
}

/// 页的观测面（测试、ktest 与遥测读）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageView {
    /// 后备 PA（未提交 → `None`）。
    pub pa: Option<usize>,
    /// 映射计数。
    pub mapcnt: u16,
    /// 可写映射计数。
    pub wmapcnt: u8,
    /// 是否干净页。
    pub clean: bool,
}

/// 锁操作的结果域（不进 [`VmoError`]：那是 syscall 折码的单一来源）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockError {
    /// 非丢弃型对象，锁不了。
    NotDiscardable,
    /// 状态不对：已锁再锁、未锁去解。
    BadState,
    /// 锁已取上，但上次解锁之后有页被丢弃过（Zircon `ZX_ERR_UNAVAILABLE`）。
    Discarded,
}

/// 逐出资格判的结果域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvictError {
    /// 非丢弃型对象。
    NotDiscardable,
    /// 对象锁着且有在册页。
    Locked,
    /// 页不在册。
    NotCommitted,
    /// 脏页：逐了就丢数据。
    Dirty,
    /// 有映射：先解映射。
    Mapped,
}

/// CoW 操作的结果域。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CowError {
    /// 越界或长度为零。
    OutOfRange,
    /// 未页对齐。
    Unaligned,
    /// MMIO 窗口、钉死或连续阶块对象不许分享。
    NotSupported,
    /// 有可写映射的页：先撤可写再来。
    Mapped,
    /// 页不在册。
    NotCommitted,
    /// 帧没在引用表登记（提交臂漏登）。
    Unregistered,
    /// 页并未被分享，不必断开。
    NotShared,
    /// 元数据分配失败。
    NoMem,
    /// 帧的引用数已到上限，不再接受分享（调用方改走深拷贝）。
    Saturated,
}

#[derive(Debug, Clone, Copy)]
enum Backing {
    Anon,
    Mmio { pa_base: usize },
}

/// 稀疏页账：页槽住基数树，元数据正比于在册的页。
pub struct RadixPageLedger {
    /// 容量（字节，已页对齐）。
    size: usize,
    backing: Backing,
    tree: Radix<PageSlot>,
    /// 物理连续阶块：`Some((pa_base, order))` = 创建期整阶分配的连续后备。
    contig_block: Option<(usize, u8)>,
    /// DMA 钉死（`VMO_OPT_PINNED`/`VMO_OPT_CONTIGUOUS`）：禁止 `decommit`。
    pinned: bool,
    /// 在册页数（PFN 非零）。
    committed: usize,
    /// 有映射的页数（mapcnt 非零）。
    mapped: usize,
    discardable: bool,
    lock_count: u32,
    discarded_since_unlock: bool,
}

impl RadixPageLedger {
    /// 建匿名记账，O(1)、零分配。`size` 向上取整到页；`size == 0` 拒。
    pub fn new_anon(size: usize) -> Result<Self, VmoError> {
        Self::build(size, Backing::Anon, false)
    }

    /// 建丢弃型匿名记账（`ZX_VMO_DISCARDABLE` 同款，起手未锁）。
    pub fn new_anon_discardable(size: usize) -> Result<Self, VmoError> {
        Self::build(size, Backing::Anon, true)
    }

    fn build(size: usize, backing: Backing, discardable: bool) -> Result<Self, VmoError> {
        if size == 0 {
            return Err(VmoError::OutOfRange);
        }
        Ok(Self {
            size: size.div_ceil(PAGE_SIZE) * PAGE_SIZE,
            backing,
            tree: Radix::new(),
            contig_block: None,
            pinned: false,
            committed: 0,
            mapped: 0,
            discardable,
            lock_count: 0,
            discarded_since_unlock: false,
        })
    }

    /// 建 MMIO 窗口记账（双侧页对齐执法，O(1)、零分配）：设备 PA 不进页账，
    /// 映射计数照建。
    pub fn new_mmio(pa_base: usize, size: usize) -> Result<Self, VmoError> {
        if size == 0 {
            return Err(VmoError::OutOfRange);
        }
        if pa_base % PAGE_SIZE != 0 || size % PAGE_SIZE != 0 {
            return Err(VmoError::Unaligned);
        }
        Self::build(size, Backing::Mmio { pa_base }, false)
    }

    /// 建物理连续且钉死的匿名 DMA 记账：`[0..npages)` 创建即全量登记已提交。
    pub fn new_contiguous(size: usize, pa_base: usize, order: u8) -> Result<Self, VmoError> {
        if size == 0 || pa_base % PAGE_SIZE != 0 {
            return Err(if size == 0 { VmoError::OutOfRange } else { VmoError::Unaligned });
        }
        let npages = size.div_ceil(PAGE_SIZE);
        let Some(block_pages) = 1usize.checked_shl(order as u32) else {
            return Err(VmoError::OutOfRange);
        };
        if npages > block_pages {
            return Err(VmoError::OutOfRange);
        }
        let base_pfn = pa_base >> PAGE_SHIFT;
        if base_pfn.checked_add(npages).is_none_or(|top| top > PFN_LIMIT) {
            return Err(VmoError::OutOfRange);
        }
        let mut led = Self::build(size, Backing::Anon, false)?;
        // 唯一可失败的一步；失败时 `led` 整个丢弃，外界零可观测变化。
        led.tree.reserve(0, npages - 1)?;
        for i in 0..npages {
            let pfn = (base_pfn + i) as u32;
            led.tree.set(i, PageSlot { pfn, ..PageSlot::default() })?;
        }
        led.contig_block = Some((pa_base, order));
        led.pinned = true;
        led.committed = npages;
        Ok(led)
    }

    /// 置 DMA 钉死标志（`VMO_OPT_PINNED`）。
    pub fn set_pinned(&mut self) {
        self.pinned = true;
    }

    /// 是否钉死。
    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// 是否物理连续阶块后备。
    pub fn is_contiguous(&self) -> bool {
        self.contig_block.is_some()
    }

    /// MMIO 物理窗口区间 `(pa_base, size)`。
    pub fn mmio_pa_range(&self) -> Option<(usize, usize)> {
        match self.backing {
            Backing::Mmio { pa_base } => Some((pa_base, self.size)),
            Backing::Anon => None,
        }
    }

    /// 物理连续阶块的整阶归还参数；映射计数非零时拒还。
    pub fn contig_drop_block(&self) -> Option<(usize, usize)> {
        let (pa_base, order) = self.contig_block?;
        if self.any_mapped() {
            return None;
        }
        Some((pa_base, order as usize))
    }

    /// MMIO 物理窗口后备？
    pub fn is_mmio(&self) -> bool {
        matches!(self.backing, Backing::Mmio { .. })
    }

    /// 容量（字节，已页对齐）。
    pub fn size(&self) -> usize {
        self.size
    }

    /// 页数。
    pub fn npages(&self) -> usize {
        self.size / PAGE_SIZE
    }

    /// 第 `page_idx` 页的后备 PA（未提交 → `None`）。
    pub fn page_pa(&self, page_idx: usize) -> Option<usize> {
        if let Backing::Mmio { pa_base } = self.backing {
            return (page_idx < self.npages()).then(|| pa_base + page_idx * PAGE_SIZE);
        }
        self.tree.get(page_idx).pa()
    }

    /// `pos` 所在页的 `(PA, 页内偏移, 本步最多拷贝字节)`（前置：该页已提交）。
    pub fn page_span(&self, pos: usize, remaining: usize) -> (usize, usize, usize) {
        let page = pos / PAGE_SIZE;
        let off = pos % PAGE_SIZE;
        let n = core::cmp::min(PAGE_SIZE - off, remaining);
        (self.page_pa(page).expect("前置已校验全提交"), off, n)
    }

    /// 校验 `[offset, offset+len)` 全部落已提交页。只数在册项，代价正比于
    /// 区间里在册的页而非区间长度。
    pub fn ensure_committed(&self, offset: usize, len: usize) -> Result<(), VmoError> {
        let Some(end) = offset.checked_add(len) else { return Err(VmoError::OutOfRange) };
        let (first, last) = (offset / PAGE_SIZE, end.div_ceil(PAGE_SIZE));
        // An empty range covers no page and always succeeds: an unaligned
        // `offset` in a hole must not be mistaken for a one-page request.
        if len == 0 || first >= last {
            return Ok(());
        }
        match self.backing {
            Backing::Mmio { .. } if last <= self.npages() => Ok(()),
            Backing::Mmio { .. } => Err(VmoError::NotCommitted),
            Backing::Anon => {
                let have = self.tree.range(first, last - 1).filter(|(_, s)| s.pfn != 0).count();
                if have == last - first { Ok(()) } else { Err(VmoError::NotCommitted) }
            },
        }
    }

    /// commit 区间资格判（纯校验，与稠密账同律）。零长度拒 `OutOfRange`。
    pub fn commit_pages(&self, offset: usize, len: usize) -> Result<PageRange, VmoError> {
        if self.is_mmio() {
            return Err(VmoError::NotSupported);
        }
        if offset % PAGE_SIZE != 0 || len % PAGE_SIZE != 0 {
            return Err(VmoError::Unaligned);
        }
        check_bounds(self.size, offset, len)?;
        if len == 0 {
            return Err(VmoError::OutOfRange);
        }
        Ok(PageRange::new(offset, len))
    }

    /// 资格判 + 区间预留：保证区间内每页之后都能零分配地
    /// [`mark_committed`](Self::mark_committed)。可失败，失败零副作用。
    pub fn reserve(&mut self, offset: usize, len: usize) -> Result<PageRange, VmoError> {
        let range = self.commit_pages(offset, len)?;
        self.tree.reserve(range.first(), range.last())?;
        Ok(range)
    }

    /// 落账一页提交（kernel 臂出页成功后回调）。已预留或已占位时不分配；
    /// 否则自己长叶，长不出来返 `NoMem`、账上一字未动。`None` 落账 =
    /// 撤销该页的提交（测试面）。提交起为脏页。
    pub fn mark_committed(&mut self, page_idx: usize, pa: Option<usize>) -> Result<(), VmoError> {
        if self.is_mmio() {
            return Err(VmoError::NotSupported);
        }
        let pfn = match pa {
            Some(pa) => {
                let pfn = pa >> PAGE_SHIFT;
                if pfn == 0 || pfn >= PFN_LIMIT {
                    return Err(VmoError::OutOfRange);
                }
                pfn as u32
            },
            None => 0,
        };
        let rewire = |s: &mut PageSlot| {
            debug_assert!(!s.pa().is_some(), "mark_committed over a committed page leaks a frame");
            let old = *s;
            if pfn != 0 || old.pfn != 0 {
                s.pfn = pfn;
                s.flags = 0;
            }
            old
        };
        let old = match self.tree.update(page_idx, rewire) {
            Some(old) => old,
            None => self.tree.set(page_idx, PageSlot { pfn, ..PageSlot::default() })?,
        };
        if pfn != 0 && old.pfn == 0 {
            self.committed += 1;
        } else if pfn == 0 && old.pfn != 0 {
            self.committed -= 1;
        }
        Ok(())
    }

    /// decommit 区间资格判（零分配）：MMIO/钉死拒、对齐、界内，先整段验
    /// 「全已提交且无映射」再动。只走区间里在册的项。零长度拒 `OutOfRange`。
    pub fn decommit_check(&self, offset: usize, len: usize) -> Result<PageRange, VmoError> {
        if self.is_mmio() || self.pinned {
            return Err(VmoError::NotSupported);
        }
        if offset % PAGE_SIZE != 0 || len % PAGE_SIZE != 0 {
            return Err(VmoError::Unaligned);
        }
        check_bounds(self.size, offset, len)?;
        if len == 0 {
            return Err(VmoError::OutOfRange);
        }
        let range = PageRange::new(offset, len);
        let mut expect = range.first();
        for (idx, slot) in self.tree.range(range.first(), range.last()) {
            if idx != expect || slot.pfn == 0 {
                return Err(VmoError::NotCommitted);
            }
            if slot.mapcnt > 0 {
                return Err(VmoError::Mapped);
            }
            expect += 1;
        }
        if expect <= range.last() {
            return Err(VmoError::NotCommitted);
        }
        Ok(range)
    }

    /// decommit 落账（只清账不还帧）：清 PFN 与净位、保映射计数。零分配。
    pub fn mark_decommitted(&mut self, page_idx: usize) -> Option<usize> {
        if self.is_mmio() {
            return None;
        }
        let mut old_pfn = 0u32;
        self.tree.update(page_idx, |s| {
            old_pfn = s.pfn;
            if s.pfn != 0 {
                s.pfn = 0;
                s.flags = 0;
            }
        });
        if old_pfn == 0 {
            return None;
        }
        self.committed -= 1;
        Some(old_pfn as usize * PAGE_SIZE)
    }

    /// 区间映射计数 +1（vmar `map` 成功后回调）。`writable` = 这次映射带写
    /// 权限：计进 `wmapcnt` 并把页标脏。页未占位时给它们落叶——可失败，失败
    /// 零副作用；页已在册（kernel 的两条映射路径都是）时不分配。
    pub fn track_map(&mut self, offset: usize, len: usize, writable: bool) -> Result<(), VmoError> {
        check_bounds(self.size, offset, len)?;
        let (first, last) = (offset / PAGE_SIZE, (offset + len) / PAGE_SIZE);
        if last > first {
            self.tree.reserve(first, last - 1)?;
        }
        for page in first..last {
            let newly = self
                .tree
                .update(page, |s| {
                    let was_zero = s.mapcnt == 0;
                    s.mapcnt = s.mapcnt.saturating_add(1);
                    if writable {
                        s.wmapcnt = s.wmapcnt.saturating_add(1);
                        s.flags &= !CLEAN;
                    }
                    was_zero
                })
                .expect("pages of the range were reserved");
            self.mapped += usize::from(newly);
        }
        Ok(())
    }

    /// 区间映射计数 −1（`unmap` 成功后回调）。`writable` 须与当初登记的一
    /// 致。零分配；未提交页的计数归零后页槽即回收。
    pub fn untrack_map(&mut self, offset: usize, len: usize, writable: bool) {
        let npages = self.npages();
        let first = (offset / PAGE_SIZE).min(npages);
        let last = offset.checked_add(len).map_or(npages, |e| (e / PAGE_SIZE).min(npages));
        for page in first..last {
            let had_one = self.tree.update(page, |s| {
                let was_one = s.mapcnt == 1;
                s.mapcnt = s.mapcnt.saturating_sub(1);
                if writable {
                    s.wmapcnt = s.wmapcnt.saturating_sub(1);
                }
                // 钳位按 u16 比：`mapcnt as u8` 在 ≥ 256 时回绕成小数，会把
                // 合法的 wmapcnt 误清零。进得了这支说明 `mapcnt < wmapcnt ≤ 255`，
                // 之后再 `as u8` 无损。
                if u16::from(s.wmapcnt) > s.mapcnt {
                    s.wmapcnt = s.mapcnt as u8;
                }
                was_one
            });
            self.mapped -= usize::from(had_one == Some(true));
        }
    }

    /// 任一页仍被映射？O(1)。
    pub fn any_mapped(&self) -> bool {
        self.mapped > 0
    }

    /// 对象销毁回收判：归还 mapcnt == 0 的已提交页；仍被映射的页不还。
    /// 调用方对每个 PA 先过 [`PageRefs::release`] 再决定是否还帧。
    pub fn droppable_pages(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.tree
            .iter()
            .filter(|(_, s)| s.pfn != 0 && s.mapcnt == 0)
            .map(|(page, s)| (page, s.pfn as usize * PAGE_SIZE))
    }

    // ---- 观测面 ----

    /// 一页的账（未占位的页 = 全零视图）。
    pub fn page_view(&self, page_idx: usize) -> PageView {
        let s = self.tree.get(page_idx);
        PageView { pa: s.pa(), mapcnt: s.mapcnt, wmapcnt: s.wmapcnt, clean: s.flags & CLEAN != 0 }
    }

    /// 在册页数。
    pub fn committed_count(&self) -> usize {
        self.committed
    }

    /// 有映射的页数。
    pub fn mapped_count(&self) -> usize {
        self.mapped
    }

    /// 基数树节点统计。
    pub fn stats(&self) -> TreeStats {
        self.tree.stats()
    }

    /// 基数树当前层数（0 = 没有任何页槽在册）。
    pub fn tree_height(&self) -> u8 {
        self.tree.height()
    }

    /// 页账元数据占用的堆字节数（不含账头）。
    pub fn metadata_bytes(&self) -> usize {
        self.tree.bytes()
    }

    // ---- 净/脏两臂 ----

    /// 标净：调用方确认区间内已提交页的内容相对后备可再生。整段先验
    /// 「界内 ∧ 无可写映射」再动；未提交页跳过。零分配。
    pub fn mark_clean(&mut self, offset: usize, len: usize) -> Result<(), VmoError> {
        if self.is_mmio() {
            return Err(VmoError::NotSupported);
        }
        check_bounds(self.size, offset, len)?;
        let (first, last) = (offset / PAGE_SIZE, (offset + len) / PAGE_SIZE);
        if last > first
            && self.tree.range(first, last - 1).any(|(_, s)| s.pfn != 0 && s.wmapcnt > 0)
        {
            return Err(VmoError::Mapped);
        }
        for page in first..last {
            self.tree.update(page, |s| {
                if s.pfn != 0 {
                    s.flags |= CLEAN;
                }
            });
        }
        Ok(())
    }

    /// 标脏：内核直写或写时复制之后调用。未提交页跳过。零分配。
    pub fn mark_dirty(&mut self, offset: usize, len: usize) -> Result<(), VmoError> {
        if self.is_mmio() {
            return Err(VmoError::NotSupported);
        }
        check_bounds(self.size, offset, len)?;
        let (first, last) = (offset / PAGE_SIZE, (offset + len) / PAGE_SIZE);
        for page in first..last {
            self.tree.update(page, |s| s.flags &= !CLEAN);
        }
        Ok(())
    }

    // ---- DISCARDABLE ----

    /// 锁计数（规格 `lock_count: u32`）：大于零即有人在依赖这份内容。
    pub fn lock_count(&self) -> u32 {
        self.lock_count
    }

    /// 当前是否「可丢弃」：非丢弃型恒否；锁着且有在册页即否（Zircon：空的
    /// 丢弃型 VMO 恒算可丢弃）。
    pub fn is_discardable(&self) -> bool {
        self.discardable && (self.lock_count == 0 || self.committed == 0)
    }

    /// 是否丢弃型对象。
    pub fn is_discardable_vmo(&self) -> bool {
        self.discardable
    }

    /// 取锁：锁计数 +1（可嵌套）。取上之后，上次解锁以来丢过页则报
    /// [`LockError::Discarded`]（锁照样取上，标志即清）——调用方据此重建内容。
    pub fn lock(&mut self) -> Result<(), LockError> {
        if !self.discardable {
            return Err(LockError::NotDiscardable);
        }
        self.lock_count = self.lock_count.saturating_add(1);
        if core::mem::take(&mut self.discarded_since_unlock) {
            Err(LockError::Discarded)
        } else {
            Ok(())
        }
    }

    /// 解锁：锁计数 −1，减到 0 即重新可丢弃。没锁可解 →
    /// [`LockError::BadState`]。
    pub fn unlock(&mut self) -> Result<(), LockError> {
        if !self.discardable {
            return Err(LockError::NotDiscardable);
        }
        if self.lock_count == 0 {
            return Err(LockError::BadState);
        }
        self.lock_count -= 1;
        self.discarded_since_unlock = false;
        Ok(())
    }

    /// 逐出资格判：可丢弃 ∧ 在册 ∧ 干净 ∧ 无映射 → 返回该页 PA。零分配。
    pub fn evict_check(&self, page_idx: usize) -> Result<usize, EvictError> {
        if !self.discardable {
            return Err(EvictError::NotDiscardable);
        }
        if self.lock_count > 0 && self.committed > 0 {
            return Err(EvictError::Locked);
        }
        let slot = self.tree.get(page_idx);
        if slot.pfn == 0 {
            return Err(EvictError::NotCommitted);
        }
        if slot.flags & CLEAN == 0 {
            return Err(EvictError::Dirty);
        }
        if slot.mapcnt != 0 {
            return Err(EvictError::Mapped);
        }
        Ok(slot.pfn as usize * PAGE_SIZE)
    }

    /// 逐出落账（kernel 臂还帧前调用；前置：[`evict_check`](Self::evict_check)
    /// 通过）：页离册、「上次解锁后丢过页」置位，返回 PA。零分配。
    pub fn mark_evicted(&mut self, page_idx: usize) -> Option<usize> {
        debug_assert!(self.evict_check(page_idx).is_ok(), "evict without eligibility");
        let pa = self.mark_decommitted(page_idx)?;
        self.discarded_since_unlock = true;
        Some(pa)
    }

    /// 当前全部可逐页 `(页号, PA)`，升序。对象不可丢弃时为空。
    pub fn evictable_pages(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let open = self.is_discardable();
        self.tree
            .iter()
            .filter(move |(_, s)| open && s.pfn != 0 && s.mapcnt == 0 && s.flags & CLEAN != 0)
            .map(|(page, s)| (page, s.pfn as usize * PAGE_SIZE))
    }
}

impl crate::PageSource for RadixPageLedger {
    fn size(&self) -> usize {
        self.size
    }

    fn is_mmio(&self) -> bool {
        self.is_mmio()
    }

    fn ensure_committed(&self, offset: usize, len: usize) -> Result<(), VmoError> {
        self.ensure_committed(offset, len)
    }

    fn page_span(&self, pos: usize, remaining: usize) -> (usize, usize, usize) {
        self.page_span(pos, remaining)
    }
}

/// 帧引用表的放引结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Release {
    /// 末次引用：帧该还给伙伴分配器。
    Last,
    /// 还有 `n` 个持有者。
    Shared(u32),
    /// 表里没有这一帧（从未登记，或早已放尽）。本表不替调用方把它判成
    /// 「末次」——那会把别人的帧还掉。
    Unknown,
}

/// 引用 +1 被拒的原因。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefError {
    /// 引用数已到 [`REFS_MAX`]：不再接受分享，调用方改走深拷贝。
    Saturated,
    /// 表要长而内存不够。
    NoMem,
}

/// 引用数上限：规格 `FrameRefTable` 的 15 位共享计数域。到顶后不再接受
/// 分享（永不回绕）。
pub const REFS_MAX: u32 = 0x7FFF;

/// 帧引用表的查询面：规格 `FrameRefTable`（逐帧 2 字节）的纯面投影。内核的
/// 稠密逐帧表与纯面的稀疏表 [`PageRefs`] 都实现它；CoW 判定只认这张面，
/// 不关心计数存在哪。
pub trait FrameRefs {
    /// 引用数（未登记 → 0）。
    fn get(&self, pfn: usize) -> u32;

    /// 是否被多于一个持有者分享。
    fn is_shared(&self, pfn: usize) -> bool {
        self.get(pfn) > 1
    }

    /// 引用 +1，返回新计数。已到上限 → [`RefError::Saturated`]。
    fn retain(&mut self, pfn: usize) -> Result<u32, RefError>;

    /// 引用 −1。到 0 的那一笔即 [`Release::Last`]。
    fn release(&mut self, pfn: usize) -> Release;
}

/// 物理帧引用计数表：PFN → 引用数。稀疏，正比于被引用的帧。
pub struct PageRefs {
    tree: Radix<u32>,
}

impl Default for PageRefs {
    fn default() -> Self {
        Self::new()
    }
}

impl PageRefs {
    /// 空表。
    pub const fn new() -> Self {
        Self { tree: Radix::new() }
    }

    /// 在册帧数（引用数非零的帧）。
    pub fn frames(&self) -> usize {
        self.tree.len()
    }

    /// 全部在册帧 `(PFN, 引用数)`，升序。
    pub fn iter(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        self.tree.iter().map(|(pfn, c)| (pfn, *c))
    }

    /// 表元数据占用的堆字节数。
    pub fn metadata_bytes(&self) -> usize {
        self.tree.bytes()
    }
}

impl FrameRefs for PageRefs {
    fn get(&self, pfn: usize) -> u32 {
        self.tree.get(pfn)
    }

    /// 帧首次登记要长叶——[`RefError::NoMem`]，失败零副作用。
    fn retain(&mut self, pfn: usize) -> Result<u32, RefError> {
        let cur = self.tree.get(pfn);
        if cur >= REFS_MAX {
            return Err(RefError::Saturated);
        }
        let now = cur + 1;
        if self.tree.update(pfn, |c| *c = now).is_none() {
            self.tree.set(pfn, now).map_err(|_| RefError::NoMem)?;
        }
        Ok(now)
    }

    fn release(&mut self, pfn: usize) -> Release {
        let mut now = 0u32;
        let was = self.tree.update(pfn, |c| {
            let old = *c;
            now = old - 1;
            *c = now;
            old
        });
        match was {
            Some(1) => Release::Last,
            Some(_) => Release::Shared(now),
            None => Release::Unknown,
        }
    }
}

/// 映射权限判定：要带写权限映射的页若仍被分享，只许只读——写缺页时再走
/// [`write_plan`] / [`cow_break`]。与 [`cow_snapshot`] 的前置（可写映射着的页
/// 不许分享）合起来，保住一条分享律：**被分享的页身上没有可写映射**。
pub fn map_may_write(refs: &impl FrameRefs, pa: Option<usize>, want_write: bool) -> bool {
    match pa {
        Some(pa) => want_write && !refs.is_shared(pa >> PAGE_SHIFT),
        None => want_write,
    }
}

/// 写路判定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WritePlan {
    /// 页不在册：先走供给。
    Absent,
    /// 独占页：原地写。
    InPlace(usize),
    /// 被分享的页：先复制出私页（[`cow_break`]），再写。
    Copy(usize),
}

/// 判第 `page_idx` 页的写路。规格 §五的判据逐条对应：引用数 > 1 才拷贝，
/// == 1（对端已先分裂或释放）原地升写免拷贝。
pub fn write_plan(led: &RadixPageLedger, refs: &impl FrameRefs, page_idx: usize) -> WritePlan {
    match led.page_pa(page_idx) {
        None => WritePlan::Absent,
        Some(pa) if refs.is_shared(pa >> PAGE_SHIFT) => WritePlan::Copy(pa),
        Some(pa) => WritePlan::InPlace(pa),
    }
}

/// 闭区间里在册（已提交）的页 `(页号, 账)`，升序。
fn present_slots(tree: &Radix<PageSlot>, first: usize, last: usize) -> impl Iterator<Item = (usize, PageSlot)> + '_ {
    tree.range(first, last).filter(|(_, s)| s.pfn != 0).map(|(idx, s)| (idx, *s))
}

/// 建快照子账（规格 `vmo_create_child` 的 `VMO_CHILD_COW`）：子账第 `i` 页 =
/// 源账 `offset + i` 页，在册页共用帧（引用 +1），未提交页留空。源账与引用表
/// 在可失败的一步（给子账备叶）之后才动。前置：源页无可写映射（规格里那一步
/// 是内核把可写 PTE 降只读，这里要求调用方先撤可写登记）、帧已登记、引用数
/// 未到上限。子账不是丢弃型。
pub fn cow_snapshot(
    src: &RadixPageLedger,
    refs: &mut impl FrameRefs,
    offset: usize,
    len: usize,
) -> Result<RadixPageLedger, CowError> {
    if src.is_mmio() || src.pinned {
        return Err(CowError::NotSupported);
    }
    if offset % PAGE_SIZE != 0 || len % PAGE_SIZE != 0 {
        return Err(CowError::Unaligned);
    }
    check_bounds(src.size, offset, len).map_err(|_| CowError::OutOfRange)?;
    let pages = offset / PAGE_SIZE..(offset + len) / PAGE_SIZE;
    if pages.is_empty() {
        return Err(CowError::OutOfRange);
    }
    // 先查后动：可写映射着的页不许分享；帧须已登记（之后的 retain 才不分配）
    // 且引用数未到上限。
    for (_, slot) in src.tree.range(pages.start, pages.end - 1) {
        if slot.pfn == 0 {
            continue;
        }
        if slot.wmapcnt > 0 {
            return Err(CowError::Mapped);
        }
        match refs.get(slot.pfn as usize) {
            0 => return Err(CowError::Unregistered),
            n if n >= REFS_MAX => return Err(CowError::Saturated),
            _ => {},
        }
    }
    let mut child = RadixPageLedger::new_anon(len).map_err(|_| CowError::NoMem)?;
    let last = pages.end - 1;
    for (idx, _) in present_slots(&src.tree, pages.start, last) {
        child.tree.reserve_one(idx - pages.start).map_err(|_| CowError::NoMem)?;
    }
    // 落账：不再分配、不再被拒。
    for (idx, slot) in present_slots(&src.tree, pages.start, last) {
        let kept = refs.retain(slot.pfn as usize);
        debug_assert!(kept.is_ok(), "pre-checked: registered and below the cap");
        let mut placed = false;
        child.tree.update(idx - pages.start, |s| {
            *s = PageSlot { pfn: slot.pfn, mapcnt: 0, wmapcnt: 0, flags: slot.flags };
            placed = true;
        });
        debug_assert!(placed, "child leaf reserved above");
        child.committed += 1;
    }
    Ok(child)
}

/// 写时复制断开：把第 `page_idx` 页换成调用方刚备好的私页 `new_pa`，旧帧
/// 引用 −1。可失败的一步（新帧登记）在最前——失败则账与表一字未动，调用
/// 方把新帧还回去即可。换帧后仍指着旧帧的映射须由调用方重装。
/// 返回旧帧 PA（仍有别人持有，不还）。
pub fn cow_break(
    led: &mut RadixPageLedger,
    refs: &mut impl FrameRefs,
    page_idx: usize,
    new_pa: usize,
) -> Result<usize, CowError> {
    let old_pa = led.page_pa(page_idx).ok_or(CowError::NotCommitted)?;
    let (old_pfn, new_pfn) = (old_pa >> PAGE_SHIFT, new_pa >> PAGE_SHIFT);
    if new_pfn == 0 || new_pfn >= PFN_LIMIT || new_pfn == old_pfn {
        return Err(CowError::OutOfRange);
    }
    if refs.get(old_pfn) < 2 {
        return Err(CowError::NotShared);
    }
    refs.retain(new_pfn).map_err(|e| match e {
        RefError::NoMem => CowError::NoMem,
        RefError::Saturated => CowError::Saturated,
    })?;
    let mut rewire = false;
    led.tree.update(page_idx, |s| {
        s.pfn = new_pfn as u32;
        s.flags = 0;
        rewire = true;
    });
    debug_assert!(rewire, "a committed page occupies its leaf");
    match refs.release(old_pfn) {
        r @ Release::Last => {
            debug_assert!(false, "a shared frame cannot hit its last reference here: {r:?}");
        },
        _ => {},
    }
    Ok(old_pa)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 钳位不得在 `mapcnt` 跨 256 时回绕：257 条映射里 1 条可写，解掉一条只读
    /// 映射后 `mapcnt == 256`（`as u8` = 0），可写映射计数必须原样保住。
    /// 随机对拍 20k 步撞不进这个点，钉它要靠定向用例。
    #[test]
    fn untrack_map_clamp_compares_wide() {
        let mut led = RadixPageLedger::new_anon(PAGE_SIZE).unwrap();
        for _ in 0..256 {
            led.track_map(0, PAGE_SIZE, false).unwrap();
        }
        led.track_map(0, PAGE_SIZE, true).unwrap();
        let v = led.page_view(0);
        assert_eq!((v.mapcnt, v.wmapcnt), (257, 1));

        led.untrack_map(0, PAGE_SIZE, false);
        let v = led.page_view(0);
        assert_eq!((v.mapcnt, v.wmapcnt), (256, 1), "wmapcnt must survive the u8 wrap of mapcnt");
    }

    /// 钳位的本职：登记与撤销的 `writable` 不一致时，可写计数不得高于映射计数。
    #[test]
    fn untrack_map_clamps_inconsistent_writable() {
        let mut led = RadixPageLedger::new_anon(PAGE_SIZE).unwrap();
        led.track_map(0, PAGE_SIZE, true).unwrap();
        led.track_map(0, PAGE_SIZE, true).unwrap();
        // 登记了两条可写，却按只读撤一条：wmapcnt 钳到 mapcnt。
        led.untrack_map(0, PAGE_SIZE, false);
        let v = led.page_view(0);
        assert_eq!((v.mapcnt, v.wmapcnt), (1, 1));
    }

    /// `PageRefs::release` 的三态：末次、尚有持有者、从未登记；放尽归零后
    /// 树上一个节点不剩。
    #[test]
    fn page_refs_release_three_way() {
        let mut refs = PageRefs::new();
        assert_eq!(refs.release(7), Release::Unknown, "never registered");
        assert_eq!(refs.retain(7), Ok(1));
        assert_eq!(refs.retain(7), Ok(2));
        assert_eq!(refs.release(7), Release::Shared(1));
        assert_eq!(refs.release(7), Release::Last);
        assert_eq!((refs.frames(), refs.get(7), refs.metadata_bytes()), (0, 0, 0));
    }

    /// An empty range covers no page and must always succeed: an unaligned
    /// `offset` landing on a hole (uncommitted page, or past the end of the
    /// object) must not be mistaken for a one-page request.
    #[test]
    fn ensure_committed_empty_range_on_unaligned_hole() {
        let mut led = RadixPageLedger::new_anon(4 * PAGE_SIZE).unwrap();
        led.reserve(0, PAGE_SIZE).unwrap();
        led.mark_committed(0, Some(PAGE_SIZE)).unwrap();
        // Page 0 is committed; page 1 is a hole.
        assert!(led.ensure_committed(PAGE_SIZE / 2, 0).is_ok(), "committed page");
        assert!(led.ensure_committed(PAGE_SIZE + PAGE_SIZE / 2, 0).is_ok(), "unaligned hole");
        assert!(led.ensure_committed(3 * PAGE_SIZE + 1, 0).is_ok(), "last page, uncommitted");
        assert!(led.ensure_committed(4 * PAGE_SIZE + 123, 0).is_ok(), "past the end");
        // Sanity: a non-empty range over the same hole is still rejected.
        assert!(matches!(
            led.ensure_committed(PAGE_SIZE + PAGE_SIZE / 2, 1),
            Err(VmoError::NotCommitted)
        ));
        assert!(led.ensure_committed(0, PAGE_SIZE).is_ok());

        // MMIO: the same rule holds past the end of the window.
        let mmio = RadixPageLedger::new_mmio(0x1000_0000, PAGE_SIZE).unwrap();
        assert!(mmio.ensure_committed(PAGE_SIZE + 1, 0).is_ok(), "past the MMIO window");
        assert!(matches!(
            mmio.ensure_committed(PAGE_SIZE + 1, 1),
            Err(VmoError::NotCommitted)
        ));
    }
}
