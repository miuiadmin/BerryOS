//! 排面：UTF-8 文本的断行、定位与省略（中文避头尾加拉丁词不断裂）。
//!
//! 断行是贪心的一遍：逐字累计推进量，记下最近一处合法断点，超宽就在最近的
//! 合法断点折行。合法断点由两邻字的类别定（[`may_break`]）——取的是中文排版
//! 需求（行首不能是句读与后括号、行尾不能是前括号，汉字之间可断）加拉丁
//! 排版的主干规则（空格之后可断、词与数字内部不断、标点之前不断、前括号
//! 之后不断）。换行符强制折行；行尾的空格不占位；一行里没有任何合法断点
//! 的内容整段留在本行（宁可超宽，不把词拆开）。
//!
//! 坐标与推进量都是 26.6 定点，字形的横向位置保留小数（落笔时由字形缓存
//! 按子像素相位取蒙版）。字形来源只经 [`FontSource`] 一个口递进来——排面
//! 不知道字库文件长什么样。

use alloc::vec::Vec;

/// 字形来源：码点到字形的映射、推进量、可选的字距调整与字体度量。
pub trait FontSource {
    /// 字号（26.6 定点，一个 em 的像素数）。
    fn em(&self) -> i32;
    /// 码点 → 字形号。缺字形返 `None`（排面按缺字符占一格，不丢字）。
    fn glyph(&self, cp: char) -> Option<u32>;
    /// 字形推进量（26.6 定点，已按字号缩放）；字形号是 [`MISSING_GLYPH`] 时
    /// 返回缺字符的推进量。
    fn advance(&self, gid: u32) -> i32;
    /// 相邻两字形的字距调整量（26.6；不做整形返 0）。
    fn kern(&self, _prev: u32, _next: u32) -> i32 {
        0
    }
    /// 字体的上升部与下降部（26.6；下降部为正数）。
    fn metrics(&self) -> FontMetrics;
}

/// 字体度量（26.6 定点）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontMetrics {
    pub ascent: i32,
    pub descent: i32,
}

/// 排面样式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextStyle {
    /// 行高倍数乘 256；0 表示取字体度量（上升部加下降部）。
    pub line_height_q8: u32,
    /// 中西文之间的额外间距，单位是 1/256 em；汉字与字母、数字直接相邻
    /// （中间没有空格或标点）时插在两字之间。256 = 一个 em，32 = 1/8 em，0 = 不插。
    pub cjk_latin_gap_q8: u32,
    /// 字距调整量（26.6，加在每个字形的推进量上；行尾也算在行宽里）。
    pub letter_spacing: i32,
    /// 最多行数；0 表示不限。
    pub max_lines: u32,
    /// 行数超限且还有文字时，末行以省略号收尾（否则直接截掉）。
    pub ellipsis: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle { line_height_q8: 0, cjk_latin_gap_q8: 32, letter_spacing: 0, max_lines: 0, ellipsis: false }
    }
}

/// 缺字符的字形号占位（字库里查不到码点时用）。
pub const MISSING_GLYPH: u32 = u32::MAX;
/// 省略号码点。
pub const ELLIPSIS: char = '…';

/// 落位的字形：字形号、所属字节下标与横向位置（26.6，相对行首）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacedGlyph {
    pub gid: u32,
    pub cluster: u32,
    pub x: i32,
}

/// 一行。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// 行内可见内容（不含行尾空格）。
    pub glyphs: Vec<PlacedGlyph>,
    /// 可见内容的宽度（26.6）。
    pub width: i32,
    /// 基线的纵向位置（26.6，相对排面顶端）。
    pub baseline: i32,
    /// 这一行的文字在原文里的字节范围（含行尾空格，不含换行符）。
    pub range: core::ops::Range<u32>,
    /// 本行首条目在条目表里的下标（末行重排时用，排面之外不读）。
    start_item: usize,
}

/// 排面结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub lines: Vec<Line>,
    /// 各行可见宽度的最大值（26.6）。
    pub width: i32,
    /// 总高（26.6，行数乘行高）。
    pub height: i32,
    /// 文字有没有被截掉（行数超限）。
    pub truncated: bool,
}

/// 断行类别。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    /// 换行符：强制折行。
    Break,
    /// 空格与制表符。
    Space,
    /// 前括号、前引号。
    Open,
    /// 后括号、句读、后引号。
    Close,
    /// 拉丁的逗号、句点、冒号、分号。
    Inter,
    /// 连字符与斜杠。
    Hyphen,
    /// 数字。
    Num,
    /// 汉字、假名、谚文与表意符号。
    Ideo,
    /// 不换行空格一类。
    Glue,
    /// 组合符号：与前一字不拆开（零宽连接符、变体选择符、组合用重音符）。
    Combining,
    /// 其余字母与符号。
    Alpha,
}

/// 表意文字与假名、谚文、全角形区的码点（全角句读与括号另归句读与括号类）。
fn is_ideo(c: char) -> bool {
    matches!(c as u32,
        0x1100..=0x11FF
        | 0x2E80..=0x2EFF
        | 0x3005
        | 0x3007
        | 0x3040..=0x30FF
        | 0x3130..=0x318F
        | 0x31A0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFF66..=0xFF9F
        | 0x16FE0..=0x16FFF
        | 0x1F000..=0x1FAFF
        | 0x20000..=0x3FFFD)
}

fn class_of(c: char) -> Class {
    match c {
        '\n' => return Class::Break,
        ' ' | '\t' | '\u{3000}' => return Class::Space,
        '\u{00A0}' | '\u{2007}' | '\u{202F}' | '\u{FEFF}' => return Class::Glue,
        '\u{0300}'..='\u{036F}'
        | '\u{200C}'
        | '\u{200D}'
        | '\u{FE00}'..='\u{FE0F}'
        | '\u{E0100}'..='\u{E01EF}' => return Class::Combining,
        _ => {}
    }
    match c {
        '(' | '[' | '{' | '<'
        | '\u{FF08}'
        | '\u{FF3B}'
        | '\u{FF5B}'
        | '\u{3008}'
        | '\u{300A}'
        | '\u{300C}'
        | '\u{300E}'
        | '\u{3010}'
        | '\u{3014}'
        | '\u{2018}'
        | '\u{201C}' => Class::Open,
        ')' | ']' | '}' | '>'
        | '!'
        | '?'
        | '\u{FF01}'
        | '\u{FF09}'
        | '\u{FF0C}'
        | '\u{FF1A}'
        | '\u{FF1B}'
        | '\u{FF1F}'
        | '\u{FF0E}'
        | '\u{3009}'
        | '\u{300B}'
        | '\u{300D}'
        | '\u{300F}'
        | '\u{3011}'
        | '\u{3015}'
        | '\u{3001}'
        | '\u{3002}'
        | '\u{2019}'
        | '\u{201D}'
        | '\u{2026}' => Class::Close,
        ',' | '.' | ':' | ';' | '\u{FF64}' => Class::Inter,
        '-' | '/' | '\u{2010}' | '\u{2012}'..='\u{2014}' => Class::Hyphen,
        '0'..='9' | '\u{FF10}'..='\u{FF19}' | '%' | '+' => Class::Num,
        _ if is_ideo(c) => Class::Ideo,
        _ => Class::Alpha,
    }
}

/// 两邻字之间能不能断（`a` 在前、`b` 在后，两字都不是空格）。空格后的断点
/// 另见 [`break_after_space`]。
fn may_break(a: Class, b: Class) -> bool {
    use Class::*;
    if b == Break {
        return true; // 换行符之前必断
    }
    if b == Combining || a == Glue || b == Glue {
        return false; // 组合符号跟前一字；不换行胶水两侧不断
    }
    if a == Open {
        return false; // 行尾不能是前括号、前引号
    }
    if matches!(b, Close | Inter) {
        return false; // 行首不能是句读与后括号
    }
    if b == Hyphen {
        return false; // 连字符之前不断
    }
    if a == Ideo || b == Ideo {
        return true; // 汉字与任何字之间可断
    }
    match (a, b) {
        (Hyphen, Num) => false,
        (Hyphen, _) => true,
        (Num, Num) | (Num, Alpha) | (Alpha, Num) | (Alpha, Alpha) => false,
        (Inter, Num) | (Inter, Alpha) => false,
        _ => true,
    }
}

/// 空格后面能不能断：下一字是句读、后括号或组合符号时不断（「foo .」不拆开）。
fn break_after_space(b: Class) -> bool {
    !matches!(b, Class::Close | Class::Inter | Class::Combining | Class::Glue)
}

/// 逐字的排面条目。
#[derive(Debug, Clone, Copy)]
struct Item {
    /// 字节下标与字节长。
    start: u32,
    len: u8,
    class: Class,
    /// 半角浊点/半浊点有自己的推进量，只禁止在它和前一个半角假名之间折行。
    kana_suffix: bool,
    gid: u32,
    /// 推进量（26.6，已含其后的中西文间距与字距调整）。
    adv: i32,
    /// 与前一字形的字距调整量（26.6）。
    kern: i32,
}

/// 排一段文字。`max_width` 是行宽上限（26.6）。
pub fn layout(text: &str, font: &dyn FontSource, max_width: i32, style: &TextStyle) -> Layout {
    let mut items = Vec::<Item>::with_capacity(text.len());
    let mut prev: Option<(u32, bool, bool)> = None; // (字形号, 是拉丁, 是汉字)
    for (start, ch) in text.char_indices() {
        if ch == '\r' {
            continue; // 回车不排（换行符自己折行）
        }
        let class = class_of(ch);
        let gid = font.glyph(ch).unwrap_or(MISSING_GLYPH);
        let mut adv = if class == Class::Combining { 0 } else { font.advance(gid) };
        let kern = match prev {
            Some((p, _, _)) if p != MISSING_GLYPH && gid != MISSING_GLYPH => font.kern(p, gid),
            _ => 0,
        };
        // 中西文间距：汉字与字母、数字直接相邻时插进推进量。
        let latin = matches!(class, Class::Alpha | Class::Num | Class::Hyphen);
        let ideo = class == Class::Ideo;
        if let Some((_, pl, pi)) = prev {
            if (pi && latin) || (pl && ideo) {
                // 间距落在两字之间：加进前一字的推进量。
                let gap = ((font.em() as i64 * i64::from(style.cjk_latin_gap_q8)) / 256) as i32;
                if let Some(last) = items.last_mut() {
                    last.adv += gap;
                }
            }
        }
        adv += style.letter_spacing;
        let rendered = class != Class::Break;
        if rendered {
            prev = Some((gid, latin, ideo));
        }
        let kana_suffix = matches!(ch, '\u{FF9E}' | '\u{FF9F}')
            && matches!(text[..start].chars().next_back(), Some('\u{FF66}'..='\u{FF9D}'));
        items.push(Item { start: start as u32, len: ch.len_utf8() as u8, class, kana_suffix, gid, adv, kern });
    }
    layout_items(&items, font, max_width, style)
}

/// 贪心断行本体：行高、行数上限与末行省略号都在这里收口。
fn layout_items(items: &[Item], font: &dyn FontSource, max_width: i32, style: &TextStyle) -> Layout {
    let m = font.metrics();
    let natural = m.ascent + m.descent;
    let line_h = if style.line_height_q8 == 0 {
        natural
    } else {
        ((natural as i64 * i64::from(style.line_height_q8)) / 256).max(1) as i32
    };
    if items.is_empty() {
        return Layout { lines: Vec::new(), width: 0, height: 0, truncated: false };
    }
    let text_end = items[items.len() - 1].start + u32::from(items[items.len() - 1].len);
    let limit = if style.max_lines == 0 { usize::MAX } else { style.max_lines as usize };
    let (mut lines, next, by_limit) = lay_lines(items, 0, max_width, limit, line_h, &m, text_end);
    let mut truncated = false;
    if by_limit && next < items.len() {
        truncated = true;
        if style.ellipsis {
            // 末行重排：给省略号让出宽度，再把省略号接在末行可见内容之后。
            let ell_gid = font.glyph(ELLIPSIS).unwrap_or(MISSING_GLYPH);
            let ell_adv = font.advance(ell_gid);
            let last_start = lines.last().map_or(0, |l| l.start_item);
            lines.pop();
            let (mut tail, _, _) =
                lay_lines(items, last_start, (max_width - ell_adv).max(0), 1, line_h, &m, text_end);
            let mut last = if let Some(first) = tail.first_mut() {
                core::mem::replace(first, Line::empty(0, 0..text_end))
            } else {
                Line::empty(last_start, 0..text_end)
            };
            let ex = last.width.max(0);
            last.baseline = baseline_of(lines.len(), line_h, &m);
            last.glyphs.push(PlacedGlyph { gid: ell_gid, cluster: text_end, x: ex });
            last.width = ex + ell_adv;
            last.range.end = text_end;
            lines.push(last);
        }
    }
    let width = lines.iter().map(|l| l.width).max().unwrap_or(0);
    let height = (lines.len() as i32).saturating_mul(line_h);
    Layout { lines, width, height, truncated }
}

/// 从 `from` 起逐行排：排完、排满 `line_limit` 行或排到强制折行处收口。返回
/// （各行，下一行的起点条目，是不是因为行数到顶才停）。
fn lay_lines(
    items: &[Item],
    from: usize,
    width_limit: i32,
    line_limit: usize,
    line_h: i32,
    m: &FontMetrics,
    text_end: u32,
) -> (Vec<Line>, usize, bool) {
    let mut lines: Vec<Line> = Vec::new();
    let mut start = from; // 当前行首条目
    let mut x = 0i32; // 当前行累计宽（含空格）
    let mut visible = (from, 0i32); // 当前行可见内容：末条目下标与宽度
    let mut opportunity: Option<(usize, usize, i32)> = None; // 最近的合法断点：下一行起点、可见末、可见宽
    let mut prev: Option<Class> = None;
    let mut k = from;
    while k < items.len() {
        let it = &items[k];
        if it.class == Class::Break {
            lines.push(make_line(items, start, visible.0, visible.1, lines.len(), line_h, m, it.start));
            k += 1;
            if lines.len() >= line_limit {
                return (lines, k, k < items.len());
            }
            start = k;
            x = 0;
            visible = (k, 0);
            opportunity = None;
            prev = None;
            continue;
        }
        // 与前一字之间的断点：只在下一字不是空格时登记（空格自己不起新行）。
        if it.class != Class::Space && !it.kana_suffix && visible.0 > start {
            if let Some(p) = prev {
                let ok = if p == Class::Space { break_after_space(it.class) } else { may_break(p, it.class) };
                if ok {
                    opportunity = Some((k, visible.0, visible.1));
                }
            }
        }
        if it.class == Class::Space {
            x = x.saturating_add(it.adv); // 空格挂进行尾；折行时随可见末一起丢掉
            prev = Some(Class::Space);
            k += 1;
            continue;
        }
        let kern = if prev.is_some() { it.kern } else { 0 };
        if x.saturating_add(kern).saturating_add(it.adv) > width_limit && visible.0 > start {
            if let Some((b, ve, vw)) = opportunity {
                lines.push(make_line(items, start, ve, vw, lines.len(), line_h, m, items[b].start));
                if lines.len() >= line_limit {
                    return (lines, b, b < items.len());
                }
                start = b; // 从断点重排：位置按新行重算
                x = 0;
                visible = (b, 0);
                opportunity = None;
                prev = None;
                k = b;
                continue;
            }
            // 没有合法断点：这段不可断的内容整段留在本行（超宽也留着）。
        }
        x = x.saturating_add(kern).saturating_add(it.adv);
        visible = (k + 1, x);
        prev = Some(it.class);
        k += 1;
    }
    if visible.0 > start || lines.is_empty() {
        let range_end = if visible.0 < items.len() { items[visible.0].start } else { text_end };
        lines.push(make_line(items, start, visible.0, visible.1, lines.len(), line_h, m, range_end));
    }
    (lines, items.len(), false)
}

/// 由条目区间成行：字形位置按行内累计推进量算，行首字形不吃跨行的字距调整。
#[allow(clippy::too_many_arguments)]
fn make_line(
    items: &[Item],
    start: usize,
    end: usize,
    width: i32,
    index: usize,
    line_h: i32,
    m: &FontMetrics,
    range_end: u32,
) -> Line {
    let mut glyphs = Vec::with_capacity(end.saturating_sub(start));
    let mut x = 0i32;
    for (i, it) in items[start..end].iter().enumerate() {
        if i > 0 {
            x = x.saturating_add(it.kern);
        }
        glyphs.push(PlacedGlyph { gid: it.gid, cluster: it.start, x });
        x = x.saturating_add(it.adv);
    }
    let range = items[start].start..range_end;
    let mut line = Line::empty(start, range);
    line.glyphs = glyphs;
    line.width = width;
    line.baseline = baseline_of(index, line_h, m);
    line
}

/// 第 `index` 行的基线位置：行高超出字体度量时上下居中。
fn baseline_of(index: usize, line_h: i32, m: &FontMetrics) -> i32 {
    // 行数乘行高可以越过 i32（几百万行，或大字号下的几千行）：用宽位算、夹回 i32。
    (i64::from(index.min(i32::MAX as usize) as i32) * i64::from(line_h)
        + i64::from((line_h - (m.ascent + m.descent)) / 2)
        + i64::from(m.ascent))
        .clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

impl Line {
    /// 空行骨架（基线与宽度由调用方补）。
    fn empty(start_item: usize, range: core::ops::Range<u32>) -> Line {
        Line { glyphs: Vec::new(), width: 0, baseline: 0, range, start_item }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试字体：每字等宽推进、可选的字距调整（两个字母之间）；字号 16 像素。
    struct Mock {
        adv: i32,
        kern: i32,
    }

    impl Mock {
        fn new(adv_px: i32, kern: i32) -> Mock {
            Mock { adv: adv_px * PX, kern }
        }
    }

    impl FontSource for Mock {
        fn em(&self) -> i32 {
            16 * PX
        }
        fn glyph(&self, cp: char) -> Option<u32> {
            (cp != '\u{FFFD}').then_some(cp as u32)
        }
        fn advance(&self, _gid: u32) -> i32 {
            self.adv
        }
        fn kern(&self, a: u32, b: u32) -> i32 {
            let (a, b) = (char::from_u32(a).unwrap_or(' '), char::from_u32(b).unwrap_or(' '));
            if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() {
                self.kern
            } else {
                0
            }
        }
        fn metrics(&self) -> FontMetrics {
            FontMetrics { ascent: 14 * PX, descent: 4 * PX }
        }
    }

    use crate::outline::PX;

    fn px(n: i32) -> i32 {
        n * PX
    }

    /// 每行的可见文字（去掉行尾空格）。
    fn texts<'a>(text: &'a str, l: &Layout) -> Vec<&'a str> {
        l.lines
            .iter()
            .map(|ln| text[ln.range.start as usize..ln.range.end as usize].trim_end_matches([' ', '\u{3000}']))
            .collect()
    }

    // —— 拉丁在空格处折行，词不拆 ——
    #[test]
    fn latin_wraps_at_spaces() {
        let f = Mock::new(10, 0);
        let l = layout("alpha beta gamma delta", &f, px(110), &TextStyle::default());
        assert_eq!(texts("alpha beta gamma delta", &l), ["alpha beta", "gamma delta"]);
        assert_eq!(l.width, px(110));
        assert!(!l.truncated);
    }

    // —— 汉字之间可断；句读不起行首，前括号不收行尾 ——
    #[test]
    fn cjk_breaks_between_characters_and_respects_punctuation() {
        let f = Mock::new(10, 0);
        let s = "你好，世界。再见";
        let l = layout(s, &f, px(30), &TextStyle::default());
        assert_eq!(texts(s, &l), ["你好，", "世界。", "再见"]);
        let l = layout(s, &f, px(20), &TextStyle::default());
        assert_eq!(texts(s, &l), ["你", "好，", "世", "界。", "再见"], "行首永不是句读");
        let s = "他说：「你好」然后走了";
        let l = layout(s, &f, px(40), &TextStyle::default());
        assert_eq!(texts(s, &l), ["他说：", "「你好」", "然后走了"], "行尾永不是前括号");
    }

    // —— 中西文间距落在汉字与字母之间；汉字与字母之间可断 ——
    #[test]
    fn mixed_cjk_latin_gap_sits_between_them() {
        let f = Mock::new(10, 0);
        let l = layout("中English文", &f, px(200), &TextStyle::default());
        assert_eq!(l.lines.len(), 1);
        let xs: Vec<i32> = l.lines[0].glyphs.iter().map(|g| g.x).collect();
        // 中 之后多 2 像素（16 像素字号的 1/8 em），h 之后也多 2 像素。
        assert_eq!(xs, [0, px(12), px(22), px(32), px(42), px(52), px(62), px(72), px(84)]);
        assert_eq!(l.width, px(94));
        let l = layout("中English文", &f, px(200), &TextStyle { cjk_latin_gap_q8: 0, ..TextStyle::default() });
        let xs: Vec<i32> = l.lines[0].glyphs.iter().map(|g| g.x).collect();
        assert_eq!(xs, [0, px(10), px(20), px(30), px(40), px(50), px(60), px(70), px(80)]);
        // 窄排面：汉字与字母之间是合法断点。
        let l = layout("中English文", &f, px(70), &TextStyle::default());
        assert_eq!(texts("中English文", &l), ["中", "English", "文"]);
    }

    // —— 行数超限时末行以省略号收尾，省略号占的字位从末行里让出来 ——
    #[test]
    fn ellipsis_reserves_room_on_the_last_line() {
        let f = Mock::new(10, 0);
        let s = "一二三四五六七八九十";
        let l = layout(s, &f, px(40), &TextStyle { max_lines: 1, ellipsis: true, ..TextStyle::default() });
        assert!(l.truncated);
        assert_eq!(l.lines.len(), 1);
        let last = &l.lines[0].glyphs;
        assert_eq!(last.len(), 4, "三个字加省略号");
        assert_eq!(last[3].gid, u32::from(ELLIPSIS));
        assert_eq!(last[3].x, px(30));
        assert_eq!(l.width, px(40));
        assert_eq!(l.lines[0].range, 0..(s.len() as u32));
        // 不带省略号：直接截掉。
        let l = layout(s, &f, px(40), &TextStyle { max_lines: 2, ..TextStyle::default() });
        assert_eq!(texts(s, &l), ["一二三四", "五六七八"]);
        assert!(l.truncated);
        // 行数够就不截。
        let l = layout(s, &f, px(40), &TextStyle { max_lines: 3, ..TextStyle::default() });
        assert_eq!(texts(s, &l), ["一二三四", "五六七八", "九十"]);
        assert!(!l.truncated);
    }

    // —— 换行符强制折行、不占字位；空行保留 ——
    #[test]
    fn newlines_force_breaks() {
        let f = Mock::new(10, 0);
        let l = layout("ab\ncd\n", &f, px(20), &TextStyle::default());
        assert_eq!(texts("ab\ncd\n", &l), ["ab", "cd"]);
        assert_eq!(l.lines[0].range, 0..2);
        assert_eq!(l.lines[1].range, 3..5);
        let l = layout("a\n\nb", &f, px(20), &TextStyle::default());
        assert_eq!(texts("a\n\nb", &l), ["a", "", "b"]);
        assert_eq!(l.lines[1].glyphs.len(), 0);
    }

    // —— 词与数字内部不断：整段留在本行（宁可超宽）——
    #[test]
    fn words_and_numbers_stay_whole() {
        let f = Mock::new(10, 0);
        let s = "call 1800123 x";
        let l = layout(s, &f, px(40), &TextStyle::default());
        assert_eq!(texts(s, &l), ["call", "1800123", "x"]);
        assert_eq!(l.width, px(70), "超宽的那一行按实际宽度记");
        let s = "a1b2c3";
        let l = layout(s, &f, px(20), &TextStyle::default());
        assert_eq!(texts(s, &l), ["a1b2c3"]);
        let s = "abcdefghij k";
        let l = layout(s, &f, px(50), &TextStyle::default());
        assert_eq!(texts(s, &l), ["abcdefghij", "k"]);
    }

    // —— 拉丁标点之前不断，空格后面遇标点也不断 ——
    #[test]
    fn no_break_before_latin_punctuation() {
        let f = Mock::new(10, 0);
        let s = "one, two, three";
        let l = layout(s, &f, px(90), &TextStyle::default());
        assert_eq!(texts(s, &l), ["one, two,", "three"]);
        // 行宽放不下「two,」的逗号时，退到上一处合法断点（逗号不起行首）。
        let l = layout(s, &f, px(80), &TextStyle::default());
        assert_eq!(texts(s, &l), ["one,", "two,", "three"]);
        let s = "foo , bar";
        let l = layout(s, &f, px(30), &TextStyle::default());
        assert_eq!(texts(s, &l), ["foo ,", "bar"]);
        let s = "a.b.c";
        let l = layout(s, &f, px(20), &TextStyle::default());
        assert_eq!(texts(s, &l), ["a.b.c"], "句点两侧都是字母时不断");
    }

    // —— 行尾空格不占位：可见宽度与字形都不含它，字节范围含它 ——
    #[test]
    fn trailing_spaces_take_no_room() {
        let f = Mock::new(10, 0);
        let s = "ab   cd";
        let l = layout(s, &f, px(20) + PX / 2, &TextStyle::default());
        assert_eq!(texts(s, &l), ["ab", "cd"]);
        assert_eq!(l.lines[0].width, px(20));
        assert_eq!(l.lines[0].glyphs.len(), 2);
        assert_eq!(l.lines[0].range, 0..5);
        assert_eq!(l.lines[1].range, 5..7);
    }

    // —— 空文本不出行 ——
    #[test]
    fn empty_text_lays_out_nothing() {
        let f = Mock::new(10, 0);
        let l = layout("", &f, px(10), &TextStyle::default());
        assert!(l.lines.is_empty());
        assert_eq!((l.width, l.height, l.truncated), (0, 0, false));
    }

    // —— 字距调整落在两字之间；行首字形不吃跨行的调整；字距追加逐字生效 ——
    #[test]
    fn kerning_and_letter_spacing() {
        let f = Mock::new(10, -PX);
        let l = layout("ab", &f, px(20), &TextStyle::default());
        assert_eq!(l.lines[0].glyphs[1].x, px(9));
        assert_eq!(l.width, px(19));
        let l = layout("ab cd", &f, px(27), &TextStyle::default());
        assert_eq!(texts("ab cd", &l), ["ab", "cd"]);
        assert_eq!(l.lines[1].glyphs[0].x, 0, "行首不吃字距调整");
        assert_eq!(l.lines[1].glyphs[1].x, px(9));
        let l = layout("ab", &f, px(20), &TextStyle { letter_spacing: PX, ..TextStyle::default() });
        assert_eq!(l.lines[0].glyphs[1].x, px(10));
        assert_eq!(l.width, px(21), "行尾的字距追加也记在行宽里");
    }

    // —— 行高与基线：默认取字体度量；倍数行高时上下居中 ——
    #[test]
    fn line_height_and_baselines() {
        let f = Mock::new(10, 0);
        let l = layout("a\nb\nc", &f, px(20), &TextStyle::default());
        let bl: Vec<i32> = l.lines.iter().map(|ln| ln.baseline).collect();
        assert_eq!(bl, [px(14), px(32), px(50)]);
        assert_eq!(l.height, px(54));
        let l = layout("a\nb\nc", &f, px(20), &TextStyle { line_height_q8: 512, ..TextStyle::default() });
        let bl: Vec<i32> = l.lines.iter().map(|ln| ln.baseline).collect();
        assert_eq!(bl, [px(23), px(59), px(95)]);
        assert_eq!(l.height, px(108));
    }

    #[test]
    fn halfwidth_kana_mark_wraps_with_base_but_keeps_its_advance() {
        let f = Mock::new(10, 0);
        for pair in ["ｶﾞ", "ﾊﾟ"] {
            let text = format!("前{pair}後");
            for width in [10, 19, 20, 29] {
                let l = layout(&text, &f, px(width), &TextStyle::default());
                assert_eq!(texts(&text, &l), ["前", pair, "後"]);
                let middle = &l.lines[1];
                assert_eq!((middle.width, middle.range.clone()), (px(20), 3..9));
                assert_eq!(middle.glyphs.len(), 2);
                assert_eq!((middle.glyphs[1].x, middle.glyphs[1].cluster), (px(10), 6));
            }
            let exact = layout(&text, &f, px(30), &TextStyle::default());
            assert_eq!(exact.lines[0].range, 0..9);
            let style = TextStyle { max_lines: 1, ellipsis: true, ..TextStyle::default() };
            let short = layout(&text, &f, px(30), &style);
            assert!(short.truncated);
            let ids: Vec<_> = short.lines[0].glyphs.iter().map(|g| g.gid).collect();
            assert_eq!(ids, [u32::from('前'), u32::from(ELLIPSIS)]);
        }
    }

    #[test]
    fn halfwidth_kana_boundaries_preserve_spacing_and_explicit_breaks() {
        let f = Mock::new(10, 0);
        let style = TextStyle::default();
        for (s, lines) in [("ｶﾊ", ["ｶ", "ﾊ"]), ("ｶ\nﾞ", ["ｶ", "ﾞ"]), ("ﾞｶ", ["ﾞ", "ｶ"])] {
            assert_eq!(texts(s, &layout(s, &f, px(10), &style)), lines);
        }
        let l = layout("ｶﾞA", &f, px(32), &style);
        assert_eq!((l.lines.len(), l.width, l.lines[0].glyphs[2].x), (1, px(32), px(22)));
    }

    // —— 假名与表情按汉字规矩断；缺字符占一格不丢字；组合符号跟前一字 ——
    #[test]
    fn kana_emoji_missing_and_combining() {
        let f = Mock::new(10, 0);
        let l = layout("アx", &f, px(10), &TextStyle::default());
        assert_eq!(texts("アx", &l), ["ア", "x"]);
        let l = layout("a\u{FFFD}b", &f, px(20), &TextStyle::default());
        let gids: Vec<u32> = l.lines[0].glyphs.iter().map(|g| g.gid).collect();
        assert_eq!(gids, [u32::from('a'), MISSING_GLYPH, u32::from('b')]);
        assert_eq!(l.width, px(30));
        let s = "e\u{301}x";
        let l = layout(s, &f, px(10), &TextStyle::default());
        assert_eq!(texts(s, &l), ["e\u{301}", "x"], "组合重音符跟前一字，不能在其间断");
        let l = layout(s, &f, px(20), &TextStyle::default());
        assert_eq!(l.lines.len(), 1);
        assert_eq!(l.lines[0].glyphs.len(), 3);
    }
    /// 一个不可断的长串把行内累计顶过 i32：饱和，不 panic。16 万万像素一个字，
    /// 四个字就越过；夹着空格也一样（行宽不限，空格挂进行尾）。
    #[test]
    fn an_unbreakable_run_saturates_instead_of_overflowing() {
        let f = Mock::new(16_000_000, 0);
        let l = layout("aaaa", &f, i32::MAX, &TextStyle::default());
        assert_eq!(l.lines.len(), 1);
        assert_eq!(l.lines[0].width, i32::MAX, "行宽饱和");
        let xs: Vec<i32> = l.lines[0].glyphs.iter().map(|g| g.x).collect();
        assert_eq!(xs, vec![0, 1_024_000_000, 2_048_000_000, i32::MAX], "第四个字的位置饱和");
        // 行宽有限时照样是一行（没有合法断点的内容整段留在本行）。
        let l = layout("aaaa", &f, px(100), &TextStyle::default());
        assert_eq!((l.lines.len(), l.width), (1, i32::MAX));
        let l = layout("a a a a a", &f, i32::MAX, &TextStyle::default());
        assert_eq!((l.lines.len(), l.width), (1, i32::MAX), "空格挂进行尾，一并饱和");
    }

    /// 行数乘行高越过 i32：基线与总高饱和，不 panic。行高抬到 400 倍，四千多行就越过。
    #[test]
    fn many_lines_saturate_the_baseline_instead_of_overflowing() {
        let f = Mock::new(16, 0);
        let style = TextStyle { line_height_q8: 256 * 400, ..TextStyle::default() };
        let text: String = "a\n".repeat(10_000);
        let l = layout(&text, &f, px(100), &style);
        assert_eq!(l.lines.len(), 10_000);
        assert_eq!(l.height, i32::MAX, "总高饱和");
        assert_eq!(l.lines.last().unwrap().baseline, i32::MAX, "末行基线饱和");
        // 没越过的行照常：基线是行高比字高多出来的那部分的一半加上升部。
        let line_h = 18 * PX * 400;
        assert_eq!(l.lines[0].baseline, (line_h - 18 * PX) / 2 + 14 * PX);
        assert_eq!(l.lines[1].baseline, line_h + (line_h - 18 * PX) / 2 + 14 * PX);
    }
}
