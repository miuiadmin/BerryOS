//! ScrollController（纵向滚动手势/惯性控制器）宿主用例：跟手、释放起惯性、惯性中触摸即停、
//! 两端夹边、显式滚动停惯性。只用公共 API；断言值级。
use berry_gfx::cmd::{Color, CommandEncoder};
use berry_guiproto::{PHASE_DOWN, PHASE_MOVE, PHASE_UP};
use berry_ui::desc::{Axis, ColProps, Msg, NodeId, Props, RectProps, ViewKind};
use berry_ui::layout::CrossAlign;
use berry_ui::hit::PtrEvent;
use berry_ui::scroll::{
    PullToScroll, ScrollAxis, ScrollController, ScrollIndicator, FLING_MIN_PX_S, FLING_TAU_MS,
    BACK_TWEEN_NS, FLING_TWEEN_NS, SCROLL_INDICATOR_HIDE_NS,
};
use berry_ui::swipe::SwipePager;
use berry_ui::{Ui, ViewSpec};

const WHITE: Color = Color { r: 0xFF, g: 0xFF, b: 0xFF };

fn rect(h: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Rect,
        key: 0,
        props: Props::Rect(RectProps { bg: WHITE, w: Some(100), h: Some(h), radius: 0 }),
    }
}

/// Ui 100×200，根下挂视口 100 的 Scroll，内容三行各 100（max_offset = 200）。
fn setup() -> (Ui<16>, ScrollController, [NodeId; 3]) {
    let mut ui = Ui::<16>::new(100, 200);
    let root = ui.root();
    let mut sc = ScrollController::attach(&mut ui, root, 100).unwrap();
    let rows = [
        ui.add(sc.content(), rect(100)).unwrap(),
        ui.add(sc.content(), rect(100)).unwrap(),
        ui.add(sc.content(), rect(100)).unwrap(),
    ];
    sc.sync_bounds(&mut ui).unwrap();
    (ui, sc, rows)
}

fn frame<const N: usize>(ui: &mut Ui<N>, now_ns: u64) {
    let mut enc = CommandEncoder::new();
    let mut scratch = [berry_gfx::cmd::GlyphPos { ch: 0, x: 0, y: 0 }; 4];
    let _ = ui.render_frame(now_ns, &mut scratch, &mut enc);
}

/// 直接喂 Msg（跳过手势 referee）：控制器 on_msg 的契约输入就是引擎的 Drag*。
fn drag(ui: &mut Ui<16>, sc: &mut ScrollController, row: NodeId, ys: &[u32]) {
    let mut first = true;
    for &y in ys {
        let m = if first {
            first = false;
            Msg::DragStart { node: row, axis: berry_ui::desc::Axis::Y, x: 10, y }
        } else {
            Msg::DragMove { node: row, x: 10, y, resampled: false }
        };
        assert!(sc.on_msg(ui, &m).unwrap(), "内容子树内的拖拽必须被接管");
    }
}

#[test]
fn attach_sizes_viewport_and_bounds() {
    let (mut ui, sc, rows) = setup();
    assert_eq!(ui.bounds(sc.scroll()).unwrap(), berry_ui::damage::RectI::new(0, 0, 100, 100), "Scroll 盒 = 视口高");
    assert_eq!(ui.bounds(sc.content()).unwrap().h, 300);
    assert_eq!((sc.offset(), sc.max_offset()), (0, 200));
    let root = ui.root();
    assert!(ui.is_within(rows[2], sc.scroll()) && ui.is_within(sc.scroll(), sc.scroll()));
    assert!(!ui.is_within(root, sc.scroll()), "祖先不在子树内");
    assert!(!ui.is_within(sc.scroll(), rows[0]), "方向不能反");
}

#[test]
fn drag_follows_finger_and_clamps_at_both_ends() {
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    // 手指上滑 30：offset 增 30；内容上移（oy = -30），命中面同步。
    drag(&mut ui, &mut sc, row, &[100, 90, 80, 70]);
    assert_eq!(sc.offset(), 30);
    assert_eq!(ui.paint_offset(sc.content()).unwrap(), (0, -30));
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(!sc.flinging(), "零速度不起惯性");
    // 手指下滑 100：offset 夹到 0（越界部分回弹：raw=-70、视觉 -35）。
    drag(&mut ui, &mut sc, row, &[20, 50, 80, 120]);
    assert_eq!(sc.offset(), 0, "raw={} visual={}", sc.raw_offset(), sc.visual_offset());
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(sc.flinging(), "越界松手 → 弹回");
    settle(&mut ui, &mut sc, 1_000_000);
    assert_eq!(sc.raw_offset(), 0, "回弹落定再开新拖");
    // 上滑 180 到 180；再显式 +1000：夹到 max=200。
    drag(&mut ui, &mut sc, row, &[180, 100, 20, 0]);
    assert_eq!(sc.offset(), 180, "raw={}", sc.raw_offset());
    sc.scroll_by(&mut ui, 1000).unwrap();
    assert_eq!(sc.offset(), 200);
}

#[test]
fn release_with_velocity_flings_to_projected_target() {
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    drag(&mut ui, &mut sc, row, &[150, 120, 90]);
    assert_eq!(sc.offset(), 60);
    // 释放：手指上滑 800 px/s（vy 为负）→ 行程 = 800 × 250ms = 200 → 目标 = 60 + 200 = 260 → 夹到 200。
    let m = Msg::DragEnd { node: row, vx: 0, vy: -800 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(sc.flinging(), "起惯性");
    // 每帧 tick：offset 跟随弹簧；最终收敛到目标 200。
    let mut still = true;
    let mut now = 1_000_000u64;
    while still && now < 6_000_000_000 {
        frame(&mut ui, now);
        still = sc.tick(&mut ui).unwrap();
        now += 16_000_000;
    }
    assert!(!still, "弹簧会结束");
    assert_eq!(sc.offset(), 200, "惯性终点 = 投影目标夹到 max");
    // 速度太小：不起惯性。
    drag(&mut ui, &mut sc, row, &[50, 60]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: (FLING_MIN_PX_S - 1) };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(!sc.flinging());
}

#[test]
fn touch_during_fling_stops_it_at_current_position() {
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    drag(&mut ui, &mut sc, row, &[150, 120, 90]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: -600 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    // 跑 100 ms 后再按：惯性停在当前格（不是终点、不是起点）。
    frame(&mut ui, 1_000_000);
    for i in 1..=6 {
        frame(&mut ui, 1_000_000 + i as u64 * 16_000_000);
        sc.tick(&mut ui).unwrap();
    }
    let mid = sc.offset();
    assert!(mid > 60 && mid < 200, "惯性中途 {mid}");
    drag(&mut ui, &mut sc, row, &[100]);
    assert!(!sc.flinging(), "新触摸停下惯性");
    assert_eq!(ui.motion_counts().1, 0, "弹簧已撤");
    assert_eq!(sc.offset(), mid, "停在当前格");
    // 显式 scroll_by 也停惯性并夹边。
    drag(&mut ui, &mut sc, row, &[150, 100]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: -600 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    sc.scroll_by(&mut ui, 1000).unwrap();
    assert!(!sc.flinging());
    assert_eq!(sc.offset(), 200);
}

#[test]
fn fling_via_pointer_events_end_to_end() {
    // 经真实手势 referee：按下、移动、快速释放，DragEnd 带速度 → 惯性。
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    // 行必须是可按压节点（手势 referee 只对已登记按压的节点发 Drag*）。
    ui.set_press_map(&[(row, row)]).unwrap();
    ui.layout();
    let mut seen = Vec::new();
    let mut feed = |ui: &mut Ui<16>, sc: &mut ScrollController, phase: u8, x: u32, y: u32, ts: u64| {
        ui.push_pointer(PtrEvent::from_wire(phase, 1, x, y, ts, 1, 0)).unwrap();
        let out = ui.pump_input(0);
        for m in out.iter() {
            seen.push(*m);
            let _ = sc.on_msg(ui, m).unwrap();
        }
    };
    // 视口是 0..100（框架在根顶部）：按下点必须在视口内才会命中行（Scroll 的 hit 裁剪）。
    feed(&mut ui, &mut sc, PHASE_DOWN, 50, 80, 1_000_000);
    for i in 1..=3 {
        feed(&mut ui, &mut sc, PHASE_MOVE, 50, 80 - i as u32 * 20, 1_000_000 + i as u64 * 8_000_000);
    }
    feed(&mut ui, &mut sc, PHASE_UP, 50, 20, 1_000_000 + 4 * 8_000_000);
    assert!(sc.flinging(), "真实手势释放后起惯性（速度 ≈ 20px/8ms = 2500px/s）；msgs={seen:?}");
    let _ = FLING_TAU_MS;
}

fn settle(ui: &mut Ui<16>, sc: &mut ScrollController, mut now: u64) {
    let mut still = true;
    let mut budget = 0;
    while still && budget < 600 {
        frame(ui, now);
        still = sc.tick(ui).unwrap();
        now += 16_000_000;
        budget += 1;
    }
    assert!(!still, "弹簧应在预算内结束");
}

#[test]
fn drag_past_edge_rubber_bands_and_springs_back() {
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    // 顶边下拉 40：raw=-40，视觉 -20（阻力 500‰），逻辑 offset 仍 0，内容下移 20（oy=+20）。
    drag(&mut ui, &mut sc, row, &[50, 60, 70, 90]);
    assert_eq!(sc.offset(), 0);
    assert!(sc.overscrolled());
    assert_eq!(sc.visual_offset(), -20);
    assert_eq!(ui.paint_offset(sc.content()).unwrap().1, 20);
    // 松手（零速度）：弹回 0。
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(sc.flinging(), "弹回走弹簧");
    settle(&mut ui, &mut sc, 1_000_000);
    assert_eq!((sc.offset(), sc.visual_offset()), (0, 0));
    assert!(!sc.overscrolled());
    assert_eq!(ui.paint_offset(sc.content()).unwrap().1, 0);
    // 回弹途中再按：停在当前格并夹回边界。
    drag(&mut ui, &mut sc, row, &[50, 70, 90]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    frame(&mut ui, 2_000_000_000);
    let _ = sc.tick(&mut ui).unwrap();
    let before = -(ui.paint_offset(sc.content()).unwrap().1 as i32);
    assert!(before < 0, "回弹途中仍在越界段（paint={before}）");
    drag(&mut ui, &mut sc, row, &[60]);
    assert!(!sc.flinging() && sc.overscrolled(), "新触摸原地停住回弹（不夹回边界）");
    assert_eq!(-(ui.paint_offset(sc.content()).unwrap().1 as i32), before, "抓住瞬间画面位置不跳变");
    assert_eq!(sc.raw_offset(), before * 2, "raw = rubber 逆映射");
    assert_eq!(sc.visual_offset(), before, "raw 派生的视觉位置与画面一致");
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap(), "松手 → 回弹");
    settle(&mut ui, &mut sc, 1_000_000);
    assert_eq!((sc.offset(), sc.raw_offset()), (0, 0));
    // 底边：到 max 后再上拉 40 → 视觉 max+20；松手弹回 max。
    sc.scroll_to(&mut ui, 200).unwrap();
    drag(&mut ui, &mut sc, row, &[50, 40, 30, 10]);
    assert_eq!(sc.offset(), 200);
    assert_eq!(sc.visual_offset(), 220);
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    settle(&mut ui, &mut sc, 3_000_000_000);
    assert_eq!((sc.offset(), sc.visual_offset()), (200, 200));
}

fn cell(w: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Rect,
        key: 0,
        props: Props::Rect(RectProps { bg: WHITE, w: Some(w), h: Some(50), radius: 0 }),
    }
}

/// Ui 200×100，根下挂视口宽 100 的横向 Scroll，内容 Row 三格各 100 宽（max_offset = 200）。
fn setup_horizontal() -> (Ui<16>, ScrollController, [NodeId; 3]) {
    let mut ui = Ui::<16>::new(200, 100);
    let root = ui.root();
    let mut sc = ScrollController::attach_axis(&mut ui, root, 100, ScrollAxis::Horizontal).unwrap();
    let cells = [
        ui.add(sc.content(), cell(100)).unwrap(),
        ui.add(sc.content(), cell(100)).unwrap(),
        ui.add(sc.content(), cell(100)).unwrap(),
    ];
    sc.sync_bounds(&mut ui).unwrap();
    (ui, sc, cells)
}

fn drag_x(ui: &mut Ui<16>, sc: &mut ScrollController, cell: NodeId, xs: &[u32]) {
    let mut first = true;
    for &x in xs {
        let m = if first {
            first = false;
            Msg::DragStart { node: cell, axis: berry_ui::desc::Axis::X, x, y: 25 }
        } else {
            Msg::DragMove { node: cell, x, y: 25, resampled: false }
        };
        assert!(sc.on_msg(ui, &m).unwrap(), "横向拖拽必须被接管");
    }
}

#[test]
fn horizontal_variant_follows_fling_and_locks_axis() {
    let (mut ui, mut sc, cells) = setup_horizontal();
    assert_eq!(sc.axis(), ScrollAxis::Horizontal);
    let sb = ui.bounds(sc.scroll()).unwrap();
    // 横向视口 = 框架定宽 × `content_height`（attach 时给 viewport_len）：方形视口，内容 Row 50 高
    // 顶对齐在其中；内容 300 宽被裁。
    assert_eq!((sb.w, sb.h), (100, 100), "Scroll 盒 = 视口");
    // 内容 Row 的**盒**被 Scroll 夹到视口宽 100，格却排到 300——真实延展看 `content_extent`；
    // 控制器的边界用的就是延展（否则 max 会算成 0——首跑实测）。
    assert_eq!(ui.bounds(sc.content()).unwrap().w, 100);
    assert_eq!(ui.content_extent(sc.content()).unwrap().0, 300);
    assert_eq!((sc.offset(), sc.max_offset()), (0, 200));
    let c = cells[0];
    // 纵向锁轴的拖拽不接管（留给父容器）。
    let m = Msg::DragStart { node: c, axis: berry_ui::desc::Axis::Y, x: 50, y: 25 };
    assert!(!sc.on_msg(&mut ui, &m).unwrap());
    // 左滑 60：offset 增；内容左移（ox = -60）。
    drag_x(&mut ui, &mut sc, c, &[90, 80, 70, 30]);
    assert_eq!(sc.offset(), 60);
    assert_eq!(ui.paint_offset(sc.content()).unwrap().0, -60);
    // 释放 vx = -1000（手指向左）→ 目标 = 60 + 250 = 310 → 夹到 200。
    let m = Msg::DragEnd { node: c, vx: -1000, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(sc.flinging());
    settle(&mut ui, &mut sc, 1_000_000);
    assert_eq!((sc.offset(), sc.visual_offset()), (200, 200));
    // 到底后继续左拉 40（手指向左 = 内容继续左移 = offset 越过 max）→ 视觉 200+20 → 松手弹回 200。
    drag_x(&mut ui, &mut sc, c, &[50, 30, 10]);
    assert_eq!(sc.visual_offset(), 220);
    let m = Msg::DragEnd { node: c, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    settle(&mut ui, &mut sc, 2_000_000_000);
    assert_eq!(sc.visual_offset(), 200);
}

#[test]
/// 横向轴与纵向同律——owner 隔离 / Cancel 回弹 / sync_bounds 撤旧 motion / 指示器收缩隐藏，
/// 四项在 OffsetX 上各钉一遍（前几轮只在纵向语义下验过）。
#[test]
fn horizontal_axis_gets_the_same_gesture_and_geometry_laws() {
    // (1) owner：另一格的 Move/End/Cancel 不串流。
    let (mut ui, mut sc, cells) = setup_horizontal();
    let (a, b) = (cells[0], cells[1]);
    assert!(sc.on_msg(&mut ui, &Msg::DragStart { node: a, axis: berry_ui::desc::Axis::X, x: 150, y: 25 }).unwrap());
    assert!(!sc.on_msg(&mut ui, &Msg::DragMove { node: b, x: 50, y: 25, resampled: false }).unwrap());
    assert!(!sc.on_msg(&mut ui, &Msg::DragEnd { node: b, vx: -900, vy: 0 }).unwrap());
    assert!(!sc.on_msg(&mut ui, &Msg::Cancel { node: b }).unwrap());
    assert_eq!(sc.offset(), 0, "foreign 流不推动");
    // (2) owner 左拖越界起点 → 右缘越界 → Cancel 回弹落定（OffsetX 上的 spring）。
    assert!(sc.on_msg(&mut ui, &Msg::DragMove { node: a, x: 20, y: 25, resampled: false }).unwrap());
    assert!(sc.offset() > 0, "左拖 → offset 增");
    let max = sc.max_offset();
    assert!(sc.on_msg(&mut ui, &Msg::DragMove { node: a, x: 0, y: 25, resampled: false }).unwrap());
    let _ = max;
    assert!(sc.on_msg(&mut ui, &Msg::DragEnd { node: a, vx: -2000, vy: 0 }).unwrap(), "高速 → 惯性");
    assert!(sc.flinging());
    assert!(sc.on_msg(&mut ui, &Msg::Cancel { node: a }).is_ok());
    settle(&mut ui, &mut sc, 1_000_000);
    assert_eq!((sc.offset(), sc.raw_offset()), (sc.max_offset(), sc.max_offset()), "惯性到右缘夹住");
    // (3) sync_bounds 撤旧 motion：起惯性后收缩内容，下一帧不回旧区。
    let (mut ui, mut sc, cells) = setup_horizontal();
    assert_eq!(sc.max_offset(), 200, "三格 300 − 视口 100");
    assert!(sc.fling_from(&mut ui, -1500).unwrap(), "负速 → offset 增向惯性（横向 travel = offset − v·τ）");
    assert!(sc.flinging());
    ui.remove(cells[2]).unwrap();
    sc.sync_bounds(&mut ui).unwrap();
    assert!(!sc.flinging(), "几何重算撤旧 motion（横向）");
    assert_eq!(sc.max_offset(), 100, "两格 200 − 视口 100");
    frame(&mut ui, 50_000_000);
    assert!(!sc.tick(&mut ui).unwrap());
    // (4) 指示器收缩隐藏（横向 thumb）。
    let (mut ui, mut sc, _cells) = setup_horizontal();
    let mut ind = ScrollIndicator::attach(&mut ui, &sc, WHITE).unwrap();
    assert_eq!(ind.thumb_len(), 33, "横向拇指 = 100²/300");
    ind.update(&mut ui, &sc, true, 0).unwrap();
    assert!(ind.shown());
    ui.remove(cells[1]).unwrap();
    ui.remove(cells[2]).unwrap();
    sc.sync_bounds(&mut ui).unwrap();
    ind.update(&mut ui, &sc, true, 16_000_000).unwrap();
    assert!(!ind.shown() && ui.opacity(ind.thumb()) == 0, "横向收缩 → 立即隐藏");
}

/// 甩动被拒（动效表满：max_active=1 且已有一个在飞动画）→ **直切到目标**，不是"甩了没反应"
/// （内容卡在起点）。`fling_from` 返 Ok(true)——调用方视作已接管。
#[test]
fn fling_cut_to_target_when_motion_table_is_full() {
    let (mut ui, mut sc, rows) = setup();
    // 占满动效表：max_active=1，一个在飞的无关动画吃掉名额。
    ui.set_motion_policy(berry_ui::MotionPolicy { max_active: 1, ..ui.motion_policy() });
    let hog = rows[2];
    ui.anim_add(berry_ui::anim::Anim {
        node: hog, prop: berry_ui::anim::AnimProp::OffsetX, from: 0, to: 1,
        start_ns: 0, dur_ns: u64::MAX / 2, easing: berry_ui::anim::Easing::Linear,
    }).unwrap();
    assert!(ui.anim_replace(berry_ui::anim::Anim {
        node: rows[1], prop: berry_ui::anim::AnimProp::OffsetX, from: 0, to: 1,
        start_ns: 0, dur_ns: 1000, easing: berry_ui::anim::Easing::Linear,
    }).is_err(), "前提：动效表满，第二个动画被拒");
    // 甩动：offset 0 → 目标 = −(−1500·τ) 夹到 max=200 → 直切到 200。
    assert_eq!((sc.offset(), sc.max_offset()), (0, 200));
    assert_eq!(sc.fling_from(&mut ui, -1500).unwrap(), true, "直切也是已接管");
    assert_eq!(sc.offset(), 200, "直切到目标（夹到 max）");
    assert!(!sc.flinging(), "直切后无在飞惯性");
    assert_eq!(ui.paint_offset(sc.content()).unwrap().1, -200, "paint 跟上");
    // 对照：动效表有空位时同一甩动起真惯性。
    let (mut ui2, mut sc2, _r) = setup();
    assert!(sc2.fling_from(&mut ui2, -1500).unwrap());
    assert!(sc2.flinging(), "有空位 → 惯性起");
    assert_eq!(sc2.offset(), 0, "惯性未落地，offset 仍在起点");
}

/// 越界回弹被拒（动效表满）→ **直切回边界**：内容不得停在越界位置露白。指示器淡出被拒 →
/// 立即隐藏：不得永久停在屏上。
#[test]
fn spring_back_cut_and_indicator_hide_when_motion_table_is_full() {
    // —— spring_back ——
    let (mut ui, mut sc, rows) = setup();
    sc.scroll_to(&mut ui, 0).unwrap();
    let row = sc.content();
    drag(&mut ui, &mut sc, row, &[50, 60, 70, 80]);
    assert!(sc.raw_offset() < 0, "前提：越界");
    ui.set_motion_policy(berry_ui::MotionPolicy { max_active: 1, ..ui.motion_policy() });
    ui.anim_add(berry_ui::anim::Anim {
        node: rows[2], prop: berry_ui::anim::AnimProp::OffsetX, from: 0, to: 1,
        start_ns: 0, dur_ns: u64::MAX / 2, easing: berry_ui::anim::Easing::Linear,
    }).unwrap();
    assert!(sc.spring_back(&mut ui, 0).unwrap(), "直切也是已接管");
    assert_eq!(sc.raw_offset(), sc.offset(), "直切：raw 回到 offset（边界）");
    assert!(!sc.overscrolled(), "不再越界——不露白");
    assert!(!sc.flinging());
    // —— indicator 淡出 ——
    let (mut ui, mut sc, rows) = setup();
    let mut ind = ScrollIndicator::attach(&mut ui, &sc, WHITE).unwrap();
    ind.update(&mut ui, &sc, true, 0).unwrap();
    assert!(ind.shown() && ui.opacity(ind.thumb()) == 255, "前提：显示中");
    ui.set_motion_policy(berry_ui::MotionPolicy { max_active: 1, ..ui.motion_policy() });
    ui.anim_add(berry_ui::anim::Anim {
        node: rows[2], prop: berry_ui::anim::AnimProp::OffsetX, from: 0, to: 1,
        start_ns: 0, dur_ns: u64::MAX / 2, easing: berry_ui::anim::Easing::Linear,
    }).unwrap();
    ui.remove(rows[1]).unwrap();
    ui.remove(rows[2]).unwrap();
    sc.sync_bounds(&mut ui).unwrap();
    ind.update(&mut ui, &sc, true, 16_000_000).unwrap();
    assert!(!ind.shown());
    assert_eq!(ui.opacity(ind.thumb()), 0, "淡出被拒 → 立即隐藏，不永久停在屏上");
}

#[test]
fn horizontal_hit_clips_to_viewport_while_offset() {
    // 横向滚到 100 后：视口内 (50,25) 命中第二格；视口外 (150,25) 落在第三格的布局位——但第三格
    // 此刻被裁到视口外（视觉上在 100..200 之内？不：offset 100 → 第三格视觉 100..200，视口
    // 0..100 之外）——不命中。对照组：滚到 200 后第三格进入视口，命中。
    let (mut ui, mut sc, cells) = setup_horizontal();
    ui.set_press_map(&[(cells[2], cells[2])]).unwrap();
    sc.scroll_to(&mut ui, 100).unwrap();
    ui.layout();
    let hit = |ui: &mut Ui<16>, x: u32, y: u32| {
        ui.push_pointer(PtrEvent::from_wire(PHASE_DOWN, 1, x, y, 1, 1, 0)).unwrap();
        let out = ui.pump_input(0);
        let mut nodes = Vec::new();
        for m in out.iter() {
            if let Msg::Press { node, .. } = m {
                nodes.push(*node);
            }
        }
        nodes
    };
    assert!(hit(&mut ui, 150, 25).iter().all(|n| *n != cells[2]), "视口外不命中第三格");
    sc.scroll_to(&mut ui, 200).unwrap();
    ui.layout();
    assert!(hit(&mut ui, 50, 25).contains(&cells[2]), "滚到底后第三格进入视口、命中面随偏移同步");
}

#[test]
fn indicator_tracks_offset_then_fades_out_when_idle() {
    let (mut ui, mut sc, _rows) = setup(); // 视口 100、内容 300 → max 200
    let mut ind = ScrollIndicator::attach(&mut ui, &sc, WHITE).unwrap();
    assert!(ui.hit_transparent(ind.thumb()), "指示器不拦按压");
    assert_eq!(ind.thumb_len(), 33, "拇指 = 100²/300");
    // 起始完全透明、位于跟手位。
    assert_eq!(ui.opacity(ind.thumb()), 0);
    assert_eq!(ui.paint_offset(ind.thumb()).unwrap(), (96, 0));
    // 显示：立即不透明 + 跟手。
    ind.update(&mut ui, &sc, true, 0).unwrap();
    assert!(ind.shown());
    assert_eq!(ui.opacity(ind.thumb()), 255, "触摸即显示，不做淡入");
    assert_eq!(ui.paint_offset(ind.thumb()).unwrap(), (96, 0), "贴右边内缩 1、顶对齐");
    sc.scroll_to(&mut ui, 100).unwrap();
    ind.update(&mut ui, &sc, true, 16_000_000).unwrap();
    assert_eq!(ui.paint_offset(ind.thumb()).unwrap().1, 33, "中点：67 行程的一半");
    sc.scroll_to(&mut ui, 200).unwrap();
    ind.update(&mut ui, &sc, true, 32_000_000).unwrap();
    assert_eq!(ui.paint_offset(ind.thumb()).unwrap().1, 67, "底：轨道 − 拇指");
    // 静止：一次淡出；重复 update(false) 不重启（起始时刻不变）；位置不动。
    ind.update(&mut ui, &sc, false, 40_000_000).unwrap();
    assert!(!ind.shown());
    assert_eq!(ui.motion_counts().0, 1, "一条补间");
    frame(&mut ui, 40_000_000 + SCROLL_INDICATOR_HIDE_NS / 2);
    let mid = ui.opacity(ind.thumb());
    assert!(mid > 0 && mid < 255, "淡出途中 {mid}");
    assert_eq!(ui.paint_offset(ind.thumb()).unwrap().1, 67, "位置不动");
    ind.update(&mut ui, &sc, false, 50_000_000).unwrap();
    assert_eq!(ui.motion_counts().0, 1, "不重启");
    frame(&mut ui, 40_000_000 + SCROLL_INDICATOR_HIDE_NS + 1);
    assert_eq!(ui.opacity(ind.thumb()), 0, "终点完全透明");
    assert_eq!(ui.motion_counts().0, 0);
    // 再显示：取消残余动画、立即不透明、回到跟手位。
    ind.update(&mut ui, &sc, true, 400_000_000).unwrap();
    assert_eq!(ui.opacity(ind.thumb()), 255);
    assert_eq!(ui.paint_offset(ind.thumb()).unwrap().1, 67);
}

#[test]
fn indicator_is_noop_when_content_fits() {
    let mut ui = Ui::<16>::new(100, 200);
    let root = ui.root();
    let mut sc = ScrollController::attach(&mut ui, root, 100).unwrap();
    ui.add(sc.content(), rect(50)).unwrap(); // 内容 50 < 视口 100 → max 0
    sc.sync_bounds(&mut ui).unwrap();
    assert_eq!(sc.max_offset(), 0);
    let mut ind = ScrollIndicator::attach(&mut ui, &sc, WHITE).unwrap();
    ind.update(&mut ui, &sc, true, 0).unwrap();
    assert!(!ind.shown(), "内容不超视口：不显示");
    assert_eq!(ui.motion_counts(), (0, 0));
}

/// 内容动态收缩到视口内时，旧滚动条必须立即消失；不能沿用上一次可滚动状态的 thumb。
#[test]
fn indicator_hides_when_content_shrinks_below_viewport() {
    let (mut ui, mut sc, rows) = setup();
    let mut ind = ScrollIndicator::attach(&mut ui, &sc, WHITE).unwrap();
    ind.update(&mut ui, &sc, true, 0).unwrap();
    assert!(ind.shown() && ui.opacity(ind.thumb()) == 255);
    ui.remove(rows[1]).unwrap();
    ui.remove(rows[2]).unwrap();
    sc.sync_bounds(&mut ui).unwrap();
    assert_eq!(sc.max_offset(), 0);
    ind.update(&mut ui, &sc, true, 16_000_000).unwrap();
    assert!(!ind.shown(), "不可滚动时 thumb 立即隐藏");
    assert_eq!(ui.opacity(ind.thumb()), 0);
    assert_eq!(ui.motion_counts(), (0, 0), "收缩隐藏不留残余淡出动画");
}

/// 数据集在惯性/回弹途中收缩时，旧 motion 必须撤掉；否则下一帧 tick 会把 raw 恢复到已删除区域。
#[test]
fn sync_bounds_cancels_stale_motion_before_clamping_new_geometry() {
    let (mut ui, mut sc, rows) = setup();
    assert!(sc.fling_from(&mut ui, -800).unwrap(), "先建立惯性");
    assert!(sc.flinging());
    assert!(ui.motion_counts().0 + ui.motion_counts().1 > 0);
    ui.remove(rows[1]).unwrap();
    ui.remove(rows[2]).unwrap();
    sc.sync_bounds(&mut ui).unwrap();
    assert_eq!(sc.max_offset(), 0);
    assert_eq!((sc.offset(), sc.raw_offset()), (0, 0));
    assert!(!sc.flinging(), "几何重算撤掉旧惯性");
    assert_eq!(ui.motion_counts(), (0, 0));
    frame(&mut ui, 100_000_000);
    assert!(!sc.tick(&mut ui).unwrap());
    assert_eq!((sc.offset(), sc.raw_offset()), (0, 0), "下一帧不回到已删除内容区");
}

/// 启动器结构：横向翻页器里一页嵌纵向列表。轴锁契约：X 拖拽归 pager、Y 归 ScrollController，
/// 两者互不抢；经真实手势 referee 喂事件。
#[test]
fn nested_scroll_in_pager_splits_axes() {
    let mut ui = Ui::<32>::new(200, 100);
    let root = ui.root();
    let mut pager = SwipePager::new(2);
    let _track = pager.attach(&mut ui, root).unwrap();
    let page0 = pager.page_node(0).unwrap();
    let mut sc = ScrollController::attach(&mut ui, page0, 80).unwrap();
    let row = ui.add(sc.content(), rect(80)).unwrap();
    ui.add(sc.content(), rect(80)).unwrap();
    sc.sync_bounds(&mut ui).unwrap();
    ui.set_press_map(&[(row, row)]).unwrap();
    ui.layout();
    assert!(sc.max_offset() >= 80, "列表可滚：max={}", sc.max_offset());
    let feed = |ui: &mut Ui<32>, sc: &mut ScrollController, pager: &mut SwipePager, phase: u8, x: u32, y: u32, ts: u64| {
        ui.push_pointer(PtrEvent::from_wire(phase, 1, x, y, ts, 1, 0)).unwrap();
        let out = ui.pump_input(0);
        let mut took = (false, false);
        for m in out.iter() {
            if sc.on_msg(ui, m).unwrap() {
                took.0 = true;
            }
            if pager.on_msg(ui, m) {
                took.1 = true;
            }
        }
        took
    };
    // 纵向拖（手指上滑）：列表接管、pager 不接管。
    let mut t = (false, false);
    t.0 |= feed(&mut ui, &mut sc, &mut pager, PHASE_DOWN, 100, 70, 1_000_000).0;
    for i in 1..=3 {
        let k = feed(&mut ui, &mut sc, &mut pager, PHASE_MOVE, 100, 70 - i as u32 * 15, 1_000_000 + i as u64 * 8_000_000);
        t.0 |= k.0;
        t.1 |= k.1;
    }
    let k = feed(&mut ui, &mut sc, &mut pager, PHASE_UP, 100, 25, 1_000_000 + 4 * 8_000_000);
    t.0 |= k.0;
    t.1 |= k.1;
    assert_eq!(t, (true, false), "纵拖：列表接管、pager 不接管");
    assert!(sc.offset() > 0 && pager.page() == 0, "列表滚动、页未翻：offset={} page={}", sc.offset(), pager.page());
    // 横向拖落在列表**惯性中**：pager 接管、列表不接管、列表惯性被停（任何触摸都停惯性）。
    // 先用一次快纵拖起惯性（释放带速度）。
    let k = feed(&mut ui, &mut sc, &mut pager, PHASE_DOWN, 100, 75, 3_000_000);
    let _ = k;
    for i in 1..=2 {
        let _ = feed(&mut ui, &mut sc, &mut pager, PHASE_MOVE, 100, 75 - i as u32 * 15, 3_000_000 + i as u64 * 8_000_000);
    }
    let _ = feed(&mut ui, &mut sc, &mut pager, PHASE_UP, 100, 45, 3_000_000 + 3 * 8_000_000);
    assert!(sc.flinging(), "快纵拖释放 → 列表在惯性中");
    let before = sc.offset();
    let mut t = (false, false);
    t.1 |= feed(&mut ui, &mut sc, &mut pager, PHASE_DOWN, 140, 40, 2_000_000).1;
    let before = sc.offset();
    for i in 1..=4 {
        let k = feed(&mut ui, &mut sc, &mut pager, PHASE_MOVE, 140 - i as u32 * 20, 40, 2_000_000 + i as u64 * 8_000_000);
        t.0 |= k.0;
        t.1 |= k.1;
    }
    let k = feed(&mut ui, &mut sc, &mut pager, PHASE_UP, 60, 40, 2_000_000 + 5 * 8_000_000);
    t.0 |= k.0;
    t.1 |= k.1;
    assert_eq!(t, (false, true), "横拖：pager 接管、列表不接管");
    assert_eq!(sc.offset(), before, "列表不动");
}

/// 惯性中：另一轴的拖拽（pager 域）与未成拖拽的按下都要停掉列表惯性；列表不消费它们。
#[test]
fn foreign_axis_drag_and_plain_press_stop_fling_without_consuming() {
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    drag(&mut ui, &mut sc, row, &[150, 120, 90]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: -600 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(sc.flinging());
    // 横向 DragStart（pager 的轴）：停惯性、不接管。
    let m = Msg::DragStart { node: row, axis: berry_ui::desc::Axis::X, x: 50, y: 20 };
    assert!(!sc.on_msg(&mut ui, &m).unwrap(), "横拖让给 pager");
    assert!(!sc.flinging(), "但惯性已停");
    assert_eq!(ui.motion_counts().1, 0);
    // 再起惯性，未成拖拽的按下（Press）：停惯性、不消费。
    drag(&mut ui, &mut sc, row, &[90, 60]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: -600 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(sc.flinging());
    let m = Msg::Press { node: row, x: 10, y: 10 };
    assert!(!sc.on_msg(&mut ui, &m).unwrap(), "Press 不消费");
    assert!(!sc.flinging(), "按下即停惯性");
    // 列表外的 Press：不碰列表。
    drag(&mut ui, &mut sc, row, &[60, 30]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: -600 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    let outside = ui.root();
    let m = Msg::Press { node: outside, x: 0, y: 0 };
    assert!(!sc.on_msg(&mut ui, &m).unwrap());
    assert!(sc.flinging(), "外面的按下不停列表惯性");
}

/// 只做 DragStart + DragMove（不释放），返回每条是否被处理；释放用 `pts_end`。
fn pts_drag(ui: &mut Ui<32>, ps: &mut PullToScroll, row: NodeId, ys: &[u32]) -> Vec<bool> {
    let mut took = Vec::new();
    let mut first = true;
    for &y in ys {
        let m = if first {
            first = false;
            Msg::DragStart { node: row, axis: berry_ui::desc::Axis::Y, x: 10, y }
        } else {
            Msg::DragMove { node: row, x: 10, y, resampled: false }
        };
        took.push(ps.on_msg(ui, &m).unwrap());
    }
    took
}
fn pts_end(ui: &mut Ui<32>, ps: &mut PullToScroll, row: NodeId, vy: i32) -> bool {
    ps.on_msg(ui, &Msg::DragEnd { node: row, vx: 0, vy: vy }).unwrap()
}

/// 下拉刷新与列表滚动的仲裁（iOS 式）：列表独占拖拽——在顶**上滑也滚列表**；在顶下拉 → 回弹
/// 越界量镜像给 Refresh（指示器露出、未越阈回弹）；不在顶下拉 → 列表滚向顶、指示器不动；
/// 滚回顶后继续下拉 → 指示器露出。
#[test]
fn pull_to_scroll_list_owns_drag_and_refresh_mirrors_pull() {
    let mut ui = Ui::<32>::new(100, 200);
    let root = ui.root();
    let t = berry_ui::theme::Tokens::pick(berry_ui::theme::Theme::Light);
    let mut ps = PullToScroll::attach(&mut ui, root, 100, &t, 7).unwrap();
    let rows = [
        ui.add(ps.content(), rect(80)).unwrap(),
        ui.add(ps.content(), rect(80)).unwrap(),
        ui.add(ps.content(), rect(80)).unwrap(),
    ];
    ps.scroll.sync_bounds(&mut ui).unwrap();
    assert!(ps.scroll.max_offset() >= 80, "max={}", ps.scroll.max_offset());
    let ind = ps.refresh.indicator;
    let hidden = ui.paint_offset(ind).unwrap().1;
    assert!(hidden < 0, "指示器初始藏在锚上缘外：{hidden}");
    // 在顶**上滑**（手指向上）：列表照常滚动——这是首版仲裁（整次拖拽交给 Refresh）做不到的。
    let took = pts_drag(&mut ui, &mut ps, rows[0], &[80, 60, 40]);
    assert!(took.iter().all(|t| *t), "{took:?}");
    assert!(ps.scroll.offset() > 0, "在顶上滑也要滚：{}", ps.scroll.offset());
    let _ = pts_end(&mut ui, &mut ps, rows[0], 0);
    assert_eq!(ui.paint_offset(ind).unwrap().1, hidden, "上滑不露指示器");
    // 回顶，下拉 30：列表 raw 越界 -15（阻力 500‰）→ 镜像 → 指示器露出；列表逻辑 offset 仍 0。
    ps.scroll.scroll_to(&mut ui, 0).unwrap();
    let took = pts_drag(&mut ui, &mut ps, rows[0], &[50, 60, 70, 80]);
    assert!(took.iter().all(|t| *t), "{took:?}");
    assert_eq!(ps.scroll.offset(), 0);
    assert_eq!((ps.scroll.raw_offset(), ps.scroll.visual_offset()), (-30, -15), "回弹：raw -30、视觉 -15");
    let shown = ui.paint_offset(ind).unwrap().1;
    assert!(shown > hidden, "指示器随拉出量露出：{hidden} → {shown}");
    assert!(shown <= hidden + 15 + 1, "指示器跟随的是阻尼后的视觉拉出量：{shown}");
    assert!(!ps.refresh.is_refreshing());
    // 释放（未越阈、零速度）：列表弹回 0，Refresh 回弹藏回。
    let _ = pts_end(&mut ui, &mut ps, rows[0], 0);
    assert!(!ps.refresh.is_refreshing(), "15 < 阈值：不触发");
    let mut still = true;
    let mut now = 1_000_000u64;
    let mut budget = 0;
    while still && budget < 600 {
        frame(&mut ui, now);
        still = ps.tick(&mut ui).unwrap();
        now += 16_000_000;
        budget += 1;
    }
    assert_eq!((ps.scroll.offset(), ps.scroll.raw_offset()), (0, 0), "列表弹回");
    assert_eq!(ui.paint_offset(ind).unwrap().1, hidden, "指示器藏回");
    // 不在顶（滚到 80）：下拉 30 → 列表回到 50；指示器不动。
    ps.scroll.scroll_to(&mut ui, 80).unwrap();
    let took = pts_drag(&mut ui, &mut ps, rows[0], &[50, 60, 70, 80]);
    assert!(took.iter().all(|t| *t), "{took:?}");
    assert_eq!(ps.scroll.offset(), 50);
    assert_eq!(ui.paint_offset(ind).unwrap().1, hidden, "Refresh 未动");
    let _ = pts_end(&mut ui, &mut ps, rows[0], 0);
    // 从 50 一路下拉到越界（+80）：列表先到顶再越界 → 指示器露出（iOS 同）。
    let took = pts_drag(&mut ui, &mut ps, rows[0], &[20, 50, 80, 110]);
    assert!(took.iter().all(|t| *t), "{took:?}");
    assert_eq!(ps.scroll.offset(), 0);
    assert!(ps.scroll.raw_offset() < 0, "越过顶：raw={}", ps.scroll.raw_offset());
    assert!(ui.paint_offset(ind).unwrap().1 > hidden, "越界后指示器露出");
    let _ = pts_end(&mut ui, &mut ps, rows[0], 0);
    // 列表里的 Press 只停惯性、不被消费。
    let m = Msg::Press { node: rows[0], x: 5, y: 5 };
    assert!(!ps.on_msg(&mut ui, &m).unwrap());
}

/// appdemo main.rs 分发顺序的库级复刻：同一棵树里有页级 Refresh 格与 PullToScroll 格，Y 拖拽按
/// "pts 先 → 页级 Refresh → 页级拖滚兜底" 分发。断言：拖列表滚列表、不动页级指示器、不落页级兜底；
/// 拖页级 Refresh 格露指示器、不动列表。
#[test]
fn gallery_dispatch_order_pts_then_page_refresh_then_page_scroll() {
    use berry_ui::pattern::Refresh;
    let mut ui = Ui::<64>::new(200, 400);
    let root = ui.root();
    let t = berry_ui::theme::Tokens::pick(berry_ui::theme::Theme::Light);
    let page = ui
        .add(root, ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: Some(200), h: Some(400), cross: CrossAlign::Stretch }) })
        .unwrap();
    // 页级 Refresh 格（0..100）
    let mut page_rf = Refresh::attach(&mut ui, page, &t, 1).unwrap();
    let page_row = ui.add(page_rf.content, rect(80)).unwrap();
    // PullToScroll 格（100..220：48 指示带 + 120 视口）
    let mut pts = PullToScroll::attach(&mut ui, page, 120, &t, 1).unwrap();
    let rows = [
        ui.add(pts.content(), rect(80)).unwrap(),
        ui.add(pts.content(), rect(80)).unwrap(),
        ui.add(pts.content(), rect(80)).unwrap(),
    ];
    pts.scroll.sync_bounds(&mut ui).unwrap();
    ui.set_press_map(&[(page_row, page_row), (rows[0], rows[0]), (rows[1], rows[1])]).unwrap();
    ui.layout();
    let sb = ui.bounds(pts.scroll.scroll()).unwrap();
    // 页级 Refresh 格 = 其内容行高 80（本测试没加 48 指示带）；列表视口紧随其后。
    assert_eq!((sb.y, sb.h), (80, 120), "列表视口在页级 Refresh 格之下：{sb:?}");
    // 分发器：复刻 main.rs 的顺序。返回 (列表处理, 页级 Refresh 触发, 落页级兜底)。
    let mut page_scroll_fallback = false;
    let mut dispatch = |ui: &mut Ui<64>, pts: &mut PullToScroll, page_rf: &mut Refresh, m: &Msg| -> (bool, bool, bool) {
        let mut pts_took = false;
        let mut page_fired = false;
        let mut fell_back = false;
        match m {
            Msg::DragStart { axis: Axis::Y, .. } => {
                pts_took = pts.on_msg(ui, m).unwrap();
                let mut claimed = pts_took;
                if !claimed {
                    claimed = page_rf.on_msg(ui, m);
                }
                if !claimed {
                    fell_back = true;
                    claimed = true;
                }
                let _ = claimed;
            }
            Msg::DragMove { .. } | Msg::DragEnd { .. } | Msg::Cancel { .. } => {
                pts_took = pts.on_msg(ui, m).unwrap();
                page_fired = page_rf.on_msg(ui, m);
            }
            _ => {}
        }
        (pts_took, page_fired, fell_back)
    };
    let page_ind_hidden = ui.paint_offset(page_rf.indicator).unwrap().1;
    // 拖列表（在顶手指上滑，起点在第二行）：列表照常滚（列表独占拖拽）、页级指示器不动、不落兜底。
    let x = 100u32;
    let y0 = (sb.y + sb.h - 10) as u32;
    let mut r = dispatch(&mut ui, &mut pts, &mut page_rf, &Msg::DragStart { node: rows[1], axis: Axis::Y, x, y: y0 });
    page_scroll_fallback |= r.2;
    assert!(r.0 && !r.2, "列表认领、不落页级兜底：{r:?}");
    for i in 1..=3 {
        r = dispatch(&mut ui, &mut pts, &mut page_rf, &Msg::DragMove { node: rows[1], x, y: y0 - i as u32 * 15, resampled: false });
    }
    let _ = dispatch(&mut ui, &mut pts, &mut page_rf, &Msg::DragEnd { node: rows[1], vx: 0, vy: 0 });
    assert!(pts.scroll.offset() > 0, "列表滚了：{}", pts.scroll.offset());
    assert_eq!(ui.paint_offset(page_rf.indicator).unwrap().1, page_ind_hidden, "页级 Refresh 指示器不动");
    assert!(!page_scroll_fallback);
    pts.scroll.scroll_to(&mut ui, 0).unwrap();
    // 拖页级 Refresh 格（手指下滑）：指示器露出、列表不动。
    let py = 40u32;
    let r = dispatch(&mut ui, &mut pts, &mut page_rf, &Msg::DragStart { node: page_row, axis: Axis::Y, x, y: py });
    assert!(!r.0 && !r.2, "列表不认领（不在其子树）、也不落兜底：{r:?}");
    for i in 1..=3 {
        let _ = dispatch(&mut ui, &mut pts, &mut page_rf, &Msg::DragMove { node: page_row, x, y: py + i as u32 * 15, resampled: false });
    }
    assert!(ui.paint_offset(page_rf.indicator).unwrap().1 > page_ind_hidden, "页级指示器露出");
    assert_eq!(pts.scroll.offset(), 0, "列表不动");
    let _ = dispatch(&mut ui, &mut pts, &mut page_rf, &Msg::DragEnd { node: page_row, vx: 0, vy: 0 });
}

/// 无弹簧档（系统运动上限 POWER_MODE_DIM）下，惯性/回弹降级为补间而不是当帧瞬移：惯性是补间
/// （无弹簧、时长 3τ）、逐步到达投影目标；越界回弹是 240ms 补间；`flinging` 以"本节点本属性
/// 是否有在途运动"判终止（不是全局弹簧数）。
#[test]
fn no_springs_tier_fling_and_back_fall_back_to_tweens() {
    use berry_gfx::tier::{motion_ceiling, MotionCeiling, PowerTier, RuntimePressure, POWER_MODE_DIM};
    let mut ui = Ui::<16>::new(100, 200);
    let root = ui.root();
    let mut sc = ScrollController::attach(&mut ui, root, 100).unwrap();
    for _ in 0..3 {
        ui.add(sc.content(), rect(80)).unwrap();
    }
    sc.sync_bounds(&mut ui).unwrap();
    assert_eq!(sc.max_offset(), 140);
    ui.set_system_motion_ceiling(MotionCeiling::from_word(
        motion_ceiling(PowerTier::P2MobileBattery, &RuntimePressure { power_mode: POWER_MODE_DIM, ..RuntimePressure::nominal() }).to_word(),
    ));
    let b = ui.motion_budget();
    assert!(b.enabled && !b.springs, "夹具前提：该档无弹簧");
    frame(&mut ui, 1_000_000);
    // 惯性 −800 px/s（手指上滑，offset 增）→ 投影 200 → 夹到 140；降级为补间。
    assert!(sc.fling_from(&mut ui, -800).unwrap());
    assert!(sc.flinging());
    assert_eq!(ui.motion_counts(), (1, 0), "惯性是补间、无弹簧");
    let mut now = 1_000_000u64;
    let mut last = sc.offset();
    let mut reached_at = None;
    let mut steps = 0u32;
    for _ in 0..80 {
        now += 16_000_000;
        frame(&mut ui, now);
        let still = sc.tick(&mut ui).unwrap();
        assert!(sc.offset() >= last, "单向递减速，不回跳");
        if sc.offset() != last {
            steps += 1;
        }
        last = sc.offset();
        if sc.offset() == 140 && reached_at.is_none() {
            reached_at = Some(now);
        }
        if !still {
            break;
        }
    }
    let at = reached_at.expect("须到达投影目标 140");
    // 该档 transition_cap = 150ms 把 3τ 显式夹到帽——仍是多帧渐进，不是当帧瞬移。
    let cap = b.transition_cap_ns;
    assert!(steps >= 3, "至少 3 个中间帧（{steps}）");
    assert!(at - 1_000_000 >= 3 * 16_000_000, "用时不少于 3 帧（{}）", at - 1_000_000);
    assert!(at - 1_000_000 <= cap.max(FLING_TWEEN_NS.min(cap)) + 16_000_000, "不超过帽 + 一帧（{}）", at - 1_000_000);
    assert_eq!(sc.offset(), 140);
    assert!(!sc.flinging());
    // 回顶后下拉越界（raw -30/视觉 -15），释放 → 回弹为 240ms 补间，逐帧回 0。
    sc.scroll_to(&mut ui, 0).unwrap();
    let row = sc.content();
    drag(&mut ui, &mut sc, row, &[50, 60, 70, 80]);
    assert!(sc.raw_offset() < 0);
    assert!(sc.spring_back(&mut ui, 0).unwrap());
    assert_eq!(ui.motion_counts(), (1, 0), "回弹也是补间");
    let t_back = now;
    let mut zero_at = None;
    let mut steps = 0u32;
    let mut last_raw = sc.raw_offset();
    for _ in 0..40 {
        now += 16_000_000;
        frame(&mut ui, now);
        let still = sc.tick(&mut ui).unwrap();
        if sc.raw_offset() != last_raw {
            steps += 1;
            last_raw = sc.raw_offset();
        }
        if sc.raw_offset() == 0 && zero_at.is_none() {
            zero_at = Some(now);
        }
        if !still {
            break;
        }
    }
    let z = zero_at.expect("须回到 0") - t_back;
    assert!(steps >= 2 && z >= 2 * 16_000_000, "回弹是多帧补间（steps={steps}, {z}ns）");
    assert!(z <= BACK_TWEEN_NS, "回弹不超过 240ms（{z}ns）");
    assert_eq!((sc.offset(), sc.raw_offset()), (0, 0));
    assert!(!sc.flinging());
}

/// 按下停住越界回弹 = 原地"按住"（视觉不动、不夹回），抬手（无拖拽）才回弹——iOS 手感。
#[test]
fn press_pauses_rubber_spring_back_in_place_and_release_resumes() {
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    drag(&mut ui, &mut sc, row, &[50, 70, 90]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    frame(&mut ui, 2_000_000_000);
    let _ = sc.tick(&mut ui).unwrap();
    assert!(sc.flinging() && sc.overscrolled());
    let before = -(ui.paint_offset(sc.content()).unwrap().1 as i32);
    let m = Msg::Press { node: row, x: 10, y: 10 };
    assert!(!sc.on_msg(&mut ui, &m).unwrap(), "Press 不消费");
    assert!(!sc.flinging(), "按下即停");
    assert!(sc.overscrolled() && sc.visual_offset() == before, "原地按住：不夹回、不跳变");
    frame(&mut ui, 3_000_000_000);
    assert_eq!(sc.visual_offset(), before);
    assert_eq!(-(ui.paint_offset(sc.content()).unwrap().1 as i32), before, "画面也不动");
    assert_eq!(ui.motion_counts(), (0, 0));
    let m = Msg::Release { node: row, x: 10, y: 10 };
    assert!(sc.on_msg(&mut ui, &m).unwrap(), "抬手 → 回弹（消费）");
    assert!(sc.flinging());
    settle(&mut ui, &mut sc, 3_000_000_000);
    assert_eq!((sc.offset(), sc.raw_offset()), (0, 0));
    assert!(!sc.flinging());
    drag(&mut ui, &mut sc, row, &[50, 90]);
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    let outside = ui.root();
    let m = Msg::Release { node: outside, x: 0, y: 0 };
    assert!(!sc.on_msg(&mut ui, &m).unwrap());
    assert!(sc.flinging(), "区外抬手不打断回弹");
}

/// 取消（系统手势/多指等 referee 裁决）：清追踪、越界段回弹，不把内容卡在橡皮筋位置；
/// 取消后没有 DragStart 的 DragMove/DragEnd 不被消费。
#[test]
fn cancel_clears_tracking_and_springs_back_overscroll() {
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    drag(&mut ui, &mut sc, row, &[50, 70, 90]);
    assert!(sc.overscrolled(), "夹具：下拉越界中");
    let m = Msg::Cancel { node: row };
    assert!(sc.on_msg(&mut ui, &m).unwrap(), "取消消费");
    assert!(sc.flinging(), "越界段回弹");
    settle(&mut ui, &mut sc, 1_000_000);
    assert_eq!((sc.offset(), sc.raw_offset()), (0, 0));
    let m = Msg::DragMove { node: row, x: 10, y: 120, resampled: false };
    assert!(!sc.on_msg(&mut ui, &m).unwrap(), "取消后孤儿 DragMove 不消费");
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(!sc.on_msg(&mut ui, &m).unwrap(), "取消后孤儿 DragEnd 不消费");
    let m = Msg::Cancel { node: row };
    assert!(!sc.on_msg(&mut ui, &m).unwrap());
    assert!(!sc.flinging());
    drag(&mut ui, &mut sc, row, &[150, 120]);
    assert_eq!(sc.offset(), 30);
    let m = Msg::Cancel { node: row };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(!sc.flinging());
    assert_eq!(sc.offset(), 30, "界内取消：留在原位");
}

/// 一条 Drag 流由 DragStart 的命中节点拥有：别的行/嵌套列表的 Move、End、Cancel 不得串入；
/// 同一节点即使坐标已经离开视口仍继续跟手（手指离开边界不应丢失滚动捕获）。
#[test]
fn drag_stream_is_owned_by_start_node() {
    let (mut ui, mut sc, rows) = setup();
    let a = rows[0];
    let b = rows[1];
    assert!(sc
        .on_msg(
            &mut ui,
            &Msg::DragStart { node: a, axis: berry_ui::desc::Axis::Y, x: 10, y: 100 },
        )
        .unwrap());
    assert!(!sc
        .on_msg(
            &mut ui,
            &Msg::DragMove { node: b, x: 10, y: 50, resampled: false },
        )
        .unwrap(), "另一行的 Move 不得接管");
    assert_eq!(sc.offset(), 0);
    assert!(!sc.on_msg(&mut ui, &Msg::DragEnd { node: b, vx: 0, vy: -600 }).unwrap());
    assert!(!sc.on_msg(&mut ui, &Msg::Cancel { node: b }).unwrap());
    assert_eq!(sc.offset(), 0, "foreign stream 无副作用");
    // 同一 owner：坐标离开视口仍保留捕获，Delta = 100 - 80 = +20。
    assert!(sc
        .on_msg(
            &mut ui,
            &Msg::DragMove { node: a, x: 10, y: 80_000, resampled: false },
        )
        .unwrap());
    assert_eq!(sc.offset(), 0, "大幅下拉在顶上进入越界，逻辑 offset 仍夹 0");
    assert!(sc.overscrolled());
    assert!(sc.on_msg(&mut ui, &Msg::Cancel { node: a }).unwrap());
    assert!(sc.flinging(), "owner Cancel → 越界回弹");
    settle(&mut ui, &mut sc, 1_000_000);
    assert_eq!((sc.offset(), sc.raw_offset()), (0, 0));
}

/// PullToScroll 的取消转发链：下拉越界中（指示器已露出）referee 判取消 → 列表清追踪并回弹、
/// Refresh 取消自己的拖拽；指示器回藏、不触发刷新；之后孤儿 DragMove/End 不被消费。
#[test]
fn pull_to_scroll_cancel_springs_list_and_cancels_refresh() {
    let mut ui = Ui::<32>::new(100, 200);
    let root = ui.root();
    let t = berry_ui::theme::Tokens::pick(berry_ui::theme::Theme::Light);
    let mut ps = PullToScroll::attach(&mut ui, root, 100, &t, 7).unwrap();
    let rows = [
        ui.add(ps.content(), rect(80)).unwrap(),
        ui.add(ps.content(), rect(80)).unwrap(),
    ];
    ps.scroll.sync_bounds(&mut ui).unwrap();
    let ind = ps.refresh.indicator;
    let hidden = ui.paint_offset(ind).unwrap().1;
    let took = pts_drag(&mut ui, &mut ps, rows[0], &[50, 60, 70, 80]);
    assert!(took.iter().all(|t| *t), "{took:?}");
    assert_eq!((ps.scroll.raw_offset(), ps.scroll.visual_offset()), (-30, -15));
    assert!(ui.paint_offset(ind).unwrap().1 > hidden, "指示器已露出");
    let m = Msg::Cancel { node: rows[0] };
    assert!(ps.on_msg(&mut ui, &m).unwrap(), "取消：列表侧消费");
    assert!(ps.scroll.flinging(), "列表越界段回弹");
    assert!(!ps.refresh.is_refreshing(), "取消不触发刷新");
    let m = Msg::DragMove { node: rows[0], x: 10, y: 90, resampled: false };
    assert!(!ps.on_msg(&mut ui, &m).unwrap(), "取消后孤儿 DragMove 不消费");
    let m = Msg::DragEnd { node: rows[0], vx: 0, vy: 0 };
    assert!(!ps.on_msg(&mut ui, &m).unwrap(), "取消后孤儿 DragEnd 不消费");
    let mut still = true;
    let mut now = 1_000_000u64;
    let mut budget = 0;
    while (budget < 600) {
        frame(&mut ui, now);
        still = ps.tick(&mut ui).unwrap();
        ps.settle(&mut ui);
        now += 16_000_000;
        budget += 1;
        if !still && !ps.refresh.is_refreshing() {
            break;
        }
    }
    assert!(!still && budget < 600, "回弹须落定");
    assert_eq!((ps.scroll.offset(), ps.scroll.raw_offset()), (0, 0));
    assert!(!ps.refresh.is_refreshing());
    // 指示器回藏：取消后 Refresh 收起自己的拉出量（淡出/回位）。
    for _ in 0..120 {
        frame(&mut ui, now);
        ps.settle(&mut ui);
        now += 16_000_000;
    }
    assert_eq!(ui.paint_offset(ind).unwrap().1, hidden, "取消后指示器回藏");
}

/// `at_top` = 静止在顶：raw 恰 0 且不在惯性中。下拉中、按住越界段（原地停住）、起步惯性、
/// 回弹途中、滚离顶都不算；回弹落定后重新为真。
#[test]
fn at_top_means_at_rest_exactly_at_top() {
    let (mut ui, mut sc, rows) = setup();
    let row = rows[0];
    assert!(sc.at_top());
    drag(&mut ui, &mut sc, row, &[50, 70]);
    assert!(!sc.at_top(), "下拉中（raw<0）不算在顶");
    let m = Msg::DragEnd { node: row, vx: 0, vy: 0 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    assert!(!sc.at_top(), "回弹途中不算");
    frame(&mut ui, 2_000_000_000);
    let _ = sc.tick(&mut ui).unwrap();
    let m = Msg::Press { node: row, x: 10, y: 10 };
    assert!(!sc.on_msg(&mut ui, &m).unwrap());
    assert!(!sc.flinging() && sc.raw_offset() < 0);
    assert!(!sc.at_top(), "按住越界段（原地停住）不算在顶");
    let m = Msg::Release { node: row, x: 10, y: 10 };
    assert!(sc.on_msg(&mut ui, &m).unwrap());
    settle(&mut ui, &mut sc, 2_000_000_000);
    assert!(sc.at_top(), "回弹落定 → 在顶");
    // 在顶起步的惯性：raw 仍 0 的瞬间也不算（马上要离开）。
    assert!(sc.fling_from(&mut ui, -600).unwrap());
    assert!(!sc.at_top(), "起步惯性不算");
    settle(&mut ui, &mut sc, 2_000_000_000);
    assert!(!sc.at_top(), "已滚离顶");
    sc.scroll_to(&mut ui, 0).unwrap();
    assert!(sc.at_top());
}

/// PullToScroll 必须转发 Release：点按把越界回弹按住在原地后，抬手要能弹回去——否则内容卡死。
#[test]
fn pull_to_scroll_forwards_release_so_held_overscroll_springs_back() {
    let mut ui = Ui::<32>::new(100, 200);
    let root = ui.root();
    let t = berry_ui::theme::Tokens::pick(berry_ui::theme::Theme::Light);
    let mut ps = PullToScroll::attach(&mut ui, root, 100, &t, 7).unwrap();
    let rows = [
        ui.add(ps.content(), rect(80)).unwrap(),
        ui.add(ps.content(), rect(80)).unwrap(),
    ];
    ps.scroll.sync_bounds(&mut ui).unwrap();
    let row = rows[0];
    let took = pts_drag(&mut ui, &mut ps, row, &[50, 60, 70, 80]);
    assert!(took.iter().all(|t| *t));
    assert!(pts_end(&mut ui, &mut ps, row, 0), "DragEnd 由列表消费（越界回弹）");
    assert!(!ps.refresh.is_refreshing(), "15 < 阈值：Refresh 不触发");
    assert!(ps.scroll.flinging());
    frame(&mut ui, 2_000_000_000);
    let _ = ps.tick(&mut ui).unwrap();
    let m = Msg::Press { node: row, x: 10, y: 10 };
    assert!(!ps.on_msg(&mut ui, &m).unwrap());
    assert!(!ps.scroll.flinging() && ps.scroll.raw_offset() < 0, "按住在越界段");
    let m = Msg::Release { node: row, x: 10, y: 10 };
    assert!(ps.on_msg(&mut ui, &m).unwrap(), "Release 转发 → 列表回弹（消费）");
    assert!(ps.scroll.flinging());
    let mut now = 2_000_000_000u64;
    for _ in 0..600 {
        frame(&mut ui, now);
        ps.tick(&mut ui).unwrap();
        ps.settle(&mut ui);
        now += 16_000_000;
        if !ps.scroll.flinging() {
            break;
        }
    }
    assert_eq!((ps.scroll.offset(), ps.scroll.raw_offset()), (0, 0), "点按后内容不卡在橡皮筋位置");
    assert!(!ps.refresh.is_refreshing());
}

/// PullToScroll 的 Refresh 镜像也必须服从列表 owner：foreign Drag 流不能偷偷改变 pulling/阈值状态。
#[test]
fn pull_to_scroll_foreign_stream_does_not_mutate_refresh_mirror() {
    let mut ui = Ui::<32>::new(100, 200);
    let root = ui.root();
    let t = berry_ui::theme::Tokens::pick(berry_ui::theme::Theme::Light);
    let mut ps = PullToScroll::attach(&mut ui, root, 100, &t, 7).unwrap();
    let a = ui.add(ps.content(), rect(100)).unwrap();
    let b = ui.add(ps.content(), rect(100)).unwrap();
    ps.scroll.sync_bounds(&mut ui).unwrap();
    assert!(ps
        .on_msg(
            &mut ui,
            &Msg::DragStart { node: a, axis: berry_ui::desc::Axis::Y, x: 10, y: 50 },
        )
        .unwrap());
    assert!(ps
        .on_msg(
            &mut ui,
            &Msg::DragMove { node: a, x: 10, y: 80, resampled: false },
        )
        .unwrap());
    let mirror = (ui.paint_offset(ps.refresh.indicator).unwrap(), ps.refresh.is_refreshing());
    assert!(!ps
        .on_msg(
            &mut ui,
            &Msg::DragStart { node: b, axis: berry_ui::desc::Axis::Y, x: 10, y: 50 },
        )
        .unwrap());
    assert_eq!((ui.paint_offset(ps.refresh.indicator).unwrap(), ps.refresh.is_refreshing()), mirror, "foreign DragStart 不重置 Refresh");
    assert!(!ps
        .on_msg(
            &mut ui,
            &Msg::DragMove { node: b, x: 10, y: 120, resampled: false },
        )
        .unwrap());
    assert_eq!((ui.paint_offset(ps.refresh.indicator).unwrap(), ps.refresh.is_refreshing()), mirror, "foreign DragMove 不镜像拉出量");
    assert!(!ps.on_msg(&mut ui, &Msg::DragEnd { node: b, vx: 0, vy: 0 }).unwrap());
    assert_eq!((ui.paint_offset(ps.refresh.indicator).unwrap(), ps.refresh.is_refreshing()), mirror, "foreign DragEnd 不触发阈值");
    assert!(!ps.on_msg(&mut ui, &Msg::Cancel { node: b }).unwrap());
    assert_eq!((ui.paint_offset(ps.refresh.indicator).unwrap(), ps.refresh.is_refreshing()), mirror, "foreign Cancel 不清 owner 的 Refresh");
    assert!(ps.on_msg(&mut ui, &Msg::Cancel { node: a }).unwrap());
}
