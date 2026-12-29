//! GUI-6 D16 SwipePager 钉板（§11 项 15）：attach 建树（页行/圆点行/
//! 页宽=viewport）+ 翻页三判据（速度 ≥500px/s / 位移 >40% 页宽 / 回弹）
//! + 橡皮筋 ×0.5 + QuadOut 240ms 吸附（tick 补面）+ 圆点高亮直摆 +
//! 圆点形状钉（抗锯齿圆：命令形 + 光栅像素面积）+
//! page_count 域 1..=8 loud + 未 attach no-op + 与宿主树近帽（节点数
//! 精确账 + MAX_NODES 余量）。
//!
//! 确定性：Msg 直构（不走 pump——referee 面已由 input 行钉）+ 定值
//! tick 时刻，全值级断言。

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos};
use berry_ui::desc::{Axis, Msg, Props, RectProps, ViewSpec};
use berry_ui::swipe::{SnapMode, SwipePager, DOT_OFF, DOT_ON, FLIP_VEL_PX_S, SNAP_DUR_NS, SWIPE_PAGES_MAX};
use berry_ui::{Ui, UiError, ViewKind};

fn rect_spec(w: u32, h: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Rect,
        key: 0,
        props: Props::Rect(RectProps { bg: Color { r: 1, g: 2, b: 3 }, w: Some(w), h: Some(h), radius: 0 }),
    }
}

/// 3 页 pager @ viewport 100×100 挂 Root（页行满幅、圆点行覆叠其上）。
fn pager3() -> (Ui<64>, SwipePager, berry_ui::NodeId) {
    let mut ui = Ui::<64>::new(100, 100);
    let root = ui.root();
    let mut pager = SwipePager::new(3);
    let track = pager.attach(&mut ui, root).unwrap();
    ui.layout();
    ui.drain_damage();
    (ui, pager, track)
}

fn drag_start(pager: &mut SwipePager, ui: &mut Ui<64>, node: berry_ui::NodeId, x: u32) -> bool {
    pager.on_msg(ui, &Msg::DragStart { node, axis: Axis::X, x, y: 50 })
}

fn drag_move(pager: &mut SwipePager, ui: &mut Ui<64>, node: berry_ui::NodeId, x: u32) -> bool {
    pager.on_msg(ui, &Msg::DragMove { node, x, y: 50, resampled: false })
}

fn drag_end(pager: &mut SwipePager, ui: &mut Ui<64>, node: berry_ui::NodeId, vx: i32) -> bool {
    pager.on_msg(ui, &Msg::DragEnd { node, vx, vy: 0 })
}

/// 吸附全程收尾：起拍帧（t=0 持 from）→ 完成帧（精确 to）→ 毕后零开销。
fn settle(pager: &mut SwipePager, ui: &mut Ui<64>, t0: u64) {
    assert!(pager.tick(ui, t0), "吸附起拍帧");
    assert!(pager.tick(ui, t0 + SNAP_DUR_NS), "吸附完成帧");
    assert!(!pager.tick(ui, t0 + SNAP_DUR_NS + 1), "吸附毕再 tick 零开销");
}

/// 页 0 绝对 x（= track ox + 页 0 布局位 0）——跟手/吸附的值级读出面。
fn page0_x(ui: &Ui<64>, pager: &SwipePager) -> i32 {
    ui.bounds(pager.page_node(0).unwrap()).unwrap().x
}

fn visible_pages() -> (Ui<64>, SwipePager, berry_ui::NodeId) {
    let (mut ui, pager, track) = pager3();
    for p in 0..3 { ui.add(pager.page_node(p).unwrap(), rect_spec(80, 80)).unwrap(); }
    ui.layout();
    (ui, pager, track)
}

#[test]
fn bound_swipe_recognizes_real_drag_then_animates_in_both_directions() {
    use berry_guiproto::tree_query::swipe::{Direction::*, Motion};
    let (mut ui, mut pager, _) = visible_pages();
    let now = 1_000_000_000;
    for (dir, from, to) in [(Left, 0, 1), (Right, 1, 0)] {
        let motion = Motion::new(dir, 600, 120).unwrap();
        let node = pager.page_node(from).unwrap();
        let vx = pager.swipe_node(&mut ui, node, motion, now)
            .unwrap_or_else(|| panic!("{dir:?} page {:?} slop {}", ui.bounds(node), ui.drag_slop_px()));
        assert_eq!(vx < 0, dir == Left);
        assert_eq!(pager.page(), to);
        assert!(!pager.settled());
        let in_flight = page0_x(&ui, &pager);
        assert!((-99..0).contains(&in_flight), "not a page jump");
        assert!(pager.swipe_node(&mut ui, node, motion, now).is_none());
        assert_eq!(in_flight, page0_x(&ui, &pager));
        settle(&mut pager, &mut ui, now);
        assert!(pager.settled());
        assert_eq!(page0_x(&ui, &pager), -100 * i32::from(to));
    }
}

#[test]
fn bound_swipe_rejects_wrong_node_edge_time_and_busy_input_before_mutation() {
    use berry_guiproto::{tree_query::swipe::{Direction::*, Motion}, PHASE_DOWN};
    use berry_ui::hit::PtrEvent;
    let (mut ui, mut pager, track) = visible_pages();
    let now = 1_000_000_000;
    let node = pager.page_node(0).unwrap();
    let motion = Motion::new(Left, 600, 120).unwrap();
    for wrong in [track, pager.page_node(1).unwrap(), ui.root()] {
        assert!(pager.swipe_node(&mut ui, wrong, motion, now).is_none());
    }
    assert!(pager.swipe_node(&mut ui, node, motion, 0).is_none());
    assert!(pager.swipe_node(&mut ui, node, Motion::new(Right, 600, 120).unwrap(), now).is_none());
    ui.push_pointer(PtrEvent { phase: PHASE_DOWN, pointer_id: 1, x: 50, y: 50, ts_ns: now,
        buttons: 1, pressure_mi: 500 }).unwrap();
    assert!(pager.swipe_node(&mut ui, node, motion, now).is_none());
    assert_eq!(ui.pump_input_at(now).len(), 1);
    assert!(pager.swipe_node(&mut ui, node, motion, now).is_none());
    assert!(pager.settled());
    assert_eq!((pager.page(), page0_x(&ui, &pager)), (0, 0));
}

/// 收集 display list 里 16×16 @ y=0 的圆点填充：(x, color, radius) 序。
/// 圆点是抗锯齿圆，发的是圆角填充命令；硬边的矩形填充也收（半径记 0
/// ——形状钉 [`dots_are_antialiased_circles`] 见到即红）。
fn dots(dl: &berry_gfx::cmd::DisplayList) -> Vec<(i32, Color, u32)> {
    let mut out = Vec::new();
    for c in dl.iter() {
        let is_dot = |rect: &berry_gfx::cmd::Rect| rect.w == 16 && rect.h == 16 && rect.y == 0;
        match c {
            Cmd::FillRectRounded { rect, radius, paint } if is_dot(rect) => {
                out.push((rect.x, paint.color, *radius));
            }
            Cmd::FillRect { rect, paint } if is_dot(rect) => {
                out.push((rect.x, paint.color, 0));
            }
            _ => {}
        }
    }
    out
}

fn dot_colors(dl: &berry_gfx::cmd::DisplayList) -> Vec<(i32, Color)> {
    dots(dl).into_iter().map(|(x, color, _)| (x, color)).collect()
}

/// 一帧整树里发射的圆点（wake FULL → 全树发射；显示列表钉在调用方的
/// 暂存区上，所以当场折成值返回）。
fn full_frame_dots(ui: &mut Ui<64>) -> Vec<(i32, Color, u32)> {
    let mut enc = CommandEncoder::new();
    let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    ui.wake(0);
    ui.paint(&mut scratch, &mut enc);
    dots(&enc.finish())
}

#[test]
fn attach_builds_tree_and_domain_loud() {
    let (ui, pager, track) = pager3();

    // 建树：页行满幅 (0,0,100,100)；三页各 100 宽横排（空页 h=0——内容
    // 由 app 经 page_node 填）；圆点行 (0,0) 起 16×16 三点 + 16 gap（OH indicator 档）。
    assert_eq!(ui.bounds(track).unwrap(), berry_ui::damage::RectI::new(0, 0, 100, 100));
    for (i, expect_x) in [0, 100, 200].into_iter().enumerate() {
        let p = pager.page_node(i as u8).expect("页 0..3 在域内");
        let b = ui.bounds(p).unwrap();
        assert_eq!((b.x, b.w), (expect_x, 100), "页 {i} 横排步进 = 页宽");
    }
    assert_eq!(pager.page_node(3), None, "域外页 → None");
    assert_eq!(pager.page(), 0);
    // 圆点：三 dot @ x=0/32/64（16 边 + 16 gap）
    for expect_x in [0u32, 32, 64] {
        let hit = ui.node_at(expect_x + 8, 8).expect("圆点可命中");
        let b = ui.bounds(hit).unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (expect_x as i32, 0, 16, 16));
    }

    // page_count 域端点合法（0/9 的 panic 面见下两测）
    let _ = SwipePager::new(1);
    let _ = SwipePager::new(SWIPE_PAGES_MAX);

    // 未 attach → on_msg 恒 false
    let mut fresh = Ui::<16>::new(100, 100);
    let root2 = fresh.root();
    let mut unattached = SwipePager::new(2);
    let m = Msg::DragStart { node: root2, axis: Axis::X, x: 50, y: 50 };
    assert!(!unattached.on_msg(&mut fresh, &m));
}

#[test]
#[should_panic(expected = "page_count")]
fn new_zero_pages_panics() {
    let _ = SwipePager::new(0);
}

#[test]
#[should_panic(expected = "page_count")]
fn new_nine_pages_panics() {
    let _ = SwipePager::new(9);
}

#[test]
fn follow_finger_and_rubber_band_half() {
    // 跟手：dx=+30 → ox=+30 越首页界（>0）→ 橡皮筋 30/2 = 15
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 80));
    assert_eq!(page0_x(&ui, &pager), 15, "首页右拖橡皮筋 ×0.5");

    // 域内跟手：dx=-30 → ox=-30 原值（无带）
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 20));
    assert_eq!(page0_x(&ui, &pager), -30, "域内 1:1 跟手");

    // 末页带：两次速度翻页至页 2（每手势翻一页），再左拖越界
    assert!(drag_end(&mut pager, &mut ui, track, -600));
    settle(&mut pager, &mut ui, 1_000_000_000);
    assert_eq!(pager.page(), 1);
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_end(&mut pager, &mut ui, track, -600));
    settle(&mut pager, &mut ui, 2_000_000_000);
    assert_eq!(pager.page(), 2);
    assert_eq!(page0_x(&ui, &pager), -200, "页 2 静止位 = -2×页宽");
    assert!(drag_start(&mut pager, &mut ui, track, 90));
    assert!(drag_move(&mut pager, &mut ui, track, 20)); // base=-200, dx=-70
    assert_eq!(page0_x(&ui, &pager), -235, "末页左拖：min=-200 + (-70)/2 = -235");
}

#[test]
fn flip_three_criteria_and_snap_endpoint() {
    // 判据①速度：|vx| ≥ 500px/s 按速度向翻页（位移无关）
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 20)); // dx=-30（< 40 阈）
    assert!(drag_end(&mut pager, &mut ui, track, -FLIP_VEL_PX_S));
    assert_eq!(pager.page(), 1, "速度向翻页即时裁定");
    assert!(pager.tick(&mut ui, 1_000), "吸附起拍帧");
    assert_eq!(page0_x(&ui, &pager), -30, "t=0 持 from（起拍位）");
    assert!(pager.tick(&mut ui, 1_000 + SNAP_DUR_NS), "完成帧");
    assert_eq!(page0_x(&ui, &pager), -100, "QuadOut 240ms 吸附终点精确");
    assert!(!pager.tick(&mut ui, 1_000 + SNAP_DUR_NS + 1), "吸附毕再 tick 零开销");

    // 判据②位移：|dx| > 40% 页宽（100 → 阈 40；dx=-45 翻 / -30 回弹）
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 5)); // dx=-45 > 40
    assert!(drag_end(&mut pager, &mut ui, track, 0));
    assert_eq!(pager.page(), 1, "位移 >40% 翻页");

    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 20)); // dx=-30 ≤ 40
    assert!(drag_end(&mut pager, &mut ui, track, 0));
    assert_eq!(pager.page(), 0, "位移不足回弹");
    settle(&mut pager, &mut ui, 5_000_000);
    assert_eq!(page0_x(&ui, &pager), 0, "回弹吸附回原页静止位");

    // 速度阈边界：恰 500 翻；499 不翻（≥ 语义 + dx=0 回弹）
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_end(&mut pager, &mut ui, track, -500));
    assert_eq!(pager.page(), 1, "|vx| 恰 500 → ≥ 含边界翻页");
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_end(&mut pager, &mut ui, track, -499));
    assert_eq!(pager.page(), 0, "499 < 500 且零位移 → 回弹");

    // 正向速度（右滑 = 前一页）：页 1 → 页 0；页 0 再前翻饱和
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_end(&mut pager, &mut ui, track, -600));
    settle(&mut pager, &mut ui, 10_000_000);
    assert_eq!(pager.page(), 1);
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_end(&mut pager, &mut ui, track, 600));
    assert_eq!(pager.page(), 0, "vx>0 右滑回前一页");
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_end(&mut pager, &mut ui, track, 700));
    assert_eq!(pager.page(), 0, "页 0 前向饱和不越界");
}

#[test]
fn cancel_springs_back_without_flip() {
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 5)); // dx=-45（位移判据本会翻）
    assert!(pager.on_msg(&mut ui, &Msg::Cancel { node: track }));
    assert_eq!(pager.page(), 0, "取消不裁定翻页——回弹当前页");
    settle(&mut pager, &mut ui, 100_000_000);
    assert_eq!(page0_x(&ui, &pager), 0);
}

#[test]
fn mid_snap_grab_rebases_from_current_offset() {
    // 吸附途中抓回：中断动画、跟手基准 = 现行视觉 ox（非静止位）。
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 5));
    assert!(drag_end(&mut pager, &mut ui, track, -600)); // 翻页 1，吸附 -30 → -100
    let t0 = 1_000u64;
    assert!(pager.tick(&mut ui, t0)); // 起拍（t=0 持 -30）
    let mid = t0 + SNAP_DUR_NS / 2;
    pager.tick(&mut ui, mid); // 中点（QuadOut t=0.5 → -30 + 0.75×(-70) → -82）
    let grabbed = page0_x(&ui, &pager);
    assert!(grabbed < -30 && grabbed > -100, "中点位在途（grabbed={grabbed}）");

    // 抓回 + 微拖（|dx|=3 < 40 阈）→ 回弹**当前裁定页** 1
    assert!(drag_start(&mut pager, &mut ui, track, 53));
    assert!(drag_move(&mut pager, &mut ui, track, 50));
    assert_eq!(page0_x(&ui, &pager), grabbed - 3, "抓回基准 = 现行 ox（非静止位）");
    assert!(drag_end(&mut pager, &mut ui, track, 0));
    assert_eq!(pager.page(), 1);
    settle(&mut pager, &mut ui, mid + SNAP_DUR_NS);
    assert_eq!(page0_x(&ui, &pager), -100, "松手吸附回页 1 静止位");
}

#[test]
fn dot_highlight_follows_page_immediately() {
    let (mut ui, mut pager, track) = pager3();

    // 初态：dot0 亮（wake FULL 全发射）
    let mut enc = CommandEncoder::new();
    let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    ui.wake(0);
    ui.paint(&mut scratch, &mut enc);
    let dl = enc.finish();
    let dots = dot_colors(&dl);
    assert_eq!(dots.len(), 3, "三圆点");
    assert_eq!(dots[0], (0, DOT_ON), "初态页 0 亮");
    assert_eq!(dots[1], (32, DOT_OFF));
    assert_eq!(dots[2], (64, DOT_OFF));

    // 翻页 1：圆点**即时**直摆（不等吸附收尾——on_msg 返 true 时直摆）
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_end(&mut pager, &mut ui, track, -600));
    let mut enc = CommandEncoder::new();
    let out = ui.render_frame(1_000, &mut scratch, &mut enc);
    assert!(out.drew, "圆点换色 = paint-only damage");
    let dl = enc.finish();
    let seen = dot_colors(&dl);
    assert!(
        seen.contains(&(0, DOT_OFF)) && seen.contains(&(32, DOT_ON)),
        "页 0 点转暗 + 页 1 点转亮：{seen:?}"
    );
}

/// 形状钉：圆点是抗锯齿圆——每个圆点恰是一条圆角填充命令，半径 = 边长的
/// 一半（16 → 8），没有硬边的矩形填充。建树那一帧与翻页换色那一帧都钉：
/// 两处各写各的半径，只改一处的话换色那一次会把点摆回方的。
#[test]
fn dots_are_antialiased_circles() {
    let (mut ui, mut pager, track) = pager3();
    let all_round = |d: &[(i32, Color, u32)]| {
        assert_eq!(d.len(), 3, "three dots");
        for (x, _, radius) in d {
            assert_eq!(*radius, 8, "dot at x={x}: radius must be half of the 16px edge");
        }
    };
    all_round(&full_frame_dots(&mut ui));
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_end(&mut pager, &mut ui, track, -600));
    let mut enc = CommandEncoder::new();
    let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let out = ui.render_frame(1_000, &mut scratch, &mut enc);
    assert!(out.drew, "recolor after the page decision is paint-only damage");
    all_round(&dots(&enc.finish()));
}

/// 像素钉：圆点光栅出来是圆。四个角是底色、圆心与对角内侧是点色；一枚
/// 16×16 的点里点色占的面积落在半径 8 的圆面积上下（π·8² ≈ 201，方点
/// 是 256）——面积这条不依赖弧上像素的取整约定。
#[test]
fn dots_rasterize_as_circles() {
    use berry_gfx::color::{TextureDesc, TextureFormat};
    use berry_gfx::pass::PassDescriptor;
    use berry_gfx::queue::Queue;
    const BG: Color = Color { r: 0x10, g: 0x20, b: 0x30 };
    let word = |c: Color| TextureFormat::Rgbx.pack(c.r, c.g, c.b);
    let (mut ui, _pager, _track) = pager3();
    let mut enc = CommandEncoder::new();
    let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    ui.wake(0);
    ui.paint(&mut scratch, &mut enc);
    let dl = enc.finish();
    let (w, h, stride) = (100usize, 100usize, 400usize);
    let desc = TextureDesc::new(w, h, stride, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0u8; stride * h];
    Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::clear(BG.r, BG.g, BG.b)).unwrap();
    let px = |x: usize, y: usize| -> u32 {
        let i = y * stride + x * 4;
        u32::from_le_bytes(fb[i..i + 4].try_into().unwrap())
    };
    // 点 0 在 (0,0)、点 1 在 (32,0)：四角是底色，圆心是各自的点色。
    for (x0, dot) in [(0usize, DOT_ON), (32, DOT_OFF)] {
        for (cx, cy) in [(0, 0), (15, 0), (0, 15), (15, 15)] {
            assert_eq!(px(x0 + cx, cy), word(BG), "corner ({cx},{cy}) of the dot at x={x0} is background");
        }
        assert_eq!(px(x0 + 8, 8), word(dot), "center of the dot at x={x0}");
        assert_eq!(px(x0 + 8, 3), word(dot), "inside the arc, near the top edge");
        // 面积：按绿通道把每个像素折成点色的覆盖率再求和。
        let full = dot.g as i32 - BG.g as i32;
        let mut area = 0f32;
        for y in 0..16 {
            for x in 0..16 {
                let g = (px(x0 + x, y) >> 8) & 0xFF;
                area += (g as i32 - BG.g as i32) as f32 / full as f32;
            }
        }
        assert!((190.0..=212.0).contains(&area), "dot at x={x0} covers a disc of radius 8 (201), got {area}");
    }
    // 点与点之间（x=16..32）什么都没画。
    assert_eq!(px(24, 8), word(BG), "gap between dots is background");
}

#[test]
fn pager_node_budget_exact_and_launcher_margin() {
    // 节点精确账：8 页 pager 自建 = 18 节点（track + 8 页 + 圆点行 +
    // 8 点；root 先占 1）——Ui<19> 恰纳，再一叶 NodeFull；Ui<18> 建树
    // 中途即满 loud。
    let mut ui = Ui::<19>::new(100, 100);
    let root = ui.root();
    let mut p8 = SwipePager::new(8);
    assert!(p8.attach(&mut ui, root).is_ok());
    assert_eq!(ui.add(root, rect_spec(1, 1)), Err(UiError::NodeFull), "余量恰 0");

    let mut ui18 = Ui::<18>::new(100, 100);
    let root18 = ui18.root();
    let mut p8b = SwipePager::new(8);
    assert_eq!(p8b.attach(&mut ui18, root18), Err(UiError::NodeFull), "第 19 节点建树中途满");

    // launcher 尺度（§9 预算面）：Ui<512> = MAX_NODES 档——8 页 pager +
    // 每页 3 内容叶（launcher 24 格样例）后填满，总容量恰 512（侧表/
    // 填充不蚀 arena 帽——近帽余量断言的确定性面）。
    let mut big = Ui::<512>::new(360, 640);
    let groot = big.root();
    let mut pager = SwipePager::new(8);
    pager.attach(&mut big, groot).unwrap();
    for p in 0..8u8 {
        let page = pager.page_node(p).unwrap();
        for _ in 0..3 {
            big.add(page, rect_spec(10, 10)).unwrap();
        }
    }
    let mut used = 1 + 1 + 8 + 1 + 8 + 24; // root + track + 页 + 点行 + 点 + 内容
    while big.add(groot, rect_spec(1, 1)).is_ok() {
        used += 1;
    }
    assert_eq!(used, 512, "pager(8 页)+24 内容叶 = 43 节点，余 469 格宿主树预算");
}

// —— 维三最小刀第二刀：松手吸附可配置（默认 QuadOut 零变化）——

/// 帧步（弹簧子步同源——每 tick 恰一子步）。
const SPRING_FRAME_NS: u64 = 16_000_000;

/// 松手至 ox=-30（drag 50→20）、速度翻页至页 1（吸附 -30 → -100）。
fn release_to_page1(pager: &mut SwipePager, ui: &mut Ui<64>, track: berry_ui::NodeId, vx: i32) {
    assert!(drag_start(pager, ui, track, 50));
    assert!(drag_move(pager, ui, track, 20));
    assert!(drag_end(pager, ui, track, vx));
    assert_eq!(pager.page(), 1, "速度向翻页即时裁定");
}

#[test]
fn snap_default_quadout_zero_change() {
    // 默认档行为零变化：velocity 非零（-600）仍走 QuadOut 240ms 定长
    // 时间线——起拍持 from、中点值级（Q16.16 定点 interp 单源钉板：
    // t=0.5 → eased=49152 → (-70·49152)>>16 = -53 → -83）、精确终点、
    // 到期即毕再 tick 零开销。
    let (mut ui, mut pager, track) = pager3();
    ui.set_vsync(0, 0); // 档未协商 → AP3 整帧量化直通：本测钉板未量化 240ms 定长线（量化面由 snap_duration_quantized_to_frames 单钉）
    release_to_page1(&mut pager, &mut ui, track, -600);
    let t0 = 1_000u64;
    assert!(pager.tick(&mut ui, t0), "吸附起拍帧");
    assert_eq!(page0_x(&ui, &pager), -30, "t=0 持 from（起拍位）");
    assert!(pager.tick(&mut ui, t0 + SNAP_DUR_NS / 2));
    assert_eq!(page0_x(&ui, &pager), -83, "QuadOut 中点钉板（velocity 不参与默认档）");
    assert!(pager.tick(&mut ui, t0 + SNAP_DUR_NS), "完成帧");
    assert_eq!(page0_x(&ui, &pager), -100, "QuadOut 240ms 终点精确");
    assert!(!pager.tick(&mut ui, t0 + SNAP_DUR_NS + 1), "吸附毕再 tick 零开销");
}

#[test]
fn snap_velocity_spring_optin_monotonic_converges() {
    // VelocitySpring 档：松手速度直入 SpringProp（Smooth 近临界——无
    // 过冲单调收敛）；起拍 dt=0 持 from、240ms 仍在途（QuadOut 定长
    // 语义退役）、全程单调段、终点精确吸附。
    let (mut ui, mut pager, track) = pager3();
    pager.set_snap_mode(SnapMode::VelocitySpring);
    release_to_page1(&mut pager, &mut ui, track, -600);
    let t0 = 1_000u64;
    assert!(pager.tick(&mut ui, t0), "弹簧起拍帧");
    assert_eq!(page0_x(&ui, &pager), -30, "dt=0 持初值起拍");

    // 240ms：仍在途且未到终点（弹簧无定长——收敛自决）
    assert!(pager.tick(&mut ui, t0 + SNAP_DUR_NS), "弹簧在飞");
    let x240 = page0_x(&ui, &pager);
    assert!(x240 > -100 && x240 < -30, "240ms 未到终点（x={x240}）");

    // 续推至收敛：整数采样单调非升（初速向目标 + 临界阻尼）
    let mut now = t0 + SNAP_DUR_NS + SPRING_FRAME_NS;
    let mut prev = x240;
    while pager.tick(&mut ui, now) {
        let x = page0_x(&ui, &pager);
        assert!(x <= prev, "弹簧单调段（{prev} → {x}）");
        prev = x;
        now += SPRING_FRAME_NS;
    }
    assert_eq!(page0_x(&ui, &pager), -100, "双阈值收敛吸附精确终点");
}

#[test]
fn snap_velocity_spring_zero_velocity_falls_back() {
    // VelocitySpring 档速度为零（vx=0 松手 / Cancel 无速度面）→ 回落
    // QuadOut 定长语义（到期即毕、终点精确）。vx=0 走位移判据翻页
    //（drag 50→5：dx=-45 > 40% 阈）。
    let (mut ui, mut pager, track) = pager3();
    pager.set_snap_mode(SnapMode::VelocitySpring);
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 5));
    assert!(drag_end(&mut pager, &mut ui, track, 0));
    assert_eq!(pager.page(), 1, "位移判据翻页（速度零不参与）");
    let t0 = 1_000u64;
    assert!(pager.tick(&mut ui, t0));
    assert!(pager.tick(&mut ui, t0 + SNAP_DUR_NS), "QuadOut 回落完成帧");
    assert_eq!(page0_x(&ui, &pager), -100);
    assert!(!pager.tick(&mut ui, t0 + SNAP_DUR_NS + 1));

    // Cancel 同回落（无速度位——QuadOut 回弹）
    let (mut ui, mut pager, track) = pager3();
    pager.set_snap_mode(SnapMode::VelocitySpring);
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 5));
    assert!(pager.on_msg(&mut ui, &Msg::Cancel { node: track }));
    let t0 = 5_000_000u64;
    assert!(pager.tick(&mut ui, t0));
    assert!(pager.tick(&mut ui, t0 + SNAP_DUR_NS));
    assert_eq!(page0_x(&ui, &pager), 0, "Cancel 回弹当前页");
    assert!(!pager.tick(&mut ui, t0 + SNAP_DUR_NS + 1));
}

/// AP3（§9 刀6）：吸附时长按当前档周期整帧量化——120Hz 档 240ms → 29 帧
///（241.67ms）。t+240ms 未完（未量化形此刻已完成 = 量化生效判别面）、
/// t+29 整帧处完成、其后零开销。默认 60Hz 档（14 帧 = 233ms）不改既有
/// settle 语义（t+240ms 已过完成点）。
#[test]
fn snap_duration_quantized_to_frames() {
    let (mut ui, mut pager, track) = pager3();
    ui.set_vsync(8_333_333, 0); // 120Hz 档
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 20)); // dx=-30（< 40 阈，速度向主导）
    assert!(drag_end(&mut pager, &mut ui, track, -600)); // 速度向翻页
    let t0 = 1_000u64;
    assert!(pager.tick(&mut ui, t0), "起拍帧（量化定格）");
    assert!(pager.tick(&mut ui, t0 + SNAP_DUR_NS), "240ms 仍在吸附（尾帧补齐）");
    let q = 29 * 8_333_333; // quantize_duration_ns(240ms, 120Hz 档周期)
    assert!(pager.tick(&mut ui, t0 + q), "整帧长完成（精确 to）");
    assert!(!pager.tick(&mut ui, t0 + q + 1), "吸附毕再 tick 零开销");
}

/// B2 落画节流门（重域 1080P 形；审查修复批补测——当日实现零直接
/// 覆盖）：重域判定由 viewport 面积驱动（1088×1920≈2.09M > 1.5M 阈），
/// 节流只发生在重域 + 窗内拍 + 吸附未毕三条件合取时。
#[test]
fn snap_paint_throttle_heavy_viewport() {
    // 重域 pager（页宽=viewport 宽 1088——终态页 1 的 page0_x = -1088）。
    let mut ui = Ui::<64>::new(1088, 1920);
    let root = ui.root();
    let mut pager = SwipePager::new(3);
    let track = pager.attach(&mut ui, root).unwrap();
    ui.layout();
    ui.drain_damage();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 20)); // dx=-30 域内跟手（< 位移阈）
    assert!(drag_end(&mut pager, &mut ui, track, -600), "速度向（≥500px/s）翻页");

    // (a) 起拍帧即画（锚复位语义——吸附起拍不迟滞）。
    let t0 = 1_000u64;
    assert!(pager.tick(&mut ui, t0), "起拍帧");
    let x0 = page0_x(&ui, &pager);

    // (b) 窗内拍（+16ms < 33.3ms）：返 true（吸附在飞）但 ox 纹丝不动。
    assert!(pager.tick(&mut ui, t0 + 16_000_000), "节流拍仍 true（吸附在飞）");
    assert_eq!(page0_x(&ui, &pager), x0, "窗内拍零落画（不发 set_offset）");

    // (c) 开窗拍（+33.4ms 越窗）：落画，ox 向页 1 前进。
    assert!(pager.tick(&mut ui, t0 + 33_400_000), "开窗拍");
    assert!(page0_x(&ui, &pager) < x0, "开窗拍落画（向 -1088 前进）");

    // (d) 完成拍豁免：滚到吸附完毕，终态精确落位（豁免保证终点零迟滞
    // ——即使完成时刻落在节流窗内）。40×16ms=640ms ≫ 240ms 吸附期。
    let mut t = t0 + 33_400_000;
    for _ in 0..40 {
        t += 16_000_000;
        pager.tick(&mut ui, t);
        if page0_x(&ui, &pager) == -1088 {
            break;
        }
    }
    assert_eq!(page0_x(&ui, &pager), -1088, "完成拍精确落位页 1（零迟滞）");
    assert!(!pager.tick(&mut ui, t + 1), "吸附毕再 tick 零开销");
}

/// 对照面：轻域（100×100=0.01M < 阈）节流门整体不生效——窗内拍照常
/// 落画（低分辨率档逐字节现状，B2 像素域门的另一半）。
#[test]
fn snap_paint_no_throttle_light_viewport() {
    let (mut ui, mut pager, track) = pager3();
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 20));
    assert!(drag_end(&mut pager, &mut ui, track, -600));
    let t0 = 1_000u64;
    assert!(pager.tick(&mut ui, t0), "起拍帧");
    let x0 = page0_x(&ui, &pager);
    assert!(pager.tick(&mut ui, t0 + 16_000_000), "窗内拍（轻域不节流）");
    assert!(page0_x(&ui, &pager) < x0, "轻域窗内拍照常落画");
}

// —— 重新挂接（vp_w 字段注：视窗变更后需重 attach）的三面 ——

/// 重新挂接把 pager 当新建的处理：页回 0、吸附与拖拽状态清空。attach 建的圆点亮的是
/// 第 0 个、ox 也归 0，`page()` 必须与屏上一致——此前页号留在旧值：屏上是第 0 页、
/// `page()` 报旧页，下一次翻页会从第 0 页一步跳到「旧页 + 1」。
#[test]
fn reattach_resets_to_a_fresh_pager() {
    let (mut ui, mut pager, track) = pager3();
    // 翻到第 2 页并走完吸附：新一组之外，第 0 页的容器在 x = -2×页宽。
    release_to_page1(&mut pager, &mut ui, track, -600);
    settle(&mut pager, &mut ui, 1_000);
    assert!(drag_start(&mut pager, &mut ui, track, 50));
    assert!(drag_move(&mut pager, &mut ui, track, 20));
    assert!(drag_end(&mut pager, &mut ui, track, -600));
    assert_eq!(pager.page(), 2);
    settle(&mut pager, &mut ui, 2_000);
    assert_eq!(page0_x(&ui, &pager), -200, "第 2 页在位");

    // 重新挂接：再建一组节点（旧组仍在——由 app 自管），页回 0。
    let root = ui.root();
    let track2 = pager.attach(&mut ui, root).unwrap();
    assert_ne!(track2, track, "再建一组");
    assert_eq!(pager.page(), 0, "重新挂接后 page() 与屏上一致：第 0 页");
    assert!(!pager.tick(&mut ui, 3_000), "没有在飞的吸附");
    ui.layout();
    assert_eq!(page0_x(&ui, &pager), 0, "新一组的第 0 页在 x = 0");

    // 随后一次翻页只翻一页。
    release_to_page1(&mut pager, &mut ui, track2, -600);
    assert_eq!(pager.page(), 1, "从第 0 页翻到第 1 页，不是旧页 + 1");
    settle(&mut pager, &mut ui, 4_000);
    assert_eq!(page0_x(&ui, &pager), -100, "第 1 页在位");
}

/// 吸附在飞时重新挂接：在飞的吸附随之作废，不会再往新一组上落一笔旧轨迹。
#[test]
fn reattach_mid_snap_clears_the_flight() {
    let (mut ui, mut pager, track) = pager3();
    // 松手：页 1 已裁定、吸附在飞（ox = -30 → -100）。
    release_to_page1(&mut pager, &mut ui, track, -600);
    let root = ui.root();
    let _track2 = pager.attach(&mut ui, root).unwrap();
    assert_eq!(pager.page(), 0, "重新挂接后页回 0");
    assert!(!pager.tick(&mut ui, 1_000), "旧吸附不往新一组上落画");
    ui.layout();
    assert_eq!(page0_x(&ui, &pager), 0);
}

/// 重新挂接建树中途满了（NodeFull）：pager 原样不动——仍指着旧的一组，页号与偏移镜像
/// 不破，在旧组上照常翻页。此前失败的那次已经把页行、页容器换成新一组的半成品，之后
/// 的翻页判定全按半成品算。
#[test]
fn reattach_that_fails_midway_leaves_the_pager_on_the_old_group() {
    // 这条用 Ui<13>：上面的夹具函数写死了 Ui<64>，Msg 与 tick 在这里直接写。
    // 根 1 + 首组 8（页行 1 + 页 3 + 圆点行 1 + 圆点 3）= 9 个节点；第二组建到第 5 个
    // （圆点行）时满。
    let mut ui = Ui::<13>::new(100, 100);
    let root = ui.root();
    let page0_x13 = |ui: &Ui<13>, pager: &SwipePager| ui.bounds(pager.page_node(0).unwrap()).unwrap().x;
    let mut pager = SwipePager::new(3);
    let track = pager.attach(&mut ui, root).unwrap();
    ui.layout();
    ui.drain_damage();
    // 速度向翻到第 1 页，走完吸附。
    assert!(pager.on_msg(&mut ui, &Msg::DragStart { node: track, axis: Axis::X, x: 50, y: 50 }));
    assert!(pager.on_msg(&mut ui, &Msg::DragMove { node: track, x: 20, y: 50, resampled: false }));
    assert!(pager.on_msg(&mut ui, &Msg::DragEnd { node: track, vx: -600, vy: 0 }));
    assert_eq!(pager.page(), 1);
    assert!(pager.tick(&mut ui, 1_000));
    assert!(pager.tick(&mut ui, 1_000 + SNAP_DUR_NS));
    assert!(!pager.tick(&mut ui, 1_000 + SNAP_DUR_NS + 1));
    assert_eq!(page0_x13(&ui, &pager), -100, "第 1 页在位");
    let page0_node = pager.page_node(0).unwrap();

    assert_eq!(pager.attach(&mut ui, root), Err(UiError::NodeFull), "第二组建树中途满");
    assert_eq!(pager.page(), 1, "页号不动");
    assert_eq!(pager.page_node(0), Some(page0_node), "页容器仍是旧组的那一个");

    // 旧组上照常翻回第 0 页：跟手从旧偏移起算，吸附终点是第 0 页的 x = 0。
    assert!(
        pager.on_msg(&mut ui, &Msg::DragStart { node: track, axis: Axis::X, x: 50, y: 50 }),
        "页域判定仍按旧页行算"
    );
    assert!(pager.on_msg(&mut ui, &Msg::DragMove { node: track, x: 80, y: 50, resampled: false }));
    assert_eq!(page0_x13(&ui, &pager), -70, "跟手：-100 + 30");
    assert!(pager.on_msg(&mut ui, &Msg::DragEnd { node: track, vx: 600, vy: 0 }));
    assert_eq!(pager.page(), 0);
    assert!(pager.tick(&mut ui, 2_000));
    assert!(pager.tick(&mut ui, 2_000 + SNAP_DUR_NS));
    assert_eq!(page0_x13(&ui, &pager), 0, "回第 0 页");
}
