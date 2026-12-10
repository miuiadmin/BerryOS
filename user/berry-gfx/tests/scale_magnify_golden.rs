//! 纯放大快路径的黄金验纸（像素级、字面常量——与 `golden.rs` 同一纪律：期望值不取自任何 src 函数，
//! 是按取样定义手算展开后写死的数）：
//!
//! - 预乘 2 倍放大（`PremulScaledArgb`）：2×2 的预乘源（全不透明、半透明、全透明各占一角）合到纯色底上，
//!   4×4 的每颗像素手算——2 倍放大时取样权重是四分之一的整数倍，源通道取 16 的倍数，手算里没有舍入；
//!   SrcOver 的逐通道加数（`src + round(dst·(255 − a)/255)`）逐项列出；
//! - 非预乘 2 倍放大（`RectArgb`，1 位透明键）：四角里一角透明——四角全不透明的像素走普通双线性，沾了透明角的
//!   像素只在不透明的角之间按权重平均（截断除法），权重和不到一半（128/256）的整颗不写；
//! - 整层不透明度（`SetAlpha`）：预乘源的四个通道同乘整层不透明度之后再 SrcOver。
//!
//! 两种像素序（Rgbx、Bgrx）各走一遍。目标面高不小于 16 行（`TextureDesc` 的字形蜂格下限）。

use berry_gfx::cmd::{Color, CommandEncoder, ImageSrc};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;

type Rgb = (u8, u8, u8);

const WHITE: Color = Color { r: 255, g: 255, b: 255 };
const FORMATS: [TextureFormat; 2] = [TextureFormat::Rgbx, TextureFormat::Bgrx];
/// 纯色底。
const BG: Rgb = (10, 20, 30);
const W: usize = 8;
const H: usize = 16;
const STRIDE: usize = 32;
/// 图落在 `(DX, DY)`，放大成 4×4。
const DX: usize = 1;
const DY: usize = 2;

/// 纯色底上按 `f` 录命令、回放：返回落在图位上的 4×4 像素，与「图位之外仍是底色」。
fn render<'a>(fmt: TextureFormat, f: impl FnOnce(&mut CommandEncoder<'a>)) -> ([[Rgb; 4]; 4], bool) {
    let d = TextureDesc::new(W, H, STRIDE, fmt).unwrap();
    let mut fb = vec![0u8; d.need_bytes()];
    for y in 0..H {
        for x in 0..W {
            fb[y * STRIDE + x * 4..y * STRIDE + x * 4 + 4].copy_from_slice(&fmt.pack(BG.0, BG.1, BG.2).to_le_bytes());
        }
    }
    let mut enc = CommandEncoder::new();
    f(&mut enc);
    Queue::new().submit(&enc.finish(), &mut fb, &d, &PassDescriptor::load()).unwrap();
    let at = |x: usize, y: usize| -> Rgb {
        let o = y * STRIDE + x * 4;
        let p = u32::from_le_bytes(fb[o..o + 4].try_into().unwrap());
        match fmt {
            TextureFormat::Rgbx => ((p >> 16) as u8, (p >> 8) as u8, p as u8),
            TextureFormat::Bgrx => (p as u8, (p >> 8) as u8, (p >> 16) as u8),
        }
    };
    let block = core::array::from_fn(|j| core::array::from_fn(|i| at(DX + i, DY + j)));
    let outside_ok = (0..H).all(|y| {
        (0..W).all(|x| {
            let inside = (DX..DX + 4).contains(&x) && (DY..DY + 4).contains(&y);
            inside || at(x, y) == BG
        })
    });
    (block, outside_ok)
}

/// 预乘 2 倍放大：源（行主序）p00 = A252 (192,32,112)、p01 = A252 (32,192,64)、p10 = A128 (128,0,64)、
/// p11 = 全透明。沿每一轴四颗目标像素的取样是 `[1,0] [3/4,1/4] [1/4,3/4] [0,1]`。
///
/// 取样（通道）：
/// - 第 0 行（只取源上行）：A252 的 (192,32,112) (152,72,100) (72,152,76) (32,192,64)；
/// - 第 1 行（3/4 上行 + 1/4 下行）：(221;176,24,100) (213;138,54,87) (197;62,114,61) (189;24,144,48)；
/// - 第 2 行（1/4 上行 + 3/4 下行）：(159;144,8,76) (135;110,18,61) (87;42,38,31) (63;8,48,16)；
/// - 第 3 行（只取源下行）：(128;128,0,64) (96;96,0,48) (32;32,0,16) 与全透明（不写）。
///
/// SrcOver 加到 (10,20,30) 上，各透明度加的数：252 → (0,0,0)，221 → (1,3,4)，213 → (2,3,5)，197 → (2,5,7)，
/// 189 → (3,5,8)，159 → (4,8,11)，135 → (5,9,14)，87 → (7,13,20)，63 → (8,15,23)，128 → (5,10,15)，
/// 96 → (6,12,19)，32 → (9,17,26)。
#[test]
fn golden_premul_magnify_two_x_literal() {
    let src: [u32; 4] = [0xFC_C0_20_70, 0xFC_20_C0_40, 0x80_80_00_40, 0x00_00_00_00];
    const EXPECT: [[Rgb; 4]; 4] = [
        [(192, 32, 112), (152, 72, 100), (72, 152, 76), (32, 192, 64)],
        [(177, 27, 104), (140, 57, 92), (64, 119, 68), (27, 149, 56)],
        [(148, 16, 87), (115, 27, 75), (49, 51, 51), (16, 63, 39)],
        [(133, 10, 79), (102, 12, 67), (41, 17, 42), BG],
    ];
    for fmt in FORMATS {
        let (block, outside_ok) = render(fmt, |e| {
            e.draw_image(ImageSrc::PremulScaledArgb { sw: 2, sh: 2, dw: 4, dh: 4, px: &src }, DX as i32, DY as i32, WHITE, None)
                .unwrap();
        });
        assert_eq!(block, EXPECT, "{fmt:?}");
        assert!(outside_ok, "{fmt:?}: 图位之外被动了");
    }
}

/// 非预乘 2 倍放大（1 位透明键）：源 q00 = (200,100,0)、q01 = (0,200,100)、q10 = (100,0,200)、q11 = 透明。
///
/// - 第 0 行与第 0 列（没沾透明角）：普通双线性——(200,100,0) (150,125,25) (50,175,75) (0,200,100) 与
///   (175,75,50) (125,25,150) (100,0,200)；
/// - 沾了透明角的像素在不透明的角之间按权重平均（权重是两轴 Q8 权重的积再取高 8 位）：(1,1) 的权重
///   144/48/48/16 → (140,100,60)；(2,1) 的 48/144/16/48 → (53,161,84)；(1,2) 的 48/16/144/48 → (115,38,146)；
///   (3,1) 只剩 q01 的 144+48 → q01；(1,3) 只剩 q10 的 144+48 → q10；
/// - 不透明的权重和不到 128 的整颗不写：(2,2) 是 112、(3,2) 与 (2,3) 是 64、(3,3) 是 0。
#[test]
fn golden_keyed_magnify_two_x_literal() {
    let src: [u32; 4] = [0xFF_C8_64_00, 0xFF_00_C8_64, 0xFF_64_00_C8, 0x00_00_00_00];
    const EXPECT: [[Rgb; 4]; 4] = [
        [(200, 100, 0), (150, 125, 25), (50, 175, 75), (0, 200, 100)],
        [(175, 75, 50), (140, 100, 60), (53, 161, 84), (0, 200, 100)],
        [(125, 25, 150), (115, 38, 146), BG, BG],
        [(100, 0, 200), (100, 0, 200), BG, BG],
    ];
    for fmt in FORMATS {
        let (block, outside_ok) = render(fmt, |e| {
            e.draw_image(
                ImageSrc::RectArgb { sw: 2, sh: 2, sx: 0, sy: 0, cw: 2, ch: 2, dw: 4, dh: 4, premul: false, px: &src },
                DX as i32,
                DY as i32,
                WHITE,
                None,
            )
            .unwrap();
        });
        assert_eq!(block, EXPECT, "{fmt:?}");
        assert!(outside_ok, "{fmt:?}: 图位之外被动了");
    }
}

/// 整层不透明度：一颗预乘源像素 A200 (100,60,20) 放大成 4×4。`SetAlpha(128)` 下四个通道先各乘 128/255
/// （四舍五入）得 A100 (50,30,10)，再 SrcOver 到 (10,20,30)：加 (6,12,18) 得 (56,42,28)；整层不透明度 255 时
/// 加 (2,4,6) 得 (102,64,26)。
#[test]
fn golden_premul_magnify_with_layer_alpha_literal() {
    let src: [u32; 1] = [0xC8_64_3C_14];
    for fmt in FORMATS {
        let (block, outside_ok) = render(fmt, |e| {
            e.set_alpha(128).unwrap();
            e.draw_image(ImageSrc::PremulScaledArgb { sw: 1, sh: 1, dw: 4, dh: 4, px: &src }, DX as i32, DY as i32, WHITE, None)
                .unwrap();
        });
        assert!(block.iter().all(|row| row.iter().all(|p| *p == (56, 42, 28))), "{fmt:?}: {block:?}");
        assert!(outside_ok, "{fmt:?}: 图位之外被动了");
        let (block, outside_ok) = render(fmt, |e| {
            e.draw_image(ImageSrc::PremulScaledArgb { sw: 1, sh: 1, dw: 4, dh: 4, px: &src }, DX as i32, DY as i32, WHITE, None)
                .unwrap();
        });
        assert!(block.iter().all(|row| row.iter().all(|p| *p == (102, 64, 26))), "{fmt:?}: {block:?}");
        assert!(outside_ok, "{fmt:?}: 图位之外被动了");
    }
}
