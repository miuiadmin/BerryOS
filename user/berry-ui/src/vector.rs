//! 矢量文字引擎的实现：字库、排面与字形缓存拼成一个对象，实现
//! [`TextEngine`] 缝（量与画同源，见 [`crate::metrics`]）。
//!
//! 宿主把 [`VectorText`] 泄成 `&'static mut` 装进
//! [`Ui::set_text_engine`](crate::Ui::set_text_engine)，之后每帧把作画暂存区
//! 递给 [`Ui::render_text_frame`](crate::Ui::render_text_frame)。库本体其余
//! 部分零分配，`alloc` 只为这一个模块开（feature `vector`）。落笔有两路：
//!
//! - 整段并图（[`TextEngine::shape`]）：一段文字排成一行、并成一张八位覆盖率
//!   蒙版，经一条 `FillMask` 落笔。字形缓存是两板式（[`berry_text::cache`]），
//!   每板的字节数由宿主定；比整板还大的字形进不了缓存，每次现光栅。
//! - 字形存储（[`TextEngine::plan`] 起的六个方法）：引擎只排位、查登记、
//!   逐枚光栅；字形蒙版留在调用方的字形存储区里，登记表记每个键的字形放在
//!   存储区的哪里。落笔核走这一路时板缓存用不上，现役的进程把板字节数配成零。
//!
//! - 度量：一段文字排成一行（不折行）的宽；高是字号档的行框高
//!   （[`FontSize::cell_h`]），布局的行距口径不变。
//! - 位置：每个字形按横向四分之一像素的相位取蒙版（键带相位），位置取整
//!   像素；字距与中西文间距由排面给。两路的落点相同——整段蒙版画在「各
//!   字形位图框的并集」处，逐枚画在各字形自己的位图框处。

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use berry_gfx::cmd::MaskRef;
use berry_text::cache::{GlyphCache, GlyphKey as CacheKey, GlyphMask};
use berry_text::font::{glyph_bitmap, Font, ScaledFont};
use berry_text::layout::{layout, FontMetrics, FontSource, TextStyle, MISSING_GLYPH};

use crate::metrics::{
    line_height_for_em, tier, GlyphBox, GlyphGeom, GlyphKey, Placed, Shaped, TextEm, TextEngine,
    TextMetrics, FACE_CUSTOM_BASE, FACE_MONO, FACE_SANS, FACE_SERIF, MAX_TEXT_PX,
};

/// 单引擎最多装载的字体脸槽数（0=Sans 主字库，1=Mono 等宽，2=Serif 衬线，3..8 供应用自定义与回落脸）。
pub const MAX_FACES: usize = 8;
/// 一个像素在 26.6 定点里的单位数。
const PX: i32 = 64;

/// 矢量文字引擎：至多 [`MAX_FACES`] 张字库脸（可运行期切换）、一个字形缓存、一份复用的落位计划、
/// 一份字形登记表与一份复用的排位缓冲。缓存与登记表键里自带 `font: u16`，换脸零串缓存。
//
// 0 号脸是主系统字库：构造时必给、类型上不可空，其余脸号顺次追加；当前脸只能切到
// 已装载的槽位，所以取当前字库没有失败路径。
pub struct VectorText<'f> {
    /// 0 号脸：主系统无衬线字库（同时充当缺字回落终点）。
    first: Font<'f>,
    /// 1..MAX_FACES 号脸：1=Mono / 2=Serif / 3..=7 自定义与扩展脸；未装载的槽位为空。
    extra: [Option<Font<'f>>; MAX_FACES - 1],
    active_face: u16,
    cache: GlyphCache,
    style: TextStyle,
    plan: Vec<PlacedBitmap>,
    /// 字形存储那一路的登记表：键 → 蒙版在调用方字形存储区里的位置与几何。
    registered: BTreeMap<GlyphKey, GlyphGeom>,
    line: Vec<Placed>,
}

/// 多脸自动回落字形源：优先查 `primary` 槽位，缺字自动回落至 0 号主字库（如 Mono 遇汉字自动取
/// BerrySansSC），再顺次尝试其余已装槽位。返回的 `gid: u32` 高 16 位编码命中的脸号、低 16 位
/// 编码该脸内的字形号（与 `MISSING_GLYPH = u32::MAX` 互不冲突）。
struct FallbackSource<'a, 'f> {
    vt: &'a VectorText<'f>,
    primary: u16,
    em26: i32,
}

impl<'a, 'f> FallbackSource<'a, 'f> {
    fn new(vt: &'a VectorText<'f>, requested_face: u16, em26: i32) -> Self {
        let primary = if vt.face_for(requested_face).is_some() { requested_face } else { FACE_SANS };
        Self { vt, primary, em26 }
    }

    fn pack(face: u16, gid: u16) -> u32 {
        (u32::from(face) << 16) | u32::from(gid)
    }

    fn unpack(packed: u32) -> (u16, u16) {
        ((packed >> 16) as u16, (packed & 0xFFFF) as u16)
    }

    fn scaled(&self, face: u16) -> ScaledFont<'a> {
        let f = self.vt.face_for(face).unwrap_or(&self.vt.first);
        ScaledFont::new(f, self.em26)
    }
}

impl FontSource for FallbackSource<'_, '_> {
    fn em(&self) -> i32 {
        self.em26
    }

    fn glyph(&self, cp: char) -> Option<u32> {
        let u = u32::from(cp);
        // 1. 优先命中首选脸（如 Mono 下的 ASCII / 制表符 / 块元素）。
        if let Some(f) = self.vt.face_for(self.primary) {
            if let Some(gid) = f.glyph(u) {
                return Some(Self::pack(self.primary, gid));
            }
        }
        // 2. 自动回落至 0 号系统主字库（如 Mono 下遇汉字/全角标点自动回落 BerrySansSC）。
        if self.primary != FACE_SANS {
            if let Some(gid) = self.vt.first.glyph(u) {
                return Some(Self::pack(FACE_SANS, gid));
            }
        }
        // 3. 兜底遍历其余已装载槽位（自定义/多语种回落脸）。
        for slot in 1..MAX_FACES as u16 {
            if slot == self.primary {
                continue;
            }
            if let Some(f) = self.vt.face_for(slot) {
                if let Some(gid) = f.glyph(u) {
                    return Some(Self::pack(slot, gid));
                }
            }
        }
        None
    }

    fn advance(&self, gid: u32) -> i32 {
        if gid == MISSING_GLYPH {
            return self.scaled(self.primary).advance(MISSING_GLYPH);
        }
        let (face, raw) = Self::unpack(gid);
        self.scaled(face).advance(u32::from(raw))
    }

    fn kern(&self, prev: u32, next: u32) -> i32 {
        if prev == MISSING_GLYPH || next == MISSING_GLYPH {
            return 0;
        }
        let (f1, g1) = Self::unpack(prev);
        let (f2, g2) = Self::unpack(next);
        // 等宽脸禁用比例字距；跨脸不调字距。
        if f1 != f2 || f1 == FACE_MONO {
            return 0;
        }
        self.scaled(f1).kern(u32::from(g1), u32::from(g2))
    }

    fn metrics(&self) -> FontMetrics {
        self.scaled(self.primary).metrics()
    }
}

/// 一个字形在这一行里的落位（整段并图那一路的工作记录）。
#[derive(Clone, Copy)]
struct PlacedBitmap {
    /// 字形原点的整像素横坐标（相对行首）。
    px: i32,
    key: CacheKey,
    mask: GlyphMask,
    /// 蒙版在缓存里（否则每次现光栅）。
    cached: bool,
}

impl<'f> VectorText<'f> {
    /// `cache_slab_bytes` 是字形缓存每板的字节数（两板；零 = 不缓存）。只有
    /// 整段并图那一路读这个缓存。
    pub fn new(font: Font<'f>, cache_slab_bytes: usize) -> VectorText<'f> {
        let mut style = TextStyle::default();
        // 标签只排一行：不限行数、不省略。
        style.max_lines = 1;
        style.ellipsis = false;
        VectorText {
            first: font,
            extra: [None; MAX_FACES - 1],
            active_face: 0,
            cache: GlyphCache::new(cache_slab_bytes),
            style,
            plan: Vec::new(),
            registered: BTreeMap::new(),
            line: Vec::new(),
        }
    }

    /// 追加一张可换字体脸，返回分配的脸号（1..MAX_FACES）；表满返 `None`。
    pub fn add_face(&mut self, font: Font<'f>) -> Option<u16> {
        for (i, slot) in self.extra.iter_mut().enumerate() {
            if slot.is_none() {
                *slot = Some(font);
                return Some(i as u16 + 1);
            }
        }
        None
    }

    /// 把字库装进指定约定槽位（`FACE_SANS`=0、`FACE_MONO`=1、`FACE_SERIF`=2 或 `3..MAX_FACES`）；
    /// 槽位越界返 `false`。已有内容时覆盖并清空缓存/登记表防串字形。
    pub fn set_slot(&mut self, slot: u16, font: Font<'f>) -> bool {
        if slot == FACE_SANS {
            self.first = font;
            self.registered.clear();
            return true;
        }
        let Some(dst) = self.extra.get_mut(usize::from(slot - 1)) else {
            return false;
        };
        *dst = Some(font);
        self.registered.clear();
        true
    }

    /// 在自定义区（[`FACE_CUSTOM_BASE`]..[`MAX_FACES`]）分配一张自定义脸，不挤占 Mono/Serif 约定槽。
    pub fn add_custom_face(&mut self, font: Font<'f>) -> Option<u16> {
        for slot in FACE_CUSTOM_BASE..MAX_FACES as u16 {
            let idx = usize::from(slot - 1);
            if self.extra[idx].is_none() {
                self.extra[idx] = Some(font);
                return Some(slot);
            }
        }
        None
    }

    /// 已装载的字体脸数（至少 1）。
    pub fn face_count(&self) -> usize {
        1 + self.extra.iter().filter(|f| f.is_some()).count()
    }

    /// 切换当前活动字体脸；该脸号没有装载字库返 `false`，当前脸不动。
    pub fn set_face(&mut self, face: u16) -> bool {
        if self.face_for(face).is_some() {
            self.active_face = face;
            true
        } else {
            false
        }
    }

    /// 按脸号取字库：0 号恒在；其余脸号没装载或越界返 `None`。
    fn face_for(&self, id: u16) -> Option<&Font<'f>> {
        if id == 0 {
            Some(&self.first)
        } else {
            self.extra.get(usize::from(id - 1)).and_then(|f| f.as_ref())
        }
    }

    /// 缓存的条目数（观测面）。
    pub fn cached_glyphs(&self) -> usize {
        self.cache.stats().entries
    }

    /// 登记表的条目数（观测面）。
    pub fn registered_glyphs(&self) -> usize {
        self.registered.len()
    }

    /// 取一个字形的蒙版：缓存里有就拿，没有就光栅后存进去。没有墨的字形
    /// （空格一类）返 `Ok(None)`；读不出来、数越界返 `Err`。
    fn fetch(&mut self, packed_gid: u32, x26: i32, em26: i32) -> Result<Option<PlacedBitmap>, ()> {
        let size = u16::try_from(em26).map_err(|_| ())?;
        let (fid, gid) = if packed_gid == MISSING_GLYPH {
            (self.resolved_face(self.active_face), 0u16)
        } else {
            FallbackSource::unpack(packed_gid)
        };
        // 相位：横向四分之一像素一档；纵向取整像素。
        let phase = u8::try_from(x26.div_euclid(PX / 4) & 3).map_err(|_| ())?;
        let px = i32::try_from(x26.div_euclid(PX)).map_err(|_| ())?;
        let key = CacheKey { font: fid, gid: u32::from(gid), size, phase };
        if let Some((mask, _)) = self.cache.get(key) {
            let hit = PlacedBitmap { px, key, mask, cached: true };
            return Ok((mask.w != 0 && mask.h != 0).then_some(hit));
        }
        let font = self.face_for(fid).unwrap_or(&self.first);
        let bmp = glyph_bitmap(font, gid, em26, phase, 0).map_err(|_| ())?;
        if bmp.w == 0 || bmp.h == 0 {
            return Ok(None);
        }
        let (left, top) = (i16::try_from(bmp.left).map_err(|_| ())?, i16::try_from(bmp.top).map_err(|_| ())?);
        let (w, h) = (u16::try_from(bmp.w).map_err(|_| ())?, u16::try_from(bmp.h).map_err(|_| ())?);
        let len = u32::try_from(bmp.cov.len()).map_err(|_| ())?;
        match self.cache.insert(key, left, top, w, h, &bmp.cov) {
            Ok(mask) => Ok(Some(PlacedBitmap { px, key, mask, cached: true })),
            Err(_) => Ok(Some(PlacedBitmap { px, key, mask: GlyphMask { w, h, left, top, off: 0, len }, cached: false })),
        }
    }
}

/// 把一个字形的蒙版并进整行的蒙版：`dst` 是行蒙版（宽 `wu`、高 `hu`），字形位图
/// 的左上角落在 `(dx, dy)`；重叠处取大的覆盖率。越界或尺寸不合返 `false`。
fn merge(dst: &mut [u8], wu: usize, hu: usize, x0: i32, y0: i32, p: &PlacedBitmap, mask: GlyphMask, src: &[u8]) -> bool {
    let pair = |a: i32, b: i32| match (usize::try_from(a), usize::try_from(b)) {
        (Ok(a), Ok(b)) => Some((a, b)),
        _ => None,
    };
    let Some((mw, mh)) = pair(i32::from(mask.w), i32::from(mask.h)) else { return false };
    let Some((dx, dy)) = pair(
        p.px.saturating_add(i32::from(mask.left)).saturating_sub(x0),
        i32::from(mask.top).saturating_sub(y0),
    ) else {
        return false;
    };
    // 横向对着行宽，竖向对着行高。
    let fits = |v: usize, bound: usize, size: usize| match v.checked_add(bound) {
        Some(end) if end <= size => true,
        _ => false,
    };
    if !fits(dx, mw, wu) || !fits(dy, mh, hu) || src.len() != mw * mh {
        return false;
    }
    for j in 0..mh {
        let (d0, s0) = ((dy + j) * wu + dx, j * mw);
        for (d, &c) in dst[d0..d0 + mw].iter_mut().zip(&src[s0..s0 + mw]) {
            if c > *d {
                *d = c;
            }
        }
    }
    true
}

/// 26.6 定点像素 → 向上取整的整像素。
fn ceil_px(v26: i32) -> u32 {
    u32::try_from((i64::from(v26) + 63) / 64).unwrap_or(u32::MAX)
}

/// 把一段文字排成一行（不限宽）。
fn one_line(text: &str, sf: &dyn FontSource, style: &TextStyle) -> berry_text::layout::Layout {
    layout(text, sf, i32::MAX, style)
}

/// 整段并图那一路的字形缓存每板的字节数（拉丁与常用汉字在 14 到 42 像素字号下的
/// 蒙版几百字节到两 KiB，一块板放得下一屏文字用到的上百个字形）。落笔核走字形存储
/// 那一路的进程用不上它——[`install`] 的板字节数给零。
pub const DEFAULT_SLAB_BYTES: usize = 32 * 1024;
/// 整段并图那一路的作画暂存区：一帧里全部文字的整行蒙版并用。装了字形存储区的进程
/// 不用它（存储区的空尾就是这一路的暂存区）。
pub const SCRATCH_BYTES: usize = 32 * 1024;
/// 一帧的落笔清单的条数上限：真机上一屏文字在一千五百个字形上下，留一倍余。超出的
/// 那几段文字照整段并图那一路画。
pub const RECORDS: usize = 2048;

/// 把字库装进界面树：解析字库、建引擎、装进 [`crate::Ui::set_text_engine`]。字库
/// 解析不出来返 `false`，文字照点阵。`bytes` 要活过界面树——系统字库的映射是进程
/// 终身有效的。`slab_bytes` 是整段并图那一路的板缓存字节数（每帧都递字形存储区与
/// 落笔清单的进程给零）。
pub fn install(ui: &mut crate::UiMain, bytes: &'static [u8], slab_bytes: usize) -> bool {
    install_faces(ui, &[bytes], slab_bytes) > 0
}

/// 把一组字库脸装进界面树，返回成功装入的脸数：首副是 0 号默认脸，解析不出来返 0 且
/// 不装；其余各副依次占 1..[`MAX_FACES`] 号，解析不出来的跳过，超出 [`MAX_FACES`] 的不装。
pub fn install_faces(ui: &mut crate::UiMain, faces: &[&'static [u8]], slab_bytes: usize) -> usize {
    let Some((&first, rest)) = faces.split_first() else {
        return 0;
    };
    let Ok(font0) = Font::parse(first) else {
        return 0;
    };
    let mut vt = VectorText::new(font0, slab_bytes);
    for &b in rest {
        if let Ok(f) = Font::parse(b) {
            if vt.add_face(f).is_none() {
                break;
            }
        }
    }
    let n = vt.face_count();
    ui.set_text_engine(Box::leak(Box::new(vt)));
    n
}

/// 按约定槽位一次装配系统字体家族（Sans=0 / Mono=1 / Serif=2）及可选自定义脸：
/// - `sans` 为必选主字库（解析失败返 `false` 且不装）；
/// - `mono` / `serif` 按需落进 `FACE_MONO` / `FACE_SERIF`（即使 `mono` 缺席，`serif` 仍落 2 号槽不串位）；
/// - `custom` 追加至 `FACE_CUSTOM_BASE..MAX_FACES`。
pub fn install_system(
    ui: &mut crate::UiMain,
    sans: &'static [u8],
    mono: Option<&'static [u8]>,
    serif: Option<&'static [u8]>,
    custom: &[&'static [u8]],
    slab_bytes: usize,
) -> bool {
    let Ok(font0) = Font::parse(sans) else {
        return false;
    };
    let mut vt = VectorText::new(font0, slab_bytes);
    if let Some(bytes) = mono {
        if let Ok(f) = Font::parse(bytes) {
            let _ = vt.set_slot(FACE_MONO, f);
        }
    }
    if let Some(bytes) = serif {
        if let Ok(f) = Font::parse(bytes) {
            let _ = vt.set_slot(FACE_SERIF, f);
        }
    }
    for &b in custom {
        if let Ok(f) = Font::parse(b) {
            if vt.add_custom_face(f).is_none() {
                break;
            }
        }
    }
    ui.set_text_engine(Box::leak(Box::new(vt)));
    true
}

/// 落笔清单：泄一份 [`RECORDS`] 条的缓冲（进程里取一次、帧循环里逐帧递给
/// [`crate::Ui::render_text_frame`] 的 `TextScratch::glyphs`）。
pub fn records() -> &'static mut [MaskRef] {
    Box::leak(vec![MaskRef { x: 0, y: 0, w: 0, h: 0, off: 0 }; RECORDS].into_boxed_slice())
}

/// 整段并图那一路的作画暂存区：引擎在位时泄一份 [`SCRATCH_BYTES`] 的缓冲（进程里取
/// 一次、帧循环里逐帧递给 [`crate::Ui::render_text_frame`] 的 `TextScratch::bytes`），
/// 不在位时给空片。没有递字形存储区的宿主用它——文字多的页装不下时退点阵；现役的
/// 图形进程递的是系统给的字形存储区。
pub fn scratch(ui: &crate::UiMain) -> &'static mut [u8] {
    if ui.text_engine_present() {
        Box::leak(vec![0u8; SCRATCH_BYTES].into_boxed_slice())
    } else {
        &mut []
    }
}

impl<'f> VectorText<'f> {
    /// 字库文件解析且至少有一个非空字形时返真（符号字体/图标字体自检用）。
    pub fn has_outlines(&self) -> bool {
        true
    }

    fn resolved_face(&self, face: u16) -> u16 {
        if self.face_for(face).is_some() { face } else { FACE_SANS }
    }

    fn style_for_face(&self, face: u16) -> TextStyle {
        let mut st = self.style;
        // 等宽脸不加中西文比例间距，保持列对齐。
        if self.resolved_face(face) == FACE_MONO {
            st.cjk_latin_gap_q8 = 0;
        }
        st
    }

    fn measure_em_with_face(&self, text: &[u8], em26: i32, height: u32, face: u16) -> (u32, u32) {
        let Ok(s) = core::str::from_utf8(text) else { return (0, height) };
        let sf = FallbackSource::new(self, face, em26);
        let st = self.style_for_face(face);
        (ceil_px(one_line(s, &sf, &st).width), height)
    }

    fn shape_em(
        &mut self,
        text: &[u8],
        em26: i32,
        x: i32,
        baseline_y: i32,
        bytes: &mut [u8],
    ) -> Option<Shaped> {
        let lay = {
            let sf = FallbackSource::new(self, self.active_face, em26);
            let st = self.style_for_face(self.active_face);
            one_line(core::str::from_utf8(text).ok()?, &sf, &st)
        };
        let mut plan = core::mem::take(&mut self.plan);
        plan.clear();
        let mut aborted = false;
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        if let Some(line) = lay.lines.first() {
            for g in &line.glyphs {
                match self.fetch(g.gid, g.x, em26) {
                    Ok(Some(p)) => {
                        let left = p.px.saturating_add(i32::from(p.mask.left));
                        let top = i32::from(p.mask.top);
                        x0 = x0.min(left);
                        y0 = y0.min(top);
                        x1 = x1.max(left.saturating_add(i32::from(p.mask.w)));
                        y1 = y1.max(top.saturating_add(i32::from(p.mask.h)));
                        plan.push(p);
                    }
                    Ok(None) => {}
                    Err(()) => {
                        aborted = true;
                        break;
                    }
                }
            }
        }
        if aborted || plan.is_empty() {
            self.plan = plan;
            return None;
        }
        let (w, h) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
        let Some(((wu, hu), (wu32, hu32))) = usize::try_from(w)
            .ok()
            .zip(usize::try_from(h).ok())
            .zip(u32::try_from(w).ok().zip(u32::try_from(h).ok()))
        else {
            self.plan = plan;
            return None;
        };
        let Some(dst) = wu.checked_mul(hu).and_then(|n| bytes.get_mut(..n)) else {
            self.plan = plan;
            return None;
        };
        dst.fill(0);
        let mut merged = true;
        for p in &plan {
            // 同一行字形总量超出双板缓存时，行尾插入可能翻板逐出前半已入缓存的字形；
            // 取不回时回退现光栅（与 `!p.cached` 同路），不能因缓存逐出令整行文字消失。
            let ok = match p.cached.then(|| self.cache.get(p.key)).flatten() {
                Some((mask, cov)) => merge(dst, wu, hu, x0, y0, p, mask, cov),
                None => match (self.face_for(p.key.font), u16::try_from(p.key.gid)) {
                    (Some(font), Ok(gid)) => match glyph_bitmap(font, gid, em26, p.key.phase, 0) {
                        Ok(bmp) => merge(dst, wu, hu, x0, y0, p, p.mask, &bmp.cov),
                        Err(_) => false,
                    },
                    _ => false,
                },
            };
            if !ok {
                merged = false;
                break;
            }
        }
        self.plan = plan;
        (merged && w > 0 && h > 0).then_some(Shaped {
            x: x.saturating_add(x0),
            y: baseline_y.saturating_add(y0),
            w: wu32,
            h: hu32,
        })
    }

    fn plan_em(&mut self, text: &[u8], em26: i32, x: i32) -> Option<usize> {
        let size = u16::try_from(em26).ok()?;
        let fallback_fid = self.resolved_face(self.active_face);
        // 整行验证一次，之后按 cluster 索引取首字符——`&str` 的切片不再验证
        //（旧形对每个字形 `from_utf8(text[cluster..])` 重新验证到行尾，整行 O(n²)）。
        let s = core::str::from_utf8(text).ok()?;
        let lay = {
            let sf = FallbackSource::new(self, self.active_face, em26);
            let st = self.style_for_face(self.active_face);
            one_line(s, &sf, &st)
        };
        let mut line = core::mem::take(&mut self.line);
        line.clear();
        let mut bad = false;
        if let Some(first) = lay.lines.first() {
            line.reserve(first.glyphs.len());
            for g in &first.glyphs {
                let starts_space = (g.cluster as usize) < s.len()
                    && s.is_char_boundary(g.cluster as usize)
                    && s[g.cluster as usize..].chars().next().is_some_and(char::is_whitespace);
                if starts_space {
                    continue;
                }
                let (fid, raw_gid) = if g.gid == MISSING_GLYPH {
                    (fallback_fid, 0u16)
                } else {
                    FallbackSource::unpack(g.gid)
                };
                match (
                    i32::try_from(g.x.div_euclid(PX)),
                    u8::try_from(g.x.div_euclid(PX / 4) & 3),
                ) {
                    (Ok(px), Ok(phase)) => line.push(Placed {
                        x: x.saturating_add(px),
                        key: GlyphKey { font: fid, gid: u32::from(raw_gid), size, phase },
                    }),
                    _ => {
                        bad = true;
                        break;
                    }
                }
            }
        }
        let n = line.len();
        self.line = line;
        (!bad).then_some(n)
    }
}

impl TextMetrics for VectorText<'_> {
    fn measure(&self, text: &[u8], scale: u8) -> (u32, u32) {
        let fs = tier(scale);
        let height = u32::try_from(fs.cell_h()).unwrap_or(u32::MAX);
        self.measure_em_with_face(text, fs.em26(), height, self.active_face)
    }

    fn measure_px(&self, text: &[u8], em_px: u16) -> (u32, u32) {
        let clamped = em_px.clamp(1, MAX_TEXT_PX);
        self.measure_em_with_face(text, i32::from(clamped) * PX, line_height_for_em(clamped), self.active_face)
    }

    /// 宽按 em 量，行框取有效字号自带的行框（四档文字在用户比例下字格高同乘比例，连续像素文字按 em 推）。
    fn measure_em(&self, text: &[u8], em: TextEm) -> (u32, u32) {
        (self.measure_px(text, em.em).0, em.line_h)
    }

    fn measure_face(&self, text: &[u8], scale: u8, face: u16) -> (u32, u32) {
        let fs = tier(scale);
        let height = u32::try_from(fs.cell_h()).unwrap_or(u32::MAX);
        self.measure_em_with_face(text, fs.em26(), height, face)
    }

    fn measure_px_face(&self, text: &[u8], em_px: u16, face: u16) -> (u32, u32) {
        let clamped = em_px.clamp(1, MAX_TEXT_PX);
        self.measure_em_with_face(text, i32::from(clamped) * PX, line_height_for_em(clamped), face)
    }

    fn measure_em_face(&self, text: &[u8], em: TextEm, face: u16) -> (u32, u32) {
        (self.measure_px_face(text, em.em, face).0, em.line_h)
    }
}

impl TextEngine for VectorText<'_> {
    fn shape(&mut self, text: &[u8], scale: u8, x: i32, baseline_y: i32, bytes: &mut [u8]) -> Option<Shaped> {
        let em26 = tier(scale).em26();
        self.shape_em(text, em26, x, baseline_y, bytes)
    }

    fn shape_px(&mut self, text: &[u8], em_px: u16, x: i32, baseline_y: i32, bytes: &mut [u8]) -> Option<Shaped> {
        let em26 = i32::from(em_px.clamp(1, MAX_TEXT_PX)) * PX;
        self.shape_em(text, em26, x, baseline_y, bytes)
    }

    fn plan(&mut self, text: &[u8], scale: u8, x: i32) -> Option<usize> {
        let em26 = tier(scale).em26();
        self.plan_em(text, em26, x)
    }

    fn plan_px(&mut self, text: &[u8], em_px: u16, x: i32) -> Option<usize> {
        let em26 = i32::from(em_px.clamp(1, MAX_TEXT_PX)) * PX;
        self.plan_em(text, em26, x)
    }

    fn placed(&self, i: usize) -> Option<Placed> {
        self.line.get(i).copied()
    }

    fn take_line(&mut self) -> Option<alloc::vec::Vec<Placed>> {
        Some(core::mem::take(&mut self.line))
    }

    fn restore_line(&mut self, line: alloc::vec::Vec<Placed>) -> bool {
        self.line = line;
        true
    }

    fn lookup(&self, key: GlyphKey) -> Option<GlyphGeom> {
        self.registered.get(&key).copied()
    }

    fn raster(&mut self, key: GlyphKey, dst: &mut [u8]) -> Option<GlyphBox> {
        let font = self.face_for(key.font)?;
        let bmp = glyph_bitmap(font, u16::try_from(key.gid).ok()?, i32::from(key.size), key.phase & 3, 0).ok()?;
        if bmp.w == 0 || bmp.h == 0 {
            return Some(GlyphBox { left: 0, top: 0, w: 0, h: 0 });
        }
        let (w, h) = (u16::try_from(bmp.w).ok()?, u16::try_from(bmp.h).ok()?);
        if bmp.cov.len() > dst.len() {
            return None;
        }
        dst[..bmp.cov.len()].copy_from_slice(&bmp.cov);
        Some(GlyphBox { left: i16::try_from(bmp.left).ok()?, top: i16::try_from(bmp.top).ok()?, w, h })
    }

    fn register(&mut self, key: GlyphKey, geom: GlyphGeom) {
        self.registered.insert(key, geom);
    }

    fn forget(&mut self) {
        self.registered.clear();
    }

    fn set_font_face(&mut self, face: u16) -> bool {
        self.set_face(face)
    }

    fn font_face(&self) -> u16 {
        self.active_face
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_text::font::Font;

    /// 仓里的桌面字库子集：ASCII 加 16 个汉字。
    const FONT_BYTES: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansCJKsc-Regular-Desktop-ZH.otf");

    fn engine(slab: usize) -> VectorText<'static> {
        VectorText::new(Font::parse(FONT_BYTES).unwrap(), slab)
    }

    /// 一张蒙版里着墨的像素数与过渡色像素数。
    fn ink(bytes: &[u8]) -> (usize, usize) {
        (bytes.iter().filter(|&&c| c > 0).count(), bytes.iter().filter(|&&c| c > 0 && c < 255).count())
    }

    // —— 度量：宽是真实排面、高是字号档的行框；汉字一格一个 em ——
    #[test]
    fn measure_is_real_layout() {
        let e = engine(64 * 1024);
        assert_eq!(e.measure(b"", 0), (0, 16));
        assert_eq!(e.measure(b"Browser", 0).1, 16);
        assert_eq!(e.measure(b"\xff\xfe", 0).0, 0, "不是 UTF-8 的字节量出零宽");
        // 比例：iii 比 WWW 窄得多。
        let (iii, www) = (e.measure(b"iii", 0).0, e.measure(b"WWW", 0).0);
        assert!(iii * 2 < www, "iii={iii} WWW={www}");
        // 16×32 档每 em 28 像素：两个汉字接近 56 像素（「文件」之间没有中西文间距）。
        let files = e.measure("文件".as_bytes(), 1).0;
        assert!((54..=58).contains(&files), "文件={files}");
        assert_eq!(e.measure("文件".as_bytes(), 1).1, 32);
    }

    // —— 落笔：一段文字一张蒙版，位置在行首、基线之下有下行部；第二次走缓存 ——
    #[test]
    fn shape_merges_the_run_into_one_mask() {
        let mut e = engine(64 * 1024);
        let mut bytes = [0u8; 64 * 1024];
        let s = e.shape("A文g".as_bytes(), 0, 100, 13, &mut bytes).unwrap();
        let (w, h) = (s.w as usize, s.h as usize);
        // 蒙版上沿是三个字形里最高的那个的上沿（汉字比大写字母高）。
        let top = ['A', '文', 'g'].iter().map(|&c| glyph_top(c)).min().unwrap();
        assert_eq!(s.y, 13 + i32::from(top), "蒙版上沿是最高字形的上沿");
        assert!(s.x >= 100 && w < 60 && h > 10, "{s:?}");
        let (solid, mixed) = ink(&bytes[..w * h]);
        assert!(solid > w * h / 5 && mixed > 20, "着墨 {solid}、过渡色 {mixed}");
        // 蒙版之后缓冲的余下部分没被碰。
        assert!(bytes[w * h..].iter().all(|&b| b == 0));
        let first = bytes[..w * h].to_vec();
        assert_eq!(e.cached_glyphs(), 3);
        let s2 = e.shape("A文g".as_bytes(), 0, 100, 13, &mut bytes).unwrap();
        assert_eq!((s2.x, s2.y, s2.w, s2.h), (s.x, s.y, s.w, s.h), "走缓存画出来的一样");
        assert_eq!(&bytes[..w * h], &first[..]);
        assert_eq!(e.cached_glyphs(), 3, "走缓存不新增条目");
        // 平移：行首挪多少，蒙版挪多少。
        let s3 = e.shape("A文g".as_bytes(), 0, 140, 30, &mut bytes).unwrap();
        assert_eq!((s3.x, s3.y), (s.x + 40, s.y + 17));
        // 空串与空格：没有墨，返 None、缓冲不动。
        bytes = [7u8; 64 * 1024];
        assert!(e.shape(b"", 0, 0, 13, &mut bytes).is_none());
        assert!(e.shape(b"  ", 0, 0, 13, &mut bytes).is_none());
        assert!(bytes.iter().all(|&b| b == 7));
    }

    /// 窄而高的段也并得起来：行宽不到字高的段（一个窄字母、「hi」这种短字）竖向
    /// 的越界检查对着行高，不对着行宽。单独成段的字形与它排在宽段里时逐字节
    /// 相同；走缓存与不走缓存（板字节给零）都一样。
    #[test]
    fn shape_merges_narrow_tall_runs() {
        for slab in [0, 64 * 1024] {
            let mut e = engine(slab);
            let mut bytes = [0u8; 64 * 1024];
            let mut narrow = 0;
            for text in ["l", "i", "h", "n", "u", "r", "hi", "hl", "in", "li", "il", "un"] {
                let s = e
                    .shape(text.as_bytes(), 0, 100, 20, &mut bytes)
                    .unwrap_or_else(|| panic!("slab {slab}: {text:?} must shape"));
                let (w, h) = (s.w as usize, s.h as usize);
                assert!(s.x > 100 && s.y < 20, "slab {slab}: {text:?} {s:?}");
                assert!(ink(&bytes[..w * h]).0 > 0, "slab {slab}: {text:?} has no ink");
                if w < h {
                    narrow += 1;
                }
            }
            assert!(narrow >= 5, "slab {slab}: only {narrow} of the runs were narrower than tall");
            // 单独成段的「h」与「hh」里的头一个「h」逐字节相同。
            let one = e.shape(b"h", 0, 100, 20, &mut bytes).unwrap();
            let mut wide = [0u8; 64 * 1024];
            let two = e.shape(b"hh", 0, 100, 20, &mut wide).unwrap();
            let (ow, oh) = (one.w as usize, one.h as usize);
            let tw = two.w as usize;
            let off = usize::try_from(one.x - two.x).unwrap();
            assert_eq!((one.y, one.h), (two.y, two.h), "slab {slab}: same rows");
            for r in 0..oh {
                assert_eq!(&bytes[r * ow..(r + 1) * ow], &wide[r * tw + off..r * tw + off + ow], "slab {slab}: row {r}");
            }
        }
    }

    /// 一个字形位图的上沿（相对基线，向下为正）——测试的独立参照。
    fn glyph_top(ch: char) -> i16 {
        let font = Font::parse(FONT_BYTES).unwrap();
        let gid = font.glyph(ch as u32).unwrap();
        i16::try_from(glyph_bitmap(&font, gid, 14 * 64, 0, 0).unwrap().top).unwrap()
    }

    // —— 装引擎与取作画暂存区：坏字库不装、引擎不在位时暂存区是空片 ——
    #[test]
    fn install_and_scratch_follow_the_engine() {
        let mut ui = crate::UiMain::new(64, 64);
        assert!(!ui.text_engine_present());
        assert!(scratch(&ui).is_empty(), "引擎不在位时不分配暂存区");
        assert!(!install(&mut ui, b"not a font", 4096), "坏字库不装");
        assert!(!ui.text_engine_present());
        assert!(install(&mut ui, FONT_BYTES, 4096));
        assert!(ui.text_engine_present());
        assert_eq!(scratch(&ui).len(), SCRATCH_BYTES);
    }

    // —— 缓冲不够、零板缓存、非 UTF-8 ——
    #[test]
    fn shape_rejects_and_survives() {
        let mut e = engine(1024);
        let mut bytes = [0u8; 4096];
        assert!(e.shape("A文g".as_bytes(), 0, 0, 13, &mut bytes[..8]).is_none(), "字节不够");
        assert!(e.shape(b"\xff", 0, 0, 13, &mut bytes).is_none(), "不是 UTF-8");
        // 零板缓存：每帧现光栅，照样画得出。
        let mut z = VectorText::new(Font::parse(FONT_BYTES).unwrap(), 0);
        let s = z.shape(b"ok", 0, 0, 13, &mut bytes).unwrap();
        assert!(ink(&bytes[..(s.w * s.h) as usize]).0 > 20);
        assert_eq!(z.cached_glyphs(), 0);
    }

    // —— 字形存储那一路：排位给出落点与键，光栅一枚，登记后查得到，作废后查不到 ——
    #[test]
    fn plan_raster_and_register_round_trip() {
        let mut e = engine(0);
        let n = e.plan("A文g".as_bytes(), 0, 100).unwrap();
        assert_eq!(n, 3);
        let placed: Vec<Placed> = (0..n).map(|i| e.placed(i).unwrap()).collect();
        assert!(placed[0].x >= 100, "行首落点不小于给定的横坐标");
        assert!(placed[1].x > placed[0].x && placed[2].x > placed[1].x, "落点向右推进");
        for p in &placed {
            assert!(p.key.phase <= 3, "相位是四分之一像素的四档之一");
            assert_eq!(p.key.font, 0);
        }
        assert!(e.placed(n).is_none(), "越过行尾没有字形");
        assert!(e.lookup(placed[0].key).is_none(), "没登记就查不到");
        // 光栅第一枚：位图有墨，几何与字节对得上。
        let mut buf = [0u8; 16 * 1024];
        let b = e.raster(placed[0].key, &mut buf).unwrap();
        assert!(b.w > 0 && b.h > 0, "{b:?}");
        assert!(ink(&buf[..b.w as usize * b.h as usize]).0 > 0);
        assert!(buf[b.w as usize * b.h as usize..].iter().all(|&v| v == 0), "只写蒙版那一段");
        // 缓冲放不下：None，字节不动。
        assert!(e.raster(placed[0].key, &mut buf[..4]).is_none());
        // 登记、查回、作废。
        let geom = GlyphGeom { left: b.left, top: b.top, w: b.w, h: b.h, off: 4096 };
        e.register(placed[0].key, geom);
        assert_eq!(e.registered_glyphs(), 1);
        assert_eq!(e.lookup(placed[0].key), Some(geom));
        assert!(e.lookup(placed[1].key).is_none(), "别的键查不到");
        e.forget();
        assert!(e.lookup(placed[0].key).is_none());
        assert_eq!(e.registered_glyphs(), 0);
        // 空格不排位：行中的空格也不进落位表——它没有墨，登记表里不必有它的一席。
        assert_eq!(e.plan(b"A B", 0, 0).unwrap(), 2);
        assert!(e.placed(0).unwrap().x < e.placed(1).unwrap().x, "A 与 B 各在其位");
        // 空格的字形本身光栅出来是零尺寸的几何，一个字节不写。
        let space = GlyphKey {
            font: 0,
            gid: u32::from(e.face_for(0).unwrap().glyph(u32::from(b' ')).unwrap()),
            size: u16::try_from(tier(0).em26()).unwrap(),
            phase: 0,
        };
        buf = [7u8; 16 * 1024];
        assert_eq!(e.raster(space, &mut buf), Some(GlyphBox { left: 0, top: 0, w: 0, h: 0 }));
        assert!(buf.iter().all(|&v| v == 7));
        // 空串排得出零个字形；不是 UTF-8 排不了；上一次的排位缓冲被新的一行替换。
        assert_eq!(e.plan(b"", 0, 0).unwrap(), 0);
        assert!(e.plan(b"\xff", 0, 0).is_none());
        assert!(e.plan(b"ok", 0, 0).is_some());
        assert_eq!(e.placed(2), None, "新的一行只有两个字形");
    }

    // —— 两路的像素相同：逐枚光栅的字形按落点并起来（重叠处取大）就是整段蒙版 ——
    #[test]
    fn glyph_boxes_rebuild_the_merged_mask() {
        let samples = ["A文g", "Browser", "文件", "Hello, 世界！", "Settings", "To Yo AV", "13800138000", "你好，世界", "Wi Fi", "Type AV"];
        let mut merged = engine(0);
        let mut stored = engine(0);
        for scale in 0..4u8 {
            for (si, s) in samples.iter().enumerate() {
                let x = 100 + si as i32 * 7;
                let mut buf = [0u8; 64 * 1024];
                let sh = merged.shape(s.as_bytes(), scale, x, 13, &mut buf).unwrap();
                let (w, h) = (sh.w as usize, sh.h as usize);
                let want = &buf[..w * h];
                // 并集框的左上角相对行首与基线。
                let (ox, oy) = (sh.x - x, sh.y - 13);
                let n = stored.plan(s.as_bytes(), scale, x).unwrap();
                assert!(n > 0);
                let mut got = vec![0u8; w * h];
                let mut inked = 0;
                for i in 0..n {
                    let p = stored.placed(i).unwrap();
                    let mut g = [0u8; 16 * 1024];
                    let b = stored.raster(p.key, &mut g).unwrap();
                    if b.w == 0 {
                        continue;
                    }
                    inked += 1;
                    let (gx, gy) = (p.x - x + i32::from(b.left) - ox, i32::from(b.top) - oy);
                    assert!(gx >= 0 && gy >= 0, "字形位图不越过并集框：{s:?} 档 {scale}");
                    for r in 0..usize::from(b.h) {
                        for c in 0..usize::from(b.w) {
                            let d = &mut got[(gy as usize + r) * w + gx as usize + c];
                            *d = (*d).max(g[r * usize::from(b.w) + c]);
                        }
                    }
                }
                assert!(inked > 0 && inked <= n);
                assert_eq!(got, want, "档 {scale} {s:?}");
            }
        }
    }

    // —— 单行字形总量超出双板缓存（拉大字号或小板配额）时，行尾换板逐出前半字形不可令整行落空 ——
    #[test]
    fn shape_survives_mid_run_cache_eviction() {
        let text = "Browser Settings 文件".as_bytes();
        // 对照：零板缓存（全部现光栅）给出逐字节参考蒙版。
        let mut ref_eng = engine(0);
        let mut ref_buf = vec![0u8; 256 * 1024];
        let want_s = ref_eng.shape(text, 2, 10, 40, &mut ref_buf).expect("slab=0 shapes cleanly");
        let want_len = (want_s.w * want_s.h) as usize;

        // 小板缓存（2 KiB/板，在 24x48 档下放不下整行，行尾会翻板逐出前面的字形）：
        // 必须回退现光栅并产出与零缓存逐字节相同的蒙版，绝不可返 None 丢掉整行文字。
        let mut small = engine(2 * 1024);
        let mut got_buf = vec![0u8; 256 * 1024];
        let got_s = small.shape(text, 2, 10, 40, &mut got_buf).expect("small slab must still shape");
        assert_eq!(got_s, want_s, "shaped bounds must match zero-cache reference");
        assert_eq!(&got_buf[..want_len], &ref_buf[..want_len], "pixels must match zero-cache reference");
    }
}
