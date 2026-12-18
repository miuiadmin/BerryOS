//! 跟随解析与行环的合成面（设计稿 design-verbose-plumbing-v2 §3.2 尾窗与半行、
//! §3.3 跟随解析）。
//!
//! [`Face::feed`] 喂一轮环字节（`0x84 op=5` / op=8 跟随读的增量、fbinfo 页里的装载器
//! 日志）：按 `\n` 切行、`\r` 丢弃、半行留在 `part` 等下一轮续拼；每个完整段
//! 解码成码点、判级、按列宽折行进行环；返回本轮 [`Delta`]（新行数、滚动行数、
//! 脏行区间、隐藏数）。读者与写者并发最坏读到半行，所以只有到 `\n` 为止的
//! 内容算行；超 160 字节的逻辑行在码点边界处硬切，后续段标 [`attrs::CONT_CUT`]。
//!
//! 渲染不在这里：[`Face::row`] 交出格元编码与宽字位图，由调用方 blit。可见窗口
//! = 环尾 `rows` 行；屏满后每来一行窗口上移一行，本轮来 k 行只算一次滚动，
//! 脏区是整幅（调用方每轮至多一次整屏 memmove 再 blit）；追加时只是新增行带。
//!
//! 行环（512 × 192 B）在堆上；`Face` 本体由调用方 `Box::leak` 常驻（guifbd 的
//! 栈只有 32 KiB）。`feed` 的栈用量是一段码点缓冲（640 B）加一行（192 B）。

use crate::glyph::{self, CellGlyph};
use crate::level::{self, Level};
use crate::line::{attrs, Layout, Line, Ring, DEFAULT_CAP, MAX_COLS};
use crate::utf8;

/// 硬切：逻辑行超过 CUT 字节时在码点边界处切开（klog 行上限 192 B、串口行
/// 实测最长 156；240 B 的 HEXYL 行切两段）。
pub const CUT: usize = MAX_COLS;
/// 心跳文本里服务名最多保留的字节数。
pub const SVC_NAME_MAX: usize = 15;

/// 一轮 `feed` 的增量。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delta {
    /// 本轮推进行环的行数（过滤后，含折行与硬切的续行）。
    pub new_rows: u32,
    /// 本轮可见窗口上移的行数（屏满后每来一行加一）。
    pub scrolled: u32,
    /// 脏行区间（屏幕行，含两端）；`dirty_y0 > dirty_y1` 表示无。
    pub dirty_y0: u16,
    /// 同上。
    pub dirty_y1: u16,
    /// 本轮被过滤掉的逻辑行数（级别低于 `filter`）。
    pub hidden: u32,
    /// 本轮完成的逻辑行数（含隐藏；以 `\n` 计）。
    pub lines: u32,
}

impl Default for Delta {
    /// 无增量（脏行区间空：`dirty_y0 = 1 > dirty_y1 = 0`）。
    fn default() -> Delta {
        Delta {
            new_rows: 0,
            scrolled: 0,
            dirty_y0: 1,
            dirty_y1: 0,
            hidden: 0,
            lines: 0,
        }
    }
}

impl Delta {
    /// 脏行区间（含两端）；无脏行返回 `None`。
    pub fn dirty(&self) -> Option<(u16, u16)> {
        (self.dirty_y0 <= self.dirty_y1).then_some((self.dirty_y0, self.dirty_y1))
    }

    /// 本轮有新行上屏。
    pub fn has_new(&self) -> bool {
        self.new_rows != 0
    }
}

/// 屏幕行或环内一行的只读视图（给 blit 用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row<'a> {
    /// 格元字节（有效前 `n` 格；编码见 [`crate::glyph`]）。
    pub cells: &'a [u8],
    /// 宽字位图（192 位；bit i = 第 i 格是宽字的首格）。
    pub wide: &'a [u64; 3],
    /// 格数（宽字算两格）。
    pub n: u16,
    /// 级别（调用方按级别配色）。
    pub level: Level,
    /// 属性位（[`attrs`]）。
    pub attrs: u8,
}

static ZERO_WIDE: [u64; 3] = [0; 3];
static NO_CELLS: [u8; 0] = [];

impl<'a> Row<'a> {
    /// 格元字节（有效前 `n` 格）。
    #[inline]
    pub fn cells(&self) -> &'a [u8] {
        self.cells
    }

    /// 格数（宽字算两格）。
    #[inline]
    pub fn n(&self) -> u16 {
        self.n
    }

    /// 级别。
    #[inline]
    pub fn level(&self) -> Level {
        self.level
    }

    /// 属性位。
    #[inline]
    pub fn attrs(&self) -> u8 {
        self.attrs
    }

    /// 空行（无格元）。
    pub fn is_blank(&self) -> bool {
        self.n == 0
    }

    /// 续行（硬切或折行的后续段）。
    pub fn is_cont(&self) -> bool {
        self.attrs & (attrs::CONT_CUT | attrs::CONT_FOLD) != 0
    }

    /// 逐字迭代 `(列, 字形, 占格)`，只在一个字形的起始格产出。
    pub fn glyphs(&self) -> glyph::CellIter<'a> {
        glyph::iter(self.cells, self.wide)
    }

    /// 第 `i` 格的字形与占格。
    pub fn cell(&self, i: usize) -> Option<(CellGlyph, usize)> {
        glyph::cell_at(self.cells, self.wide, i)
    }

    /// 第 `i` 格是否是宽字的首格。
    pub fn is_wide_at(&self, i: usize) -> bool {
        i < 192 && (self.wide[i >> 6] >> (i & 63)) & 1 != 0
    }
}

fn row_of(l: &Line) -> Row<'_> {
    Row {
        cells: l.cells(),
        wide: l.wide_bits(),
        n: l.n(),
        level: l.level(),
        attrs: l.attrs(),
    }
}

const fn blank_row() -> Row<'static> {
    Row {
        cells: &NO_CELLS,
        wide: &ZERO_WIDE,
        n: 0,
        level: Level::Info,
        attrs: 0,
    }
}

/// 半行留存：未到 `\n` 的字节、当前逻辑行是否已开头、头段级别与是否隐藏。
#[derive(Clone, Copy)]
struct Partial {
    buf: [u8; CUT],
    len: usize,
    in_line: bool,
    head_level: Level,
    hidden: bool,
}

impl Partial {
    const fn new() -> Partial {
        Partial {
            buf: [0; CUT],
            len: 0,
            in_line: false,
            head_level: Level::Info,
            hidden: false,
        }
    }
}

/// 开机滚日志文字面：列数、行数、行环、半行留存、过滤级别、最近服务名。
pub struct Face {
    cols: u16,
    rows: u16,
    ring: Ring,
    part: Partial,
    /// 最低显示级别（`level >= filter` 上屏）；缺省 [`Level::Info`]（Debug 隐藏）。
    /// 只影响之后 `feed` 进来的行；隐藏的行不进环，所以调高再调低不会把早先
    /// 隐藏的行找回来。
    pub filter: Level,
    last_svc: [u8; SVC_NAME_MAX],
    last_svc_len: u8,
    scrolls: u32,
    hidden_total: u32,
    lines_total: u32,
    cuts: u32,
}

impl Face {
    /// 构造：`cols` 封顶 [`MAX_COLS`]；`cols == 0 || rows == 0 || cap == 0` 返回
    /// `None`（畸形几何不带病进面）。`cap` 行在堆上，分配不到同样返回 `None`。
    pub fn new(cols: u16, rows: u16, cap: usize) -> Option<Face> {
        if cols == 0 || rows == 0 || cap == 0 {
            return None;
        }
        Some(Face {
            cols: cols.min(MAX_COLS as u16),
            rows,
            ring: Ring::try_new(cap)?,
            part: Partial::new(),
            filter: Level::Info,
            last_svc: [0; SVC_NAME_MAX],
            last_svc_len: 0,
            scrolls: 0,
            hidden_total: 0,
            lines_total: 0,
            cuts: 0,
        })
    }

    /// 按版式构造，环容量 [`DEFAULT_CAP`]。
    pub fn for_layout(layout: &Layout) -> Option<Face> {
        Face::new(layout.cols, layout.rows, DEFAULT_CAP)
    }

    /// 列数。
    #[inline]
    pub fn cols(&self) -> u16 {
        self.cols
    }

    /// 行数。
    #[inline]
    pub fn rows(&self) -> u16 {
        self.rows
    }

    /// 环容量。
    #[inline]
    pub fn cap(&self) -> usize {
        self.ring.cap()
    }

    /// 版式（由列数行数回推，原点取边距常量）。
    pub fn layout(&self) -> Layout {
        Layout::from_grid(self.cols, self.rows)
    }

    /// 最低显示级别。
    #[inline]
    pub fn filter(&self) -> Level {
        self.filter
    }

    /// 设最低显示级别（只影响之后喂进来的行）。
    pub fn set_filter(&mut self, l: Level) {
        self.filter = l;
    }

    /// 已上屏行数 = `min(环长, rows)`（自证行 `bootlog face on rows=` 的 N）。
    pub fn shown(&self) -> u16 {
        self.ring.len().min(self.rows as usize) as u16
    }

    /// 环内行数。
    pub fn ring_len(&self) -> usize {
        self.ring.len()
    }

    /// 环内自最老起第 `i` 行（`i >= ring_len()` 给空行）。
    pub fn ring_row(&self, i: usize) -> Row<'_> {
        if i < self.ring.len() {
            row_of(self.ring.get(i))
        } else {
            blank_row()
        }
    }

    /// 屏幕第 `y` 行（可见窗口 = 环尾 `rows` 行；还没填到的行给空行）。
    pub fn row(&self, y: u16) -> Row<'_> {
        let v = self.shown() as usize;
        if (y as usize) >= v {
            return blank_row();
        }
        row_of(self.ring.get(self.ring.len() - v + y as usize))
    }

    /// 半行留存字节数（自证行用）。
    pub fn pending(&self) -> usize {
        self.part.len
    }

    /// 累计完成的逻辑行数。
    pub fn total_lines(&self) -> u32 {
        self.lines_total
    }

    /// 累计被过滤的逻辑行数。
    pub fn total_hidden(&self) -> u32 {
        self.hidden_total
    }

    /// 累计滚动行数。
    pub fn total_scrolled(&self) -> u32 {
        self.scrolls
    }

    /// 累计硬切次数。
    pub fn total_cuts(&self) -> u32 {
        self.cuts
    }

    /// 最近一个打过 `name:` 行的服务名（不论级别、不论是否隐藏）。
    pub fn last_svc(&self) -> &[u8] {
        &self.last_svc[..self.last_svc_len as usize]
    }

    /// 心跳文本 `waiting <最近服务> <秒>s`（见 [`heartbeat_text`]）。
    pub fn heartbeat(&self, out: &mut [u8], secs: u32) -> Option<usize> {
        heartbeat_text(out, self.last_svc(), secs)
    }

    /// 喂一轮环字节，返回本轮增量。
    pub fn feed(&mut self, bytes: &[u8]) -> Delta {
        let mut d = Delta::default();
        let mut first: Option<u16> = None;
        let mut last: u16 = 0;
        for &b in bytes {
            match b {
                b'\r' => {}
                b'\n' => {
                    let len = self.part.len;
                    self.emit(&mut d, &mut first, &mut last, 0, len);
                    if self.part.hidden {
                        d.hidden += 1;
                        self.hidden_total += 1;
                    }
                    self.part.len = 0;
                    self.part.in_line = false;
                    d.lines += 1;
                    self.lines_total += 1;
                }
                _ => {
                    if self.part.len == CUT {
                        // 硬切：在最后一个完整码点之后切，残缺的尾巴留到下一段。
                        let cut = last_boundary(&self.part.buf).max(1);
                        self.emit(&mut d, &mut first, &mut last, 0, cut);
                        self.part.buf.copy_within(cut..CUT, 0);
                        self.part.len = CUT - cut;
                        self.cuts += 1;
                    }
                    self.part.buf[self.part.len] = b;
                    self.part.len += 1;
                }
            }
        }
        if d.scrolled > 0 {
            d.dirty_y0 = 0;
            d.dirty_y1 = self.rows - 1;
        } else if let Some(f) = first {
            d.dirty_y0 = f;
            d.dirty_y1 = last;
        } else {
            d.dirty_y0 = 1;
            d.dirty_y1 = 0;
        }
        d
    }

    /// 发出 `part.buf[start..start+len]` 这一段：头段判级、续段沿用头段级别；
    /// 隐藏的段直接丢；否则解码、折行进行环。空段（空行）也推一行空行。
    fn emit(
        &mut self,
        d: &mut Delta,
        first: &mut Option<u16>,
        last: &mut u16,
        start: usize,
        len: usize,
    ) {
        let mut cps = [0u32; CUT];
        let n = utf8::decode(&self.part.buf[start..start + len], &mut cps);
        let (level, hidden, cont) = if self.part.in_line {
            (self.part.head_level, self.part.hidden, true)
        } else {
            let level = level::classify(&cps[..n]);
            self.part.in_line = true;
            self.part.head_level = level;
            self.part.hidden = level < self.filter;
            self.note_svc(&cps[..n]);
            (level, self.part.hidden, false)
        };
        if hidden {
            return;
        }
        let cols = self.cols as usize;
        let mut line = Line::blank();
        line.set_level(level);
        let mut at = if cont { attrs::CONT_CUT } else { 0 };
        for &cp in &cps[..n] {
            let w = glyph::width_of(cp);
            if line.n() as usize + w > cols {
                // 折行：续行不缩进；宽字落在末列放不下就整字挪到下一行。
                line.set_attrs(at);
                self.push_line(line, d, first, last);
                line = Line::blank();
                line.set_level(level);
                at = attrs::CONT_FOLD | if cont { attrs::CONT_CUT } else { 0 };
                if w > cols {
                    continue;
                }
            }
            glyph::put_cp(&mut line, cp);
        }
        line.set_attrs(at);
        self.push_line(line, d, first, last);
    }

    fn push_line(&mut self, line: Line, d: &mut Delta, first: &mut Option<u16>, last: &mut u16) {
        let visible_before = self.ring.len().min(self.rows as usize);
        self.ring.push(line);
        d.new_rows += 1;
        if visible_before == self.rows as usize {
            d.scrolled += 1;
            self.scrolls += 1;
        } else {
            let y = visible_before as u16;
            *first = Some(first.map_or(y, |f| f.min(y)));
            *last = (*last).max(y);
        }
    }

    fn note_svc(&mut self, cps: &[u32]) {
        if let Some(name) = level::service_name(cps) {
            let n = name.len().min(SVC_NAME_MAX);
            for (i, &c) in name[..n].iter().enumerate() {
                self.last_svc[i] = c as u8;
            }
            self.last_svc_len = n as u8;
        }
    }
}

/// `buf` 里最后一个完整码点之后的位置（硬切点）：只把落在 `buf` 末尾的残缺合法 UTF-8
/// 前缀留给下一段续拼，行内中段的非法字节照常推进（交给 `utf8::decode` 换占位框），
/// 不提前在非法字节处截断整行；没有可切字节时由调用方 `.max(1)` 保底。
fn last_boundary(buf: &[u8]) -> usize {
    // An incomplete UTF-8 scalar has at most three bytes. A valid lead
    // cannot be a continuation of a scalar starting before this window.
    for start in (buf.len().saturating_sub(3)..buf.len()).rev() {
        match buf[start] {
            0x80..=0xBF => continue,
            0xC2..=0xF4 => {
                // Only a legal but incomplete prefix may cross the hard cut.
                if let Err(err) = core::str::from_utf8(&buf[start..]) {
                    if err.error_len().is_none() {
                        return start;
                    }
                }
            }
            _ => {}
        }
        break;
    }
    buf.len()
}

/// 心跳文本 `waiting <svc> <secs>s` 写进 `out`，返回字节数；`out` 不够返回
/// `None` 不写。`svc` 超过 [`SVC_NAME_MAX`] 截到 15 字节。只产文本，不打串口。
pub fn heartbeat_text(out: &mut [u8], svc: &[u8], secs: u32) -> Option<usize> {
    let mut tmp = [0u8; 8 + SVC_NAME_MAX + 1 + 10 + 1];
    tmp[..8].copy_from_slice(b"waiting ");
    let mut n = 8;
    let svc = &svc[..svc.len().min(SVC_NAME_MAX)];
    tmp[n..n + svc.len()].copy_from_slice(svc);
    n += svc.len();
    tmp[n] = b' ';
    n += 1;
    n += write_u32(&mut tmp[n..], secs);
    tmp[n] = b's';
    n += 1;
    if out.len() < n {
        return None;
    }
    out[..n].copy_from_slice(&tmp[..n]);
    Some(n)
}

fn write_u32(out: &mut [u8], mut v: u32) -> usize {
    let mut dig = [0u8; 10];
    let mut k = dig.len();
    loop {
        k -= 1;
        dig[k] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let s = &dig[k..];
    out[..s.len()].copy_from_slice(s);
    s.len()
}

#[cfg(test)]
pub(crate) fn row_text(r: &Row<'_>) -> alloc::string::String {
    use alloc::string::String;
    let mut s = String::new();
    for (_, g, w) in r.glyphs() {
        match g {
            CellGlyph::Ascii(b) => s.push(b as char),
            CellGlyph::Narrow(_) => s.push('?'),
            CellGlyph::Wide(_) => s.push_str("??"),
        }
        let _ = w;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(r: Row<'_>) -> alloc::string::String {
        row_text(&r)
    }

    /// 行文本回放：按 ASCII 还原（非 ASCII 一格一个问号、宽字两个）。
    fn screen(face: &Face) -> alloc::vec::Vec<alloc::string::String> {
        (0..face.rows()).map(|y| text(face.row(y))).collect()
    }

    // —— 切行、丢回车、半行续拼 ——
    #[test]
    fn splits_on_lf_drops_cr_keeps_partial() {
        let mut f = Face::new(20, 4, 8).unwrap();
        let d = f.feed(b"AB\r\nCD\r");
        assert_eq!(d.lines, 1);
        assert_eq!(d.new_rows, 1);
        assert_eq!(d.dirty(), Some((0, 0)));
        assert_eq!(f.pending(), 2, "CD 是半行，留在 part");
        let d = f.feed(b"\nEF");
        assert_eq!(d.lines, 1);
        assert_eq!(d.dirty(), Some((1, 1)));
        assert_eq!(f.pending(), 2);
        assert_eq!(screen(&f), vec!["AB", "CD", "", ""]);
        let d = f.feed(b"");
        assert_eq!(d, Delta::default());
        assert_eq!(d.dirty(), None);
    }

    // —— 撕裂纹：任意切点分成两轮，结果与整份一次喂相同 ——
    #[test]
    fn torn_feed_matches_single_feed() {
        let whole: alloc::vec::Vec<u8> = (0..40)
            .flat_map(|i| {
                let mut v = alloc::format!("line-{i:02} ").into_bytes();
                if i % 3 == 0 {
                    v.extend_from_slice(&[0xE5, 0x88, 0x86]); // 分
                }
                v.push(b'\n');
                v
            })
            .collect();
        let mut once = Face::new(16, 200, 512).unwrap();
        once.feed(&whole);
        for cut in [0usize, 1, 7, 8, 9, 10, 11, whole.len() / 2, whole.len() - 1, whole.len()] {
            let mut torn = Face::new(16, 200, 512).unwrap();
            torn.feed(&whole[..cut]);
            torn.feed(&whole[cut..]);
            assert_eq!(torn.ring_len(), once.ring_len(), "cut={cut}");
            assert_eq!(torn.total_lines(), once.total_lines(), "cut={cut}");
            for i in 0..once.ring_len() {
                assert_eq!(torn.ring_row(i), once.ring_row(i), "cut={cut} row={i}");
            }
        }
    }

    // —— 超长行硬切：160 处切、续段标 CONT_CUT、三字节字不劈 ——
    #[test]
    fn hard_cut_at_160_marks_continuation() {
        let mut f = Face::new(40, 10, 16).unwrap();
        // 200 个 ASCII：160 + 40。
        let mut v = alloc::vec::Vec::new();
        v.extend(core::iter::repeat(b'x').take(200));
        v.push(b'\n');
        let d = f.feed(&v);
        assert_eq!(d.lines, 1);
        assert_eq!(d.new_rows, 5, "160/40 折成 4+1 行");
        assert_eq!(f.total_cuts(), 1);
        let rows: alloc::vec::Vec<(u16, u8)> = (0..f.ring_len()).map(|i| (f.ring_row(i).n(), f.ring_row(i).attrs())).collect();
        assert_eq!(rows, vec![(40, 0), (40, attrs::CONT_FOLD), (40, attrs::CONT_FOLD), (40, attrs::CONT_FOLD), (40, attrs::CONT_CUT)]);
        // 三字节字跨 160：158 个 a 后是 E5 88（第 159、160 字节），第 161 字节 0x86 到来时
        // 在 158 处切，E5 88 留到续段并与 0x86 拼回整字。
        let mut f = Face::new(200, 10, 16).unwrap();
        let mut v = alloc::vec::Vec::new();
        v.extend(core::iter::repeat(b'a').take(158));
        v.extend_from_slice(&[0xE5, 0x88]);
        v.push(0x86);
        v.extend(core::iter::repeat(b'b').take(10));
        v.push(b'\n');
        f.feed(&v);
        assert_eq!(f.ring_len(), 2);
        let (r0, r1) = (text(f.ring_row(0)), text(f.ring_row(1)));
        assert_eq!(r0.len(), 158);
        assert_eq!(r0.chars().all(|c| c == 'a'), true);
        assert_eq!(r1, "??bbbbbbbbbb");
        assert_eq!(f.ring_row(1).attrs(), attrs::CONT_CUT);
        // 恰 160 字节的行不切：段尾残缺序列解码成占位框。
        let mut f = Face::new(200, 10, 16).unwrap();
        let mut v = alloc::vec::Vec::new();
        v.extend(core::iter::repeat(b'a').take(158));
        v.extend_from_slice(&[0xE5, 0x88]);
        v.push(b'\n');
        f.feed(&v);
        assert_eq!((f.ring_len(), f.total_cuts()), (1, 0));
        let r0 = text(f.ring_row(0));
        assert_eq!(r0.len(), 159);
        assert!(r0.ends_with('?') && r0.chars().take(158).all(|c| c == 'a'));
    }

    // —— 折行：列边界折、续行不缩进、宽字落末列整字挪下一行 ——
    #[test]
    fn folds_at_column_boundary() {
        let mut f = Face::new(10, 4, 8).unwrap();
        f.feed(b"abcdefghijklmnopqrstuvwxy\n");
        let rows: alloc::vec::Vec<_> = (0..f.ring_len()).map(|i| (text(f.ring_row(i)), f.ring_row(i).attrs())).collect();
        assert_eq!(rows, vec![("abcdefghij".into(), 0), ("klmnopqrst".into(), attrs::CONT_FOLD), ("uvwxy".into(), attrs::CONT_FOLD)]);
        // 宽字落在第 10 列（末列）：放不下两格，上一行留一格空，整字到下一行。
        let mut f = Face::new(10, 4, 8).unwrap();
        f.feed(b"123456789\xE5\x88\x86z\n");
        assert_eq!(f.ring_len(), 2);
        assert_eq!(f.ring_row(0).n(), 9);
        assert_eq!(f.ring_row(0).cells(), b"123456789");
        assert_eq!(text(f.ring_row(1)), "??z");
        assert_eq!(f.ring_row(1).attrs(), attrs::CONT_FOLD);
        // 空行也是一行。
        let mut f = Face::new(10, 4, 8).unwrap();
        let d = f.feed(b"a\n\n\nb\n");
        assert_eq!((d.lines, d.new_rows), (4, 4));
        assert_eq!(screen(&f), vec!["a", "", "", "b"]);
    }

    // —— 非 ASCII：宽字两格、占位一格 ——
    #[test]
    fn non_ascii_wide_and_placeholder() {
        let mut f = Face::new(64, 4, 8).unwrap();
        f.feed(b"vblk: \xE5\x88\x86\xE5\x8C\xba bad \xFF\xF0\x9F\x98\x80 \xE2\x96\xA1\n");
        let r = f.ring_row(0);
        // vblk: =6, 分区 =4 格, " bad " =5, FF =1 占位, U+1F600 查不到 =1 占位, " " =1, □ =1 占位
        assert_eq!(r.n(), 6 + 4 + 5 + 1 + 1 + 1 + 1);
        assert_eq!(r.level(), Level::Warn);
        assert_eq!(text(r), "vblk: ???? bad ?? ?");
        let narrow_idx = |r: Row<'_>, i: usize| match r.cell(i).unwrap().0 {
            CellGlyph::Narrow(_) => true,
            _ => false,
        };
        assert!(narrow_idx(r, 15) && narrow_idx(r, 16) && narrow_idx(r, 18));
        assert_eq!(r.cell(15).unwrap().0, CellGlyph::Narrow(glyph::placeholder()));
        assert_eq!(r.cell(18).unwrap().0, CellGlyph::Narrow(glyph::placeholder()));
        assert!(r.is_wide_at(6) && !r.is_wide_at(7) && r.is_wide_at(8) && !r.is_wide_at(9));
        assert!(!r.is_wide_at(10));
    }

    // —— 环回绕：容量 4、屏 2 行，推 6 行后只剩最新 4 行，窗口是最新 2 行 ——
    #[test]
    fn ring_wraps_and_window_is_tail() {
        let mut f = Face::new(8, 2, 4).unwrap();
        let d = f.feed(b"1\n2\n3\n4\n5\n6\n");
        assert_eq!(f.ring_len(), 4);
        let rows: alloc::vec::Vec<_> = (0..4).map(|i| text(f.ring_row(i))).collect();
        assert_eq!(rows, vec!["3", "4", "5", "6"]);
        assert_eq!(screen(&f), vec!["5", "6"]);
        assert_eq!((d.new_rows, d.lines), (6, 6));
        assert_eq!(d.scrolled, 4, "屏 2 行：第 3 行起每行滚一格");
        assert_eq!(f.total_scrolled(), 4);
        // 屏未满前 ring_row 与 row 对齐。
        let mut f = Face::new(8, 3, 4).unwrap();
        f.feed(b"1\n2\n");
        assert_eq!(screen(&f), vec!["1", "2", ""]);
        assert_eq!(f.shown(), 2);
        assert_eq!(text(f.ring_row(9)), "");
    }

    // —— 脏行并集：追加只报新增行带，滚动报整幅 ——
    #[test]
    fn dirty_rows_union() {
        let mut f = Face::new(8, 3, 16).unwrap();
        let d = f.feed(b"a\nb\n");
        assert_eq!(d.dirty(), Some((0, 1)));
        let d = f.feed(b"c\n");
        assert_eq!(d.dirty(), Some((2, 2)));
        assert_eq!(d.scrolled, 0);
        let d = f.feed(b"d\ne\n");
        assert_eq!(d.scrolled, 2);
        assert_eq!(d.dirty(), Some((0, 2)), "滚动后整幅脏");
        let d = f.feed(b"no-newline");
        assert_eq!(d.dirty(), None);
        // 同轮里先追加后滚动：整幅。
        let mut f = Face::new(8, 3, 16).unwrap();
        let d = f.feed(b"a\nb\nc\nd\n");
        assert_eq!((d.new_rows, d.scrolled), (4, 1));
        assert_eq!(d.dirty(), Some((0, 2)));
        // 同轮多行折行：脏区是并集。
        let mut f = Face::new(4, 10, 16).unwrap();
        let d = f.feed(b"abcdef\nxy\n");
        assert_eq!(d.dirty(), Some((0, 2)));
    }

    // —— 过滤：Debug 缺省隐藏、不进环、计数；set_filter 后放开 ——
    #[test]
    fn filter_hides_debug_by_default() {
        let mut f = Face::new(40, 10, 16).unwrap();
        let d = f.feed(b"guifbd: F sid=0\nKVA ok\ntele: sw\nplain\n");
        assert_eq!((d.lines, d.new_rows, d.hidden), (4, 2, 2));
        assert_eq!(screen(&f)[..2], vec!["KVA ok", "plain"]);
        assert_eq!(f.total_hidden(), 2);
        f.set_filter(Level::Debug);
        let d = f.feed(b"tele: sw\n");
        assert_eq!((d.new_rows, d.hidden), (1, 0));
        f.set_filter(Level::Milestone);
        let d = f.feed(b"plain\nBLKD ok n=512\n");
        assert_eq!((d.new_rows, d.hidden), (1, 1));
        assert_eq!(f.ring_row(f.ring_len() - 1).level(), Level::Milestone);
    }

    // —— 心跳：文本形态、最近服务名取自 name: 行（含隐藏行）、超长截 15 ——
    #[test]
    fn heartbeat_text_and_last_svc() {
        let mut buf = [0u8; 64];
        assert_eq!(heartbeat_text(&mut buf, b"vblk", 12), Some(16));
        assert_eq!(&buf[..16], b"waiting vblk 12s");
        assert_eq!(heartbeat_text(&mut buf, b"", 0), Some(11));
        assert_eq!(&buf[..11], b"waiting  0s");
        assert_eq!(heartbeat_text(&mut buf, b"gui-inputd-long-name", 12345), Some(30));
        assert_eq!(&buf[..30], b"waiting gui-inputd-long 12345s");
        let mut small = [0u8; 15];
        assert_eq!(heartbeat_text(&mut small, b"vblk", 12), None, "放不下返回 None 不写");
        assert_eq!(small, [0; 15]);
        let mut exact = [0u8; 16];
        assert_eq!(heartbeat_text(&mut exact, b"vblk", 12), Some(16), "恰好放下");
        assert_eq!(&exact[..], b"waiting vblk 12s");
        let mut f = Face::new(40, 4, 8).unwrap();
        assert_eq!(f.last_svc(), b"");
        f.feed(b"KVA ok\n");
        assert_eq!(f.last_svc(), b"");
        f.feed(b"vblk: \xE5\x88\x86\xE5\x8C\xba bad MBR\n");
        assert_eq!(f.last_svc(), b"vblk");
        f.feed(b"guifbd: F sid=0\n");
        assert_eq!(f.last_svc(), b"guifbd", "隐藏的 Debug 行也算最近说话的服务");
        f.feed(b"app APPDEMO gui deferred\n");
        assert_eq!(f.last_svc(), b"guifbd", "app 行不带服务名，不覆盖");
        assert_eq!(f.heartbeat(&mut buf, 3), Some(17));
        assert_eq!(&buf[..17], b"waiting guifbd 3s");
    }

    // —— 构造拒面与版式回推 ——
    #[test]
    fn new_rejects_degenerate() {
        assert!(Face::new(0, 4, 8).is_none());
        assert!(Face::new(4, 0, 8).is_none());
        assert!(Face::new(4, 4, 0).is_none());
        let f = Face::new(1000, 4, 8).unwrap();
        assert_eq!(f.cols(), 160, "列数封顶 MAX_COLS");
        assert_eq!(f.layout(), Layout::from_grid(160, 4));
        assert_eq!(f.cap(), 8);
        assert_eq!(f.filter(), Level::Info);
        let l = Layout::for_screen(1088, 1920);
        let f = Face::for_layout(&l).unwrap();
        assert_eq!((f.cols(), f.rows(), f.cap()), (134, 119, DEFAULT_CAP));
    }

    #[test]
    fn hard_cut_retains_only_a_completable_suffix() {
        for prefix in [b"".as_slice(), b"abc", &[0xff, 0xe0, 0x80], &[0xf0, 0x90, 0x80, 0x80]] {
            for ch in ['a', 'é', '界', '🫐'] {
                let mut bytes = [0; 4];
                let encoded = ch.encode_utf8(&mut bytes).as_bytes();
                for len in 0..=encoded.len() {
                    let mut input = prefix.to_vec();
                    input.extend_from_slice(&encoded[..len]);
                    let expected = if len == encoded.len() { input.len() } else { prefix.len() };
                    assert_eq!(last_boundary(&input), expected, "{input:?}");
                }
            }
        }
    }

    /// last_boundary：纯 ASCII 切满、末尾残缺序列之前切、非法字节按一字节。
    #[test]
    fn last_boundary_cases() {
        let mut b = [b'a'; 160];
        assert_eq!(last_boundary(&b), 160);
        b[157] = 0xE5;
        b[158] = 0x88;
        b[159] = 0x86;
        assert_eq!(last_boundary(&b), 160);
        // 落在末尾的残缺合法前缀才留给下一段续拼。
        b[157] = b'a';
        b[158] = 0xE5;
        b[159] = 0x88;
        assert_eq!(last_boundary(&b), 158, "尾部的 E5 88 残缺 → 在 158 切");
        b[157] = 0xF0;
        b[158] = 0x9F;
        b[159] = 0x98;
        assert_eq!(last_boundary(&b), 157, "尾部的四字节残缺前缀 → 在 157 切");
        // 行内中段的非法前导字节（后面已有非续字节）或尾部代理项前缀不可续拼 → 照常扫满 160。
        b[157] = 0xE5;
        b[158] = 0x88;
        b[159] = b'a';
        assert_eq!(last_boundary(&b), 160, "E5 88 后已接 ASCII → 行内非法，扫满 160");
        b[157] = b'a';
        b[158] = 0xED;
        b[159] = 0xA0;
        assert_eq!(last_boundary(&b), 160, "代理项 ED A0 不可能补成合法码点，扫满 160");
        b[157] = 0xFF;
        b[158] = b'a';
        b[159] = b'a';
        assert_eq!(last_boundary(&b), 160, "FF 当一字节");
        assert_eq!(last_boundary(&[]), 0);
        let b = [0xF0, 0x9F];
        assert_eq!(last_boundary(&b), 0);
        // 端到端：行内靠前的非法前导字节不得把 >160B 的行提前截碎、弄丢 Warn 级别。
        let mut f = Face::new(160, 10, 16).unwrap();
        let mut line = b"vblk: \xE5fail ".to_vec();
        line.extend(core::iter::repeat(b'x').take(160));
        line.push(b'\n');
        f.feed(&line);
        assert_eq!((f.total_cuts(), f.ring_len(), f.last_svc()), (1, 2, &b"vblk"[..]));
        assert_eq!(f.ring_row(0).level(), Level::Warn);
        assert_eq!(f.ring_row(1).attrs(), attrs::CONT_CUT);
    }

    // —— 对拍分诊补钉（2026-12-09）：恰等边界，期望值手算 ——

    #[test]
    fn heartbeat_text_at_full_length_fits_exactly() {
        // 名截到 15 字节、秒数 10 位：8 + 15 + 1 + 10 + 1 = 35 字节，恰是内部拼装缓冲的大小；
        // 输出短一字节就放不下（None、不写）。
        let mut buf = [0u8; 64];
        assert_eq!(heartbeat_text(&mut buf, &[b'x'; 20], u32::MAX), Some(35));
        assert_eq!(&buf[..35], b"waiting xxxxxxxxxxxxxxx 4294967295s");
        let mut small = [0u8; 34];
        assert_eq!(heartbeat_text(&mut small, &[b'x'; 20], u32::MAX), None);
        assert_eq!(small, [0u8; 34]);
    }

    /// 两字节序列（é = C3 A9）：完整照常扫过；尾部只剩前导字节在序列之前切。
    #[test]
    fn last_boundary_handles_two_byte_sequences() {
        assert_eq!(last_boundary(b"a\xC3\xA9b"), 4);
        assert_eq!(last_boundary(&[0xC3, 0xA9]), 2);
        assert_eq!(last_boundary(b"a\xC3"), 1);
        assert_eq!(last_boundary(&[0xC3]), 0);
        // 第二字节越界（DF 后接 C0）：行内非法，按一字节推进、扫满。
        assert_eq!(last_boundary(&[b'a', 0xDF, 0xC0, b'b']), 4);
    }

    #[test]
    fn has_new_tracks_new_rows_not_pending_bytes() {
        let mut f = Face::new(8, 3, 16).unwrap();
        assert!(!f.feed(b"no-newline").has_new(), "半行没上屏");
        assert!(f.feed(b"a\n").has_new());
        assert!(f.feed(b"\n").has_new(), "空行也是新行");
    }

    #[test]
    fn wide_bit_query_past_the_last_cell_is_false() {
        // 位图 192 位：下标 192（及更远）越出位图，返回 false，不越界读。
        let mut f = Face::new(64, 4, 8).unwrap();
        f.feed(b"\xE5\x88\x86\n");
        let r = f.ring_row(0);
        assert!(r.is_wide_at(0) && !r.is_wide_at(1));
        assert!(!r.is_wide_at(191) && !r.is_wide_at(192) && !r.is_wide_at(usize::MAX));
    }

    #[test]
    fn wide_glyph_that_fills_a_whole_line_survives_the_fold() {
        // 两列屏：「a分」折成两行，宽字恰好占满一行——放得下，不丢。
        let mut f = Face::new(2, 4, 8).unwrap();
        f.feed(b"a\xE5\x88\x86\n");
        assert_eq!(f.ring_len(), 2);
        assert_eq!((f.ring_row(0).n(), f.ring_row(1).n()), (1, 2));
        assert!(f.ring_row(1).is_wide_at(0));
        assert_eq!((f.ring_row(0).attrs(), f.ring_row(1).attrs()), (0, attrs::CONT_FOLD));
    }
}
