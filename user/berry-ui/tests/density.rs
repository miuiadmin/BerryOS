//! 组件密度钉板（`Ui::set_density`——2026-12-02 密度刀）：同一套组件 kind 的内在尺寸、
//! 内部像素与标签字号按密度成倍放大，手机档（1080×1920 = 360×640vp @3x）上按钮、输入
//! 框、开关不再是 1 倍像素的小不点；密度 1 是老行为，现有测试一个不改。
//!
//! - 内在尺寸：密度 2、3 下各固定叶 kind 的 `bounds` 恰是 1 倍的整数倍（Button 的标签
//!   宽用点阵供件量——字节数 × 8/16/24，逐值可比）；Tabs 条高、Collapse header、Divider
//!   厚度同律。
//! - 命令流结构：同一场景在密度 3 与密度 1 下的显示清单，除文字命令外，每条填充矩形
//!   （`FillRect` / `FillRectRoundedA`，点阵模式下还有符号蒙版 `FillMask`）的 x、y、w、h
//!   恰是 3 倍、颜色与次序相同、条数相同（命令帽 256 不因密度涨）。
//! - 标签字号：密度 3 下 Button 标签走 S24x48——点阵模式下字形 run 的图集字格 24×48、
//!   字形落位是 1 倍的 3 倍；文字引擎在位时标签经引擎（没有点阵 run）。
//! - 交互：密度 3 下 Toggle 的点击区随尺寸放大；Slider 行程内缩 30 像素、点在 75% 处得
//!   750‰；Input 敲字后光标在「区带留白 18 + 文字宽」，点一下定光标也按密度 3 的字宽算。
//! - `set_density`：夹取（0、7 → 1、3）、同值重设零 damage、改值后下一帧整帧。
//! - 软光栅：密度 3 的一屏（1080×1920）画出来，`GALLERY_DENSITY_DUMP` 给了目录就落一张
//!   PPM（`density3.ppm`）供人眼审。
//!
//! 场景里应用给的像素（容器的宽、子 Rect 的高）都写成 `vp(值, d)`：应用按档位自己换算，
//! 这样除组件外的几何也恰成倍——命令流才能逐值对拍。文字命令（`DrawGlyphRun`、文字的
//! `FillMask`/`FillMasks`）不进结构对拍：字宽随字体，另由标签字号与输入框两组测试钉。

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, DisplayList, GlyphPos};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;
use berry_guiproto::{PHASE_DOWN, PHASE_MOVE, PHASE_UP};
use berry_ui::damage::RectI;
use berry_ui::desc::{
    BadgeProps, ButtonProps, ButtonStyle, CardProps, CheckProps, ChipProps, ColProps, CollapseProps,
    DatePickProps, DividerProps, DragReorderProps, EditProps, FabProps, GaugeProps, GaugeStyle,
    InputKind, InputProps, Orientation, PadProps, ProgressProps, ProgressStyle, Props, QrProps,
    RadioProps, RectProps, RefreshProps, RowProps, SbarProps, SegProps, SelectProps, SliderProps,
    StepProps, SwipeItemProps, TabsProps, TextBuf, TextProps, TextStyle, TimePickProps,
    TipPlacement, TipProps, ToggleProps, ViewKind, ViewSpec,
};
use berry_ui::hit::PtrEvent;
use berry_ui::layout::CrossAlign;
use berry_ui::text_edit::KeyAct;
use berry_ui::theme::{ACCENT, BG_PAGE, FONT_PRIMARY, INPUT_FOCUS_RING, KNOB};
use berry_ui::{vp, Density, KindGeom, NodeId, UiMain};

/// 系统符号包（悬浮按钮的图标走它的 24/48/72 三档蒙版）。
const PACK: &[u8] = include_bytes!("../symbols/BerrySymbols-Regular.bin");

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn rect(bg: Color, h: u32) -> Props {
    Props::Rect(RectProps { bg, w: None, h: Some(h), radius: 0 })
}

fn col(gap: u32, cross: CrossAlign) -> Props {
    Props::Col(ColProps { gap, w: None, h: None, cross })
}

fn text(bytes: &[u8], scale: FontSize) -> Props {
    Props::Text(TextProps { style: TextStyle { fg: FONT_PRIMARY, bg: None, scale, px_size: 0 }, text: TextBuf::new(bytes).unwrap() })
}

/// 场景里的一个组件：名字 + kind + props（props 里没有应用给的像素——全是组件常量）。
struct Leaf {
    name: &'static str,
    kind: ViewKind,
    props: Props,
}

const fn leaf(name: &'static str, kind: ViewKind, props: Props) -> Leaf {
    Leaf { name, kind, props }
}

/// 固定几何的叶 kind 全家（Qr 单列——它的命令数本身就贴近 256 的帽）。
fn leaves() -> Vec<Leaf> {
    vec![
        leaf("button", ViewKind::Button, Props::Button(ButtonProps { label: TextBuf::new(b"OK").unwrap(), style: ButtonStyle::Filled, on_tap: 1 })),
        leaf("button_long", ViewKind::Button, Props::Button(ButtonProps { label: TextBuf::new(b"Cancel").unwrap(), style: ButtonStyle::Outlined, on_tap: 2 })),
        leaf("toggle", ViewKind::Toggle, Props::Toggle(ToggleProps { checked: true, on_change: 3 })),
        leaf("slider", ViewKind::Slider, Props::Slider(SliderProps { value: 250, min: 0, max: 1000, on_change: 4 })),
        leaf("progress", ViewKind::Progress, Props::Progress(ProgressProps { value: 500, style: ProgressStyle::Linear })),
        leaf("check", ViewKind::Check, Props::Check(CheckProps { checked: true, on_change: 5 })),
        leaf("check_off", ViewKind::Check, Props::Check(CheckProps { checked: false, on_change: 5 })),
        leaf("radio", ViewKind::Radio, Props::Radio(RadioProps { selected: true, group: 1, on_change: 6 })),
        leaf("step", ViewKind::Step, Props::Step(StepProps { value: 3, min: 0, max: 9, step: 1, on_change: 7 })),
        leaf("seg", ViewKind::Seg, Props::Seg(SegProps { segment_count: 3, active: 1, on_change: 8 })),
        leaf("sbar_h", ViewKind::Sbar, Props::Sbar(SbarProps { orientation: Orientation::Horizontal, thumb_start: 200, thumb_end: 700 })),
        leaf("sbar_v", ViewKind::Sbar, Props::Sbar(SbarProps { orientation: Orientation::Vertical, thumb_start: 100, thumb_end: 600 })),
        leaf("badge", ViewKind::Badge, Props::Badge(BadgeProps { count: 5, show_dot: false })),
        leaf("badge_dot", ViewKind::Badge, Props::Badge(BadgeProps { count: 0, show_dot: true })),
        leaf("select", ViewKind::Select, Props::Select(SelectProps { option_count: 3, selected: 1, on_change: 9 })),
        leaf("input", ViewKind::Input, Props::Input(InputProps { placeholder: TextBuf::new(b"Type").unwrap(), max_len: 16, input_kind: InputKind::Text })),
        leaf("edit", ViewKind::Edit, Props::Edit(EditProps { placeholder: TextBuf::new(b"Notes").unwrap(), max_len: 64, max_lines: 3, readonly: false })),
        leaf("canvas", ViewKind::Canvas, Props::Canvas(berry_ui::desc::CanvasProps { paint_ops: 0 })),
        leaf("datepick", ViewKind::DatePick, Props::DatePick(DatePickProps { year: 2026, month: 12, day: 2, min_year: 2000, max_year: 2100, on_change: 10 })),
        leaf("timepick", ViewKind::TimePick, Props::TimePick(TimePickProps { hour: 9, minute: 41, use_24h: true, on_change: 11 })),
        leaf("tip", ViewKind::Tip, Props::Tip(TipProps { text: TextBuf::new(b"Tip").unwrap(), placement: TipPlacement::Top })),
        leaf("chip", ViewKind::Chip, Props::Chip(ChipProps { label: TextBuf::new(b"Hi").unwrap(), selected: false, on_tap: 12 })),
        leaf("fab", ViewKind::Fab, Props::Fab(FabProps { icon: 0, extended_label: TextBuf::new(b"").unwrap(), on_tap: 13 })),
        leaf("fab_ext", ViewKind::Fab, Props::Fab(FabProps { icon: 0, extended_label: TextBuf::new(b"Add").unwrap(), on_tap: 14 })),
        leaf("gauge", ViewKind::Gauge, Props::Gauge(GaugeProps { value: 750, style: GaugeStyle::Bar })),
        leaf("drag", ViewKind::DragReorder, Props::DragReorder(DragReorderProps { item_index: 0, total_items: 3, on_reorder: 15 })),
    ]
}

/// 叶场景：Root → Col(gap 0, Start){全家}。密度在建树前设。
fn leaf_scene(d: u32) -> (UiMain, Vec<NodeId>) {
    let mut ui = UiMain::new(1200, 4000);
    ui.set_symbol_pack(PACK).unwrap();
    ui.set_density(Density::from_int(d));
    let root = ui.root();
    let c = ui.add(root, vspec(ViewKind::Col, col(0, CrossAlign::Start))).unwrap();
    let ids = leaves().iter().map(|l| ui.add(c, vspec(l.kind, l.props)).unwrap()).collect();
    ui.layout();
    (ui, ids)
}

/// 带常量的容器场景：Root → Col(gap 0, Stretch){Divider, Tabs{Rect}, Collapse{Rect}, Refresh{Rect},
/// SwipeItem{Rect}, Card{Rect}}。应用给的像素（Col 宽、子 Rect 高）按 `vp(值, d)` 换算。
fn container_scene(d: u32) -> (UiMain, Vec<NodeId>) {
    let dens = Density::from_int(d);
    let mut ui = UiMain::new(3000, 3000);
    ui.set_density(dens);
    let root = ui.root();
    let c = ui
        .add(root, vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: Some(vp(900, dens)), h: None, cross: CrossAlign::Stretch })))
        .unwrap();
    let mut ids = Vec::new();
    ids.push(ui.add(c, vspec(ViewKind::Divider, Props::Divider(DividerProps { thickness: 2, inset_start: 0, inset_end: 0 }))).unwrap());
    let tabs = ui.add(c, vspec(ViewKind::Tabs, Props::Tabs(TabsProps { tab_count: 2, active: 1, on_switch: 21 }))).unwrap();
    let tabs_child = ui.add(tabs, vspec(ViewKind::Rect, rect(BG_PAGE, vp(40, dens)))).unwrap();
    ids.push(tabs);
    let collapse = ui.add(c, vspec(ViewKind::Collapse, Props::Collapse(CollapseProps { expanded: true, on_toggle: 22 }))).unwrap();
    let collapse_child = ui.add(collapse, vspec(ViewKind::Rect, rect(BG_PAGE, vp(30, dens)))).unwrap();
    ids.push(collapse);
    let refresh = ui.add(c, vspec(ViewKind::Refresh, Props::Refresh(RefreshProps { refreshing: false, offset: 500, on_refresh: 23 }))).unwrap();
    ids.push(ui.add(refresh, vspec(ViewKind::Rect, rect(BG_PAGE, vp(60, dens)))).unwrap());
    // SwipeItem 是零内在高的叶节点；权重使它分到定高 Col 的主轴空间。
    let swipe_row = ui
        .add(c, vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: None, h: Some(vp(60, dens)), cross: CrossAlign::Stretch })))
        .unwrap();
    let swipe = ui.add(swipe_row, vspec(ViewKind::SwipeItem, Props::SwipeItem(SwipeItemProps { action_count: 1, reveal_start: 500, reveal_end: 0, on_action: 24 }))).unwrap();
    ui.set_flex(swipe, 1).unwrap();
    ids.push(swipe);
    let card = ui.add(c, vspec(ViewKind::Card, Props::Card(CardProps { elevation: 2, corner_radius: 0 }))).unwrap();
    ids.push(ui.add(card, vspec(ViewKind::Rect, rect(BG_PAGE, vp(60, dens)))).unwrap());
    // 子节点排在父后面：Tabs 子、Collapse 子（看它们的 y = 条高/header 高）。
    ids.push(tabs_child);
    ids.push(collapse_child);
    ui.layout();
    (ui, ids)
}

/// Qr 单件场景（21 模块）。
fn qr_scene(d: u32) -> (UiMain, NodeId) {
    let mut ui = UiMain::new(600, 600);
    ui.set_density(Density::from_int(d));
    let root = ui.root();
    let qr = ui
        .add(root, vspec(ViewKind::Qr, Props::Qr(QrProps { module_count: 21, dark_color: 0x10_20_30, light_color: 0xF0_F0_F0 })))
        .unwrap();
    ui.layout();
    (ui, qr)
}

/// FULL 帧的显示清单（点阵路径——`Ui::paint`）。
fn paint_full(ui: &mut UiMain) -> DisplayList<'static> {
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 256].into_boxed_slice());
    let mut enc = CommandEncoder::new();
    ui.paint(scr, &mut enc);
    enc.finish()
}

/// 对拍用的形状：填充矩形 / 解析抗锯齿圆角填充 / 符号蒙版（文字的不算）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Fill(i32, i32, i32, i32, Color),
    Rounded(i32, i32, i32, i32, u32, Color),
    Mask(u32, u32, i32, i32, Color),
}

fn shapes(dl: &DisplayList, masks: bool) -> Vec<Shape> {
    dl.iter()
        .filter_map(|c| match c {
            Cmd::FillRect { rect, paint } => Some(Shape::Fill(rect.x, rect.y, rect.w, rect.h, paint.color)),
            Cmd::FillRectRoundedA { rect, radius, color, .. } => Some(Shape::Rounded(rect.x, rect.y, rect.w, rect.h, *radius, *color)),
            Cmd::FillMask { mask, x, y, color, .. } if masks => Some(Shape::Mask(mask.w, mask.h, *x, *y, *color)),
            _ => None,
        })
        .collect()
}

fn scaled(s: Shape, k: i32) -> Shape {
    let m = |v: i32| v * k;
    match s {
        Shape::Fill(x, y, w, h, c) => Shape::Fill(m(x), m(y), m(w), m(h), c),
        Shape::Rounded(x, y, w, h, r, c) => Shape::Rounded(m(x), m(y), m(w), m(h), r * k as u32, c),
        Shape::Mask(w, h, x, y, c) => Shape::Mask(w * k as u32, h * k as u32, m(x), m(y), c),
    }
}

/// 两个密度的显示清单对拍：形状序列逐条恰成倍、颜色与次序相同、条数相同。
fn assert_shapes_scale(dl_d: &DisplayList, dl_1: &DisplayList, k: i32, what: &str) {
    let masks = !cfg!(feature = "vector"); // 文字引擎在位时文字也是 FillMask/FillMasks——只对拍矩形
    let a = shapes(dl_d, masks);
    let e = shapes(dl_1, masks).iter().map(|&s| scaled(s, k)).collect::<Vec<_>>();
    assert_eq!(a.len(), e.len(), "{what}: 形状条数不随密度变（1× {} 条，{k}× {} 条）", e.len(), a.len());
    for (i, (x, y)) in a.iter().zip(e.iter()).enumerate() {
        assert_eq!(x, y, "{what}: 第 {i} 条形状不是 {k} 倍");
    }
}

fn b(bounds: RectI) -> (i32, i32, i32, i32) {
    (bounds.x, bounds.y, bounds.w, bounds.h)
}

// ---------- ① 内在尺寸 ----------

/// 密度 2、3 下固定叶 kind 的 bounds 恰是 1 倍的整数倍（点阵供件：标签宽 = 字节数 × 字格宽）。
#[test]
fn leaf_intrinsic_sizes_scale_by_density() {
    let (ui1, ids1) = leaf_scene(1);
    let names = leaves().iter().map(|l| l.name).collect::<Vec<_>>();
    let one: Vec<(i32, i32, i32, i32)> = ids1.iter().map(|&id| b(ui1.bounds(id).unwrap())).collect();
    // 1 倍的锚值（v1 几何常量）：Button "OK" 64×48、"Cancel" 6×8+32=80 宽；Toggle 52×32；
    // Slider 200×44；Progress 200×8；Check/Radio 24；Step 120×36；Seg 3×80×36；Sbar 200×4 /
    // 4×200；Badge 1 位 16×16、圆点 16；Select/Input 200×48；Edit 200×96；Canvas 200；
    // DatePick 96×48；TimePick 64×48；Tip 3×8×16；Chip 2×8+16 × 32；Fab 56；扩展 56+8+24=88
    // ×56；Gauge 64；DragReorder 24×36。
    let expect_w = [64, 80, 52, 200, 200, 24, 24, 24, 120, 240, 200, 4, 16, 16, 200, 200, 200, 200, 96, 64, 24, 32, 56, 88, 64, 24];
    let expect_h = [48, 48, 32, 44, 8, 24, 24, 24, 36, 36, 4, 200, 16, 16, 48, 48, 96, 200, 48, 48, 16, 32, 56, 56, 64, 36];
    for (i, &(x, y, w, h)) in one.iter().enumerate() {
        assert_eq!((x, w, h), (0, expect_w[i], expect_h[i]), "{} @1×", names[i]);
        assert_eq!(y, one[..i].iter().map(|r| r.3).sum::<i32>(), "{} @1× 的纵向游标", names[i]);
    }
    for d in [2u32, 3] {
        let (uid, idsd) = leaf_scene(d);
        let k = d as i32;
        for (i, &id) in idsd.iter().enumerate() {
            let r = b(uid.bounds(id).unwrap());
            let e = one[i];
            assert_eq!(r, (e.0 * k, e.1 * k, e.2 * k, e.3 * k), "{} @{d}×", names[i]);
        }
    }
}

/// Tabs 页签条高、Collapse header 高、Divider 厚度同律；Tabs/Collapse 的子起点随条高。
#[test]
fn container_constants_scale_by_density() {
    let (ui1, ids1) = container_scene(1);
    let one: Vec<(i32, i32, i32, i32)> = ids1.iter().map(|&id| b(ui1.bounds(id).unwrap())).collect();
    // Divider 900×2；Tabs 是内在型叶（不吃 avail）：max(子 0, 96) 宽 × (48+40)；Collapse
    // 900×(32+30)；Refresh/SwipeItem 900×60；Card 900×60；Tabs 子 y=48 h=40（宽随 Tabs 96）；
    // Collapse 子 y=32 h=30。
    assert_eq!(one[0], (0, 0, 900, 2), "divider @1×");
    assert_eq!(one[1], (0, 2, 96, 88), "tabs @1×");
    assert_eq!(one[2], (0, 90, 900, 62), "collapse @1×");
    assert_eq!(one[3], (0, 152, 900, 60), "refresh @1×");
    assert_eq!(one[4], (0, 212, 900, 60), "swipe @1× uses the full row height");
    assert_eq!(one[6], (0, 2 + 48, 96, 40), "tabs 子 @1×");
    assert_eq!(one[7], (0, 90 + 32, 900, 30), "collapse 子 @1×");
    for d in [2u32, 3] {
        let (uid, idsd) = container_scene(d);
        let k = d as i32;
        for (i, &id) in idsd.iter().enumerate() {
            let r = b(uid.bounds(id).unwrap());
            let e = one[i];
            assert_eq!(r, (e.0 * k, e.1 * k, e.2 * k, e.3 * k), "容器场景第 {i} 个节点 @{d}×");
        }
        let g = uid.geom();
        assert_eq!((g.tabs_bar_h, g.collapse_header_h), (48 * d, 32 * d));
        // 子的绝对起点 = 父的 y + 条高/header 高。
        assert_eq!(b(uid.bounds(idsd[6]).unwrap()).1 - b(uid.bounds(idsd[1]).unwrap()).1, 48 * k, "Tabs 子起点 = 条高 @{d}×");
        assert_eq!(b(uid.bounds(idsd[7]).unwrap()).1 - b(uid.bounds(idsd[2]).unwrap()).1, 32 * k, "Collapse 子起点 = header 高 @{d}×");
    }
}

/// `Ui::geom` / `KindGeom::at`：乘过密度的几何面 + 标签字号；越域夹边档。
#[test]
fn kind_geom_follows_density() {
    let mut ui = UiMain::new(400, 300);
    assert_eq!(ui.density(), Density::ONE, "缺省 1 倍");
    let g1 = ui.geom();
    assert_eq!(KindGeom::at(Density::new(0, 1)), g1, "0 夹到 1");
    assert_eq!(KindGeom::at(Density::ONE), g1);
    assert_eq!(KindGeom::at(Density::new(9, 1)), KindGeom::at(Density::MAX), "超上限夹到上限");
    assert_eq!(
        (g1.button_min_w, g1.button_h, g1.button_pad_x, g1.toggle_w, g1.toggle_h, g1.slider_w, g1.slider_h),
        (64, 48, 32, 52, 32, 200, 44)
    );
    assert_eq!((g1.progress_w, g1.progress_h, g1.check, g1.radio, g1.step_w, g1.step_h, g1.seg_w, g1.seg_h), (200, 8, 24, 24, 120, 36, 80, 36));
    assert_eq!(
        (g1.tabs_bar_h, g1.sbar_long, g1.sbar_thick, g1.badge_d, g1.select_w, g1.input_w, g1.input_h, g1.edit_w, g1.edit_h),
        (48, 200, 4, 16, 200, 200, 48, 200, 96)
    );
    assert_eq!((g1.chip_h, g1.chip_pad_x, g1.fab_d, g1.tip_h, g1.collapse_header_h), (32, 16, 56, 16, 32));
    assert_eq!(g1.label, FontSize::S8x16);
    ui.set_density(Density::THREE);
    let g3 = ui.geom();
    assert_eq!(
        (g3.button_min_w, g3.button_h, g3.button_pad_x, g3.toggle_w, g3.toggle_h, g3.slider_w, g3.slider_h),
        (192, 144, 96, 156, 96, 600, 132)
    );
    assert_eq!((g3.progress_w, g3.progress_h, g3.check, g3.radio, g3.step_w, g3.step_h, g3.seg_w, g3.seg_h), (600, 24, 72, 72, 360, 108, 240, 108));
    assert_eq!(
        (g3.tabs_bar_h, g3.sbar_long, g3.sbar_thick, g3.badge_d, g3.select_w, g3.input_w, g3.input_h, g3.edit_w, g3.edit_h),
        (144, 600, 12, 48, 600, 600, 144, 600, 288)
    );
    assert_eq!((g3.chip_h, g3.chip_pad_x, g3.fab_d, g3.tip_h, g3.collapse_header_h), (96, 48, 168, 48, 96));
    assert_eq!(g3.label, FontSize::S24x48);
    ui.set_density(Density::TWO);
    assert_eq!(ui.geom().label, FontSize::S16x32);
    assert_eq!((ui.geom().button_h, ui.geom().input_h, ui.geom().chip_h), (96, 96, 64));
}

// ---------- ② 命令流结构 ----------

/// 同一场景在密度 3 与密度 1 下：除文字命令外，每条形状恰是 3 倍、颜色与次序相同。
#[test]
fn display_list_shapes_are_3x_at_density_3() {
    for d in [2u32, 3] {
        let (mut ui_d, _) = leaf_scene(d);
        let (mut ui_1, _) = leaf_scene(1);
        let dl_d = paint_full(&mut ui_d);
        let dl_1 = paint_full(&mut ui_1);
        assert_shapes_scale(&dl_d, &dl_1, d as i32, &format!("叶场景 @{d}×"));

        let (mut ui_d, _) = container_scene(d);
        let (mut ui_1, _) = container_scene(1);
        assert_shapes_scale(&paint_full(&mut ui_d), &paint_full(&mut ui_1), d as i32, &format!("容器场景 @{d}×"));

        let (mut ui_d, qr_d) = qr_scene(d);
        let (mut ui_1, qr_1) = qr_scene(1);
        assert_eq!((b(ui_d.bounds(qr_d).unwrap()), b(ui_1.bounds(qr_1).unwrap())), ((0, 0, 84 * d as i32, 84 * d as i32), (0, 0, 84, 84)), "Qr 内在 = 21 × 4×密度");
        let (dl_d, dl_1) = (paint_full(&mut ui_d), paint_full(&mut ui_1));
        assert_shapes_scale(&dl_d, &dl_1, d as i32, &format!("Qr @{d}×"));
        assert_eq!(dl_d.iter().count(), dl_1.iter().count(), "Qr 的命令数不随密度变");
    }
}

// ---------- ③ 标签字号 ----------

/// 密度 3 下 Button 标签走 S24x48：点阵路径的字形 run 图集字格 24×48、落位是 1 倍的 3 倍。
#[cfg(not(feature = "vector"))]
#[test]
fn label_font_is_24x48_at_density_3() {
    let (mut ui, ids) = leaf_scene(3);
    let dl = paint_full(&mut ui);
    let btn = ui.bounds(ids[0]).unwrap();
    assert_eq!(b(btn), (0, 0, 192, 144), "OK = 2 字节 × 24 + 96 = 144 → 下限 192");
    let runs: Vec<(&dyn berry_gfx::font::GlyphAtlas, Vec<(u8, i32, i32)>)> = dl
        .iter()
        .filter_map(|c| match c {
            Cmd::DrawGlyphRun { run } => Some((run.atlas, run.glyphs.iter().map(|g| (g.ch, g.x, g.y)).collect())),
            _ => None,
        })
        .collect();
    let first = &runs[0];
    assert_eq!((first.0.cell_w(), first.0.cell_h()), (24, 48), "标签图集是 24×48 档");
    assert_eq!(first.1, vec![(b'O', 72, 48), (b'K', 96, 48)], "16 宽标签在 192 里居中 → x=72；48 高在 144 里居中 → y=48（都是 1 倍 24/16 的 3 倍）");
    let (mut ui1, _ids1) = leaf_scene(1);
    let dl1 = paint_full(&mut ui1);
    let first1: Vec<(u8, i32, i32)> = dl1
        .iter()
        .filter_map(|c| match c {
            Cmd::DrawGlyphRun { run } => Some(run.glyphs.iter().map(|g| (g.ch, g.x, g.y)).collect()),
            _ => None,
        })
        .next()
        .unwrap();
    assert_eq!(first1, vec![(b'O', 24, 16), (b'K', 32, 16)], "1 倍的锚（widgets.rs 钉板同值）");
    assert_eq!((first1[0].1 * 3, first1[0].2 * 3), (72, 48));
    // 没有文字走别的档：全部 run 的图集字格都是 24×48。
    for (atlas, _) in &runs {
        assert_eq!((atlas.cell_w(), atlas.cell_h()), (24, 48));
    }
    assert!(runs.len() >= 10, "Button×2、Step×3、Badge、Select、DatePick、TimePick、Tip、Chip、Fab 扩展标签都走点阵 run");
}

/// 密度 3 下 Button 标签经文字引擎落笔、字号档 S24x48（`geom().label`）：没有点阵 run，
/// 标签的墨落在按钮里的标签行带内（行框 48 高在 144 里居中 → 上沿 48）。两条落笔路都走。
#[cfg(feature = "vector")]
#[test]
fn label_font_is_24x48_at_density_3() {
    use berry_ui::vector::VectorText;
    const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");
    for stored in [false, true] {
        let (mut ui, ids) = leaf_scene(3);
        let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(berry_text::font::Font::parse(FONT).unwrap(), 0)));
        ui.set_text_engine(engine);
        ui.layout();
        let btn = ui.bounds(ids[0]).unwrap();
        assert_eq!(b(btn), (0, 0, 192, 144), "stored={stored}: OK = 2 字节 × 24 + 96 = 144 → 下限 192");
        assert_eq!(ui.geom().label, FontSize::S24x48);
        assert_eq!(ui.geom().label.cell_h(), 48, "引擎量出的标签高 = cell_h = 48");
        let w = ui.text_width_px(b"OK", FontSize::S24x48) as i32;
        let dl = paint_text(&mut ui, stored);
        assert!(!dl.iter().any(|c| matches!(c, Cmd::DrawGlyphRun { .. })), "stored={stored}: 标签不走点阵");
        // 标签的墨：整段并图是一条 FillMask、字形存储是一条 FillMasks——都落在按钮里、
        // 标签行带（48 高在 144 里居中 → y ∈ [48, 96)）内；行带里只有这枚按钮的墨
        //（别的叶都在 y ≥ 144）。字形的墨框比推进量出的行框可以左右多出一两个像素
        //（左 bearing 为负的字母），所以只要求与居中的行框 [72, 72+w) 相交、不出按钮。
        let mut ink = Vec::new();
        for c in dl.iter() {
            match c {
                Cmd::FillMask { mask, x, y, .. } => ink.push((*x, *y, mask.w as i32, mask.h as i32)),
                Cmd::FillMasks { masks, .. } => {
                    for m in masks.iter() {
                        ink.push((m.x, m.y, m.w as i32, m.h as i32));
                    }
                }
                _ => {}
            }
        }
        let label_ink: Vec<_> = ink.iter().copied().filter(|&(_, y, _, _)| y >= 48 && y < 96).collect();
        assert!(!label_ink.is_empty(), "stored={stored}: 按钮里有标签的墨");
        let left = label_ink.iter().map(|i| i.0).min().unwrap();
        let right = label_ink.iter().map(|i| i.0 + i.2).max().unwrap();
        let top = label_ink.iter().map(|i| i.1).min().unwrap();
        let bottom = label_ink.iter().map(|i| i.1 + i.3).max().unwrap();
        assert!(left >= 72 - 8 && right <= 72 + w + 8, "stored={stored}: 标签墨横跨 [{left},{right})，贴着居中的行框 [72, {})", 72 + w);
        assert!(top >= 48 && bottom <= 96, "stored={stored}: 标签墨纵跨 [{top},{bottom})，在行带 [48,96) 里（字高 48 档）");
        assert!(bottom - top >= 24, "stored={stored}: S24x48 的 O/K 墨高 {top}..{bottom} 不低于 24 像素");
    }
}

// ---------- ④ 交互 ----------

/// 手机档（1080×1920，密度 3）：Toggle 的点击区随尺寸放大；Slider 行程内缩 30 像素、
/// 点在 75% 处得 750‰、两端钳 0/1000。
#[test]
fn toggle_and_slider_hit_mapping_at_density_3() {
    let mut ui = UiMain::new(1080, 1920);
    ui.set_density(Density::THREE);
    let root = ui.root();
    let c = ui.add(root, vspec(ViewKind::Col, col(0, CrossAlign::Start))).unwrap();
    let tog = ui.add(c, vspec(ViewKind::Toggle, Props::Toggle(ToggleProps { checked: false, on_change: 9 }))).unwrap();
    let sld = ui.add(c, vspec(ViewKind::Slider, Props::Slider(SliderProps { value: 0, min: 0, max: 1000, on_change: 11 }))).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(tog).unwrap()), (0, 0, 156, 96));
    let sld_b = b(ui.bounds(sld).unwrap());
    assert_eq!(sld_b, (0, 96, 600, 132));
    assert_eq!(ui.drag_slop_px(), 24, "大档闲散");

    // Toggle：点在 (140, 80)——1 倍开关（52×32）之外的角上，密度 3 的 156×96 里 → 翻转。
    pump(&mut ui, PHASE_DOWN, 140, 80, 1_000_000);
    pump(&mut ui, PHASE_UP, 140, 80, 2_000_000);
    let ev = ui.take_events();
    assert_eq!(ev.iter().map(|e| (e.event, e.value)).collect::<Vec<_>>(), vec![(9, 1)], "开关在放大后的角上也能点中");
    // 1 倍开关的界外、密度 3 的界外：(200, 80) 不命中。
    pump(&mut ui, PHASE_DOWN, 200, 80, 3_000_000);
    pump(&mut ui, PHASE_UP, 200, 80, 4_000_000);
    assert!(ui.take_events().is_empty(), "156 宽之外的点击不落开关");

    // Slider：按下 (400, 162)，越闲散移到 x=435 → DragStart 跳位：行程 = [30, 570]，
    // (435−30)/540 = 750‰。
    let sy = sld_b.1 + sld_b.3 / 2;
    let msgs = pump(&mut ui, PHASE_DOWN, 400, sy as u32, 5_000_000);
    assert!(matches!(msgs.as_slice(), [berry_ui::Msg::Press { .. }]));
    let msgs = pump(&mut ui, PHASE_MOVE, 435, sy as u32, 6_000_000);
    assert!(matches!(msgs.as_slice(), [berry_ui::Msg::DragStart { .. }]), "越 24 像素闲散触发拖拽");
    // 内缩 30：行程左端 x=30 → 0；再左仍 0；右端 570 → 1000；再右仍 1000。
    assert!(matches!(pump(&mut ui, PHASE_MOVE, 30, sy as u32, 7_000_000).as_slice(), [berry_ui::Msg::DragMove { .. }]));
    assert!(matches!(pump(&mut ui, PHASE_MOVE, 29, sy as u32, 8_000_000).as_slice(), [berry_ui::Msg::DragMove { .. }]));
    assert!(matches!(pump(&mut ui, PHASE_MOVE, 570, sy as u32, 9_000_000).as_slice(), [berry_ui::Msg::DragMove { .. }]));
    assert!(matches!(pump(&mut ui, PHASE_MOVE, 600, sy as u32, 10_000_000).as_slice(), [berry_ui::Msg::DragMove { .. }]));
    assert!(matches!(pump(&mut ui, PHASE_UP, 600, sy as u32, 11_000_000).as_slice(), [berry_ui::Msg::DragEnd { .. }]));
    let ev = ui.take_events();
    assert_eq!(ev.iter().map(|e| (e.event, e.value)).collect::<Vec<_>>(), vec![(11, 750), (11, 0), (11, 1000)], "值变才派发；内缩 30、两端钳");
    // 落笔同源：满值时圆心 x = 30 + 540 = 570、填充宽 570。
    let dl = paint_full(&mut ui);
    let rounded: Vec<(i32, i32, i32, i32, u32, Color)> = dl
        .iter()
        .filter_map(|c| match c {
            Cmd::FillRectRoundedA { rect, radius, color, .. } => Some((rect.x, rect.y, rect.w, rect.h, *radius, *color)),
            _ => None,
        })
        .collect();
    assert!(rounded.contains(&(0, 96 + 66 - 6, 570, 12, 6, ACCENT)), "轨厚 12、填充至圆心 570：{rounded:?}");
    assert!(rounded.contains(&(570 - 30, 96 + 66 - 30, 60, 60, 30, KNOB)), "拖动圆 60 径、圆心 570：{rounded:?}");
}

/// 单事件 pump（expected=0 → 重采样惰性——坐标透传）。返引擎给的 Msg。
fn pump(ui: &mut UiMain, phase: u8, x: u32, y: u32, ts: u64) -> Vec<berry_ui::Msg> {
    ui.push_pointer(PtrEvent::from_wire(phase, 1, x, y, ts, 0, 0)).unwrap();
    ui.pump_input(0).iter().copied().collect()
}

/// 密度 3 下输入框敲字：光标在「区带留白 18 + 文字宽」、高 48；点一下定光标按密度 3 的字宽算。
#[test]
fn input_typing_and_caret_at_density_3() {
    let mut ui = UiMain::new(1080, 1920);
    ui.set_density(Density::THREE);
    let root = ui.root();
    let inp = ui
        .add(root, vspec(ViewKind::Input, Props::Input(InputProps { placeholder: TextBuf::new(b"Type here").unwrap(), max_len: 32, input_kind: InputKind::Text })))
        .unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(inp).unwrap()), (0, 0, 600, 144));
    ui.set_focus(Some(inp)).unwrap();
    assert_eq!(ui.key_input(b'h', 0), KeyAct::Changed);
    assert_eq!(ui.key_input(b'i', 1), KeyAct::Changed);
    assert_eq!((ui.input_text(inp), ui.input_caret(inp)), (Some(&b"hi"[..]), Some(2)));
    let char_w = char_width(&ui);
    assert_eq!(char_w, 24, "点阵 S24x48 字宽 24");
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let mut enc = CommandEncoder::new();
    ui.drain_damage();
    ui.wake(0);
    ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    let mut carets = Vec::new();
    for c in dl.iter() {
        if let Cmd::FillRect { rect, paint } = c {
            if paint.color == INPUT_FOCUS_RING && rect.w == 6 && rect.h == 48 {
                carets.push((rect.x, rect.y));
            }
        }
    }
    assert_eq!(carets, vec![(18 + 2 * char_w, 48)], "光标 = 区带留白 18 + 文字宽 48；行框 48 高在 144 里居中 → y=48");

    // 点一下定光标：文字 hello，点在第二、三字界之间靠第二界（x = 18 + 2×24 + 1）。
    ui.set_input_text(inp, b"hello").unwrap();
    let x = 18 + 2 * char_w + 1;
    for phase in [PHASE_DOWN, PHASE_UP] {
        ui.push_pointer(PtrEvent::from_wire(phase, 1, x as u32, 72, 1_000_000, 0, 0)).unwrap();
        ui.pump_input(0);
    }
    assert_eq!(ui.input_caret(inp), Some(2), "密度 3 的字宽算出的最近字界");
}

/// 文字引擎在位时（feature `vector`）同样的输入框：光标 = 18 + 引擎量的 S24x48 文字宽；
/// 两条落笔路都走。
#[cfg(feature = "vector")]
#[test]
fn input_typing_and_caret_at_density_3_vector() {
    use berry_ui::vector::VectorText;
    const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");
    for stored in [false, true] {
        let mut ui = UiMain::new(1080, 1920);
        ui.set_density(Density::THREE);
        let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(berry_text::font::Font::parse(FONT).unwrap(), 0)));
        ui.set_text_engine(engine);
        let root = ui.root();
        let inp = ui
            .add(root, vspec(ViewKind::Input, Props::Input(InputProps { placeholder: TextBuf::new(b"Type here").unwrap(), max_len: 32, input_kind: InputKind::Text })))
            .unwrap();
        ui.layout();
        assert_eq!(b(ui.bounds(inp).unwrap()), (0, 0, 600, 144));
        ui.set_focus(Some(inp)).unwrap();
        assert_eq!(ui.key_input(b'h', 0), KeyAct::Changed);
        assert_eq!(ui.key_input(b'i', 1), KeyAct::Changed);
        let w = ui.text_width_px(b"hi", FontSize::S24x48) as i32;
        let dl = paint_text(&mut ui, stored);
        let mut carets = Vec::new();
        for c in dl.iter() {
            if let Cmd::FillRect { rect, paint } = c {
                if paint.color == INPUT_FOCUS_RING && rect.w == 6 && rect.h == 48 {
                    carets.push((rect.x, rect.y));
                }
            }
        }
        assert_eq!(carets, vec![(18 + w, 48)], "stored={stored}: 光标 = 区带留白 18 + 引擎量的文字宽 {w}");
        ui.set_input_text(inp, b"hello").unwrap();
        let x = 18 + ui.text_width_px(b"he", FontSize::S24x48) as i32 + 1;
        for phase in [PHASE_DOWN, PHASE_UP] {
            ui.push_pointer(PtrEvent::from_wire(phase, 1, x as u32, 72, 1_000_000, 0, 0)).unwrap();
            ui.pump_input(0);
        }
        assert_eq!(ui.input_caret(inp), Some(2), "stored={stored}: 点一下定光标按 S24x48 的字宽算");
    }
}

/// 点阵 S24x48 的字宽（M 在三档点阵下就是字格宽 24）。
fn char_width(ui: &UiMain) -> i32 {
    ui.text_width_px(b"M", FontSize::S24x48) as i32
}

/// 文字引擎在位时的一帧（feature `vector`）：`stored` = 递了落笔清单（字形存储那一路）。
#[cfg(feature = "vector")]
fn paint_text(ui: &mut UiMain, stored: bool) -> DisplayList<'static> {
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 256].into_boxed_slice());
    let text = if stored {
        let (bytes, records) = store(512 * 1024, 1024);
        berry_ui::TextScratch { bytes, glyphs: records }
    } else {
        let bytes: &'static mut [u8] = Box::leak(vec![0u8; 2 * 1024 * 1024].into_boxed_slice());
        berry_ui::TextScratch { bytes, glyphs: &mut [] }
    };
    let mut enc = CommandEncoder::new();
    ui.paint_text(scr, text, &mut enc);
    enc.finish()
}

#[cfg(feature = "vector")]
fn store(bytes: usize, records: usize) -> (&'static mut [u8], &'static mut [berry_gfx::cmd::MaskRef]) {
    use berry_gfx::cmd::MaskRef;
    let b: &'static mut [u8] = Box::leak(vec![0u8; bytes].into_boxed_slice());
    let r: &'static mut [MaskRef] = Box::leak(vec![MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; records].into_boxed_slice());
    (b, r)
}

// ---------- ⑤ set_density ----------

/// 夹取（0、7 → 1、3）；同值重设零 damage；改值后全树重排、下一帧整帧。
#[test]
fn set_density_clamps_and_is_idempotent() {
    let mut ui = UiMain::new(400, 300);
    assert_eq!(ui.density(), Density::ONE);
    assert_eq!(ui.set_density(Density::new(0, 1)), Density::ONE, "0 夹到 1");
    assert!(ui.damage().is_empty(), "同值重设零动静");
    assert_eq!(ui.set_density(Density::ONE), Density::ONE);
    assert!(ui.damage().is_empty());
    let root = ui.root();
    let c = ui.add(root, vspec(ViewKind::Col, col(0, CrossAlign::Start))).unwrap();
    let btn = ui
        .add(c, vspec(ViewKind::Button, Props::Button(ButtonProps { label: TextBuf::new(b"OK").unwrap(), style: ButtonStyle::Filled, on_tap: 7 })))
        .unwrap();
    let stat = ui.layout();
    assert_eq!((stat.measured, stat.placed), (3, 3));
    assert_eq!(b(ui.bounds(btn).unwrap()), (0, 0, 64, 48));
    ui.drain_damage();
    assert_eq!(ui.set_density(Density::new(9, 1)), Density::MAX, "超上限夹到 6/1");
    assert_eq!(ui.density(), Density::MAX);
    assert_eq!(ui.set_density(Density::THREE), Density::THREE);
    assert_eq!(ui.density(), Density::THREE);
    assert!(ui.damage().full, "改值 → FULL damage");
    assert_eq!(ui.set_density(Density::THREE), Density::THREE, "同值重设");
    let stat = ui.layout();
    assert_eq!((stat.measured, stat.placed), (3, 3), "改值后全树重测重摆");
    assert_eq!(b(ui.bounds(btn).unwrap()), (0, 0, 192, 144));
    ui.drain_damage();
    assert_eq!(ui.set_density(Density::THREE), Density::THREE);
    assert!(ui.damage().is_empty(), "同值重设：不置脏、不重排");
    assert_eq!(ui.layout().measured, 0, "全缓存命中");
    // 改值后的下一帧是整帧。
    ui.set_density(Density::TWO);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 16].into_boxed_slice());
    let mut enc = CommandEncoder::new();
    let out = ui.render_frame(0, scr, &mut enc);
    assert!(out.drew && out.damage.full, "整帧");
    assert_eq!(b(ui.bounds(btn).unwrap()), (0, 0, 128, 96));
}

// ---------- ⑥ 软光栅一屏 ----------

/// 密度 3 的一屏（1080×1920）软光栅画出来：按钮底色落在该落的地方；`GALLERY_DENSITY_DUMP`
/// 给了目录就落一张 `density3.ppm`。
#[test]
fn density3_screen_renders_and_dumps() {
    const W: u32 = 1080;
    const H: u32 = 1920;
    let mut ui = UiMain::new(W, H);
    ui.set_symbol_pack(PACK).unwrap();
    ui.set_density(Density::THREE);
    let root = ui.root();
    let pad = ui.add(root, vspec(ViewKind::Pad, Props::Pad(PadProps { all: 72 }))).unwrap();
    let c = ui.add(pad, vspec(ViewKind::Col, col(36, CrossAlign::Stretch))).unwrap();
    let btn = ui.add(c, vspec(ViewKind::Button, Props::Button(ButtonProps { label: TextBuf::new(b"Get started").unwrap(), style: ButtonStyle::Filled, on_tap: 1 }))).unwrap();
    ui.add(c, vspec(ViewKind::Button, Props::Button(ButtonProps { label: TextBuf::new(b"Learn more").unwrap(), style: ButtonStyle::Outlined, on_tap: 2 }))).unwrap();
    let r1 = ui.add(c, vspec(ViewKind::Row, Props::Row(RowProps { gap: 36, w: None, h: None, cross: CrossAlign::Center }))).unwrap();
    ui.add(r1, vspec(ViewKind::Toggle, Props::Toggle(ToggleProps { checked: true, on_change: 3 }))).unwrap();
    ui.add(r1, vspec(ViewKind::Chip, Props::Chip(ChipProps { label: TextBuf::new(b"Wi-Fi").unwrap(), selected: true, on_tap: 4 }))).unwrap();
    ui.add(r1, vspec(ViewKind::Chip, Props::Chip(ChipProps { label: TextBuf::new(b"Bluetooth").unwrap(), selected: false, on_tap: 5 }))).unwrap();
    ui.add(c, vspec(ViewKind::Slider, Props::Slider(SliderProps { value: 300, min: 0, max: 1000, on_change: 6 }))).unwrap();
    ui.add(c, vspec(ViewKind::Progress, Props::Progress(ProgressProps { value: 600, style: ProgressStyle::Linear }))).unwrap();
    let inp = ui
        .add(c, vspec(ViewKind::Input, Props::Input(InputProps { placeholder: TextBuf::new(b"Search").unwrap(), max_len: 32, input_kind: InputKind::Text })))
        .unwrap();
    let r2 = ui.add(c, vspec(ViewKind::Row, Props::Row(RowProps { gap: 36, w: None, h: None, cross: CrossAlign::Center }))).unwrap();
    ui.add(r2, vspec(ViewKind::Check, Props::Check(CheckProps { checked: true, on_change: 7 }))).unwrap();
    ui.add(r2, vspec(ViewKind::Radio, Props::Radio(RadioProps { selected: true, group: 1, on_change: 8 }))).unwrap();
    ui.add(r2, vspec(ViewKind::Step, Props::Step(StepProps { value: 3, min: 0, max: 9, step: 1, on_change: 9 }))).unwrap();
    ui.add(c, vspec(ViewKind::Seg, Props::Seg(SegProps { segment_count: 3, active: 0, on_change: 10 }))).unwrap();
    let r3 = ui.add(c, vspec(ViewKind::Row, Props::Row(RowProps { gap: 36, w: None, h: None, cross: CrossAlign::Center }))).unwrap();
    ui.add(r3, vspec(ViewKind::Fab, Props::Fab(FabProps { icon: u32::from(berry_ui::pattern::icons::ADD), extended_label: TextBuf::new(b"").unwrap(), on_tap: 11 }))).unwrap();
    ui.add(r3, vspec(ViewKind::Fab, Props::Fab(FabProps { icon: u32::from(berry_ui::pattern::icons::ADD), extended_label: TextBuf::new(b"Add").unwrap(), on_tap: 12 }))).unwrap();
    let card = ui.add(c, vspec(ViewKind::Card, Props::Card(CardProps { elevation: 2, corner_radius: 0 }))).unwrap();
    let card_col = ui.add(card, vspec(ViewKind::Col, col(12, CrossAlign::Stretch))).unwrap();
    ui.add(card_col, vspec(ViewKind::Text, text(b"Card title", FontSize::S24x48))).unwrap();
    ui.add(card_col, vspec(ViewKind::Text, text(b"Body text line", FontSize::S24x48))).unwrap();
    let r4 = ui.add(c, vspec(ViewKind::Row, Props::Row(RowProps { gap: 36, w: None, h: None, cross: CrossAlign::Center }))).unwrap();
    ui.add(r4, vspec(ViewKind::DatePick, Props::DatePick(DatePickProps { year: 2026, month: 12, day: 2, min_year: 2000, max_year: 2100, on_change: 13 }))).unwrap();
    ui.add(r4, vspec(ViewKind::TimePick, Props::TimePick(TimePickProps { hour: 9, minute: 41, use_24h: true, on_change: 14 }))).unwrap();
    ui.add(r4, vspec(ViewKind::Gauge, Props::Gauge(GaugeProps { value: 750, style: GaugeStyle::Bar }))).unwrap();
    ui.layout();
    assert_eq!(b(ui.bounds(btn).unwrap()), (72, 72, 11 * 24 + 96, 144), "Get started：11 字节 × 24 + 96 = 360 宽、144 高");
    assert_eq!(b(ui.bounds(inp).unwrap()).1, 72 + 144 + 36 + 144 + 36 + 96 + 36 + 132 + 36 + 24 + 36, "输入框的纵向落位");

    // 一帧：点阵路径（文字引擎在位时另走一遍引擎）。
    let fb = raster(&mut ui, None);
    let at = |fb: &[u8], x: usize, y: usize| -> [u8; 3] {
        let p = (y * W as usize + x) * 4;
        [fb[p + 2], fb[p + 1], fb[p]]
    };
    let accent = [ACCENT.r, ACCENT.g, ACCENT.b];
    let page = [BG_PAGE.r, BG_PAGE.g, BG_PAGE.b];
    assert_eq!(at(&fb, 10, 10), page, "页底");
    assert_eq!(at(&fb, 80, 144), accent, "按钮胶囊底（左缘中段、标签之外）");
    assert_eq!(at(&fb, 72 + 360 + 20, 100), page, "按钮右边是页底");
    let input_top = 72 + 144 + 36 + 144 + 36 + 96 + 36 + 132 + 36 + 24 + 36;
    assert_eq!(at(&fb, 300, input_top + 72), [0xFF, 0xFF, 0xFF], "输入框内沿是白底（占位字之外）");

    #[cfg(feature = "vector")]
    {
        use berry_ui::vector::VectorText;
        const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");
        let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(berry_text::font::Font::parse(FONT).unwrap(), 0)));
        ui.set_text_engine(engine);
        ui.layout();
        let fb = raster(&mut ui, Some(2 * 1024 * 1024));
        assert_eq!(at(&fb, 80, 144), accent, "文字引擎在位：按钮胶囊底仍在");
        assert_eq!(ui.text_tally().fallbacks, 0, "作画暂存区够大，没有文字退回点阵");
        dump_ppm(&fb);
    }
    #[cfg(not(feature = "vector"))]
    dump_ppm(&fb);
}

/// 画一帧到 RGBx 帧缓冲（清屏为页底色）。`bytes` = 文字引擎在位时的作画暂存区大小。
fn raster(ui: &mut UiMain, text_bytes: Option<usize>) -> Vec<u8> {
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 256].into_boxed_slice());
    let mut enc = CommandEncoder::new();
    match text_bytes {
        Some(n) => {
            let bytes: &'static mut [u8] = Box::leak(vec![0u8; n].into_boxed_slice());
            ui.paint_text(scr, berry_ui::TextScratch { bytes, glyphs: &mut [] }, &mut enc);
        }
        None => {
            ui.paint(scr, &mut enc);
        }
    }
    let dl = enc.finish();
    let stride = 1080usize * 4;
    let desc = TextureDesc::new(1080usize, 1920usize, stride, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0u8; stride * 1920];
    // 整帧清成页底色（应用首帧的做法——damage_multi.rs 同形）。
    let pass = PassDescriptor::clear(BG_PAGE.r, BG_PAGE.g, BG_PAGE.b);
    Queue::new().submit(&dl, &mut fb, &desc, &pass).unwrap();
    fb
}

/// `GALLERY_DENSITY_DUMP` 给了目录才落盘：`<目录>/density3.ppm`（P6，RGB）。
fn dump_ppm(fb: &[u8]) {
    let Ok(dir) = std::env::var("GALLERY_DENSITY_DUMP") else { return };
    if dir.is_empty() {
        return;
    }
    let (w, h) = (1080usize, 1920usize);
    let stride = w * 4;
    let mut body = format!("P6\n{w} {h}\n255\n").into_bytes();
    for y in 0..h {
        for px in fb[y * stride..y * stride + stride].chunks_exact(4) {
            body.push(px[2]);
            body.push(px[1]);
            body.push(px[0]);
        }
    }
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(std::path::Path::new(&dir).join("density3.ppm"), &body).unwrap();
}
