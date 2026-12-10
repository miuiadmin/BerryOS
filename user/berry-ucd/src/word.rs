//! 词边界：UAX #29 第 4 节的默认规则，WB1 到 WB999。零分配、零依赖。
//!
//! 有的规则要看夹心字符后面那一个（WB6、WB7b、WB12），所以判一个字符前面断不断，可能得等下一个字符到了才判得了。
//! WB7a（希伯来字母 撇号）反过来只看前面：撇号跟了希伯来字母、后面又不是字母时，它就是左语境，再来的谁都接不上。
//! 游标按次序把已判定的结果报给调用方递来的回调：最多欠一个字符，它后面跟来的被略过的字符只记个数，
//! 文本到头时 [`WordCursor::finish`] 结清。验收 = 官方 `WordBreakTest.txt`。

use core::fmt;

use crate::props::{is_extended_pictographic, word_break};
use crate::tables::WordBreak as Wb;

/// 调用方递来的缓冲不够长。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BufferTooShort;

impl fmt::Display for BufferTooShort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("词边界的缓冲不够长")
    }
}

impl core::error::Error for BufferTooShort {}

/// 规则里的 AHLetter：ALetter 或 Hebrew_Letter。
fn is_ah(class: Wb) -> bool {
    matches!(class, Wb::ALetter | Wb::Hebrew_Letter)
}

fn is_line_break(class: Wb) -> bool {
    matches!(class, Wb::Newline | Wb::CR | Wb::LF)
}

/// 规则 WB4 略过的字符：跟在起作用的字符后面时不算数，也不断。
fn is_ignored(class: Wb) -> bool {
    matches!(class, Wb::Extend | Wb::Format | Wb::ZWJ)
}

/// 规则 WB13a、WB13b 的两头：字母、数字、片假名与延伸符。
fn is_extending(class: Wb) -> bool {
    is_ah(class) || matches!(class, Wb::Numeric | Wb::Katakana | Wb::ExtendNumLet)
}

/// 夹心字符：判它前面断不断，要看它后面那一个。
fn is_mid(class: Wb) -> bool {
    matches!(class, Wb::MidLetter | Wb::MidNumLet | Wb::MidNum | Wb::Single_Quote | Wb::Double_Quote)
}

/// 词边界游标。
#[derive(Clone, Copy, Debug)]
pub struct WordCursor {
    /// 左语境：最近的起作用的字符的词类别；文本开头是 `None`。
    before: Option<Wb>,
    /// 左语境是换行类（Newline、CR、LF）：它后面一律断，只有 CR 后面跟 LF 不断（WB3、WB3b）。
    after_newline: bool,
    /// 往前连续的地区指示符个数（规则 WB15、WB16 数奇偶）。
    regional: u32,
    /// 上一个喂进来的字符就是零宽连接符（规则 WB3c 认的是它，不管它按 WB4 算不算数）。
    after_zwj: bool,
    /// 左语境之后跟来了被略过的字符：排在 WB4 前面的规则（WB3d）认的是紧挨着，就不成立了。
    after_ignored: bool,
    /// 等着向后看的那一个字符。
    pending: Option<char>,
    /// 等的时候跟在它后面的被略过的字符个数——它们前面都不断（WB4）。
    skipped: usize,
    /// 等的时候跟在它后面的被略过的字符里，最后那一个是不是零宽连接符（WB3c 认的是紧挨着的那个）。
    skipped_zwj: bool,
}

impl Default for WordCursor {
    fn default() -> Self {
        Self::new()
    }
}

impl WordCursor {
    /// 开头。
    pub const fn new() -> Self {
        WordCursor {
            before: None,
            after_newline: false,
            regional: 0,
            after_zwj: false,
            after_ignored: false,
            pending: None,
            skipped: 0,
            skipped_zwj: false,
        }
    }

    /// 喂下一个字符；到此为止判得了的边界（每个字符前面断不断）按字符次序报给 `out`。
    pub fn push(&mut self, c: char, out: &mut impl FnMut(bool)) {
        let class = word_break(c);
        if let Some(head) = self.pending {
            if is_ignored(class) {
                self.skipped += 1;
                self.skipped_zwj = class == Wb::ZWJ;
                return;
            }
            let decision = self.decide(head, Some(c));
            self.commit(head, decision, Some(c));
            out(decision);
            self.report_skipped(out);
            self.pending = None;
        }
        if is_mid(class) {
            self.pending = Some(c);
        } else {
            let decision = self.decide(c, None);
            self.commit(c, decision, None);
            out(decision);
        }
    }

    /// 文本到头：把还欠着的那个字符判掉，报法同 [`WordCursor::push`]。
    pub fn finish(&mut self, out: &mut impl FnMut(bool)) {
        if let Some(head) = self.pending.take() {
            let decision = self.decide(head, None);
            self.commit(head, decision, None);
            out(decision);
            self.report_skipped(out);
        }
    }

    /// 把等的时候攒下的被略过的字符报掉（它们前面都不断，WB4）。排在 WB4 前面的 WB3c 认的是紧挨着的字符，
    /// 所以记下最后那一个是不是零宽连接符。
    fn report_skipped(&mut self, out: &mut impl FnMut(bool)) {
        if self.skipped > 0 {
            for _ in 0..self.skipped {
                out(false);
            }
            self.after_zwj = self.skipped_zwj;
            self.skipped = 0;
            self.skipped_zwj = false;
        }
    }

    /// `cur` 前面是不是词边界；`next` 是它后面头一个起作用的字符，文本到头时是 `None`。
    fn decide(&self, cur: char, next: Option<char>) -> bool {
        let class = word_break(cur);
        // WB1：开头。
        let Some(before) = self.before else { return true };
        // WB3、WB3b：换行类之后一律断，只有 CR 后面跟 LF 不断。
        if self.after_newline {
            return !(before == Wb::CR && class == Wb::LF);
        }
        if is_line_break(class) {
            return true; // WB3a
        }
        // WB3c 排在 WB4 前面：零宽连接符后面的扩展象形不断，哪怕那个连接符按 WB4 本该略过。
        if is_extended_pictographic(cur) && self.after_zwj {
            return false;
        }
        if is_ignored(class) {
            return false; // WB4
        }
        let next_class = next.map(word_break);
        if before == Wb::WSegSpace && class == Wb::WSegSpace && !self.after_ignored {
            return false; // WB3d：只认紧挨着的两个
        }
        if is_ah(before) && is_ah(class) {
            return false; // WB5
        }
        if is_ah(before) && matches!(class, Wb::MidLetter | Wb::MidNumLet | Wb::Single_Quote) && next_class.is_some_and(is_ah) {
            return false; // WB6
        }
        // WB7、WB7c、WB11 不用单列：夹心字符跟在字母、数字后面不断开时左语境不变（见 commit），后面再来同类，
        // WB5、WB8 就接上了。
        if before == Wb::Hebrew_Letter && class == Wb::Single_Quote {
            return false; // WB7a
        }
        if before == Wb::Hebrew_Letter && class == Wb::Double_Quote && next_class == Some(Wb::Hebrew_Letter) {
            return false; // WB7b
        }
        if before == Wb::Numeric && class == Wb::Numeric {
            return false; // WB8
        }
        if is_ah(before) && class == Wb::Numeric {
            return false; // WB9
        }
        if before == Wb::Numeric && is_ah(class) {
            return false; // WB10
        }
        if before == Wb::Numeric && matches!(class, Wb::MidNum | Wb::MidNumLet | Wb::Single_Quote) && next_class == Some(Wb::Numeric) {
            return false; // WB12
        }
        if before == Wb::Katakana && class == Wb::Katakana {
            return false; // WB13
        }
        if is_extending(before) && class == Wb::ExtendNumLet {
            return false; // WB13a
        }
        if before == Wb::ExtendNumLet && is_extending(class) {
            return false; // WB13b
        }
        if before == Wb::Regional_Indicator && class == Wb::Regional_Indicator && self.regional % 2 == 1 {
            return false; // WB15、WB16
        }
        true // WB999
    }

    /// 把判完的字符记进左语境；`next` 是它后面头一个起作用的字符（文本到头时是 `None`）。
    fn commit(&mut self, c: char, decision: bool, next: Option<char>) {
        let class = word_break(c);
        if decision {
            self.before = Some(class);
            self.regional = u32::from(class == Wb::Regional_Indicator);
        } else if !is_ignored(class) {
            // 夹心字符跟在字母、数字后面不断开时（WB6、WB7b、WB12）：左语境留给前面那个字符，「字母 夹心 字母」
            // 的后半截才接得上。WB7a 不是这一种——它是两个字符的规则（希伯来字母 撇号），不看后面；撇号跟了
            // 希伯来字母、后面又不是字母时，左语境换成撇号自己，再来的谁都接不上。
            let only_wb7a = class == Wb::Single_Quote && self.before == Some(Wb::Hebrew_Letter) && !next.is_some_and(|c| is_ah(word_break(c)));
            if !is_mid(class) || only_wb7a {
                self.before = Some(class);
            }
            if class == Wb::Regional_Indicator {
                self.regional += 1;
            } else {
                self.regional = 0;
            }
        }
        // 被略过的字符只在跟着别的字符时才不动换行状态；它自己开了头（前面断开），就是新语境。
        if decision || !is_ignored(class) {
            self.after_newline = is_line_break(class);
        }
        self.after_zwj = class == Wb::ZWJ;
        self.after_ignored = !decision && is_ignored(class);
    }
}

/// `text` 每个字符前面是不是词边界，依次写进 `out`；返回字符数。`out` 至少备得下全部字符。
pub fn boundaries(text: &str, out: &mut [bool]) -> Result<usize, BufferTooShort> {
    let chars = text.chars().count();
    if out.len() < chars {
        return Err(BufferTooShort);
    }
    let mut cursor = WordCursor::new();
    let mut n = 0usize;
    let mut sink = |boundary: bool| {
        out[n] = boundary;
        n += 1;
    };
    for c in text.chars() {
        cursor.push(c, &mut sink);
    }
    cursor.finish(&mut sink);
    debug_assert_eq!(n, chars);
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把文本按词边界切开，用竖线标出。
    fn split(text: &str) -> String {
        let mut marks = vec![false; text.chars().count()];
        boundaries(text, &mut marks).unwrap();
        let mut out = String::new();
        for (c, &boundary) in text.chars().zip(&marks) {
            if boundary {
                out.push('|');
            }
            out.push(c);
        }
        out.push('|');
        out
    }

    #[test]
    fn plain_words() {
        assert_eq!(split("Hello world"), "|Hello| |world|");
        assert_eq!(split("don't can't"), "|don't| |can't|", "撇号夹在字母中间不断");
        assert_eq!(split("'quote'"), "|'|quote|'|", "头尾的撇号不算词的一部分");
        assert_eq!(split("e.g. example.com 3.14 1,234.5"), "|e.g|.| |example.com| |3.14| |1,234.5|", "句尾的句点后面不是字母，单独成词");
        assert_eq!(split("1.a a.1 a-b"), "|1|.|a| |a|.|1| |a|-|b|");
        assert_eq!(split("foo_bar"), "|foo_bar|", "下划线是延伸符，把两边接成一个词");
    }

    #[test]
    fn whitespace_newlines_and_ignored() {
        assert_eq!(split("a  b"), "|a|  |b|", "空格连成一串");
        assert_eq!(split("a\u{3000}\u{3000}b"), "|a|\u{3000}\u{3000}|b|", "宽空格也是");
        assert_eq!(split("a\r\nb"), "|a|\r\n|b|");
        assert_eq!(split("a\rb"), "|a|\r|b|");
        assert_eq!(split("a\u{200B}b"), "|a|\u{200B}|b|", "零宽空格在词类别里是 Other，各成一词");
        assert_eq!(split("cafe\u{301} au"), "|cafe\u{301}| |au|", "组合记号跟着前面的词");
        assert_eq!(split("\u{301}ab"), "|\u{301}|ab|", "开头的组合记号不被略过，自成一词");
        assert_eq!(split("a\n\u{301}b"), "|a|\n|\u{301}|b|", "换行后面的组合记号同样自成一词");
        assert_eq!(split("a.\u{301}b"), "|a.\u{301}b|", "被略过的字符挡不住前后两个字母");
    }

    #[test]
    fn emoji_and_flags() {
        assert_eq!(split("\u{1F468}\u{200D}\u{1F469} x"), "|\u{1F468}\u{200D}\u{1F469}| |x|");
        assert_eq!(split("\u{1F1E8}\u{1F1F3}\u{1F1E8}"), "|\u{1F1E8}\u{1F1F3}|\u{1F1E8}|");
        assert_eq!(split("\u{1F468}\u{1F469}"), "|\u{1F468}|\u{1F469}|", "两个表情之间没有零宽连接符就断");
    }

    #[test]
    fn kana_and_hebrew() {
        assert_eq!(split("\u{30AD}\u{30E9}\u{30AD}\u{30E9} a"), "|\u{30AD}\u{30E9}\u{30AD}\u{30E9}| |a|");
        assert_eq!(split("\u{5E9}\u{5D1}\u{5EA}"), "|\u{5E9}\u{5D1}\u{5EA}|");
        // 官方测试文件里希伯来字母配双引号只有五行，没有「字母 双引号 拉丁字母」这一种；补在这里。
        assert_eq!(split("\u{5D0}\"\u{5D0}"), "|\u{5D0}\"\u{5D0}|", "字母 双引号 字母是一个词");
        assert_eq!(split("\u{5D0}\"\u{301}\u{5D0}"), "|\u{5D0}\"\u{301}\u{5D0}|", "双引号后面隔着组合记号也算紧跟着字母");
        assert_eq!(split("\u{5D0}\"a"), "|\u{5D0}|\"|a|", "双引号后面不是希伯来字母，就各成一词");
        assert_eq!(split("\u{5D0}\" \u{5D0}"), "|\u{5D0}|\"| |\u{5D0}|");
        assert_eq!(split("\u{5D0}'\u{5D1}"), "|\u{5D0}'\u{5D1}|", "单引号跟在希伯来字母后面不看后面");
        assert_eq!(split("a1\u{30AD}\u{30AD} b"), "|a1|\u{30AD}\u{30AD}| |b|", "数字接字母，片假名只接片假名");
    }

    // 官方 WordBreakTest 里撇号紧挨希伯来字母的只有几行、撇号都落在串的开头或末尾，「夹心字符 零宽连接符 扩展象形」
    // 这种形状一行也没有；下面这些是照规范条文写的参照实现给的期望值（参照实现先过完了官方文件）。
    #[test]
    fn hebrew_single_quote_is_a_two_character_rule() {
        assert_eq!(split("\u{05D0}'1"), "|\u{05D0}'|1|", "撇号后面是数字");
        assert_eq!(split("\u{05D0}'\u{05D1}"), "|\u{05D0}'\u{05D1}|", "撇号后面是另一个希伯来字母");
        assert_eq!(split("a\u{05D0}':a"), "|a\u{05D0}'|:|a|", "撇号后面的夹心字符接不上更后面的字母");
        assert_eq!(split("\u{05D0}''\u{05D0}"), "|\u{05D0}'|'|\u{05D0}|", "两个撇号");
        assert_eq!(split("\u{05D0}'\u{0301}1"), "|\u{05D0}'\u{0301}|1|", "撇号后面隔着记号是数字");
        assert_eq!(split("\u{05D0}'a"), "|\u{05D0}'a|", "撇号后面是字母：三个字符并成一个词");
        assert_eq!(split("\u{05D0}' "), "|\u{05D0}'| |", "撇号后面是空格");
    }

    #[test]
    fn zwj_after_a_pending_character_is_still_seen_by_wb3c() {
        assert_eq!(split("a.\u{200D}\u{1F600}"), "|a|.\u{200D}\u{1F600}|", "句点后面隔着零宽连接符的扩展象形");
        assert_eq!(split("1,\u{200D}\u{1F600}"), "|1|,\u{200D}\u{1F600}|", "逗号后面隔着零宽连接符的扩展象形");
        assert_eq!(split("a.\u{200D}\u{0301}\u{1F600}"), "|a|.\u{200D}\u{0301}|\u{1F600}|", "零宽连接符后面又来了记号");
        assert_eq!(split("a.b\u{200D}\u{1F600}"), "|a.b\u{200D}\u{1F600}|", "句点后面是字母");
        assert_eq!(split("a'\u{200D}\u{1F600}"), "|a|'\u{200D}\u{1F600}|", "撇号后面隔着零宽连接符的扩展象形");
        assert_eq!(split("\u{05D0}'\u{200D}\u{1F600}"), "|\u{05D0}'\u{200D}\u{1F600}|", "希伯来字母撇号后面隔着零宽连接符的扩展象形");
        assert_eq!(split(".\u{200D}\u{1F600}"), "|.\u{200D}\u{1F600}|", "开头的句点");
        assert_eq!(split("1.\u{200D}1"), "|1.\u{200D}1|", "数字句点零宽连接符数字");
        assert_eq!(split("\u{000D}\u{200D}a"), "|\u{000D}|\u{200D}|a|", "回车后面的零宽连接符不被略过，自成一词");
        assert_eq!(split("\u{1F1E6}\u{200D}\u{1F1E7}\u{1F1E8}"), "|\u{1F1E6}\u{200D}\u{1F1E7}|\u{1F1E8}|", "地区指示符隔着零宽连接符");
        assert_eq!(split("\u{1F600}\u{200D}\u{0301}\u{1F476}"), "|\u{1F600}\u{200D}\u{0301}|\u{1F476}|", "零宽连接符隔着记号再接扩展象形");
        assert_eq!(split("a.\u{200D}.\u{200D}a"), "|a|.\u{200D}|.\u{200D}|a|", "句点零宽连接符句点零宽连接符字母");
    }

    #[test]
    fn buffer() {
        let mut marks = [false; 2];
        assert_eq!(boundaries("abc", &mut marks), Err(BufferTooShort));
        assert_eq!(boundaries("", &mut marks), Ok(0));
    }
}
