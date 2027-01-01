//! G1 刀 1：`MotionSink` 挂点——应用自定义 tween 经 `register_motion` 进 `Ui`，参与
//! `next_wakeup`、帧推进、`anim_active`。规格：`docs/统一动效引擎设计草案-v0.1.md` §2.3b。
use berry_gfx::cmd::{CommandEncoder, Color};
use berry_ui::desc::{NodeId, Props, RectProps, ViewKind, ViewSpec};
use berry_ui::motion::{LinearTween, MotionSink};
use berry_ui::sdk::Ui;

fn scene() -> (Ui<8>, NodeId) {
    let mut ui = Ui::new(400, 800);
    let root = ui.root();
    let spec = ViewSpec {
        kind: ViewKind::Rect,
        key: 1,
        props: Props::Rect(RectProps { w: Some(10), h: Some(10), radius: 0, bg: Color { r: 1, g: 2, b: 3 } }),
    };
    let id = ui.add(root, spec).unwrap();
    ui.set_vsync(8_333_333, 0);
    ui.layout();
    ui.drain_damage();
    (ui, id)
}

#[test]
fn sink_drives_wakeup_frame_and_completes() {
    let (mut ui, id) = scene();
    assert_eq!(ui.next_wakeup(), None, "无动效不醒");
    // 4ms 线性 tween（< vsync 8.33ms）：offset x 0 → 80——sink 期限赢 vsync 拍，
    // 证明 sink 的 next_change_ns 进了 next_wakeup 的 min。
    let sink: &'static mut dyn MotionSink = Box::leak(Box::new(LinearTween::new(id, true, 0, 80, 0, 4_000_000)));
    ui.register_motion(sink).unwrap();
    assert!(ui.anim_active(), "sink 在飞 = 动效占用帧");
    // 起点值 == 当前值 → set_offset 不标 damage → 首帧不落画、phase 停 Idle、
    // next_wakeup 对 Idle 返 None——与内置 anim 同语义（无变化不画是对的）。
    let out = ui.render_frame(0, &mut [], &mut CommandEncoder::new());
    assert!(!out.drew, "起点值无变化不落画");
    assert_eq!(ui.bounds(id).unwrap().x, 0, "起点 offset");
    // 半程帧：有变化 → 落画 → phase Run → next_wakeup 可用
    let out = ui.render_frame(2_000_000, &mut [], &mut CommandEncoder::new());
    assert!(out.drew, "sink 推进产生 damage");
    let x_mid = ui.bounds(id).unwrap().x;
    assert!((38..=42).contains(&x_mid), "半程 offset ≈40: {x_mid}");
    assert!(ui.anim_active(), "未完成仍在飞");
    // 半程后 next_wakeup ≤ sink 终点（4ms）——sink 期限在 min 里
    let due = ui.next_wakeup().unwrap();
    assert!(due <= 4_000_000, "sink 期限进了 next_wakeup 的 min: {due}");
    // 终点：offset = 80，sink 出槽
    let out = ui.render_frame(4_000_000, &mut [], &mut CommandEncoder::new());
    assert!(out.drew);
    assert_eq!(ui.bounds(id).unwrap().x, 80, "终点 offset");
    assert!(!ui.anim_active(), "完成后出槽");
    // Run 态 next_wakeup 仍返 vsync 拍（request-driven：到 IDLE_AFTER_MS 静默才 Idle）——
    // 但不再是 sink 期限（≤4M）。
    let due = ui.next_wakeup().unwrap();
    assert!(due > 4_000_000, "sink 出槽后 next_wakeup 不再是它的期限: {due}");
}

#[test]
fn sink_full_slot_rejects_fifth() {
    let (mut ui, id) = scene();
    for i in 0..4 {
        let sink: &'static mut dyn MotionSink =
            Box::leak(Box::new(LinearTween::new(id, true, 0, 1 + i, 0, 1_000_000_000)));
        ui.register_motion(sink).unwrap();
    }
    let fifth: &'static mut dyn MotionSink = Box::leak(Box::new(LinearTween::new(id, true, 0, 9, 0, 1)));
    assert!(ui.register_motion(fifth).is_err(), "第 5 个满槽");
    // 清掉：全部 tick 到终点
    for _ in 0..4 {
        let _ = ui.render_frame(1_000_000_000, &mut [], &mut CommandEncoder::new());
    }
    assert!(!ui.anim_active());
    let again: &'static mut dyn MotionSink = Box::leak(Box::new(LinearTween::new(id, true, 0, 1, 0, 1)));
    ui.register_motion(again).unwrap();
}

#[test]
fn sink_composes_with_builtin_anim_in_wakeup_min() {
    let (mut ui, id) = scene();
    // 内置 anim 50ms 结束；sink 100ms 结束——next_wakeup 取 min = 50ms
    ui.anim_add(berry_ui::anim::Anim {
        node: id,
        prop: berry_ui::anim::AnimProp::OffsetY,
        from: 0,
        to: 30,
        start_ns: 0,
        dur_ns: 50_000_000,
        easing: berry_ui::anim::Easing::Linear,
    })
    .unwrap();
    let sink: &'static mut dyn MotionSink = Box::leak(Box::new(LinearTween::new(id, true, 0, 80, 0, 4_000_000)));
    ui.register_motion(sink).unwrap();
    // 首帧不落画（起点值无 damage）——phase 停 Idle，next_wakeup 对 Idle 返 None：
    // 与内置 anim 同语义。用一帧真有变化的 tick 推进。
    let _ = ui.render_frame(2_000_000, &mut [], &mut CommandEncoder::new());
    assert!(ui.anim_active(), "sink 半程 + anim 在飞");
    let _ = ui.render_frame(4_000_000, &mut [], &mut CommandEncoder::new());
    assert!(ui.anim_active(), "sink 完成（4ms）但 anim 仍在飞（50ms）");
    assert_eq!(ui.bounds(id).unwrap().x, 80, "sink 到终点");
    let _ = ui.render_frame(50_000_000, &mut [], &mut CommandEncoder::new());
    assert!(!ui.anim_active(), "两者都完成");
    let b = ui.bounds(id).unwrap();
    assert_eq!((b.x, b.y), (80, 30), "两者都到终点");
}

// ── G3 刀 2c：HingeSink ──────────────────────────────────────────────────────
use berry_ui::motion::HingeSink;
use berry_ui::sdk::{Density, DisplayTopology, FoldState, Insets, Panel};

fn dummy_node() -> NodeId {
    // NodeId 私有字段——经一个临时 Ui 拿合法值（root 恒合法、Copy）
    let mut ui = Ui::<8>::new(10, 10);
    ui.root()
}

fn half_fold(angle: u16) -> DisplayTopology {
    DisplayTopology::folded(
        Panel { rect: berry_ui::damage::RectI::new(0, 0, 1088, 1800), density: Density::TWO, insets: Insets::ZERO },
        Panel { rect: berry_ui::damage::RectI::new(0, 1800, 1088, 1800), density: Density::TWO, insets: Insets::ZERO },
        berry_guiproto::Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: angle },
    )
}

#[test]
fn hinge_sink_band_h_matches_topology_hinge_band() {
    // 角度 → 带高 与 DisplayTopology::hinge_band 同源（Half 态线性；Open 0；Closed = a_h）
    for a in [0u16, 29, 30, 60, 90, 120, 149, 150, 180] {
        let topo = half_fold(a);
        let expect = if topo.fold_state() == FoldState::Closed { 1800 } else { topo.hinge_band().h };
        assert_eq!(HingeSink::band_h_for(a, 1800), expect, "angle {a}");
    }
    assert_eq!(HingeSink::band_h_for(10, 1800), 1800, "10° 合上 = a_h");
    assert_eq!(HingeSink::band_h_for(16, 1800), 1788, "16° ≈ 1800×149/150（Half 最厚）");
    assert_eq!(HingeSink::band_h_for(90, 1800), 900);
    assert_eq!(HingeSink::band_h_for(164, 1800), 12, "164° ≈ 1800×1/150（Half 最薄）");
    assert_eq!(HingeSink::band_h_for(180, 1800), 0, "180° 展开无带");
}

#[test]
fn hinge_sink_retarget_continues_from_current_angle_not_from_target() {
    let mut s = HingeSink::new(dummy_node(), 1800, 30, 150, 0, 100_000_000);
    assert_eq!(s.angle_at(0), 30);
    assert_eq!(s.angle_at(50_000_000), 90, "半程");
    // 在 50ms 收到新角度 60——从当前 90 续到 60，不跳；dur 不变（宿主属性）= 再 100ms
    s.retarget(60, 50_000_000);
    assert_eq!(s.angle_at(50_000_000), 90, "retarget 时刻仍是当前角度");
    assert_eq!(s.angle_at(100_000_000), 75, "再 50ms = 半程 75");
    assert_eq!(s.angle_at(150_000_000), 60, "再 100ms 到新目标");
    assert!(s.active());
    // retarget 到相同角度 → done
    s.retarget(s.angle_at(150_000_000), 150_000_000);
    assert!(!s.active(), "同角度 retarget 立即 done");
}

#[test]
fn hinge_sink_emits_wm_hinge_req_with_animated_angle() {
    // 带 x/y/w 来自拓扑；角度取动画当前值——t=0 是 from，终点是 to；解析回来逐字段对上。
    let s = HingeSink::new(dummy_node(), 1800, 90, 10, 1_000, 100_000);
    let band = berry_guiproto::Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 0 };
    let r0 = s.wm_hinge_req(&band, 1_000).unwrap();
    let h0 = berry_guiproto::parse_wm_hinge_req(&r0).unwrap();
    assert_eq!((h0.x, h0.y, h0.w, h0.h, h0.angle_deg), (0, 1800, 1088, 0, 90), "起点角 = from");
    let rm = s.wm_hinge_req(&band, 51_000).unwrap();
    assert_eq!(berry_guiproto::parse_wm_hinge_req(&rm).unwrap().angle_deg, 50, "半程角");
    let r1 = s.wm_hinge_req(&band, 101_000).unwrap();
    assert_eq!(berry_guiproto::parse_wm_hinge_req(&r1).unwrap().angle_deg, 10, "终点角 = to");
    assert_eq!(&r0[..1], &[berry_guiproto::OP_WM_HINGE], "含 opcode");
}

#[test]
fn ui_wm_hinge_req_reads_topology_without_sink_type_cast() {
    let mut ui = Ui::<8>::new(1088, 3600);
    ui.set_topology(&half_fold(90));
    let sink: &'static mut dyn MotionSink =
        Box::leak(Box::new(HingeSink::new(ui.root(), 1800, 90, 10, 0, 100_000_000)));
    ui.register_motion(sink).unwrap();
    let mut wire = [0u8; 9];
    assert_eq!(ui.wm_hinge_req(50_000_000, &mut wire), Some(9));
    let h = berry_guiproto::parse_wm_hinge_req(&wire).unwrap();
    assert_eq!((h.x, h.y, h.w, h.angle_deg), (0, 1800, 1088, 50));
    assert_eq!(h.h, 0, "线上请求不带 h");
    let _ = ui.render_frame(100_000_000, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.wm_hinge_req(100_000_000, &mut wire), None, "终点出槽后无重复报文");
}

#[test]
fn ui_retarget_hinge_continues_from_current_interpolation() {
    let mut ui = Ui::<8>::new(1088, 3600);
    ui.set_topology(&half_fold(90));
    let sink: &'static mut dyn MotionSink =
        Box::leak(Box::new(HingeSink::new(ui.root(), 1800, 90, 10, 0, 100_000_000)));
    ui.register_motion(sink).unwrap();
    assert_eq!(ui.retarget_hinge(60, 50_000_000), 1);
    let mut wire = [0u8; 9];
    let n = ui.wm_hinge_req(50_000_000, &mut wire).unwrap();
    assert_eq!(n, 9);
    assert_eq!(berry_guiproto::parse_wm_hinge_req(&wire).unwrap().angle_deg, 50, "续接点保持当前角");
    assert_eq!(berry_guiproto::parse_wm_hinge_req(&wire).unwrap().w, 1088, "拓扑带仍是原带");
}

#[test]
fn hinge_sink_next_change_only_at_pixel_boundaries() {
    // 每次写入先截到整度：100ms 内 134 个角度步，每度跳 12 像素。
    let s = HingeSink::new(dummy_node(), 1800, 150, 16, 0, 100_000_000);
    let t1 = s.next_change_ns(0).unwrap();
    assert_eq!(t1, 100_000_000u64.div_ceil(134));
    assert_eq!((s.angle_at(t1 - 1), s.angle_at(t1)), (150, 149));
    // 下一拍：从 t1 起再找
    let t2 = s.next_change_ns(t1).unwrap();
    assert_eq!(t2, 200_000_000u64.div_ceil(134));
    // 终点后 None
    assert_eq!(s.next_change_ns(100_000_000), None);
    // Open 态内（175→180）无像素变化
    let flat = HingeSink::new(dummy_node(), 1800, 175, 180, 0, 100_000_000);
    assert_eq!(flat.next_pixel_change(0), None, "Open 态带高恒 0");
    assert_eq!(flat.next_change_ns(0), Some(100_000_000), "只预约终点");
}

#[test]
fn hinge_deadlines_match_an_exhaustive_nanosecond_oracle() {
    for (from, to) in [(0, 180), (180, 0), (179, 160), (15, 16), (60, 12), (60, 150)] {
        for height in [1, 29, 1800] {
            let s = HingeSink::new(dummy_node(), height, from, to, 7, 311);
            let pixel = |t| HingeSink::band_h_for(s.angle_at(t), height);
            for t in 0..=319 {
                let expected = (t+1..=318).find(|&later| pixel(later) != pixel(t));
                assert_eq!(s.next_pixel_change(t), expected, "{from}->{to}, h={height} at {t}");
            }
        }
    }
    let mut s = HingeSink::new(dummy_node(), 1800, 0, 180, 0, u64::MAX);
    assert_eq!(s.angle_at(u64::MAX / 2), 89);
    assert!(!s.retarget_hinge(180, 999));
    assert_eq!(s.start_ns, 0, "同目标采样不能延长期限");
    assert_eq!(s.angle_at(u64::MAX), 180);
    let instant = HingeSink::new(dummy_node(), 1800, 0, 180, 4, 0);
    assert_eq!((instant.angle_at(3), instant.angle_at(4)), (0, 180));
    assert!(instant.active(), "仍需写一次终点");
}

#[test]
fn open_hinge_sink_does_not_create_max_deadline() {
    let mut ui = Ui::<8>::new(1088, 1920);
    ui.set_vsync(16_666_666, 0);
    ui.set_topology(&DisplayTopology::folded(
        Panel { rect: berry_ui::damage::RectI::new(0, 0, 1088, 960), density: Density::TWO, insets: Insets::ZERO },
        Panel { rect: berry_ui::damage::RectI::new(0, 960, 1088, 960), density: Density::TWO, insets: Insets::ZERO },
        berry_guiproto::Hinge { x: 0, y: 960, w: 1088, h: 0, angle_deg: 180 },
    ));
    let sink: &'static mut dyn MotionSink =
        Box::leak(Box::new(HingeSink::new(ui.root(), 960, 175, 180, 0, 100_000_000)));
    ui.register_motion(sink).unwrap();
    ui.wake(0);
    let _ = ui.render_frame(0, &mut [], &mut CommandEncoder::new());
    let due = ui.next_wakeup().expect("Open 平台必须在终点收尾");
    assert_eq!(due, 100_000_000, "无可见变化期间跳过中间 vsync");
}

#[test]
fn hinge_sink_apply_offsets_panel_b_by_band_height() {
    let (mut ui, _id) = scene();
    // 建面板 b 节点
    let root = ui.root();
    let b = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Rect,
                key: 2,
                props: Props::Rect(RectProps { w: Some(10), h: Some(10), radius: 0, bg: Color { r: 4, g: 5, b: 6 } }),
            },
        )
        .unwrap();
    ui.layout();
    ui.drain_damage();
    let sink: &'static mut dyn MotionSink = Box::leak(Box::new(HingeSink::new(b, 1800, 90, 10, 0, 100_000_000)));
    ui.register_motion(sink).unwrap();
    assert!(ui.anim_active());
    // 半程：角度 50 → 带高 1800×115/150 = 1380（0 = 合上、180 = 展开）
    let _ = ui.render_frame(50_000_000, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.bounds(b).unwrap().y, 1380, "半程带高 1380");
    // 终点：10 → Closed → 带高 = a_h = 1800
    let _ = ui.render_frame(100_000_000, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.bounds(b).unwrap().y, 1800);
    assert!(!ui.anim_active(), "到终点出槽");
}

/// Reduce Motion 关掉动效时，在飞 sink 立刻交终态并出槽——不等下一帧、不靠宿主渲染。
/// 此前 sink 继续 active，`next_wakeup` 以"立刻交付终态"返回 last_now，只按截止驱动
/// 而不渲染的宿主会在同一时戳上空转。
#[test]
fn disabling_motion_finishes_in_flight_sinks_at_once() {
    let (mut ui, id) = scene();
    let sink: &'static mut dyn MotionSink = Box::leak(Box::new(LinearTween::new(id, true, 0, 80, 0, 1_000_000_000)));
    ui.register_motion(sink).unwrap();
    assert!(ui.anim_active());
    ui.set_motion_policy(berry_ui::MotionPolicy { enabled: true, reduce_motion: true, duration_permille: 1000, max_active: 4 });
    assert!(!ui.anim_active(), "sinks released as soon as motion is disabled");
    assert_eq!(ui.bounds(id).unwrap().x, 80, "final state delivered immediately");
    assert_eq!(ui.next_wakeup(), None, "no deadline left to spin on");
}

/// 0 时长 / 已完成的 sink 不占槽：此前 4 个 0 时长 LinearTween 就能把槽占满。
#[test]
fn finished_sink_never_occupies_a_slot() {
    let (mut ui, id) = scene();
    for _ in 0..berry_ui::motion::MOTION_SINKS_MAX {
        let dead: &'static mut dyn MotionSink = Box::leak(Box::new(LinearTween::new(id, true, 0, 80, 0, 0)));
        ui.register_motion(dead).unwrap();
    }
    assert!(!ui.anim_active(), "dead sinks are not in flight");
    let live: &'static mut dyn MotionSink = Box::leak(Box::new(LinearTween::new(id, true, 0, 80, 0, 4_000_000)));
    assert!(ui.register_motion(live).is_ok(), "dead sinks must not eat the slots");
}
