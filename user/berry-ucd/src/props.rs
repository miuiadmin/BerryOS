//! 属性查表：每个函数是一次查表。表的来历与格式见 `tools/genucd.py`；生成物在 [`crate::tables`]。

use berry_bidi::{Bracket, CharProps, PropSource};

use crate::table::{r32, Table};
use crate::tables::{
    self, EastAsianWidth, GeneralCategory, GraphemeClusterBreak, IndicConjunctBreak, JoiningGroup, JoiningType, LineBreak, Script,
    WordBreak,
};

static BIDI_CLASS: Table = Table::new(tables::BIDI_CLASS).two_level();
static GENERAL_CATEGORY: Table = Table::new(tables::GENERAL_CATEGORY).two_level();
static CCC: Table = Table::new(tables::CCC).two_level();
static LINE_BREAK: Table = Table::new(tables::LINE_BREAK).two_level();
static EAST_ASIAN_WIDTH: Table = Table::new(tables::EAST_ASIAN_WIDTH).two_level();
static SCRIPT: Table = Table::new(tables::SCRIPT).two_level();
static GRAPHEME_CLUSTER_BREAK: Table = Table::new(tables::GRAPHEME_CLUSTER_BREAK).two_level();
static WORD_BREAK: Table = Table::new(tables::WORD_BREAK).two_level();
static JOINING_TYPE: Table = Table::new(tables::JOINING_TYPE).two_level();
static JOINING_GROUP: Table = Table::new(tables::JOINING_GROUP).two_level();
static BIDI_MIRRORED: Table = Table::new(tables::BIDI_MIRRORED).ranges();
static EXTENDED_PICTOGRAPHIC: Table = Table::new(tables::EXTENDED_PICTOGRAPHIC).ranges();
static EMOJI_PRESENTATION: Table = Table::new(tables::EMOJI_PRESENTATION).ranges();
static DEFAULT_IGNORABLE: Table = Table::new(tables::DEFAULT_IGNORABLE).ranges();
static COMPOSITION_EXCLUSION: Table = Table::new(tables::COMPOSITION_EXCLUSION).ranges();
static SIMPLE_CASE: Table = Table::new(tables::SIMPLE_CASE).records(16);
static CANONICAL_DECOMPOSITION: Table = Table::new(tables::CANONICAL_DECOMPOSITION).records(8);
static CANONICAL_DECOMPOSITION_POOL: Table = Table::new(tables::CANONICAL_DECOMPOSITION_POOL).pool();
static BIDI_BRACKETS: Table = Table::new(tables::BIDI_BRACKETS).records(12);
static BIDI_MIRRORING: Table = Table::new(tables::BIDI_MIRRORING).records(8);
static INCB: Table = Table::new(tables::INCB).two_level();
static COMPOSITION: Table = Table::new(tables::COMPOSITION).records(12);

/// 按序号取枚举值；序号越界给序号 0（缺省值）。
#[inline]
fn pick<T, const N: usize>(all: &[T; N], i: u32) -> &T {
    let i = i as usize;
    &all[if i < N { i } else { 0 }]
}

macro_rules! enum_lookup {
    ($(#[$doc:meta])* $vis:vis fn $name:ident($c:ident: char) -> $ty:ty, $table:ident) => {
        $(#[$doc])*
        #[inline]
        $vis fn $name($c: char) -> $ty {
            *pick(&<$ty>::ALL, $table.get($c as u32))
        }
    };
}

enum_lookup!(
    /// 双向类别（`Bidi_Class`）。
    pub fn bidi_class(c: char) -> berry_bidi::BidiClass, BIDI_CLASS
);
enum_lookup!(
    /// 一般类别（`General_Category`）。
    pub fn general_category(c: char) -> GeneralCategory, GENERAL_CATEGORY
);
enum_lookup!(
    /// 断行类别（`Line_Break`，UAX #14）。
    pub fn line_break(c: char) -> LineBreak, LINE_BREAK
);
enum_lookup!(
    /// 东西亚宽度（`East_Asian_Width`）。
    pub fn east_asian_width(c: char) -> EastAsianWidth, EAST_ASIAN_WIDTH
);
enum_lookup!(
    /// 文字（`Script`）。
    pub fn script(c: char) -> Script, SCRIPT
);
enum_lookup!(
    /// 字素簇类别（`Grapheme_Cluster_Break`，UAX #29）。
    pub fn grapheme_cluster_break(c: char) -> GraphemeClusterBreak, GRAPHEME_CLUSTER_BREAK
);
enum_lookup!(
    /// 词类别（`Word_Break`，UAX #29）。
    pub fn word_break(c: char) -> WordBreak, WORD_BREAK
);
enum_lookup!(
    /// 连接类型（`Joining_Type`）。
    pub fn joining_type(c: char) -> JoiningType, JOINING_TYPE
);
enum_lookup!(
    /// 连接组（`Joining_Group`）。
    pub fn joining_group(c: char) -> JoiningGroup, JOINING_GROUP
);
enum_lookup!(
    /// 连写断开类别（`Indic_Conjunct_Break`，UAX #29 的规则 GB9c 用）。
    pub fn indic_conjunct_break(c: char) -> IndicConjunctBreak, INCB
);

/// 规范组合序号（`Canonical_Combining_Class`，0 到 255）。
#[inline]
pub fn ccc(c: char) -> u8 {
    CCC.get(c as u32) as u8
}

/// 是不是镜像字符（`Bidi_Mirrored`）：右到左的级上要左右翻过来的字形。
#[inline]
pub fn is_bidi_mirrored(c: char) -> bool {
    BIDI_MIRRORED.has(c as u32)
}

/// 镜像配对（`BidiMirroring.txt`）：镜像个字符时可以直接取的配对字符；没有返 `None`。
#[inline]
pub fn bidi_mirroring(c: char) -> Option<char> {
    BIDI_MIRRORING.record(u64::from(c as u32)).map(|rec| from_cp(r32(rec, 1)))
}

/// 是不是扩展象形（`Extended_Pictographic`）：字素簇规则 GB11 认它。
#[inline]
pub fn is_extended_pictographic(c: char) -> bool {
    EXTENDED_PICTOGRAPHIC.has(c as u32)
}

/// 是不是默认按表情样式呈现（`Emoji_Presentation`）：终端里占两列。
#[inline]
pub fn is_emoji_presentation(c: char) -> bool {
    EMOJI_PRESENTATION.has(c as u32)
}

/// 是不是默认可忽略码点（`Default_Ignorable_Code_Point`）：整形后不出墨、不占推进。
#[inline]
pub fn is_default_ignorable(c: char) -> bool {
    DEFAULT_IGNORABLE.has(c as u32)
}

/// 是不是全组合排除（`Full_Composition_Exclusion`）：规范分解之后不合成回去的预组合字符。
#[inline]
pub fn is_composition_excluded(c: char) -> bool {
    COMPOSITION_EXCLUSION.has(c as u32)
}

#[inline]
fn from_cp(cp: u32) -> char {
    char::from_u32(cp).unwrap_or('\u{FFFD}')
}

fn simple_case(c: char) -> Option<(char, char, char)> {
    SIMPLE_CASE.record(u64::from(c as u32)).map(|rec| (from_cp(r32(rec, 1)), from_cp(r32(rec, 2)), from_cp(r32(rec, 3))))
}

/// 简单大写映射（一对一；`ß` 这类要变成多个字符的不在里面）。
pub fn simple_uppercase(c: char) -> char {
    simple_case(c).map_or(c, |(upper, _, _)| upper)
}

/// 简单小写映射（一对一）。
pub fn simple_lowercase(c: char) -> char {
    simple_case(c).map_or(c, |(_, lower, _)| lower)
}

/// 简单标题式映射（一对一）。与大写不同的只有两族：`Ǆ` 一类的拉丁二合字母（标题式取形如 `ǅ`），与
/// 格鲁吉亚文姆赫德鲁利字母（标题式是它自己，大写成姆塔夫鲁利形，如 `ა` 的大写是 `Ა`）。
pub fn simple_titlecase(c: char) -> char {
    simple_case(c).map_or(c, |(_, _, title)| title)
}

/// 规范分解（UnicodeData.txt 里不带标签的分解），按码点依次给；没有分解的是空的。谚文音节是算出来的，不在这里。
#[derive(Clone, Copy, Debug)]
pub struct Decomposition {
    pool: Table,
    pos: usize,
    end: usize,
}

impl Decomposition {
    /// 分解出来的码点个数。
    pub fn len(self) -> usize {
        self.end - self.pos
    }

    /// 是不是空的。
    pub fn is_empty(self) -> bool {
        self.pos == self.end
    }
}

impl Iterator for Decomposition {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        if self.pos == self.end {
            return None;
        }
        let c = self.pool.pool_cp(self.pos);
        self.pos += 1;
        Some(c)
    }

    // 剩余个数是两个游标之差，`len` 给的也是这个数（迭代中随着 `pos` 前移变短）。
    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.end - self.pos, Some(self.end - self.pos))
    }
}

/// 规范分解：`c` 的分解序列；没有的话是空的。
pub fn canonical_decomposition(c: char) -> Decomposition {
    match CANONICAL_DECOMPOSITION.record(u64::from(c as u32)) {
        Some(rec) => {
            let (start, len) = (crate::table::r16(rec, 4) as usize, crate::table::r8(rec, 6) as usize);
            Decomposition { pool: CANONICAL_DECOMPOSITION_POOL, pos: start, end: start + len }
        }
        None => Decomposition { pool: CANONICAL_DECOMPOSITION_POOL, pos: 0, end: 0 },
    }
}

/// 配对括号（`Bidi_Paired_Bracket`）：带另一半的码点与「是不是左括号」；不是配对括号返 `None`。
pub fn bidi_paired_bracket(c: char) -> Option<(char, bool)> {
    BIDI_BRACKETS.record(u64::from(c as u32)).map(|rec| (from_cp(r32(rec, 1)), crate::table::r8(rec, 8) != 0))
}

/// 规范合成对表（UAX #15）：起始符 `a` 紧跟非起始符 `b` 时有没有预组合字符；谚文音节按公式合成，另见 [`crate::normalize`]。
pub(crate) fn compose_pair(a: char, b: char) -> Option<char> {
    COMPOSITION.record((u64::from(a as u32) << 32) | u64::from(b as u32)).map(|rec| from_cp(r32(rec, 2)))
}

/// 一个字符的双向属性，接给 berry-bidi：类别与配对括号。
pub fn bidi_props(c: char) -> CharProps {
    CharProps {
        cp: c,
        class: bidi_class(c),
        bracket: bidi_paired_bracket(c)
            .map(|(pair, open)| if open { Bracket::Open(pair as u32) } else { Bracket::Close(pair as u32) })
            .unwrap_or(Bracket::None),
    }
}

/// 接给 berry-bidi 的字符属性来源。
pub fn bidi_source() -> impl PropSource {
    move |c| bidi_props(c)
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_bidi::BidiClass as B;
    use crate::tables::{EastAsianWidth as Eaw, GeneralCategory as Gc, GraphemeClusterBreak as Gcb, JoiningType as Jt, LineBreak as Lb, WordBreak as Wb};

    #[test]
    fn well_known_values() {
        assert_eq!(bidi_class('A'), B::L);
        assert_eq!(bidi_class('\u{5D0}'), B::R);
        assert_eq!(bidi_class('\u{627}'), B::AL);
        assert_eq!(bidi_class('\u{660}'), B::AN);
        assert_eq!(bidi_class('\u{200D}'), B::BN);
        assert_eq!(bidi_class('\u{10FFFE}'), B::BN, "非字符默认边界中性");
        assert_eq!(bidi_class('\u{4DB6}'), B::L, "汉字扩展 A 里没分配的默认左到右");
        assert_eq!(bidi_class('\u{0590}'), B::R, "希伯来文区里没分配的默认右到左");

        assert_eq!(general_category('A'), Gc::Uppercase_Letter);
        assert_eq!(general_category('\u{0301}'), Gc::Nonspacing_Mark);
        assert_eq!(general_category('\u{4E00}'), Gc::Other_Letter);
        assert_eq!(general_category('\u{E000}'), Gc::Private_Use);
        assert_eq!(general_category('\u{0378}'), Gc::Unassigned, "没分配的是 Cn");

        assert_eq!(ccc('A'), 0);
        assert_eq!(ccc('\u{0301}'), 230);
        assert_eq!(ccc('\u{05B0}'), 10);

        assert_eq!(script('A'), Script::Latin);
        assert_eq!(script('\u{4E00}'), Script::Han);
        assert_eq!(script('\u{3042}'), Script::Hiragana);
        assert_eq!(script('\u{3000}'), Script::Common);
        assert_eq!(script('\u{064B}'), Script::Inherited);
        assert_eq!(script('\u{10E7F}'), Script::Unknown, "没分配的默认未知");

        assert_eq!(line_break('A'), Lb::Alphabetic);
        assert_eq!(line_break(' '), Lb::Space);
        assert_eq!(line_break('\n'), Lb::Line_Feed);
        assert_eq!(line_break('('), Lb::Open_Punctuation);
        assert_eq!(line_break('\u{4E00}'), Lb::Ideographic);

        assert_eq!(east_asian_width('A'), Eaw::Narrow);
        assert_eq!(east_asian_width('\u{4E00}'), Eaw::Wide);
        assert_eq!(east_asian_width('\u{FF21}'), Eaw::Fullwidth);
        assert_eq!(east_asian_width('\u{00A1}'), Eaw::Ambiguous);

        assert_eq!(grapheme_cluster_break('\r'), Gcb::CR);
        assert_eq!(grapheme_cluster_break('\u{0301}'), Gcb::Extend);
        assert_eq!(grapheme_cluster_break('\u{1F1E6}'), Gcb::Regional_Indicator);
        assert_eq!(grapheme_cluster_break('\u{200D}'), Gcb::ZWJ);
        assert_eq!(grapheme_cluster_break('\u{AC00}'), Gcb::LV);
        assert_eq!(grapheme_cluster_break('\u{AC01}'), Gcb::LVT);

        assert_eq!(word_break('a'), Wb::ALetter);
        assert_eq!(word_break('.'), Wb::MidNumLet);
        assert_eq!(word_break('\''), Wb::Single_Quote);
        assert_eq!(word_break('\u{00B7}'), Wb::MidLetter);

        assert_eq!(joining_type('\u{0640}'), Jt::Join_Causing);
        assert_eq!(joining_type('\u{0627}'), Jt::Right_Joining);
        assert_eq!(joining_type('\u{0628}'), Jt::Dual_Joining);
        assert_eq!(joining_type('\u{0301}'), Jt::Transparent);
        assert_eq!(joining_type('A'), Jt::Non_Joining);
        assert_eq!(joining_group('\u{0627}'), JoiningGroup::Alef);
        assert_eq!(joining_group('\u{0628}'), JoiningGroup::Beh);
        assert_eq!(joining_group('A'), JoiningGroup::No_Joining_Group);
    }

    #[test]
    fn flags_and_pairs() {
        assert!(is_bidi_mirrored('('));
        assert!(!is_bidi_mirrored('*'));
        assert_eq!(bidi_mirroring('('), Some(')'));
        assert_eq!(bidi_mirroring(')'), Some('('));
        assert_eq!(bidi_mirroring('['), Some(']'));
        assert_eq!(bidi_mirroring('A'), None);
        assert_eq!(bidi_mirroring('\u{2329}'), Some('\u{232A}'));
        assert_eq!(bidi_paired_bracket('('), Some((')', true)));
        assert_eq!(bidi_paired_bracket(')'), Some(('(', false)));
        assert_eq!(bidi_paired_bracket('\u{298F}'), Some(('\u{298E}', true)), "左括号码点比右括号大的那一对");
        assert_eq!(bidi_paired_bracket('A'), None);
        assert_eq!(bidi_props('(').bracket, Bracket::Open(')' as u32));
        assert_eq!(bidi_props(')').bracket, Bracket::Close('(' as u32));
        assert_eq!(bidi_props('\u{5D0}').class, B::R);

        assert!(is_extended_pictographic('\u{2764}'));
        assert!(is_extended_pictographic('\u{00A9}'));
        assert!(!is_extended_pictographic('A'));
        assert!(is_emoji_presentation('\u{1F600}'));
        assert!(!is_emoji_presentation('\u{2764}'), "红心默认文本样式");
        assert!(!is_emoji_presentation('\u{00A9}'));
        assert!(is_default_ignorable('\u{200D}'));
        assert!(is_default_ignorable('\u{FE0F}'));
        assert!(is_default_ignorable('\u{00AD}'));
        assert!(!is_default_ignorable('A'));
    }

    #[test]
    fn case_and_decomposition() {
        assert_eq!(simple_uppercase('a'), 'A');
        assert_eq!(simple_lowercase('A'), 'a');
        assert_eq!(simple_uppercase('\u{00DF}'), '\u{00DF}', "ß 没有简单大写映射");
        assert_eq!(simple_lowercase('\u{0130}'), '\u{0069}');
        assert_eq!((simple_uppercase('\u{01C5}'), simple_lowercase('\u{01C5}'), simple_titlecase('\u{01C5}')), ('\u{01C4}', '\u{01C6}', '\u{01C5}'));
        assert_eq!(simple_uppercase('\u{4E00}'), '\u{4E00}');
        assert_eq!(canonical_decomposition('\u{00E9}').collect::<Vec<char>>(), ['e', '\u{0301}']);
        // 表里是 UnicodeData.txt 的一步分解（ἂ 加下加约塔）；一路拆到底是规范化的事。
        assert_eq!(canonical_decomposition('\u{1F82}').collect::<Vec<char>>(), ['\u{1F02}', '\u{0345}']);
        assert!(canonical_decomposition('\u{2460}').collect::<Vec<char>>().is_empty(), "兼容分解不收");
        assert!(canonical_decomposition('\u{FB01}').is_empty(), "连字 ﬁ 只有兼容分解");
        assert_eq!(canonical_decomposition('A').len(), 0);
        assert!(is_composition_excluded('\u{2126}'));
        assert!(is_composition_excluded('\u{0958}'));
        assert!(!is_composition_excluded('\u{00E9}'));
    }
}
