//! 增量绘制器：在调用方给的帧缓冲切片上画 XRGB8888（契约 §8、design-arch-v2 §2.5/§4.4）。
//!
//! 形制：不分配、不持缓冲、无全局状态、零 unsafe——[`Renderer`] 只带版式与上一帧的三个数（千分率、
//! 填充宽、百分比），每笔 painting 都以 `&mut [u8]` 收切片、跨距按像素入参；BerryBoot（无分配器的
//! EFI 应用）、内核 ktest 形自画、guifbd 过渡宿主三处同吃。切片短了或几何越界一律静默跳过，
//! 不 panic（契约第 0 节：读不到、认不出的输入一律降级）。
//!
//! 三条铁律：
//! 1. **整屏清屏只在 [`Renderer::initialize`] 出现一次**（第 0 帧：黑底、wordmark、空胶囊、0%）；
//!    [`Renderer::update`] 只写条前进的列区间 `[x_prev − r, x_new)` 并重画右端盖，百分比变化才重画
//!    字模区（整块清黑再画，小区）。XNU `internal_set_progressmeter` 同法。
//! 2. **圆头按到中线的距离算**：每行内缩 = `cap_inset`（像素中心落在直径为条高的圆内）；内核
//!    `fill_capsule` 把行号当成了到顶的距离，两头才尖。左右两头用同一张行内缩表，天然镜像。
//! 3. **填充形从一点长起**：宽小于条高时画直径等于宽度的圆（垂直居中于条的中线），到条高后长成
//!    胶囊；一族形状逐像素嵌套（新形 ⊇ 旧形），所以增量只写新区、旧像素永不残留。槽的右端也是圆的。
//!
//! 像素写法：小端 `0xFFRRGGBB`（X 字节照内核写 `0xFF`），与内核 `splash.rs` 的 ramfb 面同字节。
//! 字模来自 `berry-splashlogo`：wordmark 按跳点采样画 1bpp 位图（与内核 `redraw` 同式，列/行源下标
//! 先算成栈上小表，像素环内零除法）；百分比用 HD 字模 1:1 直绘。

use crate::layout::{Dirty, Layout, Rect};
use crate::profile::PERMILLE_MAX;
use berry_splashlogo::logo::LOGO_ROWS;
use berry_splashlogo::pct::PCT_GLYPHS;
use core::cmp::min;

/// wordmark 原生宽（px，`berry-splashlogo::logo::LOGO_W`）。
pub const LOGO_W: usize = berry_splashlogo::logo::LOGO_W as usize;
/// wordmark 原生高（px，`berry_splashlogo::logo::LOGO_H`）。
pub const LOGO_H: usize = berry_splashlogo::logo::LOGO_H as usize;

// 字模表的形状钉板（生成件改了尺寸这里先红）。
const _: () = assert!(LOGO_ROWS.len() == LOGO_H);
const _: () = assert!(LOGO_W <= 512, "u128 四包最多 512 列");
const _: () = assert!(berry_splashlogo::logo::LOGO_WORDS == 4);

/// XRGB8888 打包（小端内存序 B、G、R、X；X 字节照内核写 0xFF）。
#[inline]
pub const fn xrgb(r: u8, g: u8, b: u8) -> u32 {
    0xFF00_0000 | (r as u32) << 16 | (g as u32) << 8 | b as u32
}

/// 黑底。
pub const BLACK: u32 = xrgb(0, 0, 0);
/// 白（wordmark、填充、字模）。
pub const WHITE: u32 = xrgb(0xFF, 0xFF, 0xFF);
/// 槽色（内核 `splash.rs` 同值 `0xFF2A2A2E`）。
pub const TRACK: u32 = xrgb(0x2A, 0x2A, 0x2E);

/// 百分比字模之间的间距（px，与内核同值）。
pub const PCT_GAP: usize = 10;

/// 百分比「未知」哨兵：接管时屏上数字不明，下一次 update 强制重画字模区。
pub const PCT_UNKNOWN: u8 = u8::MAX;

// ---------------------------------------------------------------------------------------------
// 像素与行
// ---------------------------------------------------------------------------------------------

/// 像素 `(x, y)` 在长 `len` 的切片里的字节偏移。行跨与列号的乘加、乘 4、4 字节放不下，任一步
/// 越出 usize 或切片都是 `None`（调用方按「切片外静默跳过」处理）。
///
/// 这里的乘加必须逐级 checked：裸算术在跨距或列号离谱时会回卷成一个落在切片里的小偏移，
/// 读写就落到别的像素上——跨距 `usize::MAX − 3`、第 1 行第 8 列会回卷成偏移 16，把第 0 行
/// 的像素盖掉；`get_px` 回卷后的下标越出切片时更是直接 panic（release 也炸），与本模块
/// 「切片短了或几何越界一律静默跳过，不 panic」的承诺相抵（P0 巡检 URG-20261207-083605-21c1a9）。
#[inline]
fn px_offset(len: usize, stride_px: usize, x: usize, y: usize) -> Option<usize> {
    let off = y.checked_mul(stride_px)?.checked_add(x)?.checked_mul(4)?;
    (off <= len.checked_sub(4)?).then_some(off)
}

/// 读一个像素（切片短了或越界返回 0）。
#[inline]
pub fn get_px(fb: &[u8], stride_px: usize, x: usize, y: usize) -> u32 {
    match px_offset(fb.len(), stride_px, x, y) {
        Some(off) => u32::from_le_bytes([fb[off], fb[off + 1], fb[off + 2], fb[off + 3]]),
        None => 0,
    }
}

/// 写一个像素（屏外或切片外静默跳过）。
#[inline]
pub fn put_px(fb: &mut [u8], stride_px: usize, width: usize, height: usize, x: usize, y: usize, color: u32) {
    if x >= width || y >= height {
        return;
    }
    let Some(off) = px_offset(fb.len(), stride_px, x, y) else { return };
    fb[off..off + 4].copy_from_slice(&color.to_le_bytes());
}

/// 一行的一段 `[x0, x1)`（屏坐标）；裁到屏宽与切片长度。
fn fill_row(fb: &mut [u8], stride_px: usize, width: usize, y: usize, x0: usize, x1: usize, color: u32) {
    let x0 = x0.min(width);
    let x1 = x1.min(width);
    if x1 <= x0 {
        return;
    }
    let Some(off) = px_offset(fb.len(), stride_px, x0, y) else { return };
    // 段长按像素数另算：`px_offset` 只保了首像素的 4 字节。
    let Some(len) = (x1 - x0).checked_mul(4) else { return };
    if off.checked_add(len).map_or(true, |end| end > fb.len()) {
        return;
    }
    let bytes = color.to_le_bytes();
    for px in fb[off..off + len].chunks_exact_mut(4) {
        px.copy_from_slice(&bytes);
    }
}

/// 实心矩形（屏坐标；越界部分裁掉）。右边界与下边界用饱和加：矩形的一边离谱到加法回卷时，
/// 回卷出来的小边界不是「越界」，得当成整块在屏外跳过。
pub fn fill_rect(fb: &mut [u8], stride_px: usize, width: usize, height: usize, rect: Rect, color: u32) {
    if rect.is_empty() {
        return;
    }
    let y0 = rect.y.min(height);
    let y1 = rect.y.saturating_add(rect.h).min(height);
    // The row loop is bounded by the slice, not by `height` (which may be usize::MAX). The first pixel
    // of row `y` sits at `y * stride * 4`, so from row `len / (stride * 4) + 1` on every row starts past
    // the end of the slice and `fill_row` would skip it anyway. The partial last row is still visited and
    // `fill_row` still skips it whole when its segment does not fit. Stride 0: every row aliases the bytes
    // of row 0, so one pass is equivalent to the whole range. `stride * 4` overflowing usize: only row 0
    // can land inside the slice.
    let rows_in_fb = match stride_px.checked_mul(4) {
        None => 1,
        Some(0) => y0.saturating_add(1),
        Some(row_bytes) => fb.len() / row_bytes + 1,
    };
    for y in y0..y1.min(rows_in_fb) {
        fill_row(fb, stride_px, width, y, rect.x, rect.x.saturating_add(rect.w), color);
    }
}

// ---------------------------------------------------------------------------------------------
// 圆头几何（纯函数，宿主可测）
// ---------------------------------------------------------------------------------------------

/// 直径 `h` 的圆在 `row` 行从端部起跳过的列数（像素中心采样：`(2c + 1 − h)² + v² ≤ h²`，
/// `v = 2·row + 1 − h` 是到中线距离的两倍）。中间行 0，越靠两端越大；上下对称。
pub fn cap_inset(h: usize, row: usize) -> usize {
    if h == 0 || row >= h {
        return h;
    }
    // Distance from the midline in half-pixels: |2*row + 1 - h|.
    // Both operands fit because row < h, even at usize::MAX.
    row_inset(h, row.abs_diff(h - 1 - row))
}

// Caller guarantees distance < diameter. Keep the usual small geometry
// on the native-width path, widening only when the square would overflow.
fn row_inset(diameter: usize, distance: usize) -> usize {
    let span = if let Some(square) = diameter.checked_mul(diameter) {
        (square - distance * distance).isqrt()
    } else {
        let d = diameter as u128;
        let v = distance as u128;
        (d * d - v * v).isqrt() as usize
    };
    (diameter - span) / 2
}

/// 填充形（宽 `w`、高 `h`，`h` 为条高）在 `row` 行相对左端的覆盖区间 `[a, w − a)`。
/// `w ≥ h` 是两端圆头的胶囊；`w < h` 是直径 `w` 的圆（垂直居中于条的中线，行数随 `w` 长）；
/// 该行空返回 `None`。
pub fn fill_row_span(h: usize, w: usize, row: usize) -> Option<(usize, usize)> {
    if w == 0 || h == 0 || row >= h {
        return None;
    }
    let diameter = w.min(h);
    let distance = row.abs_diff(h - 1 - row);
    if distance >= diameter {
        return None;
    }
    let a = row_inset(diameter, distance);
    Some((a, w - a))
}

/// 整颗填充形（胶囊或圆），左上 `(x, y)`。
pub fn paint_capsule(
    fb: &mut [u8],
    stride_px: usize,
    width: usize,
    height: usize,
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    color: u32,
) {
    let rows = h.min(height.saturating_sub(y));
    let pixels = fb.len() / 4;
    if rows == 0 || w == 0 || x >= width.min(pixels) {
        return;
    }
    // A narrow circle can be vertically centered far outside the visible rows.
    let first = h.saturating_sub(w).div_ceil(2);
    let mut end = rows.min(h - first);
    if stride_px != 0 {
        // Last absolute row that can hold even the leftmost possible pixel.
        let last = (pixels - 1 - x) / stride_px;
        end = end.min((last + 1).saturating_sub(y));
    } else {
        // All rows alias. Spans are nested and symmetric, so only the widest
        // fitting one matters. A clipped row that exceeds the slice must be
        // skipped as a whole, not truncated to the remaining bytes.
        end = end.min(h.div_ceil(2));
        let mut lo = first;
        let mut hi = end;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if fill_row_span(h, w, mid).is_some_and(|(_, b)| x.saturating_add(b).min(width) <= pixels) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo > first {
            if let Some((a, b)) = fill_row_span(h, w, lo - 1) {
                fill_row(fb, 0, width, y, x.saturating_add(a), x.saturating_add(b), color);
            }
        }
        return;
    }
    for row in first..end {
        if let Some((a, b)) = fill_row_span(h, w, row) {
            fill_row(fb, stride_px, width, y + row, x.saturating_add(a), x.saturating_add(b), color);
        }
    }
}

/// 条前进的增量：列区间 `[lo, hi)`（相对条左）内，填充内写白、槽内填充外写槽色、槽外不动。
/// 右端盖就在这段里重画；旧端盖留下的任何像素都被新形覆盖（形状族逐像素嵌套，本来也不会残留）。
fn paint_bar_delta(fb: &mut [u8], l: &Layout, stride_px: usize, lo: usize, hi: usize, new_fill: usize) {
    if hi <= lo {
        return;
    }
    let h = l.bar_h;
    for row in 0..h {
        let (ta, tb) = fill_row_span(h, l.bar_w, row).unwrap_or((0, 0));
        let y = l.bar_y + row;
        let x = l.bar_x;
        // 槽 = 槽区间去掉填充区间；填充区间空时槽就是整段槽区间（端盖外肩不能被槽色抹进去）。
        match fill_row_span(h, new_fill, row) {
            Some((fa, fb_)) => {
                fill_row(fb, stride_px, l.width, y, x + lo.max(fa), x + hi.min(fb_), WHITE);
                fill_row(fb, stride_px, l.width, y, x + lo.max(ta), x + hi.min(fa), TRACK);
                fill_row(fb, stride_px, l.width, y, x + lo.max(fb_), x + hi.min(tb), TRACK);
            }
            None => {
                fill_row(fb, stride_px, l.width, y, x + lo.max(ta), x + hi.min(tb), TRACK);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 字模：wordmark 与百分比
// ---------------------------------------------------------------------------------------------

/// 取 u128 行位包的第 `bit` 位（左起高位），按 64 位半字取——不走 `1u128 << n` 的软移位。
#[inline]
fn bit_at(line: u128, bit: usize) -> bool {
    if bit >= 64 {
        ((line >> 64) as u64 >> (bit - 64)) & 1 != 0
    } else {
        (line as u64 >> bit) & 1 != 0
    }
}

/// 画 wordmark：跳点采样 1bpp 字模（目标像素 `(gx, gy)` ← 源像素 `(gx·LOGO_W/lw, gy·LOGO_H/lh)`，
/// 与内核 `redraw` 同式）。`rect` 的宽高超过原生就按原生画（不放大）。只写白点，不碰背景。
pub fn paint_wordmark(fb: &mut [u8], stride_px: usize, width: usize, height: usize, rect: &Rect) {
    let lw = rect.w.min(LOGO_W);
    let lh = rect.h.min(LOGO_H);
    if lw == 0 || lh == 0 {
        return;
    }
    // 每目标列的源列 →（字包索引、半字、移位）；每目标行的源行。栈上小表（< 1.3 KiB），像素环内零除法。
    let mut col_word = [0u8; LOGO_W];
    let mut col_half = [0u8; LOGO_W];
    let mut col_shift = [0u8; LOGO_W];
    for gx in 0..lw {
        let sx = gx * LOGO_W / lw;
        col_word[gx] = (sx >> 7) as u8;
        let o = sx & 127;
        if o < 64 {
            col_half[gx] = 0;
            col_shift[gx] = (63 - o) as u8;
        } else {
            col_half[gx] = 1;
            col_shift[gx] = (127 - o) as u8;
        }
    }
    let mut row_src = [0u16; LOGO_H];
    for gy in 0..lh {
        row_src[gy] = (gy * LOGO_H / lh) as u16;
    }
    for gy in 0..lh {
        let line = &LOGO_ROWS[row_src[gy] as usize];
        for gx in 0..lw {
            let w128 = line[col_word[gx] as usize];
            let w64 = if col_half[gx] == 0 { (w128 >> 64) as u64 } else { w128 as u64 };
            if (w64 >> col_shift[gx]) & 1 != 0 {
                // 目标坐标走饱和加：离谱的 `rect.x` / `rect.y` 回卷成小坐标会画到屏里别的位置去。
                put_px(fb, stride_px, width, height, rect.x.saturating_add(gx), rect.y.saturating_add(gy), WHITE);
            }
        }
    }
}

/// 百分比字形 `(宽, 高)`。
pub fn pct_glyph_size(ch: u8) -> Option<(usize, usize)> {
    PCT_GLYPHS
        .iter()
        .find(|g| g.0 == ch)
        .map(|g| (g.1 as usize, g.2 as usize))
}

/// 一串百分比文本的像素宽（字宽之和加间距）。
pub fn pct_text_width(text: &[u8]) -> usize {
    let mut w = 0;
    for (i, &ch) in text.iter().enumerate() {
        w += pct_glyph_size(ch).map_or(0, |(gw, _)| gw);
        if i + 1 < text.len() {
            w += PCT_GAP;
        }
    }
    w
}

/// 百分比字模区的尺寸：最宽形「100%」的宽、全部字形里最高的高。
pub fn pct_box_size() -> (usize, usize) {
    let w = pct_text_width(b"100%");
    let h = PCT_GLYPHS.iter().map(|g| g.2 as usize).max().unwrap_or(0);
    (w, h)
}

/// 把百分比写成十进制位加 `%`（无前导零；`pct` 封顶 100），返回有效长度。
pub fn format_pct(pct: u8, out: &mut [u8; 4]) -> usize {
    let pct = min(pct, 100);
    if pct >= 100 {
        out[..4].copy_from_slice(b"100%");
        4
    } else if pct >= 10 {
        out[0] = b'0' + pct / 10;
        out[1] = b'0' + pct % 10;
        out[2] = b'%';
        3
    } else {
        out[0] = b'0' + pct;
        out[1] = b'%';
        2
    }
}

/// 画 HD 字形（1:1 直绘，只写白点）。
fn paint_hg_glyph(fb: &mut [u8], stride_px: usize, width: usize, height: usize, glyph: &(u8, u32, u32, [u128; 72]), x: usize, y: usize) {
    let (gw, gh) = (glyph.1 as usize, glyph.2 as usize);
    for (dy, &line) in glyph.3.iter().take(gh).enumerate() {
        for dx in 0..gw {
            if bit_at(line, gw - 1 - dx) {
                put_px(fb, stride_px, width, height, x + dx, y + dy, WHITE);
            }
        }
    }
}

/// 画百分比：字模区整块清黑，再以屏中线居中画「n%」。返回字模区。
pub fn paint_pct(fb: &mut [u8], l: &Layout, stride_px: usize, pct: u8) -> Rect {
    let rect = l.pct;
    fill_rect(fb, stride_px, l.width, l.height, rect, BLACK);
    let mut buf = [0u8; 4];
    let n = format_pct(pct, &mut buf);
    let text = &buf[..n];
    let mut cx = l.width.saturating_sub(pct_text_width(text)) / 2;
    for &ch in text {
        if let Some(g) = PCT_GLYPHS.iter().find(|g| g.0 == ch) {
            paint_hg_glyph(fb, stride_px, l.width, l.height, g, cx, rect.y);
            cx += g.1 as usize + PCT_GAP;
        }
    }
    rect
}

/// 千分率 → 百分比（整数，向下取整；1000‰ → 100）。
#[inline]
pub const fn pct_of(permille: u16) -> u8 {
    (permille / 10) as u8
}

// ---------------------------------------------------------------------------------------------
// 增量绘制器
// ---------------------------------------------------------------------------------------------

/// 开机画面的增量绘制器：只带版式、跨距与上一帧的三个数，不持缓冲。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Renderer {
    layout: Layout,
    stride_px: usize,
    prev_permille: u16,
    prev_fill: usize,
    prev_pct: u8,
    ready: bool,
}

impl Renderer {
    /// 零起点：之后 [`Self::initialize`] 画第 0 帧。`stride_px` 小于屏宽返回 `None`。
    pub fn new(width: usize, height: usize, stride_px: usize) -> Option<Self> {
        Self::at_layout(Layout::for_screen(width, height)?, stride_px)
    }

    /// 已有版式的零起点。
    pub fn at_layout(layout: Layout, stride_px: usize) -> Option<Self> {
        if stride_px < layout.width {
            return None;
        }
        Some(Self { layout, stride_px, prev_permille: 0, prev_fill: 0, prev_pct: 0, ready: false })
    }

    /// 接管一块已经画着的缓冲（BerryBoot 留下的第 0 帧加条）：把绘制器恢复到 `prev_permille` 的
    /// 状态、不画任何像素；屏上百分比不明（哨兵 [`PCT_UNKNOWN`]），下一次 update 必重画字模区。
    ///
    /// `prev_permille` 必须是**缓冲里实际画着的**千分率（BerryBoot 的停笔值），不是真值：传大了
    /// 增量会从条中间起画、留下缺口。拿不准就传 0——第一次 update 从条左整段重画，多写一点、不留缺口。
    pub fn restore(layout: Layout, stride_px: usize, prev_permille: u16) -> Option<Self> {
        let prev_permille = min(prev_permille, PERMILLE_MAX);
        let mut this = Self::at_layout(layout, stride_px)?;
        this.prev_permille = prev_permille;
        this.prev_fill = layout.fill_width(prev_permille);
        this.prev_pct = PCT_UNKNOWN;
        this.ready = true;
        Some(this)
    }

    /// 版式。
    #[inline]
    pub const fn layout(&self) -> Layout {
        self.layout
    }

    /// 跨距（像素）。
    #[inline]
    pub const fn stride_px(&self) -> usize {
        self.stride_px
    }

    /// 上一帧的千分率。
    #[inline]
    pub const fn permille(&self) -> u16 {
        self.prev_permille
    }

    /// 上一帧的填充宽（像素）。
    #[inline]
    pub const fn fill(&self) -> usize {
        self.prev_fill
    }

    /// 上一帧的百分比（[`PCT_UNKNOWN`] = 接管后还没画过）。
    #[inline]
    pub const fn pct(&self) -> u8 {
        self.prev_pct
    }

    /// 已经画过第 0 帧（或经 [`Self::restore`] 接管）。
    #[inline]
    pub const fn is_ready(&self) -> bool {
        self.ready
    }

    /// 第 0 帧：整屏清黑（全 crate 唯一一处整屏写）、wordmark、空胶囊、0%。返回整屏矩形。
    /// 重复调用就是重新画第 0 帧（状态归零）。
    pub fn initialize(&mut self, fb: &mut [u8]) -> Rect {
        let l = self.layout;
        fill_rect(fb, self.stride_px, l.width, l.height, Rect::new(0, 0, l.width, l.height), BLACK);
        paint_wordmark(fb, self.stride_px, l.width, l.height, &l.wordmark);
        paint_capsule(fb, self.stride_px, l.width, l.height, l.bar_x, l.bar_y, l.bar_w, l.bar_h, TRACK);
        paint_pct(fb, &l, self.stride_px, 0);
        self.prev_permille = 0;
        self.prev_fill = 0;
        self.prev_pct = 0;
        self.ready = true;
        Rect::new(0, 0, l.width, l.height)
    }

    /// 若现在把条推进到 `permille`，会脏哪两块（不动缓冲）。回退、未变或还没画第 0 帧都是 `None`。
    pub fn plan(&self, permille: u16) -> Option<Dirty> {
        self.delta(permille).map(|(d, _, _)| d)
    }

    /// 增量推进：只写条前进的列区间并重画右端盖，百分比变化才重画字模区；任何路径不整屏清屏。
    /// 回退（`permille` 小于上一帧）忽略并返回 `None`，显示单调；大于 1000 按 1000。
    pub fn update(&mut self, fb: &mut [u8], permille: u16) -> Option<Dirty> {
        let (dirty, new_fill, new_pct) = self.delta(permille)?;
        if dirty.bar.is_some() {
            let (lo, hi) = self.layout.delta_columns(self.prev_fill, new_fill);
            paint_bar_delta(fb, &self.layout, self.stride_px, lo, hi, new_fill);
        }
        if dirty.pct.is_some() {
            paint_pct(fb, &self.layout, self.stride_px, new_pct);
        }
        self.prev_permille = min(permille, PERMILLE_MAX);
        self.prev_fill = new_fill;
        self.prev_pct = new_pct;
        Some(dirty)
    }

    /// 内部：算出脏区与新状态。`(None, ..)` = 不画。
    fn delta(&self, permille: u16) -> Option<(Dirty, usize, u8)> {
        if !self.ready {
            return None;
        }
        let p = min(permille, PERMILLE_MAX);
        if p < self.prev_permille {
            return None;
        }
        let new_fill = self.layout.fill_width(p);
        let new_pct = pct_of(p);
        let bar = (new_fill != self.prev_fill).then(|| self.layout.bar_delta_rect(self.prev_fill, new_fill));
        let pct = (new_pct != self.prev_pct).then_some(self.layout.pct);
        if bar.is_none() && pct.is_none() {
            return None;
        }
        Some((Dirty { bar, pct }, new_fill, new_pct))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::PROFILE_PROD_HVF;
    use crate::truth::{truth, BootEvent};

    fn fb_new(w: usize, h: usize) -> Vec<u8> {
        vec![0xEEu8; w * h * 4]
    }

    fn px(fb: &[u8], stride: usize, x: usize, y: usize) -> u32 {
        get_px(fb, stride, x, y)
    }

    fn count_color(fb: &[u8], rect: Rect, stride: usize, color: u32) -> usize {
        let mut n = 0;
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                if px(fb, stride, x, y) == color {
                    n += 1;
                }
            }
        }
        n
    }

    /// 右端列：每行最后一个白像素的 x（无则 None）。
    fn right_edge(fb: &[u8], l: &Layout, row: usize) -> Option<usize> {
        (l.bar_x..l.bar_x + l.bar_w).rev().find(|&x| px(fb, l.width, x, l.bar_y + row) == WHITE)
    }

    #[test]
    fn cap_inset_is_symmetric_and_round() {
        for h in [24usize, 31, 40] {
            let insets: Vec<usize> = (0..h).map(|r| cap_inset(h, r)).collect();
            // 上下镜像。
            for r in 0..h {
                assert_eq!(insets[r], insets[h - 1 - r], "h={h} row={r}");
            }
            // 中间行 0、顶行最大且小于半径（不是尖的：顶行有像素）。
            let mid = h / 2;
            assert_eq!(insets[mid - 1 + h % 2], 0, "h={h}");
            assert_eq!(insets[mid], 0, "h={h}");
            assert_eq!(insets[0], *insets.iter().max().unwrap());
            assert!(insets[0] > 0 && insets[0] < h / 2, "h={h} 顶行内缩 {} 小于半径", insets[0]);
            // 从中线向两端单调不减（行号越靠端部内缩越大）。
            for r in 1..=mid {
                assert!(insets[r] <= insets[r - 1], "h={h} row={r}");
            }
        }
        assert_eq!(cap_inset(40, 0), 16);
        assert_eq!(cap_inset(40, 19), 0);
        assert_eq!(cap_inset(24, 0), 9);
        assert_eq!(cap_inset(31, 15), 0);
        assert_eq!(cap_inset(31, 0), 12);
        // 越界行：整行跳过。
        assert_eq!(cap_inset(0, 0), 0);
        assert_eq!(cap_inset(40, 40), 40);
    }

    #[test]
    fn fill_row_span_grows_from_a_dot_into_a_capsule() {
        let h = 40;
        // 圆点期：直径 w 的圆，行数随 w 长，水平位置从条左起。
        assert_eq!(fill_row_span(h, 0, 19), None);
        assert_eq!(fill_row_span(h, 1, 19), None, "直径 1 没有像素中心落在圆内");
        assert_eq!(fill_row_span(h, 2, 19), Some((0, 2)));
        assert_eq!(fill_row_span(h, 2, 18), None);
        assert_eq!(fill_row_span(h, 6, 19), Some((0, 6)));
        assert_eq!(fill_row_span(h, 6, 17), Some((1, 5)));
        assert_eq!(fill_row_span(h, 6, 16), None);
        // 到条高：圆就是左端盖。
        assert_eq!(fill_row_span(h, 40, 0), Some((16, 24)));
        assert_eq!(fill_row_span(h, 40, 39), Some((16, 24)));
        // 胶囊期：两端内缩、中带全宽。
        assert_eq!(fill_row_span(h, 100, 0), Some((16, 84)));
        assert_eq!(fill_row_span(h, 100, 19), Some((0, 100)));
        // 形状族逐像素嵌套：w+1 的覆盖 ⊇ w 的覆盖（每行）。
        for w in 2..120 {
            for row in 0..h {
                let a = fill_row_span(h, w, row);
                let b = fill_row_span(h, w + 1, row);
                match (a, b) {
                    (None, _) => {}
                    (Some((a0, a1)), Some((b0, b1))) => assert!(b0 <= a0 && a1 <= b1, "w={w} row={row}"),
                    (Some(_), None) => panic!("w={w} row={row} 嵌套破坏"),
                }
            }
        }
    }

    #[test]
    fn wordmark_matches_the_bitmap_one_to_one_and_downscales_inside_the_rect() {
        // 1:1：屏宽 ≥ 767 时目标宽 ≥ 475，字标按原生画，白点数 = 位图置位数，位置逐像素对齐。
        let l = Layout::for_screen(1088, 1920).unwrap();
        assert_eq!((l.wordmark.w, l.wordmark.h), (LOGO_W, LOGO_H));
        let mut fb = fb_new(1088, 1920);
        paint_wordmark(&mut fb, 1088, 1088, 1920, &l.wordmark);
        let mut pop = 0usize;
        for (sy, line) in LOGO_ROWS.iter().enumerate() {
            for sx in 0..LOGO_W {
                let on = (line[sx / 128] >> (127 - sx % 128)) & 1 != 0;
                if on {
                    pop += 1;
                }
                assert_eq!(
                    px(&fb, 1088, l.wordmark.x + sx, l.wordmark.y + sy) == WHITE,
                    on,
                    "({sx},{sy})"
                );
            }
        }
        assert!(pop > 15_000, "字标置位数 {pop}");
        // 字标区之外零写。
        assert_eq!(count_color(&fb, Rect::new(0, 0, 1088, l.wordmark.y), 1088, WHITE), 0);
        assert_eq!(count_color(&fb, Rect::new(0, l.wordmark.bottom(), 1088, 1920 - l.wordmark.bottom()), 1088, WHITE), 0);
        assert_eq!(count_color(&fb, Rect::new(0, l.wordmark.y, l.wordmark.x, LOGO_H), 1088, WHITE), 0);
        assert_eq!(count_color(&fb, Rect::new(l.wordmark.right(), l.wordmark.y, 1088 - l.wordmark.right(), LOGO_H), 1088, WHITE), 0);
        // 缩样（480 宽 → 297×71）：白点全在 rect 内、数量在原生置位数的 (比例², 原生) 之间。
        let c = Layout::for_screen(480, 1000).unwrap();
        let mut fb = fb_new(480, 1000);
        paint_wordmark(&mut fb, 480, 480, 1000, &c.wordmark);
        let inside = count_color(&fb, c.wordmark, 480, WHITE);
        let ratio = (c.wordmark.w as f64 / LOGO_W as f64) * (c.wordmark.h as f64 / LOGO_H as f64);
        assert!(inside > (pop as f64 * ratio * 0.6) as usize && inside <= pop, "inside={inside} pop={pop} ratio={ratio}");
        assert_eq!(count_color(&fb, Rect::new(0, 0, 480, c.wordmark.y), 480, WHITE), 0);
        assert_eq!(count_color(&fb, Rect::new(0, c.wordmark.bottom(), 480, 1000 - c.wordmark.bottom()), 480, WHITE), 0);
        assert_eq!(count_color(&fb, Rect::new(0, c.wordmark.y, c.wordmark.x, c.wordmark.h), 480, WHITE), 0);
        assert_eq!(count_color(&fb, Rect::new(c.wordmark.right(), c.wordmark.y, 480 - c.wordmark.right(), c.wordmark.h), 480, WHITE), 0);
    }

    #[test]
    fn pct_text_and_box() {
        let fmt = |p: u8| {
            let mut b = [0u8; 4];
            let n = format_pct(p, &mut b);
            let mut out = [0u8; 4];
            out[..n].copy_from_slice(&b[..n]);
            (out, n)
        };
        assert_eq!(fmt(0), (*b"0%\0\0", 2));
        assert_eq!(fmt(7), (*b"7%\0\0", 2));
        assert_eq!(fmt(39), (*b"39%\0", 3));
        assert_eq!(fmt(100), (*b"100%", 4));
        assert_eq!(fmt(101), (*b"100%", 4), "封顶 100");
        assert_eq!(fmt(255), (*b"100%", 4));
        assert_eq!(pct_of(0), 0);
        assert_eq!(pct_of(9), 0);
        assert_eq!(pct_of(10), 1);
        assert_eq!(pct_of(999), 99);
        assert_eq!(pct_of(1000), 100);
        // 字宽按字模表：'1' 25、'0' 47、'%' 79，间距 10。
        assert_eq!(pct_text_width(b"0%"), 47 + 10 + 79);
        assert_eq!(pct_text_width(b"100%"), 25 + 10 + 47 + 10 + 47 + 10 + 79);
        assert_eq!(pct_box_size(), (25 + 47 + 47 + 79 + 3 * PCT_GAP, 69));
        assert_eq!(pct_glyph_size(b'%'), Some((79, 69)));
        assert_eq!(pct_glyph_size(b'A'), None);
    }

    /// 全屏三色计数。
    fn count_all(fb: &[u8], w: usize, h: usize, color: u32) -> usize {
        (0..h).map(|y| (0..w).filter(|&x| px(fb, w, x, y) == color).count()).sum()
    }

    /// 胶囊形面积（按行区间求和）。
    fn capsule_area(h: usize, w: usize) -> usize {
        (0..h).map(|row| fill_row_span(h, w, row).map_or(0, |(a, b)| b - a)).sum()
    }

    #[test]
    fn initialize_paints_frame_zero_black_wordmark_empty_capsule_zero_pct() {
        for (w, h) in [(1088, 1920), (800, 600), (480, 1000)] {
            let mut fb = fb_new(w, h);
            let mut r = Renderer::new(w, h, w).unwrap();
            assert!(!r.is_ready());
            // 没画第 0 帧之前 update 不动缓冲。
            assert_eq!(r.update(&mut fb, 500), None);
            assert!(fb.iter().all(|&b| b == 0xEE));
            let full = r.initialize(&mut fb);
            assert_eq!(full, Rect::new(0, 0, w, h));
            assert!(r.is_ready());
            assert_eq!((r.permille(), r.fill(), r.pct()), (0, 0, 0));
            let l = r.layout();
            // 整屏只剩黑、白、槽三色（0xEE 底色一个不剩）。
            for y in 0..h {
                for x in 0..w {
                    let c = px(&fb, w, x, y);
                    assert!(c == BLACK || c == WHITE || c == TRACK, "{w}x{h} ({x},{y}) {c:#x}");
                }
            }
            // 条区：没有白（空胶囊）；槽色全屏只在条矩形内，数目 = 胶囊面积。
            assert_eq!(count_color(&fb, l.bar_rect(), w, WHITE), 0, "{w}x{h} 0% 时条内无白");
            let track_in_bar = count_color(&fb, l.bar_rect(), w, TRACK);
            assert_eq!(track_in_bar, count_all(&fb, w, h, TRACK), "槽色只在条矩形内");
            assert_eq!(track_in_bar, capsule_area(l.bar_h, l.bar_w));
            assert!(track_in_bar > 0);
            // 四个角是黑的（圆头），中线两端是槽色。
            for (cx, cy) in [(l.bar_x, l.bar_y), (l.bar_x + l.bar_w - 1, l.bar_y), (l.bar_x, l.bar_y + l.bar_h - 1), (l.bar_x + l.bar_w - 1, l.bar_y + l.bar_h - 1)] {
                assert_eq!(px(&fb, w, cx, cy), BLACK, "{w}x{h} 角 ({cx},{cy})");
            }
            assert_eq!(px(&fb, w, l.bar_x, l.bar_y + l.bar_h / 2), TRACK);
            assert_eq!(px(&fb, w, l.bar_x + l.bar_w - 1, l.bar_y + l.bar_h / 2), TRACK);
            // 白只在字标区与字模区。
            assert_eq!(count_all(&fb, w, h, WHITE), count_color(&fb, l.wordmark, w, WHITE) + count_color(&fb, l.pct, w, WHITE));
            let pct_white = count_color(&fb, l.pct, w, WHITE);
            assert!(pct_white > 100, "{w}x{h} 0% 字模白点 {pct_white}");
            // 跨距大于屏宽也行（带 padding 的面）：多出来的列不被碰。
            let mut padded = fb_new(w + 16, h);
            let mut rp = Renderer::new(w, h, w + 16).unwrap();
            rp.initialize(&mut padded);
            assert_eq!(px(&padded, w + 16, w, 0), 0xEEEE_EEEE, "padding 列不写");
            assert_eq!(px(&padded, w + 16, w - 1, h - 1), BLACK);
        }
    }

    #[test]
    fn update_dirty_bounds_and_pixels_outside_dirty_unchanged() {
        for (w, h) in [(1088, 1920), (800, 600), (480, 1000)] {
            let mut fb = fb_new(w, h);
            let mut r = Renderer::new(w, h, w).unwrap();
            r.initialize(&mut fb);
            let l = r.layout();
            let rad = l.radius();
            // 从圆点期一路推到胶囊期。
            for p in [1u16, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 500, 999] {
                let before = fb.clone();
                let prev_fill = r.fill();
                let prev_pct = r.pct();
                let new_fill = l.fill_width(p);
                let new_pct = (p / 10) as u8;
                let dirty = r.update(&mut fb, p);
                if new_fill == prev_fill && new_pct == prev_pct {
                    // 像素没变：None，缓冲逐字节不变。
                    assert!(dirty.is_none(), "{w}x{h} p={p} 不该有脏区");
                    assert_eq!(fb, before);
                    continue;
                }
                let d = dirty.unwrap_or_else(|| panic!("{w}x{h} p={p} 该有脏区"));
                let delta = new_fill - prev_fill;
                assert_eq!(d.pct, (new_pct != prev_pct).then_some(l.pct), "{w}x{h} p={p}");
                let Some(bar) = d.bar else {
                    assert_eq!(new_fill, prev_fill, "{w}x{h} p={p} 无条脏区却填充宽变了");
                    // 只有字模区变：条区不动。
                    assert_eq!(count_color(&fb, l.bar_rect(), w, WHITE), count_color(&before, l.bar_rect(), w, WHITE));
                    prev_fill_check(&fb, &before, w, h, &[], d.pct);
                    continue;
                };
                assert_eq!(bar.h, l.bar_h, "条脏区高 = 条高");
                assert_eq!(bar.y, l.bar_y);
                if prev_fill >= l.bar_h {
                    // 胶囊期：宽 = Δ + r，正是 [x_prev − r, x_new)。
                    assert_eq!(bar.w, delta + rad, "{w}x{h} p={p} prev={prev_fill}");
                    assert_eq!(bar.x, l.bar_x + prev_fill - rad);
                    assert_eq!(bar.right(), l.bar_x + new_fill);
                } else {
                    // 圆点期（含圆点→胶囊的过渡步）：从条左整颗重画，宽 = 新填充宽，不超过 Δ + bar_h；
                    // 纯圆点期（新宽仍小于条高）至多 bar_h 列。
                    assert_eq!(bar.x, l.bar_x);
                    assert_eq!(bar.w, new_fill);
                    assert!(bar.w <= delta + l.bar_h);
                    if new_fill < l.bar_h {
                        assert!(bar.w <= l.bar_h, "{w}x{h} 圆点期宽 {}", bar.w);
                    }
                }
                // 高不超过条高加字模区。
                let total_h = bar.h + d.pct.map_or(0, |q| q.h);
                assert!(total_h <= l.bar_h + l.pct.h);
                // 脏区之外逐像素不变。
                prev_fill_check(&fb, &before, w, h, &[bar], d.pct);
            }
            assert!(r.fill() >= l.bar_h, "序列已进入胶囊期 fill={}", r.fill());
            // 同值与回退：None，缓冲逐字节不变。
            let snapshot = fb.clone();
            assert_eq!(r.update(&mut fb, r.permille()), None);
            assert_eq!(r.update(&mut fb, r.permille() - 1), None);
            assert_eq!(fb, snapshot);
            // 大于一千按一千：补满；之后再推不动。
            let d = r.update(&mut fb, 1000).unwrap();
            assert_eq!(r.permille(), 1000);
            assert_eq!(r.update(&mut fb, u16::MAX), None);
            assert_eq!(r.permille(), 1000);
            assert!(d.bar.is_some());
        }
    }

    /// `after` 与 `before` 在 `rects`（与可选字模区）之外逐像素相等。
    fn prev_fill_check(after: &[u8], before: &[u8], w: usize, h: usize, rects: &[Rect], pct: Option<Rect>) {
        for y in 0..h {
            for x in 0..w {
                let in_dirty = rects.iter().any(|r| r.contains(x, y)) || pct.map_or(false, |q| q.contains(x, y));
                if !in_dirty {
                    assert_eq!(px(after, w, x, y), px(before, w, x, y), "({x},{y}) 脏区外被动了");
                }
            }
        }
    }

    #[test]
    fn update_capsule_phase_dirty_is_exactly_prev_minus_r_to_new() {
        let (w, h) = (1088, 1920);
        let mut fb = fb_new(w, h);
        let mut r = Renderer::new(w, h, w).unwrap();
        r.initialize(&mut fb);
        let l = r.layout();
        let rad = l.radius();
        // 一步到 300‰ 进入胶囊期，然后逐千分率推进。
        r.update(&mut fb, 300);
        let mut prev_fill = r.fill();
        for p in 301u16..=999 {
            let new_fill = l.fill_width(p);
            let delta = new_fill - prev_fill;
            let Some(plan) = r.plan(p) else {
                // 像素没变（填充宽与百分比都没变）：不画，状态只记千分率。
                assert_eq!(new_fill, prev_fill);
                assert_eq!(p / 10, (p - 1) / 10);
                assert!(r.update(&mut fb, p).is_none());
                continue;
            };
            if let Some(bar) = plan.bar {
                assert_eq!(bar, Rect::new(l.bar_x + prev_fill - rad, l.bar_y, delta + rad, l.bar_h), "p={p}");
                assert!(bar.w <= delta + rad);
            } else {
                // 只有百分比变（填充宽没变）：条不动。
                assert_eq!(new_fill, prev_fill, "p={p}");
                assert!(plan.pct.is_some());
            }
            assert_eq!(plan.pct, (p / 10 != (p - 1) / 10).then_some(l.pct));
            let d = r.update(&mut fb, p).unwrap();
            assert_eq!(d, plan);
            prev_fill = new_fill;
        }
        // 终态：剩余列 + 端盖，宽度 = 剩余 + r。
        let rest = l.bar_w - prev_fill;
        let d = r.update(&mut fb, 1000).unwrap();
        assert_eq!(d.bar, Some(Rect::new(l.bar_x + prev_fill - rad, l.bar_y, rest + rad, l.bar_h)));
        assert_eq!(d.pct, Some(l.pct), "99% → 100%");
    }

    #[test]
    fn right_edge_column_is_monotone_and_fill_is_nested() {
        for (w, h) in [(1088, 1920), (480, 1000)] {
            let mut fb = fb_new(w, h);
            let mut r = Renderer::new(w, h, w).unwrap();
            r.initialize(&mut fb);
            let l = r.layout();
            // 白像素位图（条矩形内），逐千分率比较：只增不减。
            let mut prev_white = vec![false; l.bar_w * l.bar_h];
            let mut prev_edges: Vec<Option<usize>> = vec![None; l.bar_h];
            for p in 0..=1000u16 {
                r.update(&mut fb, p);
                let mut white = vec![false; l.bar_w * l.bar_h];
                for row in 0..l.bar_h {
                    let e = right_edge(&fb, &l, row);
                    match (prev_edges[row], e) {
                        (Some(a), Some(b)) => assert!(b >= a, "{w}x{h} p={p} row={row} 右端列回退 {a}→{b}"),
                        (Some(_), None) => panic!("{w}x{h} p={p} row={row} 白像素消失"),
                        _ => {}
                    }
                    prev_edges[row] = e;
                    // 槽形之外（两端圆头的外肩）永远是黑：增量从不把槽色抹进端盖外肩。
                    let (ta, tb) = fill_row_span(l.bar_h, l.bar_w, row).unwrap();
                    for k in 0..ta {
                        assert_eq!(px(&fb, w, l.bar_x + k, l.bar_y + row), BLACK, "{w}x{h} p={p} 左肩 ({k},{row})");
                    }
                    for k in tb..l.bar_w {
                        assert_eq!(px(&fb, w, l.bar_x + k, l.bar_y + row), BLACK, "{w}x{h} p={p} 右肩 ({k},{row})");
                    }
                    for k in 0..l.bar_w {
                        white[row * l.bar_w + k] = px(&fb, w, l.bar_x + k, l.bar_y + row) == WHITE;
                    }
                }
                for i in 0..white.len() {
                    assert!(!prev_white[i] || white[i], "{w}x{h} p={p} 白像素 {} 消失", i);
                }
                prev_white = white;
                // 中带行的右端列 = bar_x + fill − 1（填充宽即右端）。
                if p >= 100 {
                    assert_eq!(right_edge(&fb, &l, l.bar_h / 2), Some(l.bar_x + l.fill_width(p) - 1), "{w}x{h} p={p}");
                }
            }
            // 满格：条矩形内槽色清零、白像素数 = 槽形面积。
            assert_eq!(count_color(&fb, l.bar_rect(), w, TRACK), 0, "{w}x{h} 满格无槽色残留");
            assert_eq!(count_color(&fb, l.bar_rect(), w, WHITE), capsule_area(l.bar_h, l.bar_w));
            assert_eq!(r.update(&mut fb, 1000), None);
        }
    }

    #[test]
    fn both_round_ends_are_mirror_symmetric_top_and_bottom_too() {
        for (w, h) in [(1088, 1920), (800, 600), (480, 1000)] {
            let mut fb = fb_new(w, h);
            let mut r = Renderer::new(w, h, w).unwrap();
            r.initialize(&mut fb);
            let l = r.layout();
            // 空槽（0%）：槽形左右镜像、上下镜像。
            let sym = |fb: &[u8], color: u32| {
                for row in 0..l.bar_h {
                    for k in 0..l.bar_w {
                        let a = px(fb, w, l.bar_x + k, l.bar_y + row) == color;
                        let b = px(fb, w, l.bar_x + l.bar_w - 1 - k, l.bar_y + row) == color;
                        assert_eq!(a, b, "{w}x{h} 左右不镜像 row={row} k={k}");
                        let c = px(fb, w, l.bar_x + k, l.bar_y + l.bar_h - 1 - row) == color;
                        assert_eq!(a, c, "{w}x{h} 上下不镜像 row={row} k={k}");
                    }
                }
            };
            sym(&fb, TRACK);
            // 满格（1000‰）：白形左右镜像、上下镜像，且左端盖 = 右端盖的逐行遮罩。
            r.update(&mut fb, 1000);
            sym(&fb, WHITE);
            for row in 0..l.bar_h {
                let a = cap_inset(l.bar_h, row);
                let left = l.bar_x + a;
                let right = l.bar_x + l.bar_w - 1 - a;
                assert_eq!(px(&fb, w, left, l.bar_y + row), WHITE, "{w}x{h} row={row} 左端盖起点");
                assert_eq!(px(&fb, w, right, l.bar_y + row), WHITE, "{w}x{h} row={row} 右端盖终点");
                if a > 0 {
                    assert_eq!(px(&fb, w, left - 1, l.bar_y + row), BLACK);
                    assert_eq!(px(&fb, w, right + 1, l.bar_y + row), BLACK);
                }
                assert!(px(&fb, w, l.bar_x + l.bar_w / 2, l.bar_y + row) == WHITE);
            }
            // 圆点期：白形自身左右镜像（圆以条左点起算的直径 w 圆心对称）。
            let mut fb2 = fb_new(w, h);
            let mut r2 = Renderer::new(w, h, w).unwrap();
            r2.initialize(&mut fb2);
            // 找一个仍在圆点期的千分率（填充宽 < 条高且 ≥ 2）。
            let mut dot_p = 0u16;
            for p in 1..1000u16 {
                if l.fill_width(p) >= 2 && l.fill_width(p) < l.bar_h {
                    dot_p = p;
                    break;
                }
            }
            r2.update(&mut fb2, dot_p);
            let dw = l.fill_width(dot_p);
            assert!(dw >= 2 && dw < l.bar_h, "{w}x{h} 圆点宽 {dw}");
            for row in 0..l.bar_h {
                for k in 0..dw {
                    let a = px(&fb2, w, l.bar_x + k, l.bar_y + row) == WHITE;
                    let b = px(&fb2, w, l.bar_x + dw - 1 - k, l.bar_y + row) == WHITE;
                    assert_eq!(a, b, "{w}x{h} 圆点左右不镜像 row={row} k={k}");
                    let c = px(&fb2, w, l.bar_x + k, l.bar_y + l.bar_h - 1 - row) == WHITE;
                    assert_eq!(a, c, "{w}x{h} 圆点上下不镜像 row={row} k={k}");
                }
            }
        }
    }

    #[test]
    fn full_and_zero_ends_render_100_and_0_pct() {
        let (w, h) = (1088, 1920);
        let l = Layout::for_screen(w, h).unwrap();
        // 参照：单独画「100%」与「0%」的字模区。
        let mut ref100 = fb_new(w, h);
        paint_pct(&mut ref100, &l, w, 100);
        let mut ref0 = fb_new(w, h);
        paint_pct(&mut ref0, &l, w, 0);
        let mut fb = fb_new(w, h);
        let mut r = Renderer::new(w, h, w).unwrap();
        r.initialize(&mut fb);
        assert_eq!(count_color(&fb, l.pct, w, WHITE), count_color(&ref0, l.pct, w, WHITE));
        for y in l.pct.y..l.pct.bottom() {
            for x in l.pct.x..l.pct.right() {
                assert_eq!(px(&fb, w, x, y), px(&ref0, w, x, y), "0% 字模区 ({x},{y})");
            }
        }
        r.update(&mut fb, 1000);
        assert_eq!(r.pct(), 100);
        assert_eq!(count_color(&fb, l.pct, w, WHITE), count_color(&ref100, l.pct, w, WHITE));
        for y in l.pct.y..l.pct.bottom() {
            for x in l.pct.x..l.pct.right() {
                assert_eq!(px(&fb, w, x, y), px(&ref100, w, x, y), "100% 字模区 ({x},{y})");
            }
        }
        // 「100%」白点 = '1' + 两个 '0' + '%' 的置位数；「0%」= '0' + '%'。逐位对字模表算。
        let glyph_pop = |ch: u8| -> usize {
            let g = PCT_GLYPHS.iter().find(|g| g.0 == ch).unwrap();
            (0..g.2 as usize).map(|row| (0..g.1 as usize).filter(|&dx| bit_at(g.3[row], g.1 as usize - 1 - dx)).count()).sum()
        };
        assert_eq!(count_color(&ref0, l.pct, w, WHITE), glyph_pop(b'0') + glyph_pop(b'%'));
        assert_eq!(count_color(&ref100, l.pct, w, WHITE), glyph_pop(b'1') + 2 * glyph_pop(b'0') + glyph_pop(b'%'));
        assert!(count_color(&ref100, l.pct, w, WHITE) > count_color(&ref0, l.pct, w, WHITE));
    }

    #[test]
    fn restore_resumes_from_a_painted_buffer_and_repaints_pct_once() {
        let (w, h) = (800, 600);
        let mut fb = fb_new(w, h);
        let mut first = Renderer::new(w, h, w).unwrap();
        let l = first.layout();
        first.initialize(&mut fb);
        first.update(&mut fb, 500);
        assert_eq!((first.permille(), first.fill(), first.pct()), (500, l.fill_width(500), 50));
        // 接管：状态一致、不画；下一次 update 即使百分比没变也重画字模区一次。
        let mut r = Renderer::restore(l, w, 500).unwrap();
        assert!(r.is_ready());
        assert_eq!((r.permille(), r.fill(), r.pct()), (500, l.fill_width(500), PCT_UNKNOWN));
        assert_eq!(r.plan(499), None);
        let d = r.update(&mut fb, 501).unwrap();
        assert_eq!(d.pct, Some(l.pct), "哨兵强制重画字模区");
        assert_eq!(d.bar.is_some(), l.fill_width(501) != l.fill_width(500));
        // 字模区内容与直接画 50% 一致。
        let mut ref50 = fb_new(w, h);
        paint_pct(&mut ref50, &l, w, 50);
        for y in l.pct.y..l.pct.bottom() {
            for x in l.pct.x..l.pct.right() {
                assert_eq!(px(&fb, w, x, y), px(&ref50, w, x, y));
            }
        }
        // 之后再推进到百分比不变的千分率：字模区不再重画。
        let d = r.update(&mut fb, 502).unwrap();
        assert_eq!(d.pct, None);
        assert_eq!(r.pct(), 50);
        // 接管时的 prev 大于一千按一千：条不动，字模区因哨兵重画一次。
        let mut r = Renderer::restore(l, w, u16::MAX).unwrap();
        assert_eq!(r.permille(), 1000);
        let d = r.update(&mut fb, 1000).unwrap();
        assert_eq!((d.bar.is_none(), d.pct), (true, Some(l.pct)));
        assert_eq!(r.update(&mut fb, 1000), None);
        // 坏跨距与坏几何：None。
        assert!(Renderer::new(w, h, w - 1).is_none());
        assert!(Renderer::restore(l, 0, 0).is_none());
        assert!(Renderer::new(320, 240, 320).is_none());
        // 短切片：不 panic，能写的部分照写。
        let mut tiny = vec![0u8; 64];
        let mut rt = Renderer::new(w, h, w).unwrap();
        rt.initialize(&mut tiny);
        rt.update(&mut tiny, 1000);
        assert!(tiny[..64].iter().all(|&b| b == 0 || b == 0xFF));
    }

    #[test]
    fn pct_box_is_cleared_and_repainted_only_when_pct_changes() {
        let (w, h) = (1088, 1920);
        let mut fb = fb_new(w, h);
        let mut r = Renderer::new(w, h, w).unwrap();
        r.initialize(&mut fb);
        let l = r.layout();
        // 0..=9‰ 都是 0%：字模区不重画（条照常前进）。
        let before = fb.clone();
        let d = r.update(&mut fb, 5).unwrap();
        assert_eq!(d.pct, None, "5‰ 仍是 0%");
        assert!(d.bar.is_some());
        for y in l.pct.y..l.pct.bottom() {
            for x in l.pct.x..l.pct.right() {
                assert_eq!(px(&fb, w, x, y), px(&before, w, x, y), "字模区 ({x},{y}) 不该动");
            }
        }
        // 到 10‰：1% → 字模区重画，且字模区之外（条区之外）不变。
        let before = fb.clone();
        let d = r.update(&mut fb, 10).unwrap();
        assert_eq!(d.pct, Some(l.pct));
        for y in 0..h {
            for x in 0..w {
                if !l.pct.contains(x, y) && !d.bar.map_or(false, |b| b.contains(x, y)) {
                    assert_eq!(px(&fb, w, x, y), px(&before, w, x, y), "({x},{y})");
                }
            }
        }
        // 字模区的黑底把「0%」清干净：10‰ 时字模区里白点数 = 单独画「1%」的白点数。
        let mut ref1 = fb_new(w, h);
        paint_pct(&mut ref1, &l, w, 1);
        assert_eq!(count_color(&fb, l.pct, w, WHITE), count_color(&ref1, l.pct, w, WHITE));
        for y in l.pct.y..l.pct.bottom() {
            for x in l.pct.x..l.pct.right() {
                assert_eq!(px(&fb, w, x, y), px(&ref1, w, x, y), "1% 字模区 ({x},{y})");
            }
        }
    }

    #[test]
    fn truth_events_drive_the_renderer_end_to_end() {
        let (w, h) = (1088, 1920);
        let mut fb = fb_new(w, h);
        let mut r = Renderer::new(w, h, w).unwrap();
        r.initialize(&mut fb);
        let mut t = crate::truth::Truth::new(&PROFILE_PROD_HVF);
        let mut prev = 0u16;
        let l = r.layout();
        for s in crate::stage::BOOT_STAGES {
            if !s.is_terminal() {
                t.push(BootEvent::milestone(s.id(), 0));
                let v = t.value();
                assert!(v >= prev);
                let d = r.update(&mut fb, v);
                // 真值不动、或动了不足一像素且百分比没变：不画。
                let expect_none = v == prev || (l.fill_width(v) == l.fill_width(prev) && v / 10 == prev / 10);
                assert_eq!(d.is_none(), expect_none, "v={v} prev={prev}");
                prev = v;
            }
        }
        assert!(prev <= 999);
        assert_eq!(r.permille(), prev);
        assert!(r.pct() <= 99);
        t.push(BootEvent::terminal(1));
        let d = r.update(&mut fb, t.value()).unwrap();
        assert!(d.bar.is_some() && d.pct.is_some());
        assert_eq!(r.permille(), 1000);
        assert_eq!(r.pct(), 100);
        assert_eq!(truth(&PROFILE_PROD_HVF, &[BootEvent::terminal(0)]), 1000);
    }

    #[test]
    fn colors_match_the_kernel_convention() {
        assert_eq!(BLACK, 0xFF00_0000);
        assert_eq!(WHITE, 0xFFFF_FFFF);
        assert_eq!(TRACK, 0xFF2A_2A2E);
        let mut b = [0u8; 4];
        b.copy_from_slice(&WHITE.to_le_bytes());
        assert_eq!(b, [0xFF, 0xFF, 0xFF, 0xFF]);
        b.copy_from_slice(&TRACK.to_le_bytes());
        assert_eq!(b, [0x2E, 0x2A, 0x2A, 0xFF], "小端 B、G、R、X");
    }

    // ---- P0 巡检（URG-20261207-083605-21c1a9）：离谱的跨距、矩形与原点 ----
    //
    // 期望值手算；缓冲初值取 0，便于认写过的字节。本模块头注的承诺是「切片短了或几何越界
    // 一律静默跳过，不 panic」。

    #[test]
    fn wild_stride_skips_rows_beyond_the_first_instead_of_wrapping() {
        let (w, h) = (16usize, 8);
        // 跨距 usize::MAX − 3、第 1 行第 8 列：(MAX − 3) + 8 的裸加回卷成 4，字节偏移 16——落在第 0 行里。
        let wild = usize::MAX - 3;
        let mut fb = vec![0u8; w * h * 4];
        put_px(&mut fb, wild, w, h, 8, 1, WHITE);
        assert!(fb.iter().all(|&b| b == 0), "第 1 行不在切片里，一个字节都不该写");
        // 第 0 行照常写。
        put_px(&mut fb, wild, w, h, 3, 0, WHITE);
        assert_eq!(fb[12..16], [0xFFu8; 4], "WHITE = 0xFFFFFFFF，小端四字节全 FF");
        assert_eq!(fb.iter().filter(|&&b| b != 0).count(), 4);
        // 读：越出切片回 0，不许回卷去读别的像素。
        assert_eq!(get_px(&fb, wild, 8, 1), 0);
        assert_eq!(get_px(&fb, wild, usize::MAX, 0), 0);
        assert_eq!(get_px(&[], wild, 0, 0), 0);
        assert_eq!(get_px(&fb, wild, 3, 0), WHITE);
        // 矩形：第 0 行写第 8..16 列，与正常跨距下逐字节相同；第 1 行起整行跳过
        // （裸算术回卷后会把第 0 行的第 4..14 列盖掉）。
        let mut fb = vec![0u8; w * h * 4];
        fill_rect(&mut fb, wild, w, h, Rect::new(8, 0, 10, 3), TRACK);
        let mut expect = vec![0u8; w * h * 4];
        fill_rect(&mut expect, w, w, h, Rect::new(8, 0, 10, 3), TRACK);
        assert_eq!(&fb[..w * 4], &expect[..w * 4], "第 0 行与正常跨距逐字节相同");
        assert_eq!(fb[..w * 4].iter().filter(|&&b| b != 0).count(), 8 * 4, "第 0 行恰写 8 个像素");
        assert!(fb[w * 4..].iter().all(|&b| b == 0), "第 1 行起不在切片里");
        // 段长乘 4 越出 usize（宽 2^62 + 1 像素）：整行跳过。
        let mut fb = vec![0u8; 64];
        fill_rect(&mut fb, 4, usize::MAX, 1, Rect::new(0, 0, (1 << 62) + 1, 1), WHITE);
        assert!(fb.iter().all(|&b| b == 0));
        // 切片短了：放不下的像素与行尾都跳过，不写半截。
        let mut tiny = vec![0u8; 16];
        put_px(&mut tiny, w, w, h, 3, 1, WHITE);
        assert!(tiny.iter().all(|&b| b == 0), "第 1 行的像素不在这 16 字节里");
        let mut tiny = vec![0u8; 40];
        fill_rect(&mut tiny, w, w, h, Rect::new(0, 0, 16, 1), WHITE);
        assert!(tiny.iter().all(|&b| b == 0), "整行 64 字节放不进 40 字节");
        fill_rect(&mut tiny, w, w, h, Rect::new(0, 0, 8, 1), WHITE);
        assert_eq!(tiny.iter().filter(|&&b| b != 0).count(), 32, "放得下的 8 个像素照写");
    }

    /// `fill_rect` bounds its row loop by the slice, not by `height`: a `usize::MAX`-tall rectangle on a
    /// `usize::MAX`-tall screen finishes after the rows the slice can hold, and the bytes are exactly those
    /// of the rows that fit: whole rows written, a trailing partial row skipped whole. Expected values are
    /// hand-computed; buffers start zeroed.
    #[test]
    fn fill_rect_is_bounded_by_buffer_capacity_at_usize_max_height() {
        let w = 8usize;
        let row = w * 4;
        // Two whole rows plus a 12-byte (3-pixel) partial row: the partial row is skipped whole.
        let mut fb = vec![0u8; 2 * row + 12];
        fill_rect(&mut fb, w, w, usize::MAX, Rect::new(0, 0, w, usize::MAX), WHITE);
        assert!(fb[..2 * row].iter().all(|&b| b == 0xFF), "whole rows are written");
        assert!(fb[2 * row..].iter().all(|&b| b == 0), "partial trailing row is skipped whole");
        // Identical to an in-bounds fill of exactly the rows that fit.
        let mut expect = vec![0u8; 2 * row + 12];
        fill_rect(&mut expect, w, w, 2, Rect::new(0, 0, w, 2), WHITE);
        assert_eq!(fb, expect);
        // Stride 0: every row aliases the bytes of row 0 (the address rule of `px_offset`), so one pass is
        // equivalent to the whole range: no division by zero, no runaway loop.
        let mut fb = vec![0u8; row];
        fill_rect(&mut fb, 0, w, usize::MAX, Rect::new(0, 0, w, usize::MAX), WHITE);
        assert!(fb.iter().all(|&b| b == 0xFF), "stride 0 writes the aliased row once");
        let mut fb = vec![0u8; row];
        fill_rect(&mut fb, 0, w, usize::MAX, Rect::new(0, 5, w / 2, usize::MAX), WHITE);
        assert!(fb[..row / 2].iter().all(|&b| b == 0xFF), "stride 0: rows 5.. alias row 0");
        assert!(fb[row / 2..].iter().all(|&b| b == 0), "stride 0: columns past the segment stay untouched");
        let mut fb = vec![0u8; 20];
        fill_rect(&mut fb, 0, w, usize::MAX, Rect::new(0, 0, w, usize::MAX), WHITE);
        assert!(fb.iter().all(|&b| b == 0), "stride 0: a segment that does not fit is skipped whole");
        // Stride whose byte size overflows usize: only row 0 can land inside the slice.
        let mut fb = vec![0u8; 2 * row];
        fill_rect(&mut fb, 1usize << (usize::BITS - 2), w, usize::MAX, Rect::new(0, 0, w, usize::MAX), WHITE);
        assert!(fb[..row].iter().all(|&b| b == 0xFF), "row 0 is written");
        assert!(fb[row..].iter().all(|&b| b == 0), "rows past row 0 are skipped");
    }

    #[test]
    fn wild_rect_and_origin_are_skipped_not_wrapped() {
        let (w, h) = (16usize, 8);
        let mut fb = vec![0u8; w * h * 4];
        // 左上角贴着 usize 顶、还带宽高：裸加回卷成小边界。
        fill_rect(&mut fb, w, w, h, Rect::new(usize::MAX - 2, usize::MAX - 2, 10, 10), WHITE);
        fill_rect(&mut fb, w, w, h, Rect::new(4, usize::MAX - 5, 4, 9), WHITE);
        paint_capsule(&mut fb, w, w, h, usize::MAX, usize::MAX, 5, 5, WHITE);
        paint_capsule(&mut fb, w, w, h, usize::MAX - 1, 2, 5, 5, WHITE);
        paint_wordmark(&mut fb, w, w, h, &Rect::new(usize::MAX, usize::MAX, 475, 115));
        assert!(fb.iter().all(|&b| b == 0), "原点在屏外，一个字节都不该写");
        // 对照：原点在屏内的同一颗圆写得进去（上面的全零不是因为别的门）。
        paint_capsule(&mut fb, w, w, h, 4, 2, 5, 5, WHITE);
        assert!(fb.iter().any(|&b| b != 0));
    }

    #[test]
    fn paint_soup_with_wild_geometry_only_touches_pixels_that_exist() {
        // 字节汤：一半的轮次跨距、屏宽高、原点全贴着 usize 顶（离谱形），一半是屏内的正常形。
        // 离谱形：行号不小于 1，任何行都越出切片——一个字节都不许写；正常形：只许产出，不许 panic。
        struct Soup(u64);
        impl Soup {
            fn next(&mut self) -> u64 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                self.0 >> 33
            }
            fn top(&mut self) -> usize {
                usize::MAX - (self.next() % 64) as usize
            }
        }
        let mut soup = Soup(0x2026_1208_be55_a013);
        const FB_W: usize = 16;
        let (mut wild_runs, mut benign_runs, mut benign_writes) = (0usize, 0usize, 0usize);
        for _ in 0..20_000 {
            let mut fb = vec![0u8; FB_W * 8 * 4];
            let wild = soup.next() & 1 == 0;
            let (stride, width, height, x, y, w, h) = if wild {
                (soup.top(), soup.top(), soup.top(), soup.top(), soup.top(), (soup.next() % 8) as usize, (soup.next() % 8) as usize)
            } else {
                (FB_W + (soup.next() % 4) as usize, FB_W, 8, (soup.next() % 24) as usize, (soup.next() % 12) as usize, (soup.next() % 12) as usize, (soup.next() % 6) as usize)
            };
            let rect = Rect::new(x, y, w, h);
            put_px(&mut fb, stride, width, height, x, y, WHITE);
            fill_rect(&mut fb, stride, width, height, rect, WHITE);
            paint_capsule(&mut fb, stride, width, height, x, y, w.max(1), h.max(1), WHITE);
            paint_wordmark(&mut fb, stride, width, height, &rect);
            let _ = get_px(&fb, stride, x, y);
            let written = fb.iter().filter(|&&b| b != 0).count();
            if wild {
                assert_eq!(written, 0, "离谱形写了 {written} 字节：stride={stride} w={width} h={height} rect={rect:?}");
                wild_runs += 1;
            } else {
                benign_runs += 1;
                benign_writes += written;
            }
        }
        assert!(wild_runs >= 100 && benign_runs >= 100 && benign_writes >= 100_000, "两支都得走到：离谱 {wild_runs}、正常 {benign_runs}、正常形写入 {benign_writes}");
    }

    /// 写像素的屏界：x == width 是下一行的首列、y == height 落在屏后的余量里——切片放得下
    /// 也不写（对拍「>= 改 >」「|| 改 &&」两处存活后的补钉；期望值手算）。
    #[test]
    fn put_px_skips_the_column_past_the_last_and_the_row_past_the_bottom() {
        let (w, h, stride) = (4usize, 3usize, 4usize);
        let frame = stride * h * 4;
        let mut fb = vec![0u8; frame + 8];
        put_px(&mut fb, stride, w, h, w, 0, WHITE);
        put_px(&mut fb, stride, w, h, 0, h, WHITE);
        assert!(fb.iter().all(|&b| b == 0), "屏外的列与行一个字节都不写");
        // 末列末行照写：偏移 (2 × 4 + 3) × 4 = 44。
        put_px(&mut fb, stride, w, h, w - 1, h - 1, WHITE);
        assert_eq!(fb[44..48], [0xFFu8; 4]);
        assert_eq!(fb.iter().filter(|&&b| b != 0).count(), 4);
        assert_eq!(get_px(&fb, stride, w - 1, h - 1), WHITE);
    }

    /// 字模位 → 像素：白点数逐字模按位独立数，不经 `bit_at`。既有的满格/零格测试拿被测的
    /// `bit_at` 自己算期望值——位判反了两边一起反，测不出（对拍存活分诊补钉）。
    #[test]
    fn pct_glyph_pixels_match_the_bitmap_bits() {
        let (w, h) = (1088, 1920);
        let l = Layout::for_screen(w, h).unwrap();
        // 位图行右对齐放字宽个位（最低位 = 最右列）：只数低字宽位里的 1。
        let pop = |ch: u8| -> usize {
            let g = PCT_GLYPHS.iter().find(|g| g.0 == ch).unwrap();
            let (gw, gh) = (g.1 as usize, g.2 as usize);
            assert!(gw < 128 && gh <= g.3.len());
            (0..gh).map(|row| ((g.3[row] & ((1u128 << gw) - 1)).count_ones() as usize)).sum()
        };
        for pct in [0u8, 5, 9, 10, 39, 99, 100] {
            let mut fb = fb_new(w, h);
            paint_pct(&mut fb, &l, w, pct);
            let mut buf = [0u8; 4];
            let n = format_pct(pct, &mut buf);
            let want: usize = buf[..n].iter().map(|&ch| pop(ch)).sum();
            assert_eq!(count_color(&fb, l.pct, w, WHITE), want, "pct={pct}");
            // 新缓冲上只画了字模：全屏白点数同上。
            assert_eq!(count_all(&fb, w, h, WHITE), want, "pct={pct}");
        }
        // 位图里 0 与 1 都有，数得出「位判反」。
        for ch in [b'0', b'1', b'%'] {
            let g = PCT_GLYPHS.iter().find(|g| g.0 == ch).unwrap();
            assert!(pop(ch) > 0 && pop(ch) < g.1 as usize * g.2 as usize, "{}", ch as char);
        }
        // 两位数与一位数的分界恰在 10。
        let fmt = |p: u8| {
            let mut b = [0u8; 4];
            let n = format_pct(p, &mut b);
            let mut out = [0u8; 4];
            out[..n].copy_from_slice(&b[..n]);
            (out, n)
        };
        assert_eq!(fmt(9), (*b"9%\0\0", 2));
        assert_eq!(fmt(10), (*b"10%\0", 3));
        assert_eq!(fmt(99), (*b"99%\0", 3));
    }

    /// 填充形逐行的覆盖区间（pub 纯函数）：零宽、零高、越过最后一行的行都给 None
    ///（对拍存活分诊补钉——这几道门此前没钉）。
    #[test]
    fn fill_row_span_rejects_degenerate_shapes_and_rows_past_the_last() {
        assert_eq!(fill_row_span(0, 10, 0), None, "零高");
        assert_eq!(fill_row_span(10, 0, 0), None, "零宽");
        assert_eq!(fill_row_span(4, 40, 4), None, "胶囊：row == h");
        // 末行（row == h − 1）仍有覆盖。
        assert_ne!(fill_row_span(4, 40, 3), None);
    }
}


#[cfg(test)]
mod large_circle_tests {
    use super::{cap_inset, fill_row_span};

    #[test]
    fn extreme_diameters_preserve_symmetry_and_center() {
        let h = usize::MAX;
        let mid = h / 2;
        assert_eq!(cap_inset(h, mid), 0);
        assert_eq!(fill_row_span(h, h, mid), Some((0, h)));
        assert_eq!(fill_row_span(h, 3, mid), Some((0, 3)));
        assert_eq!(fill_row_span(h, 3, mid + 2), None);
        assert_eq!(fill_row_span(h, 3, h - 1), None);
        assert_eq!(cap_inset(h, h), h);
        for diameter in [1usize << (usize::BITS / 2), h - 1, h] {
            let top = cap_inset(diameter, 0);
            // d² - (d - 1)² = 2d - 1.
            let chord = (2 * diameter as u128 - 1).isqrt() as usize;
            assert_eq!(top, (diameter - chord) / 2);
            assert_eq!(cap_inset(diameter, diameter - 1), top);
            assert_eq!(fill_row_span(diameter, h, 0), Some((top, h - top)));
        }
    }
}

#[cfg(test)]
mod capsule_clipping_tests {
    use super::*;

    #[test]
    fn capsule_extreme_height_respects_storage_and_aliasing() {
        let mut fb = [0u8; 13];
        paint_capsule(&mut fb, 1, 3, usize::MAX, 0, 0, 3, usize::MAX, WHITE);
        assert_eq!(fb, [0; 13]); // The centered circle starts beyond the slice.
        paint_capsule(&mut fb, 0, 3, usize::MAX, 0, 0, 3, usize::MAX, WHITE);
        assert_eq!(&fb[..12], &[255; 12]);
        assert_eq!(fb[12], 0);
    }

    #[test]
    fn clipped_capsules_match_row_by_row_rendering() {
        for h in 1..=16 {
            for w in 1..=18 {
                for stride in [0, 1, 9, usize::MAX] {
                    for len in [0, 3, 4, 13, 24, 35, 78, 192] {
                        for height in [1, 3, 7, 18] {
                            let mut expected = [0x5a; 192];
                            let mut actual = expected;
                            for row in 0..h.min(height - 1) {
                                if let Some((a, b)) = fill_row_span(h, w, row) {
                                    fill_row(&mut expected[..len], stride, 9, row + 1, a + 1, b + 1, WHITE);
                                }
                            }
                            paint_capsule(&mut actual[..len], stride, 9, height, 1, 1, w, h, WHITE);
                            assert_eq!(actual, expected, "{h} {w} {stride} {len} {height}");
                        }
                    }
                }
            }
        }
    }
}
