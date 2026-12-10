//! 字素簇边界：UAX #29 第 3 节的扩展字素簇，规则 GB1 到 GB999。游标只记五个量，零分配、零依赖；
//! 从头到尾每个字符喂一次，问它前面是不是边界。验收 = 官方 `GraphemeBreakTest.txt`。

use crate::props::{grapheme_cluster_break, indic_conjunct_break, is_extended_pictographic};
use crate::tables::{GraphemeClusterBreak as Gcb, IndicConjunctBreak as Incb};

/// 字素簇游标。
#[derive(Clone, Copy, Debug)]
pub struct GraphemeCursor {
    /// 上一个字符的字素簇类别；还没喂过字符时是 `None`。
    last: Option<Gcb>,
    /// 往前连续的地区指示符个数（规则 GB12、GB13 数奇偶）。
    regional: u32,
    /// 到上一个字符为止的结尾是「扩展象形 延伸符*」（规则 GB11 前半截的形状）。
    pictographic: bool,
    /// 到上一个字符为止的结尾是「扩展象形 延伸符* 零宽连接符」（规则 GB11 的整个左边）。两个零宽连接符相连就不成立——
    /// 零宽连接符不算延伸符。
    zwj_after_pictographic: bool,
    /// 本簇尾部是连写连接符、后面只跟了连写延伸符（规则 GB9c）。
    after_linker: bool,
}

impl Default for GraphemeCursor {
    fn default() -> Self {
        Self::new()
    }
}

impl GraphemeCursor {
    /// 开头。
    pub const fn new() -> Self {
        GraphemeCursor { last: None, regional: 0, pictographic: false, zwj_after_pictographic: false, after_linker: false }
    }

    /// 喂下一个字符；返回它前面是不是字素簇边界。
    pub fn push(&mut self, c: char) -> bool {
        let class = grapheme_cluster_break(c);
        let boundary = self.is_boundary(c, class);
        let incb = indic_conjunct_break(c);
        if boundary {
            self.regional = u32::from(class == Gcb::Regional_Indicator);
            self.pictographic = is_extended_pictographic(c);
            self.zwj_after_pictographic = false;
            self.after_linker = incb == Incb::Linker;
        } else {
            if class == Gcb::Regional_Indicator {
                self.regional += 1;
            } else {
                self.regional = 0;
            }
            match class {
                // 延伸符接在「扩展象形 延伸符*」后面还是那个形状；接在零宽连接符后面，连接符就不再是最后一个字符。
                // 延伸符自己不会是扩展象形（官方数据里两族不相交，下面的测试钉着），所以这里不动 `pictographic`。
                Gcb::Extend => self.zwj_after_pictographic = false,
                Gcb::ZWJ => {
                    self.zwj_after_pictographic = self.pictographic;
                    self.pictographic = false;
                }
                _ => {
                    self.pictographic = is_extended_pictographic(c);
                    self.zwj_after_pictographic = false;
                }
            }
            if incb == Incb::Linker {
                self.after_linker = true;
            } else if incb != Incb::Extend {
                self.after_linker = false;
            }
        }
        self.last = Some(class);
        boundary
    }

    fn is_boundary(&self, c: char, class: Gcb) -> bool {
        // GB1：开头。
        let Some(last) = self.last else { return true };
        // GB3、GB4：CR 后面跟 LF 不断，其余控制符前后都断。
        match last {
            Gcb::CR => return class != Gcb::LF,
            Gcb::Control | Gcb::LF => return true,
            _ => {}
        }
        if matches!(class, Gcb::Control | Gcb::CR | Gcb::LF) {
            return true; // GB5
        }
        // GB6 到 GB8：谚文与连写序列。
        let joined = match last {
            Gcb::L => matches!(class, Gcb::L | Gcb::V | Gcb::LV | Gcb::LVT),
            Gcb::LV | Gcb::V => matches!(class, Gcb::V | Gcb::T),
            Gcb::LVT | Gcb::T => class == Gcb::T,
            _ => false,
        };
        if joined || matches!(class, Gcb::Extend | Gcb::ZWJ) {
            return false; // GB9
        }
        if class == Gcb::SpacingMark || last == Gcb::Prepend {
            return false; // GB9a、GB9b
        }
        if self.after_linker && indic_conjunct_break(c) == Incb::Consonant {
            return false; // GB9c
        }
        if self.zwj_after_pictographic && is_extended_pictographic(c) {
            return false; // GB11：扩展象形 延伸符* 零宽连接符 × 扩展象形
        }
        if last == Gcb::Regional_Indicator && class == Gcb::Regional_Indicator && self.regional % 2 == 1 {
            return false; // GB12、GB13
        }
        true // GB999
    }
}

/// `text` 每个字符前面是不是字素簇边界，依次写进 `out`；返回写下的个数（字符数与 `out` 的长度取小）。
pub fn boundaries(text: &str, out: &mut [bool]) -> usize {
    let mut cursor = GraphemeCursor::new();
    let mut n = 0usize;
    for c in text.chars() {
        let Some(slot) = out.get_mut(n) else { break };
        *slot = cursor.push(c);
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn splits(text: &str) -> Vec<usize> {
        let chars: Vec<char> = text.chars().collect();
        let mut marks = vec![false; chars.len()];
        boundaries(text, &mut marks);
        (0..chars.len()).filter(|&i| marks[i]).collect()
    }

    #[test]
    fn ascii_and_control() {
        assert_eq!(splits("ab"), [0, 1]);
        assert_eq!(splits(""), Vec::<usize>::new());
        assert_eq!(splits("a\r\nb"), [0, 1, 3], "CRLF 是一个字素簇");
        assert_eq!(splits("a\rb"), [0, 1, 2]);
    }

    #[test]
    fn marks_and_emoji() {
        assert_eq!(splits("e\u{301}\u{323}"), [0], "组合记号跟着基字符");
        assert_eq!(splits("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}"), [0], "家庭表情的零宽连接符序列");
        assert_eq!(splits("\u{1F1E8}\u{1F1F3}\u{1F1E8}"), [0, 2], "两面旗子各成一体，第三枚地区指示符另起");
        assert_eq!(splits("\u{1F600}\u{1F3FD}"), [0], "表情肤色修饰符");
        assert_eq!(splits("a\u{1F600}"), [0, 1]);
    }

    #[test]
    fn hangul() {
        assert_eq!(splits("\u{1100}\u{1161}\u{11A8}"), [0], "三个谚文字母拼成一个音节");
        assert_eq!(splits("\u{1100}\u{1100}\u{1161}"), [0], "两个声母加一个韵母也拼成一个音节");
        assert_eq!(splits("\u{AC00}\u{11A8}"), [0]);
        assert_eq!(splits("\u{AC01}\u{11A8}"), [0], "已有尾辅音的音节后面再来一个也不断");
    }

    #[test]
    fn indic_conjuncts() {
        // 天城文 क 软音符号 क：连写连接符前后都不断。
        assert_eq!(splits("\u{915}\u{94D}\u{915}"), [0]);
        assert_eq!(splits("\u{915}\u{94D}\u{200D}\u{915}"), [0], "中间隔个零宽连接符也不断");
        assert_eq!(splits("a\u{94D}\u{915}"), [0], "连接符前面的 a 不是辅音也不断：规则只看连接符");
        assert_eq!(splits("\u{915}\u{915}"), [0, 1], "没有连接符就各成一体");
    }

    // 官方 GraphemeBreakTest 里 GB11 只有三行，没有两个零宽连接符相连的；期望值同词边界那边，出自参照实现。
    #[test]
    fn gb11_needs_a_pictographic_right_before_the_joiner() {
        assert_eq!(splits("\u{1F476}\u{200D}\u{200D}\u{1F476}"), [0, 3], "两个零宽连接符相连");
        assert_eq!(splits("\u{1F476}\u{0301}\u{200D}\u{0301}\u{200D}\u{1F476}"), [0, 5], "两个零宽连接符之间隔着记号");
        assert_eq!(splits("\u{1F476}\u{200D}\u{0301}\u{1F476}"), [0, 3], "零宽连接符后面先来记号再来象形");
        assert_eq!(splits("\u{1F476}\u{200D}\u{1F476}\u{200D}\u{1F476}"), [0], "两条连写");
        assert_eq!(splits("\u{1F476}\u{200D}\u{200D}\u{0301}\u{1F476}"), [0, 4], "两个零宽连接符再来记号");
        assert_eq!(splits("A\u{200D}\u{1F476}"), [0, 2], "零宽连接符前面不是象形");
        assert_eq!(splits("\u{1F476}\u{0301}\u{200D}\u{200D}\u{1F476}"), [0, 4], "象形记号零宽连接符零宽连接符象形");
        assert_eq!(splits("\u{1F476}\u{200D}\u{0301}\u{200D}\u{1F476}"), [0, 4], "零宽连接符记号零宽连接符象形");
    }

    // 「到上一个字符为止结尾是扩展象形」这个量只在「其他」类别那一支里更新，靠的是官方数据里的一条事实：扩展象形的
    // 字素类别都是「其他」，延伸符、零宽连接符、间距记号里没有扩展象形。Unicode 哪一版破了这一条，这里先红，
    // GB11 的状态机到时再改。
    #[test]
    fn extended_pictographic_never_carries_another_grapheme_class() {
        for cp in 0..=0x10_FFFF {
            let Some(c) = char::from_u32(cp) else { continue };
            assert!(
                !is_extended_pictographic(c) || grapheme_cluster_break(c) == Gcb::Other,
                "U+{cp:04X} 既是扩展象形、字素类别又不是「其他」"
            );
        }
    }

    #[test]
    fn buffer_may_be_short() {
        let mut marks = [false; 2];
        assert_eq!(boundaries("abc", &mut marks), 2);
    }
}
