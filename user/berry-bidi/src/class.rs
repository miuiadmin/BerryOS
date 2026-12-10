//! 双向类别与逐字符属性。

/// 双向类别（UAX #9 表 2 的二十三种）。变体名用规范的短名；声明次序就是数据表里的值序号
/// （`tools/genucd.py` 的次序表跟这里的 [`BidiClass::SHORT_NAMES`]、[`BidiClass::LONG_NAMES`] 对拍）。
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum BidiClass {
    /// 左到右的字母。
    L = 0,
    /// 右到左的字母。
    R = 1,
    /// 欧洲数字。
    EN = 2,
    /// 欧洲数字分隔符（加号、减号）。
    ES = 3,
    /// 欧洲数字终结符（货币符号、度号）。
    ET = 4,
    /// 阿拉伯数字（阿拉伯—印度数字）。
    AN = 5,
    /// 共同分隔符（逗号、冒号、斜杠）。
    CS = 6,
    /// 段落分隔符。
    B = 7,
    /// 段分隔符（制表符）。
    S = 8,
    /// 空白。
    WS = 9,
    /// 其他中性。
    ON = 10,
    /// 边界中性。
    BN = 11,
    /// 非间距记号。
    NSM = 12,
    /// 阿拉伯字母。
    AL = 13,
    /// 左到右覆盖。
    LRO = 14,
    /// 右到左覆盖。
    RLO = 15,
    /// 弹出方向格式。
    PDF = 16,
    /// 左到右嵌入。
    LRE = 17,
    /// 右到左嵌入。
    RLE = 18,
    /// 左到右隔离。
    LRI = 19,
    /// 右到左隔离。
    RLI = 20,
    /// 首强隔离。
    FSI = 21,
    /// 弹出方向隔离。
    PDI = 22,
}

impl BidiClass {
    /// 全部取值，按序号。
    pub const ALL: [BidiClass; 23] = [
        BidiClass::L, BidiClass::R, BidiClass::EN, BidiClass::ES, BidiClass::ET, BidiClass::AN, BidiClass::CS,
        BidiClass::B, BidiClass::S, BidiClass::WS, BidiClass::ON, BidiClass::BN, BidiClass::NSM, BidiClass::AL,
        BidiClass::LRO, BidiClass::RLO, BidiClass::PDF, BidiClass::LRE, BidiClass::RLE, BidiClass::LRI,
        BidiClass::RLI, BidiClass::FSI, BidiClass::PDI,
    ];

    /// 短名，下标＝序号。
    pub const SHORT_NAMES: [&'static str; 23] = [
        "L", "R", "EN", "ES", "ET", "AN", "CS", "B", "S", "WS", "ON", "BN", "NSM", "AL",
        "LRO", "RLO", "PDF", "LRE", "RLE", "LRI", "RLI", "FSI", "PDI",
    ];

    /// 长名，下标＝序号。
    pub const LONG_NAMES: [&'static str; 23] = [
        "Left_To_Right", "Right_To_Left", "European_Number", "European_Separator", "European_Terminator",
        "Arabic_Number", "Common_Separator", "Paragraph_Separator", "Segment_Separator", "White_Space",
        "Other_Neutral", "Boundary_Neutral", "Nonspacing_Mark", "Arabic_Letter", "Left_To_Right_Override",
        "Right_To_Left_Override", "Pop_Directional_Format", "Left_To_Right_Embedding", "Right_To_Left_Embedding",
        "Left_To_Right_Isolate", "Right_To_Left_Isolate", "First_Strong_Isolate", "Pop_Directional_Isolate",
    ];

    /// 按序号取值；越界返 `None`。
    pub const fn from_index(i: u8) -> Option<BidiClass> {
        if (i as usize) < Self::ALL.len() {
            Some(Self::ALL[i as usize])
        } else {
            None
        }
    }

    /// 短名。
    pub const fn short_name(self) -> &'static str {
        Self::SHORT_NAMES[self as usize]
    }

    /// 长名。
    pub const fn long_name(self) -> &'static str {
        Self::LONG_NAMES[self as usize]
    }

    /// 是不是隔离发起符（`LRI`、`RLI`、`FSI`；BD8）。
    pub const fn is_isolate_initiator(self) -> bool {
        matches!(self, BidiClass::LRI | BidiClass::RLI | BidiClass::FSI)
    }

    /// 是不是强类型（`L`、`R`、`AL`）。
    pub const fn is_strong(self) -> bool {
        matches!(self, BidiClass::L | BidiClass::R | BidiClass::AL)
    }

    /// 是不是 X9 撤掉的字符（嵌入发起符、`PDF`、`BN`）。
    pub const fn is_x9_removed(self) -> bool {
        matches!(self, BidiClass::LRE | BidiClass::RLE | BidiClass::LRO | BidiClass::RLO | BidiClass::PDF | BidiClass::BN)
    }

    /// 是不是中性或隔离格式字符（`B`、`S`、`WS`、`ON`、隔离发起符、`PDI`；表 3 的 NI）。
    pub const fn is_neutral_or_isolate(self) -> bool {
        matches!(
            self,
            BidiClass::B | BidiClass::S | BidiClass::WS | BidiClass::ON | BidiClass::LRI | BidiClass::RLI
                | BidiClass::FSI | BidiClass::PDI
        )
    }

    /// 是不是空白或隔离格式字符（L1 的两类）。
    pub const fn is_ws_or_isolate(self) -> bool {
        matches!(self, BidiClass::WS | BidiClass::LRI | BidiClass::RLI | BidiClass::FSI | BidiClass::PDI)
    }
}

/// 配对括号（`Bidi_Paired_Bracket` 与 `Bidi_Paired_Bracket_Type` 两个属性）；带的是另一半的码点。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bracket {
    /// 不是配对括号。
    None,
    /// 左括号，带配对的右括号码点。
    Open(u32),
    /// 右括号，带配对的左括号码点。
    Close(u32),
}

/// 一个字符的双向属性，由数据面递进来。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CharProps {
    /// 码点。
    pub cp: char,
    /// 双向类别。
    pub class: BidiClass,
    /// 配对括号。
    pub bracket: Bracket,
}

impl CharProps {
    /// 只有类别、没有括号的属性。
    pub const fn new(cp: char, class: BidiClass) -> CharProps {
        CharProps { cp, class, bracket: Bracket::None }
    }
}

/// 字符属性来源：算法不认字符数据库，属性从这里逐个问。
pub trait PropSource {
    /// 一个字符的属性。
    fn props(&mut self, c: char) -> CharProps;
}

impl<F: FnMut(char) -> CharProps> PropSource for F {
    fn props(&mut self, c: char) -> CharProps {
        self(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_the_table_order() {
        for (i, class) in BidiClass::ALL.iter().enumerate() {
            assert_eq!(class.short_name(), BidiClass::SHORT_NAMES[i]);
            assert_eq!(class.long_name(), BidiClass::LONG_NAMES[i]);
            assert_eq!(BidiClass::from_index(i as u8), Some(*class));
            assert_eq!(*class as u8, i as u8);
        }
        assert_eq!(BidiClass::from_index(23), None);
        assert_eq!(BidiClass::from_index(255), None);
    }

    #[test]
    fn predicates() {
        for class in BidiClass::ALL {
            let short = class.short_name();
            assert_eq!(class.is_isolate_initiator(), matches!(short, "LRI" | "RLI" | "FSI"), "{short}");
            assert_eq!(class.is_strong(), matches!(short, "L" | "R" | "AL"), "{short}");
            assert_eq!(class.is_x9_removed(), matches!(short, "LRE" | "RLE" | "LRO" | "RLO" | "PDF" | "BN"), "{short}");
            assert_eq!(
                class.is_neutral_or_isolate(),
                matches!(short, "B" | "S" | "WS" | "ON" | "FSI" | "LRI" | "RLI" | "PDI"),
                "{short}"
            );
            assert_eq!(class.is_ws_or_isolate(), matches!(short, "WS" | "FSI" | "LRI" | "RLI" | "PDI"), "{short}");
        }
    }

    #[test]
    fn closure_is_a_source() {
        let mut src = |c: char| CharProps::new(c, if c.is_ascii_digit() { BidiClass::EN } else { BidiClass::L });
        assert_eq!(src.props('7').class, BidiClass::EN);
        assert_eq!(src.props('a').class, BidiClass::L);
    }
}
