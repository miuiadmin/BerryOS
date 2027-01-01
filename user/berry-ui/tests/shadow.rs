//! G4 刀 2a'：`Ui::set_shadow`——投影是节点属性（`Node.shadow_blur`），不动 `RectProps`。
//! paint 的 Rect 分支先发 `Cmd::DrawShadow` 再发本体。
use berry_gfx::cmd::{CommandEncoder, DisplayList};
use berry_ui::desc::{Props, RectProps, ViewKind, ViewSpec};
use berry_ui::sdk::{Ui, SHADOW_BLUR_MAX};

fn rect(key: u64, w: u32, h: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Rect,
        key,
        props: Props::Rect(RectProps { w: Some(w), h: Some(h), radius: 0, bg: berry_gfx::cmd::Color { r: 10, g: 20, b: 30 } }),
    }
}

fn shadow_count(dl: &DisplayList) -> usize {
    dl.iter().filter(|c| matches!(c, berry_gfx::cmd::Cmd::DrawShadow { .. })).count()
}

#[test]
fn set_shadow_emits_draw_shadow_before_body_and_clear_removes() {
    let mut ui = Ui::<8>::new(200, 200);
    let r = ui.root();
    let id = ui.add(r, rect(1, 100, 100)).unwrap();
    ui.layout();
    // 无投影：无 DrawShadow（首帧画 layout 标的 damage）
    let mut enc = CommandEncoder::new();
    let out = ui.render_frame(0, &mut [], &mut enc);
    assert!(out.drew);
    assert_eq!(shadow_count(&enc.finish()), 0, "默认无投影");
    // 设投影 → 下帧有 DrawShadow，且在本体 FillRect 之前
    ui.set_shadow(id, 8).unwrap();
    assert_eq!(ui.shadow(id), 8);
    let nd = ui.damage().iter().count();
    let mut enc = CommandEncoder::new();
    let out = ui.render_frame(1, &mut [], &mut enc);
    assert!(out.drew, "设投影标了 damage（nd={nd}）");
    let dl = enc.finish();
    let cmds: Vec<_> = dl.iter().collect();
    let sh = cmds.iter().position(|c| matches!(c, berry_gfx::cmd::Cmd::DrawShadow { .. })).expect("有 DrawShadow");
    let fill = cmds.iter().position(|c| matches!(c, berry_gfx::cmd::Cmd::FillRect { .. })).expect("有 FillRect");
    assert!(sh < fill, "投影在本体之前（本体盖住阴影左上角）");
    // 清除 → 下帧无 DrawShadow
    ui.set_shadow(id, 0).unwrap();
    assert_eq!(ui.shadow(id), 0);
    let mut enc = CommandEncoder::new();
    let _ = ui.render_frame(2, &mut [], &mut enc);
    assert_eq!(shadow_count(&enc.finish()), 0, "清除后无投影");
}

#[test]
fn set_shadow_is_idempotent_and_clamps_to_max() {
    let mut ui = Ui::<8>::new(200, 200);
    let r = ui.root();
    let id = ui.add(r, rect(1, 50, 50)).unwrap();
    ui.layout();
    ui.drain_damage();
    ui.set_shadow(id, 8).unwrap();
    ui.drain_damage();
    // 同值幂等——不标 damage
    ui.set_shadow(id, 8).unwrap();
    assert!(ui.damage().is_empty(), "同值不重画");
    // 超上限钳
    ui.set_shadow(id, 200).unwrap();
    assert_eq!(ui.shadow(id), SHADOW_BLUR_MAX, "钳到 SHADOW_BLUR_MAX");
    assert!(!ui.damage().is_empty(), "值变了（200→24）标 damage");
    // 不存在的节点（remove 后 gen 过期）
    let gone = ui.add(r, rect(2, 10, 10)).unwrap();
    ui.remove(gone).unwrap();
    assert!(ui.set_shadow(gone, 8).is_err(), "过期 NodeId 拒");
}

#[test]
fn set_shadow_on_non_rect_kind_is_harmless() {
    let mut ui = Ui::<8>::new(200, 200);
    let r = ui.root();
    // Stack 节点——set_shadow 存了但 paint 不画（只有 Rect 分支读 shadow_blur）
    let t = ui
        .add(r, ViewSpec { kind: ViewKind::Stack, key: 1, props: Props::Stack(berry_ui::desc::StackProps { align: berry_ui::desc::StackAlign::Start }) })
        .unwrap();
    ui.set_shadow(t, 8).unwrap();
    assert_eq!(ui.shadow(t), 8);
    ui.layout();
    let mut enc = CommandEncoder::new();
    let _ = ui.render_frame(0, &mut [], &mut enc);
    assert_eq!(shadow_count(&enc.finish()), 0, "非 Rect 不发 DrawShadow");
}

#[test]
fn set_shadow_damage_covers_blur_band() {
    let mut ui = Ui::<8>::new(300, 300);
    let r = ui.root();
    let id = ui.add(r, rect(1, 100, 100)).unwrap();
    ui.layout();
    ui.drain_damage();
    ui.set_shadow(id, 10).unwrap();
    // damage 至少覆盖 (0−20, 0−20, 100+40, 100+40) 的包围
    let d = ui.damage();
    let all: Vec<_> = d.iter().collect();
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for r in &all {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x + r.w);
        y1 = y1.max(r.y + r.h);
    }
    // 节点在 (0,0)——负向外扩被 DamageSet 夹到 0；正向要覆盖到 100 + 20
    assert_eq!((x0, y0), (0, 0), "左/上夹到 0");
    assert!(x1 >= 120 && y1 >= 120, "damage 右/下扩到 blur×2（100+10×2）: x1={x1} y1={y1}");
}

/// 阴影的视觉外界进 damage 与剔除（gfx 阴影偏移 (5,9)，按 damage 裁剪、裁不到就不画）：
/// 有投影的节点 (0,0,100,100) 挪到 (50,50) 后，脏区必须盖住旧位置右下 5×9 的旧阴影条；
/// `set_opacity(0)` 同理；damage 只碰到阴影区时节点不得被剔除，否则阴影不重画。
#[test]
fn shadow_extents_join_damage_and_survive_culling() {
    use berry_ui::damage::RectI;
    // Damage rects are u32 (screen space); the probe strips are non-negative.
    let covers = |ui: &Ui<8>, s: RectI| {
        let (sx, sy, sw, sh) = (s.x as u32, s.y as u32, s.w as u32, s.h as u32);
        ui.damage().iter().any(|r| r.x <= sx && r.y <= sy && r.x + r.w >= sx + sw && r.y + r.h >= sy + sh)
    };
    let mut ui = Ui::<8>::new(300, 300);
    let r = ui.root();
    let id = ui.add(r, rect(1, 100, 100)).unwrap();
    ui.layout();
    ui.set_offset(id, 100, 100).unwrap();
    ui.set_shadow(id, 4).unwrap();
    let _ = ui.drain_damage();
    // Move up-left: the old/new body envelope (0..200) does not reach the old body's
    // shadow strip at x=200..205 / y=200..209 — only the shadow extents can damage it.
    ui.set_offset(id, 0, 0).unwrap();
    assert!(covers(&ui, RectI::new(200, 200, 5, 9)), "old shadow strip (right/bottom of the old body) is damaged");
    let _ = ui.drain_damage();
    ui.set_opacity(id, 0).unwrap();
    assert!(covers(&ui, RectI::new(100, 100, 5, 9)), "hiding the body damages its shadow strip too");
    let _ = ui.drain_damage();
    ui.set_opacity(id, 255).unwrap();
    let _ = ui.drain_damage();
    // Damage that touches the node only through its shadow region (body spans 0..100).
    ui.invalidate_rect(RectI::new(100, 100, 5, 9));
    let mut enc = CommandEncoder::new();
    let out = ui.render_frame(11, &mut [], &mut enc);
    assert!(out.drew);
    assert_eq!(shadow_count(&enc.finish()), 1, "a node reached only via its shadow must not be culled");
}
