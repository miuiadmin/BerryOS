//! 纯放大快路径（预乘 `premul_magnify`，与非预乘快路径共用的取样游标 `MagCursor`）的验纸：
//!
//! - 比例恰为 1：预乘缩放逐字节等于不缩放的预乘 blit（两种格式、不透明面与 alpha 面、整层不透明度不到 255）；
//! - 放大：与测试侧照慢径写的参考（Q16 像素中心、三角权重、u128 累加归一）逐通道至多差 2——
//!   几种放大倍数（含一轴恰为 1）、目标偏移出界面被裁、源图子矩形、整层不透明度、alpha 目标面；
//! - 非预乘快路径与逐像素除法参考逐字节相同；透明键按未截断的覆盖面积判断；
//! - 常量色放大逐字节等于常量色；透明源像素不改目标。
//!
//! 目标面高都不小于 16 行（`TextureDesc` 的字形蜂格下限）。

use berry_gfx::cmd::{Color, CommandEncoder, ImageSrc};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;

const FORMATS: [TextureFormat; 2] = [TextureFormat::Rgbx, TextureFormat::Bgrx];
const WHITE: Color = Color { r: 255, g: 255, b: 255 };

fn r255(x: u32) -> u8 {
    ((x + 127) / 255) as u8
}

fn scaled(v: u8, alpha: u8) -> u8 {
    r255(v as u32 * alpha as u32)
}

fn over_premul(dst: [u8; 3], p: [u8; 3], a: u8) -> [u8; 3] {
    let ia = 255 - a as u32;
    [
        (p[0] as u32 + (dst[0] as u32 * ia + 127) / 255).min(255) as u8,
        (p[1] as u32 + (dst[1] as u32 * ia + 127) / 255).min(255) as u8,
        (p[2] as u32 + (dst[2] as u32 * ia + 127) / 255).min(255) as u8,
    ]
}

fn over_a(a_dst: u8, cov: u8) -> u8 {
    if cov == 255 {
        255
    } else {
        cov + r255(a_dst as u32 * (255 - cov as u32))
    }
}

struct Surface {
    d: TextureDesc,
    fb: Vec<u8>,
}

impl Surface {
    /// 不透明底图或 alpha 底图（A 写 255），行尾 padding 写 0xEE；每颗像素由 `f` 给色。
    fn new(w: usize, h: usize, stride: usize, fmt: TextureFormat, alpha: bool, f: impl Fn(i32, i32) -> [u8; 3]) -> Surface {
        let d = if alpha {
            TextureDesc::new_alpha(w, h, stride, fmt).unwrap()
        } else {
            TextureDesc::new(w, h, stride, fmt).unwrap()
        };
        let mut fb = vec![0xEEu8; d.need_bytes()];
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = f(x as i32, y as i32);
                let px = if alpha { fmt.pack_a(r, g, b, 255) } else { fmt.pack(r, g, b) };
                let o = y * stride + x * 4;
                fb[o..o + 4].copy_from_slice(&px.to_le_bytes());
            }
        }
        Surface { d, fb }
    }

    fn rgba(&self, x: i32, y: i32) -> [u8; 4] {
        let o = y as usize * self.d.stride() + x as usize * 4;
        let p = u32::from_le_bytes(self.fb[o..o + 4].try_into().unwrap());
        match self.d.format() {
            TextureFormat::Rgbx => [(p >> 16) as u8, (p >> 8) as u8, p as u8, (p >> 24) as u8],
            TextureFormat::Bgrx => [p as u8, (p >> 8) as u8, (p >> 16) as u8, (p >> 24) as u8],
        }
    }

    fn submit<'a>(&mut self, f: impl FnOnce(&mut CommandEncoder<'a>)) {
        let mut enc = CommandEncoder::new();
        f(&mut enc);
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut self.fb, &self.d, &PassDescriptor::load()).unwrap();
    }
}

fn bg(x: i32, y: i32) -> [u8; 3] {
    [(x * 7 + y * 3 + 11) as u8 & 0xFF, (x * 5 + y * 13 + 200) as u8 & 0xFF, (x * 11 + y * 2 + 90) as u8 & 0xFF]
}

/// 线性同余发生器：预乘形的一颗像素（通道 ≤ A）。
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0 >> 33
    }

    fn premul(&mut self) -> u32 {
        let a = (self.next() % 256) as u32;
        let r = (self.next() % 256) as u32 * a / 255;
        let g = (self.next() % 256) as u32 * a / 255;
        let b = (self.next() % 256) as u32 * a / 255;
        (a << 24) | (r << 16) | (g << 8) | b
    }
}

// ———————— 测试侧的参考：照慢径写（Q16 中心、三角权重、u128 累加归一） ————————

struct Axis {
    src: u64,
    scale: u64,
}

impl Axis {
    fn new(src: u32, dst: u32) -> Axis {
        Axis { src: src as u64, scale: src as u64 * 65536 / dst as u64 }
    }

    fn center(&self, o: u32) -> u64 {
        ((2 * o as u64 + 1) * self.scale / 2).clamp(32768, self.src * 65536 - 32768)
    }

    fn tri_start(&self, o: u32) -> u64 {
        (self.center(o) - 32768) >> 16
    }

    fn weight(&self, o: u32, i: u64) -> u64 {
        let i0 = self.tri_start(o);
        if i0 + 1 >= self.src {
            return if i == i0 { 65536 } else { 0 };
        }
        65536u64.saturating_sub((i * 65536 + 32768).abs_diff(self.center(o)))
    }
}

/// 慢径在目标像素 `(ox, oy)` 上取到的预乘像素。
fn ref_sample(px: &[u32], stride: usize, bx: usize, by: usize, sw: u32, sh: u32, dw: u32, dh: u32, ox: u32, oy: u32) -> [u32; 4] {
    let (ax, ay) = (Axis::new(sw, dw), Axis::new(sh, dh));
    let (i0, j0) = (ax.tri_start(ox), ay.tri_start(oy));
    let norm: u128 = 65536 * 65536;
    let (mut ar, mut ag, mut ab, mut aa) = (0u128, 0u128, 0u128, 0u128);
    for j in j0..(j0 + 2).min(sh as u64) {
        let wy = ay.weight(oy, j) as u128;
        for i in i0..(i0 + 2).min(sw as u64) {
            let w = ax.weight(ox, i) as u128;
            let p = px[(by + j as usize) * stride + bx + i as usize];
            ar += u128::from((p >> 16) & 0xFF) * w * wy;
            ag += u128::from((p >> 8) & 0xFF) * w * wy;
            ab += u128::from(p & 0xFF) * w * wy;
            aa += u128::from(p >> 24) * w * wy;
        }
    }
    let q = norm / 2;
    [((ar + q) / norm) as u32, ((ag + q) / norm) as u32, ((ab + q) / norm) as u32, ((aa + q) / norm) as u32]
}

/// 参考样本落到目标 `dst`（落笔之前的底图）上之后的整颗像素（整层不透明度、预乘 SrcOver、alpha 面的 A）。
fn ref_pixel(dst: [u8; 4], sample: [u32; 4], alpha: u8, alpha_surface: bool) -> [u8; 4] {
    let a = scaled(sample[3] as u8, alpha);
    if a == 0 {
        return dst;
    }
    let p = [scaled(sample[0] as u8, alpha), scaled(sample[1] as u8, alpha), scaled(sample[2] as u8, alpha)];
    let [r, g, b, _] = dst;
    let out = if a == 255 { p } else { over_premul([r, g, b], p, a) };
    [out[0], out[1], out[2], if alpha_surface { over_a(dst[3], a) } else { dst[3] }]
}

/// 整面逐像素比：目标矩形 `(dx, dy, dw, dh)` 里的像素对参考（容差 2——两轴的权重各截到 1/256，
/// 总变差至多 1/128，乘 255 不足 2），外面逐字节等于底图。
fn check_premul(
    s: &Surface,
    px: &[u32],
    stride: usize,
    bx: usize,
    by: usize,
    sw: u32,
    sh: u32,
    dx: i32,
    dy: i32,
    dw: u32,
    dh: u32,
    alpha: u8,
    what: &str,
) {
    let (w, h) = (s.d.w() as i32, s.d.h() as i32);
    let mut worst = 0u32;
    for y in 0..h {
        for x in 0..w {
            let got = s.rgba(x, y);
            let under: [u8; 4] = bg(x, y).iter().copied().chain(core::iter::once(if s.d.alpha() { 255 } else { 0 })).collect::<Vec<_>>().try_into().unwrap();
            let inside = x >= dx && y >= dy && ((x - dx) as u32) < dw && ((y - dy) as u32) < dh;
            let want = if inside {
                ref_pixel(under, ref_sample(px, stride, bx, by, sw, sh, dw, dh, (x - dx) as u32, (y - dy) as u32), alpha, s.d.alpha())
            } else {
                under
            };
            let diff = got.iter().zip(want).map(|(a, b)| a.abs_diff(b) as u32).max().unwrap_or(0);
            assert!(diff <= 2, "{what}: ({x},{y}) got {got:?} want {want:?}");
            worst = worst.max(diff);
        }
    }
    assert!(worst <= 2);
}

/// 比例恰为 1：预乘缩放逐字节等于不缩放的预乘 blit。
#[test]
fn ratio_one_is_bit_exact() {
    let mut g = Lcg(7);
    let src: Vec<u32> = (0..15).map(|_| g.premul()).collect();
    for fmt in FORMATS {
        for alpha in [255u8, 200] {
            for alpha_surface in [false, true] {
                let mut a = Surface::new(12, 18, 48, fmt, alpha_surface, bg);
                let mut b = Surface::new(12, 18, 48, fmt, alpha_surface, bg);
                a.submit(|e| {
                    e.draw_image(ImageSrc::PremulScaledArgb { sw: 5, sh: 3, dw: 5, dh: 3, px: &src }, 2, 1, WHITE, None).unwrap();
                    e.draw_image(
                        ImageSrc::RectArgb { sw: 5, sh: 3, sx: 1, sy: 0, cw: 3, ch: 3, dw: 3, dh: 3, premul: true, px: &src },
                        -1,
                        4,
                        WHITE,
                        None,
                    )
                    .unwrap();
                });
                b.submit(|e| {
                    e.draw_image(ImageSrc::PremulArgb { w: 5, h: 3, px: &src }, 2, 1, WHITE, None).unwrap();
                    // 子矩形的 1:1：照搬对应的那几颗。
                    for y in 0..3u32 {
                        for x in 0..3u32 {
                            e.draw_image(ImageSrc::PremulArgb { w: 1, h: 1, px: &src[(y * 5 + x + 1) as usize..(y * 5 + x + 1) as usize + 1] }, x as i32 - 1, y as i32 + 4, WHITE, None).unwrap();
                        }
                    }
                });
                assert_eq!(a.fb, b.fb, "ratio one {fmt:?} alpha={alpha} alpha_surface={alpha_surface}");
            }
        }
    }
}

/// 放大：与慢径的参考逐通道至多差 2（几种倍数、一轴恰为 1、偏移出界面被裁、alpha 目标面）。
#[test]
fn magnify_matches_triangle_reference_within_one() {
    let mut g = Lcg(2026);
    let src: Vec<u32> = (0..7 * 5).map(|_| g.premul()).collect();
    let cases: [(u32, u32, u32, u32, i32, i32); 8] = [
        (7, 5, 11, 7, 1, 2),
        (7, 5, 21, 15, 0, 0),
        (7, 5, 14, 5, -3, 1),
        (7, 5, 7, 10, 4, -2),
        (7, 5, 30, 22, -9, -7),
        (7, 5, 8, 6, 9, 5),
        (7, 5, 13, 9, 2, 10),
        (3, 2, 7, 5, 5, 1),
    ];
    for fmt in FORMATS {
        for alpha_surface in [false, true] {
            for (sw, sh, dw, dh, dx, dy) in cases {
                // 末尾一形的源是 7×5 源图左上角的 3×2（子矩形也放大）。
                let mut sub = Vec::with_capacity((sw * sh) as usize);
                for y in 0..sh {
                    for x in 0..sw {
                        sub.push(src[(y * 7 + x) as usize]);
                    }
                }
                let mut s = Surface::new(14, 17, 56, fmt, alpha_surface, bg);
                s.submit(|e| {
                    e.draw_image(ImageSrc::PremulScaledArgb { sw, sh, dw, dh, px: &sub }, dx, dy, WHITE, None).unwrap();
                });
                let what = format!("scaled {fmt:?} alpha_surface={alpha_surface} src={sw}x{sh} dst={dw}x{dh} at ({dx},{dy})");
                check_premul(&s, &sub, sw as usize, 0, 0, sw, sh, dx, dy, dw, dh, 255, &what);
            }
        }
    }
}

/// 整层不透明度不到 255 时同一条参考。
#[test]
fn magnify_with_layer_alpha_matches_reference() {
    let mut g = Lcg(99);
    let src: Vec<u32> = (0..7 * 5).map(|_| g.premul()).collect();
    for fmt in FORMATS {
        for alpha_surface in [false, true] {
            let mut s = Surface::new(14, 17, 56, fmt, alpha_surface, bg);
            s.submit(|e| {
                e.set_alpha(180).unwrap();
                e.draw_image(ImageSrc::PremulScaledArgb { sw: 7, sh: 5, dw: 11, dh: 7, px: &src }, 1, 2, WHITE, None).unwrap();
            });
            check_premul(&s, &src, 7, 0, 0, 7, 5, 1, 2, 11, 7, 180, "layer alpha");
        }
    }
}

/// 源图子矩形的放大（图标位一类的 `RectArgb` 预乘形）。
#[test]
fn rect_premul_subrect_magnify_matches_reference() {
    let mut g = Lcg(4096);
    let atlas: Vec<u32> = (0..8 * 6).map(|_| g.premul()).collect();
    for fmt in FORMATS {
        let mut s = Surface::new(16, 17, 64, fmt, false, bg);
        s.submit(|e| {
            e.draw_image(
                ImageSrc::RectArgb { sw: 8, sh: 6, sx: 2, sy: 1, cw: 4, ch: 3, dw: 10, dh: 9, premul: true, px: &atlas },
                3,
                1,
                WHITE,
                None,
            )
            .unwrap();
        });
        check_premul(&s, &atlas, 8, 2, 1, 4, 3, 3, 1, 10, 9, 255, "rect sub");
    }
}

/// A horizontal half-covered edge must be continuous, even at odd horizontal phases.
#[test]
fn keyed_half_coverage_has_no_holes() {
    // At (1, 1) in 5×3, fx=25 and fy=128. The opaque weights sum to
    // 32768, but separately truncating 231/2 and 25/2 yields only 127.
    let src = [0xFF_12_34_56, 0xFF_12_34_56, 0x00_FF_FF_FF, 0x00_FF_FF_FF];
    for fmt in FORMATS {
        for image in [
            ImageSrc::SmoothArgb { sw: 2, sh: 2, dw: 5, dh: 3, px: &src },
            ImageSrc::RectArgb {
                sw: 2, sh: 2, sx: 0, sy: 0, cw: 2, ch: 2, dw: 5, dh: 3, premul: false, px: &src,
            },
        ] {
            let mut s = Surface::new(8, 16, 36, fmt, false, bg);
            s.submit(|e| e.draw_image(image, 0, 0, WHITE, None).unwrap());
            for y in 0..3 {
                for x in 0..5 {
                    let want = if y < 2 { [0x12, 0x34, 0x56] } else { bg(x, y) };
                    assert_eq!(s.rgba(x, y)[..3], want, "{fmt:?} ({x},{y})");
                }
            }
            assert_eq!(&s.fb[32..36], &[0xEE; 4]);
        }
    }
}

/// 非预乘快路径（一位透明键、不透明样本归一）与逐像素除法参考逐字节相同。
#[test]
fn nonpremul_fast_path_equals_per_pixel_division() {
    let mut g = Lcg(31337);
    for fmt in FORMATS {
        let (sw, sh, sx, sy, cw, ch, dw, dh, dx, dy) = (9u32, 7u32, 1u32, 2u32, 6u32, 4u32, 15u32, 10u32, 2i32, 1i32);
        let atlas: Vec<u32> = (0..sw * sh)
            .map(|_| {
                let keyed = g.next() % 5 == 0;
                if keyed { g.next() as u32 & 0x00FF_FFFF } else { 0xFF00_0000 | (g.next() as u32 & 0x00FF_FFFF) }
            })
            .collect();
        let mut s = Surface::new(20, 17, 80, fmt, false, bg);
        s.submit(|e| {
            e.draw_image(
                ImageSrc::RectArgb { sw, sh, sx, sy, cw, ch, dw, dh, premul: false, px: &atlas },
                dx,
                dy,
                WHITE,
                None,
            )
            .unwrap();
        });
        for y in 0..17 {
            for x in 0..20 {
                let want: [u8; 4] = if x < dx || y < dy || ((x - dx) as u32) >= dw || ((y - dy) as u32) >= dh {
                    let [r, g2, b] = bg(x, y);
                    [r, g2, b, 0]
                } else {
                    let (ox, oy) = ((x - dx) as i64, (y - dy) as i64);
                    let cy = ((2 * oy + 1) * ch as i64 * 65536 / (2 * dh as i64)) - 32768;
                    let y0 = (cy / 65536).clamp(0, ch as i64 - 1) as usize;
                    let y1 = (y0 + 1).min(ch as usize - 1);
                    let fy = ((cy - y0 as i64 * 65536).max(0) / 256) as u32;
                    let cx = ((2 * ox + 1) * cw as i64 * 65536 / (2 * dw as i64)) - 32768;
                    let x0 = (cx / 65536).clamp(0, cw as i64 - 1) as usize;
                    let x1 = (x0 + 1).min(cw as usize - 1);
                    let fx = ((cx - x0 as i64 * 65536).max(0) / 256) as u32;
                    let at = |xx: usize, yy: usize| atlas[((sy as usize + yy) * sw as usize + sx as usize + xx) as usize];
                    let (p00, p01, p10, p11) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
                    let (fx0, fy0) = (256 - fx, 256 - fy);
                    let (w00, w01, w10, w11) = (fx0 * fy0, fx * fy0, fx0 * fy, fx * fy);
                    let mix = |sft: u32| ((((p00 >> sft) & 0xFF) * w00 + ((p01 >> sft) & 0xFF) * w01 + ((p10 >> sft) & 0xFF) * w10 + ((p11 >> sft) & 0xFF) * w11 + 32768) >> 16) as u8;
                    if (p00 & p01 & p10 & p11) >> 24 != 0 {
                        [mix(16), mix(8), mix(0), 0]
                    } else {
                        let (mut norm, mut rr, mut gg, mut bb) = (0u32, 0u32, 0u32, 0u32);
                        for (p, w) in [(p00, w00), (p01, w01), (p10, w10), (p11, w11)] {
                            if p >> 24 != 0 {
                                let wk = w >> 8;
                                norm += wk;
                                rr += ((p >> 16) & 0xFF) * wk;
                                gg += ((p >> 8) & 0xFF) * wk;
                                bb += (p & 0xFF) * wk;
                            }
                        }
                        // Compute uncovered area independently of the colour accumulator.
                        let transparent = [(p00, w00), (p01, w01), (p10, w10), (p11, w11)]
                            .into_iter().filter(|&(p, _)| p >> 24 == 0).map(|(_, w)| w).sum::<u32>();
                        if transparent <= 32768 {
                            [(rr / norm) as u8, (gg / norm) as u8, (bb / norm) as u8, 0]
                        } else {
                            bg(x, y).iter().copied().chain(core::iter::once(0)).collect::<Vec<_>>().try_into().unwrap()
                        }
                    }
                };
                let got = s.rgba(x, y);
                assert_eq!(got, want, "nonpremul {fmt:?} ({x},{y})");
            }
        }
    }
}

/// 常量色放大逐字节等于同一个混合色（1×1 的源没有过渡带）；全透明的源不改目标。
#[test]
fn flat_and_transparent_sources() {
    for fmt in FORMATS {
        // 常量半透明（预乘形：通道 ≤ A）的 1×1 源放大 8 倍：64 颗都是它与底图的同一个混合结果。
        let flat = [0x8040_8020u32];
        let mut s = Surface::new(16, 18, 64, fmt, false, bg);
        s.submit(|e| {
            e.draw_image(ImageSrc::PremulScaledArgb { sw: 1, sh: 1, dw: 8, dh: 8, px: &flat }, 1, 1, WHITE, None).unwrap();
        });
        for y in 1..9 {
            for x in 1..9 {
                let want = over_premul(bg(x, y), [0x40, 0x80, 0x20], 0x80);
                assert_eq!(&s.rgba(x, y)[..3], &want, "flat {fmt:?} ({x},{y})");
            }
        }
        // 全透明的 1×1 源放大 8 倍：目标一个字节都不动（面外也照旧是底图）。
        let clear = [0x0000_0000u32];
        let mut t = Surface::new(16, 18, 64, fmt, false, bg);
        let before = t.fb.clone();
        t.submit(|e| {
            e.draw_image(ImageSrc::PremulScaledArgb { sw: 1, sh: 1, dw: 8, dh: 8, px: &clear }, 1, 1, WHITE, None).unwrap();
        });
        assert_eq!(t.fb, before, "transparent {fmt:?}");
    }
}

/// 目标宽或高超过 i32::MAX 时预乘放大必须按 i32::MAX 夹取可见框，不能因 `as i32` 折成负值把整张图丢掉。
#[test]
fn premul_magnify_clamps_dest_above_i32_max() {
    let over = i32::MAX as u32 + 1;
    let red = [0xFFFF_0000u32];
    for (dw, dh) in [(over, 8u32), (8u32, over)] {
        let mut s_premul = Surface::new(16, 18, 64, TextureFormat::Rgbx, false, bg);
        s_premul.submit(|e| {
            e.draw_image(ImageSrc::PremulScaledArgb { sw: 1, sh: 1, dw, dh, px: &red }, 1, 1, WHITE, None).unwrap();
        });
        let mut s_rect_p = Surface::new(16, 18, 64, TextureFormat::Rgbx, false, bg);
        s_rect_p.submit(|e| {
            e.draw_image(
                ImageSrc::RectArgb { sw: 1, sh: 1, sx: 0, sy: 0, cw: 1, ch: 1, dw, dh, premul: true, px: &red },
                1,
                1,
                WHITE,
                None,
            )
            .unwrap();
        });
        let mut s_rect_np = Surface::new(16, 18, 64, TextureFormat::Rgbx, false, bg);
        s_rect_np.submit(|e| {
            e.draw_image(
                ImageSrc::RectArgb { sw: 1, sh: 1, sx: 0, sy: 0, cw: 1, ch: 1, dw, dh, premul: false, px: &red },
                1,
                1,
                WHITE,
                None,
            )
            .unwrap();
        });
        let x_end = (1u64 + dw as u64).min(16) as i32;
        let y_end = (1u64 + dh as u64).min(18) as i32;
        assert_eq!(s_premul.fb, s_rect_np.fb, "PremulScaledArgb vs non-premul RectArgb dw={dw} dh={dh}");
        assert_eq!(s_rect_p.fb, s_rect_np.fb, "premul RectArgb vs non-premul RectArgb dw={dw} dh={dh}");
        for y in 1..y_end {
            for x in 1..x_end {
                assert_eq!(&s_premul.rgba(x, y)[..3], &[0xFF, 0x00, 0x00], "({x},{y}) dw={dw} dh={dh}");
            }
        }
        assert_eq!(&s_premul.rgba(0, 0)[..3], &bg(0, 0), "outside origin untouched");
    }
}

/// 宽条源图放大且大幅偏出左/上界时 `MagCursor::new` 不可 u64 乘法溢出（debug 下 panic、release
/// 下静默回绕到错的源列）：前 95_000 列填红、尾段 5_000 列填青，采样落在 95_237..=95_238 必出青。
#[test]
fn mag_cursor_wide_strip_far_offset_does_not_overflow() {
    let mut px = vec![0xFFFF_0000u32; 100_000];
    px[95_000..].fill(0xFF10_80E0);
    // 横条偏出左界 20 亿像素（o0 = 2_000_000_000，(2*o0+1)*(100_000<<16) > u64::MAX）。
    let mut s1 = Surface::new(16, 16, 64, TextureFormat::Rgbx, false, bg);
    s1.submit(|e| {
        e.draw_image(
            ImageSrc::PremulScaledArgb { sw: 100_000, sh: 1, dw: 2_100_000_000, dh: 16, px: &px },
            -2_000_000_000,
            0,
            WHITE,
            None,
        )
        .unwrap();
    });
    for y in 0..16 {
        for x in 0..16 {
            assert_eq!(&s1.rgba(x, y)[..3], &[0x10, 0x80, 0xE0], "premul horiz ({x},{y})");
        }
    }
    // 竖条偏出上界 20 亿像素，走 RectArgb 非预乘纯放大快路径。
    let mut s2 = Surface::new(16, 16, 64, TextureFormat::Rgbx, false, bg);
    s2.submit(|e| {
        e.draw_image(
            ImageSrc::RectArgb {
                sw: 1,
                sh: 100_000,
                sx: 0,
                sy: 0,
                cw: 1,
                ch: 100_000,
                dw: 16,
                dh: 2_100_000_000,
                premul: false,
                px: &px,
            },
            0,
            -2_000_000_000,
            WHITE,
            None,
        )
        .unwrap();
    });
    for y in 0..16 {
        for x in 0..16 {
            assert_eq!(&s2.rgba(x, y)[..3], &[0x10, 0x80, 0xE0], "nonpremul vert ({x},{y})");
        }
    }
}

/// `SmoothArgb` 宽/高条源图大幅偏出左/上界时坐标换算不可 i64 乘法溢出，且取样落在正确源列。
#[test]
fn smooth_argb_wide_strip_far_offset_does_not_overflow() {
    let mut px = vec![0xFFFF_0000u32; 100_000];
    px[95_000..].fill(0xFF10_80E0);
    let mut s1 = Surface::new(16, 16, 64, TextureFormat::Rgbx, false, bg);
    s1.submit(|e| {
        e.draw_image(
            ImageSrc::SmoothArgb { sw: 100_000, sh: 1, dw: 2_100_000_000, dh: 16, px: &px },
            -2_000_000_000,
            0,
            WHITE,
            None,
        )
        .unwrap();
    });
    for y in 0..16 {
        for x in 0..16 {
            assert_eq!(&s1.rgba(x, y)[..3], &[0x10, 0x80, 0xE0], "smooth horiz ({x},{y})");
        }
    }
    let mut s2 = Surface::new(16, 16, 64, TextureFormat::Rgbx, false, bg);
    s2.submit(|e| {
        e.draw_image(
            ImageSrc::SmoothArgb { sw: 1, sh: 100_000, dw: 16, dh: 2_100_000_000, px: &px },
            0,
            -2_000_000_000,
            WHITE,
            None,
        )
        .unwrap();
    });
    for y in 0..16 {
        for x in 0..16 {
            assert_eq!(&s2.rgba(x, y)[..3], &[0x10, 0x80, 0xE0], "smooth vert ({x},{y})");
        }
    }
}
