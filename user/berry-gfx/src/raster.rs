//! soft 光栅执行器（**私有模块**——只经 `queue::Queue::submit` 驱动，
//! 无独立公开面）。像素语义与 berry-fbcon render.rs 共识契约逐位同：
//!
//! - 落盘：u32 小端 `to_le_bytes` 字节拷贝（不赌目标缓冲 4 字节对齐）；
//! - 寻址：`off = y*stride + x*4`（stride = 行字节数，**行尾 padding
//!   结构性不可达**——逐像素路径（线/字形/位图）经 [`put_px`] 单口执法，
//!   矩形族填充按行整段写：可见区 `vis = 图形 ∩ clip ∩ 纹理界` 一次求出，
//!   行内切片 `[y·stride + x·4, +w·4)` 恒在 `need` 内——两种写口同一
//!   LE u32 字节形）；
//! - glyph 位序：MSB = 最左列（`bits & (0x80 >> gx)`，fbcon 对偶）——
//!   段② 起经 `GlyphBits::bit` 推广到任意几何（字形蜂格与图像/
//!   图标位图同一 [`mono_blit`] 共核，一条位法两处消费）；ARGB 面
//!   经 [`argb_blit`]（BYI1 解码产物消费口——A 位 1-bit 透明键，无
//!   blend，铁律不破）；
//! - blit 重叠：**memmove 语义**——逐行 `core::ptr::copy`（行内水平
//!   重叠安全；`copy_from_slice` 自重叠 = UB，P6 A-7/fbcon 滚动同款
//!   立法）+ 行序按重叠方向取安全向（dst 整体在 src 下方时自底向上，
//!   否则自顶向下——垂直重叠安全；两向合并覆盖对角重叠：任一目的行
//!   被写入前，其可能覆盖的未读源行都已读过）。
//!
//! 裁剪纪律：所有写像素裁到 `clip`（= 纹理界 ∩ dirty 区，submit 期
//! 构造）；[put_px] 对纹理界再直检一次、矩形族经 [`visible`] 交一次纹理
//! 界——防御未来调用方传宽松 clip。
//!
//! # alpha 模式的像素口径（带透明度的目标面，[`TextureDesc::alpha`]）
//!
//! 不透明目标面上保留字节恒 0；alpha 目标面上保留字节是透明度 A、缓冲是
//! 预乘的 ARGB/BGRA（各颜色通道 ≤ A）。两类写口：
//!
//! - **不透明写**（整段铺像素、单像素落盘、mono 字形、1 位透明键的 ARGB
//!   位图里被写的像素）：像素值一律经 [`TextureDesc::pack_opaque`] 打包——
//!   alpha 模式下 A 写 255。所有进 [`put_px`]/[`fill_row`]/[`put_cov`] 全覆盖
//!   臂的像素值都已是这个形，写口本身不认 alpha；
//! - **读改写合成**（覆盖率混合 [`blend_row`]/[`put_cov`]/[`fill_mask`] 与
//!   预乘位图 [`premul_blit`] 一族）：RGB 沿用原有算式（目标 RGB 已是预乘
//!   值，直混结果即预乘结果），A 在 alpha 模式下走 [`blend::over_a`]、不透明
//!   模式下写 0——两条路在 alpha 关时逐字节与改造前相同。`fill_mask` 的
//!   文字蒙版在 alpha 模式下也走 [`blend::solid`]（线性光混合在预乘域不可
//!   合成）。
//!
//! 纹理内 [`blit`] 是 4 字节原样拷贝，A 随像素一起搬，两种面都对。
//!
//! # 整层不透明度（回放态 `alpha`——`Queue::submit` 里由 `Cmd::SetAlpha` 维护）
//!
//! [`exec`] 带一个 `alpha`（0..=255），沿各核传下去。255 时每条命令走原来的代码，
//! 逐字节不变；不到 255 时每条落笔命令按「自己的覆盖率 × alpha / 255（四舍五入）」
//! 合成，三类写口各改一处：
//!
//! - **纯色类**（实心与圆角矩形、线、一位透明键的位图、单色位图与 glyph-run 的直写）：
//!   转成按覆盖率 `alpha` 的合成——矩形走现成的半透明臂，逐像素写口换
//!   [`put_pixel`]（不透明度不是 255 时落 [`put_px_a`]）；自带透明度的矩形与它相乘
//!   （[`scale_u8`]）；
//! - **蒙版类**（文字、符号图标、缩放蒙版）：覆盖率在入口乘一次（[`scale_u8`]），
//!   之后与原来同一个混合臂；
//! - **预乘图像类**：采样出的预乘像素四个通道同乘（[`scale_u8`]）再走原来的 SrcOver；
//!   一位透明键的 ARGB 缩放臂里不透明样本的直写换成 [`put_row_a`]。
//! - 纹理内 [`blit`]：源像素按 `alpha` 合到目的（[`blit_alpha`]——逐像素「读一颗写
//!   一颗」，行内方向按重叠方向取安全向，行序同 memmove）。
//!
//! `alpha == 0` 时落笔一律不改目标（矩形与蒙版直接跳过；逐像素臂算出来恒等于原值）。
//! 裁剪与呈现不落笔，与它无关。

use crate::blend;
use crate::cmd::{Cmd, GlyphRun, ImageSrc, Mask, MaskBlend, Rect};
use crate::color::{TextureDesc, TextureFormat};
use crate::font::GlyphBits;

/// 圆角半径帽：单命令半径钳此帽。OH phone @3x 档最大消费面（卡片 24px/
/// 全圆角钮 ~72px）远在帽内；超帽敌意值折小半径收口不炸。帽同时钉死弧位
/// 算术的量级（Q16 的 `r·2¹⁶ ≤ 2²⁴`，见 [`fill_rounded`]）。名字沿用波 2
/// 横向原语③当时的「行 LUT 帽」——行 LUT 已被解析弧位取代，帽本身不变。
const RADIUS_LUT_MAX: u32 = 255;

/// 命令分派（回放入口——`Queue::submit` 逐命令驱动）。`alpha` 是回放环的整层
/// 不透明度（模块头）：255 时每条命令与不带它时逐字节相同。
pub(crate) fn exec(target: &mut [u8], desc: &TextureDesc, cmd: &Cmd, clip: &Rect, alpha: u8) {
    match cmd {
        Cmd::FillRect { rect, paint } => {
            if alpha == 255 {
                let px = desc.pack_opaque(paint.color.r, paint.color.g, paint.color.b);
                fill_rect(target, desc, rect, px, clip);
            } else {
                fill_rect_a(target, desc, rect, [paint.color.r, paint.color.g, paint.color.b], alpha, clip);
            }
        }
        // G4 刀 2：垂直渐变——每行 sample 一色后走 FillRect 的行核（不逐像素）。
        // 裁剪：vis = rect ∩ clip ∩ 纹理界；t 相对 rect.y 算（clip 掉的行不影响色位）。
        Cmd::FillRectBlend { rect, paint, mode } => {
            let rgb = [paint.color.r, paint.color.g, paint.color.b];
            if let Some(vis) = visible(desc, rect, clip) {
                fill_vis_blend(target, desc, &vis, rgb, *mode, alpha);
            }
        }
        Cmd::FillRectGradientV { rect, grad } => {
            if grad.n == 0 || rect.w <= 0 || rect.h <= 0 {
                return;
            }
            let Some(vis) = visible(desc, rect, clip) else { return };
            let h = rect.h as u32;
            let stride = desc.stride();
            let row_bytes = vis.w as usize * 4;
            let mut y = vis.y;
            while y < vis.y.saturating_add(vis.h) {
                let t = (((y - rect.y) as u32 * 255) / h) as u8;
                let c = grad.sample(t);
                let base = y as usize * stride + vis.x as usize * 4;
                if alpha == 255 {
                    let px = desc.pack_opaque(c.r, c.g, c.b);
                    fill_row(&mut target[base..base + row_bytes], px);
                } else {
                    let (fmt, rgb) = (desc.format(), [c.r, c.g, c.b]);
                    blend_row_alpha(&mut target[base..base + row_bytes], fmt, rgb, alpha);
                }
                y += 1;
            }
        }
        Cmd::FillRectRounded { rect, radius, paint } => {
            if alpha == 255 {
                let px = desc.pack_opaque(paint.color.r, paint.color.g, paint.color.b);
                fill_rect_rounded(target, desc, rect, *radius, px, clip);
            } else {
                fill_rect_rounded_a(
                    target,
                    desc,
                    rect,
                    *radius,
                    [paint.color.r, paint.color.g, paint.color.b],
                    alpha,
                    clip,
                );
            }
        }
        // 自带透明度的两条：与整层不透明度相乘（四舍五入）。
        Cmd::FillRectA { rect, color, alpha: own } => fill_rect_a(
            target,
            desc,
            rect,
            [color.r, color.g, color.b],
            scale_u8(*own, alpha),
            clip,
        ),
        Cmd::FillRectRoundedA { rect, radius, color, alpha: own } => fill_rect_rounded_a(
            target,
            desc,
            rect,
            *radius,
            [color.r, color.g, color.b],
            scale_u8(*own, alpha),
            clip,
        ),
        // G4 刀 1：卡片阴影。surface 原语用 usize 坐标 + Option<(x,y,w,h)> 裁剪——
        // Rect 的负坐标/负尺寸 saturating 到 None（空域），clip 为空时整条跳过。
        Cmd::DrawShadow { rect, radius } => {
            let to_usize = |v: i32| usize::try_from(v).ok();
            let geom = match (to_usize(rect.x), to_usize(rect.y), to_usize(rect.w), to_usize(rect.h)) {
                (Some(x), Some(y), Some(w), Some(h)) => Some((x, y, w, h)),
                _ => None,
            };
            let clip_u = match (to_usize(clip.x), to_usize(clip.y), to_usize(clip.w), to_usize(clip.h)) {
                (Some(x), Some(y), Some(w), Some(h)) => Some((x, y, w, h)),
                _ => None, // 负 clip 域 = 空；surface 层 None 是"不裁"——所以这里要先短路
            };
            if let Some((x, y, w, h)) = geom {
                if clip.w <= 0 || clip.h <= 0 {
                    return;
                }
                crate::surface::draw_shadow_xrgb_clipped(
                    target, desc.stride(), x, y, w, h, *radius as usize, clip_u, alpha,
                );
            }
        }
        Cmd::FillMask { mask, x, y, color, blend } => fill_mask(
            target,
            desc,
            mask,
            *x,
            *y,
            [color.r, color.g, color.b],
            *blend,
            clip,
            alpha,
        ),
        Cmd::FillMaskScaled { mask, x, y, dw, dh, color, blend } => fill_mask_scaled(
            target,
            desc,
            mask,
            *x,
            *y,
            *dw,
            *dh,
            [color.r, color.g, color.b],
            *blend,
            clip,
            alpha,
        ),
        // 一批带落点的蒙版：逐条走同一条蒙版着色核——与逐条各录一条
        // `FillMask` 逐像素等价（同序合成）。记录越出字节缓冲与零尺寸在
        // submit 期先验过，这里的跳过是防御。
        Cmd::FillMasks { masks, bytes, color, blend } => {
            let rgb = [color.r, color.g, color.b];
            for m in masks.iter() {
                let start = usize::try_from(m.off).unwrap_or(usize::MAX);
                let Some(end) = start.checked_add(m.len()) else { continue };
                let Some(rows) = bytes.get(start..end) else { continue };
                fill_mask(
                    target,
                    desc,
                    &Mask { w: u32::from(m.w), h: u32::from(m.h), rows },
                    m.x,
                    m.y,
                    rgb,
                    *blend,
                    clip,
                    alpha,
                );
            }
        }
        Cmd::PushClip { .. } | Cmd::PopClip | Cmd::SetAlpha { .. } | Cmd::PushLayer { .. } | Cmd::PopLayer => {
            // 裁剪栈与整层不透明度的语义都在 `Queue::submit` 回放环（环上维护、
            // 逐命令把收窄后的 clip 与当前的 alpha 传入本 exec）——raster 面无栈无态，no-op。
        }
        Cmd::DrawLine { x0, y0, x1, y1, paint } => {
            let px = desc.pack_opaque(paint.color.r, paint.color.g, paint.color.b);
            line(target, desc, *x0, *y0, *x1, *y1, px, clip, alpha);
        }
        Cmd::Blit { src, dst_x, dst_y } => blit(target, desc, src, *dst_x, *dst_y, clip, alpha),
        Cmd::DrawGlyphRun { run } => glyph_run(target, desc, run, clip, alpha),
        Cmd::DrawImage { src, x, y, fg, bg } => {
            draw_image(target, desc, src, *x, *y, *fg, *bg, clip, alpha)
        }
        Cmd::Present { .. } => {
            // soft：整帧已直写，无可「翻」——flip 语义留真后端（双缓冲/
            // virtio-gpu）。此处显式 no-op 而非拒面：Present 是合法命令。
        }
    }
}

/// 8 位量按整层不透明度缩放（四舍五入）；`alpha` 是 255 时原样返回。命令自带的透明度、
/// 蒙版的覆盖率与预乘像素的四个通道都用它（与 [`fill_rounded`] 里「两次混」的算式相同）。
#[inline(always)]
pub(crate) fn scale_u8(v: u8, alpha: u8) -> u8 {
    if alpha == 255 {
        v
    } else {
        blend::div255(v as u32 * alpha as u32) as u8
    }
}

/// 单像素落盘（逐像素路径——线/字形/位图——的统一写口；矩形族走
/// [`fill_vis`] 整段写）：stride 寻址 + u32 小端字节拷贝 + 双重界检。
///
/// 界内证明（直索引无 panic 的依据）：x∈[0,w)、y∈[0,h) 时
/// `off+4 ≤ (h-1)*stride + w*4 = need ≤ target.len()`（desc 构造期 +
/// submit 入口 `check_buf` 双执法钉死）——乘加无需逐写点再 checked
/// （先验界内再算，模块级纪律）。
#[inline]
fn put_px(target: &mut [u8], desc: &TextureDesc, clip: &Rect, x: i32, y: i32, px: u32) {
    // 第一重：clip 界（dirty 区外 = 别人的画面）。
    if x < clip.x
        || y < clip.y
        || x >= clip.x.saturating_add(clip.w)
        || y >= clip.y.saturating_add(clip.h)
    {
        return;
    }
    // 第二重：纹理界（防御面——clip ⊆ 纹理界由构造保证，此检防未来
    // 调用方漂移；负坐标在此一并挡下）。
    let (xu, yu) = match (usize::try_from(x), usize::try_from(y)) {
        (Ok(a), Ok(b)) => (a, b),
        _ => return,
    };
    if xu >= desc.w() || yu >= desc.h() {
        return;
    }
    debug_assert!(!desc.alpha() || (px >> 24) == 0xFF, "alpha target opaque put_px expects A=255");
    let off = yu * desc.stride() + xu * 4;
    target[off..off + 4].copy_from_slice(&px.to_le_bytes());
}

/// 单像素按整层不透明度合成（[`put_px`] 的不到 255 臂——只在 `alpha` 不是 255 时
/// 走到这里）：界检与 [`put_px`] 同两重；界内改走 [`put_cov`]，覆盖率就是不透明度
/// （alpha 目标面上保留字节一并走 [`blend::over_a`]）。
#[inline]
fn put_px_a(
    target: &mut [u8],
    desc: &TextureDesc,
    clip: &Rect,
    x: i32,
    y: i32,
    px: u32,
    rgb: [u8; 3],
    alpha: u8,
) {
    debug_assert_ne!(alpha, 255, "put_px_a is the non-opaque arm");
    if alpha == 0 {
        return; // 整层全透明：不写（目标原样，连不透明目标面的保留字节也不碰）
    }
    if x < clip.x
        || y < clip.y
        || x >= clip.x.saturating_add(clip.w)
        || y >= clip.y.saturating_add(clip.h)
    {
        return;
    }
    let (Ok(xu), Ok(yu)) = (usize::try_from(x), usize::try_from(y)) else { return };
    if xu >= desc.w() || yu >= desc.h() {
        return;
    }
    put_cov(target, desc, x, y, px, rgb, alpha);
}

/// 逐像素写口按整层不透明度分派：255 走 [`put_px`]（直写，与此前逐字节相同），
/// 否则走 [`put_px_a`]（合成）。`px` 是按目标格式打包的不透明像素。
#[inline]
fn put_pixel(target: &mut [u8], desc: &TextureDesc, clip: &Rect, x: i32, y: i32, px: u32, alpha: u8) {
    if alpha == 255 {
        put_px(target, desc, clip, x, y, px);
    } else {
        put_px_a(target, desc, clip, x, y, px, unpack_rgb(desc.format(), px), alpha);
    }
}

/// 可见区 = `rect ∩ clip ∩ 纹理界`（空交叠 = `None`）。clip ⊆ 纹理界由 submit
/// 构造保证，第三重交叠是对「未来调用方传宽松 clip」的防御——此前这道防御
/// 住在 [`put_px`] 的逐像素直检里；整段写没有逐像素口，改在这里一次做完
/// （合法 clip 下只是几次比较）。
fn visible(desc: &TextureDesc, rect: &Rect, clip: &Rect) -> Option<Rect> {
    let frame = Rect::new(0, 0, desc.w() as i32, desc.h() as i32);
    rect.intersect(clip)?.intersect(&frame)
}

/// 一行的一段 `row`（长度为 4 的倍数、非空）铺满像素 `px`：先落一颗，再
/// 倍增拷贝（4→8→16… 字节，`split_at_mut` 保证两段不重叠），尾段一次补齐
/// ——O(log n) 次 memcpy，无逐像素分支。设计规格（.agents/plans/ui-sdk/
/// design.md 二·3）写的 `slice::fill(px_u32)` 要 `&mut [u32]` 视图、赌 4
/// 字节对齐；本模块不赌对齐（头注），用字节拷贝得到同一份整段向量化写。
fn fill_row(row: &mut [u8], px: u32) {
    let n = row.len();
    row[..4].copy_from_slice(&px.to_le_bytes());
    let mut filled = 4usize;
    while filled * 2 <= n {
        let (head, tail) = row.split_at_mut(filled);
        tail[..filled].copy_from_slice(head);
        filled *= 2;
    }
    if filled < n {
        let (head, tail) = row.split_at_mut(filled);
        tail.copy_from_slice(&head[..n - filled]);
    }
}

/// 可见矩形 `vis`（[`visible`] 的产物：非空、⊆ clip ∩ 纹理界）铺 `px`：
/// `alpha == 255` 逐行 [`fill_row`] 整段写；否则逐像素读改写（源色由 `px`
/// 按格式拆出，经 [`blend_row`]）。两条路各自一个行循环。逐像素的读写口
/// 必须 `#[inline(always)]`：只给 `#[inline]` 提示时它们在本函数的独立副本
/// 里不内联，每像素 4 次调用让半透明矩形比旧 `fill_rect_a` 慢三分之一
/// （host 耗时台实测；新旧指令流逐条相同，差在调用开销）。行基址
/// `y·stride + x·4`、行长 `w·4`：vis ⊆ 纹理界 ⇒
/// `基址 + 行长 ≤ (h−1)·stride + w·4 = need ≤ target.len()`（submit 入口
/// `check_buf` 执法）——切片索引恒界内。
fn fill_vis(target: &mut [u8], desc: &TextureDesc, vis: &Rect, px: u32, alpha: u8) {
    let (stride, row_bytes) = (desc.stride(), vis.w as usize * 4);
    let y_end = vis.y.saturating_add(vis.h);
    if alpha == 255 {
        let mut y = vis.y;
        while y < y_end {
            let base = y as usize * stride + vis.x as usize * 4;
            fill_row(&mut target[base..base + row_bytes], px);
            y += 1;
        }
    } else if desc.alpha() {
        let (fmt, rgb) = (desc.format(), unpack_rgb(desc.format(), px));
        let mut y = vis.y;
        while y < y_end {
            let base = y as usize * stride + vis.x as usize * 4;
            blend_row_alpha(&mut target[base..base + row_bytes], fmt, rgb, alpha);
            y += 1;
        }
    } else {
        let (fmt, rgb) = (desc.format(), unpack_rgb(desc.format(), px));
        let mut y = vis.y;
        while y < y_end {
            let base = y as usize * stride + vis.x as usize * 4;
            blend_row(&mut target[base..base + row_bytes], fmt, rgb, alpha);
            y += 1;
        }
    }
}

/// 矩形填充：rect ∩ clip ∩ 纹理界后逐行整段写（空交叠 = no-op；零宽/高、
/// 负宽/高在此自然短路）。此前是逐像素 [`put_px`]——每像素两重界检加一次
/// 4 字节拷贝；像素语义逐字节不变（同一 pack 值、同 LE 落盘）。
pub(crate) fn fill_rect(target: &mut [u8], desc: &TextureDesc, rect: &Rect, px: u32, clip: &Rect) {
    if let Some(vis) = visible(desc, rect, clip) {
        fill_vis(target, desc, &vis, px, 255);
    }
}

/// 透明底清屏：把 `clip ∩ 纹理界` 逐行铺全零（0x0000_0000，alpha 目标面即
/// 全透明 `(0, 0, 0, 0)`）。仍守脏区与行尾 padding 铁律。
pub(crate) fn clear_transparent(target: &mut [u8], desc: &TextureDesc, clip: &Rect) {
    if let Some(vis) = visible(desc, clip, clip) {
        fill_vis(target, desc, &vis, 0, 255);
    }
}

/// 圆角矩形填充（不透明）：[`fill_rounded`] 共核的 `alpha = 255` 臂——几何、
/// 抗锯齿与 [`fill_rect_rounded_a`] 同一条；全内像素整段写，弧切到的像素
/// 按覆盖率与目标混色。半径 0 即 [`fill_rect`]。
pub(crate) fn fill_rect_rounded(
    target: &mut [u8],
    desc: &TextureDesc,
    rect: &Rect,
    radius: u32,
    px: u32,
    clip: &Rect,
) {
    fill_rounded(target, desc, rect, radius, px, 255, clip);
}

/// 整数 Bresenham 线（全八分位、零浮点）。i64 中转防端点差值溢出
/// （i32::MIN→MAX 差 2^32）。
///
/// **巨跨度防线（审查 R2-F1）**：先反解「主轴落带步窗」再进循环。
/// 本变体的不变量：主轴（|Δ| 大者）每步必进 1、两轴坐标单调——落在
/// clip 带内的步数区间 [k_lo, k_hi] 可对主轴坐标 `c(k) = c0 + s·k`
/// 直接解不等式；窗外前导/尾随步不迭代。k_lo 处状态（x/y/err）经
/// **闭式重构**：次轴步进数 `b = ⌊(2k·mino + dom)/(2·dom)⌋`（半上
/// 取整 DDA 折算，dom/mino = 主/次轴全程差），err 经残差式
/// `resid = k·mino − b·dom ∈ [−dom/2, dom/2)` 重构（直接展开
/// `e + k·dy + b·dx` 的巨项相消——k·mino 可达 2^64，i128 中转）。
/// 等价性（落点与逐步推进逐像素同）由 host 测试 `lines.rs` 以 2401
/// 段网格端点对拍执法。**迭代上界 = 带宽 + 2**：敌意巨端点
/// （i32::MIN→MAX）与本帧带内的短段同阶完成。
fn line(
    target: &mut [u8],
    desc: &TextureDesc,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    px: u32,
    clip: &Rect,
    alpha: u8,
) {
    let (x, y) = (x0 as i64, y0 as i64);
    let (x1, y1) = (x1 as i64, y1 as i64);
    let dx = (x1 - x).abs(); // dom 候选（≥ 0）
    let dy = -(y1 - y).abs(); // ≤ 0（本变体约定）
    let (sx, sy) = (if x < x1 { 1 } else { -1 }, if y < y1 { 1 } else { -1 });
    let total = dx.max(-dy); // 总步数 = 主轴全程（单点 = 0）
    if total == 0 {
        put_pixel(target, desc, clip, x0, y0, px, alpha); // 单点：无窗可解
        return;
    }
    // —— 主轴落带步窗：clip ⊆ 纹理界（submit 构造），投影值域 [0,2^31)
    //    恒 i64 直算；c0 ± band ≤ 2^31 + 2^32 < 2^63 减法安全 ——
    let shallow = dx >= -dy;
    let (c0, s, band_lo, band_hi) = if shallow {
        (x, sx, clip.x as i64, clip.x as i64 + clip.w as i64 - 1)
    } else {
        (y, sy, clip.y as i64, clip.y as i64 + clip.h as i64 - 1)
    };
    let k_lo = if s > 0 { (band_lo - c0).max(0) } else { (c0 - band_hi).max(0) };
    let k_hi = if s > 0 { (band_hi - c0).min(total) } else { (c0 - band_lo).min(total) };
    if k_lo > k_hi {
        return; // 主轴投影与带不相交 → 整线零落带像素（窗外步全被裁）
    }
    // —— 闭式状态重构 @k_lo：dom > 0 两分支皆成立（total > 0 时主轴
    //    差恒正——shallow 分支 dx=0 ⟹ E=0 ⟹ total=0 已被单点挡下）——
    let (dom, mino) = if shallow { (dx, -dy) } else { (-dy, dx) };
    let kk = k_lo as i128;
    let b = ((2 * kk * mino as i128 + dom as i128) / (2 * dom as i128)) as i64;
    let resid = kk * mino as i128 - b as i128 * dom as i128; // 恒小值（|resid| < dom/2 + dom）
    let (mut cx, mut cy, mut err) = if shallow {
        // err_top(k) = (D−E) − (kE − bD)
        (x + sx * k_lo, y + sy * b, (dom - mino) as i64 - resid as i64)
    } else {
        // err_top(k) = (D−E') + (kD − bE')（次轴项走 dx，符号面镜像）
        (x + sx * b, y + sy * k_lo, (mino - dom) as i64 + resid as i64)
    };
    let mut k = k_lo;
    loop {
        // 轨迹坐标单调夹在两端点（均 i32）之间——try_from 纯防御。
        if let (Ok(xi), Ok(yi)) = (i32::try_from(cx), i32::try_from(cy)) {
            put_pixel(target, desc, clip, xi, yi, px, alpha);
        }
        if (cx == x1 && cy == y1) || k >= k_hi {
            break; // 到端点 或 出带（带内最后一步已画）
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            cx += sx;
        }
        if e2 <= dx {
            err += dx;
            cy += sy;
        }
        k += 1;
    }
}

/// 纹理内区域拷贝（memmove 语义——见模块头行序论证）。src 整区在
/// 纹理界内由 submit 预检（`BlitSrcOutOfBounds` loud）；dst 越界部分
/// 裁剪（可见区 = dst ∩ clip，源区按平移量反解）。
fn blit(
    target: &mut [u8],
    desc: &TextureDesc,
    src: &Rect,
    dst_x: i32,
    dst_y: i32,
    clip: &Rect,
    alpha: u8,
) {
    if src.w == 0 || src.h == 0 {
        return; // 零尺寸 = 合法空操作
    }
    if alpha != 255 {
        blit_alpha(target, desc, src, dst_x, dst_y, clip, alpha);
        return;
    }
    let dst = Rect::new(dst_x, dst_y, src.w, src.h);
    let Some(vis) = dst.intersect(clip) else { return };
    let n = vis.h; // 目的可见行数
    let stride = desc.stride();
    let base = target.as_mut_ptr();
    for i in 0..n {
        // 行序安全向：dst 整体在 src 下方（dst_y > src.y）时自底向上，
        // 否则自顶向下（重叠双向都安全；不重叠时两序等价）。
        let ri = if dst_y > src.y { n - 1 - i } else { i };
        let dy = vis.y.saturating_add(ri); // 目的行（vis ⊆ 纹理界）
        // 源行/源列 = 目的坐标减平移量（i64 中转——dst 偏移可负巨，
        // dy-dst_y 差值可越 i32 域；结果恒落 [src.y, src.y+src.h) ⊆ 帧）。
        let sy = (dy as i64 - dst_y as i64) + src.y as i64;
        let sx0 = (vis.x as i64 - dst_x as i64) + src.x as i64;
        let (sy, sx0) = match (i32::try_from(sy), i32::try_from(sx0)) {
            (Ok(a), Ok(b)) => (a, b),
            _ => return, // 纯防御：几何上不可达（见上注）
        };
        let src_off = sy as usize * stride + sx0 as usize * 4;
        let dst_off = dy as usize * stride + vis.x as usize * 4;
        // unsafe 论证（fbcon scroll_up 同款）：
        // - 界内：sy/sx0 由 src ⊆ 纹理界预检 + vis ⊆ 帧导出，
        //   max(off)+len ≤ need ≤ target.len()；
        // - `core::ptr::copy` = memmove 语义，行内水平重叠合法；
        // - u8 拷贝，无对齐要求；行序安全向覆盖垂直/对角重叠。
        unsafe {
            core::ptr::copy(base.add(src_off), base.add(dst_off), vis.w as usize * 4);
        }
    }
}

/// 纹理里的一颗像素 `sp` 按整层不透明度 `alpha` 合到 `buf[off..]`（只在不透明度不是 255 时
/// 调用；0 不写）。源像素不透明（不透明目标面上恒如此）时走「纯色按覆盖率 `alpha` 合成」
/// ——与逐像素臂 [`put_cov`] 同一个算式、一次取整；alpha 目标面上源像素自带透明度时，四个
/// 通道同乘 `alpha` 后走 SrcOver（[`blend::premul`]，保留字节走 [`blend::over_a`]）。
#[inline(always)]
fn put_tex_a(desc: &TextureDesc, buf: &mut [u8], off: usize, sp: u32, alpha: u8) {
    debug_assert_ne!(alpha, 255, "put_tex_a is the non-opaque arm");
    if alpha == 0 {
        return;
    }
    let fmt = desc.format();
    let d = read_px(buf, off);
    let d_rgb = unpack_rgb(fmt, d);
    if !desc.alpha() || (sp >> 24) == 0xFF {
        let out = blend::solid(d_rgb, unpack_rgb(fmt, sp), alpha);
        if desc.alpha() {
            let out_a = blend::over_a((d >> 24) as u8, alpha);
            write_px(buf, off, pack_rgba(fmt, out, out_a));
        } else {
            write_px(buf, off, pack_rgb(fmt, out));
        }
        return;
    }
    let a = scale_u8((sp >> 24) as u8, alpha);
    if a != 0 {
        // 源像素是按目标格式打包的：三个颜色通道跟着格式拆（Bgrx 目标面上 >>16 是蓝不是红）。
        let s_rgb = unpack_rgb(fmt, sp);
        let s = [
            scale_u8(s_rgb[0], alpha),
            scale_u8(s_rgb[1], alpha),
            scale_u8(s_rgb[2], alpha),
        ];
        let out = blend::premul(d_rgb, s, a);
        let out_a = blend::over_a((d >> 24) as u8, a);
        write_px(buf, off, pack_rgba(fmt, out, out_a));
    }
}

/// 纹理内区域拷贝的整层不透明度臂（[`blit`] 在 `alpha` 不是 255 时转来）：源像素
/// 按整层不透明度合到目的（[`put_tex_a`]：源像素不透明时是纯色按覆盖率合成；alpha 目标面
/// 上自带透明度的源像素四个通道一并缩放——纹理里的像素本来就是预乘形）。
///
/// 重叠安全性：不再是整行 `ptr::copy`，而是逐像素「读一颗源、写一颗目的」。行序同
/// [`blit`]（目的在源下方时自底向上，否则自顶向下——每个目的行读的源行，在这个目的行
/// 处理完之前还没被写过）；行内方向按平移量取安全向：目的在源右侧时自右向左，否则
/// 自左向右——同一行里源列 `c` 被写的时刻总在它被读之后（读它的那一颗目的像素与它
/// 同在偏移方向的前端）。行序与行内方向两个条件同时成立，对角重叠也安全。
fn blit_alpha(
    target: &mut [u8],
    desc: &TextureDesc,
    src: &Rect,
    dst_x: i32,
    dst_y: i32,
    clip: &Rect,
    alpha: u8,
) {
    let dst = Rect::new(dst_x, dst_y, src.w, src.h);
    let Some(vis) = dst.intersect(clip) else { return };
    let n = vis.h; // 目的可见行数
    let stride = desc.stride();
    let (x_lo, x_hi) = (vis.x, vis.x.saturating_add(vis.w));
    for i in 0..n {
        let ri = if dst_y > src.y { n - 1 - i } else { i };
        let dy = vis.y.saturating_add(ri);
        let sy = (dy as i64 - dst_y as i64) + src.y as i64;
        let Ok(sy) = i32::try_from(sy) else { return };
        // 行内方向：目的在源右侧（dst_x > src.x）时自右向左，否则自左向右。
        let (mut x, step) = if dst_x > src.x { (x_hi - 1, -1) } else { (x_lo, 1) };
        while x >= x_lo && x < x_hi {
            let sx = (x as i64 - dst_x as i64) + src.x as i64;
            let Ok(sx) = i32::try_from(sx) else { return };
            // sy ∈ [src.y, src.y + src.h)、sx ∈ [src.x, src.x + src.w)（vis ⊆ dst 平移
            // 反解）；src 整区在纹理界内由 submit 预检——两处下标恒界内。
            let src_off = sy as usize * stride + sx as usize * 4;
            let dst_off = dy as usize * stride + x as usize * 4;
            let sp = read_px(target, src_off);
            put_tex_a(desc, target, dst_off, sp, alpha);
            x += step;
        }
    }
}

/// 单色位图 blit 共核（段②：字形蜂格与任意几何图像同一位法、同一
/// 执行路）：位图画到 `(dx,dy)`——着墨位 fg、零位 bg（`None` = 透明
/// 不写，区外画面穿透）。位序 MSB = 最左列（`GlyphBits::bit` 单口执法
/// ——fbcon 对偶契约的任意几何推广）。
///
/// 有界性（敌意几何防线）：迭代以 `dst ∩ clip` 可见窗为界（clip ⊆
/// 纹理界 ⇒ 窗 ≤ 纹理面——巨位图成本 = 可见面，不是位图面）；巨
/// w/h 夹到 i32::MAX（域外部分结构性不可见，夹掉零语义损失）；源
/// 行/列经 `bit()` 防御采样（短行/越界恒 false，绝不 panic）。
fn mono_blit(
    target: &mut [u8],
    desc: &TextureDesc,
    bits: &GlyphBits<'_>,
    dx: i32,
    dy: i32,
    fg_px: u32,
    bg_px: Option<u32>,
    clip: &Rect,
    alpha: u8,
) {
    // 巨几何夹取：usize 域外的宽/高只可能画在纹理外（纹理 ≤ i32 域）。
    let dw = i32::try_from(bits.w).unwrap_or(i32::MAX);
    let dh = i32::try_from(bits.h).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw, dh).intersect(clip) else {
        return; // 零尺寸/全出界 = no-op
    };
    let (y_end, x_end) = (vis.y.saturating_add(vis.h), vis.x.saturating_add(vis.w));
    let mut y = vis.y;
    while y < y_end {
        // vis ⊆ dst ⇒ 源行 ∈ [0,dh)；usize 直转安全（减法非负——
        // intersect 的 max(dx,·) 下界保证）。
        let sy = (y - dy) as usize;
        let mut x = vis.x;
        while x < x_end {
            let on = bits.bit((x - dx) as usize, sy);
            let px = match (on, bg_px) {
                (true, _) => fg_px,
                (false, Some(b)) => b,
                (false, None) => {
                    x += 1;
                    continue; // 透明底：零位不写
                }
            };
            put_pixel(target, desc, clip, x, y, px, alpha);
            x += 1;
        }
        y += 1;
    }
}

/// glyph-run：逐字形经图集位图走 [`mono_blit`] 共核。几何随图集档位
/// （8×16 / 16×32 / 24×48——`font` 三档）；位序/小端/pack 逐位复刻
/// fbcon `put_char`（共识契约，1x 档的等价性由 caps_misc/consensus
/// 组逐字节对拍钉死）。缺字形 → 空格语义：`bg=Some` 铺整蜂格、
/// `bg=None` no-op——与「全零位图」逐像素等价（免为任意档几何备静态
/// 空表），fbcon 同形。
fn glyph_run(target: &mut [u8], desc: &TextureDesc, run: &GlyphRun, clip: &Rect, alpha: u8) {
    let fg_px = desc.pack_opaque(run.fg.r, run.fg.g, run.fg.b);
    let bg_px = run.bg.map(|c| desc.pack_opaque(c.r, c.g, c.b));
    for p in run.glyphs {
        match run.atlas.glyph(p.ch) {
            Some(bits) => mono_blit(target, desc, &bits, p.x, p.y, fg_px, bg_px, clip, alpha),
            None => {
                let bg = match bg_px {
                    Some(b) => b,
                    None => continue, // 透明底：空格 = 什么也不画
                };
                // 巨几何夹取同 mono_blit（防御敌意图集实现）。
                let cw = i32::try_from(run.atlas.cell_w()).unwrap_or(i32::MAX);
                let ch = i32::try_from(run.atlas.cell_h()).unwrap_or(i32::MAX);
                if alpha == 255 {
                    fill_rect(target, desc, &Rect::new(p.x, p.y, cw, ch), bg, clip);
                } else {
                    fill_rect_a(target, desc, &Rect::new(p.x, p.y, cw, ch), unpack_rgb(desc.format(), bg), alpha, clip);
                }
            }
        }
    }
}

/// DrawImage 执行臂（段②）：按 `ImageSrc` 变体分派——mono 面
/// （`Bits` 直接位图 / `Icon` 图标槽位——缺图标 = 整命令 no-op，稀疏
/// 表合法形态）走 [`mono_blit`] 共核；ARGB 面走 [`argb_blit`]
/// （`fg/bg` 对该面不适用，忽略）。
fn draw_image(
    target: &mut [u8],
    desc: &TextureDesc,
    src: &ImageSrc<'_>,
    x: i32,
    y: i32,
    fg: crate::cmd::Color,
    bg: Option<crate::cmd::Color>,
    clip: &Rect,
    alpha: u8,
) {
    match src {
        ImageSrc::Bits(b) => {
            let fg_px = desc.pack_opaque(fg.r, fg.g, fg.b);
            let bg_px = bg.map(|c| desc.pack_opaque(c.r, c.g, c.b));
            mono_blit(target, desc, b, x, y, fg_px, bg_px, clip, alpha);
        }
        ImageSrc::Icon { atlas, id } => match atlas.icon(*id) {
            Some(b) => {
                let fg_px = desc.pack_opaque(fg.r, fg.g, fg.b);
                let bg_px = bg.map(|c| desc.pack_opaque(c.r, c.g, c.b));
                mono_blit(target, desc, &b, x, y, fg_px, bg_px, clip, alpha);
            }
            None => {} // 缺图标 no-op（icon.rs 头注语义）
        },
        ImageSrc::Argb { w, h, px } => argb_blit(target, desc, *w, *h, px, x, y, clip, alpha),
        ImageSrc::ScaledArgb { sw, sh, dw, dh, px } => {
            scaled_argb_blit(target, desc, *sw, *sh, *dw, *dh, px, x, y, clip, alpha)
        }
        ImageSrc::SmoothArgb { sw, sh, dw, dh, px } => {
            smooth_argb_blit(target, desc, *sw, *sh, *dw, *dh, px, x, y, clip, alpha)
        }
        ImageSrc::PremulArgb { w, h, px } => premul_blit(target, desc, *w, *h, px, x, y, clip, alpha),
        ImageSrc::PremulScaledArgb { sw, sh, dw, dh, px } => {
            premul_scaled_blit(target, desc, *sw, *sh, *dw, *dh, px, x, y, clip, alpha)
        }
        ImageSrc::RectArgb { sw, sh, sx, sy, cw, ch, dw, dh, premul, px } => rect_argb_blit(
            target, desc, *sw, *sh, *sx, *sy, *cw, *ch, *dw, *dh, *premul, px, x, y, clip, alpha,
        ),
    }
}

/// ARGB 彩色位图 blit（段②：`icon::decode` 产物的绘制消费口）：
/// `px` = `0xAARRGGBB` row-major 画到 `(dx,dy)`。
///
/// **A 位 = 1-bit 透明键**：`A==0` 跳过不写（区外画面穿透——图标
/// 圆角/异形轮廓的透明底）；`A!=0` 一律不透明覆盖 RGB（`(px>>16)&0xFF`
/// 等三通道 `pack` 经 [`put_px`] 单口落盘）。**这不是 blend**：无
/// `src*a+dst*(1-a)` 混合——半透明是留位的真 blend 语义，v1 铁律
/// 不破；与 mono 面 `bg=None` 零位不写同族（1-bit 透明先例）。
///
/// 有界性/防御（与 [`mono_blit`] 同纪律）：迭代以 `dst ∩ clip` 可见窗
/// 为界（巨位图成本 = 可见面）；巨 w/h 夹到 i32::MAX（usize 域外结构
/// 性不可见）；源像素经 `px.get()` 防御采样（submit 恰长门是第一道，
/// 手搓旁路的短切片在此恒 `None` = 透明，绝不 panic）。
fn argb_blit(
    target: &mut [u8],
    desc: &TextureDesc,
    w: u32,
    h: u32,
    px: &[u32],
    dx: i32,
    dy: i32,
    clip: &Rect,
    alpha: u8,
) {
    // 巨几何夹取：usize 域外的宽/高只可能画在纹理外（纹理 ≤ i32 域）。
    let dw = i32::try_from(w).unwrap_or(i32::MAX);
    let dh = i32::try_from(h).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw, dh).intersect(clip) else {
        return; // 零尺寸/全出界 = no-op
    };
    let (y_end, x_end) = (vis.y.saturating_add(vis.h), vis.x.saturating_add(vis.w));
    // Fast path for the common opaque frame + opaque source (wallpaper cache / opaque
    // icon sheets): vis was already intersected with the texture bound, source pixels are
    // ARGB 0xAARRGGBB and Rgbx target stores 0x00RRGGBB little-endian, so each visible
    // pixel is one masked u32 store without per-pixel clip checks or channel repacking.
    if alpha == 255 && !desc.alpha() && desc.format() == TextureFormat::Rgbx {
        if let Some(src_len) = (w as usize).checked_mul(h as usize) {
            if px.len() >= src_len {
                let stride = desc.stride();
                let base = target.as_mut_ptr();
                let mut y = vis.y;
                while y < y_end {
                    let row_base = ((y - dy) as usize).saturating_mul(w as usize);
                    let mut x = vis.x;
                    let mut dst_off = y as usize * stride + x as usize * 4;
                    while x < x_end {
                        let p = px[row_base + (x - dx) as usize];
                        if p >> 24 != 0 {
                            let out = p & 0x00FF_FFFF;
                            // SAFETY: vis ⊆ desc texture bound and clip, stride >= w*4,
                            // target.len() >= desc.need (submit check); write_unaligned is
                            // the same LE u32 byte form as put_px/write_px.
                            unsafe {
                                core::ptr::write_unaligned(base.add(dst_off) as *mut u32, out.to_le());
                            }
                        }
                        x += 1;
                        dst_off += 4;
                    }
                    y += 1;
                }
                return;
            }
        }
    }
    let mut y = vis.y;
    while y < y_end {
        // vis ⊆ dst ⇒ 源行 ∈ [0,dh)——usize 直转安全。行基址乘法在
        // u64 域（行号 < 2^31 × w < 2^32 ⇒ < 2^63，64 位目标无溢出；
        // 本仓目标全 64 位——aarch64/x86_64/host）。
        let row_base = ((y - dy) as usize) * (w as usize);
        let mut x = vis.x;
        while x < x_end {
            let p = px.get(row_base + (x - dx) as usize).copied();
            if let Some(p) = p {
                if p >> 24 != 0 {
                    let r = ((p >> 16) & 0xFF) as u8;
                    let g = ((p >> 8) & 0xFF) as u8;
                    let b = (p & 0xFF) as u8;
                    let packed = desc.pack_opaque(r, g, b);
                    put_pixel(target, desc, clip, x, y, packed, alpha);
                } // A==0：透明键跳过（不写）
            } // get() None = 防御采样（短切片旁路 → 透明，不 panic）
            x += 1;
        }
        y += 1;
    }
}

/// ScaledArgb 最近邻回放臂：目标可见窗逐像素取源 `(x*sw/dw, y*sh/dh)`
///（中心偏移取整，放大无系统性左偏）。透明键与 Argb 同律；u64 乘法
/// 只做坐标映射，源下标最终以 usize 收窄（可见窗已保证界内）。
fn scaled_argb_blit(
    target: &mut [u8],
    desc: &TextureDesc,
    sw: u32,
    sh: u32,
    dw: u32,
    dh: u32,
    px: &[u32],
    dx: i32,
    dy: i32,
    clip: &Rect,
    alpha: u8,
) {
    let dw_i = i32::try_from(dw).unwrap_or(i32::MAX);
    let dh_i = i32::try_from(dh).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw_i, dh_i).intersect(clip) else {
        return;
    };
    let (x_end, y_end) = (vis.x.saturating_add(vis.w), vis.y.saturating_add(vis.h));
    let mut y = vis.y;
    while y < y_end {
        let sy = (((y - dy) as u64 * sh as u64 + dh.max(1) as u64 / 2)
            / dh.max(1) as u64)
            .min(sh.saturating_sub(1) as u64);
        let mut x = vis.x;
        while x < x_end {
            let sx = (((x - dx) as u64 * sw as u64 + dw.max(1) as u64 / 2)
                / dw.max(1) as u64)
                .min(sw.saturating_sub(1) as u64);
            let p = px.get((sy as usize) * sw as usize + sx as usize).copied();
            if let Some(p) = p {
                if p >> 24 != 0 {
                    let r = ((p >> 16) & 0xFF) as u8;
                    let g = ((p >> 8) & 0xFF) as u8;
                    let b = (p & 0xFF) as u8;
                    let packed = desc.pack_opaque(r, g, b);
                    put_pixel(target, desc, clip, x, y, packed, alpha);
                }
            }
            x += 1;
        }
        y += 1;
    }
}


/// SmoothArgb 双线性回放臂（放大质量面——缩小无低通会走样）：目标中心
/// 映射回源中心，Q16 求floor/Q8 权重。
/// 透明键仍二值：四个采样 alpha 加权 ≥128 视为不透明；RGB 只按不透明
/// 采样归一，避免透明底 (0,0,0) 在边缘渗黑。壁纸源全不透明，主路径无分支。
fn smooth_argb_blit(
    target: &mut [u8],
    desc: &TextureDesc,
    sw: u32,
    sh: u32,
    dw: u32,
    dh: u32,
    px: &[u32],
    dx: i32,
    dy: i32,
    clip: &Rect,
    alpha: u8,
) {
    let dw_i = i32::try_from(dw).unwrap_or(i32::MAX);
    let dh_i = i32::try_from(dh).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw_i, dh_i).intersect(clip) else {
        return;
    };
    let (x_end, y_end) = (vis.x.saturating_add(vis.w), vis.y.saturating_add(vis.h));
    // 中心换算的被除数 (2·o + 1)·src·65536：`o < dst`，`dst·src ≤ 2⁴⁶` 时恒在 i64 内
    // （常规几何走 i64 快式）；巨源图配巨目的框才越界，那一档走 i128 精算。
    let i64_cap = (i64::MAX as u64 / 65536) / 2;
    let wide = (dw as u64).saturating_mul(sw as u64) > i64_cap || (dh as u64).saturating_mul(sh as u64) > i64_cap;
    let mut y = vis.y;
    while y < y_end {
        let mut x = vis.x;
        while x < x_end {
            // 目标像素中心 → 源坐标（Q16；-0.5 边界由 clamp 退化为边缘色）。
            let (cx, cy) = if wide {
                let c = |o: i64, s: u32, d: u32| ((2 * o as i128 + 1) * s as i128 * 65536 / (2 * d as i128)) as i64;
                (c(x as i64 - dx as i64, sw, dw), c(y as i64 - dy as i64, sh, dh))
            } else {
                (
                    (2 * (x - dx) as i64 + 1) * sw as i64 * 65536 / (2 * dw as i64),
                    (2 * (y - dy) as i64 + 1) * sh as i64 * 65536 / (2 * dh as i64),
                )
            };
            let cx = cx - 32768;
            let cy = cy - 32768;
            let x0 = (cx / 65536).clamp(0, sw.saturating_sub(1) as i64) as usize;
            let y0 = (cy / 65536).clamp(0, sh.saturating_sub(1) as i64) as usize;
            let x1 = (x0 + 1).min(sw.saturating_sub(1) as usize);
            let y1 = (y0 + 1).min(sh.saturating_sub(1) as usize);
            let fx = ((cx - (x0 as i64) * 65536).max(0) / 256) as u32; // 0..=255
            let fy = ((cy - (y0 as i64) * 65536).max(0) / 256) as u32;
            let p00 = px.get(y0 * sw as usize + x0).copied().unwrap_or(0);
            let p01 = px.get(y0 * sw as usize + x1).copied().unwrap_or(0);
            let p10 = px.get(y1 * sw as usize + x0).copied().unwrap_or(0);
            let p11 = px.get(y1 * sw as usize + x1).copied().unwrap_or(0);
            let samples = [(p00, (256 - fx) * (256 - fy)), (p01, fx * (256 - fy)), (p10, (256 - fx) * fy), (p11, fx * fy)];
            let mut aw = 0u32;
            for (p, w) in samples {
                if p >> 24 != 0 {
                    aw += w / 256;
                }
            }
            if aw >= 128 {
                let mut rgb = [0u32; 3];
                let mut norm = 0u32;
                for (p, w) in samples {
                    if p >> 24 != 0 {
                        norm += w / 256;
                        rgb[0] += ((p >> 16) & 0xFF) * (w / 256);
                        rgb[1] += ((p >> 8) & 0xFF) * (w / 256);
                        rgb[2] += (p & 0xFF) * (w / 256);
                    }
                }
                if norm != 0 {
                    let r = (rgb[0] / norm) as u8;
                    let g = (rgb[1] / norm) as u8;
                    let b = (rgb[2] / norm) as u8;
                    let packed = desc.pack_opaque(r, g, b);
                    put_pixel(target, desc, clip, x, y, packed, alpha);
                }
            }
            x += 1;
        }
        y += 1;
    }
}

// ─────────────── 混合面：半透明矩形、蒙版着色、圆角抗锯齿、预乘图像 ───────────────
//
// 本节的写路径都是读改写：目标像素读出 → 按覆盖率合成 → 写回。可见窗
// `vis = 图形 ∩ clip ∩ 纹理界`（[`visible`]）一次求出后行内直索引，不再
// 逐像素双重界检。界内证明：vis ⊆ 纹理界，行 y < h 的内容段满足
// `y·stride + (vis.x + vis.w)·4 ≤ y·stride + w·4 ≤ need ≤ target.len()`
// （`check_buf` 在 submit 入口执法）。不透明目标面上保留字节读出即丢、写出
// 恒 0（与 [`put_px`] 落盘的像素逐字节同形）；alpha 目标面上保留字节读出作
// `A_dst`、经 [`blend::over_a`] 合成后写回（全覆盖写 255）。

#[inline(always)]
fn read_px(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

#[inline(always)]
fn write_px(buf: &mut [u8], off: usize, px: u32) {
    buf[off..off + 4].copy_from_slice(&px.to_le_bytes());
}

/// 目标像素 → `[r, g, b]`（目标格式的通道序在此拆一次，算术只认 RGB 次序）。
#[inline(always)]
fn unpack_rgb(fmt: TextureFormat, px: u32) -> [u8; 3] {
    match fmt {
        TextureFormat::Rgbx => [(px >> 16) as u8, (px >> 8) as u8, px as u8],
        TextureFormat::Bgrx => [px as u8, (px >> 8) as u8, (px >> 16) as u8],
    }
}

#[inline(always)]
fn pack_rgb(fmt: TextureFormat, rgb: [u8; 3]) -> u32 {
    fmt.pack(rgb[0], rgb[1], rgb[2])
}

#[inline(always)]
fn pack_rgba(fmt: TextureFormat, rgb: [u8; 3], a: u8) -> u32 {
    fmt.pack_a(rgb[0], rgb[1], rgb[2], a)
}

/// 半透明矩形：`rgb` 按覆盖率 `alpha` 合到目标。`alpha == 255` 即 [`fill_rect`]
/// （整段写，与 [`Cmd::FillRect`] 逐字节同）；`alpha == 0` 不写；其余经
/// [`fill_vis`] 逐像素读改写。
pub(crate) fn fill_rect_a(
    target: &mut [u8],
    desc: &TextureDesc,
    rect: &Rect,
    rgb: [u8; 3],
    alpha: u8,
    clip: &Rect,
) {
    if alpha == 0 {
        return;
    }
    if let Some(vis) = visible(desc, rect, clip) {
        fill_vis(target, desc, &vis, desc.pack_opaque(rgb[0], rgb[1], rgb[2]), alpha);
    }
}

/// 一行的一段按覆盖率 `cov`（< 255）合 `rgb`（不透明目标面）：逐像素读改写，
/// 无界检（调用方保证段在可见区内——界内证明见本节头）。
/// G4 刀 1c：混合模式行回放——每像素读 dst → 模式混合 → `mix_cov`。
#[inline]
fn blend_row_mode(row: &mut [u8], fmt: TextureFormat, rgb: [u8; 3], cov: u8, mode: crate::cmd::BlendMode) {
    use crate::cmd::BlendMode;
    let f = match mode {
        BlendMode::Multiply => blend::multiply,
        BlendMode::Screen => blend::screen,
        BlendMode::Plus => blend::plus,
    };
    let mut off = 0usize;
    while off < row.len() {
        let out = f(unpack_rgb(fmt, read_px(row, off)), rgb, cov);
        write_px(row, off, pack_rgb(fmt, out));
        off += 4;
    }
}

/// G4 刀 1c：混合模式矩形填充——`alpha == 0` 不动（与 `fill_rect_a` 同），其余逐行
/// `blend_row_mode`（cov = 层 alpha）。
fn fill_vis_blend(target: &mut [u8], desc: &TextureDesc, vis: &Rect, rgb: [u8; 3], mode: crate::cmd::BlendMode, alpha: u8) {
    if alpha == 0 {
        return;
    }
    let (stride, row_bytes) = (desc.stride(), vis.w as usize * 4);
    let fmt = desc.format();
    let y_end = vis.y.saturating_add(vis.h);
    let mut y = vis.y;
    while y < y_end {
        let base = y as usize * stride + vis.x as usize * 4;
        blend_row_mode(&mut target[base..base + row_bytes], fmt, rgb, alpha, mode);
        y += 1;
    }
}

#[inline]
fn blend_row(row: &mut [u8], fmt: TextureFormat, rgb: [u8; 3], cov: u8) {
    let mut off = 0usize;
    while off < row.len() {
        let out = blend::solid(unpack_rgb(fmt, read_px(row, off)), rgb, cov);
        write_px(row, off, pack_rgb(fmt, out));
        off += 4;
    }
}

/// 一行的一段按覆盖率 `cov`（< 255）合 `rgb`（alpha 目标面）：RGB 沿用
/// [`blend::solid`]（目标已预乘，直混即预乘结果），A 走 [`blend::over_a`]。
#[inline]
fn blend_row_alpha(row: &mut [u8], fmt: TextureFormat, rgb: [u8; 3], cov: u8) {
    let mut off = 0usize;
    while off < row.len() {
        let p = read_px(row, off);
        let out = blend::solid(unpack_rgb(fmt, p), rgb, cov);
        let a = blend::over_a((p >> 24) as u8, cov);
        write_px(row, off, pack_rgba(fmt, out, a));
        off += 4;
    }
}

/// 单像素按覆盖率合成（调用方保证 `(x, y) ∈ vis ⊆ clip ∩ 纹理界`）：
/// `cov == 255` 直写不透明像素 `px`，否则读目标 → [`blend::solid`] → 写回
/// （alpha 目标面同时用 [`blend::over_a`] 更新保留字节）。
#[inline]
fn put_cov(target: &mut [u8], desc: &TextureDesc, x: i32, y: i32, px: u32, rgb: [u8; 3], cov: u8) {
    let off = y as usize * desc.stride() + x as usize * 4;
    if cov == 255 {
        write_px(target, off, px);
        return;
    }
    let fmt = desc.format();
    let p = read_px(target, off);
    let out = blend::solid(unpack_rgb(fmt, p), rgb, cov);
    if desc.alpha() {
        let a = blend::over_a((p >> 24) as u8, cov);
        write_px(target, off, pack_rgba(fmt, out, a));
    } else {
        write_px(target, off, pack_rgb(fmt, out));
    }
}

/// 一位透明键 ARGB 缩放臂里不透明样本的写口：`alpha` 是 255 时与原来的直写逐字节
/// 相同（[`TextureDesc::pack_opaque`]，alpha 目标面上 A 写 255）；否则当成不透明的源像素
/// 按整层不透明度合成（[`put_tex_a`]，两种目标面都对）。
#[inline(always)]
fn put_row_a(desc: &TextureDesc, row: &mut [u8], off: usize, rgb: [u8; 3], alpha: u8) {
    if alpha == 255 {
        write_px(row, off, desc.pack_opaque(rgb[0], rgb[1], rgb[2]));
        return;
    }
    put_tex_a(desc, row, off, desc.pack_opaque(rgb[0], rgb[1], rgb[2]), alpha);
}

/// 蒙版着色：8 位覆盖率蒙版画到 `(dx, dy)`，`rgb` 按逐像素覆盖率与
/// `mode` 选定的方式合到目标；覆盖率 0 的像素不写，255 的像素直写不透明
/// 色（alpha 模式下 A = 255）。alpha 模式下文字蒙版也走 [`blend::solid`]
/// （线性光混合在预乘域不可合成），A 走 [`blend::over_a`]。`rows.len() == w·h`
/// 已过 submit 硬门——行内直索引由此界内。
pub(crate) fn fill_mask(
    target: &mut [u8],
    desc: &TextureDesc,
    mask: &Mask<'_>,
    dx: i32,
    dy: i32,
    rgb: [u8; 3],
    mode: MaskBlend,
    clip: &Rect,
    alpha: u8,
) {
    let dw = i32::try_from(mask.w).unwrap_or(i32::MAX);
    let dh = i32::try_from(mask.h).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw, dh).intersect(clip) else {
        return;
    };
    let (fmt, stride, has_alpha) = (desc.format(), desc.stride(), desc.alpha());
    let (w, opaque) = (mask.w as usize, desc.pack_opaque(rgb[0], rgb[1], rgb[2]));
    let (y_end, row_bytes, x0) =
        (vis.y.saturating_add(vis.h), vis.w as usize * 4, (vis.x - dx) as usize);
    if has_alpha {
        let mut y = vis.y;
        while y < y_end {
            // vis ⊆ dst ⇒ 源行 ∈ [0, dh)：`sy·w + w ≤ h·w = rows.len()`。
            let sy = (y - dy) as usize;
            let mrow = &mask.rows[sy * w..sy * w + w];
            let base = y as usize * stride + vis.x as usize * 4;
            let row = &mut target[base..base + row_bytes];
            let mut off = 0usize;
            for &cov in &mrow[x0..x0 + vis.w as usize] {
                // 覆盖率乘整层不透明度（255 时就是它自己）。
                let cov = scale_u8(cov, alpha);
                if cov == 255 {
                    write_px(row, off, opaque);
                } else if cov != 0 {
                    let p = read_px(row, off);
                    let out = blend::solid(unpack_rgb(fmt, p), rgb, cov);
                    let a = blend::over_a((p >> 24) as u8, cov);
                    write_px(row, off, pack_rgba(fmt, out, a));
                }
                off += 4;
            }
            y += 1;
        }
    } else {
        let text_src_lin = [
            blend::srgb_to_linear(rgb[0]),
            blend::srgb_to_linear(rgb[1]),
            blend::srgb_to_linear(rgb[2]),
        ];
        let mut y = vis.y;
        while y < y_end {
            // vis ⊆ dst ⇒ 源行 ∈ [0, dh)：`sy·w + w ≤ h·w = rows.len()`。
            let sy = (y - dy) as usize;
            let mrow = &mask.rows[sy * w..sy * w + w];
            let base = y as usize * stride + vis.x as usize * 4;
            let row = &mut target[base..base + row_bytes];
            let mut off = 0usize;
            for &cov in &mrow[x0..x0 + vis.w as usize] {
                // 覆盖率乘整层不透明度（255 时就是它自己）。
                let cov = scale_u8(cov, alpha);
                if cov == 255 {
                    write_px(row, off, opaque);
                } else if cov != 0 {
                    let dst = unpack_rgb(fmt, read_px(row, off));
                    let out = match mode {
                        MaskBlend::Text => blend::text_lin(dst, text_src_lin, rgb, cov),
                        MaskBlend::Shape => blend::solid(dst, rgb, cov),
                    };
                    write_px(row, off, pack_rgb(fmt, out));
                }
                off += 4;
            }
            y += 1;
        }
    }
}

/// 整数平方根（向下取整）。初值取不小于 √n 的 2 的幂，牛顿迭代自上而下
/// 单调收敛，`next >= g` 时 `g == ⌊√n⌋`。
fn isqrt(n: u64) -> u32 {
    if n == 0 {
        return 0;
    }
    let bits = 64 - n.leading_zeros();
    let mut g: u64 = 1u64 << (bits + 1) / 2;
    loop {
        let next = (g + n / g) / 2;
        if next >= g {
            return g as u32;
        }
        g = next;
    }
}

/// 圆角每行的子行数（弧上像素面积覆盖率的纵向采样密度）：行距 d ≥ 1 的行
/// 切 16 个等高子行，各取子行中心的弧位——横向精确、纵向中点积分。
const CORNER_SUBROWS: u32 = 16;

/// 顶行（行距 d = 0）的子行数。弧在这里与矩形上边相切，`dh/dv = (r−v)/h`
/// 在 v → 0 处无界，中点积分在奇点行只有 O(1/N) 收敛：16 子行在 r = 255
/// 时顶行误差到 6/255；加密到 64 后全半径域（r ∈ [1, 255]）对 f64 精确积分
/// 参考的最大偏差 ≤ 1.2/255（host 测试 `rounded_aa` 两道参考钉），每个形状
/// 只多 48 次开方。
const CORNER_SUBROWS_TOP: u32 = 64;

/// 弧位 h(v) = √(r² − (r − v)²)（Q16 定点：`rq` = r·2¹⁶，`v` 同为 Q16 且
/// 0 ≤ v ≤ rq）：= √(v·(2rq − v))，因式形免掉大数相减；[`isqrt`] 向下取整。
/// 量级：v·(2rq − v) ≤ rq² ≤ (255·2¹⁶)² < 2⁴⁸，u64 域内。
#[inline]
fn arc_h(rq: u64, v: u64) -> u32 {
    isqrt(v * (2 * rq - v))
}

/// 行距 `d` 的子行采样：`arc[k] = h(d + (2k+1)/(2n))`，`n` 取 [`CORNER_SUBROWS`]
/// （d ≥ 1）或 [`CORNER_SUBROWS_TOP`]（d = 0）；返回子行数。子行中心
/// `v = d·2¹⁶ + (2k+1)·(2¹⁶/2n)`：n = 16 步长 2048、n = 64 步长 512，整除、
/// 无累计误差。
fn sample_arc(rq: u64, d: u32, arc: &mut [u32; CORNER_SUBROWS_TOP as usize]) -> u32 {
    let n = if d == 0 { CORNER_SUBROWS_TOP } else { CORNER_SUBROWS };
    let step = 65536 / (2 * n as u64);
    let base = (d as u64) << 16;
    let mut k = 0u64;
    while k < n as u64 {
        arc[k as usize] = arc_h(rq, base + (2 * k + 1) * step);
        k += 1;
    }
    n
}

/// 圆角矩形填充共核（[`fill_rect_rounded`] 与 [`fill_rect_rounded_a`] 同一条
/// 几何）：半径钳 `min(w,h)/2` 与 [`RADIUS_LUT_MAX`]；每行拆成「左角抗锯齿
/// 短段 + 中间长段 + 右角抗锯齿短段」（设计规格二·3 的行形）——中间段与
/// 中带（角带之外的行）走 [`fill_vis`]（不透明 = 整段写、半透明 = 逐像素
/// 读改写），只有弧切到的像素逐个按覆盖率合成。
///
/// # 几何与覆盖率
///
/// 角盒（左上角）：r×r 方格 `[x, x+r) × [y, y+r)`，弧心 `(x+r, y+r)`。行距
/// d 的行里，弧在高度 v 处的横位 `ξ(v) = r − h(v)`（像素单位）自 v = d 到
/// d+1 单调左移，于是：
/// - 列 `i < ⌊ξ(d+1)⌋` 全外（不写）、列 `i ≥ ⌈ξ(d)⌉` 全内（整段）；
/// - 中间 `[⌊ξ(d+1)⌋, ⌈ξ(d)⌉)` 是弧切到的列：覆盖率 = 子行中心的横向覆盖
///   `clamp(i+1−r+h(v_k), 0, 1)` 对 k 取平均（[`sample_arc`]），四舍五入到
///   8 位。h 向下取整 ⇒ ξ 偏大 ⇒ `⌈ξ(d)⌉` 偏大——多算一列全内列无害；
///   `⌊ξ(d+1)⌋` 偏大至多 2⁻¹⁶ px，漏掉的面积 ≤ 2⁻³²。
/// - 右角是左角的镜像（列 c 与列 r−1−c 同覆盖），上排两角与下排两角同行距
///   同弧位——每个行距只开一轮方（n + 2 次）。
///
/// 误差界：Q16 横向量化 ≤ 2⁻¹⁶/子行；纵向中点积分在 d ≥ 1 时
/// `h ≥ √(2r−1) ≥ √r` ⇒ `|ξ''| = r²/h³ ≤ √r`，16 子行下误差 ≲ 1/255；d = 0
/// 奇点行加密到 64 后同理。全半径域对 f64 精确积分参考实测最大偏差
/// 1.2/255（r = 255），UI 常用 r ≤ 60 在 0.75/255 内。
///
/// # 界内与饱和
///
/// 写点全部落在 `vis = rect ∩ clip ∩ 纹理界` 内（行、列可见性逐点判）；
/// 坐标加减一律 saturating，夹出的越界值在可见性判定里被挡。`r ≤ min(w,h)/2`
/// ⇒ `h − 2r ≥ 0`、`w ≥ 2r`：中带与角带不重叠，全内段不跨过右角盒；w = 2r
/// 时全内段为空、左右角盒相邻，两盒的邻接列各自按同一 h(v) 算覆盖。
fn fill_rounded(
    target: &mut [u8],
    desc: &TextureDesc,
    rect: &Rect,
    radius: u32,
    px: u32,
    alpha: u8,
    clip: &Rect,
) {
    let Some(vis) = visible(desc, rect, clip) else { return };
    // 半径三重钳：min(w,h)/2（半径 > 半宽 = 全圆退化）、帽、敌意巨值。
    // rect 此处宽高恒正（vis 为 Some）——`as u64` 不回绕。
    let half = (rect.w.min(rect.h) as u64 / 2) as u32;
    let r = radius.min(half).min(RADIUS_LUT_MAX);
    if r == 0 {
        fill_vis(target, desc, &vis, px, alpha);
        return;
    }
    let ri = r as i32;
    let (x, xe) = (rect.x, rect.x.saturating_add(rect.w));
    let yl = rect.y.saturating_add(rect.h).saturating_sub(1);
    let (vx0, vx1, vy0, vy1) =
        (vis.x, vis.x.saturating_add(vis.w), vis.y, vis.y.saturating_add(vis.h));

    // 中带：行 [y+r, y+h−r)，整行 [x, xe) ∩ vis（h − 2r ≥ 0，零高即无）。
    let mid = Rect::new(x, rect.y.saturating_add(ri), rect.w, rect.h - 2 * ri);
    if let Some(m) = mid.intersect(&vis) {
        fill_vis(target, desc, &m, px, alpha);
    }

    // 角带：行距 d ∈ [0, r)，上排行 y+d、下排行 yl−d 共用一组弧位。
    let rgb = unpack_rgb(desc.format(), px);
    let rq = (r as u64) << 16;
    let mut arc = [0u32; CORNER_SUBROWS_TOP as usize];
    let mut d = 0i32;
    while d < ri {
        let y_top = rect.y.saturating_add(d);
        let y_bot = yl.saturating_sub(d);
        let top_vis = y_top >= vy0 && y_top < vy1;
        let bot_vis = y_bot >= vy0 && y_bot < vy1;
        if top_vis || bot_vis {
            // 行首尾弧位 → 弧切到的列域 [i_lo, i_hi)（头注）。
            let v = (d as u64) << 16;
            let xi_top = rq - arc_h(rq, v) as u64;
            let xi_bot = rq - arc_h(rq, v + 65536) as u64;
            let i_lo = (xi_bot >> 16) as i32;
            let i_hi = ((xi_top + 0xFFFF) >> 16) as i32;

            // 全内段 [x + i_hi, xe − i_hi) ∩ 可见列域：一行高的 vis 走 fill_vis。
            let xa = x.saturating_add(i_hi).max(vx0);
            let xb = xe.saturating_sub(i_hi).min(vx1);
            if xa < xb {
                if top_vis {
                    fill_vis(target, desc, &Rect::new(xa, y_top, xb - xa, 1), px, alpha);
                }
                if bot_vis {
                    fill_vis(target, desc, &Rect::new(xa, y_bot, xb - xa, 1), px, alpha);
                }
            }

            // 弧切到的列：左角 [x+i_lo, x+i_hi)，右角镜像 [xe−i_hi, xe−i_lo)。
            if i_lo < i_hi {
                let (l0, l1) = (x.saturating_add(i_lo), x.saturating_add(i_hi));
                let (r0, r1) = (xe.saturating_sub(i_hi), xe.saturating_sub(i_lo));
                let l_vis = l1 > vx0 && l0 < vx1;
                let r_vis = r1 > vx0 && r0 < vx1;
                if l_vis || r_vis {
                    let n = sample_arc(rq, d as u32, &mut arc);
                    let denom = (n as u64) << 16;
                    let mut i = i_lo;
                    while i < i_hi {
                        // 列 i 的覆盖率：Σ_k clamp((i+1−r)·2¹⁶ + h_k, 0, 2¹⁶) / (n·2¹⁶)。
                        let cb = (i + 1 - ri) << 16;
                        let mut sum = 0u64;
                        for &h in &arc[..n as usize] {
                            sum += (cb + h as i32).clamp(0, 65536) as u64;
                        }
                        let cov = ((sum * 255 + denom / 2) / denom) as u8;
                        // 两次混：形状覆盖率 × 填充透明度（cov·alpha/255 四舍五入）。
                        let cov = if alpha == 255 {
                            cov
                        } else {
                            ((alpha as u32 * cov as u32 + 127) / 255) as u8
                        };
                        if cov == 0 {
                            i += 1;
                            continue;
                        }
                        if l_vis {
                            let cx = x.saturating_add(i);
                            if cx >= vx0 && cx < vx1 {
                                if top_vis {
                                    put_cov(target, desc, cx, y_top, px, rgb, cov);
                                }
                                if bot_vis {
                                    put_cov(target, desc, cx, y_bot, px, rgb, cov);
                                }
                            }
                        }
                        if r_vis {
                            let cx = xe.saturating_sub(1).saturating_sub(i);
                            if cx >= vx0 && cx < vx1 {
                                if top_vis {
                                    put_cov(target, desc, cx, y_top, px, rgb, cov);
                                }
                                if bot_vis {
                                    put_cov(target, desc, cx, y_bot, px, rgb, cov);
                                }
                            }
                        }
                        i += 1;
                    }
                }
            }
        }
        d += 1;
    }
}

/// 圆角矩形填充（解析抗锯齿加透明度）：[`fill_rounded`] 共核——形状覆盖率
/// 与 `alpha` 相乘后再与目标源-覆盖混色；半径钳制同 [`fill_rect_rounded`]，
/// 零半径即 [`fill_rect_a`]，零透明度不写。
pub(crate) fn fill_rect_rounded_a(
    target: &mut [u8],
    desc: &TextureDesc,
    rect: &Rect,
    radius: u32,
    rgb: [u8; 3],
    alpha: u8,
    clip: &Rect,
) {
    if alpha == 0 {
        return;
    }
    fill_rounded(target, desc, rect, radius, desc.pack_opaque(rgb[0], rgb[1], rgb[2]), alpha, clip);
}

/// 预乘 ARGB 位图 1:1 合成（`ImageSrc::PremulArgb` 的回放臂）：`px` =
/// `0xAARRGGBB` row-major 画到 `(dx, dy)`，A 为 0 的像素不写，A 为 255 的
/// 预乘源像素的一个输出样本落盘：四个通道先同乘整层不透明度（255 时就是它们自己）；alpha 为 0 不写；
/// 255 直写不透明色，其余按 SrcOver 合到目标（alpha 模式下 A 同步走 [`blend::over_a`]）。
#[inline(always)]
fn put_premul(desc: &TextureDesc, row: &mut [u8], off: usize, rgb: [u32; 3], a: u32, alpha: u8) {
    let a = scale_u8(a as u8, alpha);
    if a != 0 {
        let rgb = [scale_u8(rgb[0] as u8, alpha), scale_u8(rgb[1] as u8, alpha), scale_u8(rgb[2] as u8, alpha)];
        if a == 255 {
            write_px(row, off, desc.pack_opaque(rgb[0], rgb[1], rgb[2]));
        } else if desc.alpha() {
            let dst_px = read_px(row, off);
            let out = blend::premul(unpack_rgb(desc.format(), dst_px), rgb, a);
            let out_a = blend::over_a((dst_px >> 24) as u8, a);
            write_px(row, off, pack_rgba(desc.format(), out, out_a));
        } else {
            let out = blend::premul(unpack_rgb(desc.format(), read_px(row, off)), rgb, a);
            write_px(row, off, pack_rgb(desc.format(), out));
        }
    }
}

/// 直写不透明色（alpha 模式下 A = 255），其余按 SrcOver 合到目标（alpha
/// 模式下 A 同步走 [`blend::over_a`]）。`px.len() == w·h` 已过 submit 硬门
/// ——行内直索引由此界内。
fn premul_blit(
    target: &mut [u8],
    desc: &TextureDesc,
    w: u32,
    h: u32,
    px: &[u32],
    dx: i32,
    dy: i32,
    clip: &Rect,
    alpha: u8,
) {
    let dw = i32::try_from(w).unwrap_or(i32::MAX);
    let dh = i32::try_from(h).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw, dh).intersect(clip) else {
        return;
    };
    let (fmt, stride, has_alpha) = (desc.format(), desc.stride(), desc.alpha());
    let (row_bytes, x0, w) = (vis.w as usize * 4, (vis.x - dx) as usize, w as usize);
    let y_end = vis.y.saturating_add(vis.h);
    let mut y = vis.y;
    while y < y_end {
        let sy = (y - dy) as usize;
        let src_row = &px[sy * w..sy * w + w];
        let base = y as usize * stride + vis.x as usize * 4;
        let row = &mut target[base..base + row_bytes];
        let mut off = 0usize;
        for &p in &src_row[x0..x0 + vis.w as usize] {
            // 四个通道同乘整层不透明度（255 时就是它们自己）——仍是预乘形：
            // 通道 ≤ A，逐通道同一算式四舍五入后大小关系不变。
            let a = scale_u8((p >> 24) as u8, alpha);
            if a != 0 {
                let rgb = [
                    scale_u8((p >> 16) as u8, alpha),
                    scale_u8((p >> 8) as u8, alpha),
                    scale_u8(p as u8, alpha),
                ];
                if a == 255 {
                    write_px(row, off, desc.pack_opaque(rgb[0], rgb[1], rgb[2]));
                } else if has_alpha {
                    let dst_px = read_px(row, off);
                    let out = blend::premul(unpack_rgb(fmt, dst_px), rgb, a);
                    let out_a = blend::over_a((dst_px >> 24) as u8, a);
                    write_px(row, off, pack_rgba(fmt, out, out_a));
                } else {
                    let out = blend::premul(unpack_rgb(fmt, read_px(row, off)), rgb, a);
                    write_px(row, off, pack_rgb(fmt, out));
                }
            }
            off += 4;
        }
        y += 1;
    }
}

/// 缩放轴的取样参数（Q16 定点）：目标像素 `o` 在源轴上的足迹自 `o·scale`
/// 起长 `scale`（`scale = ⌊src·65536 / dst⌋`，向下取整保证足迹不出源界）。
/// `src ≥ dst` 是缩小轴——面积权重（足迹与各源像素单位区间的重叠量，
/// 权重和恒为 `scale`）；`src < dst` 是放大轴——三角权重（目标像素中心
/// 映射到源坐标后的线性插值，权重和恒为 65536；中心夹在首末源像素中心
/// 之间，边缘像素按夹边采样，末样本缺席时权重全归前一颗）。
struct ScaleAxis {
    src: u64,
    scale: u64,
    area: bool,
}

impl ScaleAxis {
    fn new(src: u32, dst: u32) -> ScaleAxis {
        let (src, dst) = (src as u64, dst as u64);
        ScaleAxis { src, scale: src * 65536 / dst, area: src >= dst }
    }

    /// 放大轴上目标像素 `o` 的中心在源坐标上的位置（Q16；源像素 `i` 占
    /// `[i, i+1)`、中心 `i + 1/2`），夹在首末源像素中心之间。
    fn center(&self, o: u32) -> u64 {
        ((2 * o as u64 + 1) * self.scale / 2).clamp(32768, self.src * 65536 - 32768)
    }

    /// 放大轴上插值段的起点：`center − 1/2` 向下取整（夹过之后非负）。
    fn tri_start(&self, o: u32) -> u64 {
        (self.center(o) - 32768) >> 16
    }

    /// 目标像素 `o` 的源脚印整数范围 `[i0, i1)`（夹到 `[0, src]`）。
    fn span(&self, o: u32) -> (u32, u32) {
        let (i0, i1) = if self.area {
            let s = o as u64 * self.scale;
            (s >> 16, (s + self.scale + 65535) >> 16)
        } else {
            let i0 = self.tri_start(o);
            (i0, i0 + 2)
        };
        (i0.min(self.src) as u32, i1.min(self.src) as u32)
    }

    /// 源像素 `i` 对目标像素 `o` 的权重（Q16）。
    fn weight(&self, o: u32, i: u32) -> u64 {
        if self.area {
            let s = o as u64 * self.scale;
            let lo = s.max(i as u64 * 65536);
            let hi = (s + self.scale).min((i as u64 + 1) * 65536);
            hi.saturating_sub(lo)
        } else {
            // 三角权重 = max(0, 1 − |i + 1/2 − center|)；第二颗样本缺席时
            // （center 夹在末样本中心上）权重全归前一颗。
            let i0 = self.tri_start(o);
            if i0 + 1 >= self.src {
                return if i as u64 == i0 { 65536 } else { 0 };
            }
            let c = self.center(o);
            65536u64.saturating_sub((i as u64 * 65536 + 32768).abs_diff(c))
        }
    }

    /// 权重和（归一化分母的因子）：缩小轴 = `scale`，放大轴 = 65536。
    fn total(&self) -> u64 {
        if self.area {
            self.scale
        } else {
            65536
        }
    }
}

/// 纯放大轴的取样游标（`src ≤ dst`）：目标像素 `o` 的中心落在源坐标
/// `⌊(2·o + 1)·src·65536 / (2·dst)⌋ − 32768`（Q16；源像素 `i` 占 `[i, i + 1)`）。沿轴递推——每前进
/// 一个目标像素被除数加 `2·src·65536`，商与余数各进一位——与逐像素做除法逐位相同，但不做除法。
struct MagCursor {
    src: u32,
    q: u64,
    rem: u64,
    add: u64,
    den: u64,
}

impl MagCursor {
    /// 从目标像素 `o0` 起。`src ≥ 1`、`dst ≥ 1`。
    fn new(src: u32, dst: u32, o0: u32) -> Self {
        let num = (src as u64) << 16;
        let den = 2 * dst as u64;
        // 这一次除法走 u128：被除数 (2·o0 + 1)·num 的量级可到 2⁸¹——`o0` 是可见窗首像素
        // 对目的框原点的偏移，目的框大幅偏出纹理界时可到 2³¹，`num` 到 2⁴⁸。u64 里会回绕
        // 出错的取样位（沿轴递推的初值必须精确，错一位整行跟着错）。
        let v = (2 * o0 as u128 + 1) * num as u128;
        MagCursor { src, q: (v / den as u128) as u64, rem: (v % den as u128) as u64, add: 2 * num, den }
    }

    /// 当前目标像素的两颗样本：第一颗的下标与第二颗的 Q8 权重（比例恰为 1 时权重为 0）。
    /// 中心落在首（末）半颗源像素里时下标夹回 `0`（`src − 1`）、权重归零——取边采样。
    #[inline]
    fn tap(&self) -> (u32, u32) {
        let c = self.q as i64 - 32768;
        let i0 = (c >> 16).clamp(0, self.src as i64 - 1) as u32;
        let f = ((c - ((i0 as i64) << 16)).max(0) >> 8) as u32;
        (i0, f.min(255))
    }

    #[inline]
    fn step(&mut self) {
        self.rem += self.add;
        if self.rem >= self.den {
            let d = self.rem / self.den;
            self.q += d;
            self.rem -= d * self.den;
        }
    }
}

/// 预乘 ARGB 纯放大合成（两轴都 `src ≤ dst`）：像素中心的映射与 [`rect_argb_blit`] 的非预乘快路径同一套
/// （Q16 中心、Q8 双线性），纯 u32、零除法零 u128；样本点沿两轴各自递推（[`MagCursor`]）。
/// 与 [`premul_scaled_blit`] 的三角权重慢径差在权重精度（Q8 对 Q16），逐通道至多差 1；比例恰为 1 时逐字节
/// 等于源。`px` 的行宽是 `stride`，子矩形自 `(bx, by)` 起 `sw × sh`，落到 `(dx, dy)` 处 `dw × dh`。
/// 整屏的放大帧（多任务前卡从整屏收进卡位、跟着手指缩放）走这条——慢径逐像素算权重、u128 累加再相除，
/// 一帧约一百毫秒，一趟动效只出得了三帧。
#[allow(clippy::too_many_arguments)]
fn premul_magnify(
    target: &mut [u8],
    desc: &TextureDesc,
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
    clip: &Rect,
    alpha: u8,
) {
    // 巨几何夹取：宽/高越过 i32 域的部分只会落在纹理外（同 argb_blit / rect_argb_blit）——
    // 裸 `as i32` 把越域的宽折成负值，整张图被当成空交叠丢掉。
    let dw_i = i32::try_from(dw).unwrap_or(i32::MAX);
    let dh_i = i32::try_from(dh).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw_i, dh_i).intersect(clip) else {
        return;
    };
    let y_end = vis.y.saturating_add(vis.h);
    let mut ycur = MagCursor::new(sh, dh, (vis.y - dy) as u32);
    let mut y = vis.y;
    while y < y_end {
        let (y0, fy) = ycur.tap();
        ycur.step();
        let (y1, fy0) = ((y0 + 1).min(sh - 1), 256 - fy);
        let r0 = (by + y0 as usize) * stride + bx;
        let r1 = (by + y1 as usize) * stride + bx;
        let (row0, row1) = (&px[r0..r0 + sw as usize], &px[r1..r1 + sw as usize]);
        let base = y as usize * desc.stride() + vis.x as usize * 4;
        let row = &mut target[base..base + vis.w as usize * 4];
        let mut xcur = MagCursor::new(sw, dw, (vis.x - dx) as u32);
        let mut off = 0usize;
        for _ in 0..vis.w {
            let (x0, fx) = xcur.tap();
            xcur.step();
            let x1 = (x0 + 1).min(sw - 1);
            let fx0 = 256 - fx;
            let (w00, w01, w10, w11) = (fx0 * fy0, fx * fy0, fx0 * fy, fx * fy);
            let (p00, p01, p10, p11) =
                (row0[x0 as usize], row0[x1 as usize], row1[x0 as usize], row1[x1 as usize]);
            let chan = |s: u32| {
                ((((p00 >> s) & 0xFF) * w00
                    + ((p01 >> s) & 0xFF) * w01
                    + ((p10 >> s) & 0xFF) * w10
                    + ((p11 >> s) & 0xFF) * w11
                    + 32768)
                    >> 16) as u32
            };
            put_premul(desc, row, off, [chan(16), chan(8), chan(0)], chan(24), alpha);
            off += 4;
        }
        y += 1;
    }
}

/// 预乘 ARGB 缩放合成（`ImageSrc::PremulScaledArgb` 的回放臂）：逐目标
/// 像素在其源脚印上按两轴权重的乘积加权平均（见 [`ScaleAxis`]），再按
/// SrcOver 合到目标。权重在预乘域里取——透明底的 (0,0,0,0) 不向边缘渗黑。
/// 累加与归一化分母用 u128：源边长取纹理上界 8192 时「行和 × 轴权重」
/// 的量级到 10²⁰，越 u64 不越 u128。两轴都不缩小的走 [`premul_magnify`]。
fn premul_scaled_blit(
    target: &mut [u8],
    desc: &TextureDesc,
    sw: u32,
    sh: u32,
    dw: u32,
    dh: u32,
    px: &[u32],
    dx: i32,
    dy: i32,
    clip: &Rect,
    alpha: u8,
) {
    if dw == 0 || dh == 0 || sw == 0 || sh == 0 {
        return;
    }
    if sw <= dw && sh <= dh {
        premul_magnify(target, desc, px, sw as usize, 0, 0, sw, sh, dx, dy, dw, dh, clip, alpha);
        return;
    }
    let dw_i = i32::try_from(dw).unwrap_or(i32::MAX);
    let dh_i = i32::try_from(dh).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw_i, dh_i).intersect(clip) else {
        return;
    };
    let (ax, ay) = (ScaleAxis::new(sw, dw), ScaleAxis::new(sh, dh));
    let norm = ax.total() as u128 * ay.total() as u128;
    let stride = desc.stride();
    let row_bytes = vis.w as usize * 4;
    let (y_end, x_end) = (vis.y.saturating_add(vis.h), vis.x.saturating_add(vis.w));
    let mut y = vis.y;
    while y < y_end {
        let oy = (y - dy) as u32;
        let (j0, j1) = ay.span(oy);
        let base = y as usize * stride + vis.x as usize * 4;
        let row = &mut target[base..base + row_bytes];
        let mut off = 0usize;
        let mut x = vis.x;
        while x < x_end {
            let ox = (x - dx) as u32;
            let (i0, i1) = ax.span(ox);
            let (mut ar, mut ag, mut ab, mut aa) = (0u128, 0u128, 0u128, 0u128);
            for j in j0..j1 {
                let wy = ay.weight(oy, j) as u128;
                let src_row = &px[j as usize * sw as usize..j as usize * sw as usize + sw as usize];
                let (mut sr, mut sg, mut sb, mut sa) = (0u64, 0u64, 0u64, 0u64);
                for i in i0..i1 {
                    let w = ax.weight(ox, i);
                    let p = src_row[i as usize];
                    sr += u64::from((p >> 16) & 0xFF) * w;
                    sg += u64::from((p >> 8) & 0xFF) * w;
                    sb += u64::from(p & 0xFF) * w;
                    sa += u64::from(p >> 24) * w;
                }
                ar += sr as u128 * wy;
                ag += sg as u128 * wy;
                ab += sb as u128 * wy;
                aa += sa as u128 * wy;
            }
            let half = norm / 2;
            put_premul(
                desc,
                row,
                off,
                [((ar + half) / norm) as u32, ((ag + half) / norm) as u32, ((ab + half) / norm) as u32],
                ((aa + half) / norm) as u32,
                alpha,
            );
            off += 4;
            x += 1;
        }
        y += 1;
    }
}

/// ARGB 子矩形缩放合成（`ImageSrc::RectArgb` 的回放臂）：从 `sw×sh` 源图的 `(sx, sy, cw, ch)`
/// 子矩形按 [`ScaleAxis`]（放大线性、缩小盒式面积）落到 `(dx, dy)` 处 `dw×dh`。`premul` 为真时
/// 走预乘 SrcOver；为假时走一位透明键加不透明样本归一（透明底不向边缘渗黑）。
#[allow(clippy::too_many_arguments)]
fn rect_argb_blit(
    target: &mut [u8],
    desc: &TextureDesc,
    sw: u32,
    sh: u32,
    sx: u32,
    sy: u32,
    cw: u32,
    ch: u32,
    dw: u32,
    dh: u32,
    premul: bool,
    px: &[u32],
    dx: i32,
    dy: i32,
    clip: &Rect,
    alpha: u8,
) {
    if cw == 0 || ch == 0 || dw == 0 || dh == 0 || sx + cw > sw || sy + ch > sh {
        return;
    }
    let dw_i = i32::try_from(dw).unwrap_or(i32::MAX);
    let dh_i = i32::try_from(dh).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw_i, dh_i).intersect(clip) else {
        return;
    };
    let (fmt, stride, has_alpha) = (desc.format(), desc.stride(), desc.alpha());
    let row_bytes = vis.w as usize * 4;
    let (y_end, x_end) = (vis.y.saturating_add(vis.h), vis.x.saturating_add(vis.w));
    // 预乘纯放大（多任务的卡片缩略图放大到卡位或整屏、图标位放大）：同下面非预乘快路径的一套取样，
    // 合成走预乘 SrcOver。
    if premul && cw <= dw && ch <= dh {
        premul_magnify(
            target, desc, px, sw as usize, sx as usize, sy as usize, cw, ch, dx, dy, dw, dh, clip, alpha,
        );
        return;
    }
    // 非预乘纯放大快路径（壁纸 Cover/Contain 一类大面）：Q8 双线性纯 u32 算术，四角全不透明时
    // 零除法、零 u128，把 1920×1080 烘焙从数百毫秒压回 ~10 毫秒级；样本点沿轴递推（[`MagCursor`]）。
    if !premul && cw <= dw && ch <= dh {
        let mut ycur = MagCursor::new(ch, dh, (vis.y - dy) as u32);
        let mut y = vis.y;
        while y < y_end {
            let (y0, fy) = ycur.tap();
            ycur.step();
            let (y0, y1) = (y0 as usize, (y0 as usize + 1).min(ch.saturating_sub(1) as usize));
            let fy0 = 256 - fy;
            let row0 = (sy as usize + y0) * sw as usize + sx as usize;
            let row1 = (sy as usize + y1) * sw as usize + sx as usize;
            let base = y as usize * stride + vis.x as usize * 4;
            let dst_row = &mut target[base..base + row_bytes];
            let mut off = 0usize;
            let mut xcur = MagCursor::new(cw, dw, (vis.x - dx) as u32);
            let mut x = vis.x;
            while x < x_end {
                let (x0, fx) = xcur.tap();
                xcur.step();
                let (x0, x1) = (x0 as usize, (x0 as usize + 1).min(cw.saturating_sub(1) as usize));
                let fx0 = 256 - fx;
                let p00 = px[row0 + x0];
                let p01 = px[row0 + x1];
                let p10 = px[row1 + x0];
                let p11 = px[row1 + x1];
                let (w00, w01, w10, w11) = (fx0 * fy0, fx * fy0, fx0 * fy, fx * fy);
                if (p00 & p01 & p10 & p11) >> 24 != 0 {
                    let r = (((p00 >> 16) & 0xFF) * w00
                        + ((p01 >> 16) & 0xFF) * w01
                        + ((p10 >> 16) & 0xFF) * w10
                        + ((p11 >> 16) & 0xFF) * w11
                        + 32768)
                        >> 16;
                    let g = (((p00 >> 8) & 0xFF) * w00
                        + ((p01 >> 8) & 0xFF) * w01
                        + ((p10 >> 8) & 0xFF) * w10
                        + ((p11 >> 8) & 0xFF) * w11
                        + 32768)
                        >> 16;
                    let b = ((p00 & 0xFF) * w00
                        + (p01 & 0xFF) * w01
                        + (p10 & 0xFF) * w10
                        + (p11 & 0xFF) * w11
                        + 32768)
                        >> 16;
                    put_row_a(desc, dst_row, off, [r as u8, g as u8, b as u8], alpha);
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
                    if norm >= 128 {
                        put_row_a(
                            desc,
                            dst_row,
                            off,
                            [(rr / norm) as u8, (gg / norm) as u8, (bb / norm) as u8],
                            alpha,
                        );
                    }
                }
                off += 4;
                x += 1;
            }
            y += 1;
        }
        return;
    }
    let (ax, ay) = (ScaleAxis::new(cw, dw), ScaleAxis::new(ch, dh));
    let norm = ax.total() as u128 * ay.total() as u128;
    let mut y = vis.y;
    while y < y_end {
        let oy = (y - dy) as u32;
        let (j0, j1) = ay.span(oy);
        let base = y as usize * stride + vis.x as usize * 4;
        let row = &mut target[base..base + row_bytes];
        let mut off = 0usize;
        let mut x = vis.x;
        while x < x_end {
            let ox = (x - dx) as u32;
            let (i0, i1) = ax.span(ox);
            if premul {
                let (mut ar, mut ag, mut ab, mut aa) = (0u128, 0u128, 0u128, 0u128);
                for j in j0..j1 {
                    let wy = ay.weight(oy, j) as u128;
                    let r0 = (sy + j) as usize * sw as usize;
                    let (mut sr, mut sg, mut sb, mut sa) = (0u64, 0u64, 0u64, 0u64);
                    for i in i0..i1 {
                        let w = ax.weight(ox, i);
                        let p = px[r0 + (sx + i) as usize];
                        sr += u64::from((p >> 16) & 0xFF) * w;
                        sg += u64::from((p >> 8) & 0xFF) * w;
                        sb += u64::from(p & 0xFF) * w;
                        sa += u64::from(p >> 24) * w;
                    }
                    ar += sr as u128 * wy;
                    ag += sg as u128 * wy;
                    ab += sb as u128 * wy;
                    aa += sa as u128 * wy;
                }
                // 四个通道同乘整层不透明度（255 时就是它们自己）。
                let a = scale_u8(((aa + norm / 2) / norm).min(255) as u8, alpha);
                if a != 0 {
                    let rgb = [
                        scale_u8(((ar + norm / 2) / norm).min(255) as u8, alpha),
                        scale_u8(((ag + norm / 2) / norm).min(255) as u8, alpha),
                        scale_u8(((ab + norm / 2) / norm).min(255) as u8, alpha),
                    ];
                    if a == 255 {
                        write_px(row, off, desc.pack_opaque(rgb[0], rgb[1], rgb[2]));
                    } else if has_alpha {
                        let dst_px = read_px(row, off);
                        let out = blend::premul(unpack_rgb(fmt, dst_px), rgb, a);
                        let out_a = blend::over_a((dst_px >> 24) as u8, a);
                        write_px(row, off, pack_rgba(fmt, out, out_a));
                    } else {
                        let out = blend::premul(unpack_rgb(fmt, read_px(row, off)), rgb, a);
                        write_px(row, off, pack_rgb(fmt, out));
                    }
                }
            } else {
                let (mut ar, mut ag, mut ab, mut ow) = (0u128, 0u128, 0u128, 0u128);
                for j in j0..j1 {
                    let wy = ay.weight(oy, j) as u128;
                    let r0 = (sy + j) as usize * sw as usize;
                    let (mut sr, mut sg, mut sb, mut sw_acc) = (0u64, 0u64, 0u64, 0u64);
                    for i in i0..i1 {
                        let p = px[r0 + (sx + i) as usize];
                        if p >> 24 != 0 {
                            let w = ax.weight(ox, i);
                            sw_acc += w;
                            sr += u64::from((p >> 16) & 0xFF) * w;
                            sg += u64::from((p >> 8) & 0xFF) * w;
                            sb += u64::from(p & 0xFF) * w;
                        }
                    }
                    ar += sr as u128 * wy;
                    ag += sg as u128 * wy;
                    ab += sb as u128 * wy;
                    ow += sw_acc as u128 * wy;
                }
                if ow > 0 && ow * 2 >= norm {
                    let r = ((ar + ow / 2) / ow).min(255) as u8;
                    let g = ((ag + ow / 2) / ow).min(255) as u8;
                    let b = ((ab + ow / 2) / ow).min(255) as u8;
                    put_row_a(desc, row, off, [r, g, b], alpha);
                }
            }
            off += 4;
            x += 1;
        }
        y += 1;
    }
}

/// 8 位覆盖率蒙版缩放着色（`Cmd::FillMaskScaled` 的回放臂）：`dw == mask.w && dh == mask.h`
/// 直走 [`fill_mask`] 逐像素恒等；否则按 [`ScaleAxis`] 采样覆盖率再走与 `fill_mask` 同款的
/// 混合臂（alpha 目标面走 `solid` + `over_a`，不透明目标面按 `mode` 走 `text`/`solid`）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn fill_mask_scaled(
    target: &mut [u8],
    desc: &TextureDesc,
    mask: &Mask<'_>,
    dx: i32,
    dy: i32,
    dw: u32,
    dh: u32,
    rgb: [u8; 3],
    mode: MaskBlend,
    clip: &Rect,
    alpha: u8,
) {
    if mask.w == 0 || mask.h == 0 || dw == 0 || dh == 0 {
        return;
    }
    if dw == mask.w && dh == mask.h {
        fill_mask(target, desc, mask, dx, dy, rgb, mode, clip, alpha);
        return;
    }
    let dw_i = i32::try_from(dw).unwrap_or(i32::MAX);
    let dh_i = i32::try_from(dh).unwrap_or(i32::MAX);
    let Some(vis) = Rect::new(dx, dy, dw_i, dh_i).intersect(clip) else {
        return;
    };
    let (ax, ay) = (ScaleAxis::new(mask.w, dw), ScaleAxis::new(mask.h, dh));
    let upsample_both = !ax.area && !ay.area;
    let norm = ax.total() as u128 * ay.total() as u128;
    let (fmt, stride, has_alpha) = (desc.format(), desc.stride(), desc.alpha());
    let (mw, opaque) = (mask.w as usize, desc.pack_opaque(rgb[0], rgb[1], rgb[2]));
    let row_bytes = vis.w as usize * 4;
    let (y_end, x_end) = (vis.y.saturating_add(vis.h), vis.x.saturating_add(vis.w));
    let mut y = vis.y;
    while y < y_end {
        let oy = (y - dy) as u32;
        let (j0, j1) = ay.span(oy);
        let base = y as usize * stride + vis.x as usize * 4;
        let row = &mut target[base..base + row_bytes];
        let mut off = 0usize;
        let mut x = vis.x;
        while x < x_end {
            let ox = (x - dx) as u32;
            let (i0, i1) = ax.span(ox);
            let cov = if upsample_both {
                let mut acc = 0u64;
                for j in j0..j1 {
                    let wy = ay.weight(oy, j);
                    let mrow = &mask.rows[j as usize * mw..j as usize * mw + mw];
                    let mut sc = 0u64;
                    for i in i0..i1 {
                        sc += u64::from(mrow[i as usize]) * ax.weight(ox, i);
                    }
                    acc += sc * wy;
                }
                ((acc + (1u64 << 31)) >> 32).min(255) as u8
            } else {
                let mut acc = 0u128;
                for j in j0..j1 {
                    let wy = ay.weight(oy, j) as u128;
                    let mrow = &mask.rows[j as usize * mw..j as usize * mw + mw];
                    let mut sc = 0u64;
                    for i in i0..i1 {
                        sc += u64::from(mrow[i as usize]) * ax.weight(ox, i);
                    }
                    acc += sc as u128 * wy;
                }
                ((acc + norm / 2) / norm).min(255) as u8
            };
            // 覆盖率乘整层不透明度（255 时就是它自己）——要在「全覆盖直写」之前，
            // 否则全覆盖的像素会绕过整层不透明度。
            let cov = scale_u8(cov, alpha);
            if cov == 255 {
                write_px(row, off, opaque);
            } else if cov != 0 {
                if has_alpha {
                    let p = read_px(row, off);
                    let out = blend::solid(unpack_rgb(fmt, p), rgb, cov);
                    let a = blend::over_a((p >> 24) as u8, cov);
                    write_px(row, off, pack_rgba(fmt, out, a));
                } else {
                    let dst = unpack_rgb(fmt, read_px(row, off));
                    let out = match mode {
                        MaskBlend::Text => blend::text(dst, rgb, cov),
                        MaskBlend::Shape => blend::solid(dst, rgb, cov),
                    };
                    write_px(row, off, pack_rgb(fmt, out));
                }
            }
            off += 4;
            x += 1;
        }
        y += 1;
    }
}
