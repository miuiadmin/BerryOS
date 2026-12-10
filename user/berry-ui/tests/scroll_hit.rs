//! Scroll 视口命中面的宿主用例：paint 把溢出子裁到容器界，命中同律——按下点不在视口里就不进子树。
//!
//! 文件页的列表滚过之后，滚出视口的行在屏幕上与面包屑行、过滤行重叠，而列表区在页面里是更靠后的
//! 兄弟（z 序更高）；命中面若不按视口裁子树，点芯片时引擎报的是看不见的行，芯片的 on_tap 没机会跑。
//!
//! 纪律：确定性、断言值级、只用公共 API；对照组（滚出视口的行）在同一套步骤下必须被报为命中——
//! 证明断言有牙。

use berry_gfx::cmd::Color;
use berry_guiproto::{PHASE_DOWN, PHASE_UP};
use berry_ui::desc::{ColProps, Msg, Props, RectProps, ScrollProps, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern;
use berry_ui::hit::PtrEvent;
use berry_ui::{NodeId, ViewKind, UiMain};

const WHITE: Color = Color { r: 0xFF, g: 0xFF, b: 0xFF };
const BLACK: Color = Color { r: 0, g: 0, b: 0 };

fn rect(bg: Color, w: u32, h: u32) -> ViewSpec {
    ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { bg, w: Some(w), h: Some(h), radius: 0 }) }
}

/// 页 Col 200×300：头部 0..50（一块黑色 Rect 当「芯片行」，或一个 spacer Col 顶位）、Scroll 视口 50..150（内容三行各 100 高）、底部行 150..300。
struct Page {
    scroll: NodeId,
    head: NodeId,
    foot: NodeId,
    rows: [NodeId; 3],
}

fn build(head_is_rect: bool) -> (UiMain, Page) {
    let mut ui = UiMain::new(200, 300);
    let root = ui.root();
    let col = ui
        .add(
            root,
            ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: Some(200), h: Some(300), cross: CrossAlign::Stretch }) },
        )
        .unwrap();
    let head = if head_is_rect { ui.add(col, rect(BLACK, 200, 50)).unwrap() } else { pattern::spacer(&mut ui, col, 200, 50).unwrap() };
    let scroll = ui
        .add(col, ViewSpec { kind: ViewKind::Scroll, key: 0, props: Props::Scroll(ScrollProps { content_height: 100, offset_y: 0 }) })
        .unwrap();
    let list = ui
        .add(
            scroll,
            ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: Some(200), h: None, cross: CrossAlign::Stretch }) },
        )
        .unwrap();
    let rows = [
        ui.add(list, rect(WHITE, 200, 100)).unwrap(),
        ui.add(list, rect(WHITE, 200, 100)).unwrap(),
        ui.add(list, rect(WHITE, 200, 100)).unwrap(),
    ];
    let foot = ui.add(col, rect(BLACK, 200, 150)).unwrap();
    ui.layout();
    (ui, Page { scroll, head, foot, rows })
}

fn scroll_to(ui: &mut UiMain, scroll: NodeId, off: u32) {
    ui.set_props(scroll, Props::Scroll(ScrollProps { content_height: 100, offset_y: off })).unwrap();
    ui.layout();
}

#[test]
fn unscrolled_rows_inside_viewport_are_hit() {
    let (ui, p) = build(true);
    let vp = ui.bounds(p.scroll).unwrap();
    assert_eq!((vp.x, vp.y, vp.w, vp.h), (0, 50, 200, 100), "视口 50..150");
    let r0 = ui.bounds(p.rows[0]).unwrap();
    assert_eq!((r0.y, r0.h), (50, 100), "未滚时第 1 行在视口里");
    let r1 = ui.bounds(p.rows[1]).unwrap();
    assert_eq!((r1.y, r1.h), (150, 100), "第 2 行溢出到视口下方（与底部行重叠）");
    assert_eq!(ui.node_at(100, 50), Some(p.rows[0]), "视口上缘（闭）");
    assert_eq!(ui.node_at(100, 149), Some(p.rows[0]), "视口下缘内 1 像素");
    assert_eq!(ui.node_at(100, 150), Some(p.foot), "视口下缘外 1 像素：底部行，不是溢出的第 2 行");
}

/// 滚过 100 之后第 1 行滚出视口向上、与头部行重叠：头部行是更早的兄弟，命中面若不按视口裁，报的就是看不见的第 1 行。
#[test]
fn row_scrolled_out_above_does_not_steal_press_from_earlier_sibling() {
    let (mut ui, p) = build(true);
    scroll_to(&mut ui, p.scroll, 100);
    let r0 = ui.bounds(p.rows[0]).unwrap();
    assert_eq!((r0.y, r0.h), (-50, 100), "第 1 行滚出视口向上，盖在头部行 0..50 上");
    let r1 = ui.bounds(p.rows[1]).unwrap();
    assert_eq!((r1.y, r1.h), (50, 100), "第 2 行在视口里");
    let head = p.head;
    assert_eq!(ui.node_at(100, 0), Some(head), "头部行上缘");
    assert_eq!(ui.node_at(100, 20), Some(head), "头部行中段：不是滚出视口的第 1 行");
    assert_eq!(ui.node_at(100, 49), Some(head), "头部行下缘内 1 像素");
    assert_eq!(ui.node_at(100, 50), Some(p.rows[1]), "视口上缘：第 2 行");
    assert_eq!(ui.node_at(100, 149), Some(p.rows[1]), "视口下缘内 1 像素");
    assert_eq!(ui.node_at(100, 150), Some(p.foot), "视口下缘外：底部行，不是溢出的第 3 行");
    assert_eq!(ui.node_at(100, 299), Some(p.foot));
    // 对照组：滚出视口的第 1 行在视口里没有任何可见部分，全页没有一个点报它。
    for y in 0..300u32 {
        for x in [0u32, 100, 199] {
            assert_ne!(ui.node_at(x, y), Some(p.rows[0]), "x={} y={} 报了滚出视口的第 1 行", x, y);
        }
    }
    // 经手势面：头部行中段按下再抬起，Press 与 Click 带的节点是头部行。
    ui.push_pointer(PtrEvent { phase: PHASE_DOWN, pointer_id: 1, x: 100, y: 20, ts_ns: 1_000_000, buttons: 1, pressure_mi: 500 }).unwrap();
    let m = ui.pump_input(0);
    let press = m.iter().find_map(|m| if let Msg::Press { node, .. } = m { Some(*node) } else { None });
    assert_eq!(press, Some(head));
    ui.push_pointer(PtrEvent { phase: PHASE_UP, pointer_id: 1, x: 100, y: 20, ts_ns: 50_000_000, buttons: 0, pressure_mi: 0 }).unwrap();
    let m2 = ui.pump_input(0);
    let click = m2.iter().find_map(|m| if let Msg::Click { node } = m { Some(*node) } else { None });
    assert_eq!(click, Some(head));
}

/// 头部是一块 spacer Col（不是 Rect）时，滚出视口向上的行所在区域报的仍是那块 spacer（按下落在它盖着的东西上，不落在看不见的行上）。
#[test]
fn row_scrolled_out_reports_the_sibling_underneath() {
    let (mut ui, p) = build(false);
    assert_eq!(ui.kind_of(p.head).unwrap(), ViewKind::Col);
    scroll_to(&mut ui, p.scroll, 100);
    let r0 = ui.bounds(p.rows[0]).unwrap();
    assert_eq!((r0.y, r0.h), (-50, 100));
    assert_eq!(ui.node_at(100, 20), Some(p.head), "头部 spacer 中段");
    assert_eq!(ui.node_at(100, 49), Some(p.head));
    assert_eq!(ui.node_at(100, 50), Some(p.rows[1]), "视口上缘仍是第 2 行");
}

/// 没滚时溢出到视口下方的行（被更晚的兄弟底部行盖着）本来就不被报；滚回时视口内的行照常命中。
#[test]
fn partial_scroll_keeps_visible_rows_hittable() {
    let (mut ui, p) = build(true);
    scroll_to(&mut ui, p.scroll, 40);
    let r0 = ui.bounds(p.rows[0]).unwrap();
    assert_eq!((r0.y, r0.h), (10, 100), "第 1 行半露：10..50 被头部行盖着（看不见），50..110 可见");
    assert_eq!(ui.node_at(100, 49), Some(p.head), "头部行下缘内 1 像素");
    assert_eq!(ui.node_at(100, 50), Some(p.rows[0]), "视口上缘：半露的第 1 行可见部分");
    assert_eq!(ui.node_at(100, 109), Some(p.rows[0]));
    assert_eq!(ui.node_at(100, 110), Some(p.rows[1]), "第 2 行");
    assert_eq!(ui.node_at(100, 149), Some(p.rows[1]));
}
