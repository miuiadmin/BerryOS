//! thumb —— 卡片多任务的缩略图与背景虚化（2026-12-03 桌面三件步骤 10/11 纯图形面）。
//!
//! 两个纯算子（`no_std` + `alloc`，零 `unsafe`，宿主可逐像素对拍）：
//!
//! 1. [`downsample_card_rows`] / [`downsample_card`]：把应用帧缓冲（`TextureFormat::Rgbx`，
//!    `0x00RRGGBB` 小端）里的内容带裁片按盒滤波缩成 1/3 预乘 ARGB 小图（`0xAARRGGBB`），
//!    同时把抗锯齿圆角（4×4 子像素覆盖率）与柔和投影（二次平滑衰减）一次烘进透明度通道。
//!    外围四角严格全透明（`0x0000_0000`），供 `berry-ui` 的 `Image` 节点走 `PremulArgb` /
//!    `PremulScaledArgb` 直接合成到虚化壁纸上。流式按行读入（回调每次喂一行源像素），
//!    启动器侧只需 `berry_vmo_read` 逐行扫过应用帧缓冲，不必整幅 `vmar_map`。
//! 2. [`blur_wallpaper`]：O(W·H) 可分离两遍滑动窗盒滤波 + 压暗，开机时从预缩放壁纸烘出
//!    一张预模糊压暗的背景图，多任务切换器拖卡与弹簧期间 1:1 直拷，零逐帧模糊开销。

/// 卡片投影参数（缩略图坐标系，单位像素）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowSpec {
    /// 左右投影边距。
    pub pad_x: u32,
    /// 顶部投影边距。
    pub pad_top: u32,
    /// 底部投影边距（投影偏下，底部更宽）。
    pub pad_bottom: u32,
    /// 羽化半径（0 = 无投影）。
    pub blur: u32,
    /// 投影相对卡片向下的偏移。
    pub offset_y: i32,
    /// 贴着卡片边缘的阴影最大不透明度（0..=255）。
    pub max_alpha: u8,
}

impl ShadowSpec {
    /// 无投影、无留边（纯圆角卡片；单元测试与紧排场景用）。
    pub const NONE: ShadowSpec = ShadowSpec {
        pad_x: 0,
        pad_top: 0,
        pad_bottom: 0,
        blur: 0,
        offset_y: 0,
        max_alpha: 0,
    };

    /// 默认卡片投影（1/3 缩略图口径）：很轻的一圈柔影。iOS 实测卡的投影：贴着卡沿亮度低不到一成，
    /// 顶上约 13pt、底下约 20pt 内淡尽（2026-12-05 调研）——换到缩略图上是 19 与 29 像素；卡沿处最多约
    /// 16% 的黑（投影偏下，卡顶沿处约 9%），从这里二次衰减到零。留边盖得住投影：左右各 `blur`，上面
    /// `blur − offset_y`、下面 `blur + offset_y`。
    pub const CARD_DEFAULT: ShadowSpec = ShadowSpec {
        pad_x: 26,
        pad_top: 20,
        pad_bottom: 30,
        blur: 24,
        offset_y: 5,
        max_alpha: 40,
    };
}

/// 按缩放分母（通常 3）和投影留边推算缩略图尺寸：返回 `(img_w, img_h, card_w, card_h)`。
pub fn card_dims(content_w: u32, content_h: u32, scale_div: u32, shadow: ShadowSpec) -> (u32, u32, u32, u32) {
    let div = scale_div.max(1);
    let card_w = (content_w / div).max(1);
    let card_h = (content_h / div).max(1);
    let img_w = card_w.saturating_add(shadow.pad_x.saturating_mul(2));
    let img_h = card_h.saturating_add(shadow.pad_top).saturating_add(shadow.pad_bottom);
    (img_w, img_h, card_w, card_h)
}

/// 整数平方根（向下取整，精确无浮点）。
#[inline]
fn isqrt_u64(n: u64) -> u64 {
    if n < 2 {
        return n;
    }
    let mut x = 1u64 << ((64 - n.leading_zeros() + 1) / 2);
    loop {
        let nx = (x + n / x) >> 1;
        if nx >= x {
            return x;
        }
        x = nx;
    }
}

/// 圆角矩形 `[0, w) × [0, h)`（圆角半径 `r`）对像素 `(cx, cy)` 的抗锯齿覆盖率（0..=255）。
/// 内部非角区直接返 255、矩形外直接返 0，只在四角 `r × r` 里做 4×4 子像素采样（16 点）。
#[inline]
fn rounded_rect_coverage(cx: i32, cy: i32, w: u32, h: u32, r: u32) -> u8 {
    let (wi, hi) = (w as i32, h as i32);
    if cx < 0 || cy < 0 || cx >= wi || cy >= hi {
        return 0;
    }
    let ri = r as i32;
    if ri <= 0 {
        return 255;
    }
    // 判断是否落进四个角方块之一，若是则给出相对圆心的有符号偏移基数（像素左上角）。
    let (ox, oy) = if cx < ri && cy < ri {
        (cx - ri, cy - ri)
    } else if cx >= wi - ri && cy < ri {
        (cx - (wi - ri), cy - ri)
    } else if cx < ri && cy >= hi - ri {
        (cx - ri, cy - (hi - ri))
    } else if cx >= wi - ri && cy >= hi - ri {
        (cx - (wi - ri), cy - (hi - ri))
    } else {
        return 255;
    };
    // 4×4 子像素网格：子采样中心在 (8*ox + 2*k + 1) / 8（放大 8 倍全程整数）。
    let r8 = (ri as i64) * 8;
    let r8_sq = r8 * r8;
    let mut hits = 0u32;
    for sy in 0..4i64 {
        let dy = (oy as i64) * 8 + sy * 2 + 1;
        let dy2 = dy * dy;
        for sx in 0..4i64 {
            let dx = (ox as i64) * 8 + sx * 2 + 1;
            if dx * dx + dy2 <= r8_sq {
                hits += 1;
            }
        }
    }
    ((hits * 255 + 8) / 16) as u8
}

/// 点 `(cx, cy)` 像素中心到圆角矩形 `[0, w) × [0, h)`（圆角 `r`）的欧氏距离（Q8 定点，像素 × 256；
/// 在矩形内部返 0）。标准有符号距离式：`q = |p - c| - (half - r)`，`dist = |max(q, 0)| +
/// min(max(q.x, q.y), 0) - r`；坐标全程放大 2 倍（像素中心落在半格上）避免小数。
#[inline]
fn rounded_rect_dist_q8(cx: i32, cy: i32, w: u32, h: u32, r: u32) -> u32 {
    let px2 = (cx as i64) * 2 + 1;
    let py2 = (cy as i64) * 2 + 1;
    let half_w2 = w as i64;
    let half_h2 = h as i64;
    let r2 = (r as i64) * 2;
    let ax = (px2 - half_w2).abs() - (half_w2 - r2);
    let ay = (py2 - half_h2).abs() - (half_h2 - r2);
    let (qx, qy) = (ax.max(0), ay.max(0));
    let len_q8 = if qx == 0 && qy == 0 { 0 } else { isqrt_u64(((qx * qx + qy * qy) as u64) * 16_384) };
    let inside_q8 = ax.max(ay).min(0) * 128;
    let d = len_q8 as i64 + inside_q8 - r2 * 128;
    if d <= 0 {
        0
    } else {
        d as u32
    }
}

/// 按平滑二次衰减把点到卡片的距离折成投影不透明度（0..=max_alpha）。
#[inline]
fn shadow_alpha(cx: i32, cy: i32, card_w: u32, card_h: u32, r: u32, shadow: ShadowSpec) -> u8 {
    if shadow.blur == 0 || shadow.max_alpha == 0 {
        return 0;
    }
    let d_q8 = rounded_rect_dist_q8(cx, cy - shadow.offset_y, card_w, card_h, r);
    let blur_q8 = shadow.blur.saturating_mul(256);
    if d_q8 >= blur_q8 {
        return 0;
    }
    // t = (blur_q8 - d_q8) / blur_q8 ∈ (0, 1]，二次衰减 t^2。
    let rem = (blur_q8 - d_q8) as u64;
    let b = blur_q8 as u64;
    let t_q8 = (rem * 256) / b;
    let t2_q16 = t_q8 * t_q8;
    (((shadow.max_alpha as u64) * t2_q16 + 32_768) / 65_536).min(255) as u8
}

/// 流式把应用帧缓冲的裁片缩成带圆角与投影的预乘 ARGB 卡片小图。
///
/// - `crop` = `(cx, cy, cw, ch)` 源帧缓冲里的有效内容带矩形；
/// - `card_w`, `card_h` = 卡片本体缩略图宽高（不含投影留边）；
/// - `radius` = 卡片圆角半径（缩略图像素，自动夹到短边一半）；
/// - `shadow` = 四周投影留边与羽化；
/// - `dst` 长度须至少 `(card_w + 2*pad_x) * (card_h + pad_top + pad_bottom)`；
/// - `read_row(abs_y, &mut row_buf)` 读取源帧缓冲绝对行 `abs_y` 的 `crop_x..crop_x+crop_w` 段
///   （每像素 4 字节小端 `TextureFormat::Rgbx`：`0x00RRGGBB`），读败返 `false`。
///
/// 成功返 `true`，几何非法、缓冲不足或行读败返 `false`（绝不 panic）。
#[allow(clippy::too_many_arguments)]
pub fn downsample_card_rows<F>(
    crop: (u32, u32, u32, u32),
    card_w: u32,
    card_h: u32,
    radius: u32,
    shadow: ShadowSpec,
    dst: &mut [u32],
    mut read_row: F,
) -> bool
where
    F: FnMut(u32, &mut [u8]) -> bool,
{
    let (_crop_x, crop_y, crop_w, crop_h) = crop;
    if crop_w == 0 || crop_h == 0 || card_w == 0 || card_h == 0 {
        return false;
    }
    let img_w = match card_w.checked_add(shadow.pad_x.saturating_mul(2)) {
        Some(v) if v > 0 => v,
        _ => return false,
    };
    let img_h = match card_h.checked_add(shadow.pad_top).and_then(|v| v.checked_add(shadow.pad_bottom)) {
        Some(v) if v > 0 => v,
        _ => return false,
    };
    let total = match (img_w as usize).checked_mul(img_h as usize) {
        Some(v) if dst.len() >= v => v,
        _ => return false,
    };
    let r = radius.min(card_w / 2).min(card_h / 2);
    let row_bytes = match (crop_w as usize).checked_mul(4) {
        Some(v) => v,
        None => return false,
    };
    // 单行缓冲 + 卡片单行累加器（复用，零逐行分配）。
    let mut src_row = alloc::vec![0u8; row_bytes];
    let mut sum_r = alloc::vec![0u64; card_w as usize];
    let mut sum_g = alloc::vec![0u64; card_w as usize];
    let mut sum_b = alloc::vec![0u64; card_w as usize];
    let mut sum_n = alloc::vec![0u64; card_w as usize];

    // 预清整张目标（阴影留边区会在下方逐像素填，卡片外角保持 0x0000_0000）。
    for p in &mut dst[..total] {
        *p = 0;
    }

    // 逐行输出：落在卡片纵向带内的行顺带流式累加对应源行，落在留边区的行只算投影。
    let mut loaded_sy: Option<u32> = None;
    for oy in 0..img_h {
        let cy = oy as i32 - shadow.pad_top as i32;
        let in_card_y = cy >= 0 && (cy as u32) < card_h;
        if in_card_y {
            let cyu = cy as u32;
            let sy0 = ((cyu as u64) * (crop_h as u64) / (card_h as u64)) as u32;
            let sy1 = (((cyu as u64 + 1) * (crop_h as u64)) / (card_h as u64))
                .max(sy0 as u64 + 1)
                .min(crop_h as u64) as u32;
            sum_r.fill(0);
            sum_g.fill(0);
            sum_b.fill(0);
            sum_n.fill(0);
            for sy in sy0..sy1 {
                if loaded_sy != Some(sy) {
                    if !read_row(crop_y + sy, &mut src_row) {
                        return false;
                    }
                    loaded_sy = Some(sy);
                }
                for cx in 0..card_w as usize {
                    let sx0 = ((cx as u64) * (crop_w as u64) / (card_w as u64)) as usize;
                    let sx1 = (((cx as u64 + 1) * (crop_w as u64)) / (card_w as u64))
                        .max(sx0 as u64 + 1)
                        .min(crop_w as u64) as usize;
                    let (mut rr, mut gg, mut bb) = (0u64, 0u64, 0u64);
                    for sx in sx0..sx1 {
                        let off = sx * 4;
                        let px = u32::from_le_bytes([
                            src_row[off],
                            src_row[off + 1],
                            src_row[off + 2],
                            src_row[off + 3],
                        ]);
                        rr += ((px >> 16) & 0xFF) as u64;
                        gg += ((px >> 8) & 0xFF) as u64;
                        bb += (px & 0xFF) as u64;
                    }
                    sum_r[cx] += rr;
                    sum_g[cx] += gg;
                    sum_b[cx] += bb;
                    sum_n[cx] += (sx1 - sx0) as u64;
                }
            }
        }

        let row_off = (oy as usize) * (img_w as usize);
        for ox in 0..img_w {
            let cx = ox as i32 - shadow.pad_x as i32;
            let cov = if in_card_y {
                rounded_rect_coverage(cx, cy, card_w, card_h, r)
            } else {
                0
            };
            let (pr, pg, pb) = if cov > 0 {
                let cxi = cx as usize;
                let n = sum_n[cxi].max(1);
                let rr = ((sum_r[cxi] + n / 2) / n).min(255) as u32;
                let gg = ((sum_g[cxi] + n / 2) / n).min(255) as u32;
                let bb = ((sum_b[cxi] + n / 2) / n).min(255) as u32;
                let c = cov as u32;
                (
                    (rr * c + 127) / 255,
                    (gg * c + 127) / 255,
                    (bb * c + 127) / 255,
                )
            } else {
                (0, 0, 0)
            };
            let out_a = if cov == 255 {
                255u32
            } else {
                let sa = shadow_alpha(cx, cy, card_w, card_h, r, shadow) as u32;
                let c = cov as u32;
                c + (sa * (255 - c) + 127) / 255
            };
            dst[row_off + ox as usize] = (out_a << 24) | (pr << 16) | (pg << 8) | pb;
        }
    }
    true
}

/// 平面缓冲便捷版（整帧缓冲在内存切片里时使用；宿主测试直接调用）。
#[allow(clippy::too_many_arguments)]
pub fn downsample_card(
    src_fb: &[u8],
    src_stride: usize,
    crop: (u32, u32, u32, u32),
    card_w: u32,
    card_h: u32,
    radius: u32,
    shadow: ShadowSpec,
    dst: &mut [u32],
) -> bool {
    let (crop_x, crop_y, crop_w, crop_h) = crop;
    let x_off = match (crop_x as usize).checked_mul(4) {
        Some(v) => v,
        None => return false,
    };
    let row_bytes = match (crop_w as usize).checked_mul(4) {
        Some(v) => v,
        None => return false,
    };
    if x_off.saturating_add(row_bytes) > src_stride {
        return false;
    }
    let need_end = match ((crop_y as usize).saturating_add(crop_h as usize)).checked_mul(src_stride) {
        Some(v) if v <= src_fb.len() => v,
        _ => return false,
    };
    let _ = need_end;
    downsample_card_rows(crop, card_w, card_h, radius, shadow, dst, |abs_y, out| {
        let base = (abs_y as usize) * src_stride + x_off;
        if base + out.len() > src_fb.len() {
            return false;
        }
        out.copy_from_slice(&src_fb[base..base + out.len()]);
        true
    })
}

/// 独立的一行或一列。先备份原始像素，输出写回原位，保留每一遍向下取整的语义。
fn blur_line(buf: &mut [u32], tmp: &mut [u32], stride: usize, radius: usize) {
    let n = tmp.len();
    if n == 1 { return; }
    for (i, p) in tmp.iter_mut().enumerate() { *p = buf[i * stride]; }
    let win = 2 * radius as u64 + 1;
    let channels = |p: u32| [u64::from((p >> 16) & 255), u64::from((p >> 8) & 255), u64::from(p & 255)];
    // 复制边缘按权重计入；半径远大于行长时也只扫描真实的 n 个像素。
    let last = radius.min(n - 1);
    let mut sums = channels(tmp[0]).map(|v| v * (radius as u64 + 1));
    for &p in &tmp[1..=last] {
        let rgb = channels(p);
        for k in 0..3 { sums[k] += rgb[k]; }
    }
    let edge = channels(tmp[n - 1]);
    for k in 0..3 { sums[k] += edge[k] * (radius - last) as u64; }
    for i in 0..n {
        let [r, g, b] = sums.map(|v| (v / win) as u32);
        buf[i * stride] = 0xff00_0000 | (r << 16) | (g << 8) | b;
        let outgoing = channels(tmp[i.saturating_sub(radius)]);
        let incoming = channels(tmp[(i + 1).saturating_add(radius).min(n - 1)]);
        for k in 0..3 { sums[k] = sums[k] - outgoing[k] + incoming[k]; }
    }
}

fn box_blur_pass(buf: &mut [u32], tmp: &mut [u32], w: usize, h: usize, radius: usize) {
    for row in buf.chunks_exact_mut(w) { blur_line(row, &mut tmp[..w], 1, radius); }
    for x in 0..w { blur_line(&mut buf[x..], &mut tmp[..h], w, radius); }
}

/// 烘一张预模糊、压暗的多任务背景图（`0xFFRRGGBB`）：两遍滑动窗盒滤波近似高斯虚化，
/// 再按 `darken_num / darken_den` 压暗（如 `55 / 100`），卡片与白色应用名在其上清晰可读。
pub fn blur_wallpaper(
    src: &[u32],
    w: u32,
    h: u32,
    radius: u32,
    darken_num: u32,
    darken_den: u32,
    dst: &mut [u32],
) -> bool {
    let (wu, hu) = (w as usize, h as usize);
    let total = match wu.checked_mul(hu) {
        Some(n) if n > 0 && src.len() >= n && dst.len() >= n => n,
        _ => return false,
    };
    dst[..total].copy_from_slice(&src[..total]);
    blur_wallpaper_in_place(&mut dst[..total], w, h, radius, darken_num, darken_den)
}

/// 原地两次可分离盒滤波。仅暂存最长一行或一列，申请失败时保持输入原样并返回 false。
pub fn blur_wallpaper_in_place(
    buf: &mut [u32],
    w: u32,
    h: u32,
    radius: u32,
    darken_num: u32,
    darken_den: u32,
) -> bool {
    let (wu, hu) = (w as usize, h as usize);
    let total = match wu.checked_mul(hu) {
        Some(n) if n > 0 && buf.len() >= n => n,
        _ => return false,
    };
    let den = u64::from(darken_den.max(1));
    let num = u64::from(darken_num).min(den);
    if radius > 0 {
        let mut tmp = alloc::vec::Vec::new();
        let len = wu.max(hu);
        if tmp.try_reserve_exact(len).is_err() { return false; }
        tmp.resize(len, 0u32);
        let r = radius as usize;
        box_blur_pass(&mut buf[..total], &mut tmp, wu, hu, r);
        box_blur_pass(&mut buf[..total], &mut tmp, wu, hu, r);
    }
    for p in &mut buf[..total] {
        let scale = |x: u32| (u64::from(x & 255) * num / den) as u32;
        let (r, g, b) = (scale(*p >> 16), scale(*p >> 8), scale(*p));
        *p = 0xFF00_0000 | (r << 16) | (g << 8) | b;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_rgbx_fb(w: u32, h: u32, f: impl Fn(u32, u32) -> (u8, u8, u8)) -> Vec<u8> {
        let mut fb = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let (r, g, b) = f(x, y);
                let px = ((r as u32) << 16) | ((g as u32) << 8) | (b as u32);
                let off = ((y * w + x) * 4) as usize;
                fb[off..off + 4].copy_from_slice(&px.to_le_bytes());
            }
        }
        fb
    }

    #[test]
    fn card_dims_adds_shadow_padding() {
        let (iw, ih, cw, ch) = card_dims(1080, 1668, 3, ShadowSpec::CARD_DEFAULT);
        assert_eq!((cw, ch), (360, 556));
        assert_eq!((iw, ih), (412, 606));
        // 整屏快照（铺到边应用）带投影的缩略图：1440 宽面板（缩略图 480×853）也装得进 2 MiB 的槽。
        let (iw, ih, _, _) = card_dims(1440, 2560, 3, ShadowSpec::CARD_DEFAULT);
        assert_eq!((iw, ih), (532, 903));
        assert!(iw as u64 * ih as u64 * 4 <= 2 * 1024 * 1024);
    }

    /// 默认投影很轻（iOS 实测：卡沿处亮度低不到一成，顶上约 13pt、底下约 20pt 内淡尽——换到缩略图上是
    /// 往上 19、往下 29 像素）：留边盖得住它，那两处已经淡尽；贴着卡底沿接近最大不透明度，离开卡沿单调
    /// 淡出。投影偏下 5 像素，所以卡顶上方比卡底下方淡。
    ///
    /// 末尾两条断言话用 ASCII：字面量里新出现的汉字会让开机日志字形子集的重产对拍红
    /// （`tools/gen-bootlog-cjk.py --check`）。
    #[test]
    fn default_shadow_is_light_and_fits_its_padding() {
        let shadow = ShadowSpec::CARD_DEFAULT;
        assert!(shadow.max_alpha < 64, "卡沿处不到两成半的黑：{}", shadow.max_alpha);
        assert!(shadow.pad_x >= shadow.blur && shadow.pad_top as i32 >= shadow.blur as i32 - shadow.offset_y);
        assert!(shadow.pad_bottom as i32 >= shadow.blur as i32 + shadow.offset_y);
        let (iw, ih, cw, ch) = card_dims(120, 180, 3, shadow);
        let fb = make_rgbx_fb(120, 180, |_, _| (200, 210, 220));
        let mut dst = vec![0u32; (iw * ih) as usize];
        assert!(downsample_card(&fb, 120 * 4, (0, 0, 120, 180), cw, ch, 8, shadow, &mut dst));
        let alpha_at = |x: u32, y: u32| (dst[(y * iw + x) as usize] >> 24) as u32;
        let mid_x = iw / 2;
        let max = shadow.max_alpha as u32;
        let up_end = shadow.blur as u32 - shadow.offset_y as u32;
        let down_end = shadow.blur as u32 + shadow.offset_y as u32;
        assert!(alpha_at(mid_x, shadow.pad_top + ch) + 4 >= max, "贴着卡底沿 {}", alpha_at(mid_x, shadow.pad_top + ch));
        assert_eq!(alpha_at(mid_x, shadow.pad_top - up_end), 0, "alpha must be 0 at {up_end} px above the card top");
        assert_eq!(alpha_at(mid_x, shadow.pad_top + ch + down_end), 0, "alpha must be 0 at {down_end} px below the card bottom");
        let (near, mid, far) = (
            alpha_at(mid_x, shadow.pad_top + ch + 2),
            alpha_at(mid_x, shadow.pad_top + ch + 12),
            alpha_at(mid_x, shadow.pad_top + ch + 24),
        );
        // 贴着卡底沿那一行就是不透明度的上限；往上 12 像素淡到不到一半；24 像素处只剩一丝。
        assert!(near <= max && mid > 0 && mid < near / 2 && far < mid, "{near} {mid} {far}");
        // 偏下：卡顶上方第一个像素比卡底下方第一个像素淡。
        assert!(alpha_at(mid_x, shadow.pad_top - 1) < alpha_at(mid_x, shadow.pad_top + ch));
    }

    #[test]
    fn downsample_matches_exact_box_average_reference() {
        // 30x24 source with 3x3 blocks of distinct colors -> 10x8 card with no corners/shadow.
        let fb = make_rgbx_fb(30, 24, |x, y| {
            let bx = (x / 3) as u8;
            let by = (y / 3) as u8;
            (bx * 20 + 10, by * 25 + 5, (bx + by) * 10)
        });
        let mut dst = vec![0u32; 10 * 8];
        assert!(downsample_card(&fb, 30 * 4, (0, 0, 30, 24), 10, 8, 0, ShadowSpec::NONE, &mut dst));
        for cy in 0..8u32 {
            for cx in 0..10u32 {
                let want_r = (cx as u8) * 20 + 10;
                let want_g = (cy as u8) * 25 + 5;
                let want_b = ((cx + cy) as u8) * 10;
                let want = 0xFF00_0000 | ((want_r as u32) << 16) | ((want_g as u32) << 8) | (want_b as u32);
                assert_eq!(dst[(cy * 10 + cx) as usize], want);
            }
        }
    }

    #[test]
    fn rounded_corners_transparent_and_area_matches_circle() {
        // 90x90 uniform white -> 30x30 card, radius 10, no shadow.
        let fb = make_rgbx_fb(90, 90, |_, _| (240, 180, 120));
        let mut dst = vec![0u32; 30 * 30];
        assert!(downsample_card(&fb, 90 * 4, (0, 0, 90, 90), 30, 30, 10, ShadowSpec::NONE, &mut dst));
        // All four outer corners strictly transparent.
        for &(x, y) in &[(0, 0), (29, 0), (0, 29), (29, 29)] {
            assert_eq!(dst[y * 30 + x], 0);
        }
        // Center fully opaque and preserves RGB.
        assert_eq!(dst[15 * 30 + 15], 0xFF_F0_B4_78);
        // Premultiplied invariant: every channel <= alpha.
        let mut total_cov = 0u64;
        for &px in &dst {
            let a = (px >> 24) & 0xFF;
            let r = (px >> 16) & 0xFF;
            let g = (px >> 8) & 0xFF;
            let b = px & 0xFF;
            assert!(r <= a && g <= a && b <= a);
            total_cov += a as u64;
        }
        // Analytical area of 30x30 rect with r=10 corners: 900 - (4 - pi)*100 ~= 814.16 px.
        let area_px = total_cov as f64 / 255.0;
        assert!((806.0..=822.0).contains(&area_px), "area={area_px}");
    }

    #[test]
    fn card_with_shadow_has_transparent_corners_and_soft_bottom_drop() {
        let shadow = ShadowSpec::CARD_DEFAULT;
        let (iw, ih, cw, ch) = card_dims(120, 180, 3, shadow);
        let fb = make_rgbx_fb(120, 180, |_, _| (200, 210, 220));
        let mut dst = vec![0u32; (iw * ih) as usize];
        assert!(downsample_card(&fb, 120 * 4, (0, 0, 120, 180), cw, ch, 8, shadow, &mut dst));
        // All four outer image corners must be strictly 0.
        for &(x, y) in &[(0, 0), (iw - 1, 0), (0, ih - 1), (iw - 1, ih - 1)] {
            assert_eq!(dst[(y * iw + x) as usize], 0);
        }
        // Directly below card bottom center: shadow alpha > 0 and RGB = 0 (premultiplied black).
        let below_y = shadow.pad_top + ch + 2;
        let below_px = dst[(below_y * iw + iw / 2) as usize];
        assert!((below_px >> 24) > 20 && (below_px & 0x00FF_FFFF) == 0);
        // Shadow fades monotonically downward.
        let a_near = (dst[((shadow.pad_top + ch + 1) * iw + iw / 2) as usize] >> 24) as u8;
        let a_far = (dst[((shadow.pad_top + ch + 10) * iw + iw / 2) as usize] >> 24) as u8;
        assert!(a_near > a_far);
    }

    #[test]
    fn crop_offset_excludes_status_and_nav_bands() {
        // 60x60 framebuffer: top 12 rows red, middle 36 rows green, bottom 12 rows blue.
        let fb = make_rgbx_fb(60, 60, |_, y| {
            if y < 12 { (255, 0, 0) } else if y < 48 { (0, 200, 0) } else { (0, 0, 255) }
        });
        let mut dst = vec![0u32; 20 * 12];
        assert!(downsample_card(&fb, 60 * 4, (0, 12, 60, 36), 20, 12, 0, ShadowSpec::NONE, &mut dst));
        assert!(dst.iter().all(|&p| p == 0xFF00_C800));
    }

    #[test]
    fn degenerate_inputs_return_false_without_panic() {
        let fb = vec![0u8; 64];
        let mut dst = vec![0u32; 16];
        assert!(!downsample_card(&fb, 16, (0, 0, 0, 4), 2, 2, 0, ShadowSpec::NONE, &mut dst));
        assert!(!downsample_card(&fb, 16, (0, 0, 4, 4), 0, 2, 0, ShadowSpec::NONE, &mut dst));
        assert!(!downsample_card(&fb, 8, (0, 0, 4, 4), 2, 2, 0, ShadowSpec::NONE, &mut dst));
        assert!(!downsample_card(&fb, 16, (0, 0, 4, 4), 4, 4, 0, ShadowSpec::CARD_DEFAULT, &mut dst));
    }

    #[test]
    fn row_scratch_agrees_with_direct_clamped_filter() {
        for (w, h) in [(1usize, 1usize), (1, 9), (8, 1), (7, 3), (13, 16)] {
            for rad in [1usize, 2, 4, 19] {
                let mut actual: Vec<u32> = (0..w*h).map(|i| (i as u32).wrapping_mul(0x2483_5071)).collect();
                let mut expected = actual.clone();
                for horizontal in [true, false, true, false] {
                    let src = expected.clone();
                    for i in 0..w*h {
                        let (x, y) = (i % w, i / w);
                        let mut color = 0xff00_0000;
                        for shift in [0, 8, 16] {
                            let mut sum = 0u32;
                            for k in 0..=2*rad {
                                let clamp = |c: usize, n| (c+k).saturating_sub(rad).min(n);
                                let j = if horizontal { y*w + clamp(x,w-1) } else { clamp(y,h-1)*w+x };
                                sum += (src[j] >> shift) & 255;
                            }
                            color |= (sum / (2*rad+1) as u32) << shift;
                        }
                        expected[i] = color;
                    }
                }
                assert!(blur_wallpaper_in_place(&mut actual, w as u32, h as u32, rad as u32, u32::MAX, u32::MAX));
                assert_eq!(actual, expected);
            }
        }
        let mut solid = [0xff12_3456; 6];
        assert!(blur_wallpaper_in_place(&mut solid, 3, 2, u32::MAX, 1, 1));
        assert_eq!(solid, [0xff12_3456; 6]);
    }

    #[test]
    fn blur_wallpaper_darkens_and_smooths() {
        // Checkerboard -> blur should average toward midpoint and darken cleanly.
        let (w, h) = (32u32, 32u32);
        let mut src = vec![0u32; (w * h) as usize];
        for y in 0..h {
            for x in 0..w {
                src[(y * w + x) as usize] = if (x + y) % 2 == 0 { 0xFF_FF_FF_FF } else { 0xFF_00_00_00 };
            }
        }
        let mut dst = vec![0u32; (w * h) as usize];
        assert!(blur_wallpaper(&src, w, h, 4, 50, 100, &mut dst));
        // Center pixel of blurred 50/50 checkerboard darkened by 50% ~= 64.
        let c = dst[(16 * w + 16) as usize];
        assert_eq!(c >> 24, 0xFF);
        let r = (c >> 16) & 0xFF;
        assert!((55..=72).contains(&r), "r={r}");
        // Solid input stays uniform darkened.
        let solid = vec![0xFF_C8_64_32u32; 16 * 16];
        let mut out = vec![0u32; 16 * 16];
        assert!(blur_wallpaper(&solid, 16, 16, 3, 50, 100, &mut out));
        assert!(out.iter().all(|&p| p == 0xFF_64_32_19));
        let mut inp = solid.clone();
        assert!(blur_wallpaper_in_place(&mut inp, 16, 16, 3, 50, 100));
        assert_eq!(inp, out);
    }
}
