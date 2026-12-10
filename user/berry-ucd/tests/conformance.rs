//! 官方一致性测试：`GraphemeBreakTest.txt` 与 `WordBreakTest.txt`（UAX #29）、`NormalizationTest.txt`（UAX #15），
//! 都从入库原包里读（取法见 `common`，取不到就红、不跳过）。
//!
//! 规范化只验头注第 1 条的 NFC 段与 NFD 段，加第 2 条的前半——每个已分配而没在第一部分列出的码点，
//! NFC 与 NFD 都不改写它；NFKC、NFKD 两段不在首版范围。

mod common;

use std::collections::HashSet;

use berry_ucd::grapheme::GraphemeCursor;
use berry_ucd::normalize::{buffer_len, nfc, nfd};
use berry_ucd::word::WordCursor;

/// 官方测试文件的行数，钉的是 18.0.0 这一份。
const GRAPHEME_ROWS: u32 = 853;
const WORD_ROWS: u32 = 1_944;
const NORMALIZATION_ROWS: u32 = 20_171;
const MAX_BAD_SHOWN: usize = 6;

/// `÷ 0041 × 0308 ÷` 形的一行 → 字符序列，与每个字符前面是不是边界。
fn parse_break_line(body: &str) -> (Vec<char>, Vec<bool>) {
    let mut chars = Vec::new();
    let mut expected = Vec::new();
    let mut boundary = false;
    for token in body.split_whitespace() {
        match token {
            "÷" => boundary = true,
            "×" => boundary = false,
            hex => {
                chars.push(char::from_u32(u32::from_str_radix(hex, 16).expect("测试文件里不该有代理码点")).unwrap());
                expected.push(boundary);
                boundary = false;
            }
        }
    }
    (chars, expected)
}

/// 一份测试文件里去掉注释、去掉空行后的正文行。
fn bodies(name: &str) -> Vec<String> {
    common::text_of(name)
        .lines()
        .map(|line| line.split('#').next().unwrap().trim().to_string())
        .filter(|b| !b.is_empty() && !b.starts_with('@'))
        .collect()
}

#[test]
fn grapheme_break_test() {
    let mut bad: Vec<String> = Vec::new();
    let mut rows = 0u32;
    for body in bodies("auxiliary/GraphemeBreakTest.txt") {
        rows += 1;
        let (chars, expected) = parse_break_line(&body);
        let mut cursor = GraphemeCursor::new();
        for (i, &c) in chars.iter().enumerate() {
            let got = cursor.push(c);
            if got != expected[i] && bad.len() < MAX_BAD_SHOWN {
                let shown: String = chars.iter().map(|c| format!("{:04X} ", *c as u32)).collect();
                bad.push(format!("{shown}——第 {i} 个（U+{:04X}）前面{}边界，应为{}", c as u32, if got { "是" } else { "不是" }, if expected[i] { "是" } else { "不是" }));
            }
        }
    }
    assert_eq!(rows, GRAPHEME_ROWS, "GraphemeBreakTest.txt 的行数变了，原包不是钉住的那份？");
    assert!(bad.is_empty(), "GraphemeBreakTest.txt 有不过的——{}", bad.join("；"));
    eprintln!("GraphemeBreakTest.txt：{rows} 行全过");
}

#[test]
fn word_break_test() {
    let mut bad: Vec<String> = Vec::new();
    let mut rows = 0u32;
    for body in bodies("auxiliary/WordBreakTest.txt") {
        rows += 1;
        let (chars, expected) = parse_break_line(&body);
        // 一个字符一个字符地喂，结果按次序收——走的就是流式那条路。
        let mut cursor = WordCursor::new();
        let mut got: Vec<bool> = Vec::new();
        {
            let mut sink = |boundary: bool| got.push(boundary);
            for &c in &chars {
                cursor.push(c, &mut sink);
            }
            cursor.finish(&mut sink);
        }
        if got != expected {
            let shown: String = chars.iter().map(|c| format!("{:04X} ", *c as u32)).collect();
            let at = (0..expected.len()).find(|&i| got.get(i) != Some(&expected[i]));
            if bad.len() < MAX_BAD_SHOWN {
                bad.push(format!("{shown}——第 {at:?} 个字符处起不对"));
            }
        }
    }
    assert_eq!(rows, WORD_ROWS, "WordBreakTest.txt 的行数变了，原包不是钉住的那份？");
    assert!(bad.is_empty(), "WordBreakTest.txt 有不过的——{}", bad.join("；"));
    eprintln!("WordBreakTest.txt：{rows} 行全过");
}

fn parse_normalization_row(body: &str) -> Vec<Vec<char>> {
    body.split(';')
        .filter(|column| !column.trim().is_empty()) // 行尾多一个分号
        .map(|column| column.split_whitespace().map(|t| char::from_u32(u32::from_str_radix(t, 16).unwrap()).unwrap()).collect())
        .collect()
}

type Form = fn(&str, &mut [char]) -> Result<usize, berry_ucd::normalize::TooShort>;

fn run(form: Form, source: &[char], scratch: &mut Vec<char>) -> Vec<char> {
    let text: String = source.iter().collect();
    scratch.resize(buffer_len(source.len()), '\0');
    let n = form(&text, scratch).expect("缓冲按上界备的，不该不够");
    scratch[..n].to_vec()
}

#[test]
fn normalization_test() {
    let mut bad: Vec<String> = Vec::new();
    let mut rows = 0u32;
    let mut scratch: Vec<char> = Vec::new();
    for body in bodies("NormalizationTest.txt") {
        rows += 1;
        let c = parse_normalization_row(&body);
        assert_eq!(c.len(), 5, "{body}");
        // 头注第 1 条：NFC——c2 == NFC(c1) == NFC(c2) == NFC(c3)，c4 == NFC(c4) == NFC(c5)；
        // NFD——c3 == NFD(c1) == NFD(c2) == NFD(c3)，c5 == NFD(c4) == NFD(c5)。
        let checks: [(&str, Form, &Vec<char>, &Vec<char>); 10] = [
            ("NFC(c1)", nfc, &c[0], &c[1]),
            ("NFC(c2)", nfc, &c[1], &c[1]),
            ("NFC(c3)", nfc, &c[2], &c[1]),
            ("NFC(c4)", nfc, &c[3], &c[3]),
            ("NFC(c5)", nfc, &c[4], &c[3]),
            ("NFD(c1)", nfd, &c[0], &c[2]),
            ("NFD(c2)", nfd, &c[1], &c[2]),
            ("NFD(c3)", nfd, &c[2], &c[2]),
            ("NFD(c4)", nfd, &c[3], &c[4]),
            ("NFD(c5)", nfd, &c[4], &c[4]),
        ];
        for (what, form, source, want) in checks {
            let got = run(form, source, &mut scratch);
            if got != *want && bad.len() < MAX_BAD_SHOWN {
                let hex = |v: &[char]| v.iter().map(|c| format!("{:04X}", *c as u32)).collect::<Vec<_>>().join(" ");
                bad.push(format!("{what}：得 {}，应为 {}", hex(&got), hex(want)));
            }
        }
    }
    assert_eq!(rows, NORMALIZATION_ROWS, "NormalizationTest.txt 的数据行数变了，原包不是钉住的那份？");
    assert!(bad.is_empty(), "NormalizationTest.txt 有不过的——{}", bad.join("；"));
    eprintln!("NormalizationTest.txt：{rows} 行、每行十项全过");
}

#[test]
fn every_assigned_code_point_not_in_part_one_is_invariant() {
    // 头注第 2 条的前半：已分配而没在第一部分列出的码点，NFC 与 NFD 都不改写它。
    let mut listed: HashSet<u32> = HashSet::new();
    let mut part_one = false;
    for line in common::text_of("NormalizationTest.txt").lines() {
        if line.starts_with("@Part1") {
            part_one = true;
        } else if line.starts_with("@Part2") {
            part_one = false;
        } else if part_one {
            let first = line.split('#').next().unwrap().split(';').next().unwrap().trim();
            if !first.is_empty() {
                listed.insert(u32::from_str_radix(first, 16).unwrap());
            }
        }
    }
    // 已分配的码点：UnicodeData.txt 里逐个列出的，加上「某某, First」到「某某, Last」之间的整段。
    let mut assigned: Vec<u32> = Vec::new();
    let mut pending_first: Option<u32> = None;
    for line in common::text_of("UnicodeData.txt").lines() {
        let Some(f) = common::fields(line) else { continue };
        let cp = u32::from_str_radix(f[0], 16).unwrap();
        if f[1].ends_with(", First>") {
            pending_first = Some(cp);
        } else if f[1].ends_with(", Last>") {
            assigned.extend(pending_first.take().expect("Last 前面得有 First")..=cp);
        } else {
            assigned.push(cp);
        }
    }
    let mut bad: Vec<String> = Vec::new();
    let mut checked = 0u64;
    let mut scratch = [0 as char; 8];
    for cp in assigned {
        if listed.contains(&cp) {
            continue;
        }
        let Some(c) = char::from_u32(cp) else { continue };
        checked += 1;
        let text = c.to_string();
        let nfc_ok = nfc(&text, &mut scratch).map(|n| scratch[..n].iter().copied().eq([c])).unwrap_or(false);
        let nfd_ok = nfd(&text, &mut scratch).map(|n| scratch[..n].iter().copied().eq([c])).unwrap_or(false);
        if !(nfc_ok && nfd_ok) && bad.len() < MAX_BAD_SHOWN {
            bad.push(format!("U+{cp:04X}：NFC 不变 {nfc_ok}、NFD 不变 {nfd_ok}"));
        }
    }
    assert!(checked > 150_000, "已分配码点数 {checked} 少得不像话");
    assert!(bad.is_empty(), "头注第 2 条前半有不过的——{}", bad.join("；"));
    eprintln!("头注第 2 条前半：{checked} 个已分配码点全过");
}
