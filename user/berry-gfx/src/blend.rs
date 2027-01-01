//! 混合核——soft 光栅核的像素算术单源（预乘 SrcOver 与文字的线性光
//! 覆盖率混合）。依据 `docs/GUI合成与SDK终态标准-v2.0.md` 与
//! `.agents/plans/gfx/design.md` 契约一。
//!
//! # 像素口径
//!
//! 本 crate 支持两种目标面（由 [`crate::color::TextureDesc::alpha`] 区分）：
//!
//! - 不透明目标面（[`crate::color::TextureDesc::new`]，`alpha() == false`）：
//!   Rgbx/Bgrx 无 alpha 通道，合成结果恒写回不透明 RGB，保留字节恒 0——与
//!   [`crate::color::TextureFormat::pack`] 写出的像素逐字节同形；
//! - 带透明度目标面（[`crate::color::TextureDesc::new_alpha`]，`alpha() == true`）：
//!   保留字节当透明度 A（小端序最末字节），缓冲为**预乘** ARGB/BGRA（各
//!   颜色通道 ≤ A）。不透明写把 A 置 255；覆盖率混合与预乘合成的 A 通道走
//!   [`over_a`]，RGB 通道沿用 [`solid`]（目标 RGB 已是预乘值，直混即预乘
//!   SrcOver 结果）或 [`premul`]；文字蒙版在 alpha 目标面上也走 [`solid`]
//!   （线性光混合在预乘域不可合成）。
//! - 通道三元组按 `[r, g, b]` 传参（与目标格式的通道序无关——格式的拆装
//!   在 `raster` 的读写口做一次，算术只认 RGB 次序）。
//!
//! # 四个算子
//!
//! - [`solid`]：纯色按覆盖率合到目标（覆盖率 255 即不透明覆盖）——
//!   sRGB 编码域直混：`out = round((src·c + dst·(255 − c)) / 255)`；
//! - [`premul`]：预乘源像素按 alpha 合到目标（Porter-Duff SrcOver）：
//!   `out = src + round(dst·(255 − a) / 255)`；
//! - [`over_a`]：预乘 SrcOver 的透明度通道合成：
//!   `out = cov + round(a_dst·(255 − cov) / 255)`；
//! - [`text`]：文字形蒙版的线性光混合（仅不透明目标面）——源与目标各自经
//!   sRGB 解码到线性光按覆盖率配比，再编码回 sRGB。sRGB 域直混下同一个
//!   50% 覆盖率的白字落在黑底上只亮到 128（线性亮度 21.6%），笔画偏细；
//!   线性光配比后落在 188（线性亮度 50%），黑底白字与白底黑字的笔画观感
//!   对称。
//!
//! 全部无浮点、无分配、无 unsafe；操作数是 u8 与 u32 的乘积，上界
//! 65535·255 在 u32 域内，无溢出面。

/// 四舍五入除以 255：`⌊(x + 127) / 255⌋`。常量除法由编译器换成乘移序列，
/// 没有真除法；端点精确（x = 0 得 0、x = 255·k 得 k），定义域穷举钉板见
/// `div255_is_exact`。
///
/// 不用 `.agents/plans/gfx/design.md` 契约一写的无除法形
/// `((t + (t >> 8)) >> 8)`（t = x + 128）：那式只在 x ≤ 255·255 时与上式
/// 逐项相等，线性光混合的乘积上界是 65535·255，越界后会有差 1 的项。
#[inline]
pub const fn div255(x: u32) -> u32 {
    (x + 127) / 255
}

/// 纯色按覆盖率合到目标（sRGB 域直混）。`c == 255` 即不透明覆盖，`c == 0`
/// 原样返回（调用方据此跳过写入）。
#[inline]
pub fn solid(dst: [u8; 3], src: [u8; 3], c: u8) -> [u8; 3] {
    if c == 255 {
        return src;
    }
    if c == 0 {
        return dst;
    }
    let ic = 255 - c as u32;
    let mix = |d: u8, s: u8| div255(s as u32 * c as u32 + d as u32 * ic) as u8;
    [mix(dst[0], src[0]), mix(dst[1], src[1]), mix(dst[2], src[2])]
}

/// 预乘源像素按 alpha 合到目标（SrcOver）。`p` 是预乘后的 RGB（每通道
/// 不超过 `a`）；违例输入（通道大于 alpha）由饱和夹取兜住，不回绕出彩噪。
// ── G4 刀 1c：像素级混合模式（Multiply/Screen/Plus）────────────────────────────
// 单 Cmd 的混合**不需要临时面**——逐像素读 dst 算 src 即可。需要临时面的是"组混合"
//（PushLayer 带模式——先把一组 Cmd 画到 scratch 再整体混到目标），那是 2b 之后的事。
// `cov` 是层 alpha：先算混合结果，再按 cov 与 dst 直混（混合 × 覆盖率——与 `solid` 同律）。

/// Multiply：`dst × src / 255`——白色中性（白乘不变）。
#[inline]
pub fn multiply(dst: [u8; 3], src: [u8; 3], cov: u8) -> [u8; 3] {
    let m = |d: u8, s: u8| div255(d as u32 * s as u32) as u8;
    mix_cov(dst, [m(dst[0], src[0]), m(dst[1], src[1]), m(dst[2], src[2])], cov)
}

/// Screen：`255 − (255 − dst)(255 − src)/255`——黑色中性（黑屏不变）。
#[inline]
pub fn screen(dst: [u8; 3], src: [u8; 3], cov: u8) -> [u8; 3] {
    let sc = |d: u8, s: u8| (255 - div255((255 - d as u32) * (255 - s as u32))) as u8;
    mix_cov(dst, [sc(dst[0], src[0]), sc(dst[1], src[1]), sc(dst[2], src[2])], cov)
}

/// Plus（线性减淡）：`min(255, dst + src)`。
#[inline]
pub fn plus(dst: [u8; 3], src: [u8; 3], cov: u8) -> [u8; 3] {
    let pl = |d: u8, s: u8| (d as u32 + s as u32).min(255) as u8;
    mix_cov(dst, [pl(dst[0], src[0]), pl(dst[1], src[1]), pl(dst[2], src[2])], cov)
}

/// 混合结果按层 alpha 与 dst 直混（cov=255 原样、cov=0 不动）。
#[inline]
fn mix_cov(dst: [u8; 3], mixed: [u8; 3], cov: u8) -> [u8; 3] {
    if cov == 255 {
        return mixed;
    }
    if cov == 0 {
        return dst;
    }
    solid(dst, mixed, cov)
}

#[inline]
pub fn premul(dst: [u8; 3], p: [u8; 3], a: u8) -> [u8; 3] {
    if a == 255 {
        return p;
    }
    let ia = 255 - a as u32;
    let over = |d: u8, s: u8| (s as u32 + div255(d as u32 * ia)).min(255) as u8;
    [over(dst[0], p[0]), over(dst[1], p[1]), over(dst[2], p[2])]
}

/// 预乘 SrcOver 的透明度通道合成：`cov + round(a_dst·(255 − cov) / 255)`。
/// 端点精确：`cov == 255` 得 255、`cov == 0` 得 `a_dst`、`a_dst == 0` 得
/// `cov`；全定义域结果恒 ≤ 255，无溢出面。
#[inline]
pub fn over_a(a_dst: u8, cov: u8) -> u8 {
    if cov == 255 {
        return 255;
    }
    if cov == 0 {
        return a_dst;
    }
    let ic = 255 - cov as u32;
    (cov as u32 + div255(a_dst as u32 * ic)) as u8
}

/// sRGB 编码值 → 线性光（u16，65535 = 1.0）。
#[inline]
pub fn srgb_to_linear(v: u8) -> u16 {
    SRGB_TO_LINEAR[v as usize]
}

/// 线性光（u16，65535 = 1.0）→ sRGB 编码值：取解码表里离 `l` 最近的
/// 码值（恰在两码值正中时取较大者——与四舍五入同向）。解码表严格递增，
/// 相邻表项最小间隔 = 19 > 16（见 [`SRGB_BUCKET_IDX`]），故用 4096 桶的
/// 起点索引表 + 至多一次前进比较替代逐像素 8 步二分；结果与二分逐项
/// 恒等（宿主测试 `linear_to_srgb_bucket_matches_binary` 全域穷举）。
/// [`srgb_round_trip`] 钉 `from(to(v)) == v` 全域成立。
pub fn linear_to_srgb(l: u16) -> u8 {
    let t = &SRGB_TO_LINEAR[..];
    if l <= t[0] {
        return 0;
    }
    if l >= t[255] {
        return 255;
    }
    // 桶起点 base = (l>>4)*16 ≤ l < base+16；表项 = 最大 i 使 t[i] ≤ base。
    // 因相邻阈值差 ≥ 19，桶内至多跨过一条阈值——一次前进即可定位 lo。
    let mut lo = SRGB_BUCKET_IDX[(l >> 4) as usize] as usize;
    if lo < 254 && t[lo + 1] <= l {
        lo += 1;
    }
    let hi = lo + 1;
    // 不变量：t[lo] ≤ l < t[hi]（hi == lo + 1，lo < 255）。
    if l - t[lo] >= t[hi] - l {
        hi as u8
    } else {
        lo as u8
    }
}

/// 文字形蒙版的线性光混合：`cov` 是 8 位覆盖率（0 = 不着墨、255 = 全
/// 覆盖）。逐通道 `linear_to_srgb(round((lin(src)·cov + lin(dst)·(255 −
/// cov)) / 255))`。
#[inline]
pub fn text(dst: [u8; 3], src: [u8; 3], cov: u8) -> [u8; 3] {
    text_lin(
        dst,
        [
            srgb_to_linear(src[0]),
            srgb_to_linear(src[1]),
            srgb_to_linear(src[2]),
        ],
        src,
        cov,
    )
}

/// [`text`] 的预解码形：调用方在整段蒙版外只解码一次源色线性值，逐像素
/// 复用来省掉三个 LUT 读；`src` 仅用于 `cov == 255` 的精确直返原码值。
/// 结果与 [`text`] 逐位相同（宿主对拍）。
#[inline]
pub fn text_lin(dst: [u8; 3], src_lin: [u16; 3], src: [u8; 3], cov: u8) -> [u8; 3] {
    if cov == 255 {
        return src;
    }
    if cov == 0 {
        return dst;
    }
    let c = cov as u32;
    let ic = 255 - c;
    let mix = |d: u8, s_lin: u16| {
        let l = div255(s_lin as u32 * c + srgb_to_linear(d) as u32 * ic);
        linear_to_srgb(l as u16)
    };
    [
        mix(dst[0], src_lin[0]),
        mix(dst[1], src_lin[1]),
        mix(dst[2], src_lin[2]),
    ]
}

// ────────────────────── sRGB 解码表（编译期 const 求值） ──────────────────────

/// sRGB 传输特性（IEC 61966-2-1）的解码表：`SRGB_TO_LINEAR[v]` =
/// round(65535 · lin(v / 255))。表项由 const 求值烘进 .rodata，运行期
/// 零初始化；`srgb_table_matches_reference` 在宿主测试里用 `powf` 参考
/// 逐项对拍。
const SRGB_TO_LINEAR_CONST: [u16; 256] = build_srgb_to_linear();
pub static SRGB_TO_LINEAR: [u16; 256] = SRGB_TO_LINEAR_CONST;

/// [`linear_to_srgb`] 的 4096 桶起点索引：`SRGB_BUCKET_IDX[b]` = 最大 i 使
/// `SRGB_TO_LINEAR[i] <= b*16`（b=0..4095）。相邻表项最小间隔 19 > 16，
/// 故每桶至多一条阈值，查表结果再加至多一次比较即与二分精确等价（4KiB
/// .rodata 换文本混合每通道少 7 次比较/分支——TCG 与 4K 软光栅热路径）。
pub static SRGB_BUCKET_IDX: [u8; 4096] = build_srgb_bucket_idx();

const fn build_srgb_bucket_idx() -> [u8; 4096] {
    let t = SRGB_TO_LINEAR_CONST;
    let mut out = [0u8; 4096];
    let mut i = 0usize;
    let mut b = 0usize;
    while b < 4096 {
        let base = (b * 16) as u16;
        while i + 1 < 256 && t[i + 1] <= base {
            i += 1;
        }
        out[b] = i as u8;
        b += 1;
    }
    out
}

const fn build_srgb_to_linear() -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0usize;
    while i < 256 {
        let s = i as f64 / 255.0;
        let l = if s <= 0.04045 { s / 12.92 } else { pow_const((s + 0.055) / 1.055, 2.4) };
        // v = 255 时 l = 1.0，取整后是 65536——夹回 65535（白点是精确端点）。
        let v = (l * 65535.0 + 0.5) as u64;
        t[i] = if v > 65535 { 65535 } else { v as u16 };
        i += 1;
    }
    t
}

const fn pow_const(x: f64, e: f64) -> f64 {
    exp_const(e * ln_const(x))
}

/// 自然对数（const）：规范化到 [1, 2) 后走 atanh 级数——
/// `ln(m) = 2·(z + z³/3 + z⁵/5 + …)`，`z = (m − 1)/(m + 1)`，|z| ≤ 1/3，
/// 二十项后的尾项小于 3⁻⁴¹，远在 f64 精度之下。
const fn ln_const(x: f64) -> f64 {
    let mut m = x;
    let mut k: i32 = 0;
    while m >= 2.0 {
        m *= 0.5;
        k += 1;
    }
    while m < 1.0 {
        m *= 2.0;
        k -= 1;
    }
    let z = (m - 1.0) / (m + 1.0);
    let z2 = z * z;
    let mut term = z;
    let mut sum = 0.0f64;
    let mut n = 1.0f64;
    while n < 40.0 {
        sum += term / n;
        term *= z2;
        n += 2.0;
    }
    2.0 * sum + (k as f64) * core::f64::consts::LN_2
}

/// 指数（const）：规范化到 |r| ≤ ln2/2 后走泰勒级数（二十项），再按
/// 2 的整数次幂缩放。
const fn exp_const(y: f64) -> f64 {
    let mut n: i32 = 0;
    let mut r = y;
    let h = core::f64::consts::LN_2 / 2.0;
    while r > h {
        r -= core::f64::consts::LN_2;
        n += 1;
    }
    while r < -h {
        r += core::f64::consts::LN_2;
        n -= 1;
    }
    let mut term = 1.0f64;
    let mut sum = 1.0f64;
    let mut i = 1.0f64;
    while i < 20.0 {
        term *= r / i;
        sum += term;
        i += 1.0;
    }
    let mut p = 1.0f64;
    let mut j: i32 = 0;
    while j < n {
        p *= 2.0;
        j += 1;
    }
    while j > n {
        p *= 0.5;
        j -= 1;
    }
    sum * p
}

#[cfg(test)]
mod tests {
    use super::*;

    // —— div255 全定义域穷举：(x + 127) / 255 的精确形 ——
    #[test]
    fn div255_is_exact() {
        for x in 0..=65535u32 * 255 {
            assert_eq!(div255(x), (x + 127) / 255, "x={x}");
        }
        assert_eq!(div255(0), 0);
        assert_eq!(div255(255), 1);
        assert_eq!(div255(255 * 255), 255);
    }

    // —— 解码表对 powf 参考逐项相等（const 级数没有带偏表项）——
    #[test]
    fn srgb_table_matches_reference() {
        for v in 0..=255u8 {
            let s = v as f64 / 255.0;
            let l = if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) };
            assert_eq!(srgb_to_linear(v), (l * 65535.0 + 0.5) as u16, "v={v}");
        }
        assert_eq!(srgb_to_linear(0), 0);
        assert_eq!(srgb_to_linear(255), 65535);
        assert_eq!(srgb_to_linear(1), 20, "线性段：65535/255/12.92 = 19.9");
    }

    // —— 往返：线性域里的表项编码回原码值 ——
    #[test]
    fn srgb_round_trip() {
        for v in 0..=255u8 {
            assert_eq!(linear_to_srgb(srgb_to_linear(v)), v, "v={v}");
        }
        assert_eq!(linear_to_srgb(0), 0);
        assert_eq!(linear_to_srgb(65535), 255);
    }

    #[test]
    fn linear_to_srgb_bucket_matches_binary() {
        let t = &SRGB_TO_LINEAR[..];
        for i in 0..255u16 {
            assert!(t[(i + 1) as usize] - t[i as usize] >= 16, "bucket 前缀条件被破坏 i={i}");
        }
        for l in 0..=65535u16 {
            let want = if l <= t[0] {
                0
            } else if l >= t[255] {
                255
            } else {
                let (mut lo, mut hi) = (0usize, 255usize);
                while hi - lo > 1 {
                    let mid = (lo + hi) / 2;
                    if t[mid] <= l { lo = mid } else { hi = mid }
                }
                if l - t[lo] >= t[hi] - l { hi as u8 } else { lo as u8 }
            };
            assert_eq!(linear_to_srgb(l), want, "l={l}");
        }
    }

    #[test]
    fn text_lin_matches_text_all_cov_sample_colors() {
        for &s in &[0u8, 1, 17, 128, 200, 254, 255] {
            for &d in &[0u8, 1, 17, 128, 200, 254, 255] {
                let lin = [srgb_to_linear(s); 3];
                for c in 0..=255u8 {
                    assert_eq!(
                        text([d, d, d], [s, s, s], c),
                        text_lin([d, d, d], lin, [s, s, s], c),
                        "s={s} d={d} c={c}"
                    );
                }
            }
        }
    }

    // —— 编码单调（不回退）：线性光越大，码值不减 ——
    #[test]
    fn linear_to_srgb_is_monotonic() {
        let mut prev = 0u8;
        for l in 0..=65535u16 {
            let v = linear_to_srgb(l);
            assert!(v >= prev, "l={l}: {v} < {prev}");
            prev = v;
        }
    }

    // —— 编码是最近码值：与 powf 参考逐项对拍（容差 1——表项各自四舍五入过）——
    #[test]
    fn linear_to_srgb_matches_reference() {
        for step in 0..=4096u32 {
            let l = (step * 16) as u16;
            let s = l as f64 / 65535.0;
            let v = if s <= 0.0031308 { 12.92 * s } else { 1.055 * s.powf(1.0 / 2.4) - 0.055 };
            let want = (v * 255.0).round() as i32;
            let got = linear_to_srgb(l) as i32;
            assert!((got - want).abs() <= 1, "l={l}: got={got} want={want}");
        }
    }

    // —— 端点恒等：全覆盖 = 不透明覆盖、零覆盖 = 原样 ——
    #[test]
    fn endpoints_are_identities() {
        let dst = [10, 200, 37];
        let src = [201, 44, 190];
        assert_eq!(solid(dst, src, 255), src);
        assert_eq!(solid(dst, src, 0), dst);
        assert_eq!(text(dst, src, 255), src);
        assert_eq!(text(dst, src, 0), dst);
        assert_eq!(premul(dst, src, 255), src);
        assert_eq!(premul(dst, [0, 0, 0], 0), dst);
    }

    // —— 直混与预乘 SrcOver 对浮点参考（容差 1——两路各自四舍五入）——
    #[test]
    fn solid_and_premul_match_float_reference() {
        let vals = [0u8, 1, 3, 64, 127, 128, 200, 254, 255];
        for a in [1u8, 2, 3, 127, 128, 254] {
            for &d in &vals {
                for &s in &vals {
                    let got = solid([d; 3], [s; 3], a)[0] as i32;
                    let want = ((s as f64 * a as f64 + d as f64 * (255.0 - a as f64)) / 255.0).round() as i32;
                    assert!((got - want).abs() <= 1, "solid d={d} s={s} a={a}: {got} vs {want}");
                    // 预乘源取 (s·a/255, a)：与直混同一个合成结果（预乘只差在何时乘 a）。
                    let p = (s as u32 * a as u32 + 127) / 255;
                    let got = premul([d; 3], [p as u8; 3], a)[0] as i32;
                    assert!((got - want).abs() <= 2, "premul d={d} s={s} a={a}: {got} vs {want}");
                }
            }
        }
    }

    // —— 预乘违例输入不回绕：通道大于 alpha 时结果饱和在 255 ——
    #[test]
    fn premul_saturates_on_invalid_source() {
        assert_eq!(premul([255, 200, 10], [255, 255, 255], 128), [255, 255, 255]);
    }

    // —— 文字混合的线性光配比：输出解码后与参考线性值相差不超过一个码值步 ——
    #[test]
    fn text_blend_is_linear_light() {
        let vals = [0u8, 1, 5, 20, 64, 128, 200, 255];
        for c in [1u8, 2, 64, 127, 128, 200, 254] {
            for &d in &vals {
                for &s in &vals {
                    let out = text([d; 3], [s; 3], c)[0];
                    let want = (srgb_to_linear(s) as f64 * c as f64
                        + srgb_to_linear(d) as f64 * (255.0 - c as f64))
                        / 255.0;
                    let step = (srgb_to_linear(out) as f64 - want).abs();
                    let one_code = (srgb_to_linear(out) as f64 - srgb_to_linear(out.saturating_sub(1)) as f64)
                        .max(srgb_to_linear(out.saturating_add(1)) as f64 - srgb_to_linear(out) as f64)
                        .max(1.0);
                    assert!(step <= one_code + 0.51, "d={d} s={s} c={c}: out={out} want_lin={want}");
                }
            }
        }
    }

    // —— 对称性：黑底白字覆盖率 c 与白底黑字覆盖率 255 − c 是同一幅图的互补 ——
    //    （线性光配比下反转底色与字色等价于反转覆盖率）
    #[test]
    fn text_blend_inverts_symmetrically() {
        for c in 1u8..=254 {
            let white_on_black = text([0, 0, 0], [255, 255, 255], c)[0];
            let black_on_white = text([255, 255, 255], [0, 0, 0], 255 - c)[0];
            assert!(
                (white_on_black as i32 - black_on_white as i32).abs() <= 1,
                "c={c}: 白字黑底 {white_on_black} vs 黑字白底(255−c) {black_on_white}"
            );
        }
    }

    // —— 文字混合对覆盖率单调：亮字落在暗底上逐通道随覆盖率不减 ——
    #[test]
    fn text_blend_is_monotonic_in_coverage() {
        let mut prev = [0u8; 3];
        for c in 0u8..=255 {
            let v = text([20, 30, 40], [240, 230, 220], c);
            for ch in 0..3 {
                assert!(v[ch] >= prev[ch], "c={c} 通道 {ch}");
                prev[ch] = v[ch];
            }
        }
        assert_eq!(prev, [240, 230, 220]);
    }

    // —— 观感对照的锚点：50% 覆盖率的白字落黑底，直混 128、线性光 188 ——
    #[test]
    fn text_blend_anchor_half_coverage() {
        assert_eq!(solid([0, 0, 0], [255, 255, 255], 128), [128, 128, 128]);
        assert_eq!(text([0, 0, 0], [255, 255, 255], 128), [188, 188, 188]);
    }

    // —— over_a：端点精确、全定义域对参考式精确相等、对称性与单调性 ——
    #[test]
    fn over_a_endpoints_and_domain() {
        for v in 0..=255u8 {
            assert_eq!(over_a(v, 255), 255, "cov=255 a_dst={v}");
            assert_eq!(over_a(v, 0), v, "cov=0 a_dst={v}");
            assert_eq!(over_a(0, v), v, "a_dst=0 cov={v}");
            assert_eq!(over_a(255, v), 255, "a_dst=255 cov={v}");
        }
        // 中间值手工锚点。
        assert_eq!(over_a(128, 128), 192);
        assert_eq!(over_a(64, 128), 160);
        assert_eq!(over_a(100, 50), 130);
        // 全定义域 256×256 精确对拍浮点参考、交换律与不减性。
        for a_dst in 0..=255u8 {
            let mut prev = a_dst;
            for cov in 0..=255u8 {
                let got = over_a(a_dst, cov);
                let want = (cov as f64 + a_dst as f64 * (255.0 - cov as f64) / 255.0).round() as u8;
                assert_eq!(got, want, "a_dst={a_dst} cov={cov}");
                assert_eq!(got, over_a(cov, a_dst), "commutative a_dst={a_dst} cov={cov}");
                assert!(got >= prev, "monotonic a_dst={a_dst} cov={cov}: {got} < {prev}");
                assert!(got >= a_dst.max(cov), "lower_bound a_dst={a_dst} cov={cov}");
                prev = got;
            }
        }
    }
}
