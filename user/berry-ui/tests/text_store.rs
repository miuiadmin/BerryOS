//! 矢量文字的字形存储那一路（feature `vector`）：宿主递了字形存储区与落笔清单时，
//! 文字不再整行并成一张蒙版、不再共用一段作画暂存区——字形蒙版留在存储区里跨帧
//! 复用，一段文字一条 `FillMasks`。这里拿整段并图那一路当参照：同一棵树两种递法
//! 画出来的帧缓冲逐字节相同；文字多到整段并图装不下的页上，这一路一个字也不退
//! 点阵；存储区换过、被清过、装不下、清单不够这几种情形都退得干净（画得对）。

#![cfg(feature = "vector")]

use berry_gfx::cmd::{Cmd, Color, CommandEncoder, DisplayList, GlyphPos, MaskRef};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_text::font::Font;
use berry_ui::desc::{ButtonProps, ButtonStyle, ColProps, EditProps, InputKind, InputProps, Props, RectProps, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::{TextScratch, UiMain, vector::VectorText};

/// 仓里的桌面字库子集：ASCII 加 16 个汉字。
const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansCJKsc-Regular-Desktop-ZH.otf");

const W: usize = 640;
const H: usize = 480;
const STRIDE: usize = W * 4;
const FG: Color = Color { r: 0x10, g: 0x20, b: 0x30 };

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn text_spec(text: &str, scale: FontSize) -> ViewSpec {
    vspec(
        ViewKind::Text,
        Props::Text(TextProps { style: TextStyle { fg: FG, bg: None, scale, px_size: 0 }, text: TextBuf::new(text.as_bytes()).unwrap() }),
    )
}

/// 一行行文字加几个按钮。字距把字母拉到一起的连串（To、Yo、AV、Type、P.、Wa、f.）
/// 与汉字混排都在里面——位图框重叠的字形在这一路上单独有一段处理。
fn scene(rows: &[(FontSize, &str)], buttons: usize) -> UiMain {
    let mut ui = UiMain::new(W as u32, H as u32);
    let root = ui.root();
    let col = ui
        .add(root, vspec(ViewKind::Col, Props::Col(ColProps { gap: 4, w: None, h: None, cross: CrossAlign::Start })))
        .unwrap();
    for (scale, text) in rows {
        ui.add(col, text_spec(text, *scale)).unwrap();
    }
    for i in 0..buttons {
        ui.add(
            col,
            vspec(
                ViewKind::Button,
                Props::Button(ButtonProps {
                    label: TextBuf::new(format!("OK {i} Type").as_bytes()).unwrap(),
                    style: ButtonStyle::Filled,
                    on_tap: 0,
                }),
            ),
        )
        .unwrap();
    }
    let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 0)));
    ui.set_text_engine(engine);
    ui.layout();
    ui
}

/// 一帧画出来交帧缓冲。`scratch` 是字形位置片，`text` 是宿主递的作画暂存区。
fn shot<'a>(ui: &mut UiMain, scratch: &'a mut [GlyphPos], text: TextScratch<'a>) -> (Vec<u8>, DisplayList<'a>) {
    ui.drain_damage();
    ui.wake(0);
    let mut enc = CommandEncoder::new();
    ui.paint_text(scratch, text, &mut enc);
    let dl = enc.finish();
    let desc = TextureDesc::new(W, H, STRIDE, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0xEEu8; STRIDE * H];
    Queue::new().submit(&dl, &mut fb, &desc, &PassDescriptor::new(LoadOp::Load, StoreOp::Store, None)).unwrap();
    (fb, dl)
}

fn glyph_scratch() -> &'static mut [GlyphPos] {
    Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 4096].into_boxed_slice())
}

/// 一块够大的作画暂存区（整段并图那一路用；进程里泄一次——命令表对它的借用是
/// `'static`）。
fn merged_scratch(bytes: usize) -> &'static mut [u8] {
    Box::leak(vec![0u8; bytes].into_boxed_slice())
}

/// 字形存储区与落笔清单（各泄一次，之后每帧重递同一对）。
fn store(bytes: usize, records: usize) -> (&'static mut [u8], &'static mut [MaskRef]) {
    let b: &'static mut [u8] = Box::leak(vec![0u8; bytes].into_boxed_slice());
    let r: &'static mut [MaskRef] = Box::leak(vec![MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; records].into_boxed_slice());
    (b, r)
}

fn stored<'a>(bytes: &'a mut &'static mut [u8], records: &'a mut &'static mut [MaskRef]) -> TextScratch<'a> {
    TextScratch { bytes: &mut **bytes, glyphs: &mut **records }
}

/// 命令种类序列。
fn kinds(dl: &DisplayList<'_>) -> Vec<&'static str> {
    dl.iter()
        .map(|c| match c {
            Cmd::FillRect { .. } => "rect",
            Cmd::FillMask { .. } => "mask",
            Cmd::FillMasks { .. } => "masks",
            Cmd::DrawGlyphRun { .. } => "bitmap",
            Cmd::Present { .. } => "present",
            _ => "other",
        })
        .collect()
}

/// 命令表里文字命令的条数。
fn text_cmds(dl: &DisplayList<'_>) -> usize {
    dl.iter().filter(|c| matches!(c, Cmd::FillMask { .. } | Cmd::FillMasks { .. })).count()
}

#[test]
fn mixed_scene_second_frame_matches_first_once_glyphs_cached() {
    // 文字 + 按钮（Filled 底 + 位图标签）+ 矩形混合。首帧收集字形，次帧字形
    // 已缓存——两帧的命令种类序列、文字命令数、矩形命令数必须逐项一致。
    // 收集遍若跳过非文字编码，落笔遍的命令不受影响；本测即钉板。
    let mut ui = scene(&[(FontSize::S16x32, "Berry Type AV"), (FontSize::S8x16, "Settings 文件")], 3);
    let root = ui.root();
    ui.add(root, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: Color { r: 0x30, g: 0x60, b: 0x90 }, w: Some(80), h: Some(40), radius: 0 }))).unwrap();
    ui.layout();
    let (bytes, records) = store(64 * 1024, 256);
    let mut b = bytes;
    let mut r = records;
    let scr = glyph_scratch();
    let (fb1, dl1) = shot(&mut ui, scr, stored(&mut b, &mut r));
    let (k1, t1, r1) = (kinds(&dl1), text_cmds(&dl1), kinds(&dl1).iter().filter(|k| **k == "rect").count());
    drop(dl1);
    let (fb2, dl2) = shot(&mut ui, scr, stored(&mut b, &mut r));
    assert_eq!(k1, kinds(&dl2), "second frame command kinds must match first");
    assert_eq!(t1, text_cmds(&dl2));
    assert_eq!(fb1, fb2, "second frame pixels must match first");
    // 非文字命令确实在场（否则本测没有覆盖收集遍跳过的那部分）：三个按钮的
    // Filled 圆角底归 "other"，外加一条 "rect"。
    let other1 = k1.iter().filter(|k| **k == "other").count();
    assert!(r1 >= 1 && other1 >= 3, "need non-text cmds for contrast: kinds={k1:?}");
    assert!(t1 >= 2, "need text cmds for contrast");
}

/// 命令表里由作画暂存区承载的文字蒙版字节（`FillMask`——整段并图的整行蒙版，或
/// 这一路上重叠连串并成的小蒙版）。`FillMasks` 只引用字形存储区里已有的字节，
/// 不算在这里。
fn scratch_mask_bytes(dl: &DisplayList<'_>) -> usize {
    dl.iter().filter_map(|c| match c { Cmd::FillMask { mask, .. } => Some(mask.rows.len()), _ => None }).sum()
}

/// `FillMasks` 里的字形条数。
fn stored_glyphs(dl: &DisplayList<'_>) -> usize {
    dl.iter().filter_map(|c| match c { Cmd::FillMasks { masks, .. } => Some(masks.len()), _ => None }).sum()
}

const SAMPLE: &[(FontSize, &str)] = &[
    (FontSize::S16x32, "Berry 浏览器 Type AV To Yo"),
    (FontSize::S8x16, "Settings 文件 P. Wa f. r,"),
    (FontSize::S24x48, "AV"),
    (FontSize::S32x48, "To Yo"),
    (FontSize::S8x16, "iiii WWW 0000 1111"),
    (FontSize::S16x32, "文件 浏览器 Settings"),
];

/// 两帧第一处不同的字节与不同的像素数（断言的失败信息用）。
fn diff(a: &[u8], b: &[u8]) -> String {
    let first = (0..a.len()).find(|&i| a[i] != b[i]).unwrap_or(a.len());
    let px = (0..a.len() / 4).filter(|&p| a[p * 4..p * 4 + 4] != b[p * 4..p * 4 + 4]).count();
    format!("第一处不同的字节 {first}（像素 {}，({}, {})），不同的像素 {px}", first / 4, first / 4 % W, first / 4 / W)
}

/// `n` 行各不相同的文字。前缀里 `i` 的个数逐行变，后面的字母就落在不同的子像素
/// 相位上——每一行都带来新的字形蒙版。
fn rows_of_lines(n: usize) -> Vec<(FontSize, String)> {
    (0..n).map(|i| (FontSize::S16x32, format!("{}{i:02} 浏览器文件 Berry Type AV To Yo P.", "i".repeat(i % 11)))).collect()
}

// —— 两条路画出来的帧逐字节相同：第一帧（冷）与第二帧（热）都一样 ——
#[test]
fn stored_path_matches_the_merged_path_pixel_for_pixel() {
    let mut a = scene(SAMPLE, 3);
    let mut b = scene(SAMPLE, 3);
    let (fb_merged, dl_merged) = shot(&mut a, glyph_scratch(), TextScratch { bytes: merged_scratch(4 << 20), glyphs: &mut [] });
    let t = a.text_tally();
    assert!(t.merged > 0 && t.fallbacks == 0 && t.runs == 0, "参照的账 {t:?}");
    let (mut bytes, mut records) = store(1 << 20, 4096);
    let (fb_stored, dl_stored) = shot(&mut b, glyph_scratch(), stored(&mut bytes, &mut records));
    assert_eq!(fb_stored, fb_merged, "第一帧（现光栅全部字形）与整段并图逐字节相同：{}", diff(&fb_stored, &fb_merged));
    let t = b.text_tally();
    assert!(t.runs > 0 && t.fallbacks == 0 && t.merged == 0, "冷帧的账 {t:?}");
    let k = kinds(&dl_stored);
    assert!(!k.contains(&"bitmap"), "不走点阵");
    assert!(k.contains(&"masks"), "一段文字一条 FillMasks");
    // 命令表里只剩位图框重叠的连串各一张小蒙版（字距把字母拉到一起的那几个字
    // 形），每张只有几个字形大；没有连串的段一条命令也不带蒙版字节。
    let (bytes_merged, bytes_stored) = (scratch_mask_bytes(&dl_merged), scratch_mask_bytes(&dl_stored));
    assert!(bytes_merged > 0 && bytes_stored > 0 && bytes_stored * 5 < bytes_merged, "参照 {bytes_merged} 字节，这一路作画暂存区里 {bytes_stored} 字节");
    assert!(stored_glyphs(&dl_stored) >= 30, "绝大多数字形走 FillMasks");
    for c in dl_stored.iter() {
        if let Cmd::FillMask { mask, .. } = c {
            assert!(mask.w <= 4 * 42 + 8 && mask.h <= 64, "连串的小蒙版只有几个字形大：{}×{}", mask.w, mask.h);
        }
    }
    let (cmds_merged, cmds_stored) = (text_cmds(&dl_merged), text_cmds(&dl_stored));
    assert!(cmds_stored >= cmds_merged && cmds_stored < cmds_merged * 3, "命令数 {cmds_stored} 对 {cmds_merged}");
    // 以汉字为主的文字没有字距连串：命令表里一个蒙版字节也不带。
    let cjk: &[(FontSize, &str)] = &[
        (FontSize::S16x32, "浏览器文件设置浏览器"),
        (FontSize::S8x16, "文件设置浏览器文件"),
        (FontSize::S32x48, "浏览器文件"),
        (FontSize::S24x48, "设置浏览器文件"),
    ];
    let mut c = scene(cjk, 0);
    let (mut bytes_c, mut records_c) = store(1 << 20, 4096);
    let (fb_c, dl_c) = shot(&mut c, glyph_scratch(), stored(&mut bytes_c, &mut records_c));
    let mut d = scene(cjk, 0);
    let (fb_d, _) = shot(&mut d, glyph_scratch(), TextScratch { bytes: merged_scratch(4 << 20), glyphs: &mut [] });
    assert_eq!(fb_c, fb_d, "汉字为主的页两条路逐字节相同");
    assert_eq!(scratch_mask_bytes(&dl_c), 0, "作画暂存区里一个蒙版字节也不用");
    assert_eq!(stored_glyphs(&dl_c), 31, "三十一个汉字都在 FillMasks 里");
    assert_eq!(text_cmds(&dl_c), cjk.len(), "一段文字一条命令");
    // 第二帧：字形都在存储区里，不再写新字节；画出来的一样。
    let used = b.text_store_used();
    assert!(used > 16, "存储区用了 {used}");
    let (fb_warm, _) = shot(&mut b, glyph_scratch(), stored(&mut bytes, &mut records));
    assert_eq!(b.text_store_used(), used, "热帧不往存储区写新字节");
    assert_eq!(fb_warm, fb_merged, "第二帧与整段并图逐字节相同：{}", diff(&fb_warm, &fb_merged));
}

// —— 窄而高的段（行宽不到字高：一个窄字母、两三个字母的短标签）：整段并图那一路
// 竖向的越界检查对着行高，这些段一段也不退点阵，两条路逐字节相同 ——
#[test]
fn narrow_tall_text_matches_on_both_paths() {
    let short: &[(FontSize, &str)] = &[
        (FontSize::S8x16, "h"),
        (FontSize::S8x16, "l"),
        (FontSize::S8x16, "hi"),
        (FontSize::S8x16, "il"),
        (FontSize::S8x16, "in"),
        (FontSize::S16x32, "hl"),
        (FontSize::S16x32, "rn"),
        (FontSize::S16x32, "OK"),
        (FontSize::S24x48, "Go"),
        (FontSize::S32x48, "Wi"),
    ];
    let mut a = scene(short, 0);
    let (fb_merged, dl_merged) =
        shot(&mut a, glyph_scratch(), TextScratch { bytes: merged_scratch(64 << 10), glyphs: &mut [] });
    let t = a.text_tally();
    assert!(t.merged == short.len() as u64 && t.fallbacks == 0, "参照的账 {t:?}：一段一条蒙版，一段也不退");
    assert!(kinds(&dl_merged).iter().all(|k| *k != "bitmap"), "整段并图不走点阵");
    let mut b = scene(short, 0);
    let (mut bytes, mut records) = store(1 << 20, 4096);
    let (fb_stored, dl_stored) = shot(&mut b, glyph_scratch(), stored(&mut bytes, &mut records));
    let t = b.text_tally();
    assert!(t.runs > 0 && t.fallbacks == 0 && t.merged == 0, "字形存储的账 {t:?}");
    assert!(kinds(&dl_stored).iter().all(|k| *k != "bitmap"), "字形存储不走点阵");
    assert_eq!(fb_stored, fb_merged, "两条路逐字节相同：{}", diff(&fb_stored, &fb_merged));
    assert!(fb_merged.iter().any(|&p| p != 0xEE), "字画出来了");
}

// —— 文字多到整段并图装不下的页：32 KiB 的暂存区退点阵，字形存储那一路一个字不退 ——
#[test]
fn text_heavy_page_never_falls_back_to_bitmap() {
    let lines = rows_of_lines(48);
    let rows: Vec<(FontSize, &str)> = lines.iter().map(|(s, t)| (*s, t.as_str())).collect();
    let mut small = scene(&rows, 0);
    let (fb_small, dl_small) = shot(&mut small, glyph_scratch(), TextScratch { bytes: merged_scratch(32 * 1024), glyphs: &mut [] });
    assert!(small.text_tally().fallbacks > 0, "前提：这个页在 32 KiB 的作画暂存区上有文字退点阵，{:?}", small.text_tally());
    assert!(kinds(&dl_small).contains(&"bitmap"));
    let mut oracle = scene(&rows, 0);
    let (fb_oracle, _) = shot(&mut oracle, glyph_scratch(), TextScratch { bytes: merged_scratch(16 << 20), glyphs: &mut [] });
    assert_eq!(oracle.text_tally().fallbacks, 0);
    assert_ne!(fb_small, fb_oracle, "退点阵的页与全矢量的页不一样（前提成立）");
    let mut ui = scene(&rows, 0);
    let (mut bytes, mut records) = store(1 << 20, 4096);
    let (fb_stored, dl_stored) = shot(&mut ui, glyph_scratch(), stored(&mut bytes, &mut records));
    assert_eq!(ui.text_tally().fallbacks, 0, "{:?}", ui.text_tally());
    assert!(!kinds(&dl_stored).contains(&"bitmap"), "一个字也不退点阵");
    assert_eq!(fb_stored, fb_oracle, "与整段并图（暂存区够大）逐字节相同：{}", diff(&fb_stored, &fb_oracle));
    assert!(ui.text_store_used() < (1 << 20) / 4, "存储区绰绰有余：{}", ui.text_store_used());
}

// —— 存储区被宿主换掉或清掉：认不出戳就从头用，画出来的还是对的 ——
#[test]
fn a_replaced_or_cleared_store_still_draws_correctly() {
    let mut oracle = scene(SAMPLE, 2);
    let (fb_oracle, _) = shot(&mut oracle, glyph_scratch(), TextScratch { bytes: merged_scratch(4 << 20), glyphs: &mut [] });
    let mut ui = scene(SAMPLE, 2);
    let (mut bytes, mut records) = store(256 * 1024, 4096);
    let (fb0, _) = shot(&mut ui, glyph_scratch(), stored(&mut bytes, &mut records));
    assert_eq!(fb0, fb_oracle, "{}", diff(&fb0, &fb_oracle));
    let used0 = ui.text_store_used();
    // 换一块没写过的缓冲：戳对不上，登记表作废，从头光栅。
    let (mut bytes2, mut records2) = store(256 * 1024, 4096);
    let (fb1, _) = shot(&mut ui, glyph_scratch(), stored(&mut bytes2, &mut records2));
    assert_eq!(fb1, fb_oracle, "{}", diff(&fb1, &fb_oracle));
    assert_eq!(ui.text_store_used(), used0, "换过缓冲之后重新写满同样多的字节");
    // 宿主把缓冲清了：同样从头用。
    for b in bytes2.iter_mut() {
        *b = 0;
    }
    let (fb2, _) = shot(&mut ui, glyph_scratch(), stored(&mut bytes2, &mut records2));
    assert_eq!(fb2, fb_oracle, "{}", diff(&fb2, &fb_oracle));
    assert_eq!(ui.text_tally().fallbacks, 0, "{:?}", ui.text_tally());
}

// —— 存储区装不下这一页的字形：整清重来一遍，再放不下就这一帧改走整段并图 ——
#[test]
fn an_undersized_store_falls_back_cleanly() {
    let lines = rows_of_lines(30);
    let rows: Vec<(FontSize, &str)> = lines.iter().map(|(s, t)| (*s, t.as_str())).collect();
    // 前提：这些字形放不进「门限加一小截」的存储区。
    let mut probe = scene(&rows, 0);
    let (mut bytes_p, mut records_p) = store(16 * 1024 + 256, 4096);
    shot(&mut probe, glyph_scratch(), stored(&mut bytes_p, &mut records_p));
    assert_eq!(probe.text_store_used(), 16, "前提：装不下，整清之后又放满");
    // 整清之后又放满：这一帧走整段并图，暂存区是整块存储区——装得下的段照矢量画，
    // 装不下的才退点阵；与「同样大的暂存区走整段并图」逐字节相同。
    let mut oracle = scene(&rows, 0);
    let (fb_oracle, _) = shot(&mut oracle, glyph_scratch(), TextScratch { bytes: merged_scratch(16 * 1024 + 256), glyphs: &mut [] });
    let mut ui = scene(&rows, 0);
    let (mut bytes, mut records) = store(16 * 1024 + 256, 4096);
    let (fb, _) = shot(&mut ui, glyph_scratch(), stored(&mut bytes, &mut records));
    assert_eq!(fb, fb_oracle, "{}", diff(&fb, &fb_oracle));
    assert!(ui.text_tally().merged > 0, "{:?}", ui.text_tally());
    assert_eq!(ui.text_tally().fallbacks, oracle.text_tally().fallbacks);
}

// —— 落笔清单不够：放不下的段照整段并图画（暂存区是存储区后面的空尾），不退点阵 ——
#[test]
fn a_short_record_list_falls_back_to_the_merged_path() {
    let mut oracle = scene(SAMPLE, 2);
    let (fb_oracle, _) = shot(&mut oracle, glyph_scratch(), TextScratch { bytes: merged_scratch(4 << 20), glyphs: &mut [] });
    let mut ui = scene(SAMPLE, 2);
    // 五条清单：只放得下「AV」，别的段照整段并图画。
    let (mut bytes, mut records) = store(256 * 1024, 5);
    let (fb, _) = shot(&mut ui, glyph_scratch(), stored(&mut bytes, &mut records));
    assert_eq!(fb, fb_oracle, "{}", diff(&fb, &fb_oracle));
    let t = ui.text_tally();
    assert!(t.runs > 0 && t.merged > 0 && t.fallbacks == 0, "{t:?}");
}

// —— 递了清单但存储区不到门限：照整段并图走，不当存储区用 ——
#[test]
fn a_tiny_store_is_not_used() {
    let mut ui = scene(SAMPLE, 2);
    let (mut bytes, mut records) = store(8 * 1024, 64);
    let (fb, dl) = shot(&mut ui, glyph_scratch(), stored(&mut bytes, &mut records));
    let k = kinds(&dl);
    assert!(k.contains(&"mask") && !k.contains(&"masks"), "{k:?}");
    assert_eq!(ui.text_store_used(), 0, "没走那一路");
    assert!(ui.text_tally().merged > 0);
    assert!(fb.iter().any(|&b| b != 0xEE), "画面上有字");
}

// —— 只含空白的段：排位跳过空白字符之后排出来零枚字——没有要画的，不算退回点阵。
// 输入框里敲进一个空格就是这种段（Input 与 Edit 的文字走 emit_widget_text）；记成退回的话，九个图形
// 进程每帧出一行「退回点阵」的诊断、多发一条点阵命令，界面冒烟的零退回门也会红——
#[test]
fn whitespace_only_text_is_not_a_fallback() {
    let rows: [(FontSize, &str); 3] = [(FontSize::S16x32, " "), (FontSize::S16x32, "  "), (FontSize::S8x16, " \t ")];
    let mut ui = UiMain::new(W as u32, H as u32);
    let root = ui.root();
    let col = ui
        .add(root, vspec(ViewKind::Col, Props::Col(ColProps { gap: 4, w: None, h: None, cross: CrossAlign::Start })))
        .unwrap();
    for (scale, text) in rows {
        ui.add(col, text_spec(text, scale)).unwrap();
    }
    let input = ui
        .add(
            col,
            vspec(
                ViewKind::Input,
                Props::Input(InputProps { placeholder: TextBuf::new(b"type here").unwrap(), max_len: 32, input_kind: InputKind::Text }),
            ),
        )
        .unwrap();
    let edit = ui
        .add(
            col,
            vspec(
                ViewKind::Edit,
                Props::Edit(EditProps { placeholder: TextBuf::new(b"note").unwrap(), max_len: 64, max_lines: 0, readonly: false }),
            ),
        )
        .unwrap();
    let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 0)));
    ui.set_text_engine(engine);
    ui.set_input_text(input, b" ").unwrap();
    ui.set_input_text(edit, b" \xE3\x80\x80 ").unwrap(); // 空格、全角空格（U+3000）、空格
    ui.layout();
    let (mut bytes, mut records) = store(64 * 1024, 64);
    // 两帧：第一帧收集，第二帧落笔。
    let mut frames = None;
    for _ in 0..2 {
        frames = Some(shot(&mut ui, glyph_scratch(), stored(&mut bytes, &mut records)));
    }
    let (fb, dl) = frames.unwrap();
    let k = kinds(&dl);
    assert_eq!(ui.text_tally().fallbacks, 0, "{:?} {k:?}", ui.text_tally());
    assert!(!k.contains(&"bitmap"), "whitespace-only segments must not fall back to the bitmap path");
    assert!(ui.text_store_used() <= 16, "whitespace-only segments store no glyph bytes: {}", ui.text_store_used());
    // 输入框与编辑框画出来了（边框与底），里面的空白不落墨。
    assert!(fb.iter().any(|&b| b != 0xEE), "input frames are painted");
}
