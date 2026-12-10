//! 输入框光标的横坐标在文字引擎在位时怎么取（feature `vector`）：内容为空时光标
//! 落在文字区带的左沿，不落在居中占位字的中间；占位字照旧在区带里水平居中。
//!
//! 有内容时文字与光标的落位（靠左起排、不出框、密码框、多行编辑框）在 `input_text.rs`。
//!
//! 钉的是引擎那一路：`UiMain::paint_text` 把装上的文字引擎递给落笔。`UiMain::paint`
//! 递的是「没有引擎」，走点阵——那一路空内容的光标本来就在左沿（widgets5.rs）。
//! 整段并图与字形存储两条文字落笔路各画一遍：光标位置不随文字走哪一路变。

#![cfg(feature = "vector")]

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, DisplayList, GlyphPos, MaskRef};
use berry_text::font::Font;
use berry_ui::desc::{EditProps, InputKind, InputProps, Props, TextBuf, ViewKind, ViewSpec};
use berry_ui::theme::{INPUT_FOCUS_RING, INPUT_PLACEHOLDER};
use berry_ui::{NodeId, TextScratch, UiMain, vector::VectorText};

/// 桌面正文字库。
const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");

const W: u32 = 320;
const H: u32 = 200;

/// 输入框的宽与高（组件内在尺寸）。
const BOX_W: i32 = 200;
const BOX_H: i32 = 48;

/// 文字区带：输入框左右各让 6 像素。
const ZONE_X: i32 = 6;
const ZONE_W: i32 = BOX_W - 12;

/// 宿主递的文字暂存区大小：过了字形存储那一路的下限（16 KiB）。
const TEXT_BYTES: usize = 32 * 1024;

/// 两条文字落笔路：先整段并图（宿主只递作画暂存区），再字形存储（宿主递落笔清单）。
const STORED: [bool; 2] = [false, true];

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn store(bytes: usize, records: usize) -> (&'static mut [u8], &'static mut [MaskRef]) {
    let b: &'static mut [u8] = Box::leak(vec![0u8; bytes].into_boxed_slice());
    let r: &'static mut [MaskRef] =
        Box::leak(vec![MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; records].into_boxed_slice());
    (b, r)
}

/// 一个输入框占满视口左上角，装上真字库。
fn input_scene(placeholder: &[u8], max_len: u32) -> (UiMain, NodeId) {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let inp = ui
        .add(
            root,
            vspec(
                ViewKind::Input,
                Props::Input(InputProps {
                    placeholder: TextBuf::new(placeholder).unwrap(),
                    max_len,
                    input_kind: InputKind::Text,
                }),
            ),
        )
        .unwrap();
    (with_engine(ui), inp)
}

/// 一个多行编辑框占满视口左上角，装上真字库。
fn edit_scene(placeholder: &[u8]) -> (UiMain, NodeId) {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let ed = ui
        .add(
            root,
            vspec(
                ViewKind::Edit,
                Props::Edit(EditProps {
                    placeholder: TextBuf::new(placeholder).unwrap(),
                    max_len: 64,
                    max_lines: 3,
                    readonly: false,
                }),
            ),
        )
        .unwrap();
    (with_engine(ui), ed)
}

fn with_engine(mut ui: UiMain) -> UiMain {
    let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 0)));
    ui.set_text_engine(engine);
    assert!(ui.text_engine_present());
    ui.layout();
    ui
}

/// 画一帧。`stored` = 宿主递了落笔清单（字形存储那一路）；否则只递作画暂存区
/// （整段并图那一路）。
fn paint(ui: &mut UiMain, stored: bool) -> DisplayList<'static> {
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 64].into_boxed_slice());
    let text = if stored {
        let (bytes, records) = store(TEXT_BYTES, 512);
        TextScratch { bytes, glyphs: records }
    } else {
        let bytes: &'static mut [u8] = Box::leak(vec![0u8; TEXT_BYTES].into_boxed_slice());
        TextScratch { bytes, glyphs: &mut [] }
    };
    let mut enc = CommandEncoder::new();
    let rep = ui.paint_text(scr, text, &mut enc);
    assert!(rep.cmds > 0);
    let dl = enc.finish();
    // 文字走的是引擎：清单里没有点阵字形段。
    assert!(
        !dl.iter().any(|c| matches!(c, Cmd::DrawGlyphRun { .. })),
        "stored={stored}: text fell back to the bitmap font: tally {:?} cmds {:?}",
        ui.text_tally(),
        kinds(&dl)
    );
    dl
}

/// 清单里的命令种类序列。
fn kinds(dl: &DisplayList) -> Vec<&'static str> {
    dl.iter()
        .map(|c| match c {
            Cmd::FillRect { .. } => "rect",
            Cmd::FillMask { .. } => "mask",
            Cmd::FillMasks { .. } => "masks",
            Cmd::DrawGlyphRun { .. } => "bitmap",
            Cmd::PushClip { .. } => "clip",
            Cmd::PopClip => "unclip",
            Cmd::Present { .. } => "present",
            _ => "other",
        })
        .collect()
}

/// 光标竖线：着焦点环色、2 宽 16 高的实心矩形，恰好一条（焦点环四边是 200×2
/// 或 2×(高−4)）。返回它的左上角。
fn caret(dl: &DisplayList) -> (i32, i32) {
    let mut found: Vec<(i32, i32)> = Vec::new();
    for c in dl.iter() {
        if let Cmd::FillRect { rect, paint } = c {
            if paint.color == INPUT_FOCUS_RING && rect.w == 2 && rect.h == 16 {
                found.push((rect.x, rect.y));
            }
        }
    }
    assert_eq!(found.len(), 1, "exactly one caret line: {found:?}");
    found[0]
}

/// 着 `color` 的实心矩形与文字蒙版合起来的横向范围（最左、最右不含端）；一个
/// 都没有返回 `None`。蒙版按落点框算，不带覆盖率。
fn x_extent(dl: &DisplayList, color: Color) -> Option<(i32, i32)> {
    let mut lo = i32::MAX;
    let mut hi = i32::MIN;
    let mut span = |x: i32, w: i32| {
        if w > 0 {
            lo = lo.min(x);
            hi = hi.max(x + w);
        }
    };
    for c in dl.iter() {
        match c {
            Cmd::FillRect { rect, paint } if paint.color == color => span(rect.x, rect.w),
            Cmd::FillMask { mask, x, color: k, .. } if *k == color => {
                span(*x, i32::try_from(mask.w).unwrap_or(i32::MAX));
            }
            Cmd::FillMasks { masks, color: k, .. } if *k == color => {
                for m in masks.iter() {
                    span(m.x, i32::from(m.w));
                }
            }
            _ => {}
        }
    }
    (lo < hi).then_some((lo, hi))
}

/// 着 `color` 的一段文字走了哪条落笔路：返回（整段并图的命令数，字形存储的
/// 命令数），两条加起来为零 = 这种颜色一个字也没画。
fn text_paths(dl: &DisplayList, color: Color) -> (usize, usize) {
    let mut merged = 0;
    let mut stored = 0;
    for c in dl.iter() {
        match c {
            Cmd::FillMask { color: k, .. } if *k == color => merged += 1,
            Cmd::FillMasks { color: k, .. } if *k == color => stored += 1,
            _ => {}
        }
    }
    (merged, stored)
}

/// 这一种颜色的文字只走了 `stored` 对应的那一条落笔路。
fn on_one_path(dl: &DisplayList, color: Color, stored: bool) {
    let got = text_paths(dl, color);
    assert_eq!(got, if stored { (0, 1) } else { (1, 0) }, "path for {color:?}");
}

/// 占位字离光标的空当（置焦的空框里占位字让在光标后面）。
const PLACEHOLDER_GAP: i32 = 6;

/// 一段靠左的占位字：从光标后面起（区带左沿 + 光标 2 + 空当 6），右端不出区带。
fn after_caret(dl: &DisplayList, color: Color, what: &str) -> (i32, i32) {
    let (lo, hi) = x_extent(dl, color).unwrap_or_else(|| panic!("{what} painted"));
    assert!(hi <= ZONE_X + ZONE_W, "{what} {lo}..{hi} inside the zone");
    // 蒙版框的左沿可能比落笔点多 1 像素（首字形的左空当）。
    assert!((lo - (ZONE_X + 2 + PLACEHOLDER_GAP)).abs() <= 1, "{what} {lo}..{hi} starts right after the caret");
    (lo, hi)
}

/// 内容为空的输入框：光标在文字区带左沿，占位字从文字起排的位置靠左、让在光标后面，两者不叠。
#[test]
fn empty_input_caret_sits_at_the_left_edge() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(b"Type here", 16);
        let b = ui.bounds(inp).unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (0, 0, BOX_W, BOX_H));
        ui.set_focus(Some(inp)).unwrap();
        let dl = paint(&mut ui, stored);
        let tag = format!("stored={stored}");
        assert_eq!(caret(&dl), (ZONE_X, (BOX_H - 16) / 2), "{tag}");
        on_one_path(&dl, INPUT_PLACEHOLDER, stored);
        after_caret(&dl, INPUT_PLACEHOLDER, "placeholder");
    }
}

/// 内容为空的多行编辑框同一条：光标在文字区带左沿（首行的竖位照旧），占位字靠左、让在光标后面。
#[test]
fn empty_edit_caret_sits_at_the_left_edge() {
    for stored in STORED {
        let (mut ui, ed) = edit_scene(b"notes");
        let b = ui.bounds(ed).unwrap();
        assert_eq!((b.x, b.y, b.w, b.h), (0, 0, BOX_W, 96));
        ui.set_focus(Some(ed)).unwrap();
        let dl = paint(&mut ui, stored);
        let tag = format!("stored={stored}");
        // 文字带高 40：(40 − 16) / 2 = 12。
        assert_eq!(caret(&dl), (ZONE_X, 12), "{tag}");
        on_one_path(&dl, INPUT_PLACEHOLDER, stored);
        after_caret(&dl, INPUT_PLACEHOLDER, "placeholder");
    }
}

/// 没有占位字的空输入框：光标同在左沿。
#[test]
fn empty_input_without_placeholder_caret_sits_at_the_left_edge() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(b"", 16);
        ui.set_focus(Some(inp)).unwrap();
        let dl = paint(&mut ui, stored);
        assert_eq!(caret(&dl), (ZONE_X, 16), "stored={stored}");
        assert!(x_extent(&dl, INPUT_PLACEHOLDER).is_none());
    }
}
