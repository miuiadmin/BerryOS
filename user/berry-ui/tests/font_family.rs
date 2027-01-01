//! 字体族（Sans / Mono / Serif）+ 多脸自动回落 + 节点级字体覆写集成测试。
#![cfg(feature = "vector")]

use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos, MaskRef};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;
use berry_ui::desc::{ColProps, Props, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::tokens::FontFamily;
use berry_ui::{TextScratch, UiMain};

const SANS: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");
const MONO: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansMono-Regular.ttf");

const FG: Color = Color { r: 0xEE, g: 0xEE, b: 0xEE };

fn text_node(s: &str, scale: FontSize) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps {
            style: TextStyle { fg: FG, bg: None, scale, px_size: 0 },
            text: TextBuf::new(s.as_bytes()).unwrap(),
        }),
    }
}

fn non_black_pixels(fb: &[u8]) -> usize {
    fb.chunks_exact(4).filter(|p| p[0] > 0 || p[1] > 0 || p[2] > 0).count()
}

#[test]
fn system_mono_is_strictly_equal_width_and_falls_back_to_sans_for_cjk() {
    let mut ui = UiMain::new(400, 200);
    assert!(berry_ui::vector::install_system(&mut ui, SANS, Some(MONO), None, &[], 0));

    // 默认 Sans 比例字体："iii" 远窄于 "WWW"。
    let root = ui.root();
    let col = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps { gap: 4, w: None, h: None, cross: CrossAlign::Start }),
            },
        )
        .unwrap();
    let sans_i = ui.add(col, text_node("iiiiii", FontSize::S16x32)).unwrap();
    let sans_w = ui.add(col, text_node("WWWWWW", FontSize::S16x32)).unwrap();
    let mono_i = ui.add(col, text_node("iiiiii", FontSize::S16x32)).unwrap();
    let mono_w = ui.add(col, text_node("WWWWWW", FontSize::S16x32)).unwrap();
    let mono_cjk = ui.add(col, text_node("echo 中文测试", FontSize::S16x32)).unwrap();

    // 仅给后三个节点覆写为 Mono：同一棵树里 Sans 与 Mono 混排互不干扰。
    ui.set_node_font_family(mono_i, FontFamily::Mono).unwrap();
    ui.set_node_font_family(mono_w, FontFamily::Mono).unwrap();
    ui.set_node_font_family(mono_cjk, FontFamily::Mono).unwrap();

    ui.layout();
    let b_si = ui.bounds(sans_i).unwrap();
    let b_sw = ui.bounds(sans_w).unwrap();
    let b_mi = ui.bounds(mono_i).unwrap();
    let b_mw = ui.bounds(mono_w).unwrap();
    let b_mc = ui.bounds(mono_cjk).unwrap();

    assert!(b_si.w * 2 < b_sw.w, "Sans 应为比例宽: i={} W={}", b_si.w, b_sw.w);
    assert_eq!(b_mi.w, b_mw.w, "Mono 应严格等宽: i={} W={}", b_mi.w, b_mw.w);
    assert!(b_mc.w > b_mi.w, "Mono 混排中文应有真实宽度: {}", b_mc.w);

    // 渲染一帧：确认零点阵回退，且 Mono+中文行真实落墨。
    let mut glyph_scratch = vec![GlyphPos { ch: 0, x: 0, y: 0 }; 512];
    let mut arena = vec![0u8; 256 * 1024];
    let mut recs = vec![MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; 512];
    let mut enc = CommandEncoder::new();
    let out = ui.render_text_frame(
        0,
        &mut glyph_scratch,
        TextScratch { bytes: &mut arena, glyphs: &mut recs },
        &mut enc,
    );
    assert!(out.drew);
    assert_eq!(ui.text_tally().fallbacks, 0, "矢量渲染不得退回点阵");

    let dl = enc.finish();
    let mut fb = vec![0u8; 400 * 200 * 4];
    let desc = TextureDesc::new(400, 200, 400 * 4, TextureFormat::Rgbx).unwrap();
    Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::clear(0, 0, 0)).unwrap();
    assert!(non_black_pixels(&fb) > 500, "整帧应有充足抗锯齿字形着墨");
}

#[test]
fn ui_default_font_family_switches_whole_tree_to_mono() {
    let mut ui = UiMain::new(400, 120);
    assert!(berry_ui::vector::install_system(&mut ui, SANS, Some(MONO), None, &[], 0));
    assert!(ui.set_font_family(FontFamily::Mono));
    assert_eq!(ui.font_family(), FontFamily::Mono);

    let root = ui.root();
    let col = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }),
            },
        )
        .unwrap();
    let a = ui.add(col, text_node("111111", FontSize::S8x16)).unwrap();
    let b = ui.add(col, text_node("MMMMMM", FontSize::S8x16)).unwrap();
    ui.layout();
    assert_eq!(ui.bounds(a).unwrap().w, ui.bounds(b).unwrap().w);
}

#[test]
fn mono_face_measurement_drives_terminal_64_column_geometry() {
    let mut ui = UiMain::new(1088, 1920);
    assert!(berry_ui::vector::install_system(&mut ui, SANS, Some(MONO), None, &[], 0));
    let probe = [b'M'; 64];
    let tier = ui.text_width_face(&probe, FontSize::S16x32, berry_ui::metrics::FACE_MONO);
    assert!(tier > 64 * 16 && tier <= 1088, "S16x32 Mono 64 列应略宽于点阵 1024：实量 {tier}");
    assert!(tier > 1088 - 64, "S16x32 Mono 64 列 + 32px 双侧边距放不进 1088 屏：实量 {tier}");
    let px26 = ui.text_width_px_face(&probe, 26, berry_ui::metrics::FACE_MONO);
    assert!(px26 <= 1088 - 64, "em 26 应把 64 列收进 1088 屏的 32px 边距内：实量 {px26}");
    let sans = ui.text_width_face(&probe, FontSize::S16x32, berry_ui::metrics::FACE_SANS);
    assert_ne!(sans, tier, "等宽几何只认 Mono 脸，比例 Sans 脸量宽应不同");
}
