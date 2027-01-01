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
/// 合成层栈帽——G4 刀 1b。每格 1 字节（进入层前的 `cur_alpha`）。
const LAYER_STACK_MAX: usize = 4;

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
#[derive(Clone, Copy)]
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
        Self::validate(dl, target, desc, dirty)?;
        Self::replay(dl, target, desc, clear, dirty);
        Ok(())
    }

    /// 增量软光栅：最多 8 个脏区共用一次命令校验。分离的大块空白可跳过，
    /// 普通面遇到目标读回、线段扫描、裁剪重叠或高重放成本时回放一次外接矩形。
    /// 透明面清除和写入均限于脏区并集，含自复制时按命令顺序跨片执行。
    pub fn submit_damage(
        &mut self, dl: &DisplayList<'_>, target: &mut [u8], desc: &TextureDesc,
        regions: &[Rect], transparent: bool,
    ) -> Result<(), SubmitError> {
        let mut clips = [Rect::new(0, 0, 0, 0); 8];
        if regions.len() > clips.len() { return Err(SubmitError::BadDirtyRect); }
        let clear = if transparent { ClearMode::Transparent } else { ClearMode::Load };
        if let [single] = regions { return self.submit_inner(dl, target, desc, clear, Some(*single)); }
        let frame = Rect::new(0, 0, desc.w() as i32, desc.h() as i32);
        let mut n = 0;
        let mut bounds = frame;
        let mut pixels = 0u64;
        let mut disjoint = true;
        for region in regions {
            if !region.is_valid() { return Err(SubmitError::BadDirtyRect); }
            let Some(r) = region.intersect(&frame) else { continue };
            if clips[..n].iter().any(|c| c.intersect(&r).is_some()) { disjoint = false; }
            clips[n] = r;
            // 已裁到纹理界，端点均可由 i32 表示。
            if n == 0 { bounds = r; } else {
                let x = bounds.x.min(r.x);
                let y = bounds.y.min(r.y);
                bounds = Rect::new(x, y, (bounds.x + bounds.w).max(r.x + r.w) - x,
                    (bounds.y + bounds.h).max(r.y + r.h) - y);
            }
            pixels = pixels.saturating_add(r.w as u64 * r.h as u64);
            n += 1;
        }
        let (reads_target, has_lines) = Self::validate(dl, target, desc, None)?;
        if n == 0 { return Ok(()); }
        let area = bounds.w as u64 * bounds.h as u64;
        let saved = area.saturating_sub(pixels);
        // 估算裁剪面积而非硬件耗时：空白占比至少 1/3，每额外回放每条命令省 16px。
        // 透明面不能只清原脏区却重画整个包络，否则间隙旧字形会再次叠加。
        // 不读回目标时，每片从透明底独立重建；交区先清再重画，不会累计混合。
        // 连续平铺无空洞可一次清绘。含 Blit 的目标自复制仍需保持全局命令顺序。
        if transparent && !reads_target {
            if disjoint && area == pixels {
                Self::replay(dl, target, desc, clear, Some(bounds));
            } else {
                for &clip in &clips[..n] { Self::replay(dl, target, desc, clear, Some(clip)); }
            }
            return Ok(());
        }
        if n == 1 || (!reads_target && !has_lines && disjoint && saved >= area.div_ceil(3)
            && saved >= (n - 1) as u64 * (dl.len() as u64 + 1) * 16) {
            for &clip in &clips[..n] { Self::replay(dl, target, desc, clear, Some(clip)); }
        } else {
            if transparent {
                for clip in &clips[..n] { raster::clear_transparent(target, desc, clip); }
            }
            if transparent && n > 1 && !(disjoint && area == pixels) {
                // 所有脏区已清零。只限制目的写区，源仍允许读取未变的旧像素。
                let bands = DamageBands::new(&clips[..n]);
                Self::commands(dl, target, desc, bounds, Some(&bands));
            } else {
                Self::replay(dl, target, desc, ClearMode::Load, Some(bounds));
            }
        }
        Ok(())
    }

    fn validate(dl: &DisplayList<'_>, target: &[u8], desc: &TextureDesc, dirty: Option<Rect>)
        -> Result<(bool, bool), SubmitError>
    {
        let mut reads_target = false;
        let mut has_lines = false;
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
                Cmd::DrawLine { .. } => has_lines = true,
                Cmd::Blit { src, .. } => {
                    reads_target = true;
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

        Ok((reads_target, has_lines))
    }

    fn replay(dl: &DisplayList<'_>, target: &mut [u8], desc: &TextureDesc, clear: ClearMode, dirty: Option<Rect>) {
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

        Self::commands(dl, target, desc, base_clip, None);
    }

    fn commands(dl: &DisplayList<'_>, target: &mut [u8], desc: &TextureDesc,
                base_clip: Rect, bands: Option<&DamageBands>) {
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
        let mut clip_depth = 0usize;
        // 超帽 PushClip 折 no-op 的个数：对应的 PopClip 必须被吞掉，否则会弹出真实的外层
        // clip（多 pop 提早放宽上层，内容画到外层 clip 之外）。
        let mut coalesced_clips = 0usize;
        let mut cur_clip = base_clip;
        let mut cur_alpha = 255u8;
        // G4 刀 1b：合成层栈——PushLayer 压入当前 alpha 并叠乘，PopLayer 弹回。
        // 帽 LAYER_STACK_MAX；超帽 push 折 no-op（保持现 alpha）+ debug_assert。
        let mut layer_stack = [255u8; LAYER_STACK_MAX];
        let mut layer_depth = 0usize;
        for cmd in dl.iter() {
            match cmd {
                Cmd::SetAlpha { alpha } => cur_alpha = *alpha,
                Cmd::PushLayer { alpha } => {
                    if layer_depth < LAYER_STACK_MAX {
                        layer_stack[layer_depth] = cur_alpha;
                        layer_depth += 1;
                        cur_alpha = raster::scale_u8(*alpha, cur_alpha);
                    } else {
                        debug_assert!(false, "PushLayer 超 LAYER_STACK_MAX={LAYER_STACK_MAX}");
                    }
                }
                Cmd::PopLayer => {
                    if layer_depth > 0 {
                        layer_depth -= 1;
                        cur_alpha = layer_stack[layer_depth];
                    } else {
                        debug_assert!(false, "PopLayer 空栈（配对破缺）");
                    }
                }
                Cmd::PushClip { rect } => {
                    if clip_depth < CLIP_STACK_MAX {
                        clip_stack[clip_depth] = cur_clip;
                        clip_depth += 1;
                        cur_clip = rect
                            .intersect(&cur_clip)
                            .unwrap_or(Rect::new(0, 0, 0, 0));
                    } else {
                        // 超帽：保持现 clip 不再收窄（多画不少画），记账让对应的 PopClip 被吞掉。
                        coalesced_clips += 1;
                    }
                }
                Cmd::PopClip => {
                    if coalesced_clips > 0 {
                        coalesced_clips -= 1;
                    } else if clip_depth > 0 {
                        clip_depth -= 1;
                        cur_clip = clip_stack[clip_depth];
                    } else {
                        debug_assert!(false, "PopClip 空栈（配对破缺）");
                    }
                }
                _ => {
                    if let Some(mask) = bands {
                        let (left, up) = match cmd {
                            Cmd::Blit { src, dst_x, dst_y } => (*dst_x > src.x, *dst_y > src.y),
                            _ => (false, false),
                        };
                        mask.each(cur_clip, left, up, |part| raster::exec(target, desc, cmd, &part, cur_alpha));
                    } else {
                        raster::exec(target, desc, cmd, &cur_clip, cur_alpha);
                    }
                }
            }
        }

        // StoreOp：soft 路径 Store/Discard 都是 no-op（内容已在调用方
        // 缓冲——Discard 的「内容未定义」真后端语义见 pass.rs 头注）。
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

// 仅用于透明自复制。最多 16 条水平边、15 个带，每带由至多 8 个区间合并。
// 同一带的所有区间共用上下界，可按平移方向从后向前拷贝，避免跨片覆盖源。
struct DamageBands {
    ys: [i32; 16],
    count: usize,
    regions: [Rect; 8],
    n: usize,
}

impl DamageBands {
    fn new(clips: &[Rect]) -> Self {
        let n = clips.len();
        let mut result = Self { ys: [0; 16], count: n * 2, regions: [Rect::new(0,0,0,0); 8], n };
        for (i, r) in clips.iter().enumerate() {
            result.ys[2*i] = r.y;
            result.ys[2*i+1] = r.y + r.h;
        }
        result.ys[..n*2].sort_unstable();
        result.regions[..n].copy_from_slice(clips);
        result.regions[..n].sort_unstable_by_key(|r| r.x);
        result
    }

    fn each(&self, clip: Rect, reverse_x: bool, reverse_y: bool, mut draw: impl FnMut(Rect)) {
        if clip.w == 0 || clip.h == 0 { return; }
        for k in 1..self.count {
            let i = if reverse_y { self.count - k } else { k };
            let top = self.ys[i-1].max(clip.y);
            let end = self.ys[i].min(clip.y + clip.h);
            if top >= end { continue; }
            let mut spans = [(0i32, 0i32); 8];
            let mut used = 0usize;
            for r in &self.regions[..self.n] {
                if top < r.y || top >= r.y + r.h { continue; }
                let x = r.x.max(clip.x);
                let right = (r.x + r.w).min(clip.x + clip.w);
                if x >= right { continue; }
                if used != 0 && spans[used-1].1 >= x {
                    spans[used-1].1 = spans[used-1].1.max(right);
                } else {
                    spans[used] = (x, right);
                    used += 1;
                }
            }
            for j in 0..used {
                let (x, right) = spans[if reverse_x { used-1-j } else { j }];
                draw(Rect::new(x, top, right-x, end-top));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::{BlendMode, Color, CommandEncoder, GlyphPos, GlyphRun, GradientV, PaintDesc};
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

    // —— G4 刀 1：DrawShadow 落在卡片右下、本体区内侧不写（无卡片盖时可见）——
    #[test]
    fn draw_shadow_offsets_right_down_and_skips_card_interior() {
        let d = desc16();
        let mut fb = vec![0xFFu8; d.need_bytes()]; // 白底——阴影是黑色混合，白→灰可观测
        let mut enc = CommandEncoder::new();
        enc.draw_shadow(Rect::new(2, 2, 6, 6), 0).unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        // 外层 (+5,+9)：x∈[7,13) y∈[11,17)→帧内 y∈[11,16)——(7,11) 必被染灰
        let p_outer = px(&fb, 64, 7, 11);
        assert!(p_outer != 0xFFFF_FFFF && p_outer >> 24 == 0, "外层阴影落点 (7,11) 应被染灰: {p_outer:#010x}");
        // 内层 (+3,+5)：x∈[5,11) y∈[7,13)——(5,7) 被内层染（比外层深）
        let p_inner = px(&fb, 64, 5, 7);
        assert!(p_inner != 0xFFFF_FFFF, "内层阴影落点 (5,7) 应被染灰: {p_inner:#010x}");
        // 两层叠加处 (7,11) 也在内层域——应比单内层 (5,7) 更深（R 分量更低）
        let r_outer = (p_outer & 0xFF) as u32;
        let r_inner = (p_inner & 0xFF) as u32;
        assert!(r_outer < r_inner, "叠加处应更深: outer R={r_outer} inner R={r_inner}");
        // 卡片本体左上角 (2,2)：两层阴影都不覆盖——仍是白
        assert_eq!(px(&fb, 64, 2, 2), 0xFFFF_FFFF, "卡片左上角无阴影");
        // 右侧远处 (14,14)：外层域 x∈[7,13) 不含 14——白
        assert_eq!(px(&fb, 64, 14, 14), 0xFFFF_FFFF, "阴影右界外");
    }

    // —— G4 刀 1：PushClip 裁掉阴影——clip 外像素不落笔 ——
    /// 超帽 PushClip（第 9 层）折 no-op，但它对应的 PopClip 不得弹出真实的外层 clip：
    /// 此前多 pop 提早放宽上层——第 8 层 clip 内外的内容随后画到了 clip 外。
    #[test]
    fn coalesced_push_clip_swallows_its_pop() {
        let d = desc16();
        let mut fb = vec![0xFFu8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        let outer = Rect::new(0, 0, 16, 8); // 只留 y<8
        for _ in 0..8 {
            enc.push_clip(outer).unwrap();
        }
        enc.push_clip(Rect::new(0, 0, 4, 4)).unwrap(); // 第 9 层：折 no-op
        enc.fill_rect(Rect::new(0, 0, 16, 16), Color { r: 0, g: 0, b: 0 }).unwrap();
        enc.pop_clip().unwrap(); // 对应第 9 层：必须被吞掉，outer 仍生效
        enc.fill_rect(Rect::new(0, 0, 16, 16), Color { r: 0, g: 0, b: 0 }).unwrap();
        for _ in 0..8 {
            enc.pop_clip().unwrap();
        }
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        assert!(px(&fb, 64, 10, 5) != 0xFFFF_FFFF, "outer clip 内落笔");
        assert_eq!(px(&fb, 64, 10, 12), 0xFFFF_FFFF, "outer clip 外不得因多 pop 而漏画");
    }

    #[test]
    fn draw_shadow_respects_clip() {
        let d = desc16();
        let mut fb = vec![0xFFu8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.push_clip(Rect::new(0, 0, 16, 10)).unwrap(); // 只留 y<10
        enc.draw_shadow(Rect::new(2, 2, 6, 6), 0).unwrap();
        enc.pop_clip().unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        // 外层 y∈[11,16) 全在 clip 外——白
        assert_eq!(px(&fb, 64, 7, 11), 0xFFFF_FFFF, "外层被 clip 裁掉");
        // 内层 y∈[7,13)——y∈[7,10) 在 clip 内 (5,7) 染灰
        assert!(px(&fb, 64, 5, 7) != 0xFFFF_FFFF, "内层 clip 内部分仍落笔");
        // 内层 y∈[10,13) 在 clip 外——(5,10) 白
        assert_eq!(px(&fb, 64, 5, 10), 0xFFFF_FFFF, "内层 clip 外部分不落笔");
    }

    // —— G4 刀 1：整层 SetAlpha(0) 阴影不落笔；SetAlpha(128) 折半 ——
    #[test]
    fn draw_shadow_scales_with_layer_alpha() {
        let d = desc16();
        // alpha=0
        let mut fb = vec![0xFFu8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.set_alpha(0).unwrap();
        enc.draw_shadow(Rect::new(2, 2, 6, 6), 0).unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        assert_eq!(px(&fb, 64, 5, 7), 0xFFFF_FFFF, "alpha=0 不落笔");
        // alpha=255 vs alpha=128——同一点，折半应更浅
        let mut fb_full = vec![0xFFu8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.draw_shadow(Rect::new(2, 2, 6, 6), 0).unwrap();
        Queue::new().submit(&enc.finish(), &mut fb_full, &d, &PassDescriptor::load()).unwrap();
        let mut fb_half = vec![0xFFu8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.set_alpha(128).unwrap();
        enc.draw_shadow(Rect::new(2, 2, 6, 6), 0).unwrap();
        Queue::new().submit(&enc.finish(), &mut fb_half, &d, &PassDescriptor::load()).unwrap();
        let (rf, rh) = ((px(&fb_full, 64, 5, 7) & 0xFF), (px(&fb_half, 64, 5, 7) & 0xFF));
        assert!(rh > rf, "alpha=128 应更浅: full R={rf} half R={rh}");
    }

    // —— G4 刀 1：rect_of 先验——负宽高拒绝，零尺寸放行（空操作）——
    #[test]
    fn draw_shadow_rect_validation() {
        let c = Color { r: 0, g: 0, b: 0 };
        let _ = c;
        let mut dl = DisplayList::new();
        assert!(dl.push(Cmd::DrawShadow { rect: Rect::new(0, 0, -1, 4), radius: 0 }).is_err(), "负宽拒");
        assert!(dl.push(Cmd::DrawShadow { rect: Rect::new(0, 0, 0, 0), radius: 0 }).is_ok(), "零尺寸放行");
    }

    // —— G4 刀 1b：PushLayer 整层半透明——等价于逐命令 SetAlpha；PopLayer 恢复 ——
    // ── G4 刀 1c：FillRectBlend——Multiply/Screen/Plus 逐像素读 dst ──────────────

    #[test]
    fn fill_rect_blend_multiply_screen_plus_pixel_math() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        // 基线：灰 (128,128,128)
        enc.fill_rect(Rect::new(0, 0, 16, 16), Color { r: 128, g: 128, b: 128 }).unwrap();
        // 白 Multiply = 中性（128×255/255 = 128）
        enc.fill_rect_blend(Rect::new(0, 0, 4, 16), WHITE, BlendMode::Multiply).unwrap();
        // 黑 Screen = 中性（255 − (255−128)(255−0)/255 = 128）
        enc.fill_rect_blend(Rect::new(4, 0, 4, 16), Color { r: 0, g: 0, b: 0 }, BlendMode::Screen).unwrap();
        // 灰 Multiply：128×128/255 ≈ 64
        enc.fill_rect_blend(Rect::new(8, 0, 4, 16), Color { r: 128, g: 128, b: 128 }, BlendMode::Multiply).unwrap();
        // 灰 Screen：255 − (127×127)/255 ≈ 255 − 63 = 192
        enc.fill_rect_blend(Rect::new(12, 0, 4, 16), Color { r: 128, g: 128, b: 128 }, BlendMode::Screen).unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        let r_at = |fb: &[u8], x: i32| (px(fb, 64, x, 8) >> 16) & 0xFF;
        assert_eq!(r_at(&fb, 1), 128, "白 Multiply 中性");
        assert_eq!(r_at(&fb, 5), 128, "黑 Screen 中性");
        let v9 = r_at(&fb, 9);
        assert!(v9 == 64 || v9 == 65, "灰 Multiply ≈64: {v9}");
        let v13 = r_at(&fb, 13);
        assert!(v13 == 191 || v13 == 192, "灰 Screen ≈192: {v13}");
        // Plus：在 Multiply 后的 64 上加 100 = 164
        let mut enc = CommandEncoder::new();
        enc.fill_rect_blend(Rect::new(8, 0, 4, 16), Color { r: 100, g: 100, b: 100 }, BlendMode::Plus).unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        assert_eq!(r_at(&fb, 9), 164, "Plus 64+100");
        // Plus 饱和：再加 200 → 255
        let mut enc = CommandEncoder::new();
        enc.fill_rect_blend(Rect::new(8, 0, 4, 16), Color { r: 200, g: 200, b: 200 }, BlendMode::Plus).unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        assert_eq!(r_at(&fb, 9), 255, "Plus 饱和到 255");
    }

    #[test]
    fn fill_rect_blend_respects_layer_alpha_by_mixing_with_dst() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), Color { r: 200, g: 200, b: 200 }).unwrap();
        enc.push_layer(128).unwrap();
        // 层 alpha 128：Multiply 200×0/255 = 0，再 mix_cov(200, 0, 128) ≈ 100
        enc.fill_rect_blend(Rect::new(0, 0, 16, 16), Color { r: 0, g: 0, b: 0 }, BlendMode::Multiply).unwrap();
        enc.pop_layer().unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        let r = (px(&fb, 64, 8, 8) >> 16) & 0xFF;
        assert!((98..=102).contains(&r), "层 alpha 128 下 Multiply(黑) ≈ 100: {r}");
        // 层 alpha 0：完全不动
        let mut fb2 = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), Color { r: 200, g: 200, b: 200 }).unwrap();
        enc.push_layer(0).unwrap();
        enc.fill_rect_blend(Rect::new(0, 0, 16, 16), Color { r: 0, g: 0, b: 0 }, BlendMode::Multiply).unwrap();
        enc.pop_layer().unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb2, &d, &PassDescriptor::load()).unwrap();
        assert_eq!((px(&fb2, 64, 8, 8) >> 16) & 0xFF, 200, "层 alpha 0 → dst 不动");
    }

    #[test]
    fn fill_rect_blend_clips_to_texture_bounds() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), Color { r: 100, g: 100, b: 100 }).unwrap();
        // 越界 rect：只画 0..16 内——白 Multiply 中性，值不变；越界部分不 panic
        enc.fill_rect_blend(Rect::new(-5, -5, 20, 20), WHITE, BlendMode::Multiply).unwrap();
        // 负宽高：encoder 层拒（BadRect）——与 FillRect 同口径，不到回放
        assert!(enc.fill_rect_blend(Rect::new(0, 0, -1, 5), Color { r: 0, g: 0, b: 0 }, BlendMode::Multiply).is_err(), "负尺寸 BadRect");
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        assert_eq!((px(&fb, 64, 8, 8) >> 16) & 0xFF, 100, "越界/负尺寸——值不变不 panic");
    }

    #[test]
    fn push_layer_scales_group_and_pop_restores() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap(); // 基线白
        enc.push_layer(128).unwrap();
        enc.fill_rect(Rect::new(0, 0, 8, 16), RED).unwrap(); // 半透明红叠白
        enc.pop_layer().unwrap();
        enc.fill_rect(Rect::new(8, 0, 8, 16), RED).unwrap(); // 不透明红（层外）
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        // XRGB little-endian = [B, G, R, X]：&0xFF=B，>>8=G，>>16=R
        // 层内：白 × 0.5 + 红 × 0.5 = R 255, G 128, B 128
        let in_layer = px(&fb, 64, 4, 8);
        let (b, g, r) = (in_layer & 0xFF, (in_layer >> 8) & 0xFF, (in_layer >> 16) & 0xFF);
        assert_eq!(r, 255, "层内红分量全");
        assert!((120..=136).contains(&g), "层内绿应≈128（半透明红叠白）: {in_layer:#010x}");
        assert!((120..=136).contains(&b), "层内蓝应≈128: {in_layer:#010x}");
        // 层外：纯红 = BGR 00,00,FF
        assert_eq!(px(&fb, 64, 12, 8) & 0xFF_FFFF, 0x00FF_0000, "层外不透明红 BGR=00,00,FF");
    }

    // —— G4 刀 1b：嵌套累积——PushLayer(128) 内 PushLayer(128) = 1/4 不透明 ——
    #[test]
    fn push_layer_nests_multiplicatively() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        enc.push_layer(128).unwrap();
        enc.push_layer(128).unwrap();
        enc.fill_rect(Rect::new(0, 0, 8, 16), RED).unwrap();
        enc.pop_layer().unwrap();
        enc.fill_rect(Rect::new(8, 0, 8, 16), RED).unwrap(); // 外层——1/2
        enc.pop_layer().unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        let g_inner = (px(&fb, 64, 4, 8) >> 8) & 0xFF;
        let g_outer = (px(&fb, 64, 12, 8) >> 8) & 0xFF;
        assert!((184..=200).contains(&g_inner), "内层 1/4：绿≈192: {g_inner}");
        assert!((120..=136).contains(&g_outer), "外层 1/2：绿≈128: {g_outer}");
        assert!(g_inner > g_outer, "内层更透明 → 绿更高");
    }

    // —— G4 刀 1b：层内 SetAlpha 覆盖层 alpha；PopLayer 仍恢复到入层前 ——
    #[test]
    fn push_layer_interacts_with_set_alpha() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.set_alpha(64).unwrap(); // 基线 alpha 64
        enc.push_layer(128).unwrap(); // 64 × 128/255 ≈ 32
        enc.fill_rect(Rect::new(0, 0, 8, 16), WHITE).unwrap();
        enc.set_alpha(255).unwrap(); // 层内覆盖——不透明白
        enc.fill_rect(Rect::new(8, 0, 8, 8), WHITE).unwrap(); // 右上
        enc.pop_layer().unwrap(); // 回到 64
        enc.fill_rect(Rect::new(8, 8, 8, 8), WHITE).unwrap(); // 右下——干净区，alpha 64
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        // 白叠黑（fb 初值 0）：R 分量 = 255 × alpha/255
        let left = (px(&fb, 64, 4, 8) >> 16) & 0xFF;
        let right = (px(&fb, 64, 12, 4) >> 16) & 0xFF;
        let bottom = (px(&fb, 64, 12, 12) >> 16) & 0xFF;
        assert!(left < 40 && left > 24, "左半：64×128/255≈32 → 白≈32: {left}");
        assert_eq!(right, 255, "右半：层内 SetAlpha(255) 覆盖");
        assert!((60..=68).contains(&bottom), "底行：PopLayer 回到 64: {bottom}");
    }

    // —— G4 刀 1b：空栈 PopLayer / 超帽 PushLayer 都是 no-op 不炸 ——
    #[test]
    fn push_layer_defensive_noops() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut dl = DisplayList::new();
        // 空栈 PopLayer 是 debug_assert 防御面（与 PopClip 同款）——debug 测试不触发；
        // 超帽 PushLayer 折 no-op 在帽处 debug_assert——同样 debug 不触发。
        // 本测试只验"恰好到帽"的累积值正确；帽本身由 debug_assert 守。
        for _ in 0..LAYER_STACK_MAX {
            dl.push(Cmd::PushLayer { alpha: 128 }).unwrap(); // 超帽——第 5 个 no-op
        }
        dl.push(Cmd::FillRect { rect: Rect::new(0, 0, 16, 16), paint: PaintDesc { color: WHITE } }).unwrap();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        // 4 层 128 累积 = 128^4/255^3 ≈ 16
        let v = (px(&fb, 64, 8, 8) >> 16) & 0xFF;
        assert!(v < 24, "4 层累积应≈16: {v}");
    }

    // —— G4 刀 2：垂直渐变——顶行首色、底行尾色、中行插值；clip 不影响色位 ——
    #[test]
    fn fill_rect_gradient_v_rows_and_clip() {
        let d = desc16();
        let mut fb = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        let g = GradientV::two(WHITE, Color { r: 0, g: 0, b: 0 }); // 白→黑
        enc.fill_rect_gradient_v(Rect::new(0, 0, 16, 16), g).unwrap();
        let dl = enc.finish();
        Queue::new().submit(&dl, &mut fb, &d, &PassDescriptor::load()).unwrap();
        let r_at = |y: i32| (px(&fb, 64, 3, y) >> 16) & 0xFF;
        assert_eq!(r_at(0), 255, "顶行 t=0 = 首色（白）");
        // 底行 t = 15×255/16 = 239；白→黑在 239 处 = 255 − 255×239/255 = 16
        assert_eq!(r_at(15), 16, "底行 t=239 → R=16");
        // 中行 t = 8×255/16 = 127 → R = 255 − 127 = 128
        assert_eq!(r_at(8), 128, "中行 t=127 → R=128");
        // 严格单调递减
        for y in 0..15 {
            assert!(r_at(y) > r_at(y + 1), "y={y} 应严格递减");
        }
    }

    // —— G4 刀 2：clip 裁掉顶部——底行色位不变（t 相对 rect.y 不相对 vis.y）——
    #[test]
    fn fill_rect_gradient_v_clip_keeps_color_position() {
        let d = desc16();
        let mut fb_full = vec![0u8; d.need_bytes()];
        let mut fb_clip = vec![0u8; d.need_bytes()];
        let g = GradientV::two(WHITE, Color { r: 0, g: 0, b: 0 });
        // 全画
        let mut enc = CommandEncoder::new();
        enc.fill_rect_gradient_v(Rect::new(0, 0, 16, 16), g).unwrap();
        Queue::new().submit(&enc.finish(), &mut fb_full, &d, &PassDescriptor::load()).unwrap();
        // 只留 y>=8
        let mut enc = CommandEncoder::new();
        enc.push_clip(Rect::new(0, 8, 16, 8)).unwrap();
        enc.fill_rect_gradient_v(Rect::new(0, 0, 16, 16), g).unwrap();
        enc.pop_clip().unwrap();
        Queue::new().submit(&enc.finish(), &mut fb_clip, &d, &PassDescriptor::load()).unwrap();
        for y in 8..16 {
            assert_eq!(px(&fb_clip, 64, 3, y), px(&fb_full, 64, 3, y), "y={y} 色位应与全画一致");
        }
        assert_eq!(px(&fb_clip, 64, 3, 7) & 0xFF_FFFF, 0, "y=7 clip 外未写");
    }

    // —— G4 刀 2：整层 alpha 折算 ——
    #[test]
    fn fill_rect_gradient_v_scales_with_layer_alpha() {
        let d = desc16();
        let g = GradientV::two(WHITE, Color { r: 0, g: 0, b: 0 });
        let mut fb_full = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.fill_rect_gradient_v(Rect::new(0, 0, 16, 16), g).unwrap();
        Queue::new().submit(&enc.finish(), &mut fb_full, &d, &PassDescriptor::load()).unwrap();
        let mut fb_half = vec![0u8; d.need_bytes()];
        let mut enc = CommandEncoder::new();
        enc.push_layer(128).unwrap();
        enc.fill_rect_gradient_v(Rect::new(0, 0, 16, 16), g).unwrap();
        enc.pop_layer().unwrap();
        Queue::new().submit(&enc.finish(), &mut fb_half, &d, &PassDescriptor::load()).unwrap();
        for y in [0i32, 8, 15] {
            let (f, h) = ((px(&fb_full, 64, 3, y) >> 16) & 0xFF, (px(&fb_half, 64, 3, y) >> 16) & 0xFF);
            assert!(h < f, "y={y}: 半层应更暗 full={f} half={h}");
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

    #[test]
    fn transparent_refresh_preserves_holes_after_repeated_blends() {
        let desc = TextureDesc::new_alpha(16, 16, 64, TextureFormat::Rgbx).unwrap();
        let mut enc = CommandEncoder::new();
        enc.set_alpha(128).unwrap();
        enc.fill_rect(Rect::new(0, 0, 16, 16), WHITE).unwrap();
        let dl = enc.finish();
        let mut q = Queue::new();
        let mut reference = [0u8; 1024];
        q.submit_clear_transparent(&dl, &mut reference, &desc, None).unwrap();
        for regions in [[Rect::new(0, 0, 7, 16), Rect::new(8, 0, 8, 16)],
                        [Rect::new(0, 0, 16, 3), Rect::new(0, 0, 3, 16)]] {
            let mut fb = reference;
            for _ in 0..3 {
                q.submit_damage(&dl, &mut fb, &desc, &regions, true).unwrap();
                assert_eq!(px(&fb, 64, 7, 8), px(&reference, 64, 7, 8), "double blend in clean gap");
                assert_eq!(fb, reference);
            }
        }
    }

    #[test]
    fn transparent_lines_and_dense_tiles_match_union_of_clipped_draws() {
        let desc = TextureDesc::new_alpha(16, 16, 64, TextureFormat::Rgbx).unwrap();
        let mut enc = CommandEncoder::new();
        enc.set_alpha(150).unwrap();
        enc.draw_line(-3, 8, 19, 8, WHITE).unwrap();
        enc.fill_rect_rounded_a(Rect::new(0, 0, 16, 16), 3, RED, 120).unwrap();
        let dl = enc.finish();
        let mut q = Queue::new();
        let mut reference = [0u8; 1024];
        q.submit_clear_transparent(&dl, &mut reference, &desc, None).unwrap();
        for x in 4..=10 {
            let mut fb = [0x37; 1024];
            let clips = [Rect::new(x, 0, 16-x, 16), Rect::new(0, 0, 8, 16)];
            q.submit_damage(&dl, &mut fb, &desc, &clips, true).unwrap();
            for i in 0..fb.len() {
                let col = (i / 4 % 16) as i32;
                assert_eq!(fb[i], if col < 8 || col >= x { reference[i] } else { 0x37 });
            }
        }
    }

    #[test]
    fn transparent_copy_keeps_clean_source_and_gap() {
        let desc = TextureDesc::new_alpha(16, 16, 64, TextureFormat::Rgbx).unwrap();
        let mut fb = [0u8; 1024];
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(0, 0, 16, 16), RED).unwrap();
        enc.blit(Rect::new(0, 8, 16, 1), 0, 15).unwrap();
        let regions = [Rect::new(0, 15, 16, 1), Rect::new(0, 0, 16, 1)];
        Queue::new().submit_damage(&enc.finish(), &mut fb, &desc, &regions, true).unwrap();
        assert_eq!(px(&fb, 64, 0, 8), 0, "clean source overwritten");
        assert_eq!(px(&fb, 64, 0, 15), 0);
        assert_ne!(px(&fb, 64, 0, 0), 0);
    }

    #[test]
    fn masked_copy_matches_snapshot_for_all_directions() {
        let desc = TextureDesc::new_alpha(16, 16, 64, TextureFormat::Rgbx).unwrap();
        let clips = [Rect::new(9, 0, 5, 16), Rect::new(0, 9, 16, 5),
                     Rect::new(1, 0, 6, 16), Rect::new(0, 1, 16, 6)];
        let dirty = |x, y| (1..7).contains(&x) || (9..14).contains(&x)
            || (1..7).contains(&y) || (9..14).contains(&y);
        for dx in [-5, 0, 5] {
            for dy in [-5, 0, 5] {
                for alpha in [128, 255] {
                    let mut enc = CommandEncoder::new();
                    for i in 0..16 {
                        enc.fill_rect(Rect::new(i, 0, 1, 16), Color { r: i as u8 * 11, g: 11, b: 7 }).unwrap();
                        enc.fill_rect_a(Rect::new(0, i, 16, 1), Color { r: 1, g: i as u8 * 13, b: 8 }, 117).unwrap();
                    }
                    let mut fb = [0x33; 1024];
                    let mut base = fb;
                    let mut q = Queue::new();
                    let dl = enc.finish();
                    q.submit_damage(&dl, &mut base, &desc, &clips, true).unwrap();
                    let mut copy = CommandEncoder::new();
                    copy.set_alpha(alpha).unwrap();
                    copy.push_clip(Rect::new(2, 2, 12, 12)).unwrap();
                    copy.blit(Rect::new(0, 0, 16, 16), dx, dy).unwrap();
                    copy.pop_clip().unwrap();
                    let mut reference = base;
                    q.submit(&copy.finish(), &mut reference, &desc, &PassDescriptor::load()).unwrap();
                    let mut combined = CommandEncoder::new();
                    for cmd in dl.iter() { combined.record(*cmd).unwrap(); }
                    combined.set_alpha(alpha).unwrap();
                    combined.push_clip(Rect::new(2, 2, 12, 12)).unwrap();
                    combined.blit(Rect::new(0, 0, 16, 16), dx, dy).unwrap();
                    combined.pop_clip().unwrap();
                    q.submit_damage(&combined.finish(), &mut fb, &desc, &clips, true).unwrap();
                    for i in 0..1024 {
                        assert_eq!(fb[i], if dirty(i / 4 % 16, i / 64) { reference[i] } else { 0x33 },
                                   "dx={dx} dy={dy} alpha={alpha} byte={i}");
                    }
                }
            }
        }
    }

    #[test]
    fn damage_preflight_and_target_reads_are_atomic() {
        let desc = desc16();
        let mut fb = [0x91u8; 1024];
        let initial = fb;
        let top = Rect::new(0, 0, 16, 1);
        let bot = Rect::new(0, 15, 16, 1);
        let mut enc = CommandEncoder::new();
        enc.fill_rect(top, WHITE).unwrap();
        enc.blit(top, 0, 15).unwrap();
        let dl = enc.finish();
        let mut q = Queue::new();
        assert_eq!(q.submit_damage(&dl, &mut fb, &desc, &[top, Rect::new(2, 1, -1, 3)], true),
            Err(SubmitError::BadDirtyRect));
        assert_eq!(fb, initial);
        let mut bad = CommandEncoder::new();
        bad.fill_rect(top, WHITE).unwrap();
        bad.blit(Rect::new(16, 0, 1, 1), 0, 15).unwrap();
        assert_eq!(q.submit_damage(&bad.finish(), &mut fb, &desc, &[top, bot], true),
            Err(SubmitError::BlitSrcOutOfBounds { index: 1 }));
        assert_eq!(fb, initial);
        // 逆序矩形：若按片回放，先读底带时还看不到第一条命令写入的顶带。
        q.submit_damage(&dl, &mut fb, &desc, &[bot, top], false).unwrap();
        assert_eq!(px(&fb, 64, 0, 15), 0x00ff_ffff);
        assert_eq!(&fb[64..960], &initial[64..960]);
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
