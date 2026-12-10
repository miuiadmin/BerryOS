//! 文字的有效字号与行框（`berry_ui::metrics::TextEm`）：四档文字在用户字号比例下 em、字格高、基线
//! 三样同乘比例，连续像素文字按 em 推行框；布局、落笔与输入框一族的行框同吃这一份。
//!
//! 钉住的那个回归：HD 档 `S32x48`（em 34、字格高 48）在比例 105% 时行框曾从 48 缩到 41。
//!
//! 纪律：全部断言值级、只用公共 API；字符串字面量限 ASCII（开机日志字形门）。

use std::sync::atomic::{AtomicI32, AtomicU16, AtomicU8, Ordering};

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos};
use berry_gfx::font::FontSize;
use berry_ui::desc::{ColProps, InputKind, InputProps, Props, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::metrics::{
    baseline_for_em, line_height_for_em, scale_permille_px, Shaped, TextEm, TextEngine, TextMetrics,
};
use berry_ui::{Density, UiMain};

const FG: Color = Color { r: 0x1A, g: 0x1A, b: 0x1A };

/// 四档字号的原值：em、字格高、基线。
const TIERS: [(FontSize, u32, u32, i32); 4] = [
    (FontSize::S8x16, 14, 16, 13),
    (FontSize::S16x32, 28, 32, 26),
    (FontSize::S24x48, 42, 48, 39),
    (FontSize::S32x48, 34, 48, 38),
];
const SCALES: [u16; 9] = [800, 900, 950, 1000, 1050, 1100, 1300, 1500, 2000];

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn text(style: TextStyle, bytes: &'static [u8]) -> ViewSpec {
    vspec(ViewKind::Text, Props::Text(TextProps { style, text: TextBuf::new(bytes).unwrap() }))
}

/// 四档点阵的字格宽。
fn cell_w(scale: FontSize) -> u32 {
    match scale {
        FontSize::S8x16 => 8,
        FontSize::S16x32 => 16,
        FontSize::S24x48 => 24,
        FontSize::S32x48 => 32,
    }
}

fn font_of(scale: u8) -> FontSize {
    match scale {
        0 => FontSize::S8x16,
        1 => FontSize::S16x32,
        2 => FontSize::S24x48,
        _ => FontSize::S32x48,
    }
}

macro_rules! engine_metrics {
    ($name:ident) => {
        /// 引擎形的度量：宽 = 字数 × em / 2；行框取有效字号自带的行框。
        impl TextMetrics for $name {
            fn measure(&self, text: &[u8], scale: u8) -> (u32, u32) {
                let font = font_of(scale);
                (text.len() as u32 * font.cell_w() as u32, font.cell_h() as u32)
            }

            fn measure_px(&self, text: &[u8], em_px: u16) -> (u32, u32) {
                (text.len() as u32 * u32::from(em_px) / 2, line_height_for_em(em_px))
            }

            fn measure_em(&self, text: &[u8], em: TextEm) -> (u32, u32) {
                (self.measure_px(text, em.em).0, em.line_h)
            }
        }
    };
}

struct EngineMetrics;
engine_metrics!(EngineMetrics);

#[test]
fn tier_values_scale_em_cell_and_baseline_together() {
    for (scale, em, cell, baseline) in TIERS {
        let at = |fs| TextEm::tier(scale, fs);
        assert_eq!(at(1000), TextEm { em: em as u16, line_h: cell, baseline }, "{scale:?} at 100% is the tier itself");
        assert_eq!(at(2000), TextEm { em: (em * 2) as u16, line_h: cell * 2, baseline: baseline * 2 });
        for fs in SCALES {
            let t = at(fs);
            assert_eq!(u32::from(t.em), scale_permille_px(em, fs), "{scale:?} at {fs}: em");
            assert_eq!(t.line_h, scale_permille_px(cell, fs), "{scale:?} at {fs}: line box");
            assert_eq!(t.baseline as u32, scale_permille_px(baseline as u32, fs), "{scale:?} at {fs}: baseline");
        }
    }
    // The regression this replaced: the HD box used to jump from 48 to 41 at 105%.
    assert_eq!(TextEm::tier(FontSize::S32x48, 1050), TextEm { em: 36, line_h: 50, baseline: 40 });
    // Continuous px text derives its box from the em.
    let px = TextEm::px(34);
    assert_eq!((px.em, px.line_h, px.baseline), (34, 39, 32));
    assert_eq!((px.line_h, px.baseline), (line_height_for_em(34), baseline_for_em(34)));
}

#[test]
fn tier_text_boxes_scale_with_the_scale_and_never_shrink() {
    for (scale, _, cell, _) in TIERS {
        let mut heights = Vec::new();
        for fs in SCALES {
            let mut ui = UiMain::new(1080, 1920);
            ui.set_density(Density::THREE);
            ui.set_text_metrics(&EngineMetrics);
            ui.set_font_scale(fs);
            let root = ui.root();
            let node = ui.add(root, text(TextStyle::new(FG, scale), b"12")).unwrap();
            ui.layout();
            let b = ui.bounds(node).unwrap();
            assert_eq!(b.h as u32, scale_permille_px(cell, fs), "{scale:?} at {fs}: the tier box scales with the scale");
            // Width: at 100% the legacy tier measure (two bitmap cells); under a scale the em measure (two em halves).
            let want_w = if fs == 1000 { 2 * cell_w(scale) } else { u32::from(TextEm::tier(scale, fs).em) };
            assert_eq!(b.w as u32, want_w, "{scale:?} at {fs}: width is measured at the scaled em");
            heights.push(b.h);
        }
        assert!(heights.windows(2).all(|w| w[0] <= w[1]), "{scale:?}: the box never shrinks when the scale grows: {heights:?}");
        assert_eq!(heights[3], cell as i32, "{scale:?}: at 100% the box is the tier cell");
    }
}

#[test]
fn default_scale_tier_text_keeps_the_legacy_boxes_without_an_engine() {
    // 100%, no engine: every tier keeps its bitmap cell (width = 2 cells, height = the cell height).
    let expect = [(16i32, 16i32), (32, 32), (48, 48), (64, 48)];
    let mut ui = UiMain::new(1080, 1920);
    ui.set_density(Density::THREE);
    let root = ui.root();
    let mut nodes = Vec::new();
    for (scale, _, _, _) in TIERS {
        nodes.push((scale, ui.add(root, text(TextStyle::new(FG, scale), b"12")).unwrap()));
    }
    ui.layout();
    for ((scale, node), (w, h)) in nodes.iter().zip(expect) {
        let b = ui.bounds(*node).unwrap();
        assert_eq!((b.w, b.h), (w, h), "{scale:?} at 100% with the default bitmaps");
    }
}

// A recording engine: measures like the engine, cannot shape, and notes the em (or tier) and the
// baseline every paint hands it.
static LAST_EM: AtomicU16 = AtomicU16::new(0);
static LAST_BASELINE: AtomicI32 = AtomicI32::new(0);
static LAST_TIER: AtomicU8 = AtomicU8::new(255);

struct RecEngine;
engine_metrics!(RecEngine);

impl TextEngine for RecEngine {
    fn shape(&mut self, _text: &[u8], scale: u8, _x: i32, baseline_y: i32, _bytes: &mut [u8]) -> Option<Shaped> {
        LAST_TIER.store(scale, Ordering::SeqCst);
        LAST_BASELINE.store(baseline_y, Ordering::SeqCst);
        None
    }

    fn shape_px(&mut self, _text: &[u8], em_px: u16, _x: i32, baseline_y: i32, _bytes: &mut [u8]) -> Option<Shaped> {
        LAST_EM.store(em_px, Ordering::SeqCst);
        LAST_BASELINE.store(baseline_y, Ordering::SeqCst);
        LAST_TIER.store(255, Ordering::SeqCst);
        None
    }
}

/// 经文字引擎画一帧（普通的 `paint` 不接引擎），返回这一帧里全部直角填充（光标那一条）的
/// `(x, y, w, h)`。
fn frame(ui: &mut UiMain) -> Vec<(i32, i32, i32, i32)> {
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 16];
    let mut enc = CommandEncoder::new();
    ui.render_text_frame(0, &mut scr, berry_ui::TextScratch::none(), &mut enc);
    enc.finish()
        .iter()
        .filter_map(|c| match c {
            Cmd::FillRect { rect, .. } => Some((rect.x, rect.y, rect.w, rect.h)),
            _ => None,
        })
        .collect()
}

#[test]
fn paint_takes_the_scaled_tier_box_for_text_and_widget_labels() {
    let mut ui = UiMain::new(1080, 1920);
    ui.set_density(Density::THREE);
    ui.set_text_engine(Box::leak(Box::new(RecEngine)));
    ui.set_font_scale(1100);
    let root = ui.root();
    let hd = ui.add(root, text(TextStyle::new(FG, FontSize::S32x48), b"12")).unwrap();
    let col = ui
        .add(root, vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: Some(600), h: None, cross: CrossAlign::Stretch })))
        .unwrap();
    let inp = ui
        .add(
            col,
            vspec(
                ViewKind::Input,
                Props::Input(InputProps { placeholder: TextBuf::new(b"").unwrap(), max_len: 16, input_kind: InputKind::Text }),
            ),
        )
        .unwrap();
    ui.set_offset(col, 0, 400).unwrap();
    ui.layout();

    // HD text: the laid-out box and the painted baseline both come from the scaled tier triple.
    let te = TextEm::tier(FontSize::S32x48, 1100);
    assert_eq!((te.em, te.line_h, te.baseline), (37, 53, 42));
    let b = ui.bounds(hd).unwrap();
    assert_eq!((b.w, b.h), (37, 53), "box = (width at the scaled em, scaled cell)");
    frame(&mut ui);
    assert_eq!(u32::from(LAST_EM.load(Ordering::SeqCst)), u32::from(te.em), "glyphs are shaped at the scaled em");
    assert_eq!(LAST_TIER.load(Ordering::SeqCst), 255, "the legacy tier path is not taken under a scale");
    assert_eq!(LAST_BASELINE.load(Ordering::SeqCst) - b.y, te.baseline, "baseline is the scaled tier baseline, not derived from the em");

    // The input caret is the widget-label box: the label tier (S24x48 at 3x) scales its 48 to 53.
    let ib = ui.bounds(inp).unwrap();
    assert_eq!((ib.x, ib.y, ib.w, ib.h), (0, 400, 600, 144));
    ui.set_focus(Some(inp)).unwrap();
    let fills = frame(&mut ui);
    let label_box = scale_permille_px(48, 1100);
    assert_eq!(fills, vec![(ib.x + 18, ib.y + ((ib.h as u32 - label_box) / 2) as i32, 6, label_box as i32)], "caret = one fill of the scaled label box");

    // Back at 100%: the legacy tier path, the tier boxes, value for value.
    ui.set_font_scale(1000);
    ui.layout();
    let b = ui.bounds(hd).unwrap();
    assert_eq!((b.w, b.h), (64, 48), "the legacy tier box: two HD cells wide, one tall");
    // One frame carries both readings: the input draws no text, so the recorded tier call is the HD text's.
    let fills = frame(&mut ui);
    assert_eq!((LAST_TIER.load(Ordering::SeqCst), LAST_BASELINE.load(Ordering::SeqCst) - b.y), (3, 38));
    assert_eq!(fills, vec![(ib.x + 18, ib.y + 48, 6, 48)], "caret is the 48px label box at 100%");
}
