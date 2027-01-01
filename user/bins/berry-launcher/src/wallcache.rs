//! wallcache —— B1 壁纸预缩放缓存（guest 渲染性能刀·壁纸绘制路径）。
//!
//! 动机（侦查案卷 guest-render-perf 路 fix_options 首条与壁纸成本账）：
//! 桌面壁纸叶是 135×240 rodata 静态源（appshell wallpaper.rs）以
//! SmoothArgb 双线性放大到视口（1088×1920）——实测 6.61ns/px ≈ 13.7ms/
//! 全帧（60Hz 预算 82%），且桌面页无底色、遮挡剔除只认实心 Rect 叶
//!（Icon/Text 恒不计遮挡源），翻页 damage 条内壁纸全量可见全量重算
//! ——正是显示体系设计「全帧 SmoothArgb 禁入每帧路径」所禁形态。本
//! 模块在 boot 期一次性把源双线性烘进全尺寸缓存，此后壁纸发射退化为
//! Argb 平拷贝（实测 0.8ns/px 量级）——主导成本 ÷8，像素逐位零漂移。
//!
//! 零漂移论证：烘焙直接复用 berry-gfx 生产光栅（Queue::submit +
//! ImageSrc::SmoothArgb + 全幅 pass）——即逐帧路径本来要跑的同一段
//! smooth_argb_blit（raster.rs），同源同几何同 clip；缓存经 Argb 回放
//! 时 r/g/b 通道原样进出 desc.format().pack，与 smooth 路径落笔像素
//! 逐位相同。纹理格式（Rgbx/Bgrx）pack 不携带 alpha 位，缓存像素经
//! 一遍 `|= 0xFF00_0000` 补笔满足 Argb 面 1-bit 透明键（A!=0 才落
//! 笔）；源全不透明（32400 px alpha 全 0xFF——boot 期运行时复验）⇒
//! smooth 臂每目标格四采样加权和 ≥252 ≥128 必落笔，盲 OR 不触未写格。
//!
//! 内存面取舍（全尺寸缓冲 1088×1920×4 ≈ 8.36MB 的预算核账）：三路
//! 分配里只有 VMO 路放得下——①heap-4m 堆 4MiB 装不下；②大 static
//! .bss 犯双禁：spawn 映幅帽 16MiB（berry-spawngeo ELF_MAP_MAX，现
//! launcher 映像 span 已 ~9.9MiB，+8.36MB 即穿帽拒启）+「elf2flat 物
//! 化 .bss」禁大 static 判例（icons 头注）；③VMO 三连（create/
//! commit/map）= pump 帧 VMO 同形先例——本进程已映射同尺寸 8.36MB
//! 帧 VMO，phone 档客机 256MiB 内存足容。映射位 = mmap VA 窗
//! [0x5000_0000,0x6000_0000) 内固定 +32MiB 防御位（pump FRAME_VA=
//! +16MiB 同款纪律，first-fit 底段 16MiB 留 libc mmap 零交叠）。
//!
//! 生命周期：缓存与壁纸源绑定——源不变即恒有效（桌面壁纸 v1 不热
//! 换）；监督重启 = 新进程重烘（一次性 ~13.7ms 可接受）。任何一步
//! 失败（self vmar gift 缺席/VMO 拒/几何拒/源含透明像素/submit 拒）
//! → 弃缓存整体降级回逐帧 SmoothArgb 原路径——三面全透传内层，行为
//! 与今日逐位一致 + 一行失败诊断（失败面 eprintln 惯例）。

use berry_appshell::recents::RECENTS_MAX;
use berry_appshell::thumb::{self, ShadowSpec};
use berry_gfx::cmd::{Cmd, Color, DisplayList, ImageSrc, ScaleMode};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use crate::gifts::self_vmar_h;
use berry_mmap::VMO_MAX;
use berry_sys::{
    berry_handle_close, berry_vmar_map, berry_vmar_unmap, berry_vmo_commit, berry_vmo_create,
    berry_vmo_read, Handle, RIGHT_READ, RIGHT_WRITE,
};
use berry_ui::{Coverage, IconSource};
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::OnceLock;

/// 缓存映射 VA（mmap VA 窗 [0x5000_0000,0x6000_0000) 内固定 +32MiB
/// ——pump.rs FRAME_VA=0x5100_0000（+16MiB）同款「与假想 first-fit
/// 分配零交叠」防御位；帧 VMO 区自 +16MiB 起 ≤+24MiB 的前提 = 页取整
/// 显示字节 ≤16MiB（w·h ≤ 4,194,304 px——对抗审查 P3 钉板：1088×1920
/// =2.09M 在域，未来大屏超此域时帧区可漫过 +32MiB 撞本位，bake 以
/// 16MiB 卫返 None 降级挡之）；底段 [0x5000_0000,0x5100_0000) 不相交；
/// 页对齐）。
const WALLCACHE_VA: usize = 0x5200_0000;
/// 多任务背景（预模糊压暗壁纸内容带）固定映射 VA（+80MiB，≤16MiB；避开 +48MiB 旧字库位与
/// +48MiB/+64MiB 系统字库 `svcmgr::fontgift::FONT_VA = 0x5300_0000`）。
const BLURCACHE_VA: usize = 0x5500_0000;
/// 多任务卡片缩略图池固定映射 VA（+112MiB，8 槽 × 2MiB = 16MiB，按槽按需预提交物理页；
/// +96MiB `0x5600_0000` 留给界面 SDK 透明系统墨面帧缓冲 `INK_FRAME_VA`）。
const THUMBCACHE_VA: usize = 0x5700_0000;
/// 每张缩略图槽位容量（2 MiB = 524,288 像素；大档 1/3 缩略图 384×582 ≈ 893 KiB 富余一倍）。
const THUMB_SLOT_BYTES: usize = 2 * 1024 * 1024;

/// 预模糊压暗壁纸的资源号（多任务切换器底图）：内容带、状态栏带、导航带三段。
pub const WALLPAPER_BLUR: u16 = 0xFF01;
pub const WALLPAPER_BLUR_TOP: u16 = 0xFF02;
pub const WALLPAPER_BLUR_BOT: u16 = 0xFF03;
/// 卡片缩略图资源号基址（`THUMB_RES_BASE + slot`，`slot < RECENTS_MAX`）。
pub const THUMB_RES_BASE: u16 = 0xFF10;

/// 缩略图 VMO 池状态（每槽独立一枚预提交并映射的 VMO，首用按槽懒建——内核 `vmar_map` 要求
/// eager VMO 映射前已全量提交；单槽 1MiB 覆盖 1/3 缩略图 ~893 KiB，未用槽零物理页）。
struct ThumbPool {
    mapped: [AtomicBool; RECENTS_MAX],
    w: [AtomicU32; RECENTS_MAX],
    h: [AtomicU32; RECENTS_MAX],
    cap: [AtomicUsize; RECENTS_MAX],
}

static THUMBS: ThumbPool = ThumbPool {
    mapped: [const { AtomicBool::new(false) }; RECENTS_MAX],
    w: [const { AtomicU32::new(0) }; RECENTS_MAX],
    h: [const { AtomicU32::new(0) }; RECENTS_MAX],
    cap: [const { AtomicUsize::new(0) }; RECENTS_MAX],
};

fn ensure_thumb_slot(slot: usize, need_bytes: usize) -> bool {
    if THUMBS.mapped[slot].load(Ordering::Acquire) {
        return THUMBS.cap[slot].load(Ordering::Relaxed) >= need_bytes;
    }
    let hv = self_vmar_h();
    if hv == 0 {
        return false;
    }
    // 首用按本槽实际需要页取整、加一档余量（至多 THUMB_SLOT_BYTES）一次提交并映射。
    let alloc_bytes = need_bytes.max(1024 * 1024).min(THUMB_SLOT_BYTES);
    let page_len = (alloc_bytes + 0xFFF) & !0xFFF;
    let mut vmo: Handle = 0;
    if berry_vmo_create(page_len as u64, 0, &mut vmo) != 0 || vmo == 0 {
        return false;
    }
    if berry_vmo_commit(vmo, 0, page_len as u64) != 0 {
        let _ = berry_handle_close(vmo);
        return false;
    }
    let want_va = THUMBCACHE_VA + slot * THUMB_SLOT_BYTES;
    let mut va = want_va;
    if berry_vmar_map(hv, 0, vmo, 0, &mut va, page_len, RIGHT_READ | RIGHT_WRITE) != 0 || va != want_va {
        if va != want_va && va != 0 {
            let _ = berry_vmar_unmap(hv, va, page_len);
        }
        let _ = berry_handle_close(vmo);
        return false;
    }
    THUMBS.cap[slot].store(page_len, Ordering::Relaxed);
    THUMBS.mapped[slot].store(true, Ordering::Release);
    true
}

/// 从 wmd 返回的应用帧缓冲只读 VMO 句柄流式采样，把带圆角和投影的 1/3 预乘 ARGB 缩略图
/// 写进槽 `slot`；成功返 `true` 并记下槽尺寸（`IconSource` 随即可画）。不留存也不关闭 `src_vmo`。
pub fn thumb_capture(
    slot: usize,
    src_vmo: Handle,
    src_stride: usize,
    crop: (u32, u32, u32, u32),
    card_w: u32,
    card_h: u32,
    radius: u32,
) -> bool {
    if slot >= RECENTS_MAX || src_vmo == 0 {
        return false;
    }
    let shadow = ShadowSpec::CARD_DEFAULT;
    let (img_w, img_h, _, _) = thumb::card_dims(card_w, card_h, 1, shadow);
    let px_n = match (img_w as usize).checked_mul(img_h as usize) {
        Some(n) if n > 0 => n,
        _ => return false,
    };
    let need_bytes = match px_n.checked_mul(4) {
        Some(b) if b <= THUMB_SLOT_BYTES => (b + 0xFFF) & !0xFFF,
        _ => return false,
    };
    if !ensure_thumb_slot(slot, need_bytes) {
        return false;
    }
    let slot_off = slot * THUMB_SLOT_BYTES;
    let x_off = (crop.0 as usize).saturating_mul(4);
    // SAFETY: [THUMBCACHE_VA + slot_off, +need_bytes) 已由 ensure_thumb_slot 预提交并映射；
    // 启动器主循环单线程写、随后在 render_frame 里只读，无数据竞争。
    let dst = unsafe { core::slice::from_raw_parts_mut((THUMBCACHE_VA + slot_off) as *mut u32, px_n) };
    let ok = thumb::downsample_card_rows(crop, card_w, card_h, radius, shadow, dst, |abs_y, row| {
        let off = (abs_y as u64) * (src_stride as u64) + (x_off as u64);
        berry_vmo_read(src_vmo, row.as_mut_ptr(), off, row.len()) == 0
    });
    if ok {
        THUMBS.w[slot].store(img_w, Ordering::Relaxed);
        THUMBS.h[slot].store(img_h, Ordering::Relaxed);
    } else {
        THUMBS.w[slot].store(0, Ordering::Relaxed);
        THUMBS.h[slot].store(0, Ordering::Relaxed);
    }
    ok
}

/// 清空全部缩略图槽位标记（退回桌面时调用，映射留作下次复用）。
pub fn thumb_clear_all() {
    for s in 0..RECENTS_MAX {
        THUMBS.w[s].store(0, Ordering::Relaxed);
        THUMBS.h[s].store(0, Ordering::Relaxed);
    }
}

fn thumb_slot_of(id: u16) -> Option<usize> {
    if id >= THUMB_RES_BASE && (id - THUMB_RES_BASE) < RECENTS_MAX as u16 {
        Some((id - THUMB_RES_BASE) as usize)
    } else {
        None
    }
}

/// 烘好的全尺寸壁纸面（boot 单线程写毕后进程终身只读——经
/// IconSource 共享引用消费，无再写面）。
struct WallCache {
    w: u32,
    h: u32,
    px: &'static [u32],
}

/// 装饰供件：壁纸、预模糊壁纸与卡片缩略图由缓存面供给，其余 id 原样透传内层（appshell
/// ShellIcons）；缩略图槽位声明预乘 ARGB（走 `PremulArgb` / `PremulScaledArgb`）。
struct WallpaperCacheSource {
    inner: &'static dyn IconSource,
    cache: Option<WallCache>,
}

/// 一次滤完整张壁纸；三段只引用不同的连续行，旋转或栏高变化不再分配 VMO。
static BLUR: OnceLock<Option<WallCache>> = OnceLock::new();
// 桌面单线程建树时发布切线，消费期不改。像素只读，旧帧借用的切片始终有效。
static BLUR_ROWS: AtomicU64 = AtomicU64::new(0);

fn blur_rows(src_h: u32, vp_h: u32, top: u32, content: u32) -> Option<u64> {
    let bottom = top.checked_add(content)?;
    if vp_h == 0 || bottom > vp_h || content == 0 { return None; }
    // 和桌面清晰壁纸相同的整幅映射。两条相邻带共用一条切线，不分别四舍五入高度。
    let line = |y| (u64::from(y) * u64::from(src_h) + u64::from(vp_h / 2)) / u64::from(vp_h);
    let (a, b) = (line(top), line(bottom));
    (a < b).then_some((a << 32) | b)
}

fn blur_slice(c: &WallCache, cuts: u64, id: u16) -> Option<WallCache> {
    let (a, b) = ((cuts >> 32) as u32, cuts as u32);
    if a >= b || b > c.h || c.w == 0 { return None; }
    let (start, end) = match id {
        WALLPAPER_BLUR_TOP => (0, a),
        WALLPAPER_BLUR => (a, b),
        WALLPAPER_BLUR_BOT => (b, c.h),
        _ => return None,
    };
    if start == end { return None; }
    let row = |y: u32| (y as usize).checked_mul(c.w as usize);
    Some(WallCache { w: c.w, h: end - start, px: c.px.get(row(start)?..row(end)?)? })
}

/// 只在允许模糊时调用。无效的临时几何不得耗掉首次烘焙机会。
pub fn ensure_blur_band(vp_h: u32, top: u32, content: u32) -> bool {
    let Some(sharp) = SHARP.get() else { return false };
    let Some(cuts) = blur_rows(sharp.h, vp_h, top, content) else { return false };
    if BLUR.get_or_init(|| bake_blur(sharp)).is_none() { return false; }
    BLUR_ROWS.store(cuts, Ordering::Release);
    true
}

pub fn blur_bands_ready() -> bool {
    blur_cache_of(WALLPAPER_BLUR_TOP).flatten().is_some()
        && blur_cache_of(WALLPAPER_BLUR_BOT).flatten().is_some()
}

/// 清晰壁纸缓存（boot 烘好后的只读面；底图懒烘时从这里取源）。
static SHARP: OnceLock<WallCache> = OnceLock::new();

impl IconSource for WallpaperCacheSource {
    fn dims(&self, id: u16) -> Option<(u32, u32)> {
        if let (Some(c), true) = (&self.cache, id == crate::icons::WALLPAPER) {
            return Some((c.w, c.h));
        }
        if let Some(b) = blur_cache_of(id) {
            return b.filter(|b| b.h > 0).map(|b| (b.w, b.h));
        }
        if let Some(s) = thumb_slot_of(id) {
            let (w, h) = (THUMBS.w[s].load(Ordering::Relaxed), THUMBS.h[s].load(Ordering::Relaxed));
            if w > 0 && h > 0 && THUMBS.mapped[s].load(Ordering::Acquire) {
                return Some((w, h));
            }
            return None;
        }
        self.inner.dims(id)
    }

    fn pixels(&self, id: u16) -> Option<&[u32]> {
        if let (Some(c), true) = (&self.cache, id == crate::icons::WALLPAPER) {
            return Some(c.px);
        }
        if let Some(b) = blur_cache_of(id) {
            return b.filter(|b| b.h > 0).map(|b| b.px);
        }
        if let Some(s) = thumb_slot_of(id) {
            let (w, h) = (THUMBS.w[s].load(Ordering::Relaxed), THUMBS.h[s].load(Ordering::Relaxed));
            if w > 0 && h > 0 && THUMBS.mapped[s].load(Ordering::Acquire) {
                let n = (w as usize).saturating_mul(h as usize);
                if n * 4 <= THUMBS.cap[s].load(Ordering::Relaxed) {
                    // SAFETY: 该槽已映射且提交，paint 期只读访问。
                    return Some(unsafe {
                        core::slice::from_raw_parts((THUMBCACHE_VA + s * THUMB_SLOT_BYTES) as *const u32, n)
                    });
                }
            }
            return None;
        }
        self.inner.pixels(id)
    }

    fn coverage(&self, id: u16, w: u32, h: u32) -> Option<Coverage<'_>> {
        if blur_cache_of(id).is_some() || thumb_slot_of(id).is_some() {
            return None;
        }
        self.inner.coverage(id, w, h)
    }

    fn coverage_nearest(&self, id: u16, w: u32, h: u32) -> Option<(Coverage<'_>, u32, u32)> {
        if blur_cache_of(id).is_some() || thumb_slot_of(id).is_some() {
            return None;
        }
        self.inner.coverage_nearest(id, w, h)
    }

    fn smooth_scale(&self, id: u16) -> bool {
        if blur_cache_of(id).is_some() {
            return false;
        }
        self.inner.smooth_scale(id)
    }

    fn premultiplied(&self, id: u16) -> bool {
        if thumb_slot_of(id).is_some() {
            return true;
        }
        if blur_cache_of(id).is_some() {
            return false;
        }
        self.inner.premultiplied(id)
    }

    fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_views_follow_reflow_without_copying_or_crossing_seams() {
        static PX: [u32; 48] = [0; 48];
        let full = WallCache { w: 4, h: 12, px: &PX };
        for (h, top, content) in [(12, 2, 8), (12, 3, 8), (21, 5, 13), (9, 2, 6)] {
            let cuts = blur_rows(full.h, h, top, content).unwrap();
            let mut cursor = 0;
            for id in [WALLPAPER_BLUR_TOP, WALLPAPER_BLUR, WALLPAPER_BLUR_BOT] {
                let band = blur_slice(&full, cuts, id).unwrap();
                assert_eq!(band.px.as_ptr(), PX[cursor..].as_ptr());
                assert_eq!(band.px.len(), (band.w * band.h) as usize);
                cursor += band.px.len();
            }
            assert_eq!(cursor, PX.len());
        }
        assert_eq!(blur_rows(12, 0, 0, 0), None);
        assert_eq!(blur_rows(12, 10, u32::MAX, 1), None);
        assert_eq!(blur_rows(12, 1000, 0, 1), None);
        assert!(blur_slice(&full, 13, WALLPAPER_BLUR).is_none());
        assert!(blur_slice(&full, 12, WALLPAPER_BLUR_TOP).is_none());
    }

    /// 内层供件：id 7 的 2×2 符号蒙版，没有像素面。
    struct Inner;

    static ROWS: [u8; 4] = [255, 128, 0, 255];
    static INNER: Inner = Inner;

    impl IconSource for Inner {
        fn dims(&self, id: u16) -> Option<(u32, u32)> {
            (id == 7).then_some((2, 2))
        }
        fn pixels(&self, _id: u16) -> Option<&[u32]> {
            None
        }
        fn coverage(&self, id: u16, w: u32, h: u32) -> Option<Coverage<'_>> {
            (id == 7 && w == 2 && h == 2).then_some(Coverage { ox: 0, oy: 0, w, h, rows: &ROWS })
        }
        fn premultiplied(&self, _id: u16) -> bool {
            true
        }
    }

    /// 装饰层只换壁纸 id，其余 id 的每一种像素面查询都原样透传内层——漏透传
    /// 一种（如符号蒙版），屏条与状态栏的符号在客机上就整枚消失。
    #[test]
    fn decorator_forwards_every_pixel_face() {
        let wrapped = WallpaperCacheSource { inner: &INNER, cache: None };
        assert_eq!(wrapped.dims(7), Some((2, 2)));
        assert!(wrapped.pixels(7).is_none());
        assert_eq!(wrapped.coverage(7, 2, 2).map(|c| (c.w, c.h, c.rows)), Some((2, 2, &ROWS[..])));
        assert!(wrapped.coverage(7, 4, 4).is_none());
        assert!(wrapped.premultiplied(7));
        assert!(wrapped.premultiplied(THUMB_RES_BASE));
        assert!(!wrapped.is_empty());
    }
}

/// boot 期装配（main 单次，`ui.set_icon_source` 消费位）：内层供件包壁纸缓存装饰层并当场
/// 烘清晰壁纸；多任务底图不在这里烘（[`ensure_blur_band`] 首次开切换器时才烘，不占开机链）。
pub fn wrap(inner: &'static dyn IconSource, vp_w: u32, vp_h: u32) -> &'static dyn IconSource {
    let cache = bake(inner, vp_w, vp_h);
    if cache.is_none() {
        elog!("launcher: wallpaper cache degraded -- per-frame smooth scale");
    }
    if let Some(c) = cache.as_ref() {
        let _ = SHARP.set(WallCache { w: c.w, h: c.h, px: c.px });
    }
    Box::leak(Box::new(WallpaperCacheSource { inner, cache }))
}

/// 外层 None 表示非模糊资源；内层 None 表示该带为空或降级。
fn blur_cache_of(id: u16) -> Option<Option<WallCache>> {
    if !matches!(id, WALLPAPER_BLUR | WALLPAPER_BLUR_TOP | WALLPAPER_BLUR_BOT) { return None; }
    Some(BLUR.get().and_then(Option::as_ref).and_then(|c| {
        blur_slice(c, BLUR_ROWS.load(Ordering::Acquire), id)
    }))
}

/// 多任务底图的压暗（[`thumb::blur_wallpaper_in_place`] 的分子、分母）：壁纸虚化后亮度留 75%。iOS 实测
/// 多任务界面把壁纸压暗到 75%（2026-12-05 调研；此前这里压到 52%，比 iOS 暗二十多个百分点）。
const BLUR_DARKEN: (u32, u32) = (75, 100);

/// 固定 +80..96MiB 映射窗；整幅只滤一次，三段的接缝不再独立采样。
fn bake_blur(sharp: &WallCache) -> Option<WallCache> {
    let (w, h) = (sharp.w, sharp.h);
    if w < 8 || h < 16 { return None; }
    let px_count = u64::from(w) * u64::from(h);
    let page_len = usize::try_from(px_count.checked_mul(4)?.checked_add(4095)?).ok()? & !4095;
    if page_len > (16 * 1024 * 1024).min(VMO_MAX) || px_count as usize > sharp.px.len() { return None; }
    let va_want = BLURCACHE_VA;
    let (bw, bh) = ((w / 4).max(8), (h / 4).max(16));
    let len = (bw as usize).checked_mul(bh as usize)?;
    let mut small = Vec::new();
    small.try_reserve_exact(len).ok()?;
    for by in 0..bh as usize {
        let row = (by * h as usize / bh as usize) * w as usize;
        for bx in 0..bw as usize {
            small.push(sharp.px[row + bx * w as usize / bw as usize]);
        }
    }
    let radius = if w >= 600 { 4 } else { 3 };
    if !thumb::blur_wallpaper_in_place(&mut small, bw, bh, radius, BLUR_DARKEN.0, BLUR_DARKEN.1) {
        return None;
    }
    let desc = TextureDesc::new(w as usize, h as usize, (w as usize) * 4, TextureFormat::Rgbx).ok()?;
    let mut dl = DisplayList::new();
    dl.push(Cmd::DrawImage {
        src: ImageSrc::SmoothArgb { sw: bw, sh: bh, dw: w, dh: h, px: &small },
        x: 0,
        y: 0,
        fg: Color { r: 0, g: 0, b: 0 },
        bg: None,
    })
    .ok()?;
    let pass = PassDescriptor::new(LoadOp::Load, StoreOp::Store, None);

    let hv = self_vmar_h();
    if hv == 0 {
        return None;
    }
    let mut vmo: Handle = 0;
    if berry_vmo_create(page_len as u64, 0, &mut vmo) != 0 || vmo == 0 {
        return None;
    }
    if berry_vmo_commit(vmo, 0, page_len as u64) != 0 {
        let _ = berry_handle_close(vmo);
        return None;
    }
    let mut va = va_want;
    if berry_vmar_map(hv, 0, vmo, 0, &mut va, page_len, RIGHT_READ | RIGHT_WRITE) != 0 || va != va_want {
        if va != va_want && va != 0 {
            let _ = berry_vmar_unmap(hv, va, page_len);
        }
        let _ = berry_handle_close(vmo);
        return None;
    }
    // SAFETY: [va, +page_len) 刚映射并提交，boot 单线程写毕后终身只读。
    let submitted = unsafe {
        let buf = core::slice::from_raw_parts_mut(va as *mut u8, page_len);
        Queue::new().submit(&dl, buf, &desc, &pass).is_ok()
    };
    if !submitted {
        let _ = berry_vmar_unmap(hv, va, page_len);
        let _ = berry_handle_close(vmo);
        return None;
    }
    unsafe {
        let px = core::slice::from_raw_parts_mut(va as *mut u32, px_count as usize);
        for p in px.iter_mut() {
            *p |= 0xFF00_0000;
        }
    }
    let px: &'static [u32] =
        unsafe { core::slice::from_raw_parts(va as *const u32, px_count as usize) };
    Some(WallCache { w, h, px })
}

/// 一次性烘焙：壁纸源（135×240 rodata，经内层供件取）双线性放大到
/// 视口几何的 VMO 映射面（横屏真机档先按 `scene::wallpaper_cover_crop` 取源的中段）。任何一步失败 → None
/// （调用方降级）。
fn bake(inner: &dyn IconSource, vp_w: u32, vp_h: u32) -> Option<WallCache> {
    // 几何先验：TextureDesc 拒面下界（w≥8/h≥16）+ 单 VMO 帽镜像
    //（berry-mmap VMO_MAX=32MiB——libc 侧保守镜像；内核 VMO_MAX_SIZE
    // 自 A1-2 起为 128MiB，镜像漂移本体另开小刀统一）。
    if vp_w < 8 || vp_h < 16 {
        return None;
    }
    let px_count = (vp_w as u64) * (vp_h as u64);
    let byte_len = px_count.checked_mul(4)?;
    if byte_len > VMO_MAX as u64 {
        return None;
    }
    let page_len = ((byte_len + 0xFFF) & !0xFFF) as usize;
    // 源面经内层供件取（dims×pixels 恰长由 submit 期硬门复验）。
    let (sw, sh) = inner.dims(crate::icons::WALLPAPER)?;
    let src = inner.pixels(crate::icons::WALLPAPER)?;
    // 全覆盖先验：源含透明像素则弃缓存保原路径。
    if src.iter().any(|p| p >> 24 == 0) {
        return None;
    }
    // 帧区让位卫（VA 注的像素域前提执法——超域即降级，防未来大屏帧
    // VMO 漫过 +32MiB 撞本位）。
    if page_len > 16 * 1024 * 1024 {
        return None;
    }
    // 全部横屏显示走光栅单源缩放模式 `ScaleMode::Cover`（按盖住取源中段不拉伸）；
    // 竖屏走既有 `SmoothArgb`（逐字节零漂移）。
    let spec = berry_guiproto::display_spec(vp_w, vp_h);
    let img_src = if spec.landscape {
        ImageSrc::fitted(sw, sh, vp_w, vp_h, src, ScaleMode::Cover, false)?.0
    } else {
        ImageSrc::SmoothArgb { sw, sh, dw: vp_w, dh: vp_h, px: src }
    };
    // 光栅件先构（纯构造零副作用——对抗审查 P2：desc/dl/pass 的 .ok()?
    // 失败口必须位于任何内核对象创建之前，使映射窗内唯一失败口=submit，
    // 该口已有 unmap+close 回滚）。fg/bg 对 ARGB 面不适用（cmd.rs 变体注）。
    let desc = TextureDesc::new(vp_w as usize, vp_h as usize, vp_w as usize * 4, TextureFormat::Rgbx)
        .ok()?;
    let mut dl = DisplayList::new();
    dl.push(Cmd::DrawImage {
        src: img_src,
        x: 0,
        y: 0,
        fg: Color { r: 0, g: 0, b: 0 },
        bg: None,
    })
    .ok()?;
    let pass = PassDescriptor::new(LoadOp::Load, StoreOp::Store, None); // 无 dirty = 全幅 clip：整格必写
    // VMO 三连（pump 帧 VMO 同形）：create→commit→map @固定防御位。
    let hv = self_vmar_h();
    if hv == 0 {
        return None; // 无自 vmar gift（老 spawn 面）——mmap 系同拒面
    }
    let mut vmo: Handle = 0;
    if berry_vmo_create(page_len as u64, 0, &mut vmo) != 0 || vmo == 0 {
        return None;
    }
    if berry_vmo_commit(vmo, 0, page_len as u64) != 0 {
        let _ = berry_handle_close(vmo);
        return None;
    }
    let mut va = WALLCACHE_VA;
    if berry_vmar_map(hv, 0, vmo, 0, &mut va, page_len, RIGHT_READ | RIGHT_WRITE) != 0
        || va != WALLCACHE_VA
    {
        // 失败形 A（map 拒）= 零映射直接 close；形 B（成功但落位 ≠ 请求
        // 位）= 按已映口径回滚（对抗审查 P3：映射中 VMO 直接 close 撞
        // -EBUSY 拒面——mmap.rs:190 同款先 unmap 后 close）。
        if va != WALLCACHE_VA && va != 0 {
            let _ = berry_vmar_unmap(hv, va, page_len);
        }
        let _ = berry_handle_close(vmo);
        return None;
    }
    // SAFETY: [WALLCACHE_VA, +page_len) 刚由 vmar_map 落位且整段已
    // commit（内核逐页出页清零——mmap.rs 匿名档同语义）；boot 单线程
    // 独占写窗。submit 失败 = 先验后写零笔迹，回滚映射即可。
    let submitted = unsafe {
        let buf: &mut [u8] = core::slice::from_raw_parts_mut(va as *mut u8, page_len);
        Queue::new().submit(&dl, buf, &desc, &pass).is_ok()
    };
    if !submitted {
        let _ = berry_vmar_unmap(hv, va, page_len);
        let _ = berry_handle_close(vmo);
        return None;
    }
    // alpha 补笔：Rgbx pack = r<<16|g<<8|b 无 alpha 位 → Argb 1-bit
    // 键要求 A!=0；全不透明源下 smooth 每格必写（模块头论证），盲 OR
    // 恰等价。px_count ≤ 映射段长（页取整尾零不触）。
    // SAFETY: 同上映射窗，boot 单线程独占。
    unsafe {
        let px: &mut [u32] = core::slice::from_raw_parts_mut(va as *mut u32, px_count as usize);
        for p in px.iter_mut() {
            *p |= 0xFF00_0000;
        }
    }
    // 冻结为进程终身只读面（pump 帧 VMO 同款纪律：永不 unmap/close，
    // 映射与句柄随进程终局回收——close 映射中 VMO 亦会被 -EBUSY 拒）。
    // SAFETY: 指针来自存续整个进程生命的映射；boot 单线程写窗已闭，
    // 此后只读共享。
    let px: &'static [u32] =
        unsafe { core::slice::from_raw_parts(va as *const u32, px_count as usize) };
    Some(WallCache { w: vp_w, h: vp_h, px })
}
