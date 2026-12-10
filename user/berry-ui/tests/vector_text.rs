//! 矢量文字经 berry-ui 落笔的端到端（feature `vector`）：文字引擎装进 `Ui`
//! 之后，布局量的是真实排面宽、画的是字形蒙版（一段文字一条 `FillMask`），
//! 经软光栅执行出来逐像素等于按混合函数独立复算的结果——有过渡色（抗锯齿），
//! 汉字与拉丁都上屏；引擎不在位时文字照点阵（回归面）。
#![cfg(feature = "vector")]

use berry_gfx::blend;
use berry_gfx::cmd::{Cmd, Color, CommandEncoder, DisplayList, GlyphPos, Mask, MaskBlend};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_text::font::Font;
use berry_ui::desc::{ButtonProps, ButtonStyle, ColProps, Props, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec};
use berry_ui::layout::CrossAlign;
use berry_ui::{NodeId, TextScratch, UiMain, vector::VectorText};

/// 仓里的桌面字库子集（ASCII 加 16 个汉字）。
const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansCJKsc-Regular-Desktop-ZH.otf");

const W: usize = 320;
const H: usize = 160;
const STRIDE: usize = W * 4;
const BG: Color = Color { r: 0xF0, g: 0xF0, b: 0xF0 };
const FG: Color = Color { r: 0x10, g: 0x20, b: 0x30 };
const ZH: &str = "Berry 浏览器";

fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

fn text_spec(text: &str, scale: FontSize) -> ViewSpec {
    vspec(
        ViewKind::Text,
        Props::Text(TextProps { style: TextStyle { fg: FG, bg: None, scale, px_size: 0 }, text: TextBuf::new(text.as_bytes()).unwrap() }),
    )
}

struct Scene {
    ui: UiMain,
    zh: NodeId,
    en: NodeId,
    button: NodeId,
}

fn build() -> Scene {
    build_with_button(true)
}

fn build_with_button(with_button: bool) -> Scene {
    let mut ui = UiMain::new(W as u32, H as u32);
    let root = ui.root();
    let col = ui
        .add(root, vspec(ViewKind::Col, Props::Col(ColProps { gap: 6, w: None, h: None, cross: CrossAlign::Start })))
        .unwrap();
    let zh = ui.add(col, text_spec(ZH, FontSize::S16x32)).unwrap();
    let en = ui.add(col, text_spec("Settings", FontSize::S8x16)).unwrap();
    let button = if !with_button {
        en
    } else {
        ui
        .add(
            col,
            vspec(
                ViewKind::Button,
                Props::Button(ButtonProps { label: TextBuf::new("OK 文".as_bytes()).unwrap(), style: ButtonStyle::Filled, on_tap: 0 }),
            ),
        )
        .unwrap()
    };
    ui.layout();
    Scene { ui, zh, en, button }
}

/// 装上矢量文字引擎（测试面：泄一次，`Ui::set_text_engine` 要 `&'static mut`）。
fn install(ui: &mut UiMain) {
    let engine: &'static mut VectorText<'static> =
        Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 64 * 1024)));
    ui.set_text_engine(engine);
}

/// 整帧画一遍，交出命令表。暂存区每次现泄一份——命令表对它的借用是 `'static`。
fn paint(ui: &mut UiMain) -> DisplayList<'static> {
    ui.drain_damage();
    ui.wake(0);
    let mut enc = CommandEncoder::new();
    let scr: &'static mut [GlyphPos] = Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; 256].into_boxed_slice());
    let bytes: &'static mut [u8] = Box::leak(vec![0u8; 128 * 1024].into_boxed_slice());
    ui.paint_text(scr, TextScratch { bytes, glyphs: &mut [] }, &mut enc);
    enc.finish()
}

/// 命令表里落在 `upto_y` 之上的文字蒙版：屏幕位置、宽高与着色（文字混合）。
/// 每张蒙版都查「恰 w·h 字节、有实心像素、边缘有过渡色」。
fn text_masks(dl: &DisplayList<'_>, upto_y: i32) -> Vec<(i32, i32, i32, i32, Color)> {
    dl.iter()
        .filter_map(|c| match c {
            Cmd::FillMask { mask: Mask { w, h, rows }, x, y, color, blend } if *y < upto_y => {
                assert_eq!(*blend, MaskBlend::Text);
                assert_eq!(rows.len(), (*w * *h) as usize, "蒙版恰 w·h 字节");
                assert!(rows.iter().any(|&v| v == 255), "蒙版里有实心像素");
                assert!(rows.iter().any(|&v| v > 0 && v < 255), "蒙版边缘有过渡色");
                Some((*x, *y, *w as i32, *h as i32, *color))
            }
            _ => None,
        })
        .collect()
}

// —— 布局量的是真实排面宽：汉字一个一格，不是三个字节三格 ——
#[test]
fn layout_measures_real_glyph_widths() {
    let Scene { mut ui, zh, en, button } = build();
    let (zh0, button0) = (ui.bounds(zh).unwrap(), ui.bounds(button).unwrap());
    // 点阵供件下：字节数 × 格宽。
    assert_eq!(zh0.w, (ZH.len() * 16) as i32);
    install(&mut ui);
    ui.layout();
    // 16×32 档每 em 28 像素：「Berry」五个拉丁字形约 74 像素、空格 6、三个汉字 84，
    // 加中西文间距——合计一百六十几，远窄于 13 字节 × 16 = 208。
    let zh1 = ui.bounds(zh).unwrap();
    assert!((150..=175).contains(&zh1.w), "zh 宽 {}", zh1.w);
    assert_eq!((zh1.x, zh1.y, zh1.h), (zh0.x, zh0.y, 32), "位置与行框高不变");
    assert_eq!(ui.bounds(en).unwrap().w, ui.text_width(b"Settings", 0) as i32);
    assert!(ui.text_width(b"iii", 0) * 2 < ui.text_width(b"WWW", 0));
    // 组件标签：按钮的内在宽跟标签的真实宽度走（「OK 文」五个字节，点阵量 40 加留白，
    // 矢量量出来窄得多）。
    let button1 = ui.bounds(button).unwrap();
    assert!(button1.w < button0.w, "按钮宽 {}（点阵 {}）", button1.w, button0.w);
}

// —— 画的是字形蒙版：一段文字一条 FillMask，位置随节点 ——
#[test]
fn paint_emits_one_mask_per_text_run() {
    let Scene { mut ui, zh, en, button } = build();
    let dl = paint(&mut ui);
    assert!(dl.iter().any(|c| matches!(c, Cmd::DrawGlyphRun { .. })), "装引擎之前走点阵");
    assert!(dl.iter().all(|c| !matches!(c, Cmd::FillMask { .. })));

    install(&mut ui);
    let dl = paint(&mut ui);
    assert!(dl.iter().all(|c| !matches!(c, Cmd::DrawGlyphRun { .. })), "装引擎之后不走点阵");
    let (zh_box, en_box, b_box) = (ui.bounds(zh).unwrap(), ui.bounds(en).unwrap(), ui.bounds(button).unwrap());
    let m = text_masks(&dl, b_box.y + b_box.h);
    // 两个 Text 叶加一个按钮标签：三段文字三条蒙版；文字叶着前景色，标签着
    // 按钮上的字色。
    assert_eq!(m.len(), 3, "{m:?}");
    assert_eq!((m[0].4, m[1].4), (FG, FG));
    assert_ne!(m[2].4, FG, "按钮标签用主题的字色");
    // 文字叶：左沿不越过行首（最多进一格），上沿在行框里基线上方一个多 em 处，
    // 底沿不出行框两像素以外（下行部），宽不超过行框。
    assert!(m[0].0 >= zh_box.x && m[0].0 < zh_box.x + 8, "zh 蒙版 {:?}", m[0]);
    assert!(m[0].1 > zh_box.y && m[0].1 + m[0].3 <= zh_box.y + zh_box.h + 2, "zh 蒙版 {:?}", m[0]);
    assert!(m[0].2 > 90 && m[0].2 <= zh_box.w, "zh 蒙版宽 {} 行框宽 {}", m[0].2, zh_box.w);
    assert!(m[1].1 > en_box.y && m[1].1 + m[1].3 <= en_box.y + en_box.h + 2, "en 蒙版 {:?}", m[1]);
    assert!(m[1].2 > 40 && m[1].2 <= en_box.w, "en 蒙版宽 {} 行框宽 {}", m[1].2, en_box.w);
    // 按钮标签：在按钮里水平居中（两侧留白相差不超过两像素）、纵向在字框里。
    let (left, right) = (m[2].0 - b_box.x, b_box.x + b_box.w - (m[2].0 + m[2].2));
    assert!((left - right).abs() <= 2, "标签不居中：左 {left} 右 {right} {:?}", m[2]);
    assert!(m[2].1 > b_box.y && m[2].1 + m[2].3 < b_box.y + b_box.h, "标签纵位 {:?}", m[2]);
}

// —— 软光栅逐像素等于按混合函数独立复算的结果；有过渡色 ——
#[test]
fn raster_matches_independent_composite() {
    // 只放两个文字叶：独立复算只建模字形蒙版的混合。
    let Scene { mut ui, .. } = build_with_button(false);
    install(&mut ui);
    let dl = paint(&mut ui);
    assert!(dl.iter().all(|c| matches!(c, Cmd::FillMask { .. } | Cmd::Present { .. })), "这个场景里只有字形蒙版");

    let desc = TextureDesc::new(W, H, STRIDE, TextureFormat::Rgbx).unwrap();
    let fmt = desc.format();
    let bg = fmt.pack(BG.r, BG.g, BG.b).to_le_bytes();
    let mut fb = vec![0u8; STRIDE * H];
    let mut want = vec![0u8; STRIDE * H];
    for px in fb.chunks_exact_mut(4).zip(want.chunks_exact_mut(4)) {
        px.0.copy_from_slice(&bg);
        px.1.copy_from_slice(&bg);
    }
    let mut q = Queue::new();
    let pass = PassDescriptor::new(LoadOp::Load, StoreOp::Store, None);
    q.submit(&dl, &mut fb, &desc, &pass).unwrap();

    // 独立复算：同一张命令表，按 berry-gfx 公开的混合函数逐像素合。像素按
    // 纹理格式解出三个通道再合、再按格式打包回去。
    let rgb = |buf: &[u8], off: usize| {
        let v = u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]]);
        let top = u32::from(fmt.pack(0xFF, 0, 0));
        let r = if top >> 16 != 0 { (v >> 16) as u8 } else { v as u8 };
        let b = if top >> 16 != 0 { v as u8 } else { (v >> 16) as u8 };
        [r, (v >> 8) as u8, b]
    };
    for c in dl.iter() {
        if let Cmd::FillMask { mask, x, y, color, .. } = c {
            let (w, h) = (mask.w as usize, mask.h as usize);
            for j in 0..h {
                for i in 0..w {
                    let cov = mask.rows[j * w + i];
                    if cov == 0 {
                        continue;
                    }
                    let (px, py) = (x + i as i32, y + j as i32);
                    assert!(px >= 0 && py >= 0 && px < W as i32 && py < H as i32);
                    let off = py as usize * STRIDE + px as usize * 4;
                    let (dst, src) = (rgb(&want, off), [color.r, color.g, color.b]);
                    let out = if cov == 255 { src } else { blend::text(dst, src, cov) };
                    want[off..off + 4].copy_from_slice(&fmt.pack(out[0], out[1], out[2]).to_le_bytes());
                }
            }
        }
    }
    if fb != want {
        let first = (0..fb.len()).find(|&i| fb[i] != want[i]).unwrap();
        eprintln!("首个不同的字节在 {first}（像素 {}）", first / 4);
    }
    assert_eq!(fb, want, "软光栅的输出逐像素等于独立复算");
    // 有墨、有过渡色：着墨像素里既有纯前景色也有中间色。
    let (fg, bgc) = ([FG.r, FG.g, FG.b], [BG.r, BG.g, BG.b]);
    let (mut solid, mut mixed) = (0usize, 0usize);
    for off in (0..fb.len()).step_by(4) {
        let c = rgb(&fb, off);
        if c == fg {
            solid += 1;
        } else if c != bgc {
            mixed += 1;
        }
    }
    assert!(solid > 400, "实心像素 {solid}");
    assert!(mixed > 250, "过渡色像素 {mixed}");
}

// —— 带衬底的文字叶：矢量路径先铺衬底再落字 ——
#[test]
fn text_background_is_filled_before_glyphs() {
    let mut ui = UiMain::new(W as u32, H as u32);
    let bgc = Color { r: 0x20, g: 0x40, b: 0x80 };
    let spec = vspec(
        ViewKind::Text,
        Props::Text(TextProps {
            style: TextStyle { fg: FG, bg: Some(bgc), scale: FontSize::S8x16, px_size: 0 },
            text: TextBuf::new(b"bg").unwrap(),
        }),
    );
    let root = ui.root();
    let node = ui.add(root, spec).unwrap();
    install(&mut ui);
    ui.layout();
    let dl = paint(&mut ui);
    let b = ui.bounds(node).unwrap();
    let kinds: Vec<&str> = dl
        .iter()
        .map(|c| match c {
            Cmd::FillRect { rect, paint } => {
                assert_eq!((rect.x, rect.y, rect.w, rect.h), (b.x, b.y, b.w, b.h), "衬底铺满文字叶的行框");
                assert_eq!(paint.color, bgc);
                "rect"
            }
            Cmd::FillMask { .. } => "mask",
            Cmd::Present { .. } => "present",
            _ => "other",
        })
        .collect();
    assert_eq!(kinds, ["rect", "mask", "present"]);
}

// —— 作画暂存区装不下的文字退回点阵：宁可字难看，不能字不见 ——
#[test]
fn oversize_text_falls_back_to_bitmap() {
    let Scene { mut ui, .. } = build();
    install(&mut ui);
    let mut small = [0u8; 16];
    let mut big = vec![0u8; 128 * 1024];
    for (label, text, want_mask, want_run) in
        [("够用", &mut big[..], true, false), ("十六字节", &mut small[..], false, true)]
    {
        ui.drain_damage();
        ui.wake(0);
        let mut enc = CommandEncoder::new();
        let scr = &mut [GlyphPos { ch: 0, x: 0, y: 0 }; 256][..];
        ui.paint_text(scr, TextScratch { bytes: text, glyphs: &mut [] }, &mut enc);
        let dl = enc.finish();
        assert_eq!(dl.iter().any(|c| matches!(c, Cmd::FillMask { .. })), want_mask, "蒙版在不在（暂存区{label}）");
        assert_eq!(
            dl.iter().any(|c| matches!(c, Cmd::DrawGlyphRun { .. })),
            want_run,
            "点阵字形在不在（暂存区{label}）"
        );
    }
}
