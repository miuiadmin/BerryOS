//! 字库文件读取：sfnt 容器（TrueType 与 OpenType 的公共外壳）、字符映射、
//! 推进量、度量与两种轮廓（TrueType 的二次贝塞尔 `glyf`、CFF 的三次贝塞尔）。
//!
//! 全部自研、无外部依赖。字库文件是外部数据——系统盘上的字库、文档或网页
//! 内嵌的字库都在敌意输入的范围里——所以每个读取口都边界检查，越界与
//! 畸形一律返 [`FontError`]，绝不 panic、不在畸形输入上无界计算
//! （递归深度、操作数栈、子程序调用链都有帽）。
//!
//! # 结构
//!
//! - [`Sfnt`]：表目录（按标签取表切片，零分配）；
//! - [`Font`]：一张字库脸——[`Font::parse`] 一次读齐头块，之后查字形
//!   （[`Font::glyph`]）、推进量（[`Font::advance`]）、字距调整
//!   （[`Font::kern`]）、轮廓（[`Font::outline`]）、度量；
//! - [`ScaledFont`]：字库脸加字号，实现排面的 [`FontSource`](crate::layout::FontSource)；
//! - [`glyph_bitmap`]：一个字形光栅成 8 位覆盖率蒙版（字形缓存的填充口）。
//!
//! 轮廓以半个字体设计单位（每 em [`Font::outline_units_per_em`] 个单位，y 轴
//! 向上）记在 [`Path`] 里；换算到像素在 [`ScaledFont`] 与 [`glyph_bitmap`] 里
//! 做（y 轴翻成向下）。

use alloc::vec;
use alloc::vec::Vec;

use crate::layout::{FontMetrics, FontSource};
use crate::outline::{flatten, Point, Verb, FlattenError, PX};
use crate::raster::Rasterizer;
use crate::reader::Rd;

pub mod cff;
pub mod cmap;
pub mod glyf;
pub mod gpos;

/// 字库读取的错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontError {
    /// 数据不够读（截断、偏移越界）。
    Truncated,
    /// 文件头签名不是 TrueType（0x00010000）也不是 OpenType（`OTTO`）。
    BadSignature,
    /// 缺必需的表。
    MissingTable(&'static str),
    /// 表在但内容畸形（携带表名）。
    BadTable(&'static str),
    /// 超出本库的上界（字形太大、递归太深一类）。
    TooLarge(&'static str),
}

impl From<FlattenError> for FontError {
    fn from(e: FlattenError) -> FontError {
        match e {
            FlattenError::CoordinateOutOfRange => FontError::TooLarge("轮廓坐标"),
            FlattenError::NoSubpath => FontError::BadTable("轮廓"),
            FlattenError::TooManySegments => FontError::TooLarge("轮廓段数"),
        }
    }
}

/// 表目录：从字库数据里按标签取表，零分配。
#[derive(Debug, Clone, Copy)]
pub struct Sfnt<'a> {
    d: &'a [u8],
}

impl<'a> Sfnt<'a> {
    /// 核对签名与表目录的界。认三形：0x00010000（TrueType）、`OTTO`
    /// （OpenType/CFF）、`true`（旧 Mac 的 TrueType）。字体集合（`ttcf`）
    /// 不在单脸读取的范围里。
    pub fn parse(d: &'a [u8]) -> Result<Sfnt<'a>, FontError> {
        let mut r = Rd::new(d);
        let sig = r.u32().map_err(|_| FontError::BadSignature)?;
        if sig != 0x0001_0000 && sig != u32::from_be_bytes(*b"OTTO") && sig != u32::from_be_bytes(*b"true") {
            return Err(FontError::BadSignature);
        }
        let n = r.u16()?;
        r.skip(6)?; // searchRange、entrySelector、rangeShift（二分查找用的提示，线性查不用）
        for _ in 0..n {
            r.skip(8)?; // 标签与校验和
            let off = r.u32()?;
            let len = r.u32()?;
            let end = off.checked_add(len).ok_or(FontError::Truncated)?;
            if end as usize > d.len() {
                return Err(FontError::Truncated);
            }
        }
        Ok(Sfnt { d })
    }

    /// 取表的全切片；没有这张表返 `None`。
    pub fn table(&self, tag: &[u8; 4]) -> Option<&'a [u8]> {
        let d = self.d;
        let n = usize::from(u16::from_be_bytes([d[4], d[5]]));
        for i in 0..n {
            let rec = 12 + 16 * i;
            if &d[rec..rec + 4] == tag {
                let off = u32::from_be_bytes([d[rec + 8], d[rec + 9], d[rec + 10], d[rec + 11]]) as usize;
                let len = u32::from_be_bytes([d[rec + 12], d[rec + 13], d[rec + 14], d[rec + 15]]) as usize;
                return Some(&d[off..off + len]);
            }
        }
        None
    }

    /// 必需的表：缺了即 [`FontError::MissingTable`]。
    fn need(&self, tag: &[u8; 4]) -> Result<&'a [u8], FontError> {
        let name = match tag {
            b"cmap" => "cmap",
            b"head" => "head",
            b"hhea" => "hhea",
            b"hmtx" => "hmtx",
            b"maxp" => "maxp",
            b"loca" => "loca",
            b"glyf" => "glyf",
            b"CFF " => "CFF ",
            _ => "?",
        };
        self.table(tag).ok_or(FontError::MissingTable(name))
    }
}

/// 一段字形轮廓（y 轴向上）。一个字形的轮廓是若干条闭合子路径。
///
/// 坐标以**半个**设计单位计：每 em 是 [`Font::outline_units_per_em`] 个单位。
/// 不用整个设计单位，是因为 TrueType 轮廓里两个不在曲线上的点之间隐含的
/// 中点常落在半个单位上——取整会让轮廓和别的实现差半个单位。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Path {
    pub verbs: Vec<PathVerb>,
}

/// 轮廓动词（字体设计单位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathVerb {
    Move(i64, i64),
    Line(i64, i64),
    Quad(i64, i64, i64, i64),
    Cubic(i64, i64, i64, i64, i64, i64),
    Close,
}

impl Path {
    pub fn new() -> Path {
        Path { verbs: Vec::new() }
    }

    pub fn move_to(&mut self, x: i64, y: i64) {
        self.verbs.push(PathVerb::Move(x, y));
    }

    pub fn line_to(&mut self, x: i64, y: i64) {
        self.verbs.push(PathVerb::Line(x, y));
    }

    pub fn quad_to(&mut self, cx: i64, cy: i64, x: i64, y: i64) {
        self.verbs.push(PathVerb::Quad(cx, cy, x, y));
    }

    pub fn cubic_to(&mut self, c1x: i64, c1y: i64, c2x: i64, c2y: i64, x: i64, y: i64) {
        self.verbs.push(PathVerb::Cubic(c1x, c1y, c2x, c2y, x, y));
    }

    pub fn close(&mut self) {
        self.verbs.push(PathVerb::Close);
    }

    pub fn is_empty(&self) -> bool {
        self.verbs.is_empty()
    }

    /// 把另一段轮廓的子路径整段接在后面（各自闭合，互不相连）。
    pub fn extend_closed(&mut self, other: &Path) {
        self.verbs.extend_from_slice(&other.verbs);
    }
}

/// 一张字库脸：解析后的头块与表切片。
#[derive(Debug, Clone, Copy)]
pub struct Font<'a> {
    sfnt: Sfnt<'a>,
    /// 每 em 的设计单位数（16 到 16384）。
    upem: u16,
    num_glyphs: u16,
    /// `loca` 表是长形（每项 4 字节）还是短形（2 字节、单位 2）。
    loca_long: bool,
    /// `hhea` 的上升部、下降部（负数）与行间距（设计单位）。
    hhea: (i16, i16, i16),
    /// `OS/2` 的排版用度量（上升部、下降部、行间距）与「用排版度量」位。
    typo: Option<(i16, i16, i16, bool)>,
    /// `hmtx` 里推进量记录的条数（之后的字形沿用末条）。
    n_hmetrics: u16,
    cff: Option<cff::Cff<'a>>,
    gpos: Option<gpos::Gpos<'a>>,
    /// 旧式字距表（`kern`）：只在 `GPOS` 里没有 `kern` 特性时才用。
    kern_tab: Option<&'a [u8]>,
    /// `cmap` 与 `hmtx` 的整表切片，`parse` 时定位一次。排位热路径每字符各查
    /// 一次（`glyph`/`advance`），旧形每次 `sfnt.table()` 线性扫表目录（NotoSans
    /// 约 15 张表）——整行文字就是几十次目录扫描。
    cmap: &'a [u8],
    hmtx: &'a [u8],
    /// 已选的 cmap 子表与格式（字体级常量，`parse` 时选一次）。`None` = 无可用
    /// 子表，`glyph` 恒返 `None`。
    cmap_sub: Option<(&'a [u8], u16)>,
}

impl<'a> Font<'a> {
    /// 解析头块。TrueType 轮廓（`glyf` 加 `loca`）与 CFF 轮廓（`CFF `）
    /// 至少要有一种；两种都在时取 CFF（OpenType 的惯例）。
    pub fn parse(d: &'a [u8]) -> Result<Font<'a>, FontError> {
        let sfnt = Sfnt::parse(d)?;
        let head = sfnt.need(b"head")?;
        let mut r = Rd::new(head);
        r.skip(18)?;
        let upem = r.u16()?;
        if !(16..=16384).contains(&upem) {
            return Err(FontError::BadTable("head"));
        }
        r.skip(30)?; // 创建与修改时间、包围盒、macStyle、lowestRecPPEM、fontDirectionHint
        let loca_long = match r.i16()? {
            0 => false,
            1 => true,
            _ => return Err(FontError::BadTable("head")),
        };
        let num_glyphs = Rd::new(sfnt.need(b"maxp")?).at(4).u16()?;
        let hhea = sfnt.need(b"hhea")?;
        let mut h = Rd::new(hhea);
        h.skip(4)?;
        let ascender = h.i16()?;
        let descender = h.i16()?;
        let line_gap = h.i16()?;
        let n_hmetrics = Rd::new(hhea).at(34).u16()?;
        if n_hmetrics == 0 {
            return Err(FontError::BadTable("hhea"));
        }
        let hmtx = sfnt.need(b"hmtx")?;
        let typo = sfnt.table(b"OS/2").and_then(|t| {
            let mut r = Rd::new(t);
            r.skip(62).ok()?;
            let fs_selection = r.u16().ok()?;
            r.skip(4).ok()?; // usFirstCharIndex、usLastCharIndex
            let asc = r.i16().ok()?;
            let desc = r.i16().ok()?;
            let gap = r.i16().ok()?;
            Some((asc, desc, gap, fs_selection & (1 << 7) != 0))
        });
        let cmap = sfnt.need(b"cmap")?;
        let cmap_sub = cmap::select(cmap)?;
        let cff = match sfnt.table(b"CFF ") {
            Some(t) => Some(cff::Cff::parse(t)?),
            None => None,
        };
        if cff.is_none() {
            sfnt.need(b"loca")?;
            sfnt.need(b"glyf")?;
        }
        // 定位表是辅助数据：读不出来就当没有（字距按 0 算），不算字库坏。
        let gpos = sfnt.table(b"GPOS").and_then(|t| gpos::Gpos::parse(t).ok());
        let kern_tab = sfnt.table(b"kern");
        Ok(Font {
            sfnt,
            upem,
            num_glyphs,
            loca_long,
            hhea: (ascender, descender, line_gap),
            typo,
            n_hmetrics,
            cff,
            gpos,
            kern_tab,
            cmap,
            hmtx,
            cmap_sub,
        })
    }

    /// 每 em 的设计单位数。
    pub fn units_per_em(&self) -> u16 {
        self.upem
    }

    /// 字形总数（含 0 号缺字符）。
    pub fn num_glyphs(&self) -> u16 {
        self.num_glyphs
    }

    /// [`Path`] 坐标的尺度：每 em 有这么多轮廓单位（设计单位数的两倍）。
    pub fn outline_units_per_em(&self) -> u32 {
        2 * u32::from(self.upem)
    }

    /// 码点 → 字形号；字库里没有这个码点返 `None`（调用方按缺字符处理）。
    pub fn glyph(&self, cp: u32) -> Option<u16> {
        let lookup = match self.cmap_sub {
            Some((sub, fmt)) => cmap::lookup_in(sub, fmt, cp),
            None => Ok(None),
        };
        match lookup {
            Ok(Some(g)) if g != 0 && g < self.num_glyphs => Some(g),
            _ => None,
        }
    }

    /// 字形的推进量（设计单位）；字形号越界取缺字符的。
    pub fn advance(&self, gid: u16) -> u16 {
        let gid = if gid < self.num_glyphs { gid } else { 0 };
        let i = usize::from(gid.min(self.n_hmetrics - 1));
        Rd::new(self.hmtx).at(i * 4).u16().unwrap_or(0)
    }

    /// 两字形之间的字距调整量（设计单位，负数是收紧）；查不到返 0。取
    /// `GPOS` 的 `kern` 特性；没有时退到旧式 `kern` 表。
    pub fn kern(&self, prev: u16, next: u16) -> i16 {
        if let Some(g) = self.gpos {
            if !g.is_empty() {
                return g.kern(prev, next);
            }
        }
        self.kern_tab.map_or(0, |t| gpos::legacy_kern(t, prev, next))
    }

    /// 字形的轮廓（半个设计单位，y 轴向上）。空字形（空格一类）与越界的
    /// 字形号返空路径；零号是缺字符字形，照常取轮廓。
    pub fn outline(&self, gid: u16, path: &mut Path) -> Result<(), FontError> {
        path.verbs.clear();
        if gid >= self.num_glyphs {
            return Ok(());
        }
        if let Some(c) = self.cff {
            return c.outline(gid, path);
        }
        let loca = self.sfnt.need(b"loca")?;
        let glyf = self.sfnt.need(b"glyf")?;
        glyf::outline(glyf, loca, self.loca_long, gid, 0, path)
    }

    /// 上升部、下降部（正数）与行间距，单位是 em 的千分之一。取 `OS/2` 的
    /// 排版度量还是 `hhea`，看 `OS/2` 有没有置「用排版度量」位；没置就取
    /// `hhea`，`hhea` 的上升部与下降部全零再退到排版度量。
    pub fn metrics(&self) -> (i32, i32, i32) {
        let scale = |v: i32| ((v as i64 * 1000) / i64::from(self.upem)) as i32;
        let (a, d, g) = self.hhea;
        if let Some((ta, td, tg, flag)) = self.typo {
            if flag || (a == 0 && d == 0) {
                return (scale(i32::from(ta)), scale(-i32::from(td)), scale(i32::from(tg)));
            }
        }
        (scale(i32::from(a)), scale(-i32::from(d)), scale(i32::from(g)))
    }
}

/// 一张字库脸加一个字号：实现排面的字形来源。推进量与度量换算成 26.6
/// 定点的像素，轮廓在 [`glyph_bitmap`] 里换算。
#[derive(Debug, Clone, Copy)]
pub struct ScaledFont<'a> {
    font: &'a Font<'a>,
    /// 字号（26.6 定点，一个 em 的像素数乘 64）。
    size26: i32,
}

impl<'a> ScaledFont<'a> {
    pub fn new(font: &'a Font<'a>, size26: i32) -> ScaledFont<'a> {
        ScaledFont { font, size26: size26.clamp(0, 64 * 1024) }
    }

    pub fn font(&self) -> &'a Font<'a> {
        self.font
    }

    pub fn size26(&self) -> i32 {
        self.size26
    }

    /// 设计单位 → 26.6 定点像素（四舍五入）。排位热路径（`advance`/`kern`）用：
    /// 输入是 u16 推进量，`2·v·size26 ≤ 2³³`，走 i64 除法——ARM64 上 i128
    /// 除法是软件模拟（`__udivti3`），每字符两次。
    pub fn scale(&self, v: i64) -> i32 {
        let per_em = i64::from(self.font.outline_units_per_em()).max(1);
        ((2 * v * i64::from(self.size26) + per_em / 2).div_euclid(per_em)) as i32
    }

    /// 半个设计单位（[`Path`] 的坐标）→ 26.6 定点像素（四舍五入）。
    pub fn scale_half(&self, v: i64) -> i32 {
        scale_units(v, self.size26, self.font.outline_units_per_em())
    }
}

impl FontSource for ScaledFont<'_> {
    fn em(&self) -> i32 {
        self.size26
    }

    /// 字库里没有的码点落到零号缺字符字形（画出来是个空框，不是无声无息）。
    fn glyph(&self, cp: char) -> Option<u32> {
        Some(u32::from(self.font.glyph(cp as u32).unwrap_or(0)))
    }

    fn advance(&self, gid: u32) -> i32 {
        let gid = u16::try_from(gid).unwrap_or(0);
        self.scale(i64::from(self.font.advance(gid)))
    }

    fn kern(&self, prev: u32, next: u32) -> i32 {
        match (u16::try_from(prev), u16::try_from(next)) {
            (Ok(a), Ok(b)) => self.scale(i64::from(self.font.kern(a, b))),
            _ => 0,
        }
    }

    fn metrics(&self) -> FontMetrics {
        let (a, d, g) = self.font.metrics();
        let px = |per_mille: i32| ((i64::from(per_mille) * i64::from(self.size26) + 500) / 1000) as i32;
        FontMetrics { ascent: px(a), descent: px(d) + px(g) }
    }
}

/// 一个字形光栅成的蒙版：位图几何与它相对字形原点（基线上的横坐标零点）
/// 的位置，像素向下向右为正、单位是整像素。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphBitmap {
    pub left: i32,
    pub top: i32,
    pub w: u32,
    pub h: u32,
    /// 8 位覆盖率，行主序、步长 `w`、恰 `w·h` 字节。
    pub cov: Vec<u8>,
}

/// 单个字形位图的单边上界（像素）。
pub const MAX_GLYPH_PX: i32 = 1024;
/// 平坦化容差（26.6 定点）：1/64 像素。
const FLATTEN_TOL: i32 = 1;

/// 光栅一个字形。`phase_x`、`phase_y` 是子像素相位（各 0 到 3，四分之一
/// 像素一档）：字形落在整像素原点再加相位偏移上。位图的方格是轮廓的
/// 包围盒向外取整到整像素；空字形返零尺寸。
pub fn glyph_bitmap(
    font: &Font<'_>,
    gid: u16,
    size26: i32,
    phase_x: u8,
    phase_y: u8,
) -> Result<GlyphBitmap, FontError> {
    let empty = GlyphBitmap { left: 0, top: 0, w: 0, h: 0, cov: Vec::new() };
    let mut path = Path::new();
    font.outline(gid, &mut path)?;
    if path.is_empty() {
        return Ok(empty);
    }
    let sc = ScaledFont::new(font, size26);
    let (dx, dy) = (i32::from(phase_x & 3) * (PX / 4), i32::from(phase_y & 3) * (PX / 4));
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    let mut pt = |x: i64, y: i64| -> Point {
        let px = sc.scale_half(x).saturating_add(dx);
        let py = dy.saturating_sub(sc.scale_half(y)); // y 轴翻成向下
        x0 = x0.min(px);
        y0 = y0.min(py);
        x1 = x1.max(px);
        y1 = y1.max(py);
        Point::new(px, py)
    };
    let mut verbs: Vec<Verb> = Vec::with_capacity(path.verbs.len());
    for v in &path.verbs {
        verbs.push(match *v {
            PathVerb::Move(a, b) => Verb::MoveTo(pt(a, b)),
            PathVerb::Line(a, b) => Verb::LineTo(pt(a, b)),
            PathVerb::Quad(a, b, c, d) => Verb::QuadTo(pt(a, b), pt(c, d)),
            PathVerb::Cubic(a, b, c, d, e, f) => Verb::CubicTo(pt(a, b), pt(c, d), pt(e, f)),
            PathVerb::Close => Verb::Close,
        });
    }
    // 包围盒向外取整到整像素。
    let ceil_px = |v: i32| v.div_euclid(PX) + i32::from(v.rem_euclid(PX) != 0);
    let (left, top) = (x0.div_euclid(PX), y0.div_euclid(PX));
    let (w, h) = (ceil_px(x1) - left, ceil_px(y1) - top);
    if w > MAX_GLYPH_PX || h > MAX_GLYPH_PX {
        return Err(FontError::TooLarge("字形位图"));
    }
    if w <= 0 || h <= 0 {
        return Ok(empty);
    }
    // 平移到以位图左上角为原点。
    let (ox, oy) = (left.saturating_mul(PX), top.saturating_mul(PX));
    let shift = |p: Point| Point::new(p.x - ox, p.y - oy);
    for v in &mut verbs {
        match v {
            Verb::MoveTo(p) | Verb::LineTo(p) => *p = shift(*p),
            Verb::QuadTo(c, p) => {
                *c = shift(*c);
                *p = shift(*p);
            }
            Verb::CubicTo(c1, c2, p) => {
                *c1 = shift(*c1);
                *c2 = shift(*c2);
                *p = shift(*p);
            }
            Verb::Close => {}
        }
    }
    let mut segs: Vec<crate::outline::Segment> = Vec::new();
    flatten(&verbs, FLATTEN_TOL, &mut segs)?;
    let mut cov = vec![0u8; (w as usize) * (h as usize)];
    Rasterizer::new()
        .rasterize(&segs, w as usize, h as usize, &mut cov)
        .map_err(|_| FontError::TooLarge("字形位图"))?;
    Ok(GlyphBitmap { left, top, w: w as u32, h: h as u32, cov })
}

/// 半个设计单位 → 26.6 定点像素（四舍五入）。用宽位算：敌意字库里翻倍几十回的复合字形
/// 坐标乘上字号会越过 i64；结果窄化时回绕，越界的坐标随后由平坦化按坐标越界拒掉。
fn scale_units(v: i64, size26: i32, per_em: u32) -> i32 {
    let per_em = i128::from(per_em);
    ((i128::from(v) * i128::from(size26) + per_em / 2).div_euclid(per_em)) as i32
}

/// [`ScaledFont::scale`] 的 i64 形：输入有界时与 `scale_units(2·v)` 逐位等价。
#[cfg(test)]
fn scale_bounded_matches_i128(v: i64, size26: i32, per_em: u32) -> bool {
    let a = scale_units(2 * v, size26, per_em);
    let p = i64::from(per_em).max(1);
    let b = ((2 * v * i64::from(size26) + p / 2).div_euclid(p)) as i32;
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 半个设计单位换成像素：常规值照算，贴着 i64 两头的值不溢出（结果窄化回绕）。
    #[test]
    fn scaling_units_survives_the_ends_of_i64() {
        assert_eq!(scale_units(1000, 64 * 16, 2000), 512, "半个 em 的 16 像素是 8 像素");
        assert_eq!(scale_units(0, 64 * 16, 2000), 0);
        // (2 的 63 次方减 2) × 2 的 16 次方，加半个单位（2 的 13 次方）再除以 2 的 14 次方：
        // 2 的 65 次方减 8，窄化成 32 位是负 8。
        assert_eq!(scale_units(i64::MAX - 1, 64 * 1024, 1 << 14), -8);
        // 负 2 的 63 次方加 1 乘 1，加半个单位（2 的 31 次方减 1）恰是负 2 的 31 次方个分母
        // （2 的 32 次方减 1）：商是负 2 的 31 次方，窄化成 32 位是 i32 的最小值。
        assert_eq!(scale_units(i64::MIN + 1, 1, u32::MAX), i32::MIN);
        // 排位热路径的 i64 形与 i128 形在有界输入下逐位等价。
        for v in [0i64, 1, 100, 1000, 65535] {
            for size26 in [8i32 * 64, 16 * 64, 48 * 64, 64 * 1024] {
                for per_em in [1000u32, 2000, 1 << 14] {
                    assert!(scale_bounded_matches_i128(v, size26, per_em), "v={v} size26={size26} per_em={per_em}");
                }
            }
        }
        let _ = scale_units(i64::MIN, 64 * 1024, 1 << 14);
    }
}
