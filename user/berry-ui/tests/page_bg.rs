//! 不透明页底配方（页面 Stack 首子 Rect，w/h None 吃满页）的宿主用例。
//!
//! files、settings、messages 三页的页骨架按 browser/contacts 的形建为
//! Stack[Rect{bg, w: None, h: None}, 内容层]：paint 按 damage 矩形走全树、
//! 只发可见叶——没有底色节点的页在增量帧（Load + damage 域）里空出来的
//! 区域无人补底、留旧像素；页底 Rect 与任何页域 damage 相交即被发射，把
//! 整片 damage 域先铺成页底色再画其上的内容。
//!
//! 纪律：确定性、断言值级、只用公共 API；对照组（同形页去掉页底 Rect）
//! 在同一套步骤下必须留残影——证明断言有牙。

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos, Rect as GfxRect};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_ui::damage::{DamageSet, RectI};
use berry_ui::desc::{ColProps, RectProps, ScrollProps, TextProps, TextStyle};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern;
use berry_ui::{NodeId, Props, TextBuf, UiMain, ViewKind, ViewSpec};

/// 页底色（theme light 档 bg_page）。
const BG: Color = Color { r: 0xF1, g: 0xF3, b: 0xF5 };
/// 卡面色。
const CARD: Color = Color { r: 0xFF, g: 0xFF, b: 0xFF };
/// 文字前景。
const FG: Color = Color { r: 0x10, g: 0x18, b: 0x28 };
/// 可清空的占位文案（7 字 × 8 = 56 像素宽，S8x16 一行 16 高）。
const LABEL: &[u8] = b"CLEARME";

fn word(c: Color) -> u32 {
    TextureFormat::Rgbx.pack(c.r, c.g, c.b)
}

fn rect_spec(bg: Color, w: Option<u32>, h: Option<u32>) -> ViewSpec {
    ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { bg, w, h, radius: 0 }) }
}

fn text_spec(text: &[u8]) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps { style: TextStyle { fg: FG, bg: None, scale: FontSize::S8x16, px_size: 0 }, text: TextBuf::new(text).unwrap() }),
    }
}

/// 一帧的落栅结果（命令表折成值——DisplayList 钉在调用方 scratch 的生命周期上）。
struct FrameInfo {
    drew: bool,
    damage: DamageSet,
    /// FillRect 序：(x, y, w, h, 色)。
    fills: Vec<(i32, i32, i32, i32, Color)>,
}

/// 跑一帧并经 soft 光栅落进 `fb`：`first` = 应用帧循环的 presented == 0 支
/// （整帧清到页底色）；否则 = Load + damage 包络的增量帧。
fn run_frame(ui: &mut UiMain, fb: &mut [u8], desc: &TextureDesc, first: bool) -> FrameInfo {
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let mut enc = CommandEncoder::new();
    let out = ui.render_frame(0, &mut scr, &mut enc);
    let dl = enc.finish();
    let pass = if first {
        PassDescriptor::clear(BG.r, BG.g, BG.b)
    } else {
        PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(envelope(&out.damage)))
    };
    Queue::new().submit(&dl, fb, desc, &pass).unwrap();
    let fills = dl
        .iter()
        .filter_map(|c| match c {
            Cmd::FillRect { rect, paint } => Some((rect.x, rect.y, rect.w, rect.h, paint.color)),
            _ => None,
        })
        .collect();
    FrameInfo { drew: out.drew, damage: out.damage, fills }
}

/// 帧循环的 damage 包络（files/settings/messages 的 damage_envelope 同形）。
fn envelope(dmg: &DamageSet) -> GfxRect {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for r in &dmg.rects[..dmg.count as usize] {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x.saturating_add(r.w));
        y1 = y1.max(r.y.saturating_add(r.h));
    }
    GfxRect::new(
        i32::try_from(x0).unwrap_or(0),
        i32::try_from(y0).unwrap_or(0),
        i32::try_from(x1.saturating_sub(x0)).unwrap_or(0).max(0),
        i32::try_from(y1.saturating_sub(y0)).unwrap_or(0).max(0),
    )
}

fn px(fb: &[u8], stride: usize, x: usize, y: usize) -> u32 {
    let off = y * stride + x * 4;
    u32::from_le_bytes([fb[off], fb[off + 1], fb[off + 2], fb[off + 3]])
}

/// 矩形域内等于 `c` 的像素个数。
fn count_color(fb: &[u8], stride: usize, r: &RectI, c: u32) -> usize {
    let mut n = 0usize;
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            if px(fb, stride, x as usize, y as usize) == c {
                n += 1;
            }
        }
    }
    n
}

/// damage 矩形集整体盖住 `r`（逐行逐列核对——不假设并集形状）。
fn covers(dmg: &DamageSet, r: &RectI) -> bool {
    for y in r.y..r.y + r.h {
        for x in r.x..r.x + r.w {
            let hit = dmg.rects[..dmg.count as usize].iter().any(|d| {
                x >= d.x as i32 && x < (d.x + d.w) as i32 && y >= d.y as i32 && y < (d.y + d.h) as i32
            });
            if !hit {
                return false;
            }
        }
    }
    true
}

/// 页骨架（files/settings 形）：root → Stack[页底 Rect（`with_bg` 时）, 内容
/// Col(w, h)]；内容 = [占位 Text, 卡片 Rect(w × 32)]。
struct Page {
    ui: UiMain,
    page: NodeId,
    bg: Option<NodeId>,
    text: NodeId,
    card: NodeId,
}

fn build_page(with_bg: bool, w: u32, h: u32) -> Page {
    let mut ui = UiMain::new(w, h);
    let root = ui.root();
    let page = pattern::stack(&mut ui, root).unwrap();
    let bg = if with_bg { Some(ui.add(page, rect_spec(BG, None, None)).unwrap()) } else { None };
    let col = ui
        .add(
            page,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps { gap: 0, w: Some(w), h: Some(h), cross: CrossAlign::Start }),
            },
        )
        .unwrap();
    let text = ui.add(col, text_spec(LABEL)).unwrap();
    let card = ui.add(col, rect_spec(CARD, Some(w), Some(32))).unwrap();
    ui.layout();
    Page { ui, page, bg, text, card }
}

// ---------- ① 撑满视口：两档视口与 NavHost 页形 ----------

#[test]
fn page_bg_fills_viewport_both_tiers() {
    // 竖屏大档（1080×1920 的内容带）与横屏紧凑档（800×600 的内容带）。
    for (w, h) in [(1088u32, 1668u32), (800, 556)] {
        let p = build_page(true, w, h);
        let bg = p.bg.expect("with_bg");
        assert_eq!(p.ui.kind_of(bg).unwrap(), ViewKind::Rect);
        assert_eq!(p.ui.bounds(p.page).unwrap(), RectI::new(0, 0, w as i32, h as i32), "页面 Stack 吃满视口 {w}×{h}");
        assert_eq!(p.ui.bounds(bg).unwrap(), RectI::new(0, 0, w as i32, h as i32), "页底 Rect 吃满视口 {w}×{h}");
        assert_eq!(p.ui.bounds(p.text).unwrap(), RectI::new(0, 0, 56, 16));
        assert_eq!(p.ui.bounds(p.card).unwrap(), RectI::new(0, 16, w as i32, 32));
    }
}

#[test]
fn page_bg_fills_viewport_in_navhost_page() {
    // messages 列表页形：root → Stack（NavHost 容器）→ Stack[页底, Scroll(None/
    // None), 铬层 Col(w, None)]——页 Stack 随父填充、页底吃满页。
    let (w, h) = (1088u32, 1668u32);
    let mut ui = UiMain::new(w, h);
    let root = ui.root();
    let nav = pattern::stack(&mut ui, root).unwrap();
    let page = pattern::stack(&mut ui, nav).unwrap();
    let bg = ui.add(page, rect_spec(BG, None, None)).unwrap();
    ui.add(
        page,
        ViewSpec { kind: ViewKind::Scroll, key: 0, props: Props::Scroll(ScrollProps { content_height: 0, offset_y: 0 }) },
    )
    .unwrap();
    ui.add(
        page,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps { gap: 0, w: Some(w), h: None, cross: CrossAlign::Stretch }),
        },
    )
    .unwrap();
    ui.layout();
    for n in [nav, page, bg] {
        assert_eq!(ui.bounds(n).unwrap(), RectI::new(0, 0, w as i32, h as i32));
    }
}

// ---------- ② 增量帧补底：清文之后旧字形不残留（对照组残留） ----------

fn clear_text_steps(with_bg: bool) -> (RectI, usize, usize, usize, usize, FrameInfo) {
    let (w, h) = (200u32, 120u32);
    let stride = (w * 4) as usize;
    let desc = TextureDesc::new(w as usize, h as usize, stride, TextureFormat::Rgbx).unwrap();
    let mut p = build_page(with_bg, w, h);
    let mut fb = vec![0u8; desc.need_bytes()];
    // 首帧（presented == 0 支：整帧清到页底色）。
    p.ui.wake(0);
    let f0 = run_frame(&mut p.ui, &mut fb, &desc, true);
    assert!(f0.drew);
    let tb = p.ui.bounds(p.text).unwrap();
    let cb = p.ui.bounds(p.card).unwrap();
    let ink0 = count_color(&fb, stride, &tb, word(FG));
    assert!(ink0 > 0, "首帧文字区应有字形墨迹");
    // 清文 → 增量帧（Load + damage 包络）。
    p.ui.set_text(p.text, b"").unwrap();
    p.ui.wake(1_000_000_000);
    let f1 = run_frame(&mut p.ui, &mut fb, &desc, false);
    assert!(f1.drew);
    assert!(!f1.damage.full, "清文是增量帧，不是整帧");
    assert!(covers(&f1.damage, &tb), "damage 须盖住旧文字界");
    let ink1 = count_color(&fb, stride, &tb, word(FG));
    let bg1 = count_color(&fb, stride, &tb, word(BG));
    let card1 = count_color(&fb, stride, &cb, word(CARD));
    (tb, ink0, ink1, bg1, card1, f1)
}

#[test]
fn page_bg_refills_emptied_text_on_incremental_frame() {
    let (tb, ink0, ink1, bg1, card1, f1) = clear_text_steps(true);
    // 增量帧的命令表里有页底 FillRect，其矩形盖住旧文字界。
    let fill = f1.fills.iter().find(|f| f.4 == BG).expect("增量帧里应有页底 FillRect");
    let (x, y, fw, fh) = (fill.0, fill.1, fill.2, fill.3);
    assert!(x <= tb.x && y <= tb.y && x + fw >= tb.x + tb.w && y + fh >= tb.y + tb.h, "页底 FillRect {x},{y} {fw}×{fh} 须盖住旧文字界 {tb:?}");
    // 像素：旧文字界内字形墨迹 0、整片页底色；卡片（damage 内外都一样）不变。
    assert_eq!(ink1, 0, "清文之后旧字形仍在（残影）");
    assert_eq!(bg1, tb.area() as usize, "旧文字界应整片回到页底色");
    assert_eq!(card1, (200 * 32) as usize, "卡片像素不变");
    let _ = ink0;
}

#[test]
fn page_without_bg_leaves_stale_pixels_on_incremental_frame() {
    // 对照：同形页去掉页底 Rect——同一套步骤下旧字形原样留在帧缓存里，
    // 且增量帧没有任何页底色的 FillRect（无人补底）。
    let (tb, ink0, ink1, bg1, _card1, f1) = clear_text_steps(false);
    assert!(!f1.fills.iter().any(|f| f.4 == BG), "没有页底节点的页不该有页底 FillRect");
    assert_eq!(ink1, ink0, "对照：旧字形墨迹原样留着");
    assert_eq!(bg1, tb.area() as usize - ink0, "对照：旧文字界只剩首帧留下的页底色与残字");
}
