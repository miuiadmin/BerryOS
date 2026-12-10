//! 整层不透明度（`Cmd::SetAlpha`——回放态）的验纸：
//!
//! - 不录它、或录的是 255：一串什么命令都有的列表逐字节与不录时相同（两种格式、
//!   两种目标面）；录的是 0：整串命令一个字节都不改目标；
//! - 每类命令在 128 下的解析值（一半混合），测试侧自带一套四舍五入除 255 与
//!   SrcOver 参考，另钉几个手算的数；
//! - 自带透明度的命令与它相乘；蒙版与预乘图在入口缩放；一位透明键位图、单色位图
//!   与线按覆盖率合成；
//! - 纹理内拷贝在它之下含行内重叠、上下重叠与对角重叠（底图按列、按行交错变色，
//!   方向取错会读回已混合的像素）；
//! - 裁剪与它的次序；脏区外与行尾 padding 不碰；
//! - alpha 目标面：一层压上去之后仍是预乘形（通道 ≤ A）。

use berry_gfx::blend;
use berry_gfx::cmd::{
    Color, CommandEncoder, DisplayList, GlyphPos, GlyphRun, ImageSrc, Mask, MaskBlend, MaskRef,
    Rect,
};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::{FontAtlas8x16, GlyphBits};
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;

const FORMATS: [TextureFormat; 2] = [TextureFormat::Rgbx, TextureFormat::Bgrx];

const WHITE: Color = Color { r: 255, g: 255, b: 255 };
const BLACK: Color = Color { r: 0, g: 0, b: 0 };
const RED: Color = Color { r: 255, g: 0, b: 0 };
const GREEN: Color = Color { r: 0, g: 255, b: 0 };
const BLUE: Color = Color { r: 0, g: 0, b: 255 };
const TEAL: Color = Color { r: 12, g: 200, b: 180 };
const SKY: Color = Color { r: 40, g: 130, b: 210 };
const SAND: Color = Color { r: 200, g: 100, b: 40 };

// ———————— 测试侧的参考算术（不用被测 crate 的 blend，只有线性光混合那一处直接调它） ————————

/// 四舍五入除以 255。
fn r255(x: u32) -> u8 {
    ((x + 127) / 255) as u8
}

/// 纯色按覆盖率合到目标（sRGB 域直混）。
fn over_solid(dst: [u8; 3], src: [u8; 3], a: u8) -> [u8; 3] {
    let ic = 255 - a as u32;
    [
        r255(src[0] as u32 * a as u32 + dst[0] as u32 * ic),
        r255(src[1] as u32 * a as u32 + dst[1] as u32 * ic),
        r255(src[2] as u32 * a as u32 + dst[2] as u32 * ic),
    ]
}

/// 预乘源像素按 alpha 合到目标（SrcOver）。
fn over_premul(dst: [u8; 3], p: [u8; 3], a: u8) -> [u8; 3] {
    let ia = 255 - a as u32;
    [
        (p[0] as u32 + (dst[0] as u32 * ia + 127) / 255).min(255) as u8,
        (p[1] as u32 + (dst[1] as u32 * ia + 127) / 255).min(255) as u8,
        (p[2] as u32 + (dst[2] as u32 * ia + 127) / 255).min(255) as u8,
    ]
}

/// 预乘 SrcOver 的透明度通道：`cov + round(a_dst·(255 − cov) / 255)`。
fn over_a(a_dst: u8, cov: u8) -> u8 {
    if cov == 255 {
        255
    } else {
        cov + r255(a_dst as u32 * (255 - cov as u32))
    }
}

/// 预乘像素 `0xAARRGGBB` 四个通道同乘 `alpha`。
fn scaled(px: u32, alpha: u8) -> [u8; 4] {
    [
        r255(((px >> 16) & 0xFF) * alpha as u32),
        r255(((px >> 8) & 0xFF) * alpha as u32),
        r255((px & 0xFF) * alpha as u32),
        r255((px >> 24) * alpha as u32),
    ]
}

fn rgb_of(c: Color) -> [u8; 3] {
    [c.r, c.g, c.b]
}

fn rgb3(p: [u8; 4]) -> [u8; 3] {
    [p[0], p[1], p[2]]
}

// ———————— 面 ————————

fn desc(w: usize, h: usize, stride: usize, fmt: TextureFormat, alpha: bool) -> TextureDesc {
    if alpha {
        TextureDesc::new_alpha(w, h, stride, fmt).unwrap()
    } else {
        TextureDesc::new(w, h, stride, fmt).unwrap()
    }
}

/// 读一颗像素，拆成 `[r, g, b, a]`（alpha 目标面上 a 是保留字节；不透明面恒 0）。
fn rgba(fb: &[u8], d: &TextureDesc, x: i32, y: i32) -> [u8; 4] {
    let o = y as usize * d.stride() + x as usize * 4;
    let p = u32::from_le_bytes(fb[o..o + 4].try_into().unwrap());
    match d.format() {
        TextureFormat::Rgbx => [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8],
        TextureFormat::Bgrx => [p as u8, (p >> 8) as u8, (p >> 16) as u8, (p >> 24) as u8],
    }
}

fn run(d: &TextureDesc, mut fb: Vec<u8>, pass: &PassDescriptor, dl: &DisplayList<'_>) -> Vec<u8> {
    Queue::new().submit(dl, &mut fb, d, pass).unwrap();
    fb
}

fn load() -> PassDescriptor {
    PassDescriptor::load()
}

fn pass_dirty(r: Rect) -> PassDescriptor {
    PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(r))
}

/// 透明的 alpha 目标面（整帧清成全零；行尾 padding 先写 0xEE）。
fn transparent(d: &TextureDesc) -> Vec<u8> {
    let mut fb = vec![0xEEu8; d.need_bytes()];
    Queue::new().clear_transparent(&mut fb, d, None).unwrap();
    fb
}

/// 不透明的底图：每颗像素由 `f` 给色（不透明面与 alpha 面都写 A = 255），行尾 padding 写 0xEE。
fn paint_bg(d: &TextureDesc, f: impl Fn(i32, i32) -> [u8; 3]) -> Vec<u8> {
    let mut fb = vec![0xEEu8; d.need_bytes()];
    for y in 0..d.h() {
        for x in 0..d.w() {
            let [r, g, b] = f(x as i32, y as i32);
            let o = y * d.stride() + x * 4;
            let px = if d.alpha() {
                d.format().pack_a(r, g, b, 255)
            } else {
                d.format().pack(r, g, b)
            };
            fb[o..o + 4].copy_from_slice(&px.to_le_bytes());
        }
    }
    fb
}

fn flat(d: &TextureDesc, rgb: [u8; 3]) -> Vec<u8> {
    paint_bg(d, |_, _| rgb)
}

/// 行尾 padding 仍是 0xEE（除末行——need 不含末行 padding）。
fn padding_untouched(d: &TextureDesc, fb: &[u8]) -> bool {
    let pad = d.stride() - d.w() * 4;
    (0..d.h() - 1).all(|y| {
        let a = y * d.stride() + d.w() * 4;
        fb[a..a + pad].iter().all(|&b| b == 0xEE)
    })
}

fn set_alpha(enc: &mut CommandEncoder<'_>, a: u8) {
    enc.set_alpha(a).unwrap();
}

// ———————— 什么命令都有的一个列表 ————————

struct Data {
    bits: [u8; 16],
    argb: [u32; 6],
    argb2: [u32; 4],
    premul: [u32; 4],
    premul2: [u32; 4],
    solid: [u32; 4],
    mask: [u8; 9],
    bytes: [u8; 18],
    refs: [MaskRef; 2],
    glyphs: [GlyphPos; 2],
}

fn data() -> Data {
    Data {
        bits: [
            0b1000_0001, 0b0100_0010, 0b1111_1111, 0, 0, 0, 0, 0, 0b1010_1010, 0, 0, 0, 0, 0, 0,
            0b0110_0110,
        ],
        // 3×2：一枚透明键像素，其余带色（有的是半透明的 A——对一位透明键来说只要非 0 就不透明）。
        argb: [0xFFFF_8040, 0x8000_FF00, 0x0000_0000, 0xFF40_40FF, 0xFF00_0080, 0x80FF_FF00],
        // 2×2：右下透明。
        argb2: [0xFFFF_0080, 0xFF00_FF80, 0xFF80_FF00, 0x0000_0000],
        // 4×1：不透明白、半透明白、带色的四分之一、全透明。
        premul: [0xFFFF_FFFF, 0x80FF_FFFF, 0x4080_4020, 0x0000_0000],
        // 2×2：各不相同的预乘像素，右下全透明。
        premul2: [0xFFFF_8040, 0x8000_FF00, 0x4040_40FF, 0x0000_0000],
        // 2×2：四枚全不透明（一位透明键的放大快路径里「四角全不透明」那一支）。
        solid: [0xFF10_2030, 0xFF40_5060, 0xFF70_8090, 0xFFA0_B0C0],
        mask: [0, 60, 255, 120, 255, 200, 255, 180, 0],
        bytes: [
            0, 60, 255, 120, 255, 200, 255, 180, 0, 255, 128, 0, 30, 200, 90, 0, 64, 255,
        ],
        refs: [
            MaskRef { x: 6, y: 1, w: 3, h: 3, off: 0 },
            MaskRef { x: 7, y: 2, w: 3, h: 3, off: 9 },
        ],
        glyphs: [GlyphPos { ch: b'A', x: 9, y: 9 }, GlyphPos { ch: b'#', x: 1, y: 12 }],
    }
}

/// 录一串什么命令都有的列表。`alpha` 是 `Some` 时在最前与中途各录一条 `SetAlpha`。
fn rich<'a>(enc: &mut CommandEncoder<'a>, dd: &'a Data, alpha: Option<u8>) {
    if let Some(a) = alpha {
        set_alpha(enc, a);
    }
    enc.fill_rect(Rect::new(0, 0, 16, 16), SAND).unwrap();
    enc.push_clip(Rect::new(1, 1, 14, 14)).unwrap();
    enc.fill_rect(Rect::new(2, 2, 8, 8), RED).unwrap();
    enc.fill_rect_rounded(Rect::new(3, 3, 8, 8), 3, WHITE).unwrap();
    enc.fill_rect_a(Rect::new(4, 4, 8, 8), GREEN, 100).unwrap();
    enc.fill_rect_rounded_a(Rect::new(5, 5, 6, 6), 2, BLUE, 77).unwrap();
    enc.pop_clip().unwrap();
    if let Some(a) = alpha {
        set_alpha(enc, a);
    }
    enc.draw_line(0, 0, 15, 15, WHITE).unwrap();
    enc.fill_mask(Mask { w: 3, h: 3, rows: &dd.mask }, 1, 2, TEAL, MaskBlend::Shape).unwrap();
    enc.fill_mask(Mask { w: 3, h: 3, rows: &dd.mask }, 2, 3, TEAL, MaskBlend::Text).unwrap();
    enc.fill_masks(&dd.refs, &dd.bytes, SKY, MaskBlend::Text).unwrap();
    enc.fill_mask_scaled(Mask { w: 3, h: 3, rows: &dd.mask }, 1, 8, 6, 6, SKY, MaskBlend::Shape)
        .unwrap();
    enc.draw_glyph_run(GlyphRun {
        atlas: &FontAtlas8x16,
        glyphs: &dd.glyphs,
        fg: WHITE,
        bg: None,
    })
    .unwrap();
    enc.draw_image(ImageSrc::Bits(GlyphBits { w: 8, h: 16, rows: &dd.bits }), 12, 0, WHITE, Some(BLACK))
        .unwrap();
    enc.draw_image(ImageSrc::Argb { w: 3, h: 2, px: &dd.argb }, 6, 6, WHITE, None).unwrap();
    enc.draw_image(
        ImageSrc::ScaledArgb { sw: 3, sh: 2, dw: 6, dh: 4, px: &dd.argb },
        8,
        0,
        WHITE,
        None,
    )
    .unwrap();
    enc.draw_image(
        ImageSrc::SmoothArgb { sw: 2, sh: 2, dw: 4, dh: 4, px: &dd.argb2 },
        8,
        8,
        WHITE,
        None,
    )
    .unwrap();
    enc.draw_image(ImageSrc::PremulArgb { w: 4, h: 1, px: &dd.premul }, 0, 12, WHITE, None).unwrap();
    enc.draw_image(
        ImageSrc::PremulScaledArgb { sw: 2, sh: 2, dw: 4, dh: 2, px: &dd.premul2 },
        4,
        12,
        WHITE,
        None,
    )
    .unwrap();
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 2,
            sh: 2,
            sx: 0,
            sy: 0,
            cw: 2,
            ch: 1,
            dw: 4,
            dh: 2,
            premul: true,
            px: &dd.premul2,
        },
        0,
        14,
        WHITE,
        None,
    )
    .unwrap();
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 2,
            sh: 2,
            sx: 0,
            sy: 0,
            cw: 2,
            ch: 2,
            dw: 4,
            dh: 4,
            premul: false,
            px: &dd.argb2,
        },
        10,
        12,
        WHITE,
        None,
    )
    .unwrap();
    enc.blit(Rect::new(0, 0, 8, 8), 2, 1).unwrap(); // 行内重叠的纹理内拷贝
    enc.present(Rect::new(0, 0, 16, 16)).unwrap();
}

fn render_rich(d: &TextureDesc, bg: &[u8], alpha: Option<u8>) -> Vec<u8> {
    let dd = data();
    let mut enc = CommandEncoder::new();
    rich(&mut enc, &dd, alpha);
    run(d, bg.to_vec(), &load(), &enc.finish())
}

// —— 1. 255 逐字节等于不录；0 一个字节都不改 ——
#[test]
fn alpha_255_is_byte_identical_and_alpha_0_changes_nothing() {
    for fmt in FORMATS {
        for alpha_target in [false, true] {
            let d = desc(16, 16, 80, fmt, alpha_target);
            let bg = vec![0xEEu8; d.need_bytes()];
            let base = render_rich(&d, &bg, None);
            assert_ne!(base, bg, "the rich list must draw something");
            assert_eq!(
                render_rich(&d, &bg, Some(255)),
                base,
                "SetAlpha(255) is identity {fmt:?} alpha={alpha_target}"
            );
            assert_eq!(
                render_rich(&d, &bg, Some(0)),
                bg,
                "SetAlpha(0) writes nothing {fmt:?} alpha={alpha_target}"
            );
        }
    }
}

// —— 2. 实心矩形、半径 0 的圆角矩形、线：解析值（一半混合），后面的 SetAlpha 接着生效 ——
#[test]
fn solid_fill_and_line_analytic() {
    for fmt in FORMATS {
        let d = desc(16, 16, 80, fmt, false);
        let bg = flat(&d, rgb_of(SAND));
        let mut enc = CommandEncoder::new();
        set_alpha(&mut enc, 128);
        enc.fill_rect(Rect::new(0, 0, 8, 16), BLACK).unwrap();
        enc.fill_rect(Rect::new(8, 0, 8, 16), SKY).unwrap();
        set_alpha(&mut enc, 77);
        enc.fill_rect(Rect::new(4, 4, 8, 8), TEAL).unwrap();
        enc.fill_rect_rounded(Rect::new(0, 0, 2, 2), 0, WHITE).unwrap();
        set_alpha(&mut enc, 128);
        enc.draw_line(0, 15, 15, 15, WHITE).unwrap();
        let fb = run(&d, bg.clone(), &load(), &enc.finish());
        let under = |x: i32, y: i32| {
            let mut c = rgb_of(SAND);
            if x < 8 {
                c = over_solid(c, rgb_of(BLACK), 128);
            } else {
                c = over_solid(c, rgb_of(SKY), 128);
            }
            if (4..12).contains(&x) && (4..12).contains(&y) {
                c = over_solid(c, rgb_of(TEAL), 77);
            }
            if x < 2 && y < 2 {
                c = over_solid(c, rgb_of(WHITE), 77);
            }
            if y == 15 {
                c = over_solid(c, rgb_of(WHITE), 128);
            }
            c
        };
        // 手算钉死两个数：128 的黑压在 SAND 上；128 的天蓝压在 SAND 上。
        assert_eq!(over_solid(rgb_of(SAND), rgb_of(BLACK), 128), [100, 50, 20]);
        assert_eq!(over_solid(rgb_of(SAND), rgb_of(SKY), 128), [120, 115, 125]);
        for y in 0..16 {
            for x in 0..16 {
                let got = rgba(&fb, &d, x, y);
                assert!(rgb3(got) == under(x, y), "pixel ({x},{y}) {fmt:?}: {got:?}");
                assert_eq!(got[3], 0, "reserved byte stays 0 {fmt:?}");
            }
        }
        assert!(padding_untouched(&d, &fb), "padding untouched {fmt:?}");
    }
}

// —— 3. 圆角矩形（含弧上像素）：128 的结果逐像素等于 255 的结果乘一半 ——
#[test]
fn rounded_rect_scales_with_alpha() {
    for fmt in FORMATS {
        let d = desc(16, 16, 80, fmt, false);
        let bg = flat(&d, [0, 0, 0]);
        let mut full_enc = CommandEncoder::new();
        full_enc.fill_rect_rounded(Rect::new(1, 1, 14, 14), 6, WHITE).unwrap();
        let mut half_enc = CommandEncoder::new();
        set_alpha(&mut half_enc, 128);
        half_enc.fill_rect_rounded(Rect::new(1, 1, 14, 14), 6, WHITE).unwrap();
        let full = run(&d, bg.clone(), &load(), &full_enc.finish());
        let half = run(&d, bg.clone(), &load(), &half_enc.finish());
        let mut corner_px = 0;
        for y in 0..16 {
            for x in 0..16 {
                let v255 = rgba(&full, &d, x, y)[0];
                let v128 = rgba(&half, &d, x, y)[0];
                if v255 != 0 && v255 != 255 {
                    corner_px += 1;
                }
                assert_eq!(v128, r255(v255 as u32 * 128), "pixel ({x},{y}) {fmt:?}");
            }
        }
        assert!(corner_px >= 16, "the frame must contain anti-aliased corner pixels");
        assert_eq!(rgba(&half, &d, 8, 8), [128, 128, 128, 0], "interior is exactly half");
        // 半径 0：与自带透明度 128 的矩形逐像素同。
        let mut r0 = CommandEncoder::new();
        set_alpha(&mut r0, 128);
        r0.fill_rect_rounded(Rect::new(0, 0, 16, 16), 0, WHITE).unwrap();
        let mut a128 = CommandEncoder::new();
        a128.fill_rect_a(Rect::new(0, 0, 16, 16), WHITE, 128).unwrap();
        assert_eq!(
            run(&d, bg.clone(), &load(), &r0.finish()),
            run(&d, bg, &load(), &a128.finish()),
            "radius 0 equals a half-transparent rectangle {fmt:?}"
        );
    }
}

// —— 4. 自带透明度的命令与整层不透明度相乘 ——
#[test]
fn own_alpha_multiplies_with_layer_alpha() {
    for fmt in FORMATS {
        let d = desc(16, 16, 80, fmt, false);
        let bg = flat(&d, [0, 0, 0]);
        let mut enc = CommandEncoder::new();
        set_alpha(&mut enc, 128);
        enc.fill_rect_a(Rect::new(0, 0, 4, 4), WHITE, 128).unwrap();
        enc.fill_rect_a(Rect::new(4, 0, 4, 4), WHITE, 200).unwrap();
        enc.fill_rect_a(Rect::new(8, 0, 4, 4), WHITE, 255).unwrap();
        enc.fill_rect_a(Rect::new(12, 0, 4, 4), WHITE, 0).unwrap();
        enc.fill_rect_rounded_a(Rect::new(0, 4, 8, 8), 4, WHITE, 128).unwrap();
        enc.fill_rect_rounded_a(Rect::new(8, 4, 8, 8), 4, WHITE, 255).unwrap();
        set_alpha(&mut enc, 200);
        enc.fill_rect_a(Rect::new(0, 12, 4, 4), WHITE, 200).unwrap();
        let fb = run(&d, bg.clone(), &load(), &enc.finish());
        assert_eq!(r255(200 * 200), 157, "hand-computed: 200 of 200 is 157");
        assert_eq!(rgba(&fb, &d, 1, 1)[..3], [64, 64, 64], "128 of 128 is 64 {fmt:?}");
        let k = r255(200 * 128);
        assert_eq!(rgba(&fb, &d, 5, 1)[..3], [r255(255 * k as u32); 3], "200 of 128 {fmt:?}");
        assert_eq!(rgba(&fb, &d, 9, 1)[..3], [128, 128, 128], "255 under layer 128 is 128 {fmt:?}");
        assert_eq!(rgba(&fb, &d, 13, 1)[..3], [0, 0, 0], "own alpha 0 writes nothing {fmt:?}");
        assert_eq!(rgba(&fb, &d, 4, 8)[..3], [64, 64, 64], "rounded interior {fmt:?}");
        assert_eq!(rgba(&fb, &d, 12, 8)[..3], [128, 128, 128], "rounded interior {fmt:?}");
        assert_eq!(rgba(&fb, &d, 1, 13)[..3], [157, 157, 157], "200 of 200 {fmt:?}");
        // 圆角弧上：与「同一个命令不带整层不透明度画一遍、再乘一半」差不过 1（两次取整）。
        let mut own = CommandEncoder::new();
        own.fill_rect_rounded_a(Rect::new(0, 4, 8, 8), 4, WHITE, 128).unwrap();
        let own = run(&d, bg.clone(), &load(), &own.finish());
        for y in 4..12 {
            for x in 0..8 {
                let o = rgba(&own, &d, x, y)[0] as i32;
                let h = rgba(&fb, &d, x, y)[0] as i32;
                assert!((h - r255(o as u32 * 128) as i32).abs() <= 1, "corner ({x},{y}) {fmt:?}: {h} vs {o}");
            }
        }
    }
}

// —— 5. 蒙版：覆盖率在入口乘一次（单条、一批、缩放；形状混合与文字混合） ——
#[test]
fn mask_coverage_scales() {
    for fmt in FORMATS {
        let d = desc(16, 16, 80, fmt, false);
        let bg = flat(&d, [0, 0, 0]);
        let covs: [u8; 4] = [255, 128, 60, 0];
        let mut enc = CommandEncoder::new();
        set_alpha(&mut enc, 128);
        enc.fill_mask(Mask { w: 4, h: 1, rows: &covs }, 0, 0, WHITE, MaskBlend::Shape).unwrap();
        enc.fill_mask(Mask { w: 4, h: 1, rows: &covs }, 0, 1, WHITE, MaskBlend::Text).unwrap();
        let fb = run(&d, bg.clone(), &load(), &enc.finish());
        for (i, c) in covs.iter().enumerate() {
            let k = r255(*c as u32 * 128);
            assert_eq!(rgba(&fb, &d, i as i32, 0)[..3], [r255(255 * k as u32); 3], "shape cov {c} {fmt:?}");
            assert_eq!(
                rgba(&fb, &d, i as i32, 1)[..3],
                blend::text([0, 0, 0], [255, 255, 255], k),
                "text cov {c} {fmt:?}"
            );
        }
        assert_eq!(rgba(&fb, &d, 0, 0)[..3], [128, 128, 128], "full coverage halves {fmt:?}");
        assert_eq!(rgba(&fb, &d, 1, 0)[..3], [64, 64, 64], "half coverage quarters {fmt:?}");
        // 一批（FillMasks）与逐条 FillMask 逐字节相同。
        let mut bytes2 = [0u8; 8];
        bytes2[..4].copy_from_slice(&covs);
        bytes2[4..].copy_from_slice(&covs);
        let refs = [
            MaskRef { x: 2, y: 4, w: 4, h: 1, off: 0 },
            MaskRef { x: 3, y: 5, w: 4, h: 1, off: 4 },
        ];
        let mut batch = CommandEncoder::new();
        set_alpha(&mut batch, 128);
        batch.fill_masks(&refs, &bytes2, TEAL, MaskBlend::Shape).unwrap();
        let mut single = CommandEncoder::new();
        set_alpha(&mut single, 128);
        single.fill_mask(Mask { w: 4, h: 1, rows: &covs }, 2, 4, TEAL, MaskBlend::Shape).unwrap();
        single.fill_mask(Mask { w: 4, h: 1, rows: &covs }, 3, 5, TEAL, MaskBlend::Shape).unwrap();
        assert_eq!(
            run(&d, bg.clone(), &load(), &batch.finish()),
            run(&d, bg.clone(), &load(), &single.finish()),
            "fill_masks equals fill_mask under alpha {fmt:?}"
        );
        // 缩放蒙版：2×1 放大到 4×1。
        let m2: [u8; 2] = [255, 128];
        let mut full = CommandEncoder::new();
        full.fill_mask_scaled(Mask { w: 2, h: 1, rows: &m2 }, 0, 8, 4, 1, WHITE, MaskBlend::Shape)
            .unwrap();
        let mut half = CommandEncoder::new();
        set_alpha(&mut half, 128);
        half.fill_mask_scaled(Mask { w: 2, h: 1, rows: &m2 }, 0, 8, 4, 1, WHITE, MaskBlend::Shape)
            .unwrap();
        let full = run(&d, bg.clone(), &load(), &full.finish());
        let half = run(&d, bg, &load(), &half.finish());
        // 手算钉死 255 那一遍的四个覆盖率（三角权重放大）。
        let full_v: Vec<u8> = (0..4).map(|x| rgba(&full, &d, x, 8)[0]).collect();
        assert_eq!(full_v, [255, 223, 160, 128], "upscaled coverage {fmt:?}");
        for x in 0..4 {
            assert_eq!(rgba(&half, &d, x, 8)[..3], [r255(full_v[x as usize] as u32 * 128); 3], "scaled mask {x} {fmt:?}");
        }
    }
}

// —— 6. 预乘图：四个通道同乘之后再 SrcOver——1:1 的解析值；放大、缩小与子矩形逐像素等于「不带的乘一半」；
//        alpha 目标面上仍是预乘形 ——
#[test]
fn premul_images_scale_on_entry() {
    let px4: [u32; 4] = [0xFFFF_FFFF, 0x80FF_FFFF, 0x4080_4020, 0x0000_0000];
    let px22: [u32; 4] = [0xFFFF_8040, 0x8000_FF00, 0x4040_40FF, 0x0000_0000];
    for fmt in FORMATS {
        let d = desc(32, 16, 136, fmt, false);
        // 1:1：解析值（黑底与彩底各一遍）。
        for under in [[0, 0, 0], rgb_of(SAND)] {
            let bg = flat(&d, under);
            let mut enc = CommandEncoder::new();
            set_alpha(&mut enc, 128);
            enc.draw_image(ImageSrc::PremulArgb { w: 4, h: 1, px: &px4 }, 0, 0, WHITE, None).unwrap();
            let fb = run(&d, bg, &load(), &enc.finish());
            for i in 0..4 {
                let s = scaled(px4[i], 128);
                let got = rgba(&fb, &d, i as i32, 0);
                let want = if s[3] == 0 { under } else { over_premul(under, [s[0], s[1], s[2]], s[3]) };
                assert!(rgb3(got) == want, "premul px {i} under {under:?} {fmt:?}: {got:?}");
            }
        }
        // 放大、面积缩小、子矩形的放大与缩小：不录 SetAlpha 画一遍、录 128 再画一遍。黑底上预乘图
        // 落下的就是它采样出的通道值，所以后者逐像素等于前者乘一半——缩放在采样之后做。
        let bg = flat(&d, [0, 0, 0]);
        let mut full = CommandEncoder::new();
        let mut half = CommandEncoder::new();
        set_alpha(&mut half, 128);
        premul_list(&mut full, &px4, &px22);
        premul_list(&mut half, &px4, &px22);
        let full = run(&d, bg.clone(), &load(), &full.finish());
        let half = run(&d, bg, &load(), &half.finish());
        let mut written = 0;
        for y in 0..16 {
            for x in 0..32 {
                let f = rgba(&full, &d, x, y);
                let h = rgba(&half, &d, x, y);
                if f[..3] != [0, 0, 0] {
                    written += 1;
                }
                for c in 0..3 {
                    assert_eq!(h[c], r255(f[c] as u32 * 128), "channel {c} at ({x},{y}) {fmt:?}");
                }
            }
        }
        assert!(written > 80, "the premul list must cover a visible area {fmt:?}");
    }
    // alpha 目标面：四个通道同乘一次（源像素 `0x4080_4020` 本身不是预乘形，这里不核通道 ≤ A）。
    for fmt in FORMATS {
        let da = desc(16, 16, 80, fmt, true);
        let mut enc = CommandEncoder::new();
        set_alpha(&mut enc, 128);
        enc.draw_image(ImageSrc::PremulArgb { w: 4, h: 1, px: &px4 }, 0, 0, WHITE, None).unwrap();
        let fb = run(&da, transparent(&da), &load(), &enc.finish());
        for i in 0..4 {
            let s = scaled(px4[i], 128);
            let got = rgba(&fb, &da, i as i32, 0);
            let want = if s[3] == 0 { [0, 0, 0, 0] } else { [s[0], s[1], s[2], s[3]] };
            assert_eq!(got, want, "premul over transparent {i} {fmt:?}");
        }
    }
}

/// 预乘图的几件：放大 6×6（缩放臂与子矩形臂各一）、面积缩小 2×1 与 1×1、取半透明那一枚放大 4×4
/// ——各落一块，互不相盖。
fn premul_list<'a>(enc: &mut CommandEncoder<'a>, px4: &'a [u32; 4], px22: &'a [u32; 4]) {
    enc.draw_image(
        ImageSrc::PremulScaledArgb { sw: 2, sh: 2, dw: 6, dh: 6, px: px22 },
        0,
        1,
        WHITE,
        None,
    )
    .unwrap();
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 2,
            sh: 2,
            sx: 0,
            sy: 0,
            cw: 2,
            ch: 2,
            dw: 6,
            dh: 6,
            premul: true,
            px: px22,
        },
        8,
        1,
        WHITE,
        None,
    )
    .unwrap();
    enc.draw_image(ImageSrc::PremulScaledArgb { sw: 4, sh: 1, dw: 2, dh: 1, px: px4 }, 16, 1, WHITE, None)
        .unwrap();
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 2,
            sh: 2,
            sx: 0,
            sy: 0,
            cw: 2,
            ch: 2,
            dw: 1,
            dh: 1,
            premul: true,
            px: px22,
        },
        20,
        1,
        WHITE,
        None,
    )
    .unwrap();
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 2,
            sh: 2,
            sx: 1,
            sy: 0,
            cw: 1,
            ch: 1,
            dw: 4,
            dh: 4,
            premul: true,
            px: px22,
        },
        24,
        1,
        WHITE,
        None,
    )
    .unwrap();
}

/// 一位透明键的位图、单色位图、字形与线：不录 SetAlpha 画一遍、录 128 再画一遍。
/// 各件互不叠压——整层不透明度是逐条命令的（见 `Cmd::SetAlpha` 的注），两件叠在同一颗
/// 像素上时各按 `alpha` 合成，不等于「先画成一张再整体淡出」；这里要核的是每类命令
/// 各自的合成算式，所以排成互不相盖的十六块：左上 16×16 里九块是 1:1、放大与线，
/// 右半是缩小、出框与四角全不透明的放大（走一般环、快路径或带裁剪的路径）。
fn keyed_list<'a>(enc: &mut CommandEncoder<'a>, dd: &'a Data, alpha: Option<u8>) {
    if let Some(a) = alpha {
        set_alpha(enc, a);
    }
    // (0..3, 0..2)
    enc.draw_image(ImageSrc::Argb { w: 3, h: 2, px: &dd.argb }, 0, 0, WHITE, None).unwrap();
    // (4..10, 0..4)
    enc.draw_image(
        ImageSrc::ScaledArgb { sw: 3, sh: 2, dw: 6, dh: 4, px: &dd.argb },
        4,
        0,
        WHITE,
        None,
    )
    .unwrap();
    // (11..15, 0..4)
    enc.draw_image(
        ImageSrc::SmoothArgb { sw: 2, sh: 2, dw: 4, dh: 4, px: &dd.argb2 },
        11,
        0,
        WHITE,
        None,
    )
    .unwrap();
    // (0..8, 5..9)
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 2,
            sh: 2,
            sx: 0,
            sy: 0,
            cw: 2,
            ch: 2,
            dw: 8,
            dh: 4,
            premul: false,
            px: &dd.argb2,
        },
        0,
        5,
        WHITE,
        None,
    )
    .unwrap();
    // (9..15, 5..7) 带衬底；(9..15, 7..9) 透明底
    let strip = GlyphBits::new(8, 2, &[0b1111_0000, 0b0000_1111]).unwrap();
    enc.draw_image(ImageSrc::Bits(strip), 9, 5, WHITE, Some(BLACK)).unwrap();
    enc.draw_image(ImageSrc::Bits(strip), 9, 7, WHITE, None).unwrap();
    // (1..9, 10..16) 透明底的字形
    enc.draw_glyph_run(GlyphRun {
        atlas: &FontAtlas8x16,
        glyphs: &[GlyphPos { ch: b'#', x: 1, y: 10 }],
        fg: WHITE,
        bg: None,
    })
    .unwrap();
    // (10..16, 10..16) 缺字形加衬底：铺整蜂格（0x7F 不在内置点阵的 32 到 126 里）
    enc.draw_glyph_run(GlyphRun {
        atlas: &FontAtlas8x16,
        glyphs: &[GlyphPos { ch: 0x7F, x: 10, y: 10 }],
        fg: WHITE,
        bg: Some(BLACK),
    })
    .unwrap();
    // 第 9 列、10 到 15 行：一枚线像素一颗
    enc.draw_line(9, 10, 9, 15, GREEN).unwrap();
    // —— 右半 16×16 ——
    // (17..19, 0) 一位透明键的子矩形缩小（3×2 → 2×1，面积权重归一）
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 3,
            sh: 2,
            sx: 0,
            sy: 0,
            cw: 3,
            ch: 2,
            dw: 2,
            dh: 1,
            premul: false,
            px: &dd.argb,
        },
        17,
        0,
        WHITE,
        None,
    )
    .unwrap();
    // (20, 0) 最近邻缩小（3×2 → 1×1）
    enc.draw_image(ImageSrc::ScaledArgb { sw: 3, sh: 2, dw: 1, dh: 1, px: &dd.argb }, 20, 0, WHITE, None)
        .unwrap();
    // (22, 0) 双线性缩小（2×2 → 1×1）
    enc.draw_image(ImageSrc::SmoothArgb { sw: 2, sh: 2, dw: 1, dh: 1, px: &dd.argb2 }, 22, 0, WHITE, None)
        .unwrap();
    // (24..28, 0..4) 双线性放大（源里有一枚透明键像素）
    enc.draw_image(ImageSrc::SmoothArgb { sw: 2, sh: 2, dw: 4, dh: 4, px: &dd.argb2 }, 24, 0, WHITE, None)
        .unwrap();
    // (30..33, 0..2) 右缘出框的 1:1（出框的两列裁掉）
    enc.draw_image(ImageSrc::Argb { w: 3, h: 2, px: &dd.argb }, 30, 0, WHITE, None).unwrap();
    // (17..25, 5..9) 子矩形放大 8×4、非预乘、带透明键像素
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 2,
            sh: 2,
            sx: 0,
            sy: 0,
            cw: 2,
            ch: 2,
            dw: 8,
            dh: 4,
            premul: false,
            px: &dd.argb2,
        },
        17,
        5,
        WHITE,
        None,
    )
    .unwrap();
    // (18..26, 10..14) 同形的放大、四枚样本全不透明（快路径的另一支；左边让开缺字形的衬底蜂格）
    enc.draw_image(
        ImageSrc::RectArgb {
            sw: 2,
            sh: 2,
            sx: 0,
            sy: 0,
            cw: 2,
            ch: 2,
            dw: 8,
            dh: 4,
            premul: false,
            px: &dd.solid,
        },
        18,
        10,
        WHITE,
        None,
    )
    .unwrap();
}

// —— 7. 一位透明键的位图、单色位图、字形与线：等于「不透明地画一遍、再整体按 128 压在原底上」 ——
#[test]
fn keyed_mono_glyph_and_line_blend_by_coverage() {
    for fmt in FORMATS {
        let d = desc(32, 32, 136, fmt, false);
        let bg = flat(&d, rgb_of(SAND));
        let dd = data();
        let mut full = CommandEncoder::new();
        keyed_list(&mut full, &dd, None);
        let mut half = CommandEncoder::new();
        keyed_list(&mut half, &dd, Some(128));
        let full = run(&d, bg.clone(), &load(), &full.finish());
        let half = run(&d, bg.clone(), &load(), &half.finish());
        assert_ne!(full, bg, "the keyed list must draw something");
        let mut drawn = 0;
        for y in 0..32 {
            for x in 0..32 {
                let f = rgba(&full, &d, x, y);
                let h = rgba(&half, &d, x, y);
                if f[..3] != rgb_of(SAND) {
                    drawn += 1;
                }
                let want = over_solid(rgb_of(SAND), [f[0], f[1], f[2]], 128);
                assert!(rgb3(h) == want, "pixel ({x},{y}) {fmt:?}: full {f:?} half {h:?}");
            }
        }
        assert!(drawn > 60, "the keyed list must cover a visible area");
        // 右半每一块都真画上了（缩小与出框那几形不是空操作）。
        for (x, y) in [(17, 0), (18, 0), (20, 0), (22, 0), (25, 1), (30, 1), (31, 0), (20, 5), (22, 12)] {
            assert_ne!(rgba(&full, &d, x, y)[..3], rgb_of(SAND), "block at ({x},{y}) must draw {fmt:?}");
        }
    }
}

// —— 8. 纹理内拷贝：行内重叠、上下重叠、对角重叠——方向取错会读回已混合的像素 ——

/// 四条八列宽的竖带，每带两色按 (x + y) 的奇偶交错：平移奇数格之后源与目的的颜色不同。
fn checker(x: i32, y: i32) -> [u8; 3] {
    let (a, b) = match x / 8 {
        0 => (RED, WHITE),
        1 => (BLUE, TEAL),
        2 => (GREEN, SKY),
        _ => (BLACK, SAND),
    };
    rgb_of(if (x + y) % 2 == 0 { a } else { b })
}

/// 128 的纹理内拷贝：源区域 `(sx, sy, w, h)` 搬到 `(dx, dy)`。
#[allow(clippy::too_many_arguments)]
fn blit_half(d: &TextureDesc, bg: &[u8], pass: &PassDescriptor, sx: i32, sy: i32, w: i32, h: i32, dx: i32, dy: i32, alpha: u8) -> Vec<u8> {
    let mut enc = CommandEncoder::new();
    set_alpha(&mut enc, alpha);
    enc.blit(Rect::new(sx, sy, w, h), dx, dy).unwrap();
    run(d, bg.to_vec(), pass, &enc.finish())
}

/// 逐像素核对：目的区域（再与 `only` 求交）里每颗 = 原目的像素压「原源像素按 128」（纯色按覆盖率合成）。
#[allow(clippy::too_many_arguments)]
fn expect_blit(d: &TextureDesc, fb: &[u8], sx: i32, sy: i32, w: i32, h: i32, dx: i32, dy: i32, only: Option<Rect>, what: &str) {
    for y in 0..d.h() as i32 {
        for x in 0..d.w() as i32 {
            let base = checker(x, y);
            let inside = x >= dx && x < dx + w && y >= dy && y < dy + h;
            let clipped = only.map_or(true, |r| x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h);
            let mut want = [base[0], base[1], base[2], if d.alpha() { 255 } else { 0 }];
            if inside && clipped {
                let s = checker(x - dx + sx, y - dy + sy);
                let o = over_solid(base, s, 128);
                // 不透明目标面的保留字节恒 0；alpha 目标面上不透明像素压一层后仍是 255。
                want = [o[0], o[1], o[2], if d.alpha() { over_a(255, 128) } else { 0 }];
            }
            assert_eq!(rgba(fb, d, x, y), want, "{what}: pixel ({x},{y})");
        }
    }
}

#[test]
fn blit_under_alpha_with_overlap() {
    for fmt in FORMATS {
        for alpha_target in [false, true] {
            let d = desc(32, 16, 136, fmt, alpha_target);
            let bg = paint_bg(&d, checker);
            let ld = load();
            let dirty = pass_dirty(Rect::new(0, 0, 5, 16));
            // (sx, sy, w, h, dx, dy)
            let cases: [(i32, i32, i32, i32, i32, i32); 8] = [
                (0, 0, 8, 16, 24, 0),  // 不重叠
                (0, 0, 8, 16, 1, 0),   // 行内重叠，目的在源右
                (0, 0, 8, 16, -1, 0),  // 行内重叠，目的在源左（左缘出界裁掉）
                (0, 0, 16, 8, 0, 1),   // 上下重叠，目的在源下
                (0, 8, 16, 8, 0, 7),   // 上下重叠，目的在源上
                (0, 0, 8, 8, 1, 2),    // 对角
                (0, 0, 8, 8, 2, 1),    // 对角（另一组平移）
                (8, 0, 8, 16, 5, 0),   // 行内重叠，跨带
            ];
            for (sx, sy, w, h, dx, dy) in cases {
                let what = format!("blit ({sx},{sy},{w},{h})->({dx},{dy}) {fmt:?} alpha={alpha_target}");
                let fb = blit_half(&d, &bg, &ld, sx, sy, w, h, dx, dy, 128);
                expect_blit(&d, &fb, sx, sy, w, h, dx, dy, None, &what);
                // 脏区外不碰。
                let fb = blit_half(&d, &bg, &dirty, sx, sy, w, h, dx, dy, 128);
                expect_blit(&d, &fb, sx, sy, w, h, dx, dy, Some(Rect::new(0, 0, 5, 16)), &what);
                // 0：重叠拷贝也不改目标。
                let fb = blit_half(&d, &bg, &ld, sx, sy, w, h, dx, dy, 0);
                assert_eq!(fb, bg, "alpha 0 blit {what}");
            }
        }
    }
}

// —— 9. 裁剪与它的次序、脏区、padding、0 ——
#[test]
fn clip_order_dirty_and_zero() {
    for fmt in FORMATS {
        let d = desc(16, 16, 80, fmt, false);
        let bg = flat(&d, rgb_of(SAND));
        let mut enc = CommandEncoder::new();
        set_alpha(&mut enc, 128);
        enc.push_clip(Rect::new(4, 4, 8, 8)).unwrap();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        enc.pop_clip().unwrap();
        enc.fill_rect(Rect::new(0, 0, 2, 2), BLACK).unwrap();
        set_alpha(&mut enc, 255);
        enc.fill_rect(Rect::new(14, 14, 2, 2), WHITE).unwrap();
        let fb = run(&d, bg.clone(), &load(), &enc.finish());
        assert_eq!(rgba(&fb, &d, 1, 1)[..3], over_solid(rgb_of(SAND), rgb_of(BLACK), 128), "alpha outlives PopClip {fmt:?}");
        assert_eq!(rgba(&fb, &d, 7, 7)[..3], over_solid(rgb_of(SAND), rgb_of(WHITE), 128), "inside the clip {fmt:?}");
        assert_eq!(rgba(&fb, &d, 3, 7)[..3], rgb_of(SAND), "outside the clip {fmt:?}");
        assert_eq!(rgba(&fb, &d, 15, 15)[..3], rgb_of(WHITE), "SetAlpha(255) restores opaque {fmt:?}");
        assert_eq!(rgba(&fb, &d, 13, 13)[..3], rgb_of(SAND), "untouched {fmt:?}");
        // 脏区：只有脏区内落笔；行尾 padding 不碰。
        let mut enc = CommandEncoder::new();
        set_alpha(&mut enc, 128);
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        let fb = run(&d, bg.clone(), &pass_dirty(Rect::new(4, 4, 8, 8)), &enc.finish());
        assert_eq!(rgba(&fb, &d, 5, 5)[..3], over_solid(rgb_of(SAND), rgb_of(WHITE), 128), "inside the dirty rect {fmt:?}");
        assert_eq!(rgba(&fb, &d, 3, 5)[..3], rgb_of(SAND), "outside the dirty rect {fmt:?}");
        assert!(padding_untouched(&d, &fb), "padding untouched {fmt:?}");
        // 0：逐像素臂、蒙版、预乘图、一位透明键位图、重叠拷贝都不改目标。
        let dd = data();
        let mut zero = CommandEncoder::new();
        set_alpha(&mut zero, 0);
        zero.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        zero.fill_rect_a(Rect::new(0, 0, 16, 16), WHITE, 255).unwrap();
        zero.fill_rect_rounded(Rect::new(0, 0, 16, 16), 5, WHITE).unwrap();
        zero.draw_line(0, 0, 15, 15, WHITE).unwrap();
        zero.fill_mask(Mask { w: 4, h: 1, rows: &[255; 4] }, 0, 0, WHITE, MaskBlend::Text).unwrap();
        zero.draw_image(ImageSrc::PremulArgb { w: 4, h: 1, px: &dd.premul }, 0, 1, WHITE, None).unwrap();
        zero.draw_image(ImageSrc::Argb { w: 3, h: 2, px: &dd.argb }, 0, 3, WHITE, Some(BLACK)).unwrap();
        zero.draw_glyph_run(GlyphRun {
            atlas: &FontAtlas8x16,
            glyphs: &[GlyphPos { ch: b'#', x: 0, y: 8 }],
            fg: WHITE,
            bg: Some(BLACK),
        })
        .unwrap();
        zero.blit(Rect::new(0, 0, 8, 8), 1, 1).unwrap();
        assert_eq!(run(&d, bg, &load(), &zero.finish()), flat(&d, rgb_of(SAND)), "alpha 0 writes nothing {fmt:?}");
    }
}

// —— 10. alpha 目标面：一层压上去之后仍是预乘形 ——
#[test]
fn alpha_target_stays_premultiplied() {
    for fmt in FORMATS {
        let d = desc(16, 16, 80, fmt, true);
        let mut enc = CommandEncoder::new();
        set_alpha(&mut enc, 128);
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        enc.fill_mask(Mask { w: 1, h: 1, rows: &[255] }, 1, 0, WHITE, MaskBlend::Shape).unwrap();
        enc.draw_image(ImageSrc::PremulArgb { w: 1, h: 1, px: &[0xFFFF_FFFF] }, 2, 0, WHITE, None)
            .unwrap();
        enc.draw_image(ImageSrc::Argb { w: 1, h: 1, px: &[0xFFFF_0000] }, 3, 0, WHITE, None).unwrap();
        enc.draw_line(4, 0, 4, 0, GREEN).unwrap();
        enc.blit(Rect::new(0, 0, 1, 1), 5, 0).unwrap();
        // 再拷一颗带色的半透明源（在第 6 列放一枚预乘的红）：两个格式下 R 与 B 都没有对调。
        enc.draw_image(ImageSrc::PremulArgb { w: 1, h: 1, px: &[0x8080_0000] }, 6, 0, WHITE, None)
            .unwrap();
        enc.blit(Rect::new(6, 0, 1, 1), 7, 0).unwrap();
        let fb = run(&d, transparent(&d), &load(), &enc.finish());
        assert_eq!(rgba(&fb, &d, 0, 0), [128, 128, 128, 128], "half white over transparent {fmt:?}");
        // 第二层：128 的白压在 128 那一层上——手算 128 + round(128·127/255) = 128 + 64 = 192。
        let once = [128u8; 3];
        assert_eq!(over_solid(once, [255; 3], 128), [192; 3], "hand-computed second layer");
        assert_eq!(over_a(128, 128), 192, "hand-computed second layer alpha");
        assert_eq!(rgba(&fb, &d, 1, 0), [192, 192, 192, 192], "mask over it {fmt:?}");
        assert_eq!(rgba(&fb, &d, 2, 0), [192, 192, 192, 192], "premul image over it {fmt:?}");
        assert_eq!(rgba(&fb, &d, 3, 0), [192, 64, 64, 192], "keyed image over it {fmt:?}");
        assert_eq!(rgba(&fb, &d, 4, 0), [64, 192, 64, 192], "line over it {fmt:?}");
        // 拷贝：源 (0,0) 此刻是 (128, 128, 128, 128)，四通道乘一半得 64，压在 128 那一层上：
        // 64 + round(128·191/255) = 64 + 96 = 160；保留字节同理。
        assert_eq!(r255(128 * 191), 96, "hand-computed blit blend");
        assert_eq!(rgba(&fb, &d, 5, 0), [160, 160, 160, 160], "blit over it {fmt:?}");
        assert_eq!(rgba(&fb, &d, 8, 0), [128, 128, 128, 128], "untouched by the later commands {fmt:?}");
        // 第 6 列那枚预乘的半透明红 (128, 0, 0, 128) 四通道乘一半得 (64, 0, 0)，压在 128 那一层上：
        // 64 + round(128·191/255) = 64 + 96 = 160。拷到第 7 列时再乘一半：a 是 80、色是 (80, 48, 48)，
        // 压上去是 80 + round(128·175/255) = 80 + 88 = 168（绿蓝是 48 + 88 = 136）。
        assert_eq!(r255(128 * 191), 96, "hand-computed first blend");
        assert_eq!(r255(128 * 175), 88, "hand-computed second blend");
        assert_eq!(rgba(&fb, &d, 6, 0), [160, 96, 96, 160], "the half-transparent red source {fmt:?}");
        assert_eq!(
            rgba(&fb, &d, 7, 0),
            [168, 136, 136, 168],
            "a coloured half-transparent source keeps its channel order under alpha {fmt:?}"
        );
        for y in 0..16 {
            for x in 0..16 {
                let p = rgba(&fb, &d, x, y);
                assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3], "premultiplied at ({x},{y}) {fmt:?}: {p:?}");
            }
        }
    }
}
