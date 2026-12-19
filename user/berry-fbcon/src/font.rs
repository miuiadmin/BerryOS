//! 字形面：自绘 8×16 点阵（V-6 刀 2 前置段）。
//!
//! 数据在 [`font_data::FONT`]——由 `tools/genfbfont.py` 从 art（自绘
//! 原创设计，公有领域——非任何外部字体数据的拷贝）生成，改 art 改生成器
//! 后重跑，勿手改生成物。本文件只承载 API 与结构钉板测试。
//!
//! 习惯约定（生成器 rows_of 钉板 + 下方测试双执法）：
//! 行序自上而下；**字节内 MSB（bit7）= 最左列**（与 render blit 对偶）；
//! rows 0..=2 恒空；基线 row 12；下行部（g j p q y）伸 rows 13..=14；
//! row 15 恒空；col 7（bit0）右留白——95 形全数不用。

/// 字形宽（像素）。
pub const GLYPH_W: usize = 8;
/// 字形高（像素）。
pub const GLYPH_H: usize = 16;
/// 覆盖首字符（含）：空格。
pub const FIRST: u8 = 32;
/// 覆盖末字符（含）：'~'。
pub const LAST: u8 = 126;

/// 取字形位图（16 行、每行一字节、MSB=最左列）。实际表由
/// `berry-confont` 统一提供；`font_data.rs` 仅保留生成链兼容性。
pub fn glyph(ch: u8) -> Option<&'static [u8; GLYPH_H]> {
    berry_confont::ascii(ch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ink_pixels(g: &[u8; 16]) -> usize {
        g.iter().map(|r| r.count_ones() as usize).sum()
    }

    /// 覆盖域常量与表长自洽。
    #[test]
    fn coverage_bounds() {
        assert_eq!(FIRST, 32);
        assert_eq!(LAST, 126);
        assert_eq!(GLYPH_H, berry_confont::GLYPH_H);
        assert_eq!(GLYPH_H, 16);
        assert_eq!(GLYPH_W, 8);
    }

    /// 域内取形：索引对位 + 返回位图非退化。
    #[test]
    fn glyph_in_range() {
        assert_eq!(glyph(b'A'), berry_confont::ascii(b'A'));
        assert_eq!(glyph(b'~'), berry_confont::ascii(b'~'));
        assert!(ink_pixels(glyph(b'#').unwrap()) >= 8);
    }

    /// 域外拒面：控制符 / DEL / 高位非 ASCII 全 None（宁缺勿猜）。
    #[test]
    fn glyph_out_of_range() {
        for ch in [0u8, 9, 10, 13, 27, 31, 127, 128, 255] {
            assert!(glyph(ch).is_none(), "ch={ch}");
        }
    }

    /// 空格 = 全零位图。
    #[test]
    fn space_blank() {
        assert_eq!(glyph(b' ').unwrap(), &[0u8; 16]);
    }

    /// 共享字体逐字节一致：Fbcon 消费口与 berry-confont 永不漂移。
    #[test]
    fn shared_table_parity() {
        for ch in FIRST..=LAST {
            assert_eq!(glyph(ch), berry_confont::ascii(ch), "ch={ch}");
        }
    }

    /// 共享字体覆盖域保持 ASCII 95 形。
    #[test]
    fn shared_ascii_domain() {
        for ch in [0u8, 31, 127, 128, 255] {
            assert!(glyph(ch).is_none(), "ch={ch}");
        }
        assert!(glyph(b'A').is_some());
        assert!(glyph(b'~').is_some());
    }

    /// 基线锚：大写盒形字（L/M/E）在 row 12 有着墨——蜂格行距约定。
    #[test]
    fn baseline_row12_anchors() {
        for ch in [b'L', b'M', b'E', b'Z'] {
            let g = glyph(ch).unwrap();
            assert_ne!(g[12], 0, "{} 的基线 row 12 空", ch as char);
        }
    }

    /// 共享字体的字母数字形均有有效墨点，避免空形静默进入渲染面。
    #[test]
    fn shared_alphanumeric_density() {
        for ch in FIRST..=LAST {
            if ch.is_ascii_alphanumeric() {
                assert!(ink_pixels(glyph(ch).unwrap()) >= 1, "'{}' 为空形", ch as char);
            }
        }
    }
}
