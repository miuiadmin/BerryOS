//! berry-complete —— bsh Tab 补全纯函数面（C-4，shell设计 §2.4「Tab 补全
//! defer v2」留档的兑现——编辑会话归属随本刀下沉 bsh，补全候选的切分/
//! 匹配/分类/列示抽成可 host 测试的纯函数，编辑器状态机只管喂键）。
//!
//! 字节域（&[u8]）不进 str：编辑器行缓冲本就是字节（内核时代同款），
//! str 化只在行定稿执行时发生；补全面对任意字节宽容（非 UTF-8 序列
//! 最多少补，不炸）。
//!
//! 三个原语：
//! - [`token_at_eol`]：行尾 token 切分（命令位 vs 参数位——补全域的判别）；
//! - [`complete_from`]：前缀匹配 → 唯一（补后缀）/ 多候选（公共增量 +
//!   排序去重候选全集）/ 零命中；
//! - [`render_matches`]：多候选列示字节格式化。
//!
//! 行缓冲 UTF-8 边界原语（F184，2026-11-24）：[`utf8_seq_len`]（首字节定序列长）、
//! [`Seq`] 加 [`ingest`]（逐字节入行裁定——行帽按整字符收拒、续字节归属）、
//! [`pop_utf8_char`]（行尾一单元出表）。编辑器行缓冲仍是字节，本 crate 只管
//! 边界判定，不做 UTF-8 合法性校验（坏字节照旧入行，定稿处折 U+FFFD）。
//!
//! 语义注记：
//! - 多候选的 `common` = 全候选公共前缀**超出已键前缀**的增量——编辑器
//!   先补公共增量再列示（readline 惯例：`ec<Tab>` 双候选 ech/echo 先补
//!   `h` 再列）；
//! - 候选全集**排序 + 相邻去重**后返回（列示确定性 + 命令位「内建 ∪
//!   rootfs bin/」双源同名去重——调用方不必预归并）；
//! - `add_space` 是调用方策略（命令位补全后追加空格、路径位不加），
//!   本 crate 只透传不解释。

#![cfg_attr(not(test), no_std)]
extern crate alloc;

use alloc::vec::Vec;

/// 行尾 token 切分结果。
#[derive(Debug, PartialEq, Eq)]
pub enum Token<'a> {
    /// 命令位（token 之前全空白——含空行/纯空白行：Tab 从头补命令名）。
    Command(&'a [u8]),
    /// 参数位（前面已有词——Tab 补路径/文件名；行尾空白 = 下一参空键）。
    Arg(&'a [u8]),
}

/// 行尾 token 切分：从行尾起找最后一个词。
///
/// - 行尾无空白：token = 行尾词（`cat OUT.` → `OUT.`）；
/// - 行尾有空白：token = **空**（`cat ` → 空——Tab 补下一个尚未开键的词；
///   纯空白行 → Command(空)，命令位从头补）；
/// - token 之前全空白 → Command，否则 Arg。
pub fn token_at_eol(line: &[u8]) -> Token<'_> {
    let is_ws = |b: u8| b == b' ' || b == b'\t';
    let end = line.len();
    // 跳过行尾空白（若有），找到最后一个词的词尾。
    let mut s = end;
    while s > 0 && is_ws(line[s - 1]) {
        s -= 1;
    }
    let word_end = s;
    // 词尾往左到词首。
    while s > 0 && !is_ws(line[s - 1]) {
        s -= 1;
    }
    // 行尾空白 = 下一词空键（token 起点 = 行尾）；否则 token = 行尾词。
    let (tok, tok_start) = if word_end < end {
        (&line[end..], end)
    } else {
        (&line[s..word_end], s)
    };
    if line[..tok_start].iter().all(|&b| is_ws(b)) {
        Token::Command(tok)
    } else {
        Token::Arg(tok)
    }
}

/// 补全结果（纯函数产物——编辑器消费）。
#[derive(Debug, PartialEq, Eq)]
pub enum Completion {
    /// 唯一命中：`suffix` = 需补入行尾的字节（候选减已键前缀，可为空——
    /// 恰完整键入时只补 `add_space` 的尾空格）；`add_space` 调用方策略透传。
    Unique {
        suffix: Vec<u8>,
        add_space: bool,
    },
    /// 多命中：`common` = 公共前缀超出已键部分的增量（可为空）；`matches`
    /// = 排序 + 去重后的候选全集（列示面）。
    Ambiguous {
        common: Vec<u8>,
        matches: Vec<Vec<u8>>,
    },
    /// 零命中：无操作。
    None,
}

/// 前缀匹配 + 结果分类。candidates 顺序任意、可含重复（内部排序去重）。
/// prefix 空 → 全命中（Tab 在空 token 上列全域）。
pub fn complete_from(prefix: &[u8], candidates: &[&[u8]], add_space: bool) -> Completion {
    // Keep the first match borrowed. Repeated copies of it do not make a
    // completion ambiguous, so only allocate a list on a distinct hit.
    let mut matching = candidates.iter().copied().filter(|c| c.starts_with(prefix));
    let Some(first) = matching.next() else {
        return Completion::None;
    };
    let Some(second) = matching.find(|&c| c != first) else {
        return Completion::Unique {
            suffix: first[prefix.len()..].to_vec(),
            add_space,
        };
    };
    let mut hits = Vec::with_capacity(4);
    hits.push(first);
    hits.push(second);
    hits.extend(matching);
    hits.sort_unstable();
    hits.dedup();
    // In byte order, every intermediate hit shares the common prefix of
    // the two endpoints. The supplied prefix has already been checked.
    let left = &hits[0][prefix.len()..];
    let right = &hits[hits.len() - 1][prefix.len()..];
    let extra = left.iter().zip(right).take_while(|(a, b)| a == b).count();
    Completion::Ambiguous {
        common: left[..extra].to_vec(),
        matches: hits.iter().map(|c| c.to_vec()).collect(),
    }
}

/// 多候选列示格式化：`\n` + 候选空格分隔 + `\n`（提示符/当前行重显由
/// 调用方接续——编辑器持有 prompt 常量）。
pub fn render_matches(out: &mut Vec<u8>, matches: &[Vec<u8>]) {
    out.push(b'\n');
    for (i, m) in matches.iter().enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        out.extend_from_slice(m);
    }
    out.push(b'\n');
}

// ---- 行缓冲 UTF-8 边界原语（F184）——编辑器行帽/退格的纯函数面 ----

/// UTF-8 首字节 → 序列总长（RFC 3629 §3）：2/3/4；ASCII、续字节、非法首字节
/// （C0/C1/F5..FF）一律 1——自成单元，定稿处由 `from_utf8_lossy` 折 U+FFFD。
pub const fn utf8_seq_len(lead: u8) -> usize {
    match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 1,
    }
}

/// 行尾 UTF-8 序列状态（编辑器跨 feed 批次持久——多字节字符的字节逐个到达）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seq {
    /// 行尾无未收齐序列。
    None,
    /// 已收下首字节，还差 n 个续字节。
    Live(u8),
    /// 行帽拒收了首字节，其后至多 n 个续字节静默吞。
    Skip(u8),
}

/// 常规字节入行裁定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ingest {
    /// 入行并回显。
    Echo,
    /// 不入行不回显（行帽拒收，或被拒字符的续字节）。
    Silent,
}

/// 常规字节（非控制键）入行裁定：`seq` = 当前序列状态、`line_len` = 行长、
/// `cap` = 行帽（字节）。ASCII 逐字节帽检（旧律不变）；大于等于 0x80 的字节走
/// 序列状态机——续字节归已收字符（必容：首字节入行时已按整字符长度判过帽）
/// 或归被拒字符（吞）；新单元以 [`utf8_seq_len`] 判帽，放不下即整单元拒收并
/// 预置吞尾。返回 `(新状态, 裁定)`。
pub fn ingest(seq: Seq, line_len: usize, b: u8, cap: usize) -> (Seq, Ingest) {
    let fits = line_len < cap;
    if b < 0x80 {
        return (Seq::None, if fits { Ingest::Echo } else { Ingest::Silent });
    }
    let cont = b & 0xC0 == 0x80;
    match (seq, cont) {
        (Seq::Live(n), true) => {
            let next = if n > 1 { Seq::Live(n - 1) } else { Seq::None };
            // 首字节入行时已验 line_len + 序列长 ≤ cap，续字节必容；帽检只是
            // 不变式防御（改行键漏复位 seq 的兜底）。
            (next, if fits { Ingest::Echo } else { Ingest::Silent })
        }
        (Seq::Skip(n), true) => {
            let next = if n > 1 { Seq::Skip(n - 1) } else { Seq::None };
            (next, Ingest::Silent)
        }
        _ => {
            let len = utf8_seq_len(b);
            if line_len + len > cap {
                let next = if len > 1 { Seq::Skip(len as u8 - 1) } else { Seq::None };
                (next, Ingest::Silent)
            } else {
                let next = if len > 1 { Seq::Live(len as u8 - 1) } else { Seq::None };
                (next, Ingest::Echo)
            }
        }
    }
}

/// 行尾一「单元」出表，返回弹掉的字节数（空行 = 0）。单元：尾字节是非续字节
/// 则该字节自成单元（ASCII、孤首字节、非法首字节）；尾随续字节串长 k 且其前
/// 首字节的预期续数不小于 k，则首字节加续字节串整组（完整字符或残缺序列）；
/// 否则（前面没有首字节，或续数超出预期）尾字节是野续字节，一次只弹一个，
/// 不牵连其前的完整字符。
pub fn pop_utf8_char(line: &mut Vec<u8>) -> usize {
    let n = line.len();
    if n == 0 {
        return 0;
    }
    let mut k = 0usize;
    while k < n && line[n - 1 - k] & 0xC0 == 0x80 {
        k += 1;
    }
    let take = if k == 0 || k >= n || k > utf8_seq_len(line[n - 1 - k]) - 1 {
        1
    } else {
        k + 1
    };
    let new_len = n - take;
    line.truncate(new_len);
    take
}

#[cfg(test)]
mod tests {
    use super::*;

    // —— token_at_eol：四形 + 边界 ——
    #[test]
    fn token_empty_line_is_command() {
        assert_eq!(token_at_eol(b""), Token::Command(b""));
        assert_eq!(token_at_eol(b"   "), Token::Command(b""));
    }

    #[test]
    fn token_first_word_is_command() {
        assert_eq!(token_at_eol(b"ec"), Token::Command(b"ec"));
        assert_eq!(token_at_eol(b"  ec"), Token::Command(b"ec"));
    }

    #[test]
    fn token_later_word_is_arg() {
        assert_eq!(token_at_eol(b"cat OUT."), Token::Arg(b"OUT."));
        assert_eq!(token_at_eol(b"cat /etc/m"), Token::Arg(b"/etc/m"));
    }

    #[test]
    fn token_trailing_ws_is_empty_arg() {
        // 行尾空白 = 下一词空键：`cat ` 补参（空），不回补 `cat` 本身。
        assert_eq!(token_at_eol(b"cat "), Token::Arg(b""));
        assert_eq!(token_at_eol(b"cat  x "), Token::Arg(b""));
    }

    // —— complete_from：唯一/多候选/零命中 ——
    #[test]
    fn unique_match_gives_suffix() {
        assert_eq!(
            complete_from(b"ec", &[b"echo", b"env"], true),
            Completion::Unique {
                suffix: b"ho".to_vec(),
                add_space: true,
            }
        );
        // 路径位 add_space=false 透传。
        assert_eq!(
            complete_from(b"OUT.T", &[b"OUT.TXT"], false),
            Completion::Unique {
                suffix: b"XT".to_vec(),
                add_space: false,
            }
        );
    }

    #[test]
    fn unique_exact_prefix_empty_suffix() {
        // 恰完整键入：后缀空（编辑器只补尾空格）。
        assert_eq!(
            complete_from(b"echo", &[b"echo"], true),
            Completion::Unique {
                suffix: Vec::new(),
                add_space: true,
            }
        );
    }

    #[test]
    fn empty_prefix_matches_all() {
        assert_eq!(
            complete_from(b"", &[b"echo", b"env"], true),
            Completion::Ambiguous {
                common: b"e".to_vec(), // lcp("echo","env") = "e"，prefix 空 → 增量即 "e"
                matches: vec![b"echo".to_vec(), b"env".to_vec()],
            }
        );
    }

    #[test]
    fn ambiguous_common_and_sorted_dedup() {
        // 乱序入 + 双源同名（env ×2）→ 排序去重出；公共增量 = lcp 超
        // prefix 部分（ech/echo → "h"）。
        assert_eq!(
            complete_from(b"ec", &[b"env", b"echo", b"ech", b"env"], false),
            Completion::Ambiguous {
                common: b"h".to_vec(),
                matches: vec![b"ech".to_vec(), b"echo".to_vec()],
            }
        );
    }

    #[test]
    fn no_match_is_none() {
        assert_eq!(complete_from(b"zz", &[b"echo", b"env"], true), Completion::None);
        assert_eq!(complete_from(b"x", &[], true), Completion::None);
    }

    #[test]
    fn duplicate_hits_collapse_to_unique() {
        // Same name from several sources: dedup leaves a single candidate, so
        // the result stays Unique even though the raw hit count is > 1.
        assert_eq!(
            complete_from(b"ec", &[b"echo", b"echo", b"echo"], true),
            Completion::Unique {
                suffix: b"ho".to_vec(),
                add_space: true,
            }
        );
        // A distinct hit later in the list upgrades to Ambiguous: sorted,
        // deduped, common increment beyond the prefix (here empty).
        assert_eq!(
            complete_from(b"e", &[b"echo", b"echo", b"env"], false),
            Completion::Ambiguous {
                common: Vec::new(),
                matches: vec![b"echo".to_vec(), b"env".to_vec()],
            }
        );
        // Distinct hit ahead of duplicates of the first one: same result.
        assert_eq!(
            complete_from(b"e", &[b"env", b"echo", b"echo"], true),
            Completion::Ambiguous {
                common: Vec::new(),
                matches: vec![b"echo".to_vec(), b"env".to_vec()],
            }
        );
    }

    // —— render_matches 字节格式 ——
    #[test]
    fn render_matches_bytes() {
        let mut out = Vec::new();
        render_matches(
            &mut out,
            &[b"ech".to_vec(), b"echo".to_vec()],
        );
        assert_eq!(out, b"\nech echo\n".to_vec());
    }

    // —— UTF-8 边界面（F184）——
    #[test]
    fn utf8_seq_len_table() {
        assert_eq!(utf8_seq_len(0x41), 1);
        assert_eq!(utf8_seq_len(0x7F), 1);
        assert_eq!(utf8_seq_len(0x80), 1); // 续字节自成单元
        assert_eq!(utf8_seq_len(0xBF), 1);
        assert_eq!(utf8_seq_len(0xC0), 1); // 非法首字节
        assert_eq!(utf8_seq_len(0xC1), 1);
        assert_eq!(utf8_seq_len(0xC2), 2);
        assert_eq!(utf8_seq_len(0xDF), 2);
        assert_eq!(utf8_seq_len(0xE0), 3);
        assert_eq!(utf8_seq_len(0xEF), 3);
        assert_eq!(utf8_seq_len(0xF0), 4);
        assert_eq!(utf8_seq_len(0xF4), 4);
        assert_eq!(utf8_seq_len(0xF5), 1);
        assert_eq!(utf8_seq_len(0xFF), 1);
    }

    #[test]
    fn pop_ascii_one_byte() {
        let mut l = b"ab".to_vec();
        assert_eq!(pop_utf8_char(&mut l), 1);
        assert_eq!(l, b"a");
        assert_eq!(pop_utf8_char(&mut l), 1);
        assert_eq!(l, b"");
        assert_eq!(pop_utf8_char(&mut l), 0); // 空行无操作
    }

    #[test]
    fn pop_multibyte_whole_char() {
        let mut l = b"a\xc3\xa9".to_vec();
        assert_eq!(pop_utf8_char(&mut l), 2);
        assert_eq!(l, b"a");
        let mut l = b"ab\xe4\xb8\xad".to_vec();
        assert_eq!(pop_utf8_char(&mut l), 3);
        assert_eq!(l, b"ab");
        let mut l = b"x\xf0\x9f\x98\x80".to_vec();
        assert_eq!(pop_utf8_char(&mut l), 4);
        assert_eq!(l, b"x");
        let mut l = b"\xe4".to_vec(); // 孤首字节
        assert_eq!(pop_utf8_char(&mut l), 1);
        assert!(l.is_empty());
    }

    #[test]
    fn pop_partial_group() {
        let mut l = b"ab\xe4\xb8".to_vec(); // 残缺 3 字节序列
        assert_eq!(pop_utf8_char(&mut l), 2);
        assert_eq!(l, b"ab");
        let mut l = b"a\xe4\xb8\xad\xe4".to_vec(); // 完整字符加残缺首字节
        assert_eq!(pop_utf8_char(&mut l), 1);
        assert_eq!(l, b"a\xe4\xb8\xad");
    }

    #[test]
    fn pop_stray_continuation_one_at_a_time() {
        let mut l = b"ab\x80\x80".to_vec();
        assert_eq!(pop_utf8_char(&mut l), 1); // 不牵连 b
        assert_eq!(pop_utf8_char(&mut l), 1);
        assert_eq!(l, b"ab");
        let mut l = b"\x80\x80".to_vec(); // 全续字节行
        assert_eq!(pop_utf8_char(&mut l), 1);
        assert_eq!(pop_utf8_char(&mut l), 1);
        assert!(l.is_empty());
    }

    #[test]
    fn pop_stray_after_complete_char() {
        let mut l = b"ab\xe4\xb8\xad\x80".to_vec(); // ab中 加野续字节
        assert_eq!(pop_utf8_char(&mut l), 1);
        assert_eq!(l, b"ab\xe4\xb8\xad"); // 中完整
        assert_eq!(pop_utf8_char(&mut l), 3);
        assert_eq!(l, b"ab");
    }

    #[test]
    fn ingest_ascii_cap_unchanged() {
        assert_eq!(ingest(Seq::None, 3, b'a', 8), (Seq::None, Ingest::Echo));
        assert_eq!(ingest(Seq::None, 8, b'a', 8), (Seq::None, Ingest::Silent)); // 旧律：到顶丢键
        assert_eq!(ingest(Seq::Live(1), 3, b'a', 8), (Seq::None, Ingest::Echo)); // ASCII 复位
    }

    #[test]
    fn ingest_multibyte_completes_across_feeds() {
        let (s, v) = ingest(Seq::None, 0, 0xE4, 256);
        assert_eq!((s, v), (Seq::Live(2), Ingest::Echo));
        let (s, v) = ingest(s, 1, 0xB8, 256);
        assert_eq!((s, v), (Seq::Live(1), Ingest::Echo));
        let (s, v) = ingest(s, 2, 0xAD, 256);
        assert_eq!((s, v), (Seq::None, Ingest::Echo));
    }

    #[test]
    fn ingest_cap_rejects_whole_char_and_swallows_tail() {
        // 行长 254、帽 256：3 字节字符放不下 → 整字符拒收，续字节吞。
        let (s, v) = ingest(Seq::None, 254, 0xE4, 256);
        assert_eq!((s, v), (Seq::Skip(2), Ingest::Silent));
        let (s, v) = ingest(s, 254, 0xB8, 256);
        assert_eq!((s, v), (Seq::Skip(1), Ingest::Silent));
        let (s, v) = ingest(s, 254, 0xAD, 256);
        assert_eq!((s, v), (Seq::None, Ingest::Silent));
        assert_eq!(ingest(s, 254, b'a', 256), (Seq::None, Ingest::Echo)); // 其后键照常
    }

    #[test]
    fn ingest_cap_accepts_fitting_char() {
        let (s, v) = ingest(Seq::None, 254, 0xC3, 256); // 2 字节恰容
        assert_eq!((s, v), (Seq::Live(1), Ingest::Echo));
        assert_eq!(ingest(s, 255, 0xA9, 256), (Seq::None, Ingest::Echo)); // 续字节必容
        assert_eq!(ingest(Seq::None, 253, 0xE4, 256), (Seq::Live(2), Ingest::Echo)); // 3 字节恰容
        assert_eq!(ingest(Seq::None, 252, 0xF0, 256), (Seq::Live(3), Ingest::Echo)); // 4 字节恰容
        assert_eq!(ingest(Seq::None, 253, 0xF0, 256), (Seq::Skip(3), Ingest::Silent)); // 4 字节差 1
    }

    #[test]
    fn ingest_reset_rules() {
        // 野续字节自成单元（前面无已收字符）。
        assert_eq!(ingest(Seq::None, 0, 0x80, 256), (Seq::None, Ingest::Echo));
        // Live 中来非续字节 = 新单元起始（旧序列留残缺，定稿处折 U+FFFD）。
        assert_eq!(ingest(Seq::Live(1), 1, 0xE4, 256), (Seq::Live(2), Ingest::Echo));
        assert_eq!(ingest(Seq::Live(1), 1, b'z', 256), (Seq::None, Ingest::Echo));
        // Skip 中来非续字节 = 新单元照常裁定（被拒字符的尾不再等）。
        assert_eq!(ingest(Seq::Skip(1), 3, b'a', 8), (Seq::None, Ingest::Echo));
        assert_eq!(ingest(Seq::Skip(1), 6, 0xE4, 8), (Seq::Skip(2), Ingest::Silent));
        // 非法首字节与 ASCII 同形：1 字节单元。
        assert_eq!(ingest(Seq::None, 0, 0xC0, 256), (Seq::None, Ingest::Echo));
    }

    #[test]
    fn ingest_live_cap_defense() {
        // 不变式防御：Live 态下行已满（改行键漏复位 seq 的兜底）——续字节不越帽。
        assert_eq!(ingest(Seq::Live(1), 256, 0xB8, 256), (Seq::None, Ingest::Silent));
    }
}
