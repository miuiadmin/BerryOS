//! 节点不透明度（`Ui::set_opacity`）的宿主用例。
//!
//! 纪律：确定性、断言值级、只用公共 API；每条都有对照组（没登记的同一棵树）——证明断言有牙。
//!
//! - 缺省态：侧表空时命令表里一条 `SetAlpha` 都没有；
//! - 登记节点的子树：每个叶子的命令夹在正确的 `SetAlpha` 之间，截屏是按有效值合成的颜色；
//! - 父子连乘；0 整枝不画（像素与 `drawn_px` 都不计）；255 取消登记；
//! - 半透明的实心 Rect 不计遮挡源：底下的叶子不被剔（对照组：不透明时被剔）；
//! - 两块 damage：每段末尾录回 255；
//! - 表满 `NodeFull`、更新与取消不占新帽位；子树清回收帽位（复用槽位的新节点不继承）；
//!   整树重建清表；悬空句柄 `NodeBad`；改了就标脏。

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;
use berry_ui::damage::RectI;
use berry_ui::desc::{ColProps, Props, RectProps, RowProps, ScrollProps, StackAlign, StackProps, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::{NodeId, UiError, UiMain, ViewKind};

const W: u32 = 64;
const H: u32 = 64;
const STRIDE: usize = 64 * 4;

const WHITE: Color = Color { r: 255, g: 255, b: 255 };
const BLACK: Color = Color { r: 0, g: 0, b: 0 };
const RED: Color = Color { r: 255, g: 0, b: 0 };
const GREEN: Color = Color { r: 0, g: 255, b: 0 };
const BLUE: Color = Color { r: 0, g: 0, b: 255 };

fn rgb(c: Color) -> [u8; 3] {
    [c.r, c.g, c.b]
}

fn r255(x: u32) -> u8 {
    ((x + 127) / 255) as u8
}

/// 纯色按覆盖率合到目标（测试侧的参考算式）。
fn over(dst: [u8; 3], src: [u8; 3], a: u8) -> [u8; 3] {
    let ic = 255 - a as u32;
    [
        r255(src[0] as u32 * a as u32 + dst[0] as u32 * ic),
        r255(src[1] as u32 * a as u32 + dst[1] as u32 * ic),
        r255(src[2] as u32 * a as u32 + dst[2] as u32 * ic),
    ]
}

// ———————— 一帧 ————————

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trace {
    Fill(i32, i32, i32, i32, Color),
    Alpha(u8),
    Clip(i32, i32, i32, i32),
    Unclip,
    Other,
}

struct Shot {
    trace: Vec<Trace>,
    fb: Vec<u8>,
    drawn_px: u64,
}

fn shoot(ui: &mut UiMain) -> Shot {
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let mut enc = CommandEncoder::new();
    let rep = ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    let trace = dl
        .iter()
        .map(|c| match c {
            Cmd::FillRect { rect, paint } => Trace::Fill(rect.x, rect.y, rect.w, rect.h, paint.color),
            Cmd::SetAlpha { alpha } => Trace::Alpha(*alpha),
            Cmd::PushClip { rect } => Trace::Clip(rect.x, rect.y, rect.w, rect.h),
            Cmd::PopClip => Trace::Unclip,
            _ => Trace::Other,
        })
        .collect();
    let d = TextureDesc::new(W as usize, H as usize, STRIDE, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0xEEu8; d.need_bytes()];
    Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0)).unwrap();
    Shot { trace, fb, drawn_px: rep.drawn_px }
}

/// 同 [`shoot`]，但不清屏（Load）：缓冲预埋 0xEE，命令没碰到的像素保持预埋值。
fn shoot_keep(ui: &mut UiMain) -> Shot {
    let mut scr = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let mut enc = CommandEncoder::new();
    let rep = ui.paint(&mut scr, &mut enc);
    let dl = enc.finish();
    let trace = dl
        .iter()
        .map(|c| match c {
            Cmd::FillRect { rect, paint } => Trace::Fill(rect.x, rect.y, rect.w, rect.h, paint.color),
            Cmd::SetAlpha { alpha } => Trace::Alpha(*alpha),
            Cmd::PushClip { rect } => Trace::Clip(rect.x, rect.y, rect.w, rect.h),
            Cmd::PopClip => Trace::Unclip,
            _ => Trace::Other,
        })
        .collect();
    let d = TextureDesc::new(W as usize, H as usize, STRIDE, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0xEEu8; d.need_bytes()];
    Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
    Shot { trace, fb, drawn_px: rep.drawn_px }
}

fn px(shot: &Shot, x: usize, y: usize) -> [u8; 3] {
    let o = y * STRIDE + x * 4;
    let p = u32::from_le_bytes(shot.fb[o..o + 4].try_into().unwrap());
    [(p >> 16) as u8, (p >> 8) as u8, p as u8]
}

// ———————— 树 ————————

fn full_rect(bg: Color) -> ViewSpec {
    ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { bg, w: None, h: None, radius: 0 }) }
}

fn sized_rect(bg: Color, w: u32, h: u32) -> ViewSpec {
    ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { bg, w: Some(w), h: Some(h), radius: 0 }) }
}

fn col(w: u32, h: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Col,
        key: 0,
        props: Props::Col(ColProps { gap: 0, w: Some(w), h: Some(h), cross: CrossAlign::Stretch }),
    }
}

fn stack() -> ViewSpec {
    ViewSpec { kind: ViewKind::Stack, key: 0, props: Props::Stack(StackProps { align: StackAlign::Start }) }
}

/// 叠层里一块铺满的底（白）；其上一条竖排的 64×64：上半 `s`（红 64×16、绿 64×16），下半 `t`（蓝 64×16、黑 64×16）。
struct Ids {
    body: NodeId,
    s: NodeId,
    t: NodeId,
    r: [NodeId; 4],
}

fn build() -> (UiMain, Ids) {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let stack = ui.add(root, stack()).unwrap();
    let _bg = ui.add(stack, full_rect(WHITE)).unwrap();
    let body = ui.add(stack, col(W, H)).unwrap();
    let s = ui.add(body, col(W, 32)).unwrap();
    let r1 = ui.add(s, sized_rect(RED, W, 16)).unwrap();
    let r2 = ui.add(s, sized_rect(GREEN, W, 16)).unwrap();
    let t = ui.add(body, col(W, 32)).unwrap();
    let r3 = ui.add(t, sized_rect(BLUE, W, 16)).unwrap();
    let r4 = ui.add(t, sized_rect(BLACK, W, 16)).unwrap();
    ui.layout();
    (ui, Ids { body, s, t, r: [r1, r2, r3, r4] })
}

fn at(r: &RectI) -> (i32, i32, i32, i32) {
    (r.x, r.y, r.w, r.h)
}

/// 没登记时的命令表：四条不透明的横条铺满视口，底下的白底被遮挡剔除（不发）。
const BASE: [Trace; 5] = [
    Trace::Fill(0, 0, 64, 16, RED),
    Trace::Fill(0, 16, 64, 16, GREEN),
    Trace::Fill(0, 32, 64, 16, BLUE),
    Trace::Fill(0, 48, 64, 16, BLACK),
    Trace::Other,
];

// —— 0. 几何前提：各块落在断言假设的位置上 ——
#[test]
fn geometry_is_what_the_assertions_assume() {
    let (ui, p) = build();
    assert_eq!(at(&ui.bounds(p.s).unwrap()), (0, 0, 64, 32));
    assert_eq!(at(&ui.bounds(p.r[0]).unwrap()), (0, 0, 64, 16), "red row");
    assert_eq!(at(&ui.bounds(p.r[1]).unwrap()), (0, 16, 64, 16), "green row");
    assert_eq!(at(&ui.bounds(p.t).unwrap()), (0, 32, 64, 32));
    assert_eq!(at(&ui.bounds(p.r[2]).unwrap()), (0, 32, 64, 16), "blue row");
    assert_eq!(at(&ui.bounds(p.r[3]).unwrap()), (0, 48, 64, 16), "black row");
}

// —— 1. 缺省态：一条 SetAlpha 都不录，像素如常 ——
#[test]
fn unregistered_tree_emits_no_set_alpha() {
    let (mut ui, _) = build();
    let shot = shoot(&mut ui);
    assert_eq!(shot.trace, BASE.to_vec());
    assert_eq!(px(&shot, 10, 8), rgb(RED));
    assert_eq!(px(&shot, 10, 24), rgb(GREEN));
    assert_eq!(px(&shot, 10, 40), rgb(BLUE));
    assert_eq!(px(&shot, 10, 56), rgb(BLACK));
    assert_eq!(shot.drawn_px, 4 * 64 * 16, "four rows; the covered background is culled");
}

// —— 2. 登记的子树：叶子的命令夹在 SetAlpha 之间，截屏按有效值合成 ——
#[test]
fn subtree_opacity_wraps_its_leaves_and_blends() {
    let (mut ui, p) = build();
    assert_eq!(ui.opacity(p.s), 255, "default is fully opaque");
    ui.set_opacity(p.s, 128).unwrap();
    assert_eq!(ui.opacity(p.s), 128);
    let shot = shoot(&mut ui);
    assert_eq!(
        shot.trace,
        vec![
            Trace::Fill(0, 0, 64, 64, WHITE),
            Trace::Alpha(128),
            Trace::Fill(0, 0, 64, 16, RED),
            Trace::Fill(0, 16, 64, 16, GREEN),
            Trace::Alpha(255),
            Trace::Fill(0, 32, 64, 16, BLUE),
            Trace::Fill(0, 48, 64, 16, BLACK),
            Trace::Other,
        ],
        "alpha changes only between leaves of different effective opacity"
    );
    assert_eq!(px(&shot, 10, 8), over(rgb(WHITE), rgb(RED), 128), "red row fades over the white background");
    assert_eq!(px(&shot, 10, 24), over(rgb(WHITE), rgb(GREEN), 128));
    assert_eq!(px(&shot, 10, 40), rgb(BLUE), "the other subtree is untouched");
    assert_eq!(px(&shot, 10, 56), rgb(BLACK));
    assert_eq!(shot.drawn_px, 64 * 64 + 4 * 64 * 16, "the background shows through the faded rows and is drawn again");
}

// —— 3. 父子连乘 ——
#[test]
fn parent_and_child_opacity_multiply() {
    let (mut ui, p) = build();
    ui.set_opacity(p.s, 128).unwrap();
    ui.set_opacity(p.r[1], 128).unwrap();
    let shot = shoot(&mut ui);
    assert_eq!(px(&shot, 10, 8), over(rgb(WHITE), rgb(RED), 128), "red row: parent's 128");
    assert_eq!(px(&shot, 10, 24), over(rgb(WHITE), rgb(GREEN), 64), "green row: 128 of 128 is 64");
    assert_eq!(
        shot.trace,
        vec![
            Trace::Fill(0, 0, 64, 64, WHITE),
            Trace::Alpha(128),
            Trace::Fill(0, 0, 64, 16, RED),
            Trace::Alpha(64),
            Trace::Fill(0, 16, 64, 16, GREEN),
            Trace::Alpha(255),
            Trace::Fill(0, 32, 64, 16, BLUE),
            Trace::Fill(0, 48, 64, 16, BLACK),
            Trace::Other,
        ]
    );
    // 单登记子节点（父不动）同值。
    let (mut ui, p) = build();
    ui.set_opacity(p.r[1], 64).unwrap();
    let shot = shoot(&mut ui);
    assert_eq!(px(&shot, 10, 24), over(rgb(WHITE), rgb(GREEN), 64));
}

// —— 4. 0：整枝不画——命令表里没有它，像素与 drawn_px 都不计 ——
#[test]
fn zero_opacity_skips_the_whole_subtree() {
    let (mut ui, p) = build();
    let base = shoot(&mut ui);
    ui.set_opacity(p.s, 0).unwrap();
    let shot = shoot(&mut ui);
    assert_eq!(
        shot.trace,
        vec![
            Trace::Fill(0, 0, 64, 64, WHITE),
            Trace::Fill(0, 32, 64, 16, BLUE),
            Trace::Fill(0, 48, 64, 16, BLACK),
            Trace::Other,
        ],
        "nothing from the subtree, and no SetAlpha(0)"
    );
    assert_eq!(px(&shot, 10, 8), rgb(WHITE), "background shows through");
    assert_eq!(px(&shot, 10, 24), rgb(WHITE));
    assert_eq!(px(&shot, 10, 40), rgb(BLUE));
    assert_eq!(base.drawn_px, 4 * 64 * 16);
    assert_eq!(shot.drawn_px, 64 * 64 + 2 * 64 * 16, "the background plus the two remaining rows; the skipped subtree is not counted");
    // 父登记 0 时子登记多少都没用；父 nonzero、子 0 时只少子那一块。
    ui.set_opacity(p.s, 255).unwrap();
    ui.set_opacity(p.r[1], 0).unwrap();
    let shot = shoot(&mut ui);
    assert_eq!(px(&shot, 10, 8), rgb(RED));
    assert_eq!(px(&shot, 10, 24), rgb(WHITE), "the green row alone is skipped");
}

// —— 5. 255 取消登记 ——
#[test]
fn opacity_255_unregisters() {
    let (mut ui, p) = build();
    ui.set_opacity(p.s, 128).unwrap();
    assert_eq!(px(&shoot(&mut ui), 10, 8), over(rgb(WHITE), rgb(RED), 128));
    ui.set_opacity(p.s, 255).unwrap();
    assert_eq!(ui.opacity(p.s), 255);
    let shot = shoot(&mut ui);
    assert_eq!(shot.trace, BASE.to_vec(), "back to the unregistered command list");
    assert_eq!(px(&shot, 10, 8), rgb(RED));
}

// —— 6. 半透明的实心 Rect 不计遮挡源 ——
fn cover_scene() -> (UiMain, NodeId, NodeId) {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let stack = ui.add(root, stack()).unwrap();
    let under = ui.add(stack, full_rect(RED)).unwrap();
    let cover = ui.add(stack, full_rect(WHITE)).unwrap();
    ui.layout();
    (ui, under, cover)
}

#[test]
fn faded_rect_is_not_an_occluder() {
    let (mut ui, under, cover) = cover_scene();
    // 对照：不透明的盖子把底下那块剔掉。
    let shot = shoot(&mut ui);
    assert_eq!(shot.trace, vec![Trace::Fill(0, 0, 64, 64, WHITE), Trace::Other], "opaque cover culls what is underneath");
    assert_eq!(px(&shot, 10, 10), rgb(WHITE));
    let _ = under;
    ui.set_opacity(cover, 128).unwrap();
    let shot = shoot(&mut ui);
    assert_eq!(
        shot.trace,
        vec![
            Trace::Fill(0, 0, 64, 64, RED),
            Trace::Alpha(128),
            Trace::Fill(0, 0, 64, 64, WHITE),
            Trace::Alpha(255),
            Trace::Other,
        ],
        "the covered leaf must still be emitted"
    );
    assert_eq!(px(&shot, 10, 10), over(rgb(RED), rgb(WHITE), 128), "red shows through the half cover");
    assert_eq!(px(&shot, 10, 10), [255, 128, 128]);
}

// —— 7. 两块 damage：重叠处也只能合成一次 ——
#[test]
fn overlapping_damage_blends_once() {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let leaf = ui.add(root, sized_rect(RED, W, H)).unwrap();
    ui.layout();
    ui.set_opacity(leaf, 128).unwrap();
    for (first, second) in [
        (RectI::new(0, 24, 64, 8), RectI::new(24, 0, 8, 64)),
        (RectI::new(24, 0, 8, 64), RectI::new(0, 24, 64, 8)),
    ] {
        let _ = ui.drain_damage();
        ui.invalidate_rect(first);
        ui.invalidate_rect(second);
        let shot = shoot_keep(&mut ui);
        let base = [0xEE; 3];
        let once = over(base, rgb(RED), 128);
        assert_eq!(px(&shot, 27, 27), once, "intersection is painted only once");
        for y in 0..H {
            for x in 0..W {
                let touched = first.contains(x as i32, y as i32) || second.contains(x as i32, y as i32);
                assert_eq!(px(&shot, x as usize, y as usize), if touched { once } else { base }, "({x}, {y})");
            }
        }
    }
}

// —— 7. 两块 damage：每段末尾录回 255 ——
#[test]
fn every_damage_segment_resets_alpha() {
    let (mut ui, p) = build();
    ui.set_opacity(p.s, 128).unwrap();
    let _ = ui.drain_damage();
    ui.invalidate_rect(RectI::new(0, 0, 8, 8));
    ui.invalidate_rect(RectI::new(0, 16, 8, 8));
    assert_eq!(ui.damage().iter().count(), 2, "two disjoint damage rectangles");
    let shot = shoot_keep(&mut ui);
    assert_eq!(
        shot.trace,
        vec![
            Trace::Clip(0, 0, 8, 8),
            Trace::Fill(0, 0, 64, 64, WHITE),
            Trace::Alpha(128),
            Trace::Fill(0, 0, 64, 16, RED),
            Trace::Alpha(255),
            Trace::Unclip,
            Trace::Clip(0, 16, 8, 8),
            Trace::Fill(0, 0, 64, 64, WHITE),
            Trace::Alpha(128),
            Trace::Fill(0, 16, 64, 16, GREEN),
            Trace::Alpha(255),
            Trace::Unclip,
            Trace::Other,
        ],
        "each segment records alpha back to 255 before it ends"
    );
    assert_eq!(px(&shot, 4, 4), over(rgb(WHITE), rgb(RED), 128));
    assert_eq!(px(&shot, 4, 20), over(rgb(WHITE), rgb(GREEN), 128));
    assert_eq!(px(&shot, 4, 40), [0xEE, 0xEE, 0xEE], "outside both damage rectangles: not touched (no clear, Load pass)");
}

// —— 8. 表满、更新与取消 ——
#[test]
fn table_is_full_loud_and_updates_do_not_take_new_slots() {
    let (mut ui, p) = build();
    let many: Vec<NodeId> = (0..70)
        .map(|_| ui.add(p.body, sized_rect(BLACK, 1, 1)).unwrap())
        .collect();
    for n in many.iter().take(64) {
        ui.set_opacity(*n, 200).unwrap();
    }
    assert_eq!(ui.set_opacity(many[64], 200), Err(UiError::NodeFull), "65th registration is refused");
    assert_eq!(ui.opacity(many[64]), 255);
    ui.set_opacity(many[0], 100).unwrap();
    assert_eq!(ui.opacity(many[0]), 100, "updating an entry needs no new slot");
    ui.set_opacity(many[0], 255).unwrap();
    ui.set_opacity(many[64], 200).unwrap();
    assert_eq!(ui.opacity(many[64]), 200, "cancelling an entry frees its slot");
    // 被拒的那一次不留半条：取消之后再登记同一节点照常。
    ui.set_opacity(many[1], 255).unwrap();
    assert_eq!(ui.set_opacity(many[65], 7), Ok(()));
    assert_eq!(ui.opacity(many[65]), 7);
}

// —— 9. 子树清：登记在子树里的条目跟着走，后来建在同一处的节点不继承（表长与槽位复用见
//        库内单测 `opacity_tests::removing_a_subtree_drops_entries_and_frees_slots`）——
#[test]
fn removing_a_subtree_drops_its_entries() {
    let (mut ui, p) = build();
    ui.set_opacity(p.s, 128).unwrap();
    ui.set_opacity(p.r[0], 128).unwrap();
    ui.remove(p.s).unwrap();
    assert_eq!(ui.set_opacity(p.s, 64), Err(UiError::NodeBad), "the removed handle is dangling");
    assert_eq!(ui.opacity(p.s), 255, "a dangling handle reads as opaque");
    let s2 = ui.add(p.body, col(W, 32)).unwrap();
    let _n1 = ui.add(s2, sized_rect(RED, W, 16)).unwrap();
    let _n2 = ui.add(s2, sized_rect(GREEN, W, 16)).unwrap();
    assert_eq!(ui.opacity(s2), 255);
    ui.layout();
    let shot = shoot(&mut ui);
    let b = ui.bounds(s2).unwrap();
    let (x, y) = (b.x as usize + 10, b.y as usize + 8);
    assert_eq!(px(&shot, x, y), rgb(RED), "no fade inherited by the nodes built in the freed slots");
    assert_eq!(px(&shot, x, y + 16), rgb(GREEN));
    assert!(!shot.trace.iter().any(|t| matches!(t, Trace::Alpha(_))), "no SetAlpha at all");
}

// —— 10. 整树重建清表 ——
#[test]
fn rebuilding_the_tree_clears_the_table() {
    let (mut ui, p) = build();
    ui.set_opacity(p.s, 128).unwrap();
    assert_eq!(px(&shoot(&mut ui), 10, 8), over(rgb(WHITE), rgb(RED), 128));
    let mut buf = [0u8; 4096];
    let n = ui.encode_desc(&mut buf).unwrap();
    ui.apply_desc(&buf[..n]).unwrap();
    assert_eq!(ui.opacity(p.s), 255, "old handle is dangling after the rebuild");
    ui.layout();
    let shot = shoot(&mut ui);
    assert_eq!(shot.trace, BASE.to_vec(), "no SetAlpha survives the rebuild");
    assert_eq!(px(&shot, 10, 8), rgb(RED));
}

// —— 11. 悬空句柄与标脏 ——
#[test]
fn dangling_handle_is_rejected_and_a_change_marks_damage() {
    let (mut ui, p) = build();
    let gone = p.r[0];
    ui.remove(gone).unwrap();
    assert_eq!(ui.set_opacity(gone, 128), Err(UiError::NodeBad));
    assert_eq!(ui.opacity(gone), 255);
    let _ = ui.drain_damage();
    assert!(ui.damage().is_empty());
    ui.set_opacity(p.r[2], 200).unwrap();
    assert!(!ui.damage().is_empty(), "changing opacity marks the node dirty");
    let _ = ui.drain_damage();
    ui.set_opacity(p.r[2], 255).unwrap();
    assert!(!ui.damage().is_empty(), "cancelling marks it dirty too");
}

// —— 12. 改了不透明度标脏的是整棵子树：孩子可以画在节点自己的界之外 ——
#[test]
fn changing_opacity_damages_the_whole_subtree() {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let frame = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps { gap: 0, w: Some(8), h: Some(8), cross: CrossAlign::Start }),
            },
        )
        .unwrap();
    let big = ui.add(frame, sized_rect(RED, 56, 56)).unwrap();
    ui.layout();
    assert_eq!(at(&ui.bounds(frame).unwrap()), (0, 0, 8, 8), "a small container");
    assert_eq!(at(&ui.bounds(big).unwrap()), (0, 0, 56, 56), "with a child far outside its own bounds");
    let _ = ui.drain_damage();
    assert!(ui.damage().is_empty());
    ui.set_opacity(frame, 128).unwrap();
    let env = ui.damage().envelope().expect("damage after the change");
    assert_eq!((env.x, env.y, env.w, env.h), (0, 0, 56, 56), "the overflowing child must be repainted too");
}

// —— 13. 裁剪容器里的淡叶子（切换器标题行的形）：裁剪标记与 SetAlpha 各管各的，次序是
//        PushClip、SetAlpha、叶子、PopClip，段尾再录回 255 ——
#[test]
fn faded_leaf_inside_a_clip_container() {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let layer = ui.add(root, stack()).unwrap();
    let _bg = ui.add(layer, full_rect(WHITE)).unwrap();
    // 定宽的行容器（32×16）里套 Scroll，Scroll 里是淡的定宽行；行里的红块比窗宽，向右溢出由 Scroll 裁掉。
    let win = ui
        .add(
            layer,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps { gap: 0, w: Some(32), h: Some(16), cross: CrossAlign::Start }),
            },
        )
        .unwrap();
    let sc = ui
        .add(
            win,
            ViewSpec {
                kind: ViewKind::Scroll,
                key: 0,
                props: Props::Scroll(ScrollProps { content_height: 16, offset_y: 0 }),
            },
        )
        .unwrap();
    let faded = ui
        .add(
            sc,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps { gap: 0, w: Some(32), h: Some(16), cross: CrossAlign::Start }),
            },
        )
        .unwrap();
    let ink = ui.add(faded, sized_rect(RED, 48, 16)).unwrap();
    ui.layout();
    assert_eq!(at(&ui.bounds(win).unwrap()), (0, 0, 32, 16));
    assert_eq!(at(&ui.bounds(ink).unwrap()), (0, 0, 48, 16), "the row keeps its natural child, overflowing the window");
    ui.set_opacity(faded, 128).unwrap();
    let shot = shoot(&mut ui);
    assert_eq!(
        shot.trace,
        vec![
            Trace::Fill(0, 0, 64, 64, WHITE),
            Trace::Clip(0, 0, 32, 16),
            Trace::Alpha(128),
            Trace::Fill(0, 0, 48, 16, RED),
            Trace::Unclip,
            Trace::Alpha(255),
            Trace::Other,
        ],
        "clip markers and alpha are independent states; alpha is restored at the end of the segment"
    );
    assert_eq!(px(&shot, 4, 8), over(rgb(WHITE), rgb(RED), 128), "inside the clip: faded");
    assert_eq!(px(&shot, 31, 8), over(rgb(WHITE), rgb(RED), 128), "the last column inside the clip");
    assert_eq!(px(&shot, 32, 8), rgb(WHITE), "outside the clip: the overflow is cut");
    assert_eq!(px(&shot, 40, 8), rgb(WHITE));
}
