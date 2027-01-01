//! 系统等宽矢量字库资产守卫：`NotoSansMono-Regular.ttf`（`tools/genmonofont.py` 产物）。
//! 钉住长度、FNV-1a 64 指纹、字形数、ASCII 严格等宽推进量（600/1000 em）、轮廓完整性以及
//! 终端常用的制表符 / 块元素 / 箭头 / 数学符号覆盖面。

use berry_text::font::{Font, Path, Sfnt};

const MONO: &[u8] = include_bytes!("../../berry-gfx/fonts/NotoSansMono-Regular.ttf");

const MONO_BYTES: usize = 51_132;
const MONO_FNV1A64: u64 = 0xaf94_d623_e5ae_b655;
const MONO_GLYPHS: u16 = 659;

fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

#[test]
fn mono_font_fingerprint_and_structure() {
    assert_eq!(MONO.len(), MONO_BYTES, "NotoSansMono-Regular.ttf 大小漂移");
    assert_eq!(fnv1a64(MONO), MONO_FNV1A64, "NotoSansMono-Regular.ttf 指纹漂移");
    let sfnt = Sfnt::parse(MONO).expect("sfnt 解析失败");
    assert!(sfnt.table(b"glyf").is_some(), "应为 TrueType 轮廓");
    assert!(sfnt.table(b"fvar").is_none(), "静态子集不得含 fvar 表");

    let font = Font::parse(MONO).expect("Font::parse 失败");
    assert_eq!(font.units_per_em(), 1000);
    assert_eq!(font.num_glyphs(), MONO_GLYPHS);
}

#[test]
fn mono_font_ascii_uniform_advance_and_outlines() {
    let font = Font::parse(MONO).expect("Font::parse 失败");
    let mut path = Path::new();
    let expected_adv = 600u16;

    for cp in 0x20u32..=0x7E {
        let gid = font.glyph(cp).unwrap_or_else(|| panic!("ASCII U+{cp:04X} 缺失"));
        assert_eq!(
            font.advance(gid),
            expected_adv,
            "ASCII U+{cp:04X} 推进量不是严格等宽 {expected_adv}"
        );
        font.outline(gid, &mut path)
            .unwrap_or_else(|e| panic!("ASCII U+{cp:04X} 轮廓解析失败: {e:?}"));
        if cp != 0x20 {
            assert!(!path.is_empty(), "可见 ASCII U+{cp:04X} 不应为空轮廓");
        }
    }
}

#[test]
fn mono_font_terminal_symbols_and_box_drawing_parse() {
    let font = Font::parse(MONO).expect("Font::parse 失败");
    let mut path = Path::new();
    let samples = [
        '┌', '─', '┐', '│', '└', '┘', '├', '┤', '┬', '┴', '┼', // Box Drawing
        '█', '▓', '▒', '░', '▀', '▄', // Block Elements
        '←', '↑', '→', '↓', // Arrows
        '±', '×', '÷', '≠', '≤', '≥', // Math
        '©', '°', '·', '€', // Latin-1 / Currency
    ];
    for ch in samples {
        let gid = font.glyph(ch as u32).unwrap_or_else(|| panic!("符号 {ch:?} 缺失"));
        font.outline(gid, &mut path)
            .unwrap_or_else(|e| panic!("符号 {ch:?} 轮廓解析失败: {e:?}"));
        assert!(!path.is_empty(), "符号 {ch:?} 不应为空轮廓");
    }
    // 汉字与 Dingbats 不在等宽子集里，验证 glyph 返回 None 以便矢量文字引擎回落至主字库。
    assert_eq!(font.glyph('中' as u32), None);
    assert_eq!(font.glyph('✓' as u32), None);
}
