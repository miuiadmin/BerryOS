//! 输入框里文字的落位（文字引擎在位，feature `vector`）：
//!
//! - **内容靠左**：从文字区带左沿起排——空内容时的光标就落在那里（`input_caret.rs`），
//!   敲进第一个字，文字贴着光标长出来，光标紧跟在文字右沿。
//! - **不出框**：内容比区带宽时向左让出超出的部分，露出尾段、光标照旧可见，裁进
//!   输入框内沿。占位字照旧居中，比框宽时同样裁进框里。
//! - **密码框**：显示等长的星号（一个码点一枚），光标跟着星号走。
//! - **多行编辑框**：按区带宽换行，光标在末行文字的右沿；行数多了向上卷，光标那一行
//!   留在框里。
//!
//! 整段并图与字形存储两条文字落笔路各画一遍；「不出框」另拿帧缓冲核；换行的期望值
//! 由测试自己的参照算（只认空格与显式换行、贪心装词），与落笔核里那份不共用代码。

#![cfg(feature = "vector")]

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, DisplayList, GlyphPos, MaskRef, Rect};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_text::font::Font;
use berry_ui::desc::{EditProps, InputKind, InputProps, Props, TextBuf, ViewKind, ViewSpec};
use berry_ui::theme::{INPUT_FOCUS_RING, INPUT_PLACEHOLDER, SELECT_FG};
use berry_ui::{NodeId, TextScratch, UiMain, vector::VectorText};

/// 桌面正文字库。
const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");

const W: u32 = 320;
const H: u32 = 200;
const STRIDE: usize = W as usize * 4;

/// 输入框的宽与高（组件内在尺寸）；多行编辑框同宽、96 高。
const BOX_W: i32 = 200;
const BOX_H: i32 = 48;

/// 文字区带：输入框左右各让 6 像素。
const ZONE_X: i32 = 6;
const ZONE_W: i32 = BOX_W - 12;

/// 光标最远到区带右沿（输入框右沿里 6 像素）。
const CAP: i32 = BOX_W - 6;

/// 帧缓冲的底色：整个缓冲先铺这一种字节，没被画过的像素还是它。
const UNTOUCHED: [u8; 4] = [0xEE; 4];

/// 宿主递的文字暂存区大小：过了字形存储那一路的下限（16 KiB）。
const TEXT_BYTES: usize = 32 * 1024;

/// 两条文字落笔路：先整段并图（宿主只递作画暂存区），再字形存储（宿主递落笔清单）。
const STORED: [bool; 2] = [false, true];

/// 多行编辑框：首行的行框上沿在框上沿之下 12 像素，行步进 20，一屏四行。
const EDIT_ROW0: i32 = 12;
const EDIT_STEP: i32 = 20;
const EDIT_ROWS: i32 = 4;

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn store(bytes: usize, records: usize) -> (&'static mut [u8], &'static mut [MaskRef]) {
    let b: &'static mut [u8] = Box::leak(vec![0u8; bytes].into_boxed_slice());
    let r: &'static mut [MaskRef] =
        Box::leak(vec![MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; records].into_boxed_slice());
    (b, r)
}

fn with_engine(mut ui: UiMain) -> UiMain {
    let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 0)));
    ui.set_text_engine(engine);
    assert!(ui.text_engine_present());
    ui.layout();
    ui
}

/// 一个输入框占满视口左上角，装上真字库。
fn input_scene(placeholder: &[u8], max_len: u32, kind: InputKind) -> (UiMain, NodeId) {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let inp = ui
        .add(
            root,
            vspec(
                ViewKind::Input,
                Props::Input(InputProps { placeholder: TextBuf::new(placeholder).unwrap(), max_len, input_kind: kind }),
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

/// 画一帧并交帧缓冲。`stored` = 宿主递了落笔清单（字形存储那一路）；否则只递作画
/// 暂存区（整段并图那一路）。
fn paint(ui: &mut UiMain, stored: bool) -> (DisplayList<'static>, Vec<u8>) {
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 256].into_boxed_slice());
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
        "stored={stored}: text fell back to the bitmap font: tally {:?}",
        ui.text_tally()
    );
    let desc = TextureDesc::new(W as usize, H as usize, STRIDE, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0xEE; STRIDE * H as usize];
    Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::new(LoadOp::Load, StoreOp::Store, None)).unwrap();
    (dl, fb)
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

/// 一枚字形的落点：左、上、右（不含端）。
fn glyph_boxes(dl: &DisplayList, color: Color) -> Vec<(i32, i32, i32)> {
    let mut out = Vec::new();
    for c in dl.iter() {
        match c {
            Cmd::FillMask { mask, x, y, color: k, .. } if *k == color => {
                out.push((*x, *y, x.saturating_add(i32::try_from(mask.w).unwrap_or(i32::MAX))));
            }
            Cmd::FillMasks { masks, color: k, .. } if *k == color => {
                for m in masks.iter() {
                    if m.w > 0 && m.h > 0 {
                        out.push((m.x, m.y, m.x.saturating_add(i32::from(m.w))));
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// 着 `color` 的文字按行归并：字形按上沿排队，相邻的上沿差不到 10 像素算同一行
/// （行步进 20；同一行里各字形上沿的差不到 7）。每行返 (最左, 最上, 最右不含端)。
/// 字形存储那一路会把位图框相接的连串另并成小蒙版，一条文字命令不再等于一行，
/// 所以按字形归并而不按命令。
fn segments(dl: &DisplayList, color: Color) -> Vec<(i32, i32, i32)> {
    let mut boxes = glyph_boxes(dl, color);
    boxes.sort_by_key(|b| (b.1, b.0));
    let mut rows: Vec<Vec<(i32, i32, i32)>> = Vec::new();
    for b in boxes {
        if let Some(row) = rows.last_mut() {
            if b.1 - row[0].1 < 10 {
                row.push(b);
                continue;
            }
        }
        rows.push(vec![b]);
    }
    rows.iter()
        .map(|row| {
            let x0 = row.iter().map(|b| b.0).min().unwrap();
            let y0 = row.iter().map(|b| b.1).min().unwrap();
            let x1 = row.iter().map(|b| b.2).max().unwrap();
            (x0, y0, x1)
        })
        .collect()
}

/// 清单里的命令种类序列（裁剪带框）。
fn outline(dl: &DisplayList) -> Vec<(&'static str, Option<Rect>)> {
    dl.iter()
        .map(|c| match c {
            Cmd::PushClip { rect } => ("clip", Some(*rect)),
            Cmd::PopClip => ("unclip", None),
            Cmd::FillRect { paint, .. } => (if paint.color == INPUT_FOCUS_RING { "caret" } else { "rect" }, None),
            // 焦环 = 两枚圆角填充（外框是焦环色；内沿白底另计「rounded」）。
            Cmd::FillRectRoundedA { color, .. } => (if *color == INPUT_FOCUS_RING { "ring" } else { "rounded" }, None),
            Cmd::FillRectRounded { paint, .. } => (if paint.color == INPUT_FOCUS_RING { "ring" } else { "rounded" }, None),
            Cmd::FillMask { .. } => ("mask", None),
            Cmd::FillMasks { .. } => ("masks", None),
            _ => ("other", None),
        })
        .collect()
}

fn pixel(fb: &[u8], x: usize, y: usize) -> [u8; 4] {
    let p = y * STRIDE + x * 4;
    fb[p..p + 4].try_into().unwrap()
}

/// 帧缓冲里横坐标不小于 `x0` 的像素被画过的个数（四个字节不全是底色就算画过）。
fn painted_at_or_right(fb: &[u8], x0: usize) -> usize {
    (0..H as usize)
        .flat_map(|y| (x0..W as usize).map(move |x| (x, y)))
        .filter(|&(x, y)| pixel(fb, x, y) != UNTOUCHED)
        .count()
}

/// 帧缓冲里一块矩形内着了墨的像素：既不是框底色、也不是焦环色、也不是没画过的底色。
/// `bg` 取框内文字行上方的一点，`ring` 取焦环上边。
fn ink_in(fb: &[u8], x0: usize, y0: usize, x1: usize, y1: usize, bg: [u8; 4], ring: [u8; 4]) -> usize {
    (y0..y1)
        .flat_map(|y| (x0..x1).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let p = pixel(fb, x, y);
            p != bg && p != ring && p != UNTOUCHED
        })
        .count()
}

fn width(ui: &UiMain, text: &[u8]) -> i32 {
    ui.text_width_px(text, FontSize::S8x16) as i32
}

/// 测试自己的换行参照：显式换行处必断，段内只在空格处贪心断（词本身放得下）。
/// 返回画出来的各行；文字以换行符结尾时，光标所在的那一行是空的、没有字可画。
fn reference_lines(ui: &UiMain, text: &[u8]) -> Vec<Vec<u8>> {
    let mut lines = Vec::new();
    for para in text.split(|&b| b == b'\n') {
        if para.is_empty() {
            continue;
        }
        let mut cur: Vec<u8> = Vec::new();
        for (i, word) in para.split(|&b| b == b' ').enumerate() {
            let mut cand = cur.clone();
            if i > 0 {
                cand.push(b' ');
            }
            cand.extend_from_slice(word);
            if !cur.is_empty() && width(ui, &cand) > ZONE_W {
                lines.push(core::mem::take(&mut cur));
                cur = word.to_vec();
            } else {
                cur = cand;
            }
        }
        lines.push(cur);
    }
    lines
}

/// 同一位置反复换输入框：每次都应能写入，新一代不继承前一代的内容或焦点。
#[test]
fn remove_and_replace_input_past_text_capacity() {
    let (mut ui, mut inp) = input_scene(b"", 16, InputKind::Text);
    let root = ui.root();
    let spec = vspec(
        ViewKind::Input,
        Props::Input(InputProps { placeholder: TextBuf::new(b"").unwrap(), max_len: 16, input_kind: InputKind::Text }),
    );
    for _ in 0..berry_ui::INPUT_TEXT_MAX {
        ui.set_input_text(inp, b"old").unwrap();
        ui.set_focus(Some(inp)).unwrap();
        ui.remove(inp).unwrap();
        let new = ui.add(root, spec).unwrap();
        assert_ne!(new, inp);
        assert_eq!(ui.focus(), None);
        assert_eq!(ui.input_text(inp), None);
        assert_eq!(ui.input_text(new), None);
        assert_eq!(ui.input_caret(new), None);
        inp = new;
    }
    ui.set_input_text(inp, b"W").expect("换代不应耗尽输入侧表");
    ui.set_focus(Some(inp)).unwrap();
    ui.layout();
    let (dl, _) = paint(&mut ui, false);
    assert_eq!(caret(&dl), (ZONE_X + width(&ui, b"W"), 16));
}

/// 有内容的输入框：文字从区带左沿起排，光标紧跟在文字右沿。
#[test]
fn typed_text_starts_where_the_empty_caret_sits() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(b"Type here", 16, InputKind::Text);
        ui.set_focus(Some(inp)).unwrap();
        let (dl, _) = paint(&mut ui, stored);
        let empty_caret = caret(&dl).0;
        assert_eq!(empty_caret, ZONE_X, "stored={stored}");

        ui.set_input_text(inp, b"hi").unwrap();
        let (dl, _) = paint(&mut ui, stored);
        let w = width(&ui, b"hi");
        let x = caret(&dl).0;
        assert_eq!(x - empty_caret, w, "stored={stored}: the caret moved by exactly the width of the text");
        let segs = segments(&dl, SELECT_FG);
        assert_eq!(segs.len(), 1, "stored={stored}: one text segment: {segs:?}");
        // 文字的墨迹从空内容时光标所在的地方起（字形自身可以有一两像素的左边距）。
        assert!(
            (ZONE_X..ZONE_X + 3).contains(&segs[0].0),
            "stored={stored}: text starts at {segs:?}, the empty caret was at {empty_caret}"
        );
        assert!(segs[0].2 <= x + 1, "stored={stored}: ink {segs:?} does not run past the caret {x}");
    }
}

/// 内容比区带宽：露出尾段，光标停在右沿里 10 像素，字裁进输入框内沿、不出框。
#[test]
fn long_text_shows_its_tail_inside_the_box() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(b"Type here", 64, InputKind::Text);
        ui.set_focus(Some(inp)).unwrap();
        let wide = [b'W'; 40];
        ui.set_input_text(inp, &wide).unwrap();
        let w = width(&ui, &wide);
        assert!(w > ZONE_W, "stored={stored}: forty W overflow the zone: {w}");
        let (dl, fb) = paint(&mut ui, stored);

        assert_eq!(caret(&dl).0, CAP, "stored={stored}: the caret sits at the right edge of the zone");
        let segs = segments(&dl, SELECT_FG);
        assert_eq!(segs.len(), 1, "stored={stored}: one text segment: {segs:?}");
        // 文字整体左移：行首在框外，行尾落在光标处。
        assert!(
            (segs[0].0 - (CAP - w)).abs() <= 1 && (segs[0].2 - CAP).abs() <= 2,
            "stored={stored}: the line starts off to the left and ends at the caret: {segs:?}, origin {}",
            CAP - w
        );
        // 清单：裁剪开 → 文字 → 裁剪关 → 光标。
        let o = outline(&dl);
        let texts: Vec<usize> = o.iter().enumerate().filter(|(_, (k, _))| *k == "mask" || *k == "masks").map(|(i, _)| i).collect();
        assert!(!texts.is_empty(), "stored={stored}: {o:?}");
        let (first, last) = (texts[0], texts[texts.len() - 1]);
        assert_eq!(o[first - 1], ("clip", Some(Rect { x: 2, y: 2, w: BOX_W - 4, h: BOX_H - 4 })), "stored={stored}: {o:?}");
        assert_eq!(o[last + 1].0, "unclip", "stored={stored}: {o:?}");
        // 焦环（圆角框的外框）在裁剪开之前；光标是唯一一枚焦环色的直角填充，在裁剪关之后。
        let ring_at: Vec<usize> = o.iter().enumerate().filter(|(_, (k, _))| *k == "ring").map(|(i, _)| i).collect();
        assert!(ring_at.len() == 1 && ring_at[0] < first - 1, "stored={stored}: the ring is drawn before the clip opens: {o:?}");
        let rings: Vec<usize> = o.iter().enumerate().filter(|(_, (k, _))| *k == "caret").map(|(i, _)| i).collect();
        assert!(rings.len() == 1 && rings[0] > last + 1, "stored={stored}: the caret comes after the clip closes: {o:?}");
        // 帧缓冲：框外一个像素也没画；框内靠右有字。
        assert_eq!(painted_at_or_right(&fb, BOX_W as usize), 0, "stored={stored}: nothing painted at or right of the box edge");
        assert!(
            ink_in(&fb, 168, 18, 189, 32, pixel(&fb, 100, 8), pixel(&fb, 100, 1)) > 20,
            "stored={stored}: the tail of the text is visible next to the caret"
        );
    }
}

/// 内容刚好装得下：不左移、不裁剪。
#[test]
fn text_that_fits_is_not_clipped() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(b"Type here", 64, InputKind::Text);
        ui.set_focus(Some(inp)).unwrap();
        let fits = [b'W'; 15];
        let w = width(&ui, &fits);
        assert!(w <= ZONE_W && w > ZONE_W - 8, "stored={stored}: fifteen W nearly fill the zone: {w}");
        ui.set_input_text(inp, &fits).unwrap();
        let (dl, _) = paint(&mut ui, stored);
        assert_eq!(caret(&dl).0, ZONE_X + w, "stored={stored}");
        assert!(!outline(&dl).iter().any(|(k, _)| *k == "clip"), "stored={stored}: no clip when the text fits");
    }
}

/// 密码框：显示一个码点一枚的星号，光标跟着星号走。
#[test]
fn password_caret_follows_the_stars() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(b"pw", 64, InputKind::Password);
        ui.set_focus(Some(inp)).unwrap();
        // 八个「i」很窄，八枚星号宽得多：光标跟明文走就会落在星号中间。
        ui.set_input_text(inp, b"iiiiiiii").unwrap();
        let plain_w = width(&ui, b"iiiiiiii");
        let stars_w = width(&ui, b"********");
        assert!(plain_w + 8 <= stars_w, "stored={stored}: the stars are wider than the plain text ({plain_w} vs {stars_w})");
        let (dl, _) = paint(&mut ui, stored);
        assert_eq!(caret(&dl).0, ZONE_X + stars_w, "stored={stored}");
        let segs = segments(&dl, SELECT_FG);
        assert_eq!(segs.len(), 1, "stored={stored}: {segs:?}");
        assert!((segs[0].2 - (ZONE_X + stars_w)).abs() <= 2, "stored={stored}: stars {segs:?} end at the caret");
        assert!(segs[0].2 > ZONE_X + plain_w + 6, "stored={stored}: eight stars, not the plain text");

        // 明文不出现；一个码点一枚星号（六个汉字 = 十八个字节、六枚星号）。
        ui.set_input_text(inp, "密码密码密码".as_bytes()).unwrap();
        let six = width(&ui, b"******");
        let (dl, _) = paint(&mut ui, stored);
        assert_eq!(caret(&dl).0, ZONE_X + six, "stored={stored}: six stars for six codepoints");
        let segs = segments(&dl, SELECT_FG);
        assert_eq!(segs.len(), 1, "stored={stored}: {segs:?}");
        assert!((segs[0].2 - (ZONE_X + six)).abs() <= 2, "stored={stored}: {segs:?}");
    }
}

/// 占位字比框宽：从文字起排的位置起排（置焦时让在光标后面），裁进输入框内沿、露出开头，
/// 光标照旧在左沿。
#[test]
fn wide_placeholder_is_clipped_to_the_box() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(&[b'W'; 40], 16, InputKind::Text);
        ui.set_focus(Some(inp)).unwrap();
        assert!(width(&ui, &[b'W'; 40]) > ZONE_W);
        let (dl, fb) = paint(&mut ui, stored);
        assert_eq!(caret(&dl), (ZONE_X, 16), "stored={stored}");
        assert_eq!(painted_at_or_right(&fb, BOX_W as usize), 0, "stored={stored}: the placeholder stays inside the box");
        let segs = segments(&dl, INPUT_PLACEHOLDER);
        assert_eq!(segs.len(), 1, "stored={stored}: {segs:?}");
        // 置焦：起点 = 区带左沿 + 光标 2 + 空当 6。
        assert_eq!(segs[0].0, ZONE_X + 8, "stored={stored}: the placeholder starts right after the caret: {segs:?}");
        assert!(outline(&dl).iter().any(|(k, _)| *k == "clip"), "stored={stored}: the placeholder is clipped");
    }
}

/// 多行编辑框：按区带宽换行，每行从区带左沿起排，光标在末行文字的右沿。
#[test]
fn edit_wraps_text_and_puts_the_caret_at_its_end() {
    for stored in STORED {
        let (mut ui, ed) = edit_scene(b"notes");
        ui.set_focus(Some(ed)).unwrap();
        let text = &b"alpha beta gamma delta epsilon zeta eta"[..];
        ui.set_input_text(ed, text).unwrap();
        assert!(width(&ui, text) > ZONE_W, "stored={stored}: the text needs two lines or more");
        let lines = reference_lines(&ui, text);
        assert!(lines.len() >= 2 && lines.len() <= 3, "stored={stored}: {} lines", lines.len());
        let last = lines.len() - 1;

        let (dl, fb) = paint(&mut ui, stored);
        let segs = segments(&dl, SELECT_FG);
        assert_eq!(segs.len(), lines.len(), "stored={stored}: one text segment per line: {segs:?}");
        for (i, (seg, line)) in segs.iter().zip(&lines).enumerate() {
            assert!((ZONE_X..ZONE_X + 3).contains(&seg.0), "stored={stored}: line {i} starts at the zone: {seg:?}");
            let lw = width(&ui, line);
            assert!(seg.2 <= ZONE_X + lw + 2, "stored={stored}: line {i} {seg:?} is no wider than its words ({lw})");
            assert!(seg.2 >= ZONE_X + lw - 12, "stored={stored}: line {i} {seg:?} carries its words ({lw})");
            // 每一行落在自己的行框里：最高的字形上沿在行框上沿附近。
            assert!((EDIT_ROW0 + i as i32 * EDIT_STEP - 1..=EDIT_ROW0 + i as i32 * EDIT_STEP + 4).contains(&seg.1), "stored={stored}: line {i} sits on row {i}: {seg:?}");
        }
        assert_eq!(caret(&dl), (ZONE_X + width(&ui, &lines[last]), EDIT_ROW0 + last as i32 * EDIT_STEP), "stored={stored}");
        assert_eq!(painted_at_or_right(&fb, BOX_W as usize), 0, "stored={stored}: nothing painted outside the box");
    }
}

/// 多行编辑框的行数比一屏多：向上卷，光标那一行留在框里、在最后一行。
#[test]
fn edit_scrolls_to_keep_the_caret_row_inside() {
    for stored in STORED {
        let (mut ui, ed) = edit_scene(b"notes");
        ui.set_focus(Some(ed)).unwrap();
        // 六行、宽窄各不相同：屏上头一行的宽说明卷上去的是哪几行。
        let text = &b"iiii\nWWWWWWWW\nii\nWW\niii\nW"[..];
        ui.set_input_text(ed, text).unwrap();
        let lines = reference_lines(&ui, text);
        assert_eq!(lines.len(), 6, "stored={stored}: six lines");
        let last = lines.len() - 1;
        let scrolled = last as i32 - (EDIT_ROWS - 1);

        let (dl, fb) = paint(&mut ui, stored);
        let segs = segments(&dl, SELECT_FG);
        assert_eq!(segs.len(), EDIT_ROWS as usize, "stored={stored}: four rows are on screen: {segs:?}");
        for (seg, line) in segs.iter().zip(&lines[scrolled as usize..]) {
            assert!((seg.2 - seg.0 - width(&ui, line)).abs() <= 3, "stored={stored}: {seg:?} is the line {line:?}");
        }
        assert_eq!(caret(&dl), (ZONE_X + width(&ui, &lines[last]), EDIT_ROW0 + (EDIT_ROWS - 1) * EDIT_STEP), "stored={stored}: the caret is on the last visible row");
        assert_eq!(painted_at_or_right(&fb, BOX_W as usize), 0, "stored={stored}");
    }
}

/// 多行编辑框里显式换行：换行处另起一行；文字以换行符结尾时光标在新的空行行首。
#[test]
fn edit_honours_explicit_newlines() {
    for stored in STORED {
        let (mut ui, ed) = edit_scene(b"notes");
        ui.set_focus(Some(ed)).unwrap();
        ui.set_input_text(ed, b"first\nsecond\n").unwrap();
        let (dl, _) = paint(&mut ui, stored);
        let segs = segments(&dl, SELECT_FG);
        assert_eq!(segs.len(), 2, "stored={stored}: two lines of text: {segs:?}");
        assert!(segs.iter().all(|s| (ZONE_X..ZONE_X + 3).contains(&s.0)), "stored={stored}: every line starts at the zone: {segs:?}");
        assert_eq!(caret(&dl), (ZONE_X, EDIT_ROW0 + 2 * EDIT_STEP), "stored={stored}: the caret is at the start of the empty third line");
    }
}
