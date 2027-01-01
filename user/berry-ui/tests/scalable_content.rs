//! Step 2A scalable-content host verification:
//! - rational Density scaling (`5/3`, `2`, `9/4`, `3`, `4`, `18/5`) across widgets & shell scaffold;
//! - continuous pixel font sizing (`TextStyle::px`, `FLAG_HAS_TEXT_PX` TLV roundtrip + rejects,
//!   monotonic `VectorText` layout/raster with zero bitmap fallback);
//! - scalable symbol coverage masks (`SymbolPack::coverage_nearest` -> `Cmd::FillMaskScaled` at
//!   arbitrary non-baked sizes, 1:1 `Cmd::FillMask` at baked sizes).

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;
use berry_ui::desc::{
    AstError, ButtonProps, ButtonStyle, CheckProps, ChipProps, ColProps, DescBuilder, FabProps,
    IconProps, Insets, Props, RadioProps, RowProps, TextBuf, TextProps, TextStyle, ToggleProps,
    ViewKind, ViewSpec, FLAG_HAS_TEXT_PX, KIND_ROOT, KIND_TEXT,
};
use berry_ui::layout::CrossAlign;
use berry_ui::metrics::{baseline_for_em, line_height_for_em, MAX_TEXT_PX};
use berry_ui::pattern::icons;
use berry_ui::shell::{scaffold, BottomBarSpec, ScaffoldSpec, TopAppBarSpec};
use berry_ui::theme::{Theme, Tokens};
use berry_ui::{vp, Density, KindGeom, UiMain};

const PACK: &[u8] = include_bytes!("../symbols/BerrySymbols-Regular.bin");
const FG: Color = Color { r: 0x1A, g: 0x1A, b: 0x1A };

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

#[test]
fn text_px_tlv_roundtrip_and_rejects() {
    let mut ui = UiMain::new(400, 200);
    let root = ui.root();
    let t_legacy = ui
        .add(
            root,
            vspec(
                ViewKind::Text,
                Props::Text(TextProps {
                    style: TextStyle::new(FG, FontSize::S16x32),
                    text: TextBuf::new(b"legacy").unwrap(),
                }),
            ),
        )
        .unwrap();
    let t_px = ui
        .add(
            root,
            vspec(
                ViewKind::Text,
                Props::Text(TextProps {
                    style: TextStyle::px(FG, 23),
                    text: TextBuf::new(b"scaled").unwrap(),
                }),
            ),
        )
        .unwrap();
    let _ = (t_legacy, t_px);
    let mut buf = [0u8; 512];
    let n = ui.encode_desc(&mut buf).unwrap();
    // Roundtrip into a fresh Ui and re-export byte-identically.
    let mut ui2 = UiMain::new(400, 200);
    ui2.apply_desc(&buf[..n]).unwrap();
    let mut buf2 = [0u8; 512];
    let n2 = ui2.encode_desc(&mut buf2).unwrap();
    assert_eq!(&buf[..n], &buf2[..n2]);

    // DescBuilder::text_px produces the exact same parseable TLV block.
    let mut b = DescBuilder::new();
    b.begin(ViewKind::Root, 0, &Props::Root).unwrap();
    b.begin(
        ViewKind::Text,
        0,
        &Props::Text(TextProps {
            style: TextStyle::new(FG, FontSize::S16x32),
            text: TextBuf::new(b"Hi").unwrap(),
        }),
    )
    .unwrap();
    b.text_px(37).unwrap();
    b.end().unwrap();
    b.end().unwrap();
    let stream = b.bytes();
    let mut ui3 = UiMain::new(400, 200);
    ui3.apply_desc(stream).unwrap();

    // Rejects: FLAG_HAS_TEXT_PX on non-Text, px==0, px>MAX_TEXT_PX, truncated block.
    assert_eq!(
        ui3.apply_desc(&[KIND_ROOT, FLAG_HAS_TEXT_PX]),
        Err(AstError::UnknownProp { kind: ViewKind::Root, got: FLAG_HAS_TEXT_PX })
    );
    // Text node with flags=FLAG_HAS_TEXT_PX, len=1, 'A', scale=0, fg=(1,2,3), bg=0, px=0 -> BadValue.
    let bad_zero = [KIND_ROOT, 0, 1, KIND_TEXT, FLAG_HAS_TEXT_PX, 1, b'A', 0, 1, 2, 3, 0, 0, 0, 0];
    assert_eq!(ui3.apply_desc(&bad_zero), Err(AstError::BadValue { kind: ViewKind::Text, got: 0 }));
    let over = (MAX_TEXT_PX + 1).to_le_bytes();
    let bad_over = [KIND_ROOT, 0, 1, KIND_TEXT, FLAG_HAS_TEXT_PX, 1, b'A', 0, 1, 2, 3, 0, over[0], over[1], 0];
    assert_eq!(
        ui3.apply_desc(&bad_over),
        Err(AstError::BadValue { kind: ViewKind::Text, got: (MAX_TEXT_PX + 1) as u32 })
    );
    let bad_trunc = [KIND_ROOT, 0, 1, KIND_TEXT, FLAG_HAS_TEXT_PX, 1, b'A', 0, 1, 2, 3, 0, 23];
    assert_eq!(ui3.apply_desc(&bad_trunc), Err(AstError::Truncated));

    // Line metrics align identically with legacy tiers 14/28/42.
    assert_eq!((line_height_for_em(14), baseline_for_em(14)), (16, 13));
    assert_eq!((line_height_for_em(28), baseline_for_em(28)), (32, 26));
    assert_eq!((line_height_for_em(42), baseline_for_em(42)), (48, 39));
}

#[test]
fn rational_density_matrix_scales_widgets_and_scaffold_cleanly() {
    let densities = [
        (Density::FIVE_THIRDS, 800u32, 600u32, Insets { top: 40, right: 0, bottom: 67, left: 0, hinge: None }),
        (Density::TWO, 720, 1280, Insets { top: 78, right: 0, bottom: 90, left: 0, hinge: None }),
        (Density::new(9, 4), 1280, 800, Insets { top: 54, right: 0, bottom: 90, left: 0, hinge: None }),
        (Density::THREE, 1080, 1920, Insets { top: 117, right: 0, bottom: 135, left: 0, hinge: None }),
        (Density::new(18, 5), 1080, 1920, Insets { top: 140, right: 0, bottom: 162, left: 0, hinge: None }),
        (Density::FOUR, 1440, 2560, Insets { top: 156, right: 0, bottom: 180, left: 0, hinge: None }),
    ];
    let mut prev_btn_h = 0u32;
    let t = Tokens::pick(Theme::Light);
    for (d, w, h, ins) in densities {
        let g = KindGeom::at(d);
        assert!(g.button_h >= prev_btn_h, "button height monotonic: {} < {}", g.button_h, prev_btn_h);
        prev_btn_h = g.button_h;

        let mut ui = UiMain::new(w, h);
        ui.set_symbol_pack(PACK).unwrap();
        ui.set_density(d);
        ui.set_insets(ins);
        let root = ui.root();
        let sc = scaffold(
            &mut ui,
            root,
            &t,
            &ScaffoldSpec {
                top: Some(TopAppBarSpec::new(b"Display").back(1)),
                bottom: BottomBarSpec::None,
                fab: None,
                bg: Some(t.bg_page),
            },
        )
        .unwrap();
        let col = ui
            .add(
                sc.content,
                vspec(ViewKind::Col, Props::Col(ColProps { gap: vp(8, d), w: None, h: None, cross: CrossAlign::Start })),
            )
            .unwrap();
        let row = ui
            .add(
                col,
                vspec(ViewKind::Row, Props::Row(RowProps { gap: vp(8, d), w: None, h: None, cross: CrossAlign::Center })),
            )
            .unwrap();
        ui.add(row, vspec(ViewKind::Button, Props::Button(ButtonProps { label: TextBuf::new(b"Save").unwrap(), style: ButtonStyle::Filled, on_tap: 2 }))).unwrap();
        ui.add(row, vspec(ViewKind::Toggle, Props::Toggle(ToggleProps { checked: true, on_change: 3 }))).unwrap();
        ui.add(row, vspec(ViewKind::Check, Props::Check(CheckProps { checked: true, on_change: 4 }))).unwrap();
        ui.add(row, vspec(ViewKind::Radio, Props::Radio(RadioProps { selected: true, group: 1, on_change: 5 }))).unwrap();
        ui.add(row, vspec(ViewKind::Chip, Props::Chip(ChipProps { label: TextBuf::new(b"Auto").unwrap(), selected: true, on_tap: 6 }))).unwrap();
        ui.add(row, vspec(ViewKind::Fab, Props::Fab(FabProps { icon: u32::from(icons::ADD), extended_label: TextBuf::new(b"").unwrap(), on_tap: 7 }))).unwrap();
        ui.layout();
        ui.wake(0);
        let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
        let mut enc = CommandEncoder::new();
        ui.paint(&mut scr, &mut enc);
        let dl = enc.finish();
        // Check/Radio/Fab emit FillMaskScaled on fractional / 4x densities, FillMask on 2x/3x.
        let has_scaled = dl.iter().any(|c| matches!(c, Cmd::FillMaskScaled { .. }));
        let has_exact = dl.iter().any(|c| matches!(c, Cmd::FillMask { .. }));
        if d == Density::TWO || d == Density::THREE {
            assert!(has_exact && !has_scaled, "exact rung {d} uses FillMask without scaling");
        } else {
            assert!(has_scaled, "non-baked density {d} scales Check/Radio/Fab masks");
        }
        // Rasterize to verify SubmitError-free execution.
        let desc = TextureDesc::new(w as usize, h as usize, w as usize * 4, TextureFormat::Rgbx).unwrap();
        let mut fb = vec![0u8; desc.need_bytes()];
        Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::clear(241, 243, 245)).unwrap();
    }
}

#[test]
fn symbols_scale_to_arbitrary_non_baked_sizes() {
    let mut ui = UiMain::new(320, 120);
    ui.set_symbol_pack(PACK).unwrap();
    let root = ui.root();
    let row = ui
        .add(root, vspec(ViewKind::Row, Props::Row(RowProps { gap: 4, w: None, h: None, cross: CrossAlign::Start })))
        .unwrap();
    // Mix baked (48) and non-baked (36, 40, 53, 96) icon sizes.
    for sz in [36u32, 40, 48, 53, 96] {
        ui.add(row, vspec(ViewKind::Icon, Props::Icon(IconProps { id: icons::SETTINGS, fg: FG, w: Some(sz), h: Some(sz) }))).unwrap();
    }
    ui.layout();
    ui.wake(0);
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 4];
    let mut enc = CommandEncoder::new();
    ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    let exact_n = dl.iter().filter(|c| matches!(c, Cmd::FillMask { .. })).count();
    let scaled_n = dl.iter().filter(|c| matches!(c, Cmd::FillMaskScaled { .. })).count();
    assert_eq!((exact_n, scaled_n), (1, 4), "48 uses FillMask; 36/40/53/96 use FillMaskScaled");
    let desc = TextureDesc::new(320, 120, 320 * 4, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0u8; desc.need_bytes()];
    Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::clear(255, 255, 255)).unwrap();
    // Every icon slot must have dark ink pixels.
    let mut x0 = 0usize;
    for sz in [36usize, 40, 48, 53, 96] {
        let mut ink = 0usize;
        for y in 0..sz {
            for x in x0..x0 + sz {
                let off = y * 320 * 4 + x * 4;
                if fb[off] < 200 {
                    ink += 1;
                }
            }
        }
        assert!(ink >= 20, "icon size {sz} produced too little ink: {ink}");
        x0 += sz + 4;
    }
}

#[cfg(feature = "vector")]
#[test]
fn vector_text_renders_continuous_em_sizes_without_fallback() {
    use berry_ui::metrics::TextScratch;
    use berry_ui::vector::{install, records};
    const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansCJKsc-Regular-Desktop-ZH.otf");

    let mut ui = UiMain::new(800, 900);
    assert!(install(&mut ui, FONT, 0));
    let root = ui.root();
    let col = ui
        .add(root, vspec(ViewKind::Col, Props::Col(ColProps { gap: 4, w: None, h: None, cross: CrossAlign::Start })))
        .unwrap();
    let sizes = [10u16, 14, 18, 23, 28, 36, 42, 56, 72, 96];
    let mut nodes = Vec::new();
    for &px in &sizes {
        let n = ui
            .add(
                col,
                vspec(
                    ViewKind::Text,
                    Props::Text(TextProps {
                        style: TextStyle::px(FG, px),
                        text: TextBuf::new(b"BerryOS 12:34").unwrap(),
                    }),
                ),
            )
            .unwrap();
        nodes.push((px, n));
    }
    ui.layout();
    let mut prev = (0i32, 0i32);
    for (px, n) in &nodes {
        let r = ui.bounds(*n).unwrap();
        assert!(r.w > prev.0 && r.h > prev.1, "monotonic bounds at em={px}: {r:?} vs {prev:?}");
        assert_eq!(r.h, line_height_for_em(*px) as i32);
        prev = (r.w, r.h);
    }
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 32];
    let mut store = vec![0u8; 256 * 1024];
    let recs = records();
    let mut enc = CommandEncoder::new();
    let out = ui.render_text_frame(0, &mut scr, TextScratch { bytes: &mut store, glyphs: recs }, &mut enc);
    assert!(out.drew);
    assert_eq!(ui.text_tally().fallbacks, 0, "zero bitmap fallback across all continuous em sizes");
    assert_eq!(ui.text_tally().runs, sizes.len() as u64);
    let dl = enc.finish();
    let desc = TextureDesc::new(800, 900, 800 * 4, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0u8; desc.need_bytes()];
    Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::clear(255, 255, 255)).unwrap();
    for (px, n) in &nodes {
        let r = ui.bounds(*n).unwrap();
        let mut ink = 0usize;
        for y in r.y.max(0) as usize..(r.y + r.h).min(900) as usize {
            for x in r.x.max(0) as usize..(r.x + r.w).min(800) as usize {
                let off = y * 800 * 4 + x * 4;
                if fb[off] < 220 {
                    ink += 1;
                }
            }
        }
        assert!(ink >= 15, "continuous em={px} rendered too little ink: {ink}");
    }
}
