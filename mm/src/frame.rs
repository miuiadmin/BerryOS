//! 内核侧**页帧分配器**：在 [`BuddyAllocator`] 之上包一层绝对页帧号（PFN）语义 +
//! 平台 RAM 几何，提供 `alloc/free` 整页接口。
//!
//! buddy 核心操作「区域内下标」；本层把下标翻译成全系统 PFN（`base_pfn + 下标`）。
//! V-1b 起构造口径 = **全窗** `[base_pa, top_pa)`（不再只管 kernel_end 之上），
//! 占用区经 [`FrameAllocator::reserve`] 显式剔除——QEMU 路与 EFI memmap 路统一
//! 到同一形态（等价性对拍见 buddy 测试 `reserve_prefix_equivalence_*`）。
//!
//! 仍不含全局状态：后备切片由调用方（内核 `mm` 模块）借入的静态 BSS 数组提供。

use crate::buddy::{AllocError, BuddyAllocator, MAX_ORDER};
use crate::va::PAGE_SHIFT;

/// 页帧分配器。
pub struct FrameAllocator<'a> {
    /// 可分配区间的起始 PFN（= `base_pa >> PAGE_SHIFT`；V-1b 起通常 = RAM 首页）。
    base_pfn: usize,
    /// 可分配页数。
    npages: usize,
    buddy: BuddyAllocator<'a>,
}

/// 区间 `[pa, pa+len)` 与帧窗 `[base_pa, top_pa)` 的交（纯投影，host 钉板）。
///
/// 三律单源（[`FrameAllocator::reserve`]/[`FrameAllocator::release`] 共用）：
/// - **saturating 防回卷**：`pa + len` 溢出饱和，敌意巨长不得回卷成巨窗；
/// - **双侧 clamp**：`lo = max(pa, base)`、`hi = min(end, top)`——越窗腿
///   截断到窗内；
/// - **页取整宁多勿少**：首 PFN 向下取整（floor——含 lo 的整页保留）、
///   末 PFN 向上取整（ceil——含 hi 残尾的整页保留）。漏保护半页 =
///   数据腐化，多保护邻页只是浪费。
///
/// 零交（区间在窗外 / 恰触窗缘）→ `None`（调用方返 0 页不动 buddy）。
/// 返回**绝对 PFN** 半开区间 `[first, last)`（调用方再平移到区域内下标）。
pub fn clip_to_window(
    pa: usize,
    len: usize,
    base_pa: usize,
    top_pa: usize,
) -> Option<(usize, usize)> {
    // checked：敌意/畸形区间不得回卷成巨窗。
    let end = pa.saturating_add(len);
    let lo = pa.max(base_pa);
    let hi = end.min(top_pa);
    if lo >= hi {
        return None;
    }
    // 先取商，再按余数补 1；直接给 hi 加页掩码会在 usize 顶界溢出。
    let first = lo >> PAGE_SHIFT;
    let last = (hi >> PAGE_SHIFT) + usize::from((hi & PAGE_SHIFT_MASK) != 0);
    Some((first, last))
}

impl<'a> FrameAllocator<'a> {
    /// 构造并把 `[base_pa, top_pa)` **整窗**初始化为空闲（构造后立即用
    /// [`reserve`](Self::reserve) 剔除占用区——先构造后 reserve，不预留）。
    ///
    /// `base_pa` / `top_pa` 必须 4KiB 对齐；后备切片长度须 `>= npages`
    ///（free/order）/ `>= (MAX_ORDER+1) × ceil(npages/64)`（bmaps）/
    /// `>= (MAX_ORDER+1) × ceil(ceil(npages/64)/64)`（sums）——K-1 起位图
    /// 索引后备（几何语义见 `BuddyAllocator` 字段注释）。
    pub fn new(
        base_pa: usize,
        top_pa: usize,
        free: &'a mut [bool],
        order: &'a mut [u8],
        bmaps: &'a mut [u64],
        sums: &'a mut [u64],
    ) -> Self {
        assert!(
            base_pa & (1usize << PAGE_SHIFT) - 1 == 0,
            "base_pa 必须 4KiB 对齐"
        );
        assert!(top_pa >= base_pa, "top_pa < base_pa");
        let base_pfn = base_pa >> PAGE_SHIFT;
        let top_pfn = top_pa >> PAGE_SHIFT;
        let npages = top_pfn - base_pfn;
        assert!(
            free.len() >= npages && order.len() >= npages,
            "后备切片装不下 npages={npages}"
        );
        let buddy = BuddyAllocator::new(&mut free[..npages], &mut order[..npages], bmaps, sums);
        Self {
            base_pfn,
            npages,
            buddy,
        }
    }

    /// Boot 期保留物理区间 `[pa, pa+len)`：与窗口相交部分整页剔除（V-1b）。
    ///
    /// - 区间越窗口顶/底自动截断（`[max(pa,base), min(pa+len, top))`）；
    /// - 非整页尾向上取整（保留宁多勿少——漏保护半页 = 数据腐化）；
    /// - 返回**实际保留页数**（用于 `MMAP ok` 标记的累计）。
    ///
    /// 契约同 [`BuddyAllocator::reserve_range`]：boot 单线程、构造后立即调用。
    pub fn reserve(&mut self, pa: usize, len: usize) -> usize {
        let base = self.base_pfn << PAGE_SHIFT;
        let top = (self.base_pfn + self.npages) << PAGE_SHIFT;
        // 三律（saturating 防回卷/双侧 clamp/页取整宁多勿少）单源
        // clip_to_window（host 钉板）。
        let Some((first, last)) = clip_to_window(pa, len, base, top) else {
            return 0;
        };
        let n = last - first;
        self.buddy.reserve_range(first - self.base_pfn, last - self.base_pfn);
        n
    }

    /// Boot 期回收保留区间 `[pa, pa+len)`（A1-3b，[`reserve`] 的逆）：
    /// 与窗口相交部分中**此前由 reserve 剔除的页**归还空闲池——普通
    /// 已分配/已空闲页跳过（幂等）。返回**实际归还页数**。
    ///
    /// 契约：boot 单线程；区间归属由调用方保证（误回收他源保留区 =
    /// 内存腐化）。典型用例：handoff v1 init 段页在 VMO 拼装完成后
    /// 归还——段内容双份（EfiLoaderData 段 + VMO 页）的地形死结出口。
    pub fn release(&mut self, pa: usize, len: usize) -> usize {
        let base = self.base_pfn << PAGE_SHIFT;
        let top = (self.base_pfn + self.npages) << PAGE_SHIFT;
        // 三律同 reserve 单源 clip_to_window（host 钉板）。
        let Some((first, last)) = clip_to_window(pa, len, base, top) else {
            return 0;
        };
        self.buddy
            .release_range(first - self.base_pfn, last - self.base_pfn)
    }

    /// 分配一页，返回其 PFN。
    pub fn alloc(&mut self) -> Result<usize, AllocError> {
        self.buddy.alloc().map(|i| self.base_pfn + i)
    }

    /// 分配 `2^order` 页的连续块，返回其头页 PFN。
    pub fn alloc_order(&mut self, order: usize) -> Result<usize, AllocError> {
        self.buddy
            .alloc_order(order)
            .map(|i| self.base_pfn + i)
    }

    /// 释放头页 `pfn`、阶 `order` 的块。
    pub fn free(&mut self, pfn: usize, order: usize) -> Result<(), AllocError> {
        if pfn < self.base_pfn || pfn >= self.base_pfn + self.npages {
            return Err(AllocError::OutOfRange);
        }
        self.buddy.free(pfn - self.base_pfn, order)
    }

    /// 可分配页数。
    pub fn npages(&self) -> usize {
        self.npages
    }

    /// 已分配页总数（透传 [`BuddyAllocator::allocated_pages`]——B-0 泄漏
    /// 金丝雀的对账口径：churn 前后必须相等，确定性严格断言；D24 起 O(1)
    /// 水位读，口径由 buddy 对拍测试钉板）。
    pub fn allocated_pages(&self) -> usize {
        self.buddy.allocated_pages()
    }

    /// 保留页总数（透传 [`BuddyAllocator::reserved_pages`]——遥测 memstat 的
    /// reserved 真源水位：reserve 实标页 +1 / release 实还页 −1 的对称账，
    /// 与 [`FrameAllocator::allocated_pages`] 两口径正交，buddy 对拍测试钉板）。
    /// 注意 [`FrameAllocator::reserve`] 返回值口径不变（窗口裁剪页数——MMAP
    /// 记账面零改）；水位只认实标单元，交叠腿上两者可差。
    pub fn reserved_pages(&self) -> usize {
        self.buddy.reserved_pages()
    }
}

/// 页大小掩码（`PAGE_SIZE - 1`）——ceil 除法用。
const PAGE_SHIFT_MASK: usize = (1usize << PAGE_SHIFT) - 1;

/// 向上对齐到 8 字节（`u64` 位图字的基址要求）。
const fn align8(v: usize) -> usize {
    (v + 7) & !7
}

/// buddy 后备在一块字节池里的线性布局（纯几何，host 钉板）。
///
/// 四段后备首尾相接 `[free | order | bmaps | sums]`，各段基址向上对齐到 8 字节；
/// 段长与 [`FrameAllocator::new`] 断言的三条下限**逐项相等**（不多占一字节）。
/// 调用方给一块至少 `len` 字节的池，经 [`carve_backing`] 取四段即可构造帧分配器。
///
/// 用途：内核的后备从「按 RAM 上限定容的四片静态数组」改成「一块按上限定容的字节池 +
/// 按本靴实际页数切分」（2026-12-03）——池只有前 `len` 字节在用，其余尾巴整页归还
/// 帧池；小内存机不再为用不到的窗付元数据（1GiB 窗近 1MiB，36MiB 机只需 34KiB）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackingLayout {
    /// 本布局服务的页数。
    pub npages: usize,
    /// `free` 段基址偏移（恒 0），段长 `npages`。
    pub free_off: usize,
    /// `order` 段基址偏移，段长 `npages`。
    pub order_off: usize,
    /// `bmaps` 段基址偏移，段长 `(MAX_ORDER + 1) × bmap_words × 8`。
    pub bmaps_off: usize,
    /// `sums` 段基址偏移，段长 `(MAX_ORDER + 1) × sum_words × 8`。
    pub sums_off: usize,
    /// 在用字节总数（末段尾，已 8 字节对齐）。
    pub len: usize,
}

impl BackingLayout {
    /// 每阶位图字数 = ceil(npages / 64)。
    pub const fn bmap_words(npages: usize) -> usize {
        (npages + 63) / 64
    }

    /// 每阶摘要字数 = ceil(bmap_words / 64)。
    pub const fn sum_words(npages: usize) -> usize {
        (Self::bmap_words(npages) + 63) / 64
    }

    /// `bmaps` 段字节数（全阶位图）。
    pub const fn bmap_bytes(npages: usize) -> usize {
        (MAX_ORDER + 1) * Self::bmap_words(npages) * 8
    }

    /// `sums` 段字节数（全阶摘要）。
    pub const fn sum_bytes(npages: usize) -> usize {
        (MAX_ORDER + 1) * Self::sum_words(npages) * 8
    }

    /// 服务 `npages` 页的布局。
    pub const fn for_pages(npages: usize) -> Self {
        let free_off = 0;
        let order_off = align8(npages);
        let bmaps_off = align8(order_off + npages);
        let sums_off = bmaps_off + Self::bmap_bytes(npages);
        let len = sums_off + Self::sum_bytes(npages);
        Self {
            npages,
            free_off,
            order_off,
            bmaps_off,
            sums_off,
            len,
        }
    }

    /// 在用字节向上对齐到页边界（调用方按此切出可归还整页尾巴的起点）。
    /// `page_size` 须为 2 的幂（如 4096）。
    pub const fn used_bytes_aligned(&self, page_size: usize) -> usize {
        (self.len + page_size - 1) & !(page_size - 1)
    }
}

/// 按布局把一块字节池切成四段后备（裸指针转切片）。
///
/// # Safety
/// - `pool` 非空、8 字节对齐，且 `[pool, pool + lay.len)` 在 `'a` 生存期内可写有效；
/// - `free` 段的现值只能是 0 或 1（`bool` 的合法表示——引用一经建立，整段须持续合法）；
/// - `lay` 须出自 [`BackingLayout::for_pages`]（段界与对齐由它保证）；
/// - 调用后池的 `[0, lay.len)` 在 `'a` 内只经返回的四段访问，不得留有别名指针或引用。
pub unsafe fn carve_backing<'a>(
    pool: *mut u8,
    lay: BackingLayout,
) -> (
    &'a mut [bool],
    &'a mut [u8],
    &'a mut [u64],
    &'a mut [u64],
) {
    let n = lay.npages;
    // SAFETY: 调用方保证——池覆盖 [0, lay.len)、各段偏移 8 字节对齐（基址 8 对齐 ⇒ 段基址
    // 对 u64 对齐）、free 段字节全是合法 bool；各段互不相交，返回后原指针不再使用。
    unsafe {
        (
            core::slice::from_raw_parts_mut(pool.add(lay.free_off).cast::<bool>(), n),
            core::slice::from_raw_parts_mut(pool.add(lay.order_off), n),
            core::slice::from_raw_parts_mut(
                pool.add(lay.bmaps_off).cast::<u64>(),
                (MAX_ORDER + 1) * BackingLayout::bmap_words(n),
            ),
            core::slice::from_raw_parts_mut(
                pool.add(lay.sums_off).cast::<u64>(),
                (MAX_ORDER + 1) * BackingLayout::sum_words(n),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buddy::MAX_ORDER;

    fn backing(n: usize) -> (&'static mut [bool], &'static mut [u8], &'static mut [u64], &'static mut [u64]) {
        let bw = (n + 63) / 64;
        let sw = (bw + 63) / 64;
        (
            Box::leak(vec![false; n].into_boxed_slice()),
            Box::leak(vec![0u8; n].into_boxed_slice()),
            Box::leak(vec![0u64; (MAX_ORDER + 1) * bw].into_boxed_slice()),
            Box::leak(vec![0u64; (MAX_ORDER + 1) * sw].into_boxed_slice()),
        )
    }

    const KIB4: usize = 1 << 12;

    #[test]
    fn reserve_translates_pfn_and_clamps() {
        // 窗 [0x1000_0000, 0x1000_0000 + 64*4K)：保留中段 [base+8K, base+20K+2B)
        // → 页 8..20（尾 2 字节进位占 1 页）= 13 页；越窗腿截断。
        let base = 0x1000_0000;
        let (f, o, bm, sm) = backing(64);
        let mut fa = FrameAllocator::new(base, base + 64 * KIB4, f, o, bm, sm);
        let n = fa.reserve(base + 8 * KIB4, 12 * KIB4 + 2);
        assert_eq!(n, 13);
        // 全窗外保留 = 0 页；半交叠只留窗内部分。
        assert_eq!(fa.reserve(0, base), 0); // [0, base) 全在窗下
        assert_eq!(fa.reserve(base + 60 * KIB4, 1 << 40), 4); // 越顶截到 64
        // 占尽：恰 64-13-4 = 47 页，保留页永不出现。
        let mut got = Vec::new();
        while let Ok(p) = fa.alloc() {
            got.push(p);
        }
        assert_eq!(got.len(), 47);
        for p in got.iter() {
            let idx = p - (base >> 12);
            assert!(idx < 8 || idx >= 21, "保留页 {idx} 被分配");
            assert!(idx < 60, "越顶保留页 {idx} 被分配");
        }
    }

    #[test]
    fn reserve_saturate_no_wraparound() {
        // 敌意巨长：saturating_add 不回卷成巨窗——保留 [base, top) 全窗后 OOM。
        let base = 0x4000_0000;
        let (f, o, bm, sm) = backing(16);
        let mut fa = FrameAllocator::new(base, base + 16 * KIB4, f, o, bm, sm);
        let n = fa.reserve(0, usize::MAX);
        assert_eq!(n, 16);
        assert_eq!(fa.alloc(), Err(AllocError::OutOfMemory));
    }

    #[test]
    fn release_translates_pfn_clamps_and_counts() {
        // reserve 的逆（A1-3b）：保留 [base+8K, +20K) 13 页 → release 同
        // 区间归还恰 13 页、全窗 64 页复可分配；越窗腿截断 + 幂等 0。
        let base = 0x1000_0000;
        let (f, o, bm, sm) = backing(64);
        let mut fa = FrameAllocator::new(base, base + 64 * KIB4, f, o, bm, sm);
        assert_eq!(fa.reserve(base + 8 * KIB4, 12 * KIB4), 12);
        assert_eq!(fa.reserve(base + 20 * KIB4, 2), 1); // 尾 2 字节进位占 1 页
        assert_eq!(fa.release(base + 8 * KIB4, 12 * KIB4 + 2), 13);
        assert_eq!(fa.release(base + 8 * KIB4, 12 * KIB4 + 2), 0, "幂等");
        let mut got = Vec::new();
        while let Ok(p) = fa.alloc() {
            got.push(p);
        }
        assert_eq!(got.len(), 64, "回收后整窗全可分配");
    }

    #[test]
    fn allocated_pages_accounts_and_returns_to_zero() {
        // B-0 泄漏金丝雀口径钉板：按块头 2^order 累计（尾页 TAIL 不重复计）、
        // 保留页恒不计、全释放归零——churn 对账的「相等」有语义。
        let base = 0x8000_0000;
        let (f, o, bm, sm) = backing(64);
        let mut fa = FrameAllocator::new(base, base + 64 * KIB4, f, o, bm, sm);
        assert_eq!(fa.allocated_pages(), 0, "空窗应为 0");
        fa.reserve(base + 4 * KIB4, 2 * KIB4); // 保留 2 页——不计入
        assert_eq!(fa.allocated_pages(), 0, "保留页不计入 allocated");
        let a = fa.alloc().unwrap(); // 1 页
        let b = fa.alloc_order(2).unwrap(); // 4 页连续块
        let c = fa.alloc().unwrap();
        assert_eq!(fa.allocated_pages(), 6, "1 + 4 + 1");
        fa.free(a, 0).unwrap();
        fa.free(b, 2).unwrap();
        fa.free(c, 0).unwrap();
        assert_eq!(fa.allocated_pages(), 0, "全释放归零（泄漏金丝雀判据）");
    }

    #[test]
    fn reserved_pages_symmetric_with_allocated() {
        // allocated 金丝雀测试的对称臂（遥测 reserved 口径）：reserve 实标页
        // 计入、交叠幂等不重计、release 实还页同步递减、allocated 全程零扰
        //（两水位正交）；全回收归零 + 回收后整窗复可分配。
        let base = 0x8000_0000;
        let (f, o, bm, sm) = backing(64);
        let mut fa = FrameAllocator::new(base, base + 64 * KIB4, f, o, bm, sm);
        assert_eq!(fa.reserved_pages(), 0, "空窗应为 0");
        assert_eq!(fa.reserve(base + 4 * KIB4, 2 * KIB4), 2);
        assert_eq!(fa.reserved_pages(), 2);
        // 交叠腿：裁剪窗 2 页但页 5 已 RESERVED → 水位净增恰 1（reserve
        // 返回值仍是裁剪页数——MMAP 记账面，水位只认实标单元）。
        assert_eq!(fa.reserve(base + 5 * KIB4, 2 * KIB4), 2);
        assert_eq!(fa.reserved_pages(), 3, "交叠保留重计 = 幂等面破");
        // 正交律双侧：alloc 动 allocated 不动 reserved。
        assert_eq!(fa.allocated_pages(), 0, "reserve 动 allocated = 口径破");
        let a = fa.alloc().unwrap();
        assert_eq!(fa.allocated_pages(), 1);
        assert_eq!(fa.reserved_pages(), 3, "alloc 动 reserved = 口径破");
        fa.free(a, 0).unwrap();
        // release 只还 RESERVED 单元（{4,5,6} 全还 = 3 页）、水位同步归零、
        // 幂等二连 0。
        assert_eq!(fa.release(base + 4 * KIB4, 3 * KIB4), 3);
        assert_eq!(fa.reserved_pages(), 0, "全回收归零");
        assert_eq!(fa.release(base + 4 * KIB4, 3 * KIB4), 0, "幂等");
        // 回收后整窗复可分配（含曾保留页）。
        let mut got = Vec::new();
        while let Ok(p) = fa.alloc() {
            got.push(p);
        }
        assert_eq!(got.len(), 64);
    }

    // ---- 2026-12-03 动态内存：后备线性布局与切池钉板 ----

    /// 定容锚点（字节）：128MiB 机与 1GiB 窗上限——手算值，改 `MAX_ORDER` 或布局须同步。
    const LEN_128M: usize = 32768 + 32768 + 14 * 512 * 8 + 14 * 8 * 8; // 123776
    const LEN_1G: usize = 262144 * 2 + 14 * 4096 * 8 + 14 * 64 * 8; // 990208

    #[test]
    fn layout_segments_match_frame_allocator_floor() {
        // 段界三律：各段偏移与总长 8 字节对齐；free/order 段长恰 = npages（不多占）；
        // 位图段、摘要段长恰 = FrameAllocator::new 的下限；末段尾即总长。
        for n in [1usize, 7, 8, 9, 64, 65, 9216, 16384, 32768, 131072, 262143, 262144] {
            let lay = BackingLayout::for_pages(n);
            assert_eq!(lay.npages, n);
            for off in [lay.free_off, lay.order_off, lay.bmaps_off, lay.sums_off, lay.len] {
                assert_eq!(off % 8, 0, "n={n}：偏移 {off} 未 8 字节对齐");
            }
            assert_eq!(lay.free_off, 0);
            assert_eq!(lay.order_off, align8(n), "n={n}：order 紧随 free（补齐到 8）");
            assert_eq!(lay.bmaps_off - lay.order_off, align8(n), "n={n}：bmaps 紧随 order（补齐到 8）");
            assert_eq!(lay.sums_off - lay.bmaps_off, BackingLayout::bmap_bytes(n));
            assert_eq!(lay.len - lay.sums_off, BackingLayout::sum_bytes(n));
        }
        // 定容锚点：128MiB 机 120.9KiB（31 页）、1GiB 窗 966.8KiB（242 页）。
        assert_eq!(BackingLayout::for_pages(32768).len, LEN_128M);
        assert_eq!(BackingLayout::for_pages(262144).len, LEN_1G);
        assert_eq!(BackingLayout::for_pages(32768).used_bytes_aligned(KIB4), 31 * KIB4);
        assert_eq!(BackingLayout::for_pages(262144).used_bytes_aligned(KIB4), 242 * KIB4);
        assert_eq!(BackingLayout::for_pages(9216).used_bytes_aligned(KIB4), 9 * KIB4);
    }

    #[test]
    fn layout_small_machine_pays_only_what_it_uses() {
        // 小机不付大窗：36MiB 机的在用字节不到 1GiB 窗定容的 4%；32MiB 机整窗可分配。
        let small = BackingLayout::for_pages(9216).len;
        assert!(small * 25 < LEN_1G, "36MiB 机元数据 {small} 字节偏大");
        assert_eq!(small, 9216 * 2 + 14 * 144 * 8 + 14 * 3 * 8);
        // 页数单调：窗越大在用越多（尾巴归还的算术前提）。
        let mut prev = 0;
        for n in [1usize, 64, 4096, 16384, 32768, 65536, 131072, 262144] {
            let len = BackingLayout::for_pages(n).len;
            assert!(len >= prev, "页数 {n} 的布局比更小窗还短");
            prev = len;
        }
    }

    #[test]
    fn carve_backing_builds_working_allocator_and_leaves_tail_untouched() {
        // 真切池（与内核 init 同一条路径）：池按 1GiB 窗定容、填哨兵，只切前 lay.len 字节；
        // 构造 → 保留/回收 → 全量分配再全释放，尾巴哨兵原样、水位归零。
        const MAXN: usize = 262144;
        const POOL: usize = align8(BackingLayout::for_pages(MAXN).len) / 8 + 8; // u64 字数，留溢出观察位
        for n in [1usize, 7, 1000, 9216, 32768, 262144] {
            let lay = BackingLayout::for_pages(n);
            let mut words = vec![0xAAAA_AAAA_AAAA_AAAAu64; POOL];
            // free 段必须是合法 bool：清掉 [0, bmaps_off) 的哨兵（内核里是开机清零）。
            for w in words.iter_mut().take(lay.bmaps_off / 8) {
                *w = 0;
            }
            let base = words.as_mut_ptr() as *mut u8;
            // SAFETY: 池 8 字节对齐、长 POOL×8 ≥ lay.len；free/order 段已清零；返回的四段是唯一访问者
            // （哨兵核对在 drop(fa) 之后进行，无交叠）。
            let (f, o, bm, sm) = unsafe { carve_backing(base, lay) };
            assert_eq!(f.len(), n);
            assert_eq!(o.len(), n);
            assert_eq!(bm.len(), (MAX_ORDER + 1) * BackingLayout::bmap_words(n));
            assert_eq!(sm.len(), (MAX_ORDER + 1) * BackingLayout::sum_words(n));
            let pa = 0x4000_0000usize;
            let mut fa = FrameAllocator::new(pa, pa + n * KIB4, f, o, bm, sm);
            // 窗 ≥ 3 页时：保留窗尾 3 页、回收其中前 2 页——留末页 1 页保留，其余全可分配。
            let kept = if n >= 3 {
                fa.reserve(pa + (n - 3) * KIB4, 3 * KIB4);
                assert_eq!(fa.release(pa + (n - 3) * KIB4, 2 * KIB4), 2);
                1
            } else {
                0
            };
            let mut got = Vec::new();
            while let Ok(p) = fa.alloc() {
                got.push(p);
            }
            assert_eq!(got.len(), n - kept, "n={n}：可分配页须 = 窗 − 保留页");
            if kept == 1 {
                assert!(got.iter().all(|&p| p != (pa >> 12) + n - 1), "保留页被发出");
            }
            assert_eq!(fa.alloc(), Err(AllocError::OutOfMemory));
            for p in got {
                fa.free(p, 0).unwrap();
            }
            assert_eq!(fa.allocated_pages(), 0, "n={n}：全释放须归零");
            drop(fa);
            // 尾巴原样：切池与分配器都没碰 [lay.len, ..)（lay.len 是 8 的倍数 ⇒ 整字核对）。
            assert!(
                words[lay.len / 8..].iter().all(|&w| w == 0xAAAA_AAAA_AAAA_AAAA),
                "n={n}：池尾被改动"
            );
        }
    }

    // ---- W3-Q42：clip_to_window 三律钉板（reserve/release 区间算术单源）----

    const CB: usize = 0x4000_0000; // 窗基（4KiB 对齐；PFN = 0x40000）
    const CN: usize = 64; // 窗页数
    const CT: usize = CB + CN * KIB4;
    const BP: usize = CB >> 12; // base_pfn——期望值以「BP + 相对页号」表达

    #[test]
    fn clip_interior_full_and_partial_pages() {
        // 窗内整页区间 = 原样直通；两缘残尾各占一页（floor 首 + ceil 末）。
        let (f0, l0) = clip_to_window(CB + 3 * KIB4, 5 * KIB4, CB, CT).unwrap();
        assert_eq!((f0, l0), (BP + 3, BP + 8), "整页区间直通");
        // 首 1 字节残尾（页 2 只含末字节）+ 末 1 字节残尾（页 6 只含首字节）。
        let (f1, l1) = clip_to_window(CB + 3 * KIB4 - 1, 3 * KIB4 + 2, CB, CT).unwrap();
        assert_eq!((f1, l1), (BP + 2, BP + 7), "floor/ceil 宁多勿少");
        // 单字节区间 = 恰 1 页。
        let (f2, l2) = clip_to_window(CB + 9 * KIB4 + 100, 1, CB, CT).unwrap();
        assert_eq!((f2, l2), (BP + 9, BP + 10));
        // 零长 = 零交（空区间 [pa, pa)）。
        assert_eq!(clip_to_window(CB + KIB4, 0, CB, CT), None);
    }

    #[test]
    fn clip_window_edges_and_outside() {
        // 六缘态：恰全窗 / 恰触底 / 恰触顶 / 窗下全外 / 窗上全外 / 跨全窗。
        assert_eq!(
            clip_to_window(CB, CN * KIB4, CB, CT).unwrap(),
            (BP, BP + CN),
            "恰全窗"
        );
        assert_eq!(clip_to_window(0, CB, CB, CT), None, "窗下全外（恰触底缘）");
        assert_eq!(clip_to_window(CT, KIB4, CB, CT), None, "恰触顶缘零交");
        assert_eq!(clip_to_window(CT + KIB4, KIB4, CB, CT), None, "窗上全外");
        assert_eq!(
            clip_to_window(CB - KIB4, 2 * KIB4, CB, CT).unwrap(),
            (BP, BP + 1),
            "跨底缘截到窗内 1 页"
        );
        assert_eq!(
            clip_to_window(CT - KIB4, 3 * KIB4, CB, CT).unwrap(),
            (BP + CN - 1, BP + CN),
            "跨顶缘截到窗内 1 页"
        );
        // len=usize::MAX 全吞：饱和不回卷，clamp 到全窗。
        assert_eq!(
            clip_to_window(0, usize::MAX, CB, CT).unwrap(),
            (BP, BP + CN),
            "敌意巨长 saturating 不回卷"
        );
    }

    #[test]
    fn clip_partial_last_page_at_usize_max() {
        let base = usize::MAX - (4 * KIB4 - 1);
        let first = base >> PAGE_SHIFT;
        let aligned_top = usize::MAX & !PAGE_SHIFT_MASK;
        assert_eq!(
            clip_to_window(base, usize::MAX, base, aligned_top),
            Some((first, first + 3)),
        );
        assert_eq!(
            clip_to_window(base, usize::MAX, base, usize::MAX),
            Some((first, first + 4)),
        );
    }

    #[test]
    fn clip_floor_boundary_not_off_by_one() {
        // 首页取整判据的恰界钉板：lo 恰在页界（floor 无亏）vs 退 1 字节
        //（floor 进位吃进上一页）——「宁多勿少」两侧的精确语义。
        let (f, l) = clip_to_window(CB + 7 * KIB4, KIB4, CB, CT).unwrap();
        assert_eq!((f, l), (BP + 7, BP + 8), "lo 恰页界——floor 不亏不占");
        let (f, l) = clip_to_window(CB + 7 * KIB4 - 1, 2, CB, CT).unwrap();
        assert_eq!((f, l), (BP + 6, BP + 8), "跨页界 2 字节——两侧各吃 1 页");
        // hi 恰页界（ceil 无亏）vs 退 1 字节（ceil 进位吃进该页）。
        let (f, l) = clip_to_window(CB + 7 * KIB4, KIB4 - 1, CB, CT).unwrap();
        assert_eq!((f, l), (BP + 7, BP + 8), "hi 恰页界差 1 字节——ceil 吃满 1 页");
    }

    #[test]
    fn clip_windows_shape_irregular_base() {
        // 非零窗基的 PFN 语义：返回**绝对** PFN（含 base_pfn 平移）——
        // 与 reserve 消费点的平移一致性端到端（对拍既有
        // reserve_translates_pfn_and_clamps 的中段用例）。
        let base = 0x1000_0000; // PFN 0x10000
        let base_pfn = base >> 12;
        let top = base + 64 * KIB4;
        let (f, l) = clip_to_window(base + 8 * KIB4, 12 * KIB4 + 2, base, top).unwrap();
        assert_eq!((f, l), (base_pfn + 8, base_pfn + 21), "中段 13 页（ceil 尾）");
        // FrameAllocator 消费端到端：同区间 reserve 后可分配页 = 64 - 13。
        let (ff, o, bm, sm) = backing(64);
        let mut fa = FrameAllocator::new(base, top, ff, o, bm, sm);
        assert_eq!(fa.reserve(base + 8 * KIB4, 12 * KIB4 + 2), 13);
        let mut got = Vec::new();
        while let Ok(p) = fa.alloc() {
            got.push(p);
        }
        assert_eq!(got.len(), 64 - 13);
        for p in &got {
            let idx = p - base_pfn;
            assert!(idx < 8 || idx >= 21, "保留页 {idx} 被分配");
        }
    }

    #[test]
    fn clip_reserve_release_round_trip_conservation() {
        // pair 往返守恒：任意（含残尾/越窗腿）区间 reserve 后同区间 release，
        // 归还页数 == 首次保留页数，全窗复可分配；再 release 幂等 0。
        let base = 0x2000_0000;
        let top = base + 32 * KIB4;
        for (pa, len) in [
            (base + 5 * KIB4 + 3, 7 * KIB4 - 8), // 残尾两侧
            (base - KIB4, 3 * KIB4),             // 跨底缘
            (top - 2 * KIB4, 9 * KIB4),          // 跨顶缘
            (base, 32 * KIB4),                   // 恰全窗
            (base + 31 * KIB4 + 1, 1),           // 单字节尾页
        ] {
            let (ff, o, bm, sm) = backing(32);
            let mut fa = FrameAllocator::new(base, top, ff, o, bm, sm);
            let n = fa.reserve(pa, len);
            assert!(n >= 1, "({pa:#x},{len:#x}) 应有非零交");
            let r = fa.release(pa, len);
            assert_eq!(r, n, "往返守恒 n={n}");
            assert_eq!(fa.release(pa, len), 0, "幂等");
            let mut got = Vec::new();
            while let Ok(p) = fa.alloc() {
                got.push(p);
            }
            assert_eq!(got.len(), 32, "回收后整窗全可分配");
        }
    }

    // ---- 2026-12-08 Wave 3 巡检补钉板 ----

    // 释放的 PFN 落在帧窗之外（窗下一页、更远、窗顶、更远、usize::MAX）：OutOfRange，
    // 不 panic、不动水位。窗下界那一道若漏，`pfn - base_pfn` 会下溢——开溢出检查的
    // 构建直接 panic，而不是报错。
    #[test]
    fn free_rejects_pfns_outside_the_window_without_panicking() {
        let base = 0x4000_0000;
        let base_pfn = base >> 12;
        let (f, o, bm, sm) = backing(64);
        let mut fa = FrameAllocator::new(base, base + 64 * KIB4, f, o, bm, sm);
        let p = fa.alloc().unwrap();
        assert_eq!(p, base_pfn);
        let outside = [
            base_pfn - 1,
            base_pfn - 5,
            base_pfn + 64,
            base_pfn + 1_000_000,
            usize::MAX,
        ];
        for bad in outside {
            assert_eq!(fa.free(bad, 0), Err(AllocError::OutOfRange), "pfn={bad:#x}");
            assert_eq!(fa.free(bad, 3), Err(AllocError::OutOfRange), "pfn={bad:#x} order=3");
        }
        assert_eq!(fa.allocated_pages(), 1, "被拒的释放不动水位");
        assert_eq!(fa.free(p, 0), Ok(()));
        assert_eq!(fa.allocated_pages(), 0);
        // 窗内但不是单页块头的页（已并回大块的空闲页）：走 buddy 自己的判定
        assert_eq!(fa.free(base_pfn, 1), Err(AllocError::DoubleFree));
    }

    // 构造的前置断言：基址没按 4 KiB 对齐、顶低于基——都要响，不静默取整。
    #[test]
    #[should_panic(expected = "base_pa 必须 4KiB 对齐")]
    fn new_rejects_misaligned_base() {
        let (f, o, bm, sm) = backing(64);
        let _ = FrameAllocator::new(0x4000_0100, 0x4000_0100 + 64 * KIB4, f, o, bm, sm);
    }

    #[test]
    #[should_panic(expected = "top_pa < base_pa")]
    fn new_rejects_top_below_base() {
        let (f, o, bm, sm) = backing(64);
        let _ = FrameAllocator::new(0x4000_0000 + KIB4, 0x4000_0000, f, o, bm, sm);
    }
}
