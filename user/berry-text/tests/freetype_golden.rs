//! FreeType 参照对拍：仓里那份桌面字库子集的每个字符，推进量与 FreeType 的
//! 读数逐个对；全局度量对；抽样字符的位图对**真值**——同一个字形在 16 倍
//! 字号下让 FreeType 关提示渲染、再按 16 乘 16 的块取平均得到的覆盖率，和
//! 本库在 24 像素下光栅出来的覆盖率逐像素相减。两套光栅器谁更准，看的就是
//! 这个差：对真值的平均偏差（覆盖率级）。
//!
//! 参照由 `tests/gen_freetype_golden.py` 生成，口径在那个脚本的头注里。

use std::collections::BTreeMap;

use berry_text::font::{glyph_bitmap, Font, GlyphBitmap};

const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansCJKsc-Regular-Desktop-ZH.otf");
const GOLDEN: &str = include_str!("data/freetype-golden.txt");

/// 每像素的真值是 256 个采样的覆盖率之和（0 到 65280）：本库的覆盖率乘 256 再比。
const SAMPLES: i64 = 256;
/// 抽样位图对真值的平均偏差上限（覆盖率级的百分之一）。偏差有两个来处：
/// 覆盖率只存八位（均匀舍入，平均四分之一级）与曲线平坦化的弦偏差（二十
/// 六点六定点最小的一格是六十四分之一像素，弯边上平均让掉一级）。FreeType
/// 自己在 24 像素下直接渲染，同一个真值下平均偏差 2.5 级、最差的字符 5 级。
const MAX_MEAN_ERROR_X100: i64 = 220;
/// 单像素对真值的偏差上限（覆盖率级的百分之一）：弯边的像素上零星几处。
const MAX_PIXEL_ERROR_X100: i64 = 2000;

/// 一个抽样字符的真值：位置（相对基线左端）、宽高、每像素覆盖率之和。
struct Bmp {
    left: i32,
    top: i32,
    w: u32,
    h: u32,
    cov: Vec<u16>,
}

/// 参照数据的全貌。
struct Golden {
    upem: u16,
    glyphs: u16,
    /// FreeType 报的上升部、下降部（负数）与行高，设计单位。
    metrics: (i32, i32, i32),
    size: i32,
    advs: BTreeMap<u32, u16>,
    bmps: BTreeMap<u32, Bmp>,
}

fn num(w: &[&str], i: usize) -> i64 {
    w[i].parse().unwrap()
}

/// 形如「font X upem 1000 glyphs 112」的行里按关键词取数。
fn field(w: &[&str], key: &str) -> i64 {
    num(w, w.iter().position(|x| *x == key).expect("参照数据里缺关键词") + 1)
}

fn parse_golden() -> Golden {
    let mut g = Golden { upem: 0, glyphs: 0, metrics: (0, 0, 0), size: 0, advs: BTreeMap::new(), bmps: BTreeMap::new() };
    for line in GOLDEN.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize| words[i].parse::<i64>().unwrap();
        let hex = |i: usize| u32::from_str_radix(words[i], 16).unwrap();
        match words[0] {
            "font" => {
                g.upem = field(&words, "upem") as u16;
                g.glyphs = field(&words, "glyphs") as u16;
            }
            "metrics" => g.metrics = (field(&words, "ascender") as i32, field(&words, "descender") as i32, field(&words, "height") as i32),
            "size" => g.size = num(1) as i32,
            "ch" => {
                g.advs.insert(hex(1), num(3) as u16);
            }
            "ref" => {
                // 每像素两个字节（大端的十六位数）。
                let raw = b64(words[6]);
                let (w, h) = (num(4) as u32, num(5) as u32);
                let cov: Vec<u16> = raw.chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect();
                assert_eq!(cov.len(), (w * h) as usize, "U+{:04X} 真值的宽高与字节数", hex(1));
                g.bmps.insert(hex(1), Bmp { left: num(2) as i32, top: num(3) as i32, w, h, cov });
            }
            other => panic!("参照数据里没见过的行：{}", other),
        }
    }
    g
}

/// 解 base64（标准字母表，带等号补位）。
fn b64(s: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => u32::from(c - b'A'),
        b'a'..=b'z' => u32::from(c - b'a') + 26,
        b'0'..=b'9' => u32::from(c - b'0') + 52,
        b'+' => 62,
        b'/' => 63,
        _ => panic!("参照数据里的 base64 有坏字符"),
    };
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    for quad in s.as_bytes().chunks(4) {
        let (mut acc, mut n) = (0u32, 0usize);
        for &c in quad.iter().filter(|&&c| c != b'=') {
            acc = (acc << 6) | val(c);
            n += 1;
        }
        // 左对齐到 24 位再按字节取，丢掉末尾不足八位的零。
        let v = acc << (24 - 6 * n);
        out.extend_from_slice(&[(v >> 16) as u8, (v >> 8) as u8, v as u8][..n - 1]);
    }
    out
}

/// 与真值逐像素相减，返回（平均偏差、单像素最大偏差），单位是覆盖率级的
/// 百分之一。位图的位置与宽高必须一致——不一致就是轮廓的包围盒读错了。
fn diff(mine: &GlyphBitmap, truth: &Bmp, cp: u32) -> (i64, i64) {
    assert_eq!((mine.left, mine.top, mine.w, mine.h), (truth.left, truth.top, truth.w, truth.h), "U+{:04X} 的位图位置与宽高", cp);
    assert_eq!(mine.cov.len(), truth.cov.len());
    let mut total = 0i64;
    let mut max = 0i64;
    for (m, t) in mine.cov.iter().zip(&truth.cov) {
        let d = (i64::from(*m) * SAMPLES - i64::from(*t)).abs() * 100 / SAMPLES;
        total += d;
        max = max.max(d);
    }
    (total / mine.cov.len() as i64, max)
}

#[test]
fn freetype_golden() {
    let g = parse_golden();
    let font = Font::parse(FONT).unwrap();
    assert_eq!((font.units_per_em(), font.num_glyphs()), (g.upem, g.glyphs));
    // FreeType 报的下降部是负数、行高是上升部减下降部加行距；本库报的下降部
    // 是正数、三样都按 em 的千分之一。
    let (ascender, descender, height) = g.metrics;
    let per_mille = |v: i32| v * 1000 / i32::from(g.upem);
    assert_eq!(font.metrics(), (per_mille(ascender), per_mille(-descender), per_mille(height - (ascender - descender))), "全局度量");
    let size26 = g.size * 64;
    let (mut worst_mean, mut worst_max, mut total_mean) = (0i64, 0i64, 0i64);
    let mut checked = 0usize;
    for (cp, adv) in &g.advs {
        let gid = font.glyph(*cp).unwrap_or_else(|| panic!("字库里找不到 U+{:04X}", cp));
        assert_eq!(font.advance(gid), *adv, "U+{:04X} 的推进量", cp);
        let mine = glyph_bitmap(&font, gid, size26, 0, 0).unwrap();
        let Some(truth) = g.bmps.get(cp) else { continue };
        let (mean, max) = diff(&mine, truth, *cp);
        eprintln!("U+{:04X} {}×{}：对真值的平均偏差 {}.{:02} 级、单像素最大 {}.{:02} 级", cp, mine.w, mine.h, mean / 100, mean % 100, max / 100, max % 100);
        worst_mean = worst_mean.max(mean);
        worst_max = worst_max.max(max);
        total_mean += mean;
        checked += 1;
    }
    eprintln!(
        "推进量 {} 个字符；位图 {} 张；对真值的平均偏差：各字符平均 {}.{:02} 级、最差字符 {}.{:02} 级；单像素最大 {}.{:02} 级",
        g.advs.len(),
        checked,
        total_mean / checked as i64 / 100,
        total_mean / checked as i64 % 100,
        worst_mean / 100,
        worst_mean % 100,
        worst_max / 100,
        worst_max % 100
    );
    assert_eq!(g.advs.len(), 111);
    assert_eq!(checked, 16);
    assert!(worst_mean <= MAX_MEAN_ERROR_X100, "最差字符的平均偏差 {}.{:02} 级", worst_mean / 100, worst_mean % 100);
    assert!(worst_max <= MAX_PIXEL_ERROR_X100, "单像素最大偏差 {}.{:02} 级", worst_max / 100, worst_max % 100);
}

#[test]
fn base64_decoder() {
    assert_eq!(b64(""), Vec::<u8>::new());
    assert_eq!(b64("AAECAw=="), vec![0, 1, 2, 3]);
    assert_eq!(b64("AAEC"), vec![0, 1, 2]);
    assert_eq!(b64("AAE="), vec![0, 1]);
    assert_eq!(b64("AA=="), vec![0]);
    assert_eq!(b64("//++"), vec![255, 255, 190]);
}
