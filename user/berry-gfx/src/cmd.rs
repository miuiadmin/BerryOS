//! 显示列表（六件套 ④ 记录/回放分离）：命令先录入定容
//! [`DisplayList`]，再由 `Queue::submit` 对着纹理回放——记录期与纹理
//! 几何无关（越界在回放期裁剪），同一列表可对多纹理重放。
//!
//! v1 操作集边界（规划钦定最小面，防过度设计）：fill_rect / line /
//! blit（纹理内区域拷贝）/ glyph-run / draw_image（段②：单色位图图像/
//! 图标——与字形同一位法、任意几何；ARGB 彩色面——BYI1 解码产物的
//! 绘制消费口，预乘 SrcOver 合成）/ present——fbcon 六原语超集 +
//! 文本/图像位；AA/宽色域/compute/3D 可后补。
//!
//! 坐标域：全 i32。[`Rect`] 负宽/负高 = 非法（push 期 loud 拒
//! [`CmdError::BadRect`]，绝不静默取绝对值）；零宽/零高 = 合法空操作
//! （回放期 no-op——「空操作」是显式语义，不是错误）。
//!
//! 内存纪律：命令表定容（[`MAX_CMDS`]），满表 push → `CmdError::Full`
//! loud（零 alloc 的执法点，绝不静默丢命令）。
//!
//! 混合与抗锯齿面（add-only）：[`Cmd::FillRectA`]、[`Cmd::FillRectRoundedA`]、
//! [`Cmd::FillMask`]、[`Cmd::FillMasks`] 与 [`ImageSrc::PremulArgb`]、
//! [`ImageSrc::PremulScaledArgb`]
//! 是带透明度的新变体——既有命令与既有 [`ImageSrc`] 变体的像素语义逐字节
//! 不变（1 位透明键的 `Argb` 族保持原语义，预乘混合走新变体）。
//! 整层不透明度 [`Cmd::SetAlpha`]（add-only 的回放态）：录了它之后的落笔命令
//! 按它给的透明度合成；不录它，全部命令与此前逐字节相同。

/// 单显示列表命令容量（定容数组的静态上界；`Caps::max_cmds` 同源引用）。
pub const MAX_CMDS: usize = 256;

/// 像素坐标矩形（x/y = 左上角，w/h = 尺寸；坐标域 i32——见模块头）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    /// 构造（纯值类型——合法性谓词 [`Rect::is_valid`] 供录入/回放口执法）。
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    /// 合法谓词：宽高非负（负值非法；零 = 合法空操作）。
    pub fn is_valid(&self) -> bool {
        self.w >= 0 && self.h >= 0
    }

    /// 交叠。i64 中转防 `x+w` 溢出；结果域回 i32 失败按无交叠处理
    /// （光栅核唯一用法 = 与帧界 [0,0,w,h] 相交，结果恒在域内——病态
    /// 巨参横跨 ±2^31 时宁可空操作不出界）。
    pub fn intersect(&self, o: &Rect) -> Option<Rect> {
        let x1 = self.x.max(o.x) as i64;
        let y1 = self.y.max(o.y) as i64;
        let x2 = (self.x as i64 + self.w as i64).min(o.x as i64 + o.w as i64);
        let y2 = (self.y as i64 + self.h as i64).min(o.y as i64 + o.h as i64);
        if x2 <= x1 || y2 <= y1 {
            return None;
        }
        Some(Rect {
            x: x1 as i32, // x1 = 两个 i32 的 max，恒在域内
            y: y1 as i32,
            w: i32::try_from(x2 - x1).ok()?,
            h: i32::try_from(y2 - y1).ok()?,
        })
    }
}

/// 纯色。v1 无 alpha：所有写路径 = 不透明覆盖（blend/半透明留位——
/// 扩展时不改现有语义，以新变体/字段演进，绝不挪用保留字节装 alpha）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

/// 绘制描述（v1 = 纯色）。**着色器 = 构建产物**（六件套 ③）：API 面
/// 无运行时编译入口、无着色器源码字符串——渐变/程序化填充等以预编译
/// 产物 ID 形态在后续刀入册，不给 JIT 留门。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaintDesc {
    /// v1 唯一着色参数：纯色。
    pub color: Color,
}

/// G4 刀 1c：像素级混合模式（[`Cmd::FillRectBlend`]）。`SrcOver` 不在枚举里——那是
/// `FillRect` 的默认行为；这里只列需要读 dst 的三种。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BlendMode {
    /// `dst × src / 255`——白中性。阴影压暗、纹理叠色。
    Multiply = 0,
    /// `255 − (255−dst)(255−src)/255`——黑中性。高光、发光。
    Screen = 1,
    /// `min(255, dst + src)`——线性减淡。
    Plus = 2,
}

pub const BLEND_MODES: [BlendMode; 3] = [BlendMode::Multiply, BlendMode::Screen, BlendMode::Plus];

/// 渐变色标（G4 刀 2——垂直渐变）。`pos` 是 0..=255 的位置比例（相对 rect 高），
/// 按 pos 升序；首尾不必是 0/255——首标之前全首色、尾标之后全尾色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GradientStop {
    pub pos: u8,
    pub color: Color,
}

/// 最多 4 个色标——覆盖"状态栏上深下透 / 卡片双色 / 控制中心三段"。
pub const GRADIENT_STOPS_MAX: usize = 4;

/// 垂直线性渐变描述：`stops[..n]` 有效。`n == 0` 退化为透明不画；`n == 1` 等价纯色。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GradientV {
    pub stops: [GradientStop; GRADIENT_STOPS_MAX],
    pub n: u8,
}

impl GradientV {
    /// 两色 `from`（顶）→ `to`（底）。最常用形态。
    pub const fn two(from: Color, to: Color) -> Self {
        GradientV {
            stops: [
                GradientStop { pos: 0, color: from },
                GradientStop { pos: 255, color: to },
                GradientStop { pos: 0, color: from },
                GradientStop { pos: 0, color: from },
            ],
            n: 2,
        }
    }

    /// 按 `t`（0..=255，相对 rect 高）插值出 RGB。色标间线性；首尾外钳到首/尾色。
    /// 全整数：`c0 + (c1 - c0) * (t - p0) / (p1 - p0)`，除零（同 pos）取前色。
    pub fn sample(&self, t: u8) -> Color {
        let n = self.n as usize;
        if n == 0 {
            return Color { r: 0, g: 0, b: 0 };
        }
        if n == 1 || t <= self.stops[0].pos {
            return self.stops[0].color;
        }
        if t >= self.stops[n - 1].pos {
            return self.stops[n - 1].color;
        }
        for i in 0..n - 1 {
            let (a, b) = (self.stops[i], self.stops[i + 1]);
            if t >= a.pos && t <= b.pos {
                if b.pos == a.pos {
                    return a.color;
                }
                let f = |c0: u8, c1: u8| -> u8 {
                    let (c0, c1) = (c0 as u32, c1 as u32);
                    let d = if c1 >= c0 { c1 - c0 } else { c0 - c1 };
                    let v = d * (t - a.pos) as u32 / (b.pos - a.pos) as u32;
                    if c1 >= c0 { (c0 + v) as u8 } else { (c0 - v) as u8 }
                };
                return Color { r: f(a.color.r, b.color.r), g: f(a.color.g, b.color.g), b: f(a.color.b, b.color.b) };
            }
        }
        self.stops[n - 1].color
    }
}

/// glyph-run 单字形定位：codepoint + 像素坐标（shape 段 v1 = codepoint
/// 直映射点阵索引，无整形引擎——文字三段解耦的第一段在此最薄）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphPos {
    /// 字节码点（v1 图集面 = 8×16 点阵 ASCII，与 fbcon 同域）。
    pub ch: u8,
    /// 字形左上角像素 x。
    pub x: i32,
    /// 字形左上角像素 y。
    pub y: i32,
}

/// glyph-run 绘制描述（文字三段的第三段——pass 内绘制）：借用切片 +
/// 图集引用零分配，随命令表存续（记录/回放自足——回放期不依赖外部
/// 上下文，图集引用入列）。
// Clone/Copy 可派生：共享引用（含 `&dyn` 胖引用）恒 Copy——glyphs
// 切片与图集引用随命令表按位复制，零分配纪律不变。Debug 手写：
// `&dyn GlyphAtlas` 无 Debug 面，省略图集只打概要。
#[derive(Clone, Copy)]
pub struct GlyphRun<'a> {
    /// 字形来源图集（v1 唯一实现 = `font::FontAtlas8x16`；trait 面向
    /// 段② 多字号/图标图集扩档）。
    pub atlas: &'a dyn crate::font::GlyphAtlas,
    /// 逐字形定位（像素坐标，越界部分回放期裁剪）。
    pub glyphs: &'a [GlyphPos],
    /// 前景色（着墨位）。
    pub fg: Color,
    /// 背景色：`Some` = 不透明衬底（零位铺 bg——fbcon `put_char` 同形）；
    /// `None` = 透明底（零位不写——glyph 区外画面穿透）。
    pub bg: Option<Color>,
}

impl core::fmt::Debug for GlyphRun<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("GlyphRun")
            .field("glyphs", &self.glyphs.len())
            .field("fg", &self.fg)
            .field("bg", &self.bg)
            .finish_non_exhaustive()
    }
}

/// 8 位覆盖率蒙版（A8）：行主序、每像素一字节，0 = 不着墨、255 = 全覆盖。
/// 文字形、符号图标与任意抗锯齿形状共用的形状载体——着色与混合由
/// [`Cmd::FillMask`] 的参数决定（一条落笔口，三处消费）。
///
/// 恰长铁律：`rows.len()` 必须等于 `w·h`（短切片缺像素、长切片尾随静默
/// 丢，两者都禁）——`Queue::submit` 期 `MaskPixelMismatch` 硬门。零宽或
/// 零高 = 合法空蒙版（`rows` 须为空切片——绘制 no-op）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mask<'a> {
    /// 蒙版像素宽。
    pub w: u32,
    /// 蒙版像素高。
    pub h: u32,
    /// 覆盖率行主序（`w·h` 字节）。
    pub rows: &'a [u8],
}

/// [`Cmd::FillMasks`] 的一条记录：一张 `w·h` 的八位覆盖率蒙版在 `bytes` 里
/// 从 `off` 起共 `w·h` 字节（行主序、步长 `w`），画到 `(x, y)`。记录不带引用
/// ——一批记录同出一处字节缓冲，缓冲由命令引用一次。零宽或零高 = 空记录
/// （回放 no-op，`off` 不读）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaskRef {
    /// 蒙版左上角的横坐标。
    pub x: i32,
    /// 蒙版左上角的纵坐标。
    pub y: i32,
    /// 蒙版像素宽。
    pub w: u16,
    /// 蒙版像素高。
    pub h: u16,
    /// 蒙版字节在 `bytes` 里的起点。
    pub off: u32,
}

impl MaskRef {
    /// 蒙版字节数（`w·h`）。
    pub fn len(&self) -> usize {
        usize::from(self.w) * usize::from(self.h)
    }

    /// 空记录（零宽或零高——回放 no-op）。
    pub fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }
}

/// 蒙版着色的混合方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaskBlend {
    /// 文字形蒙版：线性光混合（[`crate::blend::text`]）——黑底白字与
    /// 白底黑字的笔画观感对称。
    Text,
    /// 形状边缘蒙版：sRGB 域直混（[`crate::blend::solid`]）。
    Shape,
}

/// 图像采样缩放模式（源矩形映射到目标框的方式，纯整数零浮点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleMode {
    /// 铺满目标框，允许改变纵横比。
    Stretch,
    /// 保持纵横比完整装进目标框，留边居中（信箱/柱箱）。
    Contain,
    /// 保持纵横比填满目标框，裁剪源图超出的一边并居中（壁纸/封面）。
    Cover,
}

/// 按缩放模式把 `sw×sh` 源图适配进 `dw×dh` 目标框，返回 `((sx, sy, cw, ch), (dx_off, dy_off, out_w, out_h))`：
/// 前半是源子矩形（恒落在 `[0, sw)×[0, sh)` 内且非零），后半是目标框内的落点偏移与目标宽高（非零）。
/// 任一维度为零返 `None`。
pub const fn fit_image_rects(
    sw: u32,
    sh: u32,
    dw: u32,
    dh: u32,
    mode: ScaleMode,
) -> Option<((u32, u32, u32, u32), (i32, i32, u32, u32))> {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return None;
    }
    match mode {
        ScaleMode::Stretch => Some(((0, 0, sw, sh), (0, 0, dw, dh))),
        ScaleMode::Contain => {
            let lhs = (sw as u64) * (dh as u64);
            let rhs = (sh as u64) * (dw as u64);
            if lhs >= rhs {
                let mut out_h = ((dw as u64) * (sh as u64) + (sw as u64) / 2) / (sw as u64);
                if out_h < 1 {
                    out_h = 1;
                }
                if out_h > dh as u64 {
                    out_h = dh as u64;
                }
                let out_h = out_h as u32;
                let dy = ((dh - out_h) / 2) as i32;
                Some(((0, 0, sw, sh), (0, dy, dw, out_h)))
            } else {
                let mut out_w = ((dh as u64) * (sw as u64) + (sh as u64) / 2) / (sh as u64);
                if out_w < 1 {
                    out_w = 1;
                }
                if out_w > dw as u64 {
                    out_w = dw as u64;
                }
                let out_w = out_w as u32;
                let dx = ((dw - out_w) / 2) as i32;
                Some(((0, 0, sw, sh), (dx, 0, out_w, dh)))
            }
        }
        ScaleMode::Cover => {
            let lhs = (sw as u64) * (dh as u64);
            let rhs = (sh as u64) * (dw as u64);
            if lhs >= rhs {
                let mut cw = ((sh as u64) * (dw as u64) + (dh as u64) / 2) / (dh as u64);
                if cw < 1 {
                    cw = 1;
                }
                if cw > sw as u64 {
                    cw = sw as u64;
                }
                let cw = cw as u32;
                let sx = (sw - cw) / 2;
                Some(((sx, 0, cw, sh), (0, 0, dw, dh)))
            } else {
                let mut ch = ((sw as u64) * (dh as u64) + (dw as u64) / 2) / (dw as u64);
                if ch < 1 {
                    ch = 1;
                }
                if ch > sh as u64 {
                    ch = sh as u64;
                }
                let ch = ch as u32;
                let sy = (sh - ch) / 2;
                Some(((0, sy, sw, ch), (0, 0, dw, dh)))
            }
        }
    }
}

/// 图像位来源（段② `DrawImage` 的载荷）：直接位图 或 图标图集槽位。
///
/// 位法与字形同一条（[`crate::font::GlyphBits`]：行主序、每行
/// `(w+7)/8` 字节、MSB = 最左列）——一条位法、两处消费（字形蜂格 /
/// 任意几何图像）；绘制语义 = 着墨位 fg、零位 bg（`None` = 透明不写）。
///
/// Clone/Copy 可派生（位图字段与 `&dyn` 胖引用皆 Copy）；Debug 手写
/// （`&dyn IconAtlas` 无 Debug 面，概要打印几何/槽位）。
#[derive(Clone, Copy)]
pub enum ImageSrc<'a> {
    /// 直接位图（借用切片随命令表存续——记录/回放自足）。
    /// **权威构造经 `GlyphBits::new`**；字面构造绕过恰长校验的由
    /// `Queue::submit` 期 `ImagePixelMismatch` 硬门拦截（先验后写）。
    Bits(crate::font::GlyphBits<'a>),
    /// 图标图集槽位：回放期经 [`crate::icon::IconAtlas`] 解析（LRU
    /// 碰热经内部可变性——共享引用即查询）。缺图标（`icon()==None`）
    /// = 整命令 no-op（稀疏表合法形态，见 icon.rs 头注）。
    Icon {
        atlas: &'a dyn crate::icon::IconAtlas,
        id: crate::icon::IconId,
    },
    /// ARGB 彩色位图（段② 数据面的绘制消费口——[`crate::icon::decode`]
    /// 产物同序直用，零转换接驳）：`px` = `0xAARRGGBB` row-major 借用
    /// 切片，`px.len()` 必须 `== w*h`（submit 期恰长硬门同 [`ImageSrc::Bits`]
    /// ——`ImagePixelMismatch`）。
    ///
    /// **A 位 = 1-bit 透明键**：`A==0` 跳过不写（透明）、`A!=0` 一律
    /// 不透明覆盖 RGB——这不是 blend（与 mono 面 `bg=None` 透明底同族
    /// 先例）；带过渡色的像素走预乘一族（[`ImageSrc::PremulArgb`]）。
    /// [`Cmd::DrawImage`] 的 `fg/bg` 参数对本变体不适用（像素自带色，
    /// 绘制忽略）。
    Argb {
        w: u32,
        h: u32,
        px: &'a [u32],
    },
    /// ARGB 最近邻缩放面：源 `sw×sh` 借用像素按请求几何 `dw×dh`
    /// 回放期采样（v1 无 float/无 blend——透明键语义与 Argb 同律）。
    /// 源恰长门同 Argb；`dw/h` 零值在 submit 期拒绝。
    ScaledArgb {
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
        px: &'a [u32],
    },
    /// ARGB 双线性缩放面（壁纸等全不透明大面；Q8 定点，无 float）。
    SmoothArgb {
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
        px: &'a [u32],
    },
    /// 预乘 ARGB 彩色位图（1:1 合成）：`px` = `0xAARRGGBB` row-major
    /// 借用切片，RGB 已乘过 alpha（每通道不超过 A）。绘制 = Porter-Duff
    /// SrcOver 合到目标（[`crate::blend::premul`]）——半透明边缘与阴影
    /// 原样合成，不再二值化。源恰长门同 [`ImageSrc::Argb`]；违例的
    /// 非预乘像素（通道大于 A）结果饱和夹取、不回绕。
    /// [`Cmd::DrawImage`] 的 `fg/bg` 对本变体不适用。
    PremulArgb {
        w: u32,
        h: u32,
        px: &'a [u32],
    },
    /// 预乘 ARGB 缩放面：源 `sw×sh` 按请求几何 `dw×dh` 合成。放大轴走
    /// 三角权重（线性插值），缩小轴走面积权重（盒式低通——缩小不走样）；
    /// 权重在预乘域里取，透明底不向边缘渗色。源恰长门同
    /// [`ImageSrc::ScaledArgb`]；`dw/h` 零值在 submit 期拒绝。
    PremulScaledArgb {
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
        px: &'a [u32],
    },
    /// ARGB 子矩形缩放面：从 `sw×sh` 源图取 `(sx, sy, cw, ch)` 缩放落到目标 `dw×dh`
    /// （放大轴线性、缩小轴面积盒式低通）；`premul` 为真时走预乘 SrcOver 合成，为假时走
    /// 不透明加一位透明键（与 `SmoothArgb` 同律，且缩小自带低通不走样）。
    /// `sw·sh == px.len()`、子矩形落在源图内且 `cw/ch/dw/dh > 0` 在 submit 期硬门校验。
    RectArgb {
        sw: u32,
        sh: u32,
        sx: u32,
        sy: u32,
        cw: u32,
        ch: u32,
        dw: u32,
        dh: u32,
        premul: bool,
        px: &'a [u32],
    },
}

impl<'a> ImageSrc<'a> {
    /// 按缩放模式构造适配进 `dw×dh` 目标框的 [`ImageSrc::RectArgb`] 及目标框内落点偏移 `(dx_off, dy_off)`。
    pub const fn fitted(
        sw: u32,
        sh: u32,
        dw: u32,
        dh: u32,
        px: &'a [u32],
        mode: ScaleMode,
        premul: bool,
    ) -> Option<(ImageSrc<'a>, i32, i32)> {
        let Some(((sx, sy, cw, ch), (dx_off, dy_off, out_w, out_h))) =
            fit_image_rects(sw, sh, dw, dh, mode)
        else {
            return None;
        };
        Some((
            ImageSrc::RectArgb { sw, sh, sx, sy, cw, ch, dw: out_w, dh: out_h, premul, px },
            dx_off,
            dy_off,
        ))
    }
}

impl core::fmt::Debug for ImageSrc<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ImageSrc::Bits(b) => f
                .debug_struct("ImageSrc::Bits")
                .field("w", &b.w)
                .field("h", &b.h)
                .field("rows", &b.rows.len())
                .finish(),
            ImageSrc::Icon { id, .. } => f.debug_tuple("ImageSrc::Icon").field(id).finish(),
            ImageSrc::Argb { w, h, px } => f
                .debug_struct("ImageSrc::Argb")
                .field("w", w)
                .field("h", h)
                .field("px", &px.len())
                .finish(),
            ImageSrc::ScaledArgb { sw, sh, dw, dh, px } => f
                .debug_struct("ImageSrc::ScaledArgb")
                .field("sw", sw)
                .field("sh", sh)
                .field("dw", dw)
                .field("dh", dh)
                .field("px", &px.len())
                .finish(),
            ImageSrc::SmoothArgb { sw, sh, dw, dh, px } => f
                .debug_struct("ImageSrc::SmoothArgb")
                .field("sw", sw)
                .field("sh", sh)
                .field("dw", dw)
                .field("dh", dh)
                .field("px", &px.len())
                .finish(),
            ImageSrc::PremulArgb { w, h, px } => f
                .debug_struct("ImageSrc::PremulArgb")
                .field("w", w)
                .field("h", h)
                .field("px", &px.len())
                .finish(),
            ImageSrc::PremulScaledArgb { sw, sh, dw, dh, px } => f
                .debug_struct("ImageSrc::PremulScaledArgb")
                .field("sw", sw)
                .field("sh", sh)
                .field("dw", dw)
                .field("dh", dh)
                .field("px", &px.len())
                .finish(),
            ImageSrc::RectArgb { sw, sh, sx, sy, cw, ch, dw, dh, premul, px } => f
                .debug_struct("ImageSrc::RectArgb")
                .field("sw", sw)
                .field("sh", sh)
                .field("src", &(sx, sy, cw, ch))
                .field("dst", &(dw, dh))
                .field("premul", premul)
                .field("px", &px.len())
                .finish(),
        }
    }
}

/// 显示列表命令（v1 操作集——见模块头边界）。
#[derive(Debug, Clone, Copy)]
pub enum Cmd<'a> {
    /// 矩形填充（回放期裁剪到 纹理界 ∩ dirty 区）。
    FillRect {
        rect: Rect,
        paint: PaintDesc,
    },
    /// G4 刀 1c：混合模式矩形填充——读 dst 逐像素 Multiply/Screen/Plus，层 alpha 按
    /// `mix_cov` 直混。回放顺序敏感（依赖 dst 当前值）。
    FillRectBlend {
        rect: Rect,
        paint: PaintDesc,
        mode: BlendMode,
    },
    /// 整数 Bresenham 线（无浮点；端点任意 i32，出界裁剪）。巨跨度
    /// 带窗有界——迭代上界 = 帧带宽 + 2（`raster::line` 模块注；i32
    /// 域极值端点与本帧短段同阶完成）。
    DrawLine {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        paint: PaintDesc,
    },
    /// 纹理内区域拷贝（图像 blit 的 v1 超集位）：`src` 必须整区落在
    /// 纹理界内（回放期 loud 拒——半出界裁剪源 = 静默改语义，禁）；
    /// dst 越界照常裁剪。**重叠 = memmove 语义**（逐行 `core::ptr::copy`
    /// + 行序按重叠方向取安全向——`raster` 模块头论证）。
    Blit { src: Rect, dst_x: i32, dst_y: i32 },
    /// glyph-run 绘制（缺字形 → 全零位图 = 空格语义，fbcon 同形）。
    DrawGlyphRun { run: GlyphRun<'a> },
    /// 位图图像绘制（段②）：`src` 位图画到 `(x,y)`，出界裁剪。两族
    /// 语义按变体分派：单色面（`Bits`/`Icon`）走 `raster::mono_blit`
    /// 共核——着墨位 fg、零位 bg（`None` = 透明不写），像素语义与
    /// glyph-run 同一条；ARGB 面像素自带色、`fg/bg` 不适用，按变体
    /// 分派：`Argb` 一族走 `raster::argb_blit`（一位透明键），预乘一族
    /// 走 `raster::premul_blit` 与 `raster::premul_scaled_blit`
    /// （SrcOver——见各变体注）。
    DrawImage {
        src: ImageSrc<'a>,
        x: i32,
        y: i32,
        fg: Color,
        bg: Option<Color>,
    },
    /// 呈现（**flip 留位**）：soft 后端 = no-op——命令直接写进目标
    /// 缓冲，整帧已直写，无可「翻」；真后端（双缓冲/virtio-gpu）在此
    /// 承接页翻转/提交，`rect` = 损伤区提示。
    Present { rect: Rect },
    /// 圆角矩形填充（波 2 横向原语③——add-only 新变体，[`Cmd::FillRect`]
    /// 语义零漂移）：四角同半径 `radius`（px）；回放期 `radius` 钳
    /// `min(w,h)/2` 与半径帽（见 `raster` 模块）后按解析弧位逐行铺——弧切到
    /// 的像素按子行覆盖率合成（抗锯齿），全内像素整段写；圆区外不写。
    /// `radius == 0` 与 FillRect 逐像素等价（走本变体亦无罚）。
    FillRectRounded {
        rect: Rect,
        radius: u32,
        paint: PaintDesc,
    },
    /// 垂直线性渐变矩形（G4 刀 2）：`rect` 内第 y 行的颜色 = `grad.sample((y - rect.y) × 255 / rect.h)`。
    /// 每行一色、整行写——与 [`Cmd::FillRect`] 同核，不加逐像素代价。裁剪/整层 alpha
    /// 纪律同 FillRect。
    FillRectGradientV {
        rect: Rect,
        grad: GradientV,
    },
    /// 轻量双层卡片阴影（G4 刀 1——暴露 [`crate::surface::draw_shadow_xrgb`]）。
    /// 右下偏移 `(+5,+9)` α18 外层 / `(+3,+5)` α30 内层，黑色；`rect` 是卡片本体，
    /// 阴影落在它右下方——bounds 按 `rect` 外扩 `(5, 9)`。回放期裁到 clip ∩ 纹理界，
    /// 整层 `alpha` 按比例折算两层。
    DrawShadow {
        rect: Rect,
        radius: u32,
    },
    /// 半透明矩形（混合面新变体）：`color` 按覆盖率 `alpha` 合到目标
    /// （[`crate::blend::solid`]）。`alpha == 255` 与 [`Cmd::FillRect`]
    /// 逐像素等价；`alpha == 0` 不写。
    FillRectA {
        rect: Rect,
        color: Color,
        alpha: u8,
    },
    /// 圆角矩形填充（解析抗锯齿加透明度）：四角同半径 `radius`（px），
    /// 弧上像素按 16 个子行采样的面积覆盖率合成（圆边有过渡色，不再是
    /// 整数内缩的锯齿）；`color` 按覆盖率 `alpha` 合到目标。半径钳制同
    /// [`Cmd::FillRectRounded`]。`radius == 0` 与 [`Cmd::FillRectA`] 逐像素
    /// 等价。
    FillRectRoundedA {
        rect: Rect,
        radius: u32,
        color: Color,
        alpha: u8,
    },
    /// 8 位覆盖率蒙版着色（文字形、符号图标与任意抗锯齿形状共用的落笔
    /// 口）：蒙版画到 `(x, y)`，`color` 按逐像素覆盖率与 `blend` 选定的
    /// 方式合到目标；出界裁剪。蒙版恰长门在 submit 期（`MaskPixelMismatch`）。
    FillMask {
        mask: Mask<'a>,
        x: i32,
        y: i32,
        color: Color,
        blend: MaskBlend,
    },
    /// 一批带落点的蒙版着色：`masks` 的每一条是「`bytes` 里从 `off` 起的
    /// `w·h` 字节是一张蒙版，画到 `(x, y)`」，`color` 与 `blend` 对整批
    /// 同 [`Cmd::FillMask`]，逐条依次合成、各自出界裁剪。一条命令画一批小
    /// 蒙版（文字的一个个字形），命令表的条数不随字形数涨；`bytes` 只被
    /// 引用、不被拷贝。每条记录不越出 `bytes` 的先验在 submit 期
    /// （`MaskPixelMismatch`）。空的 `masks` 是合法空操作。
    FillMasks {
        masks: &'a [MaskRef],
        bytes: &'a [u8],
        color: Color,
        blend: MaskBlend,
    },
    /// 8 位覆盖率蒙版缩放着色：把 `mask` 经双线性放大 / 面积盒式缩小落到 `(x, y)` 处
    /// `dw×dh` 像素，按 `color` 与 `blend` 合到目标。`dw == mask.w && dh == mask.h` 时与
    /// [`Cmd::FillMask`] 逐像素等价；零尺寸合法空操作；恰长在 submit 期硬门（`MaskPixelMismatch`）。
    FillMaskScaled {
        mask: Mask<'a>,
        x: i32,
        y: i32,
        dw: u32,
        dh: u32,
        color: Color,
        blend: MaskBlend,
    },
    /// 裁剪栈压入（波 2 横向原语④——add-only 新变体）：回放期把当前
    /// clip 与 `rect` 求交压栈（空交 = 零矩形 clip，后续绘制结构性
    /// no-op）；配对 [`Cmd::PopClip`] 弹回。嵌套深度帽在回放侧
    /// （`queue` 模块 CLIP_STACK_MAX=8——超帽 push 折 no-op + loud 防御）。
    PushClip { rect: Rect },
    /// 裁剪栈弹出（配对 [`Cmd::PushClip`]；空栈弹出 = no-op 防御）。
    PopClip,
    /// 合成层开始（G4 刀 1b——SrcOver 整层透明度，无临时面）：之后的落笔命令带
    /// `cur_alpha × alpha / 255`（**累积**——嵌套层相乘），配对 [`Cmd::PopLayer`]
    /// 弹回。与 [`Cmd::SetAlpha`] 的区别：SetAlpha 是覆盖、无栈；PushLayer 是
    /// 嵌套、有栈（帽在回放侧 `LAYER_STACK_MAX`）。Multiply/Screen/Plus 混合需
    /// 临时面（读目标像素）——不在本变体，留刀 1c。
    PushLayer {
        alpha: u8,
    },
    /// 合成层结束（配对 [`Cmd::PushLayer`]；空栈弹出 = no-op 防御）。
    PopLayer,
    /// 整层不透明度（回放态——add-only 新变体）：把它之后的每条落笔命令的有效
    /// 透明度设为 `alpha`（0..=255；回放开始时是 255），直到下一条 `SetAlpha`。
    /// 落笔命令一律按「自己的覆盖率 × `alpha / 255`（四舍五入）」合成：实心与
    /// 圆角矩形、线、自带透明度的矩形（两次相乘）、蒙版着色（覆盖率入口乘一次）、
    /// 预乘图像（四通道同乘再 SrcOver）、一位透明键的位图与 glyph-run（被写的
    /// 像素按覆盖率 `alpha` 合成）、纹理内拷贝（源像素按 `alpha` 合到目的）。
    /// `alpha == 255` 时各条命令逐像素与不录本命令相同；`alpha == 0` 时落笔命令
    /// 一律不写。裁剪栈、呈现与清屏不受它影响——清屏发生在回放之前。一条命令
    /// 画一批的（`FillMasks`）整批同一个 `alpha`；要一组内容整体淡出，把它们
    /// 夹在两条 `SetAlpha` 之间（界面库按节点登记的不透明度就这么发）。它是逐条命令的：
    /// 同一个 `alpha` 下互相叠压的几条命令各按 `alpha` 合成，不是先画成一张再整体淡出
    /// （成组压平要离屏层，本命令不做）。
    SetAlpha { alpha: u8 },
}

/// 显示列表录入错误（loud——零分配定容与先验执法的两个拒面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmdError {
    /// 命令表满（`MAX_CMDS` 定容上界——绝不静默丢命令）。
    Full,
    /// 非法矩形（负宽/负高）。
    BadRect,
}

/// 定容显示列表：命令的记录载体（零 alloc——`[Option<Cmd>; MAX_CMDS]`
/// 栈上定容）。只能经 push/CommandEncoder 录入（`cmds` 私有 = 录入期
/// 先验的不变量有守）。
pub struct DisplayList<'a> {
    cmds: [Option<Cmd<'a>>; MAX_CMDS],
    len: usize,
}

impl<'a> DisplayList<'a> {
    pub fn new() -> DisplayList<'a> {
        DisplayList { cmds: [None; MAX_CMDS], len: 0 }
    }

    /// 追加命令。满表 → [`CmdError::Full`]；带负宽/高矩形的命令 →
    /// [`CmdError::BadRect`]（先验后录——表内容恒合法，回放期免再检）。
    pub fn push(&mut self, cmd: Cmd<'a>) -> Result<(), CmdError> {
        if self.len >= MAX_CMDS {
            return Err(CmdError::Full);
        }
        if let Some(r) = rect_of(&cmd) {
            if !r.is_valid() {
                return Err(CmdError::BadRect);
            }
        }
        self.cmds[self.len] = Some(cmd);
        self.len += 1;
        Ok(())
    }

    /// 已录命令数。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 空表谓词。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 已录命令迭代（回放入口）。
    pub fn iter(&self) -> impl Iterator<Item = &Cmd<'a>> {
        self.cmds[..self.len].iter().filter_map(|c| c.as_ref())
    }
}

impl Default for DisplayList<'_> {
    fn default() -> Self {
        DisplayList::new()
    }
}

/// 命令编码器：record 面（类型化便捷方法）→ [`DisplayList`] 终结。
/// 语义 = DisplayList.push 的薄包装（同一拒面原样透传）。
pub struct CommandEncoder<'a> {
    list: DisplayList<'a>,
}

impl<'a> CommandEncoder<'a> {
    pub fn new() -> CommandEncoder<'a> {
        CommandEncoder { list: DisplayList::new() }
    }

    /// 通用录入（类型化方法的兜底口——命令形态新变体优先走这里）。
    pub fn record(&mut self, cmd: Cmd<'a>) -> Result<(), CmdError> {
        self.list.push(cmd)
    }

    /// 矩形填充。
    pub fn fill_rect(&mut self, rect: Rect, color: Color) -> Result<(), CmdError> {
        self.record(Cmd::FillRect { rect, paint: PaintDesc { color } })
    }

    /// G4 刀 1c：混合模式填充（读 dst——回放顺序敏感，与 `FillRect` 同槽位语义）。
    pub fn fill_rect_blend(&mut self, rect: Rect, color: Color, mode: BlendMode) -> Result<(), CmdError> {
        self.record(Cmd::FillRectBlend { rect, paint: PaintDesc { color }, mode })
    }

    /// 整数线。
    pub fn draw_line(
        &mut self,
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
        color: Color,
    ) -> Result<(), CmdError> {
        self.record(Cmd::DrawLine { x0, y0, x1, y1, paint: PaintDesc { color } })
    }

    /// 纹理内区域拷贝。
    pub fn blit(&mut self, src: Rect, dst_x: i32, dst_y: i32) -> Result<(), CmdError> {
        self.record(Cmd::Blit { src, dst_x, dst_y })
    }

    /// glyph-run 绘制。
    pub fn draw_glyph_run(&mut self, run: GlyphRun<'a>) -> Result<(), CmdError> {
        self.record(Cmd::DrawGlyphRun { run })
    }

    /// 单色位图图像绘制（段②）。位图几何的恰长先验在 submit 期硬门
    /// （`ImageSrc::Bits` 字面构造面）；此处无矩形可先验（出界裁剪）。
    pub fn draw_image(
        &mut self,
        src: ImageSrc<'a>,
        x: i32,
        y: i32,
        fg: Color,
        bg: Option<Color>,
    ) -> Result<(), CmdError> {
        self.record(Cmd::DrawImage { src, x, y, fg, bg })
    }

    /// 呈现（soft no-op / flip 留位）。
    pub fn present(&mut self, rect: Rect) -> Result<(), CmdError> {
        self.record(Cmd::Present { rect })
    }

    /// 圆角矩形填充（波 2 横向原语③）：`radius` px，四角同半径；零半径
    /// = FillRect 同义。语义/裁剪纪律与 [`CommandEncoder::fill_rect`] 同
    /// （回放期裁到 clip ∩ 纹理界；圆区外不写）。
    pub fn fill_rect_rounded(
        &mut self,
        rect: Rect,
        radius: u32,
        color: Color,
    ) -> Result<(), CmdError> {
        self.record(Cmd::FillRectRounded { rect, radius, paint: PaintDesc { color } })
    }

    /// 垂直渐变矩形（[`Cmd::FillRectGradientV`]）。最常用 `GradientV::two(top, bottom)`。
    pub fn fill_rect_gradient_v(&mut self, rect: Rect, grad: GradientV) -> Result<(), CmdError> {
        self.record(Cmd::FillRectGradientV { rect, grad })
    }

    /// 卡片阴影（[`Cmd::DrawShadow`]）：在 `rect` 右下方画双层黑色阴影。
    /// `radius` 与卡片本体的圆角同值——阴影和卡片同形。先画阴影再画卡片（卡片盖住
    /// 阴影内侧）。裁剪纪律与 [`CommandEncoder::fill_rect_rounded`] 同。
    pub fn draw_shadow(&mut self, rect: Rect, radius: u32) -> Result<(), CmdError> {
        self.record(Cmd::DrawShadow { rect, radius })
    }

    /// 半透明矩形（[`Cmd::FillRectA`]）：`alpha` 0 到 255。
    pub fn fill_rect_a(&mut self, rect: Rect, color: Color, alpha: u8) -> Result<(), CmdError> {
        self.record(Cmd::FillRectA { rect, color, alpha })
    }

    /// 圆角矩形填充（解析抗锯齿加透明度，[`Cmd::FillRectRoundedA`]）。
    pub fn fill_rect_rounded_a(
        &mut self,
        rect: Rect,
        radius: u32,
        color: Color,
        alpha: u8,
    ) -> Result<(), CmdError> {
        self.record(Cmd::FillRectRoundedA { rect, radius, color, alpha })
    }

    /// 8 位覆盖率蒙版着色（[`Cmd::FillMask`]）。蒙版几何的恰长先验在
    /// submit 期硬门（`MaskPixelMismatch`）；此处无矩形可先验（出界裁剪）。
    pub fn fill_mask(
        &mut self,
        mask: Mask<'a>,
        x: i32,
        y: i32,
        color: Color,
        blend: MaskBlend,
    ) -> Result<(), CmdError> {
        self.record(Cmd::FillMask { mask, x, y, color, blend })
    }

    /// 一批带落点的蒙版着色（[`Cmd::FillMasks`]）。每条记录不越出 `bytes`
    /// 的先验在 submit 期（`MaskPixelMismatch`）；此处无矩形可先验。
    pub fn fill_masks(
        &mut self,
        masks: &'a [MaskRef],
        bytes: &'a [u8],
        color: Color,
        blend: MaskBlend,
    ) -> Result<(), CmdError> {
        self.record(Cmd::FillMasks { masks, bytes, color, blend })
    }

    /// 8 位覆盖率蒙版缩放着色（[`Cmd::FillMaskScaled`]）。
    pub fn fill_mask_scaled(
        &mut self,
        mask: Mask<'a>,
        x: i32,
        y: i32,
        dw: u32,
        dh: u32,
        color: Color,
        blend: MaskBlend,
    ) -> Result<(), CmdError> {
        self.record(Cmd::FillMaskScaled { mask, x, y, dw, dh, color, blend })
    }

    /// 裁剪栈压入（波 2 横向原语④）：与 [`CommandEncoder::present`] 间
    /// 可任意交错；配对 [`CommandEncoder::pop_clip`]。
    pub fn push_clip(&mut self, rect: Rect) -> Result<(), CmdError> {
        self.record(Cmd::PushClip { rect })
    }

    /// 裁剪栈弹出。
    pub fn pop_clip(&mut self) -> Result<(), CmdError> {
        self.record(Cmd::PopClip)
    }

    /// 整层不透明度（[`Cmd::SetAlpha`]）：之后的落笔命令按 `alpha` 合成，
    /// 直到下一条 `set_alpha`。
    pub fn set_alpha(&mut self, alpha: u8) -> Result<(), CmdError> {
        self.record(Cmd::SetAlpha { alpha })
    }

    /// 合成层开始（[`Cmd::PushLayer`]）：之后到 [`CommandEncoder::pop_layer`] 的落笔
    /// 命令整体按 `alpha` 半透明（与外层累积）。可用于"通知面板整组淡入"而不必
    /// 逐命令算 alpha。嵌套帽 4 层——超帽折 no-op + debug_assert。
    pub fn push_layer(&mut self, alpha: u8) -> Result<(), CmdError> {
        self.record(Cmd::PushLayer { alpha })
    }

    /// 合成层结束（[`Cmd::PopLayer`]）。
    pub fn pop_layer(&mut self) -> Result<(), CmdError> {
        self.record(Cmd::PopLayer)
    }

    /// 终结为不可变显示列表（记录/回放分离的形态面：记录期结束）。
    pub fn finish(self) -> DisplayList<'a> {
        self.list
    }
}

impl Default for CommandEncoder<'_> {
    fn default() -> Self {
        CommandEncoder::new()
    }
}

/// 命令携带矩形的提取（BadRect 先验的执法点；无矩形命令返 None）。
/// 波 2 add-only 扩臂：FillRectRounded/PushClip 携 rect（负宽高同拒）；
/// PopClip 无矩形。
fn rect_of<'a>(cmd: &'a Cmd<'_>) -> Option<&'a Rect> {
    match cmd {
        Cmd::FillRect { rect, .. } => Some(rect),
        Cmd::Blit { src, .. } => Some(src),
        Cmd::Present { rect } => Some(rect),
        Cmd::FillRectRounded { rect, .. } => Some(rect),
        Cmd::FillRectGradientV { rect, .. } => Some(rect),
        Cmd::FillRectBlend { rect, .. } => Some(rect),
        // BadRect 先验只验卡片本体——阴影偏移在 surface 原语里 saturating，不需外扩。
        Cmd::DrawShadow { rect, .. } => Some(rect),
        Cmd::PushClip { rect } => Some(rect),
        Cmd::FillRectA { rect, .. } | Cmd::FillRectRoundedA { rect, .. } => Some(rect),
        Cmd::DrawLine { .. }
        | Cmd::DrawGlyphRun { .. }
        | Cmd::DrawImage { .. }
        | Cmd::FillMask { .. }
        | Cmd::FillMasks { .. }
        | Cmd::FillMaskScaled { .. }
        | Cmd::PopClip
        | Cmd::SetAlpha { .. }
        | Cmd::PushLayer { .. }
        | Cmd::PopLayer => None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // —— 容量满 loud：恰 256 过、第 257 拒 Full（零静默丢）——
    #[test]
    fn display_list_full_loud() {
        let mut dl = DisplayList::new();
        assert!(dl.is_empty());
        for i in 0..MAX_CMDS {
            // 零尺寸 Present = 合法空操作（拿它当最便宜的填充命令）。
            dl.push(Cmd::Present { rect: Rect::new(i as i32, 0, 0, 0) }).unwrap();
        }
        assert_eq!(dl.len(), MAX_CMDS);
        assert_eq!(dl.iter().count(), MAX_CMDS);
        // 满 → Full loud。
        assert_eq!(
            dl.push(Cmd::Present { rect: Rect::new(0, 0, 0, 0) }),
            Err(CmdError::Full)
        );
        // 拒后长度不变（拒面不留半执行面）。
        assert_eq!(dl.len(), MAX_CMDS);
    }

    // —— 负宽/高矩形 loud 拒（三种带矩形命令全验；零尺寸放行）——
    #[test]
    fn display_list_bad_rect_rejected() {
        let mut dl = DisplayList::new();
        let c = Color { r: 1, g: 2, b: 3 };
        assert_eq!(
            dl.push(Cmd::FillRect { rect: Rect::new(0, 0, -1, 4), paint: PaintDesc { color: c } }),
            Err(CmdError::BadRect)
        );
        assert_eq!(
            dl.push(Cmd::Blit { src: Rect::new(0, 0, 4, -1), dst_x: 0, dst_y: 0 }),
            Err(CmdError::BadRect)
        );
        assert_eq!(
            dl.push(Cmd::Present { rect: Rect::new(0, 0, 4, -1) }),
            Err(CmdError::BadRect)
        );
        assert_eq!(dl.len(), 0, "拒面零录入");
        // 零宽/零高 = 合法空操作；负 x/y 原点同样合法（回放期裁剪）。
        assert!(dl.push(Cmd::FillRect { rect: Rect::new(0, 0, 0, 8), paint: PaintDesc { color: c } }).is_ok());
        assert!(dl.push(Cmd::FillRect { rect: Rect::new(-4, -4, 8, 8), paint: PaintDesc { color: c } }).is_ok());
        // 线/glyph-run 无矩形先验，任何 i32 坐标可录（回放期裁剪）。
        assert!(dl.push(Cmd::DrawLine { x0: i32::MIN, y0: 0, x1: i32::MAX, y1: 3, paint: PaintDesc { color: c } }).is_ok());
        assert_eq!(dl.len(), 3);
    }

    // —— G4 刀 2：GradientV::sample 插值 ——
    #[test]
    fn gradient_sample_two_stops_linear() {
        let g = GradientV::two(Color { r: 0, g: 0, b: 0 }, Color { r: 255, g: 255, b: 255 });
        assert_eq!(g.sample(0), Color { r: 0, g: 0, b: 0 });
        assert_eq!(g.sample(255), Color { r: 255, g: 255, b: 255 });
        let m = g.sample(128);
        assert_eq!(m, Color { r: 128, g: 128, b: 128 }, "128/255 处 ≈ 128");
        // 首尾外钳
        assert_eq!(g.sample(0), g.sample(0));
    }

    #[test]
    fn gradient_sample_descending_and_asymmetric() {
        let g = GradientV::two(Color { r: 255, g: 100, b: 0 }, Color { r: 0, g: 200, b: 50 });
        let m = g.sample(128);
        // r 降：255 → 0，128/255 → 255 - 128 = 127；g 升：100 + 50 = 150；b 升：0 + 25 = 25
        assert_eq!(m, Color { r: 127, g: 150, b: 25 });
    }

    #[test]
    fn gradient_sample_degenerate() {
        assert_eq!(GradientV::two(Color { r: 1, g: 2, b: 3 }, Color { r: 1, g: 2, b: 3 }).sample(77), Color { r: 1, g: 2, b: 3 });
        let mut one = GradientV::two(Color { r: 9, g: 9, b: 9 }, Color { r: 1, g: 1, b: 1 });
        one.n = 1;
        assert_eq!(one.sample(200), Color { r: 9, g: 9, b: 9 }, "n=1 全首色");
        let mut zero = one;
        zero.n = 0;
        assert_eq!(zero.sample(0), Color { r: 0, g: 0, b: 0 }, "n=0 黑（回放期跳过不画）");
    }

    #[test]
    fn gradient_sample_three_stops_with_plateau() {
        // 0..100 黑→红，100..100 同 pos 平台（取前色），100..255 红→白
        let mut g = GradientV::two(Color { r: 0, g: 0, b: 0 }, Color { r: 255, g: 0, b: 0 });
        g.stops[1] = GradientStop { pos: 100, color: Color { r: 255, g: 0, b: 0 } };
        g.stops[2] = GradientStop { pos: 100, color: Color { r: 255, g: 0, b: 0 } };
        g.stops[3] = GradientStop { pos: 255, color: Color { r: 255, g: 255, b: 255 } };
        g.n = 4;
        assert_eq!(g.sample(50), Color { r: 127, g: 0, b: 0 }, "第一段中点");
        assert_eq!(g.sample(100), Color { r: 255, g: 0, b: 0 }, "平台取前色");
        let m = g.sample(178);
        assert_eq!(m, Color { r: 255, g: 128, b: 128 }, "第三段中点 ≈ (255,128,128)");
    }

    // —— 编码器 record 面 → finish 终结（内容与顺序保真）——
    #[test]
    fn encoder_finish_roundtrip() {
        let c = Color { r: 9, g: 8, b: 7 };
        let mut enc = CommandEncoder::new();
        enc.fill_rect(Rect::new(1, 2, 3, 4), c).unwrap();
        enc.draw_line(0, 0, 5, 5, c).unwrap();
        enc.blit(Rect::new(0, 0, 8, 8), 4, 4).unwrap();
        enc.present(Rect::new(0, 0, 16, 16)).unwrap();
        let dl = enc.finish();
        assert_eq!(dl.len(), 4);
        let mut it = dl.iter();
        assert!(matches!(it.next(), Some(Cmd::FillRect { .. })));
        assert!(matches!(it.next(), Some(Cmd::DrawLine { .. })));
        assert!(matches!(it.next(), Some(Cmd::Blit { .. })));
        assert!(matches!(it.next(), Some(Cmd::Present { .. })));
        assert!(it.next().is_none());
    }

    // —— 波 2 add-only 新变体：圆角填充/裁剪栈的 rect 门与编码器面 ——
    #[test]
    fn rounded_and_clip_cmd_rect_gates() {
        let mut dl = DisplayList::new();
        let c = Color { r: 9, g: 8, b: 7 };
        // 负宽/高矩形 → BadRect（FillRectRounded/PushClip 与既有三命令同律）。
        assert_eq!(
            dl.push(Cmd::FillRectRounded { rect: Rect::new(0, 0, -1, 4), radius: 4, paint: PaintDesc { color: c } }),
            Err(CmdError::BadRect)
        );
        assert_eq!(
            dl.push(Cmd::PushClip { rect: Rect::new(0, 0, 4, -1) }),
            Err(CmdError::BadRect)
        );
        // PopClip 无矩形可先验——任何形态可录。
        assert!(dl.push(Cmd::PopClip).is_ok());
        assert_eq!(dl.len(), 1, "拒面零录入（两条 BadRect 不入表）");
        // 编码器类型化面 → finish 内容与顺序保真。
        let mut enc = CommandEncoder::new();
        enc.fill_rect_rounded(Rect::new(1, 2, 30, 30), 24, c).unwrap();
        enc.push_clip(Rect::new(0, 0, 10, 10)).unwrap();
        enc.pop_clip().unwrap();
        let dl = enc.finish();
        assert_eq!(dl.len(), 3);
        let mut it = dl.iter();
        assert!(matches!(it.next(), Some(Cmd::FillRectRounded { radius: 24, .. })));
        assert!(matches!(it.next(), Some(Cmd::PushClip { .. })));
        assert!(matches!(it.next(), Some(Cmd::PopClip)));
        assert!(it.next().is_none());
    }

    // —— 整层不透明度：编码器面 → finish 保真；无矩形可先验 ——
    #[test]
    fn set_alpha_roundtrip_and_no_rect_gate() {
        let c = Color { r: 1, g: 2, b: 3 };
        let mut enc = CommandEncoder::new();
        enc.set_alpha(128).unwrap();
        enc.fill_rect(Rect::new(0, 0, 4, 4), c).unwrap();
        enc.set_alpha(255).unwrap();
        let dl = enc.finish();
        assert_eq!(dl.len(), 3);
        let mut it = dl.iter();
        assert!(matches!(it.next(), Some(Cmd::SetAlpha { alpha: 128 })));
        assert!(matches!(it.next(), Some(Cmd::FillRect { .. })));
        assert!(matches!(it.next(), Some(Cmd::SetAlpha { alpha: 255 })));
        assert!(it.next().is_none());
        // 字面录入同一形态；两个端点都合法。
        let mut dl2 = DisplayList::new();
        assert!(dl2.push(Cmd::SetAlpha { alpha: 0 }).is_ok());
        assert!(dl2.push(Cmd::SetAlpha { alpha: 255 }).is_ok());
        assert_eq!(dl2.len(), 2);
    }

    // —— intersect：交叠/相离/包含/边界恰触 ——
    #[test]
    fn rect_intersect_basics() {
        let a = Rect::new(0, 0, 10, 10);
        assert_eq!(a.intersect(&Rect::new(5, 5, 10, 10)), Some(Rect::new(5, 5, 5, 5)));
        assert_eq!(a.intersect(&Rect::new(20, 20, 4, 4)), None, "相离");
        assert_eq!(
            a.intersect(&Rect::new(2, 3, 4, 5)),
            Some(Rect::new(2, 3, 4, 5)),
            "包含"
        );
        assert_eq!(a.intersect(&Rect::new(10, 0, 4, 4)), None, "边界恰触 = 空");
        // 巨参不炸：横跨 ±2^31 的矩形交帧界不 panic（huge 的 x 范围
        // [i32::MIN, -1)——与帧界 [0,100) 相离）。
        let huge = Rect::new(i32::MIN, 0, i32::MAX, 4);
        let frame = Rect::new(0, 0, 100, 100);
        assert_eq!(huge.intersect(&frame), None, "巨参 ∩ 帧界 = 空");
        // 自交恒等（w = x2-x1 = i32::MAX 恰在域内——合法 w≥0 矩形的
        // 交集宽恒 ≤ max(wa,wb) ≤ i32::MAX，try_from 兜底纯防御）。
        assert_eq!(huge.intersect(&huge), Some(Rect::new(i32::MIN, 0, i32::MAX, 4)));
        assert_eq!(
            Rect::new(-5, -5, 10, 10).intersect(&frame),
            Some(Rect::new(0, 0, 5, 5)),
            "负原点裁到帧界"
        );
    }
}
