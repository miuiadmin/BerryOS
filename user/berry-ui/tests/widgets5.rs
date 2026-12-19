//! 波2 批 D——Input/Edit/Canvas 接线钉板（焦点/光标/placeholder/焦点环）：
//!
//! - **布局**：Input 200×48、Edit 200×96、Canvas 200×200（内在单源）。
//! - **渲染**：无焦灰框 + placeholder 弱化灰；置焦 ACCENT 环 + caret
//!   竖线；内容前景（Password 掩码 `*`）；Canvas 浅底面。
//! - **交互**：Click Input → set_focus（焦点环/caret 随焦）；再击幂等；
//!   清焦点还原灰框。
//! - **内容面**：set_input_text 侧表 upsert + max_len 执法 + kind 拒 +
//!   input_text 读；渲染随内容（caret 位置随文本尾）。

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, DisplayList, GlyphPos};
use berry_guiproto::{PHASE_DOWN, PHASE_UP};
use berry_ui::desc::{EditProps, InputKind, InputProps, Props};
use berry_ui::hit::PtrEvent;
use berry_ui::theme::{
    CANVAS_BG, INPUT_BG, INPUT_BORDER, INPUT_FOCUS_RING, INPUT_PLACEHOLDER, SELECT_FG,
};
use berry_ui::{Ui, UiError, ViewKind, ViewSpec};

fn paint_full(ui: &mut Ui<64>) -> DisplayList<'static> {
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] =
        Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 32].into_boxed_slice());
    let mut enc = CommandEncoder::new();
    let rep = ui.paint(scr, &mut enc);
    assert!(rep.cmds > 0);
    enc.finish()
}

fn fills(dl: &DisplayList) -> Vec<(i32, i32, i32, i32, Color)> {
    dl.iter()
        .filter_map(|c| match c {
            Cmd::FillRect { rect, paint } => Some((rect.x, rect.y, rect.w, rect.h, paint.color)),
            _ => None,
        })
        .collect()
}

/// 圆角填充序列：(x, y, w, h, radius, color)——两个变体都收（解析抗锯齿圆角：按钮的
/// 胶囊底、Chip 底、Card 的阴影与卡面、开关与滑块的轨和手柄、输入面族的圆角框）。
fn roundeds(dl: &DisplayList) -> Vec<(i32, i32, i32, i32, u32, Color)> {
    dl.iter()
        .filter_map(|c| match c {
            Cmd::FillRectRoundedA { rect, radius, color, .. } => {
                Some((rect.x, rect.y, rect.w, rect.h, *radius, *color))
            }
            Cmd::FillRectRounded { rect, radius, paint } => {
                Some((rect.x, rect.y, rect.w, rect.h, *radius, paint.color))
            }
            _ => None,
        })
        .collect()
}

fn glyphs(dl: &DisplayList) -> Vec<(u8, i32, i32)> {
    let mut out = Vec::new();
    for c in dl.iter() {
        if let Cmd::DrawGlyphRun { run } = c {
            for g in run.glyphs {
                out.push((g.ch, g.x, g.y));
            }
        }
    }
    out
}

fn pump_one(ui: &mut Ui<64>, phase: u8, x: u32, y: u32, ts: u64) {
    ui.push_pointer(PtrEvent::from_wire(phase, 1, x, y, ts, 0, 0)).unwrap();
    ui.pump_input(0);
}

fn input_scene() -> (Ui<64>, berry_ui::NodeId) {
    let mut ui = Ui::<64>::new(320, 140);
    let root = ui.root();
    let inp = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Input,
                key: 0,
                props: Props::Input(InputProps {
                    placeholder: berry_ui::TextBuf::new(b"Type here").unwrap(),
                    max_len: 16,
                    input_kind: InputKind::Text,
                }),
            },
        )
        .unwrap();
    ui.layout();
    (ui, inp)
}

// ---------- ① Input 布局 + 无焦/置焦渲染 ----------

#[test]
fn live_text_input_state_tracks_byte_caret_focus_and_removal() {
    let (mut ui, inp) = input_scene();
    let root = ui.root();
    assert!(ui.text_input_state(root).is_none());
    assert!(ui.text_input_state(inp).is_none());
    ui.set_input_text(inp, b"").unwrap();
    assert_eq!(ui.text_input_state(inp).unwrap().text, b"");
    ui.set_focus(Some(inp)).unwrap();
    let text = "应用A".as_bytes();
    ui.set_input_text(inp, text).unwrap();
    let actual = ui.text_input_state(inp).unwrap();
    assert_eq!((actual.text, actual.caret, actual.focused), (text, text.len(), true));
    assert!(ui.text_content(inp).is_none()); // 输入态不在静态 Props::Text 里。
    assert!(ui.set_input_text(inp, &[b'a'; 17]).is_err());
    assert_eq!(ui.text_input_state(inp).unwrap().text, text);
    ui.set_input_caret(inp, 5).unwrap();
    assert_eq!(ui.text_input_state(inp).unwrap().caret, 3);
    ui.set_focus(None).unwrap();
    assert!(!ui.text_input_state(inp).unwrap().focused);
    ui.remove(inp).unwrap();
    assert!(ui.text_input_state(inp).is_none());
}

#[test]
fn input_focus_ring_placeholder_and_caret() {
    let (mut ui, inp) = input_scene();
    assert_eq!(ui.bounds(inp).unwrap(), berry_ui::damage::RectI::new(0, 0, 200, 48));
    // 无焦：灰框 + placeholder。
    let dl = paint_full(&mut ui);
    let r = roundeds(&dl);
    assert!(r.contains(&(0, 0, 200, 48, 20, INPUT_BORDER)), "无焦环：{r:?}");
    assert!(r.contains(&(2, 2, 196, 44, 18, INPUT_BG)), "白底：{r:?}");
    let g = glyphs(&dl);
    assert!(
        g.iter().any(|&(c, _, _)| c == b'T'),
        "placeholder 前景：{g:?}"
    );
    // 置焦：ACCENT 环 + caret。
    ui.set_focus(Some(inp)).unwrap();
    let dl = paint_full(&mut ui);
    assert!(roundeds(&dl).contains(&(0, 0, 200, 48, 20, INPUT_FOCUS_RING)), "焦点环");
    let f = fills(&dl);
    assert!(f.contains(&(6, 16, 2, 16, INPUT_FOCUS_RING)), "caret 竖线（居中同式 +16）：{f:?}");
    // placeholder 让位 caret 同帧（空内容 placeholder 仍显——视觉共存 v1）。
    ui.set_focus(None).unwrap();
    let dl = paint_full(&mut ui);
    assert!(roundeds(&dl).contains(&(0, 0, 200, 48, 20, INPUT_BORDER)), "清焦还原灰框");
}

// ---------- ② 内容面：set_input_text + 渲染 + 掩码 ----------

#[test]
fn input_text_upsert_mask_and_limits() {
    let (mut ui, inp) = input_scene();
    // 写内容 + 置焦 → 渲染前景 + caret 随尾（caret 仅焦点态画）。
    ui.set_focus(Some(inp)).unwrap();
    ui.set_input_text(inp, b"hi").unwrap();
    let dl = paint_full(&mut ui);
    let g = glyphs(&dl);
    // 内容从文字区带左沿起排（与空内容时的光标同位），光标紧跟其后。
    assert!(g.contains(&(b'h', 6, 16)) && g.contains(&(b'i', 14, 16)), "内容前景（区带左沿起排）：{g:?}");
    let f = fills(&dl);
    assert!(f.contains(&(22, 16, 2, 16, INPUT_FOCUS_RING)), "caret 紧跟内容尾：{f:?}");
    // upsert 覆写。
    ui.set_input_text(inp, b"hey").unwrap();
    assert_eq!(ui.input_text(inp), Some(&b"hey"[..]));
    // max_len 执法（16 帽）。
    assert_eq!(
        ui.set_input_text(inp, b"aaaaaaaaaaaaaaaaa"),
        Err(UiError::NodeBad),
        "17 字节 > max_len 16 拒"
    );
    // kind 拒（对 Canvas 节点写文本）。
    let root2 = ui.root();
    let cv = ui
        .add(
            root2,
            ViewSpec {
                kind: ViewKind::Canvas,
                key: 0,
                props: Props::Canvas(berry_ui::desc::CanvasProps { paint_ops: 3 }),
            },
        )
        .unwrap();
    assert_eq!(ui.set_input_text(cv, b"x"), Err(UiError::NodeBad), "非输入 kind 拒");
}

// ---------- ③ Password 掩码 + Edit/Canvas 布局渲染 ----------

#[test]
fn password_mask_edit_canvas_layout_paint() {
    let mut ui = Ui::<64>::new(320, 400);
    let root = ui.root();
    let pw = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Input,
                key: 0,
                props: Props::Input(InputProps {
                    placeholder: berry_ui::TextBuf::new(b"pw").unwrap(),
                    max_len: 8,
                    input_kind: InputKind::Password,
                }),
            },
        )
        .unwrap();
    let ed = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Edit,
                key: 0,
                props: Props::Edit(EditProps {
                    placeholder: berry_ui::TextBuf::new(b"notes").unwrap(),
                    max_len: 64,
                    max_lines: 3,
                    readonly: false,
                }),
            },
        )
        .unwrap();
    let cv = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Canvas,
                key: 0,
                props: Props::Canvas(berry_ui::desc::CanvasProps { paint_ops: 5 }),
            },
        )
        .unwrap();
    ui.layout();
    assert_eq!(ui.bounds(pw).unwrap().w, 200);
    // Root 直子 = 全幅叠放（`_` 臂 z 序）——三件同原点叠放。
    assert_eq!(ui.bounds(ed).unwrap(), berry_ui::damage::RectI::new(0, 0, 200, 96));
    assert_eq!(ui.bounds(cv).unwrap(), berry_ui::damage::RectI::new(0, 0, 200, 200));
    // Password 掩码：内容 "abc" → 三 '*'。
    ui.set_input_text(pw, b"abc").unwrap();
    let dl = paint_full(&mut ui);
    let g = glyphs(&dl);
    assert!(g.contains(&(b'*', 6, 16)) && g.contains(&(b'*', 14, 16)) && g.contains(&(b'*', 22, 16)), "掩码三星（区带左沿起排）：{g:?}");
    assert!(!g.iter().any(|&(c, _, _)| c == b'a' && c != b'*'), "明文不显");
    // Canvas 底面。
    assert!(fills(&dl).contains(&(0, 0, 200, 200, CANVAS_BG)), "Canvas 浅底（叠放 z 序 = 后插者盖上——Canvas 最后插入在最顶）");
    // Edit placeholder。
    assert!(glyphs(&dl).iter().any(|&(c, _, _)| c == b'n'), "Edit placeholder 'notes'");
}

// ---------- ④ Click 置焦交互 ----------

#[test]
fn input_click_sets_focus() {
    let (mut ui, inp) = input_scene();
    ui.drain_damage();
    ui.wake(0);
    assert_eq!(ui.focus(), None);
    pump_one(&mut ui, PHASE_DOWN, 100, 24, 1_000_000);
    pump_one(&mut ui, PHASE_UP, 100, 24, 2_000_000);
    assert_eq!(ui.focus(), Some(inp), "Click Input → 置焦");
    // 再击幂等。
    pump_one(&mut ui, PHASE_DOWN, 100, 24, 3_000_000);
    pump_one(&mut ui, PHASE_UP, 100, 24, 4_000_000);
    assert_eq!(ui.focus(), Some(inp));
    // 焦点非输入 kind 拒。
    let root3 = ui.root();
    let btn = ui
        .add(
            root3,
            ViewSpec {
                kind: ViewKind::Button,
                key: 0,
                props: Props::Button(berry_ui::desc::ButtonProps {
                    label: berry_ui::TextBuf::new(b"OK").unwrap(),
                    style: berry_ui::desc::ButtonStyle::Filled,
                    on_tap: 0,
                }),
            },
        )
        .unwrap();
    assert_eq!(ui.set_focus(Some(btn)), Err(UiError::NodeBad), "Button 置焦拒");
}

// ---------- ⑤ remove 状态清面（B2：input_bufs/focus 随子树清） ----------

#[test]
fn remove_clears_input_bufs_and_focus() {
    let (mut ui, inp) = input_scene();
    // 双条目 + 双焦点位：inp（焦点 + 内容）与兄弟 inp2（仅内容）——
    // 删 inp 后侧表/焦点须清、兄弟条目不受牵连。
    let root = ui.root();
    let inp2 = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Input,
                key: 0,
                props: Props::Input(InputProps {
                    placeholder: berry_ui::TextBuf::new(b"two").unwrap(),
                    max_len: 8,
                    input_kind: InputKind::Text,
                }),
            },
        )
        .unwrap();
    ui.set_input_text(inp, b"one").unwrap();
    ui.set_input_text(inp2, b"two").unwrap();
    ui.set_focus(Some(inp)).unwrap();
    assert_eq!(ui.input_text(inp), Some(&b"one"[..]));
    assert_eq!(ui.focus(), Some(inp));
    ui.remove(inp).unwrap();
    assert_eq!(ui.input_text(inp), None, "被删子树条目随删（无悬挂）");
    assert_eq!(ui.focus(), None, "焦点指向被删子树 → 置 None");
    assert_eq!(ui.input_text(inp2), Some(&b"two"[..]), "兄弟条目不受牵连");
    // 槽位复用防串读：同槽新节点（gen 已推进）不继承旧内容。
    let again = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Input,
                key: 0,
                props: Props::Input(InputProps {
                    placeholder: berry_ui::TextBuf::new(b"new").unwrap(),
                    max_len: 8,
                    input_kind: InputKind::Text,
                }),
            },
        )
        .unwrap();
    assert_eq!(ui.input_text(again), None, "复用槽不串读旧内容");
    // 焦点环视觉随子树界 damage 收口（remove 后 paint 正常出帧）。
    ui.layout();
    let dl = paint_full(&mut ui);
    assert!(roundeds(&dl).contains(&(0, 0, 200, 48, 20, INPUT_BORDER)), "inp2 无焦灰框仍在");
    let _ = inp2;
}

// ---------- ⑥ 多行编辑框（点阵路径）：按区带宽换行，光标在末行文字的右沿 ----------

fn edit_scene_64() -> (Ui<64>, berry_ui::NodeId) {
    let mut ui = Ui::<64>::new(320, 400);
    let root = ui.root();
    let ed = ui
        .add(
            root,
            ViewSpec {
                kind: ViewKind::Edit,
                key: 0,
                props: Props::Edit(EditProps {
                    placeholder: berry_ui::TextBuf::new(b"notes").unwrap(),
                    max_len: 64,
                    max_lines: 3,
                    readonly: false,
                }),
            },
        )
        .unwrap();
    ui.layout();
    (ui, ed)
}

/// 画一帧，字形位置片给足（点阵路径一个字形占一格；上面那把 32 格的只够短页）。
fn paint_full_roomy(ui: &mut Ui<64>) -> DisplayList<'static> {
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] =
        Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 256].into_boxed_slice());
    let mut enc = CommandEncoder::new();
    let rep = ui.paint(scr, &mut enc);
    assert!(rep.cmds > 0);
    enc.finish()
}

/// 一行字一条点阵字形段：每段的首字形位置。
fn run_heads(dl: &DisplayList) -> Vec<(u8, i32, i32)> {
    let mut out = Vec::new();
    for c in dl.iter() {
        if let Cmd::DrawGlyphRun { run } = c {
            if let Some(first) = run.glyphs.first() {
                out.push((first.ch, first.x, first.y));
            }
        }
    }
    out
}

#[test]
fn edit_wraps_text_on_the_bitmap_path() {
    let (mut ui, ed) = edit_scene_64();
    ui.set_focus(Some(ed)).unwrap();
    // 六十个「a」每字 8 像素：区带 188 像素放得下 23 个——三行（23、23、14）。
    ui.set_input_text(ed, &[b'a'; 60]).unwrap();
    let dl = paint_full_roomy(&mut ui);
    let heads = run_heads(&dl);
    assert_eq!(heads.len(), 3, "三行、一行一段：{heads:?}");
    assert_eq!(heads[0], (b'a', 6, 12), "首行从区带左沿起、在框上沿之下 12：{heads:?}");
    assert_eq!(heads[1], (b'a', 6, 32), "次行下移 20：{heads:?}");
    assert_eq!(heads[2], (b'a', 6, 52), "第三行：{heads:?}");
    // 光标：末行文字的右沿（14 个字 × 8 像素）。
    let f = fills(&dl);
    assert!(f.contains(&(6 + 14 * 8, 52, 2, 16, INPUT_FOCUS_RING)), "caret 在末行文字右沿：{f:?}");
}

#[test]
fn edit_honours_newlines_on_the_bitmap_path() {
    let (mut ui, ed) = edit_scene_64();
    ui.set_focus(Some(ed)).unwrap();
    ui.set_input_text(ed, b"first\nsecond\n").unwrap();
    let dl = paint_full(&mut ui);
    let heads = run_heads(&dl);
    assert_eq!(heads, vec![(b'f', 6, 12), (b's', 6, 32)], "显式换行处各起一行：{heads:?}");
    // 文字以换行符结尾：光标在其后的空行行首。
    let f = fills(&dl);
    assert!(f.contains(&(6, 52, 2, 16, INPUT_FOCUS_RING)), "caret 在空行行首：{f:?}");
}
