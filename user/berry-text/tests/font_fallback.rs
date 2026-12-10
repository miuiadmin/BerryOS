//! 三份回落字库资产的守卫：`NotoSans-Fallback-Regular.ttf`、`NotoSansArabic-Regular.ttf` 与
//! `NotoSansHebrew-Regular.ttf`（`tools/genfontfallback.py` 的产物）管主字库不覆盖的文字与字符，
//! 按 gfx 总体设计第四节第 4 条的回落路由逐字取用。换字库必须是有意识的——这里钉住三个文件的
//! 长度与指纹，再用本库把它们读一遍：每一块的码点数、样本字形、全部轮廓都读得出来（TrueType
//! 轮廓与主字库的 CFF 不是一条路，复合字形也在这里走到）、整形特性在册、字距查得出；name 表解出来
//! 核族名、内名、版权行与许可，哪一条记录都不带保留字体名。

use berry_text::font::{Font, Path, Sfnt};

const FALLBACK: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSans-Fallback-Regular.ttf");
const ARABIC: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansArabic-Regular.ttf");
const HEBREW: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansHebrew-Regular.ttf");
const LICENSE: &str = include_str!("../../berry-gfx/fonts/OFL-NotoSans.txt");

/// 入册那三份的（长度，FNV-1a 64 指纹，字形数）。
const FALLBACK_FACTS: (usize, u64, u16) = (292_148, 0xecbe_ea02_47f6_c40d, 2751);
const ARABIC_FACTS: (usize, u64, u16) = (126_760, 0xdee5_df97_7e61_220f, 1329);
const HEBREW_FACTS: (usize, u64, u16) = (14_604, 0xf4ac_a71e_d92e_849d, 142);

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// name 表里的一条记录：平台、编码、语言、名字号，与解成文字的字符串。
type NameRecord = (u16, u16, u16, u16, String);

/// 读 name 表。Windows 平台的记录是 UTF-16 大端，解成文字；别的平台按 Roman 逐字节对应。
/// 记录是 UTF-16 存的——拿 ASCII 字节在文件里搜永远搜不到名字，要解出来查。
fn name_records(data: &[u8]) -> Vec<NameRecord> {
    let name = Sfnt::parse(data).unwrap().table(b"name").expect("缺 name 表");
    let u16_at = |i: usize| u16::from_be_bytes([name[i], name[i + 1]]);
    let (count, storage) = (u16_at(2) as usize, u16_at(4) as usize);
    (0..count)
        .map(|i| {
            let at = 6 + 12 * i;
            let (platform, encoding, language, id) = (u16_at(at), u16_at(at + 2), u16_at(at + 4), u16_at(at + 6));
            let (len, offset) = (u16_at(at + 8) as usize, u16_at(at + 10) as usize);
            let raw = &name[storage + offset..storage + offset + len];
            let text = if platform == 3 && (1..=10).contains(&encoding) {
                let units: Vec<u16> = (0..len / 2).map(|k| u16::from_be_bytes([raw[2 * k], raw[2 * k + 1]])).collect();
                String::from_utf16(&units).expect("name 记录不是合法的 UTF-16")
            } else {
                raw.iter().map(|&b| b as char).collect()
            };
            (platform, encoding, language, id, text)
        })
        .collect()
}

/// 某一号名字的全部字符串。
fn names_of(records: &[NameRecord], id: u16) -> Vec<String> {
    records.iter().filter(|r| r.3 == id).map(|r| r.4.clone()).collect()
}

/// 排版表（`GSUB`、`GPOS`）的特性标签，特性表偏移在表头第七、八个字节，其余写法同 `font_asset.rs`。
fn feature_tags(data: &[u8], tag: &[u8; 4]) -> Vec<String> {
    let table = Sfnt::parse(data).unwrap().table(tag).expect("缺排版表");
    let u16_at = |i: usize| u16::from_be_bytes([table[i], table[i + 1]]) as usize;
    let list = u16_at(6);
    let mut tags: Vec<String> = (0..u16_at(list))
        .map(|i| {
            let at = list + 2 + 6 * i;
            String::from_utf8_lossy(&table[at..at + 4]).into_owned()
        })
        .collect();
    tags.sort();
    // 同一个特性可以挂在几个文字系统下、各有一条记录：只比有哪几种。
    tags.dedup();
    tags
}

/// 查一个字符的字形并把轮廓读出来：返（字形号，有没有墨）。
fn read(font: &Font<'_>, path: &mut Path, cp: u32) -> (u16, bool) {
    let gid = font.glyph(cp).unwrap_or_else(|| panic!("U+{cp:04X} 查不到"));
    font.outline(gid, path).unwrap_or_else(|e| panic!("U+{cp:04X} 的轮廓读不出来：{e:?}"));
    (gid, !path.is_empty())
}

fn mapped(font: &Font<'_>, lo: u32, hi: u32) -> usize {
    (lo..=hi).filter(|&cp| font.glyph(cp).is_some()).count()
}

/// 几块里在册的码点一个不漏地读轮廓，返在册的个数；读不出就红。
fn read_every_outline(font: &Font<'_>, blocks: &[(u32, u32)]) -> usize {
    let mut path = Path::new();
    let mut count = 0usize;
    for &(lo, hi) in blocks {
        for cp in lo..=hi {
            if let Some(gid) = font.glyph(cp) {
                count += 1;
                font.outline(gid, &mut path).unwrap_or_else(|e| panic!("U+{cp:04X}（字形 {gid}）的轮廓读不出来：{e:?}"));
            }
        }
    }
    count
}

fn assert_ink(font: &Font<'_>, text: &str) {
    let mut path = Path::new();
    for ch in text.chars() {
        let (_, ink) = read(font, &mut path, ch as u32);
        assert!(ink, "{ch} 没有墨");
    }
}

// —— 入库的就是对拍过的那三份；静态件、没有提示、字重 400 ——
#[test]
fn fallback_fonts_are_the_verified_files() {
    let cases = [
        ("回落", FALLBACK, FALLBACK_FACTS, "Noto Sans", "NotoSans-Regular"),
        ("阿拉伯文", ARABIC, ARABIC_FACTS, "Noto Sans Arabic", "NotoSansArabic-Regular"),
        ("希伯来文", HEBREW, HEBREW_FACTS, "Noto Sans Hebrew", "NotoSansHebrew-Regular"),
    ];
    for (name, data, (len, fnv, glyphs), family, ps_name) in cases {
        assert_eq!(data.len(), len, "{name}字库的长度变了");
        assert_eq!(fnv1a64(data), fnv, "{name}字库的内容变了");
        assert_eq!(Font::parse(data).unwrap().num_glyphs(), glyphs, "{name}字库的字形数");
        let sfnt = Sfnt::parse(data).unwrap();
        for gone in ["fvar", "gvar", "STAT", "cvt ", "fpgm", "prep", "DSIG", "CFF "] {
            let tag: &[u8; 4] = gone.as_bytes().try_into().unwrap();
            assert!(sfnt.table(tag).is_none(), "{name}字库不该有表 {gone}");
        }
        let os2 = sfnt.table(b"OS/2").unwrap();
        assert_eq!(u16::from_be_bytes([os2[4], os2[5]]), 400, "{name}字库的字重");
        // name 表：族名与内名对得上，版权行与许可两段在，哪一条记录都不带保留字体名。记录是 UTF-16 存的，
        // 拿 ASCII 字节在文件里搜永远搜不到，所以要解出来查。
        let records = name_records(data);
        assert!(records.iter().all(|r| r.0 == 3), "{name}字库的 name 记录都是 Windows 平台的");
        assert_eq!(names_of(&records, 1), [family], "{name}字库的族名");
        assert_eq!(names_of(&records, 6), [ps_name], "{name}字库的内名");
        let copyright = names_of(&records, 0);
        assert_eq!(copyright.len(), 1, "{name}字库的版权行");
        assert!(copyright[0].contains("The Noto Project Authors"), "{name}字库的版权行：{}", copyright[0]);
        // 许可两段各恰一条记录：先数条数再看内容——空集上的 all() 恒真，只写 all() 的话记录没了照样绿。
        // 许可全文都写着 SIL OFL；许可地址是两份 OFL 官方地址之一。
        let license = names_of(&records, 13);
        assert_eq!(license.len(), 1, "{name}字库的许可一段要恰有一条记录");
        assert!(license[0].contains("SIL Open Font License"), "{name}字库的许可一段");
        let url = names_of(&records, 14);
        assert_eq!(url.len(), 1, "{name}字库的许可地址要恰有一条记录");
        assert!(
            url[0] == "http://scripts.sil.org/OFL" || url[0] == "https://scripts.sil.org/OFL" || url[0] == "https://openfontlicense.org",
            "{name}字库的许可地址：{}",
            url[0]
        );
        for (_, _, _, id, text) in &records {
            assert!(!text.to_lowercase().contains("reserved font name"), "{name}字库的 name {} 里出现保留字体名：{}", id, text);
        }
    }
    assert!(LICENSE.contains("SIL OPEN FONT LICENSE") && LICENSE.contains("The Noto Project Authors"), "许可证随件");
}

// —— 回落字库：拉丁扩展各区、组合用记号、希腊文与西里尔文；自带 ASCII 与 Latin-1 ——
#[test]
fn fallback_covers_latin_greek_cyrillic_and_marks() {
    let font = Font::parse(FALLBACK).unwrap();
    assert_eq!(font.units_per_em(), 1000);
    for (lo, hi, want) in [
        (0x0020, 0x007E, 95),
        (0x00A0, 0x00FF, 96),
        (0x0100, 0x017F, 128),
        (0x0300, 0x036F, 112),
        (0x0370, 0x03FF, 121),
        (0x0400, 0x045F, 96),
        (0x0460, 0x052F, 208),
        (0x1F00, 0x1FFF, 233),
        (0x2DE0, 0x2DFF, 32),
        (0xA640, 0xA69F, 96),
        (0x1E00, 0x1EFF, 256),
        (0x2070, 0x209F, 42),
    ] {
        assert_eq!(mapped(&font, lo, hi), want, "U+{lo:04X} 到 U+{hi:04X}");
    }
    assert_ink(&font, "abcéßÃÅ÷¥ąęśžĂăŐűāŏőģİıłńŁŚŹŻĽŤĎŇČŠŽŐŰΩαωλдЖюҢқұҮөғәӛӈӏѣѢ");
    // 组合用记号与上下标数字都有墨。
    for cp in [0x0301, 0x0308, 0x0323, 0x0342, 0x2082, 0x00B2, 0x207F] {
        assert_ink(&font, &char::from_u32(cp).unwrap().to_string());
    }
    // 箭头、数学算子、带圈数字与杂项符号归主字库，这一份不收；汉字更不在。
    for cp in [0x2192, 0x221A, 0x2460, 0x2160, 0x25CF, 0x4E2D] {
        assert!(font.glyph(cp).is_none(), "U+{cp:04X} 不该在");
    }
    assert_eq!(names_of(&name_records(FALLBACK), 4), ["Noto Sans Regular"], "全名");
    assert_eq!(feature_tags(FALLBACK, b"GSUB"), ["ccmp", "liga", "locl"]);
    assert_eq!(feature_tags(FALLBACK, b"GPOS"), ["kern", "mark", "mkmk"]);
}

// —— 回落字库：在册的码点轮廓全读得出（复合字形也走到）；拉丁的字距查得出 ——
#[test]
fn fallback_reads_every_outline_and_kerns() {
    let font = Font::parse(FALLBACK).unwrap();
    // 低位的几块连成一片（Latin-1 到字母式符号都在 U+2200 之前），高位的三块各列一段。
    let blocks = [(0x0020, 0x2200), (0x2C60, 0x2C7F), (0x2DE0, 0x2DFF), (0xA640, 0xA7FF), (0xAB30, 0xAB6F)];
    assert_eq!(read_every_outline(&font, &blocks), 2536);
    let mut path = Path::new();
    let (t, _) = read(&font, &mut path, 'T' as u32);
    let (o, _) = read(&font, &mut path, 'o' as u32);
    let (a, _) = read(&font, &mut path, 'A' as u32);
    let (v, _) = read(&font, &mut path, 'V' as u32);
    assert_eq!(font.kern(t, o), -70);
    assert_eq!(font.kern(a, v), -40);
    assert_eq!(font.kern(v, a), -40);
    assert_eq!(font.kern(a, a), 0);
}

// —— 阿拉伯文：区块、补充区、扩展 A 区与扩展 B 区、零宽控制符、表达形式；整形特性留全 ——
#[test]
fn arabic_covers_blocks_and_keeps_shaping_features() {
    let font = Font::parse(ARABIC).unwrap();
    assert_eq!(font.units_per_em(), 1000);
    for (lo, hi, want) in [
        (0x0600, 0x06FF, 256),
        (0x0750, 0x077F, 48),
        (0x0870, 0x08FF, 137),
        (0x200C, 0x200F, 4),
        (0xFB50, 0xFDFF, 631),
        (0xFE70, 0xFEFF, 141),
    ] {
        assert_eq!(mapped(&font, lo, hi), want, "U+{lo:04X} 到 U+{hi:04X}");
    }
    assert_ink(&font, "ءآأؤإئابةتثجحخدذرزسشصضطظعغـفقكلمنهويىًٌٍَُِّْ٠١٢٣٤٥٦٧٨٩");
    // 零宽控制符在册、推进量是零。字库里它们带一个看得见的参照字形（字体工具画出来有墨）——
    // 「默认可忽略的码点整形后不出墨也不占推进」是排字那头的事，字库只保证不占推进。
    for cp in [0x200C, 0x200D, 0x200E, 0x200F] {
        let (gid, _) = read(&font, &mut Path::new(), cp);
        assert_eq!(font.advance(gid), 0, "U+{cp:04X} 该不占推进");
    }
    assert_eq!(names_of(&name_records(ARABIC), 4), ["Noto Sans Arabic Regular"], "全名");
    assert_eq!(feature_tags(ARABIC, b"GSUB"), ["ccmp", "dlig", "fina", "init", "liga", "locl", "medi", "rlig"]);
    assert_eq!(feature_tags(ARABIC, b"GPOS"), ["kern", "mark", "mkmk"]);
}

// —— 阿拉伯文：在册的码点轮廓全读得出 ——
#[test]
fn arabic_reads_every_outline() {
    let font = Font::parse(ARABIC).unwrap();
    assert_eq!(read_every_outline(&font, &[(0x0600, 0x08FF), (0x200C, 0x200F), (0xFB50, 0xFEFF)]), 1217);
}

// —— 希伯来文：区块、点、表达形式；名字是 Regular ——
#[test]
fn hebrew_covers_block_points_and_forms() {
    let font = Font::parse(HEBREW).unwrap();
    assert_eq!(font.units_per_em(), 1000);
    for (lo, hi, want) in [(0x0590, 0x05CF, 55), (0x05D0, 0x05EA, 27), (0x05EF, 0x05FF, 6), (0xFB1D, 0xFB4F, 46), (0x200C, 0x200F, 4)] {
        assert_eq!(mapped(&font, lo, hi), want, "U+{lo:04X} 到 U+{hi:04X}");
    }
    assert_ink(&font, "אבגדהוזחטיךכלםמןנסעףפץצקרשתְֱֲֳִֵֶַָֹֺֻּֽ־ֿ׀ׁׂ׃׆ׇﬠשׁשׂ");
    // 可变字体的缺省实例是 Thin：定格后名字该跟着字重改成 Regular。
    assert_eq!(names_of(&name_records(HEBREW), 4), ["Noto Sans Hebrew Regular"], "全名");
    assert!(!name_records(HEBREW).iter().any(|r| r.4.contains("Thin")), "name 表里不该再留着 Thin");
    assert_eq!(feature_tags(HEBREW, b"GSUB"), ["ccmp", "dlig"]);
    assert_eq!(feature_tags(HEBREW, b"GPOS"), ["kern", "mark"]);
}

// —— 希伯来文：在册的码点轮廓全读得出 ——
#[test]
fn hebrew_reads_every_outline() {
    let font = Font::parse(HEBREW).unwrap();
    assert_eq!(read_every_outline(&font, &[(0x0590, 0x05FF), (0x200C, 0x200F), (0xFB1D, 0xFB4F)]), 138);
}
