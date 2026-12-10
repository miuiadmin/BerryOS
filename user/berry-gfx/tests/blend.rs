//! 混合面的回放验纸：半透明矩形（`FillRectA`）、蒙版着色（`FillMask`）、
//! 圆角抗锯齿（`FillRectRoundedA`）与预乘图像（`ImageSrc::PremulArgb`、
//! `ImageSrc::PremulScaledArgb`）——公式对拍、端点恒等、裁剪与脏区包容、
//! 行尾 padding、拒面、敌意几何与定种随机命令流；一批带落点的蒙版
//! （`FillMasks`）与逐条 `FillMask` 的等价性同在此验。
//!
//! 判据的参考值一律在测试里独立算（整数式或 f64），不走 `blend` 的函数——
//! 回放臂接错算子、接错通道序、接错覆盖率都在此现形。

use berry_gfx::cmd::{Cmd, CmdError, Color, CommandEncoder, DisplayList, ImageSrc, Mask, MaskBlend, MaskRef, Rect};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::{Queue, SubmitError};

const WHITE: Color = Color { r: 255, g: 255, b: 255 };
const RED: Color = Color { r: 255, g: 0, b: 0 };
const TEAL: Color = Color { r: 12, g: 200, b: 180 };

/// 一帧：几何 + 缓冲，像素读写都过格式拆装。
struct Frame {
    d: TextureDesc,
    fb: Vec<u8>,
}

impl Frame {
    fn new(w: usize, h: usize, stride: usize, fmt: TextureFormat, fill: u8) -> Frame {
        let d = TextureDesc::new(w, h, stride, fmt).unwrap();
        Frame { d, fb: vec![fill; d.need_bytes()] }
    }

    /// 读单像素的 RGB → `[r, g, b]`。
    fn rgb(&self, x: i32, y: i32) -> [u8; 3] {
        let p = u32::from_le_bytes(self.raw(x, y));
        match self.d.format() {
            TextureFormat::Rgbx => [(p >> 16) as u8, (p >> 8) as u8, p as u8],
            TextureFormat::Bgrx => [p as u8, (p >> 8) as u8, (p >> 16) as u8],
        }
    }

    /// 读整像素的四个字节（小端序，保留字节在最末）。
    fn raw(&self, x: i32, y: i32) -> [u8; 4] {
        let o = y as usize * self.d.stride() + x as usize * 4;
        self.fb[o..o + 4].try_into().unwrap()
    }

    fn submit(&mut self, dl: &DisplayList<'_>, pass: &PassDescriptor) -> Result<(), SubmitError> {
        Queue::new().submit(dl, &mut self.fb, &self.d, pass)
    }
}

fn load() -> PassDescriptor {
    PassDescriptor::load()
}

fn dirty(r: Rect) -> PassDescriptor {
    PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(r))
}

const FORMATS: [TextureFormat; 2] = [TextureFormat::Rgbx, TextureFormat::Bgrx];

/// 四舍五入除以 255（测试侧的参考式——用真除法，不走被测的无除法形）。
fn r255(x: u32) -> u8 {
    ((x + 127) / 255) as u8
}

// —— 半透明矩形：不透明时与 FillRect 逐字节同；零透明度一个字节都不写 ——
#[test]
fn fill_rect_a_opaque_equals_fill_rect_and_zero_untouched() {
    for fmt in FORMATS {
        let (mut a, mut b) = (Frame::new(16, 16, 64, fmt, 0x11), Frame::new(16, 16, 64, fmt, 0x11));
        let mut e1 = CommandEncoder::new();
        e1.fill_rect_a(Rect::new(-2, 3, 9, 20), TEAL, 255).unwrap();
        let mut e2 = CommandEncoder::new();
        e2.fill_rect(Rect::new(-2, 3, 9, 20), TEAL).unwrap();
        a.submit(&e1.finish(), &load()).unwrap();
        b.submit(&e2.finish(), &load()).unwrap();
        assert_eq!(a.fb, b.fb, "{fmt:?}：alpha=255 须与 FillRect 逐字节同");
        assert_eq!(a.rgb(4, 4), [12, 200, 180]);

        let mut z = Frame::new(16, 16, 64, fmt, 0xEE);
        let mut e3 = CommandEncoder::new();
        e3.fill_rect_a(Rect::new(0, 0, 16, 16), TEAL, 0).unwrap();
        z.submit(&e3.finish(), &load()).unwrap();
        assert!(z.fb.iter().all(|&b| b == 0xEE), "{fmt:?}：alpha=0 不写");
    }
}

// —— 半透明矩形：公式、通道序与保留字节（两种格式各验一遍）——
#[test]
fn fill_rect_a_formula_channel_order_and_reserved_byte() {
    let base = [30u8, 90, 170];
    let mut packed_px = Vec::new();
    for fmt in FORMATS {
        let mut f = Frame::new(8, 16, 32, fmt, 0xEE);
        let mut e = CommandEncoder::new();
        e.fill_rect(Rect::new(0, 0, 8, 16), Color { r: base[0], g: base[1], b: base[2] }).unwrap();
        e.fill_rect_a(Rect::new(0, 0, 8, 16), TEAL, 77).unwrap();
        f.submit(&e.finish(), &load()).unwrap();
        // out = round((src·a + dst·(255 − a)) / 255)，逐通道独立。
        let want = [
            r255(12 * 77 + 30 * 178),
            r255(200 * 77 + 90 * 178),
            r255(180 * 77 + 170 * 178),
        ];
        for y in 0..16 {
            for x in 0..8 {
                assert_eq!(f.rgb(x as i32, y as i32), want, "{fmt:?} @({x},{y})");
                assert_eq!(f.raw(x as i32, y as i32)[3], 0, "{fmt:?} 保留字节恒 0 @({x},{y})");
            }
        }
        packed_px.push(u32::from_le_bytes(f.raw(3, 5)));
        // 整像素 = 格式的 pack（通道序随格式走）。
        assert_eq!(packed_px[packed_px.len() - 1], fmt.pack(want[0], want[1], want[2]));
    }
    assert_ne!(packed_px[0], packed_px[1], "Rgbx 与 Bgrx 的整像素互为 R/B 换位");
}

// —— 半透明矩形：脏区外一字节不动；行尾 padding 不动 ——
#[test]
fn fill_rect_a_dirty_containment_and_stride_padding() {
    // 16×16、stride=80（行内容 64B + 16B padding）。
    let mut f = Frame::new(16, 16, 80, TextureFormat::Bgrx, 0xEE);
    let mut e = CommandEncoder::new();
    e.fill_rect_a(Rect::new(-100, -100, 400, 400), WHITE, 200).unwrap();
    f.submit(&e.finish(), &dirty(Rect::new(4, 5, 3, 2))).unwrap();
    let want = [r255(255 * 200 + 238 * 55); 3];
    for y in 0..16 {
        for x in 0..16 {
            let inside = (4..7).contains(&x) && (5..7).contains(&y);
            let expect = if inside { want } else { [0xEE; 3] };
            assert_eq!(f.rgb(x as i32, y as i32), expect, "@({x},{y})");
        }
        if y < 15 {
            assert_eq!(&f.fb[y * 80 + 64..y * 80 + 80], &[0xEE; 16], "padding y={y}");
        }
    }
}

// —— 蒙版着色：全覆盖直写、零覆盖不写、中间值走选定的混合（两种格式）——
#[test]
fn fill_mask_full_zero_and_partial_coverage() {
    let rows = [255u8, 128, 0, 0, 77, 255];
    let base = [200u8, 40, 90];
    // 线性光配比的 f64 参考：解码 → 配比 → 编码。
    let lin = |v: u8| -> f64 {
        let s = v as f64 / 255.0;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let enc = |l: f64| -> u8 {
        let v = if l <= 0.0031308 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        (v * 255.0).round() as u8
    };
    for fmt in FORMATS {
        let mut f = Frame::new(8, 16, 32, fmt, 0xEE);
        let mut e = CommandEncoder::new();
        e.fill_rect(Rect::new(0, 0, 8, 16), Color { r: base[0], g: base[1], b: base[2] }).unwrap();
        e.fill_mask(Mask { w: 3, h: 2, rows: &rows }, 2, 3, WHITE, MaskBlend::Text).unwrap();
        f.submit(&e.finish(), &load()).unwrap();
        assert_eq!(f.rgb(2, 3), [255; 3], "全覆盖 = 不透明色");
        assert_eq!(f.rgb(4, 3), base, "零覆盖 = 底色原样");
        assert_eq!(f.rgb(2, 4), base, "零覆盖 = 底色原样（第二行首）");
        assert_eq!(f.rgb(4, 4), [255; 3]);
        assert_eq!(f.rgb(5, 3), base, "蒙版右外未写");
        assert_eq!(f.rgb(2, 5), base, "蒙版下外未写");
        for (x, y, c) in [(3i32, 3i32, 128.0f64), (3, 4, 77.0)] {
            for ch in 0..3 {
                let want = enc((lin(255) * c + lin(base[ch]) * (255.0 - c)) / 255.0);
                let got = f.rgb(x, y)[ch];
                assert!((got as i32 - want as i32).abs() <= 1, "{fmt:?} 文字混合 @({x},{y}) 通道 {ch}: {got} vs {want}");
            }
        }
    }
}

// —— 形状混合是 sRGB 域直混，与文字混合确实是两条算子 ——
#[test]
fn fill_mask_shape_blend_is_plain_and_differs_from_text() {
    let rows = [128u8];
    let mut outs = Vec::new();
    for mode in [MaskBlend::Text, MaskBlend::Shape] {
        let mut f = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0);
        let mut e = CommandEncoder::new();
        e.fill_mask(Mask { w: 1, h: 1, rows: &rows }, 0, 0, WHITE, mode).unwrap();
        f.submit(&e.finish(), &load()).unwrap();
        outs.push(f.rgb(0, 0));
    }
    assert_eq!(outs[1], [128; 3], "形状混合：255·128/255 = 128");
    assert_eq!(outs[0], [188; 3], "文字混合：线性光配比后 50% 亮度落在 188");
}

// —— 蒙版着色：出界裁剪与脏区包容 ——
#[test]
fn fill_mask_clips_and_stays_in_dirty_region() {
    let rows = [255u8; 100]; // 10×10
    let mut f = Frame::new(16, 16, 64, TextureFormat::Rgbx, 0xEE);
    let mut e = CommandEncoder::new();
    e.fill_mask(Mask { w: 10, h: 10, rows: &rows }, -4, -4, RED, MaskBlend::Shape).unwrap();
    e.fill_mask(Mask { w: 10, h: 10, rows: &rows }, 12, 6, RED, MaskBlend::Shape).unwrap();
    f.submit(&e.finish(), &dirty(Rect::new(1, 1, 5, 5))).unwrap();
    for y in 0..16 {
        for x in 0..16 {
            // 第一块可见 [0,6)×[0,6)；第二块可见 [12,16)×[6,16)；脏区 [1,6)×[1,6)。
            let hit = (1..6).contains(&x) && (1..6).contains(&y);
            let expect = if hit { [255, 0, 0] } else { [0xEE; 3] };
            assert_eq!(f.rgb(x as i32, y as i32), expect, "@({x},{y})");
        }
    }
}

// —— 蒙版恰长拒面：submit 先验后写，合法的前序命令也一笔不落 ——
#[test]
fn fill_mask_rejects_malformed_mask_before_any_write() {
    let rows = [255u8; 4];
    let mut f = Frame::new(16, 16, 64, TextureFormat::Rgbx, 0);
    let mut e = CommandEncoder::new();
    e.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
    e.fill_mask(Mask { w: 3, h: 2, rows: &rows }, 0, 0, RED, MaskBlend::Text).unwrap();
    assert_eq!(f.submit(&e.finish(), &load()), Err(SubmitError::MaskPixelMismatch { index: 1 }));
    assert!(f.fb.iter().all(|&b| b == 0), "拒面零半执行");
    // 长切片同样拒。
    let mut e = CommandEncoder::new();
    e.fill_mask(Mask { w: 2, h: 1, rows: &rows }, 0, 0, RED, MaskBlend::Text).unwrap();
    assert_eq!(f.submit(&e.finish(), &load()), Err(SubmitError::MaskPixelMismatch { index: 0 }));
    // 零尺寸空蒙版放行（空操作）。
    let empty: [u8; 0] = [];
    let mut e = CommandEncoder::new();
    e.fill_mask(Mask { w: 0, h: 7, rows: &empty }, 0, 0, RED, MaskBlend::Text).unwrap();
    e.fill_mask(Mask { w: 7, h: 0, rows: &empty }, 0, 0, RED, MaskBlend::Text).unwrap();
    f.submit(&e.finish(), &load()).unwrap();
    assert!(f.fb.iter().all(|&b| b == 0), "空蒙版不写");
}

// —— 新的带矩形命令的负宽高拒面同既有命令 ——
#[test]
fn new_rect_commands_reject_negative_extent() {
    let mut dl = DisplayList::new();
    assert_eq!(
        dl.push(Cmd::FillRectA { rect: Rect::new(0, 0, -1, 4), color: WHITE, alpha: 9 }),
        Err(CmdError::BadRect)
    );
    assert_eq!(
        dl.push(Cmd::FillRectRoundedA { rect: Rect::new(0, 0, 4, -1), radius: 2, color: WHITE, alpha: 9 }),
        Err(CmdError::BadRect)
    );
    assert!(dl.is_empty());
}

// —— 圆角抗锯齿：零半径即半透明矩形；内部不透明、角外不写、弧上有过渡色 ——
#[test]
fn fill_rect_rounded_a_zero_radius_and_interior() {
    for fmt in FORMATS {
        let (mut a, mut b) = (Frame::new(24, 24, 96, fmt, 0xEE), Frame::new(24, 24, 96, fmt, 0xEE));
        let mut e1 = CommandEncoder::new();
        e1.fill_rect_rounded_a(Rect::new(2, 3, 19, 17), 0, TEAL, 90).unwrap();
        let mut e2 = CommandEncoder::new();
        e2.fill_rect_a(Rect::new(2, 3, 19, 17), TEAL, 90).unwrap();
        a.submit(&e1.finish(), &load()).unwrap();
        b.submit(&e2.finish(), &load()).unwrap();
        assert_eq!(a.fb, b.fb, "{fmt:?}：零半径与 FillRectA 逐字节同");
    }
    let mut f = Frame::new(64, 48, 256, TextureFormat::Bgrx, 0xEE);
    let mut e = CommandEncoder::new();
    e.fill_rect_rounded_a(Rect::new(4, 4, 40, 24), 8, RED, 255).unwrap();
    f.submit(&e.finish(), &load()).unwrap();
    // 矩形占 x ∈ [4,44)、y ∈ [4,28)，半径 8：四个角的弧心在 (12,12)、(36,12)、(12,20)、(36,20)。
    let out = [0xEE; 3];
    let ink = [255, 0, 0];
    for (x, y, want) in [
        (4, 4, out),   // 角外
        (5, 5, out),   // 弧外第二格（最近点离弧心 9.9 > 8）
        (3, 15, out),  // 左外
        (44, 15, out), // 右外
        (12, 3, out),  // 上外
        (12, 28, out), // 下外
        (12, 4, ink),  // 上带
        (12, 27, ink), // 下带
        (4, 15, ink),  // 左中带
        (43, 15, ink), // 右中带
        (11, 11, ink), // 弧心内
        (36, 20, ink), // 几何中心
    ] {
        assert_eq!(f.rgb(x, y), want, "@({x},{y})");
    }
    // 弧上有过渡色：左上角的第一行（y=4）既有过渡色像素，也有全覆盖像素。
    let row: Vec<u8> = (4..12).map(|x| f.rgb(x, 4)[0]).collect();
    assert!(row.iter().any(|&v| v > 0 && v < 255), "圆角第一行须有过渡色：{row:?}");
    assert!(row.iter().any(|&v| v == 255), "圆角第一行须有全覆盖像素：{row:?}");
}

// —— 圆角抗锯齿：覆盖率积分等于几何面积；左右、上下镜像逐像素对称 ——
#[test]
fn fill_rect_rounded_a_coverage_integral_and_symmetry() {
    // 64×32、半径 16 的胶囊形：面积 = w·h − (4 − π)·r²。
    let (w, h, r) = (64usize, 32usize, 16usize);
    let mut f = Frame::new(w, h, w * 4, TextureFormat::Rgbx, 0);
    let mut e = CommandEncoder::new();
    e.fill_rect_rounded_a(Rect::new(0, 0, w as i32, h as i32), r as u32, WHITE, 255).unwrap();
    f.submit(&e.finish(), &load()).unwrap();
    let mut ink = 0f64;
    let mut edge = 0usize;
    for y in 0..h {
        for x in 0..w {
            let v = f.rgb(x as i32, y as i32)[0];
            ink += v as f64 / 255.0;
            if (1..=254).contains(&v) {
                edge += 1;
            }
            assert_eq!(v, f.rgb((w - 1 - x) as i32, y as i32)[0], "左右镜像 @({x},{y})");
            assert_eq!(v, f.rgb(x as i32, (h - 1 - y) as i32)[0], "上下镜像 @({x},{y})");
        }
    }
    let area = (w * h) as f64 - (4.0 - std::f64::consts::PI) * (r * r) as f64;
    assert!((ink - area).abs() < 1.0, "覆盖率积分 {ink:.3} 须等于胶囊面积 {area:.3}");
    // 弧上过渡色像素数与弧长同量级（抗锯齿在岗，不是整数内缩的硬边）。
    let arc = 2.0 * std::f64::consts::PI * r as f64;
    assert!(edge as f64 > arc * 0.8 && (edge as f64) < arc * 2.0, "过渡色像素 {edge} 须与弧长 {arc:.1} 同量级");
}

// —— 圆角抗锯齿：半径超半边收成圆；一格与窄条也收敛；帧外与零尺寸不炸 ——
#[test]
fn fill_rect_rounded_a_radius_clamp_and_tiny_shapes() {
    let mut f = Frame::new(64, 48, 256, TextureFormat::Rgbx, 0);
    let mut e = CommandEncoder::new();
    e.fill_rect_rounded_a(Rect::new(0, 0, 32, 32), 4000, WHITE, 255).unwrap(); // 收成半径 16 的圆
    e.fill_rect_rounded_a(Rect::new(60, 60, 10, 10), 3, WHITE, 255).unwrap(); // 全在帧外
    e.fill_rect_rounded_a(Rect::new(40, 40, 1, 1), 6, WHITE, 255).unwrap(); // 半径夹到 0
    e.fill_rect_rounded_a(Rect::new(48, 40, 7, 3), 5, WHITE, 255).unwrap(); // 半径夹到 1
    e.fill_rect_rounded_a(Rect::new(0, 0, 0, 0), 5, WHITE, 255).unwrap();
    f.submit(&e.finish(), &load()).unwrap();
    assert_eq!(f.rgb(40, 40), [255; 3], "1×1 全覆盖");
    assert_eq!(f.rgb(51, 41), [255; 3], "7×3 的中心全覆盖");
    let mut ink = 0f64;
    for y in 0..48 {
        for x in 0..64 {
            ink += f.rgb(x as i32, y as i32)[0] as f64 / 255.0;
        }
    }
    let pi = std::f64::consts::PI;
    let want = pi * 16.0 * 16.0 + 1.0 + (21.0 - (4.0 - pi));
    assert!((ink - want).abs() < 1.5, "总墨量 {ink:.3} 须等于圆加两个小件 {want:.3}");
}

// —— 圆角抗锯齿：半透明时各像素按覆盖率合成；脏区外与弧外不动 ——
#[test]
fn fill_rect_rounded_a_alpha_and_dirty() {
    let mut f = Frame::new(64, 48, 256, TextureFormat::Bgrx, 0xEE);
    let mut e = CommandEncoder::new();
    e.fill_rect_rounded_a(Rect::new(4, 4, 40, 24), 8, WHITE, 128).unwrap();
    f.submit(&e.finish(), &dirty(Rect::new(0, 0, 48, 16))).unwrap();
    // 哨兵底 0xEE 上盖半透明白：out = round((255·128 + 238·127) / 255) = 247。
    assert_eq!(f.rgb(12, 4), [247; 3], "带内");
    assert_eq!(f.rgb(12, 27), [0xEE; 3], "脏区外不写");
    assert_eq!(f.rgb(4, 4), [0xEE; 3], "脏区内、弧外不写");
    let row: Vec<u8> = (4..12).map(|x| f.rgb(x, 4)[0]).collect();
    assert!(row.iter().any(|&v| v > 0xEE && v < 255), "弧上有过渡色：{row:?}");
}

// —— 预乘图像 1:1：不透明像素直写、全透明连保留字节都不碰、半透明按 SrcOver ——
#[test]
fn premul_argb_blends_and_skips_transparent() {
    // 1×3：不透明红 / 全透明 / 半透明灰（预乘 0x808080、A=0x80）。
    let px = [0xFFFF_0000u32, 0x0000_0000, 0x8080_8080];
    for fmt in FORMATS {
        let mut f = Frame::new(8, 16, 32, fmt, 0xEE);
        let mut e = CommandEncoder::new();
        e.draw_image(ImageSrc::PremulArgb { w: 1, h: 3, px: &px }, 2, 3, WHITE, None).unwrap();
        f.submit(&e.finish(), &load()).unwrap();
        assert_eq!(f.rgb(2, 3), [255, 0, 0], "不透明像素直写");
        assert_eq!(f.raw(2, 4), [0xEE; 4], "全透明像素连保留字节都不碰");
        let over = 0x80u8 + r255(238 * 127);
        assert_eq!(f.rgb(2, 5), [over; 3], "半透明 = p + round(dst·(255 − a)/255)");
        assert_eq!(f.rgb(3, 3), [0xEE; 3], "右邻未写");
        assert_eq!(f.rgb(2, 6), [0xEE; 3], "下邻未写");
    }
}

// —— 预乘图像：违例的非预乘像素饱和不回绕；恰长拒面；出界裁剪 ——
#[test]
fn premul_argb_saturates_rejects_and_clips() {
    let bad = [0x40FF_FF20u32]; // 通道大于 A 的违例像素
    let mut f = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0xFF);
    let mut e = CommandEncoder::new();
    e.draw_image(ImageSrc::PremulArgb { w: 1, h: 1, px: &bad }, 0, 0, WHITE, None).unwrap();
    f.submit(&e.finish(), &load()).unwrap();
    let want = [255u8, 255, 0x20 + r255(255 * 191)];
    assert_eq!(f.rgb(0, 0), want, "饱和夹在 255");

    let four = [0u32; 4];
    let mut e = CommandEncoder::new();
    e.draw_image(ImageSrc::PremulArgb { w: 3, h: 2, px: &four }, 0, 0, WHITE, None).unwrap();
    assert_eq!(f.submit(&e.finish(), &load()), Err(SubmitError::ImagePixelMismatch { index: 0 }));

    let green = [0xFF00_FF00u32; 4];
    let mut g = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0);
    let mut e = CommandEncoder::new();
    e.draw_image(ImageSrc::PremulArgb { w: 2, h: 2, px: &green }, -1, -1, WHITE, None).unwrap();
    e.draw_image(ImageSrc::PremulArgb { w: 2, h: 2, px: &green }, 7, 14, WHITE, None).unwrap();
    g.submit(&e.finish(), &load()).unwrap();
    // 左上块占 x ∈ [-1,1)、y ∈ [-1,1)：只剩 (0,0) 可见；右下块占 x ∈ [7,9)、y ∈ [14,16)。
    for (x, y) in [(0, 0), (7, 14), (7, 15)] {
        assert_eq!(g.rgb(x, y), [0, 255, 0], "可见像素 ({x},{y})");
    }
    for (x, y) in [(1, 0), (0, 1), (6, 15), (7, 13), (5, 5)] {
        assert_eq!(g.rgb(x, y), [0, 0, 0], "图外 ({x},{y}) 未写");
    }
}

// —— 预乘缩放：目标几何等于源几何时与 1:1 逐字节同；零尺寸与恰长拒面 ——
#[test]
fn premul_scaled_identity_and_rejections() {
    let px: Vec<u32> = (0..12u32)
        .map(|i| ((i * 20 + 5) % 256) << 24 | 0x0011_2233u32.wrapping_add(i * 0x0101_01))
        .collect();
    let blank = Frame::new(8, 16, 32, TextureFormat::Bgrx, 0x5A);
    let (mut a, mut b) = (
        Frame::new(8, 16, 32, TextureFormat::Bgrx, 0x5A),
        Frame::new(8, 16, 32, TextureFormat::Bgrx, 0x5A),
    );
    let mut e1 = CommandEncoder::new();
    e1.draw_image(ImageSrc::PremulScaledArgb { sw: 3, sh: 4, dw: 3, dh: 4, px: &px }, 1, 2, WHITE, None).unwrap();
    let mut e2 = CommandEncoder::new();
    e2.draw_image(ImageSrc::PremulArgb { w: 3, h: 4, px: &px }, 1, 2, WHITE, None).unwrap();
    a.submit(&e1.finish(), &load()).unwrap();
    b.submit(&e2.finish(), &load()).unwrap();
    assert_eq!(a.fb, b.fb, "1:1 的缩放面须与直画逐字节同");
    assert_ne!(a.fb, blank.fb, "确实画上了东西");

    for bad in [
        ImageSrc::PremulScaledArgb { sw: 3, sh: 4, dw: 0, dh: 4, px: &px },
        ImageSrc::PremulScaledArgb { sw: 3, sh: 4, dw: 3, dh: 0, px: &px },
        ImageSrc::PremulScaledArgb { sw: 4, sh: 4, dw: 3, dh: 4, px: &px },
        ImageSrc::PremulScaledArgb { sw: 0, sh: 4, dw: 3, dh: 4, px: &px },
        ImageSrc::PremulScaledArgb { sw: 3, sh: 4, dw: 3, dh: 4, px: &px[..11] },
    ] {
        let mut e = CommandEncoder::new();
        e.draw_image(bad, 0, 0, WHITE, None).unwrap();
        assert_eq!(b.submit(&e.finish(), &load()), Err(SubmitError::ImagePixelMismatch { index: 0 }));
    }
}

// —— 预乘缩放：放大是夹边线性插值，透明底不向边缘渗色 ——
#[test]
fn premul_scaled_upscale_is_premultiplied_bilinear() {
    // 2×2：左上不透明红、右上与左下全透明黑、右下不透明蓝；放大到 8×8。
    let src = [0xFFFF_0000u32, 0x0000_0000, 0x0000_0000, 0xFF00_00FF];
    let mut f = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0);
    let mut e = CommandEncoder::new();
    e.draw_image(ImageSrc::PremulScaledArgb { sw: 2, sh: 2, dw: 8, dh: 8, px: &src }, 0, 0, WHITE, None).unwrap();
    f.submit(&e.finish(), &load()).unwrap();
    // 参考：目标像素中心映射到源坐标 (o + 1/2)/4，夹到首末源像素中心 [0.5, 1.5]，
    // 四颗样本按 1 − |样本中心 − 映射点| 的三角权重在预乘域里插值。
    let center = |o: usize| ((o as f64 + 0.5) / 4.0).clamp(0.5, 1.5);
    let chan = |p: u32, k: usize| ((p >> (16 - 8 * k)) & 0xFF) as f64;
    let alpha = |p: u32| (p >> 24) as f64;
    for y in 0..8usize {
        for x in 0..8usize {
            let (cx, cy) = (center(x), center(y));
            let (tx, ty) = (cx - 0.5, cy - 0.5);
            let mut out = [0f64; 4];
            for (j, wy) in [(0usize, 1.0 - ty), (1, ty)] {
                for (i, wx) in [(0usize, 1.0 - tx), (1, tx)] {
                    let p = src[j * 2 + i];
                    for k in 0..3 {
                        out[k] += chan(p, k) * wx * wy;
                    }
                    out[3] += alpha(p) * wx * wy;
                }
            }
            let a = out[3].round() as i32;
            let got = f.rgb(x as i32, y as i32);
            if a == 0 {
                assert_eq!(got, [0, 0, 0], "全透明不写 @({x},{y})");
                continue;
            }
            for k in 0..3 {
                let want = out[k].round() as i32;
                assert!((got[k] as i32 - want).abs() <= 1, "@({x},{y}) 通道 {k}: {} vs {want}（a={a}）", got[k]);
            }
        }
    }
    // 渗色锚点：红与全透明黑按 1:7 插值仍是纯红（非预乘插值会掺进暗灰）。
    assert_eq!(f.rgb(5, 0), [32, 0, 0]);
    assert_eq!(f.rgb(0, 5), [32, 0, 0]);
    for x in 0..8 {
        assert_eq!(f.rgb(x, 8), [0, 0, 0], "图下方 ({x},8) 未写");
        assert_eq!(f.rgb(x, 15), [0, 0, 0], "图下方 ({x},15) 未写");
    }
}

// —— 预乘缩放：缩小是面积平均；非等方缩放两轴各走各的权重 ——
#[test]
fn premul_scaled_downscale_is_area_average() {
    // 4×4 全不透明，G = x、B = 10·y。
    let src: Vec<u32> = (0..16)
        .map(|i| 0xFF00_0000u32 | ((i % 4) as u32) << 8 | (10 * (i / 4)) as u32)
        .collect();
    let mut f = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0);
    let mut e = CommandEncoder::new();
    e.draw_image(ImageSrc::PremulScaledArgb { sw: 4, sh: 4, dw: 1, dh: 1, px: &src }, 0, 0, WHITE, None).unwrap();
    f.submit(&e.finish(), &load()).unwrap();
    assert_eq!(f.rgb(0, 0), [0, 2, 15], "16 像素的面积平均：G 均值 1.5 进成 2、B 均值 15");

    // 3×3 → 2×2：每个输出像素覆盖 1.5×1.5 的源区，边上的半格按分数权重计入。
    let s9: Vec<u32> = (0..9)
        .map(|i| 0xFF00_0000u32 | ((i % 3) as u32) << 16 | (10 * (i / 3)) as u32)
        .collect();
    let mut g = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0);
    let mut e = CommandEncoder::new();
    e.draw_image(ImageSrc::PremulScaledArgb { sw: 3, sh: 3, dw: 2, dh: 2, px: &s9 }, 0, 0, WHITE, None).unwrap();
    g.submit(&e.finish(), &load()).unwrap();
    let avg = |o: usize, v: &dyn Fn(usize) -> f64| -> f64 {
        (0..3)
            .map(|i| v(i) * (((i + 1) as f64).min(1.5 * o as f64 + 1.5) - (i as f64).max(1.5 * o as f64)).max(0.0))
            .sum::<f64>()
            / 1.5
    };
    for y in 0..2usize {
        for x in 0..2usize {
            let (r, b) = (avg(x, &|i| i as f64), avg(y, &|j| (10 * j) as f64));
            let got = g.rgb(x as i32, y as i32);
            assert!((got[0] as i32 - r.round() as i32).abs() <= 1, "R @({x},{y}): {} vs {r}", got[0]);
            assert!((got[2] as i32 - b.round() as i32).abs() <= 1, "B @({x},{y}): {} vs {b}", got[2]);
        }
    }

    // 非等方：4×2（R = x、B = 10·y）缩成 2×4——横向面积平均、纵向夹边插值。
    // 纵向目标像素中心映射到源坐标 0.25、0.75、1.25、1.75，夹到 [0.5, 1.5] 后
    // 取下方样本的权重是 0、0.25、0.75、1——B 依次是 0、2.5、7.5、10。
    let s42: Vec<u32> = (0..8)
        .map(|i| 0xFF00_0000u32 | ((i % 4) as u32) << 16 | (10 * (i / 4)) as u32)
        .collect();
    let mut h = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0);
    let mut e = CommandEncoder::new();
    e.draw_image(ImageSrc::PremulScaledArgb { sw: 4, sh: 2, dw: 2, dh: 4, px: &s42 }, 0, 0, WHITE, None).unwrap();
    h.submit(&e.finish(), &load()).unwrap();
    let want: [(i32, i32, f64, f64); 8] = [(0, 0, 0.5, 0.0), (0, 1, 0.5, 2.5), (0, 2, 0.5, 7.5), (0, 3, 0.5, 10.0), (1, 0, 2.5, 0.0), (1, 1, 2.5, 2.5), (1, 2, 2.5, 7.5), (1, 3, 2.5, 10.0)];
    for (x, y, r, b) in want {
        let got = h.rgb(x, y);
        assert!((got[0] as i32 - r.round() as i32).abs() <= 1, "R @({x},{y}): {} vs {r}", got[0]);
        assert!((got[2] as i32 - b.round() as i32).abs() <= 1, "B @({x},{y}): {} vs {b}", got[2]);
    }
}

// —— 定种随机命令流：良构流只画进脏区；任一位置塞进畸形载荷即整流拒收且零落笔 ——
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    fn below(&mut self, n: u32) -> u32 {
        self.next() % n
    }
}

/// 随机坐标：常规值、负值与敌意巨值都取到。
fn coord(rng: &mut Lcg) -> i32 {
    [0, 1, 2, 7, 15, 16, 31, 40, -1, -5, -40, i32::MIN, i32::MAX / 2, i32::MAX][(rng.below(14)) as usize]
}

/// 造一条命令。`malformed` 只把载荷改成恰长破裂或零尺寸，随机数的消耗
/// 次序不变——同一种子下良构流与畸形流逐条同形，只有第 `bad` 条不同。
fn one_cmd<'a>(rng: &mut Lcg, px: &'a [u32], mask: &'a [u8], malformed: bool) -> Cmd<'a> {
    let (x, y, w, h, r) = (coord(rng), coord(rng), coord(rng), coord(rng), rng.below(300));
    let color = Color { r: rng.next() as u8, g: rng.next() as u8, b: rng.next() as u8 };
    let alpha = rng.next() as u8;
    let mode = if rng.below(2) == 0 { MaskBlend::Text } else { MaskBlend::Shape };
    let (p1, p2) = (rng.below(9), rng.below(9));
    let (p3, p4) = (rng.below(7) + 1, rng.below(7) + 1);
    let (p5, p6) = (rng.below(20) + 1, rng.below(20) + 1);
    match rng.below(5) {
        0 => Cmd::FillRectA { rect: Rect::new(x, y, w, h), color, alpha },
        1 => Cmd::FillRectRoundedA { rect: Rect::new(x, y, w, h), radius: r, color, alpha },
        2 => Cmd::FillMask {
            mask: Mask { w: p1, h: p2, rows: &mask[..(p1 * p2) as usize] },
            x,
            y,
            color,
            blend: mode,
        },
        3 => Cmd::DrawImage {
            src: ImageSrc::PremulArgb {
                w: p3,
                h: p4,
                px: &px[..if malformed { (p3 * p4 + 1) as usize } else { (p3 * p4) as usize }],
            },
            x,
            y,
            fg: color,
            bg: None,
        },
        _ => Cmd::DrawImage {
            src: ImageSrc::PremulScaledArgb {
                sw: p3,
                sh: p4,
                dw: if malformed { 0 } else { p5 },
                dh: p6,
                px: &px[..(p3 * p4) as usize],
            },
            x,
            y,
            fg: color,
            bg: None,
        },
    }
}

#[test]
fn random_streams_of_new_commands_never_panic() {
    const PX: [u32; 64] = [0x8080_8080; 64];
    const MASK: [u8; 64] = [173; 64];
    let mut rng = Lcg(0x9E37_79B9_7F4A_7C15);
    for _ in 0..300 {
        let seed = rng.0;
        let fmt = FORMATS[(rng.below(2)) as usize];
        let (w, h) = (8 + rng.below(24) as usize, 16 + rng.below(16) as usize);
        let stride = w * 4 + 16 * (rng.below(3) as usize);
        let n = 1 + rng.below(24) as usize;
        let d = rng.below(2) == 0;
        let dirty_rect = d.then(|| {
            Rect::new(coord(&mut rng) % 20, coord(&mut rng) % 20, 1 + rng.below(30) as i32, 1 + rng.below(30) as i32)
        });
        let pass = PassDescriptor::new(LoadOp::Load, StoreOp::Store, dirty_rect);
        let pristine = Frame::new(w, h, stride, fmt, 0xA5);

        // 良构流：整流回放成功；脏区外（含行尾 padding）一个字节不动。
        let mut rng2 = Lcg(seed);
        let stream: Vec<Cmd<'_>> = (0..n).map(|_| one_cmd(&mut rng2, &PX, &MASK, false)).collect();
        let mut f = Frame::new(w, h, stride, fmt, 0xA5);
        let mut dl = DisplayList::new();
        for c in &stream {
            let _ = dl.push(*c);
        }
        f.submit(&dl, &pass).unwrap();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let inside = dirty_rect.is_none_or(|r| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h);
                if !inside {
                    assert_eq!(f.raw(x, y), [0xA5; 4], "脏区外 @({x},{y})");
                }
            }
            if y < h as i32 - 1 {
                let pad = &f.fb[y as usize * stride + w * 4..y as usize * stride + stride];
                assert_eq!(pad, &vec![0xA5; stride - w * 4][..], "padding y={y}");
            }
        }

        // 畸形流：同一种子重放，只在第 bad 条把图像载荷改成恰长破裂或零尺寸——
        // 整流拒收，错误点名它在显示列表里的序号，缓冲一个字节不动。只有预乘
        // 图像两条命令会响应 malformed；抽到别的命令时这一条流仍是良构的。
        for _ in 0..3 {
            let bad = rng.below(n as u32) as usize;
            let mut rng3 = Lcg(seed);
            let mut f2 = Frame::new(w, h, stride, fmt, 0xA5);
            let mut dl2 = DisplayList::new();
            let mut index = None;
            for k in 0..n {
                let cmd = one_cmd(&mut rng3, &PX, &MASK, k == bad);
                let image = matches!(
                    cmd,
                    Cmd::DrawImage { src: ImageSrc::PremulArgb { .. } | ImageSrc::PremulScaledArgb { .. }, .. }
                );
                if dl2.push(cmd).is_ok() && k == bad && image {
                    index = Some(dl2.len() - 1);
                }
            }
            let err = f2.submit(&dl2, &pass);
            match index {
                Some(i) => {
                    assert_eq!(err, Err(SubmitError::ImagePixelMismatch { index: i }));
                    assert_eq!(f2.fb, pristine.fb, "拒面零落笔");
                }
                None => err.unwrap(),
            }
        }
    }
}

// —— 一批带落点的蒙版：与逐条各录一条 FillMask 逐字节等价，命令表只占一条 ——
#[test]
fn fill_masks_equals_one_fill_mask_per_record() {
    // 三张有墨的蒙版同出一处字节缓冲、各占一段：全覆盖 2×1、半覆盖 1×1、出界的
    // 10×10（只有左上 4×2 落在 16×16 的帧里）；另有两条件数不同的空记录。
    let mut bytes = vec![255u8, 255, 0, 0, 128, 0, 7, 9];
    bytes.extend([255u8; 100]);
    let refs = [
        MaskRef { x: 2, y: 3, w: 2, h: 1, off: 0 },
        MaskRef { x: 3, y: 5, w: 1, h: 1, off: 4 },
        MaskRef { x: 12, y: 14, w: 10, h: 10, off: 8 },
        MaskRef { x: 0, y: 0, w: 0, h: 3, off: 4 },
        MaskRef { x: 0, y: 0, w: 3, h: 0, off: 108 },
    ];
    let base = Color { r: 200, g: 40, b: 90 };
    let region = Rect::new(1, 1, 15, 15);
    for fmt in FORMATS {
        for pass in [load(), dirty(region)] {
            let mut batch = Frame::new(16, 16, 64, fmt, 0xEE);
            let mut single = Frame::new(16, 16, 64, fmt, 0xEE);
            let mut e = CommandEncoder::new();
            e.fill_rect(Rect::new(0, 0, 16, 16), base).unwrap();
            e.fill_masks(&refs, &bytes, TEAL, MaskBlend::Text).unwrap();
            e.present(Rect::new(0, 0, 16, 16)).unwrap();
            let dl = e.finish();
            assert_eq!(dl.len(), 3, "整批只占一条命令");
            batch.submit(&dl, &pass).unwrap();
            let mut e = CommandEncoder::new();
            e.fill_rect(Rect::new(0, 0, 16, 16), base).unwrap();
            e.fill_mask(Mask { w: 2, h: 1, rows: &bytes[0..2] }, 2, 3, TEAL, MaskBlend::Text).unwrap();
            e.fill_mask(Mask { w: 1, h: 1, rows: &bytes[4..5] }, 3, 5, TEAL, MaskBlend::Text).unwrap();
            e.fill_mask(Mask { w: 10, h: 10, rows: &bytes[8..108] }, 12, 14, TEAL, MaskBlend::Text).unwrap();
            e.present(Rect::new(0, 0, 16, 16)).unwrap();
            single.submit(&e.finish(), &pass).unwrap();
            assert_eq!(batch.fb, single.fb, "{fmt:?}：一批与逐条逐字节相同");
        }
    }
    // 确认这一批确实着了墨（半覆盖那一格不是底色）。
    let mut f = Frame::new(16, 16, 64, TextureFormat::Rgbx, 0xEE);
    let mut e = CommandEncoder::new();
    e.fill_masks(&refs, &bytes, TEAL, MaskBlend::Text).unwrap();
    f.submit(&e.finish(), &load()).unwrap();
    assert_eq!(f.rgb(2, 3), [12, 200, 180], "全覆盖 = 不透明色");
    assert_ne!(f.rgb(3, 5), [0xEE; 3], "半覆盖 = 过渡色");
    assert_eq!(f.rgb(11, 14), [0xEE; 3], "出界蒙版落不到的地方不写");
}

// —— 一批蒙版的拒面：记录越出字节缓冲整流拒收，空记录与空批放行 ——
#[test]
fn fill_masks_rejects_records_beyond_the_buffer() {
    let bytes = [255u8; 6];
    let good = [MaskRef { x: 0, y: 0, w: 2, h: 3, off: 0 }]; // 6 字节恰等于缓冲长度
    let mut e = CommandEncoder::new();
    e.fill_masks(&good, &bytes, RED, MaskBlend::Text).unwrap();
    e.fill_masks(&[], &[], RED, MaskBlend::Text).unwrap(); // 空批：合法空操作
    let mut f = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0x5A);
    f.submit(&e.finish(), &load()).unwrap();
    for (i, bad) in [
        (0usize, MaskRef { x: 0, y: 0, w: 3, h: 3, off: 0 }), // 9 > 6
        (1, MaskRef { x: 0, y: 0, w: 2, h: 3, off: 1 }), // 起点 1 加 6 越界
        (2, MaskRef { x: 0, y: 0, w: u16::MAX, h: u16::MAX, off: u32::MAX }), // 巨参不在运算里回绕
    ]
    .into_iter()
    {
        let recs = [bad];
        let mut e = CommandEncoder::new();
        e.fill_rect(Rect::new(0, 0, 8, 16), WHITE).unwrap();
        e.fill_masks(&recs, &bytes, RED, MaskBlend::Text).unwrap();
        let mut f = Frame::new(8, 16, 32, TextureFormat::Rgbx, 0x5A);
        assert_eq!(f.submit(&e.finish(), &load()), Err(SubmitError::MaskPixelMismatch { index: 1 }), "第 {i} 条坏记录");
        assert!(f.fb.iter().all(|&b| b == 0x5A), "拒面零半执行");
    }
}
