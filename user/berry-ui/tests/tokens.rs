//! 设计令牌（`berry_ui::tokens`）与用户比例贯通的宿主测试（显示适配与设计令牌底座第三步）。
//!
//! - 生成件与令牌文件一致由 `tools/gen_tokens.py --check` 把关，这里只钉运行期换算：
//!   默认比例下零漂移、比例拉到两头不溢出、圆角系数 0 全直角。
//! - `Ui::set_font_scale` / `set_radius_scale`：改值触发全树重排或整帧，同值重设零动静。
//! - 没有文字引擎时比例后的字号折到最近的点阵档，布局量宽与落笔取同一个档位。
//! - 默认比例下组件包的排版与改前逐值相同（栏高、标题行高、提示条尺寸）。
//! - 矢量引擎多脸：换脸后排位与缓存按脸号分开，装脸与切脸触帧。
//!
//! 纪律：全部断言值级、只用公共 API；字符串字面量限 ASCII（开机日志字形门）。

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos};
use berry_gfx::font::FontSize;
use berry_ui::density_for;
use berry_ui::desc::{ButtonProps, ButtonStyle, ColProps, NodeId, Props, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::metrics::{line_height_for_em, TextMetrics};
use berry_ui::shell::{self, body_font, title_font, TabItem, Type, BOTTOM_BAR_VP, TOP_APP_BAR_VP};
use berry_ui::theme::{Theme, Tokens};
use berry_ui::{tokens, vp, Density, KindGeom, Ui, UiMain};

const FG: Color = Color { r: 0x1A, g: 0x1A, b: 0x1A };

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn wh<const N: usize>(ui: &Ui<N>, node: NodeId) -> (i32, i32) {
    let b = ui.bounds(node).unwrap();
    (b.w, b.h)
}

/// 画一帧，取这一帧命令流的一个投影（投影函数自己决定看哪几种命令）。
fn frame<T>(ui: &mut UiMain, project: fn(&Cmd<'_>) -> Option<T>) -> Vec<T> {
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 16];
    let mut enc = CommandEncoder::new();
    ui.wake(0);
    ui.paint(&mut scr, &mut enc);
    enc.finish().iter().filter_map(project).collect()
}

/// 这一帧里全部圆角填充（`FillRectRounded` 两族）的半径，按发出次序。
fn radii(ui: &mut UiMain) -> Vec<u32> {
    frame(ui, |c| match c {
        Cmd::FillRectRounded { radius, .. } | Cmd::FillRectRoundedA { radius, .. } => Some(*radius),
        _ => None,
    })
}

/// 这一帧里全部位图文字行（`DrawGlyphRun`）用的字格（宽、高），按发出次序。
fn bitmap_cells(ui: &mut UiMain) -> Vec<(usize, usize)> {
    frame(ui, |c| match c {
        Cmd::DrawGlyphRun { run } => {
            let cell = run.atlas.cell();
            Some((cell.w, cell.h))
        }
        _ => None,
    })
}

/// 量宽供件假件（只管布局量宽，落笔照旧退点阵）：连续像素字号下宽 = 字数 × em / 2、
/// 高 = em 的行框高；四档字号下同点阵口径（字节数 × 字格宽、字格高）。字号比例在
/// 布局上的效果靠它钉成值，不依赖真字库（缺省特性档也跑得了）。
struct StubMetrics;

impl TextMetrics for StubMetrics {
    fn measure(&self, text: &[u8], scale: u8) -> (u32, u32) {
        let font = match scale {
            0 => FontSize::S8x16,
            1 => FontSize::S16x32,
            2 => FontSize::S24x48,
            _ => FontSize::S32x48,
        };
        (text.len() as u32 * font.cell_w() as u32, font.cell_h() as u32)
    }

    fn measure_px(&self, text: &[u8], em_px: u16) -> (u32, u32) {
        (text.len() as u32 * u32::from(em_px) / 2, line_height_for_em(em_px))
    }

    /// 引擎形：行框取有效字号自带的行框（四档文字在比例下字格高同乘比例）。
    fn measure_em(&self, text: &[u8], em: berry_ui::metrics::TextEm) -> (u32, u32) {
        (self.measure_px(text, em.em).0, em.line_h)
    }
}

#[test]
fn design_scale_defaults_are_identity() {
    for d in [Density::ONE, Density::FIVE_THIRDS, Density::TWO, Density::new(9, 4), Density::THREE, Density::FOUR] {
        let s = tokens::DesignScale::new(d, tokens::FONT_SCALE_DEFAULT, tokens::RADIUS_SCALE_DEFAULT);
        assert_eq!(s.spacing_px(16), vp(16, d), "{d}: spacing follows density only");
        assert_eq!(s.radius_px(12) as u32, vp(12, d), "{d}: default radius scale is identity");
        let em = s.text_em_px(tokens::TypeRole::Body);
        assert_eq!(em as u32, vp(tokens::typography::BODY.size_sp as u32, d), "{d}: default font scale is identity");
    }
}

#[test]
fn design_scale_font_and_radius_extremes_stay_in_range() {
    let d = Density::THREE;
    let big = tokens::DesignScale::new(d, tokens::FONT_SCALE_MAX, tokens::RADIUS_SCALE_MAX);
    assert_eq!(big.text_em_px(tokens::TypeRole::Display), (32 * 3 * 2) as u16, "display 32sp @3x @200%");
    assert!(big.text_em_px(tokens::TypeRole::Caption) >= 8);
    assert_eq!(big.radius_px(12), (12 * 3 * 3 / 2) as u16, "12vp @3x @150% = 54px");
    let flat = tokens::DesignScale::new(d, tokens::FONT_SCALE_DEFAULT, 0);
    assert_eq!(flat.radius_px(12), 0, "radius scale 0 means square corners");
    assert_eq!(flat.radius_px(tokens::shape::FULL), 0);
    let pill = tokens::DesignScale::new(d, tokens::FONT_SCALE_DEFAULT, tokens::RADIUS_SCALE_MAX);
    assert_eq!(pill.radius_px(tokens::shape::FULL), u16::MAX, "a pill stays a pill at any scale");
    // Clamps: out-of-range inputs fold to the bounds.
    assert_eq!(tokens::DesignScale::new(d, 0, 5000).font_scale, tokens::FONT_SCALE_MIN);
    assert_eq!(tokens::DesignScale::new(d, 9000, 5000).font_scale, tokens::FONT_SCALE_MAX);
    assert_eq!(tokens::DesignScale::new(d, 1000, 5000).radius_scale, tokens::RADIUS_SCALE_MAX);
    // Tiny densities never produce a zero-size font.
    let tiny = tokens::DesignScale::new(Density::MIN, tokens::FONT_SCALE_MIN, 1000);
    assert!(tiny.text_em_px(tokens::TypeRole::Caption) >= 8);
    // The wire contract carries the same ranges: the window manager validates a style against these.
    assert_eq!(
        (berry_guiproto::WM_STYLE_FONT_PERMILLE_MIN, berry_guiproto::WM_STYLE_FONT_PERMILLE_MAX, berry_guiproto::WM_STYLE_RADIUS_PERMILLE_MAX),
        (tokens::FONT_SCALE_MIN, tokens::FONT_SCALE_MAX, tokens::RADIUS_SCALE_MAX)
    );
}

#[test]
fn typography_hierarchy_and_motion_are_ordered() {
    use tokens::TypeRole;
    let s = tokens::DesignScale::new(Density::THREE, 1000, 1000);
    let roles = [TypeRole::Display, TypeRole::Title, TypeRole::Headline, TypeRole::Body, TypeRole::Label, TypeRole::Caption];
    let sizes: Vec<u16> = roles.iter().map(|r| s.text_em_px(*r)).collect();
    assert!(sizes.windows(2).all(|w| w[0] > w[1]), "strictly decreasing type sizes: {sizes:?}");
    for r in roles {
        let t = tokens::typography::for_role(r);
        assert!(t.line_height_sp >= t.size_sp, "{r:?}: line height is at least the em");
        assert_eq!(t.family, tokens::FontFamily::Sans);
    }
    assert!(tokens::motion::SHORT_MS < tokens::motion::MEDIUM_MS && tokens::motion::MEDIUM_MS < tokens::motion::LONG_MS);
    // text_style carries the continuous px size.
    let st = s.text_style(TypeRole::Title, FG);
    assert_eq!(st.px_size, s.text_em_px(TypeRole::Title));
    assert_eq!(st.fg, FG);
    // The contract: px_size is design pixels. The user's font scale is applied exactly once, by the
    // UI library, so text_style never pre-scales it.
    let big = tokens::DesignScale::new(Density::THREE, tokens::FONT_SCALE_MAX, 1000);
    let st_big = big.text_style(TypeRole::Title, FG);
    assert_eq!(st_big.px_size, vp(22, Density::THREE) as u16, "design pixels at any font scale");
    assert_eq!(big.text_em_px(TypeRole::Title), (22 * 3 * 2) as u16, "the effective em carries the scale");
}

#[test]
fn the_font_scale_is_applied_exactly_once() {
    let d = Density::THREE;
    let design = (title_font(d).em26() / 64) as u16;
    let mut ui = UiMain::new(1080, 1920);
    ui.set_density(d);
    ui.set_text_metrics(&StubMetrics);
    ui.set_font_scale(tokens::FONT_SCALE_MAX);
    // shell::Type hands out the tier style; em(), line_h() and the laid-out box carry the scale once.
    let ty = Type::of(&ui, title_font(d));
    assert_eq!((ty.em(), ty.font_scale), (design * 2, tokens::FONT_SCALE_MAX));
    assert_eq!(ty.style(FG).px_size, 0);
    // The tier box is the cell scaled: S24x48 (cell 48) at 200% is 96, the same as the em-derived box.
    assert_eq!(ty.line_h(), 96);
    assert_eq!(ty.line_h(), (title_font(d).cell_h() as u32 * 2));
    let root = ui.root();
    let text = |style: TextStyle, bytes: &'static [u8]| {
        vspec(ViewKind::Text, Props::Text(TextProps { style, text: TextBuf::new(bytes).unwrap() }))
    };
    let title = ui.add(root, text(ty.style(FG), b"Title")).unwrap();
    // A token role style is design pixels too (body 15sp at 3x is 45px, whatever the scale).
    let body = ui.type_style(tokens::TypeRole::Body, FG);
    assert_eq!(body.px_size, 45);
    let para = ui.add(root, text(body, b"Body")).unwrap();
    ui.layout();
    assert_eq!(wh(&ui, title).1 as u32, line_height_for_em(design * 2), "title tier em scaled once");
    assert_eq!(wh(&ui, para).1 as u32, line_height_for_em(90), "token role em scaled once");
    // Once means once: at the default scale the same node is exactly the legacy tier box.
    let mut ui = UiMain::new(1080, 1920);
    ui.set_density(d);
    ui.set_text_metrics(&StubMetrics);
    let root = ui.root();
    let plain = ui.add(root, text(Type::of(&ui, title_font(d)).style(FG), b"Title")).unwrap();
    assert_eq!(Type::of(&ui, title_font(d)).em(), 0, "default scale stays on the legacy tier path");
    ui.layout();
    assert_eq!(wh(&ui, plain).1 as u32, title_font(d).cell_h() as u32);
}

#[test]
fn ui_scale_setters_relayout_and_repaint() {
    let mut ui = UiMain::new(1080, 1920);
    ui.set_density(Density::THREE);
    ui.set_text_metrics(&StubMetrics);
    assert_eq!((ui.font_scale(), ui.radius_scale()), (1000, 1000));
    let root = ui.root();
    let col = ui
        .add(root, vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Start })))
        .unwrap();
    let body = tokens::DesignScale::new(Density::THREE, 1000, 1000).text_style(tokens::TypeRole::Body, FG);
    assert_eq!(body.px_size, 45, "body 15sp at 3x is a 45px em");
    let label = ui
        .add(col, vspec(ViewKind::Text, Props::Text(TextProps { style: body, text: TextBuf::new(b"Settings").unwrap() })))
        .unwrap();
    let btn = ui
        .add(
            col,
            vspec(
                ViewKind::Button,
                Props::Button(ButtonProps { label: TextBuf::new(b"Confirm").unwrap(), style: ButtonStyle::Filled, on_tap: 1 }),
            ),
        )
        .unwrap();
    ui.layout();
    let (label_h, btn_w, btn_h) = (wh(&ui, label).1, wh(&ui, btn).0, wh(&ui, btn).1);
    assert_eq!(label_h, line_height_for_em(45) as i32);
    assert_eq!(btn_h, vp(48, Density::THREE) as i32, "the button row is 48vp");
    ui.drain_damage();

    // Font scale 200%: FULL damage; the label line grows with its em (45 -> 90px);
    // the button widens with its label and its row height is unchanged, with the label still inside.
    assert_eq!(ui.set_font_scale(2000), 2000);
    assert!(ui.damage().full, "changing the font scale dirties the whole frame");
    ui.layout();
    assert_eq!(wh(&ui, label).1, line_height_for_em(90) as i32, "label line follows the 90px em");
    assert!(wh(&ui, btn).0 > btn_w, "button widens with its label: {} > {btn_w}", wh(&ui, btn).0);
    assert_eq!(wh(&ui, btn).1, btn_h);
    assert!(line_height_for_em(90) <= btn_h as u32, "the 200% label still fits the button row");
    ui.drain_damage();
    assert_eq!(ui.set_font_scale(2000), 2000);
    assert!(ui.damage().is_empty(), "re-setting the same scale is a no-op");
    assert_eq!(ui.set_font_scale(10), tokens::FONT_SCALE_MIN, "font scale clamps to the minimum");
    assert_eq!(ui.set_font_scale(1000), 1000);
    ui.layout();
    assert_eq!(wh(&ui, label).1, label_h, "back at 100% the label is exactly where it started");

    // Radius scale: paint-only, layout untouched, FULL damage.
    let (x, y) = {
        let b = ui.bounds(btn).unwrap();
        (b.x, b.y)
    };
    let rect = ui
        .add(col, vspec(ViewKind::Rect, Props::Rect(berry_ui::desc::RectProps { bg: FG, w: Some(300), h: Some(300), radius: 24 })))
        .unwrap();
    ui.layout();
    assert_eq!(wh(&ui, rect), (300, 300));
    ui.drain_damage();
    assert_eq!(ui.set_radius_scale(0), 0);
    assert!(ui.damage().full, "changing the radius scale dirties the whole frame");
    ui.layout();
    {
        let b = ui.bounds(btn).unwrap();
        assert_eq!((b.x, b.y), (x, y), "radius never moves layout");
    }
    // Radius 0: every surface is square — the button drops its capsule and the rect emits a plain fill.
    assert_eq!(radii(&mut ui), vec![0], "radius scale 0 squares every surface");
    assert_eq!(ui.set_radius_scale(1000), 1000);
    // Default: the button is a capsule again (144 / 2 = 72px) and the rect keeps the app's own
    // radius — 24 is pixels, not vp, so it is 24 at any density.
    assert_eq!(radii(&mut ui), vec![72, 24]);
    assert_eq!(ui.set_radius_scale(5000), tokens::RADIUS_SCALE_MAX, "radius scale clamps to the maximum");
    // 150%: the button asks for 108 (the raster clamps it back to the capsule) and the rect gets 36.
    assert_eq!(radii(&mut ui), vec![108, 36], "150%: both corners grow by half");
}

#[test]
fn font_scale_without_engine_falls_back_to_the_nearest_bitmap_tier() {
    let mut ui = UiMain::new(400, 400);
    let root = ui.root();
    let style = TextStyle::new(FG, FontSize::S8x16);
    assert_eq!(style.px_size, 0, "a tier style starts on the legacy path");
    let text = ui
        .add(root, vspec(ViewKind::Text, Props::Text(TextProps { style, text: TextBuf::new(b"AB").unwrap() })))
        .unwrap();
    ui.layout();
    assert_eq!(wh(&ui, text), (16, 16), "default at density 1: the 8x16 bitmap");
    assert_eq!(bitmap_cells(&mut ui), vec![(8, 16)]);
    // 160%: 14 x 1.6 = 22px folds to the nearest bitmap tier 16x32; measure and paint take the same tier.
    assert_eq!(ui.set_font_scale(1600), 1600);
    ui.layout();
    assert_eq!(wh(&ui, text), (32, 32));
    assert_eq!(bitmap_cells(&mut ui), vec![(16, 32)]);
    // 130%: 14 x 1.3 = 18px is still inside the 8x16 tier; nothing moves.
    assert_eq!(ui.set_font_scale(1300), 1300);
    ui.layout();
    assert_eq!(wh(&ui, text), (16, 16));
    assert_eq!(bitmap_cells(&mut ui), vec![(8, 16)]);
}

#[test]
fn component_package_defaults_match_legacy_values() {
    // Default scale: bar fonts are the legacy tiers with px == 0 (legacy path, pixel-identical).
    let mut ui = UiMain::new(1080, 1920);
    ui.set_density(Density::THREE);
    let t_font = Type::of(&ui, title_font(Density::THREE));
    let b_font = Type::of(&ui, body_font(Density::THREE));
    assert_eq!(t_font.style(FG).px_size, 0, "a Type always hands out the tier style");
    assert_eq!((t_font.font_scale, t_font.em()), (1000, 0), "default scale: the legacy tier path");
    assert_eq!(t_font.line_h(), FontSize::S24x48.cell_h() as u32);
    assert_eq!(b_font.line_h(), FontSize::S16x32.cell_h() as u32);
    // Token aliases keep the published SDK values.
    assert_eq!((shell::BAR_PAD_VP, shell::BAR_GAP_VP, shell::SUBTITLE_GAP_VP, shell::TAB_GAP_VP), (16, 8, 4, 3));
    assert_eq!((shell::FLOATING_BAR_MARGIN_X_VP, shell::FLOATING_BAR_MARGIN_BOT_VP, shell::FAB_MARGIN_VP as u32), (16, 12, 16));
    assert_eq!((shell::DIALOG_PAD_VP, shell::PANEL_RADIUS_VP, shell::SNACKBAR_MARGIN_VP), (20, 12, 8));
    assert_eq!(tokens::typography::BODY.size_sp, 15);
    assert_eq!((tokens::shape::SM, tokens::shape::MD, tokens::shape::LG), (8, 12, 16));
    // Semantic shape aliases carry the current values: button and chip are capsules (full), the
    // list-row card 8vp, the dialog panel 12vp, the input family 20vp, the check 5vp, the snackbar
    // 8vp and the bottom sheet square.
    assert_eq!(
        (tokens::shape::CARD, tokens::shape::PANEL, tokens::shape::INPUT, tokens::shape::CHECK, tokens::shape::SNACKBAR, tokens::shape::SHEET),
        (8, 12, 20, 5, 8, 0)
    );
    assert_eq!((tokens::shape::BUTTON, tokens::shape::CHIP), (tokens::shape::FULL, tokens::shape::FULL));
    // A capsule surface scales its designed radius (half the short side): 0 squares it, 50% halves
    // it, 100% is the capsule and 150% is clamped back to the capsule by the raster.
    let half = 72u32;
    assert_eq!(tokens::DesignScale::new(Density::THREE, 1000, 0).scale_radius_px(half), 0);
    assert_eq!(tokens::DesignScale::new(Density::THREE, 1000, 500).scale_radius_px(half), 36);
    assert_eq!(tokens::DesignScale::new(Density::THREE, 1000, 1000).scale_radius_px(half), 72);
    assert_eq!(tokens::DesignScale::new(Density::THREE, 1000, 1500).scale_radius_px(half).min(144 / 2), 72);
    assert_eq!((TOP_APP_BAR_VP, BOTTOM_BAR_VP), (56, 48));
    // kind geometry is unaffected by the scale setters at defaults.
    let g = ui.geom();
    assert_eq!((g.button_h, g.input_h, g.chip_h), (144, 144, 96));
}

#[test]
fn scaffold_keeps_controls_inside_under_large_font_and_flat_radius() {
    let t = Tokens::pick(Theme::Light);
    let d = Density::THREE;
    let inset_top: i32 = 117;
    let insets = || berry_ui::desc::Insets { top: inset_top as u32, right: 0, bottom: 135, left: 0, hinge: None };
    let mut title_h = 0;
    for fs in [tokens::FONT_SCALE_DEFAULT, 1300, tokens::FONT_SCALE_MAX] {
        let mut ui = UiMain::new(1080, 1920);
        ui.set_density(Density::THREE);
        ui.set_text_metrics(&StubMetrics);
        ui.set_font_scale(fs);
        for rs in [0u16, tokens::RADIUS_SCALE_DEFAULT, tokens::RADIUS_SCALE_MAX] {
            ui.drain_damage();
            ui.set_radius_scale(rs);
            assert!(ui.damage().full, "fs={fs} rs={rs}: a radius change dirties the whole frame");
        }
        ui.drain_damage();
        ui.set_insets(insets());
        let root = ui.root();
        let spec_top = shell::TopAppBarSpec::new(b"Display");
        let bar_h = spec_top.bar_height(ui.density());
        let sc = shell::scaffold(
            &mut ui,
            root,
            &t,
            &shell::ScaffoldSpec {
                top: Some(spec_top),
                bottom: shell::BottomBarSpec::None,
                fab: None,
                bg: Some(t.bg_page),
            },
        )
        .unwrap();
        ui.layout();
        let title = sc.top.as_ref().expect("scaffold has a top bar").title;
        let b = ui.bounds(title).unwrap();
        // The bar's content row is fixed at 56vp; a title taller than it is clipped by the row, not moved.
        let bar = sc.top.as_ref().expect("scaffold has a top bar").bar_height;
        assert!(
            b.y >= inset_top && b.y < inset_top + bar as i32,
            "fs={fs}: title starts inside the bar below the status bar (title {b:?}, design {bar_h}, actual bar {bar})"
        );
        // The title box is the tier cell with the scale applied exactly once (never the design box at a
        // non-default scale, never the scale squared).
        // The tier box scales as a triple: em, cell height and baseline all times the scale.
        let want_h = (title_font(d).cell_h() as u32 * u32::from(fs) + 500) / 1000;
        assert_eq!(b.h as u32, want_h, "fs={fs}: the font scale is applied exactly once");
        assert!(b.y + b.h <= 1920, "fs={fs}: title stays on screen");
        assert!(b.h >= title_h, "fs={fs}: the title never shrinks as the font scale grows ({b:?})");
        title_h = b.h;
    }
    // One whole frame at every combination paints without rounding trouble.
    for fs in [tokens::FONT_SCALE_DEFAULT, 1300, tokens::FONT_SCALE_MAX] {
        for rs in [0u16, tokens::RADIUS_SCALE_DEFAULT, tokens::RADIUS_SCALE_MAX] {
            let mut ui = UiMain::new(1080, 1920);
            ui.set_density(Density::THREE);
            ui.set_text_metrics(&StubMetrics);
            ui.set_font_scale(fs);
            ui.set_radius_scale(rs);
            ui.set_insets(insets());
            let root = ui.root();
            shell::scaffold(
                &mut ui,
                root,
                &t,
                &shell::ScaffoldSpec {
                    top: Some(shell::TopAppBarSpec::new(b"Display")),
                    bottom: shell::BottomBarSpec::None,
                    fab: None,
                    bg: Some(t.bg_page),
                },
            )
            .unwrap();
            ui.layout();
            let all_square = radii(&mut ui).iter().all(|r| rs != 0 || *r == 0);
            assert!(all_square, "fs={fs} rs={rs}: radius scale 0 leaves no rounded fill");
        }
    }
}

#[test]
fn density_for_and_kind_geom_agree_with_token_spacing() {
    assert_eq!(density_for(true), Density::THREE);
    assert_eq!(density_for(false), Density::ONE);
    let g = KindGeom::at(Density::FIVE_THIRDS);
    let s = tokens::DesignScale::new(Density::FIVE_THIRDS, 1000, 1000);
    assert_eq!(s.spacing_px(48), g.button_h, "button height is the 48vp spacing rule");
}

/// 一组建好的带字容器的高（像素）：底部页签栏、顶栏（不带与带副标题）、两行的列表行、
/// 标签片、数字角标、提示条。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Heights {
    bar: u32,
    top: u32,
    top_sub: u32,
    item: u32,
    chip: u32,
    badge: u32,
    tip: u32,
}

fn build_text_containers(ui: &mut UiMain, t: &Tokens) -> Heights {
    use berry_ui::desc::{TipPlacement, TipProps};
    use berry_ui::pattern::icons;
    let items = [TabItem { icon: icons::HOME, label: b"Home" }, TabItem { icon: icons::GRID, label: b"Grid" }];
    // All in one stretching column: a Card placed directly on the root fills the whole frame instead
    // of taking its own height.
    let root = ui.root();
    let host = ui.add(
        root,
        vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Stretch })),
    )
    .unwrap();
    let nb = shell::navigation_bar(ui, host, t, &items, 0, None).unwrap();
    let top = shell::top_app_bar(ui, host, t, &shell::TopAppBarSpec::new(b"Display")).unwrap();
    let top_sub = shell::top_app_bar(ui, host, t, &shell::TopAppBarSpec::new(b"Display").subtitle(b"Sub")).unwrap();
    let item = shell::list_item(ui, host, t, &shell::ListItemSpec::new(b"Alice").subtitle(b"mobile")).unwrap();
    let chip = shell::chip(ui, host, b"work", false, 9).unwrap();
    let badge = shell::badge(ui, host, 3).unwrap();
    let tip = ui
        .add(
            host,
            vspec(
                ViewKind::Tip,
                Props::Tip(TipProps { text: TextBuf::new(b"Tip").unwrap(), placement: TipPlacement::Top }),
            ),
        )
        .unwrap();
    ui.layout();
    Heights {
        bar: nb.height,
        top: top.bar_height,
        top_sub: top_sub.bar_height,
        item: wh(ui, item.node).1 as u32,
        chip: wh(ui, chip).1 as u32,
        badge: wh(ui, badge).1 as u32,
        tip: wh(ui, tip).1 as u32,
    }
}

#[test]
fn text_containers_grow_with_the_font_only_above_the_default() {
    let t = Tokens::pick(Theme::Light);
    // Default scale: every container is its design height at each density, value for value.
    for d in [Density::ONE, Density::FIVE_THIRDS, Density::new(9, 4), Density::TWO, Density::THREE, Density::FOUR] {
        let mut ui = UiMain::new(1600, 2800);
        ui.set_density(d);
        ui.set_text_metrics(&StubMetrics);
        let h = build_text_containers(&mut ui, &t);
        assert_eq!(
            h,
            Heights {
                bar: vp(48, d),
                top: vp(56, d),
                top_sub: vp(76, d),
                item: vp(48, d),
                chip: vp(32, d),
                badge: vp(16, d),
                tip: vp(16, d),
            },
            "{d}: design heights at the default font scale"
        );
    }
    // 200% at 3x: a container whose text block no longer fits grows to the block plus 2vp top and
    // bottom; containers whose block still fits keep their design height.
    let d = Density::THREE;
    let mut ui = UiMain::new(1600, 2800);
    ui.set_density(d);
    ui.set_text_metrics(&StubMetrics);
    ui.set_font_scale(tokens::FONT_SCALE_MAX);
    let h = build_text_containers(&mut ui, &t);
    // Tier ems doubled: title tier 42px, body tier 28px, widget label 14vp -> 42px.
    let line = |em_x2: u16| line_height_for_em(em_x2);
    let (title, body, label) = (line(84), line(56), line(84));
    let breath = 2 * vp(tokens::spacing::XS, d);
    assert_eq!(
        h,
        Heights {
            bar: (vp(shell::BAR_ICON_VP, d) + vp(shell::TAB_GAP_VP, d) + body + breath).max(vp(48, d)),
            top: (title + breath).max(vp(56, d)),
            top_sub: (title + vp(shell::SUBTITLE_GAP_VP, d) + body + breath).max(vp(76, d)),
            item: (title + vp(2, d) + body + breath).max(vp(48, d)),
            chip: label + vp(16, d),
            badge: label,
            tip: label,
        },
        "content blocks that outgrow the design height stretch their container"
    );
    assert!(h.bar > vp(48, d) && h.item > vp(48, d) && h.chip > vp(32, d), "the cramped ones really grew");
    assert_eq!((h.top, h.top_sub), (vp(56, d), vp(76, d)), "the top bar still fits at 200%");
}

#[cfg(feature = "vector")]
mod vector_faces {
    use berry_ui::metrics::{TextEngine, TextMetrics};
    use berry_ui::vector::{install_faces, VectorText};
    use berry_text::font::Font;

    /// Two faces of the same family: the desktop subset (Latin + 16 CJK) and the ASCII subset.
    const FONT_A: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansCJKsc-Regular-Desktop-ZH.otf");
    const FONT_B: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansCJKsc-Regular-ASCII.otf");

    fn face_ids_of_plan(vt: &mut VectorText<'_>, text: &[u8], n: usize) -> Vec<u16> {
        assert_eq!(vt.plan_px(text, 42, 0), Some(n));
        (0..n).map(|i| vt.placed(i).expect("placed glyph").key.font).collect()
    }

    #[test]
    fn multi_face_engine_switches_and_keeps_caches_apart() {
        let fa = Font::parse(FONT_A).unwrap();
        let fb = Font::parse(FONT_B).unwrap();
        let mut vt = VectorText::new(fa, 64 * 1024);
        assert_eq!(vt.face_count(), 1);
        assert!(!vt.set_face(1), "an empty slot cannot be selected");
        assert_eq!(vt.font_face(), 0, "a failed switch leaves the active face alone");
        assert_eq!(vt.add_face(fb), Some(1), "the second face takes slot 1");
        assert_eq!(vt.face_count(), 2);
        // Same family, same em: widths and line heights agree across the two faces.
        let wa = vt.measure_px(b"Display", 42);
        assert!(vt.set_face(1));
        assert_eq!(vt.font_face(), 1);
        let wb = vt.measure_px(b"Display", 42);
        assert_eq!((wa, wb.1), (wb, 48), "same family metrics; line height comes from the em");
        // Placements carry the active face id, so rastering a key always reads that face.
        assert_eq!(face_ids_of_plan(&mut vt, b"AB", 2), vec![1, 1]);
        assert!(vt.set_face(0));
        assert_eq!(face_ids_of_plan(&mut vt, b"AB", 2), vec![0, 0]);
        // Glyph masks are cached per face: shaping the same text under face 0 fills the cache,
        // face 1 rasterizes its own copies, and switching back to face 0 is all hits.
        let mut buf = [0u8; 16 * 1024];
        let empty = vt.cached_glyphs();
        assert!(vt.shape_px(b"AB", 42, 0, 40, &mut buf).is_some());
        let under_a = vt.cached_glyphs();
        assert!(under_a > empty, "face 0 cached its two masks");
        assert!(vt.set_face(1));
        assert!(vt.shape_px(b"AB", 42, 0, 40, &mut buf).is_some());
        assert_eq!(vt.cached_glyphs(), 2 * under_a - empty, "face 1 does not reuse face 0's masks");
        let both = vt.cached_glyphs();
        assert!(vt.set_face(0));
        assert!(vt.shape_px(b"AB", 42, 0, 40, &mut buf).is_some());
        assert_eq!(vt.cached_glyphs(), both, "switching back hits face 0's cache");
        // The table holds eight faces (Sans / Mono / Serif + 5 custom slots); a ninth is
        // refused and never becomes selectable.
        assert_eq!(vt.add_face(Font::parse(FONT_A).unwrap()), Some(2));
        assert_eq!(vt.add_face(Font::parse(FONT_B).unwrap()), Some(3));
        assert_eq!(vt.add_face(Font::parse(FONT_A).unwrap()), Some(4));
        assert_eq!(vt.add_face(Font::parse(FONT_B).unwrap()), Some(5));
        assert_eq!(vt.add_face(Font::parse(FONT_A).unwrap()), Some(6));
        assert_eq!(vt.add_face(Font::parse(FONT_B).unwrap()), Some(7));
        assert_eq!(vt.face_count(), 8);
        assert_eq!(vt.add_face(Font::parse(FONT_A).unwrap()), None, "MAX_FACES = 8");
        assert!(!vt.set_face(8), "a refused face is not selectable");
        assert_eq!(vt.font_face(), 0);
    }

    #[test]
    fn ui_set_font_face_switches_and_dirty_the_frame() {
        let mut ui = berry_ui::UiMain::new(400, 200);
        assert!(!ui.set_font_face(1), "no engine installed: nothing to switch");
        assert_eq!(ui.font_face(), 0);
        assert_eq!(install_faces(&mut ui, &[FONT_A, FONT_B], 0), 2);
        ui.drain_damage();
        assert!(ui.set_font_face(1));
        assert_eq!(ui.font_face(), 1);
        assert!(ui.damage().full, "switching the face dirties the whole frame: every text is re-measured");
        ui.drain_damage();
        assert!(ui.set_font_face(1));
        assert!(ui.damage().is_empty(), "re-selecting the active face is a no-op");
        assert!(!ui.set_font_face(5), "an unloaded face id is refused");
        assert_eq!(ui.font_face(), 1, "a refused switch leaves the active face alone");
        // install_faces: a first face that does not parse installs nothing and keeps the engine as it is.
        assert_eq!(install_faces(&mut ui, &[b"not a font", FONT_A], 0), 0);
        assert_eq!(ui.font_face(), 1);
    }
}
