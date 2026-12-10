//! 一帧里有多个 damage 矩形时，每个矩形的发射段裁到自己的矩形。叶子是整界发射的——面层
//! Rect 远比它的 damage 矩形大，光栅的脏域又是全部矩形的包络；不裁的话，后一段的面层会
//! 盖到前一段的矩形里，把它画好的内容抹掉（2026-12-02 实抓：信息页草稿框里落一个字、
//! 同一帧里选中的那枚短语片让位，草稿框从屏上不见，再碰它一下才回来）。
//!
//! 帧循环照应用的做法：引擎给 damage，光栅的脏域取全部矩形的包络、Load 加 Store（域外
//! 保持上一帧），帧缓冲跨帧保留。

use berry_gfx::cmd::{CommandEncoder, GlyphPos, Rect as GfxRect};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_ui::damage::DamageSet;
use berry_ui::desc::{ChipProps, ColProps, InputKind, InputProps, Props, RectProps, RowProps, TextBuf, ViewKind, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern;
use berry_ui::text_edit::KeyAct;
use berry_ui::components::PAGE_BG;
use berry_ui::theme::INPUT_FOCUS_RING;
use berry_ui::{NodeId, UiMain};

const W: usize = 400;
const H: usize = 200;

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn envelope(dmg: &DamageSet) -> GfxRect {
    let mut x0 = u32::MAX;
    let mut y0 = u32::MAX;
    let mut x1 = 0u32;
    let mut y1 = 0u32;
    for r in &dmg.rects[..usize::from(dmg.count)] {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x.saturating_add(r.w));
        y1 = y1.max(r.y.saturating_add(r.h));
    }
    GfxRect::new(x0 as i32, y0 as i32, x1.saturating_sub(x0) as i32, y1.saturating_sub(y0) as i32)
}

fn rects(dmg: &DamageSet) -> Vec<(i32, i32, i32, i32)> {
    dmg.rects[..usize::from(dmg.count)].iter().map(|r| (r.x as i32, r.y as i32, r.w as i32, r.h as i32)).collect()
}

/// 跨帧保留的帧缓冲；每帧照应用的做法提交。
struct Screen {
    fb: Vec<u8>,
    presented: usize,
}

impl Screen {
    fn frame(&mut self, ui: &mut UiMain) -> DamageSet {
        let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 256].into_boxed_slice());
        let mut enc = CommandEncoder::new();
        let out = ui.render_frame(0, scr, &mut enc);
        let dmg = out.damage;
        if !out.drew {
            return dmg;
        }
        let full = self.presented == 0 || dmg.full || dmg.count == 0;
        let pass = if full {
            PassDescriptor::clear(PAGE_BG.r, PAGE_BG.g, PAGE_BG.b)
        } else {
            PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(envelope(&dmg)))
        };
        let dl = enc.finish();
        let desc = TextureDesc::new(W, H, W * 4, TextureFormat::Rgbx).unwrap();
        Queue::new().submit(&dl, &mut self.fb, &desc, &pass).unwrap();
        self.presented += 1;
        dmg
    }

    /// (x, y) 处的颜色；帧缓冲的字节序是蓝、绿、红。
    fn rgb(&self, x: i32, y: i32) -> [u8; 3] {
        let p = (y as usize * W + x as usize) * 4;
        [self.fb[p + 2], self.fb[p + 1], self.fb[p]]
    }

    fn poke(&mut self, x: i32, y: i32, rgb: [u8; 3]) {
        let p = (y as usize * W + x as usize) * 4;
        self.fb[p] = rgb[2];
        self.fb[p + 1] = rgb[1];
        self.fb[p + 2] = rgb[0];
    }
}

/// 信息页输入区的树形：叠层[页面底色的面层， 列[留白, 短语片行, 留白, 草稿行[输入框], 留白]]。
fn scene() -> (UiMain, NodeId, NodeId) {
    let mut ui = UiMain::new(W as u32, H as u32);
    let root = ui.root();
    let area = pattern::stack(&mut ui, root).unwrap();
    ui.add(area, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: PAGE_BG, w: None, h: None, radius: 0 }))).unwrap();
    let col = ui
        .add(
            area,
            vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: Some(W as u32), h: None, cross: CrossAlign::Stretch })),
        )
        .unwrap();
    pattern::spacer(&mut ui, col, 1, 12).unwrap();
    let chips = ui
        .add(col, vspec(ViewKind::Row, Props::Row(RowProps { gap: 16, w: None, h: Some(32), cross: CrossAlign::Center })))
        .unwrap();
    pattern::chip(&mut ui, chips, b"Hello", false, 100).unwrap();
    let chip = pattern::chip(&mut ui, chips, b"Sounds good", false, 101).unwrap().node;
    pattern::spacer(&mut ui, col, 1, 12).unwrap();
    let row = ui
        .add(col, vspec(ViewKind::Row, Props::Row(RowProps { gap: 16, w: None, h: Some(48), cross: CrossAlign::Center })))
        .unwrap();
    let input = ui
        .add(
            row,
            vspec(ViewKind::Input, Props::Input(InputProps { placeholder: TextBuf::new(b"Type here").unwrap(), max_len: 32, input_kind: InputKind::Text })),
        )
        .unwrap();
    pattern::spacer(&mut ui, col, 1, 12).unwrap();
    ui.layout();
    (ui, chip, input)
}

fn chip_props(selected: bool) -> Props {
    Props::Chip(ChipProps { label: TextBuf::new(b"Sounds good").unwrap(), selected, on_tap: 101 })
}

type Rect4 = (i32, i32, i32, i32);

fn left_mid(r: Rect4) -> (i32, i32) {
    (r.0, r.1 + r.3 / 2)
}

/// 圆角之内的一个点：左缘中段往里 3 像素（胶囊的角是空的）。
fn inner_left(r: Rect4) -> (i32, i32) {
    (r.0 + 3, r.1 + r.3 / 2)
}

fn ring() -> [u8; 3] {
    [INPUT_FOCUS_RING.r, INPUT_FOCUS_RING.g, INPUT_FOCUS_RING.b]
}

/// 选中一枚短语片（照引擎 widget_react 的做法）并写草稿；返这一帧之后草稿框与那枚片的位置。
fn select_chip(ui: &mut UiMain, screen: &mut Screen, chip: NodeId, input: NodeId) -> (Rect4, Rect4) {
    ui.set_focus(Some(input)).unwrap();
    let input_rect = rects(&screen.frame(ui)).remove(0);
    assert_eq!(input_rect, (0, 56, 200, 48));
    ui.set_props(chip, chip_props(true)).unwrap();
    ui.set_input_text(input, b"Sounds good").unwrap();
    let chip_rect = rects(&screen.frame(ui)).into_iter().find(|r| r.3 == 32).expect("the chip's damage rect");
    assert_eq!(screen.rgb(left_mid(input_rect).0, left_mid(input_rect).1), ring(), "the focused box is on screen");
    (input_rect, chip_rect)
}

/// 草稿框那块 damage 在前、短语片那块在后：草稿框画好之后，短语片那一段的面层不得盖到它。
#[test]
fn a_later_damage_rect_does_not_erase_an_earlier_one() {
    let (mut ui, chip, input) = scene();
    let mut screen = Screen { fb: vec![0; W * H * 4], presented: 0 };
    screen.frame(&mut ui);
    let (input_rect, chip_rect) = select_chip(&mut ui, &mut screen, chip, input);
    let chip_selected = screen.rgb(inner_left(chip_rect).0, inner_left(chip_rect).1);
    // 两块矩形之间、包络之内的一个像素留个记号：这一帧不该碰它。
    let between = (chip_rect.0 + 3, chip_rect.1 + chip_rect.3 + 4);
    screen.poke(between.0, between.1, [7, 7, 7]);

    assert_eq!(ui.key_input(b'x', 0), KeyAct::Changed);
    ui.set_props(chip, chip_props(false)).unwrap();
    let dmg = screen.frame(&mut ui);
    assert_eq!(rects(&dmg), vec![input_rect, chip_rect], "the box's rect comes first, the chip's second");
    assert_eq!(screen.rgb(left_mid(input_rect).0, left_mid(input_rect).1), ring(), "the box is still on screen");
    assert_ne!(screen.rgb(inner_left(chip_rect).0, inner_left(chip_rect).1), chip_selected, "the chip is now unselected");
    assert_eq!(screen.rgb(between.0, between.1), [7, 7, 7], "a pixel between the two rects is outside both");
}

/// 次序反过来（短语片那块在前、草稿框那块在后）也是一样：两块各画各的。
#[test]
fn the_other_order_is_clean_too() {
    let (mut ui, chip, input) = scene();
    let mut screen = Screen { fb: vec![0; W * H * 4], presented: 0 };
    screen.frame(&mut ui);
    let (input_rect, chip_rect) = select_chip(&mut ui, &mut screen, chip, input);
    // 让片先脏、草稿框后脏：片取消选中，随后草稿框的文字换掉。
    ui.set_props(chip, chip_props(false)).unwrap();
    ui.set_input_text(input, b"Sounds good!").unwrap();
    let between = (chip_rect.0 + 3, chip_rect.1 + chip_rect.3 + 4);
    screen.poke(between.0, between.1, [7, 7, 7]);
    let dmg = screen.frame(&mut ui);
    assert_eq!(rects(&dmg), vec![chip_rect, input_rect], "the chip's rect comes first, the box's second");
    assert_eq!(screen.rgb(left_mid(input_rect).0, left_mid(input_rect).1), ring(), "the box is on screen");
    assert_eq!(screen.rgb(between.0, between.1), [7, 7, 7], "a pixel between the two rects is outside both");
}
