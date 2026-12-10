//! 带透明度目标面（alpha-carrying target）的回放与合成验纸：
//!
//! - `TextureDesc::new_alpha` / `alpha()` 构造与查询；
//! - `Queue::clear_transparent` 与 `Queue::submit_clear_transparent` 透明底清屏、
//!   脏区包容、stride padding 与先验零落笔；`LoadOp::Clear` 写 A=255；
//! - 不透明写（矩形/线/mono 字形/1-bit ARGB/圆角/纹理内 blit）的 A 通道；
//! - 半透明矩形叠加、8 位覆盖率蒙版（含 `MaskBlend::Text` 在 alpha 模式下走
//!   `blend::solid`）与 `FillMasks` 批命令；
//! - 预乘位图 `PremulArgb` / `PremulScaledArgb` 与 `blend::over_a` 的端点和中间值；
//! - **合成参考测试**：同一组墨直接画到彩色渐变背景 vs 先画到 alpha 目标面再用
//!   `blend::premul` 逐像素合成到同一背景，全帧逐像素精确相等。

use berry_gfx::blend;
use berry_gfx::cmd::{
    Color, CommandEncoder, DisplayList, GlyphPos, GlyphRun, ImageSrc, Mask, MaskBlend, MaskRef,
    Rect,
};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::{FontAtlas8x16, GlyphBits};
use berry_gfx::icon::{IconAtlas, IconId};
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::{Queue, SubmitError};

const FORMATS: [TextureFormat; 2] = [TextureFormat::Rgbx, TextureFormat::Bgrx];

const WHITE: Color = Color { r: 255, g: 255, b: 255 };
const BLACK: Color = Color { r: 0, g: 0, b: 0 };
const RED: Color = Color { r: 255, g: 0, b: 0 };
const TEAL: Color = Color { r: 12, g: 200, b: 180 };
const SKY: Color = Color { r: 40, g: 130, b: 210 };

/// 测试侧独立四舍五入除 255（不用被测 crate 的 `blend::div255`）。
fn r255(x: u32) -> u8 {
    ((x + 127) / 255) as u8
}

struct Surface {
    d: TextureDesc,
    fb: Vec<u8>,
}

impl Surface {
    fn opaque(w: usize, h: usize, stride: usize, fmt: TextureFormat, fill: u8) -> Surface {
        let d = TextureDesc::new(w, h, stride, fmt).unwrap();
        Surface { d, fb: vec![fill; d.need_bytes()] }
    }

    fn alpha(w: usize, h: usize, stride: usize, fmt: TextureFormat, fill: u8) -> Surface {
        let d = TextureDesc::new_alpha(w, h, stride, fmt).unwrap();
        Surface { d, fb: vec![fill; d.need_bytes()] }
    }

    fn raw(&self, x: i32, y: i32) -> [u8; 4] {
        let o = y as usize * self.d.stride() + x as usize * 4;
        self.fb[o..o + 4].try_into().unwrap()
    }

    fn rgba(&self, x: i32, y: i32) -> [u8; 4] {
        let p = u32::from_le_bytes(self.raw(x, y));
        let a = (p >> 24) as u8;
        match self.d.format() {
            TextureFormat::Rgbx => [(p >> 16) as u8, (p >> 8) as u8, p as u8, a],
            TextureFormat::Bgrx => [p as u8, (p >> 8) as u8, (p >> 16) as u8, a],
        }
    }

    fn rgb(&self, x: i32, y: i32) -> [u8; 3] {
        let [r, g, b, _] = self.rgba(x, y);
        [r, g, b]
    }

    fn alpha_at(&self, x: i32, y: i32) -> u8 {
        self.rgba(x, y)[3]
    }

    fn write_opaque_rgb(&mut self, x: i32, y: i32, rgb: [u8; 3]) {
        let o = y as usize * self.d.stride() + x as usize * 4;
        let px = if self.d.alpha() {
            self.d.format().pack_a(rgb[0], rgb[1], rgb[2], 255)
        } else {
            self.d.format().pack(rgb[0], rgb[1], rgb[2])
        };
        self.fb[o..o + 4].copy_from_slice(&px.to_le_bytes());
    }

    fn submit(&mut self, dl: &DisplayList<'_>, pass: &PassDescriptor) -> Result<(), SubmitError> {
        Queue::new().submit(dl, &mut self.fb, &self.d, pass)
    }

    fn clear_transparent(&mut self, dirty: Option<Rect>) -> Result<(), SubmitError> {
        Queue::new().clear_transparent(&mut self.fb, &self.d, dirty)
    }

    fn submit_clear_transparent(
        &mut self,
        dl: &DisplayList<'_>,
        dirty: Option<Rect>,
    ) -> Result<(), SubmitError> {
        Queue::new().submit_clear_transparent(dl, &mut self.fb, &self.d, dirty)
    }
}

/// 填充彩色渐变背景（非灰阶、三通道随坐标变化）。
fn fill_gradient(s: &mut Surface) {
    let (w, h) = (s.d.w() as i32, s.d.h() as i32);
    for y in 0..h {
        for x in 0..w {
            let r = (20 + x * 7) as u8;
            let g = (35 + y * 6) as u8;
            let b = (220 - (x + y) * 3) as u8;
            s.write_opaque_rgb(x, y, [r, g, b]);
        }
    }
}

// —— 1. 透明底清屏、脏区包容、padding 铁律、拒面零落笔、LoadOp::Clear 写 A=255 ——
#[test]
fn alpha_clear_transparent_and_opaque_clear() {
    for fmt in FORMATS {
        // 16×16、stride=80（行内容 64B + 16B padding），预埋 0xEE。
        let mut s = Surface::alpha(16, 16, 80, fmt, 0xEE);
        assert!(s.d.alpha());

        // 整帧透明清屏：全像素归零，行尾 padding 原样。
        s.clear_transparent(None).unwrap();
        for y in 0..16 {
            for x in 0..16 {
                assert_eq!(s.raw(x, y), [0, 0, 0, 0], "full clear {fmt:?} ({x},{y})");
            }
            if y < 15 {
                assert_eq!(&s.fb[y as usize * 80 + 64..y as usize * 80 + 80], &[0xEE; 16]);
            }
        }

        // 脏区透明清屏：只清 dirty 内，区外与 padding 保持 0xEE。
        let mut s2 = Surface::alpha(16, 16, 80, fmt, 0xEE);
        s2.clear_transparent(Some(Rect::new(3, 4, 5, 6))).unwrap();
        for y in 0..16 {
            for x in 0..16 {
                let inside = (3..8).contains(&x) && (4..10).contains(&y);
                let want = if inside { [0, 0, 0, 0] } else { [0xEE; 4] };
                assert_eq!(s2.raw(x, y), want, "dirty clear {fmt:?} ({x},{y})");
            }
            if y < 15 {
                assert_eq!(&s2.fb[y as usize * 80 + 64..y as usize * 80 + 80], &[0xEE; 16]);
            }
        }

        // 拒面零落笔：缓冲过短、负脏区、畸形命令表均不触碰一字节。
        let mut short = vec![0xAAu8; s2.d.need_bytes() - 1];
        assert_eq!(
            Queue::new().clear_transparent(&mut short, &s2.d, None),
            Err(SubmitError::BufferTooSmall { need: s2.d.need_bytes(), got: s2.d.need_bytes() - 1 })
        );
        assert!(short.iter().all(|&b| b == 0xAA));

        let mut s3 = Surface::alpha(16, 16, 64, fmt, 0xAA);
        assert_eq!(
            s3.clear_transparent(Some(Rect::new(0, 0, -1, 4))),
            Err(SubmitError::BadDirtyRect)
        );
        assert!(s3.fb.iter().all(|&b| b == 0xAA));

        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        enc.fill_mask(Mask { w: 4, h: 4, rows: &[255; 3] }, 0, 0, RED, MaskBlend::Shape).unwrap();
        assert_eq!(
            s3.submit_clear_transparent(&enc.finish(), None),
            Err(SubmitError::MaskPixelMismatch { index: 1 })
        );
        assert!(s3.fb.iter().all(|&b| b == 0xAA), "submit_clear_transparent atomic reject");

        // LoadOp::Clear 在 alpha 目标面上清成不透明纯色（A = 255）。
        let mut s4 = Surface::alpha(16, 16, 80, fmt, 0x00);
        let dl = DisplayList::new();
        s4.submit(
            &dl,
            &PassDescriptor::new(
                LoadOp::Clear { r: 10, g: 20, b: 30 },
                StoreOp::Store,
                Some(Rect::new(2, 2, 4, 4)),
            ),
        )
        .unwrap();
        for y in 0..16 {
            for x in 0..16 {
                let inside = (2..6).contains(&x) && (2..6).contains(&y);
                let want = if inside { [10, 20, 30, 255] } else { [0, 0, 0, 0] };
                assert_eq!(s4.rgba(x, y), want, "opaque clear on alpha {fmt:?} ({x},{y})");
            }
            if y < 15 {
                assert_eq!(&s4.fb[y as usize * 80 + 64..y as usize * 80 + 80], &[0x00; 16]);
            }
        }
    }
}

// —— 2. 各类不透明写路径在 alpha 目标面上均写 A=255，未写处保持透明，Blit 原样搬运 A ——
#[test]
fn alpha_opaque_writes_and_blit_preserve_alpha() {
    struct OneIcon;
    impl IconAtlas for OneIcon {
        fn icon(&self, id: IconId) -> Option<GlyphBits<'static>> {
            static ROWS: [u8; 2] = [0x80, 0x40];
            (id == IconId(7)).then_some(GlyphBits { w: 2, h: 2, rows: &ROWS })
        }
    }

    let mono_rows = [0x80u8, 0x40]; // 2×2：对角 (0,0)/(1,1) 着墨
    let mono = GlyphBits::new(2, 2, &mono_rows).unwrap();
    // 2×2 1-bit ARGB：(0,0) 与 (1,1) 非零 A（不透明写），(1,0) 与 (0,1) A=0 透明键跳过。
    let argb_px = [0x8011_2233u32, 0x0000_0000, 0x0000_0000, 0xFF44_5566];
    let solid_px = [0xFFAA_BBCCu32; 4];
    let icon_atlas = OneIcon;

    for fmt in FORMATS {
        let mut s = Surface::alpha(32, 32, 128, fmt, 0xEE);
        let mut enc = CommandEncoder::new();
        // 不透明矩形。
        enc.fill_rect(Rect::new(1, 1, 4, 4), RED).unwrap();
        // 直线。
        enc.draw_line(10, 2, 14, 2, TEAL).unwrap();
        // mono 字形（透明底）。
        let glyphs = [GlyphPos { ch: b'A', x: 0, y: 8 }];
        enc.draw_glyph_run(GlyphRun { atlas: &FontAtlas8x16, glyphs: &glyphs, fg: WHITE, bg: None })
            .unwrap();
        // mono 字形（带 bg 衬底 + 缺字形空格）：fg 与 bg 都写 A=255。
        let glyphs_bg = [GlyphPos { ch: b'\x01', x: 24, y: 16 }];
        enc.draw_glyph_run(GlyphRun {
            atlas: &FontAtlas8x16,
            glyphs: &glyphs_bg,
            fg: WHITE,
            bg: Some(SKY),
        })
        .unwrap();
        // mono 位图（透明底）与图标槽位。
        enc.draw_image(ImageSrc::Bits(mono), 10, 8, SKY, None).unwrap();
        enc.draw_image(ImageSrc::Icon { atlas: &icon_atlas, id: IconId(7) }, 10, 11, TEAL, None)
            .unwrap();
        // 1-bit 透明键 ARGB。
        enc.draw_image(ImageSrc::Argb { w: 2, h: 2, px: &argb_px }, 14, 8, WHITE, None).unwrap();
        // ScaledArgb。
        enc.draw_image(
            ImageSrc::ScaledArgb { sw: 2, sh: 2, dw: 4, dh: 4, px: &solid_px },
            18,
            8,
            WHITE,
            None,
        )
        .unwrap();
        // SmoothArgb。
        enc.draw_image(
            ImageSrc::SmoothArgb { sw: 2, sh: 2, dw: 4, dh: 4, px: &solid_px },
            24,
            8,
            WHITE,
            None,
        )
        .unwrap();
        // 不透明圆角矩形（中心 A=255，弧边 0 < A < 255，四角外 A=0）。
        enc.fill_rect_rounded(Rect::new(10, 16, 10, 10), 4, RED).unwrap();
        // 半透明小块用于测 Blit 原样搬运 A。
        enc.fill_rect_a(Rect::new(1, 25, 3, 3), WHITE, 128).unwrap();
        enc.blit(Rect::new(1, 25, 3, 3), 20, 25).unwrap();
        s.submit_clear_transparent(&enc.finish(), None).unwrap();

        assert_eq!(s.rgba(2, 2), [255, 0, 0, 255], "fill_rect {fmt:?}");
        assert_eq!(s.rgba(0, 0), [0, 0, 0, 0], "untouched {fmt:?}");
        assert_eq!(s.rgba(12, 2), [12, 200, 180, 255], "draw_line {fmt:?}");
        assert_eq!(s.rgba(12, 3), [0, 0, 0, 0], "line neighbor {fmt:?}");

        // 'A' 在 row 3 bit 0x10 → col 3 着墨，row 0 col 0 零位透明不动。
        assert_eq!(s.rgba(3, 8 + 3), [255, 255, 255, 255], "glyph ink {fmt:?}");
        assert_eq!(s.rgba(0, 8), [0, 0, 0, 0], "glyph transparent bg {fmt:?}");
        // 缺字形 + bg=Some：整个 8×16 蜂格铺不透明 bg（A=255）。
        assert_eq!(s.rgba(24, 16), [40, 130, 210, 255], "missing glyph bg {fmt:?}");

        assert_eq!(s.rgba(10, 8), [40, 130, 210, 255], "mono bit on {fmt:?}");
        assert_eq!(s.rgba(11, 8), [0, 0, 0, 0], "mono bit off {fmt:?}");
        assert_eq!(s.rgba(11, 9), [40, 130, 210, 255], "mono diag bit on {fmt:?}");
        assert_eq!(s.rgba(10, 11), [12, 200, 180, 255], "icon bit on {fmt:?}");
        assert_eq!(s.rgba(11, 11), [0, 0, 0, 0], "icon bit off {fmt:?}");

        // 1-bit 透明键 ARGB：凡 A!=0 一律不透明写（A=255），A==0 不写。
        assert_eq!(s.rgba(14, 8), [0x11, 0x22, 0x33, 255], "argb key hit {fmt:?}");
        assert_eq!(s.rgba(15, 8), [0, 0, 0, 0], "argb key skip {fmt:?}");
        assert_eq!(s.rgba(15, 9), [0x44, 0x55, 0x66, 255], "argb key hit 2 {fmt:?}");
        assert_eq!(s.rgba(19, 9), [0xAA, 0xBB, 0xCC, 255], "scaled argb {fmt:?}");
        assert_eq!(s.rgba(25, 9), [0xAA, 0xBB, 0xCC, 255], "smooth argb {fmt:?}");

        // 圆角矩形：角外透明、中心全不透明、弧上有部分透明像素且 RGB <= A。
        assert_eq!(s.rgba(10, 16), [0, 0, 0, 0], "rounded outside corner {fmt:?}");
        assert_eq!(s.rgba(14, 20), [255, 0, 0, 255], "rounded center {fmt:?}");
        let arc_a = s.alpha_at(13, 16);
        assert!(arc_a > 0 && arc_a < 255, "rounded arc edge alpha {fmt:?}: {arc_a}");
        assert_eq!(s.rgb(13, 16), [arc_a, 0, 0], "rounded arc premul red {fmt:?}");

        // Blit 搬运半透明块：A 与预乘 RGB 逐字节保真。
        assert_eq!(s.rgba(21, 26), s.rgba(2, 26), "blit preserves alpha {fmt:?}");
        assert_eq!(s.rgba(21, 26), [128, 128, 128, 128], "blit value {fmt:?}");
    }
}

// —— 3. 半透明矩形盖透明底 + 两笔半透明叠加（RGB 与 A 公式对拍 + 预乘不变量）——
#[test]
fn alpha_translucent_rect_and_two_layer_stacking() {
    let c1 = Color { r: 200, g: 100, b: 50 };
    let c2 = Color { r: 40, g: 220, b: 180 };
    let (a1, a2) = (128u8, 96u8);

    // 独立参考值：第一笔盖在透明底 (0,0,0,0)。
    let p1 = [r255(200 * 128), r255(100 * 128), r255(50 * 128)];
    // 第二笔叠在第一笔上：A' = a2 + round(a1*(255-a2)/255)；RGB' = round((c2*a2 + p1*(255-a2))/255)。
    let a12 = a2 + r255(a1 as u32 * (255 - a2 as u32));
    let p12 = [
        r255(c2.r as u32 * a2 as u32 + p1[0] as u32 * (255 - a2 as u32)),
        r255(c2.g as u32 * a2 as u32 + p1[1] as u32 * (255 - a2 as u32)),
        r255(c2.b as u32 * a2 as u32 + p1[2] as u32 * (255 - a2 as u32)),
    ];

    for fmt in FORMATS {
        let mut s = Surface::alpha(16, 16, 64, fmt, 0xFF);
        let mut enc = CommandEncoder::new();
        enc.fill_rect_a(Rect::new(2, 2, 8, 8), c1, a1).unwrap();
        enc.fill_rect_a(Rect::new(6, 2, 8, 8), c2, a2).unwrap();
        enc.fill_rect_a(Rect::new(0, 0, 16, 16), WHITE, 0).unwrap(); // alpha=0 no-op
        s.submit_clear_transparent(&enc.finish(), None).unwrap();

        // 仅第一笔。
        assert_eq!(s.rgba(3, 4), [p1[0], p1[1], p1[2], a1], "first layer {fmt:?}");
        // 两笔重叠。
        assert_eq!(s.rgba(7, 4), [p12[0], p12[1], p12[2], a12], "stacked layer {fmt:?}");
        assert_eq!(a12, blend::over_a(a1, a2));
        for ch in 0..3 {
            assert!(p12[ch] <= a12, "premul invariant ch={ch}: {} > {a12}", p12[ch]);
        }
        // 仅第二笔。
        let only2 = [r255(c2.r as u32 * a2 as u32), r255(c2.g as u32 * a2 as u32), r255(c2.b as u32 * a2 as u32)];
        assert_eq!(s.rgba(11, 4), [only2[0], only2[1], only2[2], a2], "second only {fmt:?}");
        // 空白处仍全零。
        assert_eq!(s.rgba(0, 0), [0, 0, 0, 0], "outside {fmt:?}");

        // alpha=255 与 FillRect 逐字节相等。
        let mut fa = Surface::alpha(16, 16, 64, fmt, 0);
        let mut fb = Surface::alpha(16, 16, 64, fmt, 0);
        let mut e1 = CommandEncoder::new();
        e1.fill_rect_a(Rect::new(1, 1, 6, 6), TEAL, 255).unwrap();
        let mut e2 = CommandEncoder::new();
        e2.fill_rect(Rect::new(1, 1, 6, 6), TEAL).unwrap();
        fa.submit_clear_transparent(&e1.finish(), None).unwrap();
        fb.submit_clear_transparent(&e2.finish(), None).unwrap();
        assert_eq!(fa.fb, fb.fb, "alpha=255 equals fill_rect {fmt:?}");
        assert_eq!(fa.alpha_at(2, 2), 255);
    }
}

// —— 4. 8 位覆盖率蒙版：A 逐像素等于覆盖率；alpha 模式下 Text 与 Shape 同走 solid ——
#[test]
fn alpha_fill_mask_coverage_text_fallback_and_batch() {
    let covs = [0u8, 1, 32, 64, 127, 128, 192, 254, 255]; // 3×3
    let ink = Color { r: 240, g: 120, b: 60 };

    for fmt in FORMATS {
        let mut shape = Surface::alpha(16, 16, 64, fmt, 0xFF);
        let mut text = Surface::alpha(16, 16, 64, fmt, 0xFF);
        let mut e_s = CommandEncoder::new();
        e_s.fill_mask(Mask { w: 3, h: 3, rows: &covs }, 2, 3, ink, MaskBlend::Shape).unwrap();
        let mut e_t = CommandEncoder::new();
        e_t.fill_mask(Mask { w: 3, h: 3, rows: &covs }, 2, 3, ink, MaskBlend::Text).unwrap();
        shape.submit_clear_transparent(&e_s.finish(), None).unwrap();
        text.submit_clear_transparent(&e_t.finish(), None).unwrap();

        // alpha 模式下 MaskBlend::Text 也走 blend::solid，与 MaskBlend::Shape 逐字节相等。
        assert_eq!(text.fb, shape.fb, "alpha target text equals shape {fmt:?}");

        for j in 0..3i32 {
            for i in 0..3i32 {
                let c = covs[(j * 3 + i) as usize];
                let want = if c == 0 {
                    [0, 0, 0, 0]
                } else {
                    [
                        r255(ink.r as u32 * c as u32),
                        r255(ink.g as u32 * c as u32),
                        r255(ink.b as u32 * c as u32),
                        c,
                    ]
                };
                assert_eq!(shape.rgba(2 + i, 3 + j), want, "mask {fmt:?} ({i},{j}) c={c}");
            }
        }

        // 锚点：50% 白字落透明 alpha 目标面得 [128,128,128,128]，不走线性光 188。
        let mut anchor = Surface::alpha(8, 16, 32, fmt, 0);
        let mut ea = CommandEncoder::new();
        ea.fill_mask(Mask { w: 1, h: 1, rows: &[128] }, 0, 0, WHITE, MaskBlend::Text).unwrap();
        anchor.submit_clear_transparent(&ea.finish(), None).unwrap();
        assert_eq!(anchor.rgba(0, 0), [128, 128, 128, 128], "text on alpha uses solid {fmt:?}");

        // FillMasks 批命令与逐条 FillMask 逐字节相等。
        let refs = [
            MaskRef { x: 2, y: 3, w: 3, h: 3, off: 0 },
            MaskRef { x: 1, y: 3, w: 3, h: 3, off: 0 }, // 重叠点 (3,4)：c1=127 叠 c2=128 → 191
        ];
        let mut batch = Surface::alpha(16, 16, 64, fmt, 0xFF);
        let mut single = Surface::alpha(16, 16, 64, fmt, 0xFF);
        let mut eb = CommandEncoder::new();
        eb.fill_masks(&refs, &covs, ink, MaskBlend::Text).unwrap();
        let mut es = CommandEncoder::new();
        es.fill_mask(Mask { w: 3, h: 3, rows: &covs }, 2, 3, ink, MaskBlend::Text).unwrap();
        es.fill_mask(Mask { w: 3, h: 3, rows: &covs }, 1, 3, ink, MaskBlend::Text).unwrap();
        batch.submit_clear_transparent(&eb.finish(), None).unwrap();
        single.submit_clear_transparent(&es.finish(), None).unwrap();
        assert_eq!(batch.fb, single.fb, "fill_masks equals fill_mask {fmt:?}");
        // 重叠点 (3,4)：第一条 (1,1) c=127、第二条 (2,1) c=128 → over_a(127, 128) = 191。
        assert_eq!(batch.alpha_at(3, 4), 191);
        assert_eq!(batch.alpha_at(3, 4), blend::over_a(127, 128));
        // 重叠点 (3,5)：第一条 (1,2) c=254、第二条 (2,2) c=255 → 255。
        assert_eq!(batch.alpha_at(3, 5), 255);
        // 半透明圆角矩形（FillRectRoundedA）：中心 A=alpha、角外 A=0、弧边 0 < A < alpha、全帧 RGB <= A。
        let mut rnd = Surface::alpha(16, 16, 64, fmt, 0xEE);
        let mut er = CommandEncoder::new();
        er.fill_rect_rounded_a(Rect::new(2, 2, 12, 12), 4, TEAL, 160).unwrap();
        rnd.submit_clear_transparent(&er.finish(), None).unwrap();
        assert_eq!(rnd.rgba(2, 2), [0, 0, 0, 0], "rounded_a outside {fmt:?}");
        assert_eq!(
            rnd.rgba(7, 7),
            [r255(12 * 160), r255(200 * 160), r255(180 * 160), 160],
            "rounded_a center {fmt:?}"
        );
        let edge_a = rnd.alpha_at(5, 2);
        assert!(edge_a > 0 && edge_a < 160, "rounded_a arc edge {fmt:?}: {edge_a}");
        for y in 0..16i32 {
            for x in 0..16i32 {
                let [r, g, b, a] = rnd.rgba(x, y);
                assert!(r <= a && g <= a && b <= a, "rounded_a premul ({x},{y})");
            }
        }
    }
}

// —— 5. over_a 与预乘位图 blit 的 A：端点与中间值各钉 ——
#[test]
fn over_a_and_premul_blit_endpoints_and_midpoints() {
    // over_a 端点与中间值钉板。
    assert_eq!(blend::over_a(0, 0), 0);
    assert_eq!(blend::over_a(100, 0), 100);
    assert_eq!(blend::over_a(0, 128), 128);
    assert_eq!(blend::over_a(0, 255), 255);
    assert_eq!(blend::over_a(100, 255), 255);
    assert_eq!(blend::over_a(255, 64), 255);
    assert_eq!(blend::over_a(128, 128), 192);
    assert_eq!(blend::over_a(100, 128), 178);
    assert_eq!(blend::over_a(64, 191), 207);

    // 预乘位图 4×1：A=0（不动）、A=255（置 255）、A=128（中间值）、A=64（中间值）。
    let src_px = [
        0x0000_0000u32, // a=0
        0xFF10_2030,    // a=255
        0x8060_4020,    // a=128, premul rgb=(96,64,32) <= 128
        0x4030_2010,    // a=64,  premul rgb=(48,32,16) <= 64
    ];

    for fmt in FORMATS {
        let mut s = Surface::alpha(16, 16, 64, fmt, 0);
        let mut enc = CommandEncoder::new();
        // row 1：透明底（a_dst = 0）。
        // row 2：半透明底（a_dst = 100，premul rgb = round(src * 100 / 255)）。
        let dst_src = Color { r: 255, g: 128, b: 0 };
        let dst_p = [r255(255 * 100), r255(128 * 100), 0]; // [100, 50, 0]
        enc.fill_rect_a(Rect::new(0, 2, 4, 1), dst_src, 100).unwrap();
        // row 3：不透明底（a_dst = 255）。
        enc.fill_rect(Rect::new(0, 3, 4, 1), Color { r: 80, g: 90, b: 100 }).unwrap();

        enc.draw_image(ImageSrc::PremulArgb { w: 4, h: 1, px: &src_px }, 0, 1, WHITE, None).unwrap();
        enc.draw_image(ImageSrc::PremulArgb { w: 4, h: 1, px: &src_px }, 0, 2, WHITE, None).unwrap();
        enc.draw_image(ImageSrc::PremulArgb { w: 4, h: 1, px: &src_px }, 0, 3, WHITE, None).unwrap();
        s.submit_clear_transparent(&enc.finish(), None).unwrap();

        // row 1（a_dst = 0）：端点与直接拷贝。
        assert_eq!(s.rgba(0, 1), [0, 0, 0, 0], "premul a_dst=0 a_src=0 {fmt:?}");
        assert_eq!(s.rgba(1, 1), [0x10, 0x20, 0x30, 255], "premul a_dst=0 a_src=255 {fmt:?}");
        assert_eq!(s.rgba(2, 1), [0x60, 0x40, 0x20, 128], "premul a_dst=0 a_src=128 {fmt:?}");
        assert_eq!(s.rgba(3, 1), [0x30, 0x20, 0x10, 64], "premul a_dst=0 a_src=64 {fmt:?}");

        // row 2（a_dst = 100）：a=0 不动、a=255 覆盖、中间值按公式。
        assert_eq!(s.rgba(0, 2), [dst_p[0], dst_p[1], dst_p[2], 100], "premul a_dst=100 a_src=0 {fmt:?}");
        assert_eq!(s.rgba(1, 2), [0x10, 0x20, 0x30, 255], "premul a_dst=100 a_src=255 {fmt:?}");
        // a_dst=100, a_src=128 -> A' = 128 + round(100*127/255) = 178。
        let want_22 = [
            0x60 + r255(dst_p[0] as u32 * 127),
            0x40 + r255(dst_p[1] as u32 * 127),
            0x20 + r255(dst_p[2] as u32 * 127),
            178,
        ];
        assert_eq!(s.rgba(2, 2), want_22, "premul mid a_dst=100 a_src=128 {fmt:?}");
        // a_dst=100, a_src=64 -> A' = 64 + round(100*191/255) = 64 + 75 = 139。
        let want_32 = [
            0x30 + r255(dst_p[0] as u32 * 191),
            0x20 + r255(dst_p[1] as u32 * 191),
            0x10 + r255(dst_p[2] as u32 * 191),
            64 + r255(100 * 191),
        ];
        assert_eq!(s.rgba(3, 2), want_32, "premul mid a_dst=100 a_src=64 {fmt:?}");

        // row 3（a_dst = 255）：A 恒 255。
        assert_eq!(s.rgba(0, 3), [80, 90, 100, 255], "premul a_dst=255 a_src=0 {fmt:?}");
        assert_eq!(s.rgba(1, 3), [0x10, 0x20, 0x30, 255], "premul a_dst=255 a_src=255 {fmt:?}");
        assert_eq!(s.alpha_at(2, 3), 255, "premul a_dst=255 a_src=128 {fmt:?}");
        assert_eq!(s.alpha_at(3, 3), 255, "premul a_dst=255 a_src=64 {fmt:?}");

        // PremulScaledArgb：1:1 与 PremulArgb 逐字节相等；放大时 A 与 RGB 同步更新且满足预乘不变量。
        let mut sc = Surface::alpha(16, 16, 64, fmt, 0);
        let mut esc = CommandEncoder::new();
        esc.fill_rect_a(Rect::new(0, 2, 4, 1), dst_src, 100).unwrap();
        esc.fill_rect(Rect::new(0, 3, 4, 1), Color { r: 80, g: 90, b: 100 }).unwrap();
        esc.draw_image(
            ImageSrc::PremulScaledArgb { sw: 4, sh: 1, dw: 4, dh: 1, px: &src_px },
            0,
            1,
            WHITE,
            None,
        )
        .unwrap();
        esc.draw_image(
            ImageSrc::PremulScaledArgb { sw: 4, sh: 1, dw: 4, dh: 1, px: &src_px },
            0,
            2,
            WHITE,
            None,
        )
        .unwrap();
        esc.draw_image(
            ImageSrc::PremulScaledArgb { sw: 4, sh: 1, dw: 4, dh: 1, px: &src_px },
            0,
            3,
            WHITE,
            None,
        )
        .unwrap();
        sc.submit_clear_transparent(&esc.finish(), None).unwrap();
        assert_eq!(sc.fb, s.fb, "premul_scaled 1:1 equals premul on alpha {fmt:?}");

        // 2×1 → 8×2 放大（左不透明白、右全透明），半透明过渡格 0 < A < 255 且 RGB <= A。
        let two = [0xFFFF_FFFFu32, 0x0000_0000];
        let mut up = Surface::alpha(16, 16, 64, fmt, 0);
        let mut eup = CommandEncoder::new();
        eup.draw_image(
            ImageSrc::PremulScaledArgb { sw: 2, sh: 1, dw: 8, dh: 2, px: &two },
            0,
            0,
            WHITE,
            None,
        )
        .unwrap();
        up.submit_clear_transparent(&eup.finish(), None).unwrap();
        assert_eq!(up.rgba(0, 0), [255, 255, 255, 255]);
        assert_eq!(up.rgba(7, 0), [0, 0, 0, 0]);
        let mid = up.rgba(3, 0);
        assert!(mid[3] > 0 && mid[3] < 255, "upscale mid alpha {fmt:?}: {mid:?}");
        assert_eq!([mid[0], mid[1], mid[2]], [mid[3]; 3], "upscale premul white {fmt:?}");
    }
}

// —— 6. 合成参考测试（精确，零容差）：直画渐变底 vs 先画 alpha 墨面再 premul 合成 ——
#[test]
fn composite_reference_exact_match_on_gradient_bg() {
    // 16×16 形状蒙版：覆盖 0、极端边、中间值、全覆盖，含零与非零交替行。
    let cov_palette = [0u8, 1, 17, 64, 127, 128, 191, 254, 255];
    let mut mask_rows = [0u8; 16 * 16];
    for y in 0..16usize {
        for x in 0..16usize {
            mask_rows[y * 16 + x] = cov_palette[(x * 3 + y * 5) % cov_palette.len()];
        }
    }
    let mask = Mask { w: 16, h: 16, rows: &mask_rows };

    // 测浅墨（白）、深墨（黑）与纯原色墨（红）——通道取 {0, 255} 时两路整数算术零舍入差。
    for fmt in FORMATS {
        for ink_color in [WHITE, BLACK, RED] {
            let mut enc = CommandEncoder::new();
            // 不透明小矩形（带彩色）与形状蒙版部分重叠：既验两墨叠画、又验蒙版直落透明底。
            enc.fill_rect(Rect::new(4, 4, 10, 8), SKY).unwrap();
            enc.fill_mask(mask, 8, 6, ink_color, MaskBlend::Shape).unwrap();
            let dl = enc.finish();

            // 路 (a)：直接画到不透明彩色渐变背景上。
            let mut direct = Surface::opaque(32, 32, 128, fmt, 0);
            fill_gradient(&mut direct);
            direct.submit(&dl, &PassDescriptor::load()).unwrap();

            // 路 (b)：先透明清屏并画到 alpha 目标面，再用 blend::premul 逐像素盖到同一渐变背景。
            let mut ink = Surface::alpha(32, 32, 128, fmt, 0xEE);
            ink.submit_clear_transparent(&dl, None).unwrap();

            let mut bg = Surface::opaque(32, 32, 128, fmt, 0);
            fill_gradient(&mut bg);

            let (mut saw_zero, mut saw_partial, mut saw_full) = (false, false, false);
            for y in 0..32i32 {
                for x in 0..32i32 {
                    let [ir, ig, ib, ia] = ink.rgba(x, y);
                    // 预乘不变量：全帧每像素通道 ≤ A。
                    assert!(ir <= ia && ig <= ia && ib <= ia, "premul invariant ({x},{y})");
                    if ia == 0 {
                        saw_zero = true;
                    } else if ia == 255 {
                        saw_full = true;
                    } else {
                        saw_partial = true;
                    }
                    let composited = blend::premul(bg.rgb(x, y), [ir, ig, ib], ia);
                    assert_eq!(
                        composited,
                        direct.rgb(x, y),
                        "composite mismatch fmt={fmt:?} ink={ink_color:?} ({x},{y}) a={ia}"
                    );
                }
            }
            assert!(saw_zero && saw_partial && saw_full, "non-trivial alpha coverage");
        }
    }
}

// —— 7. 合成参考（非端点中间色）：不透明墨重叠区精确相等，裸背景二次 div255 舍入差 ≤ 1 ——
#[test]
fn composite_reference_midtone_rounding_bound() {
    let mid_ink = Color { r: 123, g: 77, b: 201 };
    let mut mask_rows = [0u8; 16 * 16];
    for i in 0..256usize {
        mask_rows[i] = i as u8;
    }
    let mask = Mask { w: 16, h: 16, rows: &mask_rows };

    let mut enc = CommandEncoder::new();
    enc.fill_rect(Rect::new(4, 4, 10, 8), SKY).unwrap();
    enc.fill_mask(mask, 8, 6, mid_ink, MaskBlend::Shape).unwrap();
    let dl = enc.finish();

    let mut direct = Surface::opaque(32, 32, 128, TextureFormat::Bgrx, 0);
    fill_gradient(&mut direct);
    direct.submit(&dl, &PassDescriptor::load()).unwrap();

    let mut ink = Surface::alpha(32, 32, 128, TextureFormat::Bgrx, 0);
    ink.submit_clear_transparent(&dl, None).unwrap();

    let mut bg = Surface::opaque(32, 32, 128, TextureFormat::Bgrx, 0);
    fill_gradient(&mut bg);

    for y in 0..32i32 {
        for x in 0..32i32 {
            let [ir, ig, ib, ia] = ink.rgba(x, y);
            let composited = blend::premul(bg.rgb(x, y), [ir, ig, ib], ia);
            let want = direct.rgb(x, y);
            if ia == 255 || ia == 0 {
                assert_eq!(composited, want, "exact at endpoint ({x},{y}) a={ia}");
            } else {
                for ch in 0..3 {
                    assert!(
                        (composited[ch] as i32 - want[ch] as i32).abs() <= 1,
                        "midtone bound ({x},{y}) ch={ch}: {} vs {}",
                        composited[ch],
                        want[ch]
                    );
                }
            }
        }
    }
}

// —— 8. alpha 关（TextureDesc::new）全写点保留字节仍恒 0 ——
#[test]
fn opaque_target_keeps_reserved_byte_zero() {
    let px = [0xFF11_2233u32, 0x8040_2010];
    let cov = [128u8, 255];
    let glyphs = [GlyphPos { ch: b'X', x: 0, y: 0 }];
    for fmt in FORMATS {
        let mut s = Surface::opaque(16, 16, 64, fmt, 0xEE);
        assert!(!s.d.alpha());
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), SKY).unwrap();
        enc.fill_rect_a(Rect::new(2, 2, 6, 6), WHITE, 100).unwrap();
        enc.fill_rect_rounded(Rect::new(8, 2, 8, 8), 3, RED).unwrap();
        enc.fill_mask(Mask { w: 2, h: 1, rows: &cov }, 4, 12, WHITE, MaskBlend::Text).unwrap();
        enc.draw_image(ImageSrc::PremulArgb { w: 2, h: 1, px: &px }, 8, 12, WHITE, None).unwrap();
        enc.draw_image(
            ImageSrc::PremulScaledArgb { sw: 2, sh: 1, dw: 4, dh: 2, px: &px },
            8,
            14,
            WHITE,
            None,
        )
        .unwrap();
        enc.draw_line(0, 15, 15, 15, TEAL).unwrap();
        enc.draw_glyph_run(GlyphRun { atlas: &FontAtlas8x16, glyphs: &glyphs, fg: WHITE, bg: None })
            .unwrap();
        s.submit(&enc.finish(), &PassDescriptor::clear(1, 2, 3)).unwrap();

        for y in 0..16i32 {
            for x in 0..16i32 {
                assert_eq!(s.raw(x, y)[3], 0, "reserved byte non-zero {fmt:?} ({x},{y})");
            }
        }
    }
}
