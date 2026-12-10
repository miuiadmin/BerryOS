//! HarfBuzz 参照对拍（字距与推进量）：字库里一批字符两两成对，本库读出的
//! 字距和 HarfBuzz 整形时实际用的字距逐对相等。HarfBuzz 是各平台通用的整形器
//! （Chromium、GTK、鸿蒙的 Skia 底下都是它），和本库没有共用一行代码。字距
//! 出自 `GPOS`（成对调整）或旧式 `kern` 表，读错了这里就露。
//!
//! 参照由 `tests/harfbuzz_kerning.py` 生成；路径从环境变量 `BERRY_HB_KERN`
//! （兼容旧名 `BERRYOS_HB_KERN`）读，字库从 `BERRY_HB_FONT`（兼容 `BERRYOS_HB_FONT`）读，没设就跳过。

use std::collections::HashMap;

use berry_text::font::Font;

#[test]
fn harfbuzz_kerning() {
    let Ok(dump_path) = std::env::var("BERRY_HB_KERN").or_else(|_| std::env::var("BERRYOS_HB_KERN")) else {
        eprintln!("跳过：没设 BERRY_HB_KERN（参照由 tests/harfbuzz_kerning.py 生成）");
        return;
    };
    let font_path = std::env::var("BERRY_HB_FONT")
        .or_else(|_| std::env::var("BERRYOS_HB_FONT"))
        .expect("设了 BERRY_HB_KERN 就得设 BERRY_HB_FONT");
    let text = std::fs::read_to_string(&dump_path).unwrap();
    let (mut chars, mut advs, mut pairs): (Vec<u32>, Vec<i64>, HashMap<(u32, u32), Option<i64>>) = Default::default();
    let hex = |s: &str| u32::from_str_radix(s, 16).unwrap();
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w[0] {
            "c" => chars = w[1..].iter().map(|s| hex(s)).collect(),
            "a" => advs = w[1..].iter().map(|s| s.parse().unwrap()).collect(),
            // `p` 是有字距的对；`s` 是 HarfBuzz 排出来换了字形的对（连字一类），对不上，跳过。
            "p" => {
                pairs.insert((hex(w[1]), hex(w[2])), Some(w[3].parse().unwrap()));
            }
            "s" => {
                pairs.insert((hex(w[1]), hex(w[2])), None);
            }
            _ => {}
        }
    }
    assert_eq!(chars.len(), advs.len(), "参照里字符数与推进量数要对得上");
    let bytes = std::fs::read(&font_path).unwrap();
    let font = Font::parse(&bytes).unwrap();
    let gids: Vec<u16> = chars.iter().map(|&cp| font.glyph(cp).unwrap_or_else(|| panic!("字库里找不到 U+{:04X}", cp))).collect();
    for ((&cp, &gid), &adv) in chars.iter().zip(&gids).zip(&advs) {
        assert_eq!(i64::from(font.advance(gid)) * 1000, adv, "U+{:04X} 的推进量", cp);
    }
    let (mut bad, mut worst, mut kerned, mut skipped) = (0usize, (0i64, 0, 0), 0usize, 0usize);
    for (i, &a) in gids.iter().enumerate() {
        for (j, &b) in gids.iter().enumerate() {
            // 参照里没列出的对字距是零；换了字形的对（值是空）对不上，跳过。
            let expect = match pairs.get(&(chars[i], chars[j])) {
                None => 0,
                Some(kern) => match kern {
                    Some(k) => *k,
                    None => {
                        skipped += 1;
                        continue;
                    }
                },
            };
            let mine = i64::from(font.kern(a, b)) * 1000;
            let d = (mine - expect).abs();
            kerned += usize::from(expect != 0);
            if d > worst.0 {
                worst = (d, i, j);
            }
            if d != 0 {
                bad += 1;
                if bad <= 12 {
                    eprintln!("U+{:04X} U+{:04X}：本库 {}，参照 {}", chars[i], chars[j], mine, expect);
                }
            }
        }
    }
    eprintln!(
        "{} 个字符、{} 对有字距、{} 对换了字形跳过；字距最大差 {}（U+{:04X} U+{:04X}）；不相等 {} 对",
        chars.len(),
        kerned,
        skipped,
        worst.0,
        chars[worst.1],
        chars[worst.2],
        bad
    );
    assert!(kerned > 0, "这份字库在本参照里一对字距都没有，对拍不到东西");
    assert_eq!(bad, 0, "字距不相等的对数");
}
