//! 画廊金样的文字面（feature `vector`）：中文能画、文字与图标有过渡色——钉成三样。
//!
//! 1. **金样哈希**：下列各格的帧缓冲逐字节 FNV-1a 钉板（`gallery2.rs` 同律）——渲染一变就红。
//!    改视觉或引擎之后设 `GALLERY_TEXT_DUMP=<目录>` 跑一遍，拿新哈希与新画面，核过差异再重钉。
//! 2. **性质断言**：每块样张都量着墨画像（底色占比、着墨像素、过渡色比例、着墨的颜色数、有墨的
//!    列段数），过下限；汉字一行每个字各有其形（按空列切开的任意两段墨迹形状不同）；探针读数
//!    缺字符零、空白零。
//! 3. **量具的负样本**：同一格画面阈值化、抹掉一个字、整行抹掉、汉字全换成同一个字、不装文字
//!    引擎——断言必须报出点名的原因（量具不红，上面两条就是空话）。
//!
//! 格表：汉字四行（三档字号加一行标点）、汉字四十八格、拉丁字四个亚像素相位、系统符号三档原生尺寸，
//! 加应用示例画廊的首屏两块（冒烟形 800x512 与生产形 1080x1668 的内容带——
//! `user/bins/appdemo/src/gallery.rs` 按路径编进来；首屏上的文字与符号样张就是界面冒烟
//! `tools/gui8-smoke.py` 在真屏上量的那一块，下限表两处同值）。
//!
//! 用的字库是系统字库 `BerrySansSC-Regular.otf`——真机上分发给每个图形进程的那一份；符号是系统
//! 符号包；文字走字形存储那一路（现役图形进程的画法）。
#![cfg(feature = "vector")]

use std::collections::HashMap;

use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos, MaskRef};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_text::font::Font;
use berry_ui::desc::{
    ColProps, IconProps, PadProps, Props, RectProps, RowProps, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec,
};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{self, icons};
use berry_ui::theme::{self, Theme, Tokens};
use berry_ui::{
    GlyphBox, GlyphKey, NodeId, Placed, ProportionalTextMetrics, Shaped, TextEngine, TextMetrics, TextScratch, UiMain,
    vector::VectorText,
};

/// 应用示例画廊的建树面（按路径编进来——首屏就是冒烟在真屏上量的那一屏）。
#[allow(dead_code)]
#[path = "../../bins/appdemo/src/gallery.rs"]
mod appdemo_gallery;

const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");
const PACK: &[u8] = include_bytes!("../symbols/BerrySymbols-Regular.bin");

// ---------- 样张文案 ----------

/// 三行样张的原文与应用示例共用一份（`appdemo_gallery::sample_zh` 起）。
fn zh_line() -> &'static [u8] {
    appdemo_gallery::sample_zh()
}
fn mixed_line() -> &'static [u8] {
    appdemo_gallery::sample_mixed()
}
fn small_line() -> &'static [u8] {
    appdemo_gallery::sample_small()
}

/// 测试专用文案（`fixtures/gallery_text.txt`，一行一条，UTF-8）：标点行、汉字四十八格的四行、字库子集里
/// 没有的一个字。标点行里不用全角分号——系统字库的子集里没有它（解析字库字符映射表核过，其余用字都在）。
/// 文案放数据文件、断言消息用英文，与应用示例 `src/` 里的写法保持一致：开机滚日志的汉字字形子集是按
/// `kernel/`、`user/`、`drivers/` 下 `.rs` 的字串字面量扫出来的（`tools/gen-bootlog-cjk.py`），`src/` 里的
/// 字面量多一个汉字，那边的在册产物就得重钉。本文件在 `tests/` 下，生成器自 2026-11-30 起不扫那里——
/// 这里放汉字字面量已不影响在册产物，保留数据文件的形态只为两处同一种写法。
const FIXTURE_TXT: &[u8] = include_bytes!("fixtures/gallery_text.txt");

fn fixture_line(k: usize) -> &'static [u8] {
    FIXTURE_TXT.split(|&b| b == b'\n').filter(|s| !s.is_empty()).nth(k).unwrap_or(&[])
}

fn punct_line() -> &'static [u8] {
    fixture_line(0)
}

fn grid_rows() -> [&'static [u8]; 4] {
    [fixture_line(1), fixture_line(2), fixture_line(3), fixture_line(4)]
}

/// 字库子集里没有的字（落到零号字形）。
fn notdef_char() -> &'static [u8] {
    fixture_line(5)
}

/// 全角空格：有字形、没有墨。
const IDEOGRAPHIC_SPACE: &[u8] = b"\xE3\x80\x80";
// 拉丁样张：连字距把字母拉到一起的组合（AV、Ta、Wo、Type、fj.）加一串数字——一行要放得进格里（宽 680 像素）。
const LATIN_LINE: &[u8] = b"Handgloves AV Ta Wo Type fj. 0123456789";

// ---------- 建树小件（gallery2.rs 同形） ----------

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn rect(bg: Color, w: Option<u32>, h: Option<u32>) -> ViewSpec {
    vspec(ViewKind::Rect, Props::Rect(RectProps { bg, w, h, radius: 0 }))
}

fn text(fg: Color, scale: FontSize, bytes: &[u8]) -> ViewSpec {
    vspec(
        ViewKind::Text,
        Props::Text(TextProps { style: TextStyle { fg, bg: None, scale, px_size: 0 }, text: TextBuf::new(bytes).unwrap() }),
    )
}

fn col(gap: u32, cross: CrossAlign) -> ViewSpec {
    vspec(ViewKind::Col, Props::Col(ColProps { gap, w: None, h: None, cross }))
}

fn row(gap: u32) -> ViewSpec {
    vspec(ViewKind::Row, Props::Row(RowProps { gap, w: None, h: None, cross: CrossAlign::Center }))
}

fn pad(all: u32) -> ViewSpec {
    vspec(ViewKind::Pad, Props::Pad(PadProps { all }))
}

fn icon(id: u16, fg: Color, px: u32) -> ViewSpec {
    vspec(ViewKind::Icon, Props::Icon(IconProps { id, fg, w: Some(px), h: Some(px) }))
}

fn rgb_of(c: Color) -> [u8; 3] {
    [c.r, c.g, c.b]
}

// ---------- 渲染 ----------

fn install(ui: &mut UiMain) {
    let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 0)));
    ui.set_text_engine(engine);
}

/// 一棵空界面树：装上系统符号包；`with_engine` 时装上矢量文字引擎（否则文字走点阵）。
fn tree(w: u32, h: u32, with_engine: bool) -> UiMain {
    let mut ui = UiMain::new(w, h);
    ui.set_symbol_pack(PACK).unwrap();
    if with_engine {
        install(&mut ui);
    }
    ui
}

/// 格的内容锚：根 → 满幅页面底色 → 留白 20 → 纵列（间距 12，左贴）。
fn anchor(ui: &mut UiMain) -> NodeId {
    let root = ui.root();
    let (w, h) = ui.viewport();
    let _bg = ui.add(root, rect(theme::BG_PAGE, Some(w), Some(h))).unwrap();
    let p = ui.add(root, pad(20)).unwrap();
    ui.add(p, col(12, CrossAlign::Start)).unwrap()
}

/// 一帧画出来（字形存储那一路）：帧缓冲先铺成页面底色（应用示例的帧循环同形——全帧清成
/// `theme::BG_PAGE`）。
fn paint(ui: &mut UiMain) -> Vec<u8> {
    let (w, h) = ui.viewport();
    let (w, h) = (w as usize, h as usize);
    let stride = w * 4;
    let desc = TextureDesc::new(w, h, stride, TextureFormat::Rgbx).unwrap();
    let bg = desc.format().pack(theme::BG_PAGE.r, theme::BG_PAGE.g, theme::BG_PAGE.b).to_le_bytes();
    let mut fb = vec![0u8; stride * h];
    for px in fb.chunks_exact_mut(4) {
        px.copy_from_slice(&bg);
    }
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 4096].into_boxed_slice());
    let bytes: &'static mut [u8] = Box::leak(vec![0u8; 1 << 20].into_boxed_slice());
    let records: &'static mut [MaskRef] =
        Box::leak(vec![MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; 4096].into_boxed_slice());
    let mut enc = CommandEncoder::new();
    ui.paint_text(scr, TextScratch { bytes, glyphs: records }, &mut enc);
    let dl = enc.finish();
    Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::new(LoadOp::Load, StoreOp::Store, None)).unwrap();
    fb
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn bounds(ui: &UiMain, node: NodeId) -> Rect {
    let b = ui.bounds(node).unwrap();
    (b.x, b.y, b.w, b.h)
}

// ---------- 量具：着墨画像（tools/gui8-smoke.py 的 ink_profile 同一个定义） ----------

/// 矩形 `x,y,w,h`（界面坐标）。
type Rect = (i32, i32, i32, i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Ink {
    px: usize,
    /// 底色（矩形里最多的那种颜色）占的千分比。
    bg_share_pm: usize,
    /// 着墨像素：与底色任一通道差大于 16。
    ink: usize,
    /// 着墨像素里的过渡色：离底色的通道差不到最深那个的九成。
    mid: usize,
    /// 着墨像素里不同颜色的个数。
    kinds: usize,
    /// 有墨的列段数：被至少一整列无墨隔开的连续有墨列。
    runs: usize,
}

/// 一块样张的下限：着墨像素、过渡色千分比、过渡色像素数（零 = 不要求）、着墨的颜色数、
/// 有墨的列段数（`None` = 不要求）。
#[derive(Debug, Clone, Copy)]
struct Floor {
    ink: usize,
    mid_pm: usize,
    mid_px: usize,
    kinds: usize,
    runs: Option<usize>,
}

/// 一行文字的通用下限（列段数按行另给）。宿主上量到的：着墨 1397 到 5761 像素、过渡色占 457 到
/// 906 个千分比、着墨颜色 185 到 215 种——下限取三分之一到五分之一。
const TEXT: Floor = Floor { ink: 400, mid_pm: 150, mid_px: 0, kinds: 40, runs: None };

/// 一枚符号的下限：着墨像素按尺寸另给。横平竖直的符号（加号）本来就没有几处过渡色——宿主上量到
/// 48 像素档六枚是着墨 210 到 912 像素、过渡色 8 到 160 个、着墨颜色 3 到 27 种；阈值化之后过渡色
/// 是零、颜色只剩一种。单枚只要求「有过渡色、不止一种颜色」，六枚合起来另求和。
const fn icon_floor(ink: usize) -> Floor {
    Floor { ink, mid_pm: 0, mid_px: 4, kinds: 2, runs: None }
}

/// 一排符号合起来的下限：着墨颜色种数之和、过渡色像素数之和。
const ICON_ROW: (usize, usize) = (12, 40);

/// 应用示例首屏上样张的下限——与 `tools/gui8-smoke.py` 的 `TEXT_INK_MIN` 同值（真屏上冒烟按它判）。
const SMOKE_ZH: Floor = Floor { ink: 1500, mid_pm: 150, mid_px: 0, kinds: 40, runs: Some(9) };
const SMOKE_MIXED: Floor = Floor { ink: 1500, mid_pm: 150, mid_px: 0, kinds: 40, runs: Some(14) };
const SMOKE_SMALL: Floor = Floor { ink: 400, mid_pm: 150, mid_px: 0, kinds: 40, runs: Some(14) };
const SMOKE_ICON: Floor = icon_floor(100);

/// 底色至少占样张矩形的多大比例（千分比）：占得太少就是量到了别处——渐变上「过渡色」没有定义。
const BG_SHARE_MIN_PM: usize = 450;

/// 像素里的 (R, G, B)：Rgbx 的打包是 R<<16|G<<8|B，小端内存字节序 [B,G,R,X]——不写死，按格式问出来。
fn rgb(px: &[u8]) -> [u8; 3] {
    let v = TextureFormat::Rgbx.pack(0x01, 0x02, 0x03).to_le_bytes();
    let pos = |c: u8| (0..4).find(|&i| v[i] == c).unwrap();
    [px[pos(0x01)], px[pos(0x02)], px[pos(0x03)]]
}

fn depth(c: [u8; 3], bg: [u8; 3]) -> u32 {
    (0..3).map(|k| u32::from(c[k].abs_diff(bg[k]))).max().unwrap_or(0)
}

/// 矩形 `rect` 夹进 `w` 宽的画面后的 (x, y, 宽, 高)。
fn clipped(rect: Rect, w: usize, h: usize) -> (usize, usize, usize, usize) {
    let x0 = rect.0.max(0) as usize;
    let y0 = rect.1.max(0) as usize;
    let x1 = (i32::try_from(w).unwrap_or(i32::MAX).min(rect.0 + rect.2)).max(0) as usize;
    let y1 = (i32::try_from(h).unwrap_or(i32::MAX).min(rect.1 + rect.3)).max(0) as usize;
    (x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
}

/// 矩形里的着墨画像。
fn ink(fb: &[u8], w: usize, h: usize, rect: Rect) -> Ink {
    let (x, y, rw, rh) = clipped(rect, w, h);
    let mut out = Ink { px: rw * rh, bg_share_pm: 0, ink: 0, mid: 0, kinds: 0, runs: 0 };
    if rw == 0 || rh == 0 {
        return out;
    }
    let px = |i: usize, j: usize| -> [u8; 3] {
        let o = ((y + j) * w + x + i) * 4;
        rgb(&fb[o..o + 4])
    };
    let mut counts: HashMap<[u8; 3], usize> = HashMap::new();
    for j in 0..rh {
        for i in 0..rw {
            *counts.entry(px(i, j)).or_default() += 1;
        }
    }
    let (bg, bg_n) = counts.iter().max_by_key(|(_, n)| **n).map(|(&c, n)| (c, *n)).unwrap();
    let top = counts.keys().filter(|c| **c != bg).map(|c| depth(*c, bg)).max().unwrap_or(0);
    // 着墨分类：0 = 底或噪声（通道差不超过 16），1 = 过渡色，2 = 纯色。
    let class = |c: [u8; 3]| -> u8 {
        let d = depth(c, bg);
        if c == bg || d <= 16 {
            0
        } else if 10 * d >= 9 * top {
            2
        } else {
            1
        }
    };
    out.kinds = counts.keys().filter(|&&c| class(c) != 0).count();
    let mut col_ink = vec![false; rw];
    for j in 0..rh {
        for i in 0..rw {
            let k = class(px(i, j));
            if k != 0 {
                col_ink[i] = true;
                out.ink += 1;
                out.mid += usize::from(k == 1);
            }
        }
    }
    out.bg_share_pm = 1000 * bg_n / (rw * rh);
    out.runs = (0..rw).filter(|&i| col_ink[i] && (i == 0 || !col_ink[i - 1])).count();
    out
}

/// 把一块矩形（一行文字）里的墨迹按空列切成段，每段裁到自己的墨迹包围盒后当位图收进集合；
/// 返回（列段数，位图集合）。缺字符落成方框时，每一段都是同一个模子。
fn run_shapes(fb: &[u8], w: usize, h: usize, rect: Rect) -> (usize, HashMap<Vec<u8>, ()>) {
    let (x, y, rw, rh) = clipped(rect, w, h);
    let bg = rgb_of(theme::BG_PAGE);
    let is_ink = |i: usize, j: usize| {
        let o = ((y + j) * w + x + i) * 4;
        depth(rgb(&fb[o..o + 4]), bg) > 16
    };
    let mut col_ink = vec![false; rw];
    for i in 0..rw {
        for j in 0..rh {
            col_ink[i] |= is_ink(i, j);
        }
    }
    let mut shapes: HashMap<Vec<u8>, ()> = HashMap::new();
    let mut runs = 0usize;
    let mut start: Option<usize> = None;
    for i in 0..=rw {
        let on = i < rw && col_ink[i];
        if on {
            start = start.or(Some(i));
        } else if let Some(s) = start.take() {
            runs += 1;
            let (mut y0, mut y1) = (usize::MAX, 0usize);
            for j in 0..rh {
                if (s..i).any(|k| is_ink(k, j)) {
                    y0 = y0.min(j);
                    y1 = y1.max(j);
                }
            }
            let mut bits = Vec::with_capacity((i - s) * (y1 - y0 + 1));
            for j in y0..=y1 {
                for k in s..i {
                    bits.push(u8::from(is_ink(k, j)));
                }
            }
            shapes.insert(bits, ());
        }
    }
    (runs, shapes)
}

/// 几行文字合起来数：列段数相加，位图集合取并——返回（列段数，互不相同的段数）。
fn rows_shapes(fb: &[u8], w: usize, h: usize, rects: &[Rect]) -> (usize, usize) {
    let mut runs = 0;
    let mut shapes: HashMap<Vec<u8>, ()> = HashMap::new();
    for r in rects {
        let (n, s) = run_shapes(fb, w, h, *r);
        runs += n;
        shapes.extend(s);
    }
    (runs, shapes.len())
}

/// 一块样张的着墨画像过下限；不过就报出点名的原因。
fn check_ink(label: &str, ink: Ink, floor: Floor) -> Result<Ink, String> {
    if ink.px == 0 {
        return Err(format!("{label}: rect outside the frame"));
    }
    if ink.bg_share_pm < BG_SHARE_MIN_PM {
        return Err(format!("{label}: background covers only {}/1000 -- not on a flat background", ink.bg_share_pm));
    }
    if ink.ink < floor.ink {
        return Err(format!("{label}: only {} inked pixels -- no ink", ink.ink));
    }
    let mid_pm = 1000 * ink.mid / ink.ink;
    if mid_pm < floor.mid_pm {
        return Err(format!("{label}: transitional pixels only {mid_pm}/1000 of ink -- thresholded"));
    }
    if ink.mid < floor.mid_px {
        return Err(format!("{label}: only {} transitional pixels -- thresholded", ink.mid));
    }
    if ink.kinds < floor.kinds {
        return Err(format!("{label}: only {} colors among inked pixels -- thresholded", ink.kinds));
    }
    if let Some(min_runs) = floor.runs {
        if ink.runs < min_runs {
            return Err(format!("{label}: only {} inked column runs -- not a line of glyphs", ink.runs));
        }
    }
    Ok(ink)
}

fn nearest(c: [u8; 3], pal: &[[u8; 3]]) -> [u8; 3] {
    let mut best = pal[0];
    let mut best_d = u32::MAX;
    for p in pal {
        let d: u32 = (0..3).map(|k| u32::from(c[k].abs_diff(p[k])).pow(2)).sum();
        if d < best_d {
            best_d = d;
            best = *p;
        }
    }
    best
}

/// 把画面阈值化：每个像素归到离它最近的三种颜色之一（页面底色、主墨、次墨）。阈值化的渲染
/// 就是这个样子——一处过渡色也没有，着墨像素里只剩一两种颜色。
fn binarize(fb: &[u8]) -> Vec<u8> {
    let t = Tokens::pick(Theme::Light);
    let pal = [rgb_of(theme::BG_PAGE), rgb_of(t.font_primary), rgb_of(t.font_secondary)];
    let mut out = fb.to_vec();
    for px in out.chunks_exact_mut(4) {
        let c = nearest(rgb(px), &pal);
        let v = TextureFormat::Rgbx.pack(c[0], c[1], c[2]).to_le_bytes();
        px.copy_from_slice(&v);
    }
    out
}

/// 把一块矩形抹成页面底色。
fn erase(fb: &mut [u8], w: usize, h: usize, rect: Rect) {
    let (x, y, rw, rh) = clipped(rect, w, h);
    let bg = TextureFormat::Rgbx.pack(theme::BG_PAGE.r, theme::BG_PAGE.g, theme::BG_PAGE.b).to_le_bytes();
    for j in y..y + rh {
        for i in x..x + rw {
            fb[(j * w + i) * 4..(j * w + i) * 4 + 4].copy_from_slice(&bg);
        }
    }
}

// ---------- 探针行（gallery::text_probe_line 的读法——tools/gui8-smoke.py 的 parse_text_probe 同律） ----------

#[derive(Debug, Clone, PartialEq, Eq)]
struct Probe {
    zh: Rect,
    mixed: Rect,
    small: Rect,
    icons: Vec<Rect>,
    glyphs: usize,
    missing: usize,
    blank: usize,
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn nums(v: &str, n: usize) -> Option<Vec<i32>> {
    let parts: Vec<&str> = v.split(',').collect();
    if parts.len() != n || !parts.iter().all(|p| digits(p)) {
        return None;
    }
    parts.iter().map(|p| p.parse::<i32>().ok()).collect()
}

fn parse_probe(line: &str) -> Option<Probe> {
    let rest = line.strip_prefix("appdemo: text probe ")?;
    let mut f: HashMap<&str, &str> = HashMap::new();
    for tok in rest.split(' ') {
        let (k, v) = tok.split_once('=')?;
        if v.is_empty() || f.insert(k, v).is_some() {
            return None;
        }
    }
    if f.len() != 7 {
        return None;
    }
    let count = |k: &str| -> Option<usize> {
        let v = *f.get(k)?;
        digits(v).then(|| v.parse().ok()).flatten()
    };
    let rect_of = |k: &str| -> Option<Rect> {
        let n = nums(*f.get(k)?, 4)?;
        Some((n[0], n[1], n[2], n[3]))
    };
    let zh = rect_of("zh")?;
    let mixed = rect_of("mixed")?;
    let small = rect_of("small")?;
    if zh.2 <= 0 || zh.3 <= 0 || mixed.2 <= 0 || mixed.3 <= 0 || small.2 <= 0 || small.3 <= 0 {
        return None;
    }
    let ic = nums(*f.get("icons")?, 6)?;
    if ic[2] <= 0 || ic[3] <= 0 || ic[4] <= 0 || !(2..=16).contains(&ic[5]) {
        return None;
    }
    let icons = (0..ic[5] as usize).map(|i| (ic[0] + i as i32 * ic[4], ic[1], ic[2], ic[3])).collect();
    Some(Probe { zh, mixed, small, icons, glyphs: count("glyphs")?, missing: count("missing")?, blank: count("blank")? })
}

/// 探针行的读数：字形够多、缺字符零、空白字零（`tools/gui8-smoke.py` 的 `TEXT_GLYPHS_MIN` 同值）。
fn check_probe(p: &Probe) -> Result<(), String> {
    if p.missing != 0 {
        return Err(format!("{} glyphs map to gid 0 (missing)", p.missing));
    }
    if p.blank != 0 {
        return Err(format!("{} glyphs rasterize with no ink (blank)", p.blank));
    }
    if p.glyphs < 60 {
        return Err(format!("only {} glyphs (< 60)", p.glyphs));
    }
    Ok(())
}

// ---------- 格表 ----------

/// 要量的一块：节点与它的下限。
#[derive(Debug, Clone, Copy)]
struct Block {
    node: NodeId,
    floor: Floor,
}

struct CellDef {
    name: &'static str,
    w: u32,
    h: u32,
    build: fn(&mut UiMain, NodeId) -> Vec<Block>,
}

fn build_text_cjk(ui: &mut UiMain, c: NodeId) -> Vec<Block> {
    let t = Tokens::pick(Theme::Light);
    let rows = [
        (t.font_primary, FontSize::S24x48, zh_line(), Floor { runs: Some(9), ..TEXT }),
        (t.font_primary, FontSize::S16x32, mixed_line(), Floor { runs: Some(14), ..TEXT }),
        (t.font_secondary, FontSize::S8x16, small_line(), Floor { runs: Some(14), ..TEXT }),
        (t.font_secondary, FontSize::S16x32, punct_line(), Floor { runs: Some(10), ..TEXT }),
    ];
    rows.iter()
        .map(|&(fg, scale, bytes, floor)| Block { node: ui.add(c, text(fg, scale, bytes)).unwrap(), floor })
        .collect()
}

fn build_text_grid(ui: &mut UiMain, c: NodeId) -> Vec<Block> {
    let t = Tokens::pick(Theme::Light);
    grid_rows()
        .iter()
        .map(|&bytes| {
            let floor = Floor { runs: Some(GRID_ROW_RUNS), ..TEXT };
            Block { node: ui.add(c, text(t.font_primary, FontSize::S16x32, bytes)).unwrap(), floor }
        })
        .collect()
}

/// 每行十二个汉字里至少有几段墨（两个字挨在一起会并成一段；宿主上量到四行是 12、10、11、10 段）。
const GRID_ROW_RUNS: usize = 9;

fn build_text_latin(ui: &mut UiMain, c: NodeId) -> Vec<Block> {
    let t = Tokens::pick(Theme::Light);
    // 同一句话落在四个横向亚像素相位上（留白 0 到 3 像素逐行错开）：每个相位各是一张蒙版。
    (0..4u32)
        .map(|k| {
            let p = ui.add(c, pad(k)).unwrap();
            Block { node: ui.add(p, text(t.font_primary, FontSize::S16x32, LATIN_LINE)).unwrap(), floor: TEXT }
        })
        .collect()
}

fn build_symbols(ui: &mut UiMain, c: NodeId) -> Vec<Block> {
    let t = Tokens::pick(Theme::Light);
    let all = [
        icons::BACK,
        icons::CHECK,
        icons::ADD,
        icons::REFRESH,
        icons::HOME,
        icons::GRID,
        icons::SETTINGS,
        icons::STAR,
        icons::TRASH,
        icons::FLASH,
        icons::FLIP,
        icons::GLOBE,
        icons::STAR_OUTLINE,
    ];
    // 系统符号包只有 24、48、72 三档原生尺寸（`tools/gensymbols.py`），不做运行期缩放——请求别的
    // 尺寸什么也不画。三档都入格；48 与 72 两档各分两行。
    let mut rows: Vec<(&[u16], u32, usize)> = Vec::new();
    for (ids, px, min_ink) in [
        (&all[..], 24u32, 25usize),
        (&all[..7], 48, 100),
        (&all[7..], 48, 100),
        (&all[..6], 72, 200),
        (&all[6..], 72, 200),
    ] {
        rows.push((ids, px, min_ink));
    }
    let mut out = Vec::new();
    let mut firsts: Vec<usize> = Vec::new();
    for (ids, px, min_ink) in rows {
        firsts.push(out.len());
        let r = ui.add(c, row(16)).unwrap();
        for id in ids {
            out.push(Block { node: ui.add(r, icon(*id, t.font_primary, px)).unwrap(), floor: icon_floor(min_ink) });
        }
    }
    firsts.push(out.len());
    SYMBOL_ROWS.with(|rows| *rows.borrow_mut() = firsts);
    out
}

thread_local! {
    /// 符号格里每一行第一块的下标（末尾多一个 = 块数）——按行求和用。
    static SYMBOL_ROWS: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

const CELLS: &[CellDef] = &[
    CellDef { name: "text_cjk", w: 720, h: 300, build: build_text_cjk },
    CellDef { name: "text_cjk_grid", w: 720, h: 250, build: build_text_grid },
    CellDef { name: "text_latin_phases", w: 720, h: 250, build: build_text_latin },
    CellDef { name: "symbols_native_sizes", w: 720, h: 360, build: build_symbols },
];

// 应用示例画廊的首屏两块：(格名, 视口宽, 视口高)。
const APPDEMO_SCREENS: [(&str, u32, u32); 2] = [("appdemo_first_800x512", 800, 512), ("appdemo_first_1080x1668", 1080, 1668)];

/// 金样哈希（首建回填——改视觉或引擎即红：设 `GALLERY_TEXT_DUMP` 取新值与新画面，核过差异再钉）。
fn golden(name: &str) -> u64 {
    match name {
        "text_cjk" => 0x7cb3_44b4_a0e3_ac3c,
        "text_cjk_grid" => 0x72d8_aea8_9b88_6486,
        "text_latin_phases" => 0xa108_590c_3c14_2515,
        "symbols_native_sizes" => 0x74fa_0c45_fe13_34e9,
        "appdemo_first_800x512" => 0x83ba_a017_44e0_195e,
        "appdemo_first_1080x1668" => 0xd81f_2a5d_238f_c34c,
        _ => panic!("no such cell: {name}"),
    }
}

fn build_appdemo(vw: u32, vh: u32, with_engine: bool) -> (UiMain, appdemo_gallery::Gallery) {
    static TEXT_METRICS: ProportionalTextMetrics = ProportionalTextMetrics;
    let mut ui = UiMain::new(vw, vh);
    ui.set_text_metrics(&TEXT_METRICS);
    if with_engine {
        install(&mut ui);
    }
    ui.set_symbol_pack(PACK).unwrap();
    ui.set_icon_source(&appdemo_gallery::ICONS);
    let g = appdemo_gallery::build_all(&mut ui).unwrap();
    (ui, g)
}

/// 还能往树里再加几个节点（节点帽 512 减去已用）。
fn spare_nodes(ui: &mut UiMain) -> usize {
    let root = ui.root();
    let mut n = 0;
    while ui.add(root, rect(theme::BG_PAGE, Some(1), Some(1))).is_ok() {
        n += 1;
    }
    n
}

fn write_ppm(path: &std::path::Path, w: usize, h: usize, fb: &[u8]) {
    let mut body = format!("P6\n{w} {h}\n255\n").into_bytes();
    for px in fb.chunks_exact(4) {
        let c = rgb(px);
        body.extend_from_slice(&c);
    }
    std::fs::write(path, body).unwrap();
}

/// 应用示例首屏的样张逐块量：三行文字、六枚符号，都在顶栏之下的首屏里。返回不过的地方（空 = 全过）。
fn appdemo_sample_errors(name: &str, ui: &UiMain, g: &appdemo_gallery::Gallery, fb: &[u8]) -> Vec<String> {
    let (vw, vh) = ui.viewport();
    let (w, h) = (vw as usize, vh as usize);
    let s = g.samples;
    let mut blocks: Vec<(String, Rect, Floor)> = [
        ("zh line", bounds(ui, s.zh), SMOKE_ZH),
        ("mixed line", bounds(ui, s.mixed), SMOKE_MIXED),
        ("small line", bounds(ui, s.small), SMOKE_SMALL),
    ]
    .into_iter()
    .map(|(lab, r, floor)| (lab.to_string(), r, floor))
    .collect();
    blocks.extend(s.symbols.iter().enumerate().map(|(i, &n)| (format!("symbol #{}", i + 1), bounds(ui, n), SMOKE_ICON)));
    let mut red: Vec<String> = Vec::new();
    let mut icons: Vec<Ink> = Vec::new();
    for (label, r, floor) in &blocks {
        let label = format!("{name} {label}");
        if !(r.0 >= 0 && r.1 >= pattern::TOPBAR_H as i32 && r.0 + r.2 <= vw as i32 && r.1 + r.3 <= vh as i32) {
            red.push(format!("{label} at {r:?} is not on the first screen (viewport {vw}x{vh}, below the top bar)"));
            continue;
        }
        let got = ink(fb, w, h, *r);
        if verbose() {
            eprintln!("ink {label} {r:?} floor {floor:?}: {got:?}");
        }
        if floor.kinds == SMOKE_ICON.kinds && floor.ink == SMOKE_ICON.ink {
            icons.push(got);
        }
        if let Err(e) = check_ink(&label, got, *floor) {
            red.push(format!("{e} (ink {got:?})"));
        }
    }
    // 六枚符号合起来：横平竖直的符号单枚没几处过渡色，一排合起来才看得出符号包是不是被阈值化了。
    let (kinds, mid): (usize, usize) = icons.iter().fold((0, 0), |(k, m), i| (k + i.kinds, m + i.mid));
    if kinds < ICON_ROW.0 || mid < ICON_ROW.1 {
        red.push(format!("{name}: the six symbols together have only {kinds} colors and {mid} transitional pixels -- thresholded"));
    }
    red
}

fn check_appdemo_samples(name: &str, ui: &UiMain, g: &appdemo_gallery::Gallery, fb: &[u8]) {
    let red = appdemo_sample_errors(name, ui, g, fb);
    assert!(red.is_empty(), "{name}: {} samples below their floors:\n{}", red.len(), red.join("\n"));
}

// ---------- 测试 ----------

/// 设了 `GALLERY_TEXT_VERBOSE` 就把每块的着墨画像打到标准错误（标定下限用）。
fn verbose() -> bool {
    std::env::var_os("GALLERY_TEXT_VERBOSE").is_some()
}

/// 各格的金样哈希与性质断言。
#[test]
fn gallery_text_cells_are_golden_and_antialiased() {
    for c in CELLS {
        let mut ui = tree(c.w, c.h, true);
        let a = anchor(&mut ui);
        let blocks = (c.build)(&mut ui, a);
        ui.layout();
        let fb = paint(&mut ui);
        assert_eq!(fnv1a(&fb), golden(c.name), "cell {} pixel drift -- re-pin after a deliberate visual/engine change (see the file header)", c.name);
        let (w_px, h) = (c.w as usize, c.h as usize);
        let (w, h) = (w_px, h);
        let mut red: Vec<String> = Vec::new();
        for (i, b) in blocks.iter().enumerate() {
            let r = bounds(&ui, b.node);
            let got = ink(&fb, w, h, r);
            if verbose() {
                eprintln!("ink {} block {i} {r:?} floor {:?}: {got:?}", c.name, b.floor);
            }
            if let Err(e) = check_ink(&format!("{} block {i} {r:?}", c.name), got, b.floor) {
                red.push(format!("{e} (ink {got:?})"));
            }
        }
        if c.name == "symbols_native_sizes" {
            // 每一行符号合起来：横平竖直的符号单枚没几处过渡色，一排合起来才看得出符号包是不是被阈值化了。
            let firsts = SYMBOL_ROWS.with(|r| r.borrow().clone());
            for (k, w) in firsts.windows(2).enumerate() {
                let (kinds, mid): (usize, usize) = blocks[w[0]..w[1]]
                    .iter()
                    .map(|b| ink(&fb, w_px, h, bounds(&ui, b.node)))
                    .fold((0, 0), |(k, m), i| (k + i.kinds, m + i.mid));
                if kinds < ICON_ROW.0 || mid < ICON_ROW.1 {
                    red.push(format!("{} symbol row {k}: only {kinds} colors and {mid} transitional pixels together -- thresholded", c.name));
                }
            }
        }
        if c.name == "text_cjk_grid" {
            // 每个汉字各有其形：四十八个字互不相同，按空列切出来的段没有两段是一个模子。
            let rects: Vec<Rect> = blocks.iter().map(|b| bounds(&ui, b.node)).collect();
            let (runs, shapes) = rows_shapes(&fb, w, h, &rects);
            if verbose() {
                for (k, r) in rects.iter().enumerate() {
                    let (n, sh) = run_shapes(&fb, w, h, *r);
                    eprintln!("runs row {k} {r:?}: {n} runs, {} shapes", sh.len());
                }
            }
            assert!(runs >= grid_rows().len() * GRID_ROW_RUNS, "runs {runs}");
            assert_eq!(shapes, runs, "{} of the ink runs share a shape", runs - shapes);
        }
        assert!(red.is_empty(), "cell {}: {} samples below their floors:\n{}", c.name, red.len(), red.join("\n"));
    }
}

/// 应用示例画廊的首屏：金样哈希；样张都在首屏里、逐块过下限；探针行读得出、读数不缺字；节点帽留有余量。
#[test]
fn appdemo_first_screen_is_golden_and_its_samples_paint() {
    for (name, vw, vh) in APPDEMO_SCREENS {
        let (mut ui, g) = build_appdemo(vw, vh, true);
        let fb = paint(&mut ui);
        assert_eq!(fnv1a(&fb), golden(name), "cell {name} pixel drift -- re-pin after a deliberate visual/engine change (see the file header)");
        check_appdemo_samples(name, &ui, &g, &fb);
        // 探针行：窗口原点取冒烟形的 (0, 44)，位置 = 节点界平移到屏上坐标。
        let line = appdemo_gallery::text_probe_line(&mut ui, &g.samples, 0, 44);
        let p = parse_probe(&line).unwrap_or_else(|| panic!("probe line unreadable: {line}"));
        check_probe(&p).unwrap_or_else(|e| panic!("{name} probe readings: {e} ({line})"));
        let shift = |mut r: Rect| {
            r.1 += 44;
            r
        };
        assert_eq!((p.zh, p.mixed, p.small), (shift(bounds(&ui, g.samples.zh)), shift(bounds(&ui, g.samples.mixed)), shift(bounds(&ui, g.samples.small))));
        let icons: Vec<Rect> = g.samples.symbols.iter().map(|&n| shift(bounds(&ui, n))).collect();
        assert_eq!(p.icons, icons, "icon rects from (first + stride) must equal each icon node's bounds");
        let spare = spare_nodes(&mut ui);
        if verbose() {
            eprintln!("spare nodes {name}: {spare}");
        }
        assert!(spare >= 8, "{name}: only {spare} nodes left under the gallery's node cap -- free nodes before adding more");
    }
}

/// 量具的负样本：同一格画面阈值化、抹掉一个字、整行抹掉、汉字全换成同一个字——断言必须报出点名的原因。
#[test]
fn the_ruler_goes_red_on_broken_pictures() {
    const W: u32 = 720;
    const H: u32 = 250;
    let mut ui = tree(W, H, true);
    let a = anchor(&mut ui);
    let blocks = build_text_grid(&mut ui, a);
    ui.layout();
    let fb = paint(&mut ui);
    let (w, h) = (W as usize, H as usize);
    let rects: Vec<Rect> = blocks.iter().map(|b| bounds(&ui, b.node)).collect();
    let floor = blocks[0].floor;
    // 绿：每一行都过下限，列段数一行一个真值（原画面每行十二段上下）。
    for r in &rects {
        let own = Floor { runs: Some(ink(&fb, w, h, *r).runs), ..floor };
        check_ink("original", ink(&fb, w, h, *r), own).unwrap();
    }
    // 严格下限：第一行的列段数不许比原画面少——少一段就是少一个字。
    let strict = Floor { runs: Some(ink(&fb, w, h, rects[0]).runs), ..floor };
    let red = |what: &str, got: Result<Ink, String>, needle: &str| match got {
        Ok(got) => panic!("{what} should be red, passed: {got:?}"),
        Err(e) => assert!(e.contains(needle), "{what} is red for the wrong reason -- message lacks {needle:?}: {e}"),
    };

    // 阈值化：每个像素归到底色或墨色，过渡色一处不剩。
    let bin = binarize(&fb);
    for r in &rects {
        red("binarized", check_ink("binarized picture", ink(&bin, w, h, *r), floor), "thresholded");
    }
    let (runs, shapes) = rows_shapes(&bin, w, h, &rects);
    assert!(shapes >= runs - 1, "binarizing must not change glyph shapes ({shapes}/{runs})");

    // 抹掉一个字：第一行第四个字的格（行宽十二等分）连左右各让几列一起抹成底色——列段少一。
    let mut erased = fb.clone();
    let first = rects[0];
    let cell_w = first.2 / 12;
    erase(&mut erased, w, h, (first.0 + cell_w * 3 - 4, first.1, cell_w + 8, first.3));
    red("one glyph erased", check_ink("row with a glyph erased", ink(&erased, w, h, first), strict), "not a line of glyphs");

    // 整行抹掉：没有墨。
    let mut blank = fb.clone();
    erase(&mut blank, w, h, rects[1]);
    red("row erased", check_ink("erased row", ink(&blank, w, h, rects[1]), floor), "no ink");

    // 汉字全换成同一个字：四十八段墨迹是同一个模子。
    let mut same = tree(W, H, true);
    let c = anchor(&mut same);
    let same_bytes: Vec<u8> = grid_rows()[0][..3].repeat(12); // the first glyph of the grid, twelve times
    let mut same_blocks: Vec<NodeId> = Vec::new();
    for _ in 0..4 {
        same_blocks.push(same.add(c, text(Tokens::pick(Theme::Light).font_primary, FontSize::S16x32, &same_bytes)).unwrap());
    }
    same.layout();
    let fb_same = paint(&mut same);
    let same_rects: Vec<Rect> = (0..4).map(|k| bounds(&same, same_blocks[k])).collect();
    let (runs, shapes) = rows_shapes(&fb_same, w, h, &same_rects);
    assert!(runs >= 4 * GRID_ROW_RUNS, "the same glyph should still paint four rows: {runs}");
    assert_eq!(shapes, 1, "48 copies of one glyph should be one shape, got {shapes}");
}

/// 不装文字引擎（文字走点阵）时：探针返不出读数；应用示例首屏的汉字行过不了下限。
#[test]
fn bitmap_text_goes_red() {
    let mut plain = tree(64, 64, false);
    assert!(plain.text_probe(zh_line(), 2).is_none(), "probe must return None without the engine");

    let (mut ui, g) = build_appdemo(800, 512, false);
    let fb = paint(&mut ui);
    let line = appdemo_gallery::text_probe_line(&mut ui, &g.samples, 0, 44);
    let p = parse_probe(&line).unwrap_or_else(|| panic!("probe line unreadable: {line}"));
    assert!(check_probe(&p).is_err(), "probe readings must fail under the bitmap engine: {p:?}");
    for (label, node, floor) in [("zh line", g.samples.zh, SMOKE_ZH), ("mixed line", g.samples.mixed, SMOKE_MIXED)] {
        let got = ink(&fb, 800, 512, bounds(&ui, node));
        assert!(check_ink(label, got, floor).is_err(), "under bitmap text {label} must fail its floor, passed: {got:?}");
    }
}

/// 探针读数（`Ui::text_probe`）：三样都数得对——真字库里缺字符落零号；拿一个假引擎把三条路各走一遍。
#[test]
fn text_probe_counts_missing_and_blank_glyphs() {
    let mut ui = tree(64, 64, true);
    let rows = [(zh_line(), 2u8), (mixed_line(), 1), (small_line(), 0), (punct_line(), 1)];
    for (bytes, scale) in rows.iter().copied().chain(grid_rows().iter().map(|&b| (b, 1u8))) {
        let p = ui.text_probe(bytes, scale).unwrap();
        assert_eq!((p.missing, p.blank), (0, 0), "{}: {p:?}", String::from_utf8_lossy(bytes));
        assert!(p.glyphs >= 8, "{}: {p:?}", String::from_utf8_lossy(bytes));
    }
    // 字库子集里没有的字落到零号字形。
    let p = ui.text_probe(notdef_char(), 1).unwrap();
    assert!(p.missing >= 1, "{p:?}");
    // 空白字：要么不出字形，要么数进空白或零号。
    let p = ui.text_probe(IDEOGRAPHIC_SPACE, 1).unwrap();
    assert!(p.glyphs == 0 || p.blank + p.missing >= 1, "{p:?}");
    // 不是合法 UTF-8。
    assert!(ui.text_probe(&[0xFF, 0xFE, 0xFD], 1).is_none());

    // 假引擎：四个字形——有墨、零号、有号没墨、有墨。
    struct Mock {
        plan: Vec<(u32, bool)>,
        line: Vec<Placed>,
    }
    impl TextMetrics for Mock {
        fn measure(&self, _: &[u8], _: u8) -> (u32, u32) {
            (0, 0)
        }
    }
    impl TextEngine for Mock {
        fn shape(&mut self, _: &[u8], _: u8, _: i32, _: i32, _: &mut [u8]) -> Option<Shaped> {
            None
        }
        fn plan(&mut self, _: &[u8], _: u8, _: i32) -> Option<usize> {
            self.line = self
                .plan
                .iter()
                .enumerate()
                .map(|(i, (gid, _))| Placed { x: i as i32 * 10, key: GlyphKey { font: 0, gid: *gid, size: 28, phase: 0 } })
                .collect();
            Some(self.plan.len())
        }
        fn placed(&self, i: usize) -> Option<Placed> {
            self.line.get(i).copied()
        }
        fn raster(&mut self, key: GlyphKey, dst: &mut [u8]) -> Option<GlyphBox> {
            let has_ink = self.plan.iter().find(|(gid, _)| *gid == key.gid).map_or(false, |(_, k)| *k);
            dst[..16].fill(if has_ink { 255 } else { 0 });
            Some(GlyphBox { left: 0, top: 0, w: 4, h: 4 })
        }
    }
    let mock: &'static mut Mock = Box::leak(Box::new(Mock { plan: vec![(5, true), (0, false), (7, false), (9, true)], line: Vec::new() }));
    let mut ui = UiMain::new(64, 64);
    ui.set_text_engine(mock);
    assert_eq!(ui.text_probe(b"abcd", 1), Some(berry_ui::TextProbe { glyphs: 4, missing: 1, blank: 1 }));
}

/// 把各格画面（含应用示例首屏两块）落成 PPM 与一份带哈希的清单（只在设了 `GALLERY_TEXT_DUMP` 时写）。
#[test]
fn gallery_text_dump() {
    let Ok(dir) = std::env::var("GALLERY_TEXT_DUMP") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut tsv = String::from("name\tw\th\tfnv1a64\n");
    for c in CELLS {
        let mut ui = tree(c.w, c.h, true);
        let a = anchor(&mut ui);
        let blocks = (c.build)(&mut ui, a);
        ui.layout();
        let fb = paint(&mut ui);
        write_ppm(&dir.join(format!("{}.ppm", c.name)), c.w as usize, c.h as usize, &fb);
        tsv.push_str(&format!("{}\t{}\t{}\t{:016x}\n", c.name, c.w, c.h, fnv1a(&fb)));
        drop((ui, blocks));
    }
    for (name, vw, vh) in APPDEMO_SCREENS {
        let (mut ui, _g) = build_appdemo(vw, vh, true);
        let fb = paint(&mut ui);
        write_ppm(&dir.join(format!("{name}.ppm")), vw as usize, vh as usize, &fb);
        tsv.push_str(&format!("{}\t{}\t{}\t{:016x}\n", name, vw, vh, fnv1a(&fb)));
    }
    std::fs::write(dir.join("cells.tsv"), tsv).unwrap();
}
