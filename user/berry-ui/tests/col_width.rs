//! 定宽列量宽（`Ui::text_width_px`）：字号按 `FontSize` 给，量出来的宽等于按档位号量的
//! `Ui::text_width`；四档字号各对各的档位号。应用侧给定宽列定宽用它，不再按「字格宽 ×
//! 字节数」另估一套（收尾后的遗漏审计查出设置页、文件页与状态栏的定宽列是两套口径：
//! 24 与 32 像素档的矢量字比字格宽，估值偏窄，文字溢出定宽列）。

use berry_gfx::font::FontSize;
use berry_ui::TextMetrics;

/// 把被问到的档位号记进宽度里：宽 = 1000 + 档位号。
struct EchoTier;

impl TextMetrics for EchoTier {
    fn measure(&self, _text: &[u8], scale: u8) -> (u32, u32) {
        (1000 + u32::from(scale), 16)
    }
}

/// 四档字号各对自己那一个档位号（与 `Ui::text_width` 的档位号同序）。
#[test]
fn text_width_px_maps_each_font_size_to_its_tier() {
    let mut ui = berry_ui::UiMain::new(64, 64);
    ui.set_text_metrics(&EchoTier);
    let cases = [
        (FontSize::S8x16, 0u8, "8x16"),
        (FontSize::S16x32, 1, "16x32"),
        (FontSize::S24x48, 2, "24x48"),
        (FontSize::S32x48, 3, "32x48"),
    ];
    let mut seen = [false; 4];
    for (size, tier, name) in cases {
        let w = ui.text_width_px(b"Wi-Fi", size);
        assert_eq!(w, 1000 + u32::from(tier), "{name} must map to tier {tier}");
        assert_eq!(w, ui.text_width(b"Wi-Fi", tier), "{name}: tier number differs from Ui::text_width");
        seen[usize::from(tier)] = true;
    }
    assert!(seen.iter().all(|&s| s), "the four font sizes must cover four distinct tiers");
}

/// 没装矢量文字引擎、也没换度量供件时的缺省度量是点阵口径（字节数 × 字格宽）：定宽列
/// 在这条路上退回原来的估值，不漂移。
#[test]
fn text_width_px_without_engine_is_the_bitmap_width() {
    let ui = berry_ui::UiMain::new(64, 64);
    assert!(!ui.text_engine_present());
    assert_eq!(ui.text_width_px(b"100%", FontSize::S24x48), 4 * 24);
    assert_eq!(ui.text_width_px(b"100%", FontSize::S8x16), 4 * 8);
    assert_eq!(ui.text_width_px(b"GMT+12:45", FontSize::S24x48), 9 * 24);
    assert_eq!(ui.text_width_px(b"", FontSize::S32x48), 0);
}

/// 装上真字库（feature `vector`）：24 像素档的「100%」比四个字格宽——定宽列按四个字格
/// 定宽就是溢出的来由；`text_width_px` 量出来的宽与按档位号量的相同（量与画同源）。
#[cfg(feature = "vector")]
#[test]
fn vector_width_of_100_percent_exceeds_four_bitmap_cells() {
    use berry_text::font::Font;
    use berry_ui::vector::VectorText;

    const FONT: &[u8] = include_bytes!("../../berry-gfx/fonts/BerrySansSC-Regular.otf");
    let engine: &'static mut VectorText<'static> = Box::leak(Box::new(VectorText::new(Font::parse(FONT).unwrap(), 0)));
    let mut ui = berry_ui::UiMain::new(64, 64);
    ui.set_text_engine(engine);
    assert!(ui.text_engine_present());
    let w = ui.text_width_px(b"100%", FontSize::S24x48);
    assert!(w > 4 * 24, "100% at the 24-pixel tier is {w}px, expected wider than four bitmap cells (96)");
    assert_eq!(w, ui.text_width(b"100%", 2));
    let tz = ui.text_width_px(b"GMT+12:45", FontSize::S24x48);
    assert_eq!(tz, ui.text_width(b"GMT+12:45", 2));
}
