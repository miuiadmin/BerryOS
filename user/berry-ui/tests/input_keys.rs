//! 键盘敲字进输入框（文字引擎在位，feature `vector`；点一下定光标那一条另在点阵路径上也走一遍）：
//!
//! - 键落进焦点输入框：可打印的字符插在光标处，光标跟着走；没有焦点输入框的键不落。
//! - 左、右、行首、行尾、退格、删除按文本里的码点走；导航键是分帧到的 ESC 序列，重组之后再成键。
//! - 回车：单行输入框返「提交」、文本不动；多行编辑框换行，上、下按列挪行。
//! - 数字框只收数字与小数点；写满不再收。
//! - 光标画在它之前那段文字的右沿；文字比框宽时露出光标附近，字不出框。
//! - 点一下输入框：光标落到离击点最近的字界上。
//!
//! 整段并图与字形存储两条文字落笔路各画一遍。

#![cfg(feature = "vector")]

use berry_gfx::cmd::{Cmd, CommandEncoder, DisplayList, GlyphPos, MaskRef};
use berry_guiproto::{PHASE_DOWN, PHASE_UP};
use berry_text::font::Font;
use berry_ui::desc::{EditProps, InputKind, InputProps, Props, TextBuf, ViewKind, ViewSpec};
use berry_ui::hit::PtrEvent;
use berry_ui::text_edit::KeyAct;
use berry_ui::{NodeId, TextScratch, UiMain, vector::VectorText};

/// 桌面正文字库。
const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");

const W: u32 = 320;
const H: u32 = 200;

/// 输入框的宽（组件内在尺寸）。
const BOX_W: i32 = 200;

/// 文字区带：输入框左右各让 6 像素。
const ZONE_X: i32 = 6;
const ZONE_W: i32 = BOX_W - 12;

/// 光标最远到区带右沿。
const CAP: i32 = BOX_W - 6;

/// 多行编辑框：首行的行框上沿在框上沿之下 12 像素，行步进 20。
const EDIT_ROW0: i32 = 12;
const EDIT_STEP: i32 = 20;

const ESC: u8 = 0x1B;
const BS: u8 = 0x08;
const ENTER: u8 = 0x0A;

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn store(bytes: usize, records: usize) -> (&'static mut [u8], &'static mut [MaskRef]) {
    let b: &'static mut [u8] = Box::leak(vec![0u8; bytes].into_boxed_slice());
    let r: &'static mut [MaskRef] =
        Box::leak(vec![MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; records].into_boxed_slice());
    (b, r)
}

fn input_scene(max_len: u32, kind: InputKind) -> (UiMain, NodeId) {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let inp = ui
        .add(
            root,
            vspec(
                ViewKind::Input,
                Props::Input(InputProps { placeholder: TextBuf::new(b"Type here").unwrap(), max_len, input_kind: kind }),
            ),
        )
        .unwrap();
    let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 0)));
    ui.set_text_engine(engine);
    ui.layout();
    (ui, inp)
}

fn edit_scene() -> (UiMain, NodeId) {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let ed = ui
        .add(
            root,
            vspec(
                ViewKind::Edit,
                Props::Edit(EditProps { placeholder: TextBuf::new(b"notes").unwrap(), max_len: 64, max_lines: 3, readonly: false }),
            ),
        )
        .unwrap();
    let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 0)));
    ui.set_text_engine(engine);
    ui.layout();
    (ui, ed)
}

/// 逐字节喂键，返每一步的结论。
fn type_bytes(ui: &mut UiMain, bytes: &[u8]) -> Vec<KeyAct> {
    let mut out = Vec::new();
    for (i, &c) in bytes.iter().enumerate() {
        out.push(ui.key_input(c, i as u64));
    }
    out
}

/// 画一帧。`stored` = 宿主递了落笔清单（字形存储那一路）；否则只递作画暂存区
/// （整段并图那一路）。
fn paint(ui: &mut UiMain, stored: bool) -> DisplayList<'static> {
    ui.drain_damage();
    ui.wake(0);
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 256].into_boxed_slice());
    let text = if stored {
        let (bytes, records) = store(32 * 1024, 512);
        TextScratch { bytes, glyphs: records }
    } else {
        let bytes: &'static mut [u8] = Box::leak(vec![0u8; 32 * 1024].into_boxed_slice());
        TextScratch { bytes, glyphs: &mut [] }
    };
    let mut enc = CommandEncoder::new();
    ui.paint_text(scr, text, &mut enc);
    enc.finish()
}

/// 光标竖线：着焦点环色、2 宽 16 高的实心矩形，恰好一条。返回它的左上角。
fn caret(dl: &DisplayList) -> (i32, i32) {
    let mut found = Vec::new();
    for c in dl.iter() {
        if let Cmd::FillRect { rect, paint } = c {
            if paint.color == berry_ui::theme::INPUT_FOCUS_RING && rect.w == 2 && rect.h == 16 {
                found.push((rect.x, rect.y));
            }
        }
    }
    assert_eq!(found.len(), 1, "exactly one caret line: {found:?}");
    found[0]
}

fn width(ui: &UiMain, text: &[u8]) -> i32 {
    ui.text_width_px(text, berry_gfx::font::FontSize::S8x16) as i32
}

/// 两条文字落笔路：先整段并图，再字形存储。
const STORED: [bool; 2] = [false, true];

/// 键落进焦点输入框；没有焦点输入框的键不落。
#[test]
fn typing_goes_into_the_focused_input() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(16, InputKind::Text);
        assert_eq!(ui.key_input(b'h', 0), KeyAct::Ignored, "stored={stored}: nothing is focused");
        assert_eq!(ui.input_text(inp), None);
        ui.set_focus(Some(inp)).unwrap();
        assert_eq!(type_bytes(&mut ui, b"hi"), vec![KeyAct::Changed, KeyAct::Changed]);
        assert_eq!((ui.input_text(inp), ui.input_caret(inp)), (Some(&b"hi"[..]), Some(2)));
        let (dl, _) = (paint(&mut ui, stored), ());
        assert_eq!(caret(&dl).0, ZONE_X + width(&ui, b"hi"), "stored={stored}: the caret follows the typed text");

        ui.set_focus(None).unwrap();
        assert_eq!(ui.key_input(b'!', 0), KeyAct::Ignored, "stored={stored}: focus cleared");
        assert_eq!(ui.input_text(inp), Some(&b"hi"[..]), "stored={stored}: the text stays");
    }
}

/// 插在光标处：左右键挪一个码点，退格抹光标前的字，删除抹光标后的字。
#[test]
fn editing_happens_at_the_caret() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(16, InputKind::Text);
        ui.set_focus(Some(inp)).unwrap();
        type_bytes(&mut ui, b"ac");
        assert_eq!(ui.set_input_caret(inp, 1), Ok(()));
        assert_eq!(ui.input_caret(inp), Some(1));
        let (dl, _) = (paint(&mut ui, stored), ());
        assert_eq!(caret(&dl).0, ZONE_X + width(&ui, b"a"), "stored={stored}: the caret was moved to the middle");
        type_bytes(&mut ui, b"b");
        assert_eq!(ui.input_text(inp), Some(&b"abc"[..]));
        assert_eq!(ui.input_caret(inp), Some(2));
        // 左、右、行首、行尾、退格、删除。
        assert_eq!(ui.key_input(ESC, 0), KeyAct::Ignored, "stored={stored}: first byte of a sequence");
        assert_eq!(ui.key_input(b'[', 1), KeyAct::Ignored, "stored={stored}: second byte of a sequence");
        assert_eq!(ui.key_input(b'D', 2), KeyAct::Changed, "stored={stored}: left arrow");
        assert_eq!(ui.input_caret(inp), Some(1));
        assert_eq!(ui.key_input(0x01, 3), KeyAct::Changed, "stored={stored}: Ctrl+A goes to the start");
        assert_eq!(ui.input_caret(inp), Some(0));
        assert_eq!(ui.key_input(0x05, 4), KeyAct::Changed, "stored={stored}: Ctrl+E goes to the end");
        assert_eq!(ui.key_input(BS, 5), KeyAct::Changed);
        assert_eq!(ui.input_text(inp), Some(&b"ab"[..]));
        assert_eq!(ui.key_input(0x01, 6), KeyAct::Changed);
        assert_eq!(type_bytes(&mut ui, &[ESC, b'[', b'3', b'~']), vec![KeyAct::Ignored, KeyAct::Ignored, KeyAct::Ignored, KeyAct::Changed]);
        assert_eq!(ui.input_text(inp), Some(&b"b"[..]), "stored={stored}: delete removes forward");
        assert_eq!(ui.input_caret(inp), Some(0));
        // 右键挪到行尾；行尾再按右键无事可做；行首退格抹掉最后一个字，再退一次无事可做。
        assert_eq!(type_bytes(&mut ui, &[ESC, b'[', b'C']), vec![KeyAct::Ignored, KeyAct::Ignored, KeyAct::Changed], "stored={stored}: right arrow");
        assert_eq!(type_bytes(&mut ui, &[ESC, b'[', b'C']), vec![KeyAct::Ignored, KeyAct::Ignored, KeyAct::Ignored], "stored={stored}: already at the end");
        assert_eq!(ui.input_caret(inp), Some(1));
        assert_eq!(ui.key_input(BS, 7), KeyAct::Changed);
        assert_eq!(ui.input_text(inp), Some(&b""[..]), "stored={stored}");
        assert_eq!(ui.key_input(BS, 8), KeyAct::Ignored, "stored={stored}: nothing before the caret");
        assert_eq!(ui.input_text(inp), Some(&b""[..]));
    }
}

/// 回车：单行输入框返「提交」、文本不动；多行编辑框换行，上下键按列挪行。
#[test]
fn enter_submits_or_breaks_the_line() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(16, InputKind::Text);
        ui.set_focus(Some(inp)).unwrap();
        type_bytes(&mut ui, b"hi");
        assert_eq!(ui.key_input(ENTER, 0), KeyAct::Submitted, "stored={stored}");
        assert_eq!(ui.input_text(inp), Some(&b"hi"[..]));

        let (mut ui, ed) = edit_scene();
        ui.set_focus(Some(ed)).unwrap();
        type_bytes(&mut ui, b"ab\ncd");
        assert_eq!(ui.input_text(ed), Some(&b"ab\ncd"[..]), "stored={stored}: Enter breaks the line");
        assert_eq!(ui.input_caret(ed), Some(5));
        // 上：到上一行的同一列（第二行只有两个字母，列 2 停在行尾）。
        assert_eq!(type_bytes(&mut ui, &[ESC, b'[', b'A']), vec![KeyAct::Ignored, KeyAct::Ignored, KeyAct::Changed]);
        assert_eq!(ui.input_caret(ed), Some(2));
        let (dl, _) = (paint(&mut ui, stored), ());
        assert_eq!(caret(&dl), (ZONE_X + width(&ui, b"ab"), EDIT_ROW0), "stored={stored}: the caret is on the first row");
        // 下：回到第二行行尾。
        assert_eq!(type_bytes(&mut ui, &[ESC, b'[', b'B']), vec![KeyAct::Ignored, KeyAct::Ignored, KeyAct::Changed]);
        assert_eq!(caret(&paint(&mut ui, stored)), (ZONE_X + width(&ui, b"cd"), EDIT_ROW0 + EDIT_STEP), "stored={stored}");
    }
}

/// 数字框只收数字与小数点；写满不再收。
#[test]
fn number_field_and_max_len() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(4, InputKind::Number);
        ui.set_focus(Some(inp)).unwrap();
        let acts = type_bytes(&mut ui, b"1a2.5");
        assert_eq!(acts, vec![KeyAct::Changed, KeyAct::Ignored, KeyAct::Changed, KeyAct::Changed, KeyAct::Changed]);
        assert_eq!(ui.input_text(inp), Some(&b"12.5"[..]), "stored={stored}");
        assert_eq!(ui.key_input(b'9', 0), KeyAct::Ignored, "stored={stored}: four bytes is the cap");
        assert_eq!(ui.input_text(inp), Some(&b"12.5"[..]));
    }
}

/// 光标在宽内容的开头、中段、末尾：光标都在框里看得见，字不出框。
#[test]
fn caret_stays_visible_in_a_wide_input() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(64, InputKind::Text);
        ui.set_focus(Some(inp)).unwrap();
        let wide = [b'W'; 40];
        ui.set_input_text(inp, &wide).unwrap();
        let w = width(&ui, &wide);
        assert!(w > ZONE_W);

        assert_eq!(caret(&paint(&mut ui, stored)).0, CAP, "stored={stored}: caret at the end sits at the right edge of the zone");
        ui.set_input_caret(inp, 0).unwrap();
        let dl = paint(&mut ui, stored);
        assert_eq!(caret(&dl).0, ZONE_X, "stored={stored}: caret at the start sits at the left edge");
        assert!(dl.iter().any(|c| matches!(c, Cmd::PushClip { .. })), "stored={stored}: the overflowing text is clipped");
        let half = width(&ui, &wide[..20]);
        assert!(half > ZONE_W, "stored={stored}: the first half already overflows: {half}");
        ui.set_input_caret(inp, 20).unwrap();
        assert_eq!(caret(&paint(&mut ui, stored)).0, CAP, "stored={stored}: a caret past the first view rides the right edge");
    }
}

/// 点一下输入框：光标落到离击点最近的字界上；接着敲的字插在那里。
#[test]
fn tapping_places_the_caret() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(16, InputKind::Text);
        ui.set_input_text(inp, b"hello").unwrap();
        let (x, y) = (ZONE_X + width(&ui, b"hel") + 1, 24);
        for phase in [PHASE_DOWN, PHASE_UP] {
            ui.push_pointer(PtrEvent::from_wire(phase, 0, x as u32, y, 1_000_000, 0, 0)).unwrap();
            ui.pump_input(0);
        }
        assert_eq!(ui.focus(), Some(inp), "stored={stored}: the tap focuses the box");
        assert_eq!(ui.input_caret(inp), Some(3), "stored={stored}: the caret is nearest to the tap");
        let _ = ui.take_events();
        type_bytes(&mut ui, b"X");
        assert_eq!(ui.input_text(inp), Some(&b"helXlo"[..]), "stored={stored}");
    }
}

/// 密码框：显示的是星号，光标跟着星号走（左右键一步一枚）。
#[test]
fn password_caret_follows_the_stars() {
    for stored in STORED {
        let (mut ui, inp) = input_scene(16, InputKind::Password);
        ui.set_focus(Some(inp)).unwrap();
        type_bytes(&mut ui, b"ab");
        assert_eq!(caret(&paint(&mut ui, stored)).0, ZONE_X + width(&ui, b"**"), "stored={stored}");
        type_bytes(&mut ui, &[ESC, b'[', b'D']);
        assert_eq!(ui.input_caret(inp), Some(1));
        assert_eq!(caret(&paint(&mut ui, stored)).0, ZONE_X + width(&ui, b"*"), "stored={stored}");
        assert_eq!(ui.key_input(BS, 0), KeyAct::Changed);
        assert_eq!(ui.input_text(inp), Some(&b"b"[..]));
    }
}

/// 换了焦点，新焦点的键序列从头收：别处收到一半的序列不带进来。
#[test]
fn a_half_received_sequence_does_not_cross_a_focus_change() {
    let (mut ui, inp) = input_scene(16, InputKind::Text);
    let root = ui.root();
    let other = ui
        .add(root, vspec(ViewKind::Input, Props::Input(InputProps { placeholder: TextBuf::new(b"two").unwrap(), max_len: 8, input_kind: InputKind::Text })))
        .unwrap();
    ui.layout();
    ui.set_focus(Some(inp)).unwrap();
    type_bytes(&mut ui, b"a");
    assert_eq!(ui.key_input(ESC, 0), KeyAct::Ignored, "half of a sequence");
    ui.set_focus(Some(other)).unwrap();
    ui.set_focus(Some(inp)).unwrap();
    assert_eq!(ui.key_input(b'[', 1), KeyAct::Changed, "after a focus change the stale half-sequence is forgotten: this byte is a character");
    assert_eq!(ui.input_text(inp), Some(&b"a["[..]));
    assert_eq!(ui.input_caret(inp), Some(2), "the character went in where the first box's caret had been left");
}

/// 编辑框的属性进到编辑的约束里：只读的编辑框什么键都不落（程序写内容照旧）；行数帽到了不再换行，别的键照常。
#[test]
fn edit_props_reach_the_editing() {
    let mut ui = UiMain::new(W, H);
    let root = ui.root();
    let ro = ui
        .add(root, vspec(ViewKind::Edit, Props::Edit(EditProps { placeholder: TextBuf::new(b"ro").unwrap(), max_len: 64, max_lines: 0, readonly: true })))
        .unwrap();
    let two = ui
        .add(root, vspec(ViewKind::Edit, Props::Edit(EditProps { placeholder: TextBuf::new(b"two").unwrap(), max_len: 64, max_lines: 2, readonly: false })))
        .unwrap();
    ui.layout();
    ui.set_focus(Some(ro)).unwrap();
    assert_eq!(type_bytes(&mut ui, b"a\x08\n"), vec![KeyAct::Ignored, KeyAct::Ignored, KeyAct::Ignored]);
    assert_eq!(ui.input_text(ro), None, "a readonly box takes no entry from the keyboard");
    ui.set_input_text(ro, b"set by the app").unwrap();
    assert_eq!(type_bytes(&mut ui, b"x"), vec![KeyAct::Ignored]);
    assert_eq!((ui.input_text(ro), ui.input_caret(ro)), (Some(&b"set by the app"[..]), Some(14)));
    ui.set_focus(Some(two)).unwrap();
    assert_eq!(type_bytes(&mut ui, b"a\nb\n"), vec![KeyAct::Changed, KeyAct::Changed, KeyAct::Changed, KeyAct::Ignored]);
    assert_eq!(ui.input_text(two), Some(&b"a\nb"[..]), "two lines is the cap");
    assert_eq!(type_bytes(&mut ui, b"c"), vec![KeyAct::Changed]);
    assert_eq!(ui.input_text(two), Some(&b"a\nbc"[..]));
}

/// 还没有内容的输入框上先按方向键：序列分几节到，一节都不当成字符，框还是空的；之后敲的字照常落。
#[test]
fn arrows_on_an_untouched_box_type_nothing() {
    let (mut ui, inp) = input_scene(16, InputKind::Text);
    ui.set_focus(Some(inp)).unwrap();
    assert_eq!(ui.input_text(inp), None);
    for seq in [[ESC, b'[', b'D'], [ESC, b'[', b'C'], [ESC, b'[', b'A'], [ESC, b'[', b'B'], [ESC, b'[', b'H'], [ESC, b'[', b'F']] {
        assert_eq!(type_bytes(&mut ui, &seq), vec![KeyAct::Ignored; 3], "{seq:?}");
        assert_eq!(ui.input_text(inp).unwrap_or(&b""[..]), b"", "{seq:?}: the box stays empty");
        assert_eq!(ui.input_caret(inp), Some(0));
    }
    assert_eq!(type_bytes(&mut ui, &[ESC, b'[', b'3', b'~']), vec![KeyAct::Ignored; 4], "delete on an empty box");
    assert_eq!(type_bytes(&mut ui, b"ok"), vec![KeyAct::Changed, KeyAct::Changed]);
    assert_eq!(ui.input_text(inp), Some(&b"ok"[..]));
}
