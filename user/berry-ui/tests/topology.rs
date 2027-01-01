//! G3 刀 2a：`DisplayTopology`——角度 → 形态、铰链带插值、每面板特征、命中面板。
//! 规格：`docs/异形屏铰链与多面板设计草案-v0.1.md` §2.2。
use berry_guiproto::{Hinge, HINGE_NONE};
use berry_ui::damage::RectI;
use berry_ui::desc::Insets;
use berry_gfx::cmd::{Color, CommandEncoder};
use berry_ui::desc::{Props, RectProps, StackAlign, StackProps, ViewKind, ViewSpec};
use berry_ui::UiError;
use berry_ui::sdk::{Density, DisplayArea, DisplayFeature, DisplayTopology, FoldState, PanePreference, Panel};

fn panel(y: i32, h: i32) -> Panel {
    Panel { rect: RectI::new(0, y, 1088, h), density: Density::TWO, insets: Insets::ZERO }
}

#[test]
fn wm_band_and_cutouts_use_one_physical_coordinate_system() {
    let mut ui = berry_ui::UiMain::new(1200, 880);
    let ins = |angle_deg| Insets {
        left: 64, right: 30, top: 8, bottom: 20,
        hinge: Some(Hinge { x: 600, y: 0, w: 20, h: 0, angle_deg }),
    };
    ui.set_insets(ins(90));
    assert_eq!(ui.display_rect(), RectI::new(620, 8, 550, 852));
    let mut blocks = [DisplayFeature::Cutout(RectI::new(0, 0, 100, 880)); DisplayArea::MAX_FEATURES];
    blocks[0] = DisplayFeature::Hinge(RectI::new(600, 0, 20, 880));
    ui.set_display_area(DisplayArea::new(&blocks, PanePreference::At { x: 400, y: 200 }).unwrap());
    assert_eq!(ui.display_rect(), RectI::new(100, 8, 500, 852));
    ui.layout();
    let _ = ui.drain_damage();
    ui.set_insets(ins(91));
    assert_eq!(ui.insets().hinge, ins(91).hinge);
    assert!(ui.drain_damage().is_empty(), "同分区变角不能制造全屏脏帧");
    ui.set_insets(ins(0));
    assert!(ui.display_rect().is_empty());
    ui.set_display_area(DisplayArea::default());
    ui.set_insets(ins(180));
    assert_eq!(ui.display_rect(), RectI::new(64, 8, 1106, 852));
    ui.set_insets(Insets { hinge: Some(Hinge { x: 0, y: 300, w: 0, h: 20, angle_deg: 90 }), ..Insets::ZERO });
    assert_eq!(ui.display_rect(), RectI::new(0, 320, 1200, 560));
}

fn folded(angle: u16) -> DisplayTopology {
    // 面板 a: 0..1800，带: 1800..（按角度），面板 b: 1800+带..3600+带
    let t = DisplayTopology::folded(panel(0, 1800), panel(1800, 1800), Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: angle });
    t
}

#[test]
fn single_panel_is_always_open() {
    let t = DisplayTopology::single(RectI::new(0, 0, 1080, 1920), Density::TWO, Insets::ZERO);
    assert_eq!(t.fold_state(), FoldState::Open);
    assert_eq!(t.hinge_band(), RectI::new(0, 0, 0, 0), "无铰链带空");
    assert_eq!(t.active_panels(), 1);
    assert_eq!(t.panel_at(10, 10), Some(0));
    assert_eq!(t.panel_at(-1, 10), None, "屏外");
    let (f, n) = t.features_for(0);
    assert_eq!(n, 0, "无 cutout 无带");
    let _ = f;
}

#[test]
fn angle_maps_to_three_states_with_thresholds() {
    // 0 = 合上、180 = 展开（Linux input / Android 口径；与 berry_guiproto::fold_posture 同 15/165）。
    assert_eq!(folded(0).fold_state(), FoldState::Closed, "[0,15] 全合");
    assert_eq!(folded(15).fold_state(), FoldState::Closed, "15 含");
    assert_eq!(folded(16).fold_state(), FoldState::Half, "(15,165) 半折");
    assert_eq!(folded(90).fold_state(), FoldState::Half);
    assert_eq!(folded(164).fold_state(), FoldState::Half);
    assert_eq!(folded(165).fold_state(), FoldState::Open, "[165,180] 全开——165 含");
    assert_eq!(folded(180).fold_state(), FoldState::Open);
    assert_eq!(folded(200).fold_state(), FoldState::Open, "畸形 >180 容错为展开");
}

#[test]
fn hinge_band_interpolates_by_angle_in_half_state() {
    // 16° → 半折最厚：a 高 × (165−16)/150 = 1788（15 及以下进 Closed）
    let b16 = folded(16).hinge_band();
    assert_eq!(b16, RectI::new(0, 1800, 1088, 1788), "16° 带最厚 ≈ a 高 × 149/150");
    // 90° → 线性中点 (165−90)/150 = 0.5
    let b90 = folded(90).hinge_band();
    assert_eq!(b90, RectI::new(0, 1800, 1088, 900), "90° 带高 = a 高 × 0.5");
    // 10° → Closed，带 = 面板 b 整块
    let b10 = folded(10).hinge_band();
    assert_eq!(b10, RectI::new(0, 1800, 1088, 1800), "Closed 带 = 面板 b");
    // 180° → Open，带空
    assert_eq!(folded(180).hinge_band(), RectI::new(0, 0, 0, 0));
    // 宿主给了 h → 尊重
    let host = DisplayTopology::folded(
        panel(0, 1800),
        panel(1800, 1800),
        Hinge { x: 0, y: 1800, w: 1088, h: 40, angle_deg: 90 },
    );
    assert_eq!(host.hinge_band(), RectI::new(0, 1800, 1088, 40), "h != 0 用宿主值");
}

#[test]
fn active_panels_drops_b_when_closed() {
    assert_eq!(folded(180).active_panels(), 2, "Open 两块都布局");
    assert_eq!(folded(90).active_panels(), 2, "Half 两块都布局");
    assert_eq!(folded(0).active_panels(), 1, "Closed 只布局 a");
}

#[test]
fn features_per_panel_in_half_state() {
    let mut b = panel(1800, 1800);
    b.insets.right = 40;
    let t = DisplayTopology::folded(panel(0, 1800), b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 });
    // 面板 a 的 rect 止于带上沿（0..1800）——带不与它相交，不推 Hinge；无 cutout → 0 个
    let (fa, na) = t.features_for(0);
    assert_eq!(na, 0, "带在 a 边界外不推");
    let _ = fa;
    // 面板 b 的 rect 1800..3600 覆盖带 1800..2700——推 Hinge + 右 cutout
    let (fb, nb) = t.features_for(1);
    assert_eq!(nb, 2);
    assert_eq!(fb[0], DisplayFeature::Hinge(RectI::new(0, 1800, 1088, 900)));
    assert_eq!(fb[1], DisplayFeature::Cutout(RectI::new(1048, 1800, 40, 1800)));
    // 一块整屏（0..3600）上带在中间——select 切成两半取大
    let whole = DisplayTopology::folded(
        Panel { rect: RectI::new(0, 0, 1088, 3600), ..panel(0, 3600) },
        panel(1800, 1800),
        Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 },
    );
    let (f0, n0) = whole.features_for(0);
    assert_eq!(n0, 1, "整屏与带相交推 Hinge");
    let area = DisplayArea::new(&f0[..n0], PanePreference::Largest).unwrap();
    let sel = area.select(1088, 3600, Insets::ZERO);
    assert_eq!(sel.h, 1800, "整屏在带以上选到 1800 高");
    assert_eq!(sel.y, 0);
    // Closed（0° = 合上）时面板 b 不布局——特征空
    let closed = DisplayTopology::folded(panel(0, 1800), b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 0 });
    assert_eq!(closed.features_for(1).1, 0);
}

#[test]
fn panel_at_routes_around_hinge() {
    let t = folded(90); // 带 1800..2700
    assert_eq!(t.panel_at(500, 100), Some(0), "面板 a");
    assert_eq!(t.panel_at(500, 2000), None, "带内不路由");
    assert_eq!(t.panel_at(500, 2699), None, "带内上沿");
    assert_eq!(t.panel_at(500, 2700), Some(1), "带是半开区间 [1800,2700)——2700 出带落 b.rect（刀 2a 的 b.rect 由场景给；真实布局 b.y = 带底，刀 2b）");
    // Closed：带 = b 整块，b 不可点
    let c = folded(0);
    assert_eq!(c.panel_at(500, 100), Some(0));
    assert_eq!(c.panel_at(500, 2000), None, "Closed 时 b 区不路由");
    // Open：带空，两块都可点
    let o = folded(180);
    assert_eq!(o.panel_at(500, 100), Some(0));
    assert_eq!(o.panel_at(500, 2000), Some(1));
}

#[test]
fn topology_wire_hinge_h_zero_round_trips_through_insets() {
    // 刀 1 wire：h 不传（解析侧 h=0）——topology 从角度算 h
    let wm = berry_guiproto::WmInsets {
        hinge: Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 },
        ..berry_guiproto::WM_INSETS_ZERO
    };
    let ins = Insets::from(wm);
    let Some(hg) = ins.hinge else { panic!("铰链应透传") };
    assert_eq!(hg.h, 0, "wire 不传 h");
    let t = DisplayTopology::folded(panel(0, 1800), panel(1800, 1800), hg);
    assert_eq!(t.hinge_band().h, 900, "角度 90 → 插值 900");
    assert_ne!(hg, HINGE_NONE);
}

// ── G3 刀 2b-1：set_topology glue——布局引擎零改动，带经 effective_insets 折成 inset ──

#[test]
fn set_topology_half_fold_keeps_root_children_above_hinge() {
    // 合成坐标 1088×3600：面板 a 0..1800、带 1800..2700（90°）、面板 b 2700..4500（场景里给 1800 高）
    let mut ui = berry_ui::sdk::Ui::<16>::new(1088, 3600);
    let mut b = panel(1800, 1800);
    b.rect = RectI::new(0, 2700, 1088, 1800);
    let topo = DisplayTopology::folded(panel(0, 1800), b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 });
    ui.set_topology(&topo);
    // 有效 insets：带折成 bottom = 3600 − 1800 = 1800（选带上块——1800 高 vs 带下 900 高）
    let ins = ui.insets();
    assert_eq!(ins.bottom, 1800, "带折成 bottom inset——a 的可用区止于带上沿");
    assert_eq!(ins.top, 0);
    let dr = ui.display_rect();
    assert_eq!(dr.y, 0);
    assert_eq!(dr.h, 1800, "可用区 = 面板 a");
    // 建一个填满可用区的根子——它不压带
    let root = ui.root();
    let bg = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Rect,
                key: 1,
                props: Props::Rect(RectProps { w: None, h: None, radius: 0, bg: Color { r: 1, g: 2, b: 3 } }),
            },
        )
        .unwrap();
    ui.layout();
    let r = ui.bounds(bg).unwrap();
    assert_eq!(r.y, 0);
    assert_eq!(r.h, 1800, "根子铺到带上沿，不压带");
    assert!(r.y + r.h <= 1800, "底 ≤ 带顶");
}

#[test]
fn set_topology_open_and_closed_degrade_to_single_panel() {
    // Open（180° = 展开）：带空——整屏归 a；a 的 rect 若就是整屏则 insets 全零
    let mut ui = berry_ui::sdk::Ui::<16>::new(1088, 1920);
    let topo = DisplayTopology::folded(
        panel(0, 1920),
        panel(1920, 0),
        Hinge { x: 0, y: 1920, w: 1088, h: 0, angle_deg: 180 },
    );
    ui.set_topology(&topo);
    assert!(ui.insets().is_zero(), "Open 无带无 cutout = 零 inset");
    assert_eq!(ui.display_rect().h, 1920);
    // Closed（0°）：带 = 面板 b 整块（y ≥ 屏高，在屏外）——对 a 不相交
    let mut ui2 = berry_ui::sdk::Ui::<16>::new(1088, 1920);
    let topo2 = DisplayTopology::folded(panel(0, 1920), panel(1920, 0), Hinge { x: 0, y: 1920, w: 1088, h: 0, angle_deg: 0 });
    ui2.set_topology(&topo2);
    assert!(ui2.insets().is_zero(), "Closed 带在屏外——a 整屏可用");
    // single()
    let mut ui3 = berry_ui::sdk::Ui::<16>::new(1088, 1920);
    ui3.set_topology(&DisplayTopology::single(RectI::new(0, 0, 1088, 1920), Density::TWO, Insets::ZERO));
    assert!(ui3.insets().is_zero());
}

#[test]
fn set_topology_panel_insets_merge_with_system_by_max() {
    let mut ui = berry_ui::sdk::Ui::<16>::new(1088, 1920);
    // 系统栏先装：status 100
    ui.set_insets(Insets { top: 100, right: 0, bottom: 0, left: 0, hinge: None });
    let mut a = panel(0, 1920);
    a.insets.right = 40; // 面板自己的 cutout
    let topo = DisplayTopology::single(RectI::new(0, 0, 1088, 1920), Density::TWO, a.insets);
    ui.set_topology(&topo);
    let ins = ui.insets();
    assert_eq!(ins.top, 100, "系统栏 top 保留（max(100, 0)）");
    assert_eq!(ins.right, 40, "面板 cutout right 并入");
}

// ── G3 刀 2b-2：set_topology_dual——一棵树两个面板容器，不是双 root ─────────────

fn fill_rect(key: u64, h: u32, c: u8) -> ViewSpec {
    ViewSpec { kind: ViewKind::Rect, key, props: Props::Rect(RectProps { w: None, h: Some(h), radius: 0, bg: Color { r: c, g: c, b: c } }) }
}

#[test]
fn dual_panels_stack_vertically_with_hinge_spacer_between() {
    // 整屏 1088×3600：a 1800 + 带 900（90°）+ b 900
    let mut ui = berry_ui::sdk::Ui::<16>::new(1088, 3600);
    let b = Panel { rect: RectI::new(0, 2700, 1088, 900), density: Density::TWO, insets: Insets::ZERO };
    let topo = DisplayTopology::folded(panel(0, 1800), b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 });
    let [pa, pb] = ui.set_topology_dual(&topo).unwrap();
    // 各放一个定高占位——面板容器的高由内容决定
    let fa = ui.add(pa, fill_rect(1, 1800, 0x11)).unwrap();
    let fb = ui.add(pb, fill_rect(2, 900, 0x22)).unwrap();
    ui.layout();
    let ra = ui.bounds(fa).unwrap();
    let rb = ui.bounds(fb).unwrap();
    assert_eq!((ra.y, ra.h), (0, 1800), "面板 a 内容：0..1800");
    assert_eq!((rb.y, rb.h), (2700, 900), "面板 b 内容：2700..3600——带 1800..2700 是 spacer");
    // 带内命中 spacer（物理铰链——它是个 Rect），不是面板内容
    let in_band = ui.node_at(500, 2000);
    assert!(in_band.is_some(), "带内命中 spacer 本身");
    assert_ne!(in_band, Some(fa));
    assert_ne!(in_band, Some(fb));
    assert_eq!(ui.node_at(500, 500), Some(fa), "面板 a 内命中 a 的内容");
    assert_eq!(ui.node_at(500, 3000), Some(fb), "面板 b 内命中 b 的内容");
}

#[test]
fn dual_panels_reject_single_panel_topology() {
    let mut ui = berry_ui::sdk::Ui::<16>::new(1088, 1920);
    let single = DisplayTopology::single(RectI::new(0, 0, 1088, 1920), Density::TWO, Insets::ZERO);
    assert!(ui.set_topology_dual(&single).is_err(), "单面板拓扑没有面板 b——拒");
}

#[test]
fn hinge_sink_pushes_panel_b_as_band_grows() {
    // 初始 15°（Closed 边界）→ 带高 a_h；tween 到 90° → 带高 900——b 被推下去
    let mut ui = berry_ui::sdk::Ui::<16>::new(1088, 3600);
    let b = Panel { rect: RectI::new(0, 1800, 1088, 1800), density: Density::TWO, insets: Insets::ZERO };
    let topo = DisplayTopology::folded(panel(0, 1800), b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 15 });
    // 15° 是 Closed——hinge_band 返面板 b 整块 1800 高——不行。用 164°（Half 最薄）
    let topo = DisplayTopology::folded(panel(0, 1800), b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 164 });
    let [pa, pb] = ui.set_topology_dual(&topo).unwrap();
    let fa = ui.add(pa, fill_rect(1, 1800, 0x11)).unwrap();
    let fb = ui.add(pb, fill_rect(2, 900, 0x22)).unwrap();
    ui.layout();
    let rb0 = ui.bounds(fb).unwrap();
    let spacer_h = topo.hinge_band().h; // 12（1800×1/150）
    assert_eq!(rb0.y, 1800 + spacer_h as i32, "初始：b 紧贴带底");
    let _ = fa;
    // HingeSink：149° → 90°，100ms；半程 120° → 带高 450；推 b 的 oy = 450 − 15
    let sink: &'static mut dyn berry_ui::motion::MotionSink =
        Box::leak(Box::new(berry_ui::motion::HingeSink::new(pb, 1800, 149, 90, 0, 100_000_000).with_base_h(spacer_h)));
    ui.register_motion(sink).unwrap();
    let _ = ui.render_frame(50_000_000, &mut [], &mut CommandEncoder::new());
    let h_mid = berry_ui::motion::HingeSink::band_h_for(120, 1800);
    let rb1 = ui.bounds(fb).unwrap();
    assert_eq!(rb1.y, rb0.y + (h_mid - spacer_h as i32), "半程：b 下推 (带高 120° − 初始带高) = {}", h_mid - spacer_h as i32);
    let _ = ui.render_frame(100_000_000, &mut [], &mut CommandEncoder::new());
    let rb2 = ui.bounds(fb).unwrap();
    assert_eq!(rb2.y, rb0.y + (900 - spacer_h as i32), "终点：带高 900");
    assert!(!ui.anim_active());
    let open = berry_ui::motion::HingeSink::new(pb, 1800, 90, 180, 100_000_000, 100_000_000).with_base_h(spacer_h);
    ui.register_motion(Box::leak(Box::new(open))).unwrap();
    let _ = ui.render_frame(200_000_000, &mut [], &mut CommandEncoder::new());
    assert_eq!(ui.bounds(fb).unwrap().y, 1800, "展开后负偏移必须抵消初始 spacer");
    assert!(!ui.anim_active());
}

// ── G3 刀 3：reparent——跨屏拖拽的底：换容器不换身份 ───────────────────────────

#[test]
fn reparent_moves_subtree_between_panels_keeping_identity() {
    let mut ui = berry_ui::sdk::Ui::<16>::new(1088, 3600);
    let b = Panel { rect: RectI::new(0, 2700, 1088, 900), density: Density::TWO, insets: Insets::ZERO };
    let topo = DisplayTopology::folded(panel(0, 1800), b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 });
    let [pa, pb] = ui.set_topology_dual(&topo).unwrap();
    let fa = ui.add(pa, fill_rect(1, 1800, 0x11)).unwrap();
    let fb = ui.add(pb, fill_rect(2, 900, 0x22)).unwrap();
    // 一个"窗口"在 a 里
    let win = ui.add(pa, fill_rect(3, 200, 0x33)).unwrap();
    ui.layout();
    let r0 = ui.bounds(win).unwrap();
    // pa 是 Stack——子节点叠放，win 从 a 区顶起
    assert_eq!(r0.y, 0, "窗口在 a 区顶（Stack 叠放）");
    // 拖到 b
    ui.reparent(win, pb).unwrap();
    assert!(ui.damage().iter().count() > 0, "reparent 标了 damage");
    ui.layout();
    let r1 = ui.bounds(win).unwrap();
    assert!(r1.y >= 2700, "窗口跳到 b 区（≥ 带底 2700）：y={}", r1.y);
    assert_eq!(ui.node_at(500, r1.y as u32 + 5), Some(win), "新位置命中同一 NodeId");
    // 身份不变：gen/key 没动（bounds 能查、hit 能中就是证据）
    assert_eq!(ui.kind_of(win), ui.kind_of(fa));
    let _ = fb;
}

#[test]
fn reparent_rejects_root_self_and_cycle() {
    let mut ui = berry_ui::sdk::Ui::<16>::new(400, 800);
    let root = ui.root();
    let a = ui.add(root, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) }).unwrap();
    let b = ui.add(root, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) }).unwrap();
    let c = ui.add(a, fill_rect(1, 10, 0)).unwrap();
    assert!(matches!(ui.reparent(root, a), Err(UiError::BadParent)), "root 不可 reparent");
    assert!(matches!(ui.reparent(a, a), Err(UiError::BadParent)), "自己当自己的父");
    assert!(matches!(ui.reparent(a, c), Err(UiError::BadParent)), "c 是 a 的子——成环拒");
    // 同父幂等 OK（移到尾部）
    let c2 = ui.add(a, fill_rect(2, 10, 0)).unwrap();
    ui.layout();
    ui.drain_damage();
    ui.reparent(c, a).unwrap();
    ui.layout();
    // 同父幂等 OK：c 仍在 a 的子链（bounds 可查）、damage 标了（旧位 + 新位都是 a）。
    // Z 序（尾部 = 最上）由 `hit_walk` 的倒序遍历保证——这里不验命中：Stack 子叠放的
    // 命中行为是 hit 模块的事，与 reparent 无关（pre-reparent 叠放命中也是返容器）。
    assert!(ui.bounds(c).is_ok(), "c 仍在树里");
    assert!(!ui.damage().is_empty(), "同父 reparent 也标 damage");
    let _ = b;
}

#[test]
fn reparent_keeps_inflight_animation() {
    let (mut ui, _id) = {
        let mut ui = berry_ui::sdk::Ui::<16>::new(400, 800);
        let root = ui.root();
        let spec = ViewSpec { kind: ViewKind::Rect, key: 1, props: Props::Rect(RectProps { w: Some(10), h: Some(10), radius: 0, bg: Color { r: 1, g: 2, b: 3 } }) };
        let id = ui.add(root, spec).unwrap();
        (ui, id)
    };
    let root = ui.root();
    let b = ui.add(root, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) }).unwrap();
    let id = _id;
    ui.anim_add(berry_ui::anim::Anim {
        node: id,
        prop: berry_ui::anim::AnimProp::OffsetX,
        from: 0,
        to: 50,
        start_ns: 0,
        dur_ns: 100_000_000,
        easing: berry_ui::anim::Easing::Linear,
    })
    .unwrap();
    ui.set_vsync(0, 0);
    ui.layout();
    let _ = ui.render_frame(50_000_000, &mut [], &mut CommandEncoder::new());
    let ox_mid = ui.bounds(id).unwrap().x;
    assert!(ox_mid >= 20 && ox_mid <= 30, "半程 offset ≈25: {ox_mid}");
    ui.reparent(id, b).unwrap();
    assert!(ui.anim_active(), "reparent 后动画仍在飞");
    ui.layout();
    let _ = ui.render_frame(100_000_000, &mut [], &mut CommandEncoder::new());
    let ox_end = ui.bounds(id).unwrap().x;
    assert_eq!(ox_end, 50, "动画在新父下跑到终点");
    assert!(!ui.anim_active());
}

// ── G6 刀 1 续：display_topology() / fold_state() 投影 ─────────────────────────

#[test]
fn display_topology_projection_follows_setters() {
    let mut ui = berry_ui::sdk::Ui::<16>::new(1088, 3600);
    assert_eq!(ui.display_topology(), None, "未装 = None");
    assert_eq!(ui.fold_state(), None, "未装 = None");
    // single
    ui.set_topology(&DisplayTopology::single(RectI::new(0, 0, 1088, 1920), Density::TWO, Insets::ZERO));
    let t = ui.display_topology().unwrap();
    assert_eq!(t.active_panels(), 1);
    assert_eq!(ui.fold_state(), Some(FoldState::Open), "单屏恒 Open");
    // folded 90°
    let b = Panel { rect: RectI::new(0, 2700, 1088, 900), density: Density::TWO, insets: Insets::ZERO };
    ui.set_topology(&DisplayTopology::folded(panel(0, 1800), b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 }));
    assert_eq!(ui.display_topology().unwrap().active_panels(), 2);
    assert_eq!(ui.fold_state(), Some(FoldState::Half));
    // dual 也存
    let mut ui2 = berry_ui::sdk::Ui::<16>::new(1088, 3600);
    let _ = ui2.set_topology_dual(&DisplayTopology::folded(
        panel(0, 1800),
        Panel { rect: RectI::new(0, 2700, 1088, 900), density: Density::TWO, insets: Insets::ZERO },
        Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 0 },
    ))
    .unwrap();
    assert_eq!(ui2.fold_state(), Some(FoldState::Closed), "dual 存拓扑——0° = Closed");
    assert_eq!(ui2.display_topology().unwrap().active_panels(), 1, "Closed 只布局 a");
}

/// 换拓扑不得遗留上一块面板的 inset：第二块 panel0 无铰链、左边距更窄，合成结果必须
/// 只反映新面板 + WM 原值（此前把合成值写回 system_insets 再 `.or`/`max`，旧铰链与
/// 64px 左边距被带入新拓扑）；面板 inset 真变时系统 inset 戳递增，同值重设不递增。
#[test]
fn set_topology_drops_stale_panel_hinge_and_edges() {
    let mut ui = berry_ui::UiMain::new(1088, 3600);
    ui.set_insets(Insets { top: 8, bottom: 20, left: 0, right: 0, hinge: None });
    let b = panel(1800, 1800);
    let a_hinge = Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 };
    let notched = Panel { insets: Insets { left: 64, hinge: Some(a_hinge), ..Insets::ZERO }, ..panel(0, 1800) };
    ui.set_topology(&DisplayTopology::folded(notched, b, a_hinge));
    assert_eq!(ui.insets().left, 64);
    assert_eq!(ui.insets().hinge, Some(a_hinge));
    let stamp = ui.display_updates()[2];
    let plain = panel(0, 1800);
    ui.set_topology(&DisplayTopology::folded(plain, b, HINGE_NONE));
    assert_eq!(ui.insets().left, 0, "narrower new panel wins — stale 64 dropped");
    assert_eq!(ui.insets().hinge, None, "no hinge anywhere → none (was: previous panel's hinge kept)");
    assert_eq!((ui.insets().top, ui.insets().bottom), (8, 20), "WM raw edges survive the swap");
    assert!(ui.display_updates()[2] != stamp, "panel inset change bumps the system-inset stamp");
    let same = ui.display_updates()[2];
    ui.set_topology(&DisplayTopology::folded(plain, b, HINGE_NONE));
    assert_eq!(ui.display_updates()[2], same, "re-applying identical panel insets is not a change");
}

/// set_topology_dual 先校验再提交：缺 panel b 的拓扑被拒且 display_topology() 不被污染
/// （此前先写后验，候选值已写入）；已有合法拓扑不被后续失败调用覆盖。
#[test]
fn set_topology_dual_rejects_incomplete_topology_without_polluting_state() {
    let mut ui = berry_ui::UiMain::new(1088, 3600);
    let bad = DisplayTopology { panels: [Some(panel(0, 1800)), None], hinge: HINGE_NONE };
    assert!(matches!(ui.set_topology_dual(&bad), Err(UiError::NodeBad)));
    assert_eq!(ui.display_topology(), None, "rejected topology must not be stored");
    let good = DisplayTopology::folded(panel(0, 1800), panel(1800, 1800), Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 90 });
    let [_, _] = ui.set_topology_dual(&good).unwrap();
    assert_eq!(ui.display_topology(), Some(good));
    assert!(matches!(ui.set_topology_dual(&bad), Err(UiError::NodeBad)));
    assert_eq!(ui.display_topology(), Some(good), "a later rejected call leaves the live topology in place");
}

/// 旋转显示时面板拓扑一起转：竖屏上下双板 (1088×3600) + 横向铰链带 → 横屏左右双板
/// (3600×1088) + 纵向铰链带；面板 inset 随边转（上→右）。此前 topology 留在竖屏坐标。
#[test]
fn rotate_display_cw_rotates_the_topology_and_panel_insets() {
    let mut ui = berry_ui::UiMain::new(1088, 3600);
    let a = Panel { rect: RectI::new(0, 0, 1088, 1800), density: Density::TWO, insets: Insets { top: 100, right: 0, bottom: 0, left: 40, hinge: None } };
    let b = panel(1800, 1800);
    let topo = DisplayTopology::folded(a, b, Hinge { x: 0, y: 1800, w: 1088, h: 0, angle_deg: 180 });
    ui.set_topology(&topo);
    assert_eq!(ui.display_topology().map(|t| t.panels[0].map(|p| p.rect)), Some(Some(RectI::new(0, 0, 1088, 1800))));
    let mut slots = [berry_ui::layout::DisplayTreeSlot::default(); berry_ui::MAX_NODES];
    ui.try_rebuild_display_tree(&mut slots, |tree| -> Result<(), UiError> {
        tree.rotate_display_cw(Insets::ZERO);
        Ok(())
    })
    .unwrap();
    assert_eq!(ui.frame_size(), (3600, 1088));
    let t = ui.display_topology().expect("topology survives rotation");
    // (x, y, w, h) → (H − y − h, x, h, w)，H = 3600。
    assert_eq!(t.panels[0].map(|p| p.rect), Some(RectI::new(1800, 0, 1800, 1088)), "upper panel → right panel");
    assert_eq!(t.panels[1].map(|p| p.rect), Some(RectI::new(0, 0, 1800, 1088)), "lower panel → left panel");
    assert_eq!((t.hinge.x, t.hinge.y, t.hinge.w, t.hinge.h, t.hinge.angle_deg), (1800, 0, 0, 1088, 180), "horizontal hinge band → vertical");
    assert_eq!(t.panels[0].map(|p| p.insets), Some(Insets { top: 40, right: 100, bottom: 0, left: 0, hinge: None }), "insets rotate with the edges");
    // 有效 inset 由分区选择表达（四边 = 所选分区矩形），只钉来自面板的 top 已刷新；
    // 其余边由 `DisplayArea::select` 的分区策略决定，不属本刀。
    assert_eq!(ui.insets().top, 40, "panel top inset flowed into the effective insets");
}
