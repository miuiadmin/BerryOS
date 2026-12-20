//! 非 ASCII 码点查表与格元解码。字形数据在 [`crate::cjk16`]（生成件，常量表
//! 直接下标取用，零分配）；本模块只放查表与解码的手写面。
//!
//! 格元编码（[`Line::cells`] 的一个字节配宽字位图的对应位）：
//!
//! - `0x20..=0x7E`：ASCII 可打印码点原值，一格，字形走 berry-confont。
//! - `0x80..=0xFF` 且宽位清：窄非 ASCII，表下标 = 低 7 位 →
//!   旧窄表或共享窄形的补充区，一格（下标总数至多 128）。
//! - `0x80..=0xFF` 且宽位置：宽非 ASCII 两字节对的首字节，表下标 =
//!   `((首 & 0x7F) << 8) | 次字节`，次字节占 `cells` 里紧随的那一格（它的宽位
//!   清；「左邻宽位置」即次字节格）→ 旧宽表或共享宽形的补充区，占两格；两格任一
//!   都能解出同一字形。
//! - `0x00`：空格元。
//!
//! 设计稿写的「码点低 8 位」对 CJK 有歧义（扫仓得几百上千个码点挤 256 个值），
//! 所以非 ASCII 段带表下标；ASCII 段仍是码点原值，调用方对 `cells[i] < 0x80`
//! 直接走 berry-confont 的共享位图表。
//!
//! 位序与 berry-fbcon 对偶：行自上而下，字节内 MSB = 最左列；宽形每行两字节
//! （`[0]` 列 0..=7、`[1]` 列 8..=15），基线窄形 row 13、宽形 row 14。

use crate::cjk16;
use crate::line::Line;

use berry_confont as confont;

/// 占位框码点 U+25A1（解码失败或无字形的码点画它，一格）。
pub const PLACEHOLDER_CP: u32 = 0x25A1;

/// 窄表下标上限（格元一字节只留 7 位给窄表下标；生成器执法）。
pub const NARROW_MAX: usize = 128;
/// 宽表下标上限（15 位）。
pub const WIDE_MAX: usize = 1 << 15;
/// 宽字位图覆盖的格数（`[u64; 3]` = 192 位）：位图之外的格解不了，[`cell_at`] 与
/// [`iter`] 到此为止。
const WIDE_BITS: usize = 64 * 3;

// 保留开机子集的全部旧下标及其边界空洞。窄表只有 7 位，只编入差集；
// 宽表有 15 位，高半区可直接引用共享表。行环仍为每格一个字节。
const NARROW_BASE: usize = cjk16::NARROW_CODES.len() + 1;
const WIDE_BASE: usize = WIDE_MAX / 2;
const _: () = {
    assert!(cjk16::WIDE_CODES.len() < WIDE_BASE);
    assert!(WIDE_BASE + confont::CJK_COUNT < WIDE_MAX);
};
const EXTRA: [u32; NARROW_MAX - NARROW_BASE - 1] = {
    let mut out = [u32::MAX; NARROW_MAX - NARROW_BASE - 1];
    let (mut i, mut j, mut n) = (0, 0, 0);
    while i < confont::NARROW_CODEPOINTS.len() {
        let cp = confont::NARROW_CODEPOINTS[i];
        while j < cjk16::NARROW_CODES.len() && cjk16::NARROW_CODES[j] < cp {
            j += 1;
        }
        if j == cjk16::NARROW_CODES.len() || cjk16::NARROW_CODES[j] != cp {
            assert!(n < out.len(), "bootlog narrow cell index overflow");
            out[n] = cp;
            n += 1;
        }
        i += 1;
    }
    out
};

fn narrow_cp(idx: u8) -> Option<u32> {
    let i = idx as usize;
    cjk16::NARROW_CODES.get(i).copied().or_else(|| {
        EXTRA.get(i.checked_sub(NARROW_BASE)?).copied().filter(|&cp| cp != u32::MAX)
    })
}

fn wide_cp(idx: u16) -> Option<u32> {
    let i = idx as usize;
    if i < WIDE_BASE {
        cjk16::WIDE_CODES.get(i).copied()
    } else {
        confont::WIDE_CODEPOINTS.get(i - WIDE_BASE).copied()
    }
}

/// 查表结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    /// 窄形（8×16），交给 [`narrow_bitmap`] 解码。
    Narrow(u8),
    /// 宽形（16×16），交给 [`wide_bitmap`] 解码。
    Wide(u16),
}

/// 一个格元的解码结果（给 blit）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CellGlyph {
    /// ASCII 可打印码点原值，字形走 berry-confont。
    Ascii(u8),
    /// 窄非 ASCII 位图（16 字节，每行一字节，MSB = 最左列）。
    Narrow(&'static [u8; 16]),
    /// 宽非 ASCII 位图（32 字节，每行两字节，MSB = 最左列）。
    Wide(&'static [u8; 32]),
}

/// 非 ASCII 码点查表（升序二分）；ASCII 与查不到的返回 `None`。
pub fn lookup(cp: u32) -> Option<Glyph> {
    if !(0x80..=0x10FFFF).contains(&cp) {
        return None;
    }
    if let Ok(i) = cjk16::NARROW_CODES.binary_search(&cp) {
        debug_assert!(i < NARROW_MAX);
        return Some(Glyph::Narrow(i as u8));
    }
    if let Ok(i) = cjk16::WIDE_CODES.binary_search(&cp) {
        debug_assert!(i < WIDE_MAX);
        return Some(Glyph::Wide(i as u16));
    }
    if let Ok(i) = EXTRA.binary_search(&cp) {
        return Some(Glyph::Narrow((NARROW_BASE + i) as u8));
    }
    confont::WIDE_CODEPOINTS.binary_search(&cp).ok().map(|i| Glyph::Wide((WIDE_BASE + i) as u16))
}

/// 码点占几格：ASCII 与窄形 1、宽形 2；查不到（将画占位框）1。
pub fn width_of(cp: u32) -> usize {
    match lookup(cp) {
        Some(Glyph::Wide(_)) => 2,
        _ => 1,
    }
}

/// 窄形位图。
#[inline]
pub fn narrow_bitmap(idx: u8) -> &'static [u8; 16] {
    let Some(cp) = narrow_cp(idx) else { return placeholder() };
    if cp == PLACEHOLDER_CP {
        return confont::placeholder();
    }
    // The log encodes a single cell here, even for symbols that only have
    // a wide shared glyph (•) or are absent from the shared font (⋄).
    confont::narrow(cp)
        .or_else(|| cjk16::NARROW_GLYPHS.get(idx as usize))
        .unwrap_or_else(placeholder)
}

const WIDE_PLACEHOLDER: [u8; 32] = [
    0x00, 0x00, 0x7E, 0x00, 0x42, 0x00, 0x42, 0x00, 0x42, 0x00, 0x42, 0x00,
    0x42, 0x00, 0x42, 0x00, 0x42, 0x00, 0x42, 0x00, 0x42, 0x00, 0x42, 0x00,
    0x42, 0x00, 0x7E, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// 宽形位图。共享表缺形时返回稳定的 16×16 占位框。
#[inline]
pub fn wide_bitmap(idx: u16) -> &'static [u8; 32] {
    wide_cp(idx).and_then(confont::wide).unwrap_or(&WIDE_PLACEHOLDER)
}

/// 占位框位图。
#[inline]
pub fn placeholder() -> &'static [u8; 16] {
    confont::placeholder()
}

/// 把一个码点写进行的末尾（调用方先按 [`width_of`] 确认放得下）：ASCII 原值、
/// 查到的非 ASCII 带表下标、其余写占位框。返回占格数。
pub(crate) fn put_cp(line: &mut Line, cp: u32) -> usize {
    match lookup(cp) {
        Some(Glyph::Narrow(i)) => {
            line.push_cell(0x80 | i);
            1
        }
        Some(Glyph::Wide(i)) => {
            line.push_wide(0x80 | (i >> 8) as u8, i as u8);
            2
        }
        None if (0x20..=0x7E).contains(&cp) => {
            line.push_cell(cp as u8);
            1
        }
        None => {
            line.push_cell(0x80 | cjk16::PLACEHOLDER_IDX as u8);
            1
        }
    }
}

/// 第 `i` 格的字形与占格数；传入宽字的两格之一都解出同一字形、占格 2。`i` 越过
/// `cells.len()` 或位图覆盖的 192 格返回 `None`。
///
/// 格元下标不属于旧表或共享补充区时，画占位框、占格不变，不 panic。
/// 本模块的 `put_cp` 只写有效下标，但 [`crate::Row`] 的字段是
/// 公开的，格元不只从它来（P0 巡检 URG-20261207-083605-21c1a9）。
pub fn cell_at(cells: &[u8], wide: &[u64; 3], i: usize) -> Option<(CellGlyph, usize)> {
    if i >= cells.len() || i >= WIDE_BITS {
        return None;
    }
    let bit = |k: usize| (wide[k >> 6] >> (k & 63)) & 1 != 0;
    if bit(i) {
        wide_at(cells, i)
    } else if i > 0 && bit(i - 1) {
        // 宽字的次字节格：左邻是首格。
        wide_at(cells, i - 1)
    } else if cells[i] >= 0x80 {
        Some((CellGlyph::Narrow(narrow_bitmap(cells[i] & 0x7F)), 1))
    } else {
        Some((CellGlyph::Ascii(cells[i]), 1))
    }
}

fn wide_index(cells: &[u8], start: usize) -> u16 {
    u16::from_be_bytes([cells[start] & 0x7F, cells.get(start + 1).copied().unwrap_or(0)])
}

fn wide_at(cells: &[u8], start: usize) -> Option<(CellGlyph, usize)> {
    let glyph = if let Some(bits) = wide_cp(wide_index(cells, start)).and_then(confont::wide) {
        CellGlyph::Wide(bits)
    } else {
        // 表外或共享表缺形：占位框仍占两格，保持行列算术。
        CellGlyph::Narrow(placeholder())
    };
    Some((glyph, 2))
}

/// 一行格元的逐字迭代：只在一个字形的起始格产出 `(列, 字形, 占格)`；空格元
/// （`0x00`）与宽字的第二格跳过。
pub fn iter<'a>(cells: &'a [u8], wide: &'a [u64; 3]) -> CellIter<'a> {
    CellIter { cells, wide, i: 0 }
}

/// [`iter`] 的迭代器。
pub struct CellIter<'a> {
    cells: &'a [u8],
    wide: &'a [u64; 3],
    i: usize,
}

impl<'a> CellIter<'a> {
    /// 同步交出原码点，以便按列宽选择原生大字形。非法格保留原回退位图与占格数。
    pub fn with_codepoints(self) -> impl Iterator<Item = (usize, CellGlyph, usize, Option<u32>)> + 'a {
        let cells = self.cells;
        self.map(move |(col, g, width)| {
            let cp = match g {
                CellGlyph::Ascii(ch) => Some(ch as u32),
                CellGlyph::Narrow(_) if width == 1 => narrow_cp(cells[col] & 0x7F),
                CellGlyph::Wide(_) => wide_cp(wide_index(cells, col)),
                CellGlyph::Narrow(_) => None,
            };
            (col, g, width, cp)
        })
    }
}

impl<'a> Iterator for CellIter<'a> {
    type Item = (usize, CellGlyph, usize);

    fn next(&mut self) -> Option<Self::Item> {
        // 位图之外的格（`cells` 比 192 格长时）不走：`bit(i)` 读的是 `wide[i / 64]`，
        // 第 192 格起越出位图数组——与 [`cell_at`] 的界一致。
        while self.i < self.cells.len() && self.i < WIDE_BITS {
            let i = self.i;
            let bit = |k: usize| (self.wide[k >> 6] >> (k & 63)) & 1 != 0;
            if !bit(i) && i > 0 && bit(i - 1) {
                self.i += 1; // 宽字的次字节格，不是起点
                continue;
            }
            match cell_at(self.cells, self.wide, i) {
                Some((g, w)) => {
                    self.i += w;
                    return Some((i, g, w));
                }
                None => return None,
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cps(s: &[u8]) -> alloc::vec::Vec<u32> {
        let mut out = [0u32; 256];
        let n = crate::utf8::decode(s, &mut out);
        out[..n].to_vec()
    }

    fn build(cp_list: &[u32], cols: usize) -> Line {
        let mut l = Line::blank();
        for &cp in cp_list {
            if l.n() as usize + width_of(cp) > cols {
                break;
            }
            put_cp(&mut l, cp);
        }
        l
    }

    /// 表自身：升序、互斥、下标范围、占位框在窄表。
    #[test]
    fn tables_are_sorted_disjoint_and_bounded() {
        assert!(cjk16::NARROW_CODES.len() <= NARROW_MAX, "窄表溢出 {}", cjk16::NARROW_CODES.len());
        assert!(cjk16::WIDE_CODES.len() <= WIDE_MAX);
        assert!(cjk16::NARROW_CODES.windows(2).all(|w| w[0] < w[1]));
        assert!(cjk16::WIDE_CODES.windows(2).all(|w| w[0] < w[1]));
        assert!(cjk16::NARROW_CODES.iter().all(|c| cjk16::WIDE_CODES.binary_search(c).is_err()));
        assert_eq!(cjk16::NARROW_CODES[cjk16::PLACEHOLDER_IDX], PLACEHOLDER_CP);
        assert_eq!(cjk16::NARROW_GLYPHS.len(), cjk16::NARROW_CODES.len());
        assert_eq!(cjk16::WIDE_GLYPHS.len(), cjk16::WIDE_CODES.len());
        assert!(placeholder().iter().any(|&b| b != 0));
        // 码点都是非 ASCII。
        assert!(cjk16::NARROW_CODES.iter().chain(cjk16::WIDE_CODES.iter()).all(|&c| c > 0x7F));
    }

    #[test]
    fn shared_codepoints_round_trip_without_expanding_the_ring() {
        assert_eq!(core::mem::size_of::<Line>(), crate::line::LINE_BYTES);
        for &cp in confont::NARROW_CODEPOINTS.iter().chain(confont::WIDE_CODEPOINTS) {
            let mut line = Line::blank();
            let width = put_cp(&mut line, cp);
            let mut decoded = iter(line.cells(), line.wide_bits()).with_codepoints();
            let (col, g, n, actual) = decoded.next().unwrap();
            assert_eq!((col, n, actual), (0, width, Some(cp)), "U+{cp:04X}");
            assert!(decoded.next().is_none());
            assert_eq!(width_of(cp), width);
            if let Ok(i) = cjk16::NARROW_CODES.binary_search(&cp) {
                assert_eq!(line.cells(), &[0x80 | i as u8]);
            } else if let Some(bits) = confont::wide(cp) {
                assert_eq!((g, n), (CellGlyph::Wide(bits), 2));
                assert_eq!(cell_at(line.cells(), line.wide_bits(), 1), Some((g, n)));
            } else {
                assert_eq!((g, n), (CellGlyph::Narrow(confont::narrow(cp).unwrap()), 1));
            }
        }
        assert_eq!(lookup(u32::MAX), None);
        assert_eq!(narrow_bitmap(0x7f), placeholder());
        assert_eq!(iter(&[0xff, 0xff], &[1, 0, 0]).with_codepoints().next(),
                   Some((0, CellGlyph::Narrow(placeholder()), 2, None)));
    }

    #[test]
    fn decoded_narrow_cells_use_the_same_bitmap_as_direct_lookup() {
        for (i, &cp) in cjk16::NARROW_CODES.iter().enumerate() {
            let cells = [0x80 | i as u8];
            let Some((CellGlyph::Narrow(bits), 1)) = cell_at(&cells, &[0; 3], 0) else {
                panic!("expected narrow U+{cp:04X}");
            };
            assert_eq!(bits, narrow_bitmap(i as u8), "U+{cp:04X}");
            let Some((0, CellGlyph::Narrow(rendered), 1)) = iter(&cells, &[0; 3]).next() else {
                panic!("missing U+{cp:04X}");
            };
            assert_eq!(rendered, bits);
        }
    }

    #[test]
    fn bootlog_symbols_keep_their_single_cell_ink() {
        for cp in [0x2022, 0x22C4] {
            let Some(Glyph::Narrow(i)) = lookup(cp) else { panic!("U+{cp:04X}") };
            assert_eq!(width_of(cp), 1);
            let glyph = narrow_bitmap(i);
            assert_ne!(glyph, placeholder(), "U+{cp:04X} rendered as a placeholder");
            assert!(glyph.iter().any(|&row| row != 0));
        }
    }

    #[test]
    fn generated_subset_is_byte_identical_to_shared_confont() {
        for (i, &cp) in cjk16::NARROW_CODES.iter().enumerate() {
            if cp == PLACEHOLDER_CP {
                assert_eq!(narrow_bitmap(i as u8), confont::placeholder(), "占位框 U+{cp:04X}");
            } else if let Some(g) = confont::narrow(cp) {
                assert_eq!(Some(g), Some(narrow_bitmap(i as u8)), "窄形 U+{cp:04X}");
            } else {
                assert_eq!(narrow_bitmap(i as u8), &cjk16::NARROW_GLYPHS[i], "窄形回退 U+{cp:04X}");
            }
        }
        for (i, &cp) in cjk16::WIDE_CODES.iter().enumerate() {
            if let Some(g) = confont::wide(cp) {
                assert_eq!(Some(g), Some(wide_bitmap(i as u16)), "宽形 U+{cp:04X}");
            } else {
                assert_eq!(wide_bitmap(i as u16), &WIDE_PLACEHOLDER, "缺字占位 U+{cp:04X}");
            }
        }
        assert_eq!(placeholder(), confont::placeholder());
    }

    /// 查表：汉字判宽、ASCII 不查、未知码点 None、占位框在表。
    #[test]
    fn lookup_widths() {
        // U+5206（分）在开机窗，必在表且宽。
        assert_eq!(lookup(0x5206), Some(Glyph::Wide(cjk16::WIDE_CODES.binary_search(&0x5206).unwrap() as u16)));
        assert_eq!(width_of(0x5206), 2);
        assert_eq!(lookup(b'A' as u32), None);
        assert_eq!(lookup(0x10FFFF), None);
        assert!(lookup(PLACEHOLDER_CP).is_some());
        // U+2192（→）在思源黑体里全宽：占两格。
        assert_eq!(width_of(0x2192), 2);
    }

    /// 格元写入与解码对偶：ASCII 原值、宽字两格、未知码点占位框。
    #[test]
    fn put_then_decode_roundtrip() {
        let l = build(&cps(b"ok \xE5\x88\x86\xE2\x86\x92\xF0\x9F\x98\x80"), 64);
        // o k 空格 = 3 格，分 = 2 格，→ = 2 格，U+1F600 查不到 = 占位框 1 格。
        assert_eq!(l.n(), 8);
        let got: alloc::vec::Vec<_> = iter(l.cells(), l.wide_bits()).collect();
        assert_eq!(got.len(), 6);
        assert_eq!(got[0], (0, CellGlyph::Ascii(b'o'), 1));
        assert_eq!(got[2], (2, CellGlyph::Ascii(b' '), 1));
        let fen = lookup(0x5206).unwrap();
        let Glyph::Wide(fi) = fen else { panic!() };
        assert_eq!(got[3], (3, CellGlyph::Wide(wide_bitmap(fi)), 2));
        let Glyph::Wide(ai) = lookup(0x2192).unwrap() else { panic!() };
        assert_eq!(got[4], (5, CellGlyph::Wide(wide_bitmap(ai)), 2));
        assert_eq!(got[5], (7, CellGlyph::Narrow(placeholder()), 1));
        // 宽字的两格都解出同一字形（次字节格靠左邻宽位识别）。
        assert_eq!(cell_at(l.cells(), l.wide_bits(), 4).unwrap().0, CellGlyph::Wide(wide_bitmap(fi)));
        assert!(l.is_wide(3) && !l.is_wide(4) && l.is_wide(5) && !l.is_wide(6) && !l.is_wide(7), "宽位只置首格");
        // 相邻两个宽字（分、→）各归各：首格 3 与 5。
        assert_eq!(cell_at(l.cells(), l.wide_bits(), 6).unwrap().0, CellGlyph::Wide(wide_bitmap(ai)));
        // 编码形态：首字节 0x80 | 高 7 位，次字节原值。
        assert_eq!(l.cells()[3], 0x80 | (fi >> 8) as u8);
        assert_eq!(l.cells()[4], fi as u8);
        assert_eq!(l.cells()[7], 0x80 | cjk16::PLACEHOLDER_IDX as u8);
        assert!(cell_at(l.cells(), l.wide_bits(), 8).is_none());
    }

    /// 位图几何：窄形 16 字节、宽形 32 字节；占位框是空心框。
    #[test]
    fn bitmap_geometry() {
        assert_eq!(narrow_bitmap(0).len(), 16);
        assert_eq!(wide_bitmap(0).len(), 32);
        let p = placeholder();
        assert_eq!(&p[..16], &[0x00, 0x00, 0x7E, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x7E, 0x00, 0x00]);
    }

    // ---- P0 巡检（URG-20261207-083605-21c1a9）：格元解码对表外下标与位图边界 ----
    //
    // 期望值手算：表内下标（小于表长）照取，表长起的下标是洞、画占位框；位图 192 位。
    // `Row` 字段公开，格元字节不只来自 `put_cp`。字模表会随生成器重产（合并火车在合并
    // 树上重钉过一次：窄表 21 → 23 形），所以洞的下标按表长取，不写死。

    #[test]
    fn cell_at_table_holes_draw_placeholder() {
        let narrow = cjk16::NARROW_GLYPHS.len();
        let wide = cjk16::WIDE_GLYPHS.len();
        // 夹具前提：两张表都装得进各自的编码，表内末位不是占位框。
        assert!(narrow >= 2 && narrow < NARROW_MAX, "窄表 {narrow} 形");
        assert!(wide >= 2 && wide <= 0x7F00, "宽表 {wide} 形");
        assert_ne!(cjk16::PLACEHOLDER_IDX, narrow - 1, "夹具：表内末位不是占位框");
        let none = [0u64; 3];
        // 窄下标（7 位）：表内末位照取；表长那一位与最大下标（127）画占位框。
        let last = &cjk16::NARROW_GLYPHS[narrow - 1];
        assert_ne!(last, placeholder(), "夹具：表内末位不是占位框");
        assert_eq!(cell_at(&[0x80 | (narrow - 1) as u8], &none, 0), Some((CellGlyph::Narrow(last), 1)));
        assert_eq!(cell_at(&[0x80 | narrow as u8], &none, 0), Some((CellGlyph::Narrow(placeholder()), 1)));
        assert_eq!(cell_at(&[0xFF], &none, 0), Some((CellGlyph::Narrow(placeholder()), 1)));
        // 宽下标（15 位）= 首字节低 7 位拼次字节：表内末位取得到，表长起是洞。
        let mut first = [0u64; 3];
        first[0] = 1; // 第 0 格是宽字首格
        let (hi, lo) = (((wide - 1) >> 8) as u8, (wide - 1) as u8);
        let (hi_hole, lo_hole) = ((wide >> 8) as u8, wide as u8);
        let ok = &cjk16::WIDE_GLYPHS[wide - 1];
        assert_eq!(cell_at(&[0x80 | hi, lo], &first, 0), Some((CellGlyph::Wide(ok), 2)));
        // 次字节格解出同一字形、占格 2。
        assert_eq!(cell_at(&[0x80 | hi, lo, 0], &first, 1), Some((CellGlyph::Wide(ok), 2)));
        // 表外：占位框仍占两格（位图说这两格是一个字）。
        assert_eq!(cell_at(&[0x80 | hi_hole, lo_hole], &first, 0), Some((CellGlyph::Narrow(placeholder()), 2)));
        assert_eq!(cell_at(&[0x80 | hi_hole, lo_hole], &first, 1), Some((CellGlyph::Narrow(placeholder()), 2)));
        // 首字节低 7 位全 1 拼次字节 = 0x7FFF：表外（宽表不超过 0x7F00 形，上面已断）。
        assert_eq!(cell_at(&[0xFF, 0xFF], &first, 0), Some((CellGlyph::Narrow(placeholder()), 2)));
        // 末格（191）是宽字首格而没有次字节格：次字节按 0 拼。首字节取 0x7F 得 0x7F00，表外。
        let mut edge = [0u64; 3];
        edge[2] = 1 << 63;
        let mut cells = [0u8; 192];
        cells[191] = 0xFF;
        assert_eq!(cell_at(&cells, &edge, 191), Some((CellGlyph::Narrow(placeholder()), 2)));
    }

    #[test]
    fn iter_stops_at_the_wide_bitmap_edge() {
        // 格元比位图长（200 格）：只走位图覆盖的 192 格，第 193 格起不产出、不炸。
        let cells = [b'a'; 200];
        let wide = [0u64; 3];
        let got: alloc::vec::Vec<_> = iter(&cells, &wide).collect();
        assert_eq!(got.len(), 192);
        assert_eq!((got[0].0, got[191].0), (0, 191));
        assert_eq!(cell_at(&cells, &wide, 192), None);
        // 恰 192 格全走完；191 格照常。
        assert_eq!(iter(&cells[..192], &wide).count(), 192);
        assert_eq!(iter(&cells[..191], &wide).count(), 191);
        // 跨过第 191 / 192 格界的宽字：第 191 格是首格，照常产出一次。
        let mut edge = [0u64; 3];
        edge[2] = 1 << 63;
        let got: alloc::vec::Vec<_> = iter(&cells, &edge).collect();
        assert_eq!(got.len(), 192);
        assert_eq!((got[191].0, got[191].2), (191, 2));
    }

    #[test]
    fn arbitrary_cells_only_yield_or_none() {
        // 字节汤：格元 0..=200 长、字节全随机，位图按 `push_wide` 同律铺（首格置位、
        // 次格清——`Row` 里只会出现这一种形）。位图覆盖的每一格 `cell_at` 都解得出，
        // 占格按位图走（本格或左邻是首格 → 2，否则 1）；位图之外的格一律 None。
        // `iter` 产出格的列等于此前占格累加，走完恰覆盖位图内的格（末格是首格时多带
        // 它的次字节格）。
        struct Soup(u64);
        impl Soup {
            fn next(&mut self) -> u64 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                self.0 >> 33
            }
        }
        let mut soup = Soup(0x2026_1208_be55_a012);
        let (mut yielded, mut holes, mut over) = (0usize, 0usize, 0usize);
        for _ in 0..20_000 {
            let n = (soup.next() % 201) as usize;
            let mut cells = alloc::vec![0u8; n];
            let mut wide = [0u64; 3];
            let mut k = 0usize;
            while k < n {
                cells[k] = (soup.next() & 0xFF) as u8;
                if k + 1 < n && soup.next() & 3 == 0 {
                    cells[k + 1] = (soup.next() & 0xFF) as u8;
                    if k < WIDE_BITS {
                        wide[k >> 6] |= 1 << (k & 63);
                    }
                    k += 2;
                } else {
                    k += 1;
                }
            }
            let bit = |k: usize| (wide[k >> 6] >> (k & 63)) & 1 != 0;
            for i in 0..201usize {
                let got = cell_at(&cells, &wide, i);
                if i < n && i < WIDE_BITS {
                    let (g, w) = got.unwrap();
                    assert_eq!(w, if bit(i) || (i > 0 && bit(i - 1)) { 2 } else { 1 }, "i={i} n={n}");
                    holes += matches!(g, CellGlyph::Narrow(b) if b == placeholder()) as usize;
                } else {
                    assert!(got.is_none(), "i={i} n={n} 越界应 None");
                }
            }
            let ys: alloc::vec::Vec<_> = iter(&cells, &wide).collect();
            let expect = if n < WIDE_BITS {
                n
            } else if bit(WIDE_BITS - 1) {
                WIDE_BITS + 1
            } else {
                WIDE_BITS
            };
            let mut col = 0usize;
            for (c, _, w) in ys {
                assert_eq!(c, col, "列与占格累加对不上：cells={cells:?} wide={wide:?}");
                col += w;
            }
            assert_eq!(col, expect, "走完应恰覆盖位图内的格：n={n} wide={wide:?}");
            over += (n > WIDE_BITS) as usize;
            yielded += col;
        }
        assert!(holes >= 100 && over >= 100 && yielded >= 100_000, "三支都得走到：洞 {holes}、超长 {over}、格 {yielded}");
    }

    /// 格元 0x80 是窄表第 0 形（非 ASCII）：解出窄形位图，不当成 ASCII
    ///（对拍存活分诊补钉：`>= 0x80` 的下界此前没钉）。
    #[test]
    fn cell_zero_of_the_narrow_table_decodes_as_narrow() {
        let zero = cjk16::NARROW_CODES[0];
        let mut l = Line::blank();
        assert_eq!(put_cp(&mut l, zero), 1);
        assert_eq!(l.cells(), &[0x80]);
        assert_eq!(cell_at(l.cells(), l.wide_bits(), 0), Some((CellGlyph::Narrow(narrow_bitmap(0)), 1)));
        let got: alloc::vec::Vec<_> = iter(l.cells(), l.wide_bits()).collect();
        assert_eq!(got, [(0, CellGlyph::Narrow(narrow_bitmap(0)), 1)]);
        // 对照：0x7F 仍是 ASCII 原值。
        assert_eq!(cell_at(&[0x7F], &[0; 3], 0), Some((CellGlyph::Ascii(0x7F), 1)));
    }
}
