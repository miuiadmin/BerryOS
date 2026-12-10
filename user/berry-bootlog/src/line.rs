//! 定长行、行环与版式几何（设计稿 design-verbose-plumbing-v2 §3.3「行环与版式」）。
//!
//! [`Line`] 192 B 是契约数：格元 160 字节加宽字位图 3×u64 加长度与级别与属性，
//! `size_of::<Line>()` 编译期钉板。原稿的 `Cell = {cp: u16, wide: bool}` 一行 648 B、
//! 512 行 331 KiB 会与 guifbd 的带缓存抢堆（堆只有 4 MiB）；192 B 行环 512 行约
//! 96 KiB。guifbd 的栈只有 32 KiB，所以行环经 [`Ring::new`] 落堆，`Face` 本体由
//! 调用方 `Box::leak` 常驻。
//!
//! 版式按几何算不按常量：[`Layout::for_screen`] 从屏宽高推列数行数——左上角起
//! (8, 8) 像素，行高 16，列宽 8，右留 8 像素、底留 8 像素。1088×1920 得 134 列
//! × 119 行（设计稿写 136×120 是没扣边距的 w/8 与 h/16）。

use alloc::boxed::Box;
use alloc::vec::Vec;

use crate::level::Level;

/// 一行的字节数（`size_of::<Line>()` 的钉板值）。
pub const LINE_BYTES: usize = 192;
/// 一行最多格数；也是跟随解析硬切处 [`crate::face::CUT`] 的上界（一格一字节）。
pub const MAX_COLS: usize = 160;
/// 行环缺省容量（512 × 192 B ≈ 96 KiB）。
pub const DEFAULT_CAP: usize = 512;
/// 左边距（像素）。
pub const MARGIN_X: u16 = 8;
/// 上边距与下边距（像素）。
pub const MARGIN_Y: u16 = 8;
/// 行高（像素）。
pub const ROW_H: u16 = 16;
/// 列宽（像素）。
pub const COL_W: u16 = 8;

/// 行属性位（[`Line::attrs`]）。
pub mod attrs {
    /// 上接硬切：逻辑行在 [`crate::face::CUT`] 字节处被切开，本行是后续段。
    pub const CONT_CUT: u8 = 1 << 0;
    /// 上接折行：逻辑行超宽，本行是续行（不缩进）。
    pub const CONT_FOLD: u8 = 1 << 1;
}

/// 一行：格元 160 加宽字位图 192 位加长度加级别加属性 = 192 B。
///
/// 格元编码见 [`crate::glyph`]（ASCII 原值；非 ASCII 带表下标；宽字占相邻两格、
/// 两格的宽位都置）。
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct Line {
    cells: [u8; MAX_COLS],
    wide: [u64; 3],
    n: u16,
    level: Level,
    attrs: u8,
}

// repr(C) 下 160 + 24 + 2 + 1 + 1 = 188，按 u64 对齐尾补到 192。
const _: () = assert!(size_of::<Line>() == LINE_BYTES);

impl Line {
    /// 空行（全零格元、级别 Info）。
    pub const fn blank() -> Line {
        Line {
            cells: [0; MAX_COLS],
            wide: [0; 3],
            n: 0,
            level: Level::Info,
            attrs: 0,
        }
    }

    /// 格数（宽字算两格）。
    #[inline]
    pub fn n(&self) -> u16 {
        self.n
    }

    /// 级别。
    #[inline]
    pub fn level(&self) -> Level {
        self.level
    }

    /// 属性位（[`attrs`]）。
    #[inline]
    pub fn attrs(&self) -> u8 {
        self.attrs
    }

    /// 是续行（硬切或折行的后续）。
    #[inline]
    pub fn is_cont(&self) -> bool {
        self.attrs & (attrs::CONT_CUT | attrs::CONT_FOLD) != 0
    }

    /// 格元字节（有效前 `n` 格；调用方按 [`crate::glyph::cell_at`] 解）。
    #[inline]
    pub fn cells(&self) -> &[u8] {
        &self.cells[..self.n as usize]
    }

    /// 宽字位图（bit i = 第 i 格是一个宽字的首格；次字节那格位清）。
    #[inline]
    pub fn wide_bits(&self) -> &[u64; 3] {
        &self.wide
    }

    /// 第 `i` 格是否是宽字的首格。
    #[inline]
    pub fn is_wide(&self, i: usize) -> bool {
        i < MAX_COLS && (self.wide[i >> 6] >> (i & 63)) & 1 != 0
    }

    #[inline]
    fn set_wide(&mut self, i: usize, on: bool) {
        if on {
            self.wide[i >> 6] |= 1u64 << (i & 63);
        } else {
            self.wide[i >> 6] &= !(1u64 << (i & 63));
        }
    }

    /// 追加一格；满了返回 `false` 不写。
    pub(crate) fn push_cell(&mut self, v: u8) -> bool {
        if self.n as usize >= MAX_COLS {
            return false;
        }
        let i = self.n as usize;
        self.cells[i] = v;
        self.set_wide(i, false);
        self.n += 1;
        true
    }

    /// 追加一个宽字（占两格：首字节与次字节各一格）；放不下两格返回 `false`
    /// 不写。宽位只置在首格——次字节那格靠「左邻宽位置」识别，这样相邻两个宽字
    /// 也能各归各（两格都置的话 `左邻是宽` 分不出「半个」与「下一个的头」）。
    pub(crate) fn push_wide(&mut self, hi: u8, lo: u8) -> bool {
        if self.n as usize + 2 > MAX_COLS {
            return false;
        }
        let i = self.n as usize;
        self.cells[i] = hi;
        self.cells[i + 1] = lo;
        self.set_wide(i, true);
        self.set_wide(i + 1, false);
        self.n += 2;
        true
    }

    /// 设级别。
    pub(crate) fn set_level(&mut self, l: Level) {
        self.level = l;
    }

    /// 设属性位。
    pub(crate) fn set_attrs(&mut self, a: u8) {
        self.attrs = a;
    }
}

/// 行环：定长、覆盖最老、只存已渲染的行。可见窗口 = 环尾 [`crate::face::Face::rows`]
/// 行。
pub struct Ring {
    rows: Box<[Line]>,
    head: usize,
    len: usize,
}

impl Ring {
    /// 容量 `cap`（调用方保证非零；`cap` 行在堆上，每行先置空）。
    pub fn new(cap: usize) -> Ring {
        let rows: Vec<Line> = (0..cap).map(|_| Line::blank()).collect();
        Ring {
            rows: rows.into_boxed_slice(),
            head: 0,
            len: 0,
        }
    }

    /// 可失败形：堆不够返回 `None`。调用方是显示服务——它跑在 4 MiB 的静态堆上，
    /// 宽幅帧缓存的带缓存占去大半之后，分配失败在这里只能是降级（不起文字面），
    /// 不能是中止。
    pub fn try_new(cap: usize) -> Option<Ring> {
        let mut rows: Vec<Line> = Vec::new();
        rows.try_reserve_exact(cap).ok()?;
        rows.extend((0..cap).map(|_| Line::blank()));
        Some(Ring {
            rows: rows.into_boxed_slice(),
            head: 0,
            len: 0,
        })
    }

    /// 容量。
    #[inline]
    pub fn cap(&self) -> usize {
        self.rows.len()
    }

    /// 已存行数（≤ 容量）。
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// 空环。
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 满（再推一行就覆盖最老的）。
    #[inline]
    pub fn is_full(&self) -> bool {
        self.len == self.rows.len()
    }

    /// 推一行；环满时覆盖最老的一行并返回 `true`。
    pub fn push(&mut self, l: Line) -> bool {
        let cap = self.rows.len();
        let evicted = self.len == cap;
        if evicted {
            self.head = (self.head + 1) % cap;
        } else {
            self.len += 1;
        }
        self.rows[(self.head + self.len - 1) % cap] = l;
        evicted
    }

    /// 自最老起第 `i` 行（`i < len`；越界取最老或最新，不 panic）。
    pub fn get(&self, i: usize) -> &Line {
        let cap = self.rows.len();
        let i = if self.len == 0 { 0 } else { i.min(self.len - 1) };
        &self.rows[(self.head + i) % cap]
    }

    /// 最新一行。
    pub fn last(&self) -> Option<&Line> {
        if self.len == 0 {
            None
        } else {
            Some(self.get(self.len - 1))
        }
    }

    /// 清空（内容不擦，`len` 归零）。
    pub fn clear(&mut self) {
        self.head = 0;
        self.len = 0;
    }
}

/// 版式：由屏宽高算出的列数、行数与原点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// 屏宽（像素）。
    pub w: u16,
    /// 屏高（像素）。
    pub h: u16,
    /// 列数（已按 [`MAX_COLS`] 封顶）。
    pub cols: u16,
    /// 行数。
    pub rows: u16,
    /// 文字区左上角 x（像素）。
    pub x0: u16,
    /// 文字区左上角 y（像素）。
    pub y0: u16,
}

impl Layout {
    /// 按屏几何算版式：`cols = (w − 16) / 8`、`rows = (h − 16) / 16`，原点 (8, 8)。
    /// 列数封顶 [`MAX_COLS`]（超宽屏折在 160 列）；装不下一格的屏给 0 列或 0 行
    /// （[`crate::face::Face::new`] 拒收）。
    pub fn for_screen(w: u16, h: u16) -> Layout {
        let usable_w = w.saturating_sub(MARGIN_X.saturating_mul(2));
        let usable_h = h.saturating_sub(MARGIN_Y.saturating_mul(2));
        Layout {
            w,
            h,
            cols: (usable_w / COL_W).min(MAX_COLS as u16),
            rows: usable_h / ROW_H,
            x0: MARGIN_X,
            y0: MARGIN_Y,
        }
    }

    /// 由列数行数直接构造（原点仍取边距常量）。
    pub fn from_grid(cols: u16, rows: u16) -> Layout {
        Layout {
            w: cols.saturating_mul(COL_W).saturating_add(MARGIN_X.saturating_mul(2)),
            h: rows.saturating_mul(ROW_H).saturating_add(MARGIN_Y.saturating_mul(2)),
            cols: cols.min(MAX_COLS as u16),
            rows,
            x0: MARGIN_X,
            y0: MARGIN_Y,
        }
    }

    /// 屏幕第 `y` 行的像素矩形 `(x, y, w, h)`。
    pub fn row_rect(&self, y: u16) -> (u16, u16, u16, u16) {
        (
            self.x0,
            self.y0.saturating_add(y.saturating_mul(ROW_H)),
            self.cols.saturating_mul(COL_W),
            ROW_H,
        )
    }

    /// 右对齐 `text_cols` 列文字的起始 x（心跳 `waiting …` 贴末行右端用）。
    pub fn right_align_x(&self, text_cols: u16) -> u16 {
        self.x0.saturating_add(self.cols.saturating_sub(text_cols.min(self.cols)).saturating_mul(COL_W))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 可失败构造：够堆时与 `new` 同形；装不下的容量返回 `None` 而不是中止。
    #[test]
    fn ring_try_new_matches_new_and_falls_back_on_overflow() {
        let a = Ring::try_new(3).unwrap();
        assert_eq!((a.cap(), a.len()), (3, 0));
        assert!(Ring::try_new(usize::MAX).is_none(), "容量溢出须返回 None");
    }

    /// 行环：推、覆盖最老、自最老起读。
    #[test]
    fn ring_push_evicts_oldest() {
        let mut r = Ring::new(3);
        assert!(r.is_empty() && !r.is_full());
        for i in 1..=3 {
            let mut l = Line::blank();
            l.push_cell(i as u8);
            assert!(!r.push(l), "第 {i} 行不该覆盖");
        }
        assert!(r.is_full());
        assert_eq!(r.get(0).cells(), &[1]);
        let mut l = Line::blank();
        l.push_cell(4);
        assert!(r.push(l), "满后推应覆盖最老");
        assert_eq!(r.len(), 3);
        assert_eq!(r.get(0).cells(), &[2]);
        assert_eq!(r.get(2).cells(), &[4]);
        assert_eq!(r.last().unwrap().cells(), &[4]);
        // 越界取两端不 panic。
        assert_eq!(r.get(99).cells(), &[4]);
        r.clear();
        assert!(r.is_empty());
    }

    /// 行：格元追加与宽字两格。
    #[test]
    fn line_cells_and_wide() {
        let mut l = Line::blank();
        assert_eq!((l.n(), l.level(), l.attrs()), (0, Level::Info, 0));
        assert!(l.push_cell(b'A'));
        assert!(l.push_wide(0x85, 0x06));
        assert_eq!(l.n(), 3);
        assert_eq!(l.cells(), &[b'A', 0x85, 0x06]);
        assert!(!l.is_wide(0));
        assert!(l.is_wide(1) && !l.is_wide(2), "宽位只置首格");
        assert!(!l.is_wide(3));
        // 封顶：160 格满后拒收。
        let mut m = Line::blank();
        for _ in 0..MAX_COLS {
            assert!(m.push_cell(b'x'));
        }
        assert!(!m.push_cell(b'y'));
        assert!(!m.push_wide(0x80, 0x01));
        let mut m = Line::blank();
        for _ in 0..MAX_COLS - 1 {
            assert!(m.push_cell(b'x'));
        }
        assert!(!m.push_wide(0x80, 0x01), "只剩一格放不下宽字");
    }

    /// 版式几何：1088×1920 → 134×119；边距 8；封顶 160 列；极小屏给 0。
    #[test]
    fn layout_geometry() {
        let l = Layout::for_screen(1088, 1920);
        assert_eq!((l.cols, l.rows, l.x0, l.y0), (134, 119, 8, 8));
        assert_eq!(l.row_rect(0), (8, 8, 1072, 16));
        assert_eq!(l.row_rect(118), (8, 8 + 118 * 16, 1072, 16));
        assert_eq!(l.right_align_x(16), 8 + (134 - 16) * 8);
        assert_eq!(l.right_align_x(999), 8);
        let l = Layout::for_screen(800, 600);
        assert_eq!((l.cols, l.rows), (98, 36));
        let l = Layout::for_screen(4000, 100);
        assert_eq!(l.cols, 160, "超宽屏封顶 MAX_COLS");
        assert_eq!(l.rows, 5);
        let l = Layout::for_screen(10, 10);
        assert_eq!((l.cols, l.rows), (0, 0));
        let l = Layout::from_grid(10, 3);
        assert_eq!((l.cols, l.rows, l.w, l.h), (10, 3, 96, 64));
    }

    // —— 对拍存活分诊补钉（2026-12-09）：恰等边界，期望值手算 ——

    /// 续行属性位：硬切、折行各算，两个都在也算；别的位不算。
    #[test]
    fn line_is_cont_reads_both_continuation_bits() {
        let mut l = Line::blank();
        assert!(!l.is_cont());
        l.set_attrs(attrs::CONT_FOLD);
        assert!(l.is_cont());
        l.set_attrs(attrs::CONT_CUT);
        assert!(l.is_cont());
        l.set_attrs(attrs::CONT_CUT | attrs::CONT_FOLD);
        assert!(l.is_cont());
        l.set_attrs(!(attrs::CONT_CUT | attrs::CONT_FOLD));
        assert!(!l.is_cont());
    }

    /// 宽字恰好填满最后两格（158 + 2 = 160）放得下；只剩一格才拒收。
    #[test]
    fn wide_glyph_filling_the_last_two_cells_fits() {
        let mut m = Line::blank();
        for _ in 0..MAX_COLS - 2 {
            assert!(m.push_cell(b'x'));
        }
        assert!(m.push_wide(0x80 | 0x05, 0x06));
        assert_eq!(m.n() as usize, MAX_COLS);
        assert_eq!((m.cells()[MAX_COLS - 2], m.cells()[MAX_COLS - 1]), (0x85, 0x06));
        assert!(m.is_wide(MAX_COLS - 2) && !m.is_wide(MAX_COLS - 1));
        assert!(!m.push_cell(b'y'));
    }

    /// 版式换算对越界入参饱和不回卷：8192 列 × 8 = 65536 恰越 u16，4096 行 × 16 同理。
    #[test]
    fn layout_saturates_on_hostile_grid() {
        let l = Layout::from_grid(8192, 4096);
        assert_eq!((l.w, l.h, l.cols, l.rows), (u16::MAX, u16::MAX, MAX_COLS as u16, 4096));
        // 屏幕行矩形：第 4096 行的 y = 8 + 65536 越界，饱和到顶（不回卷成 7）。
        assert_eq!(Layout::for_screen(800, 600).row_rect(4096).1, u16::MAX);
        // 右对齐：原点贴顶再加列宽越界，饱和到顶。
        let hostile = Layout { x0: u16::MAX, cols: 40000, ..Layout::from_grid(1, 1) };
        assert_eq!(hostile.right_align_x(0), u16::MAX);
        assert_eq!(hostile.right_align_x(40000), u16::MAX, "零列宽时原点原样");
    }
}
