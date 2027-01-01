//! berry-ui 度量供给面（GUI-6——`docs/GUI-6实施设计草案-v1.0.md` §6 D7/D8）。
//!
//! - [`TextMetrics`]：文本内在测量缝（`scale` = 档位 id u8，**不焊**
//!   FontSize——GUI-2 增件⑧ 真字体面的迁移缝）；[`MonospaceTextMetrics`]
//!   逐位复刻 v1 现状测量（宽 = `len × cell_w`、高 = `cell_h`——
//!   `FontSize` 单源），换件前的默认供件；[`ProportionalTextMetrics`]
//!   比例供件（宽 = 逐字形 `GlyphAtlas::advance` 累计——与 paint 推进
//!   同源；三档点阵下与等宽供件逐值恒等，HD 档为真实比例宽，痛点⑥
//!   根修 03 号 §1.3-3）。
//! - [`TextEngine`]：矢量文字引擎缝（真字体面——量与画同源）。画有两路：
//!   [`TextEngine::shape`] 把一段文字的字形蒙版并成一张、拷进调用方缓冲后经
//!   `FillMask` 落笔（[`Shaped`] 是它的结果）；字形存储那一路是排位、登记与
//!   逐枚光栅（见 trait 里的说明），字形蒙版留在调用方的字形存储区里、一段
//!   文字一条 `FillMasks`。
//! - [`IconSource`]：图标/图片资源缝（dims 内在尺寸 + 解码后 ARGB 借用
//!   ——LRU/解码编排留消费侧）；[`EmptyIconSource`] = 默认空供件（未
//!   注册资源恒 None——空绘不炸的供给面）。
//! - 供给通道 = D28 槽制：`Ui` 持 `&'static dyn` 两槽 + setter，门面
//!   `Ui::layout()`/`render_frame()` 签名不变（host 测调用面零级联）。
//!
//! 零 panic / 零分配；宽累计 u64 → u32 饱和收口（§0 坐标铁律单源
//! `damage::u64_to_u32_sat`）。

use berry_gfx::cmd::MaskRef;
use berry_gfx::font::FontSize;

/// 连续像素字号上限（em 像素高；512 × 64 = 32768 ≤ u16::MAX，永不溢 `GlyphKey.size`）。
pub const MAX_TEXT_PX: u16 = 512;
/// 节点字体脸哨兵值：继承 `Ui` 的当前默认字体族/脸。
pub const FACE_INHERIT: u8 = u8::MAX;
/// 约定字体脸槽位（与 `tokens::FontFamily` 一一对应，3.. 供应用自定义脸与回落脸）。
pub const FACE_SANS: u16 = 0;
pub const FACE_MONO: u16 = 1;
pub const FACE_SERIF: u16 = 2;
pub const FACE_CUSTOM_BASE: u16 = 3;

/// 字体族 → 约定字体脸槽位（Sans=0 / Mono=1 / Serif=2）。
pub const fn face_for_family(family: crate::tokens::FontFamily) -> u16 {
    match family {
        crate::tokens::FontFamily::Sans => FACE_SANS,
        crate::tokens::FontFamily::Mono => FACE_MONO,
        crate::tokens::FontFamily::Serif => FACE_SERIF,
    }
}

/// 约定字体脸槽位 → 字体族（未知或自定义槽位折回 Sans）。
pub const fn family_for_face(face: u16) -> crate::tokens::FontFamily {
    match face {
        FACE_MONO => crate::tokens::FontFamily::Mono,
        FACE_SERIF => crate::tokens::FontFamily::Serif,
        _ => crate::tokens::FontFamily::Sans,
    }
}

/// 连续像素字号 `em_px` 的行框高（像素）：`round(em_px × 8 / 7)`，与三档老值精确对齐
/// （14 → 16、28 → 32、42 → 48），且不低于 `em_px.max(1)`。
pub const fn line_height_for_em(em_px: u16) -> u32 {
    let e = if em_px == 0 { 1 } else { em_px as u32 };
    let h = (e * 8 + 3) / 7;
    if h < e { e } else { h }
}

/// 连续像素字号 `em_px` 的基线离行框顶的像素数：`round(em_px × 13 / 14)`，与三档老值精确对齐
/// （14 → 13、28 → 26、42 → 39），且至少 1。
pub const fn baseline_for_em(em_px: u16) -> i32 {
    let e = if em_px == 0 { 1 } else { em_px as i32 };
    let b = (e * 13 + 7) / 14;
    if b < 1 { 1 } else { b }
}

/// 千分比缩放（四舍五入），至少 1：用户的字号比例作用在像素量上的唯一算法。
pub const fn scale_permille_px(v: u32, permille: u16) -> u32 {
    let q = (v as u64 * permille as u64 + 500) / 1000;
    if q < 1 {
        1
    } else if q > u32::MAX as u64 {
        u32::MAX
    } else {
        q as u32
    }
}

/// 一段文字的有效字号与行框（像素）：em 高、行框高、基线离行框顶的距离。量宽、布局与落笔三处
/// 同吃这一份，所以「行框怎么取」只有这里一个定义：
///
/// - 四档字号是（em、字格高、基线）三元组，用户的字号比例把三样**同乘**（[`TextEm::tier`]）——
///   比例 1000 时就是档位原值，比例两侧连续。HD 档（em 34、字格高 48）因此不会在比例一变时
///   从 48 跳到按 em 推的 39。
/// - 连续像素字号按 em 推行框与基线（[`TextEm::px`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextEm {
    /// em 像素高（至少 1）。
    pub em: u16,
    /// 行框高。
    pub line_h: u32,
    /// 基线离行框顶的像素数。
    pub baseline: i32,
}

impl TextEm {
    /// 连续像素字号：行框与基线由 em 推。
    pub const fn px(em_px: u16) -> TextEm {
        let e = if em_px == 0 { 1 } else { em_px };
        TextEm { em: e, line_h: line_height_for_em(e), baseline: baseline_for_em(e) }
    }

    /// 四档字号在字号比例 `font_permille`（千分比，1000 = 原样）下的取值：em、字格高与基线同乘比例。
    pub const fn tier(scale: FontSize, font_permille: u16) -> TextEm {
        TextEm {
            em: scale_permille_px((scale.em26() / 64) as u32, font_permille) as u16,
            line_h: scale_permille_px(scale.cell_h() as u32, font_permille),
            baseline: scale_permille_px(scale.baseline_px() as u32, font_permille) as i32,
        }
    }
}

/// 连续像素字号折到最近的四档点阵/旧字号 id（无矢量引擎时的保守兜底）：
/// ≤21 → 0 (S8x16, 14px)，≤31 → 1 (S16x32, 28px)，≤38 → 3 (S32x48, 34px)，其余 → 2 (S24x48, 42px)。
pub const fn nearest_tier_for_em(em_px: u16) -> u8 {
    if em_px <= 21 {
        0
    } else if em_px <= 31 {
        1
    } else if em_px <= 38 {
        3
    } else {
        2
    }
}

/// [`nearest_tier_for_em`] 的 `FontSize` 形态。
pub const fn font_for_em(em_px: u16) -> FontSize {
    match nearest_tier_for_em(em_px) {
        0 => FontSize::S8x16,
        1 => FontSize::S16x32,
        3 => FontSize::S32x48,
        _ => FontSize::S24x48,
    }
}

/// 档位 id → FontSize（与 desc wire 域同序：0/1/2/3 =
/// S8x16/S16x32/S24x48/S32x48；越域 = 敌意/漂移供件——debug_assert
/// loud + 折最小档保守收口）。
pub(crate) fn tier(scale: u8) -> FontSize {
    match scale {
        0 => FontSize::S8x16,
        1 => FontSize::S16x32,
        2 => FontSize::S24x48,
        3 => FontSize::S32x48,
        other => {
            debug_assert!(false, "TextMetrics scale 档位 id 越域: {other}");
            FontSize::S8x16
        }
    }
}

/// 文本内在测量缝（§6 冻结签名）：`text` = 有效字节切片；`scale` = 档位
/// id（u8，不焊 FontSize——GUI-2 增件⑧ 迁移缝）。返回 (w, h)。
///
/// **v1 契约不变量（R2-8 钉）**：等宽供件（[`MonospaceTextMetrics`] 与
/// 三档点阵）下等长字节串必等宽——B 面 set_text「等长换文 = 纯 PAINT
/// 零重测」三态判据的正确性前提。比例供件（[`ProportionalTextMetrics`]
/// + HD 档）下等长**不再蕴含等宽**（"iii"≠"WWW"）——set_text 三态判据
/// 已改经本缝比对内在宽（equal-len 且等宽才走纯 PAINT 分支），R2-8 面
/// 由判据侧兜底而非供件侧假设。
pub trait TextMetrics {
    fn measure(&self, text: &[u8], scale: u8) -> (u32, u32);

    /// 按连续像素字号（em 高，1..=[`MAX_TEXT_PX`]）测量一段文字的宽高（像素）。
    /// 缺省按最接近的旧档位回退；矢量文字引擎（`VectorText`）覆写为真实任意像素字号排面。
    fn measure_px(&self, text: &[u8], em_px: u16) -> (u32, u32) {
        self.measure(text, nearest_tier_for_em(em_px))
    }

    /// 按有效字号（em 与它的行框，[`TextEm`]）测量宽高。矢量引擎覆写为「宽按 em 量、行框取
    /// [`TextEm::line_h`]」；缺省（没有引擎的点阵兜底）按 em 折到最近档位量，行框取那一档的字格高，
    /// 与实际画的位图同一档。
    fn measure_em(&self, text: &[u8], em: TextEm) -> (u32, u32) {
        self.measure_px(text, em.em)
    }

    /// 按指定字体脸槽位测量档位字号宽高（多字体节点覆写用；缺省沿用活动脸）。
    fn measure_face(&self, text: &[u8], scale: u8, _face: u16) -> (u32, u32) {
        self.measure(text, scale)
    }

    /// 按指定字体脸槽位测量连续像素字号宽高（缺省沿用活动脸）。
    fn measure_px_face(&self, text: &[u8], em_px: u16, _face: u16) -> (u32, u32) {
        self.measure_px(text, em_px)
    }

    /// 按指定字体脸槽位测量有效字号宽高（缺省沿用活动脸）。
    fn measure_em_face(&self, text: &[u8], em: TextEm, _face: u16) -> (u32, u32) {
        self.measure_em(text, em)
    }
}

/// v1 等宽供件：`FontSize` 单源——宽 = `len × cell_w`（u64 累计饱和
/// u32）、高 = `cell_h`。逐位复刻 layout 现状 Text 内在测量（既有 layout
/// 测试零漂移的生命线）。
pub struct MonospaceTextMetrics;

impl TextMetrics for MonospaceTextMetrics {
    fn measure(&self, text: &[u8], scale: u8) -> (u32, u32) {
        let fs = tier(scale);
        let w = text.len() as u64 * fs.cell_w() as u64;
        (crate::damage::u64_to_u32_sat(w), fs.cell_h() as u32)
    }
}

/// 比例供件（痛点⑥根修 03 号 §1.3-3）：宽 = 逐字形 `GlyphAtlas::advance`
/// 累计、高 = `cell_h`——与 paint 侧推进同源单轨（排布/测量不会分叉）。
///
/// 三档点阵（advance 缺省 = cell_w）下输出与 [`MonospaceTextMetrics`]
/// **逐值恒等**——等宽语义零漂移，换装无三档回归面；HD 档（Noto Sans
/// CJK 比例字源）下为真实比例宽（「Browser Settings」= 269px 而等宽
/// 排布 512px，03 号 §1.1 实测）。
pub struct ProportionalTextMetrics;

impl TextMetrics for ProportionalTextMetrics {
    fn measure(&self, text: &[u8], scale: u8) -> (u32, u32) {
        let fs = tier(scale);
        let atlas = fs.atlas();
        let mut w: u64 = 0;
        for &b in text {
            w += atlas.advance(b) as u64;
        }
        (crate::damage::u64_to_u32_sat(w), fs.cell_h() as u32)
    }
}

/// 矢量文字引擎缝（真字体面）：量与画同源——度量就是继承来的
/// [`TextMetrics::measure`]，画是 [`TextEngine::shape`]：把一段文字排成一行，
/// 各字形的八位覆盖率蒙版并成**一张**蒙版写进调用方的字节缓冲（一段文字
/// 一条 `FillMask`——命令表的条数帽不变，与点阵的一段文字一条 glyph run 同数）。
///
/// 字节缓冲由调用方按段切给每次 `shape`（与点阵的字形位置暂存区同一个流式
/// 切分法）：引擎只写返回的 [`Shaped`] 那么多字节的前缀，调用方随后把这段
/// 冻结成共享切片交给 `FillMask`，余下的留给后面的文字。引擎自己不往外借
/// 字节——命令表引用的是调用方的缓冲。
pub trait TextEngine: TextMetrics {
    /// 把 `text`（UTF-8）在字号档 `scale` 下排成一行：行首横坐标是 `x`，基线
    /// 纵坐标是 `baseline_y`（都是像素）。蒙版是这一行所有字形的位图的并集
    /// （重叠处取大的覆盖率），行主序、步长 `w`、恰 `w·h` 字节，写进 `bytes`
    /// 的开头；返回它在屏幕上的位置与宽高（绝对像素）。缓冲不够、文字不是
    /// UTF-8 返 `None`（`bytes` 不动，什么都不画）。
    fn shape(&mut self, text: &[u8], scale: u8, x: i32, baseline_y: i32, bytes: &mut [u8]) -> Option<Shaped>;

    /// 按连续像素字号（em 高 `em_px`）把一行文字并成一张蒙版写进 `bytes`；缺省折到最接近档位。
    fn shape_px(&mut self, text: &[u8], em_px: u16, x: i32, baseline_y: i32, bytes: &mut [u8]) -> Option<Shaped> {
        self.shape(text, nearest_tier_for_em(em_px), x, baseline_y, bytes)
    }

    // —— 字形存储那一路（缺省实现都是「没有这个面」——落笔核照旧走上面的整段并图） ——
    //
    // 整段并图把一行文字并成一张蒙版，全部文字共用一段作画暂存区，文字多的页
    // 装不下。这一路换一种落笔形态：字形蒙版各存各的、跨帧留在调用方的字形
    // 存储区里（[`crate::Ui::render_text_frame`] 的 `TextScratch::bytes`），一段
    // 文字一条命令，命令里是「每个字形画在哪里、蒙版在存储区的哪里」。落笔核每帧
    // 先走一遍收集（缺的字形让引擎光栅后写进存储区的空尾），再把存储区的已用
    // 前缀冻结成只读的交给命令。引擎这边只管四件事：排位、查登记、光栅一枚、
    // 登记——登记表里记的是「存储区的哪里」，不记字节。

    /// 排位：把 `text` 排成一行（字号档 `scale`、行首横坐标 `x`），每个字形的
    /// 落位留在引擎自己的排位缓冲里，返字形个数。文字不是 UTF-8、排位缓冲不够
    /// 返 `None`（什么都不画）。
    fn plan(&mut self, text: &[u8], scale: u8, x: i32) -> Option<usize> {
        let _ = (text, scale, x);
        None
    }

    /// 按连续像素字号（em 高 `em_px`）排位；缺省折到最接近档位。
    fn plan_px(&mut self, text: &[u8], em_px: u16, x: i32) -> Option<usize> {
        self.plan(text, nearest_tier_for_em(em_px), x)
    }

    /// 排位缓冲里的第 `i` 个字形（上一次 [`TextEngine::plan`] 的结果）。
    fn placed(&self, _i: usize) -> Option<Placed> {
        None
    }

    /// 取走当前排位缓冲（帧内复用：落笔核收集遍排好的位，落笔遍同一节点不再
    /// 重排）。缺省 `None` = 引擎不支持，调用方照旧每遍 `plan`。
    #[cfg(feature = "vector")]
    fn take_line(&mut self) -> Option<alloc::vec::Vec<Placed>> {
        None
    }

    /// 恢复 [`Self::take_line`] 取走的排位缓冲，之后 [`Self::placed`] 读它。
    /// 返 `false` = 引擎不支持，调用方须重新 `plan`。
    #[cfg(feature = "vector")]
    fn restore_line(&mut self, _line: alloc::vec::Vec<Placed>) -> bool {
        false
    }

    /// 登记表里查这个键。
    fn lookup(&self, _key: GlyphKey) -> Option<GlyphGeom> {
        None
    }

    /// 光栅一枚：蒙版的覆盖率字节写进 `dst` 的开头，返它的几何；没有墨的字形返
    /// 零尺寸的几何、不写字节；`dst` 放不下、字形读不出来返 `None`。
    fn raster(&mut self, _key: GlyphKey, _dst: &mut [u8]) -> Option<GlyphBox> {
        None
    }

    /// 登记：这个键的字形已经放在存储区的 `geom.off` 起。
    fn register(&mut self, _key: GlyphKey, _geom: GlyphGeom) {}

    /// 登记表作废——存储区整清之后调用方的下一次登记之前。
    fn forget(&mut self) {}

    /// 切换当前活动字体脸（多字体供给面；默认单脸只认 0 号，越界返 `false`）。
    fn set_font_face(&mut self, face: u16) -> bool {
        face == 0
    }

    /// 当前活动字体脸号（默认 0）。
    fn font_face(&self) -> u16 {
        0
    }
}

/// 字形蒙版的键：字体号、字形号、26.6 字号、子像素相位（四分之一像素一档，
/// 横向档加纵向档乘 4）。同一个字形落在不同的相位上蒙版不同。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct GlyphKey {
    pub font: u16,
    pub gid: u32,
    pub size: u16,
    pub phase: u8,
}

/// 排好位的一个字形：字形原点（基线上的横坐标零点）在屏幕上的整像素横坐标
/// 与它的键；纵坐标是这一行的基线，整行相同。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placed {
    pub x: i32,
    pub key: GlyphKey,
}

/// 一个字形蒙版的几何：位图宽高与位图左上角相对字形原点的偏移（像素，向下
/// 向右为正）。零宽或零高 = 没有墨的字形。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphBox {
    pub left: i16,
    pub top: i16,
    pub w: u16,
    pub h: u16,
}

/// 一个字形在字形存储区里的登记：几何与蒙版字节在存储区里的起点（共 `w·h`
/// 字节；没有墨的字形 `off` 无意义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphGeom {
    pub left: i16,
    pub top: i16,
    pub w: u16,
    pub h: u16,
    pub off: u32,
}

impl GlyphGeom {
    /// 没有墨的字形（空格一类）的登记。
    pub const BLANK: GlyphGeom = GlyphGeom { left: 0, top: 0, w: 0, h: 0, off: 0 };

    /// 蒙版字节数（`w·h`）。
    pub fn len(&self) -> usize {
        usize::from(self.w) * usize::from(self.h)
    }

    /// 没有墨。
    pub fn is_blank(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// 蒙版在屏幕上的左上角：字形原点在 `(x, baseline_y)`。
    pub fn at(&self, x: i32, baseline_y: i32) -> (i32, i32) {
        (x.saturating_add(i32::from(self.left)), baseline_y.saturating_add(i32::from(self.top)))
    }
}

/// 一段文字的自检读数（[`crate::Ui::text_probe`]）：字形数、落到零号字形（缺字符）
/// 的个数、光栅出来没有墨的个数（空白字符不排位、不计）。后两项不为零就是「这段字
/// 画不出来」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextProbe {
    pub glyphs: usize,
    pub missing: usize,
    pub blank: usize,
}

/// 一次 [`TextEngine::shape`] 的结果：这一行文字的蒙版在屏幕上的位置与宽高
/// （像素）；蒙版字节恰 `w·h` 个。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shaped {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// 矢量文字的作画暂存区，宿主每帧递给 [`crate::Ui::render_text_frame`]：
/// `'a` 与命令表的 encoder 同寿命（命令表里的字形蒙版引用钉在这两片上）。
/// berry-ui 自己不分配，所以由宿主持有。
///
/// - `bytes`：整段并图那一路的作画暂存区，也是字形存储区——字形蒙版的字节
///   跨帧留在这里（内容只有界面库写；宿主换一块缓冲或清了它，界面库下一帧
///   认不出来就整清重来，不会画出错的字）。
/// - `glyphs`：落笔清单，一帧里每个要画的字形一条，每帧从头用。空的清单 =
///   宿主没有递，文字照整段并图那一路画。
#[derive(Debug)]
pub struct TextScratch<'a> {
    pub bytes: &'a mut [u8],
    pub glyphs: &'a mut [MaskRef],
}

impl TextScratch<'_> {
    /// 两片都空（没有矢量文字的落笔暂存区——文字引擎在位时走整段并图，暂存区
    /// 为零则文字退点阵）。
    pub fn none() -> TextScratch<'static> {
        TextScratch { bytes: &mut [], glyphs: &mut [] }
    }
}

/// 图标/图片资源缝（§6 冻结签名）：`dims` = 内在尺寸（Icon w/h None 时
/// 用，未注册 → None）；`pixels` = 解码后 ARGB 借用（0xAARRGGBB
/// row-major；LRU/解码编排留消费侧）。
///
/// `is_empty` = 空供件标记（GUI-6 段C 缺省面收窄）：默认 `false`（真
/// 供件）；空供件覆写 `true`——消费侧据此把「未注册 dims/pixels」区分
/// 为**静默 (0,0)/空绘**（默认空供件面 = guest 未注册不炸）与 **loud
/// debug_assert**（真供件缺注册 = 注册 bug）两档（§4.3/§11-14 两面兼
/// 顾）。默认实现不改冻结签名面（实现方零级联）。
/// 八位覆盖率蒙版（符号图标的像素载体）：`rows` 行主序、每像素一字节，
/// 0 = 不着墨、255 = 全覆盖；恰长 `w·h`（界面库落笔前核对，不符不画）。
/// 蒙版可以只给墨迹框——字形位图按边界框存的做法：`ox, oy` 是墨迹框在请求
/// 方框里的左上角，要求 `ox + w` 不超过请求宽、`oy + h` 不超过请求高。整幅
/// 蒙版两个偏移都是 0。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coverage<'a> {
    /// 墨迹框在请求方框里的左偏移。
    pub ox: u32,
    /// 墨迹框在请求方框里的上偏移。
    pub oy: u32,
    pub w: u32,
    pub h: u32,
    pub rows: &'a [u8],
}

pub trait IconSource {
    fn dims(&self, id: u16) -> Option<(u32, u32)>;
    fn pixels(&self, id: u16) -> Option<&[u32]>;
    /// 符号图标：这个 id 在 `w`×`h` 像素下的覆盖率蒙版。返 `Some` = 界面库
    /// 用前景色（`IconProps.fg`）着墨、经 `FillMask` 落笔，`pixels` 不画；
    /// 返 `None` = 照 `pixels` 画。蒙版按尺寸出——供件没有这个尺寸就是没有
    /// （缺省没有符号面）。
    fn coverage(&self, _id: u16, _w: u32, _h: u32) -> Option<Coverage<'_>> {
        None
    }
    /// 可缩放符号图标：返回最接近 `w×h` 的已烘焙蒙版及该蒙版对应的源方框 `(src_bw, src_bh)`，
    /// 界面库经 `FillMaskScaled` 缩放到请求尺寸。缺省只走精确匹配的 [`Self::coverage`]
    /// （保旧供件按像素回退的语义不变）；多密度符号供件（如 `ShellIcons`）覆写本方法。
    fn coverage_nearest(&self, id: u16, w: u32, h: u32) -> Option<(Coverage<'_>, u32, u32)> {
        self.coverage(id, w, h).map(|c| (c, w, h))
    }
    /// 请求 SmoothArgb 缩放（大面壁纸；小图标默认保持最近邻硬边）。
    fn smooth_scale(&self, _id: u16) -> bool {
        false
    }
    /// 像素是不是预乘 ARGB（`berry-gfx` 的 `icon::decode` 出口即预乘）。
    /// 真 = 画走预乘合成臂（`PremulArgb` 一族）：八位透明度按真混合落下、
    /// 缩放走带透明度的滤波。缺省 `false` = 像素按一位透明键画（历史口径），
    /// 已有供件零级联。
    fn premultiplied(&self, _id: u16) -> bool {
        false
    }
    /// 空供件（恒 None）标记——见 trait 注；真供件不覆写。
    fn is_empty(&self) -> bool {
        false
    }
}

/// 默认空供件：dims/pixels 恒 None（资源未注册 = 空绘不炸的供给面）。
pub struct EmptyIconSource;

impl IconSource for EmptyIconSource {
    fn dims(&self, _id: u16) -> Option<(u32, u32)> {
        None
    }

    fn pixels(&self, _id: u16) -> Option<&[u32]> {
        None
    }

    fn is_empty(&self) -> bool {
        true
    }
}
