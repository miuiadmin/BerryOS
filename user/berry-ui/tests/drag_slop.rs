//! 手指闲散按档位取（`Ui::new` 按视口档位取缺省、`set_drag_slop_px` 可改）
//! 的宿主用例：大档 24 像素（8vp @3）、紧凑档 8 像素。
//!
//! 纪律：确定性、断言值级、只用公共 API。

use berry_gfx::cmd::Color;
use berry_guiproto::{PHASE_DOWN, PHASE_MOVE, PHASE_UP};
use berry_ui::desc::{Axis, ColProps, Msg, Props, RectProps, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::{drag_slop_px_for, NodeId, UiMain, DRAG_SLOP_BIG_PX, DRAG_SLOP_PX};

fn rect_spec(w: u32, h: u32) -> ViewSpec {
    ViewSpec {
        kind: berry_ui::ViewKind::Rect,
        key: 0,
        props: Props::Rect(RectProps { bg: Color { r: 1, g: 2, b: 3 }, w: Some(w), h: Some(h), radius: 0 }),
    }
}

/// 单叶树：Root → Col{Rect 200×200}（Root 对子是 (0,0) 起满幅 z-stack，定位
/// 须经 Col 游标）。
fn one_pane(ui: &mut UiMain) -> NodeId {
    let root = ui.root();
    let col = ui
        .add(
            root,
            ViewSpec {
                kind: berry_ui::ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }),
            },
        )
        .unwrap();
    let a = ui.add(col, rect_spec(200, 200)).unwrap();
    ui.layout();
    ui.drain_damage();
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 0, 200, 200));
    a
}

fn pump_one(ui: &mut UiMain, phase: u8, x: u32, y: u32, ts: u64) -> Vec<Msg> {
    let ev = berry_ui::hit::PtrEvent::from_wire(phase, 0, x, y, ts, 0, 0);
    ui.push_pointer(ev).unwrap();
    let out = ui.pump_input(0);
    out.iter().copied().collect()
}

#[test]
fn slop_constants_by_tier() {
    assert_eq!(DRAG_SLOP_PX, 8);
    assert_eq!(DRAG_SLOP_BIG_PX, 24);
    assert_eq!(drag_slop_px_for(true), 24);
    assert_eq!(drag_slop_px_for(false), 8);
}

#[test]
fn default_slop_follows_viewport_tier() {
    // 密度 >= 2× 的显示（1080×1920、1920×1080、720×1600、1280×800）取 24 像素；
    // 低于 2×（800×600 = 5/3、600×480 = 4/3）取 8 像素。
    assert_eq!(UiMain::new(1080, 1920).drag_slop_px(), 24);
    assert_eq!(UiMain::new(1920, 1080).drag_slop_px(), 24);
    assert_eq!(UiMain::new(720, 1600).drag_slop_px(), 24);
    assert_eq!(UiMain::new(1280, 800).drag_slop_px(), 24);
    assert_eq!(UiMain::new(800, 600).drag_slop_px(), 8);
    let mut ui = UiMain::new(800, 493);
    assert_eq!(ui.drag_slop_px(), 8);
    ui.set_drag_slop_px(drag_slop_px_for(true));
    assert_eq!(ui.drag_slop_px(), 24);
    // set_viewport 不重判；负值当 0。
    ui.set_viewport(800, 600);
    assert_eq!(ui.drag_slop_px(), 24);
    ui.set_drag_slop_px(-5);
    assert_eq!(ui.drag_slop_px(), 0);
}

/// 手势：DOWN(100,100) → MOVE(100+dx,100) → UP(100+dx,100)。返回消息序列。
fn tap_with_jitter(ui: &mut UiMain, dx: u32) -> Vec<Msg> {
    let mut msgs = pump_one(ui, PHASE_DOWN, 100, 100, 1);
    msgs.extend(pump_one(ui, PHASE_MOVE, 100 + dx, 100, 2));
    msgs.extend(pump_one(ui, PHASE_UP, 100 + dx, 100, 3));
    msgs
}

#[test]
fn big_tier_small_jitter_still_clicks_and_far_move_still_drags() {
    let mut ui = UiMain::new(1080, 1920);
    let a = one_pane(&mut ui);
    // 12 像素抖动（大档 24 之内）：Press → Release → Click，没有 DragStart。
    let msgs = tap_with_jitter(&mut ui, 12);
    assert_eq!(
        msgs,
        vec![
            Msg::Press { node: a, x: 100, y: 100 },
            Msg::Release { node: a, x: 112, y: 100 },
            Msg::Click { node: a }
        ]
    );
    // 恰在圈上（24：576 不严格大于 576）仍算点击。
    let msgs = tap_with_jitter(&mut ui, 24);
    assert!(msgs.iter().any(|m| matches!(m, Msg::Click { .. })), "圈上不出拖：{msgs:?}");
    // 圈外（25：625 > 576）→ DragStart（锁轴 X）→ DragEnd，没有 Click。
    let msgs = tap_with_jitter(&mut ui, 25);
    assert!(matches!(msgs[1], Msg::DragStart { axis: Axis::X, x: 125, y: 100, .. }), "{msgs:?}");
    assert!(matches!(msgs[2], Msg::DragEnd { .. }), "{msgs:?}");
    assert!(!msgs.iter().any(|m| matches!(m, Msg::Click { .. })), "{msgs:?}");
}

#[test]
fn compact_tier_twelve_px_jitter_is_a_drag() {
    // 对照：紧凑档（8 像素）同样的 12 像素抖动就是拖——两档确有分别。
    let mut ui = UiMain::new(800, 600);
    let _a = one_pane(&mut ui);
    let msgs = tap_with_jitter(&mut ui, 12);
    assert!(matches!(msgs[1], Msg::DragStart { .. }), "{msgs:?}");
    assert!(!msgs.iter().any(|m| matches!(m, Msg::Click { .. })), "{msgs:?}");
}
