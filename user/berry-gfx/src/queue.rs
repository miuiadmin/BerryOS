//! 命令队列（六件套的回放半边）：[`Queue::submit`] = soft 光栅核的
//! 唯一执行入口——把 pass 当**屏障照跑**（语义不特化，六件套 ①纪律）：
//!
//! 1. **先验后写**：缓冲长度 / dirty 合法性 / blit 源界 / 图像位与蒙版
//!    恰长四道拒面全过才动笔（出错零半执行面——目标缓冲不留半个 pass 的
//!    笔迹）；
//! 2. `load_op`（Clear 只铺 dirty ∩ 纹理界；Load 不动）；
//! 3. 逐命令回放（全部裁剪到 纹理界 ∩ dirty 区——dirty 区外结构性
//!    不可触碰）；
//! 4. `Present` no-op（soft = 整帧已直写；flip 留位）。
//!
//! v1 soft 单队列零内态（`Queue` 单元结构——API 形态锚点）；真后端
//! （virtio-gpu）双队列/异步提交留后续刀，接口面不变。
//!
//! # 透明底清屏（alpha 目标面，add-only）
//!
//! `LoadOp::Clear { r, g, b }` 在两种面上都清成**不透明**纯色（alpha 目标面
//! A = 255）。把 alpha 目标面清成全零透明的入口是 [`Queue::clear_transparent`]
//! （只清）与 [`Queue::submit_clear_transparent`]（先验后清屏再回放——与
//! `submit` 同一套四道拒面与裁剪环，出错零落笔）；两者都按 `dirty` 裁剪、
//! 不碰行尾 padding。`LoadOp` 枚举与 `submit` 的既有调用面零变化。
//!
//! # 整层不透明度（回放态，add-only）
//!
//! [`Cmd::SetAlpha`] 改回放环里的一格透明度（初值 255），之后的落笔命令带着
//! 当前的值进 `raster::exec`——255 时各核走原来的代码，逐字节不变。它是整个
//! 回放的全局态：裁剪段的压栈出栈、damage 的分段都不恢复它，录了不到 255 的
//! 值就要自己录回 255。清屏不受它影响（清屏在逐命令回放之前）。

use crate::cmd::{Cmd, DisplayList, ImageSrc, Rect};
use crate::color::{DescError, TextureDesc};
use crate::pass::{LoadOp, PassDescriptor};
use crate::raster;

/// 裁剪栈深度帽（波 2 横向原语④）：paint 侧嵌套 clip 容器的回放栈。
/// UI 树嵌套裁剪（Scroll 内 Refresh 等）常态 ≤ 3 层；8 = 两倍余量。
/// 超帽 push 折 no-op（保守：保持现 clip 不再收窄——多画不少画）。
const CLIP_STACK_MAX: usize = 8;

/// submit 拒面（全部先验后写——见模块头）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubmitError {
    /// 目标缓冲过小（`TextureDesc::check_buf` 第四拒面执法点；
    /// need/got 随错携带供诊断行直打）。
    BufferTooSmall { need: usize, got: usize },
    /// dirty 矩形负宽/高（零字节落笔即拒）。
    BadDirtyRect,
    /// Blit 源区越纹理界（`index` = 命令序号）。源区必须**整区**在界内
    /// ——半出界裁剪源 = 静默改语义，禁；零尺寸源恒放行（空操作）。
    BlitSrcOutOfBounds { index: usize },
    /// DrawImage 位图畸形（`index` = 命令序号）。两族恰长铁律：
    /// `ImageSrc::Bits` 字面构造绕过 `GlyphBits::new` 的，`rows.len() !=
    /// h * 行字节`（短行 = 越界位静默错位、长行 = 尾字节静默丢弃）；
    /// `ImageSrc::Argb/ScaledArgb` 源像素恰长破裂（同族先验——短切片缺像素、
    /// 长切片尾随静默丢，两者都禁）。图标槽位面不在此门（实现契约 +
    /// `bit()`/`get()` 防御采样兜）。
    ImagePixelMismatch { index: usize },
    /// FillMask 蒙版畸形（`index` = 命令序号）：`mask.rows.len() != w·h`
    /// （同族恰长先验——与 `ImagePixelMismatch` 分列，诊断行能直接点名
    /// 蒙版面）。u64 中转算 `w·h`，巨参手搓在乘法上无溢出假象。
    MaskPixelMismatch { index: usize },
}

/// 回放起始清屏模式（内部收口：`submit` 与透明清屏入口共用同一套先验与回放环）。
enum ClearMode {
    Load,
    Opaque { r: u8, g: u8, b: u8 },
    Transparent,
}

/// 命令队列（soft 后端：submit = 同步整列表回放，无内态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Queue;

impl Queue {
    pub fn new() -> Queue {
        Queue
    }

    /// 回放一个显示列表到目标纹理（pass 屏障语义——模块头四步）。
    /// `LoadOp::Clear { r, g, b }` 在 alpha 目标面上清成不透明纯色（A = 255），
    /// 在不透明目标面上保留字节写 0。
    pub fn submit<'a>(
        &mut self,
        dl: &DisplayList<'a>,
        target: &mut [u8],
        desc: &TextureDesc,
        pass: &PassDescriptor,
    ) -> Result<(), SubmitError> {
        let clear = match pass.load_op {
            LoadOp::Clear { r, g, b } => ClearMode::Opaque { r, g, b },
            LoadOp::Load => ClearMode::Load,
        };
        self.submit_inner(dl, target, desc, clear, pass.dirty)
    }

    /// 透明底清屏：把 `dirty ∩ 纹理界`（`None` = 整帧）清成全零（0x0000_0000，
    /// alpha 目标面即全透明 `(0, 0, 0, 0)`），脏区外与行尾 padding 一字节不碰；
    /// 缓冲不足或非法 `dirty` 先验即拒（零落笔）。对不透明目标面等价于
    /// `LoadOp::Clear { r: 0, g: 0, b: 0 }`（全零像素的保留字节本就恒 0）。
    pub fn clear_transparent(
        &mut self,
        target: &mut [u8],
        desc: &TextureDesc,
        dirty: Option<Rect>,
    ) -> Result<(), SubmitError> {
        if let Err(DescError::BufferTooSmall { need, got }) = desc.check_buf(target.len()) {
            return Err(SubmitError::BufferTooSmall { need, got });
        }
        if let Some(d) = &dirty {
            if !d.is_valid() {
                return Err(SubmitError::BadDirtyRect);
            }
        }
        let frame = Rect::new(0, 0, desc.w() as i32, desc.h() as i32);
        let base_clip = match dirty {
            Some(d) => d.intersect(&frame).unwrap_or(Rect::new(0, 0, 0, 0)),
            None => frame,
        };
        raster::clear_transparent(target, desc, &base_clip);
        Ok(())
    }

    /// 透明底清屏并原子回放显示列表：先验四道拒面（出错零落笔，不留已清屏的
    /// 半执行面），再把 `dirty ∩ 纹理界` 清成全零透明，随后按同一 `dirty` 裁剪
    /// 逐命令回放 `dl`。用于 alpha 目标面（如状态栏/导航带墨面）的一趟重绘。
    pub fn submit_clear_transparent<'a>(
        &mut self,
        dl: &DisplayList<'a>,
        target: &mut [u8],
        desc: &TextureDesc,
        dirty: Option<Rect>,
    ) -> Result<(), SubmitError> {
        self.submit_inner(dl, target, desc, ClearMode::Transparent, dirty)
    }

    fn submit_inner<'a>(
        &mut self,
        dl: &DisplayList<'a>,
        target: &mut [u8],
        desc: &TextureDesc,
        clear: ClearMode,
        dirty: Option<Rect>,
    ) -> Result<(), SubmitError> {
        // —— 先验后写：四道拒面（零半执行面）——
        // 第四拒面：check_buf 只可能返 BufferTooSmall（其余变体在
        // TextureDesc::new / new_alpha 构造期已拦，字段私有不可绕）。
        if let Err(DescError::BufferTooSmall { need, got }) = desc.check_buf(target.len()) {
            return Err(SubmitError::BufferTooSmall { need, got });
        }
        if let Some(d) = &dirty {
            if !d.is_valid() {
                return Err(SubmitError::BadDirtyRect);
            }
        }
        for (i, cmd) in dl.iter().enumerate() {
            match cmd {
                Cmd::Blit { src, .. } => {
                    if !blit_src_in_frame(src, desc) {
                        return Err(SubmitError::BlitSrcOutOfBounds { index: i });
                    }
                }
                // 图像位恰长硬门：Bits 面 = 行字节公式（行字节公式单一
                // 事实源 = GlyphBits::row_bytes——与构造口同一算式，两处
                // 手写必漂，恰长门与权威门执法的必须是同一条律）；Argb
                // 面 = px.len() == w*h（u64 中转——u32×u32 恒可算，巨参
                // 手搓在乘法上无溢出假象）。图标槽位面不在此门（实现
                // 契约 + `bit()` 防御采样兜）。
                Cmd::DrawImage { src: ImageSrc::Bits(b), .. } => {
                    let expect = b.row_bytes().checked_mul(b.h);
                    if !matches!(expect, Some(n) if n == b.rows.len()) {
                        return Err(SubmitError::ImagePixelMismatch { index: i });
                    }
                }
                Cmd::DrawImage { src: ImageSrc::Argb { w, h, px }, .. } => {
                    if (*w as u64) * (*h as u64) != px.len() as u64 {
                        return Err(SubmitError::ImagePixelMismatch { index: i });
                    }
                }
                Cmd::DrawImage {
                    src:
                    ImageSrc::ScaledArgb { sw, sh, dw, dh, px }
                    | ImageSrc::SmoothArgb { sw, sh, dw, dh, px },
                    ..
                } => {
                    if *sw == 0
                        || *sh == 0
                        || *dw == 0
                        || *dh == 0
                        || (*sw as u64) * (*sh as u64) != px.len() as u64
                    {
                        return Err(SubmitError::ImagePixelMismatch { index: i });
                    }
                }
                Cmd::DrawImage { src: ImageSrc::PremulArgb { w, h, px }, .. } => {
                    if (*w as u64) * (*h as u64) != px.len() as u64 {
                        return Err(SubmitError::ImagePixelMismatch { index: i });
                    }
                }
                Cmd::DrawImage { src: ImageSrc::PremulScaledArgb { sw, sh, dw, dh, px }, .. } => {
                    if *sw == 0
                        || *sh == 0
                        || *dw == 0
                        || *dh == 0
                        || (*sw as u64) * (*sh as u64) != px.len() as u64
                    {
                        return Err(SubmitError::ImagePixelMismatch { index: i });
                    }
                }
                Cmd::DrawImage {
                    src: ImageSrc::RectArgb { sw, sh, sx, sy, cw, ch, dw, dh, px, .. },
                    ..
                } => {
                    if *sw == 0
                        || *sh == 0
                        || *cw == 0
                        || *ch == 0
                        || *dw == 0
                        || *dh == 0
                        || (*sw as u64) * (*sh as u64) != px.len() as u64
                        || (*sx as u64) + (*cw as u64) > *sw as u64
                        || (*sy as u64) + (*ch as u64) > *sh as u64
                    {
                        return Err(SubmitError::ImagePixelMismatch { index: i });
                    }
                }
                Cmd::FillMask { mask, .. } | Cmd::FillMaskScaled { mask, .. } => {
                    if (mask.w as u64) * (mask.h as u64) != mask.rows.len() as u64 {
                        return Err(SubmitError::MaskPixelMismatch { index: i });
                    }
                }
                Cmd::FillMasks { masks, bytes, .. } => {
                    // 每条记录的 w·h 字节都要整段落在 bytes 里（u64 中转——巨参
                    // 不在加法上溢出成假小值）；空记录不读字节。
                    for m in masks.iter() {
                        if !m.is_empty() && u64::from(m.off) + m.len() as u64 > bytes.len() as u64 {
                            return Err(SubmitError::MaskPixelMismatch { index: i });
                        }
                    }
                }
                Cmd::DrawImage { .. } => {}
                _ => {}
            }
        }

        // —— 屏障照跑：clip = 纹理界 ∩ dirty 区（None = 整帧）——
        let frame = Rect::new(0, 0, desc.w() as i32, desc.h() as i32);
        let base_clip = match dirty {
            Some(d) => d.intersect(&frame).unwrap_or(Rect::new(0, 0, 0, 0)),
            None => frame,
        };

        // load_op：Opaque 只铺 base_clip（alpha 目标面 A=255，不透明面保留字节=0）；
        // Transparent 清 base_clip 为全零；Load 不动。
        match clear {
            ClearMode::Opaque { r, g, b } => {
                let px = desc.pack_opaque(r, g, b);
                raster::fill_rect(target, desc, &base_clip, px, &base_clip);
            }
            ClearMode::Transparent => {
                raster::clear_transparent(target, desc, &base_clip);
            }
            ClearMode::Load => {}
        }

        // 逐命令回放（raster 内部逐像素裁到 clip）。波 2 横向原语④：
        // PushClip/PopClip 在本环维护**裁剪栈**——当前 clip = base ∩ 栈上
        // 诸 rect 的逐层交集（空交 = 零矩形，后续绘制结构性 no-op）；
        // 其余命令以收窄后的当前 clip 执行。栈深帽 [`CLIP_STACK_MAX`]
        // ——超帽 push 折 no-op（保持现 clip 不再收窄）+ debug_assert
        // loud；空栈 pop = no-op 防御（多弹不炸、不越 base 界）。
        //
        // 整层不透明度同环维护：`cur_alpha` 是回放态的一格（初值 255），
        // `SetAlpha` 改它，其余落笔命令带着它进光栅核（模块头）。
        let mut clip_stack = [Rect::new(0, 0, 0, 0); CLIP_STACK_MAX];
        // 逻辑深度含折为 no-op 的 push，最多为显示列表命令数。超帽时
        // 不再存矩形，但仍须配对消费 pop，避免提前放开外层裁剪。
        let mut clip_depth = 0usize;
        let mut cur_clip = base_clip;
        let mut cur_alpha = 255u8;
        for cmd in dl.iter() {
            match cmd {
                Cmd::SetAlpha { alpha } => cur_alpha = *alpha,
                Cmd::PushClip { rect } => {
                    if clip_depth < CLIP_STACK_MAX {
                        clip_stack[clip_depth] = cur_clip;
                        cur_clip = rect
                            .intersect(&cur_clip)
                            .unwrap_or(Rect::new(0, 0, 0, 0));
                    } else {
                        debug_assert!(
                            false,
                            "PushClip 超 CLIP_STACK_MAX={CLIP_STACK_MAX}（病态嵌套）"
                        );
                    }
                    clip_depth += 1;
                }
                Cmd::PopClip => {
                    if clip_depth > 0 {
                        clip_depth -= 1;
                        if clip_depth < CLIP_STACK_MAX {
                            cur_clip = clip_stack[clip_depth];
                        }
                    } else {
                        debug_assert!(false, "PopClip 空栈（配对破缺）");
                    }
                }
                _ => raster::exec(target, desc, cmd, &cur_clip, cur_alpha),
            }
        }

        // StoreOp：soft 路径 Store/Discard 都是 no-op（内容已在调用方
        // 缓冲——Discard 的「内容未定义」真后端语义见 pass.rs 头注）。
        Ok(())
    }
}

impl Default for Queue {
    fn default() -> Self {
        Queue::new()
    }
}

/// blit 源区整区在纹理界内谓词（零尺寸恒真——空操作无界可越）。
/// saturating_add 防巨参和值溢出（w/h ≥ 0 已在录入期执法）。
fn blit_src_in_frame(src: &Rect, desc: &TextureDesc) -> bool {
    src.w == 0
        || src.h == 0
        || (src.x >= 0
            && src.y >= 0
            && src.x.saturating_add(src.w) <= desc.w() as i32
            && src.y.saturating_add(src.h) <= desc.h() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::{Color, CommandEncoder, GlyphPos, GlyphRun};
    use crate::color::TextureFormat;
    use crate::font::{FontAtlas8x16, GlyphAtlas, GlyphBits};
    use crate::pass::StoreOp;

    /// 测试常备几何：16×16、stride=64（无 padding 的最小帧）。
    fn desc16() -> TextureDesc {
        TextureDesc::new(16, 16, 64, TextureFormat::Rgbx).unwrap()
    }

    /// 读单像素（u32 小端对偶解码）。
    fn px(fb: &[u8], stride: usize, x: i32, y: i32) -> u32 {
        let o = y as usize * stride + x as usize * 4;
        u32::from_le_bytes(fb[o..o + 4].try_into().unwrap())
    }

    const WHITE: Color = Color { r: 255, g: 255, b: 255 };
    const RED: Color = Color { r: 255, g: 0, b: 0 };
    const GREEN: Color = Color { r: 0, g: 255, b: 0 };
    const BLUE: Color = Color { r: 0, g: 0, b: 255 };

    // —— fill 整屏 + Present no-op + LoadOp::Load 不动旧内容 ——
    #[test]
    fn fill_full_screen_and_present_noop() {
        let d = desc16();
        let mut fb = vec![0xEEu8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), RED).unwrap();
        enc.present(Rect::new(0, 0, 16, 16)).unwrap(); // soft no-op
        let dl = enc.finish();
        // Load（不动）+ Present：全部像素变红只能来自 FillRect。
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::load())
            .unwrap();
        for y in 0..16 {
            for x in 0..16 {
                assert_eq!(px(&fb, 64, x, y), 0x00FF_0000, "@({x},{y})");
            }
        }
    }

    // —— fill 单像素 ——
    #[test]
    fn fill_single_pixel() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(5, 9, 1, 1), GREEN).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        assert_eq!(px(&fb, 64, 5, 9), 0x0000_FF00);
        assert_eq!(px(&fb, 64, 4, 9), 0, "左邻未写");
        assert_eq!(px(&fb, 64, 5, 8), 0, "上邻未写");
        assert_eq!(px(&fb, 64, 6, 9), 0, "右邻未写");
    }

    // —— fill 越界裁剪：负原点/越右下界都裁到帧内，帧外不炸不写 ——
    #[test]
    fn fill_clips_out_of_bounds() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(-4, -4, 24, 24), BLUE).unwrap(); // 覆盖全域
        enc.fill_rect(Rect::new(12, 12, 8, 8), RED).unwrap(); // 只右下角可见
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        // 全帧蓝（第一条 FillRect 裁剪后恰整帧）；右下角红（第二条只剩
        // 4×4 可见——且证明裁剪后仍执行）。
        for y in 0..16 {
            for x in 0..16 {
                let expect = if x >= 12 && y >= 12 { 0x00FF_0000 } else { 0x0000_00FF };
                assert_eq!(px(&fb, 64, x, y), expect, "@({x},{y})");
            }
        }
    }

    // —— stride padding 铁律：行尾 padding 字节绝不写 ——
    #[test]
    fn stride_padding_never_touched() {
        // 16×16、stride=80（行内容 64B + 16B padding）。
        let d = TextureDesc::new(16, 16, 80, TextureFormat::Rgbx).unwrap();
        let mut fb = vec![0xEEu8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::clear(255, 255, 255))
            .unwrap();
        // 每行 16B padding 原样（末行缓冲只含内容 64B——need 公式不含
        // 末行 padding，y=15 无 padding 可检）。
        for y in 0..15 {
            assert_eq!(fb[y * 80 + 64..y * 80 + 80], [0xEE; 16], "padding y={y}");
        }
        // 内容列确实写了（不是全帧 0xEE 假绿）。
        assert_eq!(px(&fb, 80, 15, 15), 0x00FF_FFFF);
    }

    // —— dirty 区外 = 别人的画面：Clear 与命令都只进 dirty ——
    #[test]
    fn dirty_region_containment() {
        let d = desc16();
        let mut fb = vec![0xEEu8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap(); // 全域命令
        let dl = enc.finish();
        // dirty = (4,4,8,8)：Clear 蓝 + 全域白 FillRect 都只落区内。
        Queue::new()
            .submit(
                &dl,
                &mut fb,
                &d,
                &PassDescriptor::new(LoadOp::Clear { r: 0, g: 0, b: 255 }, StoreOp::Store, Some(Rect::new(4, 4, 8, 8))),
            )
            .unwrap();
        for y in 0..16 {
            for x in 0..16 {
                let inside = (4..12).contains(&x) && (4..12).contains(&y);
                let expect = if inside { 0x00FF_FFFF } else { 0xEEEE_EEEE };
                assert_eq!(px(&fb, 64, x, y), expect, "@({x},{y})");
            }
        }
        // dirty 与帧界交叠为空（区外）= 全 no-op 合态。
        let mut fb2 = vec![0xEEu8; d.need_bytes()];
        Queue::new()
            .submit(&dl, &mut fb2, &d, &PassDescriptor::clear(255, 0, 0))
            .unwrap(); // 无 dirty 对照：整帧可写
        assert_eq!(px(&fb2, 64, 0, 0), 0x00FF_FFFF);
    }

    // —— LoadOp 两档对照：Clear 整帧 / Load 保旧 ——
    #[test]
    fn load_variants() {
        let d = desc16();
        let dl = DisplayList::new(); // 空命令表——纯 load_op 面
        let mut a = vec![0x11u8; d.need_bytes()];
        Queue::new().submit(&dl, &mut a, &d, &PassDescriptor::clear(1, 2, 3)).unwrap();
        assert_eq!(px(&a, 64, 7, 7), 0x0001_0203, "Clear 铺满");
        let mut b = vec![0x11u8; d.need_bytes()];
        Queue::new().submit(&dl, &mut b, &d, &PassDescriptor::load()).unwrap();
        assert_eq!(b, vec![0x11u8; d.need_bytes()], "Load 逐字节不动");
    }

    // —— Bresenham：水平/垂直/45° 对角 + 出界端点不炸 ——
    #[test]
    fn bresenham_axes_and_diagonal() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.draw_line(0, 2, 15, 2, WHITE).unwrap(); // 水平
        enc.draw_line(5, 0, 5, 15, WHITE).unwrap(); // 垂直
        enc.draw_line(0, 0, 15, 15, RED).unwrap(); // 45° 对角
        enc.draw_line(-8, 9, 30, 9, GREEN).unwrap(); // 两端出界（y=9 整行）
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        // 全 256 像素按「绘制序优先」闭环：绿行最后画 > 对角 > 白轴 >
        // 清屏黑——交点颜色按命令序收口（不是只查线上孤立点）。
        for y in 0..16 {
            for x in 0..16 {
                let expect = if y == 9 {
                    0x0000_FF00 // 绿线最后画（含交点 (5,9)/(9,9)）
                } else if x == y {
                    0x00FF_0000 // 45° 对角（穿白轴交点 (2,2)/(5,5)）
                } else if y == 2 || x == 5 {
                    0x00FF_FFFF // 水平/垂直白轴
                } else {
                    0
                };
                assert_eq!(px(&fb, 64, x, y), expect, "@({x},{y})");
            }
        }
    }

    // —— blit：水平重叠 memmove + 垂直重叠行序安全（双病理可分）——
    #[test]
    fn blit_overlap_memmove_and_row_order() {
        let d = desc16();
        // 病理 1（行内水平重叠）：左半 cols[0,8) 红右半绿，右移 4px。
        let mut fb = vec![0u8; d.need_bytes()];
        {
            let mut enc = CommandEncoder::new();
            enc.fill_rect(Rect::new(0, 0, 4, 16), RED).unwrap();
            enc.fill_rect(Rect::new(4, 0, 4, 16), GREEN).unwrap();
            enc.blit(Rect::new(0, 0, 8, 16), 4, 0).unwrap(); // dst 与 src 同行交叠 [4,8)
            let dl = enc.finish();
            Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0)).unwrap();
        }
        for y in 0..16 {
            // cols[0,4) 原红；cols[4,8) ← 源红；cols[8,12) ← 源绿；
            // cols[12,16) 未触（清屏黑）。正向字节拷贝会把 col8 也染红。
            assert_eq!(px(&fb, 64, 0, y), 0x00FF_0000, "y={y}");
            assert_eq!(px(&fb, 64, 4, y), 0x00FF_0000);
            assert_eq!(px(&fb, 64, 8, y), 0x0000_FF00, "col8 应绿（memmove 语义）");
            assert_eq!(px(&fb, 64, 11, y), 0x0000_FF00);
            assert_eq!(px(&fb, 64, 12, y), 0);
        }
        // 病理 2（垂直重叠行序）：上半红下半绿，下移 4px——错误行序
        // （自顶向下）会把已覆盖行读回去：rows[8,12) 将错染红。
        let mut fb = vec![0u8; d.need_bytes()];
        {
            let mut enc = CommandEncoder::new();
            enc.fill_rect(Rect::new(0, 0, 16, 4), RED).unwrap();
            enc.fill_rect(Rect::new(0, 4, 16, 4), GREEN).unwrap();
            enc.blit(Rect::new(0, 0, 16, 8), 0, 4).unwrap();
            let dl = enc.finish();
            Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0)).unwrap();
        }
        for x in 0..16 {
            assert_eq!(px(&fb, 64, x, 4), 0x00FF_0000, "rows[4,8)←源红");
            assert_eq!(px(&fb, 64, x, 8), 0x0000_FF00, "rows[8,12)←源绿（行序安全）");
            assert_eq!(px(&fb, 64, x, 12), 0, "rows[12,16) 未触");
        }
    }

    // —— blit 拒面：源区越纹理界 loud（零尺寸放行）——
    #[test]
    fn blit_src_bounds_loud() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 1, 1), WHITE).unwrap(); // index 0
        enc.blit(Rect::new(0, 0, 17, 4), 0, 0).unwrap(); // index 1：宽越 1px
        let dl = enc.finish();
        let mut fb_snapshot = fb.clone();
        let e = Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap_err();
        assert_eq!(e, SubmitError::BlitSrcOutOfBounds { index: 1 });
        assert_eq!(fb, fb_snapshot, "先验后写：拒面零落笔");
        fb_snapshot = fb.clone();
        // 零尺寸源恒放行（空操作）+ 负原点零尺寸同样空操作。
        let mut enc = CommandEncoder::new();
        enc.blit(Rect::new(-5, -5, 0, 8), 0, 0).unwrap();
        enc.blit(Rect::new(0, 0, 8, 0), 3, 3).unwrap();
        let dl = enc.finish();
        assert!(Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).is_ok());
        assert_eq!(fb, fb_snapshot, "零尺寸 = no-op");
    }

    // —— submit 拒面：缓冲过小 loud（need/got 随错携带）——
    #[test]
    fn submit_buffer_too_small() {
        let d = desc16();
        let dl = DisplayList::new();
        let mut short = vec![0u8; d.need_bytes() - 1];
        assert_eq!(
            Queue::new().submit(&dl, &mut short, &d, &PassDescriptor::load()),
            Err(SubmitError::BufferTooSmall { need: d.need_bytes(), got: d.need_bytes() - 1 })
        );
        let mut bad_dirty = vec![0u8; d.need_bytes()];
        assert_eq!(
            Queue::new().submit(
                &dl,
                &mut bad_dirty,
                &d,
                &PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(Rect::new(0, 0, 4, -1)))
            ),
            Err(SubmitError::BadDirtyRect)
        );
    }

    /// 手工期望图集：row0=0x80（仅最左列）、row1=0x01（仅最右列）、
    /// row2=0xFF（整行）——位序断言的字面基准，不与任何生成器同源。
    struct FakeAtlas {
        ch: u8,
    }
    impl GlyphAtlas for FakeAtlas {
        fn cell_w(&self) -> usize {
            8
        }
        fn cell_h(&self) -> usize {
            16
        }
        fn glyph(&self, ch: u8) -> Option<GlyphBits<'_>> {
            const G: [u8; 16] = [
                0x80, 0x01, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            ];
            (ch == self.ch).then_some(GlyphBits { w: 8, h: 16, rows: &G })
        }
    }

    // —— glyph 位序（手工期望位图）：MSB=最左列 + 透明底两档 ——
    #[test]
    fn glyph_bit_order_handmade() {
        let d = desc16();
        let atlas = FakeAtlas { ch: b'K' };
        // 不透明衬底：bg 铺零位。
        let mut fb = vec![0u8; d.need_bytes()];
        let run = GlyphRun {
            atlas: &atlas,
            glyphs: &[GlyphPos { ch: b'K', x: 2, y: 3 }],
            fg: WHITE,
            bg: Some(BLUE),
        };
        let mut enc = CommandEncoder::new();
        enc.draw_glyph_run(run).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        assert_eq!(px(&fb, 64, 2, 3), 0x00FF_FFFF, "row0 bit7=最左列");
        assert_eq!(px(&fb, 64, 3, 3), 0x0000_00FF, "row0 其余位 = bg");
        assert_eq!(px(&fb, 64, 9, 4), 0x00FF_FFFF, "row1 bit0=最右列");
        assert_eq!(px(&fb, 64, 2, 4), 0x0000_00FF, "row1 其余位 = bg");
        assert_eq!(px(&fb, 64, 5, 5), 0x00FF_FFFF, "row2 整行着墨");
        assert_eq!(px(&fb, 64, 2, 6), 0x0000_00FF, "row3+ = bg");
        assert_eq!(px(&fb, 64, 1, 3), 0, "字形区外未触（清屏黑）");
        // 透明底：零位不写（衬底色穿透）。
        let mut fb2 = vec![0xEEu8; d.need_bytes()];
        let run = GlyphRun { atlas: &atlas, glyphs: &[GlyphPos { ch: b'K', x: 2, y: 3 }], fg: WHITE, bg: None };
        let mut enc = CommandEncoder::new();
        enc.draw_glyph_run(run).unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb2, &d, &PassDescriptor::load()).unwrap();
        assert_eq!(px(&fb2, 64, 2, 3), 0x00FF_FFFF, "着墨位照写");
        assert_eq!(px(&fb2, 64, 3, 3), 0xEEEE_EEEE, "零位不写（穿透）");
        // 缺字形（'Z' 不在 FakeAtlas）：bg=Some → 全 bg 蜂格。
        let run = GlyphRun {
            atlas: &atlas,
            glyphs: &[GlyphPos { ch: b'Z', x: 0, y: 0 }],
            fg: WHITE,
            bg: Some(RED),
        };
        let mut enc = CommandEncoder::new();
        enc.draw_glyph_run(run).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb2, &d, &PassDescriptor::load())
            .unwrap();
        for gy in 0..16 {
            for gx in 0..8 {
                assert_eq!(px(&fb2, 64, gx, gy), 0x00FF_0000, "空格语义 @({gx},{gy})");
            }
        }
    }

    // —— 波 2 横向原语③（圆角填充，2026-12-02 起解析抗锯齿）：像素 golden ——
    // 8×8 半径 4 = 直径 8 的整圆。旧版整数行内缩的「y0 空行、y1 x∈[2,6)」
    // 字面表已废；现在的钉法是几何可手算的锚点 + 结构性质 + 与半透明臂
    // alpha=255 逐字节同（两臂共核）。覆盖率的数值对拍在 tests/rounded_aa.rs。
    #[test]
    fn fill_rounded_opaque_golden() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect_rounded(Rect::new(0, 0, 8, 8), 4, RED).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        // 四角 (0,0) 在圆外（离弧心 (4,4) 最近点 4.24 > 4）→ 不写。
        for (x, y) in [(0, 0), (7, 0), (0, 7), (7, 7)] {
            assert_eq!(px(&fb, 64, x, y), 0, "角外 @({x},{y})");
        }
        // 中心 2×2 全覆盖（任一点离弧心 ≤ 1.19 < 4）。
        for y in 3..5 {
            for x in 3..5 {
                assert_eq!(px(&fb, 64, x, y), 0x00FF_0000, "中心全覆盖 @({x},{y})");
            }
        }
        // 顶行 (3,0) 被弧切到：是红与黑的混合（通道值严格介于两者之间）；
        // 左右镜像 (4,0) 同值；(2,0) 也是过渡色且比 (3,0) 暗（沿行向右覆盖不减）。
        let r3 = (px(&fb, 64, 3, 0) >> 16) as u8;
        let r2 = (px(&fb, 64, 2, 0) >> 16) as u8;
        assert!(r3 > 0 && r3 < 255, "(3,0) 须是过渡色：{r3}");
        assert!(r2 > 0 && r2 < 255, "(2,0) 须是过渡色：{r2}");
        assert!(r2 < r3, "沿顶行向右覆盖不减：{r2} vs {r3}");
        assert_eq!(px(&fb, 64, 4, 0), px(&fb, 64, 3, 0), "左右镜像");
        // 转置对称（圆的对称）：同一块面积在顶行按 64 子行、在第 3 行按 16
        // 子行采样，各自四舍五入后可差 1 级。
        let r03 = (px(&fb, 64, 0, 3) >> 16) as i32;
        assert!((r03 - r3 as i32).abs() <= 1, "转置对称：{r03} vs {r3}");
        assert_eq!(px(&fb, 64, 3, 7), px(&fb, 64, 3, 0), "上下镜像");
        // 保留字节恒 0。
        assert_eq!(fb[3], 0);
        // 半径超 min(w,h)/2 → 钳到内切圆（与显式 r=4 逐字节同）。
        let mut fb2 = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect_rounded(Rect::new(0, 0, 8, 8), 9_999, RED).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb2, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        assert_eq!(fb[..], fb2[..], "半径钳 min(w,h)/2");
        // 与半透明臂 alpha=255 逐字节同（同一共核）。
        let mut fb3 = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect_rounded_a(Rect::new(0, 0, 8, 8), 4, RED, 255).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb3, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        assert_eq!(fb[..], fb3[..], "不透明臂与 alpha=255 臂逐字节同");
        // radius=0 = FillRect 同义（整铺，无过渡色）。
        let mut fb4 = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect_rounded(Rect::new(0, 0, 8, 8), 0, RED).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb4, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        for y in 0..8 {
            for x in 0..8 {
                assert_eq!(px(&fb4, 64, x, y), 0x00FF_0000);
            }
        }
    }

    // —— 波 2 横向原语④：回放裁剪栈——收窄/嵌套/空交/弹出还原 ——
    #[test]
    fn clip_stack_replay() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        enc.push_clip(Rect::new(4, 4, 8, 8)).unwrap();
        enc.fill_rect(Rect::new(0, 0, 16, 16), RED).unwrap(); // 只落 [4,12)²
        enc.push_clip(Rect::new(0, 0, 6, 16)).unwrap(); // 嵌套：∩ = [4,6)×[4,12)
        enc.fill_rect(Rect::new(0, 0, 16, 16), GREEN).unwrap(); // 只落 [4,6)×[4,12)
        enc.pop_clip().unwrap(); // 回 [4,12)²
        enc.push_clip(Rect::new(20, 20, 4, 4)).unwrap(); // 空交 → 零矩形
        enc.fill_rect(Rect::new(0, 0, 16, 16), BLUE).unwrap(); // 结构性 no-op
        enc.pop_clip().unwrap();
        enc.pop_clip().unwrap(); // 回 base（整帧）
        enc.fill_rect(Rect::new(0, 0, 2, 2), Color { r: 0xFF, g: 0x00, b: 0xFF }).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::clear(0, 0, 0))
            .unwrap();
        for y in 0..16 {
            for x in 0..16 {
                let expect: u32 = if x < 2 && y < 2 {
                    0x00FF_00FF // 尾填紫（base 全开）
                } else if (4..6).contains(&x) && (4..12).contains(&y) {
                    0x0000_FF00 // 嵌套最内绿
                } else if (4..12).contains(&x) && (4..12).contains(&y) {
                    0x00FF_0000 // clip 内红
                } else {
                    0x00FF_FFFF // 白底
                };
                assert_eq!(px(&fb, 64, x, y), expect, "@({x},{y})");
            }
        }
        // dirty 基口与 clip 栈叠加：dirty=(0,0,4,16) 时紫块只落 [0,2)。
        let mut fb2 = vec![0u8; d.need_bytes()];
        Queue::new()
            .submit(
                &dl,
                &mut fb2,
                &d,
                &PassDescriptor::new(LoadOp::Clear { r: 0, g: 0, b: 0 }, StoreOp::Store, Some(Rect::new(0, 0, 4, 16))),
            )
            .unwrap();
        assert_eq!(px(&fb2, 64, 0, 0), 0x00FF_00FF, "dirty ∩ clip 内照写");
        assert_eq!(px(&fb2, 64, 5, 5), 0, "dirty 区外结构性不写");
    }

    // Debug still reports excessive nesting. In release, an ignored push
    // must consume its own pop instead of removing an enclosing clip.
    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "PushClip 超 CLIP_STACK_MAX"))]
    fn over_depth_pops_preserve_enclosing_clips() {
        let d = desc16();
        let full = Rect::new(0, 0, 16, 16);
        let mut enc = CommandEncoder::new();
        for _ in 0..CLIP_STACK_MAX - 2 {
            enc.push_clip(full).unwrap();
        }
        enc.push_clip(Rect::new(0, 0, 8, 16)).unwrap();
        enc.push_clip(Rect::new(0, 0, 4, 16)).unwrap();
        for _ in 0..2 {
            enc.push_clip(Rect::new(0, 0, 1, 16)).unwrap();
        }
        enc.fill_rect(Rect::new(0, 0, 16, 1), RED).unwrap();
        for y in 1..=4 {
            enc.pop_clip().unwrap();
            enc.fill_rect(Rect::new(0, y, 16, 1), RED).unwrap();
        }
        for _ in 0..CLIP_STACK_MAX - 2 {
            enc.pop_clip().unwrap();
        }
        let mut fb = vec![0; d.need_bytes()];
        Queue::new().submit(&enc.finish(), &mut fb, &d, &PassDescriptor::load()).unwrap();
        for (y, width) in [4, 4, 4, 8, 16].into_iter().enumerate() {
            for x in 0..16 {
                let expected = if x < width { 0x00FF_0000 } else { 0 };
                assert_eq!(px(&fb, 64, x, y as i32), expected, "pixel ({x},{y})");
            }
        }
    }

    // —— 整层不透明度：回放态跨裁剪段保持、Present 不复位；每次 submit 从 255 起 ——
    #[test]
    fn set_alpha_is_replay_state() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.set_alpha(128).unwrap();
        enc.push_clip(Rect::new(0, 0, 1, 16)).unwrap();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap(); // clip 内 (0,0)：一半白
        enc.pop_clip().unwrap();
        enc.present(Rect::new(0, 0, 16, 16)).unwrap();
        enc.fill_rect(Rect::new(2, 0, 1, 16), WHITE).unwrap(); // 裁剪段外、呈现后：仍是一半白
        enc.set_alpha(255).unwrap();
        enc.fill_rect(Rect::new(4, 0, 1, 16), WHITE).unwrap(); // 录回 255 之后：整白
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::load())
            .unwrap();
        let col = |fb: &[u8], x: i32| (px(fb, 64, x, 3) >> 16) as u8;
        assert_eq!(col(&fb, 0), 128, "alpha applies inside the clip");
        assert_eq!(col(&fb, 1), 0, "outside the clip: untouched");
        assert_eq!(col(&fb, 2), 128, "alpha survives PopClip and Present");
        assert_eq!(col(&fb, 4), 255, "SetAlpha(255) restores opaque");
        // 新的一次 submit 从 255 起：同一条白线不录 SetAlpha 就是整白。
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(2, 0, 1, 16), WHITE).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut fb, &d, &PassDescriptor::load())
            .unwrap();
        assert_eq!(col(&fb, 2), 255, "replay state starts at 255 on every submit");
    }

    #[test]
    fn glyph_consensus_with_fbcon() {
        let (w, h, stride) = (64usize, 32usize, 256usize);
        let d = TextureDesc::new(w, h, stride, TextureFormat::Rgbx).unwrap();
        let mut a = vec![0u8; d.need_bytes()];
        let mut b = vec![0u8; d.need_bytes()];
        {
            let mut c = berry_fbcon::render::Fbcon::new(
                &mut a,
                w,
                h,
                stride,
                berry_fbcon::render::PixelFormat::Rgbx,
            )
            .unwrap();
            c.put_char(2, 1, b'#', (0x11, 0x22, 0x33), (0x44, 0x55, 0x66));
        }
        let atlas = FontAtlas8x16;
        let run = GlyphRun {
            atlas: &atlas,
            glyphs: &[GlyphPos { ch: b'#', x: 16, y: 16 }], // 蜂格 (2,1) = 像素 (16,16)
            fg: Color { r: 0x11, g: 0x22, b: 0x33 },
            bg: Some(Color { r: 0x44, g: 0x55, b: 0x66 }),
        };
        let mut enc = CommandEncoder::new();
        enc.draw_glyph_run(run).unwrap();
        let dl = enc.finish();
        Queue::new()
            .submit(&dl, &mut b, &d, &PassDescriptor::load())
            .unwrap();
        assert_eq!(a, b, "soft glyph 路径与 fbcon 蜂格路径逐字节共识");
    }
}
