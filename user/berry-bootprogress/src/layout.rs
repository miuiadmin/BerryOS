//! 版式单源：[`Layout::for_screen`]（契约 §8）。
//!
//! 公式（整数算术，与内核 `splash.rs` 的 `redraw` 同式，搬进来后两边同源——BerryBoot、guifbd、
//! ktest 形的内核自画都走这一个函数）：
//! - 条宽 `w × 7 ÷ 10`、条高 `clamp(h ÷ 32, 24, 40)`、条左 `(w − 条宽) ÷ 2`、条顶 `h × 2 ÷ 3`；
//! - wordmark 目标宽 `w × 62 ÷ 100`（1bpp 字模不放大：目标宽超过原生 475 px 就按原生画）、
//!   中心在 `h × 38 ÷ 100`；
//! - 百分比字模区在条下方 `h ÷ 60`，取最宽形「100%」的包围盒（每次重画整块清黑再画）。
//!
//! 几何装不下屏（小屏、矮屏）或三块互相压叠时返回 `None`——宁缺勿猜，调用方退今天的画法。
//!
//! 填充宽（千分率 → 像素）与脏区（列区间）也住在这里，都是纯函数、宿主可测：

use crate::paint;
use crate::profile::PERMILLE_MAX;

/// 像素矩形（x、y 为左上角，w、h 为宽高；右下角开区间）。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

impl Rect {
    /// 构造。
    pub const fn new(x: usize, y: usize, w: usize, h: usize) -> Self {
        Self { x, y, w, h }
    }

    /// 右边界（开区间）。
    /// Saturates to `usize::MAX` on overflow.
    #[inline]
    pub const fn right(&self) -> usize {
        self.x.saturating_add(self.w)
    }

    /// 下边界（开区间）。
    /// Saturates to `usize::MAX` on overflow.
    #[inline]
    pub const fn bottom(&self) -> usize {
        self.y.saturating_add(self.h)
    }

    /// 空矩形。
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// 包含像素 (x, y)。
    #[inline]
    pub const fn contains(&self, x: usize, y: usize) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// 与另一矩形的包围盒。
    pub fn union(&self, other: Rect) -> Rect {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return *self;
        }
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let r = self.right().max(other.right());
        let b = self.bottom().max(other.bottom());
        Rect { x, y, w: r - x, h: b - y }
    }

    /// 像素数。
    /// Saturates to `usize::MAX` on overflow.
    #[inline]
    pub const fn area(&self) -> usize {
        self.w.saturating_mul(self.h)
    }

    /// 与另一矩形有重叠像素。
    /// Empty rectangles never overlap.
    pub const fn overlaps(&self, other: Rect) -> bool {
        !self.is_empty()
            && !other.is_empty()
            && self.x < other.right()
            && other.x < self.right()
            && self.y < other.bottom()
            && other.y < self.bottom()
    }
}

/// 一屏的版式。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Layout {
    /// 屏宽（像素）。
    pub width: usize,
    /// 屏高（像素）。
    pub height: usize,
    /// 条左。
    pub bar_x: usize,
    /// 条顶。
    pub bar_y: usize,
    /// 条宽。
    pub bar_w: usize,
    /// 条高。
    pub bar_h: usize,
    /// wordmark 包围盒（与交接帧 `logo_rect` 同义：x、y、w、h 像素）。
    pub wordmark: Rect,
    /// 百分比字模区（最宽形「100%」的包围盒）。
    pub pct: Rect,
}

/// 一条脏区：条的前进列区间与（可选的）字模区。两块分开给，调用方按矩形推扫描输出。
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Dirty {
    /// 条的前进列区间（整条高）。
    pub bar: Option<Rect>,
    /// 百分比字模区（只有百分比变化才有）。
    pub pct: Option<Rect>,
}

impl Dirty {
    /// 没有要重画的块。
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.bar.is_none() && self.pct.is_none()
    }

    /// 两块的包围盒（空则 `None`）。
    pub fn bounding_box(&self) -> Option<Rect> {
        match (self.bar, self.pct) {
            (None, None) => None,
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (Some(a), Some(b)) => Some(a.union(b)),
        }
    }

    /// 逐块访问。
    pub fn for_each(&self, mut f: impl FnMut(Rect)) {
        if let Some(r) = self.bar {
            f(r);
        }
        if let Some(r) = self.pct {
            f(r);
        }
    }

    /// 两块的像素数之和（包围盒之和，不是并集）。
    /// Saturates to `usize::MAX` on overflow.
    pub fn area(&self) -> usize {
        self.bar.map_or(0, |r| r.area()).saturating_add(self.pct.map_or(0, |r| r.area()))
    }
}

impl Layout {
    /// 条宽：`w × 7 ÷ 10`。
    #[inline]
    pub const fn bar_width(screen_w: usize) -> usize {
        screen_w * 7 / 10
    }

    /// 条高：`clamp(h ÷ 32, 24, 40)`。
    #[inline]
    pub const fn bar_height(screen_h: usize) -> usize {
        let h = screen_h / 32;
        if h < 24 {
            24
        } else if h > 40 {
            40
        } else {
            h
        }
    }

    /// wordmark 的像素尺寸：目标宽 `w × 62 ÷ 100`，不放大超过原生（475 × 115）；高按同比例。
    pub const fn wordmark_size(screen_w: usize) -> (usize, usize) {
        const LOGO_W: usize = paint::LOGO_W;
        const LOGO_H: usize = paint::LOGO_H;
        let target = screen_w * 62 / 100;
        let w = if target > LOGO_W { LOGO_W } else { target };
        (w, LOGO_H * w / LOGO_W)
    }

    /// 一屏的版式；装不下或压叠返回 `None`。
    pub fn for_screen(width: usize, height: usize) -> Option<Layout> {
        if width == 0 || height == 0 || width > 1 << 15 || height > 1 << 15 {
            return None;
        }
        let bar_w = Self::bar_width(width);
        let bar_h = Self::bar_height(height);
        let bar_x = (width - bar_w) / 2;
        let bar_y = height * 2 / 3;
        let (logo_w, logo_h) = Self::wordmark_size(width);
        let logo_x = width.saturating_sub(logo_w) / 2;
        // 中心在 h × 38 ÷ 100：中心以上放不下就贴顶（saturating，与内核同式）。
        let logo_y = (height * 38 / 100).saturating_sub(logo_h / 2);
        let pct_y = bar_y.checked_add(bar_h)?.checked_add(height / 60)?;
        let (pct_w, pct_h) = paint::pct_box_size();
        // 字模区比屏宽还宽（极窄屏）：x 落 0，下面「装不下」判据会把它拒掉。
        let pct_x = width.saturating_sub(pct_w) / 2;
        let wordmark = Rect::new(logo_x, logo_y, logo_w, logo_h);
        let pct = Rect::new(pct_x, pct_y, pct_w, pct_h);
        let layout = Layout { width, height, bar_x, bar_y, bar_w, bar_h, wordmark, pct };
        // 全部在屏内、条至少是横放的胶囊、三块互不压叠。
        let bar = layout.bar_rect();
        if bar.right() > width || bar.bottom() > height || pct.right() > width || pct.bottom() > height || wordmark.bottom() > height {
            return None;
        }
        if bar_w < bar_h || bar_h < 2 {
            return None;
        }
        if wordmark.overlaps(bar) || bar.overlaps(pct) || wordmark.overlaps(pct) {
            return None;
        }
        Some(layout)
    }

    /// 条的包围盒。
    #[inline]
    pub const fn bar_rect(&self) -> Rect {
        Rect::new(self.bar_x, self.bar_y, self.bar_w, self.bar_h)
    }

    /// 端头半径：条高的一半（两端圆头的内缩上限）。
    #[inline]
    pub const fn radius(&self) -> usize {
        self.bar_h / 2
    }

    /// 填充宽（像素）：`⌊bar_w × permille ÷ 1000⌋`；1000‰ 恰为条宽。
    #[inline]
    pub fn fill_width(&self, permille: u16) -> usize {
        if permille == 0 {
            0
        } else if permille >= PERMILLE_MAX {
            self.bar_w
        } else {
            self.bar_w * usize::from(permille) / usize::from(PERMILLE_MAX)
        }
    }

    /// 填充右端列（开区间；= bar_x + 填充宽）。
    #[inline]
    pub fn fill_right(&self, permille: u16) -> usize {
        self.bar_x + self.fill_width(permille)
    }

    /// 条从 `prev_fill` 前进到 `new_fill` 要重画的列区间（相对条左，闭开）：
    /// 胶囊期（`prev_fill ≥ bar_h`）是 `[prev_fill − r, new_fill)`——旧右端盖加新前进列；圆点期
    /// （宽小于条高）圆向四面长，只能整颗重画，但至多 `bar_h` 列。
    pub fn delta_columns(&self, prev_fill: usize, new_fill: usize) -> (usize, usize) {
        let lo = if prev_fill >= self.bar_h { prev_fill - self.radius() } else { 0 };
        (lo, new_fill.max(prev_fill))
    }

    /// 条从 `prev_fill` 前进到 `new_fill` 的脏区（屏坐标）。
    pub fn bar_delta_rect(&self, prev_fill: usize, new_fill: usize) -> Rect {
        let (lo, hi) = self.delta_columns(prev_fill, new_fill);
        Rect::new(self.bar_x + lo, self.bar_y, hi - lo, self.bar_h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_numbers_for_the_three_reference_screens() {
        // 1088 × 1920（云桌面生产几何，真实宽度 1088、跨距 4352）。
        let p = Layout::for_screen(1088, 1920).unwrap();
        assert_eq!((p.bar_w, p.bar_h, p.bar_x, p.bar_y), (761, 40, 163, 1280));
        assert_eq!((p.wordmark.x, p.wordmark.y, p.wordmark.w, p.wordmark.h), (307, 672, 474, 115));
        assert_eq!((p.pct.y, p.pct.h), (1352, 69));
        assert_eq!(p.radius(), 20);
        // 800 × 600（GUI8 冒烟拓扑）。
        let g = Layout::for_screen(800, 600).unwrap();
        assert_eq!((g.bar_w, g.bar_h, g.bar_x, g.bar_y), (560, 24, 120, 400));
        assert_eq!((g.wordmark.x, g.wordmark.y, g.wordmark.w, g.wordmark.h), (163, 171, 474, 115));
        assert_eq!((g.pct.y, g.pct.h), (434, 69));
        // 480 × 1000（紧凑竖屏：字模按比例缩）。
        let c = Layout::for_screen(480, 1000).unwrap();
        assert_eq!((c.bar_w, c.bar_h, c.bar_x, c.bar_y), (336, 31, 72, 666));
        assert_eq!((c.wordmark.x, c.wordmark.y, c.wordmark.w, c.wordmark.h), (91, 344, 297, 72));
        assert_eq!((c.pct.y, c.pct.h), (713, 69));
        // 公式逐项复算（防手抄）。
        for (w, h, l) in [(1088, 1920, p), (800, 600, g), (480, 1000, c)] {
            assert_eq!(l.bar_w, w * 7 / 10);
            assert_eq!(l.bar_h, (h / 32).clamp(24, 40));
            assert_eq!(l.bar_x, (w - l.bar_w) / 2);
            assert_eq!(l.bar_y, h * 2 / 3);
            assert_eq!(l.wordmark.w, (w * 62 / 100).min(474));
            assert_eq!(l.wordmark.h, 115 * l.wordmark.w / 474);
            assert_eq!(l.wordmark.x, (w - l.wordmark.w) / 2);
            assert_eq!(l.wordmark.y, h * 38 / 100 - l.wordmark.h / 2);
            assert_eq!(l.pct.y, l.bar_y + l.bar_h + h / 60);
            assert_eq!(l.pct.x, (w - l.pct.w) / 2);
        }
    }

    #[test]
    fn wordmark_is_never_upscaled_and_is_centered() {
        for (w, h) in [(1088, 1920), (800, 600), (480, 1000), (640, 480), (1920, 1080), (3840, 2160)] {
            let l = Layout::for_screen(w, h).unwrap();
            assert!(l.wordmark.w <= 474 && l.wordmark.h <= 115, "{w}x{h}");
            assert_eq!(l.wordmark.w, (w * 62 / 100).min(474));
            // 水平居中（左右边距差不超过 1 px）、垂直中心在 38% 处（±1 px）。
            let left = l.wordmark.x as i64;
            let right = (w - l.wordmark.right()) as i64;
            assert!((left - right).abs() <= 1, "{w}x{h} 左 {left} 右 {right}");
            let cy = l.wordmark.y as i64 + l.wordmark.h as i64 / 2;
            assert!((cy - (h as i64 * 38 / 100)).abs() <= 1, "{w}x{h} 中心 {cy}");
        }
        // 3840 宽：目标 2380 px，仍按原生 475 画。
        assert_eq!(Layout::wordmark_size(3840), (474, 115));
        assert_eq!(Layout::wordmark_size(480), (297, 72));
    }

    #[test]
    fn three_blocks_are_disjoint_and_inside_the_screen() {
        for (w, h) in [(1088, 1920), (800, 600), (480, 1000), (640, 480), (1024, 768), (1920, 1080), (480, 480)] {
            let l = Layout::for_screen(w, h).unwrap_or_else(|| panic!("{w}x{h} 该有版式"));
            let screen = Rect::new(0, 0, w, h);
            let bar = l.bar_rect();
            assert!(bar.right() <= w && bar.bottom() <= h);
            assert!(l.pct.right() <= w && l.pct.bottom() <= h);
            assert!(l.wordmark.right() <= w && l.wordmark.bottom() <= h);
            assert!(screen.contains(bar.x, bar.y) && screen.contains(bar.right() - 1, bar.bottom() - 1));
            assert!(screen.contains(l.pct.x, l.pct.y) && screen.contains(l.pct.right() - 1, l.pct.bottom() - 1));
            assert!(screen.contains(l.wordmark.x, l.wordmark.y) && screen.contains(l.wordmark.right() - 1, l.wordmark.bottom() - 1));
            assert!(!l.wordmark.overlaps(bar) && !bar.overlaps(l.pct) && !l.wordmark.overlaps(l.pct), "{w}x{h}");
            assert!(l.wordmark.bottom() <= bar.y, "字标在条之上");
            assert_eq!(l.pct.y, bar.bottom() + h / 60);
        }
    }

    #[test]
    fn screens_that_cannot_hold_the_layout_are_rejected() {
        assert!(Layout::for_screen(0, 0).is_none());
        assert!(Layout::for_screen(320, 240).is_none(), "矮屏装不下条加字模区");
        assert!(Layout::for_screen(20, 1000).is_none(), "条比屏窄不了");
        assert!(Layout::for_screen(1 << 20, 1 << 20).is_none(), "荒谬尺寸");
        assert!(Layout::for_screen(640, 480).is_some());
        assert!(Layout::for_screen(480, 480).is_some());
    }

    #[test]
    fn fill_width_is_floor_and_ends_exactly_at_bar_w() {
        let l = Layout::for_screen(1088, 1920).unwrap();
        assert_eq!(l.fill_width(0), 0);
        assert_eq!(l.fill_width(1), 0, "1‰ 不足一像素");
        assert_eq!(l.fill_width(2), 1);
        assert_eq!(l.fill_width(500), 380, "⌊761 × 500 ÷ 1000⌋");
        assert_eq!(l.fill_width(999), 760);
        assert_eq!(l.fill_width(1000), 761);
        assert_eq!(l.fill_right(1000), l.bar_x + l.bar_w);
        let mut prev = 0;
        for p in 0..=1000u16 {
            let f = l.fill_width(p);
            assert!(f >= prev, "填充宽单调");
            assert!(f <= l.bar_w);
            prev = f;
        }
    }

    #[test]
    fn delta_columns_follow_prev_minus_r_in_capsule_phase() {
        let l = Layout::for_screen(1088, 1920).unwrap();
        let r = l.radius();
        // 胶囊期：[prev − r, new)。
        assert_eq!(l.delta_columns(40, 50), (40 - r, 50));
        assert_eq!(l.delta_columns(400, 401), (400 - r, 401));
        let rect = l.bar_delta_rect(400, 401);
        assert_eq!(rect, Rect::new(l.bar_x + 400 - r, l.bar_y, r + 1, l.bar_h));
        // 圆点期：整颗（至多 bar_h 列）。
        assert_eq!(l.delta_columns(0, 3), (0, 3));
        assert_eq!(l.delta_columns(39, 41), (0, 41));
        assert_eq!(l.delta_columns(40, 41), (40 - r, 41));
    }

    #[test]
    fn rect_and_dirty_basics() {
        let a = Rect::new(10, 20, 30, 40);
        assert_eq!((a.right(), a.bottom(), a.area()), (40, 60, 1200));
        assert!(a.contains(10, 20) && a.contains(39, 59) && !a.contains(40, 20) && !a.contains(10, 60));
        let b = Rect::new(30, 50, 10, 10);
        assert_eq!(a.union(b), Rect::new(10, 20, 30, 40));
        assert_eq!(b.union(a), Rect::new(10, 20, 30, 40));
        assert_eq!(a.union(Rect::default()), a);
        assert!(a.overlaps(b) && b.overlaps(a));
        assert!(!a.overlaps(Rect::new(40, 20, 5, 5)));
        let d = Dirty { bar: Some(a), pct: Some(Rect::new(0, 100, 10, 69)) };
        assert_eq!(d.bounding_box(), Some(Rect::new(0, 20, 40, 149)));
        assert_eq!(d.area(), 1200 + 690);
        assert!(Dirty::default().is_empty());
        assert_eq!(Dirty::default().bounding_box(), None);
        let mut n = 0;
        d.for_each(|_| n += 1);
        assert_eq!(n, 2);
    }

    /// 半空的矩形（宽或高有一个为 0）是空矩形；贴边不算重叠。
    #[test]
    fn rect_half_empty_and_touching_edges_are_not_overlaps() {
        let a = Rect::new(10, 20, 30, 40); // x 10..40、y 20..60
        // 空：宽或高任一为 0（面积 0）。
        assert!(Rect::new(5, 5, 0, 10).is_empty());
        assert!(Rect::new(5, 5, 10, 0).is_empty());
        assert!(!Rect::new(5, 5, 1, 1).is_empty());
        // 并集：半空的另一块不贡献包围盒。
        assert_eq!(a.union(Rect::new(0, 0, 0, 100)), a);
        assert_eq!(a.union(Rect::new(0, 0, 100, 0)), a);
        // Empty rectangles never overlap, even when geometrically inside the other.
        assert!(!a.overlaps(Rect::new(15, 25, 0, 10)), "zero-width inside a");
        assert!(!a.overlaps(Rect::new(15, 25, 10, 0)), "zero-height inside a");
        assert!(!Rect::new(15, 25, 0, 10).overlaps(a), "zero-width inside a, reversed");
        assert!(!Rect::new(15, 25, 10, 0).overlaps(a), "zero-height inside a, reversed");
        assert!(!Rect::default().overlaps(Rect::default()), "empty vs empty");
        // 贴边不算重叠：左邻（右沿 10 == a.x）、上邻（下沿 20 == a.y）、下邻（上沿 60 == a 下沿）。
        assert!(!a.overlaps(Rect::new(0, 20, 10, 40)), "左邻");
        assert!(!Rect::new(0, 20, 10, 40).overlaps(a), "左邻（对称）");
        assert!(!a.overlaps(Rect::new(10, 0, 30, 20)), "上邻");
        assert!(!a.overlaps(Rect::new(10, 60, 30, 20)), "下邻");
        // 各进 1 像素才是真重叠；自己与自己重叠。
        assert!(a.overlaps(Rect::new(9, 20, 10, 40)));
        assert!(a.overlaps(Rect::new(10, 19, 30, 20)));
        assert!(a.overlaps(Rect::new(10, 59, 30, 20)));
        assert!(a.overlaps(a));
        // 脏区：两块只有其一也算有要重画的。
        assert!(!Dirty { bar: Some(a), pct: None }.is_empty());
        assert!(!Dirty { bar: None, pct: Some(a) }.is_empty());
        assert!(Dirty { bar: None, pct: None }.is_empty());
    }

    /// `Rect::area` and `Dirty::area` saturate on overflow instead of wrapping or panicking.
    #[test]
    fn area_saturates_on_overflow() {
        const MAX: usize = usize::MAX;
        // Below the limit nothing changes.
        assert_eq!(Rect::default().area(), 0);
        assert_eq!(Rect::new(0, 0, MAX / 2, 2).area(), MAX - 1, "largest exact product");
        // Rect: an overflowing product clamps to usize::MAX.
        assert_eq!(Rect::new(0, 0, MAX / 2 + 1, 2).area(), MAX);
        assert_eq!(Rect::new(0, 0, MAX, 2).area(), MAX);
        assert_eq!(Rect::new(0, 0, 2, MAX).area(), MAX);
        assert_eq!(Rect::new(0, 0, MAX, MAX).area(), MAX);
        // Dirty: each block saturates, and the sum saturates too.
        let lo = Rect::new(0, 0, MAX / 2, 1);
        let hi = Rect::new(0, 0, MAX / 2 + 1, 1);
        let huge = Rect::new(0, 0, MAX, MAX);
        assert_eq!(Dirty { bar: Some(lo), pct: Some(hi) }.area(), MAX, "sum exactly at the limit");
        assert_eq!(Dirty { bar: Some(hi), pct: Some(hi) }.area(), MAX, "sum overflow");
        assert_eq!(Dirty { bar: Some(huge), pct: Some(huge) }.area(), MAX);
        assert_eq!(Dirty { bar: None, pct: Some(huge) }.area(), MAX);
        assert_eq!(Dirty::default().area(), 0);
    }

    /// `right`/`bottom` saturate instead of wrapping when `x + w` or `y + h`
    /// exceeds `usize::MAX`: `contains` stays exact for every representable pixel
    /// below the clamped endpoint, touching adjacent edges (including at the
    /// clamp boundary) never count as overlaps, and `union` returns the widest
    /// representable bounding box.
    #[test]
    fn rect_right_and_bottom_saturate_on_overflow() {
        const MAX: usize = usize::MAX;
        // Overflows on both axes: true extent is [MAX-5, MAX+5) x [MAX-5, MAX+5),
        // so the exclusive endpoints clamp to MAX.
        let huge = Rect::new(MAX - 5, MAX - 5, 10, 10);
        assert_eq!((huge.right(), huge.bottom()), (MAX, MAX));
        // Same origin, exact fit: lands on MAX without overflowing.
        let edge = Rect::new(MAX - 5, MAX - 5, 5, 5);
        assert_eq!((edge.right(), edge.bottom()), (MAX, MAX));
        // One axis overflowing, and no overflow at all.
        assert_eq!(Rect::new(MAX - 5, 0, 10, 5).right(), MAX);
        assert_eq!(Rect::new(0, MAX - 5, 5, 10).bottom(), MAX);
        let small = Rect::new(MAX - 10, MAX - 10, 5, 5);
        assert_eq!((small.right(), small.bottom()), (MAX - 5, MAX - 5));

        // contains: every representable pixel below the clamped endpoint is
        // reported; the clamped coordinate itself stays outside (open interval).
        assert!(huge.contains(MAX - 5, MAX - 5), "origin");
        assert!(huge.contains(MAX - 1, MAX - 1), "last representable pixel");
        assert!(!huge.contains(MAX, MAX - 1), "x at the clamp");
        assert!(!huge.contains(MAX - 1, MAX), "y at the clamp");
        assert!(!huge.contains(MAX - 6, MAX - 5), "left of the origin");
        assert!(!huge.contains(MAX - 5, MAX - 6), "above the origin");

        // overlaps: shared representable pixels, with either or both sides
        // overflowing.
        let inner = Rect::new(MAX - 2, MAX - 2, 1, 1);
        let shifted = Rect::new(MAX - 3, MAX - 3, 10, 10);
        assert!(huge.overlaps(inner) && inner.overlaps(huge), "overflowing vs contained");
        assert!(huge.overlaps(shifted) && shifted.overlaps(huge), "both overflowing");
        assert!(huge.overlaps(edge) && edge.overlaps(huge), "overflowing vs exact fit");
        // Touching adjacent edges are not overlaps, even at the clamp boundary:
        // a rect ending exactly at MAX and one starting at MAX share no pixel.
        let before = Rect::new(MAX - 15, MAX - 5, 10, 10);
        assert!(!before.overlaps(huge) && !huge.overlaps(before), "ends exactly at huge.x");
        let above = Rect::new(MAX - 5, MAX - 15, 10, 10);
        assert!(!above.overlaps(huge) && !huge.overlaps(above), "ends exactly at huge.y");
        let after = Rect::new(MAX, MAX - 5, 10, 5);
        assert!(!edge.overlaps(after) && !after.overlaps(edge), "ends at MAX vs starts at MAX");
        let below = Rect::new(MAX - 5, MAX, 5, 10);
        assert!(!edge.overlaps(below) && !below.overlaps(edge), "bottom at MAX vs top at MAX");
        // One pixel past the touching edge is a real overlap again.
        assert!(Rect::new(MAX - 15, MAX - 5, 11, 10).overlaps(huge));
        assert!(Rect::new(MAX - 5, MAX - 15, 10, 11).overlaps(huge));

        // union: widest representable bounding box; both endpoints land exactly
        // on MAX (no wrap, no underflow in the width/height subtraction).
        assert_eq!(huge.union(inner), edge);
        assert_eq!(inner.union(huge), edge);
        assert_eq!(huge.union(shifted), edge);
        let far = Rect::new(MAX - 10, MAX - 8, 3, 3);
        let merged = huge.union(far);
        assert_eq!(merged, Rect::new(MAX - 10, MAX - 8, 10, 8));
        assert_eq!(far.union(huge), merged);
        assert_eq!((merged.right(), merged.bottom()), (MAX, MAX));
        assert!(merged.contains(MAX - 10, MAX - 8), "far origin");
        assert!(merged.contains(MAX - 8, MAX - 6), "far last pixel");
        assert!(merged.contains(MAX - 1, MAX - 1), "huge last pixel");
        assert!(!merged.contains(MAX, MAX), "clamped corner stays outside");
    }

    /// 屏幕边长帽恰界：恰 2^15 照收，多 1 就拒——宽、高各自独立判。
    #[test]
    fn screen_edge_cap_is_closed_at_two_to_the_fifteen() {
        const CAP: usize = 1 << 15;
        assert!(Layout::for_screen(CAP, CAP).is_some());
        assert!(Layout::for_screen(CAP + 1, 1000).is_none(), "只宽越帽");
        assert!(Layout::for_screen(1000, CAP + 1).is_none(), "只高越帽");
    }
}
