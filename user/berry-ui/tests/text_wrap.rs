//! L5 首刀：显式 opt-in 的 Text 按**父容器内宽**贪心断行——节点 w = min(最宽行, 可用宽)、
//! h = 行数 × 行高；paint 逐行发射；父宽变化自动重测；关掉回到单行。
use berry_gfx::cmd::{Cmd, Color, CommandEncoder, GlyphPos};
use berry_ui::damage::RectI;
use berry_gfx::font::FontSize;
use berry_ui::desc::{ColProps, Props, RectProps, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::{NodeId, Ui, UiError};

fn text(bytes: &[u8]) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps {
            text: TextBuf::new(bytes).unwrap(),
            style: TextStyle { fg: Color { r: 9, g: 9, b: 9 }, bg: None, scale: FontSize::S8x16, px_size: 0 },
        }),
    }
}
fn col(w: Option<u32>) -> ViewSpec {
    ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w, h: None, cross: CrossAlign::Stretch }) }
}
fn b(ui: &Ui<32>, n: NodeId) -> RectI {
    ui.bounds(n).unwrap()
}

#[test]
fn wrap_splits_long_text_and_paints_one_run_per_row() {
    let mut ui = Ui::<32>::new(200, 200);
    let root = ui.root();
    let c = ui.add(root, col(Some(120))).unwrap();
    let t = ui.add(c, text(b"hello wrapping world")).unwrap();
    assert!(!ui.text_wrap(t));
    ui.layout();
    let single = b(&ui, t);
    // 无换行：盒 = min(固有 160, 父 120)——BoxConstraints 向下投影（L5 §2）；绘制尾省略。
    assert_eq!((single.w, single.h), (120, 16), "no wrap: box clamps to the parent width");
    let mut enc0 = CommandEncoder::new();
    let mut sc0 = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let _ = ui.render_frame(0, &mut sc0, &mut enc0);
    let cmds0: Vec<String> = enc0
        .finish()
        .iter()
        .map(|c| match c {
            Cmd::DrawGlyphRun { run } => format!("run {}@{}", run.glyphs.len(), run.glyphs[0].x),
            Cmd::PushClip { .. } => "clip".to_string(),
            Cmd::PopClip => "unclip".to_string(),
            _ => "_".to_string(),
        })
        .collect();
    // 预算 120 − 24（"..."）= 96 → 12 字符前缀 + "..."@96；整段裁到盒（PushClip/PopClip）。
    assert!(cmds0.contains(&"clip".to_string()) && cmds0.contains(&"run 12@0".to_string()) && cmds0.contains(&"run 3@96".to_string()), "ellipsis: {cmds0:?}");
    assert!(cmds0.iter().any(|c| c == "unclip"), "clip popped: {cmds0:?}");
    ui.set_text_wrap(t, true).unwrap();
    assert!(ui.text_wrap(t));
    ui.layout();
    let r = b(&ui, t);
    assert_eq!((r.w, r.h), (120, 32), "wrapped into two rows: {r:?}");
    assert_eq!(ui.text_rows(t), Some(2));
    let mut enc = CommandEncoder::new();
    let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let out = ui.render_frame(0, &mut scratch, &mut enc);
    assert!(out.drew);
    let runs: Vec<(i32, i32, usize)> = enc
        .finish()
        .iter()
        .filter_map(|c| match c {
            Cmd::DrawGlyphRun { run } => Some((run.glyphs[0].x, run.glyphs[0].y, run.glyphs.len())),
            _ => None,
        })
        .collect();
    // 行 0 = "hello wrapping"（15 字节）、断点空格不进任何一行、行 1 = "world"（5 字节）在 y = 16。
    assert_eq!(runs, vec![(0, 0, 15), (0, 16, 5)], "one glyph run per row");
}

#[test]
fn wrap_follows_parent_width_and_switches_off() {
    let mut ui = Ui::<32>::new(200, 200);
    let root = ui.root();
    let c = ui.add(root, col(Some(120))).unwrap();
    let t = ui.add(c, text(b"hello wrapping world")).unwrap();
    ui.set_text_wrap(t, true).unwrap();
    ui.layout();
    assert_eq!(ui.text_rows(t), Some(2));
    // 父变窄 → 重测成 3 行（"hello " | "wrapping" | " world"），高 48。
    ui.set_props(c, col(Some(60)).props).unwrap();
    ui.layout();
    let r = b(&ui, t);
    // 节点 w = 最宽一行（"wrapping" 56），不撑满父宽。
    assert_eq!((r.w, r.h, ui.text_rows(t)), (56, 48, Some(3)), "re-wrapped after the parent narrowed: {r:?}");
    // 文本变化 → 重测（"hi there" 64px > 60 → "hi" | "there" 两行，w = 最宽行 40）。
    let mut short = text(b"hi there");
    if let Props::Text(p) = &mut short.props {
        p.text = TextBuf::new(b"hi there").unwrap();
    }
    ui.set_props(t, short.props).unwrap();
    ui.layout();
    let r = b(&ui, t);
    assert_eq!((r.w, r.h, ui.text_rows(t)), (40, 32, Some(2)), "text change re-wraps: {r:?}");
    // 关掉换行 → 单行内在尺寸。
    ui.set_text_wrap(t, false).unwrap();
    assert!(!ui.text_wrap(t));
    ui.layout();
    let r = b(&ui, t);
    // 关掉换行：单行，盒夹到父宽 60（"hi there" 固有 64 → 尾省略 "hi ..."）。
    assert_eq!((r.w, r.h), (60, 16), "wrap off: single line clamped to the parent: {r:?}");
    let mut enc1 = CommandEncoder::new();
    let mut sc1 = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let _ = ui.render_frame(0, &mut sc1, &mut enc1);
    let runs1: Vec<(i32, usize)> = enc1
        .finish()
        .iter()
        .filter_map(|c| match c {
            Cmd::DrawGlyphRun { run } => Some((run.glyphs[0].x, run.glyphs.len())),
            _ => None,
        })
        .collect();
    assert_eq!(runs1, vec![(0, 4), (32, 3)], "hi + ... inside 60px: {runs1:?}");
}

#[test]
fn set_text_wrap_rejects_non_text_nodes() {
    let mut ui = Ui::<32>::new(200, 200);
    let root = ui.root();
    let c = ui.add(root, col(None)).unwrap();
    assert!(matches!(ui.set_text_wrap(c, true), Err(UiError::BadParent)));
    assert!(matches!(ui.set_text_wrap(root, true), Err(UiError::BadParent)));
}

/// 挤窄的按钮：盒夹到父宽 60（背景随盒收缩），标签尾省略 "A ve..." 并裁到按钮盒——此前
/// 按钮盒取标签固有宽压过父、标签字形从 x0 起直接画出去。
#[test]
fn button_label_ellipsizes_when_squeezed() {
    use berry_ui::desc::{ButtonProps, ButtonStyle};
    let mut ui = Ui::<32>::new(400, 200);
    let root = ui.root();
    let c = ui.add(root, col(Some(60))).unwrap();
    let btn = ui.add(
        c,
        ViewSpec {
            kind: ViewKind::Button,
            key: 0,
            props: Props::Button(ButtonProps { label: TextBuf::new(b"A very long button label").unwrap(), style: ButtonStyle::Filled, on_tap: 0 }),
        },
    )
    .unwrap();
    ui.layout();
    let r = b(&ui, btn);
    assert_eq!((r.w, r.h), (60, 48), "button box clamps to the parent width: {r:?}");
    let mut enc = CommandEncoder::new();
    let mut scratch = [GlyphPos { ch: 0, x: 0, y: 0 }; 64];
    let _ = ui.render_frame(0, &mut scratch, &mut enc);
    let cmds: Vec<String> = enc
        .finish()
        .iter()
        .map(|c| match c {
            Cmd::DrawGlyphRun { run } => format!("run {}@{}", run.glyphs.len(), run.glyphs[0].x),
            Cmd::PushClip { .. } => "clip".to_string(),
            Cmd::PopClip => "unclip".to_string(),
            _ => "_".to_string(),
        })
        .collect();
    let clipped = |from: usize| -> bool {
        let open = cmds[from..].iter().position(|c| c == "clip");
        let close = cmds[from..].iter().position(|c| c == "unclip");
        matches!((open, close), (Some(o), Some(c)) if o < c)
    };
    assert!(clipped(0), "label emission is clipped to the button box: {cmds:?}");
    assert!(cmds.contains(&"run 4@0".to_string()) && cmds.contains(&"run 3@32".to_string()), "A ve + ... inside 60px: {cmds:?}");
}

/// `w: None` 的 Row（内容自适应）里两个宽按钮：第二个夹到剩余空间、不越过 Row 右沿
///（此前落到 Row 外）；显式 `w` 的 Row 是轨道语义（SwipePager 横向轨道）允许越出。
#[test]
fn row_without_explicit_width_keeps_children_inside() {
    use berry_ui::desc::{ButtonProps, ButtonStyle, RowProps};
    let mut ui = Ui::<32>::new(400, 200);
    let root = ui.root();
    let col = ui.add(root, col(Some(200))).unwrap();
    let row = ui.add(col, ViewSpec { kind: ViewKind::Row, key: 0, props: Props::Row(RowProps { gap: 8, w: None, h: Some(48), cross: CrossAlign::Center }) }).unwrap();
    let b1 = ui.add(row, ViewSpec { kind: ViewKind::Button, key: 0, props: Props::Button(ButtonProps { label: TextBuf::new(b"Delete everything now").unwrap(), style: ButtonStyle::Filled, on_tap: 0 }) }).unwrap();
    let b2 = ui.add(row, ViewSpec { kind: ViewKind::Button, key: 0, props: Props::Button(ButtonProps { label: TextBuf::new(b"Cancel anyway please").unwrap(), style: ButtonStyle::Text, on_tap: 0 }) }).unwrap();
    ui.layout();
    let (rr, r1, r2) = (b(&ui, row), b(&ui, b1), b(&ui, b2));
    assert_eq!(rr.w, 200, "content-sized Row takes the parent width: {rr:?}");
    assert!(r1.x + r1.w <= rr.x + rr.w, "first button inside: {r1:?}");
    assert!(r2.w == 0 || r2.x + r2.w <= rr.x + rr.w, "second button clamped to the remaining space (no bleed): {r2:?}");
    // 显式 w 的 Row = 轨道语义：子项允许越出。
    let track = ui.add(col, ViewSpec { kind: ViewKind::Row, key: 0, props: Props::Row(RowProps { gap: 0, w: Some(200), h: Some(48), cross: CrossAlign::Center }) }).unwrap();
    let p1 = ui.add(track, ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { radius: 0, bg: Color { r: 0, g: 0, b: 0 }, w: Some(200), h: Some(48) }) }).unwrap();
    let p2 = ui.add(track, ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { radius: 0, bg: Color { r: 0, g: 0, b: 0 }, w: Some(200), h: Some(48) }) }).unwrap();
    // 显式 w 的 Row 里放一个无声明宽的长 Text：夹到剩余 + 尾省略（switcher 卡片标题场景）。
    let title = ui.add(track, ViewSpec { kind: ViewKind::Text, key: 0, props: Props::Text(TextProps { text: TextBuf::new(&[b't'; 30]).unwrap(), style: TextStyle { fg: Color { r: 9, g: 9, b: 9 }, bg: None, scale: FontSize::S8x16, px_size: 0 } }) }).unwrap();
    ui.layout();
    let (r1, r2, rt) = (b(&ui, p1), b(&ui, p2), b(&ui, title));
    assert_eq!((r1.x, r2.x, r2.w), (0, 200, 200), "declared-width pages keep their width beyond the right edge (track semantics)");
    assert_eq!((rt.x, rt.w), (400, 0), "intrinsic child after the track is clamped to the (exhausted) remaining space: {rt:?}");
}
