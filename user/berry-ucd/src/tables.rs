//! 本文件由 tools/genucd.py 生成——勿手改；换 Unicode 版本或改表布局后重跑生成器。
//!
//! 数据源：Unicode 字符数据库 18.0.0，入库原包 `UCD-18.0.0.zip`。表在 `../tables/*.bin`；
//! 格式与每张表的来历写在生成器 `tools/genucd.py` 的头注里，读表器在 `crate::table`。

/// 数据源的 Unicode 版本。
pub const UNICODE_VERSION: &str = "18.0.0";

/// 入库原包的 sha256。
pub const UCD_ZIP_SHA256: &str = "7b3e555514060b92290d154f53655c5eb0fa62b16eb04c03434ff72d1a66a0d8";

/// 入库原包的字节数。
pub const UCD_ZIP_BYTES: usize = 5657953;

/// 双向类别（`Bidi_Class` 属性，UAX #9）；值是 berry-bidi `BidiClass` 的序号。
pub static BIDI_CLASS: &[u8] = include_bytes!("../tables/bidi_class.bin");

/// 一般类别（`General_Category` 属性）。
pub static GENERAL_CATEGORY: &[u8] = include_bytes!("../tables/general_category.bin");

/// 规范组合序号（`Canonical_Combining_Class` 属性）；值就是序号本身。
pub static CCC: &[u8] = include_bytes!("../tables/ccc.bin");

/// 断行类别（`Line_Break` 属性，UAX #14）。
pub static LINE_BREAK: &[u8] = include_bytes!("../tables/line_break.bin");

/// 东西亚宽度（`East_Asian_Width` 属性）。
pub static EAST_ASIAN_WIDTH: &[u8] = include_bytes!("../tables/east_asian_width.bin");

/// 文字（`Script` 属性）。
pub static SCRIPT: &[u8] = include_bytes!("../tables/script.bin");

/// 字素簇类别（`Grapheme_Cluster_Break` 属性，UAX #29）。
pub static GRAPHEME_CLUSTER_BREAK: &[u8] = include_bytes!("../tables/grapheme_cluster_break.bin");

/// 词类别（`Word_Break` 属性，UAX #29）。
pub static WORD_BREAK: &[u8] = include_bytes!("../tables/word_break.bin");

/// 连接类型（`Joining_Type` 属性）。
pub static JOINING_TYPE: &[u8] = include_bytes!("../tables/joining_type.bin");

/// 连接组（`Joining_Group` 属性）。
pub static JOINING_GROUP: &[u8] = include_bytes!("../tables/joining_group.bin");

/// 连写断开类别（`Indic_Conjunct_Break` 属性，字素簇规则 GB9c 用）。
pub static INCB: &[u8] = include_bytes!("../tables/incb.bin");

/// 镜像标志（`Bidi_Mirrored` 属性，UAX #9 规则 L3）。
pub static BIDI_MIRRORED: &[u8] = include_bytes!("../tables/bidi_mirrored.bin");

/// 扩展象形标志（`Extended_Pictographic` 属性，字素簇规则 GB11 用）。
pub static EXTENDED_PICTOGRAPHIC: &[u8] = include_bytes!("../tables/extended_pictographic.bin");

/// 表情默认呈现样式（`Emoji_Presentation` 属性，列宽用）。
pub static EMOJI_PRESENTATION: &[u8] = include_bytes!("../tables/emoji_presentation.bin");

/// 默认可忽略码点（`Default_Ignorable_Code_Point` 属性）。
pub static DEFAULT_IGNORABLE: &[u8] = include_bytes!("../tables/default_ignorable.bin");

/// 全组合排除（`Full_Composition_Exclusion` 属性）：规范分解之后不合成回去的预组合字符。
pub static COMPOSITION_EXCLUSION: &[u8] = include_bytes!("../tables/composition_exclusion.bin");

/// 简单大小写映射：码点、大写、小写、标题式各 u32，不变的那一项是原码点。
pub static SIMPLE_CASE: &[u8] = include_bytes!("../tables/simple_case.bin");

/// 规范分解：码点 u32、在码点池里的偏移 u16、长度 u8、保留 u8。
pub static CANONICAL_DECOMPOSITION: &[u8] = include_bytes!("../tables/canonical_decomposition.bin");

/// 规范分解的码点池。
pub static CANONICAL_DECOMPOSITION_POOL: &[u8] = include_bytes!("../tables/canonical_decomposition_pool.bin");

/// 双向括号：码点、配对的另一半，各 u32，加一是左括号的标志 u32（UAX #9 规则 N0）；两个方向都记。
pub static BIDI_BRACKETS: &[u8] = include_bytes!("../tables/bidi_brackets.bin");

/// 镜像配对：码点、镜像字符，各 u32，两个方向都记（UAX #9 规则 L3）。
pub static BIDI_MIRRORING: &[u8] = include_bytes!("../tables/bidi_mirroring.bin");

/// 规范合成对（UAX #15 的合成一步）：键是 u64——甲、乙两个码点各占 32 位、甲在高位，值是合成出来的预组合码点 u32。
pub static COMPOSITION: &[u8] = include_bytes!("../tables/composition.bin");

/// 双向类别的短名，下标＝表里的值——与 berry-bidi `BidiClass` 的声明次序一致。
pub const BIDI_CLASS_NAMES: [&'static str; 23] = ["L", "R", "EN", "ES", "ET", "AN", "CS", "B", "S", "WS", "ON", "BN", "NSM", "AL", "LRO", "RLO", "PDF", "LRE", "RLE", "LRI", "RLI", "FSI", "PDI"];

/// 双向类别的长名，下标同上。
pub const BIDI_CLASS_LONG_NAMES: [&'static str; 23] = ["Left_To_Right", "Right_To_Left", "European_Number", "European_Separator", "European_Terminator", "Arabic_Number", "Common_Separator", "Paragraph_Separator", "Segment_Separator", "White_Space", "Other_Neutral", "Boundary_Neutral", "Nonspacing_Mark", "Arabic_Letter", "Left_To_Right_Override", "Right_To_Left_Override", "Pop_Directional_Format", "Left_To_Right_Embedding", "Right_To_Left_Embedding", "Left_To_Right_Isolate", "Right_To_Left_Isolate", "First_Strong_Isolate", "Pop_Directional_Isolate"];

/// 一般类别（`General_Category` 属性）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum GeneralCategory {
    /// 短名 `Cn`。
    Unassigned = 0,
    /// 短名 `Cc`。
    Control = 1,
    /// 短名 `Cf`。
    Format = 2,
    /// 短名 `Co`。
    Private_Use = 3,
    /// 短名 `Cs`。
    Surrogate = 4,
    /// 短名 `Ll`。
    Lowercase_Letter = 5,
    /// 短名 `Lm`。
    Modifier_Letter = 6,
    /// 短名 `Lo`。
    Other_Letter = 7,
    /// 短名 `Lt`。
    Titlecase_Letter = 8,
    /// 短名 `Lu`。
    Uppercase_Letter = 9,
    /// 短名 `Mc`。
    Spacing_Mark = 10,
    /// 短名 `Me`。
    Enclosing_Mark = 11,
    /// 短名 `Mn`。
    Nonspacing_Mark = 12,
    /// 短名 `Nd`。
    Decimal_Number = 13,
    /// 短名 `Nl`。
    Letter_Number = 14,
    /// 短名 `No`。
    Other_Number = 15,
    /// 短名 `Pc`。
    Connector_Punctuation = 16,
    /// 短名 `Pd`。
    Dash_Punctuation = 17,
    /// 短名 `Pe`。
    Close_Punctuation = 18,
    /// 短名 `Pf`。
    Final_Punctuation = 19,
    /// 短名 `Pi`。
    Initial_Punctuation = 20,
    /// 短名 `Po`。
    Other_Punctuation = 21,
    /// 短名 `Ps`。
    Open_Punctuation = 22,
    /// 短名 `Sc`。
    Currency_Symbol = 23,
    /// 短名 `Sk`。
    Modifier_Symbol = 24,
    /// 短名 `Sm`。
    Math_Symbol = 25,
    /// 短名 `So`。
    Other_Symbol = 26,
    /// 短名 `Zl`。
    Line_Separator = 27,
    /// 短名 `Zp`。
    Paragraph_Separator = 28,
    /// 短名 `Zs`。
    Space_Separator = 29,
}

impl GeneralCategory {
    /// 全部取值，按序号。
    pub const ALL: [Self; 30] = [
        Self::Unassigned,
        Self::Control,
        Self::Format,
        Self::Private_Use,
        Self::Surrogate,
        Self::Lowercase_Letter,
        Self::Modifier_Letter,
        Self::Other_Letter,
        Self::Titlecase_Letter,
        Self::Uppercase_Letter,
        Self::Spacing_Mark,
        Self::Enclosing_Mark,
        Self::Nonspacing_Mark,
        Self::Decimal_Number,
        Self::Letter_Number,
        Self::Other_Number,
        Self::Connector_Punctuation,
        Self::Dash_Punctuation,
        Self::Close_Punctuation,
        Self::Final_Punctuation,
        Self::Initial_Punctuation,
        Self::Other_Punctuation,
        Self::Open_Punctuation,
        Self::Currency_Symbol,
        Self::Modifier_Symbol,
        Self::Math_Symbol,
        Self::Other_Symbol,
        Self::Line_Separator,
        Self::Paragraph_Separator,
        Self::Space_Separator,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 30] = ["Cn", "Cc", "Cf", "Co", "Cs", "Ll", "Lm", "Lo", "Lt", "Lu", "Mc", "Me", "Mn", "Nd", "Nl", "No", "Pc", "Pd", "Pe", "Pf", "Pi", "Po", "Ps", "Sc", "Sk", "Sm", "So", "Zl", "Zp", "Zs"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 30] = ["Unassigned", "Control", "Format", "Private_Use", "Surrogate", "Lowercase_Letter", "Modifier_Letter", "Other_Letter", "Titlecase_Letter", "Uppercase_Letter", "Spacing_Mark", "Enclosing_Mark", "Nonspacing_Mark", "Decimal_Number", "Letter_Number", "Other_Number", "Connector_Punctuation", "Dash_Punctuation", "Close_Punctuation", "Final_Punctuation", "Initial_Punctuation", "Other_Punctuation", "Open_Punctuation", "Currency_Symbol", "Modifier_Symbol", "Math_Symbol", "Other_Symbol", "Line_Separator", "Paragraph_Separator", "Space_Separator"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 断行类别（`Line_Break` 属性，UAX #14）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum LineBreak {
    /// 短名 `XX`。
    Unknown = 0,
    /// 短名 `AI`。
    Ambiguous = 1,
    /// 短名 `AK`。
    Aksara = 2,
    /// 短名 `AL`。
    Alphabetic = 3,
    /// 短名 `AP`。
    Aksara_Prebase = 4,
    /// 短名 `AS`。
    Aksara_Start = 5,
    /// 短名 `B2`。
    Break_Both = 6,
    /// 短名 `BA`。
    Break_After = 7,
    /// 短名 `BB`。
    Break_Before = 8,
    /// 短名 `BK`。
    Mandatory_Break = 9,
    /// 短名 `CB`。
    Contingent_Break = 10,
    /// 短名 `CJ`。
    Conditional_Japanese_Starter = 11,
    /// 短名 `CL`。
    Close_Punctuation = 12,
    /// 短名 `CM`。
    Combining_Mark = 13,
    /// 短名 `CP`。
    Close_Parenthesis = 14,
    /// 短名 `CR`。
    Carriage_Return = 15,
    /// 短名 `EB`。
    E_Base = 16,
    /// 短名 `EM`。
    E_Modifier = 17,
    /// 短名 `EX`。
    Exclamation = 18,
    /// 短名 `GL`。
    Glue = 19,
    /// 短名 `H2`。
    H2 = 20,
    /// 短名 `H3`。
    H3 = 21,
    /// 短名 `HH`。
    Unambiguous_Hyphen = 22,
    /// 短名 `HL`。
    Hebrew_Letter = 23,
    /// 短名 `HY`。
    Hyphen = 24,
    /// 短名 `ID`。
    Ideographic = 25,
    /// 短名 `IN`。
    Inseparable = 26,
    /// 短名 `IS`。
    Infix_Numeric = 27,
    /// 短名 `JL`。
    JL = 28,
    /// 短名 `JT`。
    JT = 29,
    /// 短名 `JV`。
    JV = 30,
    /// 短名 `LF`。
    Line_Feed = 31,
    /// 短名 `NL`。
    Next_Line = 32,
    /// 短名 `NS`。
    Nonstarter = 33,
    /// 短名 `NU`。
    Numeric = 34,
    /// 短名 `OP`。
    Open_Punctuation = 35,
    /// 短名 `PO`。
    Postfix_Numeric = 36,
    /// 短名 `PR`。
    Prefix_Numeric = 37,
    /// 短名 `QU`。
    Quotation = 38,
    /// 短名 `RI`。
    Regional_Indicator = 39,
    /// 短名 `SA`。
    Complex_Context = 40,
    /// 短名 `SG`。
    Surrogate = 41,
    /// 短名 `SP`。
    Space = 42,
    /// 短名 `SY`。
    Break_Symbols = 43,
    /// 短名 `VF`。
    Virama_Final = 44,
    /// 短名 `VI`。
    Virama = 45,
    /// 短名 `WJ`。
    Word_Joiner = 46,
    /// 短名 `ZW`。
    ZWSpace = 47,
    /// 短名 `ZWJ`。
    ZWJ = 48,
}

impl LineBreak {
    /// 全部取值，按序号。
    pub const ALL: [Self; 49] = [
        Self::Unknown,
        Self::Ambiguous,
        Self::Aksara,
        Self::Alphabetic,
        Self::Aksara_Prebase,
        Self::Aksara_Start,
        Self::Break_Both,
        Self::Break_After,
        Self::Break_Before,
        Self::Mandatory_Break,
        Self::Contingent_Break,
        Self::Conditional_Japanese_Starter,
        Self::Close_Punctuation,
        Self::Combining_Mark,
        Self::Close_Parenthesis,
        Self::Carriage_Return,
        Self::E_Base,
        Self::E_Modifier,
        Self::Exclamation,
        Self::Glue,
        Self::H2,
        Self::H3,
        Self::Unambiguous_Hyphen,
        Self::Hebrew_Letter,
        Self::Hyphen,
        Self::Ideographic,
        Self::Inseparable,
        Self::Infix_Numeric,
        Self::JL,
        Self::JT,
        Self::JV,
        Self::Line_Feed,
        Self::Next_Line,
        Self::Nonstarter,
        Self::Numeric,
        Self::Open_Punctuation,
        Self::Postfix_Numeric,
        Self::Prefix_Numeric,
        Self::Quotation,
        Self::Regional_Indicator,
        Self::Complex_Context,
        Self::Surrogate,
        Self::Space,
        Self::Break_Symbols,
        Self::Virama_Final,
        Self::Virama,
        Self::Word_Joiner,
        Self::ZWSpace,
        Self::ZWJ,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 49] = ["XX", "AI", "AK", "AL", "AP", "AS", "B2", "BA", "BB", "BK", "CB", "CJ", "CL", "CM", "CP", "CR", "EB", "EM", "EX", "GL", "H2", "H3", "HH", "HL", "HY", "ID", "IN", "IS", "JL", "JT", "JV", "LF", "NL", "NS", "NU", "OP", "PO", "PR", "QU", "RI", "SA", "SG", "SP", "SY", "VF", "VI", "WJ", "ZW", "ZWJ"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 49] = ["Unknown", "Ambiguous", "Aksara", "Alphabetic", "Aksara_Prebase", "Aksara_Start", "Break_Both", "Break_After", "Break_Before", "Mandatory_Break", "Contingent_Break", "Conditional_Japanese_Starter", "Close_Punctuation", "Combining_Mark", "Close_Parenthesis", "Carriage_Return", "E_Base", "E_Modifier", "Exclamation", "Glue", "H2", "H3", "Unambiguous_Hyphen", "Hebrew_Letter", "Hyphen", "Ideographic", "Inseparable", "Infix_Numeric", "JL", "JT", "JV", "Line_Feed", "Next_Line", "Nonstarter", "Numeric", "Open_Punctuation", "Postfix_Numeric", "Prefix_Numeric", "Quotation", "Regional_Indicator", "Complex_Context", "Surrogate", "Space", "Break_Symbols", "Virama_Final", "Virama", "Word_Joiner", "ZWSpace", "ZWJ"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 东西亚宽度（`East_Asian_Width` 属性）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum EastAsianWidth {
    /// 短名 `N`。
    Neutral = 0,
    /// 短名 `A`。
    Ambiguous = 1,
    /// 短名 `F`。
    Fullwidth = 2,
    /// 短名 `H`。
    Halfwidth = 3,
    /// 短名 `Na`。
    Narrow = 4,
    /// 短名 `W`。
    Wide = 5,
}

impl EastAsianWidth {
    /// 全部取值，按序号。
    pub const ALL: [Self; 6] = [
        Self::Neutral,
        Self::Ambiguous,
        Self::Fullwidth,
        Self::Halfwidth,
        Self::Narrow,
        Self::Wide,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 6] = ["N", "A", "F", "H", "Na", "W"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 6] = ["Neutral", "Ambiguous", "Fullwidth", "Halfwidth", "Narrow", "Wide"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 文字（`Script` 属性）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Script {
    /// 短名 `Zzzz`。
    Unknown = 0,
    /// 短名 `Adlm`。
    Adlam = 1,
    /// 短名 `Aghb`。
    Caucasian_Albanian = 2,
    /// 短名 `Ahom`。
    Ahom = 3,
    /// 短名 `Arab`。
    Arabic = 4,
    /// 短名 `Armi`。
    Imperial_Aramaic = 5,
    /// 短名 `Armn`。
    Armenian = 6,
    /// 短名 `Avst`。
    Avestan = 7,
    /// 短名 `Bali`。
    Balinese = 8,
    /// 短名 `Bamu`。
    Bamum = 9,
    /// 短名 `Bass`。
    Bassa_Vah = 10,
    /// 短名 `Batk`。
    Batak = 11,
    /// 短名 `Beng`。
    Bengali = 12,
    /// 短名 `Berf`。
    Beria_Erfe = 13,
    /// 短名 `Bhks`。
    Bhaiksuki = 14,
    /// 短名 `Bopo`。
    Bopomofo = 15,
    /// 短名 `Brah`。
    Brahmi = 16,
    /// 短名 `Brai`。
    Braille = 17,
    /// 短名 `Bugi`。
    Buginese = 18,
    /// 短名 `Buhd`。
    Buhid = 19,
    /// 短名 `Cakm`。
    Chakma = 20,
    /// 短名 `Cans`。
    Canadian_Aboriginal = 21,
    /// 短名 `Cari`。
    Carian = 22,
    /// 短名 `Cham`。
    Cham = 23,
    /// 短名 `Cher`。
    Cherokee = 24,
    /// 短名 `Chrs`。
    Chorasmian = 25,
    /// 短名 `Copt`。
    Coptic = 26,
    /// 短名 `Cpmn`。
    Cypro_Minoan = 27,
    /// 短名 `Cprt`。
    Cypriot = 28,
    /// 短名 `Cyrl`。
    Cyrillic = 29,
    /// 短名 `Deva`。
    Devanagari = 30,
    /// 短名 `Diak`。
    Dives_Akuru = 31,
    /// 短名 `Dogr`。
    Dogra = 32,
    /// 短名 `Dsrt`。
    Deseret = 33,
    /// 短名 `Dupl`。
    Duployan = 34,
    /// 短名 `Egyp`。
    Egyptian_Hieroglyphs = 35,
    /// 短名 `Elba`。
    Elbasan = 36,
    /// 短名 `Elym`。
    Elymaic = 37,
    /// 短名 `Ethi`。
    Ethiopic = 38,
    /// 短名 `Gara`。
    Garay = 39,
    /// 短名 `Geor`。
    Georgian = 40,
    /// 短名 `Glag`。
    Glagolitic = 41,
    /// 短名 `Gong`。
    Gunjala_Gondi = 42,
    /// 短名 `Gonm`。
    Masaram_Gondi = 43,
    /// 短名 `Goth`。
    Gothic = 44,
    /// 短名 `Gran`。
    Grantha = 45,
    /// 短名 `Grek`。
    Greek = 46,
    /// 短名 `Gujr`。
    Gujarati = 47,
    /// 短名 `Gukh`。
    Gurung_Khema = 48,
    /// 短名 `Guru`。
    Gurmukhi = 49,
    /// 短名 `Hang`。
    Hangul = 50,
    /// 短名 `Hani`。
    Han = 51,
    /// 短名 `Hano`。
    Hanunoo = 52,
    /// 短名 `Hatr`。
    Hatran = 53,
    /// 短名 `Hebr`。
    Hebrew = 54,
    /// 短名 `Hira`。
    Hiragana = 55,
    /// 短名 `Hluw`。
    Anatolian_Hieroglyphs = 56,
    /// 短名 `Hmng`。
    Pahawh_Hmong = 57,
    /// 短名 `Hmnp`。
    Nyiakeng_Puachue_Hmong = 58,
    /// 短名 `Hung`。
    Old_Hungarian = 59,
    /// 短名 `Ital`。
    Old_Italic = 60,
    /// 短名 `Java`。
    Javanese = 61,
    /// 短名 `Jurc`。
    Jurchen = 62,
    /// 短名 `Kali`。
    Kayah_Li = 63,
    /// 短名 `Kana`。
    Katakana = 64,
    /// 短名 `Kawi`。
    Kawi = 65,
    /// 短名 `Khar`。
    Kharoshthi = 66,
    /// 短名 `Khmr`。
    Khmer = 67,
    /// 短名 `Khoj`。
    Khojki = 68,
    /// 短名 `Kits`。
    Khitan_Small_Script = 69,
    /// 短名 `Knda`。
    Kannada = 70,
    /// 短名 `Krai`。
    Kirat_Rai = 71,
    /// 短名 `Kthi`。
    Kaithi = 72,
    /// 短名 `Lana`。
    Tai_Tham = 73,
    /// 短名 `Laoo`。
    Lao = 74,
    /// 短名 `Latn`。
    Latin = 75,
    /// 短名 `Lepc`。
    Lepcha = 76,
    /// 短名 `Limb`。
    Limbu = 77,
    /// 短名 `Lina`。
    Linear_A = 78,
    /// 短名 `Linb`。
    Linear_B = 79,
    /// 短名 `Lisu`。
    Lisu = 80,
    /// 短名 `Lyci`。
    Lycian = 81,
    /// 短名 `Lydi`。
    Lydian = 82,
    /// 短名 `Mahj`。
    Mahajani = 83,
    /// 短名 `Maka`。
    Makasar = 84,
    /// 短名 `Mand`。
    Mandaic = 85,
    /// 短名 `Mani`。
    Manichaean = 86,
    /// 短名 `Marc`。
    Marchen = 87,
    /// 短名 `Medf`。
    Medefaidrin = 88,
    /// 短名 `Mend`。
    Mende_Kikakui = 89,
    /// 短名 `Merc`。
    Meroitic_Cursive = 90,
    /// 短名 `Mero`。
    Meroitic_Hieroglyphs = 91,
    /// 短名 `Mlym`。
    Malayalam = 92,
    /// 短名 `Modi`。
    Modi = 93,
    /// 短名 `Mong`。
    Mongolian = 94,
    /// 短名 `Mroo`。
    Mro = 95,
    /// 短名 `Mtei`。
    Meetei_Mayek = 96,
    /// 短名 `Mult`。
    Multani = 97,
    /// 短名 `Mymr`。
    Myanmar = 98,
    /// 短名 `Nagm`。
    Nag_Mundari = 99,
    /// 短名 `Nand`。
    Nandinagari = 100,
    /// 短名 `Narb`。
    Old_North_Arabian = 101,
    /// 短名 `Nbat`。
    Nabataean = 102,
    /// 短名 `Newa`。
    Newa = 103,
    /// 短名 `Nkoo`。
    Nko = 104,
    /// 短名 `Nshu`。
    Nushu = 105,
    /// 短名 `Ogam`。
    Ogham = 106,
    /// 短名 `Olck`。
    Ol_Chiki = 107,
    /// 短名 `Onao`。
    Ol_Onal = 108,
    /// 短名 `Orkh`。
    Old_Turkic = 109,
    /// 短名 `Orya`。
    Oriya = 110,
    /// 短名 `Osge`。
    Osage = 111,
    /// 短名 `Osma`。
    Osmanya = 112,
    /// 短名 `Ougr`。
    Old_Uyghur = 113,
    /// 短名 `Palm`。
    Palmyrene = 114,
    /// 短名 `Pauc`。
    Pau_Cin_Hau = 115,
    /// 短名 `Pcun`。
    Proto_Cuneiform = 116,
    /// 短名 `Perm`。
    Old_Permic = 117,
    /// 短名 `Phag`。
    Phags_Pa = 118,
    /// 短名 `Phli`。
    Inscriptional_Pahlavi = 119,
    /// 短名 `Phlp`。
    Psalter_Pahlavi = 120,
    /// 短名 `Phnx`。
    Phoenician = 121,
    /// 短名 `Plrd`。
    Miao = 122,
    /// 短名 `Prti`。
    Inscriptional_Parthian = 123,
    /// 短名 `Rjng`。
    Rejang = 124,
    /// 短名 `Rohg`。
    Hanifi_Rohingya = 125,
    /// 短名 `Runr`。
    Runic = 126,
    /// 短名 `Samr`。
    Samaritan = 127,
    /// 短名 `Sarb`。
    Old_South_Arabian = 128,
    /// 短名 `Saur`。
    Saurashtra = 129,
    /// 短名 `Seal`。
    Seal = 130,
    /// 短名 `Sgnw`。
    SignWriting = 131,
    /// 短名 `Shaw`。
    Shavian = 132,
    /// 短名 `Shrd`。
    Sharada = 133,
    /// 短名 `Sidd`。
    Siddham = 134,
    /// 短名 `Sidt`。
    Sidetic = 135,
    /// 短名 `Sind`。
    Khudawadi = 136,
    /// 短名 `Sinh`。
    Sinhala = 137,
    /// 短名 `Sogd`。
    Sogdian = 138,
    /// 短名 `Sogo`。
    Old_Sogdian = 139,
    /// 短名 `Sora`。
    Sora_Sompeng = 140,
    /// 短名 `Soyo`。
    Soyombo = 141,
    /// 短名 `Sund`。
    Sundanese = 142,
    /// 短名 `Sunu`。
    Sunuwar = 143,
    /// 短名 `Sylo`。
    Syloti_Nagri = 144,
    /// 短名 `Syrc`。
    Syriac = 145,
    /// 短名 `Tagb`。
    Tagbanwa = 146,
    /// 短名 `Takr`。
    Takri = 147,
    /// 短名 `Tale`。
    Tai_Le = 148,
    /// 短名 `Talu`。
    New_Tai_Lue = 149,
    /// 短名 `Taml`。
    Tamil = 150,
    /// 短名 `Tang`。
    Tangut = 151,
    /// 短名 `Tavt`。
    Tai_Viet = 152,
    /// 短名 `Tayo`。
    Tai_Yo = 153,
    /// 短名 `Telu`。
    Telugu = 154,
    /// 短名 `Tfng`。
    Tifinagh = 155,
    /// 短名 `Tglg`。
    Tagalog = 156,
    /// 短名 `Thaa`。
    Thaana = 157,
    /// 短名 `Thai`。
    Thai = 158,
    /// 短名 `Tibt`。
    Tibetan = 159,
    /// 短名 `Tirh`。
    Tirhuta = 160,
    /// 短名 `Tnsa`。
    Tangsa = 161,
    /// 短名 `Todr`。
    Todhri = 162,
    /// 短名 `Tols`。
    Tolong_Siki = 163,
    /// 短名 `Toto`。
    Toto = 164,
    /// 短名 `Tutg`。
    Tulu_Tigalari = 165,
    /// 短名 `Ugar`。
    Ugaritic = 166,
    /// 短名 `Vaii`。
    Vai = 167,
    /// 短名 `Vith`。
    Vithkuqi = 168,
    /// 短名 `Wara`。
    Warang_Citi = 169,
    /// 短名 `Wcho`。
    Wancho = 170,
    /// 短名 `Xpeo`。
    Old_Persian = 171,
    /// 短名 `Xsux`。
    Cuneiform = 172,
    /// 短名 `Yezi`。
    Yezidi = 173,
    /// 短名 `Yiii`。
    Yi = 174,
    /// 短名 `Zanb`。
    Zanabazar_Square = 175,
    /// 短名 `Zinh`。
    Inherited = 176,
    /// 短名 `Zyyy`。
    Common = 177,
}

impl Script {
    /// 全部取值，按序号。
    pub const ALL: [Self; 178] = [
        Self::Unknown,
        Self::Adlam,
        Self::Caucasian_Albanian,
        Self::Ahom,
        Self::Arabic,
        Self::Imperial_Aramaic,
        Self::Armenian,
        Self::Avestan,
        Self::Balinese,
        Self::Bamum,
        Self::Bassa_Vah,
        Self::Batak,
        Self::Bengali,
        Self::Beria_Erfe,
        Self::Bhaiksuki,
        Self::Bopomofo,
        Self::Brahmi,
        Self::Braille,
        Self::Buginese,
        Self::Buhid,
        Self::Chakma,
        Self::Canadian_Aboriginal,
        Self::Carian,
        Self::Cham,
        Self::Cherokee,
        Self::Chorasmian,
        Self::Coptic,
        Self::Cypro_Minoan,
        Self::Cypriot,
        Self::Cyrillic,
        Self::Devanagari,
        Self::Dives_Akuru,
        Self::Dogra,
        Self::Deseret,
        Self::Duployan,
        Self::Egyptian_Hieroglyphs,
        Self::Elbasan,
        Self::Elymaic,
        Self::Ethiopic,
        Self::Garay,
        Self::Georgian,
        Self::Glagolitic,
        Self::Gunjala_Gondi,
        Self::Masaram_Gondi,
        Self::Gothic,
        Self::Grantha,
        Self::Greek,
        Self::Gujarati,
        Self::Gurung_Khema,
        Self::Gurmukhi,
        Self::Hangul,
        Self::Han,
        Self::Hanunoo,
        Self::Hatran,
        Self::Hebrew,
        Self::Hiragana,
        Self::Anatolian_Hieroglyphs,
        Self::Pahawh_Hmong,
        Self::Nyiakeng_Puachue_Hmong,
        Self::Old_Hungarian,
        Self::Old_Italic,
        Self::Javanese,
        Self::Jurchen,
        Self::Kayah_Li,
        Self::Katakana,
        Self::Kawi,
        Self::Kharoshthi,
        Self::Khmer,
        Self::Khojki,
        Self::Khitan_Small_Script,
        Self::Kannada,
        Self::Kirat_Rai,
        Self::Kaithi,
        Self::Tai_Tham,
        Self::Lao,
        Self::Latin,
        Self::Lepcha,
        Self::Limbu,
        Self::Linear_A,
        Self::Linear_B,
        Self::Lisu,
        Self::Lycian,
        Self::Lydian,
        Self::Mahajani,
        Self::Makasar,
        Self::Mandaic,
        Self::Manichaean,
        Self::Marchen,
        Self::Medefaidrin,
        Self::Mende_Kikakui,
        Self::Meroitic_Cursive,
        Self::Meroitic_Hieroglyphs,
        Self::Malayalam,
        Self::Modi,
        Self::Mongolian,
        Self::Mro,
        Self::Meetei_Mayek,
        Self::Multani,
        Self::Myanmar,
        Self::Nag_Mundari,
        Self::Nandinagari,
        Self::Old_North_Arabian,
        Self::Nabataean,
        Self::Newa,
        Self::Nko,
        Self::Nushu,
        Self::Ogham,
        Self::Ol_Chiki,
        Self::Ol_Onal,
        Self::Old_Turkic,
        Self::Oriya,
        Self::Osage,
        Self::Osmanya,
        Self::Old_Uyghur,
        Self::Palmyrene,
        Self::Pau_Cin_Hau,
        Self::Proto_Cuneiform,
        Self::Old_Permic,
        Self::Phags_Pa,
        Self::Inscriptional_Pahlavi,
        Self::Psalter_Pahlavi,
        Self::Phoenician,
        Self::Miao,
        Self::Inscriptional_Parthian,
        Self::Rejang,
        Self::Hanifi_Rohingya,
        Self::Runic,
        Self::Samaritan,
        Self::Old_South_Arabian,
        Self::Saurashtra,
        Self::Seal,
        Self::SignWriting,
        Self::Shavian,
        Self::Sharada,
        Self::Siddham,
        Self::Sidetic,
        Self::Khudawadi,
        Self::Sinhala,
        Self::Sogdian,
        Self::Old_Sogdian,
        Self::Sora_Sompeng,
        Self::Soyombo,
        Self::Sundanese,
        Self::Sunuwar,
        Self::Syloti_Nagri,
        Self::Syriac,
        Self::Tagbanwa,
        Self::Takri,
        Self::Tai_Le,
        Self::New_Tai_Lue,
        Self::Tamil,
        Self::Tangut,
        Self::Tai_Viet,
        Self::Tai_Yo,
        Self::Telugu,
        Self::Tifinagh,
        Self::Tagalog,
        Self::Thaana,
        Self::Thai,
        Self::Tibetan,
        Self::Tirhuta,
        Self::Tangsa,
        Self::Todhri,
        Self::Tolong_Siki,
        Self::Toto,
        Self::Tulu_Tigalari,
        Self::Ugaritic,
        Self::Vai,
        Self::Vithkuqi,
        Self::Warang_Citi,
        Self::Wancho,
        Self::Old_Persian,
        Self::Cuneiform,
        Self::Yezidi,
        Self::Yi,
        Self::Zanabazar_Square,
        Self::Inherited,
        Self::Common,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 178] = ["Zzzz", "Adlm", "Aghb", "Ahom", "Arab", "Armi", "Armn", "Avst", "Bali", "Bamu", "Bass", "Batk", "Beng", "Berf", "Bhks", "Bopo", "Brah", "Brai", "Bugi", "Buhd", "Cakm", "Cans", "Cari", "Cham", "Cher", "Chrs", "Copt", "Cpmn", "Cprt", "Cyrl", "Deva", "Diak", "Dogr", "Dsrt", "Dupl", "Egyp", "Elba", "Elym", "Ethi", "Gara", "Geor", "Glag", "Gong", "Gonm", "Goth", "Gran", "Grek", "Gujr", "Gukh", "Guru", "Hang", "Hani", "Hano", "Hatr", "Hebr", "Hira", "Hluw", "Hmng", "Hmnp", "Hung", "Ital", "Java", "Jurc", "Kali", "Kana", "Kawi", "Khar", "Khmr", "Khoj", "Kits", "Knda", "Krai", "Kthi", "Lana", "Laoo", "Latn", "Lepc", "Limb", "Lina", "Linb", "Lisu", "Lyci", "Lydi", "Mahj", "Maka", "Mand", "Mani", "Marc", "Medf", "Mend", "Merc", "Mero", "Mlym", "Modi", "Mong", "Mroo", "Mtei", "Mult", "Mymr", "Nagm", "Nand", "Narb", "Nbat", "Newa", "Nkoo", "Nshu", "Ogam", "Olck", "Onao", "Orkh", "Orya", "Osge", "Osma", "Ougr", "Palm", "Pauc", "Pcun", "Perm", "Phag", "Phli", "Phlp", "Phnx", "Plrd", "Prti", "Rjng", "Rohg", "Runr", "Samr", "Sarb", "Saur", "Seal", "Sgnw", "Shaw", "Shrd", "Sidd", "Sidt", "Sind", "Sinh", "Sogd", "Sogo", "Sora", "Soyo", "Sund", "Sunu", "Sylo", "Syrc", "Tagb", "Takr", "Tale", "Talu", "Taml", "Tang", "Tavt", "Tayo", "Telu", "Tfng", "Tglg", "Thaa", "Thai", "Tibt", "Tirh", "Tnsa", "Todr", "Tols", "Toto", "Tutg", "Ugar", "Vaii", "Vith", "Wara", "Wcho", "Xpeo", "Xsux", "Yezi", "Yiii", "Zanb", "Zinh", "Zyyy"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 178] = ["Unknown", "Adlam", "Caucasian_Albanian", "Ahom", "Arabic", "Imperial_Aramaic", "Armenian", "Avestan", "Balinese", "Bamum", "Bassa_Vah", "Batak", "Bengali", "Beria_Erfe", "Bhaiksuki", "Bopomofo", "Brahmi", "Braille", "Buginese", "Buhid", "Chakma", "Canadian_Aboriginal", "Carian", "Cham", "Cherokee", "Chorasmian", "Coptic", "Cypro_Minoan", "Cypriot", "Cyrillic", "Devanagari", "Dives_Akuru", "Dogra", "Deseret", "Duployan", "Egyptian_Hieroglyphs", "Elbasan", "Elymaic", "Ethiopic", "Garay", "Georgian", "Glagolitic", "Gunjala_Gondi", "Masaram_Gondi", "Gothic", "Grantha", "Greek", "Gujarati", "Gurung_Khema", "Gurmukhi", "Hangul", "Han", "Hanunoo", "Hatran", "Hebrew", "Hiragana", "Anatolian_Hieroglyphs", "Pahawh_Hmong", "Nyiakeng_Puachue_Hmong", "Old_Hungarian", "Old_Italic", "Javanese", "Jurchen", "Kayah_Li", "Katakana", "Kawi", "Kharoshthi", "Khmer", "Khojki", "Khitan_Small_Script", "Kannada", "Kirat_Rai", "Kaithi", "Tai_Tham", "Lao", "Latin", "Lepcha", "Limbu", "Linear_A", "Linear_B", "Lisu", "Lycian", "Lydian", "Mahajani", "Makasar", "Mandaic", "Manichaean", "Marchen", "Medefaidrin", "Mende_Kikakui", "Meroitic_Cursive", "Meroitic_Hieroglyphs", "Malayalam", "Modi", "Mongolian", "Mro", "Meetei_Mayek", "Multani", "Myanmar", "Nag_Mundari", "Nandinagari", "Old_North_Arabian", "Nabataean", "Newa", "Nko", "Nushu", "Ogham", "Ol_Chiki", "Ol_Onal", "Old_Turkic", "Oriya", "Osage", "Osmanya", "Old_Uyghur", "Palmyrene", "Pau_Cin_Hau", "Proto_Cuneiform", "Old_Permic", "Phags_Pa", "Inscriptional_Pahlavi", "Psalter_Pahlavi", "Phoenician", "Miao", "Inscriptional_Parthian", "Rejang", "Hanifi_Rohingya", "Runic", "Samaritan", "Old_South_Arabian", "Saurashtra", "Seal", "SignWriting", "Shavian", "Sharada", "Siddham", "Sidetic", "Khudawadi", "Sinhala", "Sogdian", "Old_Sogdian", "Sora_Sompeng", "Soyombo", "Sundanese", "Sunuwar", "Syloti_Nagri", "Syriac", "Tagbanwa", "Takri", "Tai_Le", "New_Tai_Lue", "Tamil", "Tangut", "Tai_Viet", "Tai_Yo", "Telugu", "Tifinagh", "Tagalog", "Thaana", "Thai", "Tibetan", "Tirhuta", "Tangsa", "Todhri", "Tolong_Siki", "Toto", "Tulu_Tigalari", "Ugaritic", "Vai", "Vithkuqi", "Warang_Citi", "Wancho", "Old_Persian", "Cuneiform", "Yezidi", "Yi", "Zanabazar_Square", "Inherited", "Common"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 字素簇类别（`Grapheme_Cluster_Break` 属性，UAX #29）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum GraphemeClusterBreak {
    /// 短名 `XX`。
    Other = 0,
    /// 短名 `CN`。
    Control = 1,
    /// 短名 `CR`。
    CR = 2,
    /// 短名 `EX`。
    Extend = 3,
    /// 短名 `L`。
    L = 4,
    /// 短名 `LF`。
    LF = 5,
    /// 短名 `LV`。
    LV = 6,
    /// 短名 `LVT`。
    LVT = 7,
    /// 短名 `PP`。
    Prepend = 8,
    /// 短名 `RI`。
    Regional_Indicator = 9,
    /// 短名 `SM`。
    SpacingMark = 10,
    /// 短名 `T`。
    T = 11,
    /// 短名 `V`。
    V = 12,
    /// 短名 `ZWJ`。
    ZWJ = 13,
}

impl GraphemeClusterBreak {
    /// 全部取值，按序号。
    pub const ALL: [Self; 14] = [
        Self::Other,
        Self::Control,
        Self::CR,
        Self::Extend,
        Self::L,
        Self::LF,
        Self::LV,
        Self::LVT,
        Self::Prepend,
        Self::Regional_Indicator,
        Self::SpacingMark,
        Self::T,
        Self::V,
        Self::ZWJ,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 14] = ["XX", "CN", "CR", "EX", "L", "LF", "LV", "LVT", "PP", "RI", "SM", "T", "V", "ZWJ"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 14] = ["Other", "Control", "CR", "Extend", "L", "LF", "LV", "LVT", "Prepend", "Regional_Indicator", "SpacingMark", "T", "V", "ZWJ"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 词类别（`Word_Break` 属性，UAX #29）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum WordBreak {
    /// 短名 `XX`。
    Other = 0,
    /// 短名 `CR`。
    CR = 1,
    /// 短名 `DQ`。
    Double_Quote = 2,
    /// 短名 `EX`。
    ExtendNumLet = 3,
    /// 短名 `Extend`。
    Extend = 4,
    /// 短名 `FO`。
    Format = 5,
    /// 短名 `HL`。
    Hebrew_Letter = 6,
    /// 短名 `KA`。
    Katakana = 7,
    /// 短名 `LE`。
    ALetter = 8,
    /// 短名 `LF`。
    LF = 9,
    /// 短名 `MB`。
    MidNumLet = 10,
    /// 短名 `ML`。
    MidLetter = 11,
    /// 短名 `MN`。
    MidNum = 12,
    /// 短名 `NL`。
    Newline = 13,
    /// 短名 `NU`。
    Numeric = 14,
    /// 短名 `RI`。
    Regional_Indicator = 15,
    /// 短名 `SQ`。
    Single_Quote = 16,
    /// 短名 `WSegSpace`。
    WSegSpace = 17,
    /// 短名 `ZWJ`。
    ZWJ = 18,
}

impl WordBreak {
    /// 全部取值，按序号。
    pub const ALL: [Self; 19] = [
        Self::Other,
        Self::CR,
        Self::Double_Quote,
        Self::ExtendNumLet,
        Self::Extend,
        Self::Format,
        Self::Hebrew_Letter,
        Self::Katakana,
        Self::ALetter,
        Self::LF,
        Self::MidNumLet,
        Self::MidLetter,
        Self::MidNum,
        Self::Newline,
        Self::Numeric,
        Self::Regional_Indicator,
        Self::Single_Quote,
        Self::WSegSpace,
        Self::ZWJ,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 19] = ["XX", "CR", "DQ", "EX", "Extend", "FO", "HL", "KA", "LE", "LF", "MB", "ML", "MN", "NL", "NU", "RI", "SQ", "WSegSpace", "ZWJ"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 19] = ["Other", "CR", "Double_Quote", "ExtendNumLet", "Extend", "Format", "Hebrew_Letter", "Katakana", "ALetter", "LF", "MidNumLet", "MidLetter", "MidNum", "Newline", "Numeric", "Regional_Indicator", "Single_Quote", "WSegSpace", "ZWJ"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 连接类型（`Joining_Type` 属性）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum JoiningType {
    /// 短名 `U`。
    Non_Joining = 0,
    /// 短名 `C`。
    Join_Causing = 1,
    /// 短名 `D`。
    Dual_Joining = 2,
    /// 短名 `L`。
    Left_Joining = 3,
    /// 短名 `R`。
    Right_Joining = 4,
    /// 短名 `T`。
    Transparent = 5,
}

impl JoiningType {
    /// 全部取值，按序号。
    pub const ALL: [Self; 6] = [
        Self::Non_Joining,
        Self::Join_Causing,
        Self::Dual_Joining,
        Self::Left_Joining,
        Self::Right_Joining,
        Self::Transparent,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 6] = ["U", "C", "D", "L", "R", "T"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 6] = ["Non_Joining", "Join_Causing", "Dual_Joining", "Left_Joining", "Right_Joining", "Transparent"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 连接组（`Joining_Group` 属性）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum JoiningGroup {
    /// 短名 `No_Joining_Group`。
    No_Joining_Group = 0,
    /// 短名 `African_Feh`。
    African_Feh = 1,
    /// 短名 `African_Noon`。
    African_Noon = 2,
    /// 短名 `African_Qaf`。
    African_Qaf = 3,
    /// 短名 `Ain`。
    Ain = 4,
    /// 短名 `Alaph`。
    Alaph = 5,
    /// 短名 `Alef`。
    Alef = 6,
    /// 短名 `Beh`。
    Beh = 7,
    /// 短名 `Beth`。
    Beth = 8,
    /// 短名 `Burushaski_Yeh_Barree`。
    Burushaski_Yeh_Barree = 9,
    /// 短名 `Crown_Ain`。
    Crown_Ain = 10,
    /// 短名 `Crown_Beh`。
    Crown_Beh = 11,
    /// 短名 `Crown_Feh`。
    Crown_Feh = 12,
    /// 短名 `Crown_Hah`。
    Crown_Hah = 13,
    /// 短名 `Crown_Heh`。
    Crown_Heh = 14,
    /// 短名 `Crown_Kaf`。
    Crown_Kaf = 15,
    /// 短名 `Crown_Meem`。
    Crown_Meem = 16,
    /// 短名 `Crown_Sad`。
    Crown_Sad = 17,
    /// 短名 `Crown_Seen`。
    Crown_Seen = 18,
    /// 短名 `Crown_Tah`。
    Crown_Tah = 19,
    /// 短名 `Dal`。
    Dal = 20,
    /// 短名 `Dalath_Rish`。
    Dalath_Rish = 21,
    /// 短名 `E`。
    E = 22,
    /// 短名 `Farsi_Yeh`。
    Farsi_Yeh = 23,
    /// 短名 `Fe`。
    Fe = 24,
    /// 短名 `Feh`。
    Feh = 25,
    /// 短名 `Final_Semkath`。
    Final_Semkath = 26,
    /// 短名 `Gaf`。
    Gaf = 27,
    /// 短名 `Gamal`。
    Gamal = 28,
    /// 短名 `Hah`。
    Hah = 29,
    /// 短名 `Hanifi_Rohingya_Kinna_Ya`。
    Hanifi_Rohingya_Kinna_Ya = 30,
    /// 短名 `Hanifi_Rohingya_Pa`。
    Hanifi_Rohingya_Pa = 31,
    /// 短名 `He`。
    He = 32,
    /// 短名 `Heh`。
    Heh = 33,
    /// 短名 `Heh_Goal`。
    Heh_Goal = 34,
    /// 短名 `Heth`。
    Heth = 35,
    /// 短名 `Kaf`。
    Kaf = 36,
    /// 短名 `Kaph`。
    Kaph = 37,
    /// 短名 `Kashmiri_Yeh`。
    Kashmiri_Yeh = 38,
    /// 短名 `Khaph`。
    Khaph = 39,
    /// 短名 `Knotted_Heh`。
    Knotted_Heh = 40,
    /// 短名 `Lam`。
    Lam = 41,
    /// 短名 `Lamadh`。
    Lamadh = 42,
    /// 短名 `Malayalam_Bha`。
    Malayalam_Bha = 43,
    /// 短名 `Malayalam_Ja`。
    Malayalam_Ja = 44,
    /// 短名 `Malayalam_Lla`。
    Malayalam_Lla = 45,
    /// 短名 `Malayalam_Llla`。
    Malayalam_Llla = 46,
    /// 短名 `Malayalam_Nga`。
    Malayalam_Nga = 47,
    /// 短名 `Malayalam_Nna`。
    Malayalam_Nna = 48,
    /// 短名 `Malayalam_Nnna`。
    Malayalam_Nnna = 49,
    /// 短名 `Malayalam_Nya`。
    Malayalam_Nya = 50,
    /// 短名 `Malayalam_Ra`。
    Malayalam_Ra = 51,
    /// 短名 `Malayalam_Ssa`。
    Malayalam_Ssa = 52,
    /// 短名 `Malayalam_Tta`。
    Malayalam_Tta = 53,
    /// 短名 `Manichaean_Aleph`。
    Manichaean_Aleph = 54,
    /// 短名 `Manichaean_Ayin`。
    Manichaean_Ayin = 55,
    /// 短名 `Manichaean_Beth`。
    Manichaean_Beth = 56,
    /// 短名 `Manichaean_Daleth`。
    Manichaean_Daleth = 57,
    /// 短名 `Manichaean_Dhamedh`。
    Manichaean_Dhamedh = 58,
    /// 短名 `Manichaean_Five`。
    Manichaean_Five = 59,
    /// 短名 `Manichaean_Gimel`。
    Manichaean_Gimel = 60,
    /// 短名 `Manichaean_Heth`。
    Manichaean_Heth = 61,
    /// 短名 `Manichaean_Hundred`。
    Manichaean_Hundred = 62,
    /// 短名 `Manichaean_Kaph`。
    Manichaean_Kaph = 63,
    /// 短名 `Manichaean_Lamedh`。
    Manichaean_Lamedh = 64,
    /// 短名 `Manichaean_Mem`。
    Manichaean_Mem = 65,
    /// 短名 `Manichaean_Nun`。
    Manichaean_Nun = 66,
    /// 短名 `Manichaean_One`。
    Manichaean_One = 67,
    /// 短名 `Manichaean_Pe`。
    Manichaean_Pe = 68,
    /// 短名 `Manichaean_Qoph`。
    Manichaean_Qoph = 69,
    /// 短名 `Manichaean_Resh`。
    Manichaean_Resh = 70,
    /// 短名 `Manichaean_Sadhe`。
    Manichaean_Sadhe = 71,
    /// 短名 `Manichaean_Samekh`。
    Manichaean_Samekh = 72,
    /// 短名 `Manichaean_Taw`。
    Manichaean_Taw = 73,
    /// 短名 `Manichaean_Ten`。
    Manichaean_Ten = 74,
    /// 短名 `Manichaean_Teth`。
    Manichaean_Teth = 75,
    /// 短名 `Manichaean_Thamedh`。
    Manichaean_Thamedh = 76,
    /// 短名 `Manichaean_Twenty`。
    Manichaean_Twenty = 77,
    /// 短名 `Manichaean_Waw`。
    Manichaean_Waw = 78,
    /// 短名 `Manichaean_Yodh`。
    Manichaean_Yodh = 79,
    /// 短名 `Manichaean_Zayin`。
    Manichaean_Zayin = 80,
    /// 短名 `Meem`。
    Meem = 81,
    /// 短名 `Mim`。
    Mim = 82,
    /// 短名 `Noon`。
    Noon = 83,
    /// 短名 `Nun`。
    Nun = 84,
    /// 短名 `Nya`。
    Nya = 85,
    /// 短名 `Pe`。
    Pe = 86,
    /// 短名 `Qaf`。
    Qaf = 87,
    /// 短名 `Qaph`。
    Qaph = 88,
    /// 短名 `Reh`。
    Reh = 89,
    /// 短名 `Reversed_Pe`。
    Reversed_Pe = 90,
    /// 短名 `Rohingya_Yeh`。
    Rohingya_Yeh = 91,
    /// 短名 `Sad`。
    Sad = 92,
    /// 短名 `Sadhe`。
    Sadhe = 93,
    /// 短名 `Seen`。
    Seen = 94,
    /// 短名 `Semkath`。
    Semkath = 95,
    /// 短名 `Shin`。
    Shin = 96,
    /// 短名 `Straight_Waw`。
    Straight_Waw = 97,
    /// 短名 `Swash_Kaf`。
    Swash_Kaf = 98,
    /// 短名 `Syriac_Waw`。
    Syriac_Waw = 99,
    /// 短名 `Tah`。
    Tah = 100,
    /// 短名 `Taw`。
    Taw = 101,
    /// 短名 `Teh_Marbuta`。
    Teh_Marbuta = 102,
    /// 短名 `Teh_Marbuta_Goal`。
    Teh_Marbuta_Goal = 103,
    /// 短名 `Teth`。
    Teth = 104,
    /// 短名 `Thin_Noon`。
    Thin_Noon = 105,
    /// 短名 `Thin_Yeh`。
    Thin_Yeh = 106,
    /// 短名 `Vertical_Tail`。
    Vertical_Tail = 107,
    /// 短名 `Waw`。
    Waw = 108,
    /// 短名 `Yeh`。
    Yeh = 109,
    /// 短名 `Yeh_Barree`。
    Yeh_Barree = 110,
    /// 短名 `Yeh_With_Tail`。
    Yeh_With_Tail = 111,
    /// 短名 `Yudh`。
    Yudh = 112,
    /// 短名 `Yudh_He`。
    Yudh_He = 113,
    /// 短名 `Zain`。
    Zain = 114,
    /// 短名 `Zhain`。
    Zhain = 115,
}

impl JoiningGroup {
    /// 全部取值，按序号。
    pub const ALL: [Self; 116] = [
        Self::No_Joining_Group,
        Self::African_Feh,
        Self::African_Noon,
        Self::African_Qaf,
        Self::Ain,
        Self::Alaph,
        Self::Alef,
        Self::Beh,
        Self::Beth,
        Self::Burushaski_Yeh_Barree,
        Self::Crown_Ain,
        Self::Crown_Beh,
        Self::Crown_Feh,
        Self::Crown_Hah,
        Self::Crown_Heh,
        Self::Crown_Kaf,
        Self::Crown_Meem,
        Self::Crown_Sad,
        Self::Crown_Seen,
        Self::Crown_Tah,
        Self::Dal,
        Self::Dalath_Rish,
        Self::E,
        Self::Farsi_Yeh,
        Self::Fe,
        Self::Feh,
        Self::Final_Semkath,
        Self::Gaf,
        Self::Gamal,
        Self::Hah,
        Self::Hanifi_Rohingya_Kinna_Ya,
        Self::Hanifi_Rohingya_Pa,
        Self::He,
        Self::Heh,
        Self::Heh_Goal,
        Self::Heth,
        Self::Kaf,
        Self::Kaph,
        Self::Kashmiri_Yeh,
        Self::Khaph,
        Self::Knotted_Heh,
        Self::Lam,
        Self::Lamadh,
        Self::Malayalam_Bha,
        Self::Malayalam_Ja,
        Self::Malayalam_Lla,
        Self::Malayalam_Llla,
        Self::Malayalam_Nga,
        Self::Malayalam_Nna,
        Self::Malayalam_Nnna,
        Self::Malayalam_Nya,
        Self::Malayalam_Ra,
        Self::Malayalam_Ssa,
        Self::Malayalam_Tta,
        Self::Manichaean_Aleph,
        Self::Manichaean_Ayin,
        Self::Manichaean_Beth,
        Self::Manichaean_Daleth,
        Self::Manichaean_Dhamedh,
        Self::Manichaean_Five,
        Self::Manichaean_Gimel,
        Self::Manichaean_Heth,
        Self::Manichaean_Hundred,
        Self::Manichaean_Kaph,
        Self::Manichaean_Lamedh,
        Self::Manichaean_Mem,
        Self::Manichaean_Nun,
        Self::Manichaean_One,
        Self::Manichaean_Pe,
        Self::Manichaean_Qoph,
        Self::Manichaean_Resh,
        Self::Manichaean_Sadhe,
        Self::Manichaean_Samekh,
        Self::Manichaean_Taw,
        Self::Manichaean_Ten,
        Self::Manichaean_Teth,
        Self::Manichaean_Thamedh,
        Self::Manichaean_Twenty,
        Self::Manichaean_Waw,
        Self::Manichaean_Yodh,
        Self::Manichaean_Zayin,
        Self::Meem,
        Self::Mim,
        Self::Noon,
        Self::Nun,
        Self::Nya,
        Self::Pe,
        Self::Qaf,
        Self::Qaph,
        Self::Reh,
        Self::Reversed_Pe,
        Self::Rohingya_Yeh,
        Self::Sad,
        Self::Sadhe,
        Self::Seen,
        Self::Semkath,
        Self::Shin,
        Self::Straight_Waw,
        Self::Swash_Kaf,
        Self::Syriac_Waw,
        Self::Tah,
        Self::Taw,
        Self::Teh_Marbuta,
        Self::Teh_Marbuta_Goal,
        Self::Teth,
        Self::Thin_Noon,
        Self::Thin_Yeh,
        Self::Vertical_Tail,
        Self::Waw,
        Self::Yeh,
        Self::Yeh_Barree,
        Self::Yeh_With_Tail,
        Self::Yudh,
        Self::Yudh_He,
        Self::Zain,
        Self::Zhain,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 116] = ["No_Joining_Group", "African_Feh", "African_Noon", "African_Qaf", "Ain", "Alaph", "Alef", "Beh", "Beth", "Burushaski_Yeh_Barree", "Crown_Ain", "Crown_Beh", "Crown_Feh", "Crown_Hah", "Crown_Heh", "Crown_Kaf", "Crown_Meem", "Crown_Sad", "Crown_Seen", "Crown_Tah", "Dal", "Dalath_Rish", "E", "Farsi_Yeh", "Fe", "Feh", "Final_Semkath", "Gaf", "Gamal", "Hah", "Hanifi_Rohingya_Kinna_Ya", "Hanifi_Rohingya_Pa", "He", "Heh", "Heh_Goal", "Heth", "Kaf", "Kaph", "Kashmiri_Yeh", "Khaph", "Knotted_Heh", "Lam", "Lamadh", "Malayalam_Bha", "Malayalam_Ja", "Malayalam_Lla", "Malayalam_Llla", "Malayalam_Nga", "Malayalam_Nna", "Malayalam_Nnna", "Malayalam_Nya", "Malayalam_Ra", "Malayalam_Ssa", "Malayalam_Tta", "Manichaean_Aleph", "Manichaean_Ayin", "Manichaean_Beth", "Manichaean_Daleth", "Manichaean_Dhamedh", "Manichaean_Five", "Manichaean_Gimel", "Manichaean_Heth", "Manichaean_Hundred", "Manichaean_Kaph", "Manichaean_Lamedh", "Manichaean_Mem", "Manichaean_Nun", "Manichaean_One", "Manichaean_Pe", "Manichaean_Qoph", "Manichaean_Resh", "Manichaean_Sadhe", "Manichaean_Samekh", "Manichaean_Taw", "Manichaean_Ten", "Manichaean_Teth", "Manichaean_Thamedh", "Manichaean_Twenty", "Manichaean_Waw", "Manichaean_Yodh", "Manichaean_Zayin", "Meem", "Mim", "Noon", "Nun", "Nya", "Pe", "Qaf", "Qaph", "Reh", "Reversed_Pe", "Rohingya_Yeh", "Sad", "Sadhe", "Seen", "Semkath", "Shin", "Straight_Waw", "Swash_Kaf", "Syriac_Waw", "Tah", "Taw", "Teh_Marbuta", "Teh_Marbuta_Goal", "Teth", "Thin_Noon", "Thin_Yeh", "Vertical_Tail", "Waw", "Yeh", "Yeh_Barree", "Yeh_With_Tail", "Yudh", "Yudh_He", "Zain", "Zhain"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 116] = ["No_Joining_Group", "African_Feh", "African_Noon", "African_Qaf", "Ain", "Alaph", "Alef", "Beh", "Beth", "Burushaski_Yeh_Barree", "Crown_Ain", "Crown_Beh", "Crown_Feh", "Crown_Hah", "Crown_Heh", "Crown_Kaf", "Crown_Meem", "Crown_Sad", "Crown_Seen", "Crown_Tah", "Dal", "Dalath_Rish", "E", "Farsi_Yeh", "Fe", "Feh", "Final_Semkath", "Gaf", "Gamal", "Hah", "Hanifi_Rohingya_Kinna_Ya", "Hanifi_Rohingya_Pa", "He", "Heh", "Heh_Goal", "Heth", "Kaf", "Kaph", "Kashmiri_Yeh", "Khaph", "Knotted_Heh", "Lam", "Lamadh", "Malayalam_Bha", "Malayalam_Ja", "Malayalam_Lla", "Malayalam_Llla", "Malayalam_Nga", "Malayalam_Nna", "Malayalam_Nnna", "Malayalam_Nya", "Malayalam_Ra", "Malayalam_Ssa", "Malayalam_Tta", "Manichaean_Aleph", "Manichaean_Ayin", "Manichaean_Beth", "Manichaean_Daleth", "Manichaean_Dhamedh", "Manichaean_Five", "Manichaean_Gimel", "Manichaean_Heth", "Manichaean_Hundred", "Manichaean_Kaph", "Manichaean_Lamedh", "Manichaean_Mem", "Manichaean_Nun", "Manichaean_One", "Manichaean_Pe", "Manichaean_Qoph", "Manichaean_Resh", "Manichaean_Sadhe", "Manichaean_Samekh", "Manichaean_Taw", "Manichaean_Ten", "Manichaean_Teth", "Manichaean_Thamedh", "Manichaean_Twenty", "Manichaean_Waw", "Manichaean_Yodh", "Manichaean_Zayin", "Meem", "Mim", "Noon", "Nun", "Nya", "Pe", "Qaf", "Qaph", "Reh", "Reversed_Pe", "Rohingya_Yeh", "Sad", "Sadhe", "Seen", "Semkath", "Shin", "Straight_Waw", "Swash_Kaf", "Syriac_Waw", "Tah", "Taw", "Teh_Marbuta", "Teh_Marbuta_Goal", "Teth", "Thin_Noon", "Thin_Yeh", "Vertical_Tail", "Waw", "Yeh", "Yeh_Barree", "Yeh_With_Tail", "Yudh", "Yudh_He", "Zain", "Zhain"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 连写断开类别（`Indic_Conjunct_Break` 属性，字素簇规则 GB9c 用）；序号＝表里的值，0 是缺省值。变体名照 PropertyValueAliases.txt 的长名原样，查规范时对得上。
#[allow(non_camel_case_types)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum IndicConjunctBreak {
    /// 短名 `None`。
    None = 0,
    /// 短名 `Consonant`。
    Consonant = 1,
    /// 短名 `Extend`。
    Extend = 2,
    /// 短名 `Linker`。
    Linker = 3,
}

impl IndicConjunctBreak {
    /// 全部取值，按序号。
    pub const ALL: [Self; 4] = [
        Self::None,
        Self::Consonant,
        Self::Extend,
        Self::Linker,
    ];
    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 4] = ["None", "Consonant", "Extend", "Linker"];
    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 4] = ["None", "Consonant", "Extend", "Linker"];
    /// 按序号取值；越界返 `None`。
    pub fn from_index(i: u8) -> Option<Self> {
        Self::ALL.get(i as usize).copied()
    }
    /// 短名。
    pub fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }
    /// 长名。
    pub fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }
}

/// 一个码点的规范分解最多摊成几个码点——带三个记号的希腊字母四个最长（U+1F82 到 U+1FAF 三十六个），谚文音节三个；
/// n 个字符的规范分解至多 n 乘这个数。
pub const NFD_MAX_EXPANSION: usize = 4;

/// 一张表的登记项。
#[derive(Clone, Copy)]
pub struct TableEntry {
    /// 表名，也是文件名去掉 `.bin`。
    pub name: &'static str,
    /// 表的字节。
    pub bytes: &'static [u8],
    /// 表字节的 FNV-1a 64 指纹（生成时算的）。
    pub fnv1a64: u64,
}

/// 全部表。
pub const TABLES: [TableEntry; 22] = [
    TableEntry { name: "bidi_class", bytes: BIDI_CLASS, fnv1a64: 0xdb1d4edd824084e3 },
    TableEntry { name: "general_category", bytes: GENERAL_CATEGORY, fnv1a64: 0x01216d51ea5dd4e9 },
    TableEntry { name: "ccc", bytes: CCC, fnv1a64: 0xb5fe9c87f655f4f4 },
    TableEntry { name: "line_break", bytes: LINE_BREAK, fnv1a64: 0xfb67001f53d9b3e2 },
    TableEntry { name: "east_asian_width", bytes: EAST_ASIAN_WIDTH, fnv1a64: 0x158c7cc663160bc8 },
    TableEntry { name: "script", bytes: SCRIPT, fnv1a64: 0x131dee24d3dff5f0 },
    TableEntry { name: "grapheme_cluster_break", bytes: GRAPHEME_CLUSTER_BREAK, fnv1a64: 0x175e6a9d2d2bb502 },
    TableEntry { name: "word_break", bytes: WORD_BREAK, fnv1a64: 0x4b7b60556bb5f3f8 },
    TableEntry { name: "joining_type", bytes: JOINING_TYPE, fnv1a64: 0xbcc7ad99e40626a5 },
    TableEntry { name: "joining_group", bytes: JOINING_GROUP, fnv1a64: 0x498d397dcea52983 },
    TableEntry { name: "incb", bytes: INCB, fnv1a64: 0xc0364e68212797a0 },
    TableEntry { name: "bidi_mirrored", bytes: BIDI_MIRRORED, fnv1a64: 0x2260b13131013ac8 },
    TableEntry { name: "extended_pictographic", bytes: EXTENDED_PICTOGRAPHIC, fnv1a64: 0x33ab3abaacbef16a },
    TableEntry { name: "emoji_presentation", bytes: EMOJI_PRESENTATION, fnv1a64: 0x57da78ce3be9a521 },
    TableEntry { name: "default_ignorable", bytes: DEFAULT_IGNORABLE, fnv1a64: 0x3f0758e6c70b5283 },
    TableEntry { name: "composition_exclusion", bytes: COMPOSITION_EXCLUSION, fnv1a64: 0x7084f69f6a5ef8d1 },
    TableEntry { name: "simple_case", bytes: SIMPLE_CASE, fnv1a64: 0x2bca7e9e8876d9f0 },
    TableEntry { name: "canonical_decomposition", bytes: CANONICAL_DECOMPOSITION, fnv1a64: 0xa1851ef64454afdc },
    TableEntry { name: "canonical_decomposition_pool", bytes: CANONICAL_DECOMPOSITION_POOL, fnv1a64: 0x60065529c1e41a7a },
    TableEntry { name: "bidi_brackets", bytes: BIDI_BRACKETS, fnv1a64: 0x7fa520f8c63fe392 },
    TableEntry { name: "bidi_mirroring", bytes: BIDI_MIRRORING, fnv1a64: 0xd86a58d43f4043fc },
    TableEntry { name: "composition", bytes: COMPOSITION, fnv1a64: 0xc8029eb4842361e5 },
];

/// 全部表的字节数。
pub const TABLE_BYTES: usize = 290438;
