//! 逐码点对拍：二十二张表每个码点都查一遍，基准是这里自己从原包文本里解析出来的值——与生成器各写各的，
//! 生成器错了这里量得出来。另核原包的 sha256、每张表的指纹、全表字节数、规范合成对表。

mod common;

use std::collections::HashMap;

use berry_bidi::BidiClass;
use berry_ucd::{
    bidi_class, bidi_mirroring, bidi_paired_bracket, canonical_decomposition, ccc, east_asian_width, general_category,
    grapheme_cluster_break, indic_conjunct_break, is_bidi_mirrored, is_composition_excluded, is_default_ignorable,
    is_emoji_presentation, is_extended_pictographic, joining_group, joining_type, line_break, script, simple_lowercase,
    simple_titlecase, simple_uppercase, word_break, EastAsianWidth, GeneralCategory, GraphemeClusterBreak,
    IndicConjunctBreak, JoiningGroup, JoiningType, LineBreak, Script, TableEntry, WordBreak, NFD_MAX_EXPANSION, TABLES,
    TABLE_BYTES, UCD_ZIP_BYTES, UCD_ZIP_SHA256,
};
use berry_ucd::tables::{BIDI_CLASS_LONG_NAMES, BIDI_CLASS_NAMES};
use common::{cp_range, fields, text_of};

const MAX_CP: u32 = 0x110000;
const MAX_BAD_SHOWN: usize = 8;

fn fnv1a64(data: &[u8]) -> u64 {
    data.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// 逐码点比，报出总数与头几处。代理码点不是 `char`，查表接口够不着，跳过。
fn check(name: &str, want: &[u16], got: impl Fn(u32) -> u16) {
    let mut bad: Vec<String> = Vec::new();
    let mut count = 0u64;
    for cp in 0..MAX_CP {
        if char::from_u32(cp).is_none() {
            continue;
        }
        if got(cp) != want[cp as usize] {
            count += 1;
            if bad.len() < MAX_BAD_SHOWN {
                bad.push(format!("U+{cp:04X}：得 {}，应为 {}", got(cp), want[cp as usize]));
            }
        }
    }
    assert!(count == 0, "{name}：{count} 个码点不符——{}", bad.join("；"));
}

/// 枚举属性逐码点对拍：枚举是 `repr(u8)`，转成 u8 就是表里的值序号；值名用生成物自带的短名表与长名表。
macro_rules! enum_check {
    ($name:literal, $file:expr, $fallback:literal, $ty:ty, $get:ident) => {{
        let want = expected(&text_of($file), &<$ty>::SHORT_NAMES, &<$ty>::LONG_NAMES, $fallback);
        check($name, &want, |cp| $get(char::from_u32(cp).unwrap()) as u8 as u16);
    }};
}

/// `起(..止); 值` 形的文件 → 每个码点的值序号。`# @missing` 行给缺省值，排在数据行前面；值写短名或长名都认。
fn expected(text: &str, short_names: &[&str], long_names: &[&str], fallback: &str) -> Vec<u16> {
    let mut by_name = HashMap::new();
    for (i, name) in short_names.iter().chain(long_names).enumerate() {
        by_name.insert(*name, (i % short_names.len()) as u16);
    }
    assert!(by_name.contains_key(fallback), "{fallback} 不在取值表里");
    let mut out = vec![by_name[fallback]; MAX_CP as usize];
    for line in text.lines() {
        let body = line.strip_prefix("# @missing:").unwrap_or(line);
        if let Some(f) = fields(body) {
            let (lo, hi) = cp_range(f[0]);
            out[lo as usize..=hi as usize].fill(by_name[f[1]]);
        }
    }
    out
}

/// 「起(..止); 属性名」文件里某属性的码点集。
fn expected_set(text: &str, prop: &str) -> Vec<u16> {
    let mut out = vec![0u16; MAX_CP as usize];
    for line in text.lines() {
        if let Some(f) = fields(line) {
            if f[1] == prop {
                let (lo, hi) = cp_range(f[0]);
                out[lo as usize..=hi as usize].fill(1);
            }
        }
    }
    out
}

/// UnicodeData.txt 的三样：简单大小写映射（码点 → 大写、小写、标题式，不变的是原码点）、规范分解、镜像标志。
#[derive(Default)]
struct UnicodeData {
    case: HashMap<u32, (u32, u32, u32)>,
    decomp: HashMap<u32, Vec<u32>>,
    mirrored: Vec<u16>,
}

fn unicode_data() -> UnicodeData {
    let mut data = UnicodeData { mirrored: vec![0; MAX_CP as usize], ..UnicodeData::default() };
    for line in text_of("UnicodeData.txt").lines() {
        let Some(f) = fields(line) else {
            continue;
        };
        let cp = u32::from_str_radix(f[0], 16).unwrap();
        if f[9] == "Y" {
            data.mirrored[cp as usize] = 1;
        }
        if !f[12].is_empty() || !f[13].is_empty() || !f[14].is_empty() {
            let mapped = |s: &str| if s.is_empty() { cp } else { u32::from_str_radix(s, 16).unwrap() };
            data.case.insert(cp, (mapped(f[12]), mapped(f[13]), mapped(f[14])));
        }
        if !f[5].is_empty() && !f[5].starts_with('<') {
            data.decomp.insert(cp, f[5].split_whitespace().map(|t| u32::from_str_radix(t, 16).unwrap()).collect());
        }
    }
    data
}

#[test]
fn the_zip_is_the_pinned_one() {
    assert_eq!(common::ucd_zip().metadata().unwrap().len() as usize, UCD_ZIP_BYTES);
    assert_eq!(common::ucd_zip_sha256(), UCD_ZIP_SHA256);
    let readme = text_of("ReadMe.txt").split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(readme.contains("version 18.0.0 of the Unicode Character Database"), "{readme}");
}

#[test]
fn every_table_matches_its_fingerprint() {
    let mut total = 0;
    for entry in TABLES.iter() {
        assert_eq!(fnv1a64(entry.bytes), entry.fnv1a64, "{}", entry.name);
        assert!(entry.bytes.starts_with(b"BUCD"), "{}", entry.name);
        total += entry.bytes.len();
    }
    assert_eq!(total, TABLE_BYTES);
    let names: Vec<&str> = TABLES.iter().map(|TableEntry { name, .. }| *name).collect();
    assert_eq!(
        names.join(","),
        "bidi_class,general_category,ccc,line_break,east_asian_width,script,grapheme_cluster_break,word_break,joining_type,\
         joining_group,incb,bidi_mirrored,extended_pictographic,emoji_presentation,default_ignorable,composition_exclusion,\
         simple_case,canonical_decomposition,canonical_decomposition_pool,bidi_brackets,bidi_mirroring,composition"
    );
}

#[test]
fn two_level_tables_match_the_source_files() {
    // 双向类别的值序号对的是 berry-bidi 手写的 `BidiClass`：表里存一个序号，查表把它解成那个枚举。期望值按
    // `BidiClass` 的名表来对，得值也按「它是 `BidiClass::ALL` 里的第几个」来量——两头都用生成物自带的名表的话，
    // 是生成物自己跟自己对，生成器的次序表与 `BidiClass` 错了位也量不出来。
    assert_eq!(BIDI_CLASS_NAMES, BidiClass::SHORT_NAMES, "生成物的短名表与 BidiClass 逐项相同");
    assert_eq!(BIDI_CLASS_LONG_NAMES, BidiClass::LONG_NAMES, "生成物的长名表与 BidiClass 逐项相同");
    let want = expected(&text_of("extracted/DerivedBidiClass.txt"), &BidiClass::SHORT_NAMES, &BidiClass::LONG_NAMES, "L");
    check("双向类别", &want, |cp| {
        let class = bidi_class(char::from_u32(cp).unwrap());
        BidiClass::ALL.iter().position(|&v| v == class).expect("查出来的类别不在 BidiClass::ALL 里") as u16
    });

    enum_check!("一般类别", "extracted/DerivedGeneralCategory.txt", "Cn", GeneralCategory, general_category);
    enum_check!("断行类别", "LineBreak.txt", "XX", LineBreak, line_break);
    enum_check!("东西亚宽度", "EastAsianWidth.txt", "N", EastAsianWidth, east_asian_width);
    enum_check!("文字", "Scripts.txt", "Zzzz", Script, script);
    enum_check!("字素簇类别", "auxiliary/GraphemeBreakProperty.txt", "Other", GraphemeClusterBreak, grapheme_cluster_break);
    enum_check!("词类别", "auxiliary/WordBreakProperty.txt", "Other", WordBreak, word_break);
    enum_check!("连接类型", "extracted/DerivedJoiningType.txt", "U", JoiningType, joining_type);
    enum_check!("连接组", "extracted/DerivedJoiningGroup.txt", "No_Joining_Group", JoiningGroup, joining_group);
}

#[test]
fn conjunct_break_matches_the_source_file() {
    // 连写断开类别记在 DerivedCoreProperties.txt 里，形如「起(..止); InCB; 值」，混在别的属性中间。
    let mut want = vec![0u16; MAX_CP as usize];
    let mut lines_seen = 0usize;
    for line in text_of("DerivedCoreProperties.txt").lines() {
        let body = line.strip_prefix("# @missing:").unwrap_or(line);
        if let Some(f) = fields(body) {
            if f.len() == 3 && f[1] == "InCB" {
                let (lo, hi) = cp_range(f[0]);
                let value = IndicConjunctBreak::SHORT_NAMES.iter().position(|&s| s == f[2]).unwrap() as u16;
                want[lo as usize..=hi as usize].fill(value);
                lines_seen += 1;
            }
        }
    }
    assert!(lines_seen > 500, "InCB 的行数 {lines_seen} 少得不像话");
    check("连写断开类别", &want, |cp| indic_conjunct_break(char::from_u32(cp).unwrap()) as u8 as u16);
}

#[test]
fn combining_class_matches_the_source_file() {
    let mut want = vec![0u16; MAX_CP as usize];
    for line in text_of("extracted/DerivedCombiningClass.txt").lines() {
        // 缺省值行写的是 Not_Reordered，就是 0。
        let missing = line.starts_with("# @missing:");
        let body = line.strip_prefix("# @missing:").unwrap_or(line);
        if let Some(f) = fields(body) {
            let (lo, hi) = cp_range(f[0]);
            let value = if missing { 0 } else { f[1].parse::<u16>().unwrap() };
            want[lo as usize..=hi as usize].fill(value);
        }
    }
    check("规范组合序号", &want, |cp| ccc(char::from_u32(cp).unwrap()) as u16);
}

#[test]
fn range_sets_match_the_source_files() {
    let unicode = unicode_data();
    check("镜像标志", &unicode.mirrored, |cp| u16::from(is_bidi_mirrored(char::from_u32(cp).unwrap())));
    let emoji = text_of("emoji/emoji-data.txt");
    check("扩展象形标志", &expected_set(&emoji, "Extended_Pictographic"), |cp| u16::from(is_extended_pictographic(char::from_u32(cp).unwrap())));
    check("表情默认呈现样式", &expected_set(&emoji, "Emoji_Presentation"), |cp| u16::from(is_emoji_presentation(char::from_u32(cp).unwrap())));
    check(
        "默认可忽略码点",
        &expected_set(&text_of("DerivedCoreProperties.txt"), "Default_Ignorable_Code_Point"),
        |cp| u16::from(is_default_ignorable(char::from_u32(cp).unwrap())),
    );
    check(
        "全组合排除",
        &expected_set(&text_of("DerivedNormalizationProps.txt"), "Full_Composition_Exclusion"),
        |cp| u16::from(is_composition_excluded(char::from_u32(cp).unwrap())),
    );
}

#[test]
fn simple_case_matches_unicode_data() {
    let data = unicode_data();
    let mut bad = Vec::new();
    for cp in 0..MAX_CP {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        let got = (simple_uppercase(c) as u32, simple_lowercase(c) as u32, simple_titlecase(c) as u32);
        let want = data.case.get(&cp).copied().unwrap_or((cp, cp, cp));
        if got != want {
            bad.push(format!("U+{cp:04X}：得 {got:X?}，应为 {want:X?}"));
        }
    }
    assert!(bad.is_empty(), "简单大小写映射：{} 处不符——{}", bad.len(), bad[..bad.len().min(MAX_BAD_SHOWN)].join("；"));
}

#[test]
fn canonical_decomposition_matches_unicode_data() {
    let data = unicode_data();
    let mut bad = Vec::new();
    for cp in 0..MAX_CP {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        let got: Vec<u32> = canonical_decomposition(c).map(|d| d as u32).collect();
        let want = data.decomp.get(&cp).cloned().unwrap_or_default();
        if got != want {
            bad.push(format!("U+{cp:04X}：得 {got:X?}，应为 {want:X?}"));
        }
    }
    assert!(bad.is_empty(), "规范分解：{} 处不符——{}", bad.len(), bad[..bad.len().min(MAX_BAD_SHOWN)].join("；"));
}

#[test]
fn brackets_and_mirroring_match_the_source_files() {
    let mut brackets = HashMap::new();
    for line in text_of("BidiBrackets.txt").lines() {
        if let Some(f) = fields(line) {
            let cp = |s: &str| u32::from_str_radix(s, 16).unwrap();
            brackets.insert(cp(f[0]), (cp(f[1]), f[2] == "o"));
        }
    }
    assert_eq!(brackets.len(), 130);
    let mut mirroring = HashMap::new();
    for line in text_of("BidiMirroring.txt").lines() {
        if let Some(f) = fields(line) {
            mirroring.insert(u32::from_str_radix(f[0], 16).unwrap(), u32::from_str_radix(f[1], 16).unwrap());
        }
    }
    assert_eq!(mirroring.len(), 438);
    let mut bad = Vec::new();
    for cp in 0..MAX_CP {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        let got = bidi_paired_bracket(c).map(|(pair, open)| (pair as u32, open));
        if got != brackets.get(&cp).copied() {
            bad.push(format!("括号 U+{cp:04X}：得 {got:?}，应为 {:?}", brackets.get(&cp)));
        }
        let got = bidi_mirroring(c).map(|m| m as u32);
        if got != mirroring.get(&cp).copied() {
            bad.push(format!("镜像 U+{cp:04X}：得 {got:X?}，应为 {:?}", mirroring.get(&cp)));
        }
    }
    assert!(bad.is_empty(), "双向括号与镜像配对：{} 处不符——{}", bad.len(), bad[..bad.len().min(MAX_BAD_SHOWN)].join("；"));
}

#[test]
fn composition_pairs_match_unicode_data() {
    // 规范合成对：分解恰是两个码点、不在全组合排除里、头一个码点是起始符的预组合字符。基准自己从三份原包文本拼。
    let mut excluded = vec![false; MAX_CP as usize];
    for line in text_of("DerivedNormalizationProps.txt").lines() {
        if let Some(f) = fields(line) {
            if f[1] == "Full_Composition_Exclusion" {
                let (lo, hi) = cp_range(f[0]);
                excluded[lo as usize..=hi as usize].fill(true);
            }
        }
    }
    assert!(excluded.iter().filter(|&&e| e).count() > 1_000, "全组合排除的个数少得不像话");
    let mut starter = vec![false; MAX_CP as usize];
    starter.fill(true);
    for line in text_of("extracted/DerivedCombiningClass.txt").lines() {
        let body = line.strip_prefix("# @missing:").unwrap_or(line);
        if let Some(f) = fields(body) {
            if f[1] != "Not_Reordered" && f[1] != "0" {
                let (lo, hi) = cp_range(f[0]);
                starter[lo as usize..=hi as usize].fill(false);
            }
        }
    }
    let data = unicode_data();
    let table_size = TABLES.iter().find(|e| e.name == "composition").map(|e| e.bytes.len()).unwrap();
    let mut scratch = [0 as char; 8];
    let (mut pairs, mut bad) = (0usize, Vec::new());
    for (&cp, seq) in &data.decomp {
        if seq.len() != 2 {
            continue;
        }
        let composable = !excluded[cp as usize] && starter[seq[0] as usize];
        let text: String = [seq[0], seq[1]].into_iter().map(|x| char::from_u32(x).unwrap()).collect();
        let got: Vec<char> = match berry_ucd::normalize::nfc(&text, &mut scratch) {
            Ok(n) => scratch[..n].to_vec(),
            Err(_) => vec![],
        };
        if composable {
            pairs += 1;
            if (got.len() != 1 || got[0] as u32 != cp) && bad.len() < MAX_BAD_SHOWN {
                bad.push(format!("U+{cp:04X}：合成 {:04X?} 得 {got:X?}，应为单个码点", seq.as_slice()));
            }
        } else if got.len() == 1 && got[0] as u32 == cp && bad.len() < MAX_BAD_SHOWN {
            bad.push(format!("U+{cp:04X}：不该合成，{:04X?} 却合成了它", seq.as_slice()));
        }
    }
    // 记录是 12 字节一条，头 16 字节是表头。
    assert_eq!((table_size - 16) / 12, pairs, "合成对表里的条数");
    assert_eq!(pairs, 961, "18.0.0 的规范合成对数变了，原包不是钉住的那份？");
    assert!(bad.is_empty(), "规范合成对：{} 处不符——{}", bad.len(), bad.join("；"));
}

#[test]
fn decomposition_expands_within_the_bound() {
    // 每个码点的规范分解摊到底都不超过生成器给的常数，且真有码点达到它。
    let mut scratch = [0 as char; 64];
    let mut longest = 0usize;
    for cp in 0..MAX_CP {
        let Some(c) = char::from_u32(cp) else { continue };
        let text = c.to_string();
        let n = berry_ucd::normalize::nfd(&text, &mut scratch).unwrap();
        longest = longest.max(n);
    }
    assert_eq!(longest, NFD_MAX_EXPANSION);
}
