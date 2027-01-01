//! 非矩形屏只经 SDK 装入特征；不模拟设备已有铰链信号。
use berry_gfx::cmd::{Cmd, Color, CommandEncoder};
use berry_guiproto::{WmInsets, PHASE_DOWN, PHASE_MOVE, PHASE_UP, WM_INSETS_ZERO};
use berry_ui::diagnostic::HitDumpEntry;
use berry_ui::sdk::{
    DisplayArea, DisplayFeature::*, Insets, Msg, PanePreference::*, Props, PtrEvent, RectI, RectProps, Ui,
    UiError, ViewKind, ViewSpec,
};

fn rect(w: Option<u32>) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Rect,
        key: 0,
        props: Props::Rect(RectProps { bg: Color { r: 0, g: 0, b: 0 }, w, h: None, radius: 0 }),
    }
}

/// `physical_to_logical`：**合成器贴帧场景**的点变换（"内容不重排、整幅转贴"——取景器 / 游戏
/// 画面一类），与 `rotate_display_cw` 的内容重排模型（见下一个测试）解耦。保留为纯几何工具，
/// 钉四条律以免将来误用：① 顺时针一次的角点；② 四步环；③ 180° / 逆时针；④ 自身的矩形包络。
/// 物理 = 原屏 160×100，旋转不动物理。
#[test]
fn physical_to_logical_point_laws_for_compositor_paste() {
    use berry_ui::sdk::Ui;
    let (pw, ph) = (160u32, 100u32);
    // 顺时针：物理 (px,py) → 贴到逻辑 (pw−1−py, px)。物理四角：左上→逻辑右上 (159,0)…
    let cwp = |px: u32, py: u32| (pw - 1 - py, px);
    assert_eq!(cwp(0, 0), (159, 0));
    assert_eq!(cwp(159, 0), (159, 159));
    assert_eq!(cwp(0, 99), (60, 0));
    assert_eq!(cwp(159, 99), (60, 159));
    for &(px, py) in &[(0u32, 0u32), (159, 0), (0, 99), (159, 99), (120, 40)] {
        assert_eq!(Ui::<4>::physical_to_logical(1, pw, ph, px, py), cwp(px, py), "顺时针 @ ({px},{py})");
        assert_eq!(Ui::<4>::physical_to_logical(0, 160, 100, px, py), (px, py), "0 恒等");
        assert_eq!(Ui::<4>::physical_to_logical(2, 160, 100, px, py), (159 - px, 99 - py), "180°");
        assert_eq!(Ui::<4>::physical_to_logical(3, 160, 100, px, py), (py, 159 - px), "逆时针：(py, pw−1−px)");
    }
    // 自身的矩形包络律：物理矩形 (x,y,w,h) 的四角经点律后包络 = (pw−y−h, x, h, w)（半开区间差 1）。
    // 注意与 `DisplayArea::rotated_cw(frame_h)` 的 (H−y−h, x, h, w) **不同源**：那里的 H 是被转
    // 画布的高（画布内转，模型 B 的特征重定位），这里 pw 是物理宽（合成器贴帧，另一场景）。
    let (x, y, w, h) = (20i32, 30, 40, 50);
    let (x0, y0) = cwp(x as u32, (y + h - 1) as u32);
    let (x1, y1) = cwp((x + w - 1) as u32, y as u32);
    assert_eq!((x0 as i32, y0 as i32, (x1 - x0) as i32 + 1, (y1 - y0) as i32 + 1), (160 - y - h, x, h, w));
}

/// 旋转模型（勘误前两轮）：`rotate_display_cw` = **物理屏转 90°、内容按新方向重排**
/// （launcher 测试的用法：转后 `default_layout` 重建横屏桌面）。输入坐标 = 新方向坐标
/// （触摸 IC 随设备转向）→ `push_pointer` **直通**。若它还做反旋转，旋转后按新方向坐标喂会
/// 落空。`display_rotation` 是独立读面（宿主接线读），与 `display_updates` 写入戳无关。
#[test]
fn push_pointer_is_straight_through_in_model_b_rotation() {
    let mut ui = Ui::<8>::new(160, 100);
    let root = ui.root();
    let leaf = ui.add(root, ViewSpec { kind: ViewKind::Rect, key: 0,
        props: Props::Rect(RectProps { bg: Color { r: 0xFF, g: 0xFF, b: 0xFF }, w: Some(40), h: Some(20), radius: 0 }) }).unwrap();
    ui.set_a11y(leaf, berry_ui::ROLE_BUTTON, b"leaf").unwrap();
    ui.layout();
    ui.set_offset(leaf, 20, 30).unwrap();
    assert_eq!(ui.bounds(leaf).unwrap(), RectI::new(20, 30, 40, 20));
    ui.push_pointer(PtrEvent::from_wire(PHASE_DOWN, 1, 40, 40, 10, 1, 500)).unwrap();
    ui.push_pointer(PtrEvent::from_wire(PHASE_UP, 1, 40, 40, 20, 0, 0)).unwrap();
    assert!(ui.pump_input(0).iter().any(|m| *m == Msg::Click { node: leaf }), "步数 0 命中");
    // 旋转：新方向 100×160；重排后节点重锚到 (20,30,40,20)。输入直通：新方向坐标 (40,39) 命中。
    ui.rotate_display_cw(Insets::ZERO);
    assert_eq!((ui.display_rotation(), ui.frame_size()), (1, (100, 160)));
    ui.layout();
    ui.set_offset(leaf, 20, 30).unwrap();
    assert_eq!(ui.bounds(leaf).unwrap(), RectI::new(20, 30, 40, 20), "旋转后重锚");
    ui.push_pointer(PtrEvent::from_wire(PHASE_DOWN, 1, 40, 39, 110, 1, 500)).unwrap();
    ui.push_pointer(PtrEvent::from_wire(PHASE_UP, 1, 40, 39, 120, 0, 0)).unwrap();
    assert!(ui.pump_input(0).iter().any(|m| *m == Msg::Click { node: leaf }),
        "模型 B：输入直通，新方向坐标 (40,39) 命中");
    ui.set_display_area(DisplayArea::new(&[FoldX(50)], Largest).unwrap());
    assert_eq!(ui.display_rotation(), 1, "set_display_area 不动旋转步数");
    for _ in 0..3 { ui.rotate_display_cw(Insets::ZERO); }
    assert_eq!((ui.display_rotation(), ui.frame_size()), (0, (160, 100)), "四步回零");
}

#[test]
fn replacing_tree_restores_geometry_handles_and_interaction_on_failure() {
    use berry_ui::layout::DisplayTreeSlot;
    let mut ui = Ui::<5>::new(160, 100);
    let root = ui.root();
    let leaf = ui.add(root, rect(None)).unwrap();
    ui.set_display_area(DisplayArea::new(&[FoldX(80)], Largest).unwrap());
    ui.set_a11y(leaf, berry_ui::ROLE_BUTTON, b"before").unwrap();
    ui.set_paint_scope(&[leaf]).unwrap();
    ui.set_press_map(&[(leaf, leaf)]).unwrap();
    ui.layout();
    ui.push_pointer(PtrEvent::from_wire(PHASE_DOWN, 1, 20, 30, 10, 1, 500)).unwrap();
    ui.pump_input(0);
    use berry_ui::anim::{Anim, AnimProp, Easing};
    ui.anim_add(Anim { node: leaf, prop: AnimProp::OffsetX, from: 0, to: 5,
        start_ns: 100, dur_ns: 1000, easing: Easing::Linear }).unwrap();
    let before = (ui.display_constraints(), ui.bounds(leaf), *ui.damage(), ui.motion_budget());
    let mut slots = [DisplayTreeSlot::default(); 5];
    assert_eq!(ui.try_rebuild_display_tree(&mut slots[..4], |_| -> Result<(), UiError> { panic!() }), Err(UiError::NodeFull));
    let updates = ui.display_updates();
    let failure = ui.try_rebuild_display_tree(&mut slots, |tree| {
        tree.rotate_display_cw(Insets::ZERO);
        let parent = tree.root();
        for _ in 0..5 { tree.add(parent, rect(None))?; }
        Ok(())
    });
    assert_eq!(failure, Err(UiError::NodeFull));
    assert_eq!(ui.display_updates(), updates);
    assert_eq!(ui.frame_size(), (160, 100));
    assert_eq!(before, (ui.display_constraints(), ui.bounds(leaf), *ui.damage(), ui.motion_budget()));
    assert!(ui.paint_scoped() && ui.anim_active());
    assert_eq!(ui.a11y_iter().next().unwrap().node, leaf);
    ui.push_pointer(PtrEvent::from_wire(PHASE_UP, 1, 20, 30, 20, 0, 0)).unwrap();
    assert!(ui.pump_input(0).iter().any(|m| *m == Msg::Click { node: leaf }));
    let fresh = ui.try_rebuild_display_tree(&mut slots, |tree| {
        tree.rotate_display_cw(Insets::ZERO);
        let parent = tree.root();
        tree.add(parent, rect(None))
    }).unwrap();
    assert_ne!(fresh, leaf);
    assert_eq!(ui.bounds(leaf), Err(UiError::NodeBad));
    assert_eq!(ui.frame_size(), (100, 160));
    assert!(!ui.paint_scoped() && !ui.anim_active());
    assert!(ui.damage().full);
}

#[test]
fn wm_ime_reselects_from_raw_edges_without_accumulating_previous_pane() {
    let mut ui = Ui::<8>::new(200, 300);
    let root = ui.root();
    let content = ui.add(root, rect(None)).unwrap();
    let wm = WmInsets { status_top: 10, cutout_left: 3, cutout_right: 7, nav_bottom: 20, ..WM_INSETS_ZERO };
    ui.set_insets(wm.into());
    ui.layout();
    let plain = RectI::new(3, 10, 190, 270);
    assert_eq!(ui.bounds(content).unwrap(), plain);
    let area = DisplayArea::new(&[FoldY(120)], Largest).unwrap();
    ui.set_display_area(area);
    ui.layout();
    assert_eq!(ui.bounds(content).unwrap(), RectI::new(3, 120, 190, 160));
    ui.drain_damage();
    ui.set_display_area(area);
    ui.set_insets(WmInsets { ime_bottom: 5, ..wm }.into());
    assert_eq!(ui.layout().placed, 0);
    assert!(ui.damage().is_empty());
    let ime = WmInsets { ime_bottom: 100, ..wm };
    assert_eq!(ui.set_insets(ime.into()), wm.into());
    assert!(ui.damage().full);
    ui.layout();
    assert_eq!(ui.bounds(content).unwrap(), RectI::new(3, 10, 190, 110));
    assert_eq!(ui.viewport(), (190, 110));
    assert_eq!(ui.set_insets(wm.into()), ime.into());
    assert_eq!(ui.display_rect(), RectI::new(3, 120, 190, 160));
    ui.set_display_area(DisplayArea::default());
    assert_eq!(ui.insets(), wm.into());
    assert_eq!(ui.display_rect(), plain);
}

#[test]
fn ordinary_ime_covering_active_press_cancels_instead_of_clicking() {
    let mut ui = Ui::<8>::new(100, 100);
    let root = ui.root();
    let leaf = ui.add(root, rect(None)).unwrap();
    ui.layout();
    ui.push_pointer(PtrEvent::from_wire(PHASE_DOWN, 1, 30, 90, 1, 1, 500)).unwrap();
    assert!(matches!(ui.pump_input(0).iter().next(), Some(Msg::Press { node, .. }) if *node == leaf));
    ui.set_insets(WmInsets { ime_bottom: 10, ..WM_INSETS_ZERO }.into());
    ui.layout();
    assert_eq!(ui.node_at(30, 89), Some(leaf));
    assert_eq!(ui.node_at(30, 90), None);
    ui.push_pointer(PtrEvent::from_wire(PHASE_UP, 1, 30, 90, 2, 0, 0)).unwrap();
    let result = ui.pump_input(0);
    assert_eq!(result.len(), 1);
    assert_eq!(result.iter().next(), Some(&Msg::Cancel { node: leaf }));
}

#[test]
fn rotation_moves_hinge_hole_and_anchor_but_keyboard_stays_at_bottom() {
    let area = DisplayArea::new(
        &[Hinge(RectI::new(70, -10, 10, 130)), Cutout(RectI::new(115, 0, 20, 8))],
        At { x: 85, y: 12 },
    )
    .unwrap();
    let mut ui = Ui::<8>::new(140, 100);
    ui.set_display_area(area);
    assert_eq!(ui.display_rect(), RectI::new(80, 8, 60, 92));
    ui.rotate_display_cw(WmInsets { ime_bottom: 15, nav_bottom: 5, ..WM_INSETS_ZERO }.into());
    assert_eq!(ui.frame_size(), (100, 140));
    assert_eq!(ui.display_rect(), RectI::new(0, 80, 92, 45));
    for _ in 0..3 {
        ui.rotate_display_cw(Insets::ZERO);
    }
    assert_eq!(ui.display_rect(), RectI::new(80, 8, 60, 92));
    ui.set_viewport(50, 100);
    assert_eq!(ui.display_rect(), RectI::new(0, 0, 50, 100));
    let crease = DisplayArea::new(&[FoldX(50), FoldY(20)], At { x: 50, y: 19 }).unwrap();
    assert_eq!(crease.select(100, 90, Insets::ZERO), RectI::new(50, 0, 50, 20));
    assert_eq!(crease.rotated_cw(90).select(90, 100, Insets::ZERO), RectI::new(70, 50, 20, 50));
}

#[test]
fn obstacles_are_order_independent_and_capacity_overflow_is_explicit() {
    let mut features = [
        Cutout(RectI::new(-30, -10, 50, 40)),
        Occlusion(RectI::new(75, 70, 60, 40)),
        Cutout(RectI::new(0, 12, 10, 15)),
        Occlusion(RectI::new(40, 50, 0, 5)),
    ];
    let choose = |f: &[_], p| DisplayArea::new(f, p).unwrap().select(100, 100, Insets::ZERO);
    let best = RectI::new(20, 0, 80, 70);
    assert_eq!(choose(&features, Largest), best);
    features.reverse();
    assert_eq!(choose(&features, At { x: 2, y: 3 }), best);
    assert_eq!(choose(&features, At { x: 5, y: 95 }), RectI::new(0, 30, 75, 70));
    assert_eq!(choose(&[FoldX(50)], Largest), RectI::new(0, 0, 50, 100));
    assert_eq!(choose(&[FoldY(50)], Largest), RectI::new(0, 0, 100, 50));
    let max = [FoldX(1); DisplayArea::MAX_FEATURES];
    assert_eq!(choose(&max, Largest), RectI::new(1, 0, 99, 100));
    assert_eq!(DisplayArea::new(&[FoldX(1); DisplayArea::MAX_FEATURES + 1], Largest), Err(UiError::NodeFull));
}

#[test]
fn full_occlusion_and_hostile_coordinates_do_not_wrap_or_reopen_content() {
    let mut ui = Ui::<8>::new(u32::MAX, u32::MAX);
    let max = i32::MAX;
    ui.set_display_area(DisplayArea::new(&[Hinge(RectI::new(max - 10, 0, max, max))], Largest).unwrap());
    assert_eq!(ui.display_rect(), RectI::new(0, 0, max - 10, max));
    ui.set_viewport(100, 100);
    let root = ui.root();
    ui.add(root, rect(Some(200))).unwrap();
    ui.set_display_area(DisplayArea::new(&[Occlusion(RectI::new(-1, -1, max, max))], Largest).unwrap());
    ui.layout();
    assert_eq!(ui.viewport(), (0, 0));
    assert_eq!(ui.node_at(0, 0), None);
    ui.set_insets(Insets { top: u32::MAX, left: u32::MAX, bottom: u32::MAX, right: u32::MAX, hinge: None });
    assert_eq!(ui.display_rect(), RectI::new(100, 100, 0, 0));
}

#[test]
fn pane_clips_overflow_and_cancels_crossing_touch_even_above_bleed() {
    let mut ui = Ui::<8>::new(120, 60);
    let root = ui.root();
    let bg = ui.add(root, rect(None)).unwrap();
    ui.set_bleed(bg, true).unwrap();
    let clip = ui.add_display_root().unwrap();
    let leaf = ui.add(clip, rect(Some(200))).unwrap();
    ui.set_display_area(DisplayArea::new(&[Hinge(RectI::new(55, 0, 10, 60))], Largest).unwrap());
    ui.layout();
    assert_eq!(ui.bounds(bg).unwrap(), RectI::new(0, 0, 120, 60));
    assert_eq!(ui.bounds(clip).unwrap(), RectI::new(0, 0, 55, 60));
    let mut enc = CommandEncoder::new();
    ui.paint(&mut [], &mut enc);
    let dl = enc.finish();
    assert!(dl
        .iter()
        .any(|c| matches!(c, Cmd::PushClip { rect } if (rect.x, rect.y, rect.w, rect.h) == (0, 0, 55, 60))));
    let mut hits = [HitDumpEntry { x: 0, y: 0, node: None, kind: None, bounds: None }; 3];
    ui.dump_hits(&[(54, 10), (55, 10), (90, 10)], &mut hits).unwrap();
    assert_eq!(hits.map(|h| h.node), [Some(leaf), None, None]);
    for h in hits {
        assert_eq!(ui.node_at(h.x, h.y), h.node);
    }
    let mut event = |phase, x| {
        ui.push_pointer(PtrEvent::from_wire(phase, 0, x, 10, 1, 1, 500)).unwrap();
        ui.pump_input(0)
    };
    assert!(event(PHASE_DOWN, 55).is_empty());
    assert!(event(PHASE_UP, 54).is_empty());
    for phase in [PHASE_UP, PHASE_MOVE] {
        assert!(event(PHASE_DOWN, 54).iter().any(|m| matches!(m, Msg::Press { node, .. } if *node == leaf)));
        let cancelled = event(phase, 55);
        assert_eq!(cancelled.len(), 1);
        assert!(matches!(cancelled.iter().next(), Some(Msg::Cancel { node }) if *node == leaf));
        assert!(event(PHASE_UP, 54).is_empty());
    }
    event(PHASE_DOWN, 54);
    assert!(event(PHASE_UP, 54).iter().any(|m| matches!(m, Msg::Click { node } if *node == leaf)));
}
