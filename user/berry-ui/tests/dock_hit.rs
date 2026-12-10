//! dock 命中面收到图形四周（启动器 desktop.rs 的 dock 每格结构在引擎面
//! 的不变量）：每格 = Stack 叠层〔底 = 整段面 Icon；顶 = 内缩容器 Pad >
//! 显式尺寸的空容器（命中面）〕。按下落在内缩容器里、命中面之外时，引擎
//! 报给应用的是内缩容器而不是命中面——启动器槽表不认内缩容器，等同桌面
//! 空白；只有命中面之内才算点到这一格。
//!
//! 纪律：确定性、断言值级、只用公共 API。

use berry_gfx::cmd::Color;
use berry_guiproto::{PHASE_DOWN, PHASE_UP};
use berry_ui::damage::RectI;
use berry_ui::desc::{ColProps, IconProps, Msg, PadProps, Props, RowProps, StackAlign, StackProps, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::{NodeId, ViewKind, UiMain};

/// desktop.rs 的 dock 段宽、条高、条顶与内缩（同值抄录——启动器本身不可在
/// 宿主上建树）。条顶 = 状态栏 132 + 桌面首行留白 30 + 页区 1633 − 条高
/// 234 = 1561（desktop.rs 的 big 档公式）。
const SEG_W: [u32; 4] = [251, 250, 250, 251];
const SEG_H: u32 = 234;
const DOCK_TOP: u32 = 1561;
const INSET: u32 = 24;

struct Slot {
    seg: NodeId,
    face: NodeId,
    inset: NodeId,
    hit: NodeId,
}

fn col(w: Option<u32>, h: Option<u32>) -> ViewSpec {
    ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w, h, cross: CrossAlign::Start }) }
}

fn centered_col(w: Option<u32>, h: Option<u32>) -> ViewSpec {
    ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w, h, cross: CrossAlign::Center }) }
}

/// 按启动器 desktop.rs 的形建 dock：Root → Col{w 1088, cross Center} →
/// 〔留白 1561；Row{w 1002, h 234, cross Center} → 4 × Stack〔Icon 段面；
/// Pad{inset} > Col{hit_w × hit_h}〕〕。`inset` 取 0 即改动前的形（命中面
/// 铺满整段）。探针用真实屏幕坐标（y 1678 在条内）。
fn build_dock(ui: &mut UiMain, inset: u32) -> (NodeId, Vec<Slot>) {
    let root = ui.root();
    let content = ui.add(root, centered_col(Some(1088), None)).unwrap();
    ui.add(content, centered_col(Some(1), Some(DOCK_TOP))).unwrap();
    let row = ui
        .add(
            content,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps { gap: 0, w: Some(1002), h: Some(SEG_H), cross: CrossAlign::Center }),
            },
        )
        .unwrap();
    let mut slots = Vec::new();
    for &seg_w in SEG_W.iter() {
        let seg = ui
            .add(row, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) })
            .unwrap();
        let face = ui
            .add(
                seg,
                ViewSpec {
                    kind: ViewKind::Icon,
                    key: 0,
                    props: Props::Icon(IconProps { id: 3, fg: Color { r: 1, g: 2, b: 3 }, w: Some(seg_w), h: Some(SEG_H) }),
                },
            )
            .unwrap();
        let inset_node = ui
            .add(seg, ViewSpec { kind: ViewKind::Pad, key: 0, props: Props::Pad(PadProps { all: inset }) })
            .unwrap();
        let hit = ui.add(inset_node, col(Some(seg_w - 2 * inset), Some(SEG_H - 2 * inset))).unwrap();
        slots.push(Slot { seg, face, inset: inset_node, hit });
    }
    ui.layout();
    ui.drain_damage();
    (row, slots)
}

fn center(r: RectI) -> (u32, u32) {
    ((r.x + r.w / 2) as u32, (r.y + r.h / 2) as u32)
}

fn tap(ui: &mut UiMain, x: u32, y: u32) -> Vec<Msg> {
    let mut out = Vec::new();
    for (i, phase) in [PHASE_DOWN, PHASE_UP].iter().enumerate() {
        ui.push_pointer(berry_ui::hit::PtrEvent::from_wire(*phase, 0, x, y, (i + 1) as u64, 0, 0))
            .unwrap();
        out.extend(ui.pump_input(0).iter().copied());
    }
    out
}

#[test]
fn stack_lays_face_and_inset_on_same_origin_and_hit_is_inset() {
    let mut ui = UiMain::new(1088, 1920);
    let (row, slots) = build_dock(&mut ui, INSET);
    let rb = ui.bounds(row).unwrap();
    assert_eq!(rb, RectI::new(43, 1561, 1002, 234), "Row 1088 宽里居中起于 43；条顶 1561");
    let mut x = rb.x;
    for (i, s) in slots.iter().enumerate() {
        let segb = ui.bounds(s.seg).unwrap();
        assert_eq!(segb, RectI::new(x, 1561, SEG_W[i] as i32, 234), "段 {i}：宽 = 段宽、高 = 条高、首尾相接");
        assert_eq!(ui.bounds(s.face).unwrap(), segb, "段 {i}：段面铺满整段（视觉不变）");
        assert_eq!(ui.bounds(s.inset).unwrap(), segb, "段 {i}：内缩容器铺满整段");
        assert_eq!(
            ui.bounds(s.hit).unwrap(),
            RectI::new(x + 24, 1561 + 24, (SEG_W[i] - 48) as i32, 186),
            "段 {i}：命中面 = 整段四边内缩 24"
        );
        x += SEG_W[i] as i32;
    }
}

#[test]
fn hit_inside_glyph_box_hits_slot_and_margins_hit_the_inset_container() {
    let mut ui = UiMain::new(1088, 1920);
    let (_, slots) = build_dock(&mut ui, INSET);
    for s in slots.iter() {
        let hb = ui.bounds(s.hit).unwrap();
        let (cx, cy) = center(hb);
        assert_eq!(ui.node_at(cx, cy), Some(s.hit), "命中面中心点到的是命中面");
        assert_eq!(ui.node_at(hb.x as u32, hb.y as u32), Some(s.hit), "命中面左上角（闭区间）");
        assert_eq!(ui.node_at((hb.x - 1) as u32, cy), Some(s.inset), "左缘外 1 像素：内缩容器");
        assert_eq!(ui.node_at((hb.x + hb.w) as u32, cy), Some(s.inset), "右缘（开区间）：内缩容器");
        assert_eq!(ui.node_at(cx, (hb.y - 1) as u32), Some(s.inset), "上缘外 1 像素：内缩容器");
        assert_eq!(ui.node_at(cx, (hb.y + hb.h) as u32), Some(s.inset), "下缘（开区间）：内缩容器");
        assert_ne!(ui.node_at(cx, cy), Some(s.face), "段面永不被点到（内缩容器盖住）");
    }
}

#[test]
fn taps_between_glyphs_and_at_bar_ends_never_reach_a_slot() {
    let mut ui = UiMain::new(1088, 1920);
    let (row, slots) = build_dock(&mut ui, INSET);
    let hits: Vec<NodeId> = slots.iter().map(|s| s.hit).collect();
    // 探索车道实测的缝 (286,1678)：联系人图形右侧、相册图形左侧；另两条缝
    // 与条两端图形之外同理。
    let probes: [(u32, u32); 5] = [(286, 1678), (543, 1678), (801, 1678), (52, 1678), (1034, 1678)];
    let rb = ui.bounds(row).unwrap();
    for (x, y) in probes {
        assert!(x as i32 >= rb.x && (x as i32) < rb.x + rb.w && y as i32 >= rb.y && (y as i32) < rb.y + rb.h, "({x},{y}) 仍在 dock 条内");
        let n = ui.node_at(x, y).expect("条内必有节点可点");
        assert!(slots.iter().any(|s| s.inset == n), "({x},{y}) 点到的是内缩容器，得 {n:?}");
        assert!(!hits.contains(&n), "({x},{y}) 不是任何一格的命中面");
        let msgs = tap(&mut ui, x, y);
        let nodes: Vec<NodeId> = msgs
            .iter()
            .filter_map(|m| match m {
                Msg::Press { node, .. } | Msg::Release { node, .. } | Msg::Click { node } => Some(*node),
                _ => None,
            })
            .collect();
        assert_eq!(nodes.len(), 3, "({x},{y}) 一击 = Press + Release + Click：{msgs:?}");
        assert!(nodes.iter().all(|n| !hits.contains(n)), "({x},{y}) 整击没有一步落在命中面上：{nodes:?}");
    }
    // 对照：图标中心（简报的启动器坐标）一击落在该格命中面上，四格都如此。
    for (i, cx) in [157u32, 415, 672, 930].iter().enumerate() {
        let msgs = tap(&mut ui, *cx, 1678);
        assert!(
            matches!(msgs.as_slice(), [Msg::Press { .. }, Msg::Release { .. }, Msg::Click { node }] if *node == slots[i].hit),
            "格 {i} 中心一击点到命中面：{msgs:?}"
        );
    }
}

#[test]
fn zero_inset_is_the_old_shape_gap_taps_reach_the_slot() {
    // 改动前的形（命中面铺满整段）：同一条缝 (286,1678) 就点到第一格。
    let mut ui = UiMain::new(1088, 1920);
    let (_, slots) = build_dock(&mut ui, 0);
    assert_eq!(ui.bounds(slots[0].hit).unwrap(), RectI::new(43, 1561, 251, 234));
    assert_eq!(ui.node_at(286, 1678), Some(slots[0].hit), "内缩 0：缝落在第一格命中面上");
    assert_eq!(ui.node_at(52, 1678), Some(slots[0].hit), "内缩 0：条左端图形之外也是第一格");
}

#[test]
fn compact_tier_zero_sized_dock_has_no_hit_area() {
    // 紧凑档：段面与命中面都零尺寸（desktop.rs 的 else 支路）——条所在处点到的是空。
    let mut ui = UiMain::new(800, 600);
    let root = ui.root();
    let row = ui
        .add(root, ViewSpec { kind: ViewKind::Row, key: 0, props: Props::Row(RowProps { gap: 0, w: Some(0), h: Some(0), cross: CrossAlign::Center }) })
        .unwrap();
    let seg = ui
        .add(row, ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) })
        .unwrap();
    ui.add(
        seg,
        ViewSpec { kind: ViewKind::Icon, key: 0, props: Props::Icon(IconProps { id: 3, fg: Color { r: 1, g: 2, b: 3 }, w: Some(0), h: Some(0) }) },
    )
    .unwrap();
    let inset = ui.add(seg, ViewSpec { kind: ViewKind::Pad, key: 0, props: Props::Pad(PadProps { all: 0 }) }).unwrap();
    let hit = ui.add(inset, col(Some(0), Some(0))).unwrap();
    ui.layout();
    assert_eq!(ui.bounds(seg).unwrap(), RectI::new(0, 0, 0, 0));
    assert_eq!(ui.bounds(hit).unwrap(), RectI::new(0, 0, 0, 0));
    assert_eq!(ui.node_at(0, 0), None, "零尺寸的条容器、叠层与命中面都不可点");
}
