//! GUI-3 §8 anim 行：tick 推进（两缓动/终点钉板/结束不再动/Transform
//! 不重排）+ anim_add 满帽 AnimFull + anim_clear + 死节点动画清理。
//!
//! - Linear 中点值级 + 终点精确 `to`（完成即移除——后续帧零动静）。
//! - StepEnd 恒持 from、终点跳 to。
//! - Offset* = Transform 型：只落 paint 偏移（bounds 含 ox/oy 显形），
//!  **不触发重排**（layout() 全缓存命中）；damage = 新旧界包络。
//! - Width/Gap = Layout 型：改 props + 重排消费（新 bounds 生效）。
//! - 未起始占帧（anim_active 真、不应用）；remove 连带清动画。
//!
//! 确定性：全定值时刻推进，无随机无真钟。

use berry_ui::anim::{Anim, AnimProp, Easing};
use berry_ui::desc::{ColProps, Props, RectProps, ViewSpec};
use berry_ui::layout::LayoutStat;
use berry_ui::{Ui, UiError, ViewKind};
use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos};

fn bg(r: u8, g: u8, b: u8) -> Color {
    Color { r, g, b }
}

fn rect_spec(w: u32, h: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Rect,
        key: 0,
        props: Props::Rect(RectProps { bg: bg(1, 2, 3), w: Some(w), h: Some(h), radius: 0 }),
    }
}

/// 已静默的 A(10x10) 单叶树（首排毕 + damage 排空）。
fn settled(ui: &mut Ui<16>) -> berry_ui::NodeId {
    let root = ui.root();
    let a = ui.add(root, rect_spec(10, 10)).unwrap();
    ui.layout();
    ui.drain_damage();
    a
}

fn frame(ui: &mut Ui<16>, now_ns: u64) -> berry_ui::frame::FrameOutcome {
    let mut enc = CommandEncoder::new();
    let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    ui.render_frame(now_ns, &mut scratch, &mut enc)
}

#[test]
fn linear_offset_midpoint_envelope_and_endpoint() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::OffsetX,
        from: 0,
        to: 10,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    assert!(ui.anim_active());

    // 中点 now=6000：elapsed/dur=1/2 → ox=5；damage = 新旧界包络 (0,0,15,10)
    let out = frame(&mut ui, 6000);
    assert!(out.drew);
    assert_eq!(out.damage.count, 1);
    assert_eq!(out.damage.rects[0], berry_guiproto::Rect { x: 0, y: 0, w: 15, h: 10 });
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(5, 0, 10, 10));
    // Transform 型不重排：全缓存命中
    assert_eq!(ui.layout(), LayoutStat { measured: 0, placed: 0 });
    assert!(ui.damage().is_empty(), "帧末已排空");

    // 终点 now=11000 ≥ start+dur：精确 to=10、完成移除
    let out = frame(&mut ui, 11_000);
    assert!(out.drew);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(10, 0, 10, 10));
    assert!(!ui.anim_active(), "完成项已移除");

    // 结束态再推一帧：零动静（无 damage 不提交）
    let out = frame(&mut ui, 12_000);
    assert!(!out.drew, "动画毕再帧不提交");
    assert!(out.damage.is_empty());
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(10, 0, 10, 10));
}

#[test]
fn step_end_holds_from_until_exact_end() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::OffsetY,
        from: 0,
        to: 10,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::StepEnd,
    })
    .unwrap();

    // 中点：恒持 from=0（不插值）
    frame(&mut ui, 6000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 0, 10, 10));
    assert!(ui.anim_active());
    // 终点帧：跳到精确 to
    frame(&mut ui, 11_000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 10, 10, 10));
    assert!(!ui.anim_active());
}

#[test]
fn width_layout_anim_consumed_by_relayout() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::Width,
        from: 10,
        to: 30,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();

    // 中点：v=20 → props w=Some(20) → 帧内重排消费
    frame(&mut ui, 6000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 0, 20, 10));
    // 终点：v=30
    let out = frame(&mut ui, 11_000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 0, 30, 10));
    // Layout 型 damage：A 脏位沿链上传 → Root 重测重摆（old+new 同界照记
    // ——保守并集），其 (0,0,100,100) 全含 A 旧界 (0,0,20,10) 与新界
    // (0,0,30,10) → 合并后单矩形 = Root 界（确定性钉板）。
    assert_eq!(out.damage.count, 1);
    assert_eq!(out.damage.rects[0], berry_guiproto::Rect { x: 0, y: 0, w: 100, h: 100 });
}

#[test]
fn gap_layout_anim_moves_sibling() {
    let mut ui = Ui::<16>::new(100, 100);
    let root = ui.root();
    let col = ui
        .add(root, ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: berry_ui::layout::CrossAlign::Stretch }) })
        .unwrap();
    let a = ui.add(col, rect_spec(10, 10)).unwrap();
    let b = ui.add(col, rect_spec(10, 10)).unwrap();
    ui.layout();
    ui.drain_damage();
    assert_eq!(ui.bounds(b).unwrap(), berry_ui::damage::RectI::new(0, 10, 10, 10));

    ui.anim_add(Anim {
        node: col,
        prop: AnimProp::Gap,
        from: 0,
        to: 8,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    frame(&mut ui, 11_000);
    // gap=8：B 下移 18；Col 主轴 = 10+8+10 = 28
    assert_eq!(ui.bounds(b).unwrap(), berry_ui::damage::RectI::new(0, 18, 10, 10));
    assert_eq!(ui.bounds(col).unwrap(), berry_ui::damage::RectI::new(0, 0, 100, 28));
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 0, 10, 10));
}

#[test]
fn anim_full_at_sixteen_then_clear() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    for i in 0..berry_ui::ANIM_MAX {
        ui.anim_add(Anim {
            node: a,
            prop: AnimProp::OffsetX,
            from: 0,
            to: 10,
            start_ns: 100_000 + i as u64, // 互异 start 防互相干扰
            dur_ns: 10_000,
            easing: Easing::Linear,
        })
        .unwrap();
    }
    assert!(ui.anim_active());
    // 第 17 条 → AnimFull loud
    assert_eq!(
        ui.anim_add(Anim {
            node: a,
            prop: AnimProp::OffsetX,
            from: 0,
            to: 1,
            start_ns: 1,
            dur_ns: 1,
            easing: Easing::Linear,
        }),
        Err(UiError::AnimFull)
    );

    // anim_clear 全撤：now 过全部 start 亦零动静
    ui.anim_clear();
    assert!(!ui.anim_active());
    let out = frame(&mut ui, 1_000_000);
    assert!(!out.drew, "清空后无动画无脏——不提交");
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 0, 10, 10));
}

#[test]
fn not_started_anim_occupies_frame_without_applying() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::OffsetX,
        from: 0,
        to: 10,
        start_ns: 10_000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    // now=5000 < start：占帧（anim_active 真）但不应用
    let out = frame(&mut ui, 5000);
    assert!(!out.drew, "未起始无动静——不提交");
    assert!(ui.anim_active(), "未起始项占帧（帧循环保持 RUN）");
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 0, 10, 10));
    // 到点照常推进
    frame(&mut ui, 20_000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(10, 0, 10, 10));
    assert!(!ui.anim_active());
}

#[test]
fn remove_node_drops_attached_anims() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::OffsetX,
        from: 0,
        to: 10,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    assert!(ui.anim_active());
    // remove 连带清随行动画（悬空 id 判据 = 代数失配）
    ui.remove(a).unwrap();
    assert!(!ui.anim_active(), "remove 清动画——防 anim_active 卡死");

    // anim_add 不验活（§6 注记）：死 id 可入表，tick 侧不应用但完成移除
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::OffsetX,
        from: 0,
        to: 10,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    assert!(ui.anim_active());
    frame(&mut ui, 11_000);
    assert!(!ui.anim_active(), "死节点动画完成即移除");
}

#[test]
fn remove_subtree_cancels_pending_anim_and_running_spring_immediately() {
    use berry_ui::anim::{SpringPreset, SpringProp};
    use berry_ui::desc::{StackAlign, StackProps};

    let mut ui = Ui::<16>::new(100, 100);
    let root = ui.root();
    let group = ui.add(root, ViewSpec {
        kind: ViewKind::Stack,
        key: 0,
        props: Props::Stack(StackProps { align: StackAlign::Start }),
    }).unwrap();
    let child = ui.add(group, rect_spec(10, 10)).unwrap();
    ui.anim_add(Anim {
        node: child,
        prop: AnimProp::OffsetX,
        from: 0,
        to: 30,
        start_ns: 50_000_000,
        dur_ns: 20_000_000,
        easing: Easing::Linear,
    }).unwrap();
    ui.spring_add(SpringProp::new(child, AnimProp::OffsetY, 0, 80, 0, SpringPreset::Smooth)).unwrap();
    frame(&mut ui, 0);
    frame(&mut ui, 16_000_000);
    assert!(ui.bounds(child).unwrap().y > 0);
    ui.remove(group).unwrap();
    assert!(!ui.anim_active(), "无须等下一帧，动画和弹簧都应当已撤");
    let new = ui.add(root, rect_spec(10, 10)).unwrap();
    assert_ne!(new, child);
    frame(&mut ui, 70_000_000);
    assert_eq!(ui.bounds(new).unwrap(), berry_ui::damage::RectI::new(0, 0, 10, 10));
}


#[test]
fn remove_subtree_reclaims_all_runtime_side_tables() {
    use berry_ui::desc::{InputKind, InputProps};
    let mut ui = Ui::<24>::new(100, 100);
    let root = ui.root();
    let group = ui.add(root, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(berry_ui::desc::StackProps { align: berry_ui::desc::StackAlign::Start }) }).unwrap();
    let child = ui.add(group, ViewSpec {
        kind: ViewKind::Input,
        key: 0,
        props: Props::Input(InputProps { placeholder: berry_ui::TextBuf::new(b"").unwrap(), max_len: 32, input_kind: InputKind::Text }),
    }).unwrap();
    let visual = ui.add(group, rect_spec(20, 20)).unwrap();
    ui.set_a11y(child, berry_ui::ROLE_BUTTON, b"child").unwrap();
    ui.replace_press_map(&[(child, visual)]).unwrap();
    ui.set_focus(Some(child)).unwrap();
    ui.set_input_text(child, b"draft").unwrap();
    ui.anim_add(Anim { node: child, prop: AnimProp::OffsetX, from: 0, to: 10, start_ns: 0, dur_ns: 100_000, easing: Easing::Linear }).unwrap();
    ui.spring_add(berry_ui::anim::SpringProp::new(child, AnimProp::OffsetY, 0, 10, 0, berry_ui::anim::SpringPreset::Smooth)).unwrap();
    assert_eq!(ui.focus(), Some(child));
    assert_eq!(ui.input_text(child), Some(&b"draft"[..]));
    assert!(ui.anim_active());

    ui.remove(group).unwrap();
    assert_eq!(ui.focus(), None);
    assert_eq!(ui.input_text(child), None);
    assert_eq!(ui.a11y_iter().count(), 0);
    assert!(!ui.anim_active());
}

#[test]
fn interaction_state_restore_keeps_live_focus() {
    use berry_ui::desc::{InputKind, InputProps};
    let mut ui = Ui::<12>::new(100, 100);
    let root = ui.root();
    let input = ui.add(root, ViewSpec { kind: ViewKind::Input, key: 0, props: Props::Input(InputProps { placeholder: berry_ui::TextBuf::new(b"").unwrap(), max_len: 16, input_kind: InputKind::Text }) }).unwrap();
    ui.set_focus(Some(input)).unwrap();
    let state = ui.interaction_state();
    ui.set_focus(None).unwrap();
    ui.restore_interaction_state(state);
    assert_eq!(ui.focus(), Some(input));
}

#[test]
fn interaction_state_restore_drops_dead_focus() {
    use berry_ui::desc::{InputKind, InputProps};
    let mut ui = Ui::<12>::new(100, 100);
    let root = ui.root();
    let input = ui.add(root, ViewSpec { kind: ViewKind::Input, key: 0, props: Props::Input(InputProps { placeholder: berry_ui::TextBuf::new(b"").unwrap(), max_len: 16, input_kind: InputKind::Text }) }).unwrap();
    ui.set_focus(Some(input)).unwrap();
    let state = ui.interaction_state();
    ui.remove(input).unwrap();
    ui.restore_interaction_state(state);
    assert_eq!(ui.focus(), None);
}
#[test]
fn interaction_state_drops_reused_slot_side_tables() {
    let mut ui = Ui::<12>::new(100, 100);
    let root = ui.root();
    let old = ui.add(root, rect_spec(10, 10)).unwrap();
    ui.replace_press_map(&[(old, old)]).unwrap();
    ui.anim_add(Anim { node: old, prop: AnimProp::OffsetX, from: 0, to: 8, start_ns: 0, dur_ns: 1000, easing: Easing::Linear }).unwrap();
    let state = ui.interaction_state();
    ui.remove(old).unwrap();
    let _fresh = ui.add(root, rect_spec(10, 10)).unwrap();
    ui.restore_interaction_state(state);
    assert!(!ui.anim_active(), "旧generation动画不得恢复到复用槽");
}

#[test]
fn offset_damage_envelopes_descendant_footprint() {
    // v1 无裁剪：子显式宽可越父分配（Col 十字轴吃满父给、子 explicit w
    // 优先）——动画祖先 Offset 的 damage 必须覆盖子树视觉足迹（子
    // 随祖先挪动；只记动画节点自身界会漏子树尾影）。
    let mut ui = Ui::<16>::new(100, 100);
    let root = ui.root();
    let col = ui
        .add(root, ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: berry_ui::layout::CrossAlign::Stretch }) })
        .unwrap();
    let big = ui.add(col, rect_spec(200, 20)).unwrap();
    ui.layout();
    ui.drain_damage();
    // 前置自检：子确实越出 Col 界（Col 十字轴 = 父分配 100，子 200）
    assert_eq!(ui.bounds(col).unwrap(), berry_ui::damage::RectI::new(0, 0, 100, 20));
    assert_eq!(ui.bounds(big).unwrap(), berry_ui::damage::RectI::new(0, 0, 200, 20));

    ui.anim_add(Anim {
        node: col,
        prop: AnimProp::OffsetX,
        from: 0,
        to: 10,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    // 中点 ox=5：新旧子树包络并 = (0,0,205,20)——含子越界段 [100,205)；
    // 自身界口径只记 (0,0,105,20)。D17 后包络经 viewport(100) clip 折
    // (0,0,100,20)——正确性 wart 修复（越界 damage 折界内残片，与
    // layout/lib 同语义单源；重钉 205→100 = 草案 §11 点名许可项）。
    let out = frame(&mut ui, 6000);
    assert!(out.drew);
    assert_eq!(out.damage.count, 1);
    assert_eq!(out.damage.rects[0], berry_guiproto::Rect { x: 0, y: 0, w: 100, h: 20 });
}

#[test]
fn offset_batch_validates_before_writing_and_collapses_duplicates() {
    let mut ui = Ui::<16>::new(256, 128);
    let root = ui.root();
    let a = ui.add(root, rect_spec(16, 16)).unwrap();
    let stale = ui.add(root, rect_spec(16, 16)).unwrap();
    ui.remove(stale).unwrap();
    let b = ui.add(root, rect_spec(16, 16)).unwrap();
    ui.layout();
    ui.drain_damage();
    ui.invalidate_rect(berry_ui::damage::RectI::new(240, 80, 8, 8));
    let initial = *ui.damage();
    let x = ui.bounds(a).unwrap();
    let y = ui.bounds(b).unwrap();
    assert_eq!(ui.set_offsets(&[(a, 20, 7), (b, 3, 5), (stale, 1, 5)]), Err(UiError::NodeBad));
    assert_eq!(ui.set_offsets(&[(a, 5, 0); 17]), Err(UiError::NodeFull));
    assert_eq!(ui.set_offsets(&[]), Ok(0));
    assert_eq!(ui.set_offsets(&[(a, 80, 0), (a, 0, 0)]), Ok(0));
    assert_eq!(*ui.damage(), initial);
    assert_eq!(ui.bounds(a).unwrap(), x);
    assert_eq!(ui.bounds(b).unwrap(), y);
    ui.drain_damage();
    let mut batch = [(a, 90, 10); 16];
    batch[14] = (b, 7, 6);
    batch[15] = (a, 5, 4);
    assert_eq!(ui.set_offsets(&batch), Ok(2));
    assert_eq!(ui.bounds(a).unwrap().x, x.x + 5);
    assert_eq!(ui.bounds(b).unwrap().y, y.y + 6);
    assert_eq!(ui.layout(), LayoutStat { measured: 0, placed: 0 });
    assert!(ui.damage().envelope().unwrap().w < 90);
    ui.drain_damage();
    assert_eq!(ui.set_offsets(&batch), Ok(0));
    assert!(ui.damage().is_empty());
}

#[test]
fn offset_batch_parent_and_child_use_only_committed_geometry() {
    let mut ui = Ui::<16>::new(400, 200);
    let root = ui.root();
    let parent = ui.add(root, ViewSpec { kind: ViewKind::Col, key: 0,
        props: Props::Col(ColProps { gap: 0, w: Some(20), h: Some(20),
            cross: berry_ui::layout::CrossAlign::Stretch }) }).unwrap();
    let child = ui.add(parent, rect_spec(20, 20)).unwrap();
    ui.layout();
    ui.set_offset(child, 100, 0).unwrap();
    ui.drain_damage();
    let before = ui.bounds(child).unwrap();
    assert_eq!(ui.set_offsets(&[(parent, 100, 0), (child, 0, 0)]), Ok(2));
    assert_eq!(ui.bounds(child).unwrap(), before);
    assert_eq!(ui.damage().envelope().unwrap().w, 120);
}

#[test]
fn offset_batch_ancestor_coverage_matches_per_node_envelope() {
    // 三层嵌套，叶子显式宽溢出中间层；批次含中间层与叶子但不含根。
    // 叶子的包络被中间层覆盖，优化后跳过其单独遍历；最终损伤须与
    // 逐节点 set_offset 的包络完全一致。
    let build = || {
        let mut ui = Ui::<16>::new(400, 200);
        let root = ui.root();
        let mid = ui.add(root, ViewSpec { kind: ViewKind::Col, key: 0,
            props: Props::Col(ColProps { gap: 0, w: Some(20), h: Some(20),
                cross: berry_ui::layout::CrossAlign::Stretch }) }).unwrap();
        let leaf = ui.add(mid, rect_spec(200, 10)).unwrap();
        ui.layout();
        ui.drain_damage();
        (ui, mid, leaf)
    };
    // 参考：逐节点版本，先 mid 后 leaf。
    let (mut a, mid_a, leaf_a) = build();
    a.set_offset(mid_a, 30, 5).unwrap();
    a.set_offset(leaf_a, 30, 5).unwrap();
    let expected = *a.damage();
    // 批量版本：mid 与 leaf 同批。
    let (mut b, mid_b, leaf_b) = build();
    assert_eq!(b.set_offsets(&[(mid_b, 30, 5), (leaf_b, 30, 5)]), Ok(2));
    assert_eq!(b.bounds(leaf_b).unwrap(), a.bounds(leaf_a).unwrap());
    assert_eq!(b.damage().envelope(), expected.envelope());
    assert_eq!(b.damage().count, expected.count);
    // 只有叶子在批次里（中间层未动）时，叶子的包络必须单独提交。
    let (mut c, _, leaf_c) = build();
    assert_eq!(c.set_offsets(&[(leaf_c, 30, 5)]), Ok(1));
    assert!(c.damage().envelope().unwrap().w >= 200);
}

#[test]
fn offset_batch_ancestor_coverage_only_counts_changed_ancestors() {
    // 祖先在批次里但偏移未变（被 changed 排除）时，后代不得被标记为 covered：
    // 祖先没动，它的包络不会进入损伤集，后代必须单独提交。
    let mut ui = Ui::<16>::new(400, 200);
    let root = ui.root();
    let mid = ui.add(root, ViewSpec { kind: ViewKind::Col, key: 0,
        props: Props::Col(ColProps { gap: 0, w: Some(20), h: Some(20),
            cross: berry_ui::layout::CrossAlign::Stretch }) }).unwrap();
    let leaf = ui.add(mid, rect_spec(200, 10)).unwrap();
    ui.layout();
    ui.drain_damage();
    // mid 的偏移写成 (0,0)——与当前相同，不进 changed；leaf 真动。
    assert_eq!(ui.set_offsets(&[(mid, 0, 0), (leaf, 30, 5)]), Ok(1));
    let w = ui.damage().envelope().unwrap().w;
    assert!(w >= 200, "unchanged ancestor must not swallow leaf damage: w={w}");
}

#[test]
fn offset_batch_root_ancestor_covers_all_descendants() {
    // 根在批次里时，任何后代都被根的包络覆盖；损伤只提交根一次。
    let mut ui = Ui::<16>::new(400, 200);
    let root = ui.root();
    let a = ui.add(root, rect_spec(50, 50)).unwrap();
    let b = ui.add(root, rect_spec(50, 50)).unwrap();
    ui.layout();
    ui.drain_damage();
    assert_eq!(ui.set_offsets(&[(root, 0, 0), (a, 10, 10), (b, 20, 20)]), Ok(2));
    // 根偏移未变(0,0)→不在 changed；a、b 各自提交，无覆盖。
    // a、b 移动后的包络可能相交被 try_merge 并成一个，count 不是提交次数；
    // adds 记录 pre-merge 入集尝试，才是"提交了几次"。
    let d = *ui.damage();
    assert_eq!(d.adds, 2, "two independent subtrees must each submit damage");
    let env = d.envelope().unwrap();
    assert!(env.w >= 60 && env.h >= 60, "envelope must cover both moved subtrees");
    ui.drain_damage();
    // 根真动、a、b 也动：三者都进 changed，但 a、b 被根覆盖，损伤只记根一次。
    assert_eq!(ui.set_offsets(&[(root, 5, 5), (a, 15, 15), (b, 25, 25)]), Ok(3));
    assert_eq!(ui.damage().adds, 1, "root envelope must absorb both descendants");
}

#[test]
fn set_offset_transform_path_clipped_subtree_envelope() {
    // GUI-6 D31：Ui::set_offset = anim Transform 同路径——直写 ox/oy 不
    // 重排 + 新旧**子树包络** damage；D17：包络经 viewport clip 收口
    //（与 anim damage_add 同语义单源——本测即两收敛点的公共钉板）。
    let mut ui = Ui::<16>::new(100, 100);
    let root = ui.root();
    let col = ui
        .add(root, ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: berry_ui::layout::CrossAlign::Stretch }) })
        .unwrap();
    let big = ui.add(col, rect_spec(200, 20)).unwrap();
    ui.layout();
    ui.drain_damage();

    ui.set_offset(col, 5, 0).unwrap();
    assert_eq!(
        ui.bounds(big).unwrap(),
        berry_ui::damage::RectI::new(5, 0, 200, 20),
        "子树随 offset 走（视觉链含 ox）"
    );
    let d = ui.drain_damage();
    assert_eq!(d.count, 1);
    assert_eq!(
        d.rects[0],
        berry_guiproto::Rect { x: 0, y: 0, w: 100, h: 20 },
        "新旧子树包络 (0,0,205,20) 经 viewport(100) clip 折宽 100（D17）"
    );
    // Transform 路不重排：全缓存命中
    assert_eq!(ui.layout(), LayoutStat { measured: 0, placed: 0 });
    // 悬空 id loud
    ui.remove(col).unwrap();
    assert_eq!(ui.set_offset(col, 0, 0), Err(UiError::NodeBad));
}

#[test]
fn prop_kind_mismatch_no_op_but_completes() {
    // Gap 动画挂在 Rect 节点（prop-kind 不匹配）→ 视觉 no-op（零
    // damage 不提交），但完成项照移除——不卡帧循环（anim_active 卡真
    // = RUN 永不落 Settle/Idle 的反卡死面）
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::Gap,
        from: 0,
        to: 8,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    assert!(ui.anim_active());
    let out = frame(&mut ui, 6000);
    assert!(!out.drew, "no-op 无 damage——不提交");
    assert!(ui.anim_active(), "未完成仍占帧");
    let out2 = frame(&mut ui, 11_000);
    assert!(!out2.drew);
    assert!(!ui.anim_active(), "完成即移除——prop 不匹配不卡死");
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(0, 0, 10, 10));
}

/// GUI-6 D13 钉板（§11 项 10）：QuadOut/CubicOut Q16.16 定点值级——
/// t=0.5 → eased 0.75/0.875（49152/57344 → v=750/875 精确整值）；
/// t=0.25 → eased 0.4375/0.578125 → v=437/578（i128 整除向下取整，
/// 无浮点舍入漂移）；终点帧精确 `to`（完成分支同既有语义——本测
/// from=0/to=1000 走同一 [interp] 单源）。
#[test]
fn quad_cubic_out_fixed_point_pins() {
    for (easing, mid, quarter) in
        [(Easing::QuadOut, 750i32, 437i32), (Easing::CubicOut, 875, 578)]
    {
        let mut ui = Ui::<16>::new(100, 100);
        let a = settled(&mut ui);
        ui.anim_add(Anim {
            node: a,
            prop: AnimProp::OffsetX,
            from: 0,
            to: 1000,
            start_ns: 1000,
            dur_ns: 10_000,
            easing,
        })
        .unwrap();
        // 四分之一 now=3500（elapsed 2500 → t = 2500<<16/10000 = 16384
        // 精确 0.25；inv = 49152）
        frame(&mut ui, 3500);
        assert_eq!(
            ui.bounds(a).unwrap(),
            berry_ui::damage::RectI::new(quarter, 0, 10, 10),
            "{easing:?} t=0.25"
        );
        // 中点 now=6000（t=32768 精确 0.5 → eased 49152/57344 → v 整值）
        frame(&mut ui, 6000);
        assert_eq!(
            ui.bounds(a).unwrap(),
            berry_ui::damage::RectI::new(mid, 0, 10, 10),
            "{easing:?} t=0.5"
        );
        // 终点帧：精确 to（完成分支钉板）
        frame(&mut ui, 11_000);
        assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(1000, 0, 10, 10));
        assert!(!ui.anim_active());
    }
}

#[test]
fn anim_replace_drops_same_node_prop_tween_but_keeps_others() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    let anim = |prop: AnimProp, from: i32, to: i32| Anim {
        node: a,
        prop,
        from,
        to,
        start_ns: 1000,
        dur_ns: 10_000,
        easing: Easing::Linear,
    };
    ui.anim_add(anim(AnimProp::OffsetX, 0, 10)).unwrap();
    ui.anim_add(anim(AnimProp::OffsetY, 0, 10)).unwrap(); // 另一属性：不被替换
    ui.anim_replace(anim(AnimProp::OffsetX, 4, 20)).unwrap(); // 同属性：顶掉 0→10
    // 中点 now=6000：只有新 OffsetX 在跑 → ox = 4 + 16/2 = 12（anim_add 共存契约会按槽序覆盖）；
    // OffsetY 仍在 → oy = 5。
    frame(&mut ui, 6000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(12, 5, 10, 10));
}

#[test]
fn anim_add_from_current_starts_at_present_value_without_jump() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::OffsetX,
        from: 0,
        to: 10,
        start_ns: 0,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    frame(&mut ui, 5000); // 呈现值 5
    // 改目标到 30：from 被改为呈现值 5（调用方给的 -100 被忽略），从 now 起跑无跳变。
    let retargeted = ui
        .anim_add_from_current(
            Anim {
                node: a,
                prop: AnimProp::OffsetX,
                from: -100,
                to: 30,
                start_ns: 5000,
                dur_ns: 1000,
                easing: Easing::Linear,
            },
            5000,
        )
        .unwrap();
    assert!(retargeted, "有旧补间 → 应从呈现值起跑");
    frame(&mut ui, 5000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(5, 0, 10, 10), "起点帧无跳变");
    frame(&mut ui, 6000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(30, 0, 10, 10), "终点 30");
    // 没有旧补间：等同 anim_add，返回 false，from 按调用方。
    let fresh = ui
        .anim_add_from_current(
            Anim {
                node: a,
                prop: AnimProp::OffsetX,
                from: 0,
                to: 7,
                start_ns: 7000,
                dur_ns: 1000,
                easing: Easing::Linear,
            },
            6500,
        )
        .unwrap();
    assert!(!fresh);
    frame(&mut ui, 8000);
    assert_eq!(ui.bounds(a).unwrap(), berry_ui::damage::RectI::new(7, 0, 10, 10));
}

fn spring(node: berry_ui::NodeId, prop: AnimProp, from: i32, target: i32) -> berry_ui::anim::SpringProp {
    berry_ui::anim::SpringProp::new(node, prop, from, target, 0, berry_ui::anim::SpringPreset::Smooth)
}

#[test]
fn spring_replace_drops_same_key_and_keeps_others() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.spring_add(spring(a, AnimProp::OffsetX, 0, 20)).unwrap();
    ui.spring_add(spring(a, AnimProp::OffsetY, 0, 30)).unwrap();
    ui.spring_replace(spring(a, AnimProp::OffsetX, 0, -10)).unwrap();
    assert_eq!(ui.motion_counts(), (0, 2), "同键只剩一条 + 另属性一条 = 2 条弹簧");
    // 跑到静止：OffsetX 终值 -10（新目标）、OffsetY 终值 30（未被误删）。
    for now in [50_000_000u64, 400_000_000, 2_000_000_000] {
        frame(&mut ui, now);
    }
    let b = ui.bounds(a).unwrap();
    assert!((b.x + 10).abs() <= 1 && (b.y - 30).abs() <= 1, "替换后新目标生效、另属性保留：{:?}", (b.x, b.y));
}

#[test]
fn spring_retarget_keeps_position_and_velocity_in_place() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    ui.spring_add(spring(a, AnimProp::OffsetX, 0, 100)).unwrap();
    // 让弹簧先跑一段：首帧只是起点（dt=0），第二帧起有位移与速度。
    frame(&mut ui, 30_000_000);
    frame(&mut ui, 90_000_000);
    let before = ui.bounds(a).unwrap().x;
    assert!(before > 0 && before < 100, "中途位置 0..100，实得 {before}");
    assert!(!ui.spring_retarget(a, AnimProp::OffsetY, 5), "无此键 → false");
    assert!(ui.spring_retarget(a, AnimProp::OffsetX, 100), "同目标也命中（retarget 自身 no-op）");
    assert!(ui.spring_retarget(a, AnimProp::OffsetX, -40), "改目标命中");
    assert_eq!(ui.motion_counts().1, 1, "不占新槽");
    // 改目标后从当前位置附近继续（不跳回 from=0，也不跳到 -40）。
    frame(&mut ui, 90_000_001);
    frame(&mut ui, 150_000_000);
    let after = ui.bounds(a).unwrap().x;
    assert!(after <= before + 12 && after > before - 40, "保留位置/速度的连续性：{before} → {after}");
    // 最终收敛到新目标 -40（弹簧静止阈值 ±1px）。
    for now in [400_000_000u64, 1_500_000_000, 4_000_000_000] {
        frame(&mut ui, now);
    }
    let end = ui.bounds(a).unwrap().x;
    assert!((end + 40).abs() <= 1, "收敛到 -40，实得 {end}");
}

#[test]
fn paint_offset_reads_anim_value_and_cancel_motion_of_stops_it() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    assert_eq!(ui.paint_offset(a).unwrap(), (0, 0));
    ui.anim_add(Anim {
        node: a,
        prop: AnimProp::OffsetX,
        from: 0,
        to: 10,
        start_ns: 0,
        dur_ns: 10_000,
        easing: Easing::Linear,
    })
    .unwrap();
    ui.spring_add(spring(a, AnimProp::OffsetY, 0, 50)).unwrap();
    frame(&mut ui, 5000);
    assert_eq!(ui.paint_offset(a).unwrap().0, 5, "读到补间此刻的值");
    // 取消 X：补间移除、值停在 5；Y 弹簧不受影响。
    assert_eq!(ui.cancel_motion_of(a, AnimProp::OffsetX), 1);
    assert_eq!(ui.motion_counts(), (0, 1));
    frame(&mut ui, 9000);
    assert_eq!(ui.paint_offset(a).unwrap().0, 5, "取消后不再推进");
    assert_eq!(ui.cancel_motion_of(a, AnimProp::OffsetY), 1, "弹簧同键也能取消");
    assert_eq!(ui.motion_counts(), (0, 0));
}

#[test]
fn opacity_tween_writes_side_table_with_damage_and_clears_at_255() {
    let mut ui = Ui::<16>::new(100, 100);
    let a = settled(&mut ui);
    assert_eq!(ui.opacity(a), 255);
    let anim = |from: i32, to: i32, start_ns: u64| Anim {
        node: a,
        prop: AnimProp::Opacity,
        from,
        to,
        start_ns,
        dur_ns: 1000,
        easing: Easing::Linear,
    };
    ui.anim_add(anim(255, 0, 0)).unwrap();
    let out = frame(&mut ui, 500);
    assert!(out.drew && out.damage.count >= 1, "透明度变化伤及子树");
    assert_eq!(ui.opacity(a), 128, "中点 ≈ 128（255 → 0 线性）");
    frame(&mut ui, 1000);
    assert_eq!(ui.opacity(a), 0, "终点 0");
    assert_eq!(ui.motion_counts(), (0, 0), "完成移除");
    // 回 255：与 set_opacity 同语义——条目移除，等价完全不透明。
    ui.anim_add(anim(0, 255, 2000)).unwrap();
    frame(&mut ui, 3000);
    assert_eq!(ui.opacity(a), 255);
    // 同键替换不叠两条（anim_replace）。
    ui.anim_replace(anim(255, 10, 4000)).unwrap();
    ui.anim_replace(anim(10, 200, 4000)).unwrap();
    assert_eq!(ui.motion_counts().0, 1);
    frame(&mut ui, 4500);
    assert_eq!(ui.opacity(a), 105, "第二条生效：10 → 200 中点");
}
