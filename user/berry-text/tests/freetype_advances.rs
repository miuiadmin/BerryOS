//! 推进量参照对拍：仓里两份字库（桌面子集的思源黑体、Orbitron）各取全部映射
//! 到的字符，本库查出的字形推进量与 FreeType 的读数逐个相等、有映射的字符
//! 也一样多——字符映射（格式 4 的两种取值法）与 `hmtx` 在真字库上的读法由此
//! 有独立参照，而且不依赖任何外部库，进常规的宿主测试。参照由
//! `tests/gen_freetype_advances.py` 生成，口径在那个脚本的头注里。

use std::collections::BTreeMap;

use berry_text::font::Font;

const ZH: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansCJKsc-Regular-Desktop-ZH.otf");
const ORBITRON: &[u8] = include_bytes!("../../../tools/berry/web/novnc/app/styles/Orbitron700.ttf");
const GOLDEN: &str = include_str!("data/freetype-advances.txt");
/// 参照扫过的码点范围（两端都含）。
const SCAN: std::ops::RangeInclusive<u32> = 0x20..=0x9FFF;

/// 参照按字库分节：字库文件名 → (每 em 的设计单位数, 字形数, 码点 → 推进量)。
fn parse_golden() -> Vec<(&'static str, BTreeMap<u32, u16>)> {
    let mut out: Vec<(&'static str, BTreeMap<u32, u16>)> = Vec::new();
    for line in GOLDEN.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w[0] {
            "font" => out.push((w[1].rsplit_once('.').unwrap().0, BTreeMap::new())),
            "ch" => {
                out.last_mut().unwrap().1.insert(u32::from_str_radix(w[1], 16).unwrap(), w[3].parse().unwrap());
            }
            other => panic!("参照数据里没见过的行：{}", other),
        }
    }
    out
}

#[test]
fn freetype_advances() {
    let fonts = [("NotoSansCJKsc-Regular-Desktop-ZH", ZH), ("Orbitron700", ORBITRON)];
    let golden = parse_golden();
    assert_eq!(golden.len(), fonts.len());
    for ((name, bytes), (gname, advs)) in fonts.iter().zip(&golden) {
        assert_eq!(name, gname);
        let font = Font::parse(bytes).unwrap();
        let mine: Vec<u32> = SCAN.filter(|cp| font.glyph(*cp).is_some()).collect();
        assert_eq!(mine, advs.keys().copied().collect::<Vec<u32>>(), "{}：有映射的字符不一样", name);
        for (cp, adv) in advs {
            let gid = font.glyph(*cp).unwrap();
            assert_eq!(font.advance(gid), *adv, "{} U+{:04X} 的推进量", name, cp);
        }
        eprintln!("{}：{} 个字符的推进量逐个相等", name, advs.len());
    }
}
