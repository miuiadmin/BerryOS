//! Image scale modes (`ScaleMode`, `fit_image_rects`, `ImageSrc::RectArgb`) and
//! coverage mask scaling (`Cmd::FillMaskScaled`) host tests.

use berry_gfx::cmd::{
    fit_image_rects, Color, CommandEncoder, ImageSrc, Mask, MaskBlend, ScaleMode,
};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::{Queue, SubmitError};

const WHITE: Color = Color { r: 255, g: 255, b: 255 };
const RED: Color = Color { r: 240, g: 32, b: 32 };

fn px_at(buf: &[u8], desc: &TextureDesc, x: usize, y: usize) -> u32 {
    let off = y * desc.stride() + x * 4;
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[test]
fn fit_image_rects_covers_stretch_contain_and_cover() {
    assert_eq!(fit_image_rects(0, 100, 100, 100, ScaleMode::Cover), None);
    assert_eq!(fit_image_rects(100, 100, 0, 100, ScaleMode::Contain), None);
    // Stretch uses full source and full destination.
    assert_eq!(
        fit_image_rects(135, 240, 1920, 1080, ScaleMode::Stretch),
        Some(((0, 0, 135, 240), (0, 0, 1920, 1080)))
    );
    // Portrait wallpaper (135x240) into landscape (1920x1080) Cover: middle band (0, 82, 135, 76).
    assert_eq!(
        fit_image_rects(135, 240, 1920, 1080, ScaleMode::Cover),
        Some(((0, 82, 135, 76), (0, 0, 1920, 1080)))
    );
    // Landscape (1920x1080) into portrait (1080x1920) Cover: middle vertical strip.
    assert_eq!(
        fit_image_rects(1920, 1080, 1080, 1920, ScaleMode::Cover),
        Some(((656, 0, 608, 1080), (0, 0, 1080, 1920)))
    );
    // Landscape (1920x1080) into portrait (1080x1920) Contain: letterboxed vertically.
    assert_eq!(
        fit_image_rects(1920, 1080, 1080, 1920, ScaleMode::Contain),
        Some(((0, 0, 1920, 1080), (0, 656, 1080, 608)))
    );
    // Portrait (1080x1920) into landscape (1920x1080) Contain: pillarboxed horizontally.
    assert_eq!(
        fit_image_rects(1080, 1920, 1920, 1080, ScaleMode::Contain),
        Some(((0, 0, 1080, 1920), (656, 0, 608, 1080)))
    );
}

#[test]
fn rect_argb_cover_crops_middle_band_and_contain_letterboxes() {
    // 4x8 opaque image: top 2 rows red, middle 4 rows green, bottom 2 rows blue.
    let mut src = vec![0u32; 4 * 8];
    for y in 0..8 {
        let c = if y < 2 {
            0xFF_E0_10_10
        } else if y < 6 {
            0xFF_10_D0_20
        } else {
            0xFF_10_20_E0
        };
        for x in 0..4 {
            src[y * 4 + x] = c;
        }
    }
    let desc = TextureDesc::new(16, 16, 64, TextureFormat::Rgbx).unwrap();
    // Cover into 8x8 square: crops middle 4 rows (green only!).
    let (img, dx, dy) = ImageSrc::fitted(4, 8, 8, 8, &src, ScaleMode::Cover, false).unwrap();
    assert_eq!((dx, dy), (0, 0));
    let mut enc = CommandEncoder::new();
    enc.draw_image(img, dx, dy, WHITE, None).unwrap();
    let mut buf = vec![0u8; 16 * 64];
    Queue::new()
        .submit(&enc.finish(), &mut buf, &desc, &PassDescriptor::clear(0, 0, 0))
        .unwrap();
    for y in 0..8 {
        for x in 0..8 {
            assert_eq!(px_at(&buf, &desc, x, y), desc.format().pack(0x10, 0xD0, 0x20));
        }
    }

    // Contain into 8x8 square: pillarboxed to x in [2, 6), outside stays black.
    let (img, dx, dy) = ImageSrc::fitted(4, 8, 8, 8, &src, ScaleMode::Contain, true).unwrap();
    assert_eq!((dx, dy), (2, 0));
    let mut enc = CommandEncoder::new();
    enc.draw_image(img, dx, dy, WHITE, None).unwrap();
    let mut buf = vec![0u8; 16 * 64];
    Queue::new()
        .submit(&enc.finish(), &mut buf, &desc, &PassDescriptor::clear(0, 0, 0))
        .unwrap();
    // Left and right margins untouched.
    assert_eq!(px_at(&buf, &desc, 0, 4), desc.format().pack(0, 0, 0));
    assert_eq!(px_at(&buf, &desc, 7, 4), desc.format().pack(0, 0, 0));
    // Inside pillarbox: top row red, middle row green, bottom row blue.
    assert_eq!(px_at(&buf, &desc, 3, 0), desc.format().pack(0xE0, 0x10, 0x10));
    assert_eq!(px_at(&buf, &desc, 3, 4), desc.format().pack(0x10, 0xD0, 0x20));
    assert_eq!(px_at(&buf, &desc, 3, 7), desc.format().pack(0x10, 0x20, 0xE0));
}

#[test]
fn rect_argb_rejects_bad_subrect_or_length() {
    let px = [0xFF_FF_FF_FFu32; 16];
    let desc = TextureDesc::new(16, 16, 64, TextureFormat::Rgbx).unwrap();
    let mut buf = vec![0u8; 16 * 64];
    let cases = [
        ImageSrc::RectArgb { sw: 4, sh: 4, sx: 2, sy: 0, cw: 3, ch: 4, dw: 4, dh: 4, premul: false, px: &px },
        ImageSrc::RectArgb { sw: 4, sh: 4, sx: 0, sy: 2, cw: 4, ch: 3, dw: 4, dh: 4, premul: true, px: &px },
        ImageSrc::RectArgb { sw: 4, sh: 4, sx: 0, sy: 0, cw: 0, ch: 4, dw: 4, dh: 4, premul: false, px: &px },
        ImageSrc::RectArgb { sw: 4, sh: 4, sx: 0, sy: 0, cw: 4, ch: 4, dw: 0, dh: 4, premul: false, px: &px },
        ImageSrc::RectArgb { sw: 4, sh: 4, sx: 0, sy: 0, cw: 4, ch: 4, dw: 4, dh: 4, premul: false, px: &px[..15] },
    ];
    for src in cases {
        let mut enc = CommandEncoder::new();
        enc.draw_image(src, 0, 0, WHITE, None).unwrap();
        let err = Queue::new()
            .submit(&enc.finish(), &mut buf, &desc, &PassDescriptor::new(LoadOp::Load, StoreOp::Store, None))
            .unwrap_err();
        assert_eq!(err, SubmitError::ImagePixelMismatch { index: 0 });
    }
}

#[test]
fn fill_mask_scaled_matches_1to1_and_scales_up_and_down() {
    let rows: [u8; 16] = [
        0, 0, 0, 0,
        0, 255, 255, 0,
        0, 255, 255, 0,
        0, 0, 0, 0,
    ];
    let mask = Mask { w: 4, h: 4, rows: &rows };
    let desc = TextureDesc::new(16, 16, 64, TextureFormat::Rgbx).unwrap();
    // 1:1 must be bit-identical to FillMask.
    let mut e1 = CommandEncoder::new();
    e1.fill_mask(mask, 2, 3, RED, MaskBlend::Shape).unwrap();
    let mut e2 = CommandEncoder::new();
    e2.fill_mask_scaled(mask, 2, 3, 4, 4, RED, MaskBlend::Shape).unwrap();
    let mut b1 = vec![0u8; 16 * 64];
    let mut b2 = vec![0u8; 16 * 64];
    let pass = PassDescriptor::clear(20, 30, 40);
    Queue::new().submit(&e1.finish(), &mut b1, &desc, &pass).unwrap();
    Queue::new().submit(&e2.finish(), &mut b2, &desc, &pass).unwrap();
    assert_eq!(b1, b2);

    // 2x upsample on alpha target produces solid interior and antialiased transition pixels.
    let adesc = TextureDesc::new_alpha(16, 16, 64, TextureFormat::Rgbx).unwrap();
    let mut abuf = vec![0u8; 16 * 64];
    let mut enc = CommandEncoder::new();
    enc.fill_mask_scaled(mask, 2, 2, 8, 8, WHITE, MaskBlend::Shape).unwrap();
    Queue::new().submit_clear_transparent(&enc.finish(), &mut abuf, &adesc, None).unwrap();
    let mut solid = 0;
    let mut mid = 0;
    for y in 2..10 {
        for x in 2..10 {
            let a = (px_at(&abuf, &adesc, x, y) >> 24) as u8;
            if a == 255 {
                solid += 1;
            } else if a > 0 {
                mid += 1;
            }
        }
    }
    assert!(solid >= 4 && mid >= 4, "expected solid and AA pixels: solid={solid} mid={mid}");
    // Downsample 4x4 -> 2x2 averages coverage cleanly.
    let mut enc = CommandEncoder::new();
    enc.fill_mask_scaled(mask, 0, 0, 2, 2, WHITE, MaskBlend::Shape).unwrap();
    let mut dbuf = vec![0u8; 16 * 64];
    Queue::new().submit_clear_transparent(&enc.finish(), &mut dbuf, &adesc, None).unwrap();
    let a00 = (px_at(&dbuf, &adesc, 0, 0) >> 24) as u8;
    assert!(a00 > 50 && a00 < 80, "expected ~64 quarter coverage, got {a00}");

    // Bad mask length rejected loud.
    let mut enc = CommandEncoder::new();
    enc.fill_mask_scaled(Mask { w: 4, h: 4, rows: &rows[..15] }, 0, 0, 8, 8, WHITE, MaskBlend::Shape).unwrap();
    let err = Queue::new().submit(&enc.finish(), &mut b1, &desc, &pass).unwrap_err();
    assert_eq!(err, SubmitError::MaskPixelMismatch { index: 0 });
}
